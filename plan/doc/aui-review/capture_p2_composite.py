"""Run from an isolated Aurora OS checkout to capture one KVM two-client replay."""

import argparse
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import time
from typing import Callable, NamedTuple

from check_p2_composite import STAGES, verify


FEATURES = "framebuffer,aui-pair"
FRAMES = tuple(f"frame={stage}" for stage in STAGES)
ROUTES = (2, 2, 2, 2, 1, 1, 2, None)
FILES = ("serial.log", "run-001.sha256", "run-times.tsv", "image-info.txt",
         "qmp-shot.ppm", "qmp-shot-d4.ppm", "qmp-shot-aui.ppm")


class Prelude(NamedTuple):
    tag: str | tuple[str, ...]
    stages: tuple[str, ...]
    verify: Callable[[Path, str], str]


def _preludes(prelude):
    """Keep the original single-prelude API for archived abort captures."""
    if prelude is None:
        return ()
    return (prelude,) if isinstance(prelude, Prelude) else prelude


def events(log, tag="aui-pair"):
    # Interleaved probes share one capture cursor. Ignore unfinished serial lines.
    tags = (tag,) if isinstance(tag, str) else tag
    source = "|".join(map(re.escape, tags))
    return tuple(re.findall(rf"(?:{source}): (frame=\S+|done)(?: [^\n]*)?\r?\n", log))


def capture(serial, output, stopped, shoot, *, tag="aui-pair", stages=STAGES):
    """Take a single screenshot at each new anchor. Never retry a wrong image."""
    length = 0
    frames = tuple(f"frame={stage}" for stage in stages)
    for i, stage in enumerate(stages):
        while not stopped():
            if serial.exists() and serial.stat().st_size != length:
                length = serial.stat().st_size
                # Universal newline translation would turn a partial CRLF into LF.
                seen = events(serial.read_bytes().decode("utf-8", errors="replace"), tag)
                if len(seen) > i:
                    if seen != frames[:i + 1]:
                        raise ValueError(f"expected {stage} only, saw {seen[i:]}")
                    break
            time.sleep(0.01)
        else:
            raise ValueError(f"runner exited before {stage} screenshot")
        error = shoot(output / f"{stage}.ppm")
        if error:
            raise ValueError(f"{stage}: {error}")
        print(f"captured {stage}")


def read_run(output):
    """Reconcile every ktest with its start, totals, serial verdict and boot image."""
    log = (output / "serial.log").read_text(encoding="utf-8")
    pending = None
    names, failed = set(), set()
    for line in log.splitlines():
        if not line.startswith(("[ktest]", "[test]", "[FAIL]")):
            continue
        start = re.fullmatch(r"\[ktest\] 0x[0-9a-f]+ next (\S+)", line)
        if start and pending is None and start[1] not in names:
            pending = start[1]
            continue
        result = re.fullmatch(r"\[(test|FAIL)\] 0x[0-9a-f]+ (\S+) -> (ok|failed)", line)
        if not result or result[2] != pending or (result[1] == "FAIL") != (result[3] == "failed"):
            raise ValueError(f"unexpected ktest record: {line}")
        if result[1] == "FAIL":
            failed.add(pending)
        names.add(pending)
        pending = None
    summary = f"ktests: total=189 passed={189-len(failed)} failed={len(failed)} table_invalid=false"
    if (pending or len(names) != 189 or "t_surface_map" not in names
            or re.findall(r"ktests: total=.*", log) != [summary]):
        raise ValueError("incomplete or inconsistent framebuffer ktests")
    verdict, code = ("FAIL", "35") if failed else ("PASS", "33")
    if (re.findall(r" verdict: (.*)", log) != [verdict]
            or re.findall(r" qemu-exit=(.*)", log) != [code]
            or (not failed and re.search(r"^\[fatal\]", log, re.M))):
        raise ValueError("inconsistent serial verdict or exit")
    rows = (output / "run-times.tsv").read_text(encoding="utf-8").splitlines()
    if len(rows) != 1:
        raise ValueError("expected one runner record")
    fields = rows[0].split("\t")
    digest = (output / "run-001.sha256").read_text(encoding="ascii").strip()
    image = (output / "image-info.txt").read_text(encoding="utf-8")
    if (not re.fullmatch(r"[0-9a-f]{64}  aurora-kernel", digest)
            or re.findall(r"^elf_sha256=(.*)$", image, re.M) != [digest[:64]]
            or re.findall(r"^variant=(.*)$", image, re.M) != [FEATURES]
            or fields[1:3] != [FEATURES, verdict] or fields[4:] != [digest[:12], "qemu"]):
        raise ValueError("runner verdict, exit source or ELF mismatch")
    return log, digest[:64], names, failed


def check_pair(log, *, completed=len(STAGES)):
    """A mutation may stop after a known prefix, never count that as a full replay."""
    _, start_marker, tail = log.partition(" next t_surface_map\n")
    body, end_marker, _ = tail.partition(" t_surface_map -> ")
    if not start_marker or not end_marker or body.count("aui-pair:") != log.count("aui-pair:"):
        raise ValueError("aui-pair evidence outside t_surface_map")
    records = re.findall(r"aui-pair: (.*)", body)
    start = records and re.fullmatch(
        r"A=(0x[0-9a-f]{1,16}) B=(0x[0-9a-f]{1,16}) Job=306 service=300", records[0])
    if not start or int(start[1], 16) & 0xffffffff == int(start[2], 16) & 0xffffffff:
        raise ValueError("expected two distinct clients and initial page counts")
    complete = completed == len(STAGES)
    expected = FRAMES[:completed] + (("done",) if complete else ())
    if events(body) != expected:
        raise ValueError(f"incomplete or out-of-order aui-pair events: {events(body)}")
    for i, event in enumerate(FRAMES[:completed]):
        focus = f"Some({ROUTES[i]})" if ROUTES[i] else "None"
        grab = "Some(1)" if event == "frame=raise" else "None"
        details = f"focus={focus} grab={grab} pixels=208000"
        if not re.fullmatch(rf"{event} rects=[1-9]\d* {re.escape(details)}", records[i + 1]):
            raise ValueError(f"{event}: window focus, grab or pixel count mismatch")
    if complete:
        cleanup = "surface-map: 双缓冲清退 Job=0 服务=Some(0)"
        if (records[1 + completed:] != ["done Job=0 service=0"]
                or re.findall(r"surface-map: 双缓冲清退.*", body) != [cleanup]
                or not body.index(FRAMES[-1]) < body.index(cleanup) < body.index("aui-pair: done")):
            raise ValueError("window cleanup mismatch")


def check_images(output, log, aurora):
    # Keep the framebuffer matrix's independent device checks in this run too.
    d2 = aurora.ppm_read(output / "qmp-shot.ppm")
    bad = aurora.check_fb_pattern(log, d2) + aurora.check_display_submit(log, d2)
    bad += aurora.check_display_d4(aurora.ppm_read(output / "qmp-shot-d4.ppm"))
    bad += aurora.check_auicalc_anchors(aurora.ppm_read(output / "qmp-shot-aui.ppm"))
    if bad:
        raise ValueError("\n".join(bad))
    return verify(output)


def check_run(output, rc, aurora, *, prelude=None):
    if rc != 0:
        raise ValueError(f"aurora.py run exited {rc}")
    verify_run(output, aurora, prelude=prelude)


def verify_run(output, aurora, *, prelude=None):
    """Check archived serial, runner records and all requested screenshots."""
    log, digest, _, failed = read_run(output)
    if failed:
        raise ValueError(f"failed ktests: {sorted(failed)}")
    check_pair(log)
    earlier = [part.verify(output, log) for part in _preludes(prelude)]
    pixels = check_images(output, log, aurora)
    print(f"189/189 PASS(33) ELF {digest[:12]} pattern/D2/D4/G8 OK")
    for report in earlier:
        print(report)
    print(pixels)


def run(output, *, prelude=None):
    if not Path("tools/aurora.py").is_file():
        raise ValueError("run from the Aurora OS repository root")
    # Isolate the runner's serial file, disks and D2/D4/G8 captures. Neither
    # directory may already exist, even if the caller set AURORA_BUILD.
    build = output.with_name(output.name + "-build")
    output.mkdir(parents=True)
    build.mkdir()
    sys.path.insert(0, str(Path("tools").resolve()))
    import aurora

    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env = dict(os.environ, AURORA_QEMU_QMP=str(port), AURORA_BUILD=str(build))
    command = [sys.executable, "-Bu", "tools/aurora.py", "run", "--features", FEATURES,
               "--accel", "kvm", "--timeout", "180"]
    try:
        # On capture error let the runner finish, including the normal QMP worker.
        with subprocess.Popen(command, env=env) as proc:
            args = (build / "serial.log", output, lambda: proc.poll() is not None,
                    lambda path: aurora.qmp_screendump(port, path))
            for part in _preludes(prelude):
                capture(*args, tag=part.tag, stages=part.stages)
            capture(*args)
    finally:
        for name in FILES:
            if (build / name).is_file():
                shutil.copyfile(build / name, output / name)
    check_run(output, proc.returncode, aurora, prelude=prelude)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new directory for screenshots and logs")
    try:
        run(parser.parse_args().output.resolve())
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
