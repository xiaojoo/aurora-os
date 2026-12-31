"""Capture or recheck one KVM run with abort, lost release and normal replay."""

import argparse
from pathlib import Path
import re
import sys

import capture_p2_composite as pair
import check_p2_composite as pixels
import p2_abort


# Bottom-to-top layers. B must keep changing behind A's last complete frame.
_FRAMES = {
    "lost": ("Some(2)", "Some(2)", (pixels.RIGHT, pixels.HELD)),
    "progress": ("Some(2)", "Some(2)", (pixels.UPDATED, pixels.HELD)),
    "again": ("Some(2)", "Some(2)", (pixels.RIGHT, pixels.HELD)),
    "alone": ("Some(1)", "None", (pixels.UPDATED,)),
    "fresh": ("Some(3)", "None", (pixels.UPDATED, pixels.LEFT)),
    "empty": ("None", "None", ()),
}
STAGES = tuple(_FRAMES)


def _check_serial(log: str) -> None:
    log = log.replace("\r\n", "\n")
    _, start, tail = log.partition(" next t_surface_map\n")
    body, end, _ = tail.partition(" t_surface_map -> ok\n")
    before, aborted, after = body.partition("aui-abort: done Job=0 service=0\n")
    loss, normal, _ = after.partition("aui-pair:")
    records = re.findall(r"^\[info\] 0x[0-9a-f]+ aui-loss: (.*)$", loss, re.M)
    if (not start or not end or not aborted or not normal or "[ktest]" in body
            or "aui-abort:" in after or "aui-pair:" in before
            or len(records) != log.count("aui-loss:") or len(records) != len(STAGES) + 5):
        raise ValueError("expected one lost release replay between abort and pair in t_surface_map")

    opened, pending, lost, progress, again, closed, alone, reconnected, fresh, empty, done = records
    clients = re.fullmatch(
        r"A=(0x[0-9a-f]{1,16}) B=(0x[0-9a-f]{1,16}) Job=306 service=300 snapshots=512", opened)
    if not clients or (int(clients[1], 16) & 0xffffffff) == (int(clients[2], 16) & 0xffffffff):
        raise ValueError("expected distinct clients with two sets of mappings and snapshots")
    if pending != "pending=1 limit=1 slot=0 seq=1":
        raise ValueError("expected exactly one pending release for A's first slot")
    if closed != "closed pending=0 Job=153 service=150 snapshots=256":
        raise ValueError("closing A must leave B alone with no pending release")
    new = re.fullmatch(
        r"reconnect=(0x[0-9a-f]{1,16}) slot=0 seq=1 confirm=rejected release=rejected "
        r"Job=306 service=300 snapshots=512", reconnected)
    if not new:
        raise ValueError("expected both stale receipts rejected on the reconnected first slot")
    old_id, new_id = int(clients[1], 16), int(new[1], 16)
    if old_id == new_id or (old_id & 0xffffffff) != (new_id & 0xffffffff):
        raise ValueError("expected the same PID with a new connection generation")
    if done != "done pending=0 Job=0 service=0 snapshots=0":
        raise ValueError("lost release cleanup mismatch")

    for stage, record in zip(STAGES, (lost, progress, again, alone, fresh, empty), strict=True):
        focus, grab, _ = _FRAMES[stage]
        route = re.escape(f"focus={focus} grab={grab} pixels={pixels.WIDTH * pixels.HEIGHT}")
        if not re.fullmatch(rf"frame={stage} rects=[1-9][0-9]* {route}", record):
            raise ValueError(f"expected {stage} with focus={focus} grab={grab}, got {record}")


def verify(directory: Path, log: str) -> str:
    """Check the six loss frames against a reference independent of the kernel."""
    _check_serial(log)
    size = None
    lines = []
    for stage, (_, _, layers) in _FRAMES.items():
        size = pixels.check_layers(directory / f"{stage}.ppm", layers, size)
        lines.append(f"{stage}  {size[0]}x{size[1]}  {pixels.WIDTH * pixels.HEIGHT} pixels OK")
    return "\n".join(lines)


REPLAY = pair.Prelude("aui-loss", STAGES, verify)
PRELUDES = (p2_abort.REPLAY, REPLAY)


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
