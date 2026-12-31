//! ADR-134：`kill` 的内核侧判据——18 号的句柄语义。
//!
//! `kill` 命令在用户态（shell），但**能不能杀**这件事全在内核。本用例只测约定面：
//! 1. **11 号建的 Proc 句柄带 `RIGHT_WRITE`** ⇒ 18 号能直接杀（句柄是 capability，
//!    授权由 11 号那一刀给出，不是 `kill` 自己另找的旁路）；
//! 2. 杀完进程 `terminated=true`（27/28 号看得到），线程被真收掉；
//! 3. 负样本：拿 **Job 句柄**打 18 号 ⇒ `-4`（类型不符不静默当成"杀不了"）；
//! 4. 负样本：进程被 reap 之后句柄失效 ⇒ `-5`（不是 -4）；
//! 5. 用例自清：进程/Job 清零、句柄关掉。
//!
//! **为什么这里不测"按 pid 杀"**：句柄是 capability，能看到 pid 不等于能杀
//! （ADR-134 决策 1）。按 pid 反查句柄是用户态的账（shell 记 `(pid, 句柄)`），
//! 内核不提供那个号——本用例证明的正是"必须经手柄"这条。

use crate::arch::x86_64::trap::TrapFrame;
use crate::handle::{self, Handle};
use crate::ktest;
use crate::ktests::common::HELLO_ELF;
use crate::user::{self, syscall_dispatch};
use crate::{proc, sched};

/// 本用例专用的等待队列号（与 `p7b` 的 4 号错开，避免两个用例抢同一张队列）。
const PKILL_QID: u8 = 6;

fn frame0() -> TrapFrame {
    TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    }
}

/// 被杀的工人：登记到进程名下，然后**阻塞在等待队列上**等死。
///
/// **为什么必须起真的线程**：18 号对空进程只会把它置成终止态（返回 0），
/// 不会经历 `terminate_task → proc_thread_exited` 的线程收尾路径。起一条线程，
/// 才能单独验证"真收掉 1 条 + 进程已终止"；空进程的终止/回收由第⑤格验证。
///
/// **为什么阻塞而不是自旋**（第一版自旋 ⇒ 整档 HANG，实测）：自旋的工人 IF=0 占着
/// CPU 不让出，被杀之前 BSP 等它就再也回不来（BACKLOG 记过的 wedge 形状：截断的
/// worker 按"活跃必让出"归类）。阻塞在等待队列上的工人让出 CPU、能被 18 号收掉，
/// deadline 取 20 个 tick 兜底——被杀后那两份注册是孤儿，让轮自己到期把槽放开
/// （与 `p7b_blocked_worker` 同一条纪律，见 sched.rs 的注释）。
fn kill_worker() -> ! {
    if let Some(q) = crate::sync::wait_queue(PKILL_QID) {
        let tick = crate::clock::current().map_or_else(
            crate::clock::max_tick_period_cycles,
            |c| c.tick_period_cycles,
        );
        let _ = q.wait_while_until(
            PKILL_QID,
            || false, // 条件永不成立 ⇒ 一直等到被杀
            crate::tsc::now().wrapping_add(tick * 20),
        );
    }
    sched::finish_current();
    sched::yield_now();
    loop {
        crate::tsc::spin(3_000);
    }
}

/// 一个 Job + 它名下的一个进程（**不起线程**：本用例只测句柄语义）。
fn make_job_proc(owner: (usize, u32)) -> Option<(Handle, Handle, u16, u16)> {
    let job = proc::job_create(None, 2, 64).ok()?;
    let jgen = proc::job_gen(job).unwrap_or(0);
    let hj = handle::grant_job(
        owner,
        job,
        jgen,
        handle::RIGHT_READ | handle::RIGHT_CREATE | handle::RIGHT_TRANSFER,
    )
    .ok()?;
    let mut f = frame0();
    f.rax = user::SYS_PROCESS_CREATE;
    f.rdi = hj.0;
    syscall_dispatch(&mut f);
    let hp = Handle(f.rax);
    match handle::resolve(hp, owner, 0) {
        Ok((handle::ObjRef::Proc { slot, .. }, _)) => Some((hj, hp, slot, job)),
        _ => None,
    }
}

fn t_proc_kill() -> bool {
    use crate::user::E_DENIED;
    crate::log_info!("prockill: 起（18 号的句柄语义判据）");
    // 与 `t_proc_info` 同一条纪律：`.ktests` 次序由链接器决定，排在前面时任务 0
    // 还没登记 ⇒ 先探、缺了才建；排在后面时再调会重写 tasks[0] 的 owned 袋，
    // 把别的用例的现场清掉（那次的症状记在 procinfo.rs 的注释里）。
    if sched::current_identity().is_none() {
        sched::init_boot_task();
    }
    // 用例自足（ADR-900 store-probe 档实测）：顺序不再保证更早的用例开过
    // BSP 调度闸门与时钟；⑥ 段用户线程被 SIGKILL 唤醒后要能被 yield_now 换上换下，
    // 缺 mark_sched(0) 会卡在 kill_process_threads 的等待循环里（实测 run-275495 前）。
    crate::arch::x86_64::cpu::mark_sched(0);
    crate::arch::x86_64::apic::timer_start().ok();
    let Some(owner) = sched::current_identity() else {
        crate::log_fatal!("prockill: 没有当前任务身份");
        return false;
    };

    let Some((hj, hp, pid, job_slot)) = make_job_proc(owner) else {
        crate::log_fatal!("prockill: 造 Job/Proc 失败");
        return false;
    };

    // ---- ① 11 号给的句柄带 `RIGHT_WRITE`**（`has` 是句柄层的权限查询）。
    //     这一格是"kill 能干活"的前提：18 号要 WRITE，没有它就一路 -5。
    let writable_ok = handle::has(hp, owner, handle::RIGHT_WRITE);

    // ---- ①' **收窄权限后就不能杀**（capability 语义的核心负样本）。
    //     `handle_dup` 把同一个进程复制成一份只有 READ 的句柄 ⇒ 拿它打 18 号必须被拒。
    //     这一格证明"18 号按句柄权限判"，而不是"拿到 pid 就能杀"。
    //     负样本（变异）：把 18 号的 `RIGHT_WRITE` 要求去掉 ⇒ 这一格红。
    let narrowed = handle::dup(hp, owner, handle::RIGHT_READ).ok();
    let narrow_denied = match narrowed {
        Some(hn) => {
            let mut fn1 = frame0();
            fn1.rax = user::SYS_PROCESS_KILL;
            fn1.rdi = hn.0;
            syscall_dispatch(&mut fn1);
            let denied = fn1.rax == crate::user::E_DENIED;
            let _ = handle::close(hn, owner);
            denied
        }
        None => false,
    };

    // ---- ② 负样本：拿 **Job 句柄**打 18 号 ⇒ -4（类型不符）。
    let mut f2 = frame0();
    f2.rax = user::SYS_PROCESS_KILL;
    f2.rdi = hj.0;
    syscall_dispatch(&mut f2);
    let type_ok = f2.rax == E_DENIED;

    // ---- ③ 给进程起一条真线程（否则杀完不是僵尸，见 `kill_worker` 的注释）。
    let attached = proc::proc_attach_thread(pid).is_ok();
    let mut gid = usize::MAX;
    let mut spawned = false;
    match sched::spawn(kill_worker) {
        Ok(g) => {
            spawned = sched::set_proc_id(g, pid);
            gid = g;
            // **不要求它"跑过一次"也不要求它"已阻塞"**：18 号扫的是
            // `state != Free && proc_id == pid`（`kill_process_threads`），线程**在槽里、
            // 归属已登记**就够了。两版更严的判据都红过：等"变 Blocked"在 a2-exec 档
            // 不成立（实测 run-1744/run-1749：那个档的调度环境与 handles 档不同，
            // 工人未必在 200 轮 `yield_now` 里被换上去）；等 `runs > 0` 同样不成立
            // （它可能还没被调度过就被 18 号收了）。
            // 这一格只验**归属登记**这件事：线程槽的 proc_id 就是我们建的那个进程。
        }
        Err(_) => {}
    }
    let owned_ok = gid != usize::MAX
        && sched::state_of(gid) != sched::TaskState::Free
        && sched::proc_id_of(gid) == pid;
    let threads_ok = attached && spawned && owned_ok;

    // ---- ④ 18 号杀它 ⇒ 真收掉 1 条线程、进程变僵尸。
    let mut f3 = frame0();
    f3.rax = user::SYS_PROCESS_KILL;
    f3.rdi = hp.0;
    syscall_dispatch(&mut f3);
    let killed_rc = f3.rax;
    // 收掉的线程数：这条进程名下**恰好一条**线程 ⇒ 必须是 1。
    // （用 `== 1` 而不是 `>= 1`：多收一条就意味着 proc_id 认错了人。）
    let killed_ok = killed_rc == 1;
    // 杀完必须是"已终止"（27/28 号看得到 `terminated`）。
    let terminated_ok = proc::proc_is_terminated(pid);

    // ---- ④ 负样本：句柄失效（进程已被 reap）⇒ -5，不是 -4。
    //     先 reap 再打 18 号：18 号的判据是 `proc_live(pid, gen)` 不成立 ⇒ E_BAD_HANDLE。
    let reaped = proc::proc_reap(pid).is_ok();
    let mut f4 = frame0();
    f4.rax = user::SYS_PROCESS_KILL;
    f4.rdi = hp.0;
    syscall_dispatch(&mut f4);
    let stale_ok = reaped && f4.rax == crate::user::E_BAD_HANDLE;

    // ---- ⑤ 29 号 `SYS_PROC_KILL_BY_PID`：pid 只是寻址，授权靠 capability。
    //     造第二个 Job/Proc，按 pid 打 29 号（调用者名下有带 WRITE 的句柄）⇒ 能杀。
    let mut by_pid_ok = false;
    let mut no_cap_ok = false;
    let mut empty_terminated = false;
    let mut empty_reaped = false;
    if let Some((hj2, hp2, pid2, js2)) = make_job_proc(owner) {
        // ⑤a 正样本：29 号按 pid 杀。空进程没有线程可收，返回 0，但必须进入终止态，
        // 否则启动失败留下的 Proc/AS 无法 reap（S5 重复 run 实测撞到的漏账）。
        let mut f5 = frame0();
        f5.rax = user::SYS_PROC_KILL_BY_PID;
        f5.rdi = u64::from(pid2);
        syscall_dispatch(&mut f5);
        by_pid_ok = f5.rax == 0;
        empty_terminated = proc::proc_is_terminated(pid2);
        empty_reaped = proc::proc_reap(pid2).is_ok();

        // ⑤b 负样本：**把唯一带 WRITE 的句柄关掉**之后，29 号按同一个 pid
        //     必须 -5（而不是照样能杀）——这证明 29 号不是"按 pid 直接操作"的旁路。
        let closed = handle::close(hp2, owner).is_ok();
        let mut f6 = frame0();
        f6.rax = user::SYS_PROC_KILL_BY_PID;
        f6.rdi = u64::from(pid2);
        syscall_dispatch(&mut f6);
        no_cap_ok = closed && f6.rax == crate::user::E_BAD_HANDLE;

        // 清理第二组：空进程已在 ⑤a reap；Job 销毁；句柄关掉。
        let _ = proc::job_destroy(js2);
        let _ = handle::close(hj2, owner);
    }

    // ---- ⑥ ADR-870：用户任务 18 号走 SIGKILL（阻塞目标先被信号唤醒），
    //     不直接 terminate_task；返回值仍为真收掉的线程数，退出码必须是 128+9=137。
    let mut user_signal_ok = false;
    let mut user_blocked = false;
    let mut user_exit_137 = false;
    let mut user_default_terminated = false;
    let mut user_terminated = false;
    let mut user_cleaned = false;
    // 自足：跳板须在 make_job_proc 建立第一个非内核 AS 之前建，不依赖更早的 ktest 跑过 load。
    let tramp3 = crate::user::ensure_trampoline().is_some();
    if let Some((hj3, hp3, pid3, js3)) = make_job_proc(owner) {
        let attached3 = proc::proc_attach_thread(pid3).is_ok();
        if attached3 {
            match crate::user::load(HELLO_ELF) {
                Ok(l) => {
                    let term0 = crate::sched::signal::default_terminated();
                    let kills0 = crate::user::kills();
                    match sched::spawn_user(l.entry, l.stack_top, 0, l.owned) {
                        Ok(g) => {
                            let id = sched::id_of(g);
                            let tok = crate::sync::WaitToken {
                                queue: 15,
                                seq: 0x8700_0000 | u64::from(id),
                            };
                            let bound = sched::set_proc_id(g, pid3);
                            let blocked_set = bound && sched::block_task(g, tok);
                            user_blocked = blocked_set
                                && matches!(sched::state_of(g), sched::TaskState::Blocked(t) if t == tok);
                            let mut fk = frame0();
                            fk.rax = user::SYS_PROCESS_KILL;
                            fk.rdi = hp3.0;
                            syscall_dispatch(&mut fk);
                            user_signal_ok = fk.rax == 1;
                            user_exit_137 = proc::proc_exit_code(pid3) == 137;
                            user_terminated = proc::proc_is_terminated(pid3);
                            user_default_terminated =
                                crate::sched::signal::default_terminated() == term0 + 1
                                    && crate::user::kills() == kills0 + 1;
                            if !user_terminated {
                                let _ = sched::terminate_task_if(g, id);
                            }
                            let _ = crate::ktests::common::drain_reap();
                            let reaped3 = proc::proc_reap(pid3).is_ok();
                            let hp3c = handle::close(hp3, owner).is_ok();
                            let job3 = proc::job_destroy(js3).is_ok();
                            let hj3c = handle::close(hj3, owner).is_ok();
                            user_cleaned = reaped3 && hp3c && job3 && hj3c;
                        }
                        Err(_) => {
                            let _ = proc::proc_discard(pid3);
                            let _ = proc::job_destroy(js3);
                            let _ = handle::close(hj3, owner);
                            let _ = handle::close(hp3, owner);
                        }
                    }
                }
                Err(_) => {
                    let _ = proc::proc_discard(pid3);
                    let _ = proc::job_destroy(js3);
                    let _ = handle::close(hj3, owner);
                    let _ = handle::close(hp3, owner);
                }
            }
        } else {
            let _ = proc::proc_discard(pid3);
            let _ = proc::job_destroy(js3);
            let _ = handle::close(hj3, owner);
            let _ = handle::close(hp3, owner);
        }
    }

    // ---- 清理：Job 销掉、两个句柄关掉。收尾不变量会点名"还有进程记录没交出去"
    //     与"还有句柄没关"，所以清理失败也要红。
    let mut cleaned = true;
    cleaned &= proc::job_destroy(job_slot).is_ok();
    for h in [hj, hp] {
        cleaned &= handle::close(h, owner).is_ok();
    }

    let ok = writable_ok && narrow_denied && type_ok && threads_ok && killed_ok && terminated_ok
        && stale_ok && by_pid_ok && empty_terminated && empty_reaped && no_cap_ok && cleaned
        && user_signal_ok && user_blocked && user_exit_137 && user_default_terminated
        && user_terminated && user_cleaned && tramp3;
    crate::log_info!(
        "prockill: 判据={} 句柄带WRITE={} 收窄拒={} 类型拒={} 有线程={} 杀掉={} 已终止={} 句柄失效={} 按pid杀={} 空进程终止={} 空进程回收={} 无句柄拒={} 清理={} 用户信号={} 阻塞唤醒={} 退出137={} 默认终止={} 用户终止={} 用户清理={}",
        ok, writable_ok, narrow_denied, type_ok, threads_ok, killed_ok, terminated_ok, stale_ok,
        by_pid_ok, empty_terminated, empty_reaped, no_cap_ok, cleaned,
        user_signal_ok, user_blocked, user_exit_137, user_default_terminated,
        user_terminated, user_cleaned
    );
    ok
}
#[cfg(feature = "fault-thread-grant-fail")]
fn t_thread_create_cleanup() -> bool {
    use crate::user::{E_EXHAUSTED, SYS_THREAD_CREATE};
    if sched::current_identity().is_none() {
        sched::init_boot_task();
    }
    let Some(owner) = sched::current_identity() else { return false };
    let Some((hj, hp, pid, job)) = make_job_proc(owner) else { return false };
    let pgen = proc::proc_gen(pid).unwrap_or(0);
    let mut existing = usize::MAX;
    let shape_ok = (|| {
        let (aslot, _) = proc::proc_aspace(pid, pgen)?;
        let base = 0x2_4000_0000u64;
        let code_frame = crate::mm::phys_alloc(0, crate::mm::MOD_TEST).ok()?;
        let stack_frame = crate::mm::phys_alloc(0, crate::mm::MOD_TEST).ok()?;
        let _code_map = crate::mm::aspace_map_slot(
            aslot,
            &[code_frame.base().0],
            crate::mm::VirtAddr(base),
            crate::mm::PageFlags::USER_RX,
            crate::mm::MOD_TEST,
        ).ok()?;
        let _stack_map = crate::mm::aspace_map_slot(
            aslot,
            &[stack_frame.base().0],
            crate::mm::VirtAddr(base + crate::mm::PAGE as u64),
            crate::mm::PageFlags::USER_RW,
            crate::mm::MOD_TEST,
        ).ok()?;
        if proc::proc_attach_thread(pid).is_err() {
            return None;
        }
        existing = sched::spawn(kill_worker).ok()?;
        if !sched::set_proc_id(existing, pid) {
            return None;
        }
        let before = proc::proc_info(pid as usize)?.threads;
        let mut f = frame0();
        f.rax = SYS_THREAD_CREATE;
        f.rdi = hp.0;
        f.rsi = base;
        f.rdx = base + 2 * crate::mm::PAGE as u64 - 16;
        crate::user::set_thread_grant_fail_for_test(true);
        syscall_dispatch(&mut f);
        crate::user::set_thread_grant_fail_for_test(false);
        let after = proc::proc_info(pid as usize)?.threads;
        let terminated = proc::proc_info(pid as usize)?.terminated;
        crate::log_info!(
            "thread-create-cleanup: ret={:#x} threads={}->{} terminated={}",
            f.rax, before, after, terminated
        );
        Some(f.rax == E_EXHAUSTED && before == 1 && after == 1 && !terminated)
    })().unwrap_or(false);
    if existing != usize::MAX {
        let _ = sched::terminate_task(existing);
    }
    let _ = crate::ktests::common::drain_reap();
    let proc_clean = if proc::proc_info(pid as usize).is_some_and(|p| p.terminated) {
        proc::proc_reap(pid).is_ok()
    } else {
        proc::proc_discard(pid).is_ok()
    };
    let job_clean = proc::job_destroy(job).is_ok();
    let hj_clean = handle::close(hj, owner).is_ok();
    let hp_clean = handle::close(hp, owner).is_ok();
    let ok = shape_ok && proc_clean && job_clean && hj_clean && hp_clean;
    crate::log_info!(
        "thread-create-cleanup: 判据={} 计数={} 进程回收={} Job={} 句柄={}/{}",
        ok, shape_ok, proc_clean, job_clean, hj_clean, hp_clean
    );
    ok
}
#[cfg(feature = "fault-thread-grant-fail")]
ktest!(KT_THREAD_CREATE_CLEANUP, t_thread_create_cleanup);

#[cfg(feature = "handles")]
fn t_proc_kill_batch() -> bool {
    const THREADS: usize = 65;
    if sched::current_identity().is_none() {
        sched::init_boot_task();
    }
    let Some(owner) = sched::current_identity() else { return false };
    let Some((hj, hp, pid, job)) = make_job_proc(owner) else { return false };
    let mut gids = [usize::MAX; THREADS];
    let setup_ok = (|| {
        for i in 0..THREADS {
            if proc::proc_attach_thread(pid).is_err() {
                return None;
            }
            let g = sched::spawn(kill_worker).ok()?;
            let id = sched::id_of(g);
            if !sched::set_proc_id(g, pid) {
                return None;
            }
            let token = crate::sync::WaitToken { queue: 15, seq: (i as u64) << 32 | u64::from(id) };
            if !sched::block_task(g, token) {
                return None;
            }
            gids[i] = g;
        }
        Some(())
    })().is_some();
    let before = proc::proc_info(pid as usize).map_or(0, |p| p.threads);
    let killed = sched::kill_process_threads(pid);
    let after = proc::proc_info(pid as usize).map_or(0, |p| p.threads);
    let all_free = gids.iter().all(|&g| g != usize::MAX && sched::state_of(g) == sched::TaskState::Free);
    for &g in &gids {
        if g != usize::MAX && sched::state_of(g) != sched::TaskState::Free {
            let _ = sched::terminate_task(g);
        }
    }
    let _ = crate::ktests::common::drain_reap();
    let proc_clean = if proc::proc_info(pid as usize).is_some_and(|p| p.terminated) {
        proc::proc_reap(pid).is_ok()
    } else {
        proc::proc_discard(pid).is_ok()
    };
    let job_clean = proc::job_destroy(job).is_ok();
    let hj_clean = handle::close(hj, owner).is_ok();
    let hp_clean = handle::close(hp, owner).is_ok();
    let ok = setup_ok && before == THREADS as u16 && killed == THREADS && after == 0
        && all_free && proc_clean && job_clean && hj_clean && hp_clean;
    crate::log_info!(
        "prockill-batch: 判据={} 建={} 线程={}->{} 杀={} 全Free={} 清理={}/{}/{}/{}",
        ok, setup_ok, before, after, killed, all_free, proc_clean, job_clean, hj_clean, hp_clean
    );
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_PROC_KILL_BATCH, t_proc_kill_batch);

#[cfg(feature = "handles")]
fn t_discard_asmaps() -> bool {
    if sched::current_identity().is_none() {
        sched::init_boot_task();
    }
    let Some(owner) = sched::current_identity() else { return false };
    let Some((hj, hp, pid, job)) = make_job_proc(owner) else { return false };
    let pgen = proc::proc_gen(pid).unwrap_or(0);
    let Some((aslot, _)) = proc::proc_aspace(pid, pgen) else { return false };
    let id = match crate::vmo::vmo_create(1) {
        Ok(v) => v,
        Err(_) => return false,
    };
    // 经 14 号实际记账。直接 vmo_map_slot 不扣额度，饱和减会掩盖漏退。
    let va = crate::mm::VirtAddr(crate::mm::USER_VA_BASE);
    let me = sched::current_id();
    let before = sched::owned_of(me);
    let pushed = match handle::grant_vmo(owner, id, handle::RIGHT_MAP) {
        Ok(h) => {
            let mut f = frame0();
            f.r10 = va.0;
            let rc = crate::ktests::common::call(&mut f, user::SYS_ASPACE_MAP, h.0, 1, hp.0);
            handle::close(h, owner).is_ok() && rc == va.0
        }
        Err(_) => false,
    };
    let during = sched::owned_of(me);
    let charged = proc::job_used_pages(job);
    let removed = sched::discard_asmaps(me, aslot);
    let after = sched::owned_of(me);
    let remaining = proc::job_used_pages(job);
    let leaf_gone = crate::mm::aspace_leaf_slot(aslot, va).is_none();
    let _ = crate::vmo::vmo_unref(id);
    let proc_clean = proc::proc_discard(pid).is_ok();
    let job_clean = proc::job_destroy(job).is_ok();
    let hj_clean = handle::close(hj, owner).is_ok();
    let hp_clean = handle::close(hp, owner).is_ok();
    let ok = pushed && during == before + 1 && removed == 1 && after == before
        && charged == Some(1) && remaining == Some(0)
        && leaf_gone && proc_clean && job_clean && hj_clean && hp_clean;
    crate::log_info!("discard-asmaps: Job 页数 {:?}→{:?}", charged, remaining);
    crate::log_info!(
        "discard-asmaps: 判据={} 入袋={} 条数{}->{}->{} 摘={} 叶清={} 清理={}/{}/{}/{}",
        ok, pushed, before, during, after, removed, leaf_gone, proc_clean, job_clean, hj_clean, hp_clean
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_DISCARD_ASMAPS, t_discard_asmaps);

ktest!(KT_PROC_KILL, t_proc_kill);
