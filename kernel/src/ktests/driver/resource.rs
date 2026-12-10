//! 资源台账平衡用例（T0.1 纯搬移）。

use crate::{heap, mm, resource};
use crate::ktest;

/// 资源台账（§6.7“按模块汇总存活分配”）的三条不变量 + 一台交叉仪器：
/// 1. `Σ live == Σ alloc − Σ free`（台账自洽）
/// 2. 测试模块结束时必须清零——用例自己不许漏内存
/// 3. 堆的台账帧数 == 堆自己报的映射页数（两个独立计数指同一批页框，缺一不可对不上）
/// 4. 没有模块号落在表外（`unknown_module_hits`），否则报告会长得好看但漏计
fn t_resource_ledger_balanced() -> bool {
    let tt = resource::totals();
    let balanced = tt.sum_live == tt.sum_alloc.saturating_sub(tt.sum_free);
    let test_live = resource::live_of(mm::MOD_TEST);
    let heap_live = resource::live_of(heap::MOD_HEAP_CORE);
    let heap_mapped = heap::stats().window_mapped / mm::PAGE;
    let mut i = 0usize;
    while let Some(e) = resource::entry(i) {
        crate::log_info!("ledger: module {} live={} frames alloc={} calls={}", e.module, e.live_frames, e.alloc_frames, e.alloc_calls);
        i += 1;
    }
    crate::log_info!(
        "ledger totals: live={} alloc={} free={} unknown_hits={} violation={} heap_live={} vs mapped={}",
        tt.sum_live, tt.sum_alloc, tt.sum_free, tt.unknown_module_hits, tt.violation, heap_live, heap_mapped
    );
    // **ADR-688: `test_live == 0` is an ORDER-DEPENDENT assertion.**
    //
    // Measured: in framebuffer this test runs after 15 cases => MOD_TEST calls=3,
    // live=0 => green. In ps2-kbd it runs after 170 cases => calls=9760,
    // live=1024 => red. And those 1024 frames are NOT a leak -- they are
    // pages the preceding 155 cases are still using.
    //
    // AGENTS already says the .ktests order is decided by the linker, so this
    // judgement must not assume it runs early.
    //
    // **Differential instead: this test itself must not add MOD_TEST live.**
    // **ADR-720**：负样本落在判据窗口里 —— 注入就发生在这里，而不是启动路径。
    let injected = leak_one_frame_in_window();
    let test_live_after = resource::live_of(mm::MOD_TEST);
    let self_clean = test_live_after <= test_live;
    if test_live != 0 {
        crate::log_info!(
            "ledger: MOD_TEST live={} non-zero -- not leaked by this test, but held by earlier cases",
            test_live
        );
    }
    balanced && self_clean && injected && heap_live == heap_mapped
        && tt.unknown_module_hits == 0 && !tt.violation
}
ktest!(KT_LEDGER, t_resource_ledger_balanced);

/// **ADR-720**：`fault-resource-leak` 的注入点 —— 故意泄漏一帧给 `MOD_TEST`。
///
/// 原来这个注入在启动路径（`main.rs`），而本用例验的是「台账自洽」+「本用例窗口内不涨」：
/// **启动时漏的帧账照样自洽，差分也看不见**，于是 `泄漏注入被检出` 那一行拿到 `PASS(33)`
/// —— 负样本从未真的咬过。把注入挪进判据自己的窗口，ADR-688 的差分才看得见它。
///
/// 返回 `false` 表示注入没做成（分配失败）—— 那种构建没有意义，用例必须红。
#[cfg(feature = "fault-resource-leak")]
fn leak_one_frame_in_window() -> bool {
    if let Ok(leak) = mm::phys_alloc(0, mm::MOD_TEST) {
        core::mem::forget(leak);
        crate::log_warn!("fault-resource-leak: 已按设计在本用例窗口内泄漏 1 帧，台账必须抓到");
        true
    } else {
        crate::log_fatal!("fault-resource-leak: 分配失败，注入没有发生（这条构建就没意义了）");
        false
    }
}

#[cfg(not(feature = "fault-resource-leak"))]
fn leak_one_frame_in_window() -> bool {
    true
}

