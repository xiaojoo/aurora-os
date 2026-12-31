"""Exercise the archive checks without relying on WSL or an existing capture."""

import hashlib
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, call, patch
import zipfile

import audit_p2_service as audit
from test_p2_service import SERVICE


CASES = {
    "rights": (0, "窗口服务输出授权"),
    "snapshot": (1, "窗口服务快照被改写"),
    "pending": (2, "窗口服务提交次数或字节"),
    "reap": (3, "窗口服务异常退出未归还显示权"),
    "stale": (4, "旧任务清退误伤新服务"),
}
COUNTS = "(0, 0, 0, 20, 92625, 0, 0, 0, 0, 0)"
MAP = "[info] 0x4 surface_map: 段数=2 块数=5\n"
SETUP = "[info] 0x3 surface-map: 满屏 63 块 rc=-6 归还=true\n" + MAP * 3
REFERENCE = SETUP + SERVICE.replace("[info] 0x5", MAP * 2 + "[info] 0x5")
RULER = ("[info] 0x7 ktests: total=189 passed=188 failed=1 table_invalid=false\n"
         "[info] 0x8 p2 ruler: 1次min=107637 4次min=197602 比值x100=183 能分辨=false\n"
         "[fatal] 0x9 p2: 这把尺子分辨不出 1 次与 4 次，上面的数字不能当基线用\n")


def failure(name, extra=0):
    count, reason = CASES[name]
    prefix = "".join(SERVICE.splitlines(keepends=True)[:count + extra])
    return ("[ktest] 0x1 next t_surface_map\n" + SETUP + prefix + (MAP * 2 if name == "stale" else "")
            + f'[fatal] 0x2 surface-map: 判据不成立 双客户 Err("{reason}") 资源 {COUNTS}→{COUNTS}\n'
            + "[FAIL] 0x3 t_surface_map -> failed\n")


class ControlTests(unittest.TestCase):
    def test_invariant_reason_boundaries_and_resources(self):
        for name, (count, reason) in CASES.items():
            log = failure(name)
            self.assertEqual(audit.check_control(log, name, REFERENCE), reason)
            edits = [failure(name, 1), log.replace(reason, "另一个错误"),
                     log.replace("92625", "92626", 1), log.replace("next t_surface_map", "next t_x"),
                     log + "[fatal] 0x4 extra\n", log + "[info] 0x5 aui-abort: done\n",
                     log.replace(SETUP, ""), log.replace(MAP, "", 1), log.replace("[fatal]", MAP + "[fatal]"),
                     log.replace("[info] 0x4 ", "", 1),
                     log.replace(COUNTS, "(0, 0)"), log.replace("[FAIL]", "[test]"),
                     log.replace("[FAIL]", "[info] 0x3 surface-map: 双缓冲 连接=1\n[FAIL]"),
                     log.replace("[fatal]", "[ktest] 0x5 next t_x\n[fatal]")]
            if count:
                edits += [failure(name, -1), log.replace("Job=231", "Job=230"),
                          log.replace("[info] 0x1 ", "", 1)]
            for bad in edits:
                with self.subTest(name=name), self.assertRaises(ValueError):
                    audit.check_control(bad, name, REFERENCE)

    def test_contaminated_capture_is_never_a_clean_control(self):
        with self.assertRaises(ValueError):
            audit.check_control(failure("reap") + RULER, "reap", REFERENCE)
        with self.assertRaises(ValueError):
            audit.check_control(failure("pending") + RULER, "pending", REFERENCE)


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.disks = self.root / "images"
        names = ["t_surface_map"] + [f"t_{i}" for i in range(188)]
        registry = "\n".join(["aurora-kernel: 注册用例 189 条", *names])
        self.data = {}
        self.disks_by_run = {}
        for i, name in enumerate(("before", "pilot", "shots-1", *CASES, "restored", "shots-2", "reap-repeat")):
            case = name.removesuffix("-repeat")
            path = self.root / "negative" / name if case in CASES else self.root / name
            path.mkdir(parents=True)
            (path / "run-times.tsv").write_text(f"2026-12-31T00:00:{i:02d}Z\tdata\n")
            payload = ("restored" if name == "shots-2" else case).encode()
            sha = hashlib.sha256(payload).hexdigest()
            if case in CASES:
                disk = self.disks / "negative" / name
                disk.mkdir(parents=True)
                (disk / f"crash-{sha[:12]}.elf").write_bytes(payload)
                log = failure(case) + (RULER if name == "reap" else "")
                for file in ("run-001.log", f"crash-{sha[:12]}.log"):
                    (path / file).write_bytes(log.encode())
            else:
                disk = self.disks / f"{name}-build"
                disk.mkdir(parents=True)
                (self.root / f"{name}-ktests.log").write_text(registry, encoding="utf-8")
                log = "" if name == "before" else REFERENCE
            (disk / "aurora.img").write_bytes(payload)
            self.disks_by_run[name] = disk / "aurora.img"
            self.data[name] = [log, sha, set(names), {"t_surface_map"} if case in CASES else set()]
        fb = self.root / "framebuffer"
        fb.mkdir()
        self.fb_sha = hashlib.sha256(b"framebuffer").hexdigest()
        self.disks_by_run["framebuffer"] = self.disks / "gates/build/aurora.img"
        self.disks_by_run["framebuffer"].parent.mkdir(parents=True)
        self.disks_by_run["framebuffer"].write_bytes(b"framebuffer")
        (self.root / "framebuffer-ktests.log").write_text(registry, encoding="utf-8")
        (fb / "run-times.tsv").write_bytes(b"one row\n")
        (fb / "image-info.txt").write_text(f"variant=framebuffer\nelf_sha256={self.fb_sha}\n")
        for file in ("run-001.log", "serial.log"):
            (fb / file).write_bytes(b"ordinary\n")
        self.enterContext(patch.object(audit.check_p2_release, "check_run", return_value=(self.fb_sha, set(names))))
        self.enterContext(patch.object(audit.pair, "read_run", side_effect=lambda p: self.data[p.name]))
        self.enterContext(patch.object(audit.pair, "check_pair"))
        self.enterContext(patch.object(audit.pair, "check_images"))
        self.enterContext(patch.object(audit.p2_service, "PRELUDES", ()))
        self.enterContext(patch.object(audit.p2_retry, "PRELUDES", ()))

    def check(self, *, compressed=False):
        with patch.object(audit, "check_disk") as check_disk:
            report = audit.audit(self.root, Mock(), None if compressed else self.disks)
            if not compressed:
                expected = [call(self.disks_by_run[name], data[1]) for name, data in self.data.items()]
                expected.append(call(self.disks_by_run["framebuffer"], self.fb_sha))
                self.assertEqual(check_disk.call_args_list, expected)
            return report

    def test_unique_controls_and_restoration(self):
        report = self.check()
        self.assertEqual(sum("FAIL(35)" in s and "EXCLUDED" not in s for s in report.splitlines()), 5)
        self.assertIn("EXCLUDED", report)
        original = self.data["restored"][1]
        self.data["shots-2"][1] = original[:12] + "0" * 52
        with self.assertRaisesRegex(ValueError, "restored ELF"):
            self.check()
        self.data["shots-2"][1] = self.data["restored"][1] = self.data["shots-1"][1]
        self.check()
        self.data["stale"][1] = self.data["shots-1"][1]
        with self.assertRaisesRegex(ValueError, "reused ELF"):
            self.check()

    def test_extra_failure_wrong_order_and_wrong_crash(self):
        self.data["pending"][3].add("t_other")
        with self.assertRaisesRegex(ValueError, "unexpected tests"):
            self.check()
        self.data["pending"][3].remove("t_other")
        stamp = self.root / "shots-2/run-times.tsv"
        saved = stamp.read_bytes()
        stamp.write_bytes((self.root / "restored/run-times.tsv").read_bytes())
        with self.assertRaisesRegex(ValueError, "out-of-order"):
            self.check()
        stamp.write_bytes(saved)
        next((self.disks / "negative/reap").glob("crash-*.elf")).write_bytes(b"other")
        with self.assertRaisesRegex(ValueError, "crash ELF"):
            self.check()

    def test_replay_must_be_clean_and_use_the_original_elf(self):
        self.data["reap-repeat"][1] = "0" * 64
        with self.assertRaisesRegex(ValueError, "reap.*ELF"):
            self.check()
        self.data["reap-repeat"][1] = self.data["reap"][1]
        self.data["reap-repeat"][0] += RULER
        with self.assertRaises(ValueError):
            self.check()

    def test_excluded_run_still_requires_exact_failure_and_late_calibration_error(self):
        for log in (failure("reap"), failure("reap", -1) + RULER, RULER + failure("reap"),
                    failure("reap") + RULER.replace("不能", "可以"), failure("reap") + RULER * 2,
                    failure("reap") + RULER + "[info] 0xa aui-abort: done\n"):
            self.data["reap"][0] = log
            with self.subTest(log=log), self.assertRaisesRegex(ValueError, "failure stage|calibration"):
                self.check()

    def test_run_and_crash_log_must_equal_normalized_serial(self):
        for path in (self.root / "negative/pending").glob("*.log"):
            original = path.read_bytes()
            path.write_bytes(original + b"extra\n")
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, "log mismatch"):
                self.check()
            path.write_bytes(original)

    def test_default_archive_requires_images_and_reads_zip_without_extraction(self):
        with self.assertRaises(FileNotFoundError):
            self.check(compressed=True)
        with zipfile.ZipFile(self.root / "images.zip", "w") as archive:
            for path in self.disks.rglob("*"):
                if path.is_file():
                    archive.write(path, path.relative_to(self.disks))
        self.assertEqual(self.check(compressed=True), self.check())

    def test_wrong_esp_with_valid_metadata_and_crash_is_rejected(self):
        esp = Mock(ESP_START_LBA=0, SECTOR=512)
        esp.read_back.side_effect = lambda data: {"/boot/aurora.bin": data}
        pending = self.disks / "negative/pending/aurora.img"
        with patch.dict(sys.modules, esp_image=esp):
            audit.audit(self.root, Mock(), self.disks)
            pending.write_bytes(b"snapshot")
            with self.assertRaisesRegex(ValueError, "pending.*ELF mismatch"):
                audit.audit(self.root, Mock(), self.disks)
            pending.unlink()
            with self.assertRaises(FileNotFoundError):
                audit.audit(self.root, Mock(), self.disks)

    def test_plain_framebuffer_cannot_use_pair_image_or_emit_service_events(self):
        fb = self.root / "framebuffer"
        info = fb / "image-info.txt"
        original = info.read_text()
        for bad in (original.replace("framebuffer", "framebuffer,aui-pair"),
                    original.replace(self.fb_sha, self.data["restored"][1])):
            info.write_text(bad)
            with self.assertRaisesRegex(ValueError, "framebuffer"):
                self.check()
        info.write_text(original)
        for file in ("run-001.log", "serial.log"):
            (fb / file).write_bytes(SERVICE.encode())
        with self.assertRaisesRegex(ValueError, "framebuffer"):
            self.check()


if __name__ == "__main__":
    unittest.main()
