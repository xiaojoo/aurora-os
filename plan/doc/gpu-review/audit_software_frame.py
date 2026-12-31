"""Audit a redirected software_frame CSV, without Cargo, QEMU or other logs."""
import argparse
import csv
from pathlib import Path
import re
import sys


WARMUP, SAMPLES = 20, 200
PERCENTILES = (50, 95, 99)


def audit(path: Path) -> dict:
    with Path(path).open(encoding="utf-8-sig", newline="") as stream:
        rows = csv.reader(stream, strict=True)

        def header(expected):
            if next(rows, None) != expected.split(","):
                raise ValueError(f"missing or invalid {expected.split(',')[0]} header")

        header("os,arch,threads,profile,width,height,theme,cursor")
        env = next(rows, [])
        if (env[3:] != ["release", "1280", "800", "dark", "external"]
                or not all(re.fullmatch(r"[a-z0-9_]+", name) for name in env[:2])
                or not re.fullmatch(r"[1-9][0-9]*", env[2])):
            raise ValueError("invalid host environment or render configuration")

        header("phase,frame,x,y,render_ns,mismatched_pixels,documents_rgb,downloads_rgb")
        times = []
        for phase, count in (("warmup", WARMUP), ("sample", SAMPLES)):
            for n in range(1, count + 1):
                row = next(rows, [])
                where = f"{phase} {n}"
                y = "168" if n % 2 else "203"
                if len(row) != 8 or row[:4] != [phase, str(n), "222", y]:
                    raise ValueError(f"{where}: missing, out of order or wrong hover point")
                if not re.fullmatch(r"[1-9][0-9]*", row[4]):
                    raise ValueError(f"{where}: invalid render_ns")
                if row[5] != "0":
                    raise ValueError(f"{where}: mismatched_pixels={row[5]}")
                # Documents remains selected, even on the Downloads frame.
                if row[6:] != ["272d38", "171d29" if n % 2 else "272d38"]:
                    raise ValueError(f"{where}: incorrect sidebar highlight")
                if phase == "sample":
                    times.append(int(row[4]))

        header("scope,clock,warmup,samples,method,p50_ns,p95_ns,p99_ns")
        summary = next(rows, [])
        if summary[:5] != ["Desktop::render", "Instant", str(WARMUP), str(SAMPLES), "nearest-rank"]:
            raise ValueError("wrong timing scope, count or percentile method")
        times.sort()
        ranks = {f"p{p}_ns": times[(p * len(times) - 1) // 100] for p in PERCENTILES}
        if summary[5:] != list(map(str, ranks.values())):
            raise ValueError(f"percentiles disagree with samples: expected {ranks}")
        if next(rows, None) is not None:
            raise ValueError("unexpected rows after summary")
        return {"os": env[0], "arch": env[1], "threads": int(env[2]),
                "warmup": WARMUP, "samples": len(times), **ranks}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path, help="path to frames.csv")
    args = parser.parse_args(argv)
    try:
        result = audit(args.csv)
    except (OSError, ValueError, csv.Error) as exc:
        print(f"FAIL software_frame: {exc}", file=sys.stderr)
        return 1
    print("PASS software_frame", *(f"{key}={value}" for key, value in result.items()))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
