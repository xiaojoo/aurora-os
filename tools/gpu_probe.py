#!/usr/bin/env python3
"""Check native QMP query-pci data, or inspect older saved HMP info pci logs."""
from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import asdict, dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from aurora import QmpSession  # noqa: E402
from gpu_matrix import BY_NAME, GPU_QDEV_ID  # noqa: E402


# Required MMIO windows for the unmodified QEMU models in gpu_matrix.
# Additional BARs (notably ROM and the standard VGA MMIO window) are legal.
_GPU_PCI = ("1af4:1050", 0x0380, {1: 4096, 4: 16384})
_EXPECTED = {
    "std-vga": ("1234:1111", 0x0300, {0: 16 << 20}),
    "virtio-vga": ("1af4:1050", 0x0300, {0: 8 << 20, 2: 16384, 4: 4096}),
    "virtio-gpu-pci": _GPU_PCI,
    "virtio-gpu-gl-pci": _GPU_PCI,
}


@dataclass
class PciDisplay:
    vendor: int
    device: int
    bus: int | None = None
    slot: int | None = None
    function: int | None = None
    class_name: str = ""
    class_code: int | None = None
    bars: dict[int, str | dict] = field(default_factory=dict)
    qdev_id: str = ""
    raw: list[str] = field(default_factory=list)

    @property
    def id(self) -> str:
        return f"{self.vendor:04x}:{self.device:04x}"


_ID_RE = re.compile(r"(?:PCI device|id)\s+([0-9a-f]{4})[:/]([0-9a-f]{4})", re.I)
_LOC_RE = re.compile(r"Bus\s+(\d+),\s*device\s+(\d+),\s*function\s+(\d+)", re.I)
_BAR_RE = re.compile(r"BAR(\d+)\s*:\s*(.+)", re.I)
_CLASS_RE = re.compile(r"\bclass(?:-id)?(?:\s*[:=]\s*|\s+)(?:0x)?([0-9a-f]{4})\b", re.I)


def parse_info_pci(text: str) -> list[PciDisplay]:
    """Parse QEMU HMP output without depending on one QEMU release's spacing."""
    devices: list[PciDisplay] = []
    current_loc: tuple[int, int, int] | None = None
    current: PciDisplay | None = None
    for line in text.splitlines():
        loc = _LOC_RE.search(line)
        if loc:
            current_loc = tuple(int(value) for value in loc.groups())
            if current is not None:
                devices.append(current)
                current = None
        match = _ID_RE.search(line)
        if match:
            if current is not None:
                devices.append(current)
            bus, slot, function = current_loc or (None, None, None)
            current = PciDisplay(int(match.group(1), 16), int(match.group(2), 16), bus, slot, function)
        if current is None:
            continue
        current.raw.append(line)
        class_match = _CLASS_RE.search(line)
        if class_match:
            current.class_code = int(class_match.group(1), 16)
        if match and re.search(r"\b(vga|display|3d controller)\b", line, re.I):
            current.class_name = line.strip()
        bar = _BAR_RE.search(line)
        if bar:
            current.bars[int(bar.group(1))] = bar.group(2).strip()
    if current is not None:
        devices.append(current)
    return devices


def display_devices(devices: list[PciDisplay]) -> list[PciDisplay]:
    # A class description may be absent or unstable. Trust the numeric code
    # whenever it is available and never count an unknown class as a GPU.
    return [item for item in devices if (
        item.class_code >> 8 == 0x03 if item.class_code is not None else bool(item.class_name)
    )]


def validate_devices(devices: list[PciDisplay], expected_id: str | None = None) -> list[str]:
    displays = display_devices(devices)
    errors: list[str] = []
    if not displays:
        errors.append("no display-class PCI device found")
    if len(displays) > 1:
        errors.append("multiple display devices found: " + ", ".join(item.id for item in displays))
    if expected_id and not any(item.id.lower() == expected_id.lower() for item in displays):
        errors.append(f"expected display device {expected_id}, got {[item.id for item in displays]}")
    for item in displays:
        if not (0 <= item.vendor <= 0xFFFF and 0 <= item.device <= 0xFFFF):
            errors.append(f"invalid PCI ID {item.vendor}:{item.device}")
    return errors


def parse_query_pci(buses: list[dict]) -> list[PciDisplay]:
    """Walk the whole PCI hierarchy so a second card behind a bridge is visible."""
    devices: list[PciDisplay] = []

    def visit(entries: list[dict]) -> None:
        for item in entries:
            cls = item["class_info"]
            if cls["class"] >> 8 == 0x03:
                pci_id = item["id"]
                gpu = PciDisplay(pci_id["vendor"], pci_id["device"], item["bus"], item["slot"],
                                 item["function"], cls.get("desc", ""), cls["class"],
                                 qdev_id=item["qdev_id"])
                for region in item["regions"]:
                    bar = region["bar"]
                    # JSON true and 1.0 would both alias the integer key 1.
                    if type(bar) is not int:
                        raise ValueError(f"invalid BAR number {bar!r}")
                    if bar in gpu.bars:
                        raise ValueError(f"duplicate BAR{bar} for {gpu.id}")
                    gpu.bars[bar] = region
                devices.append(gpu)
            if "pci_bridge" in item:
                bridge = item["pci_bridge"]
                if not isinstance(bridge, dict):
                    raise ValueError("pci_bridge must be an object")
                children = bridge.get("devices", [])
                if not isinstance(children, list):
                    raise ValueError("pci_bridge.devices must be an array")
                visit(children)

    for bus in buses:
        visit(bus["devices"])
    return devices


def validate_gpu(devices: list[PciDisplay], name: str) -> list[str]:
    """Require the one configured card, including the ID used by screendump."""
    pci_id, pci_class, windows = _EXPECTED[name]
    errors = validate_devices(devices, pci_id)
    for gpu in display_devices(devices):
        if gpu.qdev_id != GPU_QDEV_ID:
            errors.append(f"expected QEMU device {GPU_QDEV_ID}, got {gpu.qdev_id!r}")
        if gpu.class_code != pci_class:
            errors.append(f"{name} requires PCI class {pci_class:04x}, got {gpu.class_code!r}")
        if pci_class == 0x0380 and 0 in gpu.bars:
            errors.append(f"{name} unexpectedly has BAR0")
        for bar, size in windows.items():
            region = gpu.bars.get(bar)
            if (not isinstance(region, dict) or region.get("type") != "memory"
                    or type(region.get("size")) is not int or region["size"] != size):
                errors.append(f"{name} requires {size}-byte MMIO BAR{bar}, got {region!r}")
                continue
            # query-pci reports -1 for a BAR not yet assigned by firmware.
            address = region.get("address")
            if type(address) is not int or (address != -1 and (address < 0 or address % size)):
                errors.append(f"{name} has invalid BAR{bar} address {address!r}")
    return errors


def query_pci(port: int) -> list[PciDisplay]:
    """Use the structured QMP response. HMP omits sizes for unassigned BARs."""
    session = QmpSession(port)
    try:
        session._send({"execute": "query-pci", "id": "gpu-pci"})
        for _ in range(64):
            line = session.f.readline()
            if not line:
                raise ValueError("QMP disconnected before query-pci completed")
            reply = json.loads(line)
            if not isinstance(reply, dict):
                raise ValueError("malformed query-pci reply")
            if "error" in reply:
                raise ValueError(f"query-pci failed: {reply['error']}")
            if reply.get("id") == "gpu-pci":
                return parse_query_pci(reply["return"])
        raise ValueError("query-pci reply missing after 64 QMP messages")
    finally:
        session.close()


def probe_gpu(port: int, name: str | None = None, *, expected_id: str | None = None) -> dict:
    """Collect replayable device evidence and fail closed on QMP errors."""
    try:
        devices = query_pci(port)
        errors = validate_gpu(devices, name) if name else validate_devices(devices, expected_id)
    except (OSError, ValueError, KeyError, TypeError) as exc:
        return {"devices": [], "errors": [f"GPU probe failed: {exc}"]}
    return {"devices": [asdict(device) for device in devices], "errors": errors}


def _self_test() -> None:
    sample = """Bus 0, device 2, function 0:
  VGA controller: PCI device 1234:1111
    class=0x0300
    BAR0: 32 bit memory at 0x80000000 [0x1000000]
Bus 0, device 3, function 0:
  Display controller: PCI device 1af4:1050
    class=0x0380
    BAR1: 64 bit memory at 0x90000000 [0x1000]
"""
    parsed = parse_info_pci(sample)
    assert [item.id for item in parsed] == ["1234:1111", "1af4:1050"]
    assert parsed[0].bars[0].startswith("32 bit")
    assert validate_devices(parsed) == ["multiple display devices found: 1234:1111, 1af4:1050"]
    assert validate_devices(parsed[:1], "1234:1111") == []


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qmp-port", type=int, help="QMP TCP port of a running QEMU")
    expected = parser.add_mutually_exclusive_group()
    expected.add_argument("--expected-id", help="expected vendor:device ID")
    expected.add_argument("--config", choices=tuple(BY_NAME), help="verify the full QMP device configuration")
    parser.add_argument("--input", type=Path, help="parse saved `info pci` output instead of QMP")
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(argv)
    if args.self_test:
        _self_test()
        print("gpu_probe self-test: ok")
        return 0
    if args.input:
        if args.config:
            parser.error("--config requires --qmp-port; HMP text cannot establish BAR sizes")
        text = args.input.read_text(encoding="utf-8", errors="replace")
        devices = display_devices(parse_info_pci(text))
        errors = validate_devices(devices, args.expected_id)
        result = {"devices": [asdict(item) for item in devices], "errors": errors}
    elif args.qmp_port:
        result = probe_gpu(args.qmp_port, args.config, expected_id=args.expected_id)
    else:
        parser.error("one of --qmp-port or --input is required")
    if args.json:
        print(json.dumps(result, ensure_ascii=False, indent=2))
    else:
        for item in result["devices"]:
            gpu = PciDisplay(**item)
            location = "" if gpu.bus is None else f" bus={gpu.bus}:{gpu.slot}.{gpu.function}"
            print(f"{gpu.id}{location} {gpu.class_name or 'PCI device'} BARs={gpu.bars}")
        for error in result["errors"]:
            print("ERROR: " + error, file=sys.stderr)
    return 0 if not result["errors"] else 2


if __name__ == "__main__":
    raise SystemExit(main())
