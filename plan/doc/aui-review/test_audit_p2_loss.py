"""Controls for cross-run provenance and the point of failure in P2 trials."""

import hashlib
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import audit_p2_loss as audit
import test_p2_loss as fixture


class AuditTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_exclusion_needs_real_conflict_even_with_same_short_digest(self):
        sha = "a" * 64
        run = self.root / "run-001.sha256"
        (self.root / "image-info.txt").write_text(f"variant=framebuffer,aui-pair\nelf_sha256={sha}\n")
        times = self.root / "run-times.tsv"
        record = f"UTC\tframebuffer,aui-pair\tPASS\t5.1\t{sha[:12]}\tqemu\n"
        times.write_text(record)
        for digest in (sha, "abcd", sha[:-1] + "z"):
            run.write_text(f"{digest}  aurora-kernel\n")
            with self.assertRaises(ValueError):
                audit.excluded(self.root, sha)
        other = sha[:-1] + "b"
        run.write_text(f"{other}  aurora-kernel\n")
        self.assertEqual(audit.excluded(self.root, sha), other)
        times.write_text(record * 2)
        with self.assertRaises(ValueError):
            audit.excluded(self.root, sha)

    def test_consistent_metadata_does_not_excuse_wrong_disk(self):
        image = self.root / "aurora.img"
        image.write_bytes(b"prefix!!payload")
        esp = Mock(ESP_START_LBA=2, SECTOR=4)
        with patch.dict(sys.modules, esp_image=esp):
            digest = hashlib.sha256(b"payload").hexdigest()
            esp.read_back.return_value = {"/boot/aurora.bin": b"payload"}
            audit.check_disk(image, digest)
            esp.read_back.assert_called_once_with(b"payload")
            for files in ({}, {"/boot/aurora.bin": b"other"}):
                esp.read_back.return_value = files
                with self.assertRaisesRegex(ValueError, "ELF mismatch"):
                    audit.check_disk(image, digest)

    def test_switch_must_happen_during_capture_and_leave_boot_digest_intact(self):
        path = self.root / "digests.log"
        a, b = "a" * 64, "b" * 64
        switch = f"target after default build, capture still running {b}\n"
        log = (f"target at first ktest {a}\n{switch}target after exit {b} rc 0\n"
               f"ESP /boot/aurora.bin {a}\nrun-001.sha256 {a}\n")
        path.write_text(log)
        self.assertEqual(audit.check_switch(path, "race", a), b)
        for bad in (log.replace(b, a), log.replace(switch, ""), log.replace("rc 0", "rc 1"),
                    log.replace(f"bin {a}", f"bin {b}"), log.replace(f"sha256 {a}", f"sha256 {b}")):
            path.write_text(bad)
            with self.assertRaises(ValueError):
                audit.check_switch(path, "race", a)
        path.write_text(log.replace(switch, "").replace(b, a))
        self.assertEqual(audit.check_switch(path, "serial", a), a)

    def test_two_valid_runs_must_be_distinct_and_share_the_full_elf(self):
        registry = ["table", "t_surface_map"] + [f"t_{i}" for i in range(188)]
        good = "a" * 64
        for name in ("shots-1", "shots-3", "shots-4"):
            path = self.root / name
            path.mkdir()
            (path / "run-times.tsv").write_text(name + "\tdata")
            (self.root / f"{name}-ktests.log").write_text("\n".join(registry))

        def run(digest):
            return fixture.ABORT + fixture.LOSS, digest, set(registry[1:]), set()

        for last, stamp, error in ((good[:-1] + "b", "shots-4", "wrong ELF"),
                                   (good, "shots-3", "reused run")):
            (self.root / "shots-4/run-times.tsv").write_text(stamp + "\tdata")
            with patch.object(audit.pair, "read_run", side_effect=[run("c" * 64), run(good), run(last)]), \
                    patch.object(audit.pair, "check_pair"), patch.object(audit.pair, "check_images"), \
                    patch.object(audit.p2_loss, "PRELUDES", ()), patch.object(audit, "excluded"), \
                    self.assertRaisesRegex(ValueError, error):
                audit.audit(self.root, Mock())

    def test_cached_failure_checks_elf_bytes_and_only_normalizes_serial_newlines(self):
        boot = hashlib.sha256(b"boot").hexdigest()
        other = hashlib.sha256(b"default").hexdigest()
        log = (b"[FAIL] 0x1 t_negative_probe_must_fail -> failed\n"
               b"ktests: total=119 passed=118 failed=1 table_invalid=false\n"
               b"[warn] 0x2 verdict: FAIL\n[exit] 0x3 qemu-exit=35\n")
        for name, text in {
            "run-times.tsv": f"UTC\tnegative-probe\tFAIL\t5.1\t{boot[:12]}\tqemu\n",
            "run-001.sha256": f"{boot}  aurora-kernel\n",
            "image-info.txt": f"variant=negative-probe\nelf_sha256={boot}\n",
            "digests.log": f"exit target {other}\n",
            "runner.log": "cached\n",
        }.items():
            (self.root / name).write_text(text)
        crash = self.root / f"crash-{boot[:12]}.elf"
        crash.write_bytes(b"boot")
        crash.with_suffix(".log").write_bytes(log)
        (self.root / "serial.log").write_bytes(log.replace(b"\n", b"\r\n"))
        (self.root / "run-001.log").write_bytes(log)
        self.assertEqual(audit.check_cached(self.root, other), boot)
        for path, payload in ((crash, b"default"), (crash.with_suffix(".log"), log[:-1]),
                              (self.root / "runner.log", "镜像 OK: rebuilt".encode())):
            before = path.read_bytes()
            path.write_bytes(payload)
            with self.assertRaises(ValueError):
                audit.check_cached(self.root, other)
            path.write_bytes(before)

    def test_wrong_stage_error_or_resource_count_must_not_count_as_detection(self):
        counts = "(0, 0, 0, 20, 92707, 0, 0, 0, 0, 0)"
        prefix = "".join(fixture.LOSS.splitlines(keepends=True)[:5])
        reason = "丢失回执关窗未回到 B 基线"
        log = ("[ktest] 0x1 next t_surface_map\n" + fixture.ABORT + prefix
               + f'[fatal] 0xa surface-map: 判据不成立 双客户 Err("{reason}") 资源 {counts}→{counts}\n'
               + "[FAIL] 0xb t_surface_map -> failed\n")
        reference = audit.loss_records(fixture.LOSS)
        self.assertEqual(audit.check_control(log, "ticket", reference), reason)
        for bad in (log.replace("again", "alone"), log.replace(reason, "其他失败"),
                    log.replace("92707", "92708", 1), log.replace(prefix, ""),
                    log.replace("aui-abort: done", "aui-abort: failed"),
                    log + "[fatal] 0x2 additional failure\n"):
            with self.assertRaises(ValueError):
                audit.check_control(bad, "ticket", reference)


if __name__ == "__main__":
    unittest.main()
