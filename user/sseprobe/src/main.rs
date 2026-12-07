//! **ADR-393**：用户态 SSE 上下文的探针（WP-6 §9.2 的前提）。
//!
//! ## 它证什么
//!
//! ADR-373 的 F1–F5 证的是「**内核自己**存/恢一个 XSAVE 区」（同一任务内 save→restore）。
//! 它**没有证**「两个用户任务各自用 SSE 时不互相踩」—— 那才是 §9.2 那句话：
//!
//! > 用户态代码允许用向量指令，只是需要第 4 章的保存恢复机制配合。
//!
//! ## 三步
//!
//! | 步 | 内容 |
//! |---|---|
//! | ① | 往 `xmm0` 写一个魔数（`movq xmm0, r64`，参数从 `StartupInfo` 的 arg 来） |
//! | ② | 自旋一段（**会被时钟抢占**，于是发生换人） |
//! | ③ | 读回 `xmm0`，与魔数比对，结果写进 `.slots` |
//!
//! **两个实例并发跑、魔数不同**。若 FPU 上下文没保存，后跑的那个会把前一个的 `xmm0` 踩掉，
//! ⇒ ①的魔数读不回 ⇒ 判据红。
//!
//! ## 为什么用 `movq` 而不是 `movaps`
//!
//! `movq xmm0, r64` 只碰低 64 位，**不需要 16 字节对齐的内存操作数**，
//! 于是这个探针不依赖栈对齐是否正确 —— 那是另一个被测物。
//! 高 64 位另用 `movdqu`（V3）验，见 `step_v3`。

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU64, Ordering};

/// `.slots` 第一个 8 字节：内核用例靠它确认槽基址（与其它产物的魔数**不同**）。
pub const SLOTS_MAGIC: u64 = 0xa5a5_5a5a_5353_4545;
/// 内核传进来的魔数（`arg`）写在这里，供内核交叉核对「两个实例的 arg 确实不同」。
pub const OFF_ARG: u64 = 8;
/// ① 写进 `xmm0` 之前读回的旧值（诊断用，不参与判据）。
pub const OFF_BEFORE: u64 = 16;
/// ③ 读回的 `xmm0`。**判据：它必须等于 `OFF_ARG`。**
pub const OFF_AFTER: u64 = 24;
/// 读回是否等于魔数（1 = 一致）。判据直接读这一格。
pub const OFF_OK: u64 = 32;
/// 自旋了多少轮（证明它真的跑了一段、给了抢占机会）。
pub const OFF_SPINS: u64 = 40;
/// 自旋中途读回的 `xmm0`（诊断：证明真的被换出过）。
pub const OFF_MID: u64 = 48;
/// 跑完标记：内核等的是这一格，不是「开始跑了」。
pub const OFF_DONE: u64 = 56;

#[repr(C)]
struct Slots {
    magic: AtomicU64,
    arg: AtomicU64,
    before: AtomicU64,
    after: AtomicU64,
    ok: AtomicU64,
    spins: AtomicU64,
    /// **`mid` 必须在 `done` 之前**：偏移是 48 < 56。
    /// **为什么是 48/56 而不是 56/64**：`spins` 占 40..48，`mid` 紧接 48，`done` 在 56。
    /// 第一次把偏移写成 56/64（以为有空洞），结果 `mid` 读到 0 —— 判据以「done 不对」红，
    /// 而真正的原因是**偏移与结构不对应**。
    mid: AtomicU64,
    done: AtomicU64,
}

/// **`#[used]` 是必须的**：没有它，链接器会因为「没人读这个 static」把整个 `.slots` 段删掉。
///
/// 实测：第一版没加，`llvm-objdump -h` 里只有 `.text` 一个段 —— 内核 `data_va` 拿到 0，
/// 判据报「槽 done1 读不到（base=0x0）」。那不是内核的错，是**探针的槽根本不存在**。
///
/// 为什么用 `#[used]` 而不是 `KEEP(*(.slots))` 就够：链接脚本的 `KEEP` 只防
/// **段被 GC 时丢弃**，而这个 static 在**编译期**就被判成死代码（没人读它）——
/// 那时还没有段。`#[used]` 是编译器那一侧的对应物，两者都要。
#[used]
#[link_section = ".slots"]
static SLOTS: Slots = Slots {
    magic: AtomicU64::new(SLOTS_MAGIC),
    arg: AtomicU64::new(0),
    before: AtomicU64::new(0),
    after: AtomicU64::new(0),
    ok: AtomicU64::new(0),
    spins: AtomicU64::new(0),
    mid: AtomicU64::new(0),
    done: AtomicU64::new(0),
};

/// 单参数系统调用（`int 0x80`，号在 `rax`、参数 `rdi`、返回 `rax`）。
///
/// 与 `user/probe` 同一条约定：`int 0x80` 不动 `rcx`/`r11`，所以不声明它们被破坏。
unsafe fn sys1(nr: u64, a1: u64) -> u64 {
    let ret: u64;
    // SAFETY: 只有内核能处理这条中断；号走 rax、参数 rdi、返回 rax。
    // 本函数是 `unsafe fn`，但 Rust 2021 里函数体内的 asm 仍需显式 unsafe 块。
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") nr => ret,
            in("rdi") a1,
            options(nostack),
        );
    }
    ret
}

/// 往 `xmm0` 写一个 64 位值。
#[inline(never)]
fn xmm0_write(v: u64) {
    // SAFETY: 只写 xmm0 的低 64 位，不碰内存、不改别的寄存器。
    unsafe {
        core::arch::asm!("movq xmm0, {}", in(reg) v, options(nostack, preserves_flags));
    }
}

/// 读回 `xmm0` 的低 64 位。
#[inline(never)]
fn xmm0_read() -> u64 {
    let v: u64;
    // SAFETY: 只读 xmm0 的低 64 位。
    unsafe {
        core::arch::asm!("movq {}, xmm0", out(reg) v, options(nostack, preserves_flags));
    }
    v
}

/// 往 `xmm1` 写 128 位（`movdqu` 需要 16 字节对齐的内存源，这里用两个 u64 拼）。
#[inline(never)]
fn xmm1_write_128(lo: u64, hi: u64) {
    // SAFETY: 写 xmm1 的 128 位；源是栈上对齐数组。
    unsafe {
        let pair: [u64; 2] = [lo, hi];
        core::arch::asm!("movdqu xmm1, [{p}]", p = in(reg) pair.as_ptr(), options(nostack, preserves_flags));
    }
}

/// 读回 `xmm1` 的 128 位。
#[inline(never)]
fn xmm1_read_128() -> (u64, u64) {
    let mut pair: [u64; 2] = [0, 0];
    // SAFETY: 读 xmm1 到栈上对齐数组。
    unsafe {
        core::arch::asm!("movdqu [{p}], xmm1", p = in(reg) pair.as_mut_ptr(), options(nostack, preserves_flags));
    }
    (pair[0], pair[1])
}

/// 入口。`arg` 是内核传进来的魔数。
#[no_mangle]
pub extern "C" fn _start(arg: u64) -> ! {
    SLOTS.arg.store(arg, Ordering::Relaxed);

    // ---- ① 先读一次旧值（诊断），再写魔数
    let before = xmm0_read();
    SLOTS.before.store(before, Ordering::Relaxed);
    xmm0_write(arg);

    // 同时给 xmm1 写 128 位（V3：证高位也保住）
    xmm1_write_128(arg ^ 0xFFFF_FFFF_FFFF_FFFF, arg);

    // ---- ② 自旋，给时钟抢占机会（**这一段是「换人」的来由**）
    //
    // 为什么自旋而不是主动让出：本仓库没有 yield 号（只有 int 0xF0 的内核侧入口），
    // 而**被时钟抢占**恰恰是产品路径上真实发生的那种换人。
    // **自旋长度是判据的一部分，不是随便选的**。
    //
    // 实测：3M 次在 QEMU 上只有 1-2 ms，而一个 tick 是 10 ms ——
    // 两个实例**根本没交替过**，于是「不保存 FPU」的变异也测不出来（V2 仍绿）。
    // 抬到 80M（≈ 40-60 ms，跨 4-6 个 tick），才真的给换人留出窗口。
    let mut i = 0u64;
    while i < 80_000_000 {
        // `black_box` 防止优化器把整个循环删掉。
        core::hint::black_box(i);
        i += 1;
    }
    SLOTS.spins.store(i, Ordering::Relaxed);
    // **中途再读一次**：若发生过换人，这一次读到的可能是别人踩进去的值。
    // 它与最终读配合，能区分「从没被换出」与「换出后被踩」。
    SLOTS.mid.store(xmm0_read(), Ordering::Relaxed);

    // ---- ③ 读回，与魔数比对
    let after = xmm0_read();
    SLOTS.after.store(after, Ordering::Relaxed);
    let (lo, hi) = xmm1_read_128();
    let ok = (after == arg) && (lo == (arg ^ 0xFFFF_FFFF_FFFF_FFFF)) && (hi == arg);
    SLOTS.ok.store(if ok { 1 } else { 0 }, Ordering::Relaxed);

    // ---- 收尾：写 done，然后 exit(0)
    SLOTS.done.store(1, Ordering::Relaxed);
    // **ADR-407 纠正：写完 `done` 后自旋，不调 exit。**
    //
    // 第一版写的是 `sys1(0, 0)`（0 号不是 exit），于是探针从来没真退出，
    // 靠 `wait_for_task` 超时被当成「跑完了」—— 那是假通过。
    //
    // 但改成真的 `exit(3)` 也不行：任务一退出，它的用户页就被 reap，
    // 内核读不到 `.slots`（实测 `槽 doneA 读不到`）。
    //
    // **所以正确的形状是：写完 done 就自旋，由用例在读完槽之后 `terminate_task`。**
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // 用户态没有停机权，也不能 hlt（IOPL=0 ⇒ ring3 的 hlt 是 #GP）与 cli。只留自跳转。
    loop {
        // SAFETY: 自跳转不访存、不动栈，只把本任务停在这里等时钟换人。
        unsafe { core::arch::asm!("2: jmp 2b", options(nomem, nostack, noreturn)) };
    }
}
