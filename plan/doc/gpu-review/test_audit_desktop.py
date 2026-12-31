"""Mutate in-memory copies only. Keep the original QEMU evidence intact."""

import json
import unittest
from unittest.mock import patch

import audit_desktop as audit


class DesktopAuditTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.root = audit.ARCHIVE / "final"
        cls.log = audit.read(cls.root / "run-001.log")
        cls.trace = audit.read(cls.root / "run-001-trace.log")
        cls.capture = cls.root / "run-001-gpu"
        cls.manifest = audit.read(cls.capture / "manifest.json")

    def test_archived_desktops(self):
        for group, cases in audit.EXPECTED.items():
            for n, (board, kind) in enumerate(cases, 1):
                with self.subTest(group=group, n=n):
                    audit.review_run(audit.ARCHIVE, group, n, board, kind)

    def test_wrong_cpu_pci_or_mouse(self):
        for old, new in (("kvm=true", "kvm=false"), ("cfg08=0x03000001", "cfg08=0x03800001"),
                         ("设备ID=0x03", "设备ID=0x00"), ("包长=4", "包长=3"),
                         ("cursorq=true", "cursorq=false"), ("首帧脏矩形提交", "unrelated"),
                         ("0x00000007 cpu:", "0x00000008 cpu:")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                audit.serial_check(self.log.replace(old, new, 1), audit.VGA, "flip", False)
        with self.assertRaises(ValueError):
            audit.serial_check(self.log, audit.VGA, "flip", True)

    def test_conflicting_display_on_same_bus(self):
        device = next(row for row in self.log.splitlines() if "pci: 0000:02.0 " in row)
        with self.assertRaises(ValueError):
            audit.serial_check(self.log + "\n" + device.replace("03000001", "03800001"), audit.VGA, "flip", False)

    def test_wrong_post_fault_diagnosis(self):
        log = audit.read(audit.ARCHIVE / "negative/bypass/run-001.log")
        for old in (audit.FENCE, "GPU command failed InvalidResource", "frame: present failed Unavailable"):
            with self.subTest(old=old), self.assertRaises(ValueError):
                audit.serial_check(log.replace(old, "missing", 1), audit.VGA, "bypass", False)

    def check_input(self, trace, receipts=None):
        if receipts is None:
            receipts = json.loads(self.manifest)["input"]
        audit.check_input(trace, receipts, audit.VGA, "flip")

    def test_cursor_move_before_last_read(self):
        lines = self.trace.splitlines()
        i = next(i for i, line in enumerate(lines) if "x 540, y 300, move" in line)
        self.assertTrue(lines[i-1].startswith("ps2_read_data "))
        lines[i-1], lines[i] = lines[i], lines[i-1]
        trace = "\n".join(lines) + "\n"
        self.assertEqual(audit.check_flip_trace(trace), (33, 55))
        with self.assertRaises(ValueError):
            self.check_input(trace)

    def test_early_shape_upload_and_stale_calculator_update(self):
        for point in ("x 262, y 72, update", "x 497, y 401, update"):
            lines = self.trace.splitlines()
            i = next(i for i, line in enumerate(lines) if point in line)
            self.assertEqual(lines[i-1], audit.desktop._UPLOAD)
            j = next(j for j in reversed(range(i)) if lines[j].startswith("ps2_mouse_send_packet"))
            lines[j:i+1] = lines[i-1:i+1] + lines[j:i-1]
            with self.subTest(point=point), self.assertRaises(ValueError):
                self.check_input("\n".join(lines) + "\n")

    def test_calculator_shape_between_release_packet_and_reads(self):
        lines = self.trace.splitlines()
        i = next(i for i, line in enumerate(lines) if "x 497, y 401, update" in line)
        j = next(j for j in reversed(range(i)) if lines[j].startswith("ps2_mouse_send_packet"))
        pair = lines[i-1:i+1]
        reads = lines[j+1:i-1]
        prefix, suffix = lines[:j+1], lines[i+1:]
        self.check_input("\n".join(prefix + pair + reads + suffix) + "\n")
        for bad in (pair + reads[1:], pair * 2 + reads, pair[::-1] + reads,
                    [pair[0], pair[1].replace("x 497", "x 496")] + reads):
            with self.assertRaises(ValueError):
                self.check_input("\n".join(prefix + bad + suffix) + "\n")

    def test_packet_key_and_cursor(self):
        for old, new in (("bs 0xa", "bs 0x8"), ("y 100 z 0", "y -100 z 0"),
                         ("keycode 0xf0", "keycode 0x76"), ("esc, down 1", "esc, down 0"),
                         ("x 540, y 300, move", "x 539, y 300, move")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                self.check_input(self.trace.replace(old, new, 1))

    def test_jointly_missing_mouse_move_and_cursor(self):
        # A zero net displacement would evade destination-only checks.
        receipts = json.loads(self.manifest)["input"]
        i = next(i for i, item in enumerate(receipts) if item.get("target") == [262, 72])
        del receipts[i:i+3]
        lines = self.trace.splitlines()
        start = next(i for i, line in enumerate(lines) if "x 0 y 17 z 0" in line)
        end = next(i for i in range(start, len(lines)) if "x 262, y 89, update" in lines[i])
        del lines[start:end+1]
        with self.assertRaises(ValueError):
            self.check_input("\n".join(lines) + "\n", receipts)

    def test_limited_runs_must_fail_the_normal_check(self):
        for group, n, kind in (("first", 3, "legacy"), ("final", 3, "oom"), ("final", 4, "hidden"),
                               (audit.RECHECK, 2, "oom"), (audit.RECHECK, 3, "hidden")):
            trace = audit.read(audit.ARCHIVE / group / f"run-{n:03d}-trace.log")
            with self.subTest(kind=kind):
                with self.assertRaisesRegex(ValueError, "back_attach res 0x3"):
                    audit.check_trace(trace, "flip", {})
                with patch.object(audit, "check_flip_trace", return_value=(0, 46)):
                    with self.assertRaisesRegex(ValueError, "silent fallback"):
                        audit.check_trace(trace, kind, {})

    def test_missing_fault_setup(self):
        trace = audit.read(audit.ARCHIVE / "negative/fenced/run-001-trace.log")
        with self.assertRaises(ValueError):
            audit.check_trace(trace.replace("back_attach res 0x1", "back_attach res 0x3"), "fenced", {})

    def test_sync_cannot_include_a_spare(self):
        trace = audit.read(self.root / "run-006-trace.log")
        report = json.loads(audit.read(self.root / "run-006-gpu/manifest.json"))
        with self.assertRaises(ValueError):
            audit.check_trace(trace + "virtio_gpu_cmd_res_back_attach res 0x3\n", "sync", report)

    def test_cli_and_qmp_identity(self):
        for name, old, new in (
                ("manifest.json", '"slot": 2', '"slot": 3'),
                ("manifest.json", '"head": 0', '"head": 1'),
                ("cli-1.out", "virtio-vga,id=", "virtio-gpu-pci,id="),
                ("cli-1.out", "flips=33 ", "flips=330 "),
                ("cli-1.out", "spare_oom=False", "spare_oom=False_extra"),
                ("cli-1.out", "qemu_rc=0", "qemu_rc=35"),
                ("status.txt", "1 0 --features", "1 1 --features"),
                ("run-001.sha256", "d194", "b194")):
            def mutate(path):
                data = path.read_text(encoding="utf-8")
                return data.replace(old, new, 1) if path.name == name else data

            with self.subTest(name=name, old=old), patch.object(audit, "read", mutate):
                with self.assertRaises(ValueError):
                    audit.review_run(audit.ARCHIVE, "final", 1, audit.VGA, "flip")

    def test_image_anchor_and_header(self):
        report = json.loads(self.manifest)
        original = (self.capture / "desktop.ppm").read_bytes()
        damaged = bytearray(original)
        damaged[16 + (89 * 1280 + 168) * 3] ^= 1
        for data in (original[:-1], b"P3" + original[2:], bytes(damaged)):
            with self.subTest(size=len(data)), patch.object(audit.Path, "read_bytes", return_value=data):
                with self.assertRaisesRegex(ValueError, "desktop.ppm"):
                    audit.check_frames(self.capture, report, audit.VGA, False)

    def test_duplicate_source_row_is_not_coverage(self):
        rows = audit.read(audit.ARCHIVE / "flip.sha256").splitlines()
        rows[-1] = rows[0]
        with patch.object(audit.Path, "read_bytes", return_value="\n".join(rows).encode()), \
                self.assertRaisesRegex(ValueError, "changed flip.sha256"):
            audit.check_sources(audit.ARCHIVE, audit.SNAPSHOT)

    def test_snapshot_and_replay_dependencies(self):
        audit.check_sources(audit.ARCHIVE, audit.SNAPSHOT)
        original = audit.Path.read_bytes
        for name in ("aurora.py", "gpu_probe.py", "gpu_matrix.py", "replay.sha256"):
            def corrupt(path):
                data = original(path)
                return data + b" " if path.name == name else data

            with self.subTest(name=name), patch.object(audit.Path, "read_bytes", corrupt), \
                    self.assertRaisesRegex(ValueError, name):
                audit.check_sources(audit.ARCHIVE, audit.SNAPSHOT)

    def test_hidden_limit_needs_exact_reason_and_same_image(self):
        for name, old, new in (("cli-3.out", "got line 35:", "got line 36:"),
                               ("cli-3.out", "max_hostmem=4200000", "max_hostmem=4100000"),
                               ("kernel.sha256", "d7af", "1234"),
                               ("image-info.txt", "d7af", "1234"),
                               ("status.txt", "3 1 --features", "3 0 --features")):
            def mutate(path):
                data = path.read_text(encoding="utf-8")
                return data.replace(old, new, 1) if path.name == name else data

            with self.subTest(name=name, old=old), patch.object(audit, "read", mutate), \
                    self.assertRaises(ValueError):
                audit.review_run(audit.ARCHIVE, audit.RECHECK, 3, audit.VGA, "hidden")


if __name__ == "__main__":
    unittest.main()
