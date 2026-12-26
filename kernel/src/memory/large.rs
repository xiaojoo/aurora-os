//! 大对象页槽策略（ADR-867，阶段 B 第六片）。
//!
//! ## 为什么是纯函数模块
//!
//! 内核堆对 `> LARGE_MAX`（2048）的请求走页粒度大槽：槽位大小向上取整到
//! 4 KiB 页，对齐不得超过一页，单次请求不得超过窗口可用页数。这几个判据是
//! 大对象路径最容易写错、又最适合在宿主上逐格钉死的部分——因此拆成不依赖
//! `core` 以外任何东西的纯模块，由 `crates/host-large` 用 `#[path]` 直接测
//! 这一份源码（不做第二份实现）。
//!
//! 内核侧 `heap.rs` 只负责：在 `HEAP` 锁内查同页数自由表 / 从 `bump` 切页对齐
//! 槽位、必要时经 `GROW` 补映射，以及释放时把槽位挂回自由表。策略判断全部
//! 走这里。

/// 计算一个大对象请求的页槽位：返回 `(页数, 槽位字节数)`。
///
/// 判据（任一不满足返回 `None`，由调用方转成 OOM 计数）：
/// * `size == 0` 或 `page == 0` 或不支持的非 2 的幂页大小；
/// * `align` 不是 2 的幂，或 `align > page`（大对象只保证页对齐，不承诺更大对齐）；
/// * `max_pages == 0` 或向上取整后的页数超过 `max_pages`（防越出堆窗口）；
/// * 页数 × 页大小溢出（正常 `max_pages` 很小，仍显式用 `checked_mul`）。
pub fn slot_plan(size: usize, align: usize, page: usize, max_pages: usize) -> Option<(usize, usize)> {
    if size == 0 || page == 0 || !page.is_power_of_two() {
        return None;
    }
    if align == 0 || !align.is_power_of_two() || align > page {
        return None;
    }
    if max_pages == 0 {
        return None;
    }
    let pages = size.div_ceil(page);
    if pages == 0 || pages > max_pages {
        return None;
    }
    let bytes = pages.checked_mul(page)?;
    Some((pages, bytes))
}

/// 向上对齐到 `align`（要求 `align` 是非零 2 的幂）；加法溢出返回 `None`。
pub fn align_up(value: usize, align: usize) -> Option<usize> {
    if align == 0 || !align.is_power_of_two() {
        return None;
    }
    let mask = align - 1;
    value.checked_add(mask).map(|v| v & !mask)
}