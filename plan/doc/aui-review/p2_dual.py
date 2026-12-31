"""Capture or verify the two-client Ring 3 service together with earlier P2 trials."""

import argparse
from pathlib import Path
import re
import sys

import capture_p2_composite as pair
import p2_copy
import p2_retry
import p2_service


# Scanout, independent of serial RGB values. The second batch is never presented.
_FRAMES = {
    "dual-first": ("ce343a", "113fd7", 1),
    "dual-pending": ("ce343a", "113fd7", 1),
    "dual-rejoined": ("11954a", "eebe42", 2),
    "dual-updated": ("113fd7", "ce343a", 3),
    "dual-reused": ("eebe42", "113fd7", 4),
}
STAGES = tuple(_FRAMES)


def _identity(action: str, record: str):
    match = re.fullmatch(
        rf"{action} pid=([0-9]+) slot=([0-9]+) id=([0-9]+) Job=684 A=([0-9]+) B=([0-9]+)",
        record)
    if not match:
        raise ValueError(f"unexpected dual service {action} record: {record!r}")
    pid, slot, task, a, b = map(int, match.groups())
    # A connection packs proc.generation and PID into the high and low u32.
    # MAX_PROCESSES = 32768, MAX_TASKS_TOTAL = 256 tasks per CPU × 8 CPUs.
    pids = (pid, a & 0xffffffff, b & 0xffffffff)
    ids = (task, a >> 32, b >> 32)
    if (len(set(pids)) != 3 or max(pids) >= 32768 or slot >= 2048
            or not all(0 < part < 2**32 for part in ids)):
        raise ValueError(f"invalid service or client identity: {record!r}")
    return (pids, slot), ids


def _check_serial(log: str) -> None:
    log = log.replace("\r\n", "\n")
    _, start, tail = log.partition(" next t_surface_map\n")
    body, end, _ = tail.partition(" t_surface_map -> ok\n")
    before, copied, after = body.partition("aui-copy: done exit=0 owner=none Job=0 procs=0\n")
    dual, abort, _ = after.partition("aui-abort:")
    records = re.findall(r"^\[info\] 0x[0-9a-f]+ aui-dual: (.*)$", dual, re.M)
    if (not start or not end or not copied or not abort or "[ktest]" in body
            or "aui-abort:" in before or "aui-copy:" in after
            or len(records) != log.count("aui-dual:") or len(records) != 9):
        raise ValueError("expected one dual service trial between copy and abort in t_surface_map")
    opened, first, pending, killed, reopened, rejoined, updated, reused, done = records
    old_slots, old_ids = _identity("start", opened)
    new_slots, new_ids = _identity("restart", reopened)
    if old_slots != new_slots or any(x == y for x, y in zip(old_ids, new_ids, strict=True)):
        raise ValueError("expected reused PIDs and service slot with new task and client generations")
    if killed != "killed exit=137 owner=none Job=306 procs=2 pending=2":
        raise ValueError(f"unexpected in-flight batch or interruption: {killed!r}")
    if done != "done exit=0 owner=none Job=0 procs=0 stale=4":
        raise ValueError(f"unexpected stale receipt count or cleanup: {done!r}")
    for stage, line in zip(STAGES, (first, pending, rejoined, updated, reused), strict=True):
        a, b, count = _FRAMES[stage]
        expected = f"frame={stage} a={a} b={b} presents={count} bytes={count * 240 * 320 * 4}"
        if line != expected:
            raise ValueError(f"aui-dual expected {expected!r}, got {line!r}")


def _rows(a: str, b: str):
    # B starts at x=120 and clips A. Both source markers cover x=101..132,
    # of which only the first 19 pixels are visible in each half.
    left, right = bytes.fromhex(a), bytes.fromhex(b)
    normal = left * 120 + right * 120
    white = b"\xff" * (19 * 3)
    marked = left * 101 + white + right * 101 + white
    for y in range(320):
        yield marked if y == 127 else normal


def verify(directory: Path, log: str) -> str:
    _check_serial(log)
    size = None
    lines = []
    for stage, (a, b, _) in _FRAMES.items():
        size = p2_copy.check_frame(directory / f"{stage}.ppm", _rows(a, b), size)
        lines.append(f"{stage}  {size[0]}x{size[1]}  76800 pixels OK")
    return "\n".join(lines)


REPLAY = pair.Prelude("aui-dual", STAGES, verify)
PRELUDES = (p2_service.REPLAY, p2_copy.REPLAY, REPLAY, *p2_retry.PRELUDES)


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
