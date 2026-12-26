//! 选区与光标位置：`anchor` 是固定端，`head` 是移动端（光标所在）。
//!
//! 对应 openidea / CodeMirror 的 `EditorSelection` 单区间形态（`anchor` + `head`），
//! 位置是字节偏移且始终位于 UTF-8 字符边界。

/// 单选区。`anchor == head` 即空选区（只有光标）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Selection {
    /// 固定端。
    pub anchor: u16,
    /// 移动端（光标）。
    pub head: u16,
}

impl Selection {
    /// 光标位置（空选区）。
    pub const fn caret(pos: u16) -> Self {
        Selection {
            anchor: pos,
            head: pos,
        }
    }

    /// 构造任意选区。
    pub const fn range(anchor: u16, head: u16) -> Self {
        Selection { anchor, head }
    }

    /// 有序区间 `(min, max)`。
    pub const fn ordered(&self) -> (u16, u16) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// 是否为空选区。
    pub const fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// 选中的字节数。
    pub const fn len(&self) -> u16 {
        let (a, b) = self.ordered();
        b - a
    }
}