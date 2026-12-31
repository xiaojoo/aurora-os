"""Capture or recheck the five interrupted-snapshot frames and the original eight."""

import argparse
from pathlib import Path
import re
import sys

import capture_p2_composite as pair
import check_p2_composite as pixels


# Focus, grab, then bottom-to-top layers. The surviving B changes twice.
_FRAMES = {
    "grabbed": ("Some(1)", "Some(1)", (pixels.RIGHT, pixels.LEFT)),
    "preserved": ("Some(2)", "None", (pixels.UPDATED, pixels.LEFT)),
    "survivor": ("Some(2)", "None", (pixels.RIGHT,)),
    "rejoined": ("Some(3)", "None", (pixels.RIGHT, pixels.HELD)),
    "cleared": ("None", "None", ()),
}
STAGES = tuple(_FRAMES)


def _check_serial(log: str) -> None:
    log = log.replace("\r\n", "\n")
    _, marker, tail = log.partition(" next t_surface_map\n")
    body, end, _ = tail.partition(" t_surface_map -> ok\n")
    before_pair, normal, _ = body.partition("aui-pair:")
    records = re.findall(r"^\[info\] 0x[0-9a-f]+ aui-abort: (.*)$", before_pair, re.M)
    if (not marker or not end or not normal or "[ktest]" in body
            or len(records) != log.count("aui-abort:") or len(records) != len(STAGES) + 4):
        raise ValueError("expected one abort replay before the normal frames in t_surface_map")

    opened, grabbed, copied, preserved, survivor, reconnected, rejoined, cleared, done = records
    start = re.fullmatch(r"A=(0x[0-9a-f]{1,16}) B=(0x[0-9a-f]{1,16}) Job=306 service=300", opened)
    if not start or (int(start[1], 16) & 0xffffffff) == (int(start[2], 16) & 0xffffffff):
        raise ValueError("expected distinct A and B clients with two sets of mappings")
    if copied != "copied=64/75 slot=1 seq=2 exit=137 Job=153 service=150":
        raise ValueError("abort boundary, pending slot, exit or remaining pages mismatch")
    reconnect = re.fullmatch(
        r"reconnect=(0x[0-9a-f]{1,16}) slot=1 seq=2 confirm=rejected release=rejected "
        r"Job=306 service=300", reconnected)
    if not reconnect:
        raise ValueError("expected both stale receipts rejected after reconnect")
    old, new = int(start[1], 16), int(reconnect[1], 16)
    if old == new or (old & 0xffffffff) != (new & 0xffffffff):
        raise ValueError("expected the same PID with a new connection generation")
    if done != "done Job=0 service=0":
        raise ValueError("abort cleanup mismatch")

    frames = (grabbed, preserved, survivor, rejoined, cleared)
    for stage, record in zip(STAGES, frames, strict=True):
        focus, grab, _ = _FRAMES[stage]
        route = re.escape(f"focus={focus} grab={grab} pixels={pixels.WIDTH * pixels.HEIGHT}")
        if not re.fullmatch(rf"frame={stage} rects=[1-9][0-9]* {route}", record):
            raise ValueError(f"expected {stage} with focus={focus} grab={grab}, got {record}")


def verify(directory: Path, log: str) -> str:
    """Check the five abort frames independently of the original eight-frame replay."""
    _check_serial(log)
    size = None
    lines = []
    for stage, (_, _, layers) in _FRAMES.items():
        path = directory / f"{stage}.ppm"
        size = pixels.check_layers(path, layers, size)
        lines.append(f"{stage}  {size[0]}x{size[1]}  {pixels.WIDTH * pixels.HEIGHT} pixels OK")
    return "\n".join(lines)


REPLAY = pair.Prelude("aui-abort", STAGES, verify)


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

            pair.verify_run(args.directory, aurora, prelude=REPLAY)
        else:
            pair.run(args.directory.resolve(), prelude=REPLAY)
    except (ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")
