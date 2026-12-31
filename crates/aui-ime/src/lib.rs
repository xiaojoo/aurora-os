//! **ADR-516**：拼音输入法的**纯逻辑层**。
//!
//! ## 为什么要有它
//!
//! 文档（AUI §7.6）把输入法范围**裁决扩大为必须有拼音候选框**（见 §12 待裁决清单第 9 条）。
//! 而代码侧一行都没有。
//!
//! ## 分层
//!
//! - **本模块：纯逻辑**。拼音缓冲、候选列表、选择与上屏文本。
//!   不碰像素、不碰 syscall ⇒ 可以在宿主上穷举测试。
//! - **下一片：绘制**。候选框的像素形状（用 `aui-widgets` 的现有控件）。
//!
//! ## 词库的范围
//!
//! 本片只带**一个最小词库**（常用字），用于验证状态机与候选排序。
//! 完整词库与词频需要真实数据，**本片不假装它已完整**。

#![cfg_attr(not(test), no_std)]

/// 一个候选词。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// 候选词（UTF-8，最长 8 字节）。
    pub text: [u8; 8],
    /// 有效字节数。
    pub len: u8,
}

impl Candidate {
    /// 从一个短字符串建候选；超过 8 字节返 `None`。
    pub fn new(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        if b.len() > 8 {
            return None;
        }
        let mut text = [0u8; 8];
        text[..b.len()].copy_from_slice(b);
        Some(Self { text, len: b.len() as u8 })
    }

    /// 取出字符串（非 UTF-8 时返空）。
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.text[..self.len as usize]).unwrap_or("")
    }
}

/// 输入法状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// 没有拼音缓冲（直接上屏）。
    Idle,
    /// 正在拼音（有缓冲、有候选）。
    Composing,
}

/// 候选框的完整状态（纯数据）。
#[derive(Clone, Copy, Debug)]
pub struct Ime {
    /// 当前状态。
    pub state: State,
    /// 拼音缓冲（小写字母），最长 16。
    pub buf: [u8; 16],
    /// 缓冲里的字节数。
    pub buf_len: u8,
    /// 候选列表。
    pub cands: [Candidate; Ime::MAX_CANDS],
    /// 候选个数。
    pub cand_len: u8,
    /// 当前选中索引。
    pub sel: u8,
    /// 已上屏的文本（累计）。
    pub committed: [u8; 64],
    /// 已上屏的字节数。
    pub committed_len: u8,
}

impl Ime {
    /// 候选上限。
    pub const MAX_CANDS: usize = 5;
    /// 拼音缓冲上限。
    pub const MAX_BUF: usize = 16;
    /// 上屏文本上限。
    pub const MAX_COMMITTED: usize = 64;

    /// 新建（空状态）。
    pub const fn new() -> Self {
        Self {
            state: State::Idle,
            buf: [0u8; 16],
            buf_len: 0,
            cands: [Candidate { text: [0u8; 8], len: 0 }; Ime::MAX_CANDS],
            cand_len: 0,
            sel: 0,
            committed: [0u8; 64],
            committed_len: 0,
        }
    }

    /// 当前拼音缓冲（如 "ni"）。
    pub fn composing(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.buf_len as usize]).unwrap_or("")
    }

    /// 当前候选列表（只返回有效部分）。
    pub fn candidates(&self) -> &[Candidate] {
        &self.cands[..self.cand_len as usize]
    }

    /// 已上屏的文本。
    pub fn committed(&self) -> &str {
        core::str::from_utf8(&self.committed[..self.committed_len as usize]).unwrap_or("")
    }

    /// **输入一个字母**。返回是否被当作拼音缓冲吸收。
    ///
    /// 只接小写 a-z 与单引号（分音符）。其他字符返 `false`，
    /// 调用方应该把它直接上屏。
    pub fn push_letter(&mut self, ch: u8) -> bool {
        let is_letter = ch.is_ascii_lowercase() || ch == b'\'';
        if !is_letter {
            return false;
        }
        if self.buf_len as usize >= Ime::MAX_BUF {
            return false;
        }
        if self.state == State::Idle {
            self.state = State::Composing;
            self.buf_len = 0;
            self.cand_len = 0;
            self.sel = 0;
        }
        self.buf[self.buf_len as usize] = ch;
        self.buf_len += 1;
        self.recompute();
        true
    }

    /// **退格**：删一个字母。缓冲空了就回 `Idle`。
    pub fn backspace(&mut self) -> bool {
        if self.buf_len == 0 {
            return false;
        }
        self.buf_len -= 1;
        if self.buf_len == 0 {
            self.state = State::Idle;
            self.cand_len = 0;
            self.sel = 0;
        } else {
            self.recompute();
        }
        true
    }

    /// 交给当前焦点控件一次，只有控件接收后才清除预编辑。
    /// 没有候选或控件拒绝时保留组合串和选择，供修改、重试或取消。
    /// 此路径直接消费，不读写旧 `commit` 的累计缓冲。
    pub fn commit_with(&mut self, accept: impl FnOnce(&str) -> bool) -> bool {
        let Some(candidate) = self.candidates().get(self.sel as usize) else {
            return false;
        };
        if !accept(candidate.as_str()) {
            return false;
        }
        self.reset();
        true
    }

    /// **确认当前选中的候选**，上屏并回到 `Idle`。
    pub fn commit(&mut self) -> bool {
        if self.cand_len == 0 || self.sel >= self.cand_len {
            return false;
        }
        let c = self.cands[self.sel as usize];
        let n = c.len as usize;
        if self.committed_len as usize + n > Ime::MAX_COMMITTED {
            return false;
        }
        let base = self.committed_len as usize;
        self.committed[base..base + n].copy_from_slice(&c.text[..n]);
        self.committed_len += c.len;
        self.reset();
        true
    }

    /// **取消**（不上屏）。
    pub fn cancel(&mut self) -> bool {
        let had = self.state == State::Composing;
        self.reset();
        had
    }

    /// 下一个候选（循环）。
    pub fn next_candidate(&mut self) -> bool {
        if self.cand_len == 0 {
            return false;
        }
        self.sel = (self.sel + 1) % self.cand_len;
        true
    }

    /// 上一个候选（循环）。
    pub fn prev_candidate(&mut self) -> bool {
        if self.cand_len == 0 {
            return false;
        }
        self.sel = if self.sel == 0 { self.cand_len - 1 } else { self.sel - 1 };
        true
    }

    fn reset(&mut self) {
        self.state = State::Idle;
        self.buf_len = 0;
        self.cand_len = 0;
        self.sel = 0;
    }

    /// 按当前缓冲重算候选列表。
    fn recompute(&mut self) {
        self.cand_len = 0;
        self.sel = 0;
        // 先把缓冲拷贝到本地，避开 `&self` 与 `&mut self.cands` 的借用冲突。
        let mut key_buf = [0u8; 16];
        let n = self.buf_len as usize;
        key_buf[..n].copy_from_slice(&self.buf[..n]);
        let key = core::str::from_utf8(&key_buf[..n]).unwrap_or("");
        let mut i = 0;
        while i < LEXICON.len() {
            if LEXICON[i].0 == key {
                let ws = LEXICON[i].1;
                let mut j = 0;
                while j < ws.len() && (self.cand_len as usize) < Ime::MAX_CANDS {
                    if let Some(c) = Candidate::new(ws[j]) {
                        self.cands[self.cand_len as usize] = c;
                        self.cand_len += 1;
                    }
                    j += 1;
                }
            }
            i += 1;
        }
    }
}

impl Default for Ime {
    fn default() -> Self {
        Self::new()
    }
}

/// **最小词库**。本片只带几个词条，用于验证状态机与排序。
///
/// **它不是完整词库** —— 完整词库需要真实语料与词频，
/// 那不是一个状态机能解决的问题。见 ADR-516 未决 1。
/// **最小词库**。本片只带几个词条，用于验证状态机与排序。
///
/// **它不是完整词库** —— 完整词库需要真实语料与词频，
/// 那不是一个状态机能解决的问题。见 ADR-516 未决 1。
///
/// **ADR-519 修正**：这里只用 `aui-text` 字形表里**真有字形**的字。
/// **ADR-598：这条注释已过期 —— 表从 848 扩到了 3777。**
///
/// 旧注释写的是「`WIDE_UI_CP` 只有 848 项，而「你」「呢」「泥」**不在其中**⇒画不出来。」
///
/// **实测（ADR-568/598）：表已是 3777 项，三个字都在其中：**
///
/// | 字 | 码点 | 在表里 |
/// |---|---|---|
/// | 你 | 0x4F60 | ✅ |
/// | 呢 | 0x5462 | ✅ |
/// | 泥 | 0x6CE5 | ✅ |
///
/// **所以字库现在可以放这些字了 —— 下一片应扩字库。**
/// 字库里放不能画的字，候选框就会出现「空白格」。
const LEXICON: &[(&str, &[&str])] = &[
    ("hao", &["好", "号", "毫"]),
    ("shi", &["是", "时", "事", "市", "试"]),
    ("zhong", &["中", "种", "重", "钟"]),
    ("wen", &["文", "问", "闻", "稳"]),
    ("zi", &["字", "自", "子"]),
    ("ji", &["机", "基", "及", "记", "几"]),
    ("suan", &["算"]),
    ("qi", &["器", "起", "其"]),
    // **ADR-598：「你」「呢」「泥」已能画出（表已 3777 项）**
    ("ni", &["你", "拟", "泥"]),
    ("ne", &["呢"]),
];

/// 按拼音查词，返回候选数量（供宿主测试直接用）。
pub fn lookup_count(key: &str) -> usize {
    let mut n = 0;
    let mut i = 0;
    while i < LEXICON.len() {
        if LEXICON[i].0 == key {
            n += LEXICON[i].1.len();
        }
        i += 1;
    }
    n
}

/// 词库里有多少个键。
pub fn lexicon_keys() -> usize {
    LEXICON.len()
}

/// **ADR-517**：候选框的**尺寸与布局**（纯数据，可测）。
///
/// ## 为什么尺寸要单独拿出来
///
/// 候选框是**浮层**：它的大小取决于候选数量与最长候选词的宽度，
/// 而那些又取决于当前输入。**先算尺寸再画**，
/// 否则宿主侧无法在画之前知道要预留多大的区域。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoxLayout {
    /// 整个候选框的宽（像素）。
    pub w: u16,
    /// 整个候选框的高（像素）。
    pub h: u16,
    /// 每一格的宽（等宽，取最长候选）。
    pub cell_w: u16,
    /// 每一格的高。
    pub cell_h: u16,
}

impl BoxLayout {
    /// 单格高度。
    pub const CELL_H: u16 = 28;
    /// 内边距。
    pub const PAD: u16 = 6;
    /// 每个字符的宽度估算（CJK 全宽）。
    pub const CHAR_W: u16 = 16;

    /// 按候选列表算布局；空列表返 `None`。
    pub fn compute(cands: &[Candidate]) -> Option<Self> {
        if cands.is_empty() {
            return None;
        }
        // 每格宽度 = 最长候选词的**字符数** × CHAR_W。
        // 注意：UTF-8 字节数 ≠ 字符数 —— 一个汉字是 3 字节。
        let mut max_chars = 1u16;
        for c in cands {
            let s = c.as_str();
            let n = s.chars().count() as u16;
            if n > max_chars {
                max_chars = n;
            }
        }
        let cell_w = max_chars * BoxLayout::CHAR_W + BoxLayout::PAD * 2;
        let cell_h = BoxLayout::CELL_H;
        let n = cands.len() as u16;
        Some(Self {
            w: cell_w * n,
            h: cell_h,
            cell_w,
            cell_h,
        })
    }

    /// 第 `i` 格的左上角（相对于候选框原点）。
    pub fn cell_origin(&self, i: u16) -> (u16, u16) {
        (self.cell_w * i, 0)
    }
}

/// **ADR-517**：候选框的**颜色令牌**。
#[derive(Clone, Copy, Debug)]
pub struct BoxColors {
    /// 框底。
    pub bg: u32,
    /// 选中格底。
    pub sel: u32,
    /// 分隔线。
    pub line: u32,
}

impl BoxColors {
    /// 默认配色（深色主题）。
    pub const DEFAULT: Self = Self {
        bg: 0xFF2A_2A2A,
        sel: 0xFF10_3060,
        line: 0xFF44_4444,
    };
}

/// **ADR-519**：候选词字形的**位置**（纯数据）。
///
/// ## 为什么由 `aui-ime` 算而不是调用方算
///
/// 字形要画在**格子里居中**，而格子的尺寸与起点是
/// [`BoxLayout`] 的事。让调用方重算一遍就会**两处各算**，
/// 而两处各算的代价是「改一处忘一处」。
///
/// 它不碰字形数据、不碰像素 —— 只给坐标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSpot {
    /// 该候选词的左上角（相对于候选框原点）。
    pub x: u16,
    /// 同上。
    pub y: u16,
}

impl BoxLayout {
    /// 第 `i` 格里字形的起点（相对于候选框原点）。
    ///
    /// 水平：格子左边 + `PAD`。
    /// 垂直：格子中心减去行高的一半（让字形竖直居中）。
    pub fn text_spot(&self, i: u16, line_h: u16) -> TextSpot {
        let (cx, _) = self.cell_origin(i);
        let vpad = if self.cell_h > line_h { (self.cell_h - line_h) / 2 } else { 0 };
        TextSpot {
            x: cx.saturating_add(BoxLayout::PAD),
            y: vpad,
        }
    }
}

/// **ADR-517**：把候选框画到 `PixelTarget`。
///
/// 返回**真正画出的格数**（供判据用）。
///
/// ## 它画什么
///
/// | 元素 | 颜色 |
/// |---|---|
/// | 整体框底 | `colors.bg` |
/// | 选中格 | `colors.sel` |
/// | 格与格之间的竖线 | `colors.line` |
///
/// **它不画字** —— 字形需要 `aui-text`，而那会让
/// `aui-ime` 反向依赖。字形由调用方在本函数之后叠上。
pub fn draw_box<T: aui_core::PixelTarget>(
    target: &mut T,
    origin: (u16, u16),
    cands: &[Candidate],
    sel: u8,
    colors: BoxColors,
) -> u16 {
    let Some(layout) = BoxLayout::compute(cands) else {
        return 0;
    };
    let (ox, oy) = origin;
    // **ADR-517：按目标尺寸夹住。**
    //
    // 实测（本片）：不夹的时候，贴边起点会让 fill_span 收到
    // x1 > 屏宽 的参数 —— 那是**越界写**。夹住它，而不是相信调用方。
    let (tw, th) = {
        let s = target.size();
        (s.0 .0, s.1 .0)
    };
    if ox >= tw || oy >= th {
        return 0;
    }
    // ① 整体框底
    let bottom = oy.saturating_add(layout.h).min(th);
    for y in oy..bottom {
        target.fill_span(y, ox, ox.saturating_add(layout.w).min(tw), colors.bg);
    }
    // ② 逐格：选中格填 sel，并在右侧画竖线
    let mut drawn = 0u16;
    let mut i = 0u16;
    while i < cands.len() as u16 {
        let (cx, _) = layout.cell_origin(i);
        let x0 = ox.saturating_add(cx);
        if x0 >= tw {
            break;
        }
        if i == sel as u16 {
            for yy in oy..bottom {
                target.fill_span(yy, x0, x0.saturating_add(layout.cell_w).min(tw), colors.sel);
            }
        }
        // 右侧分隔线（最后一格不画）
        if i + 1 < cands.len() as u16 && layout.cell_w <= tw - x0 {
            let xr = x0 + layout.cell_w - 1;
            for yy in oy..bottom {
                target.fill_span(yy, xr, xr.saturating_add(1), colors.line);
            }
        }
        drawn += 1;
        i += 1;
    }
    drawn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_idle() {
        let m = Ime::new();
        assert_eq!(m.state, State::Idle);
        assert_eq!(m.composing(), "");
        assert_eq!(m.candidates().len(), 0);
    }

    #[test]
    fn typing_enters_composing() {
        let mut m = Ime::new();
        assert!(m.push_letter(b'n'));
        assert!(m.push_letter(b'i'));
        assert_eq!(m.state, State::Composing);
        assert_eq!(m.composing(), "ni");
        assert!(!m.candidates().is_empty());
    }

    #[test]
    fn non_letter_is_rejected() {
        let mut m = Ime::new();
        assert!(!m.push_letter(b'1'));
        assert!(!m.push_letter(b' '));
        assert_eq!(m.state, State::Idle);
    }

    #[test]
    fn confirmed_commits_do_not_fill_the_legacy_buffer_or_repeat() {
        let mut ime = Ime::new();
        let mut text = String::new();
        for _ in 0..100 {
            for ch in b"shi" {
                assert!(ime.push_letter(*ch));
            }
            assert!(ime.commit_with(|s| {
                text.push_str(s);
                true
            }));
            assert_eq!(ime.state, State::Idle);
            assert_eq!(ime.committed(), "");
            assert!(!ime.commit_with(|_| panic!("duplicate commit")));
        }
        assert_eq!(text, "是".repeat(100));
    }

    #[test]
    fn declined_commit_keeps_candidate_until_retry_or_cancel() {
        let mut ime = Ime::new();
        for ch in b"shi" {
            assert!(ime.push_letter(*ch));
        }
        assert!(ime.next_candidate());
        assert!(!ime.commit_with(|s| {
            assert_eq!(s, "时");
            false
        }));
        assert_eq!(ime.composing(), "shi");
        assert_eq!(ime.sel, 1);
        assert!(ime.commit_with(|s| s == "时"));
        assert!(ime.push_letter(b'x'));
        assert!(!ime.commit_with(|_| panic!("unknown candidate")));
        assert!(ime.cancel());
        assert!(!ime.commit_with(|_| panic!("cancelled candidate")));
    }

    #[test]
    fn commit_puts_text() {
        let mut m = Ime::new();
        m.push_letter(b'n');
        m.push_letter(b'i');
        assert!(m.commit());
        // **ADR-598：第一个候选现在是「你」**
        assert_eq!(m.committed(), "你");
        assert!(!m.committed().is_empty(), "应上屏一个字");
        assert_eq!(m.state, State::Idle);
    }

    #[test]
    fn cancel_does_not_commit() {
        let mut m = Ime::new();
        m.push_letter(b'n');
        m.push_letter(b'i');
        assert!(m.cancel());
        assert_eq!(m.committed(), "");
        assert_eq!(m.state, State::Idle);
    }

    #[test]
    fn backspace_shrinks() {
        let mut m = Ime::new();
        m.push_letter(b'n');
        m.push_letter(b'i');
        assert!(m.backspace());
        assert_eq!(m.composing(), "n");
        assert!(m.backspace());
        assert_eq!(m.state, State::Idle);
    }

    #[test]
    fn next_candidate_cycles() {
        let mut m = Ime::new();
        m.push_letter(b'n');
        m.push_letter(b'i');
        let n = m.candidates().len();
        // **ADR-519**：词库现在只用可画字，「ni」只有 1 个候选。
        // 循环选择的测试改用候选多的键。
        let mut m2 = Ime::new();
        for c in b"shi" { m2.push_letter(*c); }
        let n = m2.candidates().len();
        assert!(n >= 3, "「shi」应有多个候选");
        assert_eq!(m2.sel, 0);
        assert!(m2.next_candidate());
        assert_eq!(m2.sel, 1);
        for _ in 0..(n - 1) {
            m2.next_candidate();
        }
        assert_eq!(m2.sel, 0, "应当循环回 0");
    }

    #[test]
    fn unknown_key_has_no_candidates() {
        let mut m = Ime::new();
        for c in b"zzzz" {
            m.push_letter(*c);
        }
        assert_eq!(m.state, State::Composing);
        assert_eq!(m.candidates().len(), 0);
        assert!(!m.commit(), "没有候选时不能上屏");
    }

    #[test]
    fn lexicon_has_entries() {
        assert!(lexicon_keys() >= 9);
        // **ADR-598：字库已扩展 —— 不再写死具体数量**
        assert!(lookup_count("ni") >= 1, "ni 应至少有一个候选");
        // **「你」现在已能画出，应在候选里**
        assert!(lookup_count("ni") >= 3, "ni 应含你/拟/泥");
        assert_eq!(lookup_count("zzz"), 0);
    }

    // ---- **ADR-517**：候选框布局与绘制 ----

    /// 空列表 ⇒ 没有布局（不画）。
    #[test]
    fn empty_box_has_no_layout() {
        assert!(BoxLayout::compute(&[]).is_none());
    }

    /// 布局宽度随候选数增长；单格宽取最长候选。
    #[test]
    fn layout_grows_with_candidates() {
        let a = Candidate::new("你").unwrap();
        let b = Candidate::new("你好").unwrap();
        let one = BoxLayout::compute(&[a]).unwrap();
        let two = BoxLayout::compute(&[a, b]).unwrap();
        // **注意：不能直接拿 one.w * 2 比。**
        // `cell_w` 按**最长候选**算：只有 「你」时它是 1 字符，
        // 加上 「你好」后它变成 2 字符 ⇒ 两格并不等于两倍。
        // 这是**正确语义**（等宽格子要容得下最长那个），
        // 所以这里验的是「总宽 = 单格宽 × 格数」这个恒等式。
        assert_eq!(two.w, two.cell_w * 2, "总宽应是单格宽×格数");
        assert_eq!(one.w, one.cell_w, "单格时总宽等于单格宽");
        // 单格宽只能变大（因为最长候选变长了）。
        assert!(two.cell_w > one.cell_w, "加入更长候选后单格应变宽");
        // 单格宽应该按**字符数**算：你好 = 2 字符
        assert_eq!(two.cell_w, 2 * BoxLayout::CHAR_W + BoxLayout::PAD * 2);
    }

    /// **绘制不能越界**（这是这一组里最容易出错的）。
    #[test]
    fn draw_stays_in_bounds() {
        use aui_core::PixelTarget;
        struct T { w: u16, h: u16, bad: u32 }
        impl PixelTarget for T {
            fn size(&self) -> (aui_core::Px, aui_core::Px) {
                (aui_core::Px(self.w), aui_core::Px(self.h))
            }
            fn fill_span(&mut self, y: u16, x0: u16, x1: u16, _rgba: u32) {
                if y >= self.h || x1 > self.w || x0 > x1 {
                    self.bad += 1;
                }
            }
        }
        let mut t = T { w: 640, h: 480, bad: 0 };
        let c = [
            Candidate::new("你").unwrap(),
            Candidate::new("好").unwrap(),
            Candidate::new("是").unwrap(),
        ];
        let n = draw_box(&mut t, (10, 10), &c, 1, BoxColors::DEFAULT);
        assert_eq!(n, 3, "应画三格");
        assert_eq!(t.bad, 0, "不应有越界填充");
    }

    /// **贴边时也不能越界** —— 这一格是用来咬饱和加法的。
    #[test]
    fn draw_at_right_edge_saturates() {
        use aui_core::PixelTarget;
        struct T { w: u16, h: u16, bad: u32 }
        impl PixelTarget for T {
            fn size(&self) -> (aui_core::Px, aui_core::Px) {
                (aui_core::Px(self.w), aui_core::Px(self.h))
            }
            fn fill_span(&mut self, y: u16, x0: u16, x1: u16, _rgba: u32) {
                if y >= self.h || x1 > self.w || x0 > x1 {
                    self.bad += 1;
                }
            }
        }
        let mut t = T { w: 100, h: 100, bad: 0 };
        let c = [Candidate::new("你").unwrap()];
        // 起点贴近右边 ⇒ 宽度会超出屏幕，必须被饱和夹住
        let n = draw_box(&mut t, (90, 90), &[c[0]; 3], 0, BoxColors::DEFAULT);
        assert_eq!(t.bad, 0, "贴边也不能越界");
        assert_eq!(n, 1, "只计入至少露出一个像素的格子");
    }
}
