#!/usr/bin/env python3
"""ADR-896 S3.2：Ring3 安装工具链（mkfs.aurora / parttool / aurora-install）宿主机第二仪器。

不调用 Rust 共享库来解释盘面：在本文件内独立重算
  * 保护性 MBR / 主备 GPT 头 / 条目数组 CRC32 / 分区 GUID（seed=0x32 与 0x51）；
  * AuroraFS 12 扇区新卷格式（CRC32C、FNV-1a 路径哈希、双代 superblock/记录/根）；
  * 探针 ESP payload；
  * FNV-1a 确认摘要（mkfs / part / install 三个域）；
  * FAT32 根目录文件读取（校验 /w 下备份头/数据与 ESP.IMG）；
并与 QEMU 结束后的 `install-target.img`、`fat32-rw.img` 及串口日志逐项对账。

用法（Linux/WSL2 仓库根目录）：
    python3 tools/verify_install_tool.py \
        --log build/run-XXXX.log \
        --target build/install-target.img \
        --fat build/fat32-rw.img
"""
from __future__ import annotations

import argparse
import re
import struct
import sys
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "build"

DISK_SECTORS = 32768
ESP_SECTORS = 4096
ROOT_SECTORS = 2048
ESP_FIRST = 2048
ROOT_FIRST = 6144
ESP_IMAGE_LEN = 1024
SERIAL = b"AU32TGT"
FINAL_SEED = 0x51
BACKUP_SEED = 0x32

ESP_TYPE_GUID = bytes.fromhex("28732ac11ff8d211ba4b00a0c93ec93b")
LINUX_DATA_GUID = bytes.fromhex("af3dc60f838472478e793d69d8477de4")
VOLUME_BLOCKS = 2048
FORMAT_SECTORS = 12
BAK_MAGIC = b"AURBAK01"
BAK_HEADER_BYTES = 512
FNV_OFFSET = 0xCBF29CE484222325
FNV_PRIME = 0x100000001B3
MASK64 = (1 << 64) - 1


def fnv1a_update(h: int, data: bytes) -> int:
    for b in data:
        h ^= b
        h = (h * FNV_PRIME) & MASK64
    return h


def fnv1a64(data: bytes) -> int:
    return fnv1a_update(FNV_OFFSET, data)


def token_mix(tag: bytes, serial: bytes, a: int, b: int) -> int:
    h = fnv1a_update(FNV_OFFSET, tag)
    h = fnv1a_update(h, b":")
    h = fnv1a_update(h, serial)
    h = fnv1a_update(h, b":")
    h = fnv1a_update(h, struct.pack("<I", a))
    h = fnv1a_update(h, struct.pack("<I", b))
    return h


def mkfs_token(serial: bytes, blocks: int) -> int:
    return token_mix(b"mkfs", serial, blocks, blocks)


def part_token(serial: bytes, esp: int, root: int) -> int:
    return token_mix(b"part", serial, esp, root)


def install_token(serial: bytes, esp: int, root: int) -> int:
    return token_mix(b"install", serial, esp, root)


def derive_guid(seed: int, salt: int) -> bytes:
    a = fnv1a64(struct.pack("<QQ", seed, salt))
    b = fnv1a64(struct.pack("<QQQ", seed, salt, a))
    out = bytearray(struct.pack("<QQ", a, b))
    out[7] = (out[7] & 0x0F) | 0x40
    out[8] = (out[8] & 0x3F) | 0x80
    return bytes(out)


def crc32_ieee(data: bytes) -> int:
    # 与 gpt.rs 的按位 CRC32（多项式 0xEDB88320，初值/终值取反）一致。
    return zlib.crc32(data) & 0xFFFFFFFF


def crc32c(data: bytes) -> int:
    crc = 0xFFFFFFFF
    for b in data:
        crc ^= b
        for _ in range(8):
            crc = ((crc >> 1) ^ 0x82F63B78) if (crc & 1) else (crc >> 1)
    return (~crc) & 0xFFFFFFFF


def put32(buf: bytearray, off: int, val: int) -> None:
    buf[off:off + 4] = struct.pack("<I", val & 0xFFFFFFFF)


def put64(buf: bytearray, off: int, val: int) -> None:
    buf[off:off + 8] = struct.pack("<Q", val & MASK64)


def make_entry(type_guid: bytes, unique_guid: bytes, first: int, last: int, name: str) -> bytes:
    e = bytearray(128)
    e[0:16] = type_guid
    e[16:32] = unique_guid
    put64(e, 32, first)
    put64(e, 40, last)
    put64(e, 48, 0)
    units = name.encode("utf-16-le")
    if len(units) > 72:
        raise ValueError("partition name too long")
    e[56:56 + len(units)] = units
    return bytes(e)


def make_gpt_sectors(disk_sectors: int, seed: int,
                     esp_sectors: int = ESP_SECTORS, root_sectors: int = ROOT_SECTORS) -> dict[int, bytes]:
    """独立装配 GPT 写出的全部扇区（LBA 0..33 + 末尾 33 扇区）。"""
    if root_sectors != VOLUME_BLOCKS:
        raise ValueError("root geometry")
    esp_last = ESP_FIRST + esp_sectors - 1
    root_first = ((esp_last + 1) + 2047) // 2048 * 2048
    root_last = root_first + root_sectors - 1
    first_usable = 34
    last_usable = disk_sectors - 34
    backup_array = disk_sectors - 33
    backup_header = disk_sectors - 1
    disk_guid = derive_guid(seed, 0)
    esp = make_entry(ESP_TYPE_GUID, derive_guid(seed, 1), ESP_FIRST, esp_last, "Aurora ESP")
    root = make_entry(LINUX_DATA_GUID, derive_guid(seed, 2), root_first, root_last, "AuroraFS")
    arr = bytearray(128 * 128)
    arr[0:128] = esp
    arr[128:256] = root
    array_crc = crc32_ieee(bytes(arr))
    if len(arr) != 32 * 512:
        raise ValueError("entry array size")

    def header(my_lba: int, alt_lba: int, entry_lba: int) -> bytes:
        h = bytearray(512)
        h[0:8] = b"EFI PART"
        put32(h, 8, 0x00010000)
        put32(h, 12, 92)
        put64(h, 24, my_lba)
        put64(h, 32, alt_lba)
        put64(h, 40, first_usable)
        put64(h, 48, last_usable)
        h[56:72] = disk_guid
        put64(h, 72, entry_lba)
        put32(h, 80, 128)
        put32(h, 84, 128)
        put32(h, 88, array_crc)
        put32(h, 16, crc32_ieee(bytes(h[:92])))
        return bytes(h)

    mbr = bytearray(512)
    mbr[446] = 0
    mbr[447:450] = bytes([0x00, 0x02, 0x00])
    mbr[450] = 0xEE
    mbr[451:454] = b"\xff\xff\xff"
    put32(mbr, 454, 1)
    put32(mbr, 458, min(disk_sectors - 1, 0xFFFFFFFF))
    mbr[510:512] = b"\x55\xaa"

    sectors: dict[int, bytes] = {0: bytes(mbr)}
    sectors[1] = header(1, backup_header, 2)
    for i in range(32):
        sectors[2 + i] = bytes(arr[i * 512:(i + 1) * 512])
    for i in range(32):
        sectors[backup_array + i] = bytes(arr[i * 512:(i + 1) * 512])
    sectors[backup_header] = header(backup_header, 1, backup_array)
    return sectors


def seal_sector(out: bytearray) -> None:
    put32(out, 508, crc32c(bytes(out[:508])))


def fill_superblock(slot: int, gen: int, root_lba: int, root_gen: int, snapshot: int = 0,
                    parent: int = 0) -> bytes:
    s = bytearray(512)
    s[0:8] = b"AURORAFS"
    struct.pack_into("<HH", s, 8, 1, 512)
    put32(s, 12, 0)
    put64(s, 16, gen)
    put64(s, 24, root_lba)
    put64(s, 32, root_gen)
    put64(s, 40, snapshot)
    put64(s, 48, parent)
    seal_sector(s)
    return bytes(s)


def fill_record(slot: int, gen: int, used: int, occupied: list[int]) -> bytes:
    s = bytearray(512)
    s[0:8] = b"AURORAAL"
    struct.pack_into("<HH", s, 8, 2, 512)
    s[12] = slot
    put64(s, 16, gen)
    put32(s, 24, used)
    for i, word in enumerate(occupied):
        put64(s, 32 + i * 8, word)
    seal_sector(s)
    return bytes(s)


def fill_manifest(tree_lba: int, entry_count: int) -> bytes:
    s = bytearray(512)
    s[0:8] = b"AURORAN\x00"
    struct.pack_into("<HH", s, 8, 1, 512)
    put64(s, 16, tree_lba)
    put64(s, 24, entry_count)
    seal_sector(s)
    return bytes(s)


def fill_root_header(gen: int, tree_lba: int) -> bytes:
    manifest = fill_manifest(tree_lba, 1)
    payload_crc = crc32c(manifest)
    s = bytearray(512)
    s[0:8] = b"AURORAD\x00"
    struct.pack_into("<HH", s, 8, 1, 512)
    put64(s, 16, gen)
    put32(s, 24, 512)
    put32(s, 28, 1)
    put32(s, 32, payload_crc)
    seal_sector(s)
    return bytes(s)


def fill_inode() -> bytes:
    s = bytearray(512)
    s[0:8] = b"AURORAI\x00"
    struct.pack_into("<H", s, 8, 1)
    s[10] = 1
    struct.pack_into("<H", s, 12, 1)
    put64(s, 16, 0)
    put64(s, 24, 0)
    s[32] = ord("/")
    seal_sector(s)
    return bytes(s)


def fill_tree(inode_lba: int) -> bytes:
    s = bytearray(512)
    s[0:8] = b"AURORAB\x00"
    struct.pack_into("<H", s, 8, 1)
    s[10] = 0
    s[11] = 0
    struct.pack_into("<H", s, 12, 1)
    put64(s, 16, fnv1a64(b"/"))
    put64(s, 136, inode_lba)
    seal_sector(s)
    return bytes(s)


def make_format_sectors() -> list[bytes]:
    occupied = [0, 0, 0, 0]
    for block in range(FORMAT_SECTORS):
        occupied[block // 64] |= 1 << (block % 64)
    return [
        fill_superblock(0, 1, 6, 1),              # LBA 0: 旧根 A
        fill_superblock(0, 2, 4, 2),              # LBA 1: 新根 B
        fill_record(0, 1, FORMAT_SECTORS, occupied),  # LBA 2
        fill_record(1, 2, FORMAT_SECTORS, occupied),  # LBA 3
        fill_root_header(2, 11),                  # LBA 4: ROOT_B 头 / tree B=11
        fill_manifest(11, 1),                     # LBA 5: ROOT_B payload
        fill_root_header(1, 9),                   # LBA 6: ROOT_A 头 / tree A=9
        fill_manifest(9, 1),                      # LBA 7: ROOT_A payload
        fill_inode(),                             # LBA 8: inode A
        fill_tree(8),                             # LBA 9: tree A -> inode 8
        fill_inode(),                             # LBA 10: inode B
        fill_tree(10),                            # LBA 11: tree B -> inode 10
    ]


def expected_esp_payload() -> bytes:
    payload = bytearray(ESP_IMAGE_LEN)
    magic = b"AURESP32"
    for i in range(ESP_IMAGE_LEN):
        payload[i] = magic[i] if i < 8 else ((i * 7 + 0x3A) & 0xFF)
    return bytes(payload)


def expected_disk() -> bytes:
    disk = bytearray(DISK_SECTORS * 512)
    for lba, sec in make_gpt_sectors(DISK_SECTORS, FINAL_SEED).items():
        disk[lba * 512:(lba + 1) * 512] = sec
    fmt = make_format_sectors()
    for i, sec in enumerate(fmt):
        lba = ROOT_FIRST + i
        disk[lba * 512:(lba + 1) * 512] = sec
    disk[ESP_FIRST * 512:ESP_FIRST * 512 + ESP_IMAGE_LEN] = expected_esp_payload()
    return bytes(disk)


def verify_target_disk(disk: bytes) -> tuple[bool, list[str]]:
    bad: list[str] = []
    if len(disk) != DISK_SECTORS * 512:
        return False, [f"target 大小不对: {len(disk)}"]
    # 逐字段检查（报错可读），再整盘字节对账（零区域也不能被写脏）。
    if len(make_format_sectors()) != FORMAT_SECTORS:
        bad.append("内部 format 扇区数不对")
    # MBR
    mbr = disk[0:512]
    if mbr[510:512] != b"\x55\xaa" or mbr[450] != 0xEE:
        bad.append("保护性 MBR 签名/类型不对")
    if struct.unpack_from("<I", mbr, 454)[0] != 1 or struct.unpack_from("<I", mbr, 458)[0] != DISK_SECTORS - 1:
        bad.append("保护性 MBR 起始/总扇区不对")
    # 主/备 GPT 头
    for lba, alt, entry_lba, label in (
        (1, DISK_SECTORS - 1, 2, "主"),
        (DISK_SECTORS - 1, 1, DISK_SECTORS - 33, "备"),
    ):
        h = disk[lba * 512:(lba + 1) * 512]
        if h[:8] != b"EFI PART":
            bad.append(f"{label} GPT 签名不对")
            continue
        if struct.unpack_from("<I", h, 12)[0] != 92:
            bad.append(f"{label} GPT 头大小不对")
        got_crc = struct.unpack_from("<I", h, 16)[0]
        zeroed = bytearray(h[:92])
        zeroed[16:20] = b"\x00\x00\x00\x00"
        if crc32_ieee(bytes(zeroed)) != got_crc:
            bad.append(f"{label} GPT 头 CRC 不对")
        if (struct.unpack_from("<Q", h, 24)[0] != lba
                or struct.unpack_from("<Q", h, 32)[0] != alt
                or struct.unpack_from("<Q", h, 72)[0] != entry_lba):
            bad.append(f"{label} GPT my/alternate/entry_lba 不对")
        if (struct.unpack_from("<Q", h, 40)[0] != 34
                or struct.unpack_from("<Q", h, 48)[0] != DISK_SECTORS - 34):
            bad.append(f"{label} GPT usable 区间不对")
        if h[56:72] != derive_guid(FINAL_SEED, 0):
            bad.append(f"{label} GPT disk_guid 不对")
        if struct.unpack_from("<II", h, 80) != (128, 128):
            bad.append(f"{label} GPT 条目数/宽不对")
    arr = disk[2 * 512:34 * 512]
    arr_crc = crc32_ieee(arr)
    if disk[32735 * 512:32767 * 512] != arr:
        bad.append("备份条目数组与主数组不一致")
    h1 = disk[512:1024]
    if struct.unpack_from("<I", h1, 88)[0] != arr_crc:
        bad.append("主数组 CRC 字段不对")
    if len(arr) != 16384:
        bad.append("主数组长度不对")
    for idx, (typ, ug, first, last, name) in enumerate((
        (ESP_TYPE_GUID, derive_guid(FINAL_SEED, 1), ESP_FIRST, ESP_FIRST + ESP_SECTORS - 1, "Aurora ESP"),
        (LINUX_DATA_GUID, derive_guid(FINAL_SEED, 2), ROOT_FIRST, ROOT_FIRST + ROOT_SECTORS - 1, "AuroraFS"),
    )):
        e = arr[idx * 128:(idx + 1) * 128]
        if e[:16] != typ or e[16:32] != ug:
            bad.append(f"分区 {idx} 类型/唯一 GUID 不对")
        if (struct.unpack_from("<Q", e, 32)[0] != first
                or struct.unpack_from("<Q", e, 40)[0] != last
                or struct.unpack_from("<Q", e, 48)[0] != 0):
            bad.append(f"分区 {idx} 起止/属性不对")
        want_name = name.encode("utf-16-le") + b"\x00" * (72 - len(name) * 2)
        if e[56:128] != want_name:
            bad.append(f"分区 {idx} 名字不对")
    if any(arr[256:]):
        bad.append("分区条目 2..127 不为零")
    if disk[ESP_FIRST * 512:ESP_FIRST * 512 + ESP_IMAGE_LEN] != expected_esp_payload():
        bad.append("ESP payload 1024B 不符")
    exp = expected_disk()
    if disk != exp:
        for lba in range(DISK_SECTORS):
            if disk[lba * 512:(lba + 1) * 512] != exp[lba * 512:(lba + 1) * 512]:
                bad.append(f"整盘字节首次差异在 LBA {lba}")
                break
    return (not bad, bad)


def parse_backup(header: bytes, data: bytes) -> tuple[dict, list[str]]:
    bad: list[str] = []
    if len(header) != BAK_HEADER_BYTES:
        return {}, [f"备份头长度 {len(header)} != 512"]
    if header[:8] != BAK_MAGIC:
        bad.append("备份头魔数不对")
    seg_count = struct.unpack_from("<I", header, 8)[0]
    flags = struct.unpack_from("<I", header, 12)[0]
    if flags != 0:
        bad.append("备份头 flags 非零")
    if seg_count not in (1, 2):
        bad.append(f"备份段数 {seg_count} 非法")
        return {}, bad
    segs = [(struct.unpack_from("<Q", header, 16)[0], struct.unpack_from("<I", header, 24)[0])]
    if seg_count == 2:
        segs.append((struct.unpack_from("<Q", header, 32)[0], struct.unpack_from("<I", header, 40)[0]))
    total = struct.unpack_from("<I", header, 48)[0]
    nonzero = struct.unpack_from("<I", header, 52)[0]
    bitmap = header[56:120]
    if total != sum(c for _, c in segs) or total == 0 or total > 512:
        bad.append(f"备份总扇区 {total} 与段表不符")
    if any(header[120:]):
        bad.append("备份头保留区非零")
    if nonzero != sum(bin(b).count("1") for b in bitmap):
        bad.append("备份 nonzero 与位图不符")
    if total <= 512:
        for bit in range(total, 512):
            if (bitmap[bit // 8] >> (bit % 8)) & 1:
                bad.append(f"位图越过总扇区 bit={bit}")
                break
    if len(data) != nonzero * 512:
        bad.append(f"备份数据长度 {len(data)} != {nonzero}*512")
    raw = bytearray()
    pos = 0
    for i in range(total):
        if (bitmap[i // 8] >> (i % 8)) & 1:
            raw += data[pos:pos + 512]
            pos += 512
        else:
            raw += b"\x00" * 512
    parsed = {"segs": segs, "total": total, "nonzero": nonzero, "bitmap": bitmap, "raw": bytes(raw)}
    return parsed, bad


def verify_backup(header: bytes, data: bytes, exp_segs: list[tuple[int, int]],
                  expected_sector_bytes: bytes, label: str) -> tuple[bool, list[str]]:
    parsed, bad = parse_backup(header, data)
    if not parsed:
        return False, [f"{label}: " + e for e in bad]
    if parsed["segs"] != exp_segs:
        bad.append(f"{label}: 段表 {parsed['segs']} != {exp_segs}")
    if len(parsed["raw"]) != len(expected_sector_bytes):
        bad.append(f"{label}: 重建长度 {len(parsed['raw'])} != {len(expected_sector_bytes)}")
    elif parsed["raw"] != expected_sector_bytes:
        bad.append(f"{label}: 重建扇区内容不符")
    return (not bad, [f"{label}: {e}" for e in bad])


def read_fat32_root_files(img: bytes) -> tuple[dict[str, bytes], list[str]]:
    bad: list[str] = []
    if len(img) < 512:
        return {}, ["FAT 镜像过短"]
    if struct.unpack_from("<H", img, 11)[0] != 512:
        bad.append("FAT 扇区大小不是 512")
    spc = img[13]
    rsv = struct.unpack_from("<H", img, 14)[0]
    nfats = img[16]
    spf = struct.unpack_from("<I", img, 36)[0]
    root_cl = struct.unpack_from("<I", img, 44)[0]
    if spc == 0 or nfats == 0:
        return {}, bad + ["FAT BPB 非法"]
    fat_off = rsv * 512
    data_off = (rsv + nfats * spf) * 512
    cl_bytes = spc * 512

    def cl_next(c: int) -> int:
        off = fat_off + c * 4
        return struct.unpack_from("<I", img, off)[0] & 0x0FFFFFFF

    def chain(c: int) -> list[int]:
        out = []
        seen = set()
        while 2 <= c < 0x0FFFFFF8:
            if c in seen or len(out) > 10000:
                break
            seen.add(c)
            out.append(c)
            c = cl_next(c)
        return out

    def read_file(cl: int, size: int) -> bytes:
        if size == 0:
            return b""
        out = bytearray()
        for c in chain(cl):
            off = data_off + (c - 2) * cl_bytes
            out += img[off:off + cl_bytes]
            if len(out) >= size:
                break
        return bytes(out[:size])

    root_bytes = bytearray()
    for c in chain(root_cl):
        off = data_off + (c - 2) * cl_bytes
        root_bytes += img[off:off + cl_bytes]
    files: dict[str, bytes] = {}
    for i in range(len(root_bytes) // 32):
        e = root_bytes[i * 32:(i + 1) * 32]
        first = e[0]
        if first == 0:
            break
        if first == 0xE5 or (e[11] & 0x0F) == 0x0F:
            continue
        raw8 = e[0:8].decode("latin1").rstrip(" ")
        raw3 = e[8:11].decode("latin1").rstrip(" ")
        name = raw8 + (("." + raw3) if raw3 else "")
        cl = (struct.unpack_from("<H", e, 20)[0] << 16) | struct.unpack_from("<H", e, 26)[0]
        size = struct.unpack_from("<I", e, 28)[0]
        files[name] = read_file(cl, size)
    return files, bad


def ordered_range_bytes(sector_map: dict[int, bytes], segs: list[tuple[int, int]]) -> bytes:
    out = bytearray()
    for start, count in segs:
        for j in range(count):
            out += sector_map.get(start + j, b"\x00" * 512)
    return bytes(out)


def verify_fat(fat_img: bytes) -> tuple[bool, list[str]]:
    files, bad = read_fat32_root_files(fat_img)
    if bad:
        return False, bad
    required = {
        "GPTBAK.BIN", "GPTBAK.DAT", "ROOTBAK.BIN", "ROOTBAK.DAT",
        "ESPBAK.BIN", "ESPBAK.DAT", "MKFSBAK.BIN", "MKFSBAK.DAT", "ESP.IMG",
    }
    missing = sorted(required - set(files))
    if missing:
        return False, [f"FAT /w 缺文件: {missing}"]

    fmt = make_format_sectors()
    fmt_raw = b"".join(fmt)
    zeros12 = b"\x00" * (12 * 512)
    gpt_backup_map = make_gpt_sectors(DISK_SECTORS, BACKUP_SEED)
    gpt_segs = [(0, 34), (DISK_SECTORS - 33, 33)]
    gpt_expected = ordered_range_bytes(gpt_backup_map, gpt_segs)

    checks = [
        ("GPTBAK", files["GPTBAK.BIN"], files["GPTBAK.DAT"], gpt_segs, gpt_expected),
        ("ROOTBAK", files["ROOTBAK.BIN"], files["ROOTBAK.DAT"], [(ROOT_FIRST, 12)], fmt_raw),
        ("ESPBAK", files["ESPBAK.BIN"], files["ESPBAK.DAT"], [(ESP_FIRST, 12)], zeros12),
        ("MKFSBAK", files["MKFSBAK.BIN"], files["MKFSBAK.DAT"], [(ROOT_FIRST, 12)], zeros12),
    ]
    ok = True
    for label, hdr, dat, segs, exp in checks:
        good, errs = verify_backup(hdr, dat, segs, exp, label)
        if not good:
            ok = False
            bad += errs
    if files["ESP.IMG"] != expected_esp_payload():
        ok = False
        bad.append("FAT /w/ESP.IMG 内容与探针 payload 不符")
    return ok, bad


def verify_log(text: str) -> tuple[bool, list[str]]:
    bad: list[str] = []
    for mode in (1, 2, 3):
        anchor = f"install-probe: mode={mode} 等完=true 读完=true done=true status=0 回收=true"
        if anchor not in text:
            bad.append(f"缺串口锚点: {anchor}")
    if "install-probe: 判据 根流程=true guest拒=true dev只读=true ⇒ true" not in text:
        bad.append("缺 install-probe 判据全真锚点")
    if "t_install_tools -> ok" not in text:
        bad.append("t_install_tools 未 ok")
    if re.search(r"\[FAIL\].*t_install_tools", text):
        bad.append("串口出现 t_install_tools FAIL")
    if "install-probe: 根流程=false" in text or "install-probe: 判据 根流程=false" in text:
        bad.append("install-probe 根流程判据为 false")
    if "guest(无CAP_DEV)=true 码=-4/-4/-4/-4" not in text:
        bad.append("缺 guest 无 CAP_DEV 全拒锚点")
    if "dev(仅CAP_DEV)=true 码=0/0/-4/-4 枚举=4" not in text:
        bad.append("缺 dev-only 只读锚点")
    m = re.search(r"install-probe: 根流程=.*? 令牌=true\(([0-9a-f]{16}),([0-9a-f]{16}),([0-9a-f]{16})\)", text)
    if not m:
        bad.append("缺三确认令牌锚点")
    else:
        got = tuple(int(x, 16) for x in m.groups())
        exp = (
            mkfs_token(SERIAL, VOLUME_BLOCKS),
            part_token(SERIAL, ESP_SECTORS, ROOT_SECTORS),
            install_token(SERIAL, ESP_SECTORS, ROOT_SECTORS),
        )
        if got != exp:
            bad.append(f"确认令牌不符: got={tuple(f'{x:016x}' for x in got)} exp={tuple(f'{x:016x}' for x in exp)}")
    ms = re.search(r"serial=\(([0-9a-f]{16}),([0-9a-f]{16})\)", text)
    if not ms:
        bad.append("缺 serial 槽位锚点")
    else:
        raw = struct.pack("<QQ", int(ms.group(1), 16), int(ms.group(2), 16)).rstrip(b"\x00")
        if raw != SERIAL:
            bad.append(f"serial 槽位不符: {raw!r} != {SERIAL!r}")
    mb = re.search(r"备份=([0-9]+)/([0-9]+)/([0-9]+)/([0-9]+)", text)
    if not mb:
        bad.append("缺备份尺寸锚点")
    else:
        got = tuple(int(x) for x in mb.groups())
        if got != (512 + 5 * 512, 512 + 12 * 512, 512, 512):
            bad.append(f"备份尺寸不符: {got}")
    if " dev=3/32768 " not in text:
        bad.append("缺 dev=3/32768 锚点")
    if "枚举=4" not in text:
        bad.append("缺枚举=4 锚点")
    return (not bad, bad)


def self_test_mutants(log_text: str, disk: bytes, fat: bytes) -> tuple[bool, list[str]]:
    bad: list[str] = []
    # 1) 日志里改坏一个 token 字符
    m = re.search(r"令牌=true\(([0-9a-f]{16})", log_text)
    if m:
        h = m.group(1)
        mut = log_text.replace(h, ("0" if h[0] != "0" else "1") + h[1:], 1)
        ok, _ = verify_log(mut)
        if ok:
            bad.append("日志 token 变异未被判红")
    else:
        bad.append("自测找不到日志 token")
    # 2) 盘面改坏 GPT 头 CRC 字段 / 根格式字节 / ESP payload
    for label, off in (("GPT头", 512 + 52), ("根卷", ROOT_FIRST * 512 + 10),
                       ("ESP", ESP_FIRST * 512 + 16), ("零区", 10000 * 512 + 7)):
        mut = bytearray(disk)
        mut[off] ^= 0xFF
        ok, _ = verify_target_disk(bytes(mut))
        if ok:
            bad.append(f"盘面变异 {label} 未被判红")
    # 3) 备份数据改坏
    files, _ = read_fat32_root_files(fat)
    hdr = files.get("ROOTBAK.BIN", b"")
    dat = bytearray(files.get("ROOTBAK.DAT", b""))
    if len(dat) >= 512:
        dat[0] ^= 1
        ok, _ = verify_backup(hdr, bytes(dat), [(ROOT_FIRST, 12)], b"".join(make_format_sectors()), "ROOTBAK")
        if ok:
            bad.append("备份数据变异未被判红")
        mut_hdr = bytearray(hdr)
        mut_hdr[0] ^= 1
        ok, _ = verify_backup(bytes(mut_hdr), bytes(files["ROOTBAK.DAT"]),
                              [(ROOT_FIRST, 12)], b"".join(make_format_sectors()), "ROOTBAK")
        if ok:
            bad.append("备份头变异未被判红")
    else:
        bad.append("自测找不到 ROOTBAK")
    return (not bad, bad)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--log", type=Path, default=None,
                    help="QEMU 串口日志（默认取 build/run-*.log 中最后一个含 install-probe 的）")
    ap.add_argument("--target", type=Path, default=BUILD / "install-target.img")
    ap.add_argument("--fat", type=Path, default=BUILD / "fat32-rw.img")
    args = ap.parse_args()

    log_path = args.log
    if log_path is None:
        cands = []
        for p in BUILD.glob("run-*.log"):
            try:
                if "install-probe:" in p.read_text(encoding="utf-8", errors="replace"):
                    cands.append(p)
            except OSError:
                pass
        if not cands:
            print("找不到含 install-probe 的串口日志")
            return 1
        log_path = max(cands, key=lambda p: p.stat().st_mtime)
    for p in (log_path, args.target, args.fat):
        if not p.is_file():
            print(f"缺文件: {p}")
            return 1

    log_text = log_path.read_text(encoding="utf-8", errors="replace")
    disk = args.target.read_bytes()
    fat = args.fat.read_bytes()

    failures: list[str] = []
    ok_log, bad_log = verify_log(log_text)
    failures += bad_log
    ok_disk, bad_disk = verify_target_disk(disk)
    failures += bad_disk
    ok_fat, bad_fat = verify_fat(fat)
    failures += bad_fat
    ok_self, bad_self = self_test_mutants(log_text, disk, fat)
    failures += bad_self

    fmt_digest = fnv1a64(b"".join(make_format_sectors()))
    print(f"log={log_path} ok={ok_log}")
    print(f"target={args.target} ok={ok_disk} bytes={len(disk)}")
    print(f"fat={args.fat} ok={ok_fat} bytes={len(fat)}")
    print(f"format_digest={fmt_digest:016x} (expect eb35329579fe091a)")
    if fmt_digest != 0xEB35329579FE091A:
        failures.append(f"Python format digest {fmt_digest:016x} != eb35329579fe091a")
    print(f"self-test mutants all red: {ok_self}")
    if failures:
        print("FAIL:")
        for f in failures:
            print("  -", f)
        return 1
    print("SUMMARY: PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main())