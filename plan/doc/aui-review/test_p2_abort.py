"""Host controls for the interrupted P2 snapshot and same-PID reconnect."""

import contextlib
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import capture_p2_composite as pair
import p2_abort
import test_capture_p2_composite as capture_fixture
import test_p2_composite as fixture


LOG = """[ktest] 0x1 next t_surface_map
[info] 0x2 aui-abort: A=0xa00000001 B=0x900000000 Job=306 service=300
[info] 0x3 aui-abort: frame=grabbed rects=5 focus=Some(1) grab=Some(1) pixels=208000
[info] 0x4 aui-abort: copied=64/75 slot=1 seq=2 exit=137 Job=153 service=150
[info] 0x5 aui-abort: frame=preserved rects=2 focus=Some(2) grab=None pixels=208000
[info] 0x6 aui-abort: frame=survivor rects=2 focus=Some(2) grab=None pixels=208000
[info] 0x7 aui-abort: reconnect=0xb00000001 slot=1 seq=2 confirm=rejected release=rejected Job=306 service=300
[info] 0x8 aui-abort: frame=rejoined rects=2 focus=Some(3) grab=None pixels=208000
[info] 0x9 aui-abort: frame=cleared rects=2 focus=None grab=None pixels=208000
[info] 0xa aui-abort: done Job=0 service=0
[info] 0xb aui-pair: A=0xd00000001 B=0xc00000000 Job=306 service=300
[test] 0xc t_surface_map -> ok
"""


class AbortTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)

    def screenshots(self):
        # Reuse the existing independent QMP fixture generator, including its odd stride.
        images = fixture.CompositeTests()
        images.directory = self.directory
        images.shot("grabbed", fixture.B, fixture.A)
        images.shot("preserved", fixture.GREEN, fixture.A)
        images.shot("survivor", fixture.B)
        images.shot("rejoined", fixture.B, fixture.GOLD)
        images.shot("cleared")
        return images

    def test_all_frames_and_missing_or_resized_capture(self):
        images = self.screenshots()
        result = p2_abort.verify(self.directory, LOG.replace("\n", "\r\n"))
        self.assertEqual(result.count("537x411  208000 pixels OK"), 5)
        self.assertEqual(tuple(line.split()[0] for line in result.splitlines()),
                         ("grabbed", "preserved", "survivor", "rejoined", "cleared"))
        path = images.shot("survivor", fixture.B, w=538)
        with self.assertRaisesRegex(ValueError, "survivor.ppm: got 538x411"):
            p2_abort.verify(self.directory, LOG)
        path.unlink()
        with self.assertRaisesRegex(FileNotFoundError, "survivor.ppm"):
            p2_abort.verify(self.directory, LOG)

    def test_reject_wrong_layer_partial_copy_stale_peer_or_residue(self):
        for stage, layers, point in (
            ("grabbed", (fixture.A, fixture.B), (160, 50)),
            ("preserved", (fixture.GREEN, fixture.GOLD), (20, 20)),
            ("preserved", (fixture.B, fixture.A), (260, 50)),
            ("survivor", (fixture.GREEN,), (160, 50)),
            ("survivor", (fixture.B, fixture.A), (20, 20)),
            ("rejoined", (fixture.B, fixture.A), (20, 20)),
            ("cleared", (fixture.B,), (160, 50)),
        ):
            with self.subTest(stage=stage, layers=layers):
                images = self.screenshots()
                images.shot(stage, *layers)
                with self.assertRaises(ValueError) as caught:
                    p2_abort.verify(self.directory, LOG)
                x, y = point
                self.assertIn(f"{stage}.ppm: ({x},{y})", str(caught.exception))

    def test_reject_even_one_pixel_from_unfinished_frame(self):
        images = self.screenshots()
        # Last copied pixel at the 64-page boundary in a 240-pixel-wide buffer.
        images.shot("preserved", fixture.GREEN, fixture.A, edits=[(35, 293, "eebe42")])
        with self.assertRaisesRegex(ValueError, r"preserved.ppm: \(35,293\) got #eebe42"):
            p2_abort.verify(self.directory, LOG)

    def test_reject_wrong_grab_focus_repaint_receipt_or_cleanup_before_images(self):
        for old, new in (
            ("grab=Some(1)", "grab=None"), ("grabbed rects=5", "grabbed rects=0"),
            ("preserved rects=2", "preserved rects=0"), ("focus=Some(2)", "focus=Some(1)"),
            ("focus=Some(2) grab=None", "focus=Some(2) grab=Some(1)"),
            ("focus=Some(1)", "focus=Some(2)"), ("focus=Some(3)", "focus=Some(2)"),
            ("pixels=208000", "pixels=207999"), ("64/75", "63/75"), ("137", "0"),
            ("slot=1", "slot=0"), ("seq=2", "seq=1"), ("seq=2 confirm", "seq=1 confirm"),
            ("confirm=rejected", "confirm=accepted"), ("release=rejected", "release=accepted"),
            ("Job=0", "Job=153"), ("service=0", "service=150"),
            ("Job=153", "Job=306"), ("service=150", "service=300"),
            ("Job=306", "Job=153"), ("service=300", "service=150"),
            ("0x900000000", "0x900000001"),
            ("0xb00000001", "0xa00000001"), ("0xb00000001", "0xb00000000"),
            ("0xb00000001", "0x10000000b00000001"),
        ):
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                p2_abort.verify(self.directory, LOG.replace(old, new, 1))

    def test_reject_out_of_order_repeated_or_foreign_evidence(self):
        lines = LOG.splitlines(keepends=True)
        for i in range(1, 11):
            swapped = lines.copy()
            swapped[i - 1], swapped[i] = lines[i], lines[i - 1]
            for bad in (lines[:i] + lines[i + 1:], lines[:i] + lines[i - 1:], swapped):
                with self.subTest(index=i), self.assertRaises(ValueError):
                    p2_abort.verify(self.directory, "".join(bad))

    def test_one_runner_takes_thirteen_shots_in_order(self):
        shots = []
        dest = self.directory / "shots"
        serial = self.directory / "shots-build" / "serial.log"
        lines = LOG.partition("[test]")[0].splitlines(keepends=True)
        lines.extend(f"[info] 0xc aui-pair: {event} rects=1\n" for event in pair.FRAMES)
        chunks = iter(lines)

        def poll():
            chunk = next(chunks, None)
            if not chunk:
                return 0
            with serial.open("ab") as f:
                f.write(chunk.encode())
            return None

        aurora = Mock()
        aurora.qmp_screendump.side_effect = lambda port, path: shots.append(path.name)
        with patch.dict(sys.modules, aurora=aurora), patch.object(sys, "path", sys.path[:]), \
                patch.object(Path, "is_file", return_value=True), \
                patch.object(pair.subprocess, "Popen") as start, \
                patch.object(pair, "check_run") as check, patch.object(pair.shutil, "copyfile"), \
                patch.object(pair.time, "sleep"), contextlib.redirect_stdout(io.StringIO()):
            runner = start.return_value.__enter__.return_value
            runner.poll.side_effect = poll
            runner.returncode = 0
            pair.run(dest, prelude=p2_abort.REPLAY)
            start.assert_called_once()
            check.assert_called_once_with(dest, 0, aurora, prelude=p2_abort.REPLAY)
        self.assertEqual(shots, [f"{stage}.ppm" for stage in p2_abort.STAGES + pair.STAGES])

    def test_missed_abort_frame_cannot_be_replaced_by_a_later_image(self):
        serial = self.directory / "serial.log"
        serial.write_text(LOG)
        shoot = Mock()
        with self.assertRaisesRegex(ValueError, "expected grabbed"):
            pair.capture(serial, self.directory, lambda: False, shoot, tag="aui-abort",
                         stages=p2_abort.STAGES)
        shoot.assert_not_called()

    def test_offline_verdict_requires_both_replays(self):
        # Join two independent fixtures at the original t_surface_map anchor.
        base = capture_fixture.CaptureTests()
        self.addCleanup(base.doCleanups)
        base.setUp()
        self.directory = base.out
        images = self.screenshots()
        images.sequence()
        first = LOG.partition("\n")[2].partition("[info] 0xb aui-pair:")[0]
        base.serial.write_text(base.log.replace(base.start, first + base.start), encoding="utf-8")
        with contextlib.redirect_stdout(io.StringIO()) as result:
            pair.verify_run(base.out, base.aurora, prelude=p2_abort.REPLAY)
        self.assertEqual(result.getvalue().count("208000 pixels OK"), 13)
        images.shot("preserved", fixture.GREEN, fixture.GOLD)
        with self.assertRaisesRegex(ValueError, "preserved.ppm"):
            pair.verify_run(base.out, base.aurora, prelude=p2_abort.REPLAY)
        self.screenshots()
        images.shot("hold", fixture.A, fixture.B)
        with self.assertRaisesRegex(ValueError, "hold.ppm"):
            pair.verify_run(base.out, base.aurora, prelude=p2_abort.REPLAY)


if __name__ == "__main__":
    unittest.main()
