"""Mutate only disposable copies of the G6 trial source evidence."""
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import reuse_sources as audit


ARCHIVE = Path(__file__).resolve().parents[2] / "aurora-os/build/gpu-verify/reuse-mNsTScAf"


class SnapshotTests(unittest.TestCase):
    def test_reject_unpinned_archive_before_opening_tar(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "source.tar"
            path.write_bytes(b"substituted")
            with self.assertRaisesRegex(ValueError, "changed source.tar"):
                audit.snapshot(path)


@unittest.skipUnless((ARCHIVE / "trial/arm.sha256").is_file(), "needs local G6 trial archive")
class ReuseSourceTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.root = Path(tmp.name)
        cls.trial = cls.root / "trial/source"
        cls.live = cls.root / "live/source"
        # Exercise the unmodified tar reader once. Build a small fixture from
        # the two pre-injection backups, independent of the full KVM run.
        original = audit.snapshot(ARCHIVE / "source.tar")
        reader = patch.object(audit, "snapshot", return_value=original)
        reader.start()
        cls.addClassCleanup(reader.stop)
        for target in (cls.trial, cls.live):
            shutil.copytree(ARCHIVE / "trial/source", target)
        for name in (audit.MAIN, audit.USAGE):
            shutil.copyfile(cls.live / f"build/{Path(name).name}.before-trial", cls.live / name)
        for name in ("long-start.sha256", "trial/arm.sha256"):
            shutil.copyfile(ARCHIVE / name, cls.root / name)
        shutil.copyfile(cls.root / "long-start.sha256", cls.live.parent / "arm.sha256")

    def check(self):
        return audit.check_chain(self.root, self.live.parent)

    def test_reconstruction_changes_only_the_two_trial_files(self):
        result = self.check()
        changed = {k for k, v in result["reuse"].items() if v != result["trial"][k]}
        self.assertEqual(changed, {audit.MAIN, audit.USAGE})

    def reject(self, path, pattern, change=lambda data: data + b" "):
        data = path.read_bytes()
        altered = change(data)
        self.assertNotEqual(data, altered)
        try:
            path.write_bytes(altered)
            with self.assertRaisesRegex(ValueError, pattern):
                self.check()
        finally:
            path.write_bytes(data)

    def test_usage_is_checked_even_though_neither_manifest_lists_it(self):
        for path in (self.live / audit.USAGE, self.trial / audit.USAGE,
                     self.trial / "build/usage.rs.before-trial"):
            with self.subTest(file=path):
                self.reject(path, "usage.rs")

    def test_reject_changed_probe_intermediate_and_unchanged_files(self):
        for name in (audit.MAIN, audit.AHCI, audit.TESTS, audit.RUNNER, "build/cargo-kernel",
                     "build/ktests.before-soak.rs", "build/main.rs.before-trial"):
            with self.subTest(file=name):
                self.reject(self.trial / name, "changed")
        self.reject(self.live / "build/main.rs.before-contrast", "before-contrast",
                    lambda data: data.replace(b"\r\n", b"\n", 1))
        self.reject(self.live / "build/cargo-kernel", "cargo-kernel")

    def test_reject_swapped_or_truncated_manifest(self):
        self.reject(self.root / "long-start.sha256", "long-start")
        self.reject(self.live.parent / "arm.sha256", "arm.sha256",
                    lambda _: (self.trial.parent / "arm.sha256").read_bytes())
        self.reject(self.trial.parent / "arm.sha256", "arm.sha256", lambda d: d[:-1])
