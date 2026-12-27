//! 编辑器顶部菜单栏（VS Code / openidea 结构，Islands Dark 风格）。
//!
//! 菜单是静态数据表（无堆分配）：
//! - 顶部 8 组菜单：文件 / 编辑 / 选择 / 查看 / 转到 / 运行 / 终端 / 帮助；
//! - 每项带快捷键提示、禁用态、勾选态；`查看 › 语言模式` 为二级子菜单；
//! - 几何与输入命中在这里，像素绘制在 `paint.rs`，动作执行在 `lib.rs`。

use aui_core::Rect;

use crate::paint::text_w;
use crate::{rect, rect_contains, Desktop};

/// 编辑器顶部菜单栏高度（openidea `.menuTitle` 28px + 上下 1px，VS Code 同高）。
pub(crate) const ED_MENUBAR_H: u16 = 30;
/// 窗口三点并入菜单栏左端后占用的区域宽度（内容坐标 11..71：圆点 11..63 + 8px 间隙，菜单从 71 起）。
pub(crate) const ED_MENU_DOT_AREA: u16 = crate::TERM_TAB_LEFT;
/// 菜单栏按钮高度（openidea `.menuTitle` 28px，留 3px 上下留白时为 24px 紧凑视觉）。
pub(crate) const ED_MENU_BTN_H: u16 = 24;
const ED_MENU_BTN_PAD: u16 = 8;
/// 顶级菜单按钮文字左边距（与按钮左右 padding 相同）。
pub(crate) const ED_MENU_BTN_TEXT_PAD: u16 = ED_MENU_BTN_PAD;
const ED_MENU_BTN_GAP: u16 = 2;
/// 弹出菜单行高（openidea `--h-list-row` 24px）。
pub(crate) const ED_MENU_ROW_H: u16 = 24;
/// 弹出菜单上下内边距（openidea `.popup { padding: 6px 0 }`）。
pub(crate) const ED_MENU_PAD_Y: u16 = 6;
/// 弹出菜单分隔条高度。
pub(crate) const ED_MENU_SEP_H: u16 = 9;
/// 弹出菜单左右内边距（行 `margin: 0 6px`）。
pub(crate) const ED_MENU_PAD_X: u16 = 6;
/// 勾选列宽（图标 12px + 间距 8px）。
pub(crate) const ED_MENU_CHECK_W: u16 = 20;
/// 弹出菜单最小宽度（openidea `.popup { min-width: 180px }`）。
pub(crate) const ED_MENU_MIN_W: u16 = 180;
/// 弹出菜单最大宽度（openidea `.popup .menu { max-width: 420px }`）。
pub(crate) const ED_MENU_MAX_W: u16 = 420;

/// 顶级菜单个数。
pub(crate) const ED_MENU_COUNT: usize = 8;
/// 顶级菜单标题（中文界面与现有 AUI 文案一致；顺序对齐截图：File/Edit/Selection/View/Go/Run/Terminal/Help）。
pub(crate) const ED_MENU_LABELS: [&str; ED_MENU_COUNT] = [
    "文件", "编辑", "选择", "查看", "转到", "运行", "终端", "帮助",
];

/// 二级子菜单种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdSubmenu {
    /// 查看 › 语言模式（9 种语法高亮）。
    Language,
    /// 查看 › 主题（浅色 / 深色）。
    Theme,
}

/// 菜单动作（也用于测试和禁用/勾选判断）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdMenuAction {
    NewTextFile,
    OpenFile,
    Save,
    CloseEditor,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Find,
    Replace,
    DuplicateLine,
    DeleteLine,
    MoveLineUp,
    MoveLineDown,
    SelectAll,
    SelectLeft,
    SelectRight,
    SelectUp,
    SelectDown,
    SelectLine,
    SelectWord,
    ToggleLineNumbers,
    ToggleIndentGuides,
    ToggleProjectPanel,
    ToggleMavenPanel,
    ToggleMaximize,
    GotoStart,
    GotoEnd,
    GotoLineStart,
    GotoLineEnd,
    WordLeft,
    WordRight,
    OpenTerminal,
    ClearTerminal,
    CloseTerminal,
    ShowShortcuts,
    AboutEditor,
}

/// 菜单项（静态表）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdMenuEntry {
    /// 普通动作：动作、标题、右侧快捷键提示（空串不画）。
    Item(EdMenuAction, &'static str, &'static str),
    /// 勾选项（打开时在左侧画 ✓）。
    Check(EdMenuAction, &'static str, &'static str),
    /// 带右箭头的子菜单。
    Sub(EdSubmenu, &'static str),
    /// 分隔条。
    Sep,
}

use EdMenuAction as A;
use EdMenuEntry::{Check, Item, Sep, Sub};

const FILE_MENU: &[EdMenuEntry] = &[
    Item(A::NewTextFile, "新建文本文件", "Ctrl+N"),
    Item(A::OpenFile, "打开文件…", "Ctrl+O"),
    Item(A::Save, "保存", "Ctrl+S"),
    Sep,
    Item(A::CloseEditor, "关闭编辑器", "Ctrl+W"),
];

const EDIT_MENU: &[EdMenuEntry] = &[
    Item(A::Undo, "撤销", "Ctrl+Z"),
    Item(A::Redo, "重做", "Ctrl+Y"),
    Sep,
    Item(A::Cut, "剪切", "Ctrl+X"),
    Item(A::Copy, "复制", "Ctrl+C"),
    Item(A::Paste, "粘贴", "Ctrl+V"),
    Sep,
    Item(A::Find, "查找", "Ctrl+F"),
    Item(A::Replace, "替换", "Ctrl+H"),
    Sep,
    Item(A::DuplicateLine, "复制行", "Ctrl+D"),
    Item(A::DeleteLine, "删除行", ""),
    Item(A::MoveLineUp, "上移行", "Ctrl+Up"),
    Item(A::MoveLineDown, "下移行", "Ctrl+Down"),
];

const SELECTION_MENU: &[EdMenuEntry] = &[
    Item(A::SelectAll, "全选", "Ctrl+A"),
    Sep,
    Item(A::SelectLeft, "向左扩展选择", "Shift+Left"),
    Item(A::SelectRight, "向右扩展选择", "Shift+Right"),
    Item(A::SelectUp, "向上扩展选择", "Shift+Up"),
    Item(A::SelectDown, "向下扩展选择", "Shift+Down"),
    Sep,
    Item(A::SelectLine, "选择当前行", ""),
    Item(A::SelectWord, "选择当前词", ""),
];

const VIEW_MENU: &[EdMenuEntry] = &[
    Check(A::ToggleLineNumbers, "显示行号", ""),
    Check(A::ToggleIndentGuides, "显示缩进参考线", ""),
    Sep,
    Sub(EdSubmenu::Language, "语言模式"),
    Sub(EdSubmenu::Theme, "主题"),
    Sep,
    Check(A::ToggleProjectPanel, "显示项目面板", ""),
    Check(A::ToggleMavenPanel, "显示 Maven 面板", ""),
    Sep,
    Item(A::ToggleMaximize, "最大化 / 还原窗口", ""),
];

const GO_MENU: &[EdMenuEntry] = &[
    Item(A::GotoStart, "转到文件开头", "Ctrl+Home"),
    Item(A::GotoEnd, "转到文件末尾", "Ctrl+End"),
    Sep,
    Item(A::GotoLineStart, "转到行首", "Home"),
    Item(A::GotoLineEnd, "转到行尾", "End"),
    Item(A::WordLeft, "上一个词", "Ctrl+Left"),
    Item(A::WordRight, "下一个词", "Ctrl+Right"),
];

const RUN_MENU: &[EdMenuEntry] = &[
    Item(A::OpenTerminal, "在终端中运行", ""),
    Item(A::ClearTerminal, "清空终端输出", ""),
];

const TERMINAL_MENU: &[EdMenuEntry] = &[
    Item(A::OpenTerminal, "打开终端", ""),
    Item(A::ClearTerminal, "清空终端", ""),
    Item(A::CloseTerminal, "关闭终端", ""),
];

const HELP_MENU: &[EdMenuEntry] = &[
    Item(A::ShowShortcuts, "快捷键参考", ""),
    Sep,
    Item(A::AboutEditor, "关于文本编辑器", ""),
];

/// 八组下拉菜单的静态内容。
pub(crate) const ED_MENUS: [&[EdMenuEntry]; ED_MENU_COUNT] = [
    FILE_MENU,
    EDIT_MENU,
    SELECTION_MENU,
    VIEW_MENU,
    GO_MENU,
    RUN_MENU,
    TERMINAL_MENU,
    HELP_MENU,
];

/// 语言模式子菜单的 9 个选项（与 `aui_editor::Lang` 一一对应）。
/// 主题子菜单的两个选项（与 `Desktop::ed_dark` 一一对应）。
pub(crate) const ED_THEME_LABELS: [&str; 2] = ["浅色", "深色"];

pub(crate) const ED_LANGS: [aui_editor::Lang; 9] = [
    aui_editor::Lang::Plain,
    aui_editor::Lang::Rust,
    aui_editor::Lang::Python,
    aui_editor::Lang::JavaScript,
    aui_editor::Lang::C,
    aui_editor::Lang::Json,
    aui_editor::Lang::Shell,
    aui_editor::Lang::Toml,
    aui_editor::Lang::Markdown,
];

impl Desktop {
    /// 编辑器顶部菜单栏矩形（窗口内容区顶部 30px）。
    pub(crate) fn editor_menubar_rect(&self) -> Rect {
        let c = self.content_rect(crate::App::Editor);
        rect(c.origin.x.0, c.origin.y.0, c.w.0, ED_MENUBAR_H)
    }

    /// 第 `i` 个顶级菜单按钮矩形。
    pub(crate) fn editor_menu_button_rect(&self, i: usize) -> Rect {
        let mb = self.editor_menubar_rect();
        let idx = i.min(ED_MENU_COUNT - 1);
        // 左上三点样式（style 0）时菜单整体右移，给圆点让位；右上三键样式（style 1）保持原左边距。
        let left = if self.settings_ui.display.window_button_style == 0 {
            ED_MENU_DOT_AREA
        } else {
            6
        };
        let mut x = mb.origin.x.0.saturating_add(left);
        let mut k = 0usize;
        while k < idx {
            x = x
                .saturating_add(text_w(ED_MENU_LABELS[k], 1).saturating_add(ED_MENU_BTN_PAD * 2))
                .saturating_add(ED_MENU_BTN_GAP);
            k += 1;
        }
        let w = text_w(ED_MENU_LABELS[idx], 1).saturating_add(ED_MENU_BTN_PAD * 2);
        rect(
            x,
            mb.origin.y.0
                .saturating_add(ED_MENUBAR_H.saturating_sub(ED_MENU_BTN_H) / 2),
            w,
            ED_MENU_BTN_H,
        )
    }

    /// 屏幕坐标 → 顶级菜单下标。
    pub(crate) fn editor_menu_button_at(&self, x: u16, y: u16) -> Option<usize> {
        let mut i = 0usize;
        while i < ED_MENU_COUNT {
            if rect_contains(self.editor_menu_button_rect(i), x, y) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    fn editor_menu_width(menu: usize) -> u16 {
        let entries = ED_MENUS[menu.min(ED_MENU_COUNT - 1)];
        let mut label_max = 0u16;
        let mut shortcut_max = 0u16;
        let mut has_sc = false;
        let mut has_check = false;
        let mut has_sub = false;
        let mut i = 0usize;
        while i < entries.len() {
            match entries[i] {
                Item(_, label, sc) => {
                    label_max = label_max.max(text_w(label, 1));
                    if !sc.is_empty() {
                        has_sc = true;
                        shortcut_max = shortcut_max.max(text_w(sc, 1));
                    }
                }
                Check(_, label, sc) => {
                    has_check = true;
                    label_max = label_max.max(text_w(label, 1));
                    if !sc.is_empty() {
                        has_sc = true;
                        shortcut_max = shortcut_max.max(text_w(sc, 1));
                    }
                }
                Sub(_, label) => {
                    has_sub = true;
                    label_max = label_max.max(text_w(label, 1));
                }
                Sep => {}
            }
            i += 1;
        }
        // 左：popup pad 6 + item pad 6；右：item pad 8 + item margin 6 = 14。
        let mut w = 12u16.saturating_add(label_max).saturating_add(14);
        if has_check {
            w = w.saturating_add(ED_MENU_CHECK_W);
        }
        if has_sc {
            w = w.saturating_add(18).saturating_add(shortcut_max);
        }
        if has_sub {
            w = w.saturating_add(20);
        }
        w.clamp(ED_MENU_MIN_W, ED_MENU_MAX_W)
    }

    fn editor_menu_height(menu: usize) -> u16 {
        let entries = ED_MENUS[menu.min(ED_MENU_COUNT - 1)];
        let mut h = ED_MENU_PAD_Y * 2;
        let mut i = 0usize;
        while i < entries.len() {
            h = h.saturating_add(match entries[i] {
                Sep => ED_MENU_SEP_H,
                _ => ED_MENU_ROW_H,
            });
            i += 1;
        }
        h
    }

    /// 第 `menu` 组下拉面板矩形（位于菜单栏正下方，横向夹紧在编辑器内容区内）。
    pub(crate) fn editor_menu_popup_rect(&self, menu: usize) -> Rect {
        let idx = menu.min(ED_MENU_COUNT - 1);
        let c = self.content_rect(crate::App::Editor);
        let btn = self.editor_menu_button_rect(idx);
        let w = Self::editor_menu_width(idx);
        let h = Self::editor_menu_height(idx);
        let max_x = c
            .origin
            .x
            .0
            .saturating_add(c.w.0.saturating_sub(w.saturating_add(4)));
        let x = btn.origin.x.0.max(c.origin.x.0.saturating_add(4)).min(max_x);
        let y = c.origin.y.0.saturating_add(ED_MENUBAR_H);
        rect(
            x,
            y,
            w.min(c.w.0.saturating_sub(8)),
            h.min(c.h.0.saturating_sub(ED_MENUBAR_H)),
        )
    }

    /// 下拉面板中第 `idx` 项的矩形（分隔条为整行宽，普通项左右各内缩 6px）。
    pub(crate) fn editor_menu_entry_rect(&self, menu: usize, idx: usize) -> Rect {
        let m = menu.min(ED_MENU_COUNT - 1);
        let entries = ED_MENUS[m];
        let p = self.editor_menu_popup_rect(m);
        let mut y = p.origin.y.0.saturating_add(ED_MENU_PAD_Y);
        let mut i = 0usize;
        while i < entries.len() && i < idx {
            y = y.saturating_add(match entries[i] {
                Sep => ED_MENU_SEP_H,
                _ => ED_MENU_ROW_H,
            });
            i += 1;
        }
        let is_sep = matches!(entries.get(idx), Some(Sep));
        let (x, w) = if is_sep {
            (p.origin.x.0, p.w.0)
        } else {
            (
                p.origin.x.0.saturating_add(ED_MENU_PAD_X),
                p.w.0.saturating_sub(ED_MENU_PAD_X * 2),
            )
        };
        rect(
            x,
            y,
            w,
            if is_sep { ED_MENU_SEP_H } else { ED_MENU_ROW_H },
        )
    }

    /// 当前展开菜单的屏幕坐标 → `(菜单下标, 项下标)`（分隔条与空白不命中）。
    pub(crate) fn editor_menu_entry_at(&self, x: u16, y: u16) -> Option<(usize, usize)> {
        if self.ed_menu_open < 0 {
            return None;
        }
        let m = (self.ed_menu_open as usize).min(ED_MENU_COUNT - 1);
        let entries = ED_MENUS[m];
        let p = self.editor_menu_popup_rect(m);
        if !rect_contains(p, x, y) {
            return None;
        }
        let mut i = 0usize;
        while i < entries.len() {
            if !matches!(entries[i], Sep) && rect_contains(self.editor_menu_entry_rect(m, i), x, y)
            {
                return Some((m, i));
            }
            i += 1;
        }
        None
    }

    /// `菜单 › 子菜单(kind)` 行在菜单项表中的下标。
    pub(crate) fn editor_menu_sub_index(menu: usize, kind: EdSubmenu) -> Option<usize> {
        ED_MENUS[menu.min(ED_MENU_COUNT - 1)]
            .iter()
            .position(|e| matches!(e, Sub(k, _) if *k == kind))
    }

    /// 当前展开的子菜单种类：`ed_sub_theme=false` 为语言模式，`true` 为主题。
    pub(crate) fn editor_submenu_kind(&self) -> EdSubmenu {
        if self.ed_sub_theme {
            EdSubmenu::Theme
        } else {
            EdSubmenu::Language
        }
    }

    /// 当前子菜单的选项数。
    pub(crate) fn editor_submenu_len(&self) -> usize {
        if self.ed_sub_theme {
            ED_THEME_LABELS.len()
        } else {
            ED_LANGS.len()
        }
    }

    fn editor_submenu_width(&self) -> u16 {
        let mut label_max = 0u16;
        if self.ed_sub_theme {
            let mut i = 0usize;
            while i < ED_THEME_LABELS.len() {
                label_max = label_max.max(text_w(ED_THEME_LABELS[i], 1));
                i += 1;
            }
        } else {
            let mut i = 0usize;
            while i < ED_LANGS.len() {
                label_max = label_max.max(text_w(ED_LANGS[i].label(), 1));
                i += 1;
            }
        }
        // 与主菜单同构：左 12 + 勾选列 20 + 标签 + 右 14。
        46u16.saturating_add(label_max).max(170)
    }

    /// 二级子菜单矩形（语言模式 / 主题；优先向父菜单右侧展开，不够则翻到左侧）。
    pub(crate) fn editor_submenu_rect(&self) -> Rect {
        if self.ed_menu_open < 0 {
            return rect(0, 0, 0, 0);
        }
        let m = (self.ed_menu_open as usize).min(ED_MENU_COUNT - 1);
        let kind = self.editor_submenu_kind();
        let Some(si) = Self::editor_menu_sub_index(m, kind) else {
            return rect(0, 0, 0, 0);
        };
        let row = self.editor_menu_entry_rect(m, si);
        let p = self.editor_menu_popup_rect(m);
        let c = self.content_rect(crate::App::Editor);
        let w = self.editor_submenu_width();
        let h = ED_MENU_PAD_Y * 2 + ED_MENU_ROW_H * self.editor_submenu_len() as u16;
        let right_limit = c
            .origin
            .x
            .0
            .saturating_add(c.w.0)
            .saturating_sub(w.saturating_add(4));
        let mut x = p.origin.x.0.saturating_add(p.w.0).saturating_sub(4);
        if x > right_limit {
            x = p
                .origin
                .x
                .0
                .saturating_sub(w.saturating_sub(4))
                .max(c.origin.x.0.saturating_add(4));
        }
        x = x.min(right_limit.max(c.origin.x.0.saturating_add(4)));
        let bottom_limit = c
            .origin
            .y
            .0
            .saturating_add(c.h.0)
            .saturating_sub(h.saturating_add(4));
        let y = row
            .origin
            .y
            .0
            .saturating_sub(ED_MENU_PAD_Y)
            .min(bottom_limit.max(c.origin.y.0.saturating_add(ED_MENUBAR_H)));
        rect(x, y, w.min(c.w.0.saturating_sub(8)), h)
    }

    /// 子菜单第 `i` 个选项矩形。
    pub(crate) fn editor_submenu_item_rect(&self, i: usize) -> Rect {
        let sm = self.editor_submenu_rect();
        rect(
            sm.origin.x.0.saturating_add(ED_MENU_PAD_X),
            sm.origin
                .y
                .0
                .saturating_add(ED_MENU_PAD_Y)
                .saturating_add((i as u16).saturating_mul(ED_MENU_ROW_H)),
            sm.w.0.saturating_sub(ED_MENU_PAD_X * 2),
            ED_MENU_ROW_H,
        )
    }

    /// 子菜单命中：子菜单展开且点击落在某个选项行上。
    pub(crate) fn editor_submenu_item_at(&self, x: u16, y: u16) -> Option<usize> {
        if !self.ed_sub_open || self.ed_menu_open < 0 {
            return None;
        }
        let sm = self.editor_submenu_rect();
        if !rect_contains(sm, x, y) {
            return None;
        }
        let mut i = 0usize;
        while i < self.editor_submenu_len() {
            if rect_contains(self.editor_submenu_item_rect(i), x, y) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// 动作当前是否可用（与工具栏/右键菜单保持一致的只读与分页规则）。
    pub(crate) fn editor_menu_item_enabled(&self, action: EdMenuAction) -> bool {
        let paged = self.editor.is_paged();
        let ro = self.ed_file.read_only;
        match action {
            A::NewTextFile
            | A::OpenFile
            | A::Save
            | A::CloseEditor
            | A::ToggleLineNumbers
            | A::ToggleIndentGuides
            | A::ToggleProjectPanel
            | A::ToggleMavenPanel
            | A::ToggleMaximize
            | A::GotoStart
            | A::GotoEnd
            | A::OpenTerminal
            | A::ClearTerminal
            | A::CloseTerminal
            | A::ShowShortcuts
            | A::AboutEditor => true,
            A::Undo => self.editor.can_undo(),
            A::Redo => self.editor.can_redo(),
            A::Cut => !paged && !ro && self.editor.selection_len() > 0,
            A::Copy => !paged && self.editor.selection_len() > 0,
            A::Paste => !paged && !ro && !self.editor.clip.is_empty(),
            A::Find | A::Replace => !paged,
            A::DuplicateLine | A::DeleteLine | A::MoveLineUp | A::MoveLineDown => {
                !paged && !ro && self.editor.byte_len() > 0
            }
            A::SelectAll
            | A::SelectLeft
            | A::SelectRight
            | A::SelectUp
            | A::SelectDown
            | A::SelectLine
            | A::SelectWord => !paged && self.editor.byte_len() > 0,
            A::GotoLineStart | A::GotoLineEnd | A::WordLeft | A::WordRight => !paged,
        }
    }

    /// 勾选态（查看菜单的两个开关）。
    pub(crate) fn editor_menu_item_checked(&self, action: EdMenuAction) -> bool {
        match action {
            A::ToggleLineNumbers => self.ed_show_lines,
            A::ToggleIndentGuides => self.ed_show_indent,
            A::ToggleProjectPanel => self.editor_ide_side_visible(),
            A::ToggleMavenPanel => self.editor_ide_right_visible(),
            _ => false,
        }
    }

    /// 菜单展开时指针悬停的控件矩形（供 `hover_rect_at` 与脏矩形追踪）。
    pub(crate) fn editor_menu_hover_rect(&self, x: u16, y: u16) -> Option<Rect> {
        if self.ed_menu_open < 0 {
            return None;
        }
        let m = (self.ed_menu_open as usize).min(ED_MENU_COUNT - 1);
        if let Some(bi) = self.editor_menu_button_at(x, y) {
            return Some(self.editor_menu_button_rect(bi));
        }
        if let Some(li) = self.editor_submenu_item_at(x, y) {
            return Some(self.editor_submenu_item_rect(li));
        }
        if let Some((_, idx)) = self.editor_menu_entry_at(x, y) {
            return Some(self.editor_menu_entry_rect(m, idx));
        }
        None
    }

    /// 指针在菜单展开时悬停切换顶级菜单 / 展开语言模式：返回是否需要整块重绘。
    pub(crate) fn editor_menu_hover_sync(&mut self, x: u16, y: u16) -> bool {
        if self.ed_menu_open < 0 {
            return false;
        }
        let cur = (self.ed_menu_open as usize).min(ED_MENU_COUNT - 1);
        if let Some(bi) = self.editor_menu_button_at(x, y) {
            if bi != cur {
                self.ed_menu_open = bi as i8;
                self.ed_sub_open = false;
                self.ed_sub_theme = false;
                return true;
            }
            return false;
        }
        if self.ed_sub_open && rect_contains(self.editor_submenu_rect(), x, y) {
            return false;
        }
        let pop = self.editor_menu_popup_rect(cur);
        if rect_contains(pop, x, y) {
            if let Some((_, idx)) = self.editor_menu_entry_at(x, y) {
                let want = match ED_MENUS[cur][idx] {
                    Sub(kind, _) => Some(kind),
                    _ => None,
                };
                let want_open = want.is_some();
                let want_theme = want == Some(EdSubmenu::Theme);
                if want_open != self.ed_sub_open || (want_open && want_theme != self.ed_sub_theme)
                {
                    self.ed_sub_open = want_open;
                    self.ed_sub_theme = want_theme;
                    return true;
                }
            }
        }
        false
    }

    /// 快捷键参考浮层矩形（居中于菜单栏以下的编辑区）。
    pub(crate) fn editor_help_rect(&self) -> Rect {
        let c = self.content_rect(crate::App::Editor);
        let top = c.origin.y.0.saturating_add(ED_MENUBAR_H);
        let avail_h = c.h.0.saturating_sub(ED_MENUBAR_H);
        let w = crate::ED_HELP_W.min(c.w.0.saturating_sub(24));
        let h = crate::ED_HELP_H.min(avail_h.saturating_sub(16));
        rect(
            c.origin
                .x
                .0
                .saturating_add(c.w.0.saturating_sub(w) / 2),
            top.saturating_add(avail_h.saturating_sub(h) / 2),
            w,
            h,
        )
    }
}