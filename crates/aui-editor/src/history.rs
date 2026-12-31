//! 撤销 / 重做历史。
//!
//! 对应 openidea 编辑器（CodeMirror `history` + IDEA `UndoRedo`）的逆操作记录：
//! 每次替换记录 `pos + 被删字节 + 插入字节`，逆操作就是把两者换回来。
//! 固定容量栈与字节池（零堆）。提交前为整个操作留足空间，只按完整撤销组淘汰旧记录。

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
    active_group: u16,
    /// 当前文档已分配的最大修订号。撤销和重做只改变 rev，不回退此计数。
    last_rev: u32,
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
            active_group: 0,
            last_rev: 0,
            rev: 0,
            saved_rev: 0,
        }
    }

    /// 原地重置为新建状态，避免构造大临时值。
    pub fn reset(&mut self) {
        self.len = 0;
        self.cursor = 0;
        self.arena_used = 0;
        self.active_group = 0;
        self.last_rev = 0;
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

    /// 整个操作必须可记录。检查失败时连重做分支也不能丢弃。
    pub fn fits(&self, count: usize, bytes: usize) -> bool {
        count <= UNDO_CAP && bytes <= HIST_ARENA && self.last_rev.checked_add(count as u32).is_some()
    }

    /// 只在所有预检通过后调用。有效记录在字节池里始终连续。
    fn reserve(&mut self, count: usize, bytes: usize) {
        debug_assert!(self.fits(count, bytes));
        let end = self.cursor as usize;
        if self.can_redo() {
            self.arena_used = self.entries[end].removed_off;
            self.len = self.cursor;
        }
        let used = self.arena_used as usize;
        if end + count <= UNDO_CAP && used + bytes <= HIST_ARENA {
            return;
        }
        // 条数满时仍至少释放四分之一。跳过同一组的全部记录，避免只撤销后半组。
        let min_drop = if end + count > UNDO_CAP { end / 4 } else { 0 };
        let mut drop = 0;
        while drop < end {
            let entry = self.entries[drop];
            if drop >= min_drop && end - drop + count <= UNDO_CAP
                && used - entry.removed_off as usize + bytes <= HIST_ARENA
            {
                break;
            }
            drop += 1;
            while entry.group != 0 && drop < end && self.entries[drop].group == entry.group {
                drop += 1;
            }
        }
        let offset = if drop == end { used } else { self.entries[drop].removed_off as usize };
        self.arena.copy_within(offset..used, 0);
        self.entries.copy_within(drop..end, 0);
        self.len = (end - drop) as u8;
        self.cursor = self.len;
        self.arena_used = (used - offset) as u16;
        for e in &mut self.entries[..self.len as usize] {
            e.removed_off -= offset as u16;
            e.inserted_off -= offset as u16;
        }
    }

    pub fn begin_group(&mut self, count: usize, bytes: usize) {
        self.reserve(count, bytes);
        // 只有相邻记录会比较组号，和上一组不同即可，不依赖可回绕的全局序号。
        self.active_group = if self.len > 0 && self.entries[self.len as usize - 1].group == 1 {
            2
        } else {
            1
        };
    }

    /// 结束撤销组。
    pub fn end_group(&mut self) {
        self.active_group = 0;
    }

    /// 尝试把当前单字符输入并入上一条输入记录；成功时返回 `true`（调用方不再压新记录）。
    fn coalesce_insert(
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

    /// 仅在 fits 通过后提交。组合命令在第一条之前已经预留了整组的空间。
    pub fn record(
        &mut self,
        pos: usize,
        removed: &[u8],
        inserted: &[u8],
        sel_before: Selection,
        sel_after: Selection,
        kind: u8,
    ) {
        let rev_before = self.rev;
        let rev_after = self.last_rev + 1;
        if kind == KIND_INSERT && removed.is_empty() && inserted.len() == 1
            && self.coalesce_insert(pos, inserted[0], sel_before, sel_after, rev_after)
        {
            self.last_rev = rev_after;
            self.rev = rev_after;
            return;
        }
        if self.active_group == 0 {
            self.reserve(1, removed.len() + inserted.len());
        }
        let removed_off = self.arena_used;
        self.arena[removed_off as usize..removed_off as usize + removed.len()]
            .copy_from_slice(removed);
        self.arena_used += removed.len() as u16;
        let inserted_off = self.arena_used;
        self.arena[inserted_off as usize..inserted_off as usize + inserted.len()]
            .copy_from_slice(inserted);
        self.arena_used += inserted.len() as u16;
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
            group: self.active_group,
            kind,
        };
        self.len += 1;
        self.cursor = self.len;
        self.last_rev = rev_after;
        self.rev = rev_after;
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
