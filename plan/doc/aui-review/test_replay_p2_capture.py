"""Small fixtures for archived capture replay. No QEMU or archived disks needed."""

import contextlib
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import call, patch

import capture_p2_composite as pair
import p2_live
import p2_service
import p2_stay
import p2_write
import replay_p2_capture as replay
from test_p2_live import SINGLE
from test_p2_stay import STAY


class ReplayTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.run = Path(tmp.name)
        self.data = "".join(f"[info] 0x1 aui-pair: frame={s} ready\n" for s in pair.STAGES).encode()
        (self.run / "serial.log").write_bytes(self.data)
        for stage in pair.STAGES:
            (self.run / f"{stage}.ppm").touch()
        (self.run / "qmp-shot.ppm").touch()

    def test_old_and_interleaved_service_events(self):
        self.assertEqual(pair.events(SINGLE, p2_service.REPLAY.tag),
                         ("frame=sealed", "frame=pending", "frame=restarted", "done"))
        self.assertEqual(pair.events(SINGLE, p2_live.SERVICE.tag),
                         ("frame=sealed", "frame=split64", "frame=split1",
                          "frame=pending", "frame=restarted", "done"))

    def test_waits_for_lf_after_cr_in_old_and_interleaved_streams(self):
        for parts, prefix, stages in (
            ((), b"", []),
            ((p2_live.SERVICE,), SINGLE.encode(), ["sealed", "split64", "split1", "pending", "restarted"]),
        ):
            with self.subTest(prelude=stages), tempfile.TemporaryDirectory() as tmp:
                stream = (prefix + self.data).replace(b"\n", b"\r\n")
                self.assertEqual(replay.replay(stream, parts, Path(tmp)), stages + list(pair.STAGES))

    def test_controls_use_only_temporary_files(self):
        with contextlib.redirect_stdout(io.StringIO()) as report:
            replay.check_run(self.run, 8, ())
        self.assertIn("missing/swapped rejected at overlap", report.getvalue())
        self.assertEqual((self.run / "serial.log").read_bytes(), self.data)
        (self.run / "drag.ppm").unlink()
        with self.assertRaisesRegex(ValueError, "PPM inventory"):
            replay.check_run(self.run, 8, ())

    def test_independent_opt_ins_preserve_the_six_historical_runs(self):
        original = [call(self.run / name, count, parts) for name, count, parts in replay.RUNS]
        self.assertEqual(len(original), 6)
        runs = ("shots-1", "restored", "shots-2")
        stay = [call(self.run / "stay-MQzgJbUl" / name, 43, p2_stay.PRELUDES,
                     control="stay-resume") for name in runs]
        write = [call(self.run / "write-GVg5rl6l" / name, 49, p2_write.PRELUDES,
                      control="hold-compare") for name in runs]
        for flags, extra in (([], []), (["--stay"], stay), (["--write"], write),
                             (["--stay", "--write"], stay + write)):
            with self.subTest(flags=flags), patch.object(replay, "check_run") as check:
                replay.main([str(self.run), *flags])
                self.assertEqual(check.call_args_list, original + extra)

    def test_stay_controls_break_the_resume_before_the_first_new_frame(self):
        self.check_transition((p2_live.SERVICE, p2_stay.REPLAY), SINGLE + STAY,
                              20, "stay-resume", "stay-first")

    def test_write_controls_break_the_hold_before_recovery(self):
        stages = ("hold-compare", "recover-compare", "hold-a", "recover-a", "hold-b", "recover-b")
        writes = "".join(f"[info] 0x2 aui-write: frame={stage} ready\n" for stage in stages)
        self.check_transition((p2_stay.REPLAY, p2_write.REPLAY), STAY + writes,
                              21, "hold-compare", "recover-compare")

    def check_transition(self, parts, prefix, count, control, successor):
        data = prefix.encode() + self.data
        (self.run / "serial.log").write_bytes(data)
        for part in parts:
            for stage in part.stages:
                (self.run / f"{stage}.ppm").touch()
        with patch.object(replay, "replay", wraps=replay.replay) as run, \
                contextlib.redirect_stdout(io.StringIO()) as report:
            replay.check_run(self.run, count, parts, control=control)
        lf, crlf, missing, swapped = [item.args[0] for item in run.call_args_list]
        self.assertEqual(lf, data)
        self.assertEqual(crlf, data.replace(b"\n", b"\r\n"))
        anchor = f"frame={control} ".encode()
        self.assertNotIn(anchor, missing)
        self.assertLess(swapped.index(f"frame={successor} ".encode()), swapped.index(anchor))
        self.assertIn(f"missing/swapped rejected at {control}", report.getvalue())
        self.assertEqual((self.run / "serial.log").read_bytes(), data)

    def test_early_shot_and_unrelated_capture_error_are_failures(self):
        with patch.object(pair, "events", lambda log, tag: ("frame=overlap",)):
            with self.assertRaisesRegex(ValueError, "unexpected screenshot overlap"):
                replay.check_run(self.run, 8, ())
        with patch.object(replay, "replay", side_effect=[list(pair.STAGES), ValueError("elsewhere")]):
            with self.assertRaisesRegex(ValueError, "elsewhere"):
                replay.check_run(self.run, 8, ())

    def test_rejects_changed_count_and_silent_acceptance(self):
        with self.assertRaisesRegex(ValueError, "expected 9 frame anchors"):
            replay.check_run(self.run, 9, ())
        with patch.object(replay, "replay", return_value=list(pair.STAGES)):
            for stage in ("stay-resume", pair.STAGES[-1]):
                with self.subTest(stage=stage), self.assertRaisesRegex(ValueError, "missing control frame"):
                    replay.check_run(self.run, 8, (), control=stage)
            with self.assertRaisesRegex(ValueError, "accepted missing frame"):
                replay.check_run(self.run, 8, ())


if __name__ == "__main__":
    unittest.main()
