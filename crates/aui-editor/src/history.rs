//! 撤销 / 重做历史。
//!
//! 对应 openidea 编辑器（CodeMirror `history` + IDEA `UndoRedo`）的逆操作记录：
//! 每次替换记录 `pos + 被删字节 + 插入字节`，逆操作就是把两者换回来。
//! 历史以固定环形栈 + 固定字节池保存（零堆）；字节池满时清空历史（不膨胀内存）。

use crate::selection::Selection;

/// 最多保存的撤销记录条数。
pub const UNDO_CAP: usize = 96;
/// 被删 / 插入字节池容量。
pub const HIST_ARENA: usize = 2048;
/// 连续输入合并的最长字节数。
pub const COALESCE_MAX: u16 = 64;

/// 普通编辑（不可与上一次输入合并）。
pub(crate) const KIND_OTHER: u8 = 0;
/// 单字符输入（可合并）。
pub(crate) const KIND_INSERT: u8 = 1;

/// 一条历史记录：在 `pos` 处把 `removed` 替换成了 `inserted`。
#[derive(Clone, Copy)]
pub(crate) struct HistEntry {
    pub pos: u16,
    pub removed_off: u16,
    pub removed_len: u16,
    pub inserted_off: u16,
    pub inserted_len: u16,
    pub sel_before: Selection,
    pub sel_after: Selection,
    pub rev_before: u32,
    pub rev_after: u32,
    pub group: u16,
    pub kind: u8,
}

pub(crate) struct History {
    entries: [HistEntry; UNDO_CAP],
    /// 已有效条数（含可重做的）。
    pub len: u8,
    /// `entries[..cursor)` 可撤销，`entries[cursor..len)` 可重做。
    pub cursor: u8,
    pub arena: [u8; HIST_ARENA],
    pub arena_used: u16,
    next_group: u16,
    active_group: u16,
    /// 修订号：任何内容变化 +1（撤销/重做回退到记录的旧值），用于未保存标记。
    pub rev: u32,
    pub saved_rev: u32,
}

impl History {
    pub const fn new() -> Self {
        History {
            entries: [HistEntry {
                pos: 0,
                removed_off: 0,
                removed_len: 0,
                inserted_off: 0,
                inserted_len: 0,
                sel_before: Selection::caret(0),
                sel_after: Selection::caret(0),
                rev_before: 0,
                rev_after: 0,
                group: 0,
                kind: 0,
            }; UNDO_CAP],
            len: 0,
            cursor: 0,
            arena: [0u8; HIST_ARENA],
            arena_used: 0,
            next_group: 1,
            active_group: 0,
            rev: 0,
            saved_rev: 0,
        }
    }

    /// 清空可撤销/可重做记录与字节池（修订号不动：已修改状态仍由 `rev` 判定）。
    pub fn clear(&mut self) {
        self.len = 0;
        self.cursor = 0;
        self.arena_used = 0;
        self.active_group = 0;
    }

    /// 原地重置为新建状态（避免在启动路径上构造 6 KiB 的 `History` 临时值）。
    pub fn reset(&mut self) {
        self.clear();
        self.next_group = 1;
        self.rev = 0;
        self.saved_rev = 0;
    }

    /// 当前是否已修改（与最近保存点的修订号不同）。
    pub fn dirty(&self) -> bool {
        self.rev != self.saved_rev
    }

    /// 记录保存点。
    pub fn mark_saved(&mut self) {
        self.saved_rev = self.rev;
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor < self.len
    }

    /// 开始一个撤销组（组内多次编辑一次撤销）。
    pub fn begin_group(&mut self) {
        if self.active_group == 0 {
            self.active_group = self.next_group;
            self.next_group = self.next_group.wrapping_add(1).max(1);
        }
    }

    /// 结束撤销组。
    pub fn end_group(&mut self) {
        self.active_group = 0;
    }

    fn entry_group(&self) -> u16 {
        self.active_group
    }

    /// 尝试把当前单字符输入并入上一条输入记录；成功时返回 `true`（调用方不再压新记录）。
    #[allow(clippy::too_many_arguments)]
    pub fn coalesce_insert(
        &mut self,
        at: usize,
        byte: u8,
        sel_before: Selection,
        sel_after: Selection,
        rev_after: u32,
    ) -> bool {
        if self.active_group != 0 || self.cursor == 0 || self.cursor != self.len {
            return false;
        }
        let e = &mut self.entries[(self.cursor - 1) as usize];
        if e.kind != KIND_INSERT || e.group != 0 {
            return false;
        }
        // 上一条记录之后就是保存点：不能让新输入吞掉保存点，否则撤销跳过保存点后
        // 修订号无法回到 saved_rev，未保存圆点会误留。
        if e.rev_after == self.saved_rev {
            return false;
        }
        if byte == b'\n' || e.inserted_len >= COALESCE_MAX {
            return false;
        }
        if e.sel_after != Selection::caret(e.pos + e.inserted_len) {
            return false;
        }
        if sel_before != Selection::caret(at as u16) || at != (e.pos + e.inserted_len) as usize {
            return false;
        }
        if e.inserted_off + e.inserted_len != self.arena_used {
            return false;
        }
        if (self.arena_used as usize) >= HIST_ARENA {
            return false;
        }
        self.arena[self.arena_used as usize] = byte;
        self.arena_used += 1;
        e.inserted_len += 1;
        e.sel_after = sel_after;
        e.rev_after = rev_after;
        true
    }

    /// 追加一条记录。字节池不够时先清空历史再试；仍不够（单次编辑过大）返回 `false`。
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        pos: usize,
        removed: &[u8],
        inserted: &[u8],
        sel_before: Selection,
        sel_after: Selection,
        rev_before: u32,
        rev_after: u32,
        kind: u8,
    ) -> bool {
        let need = removed.len() + inserted.len();
        if need > HIST_ARENA {
            // 单条记录超过字节池：不记历史，编辑照常生效。
            return false;
        }
        if self.cursor < self.len {
            self.len = self.cursor;
        }
        // 条数满：丢掉最旧的四分之一并就地压缩字节池（保持剩余记录可撤销）。
        if self.len as usize >= UNDO_CAP {
            let drop = (self.len as usize / 4).max(1);
            let keep = self.len as usize - drop;
            let mut write = 0usize;
            for i in 0..keep {
                let old = self.entries[drop + i];
                let ro = old.removed_off as usize;
                let rl = old.removed_len as usize;
                let io = old.inserted_off as usize;
                let il = old.inserted_len as usize;
                let mut e = old;
                e.removed_off = write as u16;
                if rl > 0 {
                    self.arena.copy_within(ro..ro + rl, write);
                }
                write += rl;
                e.inserted_off = write as u16;
                if il > 0 {
                    self.arena.copy_within(io..io + il, write);
                }
                write += il;
                self.entries[i] = e;
            }
            self.arena_used = write as u16;
            self.len = keep as u8;
            self.cursor = self.len;
        }
        if self.arena_used as usize + need > HIST_ARENA {
            self.clear();
        }
        let removed_off = self.arena_used;
        self.arena[removed_off as usize..removed_off as usize + removed.len()]
            .copy_from_slice(removed);
        self.arena_used += removed.len() as u16;
        let inserted_off = self.arena_used;
        self.arena[inserted_off as usize..inserted_off as usize + inserted.len()]
            .copy_from_slice(inserted);
        self.arena_used += inserted.len() as u16;
        let group = self.entry_group();
        self.entries[self.len as usize] = HistEntry {
            pos: pos as u16,
            removed_off,
            removed_len: removed.len() as u16,
            inserted_off,
            inserted_len: inserted.len() as u16,
            sel_before,
            sel_after,
            rev_before,
            rev_after,
            group,
            kind,
        };
        self.len += 1;
        self.cursor = self.len;
        true
    }

    /// 弹出一条撤销记录（`cursor` 前移）。
    pub fn pop_undo(&mut self) -> Option<HistEntry> {
        if self.cursor == 0 {
            return None;
        }
        self.cursor -= 1;
        Some(self.entries[self.cursor as usize])
    }

    /// 取出一条重做记录（`cursor` 后移）。
    pub fn pop_redo(&mut self) -> Option<HistEntry> {
        if self.cursor >= self.len {
            return None;
        }
        let e = self.entries[self.cursor as usize];
        self.cursor += 1;
        Some(e)
    }

    /// 下一次撤销/重做是否仍属于同一撤销组。
    pub fn same_group_undo(&self, group: u16) -> bool {
        group != 0 && self.cursor > 0 && self.entries[(self.cursor - 1) as usize].group == group
    }

    /// 下一次重做是否仍属于同一撤销组。
    pub fn same_group_redo(&self, group: u16) -> bool {
        group != 0 && self.cursor < self.len && self.entries[self.cursor as usize].group == group
    }
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}