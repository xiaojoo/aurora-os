"""Generate the read-only FAT32 root embedded in Aurora OS live-iso builds.

The volume is a small synthetic FAT32 filesystem (1 sector per cluster) so the
existing kernel FAT32 reader can mount it directly from `.rodata` without an
AHCI disk.  All names are 8.3 uppercase because the kernel's long-name reader
is intentionally not part of this minimal live root.
"""
import datetime
import os
import pathlib

ROOT = pathlib.Path(__file__).resolve().parents[1]
OUT = ROOT / "kernel" / "fixtures" / "live-root.fat"
SEC = 512
RESERVED = 8
FAT_C = 2
SPF = 1
DATA_START = RESERVED + FAT_C * SPF
CLUSTERS = 24
TOTAL = DATA_START + CLUSTERS

FILES = [
    (3, "README", "TXT", b"Aurora OS beta live image\r\n\r\nTry:\r\n  ls\r\n  cat README.TXT\r\n  cat WELCOME.TXT\r\n  cd DOCS\r\n  ls\r\n  cat GUIDE.TXT\r\n  help\r\n  ping 10.0.2.2\r\n\r\nThis root is embedded in the kernel and is read-only.\r\n"),
    (4, "WELCOME", "TXT", b"Welcome to Aurora OS.\r\nThis beta live image ships a small read-only root filesystem and a VMware-compatible e1000 network driver.\r\n"),
    (5, "HELLO", "TXT", b"Hello, Aurora OS!\r\n"),
    (6, "NOTES", "TXT", b"NOTES.TXT\r\n\r\nThe root volume is a FAT32 image built into the kernel.\r\ntry: ls / cat NOTES.TXT / cd DOCS / cat GUIDE.TXT\r\n"),
    (8, "GUIDE", "TXT", b"DOCS/GUIDE.TXT\r\n\r\nUse ls, cat, cd, pwd, help, ping, ip, ps, free and other built-in shell commands.\r\n"),
]


def u16(v):
    return (v & 0xFF, (v >> 8) & 0xFF)


def u32(v):
    return (v & 0xFF, (v >> 8) & 0xFF, (v >> 16) & 0xFF, (v >> 24) & 0xFF)


# ADR-794：目录项写回/创建时间。固定为 2026-01-01 00:00（可用标准环境变量
# SOURCE_DATE_EPOCH 覆盖），保证 live-root.fat 逐字节可复现；这是生成镜像时
# 写入 FAT 目录项的真实字段，不是显示层编造的时间。
def _fat_stamp():
    epoch = os.environ.get("SOURCE_DATE_EPOCH")
    if epoch and epoch.isdigit():
        d = datetime.datetime.fromtimestamp(int(epoch), tz=datetime.timezone.utc)
        date = (((d.year - 1980) & 0x7F) << 9) | ((d.month & 0x0F) << 5) | (d.day & 0x1F)
        time = ((d.hour & 0x1F) << 11) | ((d.minute & 0x3F) << 5) | ((d.second // 2) & 0x1F)
        return time, date
    return 0, ((2026 - 1980) << 9) | (1 << 5) | 1


FAT_TIME, FAT_DATE = _fat_stamp()


def dentry(name8, ext3, attr, cluster, size):
    b = bytearray(32)
    b[0:8] = name8.ljust(8)[:8].encode("ascii")
    b[8:11] = ext3.ljust(3)[:3].encode("ascii")
    b[11] = attr
    b[14:16] = u16(FAT_TIME)
    b[16:18] = u16(FAT_DATE)
    b[18:20] = u16(FAT_DATE)
    b[20:22] = u16((cluster >> 16) & 0xFFFF)
    b[22:24] = u16(FAT_TIME)
    b[24:26] = u16(FAT_DATE)
    b[26:28] = u16(cluster & 0xFFFF)
    b[28:32] = u32(size)
    return bytes(b)


def ent(c):
    return DATA_START + c - 2


img = bytearray(TOTAL * SEC)

bs = bytearray(SEC)
bs[0:3] = b"\xEB\x58\x90"
bs[3:11] = b"MSDOS5.0"
bs[11:13] = u16(SEC)
bs[13] = 1
bs[14:16] = u16(RESERVED)
bs[16] = FAT_C
bs[17:19] = u16(0)
bs[19:21] = u16(0)
bs[21] = 0xF8
bs[22:24] = u16(0)
bs[32:36] = u32(TOTAL)
bs[36:40] = u32(SPF)
bs[44:48] = u32(2)
bs[48:50] = u16(1)
bs[50:52] = u16(6)
bs[64] = 0x80
bs[66] = 0x29
bs[67:71] = u32(0x4155524F)
bs[71:82] = b"AURORABETA "
bs[82:90] = b"FAT32   "
bs[510] = 0x55
bs[511] = 0xAA
img[0:SEC] = bs
img[6 * SEC:7 * SEC] = bs

fi = bytearray(SEC)
fi[0:4] = u32(0x41615252)
fi[484:488] = u32(0x61417272)
fi[488:492] = u32(0xFFFFFFFF)
fi[492:496] = u32(0xFFFFFFFF)
fi[510] = 0x55
fi[511] = 0xAA
img[1 * SEC:2 * SEC] = fi

fat = bytearray(SEC)
fat[0:4] = u32(0x0FFFFFF8)
fat[4:8] = u32(0x0FFFFFFF)
for c in [2, 3, 4, 5, 6, 7, 8]:
    fat[c * 4:c * 4 + 4] = u32(0x0FFFFFFF)
img[RESERVED * SEC:RESERVED * SEC + SEC] = fat
img[(RESERVED + 1) * SEC:(RESERVED + 2) * SEC] = fat

root = [
    dentry("AURORA", "", 0x08, 0, 0),
    dentry("README", "TXT", 0x20, 3, len(FILES[0][3])),
    dentry("WELCOME", "TXT", 0x20, 4, len(FILES[1][3])),
    dentry("HELLO", "TXT", 0x20, 5, len(FILES[2][3])),
    dentry("NOTES", "TXT", 0x20, 6, len(FILES[3][3])),
    dentry("DOCS", "", 0x10, 7, 0),
    b"\x00" * 32,
]
root_bytes = b"".join(root)
img[ent(2) * SEC:ent(2) * SEC + len(root_bytes)] = root_bytes

docs = [
    dentry(".", "", 0x10, 7, 0),
    dentry("..", "", 0x10, 0, 0),
    dentry("GUIDE", "TXT", 0x20, 8, len(FILES[4][3])),
    b"\x00" * 32,
]
docs_bytes = b"".join(docs)
img[ent(7) * SEC:ent(7) * SEC + len(docs_bytes)] = docs_bytes

for cluster, _n, _e, content in FILES:
    assert len(content) <= SEC, (cluster, len(content))
    img[ent(cluster) * SEC:ent(cluster) * SEC + len(content)] = content

data = bytes(img)
changed = not OUT.exists() or OUT.read_bytes() != data
if changed:
    OUT.write_bytes(data)
print(f"写出 {OUT.name} {len(data)} 字节 簇数={CLUSTERS} {'（已更新）' if changed else '（一致）'}")