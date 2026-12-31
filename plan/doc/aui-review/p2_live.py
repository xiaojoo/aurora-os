"""Capture or audit the two split copies, Ring 3 dual-window service and prior P2 replays."""

import argparse
from pathlib import Path
import re
import sys

import capture_p2_composite as pair
import check_p2_composite as pixels
import p2_retry
import p2_service


WIDTH, HEIGHT = p2_service.WIDTH, p2_service.HEIGHT
_SPLITS = (
    "frame=split64 prefix=65536 old=113fd7 new=eebe42 rejected=1 rgb=ce343a presents=1 bytes=307200",
    "frame=split1 prefix=1 old=11954a new=113fd7 rejected=1 rgb=ce343a presents=1 bytes=307200",
)
# Expected scanout is independent of the serial report. The interrupted batch
# must never replace the old foreground, including during service restart.
_SINGLE = {
    "sealed": "ce343a",
    "split64": "ce343a",
    "split1": "ce343a",
    "pending": "ce343a",
    "restarted": "eebe42",
}
_DUO = {
    "duo-live": ("ce343a", "113fd7", 1),
    "duo-pending": ("ce343a", "113fd7", 1),
    "duo-resume": ("ce343a", "113fd7", 1),
    "duo-first": ("11954a", "eebe42", 2),
    "duo-second": ("113fd7", "ce343a", 3),
    "duo-reuse": ("eebe42", "11954a", 4),
}


def _records(log: str, tag: str, first: str, last: str, count: int) -> list[str]:
    _, case, tail = log.partition(" next t_surface_map\n")
    section, passed, _ = tail.partition(" t_surface_map -> ok\n")
    _, start, tail = section.partition(first)
    body, end, _ = tail.partition(last)
    records = re.findall(rf"^\[info\] 0x[0-9a-f]+ {tag}: (.*)$", body, re.M)
    if (not case or not passed or "[ktest]" in section or not start or not end
            or len(records) != count or log.count(f"{tag}:") != count):
        raise ValueError(f"expected {count} {tag} records between {first!r} and {last!r}")
    return records


def _identities(action: str, record: str) -> tuple[int, ...]:
    match = re.fullmatch(
        rf"{action} a=([0-9]+) b=([0-9]+) service=([0-9]+) Job=684 procs=3", record)
    if not match:
        raise ValueError(f"unexpected aui-duo {action} identities or resources: {record!r}")
    ids = tuple(map(int, match.groups()))
    pids = {identity & 0xffffffff for identity in ids}
    if (len(pids) != 3 or max(pids) >= 32768
            or any(not 0 < identity >> 32 < 2**32 for identity in ids)):
        raise ValueError(f"expected distinct valid PIDs and generations: {record!r}")
    return ids


def _check_duo(log: str) -> None:
    records = _records(log, "aui-duo", "aui-service: done exit=0 owner=none Job=0 procs=0\n",
                       "aui-abort:", 11)
    old = _identities("start", records[0])
    new = _identities("restart", records[4])
    for role, before, after in zip(("A", "B", "service"), old, new, strict=True):
        if before == after or before & 0xffffffff != after & 0xffffffff:
            raise ValueError(f"{role} must reuse its PID with a new generation")
    if records[3] != "killed exit=137 owner=none Job=306 procs=2 pending=2":
        raise ValueError(f"expected only two clients and two pending frames: {records[3]!r}")
    if records[9] != "rejected a=confirm1,confirm2,release1,release2 b=confirm1,confirm2,release1,release2":
        raise ValueError(f"missing stale ticket rejection: {records[9]!r}")
    if records[10] != "done exit=0 owner=none Job=0 procs=0":
        raise ValueError(f"unexpected service cleanup: {records[10]!r}")
    for (stage, (a, b, n)), i in zip(_DUO.items(), (1, 2, 5, 6, 7, 8), strict=True):
        expected = f"frame={stage} a={a} b={b} presents={n} bytes={n * WIDTH * HEIGHT * 4}"
        if records[i] != expected:
            raise ValueError(f"aui-duo expected {expected!r}, got {records[i]!r}")


def _duo_rows(a: str, b: str):
    # B covers all of A's white marker. B's local x=101..132 appears
    # at x=181..212 in the clipped foreground.
    left, right = bytes.fromhex(a), bytes.fromhex(b)
    top = left * WIDTH
    overlap = left * 80 + right * (WIDTH - 80)
    marked = overlap[:181 * 3] + b"\xff" * (32 * 3) + overlap[213 * 3:]
    for y in range(HEIGHT):
        yield top if y < 80 else marked if y == 80 + 127 else overlap


def _check_frame(path: Path, rows, size: tuple[int, int] | None) -> tuple[int, int]:
    raw = path.read_bytes()
    header = pixels._HEADER.match(raw)
    if not header:
        raise ValueError(f"{path.name}: expected P6 with maxval 255")
    w, h = map(int, header.groups())
    if w < WIDTH or h < HEIGHT or len(raw) - header.end() != w * h * 3:
        raise ValueError(f"{path.name}: invalid size or RGB length for {w}x{h}")
    if size is not None and size != (w, h):
        raise ValueError(f"{path.name}: got {w}x{h}, expected {size[0]}x{size[1]}")
    for y, row in zip(range(HEIGHT), rows, strict=True):
        offset = header.end() + y * w * 3
        actual = raw[offset:offset + WIDTH * 3]
        if actual != row:
            i = next(i for i in range(0, WIDTH * 3, 3) if actual[i:i+3] != row[i:i+3])
            raise ValueError(f"{path.name}: ({i // 3},{y}) got #{actual[i:i+3].hex()} "
                             f"expected #{row[i:i+3].hex()}")
    return w, h


def verify_service(directory: Path, log: str) -> str:
    p2_service._check_serial(log)
    splits = _records(log.replace("\r\n", "\n"), "aui-split", "aui-service: frame=sealed ",
                      "aui-service: frame=pending ", 2)
    if tuple(splits) != _SPLITS:
        raise ValueError(f"split boundary, source, rejection or submission mismatch: {splits!r}")
    size = None
    lines = []
    for stage, a in _SINGLE.items():
        rows = (bytes.fromhex(a) * WIDTH,) * HEIGHT
        size = _check_frame(directory / f"{stage}.ppm", rows, size)
        lines.append(f"{stage}  {size[0]}x{size[1]}  {WIDTH * HEIGHT} pixels OK")
    return "\n".join(lines)


def verify_duo_pixels(directory: Path) -> str:
    size = None
    lines = []
    for stage, (a, b, _) in _DUO.items():
        size = _check_frame(directory / f"{stage}.ppm", _duo_rows(a, b), size)
        lines.append(f"{stage}  {size[0]}x{size[1]}  {WIDTH * HEIGHT} pixels OK")
    return "\n".join(lines)


def verify_duo(directory: Path, log: str) -> str:
    _check_duo(log.replace("\r\n", "\n"))
    return verify_duo_pixels(directory)


SERVICE = pair.Prelude(("aui-service", "aui-split"), tuple(_SINGLE), verify_service)
DUO = pair.Prelude("aui-duo", tuple(_DUO), verify_duo)
PRELUDES = (SERVICE, DUO, *p2_retry.PRELUDES)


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
