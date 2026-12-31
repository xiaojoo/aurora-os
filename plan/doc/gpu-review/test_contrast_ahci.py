"""Check the disposable contrast patch against the driver and synthetic I/O."""
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import unittest

from contrast_ahci import instrument


DRIVER = Path(__file__).resolve().parents[2] / "aurora-os/kernel/src/driver/ahci.rs"


class ContrastAhciTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.source = DRIVER.read_text(encoding="utf-8")

    def test_same_driver_and_evidence_in_both_arms(self):
        normal = instrument(self.source, False, 300)
        quiet = instrument(self.source, True, 300)
        self.assertEqual(normal.replace("let skip = false &&", "let skip = true &&"), quiet)
        self.assertIn("let skip = true && n < 300;", quiet)
        self.assertIn("pub(crate) fn contrast_snapshot(n: u64) -> [u64; 8]", quiet)
        for operation in ("r32(ci)?", "r32(port_off(num, P_IS))?", "r32(port_off(num, P_SIG))?",
                          "dma_read8(", "fnv1a_step(", "ahci: 取证 口", "crate::log_warn!(",
                          "return Err(AhciError::BadCompletion", "return Err(AhciError::IssueStuck"):
            with self.subTest(operation=operation):
                self.assertGreater(self.source.count(operation), 0)
                self.assertEqual(quiet.count(operation), self.source.count(operation))
        self.assertLess(quiet.index("let contrast_ci ="), quiet.index("let contrast_is ="))
        self.assertLess(quiet.index("let contrast_is ="), quiet.index("let contrast_result ="))
        self.assertLess(quiet.index("contrast_result.is_ok()"), quiet.index("if !contrast_skip("))
        self.assertLess(quiet.index("if !contrast_skip("), quiet.index("ahci: 取证 口"))

    def test_reject_invalid_window_or_non_boolean(self):
        for switch, end in [(0, 300), ("false", 300), (True, 1), (True, 2**64), (True, 10.5)]:
            with self.subTest(switch=switch, end=end), self.assertRaisesRegex(ValueError, "window"):
                instrument(self.source, switch, end)

    def test_reject_repeat_changed_or_ambiguous_source(self):
        with self.assertRaisesRegex(ValueError, "already"):
            instrument(instrument(self.source, True, 300), False, 300)
        for key in ("fn collect_transfer(", '#[cfg(not(feature = "quiet-ahci"))]',
                    "ahci: 取证 口", "r32(port_off(num, P_IS))?", "hash = fnv1a_step(hash, b);",
                    "r32(port_off(num, P_SIG))?"):
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "changed"):
                instrument(self.source.replace(key, ""), False, 300)
        with self.assertRaisesRegex(ValueError, "changed"):
            instrument(self.source * 2, False, 300)

    @unittest.skipUnless(shutil.which("rustc"), "requires host rustc")
    def test_real_counter_code_boot_quiet_tail_and_faults(self):
        # Exercise exactly the generated counter helper without a guest or disk.
        harness = """
use core::sync::atomic::{AtomicU64, Ordering};
const ATA_READ_DMA_EXT: u8 = 0x25;
const ATA_WRITE_DMA_EXT: u8 = 0x35;
const FIS_TYPE_H2D: u8 = 0x27;

fn main() {
    let read = [0x27, 0x80, 0x25, 0, 0, 0, 0, 0xe0];
    let mut write = [0x27, 0x80, 0x35, 0, 80, 0, 0, 0xe0];
    assert!(!contrast_skip(5, read, 42, true));
    assert_eq!(contrast_snapshot(1), [0; 8]);
    assert!(contrast_skip(5, read, 42, true));
    assert!(contrast_skip(4, read, 1, true));
    assert!(contrast_skip(4, write, 2, true));
    assert_eq!(contrast_snapshot(2), [1, 1, 1, 0, 80, 2, 0, 3]);
    assert!(!contrast_skip(4, write, 3, false));
    assert!(!contrast_skip(3, read, 1, true));
    assert!(!contrast_skip(4, [0; 8], 1, true));
    assert!(contrast_skip(4, write, 4, true));
    assert_eq!(contrast_snapshot(3), [1, 2, 1, 0, 80, 4, 3, 4]);
    assert!(!contrast_skip(4, write, 5, true));
    assert_eq!(contrast_snapshot(4), [1, 3, 1, 0, 80, 5, 3, 4]);
    write[5] = 1;
    assert!(!contrast_skip(4, write, 6, true));
    assert!(!contrast_skip(5, write, 7, true));
    assert_eq!(contrast_snapshot(5), [1, 4, 1, 1, 336, 7, 5, 4]);
}
"""
        code = instrument(self.source, True, 3)
        with TemporaryDirectory() as directory:
            exe = Path(directory) / "counter.exe"
            subprocess.run(["rustc", "--edition=2021", "-o", str(exe), "-"],
                           input=harness + code[code.index("static CONTRAST_FRAME:"):],
                           text=True, check=True)
            subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    unittest.main()
