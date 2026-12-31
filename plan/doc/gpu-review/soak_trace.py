"""Stream a gpu-async desktop trace and reconcile a guest flip interval.

QEMU reports the resource on TRANSFER but the rectangle only on FLUSH.
These are device commands, not evidence of fence retirement or physical vsync.
"""

from __future__ import annotations

from pathlib import Path
import re
from typing import BinaryIO


_PREFIX = re.compile(r"^(?:\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{6}Z )?(?:\d+@\d+(?:\.\d+)?:)?")
_INPUT = ("ps2_read_data ", "ps2_mouse_send_packet ", "ps2_put_keycode ", "input_event_key_qcode ")
_CURSOR = re.compile(r"virtio_gpu_update_cursor scanout 0, x (\d+), y (\d+), (update|move), res 0x2")
_FLUSH = re.compile(r"virtio_gpu_cmd_res_flush res 0x([123]), w (\d+), h (\d+), x (\d+), y (\d+)")
_FULL = "w 1280, h 800, x 0, y 0"
_CREATE = "virtio_gpu_cmd_res_create_2d res 0x{}, fmt 0x2, w 1280, h 800"
_ATTACH = "virtio_gpu_cmd_res_back_attach res 0x{}"
_XFER = "virtio_gpu_cmd_res_xfer_toh_2d res 0x{}"
_BIND = "virtio_gpu_cmd_set_scanout id 0, res 0x{}, " + _FULL
_FIRST = "virtio_gpu_cmd_res_flush res 0x{}, " + _FULL
_HOVER_POINTS = {(222, 168), (222, 203)}


def _covers_sidebar(rects: list[tuple[int, int, int, int]]) -> bool:
    """Require both 208x34 Files rows, allowing split, merged or extra FLUSHes."""
    # Check the union on each scanline. Repeated/overlapping rectangles
    # cannot compensate for a missing pixel. Ignore the gap between rows.
    ordered = sorted(rects)
    for top in (151, 186):
        for line in range(top, top + 34):
            edge = 166
            for x, y, w, h in ordered:
                if x > edge:
                    break
                if y <= line < y + h:
                    edge = max(edge, x + w)
            if edge < 166 + 208:
                return False
    return True


def check_soak_trace(path: Path, *, start: int = 0, end: int = 10_000,
                     board: str = "virtio-vga", total: int | None = None,
                     hover_rows: list[dict[str, int]] | None = None) -> dict[str, int]:
    """Validate the whole trace, counting desktop batches in (start, end].

    The counters exclude firmware and synchronous startup. Supply total to
    require an exact count including warmup and any shutdown frames. Cursor
    counts cover the entire asynchronous phase. Pixels sum FLUSH areas,
    including repeated/overlapping rectangles. Supply guest positions from
    flip 1 onward to check cursor and sidebar damage inside the interval.
    """
    if board not in ("virtio-vga", "virtio-gpu-pci"):
        raise ValueError(f"unknown desktop board {board}")
    if type(start) is not int or type(end) is not int or not 0 <= start < end or (
            total is not None and (type(total) is not int or total < max(3, end))):
        raise ValueError("invalid flip interval")
    if hover_rows is not None and len(hover_rows) < end:
        raise ValueError(f"need guest positions through flip {end}")
    with Path(path).open("rb") as stream:
        return _check(stream, board, start, end, total, hover_rows)


def _check(stream: BinaryIO, board: str, start: int, end: int, total: int | None,
           hover_rows: list[dict[str, int]] | None) -> dict[str, int]:
    number = moves = updates = 0
    paired = False
    position = (640, 400)

    def read() -> str | None:
        nonlocal number, moves, position
        while raw := stream.readline(512):
            number += 1
            if not raw.endswith(b"\n"):
                raise ValueError(f"trace:{number} truncated or oversized record")
            event = _PREFIX.sub("", raw.decode("ascii").removesuffix("\n").removesuffix("\r"), count=1)
            if event.startswith(_INPUT):
                continue
            cursor = _CURSOR.fullmatch(event)
            if cursor and (int(cursor[1]) >= 1280 or int(cursor[2]) >= 800):
                raise ValueError(f"trace:{number} cursor outside scanout")
            # Independent cursorq moves can interleave the controlq commands.
            if paired and cursor:
                position = int(cursor[1]), int(cursor[2])
                if cursor[3] == "move":
                    moves += 1
                    continue
            return event
        return None

    def expect(want: str) -> None:
        got = read()
        if got != want:
            raise ValueError(f"trace:{number} expected {want}, got {got!r}")

    def flush(slot: int) -> tuple[int, int, int, int]:
        event = read()
        rect = _FLUSH.fullmatch(event or "")
        if not rect or int(rect[1]) != slot:
            raise ValueError(f"trace:{number} expected FLUSH on resource {slot}, got {event!r}")
        w, h, x, y = map(int, rect.groups()[1:])
        if not (0 < w <= 1280 - x and 0 < h <= 800 - y):
            raise ValueError(f"trace:{number} invalid FLUSH bounds")
        return x, y, w, h

    # OVMF's second resource is a 1280x800 scanout, not the guest cursor.
    if board == "virtio-gpu-pci":
        expect(_CREATE.format(1).replace("1280, h 800", "640, h 480"))
        expect(_ATTACH.format(1))
        expect(_BIND.format(1).replace("1280, h 800", "640, h 480"))
        expect(_CREATE.format(2))
        expect(_ATTACH.format(2))
        expect(_BIND.format(2))
        expect(_FIRST.format(2))
    event = read()
    if board == "virtio-gpu-pci":
        while event == _XFER.format(2):
            flush(2)
            event = read()
    if event != _CREATE.format(1):
        raise ValueError(f"trace:{number} missing guest scanout creation")
    expect(_ATTACH.format(1))
    expect(_XFER.format(1))
    expect(_BIND.format(1))
    expect(_FIRST.format(1))
    expect("virtio_gpu_cmd_res_create_2d res 0x2, fmt 0x1, w 64, h 64")
    expect(_ATTACH.format(2))
    expect(_XFER.format(2))
    expect("virtio_gpu_update_cursor scanout 0, x 640, y 400, update, res 0x2")
    expect(_XFER.format(1))
    expect(_FIRST.format(1))
    expect(_CREATE.format(3))
    expect(_ATTACH.format(3))
    paired = True

    flips = rectangles = full = partial = pixels = 0
    roles = {1: 0, 3: 0}
    while (event := read()) is not None:
        if event == _XFER.format(2):
            cursor = _CURSOR.fullmatch(read() or "")
            if not cursor or cursor[3] != "update":
                raise ValueError(f"trace:{number} missing cursor UPDATE after upload")
            updates += 1
            continue
        slot = 3 if flips % 2 == 0 else 1
        transfer = _XFER.format(slot)
        # Snapshot before reading further commands. cursorq may move again
        # between the first TRANSFER and the last FLUSH of this batch.
        submitted, transfer_line = position, number
        count = 0
        while event == transfer and count < 16:
            count += 1
            event = read()
        if not count or event != _BIND.format(slot):
            raise ValueError(f"trace:{number} flip {flips + 1} expected 1..16 transfers "
                             f"and scanout on resource {slot}, got {event!r}")
        measured = start <= flips < end
        switched = False
        if measured and hover_rows is not None:
            row = hover_rows[flips]
            expected = row["x"], row["y"]
            if submitted != expected:
                raise ValueError(f"trace:{transfer_line} flip {flips + 1} cursor {submitted} "
                                 f"at first TRANSFER, guest {expected}")
            if flips:
                prev = hover_rows[flips - 1]
                switched = {(prev["x"], prev["y"]), expected} == _HOVER_POINTS
        rects = []
        for _ in range(count):
            rect = flush(slot)
            if switched:
                rects.append(rect)
            area = rect[2] * rect[3]
            whole = area == 1280 * 800
            if not flips and (not whole or count != 1):
                raise ValueError(f"trace:{number} first flip requires a single full FLUSH")
            if measured:
                pixels += area
                full += whole
                partial += not whole
        if switched and not _covers_sidebar(rects):
            raise ValueError(f"trace:{number} flip {flips + 1} incomplete Files sidebar FLUSH coverage")
        flips += 1
        rectangles += count
        if measured:
            roles[slot] += 1

    if flips < max(3, end) or (total is not None and flips != total):
        expected = f"exactly {total}" if total is not None else f"at least {max(3, end)}"
        raise ValueError(f"trace: expected {expected} complete flips, got {flips}")
    if not partial:
        raise ValueError("trace: no local desktop refresh inside measured interval")
    return dict(flips=roles[1] + roles[3], rectangles=full + partial, full=full, partial=partial,
                pixels=pixels, res1=roles[1], res3=roles[3], cursor_moves=moves,
                cursor_updates=updates, total_flips=flips, total_rectangles=rectangles)
