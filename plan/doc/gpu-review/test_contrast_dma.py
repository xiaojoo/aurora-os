"""Synthetic QEMU block traces, including shifts across scanout boundaries."""
from collections import Counter
import unittest

from contrast_dma import check_dma


def request(disk, sector, direction=0):
    return f"dma_blk_io dbs=0x{sector:x}f bs=0x{disk} offset={sector * 512} to_dev={direction}\n"


def bind(resource):
    return (f"virtio_gpu_cmd_res_xfer_toh_2d res 0x{resource}\n"
            f"virtio_gpu_cmd_set_scanout id 0, res 0x{resource}, w 1280, h 800, x 0, y 0\n"
            f"virtio_gpu_cmd_res_flush res 0x{resource}, w 1280, h 800, x 0, y 0\n")


ATTACH = "virtio_gpu_cmd_res_back_attach res 0x3\n"
ROOT = "".join(request(5, i) for i in (0, 1, 6, 1064, 1066, 1067, 32, 1068, *range(66762, 66773)))
RW = "".join(request(4, i) for i in (0, 1, 6))
SAVE = RW + request(4, 66) + (request(4, 80) + request(4, 80, 1)) * 2
BOOT = bind(1) + request(1, 10) + ATTACH + request(1, 22) + bind(3)


def row(root=0, reads=0, writes=0, *, copies=1):
    sectors = (0, 1, 6, 1064, 1066, 1067, 32, 1068, *range(66762, 66773))
    tick = [("5", s, False) for s in sectors] * copies + [("4", s, False) for s in (0, 1, 6)]
    save = [("4", s, False) for s in (0, 1, 6, 66)] + [("4", 80, False), ("4", 80, True)] * 2
    commands = []
    for i in range(root // (19 * copies)):
        commands.extend(tick)
        if i < writes // 2:
            commands.extend(save)
    return dict(ahci=Counter({("5", "read"): root, ("4", "read"): reads, ("4", "write"): writes}),
                commands=commands)


class ContrastDmaTests(unittest.TestCase):
    def test_same_counts_cannot_hide_serial_reordering(self):
        trace = BOOT + ROOT + RW + SAVE + bind(1) + ROOT + RW + SAVE + bind(3)
        for quiet, index in ((False, 1), (False, 2), (True, 2)):
            rows = [row(), row(19, 9, 2), row(19, 9, 2)]
            if quiet:
                rows[1]["commands"] = []

            def check():
                return check_dma(trace, rows, 1, 2, True, quiet=quiet, tail_reads=[])

            self.assertEqual(check()["commands"], 30)
            original = rows[index]["commands"]
            for i, j in [(0, 1), (18, 19), (21, 25), (26, 27)]:
                with self.subTest(quiet=quiet, flip=index+1, request=i+1):
                    changed = original.copy()
                    changed[i], changed[j] = changed[j], changed[i]
                    rows[index]["commands"] = changed
                    with self.assertRaisesRegex(ValueError, f"flip {index+1}: .*request {i+1}$"):
                        check()
            for bad in ([], original[:-1], original * 2):
                rows[index]["commands"] = bad
                with self.assertRaisesRegex(ValueError, "serial"):
                    check()
            rows[index]["commands"] = original
            self.assertEqual(check()["commands"], 30)

    def test_same_counts_cannot_move_save_to_next_tick(self):
        tick = ROOT + RW
        rows = [row(), row(38, 12, 2)]
        self.assertEqual(check_dma(BOOT + tick + SAVE + tick + bind(1), rows, 1, 2, True)["ticks"], 2)
        with self.assertRaisesRegex(ValueError, "flip 2: .*request 23"):
            check_dma(BOOT + tick * 2 + SAVE + bind(1), rows, 1, 2, True)

    def test_reads_in_flight_belong_to_the_pending_flip(self):
        xfer, scan, flush = bind(1).splitlines(keepends=True)
        prefix = BOOT + xfer * 2 + scan + flush
        tick = ROOT + RW
        rows = [row(), row(19, 3), row()]
        trace = prefix + tick + flush + bind(3)
        result = check_dma(trace, rows, 1, 3, True)
        self.assertEqual(result["before_final_flush"], {2: 22})
        for bad in (prefix + flush + tick + bind(3), prefix + tick + bind(3),
                    prefix + flush + tick + flush + bind(3),
                    BOOT + xfer + scan + flush + tick + flush + bind(3)):
            with self.assertRaises(ValueError):
                check_dma(bad, rows, 1, 3, True)

    def test_shutdown_reads_are_independent_of_measured_counts(self):
        trace = BOOT + ROOT + RW + bind(1) + bind(3)
        rows = [row(), row(19, 3), row()]

        def audit(extra, lines, partial=False):
            return check_dma(trace + extra, rows, 1, 2, True, tail_reads=lines, partial_read=partial)

        first = request(5, 0)
        self.assertTrue(audit(first, [], True)["tail"]["partial_line"])
        self.assertEqual(audit(first + request(5, 1), [("5", 0)])["commands"], 22)
        for extra, lines, partial in (("", [], True), (first, [("4", 0)], False),
                                      (first * 2, [], False), (request(5, 0, 1), [], True),
                                      (request(4, 0), [], True), (ROOT + RW, [], False)):
            with self.assertRaisesRegex(ValueError, "after final"):
                audit(extra, lines, partial)

    def test_count_only_requested_interval_and_multiple_ticks(self):
        for copies in (1, 3):
            r = 19 * copies
            tick = ROOT * copies + RW
            trace = BOOT + tick + bind(1) + bind(3) + tick + SAVE + tick + bind(1) + request(4, 9)
            rows = [row(), row(r, 3, copies=copies), row(), row(2 * r, 12, 2, copies=copies)]
            self.assertEqual(check_dma(trace, rows, 2, 4, copies == 1),
                             dict(commands=2 * r + 14, root_reads=2 * r, rw_reads=12,
                                  history_writes=2, ticks=2))
            with self.assertRaises(ValueError):
                check_dma(trace, rows, 2, 4, copies != 1)
            with self.assertRaisesRegex(ValueError, "flip 2"):
                check_dma(trace.replace(tick, "", 1), rows, 2, 4, copies == 1)

    def test_mutated_request_cannot_pass_on_unchanged_counts(self):
        good = ROOT + RW + SAVE
        for bad in (good.replace("bs=0x4", "bs=0x5"), good.replace("bs=0x5", "bs=0x1", 1),
                    good.replace("offset=512 ", "offset=513 ", 1),
                    good.replace("to_dev=1", "to_dev=0", 1), good.replace("dbs=", "", 1),
                    good.replace(request(4, 80, 1), request(4, 81, 1), 1),
                    good.replace(request(4, 80, 1), "", 1), good + request(5, 0)):
            with self.subTest(bad=bad[-80:]), self.assertRaisesRegex(ValueError, "flip 2"):
                check_dma(BOOT + bad + bind(1), [row(), row(19, 9, 2)], 1, 2, True)

    def test_missing_duplicate_and_shifted_boundaries(self):
        tick = ROOT + RW
        rows = [row(), row(19, 3), row()]
        trace = BOOT + tick + bind(1) + bind(3)
        for bad in (trace.replace(ATTACH, ""), trace + ATTACH, trace.replace(bind(3), ""),
                    trace.replace(tick + bind(1), bind(1) + tick), trace.replace(bind(1), bind(3)),
                    trace.replace(tick, "")):
            with self.assertRaises(ValueError):
                check_dma(bad, rows, 1, 3, True)
        with self.assertRaisesRegex(ValueError, "incomplete"):
            check_dma(trace, rows, 2, 3, True)
        with self.assertRaisesRegex(ValueError, "interval"):
            check_dma(trace, rows, 1, 4, True)
        with self.assertRaisesRegex(ValueError, "disagree"):
            check_dma(trace, [row(), row(19, 4), row()], 1, 3, True)
