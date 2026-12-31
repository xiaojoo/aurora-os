"""Reconcile the lost-release trial, its excluded boot and its negative controls."""

import argparse
import hashlib
from pathlib import Path
import re
import sys

import capture_p2_composite as pair
import p2_loss


# Number of aui-loss records completed before the injected fault was detected.
CONTROLS = {
    "ticket": (5, "丢失回执关窗未回到 B 基线"),
    "stale": (7, "丢失回执旧释放解锁新连接"),
    "slot": (1, "服务只读像素"),
    "snapshot": (0, "丢失回执快照页账"),
    "occupied": (1, "丢失回执期间双槽序号变化"),
    "grab": (5, "丢失回执关窗后焦点或抓取残留"),
    "confirm": (7, "丢失回执旧确认推进新连接"),
}


def loss_records(log):
    return re.findall(r"^\[info\] 0x[0-9a-f]+ aui-loss: (.*)$", log, re.M)


def check_control(log, name, reference):
    count, reason = CONTROLS[name]
    _, start, tail = log.partition(" next t_surface_map\n")
    body, end, _ = tail.partition(" t_surface_map -> failed\n")
    _, abort, loss = body.partition("aui-abort: done Job=0 service=0\n")
    errors = re.findall(r"^\[fatal\] 0x[0-9a-f]+ (.*)$", loss, re.M)
    if (not start or not end or not abort or "aui-pair:" in log or "[ktest]" in body
            or log.count("aui-loss:") != count or loss_records(loss) != reference[:count]
            or log.count("[fatal]") != 1 or len(errors) != 1
            or loss.rfind("aui-loss:") > loss.index("[fatal]")):
        raise ValueError(f"{name}: wrong failure stage")
    if not re.fullmatch(
            rf'surface-map: 判据不成立 双客户 Err\("{re.escape(reason)}"\) 资源 '
            r'(\(\d+(?:, \d+){9}\))→\1', errors[0]):
        raise ValueError(f"{name}: unexpected failure or resource imbalance")
    return reason


def excluded(path, expected):
    image = (path / "image-info.txt").read_text(encoding="utf-8")
    run = (path / "run-001.sha256").read_text(encoding="ascii").strip()
    rows = (path / "run-times.tsv").read_text(encoding="utf-8").splitlines()
    if (re.findall(r"^elf_sha256=(.*)$", image, re.M) != [expected]
            or re.findall(r"^variant=(.*)$", image, re.M) != [pair.FEATURES]
            or len(rows) != 1 or rows[0].split("\t")[1:3] != [pair.FEATURES, "PASS"]
            or rows[0].split("\t")[4:] != [expected[:12], "qemu"]
            or not re.fullmatch(r"[0-9a-f]{64}  aurora-kernel", run) or run[:64] == expected):
        raise ValueError("shots-2: expected the original conflicting ELF records")
    return run[:64]


def check_disk(image, digest):
    """Read the actual ESP payload when the isolated WSL disks are available."""
    import esp_image

    with image.open("rb") as disk:
        disk.seek(esp_image.ESP_START_LBA * esp_image.SECTOR)
        files = esp_image.read_back(disk.read())
    kernel = files.get("/boot/aurora.bin")
    if not kernel or hashlib.sha256(kernel).hexdigest() != digest:
        raise ValueError(f"{image}: boot partition ELF mismatch")


def check_switch(path, mode, sha):
    lines = path.read_text(encoding="ascii").splitlines()
    expected = [f"target at first ktest {sha}"]
    final = sha
    if mode == "race":
        prefix = "target after default build, capture still running "
        match = re.fullmatch(prefix + r"([0-9a-f]{64})", lines[1]) if len(lines) > 1 else None
        if not match or match[1] == sha:
            raise ValueError("race: no distinct default build during capture")
        final = match[1]
        expected.append(prefix + final)
    expected.extend((f"target after exit {final} rc 0", f"ESP /boot/aurora.bin {sha}",
                     f"run-001.sha256 {sha}"))
    if lines != expected:
        raise ValueError(f"{mode}: target, exit or boot digest mismatch")
    return final


def check_cached(path, target):
    rows = (path / "run-times.tsv").read_text(encoding="ascii").splitlines()
    sidecar = (path / "run-001.sha256").read_text(encoding="ascii").strip()
    image = (path / "image-info.txt").read_text(encoding="utf-8")
    sha = sidecar[:64]
    if (not re.fullmatch(r"[0-9a-f]{64}  aurora-kernel", sidecar) or sha == target
            or re.findall(r"^elf_sha256=(.*)$", image, re.M) != [sha]
            or re.findall(r"^variant=(.*)$", image, re.M) != ["negative-probe"]
            or len(rows) != 1 or rows[0].split("\t")[1:3] != ["negative-probe", "FAIL"]
            or rows[0].split("\t")[4:] != [sha[:12], "qemu"]
            or "镜像 OK:" in (path / "runner.log").read_text(encoding="utf-8")):
        raise ValueError("cached: wrong boot or unexpected rebuild")
    crash = path / f"crash-{sha[:12]}.elf"
    if hashlib.sha256(crash.read_bytes()).hexdigest() != sha:
        raise ValueError("cached: crash ELF differs from boot")
    # do_run reads the serial stream as text, normalizing CRLF before archiving.
    log = (path / "serial.log").read_text(encoding="utf-8")
    if (crash.with_suffix(".log").read_bytes() != log.encode()
            or (path / "run-001.log").read_bytes() != log.encode()
            or re.findall(r"^\[FAIL\] 0x[0-9a-f]+ (.*)$", log, re.M) != ["t_negative_probe_must_fail -> failed"]
            or re.findall(r"ktests: total=.*", log) != ["ktests: total=119 passed=118 failed=1 table_invalid=false"]
            or re.findall(r" verdict: (.*)", log) != ["FAIL"] or re.findall(r" qemu-exit=(.*)", log) != ["35"]
            or f"exit target {target}" not in (path / "digests.log").read_text(encoding="ascii").splitlines()):
        raise ValueError("cached: unexpected failure, target or crash log")
    return sha


def audit(root, aurora, images=None):
    lines = []
    seen = set()
    elfs = {}
    registry = (root / "shots-3-ktests.log").read_text(encoding="utf-8").splitlines()
    names = {s.strip() for s in registry[1:]}
    if len(registry) != 190 or len(names) != 189:
        raise ValueError("expected 189 registered tests")

    def record(path, group, failures):
        log, sha, tests, failed = pair.read_run(path)
        if tests != names or failed != failures:
            raise ValueError(f"{path.name}: wrong ktests or failures {sorted(failed)}")
        if sha != elfs.setdefault(group, sha) or len(set(elfs.values())) != len(elfs):
            raise ValueError(f"{path.name}: wrong ELF for {group}")
        stamp = (path / "run-times.tsv").read_text(encoding="utf-8").split("\t")[0]
        if stamp in seen:
            raise ValueError(f"{path.name}: reused run record")
        seen.add(stamp)
        if images:
            if failures:
                base = images / "loss-controls/build" if group in ("occupied", "grab", "confirm") else images
                disk = base / "negative" / group
            elif group == "runner":
                disk = images / "runner/build" / f"{path.name}-build"
            else:
                disk = images / f"{path.name}-build"
            check_disk(disk / "aurora.img", sha)
        return log, sha

    def replay(path, group, listing):
        listed = listing.read_text(encoding="utf-8").splitlines()
        if listed != registry:
            raise ValueError(f"{path.name}: different registered tests")
        log, sha = record(path, group, set())
        pair.check_pair(log)
        for part in p2_loss.PRELUDES:
            part.verify(path, log)
        pair.check_images(path, log, aurora)
        return log, sha

    for name in ("shots-1", "shots-3", "shots-4", "restored"):
        group = "EARLY" if name == "shots-1" else "FINAL"
        log, sha = replay(root / name, group, root / f"{name}-ktests.log")
        if name == "shots-3":
            reference = loss_records(log)
            conflict = excluded(root / "shots-2", sha)
            if images:
                check_disk(images / "shots-2-build/aurora.img", sha)
            lines.append(f"shots-2  EXCLUDED  image={sha}  run={conflict}")
        lines.append(f"{name}  {group}  189/189 PASS(33)  {sha}  19 frames + pattern/D2/D4/G8 OK")

    for name in CONTROLS:
        log, sha = record(root / "negative" / name, name, {"t_surface_map"})
        reason = check_control(log, name, reference)
        lines.append(f"{name}  188/189 FAIL(35)  {sha}  t_surface_map  {reason}")
    runner = root / "runner"
    for name in ("race", "serial"):
        _, sha = replay(runner / name, "runner", runner / "ktests.log")
        final = check_switch(runner / f"{name}-digests.log", name, sha)
        if name == "race":
            default = final
        lines.append(f"{name}  189/189 PASS(33)  boot={sha}  target_at_exit={final}"
                     "  19 frames + pattern/D2/D4/G8 OK")
    cached = check_cached(runner / "cached", default)
    if images:
        check_disk(images / "runner/build/cached/aurora.img", cached)
    lines.append(f"cached  118/119 FAIL(35)  {cached}  t_negative_probe_must_fail  crash ELF + log OK")
    return "\n".join(lines)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--images", type=Path, help="also check original WSL build/ disks")
    args = parser.parse_args()
    if not Path("tools/aurora.py").is_file():
        parser.error("run from the Aurora OS repository root")
    sys.path.insert(0, str(Path("tools").resolve()))
    import aurora

    try:
        print(audit(args.archive, aurora, args.images))
    except (OSError, ValueError, AssertionError) as error:
        parser.exit(1, f"{error}\n")
