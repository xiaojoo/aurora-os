//! 辅助功能页。逻辑布局以内容区为原点，缩放后再滚动，坐标使用半开区间。
//! 读屏或测试客户端每次遍历都从当前设置读取，不保存第二份业务状态。

use crate::apps::settings::AccessState;
use crate::settings_layout::{seg_rect, slider_rect, toggle_rect, SLayout, Section};
use crate::*;
use aui_core::{A11y, Role};

/// 带修饰位的 Tab 扩展键。无修饰时也接受字符流中的 '\t'。
pub const UI_TAB: u8 = 0x89;

/// 子节点标识与排版顺序无关。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AccessId {
    ReduceTransparency = 1,
    ReduceMotion = 2,
    HighContrast = 3,
    TextSize = 4,
    CursorSize = 5,
    MonoAudio = 6,
    VisualAlerts = 7,
    Captions = 8,
    ScreenReader = 9,
    StickyKeys = 10,
    SlowKeys = 11,
    KeyboardNav = 12,
    KeyRepeat = 13,
}

/// 父节点。其下各控件按遍历顺序排列。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessGroup {
    Vision,
    Hearing,
    Interaction,
}

/// 设备端与自动化客户端共用的操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessAction {
    /// 必要时滚动到对应控件。
    Focus,
    /// 切换开关，或循环选择下一项。
    Activate,
    /// 设置分段序号或滑块的千分值。超界值将被拒绝。
    Set(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessValue {
    Toggle(bool),
    Choice(&'static [&'static str; 3], u8),
    Slider(u16),
}

impl AccessValue {
    fn semantics(self, label: &'static str) -> A11y {
        match self {
            Self::Toggle(on) => A11y::with_value(Role::Checkbox, label, if on { "开" } else { "关" }),
            Self::Choice(labels, i) => A11y::with_value(Role::Radio, label, labels[i as usize]),
            // 滑块实时数值由 AccessValue::Slider 携带，避免分配或缓存格式化字符串。
            Self::Slider(_) => A11y::new(Role::Slider, label),
        }
    }

    fn actions(self) -> &'static [AccessActionKind] {
        use AccessActionKind::*;
        match self {
            Self::Toggle(_) => &[Focus, Activate],
            Self::Choice(_, _) => &[Focus, Activate, Set],
            Self::Slider(_) => &[Focus, Set],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessActionKind {
    Focus,
    Activate,
    Set,
}

/// 一次访问信息快照。屏幕坐标均已扣除滚动量并裁剪，None 表示滚出视口。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessNode {
    pub id: AccessId,
    pub group: AccessGroup,
    pub parent: A11y,
    pub info: A11y,
    pub value: AccessValue,
    pub row_bounds: Option<Rect>,
    pub bounds: Option<Rect>,
    pub focused: bool,
    pub enabled: bool,
    pub actions: &'static [AccessActionKind],
    /// 与 settings_revision() 同源，客户端可据此检测值变更。
    pub revision: u32,
}

// 每项只绑定一次业务字段。读操作借用临时快照，写操作直接修改 SettingsUi。
#[derive(Clone, Copy)]
enum Binding {
    Toggle(fn(&mut AccessState) -> &mut bool),
    Choice(fn(&mut AccessState) -> &mut u8, &'static [&'static str; 3]),
    Slider(fn(&mut AccessState) -> &mut u16),
}

pub(crate) struct Item {
    pub id: AccessId,
    pub label: &'static str,
    pub hint: &'static str,
    binding: Binding,
}

impl Item {
    pub fn value(&self, mut state: AccessState) -> AccessValue {
        match self.binding {
            Binding::Toggle(field) => AccessValue::Toggle(*field(&mut state)),
            Binding::Choice(field, labels) => AccessValue::Choice(labels, (*field(&mut state)).min(2)),
            Binding::Slider(field) => AccessValue::Slider((*field(&mut state)).min(1000)),
        }
    }

    pub fn control(&self, row: Rect) -> Rect {
        match self.binding {
            Binding::Toggle(_) => toggle_rect(row),
            Binding::Choice(..) => seg_rect(row, 180),
            Binding::Slider(_) => slider_rect(row),
        }
    }

    fn apply(&self, state: &mut AccessState, action: AccessAction) -> bool {
        match (self.binding, action) {
            (_, AccessAction::Focus) => {}
            (Binding::Toggle(field), AccessAction::Activate) => {
                let value = field(state);
                *value = !*value;
            }
            (Binding::Choice(field, _), AccessAction::Activate) => {
                let value = field(state);
                *value = ((*value).min(2) + 1) % 3;
            }
            (Binding::Choice(field, _), AccessAction::Set(v @ 0..=2)) => *field(state) = v as u8,
            (Binding::Slider(field), AccessAction::Set(v @ 0..=1000)) => *field(state) = v,
            _ => return false,
        }
        true
    }
}

pub(crate) struct Group {
    id: AccessGroup,
    pub label: &'static str,
    pub items: &'static [Item],
}

macro_rules! item {
    ($id:ident, $name:literal, $hint:literal, $kind:ident($field:ident $(, $labels:expr)?)) => {
        Item { id: AccessId::$id, label: $name, hint: $hint, binding: Binding::$kind(|s| &mut s.$field $(, $labels)?) }
    };
}

pub(crate) const GROUPS: &[Group] = &[
    Group {
        id: AccessGroup::Vision, label: "视觉", items: &[
            item!(ReduceTransparency, "减少透明度", "使用不透明的窗口与面板背景", Toggle(reduce_transparency)),
            item!(ReduceMotion, "减少动画", "关闭窗口与弹层的过渡动画", Toggle(reduce_motion)),
            item!(HighContrast, "高对比度", "增强文字与背景的对比度", Toggle(high_contrast)),
            item!(TextSize, "文字大小", "全局放大界面文字", Choice(text_size, &["小", "默认", "大"])),
            item!(CursorSize, "指针大小", "鼠标指针的显示尺寸", Slider(cursor_size_permille)),
        ],
    },
    Group {
        id: AccessGroup::Hearing, label: "听觉", items: &[
            item!(MonoAudio, "单声道音频", "将左右声道合并到双耳播放", Toggle(mono_audio)),
            item!(VisualAlerts, "提示音视觉提醒", "系统提示音响起时闪烁屏幕", Toggle(visual_alerts)),
            item!(Captions, "显示字幕", "为视频与音频内容显示字幕", Toggle(captions)),
        ],
    },
    Group {
        id: AccessGroup::Interaction, label: "交互", items: &[
            item!(ScreenReader, "屏幕朗读", "朗读焦点所在的控件", Toggle(screen_reader)),
            item!(StickyKeys, "粘滞键", "连续按两次修饰键才生效", Toggle(sticky_keys)),
            item!(SlowKeys, "慢速键", "只接受长按超过 0.5 秒的按键", Toggle(slow_keys)),
            item!(KeyboardNav, "键盘导航", "用 Tab 与方向键在控件间移动", Toggle(keyboard_nav)),
            item!(KeyRepeat, "按键重复延迟", "按住按键多久后开始重复", Choice(key_repeat, &["短", "中", "长"])),
        ],
    },
];

/// 每条边单独取整。相邻跨度共享同一条边，避免 125% 档产生缝隙或重叠。
#[derive(Clone, Copy)]
pub(crate) struct Scale {
    pub x: u16,
    pub y: u16,
    quarters: u32,
}

impl Scale {
    fn edge(self, start: u16, v: u16) -> u16 {
        start.saturating_add(((u32::from(v) * self.quarters + 2) / 4).min(u16::MAX as u32) as u16)
    }
    pub fn x(self, v: u16) -> u16 { self.edge(self.x, v) }
    pub fn y(self, v: u16) -> u16 { self.edge(self.y, v) }

    pub fn map(self, r: Rect) -> Rect {
        let x = self.x(r.origin.x.0);
        let y = self.y(r.origin.y.0);
        rect(x, y, self.x(r.origin.x.0.saturating_add(r.w.0)) - x,
             self.y(r.origin.y.0.saturating_add(r.h.0)) - y)
    }

    /// [edge(i), edge(i+1)) 恰好映回 i。
    fn logical_x(self, x: u16) -> u16 {
        ((u32::from(x.saturating_sub(self.x)) * 4 + 1) / self.quarters) as u16
    }
}

pub(crate) struct Layout {
    pub scale: Scale,
    pub header: Rect,
    pub sections: [Section; GROUPS.len()],
    pub bottom: u16,
}

impl Layout {
    pub fn new(d: &Desktop) -> Self {
        let mut l = SLayout::new(d);
        let scale = Scale { x: l.x, y: l.y, quarters: 4 + u32::from(d.settings_ui.display.ui_scale.min(2)) };
        l.x = 0;
        l.y = 0;
        l.w = (u32::from(l.w) * 4 / scale.quarters) as u16;
        let header = l.header();
        let sections = core::array::from_fn(|i| {
            let heights = [60; 12];
            l.section(&heights[..GROUPS[i].items.len()])
        });
        Self { scale, header, sections, bottom: scale.y(l.y) }
    }

    fn rows(&self) -> impl Iterator<Item = (&'static Group, &'static Item, Rect)> + '_ {
        GROUPS.iter().zip(&self.sections).flat_map(|(group, sec)| {
            group.items.iter().zip(sec.rows.iter()).map(move |(item, r)| (group, item, *r))
        })
    }
}

fn clipped(d: &Desktop, r: Rect) -> Option<Rect> {
    let mut viewport = d.settings_main_rect();
    viewport.origin.y.0 = viewport.origin.y.0.saturating_add(d.settings_scroll);
    let mut v = rect_intersect(viewport, r)?;
    v.origin.y.0 -= d.settings_scroll;
    Some(v)
}

impl Desktop {
    pub(crate) fn access_page_open(&self) -> bool {
        let w = self.wins[App::Settings.index()];
        w.open && !w.minimized && self.settings_ui.sub == 0
            && SETTINGS_NAV[self.settings_tab as usize].1 == SettingsPage::Access
    }

    pub(crate) fn access_active(&self) -> bool {
        self.access_page_open() && self.focused_app() == Some(App::Settings)
            && !self.settings_ui.dd.open && self.settings_ui.inputs.active == settings_input::INPUT_NONE
            && !self.ctx.open && !self.launcher_open && !self.control_open
            && self.ed_menu_open < 0 && !self.ed_help_open
    }

    /// 遍历控件快照。页被隐藏时不提供节点，其他窗口或弹层持有焦点时动作列表为空。
    pub fn access_nodes(&self, mut visit: impl FnMut(AccessNode)) {
        if !self.access_page_open() { return; }
        let layout = Layout::new(self);
        let enabled = self.access_active();
        for (group, item, row) in layout.rows() {
            let value = item.value(self.settings_ui.access);
            visit(AccessNode {
                id: item.id,
                group: group.id,
                parent: A11y::new(Role::Group, group.label),
                info: value.semantics(item.label),
                value,
                row_bounds: clipped(self, layout.scale.map(row)),
                bounds: clipped(self, layout.scale.map(item.control(row))),
                focused: enabled && self.access_focus == Some(item.id),
                enabled,
                actions: if enabled { value.actions() } else { &[] },
                revision: self.settings_revision(),
            });
        }
    }

    /// 焦点锚定到稳定 id，不依赖行号。越界或不支持的动作不改变焦点、设置和修订号。
    pub fn access_action(&mut self, id: AccessId, action: AccessAction) -> Update {
        if !self.access_active() { return Update::none(); }
        let layout = Layout::new(self);
        let Some((_, item, row)) = layout.rows().find(|(_, item, _)| item.id == id) else {
            return Update::none();
        };
        let old = self.settings_ui.access;
        if !item.apply(&mut self.settings_ui.access, action) { return Update::none(); }
        if old != self.settings_ui.access { self.mark_settings_changed(); }
        self.access_focus = Some(id);
        let view = self.settings_main_rect();
        let r = layout.scale.map(row);
        let top = r.origin.y.0.saturating_sub(view.origin.y.0);
        let bottom = top.saturating_add(r.h.0).saturating_sub(view.h.0);
        self.settings_scroll = self.settings_scroll.max(bottom).min(top);
        Update::one(self.content_rect(App::Settings))
    }

    pub(crate) fn access_key(&mut self, k: u8) -> Update {
        use aui_editor::{UI_DOWN, UI_LEFT, UI_RIGHT, UI_SHIFT, UI_UP};
        if !self.access_active() { return Update::none(); }
        let code = k & !UI_SHIFT;
        if k == b'\t' || code == UI_TAB || k == UI_UP || k == UI_DOWN {
            let reverse = k == UI_UP || (code == UI_TAB && k & UI_SHIFT != 0);
            let mut previous = None;
            let mut first = None;
            let mut next = None;
            self.access_nodes(|node| {
                if !node.enabled { return; }
                first.get_or_insert(node.id);
                if reverse && node.focused { next = previous; }
                if !reverse && previous == self.access_focus { next = Some(node.id); }
                previous = Some(node.id);
            });
            if let Some(id) = next.or(if reverse { previous } else { first }) {
                return self.access_action(id, AccessAction::Focus);
            }
            return Update::none();
        }
        let Some(id) = self.access_focus else { return Update::none(); };
        if k == b' ' || k == b'\r' { return self.access_action(id, AccessAction::Activate); }
        if k == UI_LEFT || k == UI_RIGHT {
            let mut action = None;
            self.access_nodes(|n| {
                if n.focused {
                    let (v, step, max) = match n.value {
                        AccessValue::Choice(_, index) => (u16::from(index), 1, 2),
                        AccessValue::Slider(p) => (p, 50, 1000),
                        AccessValue::Toggle(_) => return,
                    };
                    action = Some(AccessAction::Set(if k == UI_LEFT { v.saturating_sub(step) } else { (v + step).min(max) }));
                }
            });
            if let Some(action) = action { return self.access_action(id, action); }
        }
        Update::none()
    }

    pub(crate) fn access_click(&mut self, x: u16, y: u16) -> Update {
        if !self.access_active() { return Update::none(); }
        let layout = Layout::new(self);
        for (_, item, row) in layout.rows() {
            let track = layout.scale.map(item.control(row));
            if !clipped(self, track).is_some_and(|r| rect_contains(r, x, y)) { continue; }
            let action = match item.binding {
                Binding::Toggle(_) => AccessAction::Activate,
                Binding::Choice(..) => AccessAction::Set(settings_actions::seg_pick(row, 180, 3, layout.scale.logical_x(x)) as u16),
                Binding::Slider(_) => {
                    self.settings_slider_drag = settings_actions::SLIDER_CURSOR_SIZE;
                    self.settings_slider_track = track;
                    self.settings_slider_row = layout.scale.map(row);
                    AccessAction::Set(settings_actions::slider_pick_rect(track, x))
                }
            };
            return self.access_action(item.id, action);
        }
        Update::none()
    }
}
