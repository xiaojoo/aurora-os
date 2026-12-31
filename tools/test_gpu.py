#!/usr/bin/env python3
"""Host-only GPU instrument tests. No emulator or kernel image is needed."""
from __future__ import annotations

import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import aurora
import gpu_matrix as matrix
import gpu_probe as probe
import gpu_scanout as live
import gpu_screenshot as shot


def card(model: str = "virtio-gpu-pci") -> dict:
    vendor, device, code, sizes = {
        "std-vga": (0x1234, 0x1111, 0x0300, {0: 16777216, 2: 4096}),
        "virtio-vga": (0x1af4, 0x1050, 0x0300, {0: 8388608, 2: 16384, 4: 4096}),
        "virtio-gpu-pci": (0x1af4, 0x1050, 0x0380, {1: 4096, 4: 16384}),
    }[model]
    return {
        "bus": 0, "slot": 2, "function": 0, "qdev_id": "aurora-gpu",
        "id": {"vendor": vendor, "device": device}, "class_info": {"class": code},
        "regions": [{"type": "memory", "bar": index, "address": -1, "size": size}
                    for index, size in sizes.items()],
    }


class MatrixTests(unittest.TestCase):
    def test_one_named_device_per_config(self):
        for name in matrix.BY_NAME:
            args = matrix.qemu_extra(name)
            self.assertEqual(args[:3], ["-vga", "none", "-device"])
            self.assertEqual(args[3], ("VGA" if name == "std-vga" else name) + ",id=aurora-gpu")
            self.assertEqual(args[4:], ["-display", "gtk,gl=on"] if name == "virtio-gpu-gl-pci" else [])
        with self.assertRaises(ValueError):
            matrix.qemu_extra("unknown")

    @patch.object(matrix.subprocess, "run")
    def test_gl_requires_the_configured_model_and_backend(self, run):
        for gpu, display, rc, expected in (
            ("virtio-gpu-gl-pci", "gtk", 0, (True, True)),
            ("virtio-vga-gl", "sdl", 0, (False, False)),
            ("virtio-gpu-gl-pci", "gtk", 1, (False, False)),
        ):
            run.side_effect = [subprocess.CompletedProcess([], rc, f'name "{gpu}", bus PCI', ""),
                               subprocess.CompletedProcess([], rc, f"Available display types:\n{display}\n", "")]
            report = matrix.virgl_environment("mock-qemu")
            self.assertEqual((report["device_available"], report["display_available"]), expected)


class ProbeTests(unittest.TestCase):
    def validate(self, *devices, model="virtio-gpu-pci"):
        return probe.validate_gpu(probe.parse_query_pci([{"bus": 0, "devices": devices}]), model)

    def test_all_basic_adapters_and_unrelated_devices(self):
        for name in ("std-vga", "virtio-vga", "virtio-gpu-pci"):
            bridge = {"class_info": {"class": 0x0600}, "pci_bridge": {"devices": [card(name)]}}
            self.assertEqual(self.validate({"class_info": {"class": 0x0200}}, bridge, model=name), [])

    def test_absent_and_duplicate_including_bridge(self):
        self.assertTrue(self.validate())
        bridge = {"class_info": {"class": 0x0604}, "pci_bridge": {"devices": [card()]}}
        self.assertIn("multiple display", self.validate(card(), bridge)[0])

    def test_same_id_wrong_class_and_wrong_device(self):
        self.assertTrue(self.validate(card("virtio-vga")))
        self.assertTrue(self.validate(card("std-vga")))
        self.assertTrue(self.validate(dict(card(), qdev_id="other")))
        self.assertTrue(self.validate(dict(card(), class_info={"class": 0x0200, "desc": "VGA"})))
        self.assertTrue(self.validate(dict(card(), id={"vendor": 0x1af4, "device": 0x1041})))

    def test_bar_validation(self):
        for field, value in (("type", "io"), ("address", 0x1001), ("size", 8192), ("bar", 0)):
            gpu = card()
            gpu["regions"][0][field] = value
            self.assertTrue(self.validate(gpu), field)
        gpu = card()
        gpu["regions"].append(gpu["regions"][0])
        with self.assertRaisesRegex(ValueError, "duplicate BAR"):
            self.validate(gpu)

    def probe_reply(self, *devices, model="virtio-gpu-pci"):
        reply = {"id": "gpu-pci", "return": [{"bus": 0, "devices": devices}]}
        with patch.object(probe, "QmpSession") as connect:
            session = connect.return_value
            session.f = io.StringIO(json.dumps(reply) + "\n")
            result = probe.probe_gpu(5555, model)
            session._send.assert_called_once_with({"execute": "query-pci", "id": "gpu-pci"})
            session.close.assert_called_once()
            return result

    def test_qmp_bar_numbers_are_not_python_numeric_aliases(self):
        for bar in (True, 1.0):
            with self.subTest(bar=bar):
                gpu = card()
                gpu["regions"][0]["bar"] = bar
                self.assertEqual(self.probe_reply(gpu), {
                    "devices": [], "errors": [f"GPU probe failed: invalid BAR number {bar!r}"]})

        gpu = card()
        gpu["regions"][0]["size"] = 4096.0
        self.assertEqual(self.probe_reply(gpu)["errors"], [
            f"virtio-gpu-pci requires 4096-byte MMIO BAR1, got {gpu['regions'][0]!r}"])
        gpu = card()
        gpu["regions"][0]["address"] = False
        self.assertEqual(self.probe_reply(gpu)["errors"], ["virtio-gpu-pci has invalid BAR1 address False"])
        gpu["regions"][0]["address"] = 0
        self.assertEqual(self.probe_reply(gpu)["errors"], [])

    def test_qmp_malformed_bridge_cannot_hide_behind_a_valid_card(self):
        for bridge, error in ((None, "pci_bridge must be an object"),
                              ([], "pci_bridge must be an object"),
                              ({"devices": {}}, "pci_bridge.devices must be an array"),
                              ({"devices": None}, "pci_bridge.devices must be an array")):
            with self.subTest(bridge=bridge):
                other = {"class_info": {"class": 0x0604}, "pci_bridge": bridge}
                self.assertEqual(self.probe_reply(card(), other), {
                    "devices": [], "errors": [f"GPU probe failed: {error}"]})

    def test_qmp_bridge_and_optional_windows(self):
        gpu = card("std-vga")
        gpu["bus"] = 1
        gpu["regions"].append({"type": "memory", "bar": 6, "address": -1, "size": 65536})
        bridge = {"class_info": {"class": 0x0604}, "pci_bridge": {"devices": [gpu]}}
        empty = {"class_info": {"class": 0x0604}, "pci_bridge": {}}
        result = self.probe_reply(empty, bridge, model="std-vga")
        self.assertEqual(result["errors"], [])
        device, = result["devices"]
        self.assertEqual(device["bus"], 1)
        self.assertEqual(device["bars"], {r["bar"]: r for r in gpu["regions"]})

    @patch.object(probe, "QmpSession")
    def test_events_and_early_disconnect(self, connect):
        session = connect.return_value
        response = {"id": "gpu-pci", "return": [{"devices": [card()]}]}
        session.f = io.StringIO('{"event":"RESET"}\n' + json.dumps(response))
        result = probe.probe_gpu(5555, "virtio-gpu-pci")
        self.assertEqual(result["errors"], [])
        self.assertEqual(result["devices"][0]["bars"][4]["size"], 16384)
        session._send.assert_called_once_with({"execute": "query-pci", "id": "gpu-pci"})
        session.close.assert_called_once()
        for text in ("", '{"error":{"desc":"bad"}}', '{"id":"gpu-pci","return":null}'):
            session.f = io.StringIO(text)
            self.assertTrue(probe.probe_gpu(5555, "virtio-gpu-pci")["errors"])
        self.assertEqual(session.close.call_count, 4)

    def test_hmp_unknown_class_is_not_a_gpu(self):
        sample = """Bus 0, device 0, function 0:
  Host bridge: PCI device 8086:29c0
Bus 0, device 2, function 0:
  Class 0380: PCI device 1af4:1050
    BAR1: 32 bit memory (not mapped)
Bus 0, device 3, function 0:
  Ethernet controller: PCI device 8086:100e
"""
        parsed = probe.parse_info_pci(sample)
        self.assertEqual(probe.validate_devices(parsed, "1af4:1050"), [])
        self.assertEqual(parsed[1].class_code, 0x0380)
        self.assertEqual(parsed[1].slot, 2)
        self.assertEqual(set(parsed[1].bars), {1})


def scanout(updated: bool) -> bytes:
    # Independent rectangular fills, like the guest. Never use the verifier's rows.
    pixels = bytearray(1280 * 800 * 3)

    def fill(x: int, y: int, w: int, h: int, color: str) -> None:
        for row in range(y, y + h):
            pos = (row * 1280 + x) * 3
            pixels[pos:pos + w * 3] = bytes.fromhex(color) * w

    fill(0, 0, 640, 400, "ff0000")
    fill(640, 0, 640, 400, "00ff00")
    fill(0, 400, 640, 400, "0000ff")
    fill(640, 400, 640, 400, "ffffff")
    fill(23, 41, 64, 16, "ff00ff")
    if updated:
        fill(1001, 701, 32, 32, "000000")
    return bytes(pixels)


class ScreenshotTests(unittest.TestCase):
    def test_qmp_wire_pins_capture_and_pattern_checks_to_head_zero(self):
        # Exercise the actual JSON request. An event may precede the capabilities reply.
        with tempfile.TemporaryDirectory() as directory:
            for pattern in (None, "g4-initial", "g4"):
                output = Path(directory).resolve() / (pattern or "raw")
                path = output / "gpu-frame-000.ppm"
                image = b"P6\n1280 800\n255\n" + scanout(pattern == "g4")
                with self.subTest(pattern=pattern), patch("socket.create_connection") as connect:
                    stream = connect.return_value.makefile.return_value
                    stream.readline.side_effect = [
                        '{"QMP":{}}', '{"event":"RESET"}', '{"return":{}}',
                        '{"event":"RESUME"}', '{"id":"screendump","return":{}}', "",
                    ]

                    def receive(request):
                        if json.loads(request)["execute"] == "screendump":
                            path.write_bytes(image)

                    stream.write.side_effect = receive
                    report = shot.capture_frames(5555, output, 1, 0, pattern=pattern)
                    self.assertEqual(report["errors"], [])
                    self.assertEqual(report["files"], [str(path)])
                    self.assertEqual((report["device"], report["head"]), ("aurora-gpu", 0))
                    self.assertEqual(json.loads(stream.write.call_args.args[0]), {
                        "execute": "screendump", "id": "screendump",
                        "arguments": {"filename": path.as_posix(), "device": "aurora-gpu", "head": 0},
                    })
                    self.assertEqual(stream.readline.call_count, 5)
                    stream.close.assert_called_once()
                    connect.return_value.close.assert_called_once()

    def test_capabilities_or_foreign_reply_cannot_acknowledge_screendump(self):
        for reply in ('{"id":"other","return":{}}', '{"id":"screendump","return":false}',
                      '{"id":"screendump","error":{"desc":"invalid head"}}', '[]'):
            with self.subTest(reply=reply), patch("socket.create_connection") as connect:
                stream = connect.return_value.makefile.return_value
                stream.readline.side_effect = ['{"QMP":{}}', '{"event":"RESET"}', '{"return":{}}', reply, ""]
                error = aurora.qmp_screendump(5555, Path("test.ppm"), device="aurora-gpu", head=0)
                self.assertTrue(error)
                if "invalid head" in reply:
                    self.assertIn("invalid head", error)
                self.assertEqual(stream.write.call_count, 2)

    def test_g0_file_rejects_swapped_bars_and_invalid_single_frame(self):
        header = b"P6\n# QMP\n12 8\n255\n"
        bars = (b"\xff\0\0" * 4 + b"\0\xff\0" * 4 + b"\0\0\xff" * 4) * 4
        pixels = bytes(12 * 4 * 3) + bars
        swapped = bytearray(pixels)
        swapped[::3], swapped[2::3] = pixels[2::3], pixels[::3]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "bars.ppm"
            for data, ok in ((header + pixels, True), (header + swapped, False),
                             (header + pixels[:-1], False), (header + pixels + b"\0", False),
                             (header[:-1] + b"!" + pixels, False), (b"P612 8\n255\n" + pixels, False)):
                with self.subTest(header=data[:18], size=len(data)), redirect_stdout(io.StringIO()) as out:
                    path.write_bytes(data)
                    code = shot.main(["--input", str(path), "--json"])
                    self.assertEqual(code, 0 if ok else 2)
                    errors = json.loads(out.getvalue())["errors"]
                    self.assertEqual(bool(errors), not ok)
                    if data == header + swapped:
                        self.assertEqual(errors, ["pixel (0,4)=#0000ff, expected #ff0000"])

    def test_framebuffer_odd_geometry_and_d2(self):
        w, h = 1280, 131
        plain = shot._ppm(w, h, lambda x, y: (0, 0, 0) if y < h // 2 else
                          ((255, 0, 0), (0, 255, 0), (0, 0, 255))[3 * x // w])
        self.assertEqual(shot.check_pattern(plain), [])
        self.assertTrue(shot.check_pattern(plain, d2=True))
        pixels = bytearray(plain[2])
        for y in range(64):
            start = y * w * 3
            pixels[start:start + 192] = b"\x00\xff\x00" * 64
        self.assertEqual(shot.check_pattern((w, h, bytes(pixels)), d2=True), [])
        pixels[-1] = 0
        self.assertTrue(shot.check_pattern((w, h, bytes(pixels)), d2=True))

    def test_initial_and_dirty_frames_are_not_interchangeable(self):
        for updated in (False, True):
            ppm = (1280, 800, scanout(updated))
            self.assertEqual(shot.check_scanout(ppm, updated=updated), [])
            self.assertIn("(1001,701)", shot.check_scanout(ppm, updated=not updated)[0])

    def test_silent_transfer_channel_swap_and_marker_boundaries(self):
        frame = scanout(True)
        self.assertTrue(shot.check_scanout((1280, 800, bytes(len(frame)))))
        self.assertTrue(shot.check_scanout((800, 1280, frame)))
        self.assertTrue(shot.check_scanout((1280, 800, frame[:-1])))
        swapped = bytearray(frame)
        swapped[0::3], swapped[2::3] = frame[2::3], frame[0::3]
        self.assertTrue(shot.check_scanout((1280, 800, bytes(swapped))))
        for x, y in ((23, 41), (86, 56), (87, 57), (1000, 701), (1001, 700), (1001, 701),
                     (1032, 732), (1033, 732), (1032, 733), (1033, 733), (1279, 799)):
            bad = bytearray(frame)
            bad[(1280 * y + x) * 3] ^= 1
            self.assertIn(f"({x},{y})", shot.check_scanout((1280, 800, bytes(bad)))[0])

    @patch.object(shot, "qmp_screendump")
    def test_live_capture_checks_requested_head_and_ignores_stale_file(self, dump):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            for head in (1, False, 0.0):
                with self.subTest(head=head), self.assertRaises(ValueError):
                    shot.capture_frames(5555, output, 1, 0, pattern="g4", head=head)
            dump.assert_not_called()
            path = output.resolve() / "gpu-frame-000.ppm"
            path.write_bytes(b"P6\n1280 800\n255\n" + scanout(True))
            dump.return_value = "QMP rejected screendump"
            result = shot.capture_frames(5555, output, 1, 0, pattern="g4")
            self.assertEqual(result["frames"], 0)
            self.assertTrue(result["errors"])
            dump.assert_called_once_with(5555, path, device="aurora-gpu", head=0)
            dump.return_value = ""
            self.assertTrue(shot.capture_frames(5555, output, 1, 0, pattern="g4")["errors"])

            def write_frame(port, dest, *, device, head):
                dest.write_bytes(b"P6\n1280 800\n255\n" + scanout(True))
                return ""

            dump.side_effect = write_frame
            self.assertEqual(shot.capture_frames(5555, output, 1, 0, pattern="g4")["errors"], [])
            self.assertTrue(shot.capture_frames(5555, output, 1, 0, pattern="g4-initial")["errors"])

    @patch.object(shot, "qmp_screendump")
    def test_fresh_capture_requires_a_single_complete_ppm(self, dump):
        def write_frame(port, path, **kwargs):
            path.write_bytes(b"P6\n1280 800\n255\n" + scanout(True) + b"extra")
            return ""

        dump.side_effect = write_frame
        with tempfile.TemporaryDirectory() as directory:
            for pattern in (None, "g4"):
                with self.subTest(pattern=pattern):
                    output = Path(directory) / (pattern or "raw")
                    report = shot.capture_frames(5555, output, 1, 0, pattern=pattern)
                    self.assertTrue(report["errors"])
                    self.assertIn("gpu-frame-000.ppm", report["errors"][0])


class ScanoutTests(unittest.TestCase):
    LOG = (
        "[info] 0x00000001 gpu: version_1=true controlq=ready cursorq=true scanouts=1\n"
        "[info] 0x00000002 gpu: display_info=ok scanout=0 enabled=true preferred=1280x800\n"
        "[info] 0x00000003 gpu: frame=1 ready fence=4006 skip_transfer=false\n"
        "[info] 0x00000004 gpu: frame=1 release=key\n"
        "[info] 0x00000005 gpu: frame=2 ready fence=4008 skip_transfer=false\n"
        "[info] 0x00000006 gpu: frame=2 release=key\n"
        "[info] 0x00000007 gpu: scanout=ok cycles=1000 stale=true reclaimed=true\n"
    )

    @patch.dict(os.environ, AURORA_EXTRA_CMDLINE="aurora.gpu-stress=10000")
    def test_stress_needs_all_fenced_submissions(self):
        self.assertTrue(live.check_scanout_log(self.LOG))
        self.assertEqual(live.check_scanout_log(self.LOG.replace("4008", "24006")), [])
        for fence in ("24004", "24005", "24008"):
            self.assertTrue(live.check_scanout_log(self.LOG.replace("4008", fence)))
        fault = self.LOG.replace("skip_transfer=false", "skip_transfer=true").replace("4008", "4007")
        self.assertTrue(live.check_scanout_log(fault, skip_transfer=True))
        for bad in ("aurora.gpu-stress=1000", "aurora.gpu-stress",
                    "aurora.gpu-stress=10000 aurora.gpu-stress=10000"):
            with patch.dict(os.environ, AURORA_EXTRA_CMDLINE=bad):
                self.assertTrue(live.check_scanout_log(self.LOG))
                self.assertTrue(live.check_scanout_log(self.LOG.replace("4008", "24006")))

    def test_switching_stress_mode_invalidates_the_cached_boot_image(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            image = root / "aurora.img"
            image.write_bytes(b"image")
            elf = root / "kernel"
            elf.write_bytes(b"kernel")
            features = ["virtio-gpu"]
            with patch.multiple(aurora, BUILD=root, IMAGE=image, PKG_DIRTY=False, UPDATE_DIRTY=False,
                                INITRD_FAULT=[None], do_build=lambda _: elf), \
                    patch.object(aurora, "_write_image") as rebuild:
                for mode in ("", "aurora.gpu-stress=10000"):
                    with patch.dict(os.environ, AURORA_EXTRA_CMDLINE=mode):
                        config = hashlib.sha256(aurora.limine_conf(features)).hexdigest()
                        (root / "image-info.txt").write_text(
                            f"variant=virtio-gpu\nelf_sha256={hashlib.sha256(elf.read_bytes()).hexdigest()}\n"
                            f"limine_sha256={config}\n", encoding="ascii")
                        self.assertEqual(aurora.ensure_image(features), b"kernel")
                        rebuild.assert_not_called()
                    other = "" if mode else "aurora.gpu-stress=10000"
                    with patch.dict(os.environ, AURORA_EXTRA_CMDLINE=other):
                        self.assertEqual(aurora.ensure_image(features), b"kernel")
                        rebuild.assert_called_once_with(features, b"kernel")
                        rebuild.reset_mock()

    @staticmethod
    def stress_events():
        xfer = "virtio_gpu_cmd_res_xfer_toh_2d res 0x1"
        flush = "virtio_gpu_cmd_res_flush res 0x1, "
        events = [xfer, flush + "w 1280, h 800, x 0, y 0"]
        for cycle in range(5000):
            events.extend([xfer, flush + f"w 16, h 16, x {1001 + cycle % 17}, y 701",
                           xfer, flush + "w 32, h 32, x 1001, y 701"])
        return events

    def test_stress_trace_rejects_unparsed_records(self):
        events = self.stress_events()
        for position, extra in (
            (0, "virtio_gpu_cmd_res_flush res 0x2, w 1280, h"),
            (2, " " + events[0]),
            (66, "broken:" + events[67]),
            (len(events), "1@42.0:virtio_gpu_cmd_res_xfer_to"),
        ):
            with self.subTest(extra=extra):
                trace = "\n".join(events[:position] + [extra] + events[position:])
                errors = live.check_stress_trace(trace)
                self.assertTrue(errors)
                self.assertIn(f"line {position + 1}:", errors[0])

    def test_stress_trace_requires_every_transfer_and_exact_damage(self):
        events = self.stress_events()
        self.assertEqual(live.check_stress_trace("\n".join(events)), [])
        firmware = [e.replace("0x1", "0x2") for e in reversed(events[:2])]
        self.assertEqual(live.check_stress_trace("\r\n".join("1@42.0:" + e for e in firmware + events)), [])
        for bad in (events[:2] + firmware + events[2:], events + firmware, events[1:]):
            self.assertTrue(live.check_stress_trace("\n".join(bad)))
        for bad in (events[:-2], events + events[-2:], events[2:], events[:155] + events[156:]):
            self.assertTrue(live.check_stress_trace("\n".join(bad)))
        events[9999] = events[9995]
        self.assertTrue(live.check_stress_trace("\n".join(events)))

    def test_two_frame_trace_requires_only_the_marker_flush_after_binding(self):
        xfer = "virtio_gpu_cmd_res_xfer_toh_2d res 0x1"
        full = "virtio_gpu_cmd_res_flush res 0x1, w 1280, h 800, x 0, y 0"
        dirty = "virtio_gpu_cmd_res_flush res 0x1, w 32, h 32, x 1001, y 701"
        events = [xfer, full, xfer, dirty]
        prefix = [s.replace("0x1", "0x2") for s in events[:2]]
        trace = "\r\n".join("1@42.0:" + s for s in prefix + events)
        self.assertEqual(live.check_scanout_trace(trace), [])
        for mismatch in (full, dirty.replace("1001", "1000"), dirty.replace("32", "31"),
                         dirty.replace("701", "702"), dirty.replace("0x1", "0x2")):
            with self.subTest(mismatch=mismatch):
                errors = live.check_scanout_trace("\n".join(events[:3] + [mismatch]))
                self.assertIn(f"expected {dirty}, got line 4: {mismatch}", errors[0])
        for bad in ([], events[:-1], events[:2] + [dirty], events + [xfer],
                    events[:2] + prefix + events[2:], [xfer, dirty, xfer, full]):
            self.assertTrue(live.check_scanout_trace("\n".join(bad)), bad)

        skipped = "\n".join([full, dirty])
        self.assertEqual(live.check_scanout_trace(skipped, skip_transfer=True), [])
        self.assertTrue(live.check_scanout_trace(skipped, stress=True, skip_transfer=True))
        self.assertTrue(live.check_scanout_trace(skipped))
        self.assertTrue(live.check_scanout_trace(trace, skip_transfer=True))

    def test_ordered_events_and_fault_fences(self):
        self.assertEqual(live.check_scanout_log(self.LOG.replace("\n", "\r\n")), [])
        for old, new in (("controlq=ready", "controlq=missing"), ("cursorq=true", "cursorq=false"),
                         ("scanouts=1", "scanouts=17"), ("scanout=0", "scanout=1"),
                         ("1280x800", "0x800"), ("4008", "4007"), ("4008", "4006"),
                         ("release=key", "release=timeout"), ("1000", "999"),
                         ("stale=true", "stale=false"), ("reclaimed=true", "reclaimed=false")):
            self.assertTrue(live.check_scanout_log(self.LOG.replace(old, new)), old)
        lines = self.LOG.splitlines(keepends=True)
        self.assertTrue(live.check_scanout_log(self.LOG + lines[-1]))
        self.assertTrue(live.check_scanout_log("".join(lines[:-1])))
        lines[3], lines[4] = lines[4], lines[3]
        self.assertTrue(live.check_scanout_log("".join(lines)))
        fault = self.LOG.replace("skip_transfer=false", "skip_transfer=true").replace("4008", "4007")
        self.assertEqual(live.check_scanout_log(fault, skip_transfer=True), [])
        self.assertTrue(live.check_scanout_log(fault))
        self.assertTrue(live.check_scanout_log(self.LOG, skip_transfer=True))

    @patch.object(live, "qmp_input_key")
    @patch.object(shot, "qmp_screendump")
    @patch.object(live, "probe_gpu")
    def test_live_pair_captures_before_release_and_preserves_negative_evidence(self, probe_gpu, dump, key):
        probe_gpu.return_value = {"devices": [], "errors": []}
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            serial = output / "serial.log"
            for fault, black in ((False, False), (True, True), (True, False)):
                log = self.LOG
                if fault:
                    log = log.replace("skip_transfer=false", "skip_transfer=true").replace("4008", "4007")
                lines = log.splitlines(keepends=True)
                serial.write_text("".join(lines[:3]), encoding="utf-8")
                events = []

                def screenshot(port, dest, *, device, head):
                    self.assertEqual((port, device, head), (5555, "aurora-gpu", 0))
                    events.append(dest.parent.name)
                    pixels = bytes(1280 * 800 * 3) if black else scanout(dest.parent.name == "g4")
                    dest.write_bytes(b"P6\n1280 800\n255\n" + pixels)
                    return ""

                def inject(port, keys, down):
                    events.append((keys[0], down))
                    if down:
                        serial.write_text("".join(lines[:5]) if keys == ["a"] else log, encoding="utf-8")
                    return ""

                dump.side_effect = screenshot
                key.side_effect = inject
                errors = live.capture_scanout(5555, serial, output, "virtio-gpu-pci", 2, lambda: False)
                probe_gpu.assert_called_with(5555, "virtio-gpu-pci")
                self.assertEqual(events, ["g4-initial", ("a", True), ("a", False), "g4", ("b", True), ("b", False)])
                report = json.loads((output / "manifest.json").read_text(encoding="utf-8"))
                self.assertEqual(report["errors"], errors)
                self.assertEqual(set(report["frames"]), {"g4-initial", "g4"})
                if black:
                    self.assertEqual(len(errors), 2)
                    self.assertTrue(all("pixel (0,0)=#000000, expected #ff0000" in e for e in errors))
                elif fault:
                    self.assertEqual(len(errors), 2)
                    self.assertTrue(all("negative control unexpectedly matched" in e for e in errors))
                else:
                    self.assertEqual(errors, [])

    @patch.object(live, "qmp_input_key", return_value="rejected")
    @patch.object(shot, "qmp_screendump", return_value="disconnected")
    @patch.object(live, "probe_gpu", return_value={"devices": [], "errors": ["wrong BAR"]})
    def test_capture_transport_errors_are_not_pixel_mismatches(self, probe_gpu, dump, key):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            serial = output / "serial.log"
            serial.write_text(self.LOG, encoding="utf-8")
            errors = live.capture_scanout(5555, serial, output, "virtio-gpu-pci", 2, lambda: False)
            self.assertEqual(len(errors), 7)
            self.assertIn("wrong BAR", errors)
            self.assertFalse(any("pixel" in e for e in errors))
            errors = live.capture_scanout(5555, serial, output, "virtio-gpu-pci", 2, lambda: True)
            self.assertIn("no live", errors[0])
            dump.assert_called()
            self.assertEqual(dump.call_count, 2)
            probe_gpu.assert_called_once()


if __name__ == "__main__":
    unittest.main()
