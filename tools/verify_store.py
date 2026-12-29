#!/usr/bin/env python3
"""ADR-897 S3.3：`.aurpkg` COW 安装事务宿主机第二仪器。

不调用 Rust 共享库解释盘面：在本文件内独立重算
  * CRC32C、FNV-1a 路径哈希、超级块/分配器记录/数据头/根清单/inode/B+ 树节点；
  * 从 `build/install-target.img` 的根分区（LBA 6144 起）读取双代快照：
    A 槽 gen3 为首次安装快照，B 槽 gen4 为故障重试后的最终快照；
  * 验证最终树包含 `/pkgs/...` 六个包条目与 `/upgrade/note.txt`，旧代仍保留
    `/pkgs` 但看不到 `/upgrade`；两个快照的包 inode 与数据 LBA 共享（COW
    不重写旧对象），分配器位图单调增长且所有被引用块均已分配；
  * 用独立 Python `.aurpkg` 实现解析 `kernel/fixtures/store-demo.aurpkg`，与盘面
    条目逐字节对账，并与日志锚点对账。

用法（仓库根目录）：
    python3 tools/verify_store.py \
        --log build/run-XXXX.log \
        --target build/install-target.img \
        --self-test
"""
from __future__ import annotations

import argparse
import hashlib
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT / "tools") not in sys.path:
    sys.path.insert(0, str(ROOT / "tools"))

import aurora_pkg  # noqa: E402  (独立 Python 包格式实现，非 Rust 共享库)

SECTOR = 512
ROOT_FIRST = 6144
VOLUME_BLOCKS = 2048
PKG_SIZE = 42602
PKG_SHA256 = "1e8cf384e5326955c0cd2f654ad4257bb10f765f3eef6c969ab20b42d387e9cd"
PKG_DIGEST = "83718f5898cb350d3092d2262bb05a826a06096bb12ca8fd6ebb374cb0a3ccfa"

SB_MAGIC = b"AURORAFS"
ALLOC_MAGIC = b"AURORAAL"
DATA_MAGIC = b"AURORAD\0"
MANIFEST_MAGIC = b"AURORAN\0"
INODE_MAGIC = b"AURORAI\0"
TREE_MAGIC = b"AURORAB\0"
TOMBSTONE = 0


class VerifyError(Exception):
    pass


def need(cond: bool, msg: str) -> None:
    if not cond:
        raise VerifyError(msg)


def u16(buf: bytes, off: int) -> int:
    return struct.unpack_from("<H", buf, off)[0]


def u32(buf: bytes, off: int) -> int:
    return struct.unpack_from("<I", buf, off)[0]


def u64(buf: bytes, off: int) -> int:
    return struct.unpack_from("<Q", buf, off)[0]


def crc32c(data: bytes) -> int:
    crc = 0xFFFFFFFF
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = ((crc >> 1) ^ 0x82F63B78) if (crc & 1) else (crc >> 1)
    return crc ^ 0xFFFFFFFF


def fnv1a64(data: bytes) -> int:
    h = 0xCBF29CE484222325
    for byte in data:
        h ^= byte
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def check_crc(buf: bytes, what: str) -> None:
    need(len(buf) == SECTOR, f"{what}: length")
    want = u32(buf, 508)
    need(crc32c(buf[:508]) == want, f"{what}: crc32c")


def validate_path(path: bytes) -> None:
    need(path.startswith(b"/") and 1 <= len(path) <= 255, f"bad path {path!r}")
    need(all(0x21 <= b <= 0x7E for b in path), f"non-ascii path {path!r}")
    if path != b"/":
        need(path[-1] != ord("/"), f"trailing slash {path!r}")
        for part in path[1:].split(b"/"):
            need(part not in (b"", b".", b".."), f"bad component {path!r}")


class Volume:
    def __init__(self, disk: bytes) -> None:
        self.disk = disk
        self.base = ROOT_FIRST * SECTOR
        need(self.base + VOLUME_BLOCKS * SECTOR <= len(disk), "target image too short")

    def sector(self, rel_lba: int) -> bytes:
        need(0 <= rel_lba < VOLUME_BLOCKS, f"lba out of range {rel_lba}")
        start = self.base + rel_lba * SECTOR
        return self.disk[start:start + SECTOR]


def decode_superblock(sec: bytes) -> dict:
    check_crc(sec, "superblock")
    need(sec[:8] == SB_MAGIC, "superblock magic")
    need(u16(sec, 8) == 1, "superblock version")
    need(u16(sec, 10) == SECTOR, "superblock header_bytes")
    need(sec[56:508] == bytes(508 - 56), "superblock reserved")
    return {
        "flags": u32(sec, 12),
        "gen": u64(sec, 16),
        "root_lba": u64(sec, 24),
        "root_gen": u64(sec, 32),
        "snapshot": u64(sec, 40),
        "parent": u64(sec, 48),
    }


def decode_allocator(sec: bytes, slot: int) -> dict:
    check_crc(sec, f"allocator slot {slot}")
    need(sec[:8] == ALLOC_MAGIC, "allocator magic")
    need(u16(sec, 8) == 2 and u16(sec, 10) == SECTOR, "allocator version/len")
    need(sec[12] == slot, f"allocator slot mismatch {sec[12]} != {slot}")
    need(sec[13:16] == bytes(3) and sec[28:32] == bytes(4), "allocator reserved")
    need(sec[288:508] == bytes(508 - 288), "allocator reserved tail")
    gen = u64(sec, 16)
    used = u32(sec, 24)
    need(used <= VOLUME_BLOCKS, "allocator used overflow")
    bits = 0
    blocks = set()
    for i in range(32):
        word = u64(sec, 32 + i * 8)
        bits |= word << (i * 64)
        for bit in range(64):
            if word & (1 << bit):
                blocks.add(i * 64 + bit)
    need(len(blocks) == used, f"allocator used mismatch {used} != {len(blocks)}")
    need(bits >> VOLUME_BLOCKS == 0, "allocator bits beyond volume")
    return {"gen": gen, "used": used, "blocks": blocks}


def decode_data_object(vol: Volume, lba: int, used: set[int]) -> tuple[dict, bytes]:
    hdr = vol.sector(lba)
    check_crc(hdr, f"data header lba {lba}")
    need(hdr[:8] == DATA_MAGIC, "data magic")
    need(u16(hdr, 8) == 1 and u16(hdr, 10) == SECTOR, "data version/len")
    need(hdr[12:16] == bytes(4) and hdr[36:508] == bytes(508 - 36), "data reserved")
    gen = u64(hdr, 16)
    payload_bytes = u32(hdr, 24)
    payload_sectors = u32(hdr, 28)
    payload_crc = u32(hdr, 32)
    need(payload_bytes > 0, "data empty payload")
    need(payload_sectors == (payload_bytes + SECTOR - 1) // SECTOR, "data sector count")
    need(lba + 1 + payload_sectors <= VOLUME_BLOCKS, "data payload out of range")
    used.add(lba)
    chunks = []
    for i in range(payload_sectors):
        used.add(lba + 1 + i)
        chunks.append(vol.sector(lba + 1 + i))
    raw = b"".join(chunks)
    need(raw[payload_bytes:] == bytes(len(raw) - payload_bytes), "data padding non-zero")
    need(crc32c(raw[:payload_bytes]) == payload_crc, "data payload crc")
    return {
        "gen": gen,
        "payload_bytes": payload_bytes,
        "payload_sectors": payload_sectors,
    }, raw[:payload_bytes]


def decode_manifest(payload: bytes) -> dict:
    need(len(payload) == SECTOR, "manifest payload length")
    check_crc(payload, "manifest")
    need(payload[:8] == MANIFEST_MAGIC, "manifest magic")
    need(u16(payload, 8) == 1 and u16(payload, 10) == SECTOR, "manifest version/len")
    need(payload[12:16] == bytes(4), "manifest reserved")
    tree = u64(payload, 16)
    count = u64(payload, 24)
    need(payload[32:508] == bytes(508 - 32), "manifest reserved tail")
    need(tree != 0, "manifest zero tree root")
    return {"tree": tree, "count": count}


def decode_tree_node(sec: bytes) -> dict:
    check_crc(sec, "btree node")
    need(sec[:8] == TREE_MAGIC, "btree magic")
    need(u16(sec, 8) == 1, "btree version")
    kind = sec[10]
    height = sec[11]
    count = u16(sec, 12)
    need(kind in (0, 1) and count <= 15, "btree kind/count")
    need(sec[14:16] == bytes(2), "btree reserved")
    need(sec[264:508] == bytes(508 - 264), "btree reserved tail")
    need((kind == 0 and height == 0) or (kind == 1 and height > 0), "btree height/kind")
    keys = [u64(sec, 16 + i * 8) for i in range(15)]
    need(all(keys[i] < keys[i + 1] for i in range(count - 1)), "btree keys order")
    need(sec[16 + count * 8:136] == bytes(136 - 16 - count * 8), "btree unused keys")
    slots = [u64(sec, 136 + i * 8) for i in range(16)]
    used_slots = count if kind == 0 else count + 1
    need(sec[136 + used_slots * 8:264] == bytes(264 - 136 - used_slots * 8), "btree unused slots")
    if kind == 1:
        need(all(slots[i] != 0 for i in range(used_slots)), "btree zero child")
    return {"kind": kind, "height": height, "count": count, "keys": keys[:count], "slots": slots[:used_slots]}


def scan_tree(vol: Volume, root_lba: int, used: set[int]) -> list[tuple[int, int]]:
    seen_nodes: set[int] = set()
    leaves: list[tuple[int, int]] = []

    def walk(lba: int, expect_height: int | None, depth: int) -> int:
        need(depth <= 64, "btree depth")
        need(lba not in seen_nodes, "btree cycle")
        seen_nodes.add(lba)
        used.add(lba)
        node = decode_tree_node(vol.sector(lba))
        if expect_height is not None:
            need(node["height"] == expect_height, "btree height mismatch")
        if node["kind"] == 0:
            need(node["height"] == 0, "leaf height")
            for i in range(node["count"]):
                leaves.append((node["keys"][i], node["slots"][i]))
            return 0
        child_height = node["height"] - 1
        for i in range(node["count"] + 1):
            got = walk(node["slots"][i], child_height, depth + 1)
            need(got == child_height, "btree child height")
        return node["height"]

    root = decode_tree_node(vol.sector(root_lba))
    used.add(root_lba)
    walk(root_lba, root["height"], 0)
    need(all(leaves[i][0] < leaves[i + 1][0] for i in range(len(leaves) - 1)), "btree leaf keys not strictly ordered")
    return leaves


def decode_inode(sec: bytes) -> dict:
    check_crc(sec, "inode")
    need(sec[:8] == INODE_MAGIC, "inode magic")
    need(u16(sec, 8) == 1, "inode version")
    kind = sec[10]
    need(kind in (0, 1), "inode kind")
    path_len = u16(sec, 12)
    need(sec[11] == 0 and sec[14:16] == bytes(2), "inode reserved head")
    need(path_len <= 255, "inode path length")
    data_lba = u64(sec, 16)
    size = u64(sec, 24)
    path = sec[32:32 + path_len]
    need(sec[32 + path_len:288] == bytes(288 - 32 - path_len), "inode path padding")
    need(sec[288:508] == bytes(508 - 288), "inode reserved tail")
    validate_path(path)
    if kind == 1:
        need(data_lba == 0 and size == 0, "dir inode shape")
    else:
        need(data_lba > 3 and size > 0, "file inode shape")
    return {"kind": kind, "path": path.decode("ascii"), "data_lba": data_lba, "size": size}


def load_snapshot(vol: Volume, slot: int) -> dict:
    sb = decode_superblock(vol.sector(slot))
    alloc = decode_allocator(vol.sector(2 + slot), slot)
    need(sb["root_gen"] == alloc["gen"], "root_gen != allocator gen")
    need(sb["root_lba"] >= 4 and sb["root_lba"] + 1 < VOLUME_BLOCKS, "root_lba range")
    used: set[int] = set()
    used.update({slot, 2 + slot})
    hdr, manifest_payload = decode_data_object(vol, sb["root_lba"], used)
    need(hdr["gen"] == sb["root_gen"], "manifest data generation")
    need(hdr["payload_bytes"] == SECTOR and hdr["payload_sectors"] == 1, "manifest data shape")
    manifest = decode_manifest(manifest_payload)
    leaves = scan_tree(vol, manifest["tree"], used)
    need(len(leaves) == manifest["count"], f"tree count {len(leaves)} != manifest {manifest['count']}")
    entries: dict[str, dict] = {}
    for key, inode_lba in leaves:
        if inode_lba == TOMBSTONE:
            continue
        need(inode_lba < VOLUME_BLOCKS, "inode lba range")
        used.add(inode_lba)
        inode = decode_inode(vol.sector(inode_lba))
        need(fnv1a64(inode["path"].encode("ascii")) == key, f"path hash mismatch {inode['path']}")
        need(inode["path"] not in entries, f"duplicate path {inode['path']}")
        rec = dict(inode)
        rec["inode_lba"] = inode_lba
        if inode["kind"] == 0:
            dhdr, content = decode_data_object(vol, inode["data_lba"], used)
            need(dhdr["payload_bytes"] == inode["size"], f"size mismatch {inode['path']}")
            rec["content"] = content
            rec["data_gen"] = dhdr["gen"]
        entries[inode["path"]] = rec
    need("/" in entries and entries["/"]["kind"] == 1, "missing root directory")
    missing_alloc = sorted(used - alloc["blocks"])
    need(not missing_alloc, f"referenced blocks not allocated in slot {slot}: {missing_alloc[:8]}")
    return {
        "slot": slot,
        "superblock": sb,
        "allocator": alloc,
        "manifest": manifest,
        "entries": entries,
        "referenced": used,
    }


def verify_log(log_text: str) -> None:
    anchors = [
        r"store-install: pkg bytes=42602 name=\[100, 101, 109, 111\] release=1 entries=6 data_blocks=36",
        r"store-install: 首次安装 steps=11 entries=6 data_blocks=36 txn_ok=true old_kept=true readback=true gen=2->3 root_gen=3 slot=B->A",
        r"store-install: 故障注入 failed=true fail_kept_old=true 中断批次不可见=true",
        r"store-install: 重启重试 retry_ok=true final_ok=true final_gen=4 final_root_gen=4 slot=B",
        r"store-install: 判据 首次=true 旧代=true 回读=true 注入失败=true 失败保留旧根=true 失败不可见=true 重启重试=true ⇒ true",
        r"store-install: PASS",
        r"\[test\] .* t_store_install -> ok",
    ]
    import re
    for pattern in anchors:
        need(re.search(pattern, log_text) is not None, f"log anchor missing: {pattern}")
    matches = re.findall(r"ktests: total=(\d+) passed=(\d+) failed=0 table_invalid=false", log_text)
    need(bool(matches), "log ktests summary missing")
    total, passed = (int(v) for v in matches[-1])
    need(total == passed and total >= 119, f"ktests summary {passed}/{total}")
    need("[FAIL]" not in log_text, "log contains [FAIL]")


def verify_image(disk: bytes, log_text: str, pkg_bytes: bytes, hello_bytes: bytes) -> dict:
    need(len(pkg_bytes) == PKG_SIZE, "package fixture size")
    need(hashlib.sha256(pkg_bytes).hexdigest() == PKG_SHA256, "package fixture sha256")
    pkg_info = aurora_pkg.parse_package(pkg_bytes, aurora_pkg.DEV_ANCHOR)
    need(pkg_info["package_sha256"] == PKG_DIGEST, "package digest")

    pkg_entries = {e["path"]: e for e in pkg_info["entries"]}
    need(len(pkg_entries) == 6, "package entry count")
    need(pkg_entries["/pkgs/demo/bin/hello.elf"]["sha256"] == hashlib.sha256(hello_bytes).hexdigest(), "package hello digest")

    vol = Volume(disk)
    snap_a = load_snapshot(vol, 0)
    snap_b = load_snapshot(vol, 1)
    sba, sbb = snap_a["superblock"], snap_b["superblock"]
    need(sba["gen"] == 3 and sba["root_gen"] == 3, f"slot A generation {sba}")
    need(sbb["gen"] == 4 and sbb["root_gen"] == 4, f"slot B generation {sbb}")
    need(sbb["gen"] == sba["gen"] + 1, "slots not consecutive generations")
    need(snap_a["allocator"]["gen"] == 3 and snap_b["allocator"]["gen"] == 4, "allocator generations")
    need(snap_a["allocator"]["blocks"] <= snap_b["allocator"]["blocks"], "allocator bitmap not monotonic")
    extra = snap_b["allocator"]["blocks"] - snap_a["allocator"]["blocks"]
    need(extra, "allocator did not grow")
    need(snap_b["allocator"]["used"] - snap_a["allocator"]["used"] == len(extra), "allocator used delta")
    need(snap_b["manifest"]["count"] == 9, f"final entry count {snap_b['manifest']['count']}")

    a_paths = set(snap_a["entries"])
    b_paths = set(snap_b["entries"])
    want_a = {"/", *pkg_entries}
    want_b = want_a | {"/upgrade", "/upgrade/note.txt"}
    need(a_paths == want_a, f"gen3 paths mismatch {sorted(a_paths ^ want_a)}")
    need(b_paths == want_b, f"gen4 paths mismatch {sorted(b_paths ^ want_b)}")

    # 包条目逐字节对账：内容、种类、mode 校验（盘面 inode 无 mode 字段，见 ADR-897）。
    for path, pkg in pkg_entries.items():
        got = snap_b["entries"][path]
        need(got["kind"] == (0 if pkg["kind"] == "file" else 1), f"kind mismatch {path}")
        if pkg["kind"] == "file":
            blob = pkg_bytes[pkg["data_offset"]:pkg["data_offset"] + pkg["data_len"]]
            need(got["content"] == blob, f"content mismatch {path}")
            need(got["size"] == pkg["data_len"], f"size mismatch {path}")
            need(got["data_gen"] == 3, f"package data generation {path}={got['data_gen']}")
        # COW：后续批次不应重写旧包 inode 或旧文件数据对象。
        old = snap_a["entries"][path]
        need(got["inode_lba"] == old["inode_lba"], f"package inode rewritten {path}")
        if pkg["kind"] == "file":
            need(got["data_lba"] == old["data_lba"], f"package data moved {path}")
    need(snap_b["entries"]["/upgrade"]["kind"] == 1, "upgrade not dir")
    note = snap_b["entries"]["/upgrade/note.txt"]
    need(note["kind"] == 0 and note["content"] == b"rollback-me", "upgrade note content")
    need(note["data_gen"] == 4, f"upgrade data generation {note['data_gen']}")
    need(snap_b["entries"]["/pkgs/demo/bin/hello.elf"]["content"] == hello_bytes, "hello.elf fixture mismatch")
    need(snap_b["entries"]["/pkgs/demo/share/readme.txt"]["content"] == b"aurora-store demo package\n", "readme content")
    need("/upgrade" not in snap_a["entries"], "gen3 leaked /upgrade")

    verify_log(log_text)
    return {
        "slot_a_gen": sba["gen"],
        "slot_a_root": sba["root_lba"],
        "slot_a_used": snap_a["allocator"]["used"],
        "slot_b_gen": sbb["gen"],
        "slot_b_root": sbb["root_lba"],
        "slot_b_used": snap_b["allocator"]["used"],
        "gen3_entries": len(a_paths),
        "gen4_entries": len(b_paths),
        "extra_blocks": len(extra),
        "pkg_sha256": PKG_SHA256,
    }


def run_self_test(disk: bytes, log_text: str, pkg: bytes, hello: bytes) -> int:
    base = verify_image(disk, log_text, pkg, hello)
    hello_off = disk.index(hello)
    vol = Volume(disk)
    snap_b_root = base["slot_b_root"]
    mutants: list[tuple[str, bytes, str]] = []
    mutated = bytearray(disk)
    mutated[hello_off + 100] ^= 0x01
    mutants.append(("hello_payload", bytes(mutated), log_text))
    mutated = bytearray(disk)
    mutated[vol.base] ^= 0x01
    mutants.append(("slot_a_header", bytes(mutated), log_text))
    mutated = bytearray(disk)
    mutated[vol.base + snap_b_root * SECTOR + 20] ^= 0x01
    mutants.append(("root_manifest", bytes(mutated), log_text))
    mutated = bytearray(disk)
    mutated[vol.base + 3 * SECTOR] ^= 0x01
    mutants.append(("allocator_record", bytes(mutated), log_text))
    mutants.append(("log_anchor", disk, log_text.replace("store-install: PASS", "store-install: NOPE")))
    red = 0
    for name, d, l in mutants:
        try:
            verify_image(d, l, pkg, hello)
        except VerifyError:
            red += 1
        else:
            raise VerifyError(f"self-test mutant stayed green: {name}")
    print(f"self-test: {red}/{len(mutants)} mutants red")
    return red


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--log", default=str(ROOT / "build" / "run-275458.log"))
    ap.add_argument("--target", default=str(ROOT / "build" / "install-target.img"))
    ap.add_argument("--pkg", default=str(ROOT / "kernel" / "fixtures" / "store-demo.aurpkg"))
    ap.add_argument("--hello", default=str(ROOT / "kernel" / "fixtures" / "hello.elf"))
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()
    try:
        disk = Path(args.target).read_bytes()
        log_text = Path(args.log).read_text(encoding="utf-8", errors="replace")
        pkg = Path(args.pkg).read_bytes()
        hello = Path(args.hello).read_bytes()
        info = verify_image(disk, log_text, pkg, hello)
        print(
            "SUMMARY: PASS slot_a=gen{slot_a_gen}/lba{slot_a_root}/used{slot_a_used} "
            "slot_b=gen{slot_b_gen}/lba{slot_b_root}/used{slot_b_used} "
            "entries=gen3:{gen3_entries}/gen4:{gen4_entries} "
            "extra_blocks={extra_blocks} pkg_sha256={pkg_sha256}".format(**info)
        )
        if args.self_test:
            run_self_test(disk, log_text, pkg, hello)
            print("SUMMARY: PASS self-test")
        return 0
    except (VerifyError, FileNotFoundError, OSError, aurora_pkg.PkgError) as exc:
        print(f"SUMMARY: FAIL reason={exc}")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())