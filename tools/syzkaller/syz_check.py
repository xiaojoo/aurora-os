#!/usr/bin/env python3
"""ADR-762 P0：aurora.txt（syzlang 描述）与 syzkaller 号表、内核常量的对账门禁。

四条判据（任一不满足即非零退出）：
  1. aurora_numbers.txt 的每一行都与 kernel/src/sched/user.rs 的
     `pub const SYS_X: u64 = N;` 一致（缺、多、号不同都报）。
  2. 号表头的 `# sha256:` 必须等于当前 user.rs 的 sha256（源码改过就必须重新生成）。
  3. aurora.txt 的每个调用行上方紧邻的注释块里都必须有 `# SYS_xxx` 号标注
     （syzlang 不允许调用行尾跟注释：上游 pkg/ast.Parse 报 "unexpected comment"），
     且该常量在 user.rs 里存在、不重复被两个调用引用；调用名也不重复。
  4. 覆盖下限（防空转）：user.rs 至少抽出 40 个常量，aurora.txt 至少解析出 12 个带号调用。

为什么要这三方对账：号表是生成物、描述是手写物、常量是源码物——任何两者漂移都不报错，
直到 syzkaller 拿另一个号发调用。**检测到漂移不等于修好**：只报红，不自动改文件。
"""
from __future__ import annotations

import argparse
import hashlib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
KERNEL_USER = ROOT / "kernel" / "src" / "sched" / "user.rs"
NUMBERS = ROOT / "tools" / "syzkaller" / "aurora_numbers.txt"
DESC = ROOT / "tools" / "syzkaller" / "aurora.txt"

SYS_CONST_RE = re.compile(r"(?m)^\s*pub const\s+(SYS_[A-Z0-9_]+)\s*:\s*u64\s*=\s*(\d+)\s*;")
NUMBER_RE = re.compile(r"^(SYS_[A-Z0-9_]+)[ \t]+(\d+)$")
CALL_RE = re.compile(r"^([a-z_][a-z0-9_]*)\s*\(")
ANNOT_RE = re.compile(r"^#\s*(SYS_[A-Z0-9_]+)(?![A-Za-z0-9_])")
SHA_RE = re.compile(r"^#\s*sha256:\s*([0-9a-f]{64})\s*$")

MIN_CONSTS = 40
MIN_CALLS = 12


def parse_kernel(text: str) -> dict[str, int]:
    return {m.group(1): int(m.group(2)) for m in SYS_CONST_RE.finditer(text)}


def parse_numbers(text: str) -> tuple[dict[str, int], list[str]]:
    table: dict[str, int] = {}
    bad: list[str] = []
    for lineno, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        m = NUMBER_RE.match(line)
        if not m:
            bad.append(f"aurora_numbers.txt:{lineno}: 无法解析行 {raw!r}")
            continue
        name, number = m.group(1), int(m.group(2))
        if name in table:
            bad.append(f"aurora_numbers.txt:{lineno}: 重复条目 {name}")
        table[name] = number
    return table, bad


def parse_desc(text: str) -> tuple[list[tuple[str, str, int]], list[str]]:
    """抽出 (调用名, 号常量名, 行号)；调用上方紧邻注释块缺号标注记 bad。

    syzlang 的注释不能跟在调用行尾（上游 pkg/ast.Parse 报 unexpected comment），
    所以号标注写成调用上方紧邻的独立注释行 `# SYS_xxx — 说明`；同一注释块里的
    多行文字不影响识别，空行或别的定义会清掉 pending。
    """
    calls: list[tuple[str, str, int]] = []
    bad: list[str] = []
    pending: str | None = None
    for lineno, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line:
            pending = None
            continue
        if line.startswith("#"):
            if pending is None:
                m = ANNOT_RE.match(line)
                if m:
                    pending = m.group(1)
            continue
        m = CALL_RE.match(line)
        if not m:
            pending = None
            continue
        name = m.group(1)
        if pending is None:
            bad.append(f"aurora.txt:{lineno}: 调用 {name} 上方缺 `# SYS_xxx` 号标注")
        else:
            calls.append((name, pending, lineno))
        pending = None
    return calls, bad


def check_texts(
    kernel_text: str,
    numbers_text: str,
    desc_text: str,
    kernel_sha: str | None = None,
    min_consts: int = MIN_CONSTS,
    min_calls: int = MIN_CALLS,
) -> list[str]:
    bad: list[str] = []
    # 行尾归一化（2026-12-20）：与 gen_syzkaller_numbers.py 同口径，sha 对 LF 归一化字节取。
    # user.rs 带 text=auto，Windows 检出 CRLF / Linux 检出 LF，原始字节 sha 两平台不同。
    kernel_text = kernel_text.replace("\r\n", "\n")
    kernel = parse_kernel(kernel_text)
    if len(kernel) < min_consts:
        bad.append(f"user.rs 只抽出 {len(kernel)} 个 SYS_* 常量（< {min_consts}）—— 正则/路径坏了，门禁在空转")
    if kernel_sha is None:
        kernel_sha = hashlib.sha256(kernel_text.encode("utf-8")).hexdigest()

    recorded = None
    for raw in numbers_text.splitlines():
        if not raw.strip():
            continue
        if not raw.strip().startswith("#"):
            break
        sm = SHA_RE.match(raw.strip())
        if sm:
            recorded = sm.group(1)
            break
    if recorded != kernel_sha:
        bad.append(
            f"号表 sha256 过期：表头 {str(recorded)[:12]} ≠ user.rs {kernel_sha[:12]}"
            "（跑 python tools/gen_syzkaller_numbers.py 重新生成并提交）"
        )

    table, nbad = parse_numbers(numbers_text)
    bad += nbad
    for name in sorted(set(kernel) | set(table)):
        if name not in table:
            bad.append(f"号表缺 {name}（user.rs = {kernel[name]}）")
        elif name not in kernel:
            bad.append(f"号表有 {name}={table[name]}，但 user.rs 里没有这个常量")
        elif table[name] != kernel[name]:
            bad.append(f"号表 {name}={table[name]} 与 user.rs = {kernel[name]} 不一致")

    calls, dbad = parse_desc(desc_text)
    bad += dbad
    if len(calls) < min_calls:
        bad.append(f"aurora.txt 只解析出 {len(calls)} 个带号调用（< {min_calls}）—— 门禁在空转或写法漂了")
    seen_names: dict[str, int] = {}
    seen_consts: dict[str, int] = {}
    for name, const, lineno in calls:
        if name in seen_names:
            bad.append(f"aurora.txt:{lineno}: 调用名 {name} 与第 {seen_names[name]} 行重复")
        seen_names[name] = lineno
        if const in seen_consts:
            bad.append(f"aurora.txt:{lineno}: {const} 已由第 {seen_consts[const]} 行的调用引用")
        seen_consts[const] = lineno
        if const not in kernel:
            bad.append(f"aurora.txt:{lineno}: {name} 标了 {const}，但 user.rs 里没有这个常量")
    return bad


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", default=str(ROOT), help="仓库根（测试用，默认本仓库）")
    args = parser.parse_args(argv)
    root = Path(args.root).resolve()
    kernel_path = root / "kernel" / "src" / "sched" / "user.rs"
    numbers_path = root / "tools" / "syzkaller" / "aurora_numbers.txt"
    desc_path = root / "tools" / "syzkaller" / "aurora.txt"
    try:
        kernel_bytes = kernel_path.read_bytes()
        numbers_text = numbers_path.read_text(encoding="utf-8")
        desc_text = desc_path.read_text(encoding="utf-8")
    except OSError as exc:
        print(f"check-syzkaller-desc: 读文件失败：{exc}")
        return 1
    # 行尾归一化（2026-12-20）：sha 对 LF 归一化字节取，与生成器同口径，跨平台一致。
    kernel_bytes = kernel_bytes.replace(b"\r\n", b"\n")
    bad = check_texts(
        kernel_bytes.decode("utf-8", errors="replace"),
        numbers_text,
        desc_text,
        kernel_sha=hashlib.sha256(kernel_bytes).hexdigest(),
    )
    if bad:
        for item in bad:
            print("  " + item)
        print(f"check-syzkaller-desc: FAIL ({len(bad)})")
        return 1
    print("check-syzkaller-desc: OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))