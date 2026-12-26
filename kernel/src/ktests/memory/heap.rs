//! 内核堆分配器与锁重入用例（T0.1 纯搬移）。

use core::alloc::GlobalAlloc;

use crate::{heap, mm};
use crate::ktest;
use alloc::vec::Vec;

/// 全局分配器是否真的挂上了：直接用 `Vec`，走的就是 `AuroraGlobal`。
/// 这比单测 `try_alloc` 更实在——它证明 `alloc` 钩子被 std/alloc  machinery 调用且没走到
/// handle_alloc_error（那会变成 panic → 39，这里要求的是它正常返回）。
fn t_global_allocator_backs_vec() -> bool {
    let before = heap::stats();
    let mut v: Vec<u64> = Vec::new();
    for i in 0..64u64 {
        v.push(i * i);
    }
    let mid = heap::stats();
    let sum_ok = v.len() == 64 && v[8] == 64 && v[63] == 3969;
    let grew = mid.alloc_calls > before.alloc_calls;
    drop(v);
    let after = heap::stats();
    crate::log_info!(
        "heap vec: alloc {} -> {} -> {}, live {} -> {} -> {}",
        before.alloc_calls, mid.alloc_calls, after.alloc_calls, before.live_bytes, mid.live_bytes, after.live_bytes
    );
    // 释放后存活字节必须回到基线，否则就是分配器把内存吞了
    sum_ok && grew && after.live_bytes == before.live_bytes && after.live_count == before.live_count
}
ktest!(KT_VEC_ALLOC, t_global_allocator_backs_vec);

/// 释放后再分配同一大小类，应当复用槽位（不继续吃 bump 指针）
fn t_heap_reuses_freed_slot() -> bool {
    let l = match core::alloc::Layout::from_size_align(100, 8) {
        Ok(l) => l,
        Err(_) => return false,
    };
    let a = heap::try_alloc(l);
    let bump_after_first = heap::stats().window_used;
    let Some(p) = a else {
        crate::log_fatal!("heap try_alloc(100) failed");
        return false;
    };
    // SAFETY: p 是刚分配的 128 字节槽位
    unsafe { core::ptr::write_bytes(p, 0x5a, 100) };
    // SAFETY: 同一槽位归还，layout 与上面 alloc 时逐字相同
    unsafe { heap::AuroraGlobal.dealloc(p, l) };
    let b = heap::try_alloc(l);
    let reused = b == Some(p);
    let bump_after = heap::stats().window_used;
    crate::log_info!("heap reuse: reused={} window_used {} -> {}", reused, bump_after_first, bump_after);
    reused && bump_after == bump_after_first
}
ktest!(KT_HEAP_REUSE, t_heap_reuses_freed_slot);

/// `LARGE_MAX + 1` 走页粒度大槽（ADR-867）：首尾页已映射、内容可回读、释放后同页数
/// 槽位复用且 `window_used` 不增、存活字节/计数回基线；真正越界（`LARGE_ALLOC_MAX + 1`）
/// 与 `align > PAGE` 的请求必须显式失败并计入 OOM 计数（ADR-018）。
fn t_heap_rejects_oversize() -> bool {
    let before = heap::stats();
    let Ok(l) = core::alloc::Layout::from_size_align(heap::LARGE_MAX + 1, 8) else {
        return false;
    };
    let Some(p) = heap::try_alloc(l) else {
        crate::log_fatal!("heap large: try_alloc({}) failed", heap::LARGE_MAX + 1);
        return false;
    };
    let tail = (p as usize) + heap::LARGE_MAX;
    let head_page = (p as u64) & !(mm::PAGE as u64 - 1);
    let tail_page = (tail as u64) & !(mm::PAGE as u64 - 1);
    let mapped_ok = mm::is_mapped(head_page) && mm::is_mapped(tail_page);
    if !mapped_ok {
        crate::log_fatal!("heap large: {:#x}..{:#x} lands on unmapped page", p as usize, tail);
        return false;
    }
    // SAFETY: p 是刚交出的 LARGE_MAX+1 字节槽位，首尾页已确认映射
    unsafe {
        core::ptr::write_volatile(p, 0x5a);
        core::ptr::write_volatile(p.add(heap::LARGE_MAX), 0xa5);
    }
    // SAFETY: 同上，且读回紧接在写之后、中间没有释放
    let read_ok = unsafe {
        core::ptr::read_volatile(p) == 0x5a && core::ptr::read_volatile(p.add(heap::LARGE_MAX)) == 0xa5
    };
    let mid = heap::stats();
    // SAFETY: p 来自上面 try_alloc，layout 逐字相同
    unsafe { heap::AuroraGlobal.dealloc(p, l) };
    let freed = heap::stats();
    let second = heap::try_alloc(l);
    let reused = second == Some(p);
    let mid2 = heap::stats();
    if let Some(p2) = second {
        // SAFETY: p2 来自上面 try_alloc，layout 逐字相同
        unsafe { heap::AuroraGlobal.dealloc(p2, l) };
    }
    let after = heap::stats();

    let oom_before = after.oom_count;
    let Ok(big) = core::alloc::Layout::from_size_align(heap::LARGE_ALLOC_MAX + 1, 8) else {
        return false;
    };
    let got_big = heap::try_alloc(big);
    let oom_big = heap::stats().oom_count;
    let Ok(bad_align) = core::alloc::Layout::from_size_align(heap::LARGE_MAX + 1, mm::PAGE * 2) else {
        return false;
    };
    let got_align = heap::try_alloc(bad_align);
    let oom_align = heap::stats().oom_count;

    crate::log_info!(
        "heap large(ADR-867): mapped={} readback={} reused={} window_used {} -> {} live_bytes {} -> {} -> {} live_count {} -> {} -> {}",
        mapped_ok, read_ok, reused, before.window_used, mid.window_used, before.live_bytes, mid.live_bytes, after.live_bytes, before.live_count, mid.live_count, after.live_count
    );
    crate::log_info!(
        "heap oversize: got={} oom {} -> {}; large_align_got={} oom {} -> {}",
        got_big.is_none(), oom_before, oom_big, got_align.is_none(), oom_big, oom_align
    );
    read_ok
        && reused
        && mid.window_used >= before.window_used + mm::PAGE
        && mid2.window_used == mid.window_used
        && freed.live_bytes == before.live_bytes
        && freed.live_count == before.live_count
        && mid2.live_bytes == mid.live_bytes
        && after.live_bytes == before.live_bytes
        && after.live_count == before.live_count
        && got_big.is_none()
        && oom_big == oom_before + 1
        && got_align.is_none()
        && oom_align == oom_big + 1
}
ktest!(KT_HEAP_OVERSIZE, t_heap_rejects_oversize);

/// 交出去的每一个槽位，首尾两字节所在页都必须**真的映射过**。
///
/// 这条是 M2-b 第一版故障的复现用例：当时补映射的判据拿分配光标当映射前沿，
/// 光标恰好压在页边界上时 `need < aligned` 不成立，于是把从未映射的页发了出去，
/// 现场是写在窗口内 1.06 MiB 处的 #PF(err=0x2)。用例刻意越过预映射的 16 个 chunk，
/// 让补映射这条真路被走到——不走过它的分配器测不出这个 bug。
fn t_heap_slots_are_mapped() -> bool {
    let oom_before = heap::stats().oom_count;
    let mut held: Vec<(*mut u8, usize)> = Vec::new();
    for cls in [heap::LARGE_MAX, heap::LARGE_MAX + 1, 1024usize, 16usize] {
        let l = match core::alloc::Layout::from_size_align(cls, 8) {
            Ok(l) => l,
            Err(_) => return false,
        };
        for i in 0..40 {
            let Some(p) = heap::try_alloc(l) else {
                crate::log_fatal!("heap slots: cls={} alloc #{} failed", cls, i);
                return false;
            };
            let tail = (p as usize) + cls - 1;
            let head_page = (p as u64) & !(mm::PAGE as u64 - 1);
            let tail_page = (tail as u64) & !(mm::PAGE as u64 - 1);
            // 先问页表再写：顺序反过来时故障会先进异常处理器，
            // 现象从“一条 FAIL(35) 的用例”变成“整个构建 39”，归因难度差一个量级。
            if !mm::is_mapped(head_page) || !mm::is_mapped(tail_page) {
                crate::log_fatal!("heap slot {:#x}..{:#x} lands on unmapped page", p as usize, tail);
                return false;
            }
            // SAFETY: p 是刚交出的 cls 字节槽位，上一步已确认首尾页都在
            unsafe {
                core::ptr::write_volatile(p, 0x4c);
                core::ptr::write_volatile(p.add(cls - 1), 0x7a);
            }
            // SAFETY: 同上，且写入紧接在读回之前，中间没有释放
            let head_ok = unsafe { core::ptr::read_volatile(p) } == 0x4c;
            let tail_ok = unsafe { core::ptr::read_volatile(p.add(cls - 1)) } == 0x7a;
            if !(head_ok && tail_ok) {
                crate::log_fatal!("heap slot {:#x} read-back wrong", p as usize);
                return false;
            }
            held.push((p, cls));
        }
    }
    let st = heap::stats();
    crate::log_info!("heap slots: {} held, window used={} mapped={}", held.len(), st.window_used, st.window_mapped);
    let frontier = heap::frontier_covered();
    // 归还，别把这些槽位留在存活计数里污染后面用例的读数
    for (p, cls) in held {
        let Ok(l) = core::alloc::Layout::from_size_align(cls, 8) else {
            return false;
        };
        // SAFETY: 每个指针都来自上面那次 try_alloc，layout 与 L83 逐字相同
        unsafe { heap::AuroraGlobal.dealloc(p, l) };
    }
    frontier && st.window_mapped >= st.window_used && st.oom_count == oom_before
}
ktest!(KT_HEAP_SLOTS_MAPPED, t_heap_slots_are_mapped);

/// 故障注入（§7.1 R16）：同一上下文重复获取堆锁，必须被 `held_by` 认出并升 L4。
/// 走到注入函数内部之后就不会返回（重入被抓就是 39）；真的返回了说明检测器是假的。
#[cfg(feature = "fault-lock-reentrant")]
fn t_lock_reentry_must_escalate() -> bool {
    crate::log_warn!("fault-lock-reentrant: 按设计重复获取堆锁");
    heap::force_reentrant_lock_for_test();
    false
}
#[cfg(feature = "fault-lock-reentrant")]
ktest!(KT_LOCK_REENTRY, t_lock_reentry_must_escalate);

/// 故障注入（ADR-081 决策 4）：同一上下文重复获取 GROW(4)，必须被认出并升 L4。
#[cfg(feature = "fault-grow-reentrant")]
fn t_grow_reentry_must_escalate() -> bool {
    crate::log_warn!("fault-grow-reentrant: 按设计重复获取 GROW(4)");
    heap::force_reentrant_grow_for_test();
    false
}
#[cfg(feature = "fault-grow-reentrant")]
ktest!(KT_GROW_REENTRY, t_grow_reentry_must_escalate);

/// 故障注入（ADR-081 决策 4）：持 HEAP(10) 再取 GROW(4)，必须被锁序检测认出并升 L4。
#[cfg(feature = "fault-grow-order")]
fn t_grow_reverse_nesting_must_escalate() -> bool {
    crate::log_warn!("fault-grow-order: 按设计反向嵌套 HEAP(10) -> GROW(4)");
    heap::force_reverse_nesting_for_test();
    false
}
#[cfg(feature = "fault-grow-order")]
ktest!(KT_GROW_ORDER, t_grow_reverse_nesting_must_escalate);

