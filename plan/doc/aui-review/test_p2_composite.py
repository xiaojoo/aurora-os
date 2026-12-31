"""Host-side controls for the P2 two-client pixel check."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import check_p2_composite as probe


# Independent fixtures with a nontrivial screen stride and unused border.
A = (20, 20, "ce343a")
B = (160, 50, "113fd7")
GOLD = (20, 20, "eebe42")
GREEN = (160, 50, "11954a")
MOVED = (260, 10, "ce343a")


class CompositeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)

    def shot(self, name, *layers, edits=(), w=537, h=411):
        data = bytearray(b"\x01\x02\x03" * (w * h))

        def fill(x, y, width, height, color):
            row = bytes.fromhex(color) * width
            for line in range(y, y + height):
                i = 3 * (line * w + x)
                data[i:i + len(row)] = row

        fill(0, 0, 520, 400, "172330")
        for x, y, color in layers:
            fill(x, y, 240, 320, color)
            fill(x + 101, y + 127, 32, 1, "ffffff")
        for x, y, color in edits:
            fill(x, y, 1, 1, color)
        path = self.directory / f"{name}.ppm"
        path.write_bytes(f"P6\n# QEMU\n{w} {h}\n255\n".encode() + data)
        return path

    def sequence(self):
        self.shot("overlap", A, B)
        self.shot("hold", GOLD, B)
        self.shot("update", GOLD, GREEN)
        self.shot("resume", A, B)
        self.shot("raise", B, A)
        self.shot("drag", B, MOVED)
        self.shot("close-a", B)
        self.shot("close-b")

    def test_full_sequence_size_change_and_missing_frame(self):
        self.sequence()
        self.assertEqual(probe.verify(self.directory).count("208000 pixels OK"), 8)
        path = self.shot("hold", GOLD, B, w=538)
        with self.assertRaisesRegex(ValueError, "538x411, expected 537x411"):
            probe.verify(self.directory)
        path.unlink()
        with self.assertRaisesRegex(FileNotFoundError, "hold.ppm"):
            probe.verify(self.directory)

    def test_wrong_layer_slot_drag_or_close(self):
        for stage, layers, point in [
            ("overlap", (B, A), (160, 50)),
            ("hold", (A, B), (20, 20)),
            ("update", (GOLD, B), (160, 50)),
            ("resume", (GOLD, B), (20, 20)),
            ("raise", (A, B), (160, 50)),
            ("drag", (B, A), (260, 10)),
            ("close-a", (B, MOVED), (260, 10)),
            ("close-b", (B,), (160, 50)),
        ]:
            with self.subTest(stage=stage):
                with self.assertRaises(ValueError) as caught:
                    probe.check_frame(self.shot(stage, *layers), stage)
                self.assertIn(f"{stage}.ppm: ({point[0]},{point[1]})", str(caught.exception))

    def test_marker_occlusion_edges_and_last_pixel(self):
        # B's marker is hidden by the dragged A. Its own marker spans x=361..392.
        for x, y, color in [(261, 177, "ffffff"), (361, 137, "ce343a"),
                            (392, 137, "ce343a"), (393, 137, "ffffff"),
                            (519, 399, "172331")]:
            path = self.shot("drag", B, MOVED, edits=[(x, y, color)])
            with self.subTest(x=x, y=y):
                with self.assertRaises(ValueError) as caught:
                    probe.check_frame(path, "drag")
                self.assertIn(f"({x},{y}) got #{color}", str(caught.exception))

    def test_cli_reports_first_residue_in_scan_order(self):
        self.sequence()
        self.shot("drag", B, MOVED, edits=[(19, 21, "123456"), (20, 20, "ce343a")])
        run = subprocess.run([sys.executable, "-B", probe.__file__, self.directory],
                             capture_output=True, text=True)
        self.assertEqual(run.returncode, 1)
        self.assertIn("drag.ppm: (20,20) got #ce343a expected #172330", run.stderr)

    def test_reject_malformed_ppm(self):
        path = self.shot("close-b", w=520, h=400)
        self.assertEqual(probe.check_frame(path, "close-b"), (520, 400))
        data = path.read_bytes()
        for bad in [data[:-1], data + b"!", data.replace(b"P6", b"P3", 1),
                    data.replace(b"255", b"254", 1), data.replace(b"520", b"519", 1),
                    data.replace(b"400", b"399", 1)]:
            path.write_bytes(bad)
            with self.assertRaises(ValueError):
                probe.check_frame(path, "close-b")


if __name__ == "__main__":
    unittest.main()
