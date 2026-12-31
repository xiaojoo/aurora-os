"""Boot the same Aurora gpu-virgl image with GL and 2D cards, or either card alone."""
import argparse
from hashlib import file_digest, sha256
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


NAME = "t_gpu_virgl"
FIXTURE = json.loads((HERE / "virgl.json").read_bytes())
RESET = re.compile(r"gpu-virgl: reset=true reclaimed=true "
                   r"before=(\(\(\d+, \d+\), \d+, \d+\)) after=\1")
PTR = r"(?:0x)?[0-9a-fA-F]+"
ACK = re.compile(rf"virtio_set_status vdev ({PTR}) val 1")
SCANOUT_ERROR = "virtio_gpu_virgl_process_cmd: ctrl 0x103, error 0x1203"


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
    if tests.count(NAME) != 1 or "t_gpu_scanout" in tests or len(set(tests)) != len(tests):
        raise ValueError(f"expected an isolated {NAME} and unique ktests in ELF")
    return {path: sha256(data).hexdigest() for path, data in files.items() if not path.endswith("/")}, tests


def check_trace(trace, expected):
    """Check the last driver negotiation, excluding earlier firmware scanout traffic.

    The VM has one VirtIO device. QEMU logs a pair of feature updates for
    the two writes, then a pair of status zeros and a feature clear at reset.
    """
    lines = trace.splitlines()
    starts = [i for i, line in enumerate(lines) if ACK.fullmatch(line)]
    if not starts:
        raise ValueError("missing VirtIO handshake")
    start = starts[-1]
    dev = ACK.fullmatch(lines[start])[1]
    status = f"virtio_set_status vdev {dev} val "
    feature = "virtio_gpu_features virgl "
    bit = str(int(expected["selected"], 16) & 1)
    opening = [status + "0", status + "0", feature + "0", status + "1", status + "3",
               feature + bit, feature + bit, status + "11", status + "15"]
    if start < 3 or lines[start-3:start+6] != opening:
        raise ValueError("incorrect reset, negotiation or DRIVER_OK")
    # Match the notification and used entry on the very same control queue.
    pos = start + 6
    queue = None
    lengths = []
    for cap in expected["capsets"]:
        for size in (40, 24 + cap["bytes"]):
            notify = re.fullmatch(rf"virtio_queue_notify vdev {dev} n 0 vq ({PTR})",
                                  lines[pos] if pos < len(lines) else "")
            if not notify or (queue and notify[1] != queue):
                raise ValueError("missing or mismatched controlq notification")
            queue = notify[1]
            if pos + 1 >= len(lines) or not re.fullmatch(
                    rf"virtqueue_fill vq {queue} elem {PTR} len {size} idx 0", lines[pos+1]):
                raise ValueError(f"expected {size}-byte controlq completion")
            lengths.append(size)
            pos += 2
    # A final status zero can also be emitted as QEMU exits.
    reset = [status + "0", status + "0", feature + "0"]
    if lines[pos:] not in (reset, reset + [status + "0"]):
        raise ValueError("unexpected command, incomplete device reset or trailing event")
    return dict(virgl=int(bit), used=lengths, reset=True,
                earlier_scanout_errors=lines[:start-3].count(SCANOUT_ERROR))


def audit(log, rc, tests, expected, trace):
    # Firmware may leave a partial ANSI line immediately before the first
    # record. From stage0 onward every complete line must be accounted for.
    start_log = log.find("[info] 0x00000000 ")
    body = log[start_log:] if start_log >= 0 else ""
    records = re.findall(r"^\[(\w+)\] 0x([0-9a-f]{8}) ([^\r\n]+)\r?$", body, re.M)
    rows = [(tag, text) for tag, _, text in records]
    required = [("ktest", "next " + NAME),
                ("info", "gpu-virgl: offered={offered} selected={selected} count={count}".format(**expected))]
    for i, cap in enumerate(expected["capsets"]):
        required.append(("info", ("gpu-virgl: index={} id={id} version={version} bytes={bytes} "
                                  "sha256={sha256}").format(i, **cap)))
    resets = [text for tag, text in rows if tag == "info" and RESET.fullmatch(text)]
    required += [("info", resets[0] if resets else ""), ("test", NAME + " -> ok")]
    start = rows.index(required[0]) if required[0] in rows else -1
    captured = [(tag, text) for tag, text in rows if text.startswith("gpu-virgl:")]
    gpu_ok = (start >= 0 and len(resets) == 1 and rows.count(required[0]) == 1
              and rows.count(required[-1]) == 1 and rows[start:start + len(required)] == required
              and captured == required[1:-1] and log.count("gpu-virgl:") == len(captured))
    failed = [text for tag, text in rows if tag == "FAIL"]
    errors = []
    if not gpu_ok:
        errors.append("missing, out-of-order or mismatched gpu-virgl records")
    if (not records or not records[0][2].startswith("boot-ok: aurora stage0 ")
            or log.count("boot-ok:") != 1 or len(records) != len(body.splitlines())
            or not body.endswith("\n")
            or any(i != int(seq, 16) for i, (_, seq, _) in enumerate(records))):
        errors.append("missing boot or broken serial sequence")
    passed = sorted(text for tag, text in rows if tag == "test")
    started = sorted(text[5:] for tag, text in rows if tag == "ktest" and text.startswith("next "))
    summary = [text for tag, text in rows if tag == "info" and text.startswith("ktests:")]
    n = len(tests)
    if (failed or started != sorted(tests) or passed != sorted(t + " -> ok" for t in tests)
            or summary != [f"ktests: total={n} passed={n} failed=0 table_invalid=false"]
            or any(tag in ("fatal", "panic") for tag, _ in rows)):
        errors.append("ktest results disagree with ELF or contain failures")
    end = [(tag, text) for tag, text in rows if tag == "exit" or text.startswith("verdict:")]
    if rc != 33 or end != [("info", "verdict: PASS"), ("exit", "qemu-exit=33")] or rows[-2:] != end:
        errors.append("missing PASS or QEMU did not exit 33")
    host = None
    try:
        host = check_trace(trace, expected)
    except ValueError as error:
        errors.append(str(error))
    return dict(gpu_ok=gpu_ok and host is not None, markers=captured, host=host,
                ktests=summary, failed=failed, qemu_rc=rc, errors=errors)


def boot(image, out, control, timeout, files, tests, digest):
    expected = FIXTURE["control" if control else "gl"]
    qemu = Path(aurora.QEMU)
    share = qemu.parent / "share"
    code, template = share / "edk2-x86_64-code.fd", share / "edk2-i386-vars.fd"
    if not (code.is_file() and template.is_file()) or os.environ.get("AURORA_OVMF_CODE"):
        code, template = aurora.ovmf_files()
    out.mkdir(parents=True, exist_ok=False)
    (out / "vars.fd").write_bytes(template.read_bytes())
    # Keep paths local to this run, including snapshot scratch and writable NVRAM.
    cmd = [str(qemu.resolve()), "-no-user-config", "-M", "q35", "-accel", "tcg",
           "-cpu", aurora.QEMU_CPU, "-smp", aurora.QEMU_SMP, "-m", "512M",
           "-drive", f"if=pflash,format=raw,readonly=on,file={code.resolve()}",
           "-drive", "if=pflash,format=raw,file=vars.fd",
           "-drive", f"format=raw,snapshot=on,file={image.resolve()}",
           "-serial", "file:serial.log", "-monitor", "none", "-no-reboot",
           "-device", f"isa-debug-exit,iobase={aurora.DEBUGEXIT_IOBASE},iosize=0x04",
           "-vga", "none", "-device", expected["model"] + ",id=aurora-gpu",
           "-display", expected["display"], "-trace", "enable=virtio_gpu_*",
           "-trace", "enable=virtio_set_status", "-trace", "enable=virtio_queue_notify",
           "-trace", "enable=virtqueue_fill"]
    version = subprocess.check_output([cmd[0], "--version"], timeout=10, text=True).splitlines()[0]
    with (out / "qemu.log").open("wb") as stderr:
        try:
            rc = subprocess.run(cmd, cwd=out, timeout=timeout, stdin=subprocess.DEVNULL,
                                stdout=stderr, stderr=subprocess.STDOUT,
                                env=dict(os.environ, TMP=str(out.resolve()), TEMP=str(out.resolve()))).returncode
        except subprocess.TimeoutExpired:
            rc = -1
    serial = out / "serial.log"
    log = serial.read_text(encoding="utf-8", errors="replace") if serial.exists() else ""
    trace = (out / "qemu.log").read_text(encoding="utf-8", errors="replace")
    result = audit(log, rc, tests, expected, trace)
    if disk_hash(image) != digest:
        result["errors"].append("base disk changed during boot")
    result.update(esp=files, image_sha256=digest, qemu=version, command=cmd, control_only=control)
    summary = json.dumps(result, indent=2, ensure_ascii=False) + "\n"
    (out / "result.json").write_bytes(summary.encode("utf-8"))
    print(summary, end="")
    return int(bool(result["errors"]))


def run(image, elf, out, control, timeout, pair=False):
    digest = disk_hash(image)
    files, tests = boot_identity(image, elf)
    if not pair:
        return boot(image, out, control, timeout, files, tests, digest)
    out.mkdir(parents=True, exist_ok=False)
    for name, baseline in (("gl", False), ("control", True)):
        if boot(image, out / name, baseline, timeout, files, tests, digest):
            return 1
    return 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--elf", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--control-only", action="store_true", help="boot the 2D comparison card")
    mode.add_argument("--pair", action="store_true", help="boot GL then 2D on the same disk")
    parser.add_argument("--timeout", type=int, default=300)
    args = parser.parse_args()
    try:
        sys.exit(run(args.image, args.elf, args.output, args.control_only, args.timeout, args.pair))
    except (OSError, ValueError, AssertionError, KeyError, subprocess.SubprocessError) as exc:
        sys.exit(f"VirGL boot failed: {exc}")
