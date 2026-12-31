"""Replay the archived G6 desktop checks against serial, QEMU trace and QMP PPM files."""
from __future__ import annotations

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import sys
from platform_evidence import check_platform

REPO = Path(__file__).resolve().parents[2] / "aurora-os"
ARCHIVE = REPO / "build/gpu-verify/flip-dzzQlQdX"
REVIEW = "review-OBzZrKjt"
SNAPSHOT = ARCHIVE / REVIEW / "source"

VGA, PCI, STD = "virtio-vga", "virtio-gpu-pci", "std-vga"
FENCE = "GPU command failed Queue(Protocol(FenceMismatch { expected: 15, actual: 14 }))"
RECHECK = REVIEW + "/desktop.8bWYjRC9"
EXPECTED = {
    "first": [(VGA, "flip"), (PCI, "flip"), (VGA, "legacy")],
    "final": [(VGA, "flip"), (PCI, "flip"), (VGA, "oom"), (VGA, "hidden"),
              (STD, "fallback"), (VGA, "sync")],
    "tcg": [(VGA, "flip"), (PCI, "flip")],
    "negative/fenced": [(VGA, "fenced")],
    "negative/bypass": [(VGA, "bypass")],
    RECHECK: [(VGA, "flip"), (VGA, "oom"), (VGA, "hidden"), (VGA, "flip")],
}
ELF = {
    RECHECK: "d7af92fe63dba4becab11644b09e98676f3dd68963ea37e5eeea79bd7025e023",
    "async": "d194ed304fe6904f5ac55d0e0875ace5e9de7e4abe5bfac2ae706ea600faa738",
    "sync": "938e27c73374c66022f90867f4fd60cdc2a4630d8b6a89d263df8e7a7eeab4aa",
    "fenced": "8ce44e5391446895996c4b50bd06136d857a5b664965e8e7ccbee6c7a193c729",
    "bypass": "445f878242c6c4fc2e6a6f23dca41f49a27df483e5af2ba25b416e37b59cc385",
}


def require(ok, why):
    if not ok:
        raise ValueError(why)


def verify_sources(root, manifest, expected, count):
    """Check the pinned list as well as every file before using archived tools."""
    data = manifest.read_bytes()
    require(sha256(data).hexdigest() == expected, f"changed {manifest.name}")
    rows = data.decode("ascii").splitlines()
    require(len(rows) == count, f"incomplete {manifest.name}")
    for row in rows:
        digest, name = row.split()
        path = (root / name).resolve()
        require(path.is_relative_to(root) and sha256(path.read_bytes()).hexdigest() == digest,
                "source mismatch: " + name)


def check_sources(archive, root):
    verify_sources(root, archive / "flip.sha256",
                   "ed6767e346fb176545ff4eeac41753c133df04c2e2f9ece670b0e96e6b0058fd", 20)
    verify_sources(root, archive / REVIEW / "replay.sha256",
                   "0e101df96742fae277e9a89de86c2b273326f75792808e31ef6799f827ec7a8a", 2)


SOURCE = REPO
if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", nargs="?", type=Path, default=ARCHIVE)
    parser.add_argument("--archived-source", action="store_true",
                        help="Verify and use the fixed local build snapshot instead of the working tree")
    args = parser.parse_args()
    if args.archived_source:
        SOURCE = SNAPSHOT
        os.environ["AURORA_BUILD"] = str(REPO / "build")
    try:
        check_sources(args.archive, SOURCE)
    except (OSError, ValueError) as exc:
        sys.exit(f"Desktop audit failed: {exc}")

sys.path.insert(0, str(SOURCE / "tools"))
import gpu_desktop as desktop
from gpu_flip import check_flip_trace
from gpu_probe import PciDisplay, validate_gpu


def serial_check(log, board, kind, tcg):
    check_platform(log, board, "tcg" if tcg else "kvm")
    errors = desktop.check_desktop_log(log, board)
    require(desktop.desktop_mode(log, board) == (1280, 800), "unexpected resolution")
    require(desktop._MOUSE.search(log)[2] == "03" and
            log.count("mouse: IntelliMouse 切换 ID=0x03 包长=4\n") == 1, "expected four-byte mouse")
    if board != STD:
        require(log.count("gpu: version_1=true controlq=ready cursorq=true scanouts=1\n") == 1
                and log.count("gpu: display_info=ok scanout=0 enabled=true preferred=1280x800\n") == 1,
                "GPU setup missing")
    first = list(re.finditer(r"^\[info\] 0x[0-9a-f]{8} desktop-ui: 首帧脏矩形提交 n=[1-9]\d*$", log, re.M))
    require(len(first) == 1 and log.index("desktop-ui: ready") < first[0].start(),
            "expected first damage submission after ready")
    if kind in ("fenced", "bypass"):
        require(errors == ["unexpected desktop failure: display-output: " + FENCE]
                and log.count(FENCE) == 1 and log.count("desktop-ui: present failed Unavailable") == 1
                and first[0].end() < log.index(FENCE) < log.index("desktop-ui: present failed"),
                "wrong fence failure")
        denied = "fbcon-live: 拿不到帧缓冲（Unavailable）"
        accepted = "fbcon-live: 双缓冲=true"
        require((log.count(denied), log.count(accepted)) == ((1, 0) if kind == "fenced" else (0, 1)),
                "wrong fbcon fallback")
        retries = re.findall(r"^\[warn\] 0x[0-9a-f]{8} ((?:display-output: GPU command|frame: present)"
                             r" failed .+)$", log[log.index("desktop-ui: present failed"):], re.M)
        pair = ["display-output: GPU command failed InvalidResource", "frame: present failed Unavailable"]
        require(retries == pair * (646 if kind == "bypass" else 0), "wrong post-fault behavior")
    else:
        require(not errors, str(errors))


def frame_stats(path):
    # Recompute the live detector's controls on the raw QMP bytes without a running VM.
    data = path.read_bytes()
    require(data.startswith(b"P6\n1280 800\n255\n") and len(data) == 16 + 1280 * 800 * 3,
            f"{path.name}: wrong PPM header or length")
    pixels = data[16:]
    stats = {"file": path.name, **desktop._controls(1280, 800, pixels, path.stem)}
    if path.stem in ("desktop", "right-click", "escape"):
        def sample(x, y):
            start = 3 * (1280 * y + x)
            return pixels[start:start + 3]

        colors = [sample(x, y) for y in range(0, 800, 8) for x in range(0, 1280, 8)]
        require(len(set(colors)) >= 32 and min(colors.count(bytes.fromhex(c))
                for c in ("121722", "171d29")) >= 100, f"{path.name}: Files palette")
        stats["colors"] = len(set(colors))
        stats["menu_samples"] = sum(sample(x, y) == b"\x1b\x22\x30"
                                    for y in range(80, 720, 8) for x in range(656, 816, 8))
    return stats


def check_frames(root, report, board, negative):
    names = ["desktop", "right-click"]
    if not negative:
        names += ["escape", "drag", "launcher", "calculator", "settings", "monitor"]
        if board == STD:
            names.insert(3, "top-left")
            names.insert(-1, "bottom-right")
    require(list(report["frames"]) == names and {p.stem for p in root.glob("*.ppm")} == set(names),
            "missing, reordered or extra frames")
    frames = {}
    for name in names:
        stats = frame_stats(root / (name + ".ppm"))
        require(stats == report["frames"][name] and stats["visible"], f"{name}.ppm: image/manifest mismatch")
        frames[name] = stats
    require(frames["desktop"]["centre_arrow"] == (board == STD), "wrong cursor plane")
    base = frames["desktop"]["menu_samples"]
    menu = frames["right-click"]["menu_samples"] - base
    if negative:
        require(menu == 0 and len(report["errors"]) == 1
                and "did not respond to right-click" in report["errors"][0], "missing menu timeout")
    else:
        require(not report["errors"] and menu >= 480 and abs(frames["escape"]["menu_samples"] - base) <= 64,
                "menu did not open and close")
    return len(names)


def route(board, kind):
    """Independent checkpoints for the archived desktop, including zero-net motion."""
    if kind == "sync":
        yield (640, 24)
        for x in (736, 832, 736, 640, 608):
            yield (x, 24, "move")
        yield (640, 400)
    yield from ("right-down", "right-up")
    if kind in ("fenced", "bypass"):
        return
    yield from ("esc-down", "esc-up", (16, 16), (0, 0), (262, 89))
    if board != STD:
        yield from ((262, 72, "update"), (263, 72, "move"), (262, 89, "update"))
    yield from ("left-down", (262, 41), "left-up")
    for point in ((395, 719), (497, 401), (827, 719), (582, 719)):
        if point == (582, 719):
            yield from ((1254, 768), (1270, 784))
        yield from (point, "left-down", "left-up")


def check_input(trace, receipts, board, kind):
    # Keep cursor events in the same stream as PS/2 consumption. The PCI
    # firmware's earlier transfers to scanout 2 are not cursor uploads.
    stream = []
    cursor_setup = False
    for number, line in enumerate(trace.splitlines(), 1):
        if line == desktop._CREATE:
            cursor_setup = True
        if (not line.startswith("virtio_gpu_") or line.startswith("virtio_gpu_update_cursor")
                or (cursor_setup and line == desktop._UPLOAD)):
            stream.append((number, line))
    setup = [re.fullmatch(r"ps2_read_data (0x[0-9a-f]+)", line) for _, line in stream[:21]]
    require(len(setup) == 21 and all(setup), "missing PS/2 setup reads")
    key, mouse = setup[0][1], setup[-1][1]
    require(key != mouse and [m[1] for m in setup] == [key] * 11 + [mouse] * 10,
            "keyboard and mouse setup")
    pos = 21

    def expect(want):
        nonlocal pos
        require(pos < len(stream), f"end of trace, expected {want}")
        number, line = stream[pos]
        require(line == want, f"trace:{number} expected {want}, got {line}")
        pos += 1

    def cursor(shape):
        require(shape in ("move", "update"), "unknown cursor operation")
        if shape == "update":
            expect(desktop._UPLOAD)
        expect(f"virtio_gpu_update_cursor scanout 0, x {x}, y {y}, {shape}, res 0x2")

    def packet(dx, dy, *, calculator=False):
        flags = 8 | buttons | (16 if dx < 0 else 0) | (32 if dy > 0 else 0)
        expect(f"ps2_mouse_send_packet {mouse} x {dx} y {-dy} z 0 bs {flags:#x}")
        # The press opens Calculator under the stationary pointer. Its
        # shape upload can race consumption of the subsequent release.
        # Keep the two GPU events paired and require all four PS/2 reads.
        early = calculator and pos < len(stream) and stream[pos][1] == desktop._UPLOAD
        if early:
            cursor("update")
        for _ in range(4):
            expect(f"ps2_read_data {mouse}")
        if calculator and not early:
            cursor("update")

    x, y = 640, 400
    buttons = 0
    items = iter(receipts)
    if board != STD:
        require(next(items, None) == {"position": [x, y], "cursor": "update"}, "initial cursor")
        cursor("update")
    for step in route(board, kind):
        if isinstance(step, str):
            if step.startswith("esc-"):
                require(next(items, None) == {"event": step, "reads": 1}, "keyboard receipt")
                down = step == "esc-down"
                expect(f"input_event_key_qcode con -1, key qcode esc, down {int(down)}")
                if not down:
                    expect(f"ps2_put_keycode {key} keycode 0xf0")
                expect(f"ps2_put_keycode {key} keycode 0x76")
                expect(f"ps2_read_data {key}")
            else:
                buttons = {"right-down": 2, "left-down": 1}.get(step, 0)
                require(next(items, None) == dict(event=step, reads=4, buttons=buttons, delta=[0, 0]),
                        f"button receipt for {step} at {(x, y)}")
                packet(0, 0, calculator=board != STD and (x, y) == (497, 401) and step == "left-up")
            continue
        tx, ty, *shape = step
        while (x, y) != (tx, ty):
            event = f"move-{tx-x}-{ty-y}"
            dx, dy = (min(100, max(-100, d)) for d in (tx - x, ty - y))
            x, y = x + dx, y + dy
            # Both corner probes travel 16 pixels beyond the hotspot.
            extra = {(0, 0): -16, (1270, 784): 16}.get((x, y), 0)
            dx, dy = dx + extra, dy + extra
            packet(dx, dy)
            item = next(items, None)
            want = dict(event=event, reads=4, buttons=buttons, delta=[dx, dy], target=[x, y])
            if board != STD:
                require(isinstance(item, dict), f"missing cursor receipt for {event}")
                if shape:
                    want["expected_cursor"] = shape[0]
                operation = shape[0] if shape else item.get("cursor")
                want.update(position=[x, y], cursor=operation)
                cursor(operation)
            require(item == want, f"wrong receipt for {event} at {(x, y)}")
    require(not list(items) and pos == len(stream), "unexpected trailing PS/2 or cursor event")


def check_trace(trace, kind, report, *, diagnostics=None):
    require(trace.endswith("\n"), "truncated trace")
    events = [s for s in trace.splitlines() if s.startswith("virtio_gpu_")]
    # The fault captures predate SET_SCANOUT/FLUSH tracing. The synchronous
    # control subscribed to FLUSH only. Verify exactly what each collected.
    front = ["virtio_gpu_cmd_res_create_2d res 0x1, fmt 0x2, w 1280, h 800",
             "virtio_gpu_cmd_res_back_attach res 0x1", desktop._SCANOUT]
    pointer = [desktop._CREATE, desktop._ATTACH, desktop._UPLOAD,
               "virtio_gpu_update_cursor scanout 0, x 640, y 400, update, res 0x2"]
    if kind in ("fenced", "bypass"):
        require(events == front + pointer + [desktop._SCANOUT,
            "virtio_gpu_cmd_res_create_2d res 0x3, fmt 0x2, w 1280, h 800",
            "virtio_gpu_cmd_res_back_attach res 0x3",
            "virtio_gpu_cmd_res_xfer_toh_2d res 0x3"], "wrong setup or final resource 3 transfer")
        return "fence 15/14"
    if kind == "fallback":
        require(not events, "VirtIO event on standard VGA")
        return "framebuffer"
    if kind == "sync":
        full = desktop._flush((0, 0, 1280, 800))
        start = front + [full] + pointer + [desktop._SCANOUT, full]
        require(events[:len(start)] == start, "invalid synchronous display setup")
        data = [s for s in events[len(start):] if s != desktop._UPLOAD and not desktop._CURSOR.fullmatch(s)]
        require(len(data) % 2 == 0, "incomplete synchronous transfer")
        for transfer, flush in zip(data[::2], data[1::2]):
            match = re.fullmatch(r"virtio_gpu_cmd_res_flush res 0x1, w (\d+), h (\d+), x (\d+), y (\d+)", flush)
            require(transfer == desktop._SCANOUT and match, "unexpected synchronous GPU command")
            w, h, x, y = map(int, match.groups())
            require(0 < w <= 1280 - x and 0 < h <= 800 - y, "invalid synchronous FLUSH")
        motion = [[x, 24] for x in (736, 832, 736, 640)]
        window = list(desktop._TICK) + [
            f"virtio_gpu_update_cursor scanout 0, x {x}, y {y}, move, res 0x2"
            for x, y in motion + [[608, 24]]]
        require(report["pure_motion"] == dict(start=[640, 24], moves=motion, barrier=[608, 24],
                                              transfers=0, flushes=0)
                and any(events[i:i+len(window)] == window for i in range(len(events))),
                "pure motion was interrupted")
        return "sync motion=0/0"
    limited = kind in ("oom", "legacy", "hidden")
    flips, rects = check_flip_trace(trace, spare_oom=limited)
    if limited:
        try:
            check_flip_trace(trace)
        except ValueError as error:
            require("expected virtio_gpu_cmd_res_back_attach res 0x3" in str(error), str(error))
            if kind == "hidden" and diagnostics is not None:
                diagnostics.append(f"GPU flip trace failed: {error}")
        else:
            raise ValueError("silent fallback accepted as async")
    return f"flips={flips} rects={rects}"


def read(path):
    return path.read_text(encoding="utf-8")


def review_run(archive, group, n, board, kind):
    root = archive / group
    stem = f"run-{n:03d}"
    capture = root / (stem + "-gpu")
    negative = kind in ("fenced", "bypass")
    verdict = "CONTENT-MISMATCH" if negative or kind == "hidden" else "DESKTOP-OK"
    variant = "desktop-ui,virtio-gpu" if kind == "sync" else "gpu-async"
    elf = ELF[RECHECK] if group == RECHECK else ELF.get(kind, ELF["async"])
    require(read(root / (stem + ".sha256")).split() == [elf, "aurora-kernel"], "ELF mismatch")
    if group == RECHECK:
        require(read(root / "kernel.sha256").split() == [elf, "target/x86_64-unknown-none/debug/aurora-kernel"]
                and read(root / "image-info.txt").splitlines()[:2] == ["variant=" + variant, "elf_sha256=" + elf],
                "kernel/image digest mismatch")
    times = read(root / "run-times.tsv").splitlines()
    require(len(times) == len(EXPECTED[group]), "unexpected number of runs")
    record = times[n - 1].split("\t")
    require(len(record) == 6 and record[1:3] == [variant, verdict] and record[4:] == [elf[:12], "qemu"],
            "wrong build, result or source in run-times.tsv")
    if group in ("final", RECHECK):
        cli = read(root / f"cli-{n}.out")
        status = f"{n} {int(kind == 'hidden')} --features {variant} --gpu {board}"
        if kind == "oom":
            status += " --gpu-spare-oom"
        if kind == "sync":
            status += " --gpu-cursor-motion"
        statuses = read(root / "status.txt").splitlines()
        require(len(statuses) == len(times) and statuses[n-1] == status, "wrong CLI status/options")
    elif group == "tcg":
        cli = read(root / (board + ".out"))
        require(read(root / "status.txt").splitlines() == [VGA+" 0", PCI+" 0"], "wrong TCG status")
    elif group == "first":
        cli = read(archive / ("first.out" if n == 1 else "first-variants.out"))
        if n > 1:
            parts = cli.split("('DESKTOP-OK', 0)")
            require(len(parts) == 3, "missing first-variants result")
            cli = parts[n-2]
    else:
        cli = read(root.with_suffix(".out"))
    require(re.findall(r"^   串口留档: (.+)$", cli, re.M) == [stem + ".log"] and re.findall(
        r"^判定=(\S+) qemu_rc=(-?\d+) rc来源=qemu 用时=\S+ 启动产物=(\S+)/elf (\w+)$",
        cli, re.M) == [(verdict, "0", variant, elf[:12])], "wrong CLI verdict, QEMU rc or ELF")
    device = "VGA" if board == STD else board
    options = [f"GPU: -vga none -device {device},id=aurora-gpu"]
    if kind == "oom":
        options.insert(0, "GPU: spare-oom max_hostmem=4200000")
    if kind in ("hidden", "legacy"):
        options.append("QEMU 附加参数: -global virtio-vga.max_hostmem=4200000")
    options.append(f"QEMU trace: {stem}-trace.log")
    require(re.findall(r"^   \+ ((?:GPU|QEMU 附加参数|QEMU trace): .+)$", cli, re.M) == options,
            "wrong CLI device, memory limit or trace")
    require(re.findall(r"^    elf_sha256=(.+)$", cli, re.M) in ([], [elf]), "wrong CLI ELF digest")
    serial_check(read(root / (stem + ".log")), board, kind, group == "tcg")
    report = json.loads(read(capture / "manifest.json"))
    require((report["gpu"], report["device"], report["head"], report["mode"], report["trace"])
            == (board, "aurora-gpu", 0, [1280, 800], stem + "-trace.log"), "wrong capture identity")
    devices = [PciDisplay(**{**dev, "bars": {int(k): v for k, v in dev["bars"].items()}})
               for dev in report["pci"]["devices"]]
    require(not report["pci"]["errors"] and not validate_gpu(devices, board)
            and [(d.bus, d.slot, d.function) for d in devices] == [(0, 2, 0)], "wrong QMP PCI evidence")
    trace = read(root / (stem + "-trace.log"))
    check_input(trace, report["input"], board, kind)
    diagnostics = []
    detail = check_trace(trace, kind, report, diagnostics=diagnostics)
    if negative:
        diagnostics = [*report["errors"], "unexpected desktop failure: display-output: " + FENCE]
    require(re.findall(r"^    GPU 对账: (.+)$", cli, re.M) == diagnostics, "wrong CLI diagnostic")
    reported = re.findall(r"^    GPU 扫描输出: (.+)$", cli, re.M)
    counted = group in ("final", "tcg", RECHECK) and kind in ("flip", "oom")
    require(reported == ([f"{detail} spare_oom={kind == 'oom'}"] if counted else []), "wrong reported counts")
    frames = check_frames(capture, report, board, negative)
    note = " old check missed fallback" if kind == "legacy" else ""
    return f"{group}/{stem} {board} {elf[:12]} {verdict} {detail} ppm={frames}{note}"


def audit(archive):
    print("archived source" if SOURCE == SNAPSHOT else "working tree", "flip.sha256 20/20 replay.sha256 2/2")
    for group, cases in EXPECTED.items():
        for n, (board, kind) in enumerate(cases, 1):
            try:
                print(review_run(archive, group, n, board, kind))
            except (OSError, KeyError, IndexError, TypeError, ValueError) as exc:
                raise ValueError(f"{group}/run-{n:03d}: {exc}") from exc


if __name__ == "__main__":
    try:
        audit(args.archive)
    except (OSError, ValueError) as exc:
        sys.exit(f"Desktop audit failed: {exc}")
