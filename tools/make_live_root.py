"""Generate the read-only FAT32 root embedded in Aurora OS live-iso builds.

The live root now carries a Linux-style rootfs tree (`/bin`, `/etc`, `/home`,
`/lib`, `/sbin`, `/tmp`, `/usr`, `/var`) populated with real BusyBox/fixture
programs and config files, instead of the old five-TXT demo root.  The image is
still a small synthetic FAT32 volume (1 sector per cluster) read through the
kernel's existing read-only FAT32 reader from `.rodata`, with LFN entries so
the file manager can show lowercase Linux names.
"""
import datetime
import os
import pathlib
import struct
import zlib

ROOT = pathlib.Path(__file__).resolve().parents[1]
FIX = ROOT / "kernel" / "fixtures"
OUT = FIX / "live-root.fat"
SEC = 512
RESERVED = 32
FAT_C = 2
CLUSTERS = 2048
SPF = (CLUSTERS + 2 + 127) // 128
DATA_START = RESERVED + FAT_C * SPF
TOTAL = DATA_START + CLUSTERS


def u16(v):
    return struct.pack("<H", v & 0xFFFF)


def u32(v):
    return struct.pack("<I", v & 0xFFFFFFFF)


# 与既有 ADR-794 相同：目录项时间固定为 2026-01-01 00:00，可用
# SOURCE_DATE_EPOCH 覆盖，保证 live-root.fat 逐字节可复现。
def _fat_stamp():
    epoch = os.environ.get("SOURCE_DATE_EPOCH")
    if epoch and epoch.isdigit():
        d = datetime.datetime.fromtimestamp(int(epoch), tz=datetime.timezone.utc)
        date = (((d.year - 1980) & 0x7F) << 9) | ((d.month & 0x0F) << 5) | (d.day & 0x1F)
        time = ((d.hour & 0x1F) << 11) | ((d.minute & 0x3F) << 5) | ((d.second // 2) & 0x1F)
        return time, date
    return 0, ((2026 - 1980) << 9) | (1 << 5) | 1


FAT_TIME, FAT_DATE = _fat_stamp()


def fixture(name):
    return (FIX / name).read_bytes()


def png_solid(w, h, rgb):
    """Small deterministic PNG so /home/aurora/Pictures has a real image."""
    r, g, b = rgb
    raw = bytearray()
    for _y in range(h):
        raw.append(0)
        for _x in range(w):
            raw.extend((r, g, b))

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(raw), 9)) + chunk(b"IEND", b"")


BUSYBOX = fixture("busybox.elf")


def F(data, share=None):
    return {"kind": "file", "data": data, "share": share}


def D(*children):
    return {"kind": "dir", "children": list(children)}


# 目录项每层严格不超过文件管理器 DIR_ENTRY_CAP=8；根目录正好 8 个 Linux 顶层目录。
TREE = D(
    ("bin", D(
        ("busybox", F(BUSYBOX)),
        ("sh", F(BUSYBOX, share="busybox")),
        ("cat", F(BUSYBOX, share="busybox")),
        ("echo", F(BUSYBOX, share="busybox")),
        ("grep", F(BUSYBOX, share="busybox")),
        ("wc", F(BUSYBOX, share="busybox")),
        ("true", F(BUSYBOX, share="busybox")),
        ("false", F(BUSYBOX, share="busybox")),
    )),
    ("etc", D(
        ("os-release", F(b'NAME="Aurora OS"\nID=aurora\nVERSION_ID="0.1-beta"\nPRETTY_NAME="Aurora OS 0.1 beta"\n')),
        ("motd", F(b"Aurora OS live root\nLinux-style root tree: /bin /etc /home /lib /sbin /tmp /usr /var\n")),
        ("passwd", F(b"root:x:0:0:root:/root:/bin/sh\naurora:x:1000:1000:Aurora User:/home/aurora:/bin/sh\n")),
        ("group", F(b"root:x:0:\naurora:x:1000:\n")),
        ("hosts", F(b"127.0.0.1 localhost\n::1 localhost\n")),
        ("fstab", F(b"# <file system> <mount point> <type> <options>\n/dev/sda2 / aurorafs rw,relatime 0 1\n/dev/sda1 /boot vfat rw 0 2\ntmpfs /tmp tmpfs rw 0 0\n")),
        ("hostname", F(b"aurora\n")),
        ("issue", F(b"Aurora OS 0.1 beta \\n \\l\n")),
    )),
    ("home", D(
        ("aurora", D(
            ("Desktop", D(
                ("welcome.txt", F(b"Welcome to Aurora OS.\nThis live image presents a Linux-style root tree.\n")),
            )),
            ("Documents", D(
                ("GUIDE.TXT", F(b"DOCS/GUIDE.TXT\r\n\r\nUse ls, cat, cd, pwd, help, ping, ip, ps, free and other built-in shell commands.\r\n")),
                ("README.TXT", F(b"Aurora OS live root\r\n\r\nThis is a read-only FAT32 image embedded in the kernel, now laid out with Linux-style directories.\r\n")),
                ("manual.md", F(b"# Aurora OS live root\n\n- /bin: BusyBox applets\n- /etc: config files\n- /home/aurora: user files\n- /usr/bin: real ELF programs\n")),
            )),
            ("Downloads", D(
                ("aurora-live.txt", F(b"Live image download notes.\n")),
            )),
            ("Pictures", D(
                ("logo.png", F(png_solid(32, 32, (46, 160, 220)))),
            )),
            ("Music", D(
                ("playlist.txt", F(b"Aurora OS live playlist\n")),
            )),
            (".profile", F(b"export PS1='aurora@os:\\w$ '\n")),
            ("README.md", F(b"# Aurora OS\n\nLinux-style live root tree.\n")),
            ("notes.txt", F(b"NOTES.TXT\r\n\r\nThe root volume is a FAT32 image built into the kernel.\r\n")),
        )),
    )),
    ("lib", D(
        ("README.txt", F(b"Shared libraries are provided by installed packages or the AuroraFS root.\n")),
    )),
    ("sbin", D(
        ("init", F(fixture("init.elf"))),
        ("login", F(fixture("login.elf"))),
    )),
    ("tmp", D(
        ("README.txt", F(b"tmpfs mount point; content is not persistent.\n")),
    )),
    ("usr", D(
        ("bin", D(
            ("hello", F(fixture("hello.elf"))),
            ("echoargs", F(fixture("echoargs.elf"))),
            ("chello", F(fixture("chello.elf"))),
            ("cpipe", F(fixture("cpipe.elf"))),
            ("fileprobe", F(fixture("fileprobe.elf"))),
            ("mlprobe", F(fixture("mlprobe.elf"))),
            ("sigprobe", F(fixture("sigprobe.elf"))),
            ("aurora-shell", F(fixture("shell.elf"))),
        )),
        ("README.txt", F(b"User programs live under /usr/bin.\n")),
    )),
    ("var", D(
        ("log", D(
            ("boot.log", F(b"live-iso: Linux-style root tree loaded\n")),
            ("messages", F(b"kernel: read-only live root mounted\n")),
        )),
        ("README.txt", F(b"Variable data and logs.\n")),
    )),
)

SHORT_OK = set(b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789$%'-_@~`!(){}^#&")


def decode_short(short11):
    base = short11[:8].decode("ascii").rstrip()
    ext = short11[8:11].decode("ascii").rstrip()
    return base + ("." + ext if ext else "")


def short_alias(name, used):
    """Return a unique FAT 8.3 short name; caller decides whether LFN is needed."""
    raw = name.upper()
    if "." in raw and not raw.startswith("."):
        base_s, ext_s = raw.rsplit(".", 1)
    else:
        base_s, ext_s = raw, ""
    base_s = bytes(c if c in SHORT_OK else ord("_") for c in base_s.encode("ascii"))
    ext_s = bytes(c if c in SHORT_OK else ord("_") for c in ext_s.encode("ascii"))
    fits = (
        not name.startswith(".")
        and 1 <= len(base_s) <= 8
        and len(ext_s) <= 3
        and raw.count(".") <= 1
    )
    if fits:
        cand = base_s.ljust(8, b" ")[:8] + ext_s.ljust(3, b" ")[:3]
        if cand not in used:
            used.add(cand)
            return cand
    stem = bytes(c if c in SHORT_OK else ord("_") for c in name.upper().encode("ascii") if c != ord("."))
    stem = stem[:6].ljust(6, b"_")
    for n in range(1, 10):
        cand = stem + b"~" + str(n).encode("ascii") + b"  "
        # 8 字节名 + 3 字节扩展由 ~N 占位；上面 6+1+1+2 = 10，补到 11 的 ext 空
        cand = (stem + b"~" + str(n).encode("ascii")).ljust(11, b" ")[:11]
        if cand not in used:
            used.add(cand)
            return cand
    raise RuntimeError(f"short name exhausted for {name}")


def lfn_checksum(short11):
    s = 0
    for b in short11:
        s = (((s & 1) << 7) + (s >> 1) + b) & 0xFF
    return s


def lfn_entries(name, short11):
    units = [ord(ch) for ch in name]
    if len(units) > 255:
        raise RuntimeError(f"name too long: {name}")
    count = (len(units) + 12) // 13
    entries = bytearray()
    csum = lfn_checksum(short11)
    for seq in range(count, 0, -1):
        chunk = units[(seq - 1) * 13:seq * 13]
        if len(chunk) < 13:
            chunk = chunk + [0]
            chunk += [0xFFFF] * (13 - len(chunk))
        e = bytearray(32)
        e[0] = seq | (0x40 if seq == count else 0)
        for k, off in enumerate((1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30)):
            e[off:off + 2] = u16(chunk[k])
        e[11] = 0x0F
        e[12] = 0
        e[13] = csum
        entries.extend(e)
    return bytes(entries)


def short_entry(short11, attr, cluster, size):
    if isinstance(short11, str):
        short11 = short11.encode("ascii")
    assert len(short11) == 11
    e = bytearray(32)
    e[0:11] = short11
    e[11] = attr
    e[12] = 0
    e[13] = 0
    e[14:16] = u16(FAT_TIME)
    e[16:18] = u16(FAT_DATE)
    e[18:20] = u16(FAT_DATE)
    e[20:22] = u16((cluster >> 16) & 0xFFFF)
    e[22:24] = u16(FAT_TIME)
    e[24:26] = u16(FAT_DATE)
    e[26:28] = u16(cluster & 0xFFFF)
    e[28:32] = u32(size)
    return bytes(e)


def prepare(node, name, parent):
    node["name"] = name
    node["parent"] = parent
    if node["kind"] == "dir":
        used = set()
        node["children_nodes"] = []
        for child_name, child in node["children"]:
            short11 = short_alias(child_name, used)
            child["short"] = short11
            child["lfn"] = decode_short(short11) != child_name
            child["parent"] = node
            node["children_nodes"].append((child_name, child))
            prepare(child, child_name, node)


def dir_bytes(node):
    total = 0
    if node["parent"] is not None:
        total += 32 * 2  # . and ..
    for child_name, child in node["children_nodes"]:
        if child["lfn"]:
            total += ((len(child_name) + 12) // 13) * 32
        total += 32
    total += 32  # end marker
    return total


def allocate(node, next_cluster):
    if node["kind"] == "dir":
        nbytes = dir_bytes(node)
        nclusters = max(1, (nbytes + SEC - 1) // SEC)
        node["start"] = next_cluster
        node["count"] = nclusters
        next_cluster += nclusters
        for _name, child in node["children_nodes"]:
            next_cluster = allocate(child, next_cluster)
    else:
        if node.get("share"):
            return next_cluster
        nbytes = len(node["data"])
        nclusters = max(1, (nbytes + SEC - 1) // SEC)
        node["start"] = next_cluster
        node["count"] = nclusters
        next_cluster += nclusters
    return next_cluster


def walk(node):
    yield node
    if node["kind"] == "dir":
        for _name, child in node["children_nodes"]:
            yield from walk(child)


prepare(TREE, "/", None)
TREE["start"] = 2
TREE["count"] = 0  # filled after allocation
next_cluster = allocate(TREE, 2)
if next_cluster > CLUSTERS + 2:
    raise RuntimeError(f"live root too large: need {next_cluster - 2} clusters, have {CLUSTERS}")
# 根目录也通过同一 allocate 路径分配，故先把 prepare 中临时设置的 start 覆盖掉。
# (allocate 已在递归前给 TREE 分配并推进 next_cluster；这里无需再做别的。)

# 把共享 busybox 的节点指向第一份数据簇链。
by_share = {}
for node in walk(TREE):
    if node["kind"] == "file":
        if node.get("share"):
            owner = by_share.get(node["share"])
            if owner is None:
                by_share[node["share"]] = node
            else:
                node["start"] = owner["start"]
                node["count"] = owner["count"]
        else:
            by_share.setdefault(node["name"], node)

nodes = list(walk(TREE))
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
bs[40:44] = u32(0)
bs[44:48] = u32(TREE["start"])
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
if RESERVED > 6:
    img[6 * SEC:7 * SEC] = bs

fi = bytearray(SEC)
fi[0:4] = u32(0x41615252)
fi[484:488] = u32(0x61417272)
fi[488:492] = u32(0xFFFFFFFF)
fi[492:496] = u32(0xFFFFFFFF)
fi[510] = 0x55
fi[511] = 0xAA
img[1 * SEC:2 * SEC] = fi

fat = bytearray(SPF * SEC)
fat[0:4] = u32(0x0FFFFFF8)
fat[4:8] = u32(0x0FFFFFFF)
for node in nodes:
    if node["kind"] == "file" and node.get("share") and by_share.get(node["share"]) is not node:
        continue
    start = node["start"]
    count = node["count"]
    for k in range(count):
        c = start + k
        nxt = c + 1 if k + 1 < count else 0x0FFFFFFF
        fat[c * 4:c * 4 + 4] = u32(nxt)
for copy in range(FAT_C):
    off = (RESERVED + copy * SPF) * SEC
    img[off:off + len(fat)] = fat


def cluster_off(cluster):
    return (DATA_START + cluster - 2) * SEC


def write_bytes_at_chain(start, count, data):
    off = cluster_off(start)
    img[off:off + len(data)] = data
    # zero remaining padding in allocated clusters is already zero.


def render_dir(node):
    out = bytearray()
    if node["parent"] is not None:
        pstart = node["parent"]["start"] if node["parent"] is not TREE else 0
        out.extend(short_entry(b".          ", 0x10, node["start"], 0))
        out.extend(short_entry(b"..         ", 0x10, pstart, 0))
    for child_name, child in node["children_nodes"]:
        if child["lfn"]:
            out.extend(lfn_entries(child_name, child["short"]))
        if child["kind"] == "dir":
            out.extend(short_entry(child["short"], 0x10, child["start"], 0))
        else:
            out.extend(short_entry(child["short"], 0x20, child["start"], len(child["data"])))
    out.extend(b"\x00" * 32)
    return bytes(out)


for node in nodes:
    if node["kind"] == "dir":
        write_bytes_at_chain(node["start"], node["count"], render_dir(node))
    else:
        if node.get("share") and by_share.get(node["share"]) is not node:
            continue
        write_bytes_at_chain(node["start"], node["count"], node["data"])

data = bytes(img)
changed = not OUT.exists() or OUT.read_bytes() != data
if changed:
    OUT.write_bytes(data)
print(f"写出 {OUT.name} {len(data)} 字节 簇数={CLUSTERS} {'（已更新）' if changed else '（一致）'}")
