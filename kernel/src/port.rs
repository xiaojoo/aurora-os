//! 端口 I/O：`in`/`out` 家族（ADR-760 第二十九片）。
//!
//! ## 为什么包成**安全函数**
//!
//! 与 `crate::instructions` 同一条理由，只是论证更长一点：这些指令不访问内存、
//! 不动栈、不改任何 Rust 值（`options(nomem, nostack, preserves_flags)`）。
//!
//! 它们**确实**有副作用——写错端口会改设备状态，读错端口会拿到别的寄存器的值。
//! 但那不是内存安全问题，也不是 UB：设备状态不在 Rust 的内存模型里。`unsafe` 这个词
//! 在这里保护不了任何东西，它只会让人以为"写了 `unsafe` 就等于审过了端口号"。
//! 真正的判据只有一条：**端口号是对的**——而它只能由调用点的上下文回答
//! （"这是 CAM 的地址寄存器"、"这是 COM1 的 LSR"）。类型签名管不了，
//! 写成 `unsafe fn` 只会把每一条日志路径都染上一个 `unsafe`，一处都保护不到。
//!
//! ## 为什么在 crate 根，不是 `arch/x86_64/`
//!
//! 与 `instructions` 同一片解决同一个结：`arch` 已经依赖 `pci`（`bus/*`，CAM 回退路径）
//! 与 `diagnostics`（`diag/*`），所以端口 I/O **不能**搬进 `arch` —— 会让 `arch -> pci`
//! 这条环内边多出站点，撞 ADR-044 的棘轮。而端口 I/O 是 `bus/hw` 与 `diag/serial`
//! 都要用的东西，两边各写一份是这一片的起点。
//!
//! 本模块只依赖 `core`、不在任何环里，所以 `bus -> port` 与 `diagnostics -> port`
//! 都是环外单向边。
//!
//! ## 与 `instructions` 的一处区别
//!
//! `cli`/`sti` 改的是**本 CPU** 的 EFLAGS，影响面止于当前核；端口 I/O 通过芯片组
//! 到设备，影响面是整台机器，而且**读端口可能清掉设备里的状态**（读 LSR 会清错误位、
//! 读 data 端口会取走一个字节）。所以本模块的每个读函数都是**有来历的一次读**，
//! 不存在"探一下看看"的用法——这一点写在这里，因为它不在签名里。
//!
//! ## 一个刻意的选择：不复用 `bus/hw` 的旧名字
//!
//! 这里按**位宽**命名（`out8`/`in16`），而 `bus/hw` 的历史名字是 `outb`/`inw`（b/w/l 后缀）。
//! 两个模块都在用，所以 `bus/hw` 用 `pub use ... as outb` 保留旧名、调用点一个字不改；
//! 新代码直接用位宽名。名字不同不是疏漏，是"迁移不惊动调用方"的代价。

/// 8 位端口写。
#[inline]
pub fn out8(port: u16, v: u8) {
    // SAFETY: out 只写指定 I/O 端口，不访问内存、不动栈、不改标志位；
    //         端口号是否属于预期设备由调用方负责（见模块文档）。
    unsafe {
        core::arch::asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags))
    }
}

/// 8 位端口读。**读可能清掉设备里的状态**（LSR 的错误位、data 端口的字节），见模块文档。
#[inline]
pub fn in8(port: u16) -> u8 {
    let v: u8;
    // SAFETY: in 只读指定 I/O 端口；`nomem` 是"不碰内存"，不是"可以被优化掉"——
    //         asm! 默认就是 volatile 语义，这条读一定会发生。
    unsafe {
        core::arch::asm!("in al, dx", in("dx") port, out("al") v, options(nomem, nostack, preserves_flags))
    }
    v
}

/// 16 位端口写。ACPI 的 PM1_CNT 等寄存器要求一次 16-bit I/O，拆成两个字节会被设备建模成两次事件。
#[inline]
pub fn out16(port: u16, v: u16) {
    // SAFETY: 同 `out8`。
    unsafe {
        core::arch::asm!("out dx, ax", in("dx") port, in("ax") v, options(nomem, nostack, preserves_flags))
    }
}

/// 16 位端口读。
#[inline]
pub fn in16(port: u16) -> u16 {
    let v: u16;
    // SAFETY: 同 `in8`。
    unsafe {
        core::arch::asm!("in ax, dx", in("dx") port, out("ax") v, options(nomem, nostack, preserves_flags))
    }
    v
}

/// 32 位端口写（PCI 的 CAM 地址/数据寄存器）。
#[inline]
pub fn out32(port: u16, v: u32) {
    // SAFETY: 同 `out8`。
    unsafe {
        core::arch::asm!("out dx, eax", in("dx") port, in("eax") v, options(nomem, nostack, preserves_flags))
    }
}

/// 32 位端口读（PCI 的 CAM 数据寄存器）。
#[inline]
pub fn in32(port: u16) -> u32 {
    let v: u32;
    // SAFETY: 同 `in8`。
    unsafe {
        core::arch::asm!("in eax, dx", in("dx") port, out("eax") v, options(nomem, nostack, preserves_flags))
    }
    v
}