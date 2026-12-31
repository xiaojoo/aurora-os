"""Counterexamples for the byte comparison between the two P2 builds."""

import unittest

from compare_p2_retry import compare


class CompareTests(unittest.TestCase):
    first = b"header-code-abc-tail"
    rebuilt = b"header-code-abx-tail"
    section = (0, 3, 0, 0, 12, 3, 0, 0, 1, 0)
    loads = [{"offset": 7, "filesz": 5}]

    def test_only_nonloaded_strings_may_differ(self):
        result = compare(self.first, self.rebuilt, self.section, self.loads)
        self.assertIn("different=1 outside=0 PT_LOAD=1 identical", result)
        for other in (self.first, self.rebuilt.replace(b"code", b"cOde"),
                      self.rebuilt[:-1], self.rebuilt + b"x"):
            with self.subTest(other=other), self.assertRaises(ValueError):
                compare(self.first, other, self.section, self.loads)

    def test_section_must_be_outside_loaded_data(self):
        for loads in ([], [{"offset": 14, "filesz": 1}], [{"offset": 7, "filesz": 6}]):
            with self.subTest(loads=loads), self.assertRaisesRegex(ValueError, "PT_LOAD"):
                compare(self.first, self.rebuilt, self.section, loads)
        for section in ((0, 1, 0, 0, 12, 3), (0, 3, 2, 0, 12, 3), (0, 3, 0, 0, 12, 99)):
            with self.subTest(section=section), self.assertRaisesRegex(ValueError, "SHT_STRTAB"):
                compare(self.first, self.rebuilt, section, self.loads)
