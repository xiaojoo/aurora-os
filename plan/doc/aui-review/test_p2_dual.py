"""Negative controls for the two-client Ring 3 service and its restart."""

import contextlib
import io
import unittest
from unittest.mock import Mock

import capture_p2_composite as pair
import p2_dual
import test_p2_copy as copy_fixture
import test_p2_loss as loss_fixture


DUAL = """[info] 0x11 aui-dual: start pid=2 slot=5 id=41 Job=684 A=4294967296 B=4294967297
[info] 0x12 aui-dual: frame=dual-first a=ce343a b=113fd7 presents=1 bytes=307200
[info] 0x13 aui-dual: frame=dual-pending a=ce343a b=113fd7 presents=1 bytes=307200
[info] 0x14 aui-dual: killed exit=137 owner=none Job=306 procs=2 pending=2
[info] 0x15 aui-dual: restart pid=2 slot=5 id=44 Job=684 A=8589934592 B=8589934593
[info] 0x16 aui-dual: frame=dual-rejoined a=11954a b=eebe42 presents=2 bytes=614400
[info] 0x17 aui-dual: frame=dual-updated a=113fd7 b=ce343a presents=3 bytes=921600
[info] 0x18 aui-dual: frame=dual-reused a=eebe42 b=113fd7 presents=4 bytes=1228800
[info] 0x19 aui-dual: done exit=0 owner=none Job=0 procs=0 stale=4
"""
COLORS = {
    "dual-first": ("ce343a", "113fd7"),
    "dual-pending": ("ce343a", "113fd7"),
    "dual-rejoined": ("11954a", "eebe42"),
    "dual-updated": ("113fd7", "ce343a"),
    "dual-reused": ("eebe42", "113fd7"),
}


class DualTests(unittest.TestCase):
    def setUp(self):
        self.previous = copy_fixture.CopyTests()
        self.addCleanup(self.previous.doCleanups)
        self.previous.setUp()
        self.base = self.previous.base
        self.out = self.previous.out
        self.log = self.previous.log.replace(loss_fixture.ABORT, DUAL + loss_fixture.ABORT)

    def shot(self, stage, edit=None, w=537, h=411):
        # Draw A at (0,0), then B at (120,0). Clip every write at the target edge.
        data = bytearray(b"\x20\x0a\x23" * w * h)
        for origin, rgb in zip((0, 120), COLORS[stage], strict=True):
            width = min(240, 240 - origin)
            for y in range(320):
                row = bytearray(bytes.fromhex(rgb) * 240)
                if y == 127:
                    row[101*3:133*3] = b"\xff" * (32 * 3)
                i = 3 * (y * w + origin)
                data[i:i+width*3] = row[:width*3]
        if edit:
            x, y, color = edit
            i = 3 * (y * w + x)
            data[i:i+3] = bytes.fromhex(color)
        path = self.out / f"{stage}.ppm"
        path.write_bytes(f"P6\n# QEMU\n{w} {h}\n255\n".encode() + data)
        return path

    def screenshots(self):
        for stage in COLORS:
            self.shot(stage)

    def test_combined_replay_and_device_checks(self):
        self.previous.screenshots()
        self.screenshots()
        self.base.serial.write_bytes(self.log.replace("\n", "\r\n").encode())
        with contextlib.redirect_stdout(io.StringIO()) as report:
            pair.verify_run(self.out, self.base.aurora, prelude=p2_dual.PRELUDES)
        self.assertEqual(report.getvalue().count("76800 pixels OK"), 12)
        self.assertEqual(report.getvalue().count("208000 pixels OK"), 25)
        for check in ("check_fb_pattern", "check_display_submit", "check_display_d4",
                      "check_auicalc_anchors"):
            getattr(self.base.aurora, check).assert_called_once()
        for stage in ("pending", "copy-hold", "dual-pending", "grabbed", "progress", "drag"):
            path = self.out / f"{stage}.ppm"
            saved = path.read_bytes()
            path.unlink()
            with self.subTest(stage=stage), self.assertRaisesRegex(FileNotFoundError, path.name):
                pair.verify_run(self.out, self.base.aurora, prelude=p2_dual.PRELUDES)
            path.write_bytes(saved)

    def test_reject_reused_generation_wrong_pid_and_incorrect_batch(self):
        for old, new in (
            ("pid=2", "pid=0"), ("pid=2", "pid=3"), ("slot=5", "slot=4"),
            ("id=41", "id=0"), ("id=44", "id=41"), ("id=44", "id=4294967296"),
            ("A=4294967296", "A=4294967297"), ("B=4294967297", "B=4294967298"),
            ("A=8589934592", "A=4294967296"), ("B=8589934593", "B=4294967297"),
            ("A=8589934592", "A=8589934595"), ("B=8589934593", "B=8589934595"),
            ("A=4294967296", "A=0"), ("B=4294967297", "B=18446744073709551617"),
            ("Job=684", "Job=683"), ("exit=137", "exit=0"), ("owner=none", "owner=held"),
            ("Job=306", "Job=684"), ("procs=2", "procs=3"), ("pending=2", "pending=1"),
            ("dual-pending a=ce343a", "dual-pending a=eebe42"), ("b=113fd7", "b=11954a"),
            ("presents=1", "presents=2"), ("bytes=614400", "bytes=307200"),
            ("presents=3", "presents=2"), ("bytes=1228800", "bytes=1228796"),
            ("exit=0", "exit=137"), ("Job=0", "Job=306"), ("procs=0", "procs=1"),
            ("stale=4", "stale=3"),
        ):
            with self.subTest(old=old, new=new):
                self.assertIn(old, DUAL)
                bad = self.log.replace(DUAL, DUAL.replace(old, new, 1))
                with self.assertRaises(ValueError):
                    p2_dual.verify(self.out, bad)
        # Match both generations so slot equality alone would pass.
        for old, new in (("pid=2", "pid=32768"), ("slot=5", "slot=2048")):
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, "invalid service"):
                p2_dual.verify(self.out, self.log.replace(DUAL, DUAL.replace(old, new)))

    def test_reject_out_of_scope_missing_duplicate_and_swapped_records(self):
        lines = DUAL.splitlines(keepends=True)
        for i in range(len(lines)):
            swapped = lines.copy()
            swapped[i - 1], swapped[i] = lines[i], lines[i - 1]
            for bad in (lines[:i] + lines[i+1:], lines[:i+1] + lines[i:], swapped):
                with self.subTest(index=i), self.assertRaises(ValueError):
                    p2_dual.verify(self.out, self.log.replace(DUAL, "".join(bad)))
        copy, abort = copy_fixture.COPY, loss_fixture.ABORT
        for bad in (self.log.replace(copy + DUAL, DUAL + copy), self.log.replace(copy, ""),
                    self.log.replace(DUAL + abort, abort + DUAL), self.log.replace(abort, ""),
                    DUAL + self.previous.log, self.previous.log + DUAL, self.log + lines[0]):
            with self.assertRaises(ValueError):
                p2_dual.verify(self.out, bad)

    def test_reject_bad_pixels_including_occlusion_edges_and_marker_clipping(self):
        self.screenshots()
        for stage, x, y, color in (
            ("dual-first", 0, 0, "113fd7"), ("dual-first", 100, 127, "ffffff"),
            ("dual-pending", 119, 126, "eebe42"), ("dual-pending", 120, 126, "11954a"),
            ("dual-rejoined", 101, 127, "11954a"), ("dual-rejoined", 119, 127, "11954a"),
            ("dual-updated", 120, 127, "ffffff"), ("dual-updated", 220, 127, "ffffff"),
            ("dual-updated", 221, 127, "ce343a"), ("dual-reused", 239, 127, "113fd7"),
            ("dual-reused", 239, 319, "ce343a"),
        ):
            self.shot(stage, (x, y, color))
            with self.subTest(stage=stage, x=x, y=y), self.assertRaisesRegex(
                    ValueError, rf"{stage}.ppm: \({x},{y}\) got #{color}"):
                p2_dual.verify(self.out, self.log)
            self.shot(stage)

    def test_reject_size_change_and_truncated_image(self):
        self.screenshots()
        self.shot("dual-pending", w=538)
        with self.assertRaisesRegex(ValueError, "dual-pending.ppm"):
            p2_dual.verify(self.out, self.log)
        path = self.shot("dual-pending")
        path.write_bytes(path.read_bytes()[:-1])
        with self.assertRaisesRegex(ValueError, "dual-pending.ppm"):
            p2_dual.verify(self.out, self.log)

    def test_distinct_screenshot_names_and_no_capture_after_missed_frame(self):
        parts = p2_dual.PRELUDES
        self.assertEqual(tuple(part.tag for part in parts), (
            "aui-service", "aui-copy", "aui-dual", "aui-abort", "aui-loss", "aui-retry"))
        names = tuple(name for part in parts for name in part.stages) + pair.STAGES
        self.assertEqual(len(names), len(set(names)))
        self.base.serial.write_bytes(self.log.encode())
        shoot = Mock()
        with self.assertRaisesRegex(ValueError, "expected dual-first"):
            pair.capture(self.base.serial, self.out, lambda: False, shoot,
                         tag=p2_dual.REPLAY.tag, stages=p2_dual.STAGES)
        shoot.assert_not_called()


if __name__ == "__main__":
    unittest.main()
