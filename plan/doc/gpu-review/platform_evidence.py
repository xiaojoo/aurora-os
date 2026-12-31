"""Guest identity for the archived 1280x800 G6 runs on QEMU q35."""

import re


def check_platform(log, board, accel):
    cpu = {
        "kvm": "kvm=true kvm_clock=true signature=[75, 86, 77, 75, 86, 77, 75, 86, 77, 0, 0, 0]",
        "tcg": "kvm=false kvm_clock=false signature=[84, 67, 71, 84, 67, 71, 84, 67, 71, 84, 67, 71]",
    }[accel]
    device = {
        "virtio-vga": "1af4 dev=0x1050 cfg08=0x03000001",
        "virtio-gpu-pci": "1af4 dev=0x1050 cfg08=0x03800001",
        "std-vga": "1234 dev=0x1111 cfg08=0x03000002",
    }[board]
    # Two negative runs have multi-line guest output and a shell prompt before
    # an info prefix. Count record headers, not physical lines.
    records = re.findall(r"\[\w+\] 0x([0-9a-f]{8}) ([^\r\n]+)", log)
    if (not records or not records[0][1].startswith("boot-ok: aurora stage0 ")
            or log.count("boot-ok:") != 1 or any(int(seq, 16) != i for i, (seq, _) in enumerate(records))):
        raise ValueError("missing boot or broken serial sequence")
    messages = [msg for _, msg in records]
    if [m for m in messages if m.startswith("cpu: hypervisor=")] != ["cpu: hypervisor=true " + cpu]:
        raise ValueError(f"wrong accelerator, expected {accel}")
    pci = [m for m in messages if m.startswith("pci: 0000:02.0 ") or
           m.startswith("pci: 0000:") and " cfg08=0x03" in m]
    if len(pci) != 1 or not pci[0].startswith("pci: 0000:02.0 vend=0x" + device + " "):
        raise ValueError(f"wrong serial PCI device, expected {board} at 0000:02.0")
