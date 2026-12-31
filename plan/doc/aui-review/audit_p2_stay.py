"""Audit the P2 service-only restart, isolated faults and ordinary framebuffer."""

import argparse
from datetime import datetime
import hashlib
from pathlib import Path
import re
import sys
import zipfile

import audit_p2_live as live
from audit_p2_loss import check_disk
from audit_p2_service import check_framebuffer
import capture_p2_composite as pair
import p2_stay


# Last completed frame and the *only* acceptable diagnostic for each boot.
CONTROLS = {
    "epoch": ("stay-resume", "存活客户未拒绝同代绑定"),
    "slots": ("stay-resume", "存活客户换代后槽未回收"),
    "confirm": ("stay-first", "双窗 A 旧确认被接受"),
    "release": ("stay-reuse", "双窗 B 在途旧释放被接受"),
    "replay": ("stay-resume", "存活客户接受过期换代"),
}

# Expected one-line edits in the isolated guest builds. Check the exact
# instruction or ticket argument independently of the resulting diagnostic.
_MUTATIONS = {
    "epoch": ("0x39, 0x56, 24, 0x76, 0xd3,", "0x39, 0x56, 24, 0x72, 0xd3,"),
    "slots": ("0x4c, 0x89, 0x4e, 48,", "0x90, 0x90, 0x90, 0x90,"),
    "confirm": ("if window.send(Op::Confirm, Some(old[i]), 0)? {",
                "if window.send(Op::Confirm, Some(if window.epoch != 0 && i == 0 && "
                "old[i].sequence == 1 { fresh[i] } else { old[i] }), 0)? {"),
    "release": ("old.pending[i],",
                "if window.epoch != 0 && i == 1 { second[i] } else { old.pending[i] },"),
    "replay": ("0x0f, 0x85, 0x87, 0, 0, 0,", "0x90, 0x90, 0x90, 0x90, 0x90, 0x90,"),
}


def check_mutation(path, name):
    file = "kernel/src/ktests/display/surface_pair/clients/release"
    file += "/duo.rs" if name in ("confirm", "release") else ".rs"
    check_single_edit(path, name, file, *_MUTATIONS[name])


def check_single_edit(path, name, file, old, new):
    lines = (path / "mutation.diff").read_text(encoding="utf-8").splitlines()
    if (len(lines) != 7 or lines[:2] != [f"--- {file}", f"+++ {file}"]
            or not re.fullmatch(r"@@ -([1-9]\d*),3 \+\1,3 @@", lines[2])
            or not lines[3].startswith(" ") or not lines[6].startswith(" ")
            or not lines[4].startswith("-") or lines[4][1:].partition("//")[0].strip() != old
            or lines[5] != "+" + lines[4][1:].replace(old, new, 1)):
        raise ValueError(f"{name}: expected a single matching mutation")


def _prefix(reference, stage):
    """Require both preceding trials and all mappings up to the target frame."""
    lines = live._prefix(reference, "done")
    for event in re.findall(live._INFO + r"(aui-stay: .*)$", reference, re.M):
        if event.startswith("aui-stay: start "):
            lines.extend(["surface_map: 段数=2 块数=5"] * 9)
        if event.startswith("aui-stay: restart "):
            lines.extend(["surface_map: 段数=2 块数=5"] * 5)
        lines.append(event)
        if event.startswith(f"aui-stay: frame={stage} ") or (
                stage == "done" and event.startswith("aui-stay: done ")):
            return lines
    raise ValueError(f"missing reference stage {stage}")


def check_control(log, name, reference):
    stage, reason = CONTROLS[name]
    return check_failure(log, name, stage, reason, _prefix(reference, stage))


def check_failure(log, name, stage, reason, expected):
    body = re.search(r"^\[ktest\] 0x[0-9a-f]+ next t_surface_map\n(.*?)"
                     r"^\[FAIL\] 0x[0-9a-f]+ t_surface_map -> failed$", log, re.M | re.S)
    if not body or log.count("[fatal]") != 1 or "surface-map: 双缓冲" in log:
        raise ValueError(f"{name}: unexpected failure or replay")
    prefix, _, error = live._after_setup(body[1]).partition("[fatal] ")
    # Ignore only the serial counters. Any other replay outside this prefix
    # (including after t_surface_map failed) invalidates the control.
    if (not prefix.endswith("\n") or re.search(r"aui-[a-z]+:", log.replace(prefix, "", 1))
            or any(not re.match(live._INFO, line) for line in prefix.splitlines())
            or re.sub(live._INFO, "", prefix, flags=re.M).splitlines() != expected):
        raise ValueError(f"{name}: wrong failure stage, expected after {stage}")
    if not re.fullmatch(
            rf'0x[0-9a-f]+ surface-map: 判据不成立 双客户 Err\("{re.escape(reason)}"\) 资源 '
            r'(\([0-9]+(?:, [0-9]+){9}\))→\1\n', error):
        raise ValueError(f"{name}: wrong reason or resource imbalance")
    return reason


def _check_crash(path, disk, sha, log):
    crash = f"crash-{sha[:12]}"
    if hashlib.sha256((disk / f"{crash}.elf").read_bytes()).hexdigest() != sha:
        raise ValueError(f"{path.name}: crash ELF mismatch")
    for file in ("run-001.log", f"{crash}.log"):
        if (path / file).read_bytes() != log.encode("utf-8"):
            raise ValueError(f"{path.name}: {file} log mismatch")


def check_screenshots(path, parts, count, reference=None):
    stages = [stage for part in parts for stage in part.stages] + list(pair.STAGES)
    expected = {f"{stage}.ppm" for stage in stages}
    expected.update(file for file in pair.FILES if file.endswith(".ppm"))
    if len(expected) != count + 3 or {p.name for p in path.glob("*.ppm")} != expected:
        raise ValueError(f"{path.name}: expected {count} replay screenshots and 3 device screenshots")
    if reference:
        for file in sorted(expected):
            if (path / file).read_bytes() != (reference / file).read_bytes():
                raise ValueError(f"{path.name}: screenshots differ from {reference.name} at {file}")


def _trial(path, log):
    if path.name == "baseline":
        if "aui-stay:" in log:
            raise ValueError("baseline: unexpected service-only restart")
        return live.p2_live.PRELUDES, 36
    p2_stay.verify(path, log)
    return p2_stay.PRELUDES, 43


def audit_series(root, aurora, images, *, controls, mutation, control_log, trial):
    """Check the baseline, first capture, isolated faults, restore, framebuffer and repeat."""
    registry = (root / "shots-1-ktests.log").read_text(encoding="utf-8").splitlines()
    names = {line.strip() for line in registry[1:]}
    if (len(registry) != 190 or registry[0] != "aurora-kernel: 注册用例 189 条"
            or len(names) != 189 or "t_surface_map" not in names):
        raise ValueError("expected 189 registered tests including t_surface_map")
    lines = []
    digests = {}
    previous = None
    for name in ("baseline", "shots-1", *controls, "restored", "framebuffer", "shots-2"):
        control = name in controls
        path = root / "negative" / name if control else root / name
        disk = images / "negative" / name if control else images / f"{name}-build"
        stamp = (path / "run-times.tsv").read_text(encoding="utf-8").split("\t")[0]
        when = datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%SZ")
        if previous and when <= previous:
            raise ValueError(f"{name}: reused or out-of-order run")
        previous = when
        if name == "framebuffer":
            sha = check_framebuffer(root, images, registry)
            serial = (path / "serial.log").read_text(encoding="utf-8")
            if sha in digests.values() or re.search(r"aui-[a-z]+:", serial):
                raise ValueError("framebuffer: unexpected pair ELF or service replay")
            lines.append(f"framebuffer  189/189 PASS(33)  {sha}  separate build, no service replay")
            continue
        log, sha, tests, failed = pair.read_run(path)
        if tests != names or failed != ({"t_surface_map"} if control else set()):
            raise ValueError(f"{name}: unexpected tests or failures {sorted(failed)}")
        if name == "shots-2":
            if sha != digests["restored"]:
                raise ValueError("shots-2: restored ELF mismatch")
        elif sha in digests.values() and not (name == "restored" and sha == digests["shots-1"]):
            raise ValueError(f"{name}: reused ELF")
        digests[name] = sha
        check_disk(disk / "aurora.img", sha)
        if control:
            mutation(path, name)
            reason = control_log(log, name, reference)
            _check_crash(path, disk, sha, log)
            lines.append(f"{name}  188/189 FAIL(35)  {sha}  t_surface_map  "
                         f"after={controls[name][0]}  {reason}  resources=10/10")
            continue
        label = "before" if name == "baseline" else name
        if (root / f"{label}-ktests.log").read_text(encoding="utf-8").splitlines() != registry:
            raise ValueError(f"{name}: different registered tests")
        live._check_success(path, log, aurora)
        parts, frames = trial(path, log)
        first = root / "shots-1" if name in ("restored", "shots-2") else None
        check_screenshots(path, parts, frames, first)
        if name == "shots-1":
            reference = log
        lines.append(f"{name}  189/189 PASS(33)  {sha}  {frames} frames + pattern/D2/D4/G8 OK")
    return "\n".join(lines)


def audit_runs(root, aurora, images):
    return audit_series(root, aurora, images, controls=CONTROLS, mutation=check_mutation,
                        control_log=check_control, trial=_trial)


def audit_archive(root, aurora, images, run):
    source = images if images is not None else root / "images.zip"
    if source.is_dir():
        return run(root, aurora, source)
    with zipfile.ZipFile(source) as archive:
        if len(archive.namelist()) != len(set(archive.namelist())):
            raise ValueError("duplicate image archive entry")
        return run(root, aurora, zipfile.Path(archive))


def audit(root, aurora, images=None):
    return audit_archive(root, aurora, images, audit_runs)


def cli(description, run):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--images", type=Path, help="boot disks and crash ELFs (default: ARCHIVE/images.zip)")
    args = parser.parse_args()
    if not Path("tools/aurora.py").is_file():
        parser.error("run from the Aurora OS repository root")
    sys.path.insert(0, str(Path("tools").resolve()))
    import aurora

    try:
        print(run(args.archive, aurora, args.images))
    except (ValueError, OSError, AssertionError, zipfile.BadZipFile, KeyError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    cli(__doc__, audit)
