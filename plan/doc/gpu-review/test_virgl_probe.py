"""QMP shutdown and independent checks on the G7 wire capture."""
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import struct
import unittest
from unittest.mock import Mock

from virgl_probe import exchange


HERE = Path(__file__).resolve().parent


class QmpTests(unittest.TestCase):
    def test_quit_ends_at_json_object_and_waits_for_reply(self):
        stream = Mock(readline=BytesIO(b'{"event":"SHUTDOWN"}\n{"id":"quit","return":{}}\n').readline)
        self.assertEqual(exchange(stream, "quit"), {})
        raw = stream.write.call_args.args[0]
        self.assertEqual(json.loads(raw), {"execute": "quit", "id": "quit"})
        self.assertTrue(raw.endswith(b"}"))
        stream.flush.assert_called_once_with()

    def test_status_keeps_line_terminator(self):
        stream = Mock(readline=BytesIO(b'{"id":"query-status","return":{"running":false}}\n').readline)
        self.assertEqual(exchange(stream, "query-status"), {"running": False})
        self.assertTrue(stream.write.call_args.args[0].endswith(b"}\n"))

    def test_quit_cannot_succeed_on_event_eof_or_error(self):
        for raw in (b'{"event":"SHUTDOWN"}\n', b'{"id":"other","return":{}}\n',
                    b'{"id":"quit","error":{}}\n', b'{"event":"RESET"}\n' * 32,
                    b'{"id":"quit","error":{},"return":{}}\n'):
            with self.subTest(reply=raw), self.assertRaisesRegex(ValueError, "quit"):
                exchange(Mock(readline=BytesIO(raw).readline), "quit")

    def test_reset_identifies_the_command(self):
        stream = Mock()
        stream.readline.side_effect = ConnectionResetError("connection reset")
        with self.assertRaisesRegex(ValueError, "quit.*connection reset"):
            exchange(stream, "quit")


class RecordingTests(unittest.TestCase):
    def test_windows_and_wsl_control_agree_apart_from_version(self):
        win = json.loads((HERE / "virgl.json").read_bytes())["control"]
        wsl = json.loads((HERE / "virgl-wsl-2d.json").read_bytes())
        self.assertEqual(win["qemu"], dict(major=11, minor=1, micro=0))
        self.assertEqual(wsl, {"control": dict(win, qemu=dict(major=10, minor=2, micro=1))})
        self.assertEqual(int(win["offered"], 16) & 1, 0)
        self.assertEqual(int(win["selected"], 16), 1 << 32)
        self.assertEqual((win["count"], win["capsets"]), (0, []))
        self.assertIs(win["reset"], True)

    def test_capsets_match_recorded_summary(self):
        # Rust replays the driver, but it treats the two payloads as opaque.
        # Read the original bytes independently and verify their digests here.
        gl = json.loads((HERE / "virgl.json").read_bytes())["gl"]
        header, *lines = (HERE / "virgl-wire.txt").read_text("ascii").splitlines()
        self.assertEqual(header, f"features {gl['offered']} {gl['selected']} 2")
        self.assertEqual((gl["count"], len(gl["capsets"]), len(lines)), (2, 2, 4))
        for index, cap in enumerate(gl["capsets"]):
            pair = lines[2 * index:2 * index + 2]
            info, data = (bytes.fromhex(line.split(" ")[1]) for line in pair)
            self.assertEqual(struct.unpack("<4I", info[24:]),
                             (cap["id"], cap["version"], cap["bytes"], 0))
            self.assertEqual(len(data) - 24, cap["bytes"])
            self.assertEqual(sha256(data[24:]).hexdigest(), cap["sha256"])
