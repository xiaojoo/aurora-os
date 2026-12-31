"""Replay the four short desktop experiments, independent of the 10k soak."""
import argparse
import csv
from hashlib import sha256
import json
from pathlib import Path
import re
import sys

from audit_soak import AHCI, SERIAL, check_capture, check_run, read, require, timing
from contrast import ARMS, END, MOVES, START, gpu_trace, patch_main
from contrast_ahci import instrument as instrument_driver
from contrast_dma import check_dma
from contrast_samples import parse_samples
from soak_instrument import instrument as instrument_desktop
import esp_image


BOARDS = ("virtio-vga", "virtio-gpu-pci")
STRIDE = 100


def serial_tail(log):
    """Keep incomplete output separate from all measured and completed records."""
    partial = not log.endswith("\n")
    if partial:
        prefix, sep, fragment = log.rpartition("\n")
        previous = prefix.rsplit("\n", 1)[-1]
        seq = SERIAL.match(previous)
        # A quit during the first root read can interrupt the FIS field.
        # Accept only this prefix after a complete, consecutive UI sample.
        # check_dma must independently see a single root read at offset 0.
        cut = re.fullmatch(
            r"\[info\] 0x([0-9a-f]{8}) ahci: 取证 口5 tfd=0x0050 表头DW1=0x00000200 "
            r"ci落定=0x00000000 中断态=0x00000001 哨兵剩=\d+ 表内FIS=0x([a-f0-9]{1,15})",
            fragment)
        require(sep and seq and " desktop-soak: " in previous and cut
                and int(cut[1], 16) == int(seq[1], 16) + 1
                and "e000000000258027".startswith(cut[2]), "unexpected serial truncation")
        log = prefix + sep
    reads = []
    for line in log.rsplit(" desktop-soak: ", 1)[-1].splitlines()[1:]:
        match = AHCI.fullmatch(line)
        require(match and match[3] == "25", "unexpected record after final guest sample")
        reads.append((match[1], int(match[2], 16)))
    return log, reads, partial


def check_sources(root, arm):
    """Reapply both probe generators to the saved unmodified sources in memory."""
    reuse, quiet = ARMS[arm]
    src = root / "source"
    before = src / "build"
    main = instrument_desktop(read(before / "main.before-soak.rs"))
    driver = read(before / "ahci.rs.before-contrast")
    require(main == read(before / "main.rs.before-contrast")
            and patch_main(main, reuse, quiet) == read(src / "kernel/src/main.rs")
            and instrument_driver(driver, quiet, END) == read(src / "kernel/src/driver/ahci.rs"),
            f"{arm}: instrumentation mismatch")
    files = ("kernel/src/main.rs", "kernel/src/driver/ahci.rs", "kernel/src/ktests/mod.rs",
             "tools/aurora.py")
    hashes = {name: sha256((src / name).read_bytes()).hexdigest() for name in files}
    require(read(root / "arm.sha256").splitlines() ==
            [f"{digest}  {name}" for name, digest in hashes.items()], f"{arm}: changed source")
    return (sha256(main.encode()).hexdigest(), sha256(driver.encode()).hexdigest(),
            hashes[files[2]], hashes[files[3]], (before / "cargo-kernel").read_bytes())


def check_boot(root, elf, *, trial=False):
    require(read(root / "exit").strip() == "0"
            and read(root / "esp.sha256").split() == [elf, "/boot/aurora.bin"],
            "unsuccessful capture or ESP digest mismatch")
    path = root / "aurora.img"
    info = dict(line.split("=", 1) for line in read(root / "image-info.txt").splitlines())
    require(str(path.stat().st_size) == info["image_bytes"], "boot disk size differs")
    with path.open("rb") as disk:
        disk.seek(esp_image.ESP_START_LBA * esp_image.SECTOR)
        try:
            files = esp_image.read_back(disk.read(128 * 1024 * 1024))
        except AssertionError as exc:
            raise ValueError("invalid boot partition") from exc
    kernel = files["/boot/aurora.bin"]
    require(sha256(kernel).hexdigest() == elf == info["elf_sha256"]
            and str(len(kernel)) == info["elf_bytes"], "boot disk ELF differs")
    require((b"root-trial:" in kernel) == trial, "wrong fault instrumentation on boot disk")
    config = files["/limine.conf"]
    require(sha256(config).hexdigest() == info["limine_sha256"]
            and re.findall(rb"^[ \t]*kernel_path:[ \t]*(\S+)", config, re.M)
            == [b"boot():/boot/aurora.bin"], "wrong boot configuration")


def breakdown(rows, start, end):
    """Separate single timer ticks from pauses that span multiple ticks."""
    groups = {}
    slow = []
    for a, b in zip(rows[start-1:end-1], rows[start:end]):
        dt = b["us"] - a["us"]
        ticks, saves = b["ticks"] - a["ticks"], b["saves"] - a["saves"]
        group = ("multiple" if ticks > 1 else "save" if saves else
                 "snapshot" if ticks else "idle_io")
        groups.setdefault(group, []).append(dt)
        if dt > 500_000:
            slow.append((dt, ticks))
    return dict(by_tick={k: timing(v) for k, v in groups.items()},
                over_500ms=dict(count=len(slow), without_tick=sum(t == 0 for _, t in slow),
                                total_us=sum(dt for dt, _ in slow)))


def audit(root, arm, board):
    return audit_window(root, arm, board, mode="contrast", end=END, expected_moves=MOVES)


def audit_window(root, arm, board, *, mode, end, expected_moves):
    reuse, quiet = ARMS[arm]
    elf, cli, last, moves, log = check_run(root, board, START, end, STRIDE, mode=mode)
    require(moves == expected_moves, "wrong hover tape length")
    check_boot(root, elf)
    require(log == read(root / "serial.log"), "archived and raw serial differ")
    log, tail, partial = serial_tail(log)
    rows = parse_samples(log, reuse, quiet, end=end)
    if mode == "reuse":
        require(rows[0]["ticks"] == rows[0]["saves"] == 0, "unobserved ticks before first flip")
    trace = read(root / "run-001-trace.log")
    display = root / "display.log"
    require(gpu_trace(trace) == read(display), "display trace differs from combined trace")
    dma = check_dma(trace, rows, START, end, reuse, quiet=quiet, tail_reads=tail, partial_read=partial)
    stats = check_capture(root, board, START, end, STRIDE, cli, last, moves, rows, display,
                          contrast=True)
    g = stats["guest"]
    history = stats["history"]
    # In quiet mode, each sample exposes the last write hash only.
    history["observed_hashes"] = history.pop("writes_after_first_flip")
    history["writes_after_first_flip"] = sum(r["ahci"]["4", "write"] for r in rows)
    ticks, saves, omitted = (rows[end-1][k] - rows[START-1][k] for k in ("ticks", "saves", "omitted"))
    commands = g.pop("ahci_lines")
    require(commands == dma["commands"] and ticks == dma["ticks"]
            and 0 < 2 * saves == dma["history_writes"], "missing or inconsistent measured I/O")
    g.update(ticks=ticks, saves=saves, ahci_commands=commands, printed_lines=commands - omitted,
             omitted_lines=omitted, **breakdown(rows, START, end))
    return dict(arm=arm, board=board, reuse=reuse, quiet=quiet, elf=elf, moves=moves,
                dma=dma, **stats)


def audit_all(root):
    sources = [check_sources(root / arm, arm) for arm in ARMS]
    require(len(set(sources)) == 1, "different input sources or kernel build wrappers")
    runs = []
    kernels = set()
    for arm in ARMS:
        pair = [audit(root / arm / board, arm, board) for board in BOARDS]
        elf = pair[0]["elf"]
        require(elf == pair[1]["elf"] and elf not in kernels, f"{arm}: inconsistent kernel pair")
        kernels.add(elf)
        runs.extend(pair)
    return runs


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(audit_all(args.directory), indent=2))
    except (OSError, ValueError, KeyError, IndexError, TypeError, csv.Error) as error:
        sys.exit(f"Contrast audit failed: {error}")
