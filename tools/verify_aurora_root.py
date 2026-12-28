#!/usr/bin/env python3
"""ADR-885 S1.3：`rootfstype=aurorafs` 可写根的 QEMU 端到端验证（含宿主机第二仪器与判据变异自测）。

盘布局完全复刻官方 `aurorafs-rw` 档，但所有卷都拷到 `--workdir` 私有副本（绝不写共享夹具）。
R1 正样本 `rootfstype=aurorafs`：根 `/` 切到口 2 AuroraFS 卷，验证根目录遍历/写入/未 fsync 跨句柄与
    close 后可见/显式 fsync 落盘读回全过；宿主机核对口 5 FAT 根卷 sha256 未变、口 2 AuroraFS 卷已变化。
    既有假定 `/` 必为 FAT 根的用例（含 ADR-884 已记录的 `t_vfs_ro_esp` limine.conf 差异）在 R1 白名单内；
    白名单之外多任何一条用例失败或出现 fatal 之外的异常均判失败。
R2 对照基线（无 `rootfstype`）：官方 `do_run` 整跑 PASS(33)，`t_aurorafs_root_fstype` 证默认 FAT 根未变。
R3 负样本：口 2 换挂非 AuroraFS 的 FAT32 卷 + `rootfstype=aurorafs` → 必须报 NotAuroraFs fail-closed，
    不出现 `aurora root active`，口 2 FAT 盘 sha256 逐字节不变（既不写坏 FAT 盘也不退回当 FAT 根）。
R4 负样本：非法值 `rootfstype=ext4` → 必须报 BadRootFsType 解析失败 + BadArgument fail-closed。

用法（Linux/WSL2 仓库根目录）：
    python3 tools/verify_aurora_root.py --workdir build/aurora-root-verify
"""
from __future__ import annotations

import argparse
import hashlib
import os
import shutil
import subprocess
import sys
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import aurora  # noqa: E402

R1_KNOWN_FAT_ROOT_FAILS = frozenset({
    "t_fs_open_ring3",
    "t_fs_open_syscalls",
    "t_fs_open_part_root",
    "t_fs_open_node_syscall",
    "t_fs_open_w_target_part",
    "t_fs_open_node_lifecycle",
    "t_fs_open_node_grant_failure",
    "t_vfs_ro_esp",
    # ADR-894：t_mmap_file 的内容对账源是 FAT 深卷根 /SMALL.BIN，AuroraFS 根上预期红。
    "t_mmap_file",
})


def sha256_of(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def parse_failed_tests(serial: str) -> set[str]:
    import re
    out: set[str] = set()
    for line in serial.splitlines():
        m = re.search(r"\[FAIL\]\s+0x[0-9a-fA-F]+\s+(\w+)\s+-> failed", line)
        if m:
            out.add(m.group(1))
    return out


def judge_r1(serial: str, fat5_unchanged: bool, afs_changed: bool) -> tuple[bool, list[str]]:
    bad: list[str] = []
    if "rootfstype: aurora root active port=2" not in serial:
        bad.append("缺 aurora root active port=2 锚点")
    if "t_aurorafs_root_fstype -> ok" not in serial:
        bad.append("t_aurorafs_root_fstype 未 ok")
    if "aurorafs-rootfstype: root_aurora=true" not in serial or "⇒ true" not in serial:
        bad.append("aurorafs-rootfstype 产品判据非全 true")
    failed = parse_failed_tests(serial)
    extra = failed - R1_KNOWN_FAT_ROOT_FAILS
    if extra:
        bad.append(f"白名单外失败用例: {sorted(extra)}")
    if "panic" in serial.lower() or "HANG" in serial:
        bad.append("串口出现 panic/HANG")
    if not fat5_unchanged:
        bad.append("口 5 FAT 根卷 sha256 被改动")
    if not afs_changed:
        bad.append("口 2 AuroraFS 卷 sha256 未变化（未真实落盘写）")
    return (not bad, bad)


def build_vols(workdir: Path, tag: str, port2_src: Path) -> dict[int, Path]:
    vols: dict[int, Path] = {}
    enabled = aurora.feature_closure(["aurorafs-rw"])
    wanted: dict[int, str] = {}
    if aurora.FAT_FEATURES & enabled:
        wanted.update(aurora.FAT_PORTS)
    if (aurora.FS_OPEN_FEATURES | aurora.A3_EXEC_FEATURES) & enabled:
        for p, name in aurora.FS_OPEN_PORTS.items():
            wanted[p] = name
    if aurora.FS_RW_FEATURES & enabled:
        for p, name in list(aurora.FS_OPEN_PORTS.items()) + list(aurora.FS_RW_PORTS.items()):
            wanted[p] = name
    for port, name in sorted(wanted.items()):
        src = aurora.FAT_IMG[name]
        dst = workdir / f"{tag}-p{port}.img"
        shutil.copyfile(src, dst)
        vols[port] = dst
    dst2 = workdir / f"{tag}-p2.img"
    shutil.copyfile(port2_src, dst2)
    vols[2] = dst2
    return vols


def run_qemu(workdir: Path, name: str, cmdline: str | None, elf: Path, port2_src: Path, timeout_s: int = 180) -> tuple[int | None, str, dict[int, Path]]:
    # 用官方 ensure_image 生成完整引导镜像（保留 update-gate 记录区与官方 ESP 布局），拷私有副本避免共享盘互踩。
    if cmdline:
        os.environ["AURORA_EXTRA_CMDLINE"] = cmdline
    else:
        os.environ.pop("AURORA_EXTRA_CMDLINE", None)
    try:
        aurora.IMAGE.unlink(missing_ok=True)
        aurora.ensure_image(["aurorafs-rw"])
        boot = workdir / f"{name}-boot.img"
        shutil.copyfile(aurora.IMAGE, boot)
    finally:
        os.environ.pop("AURORA_EXTRA_CMDLINE", None)
    vols = build_vols(workdir, name, port2_src)
    code, tpl = aurora.ovmf_files()
    vars_run = workdir / f"{name}-vars.fd"
    vars_run.write_bytes(tpl.read_bytes())
    serial = workdir / f"{name}.serial.log"
    serial.unlink(missing_ok=True)
    use_kvm = os.path.exists("/dev/kvm")
    cmd = [
        str(aurora.QEMU), "-M", "q35", "-m", aurora.QEMU_MEM, "-smp", aurora.QEMU_SMP,
        "-cpu", "host" if use_kvm else aurora.QEMU_CPU,
        "-accel", "kvm" if use_kvm else "tcg",
        "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
        "-drive", f"if=pflash,format=raw,file={vars_run}",
        "-drive", f"format=raw,file={boot}",
        "-serial", f"file:{serial}",
        "-device", f"isa-debug-exit,iobase={aurora.DEBUGEXIT_IOBASE},iosize=0x04",
        "-display", "none", "-no-reboot", "-monitor", "none",
        "-vnc", f"127.0.0.1:{5900 + (uuid.uuid4().int % 80)}",
    ]
    for port in sorted(vols):
        cmd += ["-drive", f"if=ide,index={port},format=raw,file={vols[port]}"]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        rc = proc.wait(timeout=timeout_s)
    except subprocess.TimeoutExpired:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        rc = None
    txt = serial.read_text(encoding="utf-8", errors="replace") if serial.exists() else ""
    return rc, txt, vols


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--elf", type=Path, default=None)
    ap.add_argument("--workdir", type=Path, default=aurora.BUILD / "aurora-root-verify")
    args = ap.parse_args()
    args.workdir.mkdir(parents=True, exist_ok=True)

    elf = args.elf
    if elf is None:
        elf = aurora.do_build(["aurorafs-rw"])
    if aurora.ensure_aurorafs_image():
        print("AuroraFS 官方卷生成/校验失败")
        return 1
    # pristine AuroraFS 卷必须在任何 do_run 写盘之前备份；R2 跑完后共享 aurorafs.img 已被写过。
    afs_pristine = args.workdir / "afs-pristine.img"
    shutil.copyfile(aurora.AURORA_IMG, afs_pristine)

    # 确保官方 FAT 夹具镜像已生成
    os.environ.pop("AURORA_EXTRA_CMDLINE", None)
    for img in (aurora.BUILD).glob("*.img"):
        img.unlink()
    base_v, base_rc, _ = aurora.do_run(["aurorafs-rw"], timeout=300, accel="tcg")

    failures: list[str] = []

    # R2 对照基线已由官方 do_run 跑出（无 cmdline 默认行为）
    r2_ok = base_v == "PASS" and base_rc == 33
    print(f"R2 no-cmdline baseline: verdict={base_v} rc={base_rc} ok={r2_ok}")
    if not r2_ok:
        failures.append("R2")

    # R1 正样本
    fat5_before_src = aurora.FAT_IMG[aurora.FS_OPEN_PORTS[5]]
    fat5_pristine_sha = sha256_of(fat5_before_src)
    afs_before_sha = sha256_of(afs_pristine)
    rc1, s1, vols1 = run_qemu(args.workdir, "r1_aurora_root", "rootfstype=aurorafs", elf, afs_pristine)
    fat5_ok = sha256_of(vols1[5]) == fat5_pristine_sha and sha256_of(fat5_before_src) == fat5_pristine_sha
    afs_changed = sha256_of(vols1[2]) != afs_before_sha
    r1_judged, r1_bad = judge_r1(s1, fat5_ok, afs_changed)
    # 注：白名单内 FAT 根用例预期失败时 qemu 退出码为 FAIL(35)；若未来全通过则为 33，两者均接受。
    r1_ok = r1_judged and rc1 in (33, 35)
    print(f"R1 positive rootfstype=aurorafs: qemu_rc={rc1} ok={r1_ok} bad={r1_bad}")
    if not r1_ok:
        failures.append("R1")

    # R3 负样本：口 2 换成非 AuroraFS 的 FAT32 卷
    fat_not_afs = aurora.FAT_IMG["fat32-rw"]
    if not fat_not_afs.is_file():
        fat_not_afs = fat5_before_src
    fat_not_afs_sha = sha256_of(fat_not_afs)
    rc3, s3, vols3 = run_qemu(args.workdir, "r3_fat_on_afs_port", "rootfstype=aurorafs", elf, fat_not_afs)
    r3_ok = (
        "rootfstype: port=2 非有效 AuroraFS 卷，fail-closed 不回退 FAT" in s3
        and "reason=NotAuroraFs fail-closed" in s3
        and "aurora root active" not in s3
        and sha256_of(vols3[2]) == fat_not_afs_sha
    )
    print(f"R3 non-AuroraFS volume rejected: qemu_rc={rc3} ok={r3_ok} fat_sha_unchanged={sha256_of(vols3[2]) == fat_not_afs_sha}")
    if not r3_ok:
        failures.append("R3")

    # R4 负样本：非法 rootfstype 值
    rc4, s4, _ = run_qemu(args.workdir, "r4_bad_rootfstype", "rootfstype=ext4", elf, afs_pristine)
    r4_ok = (
        "rootfstype: 参数解析失败 err=BadRootFsType" in s4
        and "reason=BadArgument fail-closed" in s4
        and "aurora root active" not in s4
    )
    print(f"R4 bad rootfstype rejected: qemu_rc={rc4} ok={r4_ok}")
    if not r4_ok:
        failures.append("R4")

    # 量具变异自测：三种被测物损坏在判据函数中必须被判红
    mut_a, _ = judge_r1(s1.replace("t_aurorafs_root_fstype -> ok", "t_aurorafs_root_fstype -> failed"), True, True)
    mut_b, _ = judge_r1(s1.replace("rootfstype: aurora root active port=2", "rootfstype: removed"), True, True)
    mut_c, _ = judge_r1(s1 + "\n[FAIL] 0x1 t_unexpected_breakage -> failed\n", True, True)
    mut_d, _ = judge_r1(s1, False, True)
    self_mut_red = not (mut_a or mut_b or mut_c or mut_d)
    print(f"self-test judge mutants all red: {self_mut_red}")
    if not self_mut_red:
        failures.append("SELF-MUT")

    print(f"SUMMARY failures={failures}")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
