//! 文件列表共用模型中的选择位和主槽 sel；弹层或输入框占用焦点时只读。

use crate::{
    apps::files::DIR_ENTRY_CAP, rect, rect_intersect, settings_access::UI_TAB, App, Desktop,
    FileEntry, Rect, Update,
};
use aui_core::{A11y, Role};
use aui_editor::{UI_DOWN, UI_END, UI_HOME, UI_PAGE_DOWN, UI_PAGE_UP, UI_SHIFT, UI_UP};

pub(crate) const CHECK_WIDTH: u16 = 34;

/// 当前桌面中的条目标识，不能把滚动后的屏幕行号当作身份。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileNodeId {
    generation: u64,
    directory: u8,
    stored: u8,
    entry: FileEntry,
}

/// 文件列表行支持的动作，不涉及文件系统写入。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileNodeAction {
    /// 独占选择并聚焦，重复执行也不会打开。
    Focus,
    /// 和 Enter 一样，仅打开当前唯一选中的可打开项。
    Activate,
}

/// 屏幕中一行的瞬时快照。名称来自目录项，不把动态文本塞进静态 A11y 标签。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileNode {
    /// 动作目标；换目录、替换快照或重排后需重新查询。
    pub id: FileNodeId,
    /// 所属列表。
    pub parent: A11y,
    /// 行的角色与类型。
    pub info: A11y,
    /// 裁剪后的行操作热区，不含复选框和可用滚动条。
    pub bounds: Rect,
    /// 多选时可能有多个选中项。
    pub selected: bool,
    /// 仅活动窗口的可见主选项持有焦点。
    pub focused: bool,
    /// 列表是否拥有输入权。
    pub enabled: bool,
    /// 当前允许的动作；执行时重新验证。
    pub actions: &'static [FileNodeAction],
}

impl FileNode {
    /// 模型中的完整文件名（包括扩展名）。
    pub fn name(&self) -> &str {
        self.id.entry.name()
    }
}

impl Desktop {
    pub(super) fn files_list_active(&self) -> bool {
        self.focused_app() == Some(App::Files)
            && !self.ctx.open
            && !self.launcher_open
            && !self.control_open
            && self.ed_menu_open < 0
            && !self.ed_help_open
            && !self.files.menu_open
            && !self.files.more_open
            && !self.files.any_input_focus()
    }

    fn files_items(&self) -> impl Iterator<Item = (usize, FileNode)> + '_ {
        use FileNodeAction::{Activate, Focus};
        let win = &self.wins[App::Files.index()];
        let mut indices = [0; DIR_ENTRY_CAP];
        let count = if win.open && !win.minimized {
            self.files.visible_indices(&mut indices)
        } else {
            0
        };
        let page = self.files_max_rows();
        let top = self.files.scroll as usize;
        let enabled = self.files_list_active();
        let (w, h) = self.screen();
        let clip = rect_intersect(self.content_rect(App::Files), rect(0, 0, w, h));
        indices
            .into_iter()
            .take(count)
            .enumerate()
            .skip(top)
            .take(page)
            .filter_map(move |(row, stored)| {
                let entry = *self.files.row_entry(row)?;
                let mut r = self.files_row_rect(row - top);
                if count > page {
                    let right = self.files_scroll_rail().origin.x.0;
                    r.w.0 = r.w.0.min(right.saturating_sub(r.origin.x.0));
                }
                if self.files.show_checkboxes {
                    r.origin.x.0 = r.origin.x.0.saturating_add(CHECK_WIDTH);
                    r.w.0 = r.w.0.saturating_sub(CHECK_WIDTH);
                }
                let bounds = rect_intersect(clip?, r)?;
                let selected = self.files.is_selected_stored(stored as usize);
                let focused = enabled && selected && self.files.sel == i16::from(stored);
                let can_open = focused
                    && self.files.selected_count() == 1
                    && !self.files.is_trash()
                    && (!entry.is_dir() || self.files.tree_parent(entry.child()).is_some());
                let id = FileNodeId {
                    generation: self.files.list_generation,
                    directory: self.files.cur_slot(),
                    stored,
                    entry,
                };
                let label = if entry.is_dir() {
                    "文件夹"
                } else {
                    "文件"
                };
                let node = FileNode {
                    id,
                    parent: A11y::new(Role::List, "文件列表"),
                    info: A11y::new(Role::Button, label),
                    bounds,
                    selected,
                    focused,
                    enabled,
                    actions: if can_open {
                        &[Focus, Activate]
                    } else if enabled {
                        &[Focus]
                    } else {
                        &[]
                    },
                };
                Some((row, node))
            })
    }

    /// 按绘制顺序读取视口内的条目；隐藏或最小化窗口不提供节点。
    pub fn files_nodes(&self, mut visit: impl FnMut(FileNode)) {
        for (_, node) in self.files_items() {
            visit(node);
        }
    }

    /// 只接受仍在视口内且仍允许该动作的节点。旧标识绝不退回到行号打开。
    pub fn files_action(&mut self, id: FileNodeId, action: FileNodeAction) -> Update {
        let target = self
            .files_items()
            .find(|(_, n)| n.id == id && n.actions.contains(&action));
        let Some((row, _)) = target else {
            return Update::none();
        };
        match action {
            FileNodeAction::Focus => {
                self.files.select_row(row);
                Update::one(self.content_rect(App::Files))
            }
            FileNodeAction::Activate => self.files_click_row(row),
        }
    }

    pub(crate) fn files_click_row(&mut self, row: usize) -> Update {
        let mut update = Update::one(self.content_rect(App::Files));
        if let Some(target) = self.files.activate_row(row) {
            update.merge(self.open_target(target, self.files.cur_slot()));
        }
        update
    }

    pub(crate) fn files_nav_key(&mut self, k: u8) -> Update {
        if !self.files_list_active() {
            return Update::none();
        }
        if k == b'\r' {
            let target = self
                .files_items()
                .find(|(_, n)| n.actions.contains(&FileNodeAction::Activate));
            return match target {
                Some((row, _)) => self.files_click_row(row),
                None => Update::none(),
            };
        }

        let page = self.files_max_rows();
        let mut indices = [0; DIR_ENTRY_CAP];
        let count = self.files.visible_indices(&mut indices);
        if page == 0 || count == 0 {
            return Update::none();
        }
        // sel 是存储下标；隐藏项和搜索结果会让可见行号不连续地映射到存储槽。
        let current = indices[..count].iter().position(|&i| {
            i16::from(i) == self.files.sel && self.files.is_selected_stored(i as usize)
        });
        let top = self.files.scroll as usize;
        let single = self.files.selected_count() == 1;

        // 直接匹配原键值，不把带修饰键的组合降级为普通移动。
        let last = count - 1;
        let row = match k {
            b'\t' | UI_TAB => current.map_or(0, |r| (r + 1) % count),
            _ if k == UI_TAB | UI_SHIFT => current.map_or(last, |r| (r + last) % count),
            UI_HOME => 0,
            UI_END => last,
            UI_UP | UI_PAGE_UP => {
                let step = if k == UI_UP { 1 } else { page };
                current.map_or(last, |r| r.saturating_sub(step))
            }
            UI_DOWN | UI_PAGE_DOWN => {
                let step = if k == UI_DOWN { 1 } else { page };
                current.map_or(0, |r| (r + step).min(last))
            }
            _ => return Update::none(),
        };
        let changed = !single || current != Some(row);
        if changed {
            self.files.select_row(row);
        }
        // 即使停在首尾，滚轮或缩放也可能已将选中行移出视口。
        self.files.scroll = top.clamp((row + 1).saturating_sub(page), row) as u8;
        self.files.clamp_scroll(page);
        if changed || top != self.files.scroll as usize {
            Update::one(self.content_rect(App::Files))
        } else {
            Update::none()
        }
    }
}
