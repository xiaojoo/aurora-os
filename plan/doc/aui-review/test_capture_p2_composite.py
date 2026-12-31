"""Exercise P2 capture timing and verdicts without starting QEMU."""

import contextlib
import io
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import capture_p2_composite as probe
from audit_p2_composite import check_mutation


def lines(*records):
    return "".join(f"[info] 0x0012 aui-pair: {event} ready\r\n" for event in records)


class CaptureTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = Path(tmp.name)
        self.serial = self.out / "serial.log"
        self.aurora = Mock()
        for check in ("check_fb_pattern", "check_display_submit", "check_display_d4",
                      "check_auicalc_anchors"):
            getattr(self.aurora, check).return_value = []
        frames = []
        for i, event in enumerate(probe.FRAMES):
            focus = ["Some(2)"] * 4 + ["Some(1)", "Some(1)", "Some(2)", "None"]
            grab = "Some(1)" if i == 4 else "None"
            frames.append(f"aui-pair: {event} rects=1 focus={focus[i]} grab={grab} pixels=208000\n")
        self.start = "aui-pair: A=0xa00000001 B=0xb00000000 Job=306 service=300\n"
        other = "".join(f"[ktest] 0x1 next t_{i}\n[test] 0x2 t_{i} -> ok\n"
                        for i in range(188))
        self.log = (other + "[ktest] 0x11 next t_surface_map\n" + self.start
                    + "".join(frames) + "surface-map: 双缓冲清退 Job=0 服务=Some(0)\n"
                    "aui-pair: done Job=0 service=0\n"
                    "[test] 0x12 t_surface_map -> ok\n"
                    "ktests: total=189 passed=189 failed=0 table_invalid=false\n"
                    "[info] 0x30 verdict: PASS\n[exit] 0x31 qemu-exit=33\n")
        self.serial.write_bytes(self.log.encode())
        (self.out / "run-times.tsv").write_text(
            "UTC\tframebuffer,aui-pair\tPASS\t5.1\t0123456789ab\tqemu\n")
        (self.out / "run-001.sha256").write_text("0123456789ab" + "0" * 52 + "  aurora-kernel\n")
        (self.out / "image-info.txt").write_text(
            "variant=framebuffer,aui-pair\nelf_sha256=0123456789ab" + "0" * 52 + "\n")

    def test_waits_for_complete_line_and_captures_once(self):
        chunks = [lines(*probe.FRAMES[:i]) for i in range(1, 9)]
        chunks.insert(0, chunks[0][:-2])
        shots = []

        def stopped():
            if not chunks:
                return True
            self.serial.write_bytes(chunks.pop(0).encode())
            return False

        def shoot(path):
            self.assertEqual(len(chunks), 7 - len(shots))
            shots.append(path.name)
            return ""

        with contextlib.redirect_stdout(io.StringIO()):
            probe.capture(self.serial, self.out, stopped, shoot)
        self.assertEqual(shots, [stage + ".ppm" for stage in probe.STAGES])

    def test_no_snapshot_after_missed_wrong_or_early_frame(self):
        shoot = Mock()
        for events in [("frame=hold",), probe.FRAMES[:2], ("done",),
                       ("frame=overlap", "frame=overlap")]:
            self.serial.write_bytes(lines(*events).encode())
            with self.assertRaisesRegex(ValueError, "expected overlap"):
                probe.capture(self.serial, self.out, lambda: False, shoot)
        with self.assertRaisesRegex(ValueError, "exited before overlap"):
            probe.capture(self.serial, self.out, lambda: True, shoot)
        shoot.assert_not_called()
        self.serial.write_bytes(lines(probe.FRAMES[0]).encode())
        with self.assertRaisesRegex(ValueError, "overlap: rejected"):
            probe.capture(self.serial, self.out, lambda: False, lambda path: "rejected")

    def test_serial_and_runner_must_agree(self):
        with self.assertRaisesRegex(ValueError, "exited 1"):
            probe.check_run(self.out, 1, self.aurora)
        for bad in (self.log.replace("done", "pending"), self.log.replace("done", "frame=done"),
                    self.log.replace("rects=1 ", ""), self.log.replace("rects=1", "rects=0"),
                    self.log.replace("focus=Some(1)", "focus=Some(2)"),
                    self.log.replace("grab=Some(1)", "grab=None"),
                    self.log.replace("Job=0", "Job=1"), self.log.replace("passed=189", "passed=188"),
                    self.log.replace("33", "35"), self.log.replace("PASS", "FAIL"),
                    self.log + lines("done"), self.log + lines("frame=drag")):
            self.serial.write_bytes(bad.encode())
            with self.assertRaises(ValueError):
                probe.check_run(self.out, 0, self.aurora)
        self.serial.write_bytes(self.log.encode())
        table = self.out / "run-times.tsv"
        record = table.read_text()
        table.write_text(record * 2)
        with self.assertRaisesRegex(ValueError, "one runner record"):
            probe.check_run(self.out, 0, self.aurora)
        for token in ("PASS", "qemu", "0123456789ab", "aui-pair"):
            table.write_text(record.replace(token, "invalid"))
            with self.assertRaisesRegex(ValueError, "mismatch"):
                probe.check_run(self.out, 0, self.aurora)

        table.write_text(record)
        info = self.out / "image-info.txt"
        info.write_text(info.read_text().replace("0000", "0001"))
        with self.assertRaisesRegex(ValueError, "mismatch"):
            probe.check_run(self.out, 0, self.aurora)

    def test_existing_anchors_and_pair_pixels_are_independent(self):
        with patch.object(probe, "verify") as verify, contextlib.redirect_stdout(io.StringIO()):
            probe.check_run(self.out, 0, self.aurora)
            verify.assert_called_once_with(self.out)
            verify.side_effect = ValueError("wrong pixel")
            with self.assertRaisesRegex(ValueError, "wrong pixel"):
                probe.check_run(self.out, 0, self.aurora)
            for name in ("check_fb_pattern", "check_display_submit", "check_display_d4",
                         "check_auicalc_anchors"):
                check = getattr(self.aurora, name)
                check.return_value = [name]
                with self.assertRaisesRegex(ValueError, name):
                    probe.check_run(self.out, 0, self.aurora)
                check.return_value = []

    def test_reject_mixed_incomplete_or_duplicate_ktests_despite_pass(self):
        self.reject_before_images(
            self.log + "[FAIL] 0x32 t_cross_cpu_wait -> failed\n",
            self.log + "ktests: total=189 passed=188 failed=1 table_invalid=false\n",
            self.log + "[fatal] 0x32 another failure\n",
            self.log.replace("[test] 0x2 t_0 -> ok\n", ""),
            self.log.replace("t_0 ", "t_1 ").replace("t_0\n", "t_1\n"),
            self.log.replace("next t_0", "next t_1"),
            self.log.replace("[test] 0x2 t_0 -> ok", "[FAIL] 0x2 t_0 -> failed"),
        )

    def test_pair_needs_distinct_clients_and_balanced_pages_within_surface_map(self):
        done = "aui-pair: done Job=0 service=0\n"
        self.reject_before_images(
            self.log.replace(self.start, ""),
            self.log.replace(self.start, self.start * 2),
            self.start + self.log.replace(self.start, ""),
            self.log.replace("0xb00000000", "0xb00000001"),
            self.log.replace("Job=306", "Job=305"),
            self.log.replace("service=300", "service=299"),
            self.log.replace("服务=Some(0)", "服务=Some(1)"),
            self.log.replace(done, "") + done,
        )

    def reject_before_images(self, *logs):
        for i, bad in enumerate(logs):
            self.serial.write_bytes(bad.encode())
            with self.subTest(index=i), self.assertRaises(ValueError):
                probe.check_run(self.out, 0, self.aurora)
        self.aurora.ppm_read.assert_not_called()

    def test_consistent_failed_run_is_auditable_but_never_passes_capture(self):
        log = (self.log.replace("[test] 0x2 t_0 -> ok", "[FAIL] 0x2 t_0 -> failed")
               .replace("passed=189 failed=0", "passed=188 failed=1")
               .replace("PASS", "FAIL").replace("exit=33", "exit=35"))
        table = self.out / "run-times.tsv"
        table.write_text(table.read_text().replace("PASS", "FAIL"))
        self.serial.write_bytes(log.encode())
        self.assertEqual(probe.read_run(self.out)[3], {"t_0"})
        probe.check_pair(log)
        with self.assertRaisesRegex(ValueError, "failed ktests"):
            probe.check_run(self.out, 0, self.aurora)
        self.aurora.ppm_read.assert_not_called()

    def test_mutations_must_reach_expected_stage_and_restore_resources(self):
        resources = "(0, 0, 0, 20, 90000, 0, 0, 0, 0, 0)"
        pixel = "[fatal] 0x1 aui-pair: hold mismatch (20,20) got=0xce343a expected=0xeebe42\n"
        for name, stage, error in (("focus", "raise", "双窗切焦或置顶"),
                                   ("grab", "drag", "双窗拖动抓取或抬起"),
                                   ("stale", "hold", "双窗逐像素对账")):
            log = (self.log.partition(f"aui-pair: frame={stage}")[0]
                   + (pixel if name == "stale" else "")
                   + f'[fatal] 0x2 surface-map: 判据不成立 双客户 Err("{error}") '
                   + f"资源 {resources}→{resources}\n[FAIL] 0x3 t_surface_map -> failed\n")
            with self.subTest(name=name):
                self.assertIn(error, check_mutation(log, name))
                for bad in (log.replace(error, "绘图进程回收"),
                            log.replace("90000", "90001", 1),
                            log.replace("frame=overlap", "frame=update")):
                    with self.assertRaises(ValueError):
                        check_mutation(bad, name)
                if name == "stale":
                    for bad in (log.replace(pixel, ""), log.replace("(20,20)", "(20,21)")):
                        with self.assertRaises(ValueError):
                            check_mutation(bad, name)

    def test_new_build_and_no_reuse_or_overwrite(self):
        dest = self.out / "shots"
        previous = self.serial.read_bytes()
        with patch.dict(os.environ, AURORA_BUILD=str(self.out), AURORA_QEMU_QMP="1"), \
                patch.dict(sys.modules, aurora=self.aurora), patch.object(sys, "path", sys.path[:]), \
                patch.object(Path, "is_file", return_value=True), \
                patch.object(probe.subprocess, "Popen") as start, \
                patch.object(probe, "capture"), patch.object(probe, "check_run"), \
                patch.object(probe.shutil, "copyfile"):
            probe.run(dest)
            env = start.call_args.kwargs["env"]
            self.assertEqual(Path(env["AURORA_BUILD"]), self.out / "shots-build")
            self.assertGreater(int(env["AURORA_QEMU_QMP"]), 1)
            with self.assertRaises(FileExistsError):
                probe.run(dest)
            start.assert_called_once()
        self.assertEqual(self.serial.read_bytes(), previous)


if __name__ == "__main__":
    unittest.main()
