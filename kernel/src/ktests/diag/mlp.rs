//! **ADR-406/407**：WP-6 L0 + L1 —— 量化 MLP 推理的数值一致性与并发稳定性。
//!
//! ## L0（ADR-406）：单线程数值一致性
//!
//! | # | 判据 |
//! |---|---|
//! | M1 | 输入 1 的输出逐元素等于宿主参考值 |
//! | M2 | 输入 2 的输出逐元素等于宿主参考值（**第二台仪器**）|
//!
//! ## L1（ADR-407）：并发推理与单线程结果相同
//!
//! | # | 判据 |
//! |---|---|
//! | N1 | 两实例都跑完（`done=1`）|
//! | N2 | 实例 A（arg=1）输出 == `REF_OUT1` |
//! | N3 | 实例 B（arg=2）输出 == `REF_OUT2` |
//! | **N4** | **两实例各跑 3 轮，每轮都等于同一参考值** |
//!
//! **N4 是 L1 的承重判据**：单轮正确可能是巧合（没被切换），3 轮都正确才说明「反复切换下不污染」。

use crate::ktest;
use crate::ktests::common::{MLPROBE_ELF, MLPROBE_ELF_B};

/// **用例自足（T0.1 顺序暴露）**：保证 APIC 定时器在本用例之前已经跑起来。
///
/// 为什么 mlp 需要它：本用例要 `spawn` 两个用户任务并把 CPU 让出去，而**换人靠 tick/让位**。
/// ktest 表顺序由链接器决定，`fault-handle-proc-count` 档里本用例排第 5 条、
/// 排在 `t_timer`/`t_watchdog` 之前（`run-25046` 实测前一条用例的 `reap` 窗口 `tick 0→0`）：
/// 没有 tick，两个探针一次都不会被调度（`runs=0`、槽全 0），mlp 必红，
/// 紧接着的 `t_watchdog` 还会停住 120s。与 `t_watchdog` 同一条写法：
/// 已经跑着就一个字都不动，只在"没跑"时补上。
fn ensure_timer_running() {
    use crate::arch::x86_64::apic;
    if apic::timer_running() {
        return;
    }
    let Some(s) = crate::bus::acpi::summary() else { return };
    let Some(m) = s.madt else { return };
    if apic::get_or_init(&m).is_err() {
        crate::log_fatal!("mlp: APIC 起不来（定时器补不上，用户任务不会被调度）");
        return;
    }
    apic::timer_start().ok();
}

/// 槽偏移（与 `user/mlprobe/src/main.rs` 的 `OFF_*` 一一对应）。
const OFF_OUT: u64 = 8;
const OFF_DET: u64 = 40;
const OFF_ROUNDS: u64 = 56;
const OFF_DONE: u64 = 64;

/// **宿主侧参考值**（Python 独立重算）。
const REF_OUT1: [i32; 4] = [-239, -154, 139, 15];
const REF_OUT2: [i32; 4] = [-386, -265, 175, -300];

fn unpack(lo: u64, hi: u64) -> [i32; 4] {
    [
        lo as u32 as i32,
        (lo >> 32) as u32 as i32,
        hi as u32 as i32,
        (hi >> 32) as u32 as i32,
    ]
}

/// **ADR-754 收场**：先放保持位，再终止/等回收。
///
/// 两步都要：探针 `SYS_EXIT` 之后槽已经是 `Free`，此时 `terminate_task` 直接返回 false
/// （"没东西可终止"），**只有 `release_task` 能把保持位放掉**；反过来，探针若还活着
/// （fault 档没被调度），`terminate_task` 负责把它从队列里收干净。两步都做，收场才既
/// 不把槽钉死在 `Free + held`，也不留一个可运行任务拖死下一条用例。
fn retire(t: usize) {
    let _ = crate::sched::release_task(t);
    let _ = crate::sched::terminate_task(t);
}

/// 跑一个实例，返回 `(data_va, task)`。
fn spawn_one(elf: &[u8], arg: u64) -> Option<(u64, usize)> {
    let loaded = match crate::sched::user::load(elf) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!("mlprobe: 装载失败 —— {}", crate::sched::user::describe_load(e));
            return None;
        }
    };
    let base = loaded.data_va;
    // **ADR-754**：发布即保持。用户程序写完全部槽就正常 `exit`，**不再自旋等放行**
    // （ADR-751 那条路在 fault 档把任务留成 120s HANG）。保持位在 spawn 的同一次
    // 持锁里置上，SMP 上也不存在"先跑完再补保持"的抢跑窗口。
    let t = match crate::sched::spawn_user_held(loaded.entry, loaded.stack_top, arg, loaded.owned) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("mlprobe: spawn_user 失败 {:?}", e);
            return None;
        }
    };
    Some((base, t))
}

fn t_l0_l1_mlp() -> bool {
    // ---- L1：两份容器**同时在世**，各带不同 arg
    // 先补"能换人"的前提（见 `ensure_timer_running` 的注释）：本用例可能排在时钟用例之前。
    ensure_timer_running();
    crate::log_info!(
        "mlp: 准备 spawn A（timer={} tick={}）",
        crate::arch::x86_64::apic::timer_running(),
        crate::arch::x86_64::apic::ticks()
    );
    let Some((base_a, ta)) = spawn_one(MLPROBE_ELF, 1) else { return false };
    crate::log_info!("mlp: A spawned base={:#x} t={} held={}", base_a, ta, crate::sched::held_of(ta));
    let Some((base_b, tb)) = spawn_one(MLPROBE_ELF_B, 2) else {
        retire(ta);
        let _ = crate::ktests::common::drain_reap_for(ta);
        return false;
    };
    crate::log_info!("mlp: B spawned base={:#x} t={}", base_b, tb);
    // **2026-12-12**：把「谁把 A 标成 Free」钉下来。
    //
    // 已经夹到一句调用：两行快照之间只有 `wait_for_task(tb, …)`，而失败跑里 A 从
    // `Runnable/runs=0/mapped=true` 变成 `Free/runs=0/mapped=false`。
    // `reap` 只回收 `st ∈ {Free,Done}` 的槽 ⇒ **先有人把它标 Free，页才被撤**。
    //
    // 这里打的是**任务 id**（`NEXT_ID` 单调发号，回绕前不会撞上新住户），不是槽号 ——
    // 槽号会被复用，而 id 不会。有了它，下一次红就能回答「A 的槽是被回收了还是被复用了」。
    //
    // 三条都可能：① `terminate_task` 被别人调到；② `kill_current`（它自己故障退出）；
    // ③ 槽被下一次 `spawn_user` 复用（那会换一个新 id）。
    crate::log_info!(
        "mlp: A 身份 t={} id={} state={:?} runs={}",
        ta,
        crate::sched::id_of(ta),
        crate::sched::state_of(ta),
        crate::sched::runs_of(ta)
    );
    // **2026-12-12**：加两个**关键点**的状态快照 —— 失败现场已经证明 `runs_a=0`（A 一次都没被调度过），
    // 但不知道它是在**哪一段**变成 0 的。这两行把区间切成三段：
    //
    //   spawn A 之后 → spawn B 之后 → 等 B 之后 → 等 A 之后
    //
    // 若第一行 `runs=0 state=Runnable`、第二行仍是 `Runnable`、第三行变 `Free` ⇒ **等 B 的那一段里被回收**；
    // 若第一行就已经 `Free` ⇒ **spawn B 的那一次把它踩掉了**（两次 `load` 抢同一段 VA 的经典形状）。
    //
    // 只打状态与换入次数（两个 u64），不加任何新仪器 —— 这两条路径本来就要打日志。
    crate::log_info!(
        "mlp: A 就位 base={:#x} t={} id={} state={:?} runs={} mapped={}",
        base_a,
        ta,
        crate::sched::id_of(ta),
        crate::sched::state_of(ta),
        crate::sched::runs_of(ta),
        crate::mm::is_mapped(base_a)
    );
    // **只等 B**（它后 spawn），再轮询 A 的 done 槽。
    //
    // 第一版两个都 `wait_for_task`，实测 HANG（run-22193）：
    // 两个都已 spawn，卡在第一个 wait 上。
    // 等 B 就足够了 —— A 先 spawn，B 跑完时 A 必定已跑完或近跑完；
    // 再用 done 槽确认 A 也完成了（判据 N1 就是这个）。
    let _ = crate::apic::with_interrupts(|| {
        crate::sched::wait_for_task(tb, crate::clock::window_cycles(256))
    });
    crate::log_info!("mlp: B 等完了");
    crate::log_info!(
        "mlp: 等 B 之后 A state={:?} runs={} mapped={}",
        crate::sched::state_of(ta),
        crate::sched::runs_of(ta),
        crate::mm::is_mapped(base_a)
    );
    // 再给 A 一个小窗口（它可能还在收尾）
    let _ = crate::apic::with_interrupts(|| {
        crate::sched::wait_for_task(ta, crate::clock::window_cycles(64))
    });

    crate::log_info!("mlp: 两个都等完了");
    // **ADR-754**：这是一个**确定的抢占点**，专门用来让负样本非偶然地红。
    //
    // 正常档：两格都持着保持位，`reap` 会扫到它们并跳过（`reapHeld` 记账），页还在。
    // 负样本档（`fault-handshake-no-hold`）：保持位从来没置上 ⇒ 这两格 `Done` + 有袋，
    // `reap` 在这一次 yield 里就把页撤了 ⇒ 下面的读槽必失败。
    //
    // 没有这一步的话，"负样本红不红"取决于 tick 恰好落在哪，那又是一次靠概率的取证。
    crate::sched::yield_now();
    // **2026-12-12**：这一行是读槽之前的最后一次快照。
    //
    // **为什么要加**：`reap` 收槽时会把 `runs` 清零（`s.tasks[slot].runs = 0`），
    // 所以后面读到的 `runs=0` 有**两种**含义：「从没跑过」与「跑过但被清了」。
    // 要区分就必须在**收之前**采样——上面 `等 B 之后` 那一行就是那个采样。
    crate::log_info!(
        "mlp: 读槽前 A state={:?} runs={} mapped={} done_gi={} held_a={} held_b={} reapHeld={}",
        crate::sched::state_of(ta),
        crate::sched::runs_of(ta),
        crate::mm::is_mapped(base_a),
        crate::sched::id_of(ta),
        crate::sched::held_of(ta),
        crate::sched::held_of(tb),
        crate::sched::reap_held_skipped()
    );
    let slot = |base: u64, off: u64| crate::user::read_at(base + off);
    let (Some(a_lo), Some(a_hi), Some(a_det), Some(a_r), Some(a_done)) = (
        slot(base_a, OFF_OUT),
        slot(base_a, OFF_OUT + 8),
        slot(base_a, OFF_DET),
        slot(base_a, OFF_ROUNDS),
        slot(base_a, OFF_DONE),
    ) else {
        // **2026-12-12**：这一格在整链里间歇红（a5 里 6 行不符合都指向它）。
        //
        // 光说「读不到」不够：`read_at` 读不到有**两种**成因，处置方向相反 ——
        //   ① 页还在，但那一刻不在这个 AS 里（`current_effective_flags` 走 CR3）；
        //   ② 页已经被回收（任务 `Free` 之后 `reap` 撤了它名下的页）。
        // 所以把三个已经算得出来的数一起打：任务状态、被换上来过几次、那一页还在不在。
        // （与 ADR-305 的 `PxCI=0`、ADR-310 的 `end_bus`、`do_run` 的 `kernel_rc_used` 同形。）
        crate::log_fatal!(
            "mlprobe: A 槽读不到（base={:#x}）state_a={:?} runs_a={} mapped_a={} state_b={:?} reapNeverRan={} reapNoBag={} termNeverRan={} termLastId={}",
            base_a,
            crate::sched::state_of(ta),
            crate::sched::runs_of(ta),
            crate::mm::is_mapped(base_a),
            crate::sched::state_of(tb),
            crate::sched::reap_retired_never_ran(),
            crate::sched::reap_skipped_no_bag(),
            crate::sched::term_never_ran().0,
            crate::sched::term_never_ran().1
        );
        // ADR-754 收场：`retire` 先放保持位再终止（见 `retire` 的注释）。
        retire(ta);
        retire(tb);
        let _ = crate::ktests::common::drain_reap_for(ta);
        let _ = crate::ktests::common::drain_reap_for(tb);
        return false;
    };
    let (Some(b_lo), Some(b_hi), Some(b_det), Some(b_r), Some(b_done)) = (
        slot(base_b, OFF_OUT),
        slot(base_b, OFF_OUT + 8),
        slot(base_b, OFF_DET),
        slot(base_b, OFF_ROUNDS),
        slot(base_b, OFF_DONE),
    ) else {
        crate::log_fatal!("mlprobe: B 槽读不到（base={:#x}）", base_b);
        // ADR-754 收场：`retire` 先放保持位再终止（见 `retire` 的注释）。
        retire(ta);
        retire(tb);
        let _ = crate::ktests::common::drain_reap_for(ta);
        let _ = crate::ktests::common::drain_reap_for(tb);
        return false;
    };
    // **ADR-754**：读槽之前**不需要放行**——保持位挡的是 `reap`，不是用户程序；
    // 用户程序早在 `done.store(1)` 之后就走 `SYS_EXIT` 退出了。
    // **ADR-751 的两行 `write_at(...,2)` 已删除**：那是给 400M 自旋发的放行信号，
    // 自旋本身已从用户程序里删掉，再写 2 只会让 `N1（done==1）` 读不到。
    // 收尾在读槽之后
    retire(ta);
    retire(tb);
    let _ = crate::ktests::common::drain_reap_for(ta);
    let _ = crate::ktests::common::drain_reap_for(tb);

    let got_a = unpack(a_lo, a_hi);
    let got_b = unpack(b_lo, b_hi);

    // N1：两实例都跑完
    let n1 = a_done == 1 && b_done == 1;
    // N2/N3：各自等于宿主参考值
    let n2 = got_a == REF_OUT1;
    let n3 = got_b == REF_OUT2;
    // N4：两实例各跑 3 轮，每轮相同
    let n4 = a_det == 1 && b_det == 1 && a_r == 3 && b_r == 3;
    // **ADR-732**：判据之后必须把两个实例收干净 —— 失败时它们可能仍 Runnable，
    // 留下可运行任务会把下一条用例（t_lazy_as_owner 等空闲）拖死（实测 HANG 链）。
    retire(ta);
    retire(tb);
    // **ADR-732 更正**：收尾必须做，但**不进判据**——`drain_reap_for` 有 1 秒上限，
    // 并进 ok 会让「收不干净」变成「mlp 判据失败」（整链实测 5→9 跑红，那是量具自己的账）。
    let drained = crate::ktests::common::drain_reap_for(ta)
        && crate::ktests::common::drain_reap_for(tb);
    crate::log_info!("mlp-l0l1: 收尾 drained={}", drained);
    let ok = n1 && n2 && n3 && n4;
    crate::log_info!(
        "mlp-l0l1: N1 都跑完={} | N2 A={:?} 期望{:?} ⇒ {} | N3 B={:?} 期望{:?} ⇒ {} | N4 各{} 轮稳定 A={} B={} ⇒ {}",
        n1, got_a, REF_OUT1, n2, got_b, REF_OUT2, n3, a_r, a_det, b_det, ok
    );
    if !ok {
        crate::log_fatal!("mlp-l0l1: 判据不成立（N1..N4 之一失败）");
    }
    ok
}
ktest!(KT_L0_L1_MLP, t_l0_l1_mlp);
