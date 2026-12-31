"""Replay both 10,000-interval reuse captures with full AHCI and DMA evidence."""
import argparse
import csv
import json
from pathlib import Path
import sys

from audit_contrast import BOARDS, audit_window, check_sources
from audit_soak import AHCI, read, require
from reuse_sources import check_chain
from audit_root_trial import audit_pair as audit_trial


def check_readbacks(log, history):
    """Link the initial file creation, every pair of overwrites and the final FAT sector."""
    before, _, after = log.partition(" desktop-soak: ")
    require("root-trial:" not in log and
            before.count("hist_loaded=0 hist_len=1 writable=true persisted=true day=1") == 1,
            "expected a fresh history file without injected faults")
    initial = [m[4] for m in map(AHCI.fullmatch, before.splitlines())
               if m and m[1] == "4" and int(m[2], 16) == 80 and m[3] == "35"]
    require(len(initial) == 1, "missing or ambiguous initial history write")
    previous, = initial
    writes = ticks = last_save = 0
    reading = True
    for line in after.splitlines():
        command = AHCI.fullmatch(line)
        if not command:
            continue
        # check_dma already verifies the complete per-tick request sequence.
        # Count each root LBA 0 separately, even for multiple ticks in one flip.
        if command[1] == "5" and int(command[2], 16) == 0:
            ticks += 1
        if command[1] != "4" or int(command[2], 16) != 80:
            continue
        require(command[3] == ("25" if reading else "35"), "unexpected history RMW order")
        if reading:
            require(command[4] == previous,
                    f"history read disagrees with write {writes}")
        else:
            # The 360-byte records include a new sample count. Rewriting the
            # already valid, constant eight-byte header cannot change the sector.
            if writes % 2:
                require(command[4] == previous, f"history pair {writes // 2 + 1} differs")
                last_save = ticks
            else:
                require(ticks > last_save and command[4] != previous,
                        f"stale history record at write {writes + 1}")
            previous = command[4]
            writes += 1
        reading = not reading
    require(reading and writes % 2 == 0 and writes == history["writes_after_first_flip"] > 0
            and previous == history["last_fnv64"], "incomplete history readback chain")
    # The fresh file starts with one sample. Later unsaved ticks do not count.
    require(history["samples"] == last_save + 1, "wrong history sample count at final save")
    return writes - 1


def audit(root, board):
    result = audit_window(root, "reuse", board, mode="reuse", end=10_200, expected_moves=10_220)
    history = result["history"]
    history["verified_readbacks"] = check_readbacks(read(root / "run-001.log"), history)
    return result


def audit_pair(root):
    check_sources(root, "reuse")
    runs = [audit(root / board, board) for board in BOARDS]
    require(runs[0]["elf"] == runs[1]["elf"], "different reuse kernels")
    return runs


def audit_archive(root):
    sources = check_chain(root, root / "live")
    trial = audit_trial(root / "trial")
    live = audit_pair(root / "live")
    require(live[0]["elf"] != trial[0]["elf"], "wrong reuse/trial kernel pair")
    return dict(sources=sources, trial=trial, live=live)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="complete archive or its live directory")
    args = parser.parse_args()
    try:
        replay = audit_archive if (args.directory / "live").is_dir() else audit_pair
        print(json.dumps(replay(args.directory), indent=2))
    except (OSError, ValueError, KeyError, IndexError, TypeError, csv.Error) as error:
        sys.exit(f"Reuse audit failed: {error}")
