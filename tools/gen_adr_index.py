#!/usr/bin/env python3
"""机械生成 docs/adr/INDEX.md：编号 / 标题 / 状态。

为什么要有它：ADR 已 700+ 份，"某件事有没有裁决"靠全文搜索太慢，
而状态（已采纳 / 提议 / 决定不做 / 被替代）散在各文件头部，没有总表。
本脚本只做**机械抽取**，不解释语义：状态列照抄文件里第一行「状态：…」，
没有该行就写「未标注」——不猜。改 ADR 后重跑本脚本即可刷新。

用法：python tools/gen_adr_index.py
输出：docs/adr/INDEX.md（UTF-8、LF、按编号升序；无时间戳，可复现）。
"""
from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ADR_DIR = ROOT / "docs" / "adr"
OUT = ADR_DIR / "INDEX.md"


def extract(path: Path) -> tuple[int, str, str]:
    num = int(re.match(r"ADR-(\d+)", path.name).group(1))
    text = path.read_text(encoding="utf-8", errors="replace")
    lines = text.splitlines()
    title = path.stem
    for ln in lines[:10]:
        if ln.startswith("# "):
            title = ln[2:].strip()
            break
    status = "未标注"
    for ln in lines[:20]:
        m = re.search(r"状态[:：]\s*(.+)", ln)
        if m:
            status = m.group(1).strip().strip("*").strip()
            break
    # 表格单元里不许有裸竖线；去掉 markdown 加粗标记（纯表示，不改语义）
    title = title.replace("**", "").replace("|", "\\|")
    status = status.replace("**", "").replace("|", "\\|")
    return num, title, status


def main() -> None:
    rows = []
    for path in ADR_DIR.glob("ADR-*.md"):
        if not re.match(r"ADR-\d+", path.name):
            continue  # ADR-template.md 之类
        rows.append((extract(path), path.name))
    rows.sort(key=lambda r: r[0][0])
    out = [
        "# ADR 索引",
        "",
        "> 由 `tools/gen_adr_index.py` 机械生成（改 ADR 后重跑刷新）。",
        "> 状态列照抄各 ADR 头部第一行「状态：…」；「未标注」= 文件头 20 行内没有该行，不代表没有裁决。",
        "> 语义以 ADR 正文为准；本表不做解释。",
        "",
        f"共 {len(rows)} 份。",
        "",
        "| 编号 | 标题 | 状态 | 文件 |",
        "|---|---|---|---|",
    ]
    for (num, title, status), name in rows:
        out.append(f"| {num} | {title} | {status} | [{name}]({name}) |")
    OUT.write_text("\n".join(out) + "\n", encoding="utf-8", newline="\n")
    print(f"INDEX.md: {len(rows)} 份 ADR")


if __name__ == "__main__":
    main()