"""Single-sector I/O expected for the live desktop's fixed FAT32 fixtures."""

# (AHCI port, LBA, write). The root volume is read-only. The two updates
# to HISTORY.DAT share a sector, each with its own read-modify-write.
_ROOT = tuple(("5", s, False) for s in (0, 1, 6, 1064, 1066, 1067, 32, 1068, *range(66762, 66773)))
_MOUNT = tuple(("4", s, False) for s in (0, 1, 6))
SAVE = _MOUNT + (("4", 66, False),) + (("4", 80, False), ("4", 80, True)) * 2


def snapshot(reuse):
    return _ROOT * (1 if reuse else 3) + _MOUNT


def check_serial_order(rows):
    """The original long soak has no DMA trace. Check its serial order alone."""
    tick = snapshot(False)

    def verify(commands, label, *, quitting=False):
        pos = 0

        def consume(group):
            nonlocal pos
            for expected in group:
                if quitting and pos == len(commands):
                    return  # Quit may interrupt the last sequence only.
                if pos == len(commands) or commands[pos] != expected:
                    raise ValueError(f"{label}: unexpected AHCI sequence at request {pos + 1}")
                pos += 1

        while pos < len(commands):
            consume(tick)
            if pos < len(commands) and commands[pos][0] == "4":
                consume(SAVE)

    for row in rows:
        verify(row["commands"], f"frame {row['n']}")
    if rows:
        verify(rows[-1]["trailing_commands"], "shutdown tail", quitting=True)
