"""Regression cases for the independent controls transcript check."""

import subprocess
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from verify_controls import documented_rows, verify


class ControlsTranscriptTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = documented_rows()

    def test_documented_replay(self):
        verify(self.rows)

    def test_floor_125_then_restore(self):
        checker = Path(__file__).with_name("verify_controls.py")
        original = ("\n".join(self.rows) + "\n").encode("utf-8")
        self.assertEqual(original.count(b"row=11,77"), 1)
        # Floor only the 26 px row height. The left and top padding still round to 11.
        y = 11 + 2 * (26 * 125 // 100)
        with TemporaryDirectory(prefix="controls-scale-") as directory:
            fixture = Path(directory) / "controls.stdout"
            command = [sys.executable, "-X", "utf8", "-B", checker, fixture]
            fixture.write_bytes(original)
            try:
                fixture.write_bytes(original.replace(b"row=11,77", f"row=11,{y}".encode()))
                bad = subprocess.run(command, capture_output=True, encoding="utf-8")
                self.assertEqual(bad.returncode, 1, bad.stderr)
                self.assertRegex(bad.stderr, r"scale=125 expected .*row=11,77 .*got .*row=11,75 ")
            finally:
                fixture.write_bytes(original)
            self.assertEqual(fixture.read_bytes(), original)
            good = subprocess.run(command, capture_output=True, encoding="utf-8")
            self.assertEqual(good.returncode, 0, good.stderr)
            self.assertEqual(good.stdout.strip(), "controls.stdout 3/3")

    def test_character_count_then_restore(self):
        source = Path(__file__).with_name("verify_controls.py").read_bytes()
        byte_count = b'len(candidate.encode("utf-8"))'
        self.assertEqual(source.count(byte_count), 1)
        original = ("\n".join(self.rows) + "\n").encode("utf-8")
        with TemporaryDirectory(prefix="controls-field-") as directory:
            checker = Path(directory) / "verify_controls.py"
            fixture = Path(directory) / "controls.stdout"
            fixture.write_bytes(original)
            command = [sys.executable, "-X", "utf8", "-B", checker, fixture]
            try:
                checker.write_bytes(source.replace(byte_count, b"len(candidate)"))
                bad = subprocess.run(command, capture_output=True, encoding="utf-8")
                self.assertEqual(bad.returncode, 1, bad.stderr)
                self.assertIn("after=A中B文', got", bad.stderr)
                self.assertIn("before=A中 attempted=B文 after=A中'", bad.stderr)
                self.assertEqual(fixture.read_bytes(), original)
            finally:
                checker.write_bytes(source)
            self.assertEqual(checker.read_bytes(), source)
            good = subprocess.run(command, capture_output=True, encoding="utf-8")
            self.assertEqual(good.returncode, 0, good.stderr)
            self.assertEqual(good.stdout.strip(), "controls.stdout 3/3")

    def test_requires_each_scale_once_in_order(self):
        for rows in (self.rows[:-1], self.rows + self.rows[:1], self.rows[::-1]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                verify(rows)

    def test_rejects_pixel_and_model_drift(self):
        for index, expected, wrong in (
            (1, "row=11,77", "row=11,76"),
            (2, "ok=178,112", "ok=142,96"),
            (0, "selected=2", "selected=1"),
            (0, "text=A文12", "text=AB文1"),
            (0, "bytes=6", "bytes=4"),
            (1, "after=A中", "after=A中B"),
        ):
            with self.subTest(wrong=wrong):
                rows = self.rows.copy()
                self.assertIn(expected, rows[index])
                rows[index] = rows[index].replace(expected, wrong)
                with self.assertRaisesRegex(ValueError, f"scale={100 + 25 * index} expected"):
                    verify(rows)


if __name__ == "__main__":
    unittest.main()
