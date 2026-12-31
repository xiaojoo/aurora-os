#!/usr/bin/env python3
"""QMP capture and whole-frame G0 framebuffer and G4 scanout checks."""
from __future__ import annotations

import argparse
import json
import math
import statistics
import sys
import time
from collections.abc import Callable
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from aurora import ppm_read, qmp_screendump  # noqa: E402
from gpu_matrix import GPU_QDEV_ID  # noqa: E402


RGB = tuple[int, int, int]
Ppm = tuple[int, int, bytes] | str
BLACK, WHITE = b"\x00\x00\x00", b"\xff\xff\xff"
RED, GREEN, BLUE = b"\xff\x00\x00", b"\x00\xff\x00", b"\x00\x00\xff"
MAGENTA = b"\xff\x00\xff"


def _check_rows(width: int, height: int, pixels: bytes, expected: Callable[[int], bytes]) -> list[str]:
    """Compare every byte. Report the first differing pixel even for a single bad channel."""
    stride = width * 3
    if len(pixels) != height * stride:
        return [f"invalid PPM payload: {width}x{height} bytes={len(pixels)}"]
    for y in range(height):
        row = pixels[y * stride:(y + 1) * stride]
        want = expected(y)
        if row != want:
            x = next(i for i, (a, b) in enumerate(zip(row, want)) if a != b) // 3
            pixel = slice(x * 3, x * 3 + 3)
            return [f"pixel ({x},{y})=#{row[pixel].hex()}, expected #{want[pixel].hex()}"]
    return []


def check_pattern(ppm: Ppm, *, d2: bool = False) -> list[str]:
    """G0 framebuffer bars, optionally at the D2 64x64 green overlay handshake."""
    if isinstance(ppm, str):
        return [ppm]
    width, height, pixels = ppm
    if width < 12 or height < 8 or (d2 and (width < 64 or height < 128)):
        return [f"invalid framebuffer geometry: {width}x{height}"]
    # ceil(w/3), ceil(2w/3) match the two x*3/w transitions, including 1280px.
    first, second = (width + 2) // 3, (width * 2 + 2) // 3
    top = BLACK * width
    overlay = GREEN * 64 + BLACK * (width - 64) if d2 else top
    bottom = RED * first + GREEN * (second - first) + BLUE * (width - second)

    def row(y: int) -> bytes:
        if y >= height // 2:
            return bottom
        return overlay if y < 64 else top

    return _check_rows(width, height, pixels, row)


def check_scanout(ppm: Ppm, *, updated: bool = True) -> list[str]:
    """G4 scanout 0. Only the 32x32 black marker changes on the second frame."""
    if isinstance(ppm, str):
        return [ppm]
    width, height, pixels = ppm
    if (width, height) != (1280, 800):
        return [f"expected 1280x800 GPU scanout, got {width}x{height}"]
    upper = RED * 640 + GREEN * 640
    lower = BLUE * 640 + WHITE * 640
    marked = upper[:23 * 3] + MAGENTA * 64 + upper[87 * 3:]
    dirty = lower[:1001 * 3] + BLACK * 32 + lower[1033 * 3:]

    def row(y: int) -> bytes:
        if 41 <= y < 57:
            return marked
        if updated and 701 <= y < 733:
            return dirty
        return upper if y < 400 else lower

    return _check_rows(width, height, pixels, row)


_PATTERNS = {
    "g0": check_pattern,
    "d2": lambda ppm: check_pattern(ppm, d2=True),
    "g4-initial": lambda ppm: check_scanout(ppm, updated=False),
    "g4": check_scanout,
}


def capture_frames(port: int, output_dir: Path, count: int, interval: float,
                   *, pattern: str | None = None, head: int = 0) -> dict[str, object]:
    """Time the QMP command only. These latencies do not measure guest rendering."""
    if type(head) is not int or head != 0:
        raise ValueError("the GPU matrix requires output head 0")
    if count < 1:
        raise ValueError("count must be positive")
    if pattern is not None and pattern not in _PATTERNS:
        raise ValueError(f"unknown pattern {pattern!r}")
    output_dir = output_dir.resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    durations: list[float] = []
    files: list[str] = []
    errors: list[str] = []
    for index in range(count):
        path = output_dir / f"gpu-frame-{index:03d}.ppm"
        # A previous run may already have left a valid PPM in this directory.
        previous = path.stat().st_mtime_ns if path.exists() else None
        start = time.perf_counter()
        error = qmp_screendump(port, path, device=GPU_QDEV_ID, head=head)
        elapsed = time.perf_counter() - start
        if error:
            errors.append(error)
        elif not path.is_file() or path.stat().st_mtime_ns == previous:
            errors.append(f"QMP did not write a fresh {path.name}")
        else:
            durations.append(elapsed)
            files.append(str(path))
            ppm = ppm_read(path, single_frame=True)
            if isinstance(ppm, str):
                errors.append(f"{path.name}: {ppm}")
            elif pattern:
                errors.extend(f"{path.name}: {e}" for e in _PATTERNS[pattern](ppm))
        if index + 1 < count and interval > 0:
            time.sleep(interval)
    result: dict[str, object] = {
        "device": GPU_QDEV_ID,
        "head": head,
        "frames": len(files),
        "requested": count,
        "metric": "qmp_screendump_latency",
        "durations_ms": [round(value * 1000, 3) for value in durations],
        "mean_ms": round(statistics.mean(durations) * 1000, 3) if durations else None,
        "p95_ms": round(sorted(durations)[math.ceil(len(durations) * 0.95) - 1] * 1000, 3) if durations else None,
        "files": files,
        "errors": errors,
    }
    return result


def _ppm(width: int, height: int, pixel: Callable[[int, int], RGB]) -> tuple[int, int, bytes]:
    return width, height, bytes(channel for y in range(height) for x in range(width) for channel in pixel(x, y))


def _self_test() -> None:
    def pattern(x: int, y: int) -> RGB:
        if y < 4:
            return (0, 0, 0)
        return ((255, 0, 0), (0, 255, 0), (0, 0, 255))[min(2, x * 3 // 12)]

    assert check_pattern(_ppm(12, 8, pattern)) == []
    def swapped(x: int, y: int) -> RGB:
        r, g, b = pattern(x, y)
        return b, g, r
    assert check_pattern(_ppm(12, 8, swapped))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qmp-port", type=int, help="QMP TCP port for capture")
    parser.add_argument("--input", type=Path, help="verify an existing P6 PPM")
    parser.add_argument("--pattern", choices=_PATTERNS,
                        help="check each frame (default g0 for --input, capture only for --qmp-port)")
    parser.add_argument("--head", type=int, choices=(0,), default=0, help="GPU matrix scanout")
    parser.add_argument("--output", type=Path, default=ROOT / "build" / "gpu-baseline")
    parser.add_argument("--count", type=int, default=5)
    parser.add_argument("--interval", type=float, default=0.1)
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(argv)
    if args.self_test:
        _self_test()
        print("gpu_screenshot self-test: ok")
        return 0
    if args.input:
        check = _PATTERNS[args.pattern or "g0"]
        result = {"errors": check(ppm_read(args.input, single_frame=True)), "input": str(args.input)}
        print(json.dumps(result, ensure_ascii=False, indent=None if args.json else 2))
        return 0 if not result["errors"] else 2
    if not args.qmp_port:
        parser.error("one of --qmp-port or --input is required")
    if args.count < 1:
        parser.error("--count must be positive")
    result = capture_frames(args.qmp_port, args.output, args.count, max(0.0, args.interval),
                            pattern=args.pattern, head=args.head)
    print(json.dumps(result, ensure_ascii=False, indent=None if args.json else 2))
    return 0 if not result["errors"] else 2


if __name__ == "__main__":
    raise SystemExit(main())
