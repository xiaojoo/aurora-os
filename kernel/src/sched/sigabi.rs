//! ADR-880 C11：Linux x86-64 同形信号 ABI 纯值层（无 `crate::` 依赖、无分配、无浮点运算）。
//!
//! 常量与结构体布局逐项对账 Linux `asm/signal.h`、`asm-generic/signal-defs.h`、
//! `asm/sigcontext.h`、`asm/ucontext.h`、`signal.h`（WSL gcc 实测 `sizeof/offsetof`）。
//! 所有字节读写走显式小端标量循环，不产生未对齐引用，也避免非豁免函数出现 xmm 拷贝。
#![allow(missing_docs)]

pub const SIGINFO_SIZE: usize = 128;
pub const SIGSET_BYTES: u64 = 8;

pub const SIG_BLOCK: u64 = 0;
pub const SIG_UNBLOCK: u64 = 1;
pub const SIG_SETMASK: u64 = 2;

pub const SA_SIGINFO: u64 = 0x0000_0004;
pub const SA_RESTORER: u64 = 0x0400_0000;
pub const SA_ONSTACK: u64 = 0x0800_0000;
pub const SA_NODEFER: u64 = 0x4000_0000;
pub const SA_RESTART: u64 = 0x1000_0000;
pub const SA_RESETHAND: u64 = 0x8000_0000;
pub const ALLOWED_RT_FLAGS: u64 = SA_SIGINFO | SA_RESTORER | SA_ONSTACK | SA_NODEFER;

pub const UNBLOCKABLE_BITS: u32 = (1 << 8) | (1 << 18); // signal 9, 19

pub const CLD_EXITED: u32 = 1;
pub const CLD_KILLED: u32 = 2;
pub const CLD_DUMPED: u32 = 3;
pub const SI_USER: u32 = 0;
pub const SI_KERNEL: u32 = 0x80;

pub const G_R8: usize = 0;
pub const G_R9: usize = 1;
pub const G_R10: usize = 2;
pub const G_R11: usize = 3;
pub const G_R12: usize = 4;
pub const G_R13: usize = 5;
pub const G_R14: usize = 6;
pub const G_R15: usize = 7;
pub const G_RDI: usize = 8;
pub const G_RSI: usize = 9;
pub const G_RBP: usize = 10;
pub const G_RBX: usize = 11;
pub const G_RDX: usize = 12;
pub const G_RAX: usize = 13;
pub const G_RCX: usize = 14;
pub const G_RSP: usize = 15;
pub const G_RIP: usize = 16;
pub const G_EFL: usize = 17;
pub const G_CSGSFS: usize = 18;
pub const G_ERR: usize = 19;
pub const G_TRAPNO: usize = 20;
pub const G_OLDMASK: usize = 21;
pub const G_CR2: usize = 22;
pub const GREGS_COUNT: usize = 23;

pub const UC_SIZE: u64 = 304;
pub const INFO_OFFSET: usize = 312;
pub const UC_OFFSET: usize = 8;
pub const FPREGS_OFFSET: usize = 528;
pub const RT_FRAME_SIZE: usize = 1040;

pub const MAGIC1_OFFSET: usize = 440;
pub const MAGIC2_OFFSET: usize = 448;
pub const FRAME_BYTES_OFFSET: usize = 456;
pub const RESTORER_OFFSET: usize = 496;

pub const RT_FRAME_MAGIC1: u64 = 0xA0C0_11C7_0000_0001;
pub const RT_FRAME_MAGIC2: u64 = 0xA0C0_11C7_0000_0002;
pub const RT_FRAME_FLAG_ONALT: u64 = 1;
pub const FRAME_FLAGS_ALLOWED: u64 = RT_FRAME_FLAG_ONALT;

pub const USER_ADDR_LIMIT: u64 = 0x0000_8000_0000_0000;
pub const RFLAGS_USER_MASK: u64 = 0x0000_0FD5;
pub const RFLAGS_IF: u64 = 0x0000_0200;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RtSigAction {
    pub sa_handler: u64,
    pub sa_flags: u64,
    pub sa_restorer: u64,
    pub sa_mask: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct StackT {
    pub ss_sp: u64,
    pub ss_flags: u32,
    pub ss_size: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MContext {
    pub gregs: [u64; 23],
    pub fpregs: u64,
    pub reserved1: [u64; 8],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct UContext {
    pub uc_flags: u64,
    pub uc_link: u64,
    pub uc_stack: StackT,
    pub uc_mcontext: MContext,
    pub uc_sigmask: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RtSigFrame {
    pub pretcode: u64,
    pub uc: UContext,
    pub info: [u8; 128],
    pub magic1: u64,
    pub magic2: u64,
    pub frame_bytes: u64,
    pub ucontext_bytes: u64,
    pub siginfo_bytes: u64,
    pub siginfo_off: u64,
    pub uc_off: u64,
    pub restorer: u64,
    pub saved_active: u64,
    pub frame_flags: u64,
    pub reserved0: u64,
    pub fpregs: [u8; 512],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidatedFrame {
    pub saved_mask: u32,
    pub saved_active: u32,
    pub rflags: u64,
    pub rip: u64,
    pub rsp: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct RtFrameSpec<'a> {
    pub restorer: u64,
    pub gregs: [u64; 23],
    pub info: &'a [u8; 128],
    pub fx: &'a [u8; 512],
    pub ss_sp: u64,
    pub ss_flags: u32,
    pub ss_size: u64,
    pub saved_mask: u64,
    pub saved_active: u32,
    pub frame_flags: u64,
}

pub fn rd_u64(b: &[u8], off: usize) -> u64 {
    let mut v = 0u64;
    for i in 0..8 {
        v |= (b[off + i] as u64) << (8 * i);
    }
    v
}

pub fn wr_u64(b: &mut [u8], off: usize, v: u64) {
    for i in 0..8 {
        b[off + i] = (v >> (8 * i)) as u8;
    }
}

fn wr_u32(b: &mut [u8], off: usize, v: u32) {
    for i in 0..4 {
        b[off + i] = (v >> (8 * i)) as u8;
    }
}

fn copy_bytes(dst: &mut [u8], doff: usize, src: &[u8]) {
    for (i, &v) in src.iter().enumerate() {
        dst[doff + i] = v;
    }
}

pub fn pack_csgsfs(cs: u64, ss: u64) -> u64 {
    (cs & 0xFFFF) | ((ss & 0xFFFF) << 48)
}

pub fn apply_mask_op(cur: u32, how: u64, bits: u64) -> Option<u32> {
    let b = bits as u32;
    let next = match how {
        SIG_BLOCK => cur | b,
        SIG_UNBLOCK => cur & !b,
        SIG_SETMASK => b,
        _ => return None,
    };
    Some(next & !UNBLOCKABLE_BITS)
}

pub fn write_rt_frame(out: &mut [u8], frame_va: u64, spec: &RtFrameSpec<'_>) -> Result<(), ()> {
    if out.len() < RT_FRAME_SIZE || spec.restorer == 0 || frame_va >= USER_ADDR_LIMIT {
        return Err(());
    }
    let total = frame_va.checked_add(RT_FRAME_SIZE as u64).ok_or(())?;
    if total >= USER_ADDR_LIMIT {
        return Err(());
    }
    for b in &mut out[..RT_FRAME_SIZE] {
        *b = 0;
    }
    // pretcode @0
    wr_u64(out, 0, spec.restorer);
    // ucontext @8：uc_flags@0、uc_link@8、uc_stack@16（sp@0, flags@8, 4B pad, size@16）
    wr_u64(out, UC_OFFSET + 16, spec.ss_sp);
    wr_u32(out, UC_OFFSET + 24, spec.ss_flags);
    wr_u64(out, UC_OFFSET + 32, spec.ss_size);
    for (i, &g) in spec.gregs.iter().enumerate() {
        wr_u64(out, UC_OFFSET + 40 + i * 8, g);
    }
    // mcontext.fpregs @184：固定指向帧内嵌 512B FXSAVE 区
    wr_u64(out, UC_OFFSET + 40 + 184, frame_va + FPREGS_OFFSET as u64);
    wr_u64(out, UC_OFFSET + 296, spec.saved_mask as u32 as u64);
    copy_bytes(out, INFO_OFFSET, &spec.info[..]);

    wr_u64(out, MAGIC1_OFFSET, RT_FRAME_MAGIC1);
    wr_u64(out, MAGIC2_OFFSET, RT_FRAME_MAGIC2);
    wr_u64(out, FRAME_BYTES_OFFSET, RT_FRAME_SIZE as u64);
    wr_u64(out, 464, UC_SIZE);
    wr_u64(out, 472, SIGINFO_SIZE as u64);
    wr_u64(out, 480, INFO_OFFSET as u64);
    wr_u64(out, 488, UC_OFFSET as u64);
    wr_u64(out, RESTORER_OFFSET, spec.restorer);
    wr_u64(out, 504, spec.saved_active as u64);
    wr_u64(out, 512, spec.frame_flags);
    wr_u64(out, 520, 0);
    copy_bytes(out, FPREGS_OFFSET, &spec.fx[..]);
    Ok(())
}

pub fn validate_rt_frame(
    b: &[u8],
    frame_va: u64,
    expected_cs: u64,
    expected_ss: u64,
) -> Result<ValidatedFrame, ()> {
    if b.len() < RT_FRAME_SIZE {
        return Err(());
    }
    let end = frame_va.checked_add(RT_FRAME_SIZE as u64).ok_or(())?;
    if frame_va == 0 || end >= USER_ADDR_LIMIT {
        return Err(());
    }
    let pretcode = rd_u64(b, 0);
    if pretcode == 0 || pretcode >= USER_ADDR_LIMIT || rd_u64(b, RESTORER_OFFSET) != pretcode {
        return Err(());
    }
    if rd_u64(b, MAGIC1_OFFSET) != RT_FRAME_MAGIC1 || rd_u64(b, MAGIC2_OFFSET) != RT_FRAME_MAGIC2 {
        return Err(());
    }
    if rd_u64(b, FRAME_BYTES_OFFSET) != RT_FRAME_SIZE as u64
        || rd_u64(b, 464) != UC_SIZE
        || rd_u64(b, 472) != SIGINFO_SIZE as u64
        || rd_u64(b, 480) != INFO_OFFSET as u64
        || rd_u64(b, 488) != UC_OFFSET as u64
        || rd_u64(b, 520) != 0
    {
        return Err(());
    }
    let ff = rd_u64(b, 512);
    if ff & !FRAME_FLAGS_ALLOWED != 0 {
        return Err(());
    }
    let saved_active = rd_u64(b, 504);
    if saved_active > 32 {
        return Err(());
    }
    let uc_flags = rd_u64(b, UC_OFFSET);
    let uc_link = rd_u64(b, UC_OFFSET + 8);
    if uc_flags != 0 || uc_link != 0 {
        return Err(());
    }
    let mask64 = rd_u64(b, UC_OFFSET + 296);
    if mask64 >> 32 != 0 {
        return Err(());
    }
    let csgsfs = rd_u64(b, UC_OFFSET + 40 + G_CSGSFS * 8);
    let cs = csgsfs & 0xFFFF;
    let ss = (csgsfs >> 48) & 0xFFFF;
    if cs != (expected_cs & 0xFFFF) || ss != (expected_ss & 0xFFFF) {
        return Err(());
    }
    if rd_u64(b, UC_OFFSET + 40 + 184) != frame_va + FPREGS_OFFSET as u64 {
        return Err(());
    }
    let rip = rd_u64(b, UC_OFFSET + 40 + G_RIP * 8);
    let rsp = rd_u64(b, UC_OFFSET + 40 + G_RSP * 8);
    if rip == 0 || rip >= USER_ADDR_LIMIT || rsp == 0 || rsp >= USER_ADDR_LIMIT {
        return Err(());
    }
    let fx = &b[FPREGS_OFFSET..FPREGS_OFFSET + 512];
    let mxcsr = u32::from_le_bytes([fx[24], fx[25], fx[26], fx[27]]);
    let mask_raw = u32::from_le_bytes([fx[28], fx[29], fx[30], fx[31]]);
    let mxcsr_mask = if mask_raw == 0 { 0xFFFF } else { mask_raw };
    if mxcsr & !mxcsr_mask != 0 {
        return Err(());
    }
    let rflags = (rd_u64(b, UC_OFFSET + 40 + G_EFL * 8) & RFLAGS_USER_MASK) | RFLAGS_IF;
    Ok(ValidatedFrame {
        saved_mask: (mask64 as u32) & !UNBLOCKABLE_BITS,
        saved_active: saved_active as u32,
        rflags,
        rip,
        rsp,
    })
}
