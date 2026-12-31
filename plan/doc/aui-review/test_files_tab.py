"""只使用合成桌面、临时 PPM 和 PS/2 回执。无需 QEMU、Rust 或旧证据。"""

from contextlib import contextmanager
import json
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

import files_tab as probe


def frame(selected=(), menu=False):
    rgb = bytearray(1280 * 800 * 3)

    def fill(x, y, width, height, color):
        stripe = bytes.fromhex(color) * width
        for row in range(y, y + height):
            i = (row * 1280 + x) * 3
            rgb[i:i + len(stripe)] = stripe

    fill(168, 41, 1, 1, "ff5f57")
    fill(188, 41, 1, 1, "febc2e")
    fill(208, 41, 1, 1, "28c840")
    fill(170, 336, 3, 18, "3d5afe")
    for row in selected:
        fill(412, 183 + 52 * row, 18, 18, "3d5afe")
    if menu:
        fill(640, 244, 188, 319, "1b2230")
    return bytes(rgb)


class FakeDesktop:
    """按收到的键演进六行列表，独立于采集表中的预期行号。"""

    def __init__(self, root):
        self.path = root / "trace.log"
        self.path.touch()
        self.deadline = time.monotonic() + 30
        self.mouse = "0xaaa"
        self.pressed = set()
        self.row = None
        self.menu = False
        self.clicks = 0
        self.frames = []

    def stopped(self):
        return False

    def _move(self, port, start, end, receipts):
        if (start, end) != ((230, 345), (640, 244)):
            raise AssertionError((start, end))

    def _buttons(self, port, button, down, up, receipts):
        if (button, down, up, self.row, self.menu) != ("right", True, False, 1, False):
            raise AssertionError("未在原选中行打开菜单")
        self.clicks += 1
        self.menu = True

    def qmp_input_key(self, port, keys, down):
        key, = keys
        code = {"shift": "12", "tab": "d", "esc": "76", "ctrl": "14"}[key]
        with self.path.open("a", encoding="ascii") as trace:
            print(f"input_event_key_qcode con -1, key qcode {key}, down {int(down)}", file=trace)
            if not down:
                print("ps2_put_keycode 0xbbb keycode 0xf0", file=trace)
            print(f"ps2_put_keycode 0xbbb keycode 0x{code}", file=trace)
            print("ps2_read_data 0xbbb", file=trace)
        if not down:
            self.pressed.remove(key)
            return ""
        self.pressed.add(key)
        if key == "esc":
            self.menu = False
        if key == "tab" and not self.menu and "ctrl" not in self.pressed:
            if self.row is None:
                self.row = 0
            else:
                self.row = (self.row + (-1 if "shift" in self.pressed else 1)) % 6
        return ""

    def _events(self, offset, description):
        return self.path.read_bytes()[offset:].decode("ascii").splitlines()

    def _screenshot(self, port, path, mode):
        if mode != (1280, 800):
            raise AssertionError(mode)
        self.frames.append((path.stem, self.row, self.menu))
        rgb = frame([] if self.row is None else [self.row], self.menu)
        path.write_bytes(b"P6\n# QEMU\n1280 800\n255\n" + rgb)
        return rgb


@contextmanager
def replace_bytes(path, data):
    original = path.read_bytes()
    try:
        path.write_bytes(data)
        yield
    finally:
        path.write_bytes(original)


class FilesTabTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        root = Path(temp.name)
        cls.folder = root / "files-tab"
        cls.desktop = FakeDesktop(root)
        with patch.object(probe.time, "sleep"):
            cls.pointer = probe.capture(1, root, cls.desktop, cls.desktop, (230, 345))

    def test_capture_and_replay(self):
        self.assertEqual(self.pointer, (640, 244))
        self.assertEqual(self.desktop.pressed, set())
        self.assertEqual(self.desktop.clicks, 2)
        self.assertEqual([row for _, row, _ in self.desktop.frames],
                         [None, 0, 5, 0, 1, 1, 1, 1, 1, 1, 1, 2, 1, 1, 1, 1, 1, 0])
        probe.verify(self.folder)

    def test_swaps_expose_a_checker_that_always_accepts(self):
        with patch.object(probe, "check_frame"), self.assertRaisesRegex(ValueError, "误接受"):
            probe.verify(self.folder)

    def test_swapped_screenshots_fail_on_selection_before_digest(self):
        first = self.folder / "first.ppm"
        last = self.folder / "reverse-wrap.ppm"
        old_first = first.read_bytes()
        with replace_bytes(first, last.read_bytes()), replace_bytes(last, old_first):
            with self.assertRaisesRegex(ValueError, r"first: 选中 \[5\]，预期 \[0\]"):
                probe.replay(self.folder)
        probe.replay(self.folder)

    def test_wrong_direction_missing_or_multiple_selections(self):
        step = probe.Step("reverse-wrap", ("shift", "tab"), 5)
        for rows in ([], [0], [1], [1, 5]):
            with self.subTest(rows=rows), self.assertRaisesRegex(ValueError, "选中"):
                probe.check_frame(step, frame(rows))

    def test_menu_must_open_stay_and_close_on_the_same_row(self):
        for target, other, error in [
            ("menu-forward", "anchor", "菜单"),
            ("blocked-reverse", "esc-reverse", "菜单"),
            ("esc-forward", "blocked-forward", "菜单"),
            ("esc-reverse", "first", "选中"),
            ("resume-forward", "anchor", "选中"),
            ("resume-reverse", "resume-forward", "选中"),
        ]:
            with self.subTest(target=target), replace_bytes(
                self.folder / f"{target}.ppm", (self.folder / f"{other}.ppm").read_bytes()
            ), self.assertRaisesRegex(ValueError, f"{target}: {error}"):
                probe.replay(self.folder)

    def test_delayed_tab_leak_cannot_pass_with_one_unchanged_sample(self):
        gpu = Mock()
        gpu._screenshot.side_effect = [frame([1], True), frame([2], True)]
        step = probe.Step("blocked", ("tab",), 1, True)
        with patch.object(probe.time, "sleep"), self.assertRaisesRegex(ValueError, "blocked: 选中"):
            probe.wait_frame(1, gpu, FakeDesktop(self.folder), self.folder / "unused", step, True)

    def test_wrong_window_or_volume(self):
        for x, y, error in [(188, 41, "未聚焦"), (170, 336, "/w")]:
            rgb = bytearray(frame([0]))
            i = (y * 1280 + x) * 3
            rgb[i:i + 1280 * 12] = bytes(1280 * 12)
            with self.subTest(error=error), self.assertRaisesRegex(ValueError, error):
                probe.check_frame(probe.Step("first", ("tab",), 0), rgb)

    def test_ppm_header_length_and_digest(self):
        path = self.folder / "start.ppm"
        data = path.read_bytes()
        for bad, error in [(data.replace(b"1280 800", b"800 1280", 1), "P6"),
                           (data[:-1], "长度"), (data + b"x", "长度"),
                           (data[:-1] + b"x", "摘要")]:
            with self.subTest(error=error), replace_bytes(path, bad), \
                    self.assertRaisesRegex(ValueError, error):
                probe.replay(self.folder)

    def test_wrong_qcode_break_read_or_keyboard(self):
        path = self.folder / "events.json"
        data = path.read_bytes()
        for old, new, error in [
            (b"qcode shift", b"qcode tab", "QMP"),
            (b"down 1", b"down 0", "QMP"),
            (b"keycode 0x12", b"keycode 0xd", "PS/2"),
            (b"keycode 0xf0", b"keycode 0x0", "PS/2"),
            (b"ps2_read_data 0xbbb", b"ps2_read_data 0xaaa", "键盘读取"),
            (b"ps2_put_keycode 0xbbb", b"ps2_put_keycode 0xaaa", "PS/2"),
            (b"0xbbb keycode 0x12", b"0xccc keycode 0x12", "PS/2"),
        ]:
            bad = data.replace(old, new, 1)
            self.assertNotEqual(data, bad)
            with self.subTest(new=new), replace_bytes(path, bad), self.assertRaisesRegex(ValueError, error):
                probe.replay(self.folder)

    def test_incomplete_reordered_and_extra_receipts(self):
        path = self.folder / "events.json"
        for case in ("missing", "order", "extra", "release"):
            report = json.loads(path.read_bytes())
            steps = report["steps"]
            if case == "missing":
                steps.pop()
            elif case == "order":
                steps[0], steps[1] = steps[1], steps[0]
            elif case == "extra":
                steps[1]["edges"][0].append("ps2_read_data 0xbbb")
            else:
                steps[2]["edges"].pop()
            with self.subTest(case=case), replace_bytes(path, json.dumps(report).encode()), \
                    self.assertRaises(ValueError):
                probe.replay(self.folder)

    def test_capture_refuses_reused_evidence_directory(self):
        with self.assertRaises(FileExistsError):
            probe.capture(1, self.folder.parent, self.desktop, self.desktop, (230, 345))


if __name__ == "__main__":
    unittest.main()
