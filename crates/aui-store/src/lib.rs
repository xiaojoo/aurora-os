#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
//! Aurora 软件中心（独立应用包，ADR-862）。
//!
//! 从 `H:\host-ui-local\host-ui\src\store.rs` 移植状态机，并保持整个应用只依赖
//! 一个独立目录 `crates/aui-store/`：
//! - `lib.rs`：固定容量、零堆分配的软件目录 / 分区 / 分类 / 搜索 / 安装更新卸载状态机；
//! - `ui.rs`：布局命中与绘制指令（通过 [`StoreDraw`] 交给桌面适配器执行）。
//!
//! 本 crate 不持有任何全局状态，也不修改桌面其它应用；安装、更新、卸载只改动
//! 对应条目自己的 `state/progress`，因此每个软件条目都可以独立操作、独立删除。

use aui_core::Rect;
use ui::{Hit, Layout};

pub(crate) const STORE_APP_COUNT: usize = 10;
pub(crate) const STORE_SECTIONS: usize = 4;
pub(crate) const STORE_CATEGORIES: usize = 5;
pub(crate) const QUERY_CAP: usize = 48;

/// 分区标题（与 host-ui `store.rs` 一致）。
pub(crate) const SECTION_TITLES: [&str; STORE_SECTIONS] = ["推荐", "全部应用", "已安装", "更新"];
/// 侧栏悬停气泡文字。
pub(crate) const RAIL_LABELS: [&str; STORE_SECTIONS] = ["推荐", "全部应用", "已安装", "更新"];
/// 分类筛选文字（下标 0 = 全部）。
pub(crate) const CATEGORIES: [&str; STORE_CATEGORIES] = ["全部", "系统", "工具", "媒体", "开发"];

/// 软件状态（对应 host-ui `store::State`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppState {
    NotInstalled,
    Installing,
    Installed,
    UpdateAvailable,
    Updating,
}

impl AppState {
    pub const fn busy(self) -> bool {
        matches!(self, AppState::Installing | AppState::Updating)
    }
}

/// 四个分区：推荐 / 全部应用 / 已安装 / 更新。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    Featured,
    All,
    Installed,
    Updates,
}

impl Section {
    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn from_index(i: usize) -> Section {
        match i {
            1 => Section::All,
            2 => Section::Installed,
            3 => Section::Updates,
            _ => Section::Featured,
        }
    }

    pub const fn title(self) -> &'static str {
        SECTION_TITLES[self.index()]
    }
}

/// 软件列表图标（资源名在桌面绘制适配器里映射到自绘图标）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreIcon {
    /// 软件中心（侧栏推荐）。
    Store,
    /// 全部应用（九宫格）。
    Grid,
    /// 更新（环形箭头）。
    Refresh,
    /// 终端。
    Terminal,
    /// 浏览器（地球）。
    Globe,
    /// 文本编辑。
    Edit,
    /// 音乐。
    Music,
    /// 相机。
    Camera,
    /// 安全中心。
    Shield,
    /// 图片。
    Image,
    /// 磁盘工具。
    Drive,
    /// 调试器（活动波形）。
    Activity,
}

/// 软件条目。所有字段都只属于本条目，安装/卸载不会波及其它软件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct App {
    pub(crate) name: &'static str,
    pub(crate) detail: &'static str,
    pub(crate) icon: StoreIcon,
    /// 0 全部 / 1 系统 / 2 工具 / 3 媒体 / 4 开发。
    pub(crate) category: i32,
    pub(crate) state: AppState,
    /// 安装/更新进度，千分比 0..=1000（避免浮点与 Eq 比较问题）。
    pub(crate) progress: u16,
    pub(crate) system: bool,
}

const fn app(
    name: &'static str,
    detail: &'static str,
    icon: StoreIcon,
    category: i32,
    state: AppState,
    system: bool,
) -> App {
    App {
        name,
        detail,
        icon,
        category,
        state,
        progress: 0,
        system,
    }
}

/// 软件中心状态（固定 10 条目录 + 分区/分类/搜索/滚动/焦点，全程零堆分配）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    apps: [App; STORE_APP_COUNT],
    section: Section,
    category: i32,
    query: [u8; QUERY_CAP],
    query_len: u8,
    search_focus: bool,
    scroll: u16,
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl Store {
    /// 创建默认软件目录（与 host-ui `Store::new()` 初始状态一致）。
    pub const fn new() -> Self {
        Store {
            apps: [
                app(
                    "终端",
                    "系统内置 · 1.0.3",
                    StoreIcon::Terminal,
                    1,
                    AppState::Installed,
                    true,
                ),
                app(
                    "浏览器",
                    "系统内置 · 0.9.3",
                    StoreIcon::Globe,
                    1,
                    AppState::UpdateAvailable,
                    true,
                ),
                app(
                    "文本编辑",
                    "系统内置 · 0.9.3",
                    StoreIcon::Edit,
                    1,
                    AppState::Installed,
                    true,
                ),
                app(
                    "音乐",
                    "社区软件 · 2.1.0",
                    StoreIcon::Music,
                    3,
                    AppState::NotInstalled,
                    false,
                ),
                app(
                    "相机",
                    "系统内置 · 0.9.3",
                    StoreIcon::Camera,
                    1,
                    AppState::Installed,
                    true,
                ),
                app(
                    "安全中心",
                    "社区软件 · 1.0.0",
                    StoreIcon::Shield,
                    2,
                    AppState::Installed,
                    false,
                ),
                app(
                    "图片",
                    "社区软件 · 1.4.2",
                    StoreIcon::Image,
                    3,
                    AppState::NotInstalled,
                    false,
                ),
                app(
                    "磁盘工具",
                    "系统内置 · 0.9.3",
                    StoreIcon::Drive,
                    2,
                    AppState::Installed,
                    true,
                ),
                app(
                    "代码编辑器",
                    "开发工具 · 3.2.0",
                    StoreIcon::Edit,
                    4,
                    AppState::NotInstalled,
                    false,
                ),
                app(
                    "调试器",
                    "开发工具 · 1.8.1",
                    StoreIcon::Activity,
                    4,
                    AppState::NotInstalled,
                    false,
                ),
            ],
            section: Section::Featured,
            category: 0,
            query: [0u8; QUERY_CAP],
            query_len: 0,
            search_focus: false,
            scroll: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn apps(&self) -> &[App; STORE_APP_COUNT] {
        &self.apps
    }


    pub(crate) fn section(&self) -> Section {
        self.section
    }

    /// 切换分区；只有真的换了分区才回到列表顶部。
    pub(crate) fn set_section(&mut self, section: Section) -> bool {
        if self.section == section {
            return false;
        }
        self.section = section;
        self.scroll = 0;
        true
    }

    pub(crate) fn category(&self) -> i32 {
        self.category
    }

    pub(crate) fn set_category(&mut self, category: i32) -> bool {
        let next = category.clamp(0, (STORE_CATEGORIES - 1) as i32);
        if self.category == next {
            return false;
        }
        self.category = next;
        self.scroll = 0;
        true
    }

    /// 当前搜索词（UTF-8，无效时返回空串；输入路径只允许 ASCII，保证合法）。
    pub(crate) fn query(&self) -> &str {
        core::str::from_utf8(&self.query[..self.query_len as usize]).unwrap_or("")
    }

    /// 搜索框当前是否持有键盘焦点。
    pub fn search_focus(&self) -> bool {
        self.search_focus
    }

    pub(crate) fn focus_search(&mut self) -> bool {
        if self.search_focus {
            return false;
        }
        self.search_focus = true;
        true
    }

    /// 让搜索框失焦；返回焦点/视觉是否有变化。
    pub fn blur_search(&mut self) -> bool {
        if !self.search_focus {
            return false;
        }
        self.search_focus = false;
        true
    }

    /// 设置搜索词（宿主测试 / 未来的剪贴板粘贴用）；超过上限时按字符边界截断。
    #[cfg(test)]
    pub(crate) fn set_query(&mut self, query: &str) -> bool {
        let mut end = query.len().min(QUERY_CAP);
        while end > 0 && !query.is_char_boundary(end) {
            end -= 1;
        }
        let bytes = query.as_bytes();
        if bytes[..end] == self.query[..self.query_len as usize] {
            return false;
        }
        self.query[..end].copy_from_slice(&bytes[..end]);
        self.query_len = end as u8;
        self.scroll = 0;
        true
    }

    #[cfg(test)]
    pub(crate) fn clear_query(&mut self) -> bool {
        if self.query_len == 0 {
            return false;
        }
        self.query_len = 0;
        self.scroll = 0;
        true
    }

    /// 搜索框聚焦时追加可打印 ASCII；满 48 字节后拒绝追加。
    pub(crate) fn push_ascii(&mut self, byte: u8) -> bool {
        if !self.search_focus || !(0x20..=0x7E).contains(&byte) {
            return false;
        }
        let len = self.query_len as usize;
        if len >= QUERY_CAP {
            return false;
        }
        self.query[len] = byte;
        self.query_len += 1;
        self.scroll = 0;
        true
    }

    /// 退格：按 UTF-8 字符边界删掉最后一个字符（粘贴中文也能正确回删）。
    pub(crate) fn backspace(&mut self) -> bool {
        if !self.search_focus || self.query_len == 0 {
            return false;
        }
        let mut len = self.query_len as usize - 1;
        while len > 0 && (self.query[len] & 0xC0) == 0x80 {
            len -= 1;
        }
        self.query_len = len as u8;
        self.scroll = 0;
        true
    }

    /// 键盘输入（仅聚焦搜索框时消费）：可打印 ASCII / 退格 / Enter / Esc。
    /// 键盘输入（仅聚焦搜索框时消费）；返回界面是否有变化。
    pub fn key(&mut self, key: u8) -> bool {
        if !self.search_focus {
            return false;
        }
        match key {
            0x08 => self.backspace(),
            0x1B | 0x0A | 0x0D => self.blur_search(),
            0x20..=0x7E => self.push_ascii(key),
            _ => false,
        }
    }

    fn in_section(&self, app: &App) -> bool {
        match self.section {
            Section::Featured => matches!(
                app.state,
                AppState::NotInstalled | AppState::Installing
            ),
            Section::All => true,
            Section::Installed => matches!(
                app.state,
                AppState::Installed | AppState::UpdateAvailable | AppState::Updating
            ),
            Section::Updates => {
                matches!(app.state, AppState::UpdateAvailable | AppState::Updating)
            }
        }
    }

    fn matches(&self, app: &App) -> bool {
        if !self.in_section(app) {
            return false;
        }
        if self.category != 0 && app.category != self.category {
            return false;
        }
        let query = self.query().trim();
        if query.is_empty() {
            return true;
        }
        contains_ascii_ci(app.name, query) || contains_ascii_ci(app.detail, query)
    }

    /// 当前筛选下可见条目数量。
    pub(crate) fn visible_count(&self) -> usize {
        self.apps.iter().filter(|a| self.matches(a)).count()
    }

    /// 第 `slot` 个可见条目：`(在目录里的全局下标, 条目)`。
    pub(crate) fn visible_at(&self, slot: usize) -> Option<(usize, &App)> {
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, a)| self.matches(a))
            .nth(slot)
    }

    /// 全局下标在可见列表中的槽位（命中卡片按钮时用）。
    #[cfg(test)]
    pub(crate) fn visible_slot_of(&self, index: usize) -> Option<usize> {
        let mut slot = 0usize;
        for (i, app) in self.apps.iter().enumerate() {
            if self.matches(app) {
                if i == index {
                    return Some(slot);
                }
                slot += 1;
            }
        }
        None
    }

    /// 待更新数量（右侧角标 + 「更新」分区全部更新按钮）。
    pub(crate) fn update_count(&self) -> usize {
        self.apps
            .iter()
            .filter(|a| matches!(a.state, AppState::UpdateAvailable | AppState::Updating))
            .count()
    }

    /// 是否有软件正在安装或更新。
    pub fn busy(&self) -> bool {
        self.apps.iter().any(|a| a.state.busy())
    }

    /// 按名称查询软件当前是否处于已安装状态（含待更新/更新中；不含安装中/未安装）。
    ///
    /// 桌面用它在软件中心卸载/重装独立应用（如安全中心）后同步窗口与状态。
    pub fn is_installed(&self, name: &str) -> bool {
        self.apps.iter().any(|a| {
            a.name == name
                && matches!(
                    a.state,
                    AppState::Installed | AppState::UpdateAvailable | AppState::Updating
                )
        })
    }

    /// 点击软件卡片按钮：安装 / 更新 / 卸载。
    ///
    /// 规则与主流软件管理一致：
    /// - 未安装 → 安装中；有更新 → 更新中；
    /// - 已安装且非系统内置 → 卸载并回到未安装；
    /// - 系统内置不可卸载，进行中的条目不可重复触发。
    pub(crate) fn act(&mut self, index: usize) -> bool {
        let Some(app) = self.apps.get_mut(index) else {
            return false;
        };
        match app.state {
            AppState::NotInstalled => {
                app.state = AppState::Installing;
                app.progress = 0;
                true
            }
            AppState::UpdateAvailable => {
                app.state = AppState::Updating;
                app.progress = 0;
                true
            }
            AppState::Installed if !app.system => {
                app.state = AppState::NotInstalled;
                app.progress = 0;
                true
            }
            _ => false,
        }
    }

    /// 更新分区「全部更新」：把所有待更新条目各自切到更新中。
    pub(crate) fn update_all(&mut self) -> bool {
        let mut changed = false;
        let mut i = 0usize;
        while i < STORE_APP_COUNT {
            if self.apps[i].state == AppState::UpdateAvailable {
                changed |= self.act(i);
            }
            i += 1;
        }
        changed
    }

    /// 推进一步（调用方每 80ms 调用一次）：各条目独立按自己的速度前进，满 1000 完成。
    /// 推进一步（调用方每 80ms 调用一次）；返回是否推进了任何进行中的条目。
    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        let mut i = 0usize;
        while i < STORE_APP_COUNT {
            let app = &mut self.apps[i];
            if app.state.busy() {
                let step = 30u16 + (i as u16 % 10) * 2;
                let next = app.progress.saturating_add(step);
                if next >= 1000 {
                    app.progress = 0;
                    app.state = AppState::Installed;
                } else {
                    app.progress = next;
                }
                changed = true;
            }
            i += 1;
        }
        changed
    }

    pub(crate) fn scroll(&self) -> u16 {
        self.scroll
    }

    #[cfg(test)]
    pub(crate) fn set_scroll(&mut self, scroll: u16) -> bool {
        if self.scroll == scroll {
            return false;
        }
        self.scroll = scroll;
        true
    }

    /// 滚轮滚动正文：每格 60px，按当前内容高度夹紧；返回滚动位置是否有变化。
    pub fn wheel(&mut self, content: Rect, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        let layout = Layout::new(self, content);
        let cur = self.scroll.min(layout.max_scroll) as i32;
        let next = (cur + delta.signum() * WHEEL_STEP).clamp(0, layout.max_scroll as i32) as u16;
        if next == self.scroll {
            return false;
        }
        self.scroll = next;
        true
    }

    /// 键盘翻页 / 方向键滚动（像素步长由调用方给出，正数向下）。
    /// 键盘翻页/方向键滚动正文；返回滚动位置是否有变化。
    pub fn scroll_by_pixels(&mut self, content: Rect, pixels: i32) -> bool {
        if pixels == 0 {
            return false;
        }
        let layout = Layout::new(self, content);
        let cur = self.scroll.min(layout.max_scroll) as i32;
        let next = (cur + pixels).clamp(0, layout.max_scroll as i32) as u16;
        if next == self.scroll {
            return false;
        }
        self.scroll = next;
        true
    }

    /// 点击软件中心正文：返回内容是否有视觉变化。
    pub fn click(&mut self, content: Rect, x: u16, y: u16) -> bool {
        let layout = Layout::new(self, content);
        let hit = layout.hit_test(self, x, y);
        let mut changed = false;
        match hit {
            Some(Hit::Rail(i)) => {
                changed |= self.blur_search();
                changed |= self.set_section(Section::from_index(i as usize));
            }
            Some(Hit::Search) => {
                changed |= self.focus_search();
            }
            Some(Hit::Category(i)) => {
                changed |= self.blur_search();
                changed |= self.set_category(i as i32);
            }
            Some(Hit::UpdateAll) => {
                changed |= self.blur_search();
                changed |= self.update_all();
            }
            Some(Hit::Action(index)) => {
                changed |= self.blur_search();
                changed |= self.act(index);
            }
            None => {
                changed |= self.blur_search();
            }
        }
        let next = Layout::new(self, content);
        if self.scroll > next.max_scroll {
            self.scroll = next.max_scroll;
            changed = true;
        }
        changed
    }

    /// 指针下方的可交互控件矩形（用于 hover 脏区与手形指针）。
    pub fn hover_rect(&self, content: Rect, x: u16, y: u16) -> Option<Rect> {
        Layout::new(self, content).hover_rect(self, x, y)
    }
}

/// 滚轮一格滚动的像素数（host-ui Flickable 单格 60px）。
const WHEEL_STEP: i32 = 60;

/// 仅折叠 ASCII 大小写的子串匹配（UTF-8 续字节 ≥0x80，不受影响）。
fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    if n.len() > h.len() {
        return false;
    }
    let mut i = 0usize;
    while i + n.len() <= h.len() {
        let mut k = 0usize;
        while k < n.len() && h[i + k].to_ascii_lowercase() == n[k].to_ascii_lowercase() {
            k += 1;
        }
        if k == n.len() {
            return true;
        }
        i += 1;
    }
    false
}

mod ui;
pub use ui::{paint, Palette, StoreDraw, TextAlign};

#[cfg(test)]
mod tests {
    use super::*;

    fn names(store: &Store) -> std::vec::Vec<&'static str> {
        let mut out = std::vec::Vec::new();
        let mut i = 0usize;
        while let Some((_, app)) = store.visible_at(i) {
            out.push(app.name);
            i += 1;
        }
        out
    }

    #[test]
    fn seed_matches_host_ui_catalog() {
        let s = Store::new();
        assert_eq!(s.section(), Section::Featured);
        assert_eq!(s.category(), 0);
        assert_eq!(s.apps().len(), STORE_APP_COUNT);
        assert_eq!(names(&s), std::vec!["音乐", "图片", "代码编辑器", "调试器"]);
        assert_eq!(s.update_count(), 1);
        assert!(!s.busy());
        assert_eq!(s.apps()[0].name, "终端");
        assert_eq!(s.apps()[0].detail, "系统内置 · 1.0.3");
        assert_eq!(s.apps()[0].icon, StoreIcon::Terminal);
        assert!(s.apps()[0].system);
        // 安全中心：社区软件、可卸载、初始已安装。
        assert_eq!(s.apps()[5].name, "安全中心");
        assert_eq!(s.apps()[5].detail, "社区软件 · 1.0.0");
        assert_eq!(s.apps()[5].icon, StoreIcon::Shield);
        assert_eq!(s.apps()[5].category, 2);
        assert_eq!(s.apps()[5].state, AppState::Installed);
        assert!(!s.apps()[5].system);
        assert!(s.is_installed("安全中心"));
        assert!(s.is_installed("终端"));
        assert!(!s.is_installed("音乐"));
        assert!(!s.is_installed("不存在"));
        assert_eq!(s.apps()[9].icon, StoreIcon::Activity);
    }

    #[test]
    fn featured_lists_only_not_installed() {
        let s = Store::new();
        assert_eq!(names(&s), std::vec!["音乐", "图片", "代码编辑器", "调试器"]);
    }

    #[test]
    fn installed_and_updates_sections() {
        let mut s = Store::new();
        s.set_section(Section::Installed);
        assert_eq!(
            names(&s),
            std::vec!["终端", "浏览器", "文本编辑", "相机", "安全中心", "磁盘工具"]
        );
        s.set_section(Section::Updates);
        assert_eq!(names(&s), std::vec!["浏览器"]);
        s.set_section(Section::All);
        assert_eq!(s.visible_count(), 10);
    }

    #[test]
    fn category_filter_narrows_catalog() {
        let mut s = Store::new();
        s.set_section(Section::All);
        s.set_category(3);
        assert_eq!(names(&s), std::vec!["音乐", "图片"]);
        s.set_category(4);
        assert_eq!(names(&s), std::vec!["代码编辑器", "调试器"]);
        s.set_category(2);
        assert_eq!(names(&s), std::vec!["安全中心", "磁盘工具"]);
        s.set_category(99);
        assert_eq!(s.category(), 4);
    }

    #[test]
    fn search_matches_name_and_detail_case_insensitively() {
        let mut s = Store::new();
        s.set_section(Section::All);
        s.set_query(" 编辑 ");
        assert_eq!(names(&s), std::vec!["文本编辑", "代码编辑器"]);
        s.set_query("0.9.3");
        assert_eq!(s.visible_count(), 4);
        s.set_query("code");
        assert_eq!(s.visible_count(), 0);
        s.clear_query();
        assert_eq!(s.query(), "");
        assert_eq!(s.visible_count(), 10);
    }

    #[test]
    fn search_input_is_fixed_capacity_and_utf8_safe() {
        let mut s = Store::new();
        s.focus_search();
        assert!(s.push_ascii(b'a'));
        assert!(s.push_ascii(b'b'));
        assert!(s.backspace());
        assert_eq!(s.query(), "a");
        s.set_query("图片");
        assert!(s.backspace());
        assert_eq!(s.query(), "图");
        assert!(s.backspace());
        assert_eq!(s.query(), "");
        assert!(!s.backspace());
        for _ in 0..80 {
            s.push_ascii(b'x');
        }
        assert_eq!(s.query().len(), QUERY_CAP);
        assert!(!s.push_ascii(b'y'));
        assert!(s.key(0x1B));
        assert!(!s.search_focus());
        assert!(!s.key(b'z'));
    }

    #[test]
    fn install_moves_through_progress_to_installed() {
        let mut s = Store::new();
        s.set_section(Section::All);
        // 3 = 音乐（社区软件、未安装）
        assert!(s.act(3));
        assert_eq!(s.apps()[3].state, AppState::Installing);
        assert_eq!(s.apps()[3].progress, 0);
        assert!(s.busy());
        assert!(s.tick());
        assert_eq!(s.apps()[3].progress, 36);
        // 其它条目不得被同时推进
        assert_eq!(s.apps()[6].state, AppState::NotInstalled);
        let mut guard = 0;
        while s.apps()[3].state == AppState::Installing && guard < 100 {
            s.tick();
            guard += 1;
        }
        assert_eq!(s.apps()[3].state, AppState::Installed);
        assert_eq!(s.apps()[3].progress, 0);
        assert!(!s.busy());
    }

    #[test]
    fn uninstall_removes_only_that_non_system_app() {
        let mut s = Store::new();
        s.set_section(Section::All);
        assert!(s.act(3));
        while s.apps()[3].state != AppState::Installed {
            s.tick();
        }
        assert!(s.act(3));
        assert_eq!(s.apps()[3].state, AppState::NotInstalled);
        assert_eq!(s.apps()[6].state, AppState::NotInstalled);
        assert_eq!(s.apps()[0].state, AppState::Installed);
        // 系统内置已安装不可卸载
        assert!(!s.act(0));
        assert_eq!(s.apps()[0].state, AppState::Installed);
        // 进行中不可重复点击
        assert!(s.act(3));
        assert!(!s.act(3));
        assert_eq!(s.apps()[3].state, AppState::Installing);
    }

    #[test]
    fn each_community_app_can_be_removed_independently() {
        let community = [3usize, 5, 6, 8, 9];
        let mut s = Store::new();
        s.set_section(Section::All);
        for &idx in &community {
            if s.apps()[idx].state == AppState::NotInstalled {
                assert!(s.act(idx), "{} 应可安装", s.apps()[idx].name);
            }
            while s.apps()[idx].state != AppState::Installed {
                s.tick();
            }
        }
        for &idx in &community {
            let before: std::vec::Vec<AppState> =
                s.apps().iter().map(|a| a.state).collect();
            assert!(s.act(idx), "{} 应可卸载", s.apps()[idx].name);
            assert_eq!(s.apps()[idx].state, AppState::NotInstalled);
            assert!(!s.is_installed(s.apps()[idx].name));
            for (other, state) in before.iter().enumerate() {
                if other != idx {
                    assert_eq!(s.apps()[other].state, *state);
                }
            }
        }
        // 逐一重装后 is_installed 恢复。
        for &idx in &community {
            assert!(s.act(idx), "{} 应可重装", s.apps()[idx].name);
            assert!(!s.is_installed(s.apps()[idx].name), "安装中不算已安装");
            while s.apps()[idx].state != AppState::Installed {
                s.tick();
            }
            assert!(s.is_installed(s.apps()[idx].name));
        }
    }

    #[test]
    fn security_center_uninstall_and_reinstall_roundtrip() {
        let mut s = Store::new();
        s.set_section(Section::All);
        let idx = 5usize;
        assert_eq!(s.apps()[idx].name, "安全中心");
        assert!(s.apps()[idx].state == AppState::Installed && !s.apps()[idx].system);
        assert!(s.is_installed("安全中心"));
        // 已安装且非系统内置：点一次直接卸载。
        assert!(s.act(idx));
        assert_eq!(s.apps()[idx].state, AppState::NotInstalled);
        assert_eq!(s.apps()[idx].progress, 0);
        assert!(!s.is_installed("安全中心"));
        // 再点进入安装中，安装中不可重复点击。
        assert!(s.act(idx));
        assert_eq!(s.apps()[idx].state, AppState::Installing);
        assert!(!s.is_installed("安全中心"));
        assert!(!s.act(idx));
        let mut guard = 0;
        while s.apps()[idx].state == AppState::Installing && guard < 100 {
            s.tick();
            guard += 1;
        }
        assert_eq!(s.apps()[idx].state, AppState::Installed);
        assert!(s.is_installed("安全中心"));
        // 其它条目不受影响。
        assert!(s.apps()[0].system && s.apps()[0].state == AppState::Installed);
    }

    #[test]
    fn update_and_update_all_advance_independently() {
        let mut s = Store::new();
        s.set_section(Section::Updates);
        assert_eq!(s.update_count(), 1);
        assert!(s.update_all());
        assert_eq!(s.apps()[1].state, AppState::Updating);
        assert_eq!(s.apps()[5].state, AppState::Installed);
        s.tick();
        // 1 的步长 32，安全中心不再属于待更新条目
        assert_eq!(s.apps()[1].progress, 32);
        assert_eq!(s.apps()[5].progress, 0);
        for _ in 0..60 {
            s.tick();
        }
        assert_eq!(s.apps()[1].state, AppState::Installed);
        assert_eq!(s.apps()[5].state, AppState::Installed);
        assert_eq!(s.update_count(), 0);
        assert!(!s.update_all());
    }

    #[test]
    fn section_category_and_query_reset_scroll() {
        let mut s = Store::new();
        s.set_scroll(40);
        assert!(s.set_section(Section::All));
        assert_eq!(s.scroll(), 0);
        s.set_scroll(30);
        assert!(s.set_category(1));
        assert_eq!(s.scroll(), 0);
        s.set_scroll(20);
        s.focus_search();
        assert!(s.push_ascii(b'x'));
        assert_eq!(s.scroll(), 0);
        assert!(!s.set_section(Section::All));
        assert!(!s.set_category(1));
    }
}