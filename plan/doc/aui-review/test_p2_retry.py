"""Negative controls for repeated display rejection, retry and teardown."""

import contextlib
import io
import unittest

import capture_p2_composite as pair
import p2_retry
import test_p2_composite as fixture
import test_p2_loss as loss_fixture


RETRY = """[info] 0x20 aui-retry: A=0xf00000001 B=0xd00000000 Job=306 service=300 snapshots=512
[info] 0x21 aui-retry: frame=baseline rects=5 focus=Some(2) grab=None pixels=208000
[info] 0x22 aui-retry: phase=recover attempt=1 pending=2 deferred=2 presents=0 bytes=0
[info] 0x23 aui-retry: phase=recover attempt=2 pending=2 deferred=2 presents=0 bytes=0
[info] 0x24 aui-retry: phase=recover attempt=3 pending=2 deferred=2 presents=0 bytes=0
[info] 0x25 aui-retry: phase=recover attempt=4 pending=2 deferred=2 presents=0 bytes=0
[info] 0x26 aui-retry: frame=denied rects=0 focus=Some(2) grab=None pixels=208000
[info] 0x27 aui-retry: frame=recovered rects=2 focus=Some(2) grab=None pixels=208000
[info] 0x28 aui-retry: frame=deferred rects=2 focus=Some(2) grab=None pixels=208000
[info] 0x29 aui-retry: phase=abandon attempt=1 pending=2 deferred=0 presents=0 bytes=0
[info] 0x2a aui-retry: phase=abandon attempt=2 pending=2 deferred=0 presents=0 bytes=0
[info] 0x2b aui-retry: phase=abandon attempt=3 pending=2 deferred=0 presents=0 bytes=0
[info] 0x2c aui-retry: phase=abandon attempt=4 pending=2 deferred=0 presents=0 bytes=0
[info] 0x2d aui-retry: frame=abandoned rects=0 focus=Some(2) grab=None pixels=208000
[info] 0x2e aui-retry: closed Job=153 service=150 snapshots=256
[info] 0x2f aui-retry: frame=detached rects=0 focus=None grab=None pixels=208000
[info] 0x30 aui-retry: done Job=0 service=0 snapshots=0 owner=none
"""
MOVED_GOLD = (260, 10, "eebe42")
FRAMES = {
    "baseline": (fixture.B, fixture.A),
    "denied": (fixture.B, fixture.A),
    "recovered": (fixture.GREEN, fixture.GOLD),
    "deferred": (fixture.GREEN, MOVED_GOLD),
    "abandoned": (fixture.GREEN, MOVED_GOLD),
    "detached": (fixture.GREEN, MOVED_GOLD),
}


class RetryTests(unittest.TestCase):
    def setUp(self):
        self.previous = loss_fixture.LossTests()
        self.addCleanup(self.previous.doCleanups)
        self.previous.setUp()
        self.base = self.previous.base
        self.out = self.base.out
        self.log = self.previous.log.replace(self.base.start, RETRY + self.base.start)

    def screenshots(self):
        images = self.previous.screenshots()
        for name, layers in FRAMES.items():
            images.shot(name, *layers)
        return images

    def test_reject_unbalanced_or_misordered_attempts_and_cleanup(self):
        for old, new in (
            ("0xd00000000", "0xd00000001"), ("Job=306", "Job=305"),
            ("service=300", "service=299"), ("snapshots=512", "snapshots=513"),
            ("baseline rects=5", "baseline rects=0"), ("phase=recover", "phase=abandon"),
            ("attempt=3", "attempt=2"), ("pending=2", "pending=4"),
            ("pending=2", "pending=0"), ("deferred=2", "deferred=0"),
            ("deferred=0", "deferred=2"), ("presents=0", "presents=1"),
            ("bytes=0", "bytes=4"), ("denied rects=0", "denied rects=2"),
            ("recovered rects=2", "recovered rects=4"), ("deferred rects=2", "deferred rects=0"),
            ("abandoned rects=0", "abandoned rects=2"), ("detached rects=0", "detached rects=1"),
            ("focus=None", "focus=Some(1)"), ("focus=Some(2)", "focus=None"),
            ("grab=None", "grab=Some(1)"), ("pixels=208000", "pixels=207999"),
            ("Job=153", "Job=306"), ("service=150", "service=300"), ("snapshots=256", "snapshots=512"),
            ("Job=0", "Job=153"), ("service=0", "service=150"), ("snapshots=0", "snapshots=256"),
            ("owner=none", "owner=held"),
        ):
            with self.subTest(old=old, new=new):
                self.assertIn(old, RETRY)
                bad = self.log.replace(RETRY, RETRY.replace(old, new, 1))
                with self.assertRaises(ValueError):
                    p2_retry.verify(self.out, bad)

    def test_reject_missing_duplicate_swapped_and_out_of_scope_records(self):
        lines = RETRY.splitlines(keepends=True)
        for i in range(len(lines)):
            swapped = lines.copy()
            swapped[i - 1], swapped[i] = lines[i], lines[i - 1]
            for bad in (lines[:i] + lines[i + 1:], lines[:i] + lines[i:i + 1] + lines[i:], swapped):
                with self.subTest(index=i), self.assertRaises(ValueError):
                    p2_retry.verify(self.out, self.log.replace(RETRY, "".join(bad)))
        loss = loss_fixture.LOSS
        for bad in (self.log.replace(loss + RETRY, RETRY + loss), self.log.replace(loss, ""),
                    self.log.replace(RETRY + self.base.start, self.base.start + RETRY),
                    self.log.replace(RETRY, "") + RETRY, self.log + lines[0]):
            with self.assertRaises(ValueError):
                p2_retry.verify(self.out, bad)

    def test_reject_one_changed_pixel_at_each_stage(self):
        images = self.screenshots()
        for stage, x, y, color in (
            ("baseline", 180, 80, "113fd7"), ("denied", 20, 20, "eebe42"),
            ("recovered", 260, 10, "eebe42"), ("deferred", 20, 20, "eebe42"),
            ("abandoned", 260, 10, "ce343a"), ("detached", 180, 80, "172330"),
        ):
            with self.subTest(stage=stage):
                images.shot(stage, *FRAMES[stage], edits=[(x, y, color)])
                with self.assertRaisesRegex(ValueError, rf"{stage}.ppm: \({x},{y}\) got #{color}"):
                    p2_retry.verify(self.out, self.log)
                images.shot(stage, *FRAMES[stage])

    def test_verify_all_25_frames_and_device_checks_in_one_run(self):
        self.screenshots()
        self.base.serial.write_bytes(self.log.replace("\n", "\r\n").encode())
        with contextlib.redirect_stdout(io.StringIO()) as report:
            pair.verify_run(self.out, self.base.aurora, prelude=p2_retry.PRELUDES)
        self.assertEqual(report.getvalue().count("208000 pixels OK"), 25)
        for check in ("check_fb_pattern", "check_display_submit", "check_display_d4",
                      "check_auicalc_anchors"):
            getattr(self.base.aurora, check).assert_called_once()
        for stage in ("grabbed", "progress", "abandoned", "raise"):
            path = self.out / f"{stage}.ppm"
            content = path.read_bytes()
            path.unlink()
            with self.subTest(stage=stage), self.assertRaisesRegex(FileNotFoundError, path.name):
                pair.verify_run(self.out, self.base.aurora, prelude=p2_retry.PRELUDES)
            path.write_bytes(content)


if __name__ == "__main__":
    unittest.main()
