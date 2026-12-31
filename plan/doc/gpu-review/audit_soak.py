"""Offline audit of one full gpu-async desktop soak, including its tail."""
import argparse
from collections import Counter
import csv
import json
from pathlib import Path
import re
import sys

from audit_desktop import check_input, read, require, serial_check
from soak_io import check_serial_order
from soak_pixels import check_pixels
from soak_trace import check_soak_trace


FIELDS = ("n us x y free_pages live_bytes live_count peak_bytes window_used window_mapped "
          "alloc_calls dealloc_calls oom isr_refused mmio dma virtio_pages va").split()
FIXED = "free_pages live_bytes live_count window_used window_mapped oom isr_refused mmio dma virtio_pages va".split()
HOST = "frame elapsed_ns moves rss_kib pss_kib private_kib".split()
SERIAL = re.compile(r"^\[\w+\] 0x([0-9a-f]{8}) ")
SAMPLE = re.compile(r"^\[info\] 0x[0-9a-f]{8} desktop-soak: (\d+(?: \d+){17})$")
# collect_transfer prints the first eight FIS bytes as a little-endian u64.
# Only the single-sector DMA read/write format is expected during this route.
AHCI = re.compile(
    r"\[info\] 0x[0-9a-f]{8} ahci: 取证 口(\d+) tfd=0x[0-9a-f]{4} 表头DW1=0x00000200 "
    r"ci落定=0x[0-9a-f]{8} 中断态=0x[0-9a-f]{8} 哨兵剩=\d+ 表内FIS=0xe0([0-9a-f]{6})00(25|35)8027 "
    r"接收区FIS=0x[0-9a-f]{16} 哈希=0x([0-9a-f]{16}) 编程计数=1 回执计数=\d+ PRDT字节=512")


def samples(log):
    rows = []
    ahci = Counter()
    commands = []
    writes = []
    seq = None
    for line in log.splitlines():
        if seq is None and "desktop-soak:" not in line:
            continue  # No preceding completion. Exclude boot and setup I/O.
        prefix = SERIAL.match(line)
        require(prefix and (seq is None or int(prefix[1], 16) == seq + 1),
                f"missing or malformed serial record after frame {len(rows)}")
        seq = int(prefix[1], 16)
        if "ahci:" in line or "表内FIS=" in line or "PRDT字节=" in line:
            command = AHCI.fullmatch(line)
            require(command, f"malformed or unsupported AHCI record at serial {seq:#x}")
            port, sector, op, digest = command.groups()
            ahci[port, "read" if op == "25" else "write"] += 1
            commands.append((port, int(sector, 16), op == "35"))
            if op == "35":
                writes.append((port, int(sector, 16), int(digest, 16)))
        if "desktop-soak:" not in line:
            continue
        match = SAMPLE.fullmatch(line)
        require(match, "malformed desktop sample")
        row = dict(zip(FIELDS, map(int, match[1].split())))
        require(row["n"] == len(rows) + 1, "nonconsecutive completion count")
        require(row["us"] > (rows[-1]["us"] if rows else 0), "nonmonotonic completion time")
        row["ahci"] = ahci
        row["commands"] = commands
        row["writes"] = writes
        rows.append(row)
        ahci = Counter()
        commands = []
        writes = []
    if rows:
        # Shutdown can occur between a disk write and the next completion.
        # Keep these for the final image check only, outside the timed interval.
        rows[-1]["trailing_writes"] = writes
        rows[-1]["trailing_commands"] = commands
    return rows


def history_check(image, rows):
    """Compare the final sector with the last write, including the UI tail."""
    import aurora

    require(len(image) >= 512 and image[13] > 0, "invalid history volume header")
    try:
        volume = aurora.fat32_host_volume(image, ("HISTORY.DAT",))
    except (IndexError, ValueError) as error:
        raise ValueError("invalid history volume") from error
    require(len(image) == volume["total_sectors"] * 512 < (1 << 24) * 512
            and volume["bytes_per_sector"] == 512, "invalid history volume geometry")
    entry = volume["files"].get("HISTORY.DAT")
    require(entry and entry["size"] == 368
            and len(entry["blob"]) == 368 and entry["blob"].startswith(b"AHIS\x01\x1e\0\0"),
            "invalid history file")
    sector = volume["data_start"] + (entry["first"] - 2) * volume["sectors_per_cluster"]
    # The FIS low 24 LBA bits cover this entire small fixture.
    writes = [w for row in rows for w in row["writes"]] + rows[-1]["trailing_writes"]
    require(writes, "missing history write")
    require(all((p, lba) == ("4", sector) for p, lba, _ in writes), "write outside history sector")
    block = image[sector * 512:(sector + 1) * 512]
    require(aurora.fnv1a64(block) == writes[-1][2], "last AHCI write differs from history sector")
    return dict(sector=sector, samples=int.from_bytes(entry["blob"][16:20], "little"),
                writes_after_first_flip=len(writes), last_fnv64=f"{writes[-1][2]:016x}")


def timing(us):
    ordered = sorted(us)
    size = len(us)
    # Nearest rank, in microseconds. Include stalls and screenshot pauses.
    return dict(count=size, total_us=sum(us), mean_us=round(sum(us) / size, 2),
                min_us=ordered[0], max_us=ordered[-1],
                **{f"p{p}_us": ordered[(p * size - 1) // 100] for p in (50, 95, 99)})


def guest_stats(rows, start, end):
    require(len(rows) >= end, f"only {len(rows)} guest completions, need {end}")
    baseline = rows[start - 1]
    interval = rows[start:end]
    require(all(baseline[k] for k in ("free_pages", "window_mapped", "mmio", "dma", "virtio_pages", "va")),
            "missing guest memory baseline")
    require(not baseline["oom"] and not baseline["isr_refused"], "failed allocation before baseline")
    changed = 0
    times = []
    with_io, without_io = [], []
    read_only, with_write = [], []
    ports, batches = {}, Counter()
    slowest = None
    prev = baseline
    for row in interval:
        n = row["n"]
        for k in FIXED:
            require(row[k] == baseline[k], f"frame {n}: {k} {baseline[k]} -> {row[k]}")
        for k in ("peak_bytes", "alloc_calls", "dealloc_calls"):
            require(row[k] >= prev[k], f"frame {n}: cumulative {k} went backwards")
        require(row["x"] == 222 and row["y"] in (168, 203), f"frame {n}: outside Files hover rows")
        changed += prev["y"] != row["y"]
        dt = row["us"] - prev["us"]
        times.append(dt)
        # Serial order places records between two retirements. It cannot
        # separate time in the controller, guest logging or host scheduling.
        reads = writes = 0
        for (port, op), count in row["ahci"].items():
            ports.setdefault(port, Counter())[op] += count
            if op == "read":
                reads += count
            else:
                writes += count
        if reads or writes:
            batches[f"{reads}r{writes}w"] += 1
            with_io.append(dt)
            (with_write if writes else read_only).append(dt)
        else:
            without_io.append(dt)
        if slowest is None or dt > slowest["us"]:
            slowest = dict(frame=n, us=dt, reads=reads, writes=writes)
        prev = row
    # A clock tick may run while the host takes pictures. Reject a mostly
    # idle run even if its timer eventually produces 10,000 completions.
    require(100 * changed >= 95 * len(interval), "insufficient interactive flips")
    result = dict(start=start, end=end, completions=len(rows), hover_changes=changed,
                  guest_seconds=sum(times) / 1e6, fps=round(len(interval) * 1e6 / sum(times), 3),
                  intervals=timing(times), slowest=slowest,
                  ahci_lines=sum(sum(p.values()) for p in ports.values()),
                  ahci_by_port=ports, ahci_batches=batches,
                  stable={k: baseline[k] for k in FIXED},
                  cumulative={k: [baseline[k], prev[k]] for k in ("peak_bytes", "alloc_calls", "dealloc_calls")})
    for key, values in (("with_ahci", with_io), ("without_ahci", without_io),
                        ("read_only", read_only), ("with_write", with_write)):
        if values:
            result[key] = timing(values)
    return result


def host_stats(path, start, end, stride, moves, *, fixed_tape=False):
    with path.open(encoding="ascii", newline="") as f:
        data = csv.reader(f)
        require(next(data, None) == HOST, "host header")
        rows = []
        for row in data:
            require(len(row) == len(HOST) and all(x.isdecimal() for x in row), "bad host row")
            r = dict(zip(HOST, map(int, row)))
            mark = len(rows) * stride
            # Each sample is taken after the cursor receipt, not atomically
            # with the guest counter. Record the actual observed frame.
            require(mark <= r["frame"] < mark + stride, f"missing host mark {mark}")
            require(0 < r["private_kib"] <= r["pss_kib"] <= r["rss_kib"], "bad smaps counters")
            require(r["moves"] <= moves and all(r[k] > (rows[-1][k] if rows else 0)
                    for k in ("elapsed_ns", "moves")), "bad host progress")
            rows.append(r)
    require(len(rows) == 1 + end // stride, "host tail mismatch")
    tail = moves - rows[-1]["moves"]
    require(2 <= tail <= stride if fixed_tape else tail == 2, "host tail mismatch")
    rows = rows[start // stride:]
    # One input may cross a sampling boundary while the preceding frame
    # is being acknowledged. At 10-frame smoke cadence that is already 10%.
    require(all(95 * (b["frame"] - a["frame"]) <= 100 * (b["moves"] - a["moves"] + 1)
                for a, b in zip(rows, rows[1:])), "missing input in host interval")
    result = dict(samples=len(rows), first=rows[0]["frame"], last=rows[-1]["frame"],
                  host_seconds=(rows[-1]["elapsed_ns"] - rows[0]["elapsed_ns"]) / 1e9)
    for key in HOST[3:]:
        values = [r[key] for r in rows]
        middle = len(rows) // 2
        last_change = next((rows[i]["frame"] for i in range(len(values)-1, 0, -1)
                            if values[i-1] != values[i]), None)
        result[key] = dict(first=values[0], last=values[-1], min=min(values), max=max(values),
                           delta=values[-1] - values[0], midpoint=values[middle],
                           second_half_min=min(values[middle:]), second_half_max=max(values[middle:]),
                           second_half_delta=values[-1] - values[middle], last_change=last_change)
    return result


def inputs(trace, report, board, moves):
    """Consume exactly the soak prefix, then replay the original eight-shot route."""
    marker = "virtio_gpu_cmd_res_back_attach res 0x3\n"
    before, sep, after = trace.partition(marker)
    require(sep and marker not in after, "missing or duplicate spare attachment")
    # Reconstruct all PS/2 packets, including the five-step approaches to
    # and from the sidebar. The first right click starts the standard route.
    events = (s for s in after.splitlines() if not s.startswith("virtio_gpu_")
              or s.startswith("virtio_gpu_update_cursor")
              or s == "virtio_gpu_cmd_res_xfer_toh_2d res 0x2")
    mouse = re.findall(r"^ps2_read_data (0x[0-9a-f]+)$", before, re.M)
    require(len(mouse) == 21, "missing mouse setup")
    x, y = 640, 400

    def point(tx, ty, hover=False):
        nonlocal x, y
        while (x, y) != (tx, ty):
            dx, dy = (max(-100, min(100, d)) for d in (tx - x, ty - y))
            flags = 8 | (16 if dx < 0 else 0) | (32 if dy > 0 else 0)
            x, y = x + dx, y + dy
            want = f"ps2_mouse_send_packet {mouse[-1]} x {dx} y {-dy} z 0 bs {flags:#x}"
            require(next(events, None) == want, f"PS/2 delta to {x},{y}")
            for _ in range(4):
                require(next(events, None) == f"ps2_read_data {mouse[-1]}", "PS/2 byte lost")
            event = next(events, None)
            op = "move"
            if not hover and event == "virtio_gpu_cmd_res_xfer_toh_2d res 0x2":
                event, op = next(events, None), "update"
            require(event == f"virtio_gpu_update_cursor scanout 0, x {x}, y {y}, {op}, res 0x2",
                    f"missing cursor receipt at {x},{y}")

    point(222, 168)
    for i in range(moves):
        point(222, 203 if i % 2 == 0 else 168, True)
    point(640, 400)
    check_input(before + sep + "\n".join(events) + "\n", report["input"], board, "flip")


def check_identity(root, board, *, smoke=False, mode=None):
    run = json.loads(read(root / "soak-run.json"))
    expected = dict(board=board, verdict="DESKTOP-OK", rc=0, smoke=smoke)
    if mode is not None:
        require(not smoke and mode in ("contrast", "reuse", "root_trial"), "invalid run mode")
        expected[mode] = True
    require(run == expected, "wrong run mode or verdict")
    fields = read(root / "image-info.txt").splitlines()
    info = dict(s.split("=", 1) for s in fields)
    require(len(info) == len(fields), "duplicate image metadata")
    elf = info["elf_sha256"]
    require(info["variant"] == "gpu-async" and re.fullmatch("[0-9a-f]{64}", elf)
            and read(root / "run-001.sha256").split() == [elf, "aurora-kernel"], "wrong boot ELF")
    record = read(root / "run-times.tsv").strip().split("\t")
    require(len(record) == 6 and record[1:3] == ["gpu-async", "DESKTOP-OK"]
            and record[4:] == [elf[:12], "qemu"], "run-times mismatch")
    cli = read(root / "cli.out")
    # CLI and TSV independently round the elapsed time to 0.1 and 0.01 s.
    stamps = re.findall(r"^判定=DESKTOP-OK qemu_rc=0 rc来源=qemu 用时=(\d+\.\d)s "
                        r"启动产物=gpu-async/elf ([0-9a-f]{12})$", cli, re.M)
    require(cli.count("\n判定=") == 1 and len(stamps) == 1 and stamps[0][1] == elf[:12]
            and abs(float(stamps[0][0]) - float(record[3])) <= .05501
            and re.findall(r"^    elf_sha256=(.+)$", cli, re.M) == [elf]
            and f"+ GPU: -vga none -device {board},id=aurora-gpu\n" in cli, "CLI and QEMU mismatch")
    return elf, cli


def check_run(root, board, start, end, stride, *, smoke=False, mode=None):
    elf, cli = check_identity(root, board, smoke=smoke, mode=mode)
    tail = re.findall(r"^soak end at (\d+), (\d+) acknowledged hover moves$", cli, re.M)
    require(len(tail) == 1, "missing input summary")
    last, moves = map(int, tail[0])
    require(end <= last < end + stride and 0 < moves <= 2 * end + 2, "invalid interaction bounds")
    log = read(root / "run-001.log")
    serial_check(log, board, "flip", False)
    require("writable=true persisted=true" in log and "历史落盘失败" not in log, "missing writable history")
    return elf, cli, last, moves, log


def check_capture(root, board, start, end, stride, cli, last, moves, rows, trace_path,
                  *, smoke=False, contrast=False):
    guest = guest_stats(rows, start, end)
    history = history_check((root / "fat32-rw.img").read_bytes(), rows)
    host = host_stats(root / "soak/host.csv", start, end, stride, moves, fixed_tape=contrast)
    require(host["last"] == last <= len(rows), "host and guest frame disagreement")
    stats = check_soak_trace(trace_path, start=start, end=end, board=board, hover_rows=rows)
    # At quit, one additional complete device batch can still be waiting
    # for the poll window or for its serial record. Never count it as retired.
    require(stats["total_flips"] - len(rows) in (0, 1), "guest/device total disagreement")
    require(re.findall(r"GPU 扫描输出: flips=(\d+) rects=(\d+) spare_oom=False", cli)
            == [(str(stats["total_flips"]), str(stats["total_rectangles"]))], "device CLI mismatch")
    report = json.loads(read(root / "run-001-gpu/manifest.json"))
    inputs(read(trace_path), report, board, moves)
    marks = (start // 2, (start + end) // 2, end) if contrast else None
    pixels = check_pixels(root, board, smoke=smoke, marks=marks)
    return dict(guest=guest, host=host, device=stats, images=pixels, history=history)


def audit(root, board, *, smoke=False):
    start, end, stride = (10, 70, 10) if smoke else (200, 10_200, 100)
    elf, cli, last, moves, log = check_run(root, board, start, end, stride, smoke=smoke)
    rows = samples(log)
    check_serial_order(rows)
    stats = check_capture(root, board, start, end, stride, cli, last, moves, rows,
                          root / "run-001-trace.log", smoke=smoke)
    return dict(board=board, elf=elf, smoke=smoke, moves=moves, **stats)


def audit_pair(root):
    runs = [audit(root / board, board) for board in ("virtio-vga", "virtio-gpu-pci")]
    require(runs[0]["elf"] == runs[1]["elf"], "different desktop kernels")
    return runs


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("board", nargs="?", choices=("virtio-vga", "virtio-gpu-pci"))
    parser.add_argument("--smoke", action="store_true")
    args = parser.parse_args()
    try:
        if args.smoke and not args.board:
            parser.error("--smoke needs a board")
        result = audit(args.directory, args.board, smoke=args.smoke) if args.board else audit_pair(args.directory)
        print(json.dumps(result, indent=2))
    except (OSError, ValueError, KeyError, IndexError, TypeError, csv.Error) as error:
        sys.exit(f"Soak audit failed: {error}")
