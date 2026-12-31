"""P2. Drive two Ring 3 painters one PS/2 event and completed frame at a time."""
from __future__ import annotations

import json
import re
import time
from collections.abc import Callable
from functools import lru_cache
from pathlib import Path
from typing import NamedTuple

from aurora import _TRACE_PREFIX_RE, qmp_input_key
from gpu_desktop import InputReceipts, _FALLBACK, _KEYCODE, _MOUSE, _buttons, _move, _screenshot
from gpu_flip import _ATTACH, _BIND, _CREATE, _FLUSH, _FULL, _XFER
from gpu_matrix import GPU_QDEV_ID
from gpu_probe import probe_gpu


class Step(NamedTuple):
    event: str
    dx: int
    dy: int
    hit: int
    route: int
    focus: int
    grab: int
    a: int
    b: int

    def point(self, mode):
        return mode[0] // 2 + self.dx, mode[1] // 2 + self.dy


# At drag the pointer enters B before A moves. Keyboard events use focus even
# when there is no grab. A=3 exercises re-use of A's first buffer.
STEPS = (
    Step("ready",   0,    0, 2, 0, 2, 0, 1, 1),
    Step("move",   40,  -75, 2, 2, 2, 0, 1, 1),
    Step("move",   40, -150, 1, 1, 2, 0, 1, 1),
    Step("down",   40, -150, 1, 1, 1, 1, 1, 1),
    Step("drag",  135,  -90, 2, 1, 1, 1, 1, 1),
    Step("up",    135,  -90, 1, 1, 1, 0, 1, 1),
    Step("paint", 135,  -90, 1, 1, 1, 0, 2, 1),
    Step("paint", 135,  -90, 1, 1, 1, 0, 3, 1),
    Step("close", 135,  -90, 1, 1, 2, 0, 0, 1),
    Step("paint", 135,  -90, 2, 2, 2, 0, 0, 2),
    Step("close", 135,  -90, 2, 2, 0, 0, 0, 0),
)
_PREFIX = r"^(?:\[info\] 0x[0-9a-f]{8} )?"
_OUTPUT = re.compile(_PREFIX + r"display-output: (\S+) ready (\d+x\d+)\r?\n", re.M)
_ROW = re.compile(_PREFIX + r"aui-input: ([^\r\n]*)\r?\n", re.M)
_FAILED = re.compile(r"^\[(?:fatal|panic|exit)\]|双窗交互退出|display-output: GPU command failed", re.M)


def _expected(mode, async_flips):
    for i, step in enumerate(STEPS, 1):
        x, y = step.point(mode)
        yield f"accepted={i} pending={int(async_flips and i > 1)}"
        yield (f"frame={i} event={step.event} x={x} y={y} hit={step.hit} route={step.route} "
               f"focus={step.focus} grab={step.grab} A={step.a} B={step.b}")
    yield "done Job=0 service=0 owner=none"


def _progress(log, gpu, async_flips, count):
    """Only consume complete live records. Each injection permits exactly one more frame."""
    if _FAILED.search(log):
        raise ValueError("kernel or display failure during pair interaction")
    rows = list(_ROW.finditer(log))
    if not rows:
        return None
    outputs = list(_OUTPUT.finditer(log))
    mice = list(_MOUSE.finditer(log))
    fallback = list(_FALLBACK.finditer(log))
    backend = "framebuffer" if gpu == "std-vga" else "virtio-gpu"
    if len(outputs) != 1 or outputs[0][1] != backend:
        raise ValueError(f"expected a single {backend} output")
    display = outputs[0]
    if gpu == "std-vga":
        if (len(fallback) != 1 or fallback[0][1] != "NoScanout, trying framebuffer"
                or fallback[0].start() >= display.start() or async_flips):
            raise ValueError("expected synchronous VGA fallback after NoScanout")
    elif fallback or display[2] != "1280x800":
        raise ValueError("unexpected VirtIO fallback or geometry")
    if (len(mice) != 1 or mice[0][1] != display[2] or mice[0][2] not in ("00", "03", "04")
            or not display.start() < mice[0].start() < rows[0].start()):
        raise ValueError("PS/2 mouse initialization missing or inconsistent")
    mode = tuple(map(int, display[2].split("x")))
    if mode[0] < 520 or mode[1] < 500:
        raise ValueError(f"pair interaction cannot fit {mode}")
    if len(rows) > count:
        raise ValueError(f"unsolicited record {rows[count][1]}")
    for row, want in zip(rows, _expected(mode, async_flips)):
        if row[1] != want:
            raise ValueError(f"expected {want}, got {row[1]}")
    return mode if len(rows) == count else None


def check_pair_log(log: str, gpu: str, *, async_flips: bool) -> list[str]:
    try:
        if _progress(log, gpu, async_flips, 2 * len(STEPS) + 1) is None:
            return ["incomplete pair interaction or missing cleanup"]
    except ValueError as exc:
        return [str(exc)]
    return []


@lru_cache(maxsize=4)
def _title(handle: int, focused: bool) -> list[bytes]:
    """Decode the 4-bit glyph asset directly into independent RGB title rows."""
    font = (Path(__file__).resolve().parents[1] / "kernel/assets/font8x16_ui.bin").read_bytes()
    if len(font) != 95 * 16 * 4:
        raise ValueError("unexpected ASCII glyph asset size")
    bg = bytes.fromhex("394e62" if focused else "273744")
    rows = [bg * 240] * 28
    if focused:
        rows[26:] = [bytes.fromhex("70e0d5") * 240] * 2
    label = f"{'AB'[handle - 1]}   /   Canvas 0{handle}"
    for y in range(16):
        coverage = ""
        for char in label:
            offset = (ord(char) - 32) * 64 + y * 4
            coverage += font[offset:offset+4][::-1].hex()
        text = bytes(c + (255 - c) * int(a, 16) // 15 for a in coverage for c in bg)
        rows[6 + y] = bg * 12 + text + bg * (228 - len(coverage))
    return rows


# Row offsets and colours of the 14x20 software pointer. It overlays every
# other layer. A wrong hotspot, stale tail or old pointer cannot be masked.
_EDGE = bytes.fromhex("0a111a")
_WHITE = b"\xff\xff\xff"
_ARROW = ([(0, _EDGE)] + [(0, _EDGE + _WHITE * n + _EDGE) for n in range(12)]
          + [(0, _EDGE + _WHITE * 8 + _EDGE * 5)]
          + [(x, _EDGE + _WHITE * 2 + _EDGE) for x in (5, 5, 6, 6, 7)] + [(7, _EDGE * 4)])


def _pixels(pixels: bytes, mode, number: int) -> int:
    """Repaint independent RGB rows, including the old footprint and all exposed background."""
    width, height = mode
    step = STEPS[number - 1]
    px, py = step.point(mode)
    ax, ay = (-180, -170) if number < 5 else (-85, -110)
    a = (1, ax, ay, step.a, "ce343a" if step.a % 2 else "eebe42")
    b = (2, -60, -140, step.b, "113fd7" if step.b % 2 else "11954a")
    layers = (a, b) if number < 4 else (b, a)
    if len(pixels) != width * height * 3:
        raise ValueError("wrong RGB buffer length")
    bg = bytes.fromhex("172330") * width
    checked = 0
    for y in range(80, height):
        got = pixels[y * width * 3:(y + 1) * width * 3]
        row = bytearray(bg)
        for handle, dx, dy, seq, color in layers:
            local = y - (height // 2 + dy)
            if not seq or not 0 <= local < 320:
                continue
            x = width // 2 + dx
            row[x*3:(x+240)*3] = (_title(handle, step.focus == handle)[local]
                                 if local < 28 else bytes.fromhex(color) * 240)
            if local == 127:
                row[(x+101)*3:(x+133)*3] = b"\xff" * 96
        if py <= y < py + len(_ARROW):
            shift, arrow = _ARROW[y - py]
            start = (px + shift) * 3
            row[start:start+len(arrow)] = arrow
        if row != got:
            x = next(i for i, (v, w) in enumerate(zip(row, got)) if v != w) // 3
            raise ValueError(f"frame {number} pixel ({x},{y}) expected #{row[x*3:x*3+3].hex()}, "
                             f"got #{got[x*3:x*3+3].hex()}")
        checked += 1
    return checked


def _batch(trace: bytes, number: int, gpu: str, async_flips: bool) -> int:
    """Trace boundaries are the preceding and current screendumps, not host sleeps."""
    if trace and not trace.endswith(b"\n"):
        raise ValueError("truncated QEMU trace")
    events = [_TRACE_PREFIX_RE.sub("", line, count=1) for line in trace.decode("ascii").splitlines()]
    events = [s for s in events if s.startswith("virtio_gpu_")]
    if gpu == "std-vga":
        if events:
            raise ValueError("VirtIO transfer in fallback mode")
        return 0
    if number == 1:
        # Firmware may use 1 at 640x480 and 2 at 1280x800. Anchor on the
        # kernel's distinct primary allocation, then the synchronous first frame.
        first = _CREATE.format(1)
        flush = "virtio_gpu_cmd_res_flush res 0x1, " + _FULL
        expected = [first, _ATTACH.format(1), _XFER.format(1), _BIND.format(1), flush,
                    _XFER.format(1), flush]
        if async_flips:
            expected.extend([_CREATE.format(3), _ATTACH.format(3)])
        if events.count(first) != 1 or events[events.index(first):] != expected:
            raise ValueError(f"invalid synchronous startup: {events[-10:]}")
        return 1
    resource = 3 if async_flips and number % 2 == 0 else 1
    n = events.count(_XFER.format(resource))
    if async_flips:
        prefix = [_XFER.format(resource)] * n + [_BIND.format(resource)]
        transfers, flushes = events[:n+1], events[n+1:]
    else:
        prefix = [_XFER.format(resource)] * n
        transfers, flushes = events[::2], events[1::2]
    if not 1 <= n <= 16 or transfers != prefix or len(flushes) != n:
        raise ValueError(f"frame {number} invalid batch on resource {resource}: {events}")
    for event in flushes:
        match = _FLUSH.fullmatch(event)
        if not match or int(match[1]) != resource:
            raise ValueError(f"frame {number} wrong FLUSH: {event}")
        w, h, x, y = map(int, match.groups()[1:])
        if not w or not h or x + w > 1280 or y + h > 800:
            raise ValueError(f"frame {number} invalid FLUSH geometry: {event}")
    if async_flips and number == 2 and (n != 1 or not flushes[0].endswith(_FULL)):
        raise ValueError("missing full initial upload on resource 3")
    return n


def _key(port: int, key: str, receipts: InputReceipts) -> None:
    # QEMU emits set-2 bytes. The guest reads one translated byte per edge.
    code = {"spc": 0x29, "x": 0x22, "esc": 0x76}[key]
    keyboard = None
    for down in (True, False):
        offset = receipts.path.stat().st_size
        error = qmp_input_key(port, [key], down)
        if error:
            raise ValueError(error)
        if key == "esc" and not down:
            # Esc makes the guest halt after cleanup, before a break IRQ is guaranteed.
            return
        tag = f"{key}-{'down' if down else 'up'}"
        codes = [code] if down else [0xf0, code]
        seen = False
        for line in receipts._events(offset, tag):
            if line.startswith("input_event_key_qcode "):
                pattern = rf"input_event_key_qcode con -?\d+, key qcode {key}, down {int(down)}"
                if seen or not re.fullmatch(pattern, line):
                    raise ValueError(f"unexpected input for {tag}: {line}")
                seen = True
            elif line.startswith("ps2_put_keycode "):
                item = _KEYCODE.fullmatch(line)
                if (not seen or not item or item[1] == receipts.mouse or keyboard and item[1] != keyboard
                        or not codes or int(item[2], 16) != codes.pop(0)):
                    raise ValueError(f"unexpected PS/2 report for {tag}: {line}")
                keyboard = item[1]
            elif keyboard and line == f"ps2_read_data {keyboard}":
                if not seen or codes:
                    raise ValueError(f"early keyboard read for {tag}")
                receipts.history.append({"event": tag, "reads": 1})
                break


def capture_pair(port: int, serial_path: Path, output_dir: Path, gpu: str, timeout: float,
                 stopped: Callable[[], bool], *, trace_path: Path, async_flips: bool) -> list[str]:
    deadline = time.monotonic() + timeout
    output_dir = output_dir.resolve()
    errors = []
    frames = []
    report = {"gpu": gpu, "device": GPU_QDEV_ID, "head": 0, "async_flips": async_flips,
              "frames": frames, "errors": errors, "trace": trace_path.name}

    def wait(count):
        while not stopped() and time.monotonic() < deadline:
            if serial_path.exists():
                log = serial_path.read_text(encoding="utf-8", errors="replace")
                mode = _progress(log, gpu, async_flips, count)
                if mode:
                    return mode, log
            time.sleep(0.01)
        raise ValueError(f"missing pair receipt {count}")

    try:
        output_dir.mkdir(parents=True, exist_ok=True)
        mode, log = wait(2)
        pci = probe_gpu(port, gpu)
        report.update(mode=mode, pci=pci)
        errors.extend(pci["errors"])
        packet_size = 3 if _MOUSE.search(log)[2] == "00" else 4
        receipts = InputReceipts(trace_path, packet_size, False, deadline, stopped)
        report["input"] = receipts.history
        offset = 0
        for i, step in enumerate(STEPS, 1):
            if step.event in ("move", "drag"):
                _move(port, STEPS[i-2].point(mode), step.point(mode), receipts)
            elif step.event in ("down", "up"):
                _buttons(port, "left", step.event == "down", receipts=receipts)
            elif step.event in ("paint", "close"):
                _key(port, "spc" if step.event == "paint" else "x", receipts)
            wait(2 * i)
            path = output_dir / f"{i:02d}-{step.event}.ppm"
            pixels = _screenshot(port, path, mode)
            with trace_path.open("rb") as stream:
                stream.seek(offset)
                trace = stream.read()
                end = stream.tell()
            frame = {"file": path.name, "trace": [offset, end], "event": step.event}
            frames.append(frame)
            offset = end
            frame["transfers"] = _batch(trace, i, gpu, async_flips)
            frame["rows"] = _pixels(pixels, mode, i)
        _key(port, "esc", receipts)
        wait(2 * len(STEPS) + 1)
    except (OSError, ValueError) as exc:
        errors.append(f"GPU pair capture failed: {exc}")
    try:
        (output_dir / "manifest.json").write_text(
            json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    except OSError as exc:
        errors.append(f"GPU pair manifest failed: {exc}")
    return errors
