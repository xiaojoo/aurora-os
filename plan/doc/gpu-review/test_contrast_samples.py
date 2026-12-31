"""Corrupt individual counter, serial and history observations."""
import unittest
from unittest.mock import patch

from contrast_samples import parse_samples
from test_audit_soak import disk, record


def fixture(reuse=True, quiet=True):
    seq = 0
    output = []
    root = 19 if reuse else 57

    def frame(n, values):
        nonlocal seq
        seq += 1
        output.append(record(n, seq=seq).rstrip() + f" | {int(reuse)} {int(quiet)} {values}\n")

    def tick(save):
        nonlocal seq
        for port in [5] * root + [4] * (3 + 6 * save):
            seq += 1
            output.append(disk(seq, port=port))
        if save:
            for digest in (6, 7):
                seq += 1
                output.append(disk(seq, "35", 4).replace("e00000000035", "e00000500035")
                              .replace("哈希=0x0000000000000000", f"哈希=0x{digest:016x}"))

    # One tick before the first completion must not be billed as AHCI activity.
    frame(1, "1 0 0 0 0 0 0 0 0 0")
    if not quiet:
        tick(True)
    skipped = root + 11 if quiet else 0
    frame(2, f"2 1 9 2 {root} 0 80 7 0 {skipped}")
    tick(False)
    frame(3, f"3 1 12 2 {2*root} 0 80 7 0 {skipped}")
    return "".join(output)


@patch("contrast_samples.END", 2)
class ContrastSamples(unittest.TestCase):
    def test_all_arms_and_real_write_observations(self):
        for reuse in (True, False):
            for quiet in (True, False):
                with self.subTest(reuse=reuse, quiet=quiet):
                    rows = parse_samples(fixture(reuse, quiet), reuse, quiet)
                    self.assertEqual(rows[1]["ticks"] - rows[0]["ticks"], 1)
                    self.assertEqual(rows[1]["saves"], 1)
                    self.assertEqual(rows[1]["ahci"]["4", "write"], 2)
                    self.assertEqual(rows[1]["ahci"]["5", "read"], 19 if reuse else 57)
                    self.assertEqual(len(rows[1]["writes"]), 1 if quiet else 2)
                    self.assertEqual(rows[1]["writes"][-1], ("4", 80, 7))
                    self.assertEqual(rows[1]["omitted"], rows[2]["omitted"])
                    self.assertEqual(rows[2]["ahci"]["4", "read"], 3)

    def test_reject_corrupt_fields(self):
        good = fixture()
        for old, new in [
                ("| 1 1 2", "| 1 0 2"), ("| 1 1 2", "| 0 1 2"),
                ("| 1 1 2", "| 1 1"), ("| 1 1 2", "| 1 1 0"),
                ("1 0 0 0 0 0", "1 0 1 0 0 0"), ("2 1 9", "2 2 9"),
                ("9 2 19", "9 2 57"), ("9 2 19", "9 1 19"), ("9 2 19", "8 2 19"),
                ("19 0 80", "19 1 80"), ("19 0 80", "19 0 81"),
                ("7 0 30", "7 1 30"), ("7 0 30", "7 0 29"),
                ("38 0 80 7", "38 0 80 6"), ("38 0 80 7 0 30", "38 0 80 7 0 31"),
                ("80 7", f"80 {2**64}"), ("0x00000002 ", "0x00000003 ")]:
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                parse_samples(good.replace(old, new, 1), True, True)

    def test_restored_lines_required_and_suppressed_lines_forbidden(self):
        good = fixture()
        with self.assertRaisesRegex(ValueError, "serial counts"):
            parse_samples(good.replace("取证 口5", "取证 口4", 1), True, True)
        with self.assertRaisesRegex(ValueError, "serial counts"):
            parse_samples(fixture(quiet=False).replace("| 1 0 ", "| 1 1 ")
                          .replace("80 7 0 0", "80 7 0 30"), True, True)
        with self.assertRaisesRegex(ValueError, "UI tail"):
            parse_samples("\n".join(good.splitlines()[:2]), True, True)
        with self.assertRaisesRegex(ValueError, "after window"):
            parse_samples("".join(good.splitlines(True)[:2]) +
                          record(3).rstrip() + " | 1 1 2 1 9 2 19 0 80 7 0 30", True, True)

    def test_logged_write_location_and_final_hash(self):
        good = fixture(quiet=False)
        for old, new in [("e00000500035", "e00000510035"), ("0007 编程", "0008 编程")]:
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, "history write"):
                parse_samples(good.replace(old, new, 1), True, False)
