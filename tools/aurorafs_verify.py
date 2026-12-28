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
RECORD_MAGIC = b"AURORAAL"
RECORD_VERSION = 2
RECORD_BYTES = 512
RECORD_CHECKSUM_OFFSET = 508
BITMAP_WORDS = 32
BITMAP_BLOCKS = BITMAP_WORDS * 64
DATA_MAGIC = b"AURORAD\0"
BTREE_MAGIC = b"AURORAB\0"
BTREE_ORDER = 15
BTREE_KEYS_OFFSET = 16
BTREE_SLOTS_OFFSET = 136
BTREE_RESERVED_OFFSET = 264
MANIFEST_MAGIC = b"AURORAN\0"
INODE_MAGIC = b"AURORAI\0"
MANIFEST_TREE_OFFSET = 16
MANIFEST_COUNT_OFFSET = 24
INODE_PATH_OFFSET = 32
INODE_PATH_BYTES = 256
INODE_RESERVED_OFFSET = INODE_PATH_OFFSET + INODE_PATH_BYTES
UPDATE_MAGIC = b"AURORAUP"
UPDATE_VERSION = 1
UPDATE_BYTES = 256
UPDATE_SECTOR_BYTES = 512
UPDATE_CHECKSUM_OFFSET = 252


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


def encode_record(values: dict[str, object]) -> bytes:
    data = bytearray(SLOT_BYTES)
    data[0:8] = RECORD_MAGIC
    struct.pack_into("<HH", data, 8, RECORD_VERSION, RECORD_BYTES)
    slot = values.get("slot", "A")
    if slot not in ("A", "B"):
        raise FormatError("slot")
    used = int(values.get("used", 0))
    if not 0 <= used <= BITMAP_BLOCKS:
        raise FormatError("used")
    bitmap = values.get("bitmap")
    if bitmap is None:
        bitmap = [0] * BITMAP_WORDS
        for block in range(used):
            bitmap[block // 64] |= 1 << (block % 64)
    words = list(bitmap)
    if len(words) != BITMAP_WORDS or any(not isinstance(word, int) or not 0 <= word <= 0xFFFFFFFFFFFFFFFF for word in words):
        raise FormatError("bitmap")
    struct.pack_into("<B", data, 12, 0 if slot == "A" else 1)
    struct.pack_into("<Q", data, 16, int(values.get("generation", 0)))
    struct.pack_into("<I", data, 24, used)
    struct.pack_into(f"<{BITMAP_WORDS}Q", data, 32, *words)
    struct.pack_into("<I", data, RECORD_CHECKSUM_OFFSET, crc32c(data[:RECORD_CHECKSUM_OFFSET]))
    return bytes(data)


def decode_record(data: bytes) -> dict[str, object]:
    if len(data) != SLOT_BYTES:
        raise FormatError("length")
    if data[:8] != RECORD_MAGIC:
        raise FormatError("magic")
    version, record_bytes = struct.unpack_from("<HH", data, 8)
    if version != RECORD_VERSION:
        raise FormatError("version")
    if record_bytes != RECORD_BYTES:
        raise FormatError("length")
    if any(data[13:16]) or any(data[28:32]) or any(data[32 + BITMAP_WORDS * 8:RECORD_CHECKSUM_OFFSET]):
        raise FormatError("reserved")
    expected = struct.unpack_from("<I", data, RECORD_CHECKSUM_OFFSET)[0]
    if crc32c(data[:RECORD_CHECKSUM_OFFSET]) != expected:
        raise FormatError("checksum")
    slot = data[12]
    if slot not in (0, 1):
        raise FormatError("slot")
    generation, used = struct.unpack_from("<QI", data, 16)
    if used > BITMAP_BLOCKS:
        raise FormatError("used")
    return {"slot": "A" if slot == 0 else "B", "generation": generation, "used": used,
            "bitmap": list(struct.unpack_from(f"<{BITMAP_WORDS}Q", data, 32))}


def encode_update_record(values: dict[str, object]) -> bytes:
    data = bytearray(UPDATE_SECTOR_BYTES)
    data[0:8] = UPDATE_MAGIC
    struct.pack_into("<HH", data, 8, UPDATE_VERSION, UPDATE_BYTES)
    stages = {"Idle": 0, "Downloaded": 1, "Verified": 2, "Staged": 3,
              "HealthCheck": 4, "Committed": 5, "RolledBack": 6, "Aborted": 7}
    stage = values.get("stage")
    active = values.get("active_slot")
    if stage not in stages or active not in ("A", "B"):
        raise FormatError("update_shape")
    data[12] = stages[stage]
    data[13] = 0 if active == "A" else 1
    struct.pack_into("<Q", data, 16, int(values.get("rollback_floor", 0)))
    candidate = values.get("candidate")
    if candidate is not None:
        if not isinstance(candidate, dict) or candidate.get("slot") not in ("A", "B"):
            raise FormatError("update_candidate")
        digest = candidate.get("image_hash")
        if not isinstance(digest, bytes) or len(digest) != 32:
            raise FormatError("update_hash")
        data[14] = 1
        struct.pack_into("<Q", data, 24, int(candidate.get("version", 0)))
        data[32] = 0 if candidate["slot"] == "A" else 1
        data[64:96] = digest
    struct.pack_into("<I", data, UPDATE_CHECKSUM_OFFSET, crc32c(data[:UPDATE_CHECKSUM_OFFSET]))
    result = bytes(data)
    normalized = {"stage": stage, "active_slot": active,
                  "rollback_floor": int(values.get("rollback_floor", 0)), "candidate": candidate}
    if decode_update_record(result) != normalized:
        raise FormatError("update_roundtrip")
    return result


def decode_update_record(data: bytes) -> dict[str, object]:
    if len(data) != UPDATE_SECTOR_BYTES:
        raise FormatError("update_length")
    if any(data[UPDATE_BYTES:]):
        raise FormatError("update_padding")
    if data[:8] != UPDATE_MAGIC:
        raise FormatError("update_magic")
    version, record_bytes = struct.unpack_from("<HH", data, 8)
    if version != UPDATE_VERSION or record_bytes != UPDATE_BYTES:
        raise FormatError("update_version")
    stages = ("Idle", "Downloaded", "Verified", "Staged", "HealthCheck", "Committed", "RolledBack", "Aborted")
    if data[12] >= len(stages) or data[13] not in (0, 1) or data[14] not in (0, 1) or data[15]:
        raise FormatError("update_shape")
    if any(data[33:64]) or any(data[96:UPDATE_CHECKSUM_OFFSET]):
        raise FormatError("update_reserved")
    expected = struct.unpack_from("<I", data, UPDATE_CHECKSUM_OFFSET)[0]
    if crc32c(data[:UPDATE_CHECKSUM_OFFSET]) != expected:
        raise FormatError("update_checksum")
    stage = stages[data[12]]
    active = "A" if data[13] == 0 else "B"
    floor = struct.unpack_from("<Q", data, 16)[0]
    candidate = None
    if data[14]:
        version = struct.unpack_from("<Q", data, 24)[0]
        if data[32] not in (0, 1):
            raise FormatError("update_slot")
        slot = "A" if data[32] == 0 else "B"
        digest = data[64:96]
        valid = (slot == active and version == floor) if stage == "Committed" else (slot != active and version > floor)
        if not valid or digest == bytes(32):
            raise FormatError("update_candidate")
        candidate = {"version": version, "slot": slot, "image_hash": digest}
    elif struct.unpack_from("<Q", data, 24)[0] or data[32] or any(data[64:96]):
        raise FormatError("update_candidate")
    needs_candidate = stage in ("Downloaded", "Verified", "Staged", "HealthCheck", "Committed")
    if needs_candidate != (candidate is not None):
        raise FormatError("update_candidate")
    return {"stage": stage, "active_slot": active, "rollback_floor": floor, "candidate": candidate}


def verify_update_boot(record: bytes, pay_digest: bytes) -> dict[str, object]:
    values = decode_update_record(record)
    if values["stage"] != "Staged":
        raise FormatError("update_stage")
    candidate = values["candidate"]
    if not isinstance(candidate, dict) or candidate["image_hash"] != pay_digest:
        raise FormatError("update_hash")
    return values


def select_transaction(root_a: bytes, root_b: bytes, record_a: bytes, record_b: bytes) -> dict[str, object]:
    roots = []
    for data in (root_a, root_b):
        try:
            roots.append(decode_slot(data))
        except FormatError as error:
            roots.append(str(error))
    records = []
    for data in (record_a, record_b):
        try:
            records.append(decode_record(data))
        except FormatError as error:
            records.append(str(error))
    pairs: list[tuple[int, dict[str, int], dict[str, object]]] = []
    for index, slot in enumerate(("A", "B")):
        root, record = roots[index], records[index]
        if isinstance(root, dict) and isinstance(record, dict) \
                and record["used"] == sum(word.bit_count() for word in record["bitmap"]) \
                and record["slot"] == slot and root["root_generation"] == record["generation"]:
            pairs.append((index, root, record))
    if not pairs:
        raise FormatError("allocator_mismatch")
    if len(pairs) == 2:
        left, right = pairs
        if left[1]["generation"] == right[1]["generation"]:
            if left[1] != right[1] or left[2] != right[2]:
                raise FormatError("generation_conflict")
            chosen = left
        else:
            chosen = left if left[1]["generation"] > right[1]["generation"] else right
        reason = "latest"
    else:
        chosen = pairs[0]
        reason = "fallback"
    index, root, record = chosen
    return {"slot": "A" if index == 0 else "B", "reason": reason, "superblock": root, "allocator": record}


def encode_data_header(generation: int, payload_bytes: int, payload: bytes) -> bytes:
    if payload_bytes == 0:
        raise FormatError("empty")
    if not payload or len(payload) % SLOT_BYTES:
        raise FormatError("length")
    if payload_bytes > len(payload) or any(payload[payload_bytes:]):
        raise FormatError("padding")
    data = bytearray(SLOT_BYTES)
    data[0:8] = DATA_MAGIC
    struct.pack_into("<HH", data, 8, VERSION, SLOT_BYTES)
    struct.pack_into("<Q", data, 16, generation)
    struct.pack_into("<III", data, 24, payload_bytes, len(payload) // SLOT_BYTES, crc32c(payload[:payload_bytes]))
    struct.pack_into("<I", data, CHECKSUM_OFFSET, crc32c(data[:CHECKSUM_OFFSET]))
    return bytes(data)


def encode_replicated_data_header(generation: int, payload_bytes: int, payload: bytes, replica_lba: int) -> bytes:
    if replica_lba == 0:
        raise FormatError("replica_mismatch")
    data = bytearray(encode_data_header(generation, payload_bytes, payload))
    struct.pack_into("<H", data, 8, 2)
    struct.pack_into("<Q", data, 36, replica_lba)
    struct.pack_into("<I", data, CHECKSUM_OFFSET, crc32c(data[:CHECKSUM_OFFSET]))
    return bytes(data)


def decode_data_header(data: bytes) -> dict[str, int]:
    if len(data) != SLOT_BYTES:
        raise FormatError("length")
    if data[:8] != DATA_MAGIC:
        raise FormatError("magic")
    version, header_bytes = struct.unpack_from("<HH", data, 8)
    if version not in (1, 2):
        raise FormatError("version")
    if header_bytes != SLOT_BYTES:
        raise FormatError("header_bytes")
    reserved_start = 44 if version == 2 else 36
    if any(data[12:16]) or any(data[reserved_start:CHECKSUM_OFFSET]):
        raise FormatError("reserved")
    expected = struct.unpack_from("<I", data, CHECKSUM_OFFSET)[0]
    if crc32c(data[:CHECKSUM_OFFSET]) != expected:
        raise FormatError("checksum")
    generation, payload_bytes, payload_sectors, payload_crc = struct.unpack_from("<QIII", data, 16)
    if payload_bytes == 0 or payload_sectors != (payload_bytes + SLOT_BYTES - 1) // SLOT_BYTES:
        raise FormatError("shape")
    replica_lba = struct.unpack_from("<Q", data, 36)[0] if version == 2 else 0
    return {"version": version, "generation": generation, "payload_bytes": payload_bytes,
            "payload_sectors": payload_sectors, "payload_crc32c": payload_crc,
            "replica_lba": replica_lba}


def verify_data_payload(header: dict[str, int], payload: bytes) -> None:
    if len(payload) != header["payload_sectors"] * SLOT_BYTES:
        raise FormatError("length")
    used = header["payload_bytes"]
    if any(payload[used:]):
        raise FormatError("padding")
    if crc32c(payload[:used]) != header["payload_crc32c"]:
        raise FormatError("payload_checksum")


def encode_btree_node(kind: str, height: int, keys: list[int], slots: list[int]) -> bytes:
    if kind not in ("leaf", "internal") or not 0 <= len(keys) <= BTREE_ORDER:
        raise FormatError("btree_shape")
    if (kind == "leaf" and height != 0) or (kind == "internal" and height == 0):
        raise FormatError("btree_height")
    expected_slots = len(keys) if kind == "leaf" else len(keys) + 1
    if len(slots) != expected_slots:
        raise FormatError("btree_shape")
    data = bytearray(SLOT_BYTES)
    data[0:8] = BTREE_MAGIC
    struct.pack_into("<HBBH", data, 8, 1, 0 if kind == "leaf" else 1, height, len(keys))
    for index, value in enumerate(keys):
        struct.pack_into("<Q", data, BTREE_KEYS_OFFSET + index * 8, value)
    for index, value in enumerate(slots):
        struct.pack_into("<Q", data, BTREE_SLOTS_OFFSET + index * 8, value)
    struct.pack_into("<I", data, CHECKSUM_OFFSET, crc32c(data[:CHECKSUM_OFFSET]))
    return bytes(data)


def decode_btree_node(data: bytes) -> dict[str, object]:
    if len(data) != SLOT_BYTES:
        raise FormatError("length")
    if data[:8] != BTREE_MAGIC:
        raise FormatError("magic")
    version, kind_byte, height, count = struct.unpack_from("<HBBH", data, 8)
    if version != 1 or kind_byte not in (0, 1) or count > BTREE_ORDER:
        raise FormatError("btree_shape")
    if (kind_byte == 0 and height != 0) or (kind_byte == 1 and height == 0):
        raise FormatError("btree_height")
    if any(data[14:16]) or any(data[BTREE_RESERVED_OFFSET:CHECKSUM_OFFSET]):
        raise FormatError("reserved")
    expected = struct.unpack_from("<I", data, CHECKSUM_OFFSET)[0]
    if crc32c(data[:CHECKSUM_OFFSET]) != expected:
        raise FormatError("checksum")
    if any(data[BTREE_KEYS_OFFSET + count * 8:BTREE_SLOTS_OFFSET]):
        raise FormatError("unused")
    used_slots = count if kind_byte == 0 else count + 1
    if any(data[BTREE_SLOTS_OFFSET + used_slots * 8:BTREE_RESERVED_OFFSET]):
        raise FormatError("unused")
    keys = list(struct.unpack_from(f"<{count}Q", data, BTREE_KEYS_OFFSET)) if count else []
    slots = list(struct.unpack_from(f"<{used_slots}Q", data, BTREE_SLOTS_OFFSET)) if used_slots else []
    return {"kind": "leaf" if kind_byte == 0 else "internal", "height": height,
            "count": count, "keys": keys, "slots": slots}


def validate_aurora_path(path: bytes) -> None:
    if not path or len(path) > 255 or path[0] != 0x2F or any(not 0x21 <= byte <= 0x7E for byte in path):
        raise FormatError("path")
    if len(path) == 1:
        return
    if path.endswith(b"/"):
        raise FormatError("path")
    for component in path[1:].split(b"/"):
        if not component or component in (b".", b".."):
            raise FormatError("path")


def aurora_path_hash(path: bytes) -> int:
    validate_aurora_path(path)
    value = 0xCBF29CE484222325
    for byte in path:
        value = ((value ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return value


def encode_manifest(btree_root_lba: int, entry_count: int) -> bytes:
    if btree_root_lba == 0:
        raise FormatError("zero_root")
    data = bytearray(SLOT_BYTES)
    data[0:8] = MANIFEST_MAGIC
    struct.pack_into("<HH", data, 8, VERSION, SLOT_BYTES)
    struct.pack_into("<QQ", data, MANIFEST_TREE_OFFSET, btree_root_lba, entry_count)
    struct.pack_into("<I", data, CHECKSUM_OFFSET, crc32c(data[:CHECKSUM_OFFSET]))
    return bytes(data)


def decode_manifest(data: bytes) -> dict[str, int]:
    if len(data) != SLOT_BYTES:
        raise FormatError("length")
    if data[:8] != MANIFEST_MAGIC:
        raise FormatError("magic")
    version, header_bytes = struct.unpack_from("<HH", data, 8)
    if version != VERSION or header_bytes != SLOT_BYTES:
        raise FormatError("manifest_shape")
    if any(data[12:MANIFEST_TREE_OFFSET]) or any(data[MANIFEST_COUNT_OFFSET + 8:CHECKSUM_OFFSET]):
        raise FormatError("reserved")
    expected = struct.unpack_from("<I", data, CHECKSUM_OFFSET)[0]
    if crc32c(data[:CHECKSUM_OFFSET]) != expected:
        raise FormatError("checksum")
    root, count = struct.unpack_from("<QQ", data, MANIFEST_TREE_OFFSET)
    if root == 0:
        raise FormatError("zero_root")
    return {"btree_root_lba": root, "entry_count": count}


def encode_inode(kind: str, path: bytes, data_lba: int, size_bytes: int) -> bytes:
    validate_aurora_path(path)
    if kind not in ("file", "dir") or (kind == "dir" and (data_lba != 0 or size_bytes != 0)):
        raise FormatError("inode_shape")
    data = bytearray(SLOT_BYTES)
    data[0:8] = INODE_MAGIC
    struct.pack_into("<H", data, 8, VERSION)
    data[10] = 0 if kind == "file" else 1
    struct.pack_into("<H", data, 12, len(path))
    struct.pack_into("<QQ", data, 16, data_lba, size_bytes)
    data[INODE_PATH_OFFSET:INODE_PATH_OFFSET + len(path)] = path
    struct.pack_into("<I", data, CHECKSUM_OFFSET, crc32c(data[:CHECKSUM_OFFSET]))
    return bytes(data)


def decode_inode(data: bytes) -> dict[str, object]:
    if len(data) != SLOT_BYTES:
        raise FormatError("length")
    if data[:8] != INODE_MAGIC:
        raise FormatError("magic")
    version = struct.unpack_from("<H", data, 8)[0]
    kind_byte = data[10]
    path_len = struct.unpack_from("<H", data, 12)[0]
    if version != VERSION or kind_byte not in (0, 1) or path_len > 255:
        raise FormatError("inode_shape")
    if data[11] or any(data[14:16]) or any(data[INODE_PATH_OFFSET + path_len:INODE_RESERVED_OFFSET]) \
            or any(data[INODE_RESERVED_OFFSET:CHECKSUM_OFFSET]):
        raise FormatError("reserved")
    expected = struct.unpack_from("<I", data, CHECKSUM_OFFSET)[0]
    if crc32c(data[:CHECKSUM_OFFSET]) != expected:
        raise FormatError("checksum")
    path = data[INODE_PATH_OFFSET:INODE_PATH_OFFSET + path_len]
    validate_aurora_path(path)
    data_lba, size_bytes = struct.unpack_from("<QQ", data, 16)
    kind = "file" if kind_byte == 0 else "dir"
    if kind == "dir" and (data_lba != 0 or size_bytes != 0):
        raise FormatError("inode_shape")
    return {"kind": kind, "path": path, "data_lba": data_lba, "size_bytes": size_bytes}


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
    record_values = {"slot": "A", "generation": 7, "used": 3, "bitmap": [7] + [0] * 31}
    record = encode_record(record_values)
    assert decode_record(record) == record_values
    assert decode_record(encode_record({"slot": "A", "generation": 1, "used": 128}))["bitmap"] == [0xFFFFFFFFFFFFFFFF] * 2 + [0] * 30
    # ADR-887：跨旧 256 块边界的高位字（word 10 覆盖 LBA 640..703）与 2048 满位图往返。
    high_words = decode_record(encode_record({"slot": "B", "generation": 9, "used": 700}))["bitmap"]
    assert len(high_words) == BITMAP_WORDS and sum(w.bit_count() for w in high_words) == 700
    assert high_words[10] != 0 and high_words[3] != 0 and high_words[4] != 0
    assert decode_record(encode_record({"slot": "A", "generation": 1, "used": BITMAP_BLOCKS}))["bitmap"] == [0xFFFFFFFFFFFFFFFF] * BITMAP_WORDS
    # 负样本：v1 版本/长度头即使重算 CRC 也必须拒绝。
    v1 = bytearray(record)
    struct.pack_into("<HH", v1, 8, 1, 128)
    struct.pack_into("<I", v1, RECORD_CHECKSUM_OFFSET, crc32c(bytes(v1[:RECORD_CHECKSUM_OFFSET])))
    try:
        decode_record(bytes(v1))
    except FormatError:
        pass
    else:
        raise AssertionError("v1 allocator record accepted")
    # 负样本：used 超 2048（encode 与重算 CRC 后的 decode 双向拒绝）。
    for action in ("encode", "decode"):
        try:
            if action == "encode":
                encode_record({"slot": "A", "generation": 1, "used": BITMAP_BLOCKS + 1})
            else:
                over = bytearray(record)
                struct.pack_into("<I", over, 24, BITMAP_BLOCKS + 1)
                struct.pack_into("<I", over, RECORD_CHECKSUM_OFFSET, crc32c(bytes(over[:RECORD_CHECKSUM_OFFSET])))
                decode_record(bytes(over))
        except FormatError:
            pass
        else:
            raise AssertionError(f"used > {BITMAP_BLOCKS} accepted on {action}")
    # 负样本：位图尾部保留区（偏移 288..508）非零，重算 CRC 也拒绝。
    rsv = bytearray(record)
    rsv[300] = 1
    struct.pack_into("<I", rsv, RECORD_CHECKSUM_OFFSET, crc32c(bytes(rsv[:RECORD_CHECKSUM_OFFSET])))
    try:
        decode_record(bytes(rsv))
    except FormatError as error:
        assert str(error) == "reserved"
    else:
        raise AssertionError("nonzero bitmap tail reserved accepted")
    for index in range(SLOT_BYTES):
        for bit in range(8):
            changed = bytearray(record)
            changed[index] ^= 1 << bit
            try:
                decode_record(changed)
            except FormatError:
                continue
            raise AssertionError(f"accepted record flip at {index}:{bit}")
    update_values = {"stage": "Staged", "active_slot": "A", "rollback_floor": 1,
                     "candidate": {"version": 2, "slot": "B", "image_hash": bytes([0x5A]) * 32}}
    update_record = encode_update_record(update_values)
    assert decode_update_record(update_record) == update_values
    assert struct.unpack_from("<I", update_record, UPDATE_CHECKSUM_OFFSET)[0] == 0xD3B7A1DF
    assert verify_update_boot(update_record, bytes([0x5A]) * 32) == update_values
    for index in range(UPDATE_SECTOR_BYTES):
        for bit in range(8):
            changed = bytearray(update_record)
            changed[index] ^= 1 << bit
            try:
                decode_update_record(bytes(changed))
            except FormatError:
                continue
            raise AssertionError(f"accepted update flip at {index}:{bit}")
    wrong_stage = encode_update_record({**update_values, "stage": "Downloaded"})
    try:
        verify_update_boot(wrong_stage, bytes([0x5A]) * 32)
    except FormatError as error:
        assert str(error) == "update_stage"
    else:
        raise AssertionError("unstaged update accepted")
    wrong_hash_values = {**update_values, "candidate": {**update_values["candidate"], "image_hash": bytes([0x5B]) * 32}}
    wrong_hash = encode_update_record(wrong_hash_values)
    try:
        verify_update_boot(wrong_hash, bytes([0x5A]) * 32)
    except FormatError as error:
        assert str(error) == "update_hash"
    else:
        raise AssertionError("mismatched update hash accepted")
    root_b = encode_slot({**values, "generation": 8, "root_generation": 8})
    record_b = encode_record({"slot": "B", "generation": 8, "used": 5, "bitmap": [31] + [0] * 31})
    assert select_transaction(older, root_b, record, record_b)["slot"] == "B"
    torn_record = bytearray(record_b)
    torn_record[200] = 1
    assert select_transaction(older, root_b, record, torn_record)["reason"] == "fallback"
    try:
        select_transaction(encode_slot({**values, "root_generation": 8}), bytes(SLOT_BYTES), record, bytes(SLOT_BYTES))
    except FormatError as error:
        assert str(error) == "allocator_mismatch"
    else:
        raise AssertionError("unpaired metadata accepted")
    bad_record = encode_record({"slot": "A", "generation": 7, "used": 4, "bitmap": [7] + [0] * 31})
    try:
        select_transaction(older, bytes(SLOT_BYTES), bad_record, bytes(SLOT_BYTES))
    except FormatError as error:
        assert str(error) == "allocator_mismatch"
    else:
        raise AssertionError("inconsistent allocator record accepted")
    object_payload = bytearray(1024)
    object_payload[:600] = bytes([0x5A]) * 600
    object_header = encode_data_header(8, 600, object_payload)
    assert decode_data_header(object_header)["payload_bytes"] == 600
    verify_data_payload(decode_data_header(object_header), object_payload)
    for index in range(SLOT_BYTES):
        for bit in range(8):
            changed = bytearray(object_header)
            changed[index] ^= 1 << bit
            try:
                decode_data_header(changed)
            except FormatError:
                continue
            raise AssertionError(f"accepted data header flip at {index}:{bit}")
    corrupted = bytearray(object_payload)
    corrupted[700] = 1
    try:
        verify_data_payload(decode_data_header(object_header), corrupted)
    except FormatError as error:
        assert str(error) == "padding"
    else:
        raise AssertionError("nonzero payload padding accepted")
    corrupted = bytearray(object_payload)
    corrupted[300] ^= 1
    try:
        verify_data_payload(decode_data_header(object_header), corrupted)
    except FormatError as error:
        assert str(error) == "payload_checksum"
    else:
        raise AssertionError("payload bit corruption accepted")
    replicated_header = encode_replicated_data_header(8, 600, object_payload, 7)
    decoded_replicated = decode_data_header(replicated_header)
    assert decoded_replicated["version"] == 2 and decoded_replicated["replica_lba"] == 7
    for index in range(SLOT_BYTES):
        for bit in range(8):
            changed = bytearray(replicated_header)
            changed[index] ^= 1 << bit
            try:
                decode_data_header(changed)
            except FormatError:
                continue
            raise AssertionError(f"accepted replicated header flip at {index}:{bit}")
    btree_node = encode_btree_node("leaf", 0, [10, 20, 30], [100, 200, 300])
    assert decode_btree_node(btree_node) == {"kind": "leaf", "height": 0, "count": 3,
                                              "keys": [10, 20, 30], "slots": [100, 200, 300]}
    for index in range(SLOT_BYTES):
        for bit in range(8):
            changed = bytearray(btree_node)
            changed[index] ^= 1 << bit
            try:
                decode_btree_node(changed)
            except FormatError:
                continue
            raise AssertionError(f"accepted btree flip at {index}:{bit}")
    manifest = encode_manifest(99, 2)
    assert decode_manifest(manifest) == {"btree_root_lba": 99, "entry_count": 2}
    inode = encode_inode("file", b"/A.TXT", 20, 600)
    assert decode_inode(inode) == {"kind": "file", "path": b"/A.TXT", "data_lba": 20, "size_bytes": 600}
    assert aurora_path_hash(b"/A.TXT") == 0xA143C4DC2D80824B
    for name, encoded in (("manifest", manifest), ("inode", inode)):
        for index in range(SLOT_BYTES):
            for bit in range(8):
                changed = bytearray(encoded)
                changed[index] ^= 1 << bit
                try:
                    decode_manifest(changed) if name == "manifest" else decode_inode(changed)
                except FormatError:
                    continue
                raise AssertionError(f"accepted {name} flip at {index}:{bit}")
    print("aurorafs-format self-test: PASS")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("slots", nargs="*", type=Path)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--transaction", action="store_true")
    parser.add_argument("--data-object", action="store_true")
    parser.add_argument("--replicated-object", action="store_true")
    parser.add_argument("--btree-node", action="store_true")
    parser.add_argument("--manifest", action="store_true")
    parser.add_argument("--inode", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return 0
    expected = 1 if (args.btree_node or args.manifest or args.inode) else 4 if args.transaction else 6 if args.replicated_object else 3 if args.data_object else 2
    if len(args.slots) != expected:
        parser.error(f"provide exactly {expected} 512-byte slot files")
    try:
        if args.manifest:
            result = decode_manifest(args.slots[0].read_bytes())
        elif args.inode:
            result = decode_inode(args.slots[0].read_bytes())
        elif args.btree_node:
            result = decode_btree_node(args.slots[0].read_bytes())
        elif args.replicated_object:
            primary = decode_data_header(args.slots[0].read_bytes())
            primary_payload = args.slots[1].read_bytes() + args.slots[2].read_bytes()
            replica = decode_data_header(args.slots[3].read_bytes())
            replica_payload = args.slots[4].read_bytes() + args.slots[5].read_bytes()
            if primary["version"] != 2 or replica["version"] != 2 \
                    or primary["replica_lba"] == 0 or replica["replica_lba"] == 0 \
                    or primary["replica_lba"] == replica["replica_lba"] \
                    or any(primary[key] != replica[key] for key in
                           ("generation", "payload_bytes", "payload_sectors", "payload_crc32c")):
                raise FormatError("replica_mismatch")
            verify_data_payload(primary, primary_payload)
            verify_data_payload(replica, replica_payload)
            result = {"verified": True, "primary": primary, "replica": replica}
        elif args.data_object:
            header = decode_data_header(args.slots[0].read_bytes())
            payload = args.slots[1].read_bytes() + args.slots[2].read_bytes()
            verify_data_payload(header, payload)
            result = {"verified": True, "header": header}
        elif args.transaction:
            result = select_transaction(*(path.read_bytes() for path in args.slots))
        else:
            result = select_latest(args.slots[0].read_bytes(), args.slots[1].read_bytes())
    except (OSError, FormatError) as error:
        print(f"aurorafs-format: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, indent=2, sort_keys=True) if args.json else json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
