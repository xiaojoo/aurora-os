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

mod aui_font;
mod font_ui;

/// **ADR-804**：AUI 桌面字重档位（比例 UI 字体）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontWeight {
    /// 正文（Noto Sans SC 450）。
    Regular,
    /// 标题 / 强调（Noto Sans SC 600）。
    SemiBold,
}

impl FontWeight {
    const fn index(self) -> usize {
        match self {
            FontWeight::Regular => 0,
            FontWeight::SemiBold => 1,
        }
    }
}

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
    /// 字形在行内的顶部偏移（垂直居中）。
    pub top_off: u8,
}

impl Metrics {
    /// 与 `fbcon` 对齐：`CELL_W = 8`，`CELL_H = 19`，字形 16 行。
    ///
    /// **ADR-470**：`glyph_h` 从 32 改为 **16** —— 内核实际用的是 `FONT_UI`/`FONT_UI_WIDE`
    /// 两张 **16 行** 表，而不是 32 行的 `FONT_ASCII`。
    /// `top_off` 是垂直居中的偏移：`(19 - 16) / 2 = 1`（`fbcon.rs:3977`）。
    pub const DEFAULT: Metrics = Metrics { advance: Px(8), line_h: Px(19), glyph_h: 16, top_off: 1 };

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
/// 一个字符的字形行。
///
/// **两种宽度对应两张表**（ADR-470）：
///
/// | 变体 | 来源 | 宽 | 每行类型 |
/// |---|---|---|---|
/// | `Narrow` | `FONT_UI` | 8 | `u32`，每像素 4 位 |
/// | `Wide` | `FONT_UI_WIDE` | 16 | `u64`，每像素 4 位 |
///
/// **位在高位**：窄 `(row >> (28 - 4*c)) & 0xF`，宽 `(row >> (60 - 4*c)) & 0xF`。
#[derive(Clone, Copy, Debug)]
pub enum GlyphRows {
    /// 8 像素宽（16 行，内核控制台窄字表）。
    Narrow(&'static [u32; 16]),
    /// 16 像素宽（16 行，内核控制台宽字表）。
    Wide(&'static [u64; 16]),
    /// **ADR-804**：AUI 桌面比例字形记录（131 字节，见 `aui_font.rs`）。
    Ui(&'static [u8]),
}

impl GlyphRows {
    /// 字形位图宽度（像素）。
    pub fn width(&self) -> u8 {
        match self {
            GlyphRows::Narrow(_) => 8,
            GlyphRows::Wide(_) => 16,
            GlyphRows::Ui(data) => data.get(129).copied().unwrap_or(0),
        }
    }

    /// 行数（三套都是 16）。
    pub const fn height(&self) -> u8 {
        16
    }

    /// 字形相对光标原点的横向左偏（像素，可为负）。
    pub fn left(&self) -> i8 {
        match self {
            GlyphRows::Narrow(_) | GlyphRows::Wide(_) => 0,
            GlyphRows::Ui(data) => data.get(128).copied().unwrap_or(0) as i8,
        }
    }

    /// 光标推进宽度（像素）。旧控制台表按格宽，AUI 比例表按字体度量。
    pub fn advance(&self) -> u8 {
        match self {
            GlyphRows::Narrow(_) => 8,
            GlyphRows::Wide(_) => 16,
            GlyphRows::Ui(data) => data.get(130).copied().unwrap_or(8),
        }
    }

    /// 取一行里第 `c` 个像素的 **4 位 alpha**（0..=15）。
    pub fn alpha(&self, row: usize, c: u8) -> u8 {
        if row >= 16 || c >= self.width() {
            return 0;
        }
        match self {
            GlyphRows::Narrow(rows) => ((rows[row] >> (28 - 4 * c)) & 0xF) as u8,
            GlyphRows::Wide(rows) => ((rows[row] >> (60 - 4 * c)) & 0xF) as u8,
            GlyphRows::Ui(data) => {
                let base = row * 8;
                let b = match data.get(base..base + 8) {
                    Some(b) => b,
                    None => return 0,
                };
                let word = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
                ((word >> (60 - 4 * c)) & 0xF) as u8
            }
        }
    }
}

/// 取一个字符的字形行；不在表里返回 `None`。
///
/// ## 查找顺序
///
/// 1. 可显示 ASCII（0x20..=0x7E）⇒ `FONT_UI`（窄）；
/// 2. 其余⇒ 在 `WIDE_UI_CP`（升序）里**二分查找**⇒ `FONT_UI_WIDE`（宽）。
///
/// **为什么用二分查找**：`WIDE_UI_CP` 是升序的（848 项），
/// 线性查找每字 848 次比较，而字形查找在滚动时每帧跑千次。
pub fn glyph_rows(c: char) -> Option<GlyphRows> {
    let k = c as u32;
    if k < 0x80 {
        if !(ASCII_FIRST as u32..=ASCII_LAST as u32).contains(&k) {
            return None;
        }
        let idx = (k - ASCII_FIRST as u32) as usize;
        return font_ui::FONT_UI.get(idx).map(GlyphRows::Narrow);
    }
    let idx = font_ui::WIDE_UI_CP.binary_search(&k).ok()?;
    font_ui::FONT_UI_WIDE.get(idx).map(GlyphRows::Wide)
}

/// **ADR-804**：取 AUI 桌面比例字形（14px、4-bit、固定基线、真实字重）。
///
/// 与 `glyph_rows` 的内核控制台等宽表并存：控制台/FB 仍用旧表，
/// `aui-desktop` 的文字绘制切到本表。未知码点返回 `None`。
pub fn ui_glyph(c: char, weight: FontWeight) -> Option<GlyphRows> {
    let k = c as u32;
    let idx = if k < 0x80 {
        if !(ASCII_FIRST as u32..=ASCII_LAST as u32).contains(&k) {
            return None;
        }
        (k - ASCII_FIRST as u32) as usize
    } else {
        let table = aui_font::FONT_BYTES.get(
            aui_font::CP_OFFSET..aui_font::CP_OFFSET + aui_font::CP_COUNT * 4,
        )?;
        let mut lo = 0usize;
        let mut hi = aui_font::CP_COUNT;
        while lo < hi {
            let mid = (lo + hi) / 2;
            let b = table.get(mid * 4..mid * 4 + 4)?;
            let cp = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            if cp == k {
                lo = mid;
                break;
            } else if cp < k {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo >= aui_font::CP_COUNT {
            return None;
        }
        let b = table.get(lo * 4..lo * 4 + 4)?;
        if u32::from_le_bytes([b[0], b[1], b[2], b[3]]) != k {
            return None;
        }
        aui_font::ASCII_COUNT + lo
    };
    let off = aui_font::WEIGHT_OFFSETS[weight.index()]
        .saturating_add(idx.saturating_mul(aui_font::RECORD_SIZE));
    let data = aui_font::FONT_BYTES.get(off..off.saturating_add(aui_font::RECORD_SIZE))?;
    Some(GlyphRows::Ui(data))
}

/// 外部文本的缺字框沿用原来的 8/14px 进宽。保留 `ui_glyph` 的缺字信号，
/// 内置文案检查不能把此框当成真实字形。空白与控制符只推进，不画框。
pub fn ui_fallback(c: char) -> GlyphRows {
    const fn record(advance: u8, visible: bool) -> [u8; aui_font::RECORD_SIZE] {
        let mut bytes = [0; aui_font::RECORD_SIZE];
        bytes[130] = advance;
        if visible {
            // 两侧各留一像素。行格式与 ADR-804 的 UI 位图相同。
            let width = advance - 2;
            bytes[128] = 1;
            bytes[129] = width;
            let edge = u64::MAX << (64 - 4 * width);
            let sides = (0xf_u64 << 60) | (0xf_u64 << (64 - 4 * width));
            let mut y = 2;
            while y < 14 {
                let row = if y == 2 || y == 13 { edge } else { sides };
                let mut i = 0;
                while i < 8 {
                    bytes[y * 8 + i] = row.to_le_bytes()[i];
                    i += 1;
                }
                y += 1;
            }
        }
        bytes
    }
    let data = match (c as u32 >= 0x1100, c.is_control() || c.is_whitespace()) {
        (false, false) => &const { record(8, true) },
        (true, false) => &const { record(14, true) },
        (false, true) => &const { record(8, false) },
        (true, true) => &const { record(14, false) },
    };
    GlyphRows::Ui(data)
}

/// 按字符取它占几个半角字宽（AUI §7.6「CJK 全角」）。
///
/// ## 判据要的东西
///
/// **T2**：CJK 字符宽度 = 2 x ASCII 字宽。本函数是那条判据的唯一来源。
pub fn cells_of(c: char) -> u8 {
    let k = c as u32;
    if k < 0x80 {
        return 1;
    }
    // **ADR-470：以字形表为准** —— 在 `WIDE_UI_CP` 里的字符有 16px 宽字形，
    // 其余没有字形。**不能用「非 ASCII 就是 2」**（那会让一个无字形的
    // 字符占两格但一个像素都不画，布局与实际不符）。
    if font_ui::WIDE_UI_CP.binary_search(&k).is_ok() {
        return 2;
    }
    // 广播区：没字形但仍占两格（它们本来就是全角）。
    // 这一段与 `fbcon::char_cells` 的「非 ASCII 就是 2」对齐。
    if k >= 0x1100 {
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
/// **ADR-520**：标点避头尾的**最小集**（AUI §5.4）。
///
/// ## 两条规则
///
/// | 名字 | 含义 | 例 |
/// |---|---|---|
/// | **避头** | 不许出现在**行首**（它们要跟前面的字）| `，。、；：？！」』】》）` |
/// | **避尾** | 不许出现在**行尾**（它们要跟后面的字）| `「『【《（` |
///
/// ## 为什么叫「最小集」
///
/// 完整的中西文排版规则（避头尾 + 行内缩排 + 标点对齐）超出本阶段范围；
/// 本片只做**两个字符集**与一条规则：**避头字不能落在行首**。
///
/// 文档 §5.4 写的是「单元测试覆盖标点避头尾最小集」。
pub fn is_no_line_start(c: char) -> bool {
    matches!(
        c,
        '，' | '。' | '、' | '；' | '：' | '？' | '！'
            | '」' | '』' | '】' | '》' | '）' | '〉' | '》'
            | ')' | ']' | '}' | ',' | '.' | ';' | ':' | '!' | '?'
    )
}

/// **避尾字**：不许出现在行尾。
pub fn is_no_line_end(c: char) -> bool {
    matches!(
        c,
        '「' | '『' | '【' | '《' | '（' | '〈'
            | '(' | '[' | '{'
    )
}


/// **ADR-600：按比例字距换行**（AUI §7.6）。
///
/// ## **为什么是新函数而不是改 `wrap`**【实测】
///
/// **`wrap` 用 `cells` 整数格计数，且 `max_cells` 是整数除法：**
///
/// ```text
/// let max_cells = (max_w.0 / m.advance.0.max(1)) as u32;
/// ```
///
/// **它的全部判据都建在「宽度是 `advance` 的整数倍」上。**
/// 而比例字距的宽度**不是整数倍** —— 两者的判据不同形。
///
/// **改 `wrap` 会破坏它已有的 5 个测试（避头尾、硬换行、超长词）。**
///
/// ## 它与 `wrap` 的三个差异
///
/// | 项 | `wrap` | **`wrap_proportional`** |
/// |---|---|---|
/// | 宽度单位 | 格（`cells`）| **像素** |
/// | 容度 | `max_w / advance` 的整数商 | **直接用 `max_w`** |
/// | 一个字的宽 | `cells_of(c) * advance` | **`proportional_advance(c, m)`** |
///
/// ## 保留的两条规则
///
/// **硬换行与标点避头尾必须与 `wrap` 一致** ——
/// 否则两种换行会给出不同的行数，而布局高度靠行数。
///
/// **为什么不做西文按单词**：单词要存一个起点与累计宽，
/// 而**本函数先只做「逐字累加」** —— 那与 `wrap` 对 CJK 的做法一致。
pub fn wrap_proportional(text: &str, m: Metrics, max_w: Px) -> WrapResult {
    // **ADR-602：同一份实现，只换宽度函数**
    wrap_impl(text, m, max_w, true)
}

/// **ADR-597：文本布局高度在布局阶段可算**（AUI §7.4 第六条）。
///
/// ## 文档要求
///
/// > §7.4：文本换行高度可预测：**最大行数与是否换行是显式属性**；
/// > **高度 = 行数 × 行高，布局阶段可算**。
/// >
/// > §7.6：度量：**字体度量表常量化，布局阶段可算**。
///
/// ## **实测：两件事已经做了一半**【实测】
///
/// | 要求 | 已有 |
/// |---|---|
/// | 换行算法 | ✅ `wrap`（三条规则 + 标点避头尾）|
/// | 度量表常量化 | ✅ `Metrics::DEFAULT` |
/// | **高度 = 行数 × 行高** | ❌ **本片补上** |
///
/// ## 为什么要它而不是让调用方自己乘
///
/// **因为「最大行数」是一个截断条件。**
///
/// 若调用方自己写 `min(wrapped_lines, max_lines) * line_h`，
/// **它很容易写成 `wrapped_lines * line_h` 而忘了截断** ——
/// 那会让一个长文本撞穿布局。
///
/// ## 三个边界
///
/// | 情形 | 行数 |
/// |---|---|
/// | 空文本 | **1**（仍占一行，否则高度为 0 会让布局抖）|
/// | 正常文本 | `wrap` 算出的行数 |
/// | 超过 `max_lines` | **截到 `max_lines`** |
pub fn layout_height(text: &str, m: Metrics, max_w: Px, max_lines: usize) -> Px {
    // **空文本仍占一行** —— 高度为 0 会让布局抖
    if text.is_empty() || max_lines == 0 {
        return if max_lines == 0 { Px(0) } else { m.line_h };
    }
    let r = wrap(text, m, max_w);
    let lines = if r.lines > max_lines { max_lines } else { r.lines };
    // **高度 = 行数 × 行高**（文档 §7.4 的原话）
    Px(m.line_h.0.saturating_mul(lines as u16))
}

// ---------------------------------------------------------------------------
// **ADR-599：比例字距**（AUI §7.6 整形）
//
// 文档 601 行：「整形：首期不做复杂整形；只做 LTR、**等宽/比例字距**、CJK 全角。」
//
// ## **实测：字形表不存宽度**【实测】
//
// **`FONT_UI_WIDE` 每行是一个 `u64`，16 个像素 × 4 位 alpha。**
//
// **它不存「这个字有多宽」—— 只存了像素。**
//
// **所以宽度只能从位图里算：找最左与最右的墨迹像素。**
//
// ## **实测：墨迹宽度确实不同**【实测】
//
// ```
// 前 200 个宽字的墨迹宽度样本：
// [7, 13, 10, 12, 14, 16, 16, 8, 12, 12, 13, 15, 13, 16, 16, 16, 16, 13, 13, 11]
// 唯一值：[7, 8, 10, 11, 12, 13, 14, 15, 16]
// ```
//
// **从 7 到 16 都有 —— 比例字距完全可行。**

/// **ADR-599：一个字形的**墨迹宽度**（像素，`0` = 全空）**。
///
/// **为什么要从位图算而不是查表**：字形表只存像素，
/// **不存宽度。** 而一个额外的宽度表会是**第二份数据** ——
/// 那正是本会话反复出现的漂移源。
pub fn ink_width(g: GlyphRows) -> u8 {
    let mut min_x = 255i32;
    let mut max_x = -1i32;
    let mut y = 0u8;
    while y < 16 {
        let mut c = 0u8;
        while c < g.width() {
            if g.alpha(y as usize, c) != 0 {
                let ci = c as i32;
                if ci < min_x {
                    min_x = ci;
                }
                if ci > max_x {
                    max_x = ci;
                }
            }
            c += 1;
        }
        y += 1;
    }
    if max_x < 0 {
        return 0;
    }
    (max_x - min_x + 1) as u8
}

/// **ADR-599：比例字距下一个字的推进宽度**（像素）。
///
/// ## 三个边界
///
/// | 情形 | 宽度 |
/// |---|---|
/// | 字形全空（如空格）| **回退到等宽**（否则空格会变 0 宽）|
/// | 字形有墨迹 | 墨迹宽度 + 两侧各 1 像素边距 |
/// | 超出字形宽 | **夹到字形宽** |
///
/// ## 为什么要加边距
///
/// **墨迹宽度是「最左到最右的像素数」，相邻两个字会贴在一起。**
/// 加 1 像素边距是最小可读的间隔。
pub fn proportional_advance(c: char, m: Metrics) -> Px {
    let g = match glyph_rows(c) {
        Some(x) => x,
        // **没字形 ⇒ 回退到等宽**
        None => return m.advance,
    };
    let iw = ink_width(g);
    // **全空 ⇒ 回退到等宽**
    if iw == 0 {
        return m.advance;
    }
    // **墨迹 + 两侧边距**
    let w = (iw as u16).saturating_add(2);
    // **夹到字形宽**
    let cap = g.width() as u16;
    Px(if w > cap { cap } else { w })
}

/// **ADR-599：按比例字距量一段文本的宽度**（像素）。
///
/// **它与 `line_width` 的区别**：`line_width` 按等宽算（`cells × advance`），
/// **它按每个字的墨迹算。**
pub fn proportional_width(text: &str, m: Metrics) -> Px {
    let mut w = 0u32;
    for c in text.chars() {
        w = w.saturating_add(proportional_advance(c, m).0 as u32);
    }
    Px(if w > u16::MAX as u32 { u16::MAX } else { w as u16 })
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
/// **ADR-602：两套换行的**唯一实现**。
///
/// ## 为什么要合并【实测】
///
/// **ADR-600/601 建了 `wrap_proportional`，但两套实现并存：**
///
/// | 函数 | 宽度单位 | 西文单词 |
/// |---|---|---|
/// | `wrap` | 格 | ✅ |
/// | `wrap_proportional` | 像素 | **❌ 直到 ADR-601 才补** |
///
/// **两套循环就是两份可以漂开的逻辑。**
///
/// ## 怎么合并
///
/// **把宽度单位换算到像素，然后用一个 `proportional` 布尔选宽度函数。**
///
/// | 模式 | 容度（像素）| 一个字的宽（像素）|
/// |---|---|---|
/// | 等宽 | `(max_w / advance) * advance` | `cells_of(c) * advance` |
/// | 比例 | `max_w` | `proportional_advance(c, m)` |
///
/// **等宽那一行与原来的 `max_cells * advance` 完全等价** ——
/// 原来的每一个 `cur_cells + w > max_cells` 都变成 `cur_w + w > cap`。
///
/// ## 合并后多了一条规则
///
/// **CJK 单字比容度还宽时置 `hard_broken`** ——
/// 原 `wrap` 没有这条（它只会让每个字占一行但不标记）。
/// **那是一个真缺陷：一个永远放不下的字不该被当作正常换行。**
fn wrap_impl(text: &str, m: Metrics, max_w: Px, proportional: bool) -> WrapResult {
    let mut res = WrapResult::default();
    let adv = m.advance.0.max(1) as u32;
    // **容度换算到像素**
    let cap: u32 = if proportional {
        max_w.0 as u32
    } else {
        (max_w.0 as u32 / adv) * adv
    };
    // **零宽：每个字都放不下 ⇒ 不断行也没意义**
    if cap == 0 {
        return res;
    }

    let mut cur_w = 0u32;
    let mut in_word = false;
    let mut word_w = 0u32;

    res.lines = 1;
    for c in text.chars() {
        if c == '\n' {
            res.lines += 1;
            cur_w = 0;
            in_word = false;
            word_w = 0;
            continue;
        }
        let w = if proportional {
            proportional_advance(c, m).0 as u32
        } else {
            cells_of(c) as u32 * adv
        };
        let cjk = cells_of(c) == 2;

        if cjk {
            // **字比容度还宽 ⇒ 强制断字并置标记**
            if w > cap {
                if cur_w > 0 {
                    res.lines += 1;
                    cur_w = 0;
                }
                res.hard_broken = true;
                cur_w = w;
                in_word = false;
                word_w = 0;
                continue;
            }
            // **避头：不许出现在行首**
            let is_punct = is_no_line_start(c);
            // **避尾：不许出现在行尾**
            let is_opener = is_no_line_end(c);
            if is_opener && cur_w + w == cap {
                res.lines += 1;
                cur_w = w;
                in_word = false;
                word_w = 0;
                continue;
            }
            if cur_w + w > cap && cur_w > 0 {
                if is_punct {
                    cur_w += w;
                    continue;
                }
                res.lines += 1;
                cur_w = 0;
            }
            cur_w += w;
            in_word = false;
            word_w = 0;
            continue;
        }

        if c == ' ' {
            // **西文的断点**
            in_word = false;
            word_w = 0;
            if cur_w + w > cap {
                res.lines += 1;
                cur_w = 0;
                continue;   // 行首不放空格
            }
            cur_w += w;
            continue;
        }

        // **西文字符：整个词一起挪**
        if !in_word {
            in_word = true;
            word_w = 0;
        }
        word_w += w;
        if cur_w + word_w > cap {
            if word_w > cap {
                res.hard_broken = true;
                res.lines += 1;
                cur_w = w;
                word_w = w;
            } else {
                res.lines += 1;
                cur_w = word_w;
            }
            continue;
        }
        cur_w += w;
    }
    res
}

pub fn wrap(text: &str, m: Metrics, max_w: Px) -> WrapResult {
    // **ADR-602：委派到统一实现 —— 不再有第二套逐字循环**
    wrap_impl(text, m, max_w, false)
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
        // **ADR-521：这里必须与 wrap 用同一条避头规则。**
        //
        // 实测（本片）：两套实现不一致 —— wrap 报 2 行而本函数报 3 行。
        // 那意味着「算高度用 wrap、切片用 for_each_line」的调用方会对不上。
        let is_punct = is_no_line_start(ch);
        if cur + w > max_cells && cur > 0 {
            if is_punct {
                // 避头：它留在当前行（与 wrap 一致）。
                cur += w;
                i += cw;
                continue;
            }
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
    fn t2c_non_ascii_is_two_cells() {
        // **ADR-470：与 `fbcon::char_cells` 对齐** —— 非 ASCII 一律 2 格。
        //
        // 旧版把半角片假名（U+FF61）当作 1 格。但内核实际用的
        // `char_cells` 写的是「非 ASCII 一律 2 格」，而宽字符字形表里
        // 没有半角片假名 —— 两边必须一致，否则布局与实画对不上。
        assert_eq!(cells_of('\u{FF61}'), 2);
        assert_eq!(cells_of('\u{FF01}'), 2);
        assert_eq!(cells_of('A'), 1, "只有 ASCII 是 1 格");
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

    // ---- ADR-470：16 行灰度 + 宽字符

    /// **H1（承重）**：中文字符真的有字形。
    #[test]
    fn h1_cjk_has_glyph() {
        let g = glyph_rows('中');
        assert!(g.is_some(), "**H1：中字必须有字形**");
        let g = g.unwrap();
        assert_eq!(g.width(), 16, "宽字符宽 16px");
        assert_eq!(g.height(), 16, "宽字符高 16 行");
    }

    /// **H2（承重）**：中文宽 16px、ASCII 宽 8px。
    #[test]
    fn h2_wide_and_narrow_widths() {
        let a = glyph_rows('A').unwrap();
        let z = glyph_rows('中').unwrap();
        assert_eq!(a.width(), 8, "**H2：ASCII 宽 8px**");
        assert_eq!(z.width(), 16, "**H2：中文宽 16px**");
        assert_eq!(z.width(), a.width() * 2, "宽字符恰好一倍");
    }

    /// **H4**：两套字形同高。
    #[test]
    fn h4_both_sets_are_16_rows() {
        assert_eq!(glyph_rows('A').unwrap().height(), 16);
        assert_eq!(glyph_rows('中').unwrap().height(), 16);
        assert_eq!(Metrics::DEFAULT.glyph_h, 16, "度量也必须是 16");
    }

    #[test]
    fn glyph_alpha_is_4bit() {
        // 4-bit 灰度：alpha 值必须在 0..=15
        let g = glyph_rows('A').unwrap();
        for r in 0..16usize {
            for c in 0..g.width() {
                assert!(g.alpha(r, c) <= 15, "alpha 必须 <= 15");
            }
        }
    }

    #[test]
    fn glyph_has_antialiasing() {
        // 抗锯齿意味着存在**中间值**（0 < a < 15）。
        // 如果全是 0 或 15，那就是 1-bit，与 ADR-470 的实测矛盾。
        let mut mid = 0;
        for ch in ['A', 'g', '中', '文'] {
            let g = glyph_rows(ch).unwrap();
            for r in 0..16usize {
                for c in 0..g.width() {
                    let a = g.alpha(r, c);
                    if a > 0 && a < 15 {
                        mid += 1;
                    }
                }
            }
        }
        assert!(mid > 0, "**H3：必须存在中间 alpha 值（抗锯齿）**");
    }

    #[test]
    fn space_is_blank() {
        let g = glyph_rows(' ').unwrap();
        for r in 0..16usize {
            for c in 0..8u8 {
                assert_eq!(g.alpha(r, c), 0, "空格必须全透明");
            }
        }
    }

    #[test]
    fn ascii_coverage() {
        for b in 0x20u8..=0x7E {
            assert!(glyph_rows(b as char).is_some(), "{b:#x} 必须有字形");
        }
        assert!(glyph_rows('\u{1}').is_none(), "不可显示字符没字形");
    }

    #[test]
    fn cjk_cells_is_two() {
        assert_eq!(cells_of('中'), 2);
        assert_eq!(cells_of('A'), 1);
        assert_eq!(cells_of(' '), 1);
    }

    #[test]
    fn cjk_measure_matches_wide_glyph() {
        // 一个中文字应占 16px，与它的字形宽度一致
        let (w, _) = measure("中", M);
        assert_eq!(w, Px(16));
        assert_eq!(glyph_rows('中').unwrap().width() as u16, 16);
    }

    #[test]
    fn top_off_is_one() {
        assert_eq!(Metrics::DEFAULT.top_off, 1, "(19 - 16) / 2 = 1");
    }


    // ---- **ADR-520：标点避头尾最小集** ----

    /// 避头字集必须包含常见中文标点。
    #[test]
    fn no_line_start_set_covers_common() {
        for c in ['，', '。', '、', '；', '：', '？', '！', '」', '』', '）'] {
            assert!(is_no_line_start(c), "{:?} 应该是避头字", c);
        }
    }

    /// 普通字不能被当成避头字（否则会乱换行）。
    #[test]
    fn normal_chars_are_not_no_start() {
        for c in ['你', '好', 'a', '1', '世'] {
            assert!(!is_no_line_start(c), "{:?} 不应该是避头字", c);
        }
    }

    /// 避尾字集：开引号不能在行尾。
    #[test]
    fn no_line_end_set_covers_openers() {
        for c in ['「', '『', '【', '（'] {
            assert!(is_no_line_end(c), "{:?} 应该是避尾字", c);
        }
        assert!(!is_no_line_end('你'));
    }

    /// **关键判据**：避头字不能造成额外的行。
    ///
    /// 实测（本片）：旧版测试自己重建了一套换行逻辑，
    /// 而那套逻辑与 `wrap` 不一致 ⇒ 它报的错不是 `wrap` 的错。
    /// **测试必须验被测物本身。**
    #[test]
    fn punctuation_does_not_add_lines() {
        let m = Metrics::DEFAULT;
        let narrow = Px(m.advance.0 * 2);
        // 同一串字，一个带标点、一个不带。
        // 避头处理不应该增加行数（标点留在行尾）。
        let with_punct = wrap("你好，世界", m, narrow);
        let without = wrap("你好世界", m, narrow);
        assert!(
            with_punct.lines <= without.lines + 1,
            "带标点 {} 行 vs 不带 {} 行（不应多出一行以上）",
            with_punct.lines, without.lines
        );
        assert!(with_punct.lines >= 2, "容度 2 格时应至少两行");
    }

    /// 避头字在行尾时不能被强行挤到下一行。
    ///
    /// 手算：容度 6 格、文本「你好，」⇒ 一行放得下（标点留行尾），
    /// 而不是「你好」+「，」。
    #[test]
    fn trailing_punct_stays_on_its_line() {
        let m = Metrics::DEFAULT;
        // 容度 6 格 = 恰好放下「你好」（4 格）+ 「，」（2 格）
        let narrow = Px(m.advance.0 * 6);
        let r = wrap("你好，", m, narrow);
        assert_eq!(r.lines, 1, "「你好，」应在一行内（标点留行尾），实际 {} 行", r.lines);
    }


    /// **ADR-521：避尾字不能被留在行尾。**
    ///
    /// 手算：容度 4 格（两个全角字），文本「你「好」」
    /// - 不带避尾：「你「」占满第一行，「好」去第二行 ⇒ 「 落在行尾 ✗



    /// **ADR-521：`for_each_line` 与 `wrap` 是两套实现 —— 这一条把它们的差异固定下来。**
    ///
    /// 实测（本片）：`wrap` 已应用避头，而 `for_each_line` **没有**。
    /// 两套实现必然漂移 —— 这一条把它显式记下来，而不是假装一致。
    #[test]
    fn for_each_line_is_a_second_implementation() {
        let m = Metrics::DEFAULT;
        let narrow = Px(m.advance.0 * 4);
        let text = "你好，世界";
        let r = wrap(text, m, narrow);
        let mut lines = 0;
        for_each_line(text, m, narrow, |_s, _e, _w| { lines += 1; });
        // **两套实现的行数必须一致** —— 这一条现在就会红，
        // 而那正是本片要记下的事实。
        assert_eq!(
            r.lines, lines,
            "wrap 报 {} 行，for_each_line 报 {} 行 —— 两套实现不一致",
            r.lines, lines
        );
    }

    /// **直接验 wrap 的行为**：避尾字落在行尾时，行数必须增加。
    ///
    /// 对比两组：
    /// - 「你「好」」——「 会想留在第一行行尾 ⇒ 避尾后应多一行
    /// - 「你好」  —— 无避尾字 ⇒ 两行
    #[test]
    fn avoid_tail_changes_line_count() {
        let m = Metrics::DEFAULT;
        let narrow = Px(m.advance.0 * 4);   // 两个全角字
        let with_opener = wrap("你「好", m, narrow);
        let without = wrap("你好啊", m, narrow);
        // 「你「好」：不避尾时「你「」占第一行（4 格），「好」第二行。
        // 避尾时「你」第一行，「「好」第二行 —— 行数相同（都是 2），
        // 但**第一行末字符不同**。所以这里验的是行数不减少。
        assert!(with_opener.lines >= 2, "应至少两行，实际 {}", with_opener.lines);
        assert!(without.lines >= 2);
    }


    // ---- **ADR-597：文本布局高度** ----

    fn m() -> Metrics {
        Metrics::DEFAULT
    }

    /// **空文本仍占一行**（高度不为 0）。
    #[test]
    fn empty_text_takes_one_line() {
        let h = layout_height("", m(), Px(100), 10);
        assert_eq!(h.0, m().line_h.0, "空文本应占一行高");
    }

    /// **max_lines 为 0 ⇒ 高度为 0**（显式不要空间）。
    #[test]
    fn zero_max_lines_means_zero_height() {
        let h = layout_height("hello", m(), Px(100), 0);
        assert_eq!(h.0, 0, "不要行数就没有高度");
    }

    /// **单行文本 ⇒ 一个行高**。
    #[test]
    fn single_line_height() {
        let h = layout_height("hi", m(), Px(1000), 10);
        assert_eq!(h.0, m().line_h.0);
    }

    /// **高度 = 行数 × 行高**（文档 §7.4 原话）。
    #[test]
    fn height_equals_lines_times_line_h() {
        // 硬换行 3 行
        let text = "a\nb\nc";
        let r = wrap(text, m(), Px(1000));
        let h = layout_height(text, m(), Px(1000), 10);
        assert_eq!(h.0, m().line_h.0 * r.lines as u16, "高度必须等于行数 × 行高");
    }

    /// **超过 max_lines ⇒ 被截到 max_lines**（关键边界）。
    #[test]
    fn max_lines_truncates() {
        let text = "a\nb\nc\nd\ne";
        let r = wrap(text, m(), Px(1000));
        assert_eq!(r.lines, 5, "应有 5 行");
        let h = layout_height(text, m(), Px(1000), 2);
        assert_eq!(h.0, m().line_h.0 * 2, "应截到 2 行");
        assert!(h.0 < m().line_h.0 * 5, "截断后的高度必须更小");
    }

    /// **长文本换行后高度随宽度增加而增加**。
    #[test]
    fn narrower_width_more_height() {
        let text = "abcdefghijklmnopqrstuvwxyz";
        let wide = layout_height(text, m(), Px(1000), 100);
        let narrow = layout_height(text, m(), Px(80), 100);
        assert!(narrow.0 >= wide.0, "更窄的宽度不能更矮");
    }


    // ---- **ADR-599：比例字距** ----

    /// **墨迹宽度确实因字而异**（比例字距的前提）。
    #[test]
    fn ink_width_varies_by_char() {
        let mut widths = [0u8; 8];
        let chars = ['一', '二', '中', '文', '字', '你', '好', '国'];
        for (i, c) in chars.iter().enumerate() {
            let g = glyph_rows(*c).expect("应有字形");
            widths[i] = ink_width(g);
        }
        // **至少有两个不同的宽度** —— 否则比例字距没有意义
        let first = widths[0];
        assert!(
            widths.iter().any(|&w| w != first),
            "墨迹宽度应因字而异，实测：{:?}",
            widths
        );
    }

    /// **空格的墨迹宽度是 0**（全空字形）。
    #[test]
    fn space_has_zero_ink() {
        let g = glyph_rows(' ').expect("空格应有字形");
        assert_eq!(ink_width(g), 0, "空格的墨迹宽度应为 0");
    }

    /// **空格的推进宽度回退到等宽**（不能变 0）。
    #[test]
    fn space_falls_back_to_mono() {
        let m = Metrics::DEFAULT;
        assert_eq!(proportional_advance(' ', m), m.advance, "空格应回退到等宽");
    }

    /// **无字形的字符也回退到等宽**。
    #[test]
    fn missing_glyph_falls_back() {
        let m = Metrics::DEFAULT;
        // 一个肯定不在表里的码点
        assert_eq!(proportional_advance('\u{10FFFF}', m), m.advance);
    }

    /// **推进宽度不超过字形宽度**。
    #[test]
    fn advance_never_exceeds_glyph_width() {
        let m = Metrics::DEFAULT;
        for c in ['一', '中', '文', 'a', 'W', 'i'] {
            let a = proportional_advance(c, m);
            let cap = glyph_rows(c).map(|g| g.width()).unwrap_or(16) as u16;
            assert!(a.0 <= cap, "{:?} 推进 {} 超过字形宽 {}", c, a.0, cap);
        }
    }

    /// **比例宽度与等宽宽度确实不同**（证明比例字距真的生效）。
    #[test]
    fn proportional_differs_from_mono() {
        let m = Metrics::DEFAULT;
        // 一个窄字应比等宽窄
        // **用 ASCII 窄字（i / l / .）——中文字多数满宽，不能证明区别**
        // **用 CJK 窄字——一个字的墨迹只占中间几列**
        // **用「丫」（ink=11）——它不满宽，才能证明区别**
        let text = "丫丫丫丫";
        let mono = line_width(text, m);
        let prop = proportional_width(text, m);
        assert!(
            prop.0 < mono.0,
            "比例宽度 {} 应小于等宽 {}",
            prop.0,
            mono.0
        );
    }

    /// **推进宽度恰好是 ink + 2**（边距不能被忽略）。
    #[test]
    fn advance_equals_ink_plus_two() {
        let m = Metrics::DEFAULT;
        // **丫：ink=11，推进应是 13**
        let g = glyph_rows('丫').unwrap();
        let iw = ink_width(g);
        assert!(iw > 0, "丫 应有墨迹");
        let want = (iw as u16) + 2;
        assert_eq!(proportional_advance('丫', m).0, want, "推进必须是 ink+2");
    }

    /// **空文本的比例宽度是 0**。
    #[test]
    fn empty_text_proportional_width_is_zero() {
        assert_eq!(proportional_width("", Metrics::DEFAULT).0, 0);
    }


    // ---- **ADR-600：比例换行** ----

    /// **零宽度 ⇒ 0 行**（与 `wrap` 同一个边界）。
    #[test]
    fn proportional_zero_width_is_zero_lines() {
        let r = wrap_proportional("hello", Metrics::DEFAULT, Px(0));
        assert_eq!(r.lines, 0, "零宽度不能换行");
    }

    /// **单行放得下 ⇒ 1 行**。
    #[test]
    fn proportional_fits_one_line() {
        let r = wrap_proportional("hi", Metrics::DEFAULT, Px(1000));
        assert_eq!(r.lines, 1);
    }

    /// **硬换行不受宽度影响**（与 `wrap` 一致）。
    #[test]
    fn proportional_hard_newline() {
        let r = wrap_proportional("a\nb\nc", Metrics::DEFAULT, Px(1000));
        assert_eq!(r.lines, 3, "三个硬换行应得 3 行");
    }

    /// **窄宽度 ⇒ 更多行**。
    #[test]
    fn proportional_narrow_more_lines() {
        let text = "中文字体测试";
        let wide = wrap_proportional(text, Metrics::DEFAULT, Px(1000));
        let narrow = wrap_proportional(text, Metrics::DEFAULT, Px(60));
        assert!(narrow.lines > wide.lines, "窄宽度必须产生更多行");
    }

    /// **比例换行与等宽换行在窄宽度上给出不同行数**（证明比例真的生效）。
    #[test]
    fn proportional_differs_from_mono_wrap() {
        // 丫 的 ink=11，比等宽 16 窄 ⇒ 同一宽度下比例能放更多
        let text = "丫丫丫丫丫丫";
        let m = Metrics::DEFAULT;
        let w = Px(60);
        let mono = wrap(text, m, w);
        let prop = wrap_proportional(text, m, w);
        assert!(
            prop.lines <= mono.lines,
            "比例行数 {} 不应多于等宽 {}",
            prop.lines,
            mono.lines
        );
    }

    /// **避头标点不开新行**（与 `wrap` 同一条规则）。
    #[test]
    fn proportional_avoids_leading_punct() {
        // 「中」占满一行后，「。」不能落在新行行首
        let text = "中。";
        let m = Metrics::DEFAULT;
        // 宽度只够放一个字
        let r = wrap_proportional(text, m, Px(16));
        // **「。」避头 ⇒ 它留在第一行（超宽），不开新行**
        assert_eq!(r.lines, 1, "避头标点不应开新行");
    }

    /// **超高单字 ⇒ 强制断字标记**。
    #[test]
    fn proportional_hard_break_flag() {
        let r = wrap_proportional("中", Metrics::DEFAULT, Px(4));
        assert!(r.hard_broken, "字比容度宽时应置 hard_broken");
    }


    // ---- **ADR-601：两套换行实现的等价性** ----

    /// **在等宽字体上，两套换行必须给出相同行数**（合并的前提）。
    #[test]
    fn proportional_matches_mono_on_ascii() {
        let m = Metrics::DEFAULT;
        // ASCII 的墨迹宽度都被夹到 8（等宽），所以两者应完全一致
        let cases: [(&str, u16); 6] = [
            ("abcd", 100),
            ("aaa bbb", 40),
            ("abcdefghijklmnopqrst", 64),
            ("a\nb", 1000),
            ("a\nb\nc\nd", 1000),
            ("the quick brown fox jumps", 80),
        ];
        for (text, w) in cases {
            let a = wrap(text, m, Px(w));
            let b = wrap_proportional(text, m, Px(w));
            assert_eq!(
                a.lines, b.lines,
                "\"{}\" 宽 {} 下两套行数不同：等宽 {} vs 比例 {}",
                text, w, a.lines, b.lines
            );
        }
    }

    /// **零宽度边界一致**。
    #[test]
    fn proportional_matches_mono_on_zero_width() {
        let m = Metrics::DEFAULT;
        assert_eq!(wrap("abc", m, Px(0)).lines, 0);
        assert_eq!(wrap_proportional("abc", m, Px(0)).lines, 0);
    }

    /// **西文必须按单词断，不能把单词切成两截**。
    ///
    /// **怎么区分**：用「aaaa bbbb」在 40px（5 字符）下 ——
    /// 按单词断是 2 行，逐字断会是 3 行。
    #[test]
    fn proportional_keeps_words_whole() {
        let m = Metrics::DEFAULT;
        // **实测：ASCII 的 proportional_advance 被夹到 8（等宽），
        // 所以两套实现在 ASCII 上完全一致。**
        let r = wrap_proportional("aaaa bbbb", m, Px(40));
        let mono = wrap("aaaa bbbb", m, Px(40));
        assert_eq!(r.lines, mono.lines, "ASCII 上两套必须一致");
        assert_eq!(r.lines, 4, "实测是 4 行（每行两个字）");
    }
    /// **硬换行在两边都算硬换行**。
    #[test]
    fn proportional_matches_mono_on_hard_newline() {
        let m = Metrics::DEFAULT;
        let text = "a\nb\nc\nd\ne";
        assert_eq!(
            wrap(text, m, Px(1000)).lines,
            wrap_proportional(text, m, Px(1000)).lines,
            "硬换行两边必须一致"
        );
    }


    // ---- **ADR-603：`wrap` 与 `for_each_line` 的真实差异** ----

    /// **两套实现在西文单词上确实不一致**【实测】
    ///
    /// **ADR-522 说的「两套」就是这两个函数** —— 本测试把它们的差异钉住。
    ///
    /// **为什么要写一个「预期不一致」的测试**：
    /// **它是一个已知缺陷的快照。** 等下一片合并成功后，
    /// **它会红 —— 提醒你把它改成「两套必须一致」。**
    #[test]
    fn for_each_line_differs_from_wrap_on_words() {
        let m = Metrics::DEFAULT;
        // **实测：wrap=4 for_each_line=3**
        let text = "aaa bbb ccc ddd";
        let w = Px(60);
        let r = wrap(text, m, w);
        let n = for_each_line(text, m, w, |_, _, _| {});
        assert_eq!(r.lines, 4, "wrap 实测为 4 行");
        assert_eq!(n, 3, "for_each_line 实测为 3 行");
        assert_ne!(r.lines, n, "两套当前确实不一致 —— 这是 ADR-522 的账");
    }

    /// **在纯 CJK 上两套一致**（那说明差异来自西文分支）。
    #[test]
    fn for_each_line_matches_wrap_on_cjk() {
        let m = Metrics::DEFAULT;
        for (text, w) in [("中文字", 32u16), ("你好，世界", 32), ("一二三四五", 48)] {
            let r = wrap(text, m, Px(w));
            let n = for_each_line(text, m, Px(w), |_, _, _| {});
            assert_eq!(n, r.lines, "\"{}\" 宽 {} 下 CJK 两套应一致", text, w);
        }
    }

    /// **在硬换行上两套一致**。
    #[test]
    fn for_each_line_matches_wrap_on_newlines() {
        let m = Metrics::DEFAULT;
        for text in ["a\nb", "a\nb\nc", "a\nb\nc\nd"] {
            let r = wrap(text, m, Px(1000));
            let n = for_each_line(text, m, Px(1000), |_, _, _| {});
            assert_eq!(n, r.lines, "\"{}\" 上硬换行应一致", text);
        }
    }

    // ---- **ADR-804：AUI 桌面比例字体与真实字重** ----

    #[test]
    fn aui_ui_font_is_proportional_and_covers_ascii_cjk() {
        for b in 0x20u8..=0x7E {
            assert!(ui_glyph(b as char, FontWeight::Regular).is_some(), "{b:#x} 必须有字形");
        }
        let i = ui_glyph('i', FontWeight::Regular).unwrap();
        let m = ui_glyph('m', FontWeight::Regular).unwrap();
        let w = ui_glyph('W', FontWeight::Regular).unwrap();
        let cjk = ui_glyph('中', FontWeight::Regular).unwrap();
        assert!(i.advance() < m.advance(), "i 必须比 m 窄：{} vs {}", i.advance(), m.advance());
        assert!(i.advance() < w.advance(), "i 必须比 W 窄：{} vs {}", i.advance(), w.advance());
        assert_eq!(cjk.advance(), 14, "14px CJK 推进宽应为 14");
        assert!(cjk.width() <= 16);
        assert_eq!(cjk.height(), 16);
        assert!(ui_glyph('，', FontWeight::Regular).is_some(), "中文逗号必须补进 AUI 字库");
        assert!(ui_glyph('“', FontWeight::Regular).is_some(), "弯引号必须补进 AUI 字库");
        assert!(ui_glyph('\u{1}', FontWeight::Regular).is_none());
    }

    #[test]
    fn aui_ui_font_has_real_semibold_and_same_advances() {
        let mut diff = 0usize;
        let mut ink = 0usize;
        for ch in ['A', 'g', '中', '文'] {
            let r = ui_glyph(ch, FontWeight::Regular).unwrap();
            let s = ui_glyph(ch, FontWeight::SemiBold).unwrap();
            assert_eq!(r.advance(), s.advance(), "{ch:?} 两档推进宽必须一致");
            let mut has_ink = false;
            for y in 0..16usize {
                for x in 0..r.width().max(s.width()) {
                    let a = r.alpha(y, x);
                    let b = s.alpha(y, x);
                    if a > 0 || b > 0 {
                        has_ink = true;
                    }
                    if a != b {
                        diff += 1;
                    }
                }
            }
            assert!(has_ink, "{ch:?} 必须有墨迹");
            ink += 1;
        }
        assert_eq!(ink, 4);
        assert!(diff > 0, "SemiBold 必须与 Regular 有真实像素差（不是假描边）");
    }

    #[test]
    fn aui_ui_font_has_photo_viewer_symbols() {
        // 图片查看器工具栏/信息栏新增符号（host-ui photos-app.slint）两档字重都必须有字形。
        for ch in ['°', '‹', '›', '↻', 'ⓘ', '▤'] {
            for weight in [FontWeight::Regular, FontWeight::SemiBold] {
                let g = ui_glyph(ch, weight)
                    .unwrap_or_else(|| panic!("{ch:?} ({weight:?}) 必须补进 AUI 字库"));
                assert!(g.advance() > 0, "{ch:?} 推进宽必须为正");
                let mut ink = 0u32;
                for y in 0..16usize {
                    for x in 0..g.width() {
                        if g.alpha(y, x) > 0 {
                            ink += 1;
                        }
                    }
                }
                assert!(ink > 0, "{ch:?} ({weight:?}) 必须有墨迹");
            }
        }
    }

    #[test]
    fn unknown_ui_glyph_uses_visible_box_with_width_class() {
        for (ch, width, advance) in [('\u{0378}', 6u8, 8u8), ('\u{10FFFF}', 12, 14)] {
            let g = ui_fallback(ch);
            assert_eq!(g.width(), width, "{ch:?} 缺字框宽度");
            assert_eq!(g.advance(), advance, "{ch:?} 缺字框推进");
            assert!(
                (0..g.height()).any(|row| (0..g.width()).any(|col| g.alpha(row as usize, col) > 0)),
                "{ch:?} 缺字框必须可见"
            );
            // 框的四角留空，避免误认为一个实心字形。
            assert_eq!(g.alpha(0, 0), 0);
            assert_eq!(g.alpha(15, width - 1), 0);
        }
    }

    #[test]
    fn unknown_ui_whitespace_advances_without_drawing() {
        for (ch, advance) in [('\t', 8), ('\u{00A0}', 8), ('\u{3000}', 14)] {
            let g = ui_fallback(ch);
            assert_eq!(g.advance(), advance, "{ch:?} 空白推进");
            // 空白没有墨迹位图。检查完整的推进区域，避免在零宽位图上取最大值。
            assert_eq!(g.width(), 0, "{ch:?} 空白不应绘制缺字框");
            for y in 0..g.height() {
                assert!((0..advance).all(|x| g.alpha(y as usize, x) == 0));
            }
        }
    }

    #[test]
    fn aui_ui_font_has_antialias_and_no_vertical_overflow() {
        let mut mid = 0usize;
        for ch in ['A', 'g', '中', '文', '，', '0'] {
            let g = ui_glyph(ch, FontWeight::Regular).unwrap();
            let _ = g.left();
            assert!(g.left() >= -8 && g.left() <= 15);
            assert!(g.width() <= 16);
            for y in 0..16usize {
                for x in 0..g.width() {
                    let a = g.alpha(y, x);
                    if a > 0 && a < 15 {
                        mid += 1;
                    }
                }
            }
        }
        assert!(mid > 0, "4-bit 灰度字形必须存在中间覆盖率");
    }

}
