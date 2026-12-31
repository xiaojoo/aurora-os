//! 编辑器主体：光标/选区、编辑命令、撤销重做、剪贴板、查找替换与键位分派。
//!
//! 功能对应 openidea `src/editor/core` 的编辑器基本能力（不含 Git/VCS、LSP、插件）：
//! - `document.ts` / `slot.ts`：文档模型；
//! - `cm/editing.ts` + `cm/smartKeys.ts`：按词移动/删除、复制行、移动行、回车自动缩进；
//! - `cm/caretCommands.ts`：行首/行尾/文档首尾/翻页与目标列；
//! - `cm/find.ts` + `view/FindBar.tsx`：查找替换与匹配计数；
//! - `view/StatusItems.tsx`：行列、选区、编码/换行等信息来源。

use crate::clipboard::{Clip, CLIP_CAP};
use crate::doc::{Document, BUF_CAP};
use crate::find::{
    count_matches_opts, find_backward_opts, find_forward_opts, FindState, FIND_CAP,
};
use crate::history::{History, KIND_INSERT, KIND_OTHER, UNDO_CAP};
use crate::paged::{PageRequest, PagedState};
use crate::save::SaveState;
use crate::selection::Selection;

/// 内核键盘驱动 UI 键槽编码：方向键/导航键基址。
pub const UI_UP: u8 = 0x80;
/// ↓
pub const UI_DOWN: u8 = 0x81;
/// ←
pub const UI_LEFT: u8 = 0x82;
/// →
pub const UI_RIGHT: u8 = 0x83;
/// Home
pub const UI_HOME: u8 = 0x84;
/// End
pub const UI_END: u8 = 0x85;
/// PageUp
pub const UI_PAGE_UP: u8 = 0x86;
/// PageDown
pub const UI_PAGE_DOWN: u8 = 0x87;
/// Delete
pub const UI_DELETE: u8 = 0x88;
/// Shift 修饰位（与键值按位或）。
pub const UI_SHIFT: u8 = 0x10;
/// Ctrl 修饰位（与键值按位或）。
pub const UI_CTRL: u8 = 0x20;

/// 表示“没有目标列”的哨兵值（垂直移动时重新读取当前列）。
const NO_GOAL: u16 = u16::MAX;

/// 缩进单位（4 空格；与 openidea 默认 `indent unit` 一致）。
pub const INDENT: usize = 4;
/// 一次编辑使用的制表位宽度。
pub const TAB_STOP: usize = 4;
/// 单次行操作（复制行/移动行）允许的最大字节数（临时栈缓冲上限）。
const LINE_OP_CAP: usize = 512;

/// 文本编辑器内核。
pub struct Editor {
    pub(crate) doc: Document,
    pub(crate) sel: Selection,
    goal_col: u16,
    pub(crate) hist: History,
    pub(crate) save: SaveState,
    /// 进程内剪贴板（Ctrl+C/X/V）。
    pub clip: Clip,
    /// 查找/替换面板状态。
    pub find: FindState,
    /// 首行可见行号（滚动偏移）。
    pub scroll: u16,
    /// 翻页键一次移动的行数（由宿主按窗口高度设置）。
    pub page_rows: u16,
    /// 一次性状态提示（缓冲区满/未找到/已保存等）。
    pub notice: Option<&'static str>,
    /// 大文件只读分页窗口状态（`active=false` 时走完整文档模型）。
    pub(crate) paged: PagedState,
}

impl Editor {    /// 空编辑器（编译期常量）：`Desktop` 初始化时直接内联到目标字段，
    /// 避免 debug 构建在启动栈上再复制一份 14 KiB 的 `EditorState` 临时值。
    pub const EMPTY: Self = Editor {
        doc: Document::new(),
        sel: Selection::caret(0),
        goal_col: NO_GOAL,
        hist: History::new(),
        save: SaveState::EMPTY,
        clip: Clip::new(),
        find: FindState::new(),
        scroll: 0,
        page_rows: 12,
        notice: None,
        paged: PagedState::INACTIVE,
    };

    /// 原地重置为指定文本，避免返回大结构体临时值。
    pub fn load_text(&mut self, s: &str) {
        self.save = SaveState::EMPTY;
        self.doc.set_text(s);
        let end = self.doc.len() as u16;
        self.sel = Selection::caret(end);
        self.goal_col = NO_GOAL;
        self.hist.reset();
        self.clip.clear();
        self.find = FindState::new();
        self.scroll = 0;
        self.page_rows = 12;
        self.notice = None;
        self.paged = PagedState::INACTIVE;
    }

    /// 空文档编辑器（光标在 0）。
    pub fn new() -> Self {
        Self::from_text("")
    }

    /// 以给定文本构造，光标位于文末（沿用旧 AUI 编辑器打开演示文档的落点）。
    pub fn from_text(s: &str) -> Self {
        let doc = Document::from_text(s);
        let end = doc.len() as u16;
        Editor {
            doc,
            sel: Selection::caret(end),
            goal_col: NO_GOAL,
            hist: History::new(),
            save: SaveState::EMPTY,
            clip: Clip::new(),
            find: FindState::new(),
            scroll: 0,
            page_rows: 12,
            notice: None,
            paged: PagedState::INACTIVE,
        }
    }

    // -----------------------------------------------------------------------
    // 大文件只读分页窗口
    // -----------------------------------------------------------------------

    /// 是否处于大文件只读分页模式。
    pub fn is_paged(&self) -> bool {
        self.paged.active
    }

    fn edit_blocked(&mut self) -> bool {
        if self.paged.active {
            self.notice = Some("大文件只读浏览：不能编辑");
            true
        } else {
            false
        }
    }

    /// 打开一个大文件窗口：`contents` 为本页缓存（最多 `BUF_CAP` 字节，合法 UTF-8）。
    ///
    /// 调用方保证 `base + contents.len() <= size` 且 `base` 落在行边界；`line_base`
    /// 只在 `lines_known=true` 时可信。本次加载会重置选区/撤销/剪贴板/查找。
    pub fn load_paged_window(
        &mut self,
        contents: &str,
        base: u32,
        line_base: u32,
        lines_known: bool,
        size: u32,
        at_eof: bool,
    ) {
        self.save = SaveState::EMPTY;
        self.doc.set_text(contents);
        self.sel = Selection::caret(0);
        self.goal_col = NO_GOAL;
        self.hist.reset();
        self.clip.clear();
        self.find = FindState::new();
        self.paged.reset(size, base, line_base, lines_known, at_eof);
        self.scroll = 0;
        self.notice = None;
    }

    /// 应用宿主读回的一页；回退页滚到页尾，其余按 `scroll_to_end` 决定。
    #[allow(clippy::too_many_arguments)]
    pub fn apply_paged_window(
        &mut self,
        contents: &str,
        base: u32,
        line_base: u32,
        lines_known: bool,
        size: u32,
        at_eof: bool,
        back: bool,
        scroll_to_end: bool,
    ) {
        self.save = SaveState::EMPTY;
        self.doc.set_text(contents);
        let total = self.doc.line_count();
        self.paged
            .set_window(size, base, line_base, lines_known, at_eof);
        self.sel = Selection::caret(0);
        self.goal_col = NO_GOAL;
        self.find = FindState::new();
        let rows = self.page_rows.max(1) as usize;
        self.scroll = if back || scroll_to_end {
            total.saturating_sub(rows) as u16
        } else {
            0
        };
        self.notice = None;
    }

    /// 分页模式下取走宿主需要读取的下一页请求。
    pub fn take_paged_request(&mut self) -> Option<PageRequest> {
        self.paged.take_request()
    }

    /// 当前窗口在文件内的起始字节偏移。
    pub fn paged_base(&self) -> u32 {
        self.paged.base
    }

    /// 当前文件总字节数。
    pub fn paged_size(&self) -> u32 {
        self.paged.size
    }

    /// 当前分页窗口是否已经到文件末尾（状态栏进度到 100% 的判据）。
    pub fn paged_at_eof(&self) -> bool {
        self.paged.active && self.paged.at_eof
    }

    /// 当前窗口首行绝对行号（0 基）；行号不可信时返回 `None`。
    pub fn paged_line_base(&self) -> Option<u32> {
        if self.paged.lines_known {
            Some(self.paged.line_base)
        } else {
            None
        }
    }

    /// 分页窗口内滚动 `delta` 行；越界时挂起上一页/下一页请求。
    fn paged_scroll(&mut self, delta: i32) -> bool {
        let total = self.doc.line_count() as i32;
        let cur = self.scroll as i32;
        let target = cur + delta;
        if target < 0 {
            if self.paged.base == 0 {
                if self.scroll == 0 {
                    return false;
                }
                self.scroll = 0;
                return true;
            }
            if let Some((base, line_base, lines_known)) = self.paged.pop_mark() {
                self.paged.request(PageRequest {
                    offset: base,
                    line_base,
                    lines_known,
                    back: true,
                    align_start: false,
                    scroll_to_end: false,
                });
            } else {
                self.paged.request(PageRequest::FIRST);
            }
            return true;
        }
        if target >= total {
            if self.paged.at_eof {
                let max = total.saturating_sub(1) as u16;
                if self.scroll == max {
                    return false;
                }
                self.scroll = max;
                return true;
            }
            self.paged
                .push_mark(self.paged.base, self.paged.line_base, self.paged.lines_known);
            self.paged.request(PageRequest {
                offset: self.paged.base.saturating_add(self.doc.len() as u32),
                line_base: self.paged.line_base.saturating_add(total as u32),
                lines_known: self.paged.lines_known,
                back: false,
                align_start: false,
                scroll_to_end: false,
            });
            return true;
        }
        let next = target as u16;
        if next == self.scroll {
            return false;
        }
        self.scroll = next;
        true
    }

    /// Ctrl+Home：回到文件首页。
    fn paged_home(&mut self) -> bool {
        if self.paged.base == 0 {
            if self.scroll == 0 {
                return false;
            }
            self.scroll = 0;
            return true;
        }
        self.paged.request(PageRequest::FIRST);
        true
    }

    /// Ctrl+End：请求文件尾一页，加载后滚到底部。
    fn paged_end(&mut self) -> bool {
        if self.paged.at_eof {
            let max = self.doc.line_count().saturating_sub(self.page_rows.max(1) as usize) as u16;
            if self.scroll == max {
                return false;
            }
            self.scroll = max;
            return true;
        }
        let start = self.paged.size.saturating_sub(BUF_CAP as u32);
        self.paged.request(PageRequest {
            offset: start,
            line_base: 0,
            lines_known: false,
            back: false,
            align_start: start > 0,
            scroll_to_end: true,
        });
        true
    }

    // -----------------------------------------------------------------------
    // 只读查询（绘制层 / 状态栏）
    // -----------------------------------------------------------------------

    /// 全文。
    pub fn text(&self) -> &str {
        self.doc.text()
    }

    /// 字节长度。
    pub fn byte_len(&self) -> usize {
        self.doc.len()
    }

    /// 字符数（UTF-8 标量个数）。
    pub fn char_count(&self) -> usize {
        self.doc.char_count()
    }

    /// 逻辑行数（至少 1）。
    pub fn line_count(&self) -> usize {
        self.doc.line_count()
    }

    /// 第 `idx` 行文本（不含换行）。
    pub fn line(&self, idx: usize) -> &str {
        self.doc.line(idx)
    }

    /// 第 `line` 行内容字节区间 `[start, end)`。
    pub fn line_bounds(&self, line: usize) -> (usize, usize) {
        self.doc.line_bounds(line)
    }

    /// 第 `line` 行起点字节偏移。
    pub fn line_start(&self, line: usize) -> usize {
        self.doc.line_start(line)
    }

    /// 当前选区。
    pub fn selection(&self) -> Selection {
        self.sel
    }

    /// 光标所在字节偏移（`selection().head`）。
    pub fn cursor(&self) -> u16 {
        self.sel.head
    }

    /// 光标所在行（0 基）。
    pub fn cursor_line(&self) -> usize {
        self.doc.line_of(self.sel.head as usize)
    }

    /// 光标所在行的字符列（0 基）。
    pub fn cursor_col(&self) -> usize {
        self.doc.col_of(self.sel.head as usize)
    }

    /// 光标所在行的 1 基（行, 列），供状态栏显示。
    pub fn cursor_line_col_1(&self) -> (usize, usize) {
        (
            self.cursor_line() + 1,
            self.doc.col_of(self.sel.head as usize) + 1,
        )
    }

    /// 选区字节长度。
    pub fn selection_len(&self) -> u16 {
        self.sel.len()
    }

    /// 选中的文本（空选区返回 `""`）。
    pub fn selected_text(&self) -> &str {
        let (a, b) = self.sel.ordered();
        let s = self.doc.text();
        let (a, b) = (a as usize, b as usize);
        if a <= b && b <= s.len() && s.is_char_boundary(a) && s.is_char_boundary(b) {
            &s[a..b]
        } else {
            ""
        }
    }

    /// 是否已修改（与最近保存点比较）。
    pub fn is_dirty(&self) -> bool {
        self.hist.dirty()
    }

    /// 是否可撤销。
    pub fn can_undo(&self) -> bool {
        self.hist.can_undo()
    }

    /// 是否可重做。
    pub fn can_redo(&self) -> bool {
        self.hist.can_redo()
    }

    /// 第 `line` 行、视觉列 `col` 处的字节偏移（鼠标命中用）。
    pub fn pos_at_col(&self, line: usize, col: usize) -> usize {
        self.doc.byte_at_col(line, col)
    }

    /// 把位置夹到 `[0, len]` 并向左吸附到字素簇边界。
    fn snap(&self, pos: usize) -> u16 {
        crate::grapheme::floor(self.doc.text(), pos) as u16
    }

    /// 编辑可能让左右两侧合为一簇。保留历史的原始字节区间，光标吸附到新簇末尾。
    fn restore_after_edit(&mut self, after: Selection) {
        let end = |p: u16| crate::grapheme::ceil(self.doc.text(), p as usize) as u16;
        self.sel = Selection::range(end(after.anchor), end(after.head));
    }

    // -----------------------------------------------------------------------
    // 滚动
    // -----------------------------------------------------------------------

    /// 滚轮滚动（正 = 向上回看，首行行号减小）。
    pub fn scroll_by(&mut self, delta: i32, visible: u16) -> bool {
        if self.paged.active {
            self.page_rows = visible.max(1);
            return self.paged_scroll(-delta);
        }
        let max = self.doc.line_count().saturating_sub(visible.max(1) as usize) as i32;
        let next = (self.scroll as i32 - delta).clamp(0, max) as u16;
        let changed = next != self.scroll;
        self.scroll = next;
        changed
    }

    /// 按可见行数夹紧滚动偏移。
    pub fn clamp_scroll(&mut self, visible: u16) {
        if self.paged.active {
            let max = self
                .doc
                .line_count()
                .saturating_sub(visible.max(1) as usize);
            if self.scroll as usize > max {
                self.scroll = max as u16;
            }
            return;
        }
        let max = self
            .doc
            .line_count()
            .saturating_sub(visible.max(1) as usize);
        if self.scroll as usize > max {
            self.scroll = max as u16;
        }
    }

    /// 把光标行带入视口并夹紧滚动。
    pub fn ensure_cursor_visible(&mut self, visible: u16) {
        if self.paged.active {
            self.clamp_scroll(visible);
            return;
        }
        let vis = visible.max(1) as usize;
        let cur = self.doc.line_of(self.sel.head as usize);
        if cur < self.scroll as usize {
            self.scroll = cur as u16;
        }
        if cur >= self.scroll as usize + vis {
            self.scroll = (cur + 1 - vis) as u16;
        }
        self.clamp_scroll(vis as u16);
    }

    // -----------------------------------------------------------------------
    // 光标与选区移动
    // -----------------------------------------------------------------------

    /// 直接设置光标位置（鼠标单击）。
    pub fn set_caret(&mut self, pos: usize) {
        let p = self.snap(pos);
        self.sel = Selection::caret(p);
        self.goal_col = NO_GOAL;
        self.notice = None;
    }

    /// 保持锚点、把选区头移到 `pos`（鼠标拖动 / Shift+点击）。
    pub fn extend_to(&mut self, pos: usize) {
        self.sel.head = self.snap(pos);
        self.goal_col = NO_GOAL;
        self.notice = None;
    }

    /// 设置任意选区。
    pub fn set_selection(&mut self, anchor: usize, head: usize) {
        self.sel = Selection::range(self.snap(anchor), self.snap(head));
        self.goal_col = NO_GOAL;
        self.notice = None;
    }

    /// 全选（Ctrl+A）。
    pub fn select_all(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let end = self.doc.len() as u16;
        let next = Selection::range(0, end);
        let changed = next != self.sel;
        self.sel = next;
        self.goal_col = NO_GOAL;
        self.notice = None;
        changed
    }

    /// 选中 `pos` 所在单词（鼠标双击，对应 openidea `selectWord`）。
    pub fn select_word_at(&mut self, pos: usize) -> bool {
        let p = self.snap(pos) as usize;
        let text = self.doc.text();
        if text.is_empty() {
            return false;
        }
        let at = if p == text.len() {
            self.doc.prev_boundary(p)
        } else {
            p
        };
        let mut start = at;
        let mut end = at;
        if let Some(c) = self.doc.char_at(at) {
            let cat = char_cat(c);
            if cat != CharCat::Space {
                while let Some((q, ch)) = self.doc.char_before(start) {
                    if char_cat(ch) == cat {
                        start = q;
                    } else {
                        break;
                    }
                }
                end = at;
                while end < self.doc.len() {
                    let Some(ch) = self.doc.char_at(end) else {
                        break;
                    };
                    if char_cat(ch) == cat {
                        end = self.doc.next_boundary(end);
                    } else {
                        break;
                    }
                }
            } else {
                while let Some((q, ch)) = self.doc.char_before(start) {
                    if char_cat(ch) == CharCat::Space {
                        start = q;
                    } else {
                        break;
                    }
                }
                while end < self.doc.len() {
                    let Some(ch) = self.doc.char_at(end) else {
                        break;
                    };
                    if char_cat(ch) == CharCat::Space {
                        end = self.doc.next_boundary(end);
                    } else {
                        break;
                    }
                }
            }
        }
        if end <= start {
            return false;
        }
        self.sel = Selection::range(start as u16, end as u16);
        self.goal_col = NO_GOAL;
        self.notice = None;
        true
    }

    /// 选中 `pos` 所在整行（鼠标三击，不含换行符）。
    pub fn select_line_at(&mut self, pos: usize) -> bool {
        let line = self.doc.line_of(self.snap(pos) as usize);
        let (s, e) = self.doc.line_bounds(line);
        self.sel = Selection::range(s as u16, self.snap(e));
        self.goal_col = NO_GOAL;
        self.notice = None;
        true
    }

    fn collapse_for(&mut self, forward: bool) -> bool {
        if self.sel.is_empty() {
            return false;
        }
        let (a, b) = self.sel.ordered();
        self.sel = Selection::caret(if forward { b } else { a });
        self.goal_col = NO_GOAL;
        self.notice = None;
        true
    }

    fn set_head(&mut self, pos: usize, extend: bool) {
        let p = self.snap(pos);
        if extend {
            self.sel.head = p;
        } else {
            self.sel = Selection::caret(p);
        }
        self.goal_col = NO_GOAL;
        self.notice = None;
    }

    /// 左右移动一个字素簇；`extend` = Shift 扩选。
    pub fn move_char(&mut self, right: bool, extend: bool) -> bool {
        if !extend && self.collapse_for(right) {
            return true;
        }
        let p = self.sel.head as usize;
        let np = if right {
            self.doc.next_boundary(p)
        } else {
            self.doc.prev_boundary(p)
        };
        if np == p {
            return false;
        }
        self.set_head(np, extend);
        true
    }

    /// 按词移动（Ctrl+左右）。规则与 openidea `moveWord`（CodeMirror group 语义）一致：
    /// 向右跳过当前/空白分组后停在下一个词首；向左跳过空白后停在词首。
    pub fn move_word(&mut self, right: bool, extend: bool) -> bool {
        if !extend && self.collapse_for(right) {
            return true;
        }
        let p = self.sel.head as usize;
        let np = if right {
            self.word_right_target(p)
        } else {
            self.word_left_target(p)
        };
        if np == p {
            return false;
        }
        self.set_head(np, extend);
        true
    }

    fn word_right_target(&self, pos: usize) -> usize {
        let len = self.doc.len();
        let mut p = pos.min(len);
        if p >= len {
            return len;
        }
        let Some(first) = self.doc.char_at(p) else {
            return len;
        };
        let cat = char_cat(first);
        if cat == CharCat::Space {
            while p < len {
                match self.doc.char_at(p) {
                    Some(c) if char_cat(c) == CharCat::Space => p = self.doc.next_boundary(p),
                    _ => break,
                }
            }
            return p;
        }
        while p < len {
            match self.doc.char_at(p) {
                Some(c) if char_cat(c) == cat => p = self.doc.next_boundary(p),
                _ => break,
            }
        }
        while p < len {
            match self.doc.char_at(p) {
                Some(c) if char_cat(c) == CharCat::Space => p = self.doc.next_boundary(p),
                _ => break,
            }
        }
        p
    }

    fn word_left_target(&self, pos: usize) -> usize {
        let mut p = pos.min(self.doc.len());
        while let Some((q, c)) = self.doc.char_before(p) {
            if char_cat(c) == CharCat::Space {
                p = q;
            } else {
                break;
            }
        }
        if p == 0 {
            return 0;
        }
        let Some((_, c0)) = self.doc.char_before(p) else {
            return 0;
        };
        let cat = char_cat(c0);
        while let Some((q, c)) = self.doc.char_before(p) {
            if char_cat(c) == cat {
                p = q;
            } else {
                break;
            }
        }
        p
    }

    /// 上下移动一行（保留目标列）。`extend` = Shift 扩选。
    pub fn move_vertical(&mut self, delta: i32, extend: bool) -> bool {
        let before = self.sel;
        if !extend && !self.sel.is_empty() {
            let (a, b) = self.sel.ordered();
            self.sel = Selection::caret(if delta < 0 { a } else { b });
        }
        let cur_line = self.doc.line_of(self.sel.head as usize);
        let cur_col = if self.goal_col == NO_GOAL {
            let c = self.doc.visual_col(self.sel.head as usize);
            self.goal_col = c as u16;
            c
        } else {
            self.goal_col as usize
        };
        let total = self.doc.line_count() as i32;
        let target = (cur_line as i32 + delta).clamp(0, total - 1) as usize;
        let np = self.doc.byte_at_col(target, cur_col);
        if extend {
            self.sel.head = np as u16;
        } else {
            self.sel = Selection::caret(np as u16);
        }
        self.notice = None;
        self.sel != before
    }

    /// Home：智能行首（openidea/IDEA 语义：先到首个非空白字符，再按到第 0 列）。
    pub fn move_home(&mut self, extend: bool) -> bool {
        let line = self.doc.line_of(self.sel.head as usize);
        let ls = self.doc.line_start(line);
        let ind = self.doc.indent_bytes(line);
        let smart = ls + ind;
        let head = self.sel.head as usize;
        let target = if head != smart { smart } else { ls };
        self.set_head(target, extend);
        true
    }

    /// End：行尾。
    pub fn move_end(&mut self, extend: bool) -> bool {
        let line = self.doc.line_of(self.sel.head as usize);
        let (_, e) = self.doc.line_bounds(line);
        let before = self.sel;
        self.set_head(e, extend);
        self.sel != before
    }

    /// Ctrl+Home / Ctrl+End：文档首/尾。
    pub fn move_doc(&mut self, end: bool, extend: bool) -> bool {
        let before = self.sel;
        let target = if end { self.doc.len() } else { 0 };
        self.set_head(target, extend);
        self.sel != before
    }

    // -----------------------------------------------------------------------
    // 编辑命令
    // -----------------------------------------------------------------------

    /// 按完整命令核算，失败时不能截掉重做分支，也不能改动剪贴板。
    fn edit_fits(&mut self, count: usize, removed: usize, inserted: usize) -> bool {
        if inserted > BUF_CAP - (self.doc.len() - removed) {
            self.notice = Some("已达缓冲区上限（8192 字节）");
            return false;
        }
        if !self.hist.fits(count, removed + inserted) {
            self.notice = Some("撤销历史容量不足");
            return false;
        }
        true
    }

    fn apply_replace(
        &mut self,
        at: usize,
        del: usize,
        ins: &str,
        sel_after: Selection,
        kind: u8,
    ) -> bool {
        let len = self.doc.len();
        if at > len || del > len - at {
            return false;
        }
        if !self.doc.is_boundary(at) || !self.doc.is_boundary(at + del)
            || !self.edit_fits(1, del, ins.len())
        {
            return false;
        }
        self.commit_replace(at, del, ins, sel_after, kind);
        true
    }

    fn commit_replace(
        &mut self,
        at: usize,
        del: usize,
        ins: &str,
        sel_after: Selection,
        kind: u8,
    ) {
        self.hist.record(
            at,
            &self.doc.buf[at..at + del],
            ins.as_bytes(),
            self.sel,
            sel_after,
            kind,
        );
        self.doc.splice_validated(at, del, ins.as_bytes());
        self.restore_after_edit(sel_after);
        self.goal_col = NO_GOAL;
        self.notice = None;
    }

    fn replace_selection_with(&mut self, ins: &str, kind: u8) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let (a, b) = self.sel.ordered();
        let at = a as usize;
        let del = (b - a) as usize;
        let head = at + ins.len();
        self.apply_replace(at, del, ins, Selection::caret(head as u16), kind)
    }

    /// 在光标/选区处插入文本（替换选区）。多字节文本（粘贴）不参与输入合并。
    pub fn insert_str(&mut self, s: &str) -> bool {
        if self.edit_blocked() {
            return false;
        }
        if s.is_empty() {
            return false;
        }
        let single = self.sel.is_empty() && s.len() == 1 && s.as_bytes()[0] != b'\n';
        let kind = if single { KIND_INSERT } else { KIND_OTHER };
        self.replace_selection_with(s, kind)
    }

    /// 输入法确认的正式文本。拒绝时不修改正文和输入框，成功时正文独立撤销。
    pub fn commit_text(&mut self, s: &str) -> bool {
        self.input_text(s, KIND_OTHER)
    }

    /// 普通键入、候选和原拼音共用焦点路由。只有正文键入可以合并历史。
    /// 返回是否接收了完整文本。按键是否需要重绘由 handle_edit 单独判断。
    fn input_text(&mut self, s: &str, kind: u8) -> bool {
        if s.is_empty() || self.edit_blocked() {
            return false;
        }
        if !self.find.open {
            return self.replace_selection_with(s, kind);
        }
        if !self.find.push_text(s) {
            self.notice = Some("查找或替换内容过长");
            return false;
        }
        self.notice = None;
        if !self.find.replace_mode || self.find.focus == 0 {
            self.find_on_query_change();
        }
        true
    }

    /// 键入一个字符。
    pub fn insert_char(&mut self, c: char) -> bool {
        let mut tmp = [0u8; 4];
        let s = c.encode_utf8(&mut tmp);
        self.insert_str(s)
    }

    /// 回车：删除选区 + 换行 + 复制当前行前导空白（openidea `insertNewlineAndIndent`）。
    pub fn newline(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let (a, b) = self.sel.ordered();
        let at = a as usize;
        let del = (b - a) as usize;
        let line = self.doc.line_of(at);
        let ls = self.doc.line_start(line);
        let ind = self.doc.indent_bytes(line);
        let end_ind = ls + ind;
        let mut n = 0usize;
        let mut tmp = [0u8; 65];
        tmp[0] = b'\n';
        n += 1;
        // 光标在行首缩进内 → 只复制到光标；否则复制整行缩进。
        let take_to = if at < end_ind { at } else { end_ind };
        let take = take_to.saturating_sub(ls).min(64);
        tmp[n..n + take].copy_from_slice(&self.doc.buf[ls..ls + take]);
        n += take;
        let ins = core::str::from_utf8(&tmp[..n]).unwrap_or("\n");
        let head = (at + n) as u16;
        self.apply_replace(at, del, ins, Selection::caret(head), KIND_OTHER)
    }

    /// 退格：有选区删选区，否则删前一个字符。
    pub fn backspace(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        if !self.sel.is_empty() {
            return self.replace_selection_with("", KIND_OTHER);
        }
        let head = self.sel.head as usize;
        if head == 0 {
            return false;
        }
        let prev = self.doc.prev_boundary(head);
        self.apply_replace(prev, head - prev, "", Selection::caret(prev as u16), KIND_OTHER)
    }

    /// Delete：有选区删选区，否则删后一个字符。
    pub fn delete_forward(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        if !self.sel.is_empty() {
            return self.replace_selection_with("", KIND_OTHER);
        }
        let head = self.sel.head as usize;
        if head >= self.doc.len() {
            return false;
        }
        let next = self.doc.next_boundary(head);
        self.apply_replace(head, next - head, "", Selection::caret(head as u16), KIND_OTHER)
    }

    /// 光标所在视觉列。
    fn visual_col(&self, pos: usize) -> usize {
        self.doc.visual_col(pos)
    }

    /// Tab：跨行选区 → 每行加 4 空格（一组撤销）；否则插入空格到下一制表位。
    pub fn tab(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let (a, b) = self.sel.ordered();
        let multi_line = self.doc.line_of(a as usize) != self.doc.line_of(b as usize);
        if multi_line {
            let (l0, l1) = self.selected_line_block();
            return self.change_indent(l0, l1, false);
        }
        let col = self.visual_col(self.sel.head as usize);
        let n = TAB_STOP - (col % TAB_STOP);
        let ins = &"    "[..n];
        self.replace_selection_with(ins, KIND_OTHER)
    }

    /// Shift+Tab：反向缩进选区覆盖的行（或当前行）。
    pub fn outdent(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let (l0, l1) = self.selected_line_block();
        self.change_indent(l0, l1, true)
    }

    fn selected_line_block(&self) -> (usize, usize) {
        let (a, b) = self.sel.ordered();
        let l0 = self.doc.line_of(a as usize);
        let mut l1 = self.doc.line_of(b as usize);
        if b > a && self.doc.col_of(b as usize) == 0 && l1 > l0 {
            l1 -= 1;
        }
        (l0, l1)
    }

    /// 只记录需要改动的行首。倒序写入时，未处理的行首位置不会改变。
    fn change_indent(&mut self, l0: usize, l1: usize, outdent: bool) -> bool {
        let start = self.doc.line_start(l0);
        let end = self.doc.line_bounds(l1).1;
        let mut starts = [0u16; UNDO_CAP];
        let mut count = 0;
        let mut removed = 0;
        let mut at = start;
        for line in self.doc.text()[start..end].split('\n') {
            let del = Self::outdent_len(line.as_bytes());
            if !outdent || del > 0 {
                if count == starts.len() {
                    self.notice = Some("撤销历史容量不足");
                    return false;
                }
                starts[count] = at as u16;
                count += 1;
                if outdent {
                    removed += del;
                }
            }
            at += line.len() + 1;
        }
        let ins = if outdent { "" } else { "    " };
        let inserted = count * ins.len();
        if count == 0 || !self.edit_fits(count, removed, inserted) {
            return false;
        }
        self.hist.begin_group(count, removed + inserted);
        for &start in starts[..count].iter().rev() {
            let at = start as usize;
            let del = if outdent {
                Self::outdent_len(&self.doc.buf[at..self.doc.len()])
            } else {
                0
            };
            let shift = |p: u16| {
                if p <= start {
                    p
                } else {
                    (p - start).saturating_sub(del as u16) + start + ins.len() as u16
                }
            };
            let after = Selection::range(shift(self.sel.anchor), shift(self.sel.head));
            self.commit_replace(at, del, ins, after, KIND_OTHER);
        }
        self.hist.end_group();
        true
    }

    fn outdent_len(line: &[u8]) -> usize {
        if line.first() == Some(&b'\t') {
            1
        } else {
            line.iter().take(INDENT).take_while(|&&b| b == b' ').count()
        }
    }

    /// 复制行（Ctrl+D；多行选区则复制整块行）。
    pub fn duplicate_line(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let (l0, l1) = self.selected_line_block();
        let start = self.doc.line_start(l0);
        let (_, endc) = self.doc.line_bounds(l1);
        let len = self.doc.len();
        let has_nl = endc < len;
        let block_len = endc - start;
        // 复制后的块与原文之间需要一个换行：原文有换行就把内容+换行一起复制；
        // 原文是末行无换行时，先补一个换行再复制内容。
        let ins_len = block_len + 1;
        if ins_len > LINE_OP_CAP {
            self.notice = Some("行过长，无法复制");
            return false;
        }
        let mut tmp = [0u8; LINE_OP_CAP];
        let mut n = 0usize;
        if !has_nl {
            tmp[0] = b'\n';
            n = 1;
        }
        tmp[n..n + block_len].copy_from_slice(&self.doc.buf[start..endc]);
        n += block_len;
        if has_nl {
            tmp[n] = b'\n';
            n += 1;
        }
        let Ok(ins) = core::str::from_utf8(&tmp[..n]) else {
            return false;
        };
        let at = if has_nl { endc + 1 } else { len };
        let head = (self.sel.head as usize + ins_len) as u16;
        let anchor = (self.sel.anchor as usize + ins_len) as u16;
        let sel_after = if self.sel.is_empty() {
            Selection::caret(head)
        } else {
            Selection::range(anchor, head)
        };
        self.apply_replace(at, 0, ins, sel_after, KIND_OTHER)
    }

    /// 删除行（选区内覆盖的整行；最后一行无换行时连同前导换行一起删）。
    pub fn delete_line(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let (l0, l1) = self.selected_line_block();
        let start = self.doc.line_start(l0);
        let (_, endc) = self.doc.line_bounds(l1);
        let len = self.doc.len();
        if endc < len {
            let end = endc + 1;
            let new_len = len - (end - start);
            let caret = start.min(new_len);
            return self.apply_replace(start, end - start, "", Selection::caret(caret as u16), KIND_OTHER);
        }
        if l0 == l1 && start > 0 {
            let s = start - 1;
            return self.apply_replace(s, len - s, "", Selection::caret(s as u16), KIND_OTHER);
        }
        let caret = start.min(len - (endc - start));
        self.apply_replace(start, endc - start, "", Selection::caret(caret as u16), KIND_OTHER)
    }

    /// 上移当前行/选中行块（Ctrl+↑）。
    pub fn move_line_up(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let (l0, l1) = self.selected_line_block();
        if l0 == 0 {
            return false;
        }
        let span_start = self.doc.line_start(l0 - 1);
        let block_start = self.doc.line_start(l0);
        let (_, block_endc) = self.doc.line_bounds(l1);
        let span_end = if l1 + 1 >= self.doc.line_count() {
            self.doc.len()
        } else {
            block_endc + 1
        };
        let span_len = span_end - span_start;
        if span_len > LINE_OP_CAP {
            self.notice = Some("行过长，无法移动");
            return false;
        }
        let mut tmp = [0u8; LINE_OP_CAP];
        let mut n = 0usize;
        let mut idx = l0;
        while idx <= l1 {
            let (s, e) = self.doc.line_bounds(idx);
            let cl = e - s;
            if n + cl + 1 > LINE_OP_CAP {
                self.notice = Some("行过长，无法移动");
                return false;
            }
            tmp[n..n + cl].copy_from_slice(&self.doc.buf[s..e]);
            n += cl;
            tmp[n] = b'\n';
            n += 1;
            idx += 1;
        }
        let (ps, pe) = self.doc.line_bounds(l0 - 1);
        let pl = pe - ps;
        if n + pl + 1 > LINE_OP_CAP {
            self.notice = Some("行过长，无法移动");
            return false;
        }
        tmp[n..n + pl].copy_from_slice(&self.doc.buf[ps..pe]);
        n += pl;
        let had_trailing_nl = block_endc < self.doc.len();
        if had_trailing_nl {
            tmp[n] = b'\n';
            n += 1;
        }
        let Ok(ins) = core::str::from_utf8(&tmp[..n]) else {
            return false;
        };
        let prev_len = block_start - span_start;
        let map = |p: u16| -> u16 {
            let p = p as usize;
            if p >= block_start && p <= span_end {
                (p - prev_len) as u16
            } else {
                p as u16
            }
        };
        let sel_after = Selection::range(map(self.sel.anchor), map(self.sel.head));
        self.apply_replace(span_start, span_len, ins, sel_after, KIND_OTHER)
    }

    /// 下移当前行/选中行块（Ctrl+↓）。
    pub fn move_line_down(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let (l0, l1) = self.selected_line_block();
        if l1 + 1 >= self.doc.line_count() {
            return false;
        }
        let block_start = self.doc.line_start(l0);
        let (_, block_endc) = self.doc.line_bounds(l1);
        let block_end = block_endc + 1;
        let (ns, ne) = self.doc.line_bounds(l1 + 1);
        let next_has_nl = ne < self.doc.len();
        let span_end = if next_has_nl { ne + 1 } else { ne };
        let span_len = span_end - block_start;
        if span_len > LINE_OP_CAP {
            self.notice = Some("行过长，无法移动");
            return false;
        }
        let mut tmp = [0u8; LINE_OP_CAP];
        let mut n = 0usize;
        let nl = ne - ns;
        tmp[n..n + nl].copy_from_slice(&self.doc.buf[ns..ne]);
        n += nl;
        tmp[n] = b'\n';
        n += 1;
        let mut idx = l0;
        while idx <= l1 {
            let (s, e) = self.doc.line_bounds(idx);
            let cl = e - s;
            if n + cl + 1 > LINE_OP_CAP {
                self.notice = Some("行过长，无法移动");
                return false;
            }
            tmp[n..n + cl].copy_from_slice(&self.doc.buf[s..e]);
            n += cl;
            tmp[n] = b'\n';
            n += 1;
            idx += 1;
        }
        if !next_has_nl {
            n -= 1; // 原文末尾没有换行：去掉拼出来的最后一个换行
        }
        let Ok(ins) = core::str::from_utf8(&tmp[..n]) else {
            return false;
        };
        // 目标布局：下一行内容 + '\n' + 本块。本块整体后移 (下一行内容长度 + 1)，
// 下一行前移到块起点；块尾（block_end）是下一行起点，归入“下一行”一侧。
        let next_shift = nl + 1;
        let map = |p: u16| -> u16 {
            let p = p as usize;
            if p >= block_start && p < block_end {
                (p + next_shift) as u16
            } else if p >= block_end && p <= span_end {
                (p - (block_end - block_start)) as u16
            } else {
                p as u16
            }
        };
        let sel_after = Selection::range(map(self.sel.anchor), map(self.sel.head));
        self.apply_replace(block_start, span_len, ins, sel_after, KIND_OTHER)
    }

    // -----------------------------------------------------------------------
    // 剪贴板
    // -----------------------------------------------------------------------

    /// 复制选区到进程内剪贴板。容量不足时保留原剪贴板。
    pub fn copy(&mut self) -> bool {
        let (a, b) = self.sel.ordered();
        if a == b {
            return false;
        }
        if !self.clip.try_set(&self.doc.text()[a as usize..b as usize]) {
            self.notice = Some("剪贴板容量不足");
            return false;
        }
        self.notice = None;
        true
    }

    /// 剪切选区。全部检查通过后才更新剪贴板和正文。
    pub fn cut(&mut self) -> bool {
        if self.edit_blocked() || self.sel.is_empty() {
            return false;
        }
        let (a, b) = self.sel.ordered();
        let del = (b - a) as usize;
        if del > CLIP_CAP {
            self.notice = Some("剪贴板容量不足");
            return false;
        }
        if !self.edit_fits(1, del, 0) || !self.copy() {
            return false;
        }
        self.commit_replace(a as usize, del, "", Selection::caret(a), KIND_OTHER);
        true
    }

    /// 粘贴剪贴板文本（替换选区）。
    pub fn paste(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        if self.clip.is_empty() {
            return false;
        }
        let mut tmp = [0u8; CLIP_CAP];
        let n = self.clip.text().len();
        tmp[..n].copy_from_slice(self.clip.text().as_bytes());
        let Ok(s) = core::str::from_utf8(&tmp[..n]) else {
            return false;
        };
        self.insert_str(s)
    }

    // -----------------------------------------------------------------------
    // 撤销 / 重做 / 保存点
    // -----------------------------------------------------------------------

    /// 撤销一步（同一撤销组一次撤完）。
    pub fn undo(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let mut any = false;
        let mut group = 0u16;
        loop {
            if !self.hist.can_undo() {
                break;
            }
            if group != 0 && !self.hist.same_group_undo(group) {
                break;
            }
            let Some(e) = self.hist.pop_undo() else {
                break;
            };
            if group == 0 {
                group = e.group;
            }
            let ro = e.removed_off as usize;
            let rl = e.removed_len as usize;
            let removed = &self.hist.arena[ro..ro + rl];
            if !self.doc.splice(e.pos as usize, e.inserted_len as usize, removed) {
                break;
            }
            self.sel = e.sel_before;
            self.hist.rev = e.rev_before;
            any = true;
            if group == 0 {
                break;
            }
        }
        self.goal_col = NO_GOAL;
        self.notice = None;
        any
    }

    /// 重做一步（同一撤销组一次重做完）。
    pub fn redo(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let mut any = false;
        let mut group = 0u16;
        loop {
            if !self.hist.can_redo() {
                break;
            }
            if group != 0 && !self.hist.same_group_redo(group) {
                break;
            }
            let Some(e) = self.hist.pop_redo() else {
                break;
            };
            if group == 0 {
                group = e.group;
            }
            let io = e.inserted_off as usize;
            let il = e.inserted_len as usize;
            let inserted = &self.hist.arena[io..io + il];
            if !self.doc.splice(e.pos as usize, e.removed_len as usize, inserted) {
                break;
            }
            self.restore_after_edit(e.sel_after);
            self.hist.rev = e.rev_after;
            any = true;
            if group == 0 {
                break;
            }
        }
        self.goal_col = NO_GOAL;
        self.notice = None;
        any
    }

    /// 仅由宿主在确认当前版本完整写入后调用。
    pub fn mark_saved(&mut self) {
        self.save.pending = false;
        self.hist.mark_saved();
        self.notice = Some("已保存");
    }

    // -----------------------------------------------------------------------
    // 查找 / 替换
    // -----------------------------------------------------------------------

    /// 打开查找（`replace=false`，Ctrl+F）或替换（`replace=true`，Ctrl+H）面板。
    pub fn open_find(&mut self, replace: bool) {
        if self.paged.active {
            self.notice = Some("大文件只读浏览：查找已禁用");
            return;
        }
        let (a, b) = self.sel.ordered();
        let mut prefilled = false;
        if b > a {
            let s = &self.doc.text()[a as usize..b as usize];
            if !s.contains('\n') && s.len() < FIND_CAP {
                let mut tmp = [0u8; FIND_CAP];
                let n = s.len();
                tmp[..n].copy_from_slice(s.as_bytes());
                if let Ok(sel) = core::str::from_utf8(&tmp[..n]) {
                    self.find.set_query(sel);
                    prefilled = true;
                }
            }
        }
        self.find.open = true;
        self.find.replace_mode = replace;
        self.find.focus = 0;
        self.find.origin = if prefilled { b } else { self.sel.head };
        self.find.current = None;
        self.find.index = 0;
        self.find.total = 0;
        self.notice = None;
        if self.find.qlen > 0 {
            let origin = self.find.origin;
            let _ = self.find_run(origin, true);
        }
    }

    /// 关闭查找面板（保留当前匹配选区）。
    pub fn close_find(&mut self) {
        self.find.open = false;
        self.find.current = None;
        self.find.index = 0;
        self.find.total = 0;
        self.notice = None;
    }

    fn find_run(&mut self, from: u16, forward: bool) -> bool {
        let n = self.find.qlen as usize;
        if n == 0 {
            self.find.current = None;
            self.find.index = 0;
            self.find.total = 0;
            return false;
        }
        let mut qbuf = [0u8; FIND_CAP];
        qbuf[..n].copy_from_slice(&self.find.qbuf[..n]);
        let Ok(q) = core::str::from_utf8(&qbuf[..n]) else {
            return false;
        };
        let text = self.doc.text();
        let len = text.len();
        let opts = self.find.options();
        let total = count_matches_opts(text, q, opts);
        self.find.total = total;
        if total == 0 {
            self.find.current = None;
            self.find.index = 0;
            self.notice = Some("未找到匹配");
            return false;
        }
        let f = (from as usize).min(len);
        let found = if forward {
            find_forward_opts(text, q, f, len, opts)
                .or_else(|| find_forward_opts(text, q, 0, f, opts))
        } else {
            find_backward_opts(text, q, 0, f, opts)
                .or_else(|| find_backward_opts(text, q, 0, len, opts))
        };
        let Some(s) = found else {
            self.find.current = None;
            self.find.index = 0;
            self.notice = Some("未找到匹配");
            return false;
        };
        let e = s + q.len();
        self.sel = Selection::range(s as u16, e as u16);
        self.find.current = Some((s as u16, e as u16));
        self.find.index = count_matches_opts(&text[..s], q, opts).saturating_add(1);
        self.goal_col = NO_GOAL;
        self.notice = None;
        true
    }

    /// 下一个匹配（Enter / Ctrl+F）。自动回绕。
    pub fn find_next(&mut self) -> bool {
        if self.find.qlen == 0 {
            return false;
        }
        let from = match self.find.current {
            Some((s, e)) if self.sel == Selection::range(s, e) => e,
            _ => self.sel.head,
        };
        self.find_run(from, true)
    }

    /// 上一个匹配（Shift+Enter）。自动回绕。
    pub fn find_prev(&mut self) -> bool {
        if self.find.qlen == 0 {
            return false;
        }
        let from = match self.find.current {
            Some((s, e)) if self.sel == Selection::range(s, e) => s,
            _ => self.sel.ordered().0,
        };
        self.find_run(from, false)
    }

    /// 替换当前匹配并跳到下一个；当前没有选中匹配时先选中下一个（不替换）。
    pub fn replace_current(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        if !self.find.replace_mode || self.find.qlen == 0 {
            return false;
        }
        let Some((s, e)) = self.find.current else {
            return self.find_next();
        };
        if self.sel != Selection::range(s, e) {
            return self.find_next();
        }
        // 撤销可能恢复位置相同、内容不同的选区。复用全文查找规则，保留整词边界。
        let query = self.find.query();
        if s as usize + query.len() != e as usize
            || find_forward_opts(self.doc.text(), query, s as usize, e as usize, self.find.options())
                != Some(s as usize)
        {
            return self.find_run(s, true);
        }
        let n = self.find.rlen as usize;
        let mut rbuf = [0u8; FIND_CAP];
        rbuf[..n].copy_from_slice(&self.find.rbuf[..n]);
        let Ok(repl) = core::str::from_utf8(&rbuf[..n]) else {
            return false;
        };
        let head = (s as usize + n) as u16;
        if !self.apply_replace(
            s as usize,
            (e - s) as usize,
            repl,
            Selection::caret(head),
            KIND_OTHER,
        ) {
            return false;
        }
        let _ = self.find_run(head, true);
        true
    }

    /// 全部替换（一组撤销）。
    pub fn replace_all(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        if !self.find.replace_mode || self.find.qlen == 0 {
            return false;
        }
        let qn = self.find.qlen as usize;
        let rn = self.find.rlen as usize;
        let mut qbuf = [0u8; FIND_CAP];
        let mut rbuf = [0u8; FIND_CAP];
        qbuf[..qn].copy_from_slice(&self.find.qbuf[..qn]);
        rbuf[..rn].copy_from_slice(&self.find.rbuf[..rn]);
        let Ok(q) = core::str::from_utf8(&qbuf[..qn]) else {
            return false;
        };
        let Ok(repl) = core::str::from_utf8(&rbuf[..rn]) else {
            return false;
        };
        let opts = self.find.options();
        // 只在原文上找非重叠匹配，避免替换内容改变后续整词边界。
        let text = self.doc.text();
        let mut starts = [0u16; UNDO_CAP];
        let mut count = 0;
        let mut from = 0;
        while let Some(s) = find_forward_opts(text, q, from, text.len(), opts) {
            if count == starts.len() {
                self.notice = Some("撤销历史容量不足");
                return false;
            }
            starts[count] = s as u16;
            count += 1;
            from = s + qn;
        }
        if count == 0 {
            self.notice = Some("未找到匹配");
            return false;
        }
        if !self.edit_fits(count, count * qn, count * rn) {
            return false;
        }
        self.hist.begin_group(count, count * (qn + rn));
        for (i, &start) in starts[..count].iter().enumerate() {
            let at = start as usize - i * qn + i * rn;
            let after = Selection::caret((at + rn) as u16);
            self.commit_replace(at, qn, repl, after, KIND_OTHER);
        }
        self.hist.end_group();
        self.find.current = None;
        self.find.index = 0;
        self.find.total = count_matches_opts(self.doc.text(), q, opts);
        self.notice = Some("已全部替换");
        true
    }

    /// 切换查找的 Match Case（`Aa`）开关并重新计算匹配。
    pub fn toggle_find_case(&mut self) -> bool {
        self.find.case_sensitive = !self.find.case_sensitive;
        self.find_on_query_change();
        true
    }

    /// 切换查找的 Whole Word（整词）开关并重新计算匹配。
    pub fn toggle_find_word(&mut self) -> bool {
        self.find.whole_word = !self.find.whole_word;
        self.find_on_query_change();
        true
    }

    fn find_on_query_change(&mut self) {
        let origin = self.find.origin;
        if self.find.qlen == 0 {
            self.find.current = None;
            self.find.index = 0;
            self.find.total = 0;
            return;
        }
        let _ = self.find_run(origin, true);
    }

    // -----------------------------------------------------------------------
    // 键位分派
    // -----------------------------------------------------------------------

    /// 本次被拒绝的命令要重绘提示，旧提示不能让无操作的按键看似成功。
    fn handle_edit(&mut self, command: impl FnOnce(&mut Self) -> bool) -> bool {
        let previous = self.notice.take();
        if command(self) || self.notice.is_some() {
            true
        } else {
            self.notice = previous;
            false
        }
    }

    /// 处理内核字符环里的一个字节。返回是否已处理（含需要重绘的失败提示）。
    ///
    /// 控制码约定（与 PS/2 set-1 键盘 `apply_ctrl` 一致）：
    /// `0x01` Ctrl+A 全选、`0x03` Ctrl+C、`0x06` Ctrl+F、`0x08` Ctrl+H、
    /// `0x09` Tab、`0x0D` Enter、`0x13` Ctrl+S、`0x16` Ctrl+V、`0x18` Ctrl+X、
    /// `0x19` Ctrl+Y、`0x1A` Ctrl+Z、`0x1B` Esc、`0x7F` Backspace。
    pub fn handle_byte(&mut self, b: u8) -> bool {
        if self.paged.active {
            if b == 0x06 || b == 0x08 {
                self.notice = Some("大文件只读浏览：查找已禁用");
                return true;
            }
            if b == 0x13 {
                self.notice = Some("只读卷：不能写回根卷");
                return true;
            }
            return false;
        }
        if b == 0x13 {
            self.notice = Some("草稿暂不能保存");
            return true;
        }
        if (0x20..=0x7E).contains(&b) {
            let kind = if self.sel.is_empty() { KIND_INSERT } else { KIND_OTHER };
            let mut utf8 = [0; 4];
            let text = char::from(b).encode_utf8(&mut utf8);
            return self.handle_edit(|ed| ed.input_text(text, kind));
        }
        if self.find.open {
            return self.handle_find_byte(b);
        }
        match b {
            0x0D | 0x0A => self.handle_edit(Self::newline),
            0x09 => self.handle_edit(Self::tab),
            0x7F => self.handle_edit(Self::backspace),
            0x1B => false,
            0x01 => {
                self.select_all();
                true
            }
            0x03 => self.handle_edit(Self::copy),
            0x16 => self.handle_edit(Self::paste),
            0x18 => self.handle_edit(Self::cut),
            0x1A => self.undo(),
            0x19 => self.redo(),
            0x06 => {
                self.open_find(false);
                true
            }
            0x08 => {
                self.open_find(true);
                true
            }
            0x04 => self.handle_edit(Self::duplicate_line),
            _ => false,
        }
    }

    fn handle_find_byte(&mut self, b: u8) -> bool {
        match b {
            0x1B => {
                self.close_find();
                true
            }
            0x0D | 0x0A => {
                if self.find.replace_mode && self.find.focus == 1 {
                    self.handle_edit(Self::replace_current)
                } else {
                    self.find_next()
                }
            }
            0x09 => {
                if self.find.replace_mode {
                    self.find.focus ^= 1;
                    self.notice = None;
                    true
                } else {
                    false
                }
            }
            0x7F => {
                let was_query = !(self.find.replace_mode && self.find.focus == 1);
                if self.find.pop_char() {
                    self.notice = None;
                    if was_query {
                        self.find_on_query_change();
                    }
                    true
                } else {
                    false
                }
            }
            0x06 => self.find_next(),
            0x08 => {
                // 面板已打开时再按 Ctrl+H：切到替换模式，焦点留在查询框（Tab 到替换框）。
                self.find.replace_mode = true;
                self.find.focus = 0;
                self.notice = None;
                true
            }
            _ => false,
        }
    }

    /// 处理内核 kbd UI 键槽编码（方向键/Home/End/PageUp/PageDown/Delete + Shift/Ctrl 修饰位）。
    pub fn handle_ui_key(&mut self, k: u8) -> bool {
        if k & 0x80 == 0 {
            return false;
        }
        if self.paged.active {
            let code = k & 0x0F;
            let shift = k & UI_SHIFT != 0;
            let ctrl = k & UI_CTRL != 0;
            let rows = self.page_rows.max(1) as i32;
            let total = self.doc.line_count();
            return match code {
                0 => !shift && self.paged_scroll(-1),
                1 => !shift && self.paged_scroll(1),
                4 if ctrl => self.paged_home(),
                4 => self.paged_scroll(-(self.scroll as i32)),
                5 if ctrl => self.paged_end(),
                5 => self.paged_scroll(total.saturating_sub(1) as i32 - self.scroll as i32),
                6 => self.paged_scroll(-rows),
                7 => self.paged_scroll(rows),
                _ => false,
            };
        }
        if self.find.open || k & 0x80 == 0 {
            return false;
        }
        let code = k & 0x0F;
        let shift = k & UI_SHIFT != 0;
        let ctrl = k & UI_CTRL != 0;
        let rows = self.page_rows.max(1) as i32;
        match code {
            0 => {
                if ctrl {
                    self.handle_edit(Self::move_line_up)
                } else {
                    self.move_vertical(-1, shift)
                }
            }
            1 => {
                if ctrl {
                    self.handle_edit(Self::move_line_down)
                } else {
                    self.move_vertical(1, shift)
                }
            }
            2 => {
                if ctrl {
                    self.move_word(false, shift)
                } else {
                    self.move_char(false, shift)
                }
            }
            3 => {
                if ctrl {
                    self.move_word(true, shift)
                } else {
                    self.move_char(true, shift)
                }
            }
            4 => {
                if ctrl {
                    self.move_doc(false, shift)
                } else {
                    self.move_home(shift)
                }
            }
            5 => {
                if ctrl {
                    self.move_doc(true, shift)
                } else {
                    self.move_end(shift)
                }
            }
            6 => self.move_vertical(-rows, shift),
            7 => self.move_vertical(rows, shift),
            8 => self.handle_edit(Self::delete_forward),
            _ => false,
        }
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CharCat {
    Space,
    Word,
    Punct,
}

fn char_cat(c: char) -> CharCat {
    if c.is_whitespace() {
        CharCat::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharCat::Word
    } else {
        CharCat::Punct
    }
}
