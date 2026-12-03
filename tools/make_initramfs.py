from pathlib import Path
import argparse
import hashlib

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "kernel" / "fixtures" / "initramfs.cpio"

RECORDS = [
    ("init", 0o100755, b"aurora-init\n"),
    ("etc", 0o040755, b""),
    ("etc/config", 0o100644, b"mode=probe\n"),
    ("dir", 0o040755, b""),
    ("dir/file", 0o100644, bytes(range(64))),
    ("link", 0o120777, b"init"),
]


def align4(data: bytes) -> bytes:
    return data + b"\0" * ((-len(data)) % 4)


def record(ino: int, name: str, mode: int, data: bytes) -> bytes:
    encoded = name.encode("ascii") + b"\0"
    fields = [
        ino, mode, 0, 0, 1, 0, len(data),
        0, 0, 0, 0, len(encoded), 0,
    ]
    header = b"070701" + b"".join(f"{value:08x}".encode("ascii") for value in fields)
    assert len(header) == 110
    return align4(header + encoded) + align4(data)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--product", action="store_true")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    out = args.out or OUT
    records = RECORDS
    if args.product:
        init = (ROOT / "kernel" / "fixtures" / "shell.elf").read_bytes()
        records = [
            ("init", 0o100755, init),
            ("etc", 0o040755, b""),
            ("etc/config", 0o100644, b"mode=product\n"),
            ("dir", 0o040755, b""),
            ("dir/file", 0o100644, bytes(range(64))),
            ("link", 0o120777, b"init"),
        ]
    image = b"".join(record(i + 1, *item) for i, item in enumerate(records))
    image += record(len(records) + 1, "TRAILER!!!", 0, b"")
    image += b"\0" * ((-len(image)) % 512)
    out.parent.mkdir(parents=True, exist_ok=True)
    changed = not out.exists() or out.read_bytes() != image
    out.write_bytes(image)
    print(f"initramfs: {out} {len(image)} bytes sha256={hashlib.sha256(image).hexdigest()} {'updated' if changed else 'unchanged'}")


if __name__ == "__main__":
    main()
