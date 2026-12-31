"""Capture or verify a Ring 3 service restart and all 25 earlier P2 frames."""

import argparse
from pathlib import Path
import re
import sys

import capture_p2_composite as pair
import check_p2_composite as pixels
import p2_retry


WIDTH, HEIGHT = 240, 320
# The client rewrites the source before presentation. The pending copy must
# never reach scanout. Build the reference independently of the serial log.
_FRAMES = {
    "sealed": ("ce343a", "113fd7", 1),
    "pending": ("ce343a", "113fd7", 1),
    "restarted": ("eebe42", "11954a", 2),
}
STAGES = tuple(_FRAMES)


def _identity(action: str, line: str) -> tuple[int, int, int]:
    match = re.fullmatch(
        rf"{action} pid=([0-9]+) slot=([0-9]+) id=([0-9]+) Job=231 source=75 target=75", line)
    if not match:
        raise ValueError(f"unexpected service {action} identity or page counts: {line!r}")
    pid, slot, task_id = map(int, match.groups())
    if pid >= 2**16 or slot >= 2**32 - 1 or not 0 < task_id < 2**32:
        raise ValueError(f"invalid service identity: {line!r}")
    return pid, slot, task_id


def _check_serial(log: str) -> None:
    log = log.replace("\r\n", "\n")
    _, start, tail = log.partition(" next t_surface_map\n")
    body, end, _ = tail.partition(" t_surface_map -> ok\n")
    before, abort, _ = body.partition("aui-abort:")
    records = re.findall(r"^\[info\] 0x[0-9a-f]+ aui-service: (.*)$", before, re.M)
    if (not start or not end or not abort or "[ktest]" in body
            or len(records) != log.count("aui-service:") or len(records) != 7):
        raise ValueError("expected one service replay before aui-abort in t_surface_map")
    opened, sealed, pending, killed, reopened, restarted, done = records
    old = _identity("start", opened)
    new = _identity("restart", reopened)
    if old[:2] != new[:2] or old[2] == new[2]:
        raise ValueError("expected the same PID and task slot with a new task ID")
    if killed != "killed exit=137 owner=none Job=78 procs=1":
        raise ValueError(f"service interruption did not leave only the client: {killed!r}")
    if done != "done exit=0 owner=none Job=0 procs=0":
        raise ValueError(f"service cleanup mismatch: {done!r}")
    for stage, line in zip(STAGES, (sealed, pending, restarted), strict=True):
        rgb, source, count = _FRAMES[stage]
        expected = (f"frame={stage} rgb={rgb} source={source} presents={count} "
                    f"bytes={count * WIDTH * HEIGHT * 4}")
        if line != expected:
            raise ValueError(f"aui-service expected {expected!r}, got {line!r}")


def verify(directory: Path, log: str) -> str:
    """Compare every pixel of the service output, leaving its surroundings unconstrained."""
    _check_serial(log)
    size = None
    lines = []
    for stage, (rgb, _, _) in _FRAMES.items():
        path = directory / f"{stage}.ppm"
        raw = path.read_bytes()
        header = pixels._HEADER.match(raw)
        if not header:
            raise ValueError(f"{path.name}: expected P6 with maxval 255")
        w, h = map(int, header.groups())
        if w < WIDTH or h < HEIGHT or len(raw) - header.end() != w * h * 3:
            raise ValueError(f"{path.name}: invalid image size or RGB length for {w}x{h}")
        if size is not None and size != (w, h):
            raise ValueError(f"{path.name}: got {w}x{h}, expected {size[0]}x{size[1]}")
        size = w, h
        row = bytes.fromhex(rgb) * WIDTH
        for y in range(HEIGHT):
            offset = header.end() + y * w * 3
            actual = raw[offset:offset + len(row)]
            if row != actual:
                i = next(i for i in range(0, len(row), 3) if actual[i:i+3] != row[i:i+3])
                raise ValueError(f"{path.name}: ({i // 3},{y}) got #{actual[i:i+3].hex()} "
                                 f"expected #{rgb}")
        lines.append(f"{stage}  {w}x{h}  {WIDTH * HEIGHT} pixels OK")
    return "\n".join(lines)


REPLAY = pair.Prelude("aui-service", STAGES, verify)
PRELUDES = (REPLAY, *p2_retry.PRELUDES)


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
