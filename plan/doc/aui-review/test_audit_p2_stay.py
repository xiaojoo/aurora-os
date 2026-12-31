"""Negative controls for service replacement with both clients still alive."""

import hashlib
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch
import warnings
import zipfile

import audit_p2_stay as audit
from test_audit_p2_live import COUNTS, REFERENCE, prefix
from test_p2_stay import MAP, STAY


# Independent event counts (including 9 initial and 5 replacement mappings).
CASES = {
    "epoch": (20, "存活客户未拒绝同代绑定"),
    "slots": (20, "存活客户换代后槽未回收"),
    "confirm": (22, "双窗 A 旧确认被接受"),
    "release": (24, "双窗 B 在途旧释放被接受"),
    "replay": (20, "存活客户接受过期换代"),
}
GOOD = prefix(20) + STAY + "[info] 0x12 aui-abort: start\n[test] 0x13 t_surface_map -> ok\n"


def mutation(name):
    old, new = audit._MUTATIONS[name]
    file = "kernel/src/ktests/display/surface_pair/clients/release"
    file += "/duo.rs" if name in ("confirm", "release") else ".rs"
    return f"--- {file}\n+++ {file}\n@@ -4,3 +4,3 @@\n pre\n-    {old}\n+    {new}\n post\n"


def failure(name, delta=0):
    count, reason = CASES[name]
    return (prefix(20) + "".join(STAY.splitlines(keepends=True)[:count + delta])
            + f'[fatal] 0x20 surface-map: 判据不成立 双客户 Err("{reason}") 资源 {COUNTS}→{COUNTS}\n'
            + "[FAIL] 0x21 t_surface_map -> failed\n")


class Controls(unittest.TestCase):
    def test_exact_stage_reason_and_resources(self):
        self.assertEqual(set(CASES), set(audit.CONTROLS))
        for name, (_, why) in CASES.items():
            log = failure(name)
            self.assertEqual(audit.check_control(log, name, GOOD), why)
            audit.check_control(log.replace("0x1 ", "0x234 "), name, GOOD)
            for bad in (failure(name, -1), failure(name, 1), log.replace(why, "其他错误"),
                        log.replace(COUNTS, "(1, 2)"), log.replace("92625", "92626", 1),
                        log.replace(MAP * 9, MAP * 8), log.replace(MAP * 5, MAP * 6),
                        log.replace("Job=231", "Job=78"), log.replace("12884901888", "12884901889"),
                        log.replace("[info] 0x1 ", ""), log.replace("\n[fatal]", "[fatal]"),
                        log.replace("[FAIL]", MAP + "[FAIL]"), log + "[fatal] 0x22 extra\n",
                        log + "[info] 0x23 aui-abort: start\n", log + STAY,
                        log + "[info] 0x24 surface-map: 双缓冲清退 Job=0 服务=Some(0)\n"):
                with self.subTest(name=name), self.assertRaises(ValueError):
                    audit.check_control(bad, name, GOOD)

    def test_failures_are_not_interchangeable(self):
        for name in CASES:
            for other in CASES:
                if name != other:
                    with self.subTest(name=name, other=other), self.assertRaises(ValueError):
                        audit.check_control(failure(other), name, GOOD)


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.images = self.root / "images"
        esp = Mock(ESP_START_LBA=0, SECTOR=512)
        esp.read_back.side_effect = lambda data: {"/boot/aurora.bin": data}
        self.enterContext(patch.dict(sys.modules, esp_image=esp))
        self.prior = self.enterContext(patch.object(audit.live, "_check_success"))
        self.pixels = self.enterContext(patch.object(audit.p2_stay, "verify_stay_pixels"))
        names = ["t_surface_map"] + [f"t_{i}" for i in range(188)]
        registry = "\n".join(["aurora-kernel: 注册用例 189 条", *names])
        others = "".join(f"[ktest] 0x1 next {t}\n[test] 0x2 {t} -> ok\n" for t in names[1:])
        ordinary = ("[ktest] 0x3 next t_surface_map\n"
                    "[info] 0x4 surface-map: 双缓冲 连接=0x100000001→0x200000001 槽=0 序号=1→3 "
                    "A五帧 B三帧 Job=Some(306) 服务=Some(300)\n"
                    "[info] 0x5 surface-map: 双缓冲清退 Job=0 服务=Some(0)\n"
                    "[test] 0x6 t_surface_map -> ok\n")
        for i, name in enumerate(("baseline", "shots-1", *CASES, "restored", "framebuffer", "shots-2")):
            control = name in CASES
            path = self.root / "negative" / name if control else self.root / name
            disk = self.images / "negative" / name if control else self.images / f"{name}-build"
            payload = ("restored" if name == "shots-2" else name).encode()
            sha = hashlib.sha256(payload).hexdigest()
            log = failure(name) if control else GOOD
            if name == "baseline":
                log = REFERENCE
            variant = "framebuffer,aui-pair"
            if name == "framebuffer":
                disk, log, variant = self.images / "gates/build", ordinary, "framebuffer"
            disk.mkdir(parents=True)
            (disk / "aurora.img").write_bytes(payload)
            path.mkdir(parents=True)
            verdict, exitcode = ("FAIL", 35) if control else ("PASS", 33)
            log = (others + log + f"ktests: total=189 passed={189-control} failed={int(control)} "
                   f"table_invalid=false\n[info] 0x31 verdict: {verdict}\n[exit] 0x32 qemu-exit={exitcode}\n")
            stamp = f"2026-12-31T00:00:{i:02d}Z"
            (path / "run-times.tsv").write_text(f"{stamp}\t{variant}\t{verdict}\t2\t{sha[:12]}\tqemu\n")
            (path / "run-001.sha256").write_text(f"{sha}  aurora-kernel\n")
            (path / "image-info.txt").write_text(f"variant={variant}\nelf_sha256={sha}\n")
            (path / "serial.log").write_bytes(log.replace("\n", "\r\n").encode())
            (path / "run-001.log").write_bytes(log.encode())
            if control:
                (path / "mutation.diff").write_text(mutation(name), encoding="utf-8")
                (disk / f"crash-{sha[:12]}.elf").write_bytes(payload)
                (path / f"crash-{sha[:12]}.log").write_bytes(log.encode())
            else:
                label = "before" if name == "baseline" else name
                (self.root / f"{label}-ktests.log").write_text(registry, encoding="utf-8")
                if name != "framebuffer":
                    parts = audit.live.p2_live.PRELUDES if name == "baseline" else audit.p2_stay.PRELUDES
                    for stage in (*audit.pair.STAGES, *(s for part in parts for s in part.stages)):
                        (path / f"{stage}.ppm").write_bytes(stage.encode())
                    for file in ("qmp-shot.ppm", "qmp-shot-d4.ppm", "qmp-shot-aui.ppm"):
                        (path / file).write_bytes(file.encode())

    def run_audit(self):
        return audit.audit(self.root, Mock(), self.images)

    def test_baseline_three_captures_all_faults_and_framebuffer(self):
        report = self.run_audit()
        self.assertEqual(self.prior.call_count, 4)
        self.assertEqual(self.pixels.call_count, 3)
        self.assertEqual(len(report.splitlines()), 10)
        self.assertEqual(report.count("36 frames"), 1)
        self.assertEqual(report.count("43 frames"), 3)
        self.assertEqual(report.count("189/189 PASS(33)"), 5)
        self.assertEqual(report.count("188/189 FAIL(35)"), 5)
        self.assertEqual(report.count("resources=10/10"), 5)
        with zipfile.ZipFile(self.root / "images.zip", "w") as archive:
            for file in self.images.rglob("*"):
                if file.is_file():
                    archive.write(file, file.relative_to(self.images))
        self.assertEqual(audit.audit(self.root, Mock()), report)
        with zipfile.ZipFile(self.root / "images.zip", "a") as archive, warnings.catch_warnings():
            warnings.filterwarnings("ignore", "Duplicate name:", UserWarning)
            archive.writestr("shots-1-build/aurora.img", b"shots-1")
        with self.assertRaisesRegex(ValueError, "duplicate image"):
            audit.audit(self.root, Mock())

    def test_wrong_disk_crash_elf_or_logs(self):
        for path in [*self.images.rglob("aurora.img"), *self.images.glob("negative/confirm/*.elf"),
                     *self.root.glob("negative/release/*.log")]:
            before = path.read_bytes()
            path.write_bytes(before + b"!")
            with self.subTest(file=path), self.assertRaisesRegex(ValueError, "mismatch"):
                self.run_audit()
            path.write_bytes(before)

    def test_registry_order_and_ordinary_trial(self):
        for name in ("negative/epoch", "framebuffer", "shots-2"):
            stamp = self.root / name / "run-times.tsv"
            row = stamp.read_bytes()
            stamp.write_bytes(b"2026-12-31T00:00:00Z" + row[20:])
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "out-of-order"):
                self.run_audit()
            stamp.write_bytes(row)
        for file in ("run-001.log", "serial.log"):
            with (self.root / "framebuffer" / file).open("ab") as stream:
                stream.write(STAY.encode())
        with self.assertRaisesRegex(ValueError, "framebuffer"):
            self.run_audit()
        (self.root / "restored-ktests.log").write_text("other tests")
        with self.assertRaisesRegex(ValueError, "registered tests"):
            self.run_audit()

    def test_extra_ktest_failure_even_when_verdict_is_unchanged(self):
        path = self.root / "negative/slots/serial.log"
        path.write_bytes(path.read_bytes().replace(b"[test] 0x2 t_0 -> ok", b"[FAIL] 0x2 t_0 -> failed")
                         .replace(b"passed=188 failed=1", b"passed=187 failed=2"))
        with self.assertRaisesRegex(ValueError, "unexpected tests"):
            self.run_audit()

    def test_baseline_cannot_contain_the_new_trial(self):
        log = self.root / "baseline/serial.log"
        log.write_bytes(log.read_bytes() + STAY.encode())
        with self.assertRaisesRegex(ValueError, "baseline"):
            self.run_audit()

    def test_substituted_patch_or_extra_change(self):
        for name in CASES:
            path = self.root / "negative" / name / "mutation.diff"
            valid = mutation(name)
            for bad in (mutation("epoch" if name != "epoch" else "slots"),
                        valid.replace("+    ", "+    wrong "), valid + "+ other\n",
                        valid.replace("clients/", "other/")):
                path.write_text(bad, encoding="utf-8")
                with self.subTest(name=name), self.assertRaisesRegex(ValueError, "mutation"):
                    self.run_audit()
            path.write_text(valid, encoding="utf-8")

    def substitute_elf(self, name, payload):
        path = self.root / name
        source = hashlib.sha256(b"restored").hexdigest()
        target = hashlib.sha256(payload).hexdigest()
        for file in ("image-info.txt", "run-times.tsv", "run-001.sha256"):
            size = 12 if file == "run-times.tsv" else 64
            data = (path / file).read_bytes().replace(source[:size].encode(), target[:size].encode())
            (path / file).write_bytes(data)
        (self.images / f"{name}-build/aurora.img").write_bytes(payload)

    def test_restored_cannot_reuse_fault_elf(self):
        self.substitute_elf("restored", b"epoch")
        with self.assertRaisesRegex(ValueError, "restored: reused ELF"):
            self.run_audit()

    def test_repeat_must_use_the_restored_elf(self):
        self.substitute_elf("shots-2", b"other-build")
        with self.assertRaisesRegex(ValueError, "restored ELF"):
            self.run_audit()

    def test_extra_capture_or_changed_full_screenshot(self):
        for name, file in (("baseline", "unexpected.ppm"), ("restored", "stay-fourth.ppm"),
                           ("shots-2", "qmp-shot-d4.ppm")):
            path = self.root / name / file
            before = path.read_bytes() if path.exists() else None
            path.write_bytes(b"extra")
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "screenshots"):
                self.run_audit()
            if before is None:
                path.unlink()
            else:
                path.write_bytes(before)


if __name__ == "__main__":
    unittest.main()
