"""Negative controls for the full-length, fully logged reuse run."""
import json
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import audit_reuse as audit
from audit_contrast import check_boot, read
from audit_soak import check_identity
from contrast_samples import parse_samples
from test_audit_soak import disk, record
from test_contrast_samples import fixture


ARCHIVE = Path(__file__).resolve().parents[2] / "aurora-os/build/gpu-verify/contrast-RvdORxN3/reuse"
LONG = ARCHIVE.parents[1] / "reuse-mNsTScAf"


class ReuseAuditTests(unittest.TestCase):
    def test_only_long_reuse_mode_accepted(self):
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            for extra in (dict(contrast=True), {}, dict(contrast=True, reuse=True)):
                run = dict(board="virtio-vga", verdict="DESKTOP-OK", rc=0, smoke=False, **extra)
                (folder / "soak-run.json").write_text(json.dumps(run), encoding="ascii")
                with self.subTest(extra=extra), self.assertRaisesRegex(ValueError, "run mode"):
                    audit.audit(folder, "virtio-vga")

    def test_window_requires_independent_post_window_io(self):
        log = fixture(quiet=False)
        rows = parse_samples(log, True, False, end=2)
        self.assertEqual(rows[1]["saves"], 1)
        for invalid in (0, -1, True, 2.5):
            with self.subTest(end=invalid), self.assertRaisesRegex(ValueError, "sample window"):
                parse_samples(log, True, False, end=invalid)
        with self.assertRaisesRegex(ValueError, "UI tail"):
            parse_samples(log, True, False, end=3)
        final = record(4, seq=56).rstrip() + " | 1 0 3 1 12 2 38 0 80 7 0 0\n"
        with self.assertRaisesRegex(ValueError, "after window"):
            parse_samples(log + final, True, False, end=3)

    def test_history_chain_covers_both_writes_and_the_next_save(self):
        def op(seq, opcode, digest):
            return disk(seq, opcode, 4, 80).replace("哈希=0x0000000000000000",
                                                   f"哈希=0x{digest:016x}")

        records = [op(i + 2, "35" if i % 2 else "25", digest)
                   for i, digest in enumerate([1, 2, 2, 2, 2, 5, 5, 5])]
        history = dict(writes_after_first_flip=4, last_fnv64="0000000000000005", samples=3)

        def check(lines, initial=1, **changes):
            status = "hist_loaded=0 hist_len=1 writable=true persisted=true day=1\n"
            ticks = disk(1) + "".join(lines[:4]) + disk(2) + "".join(lines[4:])
            return audit.check_readbacks(op(0, "35", initial) + status + record(1) + ticks,
                                         {**history, **changes})

        self.assertEqual(check(records), 3)
        for i in range(len(records)):
            bad = records.copy()
            bad[i] = op(i + 2, "35" if i % 2 else "25", 9)
            with self.subTest(index=i), self.assertRaisesRegex(ValueError, "history"):
                check(bad)
        for bad in (records[1:], records[:-1], records[4:]):
            with self.assertRaisesRegex(ValueError, "history"):
                check(bad)
        with self.assertRaisesRegex(ValueError, "sample count"):
            check(records, samples=2)
        with self.assertRaisesRegex(ValueError, "write 0"):
            check(records, initial=3)
        stale = [line.replace("哈希=0x0000000000000002", "哈希=0x0000000000000001")
                 for line in records]
        with self.assertRaisesRegex(ValueError, "stale history"):
            check(stale)

    def test_missing_trace_cannot_hide_preparation_error_or_pass(self):
        import soak

        with TemporaryDirectory() as tmp, patch.object(soak.aurora, "BUILD", Path(tmp)), \
                patch.dict(os.environ, AURORA_BUILD=tmp), \
                patch("sys.argv", ["soak.py", "virtio-vga", "--root-trial"]), \
                patch.object(soak.aurora, "do_run") as run, redirect_stdout(StringIO()):
            run.return_value = ("DESKTOP-OK", 0, "")
            with self.assertRaisesRegex(SystemExit, "missing run-001-trace"):
                soak.main()
            run.return_value = ("NO-BUILD", -2, "[fatal] missing fixture")
            with redirect_stderr(StringIO()) as errors, self.assertRaises(SystemExit) as caught:
                soak.main()
            self.assertEqual(caught.exception.code, 1)
            self.assertIn("[fatal] missing fixture", errors.getvalue())
            self.assertEqual(json.loads(read(Path(tmp) / "soak-run.json"))["verdict"], "NO-BUILD")

    @unittest.skipUnless((LONG / "live/virtio-gpu-pci/exit").is_file(), "needs local KVM capture")
    def test_complete_archive_and_matched_pair_corruption(self):
        data = audit.audit_archive(LONG)
        self.assertEqual(data["live"], json.loads(read(LONG / "verified-wsl.json")))
        for run in data["live"]:
            log = read(LONG / "live" / run["board"] / "run-001.log")
            start = log.index(" desktop-soak: ")
            first = log.index("表内FIS=0xe000005000358027", start)
            second = log.index("表内FIS=0xe000005000358027", first + 1)
            pair = log[first:second]
            digest = pair.split("哈希=0x", 1)[1][:16]
            self.assertEqual(pair.count(digest), 2)
            bad = log[:first] + pair.replace(digest, "0" * 16) + log[second:]
            # First write and readback still agree. Only the header overwrite differs.
            parse_samples(bad, True, False, end=10200)
            with self.assertRaisesRegex(ValueError, "history pair 1 differs"):
                audit.check_readbacks(bad, run["history"])

    @unittest.skipUnless((LONG / "live/virtio-vga/exit").is_file(), "needs local KVM capture")
    def test_boot_configuration_size_and_fault_identity(self):
        root = LONG / "live/virtio-vga"
        elf, _ = check_identity(root, root.name, mode="reuse")
        with self.assertRaisesRegex(ValueError, "fault instrumentation"):
            check_boot(root, elf, trial=True)
        info = read(root / "image-info.txt")
        original = Path.read_text
        for change, reason in (("image_bytes", "disk size"), ("elf_bytes", "ELF differs"),
                               ("limine_sha256", "boot configuration"), ("duplicate", "duplicate")):
            bad = (info + "variant=gpu-async\n" if change == "duplicate" else
                   info.replace(f"{change}=", f"{change}=9"))

            def replace(path, *args, **kwargs):
                return bad if path.name == "image-info.txt" else original(path, *args, **kwargs)

            with (self.subTest(change=change), patch.object(Path, "read_text", replace),
                  self.assertRaisesRegex(ValueError, reason)):
                check_identity(root, root.name, mode="reuse")
                check_boot(root, elf)

    def test_pair_and_window_identity(self):
        pair = [dict(elf="a", history={}), dict(elf="b", history={})]
        with (patch.object(audit, "check_sources") as sources,
              patch.object(audit, "audit_window", side_effect=pair) as replay,
              patch.object(audit, "check_readbacks"), patch.object(audit, "read")):
            with self.assertRaisesRegex(ValueError, "kernel"):
                audit.audit_pair(Path("."))
            sources.assert_called_once_with(Path("."), "reuse")
            for call, board in zip(replay.call_args_list, ("virtio-vga", "virtio-gpu-pci"), strict=True):
                self.assertEqual(call.args, (Path(board), "reuse", board))
                self.assertEqual(call.kwargs, dict(mode="reuse", end=10200, expected_moves=10220))

    @unittest.skipUnless((ARCHIVE / "arm.sha256").is_file(), "needs local short KVM archive")
    def test_real_short_arm_replays_but_cannot_substitute_for_long_run(self):
        audit.check_sources(ARCHIVE, "reuse")
        for board in ("virtio-vga", "virtio-gpu-pci"):
            folder = ARCHIVE / board
            with self.assertRaisesRegex(ValueError, "run mode"):
                audit.audit(folder, board)
            result = audit.audit_window(folder, "reuse", board, mode="contrast", end=1200,
                                        expected_moves=1220)
            log = read(folder / "run-001.log")
            self.assertEqual(audit.check_readbacks(log, result["history"]),
                             result["history"]["writes_after_first_flip"] - 1)
            with self.assertRaisesRegex(ValueError, "UI tail"):
                parse_samples(log, True, False, end=10200)
            # The probe keeps the last write per frame. Change only a nibble
            # in an earlier write, leaving its sector and all DMA events alone.
            first = log.index("表内FIS=0xe000005000358027", log.index(" desktop-soak: "))
            offset = log.index("哈希=0x", first) + len("哈希=0x")
            bad = log[:offset] + ("0" if log[offset] != "0" else "1") + log[offset + 1:]
            parse_samples(bad, True, False, end=1200)
            with self.assertRaisesRegex(ValueError, "history read disagrees with write 1$"):
                audit.check_readbacks(bad, result["history"])
