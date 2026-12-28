#!/usr/bin/env python3
"""ADR-883：用独立 Python GPT 构造器在 QEMU 实测 `root=PARTUUID` / `root=UUID` 选根（含干扰盘与失败关闭）。

场景（同一份目标 GPT 盘挂在 AHCI 口 2，口 5 另挂一块 FAT32 干扰盘）：
  A 正样本 `root=PARTUUID=<part1 GUID>` → 必须挂口 2 的分区 1，而不是口 5 干扰卷；
  B 负样本 `root=PARTUUID=<不存在的 GUID>` → 必须 NotFound 失败关闭，口 5 干扰卷绝不成为 `/`；
  C 回归基线：不写 `cmdline` → 不出现 `root-resolve:` 新日志，根照旧挂默认口 5 的干扰卷；
  D `root=UUID=<分区 1 FAT32 BPB VolID>` → 按 FAT 卷序列号同样选到口 2 分区 1。

第二台仪器：Python 标准库 `uuid`（`bytes_le` 混合端序）与 `binascii.crc32` 独立生成并回读核对 GPT 表，
与内核 `gpt.rs` 解析器不共享代码。用法（在仓库根目录，Linux/WSL2）：
    python3 tools/verify_partuuid_root.py [--elf <已编好的内核 ELF>]
"""
from __future__ import annotations

import argparse
import binascii
import struct
import subprocess
import sys
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import aurora  # noqa: E402
import esp_image  # noqa: E402

MS_BASIC_DATA = "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7"
PART1_GUID_STR = "4F6A2B10-8C3D-4E5F-9A01-112233445566"
PART2_GUID_STR = "5A7B3C21-9D4E-4F60-8B12-223344556677"
DISK_GUID_STR = "6B8C4D32-AE5F-4071-9C23-334455667788"
MISSING_GUID_STR = "0DECE0DE-0000-4000-8000-000000000001"

GPT_PORT = 2
DECOY_PORT = 5
# 256 MiB（对齐官方盘）：低 LBA 放两个 FAT32 分区，高 LBA 264,192 的 M6 状态区在盘面内不越界，
# 避免 boot_guard 写状态区越界把根候选口隔离（sparsed VMDK 磁盘仍只有几百 KB）。
DISK_SECTORS = 524288
SECTOR = 512
ENTRIES = 128
ENTRY_SIZE = 128
ARRAY_SECTORS = (ENTRIES * ENTRY_SIZE) // SECTOR  # 32 扇区


def build_gpt_disk(out_dir: Path) -> dict:
    work = out_dir / "fatgen"
    (work / "build").mkdir(parents=True, exist_ok=True)
    target_img_path = work / "target_deep.img"
    subprocess.run([sys.executable, str(ROOT / "tools/make_fat32_deep.py"), str(target_img_path)], check=True, stdout=subprocess.PIPE)
    # make_fat32_rw.py 固定写 cwd 下的 build/fat32-rw.img
    subprocess.run([sys.executable, str(ROOT / "tools/make_fat32_rw.py")], cwd=work, check=True, stdout=subprocess.PIPE)

    deep_img = target_img_path.read_bytes()
    rw_img = (work / "build/fat32-rw.img").read_bytes()
    assert len(deep_img) % SECTOR == 0 and len(rw_img) % SECTOR == 0

    p1_first = 2048
    p1_last = p1_first + len(deep_img) // SECTOR - 1
    p2_first = ((p1_last + 1 + 2047) // 2048) * 2048
    p2_last = p2_first + len(rw_img) // SECTOR - 1
    last_usable = DISK_SECTORS - 34
    first_usable = 34
    assert p2_last < last_usable, "partitions do not fit in GPT disk"

    entries = bytearray(ENTRIES * ENTRY_SIZE)
    type_b = uuid.UUID(MS_BASIC_DATA).bytes_le
    for slot, (pguid, base, last, label) in enumerate([
        (PART1_GUID_STR, p1_first, p1_last, "Target Root"),
        (PART2_GUID_STR, p2_first, p2_last, "Second Data"),
    ]):
        e = bytearray(ENTRY_SIZE)
        e[0:16] = type_b
        e[16:32] = uuid.UUID(pguid).bytes_le
        struct.pack_into("<QQQ", e, 32, base, last, 0)
        name_bytes = label.encode("utf-16-le")
        e[56:56 + len(name_bytes)] = name_bytes
        off = slot * ENTRY_SIZE
        entries[off:off + ENTRY_SIZE] = e

    array_crc = binascii.crc32(entries) & 0xFFFFFFFF
    disk_guid_b = uuid.UUID(DISK_GUID_STR).bytes_le

    def header(my_lba: int, alt_lba: int, entry_lba: int) -> bytes:
        h = bytearray(SECTOR)
        h[0:8] = b"EFI PART"
        struct.pack_into("<III", h, 8, 0x00010000, 92, 0)
        struct.pack_into("<QQQ", h, 24, my_lba, alt_lba, first_usable)
        struct.pack_into("<Q", h, 48, last_usable)
        h[56:72] = disk_guid_b
        struct.pack_into("<Q", h, 72, entry_lba)
        struct.pack_into("<II", h, 80, ENTRIES, ENTRY_SIZE)
        struct.pack_into("<I", h, 88, array_crc)
        struct.pack_into("<I", h, 16, binascii.crc32(bytes(h[:92])) & 0xFFFFFFFF)
        return bytes(h)

    img = bytearray(DISK_SECTORS * SECTOR)
    mbr = bytearray(SECTOR)
    mbr[446 + 4] = 0xEE
    struct.pack_into("<I", mbr, 446 + 8, 1)
    struct.pack_into("<I", mbr, 446 + 12, DISK_SECTORS - 1)
    mbr[510] = 0x55
    mbr[511] = 0xAA
    img[0:SECTOR] = mbr
    img[SECTOR:2 * SECTOR] = header(1, DISK_SECTORS - 1, 2)
    img[2 * SECTOR:(2 + ARRAY_SECTORS) * SECTOR] = entries

    bak_entries_lba = DISK_SECTORS - 1 - ARRAY_SECTORS
    img[bak_entries_lba * SECTOR:DISK_SECTORS * SECTOR] = entries + header(DISK_SECTORS - 1, 1, bak_entries_lba)

    p1_off = p1_first * SECTOR
    img[p1_off:p1_off + len(deep_img)] = deep_img
    p2_off = p2_first * SECTOR
    img[p2_off:p2_off + len(rw_img)] = rw_img

    out_img = out_dir / "target_gpt_port2.img"
    out_img.write_bytes(img)
    decoy_img = out_dir / "decoy_fat_port5.img"
    decoy_img.write_bytes(rw_img)

    # 独立 Python 回读校验（第二台仪器：uuid + crc32）
    back = out_img.read_bytes()
    bh = back[SECTOR:2 * SECTOR]
    assert bh[:8] == b"EFI PART"
    want_hcrc = struct.unpack_from("<I", bh, 16)[0]
    hcopy = bytearray(bh[:92])
    struct.pack_into("<I", hcopy, 16, 0)
    assert (binascii.crc32(hcopy) & 0xFFFFFFFF) == want_hcrc
    b_ents = back[2 * SECTOR:(2 + ARRAY_SECTORS) * SECTOR]
    assert (binascii.crc32(b_ents) & 0xFFFFFFFF) == array_crc
    got_guid = uuid.UUID(bytes_le=bytes(b_ents[16:32]))
    assert str(got_guid).upper() == PART1_GUID_STR

    volid = struct.unpack_from("<I", deep_img, 67)[0]
    # 从 BPB 读目标卷总扇区数（FAT32 优先 BPB_TotSec32 偏移 32，非零则用 32 位字段）
    t32 = struct.unpack_from("<I", deep_img, 32)[0]
    t16 = struct.unpack_from("<H", deep_img, 19)[0]
    target_total_sectors = t32 if t32 else t16
    decoy_total_bytes = (struct.unpack_from("<I", rw_img, 32)[0] or struct.unpack_from("<H", rw_img, 19)[0]) * SECTOR

    assert target_total_sectors * SECTOR == len(deep_img), "BPB total sectors differs from image size"
    return {
        "gpt_img": str(out_img),
        "decoy_img": str(decoy_img),
        "p1_first": p1_first,
        "p1_last": p1_last,
        "p1_guid": PART1_GUID_STR,
        "missing_guid": MISSING_GUID_STR,
        "target_bytes": target_total_sectors * SECTOR,
        "decoy_bytes": decoy_total_bytes,
        "volid_hex": f"{volid:08X}",
    }


def build_boot_disk(out_dir: Path, name: str, elf: Path, cmdline: str | None) -> Path:
    body = (ROOT / "boot/limine.conf").read_bytes()
    if cmdline is not None:
        needle = b"    kernel_path: boot():/boot/aurora.bin\n"
        assert body.count(needle) == 1, "kernel_path line anchor not unique in limine.conf"
        body = body.replace(needle, needle + f"    cmdline: {cmdline}\n".encode("ascii"))
    node = esp_image.Node("/", children={
        "EFI": esp_image.Node("EFI", children={
            "BOOT": esp_image.Node("BOOT", children={
                "BOOTX64.EFI": esp_image.Node("BOOTX64.EFI", data=(aurora.TOOLS / "limine-bin" / "BOOTX64.EFI").read_bytes()),
            }),
        }),
        "boot": esp_image.Node("boot", children={
            "aurora.bin": esp_image.Node("aurora.bin", data=elf.read_bytes()),
        }),
        "limine.conf": esp_image.Node("limine.conf", data=body),
    })
    img, back = esp_image.build_disk(node, 262144, 524288)
    assert back.get("/limine.conf") == body
    p = out_dir / name
    p.write_bytes(img)
    return p


def run_qemu_case(out_dir: Path, name: str, boot_disk: Path, gpt_img: str, decoy_img: str, timeout_s: int = 90) -> str:
    code = Path("/usr/share/OVMF/OVMF_CODE_4M.fd")
    tpl = Path("/usr/share/OVMF/OVMF_VARS_4M.fd")
    assert code.is_file() and tpl.is_file(), "OVMF firmware missing"
    vars_run = out_dir / f"{name}-vars.fd"
    vars_run.write_bytes(tpl.read_bytes())
    serial = out_dir / f"{name}.serial.log"
    serial.unlink(missing_ok=True)
    qemu = str(aurora.QEMU)
    vnc_port = 5900 + ((uuid.uuid4().int) % 50)
    cmd = [
        qemu, "-M", "q35", "-m", "512M", "-smp", "2", "-cpu", "host", "-accel", "kvm",
        "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
        "-drive", f"if=pflash,format=raw,file={vars_run}",
        "-drive", f"format=raw,file={boot_disk}",
        "-drive", f"if=ide,index={GPT_PORT},format=raw,file={gpt_img}",
        "-drive", f"if=ide,index={DECOY_PORT},format=raw,file={decoy_img}",
        "-serial", f"file:{serial}",
        "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        "-display", "none", "-vnc", f"127.0.0.1:{vnc_port}", "-no-reboot", "-monitor", "none",
    ]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        deadline = time.time() + timeout_s
        seen = False
        while time.time() < deadline:
            if serial.exists():
                txt = serial.read_text(encoding="utf-8", errors="replace")
                if "desktop-ui: ready" in txt or "panic" in txt.lower() or "boot-invalid" in txt:
                    seen = True
                    break
            time.sleep(1.0)
        time.sleep(3.0)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
    txt = serial.read_text(encoding="utf-8", errors="replace") if serial.exists() else ""
    print(f"[{name}] seen_boot_marker={seen} serial_bytes={len(txt.encode())}")
    return txt


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--elf", type=Path, default=None)
    ap.add_argument("--workdir", type=Path, default=aurora.BUILD / "partuuid-verify")
    ap.add_argument("--cases", default="ABCD")
    args = ap.parse_args()

    elf = args.elf if args.elf else aurora.do_build(["desktop-ui", "ps2-kbd"])
    args.workdir.mkdir(parents=True, exist_ok=True)
    info = build_gpt_disk(args.workdir)
    print("GPT fixture built:", info)

    failures = []
    if "A" in args.cases:
        t = run_qemu_case(args.workdir, "caseA_partuuid", build_boot_disk(args.workdir, "bootA.img", elf, f"root=PARTUUID={info['p1_guid']}"), info["gpt_img"], info["decoy_img"])
        c1 = f"root-resolve: ok kind=PARTUUID port={GPT_PORT} base={info['p1_first']} last={info['p1_last']} partuuid={info['p1_guid']}" in t
        c2 = f"文件系统回填 FAT32 根卷 总容量={info['target_bytes']}B" in t
        c3 = f"总容量={info['decoy_bytes']}B" not in t
        c4 = "desktop-ui: ready" in t and "panic" not in t.lower() and "#DF" not in t and "[fatal]" not in t
        print(f"caseA: root_line={c1} vol_bytes={c2} not_decoy={c3} clean_ready={c4}")
        if not (c1 and c2 and c3 and c4):
            failures.append("A")

    if "B" in args.cases:
        t = run_qemu_case(args.workdir, "caseB_missing", build_boot_disk(args.workdir, "bootB.img", elf, f"root=PARTUUID={info['missing_guid']}"), info["gpt_img"], info["decoy_img"])
        c1 = "root-resolve: FAILED reason=NotFound" in t
        c2 = "root-resolve: ok" not in t
        c3 = f"总容量={info['decoy_bytes']}B" not in t and f"总容量={info['target_bytes']}B" not in t
        c4 = "desktop-ui: ready" in t and "panic" not in t.lower() and "#DF" not in t
        print(f"caseB: fail_closed_log={c1} no_ok={c2} decoy_not_mounted={c3} clean_ready={c4}")
        if not (c1 and c2 and c3 and c4):
            failures.append("B")

    if "C" in args.cases:
        t = run_qemu_case(args.workdir, "caseC_default", build_boot_disk(args.workdir, "bootC.img", elf, None), info["gpt_img"], info["decoy_img"])
        c1 = "root-resolve:" not in t
        c2 = f"文件系统回填 FAT32 根卷 总容量={info['decoy_bytes']}B" in t
        c3 = "desktop-ui: ready" in t
        print(f"caseC: no_root_resolve_log={c1} default_port5_decoy_mounted={c2} ready={c3}")
        if not (c1 and c2 and c3):
            failures.append("C")

    if "D" in args.cases:
        t = run_qemu_case(args.workdir, "caseD_volid", build_boot_disk(args.workdir, "bootD.img", elf, f"root=UUID={info['volid_hex']}"), info["gpt_img"], info["decoy_img"])
        c1 = f"root-resolve: ok kind=FATUUID port={GPT_PORT} has_part=true base={info['p1_first']}" in t
        c2 = f"文件系统回填 FAT32 根卷 总容量={info['target_bytes']}B" in t
        c3 = "desktop-ui: ready" in t
        print(f"caseD: volid_ok={c1} vol_bytes={c2} ready={c3}")
        if not (c1 and c2 and c3):
            failures.append("D")

    if failures:
        print("FAILED CASES:", failures)
        return 1
    print("ALL REQUESTED PARTUUID ROOT CASES PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main())
