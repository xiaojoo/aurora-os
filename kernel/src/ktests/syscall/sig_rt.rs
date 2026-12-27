//! ADR-880 C11：Linux 同形 rt 信号 ABI（101/102/103）与真实 ring3 `sigprobe` 验证。
//!
//! 只在 `sig-rt-probe` 特性下编译（ktest 跑批器独立分支只跑 `t_sig_rt_` 前缀）。
//! 三条用例各自独立：①101/102/67 语义与错误码/原子性；②103 正向 GPR/FPU 恢复与 14 组坏帧零部分恢复；
//! ③装载真 `sigprobe.elf` 在 ring3 驱动四阶段（自测/altstack 嵌套/BLOCK pending→UNBLOCK/真子进程 SIGCHLD）。

use crate::arch::x86_64::fpu;
use crate::ktest;
use crate::ktests::common::{call, drain_reap_for, frame0, get_user, put_user, SIGPROBE_ELF};
use crate::sched::{proc, sigabi, signal};
use crate::{apic, mm, sched, tsc, user};

const CTL_MAGIC: u64 = 0x5351_4731_4342_0001;
const UVA_SIZE: u64 = 4096;

fn map_scratch() -> Option<(u64, mm::Mapping)> {
    let va = mm::alloc_user_va_range(1)?;
    let frames = mm::phys_alloc(0, mm::MOD_TEST).ok()?;
    let flags = mm::PageFlags::new(true, false, true).ok()?;
    match mm::map(va, frames, flags) {
        Ok(m) => Some((va.0, m)),
        Err(_) => None,
    }
}

fn put_u64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

fn rd_u64(b: &[u8], off: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[off..off + 8]);
    u64::from_le_bytes(a)
}

fn t_sig_rt_abi_mask_and_oldact() -> bool {
    let me = sched::current_id();
    let saved_mask = signal::mask_of(me);
    let Some((uva, map)) = map_scratch() else {
        return false;
    };
    let mut ok = true;
    let mut old32 = [0u8; 32];
    let mut fr = frame0();
    fr.r10 = 8;

    // 查询未注册 signal 10：handler=0
    let r = call(&mut fr, user::SYS_RT_SIGACTION, 10, 0, uva);
    fr.r10 = 8;
    ok &= r == 0 && get_user(uva, 0, &mut old32) && rd_u64(&old32, 0) == 0;

    // SA_RESTART 明确拒绝 -15，且不改变注册状态
    let mut act = [0u8; 32];
    put_u64(&mut act, 0, 0x1000_0100);
    put_u64(&mut act, 8, sigabi::SA_RESTORER | sigabi::SA_RESTART | sigabi::SA_SIGINFO);
    put_u64(&mut act, 16, 0x1000_0200);
    ok &= put_user(uva, 64, &act);
    fr.r10 = 8;
    let r_restart = call(&mut fr, user::SYS_RT_SIGACTION, 10, uva + 64, uva);
    ok &= r_restart == user::E_NOT_SUPPORTED && !signal::is_rt_abi(me, 10);

    // sigsetsize != 8 / SIG_IGN 哨兵 1 / 缺 SA_RESTORER / 9 与 19 全部拒绝
    fr.r10 = 4;
    ok &= call(&mut fr, user::SYS_RT_SIGACTION, 10, uva + 64, 0) == user::E_INVALID;
    fr.r10 = 8;
    put_u64(&mut act, 0, 1);
    put_u64(&mut act, 8, sigabi::SA_RESTORER);
    ok &= put_user(uva, 64, &act);
    ok &= call(&mut fr, user::SYS_RT_SIGACTION, 10, uva + 64, 0) == user::E_INVALID;
    let mut act_no_rest = [0u8; 32];
    put_u64(&mut act_no_rest, 0, 0x1000_0100);
    put_u64(&mut act_no_rest, 8, sigabi::SA_SIGINFO);
    ok &= put_user(uva, 96, &act_no_rest);
    ok &= call(&mut fr, user::SYS_RT_SIGACTION, 10, uva + 96, 0) == user::E_INVALID;
    ok &= call(&mut fr, user::SYS_RT_SIGACTION, 9, uva + 64, 0) == user::E_INVALID
        && call(&mut fr, user::SYS_RT_SIGACTION, 19, uva + 64, 0) == user::E_INVALID;
    // 高 32 位 mask 非零拒绝
    let mut act_hi = act_no_rest.clone();
    put_u64(&mut act_hi, 24, 1u64 << 33);
    ok &= put_user(uva, 128, &act_hi);
    ok &= call(&mut fr, user::SYS_RT_SIGACTION, 10, uva + 128, 0) == user::E_INVALID;

    // 正确注册 rt handler（SA_SIGINFO|SA_RESTORER），再经 67 内部入口切回 v2，验证两条 ABI 不串
    let mut act_rt = [0u8; 32];
    put_u64(&mut act_rt, 0, 0x1000_0100);
    put_u64(&mut act_rt, 8, sigabi::SA_SIGINFO | sigabi::SA_RESTORER);
    put_u64(&mut act_rt, 16, 0x1000_0200);
    put_u64(&mut act_rt, 24, 0x401);
    ok &= put_user(uva, 160, &act_rt);
    let mut old_out = [0u8; 32];
    ok &= call(&mut fr, user::SYS_RT_SIGACTION, 10, uva + 160, uva) == 0
        && get_user(uva, 0, &mut old_out)
        && signal::is_rt_abi(me, 10)
        && signal::handler_of(me, 10) == 0x1000_0100
        && signal::restorer_of(me, 10) == 0x1000_0200
        && signal::sa_mask_of(me, 10) == 0x401;
    ok &= signal::sigaction_ex(me, 10, 0x1000_0300, 0).is_some()
        && !signal::is_rt_abi(me, 10)
        && signal::handler_of(me, 10) == 0x1000_0300;
    let _ = signal::rt_sigaction_ex(me, 10, 0, 0, 0, 0);

    // 102：SIG_BLOCK 按位或，9/19 永不进入有效 mask；SIG_UNBLOCK 按位与非；SIG_SETMASK 替换；oldset 返回旧值
    signal::set_mask(me, 0);
    let put_bits = |uva_off: usize, b: u64| -> bool {
        let arr = b.to_le_bytes();
        put_user(uva, uva_off, &arr)
    };
    ok &= put_bits(200, 0x3000);
    let oldset_read = |off: usize| -> u64 {
        let mut b = [0u8; 8];
        if get_user(uva, off, &mut b) { rd_u64(&b, 0) } else { u64::MAX }
    };
    fr.r10 = 8;
    ok &= call(&mut fr, user::SYS_RT_SIGPROCMASK, sigabi::SIG_BLOCK, uva + 200, uva + 208) == 0
        && oldset_read(208) == 0
        && signal::mask_of(me) == 0x3000;
    ok &= put_bits(200, (1 << 8) | (1 << 18) | (1 << 14));
    fr.r10 = 8;
    ok &= call(&mut fr, user::SYS_RT_SIGPROCMASK, sigabi::SIG_BLOCK, uva + 200, uva + 208) == 0
        && oldset_read(208) == 0x3000
        && signal::mask_of(me) == (0x3000 | (1 << 14));

    // SIG_SETMASK 替换（不是或）
    ok &= put_bits(200, 0x40);
    fr.r10 = 8;
    ok &= call(&mut fr, user::SYS_RT_SIGPROCMASK, sigabi::SIG_SETMASK, uva + 200, uva + 208) == 0
        && oldset_read(208) == (0x3000 | (1 << 14))
        && signal::mask_of(me) == 0x40;

    // SIG_UNBLOCK 按位与非：先 SETMASK 0x30，再 UNBLOCK 0x10 必须得 0x20（若误写成或/替换都会错）
    ok &= put_bits(200, 0x30);
    fr.r10 = 8;
    ok &= call(&mut fr, user::SYS_RT_SIGPROCMASK, sigabi::SIG_SETMASK, uva + 200, uva + 208) == 0
        && signal::mask_of(me) == 0x30;
    ok &= put_bits(200, 0x10);
    fr.r10 = 8;
    ok &= call(&mut fr, user::SYS_RT_SIGPROCMASK, sigabi::SIG_UNBLOCK, uva + 200, uva + 208) == 0
        && oldset_read(208) == 0x30
        && signal::mask_of(me) == 0x20;

    // 坏 oldset 指针（地址 1）回 -2 且 mask 零修改；how=9 回 -1
    ok &= put_bits(200, 0);
    fr.r10 = 8;
    ok &= call(&mut fr, user::SYS_RT_SIGPROCMASK, sigabi::SIG_SETMASK, uva + 200, 1) == user::E_FAULT
        && signal::mask_of(me) == 0x20;
    fr.r10 = 8;
    ok &= call(&mut fr, user::SYS_RT_SIGPROCMASK, 9, uva + 200, uva + 208) == user::E_INVALID;
    fr.r10 = 4;
    ok &= call(&mut fr, user::SYS_RT_SIGPROCMASK, sigabi::SIG_BLOCK, uva + 200, uva + 208) == user::E_INVALID;

    // sigaltstack(100) 设置/查询/禁用不回归
    let mut stk = [0u8; 24];
    put_u64(&mut stk, 0, 0x1000_8000);
    put_u64(&mut stk, 8, 0);
    put_u64(&mut stk, 16, 8192);
    ok &= put_user(uva, 256, &stk);
    ok &= call(&mut fr, user::SYS_SIGALTSTACK, uva + 256, uva + 280, 0) == 0;
    ok &= call(&mut fr, user::SYS_SIGALTSTACK, 0, uva + 280, 0) == 0;
    let mut got_stk = [0u8; 24];
    ok &= get_user(uva, 280, &mut got_stk) && rd_u64(&got_stk, 0) == 0x1000_8000 && rd_u64(&got_stk, 16) == 8192;
    put_u64(&mut stk, 8, u64::from(signal::SS_DISABLE));
    ok &= put_user(uva, 256, &stk);
    ok &= call(&mut fr, user::SYS_SIGALTSTACK, uva + 256, 0, 0) == 0;

    signal::set_mask(me, saved_mask);
    drop(map);
    crate::log_info!("sig-rt-abi: mask/oldact/restart/9-19/sigaltstack ok={}", ok);
    ok
}

fn t_sig_rt_frame_and_fpu() -> bool {
    let me = sched::current_id();
    let saved_mask = signal::mask_of(me);
    let Some((uva, map)) = map_scratch() else {
        return false;
    };
    let mut orig_fx = [0u8; 512];
    if !fpu::save_fx(&mut orig_fx) {
        drop(map);
        return false;
    }
    let mut test_fx = orig_fx;
    test_fx[24..28].copy_from_slice(&0x1FC0u32.to_le_bytes());

    let mut gregs = [0u64; 23];
    gregs[sigabi::G_RIP] = 0x1000_1000;
    gregs[sigabi::G_RSP] = 0x1000_2000;
    gregs[4] = 0xAABB_CCDD_1122_3344; // G_R12
    gregs[sigabi::G_RAX] = 0x5555_AAAA;
    gregs[sigabi::G_EFL] = 0x202;
    gregs[sigabi::G_CSGSFS] = sigabi::pack_csgsfs(0x23, 0x1b);
    let info = [0u8; 128];
    let spec = sigabi::RtFrameSpec {
        restorer: 0x1000_0400,
        gregs,
        info: &info,
        fx: &test_fx,
        ss_sp: 0x1000_8000,
        ss_flags: 0,
        ss_size: 8192,
        saved_mask: 0x3C,
        saved_active: 0,
        frame_flags: 0,
    };
    let mut buf = [0u8; sigabi::RT_FRAME_SIZE];
    if sigabi::write_rt_frame(&mut buf, uva, &spec).is_err() || !put_user(uva, 0, &buf) {
        drop(map);
        return false;
    }

    // 正向 103：整份恢复 GPR/rax/rflags/rip/rsp/mask/FPU
    signal::set_mask(me, 0x1111);
    let mut fr = frame0();
    fr.cs = 0x23;
    fr.ss = 0x1b;
    fr.rsp = uva + 8;
    let ret = call(&mut fr, user::SYS_RT_SIGRETURN, 0, 0, 0);
    let mut after_fx = [0u8; 512];
    let fx_ok = fpu::save_fx(&mut after_fx)
        && u32::from_le_bytes([after_fx[24], after_fx[25], after_fx[26], after_fx[27]]) == 0x1FC0;
    let pos_ok = ret == 0x5555_AAAA
        && fr.r12 == 0xAABB_CCDD_1122_3344
        && fr.rip == 0x1000_1000
        && fr.rsp == 0x1000_2000
        && (fr.rflags & 0x200) != 0
        && signal::mask_of(me) == 0x3C
        && fx_ok;
    let _ = fpu::restore_fx(&orig_fx);

    // 坏帧零部分恢复：每格只改一个字节域，先恢复好帧再破坏一项
    let off = sigabi::UC_OFFSET;
    let cases: [(usize, u64); 12] = [
        (0, 0),                                       // pretcode=0
        (440, sigabi::RT_FRAME_MAGIC1 ^ 1),           // magic1
        (448, sigabi::RT_FRAME_MAGIC2 ^ 1),           // magic2
        (456, 1024),                                  // frame_bytes
        (464, 296),                                   // uc_bytes
        (472, 64),                                    // siginfo_bytes
        (480, 0),                                     // siginfo_off
        (488, 16),                                    // uc_off
        (496, 0),                                     // restorer=0
        (off + 40 + 184, uva + 2048),                 // fpregs 指针不自指帧内 FXSAVE
        (off + 40 + sigabi::G_CSGSFS * 8, sigabi::pack_csgsfs(0x27, 0x1b)), // cs 不符
        (off + 40 + sigabi::G_RIP * 8, 0x8000_0000_0000), // 非规范 RIP
    ];
    let mut neg_ok = true;
    for (_idx, (o, v)) in cases.iter().enumerate() {
        let _ = sigabi::write_rt_frame(&mut buf, uva, &spec);
        put_u64(&mut buf, *o, *v);
        put_user(uva, 0, &buf);
        fr = frame0();
        fr.cs = 0x23;
        fr.ss = 0x1b;
        fr.rsp = uva + 8;
        fr.r12 = 0x1234_5678;
        fr.rip = 0x7777_0000;
        signal::set_mask(me, 0x2222);
        let r = call(&mut fr, user::SYS_RT_SIGRETURN, 0, 0, 0);
        let mut fx_chk = [0u8; 512];
        let _ = fpu::save_fx(&mut fx_chk);
        let fx_untouched = u32::from_le_bytes([fx_chk[24], fx_chk[25], fx_chk[26], fx_chk[27]]) != 0x1FC0;
        neg_ok &= r == user::E_INVALID
            && fr.r12 == 0x1234_5678
            && fr.rip == 0x7777_0000
            && fr.rsp == uva + 8
            && signal::mask_of(me) == 0x2222
            && fx_untouched;
    }
    // 第 13 项：mxcsr 保留位伪造（在 FXSAVE 内偏移 24）
    let _ = sigabi::write_rt_frame(&mut buf, uva, &spec);
    buf[552..556].copy_from_slice(&0x8000_0000u32.to_le_bytes());
    put_user(uva, 0, &buf);
    fr = frame0();
    fr.cs = 0x23;
    fr.ss = 0x1b;
    fr.rsp = uva + 8;
    fr.r12 = 0x1234_5678;
    fr.rip = 0x7777_0000;
    signal::set_mask(me, 0x2222);
    let r_mx = call(&mut fr, user::SYS_RT_SIGRETURN, 0, 0, 0);
    neg_ok &= r_mx == user::E_INVALID && fr.r12 == 0x1234_5678 && signal::mask_of(me) == 0x2222;

    // 第 14 项：rsp 指向用户不可读低地址 -> E_FAULT(-2)，无部分恢复
    fr.rsp = 0x10;
    fr.r12 = 0x1234_5678;
    fr.rip = 0x7777_0000;
    signal::set_mask(me, 0x2222);
    let r_oob = call(&mut fr, user::SYS_RT_SIGRETURN, 0, 0, 0);
    neg_ok &= r_oob == user::E_FAULT && fr.r12 == 0x1234_5678 && signal::mask_of(me) == 0x2222;

    signal::set_mask(me, saved_mask);
    drop(map);
    crate::log_info!("sig-rt-103: pos_ok={} bad14_zero_partial={}", pos_ok, neg_ok);
    pos_ok && neg_ok
}

fn spin_window_cycles(cycles: u64) {
    apic::with_interrupts(|| {
        let t0 = tsc::now();
        while tsc::now().wrapping_sub(t0) < cycles {
            tsc::spin(20_000);
        }
        let _ = sched::wait_for_boot_task(300_000_000);
    });
}

fn wait_task_done(g: usize, budget_cycles: u64) -> bool {
    apic::with_interrupts(|| {
        let t0 = tsc::now();
        while !matches!(sched::state_of(g), sched::TaskState::Done | sched::TaskState::Free)
            && tsc::now().wrapping_sub(t0) < budget_cycles
        {
            tsc::spin(20_000);
        }
        let _ = sched::wait_for_boot_task(300_000_000);
        matches!(sched::state_of(g), sched::TaskState::Done | sched::TaskState::Free)
    })
}

struct Ctl<'a> {
    base: u64,
    _m: core::marker::PhantomData<&'a ()>,
}

impl Ctl<'_> {
    fn w(&self, i: usize) -> u64 {
        user::read_at(self.base + (i as u64) * 8).unwrap_or(u64::MAX)
    }
    fn set(&self, i: usize, v: u64) -> bool {
        user::write_at(self.base + (i as u64) * 8, v);
        true
    }
    fn wait_ack(&self, t: usize, target: u64, cycles: u64) -> u64 {
        apic::with_interrupts(|| {
            let t0 = tsc::now();
            while tsc::now().wrapping_sub(t0) < cycles {
                let a = self.w(1);
                if a == target || (target == 303 && a == 400) {
                    return a;
                }
                // ack >= 1000 是 sigprobe 主动报错码，或父进程提前退出，立即交回读数不白等。
                if (a >= 1000 && a < 10000 && a != 100 && a != 101 && a != 102 && a != 103 && a != 104)
                    || matches!(sched::state_of(t), sched::TaskState::Done | sched::TaskState::Free)
                {
                    return a;
                }
                tsc::spin(20_000);
                let _ = sched::wait_for_boot_task(20_000_000);
            }
            self.w(1)
        })
    }
}

fn t_sig_rt_sigprobe_ring3() -> bool {
    sched::init_boot_task();
    sched::start_workers();
    let me = sched::current_id();
    let saved_mask = signal::mask_of(me);
    let job = match proc::job_create(None, 16, 256) {
        Ok(j) => j,
        Err(_) => return false,
    };
    let p_parent = match proc::proc_create(job) {
        Ok(p) => p,
        Err(_) => {
            let _ = proc::job_destroy(job);
            return false;
        }
    };

    let timer_was_running = apic::timer_running();
    if !timer_was_running {
        if crate::clock::current().is_none() {
            crate::calibrate_clock_once();
        }
        let _ = apic::timer_start();
    }

    let rt0 = user::rt_sigreturn_calls();
    let v20 = user::sigreturn_calls();
    let mut ok = true;

    let loaded = match user::load(SIGPROBE_ELF) {
        Ok(l) => l,
        Err(_) => {
            if !timer_was_running { apic::timer_stop().ok(); }
            let _ = proc::proc_discard(p_parent);
            let _ = proc::job_destroy(job);
            return false;
        }
    };
    let data_va = loaded.data_va;
    let pages = loaded.pages;
    let t = match sched::spawn_user_held(loaded.entry, loaded.stack_top, 10, loaded.owned) {
        Ok(t) => t,
        Err(_) => {
            if !timer_was_running { apic::timer_stop().ok(); }
            let _ = proc::proc_discard(p_parent);
            let _ = proc::job_destroy(job);
            return false;
        }
    };
    let mut attached = matches!(proc::proc_attach_thread(p_parent), Ok(()));
    attached &= sched::set_proc_id(t, p_parent);
    attached &= sched::release_task(t);
    if !attached {
        let _ = sched::terminate_task(t);
        let _ = drain_reap_for(t);
        let _ = proc::proc_discard(p_parent);
        let _ = proc::job_destroy(job);
        if !timer_was_running { apic::timer_stop().ok(); }
        return false;
    }

    // 在装载的数据段附近扫描 SIGCTL 魔数定位控制块（不依赖符号表，抗 strip）
    let mut magic_addr = None;
    let qwords = (pages.min(64) as usize) * 512 + 512;
    let mut i = 0usize;
    while i < qwords {
        let va = data_va + (i as u64) * 8;
        if user::read_at(va) == Some(CTL_MAGIC) {
            magic_addr = Some(va);
            break;
        }
        i += 1;
    }
    let Some(maddr) = magic_addr else {
        crate::log_fatal!("sig-rt ring3: 未找到 SIGCTL 魔数 data_va={:#x}", data_va);
        let _ = sched::terminate_task(t);
        let _ = drain_reap_for(t);
        let _ = proc::proc_reap(p_parent);
        let _ = proc::proc_discard(p_parent);
        let _ = proc::job_destroy(job);
        if !timer_was_running { apic::timer_stop().ok(); }
        signal::clear_task(me);
        signal::set_mask(me, saved_mask);
        return false;
    };
    let ctl = Ctl { base: maddr + 8, _m: core::marker::PhantomData };
    let big_budget = 180_000_000_000u64;

    // 阶段 A：101/102 负样本、mask 语义、sigaltstack、真 SIGSEGV SA_SIGINFO 三参与 103 GPR/RIP 恢复
    let ack_pre = ctl.wait_ack(t, 99, big_budget);
    let mut raise11 = false;
    let ack_a = if ack_pre == 99 {
        raise11 = signal::raise(t, 11);
        ctl.wait_ack(t, 100, big_budget)
    } else {
        ack_pre
    };
    let child_entry = ctl.w(16);
    let child_stack_top = ctl.w(17);
    crate::log_info!("sig-rt phaseA: pre={} raise11={} ack={} detail={:#x} child_entry={:#x}", ack_pre, raise11, ack_a, ctl.w(15), child_entry);
    ok &= ack_pre == 99 && raise11 && ack_a == 100 && child_entry != 0 && child_stack_top != 0;

    // 阶段 B：altstack 嵌套（外层 10 在 altstack 自旋 -> 内核 raise 12 -> 内层 12 在 altstack 运行并 ret 回外层 -> ret 回主线）
    ok &= ctl.set(0, 1);
    let ack_b_ready = ctl.wait_ack(t, 101, big_budget);
    let mut raise10 = false;
    let mut raise12 = false;
    let ack_b_end = if ack_b_ready == 101 {
        raise10 = signal::raise(t, 10);
        let ack_running = ctl.wait_ack(t, 102, big_budget);
        if ack_running == 102 {
            raise12 = signal::raise(t, 12);
            ctl.wait_ack(t, 104, big_budget)
        } else {
            ack_running
        }
    } else {
        ack_b_ready
    };
    let (o_rsp, i_rsp) = (ctl.w(4), ctl.w(5));
    let alt_sp = ctl.w(2);
    let alt_end = alt_sp.saturating_add(ctl.w(3));
    crate::log_info!(
        "sig-rt phaseB: ready={} raise10={} raise12={} end={} o_rsp={:#x} i_rsp={:#x} alt=[{:#x},{:#x}) bad={}",
        ack_b_ready, raise10, raise12, ack_b_end, o_rsp, i_rsp, alt_sp, alt_end, ctl.w(13)
    );
    ok &= raise10 && raise12 && ack_b_end == 104
        && o_rsp >= alt_sp && o_rsp < alt_end && i_rsp >= alt_sp && i_rsp < alt_end && i_rsp < o_rsp;

    // 阶段 C：BLOCK 13 -> 内核 raise 13 -> pending 有 handler 未跑 -> UNBLOCK -> ret 前投递 handler 跑 1 次
    ok &= ctl.set(0, 2);
    let ack_c_ready = ctl.wait_ack(t, 200, big_budget);
    let mut raised13 = false;
    let mut still_blocked = false;
    let ack_c_end = if ack_c_ready == 200 {
        raised13 = signal::raise(t, 13);
        spin_window_cycles(500_000_000);
        still_blocked = ctl.w(8) == 0 && (signal::pending_of(t) & (1 << 12)) != 0;
        ok &= ctl.set(0, 20);
        ctl.wait_ack(t, 202, big_budget)
    } else {
        ack_c_ready
    };
    crate::log_info!(
        "sig-rt phaseC: ready={} raise13={} still_blocked={} end={} h_cnt={} mask={:#x}",
        ack_c_ready, raised13, still_blocked, ack_c_end, ctl.w(8), signal::mask_of(t)
    );
    ok &= raised13 && still_blocked && ack_c_end == 202 && ctl.w(8) == 1;

    // 阶段 D：三个真实子进程退出 -> ring3 SIGCHLD 读 si_pid/si_code/si_status（CLD_EXITED/KILLED/DUMPED）
    ok &= ctl.set(0, 3);
    let ack_d_ready = ctl.wait_ack(t, 300, big_budget);
    ok &= ack_d_ready == 300;
    let mut chld_ok = true;
    if ack_d_ready == 300 {
        for k in 1u64..=3 {
            let mode: u64 = if k == 1 { 20 } else { 21 };
            let exp_exit: u32 = if k == 1 { 7 } else if k == 2 { 130 } else { 139 };
            let Ok(c) = proc::proc_create_with_parent(job, p_parent) else {
                chld_ok = false;
                break;
            };
            let Ok(ct) = sched::spawn_user_held(child_entry, child_stack_top, mode, sched::OwnedSet::new()) else {
                let _ = proc::proc_discard(c);
                chld_ok = false;
                break;
            };
            let mut c_ok = matches!(proc::proc_attach_thread(c), Ok(())) && sched::set_proc_id(ct, c);
            c_ok &= ctl.set(14, u64::from(c));
            c_ok &= sched::release_task(ct);
            c_ok &= ctl.set(0, 30 + k);
            if k == 2 && c_ok {
                c_ok &= signal::raise(ct, 2);
            }
            if k == 3 && c_ok {
                c_ok &= signal::raise(ct, 11);
            }
            let ack_child = if c_ok { ctl.wait_ack(t, 300 + k, big_budget) } else { 0 };
            let child_done = wait_task_done(ct, 120_000_000_000);
            let exited = proc::proc_exit_code(c);
            let drained = child_done && drain_reap_for(ct);
            let reaped = child_done && proc::proc_reap(c).is_ok();
            crate::log_info!(
                "sig-rt chld[{}]: pid={} mode={} ack={} done={} exit={} exp_exit={} si_bad={}",
                k, c, mode, ack_child, child_done, exited, exp_exit, ctl.w(13)
            );
            let ack_ok = ack_child == 300 + k || (k == 3 && ack_child == 400);
            chld_ok &= c_ok && ack_ok && child_done && exited == exp_exit && drained && reaped;
        }
    }
    ok &= chld_ok;

    // 真进程退出 0 验证：先确认停驻在 ack=400，再发 99 放行退出
    let ack_park = ctl.wait_ack(t, 400, big_budget);
    ok &= ack_park == 400;
    ok &= ctl.set(0, 99);
    let parent_done = wait_task_done(t, 120_000_000_000);
    let parent_exit = proc::proc_exit_code(p_parent);
    let ack_end = ctl.w(1);
    let rt_delta = user::rt_sigreturn_calls().wrapping_sub(rt0);
    let v2_delta = user::sigreturn_calls().wrapping_sub(v20);
    let reaped_p = drain_reap_for(t) && proc::proc_reap(p_parent).is_ok();
    crate::log_info!(
        "sigprobe: ring3 {} ack={} exit={} rt103_delta={} v268_delta={} chld_ok={}",
        if ok && parent_done && parent_exit == 0 && rt_delta >= 7 && v2_delta == 0 && reaped_p { "OK" } else { "BAD" },
        ack_end, parent_exit, rt_delta, v2_delta, chld_ok
    );
    ok &= parent_done && parent_exit == 0 && rt_delta >= 7 && v2_delta == 0 && reaped_p;

    if !timer_was_running {
        apic::timer_stop().ok();
    }
    signal::clear_task(me);
    signal::set_mask(me, saved_mask);
    let _ = proc::job_destroy(job);
    ok
}

ktest!(T_SIG_RT_ABI_MASK_AND_OLDACT, t_sig_rt_abi_mask_and_oldact);
ktest!(T_SIG_RT_FRAME_AND_FPU, t_sig_rt_frame_and_fpu);
ktest!(T_SIG_RT_SIGPROBE_RING3, t_sig_rt_sigprobe_ring3);
