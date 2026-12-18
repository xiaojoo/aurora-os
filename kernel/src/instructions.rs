//! 四条"不碰内存"的指令：`cli` / `sti` / `hlt` / `rdtsc`（ADR-760 第二十一片；
//! `rdtsc` 为 2026-12-18 修复㉕㉖新增，见 ADR-079 补记六）。
//!
//! ## 为什么把它们包成**安全函数**
//!
//! Rust 的 `unsafe` 定义是"可能造成 UB 或破坏生命周期不变量的操作"。这三条指令
//! 都不访问内存、不动栈、不改任何 Rust 值（`options(nomem, nostack)`），
//! 所以它们不满足那个定义——每写一次 `unsafe { asm!("cli") }` 都在稀释 `unsafe`
//! 这个词本身的分量。
//!
//! 真正危险的是**别的东西**：`sti` 之后的**下一条指令之前**就可能来中断，
//! 所以"此刻的栈、锁、数据结构是不是一致状态"才是那条不变量。它跟"这行代码是
//! unsafe"没有关系——`unsafe` 挡不住它，注释也挡不住它，只有调用点的设计与判据能。
//!
//! 所以这里把两件事拆开：**指令本身**收进本模块一次，**什么时候可以开中断**
//! 留在调用点。这也是 ADR-760 方案 3 的原话（"不会破坏内存安全的指令包装成安全函数"）。
//!
//! ## 为什么在 crate 根，而不是 `arch/x86_64/`
//!
//! 第二十一片把它放在 `arch/x86_64/` 下，理由很直接：它描述的是机器指令。
//! 但那个位置的代价一直到第二十八片才还清：`sync` 是全项目最底层的模块之一，
//! 它的自旋窗口需要裸 `sti`/`cli`，而它**不能**调 `arch::x86_64::instructions`——
//! `arch` 已经依赖 `sync`，那条边会让环内站点数上涨（ADR-044 棘轮只许减）。
//! 结果是**最底层模块只好自己写 `asm!`**，"这三条指令不该让人写 unsafe"这条结论
//! 对它整个不适用。
//!
//! 本模块不依赖任何东西（只有 `core`），所以 `sync -> instructions` 是环外单向边。
//! 位置换来的是"同一件事只有一份实现"，而不是"谁该拥有指令"——归属上它仍然属于
//! 机器层，只是层序上必须能在 `sync` 之下。
//!
//! ## 为什么不顺手把 `invlpg`/CR/MSR 也搬进来
//!
//! `invlpg` 与 `mov cr3` 影响地址翻译，`wrmsr` 能改 `IA32_EFER`——它们**能**造成
//! 内存模型层面的后果（TLB 不一致、SMEP 被关）。那几条留在原处当 `unsafe fn`，
//! 只在这里收"确定不动内存"的三条。
//!
//! ## 为什么 `cli_hlt` 要单独一个函数
//!
//! `cli` 与 `hlt` 分开调会留下一个窗口：两条语句之间可以来中断（而且 `cli` 之后
//! IF=0，来的只有 NMI 与 SMI）。更重要的是语义——"关掉中断然后停机"是一个动作，
//! 写成一个 `asm!` 块才是它本来的形状。`smp` 的停机路径就是这么用的。
//!
//! ## 一处形状接近但**不能**用本模块的地方
//!
//! `sync::save_and_cli` 需要"读 EFLAGS 再清 IF"两件事在**一次** `asm!` 里完成：
//! 拆成 `save_flags()` + `cli()` 会在两者之间留一个插入点，虽然中断服务程序会
//! 恢复 EFLAGS，但"保存的是哪一刻的标志"就不再能一眼看出。那里保留自己的
//! `pushfq; pop; cli` 一个块。

/// 关中断（清 `EFLAGS.IF`）。
///
/// **调用方负责**：关之前的状态若要恢复，自己 `pushfq`/`popfq`——
/// 本函数不保存任何东西。这不是"随便就能调"的提醒，而是"关了之后谁来开"的问题
/// 必须由调用点的结构回答（本仓库的答案是 `IrqSpinLock` 的 guard）。
#[inline]
pub fn cli() {
    // SAFETY: cli 只清 EFLAGS.IF，不访问内存、不动栈。
    unsafe { core::arch::asm!("cli", options(nomem, nostack)) };
}

/// 开中断（置 `EFLAGS.IF`）。
///
/// **调用方负责**：`sti` 的下一条指令之前就可能来中断，所以调用点必须处在
/// "栈与共享状态都一致"的位置。这条不变量是本模块**不**尝试表达的。
#[inline]
pub fn sti() {
    // SAFETY: sti 只置 EFLAGS.IF，不访问内存、不动栈。
    unsafe { core::arch::asm!("sti", options(nomem, nostack)) };
}

/// 停机到下一次中断（`hlt`）。
///
/// 若此刻 `IF=0` 且没有 NMI，CPU 会一直停在这里——调用方要保证"有人会来叫醒"。
/// 停机路径（`smp` 的 AP 收尾、`capture` 的 panic 落盘后）都是这个形状。
#[inline]
pub fn hlt() {
    // SAFETY: hlt 不访问内存、不动栈；它只让 CPU 进入低功耗状态直到下一次中断。
    unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
}

/// 关中断后立刻停机——一个动作，不是两个。
///
/// 单独调 `cli(); hlt();` 会在两条语句之间留一个插入点；写成一条 `asm!` 里
/// 的两条指令就没有这个窗口。`smp` 的 AP 收尾用的是这个。
#[inline]
pub fn cli_hlt() {
    // SAFETY: 两条指令都不访问内存、不动栈；它们之间不存在 Rust 层面的插入点。
    unsafe { core::arch::asm!("cli", "hlt", options(nomem, nostack)) };
}

/// 读时间戳计数器（`rdtsc`）。修复㉕㉖（ADR-079 补记六）新增。
///
/// ## 为什么在这里，而不是让调用方去调 `time::tsc::now()`
///
/// `diagnostics`（串口行锁）与 `driver`（virtio MSI-X 旗子等待）都需要一个
/// **周期计数**来做有界等待，但 `diagnostics -> time` / `driver -> time` /
/// `-> arch` 都是 ADR-044 棘轮钉死的**环内边**——每加一处站点就红。
/// 本模块不依赖任何东西（只有 `core`）、不在任何环里，所以
/// `diagnostics -> instructions` / `driver -> instructions` 是环外单向边，
/// 与第二十八片 `sync -> instructions` 是同一条判断。
///
/// ## 与 `time::tsc::now()` 的关系
///
/// 指令语义完全相同（`nomem` + `preserves_flags`，**不**标 `readonly`/`pure`——
/// TSC 每次读都不同，标了 LLVM 会把两次读数合并；理由全文见 `time/tsc.rs`）。
/// `time::tsc` 仍是**量具**（阶段打点、P 系列）的唯一来源；本函数只服务
/// "环内模块要一个不新增环内站点的周期读数"这一种调用点。两处实现刻意同形，
/// 改一处要同步另一处（`check` 的 unsafe 白名单两边都登记）。
///
/// **不序列化**：`rdtsc` 不是 load/store 序列化指令，乱序窗口见 `time/tsc.rs`
/// 头注。调用方只把它用在"两侧有 IO 或自旋循环"的边界上，不拿它当严格序的量具。
#[inline]
pub fn rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: rdtsc 只读时间戳计数器，不访问内存、不改条件码，也不需要栈。
    unsafe {
        core::arch::asm!(
            "rdtsc",
            lateout("eax") lo,
            lateout("edx") hi,
            options(nomem, preserves_flags)
        );
    }
    ((hi as u64) << 32) | lo as u64
}