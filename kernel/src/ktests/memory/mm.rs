//! 物理页、映射与缺页探针用例（T0.1 纯搬移）。

use crate::arch::x86_64::{trap};
use crate::{mm};
use crate::ktest;

/// ADR-864：per-CPU order-0 页帧缓存自检。
/// ① 释放一帧必须进当前 CPU 缓存（`pcp_cached()>=1`）；
/// ② 下一次 order-0 分配 LIFO 拿回同一帧（缓存命中路径）；
/// ③ 该帧仍在缓存时，`phys_alloc_contig` 的全局扫描必须跳过它（否则重复分帧）；
/// ④ 清空缓存后 `free_frames` 不变、台账回基线。
fn pcp_policy_check() -> bool {
    let _ = mm::pcp_flush();
    let base = mm::free_frames();
    let live0 = crate::resource::live_of(mm::MOD_TEST);
    let a = match mm::phys_alloc(0, mm::MOD_TEST) {
        Ok(f) => f,
        Err(e) => { crate::log_fatal!("pcp: 分配 a 失败 {:?}", e); return false; }
    };
    let a_addr = a.base().0;
    drop(a);
    let cached1 = mm::pcp_cached();
    let b = match mm::phys_alloc(0, mm::MOD_TEST) {
        Ok(f) => f,
        Err(e) => { crate::log_fatal!("pcp: 分配 b 失败 {:?}", e); return false; }
    };
    let reuse = b.base().0 == a_addr;
    drop(b);
    // a 帧又回到缓存顶；从 a 的页号起找 1 页连续块，扫描器必须跳过 a 而给别的帧。
    let contig = match mm::phys_alloc_contig(1, mm::MOD_TEST, a_addr) {
        Ok(f) => f,
        Err(e) => { crate::log_fatal!("pcp: contig 分配失败 {:?}", e); return false; }
    };
    let skip_ok = contig.base().0 != a_addr;
    drop(contig);
    let cached2 = mm::pcp_cached();
    let flushed = mm::pcp_flush();
    let after = mm::free_frames();
    let live_back = crate::resource::live_of(mm::MOD_TEST) == live0;
    crate::log_info!(
        "pcp(ADR-864): frame={:#x} 释放后缓存={} LIFO同帧={} 扫描跳过缓存={} 清空前缓存={} 清出={} 回基线={} 台账回基线={}",
        a_addr / mm::PAGE as u64, cached1, reuse, skip_ok, cached2, flushed, after == base, live_back);
    cached1 >= 1 && reuse && skip_ok && cached2 >= 1 && flushed >= 1 && after == base && live_back
}

/// 分配-释放是否真的回到基线（不比对基线就等于没测）
fn t_alloc_free_returns_frames() -> bool {
    let base = mm::free_frames();
    let f = match mm::phys_alloc(0, mm::MOD_TEST) {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("phys_alloc failed: {:?}", e);
            return false;
        }
    };
    let after_alloc = mm::free_frames();
    let addr = f.base().0;
    drop(f);
    let after_free = mm::free_frames();
    crate::log_info!("alloc/free: base={} alloc={} free={} frame={:#x}", base, after_alloc, after_free, addr);
    // 释放后该帧被毒化成 0xa5，读回来才说明“释放”真的发生了
    let poisoned = {
        // SAFETY: addr 来自分配器且在 max_phys 内，HHDM 覆盖全部物理内存
        let p = mm::hhdm() + addr;
        let v = unsafe { core::ptr::read_volatile(p as *const u8) };
        v == 0xa5
    };
    let pcp_ok = pcp_policy_check();
    crate::log_info!("alloc/free: pcp={}", pcp_ok);
    base > after_alloc && after_free == base && poisoned && pcp_ok
}
ktest!(KT_ALLOC_FREE, t_alloc_free_returns_frames);

/// P1b（ADR-063）：FrameInfo 接管分配/释放后，多规格连续帧的分配-释放必须回基线，
/// 且台账 Σlive==Σalloc−Σfree 不变量不破坏。这是"位图→refcnt 独占行为等价"的见证：
/// 单帧那条（KT_ALLOC_FREE）只测 order 0，这里覆盖 order 0..=3（1/2/4/8 帧连续）。
/// 反空转：alloc 必须真的减少 free（base>after），否则"释放回基线"可能是常量真。
fn t_frame_info_alloc_free_equivalence() -> bool {
    let base = mm::free_frames();
    let live0 = crate::resource::live_of(mm::MOD_TEST);
    let mut ok = true;
    let mut detail = [0u64; 4];
    for order in 0u8..4 {
        let n = 1usize << order;
        let f = match mm::phys_alloc(order, mm::MOD_TEST) {
            Ok(f) => f,
            Err(e) => {
                crate::log_fatal!("frame_info 等价: order {} 分配失败 {:?}", order, e);
                ok = false;
                break;
            }
        };
        let after_alloc = mm::free_frames();
        drop(f);
        let after_free = mm::free_frames();
        detail[order as usize] = after_free as u64;
        if !(after_alloc == base - n && after_free == base) {
            crate::log_fatal!("frame_info 等价: order {} alloc={} free={} base={} 不回基线", order, after_alloc, after_free, base);
            ok = false;
        }
    }
    let t = crate::resource::totals();
    let live_back = crate::resource::live_of(mm::MOD_TEST) == live0;
    let ledger_ok = t.sum_live == t.sum_alloc - t.sum_free && !t.violation;
    crate::log_info!(
        "frame_info 等价(P1b): base={} 各order释放回={} live回基线={} 台账live={} alloc={} free={} 不变量={}",
        base, detail[0], live_back, t.sum_live, t.sum_alloc, t.sum_free, ledger_ok);
    ok && live_back && ledger_ok && base > 0
}
ktest!(KT_FRAME_INFO_EQUIV, t_frame_info_alloc_free_equivalence);

/// P1c（ADR-063）：共享帧 N 次 get、N 次 put 才归还，多一次 put 判 DoubleFree。
/// 这是"refcnt 驱动归还时机"的直接见证（P1b 等价用例只证 free_frames 记账，不证这个）：
/// ① 分配独占帧（refcnt 1）；② frame_get N 次（refcnt 1+N）；③ 丢独占主人——refcnt>1 不归还；
/// ④ 逐个丢共享凭证，前 N-1 个不归还、**最后一个才归还**（free_frames 此刻才 +1）；
/// ⑤ 再 put 一次 ⇒ DoubleFree。反空转：get 之后、最后一个 put 之前 free_frames 必须不动。
fn t_frame_refcount_get_put() -> bool {
    const N: usize = 3;
    let base = mm::free_frames();
    let live0 = crate::resource::live_of(mm::MOD_TEST);
    let f = match mm::phys_alloc(0, mm::MOD_TEST) {
        Ok(f) => f,
        Err(e) => { crate::log_fatal!("refcount: 分配失败 {:?}", e); return false; }
    };
    let frame = f.base().0 / mm::PAGE as u64;
    let after_alloc = mm::free_frames();
    let mut shares: [Option<mm::SharedFrame>; N] = core::array::from_fn(|_| None);
    for s in shares.iter_mut() {
        *s = Some(mm::frame_get(frame));
    }
    drop(f); // 独占主人放手：refcnt 1+N -> N，仍 >0，不归还
    let after_owner_drop = mm::free_frames();
    let mut mid_ok = true;
    for i in 0..N {
        drop(shares[i].take());
        let now = mm::free_frames();
        let expect = if i == N - 1 { base } else { after_alloc };
        if now != expect {
            crate::log_fatal!("refcount: 第 {} 个 put 后 free={} 期望 {}", i, now, expect);
            mid_ok = false;
        }
    }
    let extra = mm::frame_put(frame); // 已归还，再 put 必须 DoubleFree
    let live_back = crate::resource::live_of(mm::MOD_TEST) == live0;
    crate::log_info!(
        "refcount(P1c): N={} base={} alloc后={} 主人放手后={} 最后put回基线={} 多put={:?} live回基线={}",
        N, base, after_alloc, after_owner_drop, mm::free_frames() == base, extra, live_back);
    after_alloc == base - 1 && after_owner_drop == after_alloc && mid_ok
        && mm::free_frames() == base && extra == Err(mm::MmError::DoubleFree) && live_back
}
ktest!(KT_FRAME_REFCOUNT, t_frame_refcount_get_put);

/// P2（ADR-064）：KBuf 大块分配验收。9 档（64KiB–16MiB，2 的幂）逐档：
/// new→清零见证（写前首末字节 0）→写满 u64 图案→读回逐字同→drop→free_frames 与台账 live 回基线。
/// 反空转：alloc 后 free_frames 必须减少。new(0) 必须拒绝。写满/读回用 u64 字（8× 于逐字节，
/// 各档都是 8 的倍数无尾字节），图案覆盖每一字节，等价"写满读回逐字节同"。
fn t_kbuf_large_alloc() -> bool {
    if mm::KBuf::new(0, mm::MOD_TEST).is_ok() {
        crate::log_fatal!("kbuf: new(0) 居然成功");
        return false;
    }
    const PAT: u64 = 0x0123_4567_89ab_cdef;
    let pb = PAT.to_le_bytes();
    let sizes = [64 * 1024, 128 * 1024, 256 * 1024, 512 * 1024, 1024 * 1024,
        2 * 1024 * 1024, 4 * 1024 * 1024, 8 * 1024 * 1024, 16 * 1024 * 1024];
    let mut base_ok = true;
    let mut zero_ok = true;
    let mut content_ok = true;
    for &sz in sizes.iter() {
        let base = mm::free_frames();
        let live0 = crate::resource::live_of(mm::MOD_TEST);
        let mut buf = match mm::KBuf::new(sz, mm::MOD_TEST) {
            Ok(b) => b,
            Err(e) => { crate::log_fatal!("kbuf: {}KiB 分配失败 {:?}", sz / 1024, e); base_ok = false; break; }
        };
        let after_alloc = mm::free_frames();
        if buf.as_slice()[0] != 0 || buf.as_slice()[sz - 1] != 0 {
            zero_ok = false;
        }
        for c in buf.as_mut_slice().chunks_exact_mut(8) {
            c.copy_from_slice(&pb);
        }
        for c in buf.as_slice().chunks_exact(8) {
            if c != pb { content_ok = false; break; }
        }
        drop(buf);
        let after_free = mm::free_frames();
        let live_back = crate::resource::live_of(mm::MOD_TEST) == live0;
        if !(after_alloc < base && after_free == base && live_back) {
            crate::log_fatal!("kbuf: {}KiB 不回基线 base={} alloc={} free={} live回={}",
                sz / 1024, base, after_alloc, after_free, live_back);
            base_ok = false;
        }
    }
    crate::log_info!("kbuf(P2): 9档64KiB-16MiB 回基线={} 清零={} 写满读回={}", base_ok, zero_ok, content_ok);
    base_ok && zero_ok && content_ok
}
ktest!(KT_KBUF_LARGE, t_kbuf_large_alloc);

/// P3（ADR-065）：VA 区间表扩容 + 空闲位图。分配 100 段 1 页 VA（**> 旧容量 80**，证扩容到 256），
/// reservation_count 应 +100；逐段 release_va 回基线、va_released +100。
/// 旧 80 容量下第 81 段会表满 L4 停机——所以这条用例在改前必停机，是扩容的直接见证。
/// 位图作占用唯一真相：register 漏置位 ⇒ count 不涨/释放找不到槽 ⇒ 红（负样本）。
fn t_va_interval_table() -> bool {
    const N: usize = 100;
    let base = mm::reservation_count();
    let rel0 = mm::va_released();
    let mut vas = [0u64; N];
    let mut alloc_ok = true;
    for i in 0..N {
        match mm::alloc_va_range(1) {
            Some(v) => vas[i] = v.0,
            None => { crate::log_fatal!("va区间表: 第 {} 段分配失败", i); alloc_ok = false; break; }
        }
    }
    let after_alloc = mm::reservation_count();
    let mut release_ok = true;
    for i in 0..N {
        if vas[i] != 0 && !mm::release_va(vas[i]) {
            crate::log_fatal!("va区间表: 第 {} 段释放失败 base={:#x}", i, vas[i]);
            release_ok = false;
        }
    }
    let after_release = mm::reservation_count();
    let rel1 = mm::va_released();
    crate::log_info!(
        "va区间表(P3): N={} base={} alloc后={} release后={} 分配成={} 释放成={} released {}->{}",
        N, base, after_alloc, after_release, alloc_ok, release_ok, rel0, rel1);
    alloc_ok && release_ok && after_alloc == base + N && after_release == base
        && rel1 >= rel0 + N as u64
}
ktest!(KT_VA_INTERVAL, t_va_interval_table);

/// 映射 -> 写入 -> 读回 -> 解映射，且所有权随 Mapping 归还（§6.3 R13）
fn t_map_write_unmap() -> bool {
    const MAGIC: u64 = 0x5176_0dae_1234_beef;
    let va = match mm::alloc_va_range(1) {
        Some(v) => v,
        None => {
            crate::log_fatal!("no unmapped range for map test");
            return false;
        }
    };
    let base_free = mm::free_frames();
    let frames = match mm::phys_alloc(0, mm::MOD_TEST) {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("map test alloc failed: {:?}", e);
            return false;
        }
    };
    let m = match mm::map(va, frames, mm::PageFlags::RW) {
        Ok(m) => m,
        Err(e) => {
            crate::log_fatal!("map failed: {:?}", e);
            return false;
        }
    };
    // SAFETY: m.virt() 刚建立的映射，页框来自分配器
    unsafe { core::ptr::write_volatile(m.virt().0 as *mut u64, MAGIC) };
    // SAFETY: 同上
    let got = unsafe { core::ptr::read_volatile(m.virt().0 as *mut u64) };
    let mapped_before = mm::is_mapped(m.virt().0);
    let after_alloc = mm::free_frames();
    let virt = m.virt();
    drop(m); // Mapping::drop -> unmap，然后 OwnedFrames::drop -> 释放
    // 端到端不变量：**数据页**必须归还；解映射后映射必须消失。
    // 注意 map() 建叶子表时会按 create=true 要一整页当页表页，那一页是长期占用，
    // 不该在 unmap 时回来（实测 base=128991 -> after_alloc=128989，正是数据页 + 页表页各一）。
    // 因此这里比的是 after_alloc + 1，而不是 base_free——第一版断言写成后者是错的。
    let ok = got == MAGIC && mapped_before && !mm::is_mapped(virt.0) && mm::free_frames() == after_alloc + 1;
    if !ok {
        crate::log_fatal!(
            "map/unmap wrong: got={:#x} mapped_before={} mapped_after={} free base={} after_alloc={} final={}",
            got,
            mapped_before,
            mm::is_mapped(virt.0),
            base_free,
            after_alloc,
            mm::free_frames()
        );
    }
    ok
}
ktest!(KT_MAP_UNMAP, t_map_write_unmap);

/// 一段 VA 保留拆成 2+1 两条映射：第一条 drop 只应推迟放手，第二条必须归还保留与三帧。
fn t_va_reservation_split_drop() -> bool {
    let va = match mm::alloc_va_range(3) {
        Some(v) => v,
        None => {
            crate::log_fatal!("va-split: 三段 VA 分不出来");
            return false;
        }
    };
    let f2 = match mm::phys_alloc(1, mm::MOD_TEST) {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("va-split: 两帧块分不出来 {:?}", e);
            return false;
        }
    };
    let m2 = match mm::map(va, f2, mm::PageFlags::RW) {
        Ok(m) => m,
        Err(e) => {
            crate::log_fatal!("va-split: 前两页映不上 {:?}", e);
            return false;
        }
    };
    let f1 = match mm::phys_alloc(0, mm::MOD_TEST) {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("va-split: 第三帧分不出来 {:?}", e);
            return false;
        }
    };
    let tail = mm::VirtAddr(va.0 + 2 * mm::PAGE as u64);
    let m1 = match mm::map(tail, f1, mm::PageFlags::RW) {
        Ok(m) => m,
        Err(e) => {
            crate::log_fatal!("va-split: 第三页映不上 {:?}", e);
            return false;
        }
    };
    let after_alloc = mm::free_frames();
    let reserved_before = mm::is_reserved(va.0);
    drop(m2);
    let deferred = mm::is_reserved(va.0) && mm::is_mapped(tail.0);
    drop(m1);
    let released = !mm::is_reserved(va.0)
        && !mm::is_mapped(va.0)
        && !mm::is_mapped(va.0 + mm::PAGE as u64)
        && !mm::is_mapped(tail.0);
    let frames_back = mm::free_frames() == after_alloc + 3;
    let ok = reserved_before && deferred && released && frames_back;
    crate::log_info!(
        "va-split: 初始保留={} 首drop推迟={} 次drop归还={} 三帧归还={} ⇒ {}",
        reserved_before, deferred, released, frames_back, ok
    );
    ok
}
ktest!(KT_VA_RESERVATION_SPLIT_DROP, t_va_reservation_split_drop);

/// guard page：只映射第二页，第一页必须仍未映射且访问它要能取到异常。
/// 这是 M1 时我在 §5.2 注释里承认“还没有 guard page”的那一项。
fn t_guard_page_blocks_access() -> bool {
    let va = match mm::alloc_va_range(2) {
        Some(v) => v,
        None => {
            crate::log_fatal!("no unmapped range for guard test");
            return false;
        }
    };
    let frames = match mm::phys_alloc(1, mm::MOD_STACK) {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("guard test alloc failed: {:?}", e);
            return false;
        }
    };
    // 只映射高地址那一页，低地址那页留作 guard
    let stack_va = mm::VirtAddr(va.0 + 4096);
    let m = match mm::map(stack_va, frames, mm::PageFlags::RW) {
        Ok(m) => m,
        Err(e) => {
            crate::log_fatal!("guard map failed: {:?}", e);
            return false;
        }
    };
    let guard = stack_va.0 - 4096;
    let stack_faults = trap::probe_page_fault(stack_va.0).is_some();
    let guard_faults = trap::probe_page_fault(guard).is_some();
    drop(m);
    crate::log_info!("guard: mapped_page_faulted={} guard_page_faulted={}", stack_faults, guard_faults);
    // 映射页不该故障，guard 页必须故障
    !stack_faults && guard_faults
}
ktest!(KT_GUARD_PAGE, t_guard_page_blocks_access);

/// W^X 在构造层面不可表达。**这只测 API**，硬件强制要等 M4 的执行路径探针，
/// 不把前者说成后者。
fn t_wx_construction_rejected() -> bool {
    mm::PageFlags::new(true, true, false) == Err(mm::MmError::WxViolation)
        && mm::PageFlags::new(true, false, false).is_ok()
}
ktest!(KT_WX_API, t_wx_construction_rejected);

/// 2 MiB 大页覆盖的 VA 里铺 4 KiB 叶子必须被**拒绝**（`HugeConflict`）。
///
/// 加这条的用例而不是只改 `walk_leaf`：修之前它会直接钻进大页表项，把那块**数据帧**
/// 当成下一级页表——`set_leaf` 检查的是叶子位，看不见大页父项的冲突，于是“映射成功”，
/// 而翻译仍然是那个大页。HHDM 尾部按 2 MiB 对齐铺大页，未对齐的物理上界正好被这样盖住，
/// 所以这不是假想路径。断言里有三条是"没留下痕迹"：不新增页表页、不计入 map_calls、
/// 物理页随 Drop 归还。
fn t_map_refused_inside_huge_page() -> bool {
    let va = mm::VirtAddr(mm::hhdm() + mm::PAGE as u64);
    if !mm::is_mapped(va.0) {
        crate::log_fatal!("huge probe va {:#x} is not mapped; 用例前提不成立", va.0);
        return false;
    }
    let before = mm::counters();
    let free_before = mm::free_frames();
    let frames = match mm::phys_alloc(0, mm::MOD_TEST) {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("huge probe alloc failed: {:?}", e);
            return false;
        }
    };
    let err = mm::map(va, frames, mm::PageFlags::RW).err();
    let after = mm::counters();
    let back = mm::free_frames() == free_before;
    let no_table = after.page_table_pages == before.page_table_pages;
    let no_call = after.map_calls == before.map_calls;
    let still_mapped = mm::is_mapped(va.0);
    crate::log_info!(
        "huge conflict: err={:?} frames_back={} no_new_table={} no_map_call={} hhdm_alias_still_mapped={}",
        err, back, no_table, no_call, still_mapped
    );
    err == Some(mm::MmError::HugeConflict) && back && no_table && no_call && still_mapped
}
ktest!(KT_HUGE_CONFLICT, t_map_refused_inside_huge_page);

/// 重复释放必须升 L4（退出码 39）。只在注入构建里存在，与 negative-probe 同构。
#[cfg(feature = "fault-double-free")]
fn t_double_free_must_escalate() -> bool {
    crate::log_warn!("fault-double-free: 这条用例按设计触发一次重复释放");
    mm::force_double_free_for_test()
}
#[cfg(feature = "fault-double-free")]
ktest!(KT_DOUBLE_FREE, t_double_free_must_escalate);

/// 共享帧多 put 必须升 L4（退出码 39）。只在 fault-put-double-free 注入构建里存在（P1c）。
#[cfg(feature = "fault-put-double-free")]
fn t_put_double_free_must_escalate() -> bool {
    crate::log_warn!("fault-put-double-free: 这条用例按设计对已归还的共享帧再 put 一次");
    mm::force_put_double_free_for_test()
}
#[cfg(feature = "fault-put-double-free")]
ktest!(KT_PUT_DOUBLE_FREE, t_put_double_free_must_escalate);

/// P4（ADR-066）：split_huge 翻译等价 + 幂等 + 拆后块内 map + 跨别名金丝雀双向。
/// 被测块不写死地址：phys_alloc(9) 交出的 2MiB 对齐全自由块即被测块（前提自证）。
/// 旧翻译（大页）逐页写金丝雀 → 拆分 → 新翻译（PT）逐页读回 + 权限相等 + phys_of 对账；
/// 反向由"新 VA 写 / 该帧 HHDM 别名读"及反向两格充当（旧翻译在时间上互斥，ADR-066 已记）。
/// fault-split-oom 下走 OOM 分支：失败必须原大页原样、台账与 free_frames 回基线。
fn t_split_huge() -> bool {
    const MAGIC: u64 = 0x9E37_79B9_7F4A_7C15;
    let f_base = mm::free_frames();
    let frames = match mm::phys_alloc(9, mm::MOD_TEST) {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("split: 前提 phys_alloc(9) 失败 {:?}", e);
            return false;
        }
    };
    let base_phys = frames.base().0;
    let va0 = mm::VirtAddr(base_phys + mm::hhdm());
    let eff0 = match mm::effective_flags(va0.0) {
        Some(f) if f.levels == 3 => f,
        other => {
            crate::log_fatal!("split: 前提失效，块不是大页 eff={:?}", other);
            return false;
        }
    };
    // 旧翻译写金丝雀（帧归本用例独占，HHDM 直写安全）
    for k in 0..512u64 {
        // SAFETY: va0+k*PAGE 落在本用例 phys_alloc(9) 独占的块内，HHDM 覆盖，u64 对齐
        unsafe { core::ptr::write_volatile((va0.0 + k * mm::PAGE as u64) as *mut u64, MAGIC ^ k) };
    }
    if cfg!(feature = "fault-split-oom") {
        let c0 = mm::counters();
        let f0 = mm::free_frames();
        let live0 = crate::resource::live_of(mm::MOD_BOOT);
        let err = mm::split_huge(va0).err();
        let eff1 = mm::effective_flags(va0.0);
        // SAFETY: 同金丝雀写入，块仍归本用例独占
        let canary = unsafe { core::ptr::read_volatile(va0.0 as *const u64) };
        let intact = err == Some(mm::MmError::OutOfMemory)
            && mm::is_mapped(va0.0)
            && eff1.map_or(false, |f| f.levels == 3 && f == eff0)
            && canary == MAGIC;
        let c1 = mm::counters();
        let back = mm::free_frames() == f0
            && c1.page_table_pages == c0.page_table_pages
            && crate::resource::live_of(mm::MOD_BOOT) == live0;
        drop(frames);
        let back = back && mm::free_frames() == f_base;
        let t = crate::resource::totals();
        crate::log_info!(
            "split OOM(P4): err={:?} 原样={} 回基线={}",
            err.map_or(mm::MmError::NotInit, |e| e),
            intact, back && t.sum_live == t.sum_alloc - t.sum_free && !t.violation);
        return intact && back && t.sum_live == t.sum_alloc - t.sum_free && !t.violation;
    }
    let c0 = mm::counters();
    let f0 = mm::free_frames();
    let sd0 = mm::shootdown_stats();
    let boot0 = crate::resource::live_of(mm::MOD_BOOT);
    // 用块内非基址 VA 调用，证"任意块内 VA"语义
    if mm::split_huge(mm::VirtAddr(va0.0 + 7 * mm::PAGE as u64)).is_err() {
        crate::log_fatal!("split: split_huge 返回 Err");
        return false;
    }
    let c1 = mm::counters();
    let f1 = mm::free_frames();
    let sd1 = mm::shootdown_stats();
    let me = crate::arch::x86_64::cpu::self_slot();
    let mut acks_ok = sd1.timeouts == sd0.timeouts;
    for s2 in 0..crate::arch::x86_64::cpu::MAX_CPUS {
        if s2 != me && crate::arch::x86_64::cpu::is_online(s2) {
            acks_ok &= sd1.acks[s2] == sd0.acks[s2] + 1 && sd1.invlpg[s2] == sd0.invlpg[s2] + 1;
        }
    }
    let mut equiv = true;
    let mut canary = true;
    for k in 0..512u64 {
        let va = va0.0 + k * mm::PAGE as u64;
        // SAFETY: 拆分后该 VA 经 PT 翻译到本用例独占块的第 k 页，u64 对齐
        let got = unsafe { core::ptr::read_volatile(va as *const u64) };
        canary &= got == MAGIC ^ k;
        let eff = mm::effective_flags(va);
        equiv &= eff.map_or(false, |f| f.levels == 4
            && f.user == eff0.user && f.writable == eff0.writable && f.executable == eff0.executable);
        equiv &= mm::phys_of(va) == Some(base_phys + k * mm::PAGE as u64);
    }
    // 幂等：再拆一次所有计数不动
    let idem = mm::split_huge(va0).is_ok();
    let c2 = mm::counters();
    let f2 = mm::free_frames();
    let sd2 = mm::shootdown_stats();
    let idem = idem && c2.page_table_pages == c1.page_table_pages && f2 == f1
        && sd2.requests == sd1.requests;
    // 验收 b + 跨别名：在 HHDM 最后一个大页块的**尾页**（>= max_phys、非 RAM）上做。
    // 发现约束（ADR-066 落地记录）：unmap 清掉 RAM 帧的 HHDM 别名后，该帧若再走
    // fi_final_free，毒化经 HHDM 直写会踩缺失叶子 ⇒ ring0 #PF。尾页在 PMM 覆盖外，
    // 清它无害；P5 的 unmap 只作用于用户窗口 VA（非 HHDM 别名），同由此约束解释。
    // **ADR-453**：用 HHDM 大页的实际末尾，而不是 `max_phys`。
    //
    // 实测（ADR-453）：用 `max_phys` 取整算出来的块**压根没被大页覆盖**，
    // 因为建设代码（`:1113`）用的是 `align_up(map_top, LARGE_PAGE)`，而 `map_top` ≠ `max_phys`。
    const SPLIT_HUGE: u64 = 2 * 1024 * 1024;
    let block_base = mm::hhdm_huge_end() - SPLIT_HUGE;
    let tail = mm::VirtAddr(mm::hhdm() + block_base + SPLIT_HUGE - mm::PAGE as u64);
    let probe = match mm::phys_alloc(0, mm::MOD_TEST) {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("split: 尾页探针帧分配失败 {:?}", e);
            return false;
        }
    };
    // 不拆仍 HugeConflict（该块自己的旧负样本格）
    if mm::map(tail, probe, mm::PageFlags::RW).err() != Some(mm::MmError::HugeConflict) {
        crate::log_fatal!("split: 前提失效，尾页不在大页内（map 未报 HugeConflict）");
        return false;
    }
    if mm::split_huge(tail).is_err() {
        crate::log_fatal!("split: 尾块拆分失败");
        return false;
    }
    let sd_f = mm::shootdown_stats();
    mm::unmap(tail, 1);
    let nf = match mm::phys_alloc(0, mm::MOD_TEST) {
        Ok(f) => f,
        Err(e) => {
            crate::log_fatal!("split: 跨别名帧分配失败 {:?}", e);
            return false;
        }
    };
    let nf_phys = nf.base().0;
    let alias = nf_phys + mm::hhdm();
    let m = match mm::map(tail, nf, mm::PageFlags::RW) {
        Ok(m) => m,
        Err(e) => {
            crate::log_fatal!("split: 拆后块内 map 仍失败 {:?}", e);
            return false;
        }
    };
    // SAFETY: m.virt() 与 alias 是同一物理帧（nf_phys）的两个别名，均页对齐、归本用例独占
    let cross = unsafe {
        core::ptr::write_volatile(m.virt().0 as *mut u64, MAGIC ^ 0xAA);
        let r1 = core::ptr::read_volatile(alias as *const u64);
        core::ptr::write_volatile(alias as *mut u64, MAGIC ^ 0xBB);
        let r2 = core::ptr::read_volatile(m.virt().0 as *const u64);
        r1 == MAGIC ^ 0xAA && r2 == MAGIC ^ 0xBB
    };
    let mut acks_f_ok = sd_f.timeouts == sd1.timeouts;
    for s2 in 0..crate::arch::x86_64::cpu::MAX_CPUS {
        if s2 != me && crate::arch::x86_64::cpu::is_online(s2) {
            acks_f_ok &= sd_f.acks[s2] == sd1.acks[s2] + 1 && sd_f.invlpg[s2] == sd1.invlpg[s2] + 1;
        }
    }
    drop(m);
    drop(frames);
    let f3 = mm::free_frames();
    let t = crate::resource::totals();
    let perm_pt = f_base - f3;
    let req_delta = sd_f.requests - sd0.requests;
    let ledger_ok = crate::resource::live_of(mm::MOD_BOOT) == boot0 + 2
        && t.sum_live == t.sum_alloc - t.sum_free && !t.violation;
    crate::log_info!(
        "split(P4): 等价={} 金丝雀={} 跨别名={} 幂等={} map成功={} 永久PT={} requests增量={}",
        equiv && acks_ok && acks_f_ok, canary, cross, idem, true, perm_pt, req_delta);
    equiv && canary && cross && idem && acks_ok && acks_f_ok && ledger_ok
        && perm_pt == 2 && req_delta == 2
        && f1 == f0 - 1 && c1.page_table_pages == c0.page_table_pages + 1
        && c1.map_calls == c0.map_calls
}
ktest!(KT_SPLIT_HUGE, t_split_huge);

/// P4（ADR-066）：map_hole 高地址 UC 窗口。单属性（HHDM 无别名 + 生效位）、覆盖内拒、
/// usable 拒、往返回基线；leaf 原始值打出，宿主机按 PAT 规则独立重算对账。
fn t_map_hole() -> bool {
    // **ADR-454**：运行时挑选合法的 `pa`，不再硬编码 `0xFEC0_0000`。
    //
    // 原写硬编码的 q35 IOAPIC 地址，在 512 MiB 机器上合法；
    // 但 8 GiB 机器上 HHDM 覆盖到 10 GiB ⇒ 该地址不再合法（ADR-452 实测）。
    // **判据不能假设机器大小。**
    let Some(pa) = mm::pick_map_hole_pa(2) else {
        // **真找不到才跳过**（极端内存布局）。
        crate::log_warn!("map_hole: 找不到合法 pa ⇒ 本机跳过");
        return true;
    };
    let mh = match mm::map_hole(pa, 2) {
        Ok(m) => m,
        Err(e) => {
            crate::log_fatal!("map_hole: 建映射失败 {:?}", e);
            return false;
        }
    };
    let va = mh.virt();
    let eff = mm::effective_flags(va.0);
    let single = !mm::is_mapped(mm::hhdm() + pa)
        && eff.map_or(false, |f| !f.user && f.writable && !f.executable && f.levels == 4);
    let leaf = mm::leaf_value(va.0).unwrap_or(0);
    let reserved = mm::is_reserved(va.0);
    drop(mh);
    // 只核对这次映射的所有权；全局 reservation/free_frames 会被 AP 工人的并发分配打噪声。
    let reserved_after = mm::is_reserved(va.0);
    let leaf_after = mm::leaf_value(va.0);
    let rt_a = reserved;
    let rt_b = !reserved_after;
    let rt_c = leaf_after.is_none();
    let rt_d = !mm::is_mapped(va.0);
    let roundtrip = rt_a && rt_b && rt_c && rt_d;
    // 拒绝格：扫内存映射找 usable 基址与"覆盖内非 usable"基址，不写死本机布局
    let mut pa_usable = None;
    let mut pa_cov = None;
    for i in 0..mm::region_count() {
        let Some(r) = mm::region(i) else { break };
        let b = (r.base + mm::PAGE as u64 - 1) & !(mm::PAGE as u64 - 1);
        if b >= r.base + r.length {
            continue;
        }
        if r.usable && pa_usable.is_none() {
            pa_usable = Some(b);
        }
        if !r.usable && pa_cov.is_none() && mm::is_mapped(mm::hhdm() + b) {
            pa_cov = Some(b);
        }
    }
    let rej_usable = pa_usable.map_or(false, |p| mm::map_hole(p, 1).err() == Some(mm::MmError::InvalidAddress));
    let rej_cov = pa_cov.map_or(false, |p| mm::map_hole(p, 1).err() == Some(mm::MmError::Unsupported));
    let rej_zero = mm::map_hole(pa, 0).err() == Some(mm::MmError::InvalidAddress);
    // 四个子条件分开打（ADR-178）：只打合成值，红了还是不知道是哪一项。
    crate::log_info!(
        "map_hole(P4): 单属性={} 拒覆盖={} 拒usable={} 往返={} (a已登记={} b已放手={} c叶已清={} d未映射={}) pa={:#x} leaf={:#x}",
        single, rej_cov, rej_usable, roundtrip, rt_a, rt_b, rt_c, rt_d, pa, leaf);
    single && rej_cov && rej_usable && roundtrip && rej_zero && leaf != 0
}
ktest!(KT_MAP_HOLE, t_map_hole);

// ---- ADR-070（W3 P1）AddressSpace：能建、能切、能销 ----
//
// 六格：A1 内核半区逐项相等（含属性位）；A2 CR3 只在不同才写（同 AS 连切 N 次=0、
// 跨 AS 一次=1）；A3 销毁回基线（as_pt_live / free_frames / MOD_AS_PT 台账 / 表计数）；
// 前提格（进来时 aspace_count=0）；用户半区为空；A6 冻结闸（有 AS 时 map_hole 拒绝）。
// 负样本（落地时各跑一遍）：半复制 ⇒ A1 红；去掉"不同才写"的门 ⇒ A2 红；
// 不还表页 ⇒ A3 红。三条都要实测，没跑过的不算证据。

fn t_aspace_create_switch_destroy() -> bool {
    // 前提：进来时没有别的 AS（.ktests 顺序由链接器定，不能假设有别人替我清场）
    let n0 = mm::aspace_count();
    if n0 != 0 {
        crate::log_fatal!("aspace: 前提失效，进来时已有 {} 个 AS", n0);
        return false;
    }
    let c0 = mm::counters();
    let f0 = mm::free_frames();
    let led0 = crate::resource::live_of(mm::MOD_AS_PT);

    let h = match mm::aspace_new() {
        Some(h) => h,
        None => {
            crate::log_fatal!("aspace: 建不起来");
            return false;
        }
    };
    // A1：内核半区 256 项逐项相等（含缓存属性位）；用户半区 0 个 present
    let a1 = h.kernel_half_matches();
    let user0 = h.user_half_present();
    let pml4 = match h.pml4() {
        Some(p) => p,
        None => {
            crate::log_fatal!("aspace: 读不回 PML4");
            return false;
        }
    };

    // A2：切过去（真的写一次）→ 同 AS 连切 8 次（一次都不许写）→ 切回来（再写一次）
    // 切换期间跑的是**内核代码**（本用例自己），这正是"内核半区等价"的意义：
    // 不等价的话第一条指令就取不到，根本走不到读数行。
    let me = crate::arch::x86_64::cpu::self_slot();
    let w_cross = unsafe { mm::aspace_switch(pml4, me, Some(h.slot())) };
    let mut same_writes = 0usize;
    for _ in 0..8 {
        if unsafe { mm::aspace_switch(pml4, me, Some(h.slot())) } {
            same_writes += 1;
        }
    }
    // 在新 AS 上读一次自己的内核数据（证明确实在那个表上跑了一段）
    let alive_on_aspace = mm::is_ready() && mm::free_frames() > 0;
    let w_back = unsafe { mm::aspace_switch_kernel(me) };
    let c1 = mm::counters();
    let a2 = w_cross && same_writes == 0 && w_back
        && c1.cr3_writes == c0.cr3_writes + 2 && alive_on_aspace;

    // A6：有这个 AS 在，map_hole 必须拒绝（内核半区冻结）。用 t_map_hole 同款前提：
    // IOAPIC 那一页今天已被启动期映过，所以这里挑"usable 内存基址"那条拒绝路径不行
    // （它先撞 InvalidAddress）；直接验"冻结闸在其它检查之前"用一个**本来能成功**的 pa。
    // 0xFEC00000 已被 HHDM 覆盖 ⇒ 会撞 Unsupported 而不是 KernelHalfFrozen，
    // 所以先找一个 HHDM 未覆盖的非 usable 页（与 t_map_hole 的 pa_cov 同法）。
    let mut pa_frozen = None;
    for i in 0..mm::region_count() {
        let Some(r) = mm::region(i) else { break };
        let b = (r.base + mm::PAGE as u64 - 1) & !(mm::PAGE as u64 - 1);
        if b >= r.base + r.length {
            continue;
        }
        if !r.usable && !mm::is_mapped(mm::hhdm() + b) {
            pa_frozen = Some(b);
            break;
        }
    }
    let a6 = pa_frozen.map_or(false, |p| mm::map_hole(p, 1).err() == Some(mm::MmError::KernelHalfFrozen));

    // A3：销毁回基线
    drop(h);
    let c2 = mm::counters();
    let f2 = mm::free_frames();
    let led2 = crate::resource::live_of(mm::MOD_AS_PT);
    let n2 = mm::aspace_count();
    let a3 = c2.as_pt_live == c0.as_pt_live && f2 == f0 && led2 == led0 && n2 == 0;

    // 冻结闸的"另一侧"：没有 AS 时 map_hole 不被这道闸拦（今天它可能因别的前提拒绝，
    // 但只要不是 KernelHalfFrozen 就证明闸真的只看"有没有 AS"）
    let gate_off = pa_frozen.map_or(true, |p| mm::map_hole(p, 1).err() != Some(mm::MmError::KernelHalfFrozen));

    crate::log_info!(
        "aspace(P1): A1={:?} 用户半区={:?} A2=(跨写={} 同AS写={} 回写={} cr3累计{}->{}) A3=(live{}->{} free{}->{} 台账{}->{} 表{}->{}) A6={} 闸另一侧={}",
        a1, user0, w_cross, same_writes, w_back, c0.cr3_writes, c1.cr3_writes,
        c0.as_pt_live, c2.as_pt_live, f0, f2, led0, led2, n0, n2, a6, gate_off);
    let ok = a1 == Some((256, 0)) && user0 == Some(0) && a2 && a3 && a6 && gate_off;
    if !ok {
        crate::log_fatal!(
            "aspace: 判据不成立 A1={:?} 用户={:?} A2={} A3={} A6={} 闸另一侧={}",
            a1, user0, a2, a3, a6, gate_off);
    }
    ok
}
ktest!(KT_ASPACE, t_aspace_create_switch_destroy);

// ---- ADR-072（W3 P2）shootdown 按 AS 收窄 ----
//
// 四格：①位图登记（切入后 running_on 含 BSP）；②narrowed 只通知位图里的 CPU；
// ③broadcast 通知全在线 CPU；④销毁后位图清零。
// 变异：narrowed 忽略 mask 全广播 ⇒ ②的 ack 增量等于③ ⇒ 红。

fn t_shootdown_masked() -> bool {
    // 前提：AP 必须在线（narrowed 与 broadcast 的区别只在多核时可见）
    if crate::arch::x86_64::smp::bringup().is_err() {
        crate::log_fatal!("sd-mask: AP 起不来，收窄判据没有证人");
        return false;
    }
    let me = crate::arch::x86_64::cpu::self_slot();
    let n0 = mm::aspace_count();
    if n0 != 0 {
        crate::log_fatal!("sd-mask: 前提失效，进来时已有 {} 个 AS", n0);
        return false;
    }
    let h = match mm::aspace_new() {
        Some(h) => h,
        None => {
            crate::log_fatal!("sd-mask: 建 AS 失败");
            return false;
        }
    };
    let pml4 = match h.pml4() {
        Some(p) => p,
        None => { crate::log_fatal!("sd-mask: 读不回 PML4"); return false; }
    };
    // ① 切入 → 位图应含 BSP
    let _ = unsafe { mm::aspace_switch(pml4, me, Some(h.slot())) };
    let _ = unsafe { mm::aspace_switch_kernel(me) };
    let bm_after_switch = mm::aspace_running_on(0).unwrap_or(0);
    let reg_ok = bm_after_switch & (1 << me) != 0;

    // 手动登记 AP1（模拟"那颗 CPU 也曾跑过这个 AS"）
    let ap1 = 1usize;
    let _ = mm::aspace_register_cpu(0, ap1);
    let bm = mm::aspace_running_on(0).unwrap_or(0);

    // ② narrowed：只通知位图里的（BSP+AP1），BSP 是 self 排除 ⇒ 只 AP1 收到
    let va: u64 = 0x1_0000_0000; // 用户半区，未映射，invlpg 无害
    let s0 = mm::shootdown_stats();
    mm::with_vmm_lock(|| mm::shootdown_masked(va, bm));
    let s1 = mm::shootdown_stats();
    let ack_delta: [usize; crate::arch::x86_64::cpu::MAX_CPUS] =
        core::array::from_fn(|i| s1.acks[i] - s0.acks[i]);
    // AP1 应 +1，AP2/AP3 应 +0
    let narrowed_ok = ack_delta[ap1] == 1
        && ack_delta[2] == 0 && ack_delta[3] == 0
        && s1.requests == s0.requests + 1;

    // ③ broadcast：全在线 CPU 都收到（AP1/AP2/AP3 各 +1）
    let s2 = mm::shootdown_stats();
    mm::with_vmm_lock(|| mm::shootdown_masked(va, 0xFF)); // 0xFF = 全广播等价
    let s3 = mm::shootdown_stats();
    let bcast_delta: [usize; crate::arch::x86_64::cpu::MAX_CPUS] =
        core::array::from_fn(|i| s3.acks[i] - s2.acks[i]);
    let online_aps = (1..crate::arch::x86_64::cpu::MAX_CPUS)
        .filter(|&c| crate::arch::x86_64::cpu::is_online(c)).count();
    let bcast_ok = (1..crate::arch::x86_64::cpu::MAX_CPUS)
        .all(|c| !crate::arch::x86_64::cpu::is_online(c) || bcast_delta[c] == 1)
        && s3.requests == s2.requests + 1;

    // ④ 销毁后位图清零（AS_EMPTY.running_on = 0）
    drop(h);
    let bm_after_drop = mm::aspace_running_on(0);

    crate::log_info!(
        "sd-mask(P2): 登记={} 位图={:#x} narrowed_ack={:?} broadcast_ack={:?} 在线AP={} 销毁后位图={:?}",
        reg_ok, bm, ack_delta, bcast_delta, online_aps, bm_after_drop);
    let ok = reg_ok && narrowed_ok && bcast_ok && online_aps >= 1 && bm_after_drop.is_none();
    if !ok {
        crate::log_fatal!(
            "sd-mask: 判据不成立 登记={} narrowed={} broadcast={} 销毁后={:?}",
            reg_ok, narrowed_ok, bcast_ok, bm_after_drop);
    }
    ok
}
ktest!(KT_SHOOTDOWN_MASKED, t_shootdown_masked);

// ---- ADR-073（W3 P3）Process / Job / wait_for_task ----
//
// 六格：①建 Job/Process + 挂线程 + wait 收工 + 退出码；②进程数额度（僵尸仍占额度）；
// ③子 Job 只能收窄（进程数、页数各一格）；④两种还槽（reap 带回退出码 / discard 只给没起过线程的）；
// ⑤回基线（槽数、Job 数、额度、空闲帧）；⑥登记本身的前提格。
// 变异：M1 去掉 proc_create 的额度检查 ⇒ ②红；M2 去掉收工处的置 signal ⇒ ①只能超时红；
// M3 把 proc_reap 的"未终止也放行"⇒ ④的 Denied 格红；M4 去掉 terminate_task 清 proc_id ⇒
// 复用槽的任务把别人的线程计数减掉 ⇒ ①/④在连着跑两轮的形状下红（本轮用 ④ 的读回当证人）。

fn p3_worker() -> ! {
    crate::sched::finish_current();
    // 让出**一次**把 CPU 立刻还给等待方（一条中断，不是风暴）；换不动就靠下面的自旋等 tick。
    crate::sched::yield_now();
    // 收工之后**有界自旋**，等下一次 tick 把 CPU 换走（Done 的任务不会再被选中）。
    // 刻意不用 `loop { yield_now() }`：每次让出都是一条 `int 0xF0`，而挂 `-d int` 的矩阵行
    // 把每条中断写进宿主机日志 ⇒ 自旋让出在那一档变成中断风暴，实测烧穿 120 s 预算（BACKLOG §153）。
    // 换人靠 tick，所以用例必须保证时钟在跑（下面的探测与按需标定），这条前提比让出便宜得多。
    loop {
        crate::tsc::spin(1000);
    }
}

fn t_proc_job_wait() -> bool {
    use crate::{proc, sched};
    // 用例自足第一条（本轮在 ahci-scratch 与 fault-resched-ipi 两档实测撞出来的）：
    // 链接顺序可能把本用例排在第一个"依赖任务上下文"的测试之前，那一刻启动上下文还没登记进 RQ，
    // `current_of` 还是 `usize::MAX`，`yield_now` 的抢占点就在错误的槽位上记账——
    // 症状是 `runs=1` 而 `state` 永远停在 Running、等待方一次都等不到，甚至整机静默。
    // 所以登记必须在**建对象与 spawn 之前**，而不是在等待之前。
    crate::sched::init_boot_task();
    crate::sched::start_workers();
    // 前提格：表是空的（用例自足，不假设别的用例收过尾）
    let (pc0, pf0) = proc::proc_residual();
    let (jc0, jf0) = proc::job_residual();
    if pc0 != 0 || jc0 != 0 {
        crate::log_fatal!(
            "proc: 前提失效 残留进程={}({:#x}) 残留Job={}({:#x})",
            pc0, pf0, jc0, jf0);
        return false;
    }
    let f0 = mm::free_frames();

    // ① 根 Job（额度 2 个进程、64 页）→ 进程 → **先**登记线程计数 → spawn → 挂 proc_id
    // 顺序是有意的：反过来的话任务可能在两步之间就跑完了，收工边看到的是 NO_PROC，
    // 线程计数永远减不到，等待方只能空转到超时。
    let job = match proc::job_create(None, 2, 64) {
        Ok(j) => j,
        Err(e) => { crate::log_fatal!("proc: job_create {:?}", e); return false; }
    };
    let p = match proc::proc_create(job) {
        Ok(p) => p,
        Err(e) => { crate::log_fatal!("proc: proc_create {:?}", e); return false; }
    };
    if proc::proc_attach_thread(p).is_err() {
        crate::log_fatal!("proc: proc_attach_thread 失败");
        return false;
    }
    let g = match sched::spawn(p3_worker) {
        Ok(g) => g,
        Err(e) => { crate::log_fatal!("proc: spawn {:?}", e); return false; }
    };
    // ⑥ 登记的前提格：同 CPU、还活着才收得到；读回证明写进去的是这一槽
    let reg_ok = sched::set_proc_id(g, p) && sched::proc_id_of(g) == p;

    // 时钟：这里的推进**不靠** tick——工人收工后自己让出（见 `p3_worker`），停表也能等到结局。
    // 开时钟只为让 `drain_reap` 那一步有 tick 可等；停表时它退化成"没看到增量"的一句 warn，
    // 判据仍然靠 `reap_released` 的增量成立（就地回收那条路径不等窗口）。
    //
    // 用例自足三条（前两条与 `t_demand_zero` 同一套，第三条是本轮新撞的）：
    // ①启动上下文可能还没登记进 RQ（链接顺序排在第一个用户任务测试之前）⇒ spawn/yield 全落空；
    // ②`RUN` 位可能没别人替我开回来（依赖跨核 IPI 的几条用例在某些档位不注册）；
    // ③有些用例会停掉 LAPIC 定时器再不带回来 ⇒ 探测一次，不在跑就自己开、收尾还原。
    // 用例自足第四条（本轮 fault-resched-ipi 档实测）：链接顺序可能把本用例排在**时钟标定之前**，
    // 而今天 `yield_now` 的自陷只把牌立起来，真正换人发生在**中断出口路过 `preempt_point`** 的那一刻
    // （`switches=0` 而 `runs=0`、`state` 永远停在 Runnable 就是这一档的现场）。
    // 所以这里按 `smp::bringup` 的同一入口补一次幂等标定，再自己把定时器开回来。
    if crate::clock::current().is_none() {
        crate::calibrate_clock_once();
    }
    let was_running = crate::arch::x86_64::apic::timer_running();
    if !was_running { crate::arch::x86_64::apic::timer_start().ok(); }
    // wait_ticks 返回时窗口已经关掉（ADR-068）；等待必须开在窗口里，否则换过去之后
    // 再也不会被 tick 抢占回来。
    // 预算按 tick 给（40 个窗 ≈ 400 ms，与 `dz_wait_free` 同一口径）：fault-resched-ipi 档实测
    // 纯周期预算推不动换人，只给 8 个窗在这一档不够（本轮第一版就是这么红的）。
    let waited = crate::arch::x86_64::apic::with_interrupts(|| {
        sched::wait_for_task(g, crate::clock::window_cycles(8))
    });
    let terminated = proc::proc_is_terminated(p);
    let code = proc::proc_exit_code(p);
    let wait_ok = reg_ok && waited && terminated && code == 0;

    // ② 进程数额度：僵尸还占着槽 ⇒ 第二个可以，第三个必须被拒
    let p2 = proc::proc_create(job);
    let p3 = proc::proc_create(job);
    let quota_ok = p2.is_ok() && p3 == Err(proc::ProcError::QuotaProcs)
        && proc::job_used_procs(job) == Some(2);

    // ③ 子 Job 只能收窄：放大进程数、放大页数各一条拒绝，两项都收才放行
    let wide_procs = proc::job_create(Some(job), 3, 32);
    let wide_pages = proc::job_create(Some(job), 2, 128);
    let child = proc::job_create(Some(job), 1, 32);
    let narrow_ok = wide_procs == Err(proc::ProcError::Denied)
        && wide_pages == Err(proc::ProcError::Denied)
        && child.is_ok();

    // ④ 两种还槽。p 是僵尸 ⇒ reap 放行并带回退出码；p2 从没起过线程 ⇒ discard 放行、reap 拒绝。
    // 顺序：先各自试一次"不该成功的"，再走对的那条。
    let pid2 = p2.unwrap_or(u16::MAX);
    let reap_running = proc::proc_reap(pid2);
    let discard_zombie = proc::proc_discard(p);
    let reap_zombie = proc::proc_reap(p);
    let discard_gone = proc::proc_discard(p);
    let discard_running = proc::proc_discard(pid2);
    let release_ok = reap_running == Err(proc::ProcError::Denied)
        && discard_zombie == Err(proc::ProcError::Denied)
        && reap_zombie == Ok(0)
        && discard_gone == Err(proc::ProcError::NoSuchProc)
        && discard_running.is_ok();

    // ⑤ 回基线。**先**把工人槽交出去并等到真回收，再读数：任务的内核栈是 4 帧，
    // 它们只在"标 Free + 过一次抢占点"之后才回来（`terminate_task` 与 `drain_reap` 的分工）。
    // released0 必须在 terminate 之前取——就地回收那条路径不等窗口，靠增量才能认出它已经发生。
    let released0 = sched::reap_released();
    let _ = sched::terminate_task(g);
    // 顺序有意：先看增量，再决定要不要烧那个 1G 周期的窗口。就地回收（旁观者路径）
    // 不等窗口，绝大多数时候增量已经在了；反过来写会**每跑一次白烧 ~300 ms 的客时**，
    // 而 `-d int` 那两行把每个中断都写进宿主机日志，客时被放大成墙钟 ⇒ 本轮实测把
    // "中断投递由宿主机数到"那一行挤成 HANG(-1)。
    let drained = crate::ktests::common::drained_or_free(released0, g);
    let up_after = proc::job_used_procs(job);
    let jd_child = match child {
        Ok(c) => proc::job_destroy(c),
        Err(e) => Err(e),
    };
    let jd_job = proc::job_destroy(job);
    let (pc1, _) = proc::proc_residual();
    let (jc1, _) = proc::job_residual();
    let f1 = mm::free_frames();
    // `f1 >= f0` 而不是 `==`：泄漏的方向是 free **变小**（帧没还回来），
    // 而 `f0` 是在用例开头读的——那一刻**别的用例遗留的异步回收可能还没跑完**，
    // 本用例中间经过多次 `with_interrupts` 窗口之后 reaper 跑过，`f1` 就比 `f0` 高。
    // 实测：`free113763->113774`（+11 帧）而 `drained=true pc=0 jc=0`。
    // 与 `ktests/sched/sched.rs:1781` 同一口径（那里写着"别的用例也可能同时在动，
    // 只判不回退"）。`>=` 对"本用例不泄漏"这件事不比 `==` 弱：泄漏仍然会被抓住。
    let baseline_ok = drained
        && up_after == Some(0)
        && jd_child.is_ok() && jd_job.is_ok()
        && pc1 == 0 && jc1 == 0 && f1 >= f0;

    if !was_running { crate::arch::x86_64::apic::timer_stop().ok(); }

    crate::log_info!(
        "proc(P3): 登记={} wait={} terminated={} code={} quota={} narrow={} release={} baseline=(drained free{}->{} pc{} jc{} released{}->{})",
        reg_ok, waited, terminated, code, quota_ok, narrow_ok, release_ok,
        f0, f1, pc1, jc1, released0, sched::reap_released());
    let ok = wait_ok && quota_ok && narrow_ok && release_ok && baseline_ok;
    if !ok {
        crate::log_fatal!(
            "proc: 判据不成立 wait={} quota={} narrow={} release={} baseline={}",
            wait_ok, quota_ok, narrow_ok, release_ok, baseline_ok);
    }
    ok
}
ktest!(KT_PROC_JOB, t_proc_job_wait);

// ---- ADR-067（W2 P5）demand-zero ----
//
// 七格：①ring3 首触未填充页读到 0 且计数 +1；②区间外未映射地址仍只杀任务；
// ③copy_from_user 触未填充惰性页在 validate 层 NotMapped、不修复；④区间内取指仍杀；
// ⑤任务退出后帧/VA/槽位/台账回基线；⑥双核竞争（3AP+BSP 四路）恰填 1 页且输家还帧；
// ⑦清零见证：填充前 drop 4 帧，first-fit 保证之后捞到刚毒化的 0xA5 帧——去清零必须红在①。

use core::sync::atomic::Ordering;

/// 竞争格的共享状态：工人就位 → 发令枪 → 各自调一次 demand_zero_try。
static DZ_CR2: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static DZ_START: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static DZ_READY: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static DZ_RET: [core::sync::atomic::AtomicU64; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { core::sync::atomic::AtomicU64::new(0) }; crate::arch::x86_64::cpu::MAX_CPUS];
/// 工人/观察者等发令枪的上界（周期）。到期不放枪就不调，判据会红在"就位人数"。
const DZ_WAIT_BOUND: u64 = 200_000_000;

/// AP 空闲上下文里的竞争工人：就位、等枪、调一次、记返回值。
fn dz_worker() {
    let me = crate::arch::x86_64::cpu::self_slot();
    DZ_READY.fetch_add(1, Ordering::Relaxed);
    let cr2 = DZ_CR2.load(Ordering::Acquire);
    let t0 = crate::tsc::now();
    while DZ_START.load(Ordering::Acquire) == 0 && crate::tsc::now().wrapping_sub(t0) < DZ_WAIT_BOUND {
        core::hint::spin_loop();
    }
    if DZ_START.load(Ordering::Acquire) != 0 {
        let ok = mm::demand_zero_try(cr2);
        DZ_RET[me].store(if ok { 1 } else { 0 }, Ordering::Release);
    }
}

/// BSP 侧观察者：等 AP 就位再放枪，然后自己也调一次（四路竞争）。
fn dz_observer() {
    let want = crate::arch::x86_64::smp::participant_slots().0;
    let t0 = crate::tsc::now();
    while DZ_READY.load(Ordering::Acquire) < want && crate::tsc::now().wrapping_sub(t0) < DZ_WAIT_BOUND {
        core::hint::spin_loop();
    }
    DZ_START.store(1, Ordering::Release);
    let ok = mm::demand_zero_try(DZ_CR2.load(Ordering::Acquire));
    DZ_RET[0].store(if ok { 1 } else { 0 }, Ordering::Release);
}

/// 桩镜像：`movabs rax,LAZY; mov rbx,[rax]; movabs rcx,RES; mov [rcx],rbx;
/// mov rax,3; int 0x80`。一处 load 触发 demand-zero；exit 走 SYS_EXIT(3)。
fn dz_blob(lazy: u64, res: u64) -> [u8; 40] {
    let mut b = [0u8; 40];
    b[0] = 0x48; b[1] = 0xB8;
    b[2..10].copy_from_slice(&lazy.to_le_bytes());
    b[10] = 0x48; b[11] = 0x8B; b[12] = 0x18;
    b[13] = 0x48; b[14] = 0xB9;
    b[15..23].copy_from_slice(&res.to_le_bytes());
    b[23] = 0x48; b[24] = 0x89; b[25] = 0x19;
    b[26] = 0x48; b[27] = 0xC7; b[28] = 0xC0; b[29] = 0x03;
    b[33] = 0xCD; b[34] = 0x80;
    b
}

/// 建一页用户映射：内容经 HHDM 直写（RX 页装不进写），返回 (VA, Mapping)。
fn dz_page(flags: mm::PageFlags, fill: Option<&[u8]>) -> Option<(u64, mm::Mapping)> {
    let va = mm::alloc_user_va_range(1)?;
    let f = mm::phys_alloc(0, mm::MOD_TEST).ok()?;
    if let Some(bytes) = fill {
        // SAFETY: f 刚由本用例 phys_alloc 独占，HHDM 覆盖全部 max_phys；bytes<=PAGE
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), f.base().via_hhdm().0 as *mut u8, bytes.len());
        }
    }
    let m = mm::map(va, f, flags).ok()?;
    Some((va.0, m))
}

/// 等待上界的单位改成 tick（40 tick ≈ 400ms）：fault-resched-ipi 档实测，纯周期预算的
/// yield 环在该档不能推进用户任务（tick 驱动的换人才能），与 t_user_roundtrip 同一等法。
fn dz_wait_free(gidx: usize) -> bool {
    for _ in 0..40 {
        if matches!(crate::sched::state_of(gidx), crate::sched::TaskState::Free) {
            return true;
        }
        crate::sched::yield_now();
        let b = crate::arch::x86_64::apic::ticks();
        crate::arch::x86_64::apic::wait_ticks(b, 1, crate::clock::window_cycles(1));
    }
    matches!(crate::sched::state_of(gidx), crate::sched::TaskState::Free)
}

fn dz_wait_kills(target: u64) -> bool {
    for _ in 0..40 {
        if crate::user::kills() >= target {
            return true;
        }
        crate::sched::yield_now();
        let b = crate::arch::x86_64::apic::ticks();
        crate::arch::x86_64::apic::wait_ticks(b, 1, crate::clock::window_cycles(1));
    }
    crate::user::kills() >= target
}
// ---- 64/65/66：内存映射族（ADR-177 切片 2b）
//
// ## 这一格证什么
//
// 三个号各自的**正常路径**与**拒绝路径**：
//   D：拒绝格——len=0 回 -1、超 MAX_LAZY_PAGES 回 -6、可执行位回 -4、非 0 建议 VA 回 -15；
//   A：mmap 拿得到页对齐的 VA、写进去、读回；
//   B：mprotect 只读化之后 PTE 真的变成只读，恢复可写也真的生效；
//   C：munmap 之后同一段再 munmap 回 -8。
//
// ## 为什么 B 这一格最重要
//
// 它是 COW 的**第一个真实消费者**：mprotect 把页降成只读，用户态再写会触发 #PF，
// `cow_try` 发现引用计数是 1，原地恢复可写、不分配新帧。
// 没有这一格，切片 2 落的 COW 就还是「没有调用者的机制」（AGENTS.md 硬约束 2）。
#[cfg(feature = "handles")]
fn t_mmap_family() -> bool {
    use crate::arch::x86_64::trap::TrapFrame;
    use crate::user::{self, syscall_dispatch, SYS_MMAP, SYS_MUNMAP, SYS_MPROTECT};
    // 用例自足三条（与 t_demand_zero 同一套理由，逐条实测过）
    crate::sched::init_boot_task();
    crate::sched::start_workers();
    crate::arch::x86_64::apic::timer_start().ok();

    let mut f = TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    };

    // ---- D 先做拒绝格（失败路径不留残留，先证它再动真的）
    f.rax = SYS_MMAP; f.rdi = 0; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let len0 = f.rax == user::E_INVALID;
    // 超过 MAX_LAZY_PAGES ⇒ -6（表/名额耗尽，不是参数错）。
    //
    // **不写死页数**（ADR-178 的教训）：原来写死 17 页 = 「比 16 多一页」，
    // 而 16 是当时的 MAX_LAZY_PAGES。容量基线改到 64 之后，17 页不再超限，
    // 这一格就从 true 变成 false —— 判据红的是**它自己**，不是被测物。
    // 判据必须跟着常量走，否则每次调容量都要回来改测试。
    let too_big_len = (mm::MAX_LAZY_PAGES as u64 + 1) * mm::PAGE as u64;
    f.rax = SYS_MMAP; f.rdi = too_big_len; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let too_big = f.rax == user::E_EXHAUSTED;
    // bit1 可执行 ⇒ -4（W^X）
    f.rax = SYS_MMAP; f.rdi = mm::PAGE as u64; f.rsi = 2; f.rdx = 0;
    syscall_dispatch(&mut f);
    let exec_denied = f.rax == user::E_DENIED;
    // 非 0 建议 VA ⇒ -15（今天不支持，明确拒而不是静默忽略）
    f.rax = SYS_MMAP; f.rdi = mm::PAGE as u64; f.rsi = 1; f.rdx = 0x1000_0000;
    syscall_dispatch(&mut f);
    let hint_unsup = f.rax == user::E_NOT_SUPPORTED;

    // ---- A：真 mmap 两页
    let calls0 = user::mmap_calls();
    let pages0 = user::mmap_pages();
    f.rax = SYS_MMAP; f.rdi = 2 * mm::PAGE as u64; f.rsi = 1; f.rdx = 0;
    syscall_dispatch(&mut f);
    let va = f.rax;
    let aligned = va != 0 && va & (mm::PAGE as u64 - 1) == 0;
    let counted = user::mmap_calls() == calls0 + 1 && user::mmap_pages() == pages0 + 2;

    // 写进去：走内核侧的用户页写入口（它做指针校验，裸写会绕过 SMAP 契约）
    // 先触发 demand-zero 补页：惰性区间的页不存在，
    // 内核侧 write_at 会先过 validate_range 而被拒（它不造缺页）。
    // 真实路径是用户态执行一条写指令 => #PF => demand_zero_try。
    // 这里直接调那一步，不绕用户态壳。
    let filled = aligned && mm::demand_zero_try(va);
    if filled {
        crate::user::write_at(va, 0xC0FF_EE00);
    }
    // 读回：第一次读会触发 demand-zero 补页
    let mut buf = [0u8; 8];
    let read_ok = crate::user::copy_from_user(va, &mut buf).is_ok();
    let wrote = read_ok && u64::from_le_bytes(buf) == 0xC0FF_EE00;

    // ---- B：mprotect 只读化 → PTE 真的变只读 → 恢复可写
    let prot0 = user::mprotect_calls();
    f.rax = SYS_MPROTECT; f.rdi = va; f.rsi = 2 * mm::PAGE as u64; f.rdx = 0;
    syscall_dispatch(&mut f);
    let ro_ret = f.rax;
    let prot_counted = user::mprotect_calls() == prot0 + 1;
    let now_ro = mm::lazy_leaf_writable(va) == Some(false);
    f.rax = SYS_MPROTECT; f.rdi = va; f.rsi = 2 * mm::PAGE as u64; f.rdx = 1;
    syscall_dispatch(&mut f);
    let rw_ret = f.rax;
    let now_rw = mm::lazy_leaf_writable(va) == Some(true);

    // ---- C：munmap
    let un0 = user::munmap_calls();
    f.rax = SYS_MUNMAP; f.rdi = va; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let un_ret = f.rax;
    let un_counted = user::munmap_calls() == un0 + 1;
    // 再 munmap 同一段 ⇒ -8（已经不是我 mmap 来的了）
    f.rax = SYS_MUNMAP; f.rdi = va; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let gone = f.rax == user::E_NOT_FOUND;

    let ok = len0 && too_big && exec_denied && hint_unsup
        && aligned && counted && wrote
        // mprotect 只改**已填充**的页：这里只触发了第 0 页的 demand-zero，
        // 所以返回 1 而不是 2。返回 2 才是错的（那意味着它假装改了不存在的页）。
        && prot_counted && ro_ret == 1 && now_ro && rw_ret == 1 && now_rw
        && un_ret == 0 && un_counted && gone;

    crate::log_info!(
        "mmap族: 拒绝格(0长={} 超限={} 可执行={} 建议VA={}) A(对齐={} 计数={} 写读={}) \
         B(计数={} 只读={} 确只读={} 恢复={} 确可写={}) C(={} 计数={} 已释放={}) ⇒ {}",
        len0, too_big, exec_denied, hint_unsup,
        aligned, counted, wrote,
        prot_counted, ro_ret, now_ro, rw_ret, now_rw,
        un_ret, un_counted, gone, ok
    );
    if !ok {
        crate::log_fatal!("mmap族: 判据不成立（见上面每一格）va={:#x}", va);
    }
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_MMAP_FAMILY, t_mmap_family);

// ---- COW（ADR-177 切片 2）：两个 AS 共享一帧，一个写，另一个必须看到原值
//
// ## 这一格证什么
//
// COW 的全部价值就是「共享的页在被写时不会串味」。所以判据必须是**两边的值**：
// 写方看到新值、**另一方看到旧值**。只证前者等于没证——写自己的页本来就会成功。
//
// ## 为什么不用 fork
//
// `fork` 在 `kernel/src` 命中 0，完整化方案 D1 明确建议 capability-native「不要 fork」。
// 所以这里用 `aspace_map` 把**同一批帧**映进两个 AS —— 那正是 COW 要处理的形状，
// 而且它不需要 fork 存在。
fn t_cow_share() -> bool {
    if !mm::is_ready() {
        crate::log_fatal!("cow: mm 没就绪");
        return false;
    }
    // 基线只取自己的计数面（绝对 free/live 会被别的用例的延迟回收污染，同 t_demand_zero）
    let excl0 = mm::cow_exclusive();
    let failed0 = mm::cow_failed();

    // 一页真帧，内容写成可辨识的图案
    let Ok(frames) = mm::phys_alloc(0, mm::MOD_TEST) else {
        crate::log_fatal!("cow: phys_alloc 失败");
        return false;
    };
    let pa = frames.base().0;
    let fno = pa / mm::PAGE as u64;
    let hhdm = mm::hhdm();
    // SAFETY: pa 来自 phys_alloc 独占；HHDM 覆盖；页对齐；写满一页不越界
    unsafe {
        let p = (pa + hhdm) as *mut u8;
        for i in 0..mm::PAGE {
            core::ptr::write_volatile(p.add(i), 0xA5);
        }
    }

    // 两个 AS 各映同一帧。aspace_map 内部会 frame_get ⇒ 计数 +1/次
    let Some(a1) = mm::aspace_new() else {
        crate::log_fatal!("cow: aspace_new 1 失败");
        drop(frames);
        return false;
    };
    let Some(a2) = mm::aspace_new() else {
        crate::log_fatal!("cow: aspace_new 2 失败");
        drop(frames);
        return false;
    };
    let va = mm::USER_MMAP_BASE + 0x2000;
    let m1 = mm::aspace_map(&a1, &[fno], mm::VirtAddr(va), mm::PageFlags::USER_RW, mm::MOD_TEST);
    let m2 = mm::aspace_map(&a2, &[fno], mm::VirtAddr(va), mm::PageFlags::USER_RW, mm::MOD_TEST);
    let mapped_ok = m1.is_ok() && m2.is_ok();
    if !mapped_ok {
        crate::log_fatal!("cow: 两 AS 共享映射失败 m1={} m2={}", m1.is_ok(), m2.is_ok());
        drop(frames);
        return false;
    }
    let (Ok(m1), Ok(m2)) = (m1, m2) else {
        crate::log_fatal!("cow: 映射句柄解构失败");
        drop(frames);
        return false;
    };

    // 映射之后**降权**：两个 AS 里这一页都必须是 COW 页（可读不可写）
    let r1 = a1.pml4().unwrap_or(0);
    let r2 = a2.pml4().unwrap_or(0);
    let cow_a1 = mm::mark_cow_in(r1, va);
    let cow_a2 = mm::mark_cow_in(r2, va);

    // ---- A 侧写入 ⇒ 走 cow_try_for_root
    let copied_before = mm::cow_copied();
    let a_ok = mm::cow_try_for_root(r1, va);
    let copied_after = mm::cow_copied();
    // B 侧那一帧必须还是原来的 0xA5（**这一格是全部价值所在**）
    // SAFETY: pa 仍归本用例；HHDM 覆盖；只读
    let b_intact = unsafe { core::ptr::read_volatile((pa + hhdm) as *const u8) == 0xA5 };
    // A 侧现在指向**另一个**帧（复制发生了）
    let a_frame = mm::aspace_leaf_frame(r1, va);
    let a_copied = a_frame.is_some() && a_frame != Some(fno);
    // B 侧还指着原帧
    let b_frame = mm::aspace_leaf_frame(r2, va);
    let b_kept = b_frame == Some(fno);

    let ok = mapped_ok && cow_a1 && cow_a2
        && a_ok && copied_after == copied_before + 1
        && b_intact && a_copied && b_kept
        && mm::cow_failed() == failed0;

    crate::log_info!(
        "cow: 共享={} 降权A={} 降权B={} A复制={} copied {}->{} B原值={} A换帧={} B保帧={} failed={} ⇒ {}",
        mapped_ok, cow_a1, cow_a2, a_ok, copied_before, copied_after,
        b_intact, a_copied, b_kept, mm::cow_failed() - failed0, ok
    );
    if !ok {
        crate::log_fatal!(
            "cow: 判据不成立（两 AS 共享一帧，A 写后 B 必须看到原值）excl 基线={} 末值={}",
            excl0, mm::cow_exclusive()
        );
    }
    drop(m1);
    drop(m2);
    drop(frames);
    ok
}
ktest!(KT_COW_SHARE, t_cow_share);

fn t_demand_zero() -> bool {
    // 用例自足（§86e 的教训，实测复现于 fault-double-free 档）：链接顺序可能把本用例
    // 排在第一个用户任务测试之前，那一刻启动上下文还没登记进 RQ，spawn/yield 全部落空。
    crate::sched::init_boot_task();
    // 用例自足第二条（实测复现于 fault-resched-ipi 档 3/3）：那三档里设置 RUN 的跨核用例
    // 被整条不注册，没有别人替我开轮转——RUN 位不置，用户任务永远不被换入。
    crate::sched::start_workers();
    // 用例自足第三条（实测复现于 fault-ahci-lba / fault-resched-ipi 档）：链上有些用例
    // 会停掉 LAPIC 定时器再不带回来（t_percpu_queues 家族的"进来停就停回去"）。tick 一停，
    // 我的等待环与 preempt 传播全部失效——t_user_roundtrip 同一形状，它也是自己 start 的。
    crate::arch::x86_64::apic::timer_start().ok();
    // 落脚页是 kill 路径的前提（ADR-028）；init 幂等。
    if crate::user::init().is_err() {
        crate::log_fatal!("demand-zero: 落脚页建不起来");
        return false;
    }
    // 基线只取"我自己的计数面"。绝对 free/live 会被别的用例落在 AP 队列上的延迟回收
    // 污染（实测竞争窗口 ±28 帧），所以账目正确性交给台账不变量与逐 VA 检查。
    let reg0 = mm::lazy_region_count();
    let dz0 = mm::demand_zero_count();
    let kills0 = crate::user::kills();

    // R1：3 页区间；桩只读第 0 页 ⇒ 第 2 页永远未填充，给 ③ 用
    let r1 = match mm::lazy_new(3, mm::MOD_TEST) {
        Some(h) => h,
        None => {
            crate::log_fatal!("demand-zero: lazy_new 失败");
            return false;
        }
    };
    let base1 = match r1.base() {
        Some(b) => b,
        None => {
            crate::log_fatal!("demand-zero: 区间读不回基址");
            return false;
        }
    };
    // ③ 内核拷贝路径触未填充页：validate 层 NotMapped，不修复、不杀
    let mut scratch = [0u8; 8];
    let copy_refused = crate::user::copy_from_user(base1 + 2 * mm::PAGE as u64, &mut scratch)
        == Err(crate::user::PtrError::NotMapped)
        && mm::demand_zero_count() == dz0;

    // 结果页归**用例**持有：任务退出回收自身资源后，内核还要读它
    let (res_va, res_map) = match dz_page(mm::PageFlags::USER_RW, None) {
        Some(p) => p,
        None => {
            crate::log_fatal!("demand-zero: 结果页建不起来");
            drop(r1);
            return false;
        }
    };
    // 哨兵区分"用户真写了"与"页本来就是 0"；内核碰已映射用户页必须走校验+开窗（write_at）
    crate::user::write_at(res_va, 0xdead_beef);

    // ①⑤ 主任务：owned = 惰性柄 + 代码页 + 用户栈
    let (code_va, code_map) = match dz_page(mm::PageFlags::USER_RX, Some(&dz_blob(base1, res_va))) {
        Some(p) => p,
        None => {
            crate::log_fatal!("demand-zero: 代码页建不起来");
            drop(r1);
            return false;
        }
    };
    let (stk_va, stk_map) = match dz_page(mm::PageFlags::USER_RW, None) {
        Some(p) => p,
        None => {
            crate::log_fatal!("demand-zero: 用户栈建不起来");
            drop(r1);
            return false;
        }
    };
    // ⑦ 毒化铺垫：drop 4 帧 ⇒ 之后 first-fit 捞到的填充帧必是刚毒化的 0xA5 帧
    for _ in 0..4 {
        if let Ok(f) = mm::phys_alloc(0, mm::MOD_TEST) {
            drop(f);
        }
    }
    let mut owned = crate::sched::OwnedSet::new();
    let mut ok = owned.push_lazy(r1).is_ok();
    ok &= owned.push(code_map).is_ok();
    ok &= owned.push(stk_map).is_ok();
    let t1 = match crate::sched::spawn_user(code_va, stk_va + mm::PAGE as u64 - 16, 0, owned) {
        Ok(g) => g,
        Err(e) => {
            crate::log_fatal!("demand-zero: spawn_user 失败 {:?}", e);
            drop(res_map);
            return false;
        }
    };
    let ran = dz_wait_free(t1);
    let first_zero = ran && crate::user::peek_u64(res_va).unwrap_or(u64::MAX) == 0;
    let filled_1 = mm::demand_zero_count() == dz0 + 1;

    // ② 区间外：R4 尾后一格（上延变异边界才能当场咬）。前沿顺序：先分 code2/stk2、
    // 后建 R4，则 R4 尾后那格必还空闲；桩代码要引用 bad，所以内容后补——
    // 配方是经 HHDM 直写页框（ADR-026：RX 页装不进写，构造期走内核侧别名）。
    let (code2, map2) = match dz_page(mm::PageFlags::USER_RX, None) {
        Some(p) => p,
        None => {
            crate::log_fatal!("demand-zero: 越界桩建不起来");
            return false;
        }
    };
    let (stk2, smap2) = match dz_page(mm::PageFlags::USER_RW, None) {
        Some(p) => p,
        None => {
            crate::log_fatal!("demand-zero: 越界栈建不起来");
            return false;
        }
    };
    let r4 = match mm::lazy_new(2, mm::MOD_TEST) {
        Some(h) => h,
        None => {
            crate::log_fatal!("demand-zero: R4 建不起来");
            return false;
        }
    };
    let mut bad = match r4.base() {
        Some(b) => b + 2 * mm::PAGE as u64,
        None => {
            crate::log_fatal!("demand-zero: R4 读不回基址");
            return false;
        }
    };
    // **ADR-727**：只查 `is_mapped` 不够 —— 别的用例（mmap）建的惰性区间可能盖住尾后那几页，
    // 那样"区间外"的缺页会被 demand-zero 服务（实测红：修复计数 +3、区间外仍杀=false）。
    // 上移到第一个「既未映射、也不在任何惰性区间里」的页；语义不变（仍然是区间外的未映射地址）。
    let mut shift = 0u64;
    while (mm::is_mapped(bad) || mm::lazy_find(bad).is_some()) && shift < 1024 {
        bad += mm::PAGE as u64;
        shift += 1;
    }
    if mm::is_mapped(bad) || mm::lazy_find(bad).is_some() {
        crate::log_fatal!("demand-zero: 前提失效，bad={:#x} 1024 页内都不可用", bad);
        return false;
    }
    if shift != 0 {
        crate::log_info!("demand-zero: 区间外探针上移 {} 页（前几页被别人的区间占）", shift);
    }
    let blob2 = dz_blob(bad, res_va);
    let code2_frame = match mm::phys_of(code2) {
        Some(f) => f,
        None => {
            crate::log_fatal!("demand-zero: 读不回 code2 帧");
            return false;
        }
    };
    // SAFETY: code2_frame 的帧由 dz_page 独占分配；经 HHDM 内核别名写，不经用户 VA；
    // 此刻 t2 还没起，没有第二个主人
    unsafe {
        core::ptr::copy_nonoverlapping(blob2.as_ptr(), (code2_frame + mm::hhdm()) as *mut u8, blob2.len());
    }
    // 重置哨兵，"越界任务写了结果"必须读得出来（同样走 write_at，不开裸窗口）
    crate::user::write_at(res_va, 0xdead_beef);
    let mut o2 = crate::sched::OwnedSet::new();
    o2.push(map2).ok();
    o2.push(smap2).ok();
    let t2 = match crate::sched::spawn_user(code2, stk2 + mm::PAGE as u64 - 16, 0, o2) {
        Ok(g) => g,
        Err(e) => {
            crate::log_fatal!("demand-zero: 越界任务起不来 {:?}", e);
            return false;
        }
    };
    let got_kill2 = dz_wait_kills(kills0 + 1);
    let killed2 = got_kill2
        && mm::demand_zero_count() == dz0 + 1
        && crate::user::peek_u64(res_va).unwrap_or(0) == 0xdead_beef;
    crate::sched::terminate_task(t2);
    dz_wait_free(t2);
    drop(r4);

    // ④ 区间内取指：R3 单页区间不填充，entry 直接指过去 ⇒ err=0x15 不修
    let r3 = match mm::lazy_new(1, mm::MOD_TEST) {
        Some(h) => h,
        None => {
            crate::log_fatal!("demand-zero: R3 建不起来");
            return false;
        }
    };
    let base3 = r3.base().unwrap_or(0);
    let (stk3, smap3) = match dz_page(mm::PageFlags::USER_RW, None) {
        Some(p) => p,
        None => {
            crate::log_fatal!("demand-zero: 取指栈建不起来");
            return false;
        }
    };
    let mut o3 = crate::sched::OwnedSet::new();
    o3.push(smap3).ok();
    o3.push_lazy(r3).ok();
    let t3 = match crate::sched::spawn_user(base3, stk3 + mm::PAGE as u64 - 16, 0, o3) {
        Ok(g) => g,
        Err(e) => {
            crate::log_fatal!("demand-zero: 取指任务起不来 {:?}", e);
            return false;
        }
    };
    let got_kill3 = dz_wait_kills(kills0 + 2);
    let killed3 = got_kill3
        && mm::demand_zero_count() == dz0 + 1
        && !mm::is_mapped(base3);
    crate::sched::terminate_task(t3);
    dz_wait_free(t3);

    // ⑥ 双核竞争：R2 用**独占模块号 ModuleId(40)** 记账——外部用例的延迟回收再乱，
    // 也碰不到这个格；"恰留 1 页、drop 后回 0"因此对本用例是精确判据（M5-2 的杀手）。
    // race-demand-zero 变体在 alloc 与 map 之间注入自旋，保证输家路径**必然**被走到
    // （默认构建下 TCG 串行化会饿死它，"输家还帧=0"不能当证据）。
    let dz_owner = mm::ModuleId(40);
    let r2 = match mm::lazy_new(2, dz_owner) {
        Some(h) => h,
        None => {
            crate::log_fatal!("demand-zero: R2 建不起来");
            return false;
        }
    };
    let base2 = r2.base().unwrap_or(0);
    let lost0 = mm::demand_zero_lost();
    let dz_before = mm::demand_zero_count();
    let live0 = crate::resource::live_of(dz_owner);
    DZ_CR2.store(base2, Ordering::Release);
    DZ_START.store(0, Ordering::Relaxed);
    DZ_READY.store(0, Ordering::Relaxed);
    for r in DZ_RET.iter() {
        r.store(0, Ordering::Relaxed);
    }
    let ack = crate::arch::x86_64::smp::run_ap_role(dz_worker, dz_observer);
    // 参与者按"真的就位"数：participant_slots 要 cpu_ticks>0，在首次 bringup 之前
    // 从用例侧调用会读出 0（实测），而观察者/工人的计数在相位内自算——判据只认现场。
    let contenders = DZ_READY.load(Ordering::Acquire);
    let ready_all = contenders >= 1;
    let started = DZ_START.load(Ordering::Acquire) == 1;
    let filled_one = mm::demand_zero_count() == dz_before + 1;
    let ret_ones = DZ_RET.iter().filter(|r| r.load(Ordering::Acquire) == 1).count();
    let lost_delta = mm::demand_zero_lost() - lost0;
    // 竞争窗口里恰好留住一页（赢家的那页；输家的都已随 Err 路径归还）
    let holds_one = crate::resource::live_of(dz_owner) == live0 + 1;
    drop(r2);
    let ledger_clean = crate::resource::live_of(dz_owner) == live0;
    // 注入变体下必须看到真输家；默认构建只记录不苛求
    let forced_losers = if cfg!(feature = "race-demand-zero") { lost_delta >= 1 } else { true };
    let raced = ack.is_ok() && ready_all && started && filled_one
        && ret_ones == contenders + 1 && holds_one && ledger_clean && forced_losers;

    // ⑤ 收尾：只看"我自己的东西没了"。绝对 free/live 会被别的用例落在 AP 队列上的
    // 延迟回收污染（本轮实测竞争窗口 ±28 帧），账目正确性由台账不变量与逐 VA 检查兑现。
    drop(res_map);
    let t = crate::resource::totals();
    let back = !mm::is_mapped(base1)
        && !mm::is_mapped(base2)
        && !mm::is_reserved(base1)
        && !mm::is_reserved(base2)
        && mm::lazy_region_count() == reg0
        && t.sum_live == t.sum_alloc - t.sum_free
        && !t.violation;
    // **ADR-727 第二层打点**：`back` 是六个合取，红了要能分开看（不改原行格式）。
    crate::log_info!(
        "demand-zero(P5b): mapped1={} mapped2={} res1={} res2={} regions={} reg0={} ledger={} viol={}",
        mm::is_mapped(base1), mm::is_mapped(base2), mm::is_reserved(base1),
        mm::is_reserved(base2), mm::lazy_region_count(), reg0,
        t.sum_live == t.sum_alloc - t.sum_free, t.violation
    );
    // **ADR-727 第三层打点**：谁还盖着 base1/base2？phys 给出映射到哪，lazy_find 给出槽。
    crate::log_info!(
        "demand-zero(P5c): phys1={:?} phys2={:?} find1={:?} find2={:?}",
        mm::phys_of_in(mm::our_cr3(), base1),
        mm::phys_of_in(mm::our_cr3(), base2),
        mm::lazy_find(base1),
        mm::lazy_find(base2)
    );
    crate::log_info!(
        "demand-zero(P5d): span1={:?} span2={:?}",
        mm::reserved_span(base1),
        mm::reserved_span(base2)
    );
    crate::log_info!(
        "demand-zero(P5): 修复计数=+{} 首读全0={} 区间外仍杀={} copy不修={} 取指仍杀={} 竞争填充={} 输家还帧={} 独占账回0={} 退出回基线={} 就位={} 发令={} 回执={} 持页={} ack={}",
        mm::demand_zero_count() - dz0,
        first_zero && filled_1,
        killed2,
        copy_refused,
        killed3,
        mm::demand_zero_count() - dz_before,
        lost_delta,
        ledger_clean,
        back,
        contenders,
        started,
        ret_ones,
        holds_one,
        ack.is_ok(),
    );
    ok && copy_refused && first_zero && filled_1 && killed2 && killed3 && raced && back
}
// fault-resched-ipi 档整条不注册（§138 同形先例）：该构建把 request_resched 全局打失败，
// 本用例的 ring3 推进（换入 t1/t2/t3）实测在该档的等待窗口里不发生、只在 run_ap_role
// 相位期间才走（40 tick 预算 + timer_start + start_workers 都救不回来，机制未归因）。
// 该档对"失败不丢唤醒"的见证由 t_resched_ipi_fail_fallback 负责；这里不冒充已修。
// ahci-scratch 档同样整条不注册：实测本用例的等待窗口内整机静默死（最后一行是
// "t1 已 spawn"，tick 预算走完都没有下一条打印，机制未归因，留档在案）。
// 两个欠账都记 BACKLOG §141 的"没做/新发现"，W3 排产时归因。
#[cfg(not(any(feature = "fault-resched-ipi", feature = "ahci-scratch")))]
ktest!(KT_DEMAND_ZERO, t_demand_zero);


// ---- ADR-074（W3 P4a）VMO / aspace_map / 句柄表两段式释放 ----
//
// 三条用例分工：`t_vmo_object` 管对象本身（写读回、越界、清零、还帧）；
// `t_aspace_map_vmo` 管"往指定 AS 铺"（双 AS 同 VA、W^X、高半区、互不影响、表页归还、shootdown 收窄）；
// `t_handle_vmo_release` 管句柄表那条裁决（dup 共享帧、close/revoke 两段式、锁序零违规）。
// 变异：M1 去掉长度检查 ⇒ 越界格红；M2 unref 不还帧 ⇒ 基线格红；M3 去掉引用计数 ⇒ dup 格红；
// M4 把 unref 搬进 HANDLE 锁内 ⇒ 锁序违规当场 L4(39)；M5 遍历仍用内核根 ⇒ 双 AS 格红；
// M6 去掉高半区闸 ⇒ 内核半区被写（A1 的叶项对照红）。

fn t_vmo_object() -> bool {
    use crate::vmo;
    let (c0, r0, b0) = vmo::counters();
    if vmo::vmo_count() != 0 {
        crate::log_fatal!("vmo: 前提失效，进来时已有 {} 个对象", vmo::vmo_count());
        return false;
    }
    let f0 = mm::free_frames();
    let id = match vmo::vmo_create(2) {
        Ok(v) => v,
        Err(e) => { crate::log_fatal!("vmo: create {:?}", e); return false; }
    };
    // ① 跨页写读回：offset = PAGE-3、长度 6 ⇒ 一条命令落在两页上
    let src = [1u8, 2, 3, 4, 5, 6];
    let w = vmo::vmo_write(id, mm::PAGE - 3, &src);
    let mut back = [0u8; 6];
    let r = vmo::vmo_read(id, mm::PAGE - 3, &mut back);
    let io_ok = w == Ok(6) && r == Ok(6) && back == src;
    // ② 越界三态：整段越界、offset+len 溢出、长度 0（都不许静默截断）
    let big = [0u8; 8];
    let oob = vmo::vmo_write(id, 2 * mm::PAGE - 3, &big);
    let ovf = vmo::vmo_write(id, usize::MAX - 1, &big);
    let zero = vmo::vmo_write(id, 0, &[]);
    let bound_ok = oob == Err(vmo::VmoError::BadLength)
        && ovf == Err(vmo::VmoError::BadLength)
        && zero == Err(vmo::VmoError::BadLength);
    // ③ 清零见证：没写过的地方读回全 0（分配器毒化过 0xA5，所以忘了清零会红在这一格）
    let mut zb = [0xFFu8; 16];
    let zeroed = vmo::vmo_read(id, mm::PAGE + 8, &mut zb) == Ok(16) && zb.iter().all(|&b| b == 0);
    // ADR-259：共享通知页的 Acquire/Release 发布原语；未对齐与越界必须拒绝。
    use core::sync::atomic::Ordering;
    let atom_value = 0x1122_3344_5566_7788u64;
    let atom_write = vmo::vmo_atomic_store(id, 8, atom_value, Ordering::Release);
    let atom_read = vmo::vmo_atomic_load(id, 8, Ordering::Acquire);
    let atomic_ok = atom_write == Ok(()) && atom_read == Ok(atom_value);
    let atomic_bound_ok = vmo::vmo_atomic_load(id, 9, Ordering::Acquire) == Err(vmo::VmoError::BadLength)
        && vmo::vmo_atomic_load(id, 2 * mm::PAGE, Ordering::Acquire) == Err(vmo::VmoError::BadLength);
    // ④ 最后一个引用消失 ⇒ 帧回基线、对象数归零、三本计数对得上
    vmo::vmo_unref(id);
    let f1 = mm::free_frames();
    let (c1, r1, b1) = vmo::counters();
    let base_ok = f1 == f0 && vmo::vmo_count() == 0 && c1 == c0 + 1 && r1 == r0 + 1 && b1 == b0 + 14;
    crate::log_info!(
        "vmo(P4): 写读={} 越界={} 清零={} 原子={}/{} 基线=(free{}->{} n{} created{}->{} released{}->{} bytes{}->{})",
        io_ok, bound_ok, zeroed, atomic_ok, atomic_bound_ok, f0, f1, vmo::vmo_count(), c0, c1, r0, r1, b0, b1);
    let ok = io_ok && bound_ok && zeroed && atomic_ok && atomic_bound_ok && base_ok;
    if !ok {
        crate::log_fatal!("vmo: 判据不成立 写读={} 越界={} 清零={} 原子={}/{} 基线={}", io_ok, bound_ok, zeroed, atomic_ok, atomic_bound_ok, base_ok);
    }
    ok
}
ktest!(KT_VMO_OBJECT, t_vmo_object);

fn t_aspace_map_vmo() -> bool {
    use crate::vmo;
    use crate::arch::x86_64::{cpu, smp};
    // 收窄格要有另一颗在线 CPU 当证人（与 t_shootdown_masked 同一前提）
    if smp::bringup().is_err() {
        crate::log_fatal!("asmap: AP 起不来，收窄判据没有证人");
        return false;
    }
    let me = cpu::self_slot();
    let ap1 = match (0..cpu::MAX_CPUS).find(|&c| c != me && cpu::is_online(c)) {
        Some(c) => c,
        None => { crate::log_fatal!("asmap: 没有第二颗在线 CPU"); return false; }
    };
    if mm::aspace_count() != 0 {
        crate::log_fatal!("asmap: 前提失效，进来时已有 {} 个 AS", mm::aspace_count());
        return false;
    }
    let f0 = mm::free_frames();
    let a1 = match mm::aspace_new() {
        Some(h) => h,
        None => { crate::log_fatal!("asmap: AS1 建不起来"); return false; }
    };
    let a2 = match mm::aspace_new() {
        Some(h) => h,
        None => { crate::log_fatal!("asmap: AS2 建不起来"); return false; }
    };
    let id = match vmo::vmo_create(1) {
        Ok(v) => v,
        Err(e) => { crate::log_fatal!("asmap: vmo {:?}", e); return false; }
    };
    let va = mm::VirtAddr(0x1_0000_0000); // 用户半区，两个新 AS 里都未映射
    let flags = mm::PageFlags::USER_RW;

    // ① 同一 VA 在两个 AS 里各自映射成功
    let m1 = vmo::vmo_map(id, &a1, va, flags);
    let m2 = vmo::vmo_map(id, &a2, va, flags);
    let both_ok = m1.is_ok() && m2.is_ok();
    // ② 同一棵树里重复 ⇒ AlreadyMapped（查的是那棵树，不是内核树）
    let again = vmo::vmo_map(id, &a1, va, flags);
    let tree_ok = matches!(again, Err(vmo::VmoError::Mm(mm::MmError::AlreadyMapped)));
    // ③ W^X 在构造期就拒绝（aspace_map 收的是 PageFlags，根本收不到 W+X 的意图）
    let wx_ok = mm::PageFlags::new(true, true, true) == Err(mm::MmError::WxViolation);
    // ④ 高半区一律拒：那里的下层表与内核共享，写它就是改内核表
    let hi = vmo::vmo_map(id, &a1, mm::VirtAddr(0xffff_8000_0000_0000), flags);
    let hi_ok = matches!(hi, Err(vmo::VmoError::Mm(mm::MmError::KernelHalfFrozen)));
    // ⑤ 第二台仪器：读两棵树的叶子，都指向同一个帧（不切 CR3、不碰用户页，与 SMAP 无关）
    let l1 = mm::aspace_leaf(&a1, va);
    let l2 = mm::aspace_leaf(&a2, va);
    let leaf_ok = l1.is_some() && l1 == l2;
    // ⑥ 互不影响的真正证人：丢掉 AS1 的映射之后，AS2 的同一 VA 还在
    drop(m1);
    let indep_ok = mm::aspace_leaf(&a1, va).is_none() && mm::aspace_leaf(&a2, va).is_some();
    // ⑥b 按**槽号**铺（ADR-075 决策 6：14 号的 `rdx`=AS 句柄走的就是这条实体）。
    // 与 ① 的 `vmo_map(&a2, ..)` 互为对照：同一棵树、同一个入口，引用来源从 RAII 柄换成槽号。
    let va2 = mm::VirtAddr(0x1_0000_1000);
    let ms = vmo::vmo_map_slot(id, a2.slot(), va2, flags);
    let slot_ok = ms.is_ok()
        && mm::aspace_leaf(&a2, va2).is_some()
        && mm::aspace_leaf(&a1, va2).is_none();
    // ⑥c 槽号不存在必须明确拒绝（这条判据的存在理由：`aspace_map` 有柄可依赖，
    // `aspace_map_slot` 没有 ⇒ `used` 必须自己核，漏核就是往一张已销毁的表里写叶子）
    let dead = mm::aspace_map_slot(3, &[], va2, flags, crate::vmo::MOD_VMO);
    let dead_ok = matches!(dead, Err(mm::MmError::NoSuchAspace));
    drop(ms);
    let slot_gone = mm::aspace_leaf(&a2, va2).is_none();
    // ⑦ 收窄：把 AS2 登记到 AP1，丢它的映射 ⇒ 只有 AP1 收到回执（ADR-072 的第一个产品调用者）
    let reg = mm::aspace_register_cpu(1, ap1);
    let sd1 = mm::shootdown_stats();
    drop(m2);
    let sd2 = mm::shootdown_stats();
    let narrowed_ok = reg.is_some()
        && sd2.acks[ap1] == sd1.acks[ap1] + 1
        && sd2.requests == sd1.requests + 1
        && (0..cpu::MAX_CPUS).all(|c| c == ap1 || c == me || sd2.acks[c] == sd1.acks[c]);
    // ⑥d ABA：旧映射晚于自己的 AS 销毁，而新 AS 复用同一槽与同一 PML4 帧时，
    // 旧 Drop 不能把新 AS 里的叶子当成自己的清掉（S5 千次 spawn 的 DoubleFree 根因）。
    // 世代号不一致就必须走 live=false 分支，只还自己原来那几帧的参考。
    let slot2 = a2.slot();
    let va3 = mm::VirtAddr(0x1_0000_2000);
    let old_m = match vmo::vmo_map(id, &a2, va3, flags) {
        Ok(m) => m,
        Err(e) => { crate::log_fatal!("asmap: ABA 旧映射失败 {:?}", e); return false; }
    };
    drop(a2);
    let a3 = match mm::aspace_new() {
        Some(h) => h,
        None => { crate::log_fatal!("asmap: AS3 建不起来"); return false; }
    };
    let aba_slot = a3.slot() == slot2;
    let new_m = vmo::vmo_map(id, &a3, va3, flags);
    drop(old_m);
    let aba_ok = aba_slot && new_m.is_ok() && mm::aspace_leaf(&a3, va3).is_some();
    drop(new_m);
    drop(a3);
    // ⑧ 表页与帧都回基线（非内核 AS 按需建的下级表页记 MOD_AS_PT，销毁时归还）
    drop(a1);
    vmo::vmo_unref(id);
    let f1 = mm::free_frames();
    let base_ok = f1 == f0 && mm::aspace_count() == 0 && vmo::vmo_count() == 0;
    crate::log_info!(
        "asmap(P5c-2): 双AS={} 同树拒={} W^X={} 高半区拒={} 叶同帧={} 互不影响={} 按槽铺={} 死槽拒={} 丢掉后没了={} ABA={} 收窄=(reg{} ack{}) 基线=(free{}->{} as{} vmo{})",
        both_ok, tree_ok, wx_ok, hi_ok, leaf_ok, indep_ok, slot_ok, dead_ok, slot_gone, aba_ok, reg.is_some(),
        sd2.acks[ap1] - sd1.acks[ap1], f0, f1, mm::aspace_count(), vmo::vmo_count());
    let ok = both_ok && tree_ok && wx_ok && hi_ok && leaf_ok && indep_ok
        && slot_ok && dead_ok && slot_gone && aba_ok && narrowed_ok && base_ok;
    if !ok {
        crate::log_fatal!(
            "asmap: 判据不成立 双AS={} 同树={} wx={} 高半区={} 叶={} 独立={} 按槽铺={} 死槽拒={} 丢后没={} 收窄={} 基线={}",
            both_ok, tree_ok, wx_ok, hi_ok, leaf_ok, indep_ok, slot_ok, dead_ok, slot_gone,
            narrowed_ok, base_ok);
    }
    ok
}
ktest!(KT_ASPACE_MAP_VMO, t_aspace_map_vmo);

#[cfg(feature = "handles")]
fn t_handle_vmo_release() -> bool {
    use crate::{handle, sync, vmo};
    // 合成主人（与 handle.rs 自己的用例同一手法，但取不同的两格，免得 revoke 互相清）
    let owner: (usize, u32) = (6, 9001);
    let lv0 = handle::live();
    let f0 = mm::free_frames();
    let ls0 = sync::stats();
    if vmo::vmo_count() != 0 {
        crate::log_fatal!("hvmo: 前提失效，进来时已有对象");
        return false;
    }
    let rights = handle::RIGHT_READ | handle::RIGHT_WRITE | handle::RIGHT_DUP | handle::RIGHT_MAP;
    let id = match vmo::vmo_create(1) {
        Ok(v) => v,
        Err(e) => { crate::log_fatal!("hvmo: create {:?}", e); return false; }
    };
    let pat = [7u8, 8, 9, 10];
    if vmo::vmo_write(id, 0, &pat) != Ok(4) {
        crate::log_fatal!("hvmo: 写不进对象");
        return false;
    }
    let h1 = match handle::grant_vmo(owner, id, rights) {
        Ok(h) => h,
        Err(e) => { crate::log_fatal!("hvmo: grant {:?}", e); return false; }
    };
    // 创建者那一份交出去：现在句柄是唯一主人
    vmo::vmo_unref(id);
    let refs1 = vmo::vmo_refs(id) == Some(1);
    // ① dup 共享同一份帧：引用数 +1，两个句柄都活着
    let h2 = handle::dup(h1, owner, handle::RIGHT_READ | handle::RIGHT_WRITE);
    let refs2 = vmo::vmo_refs(id) == Some(2);
    let dup_ok = h2.is_ok() && refs1 && refs2;
    // ② close 一个：帧还在、内容还读得到（没有引用计数的话第一次 close 就把帧还了）
    let c1 = handle::close(h1, owner);
    let mut b = [0u8; 4];
    let alive = vmo::vmo_read(id, 0, &mut b) == Ok(4) && b == pat && vmo::vmo_refs(id) == Some(1);
    // ③ 两个都 close 才还帧
    let h2v = match h2 { Ok(h) => h, Err(_) => handle::Handle(0) };
    let c2 = handle::close(h2v, owner);
    let gone = vmo::vmo_refs(id).is_none() && vmo::vmo_count() == 0 && mm::free_frames() == f0;
    let share_ok = dup_ok && c1.is_ok() && alive && c2.is_ok() && gone;
    // ④ revoke 也走两段式：锁内清槽、锁外还帧
    let id2 = match vmo::vmo_create(1) {
        Ok(v) => v,
        Err(e) => { crate::log_fatal!("hvmo: create2 {:?}", e); return false; }
    };
    let h3 = handle::grant_vmo(owner, id2, handle::RIGHT_READ);
    vmo::vmo_unref(id2);
    let rv = handle::revoke_task(owner.0, owner.1);
    let revoke_ok = h3.is_ok() && rv == 1 && vmo::vmo_count() == 0 && mm::free_frames() == f0;
    // ⑤ 类型不符：VMO 句柄走文件读 ⇒ Denied（不是 NoSuch，两个计数器分开）
    let id3 = match vmo::vmo_create(1) {
        Ok(v) => v,
        Err(_) => { crate::log_fatal!("hvmo: create3 失败"); return false; }
    };
    let h4 = handle::grant_vmo(owner, id3, handle::RIGHT_READ);
    let denied = match h4 {
        Ok(h) => matches!(handle::begin_read(h, owner), Err(handle::HErr::Denied)),
        Err(_) => false,
    };
    if let Ok(h) = h4 {
        handle::close(h, owner).ok();
    }
    vmo::vmo_unref(id3);
    // ⑥ 锁序零违规：这一格是"释放在锁外"那条裁决的正向证人（搬进锁内就是 35→20，当场 L4）
    let ls1 = sync::stats();
    let lock_ok = ls1.order_violations == ls0.order_violations && ls1.reentrant_hits == ls0.reentrant_hits;
    // **ADR-397 已核实：这里的全局 free_frames 是可信的。**
    //
    // 与 ADR-395 那三处的关键差异：那里跑在有 tick 的窗口里，这里跑在关中断窗口内。
    // 连运 4 次读数完全一致（free 95645->95645，MOD_VMO 活帧=10）—— 那是「可重现」，
    // 不是「恰好过了」。改成 live_of 反而会松：MOD_VMO 活帧是 10 而不是 0（别的用例还在用），
    // 用它做「回基线」的判据会比全局计数更松。
    let base_ok = handle::live() == lv0 && vmo::vmo_count() == 0 && mm::free_frames() == f0;
    crate::log_info!(
        "hvmo(P4): dup共享={} close一个还活着={} 两个都close才还={} revoke={} 类型拒={} 锁序=(viol{}->{}/reent{}->{}) 基线=(live{}->{} free{}->{})",
        dup_ok, alive, gone, revoke_ok, denied,
        ls0.order_violations, ls1.order_violations, ls0.reentrant_hits, ls1.reentrant_hits,
        lv0, handle::live(), f0, mm::free_frames());
    let ok = share_ok && revoke_ok && denied && lock_ok && base_ok;
    if !ok {
        crate::log_fatal!(
            "hvmo: 判据不成立 共享={} revoke={} 类型={} 锁序={} 基线={}",
            share_ok, revoke_ok, denied, lock_ok, base_ok);
    }
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_HANDLE_VMO_RELEASE, t_handle_vmo_release);
#[cfg(feature = "handles")]
fn kinds_sleep() -> ! {
    // 只存在、不需要跑：C4 判的是"槽里有没有这条线程"，不是它有没有收工。
    // **但必须合作让出**：它生来 Runnable，`t_handle_kinds` 在 terminate 之前会经过带 window
    // 的锁等待；那一下的 tick 可能把它调度上来，而内核任务自带 IF=0 —— 不主动让出就再也
    // 抢不回来，整机静默（与 `tr_worker` 同一条成因，BACKLOG §377）。
    loop {
        crate::tsc::spin(2000);
        crate::sched::yield_now();
    }
}

/// P5c-1（ADR-075 决策 4）：句柄的四种新 kind、`RIGHT_CREATE`、世代号、
/// 以及"**close/revoke 只撤名字，不销毁本体**"这条与 VMO 不同的语义。
/// 七格各自一条证人，收场必须回到进来之前的三本账（proc/job/AS 各一）。
#[cfg(feature = "handles")]
fn t_handle_kinds() -> bool {
    use crate::{handle, proc, sync};
    let owner: (usize, u32) = (7, 9101);
    let lv0 = handle::live();
    let (jp0, _) = proc::job_residual();
    let (pp0, _) = proc::proc_residual();
    let as0 = mm::aspace_count();
    let ls0 = sync::stats();
    let rights = handle::RIGHT_READ | handle::RIGHT_DUP;

    // ①② Job：带 CREATE 与不带 CREATE 是两格，拒绝必须记在 denied 而不是 no_such
    let job = match proc::job_create(None, 4, 64) {
        Ok(j) => j,
        Err(e) => { crate::log_fatal!("hkind: job_create {:?}", e); return false; }
    };
    let jgen = proc::job_gen(job).unwrap_or(0);
    let hj = match handle::grant_job(owner, job, jgen, rights | handle::RIGHT_CREATE) {
        Ok(h) => h,
        Err(e) => { crate::log_fatal!("hkind: grant_job {:?}", e); return false; }
    };
    let d0 = handle::counters().denied;
    let hj_plain = handle::grant_job(owner, job, jgen, rights);
    let create_ok = handle::has(hj, owner, handle::RIGHT_CREATE)
        && match hj_plain {
            Ok(h) => {
                let no = !handle::has(h, owner, handle::RIGHT_CREATE);
                handle::close(h, owner).ok();
                no
            }
            Err(_) => false,
        }
        && handle::counters().denied > d0;

    // ③ Proc
    let p = match proc::proc_create(job) {
        Ok(v) => v,
        Err(e) => { crate::log_fatal!("hkind: proc_create {:?}", e); return false; }
    };
    let pgen = proc::proc_gen(p).unwrap_or(0);
    let hp = match handle::grant_proc(owner, p, pgen, rights) {
        Ok(h) => h,
        Err(e) => { crate::log_fatal!("hkind: grant_proc {:?}", e); return false; }
    };
    let proc_ok = handle::resolve(hp, owner, 0)
        .map(|(o, _)| matches!(o, handle::ObjRef::Proc { slot, .. } if slot == p))
        .unwrap_or(false);

    // ④ ASpace：活着能解析；**销毁之后**同一个句柄必须 `NoSuch`（世代号唯一的证人）
    let a = match mm::aspace_new() {
        Some(h) => h,
        None => { crate::log_fatal!("hkind: aspace_new 建不起来"); return false; }
    };
    let slot_a = a.slot();
    let ha = match handle::grant_aspace(owner, slot_a, rights) {
        Ok(h) => h,
        Err(e) => { crate::log_fatal!("hkind: grant_aspace {:?}", e); return false; }
    };
    // C1b：句柄层**看不出** Job/Proc 的死亡（`capability -> sched` 这条边会把 sched 拖进
    // 冻结的核心环，见 `handle::grant_job`），sched 那侧看得出 ⇒ "谁判活性"是可判的分工，不是注释。
    let (j2, g2) = match proc::job_create(None, 1, 8) {
        Ok(v) => (v, proc::job_gen(v).unwrap_or(0)),
        Err(e) => { crate::log_fatal!("hkind: job_create(2) {:?}", e); return false; }
    };
    let hj2 = match handle::grant_job(owner, j2, g2, rights) {
        Ok(h) => h,
        Err(e) => { crate::log_fatal!("hkind: grant_job(2) {:?}", e); return false; }
    };
    let jd2 = proc::job_destroy(j2).is_ok();
    // 另两张表的同一个 ABA（gen 必须活过销毁）：复用这格再建一个 Job，旧 `(slot, gen)` 仍对不上。
    let j3 = proc::job_create(None, 1, 8);
    let job_aba = match j3 {
        Ok(v) => {
            let back = v == j2 && !proc::job_live(j2, g2);
            proc::job_destroy(v).ok();
            back
        }
        Err(_) => false,
    };
    let split_ok = jd2 && job_aba && handle::resolve(hj2, owner, 0).is_ok() && !proc::job_live(j2, g2);
    // 这一格只是证人，不留句柄在表里：⑥/⑦ 的账要按"只剩 ASpace 那一个"算
    handle::close(hj2, owner).ok();
    let as_live = handle::resolve(ha, owner, 0)
        .map(|(o, _)| matches!(o, handle::ObjRef::ASpace { slot, .. } if slot == slot_a))
        .unwrap_or(false);
    let n0 = handle::counters().no_such;
    drop(a);
    let as_stale = handle::resolve(ha, owner, 0).is_err() && handle::counters().no_such > n0;
    // ABA 证人（P5c-3a 补的）：**复用同一格再建一张 AS**，旧句柄仍然必须解析不过。
    // 只判"销毁之后"不够：销毁若把 gen 复位成 0，下一张 AS 复用这格又变 1，
    // 旧句柄的 (slot, gen) 就重新匹配上了——世代号白加（本轮实测第一版正是这样）。
    let a_b = mm::aspace_new();
    let ab_slot = a_b.as_ref().map(|h| h.slot());
    let as_aba = ab_slot == Some(slot_a)
        && handle::resolve(ha, owner, 0).is_err()
        && mm::aspace_live(slot_a, mm::aspace_gen(slot_a).unwrap_or(0));
    drop(a_b);

    // ⑤ Thread：任务是槽 + id 两格；terminate 之后槽标 Free ⇒ 同一个句柄 `NoSuch`
    let gi = match crate::sched::spawn(kinds_sleep) {
        Ok(g) => g,
        Err(_) => { crate::log_fatal!("hkind: spawn 失败"); return false; }
    };
    let th_id = crate::sched::id_of(gi);
    let ht = match handle::grant_thread(owner, gi, th_id, rights) {
        Ok(h) => h,
        Err(e) => { crate::log_fatal!("hkind: grant_thread {:?}", e); return false; }
    };
    let th_live = handle::resolve(ht, owner, 0)
        .map(|(o, _)| matches!(o, handle::ObjRef::Thread { gidx, .. } if gidx == gi))
        .unwrap_or(false);
    let t1 = crate::sched::terminate_task(gi);
    // C4 的形状是**两半**：句柄层看不见线程死亡（设计上不判，见 grant_thread），
    // sched 那侧看得见 ⇒ 安全性由消费方（c-3 的 thread_create/process_start）兜住。
    // 只写"resolve 报错"会把这条分工判成假的。
    let th_gone = t1
        && !crate::sched::thread_live(gi, th_id)
        && crate::sched::id_of(gi) == th_id
        && handle::resolve(ht, owner, 0).is_ok();

    // ⑥ close 不销毁本体：关到只剩"内核那一份都没有"，三本账一个都不能动
    let _ = handle::close(hj, owner);
    let _ = handle::close(hp, owner);
    let _ = handle::close(ht, owner);
    let (jp1, _) = proc::job_residual();
    let (pp1, _) = proc::proc_residual();
    let noclose_ok = jp1 == jp0 + 1 && pp1 == pp0 + 1 && mm::aspace_count() == as0
        && handle::live() == lv0 + 1;

    // ⑦ revoke 只摘名字：撤掉这一路剩下的那一个句柄（ASpace），本体账不变
    let rv = handle::revoke_task(owner.0, owner.1);
    let rev_ok = rv == 1 && handle::live() == lv0;

    // 收场：对象按各自的显式路径销毁（进程先弃、Job 后销，反了就是 Denied）
    let disc = proc::proc_discard(p).is_ok();
    let jdel = proc::job_destroy(job).is_ok();
    let ls1 = sync::stats();
    let lock_ok = ls1.order_violations == ls0.order_violations && ls1.reentrant_hits == ls0.reentrant_hits;
    let base_ok = disc && jdel && handle::live() == lv0
        && proc::job_residual().0 == jp0 && proc::proc_residual().0 == pp0
        && mm::aspace_count() == as0;
    crate::log_info!(
        "hkind(P5c-3a): CREATE={} proc={} 活性分工={} AS活={} AS世代={} AS复用ABA={} 线程活={} 线程撤销={} close不动本体={} revoke={} 锁序=(viol{}->{}/reent{}->{}) 基线=(live{}->{} AS{}->{} job{}->{} proc{}->{})",
        create_ok, proc_ok, split_ok, as_live, as_stale, as_aba, th_live, th_gone, noclose_ok, rev_ok,
        ls0.order_violations, ls1.order_violations, ls0.reentrant_hits, ls1.reentrant_hits,
        lv0, handle::live(), as0, mm::aspace_count(), jp0, proc::job_residual().0,
        pp0, proc::proc_residual().0);
    let ok = create_ok && proc_ok && split_ok && as_live && as_stale && as_aba
        && th_live && th_gone && noclose_ok && rev_ok && lock_ok && base_ok;
    if !ok {
        crate::log_fatal!(
            "hkind: 判据不成立 CREATE={} proc={} 活性分工={} AS活={} AS世代={} AS复用ABA={} 线程={} 线程撤={} close={} revoke={} 锁序={} 收场={}",
            create_ok, proc_ok, split_ok, as_live, as_stale, as_aba, th_live, th_gone,
            noclose_ok, rev_ok, lock_ok, base_ok);
    }
    // ASpace 那个句柄在 ⑦ 已经被 revoke 摘走；a 已经 drop，这里没有 leftovers
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_HANDLE_KINDS, t_handle_kinds);
/// 一个只自旋、自己不会收工的工人：给 `block_task`/`wake_task` 当被试对象。
///
/// **必须合作让出**：这条任务生来 Runnable，而 `t_handle_transfer` 在 `block_task` 之前
/// 会经过带 window 的锁等待——那一下的 tick 完全可能把它调度上来。它自带 IF=0（内核任务
/// 的 IF 随任务），一个不主动让出的无限自旋就再也不会被抢占 ⇒ 整机静默（§377 的 QMP 现场：
/// BSP RIP 落在 `tsc::spin`、IF=0、AP 全在 hlt）。`yield_now` 走 `int 0xF0`，不需要 IF。
#[cfg(feature = "handles")]
fn tr_worker() -> ! {
    loop {
        crate::tsc::spin(2_000);
        crate::sched::yield_now();
    }
}

/// P5c-3a 底座那一半的**真实调用者**：`handle::transfer` / `transfer_rollback`、
/// `sched::block_task`、`mm::aspace_new_kernel` / `aspace_destroy`。
/// 这四样在 11/15/16 落地之前只有实现没有调用者（硬约束 2），所以本用例就是它们的调用者，
/// 同时把"转移即失效""回滚不留中间态""内核侧 AS 的所有权与幂等销毁"写成可判的读数。
#[cfg(feature = "handles")]
fn t_handle_transfer() -> bool {
    use crate::{handle, sync, vmo};
    let from: (usize, u32) = (4, 8101);
    let to: (usize, u32) = (5, 8202);
    let lv0 = handle::live();
    let c0 = handle::counters();
    let f0 = mm::free_frames();
    let as0 = mm::aspace_count();
    if vmo::vmo_count() != 0 || as0 != 0 {
        crate::log_fatal!("tr: 前提失效，进来已有对象 vmo={} as={}", vmo::vmo_count(), as0);
        return false;
    }

    // ① 转移：新句柄可用、旧句柄当场 Stale、两个计数各涨各的
    let id = match vmo::vmo_create(1) {
        Ok(v) => v,
        Err(e) => { crate::log_fatal!("tr: create {:?}", e); return false; }
    };
    let rights = handle::RIGHT_READ | handle::RIGHT_DUP | handle::RIGHT_TRANSFER;
    // 先 grant（它自己加一份引用）再交出创建者那一份——顺序反了就是 unref 到 0 把对象销毁，
    // grant 当场 NoSuch（本用例第一版就是这么红的）
    let h1 = match handle::grant_vmo(from, id, rights) {
        Ok(h) => h,
        Err(e) => { crate::log_fatal!("tr: grant {:?}", e); return false; }
    };
    vmo::vmo_unref(id);
    let h2 = match handle::transfer(h1, from, to) {
        Ok(h) => h,
        Err(e) => { crate::log_fatal!("tr: transfer {:?}", e); return false; }
    };
    let new_owner_ok = handle::vmo_of(h2, to, handle::RIGHT_READ).is_ok();
    let old_stale = matches!(handle::vmo_of(h1, from, handle::RIGHT_READ), Err(handle::HErr::Stale));
    let c1 = handle::counters();
    let count_ok = c1.transfers == c0.transfers + 1 && c1.stale > c0.stale
        // 转移**不占新格子**（决策 4：表里还是那 16 格，只是名字换了主人）
        && handle::live() == lv0 + 1;
    // ② 类型/kind 跟着走：同一个 VMO 槽，不是复制出一个新对象
    let same_obj = handle::vmo_of(h2, to, handle::RIGHT_READ).ok() == Some(id);
    // ③ 没有 TRANSFER 权限 ⇒ Denied（计数与 Stale 分开）
    let h3 = match handle::grant_vmo(from, id, handle::RIGHT_READ | handle::RIGHT_DUP) {
        Ok(h) => h,
        Err(e) => { crate::log_fatal!("tr: grant3 {:?}", e); return false; }
    };
    let c2 = handle::counters();
    let no_right = matches!(handle::transfer(h3, from, to), Err(handle::HErr::Denied))
        && handle::counters().denied > c2.denied;
    // 自己转自己必须是形状非法，不是"静默成功"
    let self_tr = matches!(handle::transfer(h2, to, to), Err(handle::HErr::Invalid));

    // ④ 回滚：owner 改回 from，且**中间态那个新句柄当场失效**（再 bump 一次世代）
    // 回滚**交回一个可用名字**（P5c-3 的 refinement）：bump 之后 h1/h2 都死了，
    // 只有这个新名字能 close 得掉那格；只返回 () 的话那格就是孤儿（实测漏一份引用与一帧）。
    let h4 = match handle::transfer_rollback(h2, to, from) {
        Ok(h) => h,
        Err(e) => { crate::log_fatal!("tr: rollback {:?}", e); return false; }
    };
    let back_ok = handle::vmo_of(h4, from, handle::RIGHT_READ).is_ok()
        && handle::vmo_of(h2, from, handle::RIGHT_READ).is_err()
        && handle::vmo_of(h1, from, handle::RIGHT_READ).is_err()
        && handle::counters().transfers == c1.transfers + 1;
    // 回滚点不在那个状态上（已被别的核接走/已关掉）⇒ 明确 NoSuch，绝不硬改
    let re_bad = matches!(
        handle::transfer_rollback(h2, to, from),
        Err(handle::HErr::NoSuch) | Err(handle::HErr::Invalid)
    );

    // ④b **回滚的连带后果（本用例实测撞出来的）**：回滚再 bump 一次世代，所以**发送方手里那个
    // 旧句柄也已经失效** ⇒ 那格名字谁都 `close` 不掉，只有 `revoke_task(from)` 收得走。
    // 只回滚不 revoke 的代价不是"少一格名字"，而是永久漏一份 VMO 引用与一帧
    // （实测 `live0->1 vmo1 free 少 1 帧`，把后面 14 格用例的收尾闸全打红）。
    // ⇒ 16 号的失败路径必须**连着 revoke 一起走**，这是设计 §10.3 第 7 步"整条装载序列回滚"的一部分。
    let sender_dead = matches!(handle::close(h1, from), Err(handle::HErr::Stale));
    let restored_closes = handle::close(h4, from).is_ok();

    // ⑤ 内核侧 AS：建、数、销、二次销（幂等）、越界槽
    let k1 = match mm::aspace_new_kernel() {
        Some(v) => v,
        None => { crate::log_fatal!("tr: aspace_new_kernel 失败"); return false; }
    };
    let created_ok = mm::aspace_count() == as0 + 1 && mm::aspace_live(k1.0, k1.1);
    let first_destroy = mm::aspace_destroy(k1.0);
    let second_destroy = mm::aspace_destroy(k1.0);
    let out_of_range = mm::aspace_destroy(u16::MAX);
    let destroy_ok = first_destroy && !second_destroy && !out_of_range
        && mm::aspace_count() == as0;
    // 复用同一格再建一次：世代必须对不上旧读数（与 hkind 的 ABA 格同一口径，但走内核侧入口）
    let k2 = mm::aspace_new_kernel();
    let aba_ok = match k2 {
        Some((slot, gen)) => {
            let r = slot == k1.0 && gen != k1.1 && !mm::aspace_live(slot, k1.1);
            mm::aspace_destroy(slot);
            r
        }
        None => false,
    };

    // ⑥ block_task：停住一个不是当前的 Runnable，wake 放回来；停自己/停已死的不许动
    crate::sched::init_boot_task();
    crate::sched::start_workers();
    let me = crate::arch::x86_64::cpu::self_slot();
    let gi = match crate::sched::spawn(tr_worker) {
        Ok(g) => g,
        Err(_) => { crate::log_fatal!("tr: spawn 失败"); return false; }
    };
    let tok = sync::WaitToken { queue: 15, seq: 0xA11C };
    let parked = crate::sched::block_task(gi, tok)
        && crate::sched::state_of(gi) == crate::sched::TaskState::Blocked(tok);
    // 停一个**正在 CPU 上跑**的任务必须是无效操作（那是 `block_current` 的活，它还要负责让出）。
    // **诚实记一笔**：这一格证的是"Running 不许被 block_task 改写"，**不是** `block_task` 里
    // 那道 `current_of(cpu) == gidx` 守卫——M27 把那道守卫删掉之后本用例仍然全绿，
    // 因为当前任务的状态是 `Running`，前一个条件已经把它挡住了。
    // 那道守卫按 ADR-054 的口径**降级为结构性论证**（防将来有人先把它标成 Runnable 再来停），
    // 不写成"已实测"。
    let self_no = !crate::sched::block_task(crate::sched::current_of(me), tok);
    // 陈旧 token 的 wake 不放人（ADR-053 决策 4 的口径），同 token 才放
    let stale_wake = !crate::sched::wake_task(gi, sync::WaitToken { queue: 15, seq: 0xDEAD });
    let still_blocked = crate::sched::state_of(gi) == crate::sched::TaskState::Blocked(tok);
    let woke = crate::sched::wake_task(gi, tok)
        && crate::sched::state_of(gi) == crate::sched::TaskState::Runnable;

    // 收场：按"整条装载序列回滚"的口径收 —— h3 还能 close，h1/h2 都已 Stale，
    // 那格只能靠 revoke_task(from) 收走（④b 就是它的证人）
    handle::close(h3, from).ok();
    handle::close(h2, from).ok();
    let revoked_from = handle::revoke_task(from.0, from.1);
    handle::revoke_task(to.0, to.1);
    // 回滚给回来的名字已经 close 掉了 ⇒ revoke 这边应当一无所获（0 格），
    // 这正是"不再需要大范围撤销"的证人
    let rollback_collected = sender_dead && restored_closes && revoked_from == 0;
    let _ = crate::sched::terminate_task(gi);
    let base_ok = rollback_collected && handle::live() == lv0 && vmo::vmo_count() == 0
        && mm::free_frames() == f0 && mm::aspace_count() == as0
        && crate::sched::state_of(gi) == crate::sched::TaskState::Free;
    crate::log_info!(
        "tr(P5c-3a): 转移后可用={} 旧句柄Stale={} 计数=(transfers{}->{}) 同对象={} 无权限拒={} 自转拒={} 回滚到位={} 二次回滚拒={} 回滚交回名字={} AS建销=(1{} 2{} 越界{}) ABA={} 停={} 停Running拒={} 陈旧wake={} 唤醒={} 基线=(live{}->{} vmo{} free{}->{} as{})",
        new_owner_ok, old_stale, c0.transfers, handle::counters().transfers, same_obj,
        no_right, self_tr, back_ok, re_bad, rollback_collected, first_destroy, second_destroy,
        out_of_range, aba_ok, parked, self_no, stale_wake && still_blocked, woke,
        lv0, handle::live(), vmo::vmo_count(), f0, mm::free_frames(), mm::aspace_count());
    let ok = new_owner_ok && old_stale && count_ok && same_obj && no_right && self_tr
        && back_ok && re_bad && rollback_collected && created_ok && destroy_ok && aba_ok
        && parked && self_no && stale_wake && still_blocked && woke && base_ok;
    if !ok {
        crate::log_fatal!(
            "tr: 判据不成立 转移={} 旧Stale={} 计数={} 同对象={} 无权限={} 自转={} 回滚={} 二次={} 交回名字={} AS={} ABA={} 停={} 停Running拒={} 陈旧={} 唤醒={} 收场={}",
            new_owner_ok, old_stale, count_ok, same_obj, no_right, self_tr, back_ok, re_bad,
            rollback_collected, created_ok && destroy_ok, aba_ok, parked, self_no,
            stale_wake && still_blocked, woke, base_ok);
    }
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_HANDLE_TRANSFER, t_handle_transfer);

// ---- ADR-075（W3 P5c-3）11/15/16 三个号：进程/线程/StartupInfo ----
//
// 形状照 `t_vmo_syscalls`：**工人跑号**（映射挂工人袋里，收工后由 reap 还），
// 父任务等它收工、读走结果、再销毁进程与 Job。子线程的代码页只放 `jmp .`（EB FE）：
// 本刀证的是"回填完才放它跑、首参确实是那一页的 VA"，**子进程真读真用那一格留给 c-3b 的探针**。

#[cfg(feature = "handles")]
static PROC_SYS: [core::sync::atomic::AtomicU64; 32] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 32];

#[cfg(feature = "handles")]
fn proc_sys_worker() -> ! {
    use crate::arch::x86_64::trap::TrapFrame;
    use crate::handle::{self, Handle, RIGHT_CREATE, RIGHT_DUP, RIGHT_READ, RIGHT_TRANSFER};
    use crate::sched;
    use crate::user::{
        self, ROLE_JOB, ROLE_SELF_ASPACE, ROLE_SELF_PROC, ROLE_SELF_THREAD,
        SI_DESC_BYTES, SI_DESC_HANDLE, SI_DESC_KIND, SI_DESC_ROLE, SI_MAGIC, SI_OFF_HANDLES,
        SI_OFF_NHANDLES, SYS_ASPACE_MAP, SYS_PROCESS_CREATE, SYS_PROCESS_KILL, SYS_PROCESS_START,
        SYS_THREAD_CREATE, syscall_dispatch,
    };
    use crate::{proc, vmo};
    let put = |i: usize, v: u64| PROC_SYS[i].store(v, core::sync::atomic::Ordering::Release);
    let bail = |code: u64| -> ! {
        put(25, code);
        sched::finish_current();
        sched::yield_now();
        loop { crate::tsc::spin(1000); }
    };
    let Some(owner) = sched::current_identity() else { bail(1) };
    let mut f = TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    };
    // 根 Job 由内核持有、只在这里出示（使用者裁决 2026-11-10：产品启动路径不授予）
    let job = match proc::job_create(None, 2, 64) { Ok(v) => v, Err(_) => bail(2) };
    let jgen = proc::job_gen(job).unwrap_or(0);
    put(0, job as u64);
    let hj_plain = match handle::grant_job(owner, job, jgen, RIGHT_READ | RIGHT_DUP) {
        Ok(h) => h, Err(_) => bail(3),
    };
    let hj = match handle::grant_job(owner, job, jgen, RIGHT_READ | RIGHT_DUP | RIGHT_CREATE | RIGHT_TRANSFER) {
        Ok(h) => h, Err(_) => bail(4),
    };
    // ① 无 CREATE 的 Job 句柄造不出进程（-4），带 CREATE 的可以
    f.rax = SYS_PROCESS_CREATE; f.rdi = hj_plain.0; f.rsi = 0; f.rdx = 0; f.r10 = 0;
    syscall_dispatch(&mut f);
    put(5, f.rax);
    f.rax = SYS_PROCESS_CREATE; f.rdi = hj.0;
    syscall_dispatch(&mut f);
    let hp = Handle(f.rax);
    put(6, hp.0);
    let (pid, pgen) = match handle::resolve(hp, owner, 0) {
        Ok((handle::ObjRef::Proc { slot, gen }, _)) => (slot, gen),
        _ => bail(5),
    };
    put(2, pid as u64); put(3, pgen as u64);
    let aslot = match proc::proc_aspace(pid, pgen) { Some((s, _)) => s, None => bail(6) };
    put(4, aslot as u64);

    // 三页都经 14 号铺进**子 AS**（rdx = Proc 句柄，决策 8 的那条别名）
    let code = match vmo::vmo_create(1) { Ok(v) => v, Err(_) => bail(7) };
    let stack = match vmo::vmo_create(1) { Ok(v) => v, Err(_) => bail(8) };
    let si = match vmo::vmo_create(1) { Ok(v) => v, Err(_) => bail(9) };
    // 代码页只放 `jmp .`：本刀不证"子进程读懂了什么"，只证它被放出来跑过
    if vmo::vmo_write(code, 0, &[0xEB, 0xFE]) != Ok(2) { bail(10) }
    let hc = match handle::grant_vmo(owner, code, RIGHT_READ | handle::RIGHT_WRITE | handle::RIGHT_MAP) {
        Ok(h) => h, Err(_) => bail(11),
    };
    let hs = match handle::grant_vmo(owner, stack, RIGHT_READ | handle::RIGHT_WRITE | handle::RIGHT_MAP) {
        Ok(h) => h, Err(_) => bail(12),
    };
    let hi = match handle::grant_vmo(owner, si, RIGHT_READ | handle::RIGHT_WRITE | handle::RIGHT_MAP) {
        Ok(h) => h, Err(_) => bail(13),
    };
    vmo::vmo_unref(code); vmo::vmo_unref(stack); vmo::vmo_unref(si);
    let base = 0x2_4000_0000u64;
    let mut map = |h: Handle, flags: u64, va: u64| -> u64 {
        f.rax = SYS_ASPACE_MAP; f.rdi = h.0; f.rsi = flags; f.rdx = hp.0; f.r10 = va;
        syscall_dispatch(&mut f);
        f.rax
    };
    let code_va = map(hc, 2, base);            // bit1 = X
    let stack_va = map(hs, 1, base + 0x1000);  // bit0 = W
    let si_va = map(hi, 0, base + 0x2000);     // 只读
    put(7, code_va); put(8, stack_va); put(9, si_va);
    if code_va != base || stack_va != base + 0x1000 || si_va != base + 0x2000 { bail(14) }

    // ② 15：入口没映射必须拒；映好了则建出一条**停住**的线程
    f.rax = SYS_THREAD_CREATE; f.rdi = hp.0; f.rsi = base + 0x8000; f.rdx = stack_va + 0x1000 - 16; f.r10 = 0;
    syscall_dispatch(&mut f);
    put(10, f.rax);
    f.rax = SYS_THREAD_CREATE; f.rdi = hp.0; f.rsi = code_va; f.rdx = stack_va + 0x1000 - 16; f.r10 = 0;
    syscall_dispatch(&mut f);
    let ht = Handle(f.rax);
    put(11, ht.0);
    let (gidx, tid) = match handle::resolve(ht, owner, 0) {
        Ok((handle::ObjRef::Thread { gidx, id }, _)) => (gidx, id),
        _ => bail(15),
    };
    put(12, gidx as u64); put(13, tid as u64);
    put(14, matches!(sched::state_of(gidx), sched::TaskState::Blocked(_)) as u64);
    put(15, sched::runs_of(gidx));

    // ③ 16：形状不对（魔数错）必须拒，而且**一条都不许转移**
    let mut hdr = [0u8; SI_OFF_HANDLES];
    hdr[0..4].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
    if vmo::vmo_write(si, 0, &hdr) != Ok(hdr.len()) { bail(16) }
    f.rax = SYS_PROCESS_START; f.rdi = hp.0; f.rsi = ht.0; f.rdx = hi.0; f.r10 = si_va;
    syscall_dispatch(&mut f);
    put(16, f.rax);
    put(17, handle::resolve(hj, owner, 0).is_ok() as u64); // 旧 Job 句柄必须还活着

    // 正确的表：magic + ABI + 一条 ROLE_JOB 转移
    hdr[0..4].copy_from_slice(&SI_MAGIC.to_le_bytes());
    hdr[4..6].copy_from_slice(&(user::ABI_MAJOR as u16).to_le_bytes());
    hdr[6..8].copy_from_slice(&(user::ABI_MINOR as u16).to_le_bytes());
    hdr[8..12].copy_from_slice(&1u32.to_le_bytes());
    if vmo::vmo_write(si, 0, &hdr) != Ok(hdr.len()) { bail(17) }
    let mut d = [0u8; SI_DESC_BYTES];
    d[SI_DESC_ROLE..SI_DESC_ROLE + 4].copy_from_slice(&ROLE_JOB.to_le_bytes());
    d[SI_DESC_HANDLE..SI_DESC_HANDLE + 8].copy_from_slice(&hj.0.to_le_bytes());
    if vmo::vmo_write(si, SI_OFF_HANDLES, &d) != Ok(SI_DESC_BYTES) { bail(18) }
    f.rax = SYS_PROCESS_START; f.rdi = hp.0; f.rsi = ht.0; f.rdx = hi.0; f.r10 = si_va;
    syscall_dispatch(&mut f);
    put(18, f.rax);

    // 页额度：三页（代码/数据兼栈/StartupInfo）都铺进了这个 Job 名下进程的 AS ⇒ 应当记 3
    put(28, proc::job_used_pages(job).unwrap_or(u64::MAX));
    // 超额必须拒：另造一个 max_pages=1 的 Job，往它名下进程的 AS 铺一个**两页**的对象
    let job2 = match proc::job_create(None, 1, 1) { Ok(v) => v, Err(_) => bail(20) };
    let p3 = match proc::proc_create(job2) { Ok(v) => v, Err(_) => bail(21) };
    let (as3, ag3) = match mm::aspace_new_kernel() { Some(v) => v, None => bail(22) };
    if proc::proc_set_aspace(p3, as3, ag3).is_err() { bail(23) }
    let g3 = proc::proc_gen(p3).unwrap_or(0);
    let hp3 = match handle::grant_proc(owner, p3, g3, handle::RIGHT_READ | handle::RIGHT_MAP) {
        Ok(h) => h, Err(_) => bail(24),
    };
    let v2 = match vmo::vmo_create(2) { Ok(v) => v, Err(_) => bail(25) };
    let hv2 = match handle::grant_vmo(owner, v2, handle::RIGHT_READ | handle::RIGHT_MAP) {
        Ok(h) => h, Err(_) => bail(26),
    };
    vmo::vmo_unref(v2);
    f.rax = SYS_ASPACE_MAP;
    f.rdi = hv2.0;
    f.rsi = 1;
    f.rdx = hp3.0;
    f.r10 = 0x3_8000_0000;
    syscall_dispatch(&mut f);
    put(29, f.rax);
    put(30, proc::job_used_pages(job2).unwrap_or(u64::MAX));
    let _ = handle::close(hv2, owner);
    let _ = handle::close(hp3, owner);
    let _ = proc::proc_discard(p3);
    let _ = proc::job_destroy(job2);

    // 读回内核回填的东西（第二台仪器：内核自己再读一遍那一页）
    let mut nh = [0u8; 4];
    let nh_ok = vmo::vmo_read(si, SI_OFF_NHANDLES, &mut nh) == Ok(4);
    put(19, if nh_ok { u32::from_le_bytes(nh) as u64 } else { u64::MAX });
    let mut area = [0u8; 4 * SI_DESC_BYTES];
    if vmo::vmo_read(si, SI_OFF_HANDLES, &mut area) != Ok(area.len()) { bail(19) }
    let rd32 = |b: usize| -> u32 {
        let mut x = [0u8; 4]; x.copy_from_slice(&area[b..b + 4]); u32::from_le_bytes(x)
    };
    let rd64 = |b: usize| -> u64 {
        let mut x = [0u8; 8]; x.copy_from_slice(&area[b..b + 8]); u64::from_le_bytes(x)
    };
    put(20, rd64(SI_DESC_HANDLE));                       // 转移后的新 Job 句柄值
    put(21, (rd32(SI_DESC_KIND) == user::KIND_JOB) as u64);
    let roles_ok = rd32(SI_DESC_BYTES + SI_DESC_ROLE) == ROLE_SELF_PROC
        && rd32(2 * SI_DESC_BYTES + SI_DESC_ROLE) == ROLE_SELF_ASPACE
        && rd32(3 * SI_DESC_BYTES + SI_DESC_ROLE) == ROLE_SELF_THREAD;
    let kinds_ok = rd32(SI_DESC_BYTES + SI_DESC_KIND) == user::KIND_PROC
        && rd32(2 * SI_DESC_BYTES + SI_DESC_KIND) == user::KIND_ASPACE
        && rd32(3 * SI_DESC_BYTES + SI_DESC_KIND) == user::KIND_THREAD;
    put(22, (roles_ok && kinds_ok) as u64);
    // 首参确实是那一页的 VA（读它的首帧第 10 格 = rdi）
    let rdi = match sched::task_frame(gidx) {
        Some(fr) => {
            // SAFETY: fr 是这条任务内核栈上的真实异常帧（spawn_user 建帧时算过），
            // 23 个 u64 已映射；只读第 10 格，任务此刻已被 16 号放行但读一个数不改状态
            unsafe { core::ptr::read_volatile((fr as usize + 10 * 8) as *const u64) }
        }
        None => u64::MAX,
    };
    put(23, rdi);
    put(24, (!matches!(sched::state_of(gidx), sched::TaskState::Blocked(_))) as u64);
    // D3 的证人必须**真的拿旧句柄去查一次表**：`stale` 是在 `check` 里加的，
    // 转移之后没人查它就永远是 0（第一版只比计数器，结果这一格假红）。
    let stale_seen = matches!(handle::resolve(hj, owner, 0), Err(handle::HErr::Stale));
    put(26, stale_seen as u64);

    // 收场（工人这一侧）：杀子线程 → 关句柄。进程与 Job 留给父任务在 reap 之后销毁
    // （顺序：任务先死、映射再丢、AS 最后销 —— 映射在工人袋里，reap 才丢）
    // 18 号收掉这个进程的全部线程（P6b）：应当正好 1 条（子线程）。
    // 它自己走 terminate_task ⇒ 给进程记收工 ⇒ 父任务那边 proc_reap 才收得掉名额与 AS
    f.rax = SYS_PROCESS_KILL;
    f.rdi = hp.0;
    f.rsi = 0;
    f.rdx = 0;
    f.r10 = 0;
    syscall_dispatch(&mut f);
    put(27, f.rax);
    // 子线程被 18 号收掉 ⇒ release_owned 退账 ⇒ 这个 Job 的用量必须回 0
    put(31, proc::job_used_pages(job).unwrap_or(u64::MAX));
    let _ = handle::close(hc, owner);
    let _ = handle::close(hs, owner);
    let _ = handle::close(hi, owner);
    let _ = handle::close(ht, owner);
    let _ = handle::close(hp, owner);
    let _ = handle::close(hj_plain, owner);
    let _ = handle::revoke_task(owner.0, owner.1);
    put(25, 0);
    sched::finish_current();
    sched::yield_now();
    loop { crate::tsc::spin(1000); }
}

/// P5c-3：11/15/16 三个号的内核侧证人（子进程真读真用那一格在 c-3b 的探针里）。
#[cfg(feature = "handles")]
fn t_process_startup() -> bool {
    use crate::{handle, proc, sched, vmo};
    use crate::arch::x86_64::{apic, cpu};
    sched::init_boot_task();
    sched::start_workers();
    if crate::clock::current().is_none() { crate::calibrate_clock_once(); }
    // 句柄基线（§463）：记在**授出任何句柄之前**，与下面 `f0`/`va0` 同一位置。
    // 收尾那格判的是「本用例授出的句柄回到基线」，不判「全系统归零」——句柄是多主人
    // 资源，`.ktests` 的顺序由链接器决定，`== 0` 会把**别人**的残留算到这条用例头上。
    // 下面那道闸今天仍要求干净房间，所以此处 `h0` 必为 0（判据等价）；但判据从此不
    // 依赖那道闸还在——闸一旦放宽，基线法照旧成立。
    let h0 = handle::live();
    if proc::proc_residual().0 != 0 || proc::job_residual().0 != 0 || mm::aspace_count() != 0
        || vmo::vmo_count() != 0 || handle::live() != 0 {
        crate::log_fatal!("psys: 前提失效，进来就有残留");
        return false;
    }
    let f0 = mm::free_frames();
    let va0 = mm::reservation_count();
    let mv0 = crate::resource::live_of(crate::user::MOD_USER);
    let c0 = handle::counters();
    let was_running = apic::timer_running();
    if !was_running { apic::timer_start().ok(); }
    for a in PROC_SYS.iter() { a.store(0, core::sync::atomic::Ordering::Relaxed); }
    let g = match sched::spawn(proc_sys_worker) { Ok(v) => v, Err(_) => { crate::log_fatal!("psys: spawn 失败"); return false; } };
    // 试跑#3 s2/s17 `等=false`：16 个窗（8GHz 假设下 ≈0.5 s@2.6GHz）被 10 路并发宿主的
    // vCPU 停顿吃穿，而工人结果与收场全齐。单次等待给足 window_cycles(1200)（实测档 ~37 s），
    // 正常路径仍由收工事件唤醒，耗时不变。
    let waited = apic::with_interrupts(|| sched::wait_for_task(g, crate::clock::window_cycles(1200)));
    let rel0 = sched::reap_released();
    let _ = sched::terminate_task(g);
    let drained = crate::ktests::common::drained_or_free(rel0, g);
    if !was_running { apic::timer_stop().ok(); }
    let r: [u64; 32] = core::array::from_fn(|i| PROC_SYS[i].load(core::sync::atomic::Ordering::Acquire));
    if r[25] != 0 {
        crate::log_fatal!("psys: 工人半路退场 code={} 原始={:?}", r[25], r);
        return false;
    }
    let (job, pid) = (r[0] as u16, r[2] as u16);
    // 映射已经在 reap 里丢掉了，这才轮到销毁进程（它名下那张 AS 由 proc_reap/discard 还）
    // 被杀的线程已经把进程标成终止态（`terminate_task` 现在会给进程记一笔收工），
    // 所以这里走 `proc_reap` 而不是 `proc_discard`（后者的闸要求 SIG_RUNNING）
    let disc = proc::proc_reap(pid).is_ok();
    let jdel = proc::job_destroy(job).is_ok();
    let create_ok = r[5] == crate::user::E_DENIED && handle::Handle(r[6]).unpack().is_some();
    let alias_ok = r[7] == 0x2_4000_0000 && r[8] == 0x2_4000_1000 && r[9] == 0x2_4000_2000;
    let thread_ok = r[10] == crate::user::E_INVALID && handle::Handle(r[11]).unpack().is_some()
        && r[14] == 1 && r[15] == 0;
    let shape_ok = r[16] == crate::user::E_INVALID && r[17] == 1;
    let start_ok = r[18] == 0 && r[19] == 4 && r[20] != 0 && r[21] == 1 && r[22] == 1;
    let arg_ok = r[23] == r[9] && r[24] == 1;
    // D3：转移之后父进程那个旧 Job 句柄必须 Stale，而且计数对得上
    let stale_ok = r[26] == 1 && handle::counters().stale > c0.stale;
    let kill_ok = r[27] == 1;
    // 页额度三格：记满 3、超额拒且用量不涨、子线程死后退干净
    let quota_ok = r[28] == 3 && r[29] == crate::user::E_EXHAUSTED && r[30] == 0 && r[31] == 0;
    // **比基线，不比 0**（§463）。psys 收场必须回到进来时的句柄数：多一格是漏关，
    // 少一格是误清别人的表项，两种都红。
    // **ADR-395**：用 MOD_USER 活帧代替全局 free_frames。
    // 全局计数在 ktests 窗口里会被并发 worker/tick 污染（q2 先例）。
    let mv1 = crate::resource::live_of(crate::user::MOD_USER);
    let base_ok = drained && disc && jdel && handle::live() == h0 && vmo::vmo_count() == 0
        && mv1 == mv0 && mm::reservation_count() == va0
        && mm::aspace_count() == 0 && proc::proc_residual().0 == 0 && proc::job_residual().0 == 0;
    crate::log_info!(
        "psys(P5c-3): 无CREATE拒={} Proc句柄={} 14的Proc别名={} 15停住=(未映射拒{} 句柄{} Blocked{} runs{}) 形状拒且不转移={} 16=(ret{} nhandles{} 新值{:#x} kind{} 三角色{}) 首参={} 放行={} Stale计数={} 18杀={} 页额度=(记{} 超额拒{:#x} 拒后用量{} 退后{}) 收场=(drained{} disc{} jdel{} live{} vmo{} free{}->{} va{}->{} as{})",
        r[5] == crate::user::E_DENIED, handle::Handle(r[6]).unpack().is_some(), alias_ok,
        r[10] == crate::user::E_INVALID, handle::Handle(r[11]).unpack().is_some(), r[14], r[15],
        shape_ok, r[18], r[19], r[20], r[21], r[22], r[23] == r[9], r[24], stale_ok, r[27],
        r[28], r[29], r[30], r[31],
        drained, disc, jdel, handle::live(), vmo::vmo_count(), f0, mm::free_frames(),
        va0, mm::reservation_count(), mm::aspace_count());
    let ok = waited && create_ok && alias_ok && thread_ok && shape_ok && start_ok && arg_ok
        && stale_ok && kill_ok && quota_ok && base_ok;
    if !ok {
        crate::log_fatal!(
            "psys: 判据不成立 等={} 造={} 别名={} 线程={} 形状={} 启动={} 首参={} Stale={} 18杀={} 页额度={} 收场={} 原始={:?}",
            waited, create_ok, alias_ok, thread_ok, shape_ok, start_ok, arg_ok, stale_ok, kill_ok, quota_ok, base_ok, r);
    }
    let _ = cpu::self_slot();
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_PROCESS_STARTUP, t_process_startup);

// ---- P6a（ADR-071 决策 1）：19 object_wait / 17 process_wait + 收工唤醒边 ----
//
// 形状：**工人 W 真阻塞在 19 号上**，另一条线程 T 收工把它唤醒。
// 判据要能分辨"被信号唤醒"与"等到超时"——`task_wait_stats()` 的 signaled/timeouts 两个数就是那把尺子。

#[cfg(feature = "handles")]
static WAIT_SYS: [core::sync::atomic::AtomicU64; 16] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 16];

/// 等待者的 gidx，给 T 用来**等到它真的阻塞了再收工**（P7 修的一处判据竞态）。
/// 原来 T 只自旋固定 5M 周期就收工：宿主一忙，T 可能先收工，于是 W 走"条件已成立"的快路径
/// ——返回值同样正确，但 `信号` 计数不涨，而判据硬要求"必须被信号唤醒" ⇒ **假红**
/// （实测 raw=[…, 登记9->10, 信号2->2, 醒来已终止1]）。让 T 等 `state_of(W) == Blocked`
/// 就把顺序钉死了：W 一定已阻塞 ⇒ 唤醒只能来自收工出口那条发布边 ⇒ M37 仍然咬得到。
#[cfg(feature = "handles")]
static WAIT_WATCHER: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);
/// 试跑#3 s20：① 号 syscall 从进入到返回的周期数。用来区分两类「信号不涨」：
/// 合法快路径（T 在武装后、阻塞前的检查窗里收工 ⇒ µs 级返回）与丢唤醒（等到 10 s 期限
/// 才被 drain 叫醒、然后看见已终止并返回正确码 ⇒ 计数仍是 信号+0/超时+0）。
/// 阈值取 8 s（① 的时限是 10 s）；宿主停顿已实测到 ~2.86 s，不会把快路径误杀。
#[cfg(feature = "handles")]
static WAIT_CALL_CYCLES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// T：只 spin 一段就收工。它的 `finish_current` 会置进程 signal 并发布等待者。
#[cfg(feature = "handles")]
fn wait_sys_exit_thread() -> ! {
    // 等到等待者真的阻塞（上限硬：发令丢了也不能永远占着槽）
    let w = WAIT_WATCHER.load(core::sync::atomic::Ordering::Acquire);
    if w != u64::MAX {
        // 修复⑫（2026-12-18）：宿主停顿会一次性吃掉几秒的 TSC。50131094721 的
        // run-121（A3 长名行）里 timer ISR 记录到 max=7416535673 cycles（~2.86 s 无 tick），
        // W 的 2000 ms 等待先到点、T 还没跑完 ⇒ 信号 0->0、超时 0->1 ⇒ 判据假红。
        // 预算改用 window_cycles(400)（≈3.2e10 cycles，2.6 GHz 下 12 s 量级），
        // W 的 ① 时限抬到 10 s；外层被测任务窗口同步抬到 window_cycles(1200)，
        // 成功路径仍由事件唤醒，耗时不变。
        let t0 = crate::tsc::now();
        while crate::tsc::now().wrapping_sub(t0) < crate::clock::window_cycles(400) {
            if matches!(crate::sched::state_of(w as usize), crate::sched::TaskState::Blocked(_)) {
                break;
            }
            crate::tsc::spin(20_000);
        }
    }
    crate::tsc::spin(1_000_000);
    crate::sched::finish_current();
    crate::sched::yield_now();
    loop {
        crate::tsc::spin(2_000);
    }
}

#[cfg(feature = "handles")]
fn wait_sys_worker() -> ! {
    use crate::arch::x86_64::trap::TrapFrame;
    use crate::handle::{self, RIGHT_READ};
    use crate::sched;
    use crate::user::{
        self, E_DENIED, E_INVALID, SYS_OBJECT_WAIT, SYS_PROCESS_WAIT, WAIT_TERMINATED, syscall_dispatch,
    };
    use crate::{proc, vmo};
    let put = |i: usize, v: u64| WAIT_SYS[i].store(v, core::sync::atomic::Ordering::Release);
    let bail = |code: u64| -> ! {
        put(15, code);
        sched::finish_current();
        sched::yield_now();
        loop { crate::tsc::spin(1000); }
    };
    let Some(owner) = sched::current_identity() else { bail(1) };
    let mut f = TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    };
    let job = match proc::job_create(None, 4, 64) { Ok(v) => v, Err(_) => bail(2) };
    let p1 = match proc::proc_create(job) { Ok(v) => v, Err(_) => bail(3) };
    let g1 = proc::proc_gen(p1).unwrap_or(0);
    let hp1 = match handle::grant_proc(owner, p1, g1, RIGHT_READ) { Ok(h) => h, Err(_) => bail(4) };
    // 先登记再 spawn（ADR-073 的顺序），T 收工时那条边才看得到 proc_id
    if proc::proc_attach_thread(p1).is_err() { bail(5) }
    // **必须在 spawn T 之前**把自己的 gidx 交出去：否则 T 可能先读到哨兵值就跳过等待，
    // 顺序又变成靠运气（这正是本轮那处假红的成因）
    WAIT_WATCHER.store(sched::current_id() as u64, core::sync::atomic::Ordering::Release);
    let t1 = match sched::spawn(wait_sys_exit_thread) { Ok(v) => v, Err(_) => bail(6) };
    if !sched::set_proc_id(t1, p1) { bail(7) }

    let st0 = sched::task_wait_stats();
    put(0, st0.0);
    put(1, st0.1);
    put(2, st0.2);
    // ① 真阻塞等 T 收工（时限给足：10 s，远大于 T 的观察窗口；见 wait_sys_exit_thread
    // 修复⑫：共享宿主可能停顿数秒，2000 ms 曾在 run-50131094721 被一次 ~2.86 s 停顿吃穿）
    f.rax = SYS_OBJECT_WAIT;
    f.rdi = hp1.0;
    f.rsi = WAIT_TERMINATED;
    f.rdx = 10_000;
    f.r10 = 0;
    let call_t0 = crate::tsc::now();
    syscall_dispatch(&mut f);
    WAIT_CALL_CYCLES.store(
        crate::tsc::now().wrapping_sub(call_t0),
        core::sync::atomic::Ordering::Release,
    );
    put(3, f.rax);
    let st1 = sched::task_wait_stats();
    put(4, st1.0);
    put(5, st1.1);
    put(6, st1.2);
    // 醒来的那一刻进程必须**已经**是终止态（"先置 signal 再唤醒"的可观测后果）
    put(7, proc::proc_is_terminated(p1) as u64);
    put(8, proc::proc_exit_code(p1) as u64);

    // ② 17 是 19 的薄壳：同一个已终止的进程，两个号必须给同一个数
    f.rax = SYS_PROCESS_WAIT;
    f.rdi = hp1.0;
    f.rsi = 0; // 0 = 只查一次
    f.rdx = 0;
    syscall_dispatch(&mut f);
    put(9, f.rax);

    // ③ 超时：另造一个**没有线程**的进程（永远不会收工），时限 20 ms
    let p2 = match proc::proc_create(job) { Ok(v) => v, Err(_) => bail(8) };
    let g2 = proc::proc_gen(p2).unwrap_or(0);
    let hp2 = match handle::grant_proc(owner, p2, g2, RIGHT_READ) { Ok(h) => h, Err(_) => bail(9) };
    let st2 = sched::task_wait_stats();
    f.rax = SYS_OBJECT_WAIT;
    f.rdi = hp2.0;
    f.rsi = WAIT_TERMINATED;
    f.rdx = 20;
    syscall_dispatch(&mut f);
    put(10, f.rax);
    let st3 = sched::task_wait_stats();
    put(11, st3.2 - st2.2); // 这一格必须涨：证它真是等超时的，不是立刻返回

    // ④ 三种拒绝：不认识的信号位、超上限的时限、拿非 Proc 对象来等
    f.rax = SYS_OBJECT_WAIT;
    f.rdi = hp2.0;
    f.rsi = 0x8000_0000;
    f.rdx = 10;
    syscall_dispatch(&mut f);
    let bad_sig = f.rax;
    f.rax = SYS_OBJECT_WAIT;
    f.rdi = hp2.0;
    f.rsi = WAIT_TERMINATED;
    f.rdx = user::WAIT_MAX_MS + 1;
    syscall_dispatch(&mut f);
    let bad_ms = f.rax;
    let vid = match vmo::vmo_create(1) { Ok(v) => v, Err(_) => bail(10) };
    let hv = match handle::grant_vmo(owner, vid, RIGHT_READ) { Ok(h) => h, Err(_) => bail(11) };
    vmo::vmo_unref(vid);
    f.rax = SYS_OBJECT_WAIT;
    f.rdi = hv.0;
    f.rsi = WAIT_TERMINATED;
    f.rdx = 10;
    syscall_dispatch(&mut f);
    put(12, bad_sig);
    put(13, bad_ms);
    put(14, f.rax);
    let _ = E_INVALID;
    let _ = E_DENIED;
    // 收场：p1 已终止走 reap，p2 没线程走 discard；T 的槽由 reap 交回
    let _ = sched::terminate_task(t1);
    let r1 = proc::proc_reap(p1).is_ok();
    let d2 = proc::proc_discard(p2).is_ok();
    let jd = proc::job_destroy(job).is_ok();
    let _ = handle::close(hp1, owner);
    let _ = handle::close(hp2, owner);
    let _ = handle::close(hv, owner);
    let _ = handle::revoke_task(owner.0, owner.1);
    if !(r1 && d2 && jd) { bail(12) }
    put(15, 0);
    sched::finish_current();
    sched::yield_now();
    loop { crate::tsc::spin(1000); }
}

/// P6a 的证人：19/17 两个号 + "收工先置 signal 再发布"那条边。
#[cfg(feature = "handles")]
fn t_object_wait() -> bool {
    use crate::{handle, proc, sched, vmo};
    use crate::arch::x86_64::apic;
    use crate::ktests::common::drain_reap;
    sched::init_boot_task();
    sched::start_workers();
    if crate::clock::current().is_none() { crate::calibrate_clock_once(); }
    // 句柄基线（§463），理由与 `t_process_startup` 同一段：判「回到基线」而不是「全系统归零」。
    let h0 = handle::live();
    if proc::proc_residual().0 != 0 || proc::job_residual().0 != 0 || handle::live() != 0
        || vmo::vmo_count() != 0 {
        crate::log_fatal!("owait: 前提失效，进来就有残留");
        return false;
    }
    let f0 = mm::free_frames();
    let was_running = apic::timer_running();
    if !was_running { apic::timer_start().ok(); }
    for a in WAIT_SYS.iter() { a.store(0, core::sync::atomic::Ordering::Relaxed); }
    let g = match sched::spawn(wait_sys_worker) {
        Ok(v) => v,
        Err(_) => { crate::log_fatal!("owait: spawn 失败"); return false; }
    };
    // 等待要有 tick 才能被唤醒（唤醒在抢占点的 need 闸之后做），所以窗口必须开着
    // 修复⑫：工人内部 ① 的时限已抬到 10 s，主窗口同步抬到 window_cycles(1200)
    //（8 GHz 上限假设下 12 s，2.6 GHz 实测宿主上 ~37 s），保证外层不会先收走工人。
    // 试跑#3 s9/s16 `收场=(等false …)`：1200 窗也被一次更长的宿主停顿吃穿（run 墙钟 +40 s），
    // 结果字段全齐。单次等待抬到 window_cycles(3000)（~96 s，仍在 run timeout 300 内）。
    let waited = apic::with_interrupts(|| sched::wait_for_task(g, crate::clock::window_cycles(3000)));
    let rel0 = sched::reap_released();
    let _ = sched::terminate_task(g);
    // P6c：回收变确定之后，工人可能在窗口里就已经被收掉了 ⇒ 这里再等"释放数涨"会等不到。
    // 判据的意图是"它的资源已经交回去了"，所以**槽已 Free** 同样算数（不是放宽，是换成等价证据）。
    //
    // **ADR-243 更正**：Free 只有在**袋也空了**时才是"资源已交回"的证据。`terminate_task`
    // 在拿队列锁时就标 Free，而 `release_owned` 在放锁之后 ⇒ 存在"Free 但袋里还有映射"的窗口。
    // 那时短路会让 `drain_reap` 不跑，而没有 tick 就没有抢占点，回收脏位永不被消费，
    // 袋里的映射就漏了（同一形状在 `t_q2_workload_slots` 上 14/14 复现）。
    let drained = sched::reap_released() > rel0 || drain_reap()
        || (sched::state_of(g) == sched::TaskState::Free && sched::owned_of(g) == 0);
    if !was_running { apic::timer_stop().ok(); }
    let r: [u64; 16] = core::array::from_fn(|i| WAIT_SYS[i].load(core::sync::atomic::Ordering::Acquire));
    if r[15] != 0 {
        crate::log_fatal!("owait: 工人半路退场 code={} 原始={:?}", r[15], r);
        return false;
    }
    let want = (crate::user::WAIT_TERMINATED << 32) | r[8];
    // 被信号唤醒（不是超时）：registered 与 signaled 都要涨，timeouts 在这一段不许涨。
    // 试跑#3 s20 `阻塞=false`：`醒来已终止1`、返回值正确、超时计数不涨，但 `wait_for_proc`
    // 在武装后查条件时发现进程已终止，走 `Some(exit_code)` 快路径直接返回 ⇒ 信号不涨。
    // 快路径同样是合法结果（ADR-077 补记承认过这条路径），判据接受「有信号涨」**或**
    // 「无信号涨但无超时、返回值正确且醒来已终止」；超时仍以 timeouts 增量为界。
    let woke_by_signal = r[4] > r[0] && r[5] > r[1] && r[6] == r[2];
    // 快路径只在「确实急着返回」时算数：① 时限 10 s，实测到点才醒的丢唤醒是 10 s 量级；
    // 合法快路径是 µs 级，留 8 s 阈值给宿主停顿（实测最长 ~2.86 s）。
    let call_cycles = WAIT_CALL_CYCLES.load(core::sync::atomic::Ordering::Acquire);
    let fast_limit = crate::clock::hz().map_or(0, |h| h.saturating_mul(8));
    let woke_by_fast_path = r[5] == r[1] && r[6] == r[2] && call_cycles < fast_limit;
    let block_ok = r[3] == want && r[7] == 1 && (woke_by_signal || woke_by_fast_path);
    let shell_ok = r[9] == want;
    let timeout_ok = r[10] == 0 && r[11] >= 1;
    let reject_ok = r[12] == crate::user::E_INVALID && r[13] == crate::user::E_INVALID
        && r[14] == crate::user::E_DENIED;
    let st = sched::task_wait_stats();
    // **比基线，不比 0**（§463）。等待者与被等待者都不许把句柄留在表里。
    let base_ok = waited && drained && handle::live() == h0 && vmo::vmo_count() == 0
        && proc::proc_residual().0 == 0 && proc::job_residual().0 == 0
        && mm::free_frames() == f0 && st.3 == 0;
    crate::log_info!(
        "owait(P6a): 阻塞等收工=(ret{:#x} 期望{:#x} 醒来已终止{} 登记{}->{} 信号{}->{} 超时{}->{}) 17薄壳={} 超时=(ret{} timeouts+{}) 三拒=(信号{} 时限{} 非Proc{}) 收场=(等{} drained{} live{} vmo{} free{}->{} 槽满{})",
        r[3], want, r[7], r[0], r[4], r[1], r[5], r[2], r[6], shell_ok,
        r[10], r[11], r[12], r[13], r[14], waited, drained, handle::live(), vmo::vmo_count(),
        f0, mm::free_frames(), st.3);
    let ok = block_ok && shell_ok && timeout_ok && reject_ok && base_ok;
    if !ok {
        crate::log_fatal!(
            "owait: 判据不成立 阻塞={} 薄壳={} 超时={} 拒绝={} 收场={} 原始={:?}",
            block_ok, shell_ok, timeout_ok, reject_ok, base_ok, r);
    }
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_OBJECT_WAIT, t_object_wait);// ---- ADR-074（W3 P4b）12/13/14 三个号 + 退出时归还 ----
//
// 为什么要在**工人任务**里打这三个号而不是在用例上下文里：14 返回的映射挂进的是
// **当前任务**的资源袋，只有任务退出才由 `release_owned` 在锁外 drop。在用例上下文里打号，
// 那份映射会跟着启动任务活到整机停机 ⇒ 帧参考与 VA 保留都回不来，基线格必然红。
// 所以这条用例顺带把 C9 的真正内容证了：**任务退出 ⇒ 映射、VA、帧参考一起回来**。
// 变异：M7 去掉 13 的整段长度预校验 ⇒ 越界格红（且会留下半截写）；
// M8 让 14 不给任务挂袋（直接 forget 映射）⇒ 基线格红；M9 去掉 F_VMO 位 ⇒ ABI 格红。

#[cfg(feature = "handles")]
static VMO_SYS: [core::sync::atomic::AtomicU64; 10] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 10];

#[cfg(feature = "handles")]
fn vmo_sys_worker() -> ! {
    use crate::sched;
    use crate::arch::x86_64::trap::TrapFrame;
    use crate::handle::{Handle, RIGHT_READ};
    use crate::user::{
        COPY_MAX, F_VMO, SYS_ASPACE_MAP, SYS_HANDLE_CLOSE, SYS_HANDLE_DUP, SYS_VMO_CREATE,
        SYS_VMO_WRITE, abi_word, copy_from_user, copy_to_user, syscall_dispatch,
    };
    let put = |i: usize, v: u64| VMO_SYS[i].store(v, core::sync::atomic::Ordering::Release);
    let mut f = TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    };
    // 用户缓冲页：真实映射（user+writable），13 的读方向必须过页面校验
    let va = match mm::alloc_user_va_range(1) {
        Some(v) => v,
        None => { put(0, u64::MAX); sched::finish_current(); sched::yield_now(); loop { crate::tsc::spin(1000); } }
    };
    let frames = match mm::phys_alloc(0, mm::MOD_TEST) {
        Ok(fr) => fr,
        Err(_) => { put(0, u64::MAX); sched::finish_current(); sched::yield_now(); loop { crate::tsc::spin(1000); } }
    };
    let flags = mm::PageFlags::new(true, false, true).ok();
    let map = flags.and_then(|fl| mm::map(va, frames, fl).ok());
    let Some(user_buf) = map else {
        put(0, u64::MAX);
        sched::finish_current();
        sched::yield_now();
        loop { crate::tsc::spin(1000); }
    };
    let pat = [0x5Au8, 1, 2, 3, 4, 5, 6, 7];
    if copy_to_user(&pat, va.0) != Ok(8) {
        put(0, u64::MAX);
        sched::finish_current();
        sched::yield_now();
        loop { crate::tsc::spin(1000); }
    }

    // ① 12：建两页的对象，拿到句柄
    f.rax = SYS_VMO_CREATE;
    f.rdi = 2;
    syscall_dispatch(&mut f);
    let h = f.rax;
    put(0, h);
    // ② 13：从用户缓冲写 8 字节到 offset 0
    f.rax = SYS_VMO_WRITE;
    f.rdi = h;
    f.rsi = 0;
    f.rdx = va.0;
    f.r10 = 8;
    syscall_dispatch(&mut f);
    put(1, f.rax);
    // ③ 长度三态：0 ⇒ -1；COPY_MAX+1 ⇒ -3；对象里放不下 ⇒ -1（整段先校验）
    f.rax = SYS_VMO_WRITE;
    f.rdi = h;
    f.rsi = 0;
    f.rdx = va.0;
    f.r10 = 0;
    syscall_dispatch(&mut f);
    put(2, f.rax);
    f.rax = SYS_VMO_WRITE;
    f.r10 = (COPY_MAX + 1) as u64;
    syscall_dispatch(&mut f);
    put(3, f.rax);
    f.rax = SYS_VMO_WRITE;
    f.rsi = (2 * mm::PAGE - 3) as u64;
    f.r10 = 8;
    syscall_dispatch(&mut f);
    put(4, f.rax);
    // ④ 14：铺进自己的 AS，拿到一个用户 VA；从它读回必须等于写进去的图案
    f.rax = SYS_ASPACE_MAP;
    f.rdi = h;
    f.rsi = 1;
    // **必须显式清 rdx 与 r10**（P5c-2 实测撞出来的，两个都撞了一次）：这一格复用同一个合成帧，
    // 13 号把 `r10` 留成 8、把 `rdx` 留成一个用户 VA，而扩展形里它们分别是"请求的 VA"与"AS 句柄"
    // ⇒ 脏的 rdx 连句柄形状都过不了（`unpack` 拒 ⇒ -1）。
    // 所以决策 6 的承诺准确说法是"旧调用方**把新参数传 0** 行为不变"，
    // **不是**"不传/随便传也不变"——寄存器是调用方负责清零的，这条要写进 ABI 文档。
    f.rdx = 0;
    f.r10 = 0;
    syscall_dispatch(&mut f);
    let mva = f.rax;
    put(5, mva);
    let mut back = [0u8; 8];
    let read_back = copy_from_user(mva, &mut back) == Ok(8) && back == pat;
    // 反向：往映射里写新值，对象那边必须看得到（同一份帧的双向证明）
    let newv = [0xA5u8; 8];
    let wrote = copy_to_user(&newv, mva) == Ok(8);
    let id = crate::handle::vmo_of(Handle(h), crate::sched::current_identity().unwrap_or((0, 0)), RIGHT_READ).ok();
    let mut seen = [0u8; 8];
    let shared = match id {
        Some(i) => crate::vmo::vmo_read(i, 0, &mut seen) == Ok(8) && seen == newv,
        None => false,
    };
    put(6, if read_back && wrote && shared { 1 } else { 0 });
    // ⑤ 权限：dup 到只读之后 13/14 都必须 -4
    f.rax = SYS_HANDLE_DUP;
    f.rdi = h;
    f.rsi = RIGHT_READ as u64;
    syscall_dispatch(&mut f);
    let hro = f.rax;
    f.rax = SYS_VMO_WRITE;
    f.rdi = hro;
    f.rsi = 0;
    f.rdx = va.0;
    f.r10 = 8;
    syscall_dispatch(&mut f);
    put(7, f.rax);
    f.rax = SYS_ASPACE_MAP;
    f.rdi = hro;
    f.rsi = 1;
    f.r10 = 0;
    f.rdx = 0;
    syscall_dispatch(&mut f);
    put(8, f.rax);
    // ⑥ ABI 位读回真实状态
    put(9, abi_word() & F_VMO);
    // 收尾：关两个句柄；映射留在袋里，**退出时**由 reap 还（这正是本用例要证的那条）
    f.rax = SYS_HANDLE_CLOSE;
    f.rdi = h;
    syscall_dispatch(&mut f);
    f.rax = SYS_HANDLE_CLOSE;
    f.rdi = hro;
    syscall_dispatch(&mut f);
    // 用户缓冲页需要**显式** drop：工人收工之后不再返回（它在自旋让出里等着被回收），
    // 局部变量的析构永远不会跑。第一版忘了这一句，基线格红在"少 1 帧、多 1 条 VA 保留"。
    drop(user_buf);
    sched::finish_current();
    loop {
        sched::yield_now();
    }
}

#[cfg(feature = "handles")]
fn t_vmo_syscalls() -> bool {
    use crate::sched;
    use crate::user::{E_DENIED, E_INVALID, E_TOO_LONG, F_VMO};
    use core::sync::atomic::Ordering;
    // 用例自足（P3 撞出来的四条，一条都不能省）：登记要在 spawn 之前、时钟要自己探测
    sched::init_boot_task();
    sched::start_workers();
    if crate::clock::current().is_none() {
        crate::calibrate_clock_once();
    }
    let was_running = crate::arch::x86_64::apic::timer_running();
    if !was_running {
        crate::arch::x86_64::apic::timer_start().ok();
    }
    for i in 0..10 {
        VMO_SYS[i].store(0, Ordering::Relaxed);
    }
    // 句柄基线（§463）：记在**工人起来之前**，与 `f0`/`va0`/`v0` 同一位置。
    // 这一条是本轮**唯一一处真修**：它没有 `live() != 0` 那道入口闸，所以旧判据
    // `live() == 0` 直接就是「全系统归零」——只要排在一条漏过关的用例之后，
    // 这条用例什么也没做错也会红（判据依赖用例顺序）。
    // **没放宽**：工人漏关一个句柄 ⇒ `live()` 比基线多 1，仍然红。
    let h0 = crate::handle::live();
    let f0 = mm::free_frames();
    let va0 = mm::reservation_count();
    let rel0 = sched::reap_released();
    let v0 = crate::vmo::vmo_count();
    let g = match sched::spawn(vmo_sys_worker) {
        Ok(g) => g,
        Err(e) => { crate::log_fatal!("vmosys: spawn {:?}", e); return false; }
    };
    // 试跑#3 s13 `建=false`：8 个窗 ≈0.25 s 被宿主停顿吃穿，工人结果已全部写齐。
    // 与其它单次等待同口径抬到 window_cycles(1200)；正常路径仍按事件唤醒，耗时不变。
    let waited = crate::arch::x86_64::apic::with_interrupts(|| {
        sched::wait_for_task(g, crate::clock::window_cycles(1200))
    });
    let _ = sched::terminate_task(g);
    let drained = crate::ktests::common::drained_or_free(rel0, g);
    if !was_running {
        crate::arch::x86_64::apic::timer_stop().ok();
    }
    let r: [u64; 10] = core::array::from_fn(|i| VMO_SYS[i].load(Ordering::Acquire));
    let create_ok = waited && crate::handle::Handle(r[0]).unpack().is_some();
    let write_ok = r[1] == 8;
    let len_ok = r[2] == E_INVALID && r[3] == E_TOO_LONG && r[4] == E_INVALID;
    let map_ok = r[5] != 0 && r[5] < u64::MAX && r[6] == 1;
    let rights_ok = r[7] == E_DENIED && r[8] == E_DENIED;
    let abi_ok = r[9] == F_VMO;
    // 退出之后：对象、句柄、帧、VA 保留全部回基线（映射是挂在工人袋里的那一份）
    let f1 = mm::free_frames();
    let va1 = mm::reservation_count();
    // **比基线，不比 0**（§463）。
    let base_ok = drained && f1 == f0 && va1 == va0 && crate::vmo::vmo_count() == v0
        && crate::handle::live() == h0;
    crate::log_info!(
        "vmosys(P4b): 建={} 写={} 长度三态={} 映射双向={} 权限={} ABI={} 退出回基线=(drained{} free{}->{} va{}->{} vmo{} live{})",
        create_ok, write_ok, len_ok, map_ok, rights_ok, abi_ok,
        drained, f0, f1, va0, va1, crate::vmo::vmo_count(), crate::handle::live());
    let ok = create_ok && write_ok && len_ok && map_ok && rights_ok && abi_ok && base_ok;
    if !ok {
        crate::log_fatal!(
            "vmosys: 判据不成立 建={} 写={} 长度={} 映射={} 权限={} ABI={} 基线={} 原始={:?}",
            create_ok, write_ok, len_ok, map_ok, rights_ok, abi_ok, base_ok, r);
    }
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_VMO_SYSCALLS, t_vmo_syscalls);

/// 没有 `handles` 的构建里，12/13/14 必须走默认分支回 -1，且 ABI 的 F_VMO 位必须是 0。
/// 这一格与上面那条互斥注册：它证的是"少了一个特性，用户看得见"，不是"号悄悄成功"。
#[cfg(not(feature = "handles"))]
fn t_vmo_numbers_absent() -> bool {
    use crate::sched;
    use crate::arch::x86_64::trap::TrapFrame;
    use crate::user::{E_INVALID, F_VMO, SYS_ASPACE_MAP, SYS_VMO_CREATE, SYS_VMO_WRITE, abi_word, syscall_dispatch};
    sched::init_boot_task();
    let mut f = TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    };
    let mut rets = [0u64; 3];
    for (i, n) in [SYS_VMO_CREATE, SYS_VMO_WRITE, SYS_ASPACE_MAP].iter().enumerate() {
        f.rax = *n;
        f.rdi = 1;
        f.rsi = 0;
        f.rdx = 0;
        f.r10 = 8;
        syscall_dispatch(&mut f);
        rets[i] = f.rax;
    }
    let bit = abi_word() & F_VMO;
    crate::log_info!("vmosys-absent(P4b): 三号返回={:?} F_VMO位={}", rets, bit);
    rets.iter().all(|&v| v == E_INVALID) && bit == 0
}
#[cfg(not(feature = "handles"))]
ktest!(KT_VMO_NUMBERS_ABSENT, t_vmo_numbers_absent);
// ---- ADR-075（W3 P5b 第二半）AS 接进换人路径：D7 隔离 / D8 只在不同时写 CR3 ----
//
// 两个工人各跑在自己的 AS 里，读**同一个用户半区 VA**：a1 里映的是 v1、a2 里映的是 v2，
// 图案不同 ⇒ 读回来的数不同就证明换人真的换了表（不是"两张表内容碰巧一样"）。
// 映射用**内核可见**的 flags（不给 U/S）：工人是内核任务，读用户页会撞 SMAP，
// 而这一格要证的是地址空间隔离，不是 ring3 可达性（那一格由 t_aspace_map_vmo 与探针证）。
// D8 分两段：先把两个工人都登记到 a1（同 AS）跑一段 ⇒ 换人多次而 CR3 至多写一次；
// 再把 w2 改登记到 a2 ⇒ 跨 AS 的换人必须真的写。
// 变异：M13 换人点去掉 `prev_as != next_as` 的比较（无条件写）⇒ D8 第一段红；
// M14 换人点整段删掉（永不写 CR3）⇒ D7 两个读数相同 ⇒ 红。

static ASGO: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static ASR: [core::sync::atomic::AtomicU64; 2] = [const { core::sync::atomic::AtomicU64::new(0) }; 2];
/// 两个 AS 共用的那个 VA（用户半区、别的用例不用它）。
const AS_VA: u64 = 0x2_0000_0000;

fn as_worker(idx: usize) -> ! {
    use core::sync::atomic::Ordering;
    let t0 = crate::tsc::now();
    while ASGO.load(Ordering::Acquire) == 0 && crate::tsc::now().wrapping_sub(t0) < 20_000_000_000 {
        core::hint::spin_loop();
    }
    // SAFETY: AS_VA 由本用例在**两个 AS 里各自**映过（内核可见的 RW 页），
    // 本任务跑在哪个 AS 由换人点写 CR3 决定；只读一个 u64，落在这一页内。
    let v = unsafe { core::ptr::read_volatile(AS_VA as *const u64) };
    ASR[idx].store(v, Ordering::Release);
    crate::sched::finish_current();
    crate::sched::yield_now();
    loop {
        crate::tsc::spin(1000);
    }
}

fn as_w0() -> ! {
    as_worker(0)
}
fn as_w1() -> ! {
    as_worker(1)
}

fn t_aspace_switch_isolation() -> bool {
    use crate::sched;
    use crate::vmo;
    use core::sync::atomic::Ordering;
    let me = crate::arch::x86_64::cpu::self_slot();
    if mm::aspace_count() != 0 {
        crate::log_fatal!("assw: 前提失效，进来已有 {} 个 AS", mm::aspace_count());
        return false;
    }
    // 用例自足：登记与时钟（P3/P5a 撞出来的那几条）
    sched::init_boot_task();
    sched::start_workers();
    if crate::clock::current().is_none() {
        crate::calibrate_clock_once();
    }
    let was_running = crate::arch::x86_64::apic::timer_running();
    if !was_running {
        crate::arch::x86_64::apic::timer_start().ok();
    }
    ASGO.store(0, Ordering::Relaxed);
    ASR[0].store(0, Ordering::Relaxed);
    ASR[1].store(0, Ordering::Relaxed);
    let f0 = mm::free_frames();
    let a1 = match mm::aspace_new() { Some(h) => h, None => { crate::log_fatal!("assw: a1 建不起来"); return false; } };
    let a2 = match mm::aspace_new() { Some(h) => h, None => { crate::log_fatal!("assw: a2 建不起来"); return false; } };
    let v1 = match vmo::vmo_create(1) { Ok(v) => v, Err(_) => { crate::log_fatal!("assw: v1 建不起来"); return false; } };
    let v2 = match vmo::vmo_create(1) { Ok(v) => v, Err(_) => { crate::log_fatal!("assw: v2 建不起来"); return false; } };
    let p1 = 0x1122_3344_5566_7788u64;
    let p2 = 0x8877_6655_4433_2211u64;
    let _ = vmo::vmo_write(v1, 0, &p1.to_le_bytes());
    let _ = vmo::vmo_write(v2, 0, &p2.to_le_bytes());
    // 内核可见的 RW（不给 U/S）：工人是内核任务，读用户页会撞 SMAP
    let flags = match mm::PageFlags::new(true, false, false) {
        Ok(f) => f,
        Err(_) => { crate::log_fatal!("assw: flags 造不出来"); return false; }
    };
    let va = mm::VirtAddr(AS_VA);
    let m1 = vmo::vmo_map(v1, &a1, va, flags);
    let m2 = vmo::vmo_map(v2, &a2, va, flags);
    let maps_ok = m1.is_ok() && m2.is_ok();
    let w0 = match sched::spawn(as_w0) { Ok(g) => g, Err(_) => { crate::log_fatal!("assw: w0 spawn 失败"); return false; } };
    let w1 = match sched::spawn(as_w1) { Ok(g) => g, Err(_) => { crate::log_fatal!("assw: w1 spawn 失败"); return false; } };
    // 第一段：**三方都在 a1**（启动任务也要登记，否则 boot↔工人 每次都跨 AS，
    // 第一版就是这么把 21 次换人数出 14 次写的）⇒ 同 AS 换人不该写 CR3
    let boot = sched::current_id();
    let reg_same = sched::set_aspace(w0, 0) && sched::set_aspace(w1, 0) && sched::set_aspace(boot, 0);
    let c0 = mm::counters().cr3_writes;
    let s0 = sched::stats_of(me).0;
    crate::arch::x86_64::apic::with_interrupts(|| {
        for _ in 0..6 {
            sched::yield_now();
        }
    });
    let c1 = mm::counters().cr3_writes;
    let s1 = sched::stats_of(me).0;
    let switches_a = s1.saturating_sub(s0);
    let writes_a = c1.saturating_sub(c0);
    // 至多一次：从内核 AS 第一次切进 a1。之后全是 a1↔a1 ⇒ 0 次
    let same_as_ok = reg_same && switches_a >= 3 && writes_a <= 1;
    // 第二段：w1 改到 a2，发令 ⇒ 两个工人各读自己 AS 里的那一页
    let reg_diff = sched::set_aspace(w1, 1);
    let c2 = mm::counters().cr3_writes;
    ASGO.store(1, Ordering::Release);
    let e0 = crate::arch::x86_64::apic::with_interrupts(|| sched::wait_for_task(w0, crate::clock::window_cycles(8)));
    let e1 = crate::arch::x86_64::apic::with_interrupts(|| sched::wait_for_task(w1, crate::clock::window_cycles(8)));
    let c3 = mm::counters().cr3_writes;
    let r0 = ASR[0].load(Ordering::Acquire);
    let r1 = ASR[1].load(Ordering::Acquire);
    let isolate_ok = reg_diff && maps_ok && e0 && e1 && r0 == p1 && r1 == p2 && r0 != r1;
    let cross_ok = c3 > c2;
    // D9：换人路径上那一次切换**不取任何锁**（ADR-075 决策 2 的实现约束）。
    // 形状与生产调用点一致：`aspace_switch(目标根, me, Some(槽号))`。
    // 判据是"这一次调用的取锁次数增量为 0"——增量的口径是 sync 的全局 acquire 计数，
    // 而这一句里除它自己没有任何别的取锁来源，所以 delta 就是它自己的取锁数。
    // 负样本（M15）：把 `let _g = vmm();` 加回 aspace_switch ⇒ delta=1 ⇒ 本格红。
    let pml4_a2 = match a2.pml4() { Some(p) => p, None => { crate::log_fatal!("assw: a2 读不回 PML4"); return false; } };
    // 先把 CR3 定回内核根，否则第二段跑完停在谁的表上是不确定的，
    // 那会让"这一次调用真的写了表"变成运气——提前返回把登记一起短路，
    // 停在 a2 时 delta=0 是**空转出来的绿**，量具不能靠运气。
    // SAFETY: our_cr3 是启动建的内核根
    // **量具缺陷修在这里（P7 那轮矩阵第三跑抓到的）**：`sync::stats().acquires` 是
    // **全局跨 CPU** 计数，别的核在同一瞬间取任何锁都会把增量抬起来 ⇒ 单次测量会间歇假红
    // （实测 `assw: 判据不成立 … 不换锁=false`，而代码一行没改、ELF 与 46/46 那轮逐字相同）。
    // 改成**重试至多 8 次、要求至少一次测到增量 0**：窗口极短（一次 CR3 读写 + 一次 fetch_or），
    // 8 次全被别的核撞上的概率可忽略；而 M15（把 `vmm()` 加回）会让**每一次**都 >=1 ⇒ 仍然红，
    // 负样本的咬合力不丢。读数里记的是"clean 那次是 0，否则最后一次的非零值"，噪声看得见。
    let mut lock_delta = usize::MAX;
    let mut wrote_a2 = false;
    let mut back_kernel = false;
    for _ in 0..8 {
        // SAFETY: our_cr3 是启动建的内核根；先定回去才能保证下一次 aspace_switch 真的写表
        let _ = unsafe { mm::aspace_switch_kernel(me) };
        let lock_in = crate::sync::stats().acquires;
        // SAFETY: pml4_a2 是自建表根且内核半区等价；此刻 IF 状态由本用例负责，本函数不动 IF
        wrote_a2 = unsafe { mm::aspace_switch(pml4_a2, me, Some(a2.slot())) };
        let d = crate::sync::stats().acquires.wrapping_sub(lock_in);
        // SAFETY: 切回启动时建的内核根
        back_kernel = unsafe { mm::aspace_switch_kernel(me) };
        lock_delta = d;
        if d == 0 {
            break;
        }
    }
    // 位图必须照样登记（不取锁不等于不记账）；这句**在测量之后**取 VMM
    let bm_a2 = mm::aspace_running_on(a2.slot()).unwrap_or(0);
    let bit_me = 1u8.checked_shl(me as u32).unwrap_or(0);
    let nolock_ok = wrote_a2 && back_kernel && lock_delta == 0 && bm_a2 & bit_me != 0;
    // 收场：**先把启动任务的 CR3 真的换回内核**，再销毁 AS。
    // 只改 as_slot 不改 CR3 的话，下面 drop(a1) 之后本 CPU 还站在一张已经还掉的表上。
    // 上面 D9 那段已经把它换回内核了，所以这里判"状态对不对"而不是"又写了一次"。
    let unreg = sched::set_aspace(boot, sched::NO_ASPACE);
    // SAFETY: 内核根由启动建立且一直有效；此刻 IF 状态由调用方负责
    let _ = unsafe { mm::aspace_switch_kernel(me) };
    // SAFETY: 同一个内核根再切一次；返回 false 才说明 CR3 确实已经在内核表上
    let back = !unsafe { mm::aspace_switch(mm::our_cr3(), me, None) };
    // 任务先死、映射再丢、AS 最后销毁（ADR-074 的契约顺序）
    let _ = sched::terminate_task(w0);
    let _ = sched::terminate_task(w1);
    drop(m1);
    drop(m2);
    vmo::vmo_unref(v1);
    vmo::vmo_unref(v2);
    drop(a1);
    drop(a2);
    if !was_running {
        crate::arch::x86_64::apic::timer_stop().ok();
    }
    let f1 = mm::free_frames();
    let base_ok = unreg && back && f1 == f0 && mm::aspace_count() == 0 && vmo::vmo_count() == 0;
    crate::log_info!(
        "assw(P5b): 同AS段=(换人{} 写CR3{}) 隔离=(r0={:#x} r1={:#x} 期望 {:#x}/{:#x}) 跨AS写={} 不取锁=(增量{} 位图{:#x}/应含{:#x}) 映射={} 收场={} free{}->{}",
        switches_a, writes_a, r0, r1, p1, p2, c3.saturating_sub(c2),
        lock_delta, bm_a2, bit_me, maps_ok, base_ok, f0, f1);
    let ok = same_as_ok && isolate_ok && cross_ok && nolock_ok && base_ok;
    if !ok {
        crate::log_fatal!(
            "assw: 判据不成立 同AS={} 隔离={} 跨AS={} 不换锁={} 收场={}",
            same_as_ok, isolate_ok, cross_ok, nolock_ok, base_ok);
    }
    ok
}
ktest!(KT_ASPACE_SWITCH, t_aspace_switch_isolation);

/// S4b-1（BACKLOG §231/§232）：`user::load_into` 把**真 ELF** 装进**子 AS**。
/// 判据：①子 AS 里代码段生效位 user+X+不可写、数据段 user+W+不可 X、栈 user+W（查的是**那棵树**）
/// ②丢弃 + 销毁之后**帧账与 AS 数都回到原值**（失败不留半截）。
fn t_load_into_child_as() -> bool {
    let f0 = mm::free_frames();
    let a0 = mm::aspace_count();
    let (aslot, _gen) = match mm::aspace_new_kernel() {
        Some(v) => v,
        None => { crate::log_fatal!("load_into: 建子 AS 失败"); return false; }
    };
    let r = crate::user::load_into(aslot, crate::ktests::common::HELLO_ELF);
    let (ok, segs, pages, entry, data_va, _) = match &r {
        Ok(l) => {
            let code = mm::aspace_effective_flags(aslot, l.entry);
            let data = mm::aspace_effective_flags(aslot, l.data_va);
            let stack = mm::aspace_effective_flags(aslot, l.stack_top);
            let good = code.is_some_and(|f| f.user && f.executable && !f.writable)
                && data.is_some_and(|f| f.user && f.writable && !f.executable)
                && stack.is_some_and(|f| f.user && f.writable);
            (good, l.segs, l.pages, l.entry, l.data_va, l.image_lo)
        }
        Err(e) => {
            crate::log_fatal!("load_into: 装载失败 —— {}", crate::user::describe_load(*e));
            (false, 0, 0, 0, 0, 0)
        }
    };
    // ---- `read_at_in` 负样本（ADR-175 / BACKLOG §466）

    //

    // 挂在这里的理由：这是全仓**唯一**真的建了子 AS 的用例（`load_into`），

    // 所以 `read_at_in(aslot, …)` 有真实目标可读。

    //

    // **判别点怎么选**：`hello.elf` 的第二个 LOAD 段在 `va=0x100001000`、

    // 只有 8 字节、内容是 `0xa701020304050607`（独特魔数）。它满足两个条件：

    // 子 AS 里读得到（正向）、内核 AS 里读不到或读到别的（反向）。

    //

    // **原来的判别点错了**（实测）：用 `image_lo`（段跨度起点）期望 ELF 魔数，

    // 但那里是 `.rodata` 内容（全 `0x48`），而且**内核 AS 读到同一个值**——

    // 那个点判不出两张 AS 的差别。

    //

    // **必须赶在 `aspace_destroy` 之前**：销毁之后那棵树就没了（§465 记的同一类）。

    const SENTINEL_VA: u64 = 0x1_0000_1000;

    // **小端**：内存里是字节 a7 01 02 03 04 05 06 07，
    // 按 LE 读成 u64 就是 0x0706_0504_0302_01a7。
    // 第一版写成 0xa701_0203_0405_0607（大端形式）⇒ N1 红，而读数本身是对的。
    const SENTINEL: u64 = 0x0706_0504_0302_01a7;

    let read_child = crate::user::read_at_in(aslot, SENTINEL_VA);

    // N1：按子 AS 读得到哨兵 ⇒ API 真的能用

    let n1 = read_child == Some(SENTINEL);

    // N2：按**内核 AS** 读同一个 VA ⇒ 必须读不到或读到别的。

    //     若 `read_at_in` 忽略 `aslot`、总走当前 CR3，它就会读到哨兵 ⇒ 判据红。

    //     **把「选错 AS」从取决于 tick 变成必然红。**

    // **不能用 slot 0**：实测 `aslot` 本身就是 0（`aspace_new_kernel` 从空槽里
    // 挑第一个），那样 N2 变成「同一个 AS 读两次」⇒ 必然相等 ⇒ 判据永远红。
    // 用 `NO_ASPACE`（255，确定越界）。
    let absent_aslot = crate::sched::NO_ASPACE;

    let read_absent = crate::user::read_at_in(absent_aslot, SENTINEL_VA);

    let n2 = read_absent.is_none();

    // N3：明显没映射的高地址 ⇒ 必须 Err（`NotMapped`）

    let hole = crate::elf::USER_VA_TOP - mm::PAGE as u64;

    let n3 = crate::user::read_at_in(aslot, hole).is_none();

    // N4：同一组读也用 `read_at`（当前 CR3）做一遍——它读子 AS 的 VA 应该失败。

    //     这一格证明两个 API 的**语义确实不同**，不是别名。

    let n4 = crate::user::read_at(SENTINEL_VA) != Some(SENTINEL);

    // ---- `copy_to_user_in` 负样本（ADR-175 §八 未决 3 的补做）
    //
    // `hello.elf` 的三个段：代码 R+X、只读 R、数据 R+W。
    // **W1 是写方向独有的那一格**：读只读段是合法的（N1 就读它），写不行。
    // 若 `copy_to_user_in` 忘了查 `eff.writable`，W1 就会成功 ⇒ 判据红。
    let ro_va = SENTINEL_VA; // 只读段（flags=4）
    let w1 = crate::user::copy_to_user_in(aslot, ro_va, &[0x11u8])
        == Err(crate::user::PtrError::NotWritable);
    // W2：写**数据段**（R+W）必须成功，且读回一致。
    //     只证「没报错」不够——页内偏移若漏了（§466 踩过），写会「成功」
    //     但落在页基址那一格。读回比对才证字节真的到位。
    let rw_va = data_va;
    let w2_write = crate::user::copy_to_user_in(aslot, rw_va, &[0x5au8, 0xc3u8]);
    let w2_back = crate::user::read_at_in(aslot, rw_va);
    let w2 = w2_write == Ok(2)
        && w2_back == Some(u64::from_le_bytes([0x5a, 0xc3, 0, 0, 0, 0, 0, 0]));
    // W3：写不存在的 AS ⇒ 必须 NotMapped。
    let w3 = crate::user::copy_to_user_in(absent_aslot, rw_va, &[0u8])
        == Err(crate::user::PtrError::NotMapped);
    let copy_to_user_in_ok = w1 && w2 && w3;
    crate::log_info!(
        "load_into: copy_to_user_in 只读段被拒={} 数据段往返={}(写{:?} 读{:?}) 不存在AS={} ⇒ {}",
        w1, w2, w2_write, w2_back, w3, copy_to_user_in_ok
    );
    if !copy_to_user_in_ok {
        crate::log_fatal!(
            "load_into: copy_to_user_in 判据不成立 W1={} W2={} W3={}",
            w1, w2, w3
        );
    }

    let read_at_in_ok = n1 && n2 && n3 && n4;

    crate::log_info!(

        "load_into: read_at_in 子AS读={:?} 不存在AS读={:?} 洞={} read_at对照={} ⇒ {}",

        read_child, read_absent, n3, n4, read_at_in_ok

    );

    if !read_at_in_ok {

        crate::log_fatal!(

            "load_into: read_at_in 判据不成立 N1={} N2={} N3={} N4={}",

            n1, n2, n3, n4

        );

    }

    drop(r);
    let destroyed = mm::aspace_destroy(aslot);
    let frames_back = mm::free_frames() == f0;
    let as_back = mm::aspace_count() == a0;
    crate::log_info!(
        "load_into: 子AS={} 段={} 页={} entry={:#x} data={:#x} 生效位对={} 销毁={} 帧回原值={} AS数回原值={} read_at_in={}",
        aslot, segs, pages, entry, data_va, ok, destroyed, frames_back, as_back, read_at_in_ok
    );
    ok && destroyed && frames_back && as_back && read_at_in_ok && copy_to_user_in_ok
}
ktest!(KT_LOAD_INTO_CHILD_AS, t_load_into_child_as);

/// **ADR-442**：用户态 2 MiB 大页映射（WP-2 §5.3）。
///
/// ## 判据
///
/// - **H1**：对齐的 VA/PA/len ⇒ 成功，且建立的是大页
/// - **H2**：VA 未对齐 ⇒ `InvalidAddress`
/// - **H3**：len 非 2 MiB 倍数 ⇒ `InvalidAddress`
/// - **H4**：已有 4 KiB 叶子 ⇒ `HugeConflict`
/// - **H5**：`map()` 行为不变（既有判据一条不红）
///
/// **H5 是本片与 ADR-440 的分界线**：不改既有入口。
#[cfg(feature = "handles")]
fn t_mm_huge_2m() -> bool {
    use crate::memory::mm;
    const HUGE: u64 = 2 * 1024 * 1024;
    let ok;
    // **H2**：VA 未对齐 ⇒ InvalidAddress
    let h2 = mm::map_huge_2m(mm::VirtAddr(0x1000), mm::PhysAddr(0), HUGE, mm::PageFlags::RW)
        == Err(mm::MmError::InvalidAddress);
    // **H3**：len 非 2 MiB 倍数 ⇒ InvalidAddress
    let h3 = mm::map_huge_2m(mm::VirtAddr(0), mm::PhysAddr(0), 4096, mm::PageFlags::RW)
        == Err(mm::MmError::InvalidAddress);
    // PA 未对齐也拒
    let h3b = mm::map_huge_2m(mm::VirtAddr(0), mm::PhysAddr(0x1000), HUGE, mm::PageFlags::RW)
        == Err(mm::MmError::InvalidAddress);
    // **H1**：对齐的 VA/PA/len ⇒ 成功
    //
    // 用 HHDM 之外的一段 VA。`alloc_va_range` 给 4 KiB 粒度，这里手工取 2 MiB 对齐的地址。
    // 物理侧用 `phys_alloc(order=9)` 拿 2 MiB 连续帧（512 个 4 KiB 页）。
    //
    // **为什么保留 16 MiB 并在窗口内逐个 2 MiB 候选试映**：`alloc_va_range` 只保证
    // 「没有 4 KiB 叶子映射」，不保证「PMD 级没有残留页表」。早序用例 map 过又 unmap 的
    // 4 KiB 页会留下一张**空页表**挂在 PMD 上（`unmap` 清 PTE 但不回收中间页表，这是
    // 既有且正确的缓存行为）；`is_mapped` 走到 PTE 非 present 报「空闲」，可 `map_huge_2m`
    // 在 PMD 级撞上 present 表项 ⇒ `AlreadyMapped`。实测 `fs-rw,nvme` 档晚序运行里第一个
    // 对齐候选 `0x…30600000` 正是这种残留空表（`handles` 档早序运行该处 pristine ⇒ 绿），
    // 造成顺序依赖的假红。保留一段足够大的空闲窗口、对其中每个 2 MiB 对齐候选试映、
    // 取第一个成功者，即与运行顺序/VA 布局无关地证到「存在可大页映射的对齐 VA」这一契约。
    // 试映失败不改状态（单页 n=1 在 k=0 失败时装了零页），故逐个试是安全的。
    let mut h1 = false;
    let mut mapped_va = 0u64;
    if let Some(va) = mm::alloc_va_range(4096) {
        if let Ok(frames) = mm::phys_alloc(9, mm::MOD_TEST) {
            let pa = frames.base();
            let win_end = va.0 + 4096 * 4096;
            let mut cand = (va.0 + HUGE - 1) & !(HUGE - 1);
            while cand + HUGE <= win_end {
                if let Ok(n) = mm::map_huge_2m(mm::VirtAddr(cand), pa, HUGE, mm::PageFlags::RW) {
                    mapped_va = cand;
                    core::mem::forget(frames);
                    // 写读一个值，证明映射可用
                    // SAFETY: 刚建立的大页映射
                    unsafe { core::ptr::write_volatile(cand as *mut u64, 0x4855_4745u64) };
                    // SAFETY: 同上
                    let got = unsafe { core::ptr::read_volatile(cand as *mut u64) };
                    h1 = n == 1 && got == 0x4855_4745;
                    break;
                }
                cand += HUGE;
            }
            // 若所有候选都失败，frames 在此自然 drop 归还（不 forget），不留泄漏。
        }
    }
    // **H4**：已有 4 KiB 叶子的 VA 上建大页 ⇒ HugeConflict
    let mut h4 = false;
    if mapped_va != 0 {
        h4 = mm::map_huge_2m(
            mm::VirtAddr(mapped_va),
            mm::PhysAddr(0),
            HUGE,
            mm::PageFlags::RW,
        ) == Err(mm::MmError::HugeConflict);
    }
    // 收场：清掉大页映射
    if mapped_va != 0 {
        mm::unmap(mm::VirtAddr(mapped_va), 512);
    }
    ok = h1 && h2 && h3 && h3b && h4;
    crate::log_info!("mm-huge: H1={} H2={} H3={} H3b={} H4={} ⇒ {}", h1, h2, h3, h3b, h4, ok);
    if !ok {
        crate::log_fatal!("mm-huge: 大页映射不对 H1={} H2={} H3={} H4={}", h1, h2, h3, h4);
    }
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_MM_HUGE_2M, t_mm_huge_2m);

/// **ADR-447**：`HugeMapping` 独立类型 —— 绕开 `MAX_AS_MAP_PAGES = 16`。
///
/// ## 判据
///
/// - **G1**：`phys_alloc(9)` 的基址必 2 MiB 对齐（**本片的地基**）
/// - **G2**：`aspace_map_huge` 建立的大页真的生效
/// - **G3**：`Drop` 后帧归还
/// - **G4**：未对齐输入 ⇒ `InvalidAddress`
/// - **G5**：既有 `ktests` 一条不红
#[cfg(feature = "handles")]
fn t_mm_huge_mapping() -> bool {
    use crate::memory::mm;
    const HUGE: u64 = 2 * 1024 * 1024;
    let ok;
    // **G1（地基）**：phys_alloc(9) 基址必 2 MiB 对齐
    let mut g1 = false;
    let mut base = 0u64;
    if let Ok(frames) = mm::phys_alloc(9, mm::MOD_TEST) {
        let pa = frames.base().0;
        g1 = (pa % HUGE) == 0;
        base = pa / mm::PAGE as u64;
        core::mem::forget(frames);
    }
    // **G4**：未对齐输入 ⇒ InvalidAddress
    let mut g4 = false;
    if let Some(sp) = mm::aspace_new() {
        let bad_frame = base + 1;  // 不对齐
        let r = mm::aspace_map_huge(&sp, bad_frame, mm::VirtAddr(0x4000_0000), 1, mm::PageFlags::RW, mm::MOD_TEST);
        let r2 = mm::aspace_map_huge(&sp, base, mm::VirtAddr(0x4000_1000), 1, mm::PageFlags::RW, mm::MOD_TEST);
        g4 = matches!(r, Err(mm::MmError::InvalidAddress)) && matches!(r2, Err(mm::MmError::InvalidAddress));
        drop(sp);
    }
    // **G2 + G3**：建立大页、验证生效、Drop 后归还
    let mut g2 = false;
    let mut h6ok = false;
    let mut h7ok = false;
    let mut h8ok = false;
    let mut g3 = false;
    if base != 0 {
        if let Some(sp) = mm::aspace_new() {
            let free_before = mm::free_frames();
            let va = mm::VirtAddr(0x4000_0000);
            let rr = mm::aspace_map_huge(&sp, base, va, 1, mm::PageFlags::RW, mm::MOD_TEST);
            crate::log_info!("huge-diag: base={:#x} va={:#x} result={:?}", base, va.0, rr.as_ref().map(|m| m.huge_pages()));
            if let Ok(m) = rr {
                // **G2**：大页真的生效
                g2 = m.huge_pages() == 1;
                // **H6/H7/H8（ADR-449）：走 HHDM 验数据完整性。
                //
                // **为什么不走 VA**：ADR-448 实测内核 AS 里访问用户半区叶子
                // 会 #PF（`cr2=0x100104000`）。但大页的**物理侧**可以直接验。
                let hhdm = mm::hhdm();
                let pa = base * mm::PAGE as u64;
                // **H7**：base_frame 与物理地址对应
                let h7 = (m.huge_pages() == 1) && (pa % HUGE == 0);
                // **H6/H8**：4 个偏移各自独立
                let offs = [0u64, 4096, 1024 * 1024, HUGE - 8];
                let magics = [0xa1a1_a1a1_a1a1_a1a1u64, 0xb2b2_b2b2_b2b2_b2b2,
                               0xc3c3_c3c3_c3c3_c3c3, 0xd4d4_d4d4_d4d4_d4d4];
                for i in 0..4 {
                    let addr = (pa + offs[i] + hhdm) as *mut u64;
                    // SAFETY: pa 是 phys_alloc(9) 交出的连续 2 MiB，HHDM 覆盖全部物理内存
                    unsafe { core::ptr::write_volatile(addr, magics[i]) };
                }
                let mut h6 = true;
                for i in 0..4 {
                    let addr = (pa + offs[i] + hhdm) as *const u64;
                    // SAFETY: 同上
                    let got = unsafe { core::ptr::read_volatile(addr) };
                    if got != magics[i] { h6 = false; }
                }
                // **H8**：四个值两两不同（读回的那一份）
                let mut h8 = true;
                for i in 0..4 {
                    for j in (i + 1)..4 {
                        let a = (pa + offs[i] + hhdm) as *const u64;
                        let b = (pa + offs[j] + hhdm) as *const u64;
                        // SAFETY: 同上
                        let (va1, vb1) = unsafe { (core::ptr::read_volatile(a), core::ptr::read_volatile(b)) };
                        if va1 == vb1 { h8 = false; }
                    }
                }
                h7ok = h7; h6ok = h6; h8ok = h8;
                // **G3**：Drop 后帧归还
                drop(m);
                let free_after = mm::free_frames();
                crate::log_info!("huge-g3: before={} after={}", free_before, free_after);
                // **ADR-447：判据是「数据帧归还」，不是「一字不差」。**
                //
                // 实测 before=93818 after=93816：少 2 帧。那是 `set_leaf_in`
                // 新建页表页的开销（每级一张）—— **不是泄漏**。
                //
                // 与 `t_map_write_unmap` 已记录的现象同源：
                // 「映射一页数据要额外吃掉一整页页表」。
                //
                // **判据应该问「512 个数据帧回去了吗」**：
                // 泄漏 512 帧 ⇒ 差值 ≈ 512；只差页表开销 ⇒ 差值 ≤ 4。
                g3 = free_before.saturating_sub(free_after) <= 4;
            }
            drop(sp);
        }
    }
    ok = g1 && g2 && g3 && g4 && h6ok && h7ok && h8ok;
    crate::log_info!("mm-huge-map: G1={} G2={} G3={} G4={} H6={} H7={} H8={} base={:#x} ⇒ {}", g1, g2, g3, g4, h6ok, h7ok, h8ok, base, ok);
    if !ok {
        crate::log_fatal!("mm-huge-map: HugeMapping 不对 G1={} G2={} G3={} G4={}", g1, g2, g3, g4);
    }
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_MM_HUGE_MAPPING, t_mm_huge_mapping);

/// **ADR-451**：`MAX_PHYS_COVER` 改运行时探测。
///
/// ## 判据
///
/// - **K1**：`max_phys` 由探测决定（非固定 4 GiB 上限）
/// - **K2**：位图越界时 `bit_get` 返 `true`、`bit_set` 不写（**安全前提**）
/// - **K3**：`MAX_PHYS_COVER_MIN` 仍是 4 GiB（旧名保留供门禁对账）
/// - **K4**：既有 `ktests` 一条不红
#[cfg(feature = "handles")]
fn t_mm_phys_cover() -> bool {
    use crate::memory::mm;
    let ok;
    // **K3**：MIN 常量值未变
    let k3 = mm::max_phys_cover_min() == 4 * 1024 * 1024 * 1024;
    // **K1**：max_phys 来自探测，且 > 0
    let mp = mm::max_phys();
    let k1 = mp > 0;
    // **K2**：位图越界安全（用超大帧号探测）
    //
    // `bit_get(超大)` 必须返 true（保守当已用），`bit_set(超大, false)` 不能崩。
    let k2 = mm::bit_probe_out_of_range();
    ok = k1 && k2 && k3;
    crate::log_info!("mm-phys-cover: K1={} (max_phys={} MiB) K2={} K3={} ⇒ {}",
        k1, mp / (1024 * 1024), k2, k3, ok);
    if !ok {
        crate::log_fatal!("mm-phys-cover: 判据不对 K1={} K2={} K3={}", k1, k2, k3);
    }
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_MM_PHYS_COVER, t_mm_phys_cover);


/// **ADR-721**：`reserve_va_at` 的两因必须分得开 ——「已登记」与「已映射」各报各的。
///
/// 三格：①先占一段再在同一基址要一次 ⇒ 必须报 `Reserved` 且带回保留区间；
/// ②未对齐基址 ⇒ 必须报 `Invalid`；③放掉之后同一基址必须能再要（证明不是「永远拒绝」）。
fn t_va_denied_reasons() -> bool {
    let Some(v) = mm::alloc_va_range(2) else {
        crate::log_fatal!("va-denied: alloc_va_range(2) 失败，用例前提不成立");
        return false;
    };
    let span = 2 * mm::PAGE as u64;
    let reserved_ok = matches!(
        mm::reserve_va_at_checked(v.0, 1),
        Err(mm::VaDenied::Reserved { res_base, res_end, .. })
            if res_base == v.0 && res_end == v.0 + span
    );
    let invalid_ok = matches!(
        mm::reserve_va_at_checked(v.0 + 1, 1),
        Err(mm::VaDenied::Invalid)
    );
    let released = mm::release_va(v.0);
    let again = mm::reserve_va_at(v.0, 1);
    if again {
        let _ = mm::release_va(v.0);
    }
    let ok = reserved_ok && invalid_ok && released && again;
    crate::log_info!(
        "va-denied: Reserved={} Invalid={} 放掉={} 再要={} ⇒ {}",
        reserved_ok, invalid_ok, released, again, ok
    );
    ok
}
ktest!(KT_VA_DENIED, t_va_denied_reasons);
