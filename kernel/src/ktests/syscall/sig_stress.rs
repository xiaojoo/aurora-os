//! ADR-880 C12：SMP 4 核并发信号压力（raise / 102 mask / altstack deliver / SIGCHLD / 103 对账）。

use crate::ktest;
use crate::ktests::common::{drain_reap_for, SIGPROBE_ELF};
use crate::sched::{proc, signal};
use crate::{apic, mm, sched, tsc, user};

const ST_MAGIC: u64 = 0x5354_434E_5445_5201;
const NW: usize = 8;

fn map_page() -> Option<(u64, mm::Mapping)> {
    let va = mm::alloc_user_va_range(1)?;
    let frames = mm::phys_alloc(0, mm::MOD_TEST).ok()?;
    let flags = mm::PageFlags::new(true, false, true).ok()?;
    match mm::map(va, frames, flags) {
        Ok(m) => Some((va.0, m)),
        Err(_) => None,
    }
}

fn t_sig_stress_smp_concurrent() -> bool {
    sched::init_boot_task();
    sched::start_workers();
    if crate::clock::current().is_none() {
        crate::calibrate_clock_once();
    }
    let timer_was = apic::timer_running();
    if !timer_was {
        let _ = apic::timer_start();
    }
    let me = sched::current_id();
    let saved_mask = signal::mask_of(me);
    let rt0 = user::rt_sigreturn_calls();
    let v20 = user::sigreturn_calls();

    let mut ok = true;
    let job = match proc::job_create(None, 24, 256) {
        Ok(j) => j,
        Err(_) => return false,
    };
    let loaded = match user::load(SIGPROBE_ELF) {
        Ok(l) => l,
        Err(_) => {
            let _ = proc::job_destroy(job);
            if !timer_was { apic::timer_stop().ok(); }
            return false;
        }
    };

    // 定位带魔数的 ST 统计块（全部 worker 共享同一 AS）
    let mut st_addr = None;
    let mut k = 0usize;
    while k < 64 * 512 {
        let va = loaded.data_va + (k as u64) * 8;
        if user::read_at(va) == Some(ST_MAGIC) {
            st_addr = Some(va);
            break;
        }
        k += 1;
    }
    let Some(sta) = st_addr else {
        let _ = proc::job_destroy(job);
        if !timer_was { apic::timer_stop().ok(); }
        return false;
    };
    let rd = |off_words: u64| -> u64 { user::read_at(sta + off_words * 8).unwrap_or(0) };


    let mut maps: [Option<(u64, mm::Mapping)>; NW] = core::array::from_fn(|_| None);
    let mut wts = [0usize; NW];
    let mut wps = [0u16; NW];
    let mut spawned = 0usize;
    for i in 0..NW {
        let Some((sv, m)) = map_page() else { break; };
        maps[i] = Some((sv, m));
        let stack_top = sv + 4096 - 32;
        let Ok(wp) = proc::proc_create(job) else { break; };
        let Ok(wt) = sched::spawn_user_held(loaded.entry, stack_top, 300 + i as u64, sched::OwnedSet::new()) else {
            let _ = proc::proc_discard(wp);
            break;
        };
        if matches!(proc::proc_attach_thread(wp), Ok(())) && sched::set_proc_id(wt, wp) && sched::release_task(wt) {
            wts[i] = wt;
            wps[i] = wp;
            spawned += 1;
        } else {
            let _ = sched::terminate_task(wt);
            let _ = drain_reap_for(wt);
            let _ = proc::proc_discard(wp);
            break;
        }
    }
    ok &= spawned == NW;

    // 先等全部 worker 完成 altstack + 10/17 handler 注册（消除启动竞态默认 Terminate）
    apic::with_interrupts(|| {
        let r0 = tsc::now();
        while rd(5) != spawned as u64 && tsc::now().wrapping_sub(r0) < 20_000_000_000 {
            tsc::spin(20_000);
        }
        let _ = sched::wait_for_boot_task(50_000_000);
    });
    crate::log_info!("sig-stress: ready={} spawned={}", rd(5), spawned);
    ok &= rd(5) == spawned as u64;

    // 并发风暴：主循环持续对 8 个 worker raise 10；间歇拉起 mode 20 子进程（真实 exit(7) -> SIGCHLD）
    let mut children_done = 0usize;
    let mut pending_child: Option<(u16, usize, u64)> = None; // (child_proc, child_task, stack_map_guard_raw? no—栈复用 cstk_top)
    let mut child_guard: Option<mm::Mapping> = None;
    let t0 = tsc::now();
    let mut iter = 0u64;
    apic::with_interrupts(|| {
        while tsc::now().wrapping_sub(t0) < 120_000_000_000 {
            let mut alive = 0usize;
            for i in 0..spawned {
                if !matches!(sched::state_of(wts[i]), sched::TaskState::Done | sched::TaskState::Free) {
                    alive += 1;
                    let _ = signal::raise(wts[i], 10);
                }
            }
            if alive == 0 {
                break;
            }
            // 回收已完成的子进程
            if let Some((cp, ct, _)) = pending_child {
                if matches!(sched::state_of(ct), sched::TaskState::Done | sched::TaskState::Free) {
                    if drain_reap_for(ct) && proc::proc_reap(cp).is_ok() {
                        children_done += 1;
                    } else {
                        ok = false;
                    }
                    drop(child_guard.take());
                    pending_child = None;
                }
            }
            // 新起一个短生子进程（父进程槽精确等于第 i%spawned 个 worker 的 proc）
            if pending_child.is_none() && children_done + 1 < 64 && spawned > 0 {
                let pi = (children_done % spawned) as usize;
                if !matches!(sched::state_of(wts[pi]), sched::TaskState::Done | sched::TaskState::Free) {
                    if let (Some((cv, cm)), Ok(cp)) = (map_page(), proc::proc_create_with_parent(job, wps[pi])) {
                        if let Ok(ct) = sched::spawn_user_held(loaded.entry, cv + 4096 - 32, 20, sched::OwnedSet::new()) {
                            if matches!(proc::proc_attach_thread(cp), Ok(())) && sched::set_proc_id(ct, cp) && sched::release_task(ct) {
                                pending_child = Some((cp, ct, cv));
                                child_guard = Some(cm);
                            } else {
                                let _ = sched::terminate_task(ct);
                                let _ = drain_reap_for(ct);
                                let _ = proc::proc_discard(cp);
                                drop(cm);
                            }
                        } else {
                            let _ = proc::proc_discard(cp);
                            drop(cm);
                        }
                    }
                }
            }
            iter += 1;
            tsc::spin(5_000);
        }
        let _ = sched::wait_for_boot_task(200_000_000);
    });
    // 等全部 worker 自然退出并核对退出码
    for i in 0..spawned {
        let mut n = 0u64;
        while !matches!(sched::state_of(wts[i]), sched::TaskState::Done | sched::TaskState::Free) && n < 4_000_000 {
            let _ = signal::raise(wts[i], 10);
            tsc::spin(20_000);
            n += 1;
        }
    }

    let mut all_done_zero = spawned == NW;
    for i in 0..spawned {
        if !matches!(sched::state_of(wts[i]), sched::TaskState::Done | sched::TaskState::Free) {
            all_done_zero = false;
        }
    }
    let done_mask = rd(6);
    all_done_zero &= done_mask == ((1u64 << NW) - 1);

    let hits = rd(1);
    let alt_ok = rd(2);
    let chld_ok = rd(3);
    let errs = rd(4);
    let rt_delta = user::rt_sigreturn_calls().wrapping_sub(rt0);
    let v2_delta = user::sigreturn_calls().wrapping_sub(v20);
    let acct_ok = rt_delta == hits.wrapping_add(chld_ok) && v2_delta == 0;
    crate::log_info!(
        "sig-stress: smp=4 workers={} hits={} alt_ok={} chld_ok={} done_mask={:#x} children_done={} iters={} err={} rt103={} v268={} ok={}",
        spawned, hits, alt_ok, chld_ok, done_mask, children_done, iter, errs, rt_delta, v2_delta,
        ok && all_done_zero && errs == 0 && hits > 0 && alt_ok == hits && chld_ok > 0 && children_done >= 4 && acct_ok
    );
    ok = ok && all_done_zero && errs == 0 && hits > 0 && alt_ok == hits && chld_ok > 0 && children_done >= 4 && acct_ok;

    for i in 0..spawned {
        let _ = drain_reap_for(wts[i]);
        let _ = proc::proc_reap(wps[i]);
        maps[i] = None;
    }
    drop(maps);
    signal::clear_task(me);
    signal::set_mask(me, saved_mask);
    if !timer_was {
        apic::timer_stop().ok();
    }
    let _ = proc::job_destroy(job);
    ok
}

ktest!(T_SIG_STRESS_SMP_CONCURRENT, t_sig_stress_smp_concurrent);
