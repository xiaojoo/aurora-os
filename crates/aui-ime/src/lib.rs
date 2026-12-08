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
const LEXICON: &[(&str, &[&str])] = &[
    ("ni", &["你", "呢", "泥", "匿", "拟"]),
    ("hao", &["好", "号", "浩", "豪", "耗"]),
    ("shi", &["是", "时", "事", "市", "试"]),
    ("zhong", &["中", "种", "重", "众", "钟"]),
    ("wen", &["文", "问", "闻", "稳", "吻"]),
    ("zi", &["字", "自", "子", "紫", "滋"]),
    ("ji", &["机", "基", "及", "记", "几"]),
    ("suan", &["算", "酸", "蒜"]),
    ("qi", &["器", "气", "七", "起", "其"]),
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
        assert!(m.candidates().len() >= 3);
    }

    #[test]
    fn non_letter_is_rejected() {
        let mut m = Ime::new();
        assert!(!m.push_letter(b'1'));
        assert!(!m.push_letter(b' '));
        assert_eq!(m.state, State::Idle);
    }

    #[test]
    fn commit_puts_text() {
        let mut m = Ime::new();
        m.push_letter(b'n');
        m.push_letter(b'i');
        assert!(m.commit());
        assert_eq!(m.committed(), "你");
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
        assert!(n >= 3);
        assert_eq!(m.sel, 0);
        assert!(m.next_candidate());
        assert_eq!(m.sel, 1);
        for _ in 0..(n - 1) {
            m.next_candidate();
        }
        assert_eq!(m.sel, 0, "应当循环回 0");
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
        assert_eq!(lookup_count("ni"), 5);
        assert_eq!(lookup_count("zzz"), 0);
    }
}
