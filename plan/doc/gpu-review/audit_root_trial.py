"""Replay a KVM root-volume fault trial against both guest serial and QEMU DMA."""
import argparse
import json
from pathlib import Path
import re
import sys

from audit_contrast import BOARDS, check_boot
from audit_desktop import check_input, check_trace as check_display_trace
from audit_soak import AHCI, SERIAL, check_identity, read, require, serial_check
from contrast import gpu_trace
from contrast_dma import _DMA
from soak_io import snapshot
from soak_pixels import check_desktop


# (role, success) in issue order, followed by the three snapshot bits.
# Role 3 observes a fault *after* the successful performance probe.
TRIALS = (
    (((0, 1), (1, 1), (2, 1)), (1, 1, 1)),
    (((0, 1),),                (1, 1, 1)),
    (((0, 0), (1, 1), (2, 1)), (0, 1, 1)),
    (((0, 0), (1, 0), (2, 1)), (0, 0, 1)),
    (((0, 0), (1, 1), (2, 0)), (0, 1, 0)),
    (((0, 1), (3, 0)),         (1, 1, 1)),
    (((0, 0), (1, 0), (2, 0)), (0, 0, 0)),
    (((0, 1),),                (1, 1, 1)),
)
ROOT = tuple(io for io in snapshot(True) if io[0] == "5")
MOUNT = tuple(io for io in snapshot(True) if io[0] == "4")
MARK = "root-trial:"
PREFIX = re.compile(r"\[info\] 0x[0-9a-f]{8} root-trial: (.*)")


def trial_span(log):
    lines = log.splitlines()
    marks = [i for i, line in enumerate(lines) if MARK in line]
    require(marks, "missing root trial")
    return lines[marks[0]:marks[-1] + 1]


def check_serial(lines):
    """Check probes at their actual call boundaries. Retain gap I/O for DMA alignment."""
    commands, ticks = [], []
    pending = []
    active = False
    first = None
    for i, line in enumerate(lines):
        seq = SERIAL.match(line)
        require(seq, f"unframed serial line at trial offset {i}")
        n = int(seq[1], 16)
        if first is None:
            first = n
        require(n == first + i, f"serial gap at trial offset {i}")
        if m := AHCI.fullmatch(line):
            cmd = (m[1], int(m[2], 16), m[3] == "35")
            commands.append(cmd)
            if active:
                pending.append(cmd)
            continue
        require("ahci: 取证" not in line, f"malformed AHCI at {n}")
        if MARK not in line:
            continue
        t = len(ticks)
        marker = PREFIX.fullmatch(line)
        require(marker and t < len(TRIALS), f"unexpected trial marker at {n}")
        event = marker[1]
        probes, bits = TRIALS[t]
        if not active:
            begin = re.fullmatch(rf"begin {t} ([0-9]+)", event)
            require(begin, f"expected begin {t}")
            sec = int(begin[1])
            require(sec > ticks[-1]["sec"] if t else sec == 0, f"tick {t}: wrong second")
            active, index, start = True, 0, len(commands)
        elif index < len(probes):
            role, ok = probes[index]
            require(event == f"probe {role} {ok}", f"tick {t}: expected probe {role} {ok}")
            require(tuple(pending) == (ROOT if ok else ROOT[:1]),
                    f"tick {t}: wrong root I/O for role {role}")
            pending.clear()
            index += 1
        else:
            p, s, b = bits
            require(event == f"end {t} {p} {s} {b}", f"tick {t}: wrong snapshot bits")
            require(tuple(pending) == MOUNT, f"tick {t}: wrong writable mount I/O")
            pending.clear()
            ticks.append(dict(tick=t, sec=sec, probes=probes, bits=bits,
                              root_reads=len(commands) - start - len(MOUNT)))
            active = False
    require(len(ticks) == len(TRIALS) and not active, "incomplete root trial")
    return commands, ticks


def check_trace(trace, commands):
    dma = []
    for line in trace.splitlines():
        if line.startswith("dma_blk_io"):
            entry = _DMA.fullmatch(line)
            require(entry, "malformed DMA event")
            dma.append((entry[1], int(entry[2]), entry[3] == "1"))
    # The first tick reads three complete root trees followed by one writable
    # mount. Match this exact signature once, without assuming boot I/O counts.
    signature = [(sector * 512, write) for _, sector, write in snapshot(False)]
    offsets = [(offset, write) for _, offset, write in dma]
    starts = [i for i, item in enumerate(offsets)
              if item == signature[0] and offsets[i:i + len(signature)] == signature]
    require(len(starts) == 1, f"expected one initial DMA sequence, found {len(starts)}")
    start, = starts
    require(start + len(commands) <= len(dma), "truncated trial DMA")
    devices = {"5": dma[start][0], "4": dma[start + len(signature) - 1][0]}
    require(devices["4"] != devices["5"], "DMA backend alias")
    for i, (port, sector, write) in enumerate(commands):
        require(port in devices and dma[start + i] == (devices[port], sector * 512, write),
                f"DMA mismatch at trial command {i + 1}")
    return len(commands)


def audit(root):
    board = root.name
    require(board in BOARDS, "expected a virtio-vga or virtio-gpu-pci directory")
    elf, cli = check_identity(root, board, mode="root_trial")
    check_boot(root, elf, trial=True)
    log = read(root / "serial.log")
    require(log == read(root / "run-001.log"), "archived and raw serial differ")
    serial_check(log, board, "flip", False)
    lines = trial_span(log)
    commands, ticks = check_serial(lines)
    trace = read(root / "run-001-trace.log")
    count = check_trace(trace, commands)

    # Both boards issue the same block requests. Bind them to this run's
    # display events, PCI identity and the eight-shot route after recovery.
    display = gpu_trace(trace)
    require(display == read(root / "display.log"), "display trace differs from combined trace")
    report, _ = check_desktop(root, board)
    check_input(display, report["input"], board, "flip")
    detail = check_display_trace(display, "flip", report)
    require(re.findall(r"^    GPU 扫描输出: (.+)$", cli, re.M) == [f"{detail} spare_oom=False"],
            "GPU counters differ from CLI")
    return dict(board=board, elf=elf, ticks=ticks, dma_including_gaps=count,
                root_reads=sum(t["root_reads"] for t in ticks),
                mount_reads=len(ticks) * len(MOUNT))


def audit_pair(root):
    runs = [audit(root / board) for board in BOARDS]
    require(runs[0]["elf"] == runs[1]["elf"], "different root trial kernels")
    return runs


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path, help="trial directory or one board under it")
    root = parser.parse_args().run
    try:
        print(json.dumps(audit(root) if root.name in BOARDS else audit_pair(root), indent=2))
    except (OSError, ValueError, KeyError, IndexError, TypeError) as error:
        sys.exit(f"Root trial audit failed: {error}")
