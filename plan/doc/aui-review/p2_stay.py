"""Capture a service-only restart with both P2 clients alive, plus the prior 36 frames."""

import argparse
from pathlib import Path
import re
import sys

import capture_p2_composite as pair
import p2_live
import p2_retry


# Retain the same overlap, clipping and marker as the explicit reconnect.
# A fourth new frame proves the second released slot can also be painted.
_FRAMES = {name.replace("duo-", "stay-"): values for name, values in p2_live._DUO.items()}
_FRAMES["stay-fourth"] = ("405060", "7090ab", 5)
STAGES = tuple(_FRAMES)
_BYTES = p2_live.WIDTH * p2_live.HEIGHT * 4
_START = "aui-duo: done exit=0 owner=none Job=0 procs=0\n"
_MAPPING = "surface_map: 段数=2 块数=5"


def _check_stay(log: str) -> None:
    log = log.replace("\r\n", "\n")
    records = p2_live._records(log, "aui-stay", _START, "aui-abort:", 14)
    old = p2_live._identities("start", records[0])
    new = p2_live._identities("restart", records[4])
    if old[:2] != new[:2]:
        raise ValueError("aui-stay: both client PIDs and generations must survive")
    if old[2] & 0xffffffff != new[2] & 0xffffffff or old[2] >> 32 >= new[2] >> 32:
        raise ValueError("aui-stay: expected the same service PID with a newer generation")
    expected = {
        3: "killed exit=137 owner=none Job=306 procs=2 pending=2",
        6: f"rebound old={old[2] >> 32} new={new[2] >> 32} slots=0,0,0,0 stale=2",
        11: "rejected a=confirm1,confirm2,release1,release2 b=confirm1,confirm2,release1,release2",
        12: "released exit=0 owner=none Job=306 procs=2",
        13: "done exit=0 owner=none Job=0 procs=0",
    }
    for i, (stage, (a, b, n)) in zip((1, 2, 5, 7, 8, 9, 10), _FRAMES.items(), strict=True):
        expected[i] = f"frame={stage} a={a} b={b} presents={n} bytes={n * _BYTES}"
    for i, line in expected.items():
        if records[i] != line:
            raise ValueError(f"aui-stay expected {line!r}, got {records[i]!r}")

    # Count only this trial. The next replay maps its own buffers before aui-abort.
    body = log.partition(" next t_surface_map\n")[2].partition(_START)[2]
    section, end, _ = body.partition(f"aui-stay: {records[-1]}\n")
    lines = [f"aui-stay: {r}" for r in records]
    layout = [_MAPPING] * 9 + lines[:4] + [_MAPPING] * 5 + lines[4:]
    actual = (section + end).splitlines()
    if len(actual) != len(layout) or any(
            not re.fullmatch(r"\[info\] 0x[0-9a-f]+ " + re.escape(want), got)
            for want, got in zip(layout, actual, strict=True)):
        raise ValueError("aui-stay: expected 9 initial mappings and 5 service-only remappings")


def verify_stay_pixels(directory: Path) -> str:
    size = None
    lines = []
    for stage, (a, b, _) in _FRAMES.items():
        size = p2_live._check_frame(directory / f"{stage}.ppm", p2_live._duo_rows(a, b), size)
        lines.append(f"{stage}  {size[0]}x{size[1]}  {p2_live.WIDTH * p2_live.HEIGHT} pixels OK")
    return "\n".join(lines)


def verify(directory: Path, log: str) -> str:
    _check_stay(log)
    return verify_stay_pixels(directory)


REPLAY = pair.Prelude("aui-stay", STAGES, verify)
PRELUDES = (p2_live.SERVICE, p2_live.DUO, REPLAY, *p2_retry.PRELUDES)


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
