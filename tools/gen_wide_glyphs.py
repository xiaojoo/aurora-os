#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""ADR-560：从系统字体生成 AUI 宽字形表（16x16 位图）。

## 为什么要它

文档 §7.6 要求「ASCII + 常用 3500 汉字」，而仓库里只有 848 项（826 CJK）。
手工补 2600+ 个字形不可能 —— 必须从真字体栅格化。

## 输出格式

与现有 `font_ui.rs` 完全一致：
- 每个字形 5 个 `u64`（16 行 x 16 位 = 256 位，用 5x64=320 位装）
- 行 r 的位在 `words[r // 4]` 的 `(r % 4) * 16` 起始位置
- 高位在前（bit 15 = 最左像素）

## 为什么是 16x16

fbcon 是 8x19 字符格，CJK 占双宽 = 16 像素。与现有表一致。

## 用法

    python tools/gen_wide_glyphs.py --check     # 只报告覆盖，不写文件
    python tools/gen_wide_glyphs.py --write     # 重新生成 font_ui.rs 的两个表
"""
import argparse
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TARGET = ROOT / "crates" / "aui-text" / "src" / "font_ui.rs"

# 系统字体候选（按优先级）。仓库里没有字体文件 —— 这是刻意的：
# 字体是几十 MB 的二进制，不该进版本库。生成器在构建机上跑一次。
# **ADR-561：只用自由许可字体。**
#
# **ADR-560 用了 `simsun.ttc` —— 那是微软系统字体，许可不明。**
# 企业发布不能带不明许可的字形数据 —— 所以候选表里**不再包含任何系统商用字体**。
#
# | 字体 | 许可 | 能否派生位图 |
# |---|---|---|
# | Noto Sans SC | OFL-1.1 | ✅ |
# | Source Han Sans / Serif | OFL-1.1 | ✅ |
# | WenQuanYi Zen Hei | GPL-2.0 + font exception | ✅ |
FONT_CANDIDATES = [
    r"C:\Windows\Fonts\NotoSansSC-VF.ttf",
    r"C:\Windows\Fonts\NotoSansSC-Regular.otf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    "/usr/share/fonts/opentype/source-han-sans/SourceHanSans-Regular.otf",
]

PIX = 16


def pick_font():
    from PIL import ImageFont
    for p in FONT_CANDIDATES:
        if pathlib.Path(p).exists():
            try:
                return ImageFont.truetype(p, PIX), p
            except Exception:
                continue
    return None, None


def glyph_words(font, ch):
    """把一个字符渲染成 5 个 u64。"""
    from PIL import Image, ImageDraw
    img = Image.new("L", (PIX, PIX), 0)
    d = ImageDraw.Draw(img)
    # anchor="lt" 让基线落在左上，与 16x16 格对齐
    # **ADR-561：垂直居中。**
    #
    # 实测：Noto Sans SC 的 bbox 是 `(0, 2, 16, 18)` —— 整体下移 2 像素，
    # 直接用 `(0,0)` 会让所有字在格子里偏上。
    # 所以按 bbox 的高度算一个偏移。
    bb = d.textbbox((0, 0), ch, font=font, anchor="lt")
    dy = (PIX - (bb[3] - bb[1])) // 2 - bb[1]
    d.text((0, dy), ch, fill=255, font=font, anchor="lt")
    px = img.load()
    # **ADR-562：每像素 4 位 alpha，不是 1 位。**
    #
    # 实测：`GlyphRows::Wide(rows) => ((rows[row] >> (60 - 4 * c)) & 0xF)`
    # —— 它从每个 u64 里读**每像素 4 位**的 alpha（16 像素 x 4 位 = 64 位）。
    # 而 ADR-560/561 生成的是 **1 位位图** —— 那会让所有字变成锯齿。
    #
    # 位序：第 c 个像素在 `60 - 4*c`（c=0 是最左，c=15 是最右）。
    words = [0] * PIX
    for y in range(PIX):
        row = 0
        for x in range(PIX):
            # 取 4 位灰度（0..15）
            a = px[x, y] >> 4
            row |= (a & 0xF) << (60 - 4 * x)
        words[y] = row
    return words


def load_existing_cps():
    """读出现有 WIDE_UI_CP，用于保留手工调整过的字符。"""
    if not TARGET.exists():
        return []
    t = TARGET.read_text(encoding="utf-8", errors="replace")
    i = t.find("WIDE_UI_CP")
    if i < 0:
        return []
    j = t.find("];", i)
    seg = t[i:j]
    out = []
    for tok in seg.replace(",", " ").split():
        if tok.startswith("0x"):
            try:
                out.append(int(tok, 16))
            except ValueError:
                pass
    return out


# **ADR-561：按频率取，不按字库顺序截断。**
#
# ADR-560 的错误：它按 GB2312 字库**顺序**取前 3500 个，
# 结果「中」「字」这种最常用的字**不在里面**（实测：0x4E2D 不在）。
#
# 现在改为：**GB2312 一级全量 3755 字**。
# 一级字库本身就是「常用字」的定义 —— 不再二次截断。
#
# GB2312 一级：区 16-55，位 1-94 ⇒ 3755 字。
def gb2312_level1():
    cps = []
    for zone in range(16, 56):
        for pos in range(1, 95):
            try:
                b = bytes([zone + 0xA0, pos + 0xA0])
                ch = b.decode("gb2312")
                cps.append(ord(ch))
            except (UnicodeDecodeError, IndexError):
                continue
    return cps


def gb2312_level2():
    """GB2312 二级（区 56-87）—— 不常用，不取。"""
    return []


# 非 CJK 符号（与现有表的 22 项一致）
SYMBOLS = [0x00A7, 0x00B1, 0x00D7, 0x00F7, 0x2014, 0x2192, 0x21D2, 0x2212,
           0x2227, 0x2248, 0x2265, 0x2461, 0x25A0, 0x25B2, 0x25BC, 0x25C6,
           0x2605, 0x2610, 0x2611, 0x2713, 0x2717, 0xFF08]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--write", action="store_true")
    ap.add_argument("--limit", type=int, default=3755)
    a = ap.parse_args()

    font, path = pick_font()
    if font is None:
        print("找不到可用字体。候选：")
        for p in FONT_CANDIDATES:
            print("  ", p)
        return 2

    existing = set(load_existing_cps())
    cjk = gb2312_level1()[: a.limit]
    all_cps = sorted(set(SYMBOLS) | set(cjk) | existing)

    print(f"字体: {path}")
    print(f"现有: {len(existing)} 项")
    print(f"目标: {len(all_cps)} 项（符号 {len(SYMBOLS)} + CJK {len(cjk)} + 保留 {len(existing)}）")

    if a.check:
        print("（--check：不写文件）")
        return 0

    if not a.write:
        print("用 --write 才会写文件。")
        return 0

    # **ADR-564：同时写两份。**
    write_aui_text(all_cps, font)
    write_kernel(all_cps, font, extra=load_kernel_cps())
    write_kernel_body(all_cps, font, extra=load_body_cps())
    # **ADR-569：资源文件也要同步**
    write_hex_asset(ROOT / "kernel" / "assets" / "font16x16_body.hex",
                   sorted(set(all_cps) | set(load_body_cps())), font)
    write_hex_asset(ROOT / "kernel" / "assets" / "font16x16_ui.hex",
                   all_cps, font)

    # **ADR-571：ASCII 资源三个文件也要写**
    write_ascii_asset(ROOT / "kernel" / "assets" / "font8x16.hex", font)
    write_ascii_asset(ROOT / "kernel" / "assets" / "font8x16_body.hex", font)
    write_ascii_asset(ROOT / "kernel" / "assets" / "font8x16_ui.hex", font)
    print("两份已同步写入。")
    return 0

    rows = []
    for cp in all_cps:
        w = glyph_words(font, chr(cp))
        rows.append("    [" + ", ".join(f"0x{v:016X}" for v in w) + "],")

    body = "\n".join(rows)
    cp_list = ",\n    ".join(", ".join(f"0x{c:04X}" for c in all_cps[i:i+10])
                               for i in range(0, len(all_cps), 10))

    new_block = (
        "#[allow(clippy::all)]\n"
        f"pub(crate) const FONT_UI_WIDE: [[u64; 16]; {len(all_cps)}] = [\n"
        f"{body}\n];\n\n"
        "#[allow(clippy::all)]\n"
        f"pub(crate) const WIDE_UI_CP: [u32; {len(all_cps)}] = [\n"
        f"    {cp_list},\n];\n"
    )
    print(f"生成 {len(all_cps)} 个字形（{len(new_block)} 字节）")
    print("新块前 200 字符：")
    print(new_block[:200])
    return 0


def write_aui_text(all_cps, font):
    # 写 crates/aui-text/src/font_ui.rs 的两个表。
    rows = []
    for cp in all_cps:
        w = glyph_words(font, chr(cp))
        rows.append("    [" + ", ".join(f"0x{v:016X}" for v in w) + "],")
    body = chr(10).join(rows)
    cp_list = ("," + chr(10) + "    ").join(
        ", ".join(f"0x{c:04X}" for c in all_cps[i:i+10])
        for i in range(0, len(all_cps), 10))

    src = ROOT / "crates" / "aui-text" / "src" / "font_ui.rs"
    t = src.read_text(encoding="utf-8")
    lines = t.split(chr(10))
    si = next(i for i, l in enumerate(lines) if l.startswith("pub(crate) const FONT_UI:"))
    ei = next(i for i in range(si + 1, len(lines)) if lines[i].strip() == "];")
    narrow = chr(10).join(lines[:ei+1])
    block = ("#[allow(clippy::all)]" + chr(10)
        + f"pub(crate) const FONT_UI_WIDE: [[u64; 16]; {len(all_cps)}] = [" + chr(10)
        + body + chr(10) + "];" + chr(10) + chr(10)
        + "#[allow(clippy::all)]" + chr(10)
        + f"pub(crate) const WIDE_UI_CP: [u32; {len(all_cps)}] = [" + chr(10)
        + "    " + cp_list + "," + chr(10) + "];" + chr(10))
    src.write_text(narrow + chr(10) + chr(10) + block, encoding="utf-8", newline=chr(10))
    print(f"aui-text: {len(all_cps)} 项")


def load_kernel_cps():
    # 读内核侧现有码点 —— 合并时要保留它们。
    k = ROOT / "kernel" / "src" / "display" / "fbcon.rs"
    if not k.exists():
        return []
    t = k.read_text(encoding="utf-8", errors="replace")
    i = t.find("WIDE_UI_CP")
    if i < 0:
        return []
    j = t.find("];", i)
    out = []
    for tok in t[i:j].replace(",", " ").split():
        if tok.startswith("0x"):
            try:
                out.append(int(tok, 16))
            except ValueError:
                pass
    return out


def write_kernel(all_cps, font, extra):
    # 写 kernel/src/display/fbcon.rs 的两个表。
    merged = sorted(set(all_cps) | set(extra))
    rows = []
    for cp in merged:
        w = glyph_words(font, chr(cp))
        rows.append("    [" + ", ".join(f"0x{v:016X}" for v in w) + "],")
    body = chr(10).join(rows)
    cp_list = ("," + chr(10) + "    ").join(
        ", ".join(f"0x{c:04X}" for c in merged[i:i+10])
        for i in range(0, len(merged), 10))

    src = ROOT / "kernel" / "src" / "display" / "fbcon.rs"
    t = src.read_text(encoding="utf-8")
    lines = t.split(chr(10))
    si = next(i for i, l in enumerate(lines) if l.startswith("const WIDE_UI_CP:"))
    wi = next(i for i, l in enumerate(lines) if l.startswith("const FONT_UI_WIDE:"))
    ei = next(i for i in range(wi + 1, len(lines)) if lines[i].strip() == "];")
    block = (f"const WIDE_UI_CP: [u32; {len(merged)}] = [" + chr(10)
        + "    " + cp_list + "," + chr(10) + "];" + chr(10) + chr(10)
        + f"const FONT_UI_WIDE: [[u64; 16]; {len(merged)}] = [" + chr(10)
        + body + chr(10) + "];" + chr(10))
    new_lines = lines[:si] + block.split(chr(10)) + lines[ei+1:]
    src.write_text(chr(10).join(new_lines), encoding="utf-8", newline=chr(10))
    print(f"kernel: {len(merged)} 项")


def load_body_cps():
    # **ADR-568**：读正文表 `WIDE_BODY_CP` 的现有码点。
    k = ROOT / "kernel" / "src" / "display" / "fbcon.rs"
    if not k.exists():
        return []
    t = k.read_text(encoding="utf-8", errors="replace")
    i = t.find("const WIDE_BODY_CP:")
    if i < 0:
        return []
    j = t.find("];", i)
    out = []
    for tok in t[i:j].replace(",", " ").split():
        if tok.startswith("0x"):
            try:
                out.append(int(tok, 16))
            except ValueError:
                pass
    return out


def write_kernel_body(all_cps, font, extra):
    # **ADR-568**：写 `WIDE_BODY_CP` + `FONT_BODY_WIDE`（正文字号）。
    #
    # 为什么要它：ADR-567 实测发现 `put_char` 走的是
    # `ch_ink` → `WIDE_BODY_CP`（848 项），**而不是** `WIDE_UI_CP`（3788）。
    # 所以前几轮扩的是界面字号，正文一直只能显示 848 个字。
    merged = sorted(set(all_cps) | set(extra))
    rows = []
    for cp in merged:
        w = glyph_words(font, chr(cp))
        rows.append("    [" + ", ".join(f"0x{v:016X}" for v in w) + "],")
    body = chr(10).join(rows)
    cp_list = ("," + chr(10) + "    ").join(
        ", ".join(f"0x{c:04X}" for c in merged[i:i+10])
        for i in range(0, len(merged), 10))

    src = ROOT / "kernel" / "src" / "display" / "fbcon.rs"
    t = src.read_text(encoding="utf-8")
    lines = t.split(chr(10))
    si = next(i for i, l in enumerate(lines) if l.startswith("const WIDE_BODY_CP:"))
    wi = next(i for i, l in enumerate(lines) if l.startswith("const FONT_BODY_WIDE:"))
    ei = next(i for i in range(wi + 1, len(lines)) if lines[i].strip() == "];")
    block = (f"const WIDE_BODY_CP: [u32; {len(merged)}] = [" + chr(10)
        + "    " + cp_list + "," + chr(10) + "];" + chr(10) + chr(10)
        + f"const FONT_BODY_WIDE: [[u64; 16]; {len(merged)}] = [" + chr(10)
        + body + chr(10) + "];" + chr(10))
    new_lines = lines[:si] + block.split(chr(10)) + lines[ei+1:]
    src.write_text(chr(10).join(new_lines), encoding="utf-8", newline=chr(10))
    print(f"kernel body: {len(merged)} 项")


def write_hex_asset(path, all_cps, font):
    # **ADR-569**：同时写资源文件。
    #
    # 实测：`kernel/assets/*.hex` 与代码里的表**不一致**，
    # 而且**没有任何门禁或产品代码读它们** —— 它们是孤儿数据。
    # 本片让生成器同时写，再加门禁比对。
    lines = []
    for cp in all_cps:
        w = glyph_words(font, chr(cp))
        lines.append(f"{cp:04X}: " + " ".join(f"{v:016X}" for v in w))
    path.write_text(chr(10).join(lines) + chr(10), encoding="utf-8", newline=chr(10))
    print(f"asset {path.name}: {len(all_cps)} 项")


def write_ascii_asset(path, font):
    # **ADR-571**：写 ASCII 宽度（8×16）的资源文件。
    #
    # 实测：`kernel/assets/font8x16*.hex` 三个文件**不在任何生成器里**，
    # 也没有代码读它们 —— 它们是孤儿。
    # 本函数让生成器至少能写它们，门禁就能守住。
    lines = []
    for cp in range(0x20, 0x7F):
        w = glyph_words_8(font, chr(cp))
        lines.append(f"{cp:02X}: " + " ".join(f"{v:08X}" for v in w))
    path.write_text(chr(10).join(lines) + chr(10), encoding="utf-8", newline=chr(10))
    print(f"asset {path.name}: {len(lines)} 项")


def glyph_words_8(font, ch):
    # 8×16 字形，每行一个 u32，每像素 4 位 alpha。
    from PIL import Image, ImageDraw
    img = Image.new("L", (8, 16), 0)
    d = ImageDraw.Draw(img)
    bb = d.textbbox((0, 0), ch, font=font, anchor="lt")
    dy = (16 - (bb[3] - bb[1])) // 2 - bb[1]
    d.text((0, dy), ch, fill=255, font=font, anchor="lt")
    px = img.load()
    words = [0] * 16
    for y in range(16):
        row = 0
        for x in range(8):
            a = px[x, y] >> 4
            row |= (a & 0xF) << (28 - 4 * x)
        words[y] = row
    return words


if __name__ == "__main__":
    sys.exit(main())
