//! **ADR-461**：AuroraUI 控件库 —— **P 层（原语）12 个控件**。
//!
//! ## 边界
//!
//! 只依赖 `aui-core`（AUI §7.2 的依赖方向：`aui-widgets` → `aui-core`）。
//! **不碰像素、不碰字体、不碰窗口协议** —— 那些是 `aui-render` / `aui-app` 的事。
//!
//! ## 为什么每个控件产出 `DrawCmd` 而不是像素
//!
//! `aui-core::DrawCmd` 是**数据不是动作**。于是判据可以**直接比命令列表**，
//! 不需要像素对账（AUI §10.2 的容差问题在这里不存在）。
//!
//! ## 令牌不允许字面量
//!
//! AUI §8.2 要求「用到的 Theme 令牌（不允许字面量）」。所以本 crate 定义
//! [`theme`] 常量表，**值与 `theme.slint` 逐个对齐**，并有一条对账测试。

#![cfg_attr(not(test), no_std)]

use aui_core::{DrawCmd, Padding, Px, Rect};

pub mod theme;

/// 一个控件的布局结果与绘制命令。
///
/// ## 为什么把两件事放在一起
///
/// 布局产出的 `Rect` 就是绘制命令要填的目标 —— 拆成两次调用
/// 会让呼叫方必须自己把它们对上，而那正是布局漏得出来的地方。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rendered {
    rects: [Rect; MAX_CMDS],
    rect_len: usize,
    cmds: [DrawCmd; MAX_CMDS],
    cmd_len: usize,
}

/// 单个控件产出的命令上限。
///
/// **固定上限是料定的**：P 层原语最复杂的是 `wallpaper_preview`（渐变条），
/// 本实现用 8 条来拟合渐变；留 16 给未来。
/// 不要放宽：那会让 `Rendered` 胀大而得不到任何好处（AGENTS：栈数组不许跟容量走）。
pub const MAX_CMDS: usize = 16;

impl Rendered {
    /// 空结果。
    pub const fn empty() -> Rendered {
        Rendered {
            rects: [Rect { origin: aui_core::Point { x: Px::ZERO, y: Px::ZERO }, w: Px::ZERO, h: Px::ZERO }; MAX_CMDS],
            rect_len: 0,
            cmds: [DrawCmd::FillRect { rect: Rect { origin: aui_core::Point { x: Px::ZERO, y: Px::ZERO }, w: Px::ZERO, h: Px::ZERO }, rgba: 0 }; MAX_CMDS],
            cmd_len: 0,
        }
    }

    /// 记一个布局矩形。
    pub fn push_rect(&mut self, r: Rect) {
        if self.rect_len < MAX_CMDS {
            self.rects[self.rect_len] = r;
            self.rect_len += 1;
        }
    }

    /// 记一条绘制命令。
    pub fn push_cmd(&mut self, c: DrawCmd) {
        if self.cmd_len < MAX_CMDS {
            self.cmds[self.cmd_len] = c;
            self.cmd_len += 1;
        }
    }

    /// 结果矩形列表。
    pub fn rects(&self) -> &[Rect] {
        self.rects.get(..self.rect_len).unwrap_or(&[])
    }

    /// 命令列表。
    pub fn cmds(&self) -> &[DrawCmd] {
        self.cmds.get(..self.cmd_len).unwrap_or(&[])
    }
}

impl Default for Rendered {
    fn default() -> Self { Self::empty() }
}

// --------------------------------------------------------------------------- P 层（原语）

/// `label`：单行文本标签。
///
/// 按规格 `docs/ui/widgets/label.md`：**无对外属性**（纯展示）。
/// 文本内容由调用方提供给 `aui-render` 的字体引擎；本函数只给出**行盒**。
pub fn label(at: Rect, line_h: Px) -> Rendered {
    let mut r = Rendered::empty();
    let box_ = Rect { origin: at.origin, w: at.w, h: line_h };
    r.push_rect(box_);
    r
}

/// `divider`：分隔线。
///
/// `at_bottom = true` ⇒ 横向（粗 1px）；`false` ⇒ 纵向。
///
/// **W3 判据**：两种朝向都要有测试。只测一种就会漏掉另一种。
pub fn divider(at: Rect, at_bottom: bool, rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    let line = if at_bottom {
        Rect { origin: aui_core::Point { x: at.origin.x, y: at.origin.y.add(at.h) }, w: at.w, h: Px(1) }
    } else {
        Rect { origin: aui_core::Point { x: at.origin.x.add(at.w), y: at.origin.y }, w: Px(1), h: at.h }
    };
    r.push_rect(line);
    r.push_cmd(DrawCmd::FillRect { rect: line, rgba });
    r
}

/// `card`：圆角容器。
///
/// P 层只提供**内容盒**（减去 padding）；圆角由 `aui-render` 按 `radius` 裁剪。
pub fn card(at: Rect, pad: Padding) -> Rect {
    Rect {
        origin: aui_core::Point { x: at.origin.x.add(pad.left), y: at.origin.y.add(pad.top) },
        w: at.w.sub(pad.horizontal()),
        h: at.h.sub(pad.vertical()),
    }
}

/// `section_title`：分区标题。
///
/// 比 `label` 重一级：行盒更高，并带一条底部分隔线。
pub fn section_title(at: Rect, line_h: Px, rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    let box_ = Rect { origin: at.origin, w: at.w, h: line_h };
    r.push_rect(box_);
    let line = Rect { origin: aui_core::Point { x: at.origin.x, y: at.origin.y.add(line_h) }, w: at.w, h: Px(1) };
    r.push_cmd(DrawCmd::FillRect { rect: line, rgba });
    r
}

/// `avatar`：首字母头像。
///
/// 直径由调用方给；本函数只算**正方形外接框**（圆形由 `aui-render` 裁剪）。
pub fn avatar(at: Rect, diameter: Px) -> Rect {
    Rect { origin: at.origin, w: diameter, h: diameter }
}

/// `row_icon`：行首小图标。
pub fn row_icon(at: Rect, box_size: Px) -> Rect {
    Rect { origin: at.origin, w: box_size, h: box_size }
}

/// `icon_tile`：带图标与文字的瓷砖按钮。
///
/// 输出**瓷砖底**与**图标框**两个矩形；选中时底色不同。
pub fn icon_tile(at: Rect, icon: Px, selected: bool, base: u32, sel: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: if selected { sel } else { base } });
    let ib = Rect {
        origin: aui_core::Point { x: at.origin.x.add(Px(8)), y: at.origin.y.add(Px(8)) },
        w: icon,
        h: icon,
    };
    r.push_rect(ib);
    r
}

/// `progress_bar`：进度条。
///
/// `permille` 是 **0..=1000** 的千分数 —— 用整数而不用浮点，
/// 因为浮点在 `no_std` 下不可靠（目标可能没启 FPU）。
///
/// **W4 判据**：0 / 500 / 1000 三个点都要测。只测两端会漏掉中间的舍入错误。
pub fn progress_bar(at: Rect, permille: u16, track: u32, fill: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: track });
    let p = if permille > 1000 { 1000 } else { permille };
    let w = Px(((at.w.0 as u32 * p as u32) / 1000) as u16);
    if w.0 > 0 {
        let f = Rect { origin: at.origin, w, h: at.h };
        r.push_rect(f);
        r.push_cmd(DrawCmd::FillRect { rect: f, rgba: fill });
    }
    r
}

/// `glass_panel`：毛玻璃面板。
///
/// 与 `card` 的差别：它**自己画一层半透明底**（`card` 只算内容盒）。
pub fn glass_panel(at: Rect, glass_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: glass_rgba });
    r
}

/// `boot_glass`：引导期毛玻璃。
///
/// 与 `glass_panel` 同族，但**不带边框**（引导期尚未知边框宽）。
pub fn boot_glass(at: Rect, glass_rgba: u32) -> Rendered {
    glass_panel(at, glass_rgba)
}

/// `wallpaper_swatch`：壁纸色块选项。
///
/// 两色渐变 + 选中时的描边。
pub fn wallpaper_swatch(at: Rect, c1: u32, c2: u32, on: bool, edge: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    // 上半 c1、下半 c2（用两块拟合渐变，不引入渐变命令）
    let half = Px(at.h.0 / 2);
    let top = Rect { origin: at.origin, w: at.w, h: half };
    let bot = Rect { origin: aui_core::Point { x: at.origin.x, y: at.origin.y.add(half) }, w: at.w, h: at.h.sub(half) };
    r.push_cmd(DrawCmd::FillRect { rect: top, rgba: c1 });
    r.push_cmd(DrawCmd::FillRect { rect: bot, rgba: c2 });
    if on {
        r.push_cmd(DrawCmd::FillRect { rect: at, rgba: edge });
    }
    r
}

/// `wallpaper_preview`：壁纸渐变预览。
///
/// 用 `STRIPES` 条竖条拟合渐变。条数固定，**不随尺寸变化** ——
/// 否则同一个控件在不同尺寸下命令数不同，判据就比不了。
pub const STRIPES: usize = 8;

/// 生成渐变预览。
pub fn wallpaper_preview(at: Rect, c1: u32, c2: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    let n = STRIPES as u32;
    let mut i = 0u32;
    while i < n {
        let x0 = at.origin.x.add(Px(((at.w.0 as u32 * i) / n) as u16));
        let x1 = at.origin.x.add(Px(((at.w.0 as u32 * (i + 1)) / n) as u16));
        let w = x1.sub(x0);
        let strip = Rect { origin: aui_core::Point { x: x0, y: at.origin.y }, w, h: at.h };
        r.push_cmd(DrawCmd::FillRect { rect: strip, rgba: if i < n / 2 { c1 } else { c2 } });
        i += 1;
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(w: u16, h: u16) -> Rect {
        Rect { origin: aui_core::Point { x: Px::ZERO, y: Px::ZERO }, w: Px(w), h: Px(h) }
    }

    // ---- W1/W2：每个控件布局 + 绘制命令

    #[test]
    fn label_layout() {
        let r = label(rect(100, 20), Px(14));
        assert_eq!(r.rects().len(), 1, "label 一个行盒");
        assert_eq!(r.rects()[0].h, Px(14), "h 用传入的 line_h，不用 at.h");
    }

    #[test]
    fn label_no_cmd() {
        // label 只给行盒，不发命令（字形由字体引擎画）
        assert_eq!(label(rect(100, 20), Px(14)).cmds().len(), 0);
    }

    // ---- W3： divider 两种朝向

    #[test]
    fn divider_horizontal() {
        let r = divider(rect(100, 50), true, 0xFF0000FF);
        let l = r.rects()[0];
        assert_eq!(l.h, Px(1), "横向分隔线高 1px");
        assert_eq!(l.w, Px(100), "宽等于容器");
        assert_eq!(l.origin.y, Px(50), "在容器底部");
    }

    #[test]
    fn divider_vertical() {
        let r = divider(rect(100, 50), false, 0xFF0000FF);
        let l = r.rects()[0];
        assert_eq!(l.w, Px(1), "纵向分隔线宽 1px");
        assert_eq!(l.h, Px(50), "高等于容器");
        assert_eq!(l.origin.x, Px(100), "在容器右侧");
    }

    #[test]
    fn divider_emits_one_fill() {
        assert_eq!(divider(rect(10, 10), true, 1).cmds().len(), 1);
    }

    // ---- card

    #[test]
    fn card_insets_by_padding() {
        let c = card(rect(100, 50), Padding::all(Px(8)));
        assert_eq!(c.origin.x, Px(8));
        assert_eq!(c.w, Px(84), "100 - 8 - 8");
        assert_eq!(c.h, Px(34), "50 - 8 - 8");
    }

    #[test]
    fn card_saturates_when_padding_too_big() {
        let c = card(rect(10, 10), Padding::all(Px(20)));
        assert_eq!(c.w, Px(0), "溢出时饱和到 0，不下溢");
    }

    // ---- section_title

    #[test]
    fn section_title_has_underline() {
        let r = section_title(rect(100, 30), Px(18), 7);
        assert_eq!(r.cmds().len(), 1);
        let u = match r.cmds()[0] {
            DrawCmd::FillRect { rect, .. } => rect,
            _ => panic!("应为 FillRect"),
        };
        assert_eq!(u.origin.y, Px(18), "底部分隔线在 line_h 之后");
        assert_eq!(u.h, Px(1));
    }

    #[test]
    fn section_title_higher_than_label() {
        // 同一 line_h 下，section_title 多一条线 = 多一条命令
        let a = label(rect(100, 30), Px(18));
        let b = section_title(rect(100, 30), Px(18), 7);
        assert!(b.cmds().len() > a.cmds().len());
    }

    // ---- avatar / row_icon

    #[test]
    fn avatar_is_square() {
        let a = avatar(rect(100, 100), Px(32));
        assert_eq!(a.w, a.h, "头像外接框必须是正方形");
        assert_eq!(a.w, Px(32));
    }

    #[test]
    fn row_icon_is_square() {
        let a = row_icon(rect(100, 100), Px(16));
        assert_eq!(a.w, a.h);
        assert_eq!(a.w, Px(16));
    }

    // ---- icon_tile

    #[test]
    fn icon_tile_unselected_uses_base() {
        let r = icon_tile(rect(64, 64), Px(24), false, 0xAAAAAAAA, 0xBBBBBBBB);
        match r.cmds()[0] {
            DrawCmd::FillRect { rgba, .. } => assert_eq!(rgba, 0xAAAAAAAA),
            _ => panic!(),
        }
    }

    #[test]
    fn icon_tile_selected_uses_sel() {
        let r = icon_tile(rect(64, 64), Px(24), true, 0xAAAAAAAA, 0xBBBBBBBB);
        match r.cmds()[0] {
            DrawCmd::FillRect { rgba, .. } => assert_eq!(rgba, 0xBBBBBBBB, "选中时底色必须不同"),
            _ => panic!(),
        }
    }

    // ---- W4： progress_bar 三个点

    #[test]
    fn progress_zero_has_no_fill() {
        let r = progress_bar(rect(200, 8), 0, 1, 2);
        assert_eq!(r.cmds().len(), 1, "0% 只有轨道，没有填充");
    }

    #[test]
    fn progress_half_is_half_width() {
        let r = progress_bar(rect(200, 8), 500, 1, 2);
        assert_eq!(r.cmds().len(), 2, "50% 有轨道 + 填充");
        let f = match r.cmds()[1] {
            DrawCmd::FillRect { rect, .. } => rect,
            _ => panic!(),
        };
        assert_eq!(f.w, Px(100), "200px 的 50% = 100px");
    }

    #[test]
    fn progress_full_is_full_width() {
        let r = progress_bar(rect(200, 8), 1000, 1, 2);
        let f = match r.cmds()[1] {
            DrawCmd::FillRect { rect, .. } => rect,
            _ => panic!(),
        };
        assert_eq!(f.w, Px(200));
    }

    #[test]
    fn progress_clamps_over_1000() {
        let r = progress_bar(rect(200, 8), 5000, 1, 2);
        let f = match r.cmds()[1] {
            DrawCmd::FillRect { rect, .. } => rect,
            _ => panic!(),
        };
        assert_eq!(f.w, Px(200), "超过 1000 应被钳到满");
    }

    // ---- glass

    #[test]
    fn glass_panel_fills_self() {
        let r = glass_panel(rect(40, 30), 0x12345678);
        assert_eq!(r.cmds().len(), 1);
        match r.cmds()[0] {
            DrawCmd::FillRect { rect, rgba } => {
                assert_eq!(rect.w, Px(40));
                assert_eq!(rgba, 0x12345678);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn boot_glass_same_as_glass_panel() {
        assert_eq!(boot_glass(rect(40, 30), 7), glass_panel(rect(40, 30), 7));
    }

    // ---- wallpaper

    #[test]
    fn swatch_two_bands() {
        let r = wallpaper_swatch(rect(40, 40), 1, 2, false, 3);
        assert_eq!(r.cmds().len(), 2, "未选中：两条带");
    }

    #[test]
    fn swatch_selected_adds_edge() {
        let r = wallpaper_swatch(rect(40, 40), 1, 2, true, 3);
        assert_eq!(r.cmds().len(), 3, "选中多一条描边");
    }

    #[test]
    fn preview_has_fixed_stripe_count() {
        let a = wallpaper_preview(rect(100, 50), 1, 2);
        let b = wallpaper_preview(rect(400, 200), 1, 2);
        assert_eq!(a.cmds().len(), STRIPES, "条数固定");
        assert_eq!(b.cmds().len(), STRIPES, "尺寸变了条数不变");
    }

    #[test]
    fn preview_stripes_cover_full_width() {
        let r = wallpaper_preview(rect(101, 10), 1, 2);
        let mut last_x = Px::ZERO;
        for c in r.cmds() {
            if let DrawCmd::FillRect { rect, .. } = c {
                assert!(rect.origin.x.0 >= last_x.0, "条带必须不重叠");
                last_x = rect.origin.x;
            }
        }
        let last = match r.cmds()[STRIPES - 1] {
            DrawCmd::FillRect { rect, .. } => rect,
            _ => panic!(),
        };
        assert_eq!(last.origin.x.add(last.w), Px(101), "末条带右边界到达容器尾");
    }
}
