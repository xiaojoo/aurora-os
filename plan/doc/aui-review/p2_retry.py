"""Capture or recheck 25 P2 frames, including recovery and shutdown after rejection."""

import argparse
from pathlib import Path
import re
import sys

import capture_p2_composite as pair
import check_p2_composite as pixels
import p2_loss


# Layers describe scanout, not the pending target. The move becomes visible
# only after the original batch succeeds. Shutdown never submits a clear.
_MOVED_GOLD = (*pixels.MOVED[:2], pixels.HELD[2])
_FRAMES = {
    "baseline": (pixels.RIGHT, pixels.LEFT),
    "denied": (pixels.RIGHT, pixels.LEFT),
    "recovered": (pixels.UPDATED, pixels.HELD),
    "deferred": (pixels.UPDATED, _MOVED_GOLD),
    "abandoned": (pixels.UPDATED, _MOVED_GOLD),
    "detached": (pixels.UPDATED, _MOVED_GOLD),
}
STAGES = tuple(_FRAMES)


def _frame(stage: str, rects: int) -> str:
    focus = "None" if stage == "detached" else "Some(2)"
    return (f"frame={stage} rects={rects} focus={focus} grab=None "
            f"pixels={pixels.WIDTH * pixels.HEIGHT}")


def _attempts(phase: str, deferred: int):
    for i in range(1, 5):
        yield (f"phase={phase} attempt={i} pending=2 deferred={deferred} "
               "presents=0 bytes=0")


_EXPECTED = (
    _frame("baseline", 5),
    *_attempts("recover", 2),
    _frame("denied", 0),
    _frame("recovered", 2),
    _frame("deferred", 2),
    *_attempts("abandon", 0),
    _frame("abandoned", 0),
    "closed Job=153 service=150 snapshots=256",
    _frame("detached", 0),
    "done Job=0 service=0 snapshots=0 owner=none",
)


def _check_serial(log: str) -> None:
    log = log.replace("\r\n", "\n")
    _, start, tail = log.partition(" next t_surface_map\n")
    body, end, _ = tail.partition(" t_surface_map -> ok\n")
    before, loss, after = body.partition("aui-loss: done pending=0 Job=0 service=0 snapshots=0\n")
    retry, normal, _ = after.partition("aui-pair:")
    records = re.findall(r"^\[info\] 0x[0-9a-f]+ aui-retry: (.*)$", retry, re.M)
    if (not start or not end or not loss or not normal or "[ktest]" in body
            or "aui-pair:" in before or "aui-loss:" in after
            or len(records) != log.count("aui-retry:") or len(records) != 1 + len(_EXPECTED)):
        raise ValueError("expected one retry replay between loss and pair in t_surface_map")
    clients = re.fullmatch(
        r"A=(0x[0-9a-f]{1,16}) B=(0x[0-9a-f]{1,16}) Job=306 service=300 snapshots=512", records[0])
    if not clients or (int(clients[1], 16) & 0xffffffff) == (int(clients[2], 16) & 0xffffffff):
        raise ValueError("expected distinct clients with two sets of mappings and snapshots")
    for expected, actual in zip(_EXPECTED, records[1:], strict=True):
        if actual != expected:
            raise ValueError(f"aui-retry expected {expected!r}, got {actual!r}")


def verify(directory: Path, log: str) -> str:
    """Check the serial sequence and all six full scanouts independently."""
    _check_serial(log)
    size = None
    lines = []
    for stage, layers in _FRAMES.items():
        size = pixels.check_layers(directory / f"{stage}.ppm", layers, size)
        lines.append(f"{stage}  {size[0]}x{size[1]}  {pixels.WIDTH * pixels.HEIGHT} pixels OK")
    return "\n".join(lines)


REPLAY = pair.Prelude("aui-retry", STAGES, verify)
PRELUDES = (*p2_loss.PRELUDES, REPLAY)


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
