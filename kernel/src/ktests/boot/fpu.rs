//! ADR-346 WP-1a：FPU/SSE/AVX 上下文管理（`XSAVE`/`XRSTOR`）的判据。

use crate::ktest;

/// ADR-346 WP-1a：FPU 上下文管理的判据。
///
/// ## 证什么
///
/// | # | 判据 | 负样本 |
/// |---|---|---|
/// | F1 | `fpu::init()` 成功，且 `size_bytes()` 来自 CPUID（非 0） | 硬编码 2688 ⇒ 与 CPUID 不符 |
/// | F2 | `xcr0_valid()` 来自 CPUID，包含 bit0（x87）与 bit1（SSE） | 硬编码 0x7 ⇒ 在不支持的机器上多启用 |
/// | F3 | `alloc_area()` 给的区页对齐、页数匹配 `size_bytes()` | 少分配 ⇒ XSAVE 写越界 |
/// | F6 | `size_bytes()` 等于启用 XCR0 后 CPUID.(0Dh,0).EBX，且分配页覆盖它 | 在写 XCR0 前查 EBX ⇒ 带 AVX/AMX 的机器只分 1 页 |
/// | F4 | `save` 后改寄存器、`restore` 能读回**原值** | 不 `XRSTOR` ⇒ 读回改后的值 |
/// | F5 | 两个区互不干扰（A 存、B 存、A 恢复 ⇒ A 的值） | 共用一块 ⇒ A 读到 B 的值 |
///
/// ## F4/F5 怎么证
///
/// 用 `movaps` 往 `xmm0` 写一个标记值，`save`，再改成另一个值，`restore`，读回。
/// **这条用例本身会引入向量指令** —— 所以它必须在 `nofloat-exempt.toml` 里登记。
fn t_fpu_context() -> bool {
    use crate::arch::x86_64::fpu;

    // ---- F1：init 成功且大小来自 CPUID
    let inited = fpu::init().is_ok();
    let avail = fpu::available();
    let size = fpu::size_bytes();
    let f1 = inited && avail && size > 0 && size as usize <= fpu::MAX_XSAVE_PAGES * crate::memory::mm::PAGE;

    // ---- F2：XCR0 来自 CPUID，至少含 x87 + SSE
    let xcr0 = fpu::xcr0_valid();
    let f2 = (xcr0 & 0b11) == 0b11;

    // ---- F3：分配区的形状
    let a = match fpu::alloc_area() {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("fpu: 判据不成立 alloc_area 失败");
            return false;
        }
    };
    let b = match fpu::alloc_area() {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("fpu: 判据不成立 第二个 alloc_area 失败");
            fpu::free_area(a);
            return false;
        }
    };
    let page = crate::memory::mm::PAGE as u64;
    let want_pages = ((size as usize) + crate::memory::mm::PAGE - 1) / crate::memory::mm::PAGE;
    let f3 = a.pa % page == 0 && b.pa % page == 0
        && a.pages == want_pages && b.pages == want_pages
        && a.pa != b.pa;
    // ---- F6：实际启用 XCR0 下的 CPUID 大小 == size_bytes()，且分配区覆盖整块状态
    let l0d_now = core::arch::x86_64::__cpuid_count(0x0D, 0);
    let cpuid_size = l0d_now.ebx as usize;
    let f6 = cpuid_size > 0 && size as usize == cpuid_size
        && a.pages * crate::memory::mm::PAGE >= cpuid_size
        && b.pages * crate::memory::mm::PAGE >= cpuid_size;

    // ---- F4/F5：真的存、真的恢复、两块互不干扰
    //
    // 做法：往 xmm0 写标记 → save 到 A → 改成另一个值 → save 到 B
    //       → restore A ⇒ 必须读回标记。
    let mark_a: u64 = 0x1111_2222_3333_4444;
    let mark_b: u64 = 0x5555_6666_7777_8888;
    // SAFETY: 只读写 xmm0 的低 64 位；不进内存、不改别的寄存器。
    unsafe {
        core::arch::asm!("movq xmm0, {}", in(reg) mark_a, options(nostack, preserves_flags));
    }
    fpu::save(a);
    // SAFETY: 同上，改成 B 的标记。
    unsafe {
        core::arch::asm!("movq xmm0, {}", in(reg) mark_b, options(nostack, preserves_flags));
    }
    fpu::save(b);
    // 现在 xmm0 = mark_b。restore A ⇒ 应该回到 mark_a。
    fpu::restore(a);
    let got_a: u64;
    // SAFETY: 只读 xmm0 的低 64 位。
    unsafe {
        core::arch::asm!("movq {}, xmm0", out(reg) got_a, options(nostack, preserves_flags));
    }
    // restore B ⇒ 应该回到 mark_b。
    fpu::restore(b);
    let got_b: u64;
    // SAFETY: 同上。
    unsafe {
        core::arch::asm!("movq {}, xmm0", out(reg) got_b, options(nostack, preserves_flags));
    }
    let f4 = got_a == mark_a;
    let f5 = got_b == mark_b && got_a != got_b;

    fpu::free_area(a);
    fpu::free_area(b);

    let ok = f1 && f2 && f3 && f6 && f4 && f5;
    crate::log_info!(
        "fpu: F1 init={} 可用={} 区字节={} F2 XCR0合法={:#x} 当前={:#x} F3 页对齐={} 页数={} F6 大小匹配={} CPUID字节={} F4 存恢={}({:#x}) F5 隔离={}({:#x}) ⇒ {}",
        inited, avail, size, xcr0, fpu::xcr0_current(), f3, a.pages, f6, cpuid_size, f4, got_a, f5, got_b, ok
    );
    if !ok {
        crate::log_fatal!("fpu: 判据不成立（F1/F2/F3/F6/F4/F5 之一失败）");
    }
    ok
}
ktest!(KT_FPU_CONTEXT, t_fpu_context);
