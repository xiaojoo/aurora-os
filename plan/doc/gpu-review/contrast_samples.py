"""Reconcile the contrast probe with the desktop serial stream."""
from collections import Counter
import re

from audit_soak import require, samples
from contrast import END


_EXTRA = re.compile(r"([01]) ([01]) ((?:[0-9]+ ){9}[0-9]+)")
_PORTS = (("4", "read"), ("4", "write"), ("5", "read"), ("5", "write"))


def parse_samples(log: str, reuse: bool, quiet: bool, *, end=None) -> list[dict]:
    """Return per-interval commands, cumulative ticks/saves/omissions and observed hashes.

    In a suppressed interval only the final write hash is observable. Keep
    exactly that observation in writes. Count commands from ahci instead.
    """
    require(type(reuse) is bool and type(quiet) is bool, "invalid contrast flags")
    if end is None:
        end = END
    require(type(end) is int and end > 1, "invalid sample window")
    lines = log.splitlines()
    probes = []
    for i, line in enumerate(lines):
        if "desktop-soak:" not in line:
            continue
        lines[i], _, extra = line.partition(" | ")
        match = _EXTRA.fullmatch(extra)
        require(match and (int(match[1]), int(match[2])) == (reuse, quiet),
                f"frame {len(probes) + 1}: invalid contrast fields or flags")
        values = tuple(map(int, match[3].split()))
        require(max(values) < 2**64, "contrast counter overflow")
        probes.append(values)
    rows = samples("\n".join(lines))
    require(len(rows) == len(probes) > end, "missing contrast samples or UI tail")

    # Ticks and saves start at loop entry. The AHCI probe starts only
    # after the first successful flip, so its counters must start at zero.
    ticks, saves, *_ = probes[0]
    require(saves <= ticks and not any(probes[0][2:]), "invalid initial contrast counters")
    previous = probes[0]
    for row, probe in zip(rows, probes):
        n = row["n"]
        tick, save, r4, w4, r5, w5, sector, digest, bad, omitted = probe
        dt, ds = tick - previous[0], save - previous[1]
        require(0 <= ds <= dt and not bad, f"frame {n}: invalid tick, save or AHCI anomaly")
        delta = tuple(x - y for x, y in zip((r4, w4, r5, w5), previous[2:6]))
        # Each tick reads the root 1 or 3 times and mounts /w. Saving
        # HISTORY.DAT additionally mounts, looks up, and updates it twice.
        require(delta == (3 * dt + 6 * ds, 2 * ds, (19 if reuse else 57) * dt, 0),
                f"frame {n}: AHCI counts disagree with ticks and saves")
        counts = Counter({key: value for key, value in zip(_PORTS, delta) if value})
        suppressed = quiet and n <= end
        require(omitted - previous[9] == (sum(delta) if suppressed else 0),
                f"frame {n}: wrong number of omitted AHCI lines")
        require(row["ahci"] == ({} if suppressed else counts),
                f"frame {n}: AHCI serial counts disagree with probe")
        if ds:
            require(sector == 80, f"frame {n}: unexpected history sector")
            last = ("4", sector, digest)
            if suppressed:
                row["writes"].append(last)
            else:
                require(row["writes"][-1] == last and all(
                    write[:2] == last[:2] for write in row["writes"]),
                    f"frame {n}: history write disagrees with probe")
        else:
            require((sector, digest) == previous[6:8], f"frame {n}: history changed without write")
        row.update(ticks=tick, saves=save, omitted=omitted, ahci=counts)
        previous = probe
    require(rows[-1]["ticks"] > rows[end - 1]["ticks"], "no AHCI evidence after window")
    return rows
