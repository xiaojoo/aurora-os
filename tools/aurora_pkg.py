#!/usr/bin/env python3
"""`.aurpkg` v1 独立宿主工具（与 crates/aurorafs-pkg 不共享实现）。

用途：
  build  生成仓库内 `store-demo.aurpkg` 夹具（固定测试 seed，可复现）；
  verify 解析并验签一个包，打印摘要 / 报出具名错误；
  self-test 对夹具生成三个负样本并断言各自精确变红（签名 / 路径 / 数据段）。

注意：DEV_SEED 只用于夹具与自测，不是生产钥匙，也不是生产信任锚。
Lamport 是一次性签名；本工具不会用同一 seed 签两条不同消息。
"""
from __future__ import annotations

import argparse
import hashlib
import json
import struct
import sys

MAGIC = b"AURPKG01"
VERSION = 1
HEADER_BYTES = 128
ENTRY_BYTES = 176
PATH_FIELD_BYTES = 128
PATH_MAX = 127
NAME_BYTES = 32
MAX_ENTRIES = 16
MAX_FILE_BYTES = 1024 * 1024
MAX_PACKAGE_BYTES = 8 * 1024 * 1024
SIG_MAGIC = b"AURASIG1"
SIG_HEADER_BYTES = 8
PK_BYTES = 512 * 32
SIG_BYTES = 256 * 32
SIG_SECTION_BYTES = SIG_HEADER_BYTES + PK_BYTES + SIG_BYTES
DOMAIN = b"AURPKG01-SIG"
KIND_FILE = 1
KIND_DIR = 2
MODE_EXEC = 1

DEV_SEED = b"S" * 32
KEY_LABEL = b"aurora-lamport"


def crc32c(data: bytes) -> int:
    crc = 0xFFFFFFFF
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = (crc >> 1) ^ 0x82F63B78 if crc & 1 else crc >> 1
    return crc ^ 0xFFFFFFFF


def sha256(data: bytes) -> bytes:
    return hashlib.sha256(data).digest()


def derive_item(seed: bytes, i: int) -> bytes:
    return sha256(seed + KEY_LABEL + struct.pack(">I", i))


def derive_pk(seed: bytes) -> bytes:
    return b"".join(sha256(derive_item(seed, i)) for i in range(512))


def sign(seed: bytes, msg: bytes) -> bytes:
    digest = sha256(msg)
    out = bytearray()
    for i in range(256):
        bit = (digest[i // 8] >> (7 - (i % 8))) & 1
        out += derive_item(seed, i * 2 + bit)
    return bytes(out)


def verify_lamport(anchor: bytes, pk: bytes, sig: bytes, msg: bytes) -> None:
    if len(pk) != PK_BYTES or len(sig) != SIG_BYTES:
        raise PkgError("signature", "bad lamport length")
    if sha256(pk) != anchor:
        raise PkgError("signature", "anchor mismatch")
    digest = sha256(msg)
    for i in range(256):
        bit = (digest[i // 8] >> (7 - (i % 8))) & 1
        given = sig[i * 32 : (i + 1) * 32]
        want = pk[(i * 2 + bit) * 32 : (i * 2 + bit + 1) * 32]
        if sha256(given) != want:
            raise PkgError("signature", f"bit mismatch at {i}")


DEV_ANCHOR = sha256(derive_pk(DEV_SEED))


class PkgError(Exception):
    def __init__(self, reason: str, detail: str = "") -> None:
        super().__init__(f"{reason}: {detail}")
        self.reason = reason
        self.detail = detail


def validate_package_path(path: bytes) -> None:
    if not path:
        raise PkgError("path", "empty")
    if len(path) > PATH_MAX:
        raise PkgError("path", "too long")
    if path[0] != ord("/"):
        raise PkgError("path", "not absolute")
    if len(path) == 1:
        raise PkgError("path", "root path")
    if path.endswith(b"/"):
        raise PkgError("path", "trailing slash")
    for seg in path[1:].split(b"/"):
        if not seg:
            raise PkgError("path", "empty segment")
        if seg == b".":
            raise PkgError("path", "dot segment")
        if seg == b"..":
            raise PkgError("path", "dotdot segment")
        for b in seg:
            ch = chr(b)
            if not (ch.isascii() and (ch.isalnum() or ch in "._-")):
                raise PkgError("path", "bad char")


def validate_name(name: bytes) -> bool:
    if not name or len(name) > NAME_BYTES:
        return False
    if not (chr(name[0]).islower() or chr(name[0]).isdigit()):
        return False
    if not (chr(name[-1]).islower() or chr(name[-1]).isdigit()):
        return False
    return all(chr(b).islower() or chr(b).isdigit() or chr(b) == "-" for b in name)


def parse_package(data: bytes, anchor: bytes | None = None):
    if anchor is None:
        anchor = DEV_ANCHOR
    if len(data) > MAX_PACKAGE_BYTES:
        raise PkgError("length", "too large")
    if len(data) < HEADER_BYTES + SIG_SECTION_BYTES:
        raise PkgError("length", "too short")
    if data[:8] != MAGIC:
        raise PkgError("magic", "bad magic")
    version, header_bytes, flags = struct.unpack_from("<HHI", data, 8)
    if version != VERSION or header_bytes != HEADER_BYTES:
        raise PkgError("version", f"version={version} header={header_bytes}")
    if flags != 0 or any(data[68:72]) or any(data[80:124]):
        raise PkgError("reserved", "non-zero flags/reserved")
    (name_len,) = struct.unpack_from("<I", data, 16)
    if name_len == 0 or name_len > NAME_BYTES:
        raise PkgError("name", "bad name_len")
    name = data[20 : 20 + name_len]
    if not validate_name(name) or any(data[20 + name_len : 52]):
        raise PkgError("name", "bad name bytes")
    (release,) = struct.unpack_from("<I", data, 52)
    if release == 0:
        raise PkgError("release", "zero release")
    count, manifest_bytes, payload_bytes, reserved0 = struct.unpack_from("<IIII", data, 56)
    (total,) = struct.unpack_from("<Q", data, 72)
    (header_crc,) = struct.unpack_from("<I", data, 124)
    if reserved0 != 0 or any(data[80:124]):
        raise PkgError("reserved", "non-zero reserved")
    if header_crc != crc32c(data[:124]):
        raise PkgError("header_crc", "header crc mismatch")
    if count == 0 or count > MAX_ENTRIES:
        raise PkgError("entries", f"count={count}")
    if manifest_bytes != count * ENTRY_BYTES:
        raise PkgError("manifest_len", "manifest size mismatch")
    expected_total = HEADER_BYTES + manifest_bytes + payload_bytes + SIG_SECTION_BYTES
    if total != expected_total or len(data) != expected_total:
        raise PkgError("length", f"total={total} expected={expected_total} actual={len(data)}")
    manifest_start = HEADER_BYTES
    data_start = manifest_start + manifest_bytes
    sig_off = data_start + payload_bytes
    if data[sig_off : sig_off + 8] != SIG_MAGIC:
        raise PkgError("signature", "bad signature magic")

    entries = []
    cursor = data_start
    seen = {}
    for i in range(count):
        base = manifest_start + i * ENTRY_BYTES
        path_len, data_len, kind, mode = struct.unpack_from("<IIII", data, base)
        digest = data[base + 16 : base + 48]
        if path_len == 0 or path_len > PATH_MAX:
            raise PkgError("path", "bad path_len")
        path = data[base + 48 : base + 48 + path_len]
        if any(data[base + 48 + path_len : base + ENTRY_BYTES]):
            raise PkgError("path", "non-zero path padding")
        validate_package_path(path)
        if path in seen:
            raise PkgError("duplicate", path.decode("ascii", "replace"))
        parent = b"/" if path.count(b"/") == 1 else path[: path.rfind(b"/")]
        if parent != b"/" and seen.get(parent) != KIND_DIR:
            raise PkgError("parent", f"missing parent for {path!r}")
        if kind == KIND_FILE:
            if mode & ~MODE_EXEC:
                raise PkgError("mode", f"mode={mode}")
            if data_len == 0 or data_len > MAX_FILE_BYTES:
                raise PkgError("file_payload", f"len={data_len}")
            end = cursor + data_len
            if end > sig_off:
                raise PkgError("payload_len", "payload overrun")
            payload = data[cursor:end]
            if sha256(payload) != digest:
                raise PkgError("digest", path.decode("ascii", "replace"))
            cursor = end
            entries.append(
                {
                    "path": path.decode("ascii"),
                    "kind": "file",
                    "mode": mode,
                    "data_len": data_len,
                    "data_offset": cursor - data_len,
                    "sha256": digest.hex(),
                }
            )
        elif kind == KIND_DIR:
            if mode != 0 or data_len != 0 or any(digest):
                raise PkgError("dir_payload", "directory has payload/mode/digest")
            entries.append(
                {"path": path.decode("ascii"), "kind": "dir", "mode": 0, "data_len": 0, "sha256": digest.hex()}
            )
        else:
            raise PkgError("kind", f"kind={kind}")
        seen[path] = kind
    if cursor != sig_off:
        raise PkgError("payload_len", "unconsumed payload")
    digest_all = sha256(data[:sig_off])
    msg = DOMAIN + digest_all
    pk = data[sig_off + SIG_HEADER_BYTES : sig_off + SIG_HEADER_BYTES + PK_BYTES]
    sig = data[sig_off + SIG_HEADER_BYTES + PK_BYTES :]
    verify_lamport(anchor, pk, sig, msg)
    return {
        "name": name.decode("ascii"),
        "release": release,
        "entries": entries,
        "entry_count": count,
        "payload_bytes": payload_bytes,
        "total_bytes": total,
        "package_sha256": digest_all.hex(),
        "pk_sha256": sha256(pk).hex(),
    }


def encode_header(name: bytes, release: int, count: int, manifest_bytes: int, payload_bytes: int, total_bytes: int) -> bytes:
    hdr = bytearray(HEADER_BYTES)
    hdr[0:8] = MAGIC
    struct.pack_into("<HHI", hdr, 8, VERSION, HEADER_BYTES, 0)
    struct.pack_into("<I", hdr, 16, len(name))
    hdr[20 : 20 + len(name)] = name
    struct.pack_into("<I", hdr, 52, release)
    struct.pack_into("<IIII", hdr, 56, count, manifest_bytes, payload_bytes, 0)
    struct.pack_into("<Q", hdr, 72, total_bytes)
    struct.pack_into("<I", hdr, 124, crc32c(hdr[:124]))
    return bytes(hdr)


def build_package(entries: list[tuple[bytes, int, int, bytes]], name: bytes = b"demo", release: int = 1, seed: bytes = DEV_SEED) -> bytes:
    count = len(entries)
    manifest_bytes = count * ENTRY_BYTES
    payload = b"".join(data for _, kind, _, data in entries if kind == KIND_FILE)
    total = HEADER_BYTES + manifest_bytes + len(payload) + SIG_SECTION_BYTES
    out = bytearray(encode_header(name, release, count, manifest_bytes, len(payload), total))
    for path, kind, mode, data in entries:
        ent = bytearray(ENTRY_BYTES)
        struct.pack_into("<IIII", ent, 0, len(path), len(data) if kind == KIND_FILE else 0, kind, mode)
        if kind == KIND_FILE:
            ent[16:48] = sha256(data)
        ent[48 : 48 + len(path)] = path
        out += ent
    out += payload
    signed = bytes(out)
    out += SIG_MAGIC
    pk = derive_pk(seed)
    out += pk
    msg = DOMAIN + sha256(signed)
    out += sign(seed, msg)
    assert len(out) == total
    return bytes(out)


def fixture_entries(hello_elf: bytes) -> list[tuple[bytes, int, int, bytes]]:
    return [
        (b"/pkgs", KIND_DIR, 0, b""),
        (b"/pkgs/demo", KIND_DIR, 0, b""),
        (b"/pkgs/demo/bin", KIND_DIR, 0, b""),
        (b"/pkgs/demo/bin/hello.elf", KIND_FILE, MODE_EXEC, hello_elf),
        (b"/pkgs/demo/share", KIND_DIR, 0, b""),
        (b"/pkgs/demo/share/readme.txt", KIND_FILE, 0, b"aurora-store demo package\n"),
    ]


def cmd_build(args) -> int:
    with open(args.input, "rb") as f:
        hello = f.read()
    data = build_package(fixture_entries(hello), name=args.name.encode(), release=args.release)
    with open(args.out, "wb") as f:
        f.write(data)
    info = parse_package(data)
    print(
        "SUMMARY: PASS built={} name={} release={} entries={} total={} sha256={} anchor={}".format(
            args.out, info["name"], info["release"], info["entry_count"], info["total_bytes"],
            info["package_sha256"], DEV_ANCHOR.hex(),
        )
    )
    return 0


def cmd_verify(args) -> int:
    with open(args.pkg, "rb") as f:
        data = f.read()
    anchor = bytes.fromhex(args.anchor) if args.anchor else DEV_ANCHOR
    try:
        info = parse_package(data, anchor)
    except PkgError as exc:
        print(f"SUMMARY: FAIL reason={exc.reason} detail={exc.detail}")
        return 1
    info["anchor"] = anchor.hex()
    print(json.dumps(info, ensure_ascii=False, indent=2))
    print(
        "SUMMARY: PASS name={} release={} entries={} total={} sha256={} anchor={}".format(
            info["name"], info["release"], info["entry_count"], info["total_bytes"],
            info["package_sha256"], info["pk_sha256"],
        )
    )
    return 0


def self_test(data: bytes) -> list[tuple[str, str]]:
    results = []
    good = parse_package(data)

    bad_sig = bytearray(data)
    bad_sig[-1] ^= 0x01
    try:
        parse_package(bytes(bad_sig))
        raise AssertionError("bad signature mutant stayed green")
    except PkgError as exc:
        assert exc.reason == "signature", exc
        results.append(("bad_signature", exc.reason))

    trav = bytearray(data)
    base = HEADER_BYTES + ENTRY_BYTES
    path = b"/pkgs/../evil"
    struct.pack_into("<I", trav, base, len(path))
    trav[base + 48 : base + ENTRY_BYTES] = b"\x00" * (ENTRY_BYTES - 48)
    trav[base + 48 : base + 48 + len(path)] = path
    try:
        parse_package(bytes(trav))
        raise AssertionError("traversal mutant stayed green")
    except PkgError as exc:
        assert exc.reason == "path", exc
        results.append(("traversal_path", exc.reason))

    tampered = bytearray(data)
    sig_off = len(data) - SIG_SECTION_BYTES
    tampered[sig_off - 1] ^= 0x01
    try:
        parse_package(bytes(tampered))
        raise AssertionError("tampered data mutant stayed green")
    except PkgError as exc:
        assert exc.reason == "digest", exc
        results.append(("tampered_data", exc.reason))

    bad_hdr = bytearray(data)
    bad_hdr[124] ^= 0x01
    try:
        parse_package(bytes(bad_hdr))
        raise AssertionError("bad header crc mutant stayed green")
    except PkgError as exc:
        assert exc.reason == "header_crc", exc
        results.append(("bad_header_crc", exc.reason))

    dup = bytearray(data)
    base = HEADER_BYTES + ENTRY_BYTES
    path = b"/pkgs"
    struct.pack_into("<I", dup, base, len(path))
    dup[base + 48 : base + ENTRY_BYTES] = b"\x00" * (ENTRY_BYTES - 48)
    dup[base + 48 : base + 48 + len(path)] = path
    try:
        parse_package(bytes(dup))
        raise AssertionError("duplicate path mutant stayed green")
    except PkgError as exc:
        assert exc.reason == "duplicate", exc
        results.append(("duplicate_path", exc.reason))

    parent = bytearray(data)
    base = HEADER_BYTES + ENTRY_BYTES
    path = b"/other/deep"
    struct.pack_into("<I", parent, base, len(path))
    parent[base + 48 : base + ENTRY_BYTES] = b"\x00" * (ENTRY_BYTES - 48)
    parent[base + 48 : base + 48 + len(path)] = path
    try:
        parse_package(bytes(parent))
        raise AssertionError("missing parent mutant stayed green")
    except PkgError as exc:
        assert exc.reason == "parent", exc
        results.append(("missing_parent", exc.reason))
    return results


def cmd_self_test(args) -> int:
    with open(args.pkg, "rb") as f:
        data = f.read()
    try:
        info = parse_package(data)
    except PkgError as exc:
        print(f"SUMMARY: FAIL reason={exc.reason} detail={exc.detail}")
        return 1
    results = self_test(data)
    for name, reason in results:
        print(f"self-test mutant {name}: RED reason={reason}")
    print(
        "SUMMARY: PASS self-test={} fixture={} entries={} anchor={}".format(
            len(results), args.pkg, info["entry_count"], DEV_ANCHOR.hex()
        )
    )
    return 0


def main() -> int:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("build")
    b.add_argument("--input", required=True)
    b.add_argument("--out", required=True)
    b.add_argument("--name", default="demo")
    b.add_argument("--release", type=int, default=1)
    b.set_defaults(func=cmd_build)
    v = sub.add_parser("verify")
    v.add_argument("--pkg", required=True)
    v.add_argument("--anchor")
    v.set_defaults(func=cmd_verify)
    s = sub.add_parser("self-test")
    s.add_argument("--pkg", required=True)
    s.set_defaults(func=cmd_self_test)
    args = ap.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())