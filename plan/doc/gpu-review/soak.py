"""Run the instrumented gpu-async desktop through aurora.py, Linux/KVM only.

Use a fresh AURORA_BUILD directory for each run. Interrupting the test or
using --smoke cannot produce a valid ten-thousand-frame audit.
"""
import argparse
import json
import os
from pathlib import Path
import re
import sys
import time

sys.path.insert(0, str(Path.cwd() / "tools"))
import aurora
import gpu_desktop as desktop


CENTRE = (640, 400)
DOCS, DOWNLOADS = (222, 168), (222, 203)
WARM = 200
COUNT = 10_000
SAMPLE = re.compile(rb"^\[info\] 0x[0-9a-f]{8} desktop-soak: (\d+) ")


def memory(pid):
    # smaps_rollup avoids the less accurate async counters in /proc/PID/status.
    path = Path(f"/proc/{pid}/smaps_rollup")
    info = {k: int(v) for k, v in re.findall(r"^(Rss|Pss|Private_Clean|Private_Dirty):\s+(\d+) kB$",
                                             path.read_text(), re.M)}
    return info["Rss"], info["Pss"], info["Private_Clean"] + info["Private_Dirty"]


def interact(port, serial, directory, board, timeout, stopped, trace_path, smoke, *, contrast=False, reuse=False):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline and not stopped():
        if serial.exists():
            log = serial.read_text(errors="replace")
            if desktop.desktop_mode(log, board) == (1280, 800):
                break
        time.sleep(.025)
    else:
        raise ValueError("missing live 1280x800 desktop")
    # The capture thread can start before QEMU creates its pidfile.
    pid = int((aurora.BUILD / "soak.pid").read_text())
    directory.mkdir()
    packet = 4 if desktop._MOUSE.search(log)[2] in ("03", "04") else 3
    receipts = desktop.InputReceipts(trace_path, packet, True, deadline, stopped)
    receipts.start(CENTRE)
    desktop._move(port, CENTRE, DOCS, receipts)
    here = DOCS
    warm, count, stride = (10, 60, 10) if smoke else (WARM, COUNT, 100)
    if contrast:
        from contrast import START, END, MOVES
        warm, count = START, END - START
    elif reuse:
        MOVES = WARM + COUNT + 20
    n = moves = next_mark = 0
    start = time.monotonic_ns()
    shots = iter([warm // 2, warm + count // 2, warm + count])
    next_shot = next(shots)
    with serial.open("rb") as stream, (directory / "host.csv").open("w", buffering=1) as out:
        out.write("frame,elapsed_ns,moves,rss_kib,pss_kib,private_kib\n")

        def read_count():
            nonlocal n
            while True:
                pos = stream.tell()
                line = stream.readline()
                if not line.endswith(b"\n"):
                    stream.seek(pos)
                    return
                if match := SAMPLE.match(line):
                    if int(match[1]) != n + 1:
                        raise ValueError(f"lost guest sample after {n}")
                    n += 1

        def move(session):
            nonlocal here, moves
            there = DOWNLOADS if here == DOCS else DOCS
            dy = there[1] - here[1]
            event = {"type": "rel", "data": {"axis": "y", "value": dy}}
            receipts.send(session, {"execute": "input-send-event", "id": f"hover-{moves}",
                                    "arguments": {"events": [event]}},
                          buttons=0, delta=(0, dy), target=there, expect="move")
            here = there
            moves += 1
            receipts.history.clear()

        session = aurora.QmpSession(port)
        try:
            while n < warm + count:
                if stopped() or time.monotonic() >= deadline or moves > (warm + count) * 2:
                    raise ValueError(f"no progress at {n} flips, {moves} moves")
                move(session)
                read_count()
                if n >= next_mark:
                    elapsed = time.monotonic_ns() - start
                    rss, pss, private = memory(pid)
                    out.write(f"{n},{elapsed},{moves},{rss},{pss},{private}\n")
                    if next_mark % (stride * 10) == 0 or n >= warm + count:
                        print(f"soak {board} n={n} moves={moves} rss={rss} KiB", flush=True)
                    next_mark += stride
                if n >= next_shot:
                    # Hold the pointer for two visible states. The following
                    # baseline, middle and final images also catch a frozen UI.
                    for _ in range(2):
                        session.close()
                        time.sleep(.10)
                        name = "documents" if here == DOCS else "downloads"
                        desktop._screenshot(port, directory / f"{next_shot}-{name}.ppm", (1280, 800))
                        session = aurora.QmpSession(port)
                        move(session)
                    next_shot = next(shots, sys.maxsize)
            if contrast or reuse:
                # Timer redraws during screenshots need not align with a mouse
                # packet. Finish the identical input tape outside the window.
                if moves > MOVES:
                    raise ValueError("hover tape exhausted")
                while moves < MOVES:
                    move(session)
        finally:
            session.close()
    desktop._move(port, here, CENTRE, receipts)
    print(f"soak end at {n}, {moves} acknowledged hover moves", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("board", choices=["virtio-vga", "virtio-gpu-pci"])
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--smoke", action="store_true")
    mode.add_argument("--contrast", action="store_true")
    mode.add_argument("--reuse", action="store_true", help="10,000 intervals with full DMA trace")
    mode.add_argument("--root-trial", action="store_true", help="wait for the isolated root fault sequence")
    args = parser.parse_args()
    traced = args.contrast or args.reuse or args.root_trial
    if (not os.environ.get("AURORA_BUILD") or not aurora.BUILD.is_absolute()
            or any(aurora.BUILD.iterdir()) or any(c.isspace() for c in str(aurora.BUILD))):
        sys.exit("Use a fresh, empty absolute AURORA_BUILD without spaces")
    original = desktop.capture_desktop

    def capture(port, serial, directory, gpu, timeout, stopped, *, trace_path, cursor_oom):
        try:
            if args.root_trial:
                deadline = time.monotonic() + min(timeout, 90)
                while time.monotonic() < deadline and not stopped():
                    if serial.exists() and b"root-trial: end 7 " in serial.read_bytes():
                        break
                    time.sleep(.05)
                else:
                    raise ValueError("root fault sequence did not finish")
            else:
                interact(port, serial, directory.parent / "soak", gpu, timeout, stopped,
                         trace_path, args.smoke, contrast=args.contrast, reuse=args.reuse)
            # Return to the original cursor position, then require the usual
            # menu, Esc, drag, launcher, calculator, settings and monitor checks.
            return original(port, serial, directory, gpu, timeout, stopped,
                            trace_path=trace_path, cursor_oom=cursor_oom)
        except Exception as exc:
            return [f"desktop soak failed: {exc!r}"]

    if traced:
        import gpu_flip
        from contrast import gpu_trace
        original_check = gpu_flip.check_flip_trace
        gpu_flip.check_flip_trace = lambda trace, **kw: original_check(gpu_trace(trace), **kw)
    desktop.capture_desktop = capture
    try:
        verdict, rc, detail = aurora.do_run(["gpu-async"], 120 if args.smoke or args.root_trial else 3000, accel="kvm",
                                       trace_events="dma_blk_io" if traced else None,
                                       gpu=args.board, extra=f"-pidfile {aurora.BUILD}/soak.pid")
    finally:
        desktop.capture_desktop = original
        if traced:
            gpu_flip.check_flip_trace = original_check
    result = dict(board=args.board, verdict=verdict, rc=rc, smoke=args.smoke)
    if traced:
        result["contrast" if args.contrast else "reuse" if args.reuse else "root_trial"] = True
        trace = aurora.BUILD / "run-001-trace.log"
        if trace.is_file():
            (aurora.BUILD / "display.log").write_text(gpu_trace(trace.read_text(encoding="ascii")),
                                                      encoding="ascii")
        elif verdict in aurora.NO_PREP_RC:
            print(detail, file=sys.stderr)
        else:
            sys.exit(f"{verdict}: missing {trace.name}")
    (aurora.BUILD / "soak-run.json").write_text(json.dumps(result) + "\n")
    print(result)
    if verdict != "DESKTOP-OK" or rc != 0:
        sys.exit(1)


if __name__ == "__main__":
    main()
