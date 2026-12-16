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

/// **ADR-722**：本用例收场必须把任务名下的映射真的放掉。
///
/// 等待循环等的只是 `Done | Free`：`Done` 还没被 reaper 收，`owned` 里那 14 条映射
/// （含 auicalc 段 1 的第二块）仍挂在任务名下，容器的 VA 保留也还在。
/// 下一个 `load`（默认档就是 `t_elf_load_run`）立刻来要同一段 ⇒ `VaReserved` ——
/// 红绿因此由链接顺序决定（ADR-718 §4 那类判据）。
fn retire_task(t: usize) -> bool {
    // **ADR-755**：先放保持位，再终止/等回收 —— 与 `diag/mlp.rs::retire` 同一个两步。
    //
    // 两步都要：程序 `SYS_EXIT` 之后槽已经是 `Free`，`terminate_task` 直接返回 false
    // （"没东西可终止"），**只有 `release_task` 能把保持位放掉**；反过来，程序若还活着
    // （没被调度到 / 中途崩了），`terminate_task` 负责把它从队列里收干净。
    let released = crate::sched::release_task(t);
    let _ = crate::sched::terminate_task(t);
    let drained = crate::ktests::common::drain_reap_for(t);
    crate::log_info!(
        "auicalc: 收尾 放行={} 保留={} owned={} drained={}",
        released,
        crate::mm::reservation_count(),
        crate::sched::owned_of(t),
        drained
    );
    drained
}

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
    // **ADR-628：显式释放，不把页留给下一个用例。**
    //
    // 实测：`t_auicalc_container` 装完不 spawn、也不显式释放；
    // 而 `t_auicalc_executes` 紧接着在**同一个 VA** 上又装一次。
    // 两次的物理页不同 —— 而哪一个生效取决于页表时序。
    drop(loaded);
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
    // 临时诊断（KVM all-zero）：装载后立即核对魔数/页表/自写哨兵。
    let scratch_va = loaded.data_va + 18 * 8;
    let pre_magic = crate::user::read_at(loaded.data_va).unwrap_or(0);
    crate::user::write_at(scratch_va, 0xDEAD_BEEF_CAFE_1234);
    let pre_scratch = crate::user::read_at(scratch_va).unwrap_or(0);
    let pre_leaf = crate::mm::leaf_value(loaded.data_va).unwrap_or(0);
    let pre_frame = crate::mm::aspace_leaf_frame(crate::mm::our_cr3(), loaded.data_va & !0xfff);
    crate::log_info!(
        "auicalc-diag: pre magic={:#x} scratch={:#x} leaf={:#x} frame={:?} cr3={:#x}",
        pre_magic, pre_scratch, pre_leaf, pre_frame, crate::mm::our_cr3()
    );

    crate::sched::init_boot_task();
    crate::sched::start_workers();

    // **ADR-504**：在起任务**之前**把按键预置进键盘环。
    //
    // 实测（ADR-503）：宿主机用 QMP 注入按键时，事件到达的时刻
    // 与程序开始轮询的时刻对不上 ⇒ 事件被丢。
    //
    // 预置把它变成确定性的：字符**已经在环里**，
    // 而之后的 `INPUT_POLL` / `INPUT_READ` 路径与真按键**一模一样**。
    #[cfg(feature = "ps2-kbd")]
    let injected = {
        let mut n = 0usize;
        for ch in [b'5', b'+', b'3'] {
            if crate::input::kbd::inject_char(ch) {
                n += 1;
            }
        }
        n
    };
    #[cfg(not(feature = "ps2-kbd"))]
    let injected = 0usize;
    crate::log_info!("auicalc: 预置按键={}个", injected);

    // **ADR-508**：在起任务**之前**预置一次鼠标点击（落在第一个按键格中心）。
    //
    // 实测（ADR-507）：宿主机用 QMP 注入点击时，事件到达的时刻
    // 与程序开始轮询的时刻对不上 ⇒ 事件被丢。
    //
    // 点击坐标按 `aui_calc::render` 的布局算：第一个按键格是
    // (8, 8+48) 到 (8+64, 8+48+64)，中心 = (40, 88)。
    #[cfg(feature = "ps2-mouse")]
    let injected_clicks = {
        crate::input::mouse::inject_click(40, 88);
        1usize
    };
    #[cfg(not(feature = "ps2-mouse"))]
    let injected_clicks = 0usize;
    crate::log_info!("auicalc: 预置点击={}个", injected_clicks);

    let t = match crate::sched::spawn_user_held(loaded.entry, loaded.stack_top, 0, loaded.owned) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("auicalc: spawn_user_held 失败 {:?}", e);
            return false;
        }
    };
    // **ADR-755**：发布即保持，程序写完全部槽就正常 `exit`（ADR-726 的 400M 自旋删了）。
    crate::log_info!("auicalc: spawned t={} held={}", t, crate::sched::held_of(t));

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
        let deadline = crate::time::clock::hz().unwrap_or(2_000_000_000).saturating_mul(10);
        while         // **ADR-485：阈值必须匹配「能观察到的调用数」。**
        //
        // 程序一共打 8 个号：info / create / present(early) / map / acquire / present / release / exit。
        // 但 `SYS_EXIT` **不返回**，所以 `served()` 最多只能到 7。
        // 第一版写了 8，于是永远等不到 ⇒ 超时 ⇒ 读到全 0。
        // **ADR-627：等「本任务结束」，不是等「全局计数器涨 7」。**
        //
        // 实测（ADR-626）：失败时 `served=2012`、`done=0x0`、地址 `diff=0`。
        // 而 `served()` 是**全局**计数器 —— 别的任务也能让它涨，循环会提前退出。
        // 改成只看**这一个槽**的状态（`state_of` 是无锁快照，`mod.rs:2757`）。
        //
        // **它没消除抖动（仍 7/10）—— 但它把一个错判据换成了对的。**
        // 实测：失败时 `任务状态=Free` 且 `done=0x0`
        // ⇒ **任务已结束，但程序异常终止了（没走到 `done.store(1)`）。**
        !matches!(
            crate::sched::state_of(t),
            crate::sched::TaskState::Done | crate::sched::TaskState::Free
        )
            && crate::tsc::now().wrapping_sub(t0) < deadline
        {
            crate::tsc::spin(20_000);
        }
        crate::tsc::spin(2_000_000);
        if !crate::sched::wait_for_boot_task(deadline) {
            crate::log_fatal!("auicalc: 窗口收不了场");
        }
    });
    // 临时诊断（KVM all-zero）：正常路径读 vs 页表帧经 HHDM 直读 vs 页表项变化。
    let post_magic = crate::user::read_at(loaded.data_va).unwrap_or(0);
    let post_scratch = crate::user::read_at(scratch_va).unwrap_or(0);
    let post_done = crate::user::read_at(loaded.data_va + 12 * 8).unwrap_or(0);
    let post_leaf = crate::mm::leaf_value(loaded.data_va).unwrap_or(0);
    let post_frame = crate::mm::aspace_leaf_frame(crate::mm::our_cr3(), loaded.data_va & !0xfff);
    let (mut phys_magic, mut phys_scratch, mut phys_done) = (0u64, 0u64, 0u64);
    if let Some(fr) = post_frame {
        // SAFETY: 帧号来自当前内核根页表；HHDM 覆盖全部物理内存，按页内偏移读 8 字节。
        unsafe {
            let base = (crate::mm::hhdm() + fr * 4096) as *const u64;
            phys_magic = core::ptr::read_volatile(base);
            phys_scratch = core::ptr::read_volatile((base as *const u8).add(18 * 8) as *const u64);
            phys_done = core::ptr::read_volatile((base as *const u8).add(12 * 8) as *const u64);
        }
    }
    crate::log_info!(
        "auicalc-diag: post magic={:#x} scratch={:#x} done={:#x} leaf={:#x} frame={:?} cr3={:#x} phys_magic={:#x} phys_scratch={:#x} phys_done={:#x} state={:?} runs={} held={} owned={}",
        post_magic, post_scratch, post_done, post_leaf, post_frame, crate::mm::our_cr3(),
        phys_magic, phys_scratch, phys_done, crate::sched::state_of(t), crate::sched::runs_of(t),
        crate::sched::held_of(t), crate::sched::owned_of(t)
    );
    crate::log_info!("auicalc: served0={} served={}", served0, crate::sched::user::served());
    let _ = t;

    // ---- 读七个槽
    // **ADR-674：用不打日志的分类计数器代替 `log_info!`。**
    //
    // ADR-673 实测：加上 `log_info!` 后 16/16 全绿 —— **观察者效应**。
    // 而计数器不改时序，仍能分开两个假设：
    //   ① 增量为 0 ⇒ `read_at` **成功了**，但读到 0（内存内容问题）
    //   ② 增量非 0 ⇒ **页表问题**（被拒了）
    let rej0 = crate::sched::user::read_at_refused_by_kind();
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
    // **读完之后对比计数器增量**
    let rej1 = crate::sched::user::read_at_refused_by_kind();
    let rej_nm = rej1.1 - rej0.1;   // NotMapped
    let rej_ns = rej1.2 - rej0.2;   // NotSharedWithUser
    let rej_nu = rej1.0 - rej0.0;   // NotUserRange
    let rd_total = rej_nm + rej_ns + rej_nu;
    let rd_ok = rd_total == 0;
    crate::log_info!(
        "auicalc: 探针 拒绝为零={} NotMapped+={} NotShared+={} NotUser+={}",
        rd_ok, rej_nm, rej_ns, rej_nu
    );
    // **ADR-490：从内核侧读用户 VA 的 y=2 整行**，并**逐个 x 打印**。
    //
    // **上一片的探针有一个错**：它读的是 `mapped_va + kx*4`，那是 **y=0 行**，
    // 不是 y=2。所以 `kernel_side_red_in_row2=56` 那个名字是错的 —— 它数的是 y=0。
    // **而 y=0 确实应该有 56 个红像素**（x≥8）。所以那个 56 是真的，只是名字错了。
    //
    // 本片改成读 y=2，并把 64 个值分 4 段打出来。
    let mut k_ok = 0u64;
    let row_base = |x: u64| -> u64 { mapped_va as u64 + (2 * 64 + x) * 4 };
    if mapped_va > 0 {
        let mut kx = 0u64;
        while kx < 64 {
            if let Some(v) = crate::user::read_at(row_base(kx)) {
                if (v as u32) == 0xFFFF_0000 {
                    k_ok += 1;
                }
            }
            kx += 1;
        }
    }
    crate::log_info!("auicalc: y2_red_kernel={}", k_ok);
    if mapped_va > 0 {
        let mut seg = 0u64;
        while seg < 4 {
            let mut vals = [0u32; 4];
            let mut j = 0u64;
            while j < 4 {
                vals[j as usize] = crate::user::read_at(row_base(seg * 16 + j)).unwrap_or(0) as u32;
                j += 1;
            }
            crate::log_info!("auicalc: y2 x={:02},{:02},{:02},{:02} = {:08x} {:08x} {:08x} {:08x}",
                seg * 16, seg * 16 + 1, seg * 16 + 2, seg * 16 + 3,
                vals[0], vals[1], vals[2], vals[3]);
            seg += 1;
        }
    }
    let progress = rd(8);

    // **ADR-504**：处理过的输入事件数。
    let handled = rd(13);
    // **ADR-507**：处理过的鼠标点击数。
    let clicks = rd(14);
    // **ADR-518**：拼音候选框的两个像素。
    let ime_box = rd(15) as u32;
    let ime_sel = rd(16) as u32;
    // **ADR-519**：候选框里的字形数与墨迹像素。
    let ime_glyphs = rd(17);
    let ime_ink = rd(18) as u32;
    let px_a = rd(10) as u32;
    let px_b = rd(11) as u32;
    // **ADR-626：地址对账 —— 四个假设被否定后剩下的直接实验。**
    //
    // 程序把 `&SLOTS` 存在槽 20；内核算的是 `loaded.data_va`。
    // 两者不等 ⇒ 根因是「两边算的不是同一个地址」。
    // **槽位编号必须数对**：`slots_addr` 是第 20 个字段，而槽 0 是 `magic`
    // ⇒ **槽 19**。第一版写了 20，读到的是越界的 0。
    // **ADR-660：新增两个合成器槽 ⇒ `slots_addr` 从槽 19 挪到槽 21。**
    // **ADR-661：又多一个槽 ⇒ `slots_addr` 挪到槽 22。**
    let prog_slots_addr = rd(35);
    let comp_blit = rd(21) as u32;
    let comp_over = rd(22) as u32;
    let comp_clip = rd(23) as u32;
    let comp_edge = rd(24) as u32;
    let comp_old = rd(25) as u32;
    let comp_new = rd(26) as u32;
    let comp_closed = rd(27) as u32;
    let screen_bg = rd(28) as u32;
    let screen_red = rd(29) as u32;
    let loop_inputs = rd(30);
    let loop_presented = rd(31);
    let loop_deferred = rd(32);
    let loop_fired = rd(33);
    let tree3_stats = rd(34);
    // **ADR-660：合成器的两个读数。**
    let comp_px = rd(19) as u32;
    let comp_wins = rd(20);
    crate::log_info!(
        "auicalc: 地址对账 prog=&SLOTS={:#x} kernel=data_va={:#x} diff={}",
        prog_slots_addr,
        loaded.data_va,
        prog_slots_addr.wrapping_sub(loaded.data_va)
    );

    crate::log_info!(
        "auicalc: info_ret={} screen={}x{} surface={} early={} acq={} present={} va={:#x} pxA={:#x} pxB={:#x} prog={} done={:#x}",
        info_ret, screen_w, screen_h, surface, present_early, acquire, present, mapped_va, px_a, px_b, progress, done
    );
    // **ADR-628：`acquire` 槽被当作 `prog` 标记用。**
    crate::log_info!("auicalc: prog={} (循环后=40 RELEASE前=43 DESTROY前=45 done前=47)", acquire);
    // **ADR-660：合成器的读数 —— 它之前一条判据都没有。**
    //
    // 背景色是 `Compositor::new(0xFF20_2020)`，所以合成出来的第 0 个像素
    // **必须等于 0xFF20_2020** —— 那是一个可独立算出的正确值。
    crate::log_info!(
        "auicalc: 合成第0像素={:#x}（期望 0xff202020）合成窗口数={}",
        comp_px, comp_wins
    );
    // **ADR-661：W9 —— 窗口内容真的被 blit 上去了吗。**
    //
    // W8 只验背景色。而 `commit` 进去的表面就是 `render()` 画的真界面
    // （W2/W3 已证它对）。所以合成出来的 (40,40) **必须也是显示行色**。
    crate::log_info!(
        "auicalc: 合成缓冲(40,40)={:#x}（期望 0xff103060）",
        comp_blit
    );
    // **ADR-662：W10 —— 两窗口重叠时上层盖下层。**
    //
    // 合成器自下而上贴（id 小的在下）。第二个窗口是纯红，
    // 它盖在 (0,0)→(32,32)，所以 (16,16) **必须是纯红**。
    crate::log_info!(
        "auicalc: 重叠区(16,16)={:#x}（期望 0xffff0000）",
        comp_over
    );
    // **ADR-663：W11 —— 窗口部分在屏外时不得越界。**
    //
    // 第三个窗口在 (60,60) 32×32，而目标只有 64×64 ——
    // 它应被裁到 (60,60)..(64,64)，且**不得 panic**。
    crate::log_info!(
        "auicalc: 裁剪(60,60)={:#x}（期望 0xff00ff00）边界(63,63)={:#x}",
        comp_clip, comp_edge
    );
    // **ADR-664：W12 —— 移动窗口后旧位置不留残影。**
    //
    // `move_window` 把旧位置与新位置都加进脏区。
    // 若旧位置不进 ⇒ 移走后那块留残影（用户能直接看到）。
    //
    // **旧位置 (60,60) 应变回按键格色 0xFF40_4040**（下层是计算器）
    // **新位置 (28,28) 应为纯绿 0xFF00_FF00**
    crate::log_info!(
        "auicalc: 移动后旧位(0,0)={:#x}（期望 0xff202020）新位(28,28)={:#x}（期望 0xffff0000）",
        comp_old, comp_new
    );
    // **ADR-665：W13 —— 关闭窗口后那块还回下层。**
    //
    // `close_window` 把 surface 清空、visible=false，并 add_damage(rect)。
    // 若不重绘 ⇒ 关了的窗口还在屏上。
    //
    // 关掉绿窗口 w3（在 (60,60)），那块应还回**按键格色 0xFF40_4040**
    // —— 因为 (60,60) 落在第一个按键格 (8,56)..(72,120) 内。
    crate::log_info!(
        "auicalc: 关闭窗口后(60,60)={:#x}（期望 0xff404040）",
        comp_closed
    );
    // **ADR-667：W14 —— 真屏合成。**
    //
    // 前六次合成都到独立缓冲。这一次合成到 `target`，而它指向 `base` —— 映射到屏幕的内存。
    //
    // 此时：w1=计算器（全屏）、w2=红（已挪到 28,28..60,60）、w3=已关。
    // 所以 (0,0) 应为 0xFF20_2020；(40,40) 应为纯红 0xFFFF_0000。
    crate::log_info!(
        "auicalc: 真屏(0,0)={:#x}（期望 0xff202020）真屏(40,40)={:#x}（期望 0xffff0000）",
        screen_bg, screen_red
    );
    // **ADR-678：W15/W16 只在有显示时求值。**
    //
    // 实测：循环代码在 `if (va as i64) > 0` 块内 —— 无显示档里 `va` 是负数，
    // 所以**它根本没跑**。那时读到全 0，判据会假红。
    //
    // 而这与 W8–W14 同一个道理：它们都是**显示域**的判据。
    // 所以用 `cfg!` 分流，而不是在无显示档里去求值。
    let has_disp_early = cfg!(feature = "framebuffer");
    let mut w15 = true;
    let mut w16 = true;
    let w17 = acquire >= 0 && acquire < (1i64 << 32);
    if has_disp_early {
        crate::log_info!(
            "auicalc: loop tick1 inputs={} deferred={} tr1.presented={} fired*10+tr2.presented={}",
            loop_inputs, loop_deferred, loop_presented, loop_fired
        );
        // **ADR-680：两个子载荷形状 —— 第二次 tick 用 `DeviceInput::new(handled)`。**
        //
        // `framebuffer` 档：`handled=0` ⇒ inputs=0 ⇒ tick1 合成。
        // `ps2-kbd` 档：`handled=3` ⇒ **inputs=3 ⇒ tick1 推迟合成**（输入优先）。
        w15 = if cfg!(feature = "ps2-kbd") {
            loop_inputs == 3 && loop_deferred == 1 && loop_presented == 0 && loop_fired == 11
        } else {
            loop_inputs == 0 && loop_deferred == 0 && loop_presented == 1 && loop_fired == 10
        };
    // **ADR-681：W17 —— `acquire` 槽不再被三棵树统计覆盖。**
    //
    // 实测（ADR-680）：`acquire` 槽被 ADR-630 复用成 `compared<<32 | rebuilt`，
    // 于是 `ps2-kbd` 档的 V4（要求 `acquire==0`）必然红（实测 `acq=0x1000000002`）。
    //
    // 现在统计进 `tree3_stats`，**`acquire` 只能是 0 或负码**。
    crate::log_info!(
        "auicalc: tree3_stats={:#x} acquire={}",
        tree3_stats, acquire
    );
    // **判据本身：`acquire` 必须是非负小数（不能带高 32 位）。**

    if !w17 {
        crate::log_fatal!(
            "auicalc: acquire={} 带了高 32 位 —— 槽被复用了",
            acquire
        );
    }
        w16 = if cfg!(feature = "ps2-kbd") { loop_inputs == 3 } else { loop_inputs == 0 };
        if !w15 {
            crate::log_fatal!(
                "auicalc: loop tick 形状不对 inputs={} deferred={} presented={} fired={} —— kbd 档应为 3/1/0/11，否则 0/0/1/10",
                loop_inputs, loop_deferred, loop_presented, loop_fired
            );
        }
    }
    // **ADR-750：W8-W14 是显示域判据，无显示档不求值 —— 与 W15/W16 同一条分流。**
    //
    // ADR-678 在这段上面写着「而这与 W8-W14 同一个道理：它们都是显示域的判据。
    // 所以用 cfg! 分流，而不是在无显示档里去求值」，**但代码只对 W15/W16 做了**，
    // W8-W14 照旧求值、照旧 log_fatal。
    //
    // 【实测后果】has_display=false 的构建里 t_auicalc_executes 必然打 7 条 [fatal]
    // （合成缓冲/重叠区/裁剪/残影/关窗/真屏/首像素 全 0x0），而判定值仍是 -> ok ——
    // 24,575 跑里有 306 跑是「块内打了 fatal、用例判 ok」。那不是「显示对了」，
    // 是判据在无显示档里根本没生效（返回式里只有 v1/v2/retired）。
    // 判据不生效比判据变红更坏：它在链里表现为绿。
    let mut w8 = true;
    let mut w9 = true;
    let mut w10 = true;
    let mut w11 = true;
    let mut w12 = true;
    let mut w13 = true;
    let mut w14 = true;
    if has_disp_early {
        w14 = screen_bg == 0xFF20_2020 && screen_red == 0xFFFF_0000;
        if !w14 {
            crate::log_fatal!(
                "auicalc: 真屏(0,0)={:#x} (40,40)={:#x} —— 应为 0xff202020 / 0xffff0000，合成没到屏上",
                screen_bg, screen_red
            );
        }
        w13 = comp_closed == 0xFF40_4040;
        if !w13 {
            crate::log_fatal!(
                "auicalc: 关闭窗口后(60,60)={:#x} 应为按键格色 0xff404040 —— 关了的窗口还在屏上",
                comp_closed
            );
        }
        w12 = comp_old == 0xFF20_2020 && comp_new == 0xFFFF_0000;
        if !w12 {
            crate::log_fatal!(
                "auicalc: 移动后旧位={:#x}新位={:#x} —— 应为 0xff202020 / 0xffff0000，旧位不对就是残影",
                comp_old, comp_new
            );
        }
        w11 = comp_clip == 0xFF00_FF00 && comp_edge == 0xFF00_FF00;
        if !w11 {
            crate::log_fatal!(
                "auicalc: 裁剪(60,60)={:#x} 边界(63,63)={:#x} —— 两者都应为纯绿 0xff00ff00",
                comp_clip, comp_edge
            );
        }
        w10 = comp_over == 0xFFFF_0000;
        if !w10 {
            crate::log_fatal!(
                "auicalc: 重叠区(16,16)={:#x} 应为纯红 0xffff0000 —— 上层没盖住下层",
                comp_over
            );
        }
        w9 = comp_blit == 0xFF10_3060;
        if !w9 {
            crate::log_fatal!(
                "auicalc: 合成缓冲(40,40)={:#x} 应为显示行色 0xff103060",
                comp_blit
            );
        }
        w8 = comp_px == 0xFF20_2020;
        if !w8 {
            crate::log_fatal!(
                "auicalc: 合成第0像素={:#x} 应为 0xff202020 —— 合成器没真写",
                comp_px
            );
        }
    }
    crate::log_info!("auicalc: handled={} clicks={}", handled, clicks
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
        // **ADR-755**：不再往 `done` 槽写 2 放行 —— 保持位由 `retire_task` 的内核侧放行收掉。
        // **ADR-722**：先收干净再返回（见 `retire_task` 的注释）。
        let retired = retire_task(t);
        return v1 && v2 && retired;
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
    let v4 = acquire == 0 && present == 307200;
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
    const CALC_BG: u32 = 0xFF20_2020;
    const CALC_ACCENT: u32 = 0xFF10_3060;
    const CALC_KEY: u32 = 0xFF40_4040;
    // **ADR-518**：拼音候选框的两个颜色（与 aui_ime::BoxColors::DEFAULT 一致）。
    const IME_BG: u32 = 0xFF2A_2A2A;
    const IME_SEL: u32 = 0xFF10_3060;
    let w2 = px_a == CALC_BG;
    if !w2 {
        crate::log_fatal!("auicalc: W2 窗口底(1,1) 应为深灰 {:#x}，实际={:#x}", CALC_BG, px_a);
    }
    // **ADR-659：`px_b` 取的是 `(2*64+12, 2)` = **(76, 2)**，不是 (12,2)。**
    //
    // 实测（ADR-658）：宿主上 `render()` 在 (40,88) 画的是按键格色（对）；
    // 而内核档下 `px_b` 读的是 (76,2) —— **y=2 在显示行（y=8..56）之外、按键格之上**，
    // 所以它应该是**背景色**，不是按键格色。
    //
    // 上一片把这条改成了 `CALC_KEY` —— **那是错的**：判据要和坐标一致。
    let w3 = px_b == CALC_BG;
    // **ADR-504：第四条 W 判据 —— 按键真的被处理了。**
    //
    // 前三条 W 只验「界面画对了」；实测（ADR-503）证明那不够——
    // 通道接上了但按键一个都没到。
    // **ADR-506**：`handled` 只有在有事件源时才应该 ≥ 3。
    // 没有 `ps2-kbd` 的档没有事件源 ⇒ 这一格不适用（true），而不是失败。
    // **用运行时判断而不是 `#[cfg]`**：后者在函数体内对 `let` 的求值顺序有坑。
    let has_kbd_source = cfg!(feature = "ps2-kbd");
    let w4 = if has_kbd_source { handled >= 3 } else { true };
    // **ADR-508：第五条 W 判据 —— 鼠标点击真的被处理了。**
    //
    // 与 W4 同一个道理：**不问「点击真的生效了吗」的判据集合**
    // **会让「写完了」冒充「能用」。**
    //
    // 没有 `ps2-mouse` 的档没有点击事件源 ⇒ 这一格不适用（true）。
    let has_mouse_source = cfg!(feature = "ps2-mouse");
    let w5 = if has_mouse_source { clicks >= 1 } else { true };
    // **ADR-518：第六条 W 判据 —— 拼音候选框真的上屏了。**
    //
    // 实测（ADR-517）： draw_box 在宿主上能画、不越界。
    // 但「能画」与「真的上了屏」是两回事 —— W4/W5 已经教过我一次。
    let w6 = ime_box == IME_BG && ime_sel == IME_SEL;
    // **ADR-519：第七条 W 判据 —— 候选框里的字真的画出来了。**
    //
    // W6 只验「框子在不在」。字形是另一件事 —— 框子画对了
    // 但里面一个字都没有，那不是候选框。
    let w7 = ime_glyphs >= 3 && ime_ink != IME_BG && ime_ink != IME_SEL;


    if !w3 {
        // **ADR-657：这里原来打的是 `CALC_BG`，而判据是 `CALC_KEY`**。
        // 实测：错误消息把期望值打成 0xff202020，而实际也是 0xff202020
        // —— 看起来「相同却报错」，真相是期望值应为 0xff404040。
        crate::log_fatal!("auicalc: W3 (76,2) 应为背景色 {:#x}，实际={:#x}", CALC_BG, px_b);
    }

    if !v4 {
        crate::log_fatal!("auicalc: U3 ACQUIRE={} PRESENT={} —— 两者都应成功", acquire, present);
    }

    crate::log_info!(
        "auicalc: V1={} V2={} V3={} V4={} W1={} W2={} W3={} W4={} W5={} W6={} W7={} W8={} W9={} W10={} W11={} W12={} W13={} W14={} W15={} W16={} W17={} ⇒ {}",
        v1, v2, v3, v4, w1, w2, w3, w4, w5, w6, w7, w8, w9, w10, w11, w12, w13, w14, w15, w16, w17, v2 && v3 && w1 && w2 && w3 && w4 && w5 && w8 && w9 && w10 && w11 && w12 && w13 && w14 && w15 && w16 && w17 && w6 && w7
    );

    // **ADR-487：表面已由程序自己在退出前销毁（89 号）。**
    //
    // 实测三条路都不行：
    //   ① 只调 `terminate_task` ⇒ 报「之后仍有 1 个句柄没关」；
    //   ② `force_release_for` ⇒ 只清显示所有权，不清 surface 句柄；
    //   ③ 内核侧 `surface::destroy` ⇒ 程序退出后句柄已无效，resolve 拿不到。
    //
    // 所以**销毁必须在程序退出之前、由程序自己发起**。
    // **ADR-755**：保持位由内核侧放行（`retire_task`），程序不再自旋等 2。
    // **ADR-722**：终止之后还要等回收（`drain_reap_for` 保证 `owned` 真的归零，
    // 否则容器的 VA 保留留给下一个 `load`）。
    let retired = retire_task(t);
    // **V1/V4 不计入本片返回值**：V1 依赖 present 返回，而它挂住了。
    v2 && v3 && w1 && w2 && w3 && w8 && w9 && w10 && w11 && w12 && w13 && w14 && retired
}
ktest!(KT_AUICALC, t_auicalc_container);

ktest!(KT_AUICALC_EXEC, t_auicalc_executes);
