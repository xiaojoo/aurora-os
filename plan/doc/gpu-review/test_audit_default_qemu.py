"""Mutate only disposable copies of the current driver, upstream of Popen."""
from contextlib import redirect_stdout
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import audit_default_qemu as audit


class HistoryTests(unittest.TestCase):
    def test_early_exit_or_another_process_cannot_supply_argv(self):
        with tempfile.TemporaryDirectory() as folder:
            driver = Path(folder) / "aurora.py"
            for action, message in (
                ("return 0", "did not launch QEMU"),
                ("raise SystemExit(0)", "exited before QEMU"),
                ("subprocess.Popen(['other-tool'])", "unexpected process"),
            ):
                with self.subTest(action=action):
                    driver.write_text(f"import subprocess\ndef main():\n    {action}\n", encoding="utf-8")
                    with self.assertRaisesRegex(AssertionError, message):
                        audit.capture_argv(driver, ())

    def test_unverified_history_is_rejected(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(
            audit.subprocess, "check_output", return_value=audit.DRIVER.read_bytes()
        ):
            with self.assertRaisesRegex(ValueError, "unexpected historical bytes"):
                audit.historical_driver(Path(folder))

    def test_real_cli_mutations(self):
        # Keep CRLF and all other inputs intact. Check the location as well as
        # the exit code, so a failed import or launch cannot count as a rejection.
        original = audit.DRIVER.read_bytes()
        cases = (
            ((), b'"-display", "none"', b'"-display", "sdl"', 20),
            ((), b'"-monitor", "none",', b'"-monitor", "none", "-vga", "none",', 24),
            ((), b'"-monitor", "none",', b'', 22),
            ((), b'"-no-reboot", "-monitor", "none"', b'"-monitor", "none", "-no-reboot"', 21),
            ((), b'"-drive", f"if=pflash,format=raw,file={vars_run}"',
             b'"-drive", f"if=pflash,format=raw,readonly=on,file={code}"', 12),
            (("--accel", "kvm"), b'"host" if use_accel', b'"max" if use_accel', 8),
            (("--features", "framebuffer"), b'not gpu and "framebuffer"', b'gpu and "framebuffer"', 24),
            (("--features", "wm"), b'not gpu and "framebuffer" in features',
             b'not gpu and "framebuffer" in enabled', 24),
        )
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            candidate = root / "tools/aurora.py"
            candidate.parent.mkdir()
            (root / "kernel").mkdir()
            manifest = "kernel/Cargo.toml"
            (root / manifest).write_bytes((audit.ROOT / manifest).read_bytes())
            for args, old, new, index in cases:
                with self.subTest(args=args, mutation=new):
                    self.assertEqual(original.count(old), 1)
                    candidate.write_bytes(original.replace(old, new))
                    with (
                        patch.object(audit, "DRIVER", candidate),
                        patch.object(audit, "CASES", ((args, {}),)),
                        redirect_stdout(io.StringIO()) as output,
                    ):
                        result = audit.main()
                    self.assertEqual(result, 1, output.getvalue())
                    self.assertRegex(output.getvalue(), rf"argv\[{index:02}\] .* != ")


if __name__ == "__main__":
    unittest.main()
