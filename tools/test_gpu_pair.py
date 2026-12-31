"""Independent controls for the P2 interaction probe."""
from __future__ import annotations

import json
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gpu_pair as pair


MODE = 1280, 800
GPU = "virtio-vga"
BOOT = ("[info] 0x00000001 display-output: virtio-gpu ready 1280x800\r\n"
        "[info] 0x00000002 mouse: 已开 IRQ=12 命令字节=0x67->0x47 设备ACK=0xFA 屏幕=1280x800 设备ID=0x03\r\n")
ROWS = [f"[info] 0x{i:08x} aui-input: {line}\r\n"
        for i, line in enumerate(pair._expected(MODE, True), 3)]
LOG = BOOT + "".join(ROWS)
SYNC = LOG.replace("pending=1", "pending=0")
VGA = ("[warn] 0x00000000 display-output: GPU unavailable NoScanout, trying framebuffer\n"
       + SYNC.replace("virtio-gpu", "framebuffer"))
XFER = b"virtio_gpu_cmd_res_xfer_toh_2d res 0x3\n"
FULL = b"w 1280, h 800, x 0, y 0\n"
BIND = b"virtio_gpu_cmd_set_scanout id 0, res 0x3, " + FULL
FLUSH = b"virtio_gpu_cmd_res_flush res 0x3, " + FULL
PARTIAL = FLUSH.replace(FULL, b"w 16, h 20, x 640, y 400\n")
FLIP = XFER + BIND + FLUSH
CREATE = b"virtio_gpu_cmd_res_create_2d res 0x3, fmt 0x2, w 1280, h 800\nvirtio_gpu_cmd_res_back_attach res 0x3\n"
START = (CREATE + FLIP + XFER + FLUSH).replace(b"0x3", b"0x1")


def shot(number, *layers):
    step = pair.STEPS[number - 1]
    raw = bytearray(b"\x17\x23\x30" * (1280 * 800))
    for x, y, color in layers:
        handle = 2 if x == 580 else 1
        title = pair._title(handle, handle == step.focus)
        for dy in range(320):
            start = 3 * ((y + dy) * 1280 + x)
            raw[start:start + 720] = title[dy] if dy < 28 else bytes.fromhex(color) * 240
            if dy == 127:
                raw[start + 303:start + 399] = b"\xff" * 96
    px, py = step.point(MODE)
    for dy, width in enumerate([*range(1, 15), 9, 9, 10, 10, 11, 11]):
        left = width - 4 if dy >= 14 else 0
        for dx in range(left, width):
            i = 3 * ((py + dy) * 1280 + px + dx)
            border = dx in (left, width - 1) or dy == 19 or dy == 13 and dx > 8
            raw[i:i+3] = bytes.fromhex("0a111a" if border else "ffffff")
    return raw


class PairTests(unittest.TestCase):
    def test_log_requires_each_mode_receipt_and_final_cleanup(self):
        self.assertFalse(pair.check_pair_log(LOG, GPU, async_flips=True))
        self.assertFalse(pair.check_pair_log(SYNC, GPU, async_flips=False))
        self.assertFalse(pair.check_pair_log(VGA, "std-vga", async_flips=False))
        for log in (SYNC, VGA, LOG + LOG, LOG + "[fatal] late failure\n", LOG + "双窗交互退出",
                    LOG.replace("A=3", "A=2"), LOG.replace("hit=2 route=1", "hit=2 route=2"),
                    LOG.replace("grab=1", "grab=0"), LOG.replace("focus=2 grab=0 A=0", "focus=1 grab=0 A=0"),
                    LOG.replace("Job=0", "Job=1"), LOG.replace("owner=none", "owner=2"),
                    LOG.replace("屏幕=1280", "屏幕=640"), LOG.replace("[info]", "[crash]"),
                    LOG.replace(ROWS[12], ""), LOG.replace(ROWS[13], ROWS[13] * 2),
                    LOG.replace(ROWS[0] + ROWS[1], ROWS[1] + ROWS[0]), LOG.rstrip()):
            with self.subTest(tail=log[-120:]):
                self.assertTrue(pair.check_pair_log(log, GPU, async_flips=True))
        self.assertTrue(pair.check_pair_log(VGA.split("\n", 1)[1], "std-vga", async_flips=False))
        self.assertTrue(pair.check_pair_log(VGA, "std-vga", async_flips=True))
        self.assertTrue(pair.check_pair_log(LOG, GPU, async_flips=False))

    def test_acceptance_and_partial_completion_do_not_unlock_input(self):
        self.assertIsNone(pair._progress(BOOT + ROWS[0], GPU, True, 2))
        self.assertIsNone(pair._progress(BOOT + ROWS[0] + ROWS[1][:-1], GPU, True, 2))
        self.assertEqual(pair._progress(BOOT + "".join(ROWS[:2]), GPU, True, 2), MODE)
        with self.assertRaisesRegex(ValueError, "unsolicited"):
            pair._progress(BOOT + "".join(ROWS[:3]), GPU, True, 2)

    def test_frame_order_reuse_and_exposed_pixels(self):
        a, b = (460, 230, "ce343a"), (580, 260, "113fd7")
        red, gold, green = (555, 290, "ce343a"), (555, 290, "eebe42"), (580, 260, "11954a")
        for number, layers in enumerate(((a, b), (a, b), (a, b), (b, a), (b, red), (b, red),
                                        (b, gold), (b, red), (b,), (green,), ()), 1):
            self.assertEqual(pair._pixels(shot(number, *layers), MODE, number), 720)
        for number, wrong in ((4, (a, b)), (5, (b, a)), (7, (b, red)), (8, (b, gold)),
                              (9, (b, red)), (10, (b,)), (11, (green,))):
            with self.assertRaisesRegex(ValueError, "pixel"):
                pair._pixels(shot(number, *wrong), MODE, number)
        for x, y in ((460, 230), (555, 318), (656, 417), (687, 417), (791, 310), (775, 330),
                     (1279, 799), (555, 316), (775, 310), (680, 250)):
            bad = shot(5, b, red)
            bad[3 * (1280 * y + x)] ^= 1
            with self.assertRaisesRegex(ValueError, rf"pixel \({x},{y}\)"):
                pair._pixels(bad, MODE, 5)

    def test_synchronous_and_alternating_trace_batches(self):
        self.assertEqual(pair._batch(START, 1, GPU, False), 1)
        self.assertEqual(pair._batch(START + CREATE, 1, GPU, True), 1)
        self.assertEqual(pair._batch(FLIP, 2, GPU, True), 1)
        partial = (XFER * 2 + BIND + PARTIAL * 2).replace(b"0x3", b"0x1")
        self.assertEqual(pair._batch(partial, 3, GPU, True), 2)
        single = (XFER + PARTIAL).replace(b"0x3", b"0x1")
        self.assertEqual(pair._batch(single * 2, 3, GPU, False), 2)
        self.assertEqual(pair._batch(b"ps2_read_data 0x1\n", 2, "std-vga", False), 0)
        for index, trace, flips in ((1, START, True), (1, START + CREATE, False), (1, START * 2, False),
                                    (2, XFER + BIND + PARTIAL, True), (2, XFER + FLUSH, True),
                                    (2, FLIP + FLIP, True), (2, FLIP[:-1], True), (3, FLIP, True),
                                    (3, partial.replace(b"x 640", b"x 1280"), True),
                                    (3, partial.replace(b"w 16", b"w 0"), True),
                                    (3, partial + single, True), (3, partial, False), (3, b"", False)):
            with self.subTest(index=index, trace=trace[:45]):
                with self.assertRaises(ValueError):
                    pair._batch(trace, index, GPU, flips)

    def test_keyboard_edges_require_ps2_evidence(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "trace.log"
            path.touch()
            receipts = pair.InputReceipts(path, 4, False, time.monotonic() + 3, lambda: False)
            def emit(port, keys, down):
                code = {"spc": 0x29, "x": 0x22, "esc": 0x76}[keys[0]]
                with path.open("a", encoding="ascii") as f:
                    f.write(f"input_event_key_qcode con -1, key qcode {keys[0]}, down {int(down)}\n")
                    if not down:
                        f.write("ps2_put_keycode 0xabc keycode 0xf0\n")
                    f.write(f"ps2_put_keycode 0xabc keycode {code:#x}\nps2_read_data 0xabc\n")
                return ""
            with patch.object(pair, "qmp_input_key", side_effect=emit):
                for key in ("spc", "x", "esc"):
                    pair._key(1, key, receipts)
                self.assertEqual([e["event"] for e in receipts.history],
                                 ["spc-down", "spc-up", "x-down", "x-up", "esc-down"])
                receipts.mouse = "0xabc"
                with self.assertRaisesRegex(ValueError, "unexpected PS/2"):
                    pair._key(1, "spc", receipts)

    def test_stopped_before_ready_is_an_error_even_with_old_screenshots(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp)
            (output / "01-ready.ppm").touch()
            errors = pair.capture_pair(1, output / "serial.log", output, GPU, 10, lambda: True,
                                       trace_path=output / "trace", async_flips=True)
            self.assertIn("missing pair receipt", errors[0])
            report = json.loads((output / "manifest.json").read_text(encoding="utf-8"))
            self.assertEqual(report["errors"], errors)
            self.assertEqual(report["frames"], [])


if __name__ == "__main__":
    unittest.main()
