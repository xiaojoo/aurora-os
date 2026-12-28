#!/usr/bin/env python3
"""ADR-889 P2 出口判据验证：AuroraFS 根 `/sbin/init` 自启 PID1（不经内核内嵌用户程序）。

阶段：
- pos：预置 rootfs 正向启动 + 宿主机第二仪器独立解析卷字节对账。
  根切到口 2 AuroraFS 后，ADR-885 R1 白名单 `R1_KNOWN_FAT_ROOT_FAILS` 内假定 `/` 为 FAT 根的 8 条用例失败属既定预期；
  本片额外卡死「白名单外零新增失败」+ PID1 三判据全过。
- neg：N1 负样本，默认 mkfs 卷（不含 `/sbin/init`）配同样 cmdline 跑同一内核 ELF，验证失败关闭且不回退内嵌。
- regress：无 cmdline 默认 `aurorafs-rw` 回归，必须 `PASS(33)` 且默认 FAT 根不变、不触发盘根 PID1。
- r1：仅 `rootfstype=aurorafs`（无 `init=`）对照，根切 AuroraFS 但走内嵌 init、不触发盘根 PID1。
- m1/m2/m3：变异自测（改盘根读盘路径 / 静默回退内嵌 / BusyBox 路径改向不存在文件），
  各自验证正向或负向判据在变异体上变红、还原源文件后复绿。源文件恢复用原始字节写回，不碰行尾。

用法（Linux/WSL2 仓库根目录）：
    PYTHONIOENCODING=utf-8 PYTHONUTF8=1 python3 tools/verify_p2_pid1.py --phase all
"""
from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import sys

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
import aurora  # noqa: E402
import aurorafs_verify as v  # noqa: E402
from verify_aurora_root import R1_KNOWN_FAT_ROOT_FAILS, parse_failed_tests  # noqa: E402

CMDLINE = "rootfstype=aurorafs init=/sbin/init"
MARKER = b"P2_INIT_WROTE_THIS_ON_DISK\n"
MAIN_RS = ROOT / "kernel" / "src" / "main.rs"
P2INIT_RS = ROOT / "user" / "init" / "src" / "bin" / "p2init.rs"


def default_only_image() -> list[str]:
    r = aurora.sh([str(aurora.CARGO), "run", "-q", "-p", "host-aurorafs", "--example", "mkfs", "--", str(aurora.AURORA_IMG)])
    if r != 0:
        return ["default mkfs failed"]
    r = aurora.sh([sys.executable, str(aurora.AURORA_VERIFY), str(aurora.AURORA_IMG)])
    if r != 0:
        return ["default aurorafs_image_verify failed"]
    return []


def verify_disk_second_instrument(init_elf: Path, kernel_elf: Path, log_path: Path) -> dict[str, str]:
    data = aurora.AURORA_IMG.read_bytes()
    assert len(data) == 2048 * 512, f"unexpected image size {len(data)}"

    def sector(lba: int) -> bytes:
        return data[lba * 512:(lba + 1) * 512]

    sel = v.select_transaction(sector(0), sector(1), sector(2), sector(3))
    root_lba = sel["superblock"]["root_lba"]
    manifest = v.decode_manifest(sector(root_lba + 1))
    v.verify_data_payload(v.decode_data_header(sector(root_lba)), sector(root_lba + 1))

    stack = [manifest["btree_root_lba"]]
    seen_nodes: set[int] = set()
    found: dict[bytes, dict[str, object]] = {}
    total_keys = 0
    while stack:
        lba = stack.pop()
        assert 0 < lba < 2048 and lba not in seen_nodes, f"bad btree node {lba}"
        seen_nodes.add(lba)
        node = v.decode_btree_node(sector(lba))
        if node["kind"] == "leaf":
            for key, value in zip(node["keys"], node["slots"]):
                total_keys += 1
                if value == 0:  # TOMBSTONE
                    continue
                ino = v.decode_inode(sector(value))
                assert v.aurora_path_hash(ino["path"]) == key
                found[ino["path"]] = ino
        else:
            children = node["slots"][:node["count"] + 1]
            assert all(0 < c < 2048 for c in children)
            stack.extend(reversed(children))

    assert manifest["entry_count"] == total_keys, (manifest["entry_count"], total_keys)
    assert total_keys >= 7, total_keys

    def read_file_bytes(path: bytes) -> tuple[bytes, int, int]:
        ino = found[path]
        data_lba = ino["data_lba"]
        header = v.decode_data_header(sector(data_lba))
        nsec = header["payload_sectors"]
        payload = b"".join(sector(data_lba + 1 + i) for i in range(nsec))
        v.verify_data_payload(header, payload)
        size = ino["size_bytes"]
        assert header["payload_bytes"] == size
        return payload[:size], data_lba, nsec

    init_on_disk, _, _ = read_file_bytes(b"/sbin/init")
    init_expected = init_elf.read_bytes()
    assert init_on_disk == init_expected, "/sbin/init on disk differs from p2init build"
    kernel_bytes = kernel_elf.read_bytes()
    assert kernel_bytes.find(init_expected) == -1, "kernel ELF embeds the /sbin/init ELF bytes!"

    bb_on_disk, _, _ = read_file_bytes(b"/bin/busybox")
    assert bb_on_disk == (ROOT / "kernel" / "fixtures" / "busybox.elf").read_bytes(), "busybox bytes mismatch"

    marker_on_disk, m_lba, m_nsec = read_file_bytes(b"/P2INIT.TXT")
    assert marker_on_disk == MARKER, f"/P2INIT.TXT content mismatch: {marker_on_disk!r}"
    words = sel["allocator"]["bitmap"]
    assert sum(w.bit_count() for w in words) == sel["allocator"]["used"]
    for lba in range(m_lba, m_lba + 1 + m_nsec):
        assert words[lba // 64] & (1 << (lba % 64)), f"LBA {lba} not marked allocated"

    log_path.write_text(
        f"second-instrument PASS init_sha256={hashlib.sha256(init_on_disk).hexdigest()}\n",
        encoding="utf-8",
    )
    return {
        "init_sha256": hashlib.sha256(init_on_disk).hexdigest(),
        "total_keys": str(total_keys),
        "gen": str(sel["superblock"]["generation"]),
        "marker_lba": str(m_lba),
    }


def run_qemu(accel: str, cmdline: str | None = CMDLINE) -> tuple[str, int, str]:
    aurora.IMAGE.unlink(missing_ok=True)
    if cmdline is None:
        os.environ.pop("AURORA_EXTRA_CMDLINE", None)
    else:
        os.environ["AURORA_EXTRA_CMDLINE"] = cmdline
    v, rc, log = aurora.do_run(["aurorafs-rw"], timeout=300, accel=accel)
    return v, rc, log


def judge_pos(log: str, v: str, rc: int) -> tuple[bool, dict[str, object]]:
    has_pid1_ok = any("p2-pid1:" in ln and "ok=true" in ln and "Some(0)" in ln for ln in log.splitlines())
    has_init_pass = "p2-init: VERDICT PASS" in log
    has_bb_out = "P2_BUSYBOX_FROM_DISK_OK" in log
    failed_set = parse_failed_tests(log)
    extra_fails = sorted(failed_set - R1_KNOWN_FAT_ROOT_FAILS)
    root_ok = (
        "rootfstype: aurora root active port=2" in log
        and "t_aurorafs_root_fstype -> ok" in log
        and "panic" not in log.lower()
        and "HANG" not in log
    )
    ok = (
        has_pid1_ok
        and has_init_pass
        and has_bb_out
        and not extra_fails
        and root_ok
        and v in ("PASS", "FAIL")
        and rc in (33, 35)
    )
    return ok, {
        "qemu_verdict": v, "rc": rc, "pid1_ok": has_pid1_ok, "init_pass": has_init_pass,
        "bb_out": has_bb_out, "extra_fails": extra_fails, "failed_set": sorted(failed_set),
        "failed_count": len(failed_set),
    }


def do_pos(accel: str, save: bool = True) -> tuple[bool, dict[str, object]]:
    v, rc, log = run_qemu(accel)
    ok, info = judge_pos(log, v, rc)
    work = aurora.BUILD / "verify-p2-pid1"
    work.mkdir(parents=True, exist_ok=True)
    if ok:
        init_elf = aurora.BUILD / "p2-sbin-init.elf"
        kernel_elf = aurora.ROOT / "target" / aurora.TARGET / "debug" / "aurora-kernel"
        info.update(verify_disk_second_instrument(init_elf, kernel_elf, work / "second-instrument.txt"))
        if save:
            shutil.copyfile(aurora.AURORA_IMG, work / "post-pos.img")
    if save:
        (work / "pos-serial.log").write_text(log, encoding="utf-8")
    print("P2-PID1 POS RESULT:", info, flush=True)
    return ok, info


def do_neg(accel: str, save: bool = True) -> tuple[bool, dict[str, object]]:
    orig = aurora.ensure_aurorafs_image
    aurora.ensure_aurorafs_image = default_only_image
    try:
        v, rc, log = run_qemu(accel)
    finally:
        aurora.ensure_aurorafs_image = orig
        os.environ.pop("AURORA_EXTRA_CMDLINE", None)
    if save:
        work = aurora.BUILD / "verify-p2-pid1"
        work.mkdir(parents=True, exist_ok=True)
        (work / "neg-serial.log").write_text(log, encoding="utf-8")
    no_fallback = "p2-init: VERDICT PASS" not in log
    refused = any("盘根读取失败" in ln and "不回退内嵌" in ln for ln in log.splitlines())
    ok = v == "FAIL" and rc == 35 and no_fallback and refused
    info = {"verdict": v, "rc": rc, "no_fallback": no_fallback, "refused_log": refused, "ok": ok}
    print("P2-PID1 NEG RESULT:", info, flush=True)
    return ok, info


def do_regress(accel: str) -> bool:
    v, rc, log = run_qemu(accel, None)
    ok = (
        v == "PASS" and rc == 33
        and "t_aurorafs_root_fstype -> ok" in log
        and "root_aurora=false" in log
        and "p2-pid1:" not in log
    )
    print(f"P2-PID1 REGRESS RESULT: v={v} rc={rc} root_aurora_false={'root_aurora=false' in log} ok={ok}", flush=True)
    return ok


def do_r1(accel: str) -> bool:
    v, rc, log = run_qemu(accel, "rootfstype=aurorafs")
    extra_fails = sorted(parse_failed_tests(log) - R1_KNOWN_FAT_ROOT_FAILS)
    ok = (
        "rootfstype: aurora root active port=2" in log
        and "t_aurorafs_root_fstype -> ok" in log
        and not extra_fails
        and "p2-pid1:" not in log
        and "panic" not in log.lower()
    )
    print(f"P2-PID1 R1 RESULT: v={v} rc={rc} extra_fails={extra_fails} no_p2pid1={'p2-pid1:' not in log} ok={ok}", flush=True)
    return ok


def patch_once(path: Path, old: str, new: str) -> bytes:
    raw = path.read_bytes()
    text = raw.decode("utf-8")
    assert text.count(old) == 1, f"anchor not unique in {path}: count={text.count(old)}"
    path.write_text(text.replace(old, new), encoding="utf-8", newline="")
    return raw


def do_m1(accel: str) -> bool:
    # M1：读盘路径改向 /AURORA.TXT（非 ELF）⇒ PID1 起不来，pos 判据必须变红；还原后 pos 复绿。
    raw = patch_once(
        MAIN_RS,
        "match aurora_pid1_read_kbuf(&disk, p, 512 * 1024) {",
        'match aurora_pid1_read_kbuf(&disk, "/AURORA.TXT", 512 * 1024) {',
    )
    try:
        pos_red, red_info = do_pos(accel, save=False)
    finally:
        MAIN_RS.write_bytes(raw)
    pos_green, _ = do_pos(accel, save=True)
    ok = (not pos_red) and pos_green
    print(f"P2-PID1 M1 RESULT: red_on_mutant={not pos_red} (mutant_pid1_ok={red_info['pid1_ok']}) green_after_restore={pos_green} ok={ok}", flush=True)
    return ok


def do_m2(accel: str) -> bool:
    # M2：静默忽略 init=/sbin/init（强制回退内嵌）⇒ N1 拒绝回退判据必须变红；还原后 N1 复绿。
    raw = patch_once(
        MAIN_RS,
        "let aurora_pid1_path: Option<&str> = if sid == 0 { aurora_pid1_cmdline_path() } else { None };",
        "let aurora_pid1_path: Option<&str> = if sid == 0 { None } else { None };",
    )
    try:
        neg_red, red_info = do_neg(accel, save=False)
    finally:
        MAIN_RS.write_bytes(raw)
    neg_green, _ = do_neg(accel, save=True)
    ok = (not neg_red) and neg_green
    print(f"P2-PID1 M2 RESULT: red_on_mutant={not neg_red} (mutant_refused_log={red_info['refused_log']}) green_after_restore={neg_green} ok={ok}", flush=True)
    return ok


def do_m3(accel: str) -> bool:
    # M3：PID1 内 BusyBox 装载路径改为 /NO_BB.ELF ⇒ pos 三判据变红（PID1 退出非 0）；还原后 pos 复绿。
    raw = patch_once(P2INIT_RS, 'const BB_PATH: &[u8] = b"/bin/busybox";', 'const BB_PATH: &[u8] = b"/NO_BB.ELF";')
    try:
        pos_red, red_info = do_pos(accel, save=False)
    finally:
        P2INIT_RS.write_bytes(raw)
    pos_green, _ = do_pos(accel, save=True)
    ok = (not pos_red) and pos_green
    print(
        f"P2-PID1 M3 RESULT: red_on_mutant={not pos_red} (mutant_init_pass={red_info['init_pass']}, "
        f"mutant_bb_out={red_info['bb_out']}) green_after_restore={pos_green} ok={ok}",
        flush=True,
    )
    return ok


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--phase", choices=("pos", "neg", "regress", "r1", "m1", "m2", "m3", "all"), default="all")
    ap.add_argument("--accel", default="kvm", choices=("kvm", "tcg"))
    args = ap.parse_args()
    os.environ["PYTHONIOENCODING"] = "utf-8"
    os.environ["PYTHONUTF8"] = "1"

    phases = ["pos", "neg", "regress", "r1", "m1", "m2", "m3"] if args.phase == "all" else [args.phase]
    results: dict[str, bool] = {}
    try:
        for ph in phases:
            os.environ.pop("AURORA_EXTRA_CMDLINE", None)
            if ph == "pos":
                results[ph] = do_pos(args.accel)[0]
            elif ph == "neg":
                results[ph] = do_neg(args.accel)[0]
            elif ph == "regress":
                results[ph] = do_regress(args.accel)
            elif ph == "r1":
                results[ph] = do_r1(args.accel)
            elif ph == "m1":
                results[ph] = do_m1(args.accel)
            elif ph == "m2":
                results[ph] = do_m2(args.accel)
            elif ph == "m3":
                results[ph] = do_m3(args.accel)
            print(f"P2-PID1 SUMMARY {ph}={'PASS' if results[ph] else 'FAIL'}", flush=True)
    finally:
        # 恢复默认 AuroraFS 卷，避免预置卷泄漏给后续矩阵。
        os.environ.pop("AURORA_EXTRA_CMDLINE", None)
        aurora.ensure_aurorafs_image()
    print(f"P2-PID1 ALL RESULTS: {results}", flush=True)
    return 0 if results and all(results.values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())
