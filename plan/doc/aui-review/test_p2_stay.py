"""Independent serial, capture-order and pixel controls for the service-only restart."""

import contextlib
import io
import re
import unittest

import capture_p2_composite as pair
import p2_stay
import replay_p2_capture
import test_p2_composite as pixels
import test_p2_live as fixture


MAP = "[info] 0x1 surface_map: 段数=2 块数=5\n"
START = """[info] 0x2 aui-stay: start a=12884901888 b=12884901889 service=12884901890 Job=684 procs=3
[info] 0x3 aui-stay: frame=stay-live a=ce343a b=113fd7 presents=1 bytes=307200
[info] 0x4 aui-stay: frame=stay-pending a=ce343a b=113fd7 presents=1 bytes=307200
[info] 0x5 aui-stay: killed exit=137 owner=none Job=306 procs=2 pending=2
"""
RESTART = """[info] 0x6 aui-stay: restart a=12884901888 b=12884901889 service=17179869186 Job=684 procs=3
[info] 0x7 aui-stay: frame=stay-resume a=ce343a b=113fd7 presents=1 bytes=307200
[info] 0x8 aui-stay: rebound old=3 new=4 slots=0,0,0,0 stale=2
[info] 0x9 aui-stay: frame=stay-first a=11954a b=eebe42 presents=2 bytes=614400
[info] 0xa aui-stay: frame=stay-second a=113fd7 b=ce343a presents=3 bytes=921600
[info] 0xb aui-stay: frame=stay-reuse a=eebe42 b=11954a presents=4 bytes=1228800
[info] 0xc aui-stay: frame=stay-fourth a=405060 b=7090ab presents=5 bytes=1536000
[info] 0xd aui-stay: rejected a=confirm1,confirm2,release1,release2 b=confirm1,confirm2,release1,release2
[info] 0xe aui-stay: released exit=0 owner=none Job=306 procs=2
[info] 0xf aui-stay: done exit=0 owner=none Job=0 procs=0
"""
STAY = MAP * 9 + START + MAP * 5 + RESTART
FRAMES = {name.replace("duo-", "stay-"): colors for name, colors in fixture.FRAMES.items()}
FRAMES["stay-fourth"] = ("405060", "7090ab")


class StayTests(unittest.TestCase):
    def setUp(self):
        self.live = fixture.LiveTests()
        self.addCleanup(self.live.doCleanups)
        self.live.setUp()
        self.out = self.live.out
        # Additional mappings belong to the subsequent, unrelated replay.
        self.log = self.live.log.replace(fixture.DUO, fixture.DUO + STAY + MAP * 12)

    def shots(self):
        images = pixels.CompositeTests()
        images.directory = self.out
        for stage, (a, b) in FRAMES.items():
            images.shot(stage, (0, 0, a), (80, 80, b))

    def test_43_frames_and_device_checks(self):
        self.live.screenshots()
        self.shots()
        base = self.live.base
        base.serial.write_bytes(self.log.replace("\n", "\r\n").encode())
        with contextlib.redirect_stdout(io.StringIO()) as report:
            pair.verify_run(self.out, base.aurora, prelude=p2_stay.PRELUDES)
        self.assertEqual(report.getvalue().count("76800 pixels OK"), 18)
        self.assertEqual(report.getvalue().count("208000 pixels OK"), 25)
        for method in ("check_fb_pattern", "check_display_submit", "check_display_d4",
                       "check_auicalc_anchors"):
            getattr(base.aurora, method).assert_called_once()

    def test_capture_order_and_incomplete_crlf(self):
        # The original eight-frame fixture omits the serial header.
        log = re.sub("^aui-pair:", "[info] 0x1 aui-pair:", self.log, flags=re.M)
        stream = log.replace("\n", "\r\n").encode()
        shots = replay_p2_capture.replay(stream, p2_stay.PRELUDES, self.out)
        self.assertEqual(len(shots), 43)
        self.assertEqual(shots[10:19], ["duo-reuse", *FRAMES, "grabbed"])

    def test_original_clients_and_strictly_newer_service(self):
        for old, new in (
            ("12884901888", "17179869184"), ("12884901889", "17179869185"),
            ("12884901889", "12884901891"), ("12884901889", "12884901888"),
            ("17179869186", "17179869187"), ("17179869186", "12884901890"),
            ("17179869186", "8589934594"), ("17179869186", "18446744073709551618"),
        ):
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                p2_stay._check_stay(self.log.replace(RESTART, RESTART.replace(old, new)))

    def test_resources_rebind_tickets_and_presentation(self):
        for old, new in (
            ("exit=137", "exit=0"), ("Job=684", "Job=306"), ("pending=2", "pending=1"),
            ("procs=3", "procs=2"), ("owner=none", "owner=held"),
            ("old=3", "old=2"), ("new=4", "new=5"), ("slots=0,0,0,0", "slots=0,0,0,2"),
            ("stale=2", "stale=1"), ("a=confirm1,confirm2,", "a=confirm1,"),
            ("release1,release2\n", "release1\n"), ("Job=306 procs=2\n", "Job=153 procs=1\n"),
            ("Job=0", "Job=306"), ("stay-resume a=ce343a", "stay-resume a=eebe42"),
            ("b=7090ab", "b=11954a"), ("presents=5", "presents=4"), ("1536000", "1228800"),
        ):
            self.assertIn(old, STAY)
            with self.subTest(old=old), self.assertRaises(ValueError):
                p2_stay._check_stay(self.log.replace(STAY, STAY.replace(old, new, 1)))

    def test_missing_extra_or_misplaced_mappings_and_events(self):
        for a, b in ((8, 5), (9, 6), (10, 4), (9, 9)):
            with self.subTest(counts=(a, b)), self.assertRaisesRegex(ValueError, "mappings"):
                p2_stay._check_stay(self.log.replace(STAY, MAP * a + START + MAP * b + RESTART))
        for replacement in (STAY.replace("块数=5", "块数=4", 1),
                            STAY.replace(MAP + START, START + MAP),
                            STAY.replace("[info] 0x1 ", "", 1)):
            with self.assertRaises(ValueError):
                p2_stay._check_stay(self.log.replace(STAY, replacement))
        for line in (START + RESTART).splitlines(keepends=True):
            for replacement in ("", line * 2):
                with self.subTest(line=line, count=bool(replacement)), self.assertRaises(ValueError):
                    p2_stay._check_stay(self.log.replace(line, replacement))
        with self.assertRaises(ValueError):
            p2_stay._check_stay(self.log.replace(STAY, "") + STAY)

    def test_every_scanout_and_both_repainted_slots(self):
        self.shots()
        for stage, (x, y) in zip(FRAMES, ((0, 0), (79, 80), (80, 80), (101, 127),
                                         (181, 207), (212, 207), (239, 319)), strict=True):
            path = self.out / f"{stage}.ppm"
            data = path.read_bytes()
            pixel = len(data) - 537 * 411 * 3 + 3 * (537 * y + x)
            path.write_bytes(data[:pixel] + b"\x00\x12\x34" + data[pixel+3:])
            with self.subTest(stage=stage), self.assertRaisesRegex(
                    ValueError, rf"{stage}.ppm: \({x},{y}\) got #001234"):
                p2_stay.verify(self.out, self.log)
            path.write_bytes(data)
        (self.out / "stay-fourth.ppm").unlink()
        with self.assertRaisesRegex(FileNotFoundError, "stay-fourth.ppm"):
            p2_stay.verify(self.out, self.log)


if __name__ == "__main__":
    unittest.main()
