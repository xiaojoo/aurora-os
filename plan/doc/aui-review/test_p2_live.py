"""Host controls for the interrupted copies and the three-process P2 service."""

import contextlib
import io
import unittest
from unittest.mock import Mock

import capture_p2_composite as pair
import p2_live
import test_p2_service as fixture


SPLIT = """[info] 0xa aui-split: frame=split64 prefix=65536 old=113fd7 new=eebe42 rejected=1 rgb=ce343a presents=1 bytes=307200
[info] 0xb aui-split: frame=split1 prefix=1 old=11954a new=113fd7 rejected=1 rgb=ce343a presents=1 bytes=307200
"""
SINGLE = fixture.SERVICE.replace("[info] 0x3", SPLIT + "[info] 0x3")
DUO = """[info] 0x10 aui-duo: start a=4294967296 b=4294967297 service=4294967298 Job=684 procs=3
[info] 0x11 aui-duo: frame=duo-live a=ce343a b=113fd7 presents=1 bytes=307200
[info] 0x12 aui-duo: frame=duo-pending a=ce343a b=113fd7 presents=1 bytes=307200
[info] 0x13 aui-duo: killed exit=137 owner=none Job=306 procs=2 pending=2
[info] 0x14 aui-duo: restart a=8589934592 b=8589934593 service=8589934594 Job=684 procs=3
[info] 0x15 aui-duo: frame=duo-resume a=ce343a b=113fd7 presents=1 bytes=307200
[info] 0x16 aui-duo: frame=duo-first a=11954a b=eebe42 presents=2 bytes=614400
[info] 0x17 aui-duo: frame=duo-second a=113fd7 b=ce343a presents=3 bytes=921600
[info] 0x18 aui-duo: frame=duo-reuse a=eebe42 b=11954a presents=4 bytes=1228800
[info] 0x19 aui-duo: rejected a=confirm1,confirm2,release1,release2 b=confirm1,confirm2,release1,release2
[info] 0x20 aui-duo: done exit=0 owner=none Job=0 procs=0
"""
OLD = ("ce343a", "113fd7")
FRAMES = {
    "duo-live": OLD, "duo-pending": OLD, "duo-resume": OLD,
    "duo-first": ("11954a", "eebe42"), "duo-second": ("113fd7", "ce343a"),
    "duo-reuse": ("eebe42", "11954a"),
}


class LiveTests(unittest.TestCase):
    def setUp(self):
        self.previous = fixture.ServiceTests()
        self.addCleanup(self.previous.doCleanups)
        self.previous.setUp()
        self.out = self.previous.out
        self.base = self.previous.base
        self.log = self.previous.log.replace(fixture.SERVICE, SINGLE + DUO)

    def screenshots(self):
        images = self.previous.previous.screenshots()
        for stage in fixture.COLORS:
            self.previous.shot(stage)
        for stage in ("split64", "split1"):
            (self.out / f"{stage}.ppm").write_bytes((self.out / "sealed.ppm").read_bytes())
        for stage, (a, b) in FRAMES.items():
            images.shot(stage, (0, 0, a), (80, 80, b))

    def test_36_frames_and_original_device_checks(self):
        self.screenshots()
        self.base.serial.write_bytes(self.log.replace("\n", "\r\n").encode())
        with contextlib.redirect_stdout(io.StringIO()) as report:
            pair.verify_run(self.out, self.base.aurora, prelude=p2_live.PRELUDES)
        self.assertEqual(report.getvalue().count("76800 pixels OK"), 11)
        self.assertEqual(report.getvalue().count("208000 pixels OK"), 25)
        for check in ("check_fb_pattern", "check_display_submit", "check_display_d4",
                      "check_auicalc_anchors"):
            getattr(self.base.aurora, check).assert_called_once()
        for stage in ("split64", "split1", "restarted", "duo-pending", "duo-reuse", "drag"):
            path = self.out / f"{stage}.ppm"
            data = path.read_bytes()
            path.unlink()
            with self.subTest(stage=stage), self.assertRaisesRegex(FileNotFoundError, path.name):
                pair.verify_run(self.out, self.base.aurora, prelude=p2_live.PRELUDES)
            path.write_bytes(data)

    def test_mixed_tags_have_one_capture_cursor(self):
        records = [line for line in SINGLE.splitlines() if "frame=" in line]
        pending = ["\n".join(records[:i]) + "\n" for i in range(1, 6)]
        pending.insert(1, pending[1][:-1])
        shots = []

        def stopped():
            if not pending:
                return True
            self.base.serial.write_bytes(pending.pop(0).encode())
            return False

        probe = p2_live.SERVICE
        with contextlib.redirect_stdout(io.StringIO()):
            pair.capture(self.base.serial, self.out, stopped, lambda path: shots.append(path.stem),
                         tag=probe.tag, stages=probe.stages)
        self.assertEqual(shots, ["sealed", "split64", "split1", "pending", "restarted"])
        shoot = Mock()
        with self.assertRaisesRegex(ValueError, "expected sealed"):
            pair.capture(self.base.serial, self.out, lambda: False, shoot,
                         tag=probe.tag, stages=probe.stages)
        shoot.assert_not_called()

    def test_reject_wrong_cut_rewrite_or_presentation(self):
        for old, new in (
            ("prefix=65536", "prefix=65535"), ("prefix=1", "prefix=0"),
            ("old=113fd7", "old=eebe42"), ("new=113fd7", "new=11954a"),
            ("rejected=1", "rejected=0"), ("rgb=ce343a", "rgb=11954a"),
            ("presents=1", "presents=2"), ("bytes=307200", "bytes=614400"),
        ):
            with self.subTest(old=old), self.assertRaises(ValueError):
                p2_live.verify_service(self.out, self.log.replace(SPLIT, SPLIT.replace(old, new, 1)))

    def test_reject_identity_ticket_pending_cleanup_or_submission_mismatch(self):
        for old, new in (
            ("4294967296", "0"), ("4294967297", "4294967296"),
            ("4294967298", "18446744073709551618"), ("8589934592", "4294967296"),
            ("8589934593", "4294967297"), ("8589934594", "4294967298"),
            ("8589934593", "8589934595"), ("8589934594", "8589934592"),
            ("Job=684", "Job=683"), ("Job=306", "Job=153"), ("procs=3", "procs=2"),
            ("pending=2", "pending=1"), ("exit=137", "exit=0"), ("owner=none", "owner=held"),
            ("a=confirm1,confirm2,", "a=confirm1,"), ("b=confirm1,confirm2,", "b=confirm2,"),
            ("release1,release2 b=", "release1 b="), ("release2\n", "accepted\n"),
            ("duo-resume a=ce343a", "duo-resume a=eebe42"), ("b=113fd7", "b=11954a"),
            ("presents=4", "presents=5"), ("bytes=921600", "bytes=614400"),
            ("Job=0", "Job=306"), ("procs=0", "procs=1"),
        ):
            with self.subTest(old=old, new=new):
                self.assertIn(old, DUO)
                with self.assertRaises(ValueError):
                    p2_live.verify_duo(self.out, self.log.replace(DUO, DUO.replace(old, new, 1)))

    def test_missing_ticket_reports_the_actual_rejection_line(self):
        with self.assertRaisesRegex(ValueError, "rejected a=confirm1,release1,release2"):
            p2_live.verify_duo(self.out, self.log.replace("a=confirm1,confirm2,", "a=confirm1,"))

    def test_reject_insertions_deletions_reordering_and_wrong_scope(self):
        for run, verify in ((SINGLE, p2_live.verify_service), (DUO, p2_live.verify_duo)):
            lines = run.splitlines(keepends=True)
            for i, line in enumerate(lines):
                swapped = lines.copy()
                swapped[i - 1], swapped[i] = line, lines[i - 1]
                for edited in (lines[:i] + lines[i+1:], lines[:i] + [line] + lines[i:], swapped):
                    with self.subTest(index=i), self.assertRaises(ValueError):
                        verify(self.out, self.log.replace(run, "".join(edited)))
            with self.assertRaises(ValueError):
                verify(self.out, self.log.replace(run, "") + run)
        with self.assertRaises(ValueError):
            p2_live.verify_duo(self.out, self.log.replace(SINGLE + DUO, DUO + SINGLE))

    def test_reject_single_pixel_at_copy_edges_occlusion_marker_and_corners(self):
        self.screenshots()
        for stage, x, y in (
            ("split64", 15, 273), ("split64", 16, 273), ("split1", 0, 0), ("split1", 1, 0),
            ("duo-live", 79, 80), ("duo-pending", 80, 80), ("duo-resume", 80, 79),
            ("duo-first", 101, 127), ("duo-second", 181, 207), ("duo-second", 212, 207),
            ("duo-second", 213, 207), ("duo-reuse", 239, 319),
        ):
            path = self.out / f"{stage}.ppm"
            original = path.read_bytes()
            i = len(original) - 537 * 411 * 3 + 3 * (y * 537 + x)
            path.write_bytes(original[:i] + b"\x00\x12\x34" + original[i+3:])
            verify = p2_live.verify_duo if stage in FRAMES else p2_live.verify_service
            with self.subTest(stage=stage, x=x, y=y), self.assertRaisesRegex(
                    ValueError, rf"{stage}.ppm: \({x},{y}\) got #001234"):
                verify(self.out, self.log)
            path.write_bytes(original)

    def test_reject_malformed_or_resized_shots(self):
        self.screenshots()
        for stage, verify in (("split64", p2_live.verify_service), ("duo-resume", p2_live.verify_duo)):
            path = self.out / f"{stage}.ppm"
            data = path.read_bytes()
            for bad in (data[:-1], data + b"!", b"P3" + data[2:],
                        data.replace(b"537 411", b"411 537", 1)):
                path.write_bytes(bad)
                with self.subTest(stage=stage), self.assertRaisesRegex(ValueError, path.name):
                    verify(self.out, self.log)


if __name__ == "__main__":
    unittest.main()
