"""G5/G6. Cross-check QMP frames, PS/2 delivery and the VirtIO cursor queue."""
from __future__ import annotations

import json
import re
import time
from collections import deque
from collections.abc import Callable
from datetime import datetime, timedelta
from pathlib import Path

from aurora import QmpSession, _TRACE_PREFIX_RE, ppm_read, qmp_input_key, qmp_screendump
from gpu_matrix import GPU_QDEV_ID
from gpu_probe import probe_gpu


# Reject replayed crash excerpts. These are the three live milestones in
# desktop_ui_loop, including the guest's actual fallback mode on standard VGA.
_EVENT = re.compile(
    r"^(?:\[info\] 0x[0-9a-f]{8} )?"
    r"(display-output: \S+ ready \d+x\d+|desktop-ui: AUI 桌面启动 分辨率=\d+x\d+"
    r" 双缓冲=(?:true|false)|desktop-ui: ready\b[^\r\n]*)\r?$", re.MULTILINE)
_FALLBACK = re.compile(
    r"^(?:\[warn\] 0x[0-9a-f]{8} )?display-output: GPU unavailable ([^\r\n]+)\r?$", re.MULTILINE)
_MOUSE = re.compile(
    r"^(?:\[info\] 0x[0-9a-f]{8} )?mouse: 已开 IRQ=12 命令字节=0x[0-9A-F]{2}->0x[0-9A-F]{2}"
    r" 设备ACK=0xFA 屏幕=(\d+x\d+) 设备ID=0x([0-9A-F]{2})\r?$", re.MULTILINE)


def desktop_trace_events(gpu: str, *, cursor_motion: bool = False, idle: bool = False,
                         drag: bool = False) -> list[str]:
    events = ["ps2_mouse_send_packet", "ps2_read_data", "input_event_key_qcode", "ps2_put_keycode"]
    if gpu != "std-vga":
        events.extend(["virtio_gpu_cmd_res_create_2d", "virtio_gpu_cmd_res_back_attach",
                       "virtio_gpu_cmd_res_xfer_toh_2d", "virtio_gpu_update_cursor"])
        if cursor_motion or idle or drag:
            events.append("virtio_gpu_cmd_res_flush")
        if drag:
            events.append("input_event_btn")
        if idle:
            events.extend(["input_event_key_number", "input_event_btn", "input_event_rel",
                           "input_event_abs", "input_event_mtt", "input_event_sync"])
    return events


def desktop_mode(log: str, gpu: str) -> tuple[int, int] | None:
    markers = list(_EVENT.finditer(log))
    events = [m[1] for m in markers]
    if not any(event.startswith("desktop-ui: ready") for event in events):
        return None
    backend = "framebuffer" if gpu == "std-vga" else "virtio-gpu"
    if (len(events) != 3 or not events[0].startswith(f"display-output: {backend} ready ")
            or not events[1].startswith("desktop-ui: AUI 桌面启动 ")):
        raise ValueError(f"expected {backend} output, desktop geometry and ready, got {events}")
    geometry = events[0].split()[-1]
    if f"分辨率={geometry} " not in events[1]:
        raise ValueError(f"output and desktop geometry differ: {events[:2]}")
    fallback = list(_FALLBACK.finditer(log))
    if gpu == "std-vga":
        if (len(fallback) != 1 or fallback[0][1] != "NoScanout, trying framebuffer"
                or fallback[0].start() >= markers[0].start()):
            raise ValueError("expected NoScanout before VGA framebuffer initialization")
    elif fallback:
        raise ValueError("unexpected framebuffer fallback on VirtIO")
    mouse = list(_MOUSE.finditer(log))
    if (len(mouse) != 1 or mouse[0][1] != geometry or mouse[0][2] not in ("00", "03", "04")
            or not markers[0].start() < mouse[0].start() < markers[1].start()):
        raise ValueError(f"expected one mouse initialisation at {geometry} after output selection")
    if backend == "virtio-gpu" and geometry != "1280x800":
        raise ValueError(f"unexpected VirtIO desktop mode {geometry}")
    width, height = map(int, geometry.split("x"))
    if not width or not height:
        raise ValueError(f"invalid desktop geometry {geometry}")
    return width, height


def check_desktop_log(log: str, gpu: str, *, cursor_oom: bool = False) -> list[str]:
    """Check again after quit, including failures after the ready marker."""
    try:
        if desktop_mode(log, gpu) is None:
            return ["no live desktop-ui: ready marker"]
    except ValueError as exc:
        return [str(exc)]
    if re.search(r"^\[(?:fatal|panic|exit)\]", log, re.MULTILINE):
        return ["unexpected kernel failure or exit during desktop capture"]
    failures = list(re.finditer(
        r"^(?:\[warn\] 0x[0-9a-f]{8} )?((?:display-output: (?:GPU command|cursor hide)"
        r"|desktop-ui: present) failed [^\r\n]+)\r?$", log, re.MULTILINE))
    if cursor_oom:
        markers = list(_EVENT.finditer(log))
        expected = "display-output: GPU command failed Queue(Protocol(ResponseError(OutOfMemory)))"
        if (gpu != "virtio-vga" or len(failures) != 1 or failures[0][1] != expected
                or not markers[1].start() < failures[0].start() < markers[2].start()):
            return ["expected one cursor allocation failure between desktop startup and ready"]
    elif failures:
        return [f"unexpected desktop failure: {failures[0][1]}"]
    return []


def _confirm(session: QmpSession, command: dict) -> None:
    tag = command["id"]
    if command["execute"] == "quit":
        # QEMU can close as soon as it parses '}'. Unread CR/LF on the
        # TCP socket resets the connection and loses the tagged reply.
        session.s.sendall(json.dumps(command).encode("ascii"))
    else:
        session._send(command)
    for _ in range(64):
        line = session.f.readline()
        if not line:
            break
        reply = json.loads(line)
        if not isinstance(reply, dict) or "error" in reply:
            raise ValueError(f"{tag} failed: {reply}")
        if reply.get("id") == tag and "return" in reply:
            return
    raise ValueError(f"missing QMP reply for {tag}")


def quit_desktop(port: int) -> list[str]:
    """Request and confirm QEMU shutdown for the otherwise persistent live loop."""
    try:
        session = QmpSession(port)
        try:
            _confirm(session, {"execute": "quit", "id": "desktop-quit"})
        finally:
            session.close()
    except (OSError, ValueError) as exc:
        return [f"GPU desktop quit failed: {exc}"]
    return []


_PACKET = re.compile(r"ps2_mouse_send_packet (0x[0-9a-f]+) x (-?\d+) y (-?\d+) z 0 bs (0x[0-9a-f]+)")
_KEYCODE = re.compile(r"ps2_put_keycode (0x[0-9a-f]+) keycode (0x[0-9a-f]+)")
_CURSOR = re.compile(r"virtio_gpu_update_cursor scanout 0, x (\d+), y (\d+), (update|move), res 0x2")
_UPLOAD = "virtio_gpu_cmd_res_xfer_toh_2d res 0x2"
_SCANOUT = "virtio_gpu_cmd_res_xfer_toh_2d res 0x1"
_CREATE = "virtio_gpu_cmd_res_create_2d res 0x2, fmt 0x1, w 64, h 64"
_ATTACH = "virtio_gpu_cmd_res_back_attach res 0x2"
_UTC = re.compile(r"^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{6}Z) ")

# Default 1280x800 desktop. Glass expansion repaints the entire taskbar,
# including the clock. QEMU only gives the rectangle on FLUSH, not XFER.
_REGIONS = (
    ("taskbar", 0, 764, 1280, 36),
    ("widget_0", 1000, 16, 262, 128),
    ("widget_1", 1000, 154, 262, 168),
)
_TICK = tuple(event for _, x, y, w, h in _REGIONS for event in (
    _SCANOUT, f"virtio_gpu_cmd_res_flush res 0x1, w {w}, h {h}, x {x}, y {y}"))


def check_cursor_fallback(path: Path) -> None:
    """A failed 64x64 allocation must hide the plane and leave scanout usable."""
    hide = "virtio_gpu_update_cursor scanout 0, x 0, y 0, update, res 0x0"
    created = hidden = repainted = False
    with path.open("rb") as trace:
        for raw in trace:
            if not raw.endswith(b"\n"):
                raise ValueError("incomplete cursor fallback trace")
            line = _TRACE_PREFIX_RE.sub("", raw.decode("ascii", "replace").rstrip(), count=1)
            if line == _CREATE and not created:
                created = True
            elif line == hide and created and not hidden:
                hidden = True
            elif line.startswith("virtio_gpu_update_cursor ") or (created and (
                    line.startswith("virtio_gpu_cmd_res_create_2d res 0x2,") or line in (_ATTACH, _UPLOAD))):
                raise ValueError(f"unexpected cursor operation during fallback: {line}")
            elif hidden and line == _SCANOUT:
                repainted = True
    if not repainted:
        raise ValueError("missing cursor allocation, hide or software repaint")


class InputReceipts:
    """Only one mouse report in flight. Keyboard and mouse share ps2_read_data."""

    def __init__(self, path: Path, packet_size: int, hardware: bool, deadline: float,
                 stopped: Callable[[], bool]):
        self.path = path
        self.packet_size = packet_size
        self.hardware = hardware
        self.deadline = deadline
        self.stopped = stopped
        self.history: list[dict] = []
        self.buttons = 0
        self.mouse = None

    def _events(self, offset: int, description: str):
        for _, line in self._records(offset, description):
            yield line

    def _records(self, offset: int, description: str, *, timeout: float = 10):
        # Checkpoint *before* input-send-event: a fast guest can finish
        # while QMP is still returning the acknowledgement. Never consume
        # a partial line or count a previous report's reads a second time.
        limit = min(self.deadline, time.monotonic() + timeout)
        with self.path.open("rb") as trace:
            trace.seek(offset)
            while not self.stopped() and time.monotonic() < limit:
                line = trace.readline()
                if line.endswith(b"\n"):
                    offset += len(line)
                    text = line.decode("ascii", "replace").rstrip()
                    stamp = _UTC.match(text)
                    if stamp:
                        text = text[stamp.end():]
                    yield stamp[1] if stamp else None, _TRACE_PREFIX_RE.sub("", text, count=1)
                else:
                    trace.seek(offset)
                    time.sleep(0.01)
        raise ValueError(f"missing device receipt for {description}")

    def start(self, centre: tuple[int, int]) -> None:
        if not self.hardware:
            return
        # OVMF also uses resource 2. Its 1280x800 scanout cannot stand in
        # for the kernel's 64x64 cursor, attach and first transfer.
        setup = (_CREATE, _ATTACH, _UPLOAD)
        step = 0
        for line in self._events(0, f"cursor upload at {centre}"):
            if step < len(setup) and line == setup[step]:
                step += 1
            elif line.startswith("virtio_gpu_update_cursor "):
                match = _CURSOR.fullmatch(line)
                if (step != len(setup) or not match
                        or match.groups() != (str(centre[0]), str(centre[1]), "update")):
                    raise ValueError(f"invalid initial cursor upload (step {step}): {line}")
                self.history.append({"cursor": "update", "position": centre})
                return

    def escape(self, port: int) -> None:
        # QEMU traces set-2 bytes before i8042 translation. The guest reads
        # one translated byte per edge, including for the F0 76 break.
        keyboard = None
        for down in (True, False):
            tag = "esc-down" if down else "esc-up"
            offset = self.path.stat().st_size
            error = qmp_input_key(port, ["esc"], down)
            if error:
                raise ValueError(f"{tag}: {error}")
            codes = [0x76] if down else [0xf0, 0x76]
            seen = False
            for line in self._events(offset, tag):
                if line.startswith("input_event_key_qcode "):
                    pattern = rf"input_event_key_qcode con -?\d+, key qcode esc, down {int(down)}"
                    if seen or not re.fullmatch(pattern, line):
                        raise ValueError(f"unexpected input for {tag}: {line}")
                    seen = True
                elif line.startswith("ps2_put_keycode "):
                    code = _KEYCODE.fullmatch(line)
                    if (not seen or not code or code[1] == self.mouse or (keyboard and code[1] != keyboard)
                            or not codes or int(code[2], 16) != codes[0]):
                        raise ValueError(f"unexpected keyboard report for {tag}: {line}")
                    codes.pop(0)
                    keyboard = code[1]
                elif keyboard and line == f"ps2_read_data {keyboard}":
                    if not seen or codes:
                        raise ValueError(f"early keyboard read for {tag}")
                    self.history.append({"event": tag, "reads": 1})
                    break

    def send(self, session: QmpSession, command: dict, *, buttons: int,
             delta: tuple[int, int] = (0, 0), target: tuple[int, int] | None = None,
             expect: str | None = None) -> None:
        offset = self.path.stat().st_size
        _confirm(session, command)
        dx, dy = delta
        # PS/2 Y is positive upwards. The first byte includes the two signs.
        flags = 8 | buttons | (16 if dx < 0 else 0) | (32 if dy > 0 else 0)
        reads = 0
        device = None
        uploaded = False
        receipt = {"event": command["id"], "buttons": buttons, "delta": delta}
        if target is not None:
            receipt["target"] = target
        if expect:
            receipt["expected_cursor"] = expect
        self.history.append(receipt)
        for line in self._events(offset, f"{command['id']} at {target}"):
            if line.startswith("ps2_mouse_send_packet "):
                packet = _PACKET.fullmatch(line)
                if (device or not packet or (self.mouse is not None and packet[1] != self.mouse)
                        or (int(packet[2]), int(packet[3]), int(packet[4], 16)) != (dx, -dy, flags)):
                    raise ValueError(f"unexpected PS/2 report for {command['id']}: {line}")
                self.mouse = device = packet[1]
            elif device and line == f"ps2_read_data {device}":
                reads += 1
                receipt["reads"] = reads
                if reads == self.packet_size and (not self.hardware or target is None):
                    self.buttons = buttons
                    return
            elif self.hardware and target is not None and line == _UPLOAD:
                if reads != self.packet_size or uploaded:
                    raise ValueError(f"early or duplicate cursor upload for {command['id']}")
                uploaded = True
            elif self.hardware and line.startswith("virtio_gpu_update_cursor "):
                cursor = _CURSOR.fullmatch(line)
                if not cursor:
                    raise ValueError(f"invalid cursor receipt: {line}")
                if not device or target is None:
                    continue
                position = int(cursor[1]), int(cursor[2])
                if (reads != self.packet_size or position != target or (expect and cursor[3] != expect)
                        or (cursor[3] == "update") != uploaded):
                    raise ValueError(f"expected cursor {expect or 'move/update'} at {target} "
                                     f"after PS/2 reads, got {line}")
                receipt.update(cursor=cursor[3], position=position)
                self.buttons = buttons
                return


def _buttons(port: int, button: str, *states: bool, receipts: InputReceipts) -> None:
    """Separate reports, so PS/2 sees the pressed state before release."""
    session = QmpSession(port)
    try:
        for down in states:
            tag = f"{button}-{'down' if down else 'up'}"
            event = {"type": "btn", "data": {"button": button, "down": down}}
            mask = 1 if button == "left" else 2
            receipts.send(session, {"execute": "input-send-event", "arguments": {"events": [event]},
                                    "id": tag}, buttons=mask if down else 0)
    finally:
        session.close()


def _move(port: int, start: tuple[int, int], end: tuple[int, int], receipts: InputReceipts,
          *, expect: str | None = None, overshoot: tuple[int, int] = (0, 0)) -> None:
    # The default desktop speed (550 permille) is 1:1. Bound each report
    # so no axis exceeds a signed PS/2 byte, even for a cross-screen move.
    dx, dy = end[0] - start[0], end[1] - start[1]
    session = QmpSession(port)
    try:
        while dx or dy:
            sx, sy = (max(-100, min(100, d)) for d in (dx, dy))
            last = (sx, sy) == (dx, dy)
            # Only the boundary probes request motion past the expected hotspot.
            actual = (sx + overshoot[0], sy + overshoot[1]) if last else (sx, sy)
            events = [{"type": "rel", "data": {"axis": axis, "value": value}}
                      for axis, value in zip(("x", "y"), actual) if value]
            target = end[0] - dx + sx, end[1] - dy + sy
            receipts.send(session, {"execute": "input-send-event", "arguments": {"events": events},
                                    "id": f"move-{dx}-{dy}"}, buttons=receipts.buttons,
                          delta=actual, target=target, expect=expect if last else None)
            dx -= sx
            dy -= sy
    finally:
        session.close()


def _probe_idle(port: int, centre: tuple[int, int], receipts: InputReceipts) -> dict:
    """Check three consecutive intervals, from final FLUSH to final FLUSH."""
    park = (640, 24)
    offset = receipts.path.stat().st_size
    _move(port, centre, park, receipts, expect="move")
    # Re-read from before parking. The last MOVE and the first transfer
    # can both arrive before QMP has returned the acknowledgement.
    events = receipts._records(offset, "timed idle desktop refresh", timeout=30)
    for stamp, line in events:
        if line == "virtio_gpu_update_cursor scanout 0, x 640, y 24, move, res 0x2":
            break

    def timestamp(stamp: str | None) -> datetime:
        if stamp is None:
            raise ValueError("idle: missing QEMU UTC timestamp")
        return datetime.fromisoformat(stamp[:-1])

    regions = [dict(region=name, x=x, y=y, width=w, height=h, pixels=w*h, bytes=w*h*4)
               for name, x, y, w, h in _REGIONS]
    pixels = sum(r["pixels"] for r in regions)
    payload = pixels * 4
    us = timedelta(microseconds=1)
    previous = timestamp(stamp)
    intervals = []
    for cycle in range(4):
        # Only the six enabled events in this order are admissible. This
        # also rejects input, cursor activity and unexpected resource IDs.
        for index, expected in enumerate(_TICK):
            stamp, line = next(events)
            if line != expected:
                raise ValueError(f"idle cycle {cycle}, expected {expected}, got {line}")
            current = timestamp(stamp)
            if current < previous:
                raise ValueError(f"idle: QEMU time moved backwards at {stamp}")
            previous = current
            if index == 0:
                first = current
                observed = time.monotonic()
        if cycle == 0:
            calibration = stamp
        else:
            quiet = (first - last) // us
            period = (current - last) // us
            # -msg uses the host wall clock. Require independent elapsed
            # time on the live reader too, allowing for 10 ms polling.
            host = round((observed - last_read) * 1_000_000)
            if min(quiet, host) < 100_000 or abs(quiet - host) > 50_000:
                raise ValueError(f"idle cycle {cycle}: quiet={quiet} us, host={host} us")
            intervals.append(dict(first_transfer_utc=first.isoformat(timespec="microseconds") + "Z",
                                  last_flush_utc=stamp, quiet_us=quiet, host_quiet_us=host,
                                  idle_transfers=0, idle_flushes=0, period_us=period,
                                  transfers=len(regions), flushes=len(regions),
                                  bytes_per_second=round(payload * 1_000_000 / period, 2)))
        last, last_read = current, time.monotonic()

    # No input during the measurement. Reject even a trailing unmatched
    # transfer between the last sample and the first return-to-centre input.
    _move(port, park, centre, receipts)
    stamp, line = next(events)
    if not re.fullmatch(r"input_event_rel con -?\d+, axis y, value 100", line) or timestamp(stamp) < last:
        raise ValueError(f"idle: unexpected event before return to centre: {line}")
    elapsed = sum(item["period_us"] for item in intervals)
    for region in regions:
        region["bytes_per_second"] = round(region["bytes"] * len(intervals) * 1_000_000 / elapsed, 2)
    return dict(park=park, calibration_flush_utc=calibration, regions=regions, intervals=intervals,
                pixels_per_cycle=pixels, bytes_per_cycle=payload, elapsed_us=elapsed,
                bytes_per_second=round(payload * len(intervals) * 1_000_000 / elapsed, 2))


def _probe_cursor_motion(port: int, centre: tuple[int, int], receipts: InputReceipts) -> dict:
    """Measure an unbroken interval, including the redraw phase after the last MOVE."""
    start = (640, 24)
    _move(port, centre, start, receipts)
    # Desktop::tick refreshes the taskbar and both widgets on the second.
    # Observe a complete cycle at rest to verify both trace sources, and
    # start just after it. Never subtract background traffic from the count.
    recent = deque(maxlen=len(_TICK))
    events = receipts._events(receipts.path.stat().st_size, "idle taskbar/widget refresh")
    for line in events:
        if line.startswith("virtio_gpu_"):
            recent.append(line)
            if tuple(recent) == _TICK:
                break

    # One packet per step on unobstructed wallpaper. The kernel submits
    # MOVE before present_checked, so use the next loop's MOVE as a barrier.
    points = ((736, 24), (832, 24), (736, 24), start)
    barrier = (608, 24)
    previous = start
    for point in (*points, barrier):
        _move(port, previous, point, receipts, expect="move")
        previous = point

    # The independent reader above spans gaps between QMP commands as well
    # as their replies. InputReceipts.send already verified each PS/2 report.
    moves = []
    transfers = flushes = 0
    for line in events:
        if line.startswith("virtio_gpu_cmd_res_xfer_"):
            transfers += 1
        elif line.startswith("virtio_gpu_cmd_res_flush"):
            flushes += 1
        elif line.startswith("virtio_gpu_"):
            cursor = _CURSOR.fullmatch(line)
            if not cursor or cursor[3] != "move":
                raise ValueError(f"unexpected GPU event during pure motion: {line}")
            position = int(cursor[1]), int(cursor[2])
            if position == barrier:
                break
            moves.append(position)
    if tuple(moves) != points or transfers or flushes:
        raise ValueError(f"pure motion: moves={moves}, transfers={transfers}, flushes={flushes}")
    _move(port, barrier, centre, receipts)
    return {"start": start, "moves": moves, "barrier": barrier, "transfers": transfers, "flushes": flushes}


def _files_origin(width: int, height: int) -> tuple[int, int]:
    # Desktop::fit_window leaves an 8px margin on small VGA modes.
    return min(150, max(8, width - 1000)), min(70, max(8, height - 36 - 560))


def _controls(width: int, height: int, pixels: bytes, name: str) -> dict:
    """Identify focused windows by their three caption dots AND a body control."""
    def pixel(x: int, y: int) -> bytes:
        i = (y * width + x) * 3
        return pixels[i:i + 3]

    def dots(x: int, y: int) -> int:
        colors = (b"\xff\x5f\x57", b"\xfe\xbc\x2e", b"\x28\xc8\x40")
        return sum(pixel(x + 18 + i * 20, y + 19) == c for i, c in enumerate(colors))

    def blue(x: int, y: int, w: int, h: int) -> int:
        return sum(pixel(i, j) == b"\x3d\x5a\xfe" for j in range(y, y + h)
                   for i in range(x, x + w))

    def arrow(x: int, y: int) -> bool:
        # The opaque outline and white interior in rows 2..8 of AUI's
        # ARROW_MASK are independent of wallpaper and taskbar blending.
        edge = b"\x07\x0a\x11"
        return all(pixel(x + col, y + row) == (edge if col in (0, row) else b"\xff\xff\xff")
                   for row in range(2, 9) for col in range(row + 1))

    if name in ("top-left", "bottom-right"):
        top = arrow(0, 0)
        bottom = arrow(width - 10, height - 16)
        centre = arrow(width // 2, height // 2)
        expected = (name == "top-left", name == "bottom-right")
        return {"top": top, "bottom": bottom, "centre_arrow": centre,
                "visible": not centre and (top, bottom) == expected}
    if name == "launcher":
        # Wait for the search underline at the settled end of the animation.
        n = blue(width // 2 - 180, max(8, height - 588) + 48, 360, 2)
        return {"underline": n, "visible": n >= 700}
    if name == "calculator":
        x, y = min(290, max(8, width - 700)), min(40, max(8, height - 36 - 640))
        # Qalc's empty expression has a blue 2x20 caret.
        n = blue(x + 27, y + 100, 2, 20)
        return {"dots": dots(x, y), "caret": n, "visible": dots(x, y) == 3 and n >= 36}
    if name == "settings":
        x, y = min(140, max(8, width - 1018)), 8
        n = blue(x + 120, y + 136, 100, 12)
        return {"dots": dots(x, y), "overview": n, "visible": dots(x, y) == 3 and n >= 1100}
    if name == "monitor":
        x, y = min(110, max(8, width - 1060)), min(60, max(8, height - 36 - 640))
        n = blue(x + 22, y + 54, 48, 3)
        return {"dots": dots(x, y), "processes": n, "visible": dots(x, y) == 3 and n >= 120}
    x, y = _files_origin(width, height)
    old = dots(x, y)
    if name == "desktop":
        return {"dots": old, "visible": old == 3, "centre_arrow": arrow(width // 2, height // 2)}
    if name in ("drag", "drag-up", "drag-back", "reference", "reference-up", "replay-up"):
        if name in ("drag-up", "replay-up"):
            old = dots(x, y - 48)
        elif name == "drag-back":
            old = dots(x, y - 64)
        new = dots(x, max(0, y - (64 if name.endswith("-up") else 48)))
        return {"old_dots": old, "dots": new, "visible": old == 0 and new == 3}
    return {"dots": old, "visible": old == 3}


def _screenshot(port: int, path: Path, mode: tuple[int, int]) -> bytes:
    previous = path.stat().st_mtime_ns if path.exists() else None
    error = qmp_screendump(port, path, device=GPU_QDEV_ID, head=0)
    if error:
        raise ValueError(error)
    if not path.is_file() or path.stat().st_mtime_ns == previous:
        raise ValueError(f"QMP did not write a fresh {path.name}")
    ppm = ppm_read(path)
    if isinstance(ppm, str):
        raise ValueError(ppm)
    width, height, pixels = ppm
    if (width, height) != mode:
        raise ValueError(f"expected desktop {mode}, got {width}x{height}")
    return pixels


def _frame(port: int, path: Path, mode: tuple[int, int]) -> dict:
    width, height = mode
    pixels = _screenshot(port, path, mode)
    controls = _controls(width, height, pixels, path.stem)
    if path.stem in ("drag", "launcher", "calculator", "settings", "monitor", "top-left", "bottom-right"):
        # The new window may now cover all Files cards.
        return {"file": path.name, **controls}
    # ADR-799: Files is the foreground window at boot. Its card and panel
    # colours also distinguish an RGB/BGR swap from a live AUI desktop.
    samples = [pixels[i:i + 3] for y in range(0, height, 8)
               for i in range(y * width * 3, (y + 1) * width * 3, 8 * 3)]
    colors = len(set(samples))
    if colors < 32 or min(samples.count(b"\x12\x17\x22"), samples.count(b"\x17\x1d\x29")) < 100:
        raise ValueError(f"{path.name}: missing AUI Files palette ({colors} sampled colours)")
    # A right click in the centre opens the 188x319 Files context menu.
    # It can flip vertically to fit the display. Count T_BG3 in its strip,
    # leaving the taskbar clock and the pointer out of the measurement.
    x0 = width // 2 + 16
    menu = sum(pixels[i:i + 3] == b"\x1b\x22\x30"
               for y in range(max(0, height // 2 - 320), min(height - 36, height // 2 + 320), 8)
               for i in range((y * width + x0) * 3, (y * width + min(width, x0 + 160)) * 3, 8 * 3))
    return {"file": path.name, "colors": colors, "menu_samples": menu, **controls}


_FULL = (0, 0, 1280, 800)
_PARTIAL = (102, 0, 1160, 652)


def _flush(rect: tuple[int, int, int, int]) -> str:
    x, y, w, h = rect
    return f"virtio_gpu_cmd_res_flush res 0x1, w {w}, h {h}, x {x}, y {y}"


def _check_drag_pixels(actual: bytes, expected: bytes, *, name: str, outside: bool = False) -> int:
    """Compare RGB rows. Derive the allowed area from Files, never from the observed FLUSH."""
    if len(actual) != 1280 * 800 * 3 or len(expected) != len(actual):
        raise ValueError(f"{name}: invalid drag frame size")
    count = 0
    for y in range(800):
        # 1000x560 Files plus 48px lateral spread and 70px below.
        # The first shadow touches the glass Dock, whose blur changes too.
        if y < (700 if name == "drag" else 652):
            left, right = 102, 1198
        elif name == "drag" and y < 754:
            left, right = 351, 929
        else:
            left = right = 0
        spans = ((0, left), (right, 1280)) if outside else ((left, right),)
        for x0, x1 in spans:
            start, end = (y * 1280 + x0) * 3, (y * 1280 + x1) * 3
            count += x1 - x0
            if actual[start:end] != expected[start:end]:
                i = next(i for i in range(start, end, 3) if actual[i:i+3] != expected[i:i+3])
                reason = "outside damage" if outside else "full repaint"
                raise ValueError(f"{name}: {reason} mismatch at ({i//3 % 1280},{y}): "
                                 f"#{actual[i:i+3].hex()} expected #{expected[i:i+3].hex()}")
    return count


def _probe_drag(port: int, output_dir: Path, receipts: InputReceipts, frames: dict,
                wait_frame: Callable, report: dict) -> tuple[int, int]:
    """Hold Files through a full upload and two partial uploads. Return the final hotspot."""
    title, first, upper = (262, 89), (262, 41), (262, 25)
    dock = (395, 719)
    mode = (1280, 800)
    samples = {}
    steps = report["steps"] = []
    ticks = report["periodic_refreshes"] = []

    def take(name: str) -> bytes:
        path = output_dir / f"{name}.ppm"
        pixels = _screenshot(port, path, mode)
        control = _controls(*mode, pixels, name)
        frames[name] = {"file": path.name, **control}
        if not control["visible"]:
            raise ValueError(f"{name}: wrong Files position: {control}")
        return pixels

    # Start after one complete taskbar + widgets cycle. Keep this reader
    # across all QMP commands, including the last screenshot and release.
    offset = receipts.path.stat().st_size
    report["trace_offset"] = offset
    records = receipts._records(offset, "drag calibration, move, upload and release", timeout=30)
    events = (line for _, line in records)
    recent = deque(maxlen=len(_TICK))
    for line in events:
        recent.append(line)
        if tuple(recent) == _TICK:
            break

    def next_event() -> str:
        for line in events:
            if line.startswith(("virtio_gpu_", "input_event_btn ", "input_event_key_qcode ")):
                return line
        raise ValueError("missing drag device event")

    def boundary(phase: str, *, reference: bool = False) -> str:
        # Only complete periodic cycles can occur between samples. Compare
        # their pixels too. Never mask a widget or infer damage from a diff.
        line = next_event()
        while line == _SCANOUT:
            flush = next_event()
            if reference and flush == _flush(_FULL):
                return flush
            if flush != _TICK[1]:
                raise ValueError(f"{phase}: unexpected drag upload: {flush}")
            for expected in _TICK[2:]:
                got = next_event()
                if got != expected:
                    raise ValueError(f"{phase}: incomplete periodic refresh: {got}")
            ticks.append(phase)
            line = next_event()
        if line.startswith("virtio_gpu_cmd_res_flush"):
            raise ValueError(f"{phase}: flush without scanout transfer: {line}")
        return line

    before = take("before-drag")
    _buttons(port, "left", True, receipts=receipts)
    try:
        if not re.fullmatch(r"input_event_btn con -?\d+, button left, down 1", boundary("press")):
            raise ValueError("drag: missing left press")
        pointer = title
        for name, target, rect in (("drag", first, _FULL), ("drag-up", upper, _PARTIAL),
                                   ("drag-back", first, _PARTIAL)):
            if rect == _PARTIAL:
                # A long frame (notably on TCG) can cross the clock boundary.
                # Start each partial upload just after a fresh periodic cycle.
                for expected in _TICK:
                    got = next_event()
                    if got != expected:
                        raise ValueError(f"{name}: expected periodic refresh {expected}, got {got}")
                ticks.append(name)
            _move(port, pointer, target, receipts, expect="move")
            move = boundary(name)
            if move != f"virtio_gpu_update_cursor scanout 0, x {target[0]}, y {target[1]}, move, res 0x2":
                raise ValueError(f"drag: unexpected GPU event before {name}: {move}")
            got = next_event(), next_event()
            if got != (_SCANOUT, _flush(rect)):
                raise ValueError(f"{name}: expected scanout transfer and {_flush(rect)}, got {got}")
            samples[name] = take(name)
            steps.append(dict(frame=name, pointer=target, flush=rect))
            pointer = target
    finally:
        _buttons(port, "left", False, receipts=receipts)
    if not re.fullmatch(r"input_event_btn con -?\d+, button left, down 0", boundary("release")):
        raise ValueError("drag: missing left release")

    for step in steps:
        name = step["frame"]
        after = samples[name]
        step["outside_pixels"] = _check_drag_pixels(after, before, name=name, outside=True)
        before = after

    # Escape from an open launcher requests Update::full. Return the pointer
    # to the same title location first so hover and focus match the sample.
    for reference, target, indices in (("reference", first, (0, 2)), ("reference-up", upper, (1,))):
        if pointer != target:
            _buttons(port, "left", True, receipts=receipts)
            try:
                _move(port, pointer, target, receipts, expect="move")
                wait_frame("replay-up", lambda f: f["visible"])
            finally:
                _buttons(port, "left", False, receipts=receipts)
        _move(port, target, dock, receipts)
        _buttons(port, "left", True, False, receipts=receipts)
        wait_frame("launcher", lambda f: f["visible"])
        _move(port, dock, target, receipts)
        pointer = target
        offset = receipts.path.stat().st_size
        reference_events = receipts._events(offset, f"{reference} after Esc")
        receipts.escape(port)
        for line in reference_events:
            if re.fullmatch(r"input_event_key_qcode con -?\d+, key qcode esc, down 1", line):
                break
        # The keyboard break can straddle the repaint. Closing the overlay
        # can also restore the cursor shape before the scanout transfer.
        events = (s for s in reference_events if not re.fullmatch(
            r"input_event_key_qcode con -?\d+, key qcode esc, down 0", s))
        event = boundary(reference, reference=True)
        if event == _UPLOAD:
            update = next_event()
            if update != f"virtio_gpu_update_cursor scanout 0, x {target[0]}, y {target[1]}, update, res 0x2":
                raise ValueError(f"{reference}: unexpected cursor update: {update}")
            event = boundary(reference, reference=True)
        if event != _flush(_FULL):
            raise ValueError(f"{reference}: missing full repaint: {event}")
        pixels = take(reference)
        if _controls(*mode, pixels, "launcher")["visible"]:
            raise ValueError(f"{reference}: launcher still open")
        for index in indices:
            step = steps[index]
            name = step["frame"]
            step["reference"] = reference
            step["reference_offset"] = offset
            step["repaint_pixels"] = _check_drag_pixels(samples[name], pixels, name=name)
    return pointer


def capture_desktop(port: int, serial_path: Path, output_dir: Path, gpu: str,
                    timeout: float, stopped: Callable[[], bool], *, trace_path: Path,
                    cursor_oom: bool = False, cursor_motion: bool = False, idle: bool = False,
                    drag: bool = False) -> list[str]:
    """Run in aurora.py's GPU worker. The caller owns the live QEMU process."""
    deadline = time.monotonic() + timeout
    output_dir = output_dir.resolve()
    errors: list[str] = []
    frames = {}
    report = {"gpu": gpu, "device": GPU_QDEV_ID, "head": 0, "frames": frames, "errors": errors}
    try:
        output_dir.mkdir(parents=True, exist_ok=True)
        while not stopped() and time.monotonic() < deadline:
            if serial_path.exists():
                log = serial_path.read_text(encoding="utf-8", errors="replace")
                mode = desktop_mode(log, gpu)
                if mode is not None:
                    break
            time.sleep(0.025)
        else:
            raise ValueError("no live desktop-ui: ready marker")
        report["mode"] = mode
        if cursor_oom:
            report["fault"] = "cursor-oom"
            errors.extend(check_desktop_log(log, gpu, cursor_oom=True))
        pci = probe_gpu(port, gpu)
        report["pci"] = pci
        errors.extend(pci["errors"])
        if not errors:
            width, height = mode
            centre = width // 2, height // 2
            packet_size = 4 if _MOUSE.search(log)[2] in ("03", "04") else 3
            hardware = gpu != "std-vga" and not cursor_oom
            receipts = InputReceipts(trace_path, packet_size, hardware, deadline, stopped)
            report.update(trace=trace_path.name, input=receipts.history)
            receipts.start(centre)

            def wait_frame(name: str, ready: Callable[[dict], bool]) -> None:
                limit = min(deadline, time.monotonic() + 20)
                while not stopped() and time.monotonic() < limit:
                    time.sleep(0.1)
                    frame = _frame(port, output_dir / f"{name}.ppm", mode)
                    frames[name] = frame
                    if ready(frame):
                        return
                raise ValueError(f"desktop did not respond to {name}: {frames.get(name)}")

            def corner_probe(start: tuple[int, int], name: str) -> tuple[int, int]:
                # IRQ12 reserves 10x16 for the hotspot. Approach from
                # inside so both axes must change on the overrun packet.
                top = name == "top-left"
                corner = (0, 0) if top else (width - 10, height - 16)
                step = -16 if top else 16
                near = corner[0] - step, corner[1] - step
                _move(port, start, near, receipts)
                _move(port, near, corner, receipts, overshoot=(step, step))
                if not receipts.hardware:
                    wait_frame(name, lambda f: f["visible"])
                return corner

            initial = _frame(port, output_dir / "desktop.ppm", mode)
            frames["desktop"] = initial
            if not initial["visible"]:
                raise ValueError("no focused Files window at boot")
            # QMP reads the scanout, without the separate VirtIO cursor plane.
            # Check before any input can trigger an incidental repaint.
            if gpu != "std-vga" and initial["centre_arrow"] != cursor_oom:
                raise ValueError(f"expected software cursor at boot={cursor_oom}, got {initial['centre_arrow']}")
            if cursor_motion:
                report["pure_motion"] = _probe_cursor_motion(port, centre, receipts)
            if idle:
                report["idle"] = _probe_idle(port, centre, receipts)
            # At 8px spacing the unobscured menu covers ~800 samples.
            baseline = initial["menu_samples"]
            _buttons(port, "right", True, False, receipts=receipts)
            wait_frame("right-click", lambda f: f["menu_samples"] - baseline >= 480)
            receipts.escape(port)
            wait_frame("escape", lambda f: f["visible"] and abs(f["menu_samples"] - baseline) <= 64)

            x, y = _files_origin(width, height)
            title = (x + 112, y + 19)
            pointer = (title[0], title[1] - min(48, y))
            # Visit the corners on the way to Files and Monitor. Avoid
            # traversing the whole screen while Monitor refreshes its data.
            start = corner_probe(centre, "top-left")
            _move(port, start, title, receipts)
            if receipts.hardware:
                # The 6px Files resize band takes precedence over hover.
                # Enter, slide one pixel along it, then leave before dragging.
                edge = (title[0], y + 2)
                adjacent = (edge[0] + 1, edge[1])
                _move(port, title, edge, receipts, expect="update")
                _move(port, edge, adjacent, receipts, expect="move")
                _move(port, adjacent, title, receipts, expect="update")
            if drag:
                report["drag"] = {}
                pointer = _probe_drag(port, output_dir, receipts, frames, wait_frame, report["drag"])
            else:
                _buttons(port, "left", True, receipts=receipts)
                try:
                    # A down edge can share a desktop tick with the motion. Hold
                    # until both the device and the visible window have moved.
                    _move(port, title, pointer, receipts)
                    wait_frame("drag", lambda f: f["visible"])
                finally:
                    _buttons(port, "left", False, receipts=receipts)

            # Default 578px Dock (slots 0, 7, 3) and launcher tile 7.
            dock_x, dock_y = (width - 578) // 2, height - 81
            for name, dest in (
                ("launcher", (dock_x + 44, dock_y)),
                ("calculator", (width // 2 - 143, max(8, height - 588) + 189)),
                ("settings", (dock_x + 476, dock_y)),
                ("monitor", (dock_x + 231, dock_y)),
            ):
                if name == "monitor":
                    pointer = corner_probe(pointer, "bottom-right")
                _move(port, pointer, dest, receipts)
                _buttons(port, "left", True, False, receipts=receipts)
                wait_frame(name, lambda f: f["visible"])
                pointer = dest

    except (OSError, ValueError) as exc:
        errors.append(f"GPU desktop capture failed: {exc}")
    try:
        (output_dir / "manifest.json").write_text(
            json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    except OSError as exc:
        errors.append(f"GPU desktop manifest failed: {exc}")
    return errors
