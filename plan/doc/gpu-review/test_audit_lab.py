"""Exercise the offline audit on in-memory copies of real QEMU captures."""

import unittest
from unittest.mock import patch

import audit_lab as lab


VGA = "virtio-vga"
PCI = "virtio-gpu-pci"
LAB = lab.ARCHIVE / lab.RUNS["kvm"]
TCG = lab.ARCHIVE / lab.RUNS["tcg"]
# These captures predate the G7 control queue. Reconstruct the original
# probe from the pinned G6 files and still check every lab.sha256 row.
SOURCE = lab.ARCHIVE / "review-OBzZrKjt/source"


class LabTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.serial = (LAB / VGA / "serial.log").read_text(encoding="utf-8")
        cls.host = (LAB / f"{VGA}.out").read_text(encoding="utf-8")
        cls.trace = (LAB / VGA / "trace.log").read_text(encoding="ascii")
        cls.fw = (LAB / PCI / "trace.log").read_text(encoding="ascii")

    def test_archived_captures(self):
        with patch("builtins.print"):
            lab.check_matrix(lab.ARCHIVE, SOURCE)

    def test_tcg_cannot_stand_in_for_kvm(self):
        serial = (TCG / VGA / "serial.log").read_text(encoding="utf-8")
        for log, accel in ((serial, "kvm"), (self.serial, "tcg"),
                           (serial.replace("signature=[84", "signature=[75"), "tcg")):
            with self.subTest(accel=accel), self.assertRaisesRegex(ValueError, "accelerator"):
                lab.check_serial(VGA, log, self.host, accel)

    def test_mismatched_runs(self):
        for first, second in ((("a", "disk"), ("b", "disk")), (("a", "disk"), ("a", "other"))):
            with patch.object(lab, "audit", side_effect=[first, second]), \
                    self.assertRaisesRegex(ValueError, "different boot images"):
                lab.check_matrix(lab.ARCHIVE, SOURCE)

    def test_missing_or_wrong_boot_evidence(self):
        original = lab.Path.read_text
        for name, error in (("status.txt", "nonzero"), ("boot.sha256", "boot ELF"), ("disk.digest", "digest")):
            def mutate(path, **kwargs):
                return "invalid" if path.name == name else original(path, **kwargs)

            with self.subTest(name=name), patch.object(lab.Path, "read_text", mutate), \
                    patch("builtins.print"), self.assertRaisesRegex(ValueError, error):
                lab.audit(TCG, "tcg", SOURCE)

    def test_probe_and_archived_script_must_match(self):
        original = lab.Path.read_bytes

        def change_capture(path):
            return b"wrong" if path == TCG / "probe.py" else original(path)

        with patch.object(lab.Path, "read_bytes", change_capture), \
                patch("builtins.print"), self.assertRaisesRegex(ValueError, "different probe"):
            lab.audit(TCG, "tcg", SOURCE)

    def test_archived_driver_change_rejected(self):
        original = lab.Path.read_bytes
        control = SOURCE / "kernel/src/driver/virtio/gpu/control.rs"

        def change_driver(path):
            data = original(path)
            return data + b"\n" if path == control else data

        with patch.object(lab.Path, "read_bytes", change_driver), \
                self.assertRaisesRegex(ValueError, "mismatch .*control.rs"):
            lab.audit(TCG, "tcg", SOURCE)

    def test_source_manifest_rejects_missing_rows_and_different_probe(self):
        manifest = (LAB / "lab.sha256").read_text(encoding="ascii")
        source = lab.REPO
        with self.assertRaisesRegex(ValueError, "incomplete"):
            lab.check_sources(source, manifest.split("\n", 1)[1], b"")
        # This test does not need the source tree matching the archived build.
        with patch.object(lab.Path, "read_bytes", return_value=b"") as read:
            fake = manifest.splitlines()
            fake[0] = lab.sha256(b"").hexdigest() + "  kernel/src/main.rs"
            with self.assertRaisesRegex(ValueError, "display/output.rs"):
                lab.check_sources(source, "\n".join(fake), b"bad probe")
            self.assertEqual(read.call_count, 2)

    def test_conflicting_image(self):
        info = (LAB / "image-info.txt").read_text(encoding="utf-8")
        build = (LAB / "lab-image.out").read_text(encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "image-info"):
            lab.image_id(info.replace("424c", "424b"), build)

    def test_serial_device_and_sequence(self):
        for old, new in (("kvm=true", "kvm=false"), ("03000001", "03800001"),
                         ("0x00000039", "0x0000003a"), ("[info]", "[panic]")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                lab.check_serial(VGA, self.serial.replace(old, new, 1), self.host)

    def test_guest_failures_even_if_host_echo_matches(self):
        for old, new in (("2068", "2069"), ("reset=Ok(())", "reset=Err(InvalidResource)"),
                         ("after=((0, 0)", "after=((0, 1)"), ("hold=10000", "hold=1000"),
                         ("run=Ok(())", "run=Err(Unavailable)"), ("qemu-exit=33", "qemu-exit=35")):
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, "serial:"):
                lab.check_serial(VGA, self.serial.replace(old, new), self.host.replace(old, new))

    def test_mismatched_host_receipts(self):
        for old, new in (("QMP 1 OK", "QMP 1 failed"), ("exit 33", "exit 35"),
                         ("19999", "19998"), (VGA, PCI), ("hold=1", "hold=2")):
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, "host:"):
                lab.check_serial(VGA, self.serial, self.host.replace(old, new, 1))

    def test_firmware_prefix(self):
        for old, new in (("w 193", "w 1290"), ("w 193", "w 0"), ("ps2_read_data", "unexpected"),
                         ("res_xfer_toh_2d res 0x2", "res_xfer_toh_2d res 0x1")):
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, "trace:"):
                lab.check_trace(PCI, self.fw.replace(old, new, 1))
        with self.assertRaisesRegex(ValueError, "trace:1 "):
            lab.check_trace(PCI, self.trace)

    def test_missing_spare_or_wrong_cursor(self):
        for old, new in (("back_attach res 0x3", "back_attach res 0x1"),
                         ("x 650", "x 649"), ("move, res 0x2", "move, res 0x3")):
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, "trace:"):
                lab.check_trace(VGA, self.trace.replace(old, new, 1))

    def test_bad_batch_identified(self):
        for old, new, batch in (("res 0x3, w 1280", "res 0x1, w 1280", 1),
                                ("x 900, y 350", "x 200, y 350", 2),
                                ("x 200, y 350", "x 201, y 350", 2)):
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, f"batch {batch}:"):
                lab.check_trace(VGA, self.trace.replace(old, new, 1))

    def test_missing_last_repair(self):
        with self.assertRaisesRegex(ValueError, "batch 10000: .*x 200, y 350, got <EOF>"):
            lab.check_trace(VGA, self.trace.rsplit("\n", 2)[0] + "\n")

    def test_trailing_and_truncated_trace(self):
        for bad in (self.trace + "partial", self.trace + "unexpected\n", self.trace[:-1]):
            with self.subTest(tail=bad[-12:]), self.assertRaisesRegex(ValueError, "trace:"):
                lab.check_trace(VGA, bad)

    def test_pixels_and_image_shape(self):
        for frame, x, y in ((0, 1279, 799), (1, 900, 350), (10_000, 200, 350), (10_000, 900, 350)):
            with self.subTest(frame=frame, x=x):
                data = bytearray((LAB / VGA / f"{frame}.ppm").read_bytes())
                data[16 + (y * 1280 + x) * 3] ^= 1
                with self.assertRaisesRegex(ValueError, rf"\({x},{y}\)"):
                    lab.check_ppm(frame, data)
                with self.assertRaisesRegex(ValueError, "size"):
                    lab.check_ppm(frame, data[:-1])


if __name__ == "__main__":
    unittest.main()
