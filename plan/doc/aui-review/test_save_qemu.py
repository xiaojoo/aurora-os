"""P1-1 保存探针的判据反例。仅需 Python 标准库。"""

import unittest

import save_qemu


class SaveProbeTests(unittest.TestCase):
    def test_monitor_click_uses_last_move_and_requires_a_complete_release(self):
        corner = {"target": [1270, 784], "reads": 4, "buttons": 0, "delta": [32, 32]}
        move = {"target": [582, 719], "reads": 4, "buttons": 0, "delta": [-88, 0]}
        down = {"event": "left-down", "buttons": 1, "reads": 4, "delta": [0, 0]}
        up = {"event": "left-up", "buttons": 0, "reads": 4, "delta": [0, 0]}
        events = [corner, move, down, up]
        self.assertEqual(save_qemu.last_pointer(events), ((582, 719), 4))
        for invalid in (events[:-1], [*events[:-1], dict(up, reads=3)],
                        [*events[:-1], dict(up, delta=[1, 0])],
                        [corner, dict(move, target=[1271, 784])]):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                save_qemu.last_pointer(invalid)

    def test_hardware_needs_a_matching_device_position(self):
        move = {"target": [582, 719], "reads": 4, "buttons": 0}
        with self.assertRaises(ValueError):
            save_qemu.last_pointer([move], hardware=True)
        move["position"] = [582, 719]
        self.assertEqual(save_qemu.last_pointer([move], hardware=True), ((582, 719), 4))

    def test_monitor_hand_rejects_one_pixel_shift_and_corner_residue(self):
        rgb = bytearray(1280 * 800 * 3)
        for color, offsets in [
            ("ffffff", [(-1, 0), (0, 0), (2, 5), (5, 5), (8, 6), (-5, 12), (5, 12)]),
            ("070a11", [(1, 2), (1, 3), (-2, 10)]),
        ]:
            for dx, dy in offsets:
                i = ((719 + dy) * 1280 + 582 + dx) * 3
                rgb[i:i + 3] = bytes.fromhex(color)
        save_qemu.check_monitor_hand(rgb, (582, 719), corner_visible=False)
        for point in [(581, 719), (582, 720)]:
            with self.assertRaises(ValueError):
                save_qemu.check_monitor_hand(rgb, point, corner_visible=False)
        with self.assertRaises(ValueError):
            save_qemu.check_monitor_hand(rgb, (582, 719), corner_visible=True)

    def test_continue_from_clamped_pointer_not_last_dock_slot(self):
        events = [{"target": [582, 719], "reads": 4, "buttons": 0},
                  {"target": [1270, 784], "reads": 4, "buttons": 0, "delta": [32, 32]}]
        self.assertEqual(save_qemu.last_pointer(events), ((1270, 784), 4))
        events.append({"event": "left-up", "buttons": 0, "reads": 4})
        self.assertEqual(save_qemu.last_pointer(events), ((1270, 784), 4))
        for invalid in [[], [{"reads": 3}], [{"target": [2, 3], "reads": 1}],
                        [{"target": [1280, 800], "reads": 4}],
                        [{"target": [1, 2], "position": [2, 1], "reads": 4}]]:
            with self.assertRaises(ValueError):
                save_qemu.last_pointer(invalid)

    def test_exit_and_disk_are_independent_requirements(self):
        copies = {"NOTE0001.TXT": b"note", "NOTE0002.TXT": b"notex"}
        check = save_qemu.check_result
        self.assertEqual(check("DESKTOP-OK", 0, copies), [])
        self.assertTrue(check("CONTENT-MISMATCH", 0, copies))
        self.assertTrue(check("DESKTOP-OK", 33, copies))
        for changed in [
            {"NOTE0002.TXT": b"notex"},
            {**copies, "NOTE0001.TXT": b"notex"},
            {**copies, "NOTE0002.TXT": b"note"},
            {**copies, "NOTE0003.TXT": b""},
        ]:
            self.assertTrue(check("DESKTOP-OK", 0, changed))
            self.assertEqual(len(check("CONTENT-MISMATCH", 0, changed)), 2)

    def test_only_focused_editor_can_confirm_a_save(self):
        rgb = bytearray(1280 * 800 * 3)

        def fill(x, y, width, height, color):
            for row in range(y, y + height):
                start = (row * 1280 + x) * 3
                rgb[start:start + width * 3] = bytes.fromhex(color) * width

        def state():
            return save_qemu.editor_state(rgb)

        # 文件窗口、钟表或纯标题栏变化都不能启动输入。
        self.assertIsNone(state())
        for x, color in [(88, "ff5f57"), (108, "febc2e"), (128, "28c840")]:
            fill(x, 23, 1, 1, color)
        self.assertIsNone(state())
        fill(80, 60, 10, 8, "295fce")
        fill(87, 656, 15, 6, "295fce")
        self.assertEqual(state(), "dirty")
        fill(180, 656, 22, 6, "525b68")
        self.assertEqual(state(), "dirty")
        fill(87, 656, 15, 6, "525b68")
        self.assertEqual(state(), "notice")
        fill(180, 656, 22, 6, "e9ebef")
        self.assertEqual(state(), "clean")
        fill(88, 23, 1, 1, "888888")
        self.assertIsNone(state())

    def test_reopen_requires_visible_text_and_distinct_first_lines(self):
        image = bytearray(1280 * 800 * 3)
        with self.assertRaises(ValueError):
            save_qemu.first_line(image)
        start = (91 * 1280 + 387) * 3
        image[start:start + 75] = bytes.fromhex("1f2328") * 25
        first = save_qemu.first_line(image)
        image[start + 75:start + 81] = bytes.fromhex("1e1f22") * 2  # 插入光标
        self.assertEqual(save_qemu.first_line(image), first)
        image[start + 75:start + 81] = bytes.fromhex("1f2328") * 2
        self.assertNotEqual(save_qemu.first_line(image), first)


if __name__ == "__main__":
    unittest.main()
