//! **ADR-393**：用户态 SSE 上下文的端到端判据（WP-6 §9.2 的前提）。
//!
//! ## 它补的是 ADR-373 的缺口
//!
//! ADR-373 的 F1–F5 证的是「**内核自己**存/恢一个 XSAVE 区」（同一任务内 save→restore）。
//! 它**没有证**「两个用户任务各自用 SSE 时不互相踩」—— 那才是 §9.2 那句话：
//!
//! > 用户态代码允许允许用向量指令，只是需要第 4 章的保存恢复机制配合。
//!
//! ## 怎么证
//!
//! 起**两个** `sseprobe` 实例，各带一个**不同的魔数**。每个实例：
//! ① 往 `xmm0` 写自己的魔数 → ② 自旋（**会被时钟抢占**）→ ③ 读回比对。
//!
//! 若 FPU 上下文没保存，后跑的那个会把前一个的 `xmm0` 踩掉 ⇒ 读回的魔数不对 ⇒ 红。
//!
//! ## V1 单独不咬人（必须写明）
//!
//! 只跑**一个**实例时，没有干扰源 —— **不保存也读得回**。
//! 所以 V1 只是「链路通」的证据，**V2（两个并发）才是判据**。

use crate::ktest;
use crate::ktests::common::{SSEPROBE_ELF, SSEPROBE_ELF_B};

/// `sseprobe` 的槽偏移（与 `user/sseprobe/src/main.rs` 的 `OFF_*` 一一对应）。
const OFF_ARG: u64 = 8;
const OFF_AFTER: u64 = 24;
const OFF_OK: u64 = 32;
const OFF_SPINS: u64 = 40;
const OFF_MID: u64 = 48;
const OFF_DONE: u64 = 56;

/// 起一个 `sseprobe`，传 `arg` 作魔数，等它跑完。
///
/// 返回 `(data_va, 是否等到 done)`。
fn run_one(arg: u64) -> Option<(u64, usize)> {
    let loaded = match crate::sched::user::load(SSEPROBE_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!("sseprobe: 装载失败 —— {}", crate::sched::user::describe_load(e));
            return None;
        }
    };
    let data_va = loaded.data_va;
    // 第 3 参 = arg（内核经 `frame[10]` 传给用户入口）。
    let t = match crate::sched::spawn_user(loaded.entry, loaded.stack_top, arg, loaded.owned) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("sseprobe: spawn_user 失败 {:?}", e);
            return None;
        }
    };
    let _ = crate::apic::with_interrupts(|| {
        crate::sched::wait_for_task(t, crate::clock::window_cycles(96))
    });
    Some((data_va, t))
}

/// 读一格的包装：**读失败与值不对分开**（硬约束 6）。
fn slot(base: u64, off: u64, name: &str) -> Option<u64> {
    match crate::user::read_at(base + off) {
        Some(v) => Some(v),
        None => {
            crate::log_fatal!("sseprobe: 槽 {} 读不到（base={:#x}）", name, base);
            None
        }
    }
}

/// **ADR-748**：用例自足——V2 的前提是「探针自旋会被时钟抢占」，但本链进入本用例时
/// CPU0 的 timer 是停的（`tick 168→168`）。历史通过靠继承的 timer 状态；特性组合一换
/// 顺序，`wait_for_task` 的超时唤醒只买到**一次**轮转决策（被 A→B 花掉），没有下一次
/// tick 把 boot 任务轮回来 ⇒ 12 个 HANG 行。这里自己起 timer，退出时按进入状态恢复。
fn t_user_sse() -> bool {
    let timer_was_running = crate::arch::x86_64::apic::timer_running();
    if !timer_was_running {
        if crate::clock::current().is_none() {
            crate::calibrate_clock_once();
        }
        if let Err(e) = crate::arch::x86_64::apic::timer_start() {
            crate::log_fatal!("user-sse: timer_start 失败 {:?} —— 判据前提（时钟抢占）不成立", e);
            return false;
        }
    }
    let ok = t_user_sse_body();
    if !timer_was_running {
        crate::arch::x86_64::apic::timer_stop().ok();
    }
    ok
}

fn t_user_sse_body() -> bool {
    // ---- 先确认 FPU 可用（否则这条判据没有意义）
    if !crate::arch::x86_64::fpu::available() {
        crate::log_fatal!("sseprobe: FPU 不可用，判据不成立（不是 sseprobe 的错）");
        return false;
    }

    // ---- V1：单实例（只证链路通，**不咬人**）
    let m1: u64 = 0x1111_2222_3333_4444;
    let Some((base1, t1)) = run_one(m1) else { return false };
    let Some(done1) = slot(base1, OFF_DONE, "done1") else { return false };
    let Some(_mid1) = slot(base1, OFF_MID, "mid1") else { return false };
    let Some(ok1) = slot(base1, OFF_OK, "ok1") else { return false };
    let Some(after1) = slot(base1, OFF_AFTER, "after1") else { return false };
    let Some(spins1) = slot(base1, OFF_SPINS, "spins1") else { return false };
    let Some(arg1) = slot(base1, OFF_ARG, "arg1") else { return false };
    let v1 = done1 == 1 && ok1 == 1 && after1 == m1 && arg1 == m1 && spins1 > 0;
    // **必须收尾**：`spawn_user` 起的任务不会自己消失。
    //
    // 实测（run-22132）：不收尾会让用例收尾不变量报
    // 「t_user_sse 之后 cpu0 仍有 1 个未登记的可运行任务」——
    // 那不是被测代码的错，是**用例自己留了垃圾**。
    // 这与 AGENTS 那条「用例必须自足」是同一条：也不能假设别人替你收尾。
    {
        let _ = crate::sched::terminate_task(t1);
        crate::sched::yield_now();
        let _ = crate::ktests::common::drain_reap();
    }

    // ---- V2：**两个实例并发，魔数不同**（这才是判据）
    //
    // 注意：`run_one` 是串行等待的（等第一个跑完再起第二个）。
    // 那样**测不到并发** —— 两个任务不会同时在跑。
    //
    // 所以这里改成：**同时起两个，再一起等**。
    let ma: u64 = 0xAAAA_0000_1111_2222;
    let mb: u64 = 0xBBBB_0000_3333_4444;
    // **ADR-736**：V1 未回收时 V2 的 load 可能卡在 VMM 锁 —— 前后各打一行。
    crate::log_info!("user-sse: V2 load 前 t1 state={:?} owned={}",
        crate::sched::state_of(t1), crate::sched::owned_of(t1));
    let la = match crate::sched::user::load(SSEPROBE_ELF) {
        Ok(l) => l,
        Err(_) => return false,
    };
    crate::log_info!("user-sse: V2 load 后 ok（没卡在 VMM 锁）");
    let ba = la.data_va;
    crate::log_info!("user-sse: V2 spawn A 前");
    let ta = match crate::sched::spawn_user(la.entry, la.stack_top, ma, la.owned) {
        Ok(t) => t,
        Err(_) => return false,
    };
    crate::log_info!("user-sse: V2 spawn A 后");
    crate::log_info!("user-sse: V2 load B 前");
    let lb = match crate::sched::user::load(SSEPROBE_ELF_B) {
        Ok(l) => l,
        Err(_) => {
            crate::log_info!("user-sse: V2 load B Err，进清理");
            crate::log_fatal!("sseprobe: 第二个实例装载失败（VA 冲突？）");
            return false;
        }
    };
    let bb = lb.data_va;
    crate::log_info!("user-sse: V2 spawn B 前（load B 已返回）");
    let tb = match crate::sched::spawn_user(lb.entry, lb.stack_top, mb, lb.owned) {
        Ok(t) => t,
        Err(_) => {
            crate::log_fatal!("sseprobe: 第二个实例 spawn 失败");
            return false;
        }
    };
    crate::log_info!("user-sse: V2 spawn B 后");
    // ADR-747：等待段 t0..t6。TSC 两次读数可判「锁 vs TSC 不走」。
    crate::log_info!("wait: t0={} 进等待段 timer={} ticks={}/{}/{}/{}",
        crate::tsc::now(), crate::arch::x86_64::apic::timer_running(),
        crate::sched::ticks_of(0), crate::sched::ticks_of(1),
        crate::sched::ticks_of(2), crate::sched::ticks_of(3));
    // 两个一起等：给足窗口让它们真的交替。
    let _ = crate::apic::with_interrupts(|| {
        crate::log_info!("wait: t1={} A 等前 ticks={}/{}/{}/{}", crate::tsc::now(),
            crate::sched::ticks_of(0), crate::sched::ticks_of(1),
            crate::sched::ticks_of(2), crate::sched::ticks_of(3));
        crate::sched::wait_for_task(ta, crate::clock::window_cycles(128))
    });
    crate::log_info!("wait: t2={} A 等后", crate::tsc::now());
    let _ = crate::apic::with_interrupts(|| {
        crate::log_info!("wait: t3={} B 等前", crate::tsc::now());
        crate::sched::wait_for_task(tb, crate::clock::window_cycles(128))
    });
    crate::log_info!("wait: t4={} B 等后", crate::tsc::now());

    crate::log_info!("wait: t5={} read 前", crate::tsc::now());
    let Some(done_a) = slot(ba, OFF_DONE, "doneA") else { return false };
    crate::log_info!("wait: t6={} read 后", crate::tsc::now());
    let Some(ok_a) = slot(ba, OFF_OK, "okA") else { return false };
    let Some(after_a) = slot(ba, OFF_AFTER, "afterA") else { return false };
    let Some(spins_a) = slot(ba, OFF_SPINS, "spinsA") else { return false };
    let Some(done_b) = slot(bb, OFF_DONE, "doneB") else { return false };
    let Some(ok_b) = slot(bb, OFF_OK, "okB") else { return false };
    let Some(after_b) = slot(bb, OFF_AFTER, "afterB") else { return false };
    let Some(spins_b) = slot(bb, OFF_SPINS, "spinsB") else { return false };

    // **V2 判据**：两个实例各自读回**自己的**魔数。
    //
    // 若 FPU 没保存：A 写完 ma → B 抢占 → B 写 mb → A 回来读 ⇒ 读到 mb ⇒ `after_a != ma`。
    let v2 = done_a == 1
        && done_b == 1
        && ok_a == 1
        && ok_b == 1
        && after_a == ma
        && after_b == mb
        && spins_a > 0
        && spins_b > 0;

    // V2 的两个任务也要收尾（同上）。
    {
        let _ = crate::sched::terminate_task(ta);
        let _ = crate::sched::terminate_task(tb);
        crate::sched::yield_now();
        let _ = crate::ktests::common::drain_reap();
    }

    let ok = v1 && v2;
    crate::log_info!(
        "user-sse: V1 单实例={}(ok={} after={:#x} spins={}) V2 双实例={}(A ok={} after={:#x} | B ok={} after={:#x}) ⇒ {}",
        v1, ok1, after1, spins1, v2, ok_a, after_a, ok_b, after_b, ok
    );
    if !ok {
        crate::log_fatal!("user-sse: 判据不成立（V1/V2 之一失败）");
    }
    ok
}
ktest!(KT_USER_SSE, t_user_sse);
