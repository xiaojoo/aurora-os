"""G4/G6 scanout witness. Hold the initial and final frames for capture."""
from __future__ import annotations

import json
import os
import re
import time
from collections.abc import Callable
from pathlib import Path

from aurora import _TRACE_PREFIX_RE, qmp_input_key
from gpu_matrix import GPU_QDEV_ID
from gpu_probe import probe_gpu
from gpu_screenshot import capture_frames


# Keep replayed crash-log excerpts out of the live handshake. Accept bare
# messages as well as the kernel's normal serial::line prefix.
_EVENT = re.compile(
    r"^(?:\[info\] 0x[0-9a-f]{8} )?gpu: ((?:version_1|display_info|frame|scanout|fallback)=[^\r\n]*)\r?$",
    re.MULTILINE,
)
_FRAMES = (("g4-initial", "a"), ("g4", "b"))
STRESS_UPDATES = 10_000
STRESS_EVENTS = ("virtio_gpu_cmd_res_xfer_toh_2d", "virtio_gpu_cmd_res_flush")
_FIRMWARE_FLUSH = re.compile(
    rf"{STRESS_EVENTS[1]} res 0x2, w [0-9]+, h [0-9]+, x [0-9]+, y [0-9]+"
)


def stress_requested(*, skip_transfer: bool = False) -> bool:
    """Only the fixed-length, fully fenced mode has a device-side reference."""
    key = "aurora.gpu-stress"
    options = [arg for arg in os.environ.get("AURORA_EXTRA_CMDLINE", "").split()
               if arg.partition("=")[0] == key]
    if not options:
        return False
    if options != [f"{key}={STRESS_UPDATES}"] or skip_transfer:
        raise ValueError(f"expected one {key}={STRESS_UPDATES} without fault-gpu-skip-transfer")
    return True


def check_stress_trace(trace: str) -> list[str]:
    return check_scanout_trace(trace, stress=True)


def check_scanout_trace(trace: str, *, stress: bool = False, skip_transfer: bool = False) -> list[str]:
    """Check the initial bind and every partial present, including the trace tail."""
    if stress and skip_transfer:
        return ["GPU stress requires transfers"]
    mode = "GPU stress" if stress else "GPU scanout"
    updates = STRESS_UPDATES if stress else 1
    per_frame = 1 if skip_transfer else 2
    xfer, flush = STRESS_EVENTS
    index = 0
    for lineno, raw in enumerate(trace.splitlines(), 1):
        if not raw:
            continue
        line = _TRACE_PREFIX_RE.sub("", raw, count=1)
        # OVMF may paint on resource 2 before the kernel takes over resource 1.
        if index == 0 and (line == f"{xfer} res 0x2" or _FIRMWARE_FLUSH.fullmatch(line)):
            continue
        # The scanout run enables only these two events. Skipping an unparsed
        # record could hide a truncated extra transfer after the last flush.
        frame = index // per_frame
        if frame > updates:
            return [f"{mode}: extra event after update {updates}, line {lineno}: {raw}"]
        expected = f"{xfer} res 0x1"
        if skip_transfer or index % 2:
            # Only FLUSH reports geometry. The fault variant omits both XFERs.
            if frame == 0:
                w, h, x, y = 1280, 800, 0, 0
            elif stress and frame % 2:
                w, h, x, y = 16, 16, 1001 + (frame // 2) % 17, 701
            else:
                w, h, x, y = 32, 32, 1001, 701
            expected = f"{flush} res 0x1, w {w}, h {h}, x {x}, y {y}"
        if line != expected:
            return [f"{mode} frame {frame}: expected {expected}, got line {lineno}: {raw}"]
        index += 1
    total = per_frame * (updates + 1)
    if index != total:
        return [f"{mode}: expected {total} transfer/flush events, got {index}"]
    return []


def check_scanout_log(log: str, *, skip_transfer: bool = False) -> list[str]:
    """Require one complete ordered transaction, including both release keys."""
    expected = [
        r"version_1=true controlq=ready cursorq=true scanouts=(?:[1-9]|1[0-6])",
        r"display_info=ok scanout=0 enabled=true preferred=[1-9]\d*x[1-9]\d*",
    ]
    for index in (1, 2):
        expected.extend((
            rf"frame={index} ready fence=([1-9]\d{{0,19}}) skip_transfer={str(skip_transfer).lower()}",
            f"frame={index} release=key",
        ))
    expected.append("scanout=ok cycles=1000 stale=true reclaimed=true")
    events = _EVENT.findall(log)
    if len(events) != len(expected):
        return [f"GPU serial: expected {len(expected)} events, got {len(events)}: {events[:8]}"]
    fences = []
    for actual, pattern in zip(events, expected):
        match = re.fullmatch(pattern, actual)
        if not match:
            return [f"GPU serial: expected {pattern!r}, got {actual!r}"]
        if match.lastindex:
            fences.append(int(match[1]))
    try:
        updates = STRESS_UPDATES if stress_requested(skip_transfer=skip_transfer) else 1
    except ValueError as exc:
        return [f"GPU serial: {exc}"]
    # After binding, each update has only TRANSFER (unless skipped) and FLUSH.
    delta = updates * (1 if skip_transfer else 2)
    if fences[1] >= 1 << 64 or fences[1] - fences[0] != delta:
        return [f"GPU serial: unexpected frame fences {fences}, expected delta {delta}"]
    return []


def capture_adapter(port: int, serial_path: Path, output_dir: Path, gpu: str,
                    timeout: float, stopped: Callable[[], bool]) -> list[str]:
    """G0. Wait for firmware to assign the BARs before querying QMP."""
    deadline = time.monotonic() + timeout
    try:
        while not stopped() and time.monotonic() < deadline:
            if serial_path.exists() and b"boot-ok:" in serial_path.read_bytes():
                break
            time.sleep(0.025)
        else:
            return ["GPU probe: no live kernel boot marker"]
        report = probe_gpu(port, gpu)
        output_dir.mkdir(parents=True, exist_ok=True)
        (output_dir / "manifest.json").write_text(
            json.dumps({"gpu": gpu, "pci": report}, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        return report["errors"]
    except OSError as exc:
        return [f"GPU probe failed: {exc}"]


def capture_scanout(port: int, serial_path: Path, output_dir: Path, gpu: str,
                    timeout: float, stopped: Callable[[], bool]) -> list[str]:
    """Called by the QMP worker. Save PCI and frame evidence from this boot only."""
    deadline = time.monotonic() + timeout
    errors: list[str] = []
    frames = {}
    report = {"gpu": gpu, "device": GPU_QDEV_ID, "head": 0, "frames": frames, "errors": errors}
    try:
        output_dir.mkdir(parents=True, exist_ok=True)
        for index, (pattern, key) in enumerate(_FRAMES, 1):
            anchor = f"frame={index} ready fence="
            while not stopped() and time.monotonic() < deadline:
                log = serial_path.read_text(encoding="utf-8", errors="replace") if serial_path.exists() else ""
                if anchor in log:
                    # Don't race a partially written serial line: the fault
                    # flag at the end is part of the capture contract.
                    ready = next((event for event in _EVENT.findall(log)
                                  if event.startswith(anchor) and
                                  event.endswith((" skip_transfer=true", " skip_transfer=false"))), None)
                    if ready is not None:
                        break
                time.sleep(0.025)
            else:
                errors.append(f"{pattern}: no live GPU serial anchor {anchor!r}")
                break

            if index == 1:
                pci = probe_gpu(port, gpu)
                report["pci"] = pci
                errors.extend(pci["errors"])
            # Never replace the first PPM with a later state. Even a pixel
            # mismatch must release the guest so it can retire the resource.
            frame = capture_frames(port, output_dir / pattern, 1, 0, pattern=pattern, head=0)
            frames[pattern] = frame
            errors.extend(f"{pattern}: {error}" for error in frame["errors"])
            if ready.endswith(" skip_transfer=true") and not frame["errors"]:
                errors.append(f"{pattern}: negative control unexpectedly matched the reference")
            for down in (True, False):
                error = qmp_input_key(port, [key], down)
                if error:
                    errors.append(f"{pattern}: key {key} down={down}: {error}")
        (output_dir / "manifest.json").write_text(
            json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    except (OSError, ValueError) as exc:
        errors.append(f"GPU capture failed: {exc}")
    return errors
