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
PATCH_DIR = ROOT / "patches"
REPORT = ROOT / "reports" / "busybox-patch-ledger.json"


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def patch_file(tree: Path, relative: str, edits: list[tuple[str, str]], reason: str,
               patch_path: Path) -> dict[str, object]:
    path = tree / relative
    before = path.read_text(encoding="utf-8")
    after = before
    for old, new in edits:
        if after.count(old) != 1:
            raise RuntimeError(f"BusyBox patch anchor mismatch: {relative}: {old!r}")
        after = after.replace(old, new, 1)
    path.write_text(after, encoding="utf-8", newline="\n")
    diff = "".join(difflib.unified_diff(before.splitlines(keepends=True), after.splitlines(keepends=True),
                                       fromfile=f"a/{relative}", tofile=f"b/{relative}"))
    patch_path.write_text(diff, encoding="utf-8", newline="\n")
    return {
        "path": relative,
        "before_sha256": hashlib.sha256(before.encode()).hexdigest(),
        "after_sha256": hashlib.sha256(after.encode()).hexdigest(),
        "patch": str(patch_path.relative_to(ROOT)),
        "patch_sha256": sha256(patch_path),
        "patch_count": len(edits),
        "reason": reason,
    }


def main() -> int:
    if sha256(ARCHIVE) != EXPECTED:
        raise RuntimeError("BusyBox archive hash mismatch")
    if TREE.exists():
        shutil.rmtree(TREE)
    with tarfile.open(ARCHIVE, "r:bz2") as archive:
        archive.extractall(ROOT / "src", filter="data")
    (ROOT / "src" / "busybox-1.36.1").rename(TREE)
    PATCH_DIR.mkdir(parents=True, exist_ok=True)
    entries = [
        patch_file(
            TREE,
            "scripts/basic/fixdep.c",
            [
                ("\tchar *s = alloca(len);\n", "\tchar *s = alloca(len + 1);\n"),
            ],
            "fixdep writes a terminator after a dependency token; reserve one byte",
            PATCH_DIR / "busybox-0001-fixdep-alloca.patch",
        ),
        patch_file(
            TREE,
            "archival/tar.c",
            [
                # ADR-903：不启用 LONG_OPTS / 压缩流时，tar.c 仍无条件引用这两个符号；
                # 用配置宏包住，避免为链接而额外塞进 gzip / long-options 代码（1 MiB 根卷容量有限）。
                (
                    "\t\ttar_handle->action_data = data_extract_to_command;\n",
                    "#if ENABLE_FEATURE_TAR_TO_COMMAND\n"
                    "\t\ttar_handle->action_data = data_extract_to_command;\n"
                    "#endif\n",
                ),
                (
                    "\tif (opt & OPT_ANY_COMPRESS) {\n",
                    "#if (ENABLE_FEATURE_SEAMLESS_Z || ENABLE_FEATURE_SEAMLESS_GZ"
                    " || ENABLE_FEATURE_SEAMLESS_BZ2 || ENABLE_FEATURE_SEAMLESS_LZMA"
                    " || ENABLE_FEATURE_SEAMLESS_XZ)\n"
                    "\tif (opt & OPT_ANY_COMPRESS) {\n",
                ),
                (
                    "\t\ttar_handle->seek = seek_by_read;\n"
                    "\t\t/*tar_handle->offset = 0; - already is */\n"
                    "\t}\n",
                    "\t\ttar_handle->seek = seek_by_read;\n"
                    "\t\t/*tar_handle->offset = 0; - already is */\n"
                    "\t}\n"
                    "#endif\n",
                ),
                # ADR-903：Aurora StatV1 没有 st_dev/st_ino（均返回 0），tar 的
                # "不要把归档自己打进去"判断会把每个输入文件都误认成归档本身。
                (
                    "\tif (tbInfo->tarFileStatBuf.st_dev == statbuf->st_dev\n"
                    "\t && tbInfo->tarFileStatBuf.st_ino == statbuf->st_ino\n"
                    "\t) {\n",
                    "\t/* ADR-903: StatV1 has no inode/dev (both zero); only apply this\n"
                    "\t * self-archive guard when the filesystem actually provides inodes. */\n"
                    "\tif (statbuf->st_ino != 0\n"
                    "\t && tbInfo->tarFileStatBuf.st_dev == statbuf->st_dev\n"
                    "\t && tbInfo->tarFileStatBuf.st_ino == statbuf->st_ino\n"
                    "\t) {\n",
                ),
            ],
            "tar.c references --to-command and fork_transformer even when optional features are disabled",
            PATCH_DIR / "busybox-0002-tar-optional-callbacks.patch",
        ),
    ]
    shutil.copyfile(TREE / "LICENSE", ROOT / "licenses" / "busybox-1.36.1-LICENSE")
    report = {
        "archive": ARCHIVE.name,
        "archive_sha256": EXPECTED,
        "official_sha256_sidecar": "https://busybox.net/downloads/busybox-1.36.1.tar.bz2.sha256",
        "tree": str(TREE.relative_to(ROOT)),
        "patch_count": sum(int(e["patch_count"]) for e in entries),
        "entries": entries,
    }
    REPORT.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(json.dumps({"archive_sha256": EXPECTED, "patch_count": report["patch_count"], "ledger": str(REPORT)}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())