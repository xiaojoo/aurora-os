//! ADR-879/880：阶段 C 信号与 Core 真实 ring3 探针。
//!
//! 模式（由启动参数 `rdi` 写入 `START_MODE`）：
//! - `1`：C10 Core e2e 子进程（循环打安全 syscall 等待信号收工）；
//! - `10`：C11 `sigprobe` 完整 rt 信号 ABI 四阶段测试（rt_sigaction/procmask 负样本与 mask 语义、
//!   `sigaltstack` 查询、SA_SIGINFO 三参与 `ucontext` GPR/RIP 经 103 恢复、altstack 嵌套 handler、
//!   BLOCK pending → UNBLOCK 投递、真实子进程 SIGCHLD 的 `si_pid/si_code/si_status`）；
//! - `20`：立即以退出码 7 退出（SIGCHLD `CLD_EXITED` 子进程助手）；
//! - `21`：自旋等待内核投递终止信号（`CLD_KILLED` 子进程助手）；
//! - `22`：读未映射低地址触发 SIGSEGV（Core，`CLD_DUMPED` 子进程助手）。

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU64, Ordering};

use aurora_user_runtime::sigrt::{
    self, gregs, rt_sigaction, rt_sigaction_raw, rt_sigprocmask, rt_sigprocmask_raw, sigaltstack,
    SigAction, SigInfo, StackT, UContext, SA_ONSTACK, SA_RESTART, SA_SIGINFO, SIGCHLD, SIGKILL, SIG_SETMASK,
    SIG_BLOCK, SIG_UNBLOCK, SS_ONSTACK, SS_DISABLE,
};
use aurora_user_runtime::uptime_us;

// 上面常量的正确子集在本模块内逐一绑定（SIG_STOP 用 SIGSTOP 别名避免拼写差异）。
const _: () = assert!(sigrt::SIGSTOP == 19);

const CTL_MAGIC: u64 = 0x5351_4731_4342_0001;

// 控制块 words 索引约定（内核测试按同样下标读写；内核通过魔数扫描定位 `magic` 首址）。
const W_CMD: usize = 0;
const W_ACK: usize = 1;
const W_ALT_SP: usize = 2;
const W_ALT_SIZE: usize = 3;
const W_OUTER_RSP: usize = 4;
const W_INNER_RSP: usize = 5;
const W_INNER_DONE: usize = 6;
const W_INNER_GATE: usize = 7;
const W_H_CNT: usize = 8;
const W_SI_SEQ: usize = 9;
const W_SI_PID: usize = 10;
const W_SI_CODE: usize = 11;
const W_SI_STATUS: usize = 12;
const W_SI_BAD: usize = 13;
const W_EXP_PID: usize = 14;
const W_ERR_DETAIL: usize = 15;
const W_CHILD_ENTRY: usize = 16;
const W_CHILD_STACK_TOP: usize = 17;

#[no_mangle]
#[allow(dead_code)]
static mut CHILD_STACK: [u8; 8192] = [0u8; 8192];

const ACK_A_OK: u64 = 100;
const ACK_NEST_READY: u64 = 101;
const ACK_OUTER_RUNNING: u64 = 102;
const ACK_OUTER_DONE: u64 = 103;
const ACK_NEST_OK: u64 = 104;
const ACK_BLOCK_READY: u64 = 200;
const ACK_UNBLOCK_OK: u64 = 202;
const ACK_CHLD_READY: u64 = 300;
const ACK_ALL_OK: u64 = 400;

#[repr(C, align(64))]
struct CtlBlock {
    #[allow(dead_code)]
    magic: u64,
    words: [AtomicU64; 32],
}

#[no_mangle]
static SIGCTL: CtlBlock = CtlBlock {
    magic: CTL_MAGIC,
    words: [const { AtomicU64::new(0) }; 32],
};

#[repr(align(16))]
#[allow(dead_code)]
struct AltBuf([u8; 32768]);

#[no_mangle]
static mut ALT_BUF: AltBuf = AltBuf([0u8; 32768]);

#[no_mangle]
/// rt_sigreturn 恢复 G_R12 的验证回读槽。
pub static FAULT_R12_OUT: AtomicU64 = AtomicU64::new(0);
#[no_mangle]
/// sig11 handler 置位的循环放行门。
pub static SIG11_GATE: AtomicU64 = AtomicU64::new(0);
static FAULT_CNT: AtomicU64 = AtomicU64::new(0);
static SIG11_EXPECT_R12: AtomicU64 = AtomicU64::new(0x1111_2222_3333_4444);
static SEGV_BAD: AtomicU64 = AtomicU64::new(0);

#[no_mangle]
/// 启动参数 `rdi`（运行模式）。
pub static START_MODE: AtomicU64 = AtomicU64::new(0);

#[no_mangle]
/// C10 Core 等待模式结果标记。
pub static RESULT_OK: AtomicU64 = AtomicU64::new(0);

core::arch::global_asm!(
    r#"
    .section .text._start,"ax"
    .global _start
_start:
    mov [rip + START_MODE], rdi
    and rsp, -16
    cmp rdi, 20
    je mode_exit7
    cmp rdi, 21
    je mode_spin
    cmp rdi, 22
    je mode_segv
    cmp rdi, 10
    je mode_sig_rt
    cmp rdi, 300
    jb not_stress_mode
    cmp rdi, 308
    jae not_stress_mode
    sub rdi, 300
    call stress_worker_entry
    ud2
not_stress_mode:
    call run_core_wait
    ud2

mode_exit7:
    call mode_exit7_entry
    ud2
mode_spin:
    call spin_forever
    ud2
mode_segv:
    call mode_segv_entry
    ud2
mode_sig_rt:
    call run_sig_rt_phase_machine
    ud2

    .section .text.sig11_fn,"ax"
    .global sig11_target_fn
sig11_target_fn:
    push r12
    movabs r12, 0x1111222233334444
sig11_loop_top:
    mov eax, 7
    int 0x80
    mov rax, qword ptr [rip + SIG11_GATE]
    test rax, rax
    jz sig11_loop_top
    mov [rip + FAULT_R12_OUT], r12
    pop r12
    ret

    .section .text.child_entry,"ax"
    .globl child_helper_entry
child_helper_entry:
    cmp rdi, 20
    je child_exit7
    jmp child_spin
child_exit7:
    mov eax, 3
    mov edi, 7
    int 0x80
child_spin:
    mov eax, 7
    int 0x80
    pause
    jmp child_spin
"#
);

extern "C" {
    fn sig11_target_fn();
}

fn publish_child_helper() {
    let entry: u64;
    let stack_base: u64;
    // SAFETY: lea 只取符号地址，不访存；CHILD_STACK 为 8192B .bss 数组。
    unsafe {
        core::arch::asm!("lea {}, [rip + child_helper_entry]", out(reg) entry, options(nomem, nostack, preserves_flags));
        core::arch::asm!("lea {}, [rip + {sym}]", out(reg) stack_base, sym = sym CHILD_STACK, options(nomem, nostack, preserves_flags));
    }
    ctl_set(W_CHILD_ENTRY, entry);
    ctl_set(W_CHILD_STACK_TOP, stack_base + 8192);
}


macro_rules! fptr {
    ($f:path) => {{
        let p: u64;
        // SAFETY: lea 只取函数地址，不访存；RIP 相对避免 4 GiB 基址下 R_X86_64_32S 溢出。
        unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym $f, options(nomem, nostack, preserves_flags)) };
        p
    }};
}

fn ctl_get(i: usize) -> u64 {
    SIGCTL.words[i].load(Ordering::SeqCst)
}

fn ctl_set(i: usize, v: u64) {
    SIGCTL.words[i].store(v, Ordering::SeqCst);
}

fn spin_until_cmd(want: u64) -> bool {
    let mut n: u64 = 0;
    while n < 400_000_000 {
        if ctl_get(W_CMD) == want {
            return true;
        }
        if n % 1024 == 0 {
            let _ = uptime_us();
        }
        core::hint::spin_loop();
        n += 1;
    }
    false
}

fn fail(code: u64, detail: u64) -> ! {
    ctl_set(W_ERR_DETAIL, detail);
    ctl_set(W_ACK, code);
    aurora_user_runtime::exit(91)
}

#[no_mangle]
extern "C" fn run_core_wait() -> ! {
    RESULT_OK.store(0xC0DE_0001, Ordering::Relaxed);
    loop {
        let _ = uptime_us();
        core::hint::spin_loop();
    }
}

extern "C" fn on_sig11_rt(rdi: u64, si: *mut SigInfo, uc: *mut UContext) {
    if rdi != 11 || si.is_null() || uc.is_null() {
        SEGV_BAD.store(1, Ordering::SeqCst);
        SIG11_GATE.store(1, Ordering::SeqCst);
        return;
    }
    // SAFETY: 内核 rt 帧保证 rsi/rdx 指向帧内 128B siginfo 与 304B ucontext，生命周期覆盖整个 handler。
    let (signo, saved_r12, gregs_ptr) = unsafe { ((*si).signo(), (*uc).uc_mcontext.gregs[gregs::G_R12], core::ptr::addr_of_mut!((*uc).uc_mcontext.gregs)) };
    if signo != 11 || saved_r12 != SIG11_EXPECT_R12.load(Ordering::SeqCst) {
        SEGV_BAD.store(2, Ordering::SeqCst);
        SIG11_GATE.store(1, Ordering::SeqCst);
        return;
    }
    // SAFETY: gregs_ptr 指向本 rt 帧内嵌 ucontext 的 gregs 数组，下标在 0..23 内。
    unsafe {
        (*gregs_ptr)[gregs::G_R12] = 0x5E5E_5E5E_5E5E_5E5E;
    }
    FAULT_CNT.fetch_add(1, Ordering::SeqCst);
    SIG11_GATE.store(1, Ordering::SeqCst);
}

extern "C" fn on_outer10(rdi: u64, si: *mut SigInfo, uc: *mut UContext) {
    let mut rsp_now: u64 = 0;
    // SAFETY: mov rsp 只是读取当前栈指针寄存器，不修改内存。
    unsafe {
        core::arch::asm!("mov {}, rsp", out(reg) rsp_now, options(nomem, preserves_flags));
    }
    let alt_sp = ctl_get(W_ALT_SP);
    let alt_end = alt_sp.saturating_add(ctl_get(W_ALT_SIZE));
    if rdi != 10 || si.is_null() || uc.is_null() || rsp_now < alt_sp || rsp_now >= alt_end {
        ctl_set(W_SI_BAD, 10);
        ctl_set(W_INNER_DONE, 1);
        ctl_set(W_INNER_GATE, 1);
        return;
    }
    // SAFETY: uc 为内核 rt 帧内有效 ucontext。
    let interrupted_sp = unsafe { (*uc).uc_mcontext.gregs[15] };
    if interrupted_sp >= alt_sp && interrupted_sp < alt_end {
        ctl_set(W_SI_BAD, 11);
    }
    let mut st = StackT::default();
    if sigaltstack(None, Some(&mut st)) != 0 || st.ss_flags & SS_ONSTACK == 0 {
        ctl_set(W_SI_BAD, 12);
    }
    ctl_set(W_OUTER_RSP, rsp_now);
    ctl_set(W_ACK, ACK_OUTER_RUNNING);

    let mut n: u64 = 0;
    while ctl_get(W_INNER_DONE) == 0 && n < 400_000_000 {
        if n % 1024 == 0 {
            let _ = uptime_us();
        }
        core::hint::spin_loop();
        n += 1;
    }
    if ctl_get(W_INNER_DONE) == 0 {
        ctl_set(W_SI_BAD, 13);
    }
    ctl_set(W_INNER_GATE, 1);
    ctl_set(W_ACK, ACK_OUTER_DONE);
}

extern "C" fn on_inner12(rdi: u64, _si: *mut SigInfo, _uc: *mut UContext) {
    let mut rsp_now: u64 = 0;
    // SAFETY: 读取当前栈指针寄存器。
    unsafe {
        core::arch::asm!("mov {}, rsp", out(reg) rsp_now, options(nomem, preserves_flags));
    }
    if rdi != 12 {
        ctl_set(W_SI_BAD, 20);
    }
    ctl_set(W_INNER_RSP, rsp_now);
    ctl_set(W_INNER_DONE, 1);
}

extern "C" fn on_sig13(rdi: u64, _si: *mut SigInfo, _uc: *mut UContext) {
    if rdi == 13 {
        ctl_set(W_H_CNT, ctl_get(W_H_CNT).wrapping_add(1));
    }
}

extern "C" fn on_sigchld(rdi: u64, si: *mut SigInfo, uc: *mut UContext) {
    if rdi != u64::from(SIGCHLD) || si.is_null() || uc.is_null() {
        ctl_set(W_SI_BAD, 30);
        return;
    }
    // SAFETY: 内核投递的 128B siginfo 指针在本 handler 内有效。
    let (pid, code, status, signo) = unsafe { ((*si).pid(), (*si).code(), (*si).status(), (*si).signo()) };
    if signo != SIGCHLD {
        ctl_set(W_SI_BAD, 31);
    }
    ctl_set(W_SI_PID, pid as u64);
    ctl_set(W_SI_CODE, code as u64);
    ctl_set(W_SI_STATUS, status as u64);
    // 三个字段先写，最后递增 seq 作为可见性屏障（SeqCst 序）。
    let seq = ctl_get(W_SI_SEQ);
    ctl_set(W_SI_SEQ, seq.wrapping_add(1));
}

fn phase_a_selftests() -> u64 {
    // 1) 101 参数与 flags 拒绝矩阵
    let mut old = SigAction::default();
    if rt_sigaction_raw(10, None, Some(&mut old), 8) != 0 || old.sa_handler != 0 {
        return 1001;
    }
    let bad_restart = sigrt::SigAction {
        sa_handler: fptr!(on_sig13),
        sa_flags: sigrt::SA_RESTORER | SA_RESTART | SA_SIGINFO,
        sa_restorer: sigrt::restorer_addr(),
        sa_mask: 0,
    };
    if rt_sigaction_raw(10, Some(&bad_restart), None, 8) != -15 {
        return 1002;
    }
    if rt_sigaction_raw(10, None, Some(&mut old), 4) != -1 {
        return 1003;
    }
    let sig_ign = sigrt::SigAction { sa_handler: 1, sa_flags: sigrt::SA_RESTORER, sa_restorer: sigrt::restorer_addr(), sa_mask: 0 };
    if rt_sigaction_raw(10, Some(&sig_ign), None, 8) != -1 {
        return 1004;
    }
    let no_rest = sigrt::SigAction { sa_handler: fptr!(on_sig13), sa_flags: SA_SIGINFO, sa_restorer: 0, sa_mask: 0 };
    if rt_sigaction_raw(10, Some(&no_rest), None, 8) != -1 {
        return 1005;
    }
    if rt_sigaction(SIGKILL, fptr!(on_sig13), SA_SIGINFO, 0, None) != -1
        || rt_sigaction(sigrt::SIGSTOP, fptr!(on_sig13), SA_SIGINFO, 0, None) != -1
    {
        return 1006;
    }
    // 验证负样本确实没污染 signal 10 注册
    if rt_sigaction_raw(10, None, Some(&mut old), 8) != 0 || old.sa_handler != 0 {
        return 1007;
    }

    // 2) 102 mask 语义：9/19 永不入有效 mask；SETMASK 替换；UNBLOCK 非；坏指针原子失败
    let unb = (1u64 << 8) | (1u64 << 18);
    let mut prev = 0u64;
    if rt_sigprocmask(SIG_SETMASK, Some(0xFFFF_FFFF), Some(&mut prev)) != 0 {
        return 1008;
    }
    let mut cur = 0u64;
    if rt_sigprocmask(SIG_BLOCK, None, Some(&mut cur)) != 0 || cur != (0xFFFF_FFFFu64 & !unb) {
        return 1009;
    }
    if rt_sigprocmask(SIG_SETMASK, Some(0), Some(&mut prev)) != 0 || prev != cur {
        return 1010;
    }
    if rt_sigprocmask(SIG_BLOCK, Some(1 << 9), Some(&mut prev)) != 0 || prev != 0 {
        return 1011;
    }
    let bit10 = 1u64 << 9; // signal 10 的 bit 下标为 9
    if rt_sigprocmask(SIG_SETMASK, Some(bit10), Some(&mut prev)) != 0 || prev != bit10 {
        ctl_set(W_ERR_DETAIL, prev);
        return 1012;
    }
    if rt_sigprocmask(SIG_UNBLOCK, Some(bit10), Some(&mut prev)) != 0 || prev != bit10 {
        return 1013;
    }
    if rt_sigprocmask_raw(9, Some(1), None, 8) != -1 || rt_sigprocmask_raw(0, Some(1), None, 4) != -1 {
        return 1014;
    }
    // 坏 oldset 指针先失败，mask 保持 0 不变
    // SAFETY: 通过 syscall_abi 直接传指针 1 专测 EFAULT，不读 Rust 引用。
    let one_bit: u64 = 1 << 9;
    let bad_old = sigrt::rt_sigprocmask_ptrs(SIG_SETMASK, core::ptr::from_ref(&one_bit) as u64, 1, 8);
    if bad_old != -2 {
        return 1015;
    }
    if rt_sigprocmask(SIG_BLOCK, None, Some(&mut cur)) != 0 || cur != 0 {
        return 1016;
    }

    // 3) sigaltstack 配置与查询
    let alt_base: u64;
    // SAFETY: lea 取 ALT_BUF 起始地址，不访存。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) alt_base, sym = sym ALT_BUF, options(nomem, nostack, preserves_flags)); }
    let req = StackT { ss_sp: alt_base, ss_flags: 0, ss_pad: 0, ss_size: 32768 };
    let mut got = StackT::default();
    if sigaltstack(Some(&req), Some(&mut got)) != 0 {
        return 1017;
    }
    if sigaltstack(None, Some(&mut got)) != 0 || got.ss_sp != alt_base || got.ss_size != 32768 || got.ss_flags & SS_DISABLE != 0 {
        return 1018;
    }
    ctl_set(W_ALT_SP, alt_base);
    ctl_set(W_ALT_SIZE, 32768);

    // 4) 内核 raise 信号 11 -> SA_SIGINFO 三参 -> ucontext 读到被打断的 G_R12 -> 改写 G_R12 -> 103 恢复
    if rt_sigaction(11, fptr!(on_sig11_rt), SA_SIGINFO, 0, None) != 0 {
        return 1019;
    }
    FAULT_CNT.store(0, Ordering::SeqCst);
    SEGV_BAD.store(0, Ordering::SeqCst);
    FAULT_R12_OUT.store(0, Ordering::SeqCst);
    SIG11_GATE.store(0, Ordering::SeqCst);
    ctl_set(W_ACK, 99); // 通知内核窗口已就绪，可 signal::raise(t, 11)
    // SAFETY: sig11_target_fn 在 ring3 循环执行 int 0x80 直到 handler 写 SIG11_GATE=1 后正常 ret 回来。
    unsafe { sig11_target_fn() };
    if FAULT_CNT.load(Ordering::SeqCst) != 1
        || SEGV_BAD.load(Ordering::SeqCst) != 0
        || FAULT_R12_OUT.load(Ordering::SeqCst) != 0x5E5E_5E5E_5E5E_5E5E
    {
        ctl_set(W_ERR_DETAIL, (FAULT_CNT.load(Ordering::SeqCst) << 32) | FAULT_R12_OUT.load(Ordering::SeqCst));
        return 1020;
    }
    let _ = rt_sigaction(11, 0, 0, 0, None);
    0
}

#[no_mangle]
extern "C" fn run_sig_rt_phase_machine() -> ! {
    publish_child_helper();
    ctl_set(W_ERR_DETAIL, 0);
    let a = phase_a_selftests();
    if a != 0 {
        fail(a, if ctl_get(W_ERR_DETAIL) != 0 { ctl_get(W_ERR_DETAIL) } else { a });
    }
    ctl_set(W_ACK, ACK_A_OK);

    // 阶段 B：内核发 W_CMD=1 后注册 altstack 嵌套 handler 并进入自旋。
    if !spin_until_cmd(1) {
        fail(1101, 1);
    }
    if rt_sigaction(10, fptr!(on_outer10), SA_SIGINFO | SA_ONSTACK, 0, None) != 0
        || rt_sigaction(12, fptr!(on_inner12), SA_SIGINFO | SA_ONSTACK, 0, None) != 0
    {
        fail(1102, 2);
    }
    ctl_set(W_SI_BAD, 0);
    ctl_set(W_ACK, ACK_NEST_READY);
    let mut n: u64 = 0;
    while ctl_get(W_INNER_GATE) == 0 && n < 800_000_000 {
        if n % 1024 == 0 {
            let _ = uptime_us();
        }
        core::hint::spin_loop();
        n += 1;
    }
    let o_rsp = ctl_get(W_OUTER_RSP);
    let i_rsp = ctl_get(W_INNER_RSP);
    let alt_sp = ctl_get(W_ALT_SP);
    let alt_end = alt_sp.saturating_add(ctl_get(W_ALT_SIZE));
    if ctl_get(W_ACK) != ACK_OUTER_DONE || ctl_get(W_SI_BAD) != 0 {
        fail(1103, ctl_get(W_SI_BAD));
    }
    if o_rsp < alt_sp || o_rsp >= alt_end || i_rsp < alt_sp || i_rsp >= alt_end || i_rsp >= o_rsp {
        fail(1104, i_rsp);
    }
    ctl_set(W_ACK, ACK_NEST_OK);

    // 阶段 C：BLOCK pending → 确认 handler 未跑 → UNBLOCK 后返回前立即投递。
    if !spin_until_cmd(2) {
        fail(1201, 2);
    }
    ctl_set(W_H_CNT, 0);
    if rt_sigaction(13, fptr!(on_sig13), SA_SIGINFO, 0, None) != 0 {
        fail(1202, 2);
    }
    let bit12 = 1u64 << 12; // signal 13 的 bit 下标为 12
    let mut old_m = 0u64;
    if rt_sigprocmask(SIG_BLOCK, Some(bit12), Some(&mut old_m)) != 0 || old_m != 0 {
        fail(1203, old_m);
    }
    ctl_set(W_ACK, ACK_BLOCK_READY);
    if !spin_until_cmd(20) {
        fail(1204, 20);
    }
    let mut before_unblock = 0u64;
    if rt_sigprocmask(SIG_UNBLOCK, Some(bit12), Some(&mut before_unblock)) != 0 || before_unblock != bit12 {
        fail(1205, before_unblock);
    }
    if ctl_get(W_H_CNT) != 1 {
        fail(1206, ctl_get(W_H_CNT));
    }
    ctl_set(W_ACK, ACK_UNBLOCK_OK);

    // 阶段 D：三个真实子进程退出 -> ring3 SIGCHLD 读 si_pid/si_code/si_status。
    if !spin_until_cmd(3) {
        fail(1301, 3);
    }
    if rt_sigaction(SIGCHLD, fptr!(on_sigchld), SA_SIGINFO, 0, None) != 0 {
        fail(1302, 3);
    }
    ctl_set(W_SI_SEQ, 0);
    ctl_set(W_SI_BAD, 0);
    ctl_set(W_ACK, ACK_CHLD_READY);
    for k in 1u64..=3 {
        if !spin_until_cmd(30 + k) {
            fail(1310 + k * 10, ctl_get(W_SI_SEQ));
        }
        let mut spins: u64 = 0;
        while ctl_get(W_SI_SEQ) < k && spins < 400_000_000 {
            if spins % 1024 == 0 {
                let _ = uptime_us();
            }
            core::hint::spin_loop();
            spins += 1;
        }
        if ctl_get(W_SI_SEQ) != k {
            fail(1320 + k, ctl_get(W_SI_SEQ));
        }
        let exp_pid = ctl_get(W_EXP_PID);
        let (exp_code, exp_status) = if k == 1 { (1u64, 7u64) } else if k == 2 { (2u64, 2u64) } else { (3u64, 11u64) };
        if ctl_get(W_SI_PID) != exp_pid || ctl_get(W_SI_CODE) != exp_code || ctl_get(W_SI_STATUS) != exp_status || ctl_get(W_SI_BAD) != 0 {
            ctl_set(W_ERR_DETAIL, ctl_get(W_SI_CODE) | (ctl_get(W_SI_STATUS) << 16) | (ctl_get(W_SI_PID) << 32));
            fail(1330 + k, exp_pid);
        }
        ctl_set(W_ACK, 300 + k);
    }
    ctl_set(W_ACK, ACK_ALL_OK);
    // 停在 ack=400 等内核读完控制块并发 W_CMD=99 放行，避免退出回收先释放 SIGCTL 页造成 SMP 读竞争。
    let _ = spin_until_cmd(99);
    aurora_user_runtime::exit(0)
}

#[no_mangle]
extern "C" fn spin_forever() -> ! {
    loop {
        let _ = uptime_us();
    }
}

#[no_mangle]
extern "C" fn mode_exit7_entry() -> ! {
    aurora_user_runtime::exit(7)
}

#[no_mangle]
extern "C" fn mode_segv_entry() -> ! {
    // SAFETY: 专测读取一个明确未映射的用户低地址触发 SIGSEGV Core 路径，永不返回。
    unsafe {
        let _ = core::ptr::read_volatile(0x1000_0000usize as *const u64);
    }
    spin_forever()
}


// ---- ADR-880 C12：SMP 并发压力模式（arg = 300 + worker_id，由 `_start` 转成 0..7） ----
const STRESS_NW: usize = 8;



#[allow(dead_code)]


const ST_MAGIC: u64 = 0x5354_434E_5445_5201;

#[repr(C)]
struct StressStats {
    magic: u64,
    hits: AtomicU64,
    alt_ok: AtomicU64,
    chld_ok: AtomicU64,
    err: AtomicU64,
    ready: AtomicU64,
    done_mask: AtomicU64,
}

#[allow(dead_code)]
static ST: StressStats = StressStats {
    magic: ST_MAGIC,
    hits: AtomicU64::new(0),
    alt_ok: AtomicU64::new(0),
    chld_ok: AtomicU64::new(0),
    err: AtomicU64::new(0),
    ready: AtomicU64::new(0),
    done_mask: AtomicU64::new(0),
};


fn st_cnt(off: usize) -> &'static AtomicU64 {
    let base: u64;
    // SAFETY: lea 取 ST 符号基址不访存，RIP 相对避免 4 GiB 链接基址下 32S 绝对寻址。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) base, sym = sym ST, options(nomem, nostack, preserves_flags)); }
    // SAFETY: 偏移恒为 8/16/24/32（hits/alt_ok/chld_ok/err 字段，8B 对齐且在结构体 40B 内），单例存活期静态。
    unsafe { &*((base + off as u64) as *const AtomicU64) }
}

extern "C" fn stress_on10(rdi: u64, si: *mut SigInfo, uc: *mut UContext) {
    let mut rsp_now: u64 = 0;
    // SAFETY: 读取当前栈指针寄存器，不修改内存。
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp_now, options(nomem, preserves_flags)); }
    if rdi != 10 || si.is_null() || uc.is_null() {
        st_cnt(32).fetch_add(1, Ordering::SeqCst);
        return;
    }
    // SAFETY: 内核 rt 帧投递的 ucontext 指针在本 handler 存活期内有效。
    let (ssp, sfl, ssz) = unsafe { ((*uc).uc_stack.ss_sp, (*uc).uc_stack.ss_flags, (*uc).uc_stack.ss_size) };
    st_cnt(8).fetch_add(1, Ordering::SeqCst);
    if sfl & SS_ONSTACK != 0 && rsp_now >= ssp && rsp_now < ssp.saturating_add(ssz) {
        st_cnt(16).fetch_add(1, Ordering::SeqCst);
    } else {
        st_cnt(32).fetch_add(1, Ordering::SeqCst);
    }
}

extern "C" fn stress_on17(rdi: u64, si: *mut SigInfo, _uc: *mut UContext) {
    if rdi != 17 || si.is_null() {
        st_cnt(32).fetch_add(1, Ordering::SeqCst);
        return;
    }
    // SAFETY: 内核 rt 帧投递的 siginfo 指针在本 handler 存活期内有效。
    let (signo, code, status) = unsafe { ((*si).signo(), (*si).code(), (*si).status()) };
    if signo == 17 && code == 1 && status == 7 {
        st_cnt(24).fetch_add(1, Ordering::SeqCst);
    } else {
        st_cnt(32).fetch_add(1, Ordering::SeqCst);
    }
}

#[no_mangle]
extern "C" fn stress_worker_entry(arg: u64) -> ! {
    let idx = (arg as usize) % STRESS_NW;
    // 运行时 mmap 分配（不进静态 BSS）：非 stress 模式不映射这页，保持 C10 的 Core 64KiB 页候选规模不变。
    let Ok(mp_ptr) = aurora_user_runtime::mmap(4096) else {
        st_cnt(32).fetch_add(1, Ordering::SeqCst);
        aurora_user_runtime::exit(87)
    };
    let my_alt = mp_ptr as u64;
    // SAFETY: mmap 返回 4096B 可写用户区，worker 独占并在 sigaltstack 前整页触零（避免 lazy 页未驻留）。
    unsafe { core::slice::from_raw_parts_mut(mp_ptr, 4096).fill(0); }
    let stk = StackT { ss_sp: my_alt, ss_flags: 0, ss_pad: 0, ss_size: 4096 };
    if sigaltstack(Some(&stk), None) != 0 {
        st_cnt(32).fetch_add(1, Ordering::SeqCst);
        aurora_user_runtime::exit(88);
    }
    if rt_sigaction(10, fptr!(stress_on10), SA_SIGINFO | SA_ONSTACK, 0, None) != 0
        || rt_sigaction(SIGCHLD, fptr!(stress_on17), SA_SIGINFO, 0, None) != 0
    {
        st_cnt(32).fetch_add(1, Ordering::SeqCst);
        aurora_user_runtime::exit(89);
    }
    st_cnt(40).fetch_add(1, Ordering::SeqCst); // ready
    let bit10 = 1u64 << 9;
    for i in 0..400usize {
        let _ = rt_sigprocmask(SIG_BLOCK, Some(bit10), None);
        for _ in 0..24 {
            core::hint::spin_loop();
        }
        if i % 32 == 0 {
            let _ = uptime_us();
        }
        let _ = rt_sigprocmask(SIG_UNBLOCK, Some(bit10), None);
    }
    let _ = rt_sigprocmask(SIG_SETMASK, Some(0), None);
    let mut settle = 0u64;
    while settle < 400_000 {
        if settle % 256 == 0 {
            let _ = uptime_us();
        }
        core::hint::spin_loop();
        settle += 1;
    }
    st_cnt(48).fetch_or(1u64 << idx, Ordering::SeqCst);
    aurora_user_runtime::exit(0)
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    aurora_user_runtime::exit(77)
}
