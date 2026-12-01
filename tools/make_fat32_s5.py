"""S5 产品卷：INIT.ELF、SVC.ELF 与 INIT.SVC，落盘后逐字节读回。"""

from __future__ import annotations

import hashlib
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SEC = 512
SPC = 1
RESERVED = 32
FATS = 2
ROOT_CLUSTER = 2
FSINFO = 1
BACKUP = 6
CLUSTERS = 8192
SPF = (CLUSTERS + 2 + 127) // 128
TOTAL = RESERVED + FATS * SPF + CLUSTERS
DATA_START = RESERVED + FATS * SPF
EOC = 0x0FFF_FFFF
OUT = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "build" / "fat32-s5.img"

UNIT = b"name=svc\nexec=/SVC.ELF\nrestart=always\nbackoff_ms=1,10,100\nmax_per_minute=16\n"
STRESS_UNIT = b"name=stress\nexec=/SVC.ELF\nrestart=always\nbackoff_ms=1,1,1\nmax_per_minute=0\n"
FILES = [
    ("INIT", "ELF", (ROOT / "kernel" / "fixtures" / "init.elf").read_bytes()),
    ("SVC", "ELF", (ROOT / "kernel" / "fixtures" / "svcprobe.elf").read_bytes()),
    ("INIT", "SVC", UNIT),
    ("PIPE", "ELF", (ROOT / "kernel" / "fixtures" / "pipeprobe.elf").read_bytes()),
    ("STRESS", "ELF", (ROOT / "kernel" / "fixtures" / "init.elf").read_bytes()),
    ("STRESS", "SVC", STRESS_UNIT),
    ("NOOP", "ELF", (ROOT / "kernel" / "fixtures" / "svcprobe.elf").read_bytes()),
    ("CPIPEW", "ELF", (ROOT / "kernel" / "fixtures" / "cpipe.elf").read_bytes()),
    ("CPIPER", "ELF", (ROOT / "kernel" / "fixtures" / "cpipe.elf").read_bytes()),
    ("CHELLO", "ELF", (ROOT / "kernel" / "fixtures" / "chello.elf").read_bytes()),
    ("BBOX", "ELF", (ROOT / "kernel" / "fixtures" / "busybox.elf").read_bytes()),
    ("LOGIN", "ELF", (ROOT / "kernel" / "fixtures" / "login.elf").read_bytes()),
    ("LOGIN", "DAT", (ROOT / "kernel" / "fixtures" / "login.dat").read_bytes()),
    ("PIPE", "TXT", b"alpha\nbeta\nalpha\n"),
]


def u16(v: int) -> bytes:
    return struct.pack("<H", v & 0xFFFF)


def u32(v: int) -> bytes:
    return struct.pack("<I", v & 0xFFFF_FFFF)


def sector_of(cluster: int) -> int:
    return DATA_START + (cluster - 2) * SPC


def dentry(name8: str, ext3: str, cluster: int, size: int) -> bytes:
    b = bytearray(32)
    b[0:8] = name8.ljust(8)[:8].encode("ascii")
    b[8:11] = ext3.ljust(3)[:3].encode("ascii")
    b[11] = 0x20
    b[13:15] = u16(0x4800)
    b[16:18] = u16(0x2B01)
    b[20:22] = u16((cluster >> 16) & 0xFFFF)
    b[26:28] = u16(cluster & 0xFFFF)
    b[28:32] = u32(size)
    return bytes(b)


img = bytearray(TOTAL * SEC)
bs = bytearray(SEC)
bs[0:3] = bytes([0xEB, 0x58, 0x90])
bs[3:11] = b"MSDOS5.1"
bs[11:13] = u16(SEC)
bs[13] = SPC
bs[14:16] = u16(RESERVED)
bs[16] = FATS
bs[21] = 0xF8
bs[32:36] = u32(TOTAL)
bs[36:40] = u32(SPF)
bs[44:48] = u32(ROOT_CLUSTER)
bs[48:50] = u16(FSINFO)
bs[50:52] = u16(BACKUP)
bs[64] = 0x80
bs[66] = 0x29
bs[67:71] = u32(0x0DEE_0005)
bs[71:82] = b"FAT32   AUR"
bs[82:90] = b"FAT32   "
bs[510:512] = bytes([0x55, 0xAA])
img[0:SEC] = bs

fat = bytearray(SPF * SEC)
fat[0:4] = u32(0x0FF8)
fat[4:8] = u32(EOC)
fat[ROOT_CLUSTER * 4:ROOT_CLUSTER * 4 + 4] = u32(EOC)
root = bytearray(SEC)
next_cluster = 3
placed = []
for i, (name, ext, data) in enumerate(FILES):
    first = next_cluster
    n = max(1, (len(data) + SEC - 1) // SEC)
    for k in range(n):
        c = first + k
        fat[c * 4:c * 4 + 4] = u32(EOC if k == n - 1 else c + 1)
        off = sector_of(c) * SEC
        src = data[k * SEC:(k + 1) * SEC]
        img[off:off + len(src)] = src
    root[i * 32:(i + 1) * 32] = dentry(name, ext, first, len(data))
    placed.append((name, ext, first, n, data))
    next_cluster += n
used = next_cluster - 2
fi = bytearray(SEC)
fi[0:4] = u32(0x4161_5252)
fi[484:488] = u32(0x6141_7272)
fi[488:492] = u32(CLUSTERS - used)
fi[492:496] = u32(next_cluster)
fi[508:512] = u32(0xAA55_0000)
img[FSINFO * SEC:(FSINFO + 1) * SEC] = fi
img[(BACKUP + 6) * SEC:(BACKUP + 7) * SEC] = fi
img[BACKUP * SEC:(BACKUP + 1) * SEC] = bs
for k in range(FATS):
    img[(RESERVED + k * SPF) * SEC:(RESERVED + (k + 1) * SPF) * SEC] = fat
img[sector_of(ROOT_CLUSTER) * SEC:sector_of(ROOT_CLUSTER) * SEC + SEC] = root

OUT.parent.mkdir(exist_ok=True)
OUT.write_bytes(bytes(img))
data = OUT.read_bytes()
if len(data) != TOTAL * SEC:
    raise SystemExit(f"落盘长度错：{len(data)} != {TOTAL * SEC}")
if data[510:512] != bytes([0x55, 0xAA]) or data[BACKUP * SEC:(BACKUP + 1) * SEC] != data[0:SEC]:
    raise SystemExit("引导/备份扇区读回不一致")
fat1 = data[RESERVED * SEC:(RESERVED + SPF) * SEC]
fat2 = data[(RESERVED + SPF) * SEC:(RESERVED + 2 * SPF) * SEC]
if fat1 != fat2:
    raise SystemExit("两份 FAT 读回不一致")
for i, (name, ext, first, n, want) in enumerate(placed):
    e = data[sector_of(ROOT_CLUSTER) * SEC + i * 32:sector_of(ROOT_CLUSTER) * SEC + (i + 1) * 32]
    got_name = e[0:8].rstrip(b" ").decode("ascii")
    got_ext = e[8:11].rstrip(b" ").decode("ascii")
    got_first = struct.unpack_from("<H", e, 20)[0] << 16 | struct.unpack_from("<H", e, 26)[0]
    got_size = struct.unpack_from("<I", e, 28)[0]
    if (got_name, got_ext, got_first, got_size) != (name, ext, first, len(want)):
        raise SystemExit(f"目录项读回不符：{name}.{ext}")
    got = bytearray()
    for k in range(n):
        c = first + k
        nxt = struct.unpack_from("<I", fat1, c * 4)[0]
        if nxt != (EOC if k == n - 1 else c + 1):
            raise SystemExit(f"簇链读回不符：{name}.{ext} cluster={c}")
        off = sector_of(c) * SEC
        got.extend(data[off:off + SEC])
    if bytes(got[:len(want)]) != want:
        raise SystemExit(f"文件内容读回不符：{name}.{ext}")
print(f"s5-volume: bytes={len(data)} clusters={CLUSTERS} files={next_cluster - 3} "
      f"init={len(FILES[0][2])} svc={len(FILES[1][2])} unit={len(UNIT)} pipe={len(FILES[3][2])}")
print(f"s5-volume: sha256={hashlib.sha256(data).hexdigest()}")
