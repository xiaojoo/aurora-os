#!/usr/bin/env python3
"""Independent verifier for the generated AuroraFS product image (ADR-297)."""
from __future__ import annotations

import argparse
from pathlib import Path

import aurorafs_verify as v


def verify(path: Path, allow_extra: bool = False) -> dict[str, object]:
    data = path.read_bytes()
    if not data or len(data) % v.SLOT_BYTES:
        raise ValueError("image length is not sector aligned")
    if len(data) // v.SLOT_BYTES != v.BITMAP_BLOCKS:
        raise ValueError("image sector count differs from 2048-block allocator bitmap")

    def sector(lba: int) -> bytes:
        return data[lba * v.SLOT_BYTES:(lba + 1) * v.SLOT_BYTES]

    def entries(manifest: dict[str, object]) -> dict[bytes, dict[str, object]]:
        count = manifest["entry_count"]
        root = manifest["btree_root_lba"]
        stack = [(root, v.decode_btree_node(sector(root))["height"])]
        seen_nodes: set[int] = set()
        found: dict[bytes, dict[str, object]] = {}
        last_key: int | None = None
        visits = 0
        while stack:
            lba, expected_height = stack.pop()
            if lba == 0 or lba in seen_nodes or len(stack) >= 64 or visits >= 4096:
                raise ValueError("B+tree traversal bound or cycle violated")
            seen_nodes.add(lba)
            visits += 1
            node = v.decode_btree_node(sector(lba))
            if node["height"] != expected_height:
                raise ValueError("B+tree parent/child height mismatch")
            if node["kind"] == "leaf":
                for key, value in zip(node["keys"][:node["count"]], node["slots"][:node["count"]]):
                    inode = v.decode_inode(sector(value))
                    inode_path = inode["path"]
                    v.validate_aurora_path(inode_path)
                    if key != v.aurora_path_hash(inode_path):
                        raise ValueError("B+tree key does not match inode path hash")
                    if last_key is not None and last_key >= key:
                        raise ValueError("B+tree keys are not strictly ordered")
                    if inode_path in found:
                        raise ValueError("duplicate inode path")
                    last_key = key
                    found[inode_path] = inode
                continue
            if node["height"] == 0:
                raise ValueError("internal B+tree node has zero height")
            children = node["slots"][:node["count"] + 1]
            if len(children) != node["count"] + 1 or any(child == 0 for child in children):
                raise ValueError("B+tree internal child shape is invalid")
            stack.extend((child, node["height"] - 1) for child in reversed(children))
        if len(found) != count:
            raise ValueError("B+tree entry count mismatch")
        if found.get(b"/") is None or found[b"/"]["kind"] != "dir":
            raise ValueError("root directory inode is missing")
        return found

    def verify_files(
        records: dict[bytes, dict[str, object]], generation: int
    ) -> dict[bytes, dict[str, object]]:
        files = {path: record for path, record in records.items() if record["kind"] == "file"}
        for inode_path, record in files.items():
            header = v.decode_data_header(sector(record["data_lba"]))
            sectors = header["payload_sectors"]
            payload = b"".join(
                sector(record["data_lba"] + 1 + index) for index in range(sectors)
            )
            v.verify_data_payload(header, payload)
            if header["generation"] != generation or header["payload_bytes"] != record["size_bytes"]:
                raise ValueError(f"file header identity mismatch: {inode_path!r}")
            if inode_path == b"/AURORA.TXT":
                expected = bytes([ord("A") + (index % 26) for index in range(600)])
                if record["size_bytes"] != 600 or payload[:600] != expected:
                    raise ValueError("product payload mismatch")
        return files

    selected = v.select_transaction(sector(0), sector(1), sector(2), sector(3))
    selected_record = selected["allocator"]
    if sum(word.bit_count() for word in selected_record["bitmap"]) != selected_record["used"]:
        raise ValueError("committed allocator popcount mismatch")
    root_lba = selected["superblock"]["root_lba"]
    root_header = v.decode_data_header(sector(root_lba))
    manifest = v.decode_manifest(sector(root_lba + 1))
    v.verify_data_payload(root_header, sector(root_lba + 1))
    if allow_extra:
        # 预置模式：活动槽可以是 A 或 B，COW 事务代次大于初始 8，文件各有自己的数据头 generation。
        records = entries(manifest)
        if manifest["entry_count"] != len(records):
            raise ValueError("preseeded manifest entry_count differs from namespace entries")
        if not {b"/", b"/AURORA.TXT"}.issubset(set(records)):
            raise ValueError("preseeded namespace missing base entries")
        files = {p: r for p, r in records.items() if r["kind"] == "file"}
        for inode_path, record in files.items():
            d_lba = record["data_lba"]
            header = v.decode_data_header(sector(d_lba))
            sectors = header["payload_sectors"]
            payload = b"".join(sector(d_lba + 1 + index) for index in range(sectors))
            v.verify_data_payload(header, payload)
            if header["payload_bytes"] != record["size_bytes"] or d_lba < 19:
                raise ValueError(f"preseeded file header/geometry mismatch: {inode_path!r}")
            for block in range(d_lba, d_lba + 1 + sectors):
                if not selected_record["bitmap"][block // 64] & (1 << (block % 64)):
                    raise ValueError(f"preseeded allocator leaves file block {block} free")
            if inode_path == b"/AURORA.TXT":
                expected = bytes([ord("A") + (index % 26) for index in range(600)])
                if record["size_bytes"] != 600 or payload[:600] != expected:
                    raise ValueError("product payload mismatch")
        file = files[b"/AURORA.TXT"]
        # 预置 COW 事务后两个槽都可能已被新代覆盖：校验两份元数据各自合法、popcount 与 used 一致。
        for idx in (0, 1):
            sb = v.decode_slot(sector(idx))
            rec = v.decode_record(sector(2 + idx))
            if rec["slot"] != ("A" if idx == 0 else "B") or rec["generation"] != sb["root_generation"]:
                raise ValueError(f"preseeded slot {idx} root/record generation mismatch")
            if sum(w.bit_count() for w in rec["bitmap"]) != rec["used"]:
                raise ValueError(f"preseeded slot {idx} popcount mismatch")
        return {"transaction": selected, "manifest": manifest, "file": file, "extra_count": len(records) - 2}

    if selected["slot"] != "B":
        raise ValueError("expected committed B transaction")
    for block in list(range(0, 19)) + list(range(32, 39)) + list(range(64, 67)):
        if not selected_record["bitmap"][block // 64] & (1 << (block % 64)):
            raise ValueError(f"committed allocator leaves occupied LBA {block} free")
    if root_header["generation"] != 8 or manifest["entry_count"] != 2:
        raise ValueError("root generation or entry count mismatch")
    records = entries(manifest)
    if set(records) != {b"/", b"/AURORA.TXT"}:
        raise ValueError("committed namespace entry set mismatch")
    file = verify_files(records, 8)[b"/AURORA.TXT"]

    old_root = v.decode_slot(sector(0))
    old_record = v.decode_record(sector(2))
    if old_root["generation"] != 7 or old_root["root_generation"] != 7 \
            or old_record["slot"] != "A" or old_record["generation"] != 7:
        raise ValueError("fallback transaction mismatch")
    if sum(word.bit_count() for word in old_record["bitmap"]) != old_record["used"]:
        raise ValueError("fallback allocator popcount mismatch")
    for block in list(range(0, 19)) + list(range(36, 39)):
        if not old_record["bitmap"][block // 64] & (1 << (block % 64)):
            raise ValueError(f"fallback allocator leaves occupied LBA {block} free")
    old_root_lba = old_root["root_lba"]
    old_header = v.decode_data_header(sector(old_root_lba))
    old_manifest = v.decode_manifest(sector(old_root_lba + 1))
    v.verify_data_payload(old_header, sector(old_root_lba + 1))
    if old_header["generation"] != 7 or old_manifest["entry_count"] != 2:
        raise ValueError("fallback root generation or entry count mismatch")
    old_records = entries(old_manifest)
    if set(old_records) != {b"/", b"/AURORA.TXT"}:
        raise ValueError("fallback namespace entry set mismatch")
    old_file = verify_files(old_records, 7)[b"/AURORA.TXT"]
    return {"transaction": selected, "manifest": manifest, "file": file, "fallback_file": old_file}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("image", type=Path)
    parser.add_argument("--allow-extra", action="store_true")
    args = parser.parse_args()
    try:
        result = verify(args.image, allow_extra=args.allow_extra)
    except (OSError, ValueError) as error:
        print(f"aurorafs-image: {error}")
        return 1
    print("aurorafs-image: PASS")
    print(result)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
