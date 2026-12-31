//! 进程内剪贴板（固定容量）。对应 openidea 的编辑器剪贴板路径的最小形态。

/// 剪贴板最大字节数。
pub const CLIP_CAP: usize = 512;

/// 固定容量剪贴板文本。
pub struct Clip {
    buf: [u8; CLIP_CAP],
    len: u16,
}

impl Clip {
    /// 空剪贴板。
    pub const fn new() -> Self {
        Clip {
            buf: [0u8; CLIP_CAP],
            len: 0,
        }
    }

    /// 当前文本（非法/空时为 `""`）。
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }

    /// 完整写入才返回 true。编辑器复制、剪切失败时必须保留旧剪贴板。
    pub fn try_set(&mut self, s: &str) -> bool {
        if s.len() > CLIP_CAP {
            return false;
        }
        self.buf[..s.len()].copy_from_slice(s.as_bytes());
        self.len = s.len() as u16;
        true
    }

    /// 写入文本（按 UTF-8 字符边界截断到容量）；返回是否截断。
    pub fn set(&mut self, s: &str) -> bool {
        let mut n = s.len().min(CLIP_CAP);
        while n > 0 && !s.is_char_boundary(n) {
            n -= 1;
        }
        let truncated = n < s.len();
        self.buf[..n].copy_from_slice(&s.as_bytes()[..n]);
        self.len = n as u16;
        truncated
    }

    /// 追加一个 ASCII 字节（如换行），满则忽略；返回是否写入。
    pub fn push_byte(&mut self, b: u8) -> bool {
        let n = self.len as usize;
        if n >= CLIP_CAP {
            return false;
        }
        self.buf[n] = b;
        self.len = (n + 1) as u16;
        true
    }

    /// 追加文本（按 UTF-8 字符边界截断到剩余容量）；返回是否追加了内容。
    pub fn push_str(&mut self, s: &str) -> bool {
        let n = self.len as usize;
        if n >= CLIP_CAP {
            return false;
        }
        let mut take = s.len().min(CLIP_CAP - n);
        while take > 0 && !s.is_char_boundary(take) {
            take -= 1;
        }
        if take == 0 {
            return false;
        }
        self.buf[n..n + take].copy_from_slice(&s.as_bytes()[..take]);
        self.len = (n + take) as u16;
        true
    }

    /// 清空剪贴板文本。
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// 是否为空。
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for Clip {
    fn default() -> Self {
        Self::new()
    }
}
