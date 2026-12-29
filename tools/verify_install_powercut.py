#!/usr/bin/env python3
"""ADR-898 S3.2：真实断电注入验证（宿主机硬杀 QEMU，不给 guest flush/关机机会）。

两阶段共享同一对磁盘文件（install-target.img + fat32-rw.img）：
  阶段1：Limine cmdline=`aurora.powercut=1`；mode7 写入已知图案 → 整盘 v3 备份 →
         破坏图案扇区（半恢复态）→ 写 /w/PWRKEY.TXT → 自旋；宿主机轮询看到标记后
         立即 SIGKILL QEMU。
  阶段2：Limine cmdline=`aurora.powercut=2`；mode8 确认断电现场仍在 → 调
         `aurora-install --restore 3 --auto` → 核对图案扇区全部还原。
第二仪器独立解析 /w/FULLBAK（AURBAK03）重建 16 MiB 盘面并与阶段2结束后的目标盘逐字节对账。

用法（Linux/WSL2 仓库根目录）：
    python3 tools/verify_install_powercut.py
"""
from __future__ import annotations

import os
import re
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "build"
sys.path.insert(0, str(ROOT / "tools"))
import aurora  # noqa: E402
import verify_install_tool as vio  # noqa: E402

FEATURES = ["blockdev", "virtio-blk", "nvme"]
PWRKEY = b"POWER-CUT-READY"


def marker_ready() -> bool:
    try:
        files, _ = vio.read_fat32_root_files(aurora.FAT_IMG["fat32-rw"].read_bytes())
        return files.get("PWRKEY.TXT") == PWRKEY
    except Exception:
        return False


def set_cmdline(phase: int) -> None:
    os.environ["AURORA_EXTRA_CMDLINE"] = f"aurora.powercut={phase}"


def phase2_log_ok(log: str) -> tuple[bool, list[str]]:
    """阶段2日志判据：三个锚点齐全，且失败集只能有 cmdline 连带项 t_vfs_ro_esp。

    `aurora.powercut=2` 会改 limine.conf 的长度，`t_vfs_ro_esp` 按默认 cmdline
    的固定字节串逐字节比 ESP 上的 limine.conf，因此这一跑它必然红；其它任何
    失败（如 NVMe 超时）都不在白名单内，必须判 FAIL——首版只查锚点不看失败集，
    实测漏过了 run-275520 的 8 条失败，这里补上。
    """
    missing: list[str] = []
    for anchor in (
        "install-probe: powercut 恢复=true rc=0 断电现场=1 还原=1 备份=1 标记=1 扇区=6 ⇒ true",
        "install-probe: mode=8 等完=true 读完=true done=true status=0 回收=true",
        "t_install_tools -> ok",
    ):
        if anchor not in log:
            missing.append(anchor)
    failed = set(re.findall(r"\[FAIL\][^\n]*? (t_[a-zA-Z0-9_]+) -> failed", log))
    unexpected = sorted(failed - {"t_vfs_ro_esp"})
    return (not missing and not unexpected), missing + [f"unexpected:{x}" for x in unexpected]


def main() -> int:
    # 阶段1：重建带 powercut=1 cmdline 的镜像，然后让 do_run 正常准备干净目标盘与 /w。
    set_cmdline(1)
    aurora.do_image(FEATURES)
    before_logs = set(BUILD.glob("run-*.log"))
    t0 = time.time()
    # do_run 的 early_stop 每 0.25s 轮询一次；看到 /w 标记就 kill -9 QEMU。
    v1, rc1, log1 = aurora.do_run(FEATURES, timeout=300, early_stop=marker_ready)
    logs1 = sorted(set(BUILD.glob("run-*.log")) - before_logs, key=lambda p: p.stat().st_mtime)
    print(f"phase1 killed: marker={marker_ready()} verdict={v1} rc={rc1}"
          f"（HANG=宿主机在断电点 SIGKILL，预期） elapsed={time.time()-t0:.1f}s "
          f"log={logs1[-1].name if logs1 else '?'}", flush=True)
    if not marker_ready():
        print("FAIL: 阶段1未看到 /w/PWRKEY.TXT（QEMU 不是被硬杀在断电点）")
        return 1
    files, notes = vio.read_fat32_root_files(aurora.FAT_IMG["fat32-rw"].read_bytes())
    if notes or "FULLBAK.BIN" not in files or "FULLBAK.DAT" not in files:
        print(f"FAIL: 断电后 /w 备份缺失: files={sorted(files)} notes={notes}")
        return 1
    if files.get("FULLBAK.BIN", b"")[:8] != b"AURBAK03":
        print("FAIL: 断电后 FULLBAK.BIN 魔数不对")
        return 1
    disk_after_cut = aurora.INSTALL_TARGET.read_bytes()
    # 断电时盘面必须仍是半恢复（与备份重建内容不同）；由阶段2的 auto restore 恢复。
    parsed, errs = vio.parse_backup_v3(files["FULLBAK.BIN"], files["FULLBAK.DAT"])
    if errs or parsed.get("raw") == disk_after_cut:
        print(f"FAIL: 断电盘面不是预期半恢复态 errs={errs}")
        return 1

    # 阶段2：重建镜像（只重建 aurora.img），禁止 do_run 重置目标盘与 /w。
    set_cmdline(2)
    aurora.do_image(FEATURES)
    orig_target = aurora.make_install_target
    orig_fat = aurora.ensure_fat_rw
    aurora.make_install_target = lambda: []
    aurora.ensure_fat_rw = lambda: []
    before_logs = set(BUILD.glob("run-*.log"))
    t0 = time.time()
    try:
        v2, rc2, log2 = aurora.do_run(FEATURES, timeout=300)
    finally:
        aurora.make_install_target = orig_target
        aurora.ensure_fat_rw = orig_fat
        os.environ.pop("AURORA_EXTRA_CMDLINE", None)
    logs2 = sorted(set(BUILD.glob("run-*.log")) - before_logs, key=lambda p: p.stat().st_mtime)
    anchor_ok, why = phase2_log_ok(log2)
    print(f"phase2: verdict={v2} rc={rc2} elapsed={time.time()-t0:.1f}s "
          f"log={logs2[-1].name if logs2 else '?'} log_ok={anchor_ok} why={why}", flush=True)
    ok = True
    if not anchor_ok:
        print(f"FAIL: 阶段2日志判据不成立（缺锚点或白名单外失败）: {why}")
        ok = False
    # 第二仪器：再次独立解析 FULLBAK，重建整盘并与阶段2结束后的目标盘逐字节对账。
    files2, notes2 = vio.read_fat32_root_files(aurora.FAT_IMG["fat32-rw"].read_bytes())
    parsed2, errs2 = vio.parse_backup_v3(files2.get("FULLBAK.BIN", b""), files2.get("FULLBAK.DAT", b""))
    disk2 = aurora.INSTALL_TARGET.read_bytes()
    if notes2 or errs2 or parsed2.get("raw") != disk2:
        print(f"FAIL: 阶段2盘面与 FULLBAK 重建不一致 notes={notes2} errs={errs2}")
        ok = False
    if disk2 == disk_after_cut:
        print("FAIL: 阶段2目标盘与断电现场相同（未发生恢复）")
        ok = False
    if files2.get("PWRKEY.TXT") != PWRKEY:
        print("FAIL: 阶段2断电标记文件丢失")
        ok = False
    print("verify_install_powercut:", "PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())