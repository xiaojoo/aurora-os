"""Synthetic pixel failures plus optional offline replay of the local smoke capture."""
from pathlib import Path
import unittest
from unittest.mock import patch

import soak_pixels as pixels


def files_window(hover):
    data = bytearray(1000 * 560 * 3)

    def fill(x, y, w, h, color):
        for line in range(y, y + h):
            i = 3 * (line * 1000 + x)
            data[i:i + 3 * w] = bytes.fromhex(color) * w

    for y in (81, 116):
        fill(16, y, 208, 34, "171d29")
        if y == 81 or hover:
            fill(16, y + 3, 208, 28, "272d38")
        fill(32, y + 10, 12, 12, "8892a3")
        fill(60, y + 10, 25, 12, "edf1f8")
    fill(20, 89, 3, 18, "3d5afe")
    return bytes(data)


class HoverTests(unittest.TestCase):
    marks = (100, 5200, 10200)

    def setUp(self):
        self.neutral = files_window(False)
        self.active = files_window(True)
        self.shots = {Path(f"{n}-{where}.ppm"): image for n in self.marks for where, image in
                      (("documents", self.neutral), ("downloads", self.active))}

    def check(self):
        with patch.object(Path, "glob", return_value=self.shots), \
                patch.object(pixels, "_window", side_effect=self.shots.__getitem__):
            return pixels._check_hover(Path("."), self.neutral, self.marks)

    def test_only_downloads_changes(self):
        self.assertEqual(self.check(), 208 * 28 - (12 + 25) * 12)

    def test_incomplete_pair(self):
        del self.shots[Path("5200-downloads.ppm")]
        with self.assertRaisesRegex(ValueError, "set of hover"):
            self.check()

    def test_frozen_in_either_state(self):
        for frozen in (self.active, self.neutral):
            self.shots = dict.fromkeys(self.shots, frozen)
            with self.assertRaises(ValueError):
                self.check()

    def test_wrong_selected_directory_or_missing_ink(self):
        for x, width in ((21, 1), (32, 12), (60, 25)):
            data = bytearray(self.neutral)
            for y in range(89, 107):
                i = (1000 * y + x) * 3
                data[i:i + 3 * width] = pixels._HOVER * width
            with self.subTest(x=x), self.assertRaises(ValueError):
                pixels._check_row(data, documents=True, highlighted=True)

    def test_window_corruption_and_late_residue(self):
        for name, x, y in (("100-downloads", 250, 126), ("5200-downloads", 35, 126),
                           ("10200-documents", 22, 120)):
            path = Path(name + ".ppm")
            data = bytearray(self.shots[path])
            data[(1000 * y + x) * 3] ^= 1
            with self.subTest(name=name), patch.dict(self.shots, {path: bytes(data)}), \
                    self.assertRaises(ValueError):
                self.check()

    def test_bad_ppm(self):
        with patch.object(Path, "read_bytes", return_value=pixels._HEADER + b"short"), \
                self.assertRaisesRegex(ValueError, "PPM"):
            pixels._window(Path("bad.ppm"))


SMOKE = Path(__file__).resolve().parents[2] / "aurora-os/build/gpu-verify/soak-m1ud00aL/smoke"


@unittest.skipUnless(SMOKE.is_dir(), "local smoke recording unavailable")
class SmokeTests(unittest.TestCase):
    def test_smoke_has_three_hover_pairs_and_desktop_controls(self):
        self.assertEqual(pixels.check_pixels(SMOKE, "virtio-vga", smoke=True),
                         dict(hover_frames=6, desktop_frames=8, row_pixels=7072, changed_pixels=5743))
        with self.assertRaisesRegex(ValueError, "set of hover"):
            pixels.check_pixels(SMOKE, "virtio-vga")

    def test_manifest_must_match_pci_and_image(self):
        text = (SMOKE / "run-001-gpu/manifest.json").read_text(encoding="utf-8")
        for old, new in (('"head": 0', '"head": 1'), ('"slot": 2', '"slot": 3'),
                         ('"caret": 40', '"caret": 39')):
            self.assertIn(old, text)
            with self.subTest(old=old), patch.object(Path, "read_text", return_value=text.replace(old, new)), \
                    self.assertRaises(ValueError):
                pixels.check_pixels(SMOKE, "virtio-vga", smoke=True)


if __name__ == "__main__":
    unittest.main()
