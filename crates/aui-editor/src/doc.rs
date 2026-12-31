//! 文档模型：固定容量 UTF-8 字节缓冲 + 逻辑行 / 行列换算。
//!
//! 对应 openidea `src/editor/core/model/document.ts` 的最小内核部分：
//! 文本只认 `\n` 分行（LF），所有位置都是字节偏移且保证落在 UTF-8 字符边界上。

use crate::grapheme::{ceil, floor, graphemes, is_boundary};

/// 文档缓冲最大字节数。与旧编辑器 `ED_BUF=384` 相比可容纳真实文本片段。
pub const BUF_CAP: usize = 8192;

/// 纯文本缓冲。`len` 恒为合法 UTF-8 字节数。
pub struct Document {
    pub(crate) buf: [u8; BUF_CAP],
    pub(crate) len: u16,
}

impl Document {
    /// 空文档。
    pub const fn new() -> Self {
        Document {
            buf: [0u8; BUF_CAP],
            len: 0,
        }
    }

    /// 原地覆盖文本（不构造 8 KiB 的 `Document` 临时值，避免启动栈被打穿）。
    pub fn set_text(&mut self, s: &str) {
        let n = floor(s, BUF_CAP);
        self.buf[..n].copy_from_slice(&s.as_bytes()[..n]);
        self.len = n as u16;
    }

    /// 从文本构造；超过容量时按扩展字素簇边界截断。
    pub fn from_text(s: &str) -> Self {
        let mut d = Document::new();
        d.set_text(s);
        d
    }

    /// 整篇文本（始终是合法 UTF-8）。
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }

    /// 字节长度。
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// 是否为空。
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 字符数（UTF-8 标量个数）。
    pub fn char_count(&self) -> usize {
        self.text().chars().count()
    }

    /// 逻辑行数（至少 1；末尾换行会产生一个空行）。
    pub fn line_count(&self) -> usize {
        let mut n = 1usize;
        for &b in &self.buf[..self.len as usize] {
            if b == b'\n' {
                n += 1;
            }
        }
        n
    }

    /// 第 `line` 行起点字节偏移（越界返回 `len`）。
    pub fn line_start(&self, line: usize) -> usize {
        if line == 0 {
            return 0;
        }
        let mut n = 0usize;
        let mut i = 0usize;
        while i < self.len as usize {
            if self.buf[i] == b'\n' {
                n += 1;
                if n == line {
                    return i + 1;
                }
            }
            i += 1;
        }
        self.len as usize
    }

    /// 第 `line` 行内容区间 `[start, end)`（`end` 不含换行符）。
    pub fn line_bounds(&self, line: usize) -> (usize, usize) {
        if line >= self.line_count() {
            return (self.len as usize, self.len as usize);
        }
        let start = self.line_start(line);
        let mut end = start;
        while end < self.len as usize && self.buf[end] != b'\n' {
            end += 1;
        }
        (start, end)
    }

    /// 第 `line` 行文本（不含换行；越界返回空串）。
    pub fn line(&self, line: usize) -> &str {
        let (s, e) = self.line_bounds(line);
        core::str::from_utf8(&self.buf[s..e]).unwrap_or("")
    }

    /// `bytes` 所在行号（0 基，越界夹到 `len`）。`\n` 属于上一行的末尾。
    pub fn line_of(&self, pos: usize) -> usize {
        let p = pos.min(self.len as usize);
        let mut line = 0usize;
        let mut i = 0usize;
        while i < p {
            if self.buf[i] == b'\n' {
                line += 1;
            }
            i += 1;
        }
        line
    }

    /// 字节偏移在所在行内的字素簇列号（0 基）。
    pub fn col_of(&self, pos: usize) -> usize {
        let p = floor(self.text(), pos);
        let ls = self.line_start(self.line_of(p));
        graphemes(&self.text()[ls..p]).count()
    }

    /// 第 `line` 行、视觉列 `col`（Tab 按 4 列展开）对应的字节偏移。
    pub fn byte_at_col(&self, line: usize, col: usize) -> usize {
        let (s, e) = self.line_bounds(line);
        let text = self.text();
        let mut c = 0usize;
        let mut i = s;
        let e = floor(text, e); // CRLF 内部不能停留。
        for cluster in graphemes(&text[s..e]) {
            if c >= col {
                return i;
            }
            if cluster == "\t" {
                let next_stop = (c / 4 + 1) * 4;
                if col < next_stop {
                    return i;
                }
                c = next_stop;
            } else {
                c += 1;
            }
            i += cluster.len();
        }
        e
    }

    /// 字节偏移在行内的视觉列（Tab 按 4 列展开）。
    pub fn visual_col(&self, pos: usize) -> usize {
        let p = floor(self.text(), pos);
        let ls = self.line_start(self.line_of(p));
        let mut c = 0usize;
        for cluster in graphemes(&self.text()[ls..p]) {
            if cluster == "\t" {
                c = (c / 4 + 1) * 4;
            } else {
                c += 1;
            }
        }
        c
    }

    /// `line` 行前导空白（空格/制表符）的字节长度（不含换行）。
    pub fn indent_bytes(&self, line: usize) -> usize {
        let (s, e) = self.line_bounds(line);
        let mut i = s;
        while i < e && (self.buf[i] == b' ' || self.buf[i] == b'\t') {
            i += 1;
        }
        i - s
    }

    /// 上一个默认扩展字素簇边界。
    pub fn prev_boundary(&self, pos: usize) -> usize {
        floor(self.text(), pos.min(self.len()).saturating_sub(1))
    }

    /// 下一个默认扩展字素簇边界。
    pub fn next_boundary(&self, pos: usize) -> usize {
        ceil(self.text(), pos.saturating_add(1))
    }

    /// `pos` 是否在默认扩展字素簇边界上。
    pub fn is_boundary(&self, pos: usize) -> bool {
        is_boundary(self.text(), pos)
    }

    /// 取 `pos` 处字符（`pos == len` 返回 `None`）。
    pub fn char_at(&self, pos: usize) -> Option<char> {
        if pos >= self.len as usize {
            return None;
        }
        self.text().get(pos..)?.chars().next()
    }

    /// 取 `pos` 前一个字素簇的起点及其首个标量，供按词移动分类。
    pub fn char_before(&self, pos: usize) -> Option<(usize, char)> {
        if pos == 0 {
            return None;
        }
        let prev = self.prev_boundary(pos);
        self.text()[prev..].chars().next().map(|c| (prev, c))
    }

    /// 把 `[at, at+del)` 替换为 `ins`；容量/边界不符时返回 `false`（不做任何修改）。
    pub(crate) fn splice(&mut self, at: usize, del: usize, ins: &[u8]) -> bool {
        let len = self.len as usize;
        // 撤销插入的组合符需要拆开刚刚合并的字素簇，因此按原始 UTF-8 偏移重放。
        if at > len || del > len - at || !self.text().is_char_boundary(at) {
            return false;
        }
        let del_end = at + del;
        if !self.text().is_char_boundary(del_end) {
            return false;
        }
        if core::str::from_utf8(ins).is_err() {
            return false;
        }
        let new_len = len - del + ins.len();
        if new_len > BUF_CAP {
            return false;
        }
        self.splice_validated(at, del, ins);
        true
    }

    /// 单次编辑或整组编辑已校验 UTF-8、范围与容量后，提交不再有失败分支。
    pub(crate) fn splice_validated(&mut self, at: usize, del: usize, ins: &[u8]) {
        let len = self.len();
        let del_end = at + del;
        let new_len = len - del + ins.len();
        debug_assert!(del_end <= len && self.text().is_char_boundary(at)
            && self.text().is_char_boundary(del_end));
        debug_assert!(new_len <= BUF_CAP && core::str::from_utf8(ins).is_ok());
        // 先腾出/移开尾部，再写入插入内容（copy_within 按 memmove 处理重叠）。
        self.buf.copy_within(del_end..len, at + ins.len());
        self.buf[at..at + ins.len()].copy_from_slice(ins);
        self.len = new_len as u16;
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}
