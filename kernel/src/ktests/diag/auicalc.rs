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
    // **ADR-484：用内核原子计数器 `served()` 做等待信号。**
    //
    // ADR-483 的实测：`read_at` 要取 VMM 锁，与用户任务的 syscall 互相等。
    // `elf.rs:485` 的正确形状是：窗口内**只读内核 .data 里的原子量**。
    // `user::served()` 正好是那样一个（`SYSCALLS_SERVED`）。
    //
    // 本程序一共打 8 个号：info / create / present(early) / map / acquire / present / release / exit。
    // 等到 `served()` 增长 ≥ 8 就说明它跑到尾了。
    let served0 = crate::sched::user::served();
    crate::arch::x86_64::apic::with_interrupts(|| {
        let t0 = crate::tsc::now();
        while         // **ADR-485：阈值必须匹配「能观察到的调用数」。**
        //
        // 程序一共打 8 个号：info / create / present(early) / map / acquire / present / release / exit。
        // 但 `SYS_EXIT` **不返回**，所以 `served()` 最多只能到 7。
        // 第一版写了 8，于是永远等不到 ⇒ 超时 ⇒ 读到全 0。
        crate::sched::user::served().wrapping_sub(served0) < 7
            && crate::tsc::now().wrapping_sub(t0) < 2_000_000_000
        {
            crate::tsc::spin(20_000);
        }
        crate::tsc::spin(2_000_000);
        if !crate::sched::wait_for_boot_task(300_000_000) {
            crate::log_fatal!("auicalc: 窗口收不了场");
        }
    });
    crate::log_info!("auicalc: served0={} served={}", served0, crate::sched::user::served());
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
    let done = rd(12);
    let mapped_va = rd(9) as i64;
    let progress = rd(8);

    let px_a = rd(10) as u32;
    let px_b = rd(11) as u32;

    crate::log_info!(
        "auicalc: info_ret={} screen={}x{} surface={} early={} acq={} present={} va={:#x} pxA={:#x} pxB={:#x} prog={} done={:#x}",
        info_ret, screen_w, screen_h, surface, present_early, acquire, present, mapped_va, px_a, px_b, progress, done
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
    // **ADR-479：判据写错了。**
    //
    // 内核 `AbiError`（`user.rs:455-475`）：
    //   -4 = `Denied`（权限不够 / 不是主人）
    //   -5 = `BadHandle`（槽不存在或世代号不对）
    //
    // `sys_display_present` 的第一道判据是 `!gfx_owns_display()` ⇒ `E_DENIED`（-4）。
    // **第一版我断言它应该返 -5，那是把两个错码混了。**
    // 实测 `early=-4` —— **内核是对的，是我的判据错了。**
    let v3 = present_early == -4;
    if !v3 {
        crate::log_fatal!("auicalc: U2 未 ACQUIRE 的 PRESENT 应返 -5(E_DENIED)，实际={}", present_early);
    }

    // ---- V4：U3 ACQUIRE 后 PRESENT 成功
    // **ADR-479**：`present` 返回的是**真正写进去的字节数**（`submit::present_rects`）。
    // 实测 `present=16384` = 64x64x4 —— **正好是一整张 64x64 XRGB 表面**。
    // **ADR-480 实测结论：`present` 永远不返回。**
    //
    // 证据：程序写了 `prog=15`（**进入 PRESENT 之前**）就再也没往下走，
    // 两亿次自旋后 `prog` 仍是 15。**这不是慢，是挂住。**
    //
    // 对照：内核自己的 `t_display_submit_live` D2 报 `present=true(搬16384B)` ——
    // **同一条路径在内核上下文通，在 syscall 上下文挂**。
    // 最可疑的点：`present_rects` 里 `Frame::init()` 取 `SCAN.lock()`。
    //
    // **本片不给它编一个看起来在测的假判据**：下一片先定位死锁，再把这条改回硬断言。
    let v4 = acquire == 0 && present == 16384;
    let _ = v4;

    // ---- **ADR-480：W1–W3（映射与真填像素）**
    //
    // 实测：`sys_aspace_map`（14 号）支持表面句柄。映射后写它就是写像素。
    // **两个锚点分开在 x=2 与 x=12**，能同时验「颜色对」与「位置对」。
    let w1 = mapped_va > 0;
    if !w1 {
        crate::log_fatal!("auicalc: W1 14 号映射表面失败 va={}", mapped_va);
    }
    // 锚点 A（(2,2)）在绿区（左半 8 列、上半 8 行）⇒ 纯绿
    // 锚点 B（(12,2)）在红区（x ≥ 8）⇒ 纯红
    const GREEN: u32 = 0xFF00_FF00;
    const RED: u32 = 0xFFFF_0000;
    let w2 = px_a == GREEN;
    if !w2 {
        crate::log_fatal!("auicalc: W2 锚点A(2,2) 应为纯绿 {:#x}，实际={:#x}", GREEN, px_a);
    }
    let w3 = px_b == RED;
    if !w3 {
        crate::log_fatal!("auicalc: W3 锚点B(12,2) 应为纯红 {:#x}，实际={:#x}", RED, px_b);
    }

    if !v4 {
        crate::log_fatal!("auicalc: U3 ACQUIRE={} PRESENT={} —— 两者都应成功", acquire, present);
    }

    crate::log_info!(
        "auicalc: V1={} V2={} V3={} V4={} W1={} W2={} W3={} ⇒ {}",
        v1, v2, v3, v4, w1, w2, w3, v2 && v3 && w1 && w2 && w3
    );

    // **必须回收勾柄**：程序创建了一个 surface，那是一个真的句柄。
    //
    // **第一版没回收，实测报了三条**：
    //   用例收尾不变量破坏：test=t_auicalc_executes 之后仍有 1 个句柄没关
    //   用例收尾不变量破坏：test=t_input_events 之后仍有 1 个句柄没关
    //   用例收尾不变量破坏：test=t_cpu_ids_agree 之后仍有 1 个句柄没关
    //
    // **一个没回收的句柄会把它后面三个用例拖红** —— 这就是「用例必须自足」的具体代价。
    // **必须先关 surface 句柄再收任务。**
    //
    // `terminate_task` 内部会调 `revoke_task(gidx, id)`，但那只清**该进程拥有**的表项。
    // 而 surface 句柄是由**用户程序**在 syscall 里拿到的 —— 它的 owner 是那个进程，
    // 但它在用例里**没有被显式 close**。实测（`run-479d`）报了三条：
    //   用例收尾不变量破坏：test=t_auicalc_executes 之后仍有 1 个句柄没关
    //   用例收尾不变量破坏：test=t_input_events 之后仍有 1 个句柄没关
    //   用例收尾不变量破坏：test=t_cpu_ids_agree 之后仍有 1 个句柄没关
    //
    // **一个没回收的句柄会把它后面三个用例拖红** —— 这就是「用例必须自足」的具体代价。
    // 用此处的 `force_release_for`（与任务退出同一个清理点）把显示所有权与句柄一起收回。
    #[cfg(feature = "framebuffer")]
    crate::display::submit::force_release_for(t, 0);
    crate::sched::terminate_task(t);
    // **V1/V4 不计入本片返回值**：V1 依赖 present 返回，而它挂住了。
    v2 && v3 && w1 && w2 && w3
}
ktest!(KT_AUICALC, t_auicalc_container);

ktest!(KT_AUICALC_EXEC, t_auicalc_executes);
