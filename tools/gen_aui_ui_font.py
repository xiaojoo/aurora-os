#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""ADR-804：从 Noto Sans SC 生成 AUI 桌面比例字体（14px / 4-bit / 双字重）。

生成物：
- crates/aui-text/assets/aui_ui_font.bin
  16 字节头 + 非 ASCII 码点表（u32 LE）+ Regular 字形记录 + SemiBold 字形记录。
  每条记录 131 字节：16 行 u64（LE，每像素 4-bit alpha，第 c 列在 `60 - 4*c`）
  + left(i8) + width(u8) + advance(u8)。
- crates/aui-text/src/aui_font.rs：include_bytes! 与小常量。

字体来源：Noto Sans SC Variable（OFL-1.1），权重轴 Regular=450 / SemiBold=600；
个别缺失符号（U+21BB ↻）退回 DejaVu Sans（自由许可）栅格化。
不使用系统商用字体；仓库不提交整份 TTF，只提交派生位图。

用法：
    python tools/gen_aui_ui_font.py --check
    python tools/gen_aui_ui_font.py --write
"""
import argparse
import pathlib
import struct

ROOT = pathlib.Path(__file__).resolve().parent.parent
ASSET = ROOT / "crates" / "aui-text" / "assets" / "aui_ui_font.bin"
MODULE = ROOT / "crates" / "aui-text" / "src" / "aui_font.rs"

FONT_CANDIDATES = [
    r"C:\Windows\Fonts\NotoSansSC-VF.ttf",
    r"C:\Windows\Fonts\NotoSansSC-Regular.otf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
]


def symbol_font_candidates():
    """Noto Sans SC 缺失符号（如 U+21BB ↻）的回退字体：DejaVu Sans（自由许可）。

    必须优先比例字体 DejaVuSans.ttf：等宽 DejaVuSansMono 的 ↻ 只有 8px 宽
    （14px em 下缩成一个小「U」形，箭头与圆环挤在一起），比例体为 12px 圆环，
    才与 host-ui 桌面的符号回退观感一致。Mono 仅兜底。
    """
    cands = [
        r"C:\Windows\Fonts\DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    ]
    try:
        import sysconfig
        for key in ("purelib", "platlib"):
            base = sysconfig.get_paths().get(key)
            if base:
                cands.append(
                    str(
                        pathlib.Path(base)
                        / "matplotlib"
                        / "mpl-data"
                        / "fonts"
                        / "ttf"
                        / "DejaVuSans.ttf"
                    )
                )
    except Exception:
        pass
    cands.append(r"C:\Windows\Fonts\DejaVuSansMono_0.ttf")
    return cands


# 主字体没有的码点：用回退字体栅格化（两档字重共用同一份图标字形）。
SYMBOL_OVERRIDE = {0x21BB}

PIXEL_SIZE = 14
BASELINE = 12
ORIGIN_X = 16
CANVAS_W = 48
CANVAS_H = 24
ROW_H = 16
RECORD_SIZE = 131  # 16*8 + 3
WEIGHTS = [("regular", 450), ("semibold", 600)]

# 中文标点与排版符号：旧控制台宽字表只覆盖汉字，没有中文标点。
EXTRA_SYMBOLS = [
    0x00B7,  # ·
    0x2013, 0x2014,  # – —
    0x2018, 0x2019, 0x201C, 0x201D,  # ‘ ’ “ ”
    0x2026,  # …
    0x3001, 0x3002,  # 、 。
    0x300A, 0x300B, 0x300C, 0x300D, 0x300E, 0x300F,  # 《》「」『』
    0x3010, 0x3011, 0x3014, 0x3015,  # 【】〔〕
    0xFF01, 0xFF08, 0xFF09, 0xFF0C, 0xFF0E,  # ！ （ ） ， ．
    0xFF1A, 0xFF1B, 0xFF1F, 0xFF5E,  # ：；？～
    0x00A5,  # ¥
    # 图片查看器工具栏/信息栏符号（host-ui photos-app.slint：▤ ‹ › ↻ ⓘ 与 旋转 N°）。
    0x00B0,  # °
    0x2039, 0x203A,  # ‹ ›
    0x21BB,  # ↻
    0x24D8,  # ⓘ
    0x25A4,  # ▤
]


def load_wide_cps():
    src = ROOT / "crates" / "aui-text" / "src" / "font_ui.rs"
    t = src.read_text(encoding="utf-8", errors="replace")
    i = t.find("WIDE_UI_CP")
    j = t.find("];", i)
    cps = []
    for tok in t[i:j].replace(",", " ").split():
        if tok.startswith("0x"):
            try:
                cps.append(int(tok, 16))
            except ValueError:
                pass
    if not cps or cps != sorted(set(cps)):
        raise SystemExit("WIDE_UI_CP 为空或非严格升序")
    return cps


def pick_font():
    from PIL import ImageFont
    for p in FONT_CANDIDATES:
        if pathlib.Path(p).exists():
            try:
                return ImageFont.truetype(p, PIXEL_SIZE), p
            except Exception:
                continue
    raise SystemExit("找不到可用字体（需要 Noto Sans SC）")


def pick_symbol_font():
    from PIL import ImageFont
    for p in symbol_font_candidates():
        if pathlib.Path(p).exists():
            try:
                return ImageFont.truetype(p, PIXEL_SIZE), p
            except Exception:
                continue
    raise SystemExit("找不到符号回退字体（需要 DejaVu Sans，用于 U+21BB ↻）")


def set_weight(font, weight):
    try:
        axes = font.get_variation_axes()
        if axes and axes[0].get("name") == b"Weight":
            font.set_variation_by_axes([weight])
    except Exception:
        pass


def render_record(font, ch, adv_font):
    from PIL import Image, ImageDraw
    img = Image.new("L", (CANVAS_W, CANVAS_H), 0)
    d = ImageDraw.Draw(img)
    d.text((ORIGIN_X, BASELINE), ch, font=font, fill=255, anchor="ls")
    px = img.load()
    minx, miny, maxx, maxy = CANVAS_W, CANVAS_H, -1, -1
    for y in range(CANVAS_H):
        for x in range(CANVAS_W):
            if px[x, y] > 0:
                if x < minx:
                    minx = x
                if x > maxx:
                    maxx = x
                if y < miny:
                    miny = y
                if y > maxy:
                    maxy = y
    adv = int(round(adv_font.getlength(ch)))
    if adv < 1:
        adv = 1
    if adv > 16:
        raise SystemExit(f"U+{ord(ch):04X} advance={adv} > 16")
    if maxx < 0:
        left, width = 0, 0
        rows = [0] * ROW_H
    else:
        if miny < 0 or maxy >= ROW_H:
            raise SystemExit(
                f"U+{ord(ch):04X} 垂直越界 y={miny}..{maxy}（font={PIXEL_SIZE}, baseline={BASELINE}）"
            )
        left = minx - ORIGIN_X
        width = maxx - minx + 1
        if width > 16:
            raise SystemExit(f"U+{ord(ch):04X} width={width} > 16")
        if left < -8 or left > 15:
            raise SystemExit(f"U+{ord(ch):04X} left={left} 超出约定")
        rows = []
        for y in range(ROW_H):
            word = 0
            for c in range(width):
                a = px[minx + c, y]
                a4 = min(15, (a * 15 + 127) // 255)
                word |= (a4 & 0xF) << (60 - 4 * c)
            rows.append(word)
    out = bytearray()
    for w in rows:
        out += struct.pack("<Q", w)
    out += struct.pack("<bBB", left, width, adv)
    assert len(out) == RECORD_SIZE
    return bytes(out)


def build():
    font, path = pick_font()
    extra_cps = sorted(set(load_wide_cps()) | set(EXTRA_SYMBOLS))
    glyphs = list(range(0x20, 0x7F)) + extra_cps
    sym_font = None
    sym_path = ""
    if any(cp in SYMBOL_OVERRIDE for cp in glyphs):
        sym_font, sym_path = pick_symbol_font()

    # 字距两档一致（weight 450 为度量源），布局宽度不会因字重抖动。
    adv_font = pick_font()[0]
    set_weight(adv_font, WEIGHTS[0][1])

    weight_blobs = []
    for _, weight in WEIGHTS:
        set_weight(font, weight)
        blob = bytearray()
        for cp in glyphs:
            if cp in SYMBOL_OVERRIDE:
                # 回退字体无字重轴：两档用同一份栅格化结果。
                blob += render_record(sym_font, chr(cp), sym_font)
            else:
                blob += render_record(font, chr(cp), adv_font)
        weight_blobs.append(bytes(blob))

    header = struct.pack(
        "<4sBBBBII", b"AUIF", 1, PIXEL_SIZE, ROW_H, len(WEIGHTS), len(glyphs), RECORD_SIZE
    )
    cp_bytes = b"".join(struct.pack("<I", cp) for cp in extra_cps)
    data = header + cp_bytes + b"".join(weight_blobs)
    return data, path, sym_path, len(glyphs), len(extra_cps)


def write_module(glyph_count, cp_count):
    reg_off = 16 + cp_count * 4
    semi_off = reg_off + glyph_count * RECORD_SIZE
    src = f"""//! **ADR-804**：AUI 桌面比例字体资源（生成物，勿手改）。
//!
//! 生成器：`tools/gen_aui_ui_font.py --write`（Noto Sans SC OFL-1.1；↻ 回退 DejaVu Sans）。
//! 二进制布局：16 字节头 + 非 ASCII 码点表 `CP_COUNT × u32`
//! + Regular / SemiBold 各 `GLYPH_COUNT × 131` 字节记录。

pub(crate) const FONT_BYTES: &[u8] = include_bytes!("../assets/aui_ui_font.bin");

pub(crate) const ASCII_COUNT: usize = 95;
pub(crate) const CP_COUNT: usize = {cp_count};
pub(crate) const GLYPH_COUNT: usize = {glyph_count};
pub(crate) const RECORD_SIZE: usize = {RECORD_SIZE};
pub(crate) const CP_OFFSET: usize = 16;
pub(crate) const WEIGHT_OFFSETS: [usize; 2] = [{reg_off}, {semi_off}];
"""
    MODULE.write_text(src, encoding="utf-8", newline="\n")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--write", action="store_true")
    a = ap.parse_args()
    data, path, sym_path, glyph_count, cp_count = build()
    print(f"字体: {path}")
    if sym_path:
        print(f"符号回退: {sym_path}（U+21BB）")
    print(f"字形: {glyph_count}（ASCII 95 + 非 ASCII {cp_count}），{len(data)} 字节")
    if a.check:
        old = ASSET.read_bytes() if ASSET.exists() else b""
        if old != data:
            print("资产不一致：需要 --write")
            return 1
        print("资产一致")
        return 0
    if not a.write:
        print("用 --write 才会写文件。")
        return 0
    ASSET.parent.mkdir(parents=True, exist_ok=True)
    ASSET.write_bytes(data)
    write_module(glyph_count, cp_count)
    print("已写入资产与 Rust 模块。")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())