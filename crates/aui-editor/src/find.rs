//! 查找 / 替换状态与纯匹配函数。
//!
//! 对应 openidea `src/editor/core/cm/find.ts` 与 `view/FindBar.tsx` 的最小内核：
//! 查询串 / 替换串 / 焦点字段 / 当前匹配 / 共几处，非重叠、自动回绕，
//! 支持 Match Case（`Aa`）与 Whole Word（整词）开关。

/// 查询与替换串的最大字节数。
pub const FIND_CAP: usize = 64;

/// 查找选项（对应 FindBar 的 `Aa` / 整词开关）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindOptions {
    /// 是否区分大小写（false = 忽略 ASCII 大小写）。
    pub case_sensitive: bool,
    /// 是否整词匹配（前后不能紧邻标识符字节）。
    pub whole_word: bool,
}

impl FindOptions {
    /// 历史精确子串口径（区分大小写、不要求整词）。
    pub const EXACT: Self = FindOptions {
        case_sensitive: true,
        whole_word: false,
    };
    /// FindBar 默认口径（忽略大小写、不要求整词，与 IDEA 一致）。
    pub const DEFAULT: Self = FindOptions {
        case_sensitive: false,
        whole_word: false,
    };
}

impl Default for FindOptions {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// 查找面板状态（由 [`crate::Editor`] 持有）。
#[derive(Clone, Copy)]
pub struct FindState {
    /// 面板是否打开。
    pub open: bool,
    /// 是否处于替换模式（Ctrl+H）。
    pub replace_mode: bool,
    /// 焦点字段：0 查询，1 替换。
    pub focus: u8,
    /// 查询串字节。
    pub qbuf: [u8; FIND_CAP],
    /// 查询串长度。
    pub qlen: u8,
    /// 替换串字节。
    pub rbuf: [u8; FIND_CAP],
    /// 替换串长度。
    pub rlen: u8,
    /// 打开面板时的光标位置（查询变化时从这里重新开始找）。
    pub origin: u16,
    /// 当前匹配区间 `[start, end)`。
    pub current: Option<(u16, u16)>,
    /// 当前匹配是第几处（1 基；无匹配为 0）。
    pub index: u16,
    /// 全文匹配总数（0 表示无匹配或空查询）。
    pub total: u16,
    /// 区分大小写开关（FindBar `Aa`）。
    pub case_sensitive: bool,
    /// 整词匹配开关（FindBar 整词）。
    pub whole_word: bool,
}

impl FindState {
    /// 初始（关闭）状态。
    pub const fn new() -> Self {
        FindState {
            open: false,
            replace_mode: false,
            focus: 0,
            qbuf: [0u8; FIND_CAP],
            qlen: 0,
            rbuf: [0u8; FIND_CAP],
            rlen: 0,
            origin: 0,
            current: None,
            index: 0,
            total: 0,
            case_sensitive: false,
            whole_word: false,
        }
    }

    /// 当前查找选项。
    pub const fn options(&self) -> FindOptions {
        FindOptions {
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
        }
    }

    /// 查询串（`""` 表示未输入）。
    pub fn query(&self) -> &str {
        core::str::from_utf8(&self.qbuf[..self.qlen as usize]).unwrap_or("")
    }

    /// 替换串。
    pub fn replacement(&self) -> &str {
        core::str::from_utf8(&self.rbuf[..self.rlen as usize]).unwrap_or("")
    }

    /// 往当前焦点字段追加一个字节；字段满返回 `false`。
    pub fn push_byte(&mut self, b: u8) -> bool {
        let (buf, len) = if self.replace_mode && self.focus == 1 {
            (&mut self.rbuf, &mut self.rlen)
        } else {
            (&mut self.qbuf, &mut self.qlen)
        };
        if *len as usize >= FIND_CAP {
            return false;
        }
        buf[*len as usize] = b;
        *len += 1;
        true
    }

    /// 向当前焦点字段一次性追加完整文本，容量不足时原样保留。
    pub(crate) fn push_text(&mut self, text: &str) -> bool {
        let (buf, len) = if self.replace_mode && self.focus == 1 {
            (&mut self.rbuf, &mut self.rlen)
        } else {
            (&mut self.qbuf, &mut self.qlen)
        };
        let start = *len as usize;
        if text.len() > FIND_CAP - start {
            return false;
        }
        buf[start..start + text.len()].copy_from_slice(text.as_bytes());
        *len += text.len() as u8;
        true
    }

    /// 删除当前焦点字段最后一个完整字素簇。
    pub fn pop_char(&mut self) -> bool {
        let (buf, len) = if self.replace_mode && self.focus == 1 {
            (&mut self.rbuf, &mut self.rlen)
        } else {
            (&mut self.qbuf, &mut self.qlen)
        };
        if *len == 0 {
            return false;
        }
        let Ok(text) = core::str::from_utf8(&buf[..*len as usize]) else {
            return false;
        };
        *len = crate::grapheme::floor(text, text.len() - 1) as u8;
        true
    }

    /// 设置查询串（非法 UTF-8 部分忽略；超过上限截断）。
    pub fn set_query(&mut self, s: &str) {
        let cut = crate::grapheme::floor(s, FIND_CAP);
        self.qbuf[..cut].copy_from_slice(&s.as_bytes()[..cut]);
        self.qlen = cut as u8;
    }

    /// 清空查询串。
    pub fn clear_query(&mut self) {
        self.qlen = 0;
    }
}

impl Default for FindState {
    fn default() -> Self {
        Self::new()
    }
}

/// 标识符字节（ASCII 字母数字、下划线；非 ASCII 字节视作词内字符）。
fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii()
}

fn boundary_ok(hay: &str, s: usize, e: usize, opts: FindOptions) -> bool {
    if !crate::grapheme::is_boundary(hay, s) || !crate::grapheme::is_boundary(hay, e) {
        return false;
    }
    if !opts.whole_word {
        return true;
    }
    let bytes = hay.as_bytes();
    let before = s > 0 && is_word_byte(bytes[s - 1]);
    let after = e < bytes.len() && is_word_byte(bytes[e]);
    !before && !after
}

fn bytes_match(hay: &[u8], needle: &[u8], case_sensitive: bool) -> bool {
    if case_sensitive {
        hay == needle
    } else {
        hay.eq_ignore_ascii_case(needle)
    }
}

/// 在 `hay` 的 `[from, to)` 区间里按选项找 `needle` 第一次出现的位置（绝对字节偏移）。
pub fn find_forward_opts(
    hay: &str,
    needle: &str,
    from: usize,
    to: usize,
    opts: FindOptions,
) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let lo = from.min(hay.len());
    let hi = to.min(hay.len());
    if lo >= hi || !hay.is_char_boundary(lo) || !hay.is_char_boundary(hi) {
        return None;
    }
    let nb = needle.as_bytes();
    let n = nb.len();
    if opts.case_sensitive {
        let mut search = lo;
        while search + n <= hi {
            let rel = hay[search..hi].find(needle)?;
            let s = search + rel;
            let e = s + n;
            if boundary_ok(hay, s, e, opts) {
                return Some(s);
            }
            let ch_len = hay[s..].chars().next().map_or(1, char::len_utf8);
            search = s + ch_len;
        }
        return None;
    }
    for (rel, _) in hay[lo..].char_indices() {
        let s = lo + rel;
        let Some(e) = s.checked_add(n) else { break };
        if e > hi {
            break;
        }
        if !hay.is_char_boundary(e) || !bytes_match(&hay.as_bytes()[s..e], nb, false) {
            continue;
        }
        if boundary_ok(hay, s, e, opts) {
            return Some(s);
        }
    }
    None
}

/// 在 `hay` 的 `[from, to)` 区间里按选项找 `needle` 最后一次出现的位置。
pub fn find_backward_opts(
    hay: &str,
    needle: &str,
    from: usize,
    to: usize,
    opts: FindOptions,
) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let lo = from.min(hay.len());
    let hi = to.min(hay.len());
    if lo >= hi || !hay.is_char_boundary(lo) || !hay.is_char_boundary(hi) {
        return None;
    }
    let mut last = None;
    let mut pos = lo;
    while let Some(s) = find_forward_opts(hay, needle, pos, hi, opts) {
        last = Some(s);
        let ch_len = hay[s..].chars().next().map_or(1, char::len_utf8);
        let next = s + ch_len;
        if next <= pos {
            break;
        }
        pos = next;
    }
    last
}

/// 在 `hay` 的 `[from, to)` 区间里找 `needle` 第一次出现的位置（区分大小写精确子串）。
pub fn find_forward(hay: &str, needle: &str, from: usize, to: usize) -> Option<usize> {
    find_forward_opts(hay, needle, from, to, FindOptions::EXACT)
}

/// 在 `hay` 的 `[from, to)` 区间里找 `needle` 最后一次出现的位置（区分大小写精确子串）。
pub fn find_backward(hay: &str, needle: &str, from: usize, to: usize) -> Option<usize> {
    find_backward_opts(hay, needle, from, to, FindOptions::EXACT)
}

/// 按选项统计 `hay` 中非重叠匹配数（上限 `u16::MAX`）。
pub fn count_matches_opts(hay: &str, needle: &str, opts: FindOptions) -> u16 {
    if needle.is_empty() {
        return 0;
    }
    let mut n = 0u32;
    let mut from = 0usize;
    while let Some(s) = find_forward_opts(hay, needle, from, hay.len(), opts) {
        n = n.saturating_add(1);
        from = s + needle.len();
        if from > hay.len() || n >= u16::MAX as u32 {
            break;
        }
    }
    n.min(u16::MAX as u32) as u16
}

/// 统计 `hay` 中非重叠匹配数（区分大小写精确子串）。
pub fn count_matches(hay: &str, needle: &str) -> u16 {
    count_matches_opts(hay, needle, FindOptions::EXACT)
}

/// 按选项求单行内所有非重叠匹配的行内字节区间 `(start, end)`；返回写入个数。
pub fn line_matches_opts(
    line: &str,
    needle: &str,
    opts: FindOptions,
    out: &mut [(u16, u16)],
) -> usize {
    if needle.is_empty() || out.is_empty() {
        return 0;
    }
    let mut n = 0usize;
    let mut from = 0usize;
    while let Some(s) = find_forward_opts(line, needle, from, line.len(), opts) {
        let e = s + needle.len();
        out[n] = (s as u16, e as u16);
        n += 1;
        if n >= out.len() {
            break;
        }
        from = e;
    }
    n
}

/// 单行内所有非重叠匹配的行内字节区间 `(start, end)`（区分大小写精确子串）。
///
/// 用于绘制层逐可见行画匹配高亮，避免为整篇文档存一份匹配表。
pub fn line_matches(line: &str, needle: &str, out: &mut [(u16, u16)]) -> usize {
    line_matches_opts(line, needle, FindOptions::EXACT, out)
}
