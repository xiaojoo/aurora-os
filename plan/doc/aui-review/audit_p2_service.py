"""Audit the single-window Ring 3 trial, five faults and the restored captures."""

import argparse
from datetime import datetime
import hashlib
from pathlib import Path
import re
import sys
import zipfile

from audit_p2_loss import check_disk
import capture_p2_composite as pair
import check_p2_release
import p2_retry
import p2_service


# Completed service records at the first failed invariant.
CONTROLS = {
    "rights": (0, "窗口服务输出授权"),
    "snapshot": (1, "窗口服务快照被改写"),
    "pending": (2, "窗口服务提交次数或字节"),
    "reap": (3, "窗口服务异常退出未归还显示权"),
    "stale": (4, "旧任务清退误伤新服务"),
}


def check_excluded_reap(log):
    """The first reap boot also failed the timing calibration after the ktests."""
    summary = "ktests: total=189 passed=188 failed=1 table_invalid=false\n"
    tests, found, later = log.partition(summary)
    ruler = (r"^\[info\] 0x[0-9a-f]+ p2 ruler: 1次min=107637 4次min=197602 比值x100=183 能分辨=false\n"
             r"\[fatal\] 0x[0-9a-f]+ p2: 这把尺子分辨不出 1 次与 4 次，上面的数字不能当基线用$")
    if (not found or " t_surface_map -> failed\n" not in tests or later.count("[fatal]") != 1
            or log.count("p2 ruler:") != 1 or not re.search(ruler, later, re.M)
            or re.search(r"aui-(?:service|abort|loss|retry|pair):|surface-map: 双缓冲", later)):
        raise ValueError("reap: missing or unexpected post-test calibration failure")
    return tests


def check_control(log, name, reference):
    count, reason = CONTROLS[name]
    body = re.search(r"^\[ktest\] 0x[0-9a-f]+ next t_surface_map\n(.*?)"
                     r"^\[FAIL\] 0x[0-9a-f]+ t_surface_map -> failed$", log, re.M | re.S)
    if (not body or "[ktest]" in body[1] or log.count("[fatal]") != 1
            or re.search(r"aui-(?:abort|loss|retry|pair):|surface-map: 双缓冲", log)
            or log.count("aui-service:") != count):
        raise ValueError(f"{name}: wrong failure stage")
    # Even rights (before 'start') and stale (before 'restart') must reach
    # the correct mappings. Compare messages, ignoring serial sequence numbers.
    prefix, _, error = body[1].partition("[fatal] ")
    marker = r"^\[info\] 0x[0-9a-f]+ surface-map: 满屏 63 块 rc=-6 .*归还=true\n"
    setup = re.split(marker, prefix, flags=re.M)
    service = re.findall(r"^\[info\] 0x[0-9a-f]+ (aui-service: .*)$", reference, re.M)
    mapping = "surface_map: 段数=2 块数=5"
    expected = [mapping] * 3 + service[:count]
    if name == "stale":
        expected.extend([mapping] * 2)
    if len(setup) != 2 or len(service) != 7:
        raise ValueError(f"{name}: wrong failure stage")
    lines = setup[1].splitlines()
    if len(lines) != len(expected) or any(
            not re.fullmatch(r"\[info\] 0x[0-9a-f]+ " + re.escape(message), line)
            for line, message in zip(lines, expected)):
        raise ValueError(f"{name}: wrong failure stage")
    if not re.fullmatch(
            rf'0x[0-9a-f]+ surface-map: 判据不成立 双客户 Err\("{re.escape(reason)}"\) 资源 '
            r'(\([0-9]+(?:, [0-9]+){9}\))→\1\n', error):
        raise ValueError(f"{name}: wrong reason or resource imbalance")
    return reason


def audit(root, aurora, images=None):
    source = images if images is not None else root / "images.zip"
    if source.is_dir():
        return audit_runs(root, aurora, source)
    with zipfile.ZipFile(source) as archive:
        if len(archive.namelist()) != len(set(archive.namelist())):
            raise ValueError("duplicate image archive entry")
        return audit_runs(root, aurora, zipfile.Path(archive))


def check_framebuffer(root, images, registry):
    """Independent ordinary framebuffer build, without the aui-pair feature."""
    path = root / "framebuffer"
    run = path / "run-001.log"
    sha, tests = check_p2_release.check_run(run)
    serial = (path / "serial.log").read_text(encoding="utf-8")
    info = (path / "image-info.txt").read_text(encoding="utf-8")
    if ((root / "framebuffer-ktests.log").read_text(encoding="utf-8").splitlines() != registry
            or tests != {line.strip() for line in registry[1:]}
            or len((path / "run-times.tsv").read_text(encoding="utf-8").splitlines()) != 1
            or run.read_bytes() != serial.encode("utf-8")
            or re.search(r"aui-(?:service|abort|loss|retry|pair):", serial)
            or re.findall(r"^variant=(.*)$", info, re.M) != ["framebuffer"]
            or re.findall(r"^elf_sha256=(.*)$", info, re.M) != [sha]):
        raise ValueError("framebuffer: inconsistent ordinary build or unexpected service trial")
    check_disk(images / "gates/build/aurora.img", sha)
    return sha


def audit_runs(root, aurora, images):
    registry = (root / "shots-1-ktests.log").read_text(encoding="utf-8").splitlines()
    names = {line.strip() for line in registry[1:]}
    if (len(registry) != 190 or registry[0] != "aurora-kernel: 注册用例 189 条"
            or len(names) != 189 or "t_surface_map" not in names):
        raise ValueError("expected 189 registered tests including t_surface_map")
    lines = []
    digests = {}
    previous = None
    for name in ("before", "pilot", "shots-1", *CONTROLS, "restored", "shots-2", "reap-repeat"):
        case = name.removesuffix("-repeat")
        control = case in CONTROLS
        path = root / "negative" / name if control else root / name
        log, sha, tests, failed = pair.read_run(path)
        if tests != names or failed != ({"t_surface_map"} if control else set()):
            raise ValueError(f"{name}: unexpected tests or failures {sorted(failed)}")
        stamp = (path / "run-times.tsv").read_text(encoding="utf-8").split("\t")[0]
        when = datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%SZ")
        if previous and when <= previous:
            raise ValueError(f"{name}: reused or out-of-order run")
        previous = when
        repeated = {"shots-2": "restored", "reap-repeat": "reap"}.get(name)
        if repeated and sha != digests[repeated]:
            raise ValueError(f"{repeated} ELF mismatch")
        if not repeated and sha in digests.values() and not (name == "restored" and sha == digests["shots-1"]):
            raise ValueError(f"{name}: reused ELF")
        digests[name] = sha
        disk = images / "negative" / name if control else images / f"{name}-build"
        check_disk(disk / "aurora.img", sha)
        if control:
            excluded = name == "reap"
            detail = check_control(check_excluded_reap(log) if excluded else log, case, reference)
            crash = f"crash-{sha[:12]}"
            if hashlib.sha256((disk / f"{crash}.elf").read_bytes()).hexdigest() != sha:
                raise ValueError(f"{name}: crash ELF mismatch")
            # The runner normalizes serial CRLF when saving both copies.
            for file in ("run-001.log", f"{crash}.log"):
                if (path / file).read_bytes() != log.encode("utf-8"):
                    raise ValueError(f"{name}: {file} log mismatch")
            status = "  EXCLUDED extra p2 ruler failure" if excluded else ""
            lines.append(f"{name}  188/189 FAIL(35)  {sha}  t_surface_map  "
                         f"stage={CONTROLS[case][0]}  {detail}  resources=10/10{status}")
            continue
        if (root / f"{name}-ktests.log").read_text(encoding="utf-8").splitlines() != registry:
            raise ValueError(f"{name}: different registered tests")
        if name == "before" and "aui-service:" in log:
            raise ValueError("before: unexpected service trial")
        pair.check_pair(log)
        parts = p2_retry.PRELUDES if name == "before" else p2_service.PRELUDES
        for part in parts:
            part.verify(path, log)
        pair.check_images(path, log, aurora)
        if name == "shots-1":
            reference = log
        frames = len(pair.STAGES) + sum(len(part.stages) for part in parts)
        lines.append(f"{name}  189/189 PASS(33)  {sha}  {frames} frames + pattern/D2/D4/G8 OK")
    # This separate build ran alongside the controls, outside their timeline.
    sha = check_framebuffer(root, images, registry)
    if sha in digests.values():
        raise ValueError("framebuffer: reused pair ELF")
    lines.append(f"framebuffer  189/189 PASS(33)  {sha}  separate build, no service replay")
    return "\n".join(lines)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--images", type=Path, help="boot disks and crash ELFs (default: ARCHIVE/images.zip)")
    args = parser.parse_args()
    if not Path("tools/aurora.py").is_file():
        parser.error("run from the Aurora OS repository root")
    sys.path.insert(0, str(Path("tools").resolve()))
    import aurora

    try:
        print(audit(args.archive, aurora, args.images))
    except (ValueError, OSError, AssertionError, zipfile.BadZipFile, KeyError) as error:
        parser.exit(1, f"{error}\n")
