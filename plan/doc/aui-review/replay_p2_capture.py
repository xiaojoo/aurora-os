"""Exercise the live screenshot cursor against archived serial streams, without QEMU."""

import argparse
import contextlib
import io
from pathlib import Path
import re
import tempfile

import capture_p2_composite as pair
import p2_abort
import p2_live
import p2_loss
import p2_retry
import p2_service


# Historical frame counts are independent of the current capture configuration.
RUNS = (
    ("composite-gHahl8r6/shots-6", 8, ()),
    ("exit-TFNjg1p7/shots-4", 13, (p2_abort.REPLAY,)),
    ("loss-bsrmQOEJ/shots-4", 19, p2_loss.PRELUDES),
    ("retry-apG3sgCa/shots-2", 25, p2_retry.PRELUDES),
    ("service-jP9ZVHHE/shots-2", 28, p2_service.PRELUDES),
    ("live-zHMpuhnK/shots-2", 36, p2_live.PRELUDES),
)
FRAME = re.compile(rb"^\[info\] 0x[0-9a-f]+ aui-[a-z]+: frame=([^\s]+) [^\n]*\n", re.M)


def replay(data, preludes, directory):
    """Feed through each anchor twice, first withholding its terminating LF."""
    serial = directory / "serial.log"
    anchors = [(row.end(), row[1].decode("ascii")) for row in FRAME.finditer(data)]
    ends = iter(stop for end, _ in anchors for stop in (end - 1, end))
    shots = []
    pos = 0

    def stopped():
        nonlocal pos
        pos = next(ends, None)
        if pos is None:
            return True
        serial.write_bytes(data[:pos])
        return False

    def shoot(path):
        if len(shots) >= len(anchors) or (pos, path.stem) != anchors[len(shots)]:
            raise ValueError(f"unexpected screenshot {path.name} at serial byte {pos}")
        shots.append(path.stem)

    with contextlib.redirect_stdout(io.StringIO()):
        for part in preludes:
            pair.capture(serial, directory, stopped, shoot, tag=part.tag, stages=part.stages)
        pair.capture(serial, directory, stopped, shoot)
    if len(shots) != len(anchors):
        raise ValueError(f"captured {len(shots)} of {len(anchors)} serial anchors")
    return shots


def check_run(run, count, preludes, *, control=None):
    data = (run / "serial.log").read_bytes()
    frames = list(FRAME.finditer(data))
    if len(frames) != count:
        raise ValueError(f"{run}: expected {count} frame anchors, found {len(frames)}")
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        shots = replay(data, preludes, directory)
        files = {p.stem for p in run.glob("*.ppm") if p.name not in pair.FILES}
        if len(set(shots)) != count or set(shots) != files:
            raise ValueError(f"{run}: duplicate names or different PPM inventory")
        crlf = data.replace(b"\r\n", b"\n").replace(b"\n", b"\r\n")
        if replay(crlf, preludes, directory) != shots:
            raise ValueError(f"{run}: different screenshot order after CRLF conversion")

        # Keep the original split64 control unless a trial names its own transition.
        if control is None:
            control = "split64" if "split64" in shots else shots[0]
        if control not in shots[:-1]:
            raise ValueError(f"{run}: missing control frame or successor at {control}")
        i = shots.index(control)
        a, b = frames[i:i + 2]
        missing = data[:a.start()] + data[a.end():]
        swapped = data[:a.start()] + b[0] + data[a.end():b.start()] + a[0] + data[b.end():]
        for name, bad in (("missing", missing), ("swapped", swapped)):
            try:
                replay(bad, preludes, directory)
            except ValueError as error:
                if not str(error).startswith(f"expected {shots[i]} only, saw "):
                    raise
            else:
                raise ValueError(f"{run}: accepted {name} frame at {shots[i]}")
    print(f"{run.parent.name}/{run.name}  {count} frames original/CRLF OK  "
          f"missing/swapped rejected at {shots[i]}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, help="parent directory of the archived runs")
    parser.add_argument("--stay", action="store_true",
                        help="also replay all three 43-frame service-only restart runs")
    parser.add_argument("--write", action="store_true",
                        help="also replay all three 49-frame concurrent write runs")
    args = parser.parse_args(argv)
    rounds = ("shots-1", "restored", "shots-2")
    try:
        for relative, count, preludes in RUNS:
            check_run(args.archive / relative, count, preludes)
        if args.stay:
            import p2_stay

            for name in rounds:
                check_run(args.archive / "stay-MQzgJbUl" / name, 43, p2_stay.PRELUDES,
                          control="stay-resume")
        if args.write:
            import p2_write

            for name in rounds:
                check_run(args.archive / "write-GVg5rl6l" / name, 49, p2_write.PRELUDES,
                          control="hold-compare")
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
