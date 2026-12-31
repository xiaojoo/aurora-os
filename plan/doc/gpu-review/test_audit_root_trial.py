import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import audit_root_trial as trial
from audit_root_trial import check_serial, check_trace, trial_span
from soak_io import SAVE, snapshot


ARCHIVE = Path(__file__).resolve().parents[2] / "aurora-os/build/gpu-verify/reuse-mNsTScAf/trial"


def fixture():
    lines, dma = [], []

    def issue(commands):
        for port, sector, write in commands:
            opcode = "35" if write else "25"
            lines.append(f"ahci: 取证 口{port} tfd=0x0050 表头DW1=0x00000200 ci落定=0x00000000 "
                         f"中断态=0x00000001 哨兵剩=0 表内FIS=0xe0{sector:06x}00{opcode}8027 "
                         "接收区FIS=0xe000000100504034 哈希=0x0000000000000000 "
                         "编程计数=1 回执计数=0 PRDT字节=512")
            dma.append(f"dma_blk_io dbs=0x1 bs=0x{port} offset={sector * 512} to_dev={int(write)}")

    issue(snapshot(True))
    for t, (results, bits) in enumerate(zip(
            ["111", "1", "011", "001", "010", "10", "000", "1"],
            ["111", "111", "011", "001", "010", "111", "000", "111"], strict=True)):
        lines.append(f"root-trial: begin {t} {t}")
        for index, result in enumerate(results):
            role = 3 if t == 5 and index == 1 else index
            issue(snapshot(True)[:19 if result == "1" else 1])
            lines.append(f"root-trial: probe {role} {result}")
        issue(snapshot(True)[19:])
        lines.append(f"root-trial: end {t} {' '.join(bits)}")
        if t in (0, 5):
            issue(SAVE)
    issue(snapshot(True))
    return lines, dma


def serial(lines):
    return trial_span("\n".join(f"[info] 0x{n:08x} {line}" for n, line in enumerate(lines)))


class RootTrialTest(unittest.TestCase):
    def setUp(self):
        self.lines, self.dma = fixture()
        self.commands, self.ticks = check_serial(serial(self.lines))

    def test_recovery(self):
        self.assertEqual([x["root_reads"] for x in self.ticks], [57, 19, 39, 21, 21, 20, 3, 19])
        self.assertEqual(check_trace("\n".join(self.dma), self.commands), 239)

    def test_skip_retry(self):
        i = self.lines.index("root-trial: begin 2 2")
        del self.lines[i + 3:i + 23]
        with self.assertRaisesRegex(ValueError, "expected probe 1"):
            check_serial(serial(self.lines))

    def test_duplicate_root_and_omitted_mount(self):
        i = self.lines.index("root-trial: begin 1 1")
        probe = self.lines.index("root-trial: probe 0 1", i)
        with self.assertRaisesRegex(ValueError, "wrong root I/O"):
            check_serial(serial(self.lines[:probe] + self.lines[i + 1:]))
        del self.lines[probe + 1]
        with self.assertRaisesRegex(ValueError, "wrong writable mount"):
            check_serial(serial(self.lines))

    def test_wrong_fallback(self):
        i = self.lines.index("root-trial: begin 4 4")
        self.lines[i + 1] = self.lines[i + 4]
        with self.assertRaisesRegex(ValueError, "wrong root I/O"):
            check_serial(serial(self.lines))

    def test_bad_snapshots(self):
        for old, new in (("begin 7 7", "begin 7 6"), ("end 5 1 1 1", "end 5 1 0 0"),
                         ("end 6 0 0 0", "end 6 0 1 1"), ("end 7 1 1 1", "end 7 0 0 0"),
                         ("probe 3 0", "probe 1 0"), ("end 7 1 1 1", "extra")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                check_serial(serial([s.replace(old, new) for s in self.lines]))

    def test_serial_gap(self):
        lines = serial(self.lines)
        del lines[2]
        with self.assertRaisesRegex(ValueError, "serial gap"):
            check_serial(lines)

    def test_gap_dma_is_bound(self):
        i = len(snapshot(True)) + len(snapshot(False)) + 4  # history sector read then write
        self.dma[i], self.dma[i + 1] = self.dma[i + 1], self.dma[i]
        with self.assertRaisesRegex(ValueError, "DMA mismatch"):
            check_trace("\n".join(self.dma), self.commands)

    def test_corrupt_trace(self):
        for old, new in (("bs=0x5", "bs=0x4"), ("offset=0", "offset=512"), ("to_dev=0", "to_dev=1")):
            dma = self.dma.copy()
            i = -2 * len(snapshot(True))  # first sector of the final recovery probe
            self.assertIn(old, dma[i])
            dma[i] = dma[i].replace(old, new)
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, "DMA mismatch"):
                check_trace("\n".join(dma), self.commands)

    def test_unbound_trace(self):
        for dma in (self.dma * 2, self.dma[:-23], [l.replace("bs=0x4", "bs=0x5") for l in self.dma]):
            with self.assertRaises(ValueError):
                check_trace("\n".join(dma), self.commands)


class RootTrialIdentityTest(unittest.TestCase):
    def test_pair_requires_same_elf(self):
        with patch.object(trial, "audit", side_effect=[dict(elf="a"), dict(elf="b")]) as audit:
            with self.assertRaisesRegex(ValueError, "different root trial kernels"):
                trial.audit_pair(Path("trial"))
            self.assertEqual([call.args[0] for call in audit.call_args_list],
                             [Path("trial") / board for board in trial.BOARDS])

    def test_requires_fault_trial_mode(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp) / "virtio-vga"
            root.mkdir()
            for extra in ({}, dict(reuse=True), dict(root_trial=True, reuse=True)):
                run = dict(board=root.name, verdict="DESKTOP-OK", rc=0, smoke=False, **extra)
                (root / "soak-run.json").write_text(json.dumps(run), encoding="ascii")
                with self.subTest(extra=extra), self.assertRaisesRegex(ValueError, "run mode"):
                    trial.audit(root)

    @unittest.skipUnless((ARCHIVE / "virtio-vga/aurora.img").is_file(), "needs KVM trial archive")
    def test_replay_and_cross_board_swaps(self):
        results = trial.audit_pair(ARCHIVE)
        vga, pci = (ARCHIVE / board for board in trial.BOARDS)
        for root, result in zip((vga, pci), results, strict=True):
            self.assertEqual(json.loads(json.dumps(result)),
                             json.loads(trial.read(root.with_suffix(".json"))))

        # Both device traces have the same 279-request DMA sequence. Preserve
        # the originals on disk and replace one item at a time during replay.
        original = Path.read_text
        for name, replacement, reason in (
            ("run-001.sha256", "0" * 64 + "  aurora-kernel\n", "ELF"),
            ("run-times.tsv", trial.read(vga / "run-times.tsv").replace("qemu", "timeout"), "run-times"),
            ("run-001.log", trial.read(vga / "run-001.log") + "unexpected tail\n", "serial differ"),
            ("cli.out", trial.read(pci / "cli.out"), "CLI"),
            ("cli.out", trial.read(vga / "cli.out").replace("flips=", "flips=9"), "GPU counters"),
            ("run-001-trace.log", trial.read(pci / "run-001-trace.log"), "display trace"),
            ("run-001-gpu/manifest.json", trial.read(pci / "run-001-gpu/manifest.json"), "identity"),
        ):
            def substitute(path, *args, **kwargs):
                return replacement if path == vga / name else original(path, *args, **kwargs)

            with (self.subTest(name=name, reason=reason), patch.object(Path, "read_text", substitute),
                  patch.object(trial, "check_boot"), self.assertRaisesRegex(ValueError, reason)):
                trial.audit(vga)
