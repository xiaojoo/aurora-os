"""Synthetic archive and boundary faults for the P2 live service audit."""

import hashlib
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch
import zipfile

import audit_p2_live as audit
from test_p2_live import DUO, SINGLE


# Numbers of completed service events, without any mapping messages.
CASES = {
    "cut": (3, "窗口服务未停在指定像素"),
    "tail": (2, "窗口服务未形成拼接帧"),
    "leak": (2, "窗口服务误提交拼接帧"),
    "overlay": (10, "双窗服务目标合成错误"),
    "pending": (11, "双窗服务提交次数或字节"),
    "confirm-a": (16, "双窗 A 旧确认被接受"),
    "confirm-b1": (16, "双窗 B 旧确认被接受"),
    "confirm-a2": (17, "双窗 A 旧确认被接受"),
    "confirm-b": (17, "双窗 B 旧确认被接受"),
    "release-a": (17, "双窗 A 旧释放被接受"),
    "release-b": (17, "双窗 B 旧释放被接受"),
    "inflight-a": (18, "双窗 A 在途旧释放被接受"),
    "inflight": (18, "双窗 B 在途旧释放被接受"),
}
TICKETS = ("confirm-a", "confirm-b1", "confirm-a2", "confirm-b",
           "release-a", "release-b", "inflight-a", "inflight")
COUNTS = "(0, 0, 0, 20, 92625, 0, 0, 0, 0, 0)"
MAP = "[info] 0x4 surface_map: 段数=2 块数=5\n"
SETUP = "[ktest] 0x1 next t_surface_map\n[info] 0x2 surface-map: 满屏 63 块 rc=-6 归还=true\n"
EVENTS = (SINGLE + DUO).splitlines(keepends=True)


def prefix(count):
    return SETUP + "".join(MAP * {0: 3, 6: 2, 9: 9, 13: 9}.get(i, 0) + line
                           for i, line in enumerate(EVENTS[:count]))


REFERENCE = prefix(20) + "[test] 0x77 t_surface_map -> ok\n"
PILOT = REFERENCE.replace(EVENTS[17] + EVENTS[18],
                          EVENTS[18].replace(",release2", "") + EVENTS[17])
SIGNAL = ("[ktest] 0x9b next t_signal_roundtrip\n"
          "[info] 0x9c signal: A注册=true P(布局=true SIGCHLD记录/精确选中=false 清理=true) ⇒ false\n"
          "[fatal] 0x9d signal: 判据不成立（见上面每一格）rip=0x10000500 rsp=0x10010d000\n"
          "[FAIL] 0x9e t_signal_roundtrip -> failed\n")


def failure(name, delta=0):
    count, reason = CASES[name]
    return (prefix(count + delta)
            + f'[fatal] 0x99 surface-map: 判据不成立 双客户 Err("{reason}") 资源 {COUNTS}→{COUNTS}\n'
            + "[FAIL] 0x9a t_surface_map -> failed\n")


def ticket_diff(name):
    row, client = divmod(TICKETS.index(name), 2)
    file = "kernel/src/ktests/display/surface_pair/clients/release/duo.rs"
    if row < 2:
        old = "if window.send(Op::Confirm, Some(old[i]), 0)? {"
        branch = f"if i == {client} && old[i].sequence == {row+1} {{ fresh[i] }} else {{ old[i] }}"
        new = old.replace("old[i]", branch)
    else:
        old, batch = (("old.current[i]", "first"), ("old.pending[i]", "second"))[row-2]
        new = f"if i == {client} {{ {batch}[i] }} else {{ {old} }},"
        old += ","
    return f"--- {file}\n+++ {file}\n@@ -4,3 +4,3 @@\n pre\n-    {old}\n+    {new}\n post\n"


class ControlTests(unittest.TestCase):
    def test_fault_location_reason_and_exact_ten_resource_counts(self):
        self.assertEqual(list(audit.CONTROLS), list(CASES))
        for name, (_, reason) in CASES.items():
            log = failure(name)
            self.assertEqual(audit.check_control(log, name, REFERENCE), reason)
            audit.check_control(log.replace("0x1 ", "0x1234 "), name, REFERENCE)
            for bad in (failure(name, -1), failure(name, 1), log.replace(reason, "其他错误"),
                        log.replace("92625", "92626", 1), log.replace(COUNTS, "(0, 0)"),
                        log.replace(MAP, "", 1), log.replace(SETUP, ""), log.replace("Job=231", "Job=78"),
                        log.replace("[info] 0x4 ", "", 1), log.replace("[fatal]", MAP + "[fatal]"),
                        log.replace("\n[fatal]", "[fatal]"),
                        log.replace("[FAIL]", MAP + "[FAIL]"), log + "[fatal] 0xb other\n",
                        log + EVENTS[0], log + "[info] 0x8 aui-abort: done\n"):
                with self.subTest(name=name), self.assertRaises(ValueError):
                    audit.check_control(bad, name, REFERENCE)

    def test_eight_independent_replays_cannot_substitute_for_each_other(self):
        self.assertEqual(tuple(audit.TICKETS), TICKETS)
        for name in TICKETS:
            for other in TICKETS:
                if name != other:
                    with self.subTest(name=name, other=other), self.assertRaises(ValueError):
                        audit.check_control(failure(other), name, REFERENCE)

    def test_signal_failure_is_recognized_only_in_excluded_sample(self):
        log = failure("leak") + SIGNAL
        with self.assertRaises(ValueError):
            audit.check_control(log, "leak", REFERENCE)
        audit.check_excluded_leak(log, REFERENCE)
        for bad in (failure("tail") + SIGNAL, failure("leak"), SIGNAL + failure("leak"),
                    log.replace("选中=false", "选中=true"), log.replace("rip=", "rdi="),
                    log.replace("t_signal_roundtrip", "t_other"), log + SIGNAL, log + EVENTS[8]):
            with self.subTest(bad=bad[-100:]), self.assertRaises(ValueError):
                audit.check_excluded_leak(bad, REFERENCE)

    def test_six_ticket_pilot_is_separate_and_precedes_reuse(self):
        audit.check_pilot(PILOT, REFERENCE)
        for bad in (REFERENCE, REFERENCE.replace(",release2", ""),
                    PILOT.replace("release1", "release2", 1), PILOT + EVENTS[2]):
            with self.assertRaises(ValueError):
                audit.check_pilot(bad, REFERENCE)

    def test_bad_normal_mappings(self):
        with patch.object(audit.pair, "check_pair"), patch.object(audit.pair, "check_images"), \
                patch.object(audit.p2_live, "PRELUDES", ()):
            audit._check_success(Path("shots-1"), REFERENCE, Mock())
            for bad in (REFERENCE.replace(MAP, "", 1), REFERENCE.replace(MAP * 9, MAP * 8, 1),
                        REFERENCE.replace(EVENTS[13], MAP + EVENTS[13])):
                with self.assertRaises(ValueError):
                    audit._check_success(Path("shots-1"), bad, Mock())


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.images = self.root / "images"
        names = ["t_surface_map", "t_signal_roundtrip"] + [f"t_{i}" for i in range(187)]
        registry = "\n".join(["aurora-kernel: 注册用例 189 条", *names])
        self.data = {}
        runs = ["pilot", "shots-1", *CASES, "restored", "shots-2"]
        runs.insert(runs.index("leak") + 1, "leak-repeat")
        for i, name in enumerate(runs):
            case = name.removesuffix("-repeat")
            control = case in CASES
            path = self.root / "negative" / name if control else self.root / name
            disk = self.images / "negative" / name if control else self.images / f"{name}-build"
            path.mkdir(parents=True)
            disk.mkdir(parents=True)
            (path / "run-times.tsv").write_text(f"2026-12-31T00:00:{i:02d}Z\tdata\n")
            payload = ("restored" if name == "shots-2" else case).encode()
            sha = hashlib.sha256(payload).hexdigest()
            (disk / "aurora.img").write_bytes(payload)
            log = failure(case) if control else PILOT if name == "pilot" else REFERENCE
            failed = {"t_surface_map"} if control else set()
            if name == "leak":
                log += SIGNAL
                failed.add("t_signal_roundtrip")
            if control:
                if case in TICKETS:
                    (path / "mutation.diff").write_text(ticket_diff(case), encoding="utf-8")
                (disk / f"crash-{sha[:12]}.elf").write_bytes(payload)
                for file in ("run-001.log", f"crash-{sha[:12]}.log"):
                    (path / file).write_bytes(log.encode())
            else:
                (self.root / f"{name}-ktests.log").write_text(registry, encoding="utf-8")
            self.data[name] = [log, sha, set(names), failed]
        (self.root / "framebuffer").mkdir()
        (self.root / "framebuffer/serial.log").write_bytes(b"ordinary\n")
        esp = Mock(ESP_START_LBA=0, SECTOR=512)
        esp.read_back.side_effect = lambda data: {"/boot/aurora.bin": data}
        self.enterContext(patch.dict(sys.modules, esp_image=esp))
        self.enterContext(patch.object(audit, "check_framebuffer", return_value="a" * 64))
        self.enterContext(patch.object(audit.pair, "read_run", side_effect=lambda p: self.data[p.name]))
        self.check = self.enterContext(patch.object(audit, "_check_success"))

    def run_audit(self):
        return audit.audit(self.root, Mock(), self.images)

    def test_all_runs_and_compressed_images(self):
        report = self.run_audit()
        self.assertEqual(self.check.call_count, 4)
        for role in ("A", "B"):
            for action in ("confirm1", "confirm2", "release1", "release2"):
                self.assertEqual(report.count(f"ticket={role}.{action}"), 1)
        self.assertEqual(report.count("188/189 FAIL(35)"), 13)
        self.assertEqual(report.count("187/189 FAIL(35)"), 1)
        self.assertEqual(report.count("EXCLUDED"), 2)
        self.assertEqual(report.count("36 frames"), 3)
        self.assertEqual(report.count("PASS(33)"), 5)
        self.assertEqual(len(report.splitlines()), 19)
        with self.assertRaises(FileNotFoundError):
            audit.audit(self.root, Mock())
        with zipfile.ZipFile(self.root / "images.zip", "w") as archive:
            for path in self.images.rglob("*"):
                if path.is_file():
                    archive.write(path, path.relative_to(self.images))
        self.assertEqual(audit.audit(self.root, Mock()), report)

    def test_wrong_crash_elf_disk_or_normalized_logs(self):
        for path in [*self.images.glob("negative/leak/*"), *self.root.glob("negative/leak/*.log")]:
            original = path.read_bytes()
            path.write_bytes(original + b"!")
            with self.subTest(path=path.name), self.assertRaisesRegex(ValueError, "mismatch"):
                self.run_audit()
            path.write_bytes(original)

    def test_mutation_must_change_only_the_requested_replay(self):
        for name in TICKETS:
            path = self.root / "negative" / name / "mutation.diff"
            patch = ticket_diff(name)
            for bad in (ticket_diff(TICKETS[TICKETS.index(name)-1]), patch + "+ extra\n",
                        patch.replace("duo.rs", "other.rs"), patch.replace("else", "also"),
                        patch.replace("old.", "older.").replace("old[", "older[")):
                with self.subTest(name=name), self.assertRaisesRegex(ValueError, "mutation"):
                    path.write_text(bad, encoding="utf-8")
                    self.run_audit()
            path.write_text(patch, encoding="utf-8")

    def test_duplicate_build_extra_failure_or_out_of_order(self):
        self.data["cut"][3].add("t_3")
        with self.assertRaisesRegex(ValueError, "unexpected tests"):
            self.run_audit()
        self.data["cut"][3].remove("t_3")
        sha = self.data["tail"][1]
        self.data["tail"][1] = self.data["cut"][1]
        with self.assertRaisesRegex(ValueError, "reused ELF"):
            self.run_audit()
        self.data["tail"][1] = sha
        (self.root / "shots-2/run-times.tsv").write_bytes((self.root / "restored/run-times.tsv").read_bytes())
        with self.assertRaisesRegex(ValueError, "out-of-order"):
            self.run_audit()

    def test_ordinary_replay_and_wrong_restoration(self):
        (self.root / "framebuffer/serial.log").write_bytes(EVENTS[2].encode())
        with self.assertRaisesRegex(ValueError, "framebuffer"):
            self.run_audit()
        self.data["shots-2"][1] = self.data["restored"][1][:12] + "0" * 52
        with self.assertRaisesRegex(ValueError, "restored ELF"):
            self.run_audit()

    def test_repeat_requires_same_elf_and_only_expected_failure(self):
        self.data["leak-repeat"][3].add("t_signal_roundtrip")
        with self.assertRaisesRegex(ValueError, "unexpected tests"):
            self.run_audit()
        self.data["leak-repeat"][3].remove("t_signal_roundtrip")
        self.data["leak-repeat"][1] = self.data["leak"][1][:12] + "0" * 52
        with self.assertRaisesRegex(ValueError, "leak ELF"):
            self.run_audit()


if __name__ == "__main__":
    unittest.main()
