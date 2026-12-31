"""Host-only negative controls for the live AUI witness."""
from __future__ import annotations

import hashlib
import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from datetime import datetime, timedelta
from pathlib import Path
from unittest.mock import ANY, call, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import aurora
import gpu_desktop as live
import gpu_scanout


LOG = (
    "[info] 0x00000001 display-output: virtio-gpu ready 1280x800\r\n"
    "[info] 0x00000002 mouse: 已开 IRQ=12 命令字节=0x61->0x43 设备ACK=0xFA 屏幕=1280x800 设备ID=0x04\r\n"
    "[info] 0x00000003 desktop-ui: AUI 桌面启动 分辨率=1280x800 双缓冲=true\r\n"
    "[info] 0x00000004 desktop-ui: ready 事件循环进入（PS/2 键鼠 + 脏矩形重绘）\r\n"
)


def cursor(x, y, kind="move"):
    return f"virtio_gpu_update_cursor scanout 0, x {x}, y {y}, {kind}, res 0x2\n"


TRANSFER = "virtio_gpu_cmd_res_xfer_toh_2d res 0x2\n"
BOOT = ("virtio_gpu_cmd_res_create_2d res 0x2, fmt 0x1, w 64, h 64\n"
        "virtio_gpu_cmd_res_back_attach res 0x2\n" + TRANSFER + cursor(640, 400, "update"))
FALLBACK = ("[warn] 0x00000000 display-output: GPU unavailable NoScanout, trying framebuffer\r\n"
            + LOG.replace("virtio-gpu", "framebuffer"))
OOM = "[warn] 0x00000005 display-output: GPU command failed Queue(Protocol(ResponseError(OutOfMemory)))\r\n"
OOM_LOG = LOG.replace("[info] 0x00000004", OOM + "[info] 0x00000004")
HIDE = "virtio_gpu_update_cursor scanout 0, x 0, y 0, update, res 0x0\n"
OOM_TRACE = BOOT.splitlines(True)[0] + HIDE + TRANSFER.replace("0x2", "0x1")
SCANOUT = "virtio_gpu_cmd_res_xfer_toh_2d res 0x1\n"
TICK = "".join(SCANOUT + f"virtio_gpu_cmd_res_flush res 0x1, w {w}, h {h}, x {x}, y {y}\n"
               for w, h, x, y in ((1280, 36, 0, 764), (262, 128, 1000, 16), (262, 168, 1000, 154)))
SWEEP = "".join(cursor(x, 24) for x in (736, 832, 736, 640))
BARRIER = cursor(608, 24)


def escape(down):
    return (f"input_event_key_qcode con -1, key qcode esc, down {int(down)}\n"
            + ("" if down else "ps2_put_keycode 0xdef keycode 0xf0\n")
            + "ps2_put_keycode 0xdef keycode 0x76\nps2_read_data 0xdef\n")


def packet(x, y, bs, reads=4):
    return (f"ps2_mouse_send_packet 0xabc x {x} y {y} z 0 bs {bs:#x}\n"
            + "ps2_read_data 0xabc\n" * reads)


def draw_arrow(pixels, width, x, y):
    for i in range(2, 9):
        start = 3 * ((y + i) * width + x)
        row = bytes.fromhex("070a11" + "ffffff" * (i - 1) + "070a11")
        pixels[start:start + len(row)] = row


def screenshot(*, menu=False, tick=False, scene="files", ghost=False, body=True, arrows=()):
    # Independent rectangular fills, including one full-size popup.
    row = b"\x12\x17\x22" * 320 + b"\x17\x1d\x29" * 960
    pixels = bytearray(row * 800)
    for y in range(800):
        i = y * 1280 * 3
        pixels[i:i + 60] = bytes((y % 255, 100, 170)) * 20
        if menu and 110 <= y < 429:
            pixels[i + 640 * 3:i + 828 * 3] = b"\x1b\x22\x30" * 188
    if tick:
        pixels[-1280 * 36 * 3:] = b"\x1b\x22\x30" * (1280 * 36)

    def fill(x, y, w, h, color="3d5afe"):
        for j in range(y, y + h):
            start = 3 * (j * 1280 + x)
            pixels[start:start + 3 * w] = bytes.fromhex(color) * w

    def caption(x, y):
        for dx, color in ((18, "ff5f57"), (38, "febc2e"), (58, "28c840")):
            fill(x + dx - 3, y + 16, 7, 7, color)

    if scene == "files" or ghost:
        caption(150, 70)
    if scene == "drag":
        caption(150, 22)
    if scene == "drag-up":
        caption(150, 6)
    if scene == "launcher" and body:
        fill(364, 260, 552, 2)
    if scene == "calculator":
        caption(290, 40)
        if body:
            fill(317, 140, 2, 20)
    if scene == "settings":
        caption(140, 8)
        if body:
            fill(160, 136, 220, 26)
    if scene == "monitor":
        caption(110, 60)
        if body:
            fill(128, 111, 55, 22)
    for point in arrows:
        draw_arrow(pixels, 1280, *point)
    return b"P6\n1280 800\n255\n" + pixels


class DesktopTests(unittest.TestCase):
    def test_mode_requires_ordered_evidence_for_this_backend(self):
        name = "virtio-gpu-pci"
        self.assertEqual(live.desktop_mode(LOG, name), (1280, 800))
        fallback = FALLBACK.replace("1280x800", "1024x768")
        self.assertEqual(live.desktop_mode(fallback, "std-vga"), (1024, 768))
        self.assertIsNone(live.desktop_mode(LOG.replace("[info]", "[crash]"), name))
        for bad in (fallback, LOG + LOG, LOG.replace("1280x800", "800x600"),
                    LOG.replace("分辨率=1280x800", "分辨率=800x600"),
                    "\n".join(reversed(LOG.splitlines()))):
            with self.assertRaises(ValueError):
                live.desktop_mode(bad, name)

    def test_vga_requires_no_device_before_fallback_and_mouse_after_output(self):
        warning, ready, mouse, *desktop = FALLBACK.splitlines(True)
        for bad in (FALLBACK.replace(warning, ""), warning + FALLBACK,
                    FALLBACK.replace("NoScanout", "Geometry"), ready + warning + mouse + "".join(desktop),
                    warning + mouse + ready + "".join(desktop), FALLBACK.replace("ID=0x04", "ID=0xFF")):
            with self.subTest(log=bad), self.assertRaises(ValueError):
                live.desktop_mode(bad, "std-vga")

    @patch.object(live, "QmpSession")
    def test_shutdown_requires_confirmed_quit_even_if_shutdown_event_arrives(self, connect):
        session = connect.return_value
        session.f = io.StringIO('{"event":"SHUTDOWN"}\n{"return":{},"id":"desktop-quit"}\n')
        self.assertEqual(live.quit_desktop(1234), [])
        # QEMU 10.2 closes the socket with unread trailing whitespace. Even
        # a single LF can reset TCP before the tagged return reaches us.
        wire = session.s.sendall.call_args.args[0] if session.s.sendall.called else b""
        self.assertTrue(wire.endswith(b"}"))
        self.assertEqual(json.loads(wire), {"execute": "quit", "id": "desktop-quit"})
        for reply in ('{"event":"SHUTDOWN"}\n', '{"error":{"class":"GenericError"}}',
                      '{"return":{},"id":"wrong"}'):
            session.f = io.StringIO(reply)
            self.assertTrue(live.quit_desktop(1234))
        self.assertEqual(session.close.call_count, 4)
        connect.side_effect = ConnectionRefusedError
        self.assertTrue(live.quit_desktop(1234))

    def test_mouse_must_be_enabled_exactly_once_for_the_active_mode(self):
        mouse = LOG.splitlines(keepends=True)[1]
        for bad in (LOG.replace(mouse, ""), LOG + mouse, LOG.replace("屏幕=1280x800", "屏幕=1024x768"),
                    LOG.replace("ACK=0xFA", "ACK=0x00"), LOG.replace("IRQ=12", "IRQ=1"),
                    LOG.replace(mouse, mouse.replace("[info]", "[crash]"))):
            with self.assertRaisesRegex(ValueError, "mouse"):
                live.desktop_mode(bad, "virtio-gpu-pci")

    @patch.object(live, "QmpSession")
    def test_right_click_requires_two_confirmed_events(self, connect):
        session = connect.return_value
        session.f = io.StringIO('{"event":"RESET"}\n{"return":{},"id":"right-down"}\n'
                               '{"return":{},"id":"right-up"}\n')
        session._send.side_effect = lambda cmd: self.append(packet(0, 0, 10 if cmd["id"] == "right-down" else 8))
        live._buttons(1234, "right", True, False, receipts=self.receipts)
        events = [c.args[0]["arguments"]["events"][0] for c in session._send.call_args_list]
        self.assertEqual(events, [{"type": "btn", "data": {"button": "right", "down": down}}
                                  for down in (True, False)])
        for reply in ("", '{"error":"rejected"}', '{"id":"wrong","return":{}}'):
            session.f = io.StringIO(reply)
            with self.assertRaises(ValueError):
                live._buttons(1234, "right", True, False, receipts=self.receipts)
        self.assertEqual(session.close.call_count, 4)

    @patch.object(live.time, "sleep")
    @patch.object(live, "QmpSession")
    def test_motion_is_bounded_and_confirmed(self, connect, sleep):
        session = connect.return_value
        session.f = io.StringIO('{"return":{},"id":"move-205--117"}\n'
                               '{"return":{},"id":"move-105--17"}\n'
                               '{"return":{},"id":"move-5-0"}\n')
        reports = iter((packet(100, 100, 8) + cursor(200, 100),
                        packet(100, 17, 8) + TRANSFER + cursor(300, 83, "update"),
                        packet(5, 0, 8) + cursor(305, 83), ""))
        session._send.side_effect = lambda cmd: self.append(next(reports))
        live._move(1234, (100, 200), (305, 83), self.receipts)
        events = [c.args[0]["arguments"]["events"] for c in session._send.call_args_list]
        self.assertEqual([{e["data"]["axis"]: e["data"]["value"] for e in batch} for batch in events],
                         [{"x": 100, "y": -100}, {"x": 100, "y": -17}, {"x": 5}])
        session.f = io.StringIO('{"error":{"class":"GenericError"}}\n')
        with self.assertRaisesRegex(ValueError, "move"):
            live._move(1234, (1, 0), (1, 1), self.receipts)
        self.assertEqual(session.close.call_count, 2)

    def test_input_cannot_advance_on_qmp_ack_alone(self):
        self.append(packet(-100, 100, 0x18) + cursor(540, 300))
        self.receipts.start((640, 400))
        with patch.object(live, "QmpSession") as connect, \
                patch.object(live.time, "sleep", side_effect=self.stop):
            session = connect.return_value
            session.f = io.StringIO('{"return":{},"id":"move--378--311"}\n')
            with self.assertRaisesRegex(ValueError, "540, 300"):
                live._move(1234, (640, 400), (262, 89), self.receipts)
            self.assertEqual(session._send.call_count, 1)
            session.close.assert_called_once()

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.serial = self.root / "serial.log"
        self.serial.write_text(LOG, encoding="utf-8")
        self.trace = self.root / "trace.log"
        self.trace.write_text(BOOT, encoding="ascii")
        self.stopped = False
        self.receipts = live.InputReceipts(self.trace, 4, True, live.time.monotonic() + 20,
                                           lambda: self.stopped)

    def append(self, text):
        with self.trace.open("a", encoding="ascii") as stream:
            stream.write(text)

    def stop(self, _):
        self.stopped = True

    def motion_probe(self, tick=TICK, sweep=SWEEP + BARRIER):
        # The fresh cycle only arrives after parking. An old copy in the
        # trace must never satisfy the positive control.
        self.append(TICK + SWEEP + BARRIER)
        self.stopped = False
        pending = [tick]

        def advance(_):
            if pending:
                self.append(pending.pop())
            else:
                self.stopped = True

        def move(port, start, end, receipts, **kwargs):
            if end == (608, 24):
                self.append(sweep)

        with patch.object(live.time, "sleep", side_effect=advance), \
                patch.object(live, "_move", side_effect=move) as motion:
            result = live._probe_cursor_motion(1234, (640, 400), self.receipts)
            path = [(640, 400), (640, 24), (736, 24), (832, 24), (736, 24),
                    (640, 24), (608, 24), (640, 400)]
            self.assertEqual(motion.call_args_list, [
                call(1234, a, b, self.receipts, **({"expect": "move"} if 1 <= i <= 5 else {}))
                for i, (a, b) in enumerate(zip(path, path[1:]))])
            return result

    def test_pure_motion_ends_at_the_next_move_not_at_the_last_sample(self):
        result = self.motion_probe(sweep=SWEEP + BARRIER + SCANOUT)
        self.assertEqual((len(result["moves"]), result["transfers"], result["flushes"]), (4, 0, 0))
        for bad in (SCANOUT + SWEEP, SWEEP + SCANOUT, SWEEP + TRANSFER,
                    SWEEP + TICK.splitlines(True)[1], SWEEP + TICK,
                    SWEEP.replace(cursor(832, 24), SCANOUT + cursor(832, 24))):
            with self.subTest(events=bad), self.assertRaisesRegex(ValueError, "pure motion"):
                self.motion_probe(sweep=bad + BARRIER)

    def test_pure_motion_requires_fresh_calibration_and_exact_cursor_path(self):
        for bad in ("", TICK.replace(SCANOUT, ""), TICK.replace("x 1000", "x 0")):
            with self.subTest(tick=bad), self.assertRaisesRegex(ValueError, "missing device receipt"):
                self.motion_probe(tick=bad)
        for bad in (SWEEP, BARRIER, SWEEP.replace("x 832", "x 831") + BARRIER,
                    SWEEP.replace("move,", "update,") + BARRIER, SWEEP + HIDE + BARRIER):
            with self.subTest(events=bad), self.assertRaises(ValueError):
                self.motion_probe(sweep=bad)

    def idle_probe(self, cycles=(TICK,) * 4, *, period_us=1_000_000, host_us=None, tail="", untimed=False):
        # Cross midnight. Deliver the park and calibration in the same read,
        # and keep an old successful measurement before the input boundary.
        start = datetime(2026, 12, 30, 23, 59, 59, 995000)

        def timed(text, us):
            if untimed and us == period_us:
                return text
            return "".join((start + timedelta(microseconds=us + 1000 * i)).isoformat(
                timespec="microseconds") + "Z " + line for i, line in enumerate(text.splitlines(True)))

        park = timed(cursor(640, 24), -10000)
        self.append(park + "".join(timed(TICK, i * 1000000) for i in range(4)))
        self.stopped = False
        pending = [timed(tick, i * period_us) for i, tick in enumerate(cycles)]
        now = [live.time.monotonic()]
        self.receipts.deadline = now[0] + 20

        def move(port, a, b, receipts, **kwargs):
            if b == (640, 24):
                self.append(park + (pending.pop(0) if pending else ""))
            else:
                self.append(timed(tail + "input_event_rel con -1, axis y, value 100\n", 4 * period_us))

        def advance(_):
            if not pending:
                self.stopped = True
                return
            now[0] += (period_us if host_us is None else host_us) / 1000000
            self.append(pending.pop(0))

        with patch.object(live, "_move", side_effect=move) as motion, \
                patch.object(live.time, "monotonic", side_effect=lambda: now[0]), \
                patch.object(live.time, "sleep", side_effect=advance):
            result = live._probe_idle(1234, (640, 400), self.receipts)
            self.assertEqual([c.args[2] for c in motion.call_args_list], [(640, 24), (640, 400)])
            return result

    def test_idle_measures_three_quiet_gaps_and_rates_excluding_calibration(self):
        result = self.idle_probe(period_us=800000)
        self.assertEqual(result["bytes_per_cycle"], 494528)
        self.assertEqual(result["pixels_per_cycle"], 123632)
        self.assertEqual(result["elapsed_us"], 2400000)
        self.assertEqual(result["bytes_per_second"], 618160)
        self.assertEqual([r["bytes"] for r in result["regions"]], [184320, 134144, 176064])
        self.assertEqual([r["bytes_per_second"] for r in result["regions"]], [230400, 167680, 220080])
        self.assertEqual(len(result["intervals"]), 3)
        for item in result["intervals"]:
            self.assertEqual((item["quiet_us"], item["period_us"]), (795000, 800000))
            self.assertEqual((item["idle_transfers"], item["idle_flushes"]), (0, 0))
            self.assertEqual((item["transfers"], item["flushes"]), (3, 3))
            self.assertEqual(item["bytes_per_second"], 618160)

    def test_idle_rejects_replay_missing_events_bad_order_and_wrong_rectangles(self):
        for cycles in ((), (TICK,) * 3, (TICK,) * 3 + (TICK.rstrip(),)):
            with self.subTest(length=len(cycles)), self.assertRaisesRegex(ValueError, "missing device receipt"):
                self.idle_probe(cycles)
        lines = TICK.splitlines(True)
        for bad in (SCANOUT + TICK, TICK + SCANOUT, TICK + TRANSFER, TICK + lines[1],
                    TICK.replace(SCANOUT, "", 1), TICK.replace(lines[3], ""),
                    TICK.replace(lines[3], lines[1]), "".join(lines[2:] + lines[:2]),
                    TICK.replace("x 1000", "x 1020"), TICK.replace("h 128", "h 0"),
                    TICK.replace("res 0x1,", "res 0x2,"), TICK.replace("w 1280", "w 1281")):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.idle_probe((TICK, bad, TICK, TICK))
        with self.assertRaises(ValueError):
            self.idle_probe(tail=SCANOUT)

    def test_idle_rejects_input_and_cursor_activity_even_during_calibration(self):
        for event in (cursor(641, 24), HIDE, packet(0, 0, 8), escape(True), "ps2_read_data 0xabc\n",
                      "input_event_rel con -1, axis y, value 1\n", "input_event_btn con -1, btn left\n",
                      "input_event_key_number con -1, key number 1\n", "ps2_put_keycode 0xdef keycode 0x76\n"):
            for i in (0, 2):
                cycles = [TICK] * 4
                cycles[i] = event + TICK
                with self.subTest(event=event, cycle=i), self.assertRaises(ValueError):
                    self.idle_probe(cycles)

    def test_idle_rejects_missing_time_backwards_clock_and_unmeasurable_gaps(self):
        for period, host in ((5000, 5000), (50000, 50000), (-1, 1000000),
                             (1000000, 0), (1000000, 1200000)):
            with self.subTest(period=period, host=host), self.assertRaises(ValueError):
                self.idle_probe(period_us=period, host_us=host)
        with self.assertRaises(ValueError):
            self.idle_probe(untimed=True)

    @patch.object(live, "qmp_input_key", return_value="")
    def test_esc_must_reach_one_keyboard_in_order(self, key):
        self.receipts.mouse = "0xabc"
        press, release = escape(True), escape(False)
        for down, bad in ((True, press.replace("esc", "tab")), (True, release),
                          (True, press.replace("0x76", "0x0d")), (True, press.replace("0xdef", "0xabc")),
                          (True, press.replace("ps2_read_data 0xdef", "ps2_read_data 0xabc")),
                          (True, ""), (False, release.replace("0xf0", "0x76")),
                          (False, release.replace("0xdef", "0xaaa")), (False, release.rstrip())):
            self.stopped = False
            self.append(press + release)  # Perfect evidence before the command must not count.
            key.side_effect = lambda _p, _keys, edge: self.append(bad if edge == down else press)
            with self.subTest(edge=down, bad=bad), patch.object(live.time, "sleep", side_effect=self.stop), \
                    self.assertRaisesRegex(ValueError, "esc"):
                self.receipts.escape(1234)
        self.stopped = False
        key.side_effect = lambda _p, _keys, edge: self.append(escape(edge))
        self.receipts.escape(1234)
        self.assertEqual([item["event"] for item in self.receipts.history[-2:]], ["esc-down", "esc-up"])

    @patch.object(live, "QmpSession")
    def test_shape_change_requires_one_fresh_upload_and_same_shape_requires_move(self, connect):
        session = connect.return_value
        p = packet(0, 17, 8)
        update = cursor(262, 72, "update")
        move = cursor(262, 72)
        for expect, bad in (("update", p + move), ("move", p + TRANSFER + update),
                            ("update", TRANSFER + p + update), ("update", p + TRANSFER * 2 + update),
                            ("update", packet(0, 17, 8, 3) + TRANSFER + "ps2_read_data 0xabc\n" + update),
                            ("update", p + TRANSFER + cursor(262, 89, "update")),
                            ("update", p + p + TRANSFER + update)):
            self.stopped = False
            session._send.side_effect = lambda cmd: self.append(bad)
            session.f = io.StringIO('{"return":{},"id":"move-0--17"}\n')
            with self.subTest(expected=expect, bad=bad), patch.object(live.time, "sleep", side_effect=self.stop), \
                    self.assertRaises(ValueError):
                live._move(1234, (262, 89), (262, 72), self.receipts, expect=expect)

    @patch.object(live, "QmpSession")
    def test_device_identity_and_lost_mouse_packet(self, connect):
        session = connect.return_value
        self.receipts.mouse = "0xabc"
        p = packet(0, 0, 9)
        for bad in ("", p.replace("0xabc", "0xdef"), packet(0, 0, 10), packet(0, 0, 9, 3),
                    p.rstrip(), "ps2_read_data 0xabc\n" * 4):
            self.stopped = False
            self.append(p)
            session._send.side_effect = lambda cmd: self.append(bad)
            session.f = io.StringIO('{"return":{},"id":"left-down"}\n')
            with self.subTest(bad=bad), patch.object(live.time, "sleep", side_effect=self.stop), \
                    self.assertRaises(ValueError):
                live._buttons(1234, "left", True, receipts=self.receipts)
            self.assertEqual(self.receipts.buttons, 0)

    def test_cursor_start_rejects_firmware_texture_and_missing_or_false_upload(self):
        self.trace.write_text("".join("1@12.3:" + s for s in BOOT.splitlines(True)), encoding="ascii")
        self.receipts.start((640, 400))
        for bad in (BOOT.replace("w 64", "w 1280"), BOOT.replace(TRANSFER, ""),
                    BOOT.replace("update,", "move,"), BOOT.replace("x 640", "x 0"),
                    BOOT.replace("res 0x2", "res 0x0"), BOOT.replace("scanout 0", "scanout 1")):
            self.trace.write_text(bad, encoding="ascii")
            with self.assertRaisesRegex(ValueError, "initial cursor"):
                self.receipts.start((640, 400))

    def test_software_fallback_requires_one_oom_then_hide_and_scanout_only(self):
        self.assertTrue(live.check_desktop_log(OOM_LOG, "virtio-vga"))
        self.assertFalse(live.check_desktop_log(OOM_LOG, "virtio-vga", cursor_oom=True))
        for bad in (LOG, OOM_LOG + OOM, OOM + LOG, LOG + OOM, OOM_LOG.replace("OutOfMemory", "Transport"),
                    OOM_LOG + "[warn] 0x00000006 display-output: cursor hide failed Transport\n",
                    OOM_LOG + "[warn] 0x00000006 desktop-ui: present failed Unavailable\n"):
            with self.subTest(log=bad):
                self.assertTrue(live.check_desktop_log(bad, "virtio-vga", cursor_oom=True))
        self.trace.write_text(TRANSFER + OOM_TRACE, encoding="ascii")
        live.check_cursor_fallback(self.trace)
        for bad in (BOOT, OOM_TRACE.replace("w 64", "w 32"), OOM_TRACE.replace(HIDE, ""),
                    OOM_TRACE.replace("res 0x0", "res 0x2"), OOM_TRACE.replace("res 0x1", "res 0x2"),
                    OOM_TRACE + HIDE, OOM_TRACE + BOOT, OOM_TRACE + TRANSFER,
                    OOM_TRACE + cursor(100, 200), OOM_TRACE.rstrip()):
            self.trace.write_text(bad, encoding="ascii")
            with self.subTest(trace=bad), self.assertRaises(ValueError):
                live.check_cursor_fallback(self.trace)

    @patch.object(live, "QmpSession")
    def test_drag_rejects_wrong_button_wrong_device_and_missing_or_stale_cursor(self, connect):
        session = connect.return_value
        pos = cursor(262, 41)
        motion = packet(0, 48, 9)
        for bad in (packet(0, 48, 8) + pos, packet(0, -48, 9) + pos,
                    packet(0, 48, 9, 3) + "ps2_read_data 0xdef\n" + pos,
                    motion + cursor(262, 89), motion + pos.replace("res 0x2", "res 0x0"),
                    motion + pos.replace("move,", "update,"), motion + TRANSFER + pos,
                    motion + pos.rstrip(), motion, pos):
            self.stopped = False
            self.trace.write_text(BOOT, encoding="ascii")
            self.receipts.buttons = 1
            session._send.side_effect = lambda cmd: self.append(bad)
            session.f = io.StringIO('{"return":{},"id":"move-0--48"}\n')
            with self.subTest(bad=bad), patch.object(live.time, "sleep", side_effect=self.stop), \
                    self.assertRaises(ValueError):
                live._move(1234, (262, 89), (262, 41), self.receipts)

    @patch.object(live, "QmpSession")
    def test_vga_waits_for_all_bytes_but_has_no_cursor_queue(self, connect):
        receipts = live.InputReceipts(self.trace, 3, False, live.time.monotonic() + 30, lambda: self.stopped)
        session = connect.return_value
        session._send.side_effect = lambda cmd: self.append(packet(0, -10, 40, 2))
        session.f = io.StringIO('{"return":{},"id":"move-0-10"}\n')
        with patch.object(live.time, "sleep", side_effect=lambda _: self.append("ps2_read_data 0xabc\n")):
            live._move(1234, (100, 100), (100, 110), receipts)
        self.assertEqual(receipts.history[0]["reads"], 3)
        self.assertNotIn("cursor", receipts.history[0])

    @patch.object(live, "QmpSession")
    def test_corner_overrun_checks_actual_input_and_clamped_output(self, connect):
        session = connect.return_value
        for start, target, step, bs in (((16, 16), (0, 0), -16, 0x18),
                                        ((1254, 768), (1270, 784), 16, 0x28)):
            def send():
                session.f = io.StringIO(f'{{"return":{{}},"id":"move-{step}-{step}"}}\n')
                live._move(1234, start, target, self.receipts, overshoot=(step, step))

            for motion, pos in ((step, target), (step * 2, start), (step * 2, (1279, 799))):
                session._send.side_effect = lambda cmd: self.append(packet(motion, -motion, bs) + cursor(*pos))
                with self.subTest(start=start, motion=motion, pos=pos), self.assertRaises(ValueError):
                    send()
            session._send.side_effect = lambda cmd: self.append(packet(step * 2, -step * 2, bs) + cursor(*target))
            send()
            events = session._send.call_args.args[0]["arguments"]["events"]
            self.assertEqual([event["data"]["value"] for event in events], [step * 2] * 2)
            self.assertEqual(self.receipts.history[-1]["position"], target)

    def test_software_arrow_needs_correct_hotspot_without_ghost(self):
        width, height = 1024, 768
        pixels = bytearray(width * height * 3)

        def visible(name):
            return live._controls(width, height, pixels, name)["visible"]

        for name, x, y in (("top-left", 0, 0), ("bottom-right", 1014, 752)):
            pixels[:] = bytes(len(pixels))
            self.assertFalse(visible(name))
            draw_arrow(pixels, width, x + 1, y)
            self.assertFalse(visible(name))
            draw_arrow(pixels, width, x, y)
            self.assertTrue(visible(name))
            pixels[3 * ((y + 3) * width + x + 1)] = 0
            self.assertFalse(visible(name))
        draw_arrow(pixels, width, 0, 0)
        draw_arrow(pixels, width, 1014, 752)
        self.assertFalse(visible("top-left"))
        self.assertFalse(visible("bottom-right"))

    @patch.object(live, "qmp_screendump", return_value="")
    def test_unwritten_and_invalid_frames(self, dump):
        path = self.root / "stale.ppm"
        path.write_bytes(screenshot())
        with self.assertRaisesRegex(ValueError, "fresh"):
            live._frame(1234, path, (1280, 800))
        for i, frame in enumerate((b"P6\n1280 800\n255\n", b"P6\n1 1\n255\nabc",
                                   b"P6\n1280 800\n255\n" + bytes(1280 * 800 * 3),
                                   screenshot().replace(b"\x12\x17\x22", b"\x22\x17\x12"))):
            def write(_port, dest, **kwargs):
                dest.write_bytes(frame)
            dump.side_effect = write
            with self.assertRaises(ValueError):
                live._frame(1234, self.root / f"bad{i}.ppm", (1280, 800))

    def capture(self, *screens, pci_errors=(), key_error="", cursor_oom=False, cursor_motion=False, idle=False):
        pending = list(screens)
        gpu = "virtio-vga" if cursor_oom else "virtio-gpu-pci"
        if cursor_oom:
            self.serial.write_bytes(OOM_LOG.encode("utf-8"))
            self.trace.write_text(OOM_TRACE, encoding="ascii")

        def dump(port, path, *, device, head):
            self.assertEqual((port, device, head), (1234, "aurora-gpu", 0))
            path.write_bytes(pending.pop(0))
            return ""

        with patch.object(live.time, "sleep"), patch.object(live, "qmp_screendump", dump), \
                patch.object(live, "probe_gpu", return_value={"errors": list(pci_errors)}) as pci, \
                patch.object(live, "_probe_cursor_motion", return_value={"transfers": 0}) as probe, \
                patch.object(live, "_probe_idle", return_value={"bytes_per_cycle": 494528}) as idle_probe, \
                patch.object(live, "_buttons") as click, patch.object(live, "_move") as move, \
                patch.object(live.InputReceipts, "escape",
                             side_effect=ValueError(key_error) if key_error else None) as key:
            errors = live.capture_desktop(1234, self.serial, self.root, gpu,
                                          30, lambda: not pending, trace_path=self.trace,
                                          cursor_oom=cursor_oom, cursor_motion=cursor_motion, idle=idle)
            pci.assert_called_once_with(1234, gpu)
            if not errors:
                self.assertFalse(pending)
                self.assertEqual(probe.call_count, int(cursor_motion))
                self.assertEqual(idle_probe.call_count, int(idle))
                self.assertEqual(move.call_args.args[3].hardware, not cursor_oom)
                self.assertEqual(click.call_args_list, [call(1234, "right", True, False, receipts=ANY),
                                 call(1234, "left", True, receipts=ANY), call(1234, "left", False, receipts=ANY)]
                                 + [call(1234, "left", True, False, receipts=ANY)] * 4)
                resize = [
                    call(1234, (262, 89), (262, 72), ANY, expect="update"),
                    call(1234, (262, 72), (263, 72), ANY, expect="move"),
                    call(1234, (263, 72), (262, 89), ANY, expect="update"),
                ]
                self.assertEqual(move.call_args_list, [
                    call(1234, (640, 400), (16, 16), ANY),
                    call(1234, (16, 16), (0, 0), ANY, overshoot=(-16, -16)),
                    call(1234, (0, 0), (262, 89), ANY),
                    *([] if cursor_oom else resize),
                    call(1234, (262, 89), (262, 41), ANY),
                    call(1234, (262, 41), (395, 719), ANY),
                    call(1234, (395, 719), (497, 401), ANY),
                    call(1234, (497, 401), (827, 719), ANY),
                    call(1234, (827, 719), (1254, 768), ANY),
                    call(1234, (1254, 768), (1270, 784), ANY, overshoot=(16, 16)),
                    call(1234, (1270, 784), (582, 719), ANY)])
                key.assert_called_once_with(1234)
        manifest = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["errors"], errors)
        if not errors:
            self.assertEqual("pure_motion" in manifest, cursor_motion)
            self.assertEqual(manifest.get("idle"), {"bytes_per_cycle": 494528} if idle else None)
        return errors

    def test_live_input_and_each_window_with_real_ppm_reader(self):
        scenes = ("drag", "launcher", "calculator", "settings", "monitor")
        for options in ({}, {"cursor_motion": True}, {"idle": True}):
            self.assertEqual(self.capture(screenshot(), screenshot(menu=True), screenshot(tick=True),
                                         *(screenshot(scene=name) for name in scenes), **options), [])
        report = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        for name in scenes:
            self.assertTrue(report["frames"][name]["visible"])

    def test_oom_requires_initial_software_pointer_then_motion_and_live_windows(self):
        centre, top, bottom = (640, 400), (0, 0), (1270, 784)
        boot = screenshot(arrows=[centre])
        sequence = [boot, screenshot(menu=True), boot, screenshot(arrows=[top]),
                    *(screenshot(scene=s) for s in ("drag", "launcher", "calculator", "settings")),
                    screenshot(arrows=[bottom]), screenshot(scene="monitor")]
        self.assertEqual(self.capture(*sequence, cursor_oom=True), [])
        report = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(report["fault"], "cursor-oom")
        self.assertTrue(report["frames"]["desktop"]["centre_arrow"])
        for i, bad, reason in ((0, screenshot(), "software cursor"),
                               (3, screenshot(arrows=[centre, top]), "top-left"),
                               (4, boot, "drag"),
                               (8, screenshot(arrows=[top, bottom]), "bottom-right"),
                               (9, sequence[7], "monitor")):
            with self.subTest(reason=reason):
                self.assertIn(reason, self.capture(*sequence[:i], bad, cursor_oom=True)[0])

    def test_hardware_cursor_must_not_leave_a_second_arrow_in_scanout(self):
        self.assertIn("software cursor", self.capture(screenshot(arrows=[(640, 400)]))[0])

    def test_drag_requires_old_caption_to_disappear_and_new_one_to_appear(self):
        base = (screenshot(), screenshot(menu=True), screenshot())
        for bad in (screenshot(tick=True), screenshot(scene="drag", ghost=True)):
            self.assertIn("drag", self.capture(*base, bad)[0])

    def test_drag_checks_each_pixel_and_glass_dock_only_on_first_step(self):
        original = bytes(1280 * 800 * 3)
        for name, count in (("drag", 225588), ("drag-up", 309408), ("drag-back", 309408)):
            outside = live._check_drag_pixels(original, original, name=name, outside=True)
            inside = live._check_drag_pixels(original, original, name=name)
            self.assertEqual((outside, outside + inside), (count, 1280 * 800))
            for x, y, external in ((101, 0, True), (102, 0, False), (1197, 651, False),
                                   (1198, 651, True), (500, 600, False), (500, 652, name != "drag"),
                                   (350, 700, True), (351, 700, name != "drag"),
                                   (928, 753, name != "drag"), (929, 753, True),
                                   (355, 754, True), (1279, 799, True), (1200, 200, True)):
                bad = bytearray(original)
                bad[(y * 1280 + x) * 3 + 2] = 1
                with self.subTest(name=name, point=(x, y)), self.assertRaisesRegex(
                        ValueError, rf"mismatch at \({x},{y}\)"):
                    live._check_drag_pixels(bad, original, name=name, outside=external)
        with self.assertRaisesRegex(ValueError, "size"):
            live._check_drag_pixels(original[:-1], original, name="drag")

    def drag_probe(self, *, corrupt=None, trace_change=lambda s: s, ref_change=lambda s: s):
        full = SCANOUT + "virtio_gpu_cmd_res_flush res 0x1, w 1280, h 800, x 0, y 0\n"
        part = SCANOUT + "virtio_gpu_cmd_res_flush res 0x1, w 1160, h 652, x 102, y 0\n"
        press = "input_event_btn con -1, button left, down 1\n"
        release = "input_event_btn con -1, button left, down 0\n"
        events = (TICK + press + cursor(262, 41) + full + TICK + cursor(262, 25) + part
                  + TICK + cursor(262, 41) + part + release)
        self.append(events)  # A previous successful run cannot satisfy calibration.
        self.stopped = False
        pending = [trace_change(events)]
        report = {}

        def advance(_):
            if pending:
                self.append(pending.pop())
            else:
                self.stopped = True

        def dump(port, path, *, device, head):
            self.assertEqual((port, device, head), (1234, "aurora-gpu", 0))
            name = path.stem
            scene = "files" if name == "before-drag" else "drag-up" if name.endswith("-up") else "drag"
            data = bytearray(screenshot(scene=scene))
            if corrupt and name == corrupt[0]:
                _, x, y = corrupt
                data[len(data) - 1280 * 800 * 3 + (y * 1280 + x) * 3] ^= 1
            path.write_bytes(data)
            return ""

        positions = iter((41, 25))
        def esc(port):
            self.append(ref_change(escape(True) + TRANSFER + cursor(262, next(positions), "update")
                                   + SCANOUT + escape(False) + full[len(SCANOUT):]))

        with patch.object(live.time, "sleep", side_effect=advance), \
                patch.object(live, "qmp_screendump", side_effect=dump), \
                patch.object(live, "_move"), patch.object(live, "_buttons"), \
                patch.object(self.receipts, "escape", side_effect=esc):
            end = live._probe_drag(1234, self.root, self.receipts, {}, lambda *args: None, report)
            self.assertEqual(end, (262, 25))
        return report

    def test_drag_requires_full_repaint_and_unchanged_surroundings_despite_ticks(self):
        report = self.drag_probe()
        self.assertEqual(report["periodic_refreshes"], ["drag-up", "drag-back"])
        self.assertEqual([s["outside_pixels"] for s in report["steps"]], [225588, 309408, 309408])
        self.assertEqual([s["repaint_pixels"] for s in report["steps"]], [798412, 714592, 714592])
        for name, x, y, reason in (("drag", 500, 600, "full repaint"), ("drag", 514, 610, "full repaint"),
                                   ("drag-up", 500, 570, "full repaint"), ("drag-back", 1100, 190, "full repaint"),
                                   ("drag", 100, 321, "outside damage"), ("drag-up", 1200, 240, "outside damage"),
                                   ("drag-back", 500, 652, "outside damage"), ("drag-back", 1190, 780, "outside damage"),
                                   ("reference", 353, 700, "full repaint"), ("reference-up", 1149, 565, "full repaint")):
            with self.subTest(point=(name, x, y)), self.assertRaisesRegex(
                    ValueError, rf"{reason} mismatch at \({x},{y}\)"):
                self.drag_probe(corrupt=(name, x, y))

    def test_drag_rejects_full_upload_after_complete_periodic_refresh(self):
        # TCG run-010: a valid clock cycle preceded the second MOVE, but
        # the following transfer still covered the entire scanout.
        partial = "w 1160, h 652, x 102, y 0"
        full = "w 1280, h 800, x 0, y 0"
        with self.assertRaisesRegex(ValueError, f"drag-up: expected .*{partial}, got .*{full}"):
            self.drag_probe(trace_change=lambda s: s.replace(partial, full, 1))

    def test_drag_rejects_stale_missing_extra_or_reordered_device_evidence(self):
        # The trace offset can split a periodic cycle before the Esc key.
        # Only a fresh transfer after key-down can prove the full repaint.
        tick_tail = TICK[TICK.rindex(SCANOUT):]
        self.drag_probe(ref_change=lambda s: tick_tail + s)
        flush = "virtio_gpu_cmd_res_flush res 0x1, w 1280, h 800, x 0, y 0\n"

        def stale_repaint(events):
            # Key-up separates XFER and FLUSH in this fixture.
            return SCANOUT + flush + events.replace(SCANOUT, "").removesuffix(flush)

        with self.assertRaisesRegex(ValueError, "after Esc"):
            self.drag_probe(ref_change=stale_repaint)
        for change in (lambda s: "", lambda s: s.replace("down 1", "down 0"),
                       lambda s: s.replace("w 1160", "w 1280"), lambda s: s.replace("x 102", "x 101"),
                       lambda s: s.replace("h 652", "h 651"), lambda s: s.replace("x 262", "x 263"),
                       lambda s: s.replace(TICK + cursor(262, 25), TICK[:-80] + cursor(262, 25)),
                       lambda s: s.replace(cursor(262, 25), cursor(262, 25) + TRANSFER),
                       lambda s: s.replace("input_event_btn", SCANOUT + "input_event_btn"),
                       lambda s: s.replace("down 0", "down 1")):
            with self.assertRaises(ValueError):
                self.drag_probe(trace_change=change)
        for change in (lambda s: s.replace("h 800", "h 799"), lambda s: s.replace("x 262", "x 263"),
                       lambda s: s.replace(escape(True), ""), lambda s: s.replace(SCANOUT, "")):
            with self.assertRaises(ValueError):
                self.drag_probe(ref_change=change)

    def test_blank_controls_or_wrong_window_fail(self):
        for name in ("launcher", "calculator", "settings", "monitor"):
            for bad in (screenshot(scene=name, body=False), screenshot(scene="drag")):
                controls = live._controls(1280, 800, bad.split(b"\n", 3)[-1], name)
                self.assertFalse(controls["visible"], name)

    def test_narrow_vga_clamps_the_files_and_monitor_windows(self):
        self.assertEqual(live._files_origin(1024, 768), (24, 70))
        self.assertEqual(live._files_origin(800, 600), (8, 8))
        pixels = bytearray(1024 * 768 * 3)
        for x, color in ((26, "ff5f57"), (46, "febc2e"), (66, "28c840")):
            i = (79 * 1024 + x) * 3
            pixels[i:i + 3] = bytes.fromhex(color)
        for y in range(111, 133):
            i = (y * 1024 + 26) * 3
            pixels[i:i + 55 * 3] = bytes.fromhex("3d5afe") * 55
        self.assertTrue(live._controls(1024, 768, pixels, "monitor")["visible"])

    def test_clock_only_frozen_menu_and_rejected_input_fail(self):
        base, menu = screenshot(), screenshot(menu=True)
        self.assertIn("right-click", self.capture(base, screenshot(tick=True))[0])
        self.assertIn("escape", self.capture(base, menu, menu)[0])
        self.assertIn("rejected", self.capture(base, menu, key_error="rejected")[0])
        self.assertEqual(self.capture(base, pci_errors=["wrong PCI device"]), ["wrong PCI device"])


FULL_SIZE = "w 1280, h 800, x 0, y 0\n"
XFER3 = SCANOUT.replace("0x1", "0x3")
BIND3 = "virtio_gpu_cmd_set_scanout id 0, res 0x3, " + FULL_SIZE
FULL3 = "virtio_gpu_cmd_res_flush res 0x3, " + FULL_SIZE
FIRST_FLIP = XFER3 + BIND3 + FULL3
REUSE = (SCANOUT * 2 + BIND3.replace("0x3", "0x1")
         + "virtio_gpu_cmd_res_flush res 0x1, w 1280, h 36, x 0, y 764\n"
         + "virtio_gpu_cmd_res_flush res 0x1, w 260, h 12, x 1010, y 0\n")
SETUP = ("virtio_gpu_cmd_res_create_2d res 0x1, fmt 0x2, w 1280, h 800\n"
         "virtio_gpu_cmd_res_back_attach res 0x1\n" + FIRST_FLIP.replace("0x3", "0x1")
         + BOOT + SCANOUT + FULL3.replace("0x3", "0x1")
         + "virtio_gpu_cmd_res_create_2d res 0x3, fmt 0x2, w 1280, h 800\n")
ATTACH3 = "virtio_gpu_cmd_res_back_attach res 0x3\n"
FLIPS = SETUP + ATTACH3 + FIRST_FLIP + REUSE + FIRST_FLIP
LOW_MEMORY = SETUP + TICK


class FlipTests(unittest.TestCase):
    def check(self, trace, *, spare_oom=False):
        from gpu_flip import check_flip_trace
        return check_flip_trace(trace, spare_oom=spare_oom)

    def test_async_accepts_firmware_input_cursor_and_multiple_rectangles(self):
        firmware = ("virtio_gpu_cmd_res_create_2d res 0x1, fmt 0x2, w 640, h 480\n"
                    "virtio_gpu_cmd_res_back_attach res 0x1\n"
                    "virtio_gpu_cmd_set_scanout id 0, res 0x1, w 640, h 480, x 0, y 0\n"
                    "virtio_gpu_cmd_res_create_2d res 0x2, fmt 0x2, w 1280, h 800\n"
                    "virtio_gpu_cmd_res_back_attach res 0x2\n"
                    "virtio_gpu_cmd_set_scanout id 0, res 0x2, " + FULL_SIZE
                    + FULL3.replace("0x3", "0x2") + TRANSFER + FULL3.replace("0x3", "0x2"))
        trace = FLIPS.replace(BIND3, packet(1, 1, 8) + cursor(641, 399) + BIND3)
        trace = trace.replace(REUSE, TRANSFER + cursor(642, 400, "update") + REUSE)
        self.assertEqual(self.check(firmware + trace), (3, 4))
        self.assertEqual(self.check(LOW_MEMORY, spare_oom=True), (0, 3))

    def test_async_rejects_wrong_slot_incomplete_ownership_or_geometry(self):
        for case, trace in {
            "no attach": FLIPS.replace(ATTACH3, ""),
            "only one flip": SETUP + ATTACH3 + FIRST_FLIP,
            "first partial": FLIPS.replace(FULL3, FULL3.replace("800", "799"), 1),
            "early reuse": FLIPS.replace(BIND3, SCANOUT + BIND3),
            "duplicate bind": FLIPS.replace(BIND3, BIND3 * 2),
            "bind after flush": FLIPS.replace(BIND3 + FULL3, FULL3 + BIND3),
            "wrong head": FLIPS.replace("id 0", "id 1"),
            "wrong slot": FLIPS.replace(REUSE, REUSE.replace("0x1", "0x3")),
            "missing transfer": FLIPS.replace(SCANOUT * 2, SCANOUT),
            "missing last flush": FLIPS[:-len(FULL3)],
            "empty rect": FLIPS.replace("w 260", "w 0"),
            "out of bounds": FLIPS.replace("x 1010", "x 1021"),
            "cursor overwrites controlq": FLIPS.replace(BIND3, TRANSFER + BIND3),
            "corrupt prefix": FLIPS.replace(BIND3, "bad " + BIND3),
            "truncated": FLIPS + XFER3[:18],
            "no local updates": FLIPS.replace(REUSE, FIRST_FLIP.replace("0x3", "0x1")),
        }.items():
            with self.subTest(case=case), self.assertRaises(ValueError):
                self.check(trace)

    def test_spare_oom_requires_attempt_and_synchronous_progress(self):
        for trace in (SETUP, LOW_MEMORY.replace(SETUP, ""), SETUP + ATTACH3 + TICK,
                      LOW_MEMORY + XFER3, LOW_MEMORY + BIND3, LOW_MEMORY + SCANOUT,
                      LOW_MEMORY + TICK.splitlines(True)[1]):
            with self.subTest(tail=trace[-80:]), self.assertRaises(ValueError):
                self.check(trace, spare_oom=True)


SCANOUT_TRACE = (
    "virtio_gpu_cmd_res_xfer_toh_2d res 0x1\n"
    "virtio_gpu_cmd_res_flush res 0x1, w 1280, h 800, x 0, y 0\n"
    "virtio_gpu_cmd_res_xfer_toh_2d res 0x1\n"
    "virtio_gpu_cmd_res_flush res 0x1, w 32, h 32, x 1001, y 701\n"
)


class GpuRunTests(unittest.TestCase):
    """Drive the real Cargo feature closure and run dispatcher without a VM."""
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = self.root = Path(folder.name)
        firmware = root / "template.fd"
        firmware.write_bytes(b"")
        self.enterContext(patch.dict(os.environ, AURORA_QEMU_EXTRA="", AURORA_QEMU_QMP="1234"))
        self.enterContext(patch.multiple(
            aurora, BUILD=root, QEMU=firmware, TARGET="no-elf-for-host-test", RUN_SEQ=0,
            SERIAL_LOG=root / "serial.log", RUN_TIMES=root / "times.tsv", INITRD_FAULT=[None],
            _PREP_STREAK=[], ensure_image=lambda _: b"boot", ovmf_files=lambda: (firmware, firmware),
            kernel_path=lambda _: root / "missing", check_disk_content=lambda _: [],
            ensure_fat_deep=lambda: [], ensure_fat_rw=lambda: []))
        self.popen = self.enterContext(patch.object(aurora.subprocess, "Popen"))
        self.proc = self.popen.return_value.__enter__.return_value
        self.proc.communicate.return_value = ("", "")
        self.proc.poll.return_value = None
        self.desktop = self.enterContext(patch.object(live, "capture_desktop", return_value=[]))
        self.quit = self.enterContext(patch.object(live, "quit_desktop", return_value=[]))
        self.adapter = self.enterContext(patch.object(gpu_scanout, "capture_adapter", return_value=[]))
        self.scanout = self.enterContext(patch.object(gpu_scanout, "capture_scanout", return_value=[]))
        self.check = self.enterContext(patch.object(gpu_scanout, "check_scanout_log", return_value=[]))

    def invoke(self, features="desktop-ui,virtio-gpu", gpu="virtio-gpu-pci", rc=0, log=LOG,
               cursor_oom=False, trace=OOM_TRACE, cursor_motion=False, idle=False, drag=False,
               spare_oom=False):
        def communicate(**_):
            aurora.SERIAL_LOG.write_text(log, encoding="utf-8")
            scanout = features in ("virtio-gpu", "fault-gpu-skip-transfer") and gpu != "std-vga"
            if (cursor_oom or scanout or "gpu-async" in features and gpu != "std-vga") and trace is not None:
                # The last trace records may not appear until QEMU exits.
                path = next(s[5:] for s in self.popen.call_args.args[0] if s.startswith("file="))
                Path(path).write_text(trace, encoding="ascii")
            return "", ""

        self.proc.returncode = rc
        self.proc.communicate.side_effect = communicate
        args = ["aurora.py", "run", "--features", features, "--gpu", gpu]
        if cursor_oom:
            args.append("--gpu-cursor-oom")
        if spare_oom:
            args.append("--gpu-spare-oom")
        if cursor_motion:
            args.append("--gpu-cursor-motion")
        if idle:
            args.append("--gpu-idle")
        if drag:
            args.append("--gpu-drag")
        with patch.object(sys, "argv", args), redirect_stdout(io.StringIO()) as out:
            result = aurora.main()
        return result, out.getvalue()

    def test_desktop_and_vga_fallback(self):
        for gpu in ("virtio-gpu-pci", "virtio-vga", "std-vga"):
            log = LOG if gpu != "std-vga" else FALLBACK
            code, out = self.invoke(gpu=gpu, log=log)
            self.assertEqual(code, 0, out)
            self.assertIn("DESKTOP-OK qemu_rc=0", out)
            self.assertEqual(self.desktop.call_args.args[3], gpu)
            self.assertEqual("-vnc" in self.popen.call_args.args[0], gpu == "std-vga")
            args = self.popen.call_args.args[0]
            self.assertIn("enable=ps2_mouse_send_packet", args)
            self.assertIn("enable=ps2_read_data", args)
            self.assertIn("enable=ps2_put_keycode", args)
            self.assertIn("enable=input_event_key_qcode", args)
            self.assertEqual("enable=virtio_gpu_update_cursor" in args, gpu != "std-vga")
            self.assertNotIn("enable=virtio_gpu_cmd_res_flush", args)
            self.assertNotIn("cursor_motion", self.desktop.call_args.kwargs)
            self.assertNotIn("idle", self.desktop.call_args.kwargs)
            self.assertNotIn("enable=input_event_rel", args)
            self.assertNotIn("-msg", args)
            self.assertIn(f"file={self.desktop.call_args.kwargs['trace_path']}", args)
        self.assertEqual(self.quit.call_args_list, [call(1234)] * 3)
        self.adapter.assert_not_called()
        self.scanout.assert_not_called()
        self.check.assert_not_called()

    def test_concurrent_rebuild_cannot_replace_the_boot_elf_in_run_or_crash_records(self):
        target = self.root / "target"
        elf = target / "debug" / "aurora-kernel"
        elf.parent.mkdir(parents=True)
        elf.write_bytes(b"boot")
        digest = hashlib.sha256(b"boot").hexdigest()
        (self.root / "image-info.txt").write_text(
            f"variant=desktop-ui,virtio-gpu\nelf_sha256={digest}\n", encoding="ascii")

        def replace_during_capture(*args, **kwargs):
            elf.write_bytes(b"default")
            return ["injected failure"]

        self.desktop.side_effect = replace_during_capture
        with patch.multiple(aurora, TARGET=target, kernel_path=lambda _: elf):
            self.assertEqual(self.invoke()[0], 1)
        self.assertEqual(elf.read_bytes(), b"default")
        self.assertEqual((self.root / "run-001.sha256").read_text().strip(),
                         f"{digest}  aurora-kernel")
        self.assertEqual(aurora.RUN_TIMES.read_text().split("\t")[4], digest[:12])
        self.assertEqual((self.root / f"crash-{digest[:12]}.elf").read_bytes(), b"boot")

    def test_pure_motion_only_for_explicit_hardware_desktop(self):
        for invalid in ({"features": "virtio-gpu"}, {"gpu": "std-vga"},
                        {"gpu": "virtio-vga", "cursor_oom": True}):
            with self.assertRaises(SystemExit):
                self.invoke(**invalid, cursor_motion=True)
        self.popen.assert_not_called()
        for gpu in ("virtio-vga", "virtio-gpu-pci"):
            self.assertEqual(self.invoke(gpu=gpu, cursor_motion=True)[0], 0)
            self.assertTrue(self.desktop.call_args.kwargs["cursor_motion"])
            self.assertIn("enable=virtio_gpu_cmd_res_flush", self.popen.call_args.args[0])
            self.assertNotIn("-msg", self.popen.call_args.args[0])
        self.desktop.return_value = ["pure motion: transfers=1"]
        self.assertEqual(self.invoke(cursor_motion=True)[0], 1)

    def test_drag_only_on_explicit_virtio_desktop_and_failure_propagates(self):
        for invalid in ({"features": "virtio-gpu"}, {"features": "desktop-ui"},
                        {"gpu": "std-vga"}, {"gpu": "virtio-gpu-gl-pci"},
                        {"cursor_motion": True}, {"idle": True}, {"cursor_oom": True}):
            with self.subTest(invalid=invalid), self.assertRaisesRegex(SystemExit, "--gpu-drag"):
                self.invoke(drag=True, **invalid)
        self.popen.assert_not_called()
        for gpu in ("virtio-vga", "virtio-gpu-pci"):
            self.assertEqual(self.invoke(gpu=gpu, drag=True)[0], 0)
            self.assertTrue(self.desktop.call_args.kwargs["drag"])
            for event in ("virtio_gpu_cmd_res_flush", "input_event_btn"):
                self.assertIn(f"enable={event}", self.popen.call_args.args[0])
        # Preserve both diagnostics even when QMP quit succeeds.
        for message in ("drag: full repaint mismatch at (500,600): #171d29 expected #2e7e7e",
                        "drag-back: outside damage mismatch at (500,652): #3eadae expected #3fadae"):
            with self.subTest(message=message):
                self.desktop.return_value = [message]
                code, out = self.invoke(drag=True)
                self.assertEqual(code, 1, out)
                self.assertIn("CONTENT-MISMATCH qemu_rc=0", out)
                self.assertIn(message, out)

    def test_async_rejects_single_resource_probes_before_launch(self):
        for probe in ("idle", "drag", "cursor_oom", "cursor_motion"):
            with self.subTest(probe=probe), self.assertRaisesRegex(SystemExit, "gpu-async"):
                self.invoke(features="gpu-async", gpu="virtio-vga", **{probe: True})
        # Cargo also accepts whitespace and package-qualified feature names.
        for features in ("desktop-ui,virtio-gpu, gpu-async",
                         "desktop-ui virtio-gpu gpu-async",
                         "desktop-ui,virtio-gpu,aurora-kernel/gpu-async"):
            with self.subTest(features=features), self.assertRaisesRegex(SystemExit, "gpu-async"):
                self.invoke(features=features, cursor_motion=True)
        self.assertEqual(self.popen.call_count, 0)

    def test_async_requires_real_flips_and_distinguishes_spare_oom(self):
        for gpu in ("virtio-gpu-pci", "virtio-vga"):
            rc, out = self.invoke(features="gpu-async", gpu=gpu, trace=FLIPS)
            self.assertEqual(rc, 0, out)
            self.assertIn("enable=virtio_gpu_cmd_set_scanout", self.popen.call_args.args[0])
            self.assertIn("enable=virtio_gpu_cmd_res_flush", self.popen.call_args.args[0])
        rc, out = self.invoke(features="gpu-async", gpu="virtio-vga", spare_oom=True, trace=LOW_MEMORY)
        self.assertEqual(rc, 0, out)
        self.assertIn("virtio-vga.max_hostmem=4200000", self.popen.call_args.args[0])
        for trace, fault in ((None, False), (LOW_MEMORY, False), (FLIPS, True),
                             (FLIPS + SCANOUT, False), (FLIPS[:-1], False)):
            rc, out = self.invoke(features="gpu-async", gpu="virtio-vga", spare_oom=fault, trace=trace)
            self.assertEqual(rc, 1, out)
            self.assertIn("CONTENT-MISMATCH", out)
        self.assertEqual(self.invoke(features="gpu-async", gpu="std-vga", log=FALLBACK)[0], 0)

    def test_spare_oom_requires_async_virtio_vga(self):
        for features, gpu in (("desktop-ui,virtio-gpu", "virtio-vga"), ("gpu-async", "std-vga"),
                              ("gpu-async", "virtio-gpu-pci")):
            with self.assertRaisesRegex(SystemExit, "--gpu-spare-oom"):
                self.invoke(features=features, gpu=gpu, spare_oom=True)
        self.popen.assert_not_called()

    def test_idle_rejects_unsupported_modes_before_launch(self):
        for invalid in ({"features": "virtio-gpu"}, {"features": "desktop-ui"},
                        {"features": "framebuffer,virtio-gpu"}, {"gpu": "std-vga"},
                        {"gpu": "virtio-gpu-gl-pci"}, {"cursor_motion": True},
                        {"gpu": "virtio-vga", "cursor_oom": True}):
            with self.subTest(invalid=invalid), self.assertRaisesRegex(SystemExit, "--gpu-idle"):
                self.invoke(idle=True, **invalid)
        for kwargs in ({}, {"gpu": "virtio-vga", "gpu_cursor_oom": True},
                       {"gpu": "virtio-gpu-pci", "gpu_cursor_motion": True}):
            with self.subTest(kwargs=kwargs), self.assertRaisesRegex(SystemExit, "--gpu-idle"):
                aurora.do_run(["desktop-ui", "virtio-gpu"], 10, gpu_idle=True, **kwargs)
        self.popen.assert_not_called()

    def test_idle_traces_gpu_and_input_and_requires_capture_success(self):
        for gpu in ("virtio-vga", "virtio-gpu-pci"):
            code, out = self.invoke(gpu=gpu, idle=True)
            self.assertEqual(code, 0, out)
            self.assertTrue(self.desktop.call_args.kwargs["idle"])
            self.assertNotIn("cursor_motion", self.desktop.call_args.kwargs)
            args = self.popen.call_args.args[0]
            self.assertEqual(args[args.index("-msg") + 1], "timestamp=on")
            for event in ("virtio_gpu_cmd_res_xfer_toh_2d", "virtio_gpu_cmd_res_flush",
                          "virtio_gpu_update_cursor", "ps2_mouse_send_packet", "ps2_read_data",
                          "ps2_put_keycode", "input_event_key_qcode", "input_event_key_number",
                          "input_event_rel", "input_event_abs", "input_event_btn"):
                self.assertIn(f"enable={event}", args)
        self.desktop.return_value = ["idle: unexpected transfer"]
        code, out = self.invoke(idle=True)
        self.assertEqual(code, 1, out)
        self.assertIn("CONTENT-MISMATCH", out)

    def test_cursor_oom_is_opt_in_and_only_for_virtio_vga_desktop(self):
        for features, gpu in (("virtio-gpu", "virtio-vga"), ("desktop-ui,virtio-gpu", "std-vga"),
                              ("desktop-ui,virtio-gpu", "virtio-gpu-pci")):
            with self.assertRaises(SystemExit):
                self.invoke(features, gpu, cursor_oom=True)
        self.popen.assert_not_called()
        self.assertEqual(self.invoke(gpu="virtio-vga", log=OOM_LOG)[0], 1)
        self.assertNotIn("virtio-vga.max_hostmem=4100000", self.popen.call_args.args[0])
        self.assertEqual(self.invoke(gpu="virtio-vga", cursor_oom=True)[0], 1)
        self.assertEqual(self.invoke(gpu="virtio-vga", log=OOM_LOG, cursor_oom=True)[0], 0)
        self.assertTrue(self.desktop.call_args.kwargs["cursor_oom"])
        self.assertIn("virtio-vga.max_hostmem=4100000", self.popen.call_args.args[0])

    def test_fault_run_rejects_missing_or_late_cursor_activity_after_capture(self):
        for trace in (None, OOM_TRACE + cursor(640, 400), OOM_TRACE + TRANSFER,
                      OOM_TRACE + BOOT.splitlines(True)[0].replace("w 64", "w 32")):
            with self.subTest(trace=trace):
                rc, out = self.invoke(gpu="virtio-vga", log=OOM_LOG, cursor_oom=True, trace=trace)
                self.assertEqual(rc, 1, out)
                self.assertIn("CONTENT-MISMATCH", out)

    def test_desktop_cannot_pass_on_ktest_exit_or_missing_evidence(self):
        for rc, log in ((33, LOG), (39, LOG), (0, "boot-ok"), (0, LOG * 2),
                        (0, LOG + "[fatal] failure\n"), (0, LOG + "[exit] qemu-exit=33\n")):
            self.assertEqual(self.invoke(rc=rc, log=log)[0], 1)
        with patch.object(live, "capture_desktop", return_value=["stale screenshot"]):
            self.assertEqual(self.invoke()[0], 1)
        self.quit.return_value = ["no acknowledgement"]
        self.assertEqual(self.invoke()[0], 1)

    @patch("gpu_ring3.check_ring3_log", return_value=[])
    @patch("gpu_ring3.capture_ring3", return_value=[])
    def test_framebuffer_ktests_require_ring3_evidence_and_debugexit(self, capture, check):
        for gpu in ("virtio-gpu-pci", "std-vga"):
            for rc in (33, 0, 35):
                code, out = self.invoke("framebuffer,virtio-gpu", gpu, rc, "boot-ok")
                self.assertEqual(code, 0 if rc == 33 else 1, out)
                self.assertEqual(capture.call_args.args[3], gpu)
                check.assert_called_with("boot-ok", gpu)
        self.assertEqual(capture.call_count, 6)
        capture.return_value = ["bad pixels"]
        self.assertEqual(self.invoke("framebuffer,virtio-gpu", rc=33)[0], 1)
        capture.return_value = []
        check.return_value = ["missing receipt"]
        self.assertEqual(self.invoke("framebuffer,virtio-gpu", rc=33)[0], 1)
        self.adapter.assert_not_called()
        self.desktop.assert_not_called()
        self.quit.assert_not_called()
        self.scanout.assert_not_called()
        self.check.assert_not_called()

    def test_old_modes_retain_their_witnesses(self):
        self.assertEqual(self.invoke("", rc=33, log="boot-ok")[0], 0)
        self.assertEqual(self.invoke("virtio-gpu", "std-vga", 33, "boot-ok")[0], 1)
        self.assertEqual(self.invoke("virtio-gpu", "std-vga", 33, "gpu: fallback=serial reason=no-device")[0], 0)
        self.assertNotIn("enable=virtio_gpu_cmd_res_flush", self.popen.call_args.args[0])
        self.assertEqual(self.invoke("virtio-gpu", rc=33, log="frames", trace=SCANOUT_TRACE)[0], 0)
        self.check.assert_called_once_with("frames", skip_transfer=False)
        self.assertEqual(self.adapter.call_count, 3)
        self.assertEqual(self.scanout.call_count, 1)
        self.desktop.assert_not_called()
        self.quit.assert_not_called()

    def test_two_frame_run_requires_new_trace_and_exact_flush(self):
        stale = self.root / "run-001-trace.log"
        stale.write_text(SCANOUT_TRACE, encoding="ascii")
        code, out = self.invoke("virtio-gpu", rc=33, log="frames", trace=None)
        self.assertEqual(code, 1, out)
        self.assertFalse(stale.exists())
        self.assertIn("GPU scanout trace failed", out)
        for gpu in ("virtio-vga", "virtio-gpu-pci"):
            with self.subTest(gpu=gpu):
                code, out = self.invoke("virtio-gpu", gpu, 33, "frames", trace=SCANOUT_TRACE)
                self.assertEqual(code, 0, out)
                for event in ("virtio_gpu_cmd_res_xfer_toh_2d", "virtio_gpu_cmd_res_flush"):
                    self.assertIn(f"enable={event}", self.popen.call_args.args[0])
                shifted = SCANOUT_TRACE.replace("1001", "1002")
                code, out = self.invoke("virtio-gpu", gpu, 33, "frames", trace=shifted)
                self.assertEqual(code, 1, out)
                self.assertIn("CONTENT-MISMATCH", out)
                self.assertIn("x 1001, y 701, got line 4", out)

    def test_skip_transfer_needs_both_flushes_and_still_fails_on_pixels(self):
        self.scanout.return_value = ["pixel mismatch"]
        skipped = SCANOUT_TRACE.replace("virtio_gpu_cmd_res_xfer_toh_2d res 0x1\n", "")
        code, out = self.invoke("fault-gpu-skip-transfer", rc=33, log="frames", trace=skipped)
        self.assertEqual(code, 1, out)
        self.check.assert_called_once_with("frames", skip_transfer=True)
        self.assertIn("pixel mismatch", out)
        self.assertNotIn("GPU scanout", out)
        code, out = self.invoke("fault-gpu-skip-transfer", rc=33, log="frames", trace=SCANOUT_TRACE)
        self.assertEqual(code, 1, out)
        self.assertIn("GPU scanout frame 0", out)

    @patch.dict(os.environ, AURORA_EXTRA_CMDLINE="aurora.gpu-stress=10000")
    def test_stress_requires_standalone_scanout_and_a_fresh_trace(self):
        for features, gpu in (("desktop-ui,virtio-gpu", "virtio-vga"), ("virtio-gpu", "std-vga"),
                              ("framebuffer,virtio-gpu", "virtio-gpu-pci"),
                              ("fault-gpu-skip-transfer", "virtio-vga")):
            with self.assertRaisesRegex(SystemExit, "gpu-stress"):
                self.invoke(features, gpu)
        self.popen.assert_not_called()
        stale = self.root / "run-001-trace.log"
        stale.write_text("stale", encoding="ascii")
        code, out = self.invoke("virtio-gpu", rc=33, log="frames", trace=None)
        self.assertEqual(code, 1, out)
        self.assertIn("GPU stress trace failed", out)
        self.assertIn("CONTENT-MISMATCH", out)
        self.assertFalse(stale.exists())
        args = self.popen.call_args.args[0]
        for event in ("virtio_gpu_cmd_res_xfer_toh_2d", "virtio_gpu_cmd_res_flush"):
            self.assertIn(f"enable={event}", args)

    def test_conflicting_features_stay_rejected(self):
        for features in ("desktop-ui", "framebuffer", "ps2-kbd,virtio-gpu",
                         "framebuffer,fault-gpu-skip-transfer", "desktop-ui,fault-gpu-skip-transfer"):
            with self.assertRaises(SystemExit):
                self.invoke(features)
        self.popen.assert_not_called()


if __name__ == "__main__":
    unittest.main()
