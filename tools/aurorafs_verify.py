#!/usr/bin/env python3
"""Independent AuroraFS superblock decoder and format self-test (ADR-280)."""
from __future__ import annotations

import argparse
import json
import struct
import sys
from pathlib import Path

MAGIC = b"AURORAFS"
VERSION = 1
SLOT_BYTES = 512
CHECKSUM_OFFSET = 508


class FormatError(ValueError):
    pass


def crc32c(data: bytes) -> int:
    crc = 0xFFFFFFFF
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = (crc >> 1) ^ (0x82F63B78 if crc & 1 else 0)
    return crc ^ 0xFFFFFFFF


def encode_slot(values: dict[str, int]) -> bytes:
    data = bytearray(SLOT_BYTES)
    data[0:8] = MAGIC
    struct.pack_into("<HHI", data, 8, VERSION, SLOT_BYTES, values.get("feature_flags", 0))
    struct.pack_into("<QQQQQ", data, 16, values.get("generation", 0),
                     values.get("root_lba", 0), values.get("root_generation", 0),
                     values.get("snapshot_id", 0), values.get("snapshot_parent", 0))
    struct.pack_into("<I", data, CHECKSUM_OFFSET, crc32c(data[:CHECKSUM_OFFSET]))
    return bytes(data)


def decode_slot(data: bytes) -> dict[str, int]:
    if len(data) != SLOT_BYTES:
        raise FormatError("length")
    if data[:8] != MAGIC:
        raise FormatError("magic")
    version, header_bytes, flags = struct.unpack_from("<HHI", data, 8)
    if version != VERSION:
        raise FormatError("version")
    if header_bytes != SLOT_BYTES:
        raise FormatError("header_bytes")
    if any(data[56:CHECKSUM_OFFSET]):
        raise FormatError("reserved")
    expected = struct.unpack_from("<I", data, CHECKSUM_OFFSET)[0]
    if crc32c(data[:CHECKSUM_OFFSET]) != expected:
        raise FormatError("checksum")
    generation, root_lba, root_generation, snapshot_id, parent = struct.unpack_from("<QQQQQ", data, 16)
    return {
        "feature_flags": flags,
        "generation": generation,
        "root_lba": root_lba,
        "root_generation": root_generation,
        "snapshot_id": snapshot_id,
        "snapshot_parent": parent,
    }


def select_latest(a: bytes, b: bytes) -> dict[str, object]:
    decoded = []
    for data in (a, b):
        try:
            decoded.append(decode_slot(data))
        except FormatError as error:
            decoded.append(str(error))
    left, right = decoded
    if isinstance(left, dict) and isinstance(right, dict):
        if left["generation"] != right["generation"]:
            chosen = left if left["generation"] > right["generation"] else right
            return {"slot": "A" if chosen is left else "B", "reason": "latest", "superblock": chosen}
        if left != right:
            raise FormatError("generation_conflict")
        return {"slot": "A", "reason": "latest", "superblock": left}
    if isinstance(left, dict):
        return {"slot": "A", "reason": "fallback", "superblock": left}
    if isinstance(right, dict):
        return {"slot": "B", "reason": "fallback", "superblock": right}
    raise FormatError("no_valid_slot")


def self_test() -> None:
    assert crc32c(b"123456789") == 0xE3069283
    values = {
        "feature_flags": 0x5A5A,
        "generation": 7,
        "root_lba": 0x12345678,
        "root_generation": 7,
        "snapshot_id": 0x88776655,
        "snapshot_parent": 0x11223344,
    }
    data = encode_slot(values)
    assert decode_slot(data) == values
    for index in range(SLOT_BYTES):
        for bit in range(8):
            changed = bytearray(data)
            changed[index] ^= 1 << bit
            try:
                decode_slot(changed)
            except FormatError:
                continue
            raise AssertionError(f"accepted flip at {index}:{bit}")
    older = data
    newer = encode_slot({**values, "generation": 8})
    torn = bytearray(newer)
    torn[300] ^= 0x80
    assert select_latest(older, torn)["reason"] == "fallback"
    conflict = encode_slot({**values, "root_lba": 99})
    try:
        select_latest(older, conflict)
    except FormatError as error:
        assert str(error) == "generation_conflict"
    else:
        raise AssertionError("equal-generation conflict accepted")
    print("aurorafs-format self-test: PASS")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("slots", nargs="*", type=Path)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return 0
    if len(args.slots) != 2:
        parser.error("provide exactly two 512-byte slot files")
    try:
        result = select_latest(args.slots[0].read_bytes(), args.slots[1].read_bytes())
    except (OSError, FormatError) as error:
        print(f"aurorafs-format: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, indent=2, sort_keys=True) if args.json else json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
