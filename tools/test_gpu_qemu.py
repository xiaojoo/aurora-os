"""Offline checks for the pre-GPU run command, including the CLI defaults."""
from __future__ import annotations

from contextlib import chdir, redirect_stdout
import io
import os
from pathlib import Path
import sys
import tempfile
from types import ModuleType
import unittest
from unittest.mock import patch


DRIVER = Path(__file__).resolve().with_name("aurora.py")


class CapturedLaunch(Exception):
    """Stop at the first process boundary, before any device or QMP activity."""


def capture_argv(driver: Path, args: tuple[str, ...], **overrides: str) -> list[str]:
    """Load each version with its own feature graph and identical, isolated inputs."""
    module = ModuleType("aurora")
    module.__file__ = str(driver.resolve())
    # Compile exactly the supplied source, even if a timestamp-matched .pyc exists.
    code = compile(driver.read_bytes(), module.__file__, "exec", dont_inherit=True)
    environment = {
        "PYTHONUTF8": "1", "PYTHONIOENCODING": "utf-8",
        "AURORA_BUILD": "run files", "AURORA_CARGO": "unused-cargo",
        "AURORA_QEMU": "test-qemu", "AURORA_OVMF_CODE": "code.fd",
        "AURORA_OVMF_VARS": "template.fd", **overrides,
    }

    def intercept(command, **kwargs):
        if not isinstance(command, list) or command[:1] != [environment["AURORA_QEMU"]]:
            raise AssertionError("unexpected process before the QEMU launch")
        raise CapturedLaunch(command)

    # BUILD and QEMU_MEM are read at import time. Keep the paths relative so the
    # actual argv can be compared directly, even with spaces in the drive names.
    with (
        tempfile.TemporaryDirectory() as folder, chdir(folder),
        patch.object(os, "environ", environment),
        patch.object(sys, "argv", [module.__file__, "run", *args]),
        patch("os.getpid", return_value=67),
        patch("socket.socket", side_effect=AssertionError("unexpected socket")),
        patch("subprocess.Popen", intercept), redirect_stdout(io.StringIO()),
    ):
        for name in ("test-qemu", "code.fd", "template.fd"):
            Path(name).touch()
        exec(code, vars(module))
        module.ensure_image = lambda features: b"fixture"
        try:
            module.main()
        except CapturedLaunch as launch:
            return launch.args[0]
        except SystemExit as exc:
            raise AssertionError(f"run exited before QEMU: {exc}") from exc
        raise AssertionError("run did not launch QEMU")


# ecee4d84:tools/aurora.py, replayed by doc/gpu-review/audit_default_qemu.py.
# Keep a literal baseline for source-only copies and hosts without Git history.
DEFAULT = [
    "test-qemu", "-M", "q35", "-m", "512M", "-smp", "4", "-cpu", "max",
    "-drive", "if=pflash,format=raw,readonly=on,file=code.fd",
    "-drive", f"if=pflash,format=raw,file={Path('run files/ovmf-vars.fd')}",
    "-drive", f"format=raw,file={Path('run files/aurora.img')}",
    "-serial", f"file:{Path('run files/serial.log')}",
    "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
    "-display", "none", "-no-reboot", "-monitor", "none",
]


class DefaultQemuTests(unittest.TestCase):
    def test_plain_run(self):
        self.assertEqual(capture_argv(DRIVER, ()), DEFAULT)

    def test_explicit_acceleration(self):
        for accel, cpu in (("kvm", "host"), ("tcg", "max"), ("whpx", "max")):
            with self.subTest(accel=accel):
                command = capture_argv(DRIVER, ("--accel", accel))
                self.assertEqual(command, DEFAULT[:8] + [cpu, "-accel", accel] + DEFAULT[9:])

    def test_legacy_framebuffer_and_user_options(self):
        command = capture_argv(DRIVER, ("--features", "framebuffer"),
                               AURORA_QEMU_EXTRA="-vga std", AURORA_QEMU_QMP="4555")
        self.assertEqual(command, DEFAULT + [
            "-vnc", "127.0.0.1:5907", "-vga", "std",
            "-qmp", "tcp:127.0.0.1:4555,server=on,wait=off",
        ])

    def test_indirect_framebuffer_keeps_default_display(self):
        # wm enables framebuffer transitively. Only the literal feature added VNC.
        self.assertEqual(capture_argv(DRIVER, ("--features", "wm")), DEFAULT)

    def test_explicit_vga_is_distinct_from_default(self):
        command = capture_argv(DRIVER, ("--gpu", "std-vga"), AURORA_QEMU_QMP="4555")
        self.assertEqual(command, DEFAULT + [
            "-vga", "none", "-device", "VGA,id=aurora-gpu",
            "-qmp", "tcp:127.0.0.1:4555,server=on,wait=off",
        ])


if __name__ == "__main__":
    unittest.main()
