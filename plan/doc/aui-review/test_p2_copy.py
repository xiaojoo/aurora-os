"""Controls for QMP scanout while the client rewrites the service's source."""

import contextlib
import io
import unittest
from unittest.mock import Mock

import capture_p2_composite as pair
import p2_copy
import test_p2_loss as loss_fixture
import test_p2_service as service_fixture


COPY = """[info] 0x10 aui-copy: start Job=231 source=75 target=75
[info] 0x11 aui-copy: frame=copy-base rgb=ce343a source=ce343a presents=1 bytes=307200
[info] 0x12 aui-copy: reject split=65536 first=113fd7 last=eebe42
[info] 0x13 aui-copy: frame=copy-hold rgb=ce343a source=eebe42 presents=1 bytes=307200
[info] 0x14 aui-copy: reject split=1 first=eebe42 last=11954a
[info] 0x15 aui-copy: frame=copy-edge rgb=ce343a source=11954a presents=1 bytes=307200
[info] 0x16 aui-copy: frame=copy-retry rgb=11954a source=11954a presents=2 bytes=614400
[info] 0x17 aui-copy: done exit=0 owner=none Job=0 procs=0
"""
COLORS = {"copy-base": "ce343a", "copy-hold": "ce343a", "copy-edge": "ce343a", "copy-retry": "11954a"}


class CopyTests(unittest.TestCase):
    def setUp(self):
        self.previous = service_fixture.ServiceTests()
        self.addCleanup(self.previous.doCleanups)
        self.previous.setUp()
        self.base = self.previous.base
        self.out = self.base.out
        self.log = self.previous.log.replace(loss_fixture.ABORT, COPY + loss_fixture.ABORT)

    def shot(self, stage, *, edit=None, split=None, w=537):
        rgb = bytes.fromhex(COLORS[stage]) * 76800
        if split:
            count, first, last = split
            rgb = bytes.fromhex(first) * count + bytes.fromhex(last) * (76800 - count)
        target = bytearray(rgb)
        if edit:
            pos, color = edit
            target[pos * 3:pos * 3 + 3] = bytes.fromhex(color)
        border = b"\x0a\x20\x23" * (w - 240)
        data = b"".join(target[i:i+720] + border for i in range(0, len(target), 720))
        path = self.out / f"{stage}.ppm"
        path.write_bytes(f"P6\n# QEMU\n{w} 411\n255\n".encode() + data + b"\xff" * (3 * w * 91))
        return path

    def screenshots(self):
        self.previous.previous.screenshots()
        for stage in service_fixture.COLORS:
            self.previous.shot(stage)
        for stage in COLORS:
            self.shot(stage)

    def test_verify_all_32_frames_and_device_checks(self):
        self.screenshots()
        self.base.serial.write_bytes(self.log.replace("\n", "\r\n").encode())
        with contextlib.redirect_stdout(io.StringIO()) as report:
            pair.verify_run(self.out, self.base.aurora, prelude=p2_copy.PRELUDES)
        self.assertEqual(report.getvalue().count("76800 pixels OK"), 7)
        self.assertEqual(report.getvalue().count("208000 pixels OK"), 25)
        for check in ("check_fb_pattern", "check_display_submit", "check_display_d4",
                      "check_auicalc_anchors"):
            getattr(self.base.aurora, check).assert_called_once()
        for stage in ("pending", *COLORS, "grabbed", "empty", "denied", "drag"):
            path = self.out / f"{stage}.ppm"
            saved = path.read_bytes()
            path.unlink()
            with self.subTest(stage=stage), self.assertRaisesRegex(FileNotFoundError, path.name):
                pair.verify_run(self.out, self.base.aurora, prelude=p2_copy.PRELUDES)
            path.write_bytes(saved)

    def test_require_rejections_at_both_splits_and_one_successful_retry(self):
        for old, new in (
            ("Job=231", "Job=232"), ("source=75", "source=74"), ("target=75", "target=74"),
            ("split=65536", "split=65535"), ("first=113fd7", "first=eebe42"),
            ("last=eebe42", "last=113fd7"), ("split=1", "split=0"), ("first=eebe42", "first=11954a"),
            ("last=11954a", "last=eebe42"), ("reject", "accept"), ("source=ce343a", "source=113fd7"),
            ("copy-hold rgb=ce343a", "copy-hold rgb=113fd7"), ("source=eebe42", "source=ce343a"),
            ("copy-edge rgb=ce343a", "copy-edge rgb=11954a"), ("source=11954a", "source=eebe42"),
            ("presents=1", "presents=2"), ("bytes=307200", "bytes=614400"),
            ("rgb=11954a", "rgb=ce343a"), ("presents=2", "presents=1"), ("bytes=614400", "bytes=614396"),
            ("exit=0", "exit=137"), ("owner=none", "owner=held"), ("Job=0", "Job=78"), ("procs=0", "procs=1"),
        ):
            with self.subTest(old=old, new=new):
                self.assertIn(old, COPY)
                bad = self.log.replace(COPY, COPY.replace(old, new, 1))
                with self.assertRaises(ValueError):
                    p2_copy.verify(self.out, bad)

    def test_reject_swapped_missing_repeated_and_out_of_scope_records(self):
        lines = COPY.splitlines(keepends=True)
        for i in range(len(lines)):
            swapped = lines.copy()
            swapped[i - 1], swapped[i] = lines[i], lines[i - 1]
            for changed in (lines[:i] + lines[i+1:], lines[:i+1] + lines[i:], swapped):
                with self.subTest(index=i), self.assertRaises(ValueError):
                    p2_copy.verify(self.out, self.log.replace(COPY, "".join(changed)))
        service, abort = service_fixture.SERVICE, loss_fixture.ABORT
        for bad in (self.log.replace(service + COPY, COPY + service),
                    self.log.replace(COPY + abort, abort + COPY), self.log.replace(abort, ""),
                    self.log.replace(service, ""), COPY + self.previous.log, self.log + lines[0]):
            with self.assertRaises(ValueError):
                p2_copy.verify(self.out, bad)

    def test_reject_actual_splices_and_single_pixels_on_either_side(self):
        for stage in COLORS:
            self.shot(stage)
        for stage, count, first, last in (("copy-hold", 65536, "113fd7", "eebe42"),
                                          ("copy-edge", 1, "eebe42", "11954a")):
            self.shot(stage, split=(count, first, last))
            with self.subTest(stage=stage), self.assertRaisesRegex(
                    ValueError, rf"{stage}.ppm: \(0,0\) got #{first} expected #ce343a"):
                p2_copy.verify(self.out, self.log)
            self.shot(stage)
        for stage, pos, color in (
            ("copy-base", 0, "113fd7"), ("copy-hold", 65535, "113fd7"),
            ("copy-hold", 65536, "eebe42"), ("copy-edge", 0, "eebe42"),
            ("copy-edge", 1, "11954a"), ("copy-retry", 76799, "ce343a"),
        ):
            self.shot(stage, edit=(pos, color))
            y, x = divmod(pos, 240)
            with self.subTest(stage=stage, pos=pos), self.assertRaisesRegex(
                    ValueError, rf"{stage}.ppm: \({x},{y}\) got #{color} expected #{COLORS[stage]}"):
                p2_copy.verify(self.out, self.log)
            self.shot(stage)

    def test_reject_bad_screen_and_partial_reference(self):
        self.shot("copy-base")
        path = self.shot("copy-hold", w=538)
        with self.assertRaisesRegex(ValueError, "copy-hold.ppm: got 538x411"):
            p2_copy.verify(self.out, self.log)
        data = self.shot("copy-hold").read_bytes()
        row = bytes.fromhex("ce343a") * 240
        for rows in ([row] * 319, [row] * 321, [row[:-3]] * 320):
            with self.assertRaises(ValueError):
                p2_copy.check_frame(path, iter(rows))
        for bad in (data[:-1], data + b"\x00", b"P3" + data[2:],
                    b"P6\n239 320\n255\n" + b"\x00" * (239 * 320 * 3)):
            path.write_bytes(bad)
            with self.assertRaisesRegex(ValueError, "copy-hold.ppm"):
                p2_copy.verify(self.out, self.log)

    def test_cannot_capture_after_copy_stage_has_passed(self):
        self.base.serial.write_bytes(self.log.encode())
        shoot = Mock()
        with self.assertRaisesRegex(ValueError, "expected copy-base"):
            pair.capture(self.base.serial, self.out, lambda: False, shoot, tag=p2_copy.REPLAY.tag,
                         stages=p2_copy.STAGES)
        shoot.assert_not_called()


if __name__ == "__main__":
    unittest.main()
