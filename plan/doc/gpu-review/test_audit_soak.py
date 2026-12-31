"""Boundary cases and corruptions of desktop completion and memory evidence."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import audit_soak as a
from soak_instrument import instrument
from soak_io import check_serial_order


ROOT = Path(__file__).resolve().parents[2] / "aurora-os"
ARCHIVE = ROOT / "build/gpu-verify/soak-m1ud00aL"


def record(n, t=None, *, seq=None):
    return (f"[info] 0x{n if seq is None else seq:08x} desktop-soak: {n} {t if t is not None else n*1000} "
            f"222 {168 if n % 2 else 203} 81421 0 0 0 0 65536 0 0 0 0 3 7 2076 17\n")


def disk(seq, opcode="25", port=5, sector=0):
    return (f"[info] 0x{seq:08x} ahci: 取证 口{port} tfd=0x0050 表头DW1=0x00000200 "
            f"ci落定=0x00000000 中断态=0x00000001 哨兵剩=0 表内FIS=0xe0{sector:06x}00{opcode}8027 "
            "接收区FIS=0xe000000100504034 哈希=0x0000000000000000 编程计数=1 回执计数=0 PRDT字节=512\n")


class GuestTests(unittest.TestCase):
    def test_serial_order_including_repeated_root_save_and_quit(self):
        root = [(5, s, "25") for s in (0, 1, 6, 1064, 1066, 1067, 32, 1068, *range(66762, 66773))]
        mount = [(4, s, "25") for s in (0, 1, 6)]
        tick = root * 3 + mount
        save = mount + [(4, 66, "25")] + [(4, 80, "25"), (4, 80, "35")] * 2

        def check(commands, tail=()):
            lines = [record(1)]
            for port, sector, op in commands:
                lines.append(disk(len(lines) + 1, op, port, sector))
            lines.append(record(2, seq=len(lines) + 1))
            for port, sector, op in tail:
                lines.append(disk(len(lines) + 1, op, port, sector))
            check_serial_order(a.samples("".join(lines)))

        good = tick + save + tick
        check(good, tick[:7])
        for i, j in [(19, 20), (56, 57), (62, 63), (64, 65), (66, 67)]:
            bad = good.copy()
            bad[i], bad[j] = bad[j], bad[i]
            with self.subTest(i=i), self.assertRaisesRegex(ValueError, f"frame 2: .*request {i+1}$"):
                check(bad)
        with self.assertRaisesRegex(ValueError, "frame 2"):
            check(good[:-1])
        with self.assertRaisesRegex(ValueError, "tail"):
            check(good, tick[1:3])

    def test_count_warmup_and_one_slow_interval(self):
        rows = a.samples("".join(record(i) for i in range(1, 10200)) +
                         disk(10200) + record(10200, 11000000, seq=10201))
        result = a.guest_stats(rows, 200, 10200)
        self.assertEqual(result["hover_changes"], 10000)
        self.assertEqual(result["intervals"]["count"], 10000)
        self.assertEqual(result["with_ahci"]["max_us"], 801000)
        self.assertEqual(result["without_ahci"]["count"], 9999)
        with self.assertRaisesRegex(ValueError, "only 10199"):
            a.guest_stats(rows[:-1], 200, 10200)

    def test_nearest_rank(self):
        result = a.timing(range(100, 0, -1))
        self.assertEqual([result[f"p{p}_us"] for p in (50, 95, 99)], [50, 95, 99])

    def test_only_measure_disk_between_completions_in_window(self):
        log = (record(1) + disk(2) + record(2, seq=3) + record(3, seq=4) +
               disk(5) + record(4, 9000, seq=6) + disk(7, port=4) + disk(8, "35", 4) +
               record(5, 13000, seq=9) + disk(10) + record(6, 14000, seq=11))
        stats = a.guest_stats(a.samples(log), 2, 5)
        self.assertEqual(stats["ahci_lines"], 3)
        self.assertEqual(stats["ahci_by_port"], {"4": {"read": 1, "write": 1}, "5": {"read": 1}})
        self.assertEqual(stats["with_ahci"]["count"], 2)
        self.assertEqual(stats["with_ahci"]["min_us"], 4000)
        self.assertEqual(stats["with_ahci"]["total_us"], 10000)
        self.assertEqual(stats["read_only"]["max_us"], 6000)
        self.assertEqual(stats["with_write"]["max_us"], 4000)
        self.assertEqual(stats["slowest"], {"frame": 4, "us": 6000, "reads": 1, "writes": 0})
        self.assertEqual(stats["ahci_batches"], {"1r0w": 1, "1r1w": 1})

    def test_malformed_or_lost_disk_evidence(self):
        for entry in ("", disk(2) * 2, disk(2, "99"), disk(2)[:-5] + "\n",
                      disk(2).replace("8027", "8000"), disk(2).replace("512", "256"),
                      disk(2).replace("表内FIS=0xe0", "表内FIS=0xe1"),
                      disk(2).replace("取证", "坏行"), disk(2).replace("编程计数=1", "编程计数=2")):
            with self.subTest(entry=entry), self.assertRaisesRegex(ValueError, "AHCI|serial"):
                a.samples(record(1) + entry + record(2, seq=3))

    def test_gaps_duplicates_time_and_truncated_records(self):
        for bad in (record(3), record(1), record(2, 1000), record(2)[:-4], record(2).replace(" 17", " -1")):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                a.samples(record(1) + bad)

    def test_transient_growth_also_fails(self):
        for field in a.FIXED:
            rows = a.samples(record(1) + record(2) + record(3))
            rows[1][field] += 1
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, f"frame 2: {field}"):
                a.guest_stats(rows, 1, 3)

    def test_idle_and_out_of_window(self):
        for y in (168, 204):
            rows = a.samples(record(1) + record(2))
            rows[1]["y"] = y
            with self.assertRaises(ValueError):
                a.guest_stats(rows, 1, 2)

    def test_different_boot_artifacts(self):
        with patch.object(a, "audit", side_effect=[dict(elf="abc"), dict(elf="xyz")]), \
                self.assertRaisesRegex(ValueError, "different desktop kernels"):
            a.audit_pair(Path("."))

    @unittest.skipUnless((ROOT / "kernel/src/main.rs").is_file(), "workspace source unavailable")
    def test_instrument_once_after_successful_poll(self):
        original = a.read(ROOT / "kernel/src/main.rs")
        changed = instrument(original)
        self.assertIn("presenter.poll()?;\n                    if !presenter.pending()", changed)
        self.assertEqual(changed.count("desktop-soak:"), 1)
        self.assertLess(changed.index("desktop-soak:"), changed.index("let soak_busy") if
                        "let soak_busy" in changed else changed.index("match presenter.present("))
        for bad in (changed, original.replace("presenter.poll()?;", ""), original.replace(
                "presenter.poll()?;", "presenter.poll()?; presenter.poll()?;")):
            with self.assertRaises(ValueError):
                instrument(bad)


class HostTests(unittest.TestCase):
    def check(self, data):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "host.csv"
            path.write_text(",".join(a.HOST) + "\n" + data, encoding="ascii")
            return a.host_stats(path, 100, 300, 100, 302)

    data = ("3,1,1,1000,900,800\n100,2,100,1100,900,800\n"
            "200,3,200,1110,920,830\n300,4,300,1110,900,820\n")

    def test_report_step_and_signed_growth(self):
        host = self.check(self.data)
        self.assertEqual(host["rss_kib"]["delta"], 10)
        self.assertEqual(host["rss_kib"]["last_change"], 200)
        self.assertEqual(host["private_kib"]["second_half_delta"], -10)
        self.assertEqual(host["rss_kib"]["second_half_max"], 1110)
        self.assertEqual(host["rss_kib"]["second_half_min"], 1110)

    def test_missing_stale_or_inconsistent_sample(self):
        for bad in ("100,2,100", "200,2,200", "200,3,102", "200,3,300"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.check(self.data.replace("200,3,200", bad))
        for bad in (self.data.split("300,")[0], self.data.replace("920", "1111"), self.data + "\n"):
            with self.assertRaises(ValueError):
                self.check(bad)


@unittest.skipUnless((ARCHIVE / "smoke").is_dir(), "local smoke capture unavailable")
class LocalTests(unittest.TestCase):
    def test_run_and_no_smoke_promotion(self):
        report = a.audit(ARCHIVE / "smoke", "virtio-vga", smoke=True)
        self.assertEqual(report["device"]["flips"], 60)
        # The 60 reads before frame 6 and after frame 70 are outside (10, 70].
        self.assertEqual(report["guest"]["ahci_batches"], {"60r0w": 5, "66r2w": 2})
        self.assertEqual(report["history"]["sector"], 80)
        self.assertEqual(report["history"]["samples"], 14)
        with self.assertRaisesRegex(ValueError, "wrong run mode"):
            a.audit(ARCHIVE / "smoke", "virtio-vga")

    def test_history_write_sector_and_final_contents(self):
        root = ARCHIVE / "smoke"
        image = (root / "fat32-rw.img").read_bytes()
        log = a.read(root / "run-001.log")
        changed = bytearray(image)
        changed[80 * 512 + 16] ^= 1
        with self.assertRaisesRegex(ValueError, "last AHCI write"):
            a.history_check(changed, a.samples(log))
        changed[80 * 512] ^= 1
        with self.assertRaisesRegex(ValueError, "history file"):
            a.history_check(changed, a.samples(log))
        altered = log.replace("e000005000358027", "e000005100358027")
        with self.assertRaisesRegex(ValueError, "write outside"):
            a.history_check(image, a.samples(altered))
        with self.assertRaisesRegex(ValueError, "missing.*write"):
            a.history_check(image, a.samples(log.replace("358027 ", "258027 ")))
        for bad in (image[:100], image[:-512], image[:13] + b"\0" + image[14:]):
            with self.subTest(length=len(bad)), self.assertRaisesRegex(ValueError, "history volume"):
                a.history_check(bad, a.samples(log))

    def test_non_ahci_serial_line_cannot_hide_a_disk_record(self):
        for entry in (disk(2).replace("ahci:", "hci:"), disk(2).replace("ahci: 取证", "lost")):
            with self.subTest(entry=entry), self.assertRaisesRegex(ValueError, "AHCI"):
                a.samples(record(1) + entry + record(2, seq=3))

    def test_input_packet_and_cursor_must_match(self):
        root = ARCHIVE / "smoke"
        report = json.loads(a.read(root / "run-001-gpu/manifest.json"))
        trace = a.read(root / "run-001-trace.log")
        for data in (trace.replace("x 0 y -35", "x 0 y -34", 1),
                     trace.replace("x 222, y 203", "x 222, y 204", 1),
                     trace.replace("key qcode esc", "key qcode tab", 1)):
            with self.assertRaises(ValueError):
                a.inputs(data, report, "virtio-vga", 69)

    @unittest.skipUnless((ARCHIVE / "leak").is_dir(), "local mutation unavailable")
    def test_real_retained_allocations(self):
        root = ARCHIVE / "leak"
        rows = a.samples(a.read(root / "run-001.log"))
        self.assertEqual((rows[39]["live_count"], rows[39]["live_bytes"]), (21, 2688))
        with self.assertRaisesRegex(ValueError, "frame 20: live_bytes 0 -> 128"):
            a.audit(root, "virtio-vga", smoke=True)


if __name__ == "__main__":
    unittest.main()
