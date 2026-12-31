"""Negative controls for loss of A's release while B keeps updating."""

import contextlib
import io
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, patch

import capture_p2_composite as pair
import p2_abort
import p2_loss
import test_capture_p2_composite as capture_fixture
import test_p2_abort as abort_fixture
import test_p2_composite as fixture


LOSS = """[info] 0x10 aui-loss: A=0xd00000001 B=0xc00000000 Job=306 service=300 snapshots=512
[info] 0x11 aui-loss: pending=1 limit=1 slot=0 seq=1
[info] 0x12 aui-loss: frame=lost rects=2 focus=Some(2) grab=Some(2) pixels=208000
[info] 0x13 aui-loss: frame=progress rects=1 focus=Some(2) grab=Some(2) pixels=208000
[info] 0x14 aui-loss: frame=again rects=1 focus=Some(2) grab=Some(2) pixels=208000
[info] 0x15 aui-loss: closed pending=0 Job=153 service=150 snapshots=256
[info] 0x16 aui-loss: frame=alone rects=2 focus=Some(1) grab=None pixels=208000
[info] 0x17 aui-loss: reconnect=0xe00000001 slot=0 seq=1 confirm=rejected release=rejected Job=306 service=300 snapshots=512
[info] 0x18 aui-loss: frame=fresh rects=1 focus=Some(3) grab=None pixels=208000
[info] 0x19 aui-loss: frame=empty rects=2 focus=None grab=None pixels=208000
[info] 0x1a aui-loss: done pending=0 Job=0 service=0 snapshots=0
"""
ABORT = abort_fixture.LOG.partition("\n")[2].partition("[info] 0xb aui-pair:")[0]


class LossTests(unittest.TestCase):
    def setUp(self):
        self.base = capture_fixture.CaptureTests()
        self.addCleanup(self.base.doCleanups)
        self.base.setUp()
        self.out = self.base.out
        self.log = self.base.log.replace(self.base.start, ABORT + LOSS + self.base.start)

    def screenshots(self):
        previous = abort_fixture.AbortTests()
        previous.directory = self.out
        images = previous.screenshots()
        images.shot("lost", fixture.B, fixture.GOLD)
        images.shot("progress", fixture.GREEN, fixture.GOLD)
        images.shot("again", fixture.B, fixture.GOLD)
        images.shot("alone", fixture.GREEN)
        images.shot("fresh", fixture.GREEN, fixture.A)
        images.shot("empty")
        images.sequence()
        return images

    def test_ticket_bound_mapping_snapshot_and_identity_checks(self):
        for old, new in (
            ("pending=1", "pending=0"), ("pending=1", "pending=2"), ("limit=1", "limit=2"),
            ("slot=0", "slot=1"), ("seq=1", "seq=3"), ("closed pending=0", "closed pending=1"),
            ("Job=153", "Job=306"), ("service=150", "service=300"), ("snapshots=256", "snapshots=512"),
            ("Job=306", "Job=153"), ("service=300", "service=150"), ("snapshots=512", "snapshots=256"),
            ("done pending=0", "done pending=1"), ("Job=0", "Job=153"), ("service=0", "service=1"),
            ("snapshots=0", "snapshots=256"), ("0xc00000000", "0xc00000001"),
            ("0xe00000001", "0xd00000001"), ("0xe00000001", "0xe00000002"),
            ("0xe00000001", "0x10000000e00000001"), ("1 slot=0 seq=1 confirm", "1 slot=1 seq=1 confirm"),
            ("seq=1 confirm", "seq=2 confirm"), ("confirm=rejected", "confirm=accepted"),
            ("release=rejected", "release=accepted"), ("rejected Job=306", "rejected Job=153"),
        ):
            with self.subTest(old=old, new=new):
                self.assertIn(old, LOSS)
                with self.assertRaises(ValueError):
                    p2_loss.verify(self.out, self.log.replace(LOSS, LOSS.replace(old, new, 1)))

    def test_reject_missing_duplicate_swapped_or_foreign_records(self):
        lines = LOSS.splitlines(keepends=True)
        for i in range(len(lines)):
            swapped = lines.copy()
            swapped[i - 1], swapped[i] = lines[i], lines[i - 1]
            for bad in (lines[:i] + lines[i + 1:], lines[:i + 1] + lines[i:], swapped):
                with self.subTest(index=i), self.assertRaises(ValueError):
                    p2_loss.verify(self.out, self.log.replace(LOSS, "".join(bad)))
        for bad in (self.log.replace(ABORT + LOSS, LOSS + ABORT),
                    self.log.replace(LOSS + self.base.start, self.base.start + LOSS),
                    self.log.replace(LOSS, "") + LOSS, self.log + lines[0], self.log.replace(ABORT, "")):
            with self.assertRaises(ValueError):
                p2_loss.verify(self.out, bad)

    def test_reject_wrong_route_or_missing_submit(self):
        for old, new in (
            ("grab=Some(2)", "grab=None"), ("focus=Some(2)", "focus=Some(1)"),
            ("again rects=1", "again rects=0"), ("progress rects=1", "progress rects=0"),
            ("focus=Some(1) grab=None", "focus=Some(1) grab=Some(2)"),
            ("focus=Some(1)", "focus=Some(2)"), ("focus=Some(3)", "focus=Some(2)"),
            ("focus=None", "focus=Some(3)"), ("pixels=208000", "pixels=207999"),
        ):
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                p2_loss.verify(self.out, self.log.replace(LOSS, LOSS.replace(old, new, 1)))

    def test_detect_one_wrong_pixel_in_every_frame(self):
        images = self.screenshots()
        for stage, layers, x, y, color in (
            ("lost", (fixture.B, fixture.GOLD), 180, 80, "113fd7"),
            ("progress", (fixture.GREEN, fixture.GOLD), 260, 50, "113fd7"),
            ("again", (fixture.B, fixture.GOLD), 260, 50, "11954a"),
            ("alone", (fixture.GREEN,), 20, 20, "eebe42"),
            ("fresh", (fixture.GREEN, fixture.A), 20, 20, "eebe42"),
            ("empty", (), 160, 50, "11954a"),
        ):
            with self.subTest(stage=stage):
                images.shot(stage, *layers, edits=[(x, y, color)])
                with self.assertRaisesRegex(ValueError, rf"{stage}.ppm: \({x},{y}\) got #{color}"):
                    p2_loss.verify(self.out, self.log)
                images.shot(stage, *layers)

    def test_offline_verdict_requires_all_nineteen_frames(self):
        self.screenshots()
        self.base.serial.write_bytes(self.log.replace("\n", "\r\n").encode())
        with contextlib.redirect_stdout(io.StringIO()) as report:
            pair.verify_run(self.out, self.base.aurora, prelude=p2_loss.PRELUDES)
        self.assertEqual(report.getvalue().count("208000 pixels OK"), 19)
        for stage in ("grabbed", "progress", "raise"):
            path = self.out / f"{stage}.ppm"
            content = path.read_bytes()
            path.unlink()
            with self.subTest(stage=stage), self.assertRaisesRegex(FileNotFoundError, path.name):
                pair.verify_run(self.out, self.base.aurora, prelude=p2_loss.PRELUDES)
            path.write_bytes(content)

    def test_live_capture_one_runner_nineteen_frames(self):
        shots = []
        dest = self.out / "shots"
        serial = self.out / "shots-build" / "serial.log"
        chunks = iter(self.log.partition(" next t_surface_map\n")[2].splitlines(keepends=True))

        def poll():
            chunk = next(chunks, None)
            if not chunk:
                return 0
            with serial.open("ab") as f:
                f.write(chunk.encode())
            return None

        aurora = Mock()
        aurora.qmp_screendump.side_effect = lambda port, path: shots.append(path.stem)
        with patch.dict(sys.modules, aurora=aurora), patch.object(sys, "path", sys.path[:]), \
                patch.object(Path, "is_file", return_value=True), \
                patch.object(pair.subprocess, "Popen") as start, \
                patch.object(pair, "check_run") as check, patch.object(pair.shutil, "copyfile"), \
                patch.object(pair.time, "sleep"), contextlib.redirect_stdout(io.StringIO()):
            runner = start.return_value.__enter__.return_value
            runner.poll.side_effect = poll
            runner.returncode = 0
            pair.run(dest, prelude=p2_loss.PRELUDES)
            start.assert_called_once()
            check.assert_called_once_with(dest, 0, aurora, prelude=p2_loss.PRELUDES)
        self.assertEqual(tuple(shots), p2_abort.STAGES + p2_loss.STAGES + pair.STAGES)


if __name__ == "__main__":
    unittest.main()
