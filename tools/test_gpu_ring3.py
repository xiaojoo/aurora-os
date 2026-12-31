"""Negative controls for the persistent display and Ring 3 QMP witness."""
from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import aurora
import gpu_ring3 as live


GPU = "virtio-gpu-pci"
INIT = (
    "[info] 0x00000001 gpu: version_1=true controlq=ready cursorq=true scanouts=1\n"
    "[info] 0x00000002 gpu: display_info=ok scanout=0 enabled=true preferred=1024x768\n"
)
MODE = "[info] 0x00000003 display-output: virtio-gpu ready 1280x800\n"
D2 = (
    "[info] 0x00000004 fb: D2 绿块就绪（宿主机截图后注入放行）\n"
    "[info] 0x00000005 fb: D2 放行 方式=key 周期=12000000 排空=0\n"
    "[info] 0x00000006 disp-live: D1未持有拒=true ACQUIRE=true D2填色present=true(搬16384B) "
    "D6小于整帧1/10=true D3闸关=true D4归还后开=true ⇒ true\n"
    "[test] 0x00000007 t_display_submit_live -> ok\n"
)
CALC = (
    "[info] 0x00000008 auicalc: y2_red_kernel=0\n"
    "[info] 0x00000009 auicalc: W14 release=key\n"
    "[info] 0x0000000a auicalc: info_ret=32 screen=1280x800 surface=123 early=-4 acq=0 present=307200 "
    "va=0x400000 pxA=0xff202020 pxB=0xff202020 prog=35 done=0x1\n"
    "[test] 0x0000000b t_auicalc_executes -> ok\n"
)
LOG = INIT + MODE + D2 + CALC


def ppm(name, mode=(1280, 800), damage=None, *, overdraw=()):
    width, height = mode
    pixels = bytearray(width * height * 3)

    def fill(x, y, w, h, color):
        for j in range(y, y + h):
            start = (width * j + x) * 3
            pixels[start:start + w * 3] = bytes.fromhex(color) * w

    if name == "d2":
        fill(0, 0, 64, 64, "00ff00")
    else:
        fill(0, 0, 240, 320, "202020")
        fill(8, 8, 224, 48, "103060")
        # FONT_UI['0'] coverage after drawing and straight ARGB compositing.
        digit = ("01bec300", "0bd1ad00", "1e905f40", "3f704f60", "4f7c6f70")
        for y, mask in enumerate(digit + digit[-2::-1], 26):
            for x, level in enumerate(mask, 16):
                alpha = 17 * int(level, 16)
                if alpha:
                    premul = ((224 * alpha // 255) * alpha + 127) // 255
                    channel = (premul * 255 + alpha // 2) // alpha
                    fill(x, y, 1, 1, f"{channel:02x}" * 3)
        fill(8, 56, 192, 192, "404040")
        fill(28, 28, 32, 32, "ff0000")
        fill(0, 292, 140, 28, "2a2a2a")
        fill(0, 292, 28, 28, "103060")
        for i in range(1, 5):
            fill(i * 28 - 1, 292, 1, 28, "444444")
    for rect in overdraw:
        fill(*rect)
    if damage:
        fill(*damage, 1, 1, "00ff00" if name == "d2" and 64 in damage else "000000")
    return f"P6\n{width} {height}\n255\n".encode() + pixels


class Ring3Tests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.serial = self.root / "serial.log"

    def test_framebuffer_follows_link_order_and_releases_only_d2(self):
        anchors = {"d2": D2.splitlines()[0], "d4": "fb: D4 像素锚点就绪",
                   "calc": CALC.splitlines()[0]}
        for order in (("calc", "d2", "d4"), ("d2", "d4", "calc")):
            with self.subTest(order=order):
                shots = []
                self.serial.write_text(anchors[order[0]], encoding="utf-8")

                def capture(port, path, delay, *, inject_key, release_after_shoot):
                    shots.append((path.name, inject_key, release_after_shoot))
                    if len(shots) < len(order):
                        with self.serial.open("a", encoding="utf-8") as log:
                            log.write("\n" + anchors[order[len(shots)]])
                    return []

                with patch.object(aurora, "qmp_inject_and_shoot", side_effect=capture):
                    notes = aurora.qmp_framebuffer_shots(
                        1234, self.serial, self.root / "d2", self.root / "d4", self.root / "calc",
                        lambda: False, 0.5)
                self.assertEqual(notes, [])
                self.assertEqual(shots, [(key, False, key == "d2") for key in order])

    def test_framebuffer_stopped_before_all_anchors(self):
        self.serial.write_text(CALC, encoding="utf-8")
        with patch.object(aurora, "qmp_inject_and_shoot", return_value=[]) as capture:
            notes = aurora.qmp_framebuffer_shots(
                1234, self.serial, self.root / "d2", self.root / "d4", self.root / "calc",
                lambda: capture.called, 0.5)
        capture.assert_called_once()
        self.assertEqual(len(notes), 2)
        self.assertTrue(all("D2" in s or "D4" in s for s in notes))

    def test_receipts_require_correct_backend_and_both_tests_in_either_order(self):
        self.assertEqual(live.check_ring3_log(LOG.replace("\n", "\r\n"), GPU), [])
        self.assertEqual(live.check_ring3_log(INIT + MODE + CALC + D2, "virtio-vga"), [])
        fallback = (MODE + D2 + CALC).replace("virtio-gpu", "framebuffer").replace("1280x800", "800x600")
        self.assertEqual(live.check_ring3_log(fallback, "std-vga"), [])
        self.assertTrue(live.check_ring3_log(fallback, GPU))
        self.assertTrue(live.check_ring3_log(LOG, "std-vga"))

    def test_no_reset_no_replayed_or_missing_evidence(self):
        for bad in (LOG + INIT, LOG + MODE, LOG + D2, LOG + CALC, LOG.replace(D2, ""), MODE + INIT + D2 + CALC,
                    INIT + MODE + D2, LOG.replace("[info]", "[crash]"),
                    LOG + "gpu: frame=1 ready fence=100 skip_transfer=false\n",
                    LOG + "[test] 0x0000000c t_gpu_scanout -> ok\n"):
            self.assertTrue(live.check_ring3_log(bad, GPU))

    def test_permissions_bytes_geometry_and_key_timeouts(self):
        for before, after in (
            ("controlq=ready", "controlq=failed"), ("scanout=0", "scanout=1"),
            ("1280x800", "800x600"), ("screen=1280x800", "screen=800x600"),
            ("16384B", "4B"), ("方式=key", "方式=timeout"), ("release=key", "release=timeout"),
            ("D1未持有拒=true", "D1未持有拒=false"), ("early=-4", "early=-5"),
            ("acq=0", "acq=-4"), ("present=307200", "present=0"), ("done=0x1", "done=0x0"),
            ("t_auicalc_executes -> ok", "t_auicalc_executes -> failed"),
        ):
            self.assertTrue(live.check_ring3_log(LOG.replace(before, after), GPU), before)

    def test_single_wrong_pixel_and_bad_geometry_fail(self):
        path = self.root / "bad.ppm"
        for name, pos in (("d2", (63, 63)), ("d2", (0, 64)), ("d2", (64, 13)),
                          ("auicalc", (7, 8)), ("auicalc", (8, 8)), ("auicalc", (231, 55)),
                          ("auicalc", (17, 26)), ("auicalc", (19, 31)),
                          ("auicalc", (28, 28)), ("auicalc", (59, 59)), ("auicalc", (60, 60)),
                          ("auicalc", (199, 247)), ("auicalc", (200, 247)), ("auicalc", (8, 248)),
                          ("auicalc", (28, 292)), ("auicalc", (140, 293)),
                          ("auicalc", (200, 300)), ("auicalc", (239, 319))):
            path.write_bytes(ppm(name, damage=pos))
            with self.assertRaises(ValueError, msg=str(pos)):
                live._verify(name, path, (1280, 800))
        for data in (b"P6\n1280 800\n255\n", ppm("d2", mode=(800, 600))):
            path.write_bytes(data)
            with self.assertRaises(ValueError):
                live._verify("d2", path, (1280, 800))

    def test_calculator_layers_and_window_trails(self):
        path = self.root / "auicalc.ppm"
        # Reproduce the obsolete gray-only witness, then isolate each layer.
        for rects, mismatch in (
            ([(0, 0, 240, 292, "202020"), (28, 28, 32, 32, "ff0000")], "(8,8)=#202020, expected #103060"),
            ([(16, 26, 8, 9, "103060")], "(17,26)=#103060, expected #0f0f0f"),
            ([(136, 184, 64, 64, "202020")], "(136,184)=#202020, expected #404040"),
            ([(0, 0, 32, 32, "ff0000")], "(0,0)=#ff0000, expected #202020"),
            ([(60, 60, 32, 32, "00ff00")], "(60,60)=#00ff00, expected #404040"),
        ):
            with self.subTest(rects=rects):
                path.write_bytes(ppm("auicalc", (800, 600), overdraw=rects))
                with self.assertRaises(ValueError) as error:
                    live._verify("auicalc", path, (800, 600))
                self.assertIn(mismatch, str(error.exception))

    def test_framebuffer_g8_rejects_residual_background_outside_the_surface(self):
        path = self.root / "g8.ppm"
        for mode, far in (((1280, 800), (640, 600)), ((800, 600), (640, 599))):
            path.write_bytes(ppm("auicalc", mode))
            self.assertEqual(aurora.check_auicalc_anchors(live.ppm_read(path)), [])
            for x, y in ((300, 100), far):
                with self.subTest(mode=mode, pixel=(x, y)):
                    path.write_bytes(ppm("auicalc", mode, overdraw=[(x, y, 1, 1, "00ff00")]))
                    errors = aurora.check_auicalc_anchors(live.ppm_read(path))
                    self.assertEqual(len(errors), 1)
                    self.assertIn(f"({x},{y})", errors[0])
                    self.assertIn("#00ff00", errors[0])

    def test_surface_requires_complete_rgb_and_allows_different_screen_strides(self):
        path = self.root / "auicalc.ppm"
        for mode in ((240, 320), (800, 600), (1280, 800)):
            path.write_bytes(ppm("auicalc", mode))
            width, height, pixels = live.ppm_read(path)
            self.assertEqual(live.check_auicalc_surface(width, height, pixels), [])
            self.assertTrue(live.check_auicalc_surface(width, height, pixels[:-1]))
        for width, height in ((239, 320), (240, 319)):
            self.assertTrue(live.check_auicalc_surface(width, height, bytes(width * height * 3)))

    def test_real_reader_each_capture_precedes_its_release_even_on_bad_pixels(self):
        for reverse, fault in ((True, False), (False, False), (False, True)):
            first, second = (CALC, D2) if reverse else (D2, CALC)
            self.serial.write_text(INIT + MODE + first.splitlines(True)[0], encoding="utf-8")
            events = []

            def dump(port, path, *, device, head):
                self.assertEqual((port, device, head), (1234, "aurora-gpu", 0))
                events.append(path.stem)
                path.write_bytes(ppm(path.stem, damage=(37, 37) if fault else None))
                return ""

            def key(port, keys, down):
                events.append((keys[0], down))
                if len(events) == 3:
                    self.serial.write_text(INIT + MODE + first + second.splitlines(True)[0], encoding="utf-8")
                return ""

            with patch.object(live, "probe_gpu", return_value={"errors": []}) as probe, \
                    patch.object(live, "qmp_screendump", dump), patch.object(live, "qmp_input_key", key):
                errors = live.capture_ring3(1234, self.serial, self.root, GPU, 2, lambda: False)
            probe.assert_called_once_with(1234, GPU)
            a, b = ["d2", ("a", True), ("a", False)], ["auicalc", ("b", True), ("b", False)]
            self.assertEqual(events, b + a if reverse else a + b)
            report = json.loads((self.root / "manifest.json").read_text(encoding="utf-8"))
            self.assertEqual(set(report["frames"]), {"d2", "auicalc"})
            self.assertEqual(report["errors"], errors)
            self.assertEqual(len(errors), 2 if fault else 0, errors)

    @patch.object(live, "probe_gpu", return_value={"errors": ["wrong BAR"]})
    @patch.object(live, "qmp_screendump", return_value="")
    @patch.object(live, "qmp_input_key", return_value="rejected")
    def test_stale_file_pci_and_release_errors_and_no_capture_after_stop(self, key, dump, probe):
        (self.root / "d2.ppm").write_bytes(ppm("d2"))
        self.serial.write_text(INIT + MODE + D2.splitlines(True)[0] + CALC.splitlines(True)[0], encoding="utf-8")
        errors = live.capture_ring3(1234, self.serial, self.root, GPU, 2, lambda: False)
        self.assertIn("wrong BAR", errors)
        self.assertEqual(sum("fresh" in s for s in errors), 2)
        self.assertEqual(sum("rejected" in s for s in errors), 4)
        self.serial.write_text(LOG, encoding="utf-8")
        late = live.capture_ring3(1234, self.serial, self.root, GPU, 2, lambda: False)
        self.assertEqual(sum("already released" in s for s in late), 2)
        self.assertTrue(live.capture_ring3(1234, self.serial, self.root, GPU, 2, lambda: True))
        self.assertEqual(dump.call_count, 2)
        self.assertEqual(key.call_count, 4)
        probe.assert_called_once()


if __name__ == "__main__":
    unittest.main()
