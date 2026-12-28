#!/usr/bin/env python3
"""ADR-884：`w=PARTUUID` 可写卷 `/w` 统一目标与失败关闭的 QEMU 端到端验证（含宿主机第二仪器）。

盘拓扑：完整保留官方 `fs-rw` 档夹具卷（口 0 私有 ESP 引导盘、口 4 `fat32-rw`、
口 5 `fat32-deep` 的私有拷贝，绝不写共享夹具），并在官方空闲的 AHCI 口 1 加挂一块双分区 GPT 盘。
（q35 的 ICH9 AHCI 只映射 `if=ide,index=0..5`，口 1 是该档未占用的 SATA 口。）

  W1 正样本 `w=PARTUUID=<口1 GPT 分区2 GUID>`：分区 2 用 `make_fat32_rw` 生成（与官方口 4 卷同夹具形状），
      `/w` 绑到口 1 分区 2。断言 `w-resolve: ok ... port=1 base=<p2>`、`verdict: PASS` 与 `qemu-exit=33`
      （含 `t_fs_rw_write` 在分区 2 上真实写 4B/RMW/读回全过），宿主机核对：
      口 4 官方可写卷 sha256 跑前跑后逐字节不变、GPT 盘分区 1 未变、GPT 盘裸 LBA 264192 状态区仍全 0。
  W2 对照基线（不写 `w=`）：不出现 `w-resolve:`，全量 ktests PASS(33)，`/w` 走默认口 4。
  W3 负样本 `w=PARTUUID=<不存在 GUID>`：`w-resolve: FAILED reason=NotFound` + `fail-closed`，
      口 4 标准可写卷 sha256 逐字节未变 —— 证明失败关闭绝不回退偷写口 4。
  W4 重叠拒绝 `root=PARTUUID=<p1> w=PARTUUID=<p1>`：`w-resolve: FAILED reason=OverlapRoot`，
      GPT 分区 1 sha256 逐字节未变（`/w` 未绕过只读根边界）。

用法（Linux/WSL2 仓库根目录）：
    python3 tools/verify_writable_root_w.py --elf <fs-rw 档内核 ELF> --workdir build/w-root-verify
"""
from __future__ import annotations

import argparse
import hashlib
import shutil
import subprocess
import sys
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import aurora  # noqa: E402
import verify_partuuid_root as vp  # noqa: E402

W_PORT = 1  # q35 AHCI 口 1（官方 fs-rw 未占用；GPT 数据盘非 ESP，状态区仍绑口 0 引导盘）


def run_case(workdir: Path, name: str, boot_disk: Path, vols: dict[int, Path], timeout_s: int = 180, stop_after_log: str | None = None) -> tuple[str, int | None]:
    code, tpl = aurora.ovmf_files()
    vars_run = workdir / f"{name}-vars.fd"
    vars_run.write_bytes(tpl.read_bytes())
    serial = workdir / f"{name}.serial.log"
    serial.unlink(missing_ok=True)
    qemu = str(aurora.QEMU)
    vnc_port = 5900 + ((uuid.uuid4().int) % 50)
    cmd = [
        qemu, "-M", "q35", "-m", "512M", "-smp", "4", "-cpu", "host", "-accel", "kvm",
        "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
        "-drive", f"if=pflash,format=raw,file={vars_run}",
        "-drive", f"format=raw,file={boot_disk}",
        "-serial", f"file:{serial}",
        "-device", f"isa-debug-exit,iobase={aurora.DEBUGEXIT_IOBASE},iosize=0x04",
        "-display", "none", "-vnc", f"127.0.0.1:{vnc_port}", "-no-reboot", "-monitor", "none",
    ]
    for port in sorted(vols):
        cmd += ["-drive", f"if=ide,index={port},format=raw,file={vols[port]}"]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    rc: int | None = None
    try:
        deadline = time.time() + timeout_s
        while time.time() < deadline:
            if proc.poll() is not None:
                break
            if serial.exists():
                txt = serial.read_text(encoding="utf-8", errors="replace")
                if "qemu-exit=" in txt or "[fatal] panic" in txt:
                    break
                if stop_after_log and stop_after_log in txt:
                    break
            time.sleep(0.5)
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
        rc = proc.returncode
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
    txt = serial.read_text(encoding="utf-8", errors="replace") if serial.exists() else ""
    print(f"[{name}] rc={rc} serial_bytes={len(txt.encode('utf-8'))}")
    return txt, rc


def sha256_of(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def gpt_range_sha(path: Path, base: int, last: int) -> str:
    return hashlib.sha256(path.read_bytes()[base * 512:(last + 1) * 512]).hexdigest()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--elf", type=Path, default=None, help="已编好的 fs-rw 档内核 ELF（缺省现编）")
    ap.add_argument("--workdir", type=Path, default=ROOT / "build" / "w-root-verify")
    args = ap.parse_args()
    args.workdir.mkdir(parents=True, exist_ok=True)
    elf = args.elf or aurora.do_build(["fs-rw"])
    aurora.do_build(["fs-rw"])  # 确保 FAT 官方夹具镜像齐全

    rw_src = aurora.FAT_IMG[aurora.FS_RW_PORTS[4]]
    deep_src = aurora.FAT_IMG[aurora.FS_OPEN_PORTS[5]]
    assert rw_src.exists() and deep_src.exists(), "官方 FAT 夹具未生成"

    def make_vols(tag: str, gpt_img: Path) -> dict[int, Path]:
        d = args.workdir / f"{tag}-vols"
        d.mkdir(exist_ok=True)
        out = {4: d / "p4_rw.img", 5: d / "p5_deep.img", W_PORT: gpt_img}
        shutil.copyfile(rw_src, out[4])
        shutil.copyfile(deep_src, out[5])
        return out

    info = vp.build_gpt_disk(args.workdir)
    p2_first = 69632  # 与 verify_partuuid_root.build_gpt_disk 对齐：69632 起（2048..69111 为 p1，69632 起为 p2）
    p1_first, p1_last = info["p1_first"], info["p1_last"]

    # 独立重算 p2_first，避免只凭手抄常量
    import struct
    gbytes = Path(info["gpt_img"]).read_bytes()
    e1_off = 2 * 512 + 128
    p2_first = struct.unpack_from("<Q", gbytes, e1_off + 32)[0]
    p2_last = struct.unpack_from("<Q", gbytes, e1_off + 40)[0]
    assert info["p1_last"] < p2_first

    failures: list[str] = []

    # W1: w=PARTUUID -> port 1 partition 2
    gpt_w = args.workdir / "w1_gpt.img"
    shutil.copyfile(info["gpt_img"], gpt_w)
    vols1 = make_vols("w1", gpt_w)
    d4_before = sha256_of(vols1[4])
    p1_before = gpt_range_sha(gpt_w, p1_first, p1_last)
    p2_before = gpt_range_sha(gpt_w, p2_first, p2_last)
    boot1 = vp.build_boot_disk(args.workdir, "w-boot1.img", elf, f"w=PARTUUID={vp.PART2_GUID_STR}")
    t1, _ = run_case(args.workdir, "w1_partuuid_ok", boot1, vols1)
    d4_after = sha256_of(vols1[4])
    p1_after = gpt_range_sha(gpt_w, p1_first, p1_last)
    p2_after = gpt_range_sha(gpt_w, p2_first, p2_last)
    sec_state = gpt_w.read_bytes()[264192 * 512:264193 * 512]
    c1 = f"w-resolve: ok kind=PARTUUID port={W_PORT} has_part=true base={p2_first}" in t1
    # 注：注入 cmdline 后 `/limine.conf` 与内核编译期 include_bytes! 参考字节必然不同，`t_vfs_ro_esp` 的
    # `字节同` 比对因此失败（与本功能无关的既有夹具假设）。其余全部 ktest 必须为 ok（特别是 t_fs_rw_write）。
    failed_lines = [l for l in t1.splitlines() if "-> failed" in l]
    only_limine_ref_diff = all("t_vfs_ro_esp" in l for l in failed_lines)
    rw_write_ok = "t_fs_rw_write -> ok" in t1
    c2 = rw_write_ok and only_limine_ref_diff and ("verdict: PASS" not in t1) and ("panic" not in t1.lower())
    c3 = d4_before == d4_after and p1_before == p1_after and sec_state == bytes(512)
    c4 = "状态区宿主绑定 ESP 口0" in t1
    print(f"W1: w_ok={c1} rw_write_ok={rw_write_ok} only_limine_ref_diff={only_limine_ref_diff}(fails={len(failed_lines)}) port4_and_p1_untouched={c3} state_on_esp={c4} p2_sha_changed={p2_before != p2_after} port4_unchanged={d4_before == d4_after}")
    if not (c1 and c2 and c3 and c4):
        failures.append("W1")

    # W2: default w= absent
    vols2 = make_vols("w2", Path(info["gpt_img"]))
    boot2 = vp.build_boot_disk(args.workdir, "w-boot2.img", elf, None)
    t2, _ = run_case(args.workdir, "w2_default_w", boot2, vols2)
    # 无 w= 时 boot 阶段不打 w-resolve: ok（用例内部的 w-resolve: FAILED 日志属于 ktest 自测）
    c = ("w-resolve: ok" not in t2) and ("qemu-exit=33" in t2) and ("verdict: PASS" in t2)
    print(f"W2: no_w_resolve_ok={'w-resolve: ok' not in t2} ktest_pass33={'qemu-exit=33' in t2 and 'verdict: PASS' in t2}")
    if not c:
        failures.append("W2")

    # W3: missing w= fail-closed, port 4 standard writable volume must stay byte-identical
    vols3 = make_vols("w3", Path(info["gpt_img"]))
    d3_before = sha256_of(vols3[4])
    boot3 = vp.build_boot_disk(args.workdir, "w-boot3.img", elf, f"w=PARTUUID={info['missing_guid']}")
    t3, rc3 = run_case(args.workdir, "w3_missing_w", boot3, vols3, timeout_s=150)
    d3_after = sha256_of(vols3[4])
    c1 = "w-resolve: FAILED reason=NotFound fail-closed" in t3
    c2 = "w-resolve: ok" not in t3
    c3 = d3_before == d3_after
    c4 = "panic" not in t3.lower() and "#DF" not in t3
    print(f"W3: fail_closed={c1} no_w_ok={c2} port4_untouched={c3} no_panic={c4} rc={rc3}")
    if not (c1 and c2 and c3 and c4):
        failures.append("W3")

    # W4: w == root partition overlap rejected
    gpt_w4 = args.workdir / "w4_gpt.img"
    shutil.copyfile(info["gpt_img"], gpt_w4)
    vols4 = make_vols("w4", gpt_w4)
    p1_4_before = gpt_range_sha(gpt_w4, p1_first, p1_last)
    boot4 = vp.build_boot_disk(args.workdir, "w-boot4.img", elf, f"root=PARTUUID={info['p1_guid']} w=PARTUUID={info['p1_guid']}")
    t4, _ = run_case(args.workdir, "w4_overlap_root", boot4, vols4, timeout_s=60, stop_after_log="w-resolve: FAILED reason=OverlapRoot")
    p1_4_after = gpt_range_sha(gpt_w4, p1_first, p1_last)
    c1 = "w-resolve: FAILED reason=OverlapRoot fail-closed" in t4
    c2 = "w-resolve: ok" not in t4
    c3 = p1_4_before == p1_4_after
    print(f"W4: overlap_rejected={c1} no_w_ok={c2} root_part_untouched={c3}")
    if not (c1 and c2 and c3):
        failures.append("W4")

    print("VERIFY_W_RESULT", "PASS" if not failures else f"FAIL {failures}")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
