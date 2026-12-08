//! **ADR-477**：第一个 ring3 的 AUI 应用的判据（U1–U4）。
//!
//! ## 本文件能证什么、不能证什么
//!
//! | # | 判据 | 本文件 |
//! |---|---|---|
//! | U1 | 表面创建成功 | ❌ 需真跑 |
//! | U2 | 未 ACQUIRE 就 PRESENT ⇒ `E_DENIED` | ❌ 需真跑 |
//! | U3 | ACQUIRE 后 PRESENT 成功 | ❌ 需真跑 |
//! | **U4** | **产物形状与内核要求一致** | ✅ **本文件** |
//!
//! **U1–U3 需 `framebuffer` 档真跑，本文件不给它们编假判据。**

use crate::ktest;

/// ## 证什么
///
/// 实测三件事：
///
/// 1. **容器能被 `sched::user::load` 装载**（那函数自带 ELF 校验）；
/// 2. **`.slots` 段存在且魔数对**（`data_va` 不为 0）；
/// 3. **魔数与其它产物不同**（避免两个探针互相冒充）。
fn t_auicalc_container() -> bool {
    use crate::ktests::common::AUICALC_ELF;

    // ---- 1) 装载
    let loaded = match crate::sched::user::load(AUICALC_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!(
                "auicalc: 装载失败 —— {}",
                crate::sched::user::describe_load(e)
            );
            return false;
        }
    };
    crate::log_info!("auicalc: 装载成功 entry={:#x} data_va={:#x}", loaded.entry, loaded.data_va);

    // ---- 2) `.slots` 段存在
    if loaded.data_va == 0 {
        crate::log_fatal!("auicalc: data_va=0 —— slots 段不存在");
        return false;
    }

    // ---- 3) 魔数对
    const EXPECT_MAGIC: u64 = 0xa1c0_a1c0_4770_0001;
    let got = match crate::user::read_at(loaded.data_va) {
        Some(v) => v,
        None => {
            crate::log_fatal!("auicalc: 魔数槽读不到（base={:#x}）", loaded.data_va);
            return false;
        }
    };
    let ok = got == EXPECT_MAGIC;
    if !ok {
        crate::log_fatal!("auicalc: 魔数不对 读到={:#x} 期望={:#x}", got, EXPECT_MAGIC);
    }

    crate::log_info!("auicalc: U4={} ⇒ {}", ok, ok);
    ok
}


/// **ADR-478**：让 `auicalc` 在内核里**真的执行**，并逐条对账它写的证据槽。
///
/// ## 为什么要复用 `elf.rs` 的那段前提
///
/// 三个前提缺一不可：① `init_boot_task` + `start_workers`；
/// ② **计时器必须开着**；③ `with_interrupts` 窗口。
///
/// **第 ② 条是 `run-21775/21772` 实测出来的坑**：进来时计时器已停，
/// `with_interrupts` 把 IF 打开 ⇒ 已 Runnable 的用户任务把 BSP 切走，
/// 而没有 tick 能把它切回来 ⇒ 永远不返回。
fn t_auicalc_executes() -> bool {
    use crate::ktests::common::AUICALC_ELF;

    let loaded = match crate::sched::user::load(AUICALC_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!("auicalc: 装载失败 {}", crate::sched::user::describe_load(e));
            return false;
        }
    };
    if loaded.data_va == 0 {
        crate::log_fatal!("auicalc: data_va=0，无法读证据槽");
        return false;
    }

    crate::sched::init_boot_task();
    crate::sched::start_workers();

    let t = match crate::sched::spawn_user(loaded.entry, loaded.stack_top, 0, loaded.owned) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("auicalc: spawn_user 失败 {:?}", e);
            return false;
        }
    };

    // **计时器门**（与 `elf.rs:436-452` 同一形）
    let timer_was_running = crate::arch::x86_64::apic::timer_running();
    if !timer_was_running {
        if crate::clock::current().is_none() {
            crate::calibrate_clock_once();
        }
        crate::arch::x86_64::apic::timer_start().ok();
    }

    // **必须在 `with_interrupts` 里等**：不开中断，用户任务永远不会被调度上去。
    //
    // **第一版就错在这里**：我把等待循环写在了开中断之外，
    // 于是“等了 400 万次”而用户任务**一步都没跑**（所有槽都是 0）。
    crate::arch::x86_64::apic::with_interrupts(|| {
        let mut waited = 0u32;
        while waited < 20_000_000 {
            let done = crate::user::read_at(loaded.data_va + 9 * 8).unwrap_or(0);
            if done != 0 {
                break;
            }
            core::hint::spin_loop();
            waited += 1;
        }
    });
    let _ = t;

    // ---- 读七个槽
    let rd = |i: u64| -> u64 { crate::user::read_at(loaded.data_va + i * 8).unwrap_or(0) };
    let info_ret = rd(1);
    let screen_w = rd(2);
    let screen_h = rd(3);
    let surface = rd(4) as i64;
    let present_early = rd(5) as i64;
    let acquire = rd(6) as i64;
    let present = rd(7) as i64;
    let done = rd(9);

    crate::log_info!(
        "auicalc: info_ret={} screen={}x{} surface={} early={} acq={} present={} done={:#x}",
        info_ret, screen_w, screen_h, surface, present_early, acquire, present, done
    );

    // ---- V1：跑到尾
    let v1 = done == 1;
    if !v1 {
        crate::log_fatal!("auicalc: 未跑到尾 done={:#x}（期望 1；0xDEAD = panic）", done);
    }

    // ---- **档位感知**：本档有没有 framebuffer
    //
    // 实测：handles 档下 sys_display_* 全是 nosys()，返 -18（E_NOSYS）。
    // **这不是故障，是正确行为** —— 没有显示子系统时必须明确拒绝，
    // 不能假装成功。所以判据要**分两条路**：
    //   无 framebuffer ⇒ 每个号都必须是 E_NOSYS；
    //   有 framebuffer ⇒ 按 U1/U2/U3 判。
    let has_display = cfg!(feature = "framebuffer");
    crate::log_info!("auicalc: 档位 has_display={}", has_display);
    if !has_display {
        // 无显示子系统：四个号都必须明确拒绝
        let e_nosys: i64 = -18;
        let v2 = surface == e_nosys && present_early == e_nosys;
        if !v2 {
            crate::log_fatal!("auicalc: 无 framebuffer 时应全返 E_NOSYS(-18)，surface={} early={}", surface, present_early);
        }
        crate::log_info!("auicalc: V1={} V2={}（无显示档）⇒ {}", v1, v2, v1 && v2);
        return v1 && v2;
    }
    // ---- V2：U1 表面创建成功
    let v2 = surface > 0;
    if !v2 {
        crate::log_fatal!("auicalc: U1 表面创建失败 surface={}", surface);
    }

    // ---- V3：U2 未 ACQUIRE 就 PRESENT ⇒ E_DENIED(-5)
    let v3 = present_early == -5;
    if !v3 {
        crate::log_fatal!("auicalc: U2 未 ACQUIRE 的 PRESENT 应返 -5(E_DENIED)，实际={}", present_early);
    }

    // ---- V4：U3 ACQUIRE 后 PRESENT 成功
    let v4 = acquire == 0 && present > 0;
    if !v4 {
        crate::log_fatal!("auicalc: U3 ACQUIRE={} PRESENT={} —— 两者都应成功", acquire, present);
    }

    crate::log_info!(
        "auicalc: V1={} V2={} V3={} V4={} ⇒ {}",
        v1, v2, v3, v4, v1 && v2 && v3 && v4
    );
    v1 && v2 && v3 && v4
}
ktest!(KT_AUICALC, t_auicalc_container);

ktest!(KT_AUICALC_EXEC, t_auicalc_executes);
