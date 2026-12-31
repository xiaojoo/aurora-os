"""Offline controls for the guest serial and independent QEMU evidence."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import virgl_boot as boot


def serial(mode):
    expected = boot.FIXTURE[mode]
    ledger = "((1, 1), 0, 22)"
    rows = [
        ("info", "boot-ok: aurora stage0 serial up"),
        ("ktest", "next t_gpu_virgl"),
        ("info", "gpu-virgl: offered={offered} selected={selected} count={count}".format(**expected)),
    ]
    for i, cap in enumerate(expected["capsets"]):
        rows.append(("info", ("gpu-virgl: index={} id={id} version={version} bytes={bytes} "
                              "sha256={sha256}").format(i, **cap)))
    rows += [
        ("info", f"gpu-virgl: reset=true reclaimed=true before={ledger} after={ledger}"),
        ("test", "t_gpu_virgl -> ok"),
        ("info", "ktests: total=1 passed=1 failed=0 table_invalid=false"),
        ("info", "verdict: PASS"),
        ("exit", "qemu-exit=33"),
    ]
    return "\x1b[01;01H" + "".join(f"[{tag}] 0x{i:08x} {text}\n" for i, (tag, text) in enumerate(rows))


def trace(mode):
    status = "virtio_set_status vdev 0xab val "
    feature = "virtio_gpu_features virgl "
    reset = [status + "0", status + "0", feature + "0"]
    bit = "1" if mode == "gl" else "0"
    rows = reset + [status + "1", status + "3", feature + bit, feature + bit,
                    status + "11", status + "15"]
    if mode == "gl":
        for size in (40, 332, 40, 1432):
            rows.extend(["virtio_queue_notify vdev 0xab n 0 vq 0xcd",
                         f"virtqueue_fill vq 0xcd elem 0xef len {size} idx 0"])
    return "\n".join(rows + reset)


class BootTests(unittest.TestCase):
    def test_both_cards(self):
        for mode in ("gl", "control"):
            for newline in ("\n", "\r\n"):
                result = boot.audit(serial(mode).replace("\n", newline), 33,
                                    [boot.NAME], boot.FIXTURE[mode], trace(mode))
                self.assertEqual(result["errors"], [])
                self.assertTrue(result["gpu_ok"])

    def test_wrong_card_or_elf_or_exit(self):
        for mode, tests, rc in (("control", [boot.NAME], 33), ("gl", [boot.NAME, "extra"], 33),
                                ("gl", [boot.NAME], 35), ("gl", [boot.NAME], -1)):
            self.assertTrue(boot.audit(serial("gl"), rc, tests, boot.FIXTURE[mode], trace("gl"))["errors"])

    def test_corrupt_serial(self):
        good = serial("gl")
        for old, new in [
            ("offered=00000101", "offered=00000102"), ("selected=00000001", "selected=00000000"),
            ("count=2", "count=0"), ("index=0", "index=1"), ("id=2", "id=1"),
            ("version=2", "version=1"), ("bytes=308", "bytes=309"),
            ("sha256=4945", "sha256=4946"), ("sha256=b0bc", "sha256=b0bd"),
            ("reset=true", "reset=false"), ("reclaimed=true", "reclaimed=false"),
            ("0x00000002", "0x00000001"), ("passed=1", "passed=2"),
            ("[test]", "[FAIL]"), ("verdict: PASS", "verdict: FAIL"),
            ("[exit]", "broken\n[exit]"), ("qemu-exit=33\n", "qemu-exit=33"),
            ("boot-ok:", "missing:"),
            *[("after=((1, 1), 0, 22)", "after=" + changed) for changed in
              ["((2, 1), 0, 22)", "((1, 2), 0, 22)", "((1, 1), 1, 22)", "((1, 1), 0, 23)"]],
        ]:
            with self.subTest(old=old, new=new):
                self.assertIn(old, good)
                bad = good.replace(old, new, 1)
                self.assertTrue(boot.audit(bad, 33, [boot.NAME], boot.FIXTURE["gl"], trace("gl"))["errors"])

    def test_device_trace(self):
        good = trace("gl")
        expected = boot.FIXTURE["gl"]
        result = boot.check_trace(boot.SCANOUT_ERROR + "\n" + good, expected)
        self.assertEqual(result["earlier_scanout_errors"], 1)
        self.assertEqual(result["used"], [40, 332, 40, 1432])
        for old, new in [
            ("val 1\n", "val 0\n"), ("val 3\n", "val 1\n"), ("virgl 1", "virgl 0"),
            ("val 11", "val 15"), ("val 15", "val 11"), ("n 0", "n 1"),
            ("0xab n", "0xac n"), ("0xcd elem", "0xce elem"), ("idx 0", "idx 1"),
            ("len 40", "len 39"), ("len 332", "len 331"), ("len 1432", "len 1433"),
            ("val 15", "val 15\n" + boot.SCANOUT_ERROR),
        ]:
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                boot.check_trace(good.replace(old, new, 1), expected)
        for bad in ("", good.rsplit("\n", 1)[0], good + "\nvirtio_gpu_cmd_ctx_submit"):
            with self.assertRaises(ValueError):
                boot.check_trace(bad, expected)
        with self.assertRaises(ValueError):
            boot.check_trace(good.replace("virgl 1", "virgl 0"), boot.FIXTURE["control"])

    def test_wrong_disk_and_mixed_tests_rejected_before_boot(self):
        with TemporaryDirectory() as d, patch.object(boot.esp_image, "read_back") as read, \
                patch.object(boot.aurora, "ktests_in_elf") as tests:
            image = Path(d) / "image"
            elf = Path(d) / "kernel"
            image.write_bytes(b"")
            elf.write_bytes(b"kernel")
            read.return_value = {"/boot/aurora.bin": b"other"}
            with self.assertRaisesRegex(ValueError, "differs"):
                boot.boot_identity(image, elf)
            tests.assert_not_called()
            read.return_value = {"/boot/aurora.bin": elf.read_bytes()}
            for tests.return_value in ([], [boot.NAME, boot.NAME], [boot.NAME, "t_gpu_scanout"]):
                with self.assertRaisesRegex(ValueError, "isolated"):
                    boot.boot_identity(image, elf)
