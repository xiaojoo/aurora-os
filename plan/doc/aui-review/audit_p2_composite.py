"""Recheck the recorded P2 trial, including its failures. Does not launch QEMU."""

import argparse
from pathlib import Path
import re
import sys

from capture_p2_composite import check_images, check_pair, read_run


# Number of *completed* frames before the first incorrect action.
MUTATIONS = {
    "focus": (4, "双窗切焦或置顶"),
    "grab": (5, "双窗拖动抓取或抬起"),
    "stale": (1, "双窗逐像素对账"),
}
STALE_PIXEL = "aui-pair: hold mismatch (20,20) got=0xce343a expected=0xeebe42"


def check_mutation(log, variant):
    count, reason = MUTATIONS[variant]
    check_pair(log, completed=count)
    case = log.partition(" next t_surface_map\n")[2].partition(" t_surface_map -> failed")[0]
    fatal = re.findall(r"^\[fatal\] 0x[0-9a-f]+ (.*)", case, re.M)
    expected = [STALE_PIXEL] if variant == "stale" else []
    if not fatal or fatal[:-1] != expected:
        raise ValueError(f"{variant}: unexpected first error or wrong pixel")
    if not re.fullmatch(
            rf'surface-map: 判据不成立 双客户 Err\("{reason}"\) 资源 '
            r'(\(\d+(?:, \d+){9}\))→\1', fatal[-1]):
        raise ValueError(f"{variant}: wrong reason or leaked resources")
    return reason + ("  " + STALE_PIXEL if expected else "")


def audit(root, aurora):
    registered = (root / "ktests-2.log").read_text(encoding="utf-8").splitlines()
    names = {line.strip() for line in registered[1:]}
    if len(registered) != 190 or len(names) != 189:
        raise ValueError("expected 189 registered tests")
    results = []
    elfs = {}

    def record(path, group, failures):
        log, sha, tests, failed = read_run(path)
        if tests != names or failed != failures:
            raise ValueError(f"{path.name}: changed test set or unexpected failures {sorted(failed)}")
        if sha != elfs.setdefault(group, sha) or len(set(elfs.values())) != len(elfs):
            raise ValueError(f"{path.name}: wrong ELF for {group}")
        status = "FAIL(35)" if failed else "PASS(33)"
        results.append(f"{path.name}  {189-len(failed)}/189  {status}  {sha}"
                       + "".join(f"  {name}" for name in sorted(failed)))
        return log

    # The first capture predated isolation. Its image and run digest disagree.
    first = root / "shots-1"
    image = (first / "image-info.txt").read_text(encoding="utf-8")
    digest = (first / "run-001.sha256").read_text(encoding="ascii").strip()
    boot = re.findall(r"^elf_sha256=([0-9a-f]{64})$", image, re.M)
    if (len(boot) != 1 or not re.fullmatch("[0-9a-f]{64}  aurora-kernel", digest)
            or boot[0] == digest[:64]):
        raise ValueError("shots-1: expected the original conflicting ELF records")
    results.append(f"shots-1  EXCLUDED  image={boot[0][:12]}  run={digest[:12]}")

    for i in range(2, 7):
        path = root / f"shots-{i}"
        log = record(path, "baseline", {"t_cross_cpu_wait"} if i == 3 else set())
        check_pair(log)
        check_images(path, log, aurora)
        slow = re.findall(r"跨核等待\(ADR-056\): .*? 轮=200 .*? 慢轮=(\d+) ", log)
        if len(slow) != 1 or (int(slow[0]) > 20) != (i == 3):
            raise ValueError(f"{path.name}: cross-CPU timing inconsistent with verdict")
        results[-1] += f"  slow={slow[0]}/200  8 frames + pattern/D2/D4/G8 OK"

    negative = root / "negative"
    for name in ("focus", "grab", "grab-repeat", "stale", "stale-repeat"):
        variant = name.removesuffix("-repeat")
        failures = {"t_surface_map"}
        if name == "grab":
            failures.add("t_signal_roundtrip")
        log = record(negative / name, variant, failures)
        if name == "stale":
            if "aui-pair:" in log or '双客户 Err("绘图进程回收")' not in log:
                raise ValueError("stale: expected failure before replay")
            results[-1] += "  绘图进程回收  EXCLUDED before replay"
        else:
            results[-1] += "  " + check_mutation(log, variant)

    check_pair(record(negative / "restored", "restored", set()))
    return "\n".join(results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    if not Path("tools/aurora.py").is_file():
        parser.error("run from the Aurora OS repository root")
    sys.path.insert(0, str(Path("tools").resolve()))
    import aurora

    try:
        print(audit(args.archive, aurora))
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
