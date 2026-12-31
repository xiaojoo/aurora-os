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
个别缺失符号退回 DejaVu Sans（自由许可）栅格化，见 SYMBOL_OVERRIDE。
不使用系统商用字体；仓库不提交整份 TTF，只提交派生位图。

用法：
    python tools/gen_aui_ui_font.py --check-coverage  # 核对现有资产，无需本机字体和 Pillow
    python tools/gen_aui_ui_font.py --check
    python tools/gen_aui_ui_font.py --write
"""
import argparse
import pathlib
import re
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
SYMBOL_OVERRIDE = set(map(ord, "↻▸▾☐☑✗"))

PIXEL_SIZE = 14
BASELINE = 12
ORIGIN_X = 16
CANVAS_W = 48
CANVAS_H = 24
ROW_H = 16
RECORD_SIZE = 131  # 16*8 + 3
WEIGHTS = [("regular", 450), ("semibold", 600)]

# 桌面和内置应用的静态文案。直接取 Rust 字面量，避免维护另一份菜单/错误消息清单。
UI_CRATES = ("desktop", "editor", "shell", "widgets", "store", "calendar", "qalc", "music", "security")
LITERALS = re.compile(
    r'//[^\n]*|/\*.*?\*/'                         # 注释
    r'|\br(?P<hash>#{0,255})"(?P<raw>.*?)"(?P=hash)'
    r'|"(?P<string>(?:[^"\\]|\\.)*)"'
    r"|'(?P<char>[^'\\\n]|\\(?:u\{[\da-fA-F_]+\}|x..|.))'",
    re.DOTALL,
)


def ui_chars():
    """每个可见码点保留首个来源。标题所在的 desktop/lib.rs 优先。"""
    chars = {}
    for name in UI_CRATES:
        root = ROOT / "crates" / f"aui-{name}" / "src"
        files = sorted(root.rglob("*.rs"), key=lambda p: (p.name != "lib.rs", p))
        for path in files:
            if any(part.startswith("tests") for part in path.relative_to(root).parts):
                continue
            source = path.read_text(encoding="utf-8")
            # 仓库内联测试约定为顶层 mod tests；保留换行以定位后面的文案。
            source = re.sub(r"(?ms)^#\[cfg\(test\)\]\s*mod tests\s*\{.*?^}",
                            lambda m: "\n" * m[0].count("\n"), source)
            for match in LITERALS.finditer(source):
                if not match.lastgroup:
                    continue
                label = match[match.lastgroup]
                if match.lastgroup != "raw":
                    label = re.sub(r"\\u\{([\da-fA-F_]+)\}|\\.",
                                   lambda m: chr(int(m[1], 16)) if m[1] else " ", label)
                for index, ch in enumerate(label):
                    if not ch.isprintable() or ch.isspace() or ord(ch) in chars:
                        continue
                    line = source.count("\n", 0, match.start()) + 1
                    chars[ord(ch)] = f"{path.relative_to(ROOT).as_posix()}:{line} {label!r}[{index}]"
    return chars


def check_coverage(data, chars):
    """逐字重检查实际位图，不允许用运行时替代框充当静态文案。"""
    magic, version, size, rows, weights, count, stride = struct.unpack_from("<4sBBBBII", data)
    offset = 16 + (count - 95) * 4
    if ((magic, version, size, rows, weights, stride) != (b"AUIF", 1, PIXEL_SIZE, ROW_H, 2, RECORD_SIZE)
            or count < 95 or len(data) != offset + weights * count * stride):
        raise SystemExit("AUI 字库头或长度不符")
    cps = list(range(32, 127)) + list(struct.unpack_from(f"<{count - 95}I", data, 16))
    if cps != sorted(set(cps)):
        raise SystemExit("AUI 字库码点非严格升序")
    lookup = {cp: i for i, cp in enumerate(cps)}
    missing = []
    for cp, origin in chars.items():
        for w, (name, _) in enumerate(WEIGHTS):
            if cp in lookup:
                start = offset + (w * count + lookup[cp]) * stride
                *bitmap, _, width, advance = struct.unpack_from("<16QbBB", data, start)
                if 0 < width <= 16 and 0 < advance <= 16 and any(x >> (64 - 4 * width) for x in bitmap):
                    continue
            missing.append(f"{origin} {chr(cp)} U+{cp:04X} {name}")
    if missing:
        raise SystemExit("AUI 缺字或空字形：\n" + "\n".join(missing))
    print(f"静态文案覆盖 {len(chars)} 个可见码点 × {weights} 字重")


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


def build(chars):
    font, path = pick_font()
    extra_cps = sorted(set(load_wide_cps()) | set(EXTRA_SYMBOLS) | {cp for cp in chars if cp >= 128})
    glyphs = list(range(0x20, 0x7F)) + extra_cps
    sym_font = None
    sym_path = ""
    if any(cp in SYMBOL_OVERRIDE for cp in glyphs):
        sym_font, sym_path = pick_symbol_font()

    # 字距两档一致（weight 450 为度量源），布局宽度不会因字重抖动。
    adv_font = pick_font()[0]
    set_weight(adv_font, WEIGHTS[0][1])

    weight_blobs = []
    for name, weight in WEIGHTS:
        set_weight(font, weight)
        # 缺字时 FreeType 可返回带墨迹的 .notdef。用未分配的非字符作同字体对照。
        missing = render_record(font, "\U0010FFFF", adv_font)
        symbol_missing = render_record(sym_font, "\U0010FFFF", sym_font) if sym_font else None
        blob = bytearray()
        for cp in glyphs:
            if cp in SYMBOL_OVERRIDE:
                # 回退字体无字重轴：两档用同一份栅格化结果。
                record = render_record(sym_font, chr(cp), sym_font)
                placeholder = symbol_missing
            else:
                record = render_record(font, chr(cp), adv_font)
                placeholder = missing
            if record[:128] == placeholder[:128]:
                raise SystemExit(f"字体缺字：{chars.get(cp, '')} {chr(cp)} U+{cp:04X} {name}")
            blob += record
        weight_blobs.append(bytes(blob))

    header = struct.pack(
        "<4sBBBBII", b"AUIF", 1, PIXEL_SIZE, ROW_H, len(WEIGHTS), len(glyphs), RECORD_SIZE
    )
    cp_bytes = b"".join(struct.pack("<I", cp) for cp in extra_cps)
    data = header + cp_bytes + b"".join(weight_blobs)
    check_coverage(data, chars)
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
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--check-coverage", action="store_true")
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    a = ap.parse_args()
    chars = ui_chars()
    if a.check_coverage or a.check:
        check_coverage(ASSET.read_bytes(), chars)
    if a.check_coverage:
        return 0
    data, path, sym_path, glyph_count, cp_count = build(chars)
    print(f"字体: {path}")
    if sym_path:
        # Windows 默认 GBK 控制台无法编码部分符号（例如 ↻）。输出码点
        # 仍然保留可复核的信息，并让 `--check` 在不同终端编码下都可用。
        cps = ", ".join(f"U+{cp:04X}" for cp in sorted(SYMBOL_OVERRIDE))
        print(f"符号回退: {sym_path}（{cps}）")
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
