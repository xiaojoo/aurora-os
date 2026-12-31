"""Negative controls for the independent P2 display service and its restart."""

import contextlib
import io
import unittest
from unittest.mock import Mock

import capture_p2_composite as pair
import p2_service
import test_p2_loss as loss_fixture
import test_p2_retry as retry_fixture


SERVICE = """[info] 0x1 aui-service: start pid=1 slot=4 id=31 Job=231 source=75 target=75
[info] 0x2 aui-service: frame=sealed rgb=ce343a source=113fd7 presents=1 bytes=307200
[info] 0x3 aui-service: frame=pending rgb=ce343a source=113fd7 presents=1 bytes=307200
[info] 0x4 aui-service: killed exit=137 owner=none Job=78 procs=1
[info] 0x5 aui-service: restart pid=1 slot=4 id=32 Job=231 source=75 target=75
[info] 0x6 aui-service: frame=restarted rgb=eebe42 source=11954a presents=2 bytes=614400
[info] 0x7 aui-service: done exit=0 owner=none Job=0 procs=0
"""
COLORS = {"sealed": "ce343a", "pending": "ce343a", "restarted": "eebe42"}


class ServiceTests(unittest.TestCase):
    def setUp(self):
        self.previous = retry_fixture.RetryTests()
        self.addCleanup(self.previous.doCleanups)
        self.previous.setUp()
        self.base = self.previous.base
        self.out = self.base.out
        self.log = self.previous.log.replace(loss_fixture.ABORT, SERVICE + loss_fixture.ABORT)

    def shot(self, stage, edit=None, w=537, h=411):
        # Odd stride, arbitrary border, no decoration on this single surface.
        row = bytes.fromhex(COLORS[stage]) * 240 + b"\x0a\x20\x23" * (w - 240)
        data = bytearray(row * 320 + b"\xff" * (3 * w * (h - 320)))
        if edit:
            x, y, color = edit
            i = 3 * (y * w + x)
            data[i:i+3] = bytes.fromhex(color)
        path = self.out / f"{stage}.ppm"
        path.write_bytes(f"P6\n# QEMU\n{w} {h}\n255\n".encode() + data)
        return path

    def test_all_28_frames_and_original_device_checks(self):
        self.previous.screenshots()
        for stage in COLORS:
            self.shot(stage)
        self.base.serial.write_bytes(self.log.replace("\n", "\r\n").encode())
        with contextlib.redirect_stdout(io.StringIO()) as report:
            pair.verify_run(self.out, self.base.aurora, prelude=p2_service.PRELUDES)
        self.assertEqual(report.getvalue().count("76800 pixels OK"), 3)
        self.assertEqual(report.getvalue().count("208000 pixels OK"), 25)
        for check in ("check_fb_pattern", "check_display_submit", "check_display_d4",
                      "check_auicalc_anchors"):
            getattr(self.base.aurora, check).assert_called_once()
        for stage in ("sealed", "grabbed", "empty", "denied", "drag"):
            path = self.out / f"{stage}.ppm"
            saved = path.read_bytes()
            path.unlink()
            with self.subTest(stage=stage), self.assertRaisesRegex(FileNotFoundError, path.name):
                pair.verify_run(self.out, self.base.aurora, prelude=p2_service.PRELUDES)
            path.write_bytes(saved)

    def test_reject_wrong_identity_resources_and_submission(self):
        for old, new in (
            ("pid=1", "pid=2"), ("slot=4", "slot=5"), ("id=32", "id=31"),
            ("id=31", "id=0"), ("id=32", "id=4294967296"),
            ("Job=231", "Job=230"), ("source=75", "source=74"), ("target=75", "target=0"),
            ("exit=137", "exit=0"), ("owner=none", "owner=held"),
            ("Job=78", "Job=231"), ("procs=1", "procs=2"),
            ("exit=0", "exit=137"), ("Job=0", "Job=1"), ("procs=0", "procs=1"),
            ("rgb=ce343a", "rgb=113fd7"), ("source=113fd7", "source=ce343a"),
            ("pending rgb=ce343a", "pending rgb=113fd7"), ("rgb=eebe42", "rgb=ce343a"),
            ("source=11954a", "source=eebe42"), ("presents=1", "presents=2"),
            ("presents=2", "presents=1"), ("bytes=307200", "bytes=0"),
            ("bytes=614400", "bytes=614396"),
        ):
            with self.subTest(old=old, new=new):
                self.assertIn(old, SERVICE)
                bad = self.log.replace(SERVICE, SERVICE.replace(old, new, 1))
                with self.assertRaises(ValueError):
                    p2_service.verify(self.out, bad)

    def test_reject_misplaced_missing_repeated_and_swapped_records(self):
        lines = SERVICE.splitlines(keepends=True)
        for i in range(len(lines)):
            swapped = lines.copy()
            swapped[i - 1], swapped[i] = lines[i], lines[i - 1]
            for changed in (lines[:i] + lines[i + 1:], lines[:i + 1] + lines[i:], swapped):
                with self.subTest(index=i), self.assertRaises(ValueError):
                    p2_service.verify(self.out, self.log.replace(SERVICE, "".join(changed)))
        abort = loss_fixture.ABORT
        for bad in (self.log.replace(SERVICE + abort, abort + SERVICE), self.log.replace(abort, ""),
                    SERVICE + self.previous.log, self.previous.log + SERVICE, self.log + lines[0]):
            with self.assertRaises(ValueError):
                p2_service.verify(self.out, bad)

    def test_reject_one_wrong_pixel_in_each_frame(self):
        for stage in COLORS:
            self.shot(stage)
        for stage, x, y, color in (("sealed", 0, 0, "113fd7"), ("pending", 35, 293, "113fd7"),
                                   ("restarted", 239, 319, "11954a")):
            self.shot(stage, (x, y, color))
            with self.subTest(stage=stage), self.assertRaisesRegex(
                    ValueError, rf"{stage}.ppm: \({x},{y}\) got #{color} expected #{COLORS[stage]}"):
                p2_service.verify(self.out, self.log)
            self.shot(stage)

    def test_reject_resized_truncated_or_invalid_ppm(self):
        self.shot("sealed")
        path = self.shot("pending", w=538)
        with self.assertRaisesRegex(ValueError, "pending.ppm: got 538x411"):
            p2_service.verify(self.out, self.log)
        data = self.shot("pending").read_bytes()
        for bad in (data[:-1], data + b"\x00", b"P3" + data[2:],
                    b"P6\n239 320\n255\n" + b"\x00" * (239 * 320 * 3)):
            path.write_bytes(bad)
            with self.assertRaisesRegex(ValueError, "pending.ppm"):
                p2_service.verify(self.out, self.log)

    def test_missed_frame_cannot_be_recaptured_from_later_screen(self):
        self.base.serial.write_bytes(self.log.encode())
        shoot = Mock()
        with self.assertRaisesRegex(ValueError, "expected sealed"):
            pair.capture(self.base.serial, self.out, lambda: False, shoot, tag=p2_service.REPLAY.tag,
                         stages=p2_service.STAGES)
        shoot.assert_not_called()


if __name__ == "__main__":
    unittest.main()
