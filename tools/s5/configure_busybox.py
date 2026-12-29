#!/usr/bin/env python3
"""Reduce BusyBox allnoconfig to the S2.4 disk-root tool set."""
from pathlib import Path
import sys

path = Path(sys.argv[1])
enabled = {
    "STATIC",
    # ADR-108/ADR-889 既有最小集合。
    "CAT", "ECHO", "TRUE", "FALSE", "WC", "GREP",
    # ADR-902（S2.4 首片）：文件与目录基础工具，覆盖 ls/mkdir/rmdir/rm/mv/cp/head/tail/sort/pwd。
    "LS", "MKDIR", "RMDIR", "RM", "MV", "CP", "PWD", "HEAD", "TAIL", "SORT",
}
disabled = {"PIE", "LONG_OPTS", "DESKTOP"}
lines = path.read_text(encoding="utf-8").splitlines()
out = []
seen = set()
for line in lines:
    key = None
    if line.startswith("CONFIG_") and "=" in line:
        key = line.split("=", 1)[0][7:]
    elif line.startswith("# CONFIG_") and line.endswith(" is not set"):
        key = line[len("# CONFIG_"):-len(" is not set")]
    if key in enabled:
        if key not in seen:
            out.append(f"CONFIG_{key}=y")
            seen.add(key)
        continue
    if key in disabled:
        if key not in seen:
            out.append(f"# CONFIG_{key} is not set")
            seen.add(key)
        continue
    out.append(line)
for key in sorted(enabled | disabled):
    if key not in seen:
        out.append(f"CONFIG_{key}=y" if key in enabled else f"# CONFIG_{key} is not set")
path.write_text("\n".join(out) + "\n", encoding="utf-8", newline="\n")
