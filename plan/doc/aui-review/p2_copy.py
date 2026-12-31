"""Capture or verify interleaved source rewrites and the previous 28 P2 frames."""

import argparse
from pathlib import Path
import re
import sys
from typing import Iterable

import capture_p2_composite as pair
import check_p2_composite as pixels
import p2_retry
import p2_service
from p2_service import WIDTH, HEIGHT


# Independent of the serial log. Both discarded targets leave the original
# red scanout intact. Only a complete retry may replace it with green.
_FRAMES = {
    "copy-base": ("ce343a", "ce343a", 1),
    "copy-hold": ("ce343a", "eebe42", 1),
    "copy-edge": ("ce343a", "11954a", 1),
    "copy-retry": ("11954a", "11954a", 2),
}
STAGES = tuple(_FRAMES)


def _frame(stage: str) -> str:
    rgb, source, count = _FRAMES[stage]
    return (f"frame={stage} rgb={rgb} source={source} presents={count} "
            f"bytes={count * WIDTH * HEIGHT * 4}")


_EXPECTED = (
    "start Job=231 source=75 target=75",
    _frame("copy-base"),
    "reject split=65536 first=113fd7 last=eebe42",
    _frame("copy-hold"),
    "reject split=1 first=eebe42 last=11954a",
    _frame("copy-edge"),
    _frame("copy-retry"),
    "done exit=0 owner=none Job=0 procs=0",
)


def _check_serial(log: str) -> None:
    log = log.replace("\r\n", "\n")
    _, start, tail = log.partition(" next t_surface_map\n")
    body, end, _ = tail.partition(" t_surface_map -> ok\n")
    before, service, after = body.partition("aui-service: done exit=0 owner=none Job=0 procs=0\n")
    trial, abort, _ = after.partition("aui-abort:")
    records = re.findall(r"^\[info\] 0x[0-9a-f]+ aui-copy: (.*)$", trial, re.M)
    if (not start or not end or not service or not abort or "[ktest]" in body
            or "aui-abort:" in before or "aui-service:" in after
            or len(records) != log.count("aui-copy:") or len(records) != len(_EXPECTED)):
        raise ValueError("expected one copy trial between service and abort in t_surface_map")
    for expected, actual in zip(_EXPECTED, records, strict=True):
        if actual != expected:
            raise ValueError(f"aui-copy expected {expected!r}, got {actual!r}")


def check_frame(path: Path, rows: Iterable[bytes],
                size: tuple[int, int] | None = None) -> tuple[int, int]:
    """Check a 240x320 service target at the origin of a full QMP screen."""
    raw = path.read_bytes()
    header = pixels._HEADER.match(raw)
    if not header:
        raise ValueError(f"{path.name}: expected P6 with maxval 255")
    w, h = map(int, header.groups())
    if w < WIDTH or h < HEIGHT or len(raw) - header.end() != w * h * 3:
        raise ValueError(f"{path.name}: invalid image size or RGB length for {w}x{h}")
    if size is not None and size != (w, h):
        raise ValueError(f"{path.name}: got {w}x{h}, expected {size[0]}x{size[1]}")
    for y, row in zip(range(HEIGHT), rows, strict=True):
        if len(row) != WIDTH * 3:
            raise ValueError(f"{path.name}: wrong reference width at row {y}")
        offset = header.end() + y * w * 3
        actual = raw[offset:offset + len(row)]
        if row != actual:
            i = next(i for i in range(0, len(row), 3) if actual[i:i+3] != row[i:i+3])
            raise ValueError(f"{path.name}: ({i // 3},{y}) got #{actual[i:i+3].hex()} "
                             f"expected #{row[i:i+3].hex()}")
    return w, h


def verify(directory: Path, log: str) -> str:
    """Check every pixel, including both sides of each forced split."""
    _check_serial(log)
    size = None
    lines = []
    for stage, (rgb, _, _) in _FRAMES.items():
        rows = (bytes.fromhex(rgb) * WIDTH,) * HEIGHT
        size = w, h = check_frame(directory / f"{stage}.ppm", rows, size)
        lines.append(f"{stage}  {w}x{h}  {WIDTH * HEIGHT} pixels OK")
    return "\n".join(lines)


REPLAY = pair.Prelude("aui-copy", STAGES, verify)
PRELUDES = (p2_service.REPLAY, REPLAY, *p2_retry.PRELUDES)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--verify", action="store_true", help="read existing evidence without QEMU")
    args = parser.parse_args()
    if not Path("tools/aurora.py").is_file():
        parser.error("run from the Aurora OS repository root")
    try:
        if args.verify:
            sys.path.insert(0, str(Path("tools").resolve()))
            import aurora

            pair.verify_run(args.directory, aurora, prelude=PRELUDES)
        else:
            pair.run(args.directory.resolve(), prelude=PRELUDES)
    except (ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")
