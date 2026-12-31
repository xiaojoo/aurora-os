"""Check block DMA order on its own and against every unsuppressed serial command."""
from collections import Counter
import re

from soak_io import SAVE, snapshot


_ATTACH = "virtio_gpu_cmd_res_back_attach res 0x3"
_BIND = "virtio_gpu_cmd_set_scanout id 0, res 0x{}, w 1280, h 800, x 0, y 0"
_DMA = re.compile(r"dma_blk_io dbs=0x[0-9a-f]+ bs=(0x[0-9a-f]+) offset=(\d+) to_dev=([01])")


def check_dma(trace: str, rows: list[dict], start: int, end: int, reuse: bool, *,
              quiet=False, tail_reads: list[tuple[str, int]] | None = None, partial_read=False) -> dict:
    """Compare DMA between final FLUSHes, reporting only (start,end].

    Snapshot I/O can run while the submitted scanout still has outstanding
    FLUSHes. Count its TRANSFERs to locate the last FLUSH. With tail_reads
    also check every later completion and any reads interrupted by quit.
    The two opaque block backend IDs must stay distinct and fixed. QEMU's
    per-request dbs address is transient and cannot serve as disk identity.
    """
    if not 1 <= start < end <= len(rows) or type(reuse) is not bool or type(quiet) is not bool:
        raise ValueError("invalid DMA interval")
    lines = trace.splitlines()
    if lines.count(_ATTACH) != 1:
        raise ValueError("missing or duplicate DMA start marker")
    disks = {}
    totals = Counter()
    tick = snapshot(reuse)
    n = transfers = remaining = 0
    last = end if tail_reads is None else len(rows)
    interleaved = Counter()
    batch = []

    def verify():
        pos = 0
        counts = Counter()
        serial = rows[n - 1]["commands"]
        # Suppression includes warmup but ends before the UI route.
        # Never infer it from the absence of serial records.
        suppressed = quiet and n <= end

        def command(port, sector, write):
            nonlocal pos
            if pos >= len(batch):
                raise ValueError(f"flip {n}: incomplete DMA sequence")
            device, offset, direction = batch[pos]
            pos += 1
            if (device != disks.setdefault(port, device) or len(set(disks.values())) != len(disks)
                    or offset != sector * 512 or direction != write):
                raise ValueError(f"flip {n}: unexpected DMA target or direction at request {pos}")
            if not suppressed and (pos > len(serial) or serial[pos - 1] != (port, sector, write)):
                raise ValueError(f"flip {n}: serial and DMA disagree at request {pos}")
            counts[port, "write" if write else "read"] += 1

        while pos < len(batch):
            for op in tick:
                command(*op)
            # Saving HISTORY.DAT mounts /w again, looks up its directory
            # entry and overwrites records then header on the same sector.
            if pos < len(batch) and batch[pos][0] == disks["4"]:
                for op in SAVE:
                    command(*op)
        if counts != rows[n - 1]["ahci"]:
            raise ValueError(f"flip {n}: DMA and guest command counts disagree")
        if len(serial) != (0 if suppressed else pos):
            raise ValueError(f"flip {n}: unexpected serial request count")
        if start < n <= end:
            totals.update(counts)

    for line in lines[lines.index(_ATTACH) + 1:]:
        if line in ("virtio_gpu_cmd_res_xfer_toh_2d res 0x1",
                    "virtio_gpu_cmd_res_xfer_toh_2d res 0x3"):
            if remaining:
                raise ValueError(f"flip {n}: transfer before final FLUSH")
            transfers += 1
        elif line.startswith("virtio_gpu_cmd_set_scanout "):
            n += 1
            if remaining or not transfers or line != _BIND.format(3 if n % 2 else 1):
                raise ValueError(f"flip {n}: wrong scanout in DMA trace")
            remaining, transfers = transfers, 0
        elif line.startswith("virtio_gpu_cmd_res_flush "):
            slot = 3 if n % 2 else 1
            if not remaining or not line.startswith(f"virtio_gpu_cmd_res_flush res 0x{slot}, "):
                raise ValueError(f"flip {n}: unexpected FLUSH in DMA trace")
            remaining -= 1
            if not remaining and n <= last:
                if n > 1:
                    verify()
                batch.clear()
                if n == last and tail_reads is None:
                    break
        elif (n > 1 or n == 1 and not remaining) and line.startswith("dma_blk_io"):
            match = _DMA.fullmatch(line)
            if not match:
                raise ValueError(f"flip {n if remaining else n+1}: malformed DMA request")
            if remaining and n <= last:
                interleaved[n] += 1
            batch.append((match[1], int(match[2]), int(match[3])))
    if not last <= n <= last + 1 or remaining or transfers or not totals:
        raise ValueError("incomplete DMA evidence")
    result = dict(commands=sum(totals.values()), root_reads=totals["5", "read"],
                  rw_reads=totals["4", "read"], history_writes=totals["4", "write"],
                  ticks=totals["5", "read"] // sum(port == "5" for port, _, _ in tick))
    if interleaved:
        result["before_final_flush"] = dict(interleaved)
    if tail_reads is not None:
        # At quit, a synchronous read can already be in QEMU before its
        # serial line is complete. Never allow an unaccounted write.
        sequence = [(port, sector) for port, sector, _ in tick]
        expected = [(disks[p], s * 512, 0) for p, s in sequence]
        pending = len(batch) - len(tail_reads)
        if (pending not in (0, 1) or batch != expected[:len(batch)]
                or tail_reads != sequence[:len(tail_reads)]
                or partial_read and (tail_reads or pending != 1)):
            raise ValueError("unexpected DMA after final guest sample")
        result["tail"] = dict(read_requests=len(batch), complete_lines=len(tail_reads),
                              partial_line=partial_read)
    return result
