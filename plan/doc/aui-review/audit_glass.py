"""Verify the AUI glass replay and its one-pixel negative control offline."""

import argparse
from pathlib import Path
import re


PHASES = {"cold": 64, "warm": 64, "clips": 5, "pointer": 6, "drag": 5, "settings": 17}
ROW = re.compile(
    r"(\w+) cached=(false|true) n=(\d+) hits=(\d+) bar_reads=(\d+) "
    r"expanded_union_px=\d+ copied_bytes=(\d+) ns\[p50,p95,p99\] .* "
    r"frame=\[(\d+), (\d+), (\d+)\]"
)


def check_replay(log):
    lines = log.splitlines()
    if not lines or lines[0] != "ARGB 1280x800 host frame_buffers_bytes=12288000 extra_cache_bytes=368640":
        raise ValueError("expected the 1280x800 host replay")
    rows = {}
    flags = []
    for line in lines[1:-2]:
        if match := ROW.fullmatch(line):
            phase, mode, *fields = match.groups()
            n, hits, reads, copied, median, p95, p99 = map(int, fields)
            key = phase, mode
            if key in rows or PHASES.get(phase) != n or not copied or not 0 < median <= p95 <= p99:
                raise ValueError(f"invalid or duplicate phase {key}")
            rows[key] = hits, reads, p95
        elif line.startswith("warm_p95_no_regression="):
            flags.append(line)
        else:
            raise ValueError(f"unexpected output: {line}")
    if len(rows) != 2 * len(PHASES):
        raise ValueError("incomplete replay")
    if (lines[-1] != "back_and_front_vs_full=0"
            or not re.fullmatch(r"process VmHWM:\s+[1-9]\d* kB", lines[-2])):
        raise ValueError("missing process peak or successful pixel comparison")
    _, base, before = rows["warm", "false"]
    hits, cached, after = rows["warm", "true"]
    if hits != PHASES["warm"] or not base or 2 * cached > base:
        raise ValueError("warm taskbar blur reads did not drop by at least 50%")
    if flags != ["warm_p95_no_regression=true"] or after > before:
        raise ValueError(f"warm P95 check failed ({before} -> {after} ns)")
    return f"{sum(PHASES.values()) * 2} steps, warm bar_reads {base} -> {cached}, P95 {before} -> {after} ns"


def check_control(root):
    images = root / "negative"
    message = (images / "first.txt").read_text(encoding="ascii").strip()
    match = re.fullmatch(
        r"1 different pixels, first=\(640,785\) actual=([0-9A-F]{8}) expected=([0-9A-F]{8})", message
    )
    log = (root / "negative.log").read_text(encoding="utf-8")
    if (not match or int((root / "negative.exit").read_text(encoding="ascii")) != 1
            or f"warm cached=true step=0 Move(650, 785) front: {message}" not in log):
        raise ValueError("expected a one-pixel front-buffer failure at warm step 0")
    actual, expected = (int(value, 16) for value in match.groups())
    header = b"P6\n1280 800\n255\n"
    offset = (785 * 1280 + 640) * 3

    def pixels(name):
        data = (images / f"{name}.ppm").read_bytes()
        if not data.startswith(header) or len(data) != len(header) + 1280 * 800 * 3:
            raise ValueError(f"invalid {name}.ppm")
        return bytearray(data[len(header):])

    reference = pixels("expected")
    if actual != (expected ^ 1) or reference[offset:offset + 3] != expected.to_bytes(4, "big")[1:]:
        raise ValueError("reported colors disagree with injected bit or reference")
    reference[offset + 2] ^= 1
    if pixels("actual") != reference:
        raise ValueError("actual.ppm must differ by exactly the injected bit")
    mask = bytearray(len(reference))
    mask[offset:offset + 3] = b"\xff\x00\x80"
    if pixels("diff") != mask:
        raise ValueError("incorrect difference mask")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    root = parser.parse_args().archive
    try:
        result = check_replay((root / "glass.log").read_text(encoding="utf-8"))
        check_control(root)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    print(f"{result}, negative control (640,785) OK")
