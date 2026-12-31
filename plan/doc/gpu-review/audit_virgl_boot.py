"""Read-only replay of the A.16 boots and the two separate KVM retries."""
from hashlib import sha256
import json
from pathlib import Path
import re
import sys

import virgl_boot as boot


REPO = boot.HERE.parents[1] / "aurora-os"
ROOT = REPO / "build/gpu-verify/virgl-g7"
BOOTS = ROOT / "kernel-ySyTS5Ge"
MATRIX = ROOT / "matrix-cP8yHwnz"
# Do not run the original verify.py. It rewrites the boot and source lists.
# Pin the two archives independently of build/. The boot list covers source.sha256.
BOOT_SUMS = "22219b8f2ee0a946eb283ffca1e27e6c66c8723fcd7bd1aa0e2392091d3885b9"
MATRIX_SUMS = "fbaa261b5734901a6679a76997c22fb46765d166e247d83a8688e48cacb89276"
LEDGER = "before=((1, 1), 0, 22) after=((1, 1), 0, 22)"
FAULT = "gpu-virgl: run=Err(Queue(Protocol(BufferTooSmall { needed: 332, actual: 24 }))) " + LEDGER


def require(ok, message):
    if not ok:
        raise ValueError(message)


def manifest(path, base, count, digest):
    data = path.read_bytes()
    require(sha256(data).hexdigest() == digest, f"changed manifest: {path.name}")
    entries = {}
    for row in data.decode("utf-8").splitlines():
        expected, name = row.split("  ", 1)
        require(name not in entries, f"duplicate entry: {name}")
        require(boot.disk_hash(base / name) == expected, f"changed file: {name}")
        entries[name] = expected
    require(len(entries) == count, f"{path.name}: expected {count} entries")
    return entries


def refusal(serial, trace, tests):
    """A failed normal audit alone does not establish the intended failure."""
    rows = serial.splitlines()
    diagnostics = [line for line in rows if line.startswith(("[fatal]", "[panic]", "[FAIL]"))]
    require(len(diagnostics) == 2 and diagnostics[0].startswith("[fatal] ")
            and diagnostics[0].endswith(" " + FAULT)
            and diagnostics[1].startswith("[FAIL] ") and diagnostics[1].endswith(" t_gpu_virgl -> failed"),
            "unexpected fault")
    i = rows.index(diagnostics[0])
    require(i >= 2 and rows[i-2].endswith(" next t_gpu_virgl")
            and rows[i-1].endswith(" gpu-virgl: offered={offered} selected={selected} count=2".format(
                **boot.FIXTURE["gl"])) and rows[i+1:i+2] == diagnostics[1:]
            and serial.count("gpu-virgl:") == 2, "wrong failure point")
    passed = re.findall(r"^\[test\] 0x[0-9a-f]{8} (.+)$", serial, re.M)
    started = re.findall(r"^\[ktest\] 0x[0-9a-f]{8} next (.+)$", serial, re.M)
    require(sorted(started) == sorted(tests)
            and sorted(passed) == sorted(t + " -> ok" for t in tests if t != boot.NAME)
            and rows[-2].startswith("[warn] ") and rows[-2].endswith(" verdict: FAIL")
            and rows[-1].startswith("[exit] ") and rows[-1].endswith(" qemu-exit=35"),
            "wrong fault test set or exit")

    # Remove exactly one metadata exchange, then require a full GL handshake
    # and immediate reset using the same device/feature rules as a normal run.
    lines = trace.splitlines()
    starts = [i for i, line in enumerate(lines) if boot.ACK.fullmatch(line)]
    require(starts, "missing fault handshake")
    pos = starts[-1] + 6
    dev = boot.ACK.fullmatch(lines[starts[-1]])[1]
    require(len(lines) >= pos + 2, "missing fault exchange")
    notify = re.fullmatch(rf"virtio_queue_notify vdev {dev} n 0 vq ({boot.PTR})", lines[pos])
    require(notify and re.fullmatch(
        rf"virtqueue_fill vq {notify[1]} elem {boot.PTR} len 40 idx 0", lines[pos+1]),
        "expected one 40-byte controlq completion")
    boot.check_trace("\n".join(lines[:pos] + lines[pos+2:]), dict(boot.FIXTURE["gl"], capsets=[]))


def check_boot(label, files, tests, digest):
    root = BOOTS / label
    saved = json.loads((root / "result.json").read_bytes())
    serial = (root / "serial.log").read_text("utf-8")
    trace = (root / "qemu.log").read_text("utf-8")
    control = label.endswith("/control") or label == "wsl-01"
    fault = label == "refusal-gl"
    require(saved["esp"] == files and saved["image_sha256"] == digest
            and saved["control_only"] is control, f"{label}: disk or card mismatch")
    observed = boot.audit(serial, 35 if fault else 33, tests,
                          boot.FIXTURE["control" if control else "gl"], trace)
    observed["markers"] = [list(row) for row in observed["markers"]]
    require(all(saved[k] == v for k, v in observed.items()), f"{label}: result.json mismatch")
    if fault:
        refusal(serial, trace, tests)
        require(observed["failed"] == ["t_gpu_virgl -> failed"]
                and observed["ktests"] == ["ktests: total=119 passed=118 failed=1 table_invalid=false"]
                and "missing boot or broken serial sequence" not in observed["errors"],
                f"{label}: wrong refusal")
    else:
        require(not observed["errors"] and observed["markers"][-1][1].endswith(" " + LEDGER),
                f"{label}: invalid boot or resource ledger")
    return dict(elf=files["/boot/aurora.bin"], image=digest, **observed)


def boots():
    reports = {}
    for disk, elf, labels in (
        ("aurora", "virgl", ("pair-01/gl", "pair-01/control", "pair-02/gl", "pair-02/control", "wsl-01")),
        ("restore", "restore", ("restore/gl", "restore/control")),
        ("refusal", "refusal", ("refusal-gl",)),
    ):
        image = BOOTS / (disk + ".img")
        files, tests = boot.boot_identity(image, BOOTS / (elf + ".elf"))
        require(len(tests) == 119, f"{elf}: expected 119 tests")
        digest = boot.disk_hash(image)
        for label in labels:
            reports[label] = check_boot(label, files, tests, digest)
    require(reports == json.loads((BOOTS / "verified.json").read_bytes()), "verified.json mismatch")
    for shot in ("g4", "g4-initial"):
        frame = Path(shot) / "gpu-frame-000.ppm"
        require((BOOTS / "old2d-evidence" / frame).read_bytes()
                == (BOOTS / "normal2d-evidence" / frame).read_bytes(), f"{shot}: 2D frame mismatch")
    for name in ("virgl.json", "virgl-wire.txt"):
        require((BOOTS / "qtest-new" / name).read_bytes() == (boot.HERE / name).read_bytes(),
                f"{name}: qtest mismatch")
    for name in ("check.log", "restore-check-git.log"):
        require((BOOTS / name).read_text("utf-8").count("[ ok ]") == 56, f"{name}: check count")


def retry_log(folder, elf, expected, verdict):
    run = MATRIX / folder
    digest = boot.disk_hash(elf)
    row = (run / "run-times.tsv").read_text("utf-8").strip().split("\t")
    require(digest == expected == (run / "run-001.sha256").read_text().split()[0]
            and f"elf_sha256={digest}" in (run / "image-info.txt").read_text().splitlines()
            and row[1:3] == [folder, verdict] and row[4:] == [digest[:12], "qemu"],
            f"{folder}: retry identity or verdict mismatch")
    return (run / "run-001.log").read_text("utf-8")


def retries():
    original = MATRIX / "original"
    runs = (original / "run-times.tsv").read_text().splitlines()
    require(len(runs) == 30 and runs[8].split("\t")[1:3] == ["fault-lock-reentrant", "HANG"]
            and (original / "serial.log").read_text("utf-8").rstrip().endswith(" next t_release_host_lifetime"),
            "unexpected matrix checkpoint")
    stalled = (original / "run-009.log").read_bytes()
    require(stalled == (BOOTS / "fault-lock-original.log").read_bytes()
            and stalled.rstrip().endswith(b" next t_proc_job_wait"), "wrong timeout record")
    sha = (original / "run-009.sha256").read_text().split()[0]
    log = retry_log("fault-lock-reentrant", original / f"crash-{sha[:12]}.elf", sha, "EXCEPTION")
    ok, msg = boot.aurora.l4_exit_cascade(log, "L4 sync: 重入获取")
    require(ok and log.rstrip().endswith(" qemu-exit=39"), f"lock retry: {msg}")
    fb = MATRIX / "framebuffer"
    info = dict(line.split("=", 1) for line in (original / "image-info.txt").read_text().splitlines())
    log = retry_log("framebuffer", fb / "framebuffer.elf", info["elf_sha256"], "PASS")
    require("ktests: total=189 passed=189 failed=0 table_invalid=false" in log
            and log.rstrip().endswith(" qemu-exit=33"), "framebuffer retry failed")
    ppm = boot.aurora.ppm_read(fb / "qmp-shot.ppm")
    errors = (boot.aurora.check_fb_pattern(log, ppm) + boot.aurora.check_display_submit(log, ppm)
              + boot.aurora.check_display_d4(boot.aurora.ppm_read(fb / "qmp-shot-d4.ppm"))
              + boot.aurora.check_auicalc_anchors(boot.aurora.ppm_read(fb / "qmp-shot-aui.ppm")))
    require(not errors, f"framebuffer retry: {errors}")


def main():
    entries = manifest(BOOTS / "SHA256SUMS", REPO, 147, BOOT_SUMS)
    source = BOOTS / "source.sha256"
    manifest(source, REPO, 20, entries[source.relative_to(REPO).as_posix()])
    manifest(MATRIX / "SHA256SUMS", MATRIX, 82, MATRIX_SUMS)
    print("Archive 147/147, sources 20/20, matrix evidence 82/82")
    boots()
    print("7 boots 119/119 (33), refusal 118/119 (35), 2D frames, qtest and checks OK")
    retries()
    print("Matrix incomplete (30 runs). Separate retries: lock EXCEPTION (39), framebuffer 189/189 (33), pattern/D2/D4/G8 OK")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError) as error:
        sys.exit(f"A.16 verification failed: {error}")
