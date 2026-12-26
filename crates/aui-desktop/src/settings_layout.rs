//! 设置应用的共享布局游标——渲染层与点击命中共用同一套几何推进，
//! 保证“画在哪里就点哪里”。全部固定布局、无堆分配。

use crate::*;
use crate::settings_input::*;

/// 单张分组卡片：标题条 + 卡片 + 行矩形。
#[derive(Clone, Copy)]
pub(crate) struct Section {
    pub title: Rect,
    pub card: Rect,
    pub rows: [Rect; 12],
    pub n: usize,
}

/// 内容区布局游标（从页头下方开始向下排）。
/// 坐标是“滚动偏移为 0”时的屏幕坐标：绘制时由 `ScrollTarget` 统一平移并裁剪到
/// 主内容区，点击时把指针 y 加上 `settings_scroll` 后再命中，渲染与命中共用同一套布局。
#[derive(Clone, Copy)]
pub(crate) struct SLayout {
    pub x: u16,
    pub y: u16,
    pub w: u16,
}

impl SLayout {
    pub(crate) fn new(d: &Desktop) -> Self {
        let (x, cy) = d.settings_content_origin();
        Self { x, y: cy, w: d.settings_content_w() }
    }

    /// 主页头：64×64 蓝底圆角图标块 + 标题 + 副标题；返回整个页头矩形。
    pub(crate) fn header(&mut self) -> Rect {
        let r = rect(self.x, self.y, self.w, 64);
        self.y = self.y.saturating_add(76);
        r
    }

    /// 二级页面包屑；返回“‹ 上一级”可点击矩形，推进 40px。
    pub(crate) fn breadcrumb(&mut self, parent: &str) -> Rect {
        // 按真实字形宽度量，不再按“每字 7px”估——中文在 1x 下每字约 14px，
        // 旧估算会让“‹ 上一级”文字溢到后面的“/ 当前页”上（已安装应用子页实测重叠）。
        // 面包屑与下方卡片左缘对齐：返回纯文字宽度矩形（去掉箭头与额外左缩进），
        // 悬停底色在绘制层向外扩 7px；斜杠左右各 8px 等距。
        let parent_w = crate::paint::text_w(parent, 1);
        let back = rect(self.x, self.y, parent_w, 30);
        self.y = self.y.saturating_add(40);
        back
    }

    /// 一个分组：上方 26px 标题条，下方圆角卡片；行高由 `heights` 给出。
    pub(crate) fn section(&mut self, heights: &[u16]) -> Section {
        let title = rect(self.x, self.y, self.w, 24);
        let card_y = self.y.saturating_add(26);
        let mut inner: u16 = 0;
        for &h in heights {
            inner = inner.saturating_add(h);
        }
        let card = rect(self.x, card_y, self.w, inner.saturating_add(12));
        let mut rows = [rect(0, 0, 0, 0); 12];
        let mut ry = card_y.saturating_add(6);
        let n = heights.len().min(12);
        let mut i = 0usize;
        while i < n {
            rows[i] = rect(self.x.saturating_add(1), ry, self.w.saturating_sub(2), heights[i]);
            ry = ry.saturating_add(heights[i]);
            i += 1;
        }
        self.y = card.origin.y.0.saturating_add(card.h.0).saturating_add(12);
        Section { title, card, rows, n }
    }

    /// 放置一块自定义高度内容（网格、进度条等），返回矩形。
    pub(crate) fn block(&mut self, h: u16) -> Rect {
        let r = rect(self.x, self.y, self.w, h);
        self.y = self.y.saturating_add(h);
        r
    }
}

pub(crate) fn hit(r: Rect, x: u16, y: u16) -> bool {
    x >= r.origin.x.0
        && x < r.origin.x.0.saturating_add(r.w.0)
        && y >= r.origin.y.0
        && y < r.origin.y.0.saturating_add(r.h.0)
}

/// 行内右侧开关（44×24，垂直居中，右边距 16）。
pub(crate) fn toggle_rect(row: Rect) -> Rect {
    rect(
        row.origin.x.0.saturating_add(row.w.0).saturating_sub(16 + 44),
        row.origin.y.0.saturating_add((row.h.0.saturating_sub(24)) / 2),
        44,
        24,
    )
}

/// 行内文字按钮宽度：按真实字形宽度 + 左右各 12px 内边距，最小 44px。
pub(crate) fn button_width(label: &str) -> u16 {
    crate::paint::text_w(label, 1).saturating_add(24).max(44)
}

/// 行内右侧文字按钮（高度 26，右边距 16，宽度随文字自适应）。
pub(crate) fn button_rect(row: Rect, label: &str) -> Rect {
    let w = button_width(label);
    rect(
        row.origin.x.0.saturating_add(row.w.0).saturating_sub(16 + w),
        row.origin.y.0.saturating_add((row.h.0.saturating_sub(26)) / 2),
        w,
        26,
    )
}

/// 存储与备份页「磁盘使用」卡片高度：顶部 18 + 进度条 14 + 12 + 统计 14 + 12 + 说明 14 + 底部 18 = 104。
pub(crate) const STORAGE_USAGE_H: u16 = 104;

/// 环境变量页新建/编辑表单卡片：上下留白各 14px，底部右侧放“取消 / 保存”。
pub(crate) const ENV_FORM_H: u16 = 180;
pub(crate) const ENV_FORM_BLOCK_H: u16 = ENV_FORM_H + 16;

/// 环境变量表单右下角的“取消 / 保存”按钮。
pub(crate) fn env_form_button_rects(card: Rect) -> (Rect, Rect) {
    let sy = card.origin.y.0.saturating_add(136);
    let save = rect(
        card.origin.x.0.saturating_add(card.w.0).saturating_sub(16 + 84),
        sy,
        84,
        30,
    );
    let cancel = rect(
        save.origin.x.0.saturating_sub(8 + 74),
        sy,
        74,
        30,
    );
    (cancel, save)
}

/// VPN 二级页“添加 VPN 连接”展开卡片高度与布局步进（卡片内含 3 行输入 + 右下角操作按钮）。
pub(crate) const VPN_FORM_H: u16 = 184;
pub(crate) const VPN_FORM_BLOCK_H: u16 = VPN_FORM_H + 16;

/// 设置页工具栏统一控件高度（输入框 / 下拉框 / 分段切换 / 按钮共用，与 host-ui 34px 一致）。
pub(crate) const ENV_TOOLBAR_H: u16 = 34;

/// 环境变量工具栏：三段切换、搜索框、+新建/收起，三者在同一行且高度一致。
pub(crate) fn env_toolbar_rects(tool: Rect) -> (Rect, Rect, Rect) {
    let seg = rect(tool.origin.x.0, tool.origin.y.0 + 6, 240, ENV_TOOLBAR_H);
    let nb = rect(
        tool.origin.x.0.saturating_add(tool.w.0).saturating_sub(86),
        tool.origin.y.0 + 6,
        86,
        ENV_TOOLBAR_H,
    );
    let sf_x = seg.origin.x.0.saturating_add(seg.w.0).saturating_add(8);
    let sf = rect(
        sf_x,
        tool.origin.y.0 + 6,
        nb.origin.x.0.saturating_sub(8 + sf_x),
        ENV_TOOLBAR_H,
    );
    (seg, sf, nb)
}

/// 已安装应用工具栏：搜索框 + 排序下拉，左右缘与卡片外缘对齐，高度统一 34px。
pub(crate) fn applist_toolbar_rects(top: Rect) -> (Rect, Rect) {
    let sf = rect(
        top.origin.x.0,
        top.origin.y.0 + 5,
        top.w.0.saturating_sub(148 + 12),
        ENV_TOOLBAR_H,
    );
    let sel = rect(
        top.origin.x.0.saturating_add(top.w.0).saturating_sub(148),
        top.origin.y.0 + 5,
        148,
        ENV_TOOLBAR_H,
    );
    (sf, sel)
}

/// 防火墙工具栏：左侧搜索规则输入框，右侧三段筛选 + 新建规则按钮，三者高度统一 34px。
pub(crate) fn firewall_toolbar_rects(tool: Rect) -> (Rect, Rect, Rect) {
    let cy = tool.origin.y.0 + 7;
    let add = rect(
        tool.origin.x.0.saturating_add(tool.w.0).saturating_sub(16 + 96),
        cy,
        96,
        ENV_TOOLBAR_H,
    );
    let seg = rect(add.origin.x.0.saturating_sub(8 + 180), cy, 180, ENV_TOOLBAR_H);
    let sf = rect(
        tool.origin.x.0,
        cy,
        seg.origin.x.0.saturating_sub(8 + tool.origin.x.0),
        ENV_TOOLBAR_H,
    );
    (sf, seg, add)
}

/// 环境变量表单四个字段：名称、作用域、值、可见范围（两列 × 两行）。
pub(crate) fn env_form_field_rects(card: Rect) -> [Rect; 4] {
    let mut out = [rect(0, 0, 0, 0); 4];
    let mut i = 0usize;
    while i < 4 {
        let col = (i % 2) as u16;
        let ri = (i / 2) as u16;
        let bx = card.origin.x.0 + 16 + col * (card.w.0 / 2);
        let by = card.origin.y.0 + 14 + ri * 58;
        out[i] = rect(bx, by + 20, card.w.0 / 2 - 24, 30);
        i += 1;
    }
    out
}

/// VPN 表单三个字段：名称、类型、服务器地址。
pub(crate) fn vpn_form_field_rects(card: Rect) -> [Rect; 3] {
    let mut out = [rect(0, 0, 0, 0); 3];
    let mut i = 0usize;
    while i < 3 {
        let y = card.origin.y.0 + 12 + i as u16 * 44;
        out[i] = rect(card.origin.x.0 + 112, y, card.w.0.saturating_sub(144), 32);
        i += 1;
    }
    out
}

/// 防火墙新建规则表单四个字段：规则名称、方向、动作、TCP 端口（两列 × 两行）。
pub(crate) fn firewall_form_field_rects(form: Rect) -> [Rect; 4] {
    let inner = rect(form.origin.x.0, form.origin.y.0, form.w.0, 160);
    let mut out = [rect(0, 0, 0, 0); 4];
    let mut i = 0usize;
    while i < 4 {
        let col = (i % 2) as u16;
        let ri = (i / 2) as u16;
        let bx = inner.origin.x.0 + 16 + col * (inner.w.0 / 2);
        let by = inner.origin.y.0 + 14 + ri * 58;
        out[i] = rect(bx, by + 20, inner.w.0 / 2 - 24, 30);
        i += 1;
    }
    out
}

/// 添加用户行：用户名输入框、角色选择框、添加按钮，三者等高 34px 且撑满卡片内宽。
pub(crate) fn users_add_rects(row: Rect) -> (Rect, Rect, Rect) {
    const GAP: u16 = 8;
    const ROLE_W: u16 = 180;
    const ADD_W: u16 = 96;
    let x = row.origin.x.0.saturating_add(16);
    let inner_w = row.w.0.saturating_sub(32);
    let y = row.origin.y.0.saturating_add((row.h.0.saturating_sub(ENV_TOOLBAR_H)) / 2);
    let name_w = inner_w.saturating_sub(ROLE_W + ADD_W + GAP * 2);
    let name = rect(x, y, name_w, ENV_TOOLBAR_H);
    let role = rect(name.origin.x.0.saturating_add(name.w.0).saturating_add(GAP), y, ROLE_W, ENV_TOOLBAR_H);
    let add = rect(
        role.origin.x.0.saturating_add(role.w.0).saturating_add(GAP),
        y,
        ADD_W,
        ENV_TOOLBAR_H,
    );
    (name, role, add)
}

/// 搜索输入框右侧的清除按钮热区。
pub(crate) fn search_clear_rect(r: Rect) -> Rect {
    rect(
        r.origin.x.0.saturating_add(r.w.0).saturating_sub(26),
        r.origin.y.0
            .saturating_add(r.h.0.saturating_sub(22) / 2),
        22,
        22,
    )
}

/// 当前聚焦输入框在屏幕上的矩形（内容区扣掉滚动偏移）；用于点别处立即失焦。
pub(crate) fn settings_input_screen_rect(d: &Desktop, id: u8) -> Option<Rect> {
    if id == INPUT_NONE {
        return None;
    }
    if id == INPUT_SIDEBAR {
        return Some(d.settings_search_rect());
    }
    let shift = |r: Rect| Rect {
        origin: aui_core::Point {
            x: r.origin.x,
            y: aui_core::Px(r.origin.y.0.saturating_sub(d.settings_scroll)),
        },
        w: r.w,
        h: r.h,
    };
    let tab = d.settings_tab;
    let sub = crate::apps::settings::SettingsSub::from_u8(d.settings_ui.sub);
    let mut l = SLayout::new(d);
    match id {
        INPUT_APPLIST if tab == 7 && sub == crate::apps::settings::SettingsSub::Applist => {
            let _ = l.breadcrumb("应用与默认项");
            let top = l.block(44);
            let (sf, _) = applist_toolbar_rects(top);
            Some(shift(sf))
        }
        INPUT_ENV_QUERY | INPUT_ENV_NAME | INPUT_ENV_VALUE
            if tab == 8 && sub == crate::apps::settings::SettingsSub::Env =>
        {
            let _ = l.breadcrumb("账户与安全");
            let _ = l.block(38);
            let tool = l.block(44);
            if id == INPUT_ENV_QUERY {
                let (_, sf, _) = env_toolbar_rects(tool);
                return Some(shift(sf));
            }
            if !d.settings_ui.env.form_open {
                return None;
            }
            let form = l.block(ENV_FORM_BLOCK_H);
            let card = rect(form.origin.x.0, form.origin.y.0, form.w.0, ENV_FORM_H);
            let f = env_form_field_rects(card);
            Some(shift(if id == INPUT_ENV_NAME { f[0] } else { f[2] }))
        }
        INPUT_VPN_NAME | INPUT_VPN_SERVER
            if tab == 4 && sub == crate::apps::settings::SettingsSub::Vpn =>
        {
            if !d.settings_ui.vpn.form_open {
                return None;
            }
            let _ = l.breadcrumb("网络与防火墙");
            let _ = l.section(&[64, 64]);
            let _ = l.section(&[60]);
            let form = l.block(VPN_FORM_BLOCK_H);
            let card = rect(form.origin.x.0, form.origin.y.0, form.w.0, VPN_FORM_H);
            let f = vpn_form_field_rects(card);
            Some(shift(if id == INPUT_VPN_NAME { f[0] } else { f[2] }))
        }
        INPUT_FW_QUERY | INPUT_FW_NAME | INPUT_FW_PORT
            if tab == 4 && sub == crate::apps::settings::SettingsSub::Firewall =>
        {
            let _ = l.breadcrumb("网络与防火墙");
            let _ = l.section(&[60]);
            let tool = l.block(48);
            if id == INPUT_FW_QUERY {
                let (sf, _, _) = firewall_toolbar_rects(tool);
                return Some(shift(sf));
            }
            if !d.settings_ui.firewall.add_open {
                return None;
            }
            let form = l.block(176);
            let f = firewall_form_field_rects(form);
            Some(shift(if id == INPUT_FW_NAME { f[0] } else { f[3] }))
        }
        INPUT_USER_NAME if tab == 8 && sub == crate::apps::settings::SettingsSub::Users => {
            let _ = l.breadcrumb("账户与安全");
            let _ = l.section(&[60, 60]);
            let s1 = l.section(&[64]);
            let (name, _, _) = users_add_rects(s1.rows[0]);
            Some(shift(name))
        }
        _ => None,
    }
}

/// VPN 表单右下角的“取消 / 保存”按钮：画在卡片内部，与字段右缘对齐。
pub(crate) fn vpn_form_rects(card: Rect) -> (Rect, Rect) {
    let save = rect(
        card.origin.x.0.saturating_add(card.w.0).saturating_sub(16 + 64),
        card.origin.y.0.saturating_add(142),
        64,
        30,
    );
    let cancel = rect(
        save.origin.x.0.saturating_sub(8 + 64),
        save.origin.y.0,
        64,
        30,
    );
    (cancel, save)
}

/// 存储池“添加磁盘”行的下拉框位置：紧挨在“添加磁盘”按钮左侧，绘制与命中共用。
pub(crate) fn pool_disk_select_rect(row: Rect) -> Rect {
    let add = button_rect(row, "添加磁盘");
    rect(
        add.origin.x.0.saturating_sub(8 + 148),
        add.origin.y.0.saturating_sub(2),
        148,
        30,
    )
}

/// 已安装应用行：左侧“权限”、右侧“卸载 / 确认卸载?”。两个按钮同一行水平排开，
/// 都在行高内垂直居中，不再上下错位跨到相邻行。
pub(crate) fn applist_action_rects(row: Rect, confirm: bool) -> (Rect, Rect) {
    let label = if confirm { "确认卸载?" } else { "卸载" };
    let un = button_rect(row, label);
    let perm = rect(un.origin.x.0.saturating_sub(8 + 52), un.origin.y.0, 52, 26);
    (perm, un)
}

/// 行内右侧下拉（宽 148，高 30，右边距 16）。
pub(crate) fn select_rect(row: Rect) -> Rect {
    rect(
        row.origin.x.0.saturating_add(row.w.0).saturating_sub(16 + 148),
        row.origin.y.0.saturating_add((row.h.0.saturating_sub(30)) / 2),
        148,
        30,
    )
}

/// 行内右侧分段控件（固定 156 / 180，高 34）。
pub(crate) fn seg_rect(row: Rect, w: u16) -> Rect {
    rect(
        row.origin.x.0.saturating_add(row.w.0).saturating_sub(16 + w),
        row.origin.y.0.saturating_add((row.h.0.saturating_sub(34)) / 2),
        w,
        34,
    )
}

/// 行内右侧滑块轨道区域（宽 160，高 20）。
pub(crate) fn slider_rect(row: Rect) -> Rect {
    rect(
        row.origin.x.0.saturating_add(row.w.0).saturating_sub(16 + 52 + 160),
        row.origin.y.0.saturating_add((row.h.0.saturating_sub(20)) / 2),
        160,
        20,
    )
}