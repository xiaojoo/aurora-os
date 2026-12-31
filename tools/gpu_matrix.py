#!/usr/bin/env python3
"""GPU test configurations used by the G0 display baseline.

These variants are opt-in. The GL variant replaces the headless display
backend, so its arguments must not be appended to a command with -display none.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
from dataclasses import asdict, dataclass
from pathlib import Path

GPU_QDEV_ID = "aurora-gpu"


@dataclass(frozen=True)
class GpuConfig:
    name: str
    device: str
    display: str
    requires_gl: bool = False

    @property
    def qemu_args(self) -> tuple[str, ...]:
        args = ("-vga", "none", "-device", f"{self.device},id={GPU_QDEV_ID}")
        return args + ("-display", "gtk,gl=on") if self.requires_gl else args


CONFIGS: tuple[GpuConfig, ...] = (
    GpuConfig("std-vga", "VGA", "VGA"),
    GpuConfig("virtio-vga", "virtio-vga", "VirtIO VGA"),
    GpuConfig("virtio-gpu-pci", "virtio-gpu-pci", "VirtIO GPU PCI"),
    GpuConfig("virtio-gpu-gl-pci", "virtio-gpu-gl-pci", "VirtIO GPU GL PCI", True),
)
BY_NAME = {item.name: item for item in CONFIGS}


def get_config(name: str) -> GpuConfig:
    try:
        return BY_NAME[name]
    except KeyError as exc:
        choices = ", ".join(BY_NAME)
        raise ValueError(f"unknown GPU configuration {name!r}, choose one of {choices}") from exc


def qemu_extra(name: str) -> list[str]:
    """Return one explicit adapter and, for GL, its required display backend."""
    return list(get_config(name).qemu_args)


def find_qemu() -> str | None:
    explicit = os.environ.get("AURORA_QEMU")
    if explicit:
        return explicit
    root = Path(__file__).resolve().parents[1]
    bundled = root / ".tools" / "qemu" / ("qemu-system-x86_64.exe" if os.name == "nt" else "qemu-system-x86_64")
    return str(bundled) if bundled.exists() else shutil.which("qemu-system-x86_64")


def virgl_environment(qemu: str | None = None) -> dict[str, object]:
    """Report whether the host advertises the GL device and a GL display.

    This is an environment report, not an acceleration claim.  A real VirGL
    run still needs the QEMU window to start and a guest-side render test.
    """
    qemu = qemu or find_qemu()
    report: dict[str, object] = {
        "qemu": qemu,
        "qemu_present": bool(qemu and shutil.which(qemu)),
        "device_available": False,
        "display_available": False,
        "host_gpu_node": Path("/dev/dri").is_dir(),
    }
    if not qemu:
        report["reason"] = "qemu-system-x86_64 not found"
        return report
    try:
        device_help = subprocess.run(
            [qemu, "-device", "help"], capture_output=True, text=True, encoding="utf-8",
            errors="replace", timeout=10, check=False
        )
        display_help = subprocess.run(
            [qemu, "-display", "help"], capture_output=True, text=True, encoding="utf-8",
            errors="replace", timeout=10, check=False
        )
    except (OSError, subprocess.SubprocessError) as exc:
        report["reason"] = f"qemu probe failed: {exc}"
        return report
    device_text = device_help.stdout + device_help.stderr
    display_text = display_help.stdout + display_help.stderr
    # Check the exact pair that qemu_extra emits. virtio-vga-gl and SDL
    # cannot independently establish that this command line will work.
    report["device_available"] = device_help.returncode == 0 and bool(
        re.search(r'(?m)^\s*name\s+"virtio-gpu-gl-pci"', device_text)
    )
    report["display_available"] = display_help.returncode == 0 and bool(
        re.search(r"(?m)^\s*gtk\b", display_text)
    )
    report["qemu_returncode"] = device_help.returncode
    if not report["device_available"]:
        report["reason"] = "QEMU does not advertise virtio-gpu-gl-pci"
    elif not report["display_available"]:
        report["reason"] = "QEMU does not advertise the requested GTK backend"
    elif not report["host_gpu_node"] and os.name != "nt":
        report["reason"] = "no /dev/dri on this host; acceleration may fall back to llvmpipe"
    else:
        report["reason"] = "device and GTK advertised; GL context and hardware renderer unverified"
    return report


def _self_test() -> None:
    assert qemu_extra("std-vga") == ["-vga", "none", "-device", "VGA,id=aurora-gpu"]
    assert qemu_extra("virtio-gpu-gl-pci")[-2:] == ["-display", "gtk,gl=on"]
    assert len({config.name for config in CONFIGS}) == len(CONFIGS)
    try:
        get_config("does-not-exist")
    except ValueError:
        pass
    else:
        raise AssertionError("unknown configuration was accepted")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--list", action="store_true", help="list supported GPU configurations")
    parser.add_argument("--config", choices=tuple(BY_NAME), help="print one QEMU argument set")
    parser.add_argument("--check-virgl", action="store_true", help="report host VirGL prerequisites")
    parser.add_argument("--json", action="store_true", help="emit machine-readable output")
    parser.add_argument("--self-test", action="store_true", help="run deterministic host-side checks")
    args = parser.parse_args(argv)
    if args.self_test:
        _self_test()
        print("gpu_matrix self-test: ok")
        return 0
    if args.check_virgl:
        report = virgl_environment()
        print(json.dumps(report, ensure_ascii=False, indent=None if args.json else 2, sort_keys=True))
        return 0 if report["device_available"] and report["display_available"] else 2
    if args.config:
        config = get_config(args.config)
        if args.json:
            print(json.dumps({**asdict(config), "qemu_args": list(config.qemu_args)}, ensure_ascii=False))
        else:
            print(" ".join(qemu_extra(args.config)))
        return 0
    if args.list or not args.config:
        rows = [asdict(config) for config in CONFIGS]
        if args.json:
            print(json.dumps(rows, ensure_ascii=False, indent=2))
        else:
            for config in CONFIGS:
                suffix = " (requires GL display)" if config.requires_gl else ""
                print(f"{config.name:20} {config.device}{suffix}")
        return 0
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
