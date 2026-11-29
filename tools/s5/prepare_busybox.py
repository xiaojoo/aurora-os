#!/usr/bin/env python3
"""Extract and minimally patch BusyBox for the Windows-hosted Aurora build."""
from __future__ import annotations

import difflib
import hashlib
import json
import shutil
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
ARCHIVE = ROOT / "busybox-1.36.1.tar.bz2"
EXPECTED = "b8cc24c9574d809e7279c3be349795c5d5ceb6fdf19ca709f80cde50e47de314"
TREE = ROOT / "src" / "busybox-1.36.1-aurora"
PATCH = ROOT / "patches" / "busybox-0001-fixdep-alloca.patch"
REPORT = ROOT / "reports" / "busybox-patch-ledger.json"


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main() -> int:
    if sha256(ARCHIVE) != EXPECTED:
        raise RuntimeError("BusyBox archive hash mismatch")
    if TREE.exists():
        shutil.rmtree(TREE)
    with tarfile.open(ARCHIVE, "r:bz2") as archive:
        archive.extractall(ROOT / "src", filter="data")
    (ROOT / "src" / "busybox-1.36.1").rename(TREE)
    relative = "scripts/basic/fixdep.c"
    path = TREE / relative
    before = path.read_text(encoding="utf-8")
    old = "\tchar *s = alloca(len);\n"
    new = "\tchar *s = alloca(len + 1);\n"
    if before.count(old) != 1:
        raise RuntimeError("BusyBox fixdep patch anchor mismatch")
    after = before.replace(old, new, 1)
    path.write_text(after, encoding="utf-8", newline="\n")
    diff = "".join(difflib.unified_diff(before.splitlines(keepends=True), after.splitlines(keepends=True),
                                       fromfile=f"a/{relative}", tofile=f"b/{relative}"))
    PATCH.write_text(diff, encoding="utf-8", newline="\n")
    shutil.copyfile(TREE / "LICENSE", ROOT / "licenses" / "busybox-1.36.1-LICENSE")
    report = {
        "archive": ARCHIVE.name,
        "archive_sha256": EXPECTED,
        "official_sha256_sidecar": "https://busybox.net/downloads/busybox-1.36.1.tar.bz2.sha256",
        "tree": str(TREE.relative_to(ROOT)),
        "patch_count": 1,
        "entries": [{
            "path": relative,
            "before_sha256": hashlib.sha256(before.encode()).hexdigest(),
            "after_sha256": hashlib.sha256(after.encode()).hexdigest(),
            "patch": str(PATCH.relative_to(ROOT)),
            "patch_sha256": sha256(PATCH),
            "reason": "fixdep writes a terminator after a dependency token; reserve one byte",
        }],
    }
    REPORT.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(json.dumps({"archive_sha256": EXPECTED, "patch_count": 1, "ledger": str(REPORT)}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
