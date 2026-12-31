"""Locate the first/rebuilt P2 kernel difference without relaxing ELF identity."""

import argparse
import hashlib
from pathlib import Path
import sys
import tempfile


def compare(first, rebuilt, section, loads):
    """Check the entire file, including padding and all program headers."""
    _, kind, flags, _, start, size, *_ = section
    end = start + size
    if kind != 3 or flags & 2 or not (0 < start < end <= len(first)):
        raise ValueError("expected an unallocated SHT_STRTAB")
    if not loads or any(seg["offset"] < end and seg["offset"] + seg["filesz"] > start
                        for seg in loads if seg["filesz"]):
        raise ValueError("missing PT_LOAD or overlap with .strtab")
    if first[:start] != rebuilt[:start] or first[end:] != rebuilt[end:]:
        raise ValueError("difference outside .strtab")
    count = sum(a != b for a, b in zip(first[start:end], rebuilt[start:end], strict=True))
    if not count:
        raise ValueError("expected different first and rebuilt kernels")
    return f".strtab offset={start} size={size} different={count} outside=0 PT_LOAD={len(loads)} identical"


def read_kernel(archive, images, run):
    import esp_image

    with (images / f"{run}-build" / "aurora.img").open("rb") as disk:
        disk.seek(esp_image.ESP_START_LBA * esp_image.SECTOR)
        data = esp_image.read_back(disk.read())["/boot/aurora.bin"]
    digest = hashlib.sha256(data).hexdigest()
    record = (archive / run / "run-001.sha256").read_text(encoding="ascii").strip()
    if record != f"{digest}  aurora-kernel":
        raise ValueError(f"{run}: disk and run ELF disagree")
    print(f"{run}  {digest}  {len(data)} bytes")
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--images", type=Path, required=True)
    args = parser.parse_args()
    if not Path("tools/aurora.py").is_file():
        parser.error("run from the Aurora OS repository root")
    sys.path.insert(0, str(Path("tools").resolve()))
    import aurora

    first = read_kernel(args.archive, args.images, "shots-1")
    rebuilt = read_kernel(args.archive, args.images, "restored")
    # Reuse the runner's ELF section reader, which accepts a file path.
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "first.elf"
        path.write_bytes(first)
        _, sections = aurora._elf_sections(path)
    print(compare(first, rebuilt, sections[".strtab"], aurora.elf64_host_parse(first)["loads"]))


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError, AssertionError) as error:
        sys.exit(str(error))
