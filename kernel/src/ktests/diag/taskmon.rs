//! ADR-829：任务监视接口（`taskmon`）的判据。
//!
//! | # | 判据 | 负样本 |
//! |---|---|---|
//! | S1 | 快照含本 CPU 当前任务（`TF_CURRENT`）、`tasks_running >= 1`、`gidx` 升序、名称非空 | 去掉 `TF_CURRENT` 标记 ⇒ 红 |
//! | S2 | boot 槽 0 / idle 任务 `kill_task` 返回 `Protected`；当前任务按 `TF_PROTECTED` 返回 `Protected` 或 `Busy`；越界 `BadIndex`；任务数不变 | 去掉保护判据 ⇒ boot/idle 不再返回 `Protected` ⇒ 红 |
//! | S3 | 换入后当前任务的 `task_cpu_cycles` 严格增长（换出记账 + 实时差值） | 不写 `switch_tsc` ⇒ 恒 0 ⇒ 红 |
//! | S4 | 名称规则：槽 0 = `boot`，idle = `idle-<cpu>` | 名称写成常量 ⇒ 红 |
//! | S5 | ADR-837：内核任务行 `ppid == NO_PROC`，boot 行 `ppid == NO_PROC`，用户行 `ppid` 不超过 `u16::MAX` 哨兵外 | 把 ppid 填成 0 ⇒ 红 |

use crate::arch::x86_64::{apic, smp};
use crate::ktest;
use crate::taskmon::{
    self, SysSnapshot, TaskmonError, TASKMON_ROWS, TASKMON_ROW_EMPTY, TF_CURRENT, TF_PROTECTED,
};

fn taskmon_yield_partner() -> ! {
    // 配对线程：让出一次把当前上下文接回来，然后标 Done 再等回收器收栈。
    crate::sched::yield_now();
    crate::sched::finish_current();
    crate::sched::yield_now();
    loop {
        crate::tsc::spin(3_000);
    }
}

fn t_taskmon_interface() -> bool {
    // 自足：`.ktests` 顺序由链接器决定，不能假设 t_ap_released 已做过 SMP bringup；
    // S3 换出记账要求 yield_now 真正换人（IF=1 窗口内触发 RESCHED），结束恢复原定时器状态。
    let _ = smp::bringup();
    let timer_was = apic::timer_running();
    if !timer_was {
        let _ = apic::timer_start();
    }
    let mut rows = [TASKMON_ROW_EMPTY; TASKMON_ROWS];
    let mut sys = SysSnapshot {
        tsc: 0,
        uptime_ms: 0,
        cores: 0,
        mem_total_pages: 0,
        mem_free_pages: 0,
        tasks_total: 0,
        tasks_running: 0,
        tasks_runnable: 0,
        tasks_blocked: 0,
    };
    let n = taskmon::snapshot(&mut rows, &mut sys);
    let self_cpu = crate::arch::x86_64::cpu::self_slot();
    let me = crate::sched::current_of(self_cpu);
    let idle = crate::sched::idle_of(self_cpu);

    // ---- S1：快照含当前任务、计数自洽、gidx 升序
    let mut has_me = false;
    let mut ordered = true;
    let mut names_ok = true;
    let mut boot_ok = false;
    let mut idle_ok = false;
    let mut ppid_ok = true;
    let mut i = 0usize;
    while i < n {
        if rows[i].gidx as usize == me && (rows[i].flags & TF_CURRENT) != 0 {
            has_me = true;
        }
        if i > 0 && rows[i].gidx <= rows[i - 1].gidx {
            ordered = false;
        }
        if rows[i].name_len == 0 || rows[i].name_len as usize > taskmon::TASKMON_NAME {
            names_ok = false;
        }
        let nm = &rows[i].name[..rows[i].name_len as usize];
        if rows[i].gidx == 0 && nm == b"boot" && rows[i].ppid == crate::proc::NO_PROC {
            boot_ok = true;
        }
        if rows[i].kind == taskmon::TK_KERNEL && rows[i].ppid != crate::proc::NO_PROC {
            ppid_ok = false;
        }
        if rows[i].kind == taskmon::TK_USER
            && rows[i].pid != crate::proc::NO_PROC
            && rows[i].ppid == rows[i].pid
        {
            ppid_ok = false;
        }
        if rows[i].gidx as usize == idle
            && nm.starts_with(b"idle-")
            && (rows[i].flags & TF_PROTECTED) != 0
        {
            idle_ok = true;
        }
        i += 1;
    }
    let s1 = sys.tsc != 0
        && sys.cores >= 1
        && n >= 1
        && sys.tasks_running >= 1
        && sys.tasks_total as usize >= n
        && has_me
        && ordered
        && names_ok
        && boot_ok
        && idle_ok;

    // ---- S2：保护负样本（四个都必须被拒，且快照任务数不变）
    // 本 ktest 跑在 boot 任务上下文（ktests 入口就是槽 0），所以「当前任务」同时是受保护的 boot：
    // 保护优先于 Busy，此时必须返回 Protected；只有当前任务不带 TF_PROTECTED 时才期望 Busy。
    let mut me_protected = false;
    let mut k = 0usize;
    while k < n {
        if rows[k].gidx as usize == me && (rows[k].flags & TF_PROTECTED) != 0 {
            me_protected = true;
        }
        k += 1;
    }
    let want_cur = if me_protected {
        Err(TaskmonError::Protected)
    } else {
        Err(TaskmonError::Busy)
    };
    let boot_err = taskmon::kill_task(0);
    let idle_err = taskmon::kill_task(idle.min(u16::MAX as usize) as u16);
    let cur_err = taskmon::kill_task(me.min(u16::MAX as usize) as u16);
    let bad_err = taskmon::kill_task(u16::MAX);
    let s2 = boot_err == Err(TaskmonError::Protected)
        && idle_err == Err(TaskmonError::Protected)
        && cur_err == want_cur
        && bad_err == Err(TaskmonError::BadIndex);
    let mut rows2 = [TASKMON_ROW_EMPTY; TASKMON_ROWS];
    let mut sys2 = sys;
    let n2 = taskmon::snapshot(&mut rows2, &mut sys2);
    let s2_count = n2 == n && sys2.tasks_total == sys.tasks_total;

    // ---- S3：换入（yield_now 回来之后 switch_tsc 非 0）再忙等，`task_cpu_cycles` 严格增长
    // 自足：自己派生一个本核配对线程做一次真实换出/换入，不依赖别的 ktest 恰好留下可运行线程。
    let partner = crate::sched::spawn(taskmon_yield_partner).ok();
    let (c0, c1) = apic::with_interrupts(|| {
        crate::sched::yield_now();
        let c0 = crate::sched::task_cpu_cycles(me, crate::tsc::now());
        crate::tsc::spin(200_000);
        let c1 = crate::sched::task_cpu_cycles(me, crate::tsc::now());
        (c0, c1)
    });
    if partner.is_some() {
        let before_rel = crate::sched::reap_released();
        apic::with_interrupts(|| {
            let t0 = crate::tsc::now();
            while crate::tsc::now().wrapping_sub(t0) < 1_000_000_000 {
                if crate::sched::reap_released() > before_rel {
                    break;
                }
                crate::tsc::spin(20_000);
            }
        });
    }
    let s3 = c1 > c0;

    // ---- S4：名称规则已并入 S1（boot / idle-<cpu>）；这里再确认用户/内核行没有空名
    let s4 = names_ok;
    let s5 = ppid_ok && boot_ok;

    crate::log_info!(
        "taskmon: rows={} total={} running={} cores={} c0={} c1={} me_protected={} boot={:?} idle={:?} cur={:?} bad={:?}",
        n,
        sys.tasks_total,
        sys.tasks_running,
        sys.cores,
        c0,
        c1,
        me_protected,
        boot_err,
        idle_err,
        cur_err,
        bad_err
    );
    if !timer_was {
        let _ = apic::timer_stop();
    }
    s1 && s2 && s2_count && s3 && s4 && s5
}

ktest!(KT_TASKMON_INTERFACE, t_taskmon_interface);

/// ADR-839 P1：`snapshot_perf` 的纯只读契约（TSC/核数/页账本/单调性）。
fn t_taskmon_perf_snapshot() -> bool {
    // 自足：cores 来自在线核数，sbusy 来自换出累计 busy_tsc；不依赖前面别的 ktest 先 bringup/切换。
    let _ = smp::bringup();
    let timer_was = apic::timer_running();
    if !timer_was {
        let _ = apic::timer_start();
    }
    apic::with_interrupts(|| {
        crate::sched::yield_now();
        crate::tsc::spin(100_000);
    });
    let ok = (|| -> bool {
    let mut p1 = taskmon::PERFMON_SNAPSHOT_EMPTY;
    taskmon::snapshot_perf(&mut p1);
    let mut sbusy = 0u64;
    let mut c = 0usize;
    while c < taskmon::PERFMON_CORES {
        sbusy = sbusy.saturating_add(p1.core_busy[c]);
        c += 1;
    }
    let basic = p1.tsc != 0
        && p1.cores >= 1
        && p1.mem_total_pages > 0
        && p1.mem_free_pages <= p1.mem_total_pages
        && sbusy > 0;
    apic::with_interrupts(|| {
        crate::sched::yield_now();
        crate::tsc::spin(100_000);
    });
    let mut p2 = taskmon::PERFMON_SNAPSHOT_EMPTY;
    taskmon::snapshot_perf(&mut p2);
    let mut sbusy2 = 0u64;
    let mut c2 = 0usize;
    while c2 < taskmon::PERFMON_CORES {
        sbusy2 = sbusy2.saturating_add(p2.core_busy[c2]);
        if p2.core_busy[c2] < p1.core_busy[c2] {
            return false;
        }
        c2 += 1;
    }
    let mono = p2.tsc > p1.tsc && sbusy2 >= sbusy && p2.cores == p1.cores;
    crate::log_info!(
        "taskmon-perf: tsc1={} tsc2={} cores={} busy1={} busy2={} pages={}/{} basic={} mono={}",
        p1.tsc,
        p2.tsc,
        p1.cores,
        sbusy,
        sbusy2,
        p1.mem_free_pages,
        p1.mem_total_pages,
        basic,
        mono
    );
    basic && mono
    })();
    if !timer_was {
        let _ = apic::timer_stop();
    }
    ok
}

/// ADR-840 H1：30 天历史编码/解码/加权平均/轮转 + 8 类损坏负样本全部拒绝。
fn t_taskmon_history_codec() -> bool {
    let mut t = taskmon::HISTORY_TABLE_EMPTY;
    let d1 = t.begin_session();
    t.record(100, 50, 40, 10);
    t.record(50, 60, 20, 20);
    let r = t.rows[0];
    let avg_ok = d1 == 1
        && t.len == 1
        && r.day == 1
        && r.samples == 2
        && r.cpu_pct == 75
        && r.mem_pct == 55
        && r.disk_pct == 30
        && r.tasks == 15;
    // 轮转：补满 30 天后再开会话日，最旧的 day 1 被淘汰。
    let mut k = 1usize;
    while k < 30 {
        let d = t.begin_session();
        if d != (k + 1) as u16 {
            return false;
        }
        t.record((k % 100) as u8, 30, 20, 5);
        k += 1;
    }
    let full = t.len == 30 && t.rows[0].day == 1 && t.rows[29].day == 30;
    let d31 = t.begin_session();
    t.record(12, 34, 56, 9);
    let rotate_ok = d31 == 31 && t.len == 30 && t.rows[0].day == 2 && t.rows[29].day == 31;

    let mut buf = [0u8; taskmon::HISTORY_FILE_BYTES];
    let n = t.encode(&mut buf);
    let enc_ok = n == taskmon::HISTORY_FILE_BYTES
        && &buf[0..4] == b"AHIS"
        && buf[4] == 1
        && buf[5] == 30
        && buf[6] == 0
        && buf[7] == 0;
    let dec_ok = taskmon::HistoryTable::decode(&buf) == Some(t);

    // 负样本：魔数 / 版本 / 容量 / 头保留 / 记录保留 / 百分比越界 / 乱序 / samples=0 / 空槽后非零 / 截断。
    let mut b1 = buf;
    b1[0] = b'X';
    let mut b2 = buf;
    b2[4] = 2;
    let mut b3 = buf;
    b3[5] = 29;
    let mut b4 = buf;
    b4[6] = 1;
    let mut b5 = buf;
    b5[taskmon::HISTORY_HEADER_BYTES + 5] = 1;
    let mut b6 = buf;
    b6[taskmon::HISTORY_HEADER_BYTES + 2] = 101;
    let mut b7 = buf;
    b7[taskmon::HISTORY_HEADER_BYTES + 2 * taskmon::HISTORY_RECORD_BYTES] = 1;
    let mut b8 = buf;
    b8[taskmon::HISTORY_HEADER_BYTES + taskmon::HISTORY_RECORD_BYTES + 8] = 0;
    b8[taskmon::HISTORY_HEADER_BYTES + taskmon::HISTORY_RECORD_BYTES + 9] = 0;
    b8[taskmon::HISTORY_HEADER_BYTES + taskmon::HISTORY_RECORD_BYTES + 10] = 0;
    b8[taskmon::HISTORY_HEADER_BYTES + taskmon::HISTORY_RECORD_BYTES + 11] = 0;
    let mut tail = [0u8; taskmon::HISTORY_FILE_BYTES];
    let mut small = taskmon::HISTORY_TABLE_EMPTY;
    small.begin_session();
    small.record(10, 20, 30, 4);
    small.encode(&mut tail);
    tail[taskmon::HISTORY_HEADER_BYTES + taskmon::HISTORY_RECORD_BYTES] = 1;
    let bad_len = &buf[..taskmon::HISTORY_FILE_BYTES - 1];
    let neg_ok = taskmon::HistoryTable::decode(&b1).is_none()
        && taskmon::HistoryTable::decode(&b2).is_none()
        && taskmon::HistoryTable::decode(&b3).is_none()
        && taskmon::HistoryTable::decode(&b4).is_none()
        && taskmon::HistoryTable::decode(&b5).is_none()
        && taskmon::HistoryTable::decode(&b6).is_none()
        && taskmon::HistoryTable::decode(&b7).is_none()
        && taskmon::HistoryTable::decode(&b8).is_none()
        && taskmon::HistoryTable::decode(&tail).is_none()
        && taskmon::HistoryTable::decode(bad_len).is_none();
    crate::log_info!(
        "taskmon-hist: avg_ok={} full={} rotate_ok={} enc_ok={} dec_ok={} neg_ok={} len={} last_day={} samples={}",
        avg_ok,
        full,
        rotate_ok,
        enc_ok,
        dec_ok,
        neg_ok,
        t.len,
        t.rows[29].day,
        t.rows[29].samples
    );
    avg_ok && full && rotate_ok && enc_ok && dec_ok && neg_ok
}

ktest!(KT_TASKMON_PERF, t_taskmon_perf_snapshot);
ktest!(KT_TASKMON_HISTORY, t_taskmon_history_codec);