//! ADR-841：任务监视器迷你曲线/大折线的平滑与抗锯齿验收。
//!
//! 独立测试文件，避免与并行编辑器改动的 `tests.rs` 尾部互相覆盖。

use std::collections::BTreeMap;

use aui_core::Rect;
use aui_render::MemoryTarget;

use crate::{rect, Desktop};

fn render_full(d: &Desktop) -> Vec<u32> {
    let (w, h) = d.screen();
    let mut buf = vec![0u32; w as usize * h as usize];
    {
        let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
        d.render(&mut mt, rect(0, 0, w, h));
    }
    buf
}

fn open_monitor(d: &mut Desktop) {
    let r = d.dock_item_rect(3);
    let (x, y) = (r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2);
    d.on_click(x, y);
}

fn dump_ppm(path: &str, buf: &[u32], w: u16, h: u16) {
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for &p in buf {
        out.push(((p >> 16) & 0xFF) as u8);
        out.push(((p >> 8) & 0xFF) as u8);
        out.push((p & 0xFF) as u8);
    }
    let _ = std::fs::write(path, out);
}

#[test]
fn monitor_sparklines_are_antialiased_and_smooth() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CURVE_DUMP") {
        let (w, h) = d.screen();
        dump_ppm(&path, &buf, w, h);
    }

    // 进程页顶部第 5 张仪表卡（GPU）标题行右侧的 62×14 迷你趋势图。
    let card = d.monitor_proc_gauge_rect(4);
    let sr = rect(
        card.origin.x.0 + card.w.0 - 72,
        card.origin.y.0 + 3,
        62,
        14,
    );
    let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
    let mut y = sr.origin.y.0;
    while y < sr.origin.y.0 + sr.h.0 {
        let mut x = sr.origin.x.0;
        while x < sr.origin.x.0 + sr.w.0 {
            let px = buf[y as usize * 1280 + x as usize];
            *counts.entry(px).or_insert(0) += 1;
            x += 1;
        }
        y += 1;
    }
    let bg = *counts.iter().max_by_key(|(_, n)| **n).map(|(c, _)| c).unwrap();
    let full = *counts
        .keys()
        .filter(|c| **c != bg)
        .max_by_key(|c| {
            ((*c >> 16) & 0xFF) + ((*c >> 8) & 0xFF) + (*c & 0xFF)
        })
        .expect("迷你曲线区域应有亮色像素");
    let partial = counts.keys().filter(|c| **c != bg && **c != full).count();
    assert!(
        counts[&bg] > 0 && counts[&full] >= 8,
        "迷你曲线应有足够亮色主体像素: bg={:#010x} full={:#010x}",
        bg,
        full
    );
    // 旧的逐列 1×2 硬块只产生背景色与纯曲线色 2 种颜色；B 样条 + 覆盖率抗锯齿会在
    // 上下边缘生成大量中间混色（覆盖率 1..254 的渐变）。
    assert!(
        partial >= 12,
        "迷你曲线缺少抗锯齿过渡色: 仅有 {} 种中间色（旧硬块实现为 0）",
        partial
    );
}