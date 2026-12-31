"""普通 Live 输入探针的离线模型，不启动构建或 QEMU。"""

from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch

import editor_ime as ime
import save_qemu


HEADER = b"P6\n1280 800\n255\n"


def fill(rgb, x, y, w, h, color):
    row = bytes.fromhex(color) * w
    for j in range(y, y + h):
        start = (j * 1280 + x) * 3
        rgb[start:start + len(row)] = row


def frame(body="note", composing="", notice=False, reopened=False):
    rgb = bytearray(b"\xff" * 3072000)
    for x, color in [(88, "ff5f57"), (108, "febc2e"), (128, "28c840")]:
        fill(rgb, x, 23, 1, 1, color)
    fill(rgb, 73, 50, 20, 20, "295fce")
    fill(rgb, 78, 650, 10, 10, "525b68" if body == "note" or notice else "295fce")
    if notice:
        fill(rgb, 164, 650, 10, 10, "525b68")
    fill(rgb, 387, 87, 18, 6, "1f2328")
    caret = 410
    for c in body[4:]:
        width = {"是": 14, "x": 8, "y": 9}[c]
        fill(rgb, caret + 1, 87, width - 2, 6, "1f2328")
        caret += width
    fill(rgb, 377 if reopened else caret, 84, 2, 18, "1e1f22")
    if composing:
        width = 140 if composing == "shi" else len(composing) * 9 + 12
        fill(rgb, caret, 106, width, 24, "f1f4f8")
        for i, ch in enumerate(composing):
            fill(rgb, caret + 6 + i * 9, 111, 4, ord(ch) % 8 + 5, "2b2f36")
    if composing == "shi":
        fill(rgb, caret, 130, 28, 28, "d6e4ff")
        for i in range(5):
            left = caret + i * 28
            if i < 4:
                fill(rgb, left + 27, 130, 1, 28, "e4e7ec")
            fill(rgb, left + 6, 136, 9, 10, "2b2f36")
    return rgb


class Guest:
    mouse = "0xaaa"

    def __init__(self, root):
        self.root = root
        self.path = root / "trace.log"
        self.path.touch()
        self.deadline = time.monotonic() + 30
        self.pressed = set()
        self.history = ["note"]
        self.pos = 0
        self.composing = ""
        self.clicks = []

    def stopped(self):
        return False

    def click(self, dest, name, expected, observe):
        self.clicks.append(dest)
        if dest == (706, 719):
            rgb = frame()
        else:
            rgb = bytearray(3072000)
            fill(rgb, 158, 27, 1, 1, "ff5f57")
            fill(rgb, 260, 144 if dest == (827, 719) else 249, 100, 12, "3d5afe")
            if dest == (1050, 194):
                fill(rgb, 960, 215, 148, 108, "1b2230")
        if observe(rgb) != expected:
            raise AssertionError(name)
        (self.root / f"editor-{name}.ppm").write_bytes(HEADER + rgb)
        return rgb

    def _events(self, offset, description):
        return self.path.read_bytes()[offset:].decode().splitlines()

    def qmp_input_key(self, port, keys, down):
        key, = keys
        code = {"s": "1b", "h": "33", "i": "43", "esc": "76", "spc": "29",
                "ctrl": "14", "z": "1a", "y": "35", "ret": "5a", "x": "22"}[key]
        with self.path.open("a", encoding="ascii") as trace:
            print(f"input_event_key_qcode con -1, key qcode {key}, down {int(down)}", file=trace)
            if not down:
                print("ps2_put_keycode 0xbbb keycode 0xf0", file=trace)
            print(f"ps2_put_keycode 0xbbb keycode 0x{code}", file=trace)
            print("ps2_read_data 0xbbb", file=trace)
        if not down:
            self.pressed.remove(key)
            return
        self.pressed.add(key)
        if key == "ctrl":
            return
        if "ctrl" in self.pressed:
            self.pos += {"z": -1, "y": 1}[key]
        elif key == "esc":
            self.composing = ""
        elif key in ("spc", "ret"):
            word = {"shi": "是"}[self.composing] if key == "spc" else self.composing
            self.history.append(self.history[self.pos] + word)
            self.pos += 1
            self.composing = ""
        else:
            self.composing += key

    def _screenshot(self, port, path, mode):
        rgb = frame(self.history[self.pos], self.composing)
        path.write_bytes(HEADER + rgb)
        return rgb


class TestEditorIme(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        root = Path(temp.name)
        cls.guest = Guest(root)
        for name, body in (("saved", "note"), ("saved2", "note是x"),
                           ("reopened1", "note"), ("reopened2", "note是x")):
            rgb = frame(body, notice=True, reopened=name.startswith("reopened"))
            (root / f"editor-{name}.ppm").write_bytes(HEADER + rgb)
        with redirect_stdout(io.StringIO()):
            cls.folder = ime.capture(0, root, cls.guest, cls.guest, cls.guest.click)
        cls.report = json.loads((cls.folder / "events.json").read_text(encoding="utf-8"))

    def test_capture_replay_and_swaps(self):
        self.assertEqual(self.guest.clicks, [(827, 719), (270, 255), (1050, 194),
                                             (1050, 269), (706, 719)])
        self.assertEqual(self.guest.history[self.guest.pos], "note是x")
        self.assertFalse(self.guest.pressed)
        self.assertEqual(len(self.report["steps"]), 16)
        self.assertEqual(sum(len(s["edges"]) for s in self.report["steps"]), 36)
        out = io.StringIO()
        with redirect_stdout(out):
            ime.verify(self.folder)
        self.assertEqual(out.getvalue().count("拒绝 "), 8)

    def test_extra_or_wrong_key_receipt_is_rejected(self):
        first = self.report["steps"][1]
        for replacement in ([], first["edges"] * 2, self.report["steps"][2]["edges"]):
            with patch.dict(first, edges=replacement), patch.object(ime.json, "loads", return_value=self.report):
                with self.assertRaises(ValueError):
                    ime.replay(self.folder)

    def test_digest_and_order_are_checked(self):
        for field, match in (("rgb", "摘要"), ("name", "拍序")):
            with patch.dict(self.report["steps"][0], {field: "bad"}):
                with patch.object(ime.json, "loads", return_value=self.report):
                    with self.assertRaisesRegex(ValueError, match):
                        ime.replay(self.folder)

    def test_incomplete_preedit_and_wrong_candidate_are_rejected(self):
        for region, match in [((410, 106, 140, 24, "f1f4f8"), "预编辑文字"),
                              ((410, 130, 27, 28, "ffffff"), "背景"),
                              ((438, 130, 27, 28, "ffffff"), "字形"),
                              ((437, 130, 1, 28, "d6e4ff"), "分隔线")]:
            rgb = frame(composing="shi")
            fill(rgb, *region)
            seen = ime.Observations(frame())
            seen.check(ime.STEPS[1], frame(composing="s"))
            seen.check(ime.STEPS[2], frame(composing="sh"))
            with self.assertRaisesRegex(ValueError, match):
                seen.check(ime.STEPS[3], rgb)

    def test_preedit_cannot_modify_content_or_leave_a_stray_glyph(self):
        seen = ime.Observations(frame())
        with self.assertRaisesRegex(ValueError, "状态"):
            seen.check(ime.STEPS[1], frame("note是", "s"))
        rgb = frame(composing="s")
        fill(rgb, 408, 88, 1, 6, "1f2328")
        with self.assertRaisesRegex(ValueError, "正文"):
            seen.check(ime.STEPS[1], rgb)
        with self.assertRaisesRegex(ValueError, "仍有预编辑"):
            seen.check(ime.STEPS[4], frame(composing="s"))

    def test_undo_must_only_drop_the_last_raw_commit(self):
        seen = ime.replay(self.folder)
        for body in ("note是", "note是xy"):
            with self.assertRaisesRegex(ValueError, "正文"):
                seen.check(ime.STEPS[-1], frame(body))

    def test_missing_settings_menu_or_wrong_reopen_is_rejected(self):
        original = ime.read_ppm
        for name in ("ime-layouts", "reopened2"):
            def wrong(path):
                if path.name == f"editor-{name}.ppm":
                    return frame(notice=True)
                return original(path)
            with patch.object(ime, "read_ppm", side_effect=wrong):
                with self.assertRaisesRegex(ValueError, "设置页|重开"):
                    ime.replay(self.folder)

    def test_always_accepting_pixels_fail_the_swaps(self):
        seen = ime.replay(self.folder)
        with patch.object(ime, "replay", return_value=seen), patch.object(seen, "check"):
            with self.assertRaisesRegex(ValueError, "误接受"):
                ime.verify(self.folder)

    def test_exact_utf8_bytes_and_exit_are_both_required(self):
        copies = {"NOTE0001.TXT": b"note", "NOTE0002.TXT": b"note\xe6\x98\xafx"}
        self.assertFalse(save_qemu.check_result("DESKTOP-OK", 0, copies, ime.EXPECTED))
        self.assertTrue(save_qemu.check_result("DESKTOP-OK", 1, copies, ime.EXPECTED))
        for text in (b"notex", b"noteshi x", "note时x".encode(), "note是xy".encode()):
            copies["NOTE0002.TXT"] = text
            self.assertTrue(save_qemu.check_result("DESKTOP-OK", 0, copies, ime.EXPECTED))


if __name__ == "__main__":
    unittest.main()
