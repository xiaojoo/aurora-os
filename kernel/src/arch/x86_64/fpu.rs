//! ADR-346 的 WP-1a：FPU/SSE/AVX 上下文的**立即保存**（eager）。
//!
//! ## 它解决什么
//!
//! 今天内核**从不保存浮点状态**：`CR4.OSXSAVE` 从未设置，`XSAVE`/`XRSTOR` 从未执行。
//! 于是两个用户任务交替用 SSE 时，后一个会把前一个的 `xmm` 寄存器踩掉，
//! 而两边都读回"自己写的那份"——**静默错数**。
//!
//! ## 三条硬约束（ADR-346 §"关键实现约束"）
//!
//! 1. **`CR4.OSXSAVE` 与 `XCR0` 必须来自 CPUID**，不许硬编码掩码。
//!    硬编码 `0x7` 或 `0xE7` 会在不支持 AVX-512 的机器上启用未实现的状态组件。
//! 2. **XSAVE 区大小必须运行时问 CPU**（`CPUID.(0Dh,0).EBX`），不许写死。
//!    任何"2688 字节"都是 AVX-512 全开时的**上界推断**，不能作为分配依据。
//! 3. **两条换人入口都要覆盖**（`preempt_point` 与 SYSCALL 快路径）。
//!    只改一条会在支持快路径的 CPU 上整条保存逻辑被绕过——"一半机器测不出来"。
//!
//! ## 为什么立即保存（不做惰性）
//!
//! ADR-346 备选方案 A：实现简单、判据容易写、失败形态可预测。
//! 代价是"不用向量的任务也付钱"——但当前用户程序极少，先要正确性。
//! 惰性（`#NM` + dirty 位）留作 WP-1b。

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// 一块 XSAVE 区。
///
/// **不嵌进 `Task`**（ADR-346 约束 4）：`Task` 常驻 256 份，每份多几千字节会把
/// 常驻体积推高一个量级。这里只在任务需要时按需分配，`Task` 里只存一个句柄。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XsaveArea {
    /// 起始物理地址（页对齐）。
    pub pa: u64,
    /// 分配了几页（归还时用）。
    pub pages: usize,
}

/// 初始化失败原因。**每一种都要能归因** —— "FPU 用不了"必须说清是哪一步。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpuError {
    /// CPU 没有 `CPUID.1:ECX.XSAVE`。
    NoXsave,
    /// CPU 没有 `CPUID.1:ECX.OSXSAVE`（有 XSAVE 但 OS 未启用）。
    NoOsxsave,
    /// CPUID 报的 XSAVE 区大小荒谬（0 或超过上限）。
    BadSize,
    /// 拿不到连续物理页。
    NoPages,
}

/// XSAVE 区大小上限（页数）。
///
/// 取 16 页 = 64 KiB：AVX-512 全开实测 2688 字节，64 KiB 是 24 倍余量。
/// **这不是"按 CPUID 推出来的"，是一个防呆上界** —— 真正的分配大小来自 `size_bytes()`。
pub const MAX_XSAVE_PAGES: usize = 16;

/// 初始化状态。
static INIT_DONE: AtomicBool = AtomicBool::new(false);
/// 是否可用（`INIT_DONE` 之后才有意义）。
static AVAILABLE: AtomicBool = AtomicBool::new(false);
/// XSAVE 区需要的字节数（CPUID 报的）。
static SIZE_BYTES: AtomicU32 = AtomicU32::new(0);
/// `XCR0` 的合法值（CPUID 报的）。
static XCR0_VALID: AtomicU64 = AtomicU64::new(0);

/// 读**当前** `XCR0`（判据用：证 `XSETBV` 真的写进去了）。
pub fn xcr0_current() -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: `XGETBV` 只读 XCR0，不改任何状态；ECX=0 是 XCR0 的编号。
    unsafe {
        core::arch::asm!("xgetbv", in("ecx") 0u32, out("eax") lo, out("edx") hi, options(nomem, nostack));
    }
    (u64::from(hi) << 32) | u64::from(lo)
}

/// XSAVE 区需要多少字节。未初始化或不可用时返回 0。
pub fn size_bytes() -> u32 {
    SIZE_BYTES.load(Ordering::Acquire)
}

/// `XCR0` 的合法值（CPUID 报的）。
pub fn xcr0_valid() -> u64 {
    XCR0_VALID.load(Ordering::Acquire)
}

/// FPU 上下文管理是否可用。
pub fn available() -> bool {
    // **ADR-374**：`bench-fpu-off` 是 P1 对照用的运行时开关（默认关闭）。
    //
    // 它让换人点跳过 XSAVE/XRSTOR，从而量出「FPU 开 vs 关」的 P1 差值。
    // **它不改 `init()` 的行为** —— CR0/CR4/XCR0 照旧设好（那是判据 F1/F2 要的），
    // 只是换人时不做保存/恢复。这样两跑的内核镜像差异只有这一条分支。
    if cfg!(feature = "bench-fpu-off") {
        return false;
    }
    AVAILABLE.load(Ordering::Acquire)
}

/// 是否已经初始化过（成功失败都算）。
pub fn init_done() -> bool {
    INIT_DONE.load(Ordering::Acquire)
}

/// ADR-879/880：64B 对齐的 FXSAVE 暂存区（FXSAVE/FXRSTOR 要求 16B 对齐，512B 固定大小）。
#[repr(align(64))]
struct FxArea([u8; 512]);

/// 把当前硬件 x87/SSE/MXCSR 状态以 FXSAVE 512B 格式抓进 `dst`。
/// 调用方保证当前硬件 FPU 属于目标任务（上下文切换点或当前任务 trap 出口）。
pub fn save_fx(dst: &mut [u8; 512]) -> bool {
    if !init_done() {
        return false;
    }
    let mut tmp = FxArea([0u8; 512]);
    // SAFETY: `tmp` 为 64B 对齐的 512B 栈缓冲；FPU 已由 `init` 打开（CR0.EM/TS 清、CR4.OSFXSR 置）。
    // `fxsave` 只写这 512B；逐 u64 `read_volatile` 避免编译器生成 xmm 拷贝触发 nofloat 闸。
    unsafe {
        core::arch::asm!("fxsave [{}]", in(reg) tmp.0.as_mut_ptr(), options(nostack));
        for i in 0..64 {
            let v = core::ptr::read_volatile((tmp.0.as_ptr() as *const u64).add(i));
            dst[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
    }
    true
}

/// 从 512B FXSAVE 字节恢复 x87/SSE/MXCSR；调用前调用方必须已用 `mxcsr_mask` 校验保留位。
pub fn restore_fx(src: &[u8; 512]) -> bool {
    if !init_done() {
        return false;
    }
    let mut tmp = FxArea([0u8; 512]);
    // SAFETY: `tmp` 64B 对齐、512B；源字节已由调用方校验 MXCSR 无保留位；
    // 写入也走 volatile u64，防编译器 xmm 合并后仍保持标量语义。`fxrstor` 只读这 512B。
    unsafe {
        for i in 0..64 {
            let mut b = [0u8; 8];
            b.copy_from_slice(&src[i * 8..i * 8 + 8]);
            core::ptr::write_volatile((tmp.0.as_mut_ptr() as *mut u64).add(i), u64::from_le_bytes(b));
        }
        let fcw = core::ptr::read_volatile(tmp.0.as_ptr() as *const u16);
        core::ptr::write_volatile(tmp.0.as_mut_ptr() as *mut u16, fcw & 0x0F3F);
        let mxcsr = core::ptr::read_volatile(tmp.0.as_ptr().add(24) as *const u32);
        core::ptr::write_volatile(tmp.0.as_mut_ptr().add(24) as *mut u32, mxcsr & 0xFFFF);
        core::arch::asm!("fxrstor [{}]", in(reg) tmp.0.as_ptr(), options(nostack));
    }
    true
}

/// 按 CPUID 的结果初始化：设 `CR4.OSXSAVE`、写 `XCR0`、记下区大小。
///
/// **只做一次**（`INIT_DONE` 挡住重入）。失败时 `available()` 为假，调用方必须
/// **拒绝用户任务创建**，不得静默降级成"这个任务没有 FPU 状态"（ADR-346 约束 4）。
pub fn init() -> Result<(), FpuError> {
    if INIT_DONE.swap(true, Ordering::AcqRel) {
        return if AVAILABLE.load(Ordering::Acquire) { Ok(()) } else { Err(FpuError::NoXsave) };
    }
    let l1 = core::arch::x86_64::__cpuid(1);
    // CPUID.1:ECX.XSAVE = bit 26。
    if l1.ecx & (1 << 26) == 0 {
        return Err(FpuError::NoXsave);
    }
    // **先清 `CR0.EM`（bit2）与 `CR0.TS`（bit3）** —— 否则任何 SSE 指令都 #UD/#NM。
    //
    // 这两个位在 x86 上是「x87/SSE 不可用」的闸：`EM=1` 让所有 x87/SSE 指令 #UD，
    // `TS=1` 让它们 #NM（给惰性切换用）。本仓库从来没清过它们 —— 因为内核不跑浮点，
    // 谁也不发 SSE。**一开 XSAVE 就必须先清**，否则 `XSAVE` 自己就会 #UD。
    //
    // 实测：不清这两位时 `t_fpu_context` 里的 `movq xmm0, ...` 直接把整机打成 EXCEPTION(39)。
    //
    // 同时清 `CR0.MP`（bit1）与设 `CR0.NE`（bit5）不是必须的（本内核不用 x87 异常），
    // 所以**不碰** —— 少改一位少一个说不清的地方。
    // SAFETY: 只清 CR0 的 EM/TS 两位；不改任何别的控制位，不影响既有语义
    // （内核自己不发 SSE，清了只是「允许」而不是「改变」）。
    unsafe {
        let mut cr0: u64;
        core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
        cr0 &= !((1 << 2) | (1 << 3));
        core::arch::asm!("mov cr0, {}", in(reg) cr0, options(nomem, nostack, preserves_flags));
    }
    // 设 CR4.OSXSAVE（bit 18）。**必须先开它，`XSETBV` 才不 #GP**；
    // 也必须在查 CPUID.(0Dh,0) 之前开：`EBX` 报的是**当前已启用 XCR0** 的状态区大小，
    // 固件通常只开了 x87/SSE（576 字节），带着 AVX/AMX 的合法位集去写 XCR0 后
    // 实际状态会超过这个数；先查再写会把分配大小钉死在 576 字节，`XSAVE` 越界写坏相邻页。
    // SAFETY: 只改 CR4 的三位；OSFXSR/OSXMMEXCPT/OSXSAVE 是"OS 支持 FXSAVE/XSAVE"的开关，
    // 开它不影响任何既有语义（不开的时候 SSE/XSAVE 是 #UD）。
    unsafe {
        let mut cr4: u64;
        core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
        cr4 |= (1 << 9) | (1 << 10) | (1 << 18);
        core::arch::asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack, preserves_flags));
    }
    let l1_enabled = core::arch::x86_64::__cpuid(1);
    if l1_enabled.ecx & (1 << 27) == 0 {
        return Err(FpuError::NoOsxsave);
    }
    // CPUID.(EAX=0Dh, ECX=0)：EAX/EDX = XCR0 合法位集。
    let l0d = core::arch::x86_64::__cpuid_count(0x0D, 0);
    let valid = (u64::from(l0d.edx) << 32) | u64::from(l0d.eax);
    if valid == 0 {
        return Err(FpuError::BadSize);
    }
    // 写 XCR0 = 合法位集（**不是**硬编码 0x7/0xE7）。
    // SAFETY: 写的是 CPUID 刚报的合法位集，不包含未实现的组件。
    unsafe {
        let lo = valid as u32;
        let hi = (valid >> 32) as u32;
        core::arch::asm!("xsetbv", in("ecx") 0u32, in("eax") lo, in("edx") hi, options(nomem, nostack));
    }
    // **XCR0 写完后再查一次 `EBX`**：这时它报的才是**启用全部合法组件后**
    // XSAVE/XRSTOR 实际会写的字节数（SDM Vol.1 §13.4：EBX 随当前 XCR0 变化）。
    // CPUID 自身是串行化指令，放在 XSETBV 之后足以观察到新的 XCR0。
    let l0d_enabled = core::arch::x86_64::__cpuid_count(0x0D, 0);
    let size = l0d_enabled.ebx;
    if size == 0 || size as usize > MAX_XSAVE_PAGES * crate::memory::mm::PAGE {
        return Err(FpuError::BadSize);
    }
    // **`CLTS`**：清 `CR0.TS` 的专用指令。上面已经清过一次 CR0.TS，
    // 但 `#NM` 之后硬件可能把它重新置位（惰性切换的经典用法），
    // 而 `CLTS` 是唯一「明确告诉硬件我已处理完」的指令。两条都做。
    // SAFETY: `CLTS` 只清 CR0.TS，不改别的位。
    unsafe { core::arch::asm!("clts", options(nomem, nostack)); }
    SIZE_BYTES.store(size, Ordering::Release);
    XCR0_VALID.store(valid, Ordering::Release);
    AVAILABLE.store(true, Ordering::Release);
    Ok(())
}

/// 给一个用户任务分配 XSAVE 区。
pub fn alloc_area() -> Result<XsaveArea, FpuError> {
    if !available() {
        return Err(FpuError::NoXsave);
    }
    let bytes = size_bytes() as usize;
    if bytes == 0 {
        return Err(FpuError::BadSize);
    }
    let pages = (bytes + crate::memory::mm::PAGE - 1) / crate::memory::mm::PAGE;
    if pages == 0 || pages > MAX_XSAVE_PAGES {
        return Err(FpuError::BadSize);
    }
    let owned = match crate::memory::mm::phys_alloc_contig(pages, crate::vmo::MOD_VMO, 0) {
        Ok(v) => v,
        Err(_) => return Err(FpuError::NoPages),
    };
    let pa = owned.base().0;
    // 所有权交给这个任务：**不 drop**（drop 会立刻把页还回去）。
    core::mem::forget(owned);
    // 清零：不清零就是把上一个使用者留下的内容交给 ring3（ADR-026 决策一的同一纪律）。
    let hhdm = crate::memory::mm::hhdm();
    let mut i = 0usize;
    while i < pages * crate::memory::mm::PAGE {
        // SAFETY: 刚分配的连续物理页，HHDM 映射在启动期建立且覆盖全部物理内存；
        // 写的是本函数独占的区间（`phys_alloc_contig` 刚返回，没有别人持有）。
        unsafe { core::ptr::write_volatile((hhdm + pa + i as u64) as *mut u8, 0) };
        i += 1;
    }
    Ok(XsaveArea { pa, pages })
}

/// 把一个 XSAVE 区还给物理分配器。
pub fn free_area(a: XsaveArea) {
    crate::memory::mm::phys_free_pages(a.pa / crate::memory::mm::PAGE as u64, a.pages, crate::vmo::MOD_VMO);
}

/// `XSAVE` 到指定区。
///
/// **调用方保证**：`a.pa` 是一块 `size_bytes()` 大小的、页对齐的、本任务独占的缓冲。
pub fn save(a: XsaveArea) {
    let hhdm = crate::memory::mm::hhdm();
    let valid = xcr0_valid();
    // SAFETY: `a.pa` 来自 `alloc_area`，大小 == `size_bytes()`，页对齐；
    // `valid` 是 CPUID 报的合法 XCR0 位集，`XSAVE` 不会写超出该大小的区域。
    unsafe {
        core::arch::asm!(
            "xsave [{}]",
            in(reg) hhdm + a.pa,
            in("eax") valid as u32,
            in("edx") (valid >> 32) as u32,
            options(nostack, preserves_flags)
        );
    }
}

/// 从指定区 `XRSTOR`。
pub fn restore(a: XsaveArea) {
    let hhdm = crate::memory::mm::hhdm();
    let valid = xcr0_valid();
    // SAFETY: 同 `save`；读的是同一块由本任务独占、大小匹配的缓冲。
    unsafe {
        core::arch::asm!(
            "xrstor [{}]",
            in(reg) hhdm + a.pa,
            in("eax") valid as u32,
            in("edx") (valid >> 32) as u32,
            options(nostack, preserves_flags)
        );
    }
}
