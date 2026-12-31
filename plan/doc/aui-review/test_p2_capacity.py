"""Check the archived two_clients --budget stdout, or pass a fresh report path."""

from pathlib import Path
import sys
import unittest


REPORT = Path(__file__).with_name("p2-capacity.txt")
# Independent of the example's footprint(). Each view consists of 64-page
# segments mapped in groups of 16. Each process also maps three startup pages.
TIERS = (
    (240, 320, "check existing usage"),
    (640, 480, "service exceeds limit"),
    (1280, 800, "one surface exceeds limit"),
)


def check_report(report):
    lines = [" ".join(line.split()) for line in report.splitlines() if line.strip()]
    assumptions = [
        "Static estimates only. Two clients, two slots each, one same-size output.",
        "Each process includes 3 startup pages. The service total includes output.",
        "Each task has 48 owned slots including existing resources.",
        "Check spare slots on both parent and child. Job counts shared mappings twice.",
        "Current chunked mapping uses a fixed 240x320 program and address layout.",
        "Proposed aggregate mapping needs one owner per full view.",
        "Proposed windowed mapping unmaps before remapping at most 16 pages per view.",
    ]
    if lines[:len(assumptions)] != assumptions:
        raise ValueError("changed assumptions or missing static estimate label")
    rows = lines[len(assumptions):]
    if len(rows) != 7 * len(TIERS):
        raise ValueError("expected the assumptions and exactly three complete tables")
    for index, (width, height, limit) in enumerate(TIERS):
        size = f"{width}x{height}"
        pages = len(range(0, width * height * 4, 4096))
        blocks = sum(len(range(0, min(64, pages - start), 16)) for start in range(0, pages, 64))
        # Four shared sources plus one output. Only the old kernel path uses
        # two private KBuf allocations per window, each rounded separately.
        snapshots = 4 * (1 << (pages - 1).bit_length())
        job = 9 + 9 * pages
        client, service = 3 + 2 * pages, 3 + 5 * pages
        expected = (
            f"{size} pages/surface={pages} blocks/surface={blocks} physical surface pages={5 * pages}",
            f"Optional kernel snapshot and staging pages outside Job={snapshots}",
            "scheme each client service output Job owned limit",
            "pages/items pages/items pages/items pages",
            f"chunked {client}/{3 + 2 * blocks} {service}/{3 + 5 * blocks} {pages}/{blocks} {job} {limit}",
            f"aggregate {client}/5 {service}/8 {pages}/1 {job} check existing usage",
            "windowed 35/5 83/8 16/1 153 check existing usage",
        )
        for actual, want in zip(rows[7 * index:7 * (index + 1)], expected, strict=True):
            if actual != want:
                raise ValueError(f"{size} expected {want!r}, got {actual!r}")


class CapacityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.report = REPORT.read_text(encoding="utf-8")

    def test_three_static_tiers(self):
        check_report(self.report)

    def test_drift_in_mapping_limits_and_accounting(self):
        for old, new in (
            ("Static estimates only.", "Measured."), ("48 owned slots", "49 owned slots"),
            ("Proposed aggregate", "Current aggregate"), ("Proposed windowed", "Current windowed"),
            ("3 startup pages", "0 startup pages"), ("at most 16 pages", "at most 64 pages"),
            ("603/41", "603/40"), ("1503/98", "1503/79"), ("300/19", "300/18"),
            ("service exceeds limit", "check existing usage"), ("one surface exceeds limit", "OK"),
            ("physical surface pages=1500", "physical surface pages=2700"),
            ("outside Job=2048", "outside Job=1200"), ("2709", "4757"),
            ("5003/8 ", "5003/318 "), ("83/8 ", "67/7 "),
        ):
            with self.subTest(old=old):
                self.assertIn(old, self.report)
                with self.assertRaises(ValueError):
                    check_report(self.report.replace(old, new, 1))

    def test_incomplete_or_duplicated_tiers(self):
        lines = self.report.splitlines(keepends=True)
        row = next(line for line in lines if line.startswith("chunked"))
        for replacement in ("", row * 2):
            with self.assertRaises(ValueError):
                check_report(self.report.replace(row, replacement, 1))
        with self.assertRaises(ValueError):
            check_report(self.report.replace("640x480", "240x320"))


if __name__ == "__main__":
    if len(sys.argv) > 1 and not sys.argv[1].startswith("-"):
        REPORT = Path(sys.argv.pop(1))
    unittest.main()
