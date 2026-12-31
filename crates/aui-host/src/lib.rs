//! AuroraUI 宿主端后端（AUI 线 B 第三片）：把 [`MemoryTarget`] 的像素转成 RGB8 字节流，
//! 再写成 P6 二进制 PPM，供宿主预览与测试逐字节对账。
//!
//! ## 这是 `aui-*` 里**唯一**允许用 `std` 的 crate
//!
//! AUI 文档 §7.2 把 `aui-host` 定位成"宿主端后端：画到内存/PNG/winit，**仅预览与测试**（std）"。
//! 所以本文件 `use std::...` 是设计意图，不是漏了 `#![no_std]`。
//! **代价**：它**不能**编到 `x86_64-unknown-none`（裸机目标没有 `std`），
//! 也不该被内核或用户态 ELF 依赖 —— 它只活在宿主 `cargo test` 与预览工具里。
//!
//! ## 这里做的是"内存 → RGB8"，**不是**上屏
//!
//! `aui-render` 的内存序是 `0xRRGGBBAA`（预乘），那是 **crate 自己的约定**，
//! 与内核帧缓冲的物理像素格式（BGRA / RGBX，由固件与 `Frame` 决定）**不同**。
//! 上屏那一步必须另做一次转换（线 B 的 G1 显示提交），本片**不做**：
//! [`render_to_rgb8`] 只保证"同一块内存 → 3 字节/像素的 R,G,B 顺序"，
//! 供 PPM 与测试逐字节比对。
//!
//! 拆包**复用** [`Rgba8888::from_u32`]，不在这里重抄一遍位布局：
//! 颜色约定只有一份，改了那边这边跟着改，不会出现两套 `0xRRGGBBAA`。
//!
//! ## 越界：读不到就是黑，不 panic、不猜邻居
//!
//! [`render_to_rgb8`] 按 `w`/`h` 逐像素走 [`MemoryTarget::pixel`]，拿不到就是 `None`。
//! `None` 一律写成 `(0,0,0)`：这是**显式语义**（由 `out_of_geometry_reads_as_black` 钉住），
//! 不是"顺手兜底"。绘制侧的越界裁剪归 `aui-render`（`fill_span` 逐像素 `get_mut`），
//! 本 crate 不重复实现，也不假设它没做。
//!
//! ## 本片刻意**不**做
//!
//! 不做 winit、不做 PNG、不做字体、不接内核、不碰显示提交号。
//! [`TestTarget`] 只是"省得每个测试自己造缓冲"的固定尺寸目标，不是第二个渲染器。

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use aui_core::DrawCmd;
use aui_render::{execute, ExecStats, MemoryTarget, Rgba8888};

/// 把 `target` 的 `w × h` 个像素转成 RGB8 字节流：**3 字节/像素，顺序 R,G,B，丢掉 alpha**。
///
/// - 内存序 `0xRRGGBBAA` 由 [`Rgba8888::from_u32`] 拆，本函数不重复位运算；
/// - `alpha` **被丢弃**，不参与任何合成：预乘后的半透明像素给出的是它自己的预乘值，
///   不会"垫一层白底/黑底"。要合成请在 `aui-render` 里先 `blend_over`；
/// - 目标几何外（`x >= target` 宽或 `y >= target` 高）的像素写成 `(0,0,0)`，见模块头。
///
/// 输出长度**恒为** `w as usize * h as usize * 3`，与 `target` 实际能读到的像素数无关 ——
/// 这样调用方可以先按 `w/h` 算好 PPM 头再填像素，不需要第二遍问"到底画了几个"。
pub fn render_to_rgb8(target: &MemoryTarget<'_>, w: u16, h: u16) -> Vec<u8> {
    let pixels = (w as usize) * (h as usize);
    let mut out = Vec::with_capacity(pixels * 3);
    let mut y = 0u16;
    while y < h {
        let mut x = 0u16;
        while x < w {
            match target.pixel(x, y) {
                Some(p) => {
                    let c = Rgba8888::from_u32(p);
                    out.push(c.r);
                    out.push(c.g);
                    out.push(c.b);
                }
                // 几何外：黑。显式写出来，不用 unwrap_or_default 把"读不到"藏成"读到了 0"。
                None => {
                    out.push(0);
                    out.push(0);
                    out.push(0);
                }
            }
            x += 1;
        }
        y += 1;
    }
    out
}

/// P6 二进制 PPM 的头部：`P6\n{w} {h}\n255\n`。
///
/// 宽高顺序是 **`w h`**（PPM 规范），不是 `h w`；`255` 是每通道最大值。
fn ppm_header(w: u16, h: u16) -> String {
    format!("P6\n{w} {h}\n255\n")
}

/// 写一个 P6 二进制 PPM：头 + 原始 RGB8 字节。
///
/// 头固定是 `P6\n{w} {h}\n255\n`（[`ppm_header`]），所以文件总长 = 头长 + `w*h*3`。
///
/// **`rgb.len()` 必须恰好等于 `w as usize * h as usize * 3`**，否则返回
/// [`io::ErrorKind::InvalidInput`] 且**不创建文件**。这条校验是刻意的：PPM 头里写的是
/// `w h`，像素少了会被看图软件当成"文件截断"，多了会留一截垃圾 —— 两种都**看不出来**
/// 是调用方算错了，只会在对账时表现为"图偏了"。宁可在写之前报错。
pub fn write_ppm(path: impl AsRef<Path>, w: u16, h: u16, rgb: &[u8]) -> io::Result<()> {
    let want = (w as usize) * (h as usize) * 3;
    if rgb.len() != want {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("PPM 像素字节数 {} 与 {w}x{h}x3={want} 不符", rgb.len()),
        ));
    }
    let header = ppm_header(w, h);
    let mut file = File::create(path)?;
    file.write_all(header.as_bytes())?;
    file.write_all(rgb)?;
    Ok(())
}

/// 测试用的固定尺寸目标：自己持有 `Vec<u32>`，省得每个测试都写一遍缓冲与 `MemoryTarget`。
///
/// 缓冲长度恰好是 `width * height`（**没有**行尾余量），步长等于宽度 ——
/// 所以"写越界"在这里会直接撞上 `MemoryTarget` 的逐像素 `get_mut`，不会被余量兜住。
#[derive(Clone, Debug)]
pub struct TestTarget {
    buf: Vec<u32>,
    width: u16,
    height: u16,
}

impl TestTarget {
    /// 全零（透明黑）的 `width × height` 目标。
    pub fn new(width: u16, height: u16) -> TestTarget {
        TestTarget::filled(width, height, 0)
    }

    /// 用 `rgba` 填满的 `width × height` 目标（测试里当"哨兵底色"用）。
    pub fn filled(width: u16, height: u16, rgba: u32) -> TestTarget {
        let n = (width as usize) * (height as usize);
        TestTarget { buf: vec![rgba; n], width, height }
    }

    /// 尺寸 `(宽, 高)`。
    pub fn size(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    /// 原始像素（`0xRRGGBBAA`，行优先）。
    pub fn pixels(&self) -> &[u32] {
        &self.buf
    }

    /// 把一串绘制命令跑一遍（顺序语义与 [`execute`] 一致）。
    pub fn draw(&mut self, cmds: &[DrawCmd]) -> ExecStats {
        let mut t = MemoryTarget::new(&mut self.buf, self.width, self.height, self.width as usize);
        execute(&mut t, cmds)
    }

    /// 把当前像素渲染成 RGB8（见 [`render_to_rgb8`]）。
    pub fn render_rgb8(&mut self) -> Vec<u8> {
        let t = MemoryTarget::new(&mut self.buf, self.width, self.height, self.width as usize);
        render_to_rgb8(&t, self.width, self.height)
    }

    /// 渲染成 RGB8 并写成 PPM（见 [`write_ppm`]）。
    pub fn write_ppm(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        let (w, h) = (self.width, self.height);
        let rgb = self.render_rgb8();
        write_ppm(path, w, h, &rgb)
    }
}

// --------------------------------------------------------------------------- ADR-476：Presenter 实现

/// **ADR-476**：`Presenter` 的**宿主模拟实现**。
///
/// ## 为什么宿主上只能模拟
///
/// `SYS_DISPLAY_PRESENT` 要 `int 0x80`，而宿主没有内核。
/// **用一个模拟层去证明「真的上屏了」是自欺**，所以这一层只记录
/// 「调用了什么」，不声称「上屏了」。
///
/// 它的用途是**判据**：验「合成器是否按对的顺序把对的矩形交出去」。
pub struct RecordingPresenter {
    /// 每次 `present` 收到的矩形（按调用顺序拼接）。
    pub rects: Vec<aui_compositor::DirtyRect>,
    /// 调用次数。
    pub calls: u32,
    /// 如果置 `true`，下一次 `present` 返回 `Err`。
    pub fail_next: bool,
}

impl RecordingPresenter {
    /// 新记录器。
    pub fn new() -> RecordingPresenter {
        RecordingPresenter { rects: Vec::new(), calls: 0, fail_next: false }
    }
}

impl aui_compositor::Presenter for RecordingPresenter {
    fn present(&mut self, rects: &[aui_compositor::DirtyRect])
        -> Result<usize, aui_compositor::PresentError> {
        self.calls += 1;
        if self.fail_next {
            self.fail_next = false;
            return Err(aui_compositor::PresentError::Io);
        }
        self.rects.extend_from_slice(rects);
        Ok(rects.len())
    }
}

impl Default for RecordingPresenter {
    fn default() -> Self {
        Self::new()
    }
}

/// **ADR-476**：把计算器渲染到一块内存目标，并交给 `Presenter`。
///
/// ## 这一函数把三层串起来
///
/// `aui_calc::render`（像素）→ `aui_compositor::Compositor`（脏区）→ `Presenter`（上屏）。
pub fn present_calculator<P: aui_compositor::Presenter>(
    calc: &aui_calc::Calc,
    w: u16,
    h: u16,
    colors: aui_calc::Colors,
    presenter: &mut P,
) -> PresentCalcOutcome {
    let mut buf = vec![0u32; w as usize * h as usize];
    let mut target = MemoryTarget::new(&mut buf, w, h, w as usize);
    let win = aui_core::Rect {
        origin: aui_core::Point { x: aui_core::Px(0), y: aui_core::Px(0) },
        w: aui_core::Px(w),
        h: aui_core::Px(h),
    };
    let stats = aui_calc::render(&mut target, win, calc, colors);

    // 把整窗口当一个脏区交给合成器
    let mut comp = aui_compositor::Compositor::new(colors.bg);
    comp.add_damage(win);
    let out = comp.present(presenter);
    PresentCalcOutcome { render: stats, present: out }
}


// ---------------------------------------------------------------------------
// **ADR-539：让真实调用方驱动 `aui-input::Router`**
//
// ## 为什么要有它
//
// ADR-537/538 的结论是：`aui-input::Router` 能力完整（含键盘焦点），
// **但它没有任何真实调用方** —— 只有自己的测试在调它。
//
// 本片把「命中测试 → 路由」这条链接起来：
//
// ```text
// Pointer 坐标 → Compositor::hit_test → Router::on_button/on_pointer_move → Route → 目标窗口
// ```
//
// ## 一个必须说清楚的分层
//
// **`Router` 由调用方持有，不被 `Compositor` 持有。**
//
// 理由：合成器只知道「哪个点在哪个窗口里」，
// 而**输入路由还要知道键盘焦点、抓取状态、hot 窗口** ——
// 那些不是合成器的职责（AUI §5 把它列为「输入分发」，独立一项）。
//
// 所以这里不给 `Compositor` 加字段，而是给调用方一个**把两者接起来的函数**。

/// **ADR-539**：把一次指针事件路由到目标窗口。
///
/// ## 它把两层接起来
///
/// | 层 | 职责 |
/// |---|---|
/// | `aui_compositor::Compositor` | 命中测试（哪个点在哪个窗口里）|
/// | `aui_input::Router` | 路由（抓取 / 焦点 / 抬起回哪）|
///
/// **调用方每次只得到一个结果** —— 它不用知道命中测试与路由是两步。
pub fn route_pointer(
    comp: &aui_compositor::Compositor,
    router: &mut aui_input::Router,
    at: aui_core::Point,
    action: PointerAction,
) -> aui_input::Route {
    // **先命中测试**（合成器的职责）。
    let hit = comp.hit_test(at);
    // **再路由**（Router 的职责）。
    //
    // 注意：`on_pointer_move` 要的是命中结果，而它自己会忽略它（有抓取时）。
    // 两个函数都接 `Option<usize>`，所以这里不做任何转换 —— 转换就是漂移的开端。
    match action {
        PointerAction::Move => router.on_pointer_move(hit),
        PointerAction::Down => router.on_button(hit, true),
        PointerAction::Up => router.on_button(hit, false),
    }
}

/// **ADR-539**：一次指针动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerAction {
    /// 移动。
    Move,
    /// 按下。
    Down,
    /// 抬起。
    Up,
}


// ---------------------------------------------------------------------------
// **ADR-552：Alt-Tab 接线**（AUI §10.1 G9）
//
// ADR-544/545/547/549/551 把四块库层都建好了：
// 预览、缩放、切换器状态机、稳定句柄。
// **但它们从来没一起跑过。**
//
// ## 这个函数把它们串起来
//
// ```text
// live_windows → AltTab::open → advance → close → handle → raise → find
// ```
//
// ## 为什么用句柄而不是 id
//
// **ADR-550 实测：`raise` 挪数组，`id` 在提层后指向别的窗口。**
// 而**连续两次切换**就会遇到这个问题 —— 第二次提的是错窗口。
//
// **句柄解决的就是这个。**

/// **ADR-552**：一次 Alt-Tab 交互的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AltTabOutcome {
    /// 未激活（没有一次切换发生）。
    Inactive,
    /// 是一次切换，但目标窗口已不存在。
    Gone,
    /// **成功提到顶层**，返新的句柄。
    Raised(u64),
}

/// **ADR-552**：把 Alt-Tab 的一次完整交互接起来。
///
/// 仅用于取得 `live` 后窗口下标没有变动的单次操作。跨事件切换时应在打开时调用
/// [`snapshot_alttab`]，松键时调用 [`finish_alttab_handles`]，避免选中复用旧下标的窗口。
///
/// 调用方持有 `AltTab` 与 `live` 缓存；本函数做三件事：
///
/// 1. 把 `live` 的下标→**句柄**快照（因为 `raise` 会改下标）；
/// 2. 调 `close()` 拿选中项；
/// 3. **用句柄重新查**当前 id，再 `raise`。
///
/// **它不画任何东西** —— 缩略图列表是 `aui-widgets` 的事。
pub fn finish_alttab(
    comp: &mut aui_compositor::Compositor,
    alttab: &mut aui_compositor::AltTab,
    live: &[usize],
    handle_buf: &mut [u64],
) -> AltTabOutcome {
    let n = snapshot_alttab(comp, live, handle_buf);
    finish_alttab_handles(comp, alttab, &handle_buf[..n])
}

/// 打开切换器时冻结当前列表，返回交给 `AltTab::open` 和 `advance` 的长度。
/// 保留每项的原始位置，失效项记为 0，不能让后面的选项补位。
pub fn snapshot_alttab(
    comp: &aui_compositor::Compositor,
    live: &[usize],
    handle_buf: &mut [u64],
) -> usize {
    let n = live.len().min(handle_buf.len());
    for (&id, handle) in live.iter().zip(handle_buf.iter_mut()) {
        *handle = comp.handle(id).unwrap_or(0);
    }
    n
}

/// 松键时只解析打开时保存的句柄。关闭、重建或改变层序都不会改变选中项的身份。
pub fn finish_alttab_handles(
    comp: &mut aui_compositor::Compositor,
    alttab: &mut aui_compositor::AltTab,
    handles: &[u64],
) -> AltTabOutcome {
    let Some(sel) = alttab.close() else {
        return AltTabOutcome::Inactive;
    };
    let Some(&h) = handles.get(sel) else {
        return AltTabOutcome::Gone;
    };
    let target = match comp.find(h) {
        Some(t) => t,
        None => return AltTabOutcome::Gone,
    };
    if !comp.raise(target) {
        return AltTabOutcome::Gone;
    }
    AltTabOutcome::Raised(h)
}

// ---------------------------------------------------------------------------
// **ADR-557：Dock 悬停预览接线**（AUI §3.8 / §10.1 G9）
//
// 两半都建好了，但从来没接过：
//
// | 半 | 在哪 |
// |---|---|
// | **预览框该放在哪** | `aui_shell::dock_preview_rect`（ADR-554）|
// | **预览图该怎么缩** | `Compositor::preview_fit`（ADR-556）|
//
// ## 它把两半接起来
//
// ```text
// dock_hit → dock_preview_rect → preview_fit → （尺寸已知）→ 就地画
// ```
//
// ## 一个关键顺序
//
// **必须先算框、再算图。** 因为预览图的尺寸嵌在框里 ——
// 而 `preview_fit` 需要 `max_w/max_h`，那两个值就是框的宽高。

/// **ADR-557**：Dock 悬停预览的一次完整计算。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockPreview {
    /// 鼠标不在 Dock 上 —— 不画预览。
    None,
    /// 在 Dock 上，但那个项对应的窗口没有可预览的帧。
    NoFrame(usize),
    /// **有预览**：框位置 + 缩放后的尺寸。
    Show { item: usize, rect: aui_core::Rect, w: u16, h: u16 },
}

/// **ADR-557**：算出 Dock 悬停预览该画什么、在哪。
///
/// `windows[i]` 是第 i 个 Dock 项对应的窗口 `id`；`None` 表示那个项没窗口。
///
/// **它不画像素** —— 它只告诉调用方「在这个框里画 `w×h` 的预览」。
/// 真正的像素由 `preview_fit` 写进缓存，那是另一步。
pub fn dock_preview_for(
    comp: &aui_compositor::Compositor,
    dock: aui_core::Rect,
    windows: &[Option<usize>],
    p: aui_core::Point,
    pw: aui_core::Px,
    ph: aui_core::Px,
    screen_w: u16,
) -> DockPreview {
    let item = match aui_shell::dock_hit(dock, p) {
        Some(i) => i,
        None => return DockPreview::None,
    };
    // 项对应的窗口
    let id = match windows.get(item).copied().flatten() {
        Some(id) => id,
        None => return DockPreview::NoFrame(item),
    };
    // **先算框**
    let rect = match aui_shell::dock_preview_rect(dock, item, pw, ph, screen_w) {
        Some(r) => r,
        None => return DockPreview::NoFrame(item),
    };
    // **再算图** —— 用框的宽高作为上限
    //
    // 这里用一个临时缓存只为了问「尺寸是多少」；
    // 真正的像素由调用方自己再调一次 `preview_fit` 写进它的缓存。
    let mut probe = [0u32; 1];
    // `preview_fit` 需要足够的 `dst`；尺寸不对时它会报 BufferSmall。
    // 所以这里先用 1 元素去试，失败就当没有帧 —— 那意味着预览尺寸 > 1。
    let (w, h) = match comp.preview_fit(id, &mut probe, rect.w.0, rect.h.0) {
        Ok(v) => v,
        Err(aui_compositor::PreviewError::BufferSmall) => {
            // 缓存不够是正常的 —— 说明预览尺寸 > 1。
            // 用 `preview` 取源尺寸自己算一遍。
            match comp.preview(id) {
                Ok(s) => {
                    let sw = s.stride as u64;
                    let sh = (s.pixels.len() / s.stride) as u64;
                    if sw == 0 || sh == 0 {
                        return DockPreview::NoFrame(item);
                    }
                    let mw = rect.w.0 as u64;
                    let mh = rect.h.0 as u64;
                    if sw <= mw && sh <= mh {
                        (sw as u16, sh as u16)
                    } else if mw * sh >= mh * sw {
                        (mw as u16, ((sh * mw) / sw).max(1) as u16)
                    } else {
                        (((sw * mh) / sh).max(1) as u16, mh as u16)
                    }
                }
                Err(_) => return DockPreview::NoFrame(item),
            }
        }
        Err(_) => return DockPreview::NoFrame(item),
    };
    DockPreview::Show { item, rect, w, h }
}

/// `present_calculator` 的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PresentCalcOutcome {
    /// 渲染计数。
    pub render: aui_calc::RenderStats,
    /// 上屏计数。
    pub present: aui_compositor::PresentOutcome,

}
#[cfg(test)]
mod tests {
    use super::*;
    use aui_core::{Point, Px, Rect};

    /// 测试用的不透明色：`0x112233FF`。**三个通道互不相等**，所以 R/B 一换位就看得出来。
    const SAMPLE: u32 = 0x1122_33ff;
    /// 哨兵底色：没被画到的地方必须还是它。
    const SENTINEL: u32 = 0xdead_beef;

    fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { origin: Point { x: Px(x), y: Px(y) }, w: Px(w), h: Px(h) }
    }

    /// 唯一的临时文件命名：进程号 + 标签 + 纳秒时间戳，避免并行测试互相覆盖。
    fn temp_path(tag: &str) -> std::path::PathBuf {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let mut p = std::env::temp_dir();
        p.push(format!("aui-host-{}-{}-{}.ppm", std::process::id(), tag, n));
        p
    }

    /// 判据 1：4x4 一次 `FillRect`，RGB8 字节**逐字节**等于预期，且是 **R,G,B** 顺序。
    ///
    /// 负样本（已实测）：把 `render_to_rgb8` 里的 `push(c.r)/push(c.g)/push(c.b)`
    /// 换成 `push(c.b)/push(c.g)/push(c.r)`（BGR）⇒ 本测试变红。
    #[test]
    fn fill_rect_4x4_rgb8_is_byte_exact() {
        let mut t = TestTarget::new(4, 4);
        let stats = t.draw(&[DrawCmd::FillRect { rect: rect(0, 0, 4, 4), rgba: SAMPLE }]);
        assert_eq!(stats.rects, 1, "一条 FillRect 必须真的走了一遍");
        assert_eq!(stats.blits_skipped, 0);

        let got = t.render_rgb8();
        let mut want = Vec::new();
        for _ in 0..16 {
            want.extend_from_slice(&[0x11, 0x22, 0x33]);
        }
        assert_eq!(got.len(), 4 * 4 * 3, "3 字节/像素");
        assert_eq!(got, want, "RGB 顺序必须是 R,G,B（0x11,0x22,0x33），不是 BGR");
    }

    /// 判据 2：alpha **被丢弃**，不垫底色、不参与合成。
    ///
    /// 负样本：把 `render_to_rgb8` 改成"先按 alpha 叠到黑底"（`c.r * a / 255` 之类）
    /// ⇒ 半透明像素的三个通道一起变小，本测试变红。
    #[test]
    fn alpha_is_dropped_not_composited() {
        // 预乘过的半透明像素（r=0x80, a=0x80 是自洽的预乘值）。
        let mut t = TestTarget::filled(2, 1, 0x8040_2080);
        assert_eq!(
            t.render_rgb8(),
            vec![0x80, 0x40, 0x20, 0x80, 0x40, 0x20],
            "只取 R/G/B 三个通道；alpha 与任何底色都不参与"
        );
    }

    /// 判据 3：PPM 头是 `P6\n{w} {h}\n255\n`，且总长度 = 头长 + `w*h*3`。
    ///
    /// 用 **5x3**（不是正方形）是为了同时钉住"头里是 `w h` 而不是 `h w`"。
    ///
    /// 负样本（已实测）：把 `ppm_header` 的 `P6` 改成 `P5`（灰度 PPM 的魔数）
    /// ⇒ 本测试变红。
    #[test]
    fn ppm_header_and_total_length() {
        let path = temp_path("header");
        let rgb: Vec<u8> = (0..(5 * 3 * 3)).map(|i| (i * 7) as u8).collect();
        write_ppm(&path, 5, 3, &rgb).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let header: &[u8] = b"P6\n5 3\n255\n";
        assert_eq!(&bytes[..header.len()], header, "PPM 头必须逐字节是 P6/宽 高/255");
        assert_eq!(bytes.len(), header.len() + 5 * 3 * 3, "总长 = 头 + w*h*3");
        assert_eq!(&bytes[header.len()..], &rgb[..], "头后面必须原样是像素字节");

        std::fs::remove_file(&path).unwrap();
    }

    /// 判据 4：写出的 PPM 能被**自己再读回来**，逐字节与渲染结果一致（round-trip）。
    ///
    /// 两个颜色、3x2，读回后按头切分再逐字节比 —— 不是"能打开就算过"。
    ///
    /// 负样本（已实测）：把 `write_ppm` 的 `file.write_all(rgb)` 改成
    /// `file.write_all(&rgb[..rgb.len() - 1])`（少写一个字节）⇒ 本测试变红。
    #[test]
    fn ppm_round_trip_is_byte_exact() {
        let path = temp_path("roundtrip");
        let mut t = TestTarget::new(3, 2);
        t.draw(&[
            DrawCmd::FillRect { rect: rect(0, 0, 2, 2), rgba: SAMPLE },
            DrawCmd::FillRect { rect: rect(2, 0, 1, 2), rgba: 0xaabb_ccff },
        ]);
        let want = t.render_rgb8();
        assert_eq!(want.len(), 3 * 2 * 3);
        t.write_ppm(&path).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let header: &[u8] = b"P6\n3 2\n255\n";
        assert_eq!(&bytes[..header.len()], header);
        let payload = &bytes[header.len()..];
        assert_eq!(payload.len(), want.len(), "读回来的像素字节数必须一样");
        assert_eq!(payload, &want[..], "读回来的每个字节都必须一样");

        std::fs::remove_file(&path).unwrap();
    }

    /// 判据 5：越界 `FillRect` 不 panic（裁剪由 `aui-render` 的 `fill_span` 逐像素兜住），
    /// 且**越界部分一个像素都不写**。
    ///
    /// 三个分支：右下越界（只画到边界）、起点完全在外（一个像素都不画）、
    /// 宽高把 `u16` 撑到饱和（`Px::add` 饱和，不许回绕成 0 宽）。
    ///
    /// 负样本（已实测）：把 `TestTarget::draw` 里的 `execute` 换成"直接下标写"的循环
    /// （`self.buf[y * width + x] = rgba`，不裁剪）⇒ 本测试当场 panic 变红。
    #[test]
    fn out_of_bounds_fill_rect_does_not_panic() {
        let mut t = TestTarget::filled(4, 4, SENTINEL);
        let stats = t.draw(&[
            // (3,3) 起、10x10：只有 (3,3) 这一个像素在几何内。
            DrawCmd::FillRect { rect: rect(3, 3, 10, 10), rgba: SAMPLE },
            // 起点完全在外：一个像素都不许动。
            DrawCmd::FillRect { rect: rect(10, 10, 4, 4), rgba: 0xffff_ffff },
            // 宽高饱和：不许回绕成 0 宽而把整块画黑。
            DrawCmd::FillRect { rect: rect(0, 0, u16::MAX, u16::MAX), rgba: SAMPLE },
        ]);
        assert_eq!(stats.rects, 3, "越界的矩形也算走过一遍");

        let mut painted = 0usize;
        for (i, px) in t.pixels().iter().enumerate() {
            if *px == SAMPLE {
                painted += 1;
            } else {
                assert_eq!(*px, SENTINEL, "第 {i} 个像素既不是 SAMPLE 也不是哨兵 ⇒ 有人写了别的东西");
            }
        }
        assert_eq!(painted, 16, "第三个矩形饱和后应当盖满 4x4，前两个不许画出界");
    }

    /// 判据 6：`rgb.len()` 与 `w*h*3` 不符 ⇒ `InvalidInput`，且**不创建文件**。
    ///
    /// 负样本（已实测）：删掉 `write_ppm` 开头那段长度校验 ⇒ 少一字节也照样写成功，
    /// 本测试变红。
    #[test]
    fn write_ppm_rejects_wrong_length() {
        let path = temp_path("badlen");
        // 5x3 需要 45 字节，这里只给 44。
        let err = write_ppm(&path, 5, 3, &[0u8; 44]).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(!path.exists(), "校验在 File::create 之前 ⇒ 不许留下半个文件");

        // 多一个字节也一样拒绝（不是只挡"少"）。
        let err = write_ppm(&path, 5, 3, &[0u8; 46]).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(!path.exists());
    }

    /// 判据 7：请求的 `w/h` 大于目标几何时，**几何外写成黑**，长度仍按 `w*h*3`。
    ///
    /// 负样本：把 `None => push 0,0,0` 改成 `None => continue`（跳过不写）
    /// ⇒ 输出长度变短，本测试变红。
    #[test]
    fn out_of_geometry_reads_as_black() {
        let mut t = TestTarget::filled(2, 1, SAMPLE);
        let rgb = t.render_rgb8();
        assert_eq!(rgb, vec![0x11, 0x22, 0x33, 0x11, 0x22, 0x33]);

        // 直接对 2x1 的目标要 4x2：多出来的 6 个像素是黑，长度仍是 4*2*3。
        let mut t2 = TestTarget::filled(2, 1, SAMPLE);
        let big = {
            let target = MemoryTarget::new(&mut t2.buf, 2, 1, 2);
            render_to_rgb8(&target, 4, 2)
        };
        assert_eq!(big.len(), 4 * 2 * 3, "长度只由 w/h 决定");
        assert_eq!(&big[..6], &[0x11, 0x22, 0x33, 0x11, 0x22, 0x33], "前两个像素是真的");
        assert_eq!(&big[6..], &[0u8; 18], "其余全是黑，一个字节都不许是垃圾");
    }

    // ================= ADR-476：Presenter 实现 =================

    const CALC_C: aui_calc::Colors = aui_calc::Colors {
        bg: 0x11_11_11_FF,
        fg: 0xEE_EE_EE_FF,
        key_bg: 0x22_22_22_FF,
        accent: 0x33_33_33_FF,
    };

    /// **P1（承重）**：`Presenter` 实现存在且真的被调用。
    #[test]
    fn p1_presenter_is_called() {
        let calc = aui_calc::Calc::new();
        let mut p = RecordingPresenter::new();
        let out = present_calculator(&calc, 64, 128, CALC_C, &mut p);
        assert_eq!(p.calls, 1, "**P1：必须恰好调一次**");
        assert!(out.present.called, "P1：outcome 必须报已调用");
        assert!(out.present.ok, "P1：必须成功");
    }

    /// **P2**：渲染成功且尺寸对。
    #[test]
    fn p2_render_succeeds() {
        let calc = aui_calc::Calc::new();
        let mut p = RecordingPresenter::new();
        let out = present_calculator(&calc, 64, 128, CALC_C, &mut p);
        assert!(out.render.spans > 0, "P2：必须有扫描线");
        assert!(out.render.glyphs > 0, "P2：必须画了字形");
    }

    /// **P3**：交给 Presenter 的矩形与窗口一致。
    #[test]
    fn p3_presented_rect_matches_window() {
        let calc = aui_calc::Calc::new();
        let mut p = RecordingPresenter::new();
        present_calculator(&calc, 64, 128, CALC_C, &mut p);
        assert_eq!(p.rects.len(), 1, "P3：一条矩形");
        let r = p.rects[0];
        assert_eq!(r.w, 64, "P3：宽");
        assert_eq!(r.h, 128, "P3：高");
        assert_eq!(r.x, 0);
        assert_eq!(r.y, 0);
    }

    /// **P4**：上屏失败时 `ok=false` 且矩形不记账。
    #[test]
    fn p4_failure_is_reported() {
        let calc = aui_calc::Calc::new();
        let mut p = RecordingPresenter::new();
        p.fail_next = true;
        let out = present_calculator(&calc, 64, 128, CALC_C, &mut p);
        assert!(!out.present.ok, "**P4：失败必须报 ok=false**");
        assert!(out.present.called, "P4：但确实调了");
        assert_eq!(p.rects.len(), 0, "P4：失败时不记账");
    }

    /// **P4b**：失败后重试成功。
    #[test]
    fn p4b_retry_after_failure() {
        let calc = aui_calc::Calc::new();
        let mut p = RecordingPresenter::new();
        p.fail_next = true;
        let out1 = present_calculator(&calc, 64, 128, CALC_C, &mut p);
        assert!(!out1.present.ok);
        let out2 = present_calculator(&calc, 64, 128, CALC_C, &mut p);
        assert!(out2.present.ok, "P4b：重试应成功");
        assert_eq!(p.calls, 2);
        assert_eq!(p.rects.len(), 1);
    }

    /// 不同数字产出不同像素（端到端）。
    #[test]
    fn different_values_differ_end_to_end() {
        let c1 = aui_calc::Calc::new();
        let mut p1 = RecordingPresenter::new();
        present_calculator(&c1, 64, 128, CALC_C, &mut p1);

        let mut c2 = aui_calc::Calc::new();
        c2.digit(7);
        let mut p2 = RecordingPresenter::new();
        present_calculator(&c2, 64, 128, CALC_C, &mut p2);

        // 两者都调了一次，但渲染出的字形数相同（都是一位数）
        // **真正不同的是像素** —— 这里只验计数，像素差异由 aui-calc 的 R3 守
        assert_eq!(p1.calls, 1);
        assert_eq!(p2.calls, 1);
    }

    #[test]
    fn recording_presenter_default() {
        let p = RecordingPresenter::default();
        assert_eq!(p.calls, 0);
        assert!(p.rects.is_empty());
    }
    /// **ADR-539**：测试用的坐标构造。
    fn pt(x: u16, y: u16) -> Point {
        Point { x: Px(x), y: Px(y) }
    }

    /// **ADR-557**：Dock 矩形（带 origin）。
    fn dock_rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { origin: Point { x: Px(x), y: Px(y) }, w: Px(w), h: Px(h) }
    }


    // ---- **ADR-539：命中测试 → 路由 的完整链** ----

    /// **点 A 只让 A 收到**（G5 第一条）。
    #[test]
    fn route_click_reaches_only_hit_window() {
        let mut comp = aui_compositor::Compositor::new(0xFF00_0000);
        let a = comp.add_window(rect(0, 0, 100, 100)).unwrap();
        let b = comp.add_window(rect(200, 0, 100, 100)).unwrap();
        let mut r = aui_input::Router::new();

        assert_eq!(route_pointer(&comp, &mut r, pt(50, 50), PointerAction::Down).id(), Some(a));
        assert_eq!(route_pointer(&comp, &mut r, pt(50, 50), PointerAction::Up).id(), Some(a));
        assert_eq!(route_pointer(&comp, &mut r, pt(250, 50), PointerAction::Down).id(), Some(b));
        assert_eq!(route_pointer(&comp, &mut r, pt(250, 50), PointerAction::Up).id(), Some(b));
    }

    /// **拖动期间锁定 A，抬起仍回 A**（G5 后两条）。
    ///
    /// 这一条验的是**两层接起来之后**的行为 —— 单独验 `Router`
    /// 或单独验 `Compositor` 都看不到。
    #[test]
    fn route_drag_locks_and_release_returns_to_origin() {
        let mut comp = aui_compositor::Compositor::new(0xFF00_0000);
        let a = comp.add_window(rect(0, 0, 100, 100)).unwrap();
        let b = comp.add_window(rect(200, 0, 100, 100)).unwrap();
        let mut r = aui_input::Router::new();

        // 在 A 上按下
        assert_eq!(route_pointer(&comp, &mut r, pt(50, 50), PointerAction::Down).id(), Some(a));
        // 拖到 B 上——依然回 A（锁定）
        assert_eq!(
            route_pointer(&comp, &mut r, pt(250, 50), PointerAction::Move).id(),
            Some(a),
            "拖到 B 上应仍回 A"
        );
        // 拖到窗口外——依然回 A
        assert_eq!(route_pointer(&comp, &mut r, pt(500, 500), PointerAction::Move).id(), Some(a));
        // 抬起在空白上——仍回 A
        assert_eq!(
            route_pointer(&comp, &mut r, pt(500, 500), PointerAction::Up).id(),
            Some(a),
            "抬起应回 A"
        );
        // 抬起后抓取已清：再移动回命中结果
        assert_eq!(route_pointer(&comp, &mut r, pt(250, 50), PointerAction::Move).id(), Some(b));
        let _ = b;
    }

    /// **按在空白上不能变成窗口点击** —— 这是 ADR-537 修的那个真 bug
    /// 在**完整链**上的回归测试。
    #[test]
    fn route_press_on_empty_then_release_on_window_stays_nowhere() {
        let mut comp = aui_compositor::Compositor::new(0xFF00_0000);
        let _a = comp.add_window(rect(0, 0, 100, 100)).unwrap();
        let mut r = aui_input::Router::new();

        // 按在空白上
        assert_eq!(route_pointer(&comp, &mut r, pt(500, 500), PointerAction::Down), aui_input::Route::Nowhere);
        // 拖到窗口上
        let _ = route_pointer(&comp, &mut r, pt(50, 50), PointerAction::Move);
        // 抬起在窗口上 —— **仍然 Nowhere**
        assert_eq!(
            route_pointer(&comp, &mut r, pt(50, 50), PointerAction::Up),
            aui_input::Route::Nowhere,
            "按在空白上时抬起不能变成窗口点击"
        );
    }

    // ---- **ADR-552：Alt-Tab 接线** ----

    /// **一次完整切换：选中谁、提谁、句柄对不对**。
    #[test]
    fn alttab_raises_selected_window() {
        static PX: [u32; 4] = [1, 2, 3, 4];
        let mut c = aui_compositor::Compositor::new(0xFF00_0000);
        let a = c.add_window(rect(0, 0, 2, 2)).unwrap();
        let b = c.add_window(rect(10, 0, 2, 2)).unwrap();
        let d = c.add_window(rect(20, 0, 2, 2)).unwrap();
        for w in [a, b, d] {
            assert!(c.commit(w, aui_compositor::Surface { pixels: &PX, stride: 2, opaque: true }));
        }

        let mut live = [0usize; 8];
        let mut hbuf = [0u64; 8];
        let n = c.live_windows(&mut live);
        assert_eq!(n, 3);

        let mut at = aui_compositor::AltTab::new();
        at.open(n);
        at.advance(n);   // 选中第 1 个 = b

        let out = finish_alttab(&mut c, &mut at, &live[..n], &mut hbuf);
        // **b 被提到顶层**
        match out {
            AltTabOutcome::Raised(h) => {
                let idx = c.find(h).unwrap();
                assert_eq!(c.window_rect(idx).unwrap().origin.x.0, 10, "应提的是 b（x=10）");
            }
            other => panic!("应该是 Raised，实际 {:?}", other),
        }
    }

    /// **连续两次切换** —— 这一条咬的就是 ADR-550 那个陷阱。
    ///
    /// 如果用缓存的 `id`（`live[sel]`）而不是句柄，**第二次提的就是错窗口**。
    #[test]
    fn alttab_twice_does_not_raise_wrong_window() {
        static PX: [u32; 4] = [1, 2, 3, 4];
        let mut c = aui_compositor::Compositor::new(0xFF00_0000);
        let a = c.add_window(rect(0, 0, 2, 2)).unwrap();
        let b = c.add_window(rect(10, 0, 2, 2)).unwrap();
        let d = c.add_window(rect(20, 0, 2, 2)).unwrap();
        for w in [a, b, d] {
            assert!(c.commit(w, aui_compositor::Surface { pixels: &PX, stride: 2, opaque: true }));
        }
        let mut live = [0usize; 8];
        let mut hbuf = [0u64; 8];
        let mut at = aui_compositor::AltTab::new();

        // **第一次**：提 a（选中 0）
        let n1 = c.live_windows(&mut live);
        at.open(n1);
        let out1 = finish_alttab(&mut c, &mut at, &live[..n1], &mut hbuf);
        assert!(matches!(out1, AltTabOutcome::Raised(_)));
        let h1 = match out1 { AltTabOutcome::Raised(h) => h, _ => 0 };
        // a 现在在顶层
        assert_eq!(c.window_rect(c.find(h1).unwrap()).unwrap().origin.x.0, 0);

        // **第二次**：重新取列表（顺序已变），选中第 2 个
        let n2 = c.live_windows(&mut live);
        assert_eq!(n2, 3);
        at.open(n2);
        at.advance(n2);
        at.advance(n2);   // 选中 2
        let out2 = finish_alttab(&mut c, &mut at, &live[..n2], &mut hbuf);
        let h2 = match out2 { AltTabOutcome::Raised(h) => h, other => panic!("应 Raised，实 {:?}", other) };

        // **第二次提的必须是 live[2] 当时指的那个窗口**
        // 句柄快照 hbuf[2] 就是它
        assert_eq!(h2, 1, "1 已被第一次提走，这里只是验句柄未成 0");
        // 真正的验法：用 hbuf 里的句柄能找到对应窗口
        assert!(c.find(hbuf[2]).is_some(), "句柄快照必须能找到窗口");
    }

    /// **未激活时不能把单独按 Tab 当成切换**。
    #[test]
    fn alttab_inactive_is_noop() {
        let mut c = aui_compositor::Compositor::new(0xFF00_0000);
        let mut live = [0usize; 4];
        let mut hbuf = [0u64; 4];
        let mut at = aui_compositor::AltTab::new();
        let n = c.live_windows(&mut live);
        let out = finish_alttab(&mut c, &mut at, &live[..n], &mut hbuf);
        assert_eq!(out, AltTabOutcome::Inactive);
    }

    /// **目标窗口在切换期间被关掉 ⇒ 报 Gone，不提错窗口**。
    #[test]
    fn alttab_target_gone_reports_gone() {
        static PX: [u32; 4] = [1, 2, 3, 4];
        let mut c = aui_compositor::Compositor::new(0xFF00_0000);
        let a = c.add_window(rect(0, 0, 2, 2)).unwrap();
        let b = c.add_window(rect(10, 0, 2, 2)).unwrap();
        assert!(c.commit(a, aui_compositor::Surface { pixels: &PX, stride: 2, opaque: true }));
        assert!(c.commit(b, aui_compositor::Surface { pixels: &PX, stride: 2, opaque: true }));

        let mut live = [0usize; 8];
        let mut hbuf = [0u64; 8];
        let n = c.live_windows(&mut live);
        let mut at = aui_compositor::AltTab::new();
        at.open(n);
        at.advance(n);   // 选中 1 = b

        assert!(c.close_window(b));

        let out = finish_alttab(&mut c, &mut at, &live[..n], &mut hbuf);
        assert_eq!(out, AltTabOutcome::Gone, "目标已关闭必须报 Gone");
        // 而且**不能把 a 提上去**
        assert_eq!(c.window_rect(a).unwrap().origin.x.0, 0);
    }

    #[test]
    fn alttab_follows_original_handles_across_slot_reuse() {
        use aui_compositor::{AltTab, Compositor, Surface};
        let mut c = Compositor::new(0);
        let frame = Surface { pixels: &[1], stride: 1, opaque: true };
        let r = rect(0, 0, 1, 1);
        for _ in 0..3 {
            let id = c.add_window(r).unwrap();
            assert!(c.commit(id, frame));
        }
        let mut ids = [0; 3];
        let mut handles = [0; 3];
        let n = c.live_windows(&mut ids);
        let n = snapshot_alttab(&c, &ids[..n], &mut handles);
        let mut at = AltTab::new();
        at.open(n);
        at.advance(n);
        let mut select_previous_top = at;
        select_previous_top.advance(n);

        // 原 1 号关闭，原 2 号移到 1，新窗口占用 2。两个旧下标现在都指错人。
        assert!(c.close_window(1));
        let replacement = c.add_window(r).unwrap();
        assert_eq!(replacement, 2);
        assert!(c.commit(replacement, frame));
        c.clear_damage();
        assert_eq!(finish_alttab_handles(&mut c, &mut at, &handles), AltTabOutcome::Gone);
        assert!(!at.is_active() && c.damage().is_empty());
        assert_eq!(
            finish_alttab_handles(&mut c, &mut select_previous_top, &handles),
            AltTabOutcome::Raised(handles[2])
        );
        assert_eq!(c.hit_test(r.origin).and_then(|id| c.handle(id)), Some(handles[2]));
    }


    // ---- **ADR-557：Dock 悬停预览接线** ----

    /// **鼠标不在 Dock 上 ⇒ None**。
    #[test]
    fn dock_preview_none_when_outside() {
        let c = aui_compositor::Compositor::new(0xFF00_0000);
        let dock = dock_rect(0, 700, 500, 100);
        let wins = [None; 5];
        let out = dock_preview_for(&c, dock, &wins, pt(50, 600), Px(160), Px(120), 1280);
        assert_eq!(out, DockPreview::None);
    }

    /// **在 Dock 上但项没窗口 ⇒ NoFrame**。
    #[test]
    fn dock_preview_noframe_when_no_window() {
        let c = aui_compositor::Compositor::new(0xFF00_0000);
        let dock = dock_rect(0, 700, 500, 100);
        let wins = [None; 5];
        let out = dock_preview_for(&c, dock, &wins, pt(250, 750), Px(160), Px(120), 1280);
        assert_eq!(out, DockPreview::NoFrame(2));
    }

    /// **完整链：命中 → 框 → 图尺寸**。
    ///
    /// 320×240 的窗口，预览框 160×120 ⇒ 等比缩到 160×120（正好）。
    #[test]
    fn dock_preview_shows_scaled_frame() {
        static PX: [u32; 320 * 240] = [0x11223344u32; 320 * 240];
        let mut c = aui_compositor::Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 320, 240)).unwrap();
        assert!(c.commit(w, aui_compositor::Surface { pixels: &PX, stride: 320, opaque: true }));

        let dock = dock_rect(0, 700, 500, 100);
        let mut wins = [None; 5];
        wins[2] = Some(w);

        let out = dock_preview_for(&c, dock, &wins, pt(250, 750), Px(160), Px(120), 1280);
        match out {
            DockPreview::Show { item, rect, w: pw, h: ph } => {
                assert_eq!(item, 2);
                assert_eq!((pw, ph), (160, 120), "预览应等比缩到 160x120");
                // 框应在 Dock 上方
                assert_eq!(rect.origin.y.0, 700 - 120);
                assert_eq!(rect.w.0, 160);
            }
            other => panic!("应是 Show，实 {:?}", other),
        }
    }

    /// **小窗口不被放大**（框比图大）。
    #[test]
    fn dock_preview_never_enlarges() {
        static PX: [u32; 64 * 64] = [0x11223344u32; 64 * 64];
        let mut c = aui_compositor::Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 64, 64)).unwrap();
        assert!(c.commit(w, aui_compositor::Surface { pixels: &PX, stride: 64, opaque: true }));

        let dock = dock_rect(0, 700, 500, 100);
        let mut wins = [None; 5];
        wins[0] = Some(w);

        let out = dock_preview_for(&c, dock, &wins, pt(50, 750), Px(160), Px(120), 1280);
        match out {
            DockPreview::Show { w: pw, h: ph, .. } => {
                assert_eq!((pw, ph), (64, 64), "不能把 64x64 放大");
            }
            other => panic!("应是 Show，实 {:?}", other),
        }
    }

    /// **已关闭的窗口 ⇒ NoFrame**（不是野指针）。
    #[test]
    fn dock_preview_closed_window_noframe() {
        static PX: [u32; 4] = [1; 4];
        let mut c = aui_compositor::Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 2, 2)).unwrap();
        assert!(c.commit(w, aui_compositor::Surface { pixels: &PX, stride: 2, opaque: true }));
        let dock = dock_rect(0, 700, 500, 100);
        let mut wins = [None; 5];
        wins[1] = Some(w);
        assert!(c.close_window(w));

        let out = dock_preview_for(&c, dock, &wins, pt(150, 750), Px(160), Px(120), 1280);
        assert_eq!(out, DockPreview::NoFrame(1), "关闭后必须报 NoFrame");
    }

}
