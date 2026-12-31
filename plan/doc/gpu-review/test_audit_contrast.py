"""Regression cases for the fixed tape, measurement bounds and archive identity."""
import json
from pathlib import Path
import unittest
from unittest.mock import patch

import audit_contrast as audit
from test_audit_soak import record, disk


ARCHIVE = Path(__file__).resolve().parents[2] / "aurora-os/build/gpu-verify/contrast-RvdORxN3"
LOCAL = (ARCHIVE / "quiet/virtio-vga/aurora.img").is_file()


class ContrastTests(unittest.TestCase):
    def test_truncated_read_needs_a_specific_consecutive_prefix(self):
        start = record(1263)
        cut = disk(1264).split("FIS=")[0] + "FIS=0xe"
        self.assertEqual(audit.serial_tail(start + cut), (start, [], True))
        self.assertEqual(audit.serial_tail(start + disk(1264)),
                         (start + disk(1264), [("5", 0)], False))
        for bad in (cut.replace("口5", "口4"), cut + "1", cut.replace("4f0 ", "4f1 "),
                    cut.replace("取证", "lost"), record(1264).rstrip(), disk(1264, "35", 4)):
            with self.subTest(bad=bad[-20:]), self.assertRaises(ValueError):
                audit.serial_tail(start + bad)

    def test_single_tick_medians_exclude_multiple_ticks_and_both_tails(self):
        rows = [dict(us=t, ticks=c, saves=s) for t, c, s in [
            (0, 0, 0), (900000, 1, 0), (1400000, 1, 0), (1900001, 2, 0),
            (2400001, 3, 1), (3400001, 5, 2), (9900001, 6, 3)]]
        result = audit.breakdown(rows, 2, 6)
        self.assertEqual(result["over_500ms"], dict(count=2, without_tick=0, total_us=1500001))
        self.assertEqual({k: v["p50_us"] for k, v in result["by_tick"].items()},
                         dict(idle_io=500000, snapshot=500001, save=500000, multiple=1000000))

    def test_pairs_cannot_mix_or_share_kernels(self):
        with patch.object(audit, "check_sources", return_value="same"), patch.object(audit, "audit") as run:
            for kernels in (["a", "b"], ["a", "a", "a", "a"]):
                run.side_effect = [dict(elf=k) for k in kernels]
                with self.assertRaisesRegex(ValueError, "kernel pair"):
                    audit.audit_all(Path("."))
        with patch.object(audit, "check_sources", side_effect="aaab"):
            with self.assertRaisesRegex(ValueError, "input sources"):
                audit.audit_all(Path("."))

    @unittest.skipUnless(LOCAL, "needs local KVM archive")
    def test_real_serial_swaps_in_measured_and_restored_logging(self):
        # Corrupt only two FIS addresses, keeping the original serial numbers,
        # probe counts, write hashes and the entire device trace unchanged.
        first = "表内FIS=0xe000000000258027"
        second = "表内FIS=0xe000000100258027"
        for arm, (reuse, quiet) in audit.ARMS.items():
            with self.subTest(arm=arm):
                root = ARCHIVE / arm / "virtio-vga"
                log, tail, partial = audit.serial_tail(audit.read(root / "run-001.log"))
                boundary = audit.END if quiet else audit.START
                start = log.index(f" desktop-soak: {boundary} ")
                i = log.index(first, start)
                j = log.index(second, i)
                altered = log[:i] + second + log[i + len(first):j] + first + log[j + len(second):]
                rows = audit.parse_samples(altered, reuse, quiet)
                trace = audit.read(root / "run-001-trace.log")
                with self.assertRaisesRegex(ValueError, "serial and DMA disagree at request 1$"):
                    audit.check_dma(trace, rows, audit.START, audit.END, reuse, quiet=quiet,
                                    tail_reads=tail, partial_read=partial)

    @unittest.skipUnless(LOCAL, "needs local KVM archive")
    def test_eight_archives_and_negative_controls(self):
        runs = audit.audit_all(ARCHIVE)
        self.assertEqual(len(runs), 8)
        for run in runs:
            self.assertEqual(run["moves"], 1220)
            self.assertEqual(run["guest"]["intervals"]["count"], 1000)
            self.assertEqual(run["images"]["hover_frames"], 6)
            self.assertEqual(run["images"]["desktop_frames"], 8)
        reference = Path(__file__).with_name("contrast.json")
        self.assertEqual(json.loads(json.dumps(runs)), json.loads(audit.read(reference)))
        root = ARCHIVE / "quiet/virtio-vga"
        with self.assertRaisesRegex(ValueError, "instrumentation"):
            audit.check_sources(root.parent, "baseline")
        with patch.object(audit, "MOVES", 1219), self.assertRaisesRegex(ValueError, "tape"):
            audit.audit(root, "quiet", "virtio-vga")
        with patch.object(audit, "gpu_trace", return_value=""), self.assertRaisesRegex(ValueError, "combined"):
            audit.audit(root, "quiet", "virtio-vga")
        with patch.object(audit.esp_image, "read_back", return_value={"/boot/aurora.bin": b"other"}):
            with self.assertRaisesRegex(ValueError, "ELF differs"):
                audit.check_boot(root, audit.read(root / "run-001.sha256").split()[0])
