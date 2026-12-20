#!/usr/bin/env python3
"""ADR-762 P0：从 kernel/src/sched/user.rs 生成 tools/syzkaller/aurora_numbers.txt。

用法：
    python tools/gen_syzkaller_numbers.py          # 重写 tools/syzkaller/aurora_numbers.txt
    python tools/gen_syzkaller_numbers.py --check  # 只比对，不一致退出 1（不写盘）

为什么要有它：ADR-762 P0 要求「号表引用 kernel/src/sched/user.rs 常量生成（脚本生成而
非手抄，配 check 门禁对账防漂移）」。手抄的号表会随源码改名/改号漂移，而漂移的
description 会让 syzkaller 生成**另一个号**的输入——那种错在崩溃之前都看不见。
"""
from __future__ import annotations

import argparse
import hashlib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
KERNEL_USER = ROOT / "kernel" / "src" / "sched" / "user.rs"
NUMBERS = ROOT / "tools" / "syzkaller" / "aurora_numbers.txt"

# `pub const SYS_XXX: u64 = N;` —— 与 check-syscall-abi-arms 读同一份写法。
CONST_RE = re.compile(r"(?m)^\s*pub const\s+(SYS_[A-Z0-9_]+)\s*:\s*u64\s*=\s*(\d+)\s*;")


def parse_kernel_consts(text: str) -> dict[str, int]:
    """从 user.rs 源码抽出全部 SYS_* 常量（名 → 号）。"""
    out: dict[str, int] = {}
    for match in CONST_RE.finditer(text):
        out[match.group(1)] = int(match.group(2))
    return out


def render(kernel_bytes: bytes) -> str:
    """按固定格式渲染号表：头 3 行（来源 + sha256 + 条目数），正文按号升序排。

    **行尾归一化（2026-12-20）**：sha256 必须对 **LF 归一化后的字节**取，不能对工作区
    原始字节取。`user.rs` 带 `text=auto` 属性，git 在 Windows 检出 CRLF、Linux 检出 LF——
    同一份源码两个平台字节不同 ⇒ 原始字节 sha 不同 ⇒ 号表在生成平台绿、在另一平台必红
    （实测 Linux CI `check-syzkaller-desc` 自 ADR-762 落地起每 push 必红）。归一化到 LF
    （git 索引里的规范形）后，两平台算出同一个 sha。解析同样用归一化字节，保证确定性。
    """
    kernel_bytes = kernel_bytes.replace(b"\r\n", b"\n")
    consts = parse_kernel_consts(kernel_bytes.decode("utf-8", errors="replace"))
    if not consts:
        raise SystemExit("kernel/src/sched/user.rs 里没抽到任何 SYS_* 常量（正则/路径坏了）")
    sha = hashlib.sha256(kernel_bytes).hexdigest()
    lines = [
        "# GENERATED FILE — DO NOT EDIT.",
        f"# source: kernel/src/sched/user.rs",
        f"# sha256: {sha}",
        f"# entries: {len(consts)}",
    ]
    for name, number in sorted(consts.items(), key=lambda kv: (kv[1], kv[0])):
        lines.append(f"{name} {number}")
    return "\n".join(lines) + "\n"


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true", help="只比对不写盘")
    args = parser.parse_args(argv)
    kernel_bytes = KERNEL_USER.read_bytes()
    want = render(kernel_bytes)
    if args.check:
        if not NUMBERS.is_file():
            print(f"缺 {NUMBERS.relative_to(ROOT)}（跑 python tools/gen_syzkaller_numbers.py）")
            return 1
        have = NUMBERS.read_text(encoding="utf-8")
        if have != want:
            print(f"{NUMBERS.relative_to(ROOT)} 与 kernel/src/sched/user.rs 不一致（重新生成并提交）")
            return 1
        print(f"syzkaller 号表新鲜：{NUMBERS.relative_to(ROOT)}")
        return 0
    NUMBERS.write_text(want, encoding="utf-8", newline="\n")
    print(f"wrote {NUMBERS.relative_to(ROOT)}: {len(parse_kernel_consts(kernel_bytes.decode('utf-8')))} entries")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))