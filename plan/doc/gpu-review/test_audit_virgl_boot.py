"""Negative controls for A.16 without requiring the local VM archive."""
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import audit_virgl_boot as audit
from test_virgl_boot import trace


class RefusalTests(unittest.TestCase):
    def setUp(self):
        self.tests = ["other", "t_gpu_virgl"]
        self.serial = (
            "[ktest] 0x00000000 next other\n"
            "[test] 0x00000001 other -> ok\n"
            "[ktest] 0x00000002 next t_gpu_virgl\n"
            "[info] 0x00000003 gpu-virgl: offered=0000010130000013 selected=0000000100000001 count=2\n"
            f"[fatal] 0x00000004 {audit.FAULT}\n"
            "[FAIL] 0x00000005 t_gpu_virgl -> failed\n"
            "[warn] 0x00000006 verdict: FAIL\n"
            "[exit] 0x00000007 qemu-exit=35\n"
        )
        lines = trace("gl").splitlines()
        # The device completes only the first metadata query before reset.
        self.trace = "\n".join(lines[:11] + lines[-3:])
        audit.refusal(self.serial, self.trace, self.tests)

    def test_only_the_expected_failure_counts(self):
        for old, new in (
            ("actual: 24", "actual: 32"), ("needed: 332", "needed: 333"),
            ("after=((1, 1)", "after=((1, 2)"), ("count=2", "count=0"),
            ("[fatal]", "[panic]"), ("other -> ok", "other -> failed"),
            ("next other", "next extra"), ("verdict: FAIL", "verdict: PASS"),
            ("exit=35", "exit=33"), ("[test]", "[FAIL]"),
        ):
            with self.subTest(old=old), self.assertRaises(ValueError):
                audit.refusal(self.serial.replace(old, new), self.trace, self.tests)

    def test_one_exchange_same_device_queue_and_reset(self):
        for old, new in (
            ("0xab n", "0xaf n"), ("n 0 vq", "n 1 vq"), ("0xcd elem", "0xcf elem"),
            ("len 40", "len 24"), ("idx 0", "idx 1"), ("val 15", "val 11"),
            ("virgl 1", "virgl 0"),
        ):
            with self.subTest(old=old), self.assertRaises(ValueError):
                audit.refusal(self.serial, self.trace.replace(old, new), self.tests)
        for bad in ("", trace("gl"), self.trace.rsplit("\n", 1)[0]):
            with self.assertRaises(ValueError):
                audit.refusal(self.serial, bad, self.tests)


class ArchiveTests(unittest.TestCase):
    def test_changed_payload_and_regenerated_list_are_rejected(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            payload = root / "serial.log"
            path = root / "SHA256SUMS"
            payload.write_bytes(b"first")
            row = f"{audit.boot.disk_hash(payload)}  serial.log\n".encode()
            path.write_bytes(row)
            digest = sha256(row).hexdigest()
            audit.manifest(path, root, 1, digest)
            with self.assertRaisesRegex(ValueError, "expected 2"):
                audit.manifest(path, root, 2, digest)
            path.write_bytes(row * 2)
            with self.assertRaisesRegex(ValueError, "duplicate"):
                audit.manifest(path, root, 2, sha256(row * 2).hexdigest())
            path.write_bytes(row)
            payload.write_bytes(b"second")
            with self.assertRaisesRegex(ValueError, "changed file"):
                audit.manifest(path, root, 1, digest)
            path.write_bytes(f"{audit.boot.disk_hash(payload)}  serial.log\n".encode())
            with self.assertRaisesRegex(ValueError, "changed manifest"):
                audit.manifest(path, root, 1, digest)

    def test_retry_bound_to_original_elf_and_qemu_exit_source(self):
        with TemporaryDirectory() as tmp, patch.object(audit, "MATRIX", Path(tmp)):
            root = Path(tmp) / "framebuffer"
            root.mkdir()
            elf = root / "framebuffer.elf"
            elf.write_bytes(b"archived kernel")
            digest = audit.boot.disk_hash(elf)
            (root / "run-001.sha256").write_text(f"{digest}  aurora-kernel\n")
            (root / "image-info.txt").write_text(f"elf_sha256={digest}\n")
            (root / "run-001.log").write_text("serial")
            times = root / "run-times.tsv"
            row = f"timestamp\tframebuffer\tPASS\t1.00\t{digest[:12]}\tqemu\n"
            times.write_text(row)
            args = ("framebuffer", elf, digest, "PASS")
            self.assertEqual(audit.retry_log(*args), "serial")
            for old, new in (("PASS", "HANG"), ("qemu", "guest"), (digest[:12], "other")):
                times.write_text(row.replace(old, new))
                with self.assertRaises(ValueError):
                    audit.retry_log(*args)
            times.write_text(row)
            elf.write_bytes(b"different kernel")
            with self.assertRaises(ValueError):
                audit.retry_log(*args)
