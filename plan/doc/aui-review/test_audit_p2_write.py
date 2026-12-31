"""Controls for the write-generation checks and their separate guest boots."""

import hashlib
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch
import zipfile

import audit_p2_write as audit
import test_audit_p2_stay as prior
from test_audit_p2_live import COUNTS, prefix
from test_p2_stay import MAP, STAY
from test_p2_write import WRITE


# Includes the five surface mapping records. Count independently of which
# stage the audit expects so an off-by-one in the prefix cannot pass here.
CASES = {
    "busy": (6, "窗口服务误提交写入中帧"),
    "compare": (7, "窗口服务误提交比较拼接帧"),
    "a": (10, "窗口服务误提交 A 拼接帧"),
    "b": (13, "窗口服务误提交 B 拼接帧"),
}
GOOD = prior.GOOD.replace(STAY, STAY + WRITE)


def failure(name, delta=0):
    count, reason = CASES[name]
    records = "".join(WRITE.splitlines(keepends=True)[:count + delta])
    return (prefix(20) + STAY + records
            + f'[fatal] 0x20 surface-map: 判据不成立 双客户 Err("{reason}") 资源 {COUNTS}→{COUNTS}\n'
            + "[FAIL] 0x21 t_surface_map -> failed\n")


def mutation(name):
    old, new = {
        "busy": ("41f6c001", "41f6c000"),
        "compare": ("4d39d0", "4d39c0"),
        "a": ("4d39c2", "4d39d2"),
        "b": ("4d39cb", "4d39db"),
    }[name]
    file = "kernel/src/ktests/display/surface_pair/clients/write.rs"

    def instruction(code):
        return "".join(f"0x{byte:02x}, " for byte in bytes.fromhex(code)) + "// test"

    return (f"--- {file}\n+++ {file}\n@@ -4,3 +4,3 @@\n pre\n"
            f"-    {instruction(old)}\n+    {instruction(new)}\n post\n")


class FaultTests(unittest.TestCase):
    def test_exact_prefix_and_only_the_expected_failure(self):
        self.assertEqual(list(audit.CONTROLS), list(CASES))
        for name, (_, reason) in CASES.items():
            log = failure(name)
            self.assertEqual(audit.check_control(log.replace("0x1 ", "0xff "), name, GOOD), reason)
            for bad in (failure(name, -1), failure(name, 1),
                        log.replace(STAY, ""), log.replace(STAY + MAP, STAY),
                        log.replace("Job=388", "Job=389"), log.replace(reason, "其他错误"),
                        log.replace("92625", "92626", 1), log.replace(COUNTS, "(0, 0)"),
                        log.replace("[FAIL]", MAP + "[FAIL]"), log + "[fatal] 0x22 extra\n",
                        log + WRITE, log + "[info] 0x22 aui-abort: start\n",
                        *(failure(other) for other in CASES if other != name)):
                with self.subTest(name=name), self.assertRaises(ValueError):
                    audit.check_control(bad, name, GOOD)

    def test_earlier_rejections_and_recovery_counts_are_checked(self):
        for name, old, new in (("compare", "a=3,3", "a=2,2"),
                               ("a", "matched=1", "matched=0"),
                               ("a", "a=4,6,8,10", "a=4,6,8,8"),
                               ("b", "a=12,14", "a=12,12"),
                               ("b", "bytes=1228800", "bytes=921600")):
            log = failure(name)
            self.assertIn(old, log)
            with self.subTest(name=name, old=old), self.assertRaisesRegex(ValueError, "stage"):
                audit.check_control(log.replace(old, new), name, GOOD)

    def test_one_exact_instruction_per_control(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            diff = path / "mutation.diff"
            for name in CASES:
                valid = mutation(name)
                diff.write_text(valid)
                audit.check_mutation(path, name)
                for bad in (valid.replace("write.rs", "service.rs"), valid + "+ more\n",
                            valid.replace("+    ", "+    0x90, "), valid.replace("+4,3", "+5,3"),
                            *(mutation(other) for other in CASES if name != other)):
                    diff.write_text(bad)
                    with self.subTest(name=name), self.assertRaisesRegex(ValueError, "mutation"):
                        audit.check_mutation(path, name)


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.images = self.root / "images"
        esp = Mock(ESP_START_LBA=0, SECTOR=512)
        esp.read_back.side_effect = lambda data: {"/boot/aurora.bin": data}
        self.enterContext(patch.dict(sys.modules, esp_image=esp))
        self.previous = self.enterContext(patch.object(audit.stay.live, "_check_success"))
        self.stay_pixels = self.enterContext(patch.object(audit.p2_stay, "verify_stay_pixels"))
        self.write_pixels = self.enterContext(patch.object(audit.p2_write, "verify_write_pixels"))
        names = ["t_surface_map"] + [f"t_{i}" for i in range(188)]
        registry = "\n".join(["aurora-kernel: 注册用例 189 条", *names])
        other = "".join(f"[ktest] 0x1 next {t}\n[test] 0x2 {t} -> ok\n" for t in names[1:])
        # The independent framebuffer checker is covered by test_audit_p2_stay.
        self.ordinary = self.enterContext(patch.object(audit.stay, "check_framebuffer",
                                                       return_value="f" * 64))
        for i, name in enumerate(("baseline", "shots-1", *CASES, "restored", "framebuffer", "shots-2")):
            control = name in CASES
            relative = Path("negative", name) if control else Path(name)
            path = self.root / relative
            path.mkdir(parents=True)
            payload = ("restored" if name == "shots-2" else name).encode()
            sha = hashlib.sha256(payload).hexdigest()
            stamp = f"2026-12-31T00:00:{i:02d}Z"
            verdict, code = ("FAIL", 35) if control else ("PASS", 33)
            if name == "framebuffer":
                (path / "run-times.tsv").write_text(stamp + "\tframebuffer")
                (path / "serial.log").write_bytes(b"")
                continue
            disk = self.images / (relative if control else f"{name}-build")
            disk.mkdir(parents=True)
            (disk / "aurora.img").write_bytes(payload)
            log = failure(name) if control else prior.GOOD if name == "baseline" else GOOD
            log = (other + log + f"ktests: total=189 passed={189-control} failed={int(control)} "
                   f"table_invalid=false\n[info] 0x31 verdict: {verdict}\n[exit] 0x32 qemu-exit={code}\n")
            (path / "run-times.tsv").write_text(
                f"{stamp}\tframebuffer,aui-pair\t{verdict}\t2\t{sha[:12]}\tqemu\n")
            (path / "run-001.sha256").write_text(f"{sha}  aurora-kernel\n")
            (path / "image-info.txt").write_text(f"variant=framebuffer,aui-pair\nelf_sha256={sha}\n")
            (path / "serial.log").write_bytes(log.replace("\n", "\r\n").encode())
            if control:
                (path / "mutation.diff").write_text(mutation(name))
                (path / "run-001.log").write_bytes(log.encode())
                (path / f"crash-{sha[:12]}.log").write_bytes(log.encode())
                (disk / f"crash-{sha[:12]}.elf").write_bytes(payload)
                continue
            label = "before" if name == "baseline" else name
            (self.root / f"{label}-ktests.log").write_text(registry, encoding="utf-8")
            parts = audit.p2_stay.PRELUDES if name == "baseline" else audit.p2_write.PRELUDES
            for stage in (*audit.stay.pair.STAGES, *(s for part in parts for s in part.stages)):
                (path / f"{stage}.ppm").write_bytes(stage.encode())
            for file in ("qmp-shot.ppm", "qmp-shot-d4.ppm", "qmp-shot-aui.ppm"):
                (path / file).write_bytes(file.encode())

    def test_nine_boots_and_both_archive_formats(self):
        report = audit.audit(self.root, Mock(), self.images)
        self.assertEqual(self.previous.call_count, 4)
        self.assertEqual(self.ordinary.call_count, 1)
        self.assertEqual(self.stay_pixels.call_count, 4)
        self.assertEqual(self.write_pixels.call_count, 3)
        self.assertEqual(len(report.splitlines()), 9)
        self.assertEqual(report.count("43 frames"), 1)
        self.assertEqual(report.count("49 frames"), 3)
        self.assertEqual(report.count("189/189 PASS(33)"), 5)
        self.assertEqual(report.count("188/189 FAIL(35)"), 4)
        self.assertEqual(report.count("resources=10/10"), 4)
        with zipfile.ZipFile(self.root / "images.zip", "w") as archive:
            for file in self.images.rglob("*"):
                if file.is_file():
                    archive.write(file, file.relative_to(self.images))
        self.assertEqual(audit.audit(self.root, Mock()), report)

    def test_reject_crossed_files_and_tampered_evidence(self):
        for path, data, reason in (
            (self.root / "baseline/serial.log", WRITE.encode(), "baseline"),
            (self.root / "framebuffer/serial.log", WRITE.encode(), "framebuffer"),
            (self.root / "restored/hold-compare.ppm", b"!", "screenshots"),
            (self.root / "shots-2/recover-b.ppm", b"!", "screenshots"),
            (self.images / "negative/compare/aurora.img", b"!", "boot partition"),
            (next(self.images.glob("negative/b/crash-*.elf")), b"!", "crash ELF"),
            (self.root / "negative/a/run-001.log", b"!", "log mismatch"),
            (self.root / "negative/busy/mutation.diff", b"+ extra\n", "mutation"),
        ):
            before = path.read_bytes()
            path.write_bytes(before + data)
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, reason):
                audit.audit(self.root, Mock(), self.images)
            path.write_bytes(before)

    def test_all_three_captures_must_also_match_the_prior_46_screenshots(self):
        # A repeatable regression would pass comparison across the new runs.
        for file in ("stay-fourth.ppm", "qmp-shot-d4.ppm"):
            copies = [self.root / name / file for name in ("shots-1", "restored", "shots-2")]
            original = copies[0].read_bytes()
            for path in copies:
                path.write_bytes(original + b"!")
            with self.subTest(file=file), self.assertRaisesRegex(ValueError, "screenshots.*" + file):
                audit.audit(self.root, Mock(), self.images)
            for path in copies:
                path.write_bytes(original)


if __name__ == "__main__":
    unittest.main()
