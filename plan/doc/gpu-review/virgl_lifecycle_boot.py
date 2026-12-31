"""Boot and audit the first VirGL context/resource lifecycle proof.

The proof intentionally stops before SUBMIT_3D.  GL must show the six fenced
control commands in order, while the same kernel on a 2D card must issue no
3D control command.  QEMU's trace is the independent command-order witness.
"""
from hashlib import file_digest, sha256
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "aurora-os/tools"))
import aurora
import esp_image

NAME = "t_gpu_virgl_lifecycle"
STEPS = ["ctx-create", "resource-create-3d", "ctx-attach-resource",
         "ctx-detach-resource", "resource-unref", "ctx-destroy"]
OPCODES = ["ctx_create", "res_create_3d", "ctx_res_attach", "ctx_res_detach",
           "res_unref", "ctx_destroy"]
PTR = r"(?:0x)?[0-9a-fA-F]+"
ACK = re.compile(rf"virtio_set_status vdev ({PTR}) val 1")
FEATURE = "virtio_gpu_features virgl "


def disk_hash(image):
    with image.open("rb") as disk:
        return file_digest(disk, "sha256").hexdigest()


def boot_identity(image, elf):
    with image.open("rb") as disk:
        disk.seek(esp_image.ESP_START_LBA * esp_image.SECTOR)
        files = esp_image.read_back(disk.read(262144 * esp_image.SECTOR))
    if files["/boot/aurora.bin"] != elf.read_bytes():
        raise ValueError("ESP kernel differs from supplied ELF")
    tests = aurora.ktests_in_elf(elf)
    if tests.count(NAME) != 1 or len(set(tests)) != len(tests):
        raise ValueError(f"expected an isolated {NAME} and unique ktests in ELF")
    return {path: sha256(data).hexdigest() for path, data in files.items()
            if not path.endswith("/")}, tests


def _records(log):
    start = log.find("[info] 0x00000000 ")
    body = log[start:] if start >= 0 else ""
    records = re.findall(r"^\[(\w+)\] 0x([0-9a-f]{8}) ([^\r\n]+)\r?$", body, re.M)
    return body, [(tag, text) for tag, _, text in records]


def check_trace(trace, gl):
    lines = trace.splitlines()
    starts = [i for i, line in enumerate(lines) if ACK.fullmatch(line)]
    if not starts:
        raise ValueError("missing VirtIO handshake")
    start = starts[-1]
    dev = ACK.fullmatch(lines[start])[1]
    status = f"virtio_set_status vdev {dev} val "
    bit = "1" if gl else "0"
    opening = [status + "0", status + "0", FEATURE + "0", status + "1", status + "3",
               FEATURE + bit, FEATURE + bit, status + "11", status + "15"]
    if lines[start - 3:start + 6] != opening:
        raise ValueError("incorrect reset, negotiation or DRIVER_OK")
    body = "\n".join(lines[start + 6:])
    if not gl:
        if any("virtio_gpu_cmd_" + op in body for op in OPCODES):
            raise ValueError("2D comparison emitted a 3D lifecycle command")
        return {"virgl": 0, "commands": [], "reset": True}
    positions = []
    for op in OPCODES:
        hits = [i for i, line in enumerate(lines) if i >= start and op in line]
        if not hits:
            raise ValueError(f"missing QEMU trace for {op}")
        positions.append(hits[-1])
    if positions != sorted(positions) or len(set(positions)) != len(positions):
        raise ValueError("3D lifecycle command order is not monotone")
    notify = [line for line in lines[start + 6:] if line.startswith("virtio_queue_notify")]
    fills = [line for line in lines[start + 6:] if "virtqueue_fill" in line]
    if len(notify) != len(STEPS) or len(fills) != len(STEPS):
        raise ValueError(f"expected six fenced completions, got notify={len(notify)} fill={len(fills)}")
    if any(not re.search(r" len 24 idx ", line) for line in fills):
        raise ValueError("lifecycle response was not a 24-byte fenced completion")
    return {"virgl": 1, "commands": OPCODES, "completions": len(fills), "reset": True}


def audit(log, rc, tests, trace, gl):
    body, rows = _records(log)
    errors = []
    starts = sorted(text[5:] for tag, text in rows if tag == "ktest" and text.startswith("next "))
    passed = sorted(text[:-5] for tag, text in rows if tag == "test" and text.endswith(" -> ok"))
    summary = [text for tag, text in rows if tag == "info" and text.startswith("ktests:")]
    lifecycle = [(tag, text) for tag, text in rows if text.startswith("gpu-virgl-lifecycle:")]
    expected_prefix = ["gpu-virgl-lifecycle: offered=", *[
        f"gpu-virgl-lifecycle: step={step} fence=" for step in STEPS]]
    observed = [text for _, text in lifecycle]
    if not observed or not observed[0].startswith(expected_prefix[0]):
        errors.append("missing lifecycle feature record")
    if gl and [text.startswith(prefix) for text, prefix in zip(observed[1:], expected_prefix[1:])] != [True] * len(STEPS):
        errors.append("lifecycle steps missing or out of order")
    if not gl and any("step=" in text for _, text in lifecycle):
        errors.append("2D comparison emitted lifecycle steps")
    if starts != sorted(tests) or passed != sorted(t + "" for t in tests):
        errors.append("ktest results disagree with ELF")
    n = len(tests)
    if summary != [f"ktests: total={n} passed={n} failed=0 table_invalid=false"]:
        errors.append("ktest summary mismatch")
    if any(tag in ("fatal", "panic", "FAIL") for tag, _ in rows):
        errors.append("serial contains fatal or failed records")
    if rc != 33 or rows[-2:] != [("info", "verdict: PASS"), ("exit", "qemu-exit=33")]:
        errors.append("missing PASS or QEMU did not exit 33")
    try:
        host = check_trace(trace, gl)
    except ValueError as exc:
        host = None
        errors.append(str(exc))
    return {"lifecycle_ok": not errors, "host": host, "steps": observed,
            "ktests": summary, "qemu_rc": rc, "errors": errors}


def boot(image, elf, out, gl, timeout):
    digest = disk_hash(image)
    files, tests = boot_identity(image, elf)
    qemu = Path(aurora.QEMU)
    share = qemu.parent / "share"
    code, template = share / "edk2-x86_64-code.fd", share / "edk2-i386-vars.fd"
    if not (code.is_file() and template.is_file()) or os.environ.get("AURORA_OVMF_CODE"):
        code, template = aurora.ovmf_files()
    out.mkdir(parents=True, exist_ok=False)
    (out / "vars.fd").write_bytes(template.read_bytes())
    model, display = (("virtio-gpu-gl-pci", "egl-headless") if gl
                      else ("virtio-gpu-pci", "none"))
    cmd = [str(qemu.resolve()), "-no-user-config", "-M", "q35", "-accel", "tcg",
           "-cpu", aurora.QEMU_CPU, "-smp", aurora.QEMU_SMP, "-m", "512M",
           "-drive", f"if=pflash,format=raw,readonly=on,file={code.resolve()}",
           "-drive", "if=pflash,format=raw,file=vars.fd",
           "-drive", f"format=raw,snapshot=on,file={image.resolve()}",
           "-serial", "file:serial.log", "-monitor", "none", "-no-reboot",
           "-device", f"isa-debug-exit,iobase={aurora.DEBUGEXIT_IOBASE},iosize=0x04",
           "-vga", "none", "-device", model + ",id=aurora-gpu", "-display", display,
           "-trace", "enable=virtio_gpu_*", "-trace", "enable=virtio_set_status",
           "-trace", "enable=virtio_queue_notify", "-trace", "enable=virtqueue_fill"]
    version = subprocess.check_output([cmd[0], "--version"], timeout=10, text=True).splitlines()[0]
    with (out / "qemu.log").open("wb") as stderr:
        try:
            rc = subprocess.run(cmd, cwd=out, timeout=timeout, stdin=subprocess.DEVNULL,
                                stdout=stderr, stderr=subprocess.STDOUT,
                                env=dict(os.environ, TMP=str(out.resolve()), TEMP=str(out.resolve()))).returncode
        except subprocess.TimeoutExpired:
            rc = -1
    log = (out / "serial.log").read_text(encoding="utf-8", errors="replace")
    trace = (out / "qemu.log").read_text(encoding="utf-8", errors="replace")
    result = audit(log, rc, tests, trace, gl)
    if disk_hash(image) != digest:
        result["errors"].append("base disk changed during boot")
    result.update(esp=files, image_sha256=digest, qemu=version, command=cmd, gl=gl)
    (out / "result.json").write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(json.dumps(result, indent=2, ensure_ascii=False))
    return int(bool(result["errors"]))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--elf", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--control-only", action="store_true")
    parser.add_argument("--timeout", type=int, default=300)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    if boot(args.image, args.elf, args.output / "control", False, args.timeout):
        return 1
    if not args.control_only and boot(args.image, args.elf, args.output / "gl", True, args.timeout):
        return 1
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.SubprocessError, KeyError) as exc:
        sys.exit(f"VirGL lifecycle boot failed: {exc}")
