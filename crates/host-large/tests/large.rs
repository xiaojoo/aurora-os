//! 大对象页槽策略边界测试（ADR-867，阶段 B 第六片）。
//!
//! 这些用例对应内核堆大对象路径最容易写错的几格：页数向上取整、
//! `align > PAGE` 拒绝、窗口最大页数边界、页大小/对齐参数非法、以及
//! `align_up` 的溢出。纯整数运算，无 unsafe。

use host_large::large_impl::{align_up, slot_plan};

const PAGE: usize = 4096;
const MAX_PAGES: usize = 1023; // WINDOW/PAGE - 1（4 MiB 窗口留 guard 页）

#[test]
fn slot_plan_rounds_size_up_to_pages() {
    assert_eq!(slot_plan(1, 1, PAGE, MAX_PAGES), Some((1, PAGE)));
    assert_eq!(slot_plan(2048, 8, PAGE, MAX_PAGES), Some((1, PAGE)));
    assert_eq!(slot_plan(2049, 8, PAGE, MAX_PAGES), Some((1, PAGE)));
    assert_eq!(slot_plan(4096, 8, PAGE, MAX_PAGES), Some((1, PAGE)));
    assert_eq!(slot_plan(4097, 8, PAGE, MAX_PAGES), Some((2, 2 * PAGE)));
    assert_eq!(slot_plan(8192, 8, PAGE, MAX_PAGES), Some((2, 2 * PAGE)));
    assert_eq!(slot_plan(8193, 1, PAGE, MAX_PAGES), Some((3, 3 * PAGE)));
}

#[test]
fn slot_plan_enforces_max_pages_boundary() {
    let max_bytes = MAX_PAGES * PAGE;
    assert_eq!(
        slot_plan(max_bytes, 8, PAGE, MAX_PAGES),
        Some((MAX_PAGES, max_bytes))
    );
    assert_eq!(slot_plan(max_bytes + 1, 8, PAGE, MAX_PAGES), None);
    assert_eq!(slot_plan(usize::MAX, 1, PAGE, MAX_PAGES), None);
    assert_eq!(slot_plan(2049, 8, PAGE, 0), None);
}

#[test]
fn slot_plan_rejects_zero_size_and_bad_page() {
    assert_eq!(slot_plan(0, 8, PAGE, MAX_PAGES), None);
    assert_eq!(slot_plan(2049, 8, 0, MAX_PAGES), None);
    assert_eq!(slot_plan(2049, 8, 1000, MAX_PAGES), None);
    assert_eq!(slot_plan(2049, 8, 8192, MAX_PAGES), Some((1, 8192)));
}

#[test]
fn slot_plan_requires_power_of_two_align_within_page() {
    assert_eq!(slot_plan(2049, 0, PAGE, MAX_PAGES), None);
    assert_eq!(slot_plan(2049, 3, PAGE, MAX_PAGES), None);
    assert_eq!(slot_plan(2049, 6, PAGE, MAX_PAGES), None);
    assert_eq!(slot_plan(2049, 8, PAGE, MAX_PAGES), Some((1, PAGE)));
    assert_eq!(slot_plan(2049, PAGE, PAGE, MAX_PAGES), Some((1, PAGE)));
    assert_eq!(slot_plan(2049, PAGE + 1, PAGE, MAX_PAGES), None);
    assert_eq!(slot_plan(2049, PAGE * 2, PAGE, MAX_PAGES), None);
}

#[test]
fn align_up_rounds_exact_and_boundary_values() {
    assert_eq!(align_up(0, PAGE), Some(0));
    assert_eq!(align_up(1, PAGE), Some(PAGE));
    assert_eq!(align_up(PAGE, PAGE), Some(PAGE));
    assert_eq!(align_up(PAGE + 1, PAGE), Some(2 * PAGE));
    assert_eq!(align_up(8191, PAGE), Some(8192));
    assert_eq!(align_up(7, 1), Some(7));
    assert_eq!(align_up(9, 8), Some(16));
}

#[test]
fn align_up_rejects_bad_align() {
    assert_eq!(align_up(100, 0), None);
    assert_eq!(align_up(100, 3), None);
    assert_eq!(align_up(100, 6), None);
}

#[test]
fn align_up_reports_overflow() {
    assert_eq!(align_up(usize::MAX, 1), Some(usize::MAX));
    assert_eq!(align_up(usize::MAX, 4096), None);
    assert_eq!(align_up(usize::MAX - 4094, PAGE), None);
    assert_eq!(align_up(usize::MAX - 4095, PAGE), Some(usize::MAX - 4095));
}

#[test]
fn slot_plan_invariants_over_size_sweep() {
    let sizes = [1usize, 2048, 2049, 4095, 4096, 4097, 8191, 8192, 8193, 65536, MAX_PAGES * PAGE - 1, MAX_PAGES * PAGE];
    for size in sizes {
        let (pages, bytes) = slot_plan(size, 8, PAGE, MAX_PAGES).unwrap_or_else(|| panic!("size={size} 应可规划"));
        assert!(pages >= 1 && pages <= MAX_PAGES, "size={size} pages={pages}");
        assert_eq!(bytes, pages * PAGE, "size={size}");
        assert!(bytes >= size, "size={size} bytes={bytes}");
        assert!(bytes - size < PAGE, "size={size} 浪费超过一页");
    }
}