#!/usr/bin/env python3
"""Invoke LLVM ar in bounded Windows command-line chunks.

musl's libc.a recipe passes every object in one argv vector. Windows rejects
that command line (ERROR_INVALID_PARAMETER, 87). The first chunk uses the
original operation; later chunks use q (quick append). llvm-ranlib builds the
index after all chunks, exactly as in musl's unmodified Makefile.
"""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

LLVM_AR = Path(os.environ.get("AURORA_LLVM_AR", "D:/Program/AndroidSdk/ndk/26.2.11394342/toolchains/llvm/prebuilt/windows-x86_64/bin/llvm-ar.exe"))
MAX_COMMAND_CHARS = 24000


def main() -> int:
    args = sys.argv[1:]
    if len(args) < 2:
        print("usage: ar_chunked.py OPERATION ARCHIVE [MEMBERS ...]", file=sys.stderr)
        return 2
    operation, archive, *members = args
    expanded: list[str] = []
    for member in members:
        if member.startswith("@"):
            expanded.extend(Path(member[1:]).read_text(encoding="utf-8").split())
        else:
            expanded.append(member)
    members = expanded
    if not members and operation == "rc":
        # musl's Makefile normally expands every object into one Windows argv,
        # which exceeds CreateProcess's limit before this script can chunk it.
        # The build-local patched recipe therefore calls us with no members.
        members = sorted(str(path) for pattern in ("obj/src/**/*.o", "obj/src/**/*.lo") for path in Path(".").glob(pattern))
    if not members:
        return subprocess.run([str(LLVM_AR), operation, str(archive)], check=False).returncode

    chunks: list[list[str]] = []
    current: list[str] = []
    current_len = len(str(LLVM_AR)) + len(operation) + len(archive) + 16
    for member in members:
        added = len(member) + 3
        if current and current_len + added > MAX_COMMAND_CHARS:
            chunks.append(current)
            current = []
            current_len = len(str(LLVM_AR)) + len(operation) + len(archive) + 16
        current.append(member)
        current_len += added
    if current:
        chunks.append(current)

    for index, chunk in enumerate(chunks):
        op = operation if index == 0 else "q"
        command = [str(LLVM_AR), op, archive, *chunk]
        print(f"llvm-ar chunk {index + 1}/{len(chunks)}: {len(chunk)} members, {sum(len(x) + 1 for x in command)} argv chars", flush=True)
        result = subprocess.run(command, check=False)
        if result.returncode:
            return result.returncode
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
