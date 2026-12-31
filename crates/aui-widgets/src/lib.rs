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

use aui_core::{A11y, Diff, DrawCmd, Padding, PixelTarget, Px, Rect, Role};

pub mod theme;

/// 一个控件的布局结果与绘制命令。
///
/// 固定容量的结果在追加失败时保留已有内容。执行前可用 [`Self::overflowed`]
/// 区分恰好填满与不完整的结果，按需分批重建。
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
    overflowed: bool,
    /// **ADR-587：每个矩形对应哪条命令**（`usize::MAX` = 没有）。
    ///
    /// **为什么需要它**：实测（ADR-586）发现 `rects` 与 `cmds` 是**两个独立数组**，
    /// 各自 `push`，**下标没有对应关系**。而按下标取颜色会取错。
    rect_cmd: [usize; MAX_CMDS],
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
            overflowed: false,
            rect_cmd: [usize::MAX; MAX_CMDS],
        }
    }

    /// 是否有追加因容量不足而被拒绝。后续成功追加不会清除这个标记。
    pub const fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// 记一个布局矩形。
    pub fn push_rect(&mut self, r: Rect) {
        if self.rect_len < MAX_CMDS {
            self.rects[self.rect_len] = r;
            self.rect_len += 1;
        } else {
            self.overflowed = true;
        }
    }

    /// 记一条绘制命令。
    pub fn push_cmd(&mut self, c: DrawCmd) {
        if self.cmd_len < MAX_CMDS {
            self.cmds[self.cmd_len] = c;
            self.cmd_len += 1;
        } else {
            self.overflowed = true;
        }
    }

    /// **ADR-587：记一个矩形，并指定它对应哪条命令**。
    ///
    /// **这是正确的写法** —— `push_rect` + `push_cmd` 分开调会让
    /// 两个数组的下标无法对应。
    ///
    /// ## 三种情形
    ///
    /// | 情形 | 记录 |
    /// |---|---|
    /// | 矩形有填色 | `rect_cmd[i] = 命令下标` |
    /// | 矩形没有命令 | `rect_cmd[i] = usize::MAX` |
    /// | 任一数组已满 | 设置溢出标记，矩形和命令都不追加 |
    pub fn push_rect_with_fill(&mut self, r: Rect, rgba: u32) {
        self.push_pair(r, DrawCmd::FillRect { rect: r, rgba });
    }

    /// 和 `push_rect_with_fill` 同一个记账纪律，只是命令换成 `DrawCmd::RoundRect`
    /// （圆角矩形——借鉴 GPUI 的 Quad 设计，纯 CPU 整数扫描线实现）。
    pub fn push_rect_with_round_fill(&mut self, r: Rect, radius: Px, rgba: u32) {
        self.push_pair(r, DrawCmd::RoundRect { rect: r, radius, rgba });
    }

    fn push_pair(&mut self, r: Rect, cmd: DrawCmd) {
        if self.rect_len >= MAX_CMDS || self.cmd_len >= MAX_CMDS {
            self.overflowed = true;
            return;
        }
        let ci = self.cmd_len;
        self.rects[self.rect_len] = r;
        self.rect_cmd[self.rect_len] = ci;
        self.rect_len += 1;
        self.cmds[ci] = cmd;
        self.cmd_len += 1;
    }

    /// **ADR-587：第 `i` 个矩形对应的颜色**（没有命令时为 `None`）。
    ///
    /// **它代替了 ADR-586 的 `cmd_rgba(r, i)`** —— 那个假设下标相同，
    /// 而实测证明不是。
    pub fn fill_rgba_of(&self, i: usize) -> Option<u32> {
        let ci = *self.rect_cmd.get(i)?;
        if ci == usize::MAX {
            return None;
        }
        match self.cmds.get(ci)? {
            DrawCmd::FillRect { rgba, .. } => Some(*rgba),
            // RoundRect 一样有颜色，按下标查颜色不该因为"这个矩形带圆角"
            // 就突然查不到——否则 push_rect_with_round_fill 和 push_rect_with_fill
            // 看着遵守同一套对账纪律，实际上 fill_rgba_of 这边悄悄漏了一半。
            DrawCmd::RoundRect { rgba, .. } => Some(*rgba),
            _ => None,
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

/// **ADR-464**：把一组绘制命令跑到一个 `PixelTarget` 上，返回真正走过的 `FillRect` 条数。
///
/// ## 为什么不固定成 `aui_render::MemoryTarget`
///
/// AUI §7.2 的依赖方向是 `aui-widgets → aui-core`。**引入 `aui-render` 会反向**。
/// 所以本函数是泛型的（只要 `PixelTarget`），具体实现由调用方给。
///
/// ## 颜色必须已预乘
///
/// `DrawCmd::FillRect` 的 `rgba` 契约是预乘后的。本函数**不做预乘** ——
/// 预乘在 [`crate::theme::premul`] 里，因为它是「令牌 → 命令」的一部分，
/// 不是「命令 → 像素」的一部分。
///
/// ## 顺序语义
///
/// 后画的盖住先画的 —— 就是 `cmds` 的切片顺序，没有 z 序。
pub fn render_to<T: PixelTarget>(cmds: &[DrawCmd], target: &mut T) -> usize {
    let mut n = 0usize;
    for cmd in cmds {
        match *cmd {
            DrawCmd::FillRect { rect, rgba } => {
                n += 1;
                // Px::add 是饱和的：右/下边越界在 u16 上就已经夹住。
                let x0 = rect.origin.x;
                let x1 = x0.add(rect.w);
                let y_end = rect.origin.y.add(rect.h);
                let mut y = rect.origin.y.0;
                while y < y_end.0 {
                    target.fill_span(y, x0.0, x1.0, rgba);
                    y += 1;
                }
            }
            // Blit 本片不实现（需要源图所有权）
            DrawCmd::Blit { .. } => {}
            DrawCmd::RoundRect { rect, radius, rgba } => {
                n += 1;
                let _written = aui_core::fill_round_rect(target, rect, radius, rgba);
            }
        }
    }
    n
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
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(line, rgba);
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
    // **ADR-587：用 `push_rect_with_fill` —— 否则 `fill_rgba_of` 拿不到颜色**
    r.push_rect_with_fill(at, if selected { sel } else { base });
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
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(at, track);
    let p = if permille > 1000 { 1000 } else { permille };
    let w = Px(((at.w.0 as u32 * p as u32) / 1000) as u16);
    if w.0 > 0 {
        let f = Rect { origin: at.origin, w, h: at.h };
        // **ADR-588**：成对记录（原本分开调）
        r.push_rect_with_fill(f, fill);
    }
    r
}

/// `glass_panel`：毛玻璃面板。
///
/// 与 `card` 的差别：它**自己画一层半透明底**（`card` 只算内容盒）。
pub fn glass_panel(at: Rect, glass_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(at, glass_rgba);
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


// --------------------------------------------------------------------------- W 层（控件）

/// `toggle`：开关。
///
/// `checked` 两态底色不同（**X1**），圆形指示器靠左/右。
pub fn toggle(at: Rect, checked: bool, on_rgba: u32, off_rgba: u32, knob_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(at, if checked { on_rgba } else { off_rgba });
    let d = at.h;
    let knob_x = if checked {
        at.origin.x.add(at.w).sub(d)
    } else {
        at.origin.x
    };
    let knob = Rect { origin: aui_core::Point { x: knob_x, y: at.origin.y }, w: d, h: d };
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(knob, knob_rgba);
    r
}

/// 一张圆角面板——`aui-widgets` 第一个真正产出 `DrawCmd::RoundRect` 的控件
/// （借鉴 GPUI 的 Quad 设计，但是纯 CPU 整数扫描线实现，不碰 GPU）。
///
/// 这填的是 `aui-desktop::paint.rs` 之前只能靠自己手写圆角渲染器的那个缺口——
/// 以前 `DrawCmd` 画不出圆角，现在控件库自己就能产出带圆角的矩形了。
pub fn rounded_panel(at: Rect, radius: Px, rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect_with_round_fill(at, radius, rgba);
    r
}

/// Fluent 风格"胶囊开关"的颜色与滑块位置决策（不产出 `DrawCmd`）。
///
/// ## 为什么不像 [`toggle`] 一样产出 `Rendered`
///
/// `aui_core::DrawCmd` 现在有了 `RoundRect`，半径取 `高度一半` 就是胶囊轨道、
/// 取 `宽高相等且半径=半边` 就是圆——理论上能表达了。但本函数仍然只决策
/// "轨道什么颜色、滑块圆心在哪、半径多大"，不产出 `Rendered`——因为把
/// `aui-desktop::paint.rs` 里已经验证过、带抗锯齿的 `toggle_pill` 换成这里
/// 硬边 `RoundRect` 会是一次视觉倒退，不应该顺手做掉。像素渲染（圆角矩形 / 圆）
/// 继续交给调用方自己的渲染器（例如 `aui-desktop` 已有的
/// `round_rect`/`fill_circle`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TogglePillGeom {
    /// 轨道颜色（已按 `checked` 选好）。
    pub track_rgba: u32,
    /// 滑块圆心 x。
    pub knob_cx: u16,
    /// 滑块圆心 y。
    pub knob_cy: u16,
    /// 滑块半径。
    pub knob_r: u16,
    /// 滑块颜色（已按 `checked` 选好）。
    pub knob_rgba: u32,
}

/// 算出 [`TogglePillGeom`]。`inset` 是滑块与轨道短边的留白（`aui-desktop` 现状为 3px）。
///
/// **与 `aui-desktop::toggle_pill` 原地逐行对账过**：滑块直径 = `at.h - inset*2`，
/// 选中时滑块贴右边界留 `inset`，未选中贴左边界留 `inset`——算法不变，只是搬了地方。
pub fn toggle_pill_geom(
    at: Rect,
    checked: bool,
    on_rgba: u32,
    off_rgba: u32,
    on_knob_rgba: u32,
    off_knob_rgba: u32,
    inset: u16,
) -> TogglePillGeom {
    let kd = at.h.0.saturating_sub(inset * 2);
    let kr = kd / 2;
    let kx = if checked {
        at.origin.x.0 + at.w.0.saturating_sub(kd + inset)
    } else {
        at.origin.x.0 + inset
    };
    TogglePillGeom {
        track_rgba: if checked { on_rgba } else { off_rgba },
        knob_cx: kx + kr,
        knob_cy: at.origin.y.0 + at.h.0 / 2,
        knob_r: kr,
        knob_rgba: if checked { on_knob_rgba } else { off_knob_rgba },
    }
}

/// `segmented`：两段切换。
///
/// `left_selected` 决定哪一半高亮（**X2**）。
pub fn segmented(at: Rect, left_selected: bool, sel_rgba: u32, rest_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    let half = Px(at.w.0 / 2);
    let l = Rect { origin: at.origin, w: half, h: at.h };
    let rt = Rect { origin: aui_core::Point { x: at.origin.x.add(half), y: at.origin.y }, w: at.w.sub(half), h: at.h };
    r.push_cmd(DrawCmd::FillRect { rect: l, rgba: if left_selected { sel_rgba } else { rest_rgba } });
    r.push_cmd(DrawCmd::FillRect { rect: rt, rgba: if left_selected { rest_rgba } else { sel_rgba } });
    r
}

/// `segmented3`：三段切换。
///
/// `current` 是 0/1/2；超出范围被钳到 0。**X3**：三段各自高亮不同。
pub fn segmented3(at: Rect, current: u8, sel_rgba: u32, rest_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    let cur = if current > 2 { 0 } else { current };
    let w3 = at.w.0 / 3;
    let mut i = 0u16;
    while i < 3 {
        let x = at.origin.x.add(Px(w3 * i));
        let w = if i == 2 { at.w.sub(Px(w3 * 2)) } else { Px(w3) };
        let seg = Rect { origin: aui_core::Point { x, y: at.origin.y }, w, h: at.h };
        r.push_cmd(DrawCmd::FillRect { rect: seg, rgba: if i == cur as u16 { sel_rgba } else { rest_rgba } });
        i += 1;
    }
    r
}

/// `accent_slider`：强调色滑杆。
///
/// `permille` 是 0..=1000 的千分数。**为什么不用 `f32`**：
/// 本 crate 是 `no_std`，目标可能没启 FPU。与 `progress_bar` 同形。
///
/// **X4**：0 / 500 / 1000 三个位置都要测。
pub fn accent_slider(at: Rect, permille: u16, track: u32, fill: u32, knob_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(at, track);
    let p = if permille > 1000 { 1000 } else { permille };
    let w = Px(((at.w.0 as u32 * p as u32) / 1000) as u16);
    if w.0 > 0 {
        let f = Rect { origin: at.origin, w, h: at.h };
        r.push_cmd(DrawCmd::FillRect { rect: f, rgba: fill });
    }
    // 滑块在当前位置
    let kh = Px(at.h.0.saturating_mul(2));
    let kx = at.origin.x.add(w).sub(Px(at.h.0 / 2));
    let knob = Rect { origin: aui_core::Point { x: kx, y: at.origin.y.sub(Px(at.h.0 / 2)) }, w: kh, h: kh };
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(knob, knob_rgba);
    r
}

/// `search_box`：搜索框。
///
/// 输出底框与左侧放大镜位置；文本由字体引擎画。
pub fn search_box(at: Rect, field_bg: u32, icon_size: Px, icon_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(at, field_bg);
    let icon = Rect {
        origin: aui_core::Point { x: at.origin.x.add(Px(8)), y: at.origin.y.add(Px((at.h.0.saturating_sub(icon_size.0)) / 2)) },
        w: icon_size,
        h: icon_size,
    };
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(icon, icon_rgba);
    r
}

/// `mini_select`：小型下拉选择。
///
/// 本函数只算**当前选项的文本行盒**与**展开时的列表框**；
/// 选项数由 `n_options` 给（不传数组，因为 `no_std` 下不带 `Vec`）。
pub fn mini_select(at: Rect, n_options: usize, open: bool, row_h: Px, bg: u32) -> Rendered {
    let mut r = Rendered::empty();
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(at, bg);
    if open && n_options > 0 {
        let h = Px((row_h.0 as u32 * n_options as u32).min(u16::MAX as u32) as u16);
        let list = Rect { origin: aui_core::Point { x: at.origin.x, y: at.origin.y.add(at.h) }, w: at.w, h };
        // **ADR-588**：成对记录（原本分开调）
        r.push_rect_with_fill(list, bg);
    }
    r
}

/// `link_button`：文字链接按钮。
///
/// `primary` 决定底色；`stub` 为占位态（不发命令）。
pub fn link_button(at: Rect, primary: bool, stub: bool, primary_rgba: u32, plain_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    if !stub {
        r.push_cmd(DrawCmd::FillRect { rect: at, rgba: if primary { primary_rgba } else { plain_rgba } });
    }
    r
}

/// `scroll_area`：可滚动区域。
///
/// 返回**内容盒**（减 padding）与**滚动条盒**（需要时）。
pub fn scroll_area(at: Rect, pad: Padding, show_scrollbar: bool, bar: Px, bar_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    let content = Rect {
        origin: aui_core::Point { x: at.origin.x.add(pad.left), y: at.origin.y.add(pad.top) },
        w: at.w.sub(pad.horizontal()),
        h: at.h.sub(pad.vertical()),
    };
    r.push_rect(content);
    if show_scrollbar {
        let sb = Rect { origin: aui_core::Point { x: at.origin.x.add(at.w).sub(bar), y: at.origin.y }, w: bar, h: at.h };
        // **ADR-588**：成对记录（原本分开调）
        r.push_rect_with_fill(sb, bar_rgba);
    }
    r
}

/// `breadcrumb`：面包屑。
///
/// 两段文本的行盒 + 一个分隔符位置。
pub fn breadcrumb(at: Rect, sep: Px, sep_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    let w = Px(at.w.0 / 2);
    let a = Rect { origin: at.origin, w, h: at.h };
    let b = Rect { origin: aui_core::Point { x: at.origin.x.add(w), y: at.origin.y }, w: at.w.sub(w), h: at.h };
    r.push_rect(a);
    r.push_rect(b);
    let s = Rect { origin: aui_core::Point { x: at.origin.x.add(w).sub(sep), y: at.origin.y }, w: sep, h: at.h };
    r.push_cmd(DrawCmd::FillRect { rect: s, rgba: sep_rgba });
    r
}

/// `confirm_dialog`：确认对话框。
///
/// **X5**：`danger` 改变主按钮配色。`open=false` 时不发任何命令。
pub fn confirm_dialog(at: Rect, open: bool, danger: bool, ok_rgba: u32, danger_rgba: u32, scrim_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    if !open {
        return r;
    }
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(at, scrim_rgba);
    // 底面板（居中偏下）
    let panel = Rect {
        origin: aui_core::Point { x: at.origin.x.add(Px(at.w.0 / 6)), y: at.origin.y.add(Px(at.h.0 / 4)) },
        w: Px(at.w.0 * 2 / 3),
        h: Px(at.h.0 / 2),
    };
    r.push_rect(panel);
    // 主按钮（右下）
    let btn = Rect {
        origin: aui_core::Point { x: panel.origin.x.add(panel.w).sub(Px(72)), y: panel.origin.y.add(panel.h).sub(Px(32)) },
        w: Px(64),
        h: Px(24),
    };
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(btn, if danger { danger_rgba } else { ok_rgba });
    r
}

/// `drag_area`：拖拽区域。
///
/// 只给布局盒；拖拽事件由 `aui-app` 的事件循环接。
pub fn drag_area(at: Rect) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r
}

/// `window_dot`：窗口按钮（关/最小化/最大化）。
///
/// `kind`：0 = 关，1 = 最小化，2 = 最大化。**X6**：三种颜色不同。
pub const DOT_CLOSE: u8 = 0;
/// 最小化。
pub const DOT_MIN: u8 = 1;
/// 最大化。
pub const DOT_MAX: u8 = 2;

/// 生成一个窗口按钮。
pub fn window_dot(at: Rect, kind: u8, close_rgba: u32, min_rgba: u32, max_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    let c = match kind {
        DOT_MIN => min_rgba,
        DOT_MAX => max_rgba,
        _ => close_rgba,
    };
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: c });
    r
}

/// `tray_button`：托盘按钮。
///
/// `badge` 在右上角加一个小点；`active` 改底色。
pub fn tray_button(at: Rect, active: bool, badge: bool, active_rgba: u32, rest_rgba: u32, badge_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(at, if active { active_rgba } else { rest_rgba });
    if badge {
        let d = Px(6);
        let b = Rect { origin: aui_core::Point { x: at.origin.x.add(at.w).sub(d), y: at.origin.y }, w: d, h: d };
        // **ADR-588**：成对记录（原本分开调）
        r.push_rect_with_fill(b, badge_rgba);
    }
    r
}


// --------------------------------------------------------------------------- C 层（组件）

/// `section`：分区容器（标题 + 内容盒）。
///
/// **Y6**：上下 padding 都进内容盒。只减一边会让两个分区
/// 贴在一起 —— 那正是 `content-spacing` 存在的理由。
pub fn section(at: Rect, title_h: Px, spacing: Px, pad_top: Px, pad_bottom: Px) -> Rendered {
    let mut r = Rendered::empty();
    let title = Rect { origin: at.origin, w: at.w, h: title_h };
    r.push_rect(title);
    let content_y = at.origin.y.add(title_h).add(spacing).add(pad_top);
    let used = title_h.add(spacing).add(pad_top).add(pad_bottom);
    let content = Rect {
        origin: aui_core::Point { x: at.origin.x, y: content_y },
        w: at.w,
        h: at.h.sub(used),
    };
    r.push_rect(content);
    r
}

/// `option_row`：设置行（标题 + 详情）。
///
/// **Y1**：`last` 决定是否画底部分隔线 —— 最后一行不画，
/// 否则分组底部会多一条线。
pub fn option_row(at: Rect, last: bool, dense: bool, pad: Padding, line_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    let inner = Rect {
        origin: aui_core::Point { x: at.origin.x.add(pad.left), y: at.origin.y.add(pad.top) },
        w: at.w.sub(pad.horizontal()),
        h: at.h.sub(pad.vertical()),
    };
    r.push_rect(inner);
    if !last {
        let line = Rect { origin: aui_core::Point { x: at.origin.x, y: at.origin.y.add(at.h).sub(Px(1)) }, w: at.w, h: Px(1) };
        r.push_cmd(DrawCmd::FillRect { rect: line, rgba: line_rgba });
    }
    // `dense` 只影响内边距，不改命令数 —— 让判据能单独测它
    let _ = dense;
    r
}

/// `sidebar_row`：侧栏行。
///
/// **Y2**：`selected` 改底色。**Y3**：`chevron` 决定右侧箭头位。
pub fn sidebar_row(at: Rect, selected: bool, chevron: bool, last: bool, sel_rgba: u32, rest_rgba: u32, chevron_rgba: u32, line_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(at, if selected { sel_rgba } else { rest_rgba });
    if chevron {
        let c = Rect { origin: aui_core::Point { x: at.origin.x.add(at.w).sub(Px(12)), y: at.origin.y.add(Px(at.h.0 / 2)).sub(Px(4)) }, w: Px(8), h: Px(8) };
        // **ADR-588**：成对记录（原本分开调）
        r.push_rect_with_fill(c, chevron_rgba);
    }
    if !last {
        let line = Rect { origin: aui_core::Point { x: at.origin.x, y: at.origin.y.add(at.h).sub(Px(1)) }, w: at.w, h: Px(1) };
        r.push_cmd(DrawCmd::FillRect { rect: line, rgba: line_rgba });
    }
    r
}

/// `page_header`：页面标题区。
///
/// `show_icon` 决定左侧图标位是否占用；不占用时标题靠左。
pub fn page_header(at: Rect, show_icon: bool, icon: Px, icon_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    let text_x = if show_icon {
        let ib = Rect { origin: aui_core::Point { x: at.origin.x, y: at.origin.y.add(Px((at.h.0.saturating_sub(icon.0)) / 2)) }, w: icon, h: icon };
        // **ADR-588**：成对记录（原本分开调）
        r.push_rect_with_fill(ib, icon_rgba);
        at.origin.x.add(icon).add(Px(8))
    } else {
        at.origin.x
    };
    let text = Rect { origin: aui_core::Point { x: text_x, y: at.origin.y }, w: at.origin.x.add(at.w).sub(text_x), h: at.h };
    r.push_rect(text);
    r
}

/// `file_row`：文件行。
///
/// **Y4（承重）**：`selected` 与 `cut` 是**两个独立的视觉量**。
/// 合并成一个 `mode` 会让「剪切中的文件被选中」无法表达。
pub fn file_row(at: Rect, selected: bool, cut: bool, sel_rgba: u32, cut_rgba: u32, base_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    // 底色：选中 > 剪切 > 常态（三层，但两个输入各自独立）
    let c = if selected { sel_rgba } else if cut { cut_rgba } else { base_rgba };
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: c });
    // 图标位
    let ib = Rect { origin: aui_core::Point { x: at.origin.x.add(Px(8)), y: at.origin.y.add(Px((at.h.0.saturating_sub(16)) / 2)) }, w: Px(16), h: Px(16) };
    r.push_rect(ib);
    r
}

/// `settings_tile`：设置砗砗牌。
///
/// 图标框 + 两行文本框。
pub fn settings_tile(at: Rect, icon: Px, icon_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    let ib = Rect { origin: aui_core::Point { x: at.origin.x.add(Px(12)), y: at.origin.y.add(Px(12)) }, w: icon, h: icon };
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(ib, icon_rgba);
    let title = Rect { origin: aui_core::Point { x: ib.origin.x.add(icon).add(Px(10)), y: ib.origin.y }, w: Px(120), h: Px(16) };
    r.push_rect(title);
    let detail = Rect { origin: aui_core::Point { x: title.origin.x, y: title.origin.y.add(Px(18)) }, w: Px(120), h: Px(14) };
    r.push_rect(detail);
    r
}

/// `control_tile`：控制砗砗牌。
///
/// **Y5**：`active` 改底色。
pub fn control_tile(at: Rect, active: bool, active_rgba: u32, rest_rgba: u32, icon: Px, icon_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(at, if active { active_rgba } else { rest_rgba });
    let ib = Rect { origin: aui_core::Point { x: at.origin.x.add(Px(10)), y: at.origin.y.add(Px((at.h.0.saturating_sub(icon.0)) / 2)) }, w: icon, h: icon };
    // **ADR-588**：成对记录（原本分开调）
    r.push_rect_with_fill(ib, icon_rgba);
    r
}

// ---------------------------------------------------------------------------
// **ADR-576：控件到无障碍角色的映射**（AUI §7.9 第 624 行）
//
// ADR-575 定义了 `A11y` 三个字段，**但没有一个控件用它**。
// 那正是 ADR-566 批评过的死代码形态。
//
// ## 为什么不逐个改 47 个控件的签名
//
// **那会把破坏面扩到所有调用点。**
// 而无障碍角色取决于「这个控件是什么」，**不取决于它的尺寸与颜色**。
//
// **所以它是一个名字到角色的映射，不是每个函数的参数。**
//
// ## 三个判据
//
// 1. 每个控件名都有一个角色（**不得落到 `Unspecified`**）；
// 2. 角色必须是合法的枚举值（**编译器保证**）；
// 3. 有名字的控件必须有 `label`（按钮、输入框等）。

/// **ADR-576**：一个控件的无障碍描述**（按控件名查）**。
///
/// **返回 `None` 表示「这个名字不是一个控件」**，不是「它没有无障碍角色」。
pub fn a11y_of(widget: &str) -> Option<A11y> {
    Some(match widget {
        // ---- P 层 ----
        "label" => A11y::new(Role::Label, ""),
        "section-title" => A11y::new(Role::Label, ""),
        "divider" => A11y::new(Role::Group, ""),
        "card" => A11y::new(Role::Group, ""),
        "avatar" => A11y::new(Role::Label, ""),
        "row-icon" => A11y::new(Role::Label, ""),
        "icon-tile" => A11y::new(Role::Button, ""),
        "progress-bar" => A11y::with_value(Role::ProgressBar, "", "0"),
        "glass-panel" => A11y::new(Role::Group, ""),
        "boot-glass" => A11y::new(Role::Group, ""),
        "wallpaper-swatch" => A11y::new(Role::Button, ""),
        "wallpaper-preview" => A11y::new(Role::Group, ""),
        // ---- W 层 ----
        "toggle" => A11y::new(Role::Checkbox, ""),
        "segmented" => A11y::new(Role::Radio, ""),
        "segmented3" => A11y::new(Role::Radio, ""),
        "accent-slider" => A11y::with_value(Role::Slider, "", "0"),
        "search-box" => A11y::with_value(Role::TextField, "", ""),
        "mini-select" => A11y::new(Role::Menu, ""),
        "link-button" => A11y::new(Role::Button, ""),
        "scroll-area" => A11y::new(Role::ScrollArea, ""),
        "breadcrumb" => A11y::new(Role::Group, ""),
        "confirm-dialog" => A11y::new(Role::Dialog, ""),
        "drag-area" => A11y::new(Role::Group, ""),
        "window-dot" => A11y::new(Role::Button, ""),
        "tray-button" => A11y::new(Role::Button, ""),
        // ---- C 层 ----
        "section" => A11y::new(Role::Group, ""),
        "option-row" => A11y::new(Role::Button, ""),
        "sidebar-row" => A11y::new(Role::Button, ""),
        "page-header" => A11y::new(Role::Group, ""),
        "file-row" => A11y::new(Role::Button, ""),
        "settings-tile" => A11y::new(Role::Button, ""),
        "control-tile" => A11y::new(Role::Button, ""),
        // ---- S（构件）----
        "dock-button" => A11y::new(Role::Button, ""),
        "desktop-icon" => A11y::new(Role::Button, ""),
        "window-frame" => A11y::new(Role::Dialog, ""),
        // ---- S（壳）----
        "dock" => A11y::new(Role::Group, ""),
        "task-bar" => A11y::new(Role::Group, ""),
        "launcher" => A11y::new(Role::Menu, ""),
        "desktop-icons" => A11y::new(Role::Group, ""),
        "context-menu" => A11y::new(Role::Menu, ""),
        "control-center" => A11y::new(Role::Dialog, ""),
        "notification-center" => A11y::new(Role::Dialog, ""),
        "notification-card" => A11y::new(Role::Group, ""),
        "calendar-popup" => A11y::new(Role::Dialog, ""),
        "network-popup" => A11y::new(Role::Dialog, ""),
        "power-menu" => A11y::new(Role::Menu, ""),
        "widgets" => A11y::new(Role::Group, ""),
        _ => return None,
    })
}
// ---------------------------------------------------------------------------
// **ADR-577：运行时绑定的无障碍节点**（AUI §7.9 第 624 行）
//
// ## ADR-576 留下的问题
//
// **`a11y_of()` 返回的 `label` 全是空字符串。**
//
// 原因：控件函数（`label` / `link_button` / `search_box`…）**只画几何与颜色，
// 不接收文本**；文本由调用方另行画。所以 `label` 只能**在调用处**填。
//
// ## 为什么不改 47 个函数的签名
//
// **那会把破坏面扩到所有调用点，而且它们中大多数根本不需要文本**（`divider` / `card` / `wallpaper`）。
//
// **正确的形状是：控件名 + 运行时名字 → 一个完整的 `A11y`。**
//
// ## 它还做一件事：拒绝未知控件
//
// **`a11y_of()` 对未知名字返 `None`，而本函数把那个 `None` 传递下去** ——
// 调用方不能给一个不存在的控件起名字。

// ---------------------------------------------------------------------------
// **ADR-581：差异结果的消费方**（AUI §7.3 + §7.5）
//
// ## ADR-579/580 留下的问题
//
// **差异算得很准，但没有人用它少重绘。**
//
// ## 它做什么
//
// **把「哪些节点变了」翻译成「哪些矩形要重绘」。**
//
// ```text
// diff:  [Same, Changed, Same, Added]
//   ↓
// 重绘: 只有下标 1 与 3 的矩形
// ```
//
// ## 三个边界情况
//
// | 情形 | 处理 |
// |---|---|
// | `Same` | **跳过** —— 这是本函数存在的意义 |
// | `Changed` / `Added` / `Replaced` | **重绘该下标的矩形** |
// | `Removed` | **不重绘** —— 它已不在新树里 |
//
// **第三条容易错**：`Removed` 的节点在新树里没有矩形，
// 对着新树取矩形会取到错的那一个。

/// **ADR-581**：一个要重绘的区域**（带它来自哪个节点）**。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repaint {
    /// 节点下标（**对齐新树**）。
    pub index: usize,
    /// 它的矩形。
    pub rect: Rect,
}

/// **ADR-581**：根据差异结果选出要重绘的矩形。
///
/// ## 参数
///
/// | 参数 | 含义 |
/// |---|---|
/// | `diffs` | 差异结果（下标对齐新树）|
/// | `rects` | **新树**每个节点的矩形 |
/// | `out` | 输出缓冲 |
///
/// ## 返回值
///
/// **实际写入 `out` 的条数。** 它可能小于 `diffs.len()`（因为 `Same` 被跳过）。
pub fn repaints_from_diffs(
    diffs: &[Diff],
    rects: &[Rect],
    out: &mut [Repaint],
) -> usize {
    let mut n = 0usize;
    let mut i = 0usize;
    while i < diffs.len() {
        // **Same 与 Removed 都跳过**
        let need = matches!(
            diffs[i],
            Diff::Changed | Diff::Added | Diff::Replaced
        );
        if need {
            // **取不到矩形就停** —— 不能拿一个假矩形去重绘
            let rect = match rects.get(i) {
                Some(r) => *r,
                None => break,
            };
            if n >= out.len() {
                break;
            }
            out[n] = Repaint { index: i, rect };
            n += 1;
        }
        i += 1;
    }
    n
}

/// **ADR-581**：把一批重绘区域合成**一个包围盒**。
///
/// ## 为什么要它
///
/// **有些后端只能刷一个矩形**（双缓冲交换、部分硬件光标）。
/// 它们需要一个包围盒而不是一组矩形。
///
/// **代价是重绘面积变大** —— 所以只在必须时用。
pub fn union_of_repaints(items: &[Repaint]) -> Option<Rect> {
    if items.is_empty() {
        return None;
    }
    let mut x0 = items[0].rect.origin.x.0 as i32;
    let mut y0 = items[0].rect.origin.y.0 as i32;
    let mut x1 = x0 + items[0].rect.w.0 as i32;
    let mut y1 = y0 + items[0].rect.h.0 as i32;
    let mut i = 1usize;
    while i < items.len() {
        let r = items[i].rect;
        let rx0 = r.origin.x.0 as i32;
        let ry0 = r.origin.y.0 as i32;
        let rx1 = rx0 + r.w.0 as i32;
        let ry1 = ry0 + r.h.0 as i32;
        if rx0 < x0 { x0 = rx0; }
        if ry0 < y0 { y0 = ry0; }
        if rx1 > x1 { x1 = rx1; }
        if ry1 > y1 { y1 = ry1; }
        i += 1;
    }
    Some(Rect {
        origin: aui_core::Point { x: Px(x0 as u16), y: Px(y0 as u16) },
        w: Px((x1 - x0) as u16),
        h: Px((y1 - y0) as u16),
    })
}

/// **ADR-577**：给一个控件绑上它的**运行时名字**（按钮上写的字）。
///
/// ## 返回 `None` 的两种情形
///
/// | 情形 | 为什么 |
/// |---|---|
/// | 控件名不存在 | **给不存在的东西起名字是一个 bug** |
/// | 名字是空串 | **一个有名字的控件不应该叫空** |
///
/// ## 为什么空字串要拒绝
///
/// **空字串会让「忘了填」与「故意没有名字」看起来一样。**
/// 右键菜单里的分隔线就是真的没有名字 —— 但它不该调用本函数。
pub fn a11y_labeled(widget: &str, label: &'static str) -> Option<A11y> {
    if label.is_empty() {
        return None;
    }
    let base = a11y_of(widget)?;
    Some(A11y { role: base.role, label, value: base.value })
}

/// **ADR-577**：绑名字**并**绑当前值（输入框 / 滑杆）。
///
/// **为什么要单独一个函数**：有值的控件必须**两个都有**。
/// 只给名字不给值，读屏会把它当成一个没有值的控件。
pub fn a11y_valued(
    widget: &str,
    label: &'static str,
    value: &'static str,
) -> Option<A11y> {
    let mut a = a11y_labeled(widget, label)?;
    a.value = Some(value);
    Some(a)
}


/// **ADR-576**：全部 47 个控件名（**与文档 §8.3 清单逐项对账**）。
///
/// **为什么要把它写死在这里**：门禁需要一个「实现侧声明了多少个」的锚点。
pub const ALL_WIDGETS: [&'static str; 47] = [
    "label", "divider", "card", "section-title", "avatar", "row-icon", "icon-tile",
    "progress-bar", "glass-panel", "boot-glass", "wallpaper-swatch", "wallpaper-preview",
    "toggle", "segmented", "segmented3", "accent-slider", "search-box", "mini-select",
    "link-button", "scroll-area", "breadcrumb", "confirm-dialog", "drag-area", "window-dot",
    "tray-button", "section", "option-row", "sidebar-row", "page-header", "file-row",
    "settings-tile", "control-tile", "dock-button", "desktop-icon", "window-frame", "dock",
    "task-bar", "launcher", "desktop-icons", "context-menu", "control-center",
    "notification-center", "notification-card", "calendar-popup", "network-popup",
    "power-menu", "widgets",
];


#[cfg(test)]
mod tests {
    use super::*;

    fn rect(w: u16, h: u16) -> Rect {
        Rect { origin: aui_core::Point { x: Px::ZERO, y: Px::ZERO }, w: Px(w), h: Px(h) }
    }

    #[test]
    fn seventeenth_fill_is_observable_without_corrupting_the_first_sixteen() {
        let mut r = Rendered::empty();
        for i in 0..16 {
            r.push_rect_with_fill(rect(i + 1, 1), u32::from(i));
        }
        assert!(!r.overflowed());
        let full = r.clone();
        r.push_rect_with_fill(rect(17, 1), 16);
        assert!(r.overflowed(), "第 17 条命令被悄悄丢弃，调用方无法识别不完整的结果");
        assert_eq!(r.rects(), full.rects());
        assert_eq!(r.cmds(), full.cmds());
        for i in 0..16 {
            assert_eq!(r.fill_rgba_of(i), Some(i as u32));
        }
    }

    #[test]
    fn paired_appends_are_atomic_when_only_one_array_is_full() {
        let at = rect(10, 8);
        for full_rects in [true, false] {
            let mut r = Rendered::empty();
            for _ in 0..MAX_CMDS {
                if full_rects {
                    r.push_rect(at);
                } else {
                    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: 1 });
                }
            }
            assert!(!r.overflowed());
            for rounded in [true, false] {
                let mut attempt = r.clone();
                if rounded {
                    attempt.push_rect_with_round_fill(at, Px(1), 2);
                } else {
                    attempt.push_rect_with_fill(at, 2);
                }
                assert!(attempt.overflowed());
                assert_eq!(attempt.rects(), r.rects());
                assert_eq!(attempt.cmds(), r.cmds());
                assert_eq!(attempt.fill_rgba_of(0), None);
            }
        }
    }

    #[test]
    fn separate_appends_report_overflow_even_after_a_later_success() {
        let mut rects = Rendered::empty();
        let mut cmds = Rendered::empty();
        let at = rect(2, 3);
        let cmd = DrawCmd::FillRect { rect: at, rgba: 1 };
        for _ in 0..=MAX_CMDS {
            cmds.push_cmd(cmd);
            rects.push_rect(at);
        }
        assert!(rects.overflowed() && cmds.overflowed());
        rects.push_cmd(cmd);
        cmds.push_rect(at);
        assert!(rects.overflowed() && cmds.overflowed());
        assert_eq!((rects.rects().len(), rects.cmds().len()), (MAX_CMDS, 1));
        assert_eq!((cmds.rects().len(), cmds.cmds().len()), (1, MAX_CMDS));
    }

    // ---- rounded_panel / push_rect_with_round_fill ----

    #[test]
    fn rounded_panel_produces_one_round_rect_cmd() {
        let r = rounded_panel(rect(40, 20), Px(8), 0xABCD);
        assert_eq!(r.cmds().len(), 1, "一张面板只该有一条命令");
        match r.cmds()[0] {
            DrawCmd::RoundRect { rect: rr, radius, rgba } => {
                assert_eq!(rr, rect(40, 20));
                assert_eq!(radius, Px(8));
                assert_eq!(rgba, 0xABCD);
            }
            _ => panic!("rounded_panel 必须产出 RoundRect，不是别的命令"),
        }
        assert_eq!(r.rects()[0], rect(40, 20), "布局矩形也要记上，供点击区域复用");
    }

    #[test]
    fn rounded_panel_fill_rgba_of_matches_push_rect_with_fill_contract() {
        // push_rect_with_round_fill 和 push_rect_with_fill 必须遵守同一套
        // rect/cmd 下标对账纪律（ADR-587），否则 fill_rgba_of 这类按下标
        // 查颜色的函数会悄悄错位。
        let r = rounded_panel(rect(40, 20), Px(8), 0xABCD);
        assert_eq!(r.fill_rgba_of(0), Some(0xABCD), "按下标查颜色必须拿到和构造时一样的值");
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

    // ================= W 层（ADR-462）=================

    // ---- X1：toggle 两态底色不同

    #[test]
    fn toggle_on_off_differ() {
        let on = toggle(rect(40, 20), true, 0xAAAA, 0xBBBB, 0xCCCC);
        let off = toggle(rect(40, 20), false, 0xAAAA, 0xBBBB, 0xCCCC);
        let a = match on.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        let b = match off.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_ne!(a, b, "X1：开/关底色必须不同");
    }

    #[test]
    fn toggle_knob_moves() {
        let on = toggle(rect(40, 20), true, 1, 2, 3);
        let off = toggle(rect(40, 20), false, 1, 2, 3);
        let a = on.rects()[1].origin.x;
        let b = off.rects()[1].origin.x;
        assert!(a.0 > b.0, "开时滑块在右");
    }

    // ---- toggle_pill_geom：与 toggle 同形状判据，但不产出 DrawCmd

    #[test]
    fn toggle_pill_geom_track_color_differs() {
        let on = toggle_pill_geom(rect(40, 20), true, 0xAAAA, 0xBBBB, 0xCCCC, 0xDDDD, 3);
        let off = toggle_pill_geom(rect(40, 20), false, 0xAAAA, 0xBBBB, 0xCCCC, 0xDDDD, 3);
        assert_ne!(on.track_rgba, off.track_rgba, "开/关底色必须不同");
        assert_ne!(on.knob_rgba, off.knob_rgba, "开/关滑块色必须不同");
    }

    #[test]
    fn toggle_pill_geom_knob_moves() {
        let on = toggle_pill_geom(rect(40, 20), true, 1, 2, 3, 4, 3);
        let off = toggle_pill_geom(rect(40, 20), false, 1, 2, 3, 4, 3);
        assert!(on.knob_cx > off.knob_cx, "开时滑块圆心在右");
    }

    #[test]
    fn toggle_pill_geom_matches_aui_desktop_formula() {
        // 逐行对账 aui-desktop::toggle_pill 的原始算术（inset=3）：
        // kd = h-6, kr = kd/2, kx(on) = x + w - (kd+3), kx(off) = x + 3, cx = kx + kr。
        let r = rect(40, 20);
        let g_on = toggle_pill_geom(r, true, 0, 0, 0, 0, 3);
        let g_off = toggle_pill_geom(r, false, 0, 0, 0, 0, 3);
        let kd = 20u16 - 6;
        let kr = kd / 2;
        assert_eq!(g_on.knob_r, kr);
        assert_eq!(g_on.knob_cx, (r.origin.x.0 + r.w.0 - (kd + 3)) + kr, "开时圆心 x 必须和原公式一致");
        assert_eq!(g_off.knob_cx, (r.origin.x.0 + 3) + kr, "关时圆心 x 必须和原公式一致");
        assert_eq!(g_on.knob_cy, r.origin.y.0 + r.h.0 / 2);
    }

    // ---- X2：segmented 左/右高亮区域不同

    #[test]
    fn segmented_left_right_differ() {
        let l = segmented(rect(100, 20), true, 0xAA, 0xBB);
        let rt = segmented(rect(100, 20), false, 0xAA, 0xBB);
        let a = match l.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        let b = match rt.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_eq!(a, 0xAA, "左选中时左半是 sel");
        assert_eq!(b, 0xBB, "右选中时左半是 rest");
    }

    #[test]
    fn segmented_two_halves_cover_width() {
        let r = segmented(rect(101, 20), true, 1, 2);
        assert_eq!(r.cmds().len(), 2);
        let a = match r.cmds()[0] { DrawCmd::FillRect { rect, .. } => rect, _ => panic!() };
        let b = match r.cmds()[1] { DrawCmd::FillRect { rect, .. } => rect, _ => panic!() };
        assert_eq!(a.origin.x.add(a.w), b.origin.x, "两段必须相接");
        assert_eq!(b.origin.x.add(b.w), Px(101), "末段到边");
    }

    // ---- X3：segmented3 三段各自高亮

    #[test]
    fn segmented3_highlights_each_segment() {
        let a = segmented3(rect(90, 20), 0, 0xAA, 0xBB);
        let b = segmented3(rect(90, 20), 1, 0xAA, 0xBB);
        let c = segmented3(rect(90, 20), 2, 0xAA, 0xBB);
        let pick = |r: &Rendered, i: usize| match r.cmds()[i] {
            DrawCmd::FillRect { rgba, .. } => rgba,
            _ => panic!(),
        };
        assert_eq!(pick(&a, 0), 0xAA, "current=0 时第 0 段高亮");
        assert_eq!(pick(&b, 1), 0xAA, "current=1 时第 1 段高亮");
        assert_eq!(pick(&c, 2), 0xAA, "current=2 时第 2 段高亮");
    }

    #[test]
    fn segmented3_three_segments_cover_width() {
        let r = segmented3(rect(91, 20), 0, 1, 2);
        assert_eq!(r.cmds().len(), 3);
        let last = match r.cmds()[2] { DrawCmd::FillRect { rect, .. } => rect, _ => panic!() };
        assert_eq!(last.origin.x.add(last.w), Px(91), "末段到边");
    }

    #[test]
    fn segmented3_clamps_out_of_range() {
        let r = segmented3(rect(90, 20), 9, 0xAA, 0xBB);
        let first = match r.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_eq!(first, 0xAA, "越界钳到 0");
    }

    // ---- X4：accent_slider 三个位置

    #[test]
    fn accent_slider_zero_has_no_fill() {
        let r = accent_slider(rect(200, 8), 0, 1, 2, 3);
        // 轨道 + 滑块（没有填充）
        assert_eq!(r.cmds().len(), 2, "0 位置：轨道 + 滑块");
    }

    #[test]
    fn accent_slider_half_fill_width() {
        let r = accent_slider(rect(200, 8), 500, 1, 2, 3);
        let f = match r.cmds()[1] { DrawCmd::FillRect { rect, .. } => rect, _ => panic!() };
        assert_eq!(f.w, Px(100), "200 的 50% = 100");
    }

    #[test]
    fn accent_slider_full_fill_width() {
        let r = accent_slider(rect(200, 8), 1000, 1, 2, 3);
        let f = match r.cmds()[1] { DrawCmd::FillRect { rect, .. } => rect, _ => panic!() };
        assert_eq!(f.w, Px(200));
    }

    // ---- search_box / mini_select / link_button

    #[test]
    fn search_box_has_bg_and_icon() {
        let r = search_box(rect(120, 24), 0xB0, Px(12), 0x1C);
        assert_eq!(r.cmds().len(), 2, "底框 + 图标");
        assert_eq!(r.rects()[1].w, Px(12));
    }

    #[test]
    fn mini_select_closed_has_no_list() {
        let r = mini_select(rect(80, 20), 5, false, Px(18), 0xAB);
        assert_eq!(r.cmds().len(), 1, "未展开只有主框");
    }

    #[test]
    fn mini_select_open_adds_list() {
        let r = mini_select(rect(80, 20), 5, true, Px(18), 0xAB);
        assert_eq!(r.cmds().len(), 2, "展开多一个列表框");
        assert_eq!(r.rects()[1].h, Px(90), "5 行 x 18px");
    }

    #[test]
    fn link_button_primary_differs() {
        let p = link_button(rect(60, 20), true, false, 0xAA, 0xBB);
        let q = link_button(rect(60, 20), false, false, 0xAA, 0xBB);
        let a = match p.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        let b = match q.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_ne!(a, b);
    }

    #[test]
    fn link_button_stub_emits_nothing() {
        let r = link_button(rect(60, 20), true, true, 0xAA, 0xBB);
        assert_eq!(r.cmds().len(), 0, "stub 不发命令");
    }

    // ---- scroll_area

    #[test]
    fn scroll_area_insets_and_bar() {
        let r = scroll_area(rect(100, 50), Padding::all(Px(4)), true, Px(6), 0x9);
        assert_eq!(r.rects()[0].w, Px(92), "100 - 4 - 4");
        assert_eq!(r.cmds().len(), 1, "滚动条一条");
    }

    #[test]
    fn scroll_area_without_bar() {
        let r = scroll_area(rect(100, 50), Padding::all(Px(4)), false, Px(6), 0x9);
        assert_eq!(r.cmds().len(), 0);
    }

    // ---- breadcrumb

    #[test]
    fn breadcrumb_two_halves_and_sep() {
        let r = breadcrumb(rect(100, 20), Px(4), 0x5);
        assert_eq!(r.rects().len(), 2, "两段文本盒");
        assert_eq!(r.cmds().len(), 1, "一个分隔符");
    }

    // ---- X5：confirm_dialog danger 改配色

    #[test]
    fn confirm_dialog_danger_changes_button() {
        let a = confirm_dialog(rect(400, 300), true, false, 0xA, 0xD, 0x5);
        let b = confirm_dialog(rect(400, 300), true, true, 0xA, 0xD, 0x5);
        let x = match a.cmds().last().unwrap() { DrawCmd::FillRect { rgba, .. } => *rgba, _ => panic!() };
        let y = match b.cmds().last().unwrap() { DrawCmd::FillRect { rgba, .. } => *rgba, _ => panic!() };
        assert_ne!(x, y, "X5：danger 必须改主按钮配色");
    }

    #[test]
    fn confirm_dialog_closed_emits_nothing() {
        let r = confirm_dialog(rect(400, 300), false, false, 1, 2, 3);
        assert_eq!(r.cmds().len(), 0, "未打开不发命令");
    }

    // ---- drag_area

    #[test]
    fn drag_area_has_box() {
        let r = drag_area(rect(50, 50));
        assert_eq!(r.rects().len(), 1);
        assert_eq!(r.cmds().len(), 0, "拖拽区不画底");
    }

    // ---- X6：window_dot 三种 kind 三种颜色

    #[test]
    fn window_dot_three_kinds_differ() {
        let a = window_dot(rect(12, 12), DOT_CLOSE, 0xC, 0x1, 0x2);
        let b = window_dot(rect(12, 12), DOT_MIN, 0xC, 0x1, 0x2);
        let c = window_dot(rect(12, 12), DOT_MAX, 0xC, 0x1, 0x2);
        let pick = |r: &Rendered| match r.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_eq!(pick(&a), 0xC);
        assert_eq!(pick(&b), 0x1);
        assert_eq!(pick(&c), 0x2);
        assert_ne!(pick(&a), pick(&b));
        assert_ne!(pick(&b), pick(&c));
    }

    #[test]
    fn window_dot_unknown_falls_back_to_close() {
        let r = window_dot(rect(12, 12), 99, 0xC, 0x1, 0x2);
        let v = match r.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_eq!(v, 0xC, "未知 kind 回退到关");
    }

    // ---- tray_button

    #[test]
    fn tray_button_active_changes_bg() {
        let a = tray_button(rect(32, 32), true, false, 0xAA, 0xBB, 0xC);
        let b = tray_button(rect(32, 32), false, false, 0xAA, 0xBB, 0xC);
        let x = match a.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        let y = match b.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_ne!(x, y);
    }

    #[test]
    fn tray_button_badge_adds_dot() {
        let a = tray_button(rect(32, 32), false, true, 0xAA, 0xBB, 0xC);
        let b = tray_button(rect(32, 32), false, false, 0xAA, 0xBB, 0xC);
        assert_eq!(a.cmds().len(), b.cmds().len() + 1, "徽标多一个点");
    }


    // ================= C 层（ADR-463）=================

    // ---- Y6：section 上下 padding 都进内容盒

    #[test]
    fn section_content_insets_both_paddings() {
        let r = section(rect(200, 100), Px(20), Px(8), Px(6), Px(6));
        let c = r.rects()[1];
        assert_eq!(c.h, Px(60), "100 - 20(title) - 8(spacing) - 6 - 6");
    }

    #[test]
    fn section_only_top_padding_would_differ() {
        // 上下 padding 不同时，内容盒高度必须相差对应值
        let a = section(rect(200, 100), Px(20), Px(8), Px(0), Px(0));
        let b = section(rect(200, 100), Px(20), Px(8), Px(10), Px(10));
        assert_eq!(a.rects()[1].h.0 - b.rects()[1].h.0, 20, "Y6：两边都要减");
    }

    // ---- Y1：option_row.last 决定底部分隔线

    #[test]
    fn option_row_last_has_no_divider() {
        let a = option_row(rect(200, 40), true, false, Padding::all(Px(8)), 0x9);
        let b = option_row(rect(200, 40), false, false, Padding::all(Px(8)), 0x9);
        assert_eq!(a.cmds().len(), 0, "last 不画线");
        assert_eq!(b.cmds().len(), 1, "非 last 画一条");
    }

    #[test]
    fn option_row_last_divider_at_bottom() {
        let r = option_row(rect(200, 40), false, false, Padding::all(Px(8)), 0x9);
        let l = match r.cmds()[0] { DrawCmd::FillRect { rect, .. } => rect, _ => panic!() };
        assert_eq!(l.origin.y.add(l.h), Px(40), "线在底部");
        assert_eq!(l.h, Px(1));
    }

    #[test]
    fn option_row_insets_content() {
        let r = option_row(rect(200, 40), true, false, Padding::all(Px(8)), 0x9);
        assert_eq!(r.rects()[1].w, Px(184));
    }

    // ---- Y2 / Y3：sidebar_row selected + chevron

    #[test]
    fn sidebar_row_selected_changes_bg() {
        let a = sidebar_row(rect(180, 32), true, false, true, 0xAA, 0xBB, 0xC, 0xD);
        let b = sidebar_row(rect(180, 32), false, false, true, 0xAA, 0xBB, 0xC, 0xD);
        let x = match a.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        let y = match b.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_eq!(x, 0xAA, "Y2：选中用 sel_rgba");
        assert_eq!(y, 0xBB, "未选中用 rest_rgba");
    }

    #[test]
    fn sidebar_row_chevron_adds_box() {
        let a = sidebar_row(rect(180, 32), false, true, true, 1, 2, 3, 4);
        let b = sidebar_row(rect(180, 32), false, false, true, 1, 2, 3, 4);
        assert_eq!(a.cmds().len(), b.cmds().len() + 1, "Y3：chevron 多一个盒");
    }

    #[test]
    fn sidebar_row_last_has_no_divider() {
        let a = sidebar_row(rect(180, 32), false, false, true, 1, 2, 3, 4);
        let b = sidebar_row(rect(180, 32), false, false, false, 1, 2, 3, 4);
        assert_eq!(a.cmds().len(), 1, "last：仅底色");
        assert_eq!(b.cmds().len(), 2, "非 last：底色 + 线");
    }

    // ---- page_header

    #[test]
    fn page_header_icon_shifts_text() {
        let with = page_header(rect(300, 48), true, Px(32), 0x9);
        let without = page_header(rect(300, 48), false, Px(32), 0x9);
        // **rects 顺序**：[0]=at，有图标时 [1]=图标盒、[2]=文本盒；
        // 无图标时 [1]=文本盒。**所以不能拿同一个下标比。**
        assert_eq!(with.rects().len(), 3, "有图标：at + 图标 + 文本");
        assert_eq!(without.rects().len(), 2, "无图标：at + 文本");
        let tw = with.rects()[2].origin.x;
        let tn = without.rects()[1].origin.x;
        assert!(tw.0 > tn.0, "有图标时文本往右移");
    }

    #[test]
    fn page_header_without_icon_emits_no_icon_cmd() {
        let r = page_header(rect(300, 48), false, Px(32), 0x9);
        assert_eq!(r.cmds().len(), 0);
    }

    // ---- Y4（承重）：file_row selected 与 cut 独立

    #[test]
    fn file_row_selected_and_cut_are_independent() {
        let base = file_row(rect(400, 28), false, false, 0xAA, 0xBB, 0xCC);
        let sel = file_row(rect(400, 28), true, false, 0xAA, 0xBB, 0xCC);
        let cut = file_row(rect(400, 28), false, true, 0xAA, 0xBB, 0xCC);
        let both = file_row(rect(400, 28), true, true, 0xAA, 0xBB, 0xCC);
        let pick = |r: &Rendered| match r.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_eq!(pick(&base), 0xCC, "常态");
        assert_eq!(pick(&sel), 0xAA, "Y4：选中");
        assert_eq!(pick(&cut), 0xBB, "Y4：剪切");
        assert_eq!(pick(&both), 0xAA, "同时时选中优先");
        assert_ne!(pick(&sel), pick(&cut), "**两个量必须独立**");
    }

    #[test]
    fn file_row_has_icon_box() {
        let r = file_row(rect(400, 28), false, false, 1, 2, 3);
        assert_eq!(r.rects().len(), 2, "整行 + 图标位");
    }

    // ---- settings_tile / Y5 control_tile

    #[test]
    fn settings_tile_has_icon_title_detail() {
        let r = settings_tile(rect(200, 84), Px(40), 0x9);
        // **rects 顺序**：[0]=at，[1]=图标盒，[2]=标题，[3]=详情
        assert_eq!(r.rects().len(), 4, "at + 图标 + 标题 + 详情");
        assert_eq!(r.rects()[1].w, Px(40), "图标盒尺寸来自入参");
        assert_eq!(r.rects()[2].h, Px(16), "标题行高");
        assert_eq!(r.rects()[3].h, Px(14), "详情行高");
    }

    #[test]
    fn control_tile_active_changes_bg() {
        let a = control_tile(rect(120, 60), true, 0xAA, 0xBB, Px(24), 0xC);
        let b = control_tile(rect(120, 60), false, 0xAA, 0xBB, Px(24), 0xC);
        let x = match a.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        let y = match b.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_ne!(x, y, "Y5：active 必须改底色");
    }

    #[test]
    fn control_tile_has_icon_box() {
        let r = control_tile(rect(120, 60), false, 1, 2, Px(24), 3);
        assert_eq!(r.rects().len(), 2);
    }


    // ================= 命令 → 像素（ADR-464）=================

    // ---- Z1（承重）：半透明面板真正混合到目标

    #[test]
    fn z1_translucent_panel_blends_onto_target() {
        use aui_render::{MemoryTarget, Rgba8888};
        // **实测澄清一件事**：`MemoryTarget::fill_span` 是**直接覆盖**（`*p = rgba`），
        // **不做 alpha 混合**。混合由 `aui_render::blend_over` 单独提供。
        // 所以判据分两段：① 命令确实落到了像素；② 半透明渲染要用 blend_over。

        // ① 命令 → 像素：半透明底被写进去（值是预乘后的 src）
        let mut buf = [0xFF_FF_FF_FFu32; 4];
        let mut t = MemoryTarget::new(&mut buf, 4, 1, 4);
        let glass = theme::premul(0x00_00_00_80);
        let r = glass_panel(rect(4, 1), glass);
        let n = render_to(r.cmds(), &mut t);
        assert_eq!(n, 1, "Z1：一条 FillRect");
        assert_eq!(t.pixel(0, 0).unwrap(), glass, "Z1：命令必须真正落到像素");
        assert_ne!(t.pixel(0, 0).unwrap(), 0xFF_FF_FF_FF, "Z1：面板必须有效果");

        // ② 半透明合成：用 blend_over（与渲染层同一个函数）
        let dst = Rgba8888::from_u32(0xFF_FF_FF_FF);
        let src = Rgba8888::from_u32(glass);
        let out = aui_render::blend_over(dst, src);
        assert_eq!(out.a, 0xFF, "alpha 不变");
        let rr = out.r;
        assert!(rr > 100 && rr < 160, "Z1：混合后应在 127 附近，实际={rr}");
        assert_ne!(out.to_u32(), 0x00_00_00_FF, "Z1：不能变成纯黑（那是忘了预乘）");
    }

    #[test]
    fn z1b_opaque_panel_overwrites() {
        use aui_render::MemoryTarget;
        let mut buf = [0x11_22_33_FFu32; 2];
        let mut t = MemoryTarget::new(&mut buf, 2, 1, 2);
        let r = glass_panel(rect(2, 1), theme::premul(0xAB_CD_EF_FF));
        render_to(r.cmds(), &mut t);
        assert_eq!(t.pixel(0, 0).unwrap(), 0xAB_CD_EF_FF, "不透明应完全覆盖");
    }

    // ---- Z2： confirm_dialog 未打开时目标不变

    #[test]
    fn z2_closed_dialog_leaves_target_untouched() {
        use aui_render::MemoryTarget;
        let mut buf = [0x77_88_99_FFu32; 16];
        let before = buf;
        let mut t = MemoryTarget::new(&mut buf, 4, 4, 4);
        let r = confirm_dialog(rect(4, 4), false, false, 1, 2, 3);
        let n = render_to(r.cmds(), &mut t);
        assert_eq!(n, 0, "Z2：未打开时零条命令");
        assert_eq!(buf, before, "Z2：目标字节必须逐位不变");
    }

    // ---- Z3：超出边界被静默裁剪不 panic

    #[test]
    fn z3_out_of_bounds_is_clipped_silently() {
        use aui_render::MemoryTarget;
        let mut buf = [0u32; 4];
        let mut t = MemoryTarget::new(&mut buf, 2, 2, 2);
        // 一个完全在界外的矩形
        let mut r = Rendered::empty();
        let far = Rect { origin: aui_core::Point { x: Px(100), y: Px(100) }, w: Px(10), h: Px(10) };
        r.push_cmd(DrawCmd::FillRect { rect: far, rgba: 0xFF_00_00_FF });
        let n = render_to(r.cmds(), &mut t);
        assert_eq!(n, 1, "命令还是走了一遍");
        assert_eq!(buf, [0u32; 4], "Z3：界外不能写到缓冲区");
    }

    #[test]
    fn z3b_partial_overlap_clips_to_visible_part() {
        use aui_render::MemoryTarget;
        let mut buf = [0u32; 4];
        let mut t = MemoryTarget::new(&mut buf, 2, 2, 2);
        // 跨界矩形：从 (1,0) 开始宽 5 高 1
        let mut r = Rendered::empty();
        let cross = Rect { origin: aui_core::Point { x: Px(1), y: Px(0) }, w: Px(5), h: Px(1) };
        r.push_cmd(DrawCmd::FillRect { rect: cross, rgba: 0xFF_00_00_FF });
        render_to(r.cmds(), &mut t);
        assert_eq!(t.pixel(1, 0).unwrap(), 0xFF_00_00_FF, "可见部分要画");
        assert_eq!(t.pixel(0, 0).unwrap(), 0, "左边不该被画");
    }

    // ---- premul 与 aui-render 的一致性

    #[test]
    fn premul_matches_aui_render() {
        use aui_render::Rgba8888;
        for v in [0x00_00_00_00u32, 0xFF_FF_FF_FF, 0xAB_CD_EF_80, 0x12_34_56_01, 0x80_40_20_C0] {
            let mine = theme::premul(v);
            let theirs = Rgba8888::from_u32(v).premultiply().to_u32();
            assert_eq!(mine, theirs, "**预乘必须逐位与 aui-render 一致**：v={v:#x}");
        }
    }


    // ---- **ADR-576：控件到无障碍角色的映射** ----

    /// **47 个控件名，每一个都必须有角色**（不得落到 Unspecified）。
    #[test]
    fn every_widget_has_a_role() {
        for w in ALL_WIDGETS {
            let a = a11y_of(w).unwrap_or_else(|| panic!("{} 没有 a11y 映射", w));
            assert!(a.is_specified(), "{} 落到了 Unspecified", w);
        }
    }

    /// **未知名字返回 None**（不是「返回 Unspecified」）。
    #[test]
    fn unknown_widget_is_none() {
        assert!(a11y_of("no-such-widget").is_none());
        assert!(a11y_of("").is_none());
    }

    /// **`ALL_WIDGETS` 里的名字两两不同**（否则覆盖率会被虚高）。
    #[test]
    fn widget_names_are_unique() {
        for i in 0..ALL_WIDGETS.len() {
            for j in (i + 1)..ALL_WIDGETS.len() {
                assert_ne!(ALL_WIDGETS[i], ALL_WIDGETS[j], "重名: {}", ALL_WIDGETS[i]);
            }
        }
    }

    /// **有值概念的控件必须带 `Some`**。
    #[test]
    fn value_bearing_widgets_have_value() {
        for w in ["progress-bar", "accent-slider", "search-box"] {
            let a = a11y_of(w).unwrap();
            assert!(a.value.is_some(), "{} 应该有一个值", w);
        }
        // 按钮类不该有值
        for w in ["icon-tile", "link-button", "dock-button"] {
            let a = a11y_of(w).unwrap();
            assert!(a.value.is_none(), "{} 不应该有值", w);
        }
    }

    /// **对话类控件必须是 Dialog，菜单类是 Menu**（分层不能乱）。
    #[test]
    fn dialog_and_menu_roles_are_correct() {
        for w in ["confirm-dialog", "control-center", "notification-center", "calendar-popup"] {
            assert_eq!(a11y_of(w).unwrap().role, Role::Dialog, "{} 应是 Dialog", w);
        }
        for w in ["context-menu", "launcher", "power-menu", "mini-select"] {
            assert_eq!(a11y_of(w).unwrap().role, Role::Menu, "{} 应是 Menu", w);
        }
    }


    // ---- **ADR-577：运行时绑定的无障碍节点** ----

    /// **绑上名字后 `label` 真的有值**（ADR-576 的缺口在这里补上）。
    #[test]
    fn labeled_widget_has_real_label() {
        let a = a11y_labeled("link-button", "了解更多").expect("应有映射");
        assert_eq!(a.label, "了解更多");
        assert_eq!(a.role, Role::Button, "角色不能丢");
        assert!(a.has_label());
    }

    /// **空名字必须被拒绝**（否则「忘了填」与「故意没名字」混为一谈）。
    #[test]
    fn empty_label_is_rejected() {
        assert!(a11y_labeled("link-button", "").is_none(), "空名字不能通过");
    }

    /// **未知控件名必须被拒绝**（不能给不存在的东西起名字）。
    #[test]
    fn unknown_widget_cannot_be_labeled() {
        assert!(a11y_labeled("no-such-widget", "名字").is_none());
    }

    /// **带值的绑定必须同时有名字与值**。
    #[test]
    fn valued_widget_has_both() {
        let a = a11y_valued("search-box", "搜索", "aurora").expect("应有映射");
        assert_eq!(a.label, "搜索");
        assert_eq!(a.value, Some("aurora"));
        assert_eq!(a.role, Role::TextField);
    }

    /// **空名字的带值绑定也被拒绝**。
    #[test]
    fn valued_with_empty_label_is_rejected() {
        assert!(a11y_valued("search-box", "", "x").is_none());
    }

    /// **角色不被绑定改变** —— 绑名字只补 `label`，不能改 `role`。
    #[test]
    fn labeling_preserves_role() {
        for w in ["confirm-dialog", "context-menu", "accent-slider", "dock"] {
            let base = a11y_of(w).unwrap();
            let named = a11y_labeled(w, "x").unwrap();
            assert_eq!(named.role, base.role, "{} 的角色被改了", w);
        }
    }


    // ---- **ADR-581：差异结果的消费方** ----

    fn rc(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { origin: aui_core::Point { x: Px(x), y: Px(y) }, w: Px(w), h: Px(h) }
    }

    /// **全 Same ⇒ 零重绘**（这是本函数存在的意义）。
    #[test]
    fn all_same_means_no_repaint() {
        let diffs = [Diff::Same, Diff::Same, Diff::Same];
        let rects = [rc(0, 0, 10, 10), rc(0, 10, 10, 10), rc(0, 20, 10, 10)];
        let mut out = [Repaint { index: 99, rect: rc(0, 0, 0, 0) }; 3];
        let n = repaints_from_diffs(&diffs, &rects, &mut out);
        assert_eq!(n, 0, "全 Same 不能有任何重绘");
    }

    /// **只有 Changed 的被选中**。
    #[test]
    fn only_changed_is_selected() {
        let diffs = [Diff::Same, Diff::Changed, Diff::Same];
        let rects = [rc(0, 0, 10, 10), rc(0, 10, 10, 10), rc(0, 20, 10, 10)];
        let mut out = [Repaint { index: 99, rect: rc(0, 0, 0, 0) }; 3];
        let n = repaints_from_diffs(&diffs, &rects, &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0].index, 1);
        assert_eq!(out[0].rect, rc(0, 10, 10, 10), "必须是下标 1 的矩形");
    }

    /// **Added 与 Replaced 也要重绘**。
    #[test]
    fn added_and_replaced_are_selected() {
        let diffs = [Diff::Added, Diff::Replaced, Diff::Same];
        let rects = [rc(0, 0, 5, 5), rc(5, 0, 5, 5), rc(10, 0, 5, 5)];
        let mut out = [Repaint { index: 99, rect: rc(0, 0, 0, 0) }; 3];
        let n = repaints_from_diffs(&diffs, &rects, &mut out);
        assert_eq!(n, 2);
        assert_eq!(out[0].index, 0);
        assert_eq!(out[1].index, 1);
    }

    /// **Removed 不重绘** —— 它在新树里没有矩形。
    #[test]
    fn removed_is_not_repainted() {
        let diffs = [Diff::Removed, Diff::Same];
        let rects = [rc(0, 0, 5, 5), rc(5, 0, 5, 5)];
        let mut out = [Repaint { index: 99, rect: rc(0, 0, 0, 0) }; 2];
        let n = repaints_from_diffs(&diffs, &rects, &mut out);
        assert_eq!(n, 0, "Removed 不该重绘");
    }

    /// **矩形数组比差异短 ⇒ 停下，不取假矩形**。
    #[test]
    fn short_rects_stops_safely() {
        let diffs = [Diff::Changed, Diff::Changed];
        let rects = [rc(0, 0, 5, 5)];   // 只有 1 个
        let mut out = [Repaint { index: 99, rect: rc(0, 0, 0, 0) }; 2];
        let n = repaints_from_diffs(&diffs, &rects, &mut out);
        assert_eq!(n, 1, "只能写 1 条");
    }

    /// **输出缓冲区小 ⇒ 只写满，不越界**。
    #[test]
    fn small_out_buffer_is_safe() {
        let diffs = [Diff::Changed, Diff::Changed, Diff::Changed];
        let rects = [rc(0, 0, 5, 5), rc(5, 0, 5, 5), rc(10, 0, 5, 5)];
        let mut out = [Repaint { index: 99, rect: rc(0, 0, 0, 0) }; 1];
        let n = repaints_from_diffs(&diffs, &rects, &mut out);
        assert_eq!(n, 1);
        assert_eq!(out[0].index, 0);
    }

    /// **包围盒必须覆盖全部**。
    #[test]
    fn union_covers_all() {
        let items = [
            Repaint { index: 0, rect: rc(10, 10, 5, 5) },
            Repaint { index: 1, rect: rc(30, 20, 5, 5) },
        ];
        let u = union_of_repaints(&items).unwrap();
        assert_eq!(u.origin.x.0, 10);
        assert_eq!(u.origin.y.0, 10);
        assert_eq!(u.w.0, 25, "10..35 宽 25");
        assert_eq!(u.h.0, 15, "10..25 高 15");
    }

    /// **空集合 ⇒ None**。
    #[test]
    fn empty_union_is_none() {
        assert!(union_of_repaints(&[]).is_none());
    }

    /// **一个真实场景：重绘面积确实变小**（本片的核心主张）。
    #[test]
    fn repaint_area_shrinks_in_real_case() {
        // 3 项列表，只有中间一项变了
        let diffs = [Diff::Same, Diff::Changed, Diff::Same];
        let rects = [rc(0, 0, 100, 30), rc(0, 30, 100, 30), rc(0, 60, 100, 30)];
        let mut out = [Repaint { index: 99, rect: rc(0, 0, 0, 0) }; 3];
        let n = repaints_from_diffs(&diffs, &rects, &mut out);
        let area: u32 = out[..n].iter().map(|r| r.rect.w.0 as u32 * r.rect.h.0 as u32).sum();
        let full: u32 = rects.iter().map(|r| r.w.0 as u32 * r.h.0 as u32).sum();
        assert_eq!(area, 3000, "只重绘中间那一项 100x30");
        assert_eq!(full, 9000, "全量是 9000");
        assert!(area < full / 2, "重绘面积必须显著小于全量");
    }

}
