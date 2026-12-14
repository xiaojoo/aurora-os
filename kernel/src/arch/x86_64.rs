//! x86_64 的机器层。成员与文件的对应关系：
//! * `boot` 在 `crate::limine` + `crate::main` 的启动判定里（Limine 交接后的那段不属于架构层）
//! * `gdt/idt/interrupts/context` 全在 `trap`（异常桩、描述符表、上下文切换同一个文件，
//!   因为它们的字节布局是互相咬合的，拆开只会让"谁改了哪一格"跨三个文件对不上）
//! * `paging` 在 `crate::mm`（页表与 VMM/heap 的分配是同一本账）
//! * `apic` / `smp` / `cpu` / `cpuid` 各自一层
pub mod apic;
pub mod cpu;
pub mod cpuid;
/// ADR-346 的 WP-1a：FPU/SSE/AVX 上下文的立即保存（XSAVE/XRSTOR）。
///
/// 它在这里而不是在 `sched` 里：`XSAVE`/`XRSTOR`/`XSETBV` 是**机器指令**，
/// 与 `CR4.OSXSAVE`、`XCR0` 一起只描述这台机器的寄存器；
/// 换人点在哪、什么时候调是 `sched` 的事。这条边界与 `apic`/`cpu` 同一形状。
pub mod fpu;
/// ADR-760 第二十一片：`cli`/`sti`/`hlt` 的安全包装。
///
/// 它们不访问内存，属于"指令本身安全、什么时候调才不安全"那一类；
/// 把这些收进来之后，调用点不再写 `unsafe`。
pub mod instructions;
#[cfg(feature = "pvclock-probe")]
pub mod pvclock;
pub mod smp;
pub mod trap;
