"""Capture or recheck six P2 write/recovery frames and the preceding 43-frame suite."""

import argparse
from pathlib import Path
import re
import sys

import capture_p2_composite as pair
import p2_live
import p2_stay


# These clients fill the whole surface without the marker used in the ticket trials.
_RED, _GOLD, _BLUE, _GREEN = "ce343a", "eebe42", "113fd7", "11954a"
_FRAMES = {
    "hold-compare": (_RED, None),
    "recover-compare": (_GOLD, None),
    "hold-a": (_RED, _BLUE),
    "recover-a": (_GOLD, _BLUE),
    "hold-b": (_GOLD, _BLUE),
    "recover-b": (_GOLD, _GREEN),
}
STAGES = tuple(_FRAMES)
_START = "aui-stay: done exit=0 owner=none Job=0 procs=0\n"
_BYTES = p2_live.WIDTH * p2_live.HEIGHT * 4


def _check_write(log: str) -> None:
    log = log.replace("\r\n", "\n")
    records = p2_live._records(log, "aui-write", _START, "aui-abort:", 13)
    start = re.fullmatch(r"start a=([0-9]+) b=([0-9]+) service=([0-9]+) Job=388 procs=3", records[0])
    if not start:
        raise ValueError(f"aui-write: unexpected identities or initial page counts: {records[0]!r}")
    ids = tuple(map(int, start.groups()))
    pids = {identity & 0xffffffff for identity in ids}
    if (len(pids) != 3 or max(pids) >= 32768
            or any(not 0 < identity >> 32 < 2**32 for identity in ids)):
        raise ValueError(f"aui-write: expected three distinct PIDs with valid generations: {records[0]!r}")

    # Both comparisons can match a mixed target. The sequence check must
    # reject it, and reject equal but odd samples while a writer is active.
    expected = {
        1: f"busy a=3,3 rejected=1 presents=1 bytes={_BYTES}",
        2: "compare cut=38400 a=4,6,8,10 matched=1 rejected=1",
        5: "split-a cut=38400 a=12,14 b=2,2 rejected=1",
        8: "split-b cut=19200 a=14,14 b=2,4 rejected=1",
        11: "released exit=0 owner=none Job=158 procs=2",
        12: "done exit=0 owner=none Job=0 procs=0",
    }
    # The first dual frame restores red/blue before splitting A. Splitting B
    # then holds the prior A recovery without a further presentation.
    for (i, n), (stage, (a, b)) in zip(
            ((3, 1), (4, 2), (6, 3), (7, 4), (9, 4), (10, 5)), _FRAMES.items(), strict=True):
        expected[i] = f"frame={stage} a={a} b={b or '000000'} presents={n} bytes={n * _BYTES}"
    for i, line in expected.items():
        if records[i] != line:
            raise ValueError(f"aui-write expected {line!r}, got {records[i]!r}")

    # Two writable sources, their two read-only views and one private target.
    body = log.partition(" next t_surface_map\n")[2].partition(_START)[2]
    section, end, _ = body.partition(f"aui-write: {records[-1]}\n")
    layout = [p2_stay._MAPPING] * 5 + [f"aui-write: {record}" for record in records]
    actual = (section + end).splitlines()
    if len(actual) != len(layout) or any(
            not re.fullmatch(r"\[info\] 0x[0-9a-f]+ " + re.escape(want), got)
            for want, got in zip(layout, actual, strict=True)):
        raise ValueError("aui-write: expected 5 surface mappings before the write trial")


def _rows(a: str, b: str | None):
    top = bytes.fromhex(a) * p2_live.WIDTH
    bottom = top if b is None else top[:80 * 3] + bytes.fromhex(b) * (p2_live.WIDTH - 80)
    for y in range(p2_live.HEIGHT):
        yield top if y < 80 else bottom


def verify_write_pixels(directory: Path) -> str:
    size = None
    lines = []
    for stage, colors in _FRAMES.items():
        size = p2_live._check_frame(directory / f"{stage}.ppm", _rows(*colors), size)
        lines.append(f"{stage}  {size[0]}x{size[1]}  {p2_live.WIDTH * p2_live.HEIGHT} pixels OK")
    # No presentation separates these two captures. Compare all screen pixels,
    # including those outside the composed area, independently of PPM comments.
    length = size[0] * size[1] * 3
    previous = (directory / "recover-a.ppm").read_bytes()[-length:]
    if (directory / "hold-b.ppm").read_bytes()[-length:] != previous:
        raise ValueError("hold-b.ppm: screen changed since recover-a.ppm")
    return "\n".join(lines)


def verify(directory: Path, log: str) -> str:
    _check_write(log)
    return verify_write_pixels(directory)


REPLAY = pair.Prelude("aui-write", STAGES, verify)
PRELUDES = (*p2_stay.PRELUDES[:3], REPLAY, *p2_stay.PRELUDES[3:])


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
