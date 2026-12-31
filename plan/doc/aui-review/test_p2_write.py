"""Independent scanout, serial and capture controls for writes during verification."""

import contextlib
import io
import re
import unittest

import capture_p2_composite as pair
import p2_write
import replay_p2_capture as replay
import test_p2_stay as fixture


WRITE = fixture.MAP * 5 + """[info] 0x2 aui-write: start a=12884901888 b=12884901889 service=12884901890 Job=388 procs=3
[info] 0x3 aui-write: busy a=3,3 rejected=1 presents=1 bytes=307200
[info] 0x4 aui-write: compare cut=38400 a=4,6,8,10 matched=1 rejected=1
[info] 0x5 aui-write: frame=hold-compare a=ce343a b=000000 presents=1 bytes=307200
[info] 0x6 aui-write: frame=recover-compare a=eebe42 b=000000 presents=2 bytes=614400
[info] 0x7 aui-write: split-a cut=38400 a=12,14 b=2,2 rejected=1
[info] 0x8 aui-write: frame=hold-a a=ce343a b=113fd7 presents=3 bytes=921600
[info] 0x9 aui-write: frame=recover-a a=eebe42 b=113fd7 presents=4 bytes=1228800
[info] 0xa aui-write: split-b cut=19200 a=14,14 b=2,4 rejected=1
[info] 0xb aui-write: frame=hold-b a=eebe42 b=113fd7 presents=4 bytes=1228800
[info] 0xc aui-write: frame=recover-b a=eebe42 b=11954a presents=5 bytes=1536000
[info] 0xd aui-write: released exit=0 owner=none Job=158 procs=2
[info] 0xe aui-write: done exit=0 owner=none Job=0 procs=0
"""


# A occupies the full viewport. The clipped portion of B covers its lower right.
FRAMES = {
    "hold-compare": ("ce343a", None),
    "recover-compare": ("eebe42", None),
    "hold-a": ("ce343a", "113fd7"),
    "recover-a": ("eebe42", "113fd7"),
    "hold-b": ("eebe42", "113fd7"),
    "recover-b": ("eebe42", "11954a"),
}


class WriteTests(unittest.TestCase):
    def setUp(self):
        self.stay = fixture.StayTests()
        self.addCleanup(self.stay.doCleanups)
        self.stay.setUp()
        self.out = self.stay.out
        self.log = self.stay.log.replace(fixture.STAY, fixture.STAY + WRITE)

    def shot(self, stage, a, b, *, width=537, height=411):
        body = bytearray(b"\x11\x22\x33" * width * height)
        for left, top, color in ((0, 0, a), (80, 80, b)):
            if color:
                row = bytes.fromhex(color) * (240 - left)
                for y in range(top, 320):
                    start = (y * width + left) * 3
                    body[start:start + len(row)] = row
        path = self.out / f"{stage}.ppm"
        path.write_bytes(f"P6\n# QEMU\n{width} {height}\n255\n".encode() + body)
        return path

    def shots(self):
        for stage, colors in FRAMES.items():
            self.shot(stage, *colors)

    def test_49_frames_and_device_checks(self):
        self.stay.live.screenshots()
        self.stay.shots()
        self.shots()
        base = self.stay.live.base
        base.serial.write_bytes(self.log.replace("\n", "\r\n").encode())
        with contextlib.redirect_stdout(io.StringIO()) as report:
            pair.verify_run(self.out, base.aurora, prelude=p2_write.PRELUDES)
        self.assertEqual(report.getvalue().count("76800 pixels OK"), 24)
        self.assertEqual(report.getvalue().count("208000 pixels OK"), 25)
        for method in ("check_fb_pattern", "check_display_submit", "check_display_d4",
                       "check_auicalc_anchors"):
            getattr(base.aurora, method).assert_called_once()

    def test_capture_order_and_incomplete_crlf(self):
        log = re.sub("^aui-pair:", "[info] 0x1 aui-pair:", self.log, flags=re.M)
        stream = log.replace("\n", "\r\n").encode()
        shots = replay.replay(stream, p2_write.PRELUDES, self.out)
        self.assertEqual(len(shots), 49)
        self.assertEqual(shots[17:25], ["stay-fourth", *FRAMES, "grabbed"])

    def test_identities_generations_rejections_and_cleanup(self):
        valid = WRITE.replace("12884901890", "17179869192")
        p2_write._check_write(self.log.replace(WRITE, valid).replace("\n", "\r\n"))
        for old, new in (
            ("12884901888", "0"), ("12884901889", "17179869184"),
            ("12884901890", "18446744073709551618"), ("12884901890", "12884934656"),
            ("Job=388", "Job=387"), ("procs=3", "procs=2"), ("a=3,3", "a=2,2"),
            ("busy a=3,3 rejected=1", "busy a=3,3 rejected=0"),
            ("compare cut=38400", "compare cut=1"), ("a=4,6,8,10", "a=4,6,6,8"),
            ("matched=1", "matched=0"), ("matched=1 rejected=1", "matched=1 rejected=0"),
            ("a=12,14", "a=12,12"), ("b=2,2", "b=2,4"), ("split-b cut=19200", "split-b cut=38400"),
            ("a=14,14", "a=14,16"), ("b=2,4", "b=2,2"),
            ("b=2,2 rejected=1", "b=2,2 rejected=0"), ("b=2,4 rejected=1", "b=2,4 rejected=0"),
            ("hold-compare a=ce343a", "hold-compare a=eebe42"), ("b=000000", "b=113fd7"),
            ("hold-a a=ce343a", "hold-a a=eebe42"), ("hold-b a=eebe42 b=113fd7", "hold-b a=eebe42 b=11954a"),
            ("presents=3", "presents=4"), ("bytes=1228800", "bytes=921600"), ("presents=5", "presents=4"),
            ("Job=158", "Job=157"), ("exit=0", "exit=137"), ("owner=none", "owner=held"),
            ("Job=0", "Job=158"), ("procs=0", "procs=2"),
        ):
            self.assertIn(old, WRITE)
            with self.subTest(old=old), self.assertRaises(ValueError):
                p2_write._check_write(self.log.replace(WRITE, WRITE.replace(old, new, 1)))

    def test_exact_mapping_count_and_serial_order(self):
        for line in WRITE.splitlines(keepends=True):
            for replacement in ("", line * 2):
                with self.subTest(line=line, count=bool(replacement)), self.assertRaises(ValueError):
                    p2_write._check_write(self.log.replace(WRITE, WRITE.replace(line, replacement, 1)))
        lines = WRITE.splitlines(keepends=True)
        for i in range(4, len(lines) - 1):
            swapped = lines[:i] + [lines[i + 1], lines[i]] + lines[i + 2:]
            with self.subTest(index=i), self.assertRaises(ValueError):
                p2_write._check_write(self.log.replace(WRITE, "".join(swapped)))
        for replacement in (WRITE.replace("块数=5", "块数=4", 1),
                            WRITE.replace("[info] 0x1 ", "", 1), WRITE.replace("[info] 0x2 ", "", 1)):
            with self.assertRaises(ValueError):
                p2_write._check_write(self.log.replace(WRITE, replacement))
        with self.assertRaises(ValueError):
            p2_write._check_write(self.stay.log + WRITE)

    def test_every_new_frame_and_overlap_edges(self):
        self.shots()
        report = p2_write.verify_write_pixels(self.out)
        self.assertEqual([line.split()[0] for line in report.splitlines()], list(FRAMES))
        for stage, points in {
            "hold-compare": [(0, 0), (239, 319)],
            "recover-compare": [(101, 127)],
            "hold-a": [(80, 79), (80, 80)],
            "recover-a": [(79, 80), (181, 207)],
            "hold-b": [(80, 80), (239, 319)],
            "recover-b": [(79, 319), (80, 319), (212, 207)],
        }.items():
            path = self.out / f"{stage}.ppm"
            raw = path.read_bytes()
            for x, y in points:
                i = len(raw) - 537 * 411 * 3 + 3 * (537 * y + x)
                path.write_bytes(raw[:i] + b"\x00\x12\x34" + raw[i + 3:])
                with self.subTest(stage=stage, x=x, y=y), self.assertRaisesRegex(
                        ValueError, rf"{stage}.ppm: \({x},{y}\) got #001234"):
                    p2_write.verify_write_pixels(self.out)
            path.write_bytes(raw)

    def test_mixed_recovery_and_premature_replacement(self):
        self.shots()
        for suffix in ("compare", "a", "b"):
            hold = self.out / f"hold-{suffix}.ppm"
            recovery = self.out / f"recover-{suffix}.ppm"
            before, after = hold.read_bytes(), recovery.read_bytes()
            for path, wrong in ((hold, after), (recovery, before),
                                (recovery, after[:len(after) // 2] + before[len(before) // 2:])):
                path.write_bytes(wrong)
                with self.subTest(stage=path.stem), self.assertRaisesRegex(ValueError, path.name):
                    p2_write.verify_write_pixels(self.out)
                path.write_bytes(before if path == hold else after)

    def test_wrong_size_or_missing_recovery(self):
        self.shots()
        path = self.shot("recover-b", *FRAMES["recover-b"], width=538)
        with self.assertRaisesRegex(ValueError, "538x411, expected 537x411"):
            p2_write.verify_write_pixels(self.out)
        path.unlink()
        with self.assertRaisesRegex(FileNotFoundError, "recover-b.ppm"):
            p2_write.verify_write_pixels(self.out)

    def test_hold_b_preserves_the_entire_previous_scanout(self):
        self.shots()
        # Outside the 240x320 composition, no layer owns the last pixel.
        path = self.out / "hold-b.ppm"
        path.write_bytes(path.read_bytes()[:-3] + b"\x01\x02\x03")
        with self.assertRaisesRegex(ValueError, "hold-b.*recover-a"):
            p2_write.verify_write_pixels(self.out)


if __name__ == "__main__":
    unittest.main()
