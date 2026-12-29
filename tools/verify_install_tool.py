#!/usr/bin/env python3
"""ADR-898/896 S3.2：Ring3 安装工具链（mkfs.aurora / parttool / aurora-install）宿主机第二仪器。

不调用 Rust 共享库来解释盘面：在本文件内独立重算
  * 保护性 MBR / 主备 GPT 头 / 条目数组 CRC32 / 分区 GUID（seed=0x51）；
  * AuroraFS 12 扇区新卷格式（CRC32C、FNV-1a 路径哈希、双代 superblock/记录/根）；
  * 探针 ESP payload；
  * FNV-1a 确认摘要（mkfs / part / install 三个域）；
  * FAT32 根目录文件读取，并独立解析 v3 稀疏整盘备份（AURBAK03）重建 16 MiB 盘面；
  * 最终盘面：GPT 未改、ESP 已还原为 AURESP32、root 前缀 + mode5 写入的 rootfs 骨架、
    mode6 FULLBAK 重建结果与目标盘逐字节相等。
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
BAK3_MAGIC = b"AURBAK03"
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
    base = expected_disk()
    # 先逐字段检查 GPT/ESP（可读报错），再用基准盘面核对 GPT/ESP/分区外全零区域。
    mbr = disk[0:512]
    if mbr[510:512] != b"\x55\xaa" or mbr[450] != 0xEE:
        bad.append("保护性 MBR 签名/类型不对")
    if struct.unpack_from("<I", mbr, 454)[0] != 1 or struct.unpack_from("<I", mbr, 458)[0] != DISK_SECTORS - 1:
        bad.append("保护性 MBR 起始/总扇区不对")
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
        bad.append("ESP payload 1024B 不符（mode5 显式恢复未还原 AURESP32）")
    # 根卷之前的 GPT/ESP/零区，以及根卷之后到盘尾（含备份 GPT）必须逐字节等于基准盘面。
    boundary = ROOT_FIRST * 512
    if disk[:boundary] != base[:boundary]:
        for lba in range(ROOT_FIRST):
            if disk[lba * 512:(lba + 1) * 512] != base[lba * 512:(lba + 1) * 512]:
                bad.append(f"根卷前盘面差异在 LBA {lba}")
                break
    tail = (ROOT_FIRST + ROOT_SECTORS) * 512
    if disk[tail:] != base[tail:]:
        for lba in range(ROOT_FIRST + ROOT_SECTORS, DISK_SECTORS):
            if disk[lba * 512:(lba + 1) * 512] != base[lba * 512:(lba + 1) * 512]:
                bad.append(f"根卷后盘面差异在 LBA {lba}")
                break
    # 根卷：前 12 扇区中的 4..11 是 mkfs 留下的两代根/树；0..3 被 mode5 写骨架时发布的新代更新，
    # 必须仍是合法 superblock/record 且 CRC32C 正确；骨架文件内容必须真实落在根卷里。
    root = disk[ROOT_FIRST * 512:(ROOT_FIRST + ROOT_SECTORS) * 512]
    fmt = make_format_sectors()
    for i in range(4, FORMAT_SECTORS):
        if root[i * 512:(i + 1) * 512] != fmt[i]:
            bad.append(f"根卷 mkfs 残留扇区 {i} 不符")
    if root[0:8] != b"AURORAFS" or root[512:520] != b"AURORAFS":
        bad.append("根卷 superblock 魔数不对")
    if root[2 * 512:2 * 512 + 8] != b"AURORAAL" or root[3 * 512:3 * 512 + 8] != b"AURORAAL":
        bad.append("根卷分配记录魔数不对")
    for i in range(4):
        sec = root[i * 512:(i + 1) * 512]
        got = struct.unpack_from("<I", sec, 508)[0]
        if crc32c(sec[:508]) != got:
            bad.append(f"根卷元数据扇区 {i} CRC32C 不对")
    if not root[25 * 512:25 * 512 + 14].startswith(b"INIT_SKELETON!"):
        bad.append("根卷缺 rootfs 骨架 /sbin/init 内容")
    if not root[33 * 512:33 * 512 + 17].startswith(b"AURORA-S3.2-MOTD\n"):
        bad.append("根卷缺 rootfs 骨架 /etc/motd 内容")
    if any(root[38 * 512:]):
        bad.append("根卷骨架之后出现非零脏区")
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


def parse_backup_v3(header: bytes, data: bytes) -> tuple[dict, list[str]]:
    """独立解析 AURBAK03 稀疏整段备份：头 512B + 位图 + 非零扇区流。"""
    bad: list[str] = []
    if len(header) != BAK_HEADER_BYTES:
        return {}, [f"v3 备份头长度 {len(header)} != 512"]
    if header[:8] != BAK3_MAGIC:
        return {}, ["v3 备份头魔数不对"]
    start, count, bm_stored, nonzero, checksum, total_len = struct.unpack_from("<QQIIQQ", header, 8)
    if count == 0:
        bad.append("v3 备份总扇区为 0")
        return {}, bad
    want_bm = ((count + 7) // 8 + 63) // 64 * 64
    if bm_stored != want_bm:
        bad.append(f"v3 位图长度 {bm_stored} != {want_bm}")
    if len(data) != total_len:
        bad.append(f"v3 数据长度 {len(data)} != 头里 total_len {total_len}")
    if total_len != bm_stored + nonzero * 512:
        bad.append(f"v3 total_len {total_len} != 位图 {bm_stored} + {nonzero}*512")
    if len(data) < bm_stored:
        return {}, bad + ["v3 数据文件短于位图"]
    bitmap = data[:bm_stored]
    payload = data[bm_stored:]
    actual_nz = 0
    for i in range(count):
        if (bitmap[i // 8] >> (i % 8)) & 1:
            actual_nz += 1
    if actual_nz != nonzero:
        bad.append(f"v3 位图非零位数 {actual_nz} != 头里 nonzero {nonzero}")
    if len(payload) != nonzero * 512:
        bad.append(f"v3 非零区长度 {len(payload)} != {nonzero}*512")
    # 越过 count 的 padding 位必须为 0。
    for i in range(count, bm_stored * 8):
        if (bitmap[i // 8] >> (i % 8)) & 1:
            bad.append(f"v3 位图越过总扇区 bit={i}")
            break
    if any(header[48:]):
        bad.append("v3 备份头保留区非零")
    if bad:
        return {}, bad
    raw = bytearray()
    pos = 0
    h = FNV_OFFSET
    for i in range(count):
        if (bitmap[i // 8] >> (i % 8)) & 1:
            sec = payload[pos:pos + 512]
            pos += 512
            raw += sec
            h = fnv1a_update(h, sec)
        else:
            raw += b"\x00" * 512
    if h != checksum:
        bad.append(f"v3 非零扇区 FNV-1a {h:016x} != 头里 {checksum:016x}")
    return {
        "start": start, "count": count, "bm_stored": bm_stored,
        "nonzero": nonzero, "checksum": checksum, "total_len": total_len,
        "raw": bytes(raw),
    }, bad


def verify_fat(fat_img: bytes, target_disk: bytes | None = None) -> tuple[bool, list[str]]:
    files, bad = read_fat32_root_files(fat_img)
    if bad:
        return False, bad
    required = {"FULLBAK.BIN", "FULLBAK.DAT"}
    missing = sorted(required - set(files))
    if missing:
        return False, [f"FAT /w 缺文件: {missing}"]
    if len(files["FULLBAK.BIN"]) != BAK_HEADER_BYTES:
        bad.append(f"FULLBAK.BIN 长度 {len(files['FULLBAK.BIN'])} != 512")
    parsed, errs = parse_backup_v3(files["FULLBAK.BIN"], files["FULLBAK.DAT"])
    bad += [f"FULLBAK: {e}" for e in errs]
    ok = not errs
    if parsed:
        if parsed["start"] != 0 or parsed["count"] != DISK_SECTORS:
            ok = False
            bad.append(f"FULLBAK 范围 [{parsed['start']}, +{parsed['count']}) 不是整盘")
        if len(parsed["raw"]) != DISK_SECTORS * 512:
            ok = False
            bad.append("FULLBAK 重建长度不对")
        elif target_disk is not None and parsed["raw"] != target_disk:
            ok = False
            for lba in range(DISK_SECTORS):
                a = parsed["raw"][lba * 512:(lba + 1) * 512]
                b = target_disk[lba * 512:(lba + 1) * 512]
                if a != b:
                    bad.append(f"FULLBAK 重建与目标盘差异在 LBA {lba}")
                    break
        elif target_disk is None:
            exp = expected_disk()
            # 根卷被 mode5 骨架改写，这里只要求 GPT/ESP 区域等于基准；目标盘版本由 caller 传入做整盘比对。
            boundary = ROOT_FIRST * 512
            tail = (ROOT_FIRST + ROOT_SECTORS) * 512
            if parsed["raw"][:boundary] != exp[:boundary] or parsed["raw"][tail:] != exp[tail:]:
                ok = False
                bad.append("FULLBAK 重建的 GPT/ESP/尾部与基准不符")
    # mode6 备份前只保留全盘备份；旧小备份与 ESP.IMG 已被清掉，不应复活。
    leftovers = sorted(n for n in files if n in {
        "ESP.IMG", "GPTBAK.BIN", "GPTBAK.DAT", "ROOTBAK.BIN", "ROOTBAK.DAT",
        "ESPBAK.BIN", "ESPBAK.DAT", "MKFSBAK.BIN", "MKFSBAK.DAT",
    })
    if leftovers:
        ok = False
        bad.append(f"mode6 后仍残留旧备份文件: {leftovers}")
    return ok, bad


def verify_log(text: str) -> tuple[bool, list[str]]:
    bad: list[str] = []
    for mode in (1, 2, 3, 5, 6):
        anchor = f"install-probe: mode={mode} 等完=true 读完=true done=true status=0 回收=true"
        if anchor not in text:
            bad.append(f"缺串口锚点: {anchor}")
    if "install-probe: preserve 保留安装=true 槽 rc=0 骨架=1 ESP=1 GPT未改=1 恢复 rc=0 还原=1" not in text:
        bad.append("缺 mode5 保留安装/ESP/骨架/显式恢复全真锚点")
    mf = re.search(
        r"install-probe: full 整盘备份=true 备份 rc=0 破坏=1 自动恢复 rc=0 还原=1 数据字节=(\d+) 头OK=1",
        text,
    )
    if not mf:
        bad.append("缺 mode6 整盘备份/破坏/自动恢复全真锚点")
    elif int(mf.group(1)) <= 0 or int(mf.group(1)) % 512 != 0:
        bad.append(f"mode6 整盘备份数据字节非法: {mf.group(1)}")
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
    if "dev(仅CAP_DEV)=true 码=0/0/-4/-4 枚举=7" not in text:
        bad.append("缺 dev-only 只读锚点（枚举=7，含 AHCI+virtio-blk+NVMe）")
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
    if "枚举=7" not in text:
        bad.append("缺枚举=7 锚点")
    return (not bad, bad)


def self_test_mutants(log_text: str, disk: bytes, fat: bytes) -> tuple[bool, list[str]]:
    bad: list[str] = []
    # 1) 日志里改坏一个 token 字符 / 改坏 mode6 整盘恢复锚点
    m = re.search(r"令牌=true\(([0-9a-f]{16})", log_text)
    if m:
        h = m.group(1)
        mut = log_text.replace(h, ("0" if h[0] != "0" else "1") + h[1:], 1)
        ok, _ = verify_log(mut)
        if ok:
            bad.append("日志 token 变异未被判红")
    else:
        bad.append("自测找不到日志 token")
    if "自动恢复 rc=0 还原=1" in log_text:
        ok, _ = verify_log(log_text.replace("自动恢复 rc=0 还原=1", "自动恢复 rc=1 还原=0", 1))
        if ok:
            bad.append("日志 mode6 自动恢复变异未被判红")
    else:
        bad.append("自测找不到 mode6 自动恢复锚点")
    # 2) 盘面改坏 GPT 头 CRC 字段 / 根 superblock / rootfs 骨架 / ESP payload / 零区
    for label, off in (
        ("GPT头", 512 + 52),
        ("根superblock", ROOT_FIRST * 512 + 10),
        ("根骨架", ROOT_FIRST * 512 + 25 * 512),
        ("ESP", ESP_FIRST * 512 + 16),
        ("零区", 10000 * 512 + 7),
    ):
        mut = bytearray(disk)
        mut[off] ^= 0xFF
        ok, _ = verify_target_disk(bytes(mut))
        if ok:
            bad.append(f"盘面变异 {label} 未被判红")
    # 3) v3 全盘备份：改坏头校验和 / 数据非零扇区 / 位图非零位，都必须判红。
    files, _ = read_fat32_root_files(fat)
    hdr = files.get("FULLBAK.BIN", b"")
    dat = files.get("FULLBAK.DAT", b"")
    if len(hdr) == BAK_HEADER_BYTES and len(dat) > 4096:
        ok, _ = verify_fat(fat, disk)
        if not ok:
            bad.append("自测基准 FULLBAK 本身未通过")
        mut_dat = bytearray(dat)
        mut_dat[4096] ^= 1
        mut_fat = _replace_fat_file(fat, "FULLBAK.DAT", bytes(mut_dat))
        ok, _ = verify_fat(mut_fat, disk)
        if ok:
            bad.append("FULLBAK.DAT 变异未被判红")
        mut_hdr = bytearray(hdr)
        mut_hdr[32] ^= 1
        mut_fat = _replace_fat_file(fat, "FULLBAK.BIN", bytes(mut_hdr))
        ok, _ = verify_fat(mut_fat, disk)
        if ok:
            bad.append("FULLBAK.BIN 校验和变异未被判红")
        mut_bm = bytearray(dat)
        mut_bm[0] ^= 1
        mut_fat = _replace_fat_file(fat, "FULLBAK.DAT", bytes(mut_bm))
        ok, _ = verify_fat(mut_fat, disk)
        if ok:
            bad.append("FULLBAK 位图变异未被判红")
        mut_disk = bytearray(disk)
        mut_disk[ROOT_FIRST * 512 + 25 * 512] ^= 1
        ok, _ = verify_fat(fat, bytes(mut_disk))
        if ok:
            bad.append("FULLBAK 与目标盘整盘比对变异未被判红")
        hdr_mut = bytearray(hdr)
        hdr_mut[0] ^= 1
        got, _ = parse_backup_v3(bytes(hdr_mut), dat)
        if got:
            bad.append("v3 头魔数变异未被判红")
    else:
        bad.append("自测找不到 FULLBAK 头/数据")
    return (not bad, bad)


def _replace_fat_file(fat: bytes, name: str, new_bytes: bytes) -> bytes:
    """自测用：在内存 FAT 镜像里改写根目录某文件的首簇内容（长度不变时直接覆盖簇链）。"""
    out = bytearray(fat)
    spc = fat[13]
    rsv = struct.unpack_from("<H", fat, 14)[0]
    nfats = fat[16]
    spf = struct.unpack_from("<I", fat, 36)[0]
    root_cl = struct.unpack_from("<I", fat, 44)[0]
    fat_off = rsv * 512
    data_off = (rsv + nfats * spf) * 512
    cl_bytes = spc * 512

    def cl_next(c: int) -> int:
        return struct.unpack_from("<I", out, fat_off + c * 4)[0] & 0x0FFFFFFF

    root_chain = []
    c = root_cl
    while 2 <= c < 0x0FFFFFF8 and len(root_chain) < 10000:
        root_chain.append(c)
        c = cl_next(c)
    for rc in root_chain:
        off = data_off + (rc - 2) * cl_bytes
        for i in range(cl_bytes // 32):
            e = out[off + i * 32:off + (i + 1) * 32]
            if e[0] == 0:
                break
            if e[0] == 0xE5 or (e[11] & 0x0F) == 0x0F:
                continue
            raw8 = e[0:8].decode("latin1").rstrip(" ")
            raw3 = e[8:11].decode("latin1").rstrip(" ")
            if raw8 + (("." + raw3) if raw3 else "") != name:
                continue
            cl = (struct.unpack_from("<H", e, 20)[0] << 16) | struct.unpack_from("<H", e, 26)[0]
            size = struct.unpack_from("<I", e, 28)[0]
            assert len(new_bytes) <= size, "自测替换不允许变长"
            pos = 0
            while pos < size and 2 <= cl < 0x0FFFFFF8:
                d = data_off + (cl - 2) * cl_bytes
                take = min(cl_bytes, size - pos, len(new_bytes) - pos)
                if take > 0:
                    out[d:d + take] = new_bytes[pos:pos + take]
                pos += min(cl_bytes, size - pos)
                cl = cl_next(cl)
            return bytes(out)
    raise AssertionError(f"self-test cannot find FAT file {name}")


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
    ok_fat, bad_fat = verify_fat(fat, disk)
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