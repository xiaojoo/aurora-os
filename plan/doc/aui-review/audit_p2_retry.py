"""Reconcile the P2 rejection trial, its five controls and the restored replay."""

import argparse
from datetime import datetime
import hashlib
from pathlib import Path
import re
import sys

from audit_p2_loss import check_disk
import capture_p2_composite as pair
import p2_loss
import p2_retry


# Completed info records before detection, including the initial client record.
CONTROLS = {
    "deferred": (4, "拒绝期间覆盖在途批次或丢失后续损伤"),
    "target": (4, "双窗逐像素对账"),
    "confirm": (2, "拒绝期间当前帧或排队票据变化"),
    "snapshot": (14, "放弃重试后未回到 B 基线"),
    "abandon": (15, "放弃重试后路由残留或误提交"),
}
PIXEL = "aui-retry: pending mismatch (0,0) got=0x0 expected=0x172330"


def retry_records(log):
    return re.findall(r"^\[info\] 0x[0-9a-f]+ aui-retry: (.*)$", log, re.M)


def earlier_records(log):
    return re.findall(r"^\[info\] 0x[0-9a-f]+ (aui-(?:abort|loss): .*)$", log, re.M)


def check_control(log, name, reference):
    count, reason = CONTROLS[name]
    _, start, tail = log.partition(" next t_surface_map\n")
    body, end, _ = tail.partition(" t_surface_map -> failed\n")
    _, loss, retry = body.partition("aui-loss: done pending=0 Job=0 service=0 snapshots=0\n")
    prefix = retry.partition("[fatal]")[0]
    errors = re.findall(r"^\[fatal\] 0x[0-9a-f]+ (.*)$", retry, re.M)
    pixel = [PIXEL] if name == "target" else []
    if (not start or not end or not loss or "[ktest]" in body or "aui-pair:" in log
            or "aui-loss:" in retry or "aui-abort:" in retry
            or earlier_records(body) != earlier_records(reference)
            or log.count("aui-retry:") != count + len(pixel)
            or retry_records(prefix) != retry_records(reference)[:count] or not errors
            or errors[:-1] != pixel or log.count("[fatal]") != len(errors)):
        raise ValueError(f"{name}: wrong failure stage or unexpected pixel error")
    if not re.fullmatch(
            rf'surface-map: 判据不成立 双客户 Err\("{re.escape(reason)}"\) 资源 '
            r'(\(\d+(?:, \d+){9}\))→\1', errors[-1]):
        raise ValueError(f"{name}: unexpected failure or resource imbalance")
    return reason + ("  " + PIXEL if pixel else "")


def audit(root, aurora, images=None):
    registry = (root / "shots-1-ktests.log").read_text(encoding="utf-8").splitlines()
    names = {entry.strip() for entry in registry[1:]}
    if (len(registry) != 190 or registry[0] != "aurora-kernel: 注册用例 189 条"
            or len(names) != 189):
        raise ValueError("expected 189 registered tests")
    lines = []
    digests = {}
    previous = None
    for name in ("before", "shots-1", *CONTROLS, "restored", "shots-2"):
        control = name in CONTROLS
        path = root / "negative" / name if control else root / name
        log, sha, tests, failed = pair.read_run(path)
        if tests != names or failed != ({"t_surface_map"} if control else set()):
            raise ValueError(f"{name}: changed test set or unexpected failures {sorted(failed)}")
        stamp = (path / "run-times.tsv").read_text(encoding="utf-8").split("\t")[0]
        when = datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%SZ")
        if previous and when <= previous:
            raise ValueError(f"{name}: reused or out-of-order run")
        previous = when
        # The first trial and the rebuild after the controls have distinct
        # full-file hashes. Only the subsequent repeat shares the rebuilt ELF.
        if name == "shots-2":
            if sha != digests["restored"]:
                raise ValueError("shots-2: restored ELF mismatch")
        elif sha in digests.values():
            raise ValueError(f"{name}: reused ELF")
        digests[name] = sha
        if images:
            disk = images / "negative" / name if control else images / f"{name}-build"
            check_disk(disk / "aurora.img", sha)
            if control:
                crash = disk / f"crash-{sha[:12]}.elf"
                if hashlib.sha256(crash.read_bytes()).hexdigest() != sha:
                    raise ValueError(f"{name}: crash ELF differs from boot")
        if control:
            detail = check_control(log, name, reference)
            lines.append(f"{name}  188/189 FAIL(35)  {sha}  t_surface_map  {detail}")
            continue
        if (root / f"{name}-ktests.log").read_text(encoding="utf-8").splitlines() != registry:
            raise ValueError(f"{name}: different registered tests")
        if name == "before" and "aui-retry:" in log:
            raise ValueError("before: unexpected retry trial")
        pair.check_pair(log)
        parts = p2_loss.PRELUDES if name == "before" else p2_retry.PRELUDES
        for part in parts:
            part.verify(path, log)
        pair.check_images(path, log, aurora)
        if name == "shots-1":
            reference = log
        frames = len(pair.STAGES) + sum(len(part.stages) for part in parts)
        lines.append(f"{name}  189/189 PASS(33)  {sha}  {frames} frames + pattern/D2/D4/G8 OK")
    return "\n".join(lines)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--images", type=Path, help="also check original WSL build/ disks and crash ELFs")
    args = parser.parse_args()
    if not Path("tools/aurora.py").is_file():
        parser.error("run from the Aurora OS repository root")
    sys.path.insert(0, str(Path("tools").resolve()))
    import aurora

    try:
        print(audit(args.archive, aurora, args.images))
    except (OSError, ValueError, AssertionError) as error:
        parser.exit(1, f"{error}\n")
