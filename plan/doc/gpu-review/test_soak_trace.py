"""Positive and mutated device traces, independent of local build archives."""

from pathlib import Path
import tempfile
import unittest

from soak_trace import check_soak_trace


FULL = "w 1280, h 800, x 0, y 0"
SMALL = "w 2, h 3, x 1278, y 797"
XFER = "virtio_gpu_cmd_res_xfer_toh_2d res 0x{}\n"
BIND = "virtio_gpu_cmd_set_scanout id 0, res 0x{}, " + FULL + "\n"
FLUSH = "virtio_gpu_cmd_res_flush res 0x{}, {}\n"
MOVE = "virtio_gpu_update_cursor scanout 0, x 641, y 400, move, res 0x2\n"
UPDATE = MOVE.replace("move", "update")
BOOT = """virtio_gpu_cmd_res_create_2d res 0x1, fmt 0x2, w 1280, h 800
virtio_gpu_cmd_res_back_attach res 0x1
virtio_gpu_cmd_res_xfer_toh_2d res 0x1
virtio_gpu_cmd_set_scanout id 0, res 0x1, w 1280, h 800, x 0, y 0
virtio_gpu_cmd_res_flush res 0x1, w 1280, h 800, x 0, y 0
virtio_gpu_cmd_res_create_2d res 0x2, fmt 0x1, w 64, h 64
virtio_gpu_cmd_res_back_attach res 0x2
virtio_gpu_cmd_res_xfer_toh_2d res 0x2
virtio_gpu_update_cursor scanout 0, x 640, y 400, update, res 0x2
virtio_gpu_cmd_res_xfer_toh_2d res 0x1
virtio_gpu_cmd_res_flush res 0x1, w 1280, h 800, x 0, y 0
virtio_gpu_cmd_res_create_2d res 0x3, fmt 0x2, w 1280, h 800
virtio_gpu_cmd_res_back_attach res 0x3
"""
FIRMWARE = """virtio_gpu_cmd_res_create_2d res 0x1, fmt 0x2, w 640, h 480
virtio_gpu_cmd_res_back_attach res 0x1
virtio_gpu_cmd_set_scanout id 0, res 0x1, w 640, h 480, x 0, y 0
virtio_gpu_cmd_res_create_2d res 0x2, fmt 0x2, w 1280, h 800
virtio_gpu_cmd_res_back_attach res 0x2
virtio_gpu_cmd_set_scanout id 0, res 0x2, w 1280, h 800, x 0, y 0
virtio_gpu_cmd_res_flush res 0x2, w 1280, h 800, x 0, y 0
""" + XFER.format(2) + FLUSH.format(2, SMALL)


def flip(slot, rect=SMALL, count=1):
    return XFER.format(slot) * count + BIND.format(slot) + FLUSH.format(slot, rect) * count


FIRST = flip(3, FULL)
TRACE = BOOT + FIRST + flip(1, count=2) + flip(3)
DOCS = MOVE.replace("641, y 400", "222, y 168")
DOWNLOADS = MOVE.replace("641, y 400", "222, y 203")
ROWS = [dict(x=222, y=y) for y in (168, 203, 168)]
SIDEBAR = "w 208, h 69, x 166, y 151"
HOVER = BOOT + FIRST + DOWNLOADS + flip(1, SIDEBAR) + DOCS + flip(3, SIDEBAR)


class SoakTraceTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "trace.log"

    def check(self, data=TRACE, end=3, **kwargs):
        self.path.write_bytes(data.encode("ascii"))
        return check_soak_trace(self.path, end=end, **kwargs)

    def test_interval_counts_complete_flips_not_rectangles(self):
        self.assertEqual(self.check(TRACE + flip(1, FULL), start=1, total=4), dict(
            flips=2, rectangles=3, pixels=18, res1=1, res3=1, full=0, partial=3,
            total_flips=4, total_rectangles=5, cursor_moves=0, cursor_updates=0))
        self.assertEqual(self.check()["pixels"], 1280 * 800 + 18)

    def test_long_run_with_a_warmup_frame(self):
        with self.path.open("wb") as stream:
            stream.write((BOOT + FIRST).encode("ascii"))
            pair = (flip(1, count=2) + flip(3)).encode("ascii")
            for _ in range(5000):
                stream.write(pair)
        stats = check_soak_trace(self.path, start=1, end=10_001, total=10_001)
        self.assertEqual((stats["res1"], stats["res3"], stats["rectangles"]), (5000, 5000, 15000))
        with self.assertRaisesRegex(ValueError, "10002"):
            check_soak_trace(self.path, start=2, end=10_002)

    def test_firmware_excluded_and_checked(self):
        pci = "virtio-gpu-pci"
        self.assertEqual(self.check(FIRMWARE + TRACE, board=pci), self.check())
        for prefix, board in [("", pci), (FIRMWARE, "virtio-vga"),
                              (FIRMWARE.replace("x 1278", "x 1279"), pci)]:
            with self.subTest(board=board), self.assertRaises(ValueError):
                self.check(prefix + TRACE, board=board)

    def test_interleaved_cursor_input_and_timestamps(self):
        data = TRACE.replace(BIND.format(3), MOVE + "ps2_read_data 0x12\n" + BIND.format(3))
        data += XFER.format(2) + UPDATE
        data = "".join("2026-12-31T23:00:00.123456Z 7@12.3:" + event + "\r\n"
                       for event in data.splitlines())
        self.assertEqual(self.check(data), dict(self.check(), cursor_moves=2, cursor_updates=1))

    def test_hover_uses_position_at_first_transfer_in_measurement(self):
        # The next cursor move may arrive while the current batch is in flight.
        batch = flip(1, SIDEBAR)
        data = HOVER.replace(batch + DOCS, batch.replace(BIND.format(1), DOCS + BIND.format(1)))
        data += MOVE + flip(1)
        self.assertEqual(self.check(data, start=1, hover_rows=ROWS), self.check(data, start=1))
        late = HOVER.replace(DOWNLOADS, "").replace(DOCS, "") + DOWNLOADS + DOCS
        with self.assertRaisesRegex(ValueError, "flip 2.*cursor"):
            self.check(late, start=1, hover_rows=ROWS)
        with self.assertRaisesRegex(ValueError, "guest positions"):
            self.check(HOVER, start=1, hover_rows=ROWS[:-1])
        self.assertEqual(self.check(HOVER, start=1, hover_rows=ROWS)["flips"], 2)

    def test_hover_flush_union_cannot_leave_a_gap(self):
        # Two strips cover the sidebar. The extra small flush is unrelated.
        split = (XFER.format(1) * 3 + BIND.format(1)
                 + FLUSH.format(1, "w 104, h 69, x 270, y 151")
                 + FLUSH.format(1, SMALL)
                 + FLUSH.format(1, "w 104, h 69, x 166, y 151"))
        data = HOVER.replace(flip(1, SIDEBAR), split).replace(flip(3, SIDEBAR), flip(3, FULL))
        for bad in (data.replace("w 104", "w 103", 1), data.replace("h 69", "h 68", 1),
                    data.replace("x 270", "x 269", 1),
                    data.replace("x 166", "x 167", 1), HOVER.replace(SIDEBAR, SMALL)):
            with self.subTest(bad=bad[-180:]), self.assertRaisesRegex(ValueError, "flip 2.*FLUSH"):
                self.check(bad, start=1, hover_rows=ROWS)
        self.assertEqual(self.check(data, start=1, hover_rows=ROWS)["rectangles"], 4)

    def test_no_sidebar_requirement_without_a_hover_change(self):
        data = HOVER.replace(DOCS, "").replace(flip(3, SIDEBAR), flip(3))
        self.assertEqual(self.check(data, start=1, hover_rows=ROWS[:2] + [ROWS[1]])["flips"], 2)

    def test_bad_interval_board_and_missing_local_updates(self):
        for args in [dict(start=-1), dict(start=3), dict(end=3.5), dict(total=2),
                     dict(total=4), dict(end=4), dict(board="std-vga")]:
            with self.subTest(args=args), self.assertRaises(ValueError):
                self.check(**args)
        with self.assertRaisesRegex(ValueError, "local desktop"):
            self.check(TRACE + flip(1, FULL), start=3, end=4)

    def test_setup_and_first_flip(self):
        for startup in [BOOT.replace("attach res 0x3", "attach res 0x1") + FIRST,
                        BOOT.replace("w 64,", "w 63,") + FIRST,
                        BOOT + flip(3), BOOT + flip(3, FULL, 2), BOOT + flip(1, FULL)]:
            with self.subTest(startup=startup[-90:]), self.assertRaises(ValueError):
                self.check(startup + flip(1) + flip(3), start=1)

    def test_batch_limit_and_command_order(self):
        self.assertEqual(self.check(BOOT + FIRST + flip(1, count=16) + flip(3))["rectangles"], 18)
        for bad in [flip(1, count=17), flip(1, count=0), flip(3),
                    XFER.format(1) + flip(1), flip(1) + FLUSH.format(1, SMALL),
                    flip(1).replace("id 0", "id 1"), flip(1).replace(FULL, SMALL),
                    flip(1).replace("flush res 0x1", "flush res 0x3"),
                    flip(1).replace(BIND.format(1), BIND.format(1) * 2),
                    flip(1).replace(BIND.format(1), XFER.format(2) + UPDATE + BIND.format(1))]:
            with self.subTest(bad=bad[:120]), self.assertRaises(ValueError):
                self.check(BOOT + FIRST + bad + flip(3))

    def test_bad_geometry(self):
        for rect in ["w 0", "h 0", "x 1279", "y 798"]:
            key = next(part for part in SMALL.split(", ") if part[0] == rect[0])
            with self.subTest(rect=rect), self.assertRaisesRegex(ValueError, "bounds"):
                self.check(TRACE.replace(SMALL, SMALL.replace(key, rect)))

    def test_corrupt_tail_cannot_hide_beyond_measurement(self):
        for bad in [TRACE[:-1], TRACE + "\n", TRACE + "bad\n", TRACE + "x" * 600 + "\n",
                    TRACE + flip(1).split(FLUSH.format(1, SMALL))[0],
                    TRACE + flip(1)[:-1], TRACE + XFER.format(2), TRACE + UPDATE,
                    TRACE + MOVE.replace("641", "1280"), TRACE + MOVE.replace("0x2", "0x1")]:
            with self.subTest(tail=bad[-100:]), self.assertRaises(ValueError):
                self.check(bad)
        with self.assertRaisesRegex(ValueError, "exactly 3"):
            self.check(TRACE + flip(1), total=3)


if __name__ == "__main__":
    unittest.main()
