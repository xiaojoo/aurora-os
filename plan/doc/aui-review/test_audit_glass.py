"""Negative controls for the standalone glass archive check."""

from pathlib import Path
import tempfile
import unittest

from audit_glass import check_control, check_replay


def replay():
    lines = ["ARGB 1280x800 host frame_buffers_bytes=12288000 extra_cache_bytes=368640"]
    for name, n in (("cold", 64), ("warm", 64), ("clips", 5), ("pointer", 6), ("drag", 5), ("settings", 17)):
        for enabled in ("false", "true"):
            hit = enabled == "true" and name == "warm"
            lines.append(
                f"{name} cached={enabled} n={n} hits={n if hit else 0} bar_reads={50 if hit else 100} "
                "expanded_union_px=32 copied_bytes=128 ns[p50,p95,p99] input=[1, 2, 3] frame=[10, 20, 30]"
            )
    lines += ["warm_p95_no_regression=true", "process VmHWM: 100 kB", "back_and_front_vs_full=0"]
    return "\n".join(lines)


class ReplayTests(unittest.TestCase):
    def test_thresholds_are_inclusive(self):
        self.assertIn("322 steps", check_replay(replay()))

    def test_reject_incomplete_or_inconsistent_results(self):
        good = replay()
        for old, new in (
            ("1280x800", "1280x720"), ("drag cached", "clips cached"),
            ("settings cached=true n=17", "settings cached=true n=16"),
            ("copied_bytes=128", "copied_bytes=0"), ("hits=64", "hits=63"),
            ("bar_reads=50", "bar_reads=51"), ("100 kB", "0 kB"),
            ("back_and_front_vs_full=0", "back_and_front_vs_full=1"),
            ("warm_p95_no_regression=true", "warm_p95_no_regression=false"),
            ("[10, 20, 30]", "[10, 40, 30]"),
        ):
            with self.subTest(old=old), self.assertRaises(ValueError):
                check_replay(good.replace(old, new, 1))
        with self.assertRaises(ValueError):
            check_replay("\n".join(line for line in good.splitlines() if not line.startswith("pointer ")))

    def test_recalculate_p95_even_when_flag_says_success(self):
        lines = [line.replace("10, 20,", "10, 21,") if line.startswith("warm cached=true") else line
                 for line in replay().splitlines()]
        with self.assertRaisesRegex(ValueError, "P95"):
            check_replay("\n".join(lines))


class PixelTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.images = self.root / "negative"
        self.images.mkdir()
        message = "1 different pixels, first=(640,785) actual=FF123457 expected=FF123456"
        (self.images / "first.txt").write_text(message, encoding="ascii")
        (self.root / "negative.exit").write_text("1", encoding="ascii")
        (self.root / "negative.log").write_text(
            f"warm cached=true step=0 Move(650, 785) front: {message}", encoding="ascii"
        )
        for name, pixel in (("expected", "123456"), ("actual", "123457"), ("diff", "ff0080")):
            data = bytearray(1280 * 800 * 3)
            pos = 3 * (1280 * 785 + 640)
            data[pos:pos + 3] = bytes.fromhex(pixel)
            (self.images / f"{name}.ppm").write_bytes(b"P6\n1280 800\n255\n" + data)

    def test_entire_ppm_and_mask_must_agree(self):
        check_control(self.root)
        for name in ("actual", "expected", "diff"):
            path = self.images / f"{name}.ppm"
            data = path.read_bytes()
            for bad in (data[:-1], data[:-1] + b"\x01", data.replace(b"P6", b"P5", 1)):
                path.write_bytes(bad)
                with self.subTest(name=name), self.assertRaises(ValueError):
                    check_control(self.root)
            path.write_bytes(data)

    def test_wrong_failure_cannot_validate_images(self):
        for path, bad in ((self.root / "negative.exit", "0"), (self.root / "negative.log", "build failed"),
                          (self.images / "first.txt", "1 different pixels, first=(641,785)")):
            original = path.read_bytes()
            path.write_text(bad, encoding="ascii")
            with self.subTest(name=path.name), self.assertRaises(ValueError):
                check_control(self.root)
            path.write_bytes(original)
