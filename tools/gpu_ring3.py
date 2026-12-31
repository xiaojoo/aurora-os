"""G5. Observe kernel D2 and Ring 3 auicalc on one persistent scanout."""
from __future__ import annotations

import json
import re
import time
from collections.abc import Callable
from pathlib import Path

from aurora import ktest_named, ktest_row, ppm_read, qmp_input_key, qmp_screendump
from gpu_matrix import GPU_QDEV_ID
from gpu_probe import probe_gpu


# Ignore crash-log excerpts and incomplete lines in a growing serial file.
_INFO = re.compile(
    r"^(?:\[info\] 0x[0-9a-f]{8} )?((?:display-output|gpu|fb|disp-live|auicalc): [^\r\n]+)\r?\n",
    re.MULTILINE,
)
_D2 = "fb: D2 绿块就绪（宿主机截图后注入放行）"
_W14 = r"auicalc: y2_red_kernel=\d+"
_SHOTS = {"d2": (_D2, "a", "fb: D2 放行"), "auicalc": (_W14, "b", "auicalc: W14 release=")}


def _mode(lines: list[str], gpu: str) -> tuple[int, int]:
    ready = [s for s in lines if s.startswith("display-output: ") and " ready " in s]
    backend = "framebuffer" if gpu == "std-vga" else "virtio-gpu"
    match = len(ready) == 1 and re.fullmatch(
        rf"display-output: {backend} ready ([1-9]\d*)x([1-9]\d*)", ready[0])
    if not match:
        raise ValueError(f"expected one {backend} output, got {ready}")
    width, height = map(int, match.groups())
    if width < 240 or height < 320 or (gpu != "std-vga" and (width, height) != (1280, 800)):
        raise ValueError(f"unexpected {backend} mode {width}x{height}")
    return width, height


def check_ring3_log(log: str, gpu: str) -> list[str]:
    """Require both live transactions. The linker may order the two tests either way."""
    lines = _INFO.findall(log)
    try:
        width, height = _mode(lines, gpu)
    except ValueError as exc:
        return [str(exc)]
    errors = ktest_row(log, "t_display_submit_live") + ktest_row(log, "t_auicalc_executes")
    if ktest_named(log, "t_gpu_scanout") or any(s.startswith(("gpu: frame=", "gpu: scanout=")) for s in lines):
        errors.append("standalone scanout test touched the persistent display")
    # A second device handshake would invalidate the shared-resource claim.
    init = [s for s in lines if s.startswith(("gpu: version_1=", "gpu: display_info=", "display-output: "))]
    expected = [] if gpu == "std-vga" else [
        r"gpu: version_1=true controlq=ready cursorq=true scanouts=(?:[1-9]|1[0-6])",
        r"gpu: display_info=ok scanout=0 enabled=true preferred=[1-9]\d*x[1-9]\d*",
    ]
    expected.append(r"display-output: \S+ ready \d+x\d+")
    if len(init) != len(expected) or any(not re.fullmatch(p, s) for p, s in zip(expected, init)):
        errors.append(f"unexpected GPU initialization: {init}")
    d2 = [s for s in lines if s.startswith(("fb: D2 ", "disp-live: D1"))]
    if (len(d2) != 3 or d2[0] != _D2
            or not re.fullmatch(r"fb: D2 放行 方式=key 周期=\d+ 排空=\d+", d2[1])
            or d2[2] != "disp-live: D1未持有拒=true ACQUIRE=true D2填色present=true(搬16384B) "
                        "D6小于整帧1/10=true D3闸关=true D4归还后开=true ⇒ true"):
        errors.append(f"invalid D2 ownership, upload or release: {d2}")
    calc = [s for s in lines if s.startswith(("auicalc: y2_red_kernel=", "auicalc: W14 release=", "auicalc: info_ret="))]
    if (len(calc) != 3 or not re.fullmatch(_W14, calc[0]) or calc[1] != "auicalc: W14 release=key"
            or not re.fullmatch(
                rf"auicalc: info_ret=32 screen={width}x{height} surface=[1-9]\d* early=-4 acq=0 present=307200 "
                r"va=0x[1-9a-f][0-9a-f]* pxA=0xff202020 pxB=0xff202020 prog=\d+ done=0x1", calc[2])):
        errors.append(f"invalid Ring 3 geometry, permissions or PRESENT receipt: {calc}")
    return errors


def _verify(name: str, path: Path, mode: tuple[int, int]) -> None:
    ppm = ppm_read(path)
    if isinstance(ppm, str):
        raise ValueError(ppm)
    width, height, pixels = ppm
    if (width, height) != mode:
        raise ValueError(f"expected {mode}, got {width}x{height}")

    def row(y: int, n: int) -> bytes:
        start = 3 * width * y
        return pixels[start:start + 3 * n]

    if name == "d2":
        green = b"\x00\xff\x00"
        for y in range(64):
            if row(y, 64) != green * 64 or row(y, 65)[-3:] == green:
                raise ValueError(f"expected 64px green D2 block on row {y}")
        below = row(64, 64)
        if any(below[i:i + 3] == green for i in range(0, len(below), 3)):
            raise ValueError("D2 block extends below row 63")
        return

    errors = check_auicalc_surface(width, height, pixels)
    if errors:
        raise ValueError(errors[0])


def check_auicalc_surface(width: int, height: int, pixels: bytes) -> list[str]:
    """Check the same W14 surface on the framebuffer and VirtIO scanouts."""
    if width < 240 or height < 320 or len(pixels) != width * height * 3:
        return [f"invalid auicalc RGB frame: {width}x{height} bytes={len(pixels)}"]

    # ADR-667. The compositor reads the calculator layer before writing
    # each span. The moved red window straddles the display and keypad.
    gray, blue, key = b"\x20\x20\x20", b"\x10\x30\x60", b"\x40\x40\x40"
    # Visible rows of the initial '0' at (16, 26), mirrored about row 30.
    # Each value is one gray channel after the straight-ARGB round trip.
    # Zero coverage leaves the blue display visible.
    digit = (
        (0, 15, 164, 209, 179, 45, 0, 0),
        (0, 164, 194, 15, 149, 194, 0, 0),
        (15, 209, 133, 0, 75, 224, 60, 0),
        (45, 224, 105, 0, 60, 224, 90, 0),
        (60, 224, 105, 179, 90, 224, 105, 0),
    )
    # Five 28px IME candidates. Compare their first scanline, above the
    # glyphs, and the unobscured right margin down to the last row.
    line, plain = b"\x44\x44\x44", b"\x2a\x2a\x2a"
    bar = blue * 27 + line + (plain * 27 + line) * 3 + plain * 28
    for y in range(320):
        expected = bytearray(gray * 240)
        if 8 <= y < 56:
            expected[8 * 3:232 * 3] = blue * 224
            if 26 <= y <= 34:
                mask = digit[4 - abs(y - 30)]
                expected[16 * 3:24 * 3] = b"".join(bytes([v]) * 3 if v else blue for v in mask)
        elif 56 <= y < 248:
            expected[8 * 3:200 * 3] = key * 192
        elif y == 292:
            expected[:140 * 3] = bar
        if 28 <= y < 60:
            expected[28 * 3:60 * 3] = b"\xff\x00\x00" * 32

        start = y * width * 3
        row = pixels[start:start + 240 * 3]
        first = 140 * 3 if y > 292 else 0
        if row[first:] != expected[first:]:
            x = next(i for i in range(first, len(row)) if row[i] != expected[i]) // 3
            rgb = slice(3 * x, 3 * x + 3)
            return [f"auicalc W14 pixel ({x},{y})=#{row[rgb].hex()}, expected #{expected[rgb].hex()}"]
    return []


def capture_ring3(port: int, serial_path: Path, output_dir: Path, gpu: str,
                  timeout: float, stopped: Callable[[], bool]) -> list[str]:
    """Capture each unique anchor before sending its own release key."""
    deadline = time.monotonic() + timeout
    errors: list[str] = []
    frames = {}
    report = {"gpu": gpu, "device": GPU_QDEV_ID, "head": 0, "frames": frames, "errors": errors}
    try:
        output_dir.mkdir(parents=True, exist_ok=True)
        pending = dict(_SHOTS)
        while pending and not stopped() and time.monotonic() < deadline:
            log = serial_path.read_text(encoding="utf-8", errors="replace") if serial_path.exists() else ""
            lines = _INFO.findall(log)
            hit = next((name for line in lines for name, (anchor, _, _) in pending.items()
                        if re.fullmatch(anchor, line)), None)
            if not hit:
                time.sleep(0.025)
                continue
            _, key, released = pending.pop(hit)
            if any(line.startswith(released) for line in lines):
                errors.append(f"{hit}: guest already released before screenshot")
                continue
            if "pci" not in report:
                pci = probe_gpu(port, gpu)
                report["pci"] = pci
                errors.extend(pci["errors"])
            path = output_dir / f"{hit}.ppm"
            try:
                mode = _mode(lines, gpu)
                previous = path.stat().st_mtime_ns if path.exists() else None
                error = qmp_screendump(port, path, device=GPU_QDEV_ID, head=0)
                if error:
                    raise ValueError(error)
                if not path.is_file() or path.stat().st_mtime_ns == previous:
                    raise ValueError("QMP did not write a fresh screenshot")
                frames[hit] = {"file": path.name, "mode": mode}
                _verify(hit, path, mode)
            except (OSError, ValueError) as exc:
                errors.append(f"{hit}: {exc}")
            # Keep collecting evidence and let the guest clean up even on a
            # pixel mismatch. check_ring3_log also requires the guest receipt.
            for down in (True, False):
                error = qmp_input_key(port, [key], down)
                if error:
                    errors.append(f"{hit}: key {key} down={down}: {error}")
        if pending:
            errors.append(f"no live screenshot anchor for {', '.join(pending)}")
        (output_dir / "manifest.json").write_text(
            json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    except (OSError, ValueError) as exc:
        errors.append(f"GPU Ring 3 capture failed: {exc}")
    return errors
