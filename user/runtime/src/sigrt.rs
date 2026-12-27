//! ADR-880：Linux x86-64 同形 rt 信号 ABI（101/102/103）与 `sigaltstack`（100）用户态封装。
//!
//! 与旧 67/68/69 的 handler-returning 封装并存：本模块的 `rt_sigaction` 结构体 ABI、
//! `rt_sigprocmask` 的 `SIG_BLOCK/UNBLOCK/SETMASK` 语义与 `restorer`（`ret` 后走 103）一一对应内核 `sigabi.rs`。

use crate::syscall_abi;

/// 101：Linux x86-64 `rt_sigaction`。
pub const SYS_RT_SIGACTION: u64 = 101;
/// 102：Linux x86-64 `rt_sigprocmask`。
pub const SYS_RT_SIGPROCMASK: u64 = 102;
/// 103：Linux x86-64 `rt_sigreturn`（restorer 直接按立即数 103 触发）。
pub const SYS_RT_SIGRETURN: u64 = 103;
/// 100：`sigaltstack`（ADR-877）。
pub const SYS_SIGALTSTACK: u64 = 100;

/// `sa_flags`：`SA_SIGINFO`（handler 三参数）。
pub const SA_SIGINFO: u64 = 0x0000_0004;
/// `sa_flags`：`SA_RESTORER`（由本模块封装自动补，也可手动置位）。
pub const SA_RESTORER: u64 = 0x0400_0000;
/// `sa_flags`：`SA_ONSTACK`（在备用信号栈上执行 handler）。
pub const SA_ONSTACK: u64 = 0x0800_0000;
/// `sa_flags`：`SA_NODEFER`（handler 运行期间不自动屏蔽同号信号）。
pub const SA_NODEFER: u64 = 0x4000_0000;
/// `sa_flags`：`SA_RESTART`（Aurora 未实现，101 明确回 `-15`）。
pub const SA_RESTART: u64 = 0x1000_0000;

/// `rt_sigprocmask` how：按位或加入阻塞集合。
pub const SIG_BLOCK: u64 = 0;
/// `rt_sigprocmask` how：按位与非解除阻塞。
pub const SIG_UNBLOCK: u64 = 1;
/// `rt_sigprocmask` how：替换整个有效集合。
pub const SIG_SETMASK: u64 = 2;

/// `stack_t.ss_flags`：当前正在备用栈上执行。
pub const SS_ONSTACK: u32 = 1;
/// `stack_t.ss_flags`：禁用备用栈。
pub const SS_DISABLE: u32 = 2;
/// 最小备用栈字节数（Linux x86-64 `MINSIGSTKSZ`）。
pub const MINSIGSTKSZ: u64 = 2048;

/// `SIGKILL`（不可屏蔽/不可捕获）。
pub const SIGKILL: u32 = 9;
/// `SIGSTOP`（不可屏蔽/不可捕获）。
pub const SIGSTOP: u32 = 19;
/// `SIGCHLD` 信号号。
pub const SIGCHLD: u32 = 17;
/// `CLD_EXITED`：`si_code` 正常退出。
pub const CLD_EXITED: i32 = 1;
/// `CLD_KILLED`：`si_code` 被非 core 信号终止。
pub const CLD_KILLED: i32 = 2;
/// `CLD_DUMPED`：`si_code` 被 core 类信号终止。
pub const CLD_DUMPED: i32 = 3;

/// `ucontext_t.uc_mcontext.gregs` 下标（与 Linux `sys/ucontext.h` 完全一致）。
pub mod gregs {
    /// `R8`..`R15` 起始。
    pub const G_R8: usize = 0;
    /// `R12` 在 gregs 中的下标。
    pub const G_R12: usize = 4;
    /// `RDI` 在 gregs 中的下标。
    pub const G_RDI: usize = 8;
    /// `RIP` 在 gregs 中的下标。
    pub const G_RIP: usize = 16;
    /// `EFL` 在 gregs 中的下标。
    pub const G_EFL: usize = 17;
    /// `CSGSFS` 在 gregs 中的下标（低 16 位 cs、高 16 位 ss）。
    pub const G_CSGSFS: usize = 18;
}

/// Linux x86-64 syscall ABI 的 32 字节 `struct sigaction`。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SigAction {
    /// 处理函数地址（`0` = SIG_DFL）。
    pub sa_handler: u64,
    /// flags（64 位槽位，内核使用低 32 位）。
    pub sa_flags: u64,
    /// `SA_RESTORER` 对应的返回跳板地址。
    pub sa_restorer: u64,
    /// 信号处理期间额外屏蔽的集合（低 32 位有效）。
    pub sa_mask: u64,
}

/// Linux `stack_t`（24 字节）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StackT {
    /// 备用栈底地址（低地址端）。
    pub ss_sp: u64,
    /// `SS_*` 标志。
    pub ss_flags: u32,
    /// 显式对齐填充（零）。
    pub ss_pad: u32,
    /// 备用栈字节数。
    pub ss_size: u64,
}

/// Linux `mcontext_t`（256 字节，`fpregs` 为指向 FXSAVE 区的用户地址指针）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MContext {
    /// 23 个通用寄存器与段/标志槽。
    pub gregs: [u64; 23],
    /// FXSAVE 区地址。
    pub fpregs: u64,
    /// 保留槽。
    pub reserved1: [u64; 8],
}

/// Linux x86-64 syscall ABI `ucontext_t` 内核前缀（304 字节）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct UContext {
    /// flags（0）。
    pub uc_flags: u64,
    /// 下一帧链接（0）。
    pub uc_link: u64,
    /// 当前信号栈描述。
    pub uc_stack: StackT,
    /// 通用寄存器与 FPU 状态。
    pub uc_mcontext: MContext,
    /// 进入 handler 前的旧信号掩码（低 32 位有效）。
    pub uc_sigmask: u64,
}

/// 完整 128 B `siginfo_t`（未对齐字节切片存储，访问器逐字节安全解码）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SigInfo {
    /// 原始 128 字节。
    pub raw: [u8; 128],
}

impl Default for SigInfo {
    fn default() -> Self {
        Self { raw: [0u8; 128] }
    }
}

fn rd_u32(b: &[u8; 128], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

impl SigInfo {
    /// `si_signo`（偏移 0）。
    #[must_use]
    pub fn signo(&self) -> u32 {
        rd_u32(&self.raw, 0)
    }
    /// `si_errno`（偏移 4）。
    #[must_use]
    pub fn errno(&self) -> u32 {
        rd_u32(&self.raw, 4)
    }
    /// `si_code`（偏移 8，有符号）。
    #[must_use]
    pub fn code(&self) -> i32 {
        rd_u32(&self.raw, 8) as i32
    }
    /// `si_pid`（偏移 16，有符号）。
    #[must_use]
    pub fn pid(&self) -> i32 {
        rd_u32(&self.raw, 16) as i32
    }
    /// `si_status`（偏移 24，有符号）。
    #[must_use]
    pub fn status(&self) -> i32 {
        rd_u32(&self.raw, 24) as i32
    }
}

const _: () = assert!(core::mem::size_of::<SigAction>() == 32);
const _: () = assert!(core::mem::size_of::<StackT>() == 24);
const _: () = assert!(core::mem::size_of::<MContext>() == 256);
const _: () = assert!(core::mem::size_of::<UContext>() == 304);
const _: () = assert!(core::mem::size_of::<SigInfo>() == 128);
const _: () = assert!(core::mem::offset_of!(UContext, uc_stack) == 16);
const _: () = assert!(core::mem::offset_of!(UContext, uc_mcontext) == 40);
const _: () = assert!(core::mem::offset_of!(UContext, uc_sigmask) == 296);
const _: () = assert!(core::mem::offset_of!(MContext, fpregs) == 184);

#[cfg(target_os = "none")]
core::arch::global_asm!(
    r#"
    .section .text.aurora_rt_sig_restorer,"ax"
    .global aurora_rt_sig_restorer
    .type aurora_rt_sig_restorer,@function
aurora_rt_sig_restorer:
    mov eax, 103
    int 0x80
    ud2
"#
);

/// 返回 runtime 内建 restorer trampoline 地址（执行 `mov eax,103; int 0x80; ud2`）。
#[must_use]
pub fn restorer_addr() -> u64 {
    #[cfg(target_os = "none")]
    {
        let p: u64;
        // SAFETY: lea 只计算符号地址，不访存；RIP 相对寻址与链接基址无关。
        unsafe { core::arch::asm!("lea {}, [rip + aurora_rt_sig_restorer]", out(reg) p, options(nomem, nostack, preserves_flags)); }
        p
    }
    #[cfg(not(target_os = "none"))]
    {
        // 宿主纯值测试不在 ring3 执行信号返回，restorer 不参与。
        0
    }
}

/// 101 完整调用（`sigsetsize` 由参数传入，便于测试 `!=8` 拒绝）。
#[must_use]
pub fn rt_sigaction_raw(signo: u64, act: Option<&SigAction>, oldact: Option<&mut SigAction>, sigsetsize: u64) -> i64 {
    let p = act.map_or(0, |a| core::ptr::from_ref(a) as u64);
    let q = match oldact {
        Some(o) => core::ptr::from_mut(o) as u64,
        None => 0,
    };
    // SAFETY: 指针指向本调用栈上的 32B `SigAction` 或有效用户对象，sigsetsize 原样传给内核校验。
    unsafe { syscall_abi(SYS_RT_SIGACTION, signo, p, q, sigsetsize) }
}

/// 101 Linux 风格注册：`handler != 0` 时自动补 `SA_RESTORER` 与 runtime restorer。
/// 返回 `0` 或负错误码；`handler == 0` 表示 `SIG_DFL`。
#[must_use]
pub fn rt_sigaction(signo: u32, handler: u64, flags: u64, mask: u64, old: Option<&mut SigAction>) -> i64 {
    let sa = SigAction {
        sa_handler: handler,
        sa_flags: if handler != 0 { flags | SA_RESTORER } else { 0 },
        sa_restorer: if handler != 0 { restorer_addr() } else { 0 },
        sa_mask: mask & !((1u64 << 8) | (1u64 << 18)),
    };
    rt_sigaction_raw(u64::from(signo), Some(&sa), old, 8)
}

/// 102 完整调用（`sigsetsize` 显式给定以覆盖负样本）。
#[must_use]
pub fn rt_sigprocmask_raw(how: u64, set: Option<u64>, old: Option<&mut u64>, sigsetsize: u64) -> i64 {
    let bits = set.unwrap_or(0);
    let p = match set {
        Some(_) => core::ptr::from_ref(&bits) as u64,
        None => 0,
    };
    let q = match old {
        Some(o) => core::ptr::from_mut(o) as u64,
        None => 0,
    };
    // SAFETY: 指针指向栈上 8B `u64`，内核仅按 sigsetsize==8 读写 8 字节。
    unsafe { syscall_abi(SYS_RT_SIGPROCMASK, how, p, q, sigsetsize) }
}

/// 102 `sigsetsize=8` 封装：返回 0 或负错误码，`old` 非空时写回修改前有效集合。
#[must_use]
pub fn rt_sigprocmask(how: u64, set: Option<u64>, old: Option<&mut u64>) -> i64 {
    rt_sigprocmask_raw(how, set, old, 8)
}

/// 100 `sigaltstack` 封装（Linux `const stack_t *, stack_t *` 指针参数）。
#[must_use]
pub fn sigaltstack(ss: Option<&StackT>, old: Option<&mut StackT>) -> i64 {
    let p = ss.map_or(0, |s| core::ptr::from_ref(s) as u64);
    let q = match old {
        Some(o) => core::ptr::from_mut(o) as u64,
        None => 0,
    };
    // SAFETY: 指针指向栈上 24B `StackT`（已清零填充），内核按 24 字节读写。
    unsafe { syscall_abi(SYS_SIGALTSTACK, p, q, 0, 0) }
}

/// 102 裸指针入口（仅负样本测试使用：`old_ptr` 可故意传无效地址验证内核 `-2` 原子失败）。
#[must_use]
pub fn rt_sigprocmask_ptrs(how: u64, set_ptr: u64, old_ptr: u64, sigsetsize: u64) -> i64 {
    // SAFETY: 指针值由调用方提供，本封装只透传给内核 `copy_from_user`/`copy_to_user` 校验，不解引用。
    unsafe { syscall_abi(SYS_RT_SIGPROCMASK, how, set_ptr, old_ptr, sigsetsize) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_x86_64_flag_and_layout_values() {
        assert_eq!(SA_SIGINFO, 4);
        assert_eq!(SA_RESTORER, 0x0400_0000);
        assert_eq!(SA_ONSTACK, 0x0800_0000);
        assert_eq!(SA_NODEFER, 0x4000_0000);
        assert_eq!(SA_RESTART, 0x1000_0000);
        assert_eq!((SIG_BLOCK, SIG_UNBLOCK, SIG_SETMASK), (0, 1, 2));
        assert_eq!((SYS_RT_SIGACTION, SYS_RT_SIGPROCMASK, SYS_RT_SIGRETURN), (101, 102, 103));
        assert_eq!((gregs::G_RDI, gregs::G_RIP, gregs::G_CSGSFS), (8, 16, 18));
        assert_eq!(restorer_addr(), 0); // host non-ring3 fallback
    }

    #[test]
    fn siginfo_little_endian_field_offsets() {
        let mut si = SigInfo::default();
        si.raw[0..4].copy_from_slice(&17u32.to_le_bytes());
        si.raw[4..8].copy_from_slice(&2u32.to_le_bytes());
        si.raw[8..12].copy_from_slice(&3u32.to_le_bytes());
        si.raw[16..20].copy_from_slice(&4242u32.to_le_bytes());
        si.raw[24..28].copy_from_slice(&7u32.to_le_bytes());
        assert_eq!((si.signo(), si.errno(), si.code()), (17, 2, 3));
        assert_eq!((si.pid(), si.status()), (4242, 7));
        assert_eq!(core::mem::size_of::<UContext>(), 304);
        assert_eq!(core::mem::offset_of!(UContext, uc_sigmask), 296);
    }
}
