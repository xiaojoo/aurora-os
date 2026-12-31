"""Independent offline replay of the G6 asynchronous scanout lab.

Run with python -B audit_lab.py for both accelerators. Only frames 0, 1 and 10000
were captured. Per-frame guest checks are attested by completion of probe.rs.
"""

import argparse
from hashlib import sha256
from pathlib import Path
import re
import sys


from platform_evidence import check_platform

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1] / "aurora-os"
ARCHIVE = REPO / "build/gpu-verify/flip-dzzQlQdX"
RUNS = {"kvm": "kvm-audit.OBzZrKjt", "tcg": "tcg-audit.flEI5oHv"}
BOARDS = ("virtio-vga", "virtio-gpu-pci")
SHOTS = (0, 1, 10_000)
W, H = 1280, 800
FULL = "w 1280, h 800, x 0, y 0"
XFER = "virtio_gpu_cmd_res_xfer_toh_2d res 0x{}"
BIND = "virtio_gpu_cmd_set_scanout id 0, res 0x{}, "
FLUSH = "virtio_gpu_cmd_res_flush res 0x{}, "
BEFORE = "((0, 0), 0, 7)"
PAIR = "((1, 5), 2068, 13)"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def check_sources(repo, manifest, probe):
    """Recreate the lab entry point in memory, preserving original line endings."""
    files = ["main.rs"]
    files.extend(f"display/{name}.rs" for name in ("output", "frame", "flip_history", "damage"))
    files.extend(f"driver/virtio/gpu/{name}.rs" for name in (
        "backing", "control", "cursor", "device", "flip", "layout", "mod", "protocol", "swap"))
    rows = manifest.splitlines()
    require(len(rows) == len(files), "lab.sha256: incomplete manifest")
    for name, row in zip(files, rows):
        path = "kernel/src/" + name
        data = (repo / path).read_bytes()
        if name == "main.rs":
            data = data.replace(b"display::output::start();", b"display::output::lab();", 1)
        elif name == "display/output.rs":
            data += probe
        require(row == f"{sha256(data).hexdigest()}  {path}", f"lab.sha256: mismatch {path}")
    return len(rows)


def image_id(info, build):
    """Cross-check the shared image metadata before checking each boot."""
    fields = [line.strip() for line in build.splitlines()
              if line.strip().startswith(("variant=", "elf_sha256=", "elf_bytes="))]
    require(fields == info.splitlines()[:3] and len(fields) == 3 and
            fields[0] == "variant=gpu-async" and re.fullmatch("elf_bytes=[1-9][0-9]*", fields[2])
            and re.fullmatch("elf_sha256=[0-9a-f]{64}", fields[1]),
            "lab-image.out and image-info.txt must identify the same gpu-async build")
    return fields[1].split("=")[1]


def check_serial(board, serial, summary, accel="kvm"):
    start = "[info] 0x00000000 boot-ok:"
    require(serial.count(start) == 1 and serial.endswith("\n"), "missing or repeated boot / truncated serial")
    lines = serial[serial.index(start):].splitlines()
    for i, line in enumerate(lines):
        require(re.fullmatch(rf"\[(?:info|p4|exit)\] 0x{i:08x} .+", line),
                f"serial: bad sequence or diagnostic at record {i:#x}")
    check_platform(serial, board, accel)
    expected = [
        f"flip-lab: before={BEFORE}",
        "gpu: version_1=true controlq=ready cursorq=true scanouts=1",
        "gpu: display_info=ok scanout=0 enabled=true preferred=1280x800",
        "display-output: virtio-gpu ready 1280x800",
        f"flip-lab: pair={PAIR}",
        *(f"flip-lab: hold={n}" for n in SHOTS),
        f"flip-lab: run=Ok(()) reset=Ok(()) after={BEFORE}",
    ]
    tail = [f"[info] 0x{i:08x} {msg}" for i, msg in enumerate(expected, 0x38)]
    require(lines[0x38:] == tail + ["[exit] 0x00000041 qemu-exit=33"]
            and not any("flip-lab:" in line or "[exit]" in line for line in lines[:0x38]),
            "serial: unexpected setup, counters, hold sequence, reset or exit")
    host = summary.splitlines()
    require(len(host) == 15 and re.fullmatch(r"exit 33 time \d+(?:\.\d+)?", host[3]),
            "host: expected exit 33 and complete summary")
    require(host == [
        *(f"QMP {n} OK" for n in SHOTS), host[3],
        *(line for line in tail if "flip-lab:" in line),
        "batches, rectangles (10000, 19999)",
        *(f"pixels {n} {W * H} OK" for n in SHOTS), f"verified {board}",
    ], "host: QMP, guest transcript or result disagrees")


def check_trace(board, trace):
    require(trace.endswith("\n"), "trace: missing final newline")
    lines = trace.splitlines()
    pos = 0
    batch = 0

    def expect(want):
        nonlocal pos
        got = lines[pos] if pos < len(lines) else "<EOF>"
        if want != got:
            raise ValueError(f"trace:{pos + 1} batch {batch}: expected {want}, got {got}")
        pos += 1

    def create(slot, fmt=2, size="1280, h 800"):
        expect(f"virtio_gpu_cmd_res_create_2d res 0x{slot}, fmt 0x{fmt}, w {size}")
        expect(f"virtio_gpu_cmd_res_back_attach res 0x{slot}")

    def ps2(count):
        nonlocal pos
        for _ in range(count):
            require(pos < len(lines) and re.fullmatch(r"ps2_read_data 0x[0-9a-f]+", lines[pos]),
                    f"trace:{pos + 1} expected PS/2 read")
            pos += 1

    # Keep the PCI firmware's display separate from the guest's cursor (both use 2).
    if board == "virtio-gpu-pci":
        create(1, size="640, h 480")
        expect(BIND.format(1) + "w 640, h 480, x 0, y 0")
        create(2)
        expect(BIND.format(2) + FULL)
        expect(FLUSH.format(2) + FULL)
        ps2(10)
        for _ in range(281):
            expect(XFER.format(2))
            rect = re.fullmatch(FLUSH.format(2) + r"w (\d+), h (\d+), x (\d+), y (\d+)",
                                lines[pos] if pos < len(lines) else "")
            require(rect, f"trace:{pos + 1} expected firmware FLUSH")
            w, h, x, y = map(int, rect.groups())
            require(0 < w <= W - x and 0 < h <= H - y, f"trace:{pos + 1} firmware bounds")
            pos += 1
        ps2(1)
    else:
        ps2(11)
    firmware = pos - 11
    create(1)
    expect(XFER.format(1))
    expect(BIND.format(1) + FULL)
    expect(FLUSH.format(1) + FULL)
    create(2, 1, "64, h 64")
    expect(XFER.format(2))
    expect("virtio_gpu_update_cursor scanout 0, x 640, y 400, update, res 0x2")
    expect(XFER.format(1))
    expect(FLUSH.format(1) + FULL)
    create(3)

    rects = 0
    previous = None
    for batch in range(1, 10_001):
        slot, x = (3, 200) if batch % 2 else (1, 900)
        current = f"w 1, h 1, x {x}, y 350"
        damage = (current, previous) if previous else (FULL,)
        for _ in damage:
            expect(XFER.format(slot))
        if batch == 1:
            expect("virtio_gpu_update_cursor scanout 0, x 650, y 400, move, res 0x2")
        expect(BIND.format(slot) + FULL)
        for area in damage:
            expect(FLUSH.format(slot) + area)
            rects += 1
        previous = current
    require(pos == len(lines), f"trace:{pos + 1} unexpected trailing event")
    return firmware, batch, rects


def check_ppm(n, data):
    header = b"P6\n1280 800\n255\n"
    require(data.startswith(header) and len(data) == len(header) + W * H * 3,
            f"{n}.ppm: unexpected header or size")
    pixels = data[len(header):]
    expected = bytearray(len(pixels))
    for k in range(max(1, n - 1), n + 1):
        x = 200 if k % 2 else 900
        i = 3 * (350 * W + x)
        expected[i:i + 3] = (0x800000 + k).to_bytes(3, "big")
    if pixels != expected:
        index = next(i for i, byte in enumerate(pixels) if byte != expected[i]) // 3
        rgb = slice(index * 3, index * 3 + 3)
        raise ValueError(f"{n}.ppm: ({index % W},{index // W}) "
                         f"got #{pixels[rgb].hex()} expected #{expected[rgb].hex()}")


def audit(root, accel, source):
    matched = check_sources(source, (root / "lab.sha256").read_text(encoding="ascii"),
                            (HERE / "probe.rs").read_bytes())
    print(f"lab.sha256: {matched}/{matched} OK")
    require((root / "status.txt").read_text(encoding="ascii").splitlines()
            == [f"{board} 0" for board in BOARDS], "incomplete board list or nonzero probe exit")
    require((root / "probe.py").read_bytes() == (HERE / "probe.py").read_bytes(),
            "different probe.py")
    disk = (root / "disk.digest").read_text(encoding="ascii").strip()
    require(re.fullmatch("[0-9a-f]{64}", disk), "invalid disk digest")
    elf = image_id((root / "image-info.txt").read_text(encoding="utf-8"),
                   (root / "lab-image.out").read_text(encoding="utf-8"))
    print("lab image metadata:", elf)
    for board in BOARDS:
        run = root / board
        try:
            require((run / "boot.sha256").read_text(encoding="ascii") == f"{elf}  /boot/aurora.bin\n",
                    "boot ELF disagrees with image metadata")
            check_serial(board, (run / "serial.log").read_text(encoding="utf-8"),
                         (root / f"{board}.out").read_text(encoding="utf-8"), accel)
            fw, count, rects = check_trace(board, (run / "trace.log").read_text(encoding="ascii"))
            for n in SHOTS:
                check_ppm(n, (run / f"{n}.ppm").read_bytes())
        except ValueError as exc:
            raise ValueError(f"{board}: {exc}") from exc
        print(f"{board} {accel.upper()} rc=33 usage={BEFORE} -> {PAIR} -> {BEFORE} "
              f"firmware={fw} flips={count} rects={rects} pixels={W * H * len(SHOTS)} OK")
    return elf, disk


def check_matrix(archive, source):
    images = [audit(archive / folder, accel, source) for accel, folder in RUNS.items()]
    require(len(set(images)) == 1, "KVM and TCG used different boot images")
    print(f"same image {images[0][1]} on KVM and TCG")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, nargs="?", default=ARCHIVE)
    parser.add_argument("--source", type=Path, default=REPO, help="Aurora tree to compare with lab.sha256")
    args = parser.parse_args()
    try:
        check_matrix(args.archive, args.source)
    except (OSError, ValueError) as error:
        sys.exit(f"Lab audit failed: {error}")
