//! S2（ADR-263）：用户态同步原语的 ring3 验收。

use crate::arch::x86_64::trap::TrapFrame;
use crate::handle::{self, Handle};
use crate::ktests::common::SYNCPROBE_ELF;
use crate::ktest;
use crate::user::{
    self, ABI_MAJOR, ABI_MINOR, KIND_PROC, SI_DESC_BYTES, SI_DESC_HANDLE,
    SI_DESC_KIND, SI_DESC_ROLE, SI_MAGIC, SI_OFF_HANDLES, SYS_PROCESS_CREATE,
    SYS_PROCESS_START, SYS_PROC_REAP, SYS_THREAD_CREATE, syscall_dispatch,
};
use crate::{mm, proc, sched, vmo};

const WORK_PROC_ROLE: u32 = 0x5359;
const SI_VA: u64 = 0x2_5000_0000;
static SYNC_RESULT: [core::sync::atomic::AtomicU64; 16] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 16];
static SYNC_WAIT_PID: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static SYNC_WAIT_RET: [core::sync::atomic::AtomicU64; 3] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 3];
static SYNC_WAIT_READY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn frame0() -> TrapFrame {
    TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    }
}

fn put(i: usize, value: u64) {
    SYNC_RESULT[i].store(value, core::sync::atomic::Ordering::Release);
}

/// 有界轮询等价于 `wait_for_task` 的 Done/Free 判据：每轮同步自陷让出一次并开中断
/// 小窗，既让目标/工人能被 tick 或 `task_wake_tick` 推上来，也把截止判据握在调用方
/// 自己的 TSC 上（不依赖“到期唤醒必定送到/送到后一定有人抢占当前任务”）。
/// 修复 A3 shell 的 §二十七 同形：grind #6 shard2 的 t_syncprobe 300s HANG 现场
/// 就停在阻塞等待里，连 `syncprobe:` 汇总行都没打出来。
fn wait_task_poll(target: usize, deadline_cycles: u64) -> bool {
    let t0 = crate::tsc::now();
    loop {
        if matches!(
            sched::state_of(target),
            sched::TaskState::Done | sched::TaskState::Free
        ) {
            return true;
        }
        if crate::tsc::now().wrapping_sub(t0) >= deadline_cycles {
            return false;
        }
        crate::arch::x86_64::apic::with_interrupts(|| {
            sched::yield_now();
            crate::tsc::spin(20_000);
        });
    }
}

fn sync_waiter() -> ! {
    let pid = SYNC_WAIT_PID.load(core::sync::atomic::Ordering::Acquire) as u16;
    SYNC_WAIT_READY.store(true, core::sync::atomic::Ordering::Release);
    let ret = sched::wait_for_proc(pid, crate::clock::window_cycles(6_000));
    SYNC_WAIT_RET[0].store(u64::from(ret.is_some()), core::sync::atomic::Ordering::Release);
    SYNC_WAIT_RET[1].store(u64::from(ret.unwrap_or(0)), core::sync::atomic::Ordering::Release);
    SYNC_WAIT_RET[2].store(u64::from(proc::proc_is_terminated(pid)), core::sync::atomic::Ordering::Release);
    sched::finish_current();
    sched::yield_now();
    loop { crate::tsc::spin(1000); }
}

fn sync_worker() -> ! {
    let Some(owner) = sched::current_identity() else {
        put(10, 1);
        sched::finish_current();
        sched::yield_now();
        loop { crate::tsc::spin(1000); }
    };
    let job = match proc::job_create(None, 2, 64) {
        Ok(j) => j,
        Err(_) => {
            put(10, 2);
            sched::finish_current();
            sched::yield_now();
            loop { crate::tsc::spin(1000); }
        }
    };
    let jgen = proc::job_gen(job).unwrap_or(0);
    let hj = match handle::grant_job(owner, job, jgen, handle::RIGHT_CREATE | handle::RIGHT_TRANSFER) {
        Ok(h) => h,
        Err(_) => {
            put(10, 3);
            let _ = proc::job_destroy(job);
            sched::finish_current();
            sched::yield_now();
            loop { crate::tsc::spin(1000); }
        }
    };

    let mut f = frame0();
    f.rax = SYS_PROCESS_CREATE;
    f.rdi = hj.0;
    syscall_dispatch(&mut f);
    let hp = Handle(f.rax);
    put(9, f.rax);
    let (pid, pgen) = match handle::resolve(hp, owner, 0) {
        Ok((handle::ObjRef::Proc { slot, gen }, _)) => (slot, gen),
        _ => {
            put(10, 4);
            let _ = handle::close(hp, owner);
            let _ = handle::close(hj, owner);
            let _ = proc::job_destroy(job);
            sched::finish_current();
            sched::yield_now();
            loop { crate::tsc::spin(1000); }
        }
    };
    let Some((aslot, _)) = proc::proc_aspace(pid, pgen) else {
        put(10, 5);
        let _ = handle::close(hp, owner);
        let _ = handle::close(hj, owner);
        let _ = proc::job_destroy(job);
        sched::finish_current();
        sched::yield_now();
        loop { crate::tsc::spin(1000); }
    };
    SYNC_WAIT_PID.store(pid as u64, core::sync::atomic::Ordering::Release);
    SYNC_WAIT_READY.store(false, core::sync::atomic::Ordering::Release);
    let waiter = match sched::spawn(sync_waiter) {
        Ok(g) => g,
        Err(_) => {
            put(10, 16);
            let _ = handle::close(hp, owner);
            let _ = handle::close(hj, owner);
            let _ = proc::job_destroy(job);
            sched::finish_current();
            sched::yield_now();
            loop { crate::tsc::spin(1000); }
        }
    };
    let t_wait = crate::tsc::now();
    while (!SYNC_WAIT_READY.load(core::sync::atomic::Ordering::Acquire)
        || !matches!(sched::state_of(waiter), sched::TaskState::Blocked(_)))
        && crate::tsc::now().wrapping_sub(t_wait) < crate::clock::window_cycles(100)
    {
        sched::yield_now();
    }
    let user::Loaded { entry, stack_top, data_va, owned, .. } = match user::load_into(aslot, SYNCPROBE_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!("syncprobe: load_into 失败 {}", user::describe_load(e));
            put(10, 6);
            let _ = proc::proc_discard(pid);
            let _ = handle::close(hp, owner);
            let _ = handle::close(hj, owner);
            let _ = proc::job_destroy(job);
            sched::finish_current();
            sched::yield_now();
            loop { crate::tsc::spin(1000); }
        }
    };
    if owned.into_current().is_err() {
        put(10, 7);
        let _ = proc::proc_discard(pid);
        let _ = handle::close(hp, owner);
        let _ = handle::close(hj, owner);
        let _ = proc::job_destroy(job);
        sched::finish_current();
        sched::yield_now();
        loop { crate::tsc::spin(1000); }
    }

    f.rax = SYS_THREAD_CREATE;
    f.rdi = hp.0;
    f.rsi = entry;
    f.rdx = stack_top;
    f.r10 = 0;
    syscall_dispatch(&mut f);
    let ht = Handle(f.rax);
    let (gidx, _) = match handle::resolve(ht, owner, 0) {
        Ok((handle::ObjRef::Thread { gidx, id }, _)) => (gidx, id),
        _ => {
            crate::log_fatal!("syncprobe: thread_create/resolve 失败 ret={:#x}", f.rax);
            put(10, 8);
            let _ = proc::proc_discard(pid);
            let _ = handle::close(hp, owner);
            let _ = handle::close(hj, owner);
            let _ = proc::job_destroy(job);
            sched::finish_current();
            sched::yield_now();
            loop { crate::tsc::spin(1000); }
        }
    };

    let work_proc = match handle::dup(hp, owner, handle::RIGHT_READ | handle::RIGHT_WRITE | handle::RIGHT_TRANSFER) {
        Ok(h) => h,
        Err(_) => {
            put(10, 9);
            let _ = proc::proc_discard(pid);
            let _ = handle::close(ht, owner);
            let _ = handle::close(hp, owner);
            let _ = handle::close(hj, owner);
            let _ = proc::job_destroy(job);
            sched::finish_current();
            sched::yield_now();
            loop { crate::tsc::spin(1000); }
        }
    };
    let si = match vmo::vmo_create(1) {
        Ok(v) => v,
        Err(_) => {
            put(10, 10);
            let _ = handle::close(work_proc, owner);
            let _ = proc::proc_discard(pid);
            let _ = handle::close(ht, owner);
            let _ = handle::close(hp, owner);
            let _ = handle::close(hj, owner);
            let _ = proc::job_destroy(job);
            sched::finish_current();
            sched::yield_now();
            loop { crate::tsc::spin(1000); }
        }
    };
    let si_map = match vmo::vmo_map_slot(si, aslot, mm::VirtAddr(SI_VA), mm::PageFlags::USER_R) {
        Ok(m) => m,
        Err(_) => {
            put(10, 11);
            let _ = vmo::vmo_unref(si);
            let _ = handle::close(work_proc, owner);
            let _ = proc::proc_discard(pid);
            let _ = handle::close(ht, owner);
            let _ = handle::close(hp, owner);
            let _ = handle::close(hj, owner);
            let _ = proc::job_destroy(job);
            sched::finish_current();
            sched::yield_now();
            loop { crate::tsc::spin(1000); }
        }
    };
    if sched::own_current(sched::OwnedItem::AsMap(si_map)).is_err() {
        put(10, 12);
        let _ = vmo::vmo_unref(si);
        let _ = handle::close(work_proc, owner);
        let _ = proc::proc_discard(pid);
        let _ = handle::close(ht, owner);
        let _ = handle::close(hp, owner);
        let _ = handle::close(hj, owner);
        let _ = proc::job_destroy(job);
        sched::finish_current();
        sched::yield_now();
        loop { crate::tsc::spin(1000); }
    }
    let mut hdr = [0u8; SI_OFF_HANDLES];
    hdr[0..4].copy_from_slice(&SI_MAGIC.to_le_bytes());
    hdr[4..6].copy_from_slice(&(ABI_MAJOR as u16).to_le_bytes());
    hdr[6..8].copy_from_slice(&(ABI_MINOR as u16).to_le_bytes());
    hdr[8..12].copy_from_slice(&1u32.to_le_bytes());
    if vmo::vmo_write(si, 0, &hdr) != Ok(hdr.len()) {
        put(10, 13);
        let _ = vmo::vmo_unref(si);
        let _ = handle::close(work_proc, owner);
        let _ = proc::proc_discard(pid);
        let _ = handle::close(ht, owner);
        let _ = handle::close(hp, owner);
        let _ = handle::close(hj, owner);
        let _ = proc::job_destroy(job);
        sched::finish_current();
        sched::yield_now();
        loop { crate::tsc::spin(1000); }
    }
    let mut desc = [0u8; SI_DESC_BYTES];
    desc[SI_DESC_ROLE..SI_DESC_ROLE + 4].copy_from_slice(&WORK_PROC_ROLE.to_le_bytes());
    desc[SI_DESC_KIND..SI_DESC_KIND + 4].copy_from_slice(&KIND_PROC.to_le_bytes());
    desc[SI_DESC_HANDLE..SI_DESC_HANDLE + 8].copy_from_slice(&work_proc.0.to_le_bytes());
    if vmo::vmo_write(si, SI_OFF_HANDLES, &desc) != Ok(desc.len()) {
        put(10, 14);
        let _ = vmo::vmo_unref(si);
        let _ = handle::close(work_proc, owner);
        let _ = proc::proc_discard(pid);
        let _ = handle::close(ht, owner);
        let _ = handle::close(hp, owner);
        let _ = handle::close(hj, owner);
        let _ = proc::job_destroy(job);
        sched::finish_current();
        sched::yield_now();
        loop { crate::tsc::spin(1000); }
    }
    let hsi = match handle::grant_vmo(owner, si, handle::RIGHT_READ | handle::RIGHT_WRITE) {
        Ok(h) => h,
        Err(_) => {
            put(10, 15);
            let _ = vmo::vmo_unref(si);
            let _ = handle::close(work_proc, owner);
            let _ = proc::proc_discard(pid);
            let _ = handle::close(ht, owner);
            let _ = handle::close(hp, owner);
            let _ = handle::close(hj, owner);
            let _ = proc::job_destroy(job);
            sched::finish_current();
            sched::yield_now();
            loop { crate::tsc::spin(1000); }
        }
    };
    let _ = vmo::vmo_unref(si);

    f.rax = SYS_PROCESS_START;
    f.rdi = hp.0;
    f.rsi = ht.0;
    f.rdx = hsi.0;
    f.r10 = SI_VA;
    syscall_dispatch(&mut f);
    let started = f.rax == 0;
    put(8, u64::from(!started));
    let _ = handle::close(ht, owner);
    let _ = handle::close(hsi, owner);
    if started {
        sched::yield_now();
        let t0 = crate::tsc::now();
        while peek_u64_in(aslot, data_va + 56) != Some(4)
            && crate::tsc::now().wrapping_sub(t0) < crate::clock::window_cycles(500)
        {
            crate::arch::x86_64::apic::with_interrupts(|| crate::tsc::spin(20_000));
        }
        let base = data_va;
        put(2, peek_u64_in(aslot, base).unwrap_or(u64::MAX));
        put(3, peek_u64_in(aslot, base + 8).unwrap_or(u64::MAX));
        put(4, peek_u64_in(aslot, base + 16).unwrap_or(u64::MAX));
        put(5, peek_u64_in(aslot, base + 24).unwrap_or(u64::MAX));
        put(6, peek_u64_in(aslot, base + 32).unwrap_or(u64::MAX));
        put(7, peek_u64_in(aslot, base + 48).unwrap_or(u64::MAX));
        put(12, peek_u64_in(aslot, base + 40).unwrap_or(u64::MAX));
        put(14, peek_u64_in(aslot, base + 56).unwrap_or(u64::MAX));
        put(15, peek_u64_in(aslot, base + 64).unwrap_or(u64::MAX));
        // 读完再把 release 槽写 1，子程序才退出。否则子进程趁父进程轮询时先
        // 收工，线程名下的用户映射被释放，父进程后续按 AS 读全是"没映射"。
        let _ = user::copy_to_user_in(aslot, base + 72, &1u64.to_le_bytes());
        let _ = wait_task_poll(waiter, crate::clock::window_cycles(6_000));
        put(0, SYNC_WAIT_RET[0].load(core::sync::atomic::Ordering::Acquire));
        put(1, SYNC_WAIT_RET[1].load(core::sync::atomic::Ordering::Acquire));
        put(13, SYNC_WAIT_RET[2].load(core::sync::atomic::Ordering::Acquire));
        let rel_wait = sched::reap_released();
        let _ = sched::terminate_task(waiter);
        let _ = crate::ktests::common::drained_or_free(rel_wait, waiter);
    } else {
        let _ = handle::close(work_proc, owner);
        let _ = proc::proc_discard(pid);
    }
    let _ = crate::ktests::common::drain_reap_for(gidx);
    f.rax = SYS_PROC_REAP;
    f.rdi = hp.0;
    syscall_dispatch(&mut f);
    put(11, u64::from(f.rax != 0));
    let _ = proc::job_destroy(job);
    SYNC_RESULT[10].store(0, core::sync::atomic::Ordering::Relaxed);
    let _ = handle::close(hp, owner);
    let _ = handle::close(hj, owner);
    sched::finish_current();
    sched::yield_now();
    loop { crate::tsc::spin(1000); }
}

fn peek_u64_in(aslot: u16, va: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    if user::copy_from_user_in(aslot, va, &mut b).ok() == Some(8) {
        Some(u64::from_le_bytes(b))
    } else {
        None
    }
}

fn t_syncprobe() -> bool {
    use crate::arch::x86_64::apic;
    sched::init_boot_task();
    sched::start_workers();
    if crate::user::init().is_err() {
        crate::log_fatal!("syncprobe: 用户态落脚页未建立");
        return false;
    }
    if crate::clock::current().is_none() { crate::calibrate_clock_once(); }
    // 取基线前先收口本核已退役但尚未 reap 的槽：旧的 XSAVE 区/地址空间映射页
    // 会在随后开抢断的窗口里被顺带回收，让本用例的 free_frames 出现“凭空多出”的假漂移。
    let _ = sched::reap(crate::arch::x86_64::cpu::self_slot());
    let h0 = handle::live();
    let v0 = vmo::vmo_count();
    let f0 = mm::free_frames();
    let a0 = mm::aspace_count();
    let was_running = apic::timer_running();
    if !was_running { apic::timer_start().ok(); }
    for a in SYNC_RESULT.iter() { a.store(0, core::sync::atomic::Ordering::Relaxed); }
    let g = match sched::spawn(sync_worker) { Ok(g) => g, Err(_) => return false };
    // 修复㉑（2026-12-18，run 50266528389）：负载宿主上 tick 间隔可被拉长到秒级，用户同步
    // 夹具的 sleep_ms（依赖 tick）会把整条 worker 链拖过 30s 的旧上限，外层先超时杀掉 worker
    // ⇒ waited=false 而 r[0..] 已齐全。上限抬到 3000（按最坏 tick 周期折算约 89s），仍在
    // 单跑 180s 宿主超时之内；判据其余不变。
    // grind #6（shard2 run-114）：阻塞等法在 KVM 下仍会整段不返回（串口没有汇总行，300s 被
    // 宿主杀）。改为与 A3 shell 同形的有界轮询：截止判据在调用方自己的 TSC 上，每轮
    // `yield_now` 顺带跑 `task_wake_tick`，停表/丢唤醒都不会让汇总行永远打不出来。
    let waited = wait_task_poll(g, crate::clock::window_cycles(3_000));
    let _rel0 = sched::reap_released();
    let _ = sched::terminate_task(g);
    let drained = crate::ktests::common::drain_reap_for(g);
    if !was_running { apic::timer_stop().ok(); }
    let r: [u64; 16] = core::array::from_fn(|i| SYNC_RESULT[i].load(core::sync::atomic::Ordering::Acquire));
    // **ADR-398 已核实：这里的全局 free_frames 可信，判据保留它。**
    //
    // 【实测】连运 2 次读数逐字相同：`free 95648->95648 (回基线=true) drained=true`。
    // 与 ADR-397 同一个理由：收场段在 `if !was_running { timer_stop }` 之后、
    // 开中断窗口已关，窗口里没有 worker 干扰。
    //
    // **但 `drained_or_free` 那层要换掉**：它的第一个分支是 `reap_released() > rel0`，
    // 任何任务被回收就为真 —— 那是 ADR-395 记过的弱判据。这里改成 `drain_reap_for(g)`，
    // 等**这个任务**的袋子真的空。
    let base_ok = drained && handle::live() == h0 && vmo::vmo_count() == v0
        && mm::free_frames() == f0 && mm::aspace_count() == a0;
    let ok = waited && r[0] == 1 && r[1] == 0 && r[2] == 0x5359_4E43
        && r[3] == 4_000 && r[4] > 0 && r[5] == 0 && r[6] == 0
        && r[7] == 1 && r[8] == 0 && r[9] != 0 && r[10] == 0 && r[11] == 0
        && r[12] == 1 && r[13] == 1 && r[14] == 4 && r[15] == 2 && base_ok;
    crate::log_info!(
        "syncprobe: 判据={} 等待={} 退出={} 计数={} 睡眠={} 降级={} 错误={} 事件超时={} 启动失败={} 工人错={} 回收失败={} 收场={} 原始={:?} 基线=(drained{} h{}->{} v{}->{} f{}->{} a{}->{})",
        ok, r[0], r[1], r[3], r[4], r[5], r[6], r[7], r[8], r[10], r[11], base_ok, r,
        drained, h0, handle::live(), v0, vmo::vmo_count(), f0, mm::free_frames(), a0, mm::aspace_count()
    );
    ok
}

ktest!(KT_SYNCPROBE, t_syncprobe);
