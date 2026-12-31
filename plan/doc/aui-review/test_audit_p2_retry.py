"""Check rejection evidence independently of the KVM run and local archive."""

import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import audit_p2_retry as audit
from test_p2_loss import ABORT, LOSS
from test_p2_retry import RETRY


COUNTS = "(0, 0, 0, 20, 92660, 0, 0, 0, 0, 0)"
REFERENCE = ABORT + LOSS + RETRY
MISMATCH = "[fatal] 0x31 aui-retry: pending mismatch (0,0) got=0x0 expected=0x172330\n"
CASES = {
    "deferred": (4, "拒绝期间覆盖在途批次或丢失后续损伤"),
    "target": (4, "双窗逐像素对账"),
    "confirm": (2, "拒绝期间当前帧或排队票据变化"),
    "snapshot": (14, "放弃重试后未回到 B 基线"),
    "abandon": (15, "放弃重试后路由残留或误提交"),
}


def failure(name, extra=0):
    count, reason = CASES[name]
    completed = "".join(RETRY.splitlines(keepends=True)[:count + extra])
    return ("[ktest] 0x1 next t_surface_map\n" + ABORT + LOSS + completed
            + (MISMATCH if name == "target" else "")
            + f'[fatal] 0x32 surface-map: 判据不成立 双客户 Err("{reason}") 资源 {COUNTS}→{COUNTS}\n'
            + "[FAIL] 0x33 t_surface_map -> failed\n")


class ControlTests(unittest.TestCase):
    def test_exact_prefix_reason_and_balanced_resources(self):
        reference = REFERENCE
        for name, (_, reason) in CASES.items():
            log = failure(name)
            self.assertIn(reason, audit.check_control(log, name, reference))
            for bad in (failure(name, -1), failure(name, 1), log.replace("baseline", "denied"),
                        log.replace(LOSS, ""), log.replace("92660", "92661", 1),
                        log.replace(ABORT, ""), log.replace("64/75", "63/75"),
                        log.replace("pending=1 limit=1", "pending=2 limit=1"),
                        log.replace(reason, "其他失败"), log.replace("next t_surface_map", "next t_other"),
                        log + "[fatal] 0x35 extra error\n", log + "[info] 0x36 aui-pair: done\n"):
                with self.subTest(case=name), self.assertRaises(ValueError):
                    audit.check_control(bad, name, reference)

    def test_pending_pixel_error_is_required_only_for_target(self):
        reference = REFERENCE
        for wrong in ("", MISMATCH * 2, MISMATCH.replace("(0,0)", "(0,1)"),
                      MISMATCH.replace("pending", "recover"), MISMATCH.replace("0x0 ", "0x1 "),
                      MISMATCH.replace("172330", "172331")):
            with self.subTest(error=wrong), self.assertRaises(ValueError):
                audit.check_control(failure("target").replace(MISMATCH, wrong), "target", reference)
        with self.assertRaises(ValueError):
            audit.check_control(failure("deferred").replace("[fatal]", MISMATCH + "[fatal]"),
                                "deferred", reference)


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.images = self.root / "images"
        registry = ["aurora-kernel: 注册用例 189 条", "t_surface_map"] + [f"t_{i}" for i in range(188)]
        self.records = {}
        for i, name in enumerate(("before", "shots-1", *CASES, "restored", "shots-2")):
            control = name in CASES
            path = self.root / "negative" / name if control else self.root / name
            path.mkdir(parents=True)
            (path / "run-times.tsv").write_text(f"2026-12-30T18:25:0{i}Z\tdata\n")
            payload = b"restored" if name == "shots-2" else name.encode()
            digest = hashlib.sha256(payload).hexdigest()
            if control:
                disk = self.images / "negative" / name
                disk.mkdir(parents=True)
                (disk / f"crash-{digest[:12]}.elf").write_bytes(payload)
                log = failure(name)
            else:
                (self.root / f"{name}-ktests.log").write_text("\n".join(registry), encoding="utf-8")
                log = ABORT + LOSS if name == "before" else REFERENCE
            self.records[name] = [log, digest, set(registry[1:]), {"t_surface_map"} if control else set()]

    def run_audit(self):
        with patch.object(audit.pair, "read_run", side_effect=lambda path: self.records[path.name]), \
                patch.object(audit.pair, "check_pair"), patch.object(audit.pair, "check_images"), \
                patch.object(audit.p2_loss, "PRELUDES", ()), patch.object(audit.p2_retry, "PRELUDES", ()), \
                patch.object(audit, "check_disk") as check_disk:
            result = audit.audit(self.root, Mock(), self.images)
            self.assertEqual(check_disk.call_count, 9)
            return result

    def test_distinct_controls_and_full_digest_restoration(self):
        self.assertEqual(self.run_audit().count("188/189 FAIL(35)"), 5)
        restored = self.records["restored"][1]
        self.records["shots-2"][1] = restored[:12] + "a" * 52
        with self.assertRaisesRegex(ValueError, "restored ELF mismatch"):
            self.run_audit()
        self.records["shots-2"][1] = restored
        self.records["restored"][1] = self.records["shots-1"][1]
        with self.assertRaisesRegex(ValueError, "reused ELF"):
            self.run_audit()
        self.records["restored"][1] = restored
        self.records["deferred"][1] = self.records["shots-1"][1]
        with self.assertRaisesRegex(ValueError, "reused ELF"):
            self.run_audit()

    def test_duplicate_run_and_different_crash_elf(self):
        (self.root / "restored/run-times.tsv").write_bytes((self.root / "shots-1/run-times.tsv").read_bytes())
        with self.assertRaisesRegex(ValueError, "reused or out-of-order"):
            self.run_audit()
        next((self.images / "negative/confirm").glob("crash-*.elf")).write_bytes(b"other")
        with self.assertRaisesRegex(ValueError, "crash ELF"):
            self.run_audit()

    def test_extra_failure_and_changed_registry(self):
        self.records["snapshot"][3].add("t_other")
        with self.assertRaisesRegex(ValueError, "unexpected failures"):
            self.run_audit()
        self.records["snapshot"][3].remove("t_other")
        (self.root / "restored-ktests.log").write_text("table\nt_other")
        with self.assertRaisesRegex(ValueError, "different registered tests"):
            self.run_audit()

    def test_wrong_registration_count_in_header(self):
        listing = self.root / "shots-1-ktests.log"
        listing.write_text(listing.read_text(encoding="utf-8").replace("189 条", "188 条"), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "expected 189"):
            self.run_audit()
