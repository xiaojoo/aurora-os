"""Probe VirGL on two diskless, paused q35 guests. No Aurora kernel runs here."""
from contextlib import ExitStack
from hashlib import sha256
import argparse
import json
from pathlib import Path
import socket
import struct
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "aurora-os/tools"))
from gpu_matrix import find_qemu
from gpu_probe import parse_query_pci, validate_gpu


# A fixed, isolated q35 machine: 128 MiB RAM, one adapter at 00:01.0.
BAR4 = 0xF0000000
DESC, AVAIL, USED, REQUEST, RESPONSE = range(0x100000, 0x105000, 4096)
VERSION_1, VIRGL = 1 << 32, 1
HEADER = struct.Struct("<IIQII")


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def exchange(stream, command):
    """One bounded QMP exchange, skipping only asynchronous notifications."""
    # Like gpu_desktop._confirm, leave no unread LF when QEMU closes on quit.
    end = b"" if command == "quit" else b"\n"
    try:
        stream.write(json.dumps(dict(execute=command, id=command)).encode() + end)
        stream.flush()
        for _ in range(32):
            line = stream.readline(131072)
            require(line, "connection closed before reply")
            reply = json.loads(line)
            require(isinstance(reply, dict) and "error" not in reply, "invalid or error reply")
            if "event" in reply:
                continue
            require(reply.get("id") == command and "return" in reply, "unexpected reply")
            return reply["return"]
        raise ValueError("too many QMP events")
    except (OSError, ValueError) as exc:
        raise ValueError(f"QMP {command}: {exc}") from exc


class Adapter:
    def __init__(self, stream):
        self.stream = stream
        self.sequence = 0
        self.wire = []

    def command(self, text):
        self.stream.write(text.encode("ascii") + b"\n")
        self.stream.flush()
        line = self.stream.readline(16384).strip()
        if line == b"OK":
            return None
        require(line.startswith(b"OK 0x"), f"qtest failed: {line[:120]!r}")
        return line[5:].decode("ascii")

    def number(self, text):
        return int(self.command(text), 16)

    def pci(self, offset, value=None):
        self.command(f"outl 0xcf8 {0x80000800 + offset:#x}")
        if value is None:
            return self.number("inl 0xcfc")
        self.command(f"outl 0xcfc {value:#x}")

    def read(self, offset, width="l"):
        return self.number(f"read{width} {BAR4 + offset:#x}")

    def write(self, offset, value, width="l"):
        self.command(f"write{width} {BAR4 + offset:#x} {value:#x}")

    def memory(self, addr, data):
        self.command(f"write {addr:#x} {len(data)} 0x{data.hex()}")

    def map_bar(self):
        # Reject a changed layout before writing the PCI command register.
        require(self.pci(0) == 0x10501AF4, "unexpected PCI identity")
        offset = self.pci(0x34) & 255
        seen, windows = set(), {}
        while offset:
            require(64 <= offset <= 240 and not offset % 4 and offset not in seen,
                    "bad PCI capability list")
            seen.add(offset)
            header = self.pci(offset)
            kind = header >> 24
            if header & 255 == 9 and kind in (1, 2, 4):
                require(kind not in windows and (header >> 16 & 255) >= 16 and
                        self.pci(offset + 4) & 255 == 4 and self.pci(offset + 12) == 4096,
                        "unexpected VirtIO capability")
                windows[kind] = self.pci(offset + 8)
            offset = (header >> 8) & 255
        require(windows == {1: 0, 2: 0x3000, 4: 0x2000}, "unexpected BAR4 layout")
        self.pci(0x20, BAR4)
        self.pci(0x24, 0)
        self.pci(4, 6)
        require(self.pci(0x20) & ~15 == BAR4 and self.pci(0x24) == 0 and
                self.pci(4) & 6 == 6, "BAR4 or bus master disabled")

    def status(self, value):
        self.write(20, value, "b")
        require(self.read(20, "b") == value, f"status {value} rejected")

    def prepare(self, gl):
        self.map_bar()
        for status in (0, 1, 3):
            self.status(status)
        offered = 0
        for page in range(2):
            self.write(0, page)
            offered |= self.read(4) << (page * 32)
        selected = VERSION_1 | (VIRGL if gl else 0)
        require(offered & (VERSION_1 | VIRGL) == selected, "wrong VERSION_1/VIRGL bits")
        for page in range(2):
            word = (selected >> (page * 32)) & 0xffffffff
            self.write(8, page)
            self.write(12, word)
            require(self.read(12) == word, "guest feature readback")
        self.status(11)  # FEATURES_OK
        self.write(22, 0, "w")
        require(self.read(24, "w") >= 8 and self.read(30, "w") == 0 and
                self.read(28, "w") == 0, "unexpected controlq")
        self.write(24, 8, "w")
        for offset, base in ((32, DESC), (40, AVAIL), (48, USED)):
            self.write(offset, base)
            self.write(offset + 4, 0)
        self.write(28, 1, "w")
        require(self.read(28, "w") == 1, "controlq disabled")
        self.status(15)  # DRIVER_OK
        count = self.read(0x200c)
        require(count == (2 if gl else 0), "expected exactly the VirGL pair or a 2D control")
        self.wire.append(f"features {offered:016x} {selected:016x} {count}")
        return dict(offered=f"{offered:016x}", selected=f"{selected:016x}", count=count)

    def request(self, opcode, first, second, capacity):
        self.sequence += 1
        n = self.sequence
        require(n <= 4 and 24 < capacity <= 4096, "invalid controlq limits")
        raw = HEADER.pack(opcode, 1, n, 0, 0) + struct.pack("<II", first, second)
        self.memory(REQUEST, raw)
        self.memory(RESPONSE, bytes(capacity))
        self.memory(DESC, struct.pack("<QIHHQIHH", REQUEST, len(raw), 1, 1, RESPONSE, capacity, 2, 0))
        self.command(f"writew {AVAIL + 4 + (n-1)*2:#x} 0")
        self.command(f"writew {AVAIL + 2:#x} {n}")
        self.write(0x3000, 0, "w")
        deadline = time.monotonic() + 3
        while True:
            used = self.number(f"readw {USED+2:#x}")
            if used == n:
                break
            require(used == n - 1 and time.monotonic() < deadline, "controlq completion missing")
            time.sleep(.005)
        entry = USED + 4 + (n-1)*8
        require(self.number(f"readl {entry:#x}") == 0 and
                self.number(f"readl {entry+4:#x}") == capacity, "wrong used head or size")
        reply = bytes.fromhex(self.command(f"read {RESPONSE:#x} {capacity}"))
        require(len(reply) == capacity, "short qtest memory read")
        expect = 0x1102 if opcode == 0x108 else 0x1103
        require(HEADER.unpack_from(reply) == (expect, 1, n, 0, 0), "bad control reply or fence")
        self.wire.append(f"{raw.hex()} {reply.hex()}")
        return reply[HEADER.size:]

    def collect(self, gl):
        result = self.prepare(gl)
        caps = []
        for index in range(result["count"]):
            info = self.request(0x108, index, 0, 40)
            cid, version, size, padding = struct.unpack("<4I", info)
            require(cid == index + 1 and version == cid and not padding and 4 <= size <= 4072,
                    "unexpected capset metadata for this fixture")
            data = self.request(0x109, cid, version, 24 + size)
            require(len(data) == size and any(data), "empty or truncated capset")
            caps.append(dict(id=cid, version=version, bytes=size, sha256=sha256(data).hexdigest()))
        require(self.read(20, "b") == 15, "device not ready after queries")
        self.status(0)
        return dict(**result, capsets=caps, reset=True)


def capture(qemu, gl):
    model, display = ("virtio-gpu-gl-pci", "egl-headless") if gl else ("virtio-gpu-pci", "none")
    args = [qemu, "-no-user-config", "-nodefaults", "-machine", "q35,accel=tcg", "-m", "128M",
            "-S", "-vga", "none", "-device", model + ",id=aurora-gpu,addr=1",
            "-display", display, "-qtest-log", "none"]
    with ExitStack() as stack:
        # Clients connect back to two short-lived loopback listeners. No public QMP port.
        listeners = []
        for option in ("-qmp", "-qtest"):
            listener = stack.enter_context(socket.socket())
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            listener.settimeout(5)
            listeners.append(listener)
            args.extend([option, f"tcp:127.0.0.1:{listener.getsockname()[1]},server=off"])
        with subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                              stderr=subprocess.PIPE) as proc:
            try:
                streams = []
                for listener in listeners:
                    conn = stack.enter_context(listener.accept()[0])
                    conn.settimeout(5)
                    streams.append(stack.enter_context(conn.makefile("rwb")))
                qmp, qt = streams
                version = json.loads(qmp.readline(8192))["QMP"]["version"]["qemu"]
                exchange(qmp, "qmp_capabilities")
                status = exchange(qmp, "query-status")
                require(status["running"] is False and status["status"] == "prelaunch", "guest ran")
                devices = parse_query_pci(exchange(qmp, "query-pci"))
                errors = validate_gpu(devices, model)
                require(not errors, str(errors))
                card, = devices
                require((card.bus, card.slot, card.function) == (0, 1, 0), "wrong PCI slot")
                adapter = Adapter(qt)
                result = adapter.collect(gl)
                require(exchange(qmp, "query-status") == status, "guest state changed")
                require(exchange(qmp, "quit") == {}, "missing quit reply")
                require(proc.wait(timeout=5) == 0, "QEMU exit failure")
            except Exception as exc:
                if proc.poll() is None:
                    proc.kill()
                detail = proc.communicate()[1].decode(errors="replace")[:300]
                raise ValueError(f"{model}: {exc}; QEMU: {detail}") from exc
            finally:
                if proc.poll() is None:
                    proc.kill()
    return dict(qemu=version, model=model, display=display, pci=card.id,
                guest="prelaunch", **result), adapter.wire


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new evidence directory")
    parser.add_argument("--control-only", action="store_true", help="check only the 2D baseline")
    args = parser.parse_args()
    qemu = find_qemu()
    require(qemu, "QEMU unavailable; set AURORA_QEMU")
    baseline, _ = capture(qemu, False)
    report = dict(control=baseline)
    if not args.control_only:
        report["gl"], wire = capture(qemu, True)
        require(baseline["qemu"] == report["gl"]["qemu"], "different QEMU versions")
    args.output.mkdir(parents=True, exist_ok=False)
    if not args.control_only:
        (args.output / "virgl-wire.txt").write_bytes(("\n".join(wire) + "\n").encode("ascii"))
    summary = json.dumps(report, indent=2) + "\n"
    (args.output / "virgl.json").write_bytes(summary.encode("ascii"))
    print(summary, end="")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"VirGL probe failed: {error}")
