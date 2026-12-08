//! **ADR-468**：AuroraUI 文本 —— **字形与排版**（AUI §7.6）。
//!
//! ## 字形不是本 crate 造的
//!
//! 字形就在 `kernel/src/display/fbcon.rs`（三套位图）与 `kernel/assets/font*.hex` 里。
//! 本 crate 把**已有字形**接成 AUI 的形状，并补上文档要求的**换行与度量**。
//!
//! ## 为什么这一片可以独立验收
//!
//! 字形与排版是**纯函数**：给定文本与字体，宽度与行列都可算。
//! **不需要像素，不需要窗口**。

#![cfg_attr(not(test), no_std)]

use aui_core::Px;

mod font_ascii;

/// 一个字形。
///
/// `rows` 是**每行一个位掩码**，最高位在左。
/// `width` 是字形宽度（不是进位宽）。
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    /// 每行一个位掩码。
    pub rows: &'static [u32],
    /// 字形宽度（像素）。
    pub width: u8,
    /// 每个字形占几个字元（1 = 半角，2 = 全角）。
    pub cells: u8,
}

/// 字体度量（AUI §7.6：「字体度量表常量化，布局阶段可算」）。
///
/// **常量化是刻意的**：宿主端的行高不可靠（slint 与实际渲染不一致），
/// 而布局必须在**没有字形实例**的情况下也能算出高度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metrics {
    /// 半角字符进位宽（像素）。
    pub advance: Px,
    /// 行高（像素）。
    pub line_h: Px,
    /// 字形高（像素）。
    pub glyph_h: u8,
}

impl Metrics {
    /// 与 `fbcon` 对齐：`CELL_W = 8`，`CELL_H = 19`。
    pub const DEFAULT: Metrics = Metrics { advance: Px(8), line_h: Px(19), glyph_h: 32 };

    /// 全角字符进位宽。
    pub const fn wide_advance(&self) -> Px {
        Px(self.advance.0 * 2)
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// ASCII 字形表（可显示 ASCII 0x20..=0x7E，共 95 个）。
pub const ASCII_FIRST: u8 = 0x20;
/// ASCII 最后一个可显示字符。
pub const ASCII_LAST: u8 = 0x7E;

/// 取一个 ASCII 字符的字形；超出可显示范围返回 `None`。
/// 取一个 ASCII 字符的**原始字形行**（`u16` 位掩码，32 行）。
///
/// ## 为什么返回 `u16` 而不是 `Glyph`
///
/// 字形数据是 `[[u16; 32]; 95]`。要变成 `&[u32]` 要么在运行时分配
///（`no_std` 不行），要么再生成一份 `u32` 常量表（又一份重复数据，
/// 而且两份会漂）。**所以返回原始行，由渲染方自己看位。**
pub fn ascii_rows(c: char) -> Option<&'static [u16; 32]> {
    let b = c as u32;
    if b < ASCII_FIRST as u32 || b > ASCII_LAST as u32 {
        return None;
    }
    let idx = (b - ASCII_FIRST as u32) as usize;
    font_ascii::FONT_ASCII.get(idx)
}

/// 按字符取它占几个半角字宽（AUI §7.6「CJK 全角」）。
///
/// ## 判据要的东西
///
/// **T2**：CJK 字符宽度 = 2 x ASCII 字宽。本函数是那条判据的唯一来源。
pub fn cells_of(c: char) -> u8 {
    let b = c as u32;
    // ASCII 与 Latin-1 补充都是半角
    if b < 0x1100 {
        return 1;
    }
    // **全角区**：中日韩、全角标点、CJK 符号与广播区
    // 这三段是主流实现（wcwidth）的共同子集；本片不做完整 wcwidth。
    if (0x1100..=0x115F).contains(&b) ||
        (0x2E80..=0xA4CF).contains(&b) ||
        (0xAC00..=0xD7A3).contains(&b) ||
        (0xF900..=0xFAFF).contains(&b) ||
        (0xFE30..=0xFE4F).contains(&b) ||
        (0xFF00..=0xFF60).contains(&b) ||
        (0xFFE0..=0xFFE6).contains(&b) ||
        (0x20000..=0x3FFFD).contains(&b)
    {
        return 2;
    }
    1
}

/// 文本度量（AUI §7.6：布局阶段可算）。
///
/// 返回 `(宽, 高)`。宽是**最长那一行**的宽，高是**行数 x line_h**。
pub fn measure(text: &str, m: Metrics) -> (Px, Px) {
    let mut max_cells = 0u32;
    let mut cur = 0u32;
    let mut lines = 1u32;
    for c in text.chars() {
        if c == '\n' {
            if cur > max_cells {
                max_cells = cur;
            }
            cur = 0;
            lines += 1;
        } else {
            cur += cells_of(c) as u32;
        }
    }
    if cur > max_cells {
        max_cells = cur;
    }
    let w = Px((max_cells * m.advance.0 as u32).min(u16::MAX as u32) as u16);
    let h = Px((lines * m.line_h.0 as u32).min(u16::MAX as u32) as u16);
    (w, h)
}

/// 一行的宽度（不含 `\n`）。
pub fn line_width(line: &str, m: Metrics) -> Px {
    let mut cells = 0u32;
    for c in line.chars() {
        if c == '\n' {
            break;
        }
        cells += cells_of(c) as u32;
    }
    Px((cells * m.advance.0 as u32).min(u16::MAX as u32) as u16)
}

/// 换行结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct WrapResult {
    /// 行数。
    pub lines: usize,
    /// 是否发生了**强制断字**（单词超过 `max_w`）。
    pub hard_broken: bool,
}

/// 换行（AUI §7.6 的规则）。
///
/// ## 三条规则
///
/// | 类型 | 规则 |
/// |---|---|
/// | `\n` | **硬换行**，不受宽度影响 |
/// | CJK（全角）| **任意字间可断** |
/// | 西文 | **按空格断**；单词超长时强制断 |
///
/// ## 它不返回切片
///
/// **因为切片要分配（`no_std` 下不能轻易做），**
/// 而判据要的是「行数对不对、有没有超宽」。
/// 需要切片的调用方可以用 [`for_each_line`] 逐行取。
pub fn wrap(text: &str, m: Metrics, max_w: Px) -> WrapResult {
    let mut res = WrapResult::default();
    let mut cur_cells = 0u32;
    let max_cells = (max_w.0 / m.advance.0.max(1)) as u32;
    let mut in_word = false;
    let mut word_cells = 0u32;

    // 空宽度：每个字符都放不下 ⇒ 不断行也没意义
    if max_cells == 0 {
        return res;
    }

    res.lines = 1;
    for c in text.chars() {
        if c == '\n' {
            res.lines += 1;
            cur_cells = 0;
            in_word = false;
            word_cells = 0;
            continue;
        }
        let w = cells_of(c) as u32;
        let cjk = cells_of(c) == 2;

        if cjk {
            // **全角字符任意可断**：它自己就是一个完整单元
            if cur_cells + w > max_cells && cur_cells > 0 {
                res.lines += 1;
                cur_cells = 0;
            }
            cur_cells += w;
            in_word = false;
            word_cells = 0;
            continue;
        }

        if c == ' ' {
            // 西文的断点
            in_word = false;
            word_cells = 0;
            if cur_cells + w > max_cells {
                res.lines += 1;
                cur_cells = 0;
                // 行首不放空格
                continue;
            }
            cur_cells += w;
            continue;
        }

        // 西文字符
        if !in_word {
            in_word = true;
            word_cells = 0;
        }
        word_cells += w;

        if cur_cells + word_cells > max_cells {
            if word_cells > max_cells {
                // **单词超过一行** ⇒ 强制断
                res.hard_broken = true;
                res.lines += 1;
                cur_cells = w;
                word_cells = w;
            } else {
                // 整个词挪到下一行
                res.lines += 1;
                cur_cells = word_cells;
            }
        } else {
            cur_cells += w;
        }
    }
    res
}

/// 逐行遍历（给需要切片的调用方）。
///
/// 回调参数：`(行的字节起点, 行的字节长度, 行宽)`。
pub fn for_each_line<F: FnMut(usize, usize, Px)>(text: &str, m: Metrics, max_w: Px, mut f: F) -> usize {
    let bytes = text.as_bytes();
    let max_cells = (max_w.0 / m.advance.0.max(1)) as u32;
    let mut start = 0usize;
    let mut cur = 0u32;
    let mut n = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = text[i..].chars().next().unwrap();
        let cw = ch.len_utf8();
        if ch == '\n' {
            f(start, i - start, Px((cur * m.advance.0 as u32).min(u16::MAX as u32) as u16));
            n += 1;
            i += cw;
            start = i;
            cur = 0;
            continue;
        }
        let w = cells_of(ch) as u32;
        if cur + w > max_cells && cur > 0 {
            f(start, i - start, Px((cur * m.advance.0 as u32).min(u16::MAX as u32) as u16));
            n += 1;
            start = i;
            cur = 0;
        }
        cur += w;
        i += cw;
    }
    if start < bytes.len() || n == 0 {
        f(start, bytes.len() - start, Px((cur * m.advance.0 as u32).min(u16::MAX as u32) as u16));
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: Metrics = Metrics::DEFAULT;

    // ---- T1（承重）：measure 宽度 = 字符数 x 字宽

    #[test]
    fn t1_measure_width_is_cells_times_advance() {
        let (w, h) = measure("abcd", M);
        assert_eq!(w, Px(32), "4 个半角字符 x 8px");
        assert_eq!(h, Px(19), "一行");
    }

    #[test]
    fn t1b_measure_empty_is_zero_width_one_line() {
        let (w, h) = measure("", M);
        assert_eq!(w, Px(0));
        assert_eq!(h, Px(19), "空串仍然占一行");
    }

    #[test]
    fn t1c_measure_takes_longest_line() {
        let (w, _) = measure("ab\nabcdef\nabc", M);
        assert_eq!(w, Px(48), "最长行是 6 个字符");
    }

    #[test]
    fn t1d_measure_counts_newlines() {
        let (_, h) = measure("a\nb\nc", M);
        assert_eq!(h, Px(57), "3 行 x 19");
    }

    // ---- T2（承重）：CJK 宽度 = 2 x ASCII

    #[test]
    fn t2_cjk_is_double_width() {
        assert_eq!(cells_of('a'), 1);
        assert_eq!(cells_of(' '), 1);
        assert_eq!(cells_of('中'), 2, "**T2：CJK 必须是 2**");
        assert_eq!(cells_of('日'), 2);
        assert_eq!(cells_of('韩'), 2);
        assert_eq!(cells_of('。'), 2, "全角标点也是 2");
    }

    #[test]
    fn t2b_cjk_measure_is_double() {
        // **两个 CJK 字 = 四个 ASCII 字的宽**
        let (w_ascii2, _) = measure("ab", M);
        let (w_ascii4, _) = measure("abcd", M);
        let (w_cjk2, _) = measure("中文", M);
        assert_eq!(w_ascii2, Px(16), "两个 ASCII = 16px");
        assert_eq!(w_ascii4, Px(32), "四个 ASCII = 32px");
        assert_eq!(w_cjk2, Px(32), "**T2：两个 CJK = 32px**");
        assert_eq!(w_cjk2, w_ascii4, "两个 CJK 等于四个 ASCII");
        assert_ne!(w_cjk2, w_ascii2, "两个 CJK 不等于两个 ASCII");
    }

    #[test]
    fn t2c_halfwidth_katakana_is_narrow() {
        // U+FF61..U+FF9F 是半角片假名；本片把 FF00..=FF60 归全角，
        // 所以 FF61 不在全角区 ⇒ 半角。**这是有意的边界**。
        assert_eq!(cells_of('\u{FF61}'), 1);
        assert_eq!(cells_of('\u{FF01}'), 2, "全角感叹号在 FF00..=FF60");
    }

    // ---- T3：不超宽时不断行

    #[test]
    fn t3_no_wrap_when_fits() {
        let r = wrap("abcd", M, Px(100));
        assert_eq!(r.lines, 1, "T3：放得下就不能断");
        assert!(!r.hard_broken);
    }

    #[test]
    fn t3b_wraps_at_space() {
        // "aaa bbb" 宽 7 字符 = 56px；limit 40px = 5 字符
        let r = wrap("aaa bbb", M, Px(40));
        assert_eq!(r.lines, 2, "在空格处换行");
    }

    #[test]
    fn t3c_cjk_wraps_anywhere() {
        // 三个 CJK = 6 cells = 48px；limit 32px = 4 cells = 2 个 CJK
        let r = wrap("中文字", M, Px(32));
        assert_eq!(r.lines, 2, "CJK 可任意字间断");
    }

    // ---- T4（承重）：任何行都不超出 max_w

    #[test]
    fn t4_no_line_exceeds_max_width() {
        let text = "the quick brown fox jumps over the lazy dog 中文测试";
        let max = Px(80);
        let mut over = false;
        for_each_line(text, M, max, |_, _, w| {
            if w.0 > max.0 {
                over = true;
            }
        });
        assert!(!over, "**T4：任何行都不能超出 max_w**");
    }

    #[test]
    fn t4b_long_word_is_hard_broken() {
        // 一个 20 字符的单词，max 8 字符
        let r = wrap("abcdefghijklmnopqrst", M, Px(64));
        assert!(r.hard_broken, "T4b：超长单词必须强制断");
        assert!(r.lines >= 2);
    }

    #[test]
    fn t4c_for_each_line_respects_limits() {
        let n = for_each_line("abcdefghij", M, Px(24), |_, len, w| {
            assert!(w.0 <= 24, "每行都要在限内，实际={}", w.0);
            assert!(len > 0, "不能有空行");
        });
        assert_eq!(n, 4, "10 字符 / 3 字符一行 ≈ 4 行");
    }

    // ---- T5：\n 硬换行不受宽度影响

    #[test]
    fn t5_newline_is_hard_break() {
        let r = wrap("a\nb", M, Px(1000));
        assert_eq!(r.lines, 2, "T5：\n 必须换行，不管宽度");
    }

    #[test]
    fn t5b_many_newlines() {
        let r = wrap("a\nb\nc\nd", M, Px(1000));
        assert_eq!(r.lines, 4);
    }

    #[test]
    fn t5c_newline_does_not_get_merged() {
        // 一个很短的字符串也不能把 \n 合并掉
        let n = for_each_line("a\nb", M, Px(1000), |_, len, _| {
            assert!(len > 0, "每行都有内容");
        });
        assert_eq!(n, 2);
    }

    // ---- 字形数据

    #[test]
    fn ascii_rows_covers_printable_range() {
        for b in 0x20u8..=0x7E {
            let c = b as char;
            assert!(ascii_rows(c).is_some(), "字符 {c:?} 必须有字形");
        }
        assert!(ascii_rows('\u{1}').is_none(), "不可显示字符没有字形");
        assert!(ascii_rows('中').is_none(), "CJK 不在 ASCII 表里");
    }

    #[test]
    fn ascii_space_is_blank() {
        let rows = ascii_rows(' ').unwrap();
        assert!(rows.iter().all(|&r| r == 0), "空格必须全空");
    }

    #[test]
    fn ascii_exclamation_is_not_blank() {
        let rows = ascii_rows('!').unwrap();
        assert!(rows.iter().any(|&r| r != 0), "'!' 必须有墨");
    }

    // ---- 度量

    #[test]
    fn metrics_wide_advance_is_double() {
        assert_eq!(M.wide_advance(), Px(16));
    }

    #[test]
    fn line_width_ignores_newline() {
        assert_eq!(line_width("abc", M), Px(24));
        assert_eq!(line_width("abc\ndef", M), Px(24), "只算第一行");
    }

    #[test]
    fn zero_width_does_not_panic() {
        let r = wrap("abc", M, Px(0));
        assert_eq!(r.lines, 0, "宽度为 0 时不做任何事");
    }
}
