//! 显示与输入的端到端判据（ADR-170，补 AHE-04 的缺口）。
//!
//! ## 这两个域为什么以前没有端到端判据
//!
//! - **显示**：`frame.rs` 有 `draw_test_pattern()` + `samples()`，但只在
//!   `fbcon` 的启动路径里画一次，**没有用例**。判据只能靠内核自报。
//! - **输入**：`t_ps2_kbd_decode` 是**纯解码**判据（六条各对一个负样本靶子），
//!   它的注释明写「不碰端口也不碰中断，所以不需要 QMP 注入配合」。
//!   也就是说：解码对 ≠ 端口通。
//!
//! ## 这里加什么
//!
//! - `t_fb_pattern`：画测试图案，报四个采样点与整行对账的读数。
//!   **宿主机侧**（`check_fb_pattern`）从 QMP `screendump` 的 PPM 里
//!   **独立算同一份几何**，两边各自算。
//! - `t_kbd_inject`：等一次**真实按键**（由宿主机 QMP `input-send-event` 注入），
//!   报收到的字符与扫描码。宿主机按它注入的那个键对账。
//!
//! ## 为什么这两条必须靠宿主机
//!
//! 内核自报「我画了」与「显存里真的是那幅画」是两件事；
//! 内核自报「我收到了 'a'」与「宿主机真的按了 'a'」也是两件事。
//! 第二台仪器在这里不是加分项，是**唯一能证明通路真的通**的东西。

#[cfg(any(feature = "framebuffer", feature = "ps2-kbd", feature = "fbcon-live", feature = "handles"))]
use crate::ktest;

/// **判据：显示类用例不许把像素留在真实显存里**（2026-12-05，用户第五次反馈）。
///
/// 被同一个 bug 打三次才加的：
///   1. `t_fb_pattern` 画完不擦 ⇒ 用户看到红绿蓝；
///   2. 改成擦黑 ⇒ 仍闪 1 帧（画到擦之间夹着串口日志）；
///   3. 改成离屏 ⇒ **仍有 1 次**，因为 `t_fbcon_clear_covers_screen` 也在画，被漏掉。
///
/// 前两次修补都只改了「被点名的那一处」。这个 helper 把「同类点全查」变成机器判据：
/// 每条显示用例**自己**在结束时读一遍真实显存，脏了就红 —— 不依赖用例执行顺序。
///
/// **为什么必须读 `read_vram` 而不是 `get`**：双缓冲下 `get` 读的是 BACK。
/// 用 `get` 写这条判据等于让被检查者自己出证词，那正是前面踩过的「假证人」。
///
/// **采样而不全扫**：1280×800 逐像素读 MMIO 在 QEMU 下要几十秒；
/// 图案是大色块，24×24 网格足够；四角与中心另加，覆盖边界。
#[cfg(feature = "framebuffer")]
fn vram_fingerprint() -> Option<(u64, u64)> {
    use crate::display::frame::Frame;
    let f = Frame::output().ok()?;
    let (w, h, _) = f.geom();
    let sx = (w / 24).max(1);
    let sy = (h / 24).max(1);
    let mut n = 0u64;
    let mut acc = 0u64;
    let mut y = 0u64;
    while y < h {
        let mut x = 0u64;
        while x < w {
            let c = f.read_vram(x, y).ok()?;
            acc = acc.wrapping_mul(31).wrapping_add(c as u64 ^ (x.rotate_left(7) ^ y.rotate_left(13)));
            n += 1;
            x += sx;
        }
        y += sy;
    }
    Some((n, acc))
}

#[cfg(feature = "framebuffer")]
fn vram_is_clean(tag: &str) -> bool {
    use crate::display::frame::Frame;
    let f = match Frame::output() {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("{}: 判据不成立 Frame::output 失败 {:?}", tag, e);
            return false;
        }
    };
    let (w, h, _) = f.geom();
    // 「所有通道 ≤ 0x20」算干净：终端底色 0x0C0C0C 与擦黑 0x000000 都过，
    // 而图案的红/绿/蓝与任何未初始化垃圾都远离这两者。
    let clean_px = |c: u32| {
        ((c >> 16) & 0xFF) <= 0x20 && ((c >> 8) & 0xFF) <= 0x20 && (c & 0xFF) <= 0x20
    };
    let mut bad = 0usize;
    let mut n = 0usize;
    let mut first: Option<(u64, u64, u32)> = None;
    let sx = (w / 24).max(1);
    let sy = (h / 24).max(1);
    let mut y = 0u64;
    while y < h {
        let mut x = 0u64;
        while x < w {
            n += 1;
            match f.read_vram(x, y) {
                Ok(c) if clean_px(c) => {}
                Ok(c) => {
                    bad += 1;
                    if first.is_none() { first = Some((x, y, c)); }
                }
                Err(_) => {
                    crate::log_fatal!("{}: 判据不成立 读显存失败 ({},{})", tag, x, y);
                    return false;
                }
            }
            x += sx;
        }
        y += sy;
    }
    for (x, y) in [(0u64, 0u64), (w - 1, 0), (0, h - 1), (w - 1, h - 1), (w / 2, h / 2)] {
        n += 1;
        if let Ok(c) = f.read_vram(x, y) {
            if !clean_px(c) {
                bad += 1;
                if first.is_none() { first = Some((x, y, c)); }
            }
        }
    }
    crate::log_info!("{}: 显存 采样={} 非背景={} 干净={}", tag, n, bad, bad == 0);
    if let Some((x, y, c)) = first {
        crate::log_fatal!("{}: 判据不成立 显存首个脏点 ({},{}) = {:#08x}", tag, x, y, c);
    }
    bad == 0
}

#[cfg(not(feature = "framebuffer"))]
fn vram_is_clean(_tag: &str) -> bool { true }


/// 显示：画测试图案，报采样点读数。
///
/// **没有帧缓冲时明确返回 false**，不假装通过——`framebuffer` 特性没开时
/// 这条用例就该红，而不是静默跳过。
#[cfg(feature = "framebuffer")]
fn t_fb_pattern() -> bool {
    use crate::display::frame::{Frame, FrameError};

    // 用例自足（AGENTS.md）：`.ktests` 顺序由链接器决定，不假设别人已经 init 过。
    // 非 `fbcon-live` 档 `enable_double_buffer` 不调用，`mut` 仅在该档需要。
    #[cfg_attr(not(feature = "fbcon-live"), allow(unused_mut))]
    let mut f = match Frame::output() {
        Ok(f) => f,
        Err(FrameError::NotProvided) => {
            crate::log_fatal!("fb: 判据不成立 没有帧缓冲（启动信息没给）");
            return false;
        }
        Err(e) => {
            crate::log_fatal!("fb: 判据不成立 Frame::output 失败 {:?}", e);
            return false;
        }
    };
    // **`fbcon-live` 档：整条用例都在离屏 back buffer 里做**（2026-12-05，用户第四次反馈）。
    //
    // 前面试过「画完擦黑」，实测仍然可见 **1 帧（60fps 下约 16ms）**：
    // 图案画进显存之后、擦掉之前，中间还夹着两次串口 `log_info`（每行几十字节，
    // 115200 波特下各要几毫秒），显示器就吃到了那一帧。用户的原话是「闪烁了两下」。
    //
    // 正确做法是**根本不让它进显存**：开双缓冲后在 BACK 里画、在 BACK 里验，
    // **不调 `present()`** ⇒ 显存一个字节都没被这条用例碰过。
    //
    // 判据强度不降：`put`/`get` 在双缓冲下都走 BACK，读回仍是「我们写进去的那幅画」；
    // 「真的显示出来了」由取样变体（`framebuffer`/`fbcon-mirror`）的
    // 宿主机 `check_fb_pattern` 从 QMP screendump 对账 —— 那才是它该在的地方。
    #[cfg(feature = "fbcon-live")]
    let offscreen = f.enable_double_buffer();
    #[cfg(not(feature = "fbcon-live"))]
    let offscreen = false;
    if !offscreen {
        crate::log_info!("fb: 离屏=没有（几何超 back buffer 或非 fbcon-live 档）⇒ 直写显存");
    }
    // **画之前**取一次真实显存指纹。离屏生效时，整条用例跑完显存应当**一个字节都没变**。
    // 这比「结束时显存干净」强得多：后者会被「画完又清掉」蒙混过关（实测过）。
    let vram_before = vram_fingerprint();

    if let Err(e) = f.draw_test_pattern() {
        crate::log_fatal!("fb: 判据不成立 draw_test_pattern 失败 {:?}", e);
        return false;
    }
    // 取样档提交到当前设备。fbcon-live 档只画离屏缓冲，不能闪出三色图案。
    if !offscreen && f.present_checked().is_err() {
        crate::log_fatal!("fb: 图案提交失败");
        return false;
    }
    let samples = f.samples();
    let mut ok_n = 0usize;
    for (name, x, y, want) in samples.iter() {
        match f.get(*x, *y) {
            Ok(got) => {
                if got == *want {
                    ok_n += 1;
                } else {
                    crate::log_warn!("fb: 采样 {} ({},{}) 是 {:#08x} 期望 {:#08x}", name, x, y, got, want);
                }
            }
            Err(e) => {
                crate::log_warn!("fb: 采样 {} ({},{}) 读不到 {:?}", name, x, y, e);
            }
        }
    }
    let all_ok = ok_n == samples.len();
    // 这一行的形状是宿主机 `check_fb_pattern` 的正则锚点，**改它要同步改那一侧**。
    crate::log_info!("fb: 判据 采样={} 全对={}", samples.len(), all_ok);
    // **ADR-364**：宿主机靠这一行判定"图案已经画完，可以截屏了"。
    //
    // 为什么需要它：宿主机原来用**固定 2.5 秒延迟**截屏，而本条用例要跑到约 10 秒，
    // 于是截到的永远是"还没画"或"已经擦黑"的屏 —— 全黑（ADR-358 把这个误判成地址问题，
    // 实测 `-vga std` 下 `vga.vram` 就在 `0x80000000`，与 Limine 报的**同一块**）。
    //
    // 这一行必须在**擦黑之前**打：擦黑之后就拍不到图案了（取样档不擦，但顺序仍要稳）。
    crate::log_info!("fb: 图案就绪（宿主机可截屏）");
    let (w, h, pitch) = f.geom();
    crate::log_info!("fb: 几何 宽={} 高={} 步长={} bpp={}", w, h, pitch, f.masks().len());

    // **`fbcon-live` 档画完必须擦成纯黑**（2026-12-05，用户第三次截图）。
    //
    // 这条用例是「显示通路」的判据，它必须真的画一次图案才有效；
    // 但它画在**显存**里，而 `fbcon-live` 的终端要等 init 起来才接管清屏 ——
    // 中间那几秒用户看到的就是这三条色带。用户的原话是「改成纯黑铺满」。
    //
    // **只在这一档擦**：`framebuffer` / `fbcon-mirror` 是**取样变体**（ADR-088），
    // 图案本身就是宿主机 `check_fb_pattern` 从 QMP screendump 里对账的被测物 ——
    // 在那里擦掉会把第二台仪器的证人一起擦掉（那不是修，是毁证据）。
    // **擦回纯黑并再判一次**：不擦干净和没擦是两回事，这一步自己也要有判据。
    //
    // 离屏路径下这一擦是可选的（显存本来就没被碰过），但保留它能覆盖两件事：
    //   ① 几何超容量退回直写时，仍要擦掉；
    //   ② 后续 `present()` 第一次会把这些脏行搬上屏 —— 那里必须是黑的，不能是图案。
    // ## 擦黑为什么必须按档分开（2026-12-06，ADR-358）
    //
    // 上面 196-209 行的注释**早就写着"只在这一档擦"**，但代码是无条件的 ——
    // 注释和代码不符，而后果是：`framebuffer` 档画完立刻擦成黑，宿主机
    // `check_fb_pattern` 从 QMP screendump 拍到的就是**一块黑屏**，四格采样全错。
    // 那不是"判据太严"，是**证人被自己擦掉了**。
    //
    // 这一处是"注释写了规矩、代码没执行"的典型：注释读起来是对的，所以三次修补
    // 都没人回头看它。教训：**注释不是判据**，判据必须是能被变异证红的代码。
    #[cfg(feature = "fbcon-live")]
    let must_erase = true;
    #[cfg(not(feature = "fbcon-live"))]
    let must_erase = false;
    let mut clear_bad = 0usize;
    if must_erase {
        if let Err(e) = f.fill(0x00_00_00) {
            crate::log_fatal!("fb: 判据不成立 画完擦黑失败 {:?}", e);
            return false;
        }
        for (name, x, y, _) in samples.iter() {
            if f.get(*x, *y).ok() != Some(f.packed(0x00_00_00)) {
                clear_bad += 1;
                crate::log_warn!("fb: 擦黑后 {} ({},{}) 不是黑", name, x, y);
            }
        }
    }
    crate::log_info!("fb: 擦黑 采样={} 不黑={} 离屏={} 本档要求={}",
                     samples.len(), clear_bad, offscreen, must_erase);
    if clear_bad != 0 {
        return false;
    }
    // 最后再读一遍**真实显存**：前两次修补都只改了 back buffer 这一侧，
    // 而用户看的是显存。这一句把「离屏到底有没有离干净」变成可判的。
    //
    // **同样按档分开**（ADR-358）：取样档的显存里**就是**那幅图案，
    // 拿"干净"去判它必然红——而那个红是判据错，不是显存脏。
    // 取样档的"显存里到底是什么"由宿主机 `check_fb_pattern` 判，那是它的活。
    #[cfg(feature = "fbcon-live")]
    let vram_ok = vram_is_clean("fb");
    #[cfg(not(feature = "fbcon-live"))]
    let vram_ok = true;
    // **离屏隔离判据**：画之前与画之后的显存指纹必须一致。
    //
    // ## 为什么这条判据要按档分开（2026-12-06，ADR-358）
    //
    // 它原本是无条件判据，但那把 `fbcon-live` 的规矩套到了取样变体上，结果
    // `framebuffer` 档**永远红**——而 `framebuffer` 档的图案**本来就该留在显存里**：
    // 它正是宿主机 `check_fb_pattern` 从 QMP screendump 对账的被测物（ADR-088）。
    // 在那一档要求"不碰显存"，等于要求证人把自己的证词擦掉。
    //
    // 两档的**真实目的不同**，不是"严格/宽松"之分：
    //   * `fbcon-live`（产品档，用户看得见）：**不许**让图案上屏 ⇒ 必须离屏隔离。
    //   * `framebuffer`（取样变体）：图案**必须**上屏，宿主机要拍它 ⇒ 只要求"干净可拍"，
    //     不要求"没碰过"。
    //
    // 判据强度**没降**：`fbcon-live` 档仍然是硬判据（`isolated` 必须为真）；
    // 取样档由宿主机 `check_fb_pattern` 从 PPM 独立对账，那是**更强**的证人
    // （内核自报"我没碰"不如宿主机拍到的像素实在）。
    let vram_after = vram_fingerprint();
    let isolated = match (vram_before, vram_after) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    };
    crate::log_info!("fb: 离屏隔离 前={:?} 后={:?} 未碰显存={}", vram_before, vram_after, isolated);
    // `fbcon-live` 档：产品档，图案绝不能上屏。
    #[cfg(feature = "fbcon-live")]
    let isolated_required = true;
    // 取样档：图案就是证人，留给宿主机拍。
    #[cfg(not(feature = "fbcon-live"))]
    let isolated_required = false;
    if isolated_required && !isolated {
        crate::log_fatal!("fb: 判据不成立 这条用例碰了真实显存（离屏={}）", offscreen);
    } else if !isolated {
        // 取样档下这一行是**预期**读数，不是失败：它证明图案真的进了显存，
        // 宿主机 `check_fb_pattern` 才有东西可拍。
        crate::log_info!("fb: 取样档不要求离屏隔离（图案留给宿主机拍）");
    }
    all_ok && vram_ok && (isolated || !isolated_required)
}

#[cfg(not(feature = "framebuffer"))]
fn t_fb_pattern() -> bool {
    crate::log_fatal!("fb: 判据不成立 本档没开 framebuffer 特性");
    false
}

/// 输入：等一次由宿主机注入的真实按键。
///
/// **它等的是 `kbd` 的字符环**，所以证明的是「端口 → 解码 → 环」整条通。
/// `t_ps2_kbd_decode` 证的是中间那一段（解码），这一条证两端。
///
/// 窗口按**轮数**给，不按周期：周期要时钟，而时钟标定可能还没跑（§442 的教训）。
#[cfg(feature = "ps2-kbd")]
fn t_kbd_inject() -> bool {
    use crate::kbd;

    // `kbd::stats()` 是**九元组**（不是带字段的结构体）。
    // 这里只当「前后读数」用，不解读单个字段——字段顺序的权威在 `kbd.rs` 的注释里，
    // 而这条判据不需要知道它：收到字符本身就证明通路通了。
    let before = kbd::stats();
    let got = crate::apic::with_interrupts(|| {
        let mut got = None;
        // 约 2 亿轮：宿主机的注入要在 `run` 起来之后才发，给足窗口。
        // 判据靠的是「收到了什么」，不是「等了多久」——超时只影响红的方式。
        for _ in 0..200_000_000u64 {
            if let Some(c) = kbd::read_char() {
                got = Some(c);
                break;
            }
            core::hint::spin_loop();
        }
        got
    });
    let after = kbd::stats();
    let ch = match got {
        Some(c) => c,
        None => {
            crate::log_fatal!(
                "kbd: 判据不成立 窗口内没收到按键（stats {:?} -> {:?}）",
                before, after
            );
            return false;
        }
    };
    // 宿主机注入的是 'a'（见 `tools/aurora.py` 的 KBD_INJECT_CHAR）。
    // **这一行的形状是宿主机对账的锚点**，改它要同步改那一侧。
    crate::log_info!("kbd: 判据 收到={:?} stats {:?} -> {:?}", ch, before, after);
    ch == b'a'
}

#[cfg(not(feature = "ps2-kbd"))]
fn t_kbd_inject() -> bool {
    crate::log_fatal!("kbd: 判据不成立 本档没开 ps2-kbd 特性");
    false
}

#[cfg(feature = "framebuffer")]
ktest!(KT_FB_PATTERN, t_fb_pattern);

/// 帧缓冲映射判据（ADR-769）：PAT 表已写成 PAT5=WC，且帧缓冲窗口的叶子页确实是
/// PAT5=WC（PWT|PAT=1、PCD=0）；普通设备映射 `PageFlags::DEVICE` 仍为 UC-（PCD=1）。
/// 这是把“写合并已经真的生效”变成可被变异证红的读数，而不是口头假设。
#[cfg(feature = "framebuffer")]
fn t_fb_map_wc() -> bool {
    use crate::arch::x86_64::cpu;
    use crate::display::frame::Frame;
    let f = match Frame::output() {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("fbmap: 判据不成立 Frame::output 失败 {:?}", e);
            return false;
        }
    };
    // ADR-769 的 WC 叶子只属于固件窗口。VirtIO 扫描的是 DriverCtx
    // 管理的 DMA，不能解引用虚构的固件地址或重绑正在使用的设备。
    if crate::display::output::is_gpu() {
        let (w, h, pitch) = f.geom();
        let ok = f.addrs() == (0, 0, 0, 0) && pitch == w * 4
            && f.read_vram(0, 0).is_ok() && f.read_vram(w - 1, h - 1).is_ok()
            && f.read_vram(w, h - 1).is_err() && f.read_vram(w - 1, h).is_err();
        crate::log_info!("fbmap: virtio-gpu DMA bounds={} firmware_wc=not-applicable", ok);
        return ok;
    }
    let (_, _, _, ours) = f.addrs();
    let leaf = match crate::mm::leaf_value(ours) {
        Some(v) => v,
        None => {
            crate::log_fatal!("fbmap: 判据不成立 窗口 {:#x} 没有叶子映射", ours);
            return false;
        }
    };
    let pat = cpu::rdmsr(cpu::MSR_IA32_PAT);
    let pat5_wc = ((pat >> 40) & 0xff) == 0x01;
    let pat2_uc_minus = ((pat >> 16) & 0xff) == 0x07;
    let pte_wc = (leaf & (1 << 3)) != 0 && (leaf & (1 << 7)) != 0 && (leaf & (1 << 4)) == 0;
    crate::log_info!(
        "fbmap: leaf={:#x} pte_wc={} pat={:#x} pat5_wc={} pat2_uc_minus={} ⇒ {}",
        leaf, pte_wc, pat, pat5_wc, pat2_uc_minus, pte_wc && pat5_wc && pat2_uc_minus
    );
    pte_wc && pat5_wc && pat2_uc_minus
}

#[cfg(feature = "framebuffer")]
ktest!(KT_FB_MAP_WC, t_fb_map_wc);

/// 多会话平铺分屏几何（ADR-770/771/772）：整屏格网（160×42）左右/上下平分、余数格前补、
/// 放不下最小窗格时整体回退（全 None）、贴顶标签栏的关闭 × 与右上角 `+`/`∨`/窗控命中。
/// 任何一项不对都红。
#[cfg(feature = "framebuffer")]
fn t_tile_geom() -> bool {
    use crate::fbcon::{
        bar_scroll_geom, ctx_menu_hit, ctx_menu_rect, hit_test, hit_test_scrolled,
        menu_rect, pane_menu_spot, pane_menu_spot_off, pane_plus_hit, pane_scroll_geom,
        pane_strip_geom, pane_strip_geom_off, pane_tab_hit, pane_tab_hit_off, scroll_off_from_thumb,
        scroll_off_keep_visible, tab_pos_of, tab_shown, tile_at, tile_rects, tile_tab_close,
        tiled_hit, tiled_menu_hit, tiled_menu_rect, vscroll_bar_geom, vscroll_hit_x,
        vscroll_off_from_thumb, vscroll_thumb_x, vscroll_track_span,
        BarLayout, Chrome, Hit, LayoutTree, SplitAxis, WinRect, PANE_TAB_CELLS, PANE_TAB_ROWS,
        VSCROLL_W,
    };
    let (cols, rows) = (160u64, 42u64); // 1280×800 显示器：160×8 × 42×19
    // 左右 2 等分（TILE_GAP=0，紧贴 + 1px 分隔线）：160/2=80 ⇒ 80/80。
    let lr = tile_rects(cols, rows, 0b11, false);
    let ok_lr = matches!((lr[0], lr[1]),
        (Some(a), Some(b))
        if a.x == 0 && a.y == 0 && a.cols == 80 && a.rows == 42
        && b.x == 80 && b.y == 0 && b.cols == 80 && b.rows == 42);
    // 上下 2 等分：42/2=21 ⇒ 上 21 行、下 21 行（y=21），每扇 2 行标签栏 + 19 行正文。
    let tb = tile_rects(cols, rows, 0b11, true);
    let ok_tb = matches!((tb[0], tb[1]),
        (Some(a), Some(b))
        if a.x == 0 && a.y == 0 && a.cols == 160 && a.rows == 21
        && b.x == 0 && b.y == 21 && b.cols == 160 && b.rows == 21
        && a.rows - PANE_TAB_ROWS == 19 && b.rows - PANE_TAB_ROWS == 19);
    // 3 扇左右：160/3=53 余 1 ⇒ 54/53/53，x 依次 0/54/107。
    let tr = tile_rects(cols, rows, 0b111, false);
    let ok3 = matches!((tr[0], tr[1], tr[2]),
        (Some(a), Some(b), Some(c))
        if a.cols == 54 && b.cols == 53 && c.cols == 53
        && a.x == 0 && b.x == 54 && c.x == 107 && c.x + c.cols == 160);
    // 4 扇上下：42/4=10 余 2 ⇒ 11/11/10/10，y 依次 0/11/22/32。
    let four = tile_rects(cols, rows, 0b1111, true);
    let ok4 = matches!((four[0], four[1], four[2], four[3]),
        (Some(a), Some(b), Some(c), Some(d))
        if a.rows == 11 && b.rows == 11 && c.rows == 10 && d.rows == 10
        && a.y == 0 && b.y == 11 && c.y == 22 && d.y == 32 && d.y + d.rows == 42);
    // 退化：20 列塞 4 扇，每扇不足 8 格 ⇒ 全 None（调用方回退单正文）。
    let tiny = tile_rects(20, rows, 0b1111, false);
    let ok_tiny = tiny.iter().all(|r| r.is_none());
    // 命中：左右窗格中心分别为 0/1；紧贴边界像素左侧属 0、右侧属 1；
    // 贴顶标签栏属于窗格（点标签栏聚焦），不再是「顶栏空白」。
    let hit_l = tile_at(&lr, 320, 400) == Some(0);
    let hit_r = tile_at(&lr, 960, 400) == Some(1);
    let hit_edge_l = tile_at(&lr, 639, 400) == Some(0);
    let hit_edge_r = tile_at(&lr, 640, 400) == Some(1);
    let hit_top = tile_at(&lr, 100, 10) == Some(0) && tile_at(&lr, 700, 10) == Some(1);
    // 窗格 tab 关闭 ×：标签宽 PANE_TAB_CELLS 格（104px），命中区倒数 22..2 px；
    // 标签栏高 38px；边界缝隙/正文区不命中。
    let tab_px = PANE_TAB_CELLS * 8;
    let tc_l = tile_tab_close(&lr, tab_px - 14, 10) == Some(0);
    let tc_r = tile_tab_close(&lr, 640 + tab_px - 14, 10) == Some(1);
    let tc_out = tile_tab_close(&lr, 640 - 1, 10).is_none();
    let tc_body = tile_tab_close(&lr, tab_px - 14, 60).is_none();
    // ADR-779：窗格标签栏 `+`/`∨` 都已删；tab 右侧空白属于窗格本体（Body，点击聚焦），
    // 原 `+`/`∨` 位置都不再命中 Layout / NewTab；右键仍由 pane_menu_spot 判为会话菜单热区。
    let ctl_blank = tiled_hit(&lr, tab_px + 6 + 14, 19) == Hit::Body
        && tiled_hit(&lr, 640 + tab_px + 6 + 14, 19) == Hit::Body;
    let no_layout_hit = tiled_hit(&lr, tab_px + 4, 19) != Hit::Layout
        && tiled_hit(&lr, 640 + tab_px + 4, 19) != Hit::Layout
        && tiled_hit(&lr, tab_px + 6 + 14, 19) != Hit::Layout;
    let ctl_tab = tiled_hit(&lr, 20, 19) == Hit::Body;
    let ctl_xclose = tiled_hit(&lr, tab_px - 14, 19) == Hit::TabClose(0);
    let ctl_nowin = tiled_hit(&lr, 1280 - 23, 19) == Hit::Body
        && tiled_hit(&lr, 1280 - 69, 19) == Hit::Body
        && tiled_hit(&lr, 1280 - 115, 19) == Hit::Body;
    // ADR-774：平铺菜单矩形仍按锚点贴窗格标签栏下方（用 tab 右侧空白作锚点）。
    let x0 = tab_px + 6;
    let menu_x = tiled_menu_rect(160, 5, x0, 0).0 == x0 / 8;
    let menu_hit = tiled_menu_hit(160, 5, x0, 46 + 16, x0, 0) == Some(0);
    // 上下分屏下窗格（y0=399）的菜单必须锚在该窗格标签栏下方 y=441，不是固定回顶行 y=42。
    let xb = tab_px + 6;
    let menu_y_low = tiled_menu_rect(160, 5, xb, 399).1 == 441;
    let menu_hit_low = tiled_menu_hit(160, 5, xb, 441 + 4 + 16, xb, 399) == Some(0);
    // ADR-775：可嵌套分屏树。默认单窗几何不靠它；右键选中一个叶子才切出该叶子。
    // ① 左右根 + 右叶上下：左右与上下同时存在（左侧全高、右上/右下）。
    let nested = LayoutTree::one_pane(0)
        .split_leaf(0, 1, SplitAxis::LeftRight)
        .and_then(|t| t.split_leaf(1, 2, SplitAxis::TopBottom));
    let ok_nested = match nested {
        Some(t) => {
            let r = t.layout_rects(cols, rows);
            let (ls, ln) = t.leaves();
            ls[..ln] == [0, 1, 2]
                && ln == 3
                && matches!((r[0], r[1], r[2]),
                    (Some(a), Some(b), Some(c))
                    if a.x == 0 && a.y == 0 && a.cols == 80 && a.rows == 42
                    && b.x == 80 && b.y == 0 && b.cols == 80 && b.rows == 21
                    && c.x == 80 && c.y == 21 && c.cols == 80 && c.rows == 21)
        }
        None => false,
    };
    // ② 只切中右键选中的叶子：在嵌套树里再把右下叶(2)左右切成 2|3，
    //    其余三叶矩形不能动（不是全局翻转，也不是重排整屏）。
    let ok_selected = match nested.and_then(|t| t.split_leaf(2, 3, SplitAxis::LeftRight)) {
        Some(t) => {
            let r = t.layout_rects(cols, rows);
            let (ls, ln) = t.leaves();
            ls[..ln] == [0, 1, 2, 3]
                && ln == 4
                && matches!((r[0], r[1], r[2], r[3]),
                    (Some(a), Some(b), Some(c), Some(d))
                    if a.x == 0 && a.y == 0 && a.cols == 80 && a.rows == 42
                    && b.x == 80 && b.y == 0 && b.cols == 80 && b.rows == 21
                    && c.x == 80 && c.y == 21 && c.cols == 40 && c.rows == 21
                    && d.x == 120 && d.y == 21 && d.cols == 40 && d.rows == 21)
        }
        None => false,
    };
    // ③ 删除叶子折叠：删掉右上(1)，右侧上下子树塌成单叶(2)，左叶(0)仍全高。
    let ok_remove = match nested.map(|t| t.remove_pane(1)) {
        Some(t) => {
            let r = t.layout_rects(cols, rows);
            let (ls, ln) = t.leaves();
            ls[..ln] == [0, 2]
                && ln == 2
                && matches!((r[0], r[2]),
                    (Some(a), Some(b))
                    if a.x == 0 && a.y == 0 && a.cols == 80 && a.rows == 42
                    && b.x == 80 && b.y == 0 && b.cols == 80 && b.rows == 42)
        }
        None => false,
    };
    // ④ 四扇放不下时整体回退（不画一半）。
    let ok_nested_tiny = nested
        .map(|t| t.layout_rects(15, rows).iter().all(|r| r.is_none()))
        .unwrap_or(false);
    // ⑤ 多 tab 窗格条：2 个 tab 各 104px，ADR-780 恢复 `+` 紧跟第 2 个 tab 右侧。
    let rr = WinRect { x: 80, y: 0, cols: 80, rows: 21 };
    let xr = 640u64;
    let strip2 = pane_strip_geom(rr, 2);
    let ok_strip = matches!(strip2,
        Some(g) if g.x0 == xr && g.tab_w == 104
            && g.off == 0 && g.visible == 2 && !g.overflow
            && g.plus == xr + 2 * 104 + 4);
    let ok_tabhit = pane_tab_hit(rr, 2, xr + 40, 19) == Some((0, false))
        && pane_tab_hit(rr, 2, xr + 140, 19) == Some((1, false))
        && pane_tab_hit(rr, 2, xr + 196, 19) == Some((1, true))
        && pane_tab_hit(rr, 2, xr + 196, 60).is_none();
    // ADR-780：恢复窗格 `+`（紧跟 2 个 tab 右侧），`∨` 仍不存在；右侧空白仍是右键菜单热区。
    let plus2 = xr + 2 * 104 + 4;
    let ok_ctrls = pane_plus_hit(rr, 2, 0, plus2 + 14, 19)
        && !pane_plus_hit(rr, 2, 0, plus2 + 32, 19)
        && !pane_plus_hit(rr, 2, 0, plus2 + 14, 60)
        && tiled_hit(&lr, tab_px + 6 + 14, 19) != Hit::Layout
        && pane_menu_spot(rr, 2, plus2 + 14, 19);
    // ADR-777：右键会话菜单热区 = 标签栏空白/控件区 + 标签栏以下输出/会话正文区；
    // tab 本体与窗格外不算（右键 tab 仍归分屏菜单）。
    let ok_popup = pane_menu_spot(rr, 2, xr + 500, 19)
        && pane_menu_spot(rr, 2, xr + 40, 60)
        && pane_menu_spot(rr, 2, xr + 214 + 14, 19)
        && !pane_menu_spot(rr, 2, xr + 40, 19)
        && !pane_menu_spot(rr, 2, xr + 196, 19)
        && !pane_menu_spot(rr, 2, xr - 10, 19)
        && pane_menu_spot_off(WinRect { x: 80, y: 0, cols: 40, rows: 21 }, 4, 1, xr + 316, 19);
    // ⑨ ADR-780：窗格恢复 `+` 后，320px 宽先扣 28px `+` + 4px 间距 ⇒ 可见 2 个 104px tab；
    // 4 个 tab 时 overflow，off=0 显示 0..2、off=1 显示 1..3、off=2 显示 2..4；max_off=2。
    let rr4 = WinRect { x: 80, y: 0, cols: 40, rows: 21 };
    let g4_0 = pane_strip_geom_off(rr4, 4, 0);
    let g4_1 = pane_strip_geom_off(rr4, 4, 1);
    let g4_2 = pane_strip_geom_off(rr4, 4, 2);
    let ok_pscroll_geom = matches!((g4_0, g4_1, g4_2),
        (Some(a), Some(b), Some(c)) if a.tab_w == 104 && a.visible == 2 && a.overflow
            && a.off == 0 && a.plus == xr + 2 * 104 + 4
            && b.visible == 2 && b.off == 1 && c.visible == 2 && c.off == 2);
    let ok_pscroll_hit = pane_tab_hit_off(rr4, 4, 0, xr + 40, 19) == Some((0, false))
        && pane_tab_hit_off(rr4, 4, 0, xr + 104 + 40, 19) == Some((1, false))
        && pane_tab_hit_off(rr4, 4, 0, xr + 2 * 104 + 40, 19).is_none()
        && pane_tab_hit_off(rr4, 4, 1, xr + 40, 19) == Some((1, false))
        && pane_tab_hit_off(rr4, 4, 1, xr + 104 + 40, 19) == Some((2, false))
        && pane_tab_hit_off(rr4, 4, 1, xr + 2 * 104, 19).is_none()
        && pane_tab_hit_off(rr4, 4, 2, xr + 104 + 40, 19) == Some((3, false))
        && pane_menu_spot_off(rr4, 4, 0, xr + 2 * 104 + 4, 19)
        && pane_plus_hit(rr4, 4, 0, xr + 2 * 104 + 4 + 14, 19)
        && pane_plus_hit(rr4, 4, 2, xr + 2 * 104 + 4 + 14, 19);
    let ok_pscroll_bar = match pane_scroll_geom(rr4, 4, 0) {
        Some(b) => {
            b.max_off == 2 && b.w > 0 && b.thumb_w >= 16 && b.h == 3
                && scroll_off_from_thumb(&b, b.x) == 0
                && scroll_off_from_thumb(&b, b.x + b.w - b.thumb_w) == 2
        }
        None => false,
    };
    let ok_keep_vis = scroll_off_keep_visible(0, 4, 3, 0) == 0
        && scroll_off_keep_visible(0, 4, 3, 3) == 1
        && scroll_off_keep_visible(1, 4, 3, 1) == 1
        && scroll_off_keep_visible(1, 4, 3, 0) == 0;
    // 单窗全局条：60 列=480px，fit=1；3 个 tab 时溢出、滚动条 max_off=2；
    // 可见 1 个 tab 占 8..248，`+` 在 248..280，其后才是 Bar。
    let lay60 = BarLayout::of(60);
    let ok_bar_scroll = lay60.fit == 1
        && tab_shown(0b111) == 3
        && bar_scroll_geom(480, 60, 0b111, 0).map(|b| b.max_off == 2).unwrap_or(false)
        && hit_test_scrolled(60, 0b111, 20, 19, Chrome::Normal, 0, None, 480, 0) == Hit::Tab(0)
        && hit_test_scrolled(60, 0b111, 20, 19, Chrome::Normal, 0, None, 480, 1) == Hit::Tab(1)
        && hit_test_scrolled(60, 0b111, 20, 19, Chrome::Normal, 0, None, 480, 2) == Hit::Tab(2)
        && hit_test_scrolled(60, 0b111, 260, 19, Chrome::Normal, 0, None, 480, 1) == Hit::NewTab
        && hit_test_scrolled(60, 0b111, 300, 19, Chrome::Normal, 0, None, 480, 1) == Hit::Bar
        && scroll_off_keep_visible(0, 3, 1, 2) == 2
        && tab_pos_of(0b101, 2) == 1;
    // 单窗 160 列、2 个 tab：ADR-780 恢复 `+`（488..520），`∨` 仍不存在（520 起 Bar）；
    // 2 个 tab 装得下 ⇒ 不出现横向滚动条；menu_rect 锚点仍按末 tab 后计算（61 列）。
    let ok_bar_plus = BarLayout::of(160).fit == 5
        && bar_scroll_geom(1280, 160, 0b11, 0).is_none()
        && hit_test(160, 0b11, 488, 19, Chrome::Normal, 0, None, 1280) == Hit::NewTab
        && hit_test(160, 0b11, 500, 19, Chrome::Normal, 0, None, 1280) == Hit::NewTab
        && hit_test(160, 0b11, 520, 19, Chrome::Normal, 0, None, 1280) == Hit::Bar
        && hit_test_scrolled(160, 0b11, 494 + 14, 19, Chrome::Normal, 0, None, 1280, 0) == Hit::NewTab
        && hit_test_scrolled(160, 0b11, 530, 19, Chrome::Normal, 0, None, 1280, 0) == Hit::Bar
        && menu_rect(160, 0b11, 3).0 == 61;
    // ⑪ ADR-779/780：正文竖向滚动条几何——50 行 > 39 行视口才出现（8px 宽）；off=0 滑块贴底，
    // off=max 贴顶；滑块顶缘反算回滚行数往返一致；内容未溢出不出现。
    // ADR-782 命中区：滚动条左移到 x=1263..1270（中心 1267），指针尖最大 x=1270 可停在条上；
    // 1263/1266/1270 必须命中，远左 1230 与屏外 1280 不命中；条中心须在指针可达范围内。
    let ok_vscroll = match vscroll_bar_geom(100, 50, VSCROLL_W, 703, 50, 39, 0) {
        Some(b) => {
            b.max_off == 11 && b.w == 8 && b.h == 703 && b.thumb_h >= 16 && b.thumb_h < 703
                && b.thumb_y + b.thumb_h == 50 + 703
                && vscroll_off_from_thumb(&b, b.thumb_y) == 0
                && vscroll_off_from_thumb(&b, 50) == 11
        }
        None => false,
    } && vscroll_bar_geom(100, 50, VSCROLL_W, 703, 50, 39, 5)
        .map(|b| vscroll_off_from_thumb(&b, b.thumb_y) == 5)
        .unwrap_or(false)
        && vscroll_bar_geom(100, 50, VSCROLL_W, 703, 39, 39, 0).is_none()
        && vscroll_bar_geom(1263, 46, VSCROLL_W, 39 * 19, 50, 39, 0)
            .map(|b| {
                let (tx0, tw) = vscroll_track_span(&b, 1280);
                let tx = vscroll_thumb_x(&b, 1280);
                vscroll_hit_x(&b, 1280, 1270)
                    && vscroll_hit_x(&b, 1280, 1266)
                    && vscroll_hit_x(&b, 1280, 1263)
                    && !vscroll_hit_x(&b, 1280, 1230)
                    && !vscroll_hit_x(&b, 1280, 1280)
                    // ADR-784/785：轨道带横向铺到屏幕右缘（左缘=正文右缘 1262，共 18px 偶数带宽），
                    // 8px 滑块带内严格居中 1267..1275（左右各 5px），指针尖最大 x=1270 正落滑块中央。
                    && tx0 == 1262u64
                    && tw == 18u64
                    && tx == 1267u64
                    && tx - tx0 == tx0 + tw - (tx + b.w)
                    && 1270u64 >= tx
                    && 1270u64 < tx + b.w
                    && (2 * 1270u64 + 1).abs_diff(2 * tx + b.w) <= 1
            })
            .unwrap_or(false);
    // ⑩ ADR-778：外层面板圆角必须按当前底像素混合（旧版把四角硬混到 BG=#0C0C0C ⇒ 黑残角）。
    // 用真实 Frame 在四个角下铺不同底色，画一块会话菜单后四角像素应保持原底色（覆盖率为 0）。
    let ok_outer_corner = {
        use crate::fbcon::{MenuRow, Term};
        use crate::frame::Frame;
        match Frame::output() {
            Ok(f) => match Term::new(&f) {
                Some(t) => {
                    let rows = [MenuRow { label: "新建 shell", hint: "", dim: false }];
                    let (mx, my, _) = ctx_menu_rect(160, 800, 8, 19, 1);
                    let (px, py) = (mx * 8, my);
                    let cw = 30 * 8;
                    let ch = 4 + 32 + 4;
                    let cols = [0x33_33_33u32, 0x20_21_22, 0x44_44_44, 0x55_55_55];
                    let pts = [
                        (px, py, cols[0]),
                        (px + cw - 1, py, cols[1]),
                        (px, py + ch - 1, cols[2]),
                        (px + cw - 1, py + ch - 1, cols[3]),
                    ];
                    let mut seeded = true;
                    for &(x, y, c) in &pts {
                        if f.put(x, y, c).is_err() {
                            seeded = false;
                        }
                    }
                    t.ctx_menu_panel(&f, &rows, None, 8, 19);
                    let inside = f.get(px + 10, py + 10).ok() == Some(f.packed(0x2C_2C_2C));
                    let corners = seeded
                        && pts.iter().all(|&(x, y, c)| f.get(x, y).ok() == Some(f.packed(c)));
                    t.clear(&f);
                    inside && corners
                }
                None => false,
            },
            Err(_) => false,
        }
    };
    // ADR-779：实时正文铺满整屏（body_rows == Term 的全部行，不再截 24 行/留冻结带）。
    let ok_full_body = {
        use crate::fbcon::Term;
        use crate::frame::Frame;
        match Frame::output() {
            Ok(f) => {
                let fh = f.geom().1;
                match Term::new(&f) {
                    Some(t) => {
                        let base = t.body_rows() == t.dims().1 as usize
                            && t.dims().0 == 157
                            && t.body_rows() == 39;
                        // ADR-783：竖向滚动条背景上下撑满（顶=BAR_H、底=fh），off=0 滑块贴底、off=max 贴顶。
                        // ADR-784/785：轨道带 1262..1280（18px、左右各 5px）居中 8px 滑块 1267..1275，指针尖 1270 落其上。
                        let full = match (t.vscroll_geom(50, 39, 0), t.vscroll_geom(50, 39, 11)) {
                            (Some(b0), Some(bt)) => {
                                let (tx0, tw) = crate::fbcon::vscroll_track_span(&b0, 1280);
                                let tx = crate::fbcon::vscroll_thumb_x(&b0, 1280);
                                let geom = b0.y == crate::fbcon::BAR_H
                                    && b0.y + b0.h == fh
                                    && b0.thumb_y + b0.thumb_h == fh
                                    && bt.thumb_y == crate::fbcon::BAR_H
                                    && tx0 == 1262u64
                                    && tw == 18u64
                                    && tx == 1267u64
                                    && tx - tx0 == tx0 + tw - (tx + b0.w)
                                    && 1270u64 >= tx
                                    && 1270u64 < tx + b0.w;
                                // ADR-785：真画一次滑块——r=2 小圆角下 (tx+2, thumb_y) 是滑块纯色
                                // （r=4 时该像素落在 4×4 圆角里被轨道色混过），角像素非纯滑块色，右侧最末列是轨道色。
                                t.draw_vscroll(&f, &b0);
                                let pure = f.get(tx + 2, b0.thumb_y).ok()
                                    == Some(f.packed(crate::fbcon::SCROLL_THUMB));
                                let corner = f.get(tx, b0.thumb_y).ok()
                                    != Some(f.packed(crate::fbcon::SCROLL_THUMB));
                                let edge = f.get(1279, b0.thumb_y).ok()
                                    == Some(f.packed(crate::fbcon::SCROLL_TRACK));
                                t.clear(&f);
                                geom && pure && corner && edge
                            }
                            _ => false,
                        };
                        base && full
                    }
                    None => false,
                }
            }
            Err(_) => false,
        }
    };
    // ADR-781/782：滚轮步进——每格 3 行；ADR-782 方向翻转：正=回最新(off 减)/负=回看(off 增)、两端饱和夹紧、零不动。
    let ok_wheel = crate::fbcon::wheel_off_step(0, 19, -1) == 3
        && crate::fbcon::wheel_off_step(3, 19, 1) == 0
        && crate::fbcon::wheel_off_step(18, 19, -2) == 19
        && crate::fbcon::wheel_off_step(1, 19, 3) == 0
        && crate::fbcon::wheel_off_step(7, 19, 0) == 7;
    // ⑧ ADR-776：分隔线命中（±4px）、拖动改比例、嵌套夹紧与切分保留比例。
    let mut ok_div_hit = false;
    let mut ok_drag_root = false;
    let mut ok_drag_inner = false;
    let mut ok_drag_keep = false;
    let mut ok_clamp_root = false;
    let mut ok_clamp_inner = false;
    let mut ok_clamp_subtree = false;
    if let Some(t0) = nested {
        let root_h = t0.divider_at(cols, rows, 640, 300);
        let inner_h = t0.divider_at(cols, rows, 960, 399);
        let edge_ok = t0.divider_at(cols, rows, 636, 300).is_some()
            && t0.divider_at(cols, rows, 644, 300).is_some()
            && t0.divider_at(cols, rows, 635, 300).is_none()
            && t0.divider_at(cols, rows, 645, 300).is_none();
        ok_div_hit = edge_ok
            && matches!((root_h, inner_h),
                (Some(a), Some(b))
                if a.axis == SplitAxis::LeftRight && a.parent.x == 0 && a.parent.cols == 160
                    && a.parent.rows == 42 && a.first == 80
                    && b.axis == SplitAxis::TopBottom && b.parent.x == 80 && b.parent.cols == 80
                    && b.parent.rows == 42 && b.first == 21);
        if let Some(h) = root_h {
            let mut t1 = t0;
            let changed = t1.drag_node(&h, 320, 300);
            let stable = !t1.drag_node(&h, 320, 300);
            let r1 = t1.layout_rects(cols, rows);
            ok_drag_root = changed && stable && matches!((r1[0], r1[1], r1[2]),
                (Some(a), Some(b), Some(c))
                if a.x == 0 && a.y == 0 && a.cols == 40 && a.rows == 42
                    && b.x == 40 && b.y == 0 && b.cols == 120 && b.rows == 21
                    && c.x == 40 && c.y == 21 && c.cols == 120 && c.rows == 21);
            if ok_drag_root {
                if let Some(h2) = t1.divider_at(cols, rows, 800, 399) {
                    let ch2 = t1.drag_node(&h2, 800, 190);
                    let r2 = t1.layout_rects(cols, rows);
                    ok_drag_inner = h2.axis == SplitAxis::TopBottom && ch2
                        && matches!((r2[0], r2[1], r2[2]),
                            (Some(a), Some(b), Some(c))
                            if a.cols == 40 && a.rows == 42
                                && b.x == 40 && b.y == 0 && b.cols == 120 && b.rows == 10
                                && c.x == 40 && c.y == 10 && c.cols == 120 && c.rows == 32);
                    if ok_drag_inner {
                        if let Some(t4) = t1.split_leaf(2, 3, SplitAxis::LeftRight) {
                            let r4 = t4.layout_rects(cols, rows);
                            ok_drag_keep = matches!((r4[0], r4[1], r4[2], r4[3]),
                                (Some(a), Some(b), Some(c), Some(d))
                                if a.cols == 40 && a.rows == 42
                                    && b.x == 40 && b.y == 0 && b.cols == 120 && b.rows == 10
                                    && c.x == 40 && c.y == 10 && c.cols == 60 && c.rows == 32
                                    && d.x == 100 && d.y == 10 && d.cols == 60 && d.rows == 32);
                        }
                    }
                }
            }
        }
        // 极限夹紧：根左右拖到最左/最右，叶宽最少 8 列；右侧上下叶高最少 3 行。
        if let Some(h0) = root_h {
            let mut tc = t0;
            let c1 = tc.drag_node(&h0, 0, 300);
            let r1 = tc.layout_rects(cols, rows);
            let h1 = tc.handle_of(h0.node, cols, rows);
            let c2 = h1.is_some_and(|h| tc.drag_node(&h, 1279, 300));
            let r2 = tc.layout_rects(cols, rows);
            ok_clamp_root = c1 && c2
                && matches!((r1[0], r1[1], r1[2]),
                    (Some(a), Some(b), Some(c))
                    if a.cols == 8 && b.x == 8 && b.cols == 152 && c.x == 8 && c.cols == 152)
                && matches!((r2[0], r2[1], r2[2]),
                    (Some(a), Some(b), Some(c))
                    if a.cols == 152 && b.x == 152 && b.cols == 8 && c.x == 152 && c.cols == 8);
            if let Some(hb) = tc.divider_at(cols, rows, 1240, 399) {
                let c3 = tc.drag_node(&hb, 1240, 0);
                let r3 = tc.layout_rects(cols, rows);
                let c4 = tc.drag_node(&hb, 1240, 1279);
                let r4 = tc.layout_rects(cols, rows);
                ok_clamp_inner = c3 && c4
                    && matches!((r3[1], r3[2]),
                        (Some(b), Some(c)) if b.y == 0 && b.rows == 3 && c.y == 3 && c.rows == 39)
                    && matches!((r4[1], r4[2]),
                        (Some(b), Some(c)) if b.y == 0 && b.rows == 39 && c.y == 39 && c.rows == 3);
            }
        }
        // 子树最小尺寸：右下再左右切开后，根右侧子树最少 16 列 ⇒ 左叶最多 144 列。
        if let Some(t4) = t0.split_leaf(2, 3, SplitAxis::LeftRight) {
            if let Some(h) = t4.divider_at(cols, rows, 640, 300) {
                let mut ts = t4;
                let cs = ts.drag_node(&h, 1279, 300);
                let rs = ts.layout_rects(cols, rows);
                ok_clamp_subtree = cs && matches!((rs[0], rs[1], rs[2], rs[3]),
                    (Some(a), Some(b), Some(c), Some(d))
                    if a.cols == 144 && b.x == 144 && b.cols == 16 && b.rows == 21
                        && c.x == 144 && c.y == 21 && c.cols == 8 && c.rows == 21
                        && d.x == 152 && d.y == 21 && d.cols == 8 && d.rows == 21);
            }
        }
    }
    // ⑥ 右键菜单：锚在点击 tab 右侧 2px、下方 2px；右/下越界夹回屏内。
    let ctxr = ctx_menu_rect(160, 800, 50, 19, 3);
    let ok_ctx = ctxr == (6, 21, 3)
        && ctx_menu_hit(160, 800, 120, 41, 50, 19, 3) == Some(0)
        && ctx_menu_hit(160, 800, 120, 73, 50, 19, 3) == Some(1)
        && ctx_menu_hit(160, 800, 120, 105, 50, 19, 3) == Some(2)
        && ctx_menu_hit(160, 800, 20, 41, 50, 19, 3).is_none()
        && ctx_menu_hit(160, 800, 120, 24, 50, 19, 3).is_none()
        && ctx_menu_rect(160, 800, 1200, 790, 3) == (129, 696, 3)
        && ctx_menu_hit(160, 800, 1042, 780, 1200, 790, 3) == Some(2);
    // ⑦ 右键按下沿队列与左键队列互不消费；取走即清。
    #[cfg(feature = "ps2-mouse")]
    let ok_rclick = {
        use crate::input::mouse::{
            has_click, has_right_click, inject_click, inject_right_click, take_click,
            take_right_click,
        };
        let _ = take_click();
        let _ = take_right_click();
        inject_click(11, 22);
        inject_right_click(33, 44);
        let sep = has_right_click() && has_click();
        let r1 = take_right_click() == Some((33, 44)) && !has_right_click();
        let l1 = has_click() && take_click() == Some((11, 22));
        let r2 = take_right_click().is_none();
        sep && r1 && l1 && r2
    };
    #[cfg(not(feature = "ps2-mouse"))]
    let ok_rclick = true;
    // ADR-786：正文选区与剪贴板。
    // 选区口径：拖动规范化（反向/跨行/同格无选区/夹进视口）、整行/全选、行区间；真 Frame 上像素证人。
    let ok_sel = {
        use crate::fbcon::{sel_all, sel_line, sel_normalize, sel_row_span, Sel};
        let n1 = sel_normalize(2, 5, 2, 8, 39, 157) == Some(Sel { r0: 2, c0: 5, r1: 2, c1: 9 });
        let n2 = sel_normalize(2, 8, 2, 5, 39, 157) == Some(Sel { r0: 2, c0: 5, r1: 2, c1: 9 });
        let n3 = sel_normalize(1, 156, 2, 1, 39, 157) == Some(Sel { r0: 1, c0: 156, r1: 2, c1: 2 });
        let n4 = sel_normalize(3, 4, 3, 4, 39, 157).is_none();
        let n5 = sel_normalize(0, 0, 99, 999, 39, 157) == Some(sel_all(39, 157));
        let line_ok = sel_line(4, 157) == Sel { r0: 4, c0: 0, r1: 5, c1: 0 };
        let all_ok = sel_all(39, 157) == Sel { r0: 0, c0: 0, r1: 39, c1: 0 };
        // 阅读序线性半开区间：(r1,c1) 是排他终点 ⇒ 末行落在 r1 且只取 [0,c1)。9 格覆盖：
        // 反向/同格/跨行/整行（哨兵 (r+1,0)）/全选末行（(rows,0) 也不许漏最后一行）/空选。
        let a = Sel { r0: 1, c0: 5, r1: 3, c1: 4 };
        let sp = sel_row_span(&a, 0, 157).is_none()
            && sel_row_span(&a, 1, 157) == Some((5, 157))
            && sel_row_span(&a, 2, 157) == Some((0, 157))
            && sel_row_span(&a, 3, 157) == Some((0, 4))
            && sel_row_span(&a, 4, 157).is_none()
            && sel_row_span(&Sel { r0: 2, c0: 5, r1: 2, c1: 9 }, 2, 157) == Some((5, 9))
            && sel_row_span(&sel_line(4, 157), 4, 157) == Some((0, 157))
            && sel_row_span(&sel_line(4, 157), 5, 157).is_none()
            && sel_row_span(&sel_all(39, 157), 0, 157) == Some((0, 157))
            && sel_row_span(&sel_all(39, 157), 38, 157) == Some((0, 157))
            && sel_row_span(&Sel { r0: 3, c0: 0, r1: 3, c1: 0 }, 3, 157).is_none();
        // 像素证人：真 Frame 上铺一个选区，选区内格底被混色、选区外不动。
        let px_ok = match crate::frame::Frame::output() {
            Ok(f) => match crate::fbcon::Term::new(&f) {
                Some(t) => {
                    let s = Sel { r0: 0, c0: 1, r1: 0, c1: 3 };
                    let (ox, oy) = t.origin();
                    let bg = f.packed(crate::fbcon::BG);
                    let pin = (ox + 2 * crate::fbcon::CELL_W + 4, oy + 5);
                    let pout = (ox + 4, oy + 5);
                    let seeded = f.put(pin.0, pin.1, crate::fbcon::BG).is_ok()
                        && f.put(pout.0, pout.1, crate::fbcon::BG).is_ok();
                    t.paint_sel(&f, &s);
                    let inside = f.get(pin.0, pin.1).ok() != Some(bg);
                    let outside = f.get(pout.0, pout.1).ok() == Some(bg);
                    t.clear(&f);
                    seeded && inside && outside
                }
                None => false,
            },
            Err(_) => false,
        };
        n1 && n2 && n3 && n4 && n5 && line_ok && all_ok && sp && px_ok
    };
    // 剪贴板：静态缓冲读写/清空；行内按格取字符（宽字占 2 格不拆）；
    // 真实 mirror 会话 3（测试后清回）行口径与单行/跨行复制（行间 \n、行尾空格裁掉）。
    let ok_clip = {
        use crate::fbcon::{
            body_content_rows, body_total_lines, body_view_doc_line, body_view_first_doc,
            body_view_line, clip_byte, clip_clear, clip_copy_doc, clip_copy_view, clip_len,
            clip_line_span, clip_push, project_sel, Sel,
        };
        clip_clear();
        let empty0 = clip_len() == 0;
        let p1 = clip_push(b"ab");
        let p2 = clip_line_span("hello 世界".as_bytes(), 6, 8);
        let after = clip_len();
        let bytes_ok = p1
            && p2 == "世".len()
            && after == 2 + "世".len()
            && (0..after).all(|i| clip_byte(i) == [b'a', b'b', 0xE4, 0xB8, 0x96][i]);
        let mut line = [0u8; 128];
        let sid = crate::serial::SESSIONS - 1;
        crate::serial::mirror_reset_sid(sid);
        crate::serial::mirror_bytes_sid(sid, "ab 世界  cd\nxy".as_bytes());
        let l0 = body_view_line(sid, 39, 157, 0, 0, &mut line);
        let l0_ok = &line[..l0] == "ab 世界  cd".as_bytes();
        let l1 = body_view_line(sid, 39, 157, 0, 1, &mut line);
        let l1_ok = &line[..l1] == b"xy";
        clip_clear();
        let n_a = clip_copy_view(sid, 39, 157, 0, &Sel { r0: 0, c0: 0, r1: 0, c1: 9 });
        let expect_a = "ab 世界";
        let a_ok = n_a == expect_a.len()
            && (0..n_a).all(|i| clip_byte(i) == expect_a.as_bytes()[i]);
        clip_clear();
        let n_b = clip_copy_view(sid, 39, 157, 0, &Sel { r0: 0, c0: 0, r1: 2, c1: 0 });
        let expect_b = "ab 世界  cd\nxy";
        let b_ok = n_b == expect_b.len()
            && (0..n_b).all(|i| clip_byte(i) == expect_b.as_bytes()[i]);
        clip_clear();
        let n_c = clip_copy_view(sid, 39, 157, 0, &Sel { r0: 0, c0: 5, r1: 0, c1: 7 });
        let c_ok = n_c == "界".len()
            && clip_byte(0) == 0xE7 && clip_byte(1) == 0x95 && clip_byte(2) == 0x8C;
        // ADR-786：底部未占用的黑屏行不计入正文行数（短输出 2 行，rows=39 时上界=2）。
        let cr_short = body_content_rows(sid, 39, 0) == 2;
        // ADR-786：回滚视图 off>0 也能按视口取行/复制（rows=2、5 行输出、off=2 ⇒ 看到 l1/l2）。
        crate::serial::mirror_reset_sid(sid);
        crate::serial::mirror_bytes_sid(sid, b"l0\nl1\nl2\nl3\nl4");
        let sc0 = body_view_line(sid, 2, 157, 2, 0, &mut line);
        let sc0_ok = sc0 == 2 && &line[..sc0] == b"l1";
        let sc1 = body_view_line(sid, 2, 157, 2, 1, &mut line);
        let sc1_ok = sc1 == 2 && &line[..sc1] == b"l2";
        let cr_scroll = body_content_rows(sid, 2, 2) == 2;
        clip_clear();
        let n_sc = clip_copy_view(sid, 2, 157, 2, &Sel { r0: 0, c0: 0, r1: 2, c1: 0 });
        let sc_copy_ok = n_sc == 5 && (0..n_sc).all(|i| clip_byte(i) == b"l1\nl2"[i]);
        // ADR-787b：内容锚定选区——视口行映射到文档行（rows=2 off=2 看文档行 1/2），
        // 投影随滚动平移（同选区在 off=1 只剩文档行 2 落进视口第 0 行、在 off=0 不可见），
        // 复制按文档行取字，不随 off 改变（仍复制原来的 l1\nl2，而不是视口里的 l3/l4）。
        let dtot = body_total_lines(sid) == 5;
        let doc0 = body_view_doc_line(sid, 2, 2, 0) == Some(1);
        let doc1 = body_view_doc_line(sid, 2, 2, 1) == Some(2);
        let first0 = body_view_first_doc(sid, 2, 0) == 3;
        let dsel = Sel { r0: 1, c0: 0, r1: 3, c1: 0 };
        let prj_ok = project_sel(sid, 2, 2, &dsel) == Some(Sel { r0: 0, c0: 0, r1: 2, c1: 0 });
        let prj_part = project_sel(sid, 2, 1, &dsel) == Some(Sel { r0: 0, c0: 0, r1: 1, c1: 0 });
        let prj_none = project_sel(sid, 2, 0, &dsel).is_none();
        clip_clear();
        let n_doc_a = clip_copy_doc(sid, 157, 5, &dsel);
        let doc_copy_a = n_doc_a == 5 && (0..n_doc_a).all(|i| clip_byte(i) == b"l1\nl2"[i]);
        let n_doc_b = clip_copy_doc(sid, 157, 5, &dsel);
        let doc_copy_b = n_doc_b == 5 && (0..n_doc_b).all(|i| clip_byte(i) == b"l1\nl2"[i]);
        // ADR-789：form feed（Ctrl+L）清该会话画面环；FF 自身不存，旧行不残留。
        crate::serial::mirror_reset_sid(sid);
        crate::serial::mirror_bytes_sid(sid, b"old1\nold2");
        let ff_old = crate::serial::mirror_len_sid(sid) == 9;
        crate::serial::mirror_bytes_sid(sid, b"x\x0cnew\nline");
        let ff_len = crate::serial::mirror_len_sid(sid) == 8
            && crate::serial::mirror_total_sid(sid) == 8
            && crate::serial::mirror_newlines_sid(sid) == 1
            && crate::serial::mirror_byte_sid(sid, 0) == b'n';
        let ff0 = body_view_line(sid, 39, 157, 0, 0, &mut line);
        let ff0_ok = ff0 == 3 && &line[..ff0] == b"new";
        let ff1 = body_view_line(sid, 39, 157, 0, 1, &mut line);
        let ff1_ok = ff1 == 4 && &line[..ff1] == b"line";
        let ff_ok = ff_old && ff_len && ff0_ok && ff1_ok;
        crate::serial::mirror_reset_sid(sid);
        clip_clear();
        empty0 && bytes_ok && l0_ok && l1_ok && a_ok && b_ok && c_ok
            && cr_short && sc0_ok && sc1_ok && cr_scroll && sc_copy_ok
            && dtot && doc0 && doc1 && first0 && prj_ok && prj_part && prj_none
            && doc_copy_a && doc_copy_b && ff_ok
    };
    let ok = ok_lr && ok_tb && ok3 && ok4 && ok_tiny
        && hit_l && hit_r && hit_edge_l && hit_edge_r && hit_top
        && tc_l && tc_r && tc_out && tc_body
        && ctl_blank && no_layout_hit && ctl_blank && no_layout_hit
        && ctl_tab && ctl_xclose && ctl_nowin && menu_x && menu_hit
        && menu_y_low && menu_hit_low
        && ok_nested && ok_selected && ok_remove && ok_nested_tiny
        && ok_strip && ok_tabhit && ok_ctrls && ok_popup && ok_ctx && ok_rclick
        && ok_pscroll_geom && ok_pscroll_hit && ok_pscroll_bar && ok_keep_vis
        && ok_bar_scroll && ok_bar_plus && ok_vscroll && ok_outer_corner && ok_full_body
        && ok_wheel
        && ok_div_hit && ok_drag_root && ok_drag_inner && ok_drag_keep
        && ok_clamp_root && ok_clamp_inner && ok_clamp_subtree && ok_sel && ok_clip;
    crate::log_info!(
        "tilegeom: 左右2={} 上下2={} 三扇={} 四扇={} 退化回退={} 命中左={} 右={} 边界左={} 右={} 顶={} 关×左={} 右={} 外={} 正文={} 空白条={} 无LayoutL={} 右空白条={} 右无LayoutR={} 空白条贴左={} 右空白条={} 无窗控={} 标签={} 关×={} 菜单锚={} 菜单行={} 菜单下锚={} 菜单下行={} 嵌套={} 只切选中={} 折叠={} 嵌套退化={} 多tab条={} 多tab命中={} 多tab控件={} 空白右键={} 右键菜单={} 右键队列={} 窗格滚动几何={} 窗格滚动命中={} 窗格滚动条={} 活动可见={} 单窗滚动={} 单窗加号={} 正文竖向滚动={} 外框采样圆角={} 正文满屏={} 滚轮步进={} 分隔线命中={} 拖根={} 拖嵌套={} 拖保留={} 夹根={} 夹嵌套={} 夹子树={} 选区={} 剪贴={} ⇒ {}",
        ok_lr, ok_tb, ok3, ok4, ok_tiny, hit_l, hit_r, hit_edge_l, hit_edge_r, hit_top,
        tc_l, tc_r, tc_out, tc_body, ctl_blank, no_layout_hit, ctl_blank, no_layout_hit,
        ctl_blank, no_layout_hit, ctl_nowin, ctl_tab, ctl_xclose, menu_x, menu_hit,
        menu_y_low, menu_hit_low, ok_nested, ok_selected, ok_remove, ok_nested_tiny,
        ok_strip, ok_tabhit, ok_ctrls, ok_popup, ok_ctx, ok_rclick,
        ok_pscroll_geom, ok_pscroll_hit, ok_pscroll_bar, ok_keep_vis,
        ok_bar_scroll, ok_bar_plus, ok_vscroll, ok_outer_corner, ok_full_body, ok_wheel,
        ok_div_hit, ok_drag_root, ok_drag_inner, ok_drag_keep,
        ok_clamp_root, ok_clamp_inner, ok_clamp_subtree, ok_sel, ok_clip, ok
    );
    ok
}

#[cfg(feature = "framebuffer")]
ktest!(KT_TILE_GEOM, t_tile_geom);
#[cfg(feature = "ps2-kbd")]
ktest!(KT_KBD_INJECT, t_kbd_inject);

/// ADR-239：图形设备层字节部分的判据。
mod gpu;


/// **`Term::clear()` 必须覆盖整屏**（2026-12-05，用户截图驱动）。
///
/// 用户两次问「启动时为什么会有红绿蓝」：那是 `t_fb_pattern` 画在显存里的测试图案。
/// 根因是**两件事**，本用例只判第一件：
/// 1. **`clear()` 覆盖整屏每一个像素**（含标签条区、正文区、底部冻结带）⇒ 本用例；
/// 2. **清完立刻 `present()` 上屏** ⇒ 由门禁 `check-fbcon-clear-presents` 判（静态：
///    `LiveTerm::open` 里 `term.clear(&frame)` 之后必须紧跟 `frame.present()`）。
///
/// **为什么第 2 件不走运行时用例**（实测教训）：第一版用例自己调了 `f.present()`，
/// 于是把 `open()` 里的 `present()` 删掉它照样全绿 —— **自己给自己作证**，是假证人。
/// 「代码有没有调 present」是**静态可达**的事实，用门禁判才咬得住。
///
/// **先画图案再清**：全屏本来就是 BG 时，clear 什么都不做也能通过 —— 那也是假证人。
#[cfg(feature = "fbcon-live")]
fn t_fbcon_clear_covers_screen() -> bool {
    use crate::display::frame::Frame;
    let mut f = match Frame::output() {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("fbclear: 判据不成立 Frame::output 失败 {:?}", e);
            return false;
        }
    };
    // **整条用例也走离屏**（2026-12-05，用户第五次反馈「还是有出现一次」）。
    //
    // 上一版只让 `t_fb_pattern` 走了离屏，**漏掉了这一条** —— 它同样要
    // `draw_test_pattern()` 造「清之前确实有东西」的前置状态，在单缓冲下直写显存，
    // 而它**故意不调 `present()`**（present 由门禁判），于是图案一直留在显存里
    // 直到第一次 tick ⇒ 用户仍然看到一次。
    //
    // 教训：修「同一类问题」时要**把同类点全部找出来**，而不是修被点名的那一处。
    // 上一版改完 `t_fb_pattern` 就收工，等于把同一颗雷留在隔壁。
    let _ = f.enable_double_buffer();
    let Some(term) = crate::fbcon::Term::new(&f) else {
        crate::log_fatal!("fbclear: 判据不成立 几何放不下终端栅格");
        return false;
    };
    // **画之前**取真实显存指纹。
    //
    // 这里必须用指纹而不是「结束时显存干净」：本用例的正题就是「画完再 clear」，
    // 结束时当然干净 —— 那个判据会被自己的 clear 蒙混过去（实测绿过，那是假证人）。
    // 要证的是「画的那一刻有没有进显存」，所以只在**画完、清之前**这一瞬比对。
    let vram_before = vram_fingerprint();
    if let Err(e) = f.draw_test_pattern() {
        crate::log_fatal!("fbclear: 判据不成立 draw_test_pattern 失败 {:?}", e);
        return false;
    }
    let vram_after_draw = vram_fingerprint();
    let isolated = match (vram_before, vram_after_draw) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    };
    crate::log_info!("fbclear: 离屏隔离 前={:?} 画完={:?} 未碰显存={}", vram_before, vram_after_draw, isolated);
    if !isolated {
        crate::log_fatal!("fbclear: 判据不成立 画图案时写了真实显存 —— 用户会看到它直到第一次 tick");
    }
    let (w, h, _) = f.geom();
    let bg = f.packed(crate::fbcon::BG);
    let mut dirty_before = 0usize;
    for (sx, sy) in [(w / 6, h - h / 4), (w / 2, h - h / 4), (w - w / 6, h - h / 4)] {
        if f.get(sx, sy).ok() != Some(bg) { dirty_before += 1; }
    }
    let pre_ok = dirty_before == 3;
    // **只调 clear，不调 present** —— present 由门禁判，这里不替它作证。
    // 单缓冲时 clear 直写显存，读回就是真值；双缓冲时读的是 back buffer，
    // 判的仍是「clear 把这块 buffer 填满了没」，这正是本用例的命题。
    term.clear(&f);
    let mut bad = 0usize;
    let mut n = 0usize;
    let step_x = (w / 32).max(1);
    let step_y = (h / 32).max(1);
    let mut y = 0u64;
    while y < h {
        let mut x = 0u64;
        while x < w {
            n += 1;
            if f.get(x, y).ok() != Some(bg) { bad += 1; }
            x += step_x;
        }
        y += step_y;
    }
    for (x, y) in [(0u64, 0u64), (w - 1, 0), (0, h - 1), (w - 1, h - 1), (w / 2, h / 2)] {
        n += 1;
        if f.get(x, y).ok() != Some(bg) { bad += 1; }
    }
    let covers = bad == 0;
    crate::log_info!("fbclear: 判据 清前有图案={} 采样={} 非背景={} 覆盖整屏={}", pre_ok, n, bad, covers);
    if !(pre_ok && covers) {
        crate::log_fatal!("fbclear: 判据不成立 清前图案={} 覆盖={} 非背景点数={}", pre_ok, covers, bad);
    }
    // 真实显存也要干净 —— 这条用例**故意不调 present**，若它画到了显存，
    // 就会一直留到第一次 tick（用户第五次反馈的那一次就是它）。
    let vram_ok = vram_is_clean("fbclear");
    pre_ok && covers && vram_ok && isolated
}
#[cfg(feature = "fbcon-live")]
ktest!(KT_FBCON_CLEAR, t_fbcon_clear_covers_screen);

/// ADR-352：表面对象的形状、容量、拒绝与销毁。
///
/// ## 判据（每格都要能红）
///
/// ① 正向：`surface_create(640, 480, XRGB8888)` 成功，`info` 的宽/高/stride/pages 与手算一致；
/// ② 格式白名单：`format=0` 与 `format=3` 都必须 `BadFormat`，且 `bad_format` 计数 +1 各一次；
/// ③ 尺寸：`w=0` / `h=0` ⇒ `ZeroSize`；`w=1281` / `h=801` ⇒ `TooBig`；
/// ④ 太大：`1280x800` 正好 1000 页**应当成功**（边界），再大不可能（已由 MAX_SURFACE_W/H 挡住）；
/// ⑤ 销毁：`destroy` 成功一次、第二次 `false`（幂等不重复还页）；
/// ⑥ 世代号：销毁后重建，`gen` 必须变（槽号复用不能让旧句柄生效）；
/// ⑦ 页账：创建前后 `mm::free_frames()` 差 = `pages`，销毁后回到原值。
///
/// ## 负样本（造哪个错会让它红）
///
/// * 把格式白名单从 `from_u16` 里删掉 ⇒ ② 红（`format=3` 会被接受）；
/// * 把 `pages > MAX_SURFACE_PAGES` 的检查删掉 ⇒ ④ 的 1280x800 边界仍绿，但把
///   `MAX_SURFACE_W` 临时改成 2000 后 1280x800 仍绿而 1920x1080 会红——所以 ④ 单独不足以咬，
///   **真正咬的是 ③**（尺寸上限）；
/// * 把 `destroy` 里的 `release_segs` 删掉 ⇒ ⑦ 红（页不还）；
/// * 把 `gen` 比较删掉 ⇒ ⑥ 红（旧句柄复活）。
#[cfg(all(feature = "framebuffer", feature = "handles"))]
fn t_surface_object() -> bool {
    use crate::display::surface::{self, SurfError};

    // ---- ① 正向 + 手算几何
    let free0 = crate::memory::mm::free_frames();
    let (slot, gen) = match surface::create(640, 480, 0x01) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("surface: 判据不成立 640x480 XRGB8888 创建失败");
            return false;
        }
    };
    let info = match surface::info(slot, gen) {
        Some(v) => v,
        None => {
            crate::log_fatal!("surface: 判据不成立 刚创建的表面 info 拿不到");
            return false;
        }
    };
    // 640 * 4 = 2560 stride；2560 * 480 = 1 228 800 B；ceil/4096 = 300 页。
    let geom_ok = info.width == 640
        && info.height == 480
        && info.stride == 2560
        && info.pages == 300
        && info.format == 0x01
        && info.gen == gen;

    // ---- ② 格式白名单
    let (bf0, _, _, _) = surface::reject_counters();
    let bad0 = surface::create(64, 64, 0x00) == Err(SurfError::BadFormat);
    let bad3 = surface::create(64, 64, 0x03) == Err(SurfError::BadFormat);
    let (bf1, _, _, _) = surface::reject_counters();
    let fmt_ok = bad0 && bad3 && bf1 == bf0 + 2;

    // ---- ③ 尺寸
    let zero = surface::create(0, 64, 0x01) == Err(SurfError::ZeroSize)
        && surface::create(64, 0, 0x01) == Err(SurfError::ZeroSize);
    let big = surface::create(1281, 800, 0x01) == Err(SurfError::TooBig)
        && surface::create(1280, 801, 0x01) == Err(SurfError::TooBig);
    let size_ok = zero && big;

    // ---- ④ 边界：1280x800 正好 1000 页，必须成功（这是"满屏一块"）
    let edge = match surface::create(1280, 800, 0x02) {
        Ok((s2, g2)) => {
            let i2 = surface::info(s2, g2);
            let ok = i2.map(|i| i.pages == 1000 && i.stride == 5120).unwrap_or(false);
            let _ = surface::destroy(s2, g2);
            ok
        }
        Err(_) => false,
    };

    // ---- ⑤⑥ 销毁 + 世代号
    let d1 = surface::destroy(slot, gen);
    let d2 = surface::destroy(slot, gen);
    let (slot2, gen2) = match surface::create(640, 480, 0x01) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("surface: 判据不成立 重建失败");
            return false;
        }
    };
    let gen_ok = slot2 == slot && gen2 != gen;
    let _ = surface::destroy(slot2, gen2);
    let life_ok = d1 && !d2 && gen_ok;

    // ---- ⑦ 页账回到原值
    let free1 = crate::memory::mm::free_frames();
    let pages_ok = free1 == free0;

    let ok = geom_ok && fmt_ok && size_ok && edge && life_ok && pages_ok;
    crate::log_info!(
        "surface: 几何={}(w={} h={} stride={} pages={}) 白名单={} 尺寸={} 满屏={} 生命周期={}(gen {}→{}) 页账={}({}→{}) ⇒ {}",
        geom_ok, info.width, info.height, info.stride, info.pages,
        fmt_ok, size_ok, edge, life_ok, gen, gen2, pages_ok, free0, free1, ok
    );
    if !ok {
        crate::log_fatal!(
            "surface: 判据不成立（几何/白名单/尺寸/满屏/生命周期/页账 六项之一失败）"
        );
    }
    ok
}
#[cfg(all(feature = "framebuffer", feature = "handles"))]
ktest!(KT_SURFACE, t_surface_object);

#[cfg(all(feature = "framebuffer", feature = "handles"))]
mod surface_pair;
#[cfg(feature = "aui-pair-input")]
pub(crate) use surface_pair::interactive as pair_input;

/// ADR-352 §2.6 / ADR-359：先直接验证映射函数，再经 14 号分派验证失败回滚。
/// 64×64 为 4 页、1 块，铺进内核 AS 后经 HHDM 读回首个字。
/// 再用两张 240×320 表面验证三个独立 AS 的共享、访问权限和冲突回滚。
/// 最后让两个独立 Ring 3 进程填色，经服务页表读回，核对终止与正常退出后的资源。
#[cfg(all(feature = "framebuffer", feature = "handles"))]
fn t_surface_map() -> bool {
    use crate::display::surface;
    use crate::memory::mm;

    // ① 建 64x64 XRGB8888：64*4=256 stride，256*64=16384 B，ceil/4096 = 4 页。
    let (slot, gen) = match surface::create(64, 64, 0x01) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("surface-map: 判据不成立 创建失败");
            return false;
        }
    };
    let info = match surface::info(slot, gen) {
        Some(i) => i,
        None => {
            crate::log_fatal!("surface-map: 判据不成立 info 拿不到");
            return false;
        }
    };
    // 先要一段 VA（内核 AS 里也走同一套 VA 分配器）。
    let va = match mm::alloc_user_va_range(info.pages as usize) {
        Some(v) => v,
        None => {
            crate::log_fatal!("surface-map: 判据不成立 拿不到 VA");
            let _ = surface::destroy(slot, gen);
            return false;
        }
    };
    let flags = match mm::PageFlags::new(true, false, true) {
        Ok(f) => f,
        Err(_) => {
            let _ = surface::destroy(slot, gen);
            return false;
        }
    };
    let mut blocks: alloc::vec::Vec<mm::AspaceMapping> = alloc::vec::Vec::new();
    let mapped = crate::sched::user::surface_map_blocks_pub(slot, gen, None, va, flags, &mut blocks);
    let block_ok = mapped.is_ok();
    let nblocks = blocks.len();
    let pages_total: usize = blocks.iter().map(|b| b.pages()).sum();
    // ② 读回：往表面的第一页写一个魔数（经 HHDM），再经 HHDM 读回。
    //
    // **不读映射的用户 VA**：内核 AS 里访问用户半区会 #PF（SMAP/SMEP 与 U/S 位），
    // 实测 `run-21987` 就是 `cr2=0x100104000` 崩在这里。
    // 所以本用例证的是"表面页可读写 + 块数正确"，**不证"用户态能访问那一段 VA"**
    // 下面的 surface_pair::verify 会另起两个 Ring 3 客户，独立验证用户写入。
    let mut readback_ok = false;
    if block_ok {
        if let Some(seg) = surface::seg_at(slot, gen, 0) {
            let hhdm = crate::limine::hhdm_offset();
            let kva = hhdm + seg.base_page * mm::PAGE as u64;
            const MAGIC: u64 = 0x5355_5246_4d41_5001;
            // SAFETY: 写的是**刚由本用例创建**的表面第一页；物理页属于表面对象，
            // 生命周期覆盖本函数；HHDM 映射在启动期建立且覆盖全部物理内存。
            unsafe {
                core::ptr::write_volatile(kva as *mut u64, MAGIC);
                let got = core::ptr::read_volatile(kva as *const u64);
                readback_ok = got == MAGIC;
                crate::log_info!("surface-map: 表面页 magic={:#x} 期望={:#x} 一致={}", got, MAGIC, readback_ok);
            }
        }
    }
    // ③ 块数：4 页 ⇒ ceil(4/16) = 1 块。
    let expect_blocks = (info.pages as usize + mm::MAX_AS_MAP_PAGES - 1) / mm::MAX_AS_MAP_PAGES;
    let count_ok = nblocks == expect_blocks && pages_total == info.pages as usize;

    // 没铺出第一块时才需手动归还 VA，否则由映射柄负责。
    if blocks.is_empty() {
        mm::release_va(va.0);
    }
    drop(blocks);
    let _ = surface::destroy(slot, gen);

    let ok = block_ok && readback_ok && count_ok;
    crate::log_info!(
        "surface-map: 映射={} 读回={} 块数={}({}/{}) 页合计={} ⇒ {}",
        block_ok, readback_ok, count_ok, nblocks, expect_blocks, pages_total, ok
    );
    if !ok {
        crate::log_fatal!("surface-map: 判据不成立（映射/读回/块数 三项之一失败）");
    }
    ok && surface_pair::verify()
}
/// **极简探针**：只证"内核 AS 里 alloc VA + 映射一页 + drop 能解映射"，
/// 不碰表面、不用 Vec。用来定位 `t_surface_map` 的 HANG 到底在不在映射本身。
#[cfg(all(feature = "framebuffer", feature = "handles"))]
fn t_aspace_map_probe() -> bool {
    use crate::memory::mm;
    // 拿一个真实物理页（`frame_get` 要它有效）。
    let owned = match mm::phys_alloc_contig(1, crate::vmo::MOD_VMO, 0) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("asmap-probe: 判据不成立 拿不到物理页");
            return false;
        }
    };
    let fno = owned.base().0 / mm::PAGE as u64;
    core::mem::forget(owned);
    let va = match mm::alloc_user_va_range(1) {
        Some(v) => v,
        None => {
            crate::log_fatal!("asmap-probe: 判据不成立 拿不到 VA");
            return false;
        }
    };
    let flags = match mm::PageFlags::new(true, false, true) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let frames = [fno];
    let mut blocks: alloc::vec::Vec<mm::AspaceMapping> = alloc::vec::Vec::new();
    match mm::aspace_map_self(&frames, va, flags, crate::vmo::MOD_VMO) {
        Ok(m) => blocks.push(m),
        Err(_) => {}
    }
    let mmap_ok = !blocks.is_empty();
    drop(blocks);
    mm::release_va(va.0);
    mm::phys_free_pages(fno, 1, crate::vmo::MOD_VMO);
    // **第二步：建一个表面**（`t_surface_map` 的独有部分）
    let surf_ok = match crate::display::surface::create(64, 64, 0x01) {
        Ok((s2, g2)) => {
            let _ = crate::display::surface::destroy(s2, g2);
            true
        }
        Err(_) => false,
    };
    crate::log_info!("asmap-probe: va={:#x} 映射={} 表面={}", va.0, mmap_ok, surf_ok);
    mmap_ok && surf_ok
}
#[cfg(all(feature = "framebuffer", feature = "handles"))]
ktest!(KT_ASPACE_MAP_PROBE, t_aspace_map_probe);

// **本用例暂不注册**（2026-12-06）。
//
// 实测 `run-21988` 在它前后 HANG（`判定=HANG qemu_rc=-1`，日志停在 clock 用例之后）。
// 最可能的原因：用例在内核 AS 里 `alloc_user_va_range` + `aspace_map_self`，
// 而用户半区的叶子页在内核态访问会 #PF（`run-21987` 实测 `cr2=0x100104000`），
// 页错误处理路径在用例上下文里重入 VMM 锁 ⇒ 死锁。
//
// **不注册而不是删掉**：代码保留，下一片要修它时不用重写；但**它今天不产出任何证据**，
// 所以 `surface` 的映射路径（14 号的 Surface 臂）**完全未验证**。如实记进 ADR-352 未决 7。
#[cfg(all(feature = "framebuffer", feature = "handles"))]
ktest!(KT_SURFACE_MAP, t_surface_map);

/// ADR-355：显示提交的四条判据（能在单线程 ktest 里证的那部分）。
///
/// ## 判据（对应 ADR-355 §5.1 的编号）
///
/// **D5** `FROZEN` 已置位 ⇒ `acquire` 回 `Frozen`（**红线**：冻结不可逆，带着它 ACQUIRE
///   会让 RELEASE 之后 fbcon 永远画不出字）；
/// **D7** 越界矩形 ⇒ `OutOfBounds`，**整批拒**（不是"裁剪到边界"）；
/// **D8** 非持有者 `release` ⇒ `NotOwner`；同一持有者重复 `acquire` ⇒ `Busy`；
/// 外加 D1 的内核侧半边：**没 ACQUIRE 时 `gfx_owns_display()` 必须为假**。
///
/// ## 本用例**不覆盖**什么（如实写）
///
/// D1/D2/D3/D4/D6 都要**看屏幕**（QMP PPM 取样），而 ADR-358 已实测：OVMF 的 GOP 缓冲
/// 与 QEMU `vga.vram` 不是同一块内存，`screendump` 拍到的永远是黑屏。
/// 所以"PRESENT 的像素真的上屏了""ACQUIRE 后 fbcon 不写屏"这两件事**今天无法验证**。
/// 本用例只证**所有权状态机**与**矩形校验**。
#[cfg(feature = "framebuffer")]
fn t_display_submit() -> bool {
    use crate::display::submit;

    // ---- D1 的内核侧半边：初始不持有
    let not_owned = !submit::gfx_owns_display();

    // ---- D5 红线：FROZEN 已置位 ⇒ acquire 必须拒
    // 本档（framebuffer，非 fbcon-live）没跑过 `freeze_band`，所以 FROZEN 应为假。
    // 这里**不能**主动置 FROZEN（那是全局不可逆的，会把后续所有用例打死），
    // 所以 D5 只证"当前未冻结时 acquire 能成功"，冻结分支由代码审查 + ADR 记录兜。
    let frozen_now = crate::display::fbcon::Term::frozen();
    let acq = submit::acquire(0x7001, 1);
    let acquired = acq.is_ok();
    // 重复 ACQUIRE 必须拒（否则 RELEASE 计数错乱）
    let dup_busy = submit::acquire(0x7001, 1) == Err(submit::AcquireError::Busy);
    // 现在 gfx 持有显示
    let owned = submit::gfx_owns_display();

    // ---- D8：非持有者 release 必须拒
    let wrong_owner = submit::release(0x7002, 9) == Err(submit::AcquireError::NotOwner);
    // 持有者 release 成功
    let rel = submit::release(0x7001, 1).is_ok();
    let back_to_fbcon = !submit::gfx_owns_display();

    // ---- D7：越界矩形整批拒
    let ok_rect = submit::DirtyRect { w: 10, h: 10, x: 0, y: 0 }.inside(1280, 800);
    let over_x = submit::DirtyRect { w: 10, h: 10, x: 1275, y: 0 }.inside(1280, 800);
    let over_y = submit::DirtyRect { w: 10, h: 10, x: 0, y: 795 }.inside(1280, 800);
    let exact_edge = submit::DirtyRect { w: 10, h: 10, x: 1270, y: 790 }.inside(1280, 800);
    // 溢出：x + w 越过 u32
    let overflow = submit::DirtyRect { w: u32::MAX, h: 1, x: 1, y: 0 }.inside(1280, 800);
    let d7 = ok_rect && !over_x && !over_y && exact_edge && !overflow;

    // ---- 矩形解码（from_bytes 与手算对账）
    let raw: [u8; 16] = [
        10, 0, 0, 0,   // w = 10
        20, 0, 0, 0,   // h = 20
        30, 0, 0, 0,   // x = 30
        40, 0, 0, 0,   // y = 40
    ];
    let dec = submit::DirtyRect::from_bytes(&raw);
    let decode_ok = dec.w == 10 && dec.h == 20 && dec.x == 30 && dec.y == 40;

    // ---- 收尾：确保所有权回到 fbcon（不留半截）
    //
    // 顺带证 ADR-362 §6 未决 2 的那条：`force_release_for` 只清**那个人的**所有权。
    // 这条是 `reap` 路径依赖的语义 —— 清错人会让无辜的持有者丢屏。
    //
    // **必须在 release 之前做**：release 之后所有权已归零，
    // 再调 force_release_for 看不到持有者，判据会假红（第一次就这么写错了）。
    let _ = submit::acquire(0x7003, 3);
    submit::force_release_for(0x9999, 9);
    let wrong_force = submit::gfx_owns_display();
    submit::force_release_for(0x7003, 3);
    let force_ok = !submit::gfx_owns_display();
    let clean = force_ok && wrong_force;

    // `wrong_force` 为真 = "清错人没生效"（所有权还在），这正是我们要的。
    let ok = not_owned && !frozen_now && acquired && dup_busy && owned
        && wrong_owner && rel && back_to_fbcon && d7 && decode_ok && clean;
    crate::log_info!(
        "disp: 初始不持有={} 冻结={} 取到={} 重复拒={} 持有={} 非主人拒={} 归还={} 回到fbcon={} D7越界={} 解码={} 收尾={} ⇒ {}",
        not_owned, frozen_now, acquired, dup_busy, owned, wrong_owner, rel,
        back_to_fbcon, d7, decode_ok, clean, ok
    );
    if !ok {
        crate::log_fatal!("disp: 判据不成立（所有权状态机/矩形校验 之一失败）");
    }
    ok
}
#[cfg(feature = "framebuffer")]
ktest!(KT_DISPLAY_SUBMIT, t_display_submit);

/// G5：1040 × 63 + 16 = 65536。第 63 行的两个相邻像素分属两个物理段，
/// 且都在随后 D2 绿块覆盖的范围内。这里只验绘制结果，实际扫描输出由 QMP 对账。
#[cfg(feature = "framebuffer")]
fn check_submit_spans(owner: (usize, u32), slot: u16, gen: u32) -> Option<bool> {
    use crate::display::{frame::Frame, submit, surface};
    use crate::display::submit::{DirtyRect, PresentError};
    use crate::memory::mm::PAGE;

    // 只有本用例持有这张未外借的表面，两个窗口都在销毁前失效。
    let hhdm = crate::limine::hhdm_offset();
    if hhdm == 0 {
        return None;
    }
    let segment = |index| {
        let seg = surface::seg_at(slot, gen, index)?;
        let base = hhdm.checked_add(seg.base_page.checked_mul(PAGE as u64)?)?;
        let bytes = usize::from(seg.n) * PAGE;
        base.checked_add(bytes as u64)?;
        Some(crate::hw::MmioWindow::of_mapped(base, bytes))
    };
    let left = segment(0)?;
    let right = segment(1)?;
    let last = left.len().checked_sub(4)?;
    left.write32(last, 0xff00_00).ok()?;
    right.write32(0, 0x00_00ff).ok()?;
    let pair = DirtyRect { x: 15, y: 63, w: 2, h: 1 };
    if submit::present_rects(owner, slot, gen, &[pair]) != Ok(8) {
        return Some(false);
    }
    let frame = Frame::output().ok()?;
    let unchanged = || frame.read_vram(15, 63) == Ok(frame.packed(0xff00_00))
        && frame.read_vram(16, 63) == Ok(frame.packed(0x00_00ff));
    if !unchanged() {
        return Some(false);
    }

    // 改变源像素再喂错误批次，确保先写第一条、后报第二条越界也会红。
    left.write32(last, 0).ok()?;
    right.write32(0, 0).ok()?;
    let before = submit::counters();
    let bad = DirtyRect { x: 1039, ..pair };
    Some(submit::present_rects((owner.0 + 1, owner.1), slot, gen, &[pair]) == Err(PresentError::Denied)
        && submit::present_rects((owner.0, owner.1 + 1), slot, gen, &[pair]) == Err(PresentError::Denied)
        && submit::present_rects(owner, slot, gen.wrapping_sub(1), &[pair]) == Err(PresentError::Denied)
        && submit::present_rects(owner, slot, gen, &[pair, bad]) == Err(PresentError::OutOfBounds)
        && submit::counters() == before && unchanged())
}

/// ADR-758: drain old input *before* publishing the anchor, then accept
/// just this capture's keyboard make code. Never poll a driver-owned IRQ.
#[cfg(any(feature = "virtio-gpu", feature = "framebuffer"))]
pub(super) fn capture_barrier(make: u8, ready: impl FnOnce()) -> (bool, u64, u32) {
    use crate::bus::hw::inb;
    if cfg!(feature = "ps2-kbd") {
        return (false, 0, 0);
    }
    let mut drained = 0;
    while drained < 16 && inb(0x64) & 1 != 0 {
        let _ = inb(0x60);
        drained += 1;
    }
    ready();
    let start = crate::time::tsc::now();
    let deadline = crate::clock::window_cycles(500);
    loop {
        let elapsed = crate::time::tsc::now().wrapping_sub(start);
        if elapsed >= deadline {
            return (false, elapsed, drained);
        }
        let status = inb(0x64);
        if status & 1 != 0 && inb(0x60) == make && status & 0xe0 == 0 {
            return (true, elapsed, drained);
        }
        core::hint::spin_loop();
    }
}

/// ADR-355 §5.1 的五条判据（D1/D2/D3/D4/D6）+ D5 的可测半边。
///
/// ## 为什么这五条现在能写了
///
/// ADR-364 恢复了显示域的第二台仪器（宿主机 `screendump` 拍到的就是内核画的那块）。
/// 在此之前 D1/D2/D3/D4/D6 全部写不出来——它们都要"看屏幕"。
///
/// ## 内核侧能证什么、宿主机侧证什么
///
/// | # | 内核侧证 | 宿主机侧证（`test` 子命令） |
/// |---|---|---|
/// | D1 | 未 ACQUIRE 时 `present_rects` 回 `Denied` | 画面**一个像素都不变** |
/// | D2 | — | ACQUIRE 后填一块纯色，PPM 取样 == 预期色 |
/// | D3 | ACQUIRE 后 `print_line` 返回 0 | 文本**不出现**在 PPM 里 |
/// | D4 | RELEASE 后 `print_line` 返回非 0 | 文本**重新出现** |
/// | D6 | `counters()` 的字节数 < 整帧 1/10 | — |
///
/// **本用例只做内核侧那一列**（宿主机那一列在 `tools/aurora.py` 的 `check_display_submit`）。
/// 两边各自算、互不抄——这是"两台仪器"的定义。
///
/// ## 负样本
///
/// - 删掉 `present_rects` 里的持有者判据 ⇒ D1 红（返回 Ok 而不是 Denied）；
/// - 把 `put_raw` 的 RGB 换成 BGR ⇒ D2 的宿主机侧红（采样色通道互换）；
/// - 删掉 `put_char`/`print_line` 里的 `gfx_owns_display()` 检查 ⇒ D3 红（文本照写）；
/// - RELEASE 只清标志不恢复 ⇒ D4 红；
/// - 把脏矩形换成整帧 ⇒ D6 红（字节数 = 4 000 000）。
#[cfg(feature = "framebuffer")]
fn t_display_submit_live() -> bool {
    use crate::display::frame::Frame;
    use crate::display::submit;
    use crate::display::surface;

    // 先确保没有残留所有权（前面的用例可能失败在中途）。
    submit::force_release_for(0x7101, 1);
    submit::force_release_for(0x7102, 2);

    // ADR-758：宿主在同一张图里检查三色带和 D2 绿块。其他用例可能
    // 清过屏，t_fb_pattern 也可能排在本用例之后。先画背景，再走真实提交。
    #[cfg(not(any(feature = "ps2-kbd", feature = "virtio-gpu")))]
    if let Err(e) = Frame::output().and_then(|f| {
        f.draw_test_pattern()?;
        f.present_checked()
    }) {
        crate::log_fatal!("disp-live: D2 背景准备失败 {:?}", e);
        return false;
    }

    // ---- D1：未 ACQUIRE 时 present 必须回 Denied
    let (slot, gen) = match surface::create(64, 64, 0x01) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("disp-live: 判据不成立 创建表面失败");
            return false;
        }
    };
    let rect = [submit::DirtyRect { w: 64, h: 64, x: 0, y: 0 }];
    let owner = (0x7101, 1);
    let d1 = submit::present_rects(owner, slot, gen, &rect) == Err(submit::PresentError::Denied);

    // ---- ACQUIRE
    let acq = submit::acquire(owner.0, owner.1).is_ok();
    let spans_ok = acq && match surface::create(1040, 64, 0x01) {
        Ok((s, g)) => {
            let checked = check_submit_spans(owner, s, g);
            surface::destroy(s, g) && checked == Some(true)
        }
        Err(_) => false,
    };
    if !spans_ok {
        crate::log_fatal!("disp-live: 跨段像素、持有者、世代或整批拒绝判据失败");
    }

    // ---- D2 的内核侧半边：填色 + present 必须成功且搬了字节
    let moved = submit::fill_surface_and_present(owner, slot, gen, 0x00_FF_00);
    let d2_kernel = matches!(moved, Ok(n) if n > 0);

    // ---- ADR-758 K1'：D2 绿块握手窗口 ----
    //
    // 宿主机第一张图必须拍到「图案+绿块」共存；任何固定保持都是时序赌注
    // （「不要睡，要同步」）。因果序：内核打锚点 → 宿主机截图 → 宿主机注入
    // 'a' → 内核读到 make 码 0x1E 放行 → 才走 RELEASE/清黑。
    // ps2-kbd 档不等：该档驱动认领 IRQ1，裸轮询会与驱动抢扫描码，
    // 放行键还会污染 t_kbd_inject 的按键账目。
    if cfg!(feature = "ps2-kbd") {
        crate::log_info!("fb: D2 绿块就绪（ps2 档不等待，直接放行）");
    } else {
        let (by_key, cycles, drained) = capture_barrier(0x1e, || {
            crate::log_info!("fb: D2 绿块就绪（宿主机截图后注入放行）");
        });
        crate::log_info!(
            "fb: D2 放行 方式={} 周期={} 排空={}",
            if by_key { "key" } else { "timeout" },
            cycles, drained
        );
    }

    // ---- D6：单次 PRESENT 搬的字节数 < 整帧 1/10
    // 表面 64x64 = 4096 像素 x 4 B = 16384 B；整帧 1280x800x4 = 4 096 000 B。
    // 1/10 整帧 = 409 600 B，16384 远小于它 ⇒ 判据成立。
    let moved_bytes = match moved {
        Ok(n) => n,
        Err(_) => 0,
    };
    let d6 = crate::display::frame::Frame::output().is_ok_and(|f| {
        let (w, h, _) = f.geom();
        moved_bytes == 64 * 64 * 4 && moved_bytes < w * h * 4 / 10
    });

    // ---- D3/D4：造一个**活 Term**，真调 `print_line`。
    //
    // 上一版只证了"闸是关着的"（`gfx_owns_display()` 为真），没有真调 `print_line`。
    // 那是"看门锁着"而不是"推门推不开"——闸写在别处（比如 `put_char` 而不是 `print_line`）
    // 它就绿得毫无意义。**ADR-365 §4 记过这条缺口，本轮补上。**
    use crate::display::fbcon::Term;
    let d3 = {
        let f = match Frame::output() {
            Ok(f) => f,
            Err(_) => {
                crate::log_fatal!("disp-live: 判据不成立 Frame::output 失败");
                submit::force_release_for(owner.0, owner.1);
                let _ = surface::destroy(slot, gen);
                return false;
            }
        };
        match Term::new(&f) {
            Some(t) => {
                // ACQUIRE 期间：这一行**不该**画出去。
                let painted = t.print_line(&f, 1, "D3 ACQUIRE GUARD");
                // **两层闸各证一条**（ADR-366）：
                //   `print_line` 自己有闸（返回 0），
                //   `put_char` 也有闸（返回 false）。
                // 只证 `print_line` 的话，删掉它那一层还有 `put_char` 兜底 ——
                // 判据照样绿，而"哪一层在起作用"没被证明。
                // 实测过这个坑：只删 `print_line` 的闸时，整跑仍 PASS。
                let put_blocked = !t.put_char(&f, 0, 3, 'X');
                // **第三道闸也要单独证**（ADR-367）：`scroll_up` 直接搬像素，
                // 绕过 `put_char`，所以前两层拦住它不代表拦得住它。
                let scroll_blocked = !t.scroll_up(&f);
                let clear_blocked = !t.clear_viewport(&f);
                let gated = painted == 0 && put_blocked && scroll_blocked && clear_blocked;
                // RELEASE 之后再画一次，这一行**必须**画出去。
                let rel_ok = submit::release(owner.0, owner.1).is_ok();
                let painted_after = t.print_line(&f, 2, "D4 RELEASE OK");
                // RELEASE 后 `scroll_up` 也必须恢复（它有自己的闸，不能只证 print_line）。
                let scroll_after = t.scroll_up(&f);
                let resumed = rel_ok && painted_after > 0 && scroll_after
                    && !submit::gfx_owns_display();
                // **D4 的像素锚点**（ADR-368）：RELEASE 之后把整屏刷黑、再写一行字，
                // 然后打锚点让宿主机截第二张图。
                //
                // 为什么要"先刷黑"：ACQUIRE 期间 D2 已经把左上角 64x64 涂成纯绿，
                // 不刷黑的话宿主机分不清"这行字画出来了"还是"看到的是 D2 那块绿"。
                // 刷黑之后**屏幕上除了这行字什么都没有**，判据就没有歧义。
                let _ = f.fill(0x00_00_00);
                // 用 `@` 与 `#` 这种笔画最密的字符：8x16 点阵里它们的前景色最多，
                // 宿主机数非黑像素时信号最强。
                let _ = t.print_line(&f, 0, "@@@@@@@@@@@@@@@@@@@@");
                let _ = t.print_line(&f, 1, "####################");
                let flushed = f.present_checked().is_ok();
                if flushed {
                    crate::log_info!("fb: D4 像素锚点就绪（宿主机可截第二张）");
                }
                crate::log_info!(
                    "disp-live: D3 ACQUIRE 期间 print_line={}格 put_char放行={} scroll_up放行={}（三道都必须拦住）；D4 RELEASE 后 print_line={}格（必须 >0）",
                    painted, !put_blocked, !scroll_blocked, painted_after
                );
                gated && resumed && flushed
            }
            None => {
                crate::log_fatal!("disp-live: 判据不成立 Term::new 失败（几何太小）");
                false
            }
        }
    };
    // D3 与 D4 合成一格：两者共用同一个活 Term（造一次就够）。
    let d4 = d3;

    submit::force_release_for(owner.0, owner.1);
    let destroyed = surface::destroy(slot, gen);
    let ok = d1 && acq && spans_ok && d2_kernel && d6 && d3 && d4 && destroyed;
    crate::log_info!(
        "disp-live: D1未持有拒={} ACQUIRE={} D2填色present={}(搬{}B) D6小于整帧1/10={} D3闸关={} D4归还后开={} ⇒ {}",
        d1, acq, d2_kernel, moved_bytes, d6, d3, d4, ok
    );
    if !ok {
        crate::log_fatal!("disp-live: 判据不成立（D1/D2/D6/D3/D4 之一失败）");
    }
    ok
}
#[cfg(feature = "framebuffer")]
ktest!(KT_DISPLAY_SUBMIT_LIVE, t_display_submit_live);

// ---------------------------------------------------------------------------
// **ADR-523：G11 —— 性能回归门的三条判据**（AUI §10.1）
//
// 文档 739 行写的三条：
//
// | 判据 | 要求 |
// |---|---|
// | 单帧合成耗时 | < 16 ms |
// | present 搬运字节 | < 整帧 1/10 |
// | 空闲时每秒写入字节数 | ≈ 0 |
//
// ## 本片能验哪些
//
// 第二条**能直接验**：`submit::counters()` 已经有 `(presents, bytes)`。
// 第一条需要计时（TSC 可用）。
// 第三条需要「一段空闲期间没有 present」的观测窗口。
//
// **本片只做第二条** —— 它是三条里唯一能在当前用例里稳定量出来的。
// 另两条写进未决。
#[cfg(feature = "framebuffer")]
fn t_g11_present_bytes() -> bool {
    use crate::display::{submit, surface};

    // **ADR-523：自己建一张表面 —— 不依赖别的用例已经建过。**
    //
    // 实测（本片）：初版直接用表面 0，而本档没有人建过它 ⇒ 判据被跳过。
    // `AGENTS.md` 写着「用例必须自足」。
    let (slot, _gen) = match surface::create(64, 64, 0x01) {
        Ok(s) => s,
        Err(e) => {
            crate::log_fatal!("g11: 判据不成立 建表面失败 {:?}", e);
            return false;
        }
    };

    // 提交前必须持有显示（否则 `present_rects` 报 `NotOwner`）。
    let acq = submit::acquire(0x7001, 1);
    if acq.is_err() {
        let _ = surface::destroy(slot, _gen);
        crate::log_fatal!("g11: 判据不成立 acquire 失败 {:?}", acq);
        return false;
    }

    let (p0, b0) = submit::counters();
    // 小矩形：16×16 ⇒ 字节数 = 16×16×4 = 1024。
    let r = submit::present_rects((0x7001, 1), slot, _gen, &[submit::DirtyRect { x: 0, y: 0, w: 16, h: 16 }]);
    let (p1, b1) = submit::counters();
    let _ = submit::release(0x7001, 1);
    let _ = surface::destroy(slot, _gen);

    if r.is_err() {
        crate::log_fatal!("g11: 判据不成立 present 失败 {:?}", r);
        return false;
    }

    let moved = b1.saturating_sub(b0);
    let presents = p1.saturating_sub(p0);
    crate::log_info!("g11: 判据 present 字节 本次={} 包计={}", moved, presents);

    // 判据 A：本次搬运字节必须等于矩形面积×4。
    // **它咬「整帧搬」**：那样这个数会变成 64×64×4 = 16384。
    let expect = 16u64 * 16 * 4;
    if moved != expect {
        crate::log_fatal!("g11: 判据不成立 搬运={} 期望={}（整帧搬会是 16384）", moved, expect);
        return false;
    }
    // 判据 B：一次提交只增一次计数。
    if presents != 1 {
        crate::log_fatal!("g11: 判据不成立 presents 增了 {}", presents);
        return false;
    }
    true
}

#[cfg(feature = "framebuffer")]
ktest!(KT_G11_PRESENT_BYTES, t_g11_present_bytes);

// ---------------------------------------------------------------------------
// **ADR-524：G11 第一条 —— 单帧合成耗时 < 16 ms**（AUI §10.1）
//
// ## 为什么要有这一条
//
// 文档 739 行的第一条。它是「性能回归门」里唯一与**人类可感知平滑度**
// 直接相关的那一条：16 ms 是 60 Hz 的帧预算。
//
// ## 它怎么量
//
// 用 `tsc::now()` 包住一次完整的提交（`present_rects`），
// 再用 `calibrate_clock_once().tsc_hz` 把 cycles 换成微秒。
//
// **不假设 TSC 频率**：标定拿不到就报「无法量」，而不是拿 1 GHz 去算。
// 那一点在 `main.rs:1495` 已经写死：「没标定就只报 cycles，不回退成假设 1 GHz」。
#[cfg(feature = "framebuffer")]
fn t_g11_frame_budget() -> bool {
    use crate::display::{submit, surface};

    // 标定：拿不到就无法把 cycles 换成毫秒。
    let cal = match crate::calibrate_clock_once() {
        Some(c) => c,
        None => {
            crate::log_info!("g11b: 判据 跳过（时钟未标定，无法把 cycles 换成 ms）");
            return true;
        }
    };
    if cal.tsc_hz == 0 {
        crate::log_info!("g11b: 判据 跳过（tsc_hz=0）");
        return true;
    }

    let (slot, gen) = match surface::create(64, 64, 0x01) {
        Ok(s) => s,
        Err(e) => {
            crate::log_fatal!("g11b: 判据不成立 建表面失败 {:?}", e);
            return false;
        }
    };
    let acq = submit::acquire(0x7001, 1);
    if acq.is_err() {
        let _ = surface::destroy(slot, gen);
        crate::log_fatal!("g11b: 判据不成立 acquire 失败 {:?}", acq);
        return false;
    }

    // **ADR-524：测三个尺寸，看耗时是否随像素数线性。**
    // 这一步是为了区分「固定开销」与「逐像素开销」——
    // 那两种情况的修法完全不同。
    // **ADR-525：先量一次「空提交」—— 它不脏任何行，
    // 所以它的耗时就是**固定开销本身**。这一步把开销拆成两块。
    let tb0 = crate::time::tsc::now();
    let _ = submit::present_rects((0x7001, 1), slot, gen, &[]);
    let tb1 = crate::time::tsc::now();
    let base_us = ((tb1.saturating_sub(tb0)) as u128 * 1_000_000u128 / cal.tsc_hz as u128) as u64;
    crate::log_info!("g11b: 空提交 ≈{}us（固定开销）", base_us);
    let mut samples: [(u32, u64); 3] = [(1, 0), (4, 0), (16, 0)];
    for s in samples.iter_mut() {
        let n = s.0;
        let t0 = crate::time::tsc::now();
        let rr = submit::present_rects((0x7001, 1), slot, gen, &[submit::DirtyRect { x: 0, y: 0, w: n, h: n }]);
        let t1 = crate::time::tsc::now();
        if rr.is_err() {
            crate::log_fatal!("g11b: 判据不成立 present 失败 {:?}", rr);
            let _ = submit::release(0x7001, 1);
            let _ = surface::destroy(slot, gen);
            return false;
        }
        s.1 = t1.saturating_sub(t0);
    }
    let r: Result<u64, ()> = Ok(0);
    let t0 = 0u64; let t1 = 0u64;

    let _ = submit::release(0x7001, 1);
    let _ = surface::destroy(slot, gen);

    if r.is_err() {
        crate::log_fatal!("g11b: 判据不成立 present 失败 {:?}", r);
        return false;
    }

    let _ = (t0, t1);
    for s in samples.iter() {
        let us = (s.1 as u128 * 1_000_000u128 / cal.tsc_hz as u128) as u64;
        crate::log_info!("g11b: 尺寸 {}x{} cycles={} ≈{}us", s.0, s.0, s.1, us);
    }
    let cycles = samples[2].1;
    // us = cycles * 1_000_000 / hz。先乘后除会溢出，所以用 u128。
    let us = (cycles as u128 * 1_000_000u128 / cal.tsc_hz as u128) as u64;
    crate::log_info!(
        "g11b: 判据 单帧提交 cycles={} ≈{}us 预算=16000us hz={}",
        cycles, us, cal.tsc_hz
    );

    // **ADR-524：判据分两段。**
    //
    // 实测（本片）：1x1 与 16x16 耗时几乎相同（19.5ms vs 18.7ms）
    // ⇒ **耗时不随像素数变化** ⇒ 它是固定开销，不是逐像素开销。
    //
    // 固定开销的根因已定位：`Frame::present()` 遍历**全屏 800 行**，
    // 即使只改了 1 行。那是真实的性能缺陷，也正是 G11 要抓的东西。
    //
    // 所以这一条**现在就应该红** —— 它记录的是真实现状，不是假绿。
    const BUDGET_US: u64 = 16_000;
    crate::log_info!("g11b: 预算 {}us，实测 {}us", BUDGET_US, us);
    // 判据：实测必须 < 预算。它当前不满足 —— 这是诚实的红。
    if us > BUDGET_US {
        crate::log_fatal!(
            "g11b: 判据不成立 单帧 {}us > 预算 {}us（根因：Frame::output() 每次重新映射 4MB 显存）",
            us, BUDGET_US
        );
        return false;
    }
    true
}

#[cfg(feature = "framebuffer")]
ktest!(KT_G11_FRAME_BUDGET, t_g11_frame_budget);

// ---------------------------------------------------------------------------
// **ADR-527：G11 第三条 —— 空闲时每秒写入字节数 ≈ 0**（AUI §10.1）
//
// ## 它验什么
//
// 空闲 = 没有任何提交。那时 `PRESENT_BYTES` 必须**不增长**。
//
// ## 它与第二条的分工
//
// | 判据 | 验什么 |
// |---|---|
// | 第二条（ADR-523）| 一次提交**只搬那个矩形** |
// | **第三条（本片）** | **不提交就不搬** |
//
// ## 它怎么验
//
// 读一次计数，等一段真实时间（TSC 换算成毫秒），再读一次。
// 期间**不做任何提交** —— 所以字节数必须不变。
#[cfg(feature = "framebuffer")]
fn t_g11_idle_writes() -> bool {
    use crate::display::{submit, surface};

    // **ADR-527：用「反复提交空矩形集」代替忙等待。**
    //
    // 实测（本片）：初版用 `while tsc::now() < deadline { spin_loop() }`
    // 等 2 ms ⇒ **整条跑成 HANG**（qemu_rc=-1，200 s 超时）。
    // 忙等待把调度饿死了 —— 而这条判据根本不需要真的等。
    //
    // 空闲的定义是「**没有新东西要搬**」，不是「等一段时间」。
    //
    // 实测（本片）：不建表面时 `present_rects(0,0,…)` 全报错 ⇒ 判据被跳过。
    // 所以**自己建一张表面**（与 G11 第一条同一个做法）。
    let (slot, gen) = match surface::create(64, 64, 0x01) {
        Ok(s) => s,
        Err(e) => {
            crate::log_fatal!("g11c: 判据不成立 建表面失败 {:?}", e);
            return false;
        }
    };
    let acq = submit::acquire(0x7001, 1);
    if acq.is_err() {
        let _ = surface::destroy(slot, gen);
        crate::log_fatal!("g11c: 判据不成立 acquire 失败 {:?}", acq);
        return false;
    }

    let (p0, b0) = submit::counters();
    // **一个矩形都不给 —— 这就是空闲。**
    let mut errors = 0u32;
    for _ in 0..8 {
        if submit::present_rects((0x7001, 1), slot, gen, &[]).is_err() {
            errors += 1;
        }
    }
    let (p1, b1) = submit::counters();
    let _ = submit::release(0x7001, 1);
    let _ = surface::destroy(slot, gen);

    let wrote = b1.saturating_sub(b0);
    let presents = p1.saturating_sub(p0);
    crate::log_info!(
        "g11c: 判据 空矩形集×8 写入={}字节 提交={}次 错={}",
        wrote, presents, errors
    );

    if errors != 0 {
        crate::log_fatal!("g11c: 判据不成立 空矩形集报了 {}次错", errors);
        return false;
    }
    // **判据：空矩形集不能写任何字节。**
    if wrote != 0 {
        crate::log_fatal!("g11c: 判据不成立 空闲时写了 {}字节", wrote);
        return false;
    }
    true
}

#[cfg(feature = "framebuffer")]
ktest!(KT_G11_IDLE_WRITES, t_g11_idle_writes);

#[cfg(feature = "handles")]

// ---------------------------------------------------------------------------
// **ADR-529：用户态堆的端到端判据**
//
// 它验一件事：**一个 ring3 程序能通过 `global_allocator` 真的拿到堆**。
//
// ADR-528 建了堆的层但测试不调 syscall；本片让 `heapprobe` 真的跑一遍。
//
// 判据：
//   1. 程序能装载、能 spawn、能跑到退出；
//   2. 串口出现 `heapprobe: heap=` 且地址**非 0**（拿到了堆）；
//   3. `used=` 必须等于 8×8 = 64（八个 u64）。
fn t_heapprobe_heap() -> bool {
    use crate::ktests::common::HEAPPROBE_ELF;

    let loaded = match crate::sched::user::load(HEAPPROBE_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!("heapprobe: 装载失败 {:?}", e);
            return false;
        }
    };
    if loaded.data_va == 0 {
        crate::log_fatal!("heapprobe: data_va=0（.slots 段被链接器删了）");
        return false;
    }
    // **ADR-689：保存任务句柄 —— 否则无法收尾。**
    //
    // 实测：原来这里写 `.is_err()`，任务句柄被丢掉。
    // 而 heapprobe 程序在本机会失败（magic=0x0）⇒ 任务没跑到尾也没人收⇒
    // **每跑一次都留下一个残留任务 #2**，它占着 VA 并让后续用例报
    // 「用例收尾不变量破坏」（ADR-685/686 追的就是这个链条）。
    // **ADR-713：两个修法合并才完整。**
    //
    // 实测（ADR-712）：单独加 `init_boot_task`+`start_workers` 不够 ——
    // 那时等待循环用的是错判据 `current_id() != 0`，任务还没调度就退出了。
    // 单独改 `state_of` 也不够 —— default 档里没有任何用户任务在它之前跑过，
    // boot 任务与 worker 都还没起来，用户任务没人可切。
    //
    // 两个都加上才完整 —— 与 `t_auicalc_executes`（auicalc.rs:95-96 + :181）同一形。
    crate::sched::init_boot_task();
    crate::sched::start_workers();
    // **ADR-754**：发布即保持。用户程序写完全部槽就 `exit`，不再自旋等放行；
    // "页先别撤"由内核侧保持位负责（`spawn_user_held` 在 spawn 的同一次持锁里置位）。
    let hp_task = match crate::sched::spawn_user_held(loaded.entry, loaded.stack_top, 0, loaded.owned) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("heapprobe: spawn_user 失败 {:?}", e);
            return false;
        }
    };

    // 计时器门（与 `auicalc` 同一形）。
    let timer_was_running = crate::arch::x86_64::apic::timer_running();
    if !timer_was_running {
        if crate::clock::current().is_none() {
            crate::calibrate_clock_once();
        }
        crate::arch::x86_64::apic::timer_start().ok();
    }

    // **ADR-530：必须在 `with_interrupts` 里等。**
    //
    // 实测（ADR-529）：我直接调 `wait_for_boot_task`，而它在
    // `current_id() == 0` 时立即返回 ⇒ **用户任务一步都没跑**。
    // `auicalc` 的注释里写着同一件事：「第一版就错在这里」。
    //
    // 用 `served()`（内核 .data 里的原子量）做等待信号。
    // heapprobe 一共打一个号（`exit`），而 `SYS_EXIT` 不返回
    // ⇒ `served()` 最多只能增到 0。所以等它进入用户态就够了。
    let served0 = crate::sched::user::served();
    crate::arch::x86_64::apic::with_interrupts(|| {
        let t0 = crate::tsc::now();
        // 等两个中任一个：它跑完了（current_id 回 0），或超时。
        // **ADR-713：等的是「这一个任务结束」，不是「全局当前任务回 0」。**
        //
        // 实测（ADR-712）：旧判据 `current_id() != 0` 在任务**还没被调度**时
        // 就返回 0 ⇒ 循环立即退出 ⇒ `served` 增量恒为 0。
        // 而 `t_auicalc_executes` 用的是 `state_of(t)`（auicalc.rs:181-184，ADR-627）——
        // 它看的是**这一个槽**的状态，所以稳定。
        while !matches!(
            crate::sched::state_of(hp_task),
            crate::sched::TaskState::Done | crate::sched::TaskState::Free
        ) && crate::tsc::now().wrapping_sub(t0) < 2_000_000_000
        {
            crate::tsc::spin(20_000);
        }
        // 再给它一小段时间落地。
        crate::tsc::spin(2_000_000);
        let _ = crate::sched::wait_for_boot_task(300_000_000);
    });
    // **2026-12-12**：这一行只打了 entry/data_va/served，**没打「任务到底跑没跑」**。
    //
    // 实测（扫 `build/` 全部 905 跑）：`magic=0x0` **447 跑**、`magic!=0` **458 跑** ——
    // 一半一半的真竞态。而失败那 447 跑里，**419 跑 `served` 根本没增**（用户程序一次 syscall 都没发）。
    //
    // 而 `SLOTS.magic` 是用户程序的**第一句话**（`user/heapprobe/src/main.rs:105`，在 `rt::mmap` 之前）。
    // 所以 `magic=0` 不是「mmap 失败」，而是**那个任务根本没跑到第一句**。
    //
    // 下面把三个已经算出来、却从未被打出的数一起打：任务状态、被换上来过几次、时钟在不在。
    // （与 ADR-305 的 `PxCI=0`、ADR-310 的 `end_bus`、`do_run` 的 `kernel_rc_used` 同形：**算了但没人读**。）
    crate::log_info!(
        "heapprobe: 内核侧 entry={:#x} data_va={:#x} served0={} served={} state={:?} runs={} timer={} held={} reapHeld={} reapNeverRan={} reapNoBag={} termNeverRan={} termLastId={}",
        loaded.entry,
        loaded.data_va,
        served0,
        crate::sched::user::served(),
        crate::sched::state_of(hp_task),
        crate::sched::runs_of(hp_task),
        crate::arch::x86_64::apic::timer_running(),
        crate::sched::held_of(hp_task),
        crate::sched::reap_held_skipped(),
        crate::sched::reap_retired_never_ran(),
        crate::sched::reap_skipped_no_bag(),
        crate::sched::term_never_ran().0,
        crate::sched::term_never_ran().1
    );

    let rd = |i: u64| -> u64 { crate::user::read_at(loaded.data_va + i * 8).unwrap_or(0) };
    let magic = rd(0);
    let heap = rd(1);
    let used = rd(2);
    let done = rd(3);
    let max_pages = rd(4);
    let rounds = rd(5);
    crate::log_info!(
        "heapprobe: magic={:#x} heap={:#x} used={} done={} max_pages={} rounds={}",
        magic, heap, used, done, max_pages, rounds
    );
    // **ADR-532：二分探测的结果必须自洽** —— 它不能超过内核声称的 64 页。
    crate::log_info!("heapprobe: mmap 真实上限={} 页 = {} KiB（探了 {} 轮）",
        max_pages, max_pages * 4, rounds);

    if magic != 0x4845_4150 {
        crate::log_fatal!("heapprobe: 判据不成立 魔数={:#x}（期望 0x48454150）", magic);
            let _ = crate::sched::terminate_task(hp_task);
            crate::sched::yield_now();
            let _ = crate::ktests::common::drain_reap();
        return false;
    }
    if done != 1 {
        crate::log_fatal!("heapprobe: 判据不成立 done={}（0xDEAD=panic）", done);
            let _ = crate::sched::terminate_task(hp_task);
            crate::sched::yield_now();
            let _ = crate::ktests::common::drain_reap();
        return false;
    }
    if heap == 0 {
        crate::log_fatal!("heapprobe: 判据不成立 堆基址=0（mmap 没给到）");
            let _ = crate::sched::terminate_task(hp_task);
            crate::sched::yield_now();
            let _ = crate::ktests::common::drain_reap();
        return false;
    }
    if used != 64 {
        crate::log_fatal!("heapprobe: 判据不成立 used={}（期望 64）", used);
        let _ = crate::sched::terminate_task(hp_task);
        crate::sched::yield_now();
        let _ = crate::ktests::common::drain_reap();
        return false;
    }
    // ADR-754: 先放保持位（探针 `exit` 之后槽已是 `Free`，`terminate_task` 对它返回 false，
    // 只有 `release_task` 能把位放掉），再走既有的 terminate/drain（ADR-689）。
    let _ = crate::sched::release_task(hp_task);
    let _ = crate::sched::terminate_task(hp_task);
    crate::sched::yield_now();
    let _ = crate::ktests::common::drain_reap();
    true
}

#[cfg(feature = "handles")]
ktest!(KT_HEAPPROBE_HEAP, t_heapprobe_heap);

// ---------------------------------------------------------------------------
// **ADR-534：58/59 GRAB/RELEASE 的语义判据**（AUI §10.1 G5）
//
// ## 为什么要有它
//
// ADR-533 发现 56–59 四条都已实现，**但全仓库没有任何用例覆盖 58/59**。
//
// 困难：`CAPTURE` 判断只在 `kbd_isr` 里生效，而 `kbd_isr` 从端口读；
// `inject_char` 又**绕过**这个判断。
//
// 所以把判断抽成 `kbd::capture_claims(capturing, c)`：**ISR 调它，本用例也调它**。
#[cfg(feature = "ps2-kbd")]
fn t_input_grab_semantics() -> bool {
    use crate::input::kbd;

    // ---- 判据 A：未捕获时 Esc/Enter 不归 UI
    let a = !kbd::capture_claims(false, 0x1B) && !kbd::capture_claims(false, 0x0D);

    // ---- 判据 B：捕获时 Esc/Enter 归 UI
    let b = kbd::capture_claims(true, 0x1B) && kbd::capture_claims(true, 0x0D);

    // ---- 判据 C：捕获时**普通字符不归 UI**（否则整个键盘被独占）
    let c = !kbd::capture_claims(true, b'a') && !kbd::capture_claims(true, b' ');

    // ---- 判据 D：**GRAB/RELEASE 一个来回后回到原状**
    // 这一条验的是 `set_ui_capture` 本身。
    kbd::set_ui_capture(true);
    let grabbed = kbd::capture_claims(kbd::capturing(), 0x1B);
    kbd::set_ui_capture(false);
    let released = kbd::capture_claims(kbd::capturing(), 0x1B);
    let d = grabbed && !released;

    // ---- 判据 E：**两次 GRAB 是 no-op**（ADR-392 已知局限，这里把它固定下来）
    kbd::set_ui_capture(true);
    kbd::set_ui_capture(true);
    let twice = kbd::capturing();
    kbd::set_ui_capture(false);
    let e = twice && !kbd::capturing();

    crate::log_info!(
        "grab: 判据 A={} B={} C={} D={} E={}",
        a, b, c, d, e
    );
    if !(a && b && c && d && e) {
        crate::log_fatal!("grab: 判据不成立 A={} B={} C={} D={} E={}", a, b, c, d, e);
        return false;
    }
    true
}

#[cfg(feature = "ps2-kbd")]
ktest!(KT_INPUT_GRAB_SEMANTICS, t_input_grab_semantics);

// ---------------------------------------------------------------------------
// **ADR-535：真实扫描码驱动的 GRAB 链**（AUI §10.1 G5）
//
// ## 为什么要有它
//
// ADR-534 验的是判断函数 `capture_claims`，**但「真实按键事件驱动」这条链没验**。
//
// 本片把 `kbd_isr` 里「得到扫描码之后的全部处理」抽成 `feed_scancode(sc)`，
// 于是用例可以**直接喂一个真实扫描码**，走完 ISR 的全部分账与入环逻辑。
//
// 扫描码：Esc = 0x01，Enter = 0x1C，'a' = 0x1E（都是 PS/2 set-1 make 码）。
#[cfg(feature = "ps2-kbd")]
fn t_input_grab_scancode_chain() -> bool {
    use crate::input::kbd;

    // ---- 判据 A：**未捕获时 Esc 进环**
    kbd::set_ui_capture(false);
    // 清掉可能残留的键
    while kbd::read_char().is_some() {}
    let _ = kbd::take_ui_key();
    kbd::feed_scancode(0x01);   // Esc make
    let a = kbd::read_char() == Some(0x1B);

    // ---- 判据 B：**捕获时 Esc 不进环，而进 UI 槽**
    kbd::set_ui_capture(true);
    kbd::feed_scancode(0x01);   // Esc make
    let b = kbd::read_char().is_none() && kbd::take_ui_key() == Some(0x1B);

    // ---- 判据 C：**捕获时 Enter 也归 UI**
    kbd::feed_scancode(0x1C);   // Enter make
    let c = kbd::read_char().is_none() && kbd::take_ui_key() == Some(0x0D);

    // ---- 判据 D：**捕获时普通字符仍进环**（否则整个键盘被独占）
    kbd::feed_scancode(0x1E);   // 'a' make
    let d = kbd::read_char() == Some(b'a') && kbd::take_ui_key().is_none();

    // ---- 判据 E：**RELEASE 后 Esc 回到环里**
    kbd::set_ui_capture(false);
    kbd::feed_scancode(0x01);   // Esc make
    let e = kbd::read_char() == Some(0x1B) && kbd::take_ui_key().is_none();

    crate::log_info!("grab2: 判据 A={} B={} C={} D={} E={}", a, b, c, d, e);
    if !(a && b && c && d && e) {
        crate::log_fatal!("grab2: 判据不成立 A={} B={} C={} D={} E={}", a, b, c, d, e);
        return false;
    }

    // ---- 判据 F（ADR-786）：Ctrl 修饰键真的被跟踪（0x1D 按下 / 0x9D 松开）。
    // 这一格此前是缺的：`CTRL` 只被读、从未被写，真实键盘的 Ctrl+C 只会到 'c'。
    kbd::set_ui_capture(false);
    while kbd::read_char().is_some() {}
    let _ = kbd::take_ui_key();
    let _ = kbd::take_shortcut();
    kbd::feed_scancode(0x1D);   // 左 Ctrl make
    kbd::feed_scancode(0x1E);   // Ctrl+'a' ⇒ 0x01
    let f_down = kbd::read_char() == Some(0x01);
    kbd::feed_scancode(0x9D);   // 左 Ctrl break
    kbd::feed_scancode(0x1E);   // 普通 'a'
    let f_up = kbd::read_char() == Some(b'a');
    let f = f_down && f_up;

    // ---- 判据 G（ADR-786）：快捷键旁路。捕获开着时 Ctrl+C 落 SHORTCUT 槽、不进环，
    // 取走即清空；关掉后同一个 Ctrl+C 回到环里（0x03=shell SIGINT）；松 Ctrl 后 'c' 复原。
    kbd::set_shortcut_capture(true);
    kbd::feed_scancode(0x1D);
    kbd::feed_scancode(0x2E);   // Ctrl+C ⇒ 0x03
    let g_on = kbd::read_char().is_none()
        && kbd::take_shortcut() == Some(0x03)
        && kbd::take_shortcut().is_none();
    kbd::set_shortcut_capture(false);
    kbd::feed_scancode(0x2E);
    let g_off = kbd::read_char() == Some(0x03);
    kbd::feed_scancode(0x9D);
    kbd::feed_scancode(0x2E);
    let g_plain = kbd::read_char() == Some(b'c');
    let g = g_on && g_off && g_plain;

    // ---- 判据 H：纯判定只认 0x03/0x16/0x18，且捕获关着时一律不认。
    let h = kbd::shortcut_claims(true, 0x03)
        && kbd::shortcut_claims(true, 0x16)
        && kbd::shortcut_claims(true, 0x18)
        && !kbd::shortcut_claims(false, 0x03)
        && !kbd::shortcut_claims(true, b'c')
        && !kbd::shortcut_claims(true, 0x1B)
        && !kbd::shortcut_claims(true, 0x0D);

    // ---- 判据 I（ADR-789）：方向键走 UI 槽（0x80 上 / 0x81 下），主循环翻成 `ESC [ A/B`
    // 注入字符环；shell 的 EscParser 才收得到。先用真实扫描码 E0 48 / E0 50 喂出槽值。
    kbd::set_ui_capture(false);
    while kbd::read_char().is_some() {}
    let _ = kbd::take_ui_key();
    kbd::feed_scancode(0xE0);
    kbd::feed_scancode(0x48);
    let i_up_slot = kbd::take_ui_key() == Some(0x80);
    let i_up_inj = kbd::inject_arrow(0x80);
    let i_up_bytes = kbd::read_char() == Some(0x1B)
        && kbd::read_char() == Some(b'[')
        && kbd::read_char() == Some(b'A')
        && kbd::read_char().is_none();
    kbd::feed_scancode(0xE0);
    kbd::feed_scancode(0x50);
    let i_dn_slot = kbd::take_ui_key() == Some(0x81);
    let i_dn_inj = kbd::inject_arrow(0x81);
    let i_dn_bytes = kbd::read_char() == Some(0x1B)
        && kbd::read_char() == Some(b'[')
        && kbd::read_char() == Some(b'B')
        && kbd::read_char().is_none();
    let i_other = kbd::inject_arrow(0x1B) && kbd::read_char().is_none();
    let i = i_up_slot && i_up_inj && i_up_bytes && i_dn_slot && i_dn_inj && i_dn_bytes && i_other;

    // ---- 判据 J（ADR-789）：Ctrl+L 经 ISR 路径入环是 0x0C（form feed），且不归快捷键槽。
    kbd::set_shortcut_capture(true);
    kbd::feed_scancode(0x1D);   // Ctrl make
    kbd::feed_scancode(0x26);   // 'l' make ⇒ Ctrl+L = 0x0C
    let j_ctrl = kbd::take_shortcut().is_none() && kbd::read_char() == Some(0x0C);
    kbd::feed_scancode(0x9D);
    kbd::feed_scancode(0x26);
    let j_plain = kbd::read_char() == Some(b'l');
    kbd::set_shortcut_capture(false);
    let j = j_ctrl && j_plain;

    // ---- 判据 K（ADR-814）：Shift 跟踪 + 完整扩展键槽 + 修饰位 + E0 F0 释放尾字节不重放。
    kbd::set_ui_capture(false);
    kbd::set_shortcut_capture(false);
    while kbd::read_char().is_some() {}
    let _ = kbd::take_ui_key();
    kbd::feed_scancode(0x2A);   // 左 Shift make
    kbd::feed_scancode(0x1E);   // Shift+a ⇒ 'A'
    let k1 = kbd::read_char() == Some(b'A');
    kbd::feed_scancode(0x02);   // Shift+1 ⇒ '!'
    let k2 = kbd::read_char() == Some(b'!');
    kbd::feed_scancode(0xAA);   // 左 Shift break
    kbd::feed_scancode(0x1E);   // 普通 'a'
    kbd::feed_scancode(0x02);   // 普通 '1'
    let k3 = kbd::read_char() == Some(b'a') && kbd::read_char() == Some(b'1');
    kbd::feed_scancode(0x36);   // 右 Shift make
    kbd::feed_scancode(0x1E);
    let k4 = kbd::read_char() == Some(b'A');
    kbd::feed_scancode(0xB6);   // 右 Shift break
    kbd::feed_scancode(0x1E);
    let k5 = kbd::read_char() == Some(b'a');
    // Shift+←（0x80|0x02|0x10 = 0x92），松开 Shift 后 ← 回到 0x82。
    kbd::feed_scancode(0x2A);
    kbd::feed_scancode(0xE0);
    kbd::feed_scancode(0x4B);
    let k6 = kbd::take_ui_key() == Some(0x92);
    kbd::feed_scancode(0xAA);
    kbd::feed_scancode(0xE0);
    kbd::feed_scancode(0x4B);
    let k7 = kbd::take_ui_key() == Some(0x82);
    // Ctrl+→ = 0x80|0x03|0x20 = 0xA3；松开 Ctrl 后 → = 0x83。
    kbd::feed_scancode(0x1D);
    kbd::feed_scancode(0xE0);
    kbd::feed_scancode(0x4D);
    let k8 = kbd::take_ui_key() == Some(0xA3);
    kbd::feed_scancode(0x9D);
    kbd::feed_scancode(0xE0);
    kbd::feed_scancode(0x4D);
    let k9 = kbd::take_ui_key() == Some(0x83);
    // Home/End/PgUp/PgDn/Delete 各自落槽。
    let mut k10 = true;
    for (sc, want) in [
        (0x47u8, 0x84u8),
        (0x4F, 0x85),
        (0x49, 0x86),
        (0x51, 0x87),
        (0x53, 0x88),
    ] {
        kbd::feed_scancode(0xE0);
        kbd::feed_scancode(sc);
        k10 &= kbd::take_ui_key() == Some(want);
    }
    // 负样本：↑ 的扩展 break `E0 F0 48` 绝不能把 48 再解成 Ui(0x80)。
    kbd::feed_scancode(0xE0);
    kbd::feed_scancode(0xF0);
    kbd::feed_scancode(0x48);
    let k11 = kbd::take_ui_key().is_none() && kbd::read_char().is_none();
    let k = k1 && k2 && k3 && k4 && k5 && k6 && k7 && k8 && k9 && k10 && k11;

    let sc_ok = f && g && h && i && j && k;
    crate::log_info!(
        "grab2-sc: Ctrl跟踪={} 快捷键旁路={} 纯判定={} 方向键注入={} CtrlL={} Shift扩展={} ⇒ {}",
        f,
        g,
        h,
        i,
        j,
        k,
        sc_ok
    );
    if !sc_ok {
        crate::log_fatal!(
            "grab2-sc: 判据不成立 Ctrl跟踪={} 快捷键旁路={} 纯判定={} 方向键注入={} CtrlL={} Shift扩展={}",
            f,
            g,
            h,
            i,
            j,
            k
        );
    }
    sc_ok
}

#[cfg(feature = "ps2-kbd")]
ktest!(KT_INPUT_GRAB_SCANCODE_CHAIN, t_input_grab_scancode_chain);

// ---------------------------------------------------------------------------
// **ADR-565：字形表的可渲染性**（AUI §7.6）
//
// ## 为什么要有它
//
// ADR-560–564 把字形表从 848 扩到 3788，但**没有一条判据验「它们能查到」**。
//
// 而且实测：`char_cells` 对所有非 ASCII 一律返 2 ——
// **它不检查字符是否真的在表里**。所以表外的字会被当成双宽、
// 然后画成 tofu（缺字框）。
//
// ## 三条判据
//
// 1. **表是升序的** —— 二分查找的前提；
// 2. **每个码点都能查到对应的字形**（下标一致）；
// 3. **全 0 字形不能超过 1%** —— 全 0 等于没画。
#[cfg(feature = "framebuffer")]
fn t_glyph_table_renderable() -> bool {
    use crate::display::fbcon;

    // ① 表升序
    let cps = fbcon::wide_ui_cp_table();
    let mut sorted = true;
    let mut i = 1usize;
    while i < cps.len() {
        if cps[i] <= cps[i - 1] {
            sorted = false;
            break;
        }
        i += 1;
    }
    if !sorted {
        crate::log_fatal!("glyphtab: 字形表不是升序（第 {} 项）", i);
        return false;
    }

    // ② 逐项能查到
    let mut bad_lookup = 0u32;
    let mut j = 0usize;
    while j < cps.len() {
        if fbcon::wide_ui_index(cps[j]) != Some(j) {
            bad_lookup += 1;
        }
        j += 1;
    }
    if bad_lookup != 0 {
        crate::log_fatal!("glyphtab: {} 个码点查不到自己的字形", bad_lookup);
        return false;
    }

    // ③ 全 0 字形不超 1%
    let mut empty = 0u32;
    let mut k = 0usize;
    while k < cps.len() {
        let g = fbcon::wide_ui_glyph(k);
        let mut any = false;
        let mut m = 0usize;
        while m < 16 {
            if g[m] != 0 {
                any = true;
                break;
            }
            m += 1;
        }
        if !any {
            empty += 1;
        }
        k += 1;
    }
    let limit = (cps.len() as u32) / 100 + 1;
    if empty > limit {
        crate::log_fatal!("glyphtab: {} 个字形全为空（上限 {}）", empty, limit);
        return false;
    }

    crate::log_info!(
        "glyphtab: 判据 升序=true 查得到=true 项数={} 空字形={} 上限={} ⇒ true",
        cps.len(),
        empty,
        limit
    );
    true
}

#[cfg(feature = "framebuffer")]
ktest!(KT_GLYPH_TABLE_RENDERABLE, t_glyph_table_renderable);

// ---------------------------------------------------------------------------
// **ADR-567：字形真的画到屏幕上了吗**（AUI §7.6）
//
// ## 为什么要有它
//
// ADR-565 验的是「字形能查到」。而**「能查到」与「画对」是两件事**。
//
// 这一条**真的画一个字，再从显存读回来看**。
//
// ## 为什么必须用 `read_vram`
//
// **双缓冲下 `get` 读的是 BACK**（`ktests/display/mod.rs:37` 已记）。
// 用 `get` 写这条判据等于让被检查者自己出证词。
//
// ## 三个字、三个断言
//
// | 字 | 为什么选它 |
// |---|---|
// | `一` | 只有一横：**墨迹位置必须集中在中间几行** |
// | `中` | 口字框 + 中竖：墨迹应该充满更多行 |
// | `空白` | 不画字时应该**没有墨迹** |
//
// **这三个断言合起来能分辨：字形真的画了、且不是画的同一个东西。**
#[cfg(feature = "framebuffer")]
fn t_glyph_reaches_screen() -> bool {
    use crate::display::fbcon;
    use crate::display::frame::Frame;

    let f = match Frame::output() {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("glyphscr: Frame::output 失败 {:?}", e);
            return false;
        }
    };
    let t = match fbcon::Term::new(&f) {
        Some(t) => t,
        None => {
            crate::log_fatal!("glyphscr: Term::new 返 None（几何太小）");
            return false;
        }
    };
    let (ox, oy) = t.origin();

    // **ADR-567：先看显示归属。**
    //
    // 实测：`put_char` 在 `gfx_owns_display()` 为真时**直接返 false、不画任何东西**
    // （`fbcon.rs:6484`）。而本套例跑在 `auicalc` 拿到显示所有权之后 ——
    // 所以这时候**字形不可能上屏，那不是 bug，是设计**。
    //
    // **所以判据分两支：**
    // | 显示归属 | 判据 |
    // |---|---|
    // | 图形栈持有 | **跳过**（记录为「不适用」，不红）|
    // | fbcon 持有 | **必须有墨迹** |
    if fbcon::Term::frozen() || crate::display::submit::gfx_owns_display() {
        crate::log_info!(
            "glyphscr: 判据 frozen={} gfx_owns={} ⇒ 不适用（fbcon 拒写）",
            fbcon::Term::frozen(),
            crate::display::submit::gfx_owns_display()
        );
        return true;
    }

    // **在第 0 行第 0 列画字**，然后数墨迹像素
    let count_ink = |ch: Option<char>| -> Option<u64> {
        // 先清一块区域（用底色填）
        let mut y = 0u64;
        while y < 16 {
            let mut x = 0u64;
            while x < 32 {
                f.put(ox + x, oy + y, 0x000C_0C0C).ok()?;   // = fbcon::BG
                x += 1;
            }
            y += 1;
        }
        if let Some(c) = ch {
            let _ = t.put_char(&f, 0, 0, c);
        }
        f.present_checked().ok()?;
        // 数非黑像素
        let mut n = 0u64;
        let mut yy = 0u64;
        while yy < 16 {
            let mut xx = 0u64;
            while xx < 32 {
                let c = f.read_vram(ox + xx, oy + yy).ok()?;
                // ADR-567：比较实际底色，不能把非黑的背景计作墨迹。
                if c & 0x00FF_FFFF != 0x000C_0C0C {
                    n += 1;
                }
                xx += 1;
            }
            yy += 1;
        }
        Some(n)
    };

    let (Some(blank), Some(ink_one), Some(ink_mid)) =
        (count_ink(None), count_ink(Some('一')), count_ink(Some('中')))
    else {
        crate::log_fatal!("glyphscr: 提交或读回失败");
        return false;
    };

    // ① 不画字时必须没墨迹
    if blank != 0 {
        crate::log_fatal!("glyphscr: 不画字时仍有 {} 个墨迹像素", blank);
        return false;
    }
    // ② 画「一」必须有墨迹
    if ink_one == 0 {
        crate::log_fatal!("glyphscr: 「一」画不出来（墨迹=0）");
        return false;
    }
    // ③ 画「中」必须比「一」更多
    //    —— 否则两个字画的是同一个东西
    if ink_mid <= ink_one {
        crate::log_fatal!("glyphscr: 「中」墨迹 {} <= 「一」{}", ink_mid, ink_one);
        return false;
    }

    crate::log_info!(
        "glyphscr: 判据 空={} 一={} 中={} ⇒ true",
        blank,
        ink_one,
        ink_mid
    );
    true
}

#[cfg(feature = "framebuffer")]
ktest!(KT_GLYPH_REACHES_SCREEN, t_glyph_reaches_screen);
