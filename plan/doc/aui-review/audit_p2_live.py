"""Reconcile the P2 split/duo trials, thirteen isolated faults and ordinary framebuffer."""

import argparse
from datetime import datetime
import hashlib
from pathlib import Path
import re
import sys
import zipfile

from audit_p2_loss import check_disk
from audit_p2_service import check_framebuffer
import capture_p2_composite as pair
import p2_live


# Last completed event before each fault. The interrupted pair's slot 1
# only becomes eligible for release after the third frame of the new pair.
CONTROLS = {
    "cut": ("split64", "窗口服务未停在指定像素"),
    "tail": ("sealed", "窗口服务未形成拼接帧"),
    "leak": ("sealed", "窗口服务误提交拼接帧"),
    "overlay": ("start", "双窗服务目标合成错误"),
    "pending": ("duo-live", "双窗服务提交次数或字节"),
}
# Keep the original archive names. Each row is one operation at its first
# eligible frame. The two columns are distinct boots, one for each customer.
TICKETS = {}
for action, stage, reason, names in (
        ("confirm1", "duo-first", "旧确认", ("confirm-a", "confirm-b1")),
        ("confirm2", "duo-second", "旧确认", ("confirm-a2", "confirm-b")),
        ("release1", "duo-second", "旧释放", ("release-a", "release-b")),
        ("release2", "duo-reuse", "在途旧释放", ("inflight-a", "inflight"))):
    for role, name in zip("AB", names, strict=True):
        TICKETS[name] = (role, action)
        CONTROLS[name] = (stage, f"双窗 {role} {reason}被接受")

_EVENT = r"aui-(?:service|split|duo):"
_INFO = r"^\[info\] 0x[0-9a-f]+ "
_SETUP = _INFO + r"surface-map: 满屏 63 块 rc=-6 .*归还=true\n"


def check_ticket_diff(path, name):
    """Bind the one-line substitution to the role, operation and ticket generation."""
    role, action = TICKETS[name]
    i = "AB".index(role)
    if action.startswith("confirm"):
        old = "if window.send(Op::Confirm, Some(old[i]), 0)? {"
        choice = f"if i == {i} && old[i].sequence == {action[-1]} {{ fresh[i] }} else {{ old[i] }}"
        new = old.replace("old[i]", choice)
    else:
        stale, fresh = ("current", "first") if action == "release1" else ("pending", "second")
        old = f"old.{stale}[i],"
        new = f"if i == {i} {{ {fresh}[i] }} else {{ old.{stale}[i] }},"
    file = "kernel/src/ktests/display/surface_pair/clients/release/duo.rs"
    lines = (path / "mutation.diff").read_text(encoding="utf-8").splitlines()
    if (len(lines) != 7 or lines[:2] != [f"--- {file}", f"+++ {file}"]
            or not re.fullmatch(r"@@ -([1-9]\d*),3 \+\1,3 @@", lines[2])
            or not lines[3].startswith(" ") or not lines[6].startswith(" ")
            or not lines[4].startswith("-") or lines[4][1:].strip() != old
            or not lines[5].startswith("+") or lines[5][1:].strip() != new):
        raise ValueError(f"{name}: expected a single {role}.{action} mutation")
    return f"  ticket={role}.{action}"


def _prefix(reference, stage):
    """Reconstruct every expected event and mapping, omitting serial counters."""
    events = re.findall(_INFO + rf"({_EVENT} .*)$", reference, re.M)
    if len(events) != 20:
        raise ValueError("expected 9 single-window and 11 duo events")
    result = []
    for event in events:
        # Single client plus service, replacement service, then two clients
        # with two buffers each and a service with five mappings per generation.
        for marker, count in (("aui-service: start ", 3), ("aui-service: restart ", 2),
                              ("aui-duo: start ", 9), ("aui-duo: restart ", 9)):
            if event.startswith(marker):
                result.extend(["surface_map: 段数=2 块数=5"] * count)
        result.append(event)
        if stage == "start" and event.startswith("aui-duo: start "):
            return result
        if f": frame={stage} " in event or (stage == "done" and event.startswith("aui-duo: done ")):
            return result
    raise ValueError(f"missing reference stage {stage}")


def _after_setup(body):
    setup = re.split(_SETUP, body, flags=re.M)
    if len(setup) != 2 or "[ktest]" in body:
        raise ValueError("missing or misplaced surface_map setup")
    return setup[1]


def check_control(log, name, reference):
    stage, reason = CONTROLS[name]
    body = re.search(r"^\[ktest\] 0x[0-9a-f]+ next t_surface_map\n(.*?)"
                     r"^\[FAIL\] 0x[0-9a-f]+ t_surface_map -> failed$", log, re.M | re.S)
    if (not body or log.count("[fatal]") != 1
            or re.search(r"aui-(?:abort|loss|retry|pair):|surface-map: 双缓冲", log)):
        raise ValueError(f"{name}: unexpected failure or replay")
    prefix, _, error = _after_setup(body[1]).partition("[fatal] ")
    if (not prefix.endswith("\n") or re.findall(_EVENT, log) != re.findall(_EVENT, prefix)
            or re.sub(_INFO, "", prefix, flags=re.M).splitlines() != _prefix(reference, stage)
            or any(not re.match(_INFO, line) for line in prefix.splitlines())):
        raise ValueError(f"{name}: wrong failure stage, expected after {stage}")
    if not re.fullmatch(
            rf'0x[0-9a-f]+ surface-map: 判据不成立 双客户 Err\("{re.escape(reason)}"\) 资源 '
            r'(\([0-9]+(?:, [0-9]+){9}\))→\1\n', error):
        raise ValueError(f"{name}: wrong reason or resource imbalance")
    return reason


def check_excluded_leak(log, reference):
    """Only the original leak boot had a second failure, in the later signal test."""
    before, marker, after = log.partition(" next t_signal_roundtrip\n")
    signal, failed, _ = after.partition(" t_signal_roundtrip -> failed\n")
    diagnostic = (
        _INFO + r"signal: .* P\(布局=true SIGCHLD记录/精确选中=false 清理=true\) ⇒ false\n"
        r"\[fatal\] 0x[0-9a-f]+ signal: 判据不成立（见上面每一格）rip=0x10000500 rsp=0x10010d000\n"
        r"\[FAIL\] 0x[0-9a-f]+\Z"
    )
    if (not marker or not failed or "[ktest]" in signal or after.count("[fatal]") != 1
            or re.search(r"aui-(?:service|split|duo|abort|loss|retry|pair):|surface-map: 双缓冲", after)
            or not re.search(diagnostic, signal, re.M)):
        raise ValueError("leak: expected the original extra SIGCHLD failure")
    return check_control(before, "leak", reference)


def check_pilot(log, reference):
    """Six rejections before reuse identify the superseded pilot, never a full pass."""
    expected = _prefix(reference, "done")
    expected[-3:-1] = [
        "aui-duo: rejected a=confirm1,confirm2,release1 b=confirm1,confirm2,release1",
        expected[-3],
    ]
    if len(re.findall(_EVENT, log)) != 20:
        raise ValueError("pilot: unexpected event count")
    _check_mappings(log, expected)


def _check_mappings(log, expected):
    body = log.partition(" next t_surface_map\n")[2].partition(" t_surface_map -> ok\n")[0]
    replay = _after_setup(body).splitlines()
    if len(replay) < len(expected) or any(
            not re.fullmatch(_INFO + re.escape(event), line)
            for line, event in zip(replay, expected)):
        raise ValueError("unexpected service mappings or events")


def _check_success(path, log, aurora, *, pilot=False):
    pair.check_pair(log)
    for part in p2_live.PRELUDES:
        if pilot and part is p2_live.DUO:
            p2_live.verify_duo_pixels(path)
        else:
            part.verify(path, log)
    pair.check_images(path, log, aurora)
    if not pilot:
        _check_mappings(log, _prefix(log, "done"))


def audit_runs(root, aurora, images):
    registry = (root / "shots-1-ktests.log").read_text(encoding="utf-8").splitlines()
    names = {line.strip() for line in registry[1:]}
    if (len(registry) != 190 or registry[0] != "aurora-kernel: 注册用例 189 条"
            or len(names) != 189 or "t_surface_map" not in names):
        raise ValueError("expected 189 registered tests including t_surface_map")
    lines = []
    digests = {}
    previous = None
    runs = ["pilot", "shots-1", *CONTROLS, "restored", "shots-2"]
    runs.insert(runs.index("leak") + 1, "leak-repeat")
    for name in runs:
        case = name.removesuffix("-repeat")
        control = case in CONTROLS
        path = root / "negative" / name if control else root / name
        log, sha, tests, failed = pair.read_run(path)
        expected = {"t_surface_map"} if control else set()
        if name == "leak":
            expected.add("t_signal_roundtrip")
        if tests != names or failed != expected:
            raise ValueError(f"{name}: unexpected tests or failures {sorted(failed)}")
        stamp = (path / "run-times.tsv").read_text(encoding="utf-8").split("\t")[0]
        when = datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%SZ")
        if previous and when <= previous:
            raise ValueError(f"{name}: reused or out-of-order run")
        previous = when
        repeated = {"leak-repeat": "leak", "shots-2": "restored"}.get(name)
        if repeated:
            if sha != digests[repeated]:
                raise ValueError(f"{repeated} ELF mismatch")
        elif sha in digests.values() and not (name == "restored" and sha == digests["shots-1"]):
            raise ValueError(f"{name}: reused ELF")
        digests[name] = sha
        disk = images / "negative" / name if control else images / f"{name}-build"
        check_disk(disk / "aurora.img", sha)
        if control:
            excluded = name == "leak"
            detail = check_excluded_leak(log, reference) if excluded else check_control(log, case, reference)
            crash = f"crash-{sha[:12]}"
            if hashlib.sha256((disk / f"{crash}.elf").read_bytes()).hexdigest() != sha:
                raise ValueError(f"{name}: crash ELF mismatch")
            for file in ("run-001.log", f"{crash}.log"):
                if (path / file).read_bytes() != log.encode("utf-8"):
                    raise ValueError(f"{name}: {file} log mismatch")
            note = "  EXCLUDED extra t_signal_roundtrip (SIGCHLD)" if excluded else ""
            ticket = check_ticket_diff(path, case) if case in TICKETS else ""
            lines.append(f"{name}  {len(names)-len(failed)}/189 FAIL(35)  {sha}  t_surface_map  "
                         f"after={CONTROLS[case][0]}{ticket}  {detail}  resources=10/10{note}")
        else:
            if (root / f"{name}-ktests.log").read_text(encoding="utf-8").splitlines() != registry:
                raise ValueError(f"{name}: different registered tests")
            _check_success(path, log, aurora, pilot=name == "pilot")
            if name == "pilot":
                pilot_log = log
                lines.append(f"pilot  189/189 PASS(33)  {sha}  EXCLUDED only 6 stale tickets before reuse")
                continue
            if name == "shots-1":
                reference = log
                check_pilot(pilot_log, reference)
            frames = len(pair.STAGES) + sum(len(part.stages) for part in p2_live.PRELUDES)
            lines.append(f"{name}  189/189 PASS(33)  {sha}  {frames} frames + pattern/D2/D4/G8 OK")
    sha = check_framebuffer(root, images, registry)
    serial = (root / "framebuffer/serial.log").read_text(encoding="utf-8")
    if sha in digests.values() or re.search(_EVENT, serial):
        raise ValueError("framebuffer: unexpected pair ELF or service replay")
    lines.append(f"framebuffer  189/189 PASS(33)  {sha}  separate build, no service replay")
    return "\n".join(lines)


def audit(root, aurora, images=None):
    source = images if images is not None else root / "images.zip"
    if source.is_dir():
        return audit_runs(root, aurora, source)
    with zipfile.ZipFile(source) as archive:
        if len(archive.namelist()) != len(set(archive.namelist())):
            raise ValueError("duplicate image archive entry")
        return audit_runs(root, aurora, zipfile.Path(archive))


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
