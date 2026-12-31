"""G6 device-side evidence for the two desktop scanout resources."""
from __future__ import annotations

import re

from aurora import _TRACE_PREFIX_RE


FLIP_EVENTS = ("virtio_gpu_cmd_set_scanout", "virtio_gpu_cmd_res_flush")
_FULL = "w 1280, h 800, x 0, y 0"
_CREATE = "virtio_gpu_cmd_res_create_2d res 0x{}, fmt 0x2, w 1280, h 800"
_ATTACH = "virtio_gpu_cmd_res_back_attach res 0x{}"
_XFER = "virtio_gpu_cmd_res_xfer_toh_2d res 0x{}"
_BIND = "virtio_gpu_cmd_set_scanout id 0, res 0x{}, " + _FULL
_FLUSH = re.compile(r"virtio_gpu_cmd_res_flush res 0x([123]), w (\d+), h (\d+), x (\d+), y (\d+)")
_UPDATE = re.compile(r"virtio_gpu_update_cursor scanout 0, x \d+, y \d+, update, res 0x2")
_MOVE = re.compile(r"virtio_gpu_update_cursor scanout 0, x \d+, y \d+, move, res 0x2")
_FIRMWARE = (
    _CREATE.format(1).replace("1280, h 800", "640, h 480"), _ATTACH.format(1),
    _BIND.format(1).replace("1280, h 800", "640, h 480"),
    _CREATE.format(2), _ATTACH.format(2), _BIND.format(2),
)
_STARTUP = (
    _CREATE.format(1), _ATTACH.format(1), _XFER.format(1), _BIND.format(1),
    "virtio_gpu_cmd_res_flush res 0x1, " + _FULL,
    "virtio_gpu_cmd_res_create_2d res 0x2, fmt 0x1, w 64, h 64",
    _ATTACH.format(2), _XFER.format(2),
    "virtio_gpu_update_cursor scanout 0, x 640, y 400, update, res 0x2",
    _XFER.format(1), "virtio_gpu_cmd_res_flush res 0x1, " + _FULL,
    _CREATE.format(3),
)


def check_flip_trace(trace: str, *, spare_oom: bool = False) -> tuple[int, int]:
    """Count complete flips and flushed rectangles after the synchronous desktop.

    QEMU traces XFER without geometry. Check each batch's resource, order,
    count and FLUSH bounds here. Fences and DMA ownership are guest checks.
    """
    if not trace.endswith("\n"):
        raise ValueError("empty or truncated flip trace")
    events = []
    for number, raw in enumerate(trace.splitlines(), 1):
        line = _TRACE_PREFIX_RE.sub("", raw, count=1)
        # These events have their own receipt checks. MOVE uses cursorq and
        # can occur even between a controlq transfer and its matching flush.
        if line.startswith(("ps2_read_data ", "ps2_mouse_send_packet ", "ps2_put_keycode ",
                            "input_event_key_qcode ")) or _MOVE.fullmatch(line):
            continue
        events.append((number, line))

    pos = 0

    def peek() -> str:
        return events[pos][1] if pos < len(events) else ""

    def fail(expected: str) -> None:
        got = f"line {events[pos][0]}: {peek()}" if pos < len(events) else "end of trace"
        raise ValueError(f"expected {expected}, got {got}")

    def expect(expected: str) -> None:
        nonlocal pos
        if peek() != expected:
            fail(expected)
        pos += 1

    def flush(resource: int) -> bool:
        nonlocal pos
        m = _FLUSH.fullmatch(peek())
        if not m or int(m[1]) != resource:
            fail(f"FLUSH res 0x{resource}")
        w, h, x, y = map(int, m.groups()[1:])
        if not w or not h or w + x > 1280 or h + y > 800:
            fail("nonempty FLUSH inside 1280x800")
        pos += 1
        return (w, h) == (1280, 800)

    # OVMF on virtio-gpu-pci first uses a 640x480 mode, then paints resource
    # 2. Neither phase can serve as proof of a desktop bind or a cursor upload.
    if peek() == _FIRMWARE[0]:
        for item in _FIRMWARE:
            expect(item)
        flush(2)
        while peek() == _XFER.format(2):
            expect(_XFER.format(2))
            flush(2)
    for item in _STARTUP:
        expect(item)
    if not spare_oom:
        expect(_ATTACH.format(3))

    flips = rectangles = 0
    partial = False
    while pos < len(events):
        if peek() == _XFER.format(2):
            pos += 1
            if not _UPDATE.fullmatch(peek()):
                fail("cursor UPDATE after cursor upload")
            pos += 1
            continue
        # With a rejected CREATE the only permitted path is an immediate
        # XFER/FLUSH pair on resource 1, with no new scanout binding.
        resource = 1 if spare_oom or flips % 2 else 3
        transfer = _XFER.format(resource)
        expect(transfer)
        count = 1
        if not spare_oom:
            while peek() == transfer and count < 16:
                count += 1
                pos += 1
            expect(_BIND.format(resource))
            if flips == 0 and (count != 1 or peek() != "virtio_gpu_cmd_res_flush res 0x3, " + _FULL):
                fail("one full initial FLUSH on resource 3")
            flips += 1
        for _ in range(count):
            partial |= not flush(resource)
        rectangles += count
    if not spare_oom and flips < 3:
        raise ValueError(f"expected at least 3 flips (3, 1, 3), got {flips}")
    if not partial:
        raise ValueError("missing local desktop refresh")
    return flips, rectangles
