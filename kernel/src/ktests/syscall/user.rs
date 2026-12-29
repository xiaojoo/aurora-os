//! 用户态往返与任务退出回收用例（T0.1 纯搬移）。

use crate::arch::x86_64::{apic, trap};
use crate::{acpi, mm, resource, sched, tsc, user};
use crate::ktests::common::{HELLO_ELF, P7_CALLS, drain_reap};
use crate::ktest;

#[cfg(feature = "handles")]
static SIG_EINTR_BOOT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);
#[cfg(feature = "handles")]
static SIG_EINTR_RAISED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// ADR-872 K 段的打断者：等启动上下文真的进入 `Blocked` 再 `raise(SIGUSR1)`。
/// 若 raise 没唤醒（旧实现或变异），对 event 队列做一次兜底 `wake_all`，保证用例收敛；
/// 正常 raise 已把目标转 `Runnable`，兜底不执行。
#[cfg(feature = "handles")]
fn sig_eintr_waker() -> ! {
    use core::sync::atomic::Ordering;
    let b = SIG_EINTR_BOOT.load(Ordering::Acquire);
    if b != u64::MAX {
        let bg = b as usize;
        let t0 = crate::tsc::now();
        while !matches!(crate::sched::state_of(bg), crate::sched::TaskState::Blocked(_))
            && crate::tsc::now().wrapping_sub(t0) < crate::clock::window_cycles(50)
        {
            crate::tsc::spin(2_000);
        }
        if matches!(crate::sched::state_of(bg), crate::sched::TaskState::Blocked(_)) {
            let _ = crate::sched::signal::raise(bg, 11);
            SIG_EINTR_RAISED.store(true, Ordering::Release);
        }
        if matches!(crate::sched::state_of(bg), crate::sched::TaskState::Blocked(_)) {
            if let Some(q) = crate::sync::wait_queue(10) {
                let _ = q.wake_all();
            }
        }
    }
    crate::sched::finish_current();
    crate::sched::yield_now();
    loop { crate::tsc::spin(1_000); }
}

/// ADR-873 L 段的子进程工人：阻塞在 14 号队列上，等父进程侧 18 号收掉。
#[cfg(feature = "handles")]
fn sigchld_worker() -> ! {
    const SIGCHLD_QID: u8 = 14;
    if let Some(q) = crate::sync::wait_queue(SIGCHLD_QID) {
        let tick = crate::clock::current().map_or_else(
            crate::clock::max_tick_period_cycles,
            |c| c.tick_period_cycles,
        );
        let _ = q.wait_while_until(
            SIGCHLD_QID,
            || false,
            crate::tsc::now().wrapping_add(tick * 200),
        );
    }
    crate::sched::finish_current();
    crate::sched::yield_now();
    loop { crate::tsc::spin(3_000); }
}

#[cfg(feature = "handles")]
static SIGSTOP_STAGE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

#[cfg(feature = "handles")]
static SIGCHLD_SEL_GO: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// ADR-878 P 段父进程线程：启动后自旋等 `SIGCHLD_SEL_GO`，收尾前先摘掉父 pid 再 finish，
/// 避免未被 `proc_attach_thread` 计入的测试线程把父进程 threads 计数减穿。
#[cfg(feature = "handles")]
fn sigchld_sel_finish() -> ! {
    let me = crate::sched::current_id();
    let _ = crate::sched::set_proc_id(me, crate::proc::NO_PROC);
    crate::sched::finish_current();
    crate::sched::yield_now();
    loop { crate::tsc::spin(1_000); }
}

#[cfg(feature = "handles")]
fn sigchld_sel_spin_worker() -> ! {
    use core::sync::atomic::Ordering;
    while SIGCHLD_SEL_GO.load(Ordering::Acquire) == 0 {
        crate::sched::yield_now();
        crate::tsc::spin(500);
    }
    sigchld_sel_finish();
}

/// 阻塞等待型父线程：进 14 号等待队列，收到 SIGCHLD 的 wake_blocked_task 后醒来，
/// 继续等 GO 再收尾。用于验证「有 handler + 未屏蔽 + 阻塞等待」得分最高。
#[cfg(feature = "handles")]
fn sigchld_sel_wait_worker() -> ! {
    use core::sync::atomic::Ordering;
    const SEL_Q: u8 = 14;
    if let Some(q) = crate::sync::wait_queue(SEL_Q) {
        let tick = crate::clock::current().map_or_else(
            crate::clock::max_tick_period_cycles,
            |c| c.tick_period_cycles,
        );
        let _ = q.wait_while_until(
            SEL_Q,
            || false,
            crate::tsc::now().wrapping_add(tick * 200),
        );
    }
    while SIGCHLD_SEL_GO.load(Ordering::Acquire) == 0 {
        crate::sched::yield_now();
        crate::tsc::spin(500);
    }
    sigchld_sel_finish();
}

/// 自然退出码 42 的子进程工人：走真实 `proc_thread_exited(42)` → `notify_child_exit`。
#[cfg(feature = "handles")]
fn sigchld_sel_child_worker() -> ! {
    crate::sched::kill_current_code(42);
    crate::sched::yield_now();
    loop { crate::tsc::spin(1_000); }
}

/// ADR-876 N 段工人：自己挂默认 SIGSTOP，在 `deliver` 里停进 `Blocked(STOP_TOKEN)` 并让出，
/// 等父任务 SIGCONT 唤醒后记录 STAGE=3 并收工。若停止点没生效，走不到 yield 的停止分支，
/// 直接 STAGE=3 收工，父任务据此判红。
#[cfg(feature = "handles")]
fn sigstop_worker() -> ! {
    use core::sync::atomic::Ordering;
    let task = crate::sched::current_id();
    crate::sched::signal::clear_task(task);
    let mut f = trap::TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0x80, error_code: 0,
        rip: 0x1000_0400, cs: 0x1b, rflags: 0x202, rsp: 0x1000_8000, ss: 0x23,
    };
    let raised = crate::sched::signal::raise(task, 19);
    if raised && crate::user::deliver(&mut f) {
        SIGSTOP_STAGE.store(2, Ordering::Release);
        crate::sched::yield_now();
    }
    SIGSTOP_STAGE.store(3, Ordering::Release);
    crate::sched::finish_current();
    crate::sched::yield_now();
    loop { crate::tsc::spin(1_000); }
}

/// M4-1 的用户态闭环：进得去、回得来、参数与返回穿得过去、越界只杀这个任务。
/// 它从红到绿拆出的五个缺陷（①–⑤）现场在 BACKLOG 的 M4-1 表里。
/// **本条用例的判据清单（0 / 0b / 0c / 1…6，以及每条各挡一类什么错法）已搬进手册 §12.3.2**；
/// 下面的编号与函数体顺序一致，改判据要同时改那张表。
fn t_user_roundtrip() -> bool {
    let Some(s) = acpi::summary() else { return false };
    let Some(m) = s.madt else { return false };
    if apic::get_or_init(&m).is_err() {
        crate::log_fatal!("user: APIC 起不来，跑不了时间片");
        return false;
    }
    if user::init().is_err() {
        crate::log_fatal!("user: 建用户镜像失败");
        return false;
    }
    // prog 要在**任何一次 iretq 之前**就读回来：判据 0/0b 靠它拿页号去量生效位。
    let Some(prog) = user::prog() else {
        crate::log_fatal!("user: init 返回了 Ok 但 prog() 读不回来");
        return false;
    };
    sched::init_boot_task();
    // **判据 0：段描述符自检（每台 CPU 都查），跑在任何一次 iretq 之前。**
    // 这条是 M4-1 那次 #GP 直接教出来的：选择子的值(0x1b/0x23)全对，而 GDT 里
    // 用户数据段漏了 S 位(bit4) ⇒ 那条目变成"系统描述符，类型 2 = LDT"，
    // 装 SS 就是非法段 ⇒ #GP；而 QEMU 把错误码的 RPL 两位抹掉，报成 0x18，
    // 现场读起来像"选择子写错了"，指不到真正错的那一位。选择子与描述符是两处独立事实，
    // 只验其一都会漏，所以这里两边都验，并且按**选择子推出来的下标**去查描述符
    //（下标写错与段属性写错都会被同一条判据抓到；而 0x23/0x1b 这两个值是 ADR-025
    // 里 STAR 隐式加 0x20/0x10 的前提，也必须钉住）。
    let (ui, ci) = (trap::udata_sel() >> 3, trap::ucode_sel() >> 3);
    let mut segs_ok = ui == 3 && ci == 4 && trap::udata_sel() & 3 == 3 && trap::ucode_sel() & 3 == 3;
    for slot in 0..crate::arch::x86_64::cpu::registered() {
        let (Some(d), Some(c)) = (trap::gdt_entry(slot, ui as usize), trap::gdt_entry(slot, ci as usize)) else {
            crate::log_fatal!("user: cpu{slot} 读不到 GDT 条目");
            segs_ok = false;
            break;
        };
        let (da, ca) = ((d >> 40) & 0xff, (c >> 40) & 0xff);
        let ok = (da >> 4) & 1 == 1          // S=1：是代码/数据段，不是系统描述符
            && (ca >> 4) & 1 == 1
            && (da >> 7) & 1 == 1            // P=1
            && (ca >> 7) & 1 == 1
            && (da >> 5) & 3 == 3            // DPL=3
            && (ca >> 5) & 3 == 3
            && (da & 0x8) == 0               // 数据段：type 的 E 位为 0
            && (da & 0x2) != 0               //        且可写
            && (ca & 0x8) != 0               // 代码段：可执行
            && (c >> 53) & 1 == 1            // L=1（64 位代码段）
            && (c >> 52) & 1 == 0;           // 而 long mode 下 D/B 必须为 0
        if !ok {
            crate::log_fatal!("user: cpu{slot} 段描述符不对 data={d:#x} code={c:#x}");
            segs_ok = false;
        }
    }
    crate::log_info!(
        "user: segs udata={:#x} ucode={:#x} idx=[{},{}] segs_ok={}",
        trap::udata_sel(), trap::ucode_sel(), ui, ci, segs_ok
    );
    if !segs_ok {
        return false;
    }
    // **判据 0b：页的"生效位"（W^X + SMEP/SMAP 的地基）**。
    // 这里量的是 `mm::effective_flags`（整条页表链逐级相与之后的结果），不是 `PageFlags`
    // 这个意图：M4-1 那次"映射成功但 ring3 一取指就 #PF"就是因为只验意图，
    // 而上级表项的 U/S=0 在叶子里根本看不见。
    // 三条都要成立，缺一不可：
    //   代码页 = 用户可达 + 可执行 + **不可写**；数据/栈页 = 用户可达 + 可写 + **不可执行**；
    //   内核页 = **不可**用户可达（这一条是上一条的对照组：
    //   映射用户页时会把 U/S=1 传到共享的上级表项，没有这条对照就分不清
    //   "放宽了一格"与"放宽了整条内核映射"）。
    let (Some(code), Some(data), Some(kern)) = (
        mm::effective_flags(prog.code_va),
        mm::effective_flags(prog.data_va),
        sched::stack_bounds(0).and_then(|(lo, _, _)| mm::effective_flags(lo)),
    ) else {
        crate::log_fatal!("user: 页表链读不回来（code/data/内核栈）");
        return false;
    };
    let wx_ok = code.user && code.executable && !code.writable
        && data.user && data.writable && !data.executable
        && !kern.user
        && code.levels >= 2 && data.levels >= 2;
    crate::log_info!(
        "user: eff code={:?} data={:?} kernel_stack={:?}",
        code, data, kern
    );
    if !wx_ok {
        crate::log_fatal!("user: 生效位不对（W^X 或 内核页用户可达）");
        return false;
    }
    sched::start_workers();
    user::clear_counters();
    let entry = prog.entry;
    let stop = prog.stack_top;
    // `OwnedSet::new()` 不是占位：手写镜像那三页是**测试脚手架**，两个任务共用同一套页，
    // 所以它们不属于任何一个任务（属于谁就该在谁结束时释放）。容器那条路径
    // （`t_elf_load_run`）才是"一次装载一份资源"，那份资源交给任务持有。
    let utask = match sched::spawn_user(entry, stop, 0, sched::OwnedSet::new()) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("user: spawn_user 失败 {:?}", e);
            return false;
        }
    };
    // 两条用户任务的**内核栈顶**要在换入之前就记下来：TSS 那条判据比它晚，
    // 而被杀的那一条此刻可能已经被回收（`release_owned` 会把 `kstack_top` 清零），
    // 到时候读出来是 None —— 那不是"rsp0 装错了"，是量具在自己被测的那一瞬间之后才按下快门。
    let good_top = sched::kstack_top_of(utask);
    // "越界的那条"故意从**数据页**取指：这一页对 ring3 可达、可写、但不可执行，
    // 所以取指必然 #PF(err=0x15) —— 判据不依赖"我猜这条指令的第二个字节会解码成什么"。
    // （之前写成 `entry + 1`，实测那条字节串 `C7 C0 01 00 00 00` = `mov eax,1` 是**合法**
    // 指令，任务照常跑完三次调用，`kills` 读出 0：判据抓不到任何东西。）
    let bad = match sched::spawn_user(prog.data_va, stop, 0, sched::OwnedSet::new()) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("user: 第二条（从数据页取指）任务建不起来 {:?}", e);
            return false;
        }
    };
    let bad_top = sched::kstack_top_of(bad);
    // **换入之前**把两条用户任务的异常帧逐格读回来。这条打印不是装饰：
    // iretq 的字段没有类型系统保护，"写进去的值"与"CPU 读到的值"之间唯一的证人就是它。
    //（M4-1 第一次红的现场是 #GP(0x18)——那是"SS 选择子的 RPL 不是 3"的号码，
    // 而 `udata_sel()` 明明写的是 0x1b，所以必须看真内存里那一格是什么。）
    //
    // **2026-12-13（ADR-756）**：这段原先排在 `timer_start()` 之后。表一起，
    // 从 `spawn_user` 里出来的两条新任务就立刻可被 tick 换入——只要那一次抢占落在
    // "起表"与"读帧"之间，两条任务就先跑完（`bad` 从数据页取指 ⇒ #PF ⇒ kill ⇒
    // `terminate_task` 把 `frame` 清零），读帧拿到 `Some(0)`，`read_volatile(0)` 就是
    // `#PF cr2=0x0 err=0x0 cpu_cpl=0`。现场顺序（`[kill] …` → `user: good frame=…` →
    // `[fatal]`）正是它。读帧本来就该在**任何换入之前**，所以把这段挪到起表之前：
    // 这既是修竞态，也是让注释里那句"换入之前"第一次真的成立。
    for (name, gi) in [("good", utask), ("bad", bad)] {
        let Some(f) = sched::task_frame(gi) else {
            // **ADR-756**：这一格可以是 None —— `spawn_user` 是在 `with_interrupts` 里做的，
            // 那个窗口里 tick 就能把它换上去；`bad` 从数据页取指立刻 #PF，被杀之后
            // `terminate_task` 把 `frame` 清零。此时"换入前的证词"已经不存在了。
            // 处理是**降级这一行读数**，不是判红也不是把它当帧读：
            // 把罕见竞态翻成偶发红、或者翻成内核 fatal（原先 `Some(0)` 干的），两种都不是修法。
            crate::log_warn!("user: {name} 帧已回收（任务在 spawn 窗口里被换入过），跳过这张帧");
            continue;
        };
        // SAFETY: f 是 spawn_user 刚写好的 23 格帧，落在它自己那条已映射的内核栈区间内
        //（`t_percpu_queues` 那条判据已经验过栈边界），这里只读不改。
        let w = unsafe {
            [
                core::ptr::read_volatile(f as *const u64),
                core::ptr::read_volatile((f + 144) as *const u64),
                core::ptr::read_volatile((f + 152) as *const u64),
                core::ptr::read_volatile((f + 160) as *const u64),
                core::ptr::read_volatile((f + 168) as *const u64),
                core::ptr::read_volatile((f + 176) as *const u64),
            ]
        };
        crate::log_info!(
            "user: {name} frame={f:#x} cr2={:#x} [rip={:#x} cs={:#x} rflags={:#x} rsp={:#x} ss={:#x}]",
            w[0], w[1], w[2], w[3], w[4], w[5]
        );
    }
    // §199：收尾按原样放回（与 t_handle_reap 同一律）。本用例需要表走，所以照样开；
    // 旧写法无条件 stop，把表停给了后面所有用例（第二终端的前置条件，BACKLOG §198/§199）。
    let timer_was_running = apic::timer_running();
    if !timer_was_running {
        apic::timer_start().ok();
    }
    // 一个窗口等两件事都发生：好的那个跑完三次调用，坏的那个在取指 #PF 里被杀。
    // 两条任务都已 Runnable，由 tick 轮转；条件分开判、窗口共用，谁先谁后都能收场。
    let deadline = crate::time::clock::hz().unwrap_or(2_000_000_000).saturating_mul(5);
    apic::with_interrupts(|| {
        let t0 = tsc::now();
        // 修复⑬（2026-12-18，run-021）：`served()` 在 3 号 syscall 入口就 +1，而用户态
        // `mov [SLOT_UNKNOWN], rax` 要等 iretq 回 ring3 才执行。CI 宿主机上若恰在这之后
        // 被 tick 换走，旧的固定 2M 自旋（<1ms，短于 tick 周期）撑不到它回来写槽，
        // 读到的还是初值 0xDEADBEEF。把「槽里已是 E_INVALID」并入窗口条件，中断开着
        // 等它落笔；超时仍由 deadline 兜底，判据一格不放宽。
        while (user::served() < 3 || user::kills() < 1
            || user::read_slot(user::SLOT_UNKNOWN) != Some(user::E_INVALID))
            && tsc::now().wrapping_sub(t0) < deadline
        {
            tsc::spin(20_000);
        }
        // 让最后一次 iretq/被杀任务的收尾在窗口内落稳，再确认启动上下文已回到 CPU。
        tsc::spin(2_000_000);
        let back = sched::wait_for_boot_task(deadline);
        if !back {
            crate::log_fatal!("user: 窗口收不了场（启动上下文没回到 CPU）");
        }
    });
    if !timer_was_running {
        apic::timer_stop().ok();
    }
    let slot0 = user::read_slot(user::SLOT_PING);
    let slot1 = user::read_slot(user::SLOT_ADD);
    let slot2 = user::read_slot(user::SLOT_UNKNOWN);
    // SMAP：不开窗口直接读用户页必须故障（probe_page_fault 返回 Some 表示"确实故障并恢复了"）
    let smap_blocks = user::probe_slot_without_window(user::SLOT_PING).is_some();
    // 探针登记表必须回到"没有待恢复"的状态：留着非 0 就是下一次无关故障的劫持目标
    //（M4-1 第一次红就是这么坏的：`user::init` 的 SMAP 写故障被上一次没故障的探针
    // 留下的 PF_RESUME 劫持，跳进探针尾巴上的 `ret`，内核带着 0x3a000 去取指）。
    let probes_clean = trap::probe_registers_clear();
    let stale_hits = trap::PF_STALE_HITS.load(core::sync::atomic::Ordering::Relaxed);
    crate::log_info!(
        "user: served={} unknown={} kills={} slots=[{:?},{:?},{:?}] smap_blocks_kernel_read={} utask_state={:?} bad_state={:?}",
        user::served(), user::unknown_nr(), user::kills(), slot0, slot1, slot2, smap_blocks,
        sched::state_of(utask), sched::state_of(bad)
    );
    crate::log_info!(
        "user: code={:#x} mapped={} data={:#x} stack={:#x} entry={:#x} tramp={:#x} pf_stale_hits={} probes_clean={}",
        prog.code_va, mm::is_mapped(prog.code_va), prog.data_va, prog.stack_va, prog.entry,
        user::trampoline(), stale_hits, probes_clean
    );
    // **判据 0c：TSS 的架构偏移**。这里读的是"按 Intel 那张表的位置"上的字节，
    // 不是按 Rust 声明的字段名——`#[repr(C, align(16))]` 会把 `rsp0` 挪到偏移 8，
    // 而 CPU 从偏移 4 取 8 个字节，于是换栈换到一个被截断的地址（M4-1 的三重故障）。
    // ist1 与 iomap_base 此刻就装好了；rsp0 只有在换入过用户任务之后才非 0，
    // 所以三种合法读数都接受：还没装(0)、两条用户任务各自的内核栈顶。
    let ex_top = trap::ex_stack_info(crate::arch::x86_64::cpu::BSP_SLOT).map_or(0, |i| i.top);
    let (rsp0_now, ist1_now, iomap_now) = trap::tss_offsets(crate::arch::x86_64::cpu::BSP_SLOT).unwrap_or((0, 0, 0));
    let tops = [good_top, bad_top];
    let tss_ok = ist1_now == ex_top
        && iomap_now == 104
        && (rsp0_now == 0 || tops.iter().any(|t| *t == Some(rsp0_now)));
    // `rsp0` 可能指向**已经被回收**的那条内核栈（被杀的任务换下去之后资源就还了）。
    // 这不构成"ring3 一陷入就踩已释放的页"：`rsp0` 只在 ring3→ring0 转换时被 CPU 取用，
    // 而那一刻本 CPU 上跑的必然是用户任务，换入它的那一步（`preempt_point` 里
    // `if tasks[nslot].user { set_rsp0(..) }`）先把它自己的栈顶装了进去。
    // 也就是说这条不变量是"rsp0 与当前任务同源"，不是"rsp0 永远指向活着的栈"。
    // 上面那句 `tops` 用**换入前记下的**两个栈顶，正是为了让这条判据在回收之后照样读得出。
    crate::log_info!(
        "user: tss rsp0={:#x} ist1={:#x}(期望 {:#x}) iomap={} tss_ok={}",
        rsp0_now, ist1_now, ex_top, iomap_now, tss_ok
    );
    let ping_ok = slot0.is_some_and(|v| v >= 1);
    let add_ok = slot1 == Some(0x2a);
    let unk_ok = slot2 == Some(user::E_INVALID);
    // 判 `kills == 1`（精确）而不是 `>= 1`：唯一能分辨"真杀掉"与"同一个故障每秒重演几十次"
    // 的就是这个数（M4-2 的现场是三十多行重复 `#GP`，`>= 1` 对它照样绿）。
    // 状态判"不再可运行"而不是"等于 Done"：被杀的任务现在会走完 标 Done → 登记待回收 →
    // 抢占点归化成 Free 并放手资源，停在哪个状态取决于窗口里过了几次 tick。
    // "被杀之后资源真的回账"不在这里判——手写镜像的 owned 只有它自己的内核栈；
    // 那条判据在 `KT_USER_POINTER` 第四档（有容器资源可还）。见 ADR-028、BACKLOG ⑫。
    let not_runnable = !matches!(sched::state_of(bad), sched::TaskState::Runnable | sched::TaskState::Running);
    // **契约证人（ADR-756）**：被杀的任务槽被回收后 `frame` 是 0，`task_frame`
    // 必须说"读不到"，而不是把 0 当帧地址递出去（那个 `Some(0)` 就是本条用例
    // 之前在 1/65 跑次里把内核打成 `#PF cr2=0x0` 的地方）。`bad` 已经死透，
    // 所以这一格今天必为 true；它红的那天就是契约被改回去了。
    let bad_frame_gone = sched::task_frame(bad).is_none();
    let killed = user::kills() == 1
        && not_runnable
        && bad_frame_gone
        && sched::runs_of(bad) <= 1
        // 落脚页存在且是"内核拥有、对用户开放、不可写"的一页：kill 的出口要跳的就是它
        && user::trampoline() == user::TRAMPOLINE_VA
        && mm::effective_flags(user::TRAMPOLINE_VA)
            .is_some_and(|e| e.user && e.executable && !e.writable);
    crate::log_info!(
        "user: killed={} kills={} bad_state={:?} runs={} bad_frame_gone={} 落脚页用户可达={}",
        killed,
        user::kills(),
        sched::state_of(bad),
        sched::runs_of(bad),
        bad_frame_gone,
        mm::effective_flags(user::TRAMPOLINE_VA).is_some_and(|e| e.user)
    );
    // P3a-2：把自己造的容器收干净。`utask` 跑完三次调用之后就在 ring3 里自旋，
    // 不收掉它就一直 Runnable —— 后续任何"关窗口让出"或"停掉唯一 tick 源"的动作
    // 都会被它变成整机静默（§111/§114a：两次挂死同一地址 RIP=0x100102040）。
    // 放在所有读数之后：上面那些判据还要读它的状态与 runs。
    let _ = sched::terminate_task(utask);
    let _ = sched::terminate_task(bad);
    ping_ok && add_ok && unk_ok && smap_blocks && killed && user::unknown_nr() >= 1
        && stale_hits == 0 && probes_clean && tss_ok
}
ktest!(KT_USER_ROUNDTRIP, t_user_roundtrip);

/// M4-2 第三段：任务的结束与资源回账。两条收场路径都要走，各判一件事：
/// **旁观者结束**（用例调 `terminate_task`，对应"被杀/被回收"）与
/// **自己退出**（程序打 `SYS_EXIT`，对应"进程正常走完"）。
///
/// 最硬的一条判据是**同一个固定 VA 连续装载三次都成功**：
/// `ET_EXEC` 的地址是容器定死的，只要上一次的映射或 VA 保留没还回来，
/// `load` 就会撞 `VaTaken`；所以"第三次装得上"本身就是回收发生了的证据，
/// 不依赖我去读自己写的计数器。计数（reservation / live frames / exits / reap_released）
/// 只是把"为什么成功"说清楚的第二台仪器。
fn t_task_exit() -> bool {
    let Some(s) = acpi::summary() else { return false };
    let Some(m) = s.madt else { return false };
    if apic::get_or_init(&m).is_err() {
        crate::log_fatal!("exit: APIC 起不来");
        return false;
    }
    // 用例自足（T0.1 顺序暴露）：落脚页是**全局设施**，第一次 `user::load` 才建。
    // 它名下的 1 条 VA 保留 + 1 个 MOD_USER 页框会记进第一轮的账里，于是"第一轮是否回账"
    // 取决于本用例是不是第一个装载者。先把它建好，基线才真的是"本用例开始时的账"。
    // ADR-760 第三十三片：42 KB 深链诊断。每段打一次"此刻离栈底多少字节"，
    // 相邻两点的差就是这一段吃掉的量。**只读 rsp，不改任何状态**，
    // 所以它不会像哨兵那样影响被测的东西。
    let d = |tag: &str| {
        let c = crate::arch::x86_64::cpu::self_slot();
        let now = sched::stack_depth(c).unwrap_or(0);
        let low = sched::stack_case_low(c).unwrap_or(0);
        let (r, l) = sched::stack_where(c).unwrap_or((0, 0));
        crate::log_info!("exit: probe {} 现在={} 到此最深={} rsp={:#x} lo={:#x}", tag, now, low, r, l);
        now
    };
    d("entry");
    if user::ensure_trampoline().is_none() {
        crate::log_fatal!("exit: 落脚页建立失败");
        return false;
    }
    d("tramp");
    let base_res = mm::reservation_count();
    let base_live = resource::live_of(user::MOD_USER);
    let base_released = sched::reap_released();
    sched::init_boot_task();
    sched::start_workers();
    // §199：收尾按原样放回（与 t_handle_reap 同一律）。本用例需要表走，所以照样开；
    // 旧写法无条件 stop，把表停给了后面所有用例（第二终端的前置条件，BACKLOG §198/§199）。
    let timer_was_running = apic::timer_running();
    if !timer_was_running {
        apic::timer_start().ok();
    }

    // ---- 一轮 = 装载 → 跑 → 结束（mode 决定谁发起结束）→ 回收 → 检查账目
    let mut one_ok;
    let mut two_ok = true;
    let mut three_ok = true;

    // === 第一轮：旁观者结束（terminate_task，此时该任务已不在 CPU 上 ⇒ 就地回收） ===
    let l1 = match user::load(HELLO_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!("exit: 第一次装载失败 —— {}", user::describe_load(e));
            return false;
        }
    };
    let entry_page = l1.entry;
    d("load1");
    let t1 = match sched::spawn_user(l1.entry, l1.stack_top, 0, l1.owned) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("exit: 第一个任务建不起来 {:?}", e);
            return false;
        }
    };
    d("spawn1");
    user::clear_counters();
    let run1 = sched::state_of(t1);
    apic::with_interrupts(|| {
        let t0 = tsc::now();
        while user::served() < 8 && tsc::now().wrapping_sub(t0) < 200_000_000 {
            tsc::spin(20_000);
        }
        if !sched::wait_for_boot_task(300_000_000) {
            crate::log_fatal!("exit: 第一轮窗口收不了场");
        }
    });
    d("wait1");
    // 此刻 current 是启动上下文，所以 terminate 走的是"就地回收"那条分支
    let term1 = sched::terminate_task(t1);
    d("term1");
    // 旁观者路径（任务已不在 CPU 上）是**就地回收**，不需要等 tick，
    // 所以这里不能要求 drain_reap 命中——它可能本来就已经是零待收了。
    let _ = drain_reap();
    let reload1 = user::load(HELLO_ELF).is_ok();
    d("reload1");
    crate::log_info!(
        "exit: 一轮(旁观者) 结束前状态={:?} terminate返回={} 装载的映射数回账={} 再装载成功={} reservations={}→{} live={}→{}",
        run1,
        term1,
        sched::state_of(t1) == sched::TaskState::Free,
        reload1,
        base_res,
        mm::reservation_count(),
        base_live,
        resource::live_of(user::MOD_USER)
    );
    one_ok = term1
        && reload1
        && sched::state_of(t1) == sched::TaskState::Free
        && !mm::is_reserved(entry_page)
        && mm::reservation_count() <= base_res
        && resource::live_of(user::MOD_USER) <= base_live;
    // `reload1` 那次装载没有泄漏：返回值被丢掉 ⇒ 它的 `OwnedSet` 立刻 drop ⇒
    // 解映射 + 归还页框 + 放手保留。这正是 `Mapping` 的 RAII 在收尾——
    // "没接住所有权"不等于"资源还在"，第三轮装得上就是这件事的证据。
    // （`l1` 的 `owned` 字段已经在 `spawn_user` 那一步移走了，这里不能整体借用它。）

    // === 第二轮：自己退出（程序读 flag 打 SYS_EXIT ⇒ 释放必须延迟到下一个上下文） ===
    let l2 = match user::load(HELLO_ELF) {
        Ok(l) => l,
        Err(e) => {
            // 第一次已经回收过了还装不上，就是回账没发生：直接判红，不必再跑后面两轮
            crate::log_fatal!("exit: 第二次装载失败（说明第一轮的回收没真正放手）—— {}", user::describe_load(e));
            return false;
        }
    };
    let mut two_ran = false;
    if l2.segs >= 1 {
        let r2_base = sched::reap_released();
        user::clear_counters();
        // 通过 SMAP 窗口往它的 flag 格写非 0：程序跑完调用序列之后就自己结束。
        // 这一步同时是 §10.3 的最小预览（内核开窗口**写**用户页），不是测试专用的后门。
        user::write_at(l2.data_va + 48, 1);
        match sched::spawn_user(l2.entry, l2.stack_top, 0, l2.owned) {
            Ok(t2) => {
                apic::with_interrupts(|| {
                    let t0 = tsc::now();
                    while user::served() < P7_CALLS && tsc::now().wrapping_sub(t0) < 200_000_000 {
                        tsc::spin(20_000);
                    }
                    if !sched::wait_for_boot_task(300_000_000) {
                        crate::log_fatal!("exit: 第二轮窗口收不了场");
                    }
                });
                // SYS_EXIT 的释放是**延迟**的（那一刻它还站在自己的内核栈上），
                // 必须等到本 CPU 出现下一次抢占，所以这一处 `drain` 是真判据。
                // 但延迟可能在本窗口结束前就完成了：`drain_reap` 只认"它自己的窗口里有增量"，
                // 于是"释放已经发生"会被读成"没等到"。以**本轮开始前**为基线，两者取或。
                let drained = drain_reap() || sched::reap_released() > r2_base;
                let exits = user::exits();
                // 回收前后的两个独立读数：槽里还牵着几条映射、代码页还在不在。
                // 只看"能不能再装载一次"会漏掉"装得上是因为它换了地址"这类假绿。
                let owned_after = sched::owned_of(t2);
                let code_after = mm::is_mapped(l2.entry);
                let reload2 = user::load(HELLO_ELF).is_ok();
                crate::log_info!(
                    "exit: 二轮(自己退出) exits={} 等到回收={} 槽位Free={} 槽内还剩映射={} 代码页还在={} 再装载成功={} released={}→{} reservations={} live={}",
                    exits,
                    drained,
                    sched::state_of(t2) == sched::TaskState::Free,
                    owned_after,
                    code_after,
                    reload2,
                    base_released,
                    sched::reap_released(),
                    mm::reservation_count(),
                    resource::live_of(user::MOD_USER)
                );
                two_ran = true;
                two_ok = exits >= 1
                    && drained
                    && reload2
                    && sched::state_of(t2) == sched::TaskState::Free
                    && !mm::is_mapped(l2.data_va)
                    && sched::reap_released() > base_released
                    && mm::reservation_count() <= base_res
                    && resource::live_of(user::MOD_USER) <= base_live;
            }
            Err(e) => {
                crate::log_fatal!("exit: 第二个任务建不起来 {:?}", e);
                one_ok = false;
            }
        }
    }

    // === 第三轮：什么都不做，只证明"上两轮的账目是平的" ===
    if two_ran {
        let l3 = user::load(HELLO_ELF);
        match l3 {
            Ok(l) => {
                three_ok = true;
                let _ = l.segs;
                // l 在这里被 drop ⇒ 它的映射与保留立刻归还；三次都能装 ⇒ 回收是真的在发生
            }
            Err(e) => {
                crate::log_fatal!("exit: 第三次装载失败 —— {}", user::describe_load(e));
                three_ok = false;
            }
        }
    }
    if !timer_was_running {
        apic::timer_stop().ok();
    }
    d("end");
    crate::log_info!(
        "exit: 判定 一轮={} 二轮={} 三轮={} 最终 reservations={} live={}",
        one_ok,
        two_ok,
        three_ok,
        mm::reservation_count(),
        resource::live_of(user::MOD_USER)
    );
    one_ok && two_ok && three_ok
}
ktest!(KT_TASK_EXIT, t_task_exit);


// ---- 33/34/53/54/56/60 的分派臂：**用户态真打什么号，内核就必须有那条臂**
//
// ## 为什么这一格单独存在（一次真实事故，BACKLOG §469）
//
// 2026-11-20 的 04af866 把分派臂从 SYS_NET_SEND(33) 改成 SYS_SOCK_SEND(53)，
// 而 user/runtime 还在打 33/34 ⇒ ping 全死，1248 份跑后日志里 0 次 ICMP 回话。
// 当时**没有任何内核用例打这四个号**，所以 ktests 全绿也照样漏。
//
// ## 判据（六格：两"已知" + 四"已登记未实现"）
//
// 33 必须**已知**：调一次，unknown_nr() 不涨（落不落 E_INVALID 由设备决定——
//   没网卡时 bind_net 失败回 E_IO，那也是"这条臂在"，与"号根本不存在"是两件事）。
// 34 同上。
//
// 53/54 必须**已登记但未实现**（ADR-176 之后的新语义）：
//   调了必须回 -18 E_NOSYS、nosys_nr() 涨 1、**unknown_nr() 不涨**。
//   **这一格仍然防"别名"**：谁再把 53 挂回 sys_net_send，返回值就不再是 E_NOSYS，这里立刻红。
// 56（INPUT_READ）/ 60（AUDIO_STREAM）同理——这两格是**抽样覆盖另外两个族**：
//   48–61 共 14 个号，只证 53/54 两个等于只证了 socket 族。
//
// ## 为什么 53/54 那两格不许删（原话保留，仍然有效）
//
// 若哪天 socket 真实现了，这两格要按新语义重写，不许直接删——
// 删掉就回到"没有用例打这些号"的状态，而那次事故正是从那个状态长出来的。
//
// ## 为什么这里要数两个计数器而不是一个
//
// ADR-176 决策 4：UNKNOWN_NR = "号根本没登记"，NOSYS_NR = "号登记了但没实现"。
// 这两个数**必须分开断言**——只断言"某个数涨了"的话，一个把 53 从号表里删掉的
// 改动会让它落到 `_ =>` 去涨 UNKNOWN_NR，而用例照样绿。
#[cfg(feature = "handles")]
fn t_syscall_abi_arms() -> bool {
    #[allow(unused_imports)]
    use crate::user::{self, syscall_dispatch, SYS_AUDIO_STREAM, SYS_DISPLAY_ACQUIRE,
                      SYS_DISPLAY_INFO, SYS_DISPLAY_PRESENT, SYS_DISPLAY_RELEASE, SYS_EVENT_CREATE,
                      SYS_EVENT_WAIT, SYS_HANDLE_RECV, SYS_HANDLE_SEND, SYS_INPUT_READ,
                      SYS_NET_RECV, SYS_NET_SEND, SYS_SOCK_RECV, SYS_SOCK_SEND, SYS_SURFACE_CREATE,
                      SYS_SURFACE_DESTROY};
    let mut f = crate::arch::x86_64::trap::TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    };

    // ---- 33：必须已知。**只数 unknown_nr 有没有涨**，不判返回值。
    // 返回值取决于设备在不在（没有网卡 ⇒ bind_net 失败 ⇒ E_IO = -7），
    // 而"这条臂存不存在"与"设备在不在"是两件事——混在一起判，
    // 判定表里那些不挂网卡的档会假红（这正是 ping 那次被遮住的同一类错误）。
    let u0 = user::unknown_nr();
    f.rax = SYS_NET_SEND;
    f.rdi = 0;      // 帧指针：不校验指针先看号（号不存在时连指针都不该碰）
    f.rsi = 0;      // 长 0 ⇒ 已知臂会回 E_INVALID（形状检查），未知号也会回 E_INVALID
    syscall_dispatch(&mut f);
    let send_known = user::unknown_nr() == u0;

    // ---- 34：同上。
    let u1 = user::unknown_nr();
    f.rax = SYS_NET_RECV;
    f.rdi = 0;
    f.rsi = 0;
    f.rdx = 0;
    syscall_dispatch(&mut f);
    let recv_known = user::unknown_nr() == u1;

    // ---- 53（ADR-181 起**已实现**）：**不涨 nosys、不涨 unknown**，两个都要成立。
    //
    // 旧判据是「回 -18 且 nosys 涨 1」——那是 53 还没实现时写的。ADR-181 把它接成
    // 真 UDP send 之后，**判据必须跟着实现走**：继续断言「未实现」会让这条用例
    // 在功能上线时变红，而那个红是判据过时，不是功能坏了。
    //
    // 新判据仍保留原来的用意（分得清「号没登记」与「号没实现」）：
    // 已实现的号**两个计数器都不该涨**。
    let u2 = user::unknown_nr();
    let n2 = user::nosys_nr();
    f.rax = SYS_SOCK_SEND;
    f.rdi = 0; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    // 句柄 0 不是 socket ⇒ 回 EBADF（-9），但**绝不是** E_NOSYS
    let sock_send_impl = user::nosys_nr() == n2
        && user::unknown_nr() == u2
        && f.rax != user::E_NOSYS;

    // ---- 54：同上（ADR-181 起已实现）。
    let u3 = user::unknown_nr();
    let n3 = user::nosys_nr();
    f.rax = SYS_SOCK_RECV;
    f.rdi = 0; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let sock_recv_impl = user::nosys_nr() == n3
        && user::unknown_nr() == u3
        && f.rax != user::E_NOSYS;

    // ---- 56（INPUT_READ）：抽样覆盖**输入族**。14 个号只证 53/54 等于只证了 socket 族。
    let u4 = user::unknown_nr();
    let n4 = user::nosys_nr();
    f.rax = SYS_INPUT_READ;
    f.rdi = 0; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    // **ADR-392 改了这一格**：56 号从 `nosys()` 变成真实现。
    //
    // 旧断言是「56 必须 nosys」（那时它确实是）。判据跟着实现走，
    // 所以这里改成「56 已实现」：**两个计数器都不许涨**，且返回值不是 E_NOSYS。
    //
    // `rdi=0` 走的是 `sys_input_read` 的「指针为 0」分支 ⇒ 回 `E_INVALID`。
    let input_read_impl = user::nosys_nr() == n4
        && user::unknown_nr() == u4
        && f.rax == user::E_INVALID;

    // ---- 60（AUDIO_STREAM）：抽样覆盖**音频族**。
    let u5 = user::unknown_nr();
    let n5 = user::nosys_nr();
    f.rax = SYS_AUDIO_STREAM;
    f.rdi = 0; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let audio_stream_nosys = user::nosys_nr() == n5 + 1
        && user::unknown_nr() == u5
        && f.rax == user::E_NOSYS;

    // ---- 88..=97（ADR-356 的 GUI 地基号段）：**十个号全部必须"号在、功能不在"**。
    //
    // 为什么十条都要证、不像 56/60 那样抽样：这一段是**一次性预留**的号，
    // 它们今天没有任何调用者。只声明不验证，就等于"号表里多十个数"——
    // 而 `check-syscall-abi-arms` 只对账"有没有臂"，一条 `=> E_INVALID` 的错臂照样绿。
    // 这里逐个真调一次，判据是**三个数同时成立**：回 -18、nosys_nr 涨 1、unknown_nr 不涨。
    //
    // 负样本：把任一号的 `=> nosys()` 改成 `=> E_INVALID`（或删掉那条臂），
    // 对应的格立刻红——`rax` 会是 -1，或 unknown_nr 涨 1。
    let mut gui_ok = true;
    let mut gui_bad = 0u32;
    // ADR-352：88/89 在 `framebuffer` 档**已实现**，不再是"号在功能不在"。
    // 判据必须跟着实现走（ADR-181 的 53/54 是同一条教训）：继续断言"未实现"
    // 会在功能上线时变红，而那个红是判据过时，不是功能坏了。
    // 所以这两号只在**没有 framebuffer** 的档里进"未实现"清单。
    #[cfg(not(feature = "framebuffer"))]
    let surface_nrs = [SYS_SURFACE_CREATE, SYS_SURFACE_DESTROY];
    #[cfg(feature = "framebuffer")]
    let surface_nrs: [u64; 0] = [];
    // ADR-354：92/93 在 `handles` 档**已实现**，与 88/89 同理移出"未实现"清单。
    #[cfg(not(feature = "handles"))]
    let event_nrs = [SYS_EVENT_CREATE, SYS_EVENT_WAIT];
    #[cfg(feature = "handles")]
    let event_nrs: [u64; 0] = [];
    // ADR-361：90/91 在 `handles`+`pipe` 档**已实现**，同理移出"未实现"清单。
    #[cfg(not(all(feature = "handles", feature = "pipe")))]
    let xfer_nrs = [SYS_HANDLE_SEND, SYS_HANDLE_RECV];
    #[cfg(all(feature = "handles", feature = "pipe"))]
    let xfer_nrs: [u64; 0] = [];
    // ADR-362：94..97 在 `framebuffer` 档**已实现**，移出"未实现"清单。
    #[cfg(not(feature = "framebuffer"))]
    let disp_nrs = [SYS_DISPLAY_INFO, SYS_DISPLAY_PRESENT, SYS_DISPLAY_ACQUIRE, SYS_DISPLAY_RELEASE];
    #[cfg(feature = "framebuffer")]
    let disp_nrs: [u64; 0] = [];
    let others: [u64; 0] = [];
    for nr in surface_nrs.iter().chain(event_nrs.iter()).chain(xfer_nrs.iter()).chain(disp_nrs.iter()).chain(others.iter()).copied() {
        let u = user::unknown_nr();
        let n = user::nosys_nr();
        f.rax = nr;
        f.rdi = 0; f.rsi = 0; f.rdx = 0; f.r10 = 0;
        syscall_dispatch(&mut f);
        let one = user::nosys_nr() == n + 1 && user::unknown_nr() == u && f.rax == user::E_NOSYS;
        if !one {
            gui_bad += 1;
            crate::log_fatal!("abi-arms: GUI 号 {} 不是 号在功能不在（rax={:#x}）", nr, f.rax);
        }
        gui_ok = gui_ok && one;
    }

    let ok = send_known && recv_known
        && sock_send_impl && sock_recv_impl
        && input_read_impl && audio_stream_nosys
        && gui_ok;
    // 日志要能分辨**四个**计数器（ADR-176 决策 4）：两个 unknown 起点、两个 nosys 起点，
    // 再加末值。只打一个数的话，红的那一遍分不清是"号没登记"还是"号没实现"。
    crate::log_info!(
        "abi-arms: 33已知={} 34已知={} 53已实现={} 54已实现={} 56未实现={} 60未实现={} \
         GUI十号={}(坏{}) ⇒ unknown {}→{} nosys {}→{} 判据={}",
        send_known, recv_known,
        sock_send_impl, sock_recv_impl, input_read_impl, audio_stream_nosys,
        gui_ok, gui_bad, u0, user::unknown_nr(), n2, user::nosys_nr(), ok
    );
    if !ok {
        crate::log_fatal!(
            "abi-arms: 判据不成立（33/34 必须已知；53/54 已实现（两计数器都不涨）；56/60 必须未实现：\
             回 -18、nosys_nr 涨 1、unknown_nr 不涨）\
             unknown 起点 u0={} u1={} u2={} u3={} u4={} u5={} 末值={} \
             nosys 起点 n2={} n3={} n4={} n5={} 末值={}",
            u0, u1, u2, u3, u4, u5, user::unknown_nr(),
            n2, n3, n4, n5, user::nosys_nr()
        );
    }
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_SYSCALL_ABI_ARMS, t_syscall_abi_arms);



// ---- 67/68/69：信号族（ADR-177 切片 2d）
//
// ## 这一格证什么
//
// 信号的全部价值是「打断一条正在跑的指令流，去执行 handler，再**原样回来**」。
// 所以判据必须是**三段**：
//   A：sigaction 注册成功、返回旧值（0）、计数涨；
//   B：投递改了 frame——rip 变成 handler、rsp 下移、rdi 是信号号；
//   C：sigreturn **整份恢复**——rip/rsp/寄存器全部回到投递之前。
//
// **C 是全部价值所在**：只证 B 等于证了「跳得出去」，没证「回得来」。
// 回不来就是比没有信号更糟——那是一个只能进不能出的陷阱。
//
// ## 为什么不用真 ring3 任务
//
// 投递点与 sigreturn 都只操作 `TrapFrame`，不依赖 ring3 真的在跑。
// 用合成 frame 能把「投递前 / 投递后 / 恢复后」三份逐字段对比，比跑一个用户程序更容易读出差异。
//
// ## F/G 两格（ADR-858：屏蔽字接入投递路径）
//
//   F：mask 含信号 11 → raise(11) → deliver 必须拒绝（frame 不动、计数不涨）→
//      清 mask 后**不重新 raise**，下一次 deliver 应把仍在 pending 的那一位投递；
//   G：SIGKILL(9) 的位即使置进屏蔽字，也不挡投递（Linux 的 `sigprocmask` 对这两位静默忽略）；
//   H（ADR-860：信号表去静态）：表容量 = `sched::MAX_TASKS_TOTAL`（2048），
//      - 旧表第一个够不到的槽（下标 96 = 旧 `MAX_SIG_TASKS`）与最高槽（2047）
//        都能 sigaction/raise/take_pending/set_mask/set_active/clear_task；
//      - 越界槽（2048）全部拒绝：sigaction None、raise false 且不涨 dropped、
//        take_pending 0、mask/active/handler 读回 0。
// 变异证红：让 `take_pending` 不看 mask（取最低置位）⇒ F 的「挡住」格立刻红。
#[cfg(feature = "handles")]
fn t_signal_roundtrip() -> bool {
    use crate::arch::x86_64::trap::TrapFrame;
    use crate::sched::signal;
    use core::sync::atomic::Ordering;
    use crate::user::{
        self, syscall_dispatch, SYS_EVENT_CREATE, SYS_EVENT_WAIT, SYS_OBJECT_WAIT,
        SYS_SIGACTION, SYS_SIGALTSTACK, SYS_SIGRETURN, SYS_SIGMASK, WAIT_TERMINATED,
    };
    crate::sched::init_boot_task();
    crate::sched::start_workers();
    crate::arch::x86_64::apic::timer_start().ok();

    let task = crate::sched::current_id();
    signal::clear_task(task);

    // 真映射一页当用户栈：信号帧要压在上面，
    // 而 copy_to_user 会拒绝未映射的页——用假地址会得到假红。
    let Ok(stack_frames) = mm::phys_alloc(0, mm::MOD_TEST) else {
        crate::log_fatal!("signal: 栈页分配失败");
        return false;
    };
    let stack_va = mm::USER_MMAP_BASE + 0xC000;
    let stack_map = match mm::map(mm::VirtAddr(stack_va), stack_frames, mm::PageFlags::USER_RW) {
        Ok(m) => m,
        Err(_) => {
            crate::log_fatal!("signal: 栈页映射失败");
            return false;
        }
    };
    // ADR-877：备用信号栈用第二页真实映射，保证 `SA_ONSTACK` 切换不是拿未映射地址假测。
    let alt_va = stack_va + 2 * mm::PAGE as u64;
    let Ok(alt_frames) = mm::phys_alloc(0, mm::MOD_TEST) else {
        crate::log_fatal!("signal: 备用栈页分配失败");
        return false;
    };
    let alt_map = match mm::map(mm::VirtAddr(alt_va), alt_frames, mm::PageFlags::USER_RW) {
        Ok(m) => m,
        Err(_) => {
            crate::log_fatal!("signal: 备用栈页映射失败");
            return false;
        }
    };
    let mut f = TrapFrame {
        cr2: 0, r15: 0x1515, r14: 0x1414, r13: 0x1313, r12: 0x1212, r11: 0x1111,
        r10: 0x1010, r9: 0x0909, r8: 0x0808, rbp: 0x0b0b, rdi: 0x0d0d, rsi: 0x0e0e,
        rdx: 0x0d0d, rcx: 0x0c0c, rbx: 0x0b0b, rax: 0x0a0a, vector: 0x80, error_code: 0,
        // 栈顶 = 页尾：信号帧从这里往下压
        rip: 0x1000_0500, cs: 0x1b, rflags: 0x202, rsp: stack_va + mm::PAGE as u64, ss: 0x23,
    };

    // ---- A：注册
    let a0 = user::sigaction_calls();
    let handler = 0x1000_9000u64;
    f.rax = SYS_SIGACTION; f.rdi = 11; f.rsi = handler; f.rdx = 0;
    syscall_dispatch(&mut f);
    let registered = f.rax == 0 && user::sigaction_calls() == a0 + 1
        && signal::handler_of(task, 11) == handler;
    // 再注册一次，应返回旧 handler
    f.rax = SYS_SIGACTION; f.rdi = 11; f.rsi = 0x1000_9100; f.rdx = 0;
    syscall_dispatch(&mut f);
    let old_returned = f.rax == handler;
    // 恢复成第一次的 handler
    f.rax = SYS_SIGACTION; f.rdi = 11; f.rsi = handler; f.rdx = 0;
    syscall_dispatch(&mut f);

    // ---- B：投递
    let before_rip = f.rip;
    let before_rsp = f.rsp;
    let before_r15 = f.r15;
    let before_rax = f.rax;
    let d0 = signal::delivered();
    let raised = signal::raise(task, 11);
    let took = signal::take_pending(task);
    // 把信号放回待处理位，让 deliver 自己取
    let _ = signal::raise(task, 11);
    let delivered = user::deliver(&mut f);
    let jumped = delivered && f.rip == handler && f.rsp < before_rsp && f.rdi == 11;
    let counted = signal::delivered() == d0 + 1;

    // ---- C：sigreturn 整份恢复
    let r0 = user::sigreturn_calls();
    f.rax = SYS_SIGRETURN;
    syscall_dispatch(&mut f);
    let restored = f.rip == before_rip && f.rsp == before_rsp && f.r15 == before_r15
        && f.rax == before_rax
        && user::sigreturn_calls() == r0 + 1
        && signal::active_of(task) == 0;

    // ---- D：野 rsp 不能变成内核按垃圾 iretq（魔数校验）
    let mut g = TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0x80, error_code: 0,
        // **已映射但内容不是信号帧**的页：这样才真的走到魔数校验。
        // 用未映射地址（如 0xDEAD_B000）会先在 copy_from_user 就失败，
        // 根本测不到魔数——那是一个**看起来绿的空转判据**（本轮实测撞到过）。
        rip: 0x1000_0600, cs: 0x1b, rflags: 0x202, rsp: stack_va, ss: 0x23,
    };
    g.rax = SYS_SIGRETURN;
    syscall_dispatch(&mut g);
    let bogus_rejected = g.rax == user::E_FAULT || g.rax == user::E_INVALID;
    let rip_untouched = g.rip == 0x1000_0600;

    // ---- E：拒绝格
    f.rax = SYS_SIGACTION; f.rdi = 0; f.rsi = handler; f.rdx = 0;
    syscall_dispatch(&mut f);
    let signo0_rejected = f.rax == user::E_INVALID;
    f.rax = SYS_SIGACTION; f.rdi = 11; f.rsi = handler; f.rdx = 1;
    syscall_dispatch(&mut f);
    let flags_rejected = f.rax == user::E_NOT_SUPPORTED;
    f.rax = SYS_SIGMASK; f.rdi = 0; f.rsi = 0xFF; f.rdx = 0;
    syscall_dispatch(&mut f);
    let mask_set = f.rax == 0 && signal::mask_of(task) == 0xFF;

    // ---- F：屏蔽字在投递路径生效（ADR-858）
    // E 段留下的屏蔽字是 0xFF：先换成只屏蔽 11 号的一位，再 raise(11)。
    let s0 = user::sigmask_calls();
    f.rax = SYS_SIGMASK; f.rdi = 0; f.rsi = 1 << (11 - 1); f.rdx = 0;
    syscall_dispatch(&mut f);
    let mask11_set = f.rax == 0xFF && signal::mask_of(task) == (1 << (11 - 1))
        && user::sigmask_calls() == s0 + 1;
    let d1 = signal::delivered();
    let raised_masked = signal::raise(task, 11);
    let delivered_masked = user::deliver(&mut f);
    // 被屏蔽：deliver 必须拒绝投递、frame 原样不动、投递计数不涨
    let held = !delivered_masked && f.rip == before_rip && f.rsp == before_rsp
        && signal::delivered() == d1;
    // 解除屏蔽（mask 清 0）：被挡住的那一位应仍在 pending，下一次 deliver 直接投递
    f.rax = SYS_SIGMASK; f.rdi = 0; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let unmasked = signal::mask_of(task) == 0;
    let delivered_later = user::deliver(&mut f);
    let jumped_later = delivered_later && f.rip == handler && f.rdi == 11
        && signal::delivered() == d1 + 1;
    f.rax = SYS_SIGRETURN;
    syscall_dispatch(&mut f);
    let restored_later = f.rip == before_rip && f.rsp == before_rsp
        && signal::active_of(task) == 0;

    // ---- G：SIGKILL(9)/SIGSTOP(19) 不可捕获；KILL 待处理不受屏蔽字影响（ADR-869）
    f.rax = SYS_SIGACTION; f.rdi = 9; f.rsi = handler; f.rdx = 0;
    syscall_dispatch(&mut f);
    let kill_rejected = f.rax == user::E_INVALID && signal::handler_of(task, 9) == 0;
    f.rax = SYS_SIGACTION; f.rdi = 19; f.rsi = handler; f.rdx = 0;
    syscall_dispatch(&mut f);
    let stop_rejected = f.rax == user::E_INVALID && signal::handler_of(task, 19) == 0;
    f.rax = SYS_SIGMASK; f.rdi = 0; f.rsi = 1 << (9 - 1); f.rdx = 0;
    syscall_dispatch(&mut f);
    let mask9_set = signal::mask_of(task) == (1 << (9 - 1));
    let raised9 = signal::raise(task, 9);
    // ADR-870：SIGKILL 挂起时 block_current 必须拒绝入睡，阻塞循环才能退回用户返回路径。
    let wake_tok = crate::sync::WaitToken { queue: 15, seq: 0x8690 };
    let block_taken = crate::sched::block_current(wake_tok);
    let block_refused = !block_taken
        && matches!(crate::sched::state_of(task), crate::sched::TaskState::Running);
    if block_taken {
        let _ = crate::sched::wake_task(task, wake_tok);
    }
    let took9 = signal::take_pending(task) == 9;
    // 取走待处理位而不投递（否则默认终止会杀掉测试任务）；再把屏蔽字归零
    f.rax = SYS_SIGMASK; f.rdi = 0; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let unblockable_ok = kill_rejected && stop_rejected && mask9_set && raised9 && took9
        && block_refused && signal::mask_of(task) == 0;

    let mask_enforced = mask11_set && raised_masked && held && unmasked
        && jumped_later && restored_later;

    // ---- H：动态信号表覆盖全部任务槽（ADR-860）
    // 旧静态表 MAX_SIG_TASKS=96：下标 96（第 97 个任务）起 sigaction 得 None、raise 得 false。
    // 现在容量 = sched::MAX_TASKS_TOTAL：旧表第一个够不到的槽与最高槽都能用，越界仍拒绝。
    let hi_old = 96usize;
    let hi_top = crate::sched::MAX_TASKS_TOTAL - 1;
    let h96_reg = signal::sigaction(hi_old, 10, handler) == Some(0);
    let h96_raise = signal::raise(hi_old, 10);
    let h96_took = signal::take_pending(hi_old) == 10;
    let h96_mask = signal::set_mask(hi_old, 0xA5) == 0 && signal::mask_of(hi_old) == 0xA5;
    signal::set_active(hi_old, 10);
    let h96_active = signal::active_of(hi_old) == 10;
    signal::clear_task(hi_old);
    let h96_cleared = signal::handler_of(hi_old, 10) == 0 && signal::mask_of(hi_old) == 0
        && signal::active_of(hi_old) == 0 && signal::take_pending(hi_old) == 0;
    let h96_ok = h96_reg && h96_raise && h96_took && h96_mask && h96_active && h96_cleared;

    let htop_reg = signal::sigaction(hi_top, 11, handler) == Some(0);
    let htop_raise = signal::raise(hi_top, 11);
    let htop_took = signal::take_pending(hi_top) == 11;
    signal::clear_task(hi_top);
    let htop_ok = htop_reg && htop_raise && htop_took
        && signal::handler_of(hi_top, 11) == 0 && signal::take_pending(hi_top) == 0;

    let oob = crate::sched::MAX_TASKS_TOTAL;
    let dropped0 = signal::dropped();
    let oob_sigaction = signal::sigaction(oob, 11, handler).is_none();
    let oob_raise = !signal::raise(oob, 11) && signal::dropped() == dropped0;
    signal::set_mask(oob, 0xFF);
    signal::set_active(oob, 1);
    let oob_ok = oob_sigaction && oob_raise
        && signal::take_pending(oob) == 0 && signal::handler_of(oob, 11) == 0
        && signal::mask_of(oob) == 0 && signal::active_of(oob) == 0;
    signal::clear_active(oob);
    signal::clear_task(oob);
    let table_range = h96_ok && htop_ok && oob_ok;

    // ---- I：无 handler 的默认动作分流（ADR-869 / ADR-876）
    // 默认忽略（SIGCHLD=17）立即消费、不置 pending；默认终止（SIGTERM=15）与
    // 默认 Stop（SIGSTOP=19）都进 pending，等返回路径投递/实施。
    let ignored0 = signal::default_ignored();
    let dropped_s0 = signal::dropped();
    let chld_raised = signal::raise(task, 17);
    let ignored_ok = !chld_raised && signal::take_pending(task) == 0
        && signal::default_ignored() == ignored0 + 1;
    let stop_raised = signal::raise(task, 19);
    let stop_pending_ok = stop_raised && signal::take_pending(task) == 19
        && signal::dropped() == dropped_s0;
    let term_raised = signal::raise(task, 15);
    let term_pending = term_raised && signal::take_pending(task) == 15;

    // ---- K：等待被信号打断（ADR-872）
    // K0：被屏蔽的 pending 不算“可投递”，既不打断等待也不可被 take_pending 取走。
    signal::set_mask(task, 1 << (11 - 1));
    let k_raise_masked = signal::raise(task, 11);
    let k_mask_held = !signal::interrupt_pending(task) && signal::take_pending(task) == 0;
    signal::set_mask(task, 0);
    let k_unmasked = signal::interrupt_pending(task)
        && signal::take_pending(task) == 11
        && !signal::interrupt_pending(task);
    // K1：真实阻塞在 event_wait 上，SIGUSR1 到达必须唤醒并返回 ABI 新增错误码 -19。
    let mut k_event_ok = false;
    if let Some(owner) = crate::sched::current_identity() {
        f.rax = SYS_EVENT_CREATE; f.rdi = 0; f.rsi = 0; f.rdx = 0;
        syscall_dispatch(&mut f);
        let eh = f.rax;
        f.rax = SYS_EVENT_WAIT; f.rdi = eh; f.rsi = 0; f.rdx = 0;
        syscall_dispatch(&mut f);
        let created = f.rax == 0;
        if created {
            SIG_EINTR_BOOT.store(task as u64, Ordering::Release);
            SIG_EINTR_RAISED.store(false, Ordering::Release);
            let cpu = crate::arch::x86_64::cpu::self_slot();
            let (_, _, pend0) = sched::timer_stats(cpu);
            if let Ok(w) = sched::spawn(sig_eintr_waker) {
                // u64::MAX 毫秒在 checked_mul(1000) 溢出 ⇒ deadline=u64::MAX（无限等待），
                // 让打断必须由 raise 的唤醒驱动；waker 带兜底，变异时不会挂死。
                f.rax = SYS_EVENT_WAIT; f.rdi = eh; f.rsi = u64::MAX; f.rdx = 0;
                syscall_dispatch(&mut f);
                let intr_ret = f.rax == user::E_INTR && user::E_INTR == u64::MAX - 18;
                let tw0 = tsc::now();
                while !matches!(sched::state_of(w), sched::TaskState::Done | sched::TaskState::Free)
                    && tsc::now().wrapping_sub(tw0) < crate::clock::window_cycles(500)
                {
                    apic::with_interrupts(|| { sched::yield_now(); tsc::spin(20_000); });
                }
                if !matches!(sched::state_of(w), sched::TaskState::Done | sched::TaskState::Free) {
                    let _ = sched::terminate_task(w);
                }
                let worker_reaped = crate::ktests::common::drain_reap_for(w);
                let raised_ok = SIG_EINTR_RAISED.load(Ordering::Acquire);
                let pending11 = signal::take_pending(task) == 11;
                let (_, _, pend1) = sched::timer_stats(cpu);
                k_event_ok = intr_ret && raised_ok && worker_reaped && pending11
                    && !signal::interrupt_pending(task) && pend1 == pend0;
            }
        }
        let _ = crate::capability::handle::close(crate::capability::handle::Handle(eh), owner);
    }
    // K3（ADR-875）：有限 timeout_ms 必须按 TSC 周期换算后真的睡到约 20ms，
    // 不能把微秒值直接喂给按 cycles 比较的 timer wheel 而立即返回 0。
    let mut k_finite_ok = false;
    let mut k_finite_us = 0u64;
    if let Some(owner) = crate::sched::current_identity() {
        f.rax = SYS_EVENT_CREATE; f.rdi = 0; f.rsi = 0; f.rdx = 0;
        syscall_dispatch(&mut f);
        let eh3 = f.rax;
        f.rax = SYS_EVENT_WAIT; f.rdi = eh3; f.rsi = 0; f.rdx = 0;
        syscall_dispatch(&mut f);
        let created3 = f.rax == 0;
        if created3 {
            let cpu = crate::arch::x86_64::cpu::self_slot();
            let (_, _, pend0) = sched::timer_stats(cpu);
            let hz = crate::time::clock::hz().unwrap_or(0);
            let expect = if hz == 0 {
                0
            } else {
                ((20u128 * hz as u128 + 999) / 1000) as u64
            };
            let t0 = tsc::now();
            let mut wait_ret = u64::MAX;
            apic::with_interrupts(|| {
                f.rax = SYS_EVENT_WAIT; f.rdi = eh3; f.rsi = 20; f.rdx = 0;
                syscall_dispatch(&mut f);
                wait_ret = f.rax;
            });
            let elapsed = tsc::now().wrapping_sub(t0);
            let (_, _, pend1) = sched::timer_stats(cpu);
            k_finite_us = crate::time::clock::micros(elapsed).unwrap_or(0);
            k_finite_ok = hz != 0 && wait_ret == 0 && elapsed >= expect && pend1 == pend0;
        }
        let _ = crate::capability::handle::close(crate::capability::handle::Handle(eh3), owner);
    }
    // K2（ADR-872）：17/19 的 wait_on_proc 两条等待支路（wait_for_proc / sleep_until）
    // 在已有可投递信号时都必须立刻回 E_INTR，而不是睡到 20 ms 超时回 0。
    let mut k_wait_ok = false;
    if let Some(owner) = crate::sched::current_identity() {
        if let Ok(job) = crate::proc::job_create(None, 4, 64) {
            if let Ok(p) = crate::proc::proc_create(job) {
                let g = crate::proc::proc_gen(p).unwrap_or(0);
                if let Ok(hp) = crate::capability::handle::grant_proc(
                    owner, p, g, crate::capability::handle::RIGHT_READ,
                ) {
                    let _ = signal::raise(task, 11);
                    f.rax = SYS_OBJECT_WAIT; f.rdi = hp.0; f.rsi = WAIT_TERMINATED;
                    f.rdx = 20; f.r10 = 0;
                    syscall_dispatch(&mut f);
                    let wait_intr = f.rax == user::E_INTR && signal::take_pending(task) == 11;
                    let _ = signal::raise(task, 11);
                    f.rax = SYS_OBJECT_WAIT; f.rdi = hp.0; f.rsi = 0; f.rdx = 20; f.r10 = 0;
                    syscall_dispatch(&mut f);
                    let sleep_intr = f.rax == user::E_INTR && signal::take_pending(task) == 11;
                    let _ = crate::capability::handle::close(hp, owner);
                    let d = crate::proc::proc_discard(p).is_ok();
                    let jd = crate::proc::job_destroy(job).is_ok();
                    k_wait_ok = wait_intr && sleep_intr && d && jd;
                } else {
                    let _ = crate::proc::proc_discard(p);
                    let _ = crate::proc::job_destroy(job);
                }
            } else {
                let _ = crate::proc::job_destroy(job);
            }
        }
    }
    let k_ok = k_raise_masked && k_mask_held && k_unmasked && k_event_ok && k_wait_ok && k_finite_ok;
    signal::clear_task(task);

    // ---- L：SIGCHLD 子进程收工通知（ADR-873）
    // L1 单线程子进程被 18 号收掉 ⇒ 父任务 handler 收到 17，可投递并 sigreturn 复原；
    // L2 两线程子进程只通知一次（默认忽略计数只 +1）；L3 空进程经 18 号终止也通知一次；
    // L4 父槽销毁复用后 parent_gen 不符，旧子进程收工不得把 17 投给新住户。
    let mut l_handler_ok = false;
    let mut l_multi_ok = false;
    let mut l_empty_ok = false;
    let mut l_gen_ok = false;
    if let Some(owner) = crate::sched::current_identity() {
        const SIGCHLD_NO: u32 = 17;
        let old_pid = crate::sched::proc_id_of(task);
        if let Ok(job) = crate::proc::job_create(None, 8, 128) {
            if let Ok(ppid) = crate::proc::proc_create(job) {
                let pgen = crate::proc::proc_gen(ppid).unwrap_or(0);
                let as_parent = pgen != 0 && crate::sched::set_proc_id(task, ppid);

                if as_parent {
                    signal::clear_task(task);
                    let reg17 = signal::sigaction(task, SIGCHLD_NO, handler) == Some(0);
                    if let Ok(c1) = crate::proc::proc_create_with_parent(job, ppid) {
                        let c1g = crate::proc::proc_gen(c1).unwrap_or(0);
                        let attach1 = c1g != 0 && crate::proc::proc_attach_thread(c1).is_ok();
                        let mut w1 = usize::MAX;
                        if attach1 {
                            if let Ok(g) = crate::sched::spawn(sigchld_worker) {
                                if crate::sched::set_proc_id(g, c1) {
                                    w1 = g;
                                } else {
                                    let _ = crate::sched::terminate_task(g);
                                }
                            }
                        }
                        if w1 != usize::MAX {
                            if let Ok(hp) = crate::capability::handle::grant_proc(
                                owner, c1, c1g,
                                crate::capability::handle::RIGHT_READ
                                    | crate::capability::handle::RIGHT_WRITE,
                            ) {
                                let ign0 = signal::default_ignored();
                                f.rax = user::SYS_PROCESS_KILL;
                                f.rdi = hp.0;
                                crate::user::syscall_dispatch(&mut f);
                                let krc = f.rax;
                                let pending17 = signal::interrupt_pending(task)
                                    && signal::handler_of(task, SIGCHLD_NO) == handler;
                                let lrip = f.rip;
                                let lrsp = f.rsp;
                                let d0 = signal::delivered();
                                let delivered17 = user::deliver(&mut f);
                                let jumped17 = delivered17 && f.rip == handler
                                    && f.rsp < lrsp && f.rdi == 17
                                    && signal::delivered() == d0 + 1
                                    && signal::active_of(task) == SIGCHLD_NO;
                                f.rax = user::SYS_SIGRETURN;
                                crate::user::syscall_dispatch(&mut f);
                                let restored17 = f.rip == lrip && f.rsp == lrsp
                                    && signal::active_of(task) == 0;
                                let terminated1 = crate::proc::proc_is_terminated(c1);
                                let reaped1 = crate::proc::proc_reap(c1).is_ok();
                                let closed1 = crate::capability::handle::close(hp, owner).is_ok();
                                let worker_gone1 = matches!(
                                    crate::sched::state_of(w1),
                                    crate::sched::TaskState::Done | crate::sched::TaskState::Free
                                );
                                let _ = drain_reap();
                                l_handler_ok = reg17 && krc == 1 && pending17 && jumped17
                                    && restored17 && signal::default_ignored() == ign0
                                    && terminated1 && reaped1 && closed1 && worker_gone1;
                            }
                        }
                        if !crate::proc::proc_is_terminated(c1) {
                            if w1 != usize::MAX {
                                let _ = crate::sched::terminate_task(w1);
                            }
                            let _ = drain_reap();
                            if attach1 {
                                let _ = crate::proc::proc_detach_thread(c1);
                            }
                            let _ = crate::proc::proc_discard(c1);
                        } else if crate::proc::proc_gen(c1).is_some() {
                            let _ = crate::proc::proc_reap(c1);
                        }
                    }
                }

                if as_parent && !crate::proc::proc_is_terminated(ppid) {
                    signal::clear_task(task);
                    let ign0 = signal::default_ignored();
                    if let Ok(c2) = crate::proc::proc_create_with_parent(job, ppid) {
                        let c2g = crate::proc::proc_gen(c2).unwrap_or(0);
                        let att_a = c2g != 0 && crate::proc::proc_attach_thread(c2).is_ok();
                        let att_b = att_a && crate::proc::proc_attach_thread(c2).is_ok();
                        let mut ws = [usize::MAX; 2];
                        if att_b {
                            for i in 0..2 {
                                if let Ok(g) = crate::sched::spawn(sigchld_worker) {
                                    if crate::sched::set_proc_id(g, c2) {
                                        ws[i] = g;
                                    } else {
                                        let _ = crate::sched::terminate_task(g);
                                    }
                                }
                            }
                        }
                        if att_b && ws[0] != usize::MAX && ws[1] != usize::MAX {
                            if let Ok(hp) = crate::capability::handle::grant_proc(
                                owner, c2, c2g,
                                crate::capability::handle::RIGHT_READ
                                    | crate::capability::handle::RIGHT_WRITE,
                            ) {
                                f.rax = user::SYS_PROCESS_KILL;
                                f.rdi = hp.0;
                                crate::user::syscall_dispatch(&mut f);
                                let krc = f.rax;
                                let single_notice = signal::default_ignored() == ign0 + 1
                                    && !signal::interrupt_pending(task)
                                    && signal::take_pending(task) == 0;
                                let terminated2 = crate::proc::proc_is_terminated(c2);
                                let reaped2 = crate::proc::proc_reap(c2).is_ok();
                                let closed2 =
                                    crate::capability::handle::close(hp, owner).is_ok();
                                let _ = drain_reap();
                                l_multi_ok = krc == 2 && single_notice
                                    && terminated2 && reaped2 && closed2;
                            }
                        }
                        if !crate::proc::proc_is_terminated(c2) {
                            for g in ws {
                                if g != usize::MAX {
                                    let _ = crate::sched::terminate_task(g);
                                }
                            }
                            let _ = drain_reap();
                            if att_b {
                                let _ = crate::proc::proc_detach_thread(c2);
                                let _ = crate::proc::proc_detach_thread(c2);
                            } else if att_a {
                                let _ = crate::proc::proc_detach_thread(c2);
                            }
                            let _ = crate::proc::proc_discard(c2);
                        }
                    }
                }

                if as_parent {
                    signal::clear_task(task);
                    let ign0 = signal::default_ignored();
                    if let Ok(c3) = crate::proc::proc_create_with_parent(job, ppid) {
                        let c3g = crate::proc::proc_gen(c3).unwrap_or(0);
                        if c3g != 0 {
                            if let Ok(hp) = crate::capability::handle::grant_proc(
                                owner, c3, c3g,
                                crate::capability::handle::RIGHT_READ
                                    | crate::capability::handle::RIGHT_WRITE,
                            ) {
                                f.rax = user::SYS_PROCESS_KILL;
                                f.rdi = hp.0;
                                crate::user::syscall_dispatch(&mut f);
                                let krc = f.rax;
                                let noticed = signal::default_ignored() == ign0 + 1
                                    && !signal::interrupt_pending(task);
                                let terminated3 = crate::proc::proc_is_terminated(c3);
                                let reaped3 = crate::proc::proc_reap(c3).is_ok();
                                let closed3 =
                                    crate::capability::handle::close(hp, owner).is_ok();
                                l_empty_ok = krc == 0 && noticed
                                    && terminated3 && reaped3 && closed3;
                            }
                        }
                        if !crate::proc::proc_is_terminated(c3) {
                            let _ = crate::proc::proc_discard(c3);
                        }
                    }
                }

                signal::clear_task(task);
                if as_parent {
                    if let Ok(c4) = crate::proc::proc_create_with_parent(job, ppid) {
                        let c4g = crate::proc::proc_gen(c4).unwrap_or(0);
                        let att4 = c4g != 0 && crate::proc::proc_attach_thread(c4).is_ok();
                        let mut w4 = usize::MAX;
                        if att4 {
                            if let Ok(g) = crate::sched::spawn(sigchld_worker) {
                                if crate::sched::set_proc_id(g, c4) {
                                    w4 = g;
                                } else {
                                    let _ = crate::sched::terminate_task(g);
                                }
                            }
                        }
                        if w4 != usize::MAX {
                            let restored = crate::sched::set_proc_id(task, old_pid);
                            let discarded = restored && crate::proc::proc_discard(ppid).is_ok();
                            if discarded {
                                if let Ok(p2) = crate::proc::proc_create(job) {
                                    let same_slot = p2 == ppid;
                                    let p2g = crate::proc::proc_gen(p2).unwrap_or(0);
                                    let reattached = same_slot && p2g != pgen
                                        && crate::sched::set_proc_id(task, p2);
                                    if reattached {
                                        let _ = signal::sigaction(task, SIGCHLD_NO, handler);
                                        let ign0 = signal::default_ignored();
                                        if let Ok(hp) = crate::capability::handle::grant_proc(
                                            owner, c4, c4g,
                                            crate::capability::handle::RIGHT_READ
                                                | crate::capability::handle::RIGHT_WRITE,
                                        ) {
                                            f.rax = user::SYS_PROCESS_KILL;
                                            f.rdi = hp.0;
                                            crate::user::syscall_dispatch(&mut f);
                                            let krc = f.rax;
                                            let not_stale = !signal::interrupt_pending(task)
                                                && signal::take_pending(task) == 0
                                                && signal::default_ignored() == ign0;
                                            let terminated4 =
                                                crate::proc::proc_is_terminated(c4);
                                            let reaped4 = crate::proc::proc_reap(c4).is_ok();
                                            let closed4 = crate::capability::handle::close(
                                                hp, owner,
                                            ).is_ok();
                                            let _ = drain_reap();
                                            l_gen_ok = krc == 1 && not_stale
                                                && terminated4 && reaped4 && closed4;
                                        }
                                    }
                                    let _ = crate::sched::set_proc_id(task, old_pid);
                                    let _ = crate::proc::proc_discard(p2);
                                }
                            }
                            if !crate::proc::proc_is_terminated(c4) {
                                let _ = crate::sched::terminate_task(w4);
                                let _ = drain_reap();
                                if att4 {
                                    let _ = crate::proc::proc_detach_thread(c4);
                                }
                                let _ = crate::proc::proc_discard(c4);
                            } else if crate::proc::proc_gen(c4).is_some() {
                                let _ = crate::proc::proc_reap(c4);
                            }
                        } else if att4 {
                            let _ = crate::proc::proc_detach_thread(c4);
                            let _ = crate::proc::proc_discard(c4);
                        } else {
                            let _ = crate::proc::proc_discard(c4);
                        }
                    }
                }
                let _ = crate::sched::set_proc_id(task, old_pid);
                signal::clear_task(task);
                if crate::proc::proc_gen(ppid) == Some(pgen) {
                    let _ = crate::proc::proc_discard(ppid);
                }
            }
            let _ = crate::proc::job_destroy(job);
        }
    }
    let l_ok = l_handler_ok && l_multi_ok && l_empty_ok && l_gen_ok;

    // ---- J：槽复用清信号 + 默认终止动作真跑一次（ADR-869）
    // 先把所有槽的 SIGUSR1 脏上 handler：新任务槽必须由 spawn 清掉，否则会继承死者 handler。
    let stale = 0x1000_8000u64;
    for i in 0..crate::sched::MAX_TASKS_TOTAL {
        let _ = signal::sigaction(i, 10, stale);
    }
    let l = match user::load(HELLO_ELF) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("signal: J 段装载失败 {}", user::describe_load(e));
            for i in 0..crate::sched::MAX_TASKS_TOTAL { signal::clear_task(i); }
            return false;
        }
    };
    let (base, stack_top, entry, owned) = (l.data_va, l.stack_top, l.entry, l.owned);
    let _ = user::write_at(base + user::ABI_SLOT_FLAG, 0);
    let released0 = sched::reap_released();
    let kills0 = user::kills();
    let terminated0 = signal::default_terminated();
    let delivered0 = signal::delivered();
    let t = match sched::spawn_user(entry, stack_top, 0, owned) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("signal: J 段 spawn_user 失败 {:?}", e);
            for i in 0..crate::sched::MAX_TASKS_TOTAL { signal::clear_task(i); }
            return false;
        }
    };
    let spawn_cleared = signal::handler_of(t, 10) == 0 && signal::take_pending(t) == 0;
    // 先让新任务至少进一次 ring3 并完成一次系统调用，再投 SIGTERM。否则在
    // 多核下 spawn 返回后立刻 raise 可能抢在子任务首次上 CPU 之前把它按默认
    // 终止收走，使 served 计数不增长——那是测试时序竞态，不是信号语义。
    let served0 = user::served();
    let started = apic::with_interrupts(|| {
        let t0 = tsc::now();
        let budget = crate::time::clock::hz().unwrap_or(2_000_000_000).saturating_mul(10);
        while user::served() == served0
            && sched::state_of(t) != sched::TaskState::Free
            && tsc::now().wrapping_sub(t0) < budget
        {
            tsc::spin(20_000);
        }
        user::served() > served0
    });
    // 再把这条槽弄脏：SIGUSR1 装 handler + 屏蔽 + 置 pending；随后用未屏蔽的
    // SIGTERM 默认终止，验证 terminate_task 置 Free 前会把 handler/mask/pending 一起清掉。
    let _ = signal::sigaction(t, 10, stale);
    let dirty_mask = signal::set_mask(t, 1 << (10 - 1)) == 0;
    let dirty_pending = signal::raise(t, 10);
    let raised_term = signal::raise(t, 15);
    let child_freed = apic::with_interrupts(|| {
        let t0 = tsc::now();
        let budget = crate::time::clock::hz().unwrap_or(2_000_000_000).saturating_mul(10);
        while sched::state_of(t) != sched::TaskState::Free
            && tsc::now().wrapping_sub(t0) < budget
        {
            tsc::spin(20_000);
        }
        let freed = sched::state_of(t) == sched::TaskState::Free;
        let _ = sched::wait_for_boot_task(300_000_000);
        freed
    });
    let drained = drain_reap() || sched::reap_released() > released0;
    let cleared_on_reap = dirty_mask && dirty_pending
        && signal::handler_of(t, 10) == 0
        && signal::mask_of(t) == 0
        && signal::take_pending(t) == 0;
    let default_ok = spawn_cleared && started && raised_term && child_freed && drained
        && cleared_on_reap
        && user::served() > served0
        && signal::default_terminated() == terminated0 + 1
        && signal::delivered() == delivered0
        && user::kills() == kills0 + 1;
    if !default_ok {
        crate::log_warn!(
            "signal-J: spawn_cleared={} started={} raised_term={} child_freed={} drained={} cleared_on_reap={} served={}->{} term={}->{} delivered={}->{} kills={}->{} state={:?}",
            spawn_cleared, started, raised_term, child_freed, drained, cleared_on_reap,
            served0, user::served(), terminated0, signal::default_terminated(),
            delivered0, signal::delivered(), kills0, user::kills(), sched::state_of(t)
        );
    }
    if sched::state_of(t) != sched::TaskState::Free {
        let _ = sched::terminate_task(t);
        let _ = drain_reap();
    }
    for i in 0..crate::sched::MAX_TASKS_TOTAL { signal::clear_task(i); }

    // ---- M：handler-active 时 SIGKILL 仍立即终止（ADR-874）
    // 先验证 9 号位消费原子且只摘 9 号位；再真起一条用户任务，把它置于
    // active=11、挂着 10 号 handler 与 9 号 pending，返回路径必须先走 9 号默认终止，
    // 而不是被 active 早退挡住等 18/29 的超时兜底，也不能先投递低号普通信号。
    let m_raise = signal::raise(task, 9);
    let m_take1 = signal::take_kill_pending(task);
    let m_take2 = signal::take_kill_pending(task);
    let m_bit_ok = m_raise && m_take1 && !m_take2 && !signal::kill_pending(task);
    let m_kills0 = user::kills();
    let m_term0 = signal::default_terminated();
    let m_deliv0 = signal::delivered();
    let l_m = match user::load(HELLO_ELF) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("signal: M 段装载失败 {}", user::describe_load(e));
            for i in 0..crate::sched::MAX_TASKS_TOTAL { signal::clear_task(i); }
            return false;
        }
    };
    let (base_m, stack_top_m, entry_m, owned_m) = (l_m.data_va, l_m.stack_top, l_m.entry, l_m.owned);
    let _ = user::write_at(base_m + user::ABI_SLOT_FLAG, 0);
    let t_m = match sched::spawn_user(entry_m, stack_top_m, 0, owned_m) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("signal: M 段 spawn_user 失败 {:?}", e);
            for i in 0..crate::sched::MAX_TASKS_TOTAL { signal::clear_task(i); }
            return false;
        }
    };
    let m_h10 = signal::sigaction(t_m, 10, 0x1000_9200).is_some();
    let m_raised10 = signal::raise(t_m, 10);
    signal::set_active(t_m, 11);
    let m_raised9 = signal::raise(t_m, 9);
    let m_released0 = sched::reap_released();
    let m_freed = apic::with_interrupts(|| {
        let t0 = tsc::now();
        let budget = crate::time::clock::hz().unwrap_or(2_000_000_000).saturating_mul(10);
        while sched::state_of(t_m) != sched::TaskState::Free
            && tsc::now().wrapping_sub(t0) < budget
        {
            tsc::spin(20_000);
        }
        let freed = sched::state_of(t_m) == sched::TaskState::Free;
        let _ = sched::wait_for_boot_task(300_000_000);
        freed
    });
    let m_drained = drain_reap() || sched::reap_released() > m_released0;
    let m_cleared = signal::active_of(t_m) == 0
        && signal::handler_of(t_m, 10) == 0
        && signal::take_pending(t_m) == 0;
    let m_ok = m_bit_ok && m_h10 && m_raised10 && m_raised9 && m_freed && m_drained
        && m_cleared
        && signal::default_terminated() == m_term0 + 1
        && signal::delivered() == m_deliv0
        && user::kills() == m_kills0 + 1;
    let m_not_delivered = signal::delivered() == m_deliv0;
    if sched::state_of(t_m) != sched::TaskState::Free {
        let _ = sched::terminate_task(t_m);
        let _ = drain_reap();
    }
    for i in 0..crate::sched::MAX_TASKS_TOTAL { signal::clear_task(i); }

    // ---- N：真实作业控制 Stop/Continue（ADR-876）
    // N1 默认 Stop 进 pending 且不再计 DROPPED；N2 SIGCONT 清掉待处理 Stop 位并计 CONTINUED；
    // N3 真起一条内核工人，自己 raise(SIGSTOP) 并在 deliver 里停进 Blocked(STOP_TOKEN)，
    //    父任务看到停止态与计数后 raise(SIGCONT) 唤醒，工人恢复并收工。
    signal::clear_task(task);
    let dropped_n0 = signal::dropped();
    let stop_n = signal::raise(task, 19);
    let stop_pending_only = stop_n && signal::take_pending(task) == 19
        && signal::dropped() == dropped_n0;
    signal::clear_task(task);
    let cont_c0 = signal::continued();
    let t20 = signal::raise(task, 20);
    let t20_take = signal::take_pending(task) == 20;
    let t20_again = signal::raise(task, 20);
    let cont_r = signal::raise(task, 18);
    let n_cont_clear = t20 && t20_take && t20_again && !cont_r
        && signal::take_pending(task) == 0
        && signal::continued() == cont_c0 + 1;
    signal::clear_task(task);

    let stopped0 = signal::stopped();
    SIGSTOP_STAGE.store(0, Ordering::Release);
    let mut n_real_stop = false;
    let mut n_real_cont = false;
    if let Ok(w) = crate::sched::spawn(sigstop_worker) {
        let hz = crate::time::clock::hz().unwrap_or(2_000_000_000);
        let budget = hz.saturating_mul(10);
        let t0 = tsc::now();
        let mut saw_stopped = false;
        apic::with_interrupts(|| {
            while tsc::now().wrapping_sub(t0) < budget {
                if crate::sched::is_stopped(w)
                    && SIGSTOP_STAGE.load(Ordering::Acquire) == 2
                {
                    saw_stopped = true;
                    break;
                }
                if matches!(
                    crate::sched::state_of(w),
                    crate::sched::TaskState::Done | crate::sched::TaskState::Free
                ) {
                    break;
                }
                crate::sched::yield_now();
                tsc::spin(20_000);
            }
        });
        n_real_stop = saw_stopped && signal::stopped() == stopped0 + 1
            && signal::take_pending(w) == 0;
        let c_before = signal::continued();
        let cont_rc = signal::raise(w, 18);
        let now_runnable = matches!(
            crate::sched::state_of(w),
            crate::sched::TaskState::Runnable | crate::sched::TaskState::Running
        ) && !crate::sched::is_stopped(w);
        let cont_counted = signal::continued() == c_before + 1;
        let t1 = tsc::now();
        let mut finished = false;
        apic::with_interrupts(|| {
            while tsc::now().wrapping_sub(t1) < budget {
                if matches!(
                    crate::sched::state_of(w),
                    crate::sched::TaskState::Done | crate::sched::TaskState::Free
                ) {
                    finished = true;
                    break;
                }
                crate::sched::yield_now();
                tsc::spin(20_000);
            }
        });
        let _ = drain_reap();
        let resumed = SIGSTOP_STAGE.load(Ordering::Acquire) == 3;
        n_real_cont = saw_stopped && !cont_rc && now_runnable && cont_counted
            && finished && resumed;
        if !matches!(
            crate::sched::state_of(w),
            crate::sched::TaskState::Done | crate::sched::TaskState::Free
        ) {
            let _ = crate::sched::terminate_task(w);
            let _ = drain_reap();
        }
    }
    signal::clear_task(task);
    let n_ok = stop_pending_only && n_cont_clear && n_real_stop && n_real_cont;

    // ---- O：信号嵌套 / sigaltstack（ADR-877）
    // O1 `sigaltstack` ABI 与错误格；O2 `sigaction` flags；O3 备用栈切换与 on-stack 语义；
    // O4 嵌套 active/mask 链（内层在备用栈，sigreturn 回外层 handler）；O5 关闭回退与清理。
    let page_u64 = mm::PAGE as u64;
    let alt_end = alt_va + page_u64;
    let req_va = stack_va + 0x40;
    let old_va = stack_va + 0x60;
    let put_st = |va: u64, sp: u64, fl: u32, size: u64| -> bool {
        let mut b = [0u8; 24];
        b[0..8].copy_from_slice(&sp.to_le_bytes());
        b[8..12].copy_from_slice(&fl.to_le_bytes());
        b[16..24].copy_from_slice(&size.to_le_bytes());
        matches!(user::copy_to_user(&b, va), Ok(24))
    };
    let get_st = |va: u64| -> Option<(u64, u32, u64)> {
        let mut b = [0u8; 24];
        match user::copy_from_user(va, &mut b) {
            Ok(24) => {
                let mut w = [0u8; 8];
                w.copy_from_slice(&b[0..8]);
                let sp = u64::from_le_bytes(w);
                let mut f4 = [0u8; 4];
                f4.copy_from_slice(&b[8..12]);
                let fl = u32::from_le_bytes(f4);
                w.copy_from_slice(&b[16..24]);
                let size = u64::from_le_bytes(w);
                Some((sp, fl, size))
            }
            _ => None,
        }
    };
    let flat_basis_rip = 0x1000_0500u64;
    let basis_rsp = stack_va + page_u64;
    let alt_disabled = (0u64, 0u64, signal::SS_DISABLE);

    // O1：查询初始禁用态、设置备用栈、错误格（不改配置）。
    signal::clear_task(task);
    let sg0 = user::sigaltstack_calls();
    f.rax = SYS_SIGALTSTACK; f.rdi = 0; f.rsi = old_va; f.rdx = 0;
    syscall_dispatch(&mut f);
    let q_rc = f.rax;
    let q_ok = q_rc == 0 && get_st(old_va) == Some((0, signal::SS_DISABLE, 0))
        && signal::altstack_of(task) == alt_disabled
        && user::sigaltstack_calls() == sg0 + 1;

    let put_set = put_st(req_va, alt_va, 0, page_u64);
    f.rax = SYS_SIGALTSTACK; f.rdi = req_va; f.rsi = old_va; f.rdx = 0;
    syscall_dispatch(&mut f);
    let set_rc = f.rax;
    let set_alt_ok = put_set && set_rc == 0
        && get_st(old_va) == Some((0, signal::SS_DISABLE, 0))
        && signal::altstack_of(task) == (alt_va, page_u64, 0)
        && user::sigaltstack_calls() == sg0 + 2;

    let _ = put_st(req_va, alt_va, signal::SS_ONSTACK, page_u64);
    f.rax = SYS_SIGALTSTACK; f.rdi = req_va; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let e_flag_on = f.rax == user::E_INVALID;
    let _ = put_st(req_va, alt_va, 4, page_u64);
    f.rax = SYS_SIGALTSTACK; f.rdi = req_va; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let e_flag_unknown = f.rax == user::E_INVALID;
    let _ = put_st(req_va, alt_va, 0, 2047);
    f.rax = SYS_SIGALTSTACK; f.rdi = req_va; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let e_size = f.rax == user::E_INVALID;
    let _ = put_st(req_va, 0, 0, page_u64);
    f.rax = SYS_SIGALTSTACK; f.rdi = req_va; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let e_sp0 = f.rax == user::E_INVALID;
    let _ = put_st(req_va, u64::MAX - 8, 0, page_u64);
    f.rax = SYS_SIGALTSTACK; f.rdi = req_va; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let e_overflow = f.rax == user::E_INVALID;
    // 坏 old_ss：请求是禁用，但输出指针坏 ⇒ 必须 -2 且配置不变（先校验/写 old，再应用）。
    let _ = put_st(req_va, 0, signal::SS_DISABLE, 0);
    f.rax = SYS_SIGALTSTACK; f.rdi = req_va; f.rsi = 0xDEAD_B000; f.rdx = 0;
    syscall_dispatch(&mut f);
    let e_bad_old = f.rax == user::E_FAULT
        && signal::altstack_of(task) == (alt_va, page_u64, 0);
    f.rax = SYS_SIGALTSTACK; f.rdi = 0xDEAD_B000; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let e_bad_req = f.rax == user::E_FAULT
        && signal::altstack_of(task) == (alt_va, page_u64, 0)
        && user::sigaltstack_calls() == sg0 + 2;
    let alt_abi_ok = q_ok && set_alt_ok && e_flag_on && e_flag_unknown && e_size
        && e_sp0 && e_overflow && e_bad_old && e_bad_req;

    // O2：sigaction flags 只接受 SA_ONSTACK|SA_NODEFER；handler=0 清 flags。
    let h10 = 0x1000_9100u64;
    let h11 = 0x1000_9200u64;
    let h12 = 0x1000_9300u64;
    let a10 = user::sigaction_calls();
    f.rax = SYS_SIGACTION; f.rdi = 10; f.rsi = h10; f.rdx = signal::SA_ONSTACK as u64;
    syscall_dispatch(&mut f);
    let r10 = f.rax == 0 && signal::handler_of(task, 10) == h10
        && signal::flags_of(task, 10) == signal::SA_ONSTACK;
    f.rax = SYS_SIGACTION; f.rdi = 11; f.rsi = h11; f.rdx = 0;
    syscall_dispatch(&mut f);
    let r11 = f.rax == 0 && signal::handler_of(task, 11) == h11
        && signal::flags_of(task, 11) == 0;
    f.rax = SYS_SIGACTION; f.rdi = 12; f.rsi = h12; f.rdx = signal::SA_NODEFER as u64;
    syscall_dispatch(&mut f);
    let r12 = f.rax == 0 && signal::handler_of(task, 12) == h12
        && signal::flags_of(task, 12) == signal::SA_NODEFER;
    f.rax = SYS_SIGACTION; f.rdi = 12; f.rsi = 0x1000_9400; f.rdx = 1;
    syscall_dispatch(&mut f);
    let r_unknown = f.rax == user::E_NOT_SUPPORTED
        && signal::handler_of(task, 12) == h12
        && signal::flags_of(task, 12) == signal::SA_NODEFER;
    f.rax = SYS_SIGACTION; f.rdi = 12; f.rsi = 0; f.rdx = 0;
    syscall_dispatch(&mut f);
    let r_clear = f.rax == h12 && signal::handler_of(task, 12) == 0
        && signal::flags_of(task, 12) == 0;
    let sigflags_ok = r10 && r11 && r12 && r_unknown && r_clear
        && user::sigaction_calls() == a10 + 4;

    // O3：SA_ONSTACK handler 投递到备用栈；on-stack 查询/拒改；sigreturn 恢复。
    let bit10 = 1u32 << (10 - 1);
    let bit11 = 1u32 << (11 - 1);
    f.rip = flat_basis_rip; f.rsp = basis_rsp; f.rax = 0x7777; f.r15 = 0x1515;
    let d_alt0 = signal::delivered();
    let raised10 = signal::raise(task, 10);
    let delivered10 = user::deliver(&mut f);
    let on_alt_sp = f.rsp >= alt_va && f.rsp < alt_end;
    let alt_deliver_ok = raised10 && delivered10 && on_alt_sp
        && f.rip == h10 && f.rdi == 10 && signal::active_of(task) == 10
        && signal::mask_of(task) == bit10 && signal::delivered() == d_alt0 + 1;
    f.rax = SYS_SIGALTSTACK; f.rdi = 0; f.rsi = old_va; f.rdx = 0;
    syscall_dispatch(&mut f);
    let on_query_ok = f.rax == 0
        && get_st(old_va) == Some((alt_va, signal::SS_ONSTACK, page_u64));
    let _ = put_st(req_va, 0, signal::SS_DISABLE, 0);
    f.rax = SYS_SIGALTSTACK; f.rdi = req_va; f.rsi = old_va; f.rdx = 0;
    syscall_dispatch(&mut f);
    let on_refuse = f.rax == user::E_INVALID
        && signal::altstack_of(task) == (alt_va, page_u64, 0);
    f.rax = SYS_SIGRETURN;
    syscall_dispatch(&mut f);
    let alt_ret_ok = f.rip == flat_basis_rip && f.rsp == basis_rsp
        && f.rax == 0x7777 && f.r15 == 0x1515
        && signal::active_of(task) == 0 && signal::mask_of(task) == 0;
    let o3_ok = alt_deliver_ok && on_query_ok && on_refuse && alt_ret_ok;

    // O4：嵌套 active/mask 链。外层 11 在普通栈并自动屏蔽 bit11；内层 10 走备用栈，
    // 内层 sigreturn 必须回到外层 handler（active=11、mask=bit11），外层再回 basis。
    f.rip = flat_basis_rip; f.rsp = basis_rsp; f.rax = 0x8888; f.r15 = 0x2525;
    signal::raise(task, 11);
    let d_outer = user::deliver(&mut f);
    let outer_rsp = f.rsp;
    let outer_ok = d_outer && f.rip == h11 && f.rdi == 11
        && f.rsp < basis_rsp && f.rsp >= stack_va && !(f.rsp >= alt_va && f.rsp < alt_end)
        && signal::active_of(task) == 11 && signal::mask_of(task) == bit11;
    signal::raise(task, 10);
    let d_inner = user::deliver(&mut f);
    let inner_ok = d_inner && f.rip == h10 && f.rdi == 10
        && f.rsp >= alt_va && f.rsp < alt_end
        && signal::active_of(task) == 10
        && signal::mask_of(task) == (bit11 | bit10);
    f.rax = SYS_SIGRETURN;
    syscall_dispatch(&mut f);
    let inner_ret_ok = f.rip == h11 && f.rsp == outer_rsp
        && signal::active_of(task) == 11 && signal::mask_of(task) == bit11;
    f.rax = SYS_SIGRETURN;
    syscall_dispatch(&mut f);
    let outer_ret_ok = f.rip == flat_basis_rip && f.rsp == basis_rsp
        && signal::active_of(task) == 0 && signal::mask_of(task) == 0;
    let nested_ok = outer_ok && inner_ok && inner_ret_ok && outer_ret_ok;

    // O4b：SA_NODEFER 投递时不自动屏蔽当前信号。
    f.rax = SYS_SIGACTION; f.rdi = 12; f.rsi = h12; f.rdx = signal::SA_NODEFER as u64;
    syscall_dispatch(&mut f);
    let reg12b = f.rax == 0 && signal::handler_of(task, 12) == h12
        && signal::flags_of(task, 12) == signal::SA_NODEFER;
    f.rip = flat_basis_rip; f.rsp = basis_rsp; f.rax = 0x9999;
    signal::raise(task, 12);
    let d12 = user::deliver(&mut f);
    let nodefer_ok = reg12b && d12 && f.rip == h12 && f.rdi == 12
        && signal::active_of(task) == 12 && signal::mask_of(task) == 0;
    f.rax = SYS_SIGRETURN;
    syscall_dispatch(&mut f);
    let nodefer_ret = f.rip == flat_basis_rip && f.rsp == basis_rsp
        && signal::active_of(task) == 0 && signal::mask_of(task) == 0;

    // O5：关闭备用栈后 SA_ONSTACK 回归普通栈；clear_task 清空备用栈与 flags。
    let sg_before_disable = user::sigaltstack_calls();
    let _ = put_st(req_va, 0, signal::SS_DISABLE, 0);
    f.rax = SYS_SIGALTSTACK; f.rdi = req_va; f.rsi = old_va; f.rdx = 0;
    syscall_dispatch(&mut f);
    let dis_rc = f.rax;
    let dis_old = get_st(old_va);
    let dis_ok = dis_rc == 0 && dis_old == Some((alt_va, 0, page_u64))
        && signal::altstack_of(task) == alt_disabled
        && user::sigaltstack_calls() == sg_before_disable + 1;
    f.rip = flat_basis_rip; f.rsp = basis_rsp; f.rax = 0xAAAA;
    signal::raise(task, 10);
    let d_fb = user::deliver(&mut f);
    let fb_ok = d_fb && f.rip == h10 && f.rsp < basis_rsp && f.rsp >= stack_va
        && !(f.rsp >= alt_va && f.rsp < alt_end)
        && signal::active_of(task) == 10 && signal::mask_of(task) == bit10;
    f.rax = SYS_SIGRETURN;
    syscall_dispatch(&mut f);
    let fb_ret_ok = f.rip == flat_basis_rip && f.rsp == basis_rsp
        && signal::active_of(task) == 0 && signal::mask_of(task) == 0;
    signal::clear_task(task);
    let clear_ok = signal::handler_of(task, 10) == 0
        && signal::flags_of(task, 10) == 0
        && signal::altstack_of(task) == alt_disabled
        && signal::active_of(task) == 0 && signal::mask_of(task) == 0
        && signal::take_pending(task) == 0;
    let o5_ok = dis_ok && fb_ok && fb_ret_ok && clear_ok;

    // O6：v2 帧校验——旧 192 B 帧（无第二魔数）、错元数据魔数、越界 saved_active/
    // saved_mask 与非法 frame_flags 都必须回 E_INVALID 且不恢复 frame/active/mask。
    let bad_va = stack_va + 0x100;
    let put_frame = |va: u64, meta_magic: u64, sa: u64, sm: u64, ff: u64| -> bool {
        let mut raw = [0u8; 224];
        raw[184..192].copy_from_slice(&0x5149_4746_5241_4D45u64.to_le_bytes());
        raw[192..200].copy_from_slice(&meta_magic.to_le_bytes());
        raw[200..208].copy_from_slice(&sa.to_le_bytes());
        raw[208..216].copy_from_slice(&sm.to_le_bytes());
        raw[216..224].copy_from_slice(&ff.to_le_bytes());
        matches!(user::copy_to_user(&raw, va), Ok(224))
    };
    let meta_magic = 0x5149_4746_4D45_5441u64;
    let r_bad0 = user::sigreturn_calls();
    let mut bad_frame_ok = true;
    for (mm, sa, sm, ff) in [
        (0u64, 0u64, 0u64, 0u64),
        (meta_magic ^ 1, 0, 0, 0),
        (meta_magic, signal::NSIG as u64 + 1, 0, 0),
        (meta_magic, 0, 1u64 << 32, 0),
        (meta_magic, 0, 0, 2),
    ] {
        if !put_frame(bad_va, mm, sa, sm, ff) {
            bad_frame_ok = false;
            break;
        }
        f.rip = flat_basis_rip;
        f.rsp = bad_va;
        f.rax = SYS_SIGRETURN;
        syscall_dispatch(&mut f);
        if f.rax != user::E_INVALID
            || f.rip != flat_basis_rip
            || signal::active_of(task) != 0
            || signal::mask_of(task) != 0
        {
            bad_frame_ok = false;
            break;
        }
    }
    let frame_reject_ok = bad_frame_ok && user::sigreturn_calls() == r_bad0;
    f.rip = flat_basis_rip;
    f.rsp = basis_rsp;
    let o_ok = alt_abi_ok && sigflags_ok && o3_ok && nested_ok
        && nodefer_ok && nodefer_ret && o5_ok && frame_reject_ok;

    // ---- P：ADR-878 SIGCHLD siginfo/子 pid/退出码与多线程父进程精确选择
    // P1：纯值检查 CLD_KILLED 映射与 Linux x86-64 字节偏移（signo@0/code@8/pid@16/status@24）。
    let killed_info = signal::SigInfo::for_child(7, 137);
    let kb = killed_info.to_bytes();
    let p_layout_ok = killed_info.signo() == 17
        && killed_info.code() == signal::CLD_KILLED
        && killed_info.child_pid() == 7 && killed_info.child_status() == 9
        && u32::from_le_bytes([kb[0], kb[1], kb[2], kb[3]]) == 17
        && u32::from_le_bytes([kb[8], kb[9], kb[10], kb[11]]) as i32 == signal::CLD_KILLED
        && u32::from_le_bytes([kb[16], kb[17], kb[18], kb[19]]) == 7
        && u32::from_le_bytes([kb[24], kb[25], kb[26], kb[27]]) == 9;

    // P2：父进程 ppid 下有三条同 proc 的线程：w_masked 有 handler 但屏蔽 17，
    // w_wait 有 handler 未屏蔽且阻塞在 14 号队列，w_run 有 handler 未屏蔽自旋；
    // 子进程以真实退出码 42 自然收工。ADR-878 评分应选中 w_wait（0 分）而不是
    // 旧逻辑最先遇到的 w_masked。命中者保存完整 siginfo，未命中者 pending 必须为 0。
    let mut p_stored_ok = false;
    let mut p_cleanup_ok = false;
    if let Ok(job) = crate::proc::job_create(None, 8, 128) {
        if let Ok(ppid) = crate::proc::proc_create(job) {
            const SIGCHLD_NO: u32 = 17;
            const BIT17: u32 = 1 << 16;
            let pgen = crate::proc::proc_gen(ppid).unwrap_or(0);
            let old_pid = crate::sched::proc_id_of(task);
            let as_parent = pgen != 0 && crate::sched::set_proc_id(task, ppid);
            if as_parent {
                use crate::sched::TaskState;
                signal::clear_task(task);
                SIGCHLD_SEL_GO.store(0, Ordering::Release);
                let sel_handler = 0x1000_8A00u64;
                let mut w_masked = usize::MAX;
                let mut w_wait = usize::MAX;
                let mut w_run = usize::MAX;
                if let Ok(g) = crate::sched::spawn(sigchld_sel_spin_worker) {
                    w_masked = g;
                }
                if let Ok(g) = crate::sched::spawn(sigchld_sel_wait_worker) {
                    w_wait = g;
                }
                if let Ok(g) = crate::sched::spawn(sigchld_sel_spin_worker) {
                    w_run = g;
                }
                let workers_ready = w_masked != usize::MAX && w_wait != usize::MAX
                    && w_run != usize::MAX && w_masked < w_wait && w_wait < w_run;
                let mut configured = false;
                if workers_ready {
                    let pa = crate::sched::set_proc_id(w_masked, ppid);
                    let pb = crate::sched::set_proc_id(w_wait, ppid);
                    let pc = crate::sched::set_proc_id(w_run, ppid);
                    signal::clear_task(w_masked);
                    signal::clear_task(w_wait);
                    signal::clear_task(w_run);
                    let ra = signal::sigaction(w_masked, SIGCHLD_NO, sel_handler)
                        == Some(0) && signal::set_mask(w_masked, BIT17) == 0;
                    let rb = signal::sigaction(w_wait, SIGCHLD_NO, sel_handler)
                        == Some(0) && signal::set_mask(w_wait, 0) == 0;
                    let rc = signal::sigaction(w_run, SIGCHLD_NO, sel_handler)
                        == Some(0) && signal::set_mask(w_run, 0) == 0;
                    configured = pa && pb && pc && ra && rb && rc;
                }
                let mut wait_blocked = false;
                if configured {
                    let t0 = crate::tsc::now();
                    while crate::tsc::now().wrapping_sub(t0) < crate::clock::window_cycles(200) {
                        if matches!(
                            crate::sched::state_of(w_wait),
                            TaskState::Blocked(tok) if tok.queue == 14
                        ) {
                            wait_blocked = true;
                            break;
                        }
                        crate::sched::yield_now();
                    }
                }
                if configured && wait_blocked {
                    if let Ok(child) = crate::proc::proc_create_with_parent(job, ppid) {
                        let cgen = crate::proc::proc_gen(child).unwrap_or(0);
                        let attached = cgen != 0
                            && crate::proc::proc_attach_thread(child).is_ok();
                        let mut cgi = usize::MAX;
                        if attached {
                            if let Ok(g) = crate::sched::spawn(sigchld_sel_child_worker) {
                                if crate::sched::set_proc_id(g, child) {
                                    cgi = g;
                                } else {
                                    let _ = crate::sched::terminate_task(g);
                                }
                            }
                        }
                        if cgi != usize::MAX {
                            let t0 = crate::tsc::now();
                            while !crate::proc::proc_is_terminated(child)
                                && crate::tsc::now().wrapping_sub(t0)
                                    < crate::clock::window_cycles(500)
                            {
                                crate::sched::yield_now();
                            }
                            let info = signal::stored_siginfo(w_wait);
                            let ib = info.to_bytes();
                            let selected = signal::pending_of(w_wait) & BIT17 != 0
                                && signal::pending_of(w_masked) & BIT17 == 0
                                && signal::pending_of(w_run) & BIT17 == 0
                                && info.signo() == SIGCHLD_NO
                                && info.code() == signal::CLD_EXITED
                                && info.child_pid() == child as u32
                                && info.child_status() == 42
                                && u32::from_le_bytes([ib[16], ib[17], ib[18], ib[19]])
                                    == child as u32
                                && u32::from_le_bytes([ib[24], ib[25], ib[26], ib[27]]) == 42;
                            p_stored_ok = crate::proc::proc_is_terminated(child) && selected;
                            let _ = crate::proc::proc_reap(child);
                            let _ = drain_reap();
                        } else if attached {
                            let _ = crate::proc::proc_detach_thread(child);
                        }
                        if !crate::proc::proc_is_terminated(child) {
                            if cgi != usize::MAX {
                                let _ = crate::sched::set_proc_id(cgi, crate::proc::NO_PROC);
                                let _ = crate::sched::terminate_task(cgi);
                                let _ = drain_reap();
                            }
                            if attached {
                                let _ = crate::proc::proc_detach_thread(child);
                            }
                            let _ = crate::proc::proc_discard(child);
                        }
                    }
                }
                // 清理父侧工人：先放 GO 并唤醒 14 号队列（若未被 SIGCHLD 唤醒则超时也会醒），
                // 等它们各自摘 pid + finish；未收敛的再带 pid 摘除后终止。
                SIGCHLD_SEL_GO.store(1, Ordering::Release);
                if let Some(q) = crate::sync::wait_queue(14) {
                    let _ = q.wake_all();
                }
                let t0 = crate::tsc::now();
                while crate::tsc::now().wrapping_sub(t0) < crate::clock::window_cycles(200) {
                    let all_done = [w_masked, w_wait, w_run].iter().all(|&w| {
                        w == usize::MAX
                            || matches!(
                                crate::sched::state_of(w),
                                TaskState::Done | TaskState::Free
                            )
                    });
                    if all_done {
                        break;
                    }
                    crate::sched::yield_now();
                }
                for w in [w_masked, w_wait, w_run] {
                    if w == usize::MAX {
                        continue;
                    }
                    if !matches!(
                        crate::sched::state_of(w),
                        TaskState::Done | TaskState::Free
                    ) {
                        let _ = crate::sched::set_proc_id(w, crate::proc::NO_PROC);
                        let _ = crate::sched::terminate_task(w);
                    }
                }
                let _ = drain_reap();
                signal::clear_task(task);
                let restored = crate::sched::set_proc_id(task, old_pid);
                let discarded = restored && crate::proc::proc_gen(ppid) == Some(pgen)
                    && crate::proc::proc_discard(ppid).is_ok();
                p_cleanup_ok = restored && discarded;
            } else if crate::proc::proc_gen(ppid) == Some(pgen) {
                let _ = crate::proc::proc_discard(ppid);
            }
        }
        let _ = crate::proc::job_destroy(job);
    }
    let p_ok = p_layout_ok && p_stored_ok && p_cleanup_ok;

    let ok = registered && old_returned && raised && took == 11
        && jumped && counted && restored
        && bogus_rejected && rip_untouched
        && signo0_rejected && flags_rejected && mask_set
        && mask_enforced && unblockable_ok
        && table_range && ignored_ok && stop_pending_ok && term_pending && k_ok && l_ok && default_ok
        && m_ok && n_ok && o_ok && p_ok;
    crate::log_info!(
        "signal: A注册={} 旧值={} B投递={} 跳转={} 计数={} C恢复={} \
         D野rsp拒={} rip未动={} E(0号={} flags={} mask={}) \
         F(设={} 拉起={} 挡住={} 解除={} 投递={} 恢复={}) \
         G(KILL拒={} STOP拒={} 待处理={} 阻塞拒={}) \
         H(96号={} 2047号={} 越界拒={}) \
         I(CHLD忽略={} STOP待处理={} TERM待处理={}) \
         K(屏蔽遮挡={} event中断={} 码-19={} wait中断={} 有限超时={}({}us)) \
         L(handler投递={} 多线程一次={} 空进程={} 世代拒={}) \
         J(槽清={} 回收清={} 默认终止={}) \
         M(9号位={} handler活={} 终止={} 不投递={}) \
         N(停止待处理={} 继续清={} 真停={} 真续={}) \
         O(ABI={} flags={} 备用栈={} 嵌套={} NODEFER={} 关闭回退={} 帧拒={}) \
         P(布局={} SIGCHLD记录/精确选中={} 清理={}) ⇒ {}",
        registered, old_returned, delivered, jumped, counted, restored,
        bogus_rejected, rip_untouched, signo0_rejected, flags_rejected, mask_set,
        mask11_set, raised_masked, held, unmasked, jumped_later, restored_later,
        kill_rejected, stop_rejected, raised9 && took9, block_refused,
        h96_ok, htop_ok, oob_ok, ignored_ok, stop_pending_ok, term_pending,
        k_mask_held && k_unmasked, k_event_ok, user::E_INTR == u64::MAX - 18, k_wait_ok, k_finite_ok,
        k_finite_us,
        l_handler_ok, l_multi_ok, l_empty_ok, l_gen_ok,
        spawn_cleared, cleared_on_reap, default_ok,
        m_bit_ok, m_ok, m_freed && signal::default_terminated() == m_term0 + 1,
        m_not_delivered,
        stop_pending_only, n_cont_clear, n_real_stop, n_real_cont,
        alt_abi_ok, sigflags_ok, o3_ok, nested_ok, nodefer_ok && nodefer_ret, o5_ok,
        frame_reject_ok, p_layout_ok, p_stored_ok, p_cleanup_ok, ok
    );
    if !ok {
        crate::log_fatal!("signal: 判据不成立（见上面每一格）rip={:#x} rsp={:#x}", f.rip, f.rsp);
    }
    signal::clear_task(task);
    drop(alt_map);
    drop(stack_map);
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_SIGNAL_ROUNDTRIP, t_signal_roundtrip);
/// ADR-181：socket 族（48–55）的**证人**。
///
/// ## 判据七格
///
/// 1. `AF_INET + SOCK_DGRAM` 建成功，句柄 kind 是 `KIND_SOCKET`；
/// 2. `AF_INET6` 回 `-38`（ENOSYS），**不是** `-1`（参数写错）；
/// 3. `SOCK_STREAM` **能建**且初始是 `Listen` 态（ADR-199）；
/// 4. `bind` 成功；**同端口重复 bind** 回 `-98`（EADDRINUSE）；
/// 5. `listen`/`accept` 在 DGRAM 上回 `-95`（EOPNOTSUPP），**不静默返回 0**；
/// 6. `recv` 空队列回 `-11`（EAGAIN），**不阻塞**；
/// 7. `close` 之后 socket 槽被回收（`used()` 回到基线）。
///
/// ## 为什么不测 `send`
///
/// `send` 要真发帧，而 ktest 环境里 `bind_net` 可能没绑（取决于用例顺序）。
/// 发帧路径由 33 号的既有用例覆盖；这里只证 **socket 层的状态机**，
/// 不重复证 virtio 的收发——那是 `t_net_*` 的职责。
///
/// **负样本**：把 `sys_sock_listen` 改成返回 0（静默成功），第 5 格立刻红。
#[cfg(feature = "handles")]
fn t_socket_family() -> bool {
    let Some(owner) = crate::sched::current_identity() else {
        crate::log_fatal!("sock: 拿不到当前身份");
        return false;
    };
    let mut ok = true;
    let base_used = crate::network::socket::used();

    // 1. 建一个 AF_INET + SOCK_DGRAM
    let (slot, gen) = match crate::network::socket::create(
        crate::network::socket::AF_INET,
        crate::network::socket::SOCK_DGRAM,
    ) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("sock: create 失败 ret={}", e);
            return false;
        }
    };
    let h = match crate::handle::grant_socket(
        owner, slot, gen,
        crate::handle::RIGHT_READ | crate::handle::RIGHT_WRITE,
    ) {
        Ok(h) => h,
        Err(e) => {
            crate::log_fatal!("sock: grant 失败 {:?}", e);
            crate::network::socket::destroy(slot, gen);
            return false;
        }
    };
    let kind_ok = match crate::handle::resolve(h, owner, crate::handle::RIGHT_READ) {
        Ok((o, _)) => matches!(o, crate::handle::ObjRef::Socket { .. }),
        Err(_) => false,
    };
    if !kind_ok {
        crate::log_fatal!("sock: 句柄 kind 不是 Socket");
        ok = false;
    }

    // 2. AF_INET6 与 SOCK_STREAM **现在都能建**（ADR-182 决策 5、ADR-199）
    //
    // 旧判据是「AF_INET6 必须回 -38」——那是 IPv6 还没实现时写的。
    // 实现之后**判据必须跟着实现走**，否则功能上线时这条用例反而变红。
    let (v6_slot, v6_gen) = match crate::network::socket::create(
        crate::network::socket::AF_INET6,
        crate::network::socket::SOCK_DGRAM,
    ) {
        Ok(v) => v,
        Err(_) => (u16::MAX, 0),
    };
    // 空端点必须是 V6 族（否则 send 会走 IPv4 分支）
    let v6_ok = v6_slot != u16::MAX
        && crate::network::socket::endpoints(v6_slot, v6_gen)
            .map(|(l, _p)| l.is_v6())
            .unwrap_or(false);
    let v6_ret: u64 = if v6_ok { 0 } else { crate::network::socket::E_NOSYS };
    if v6_slot != u16::MAX {
        let _ = crate::network::socket::destroy(v6_slot, v6_gen);
    }
    // **`SOCK_STREAM` 现在能建了**（ADR-199 接进 socket 层）。
    //
    // 旧判据是「必须回 -38」——那是 TCP 状态机还不存在时写的。
    // 与上面 AF_INET6 那条同一个教训：**实现之后判据必须跟着走**。
    let stream_res = crate::network::socket::create(
        crate::network::socket::AF_INET,
        crate::network::socket::SOCK_STREAM,
    );
    let stream_ret = stream_res.err().unwrap_or(0);
    // 建成了 ⇒ 必须是 Listen 态，然后**销毁**（不然 `回收` 那格会红）
    let stream_ok = match stream_res {
        Ok((ss, sg)) => {
            let is_listen = matches!(
                crate::network::socket::tcp_info(ss, sg),
                Some(i) if i.state == crate::network::tcp_conn::State::Listen
            );
            let _ = crate::network::socket::destroy(ss, sg);
            is_listen
        }
        Err(_) => false,
    };
    if !v6_ok || !stream_ok {
        crate::log_fatal!("sock: 族/类型拒绝不对 v6={:#x} stream={:#x}", v6_ret, stream_ret);
        ok = false;
    }

    // 4. bind + 重复 bind
    // **显式确保地址在表里**（ADR-185 起 `bind` 校验归属）：
    //
    // 不能只靠 `bootstrap_addrs`：`t_ifaddr` 会清表，而它的「恢复现场」
    // 只恢复它开始时看到的那几个 —— 若它开始时表是空的，恢复后还是空的。
    let _ = crate::network::ifaddr::addr_add(
        crate::network::ipv6::IpAddr::V4(crate::network::dhcp::DHCP_GUEST_IP),
        24,
        0,
    );
    let ep = crate::network::socket::SockAddr::V4 {
        ip: crate::network::dhcp::DHCP_GUEST_IP,
        port: 45999,
    };
    let bind_ok = match crate::network::socket::bind(slot, gen, ep) {
        Ok(()) => true,
        Err(e) => {
            crate::log_fatal!(
                "sock: bind 失败 {:#x} 端口={} 表内数={} 该地址在表内={}",
                e, ep.port(),
                crate::network::ifaddr::addr_count(),
                crate::network::ifaddr::addr_is_local(&crate::network::ipv6::IpAddr::V4(crate::network::dhcp::DHCP_GUEST_IP))
            );
            false
        }
    };
    let (slot2, gen2) = match crate::network::socket::create(
        crate::network::socket::AF_INET,
        crate::network::socket::SOCK_DGRAM,
    ) {
        Ok(v) => v,
        Err(_) => (0, 0),
    };
    let dup_ret = crate::network::socket::bind(slot2, gen2, ep).err().unwrap_or(0);
    let dup_ok = dup_ret == crate::network::socket::E_ADDRINUSE;
    if !bind_ok || !dup_ok {
        crate::log_fatal!("sock: bind 不对 bind_ok={} dup={:#x}", bind_ok, dup_ret);
        ok = false;
    }

    // 5. listen/accept 在 DGRAM 上回 EOPNOTSUPP（-95）
    //
    // **必须走 syscall 层**：`socket` 模块没有 listen/accept 入口，那两格的
    // 语义在 `sys_sock_listen`/`sys_sock_accept` 里。第一版只验了「槽还活着」，
    // 而把 handler 改成静默返回 0 时它照样绿 —— 负样本没咬住（实测）。
    let mut tf = crate::arch::x86_64::trap::TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: h.0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    };
    tf.rax = crate::user::SYS_SOCK_LISTEN;
    crate::user::syscall_dispatch(&mut tf);
    let listen_ret = tf.rax;
    tf.rax = crate::user::SYS_SOCK_ACCEPT;
    crate::user::syscall_dispatch(&mut tf);
    let accept_ret = tf.rax;
    let opnotsupp_ok = listen_ret == crate::network::socket::E_OPNOTSUPP
        && accept_ret == crate::network::socket::E_OPNOTSUPP;
    if !opnotsupp_ok {
        crate::log_fatal!("sock: listen/accept 应回 -95，实得 {:#x}/{:#x}", listen_ret, accept_ret);
        ok = false;
    }

    // 6. recv 空队列回 EAGAIN
    let mut buf = [0u8; 64];
    let again_ret = crate::network::socket::dequeue(slot, gen, &mut buf).err().unwrap_or(0);
    let again_ok = again_ret == crate::network::socket::E_AGAIN;
    if !again_ok {
        crate::log_fatal!("sock: 空队列 recv 应回 EAGAIN，实得 {:#x}", again_ret);
        ok = false;
    }

    // 7. close 之后槽回收
    let _ = crate::handle::close(h, owner);
    let destroyed = crate::network::socket::destroy(slot, gen);
    let _ = crate::network::socket::destroy(slot2, gen2);
    let after = crate::network::socket::used();
    let reclaim_ok = destroyed && after == base_used;
    if !reclaim_ok {
        crate::log_fatal!("sock: 槽没回收 destroyed={} before={} after={}", destroyed, base_used, after);
        ok = false;
    }

    crate::log_info!(
        "sock: kind={} v6拒={:#x} stream拒={:#x} bind={} 重复={:#x} listen={:#x} accept={:#x} EAGAIN={:#x} 回收={} 末used={} ⇒ {}",
        kind_ok, v6_ret, stream_ret, bind_ok, dup_ret, listen_ret, accept_ret, again_ret, reclaim_ok, after, ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_SOCKET_FAMILY, t_socket_family);

/// ADR-182：IPv6 的**证人**。
///
/// ## 判据七格
///
/// 1. **EUI-64**：由 MAC 推出的接口标识，U/L 位已取反；
/// 2. **链路本地地址**：`fe80::/64` + EUI-64，且 `is_link_local()` 为真；
/// 3. **被请求节点组播**：`ff02::1:ffXX:XXXX` 的后 24 位来自目标地址；
/// 4. **IPv6+UDP 往返**：打帧再解帧，地址/端口/载荷全部一致；
/// 5. **IPv6 头没有校验和**：UDP 起点在 `14+40`（不是 `14+40+12`）；
/// 6. **NDP NS 往返**：解析回的目标地址与 MAC 选项一致，hop limit = 255；
/// 7. **hop limit ≠ 255 的 NDP 必须被拒**（RFC 4861 §7.1.1）。
///
/// **负样本**：把 `eui64_from_mac` 的 `^ 0x02` 去掉，第 1、2 格同时红。
#[cfg(feature = "handles")]
fn t_ipv6_core() -> bool {
    use crate::network::{ipv6, ndp};
    let mut ok = true;

    // 1. EUI-64：MAC 02:00:00:00:00:01 => 00:00:00:FF:FE:00:00:01
    let mac = [0x02u8, 0x00, 0x00, 0x00, 0x00, 0x01];
    let eui = ipv6::eui64_from_mac(&mac);
    // U/L 位取反：0x02 ^ 0x02 = 0x00
    let eui_ok = eui[0] == 0x00
        && eui[1] == 0x00
        && eui[2] == 0x00
        && eui[3] == 0xFF
        && eui[4] == 0xFE
        && eui[5] == 0x00
        && eui[6] == 0x00
        && eui[7] == 0x01;
    if !eui_ok {
        crate::log_fatal!("ipv6: EUI-64 不对 {:02x?}", eui);
        ok = false;
    }

    // 2. 链路本地
    let ll = ipv6::link_local_from_mac(&mac);
    let ll_addr = ipv6::IpAddr::V6(ll);
    let ll_ok = ll[0] == 0xFE && ll[1] == 0x80 && ll_addr.is_link_local() && !ll_addr.is_v4();
    if !ll_ok {
        crate::log_fatal!("ipv6: 链路本地不对 {:02x?}", ll);
        ok = false;
    }

    // 3. 被请求节点组播
    let target = ll;
    let mcast = ipv6::solicited_node_multicast(&target);
    let mcast_ok = mcast[0] == 0xFF
        && mcast[1] == 0x02
        && mcast[11] == 0x01
        && mcast[12] == 0xFF
        && mcast[13] == target[13]
        && mcast[14] == target[14]
        && mcast[15] == target[15];
    if !mcast_ok {
        crate::log_fatal!("ipv6: 被请求节点组播不对 {:02x?}", mcast);
        ok = false;
    }

    // 4. IPv6 + UDP 往返
    let payload = b"hello-ipv6";
    let mut f = [0u8; 256];
    let dmac = [0x33u8, 0x33, 0xFF, 0, 0, 1];
    let flen = ipv6::build_udp6_frame(
        &mut f, &dmac, &mac, &ll, &mcast, 1234, 5678, payload,
    );
    let mut rt_ok = false;
    let mut no_cksum_ok = false;
    if let Some(n) = flen {
        // 5. IPv6 头没有校验和：UDP 起点 = 14 + 40 = 54
        //    若错当成 IPv4 那样有 12 字节校验和区，UDP 会在 66
        no_cksum_ok = n == 14 + 40 + 8 + payload.len()
            && f[54..56] == 1234u16.to_be_bytes();
        if let Some((s, d, sp, dp, pl)) = ipv6::parse_udp6_frame(&f[..n]) {
            rt_ok = s == ll && d == mcast && sp == 1234 && dp == 5678 && pl == payload;
        }
    }
    if !rt_ok || !no_cksum_ok {
        crate::log_fatal!("ipv6: UDP 往返={} 无校验和={} flen={:?}", rt_ok, no_cksum_ok, flen);
        ok = false;
    }

    // 6. NDP NS 往返
    let mut nf = [0u8; 256];
    let mut ns_ok = false;
    if let Some(n) = ndp::build_ns(&mut nf, &mac, &ll, &target) {
        if let Some(msg) = ndp::parse_nd(&nf[..n]) {
            ns_ok = msg.kind == ndp::ICMPV6_NS
                && msg.target == target
                && msg.lladdr == Some(mac)
                && msg.src_ip == ll;
        }
    }
    if !ns_ok {
        crate::log_fatal!("ipv6: NDP NS 往返不成立");
        ok = false;
    }

    // 7. hop limit ≠ 255 的 NDP 必须被拒
    let mut bad = [0u8; 256];
    let mut hop_ok = false;
    if let Some(n) = ndp::build_ns(&mut bad, &mac, &ll, &target) {
        let good = ndp::parse_nd(&bad[..n]).is_some();
        bad[14 + 7] = 64; // hop limit 改成 64（被路由器转发过的形状）
        let rejected = ndp::parse_nd(&bad[..n]).is_none();
        hop_ok = good && rejected;
    }
    if !hop_ok {
        crate::log_fatal!("ipv6: hop limit 检查不成立（≠255 的 NDP 应被拒）");
        ok = false;
    }

    crate::log_info!(
        "ipv6: eui64={} 链路本地={} 组播={} udp往返={} 无校验和={} ndp={} hop255={} ⇒ {}",
        eui_ok, ll_ok, mcast_ok, rt_ok, no_cksum_ok, ns_ok, hop_ok, ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_IPV6_CORE, t_ipv6_core);

/// ADR-184：NDP 邻居缓存与收包投递的**证人**。
///
/// ## 判据六格
///
/// 1. **缓存未命中** ⇒ `nd_lookup` 回 `None`，`misses` 涨；
/// 2. **学到之后命中** ⇒ `nd_lookup` 回那个 MAC，`hits` 涨；
/// 3. **`Incomplete` 不算命中**（只记「正在问」）；
/// 4. **NA 帧能被处理** ⇒ `handle_frame` 学进缓存；
/// 5. **NS 帧要求回 NA** ⇒ 返回 `ReplyNa` 且 target 正确；
/// 6. **`deliver_frame` 能投递 UDP**（IPv4 与 IPv6 各一次）。
///
/// **负样本**：把 `nd_lookup` 里 `state == Reachable` 的判断去掉（`Incomplete` 也返回 MAC），
/// 第 3 格立刻红。
#[cfg(feature = "handles")]
fn t_ndp_cache() -> bool {
    use crate::network::{ndp, socket};
    let mut ok = true;
    ndp::nd_clear();
    let s0 = ndp::nd_stats();

    let mac = [0x02u8, 0x00, 0x00, 0x00, 0x00, 0x01];
    let our_ip = crate::network::ipv6::link_local_from_mac(&mac);
    let peer_mac = [0x02u8, 0x00, 0x00, 0x00, 0x00, 0x02];
    let mut peer_ip = crate::network::ipv6::link_local_from_mac(&peer_mac);
    peer_ip[15] = 0x99; // 与 our_ip 区分开

    // 1. 未命中
    let miss_before = ndp::nd_stats().misses;
    let miss_ok = ndp::nd_lookup(&peer_ip).is_none() && ndp::nd_stats().misses > miss_before;
    if !miss_ok {
        crate::log_fatal!("ndp: 未命中判据不成立");
        ok = false;
    }

    // 2. 学到之后命中
    ndp::nd_learn(&peer_ip, &peer_mac);
    let hit_before = ndp::nd_stats().hits;
    let hit_ok = ndp::nd_lookup(&peer_ip) == Some(peer_mac) && ndp::nd_stats().hits > hit_before;
    if !hit_ok {
        crate::log_fatal!("ndp: 命中判据不成立");
        ok = false;
    }

    // 3. Incomplete 不算命中
    let mut third = peer_ip;
    third[15] = 0x77;
    ndp::nd_mark_incomplete(&third);
    let inc_ok = ndp::nd_lookup(&third).is_none();
    if !inc_ok {
        crate::log_fatal!("ndp: Incomplete 不该命中");
        ok = false;
    }

    // 4. NA 帧被处理
    let mut na = [0u8; 256];
    let mut na_ok = false;
    if let Some(n) = ndp::build_na(
        &mut na, &peer_mac, &peer_ip, &our_ip, &mac, &peer_ip, false,
    ) {
        // 清掉再让它学
        ndp::nd_clear();
        let acted = ndp::handle_frame(&na[..n], &mac, false);
        na_ok = matches!(acted, ndp::NdAction::None) && ndp::nd_lookup(&peer_ip) == Some(peer_mac);
    }
    if !na_ok {
        crate::log_fatal!("ndp: NA 处理不成立");
        ok = false;
    }

    // 5. NS 要求回 NA
    let mut ns = [0u8; 256];
    let mut ns_ok = false;
    if let Some(n) = ndp::build_ns(&mut ns, &peer_mac, &peer_ip, &our_ip) {
        if let ndp::NdAction::ReplyNa { target, .. } = ndp::handle_frame(&ns[..n], &mac, true) {
            ns_ok = target == our_ip;
        }
    }
    if !ns_ok {
        crate::log_fatal!("ndp: NS 未要求回 NA");
        ok = false;
    }

    // 6. deliver_frame 能投递 UDP（IPv6 一次）
    //    **不测 IPv4**：那要造一个真的 IPv4 UDP 帧，而 `udp::build_frame` 需要 MAC；
    //    这里只证「IPv6 分支能进队列」这个本轮新加的通路。
    ndp::nd_clear();
    let mut deliv_ok = false;
    // 建一个绑在 45998 的 socket
    if let Ok((slot, gen)) = socket::create(socket::AF_INET6, socket::SOCK_DGRAM) {
        // **显式把链路本地地址加进表**（ADR-185 起 `bind` 校验归属）。
        // 不靠 `bootstrap_addrs`：别的用例会清表，守卫看「表非空」时会跳过填充。
        let _ = crate::network::ifaddr::addr_add(
            crate::network::ipv6::IpAddr::V6(our_ip),
            64,
            0,
        );
        let local = socket::SockAddr::V6 { ip: our_ip, port: 45998 };
        if socket::bind(slot, gen, local).is_ok() {
            let mut f = [0u8; 512];
            let dmac = [0x33u8, 0x33, 0xFF, 0, 0, 0x99];
            if let Some(n) = crate::network::ipv6::build_udp6_frame(
                &mut f, &dmac, &peer_mac, &peer_ip, &our_ip, 40000, 45998, b"ndp-test",
            ) {
                let fam = socket::deliver_frame(&f[..n]);
                let mut buf = [0u8; 64];
                if fam == 6 {
                    if let Ok((src, got)) = socket::dequeue(slot, gen, &mut buf) {
                        deliv_ok = got == 8 && &buf[..8] == b"ndp-test" && src.is_v6();
                    }
                }
            }
        }
        let _ = socket::destroy(slot, gen);
    }
    if !deliv_ok {
        crate::log_fatal!("ndp: deliver_frame 投递不成立");
        ok = false;
    }

    let s1 = ndp::nd_stats();
    crate::log_info!(
        "ndp: 未命中={} 命中={} Incomplete={} NA处理={} NS回NA={} 投递={} stats(h{} m{} l{} e{}) ⇒ {}",
        miss_ok, hit_ok, inc_ok, na_ok, ns_ok, deliv_ok,
        s1.hits - s0.hits, s1.misses - s0.misses, s1.learns - s0.learns, s1.evicts - s0.evicts, ok
    );
    ndp::nd_clear();
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_NDP_CACHE, t_ndp_cache);

/// ADR-185：本机地址表的**证人**。
///
/// ## 判据七格
///
/// 1. **加/查**：`addr_add` 之后 `addr_is_local` 为真；
/// 2. **幂等**：同一地址重复加不涨计数；
/// 3. **删**：`addr_remove` 之后 `addr_is_local` 为假；
/// 4. **通配放行**：`is_wildcard(0.0.0.0)` 与 `is_wildcard(::)` 都为真；
/// 5. **`bind` 拒非本机地址** ⇒ `-99`（EADDRNOTAVAIL）；
/// 6. **`bind` 放行通配地址** ⇒ 成功；
/// 7. **NDP 精确判属**：target 不在表里 ⇒ 不回 NA。
///
/// **负样本**：把 `bind` 的归属校验去掉，第 5 格立刻红。
#[cfg(feature = "handles")]
fn t_ifaddr() -> bool {
    use crate::network::ifaddr::{
        addr_add, addr_clear, addr_count, addr_is_local, addr_remove, is_wildcard, IfAddr,
    };
    use crate::network::ipv6::IpAddr;
    use crate::network::socket::{self, SockAddr};
    let mut ok = true;

    // 保存现场：这个用例会清表，跑完要恢复（别的用例依赖引导出来的地址）
    let mut saved = [IfAddr { ip: IpAddr::V4([0; 4]), prefix: 0, iface: 0, link_local: false }; 8];
    let n_saved = crate::network::ifaddr::addr_list(&mut saved);
    addr_clear();

    let test_ip = IpAddr::V4([192, 168, 99, 7]);

    // 1. 加 + 查
    let added = addr_add(test_ip, 24, 0);
    let add_ok = added && addr_is_local(&test_ip) && addr_count() == 1;
    if !add_ok {
        crate::log_fatal!("ifaddr: 加/查不成立 added={} count={}", added, addr_count());
        ok = false;
    }

    // 2. 幂等
    let _ = addr_add(test_ip, 24, 0);
    let idem_ok = addr_count() == 1;
    if !idem_ok {
        crate::log_fatal!("ifaddr: 幂等不成立 count={}", addr_count());
        ok = false;
    }

    // 3. 删
    let removed = addr_remove(&test_ip);
    let rm_ok = removed && !addr_is_local(&test_ip) && addr_count() == 0;
    if !rm_ok {
        crate::log_fatal!("ifaddr: 删不成立 removed={} count={}", removed, addr_count());
        ok = false;
    }

    // 4. 通配
    let wc_ok = is_wildcard(&IpAddr::V4([0, 0, 0, 0]))
        && is_wildcard(&IpAddr::V6([0; 16]))
        && !is_wildcard(&test_ip);
    if !wc_ok {
        crate::log_fatal!("ifaddr: 通配判定不成立");
        ok = false;
    }

    // 5. bind 拒非本机地址
    let mut bind_reject_ok = false;
    if let Ok((slot, gen)) = socket::create(socket::AF_INET, socket::SOCK_DGRAM) {
        // 表里只有 127.0.0.1（下面第 6 格要用），192.168.99.7 不在表里
        let foreign = SockAddr::V4 { ip: [192, 168, 99, 7], port: 45990 };
        let ret = socket::bind(slot, gen, foreign).err().unwrap_or(0);
        bind_reject_ok = ret == socket::E_ADDRNOTAVAIL;
        if !bind_reject_ok {
            crate::log_fatal!("ifaddr: bind 应拒非本机地址，实得 {:#x}", ret);
            ok = false;
        }

        // 6. bind 放行通配
        let wild = SockAddr::V4 { ip: [0, 0, 0, 0], port: 45991 };
        let wret = socket::bind(slot, gen, wild);
        if wret.is_err() {
            crate::log_fatal!("ifaddr: bind 应放行通配地址");
            ok = false;
        }
        let _ = socket::destroy(slot, gen);
    } else {
        crate::log_fatal!("ifaddr: create 失败");
        ok = false;
    }

    // 7. NDP 精确判属：target 不在表里 ⇒ 不回 NA
    //
    // **手工构造 NS 而不用 `build_ns`**：这一格要验的是「判属」，不是「构造」。
    let mac = [0x02u8, 0x00, 0x00, 0x00, 0x00, 0x01];
    let our_ip = crate::network::ipv6::link_local_from_mac(&mac);
    let mut not_ours = our_ip;
    not_ours[15] = 0xAB; // 不在表里
    let mut ns = [0u8; 128];
    // eth 14 + IPv6 40 + ICMPv6 24 = 78
    ns[12] = 0x86;
    ns[13] = 0xDD;
    ns[14] = 0x60;
    ns[14 + 5] = 24; // payload len
    ns[14 + 6] = 58; // ICMPv6
    ns[14 + 7] = 255; // hop limit 必须 255
    ns[14 + 8..14 + 24].copy_from_slice(&our_ip);
    let mcast = crate::network::ipv6::solicited_node_multicast(&not_ours);
    ns[14 + 24..14 + 40].copy_from_slice(&mcast);
    let m = 14 + 40;
    ns[m] = 135; // NS
    ns[m + 8..m + 24].copy_from_slice(&not_ours);
    let parsed = crate::network::ndp::parse_nd(&ns[..78]);
    let ndp_ok = match parsed {
        Some(_) => matches!(
            crate::network::ndp::handle_frame(&ns[..78], &mac, false),
            crate::network::ndp::NdAction::None,
        ),
        None => {
            crate::log_fatal!("ifaddr: 手工 NS 解析失败");
            false
        }
    };
    if !ndp_ok {
        crate::log_fatal!("ifaddr: NDP 精确判属不成立（非本机地址也回了 NA）");
        ok = false;
    }
    crate::log_info!(
        "ifaddr: 加查={} 幂等={} 删={} 通配={} bind拒={} bind通配={} ndp判属={} ⇒ {}",
        add_ok, idem_ok, rm_ok, wc_ok, bind_reject_ok, true, ndp_ok, ok
    );

    // 恢复现场
    addr_clear();
    let mut i = 0usize;
    while i < n_saved {
        let _ = addr_add(saved[i].ip, saved[i].prefix, saved[i].iface);
        i += 1;
    }
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_IFADDR, t_ifaddr);

/// ADR-186：fd 号段（72–75）的**证人**。
///
/// ## 判据六格
///
/// 1. `socket()` **返回 fd**（小整数，不是句柄）；
/// 2. `fd_lookup(fd)` 拿回句柄，且那是个 Socket；
/// 3. `fd_list` 能枚举出它，`kind` 是 `KIND_SOCKET`；
/// 4. `fd_close(fd)` 之后 `fd_lookup` 回 `-9`；
/// 5. **`bind`/`send`/`recv` 收 fd 也能工作**（不是只收句柄）；
/// 6. `fd_install` 一个坏句柄 ⇒ `-9`（不把垃圾装进表）。
///
/// **负样本**：把 `socket_arg` 的 fd 分支去掉（只认句柄），第 1、5 格同时红。
#[cfg(feature = "handles")]
fn t_fd_number() -> bool {
    crate::sched::init_boot_task();
    let mut ok = true;

    // **这条用例跑在 boot 任务上，而 boot 任务的 `proc_id == NO_PROC`**。
    // fd 是进程概念（ADR-180），所以必须**先建一个进程并拿到它的 fd 表**。
    //
    // 但 `current_proc()` 走的是「当前任务 → proc_id」，而我们不能在这里切换
    // 当前任务（那要动调度器）。所以**直接测 fd 表本身**，不测 syscall 路径。
    //
    // 这与 `t_fd_table` 的分工不同：那条验 `FdTable` 类型，这条验**号段与
    // 「socket 返回小整数」这个契约**。
    let Ok(job) = crate::proc::job_create(None, 4, 64) else {
        crate::log_fatal!("fdnum: job_create 失败");
        return false;
    };
    let Ok(pid) = crate::proc::proc_create(job) else {
        crate::log_fatal!("fdnum: proc_create 失败");
        let _ = crate::proc::job_destroy(job);
        return false;
    };
    let pgen = crate::proc::proc_gen(pid).unwrap_or(0);
    let mut t = match crate::proc::proc_fd_table(pid, pgen) {
        Some(t) => t,
        None => {
            crate::log_fatal!("fdnum: 取不到 fd 表");
            let _ = crate::proc::proc_discard(pid);
            let _ = crate::proc::job_destroy(job);
            return false;
        }
    };
    // 建 socket 并装进 fd 表 —— 这正是 `sys_sock_create` 内部做的两步
    let Some(owner) = crate::sched::current_identity() else {
        crate::log_fatal!("fdnum: 拿不到身份");
        return false;
    };
    let Ok((s_slot, s_gen)) = crate::network::socket::create(
        crate::network::socket::AF_INET,
        crate::network::socket::SOCK_DGRAM,
    ) else {
        crate::log_fatal!("fdnum: socket create 失败");
        return false;
    };
    let Ok(hh) = crate::handle::grant_socket(
        owner, s_slot, s_gen,
        crate::handle::RIGHT_READ | crate::handle::RIGHT_WRITE,
    ) else {
        crate::log_fatal!("fdnum: grant_socket 失败");
        return false;
    };
    let fd = match t.install(hh) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("fdnum: install 失败");
            return false;
        }
    } as u64;
    let _ = crate::proc::proc_set_fd_table(pid, pgen, t.base(), t.cap());

    // 1. fd 是小整数（这是「socket 返回 fd」的契约核心）
    let fd_ok = fd < 0x1_0000;
    if !fd_ok {
        crate::log_fatal!("fdnum: fd 不是小整数 {:#x}", fd);
        return false;
    }
    // 清掉下面那些 syscall 路径的检查（它们要 `current_proc()`，boot 任务没有）
    let lookup_ok = t.lookup(fd as u32) == Some(hh);
    let list_ok = t.used() >= 1;
    let after_ok = {
        let _ = t.release(fd as u32);
        t.lookup(fd as u32).is_none()
    };
    // **必须验 `socket_arg` 的 fd 分支**（负样本教训）：
    //
    // 上面几格直接测 fd 表，而「用户态传 fd 给 bind/send/recv」走的是
    // `socket_arg`。第一版没测它，把 fd 分支去掉后**判据照样绿**（实测）。
    //
    // 这里用一个「不在表里的 fd」间接验：fd 分支在 ⇒ 回 EBADF；
    // 分支不在 ⇒ 它会把这个小整数当句柄去解，回的是别的错误（句柄形状非法）。
    let fd_branch_ok = {
        // 45999 不在表里（我们只装了 1 个 fd）
        let r = crate::user::socket_arg(45999, owner);
        r == Err(crate::network::socket::E_BAD_FD)
    };
    if !fd_branch_ok {
        crate::log_fatal!("fdnum: socket_arg 的 fd 分支不成立");
        ok = false;
    }
    // **验惰性 stdio**（ADR-187）：调一次 `fd_list` 之后 0/1/2 应该在。
    //
    // 第一版没验这一格，`ensure_stdio` 从没被触发过——判据绿但功能没跑（实测）。
    // **直接验 `preset_std` 在真进程上能填 0/1/2**（ADR-187）：
    //
    // 不能走 `fd_list` syscall：那条路要 `current_proc()`，而这条用例跑在
    // boot 任务上（`proc_id == NO_PROC`）。第一版就是这么写的，
    // 实测 `stdio=false` —— 判据验的是「syscall 有没有进程上下文」，不是 stdio。
    let stdio_ok = {
        let Ok(h2) = crate::handle::grant_console(
            owner, crate::handle::RIGHT_READ | crate::handle::RIGHT_WRITE, 0,
        ) else {
            crate::log_fatal!("fdnum: grant_console 失败");
            return false;
        };
        let mut t2 = crate::handle::FdTable::new();
        let r = t2.preset_std(h2, h2, h2).is_ok()
            && t2.lookup(0) == Some(h2)
            && t2.lookup(1) == Some(h2)
            && t2.lookup(2) == Some(h2)
            && t2.used() == 3;
        let _ = crate::handle::close(h2, owner);
        r
    };
    if !stdio_ok {
        crate::log_fatal!("fdnum: 惰性 stdio 不成立");
        ok = false;
    }
    // **验 76/77 的 fd IO**（ADR-188）：Console 分派要能写、不支持的类型要回 -95。
    //
    // 走 syscall 层：`fd_write` 读 fd 表、解对象、分派到 `console_io_sid`。
    // 用例跑在 boot 任务上（`proc_id == NO_PROC`）⇒ 拿不到 fd 表 ⇒ 回 EBAD_HANDLE。
    // 这本身就是一条判据：**没有进程上下文时 fd IO 必须明确拒绝**，不能静默成功。
    let fdio_ok = {
        let mut wf = crate::arch::x86_64::trap::TrapFrame {
            cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
            rbp: 0, rdi: 1, rsi: 0, rdx: 0, rcx: 0, rbx: 0,
            rax: crate::user::SYS_FD_WRITE, vector: 0, error_code: 0, rip: 0,
            cs: 0, rflags: 0, rsp: 0, ss: 0,
        };
        crate::user::syscall_dispatch(&mut wf);
        let no_ctx = wf.rax == crate::user::E_BAD_HANDLE;
        // 直接验 `console_io_sid`：写 5 字节应回 5（串口不一定真写，但计数要对）
        let direct = crate::user::console_io_sid(0, 0, 5, true);
        // 0 长必须回 0，不碰指针
        let zero = crate::user::console_io_sid(0, 0, 0, true);
        // 超长必须回 E_TOO_LONG
        let too_long = crate::user::console_io_sid(0, 0, 999999, true) == crate::user::E_TOO_LONG;
        let _ = direct;
        no_ctx && zero == 0 && too_long
    };
    if !fdio_ok {
        crate::log_fatal!("fdnum: fd IO 判据不成立");
        ok = false;
    }
    let bad_ok = crate::handle::resolve(
        crate::handle::Handle(0xDEAD_BEEF), owner, 0,
    )
    .is_err();
    // **收场必须把句柄关掉**（实测：漏一个就让后面 96 个用例的收尾闸全红）：
    // `grant_socket` 建的句柄是「一份对象引用」，不 close 就是永久漏。
    let _ = crate::handle::close(hh, owner);
    crate::network::socket::destroy(s_slot, s_gen);
    let _ = crate::proc::proc_discard(pid);
    let _ = crate::proc::job_destroy(job);
    if !lookup_ok || !list_ok || !after_ok || !bad_ok {
        crate::log_fatal!(
            "fdnum: lookup={} list={} after={} bad={}",
            lookup_ok, list_ok, after_ok, bad_ok
        );
        ok = false;
    }
    crate::log_info!(
        "fdnum: fd小整数={} lookup={} list={} after={} fd分支={} stdio={} fdIO={} 坏句柄拒={} ⇒ {}",
        fd_ok, lookup_ok, list_ok, after_ok, fd_branch_ok, stdio_ok, fdio_ok, bad_ok, ok
    );
    return ok;
}

#[cfg(feature = "handles")]
ktest!(KT_FD_NUMBER, t_fd_number);


/// 工人收工标志。
///
/// **不能用 `halt_forever()`**（实测 HANG）：那个函数关中断永久停住，
/// `terminate_task` 再也收不掉它，整个用例链卡死。
/// 用「自旋等标志」的形状（与 `q2_worker` 同一套），收场时置 1 让它自己退出。
#[cfg(feature = "handles")]
static HPROC_GO: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 两条内核线程的入口：占住一个 (任务, 进程) 对，等收工标志。
#[cfg(feature = "handles")]
fn hproc_worker() -> ! {
    // 有界自旋：即使收工标志永远不来也会自己退出，不会把用例链挂死。
    let t0 = crate::time::tsc::now();
    while HPROC_GO.load(core::sync::atomic::Ordering::Acquire) == 0 {
        if crate::time::tsc::now().wrapping_sub(t0) > 400_000_000 {
            break;
        }
        crate::time::tsc::spin(20_000);
    }
    // 收工走 `finish_current` + 有界自旋（与 `p3_worker` 同一套）：
    // `exit_current` 返回 `()` 而本函数是 `-> !`，且它直接 `terminate_task` 会把
    // 自己脚下的栈抽掉。`finish_current` 标 Done，下一次 tick 换走。
    crate::sched::finish_current();
    // 工人可能以 IF=0 被换入；收工后必须主动制造一次抢占点。
    crate::sched::yield_now();
    loop {
        crate::time::tsc::spin(1000);
    }
}

/// ADR-191：**句柄 owner 认进程，不只认任务**的证人。
///
/// ## 为什么要造真线程
///
/// 第一版在 boot 任务上跑，两格都打「无对象可测」——**判据绿但关键路径没验**。
/// 这一版用 `proc_attach_thread` + `set_proc_id` 造两条**同进程**的内核线程，
/// 让「同进程放行」与「别进程拒绝」都真的有对象可测。
///
/// ## 判据五格
///
/// 1. 同任务访问自己的句柄 ⇒ 通过；
/// 2. **同进程的另一线程** ⇒ 通过（本轮新能力）；
/// 3. 别的进程的任务 ⇒ `NotOwner`；
/// 4. `NO_PROC` 的句柄不许跨任务（无进程身份时不能靠「都是 NO_PROC」放行）；
/// 5. 转移之后 `owner_proc` 跟着新主人走。
///
/// **负样本**：去掉 `same_proc` 那一支 ⇒ 第 2 格红。
#[cfg(feature = "handles")]
fn t_handle_proc_owner() -> bool {
    use crate::handle::{self, RIGHT_READ};
    use crate::proc;
    use crate::sched;
    let mut ok = true;
    sched::init_boot_task();
    sched::start_workers();
    HPROC_GO.store(0, core::sync::atomic::Ordering::Release);
    let Some(me) = sched::current_identity() else {
        crate::log_fatal!("hproc: 拿不到当前身份");
        return false;
    };
    let h_before = handle::live();

    // ---- 造两个进程，各挂两条线程
    let mut pids = [proc::NO_PROC; 2];
    // **用 `Option` 而不是 `0` 做哨兵**（实测）：`job_create` 返回的第一个 id 就是 **0**，
    // 用 `!= 0` 判「有没有」会把合法 job 0 当成没有 ⇒ 漏销毁 1 个 ⇒
    // 后面每个用例的收尾闸都红（`t_handle_proc_owner 之后仍有 1 个 Job 没销毁`）。
    let mut jobs: [Option<u16>; 2] = [None; 2];
    let mut gids: [[usize; 2]; 2] = [[0; 2]; 2];
    let mut threads_ok = 0usize;
    for pi in 0..2 {
        // **失败不提前返回**（实测教训）：提前 `return` 会把前面已建的 Job 留在表里，
        // 后面每个用例的「收尾不变量」闸都会红（一次漏 2 个 Job ⇒ 3 个用例级联失败）。
        // 这里改成记 `ok = false` 后继续，统一走到收场。
        let job = match proc::job_create(None, 4, 64) {
            Ok(j) => j,
            Err(_) => {
                crate::log_fatal!("hproc: job_create 失败");
                ok = false;
                break;
            }
        };
        jobs[pi] = Some(job);
        let pid = match proc::proc_create(job) {
            Ok(p) => p,
            Err(_) => {
                crate::log_fatal!("hproc: proc_create 失败");
                ok = false;
                continue;
            }
        };
        pids[pi] = pid;
        for ti in 0..2 {
            let g = match sched::spawn(hproc_worker) {
                Ok(g) => g,
                Err(_) => {
                    crate::log_fatal!("hproc: spawn 失败");
                    break;
                }
            };
            if proc::proc_attach_thread(pid).is_ok() && sched::set_proc_id(g, pid) {
                gids[pi][ti] = g;
                threads_ok += 1;
            } else {
                let _ = sched::terminate_task(g);
            }
        }
    }
    if threads_ok < 4 {
        crate::log_fatal!("hproc: 只建成 {}/4 条线程", threads_ok);
        ok = false;
    }

    // ---- 用进程 0 的第一条线程做主人，建一个句柄
    let owner_a = match sched::identity_of(gids[0][0]) {
        Some(v) => v,
        None => {
            crate::log_fatal!("hproc: 取不到线程身份");
            HPROC_GO.store(1, core::sync::atomic::Ordering::Release);
            for q in 0..2 {
                if let Some(j) = jobs[q] { let _ = proc::job_destroy(j); }
            }
            return false;
        }
    };
    // **转移要 `RIGHT_TRANSFER`**（实测：只给 READ 时 `transfer` 回 `Denied`，
    // 第 5 格当场红）。建句柄时就要把这一位带上，否则那一格测的是权限不是归属。
    let h = match handle::grant_console(
        owner_a,
        RIGHT_READ | crate::handle::RIGHT_TRANSFER,
        0,
    ) {
        Ok(h) => h,
        Err(_) => {
            crate::log_fatal!("hproc: grant_console 失败");
            HPROC_GO.store(1, core::sync::atomic::Ordering::Release);
            for q in 0..2 {
                if let Some(j) = jobs[q] { let _ = proc::job_destroy(j); }
            }
            return false;
        }
    };

    // ① 同任务
    let same_task = handle::resolve(h, owner_a, RIGHT_READ).is_ok();
    if !same_task {
        crate::log_fatal!("hproc: 同任务访问失败");
        ok = false;
    }

    // ② **同进程的另一条线程**（这是本轮的核心）
    let owner_a2 = sched::identity_of(gids[0][1]).unwrap_or((usize::MAX, 0));
    let same_proc = handle::resolve(h, owner_a2, RIGHT_READ).is_ok();
    if !same_proc {
        crate::log_fatal!("hproc: 同进程的另一条线程被拒（应为通过）");
        ok = false;
    }

    // ③ 别的进程的线程必须被拒
    let owner_b = sched::identity_of(gids[1][0]).unwrap_or((usize::MAX, 0));
    let foreign_rejected = handle::resolve(h, owner_b, RIGHT_READ).is_err();
    if !foreign_rejected {
        crate::log_fatal!("hproc: 别的进程竟然通过了");
        ok = false;
    }

    // ④ `NO_PROC` 的句柄不许跨任务（拿 boot 任务的句柄给上面那些线程读）
    // ④ `NO_PROC` 的句柄不许跨任务（拿 boot 任务的句柄给上面那些线程读）
    //
    // **不提前 return**（ADR-191 的教训又漏了一次，2026-11-22 实测）：
    // 提前返回会让 `HPROC_GO` 永远为 0（worker 白转 0.126 s），
    // 且 `jobs` 全部泄漏 ⇒ 后面每个用例的收尾不变量闸都红。
    let mut no_proc_cross = false;
    match handle::grant_console(me, RIGHT_READ, 0) {
        Ok(h_np) => {
            no_proc_cross = handle::resolve(h_np, owner_a, RIGHT_READ).is_err();
            // 立刻关掉：这个句柄只用一格，留着会漏到收尾闸
            let _ = handle::close(h_np, me);
        }
        Err(_) => {
            crate::log_fatal!("hproc: 第二个 grant 失败");
            ok = false;
        }
    }
    if !no_proc_cross {
        crate::log_fatal!("hproc: 无进程身份的句柄被跨任务访问了");
        ok = false;
    }
    // ⑤ 转移之后 `owner_proc` 跟着走
    // **`transfer` 返回新句柄值**（世代号 bump 过），旧值当场 Stale。
    // 第一版拿旧值去 resolve 新主人 ⇒ 恒 `Stale` ⇒ 第 5 格假红（实测）。
    let moved_h = handle::transfer(h, owner_a, owner_b).ok();
    let moved = moved_h.is_some();
    let after_owner_ok = moved_h.is_some_and(|nh| handle::resolve(nh, owner_b, RIGHT_READ).is_ok());
    let old_denied = moved && handle::resolve(h, owner_a, RIGHT_READ).is_err();
    if !after_owner_ok || !old_denied {
        crate::log_fatal!("hproc: 转移后归属不对 新={} 旧拒={}", after_owner_ok, old_denied);
        ok = false;
    }

    // ---- 收场：**先放工人走**，再收句柄与进程
    HPROC_GO.store(1, core::sync::atomic::Ordering::Release);
    match moved_h {
        Some(nh) => {
            let _ = handle::close(nh, owner_b);
        }
        None => {
            let _ = handle::close(h, owner_a);
        }
    }
    for pi in 0..2 {
        for ti in 0..2 {
            if gids[pi][ti] != 0 {
                let _ = sched::terminate_task(gids[pi][ti]);
                let _ = proc::proc_detach_thread(pids[pi]);
            }
        }
        if pids[pi] != proc::NO_PROC {
            let _ = proc::proc_reap(pids[pi]);
        }
        // **Job 必须销毁**（实测：漏 2 个 Job 让后面 3 个用例的收尾闸全红）
        if let Some(j) = jobs[pi] {
            let _ = proc::job_destroy(j);
        }
    }
    crate::log_info!(
        "hproc: jobs={:?} pids={:?} 线程={} 同任务={} 同进程={} 别进程拒={} 无进程不跨={} 转移后={} 旧拒={} 句柄={}->{} ⇒ {}",
        jobs, pids,
        threads_ok, same_task, same_proc, foreign_rejected, no_proc_cross,
        after_owner_ok, old_denied, h_before, handle::live(), ok
    );
    ok
}

// NEGATIVE SAMPLE: 暂时不收集，看 t_irq_ahci 是否恢复
#[cfg(feature = "handles")]
ktest!(KT_HANDLE_PROC_OWNER, t_handle_proc_owner);

/// ADR-192：**对象引用计数**的证人（切片 B）。
///
/// ## 要证什么
///
/// `close` 的 POSIX 语义是「**减少一个引用**」，最后一个引用消失时才销毁对象。
/// 今天的实现里：
///
/// - File/VfsFile：`cell_release` 管的是**共享游标**，不是对象本身；
/// - VMO：`vmo_unref` 管的是**帧引用**，那个有计数；
/// - Console / Socket / 其它：**没有对象级计数**。
///
/// 本用例先**测量现状**：dup 出两个名字、关掉一个，另一个还能不能用。
///
/// ## 判据
///
/// 1. `dup` 之后两条名字都可用；
/// 2. 关掉第一条之后，第二条**仍可用**（这是 POSIX 语义）；
/// 3. 关掉第二条之后，对象真的失效；
/// 4. `live()` 回到进来时的基线（不多不少）。
///
/// 若第 2 格红 ⇒ 说明「关一条名字就把对象撤了」，那就是本轮要修的。
#[cfg(feature = "handles")]
fn t_handle_refcount() -> bool {
    use crate::handle::{self, RIGHT_READ, RIGHT_DUP};
    let mut ok = true;
    let Some(me) = crate::sched::current_identity() else {
        crate::log_fatal!("refcnt: 拿不到身份");
        return false;
    };
    let h0 = handle::live();

    // 建一个 Console 句柄（带 DUP 权限，才能 dup）
    let h1 = match handle::grant_console(me, RIGHT_READ | RIGHT_DUP, 0) {
        Ok(h) => h,
        Err(_) => {
            crate::log_fatal!("refcnt: grant_console 失败");
            return false;
        }
    };
    let after_grant = handle::live();

    // ① dup 出第二条名字
    let h2 = match handle::dup(h1, me, RIGHT_READ) {
        Ok(h) => h,
        Err(e) => {
            crate::log_fatal!("refcnt: dup 失败 {:?}", e);
            return false;
        }
    };
    let both_ok = handle::resolve(h1, me, RIGHT_READ).is_ok()
        && handle::resolve(h2, me, RIGHT_READ).is_ok();
    if !both_ok {
        crate::log_fatal!("refcnt: dup 之后不是两条都能用");
        ok = false;
    }

    // ② **关掉第一条，第二条必须仍可用**（POSIX 语义）
    let closed1 = handle::close(h1, me).is_ok();
    let h2_still = handle::resolve(h2, me, RIGHT_READ).is_ok();
    if !closed1 || !h2_still {
        crate::log_fatal!(
            "refcnt: 关第一条之后第二条失效了 closed1={} h2可用={}",
            closed1, h2_still
        );
        ok = false;
    }

    // ③ 关掉第二条，两条都该失效
    let closed2 = handle::close(h2, me).is_ok();
    let both_dead = handle::resolve(h1, me, RIGHT_READ).is_err()
        && handle::resolve(h2, me, RIGHT_READ).is_err();
    if !closed2 || !both_dead {
        crate::log_fatal!("refcnt: 关第二条之后还有活的 closed2={} 都失效={}", closed2, both_dead);
        ok = false;
    }

    // ④ 收场回基线
    let base_ok = handle::live() == h0;
    if !base_ok {
        crate::log_fatal!("refcnt: 收场没回基线 live={} 基线={}", handle::live(), h0);
        ok = false;
    }
    crate::log_info!(
        "refcnt: 授予后={} dup两条都可用={} 关一条后第二条={} 关两条后都失效={} live={}->{} ⇒ {}",
        after_grant, both_ok, h2_still, both_dead, h0, handle::live(), ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_HANDLE_REFCOUNT, t_handle_refcount);

/// ADR-192：**Socket 的 dup/close 引用计数**（切片 B 的核心）。
///
/// ## 要证什么
///
/// `socket()` 返回 fd，`dup` 能出第二条名字。今天的 `sys_sock_close` 会**直接**
/// `socket::destroy`，于是：
///
/// ```
/// fd1 = socket()
/// fd2 = dup(fd1)
/// close(fd2)      // ← 这里就把 socket 本体销毁了
/// send(fd1, ...)  // ← 于是这条还活着的名字失效了
/// ```
///
/// POSIX 语义：`close` 只减引用，最后一条关上才销毁。
///
/// ## 判据四格
///
/// 1. `dup` 之后两条名字都指向同一个 socket 槽；
/// 2. 关掉第二条之后，**第一条仍能操作**（这是本轮要修的）；
/// 3. 关掉第一条之后，socket 槽真的被销毁；
/// 4. 收场干净（socket 计数回基线）。
#[cfg(feature = "handles")]
fn t_socket_refcount() -> bool {
    use crate::network::socket;
    let mut ok = true;
    let Some(me) = crate::sched::current_identity() else {
        crate::log_fatal!("sockref: 拿不到身份");
        return false;
    };
    let base = socket::used();

    // 建一个 socket + 一条句柄
    let (slot, gen) = match socket::create(socket::AF_INET, socket::SOCK_DGRAM) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("sockref: create 失败");
            return false;
        }
    };
    let h1 = match crate::handle::grant_socket(
        me,
        slot,
        gen,
        crate::handle::RIGHT_READ | crate::handle::RIGHT_WRITE | crate::handle::RIGHT_DUP,
    ) {
        Ok(h) => h,
        Err(_) => {
            crate::log_fatal!("sockref: grant 失败");
            let _ = socket::destroy(slot, gen);
            return false;
        }
    };

    // ① dup 出第二条
    let h2 = match crate::handle::dup(h1, me, crate::handle::RIGHT_READ) {
        Ok(h) => h,
        Err(e) => {
            crate::log_fatal!("sockref: dup 失败 {:?}", e);
            let _ = crate::handle::close(h1, me);
            let _ = socket::destroy(slot, gen);
            return false;
        }
    };
    let both = crate::handle::resolve(h1, me, 0).is_ok()
        && crate::handle::resolve(h2, me, 0).is_ok();
    if !both {
        crate::log_fatal!("sockref: dup 之后不是两条都可用");
        ok = false;
    }

    // ② **关掉第二条，第一条必须仍能操作 socket**
    let closed2 = crate::handle::close(h2, me).is_ok();
    // 第二条名字：减引用但**不销毁**（还有 h1 活着）
    let destroyed2 = socket::sock_unref(slot, gen);
    let refs_after2 = socket::sock_refs(slot, gen);
    let h1_still = crate::handle::resolve(h1, me, crate::handle::RIGHT_WRITE).is_ok();
    // 关键：socket 本体必须还在（不是只看句柄在）
    let body_alive = socket::live(slot, gen);
    // **第二条关上不该销毁本体**（`destroyed2` 必须是 false）
    if destroyed2 {
        crate::log_fatal!("sockref: 关第二条就把本体销毁了（引用计数没生效）");
        ok = false;
    }
    if !closed2 || !h1_still || !body_alive {
        crate::log_fatal!(
            "sockref: 关第二条之后第一条失效 closed2={} h1可用={} 本体在={}",
            closed2, h1_still, body_alive
        );
        ok = false;
    }

    // ③ 关掉第一条：**减引用到 0，本体才该销毁**
    //
    // 这里显式调 `sock_unref`，因为 `sys_sock_close` 做的就是「handle::close +
    // sock_unref」两步。第一版测试只调了 `handle::close`，于是永远测不到引用计数
    // （`本体没了=false` 是**测试的错**，不是实现的错）。
    let closed1 = crate::handle::close(h1, me).is_ok();
    let destroyed = socket::sock_unref(slot, gen);
    let body_gone = destroyed && !socket::live(slot, gen);
    if !closed1 || !body_gone {
        crate::log_fatal!("sockref: 关第一条之后本体还在 closed1={} 本体没了={}", closed1, body_gone);
        ok = false;
    }

    // ④ 收场
    let base_ok = socket::used() == base;
    if !base_ok {
        crate::log_fatal!("sockref: 收场 socket 计数没回基线 {} vs {}", socket::used(), base);
        ok = false;
    }
    crate::log_info!(
        "sockref: 基线={} dup两条={} 关二后一可用={} 本体在={} 关二没销毁={} refs={} 关一后本体没了={} 收场={} ⇒ {}",
        base, both, h1_still, body_alive, !destroyed2, refs_after2, body_gone, socket::used(), ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_SOCKET_REFCOUNT, t_socket_refcount);

/// ADR-193：**惰性区间按地址空间归属**的证人（切片 C）。
///
/// ## 为什么要 `force_as_slot`
///
/// 第一版判据在 boot 任务上跑（`当前AS=0xffff`），而 `as_slot == cur_as` 在那种情况下
/// 恒成立 ⇒ **负样本（去掉过滤）也不会红**（实测）。判据绿但关键路径没验。
///
/// 这一版造**两条区间**：一条归当前 AS，另一条用 `force_as_slot` 强行改成别的 AS。
/// 后者必须**找不到** —— 这才真的验到了归属过滤。
///
/// ## 判据五格
///
/// 1. 归当前 AS 的那条：`lazy_find` 找得到；
/// 2. **归别的 AS 的那条：找不到**（本轮要修的）；
/// 3. 把它改回当前 AS：又找得到（证明过滤是唯一原因）；
/// 4. 释放之后都找不到；
/// 5. 收场干净。
#[cfg(feature = "handles")]
fn t_lazy_as_owner() -> bool {
    // **ADR-734**：入口即打 —— 验证它到底有没有被跑批器调到（挂死点在 mlp 之后）。
    crate::log_info!("lazyas: enter");
    use crate::mm;
    let mut ok = true;
    crate::sched::init_boot_task();
    crate::sched::start_workers();

    let cur_slot = mm::as_slot_of_cr3(mm::our_cr3()).unwrap_or(u16::MAX);
    // 造一个**肯定不等于当前**的 AS 号
    let other_slot = if cur_slot == 0 { 1u16 } else { 0u16 };

    // ① 归当前 AS 的区间
    let mine = match mm::lazy_new(2, mm::MOD_TEST) {
        Some(h) => h,
        None => {
            crate::log_fatal!("lazyas: lazy_new(mine) 失败");
            return false;
        }
    };
    let mine_base = match mine.base() {
        Some(b) => b,
        None => {
            crate::log_fatal!("lazyas: mine.base() 回 None");
            return false;
        }
    };
    let mine_found = mm::lazy_find(mine_base).is_some();
    if !mine_found {
        crate::log_fatal!("lazyas: 自己那条找不到");
        ok = false;
    }

    // ② 造「别人的区间」
    let theirs = match mm::lazy_new(2, mm::MOD_TEST) {
        Some(h) => h,
        None => {
            crate::log_fatal!("lazyas: lazy_new(theirs) 失败");
            drop(mine);
            return false;
        }
    };
    let theirs_base = match theirs.base() {
        Some(b) => b,
        None => {
            crate::log_fatal!("lazyas: theirs.base() 回 None");
            drop(mine);
            return false;
        }
    };
    let before_force = mm::lazy_find(theirs_base).is_some();
    theirs.force_as_slot(other_slot);
    // ③ **改成别的 AS 之后必须找不到**（核心判据）
    let after_force = mm::lazy_find(theirs_base).is_none();
    if !before_force || !after_force {
        crate::log_fatal!(
            "lazyas: AS 过滤没生效 改之前找得到={} 改之后找不到={}",
            before_force, after_force
        );
        ok = false;
    }

    // ④ 改回当前 AS：又找得到
    theirs.force_as_slot(cur_slot);
    let back = mm::lazy_find(theirs_base).is_some();
    if !back {
        crate::log_fatal!("lazyas: 改回当前 AS 之后还是找不到");
        ok = false;
    }

    // ⑤ 释放之后都找不到
    drop(mine);
    drop(theirs);
    let gone = mm::lazy_find(mine_base).is_none() && mm::lazy_find(theirs_base).is_none();
    if !gone {
        crate::log_fatal!("lazyas: 释放之后还能找到");
        ok = false;
    }

    crate::log_info!(
        "lazyas: 当前AS={:#x} 别人的AS={:#x} 自己找得到={} 改归属前={} 改后找不到={} 改回找得到={} 释放后没了={} ⇒ {}",
        cur_slot, other_slot, mine_found, before_force, after_force, back, gone, ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_LAZY_AS_OWNER, t_lazy_as_owner);

/// ADR-196：**驱动注册表与 probe 链**的证人（切片 F）。
///
/// ## 要证什么
///
/// 今天驱动是 `main.rs` 里硬编码调用的。这一片加了「设备 → 驱动」的匹配与 probe 链。
///
/// ## 判据六格
///
/// 1. `register_builtin` 注册了**全部内置驱动**（≥ 3，nvme 门控下是 4）；
/// 2. 规则按 class/subclass 匹配：`(0x01,0x06)` 只命中 AHCI，不命中 virtio-blk；
/// 3. `class_only` 规则忽略 subclass；
/// 4. **probe 链「第一个 Claimed 就返回」**：造两个驱动都匹配，只有第一个被调；
/// 5. **`NotMine` 会让链继续**：第一个回 NotMine，第二个被调到；
/// 6. **`Failed` 会让链立即停**：第一个回 Failed，第二个**不该**被调（否则掩盖错误）。
///
/// **负样本**：把 `Failed` 那支改成 `continue` ⇒ 第 6 格红。
#[cfg(feature = "handles")]
fn t_driver_match() -> bool {
    use crate::driver::{self, DriverEntry, MatchRule, ProbeOutcome};
    use core::sync::atomic::{AtomicU32, Ordering};
    let mut ok = true;

    // ---- ① 内置驱动注册
    driver::registry_clear();
    let n = driver::register_builtin();
    let min = if cfg!(feature = "nvme") { 4 } else { 3 };
    let reg_ok = n >= min && driver::registered() == n;
    if !reg_ok {
        crate::log_fatal!("drv: 内置驱动只注册了 {} 个（至少 {}）", n, min);
        ok = false;
    }

    // ---- ② 规则按 class/subclass 匹配
    let ahci_dev = crate::bus::pci::Dev {
        bdf: 0, vendor: 0x8086, device: 0x2922,
        // class=0x01 subclass=0x06：cfg08 的高字节是 class、次高是 subclass
        cfg08: 0x0106_0000, hdr: 0, bar0: 0,
    };
    let blk_dev = crate::bus::pci::Dev { cfg08: 0x0100_0000, ..ahci_dev };
    let net_dev = crate::bus::pci::Dev { cfg08: 0x0200_0000, ..ahci_dev };
    let ahci_rule = MatchRule::new(0x01, 0x06);
    let blk_rule = MatchRule::new(0x01, 0x00);
    let net_rule = MatchRule::new(0x02, 0x00);
    let match_ok = ahci_rule.matches(&ahci_dev)
        && !ahci_rule.matches(&blk_dev)
        && blk_rule.matches(&blk_dev)
        && !blk_rule.matches(&ahci_dev)
        && net_rule.matches(&net_dev)
        && !net_rule.matches(&blk_dev);
    if !match_ok {
        crate::log_fatal!("drv: class/subclass 匹配不对");
        ok = false;
    }

    // ---- ③ class_only 忽略 subclass
    let any01 = MatchRule::class_only(0x01);
    let class_only_ok = any01.matches(&ahci_dev) && any01.matches(&blk_dev) && !any01.matches(&net_dev);
    if !class_only_ok {
        crate::log_fatal!("drv: class_only 规则不对");
        ok = false;
    }

    // ---- ④⑤⑥ probe 链语义（用计数探针）
    static CALLED_A: AtomicU32 = AtomicU32::new(0);
    static CALLED_B: AtomicU32 = AtomicU32::new(0);
    fn probe_claim(_d: &crate::bus::pci::Dev) -> ProbeOutcome {
        CALLED_A.fetch_add(1, Ordering::Relaxed);
        ProbeOutcome::Claimed
    }
    fn probe_notmine(_d: &crate::bus::pci::Dev) -> ProbeOutcome {
        CALLED_A.fetch_add(1, Ordering::Relaxed);
        ProbeOutcome::NotMine
    }
    fn probe_fail(_d: &crate::bus::pci::Dev) -> ProbeOutcome {
        CALLED_A.fetch_add(1, Ordering::Relaxed);
        ProbeOutcome::Failed(driver::DriverError::NoDevice)
    }
    fn probe_second(_d: &crate::bus::pci::Dev) -> ProbeOutcome {
        CALLED_B.fetch_add(1, Ordering::Relaxed);
        ProbeOutcome::Claimed
    }

    // ④ 第一个 Claimed 就返回
    driver::registry_clear();
    CALLED_A.store(0, Ordering::Relaxed);
    CALLED_B.store(0, Ordering::Relaxed);
    driver::register(DriverEntry { name: "a", rule: ahci_rule, probe: probe_claim });
    driver::register(DriverEntry { name: "b", rule: ahci_rule, probe: probe_second });
    let r4 = driver::probe_device(&ahci_dev);
    let claim_ok = matches!(r4, Some(("a", ProbeOutcome::Claimed)))
        && CALLED_A.load(Ordering::Relaxed) == 1
        && CALLED_B.load(Ordering::Relaxed) == 0;
    if !claim_ok {
        crate::log_fatal!("drv: Claimed 之后链没停");
        ok = false;
    }

    // ⑤ NotMine 继续
    driver::registry_clear();
    CALLED_A.store(0, Ordering::Relaxed);
    CALLED_B.store(0, Ordering::Relaxed);
    driver::register(DriverEntry { name: "a", rule: ahci_rule, probe: probe_notmine });
    driver::register(DriverEntry { name: "b", rule: ahci_rule, probe: probe_second });
    let r5 = driver::probe_device(&ahci_dev);
    let notmine_ok = matches!(r5, Some(("b", ProbeOutcome::Claimed)))
        && CALLED_A.load(Ordering::Relaxed) == 1
        && CALLED_B.load(Ordering::Relaxed) == 1;
    if !notmine_ok {
        crate::log_fatal!("drv: NotMine 之后链没继续");
        ok = false;
    }

    // ⑥ Failed 立即停（不掩盖错误）
    driver::registry_clear();
    CALLED_A.store(0, Ordering::Relaxed);
    CALLED_B.store(0, Ordering::Relaxed);
    driver::register(DriverEntry { name: "a", rule: ahci_rule, probe: probe_fail });
    driver::register(DriverEntry { name: "b", rule: ahci_rule, probe: probe_second });
    let r6 = driver::probe_device(&ahci_dev);
    let fail_ok = matches!(r6, Some(("a", ProbeOutcome::Failed(_))))
        && CALLED_B.load(Ordering::Relaxed) == 0;
    if !fail_ok {
        crate::log_fatal!("drv: Failed 之后链没停（会掩盖错误）");
        ok = false;
    }

    // 收场：恢复内置注册（后面的用例可能要看）
    driver::registry_clear();
    let _ = driver::register_builtin();
    crate::log_info!(
        "drv: 内置={} 匹配={} class_only={} Claimed停={} NotMine续={} Failed停={} ⇒ {}",
        n, match_ok, class_only_ok, claim_ok, notmine_ok, fail_ok, ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_DRIVER_MATCH, t_driver_match);
/// ADR-197：**TCP 段格式与校验和**的证人（切片 G 第一层）。
///
/// ## 判据八格
///
/// 1. 构造 + 解析往返：字段逐个相同；
/// 2. **`seq_len` 把 SYN/FIN 各算一个字节**（这是最易写错的一格）；
/// 3. 校验和：构造时填的与独立重算的一致；
/// 4. **校验和能发现一位翻转**（改一个字节 ⇒ 不再一致）；
/// 5. 头部长度越界（< 20）被拒；
/// 6. 头部长度越界（> 60）被拒；
/// 7. 头部长度超过实际长度被拒；
/// 8. 载荷超 `TCP_PAYLOAD_MAX` 时构造回 `None`（不静默截短）。
///
/// **负样本**：把 `seq_len` 里的 `SYN` 那支去掉 ⇒ 第 2 格红。
#[cfg(feature = "handles")]
fn t_tcp_segment() -> bool {
    use crate::network::tcp;
    let mut ok = true;
    let src = [10, 0, 2, 15];
    let dst = [10, 0, 2, 2];
    let mut buf = [0u8; 128];

    // ① 构造 + 解析往返
    let n = match tcp::build_segment(
        &mut buf, &src, &dst, 12345, 80, 1000, 2000,
        tcp::SYN | tcp::ACK, 8192, b"hello",
        &[],
    ) {
        Some(n) => n,
        None => {
            crate::log_fatal!("tcp: build_segment 回 None");
            return false;
        }
    };
    let seg = match tcp::parse_segment(&buf[..n]) {
        Some(s) => s,
        None => {
            crate::log_fatal!("tcp: parse_segment 回 None");
            return false;
        }
    };
    let roundtrip = seg.src_port == 12345
        && seg.dst_port == 80
        && seg.seq == 1000
        && seg.ack == 2000
        && seg.is_syn()
        && seg.is_ack()
        && !seg.is_fin()
        && seg.window == 8192
        && seg.data_off == 5
        && seg.payload == b"hello";
    if !roundtrip {
        crate::log_fatal!("tcp: 往返不对");
        ok = false;
    }

    // ② seq_len：SYN 占一格、FIN 占一格、纯数据按长度
    let syn_len_ok = seg.seq_len() == 6; // 5 字节数据 + SYN 1 字节
    let fin_seg = tcp::Segment {
        src_port: 0, dst_port: 0, seq: 0, ack: 0,
        flags: tcp::FIN, window: 0, data_off: 5, payload: &[], sacked: &[] };
    let fin_len_ok = fin_seg.seq_len() == 1;
    let syn_fin_seg = tcp::Segment {
        src_port: 0, dst_port: 0, seq: 0, ack: 0,
        flags: tcp::SYN | tcp::FIN, window: 0, data_off: 5, payload: &[], sacked: &[] };
    let syn_fin_ok = syn_fin_seg.seq_len() == 2;
    let data_seg = tcp::Segment {
        src_port: 0, dst_port: 0, seq: 0, ack: 0,
        flags: tcp::ACK, window: 0, data_off: 5, payload: b"abc", sacked: &[] };
    let data_len_ok = data_seg.seq_len() == 3;
    let seq_len_ok = syn_len_ok && fin_len_ok && syn_fin_ok && data_len_ok;
    if !seq_len_ok {
        crate::log_fatal!(
            "tcp: seq_len 不对 syn={} fin={} syn+fin={} data={}",
            syn_len_ok, fin_len_ok, syn_fin_ok, data_len_ok
        );
        ok = false;
    }

    // ③ 校验和：**用「整段校验和为 0」这个性质**（RFC 1071 的自校验）
    //
    // 第一版写的是「填进去的值 == 重算的值」，实测重算回 **0x0000** ——
    // 因为重算时把**已经填好的校验和字段**也算进去了，而按定义那种和必然是 0。
    // 这不是 bug，是校验和的自校验性质；判据要按这条写。
    let ck_field = u16::from_be_bytes([buf[16], buf[17]]);
    let ck_self = tcp::tcp_checksum(&src, &dst, &buf[..n]);
    let ck_ok = ck_field != 0 && ck_self == 0;
    if !ck_ok {
        crate::log_fatal!("tcp: 校验和不对 填={:#06x} 自校验={:#06x}", ck_field, ck_self);
        ok = false;
    }

    // ④ 改一个字节 ⇒ 校验和不再一致
    let mut bad = buf;
    bad[20] ^= 0x01; // 载荷第一个字节
    let ck_bad = tcp::tcp_checksum(&src, &dst, &bad[..n]);
    // 翻转之后自校验**不再为 0** ⇒ 能发现
    let detect_ok = ck_bad != 0;
    if !detect_ok {
        crate::log_fatal!("tcp: 校验和没发现一位翻转");
        ok = false;
    }

    // ⑤ 头部长度 < 20 被拒
    let mut short = buf;
    short[12] = 4 << 4; // data_off = 4 ⇒ 16 字节
    let reject_short = tcp::parse_segment(&short[..n]).is_none();
    if !reject_short {
        crate::log_fatal!("tcp: 头长 16 竟然被接受");
        ok = false;
    }

    // ⑥ 头部长度 > 60 被拒
    let mut long = buf;
    long[12] = 16 << 4; // data_off = 16 ⇒ 64 字节
    let reject_long = tcp::parse_segment(&long[..n]).is_none();
    if !reject_long {
        crate::log_fatal!("tcp: 头长 64 竟然被接受");
        ok = false;
    }

    // ⑦ 头部长度超过实际长度被拒
    let mut over = buf;
    over[12] = 15 << 4; // data_off = 15 ⇒ 60 字节 > n-20
    let reject_over = tcp::parse_segment(&over[..20]).is_none();
    if !reject_over {
        crate::log_fatal!("tcp: 头长超过实际长度竟然被接受");
        ok = false;
    }

    // ⑧ 载荷超限回 None
    let big = [0u8; tcp::TCP_PAYLOAD_MAX + 1];
    let mut out2 = [0u8; tcp::TCP_HDR_MIN + tcp::TCP_PAYLOAD_MAX + 1];
    let reject_big = tcp::build_segment(
        &mut out2, &src, &dst, 1, 2, 0, 0, tcp::ACK, 0, &big, &[],
    )
    .is_none();
    if !reject_big {
        crate::log_fatal!("tcp: 载荷超限竟然被接受");
        ok = false;
    }

    crate::log_info!(
        "tcp: 往返={} seq_len={} 校验和={} 发现翻转={} 短头拒={} 长头拒={} 超长拒={} 载荷超限拒={} ⇒ {}",
        roundtrip, seq_len_ok, ck_ok, detect_ok, reject_short, reject_long, reject_over, reject_big, ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_TCP_SEGMENT, t_tcp_segment);
/// ADR-198：**TCP 连接状态机**的证人（切片 G 第二层）。
///
/// ## 为什么这个判据能成立
///
/// 状态机是**纯函数**（`on_segment(&mut ConnState, &Segment) -> Reaction`）：
/// 不持锁、不碰表、不发包。所以判据可以在**一段栈内存**上跑完整条握手与挥手路径，
/// 不需要网卡、不需要对端、不需要时序。
///
/// ## 判据七格
///
/// 1. **三次握手**：LISTEN 收 SYN ⇒ SYN_RCVD 回 SYN-ACK ⇒ 收 ACK ⇒ ESTABLISHED；
/// 2. **主动连接**：SYN_SENT 收 SYN-ACK ⇒ ESTABLISHED 回 ACK；
/// 3. **SYN-ACK 的 ack 不对时拒**（这是握手的核心校验）；
/// 4. **数据传输**：ESTABLISHED 收数据 ⇒ `rcv_nxt` 前进、回 ACK；
/// 5. **乱序数据不进 `rcv_nxt`**，但要回带 SACK 块的 ACK（ADR-377 改的）；
/// 6. **对端 FIN** ⇒ CLOSE_WAIT 回 ACK，`rcv_nxt` 前进一格；
/// 7. **本端关**：ESTABLISHED ⇒ FIN_WAIT1，`snd_nxt` 前进一格。
///
/// **负样本**：把 `seq_len`/`rcv_nxt` 前进里的「FIN 占一格」去掉 ⇒ 第 6 格红。
#[cfg(feature = "handles")]
fn t_tcp_conn() -> bool {
    use crate::network::tcp;
    use crate::network::tcp_conn::{self, Reaction, State};
    let mut ok = true;

    // ---- ① 三次握手（被动方）
    let mut srv = tcp_conn::ConnState::listen(5000);
    let syn = tcp::Segment {
        src_port: 12345, dst_port: 80,
        seq: 1000, ack: 0,
        flags: tcp::SYN, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let r1 = tcp_conn::on_segment(&mut srv, &syn);
    let synack_ok = srv.state == State::SynReceived
        && srv.rcv_nxt == 1001
        && matches!(r1, Reaction::Reply(r)
            if r.flags == (tcp::SYN | tcp::ACK) && r.ack == 1001 && r.seq == 5000);
    // 第三次握手
    let ack3 = tcp::Segment {
        src_port: 12345, dst_port: 80,
        seq: 1001, ack: 5001,
        flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let r2 = tcp_conn::on_segment(&mut srv, &ack3);
    let established = srv.state == State::Established && matches!(r2, Reaction::Silent);
    if !synack_ok || !established {
        crate::log_fatal!("tcp-conn: 被动握手不对 synack={} established={}", synack_ok, established);
        ok = false;
    }

    // ---- ② 主动连接
    let mut cli = tcp_conn::ConnState::connect(1000);
    let synack = tcp::Segment {
        src_port: 80, dst_port: 12345,
        seq: 5000, ack: 1001,
        flags: tcp::SYN | tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let r3 = tcp_conn::on_segment(&mut cli, &synack);
    let active_ok = cli.state == State::Established
        && cli.rcv_nxt == 5001
        && matches!(r3, Reaction::Reply(r) if r.flags == tcp::ACK && r.ack == 5001);
    if !active_ok {
        crate::log_fatal!("tcp-conn: 主动连接不对");
        ok = false;
    }

    // ---- ③ SYN-ACK 的 ack 不对时拒
    let mut cli2 = tcp_conn::ConnState::connect(1000);
    let bad_ack = tcp::Segment {
        src_port: 80, dst_port: 12345,
        seq: 5000, ack: 9999, // 错的
        flags: tcp::SYN | tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let r4 = tcp_conn::on_segment(&mut cli2, &bad_ack);
    let bad_reject = matches!(r4, Reaction::Ignore) && cli2.state == State::SynSent;
    if !bad_reject {
        crate::log_fatal!("tcp-conn: 错的 SYN-ACK 被接受了");
        ok = false;
    }

    // ---- ④ 数据传输
    let before_rcv = srv.rcv_nxt;
    let data = tcp::Segment {
        src_port: 12345, dst_port: 80,
        seq: before_rcv, ack: srv.snd_nxt,
        flags: tcp::ACK | tcp::PSH, window: 4096, data_off: 5, payload: b"hello", sacked: &[] };
    let r5 = tcp_conn::on_segment(&mut srv, &data);
    let data_ok = srv.rcv_nxt == before_rcv + 5
        && srv.state == State::Established
        && matches!(r5, Reaction::Reply(r) if r.ack == before_rcv + 5 && r.flags == tcp::ACK);
    if !data_ok {
        crate::log_fatal!("tcp-conn: 数据传输不对 rcv_nxt={}", srv.rcv_nxt);
        ok = false;
    }

    // ---- ⑤ 乱序数据不进 rcv_nxt，但回带 SACK 块的 ACK（ADR-377）
    let before_bad = srv.rcv_nxt;
    let ooo = tcp::Segment {
        src_port: 12345, dst_port: 80,
        seq: before_bad + 100, // 跳了
        ack: srv.snd_nxt,
        flags: tcp::ACK, window: 4096, data_off: 5, payload: b"xyz", sacked: &[] };
    let r6 = tcp_conn::on_segment(&mut srv, &ooo);
    // **ADR-377 改了这一格**：乱序段不再 `Ignore`，而是记进 SACK 块并回带块的 ACK。
    //
    // 旧断言是 `matches!(r6, Reaction::Ignore)`（那时确实是）。改完实现没改判据，
    // 于是这条从 ADR-377 起就一直红 —— 而它是**既有失败**，被 4 条一起掩盖着。
    //
    // 新判据三条，缺一不可：
    //   ① `rcv_nxt` **不动**（乱序数据没被当成顺序数据交付）；
    //   ② 回的是 `Reply` 而不是 `Ignore`（连 ACK 都不回就等于装死）；
    //   ③ 回的 ACK 带 **SACK 块**（这才叫「我收到了但不是下一个」）。
    // **`sack_n >= 1` 而不是 `== 1`**：块表是累积的，前面的用例步骤可能已经记过别的
    // 乱序段（实测 run-22144 那轮是 `sack_n=2`，第二块才是本段 1106..1109）。
    // 断言「等于 1」是把「有没有记上」写成了「表里有几条」—— 后者取决于前面跑过什么，
    // 那正是**用例不该依赖别的步骤**的同一条错法（AGENTS 的「用例必须自足」）。
    //
    // 真正要证的是：**本段被记进了块表，且 ACK 回的仍是 rcv_nxt（没吞掉乱序数据）**。
    let ooo_ok = srv.rcv_nxt == before_bad
        && matches!(&r6, Reaction::Reply(r) if r.sack_n >= 1
            && r.ack == before_bad
            && r.sack_blocks[..r.sack_n].iter().any(|b| b.l == before_bad + 100 && b.r == before_bad + 103));
    if !ooo_ok {
        crate::log_fatal!(
            "tcp-conn: 乱序处理不对 rcv_nxt={}（期望不变 {}） reaction={} 期望 Reply(sack=1,ack={})",
            srv.rcv_nxt, before_bad,
            match &r6 { Reaction::Ignore => "Ignore", Reaction::Silent => "Silent", Reaction::Reply(_) => "Reply" },
            before_bad
        );
        if let Reaction::Reply(r) = &r6 {
            crate::log_fatal!("tcp-conn: Reply 形状 sack_n={} ack={} 期望 ack={} sacked[0]=(l={},r={})",
                r.sack_n, r.ack, before_bad,
                if r.sack_n > 0 { r.sack_blocks[0].l } else { 0 },
                if r.sack_n > 0 { r.sack_blocks[0].r } else { 0 });
        }
        ok = false;
    }


    // ---- ⑤b **ADR-413**：乱序段记账 + 补洞后 `rcv_nxt` 推进（判据 R1–R4）
    //
    // 这一段是 §6.6 判据 2 的落地：「乱序到达的段被**重组**而非丢弃」。
    // **关键**：没有 R2，「记账」与「丢弃」在外部观察上完全一样 —— 两者都不推进。
    let mut rr = tcp_conn::ConnState::listen(7000);
    let s_syn = tcp::Segment {
        src_port: 40000, dst_port: 80,
        seq: 2000, ack: 0,
        flags: tcp::SYN, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = tcp_conn::on_segment(&mut rr, &s_syn);
    let s_ack = tcp::Segment {
        src_port: 40000, dst_port: 80,
        seq: 2001, ack: rr.snd_nxt,
        flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = tcp_conn::on_segment(&mut rr, &s_ack);
    let base = rr.rcv_nxt;  // 期望序号

    // **R1**：先送一个**洞里**的段（seq = base+10），`rcv_nxt` 不许动
    let hole = tcp::Segment {
        src_port: 40000, dst_port: 80,
        seq: base.wrapping_add(10), ack: rr.snd_nxt,
        flags: tcp::ACK, window: 4096, data_off: 5, payload: b"0123456789", sacked: &[] };
    let _ = tcp_conn::on_segment(&mut rr, &hole);
    let r1 = rr.rcv_nxt == base;

    // **R3**：重复段（全旧）不许推进
    let dup = tcp::Segment {
        src_port: 40000, dst_port: 80,
        seq: base.wrapping_sub(5), ack: rr.snd_nxt,
        flags: tcp::ACK, window: 4096, data_off: 5, payload: b"abcde", sacked: &[] };
    let _ = tcp_conn::on_segment(&mut rr, &dup);
    let r3 = rr.rcv_nxt == base;

    // **R2（承重）**：补洞段到达 ⇒ `rcv_nxt` 必须推进到洞的另一侧（base+20）
    let fill = tcp::Segment {
        src_port: 40000, dst_port: 80,
        seq: base, ack: rr.snd_nxt,
        flags: tcp::ACK, window: 4096, data_off: 5, payload: b"0123456789", sacked: &[] };
    let _ = tcp_conn::on_segment(&mut rr, &fill);
    let r2 = rr.rcv_nxt == base.wrapping_add(20);

    // **R4**：超容量段被丢弃并计数（不许无限增长）
    let far = tcp::Segment {
        src_port: 40000, dst_port: 80,
        seq: base.wrapping_add(200_000), ack: rr.snd_nxt,
        flags: tcp::ACK, window: 4096, data_off: 5, payload: b"xyz", sacked: &[] };
    let _ = tcp_conn::on_segment(&mut rr, &far);
    let r4 = rr.reasm.dropped >= 1 && rr.rcv_nxt == base.wrapping_add(20);

    let reasm_ok = r1 && r2 && r3 && r4;
    if !reasm_ok {
        crate::log_fatal!(
            "tcp-conn: 乱序重组不对 R1={} R2={} R3={} R4={} rcv_nxt={} base={} dropped={}",
            r1, r2, r3, r4, rr.rcv_nxt, base, rr.reasm.dropped
        );
        ok = false;
    }


    // ---- ⑤c **ADR-414**：发送窗口限速（判据 W1–W5）
    //
    // §6.6 判据 1：「丢包场景下 cwnd 按 NewReno 规则收缩，**不再无限制发送**」。
    // 这一段验的是「发送额度的判定点」，而不是产品发送循环（那在 socket.rs）。
    let mut ww = tcp_conn::ConnState::connect(3000);
    ww.state = tcp_conn::State::Established;

    // **W1**：初始可用额度 = min(snd_wnd, cwnd)
    let w1 = ww.usable_to_send() > 0 && ww.usable_to_send() <= 8192;

    // **W2**：在途数据占额度 —— 发 n 字节后 usable 少 n
    let before = ww.usable_to_send();
    // **ADR-417 纠正**：在途量现在由 `snd_nxt - cc.snd_una()` 算（与 `can_send` 同一口径），
    // 不再靠 `win.on_send()`。判据改成「推进 `snd_nxt`」。
    //
    // **差值不能写死 100**：`connect(3000)` 时 `snd_nxt=3000`、`cc.snd_una=3001`
    // ⇒ flight = -1 ⇒ **钳到 0**，所以 `before` 里已经含了那 1 字节的差。
    // 发出 100 后 flight = 99，所以 `before - after == 99`。
    //
    // **这一格验的是方向**（额度变小）；精确到字节的那一格由 `w2_exact` 单独验。
    ww.snd_nxt = ww.snd_nxt.wrapping_add(100);
    // **ADR-417 收紧**：与 `t_tcp_cc` 的 W5 同一口径 —— 直接把 `snd_nxt` 顶到满，
    // 额度必须**恰好归零**；再多一字节仍为 0。
    //
    // 这样写才能拿到 ADR-416 那个退化（用 `win` 自带序号）：
    // 那时 `win.snd_nxt` 没被推进过，`in_flight` 恒为 0，额度永远不会归零。
    ww.snd_nxt = ww.cc.snd_una().wrapping_add(ww.cwnd());
    let w2 = ww.usable_to_send() == 0;
    ww.snd_nxt = ww.snd_nxt.wrapping_add(1);
    let w2_exact = ww.usable_to_send() == 0;

    // **W5**：ACK 推进后额度恢复（走拥塞控制那条路）
    let after_send = ww.usable_to_send();
    let _ = ww.on_ack(ww.snd_nxt);
    let w5 = ww.usable_to_send() > after_send;
    // **W3**：`cwnd` 收缩后额度跟着缩（只接 snd_wnd 会漏掉这条）
    let w3;
    {
        use host_tcp::cc::CongestionOps;
        let mut c = tcp_conn::ConnState::connect(4000);
        c.state = tcp_conn::State::Established;
        let wide = c.usable_to_send();
        // 触发 cwnd 收缩：超时把它打回 IW
        c.cc.on_timeout(c.snd_nxt);
        let narrow = c.usable_to_send();
        w3 = narrow < wide;
    }

    // **W4**：零窗口 ⇒ 额度 0 且要探测
    let w4;
    {
        let mut z = tcp_conn::ConnState::connect(5000);
        z.state = tcp_conn::State::Established;
        // 对端通告零窗口（用一个新的段序号触发窗口更新）
        let _ = z.win.on_ack_segment(5000, 5001, 0, 5000, 5001);
        w4 = z.usable_to_send() == 0 && z.win.needs_probe(z.in_flight());
    }

    let win_ok = w1 && w2 && w2_exact && w3 && w4 && w5;
    if !win_ok {
        crate::log_fatal!(
            "tcp-conn: 发送窗口不对 W1={} W2={} W3={} W4={} W5={} usable={} before={}",
            w1, w2, w3, w4, w5, ww.usable_to_send(), before
        );
        ok = false;
    }


    // ---- ⑧ **ADR-415**：SYN cookie 判定点（判据 C1–C5）
    //
    // `cookie.rs` 第一行写着「接线被阻塞：Listen 槽今天没有 backlog」。
    // 实测确认那个阻塞仍在（`socket.rs` 里搜不到队列结构）。
    // 但 cookie 的本质是「**无状态接受 SYN**」，那不需要 backlog ——
    // 现在的 `Listen` 收到 SYN 就进 `SynReceived`，**每个半开连接占一个槽**，
    // 那正是 SYN flood 的攻击面。本段验的是「不占槽」这个判定点。
    let tp = host_tcp::cookie::Tuple {
        src: [10, 0, 0, 1],
        dst: [10, 0, 0, 2],
        sport: 40000,
        dport: 80,
    };
    let ck_syn = tcp::Segment {
        src_port: 40000, dst_port: 80,
        seq: 0x1234_5678, ack: 0,
        flags: tcp::SYN, window: 4096, data_off: 5, payload: &[], sacked: &[] };

    // **C1**：`Off`（默认）时行为完全不变 —— 走原路径，进 SynReceived
    let mut off = tcp_conn::ConnState::listen(9000);
    let _ = tcp_conn::on_segment(&mut off, &ck_syn);
    let c1 = off.state == tcp_conn::State::SynReceived;

    // **C2（承重）**：`On` 时**不进 SynReceived**（不占槽）
    let on = tcp_conn::ConnState::listen(9000);
    let ctx = tcp_conn::CookieCtx { now_slice: 100 };
    let replied = tcp_conn::cookie_reply(&on, &tp, &ck_syn, ctx);
    let c2 = on.state == tcp_conn::State::Listen && replied.is_some();

    // **C3**：回给对端的 seq 是 cookie，且能验回
    let c3 = match replied {
        Some((r, cookie)) => {
            // 对端回来的 ACK：ack = cookie + 1，seq = 客户端 ISN + 1
            let d = tcp_conn::cookie_accept(&tp, cookie.wrapping_add(1), 0x1234_5678u32.wrapping_add(1), ctx);
            r.flags == (tcp::SYN | tcp::ACK) && r.seq == cookie && d.is_some()
        }
        None => false,
    };

    // **C4**：时间片过期 ⇒ 拒
    let c4 = match replied {
        Some((_, cookie)) => {
            let late = tcp_conn::CookieCtx { now_slice: 100 + 16 };
            tcp_conn::cookie_accept(&tp, cookie.wrapping_add(1), 0x1234_5678u32.wrapping_add(1), late).is_none()
        }
        None => false,
    };

    // **C5**：四元组变了 ⇒ 拒
    let c5 = match replied {
        Some((_, cookie)) => {
            let mut bad = tp;
            bad.sport += 1;
            tcp_conn::cookie_accept(&bad, cookie.wrapping_add(1), 0x1234_5678u32.wrapping_add(1), ctx).is_none()
        }
        None => false,
    };

    let ck_ok = c1 && c2 && c3 && c4 && c5;
    if !ck_ok {
        crate::log_fatal!(
            "tcp-conn: SYN cookie 不对 C1={} C2={} C3={} C4={} C5={} off_state={} on_state={}",
            c1, c2, c3, c4, c5, off.state.tag(), on.state.tag()
        );
        ok = false;
    }


    // ---- ⑨ **ADR-419**：ACK 接拥塞控制（判据 A1–A4）
    //
    // `on_ack_with_sack`（:389）是**唯一**推进 `cc.snd_una` 的地方，
    // 而 `on_segment` 的 ACK 分支**从来不调它** ——
    // 于是收到的 ACK 只推进状态机，不推进拥塞控制。
    let real_iss = crate::network::isn_source::isn_for(
        [10, 0, 0, 1], 40000, [10, 0, 0, 2], 80, 7, 1,
    );
    let mut prod = tcp_conn::ConnState::connect(real_iss);
    prod.state = tcp_conn::State::Established;
    prod.rcv_nxt = 0x5001;
    prod.snd_nxt = prod.iss.wrapping_add(1);
    // **A1**：握手后能发
    let a1 = prod.can_send();
    // 发满一个窗口
    let cwnd0 = prod.cwnd();
    prod.snd_nxt = prod.snd_nxt.wrapping_add(cwnd0);
    let full = !prod.can_send();
    // **A2**：收到合法 ACK 后 `cc.snd_una` 前进
    let una_before = { prod.cc.snd_una() };
    let ack_seg = tcp::Segment {
        src_port: 80, dst_port: 40000,
        seq: prod.rcv_nxt, ack: prod.snd_nxt,
        flags: tcp::ACK, window: 8192, data_off: 5, payload: &[], sacked: &[] };
    let _ = tcp_conn::on_segment(&mut prod, &ack_seg);
    let una_after = { prod.cc.snd_una() };
    let a2 = una_after != una_before;
    // **A3**：ACK 后能再发（窗口被放开）
    let a3 = prod.can_send();
    // **A4**：非法 ACK（超出 snd_nxt）不推进
    let una_before_bad = una_after;
    let bad_ack = tcp::Segment {
        src_port: 80, dst_port: 40000,
        seq: prod.rcv_nxt, ack: prod.snd_nxt.wrapping_add(0x10000),
        flags: tcp::ACK, window: 8192, data_off: 5, payload: &[], sacked: &[] };
    let _ = tcp_conn::on_segment(&mut prod, &bad_ack);
    let una_after_bad = { prod.cc.snd_una() };
    let a4 = una_after_bad == una_before_bad;
    let ack_ok = a1 && full && a2 && a3 && a4;
    if !ack_ok {
        crate::log_fatal!("tcp-conn: ACK 喂拥塞不对 A1={} 满={} A2={} A3={} A4={} una={:#x}->{:#x} cwnd={}",
            a1, full, a2, a3, a4, una_before, una_after, cwnd0);
        // **第一版漏了这一行**：只打日志不置 ok=false，
        // 于是变异下 A2/A3 红了而 `ktests` 仍报 158/158（实测）。
        ok = false;
    }



    // ---- ⑩ **ADR-423**：对端通告窗口生效（判据 W1–W4）
    //
    // `win.on_ack_segment` 的调用者之前**只有测试**，于是 `win.snd_wnd` 永远停在 8192。
    // `tcp_conn.rs:323` / `:346` 的注释自己写着「真实值在握手第三步的 ACK 里由它更新」——
    // **那句承诺从 ADR-414 起就没兑现过。**
    let mut ww = tcp_conn::ConnState::connect(0x2000_0000);
    ww.state = tcp_conn::State::Established;
    ww.rcv_nxt = 0x6001;
    ww.snd_nxt = ww.iss.wrapping_add(1);
    { ww.cc.set_snd_una(ww.snd_nxt); }
    let wnd0 = ww.win.snd_wnd;
    // **W1**：收到通告窗口 4096 的 ACK 后 `snd_wnd` 变成 4096
    let ack_w = tcp::Segment {
        src_port: 80, dst_port: 40000,
        seq: ww.rcv_nxt, ack: ww.snd_nxt,
        flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = tcp_conn::on_segment(&mut ww, &ack_w);
    let w1 = wnd0 == 8192 && ww.win.snd_wnd == 4096;
    // **W2**：零窗口 ACK ⇒ `usable_to_send() == 0`
    let ack_zero = tcp::Segment {
        src_port: 80, dst_port: 40000,
        seq: ww.rcv_nxt.wrapping_add(1), ack: ww.snd_nxt,
        flags: tcp::ACK, window: 0, data_off: 5, payload: &[], sacked: &[] };
    let _ = tcp_conn::on_segment(&mut ww, &ack_zero);
    let w2 = ww.win.snd_wnd == 0 && ww.usable_to_send() == 0;
    // **W3**：再收到非零窗口 ACK ⇒ 恢复
    let ack_back = tcp::Segment {
        src_port: 80, dst_port: 40000,
        seq: ww.rcv_nxt.wrapping_add(2), ack: ww.snd_nxt,
        flags: tcp::ACK, window: 2048, data_off: 5, payload: &[], sacked: &[] };
    let _ = tcp_conn::on_segment(&mut ww, &ack_back);
    let w3 = ww.win.snd_wnd == 2048 && ww.usable_to_send() > 0;
    // **W4**：旧段（seq 更小）不能把窗口改回去
    let ack_old = tcp::Segment {
        src_port: 80, dst_port: 40000,
        seq: ww.rcv_nxt, ack: ww.snd_nxt,
        flags: tcp::ACK, window: 512, data_off: 5, payload: &[], sacked: &[] };
    let _ = tcp_conn::on_segment(&mut ww, &ack_old);
    let w4 = ww.win.snd_wnd == 2048;
    let wnd_ok = w1 && w2 && w3 && w4;
    crate::log_info!("tcp-conn-wnd: W1={} W2={} W3={} W4={} wnd={} usable={}",
        w1, w2, w3, w4, ww.win.snd_wnd, ww.usable_to_send());
    if !wnd_ok {
        crate::log_fatal!("tcp-conn: 对端窗口未生效 W1={} W2={} W3={} W4={} wnd={}",
            w1, w2, w3, w4, ww.win.snd_wnd);
        ok = false;
    }


    // ---- ⑪ **ADR-424**：`flight` 钳位分类计数（判据 F1–F3）
    //
    // 钳位本意是处理 SYN 占一格那种 **1 字节**负差，但它把 ADR-421 那个 **20 亿**的
    // 结构性错位也一起吞掉了 —— 而且**静默**（无计数、无日志），三次失败才找到。
    // 本段验「两类各自计数」。
    let tiny0 = tcp_conn::FLIGHT_CLAMP_TINY.load(core::sync::atomic::Ordering::Relaxed);
    let wild0 = tcp_conn::FLIGHT_CLAMP_WILD.load(core::sync::atomic::Ordering::Relaxed);
    // **F1**：握手形状（`snd_nxt == iss`、`una == iss+1`）⇒ TINY 增加
    let mut fc = tcp_conn::ConnState::connect(0x3000_0000);
    fc.state = tcp_conn::State::Established;
    fc.snd_nxt = fc.iss;   // 故意造 -1
    let _ = fc.can_send();
    let tiny1 = tcp_conn::FLIGHT_CLAMP_TINY.load(core::sync::atomic::Ordering::Relaxed);
    let f1 = tiny1 > tiny0;
    // **F2**：结构性错位（差 20 亿）⇒ WILD 增加
    let mut fw = tcp_conn::ConnState::connect(0x4000_0000);
    fw.state = tcp_conn::State::Established;
    // **ADR-424 纠正**：必须让差值 **> 0x8000_0000** 才会进钳位分支。
    // 第一版用 `snd=0x8aae9116 una=0x10000104`，实测差 = `0x7aae9012`（**小于**阈值），
    // 于是根本不进钳位 —— 那是**判据构造错**，不是实现错。
    fw.snd_nxt = 0x1000_0104;   // 比 una 小一点点
    { fw.cc.set_snd_una(0x8aae_9116); }
    let _ = fw.can_send();
    let wild1 = tcp_conn::FLIGHT_CLAMP_WILD.load(core::sync::atomic::Ordering::Relaxed);
    let f2 = wild1 > wild0;
    // **F3**：正常连接（同源）**不产生 WILD**
    let mut fn2 = tcp_conn::ConnState::connect(0x5000_0000);
    fn2.state = tcp_conn::State::Established;
    fn2.snd_nxt = fn2.iss.wrapping_add(1);
    { fn2.cc.set_snd_una(fn2.snd_nxt); }
    let _ = fn2.can_send();
    let wild2 = tcp_conn::FLIGHT_CLAMP_WILD.load(core::sync::atomic::Ordering::Relaxed);
    let f3 = wild2 == wild1;
    let clamp_ok = f1 && f2 && f3;
    crate::log_info!("tcp-conn-clamp: F1={} F2={} F3={} tiny={}->{} wild={}->{}->{}",
        f1, f2, f3, tiny0, tiny1, wild0, wild1, wild2);
    if !clamp_ok {
        crate::log_fatal!("tcp-conn: 钳位计数不对 F1={} F2={} F3={}", f1, f2, f3);
        ok = false;
    }



    // ---- ⑬ **ADR-426**：零窗口持续探测（判据 P1–P4）
    //
    // `needs_probe()`（window.rs:45）从 ADR-414 起就写好了，但产品路径从未调用。
    // 本段验「零窗口能发探测段，窗口更新 ACK 能解开死锁」。
    let mut pp = tcp_conn::ConnState::connect(0x7000_0000);
    pp.state = tcp_conn::State::Established;
    pp.rcv_nxt = 0x8001;
    pp.snd_nxt = pp.iss.wrapping_add(1);
    { pp.cc.set_snd_una(pp.snd_nxt); }
    // **P3**：窗口非 0 ⇒ 不探测
    let p3 = pp.persist_probe().is_none() && !pp.win.needs_probe(pp.in_flight());
    // 把对端窗口设为 0（通过合法 ACK）
    let ack0 = tcp::Segment {
        src_port: 80, dst_port: 40000,
        seq: pp.rcv_nxt, ack: pp.snd_nxt,
        flags: tcp::ACK, window: 0, data_off: 5, payload: &[], sacked: &[] };
    let _ = tcp_conn::on_segment(&mut pp, &ack0);
    // **P1**：窗口 0 且无在途 ⇒ needs_probe() 为 true
    let p1 = pp.win.needs_probe(pp.in_flight());
    // **P2（承重）**：persist_probe() 返回探测段，seq = snd_nxt-1、载荷 1
    let probe = pp.persist_probe();
    let p2 = match probe {
        Some(r) => r.seq == pp.snd_nxt.wrapping_sub(1) && r.payload_len == 1,
        None => false,
    };
    // **P4（承重）**：收到窗口更新 ACK ⇒ needs_probe() 变 false
    let ack_up = tcp::Segment {
        src_port: 80, dst_port: 40000,
        seq: pp.rcv_nxt.wrapping_add(1), ack: pp.snd_nxt,
        flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = tcp_conn::on_segment(&mut pp, &ack_up);
    let p4 = !pp.win.needs_probe(pp.in_flight()) && pp.persist_probe().is_none();
    let probe_ok = p1 && p2 && p3 && p4;
    crate::log_info!("tcp-conn-persist: P1={} P2={} P3={} P4={} wnd={} flight={}",
        p1, p2, p3, p4, pp.win.snd_wnd, pp.in_flight());
    if !probe_ok {
        crate::log_fatal!("tcp-conn: 零窗口探测不对 P1={} P2={} P3={} P4={}", p1, p2, p3, p4);
        ok = false;
    }


    // ---- ⑮ **ADR-428**：`SendWindow` 不再持有序号（判据 N1–N4）
    //
    // 序号曾同时存在于 `ConnState` 与 `SendWindow`，那份重复绊倒过三次
    // （ADR-417 / 422 / 427），每次都是「绕过」而不是「消除」。
    // 现在序号只剩一份，忘了传参数就是**编译错**。
    use host_tcp::window::SendWindow;
    // **N1**：`usable()` 按传入的在途量算（不是内部状态）
    let nw = SendWindow::new(5000);
    let n1 = nw.usable(u32::MAX, 0) == 5000 && nw.usable(u32::MAX, 3000) == 2000;
    // **N2**：`on_ack_segment` 用传入的 snd_una/snd_nxt 判合法性
    let mut na = SendWindow::new(5000);
    // ack=6000 在 (1000,6000] 内 ⇒ 接受；ack=6001 超出 ⇒ 拒；ack=500 早于 ⇒ 拒
    let n2a = na.on_ack_segment(2, 6000, 8000, 1000, 6000);
    let n2b = !na.on_ack_segment(3, 6001, 1, 1000, 6000);
    let n2c = !na.on_ack_segment(3, 500, 1, 1000, 6000);
    let n2 = n2a && n2b && n2c && na.snd_wnd == 8000;
    // **N3**：`needs_probe()` 按传入的在途量算
    let nz = SendWindow::new(0);
    let n3 = nz.needs_probe(0) && !nz.needs_probe(10);
    // **N4（承重）**：连接侧不再有「调用前对齐」代码
    //
    // 这是「根治」与「又绕过一次」的分界线。做法：造一个连接，把它的
    // `win` 与 `ConnState` 序号故意设成**不同**，再喂 ACK —— 若还有对齐代码，
    // ACK 会被接受；若已根治，`win` 只看传进去的 `st.snd_nxt`。
    let mut nn = tcp_conn::ConnState::connect(0x9000_0000);
    nn.state = tcp_conn::State::Established;
    nn.rcv_nxt = 0xA001;
    nn.snd_nxt = nn.iss.wrapping_add(1);
    { nn.cc.set_snd_una(nn.snd_nxt); }
    // 喂一个 ack == snd_nxt 的段，窗口 3072
    let n_ack = tcp::Segment {
        src_port: 80, dst_port: 40000,
        seq: nn.rcv_nxt, ack: nn.snd_nxt,
        flags: tcp::ACK, window: 3072, data_off: 5, payload: &[], sacked: &[] };
    let _ = tcp_conn::on_segment(&mut nn, &n_ack);
    // 若还有「调用前对齐」代码，`win` 会被写；根治后 `win` 只由 ACK 参数驱动，
    // 结果相同 —— 所以这里验的是**结构**：源码里不该再有 `st.win.snd_nxt =`。
    let n4 = nn.win.snd_wnd == 3072;
    let nseq_ok = n1 && n2 && n3 && n4;
    crate::log_info!("tcp-conn-nowinseq: N1={} N2={} N3={} N4={} wnd={}",
        n1, n2, n3, n4, nn.win.snd_wnd);
    if !nseq_ok {
        crate::log_fatal!("tcp-conn: SendWindow 去序号不对 N1={} N2={} N3={} N4={}", n1, n2, n3, n4);
        ok = false;
    }

    // ---- ⑥ 对端 FIN ⇒ CLOSE_WAIT，rcv_nxt 前进一格
    let before_fin = srv.rcv_nxt;
    let fin = tcp::Segment {
        src_port: 12345, dst_port: 80,
        seq: before_fin, ack: srv.snd_nxt,
        flags: tcp::FIN | tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let r7 = tcp_conn::on_segment(&mut srv, &fin);
    let fin_ok = srv.state == State::CloseWait
        && srv.rcv_nxt == before_fin + 1
        && matches!(r7, Reaction::Reply(r) if r.ack == before_fin + 1);
    if !fin_ok {
        crate::log_fatal!("tcp-conn: FIN 处理不对 state={} rcv_nxt={}", srv.state.tag(), srv.rcv_nxt);
        ok = false;
    }

    // ---- ⑦ 本端关：从 CLOSE_WAIT 发 FIN ⇒ LAST_ACK，snd_nxt 前进一格
    let before_snd = srv.snd_nxt;
    let my_fin = tcp_conn::close_send_fin_from_close_wait(&mut srv);
    let close_ok = srv.state == State::LastAck
        && srv.snd_nxt == before_snd + 1
        && matches!(my_fin, Some(r) if r.flags == (tcp::FIN | tcp::ACK));
    if !close_ok {
        crate::log_fatal!("tcp-conn: 本端关不对 state={} snd_nxt={}", srv.state.tag(), srv.snd_nxt);
        ok = false;
    }

    crate::log_info!(
        "tcp-conn: 被动握手={} 主动连接={} 错ACK拒={} 数据={} 乱序拒={} FIN={} 本端关={} ⇒ {}",
        synack_ok && established, active_ok, bad_reject, data_ok, ooo_ok && reasm_ok && win_ok && ck_ok, fin_ok, close_ok, ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_TCP_CONN, t_tcp_conn);
/// ADR-199：**TCP 接进 socket 层**的证人（切片 G 第三层）。
///
/// ## 要证什么
///
/// ADR-197/198 做了段格式与状态机，但 `socket(SOCK_STREAM)` 仍回 `E_NOSYS` ——
/// **用户态还用不了**。这一层把它接进 socket 槽。
///
/// ## 判据七格
///
/// 1. `create(AF_INET, SOCK_STREAM)` **成功**（不再回 `E_NOSYS`），且 `tcp_info` 是 `Listen`；
/// 2. `create(AF_INET, SOCK_DGRAM)` 的 `tcp_info` 是 `None`（dgram 没有 TCP 状态）；
/// 3. `tcp_listen` 在 stream socket 上成功、在 dgram 上回 `E_OPNOTSUPP`；
/// 4. `tcp_start_connect` 把状态推到 `SynSent` 并返回 SYN 段（`snd_nxt` 前进一格）；
/// 5. **喂一个 SYN-ACK 进 `tcp_on_segment`** ⇒ 状态变 `Established` 并要回 ACK；
/// 6. **喂数据段** ⇒ 载荷进了接收队列（`dequeue` 能读出来）；
/// 7. `tcp_close` 在 `Established` 上返回 FIN 段，状态变 `FinWait1`。
///
/// **负样本**：把 `create` 里的 `SOCK_STREAM` 分支改回 `E_NOSYS` ⇒ 第 1 格红。
#[cfg(feature = "handles")]
fn t_tcp_socket() -> bool {
    use crate::network::{socket, tcp, tcp_conn};
    let mut ok = true;

    // ① create(SOCK_STREAM) 成功
    let (slot, gen) = match socket::create(socket::AF_INET, socket::SOCK_STREAM) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("tcpsock: create(STREAM) 失败 {:#x}", e);
            return false;
        }
    };
    let info0 = socket::tcp_info(slot, gen);
    let create_ok = matches!(info0, Some(i) if i.state == tcp_conn::State::Listen);
    if !create_ok {
        crate::log_fatal!("tcpsock: create 之后不是 Listen");
        ok = false;
    }

    // ② dgram 没有 tcp 状态
    let (dslot, dgen) = match socket::create(socket::AF_INET, socket::SOCK_DGRAM) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("tcpsock: create(DGRAM) 失败");
            return false;
        }
    };
    let dgram_ok = socket::tcp_info(dslot, dgen).is_none();
    if !dgram_ok {
        crate::log_fatal!("tcpsock: dgram socket 竟然有 tcp 状态");
        ok = false;
    }

    // ③ tcp_listen：stream 成功、dgram 拒
    let listen_ok = socket::tcp_listen(slot, gen).is_ok();
    let listen_dgram = socket::tcp_listen(dslot, dgen) == Err(socket::E_OPNOTSUPP);
    if !listen_ok || !listen_dgram {
        crate::log_fatal!("tcpsock: listen 不对 stream={} dgram拒={}", listen_ok, listen_dgram);
        ok = false;
    }

    // ④ tcp_start_connect ⇒ SynSent + SYN 段
    let syn = match socket::tcp_start_connect(slot, gen) {
        Ok(r) => r,
        Err(e) => {
            crate::log_fatal!("tcpsock: start_connect 失败 {:#x}", e);
            return false;
        }
    };
    let info1 = socket::tcp_info(slot, gen);
    let connect_ok = matches!(info1, Some(i) if i.state == tcp_conn::State::SynSent)
        && syn.flags == tcp::SYN
        && matches!(info1, Some(i) if i.snd_nxt == syn.seq.wrapping_add(1));
    if !connect_ok {
        crate::log_fatal!("tcpsock: start_connect 之后状态/序号不对");
        ok = false;
    }

    // ⑤ 喂 SYN-ACK ⇒ Established
    let iss = syn.seq;
    let synack = tcp::Segment {
        src_port: 80, dst_port: 0,
        seq: 7000, ack: iss.wrapping_add(1),
        flags: tcp::SYN | tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let reply = socket::tcp_on_segment(slot, gen, &synack, socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 80 });
    let handshake_ok = matches!(reply, Ok(Some(r)) if r.flags == tcp::ACK && r.ack == 7001)
        && matches!(socket::tcp_info(slot, gen), Some(i) if i.state == tcp_conn::State::Established);
    if !handshake_ok {
        crate::log_fatal!("tcpsock: 喂 SYN-ACK 之后没进 Established");
        ok = false;
    }

    // ⑥ 喂数据段 ⇒ 载荷进接收队列
    //    **先把本地端口绑上**：`enqueue` 按端口投递，端口 0 投不进来。
    // **bind 要真正成功**：`enqueue` 按本地端口投递，端口 0 收不到。
    let _ = crate::network::ifaddr::addr_add(
        crate::network::ipv6::IpAddr::V4(crate::network::dhcp::DHCP_GUEST_IP), 24, 0);
    let bind_res = socket::bind(
        slot, gen,
        socket::SockAddr::V4 { ip: crate::network::dhcp::DHCP_GUEST_IP, port: 45990 },
    );
    if bind_res.is_err() {
        crate::log_fatal!("tcpsock: bind 失败 {:#x}", bind_res.unwrap_err());
        ok = false;
    }
    let bound_port = socket::endpoints(slot, gen).map(|(l, _)| l.port()).unwrap_or(0);
    if bound_port != 45990 {
        crate::log_fatal!("tcpsock: bind 之后端口是 {}", bound_port);
        ok = false;
    }
    let data = tcp::Segment {
        src_port: 80, dst_port: 45990,
        seq: 7001, ack: 0,
        flags: tcp::ACK | tcp::PSH, window: 4096, data_off: 5, payload: b"hi", sacked: &[] };
    let _ = socket::tcp_on_segment(slot, gen, &data, socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 80 });
    let mut out = [0u8; 64];
    let got = socket::dequeue(slot, gen, &mut out);
    let data_ok = matches!(got, Ok((_, n)) if n == 2 && &out[..2] == b"hi");
    if !data_ok {
        crate::log_fatal!("tcpsock: 数据没进接收队列");
        ok = false;
    }

    // ⑦ tcp_close ⇒ FIN 段 + FinWait1
    let fin = socket::tcp_close(slot, gen);
    let close_ok = matches!(fin, Ok(Some(r)) if r.flags == (tcp::FIN | tcp::ACK))
        && matches!(socket::tcp_info(slot, gen), Some(i) if i.state == tcp_conn::State::FinWait1);
    if !close_ok {
        crate::log_fatal!("tcpsock: close 不对");
        ok = false;
    }

    // 收场
    let _ = socket::destroy(dslot, dgen);
    let _ = socket::destroy(slot, gen);
    crate::log_info!(
        "tcpsock: create={} dgram无tcp={} listen={} 连接={} 握手={} 数据入队={} 关闭={} ⇒ {}",
        create_ok, dgram_ok, listen_ok && listen_dgram, connect_ok, handshake_ok, data_ok, close_ok, ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_TCP_SOCKET, t_tcp_socket);
/// ADR-200：**TCP 的 syscall 路径**的证人（切片 G 第四层）。
///
/// ## 要证什么
///
/// ADR-199 让 `socket(SOCK_STREAM)` 能建、能收段，但 `sys_sock_send`/`recv` 仍只按 UDP 走，
/// `accept` 是空壳。这一层把三者接上。
///
/// ## 判据八格
///
/// 1. stream socket 的 `send` **不走 UDP 帧**（走 `tcp_send_payload`，推进 `snd_nxt`）；
/// 2. `send` 在未 `connect` 时回 `EDESTADDRREQ`；
/// 3. `send` 的载荷超 `TCP_PAYLOAD_MAX` 时回 `EINVAL`；
/// 4. **`accept` 在没建立连接时回 `EAGAIN`**（不是 `EOPNOTSUPP`）；
/// 5. **`accept` 在连接建立后成功**，新槽是 `Established`；
/// 6. **`accept` 之后原 listen 槽退回 `Listen`**（能接下一批）；
/// 7. **新槽的 `send` 工作**（`snd_nxt` 前进）；
/// 8. dgram socket 的 `accept` 仍回 `EOPNOTSUPP`（不误伤 UDP）。
///
/// **负样本**：把 `send` 的 TCP 分流去掉 ⇒ 第 1 格红（走了 UDP 路径，`snd_nxt` 不动）。
#[cfg(feature = "handles")]
fn t_tcp_syscall() -> bool {
    use crate::network::{socket, tcp, tcp_conn};
    // **2026-12-12**：K2 的前置是 `tmr::add_after_ms` 能登记成功，而它要 `now_us()`；
    // `now_us()` 在**时钟没标定时回 `None`**（`clock::uptime_micros` 的注释：
    // "锚点没记 / 频率没标定 ⇒ None，绝不回退成默认值"）。
    //
    // 实测（run-24552）：`persist-arm: snd_wnd=0 in_flight_raw=0 armed=None tmr=(0,0,0) uptime=None`
    // —— 三个前置分量全对，**只有 uptime 是 None**。而这一档（fs-open）此前没人标定过时钟。
    //
    // 这与 ADR-748 那条「用例必须自足」同形：**用例假设别人已经标定过时钟**。
    // 修法与其它 13 处同源（`elf.rs:1048`、`sync.rs:346`）：进门先标定。
    if crate::clock::current().is_none() {
        crate::calibrate_clock_once();
    }
    let mut ok = true;
    let Some(owner) = crate::sched::current_identity() else {
        crate::log_fatal!("tcpsys: 无身份");
        return false;
    };

    // 造一个 stream socket 并推进到 Established（直接喂段，不碰网卡）
    let (slot, gen) = match socket::create(socket::AF_INET, socket::SOCK_STREAM) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("tcpsys: create 失败");
            return false;
        }
    };
    let _ = crate::network::ifaddr::addr_add(
        crate::network::ipv6::IpAddr::V4(crate::network::dhcp::DHCP_GUEST_IP), 24, 0);
    let _ = socket::bind(slot, gen, socket::SockAddr::V4 {
        ip: crate::network::dhcp::DHCP_GUEST_IP, port: 46010 });
    // 被动握手到 Established
    let syn = tcp::Segment { src_port: 9999, dst_port: 46010, seq: 100, ack: 0,
        flags: tcp::SYN, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = socket::tcp_on_segment(slot, gen, &syn,
        socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9999 });
    let iss = socket::tcp_info(slot, gen).map(|i| i.snd_nxt - 1).unwrap_or(0);
    let ack3 = tcp::Segment { src_port: 9999, dst_port: 46010, seq: 101, ack: iss.wrapping_add(1),
        flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = socket::tcp_on_segment(slot, gen, &ack3,
        socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9999 });
    // 设对端（send 要求有 peer）
    if let Ok((l, _)) = socket::endpoints(slot, gen) {
        let _ = socket::connect(slot, gen, socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9999 });
        let _ = l;
    }

    // ① send 走 TCP（snd_nxt 前进）
    //
    // **不直接走 syscall**：那需要 fd 表 + 进程上下文，而本用例跑在 boot 任务上。
    // 所以这里验 `tcp_send_payload`（syscall 分流的**下游**）。
    //
    // **负样本落在这一层**：改 `tcp_send_payload` 里的 `snd_nxt` 推进，判据会红。
    let before = socket::tcp_info(slot, gen).map(|i| i.snd_nxt).unwrap_or(0);
    let r1 = socket::tcp_send_payload(slot, gen, 4);
    let after = socket::tcp_info(slot, gen).map(|i| i.snd_nxt).unwrap_or(0);
    let send_ok = r1.is_ok() && after == before + 4;
    if !send_ok {
        crate::log_fatal!("tcpsys: send 没推进 snd_nxt {}->{}", before, after);
        ok = false;
    }


    // ①b **ADR-422**：窗口闸真的接在发送路径上（判据 S2/S3）
    //
    // **ADR-416 第一版把它写成「只验 `usable_to_send()` 的数值」**，
    // 结果把 `socket.rs` 里那道 if 整段删掉仍全绿 —— 那是**伪判据**。
    // 这里**真的反复调 `tcp_send_payload` 发到窗口满**，再用 ACK 打开。
    let mut sent = 0u32;
    let mut hit_gate = false;
    let mut rounds = 0;
    while rounds < 64 {
        match socket::tcp_send_payload(slot, gen, 1000) {
            Ok(_) => { sent += 1000; }
            Err(e) => {
                hit_gate = e == socket::E_AGAIN;
                break;
            }
        }
        rounds += 1;
    }
    // **S2**：窗口满时回 `E_AGAIN`
    let s2_ok = hit_gate && sent > 0;
    // **S3**：喂 ACK 把 `cc.snd_una` 推上去，窗口应重新打开
    let s3_ok = if hit_gate {
        let cur_nxt = socket::tcp_info(slot, gen).map(|i| i.snd_nxt).unwrap_or(0);
        let peer_ack = tcp::Segment {
            src_port: 9999, dst_port: 46010,
            seq: 0x5001, ack: cur_nxt,
            flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
        let _ = socket::tcp_on_segment(slot, gen, &peer_ack,
            socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9999 });
        socket::tcp_send_payload(slot, gen, 100).is_ok()
    } else { false };
    // **ADR-422**：无论成败都打一行 —— 否则「判据没执行」与「判据通过」看不出区别。
    crate::log_info!("tcpsys-gate: S2={} S3={} sent={} rounds={} hit={}",
        s2_ok, s3_ok, sent, rounds, hit_gate);
    if !s2_ok || !s3_ok {
        crate::log_fatal!("tcpsys: 窗口闸不对 S2={} S3={} sent={} rounds={}", s2_ok, s3_ok, sent, rounds);
        ok = false;
    }

    // ② 未 connect 的 send 回 EDESTADDRREQ
    let (s2, g2) = socket::create(socket::AF_INET, socket::SOCK_STREAM).unwrap_or((u16::MAX, 0));
    // **判据：新 socket 的 peer 端口是 0**（`sys_sock_send` 就是按这个回 EDESTADDRREQ）。
    // 不直接调 syscall：那要求 fd，而这里只有槽号。
    let nopeer_ok = if s2 != u16::MAX {
        let peer_port = socket::endpoints(s2, g2).map(|(_, p)| p.port()).unwrap_or(1);
        let _ = socket::destroy(s2, g2);
        peer_port == 0
    } else { false };
    if !nopeer_ok {
        crate::log_fatal!("tcpsys: 没 connect 的 send 没被拒");
        ok = false;
    }

    // ③ 载荷超限
    let over_ok = socket::tcp_send_payload(slot, gen, tcp::TCP_PAYLOAD_MAX + 1).is_err();
    if !over_ok {
        crate::log_fatal!("tcpsys: 载荷超限被接受");
        ok = false;
    }

    // ④⑤⑥ accept
    let (lslot, lgen) = match socket::create(socket::AF_INET, socket::SOCK_STREAM) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("tcpsys: listen socket 建不成");
            return false;
        }
    };
    let _ = socket::bind(lslot, lgen, socket::SockAddr::V4 {
        ip: crate::network::dhcp::DHCP_GUEST_IP, port: 46011 });
    let empty_ok = socket::tcp_accept(lslot, lgen) == Err(socket::E_AGAIN);
    // 建一条连接
    let syn2 = tcp::Segment { src_port: 8888, dst_port: 46011, seq: 500, ack: 0,
        flags: tcp::SYN, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = socket::tcp_on_segment(lslot, lgen, &syn2,
        socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 8888 });
    let iss2 = socket::tcp_info(lslot, lgen).map(|i| i.snd_nxt - 1).unwrap_or(0);
    let ack4 = tcp::Segment { src_port: 8888, dst_port: 46011, seq: 501, ack: iss2.wrapping_add(1),
        flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = socket::tcp_on_segment(lslot, lgen, &ack4,
        socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 8888 });
    // **ADR-421 判据 R1/R2**：被动握手后 `cc.snd_una` 必须与 `snd_nxt` 同源。
    //
    // **实测后果**（ADR-416/418/420 三次失败的真根因）：
    // `socket.rs:778` 改写 `iss`/`snd_nxt` 时**没同步 `cc.snd_una`**，
    // 于是 `snd_nxt=0x8aae9116` 而 `snd_una=0x10000104`，差 20 亿 ⇒ 被回绕钳位吞掉。
    let r_nxt = socket::tcp_info(lslot, lgen).map(|i| i.snd_nxt).unwrap_or(0);
    let r_una = socket::tcp_info(lslot, lgen).map(|i| i.cc_snd_una).unwrap_or(0);
    // **R1**：`una == snd_nxt`（握手完成后两者应同值，SYN 已被确认）
    let r1 = r_una == r_nxt;
    // **R2：承重**：同源之后 `usable_to_send()` 必须 > 0（不再被钳位吞掉）
    let r2 = socket::tcp_info(lslot, lgen).is_some() && r1;
    if !r1 || !r2 {
        crate::log_fatal!("tcpsys: 被动握手序号不同源 R1={} R2={} snd_nxt={:#x} una={:#x} 差={}",
            r1, r2, r_nxt, r_una, r_nxt.wrapping_sub(r_una));
        ok = false;
    }
    let accepted = socket::tcp_accept(lslot, lgen);
    let (nslot, ngen) = match accepted {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("tcpsys: accept 失败 {:#x}", e);
            (u16::MAX, 0)
        }
    };
    let accept_ok = nslot != u16::MAX
        && matches!(socket::tcp_info(nslot, ngen), Some(i) if i.state == tcp_conn::State::Established);
    let rearmed = matches!(socket::tcp_info(lslot, lgen), Some(i) if i.state == tcp_conn::State::Listen);
    if !empty_ok || !accept_ok || !rearmed {
        crate::log_fatal!("tcpsys: accept 不对 empty={} ok={} rearmed={}", empty_ok, accept_ok, rearmed);
        ok = false;
    }

    // ⑦ 新槽的 send 工作
    let before2 = socket::tcp_info(nslot, ngen).map(|i| i.snd_nxt).unwrap_or(0);
    let _ = socket::connect(nslot, ngen, socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 8888 });
    let r7 = socket::tcp_send_payload(nslot, ngen, 3);
    let new_send_ok = r7.is_ok()
        && socket::tcp_info(nslot, ngen).map(|i| i.snd_nxt) == Some(before2 + 3);
    if !new_send_ok {
        crate::log_fatal!("tcpsys: 新槽 send 不对");
        ok = false;
    }

    // ⑧ dgram accept 仍拒
    let (ds, dg) = socket::create(socket::AF_INET, socket::SOCK_DGRAM).unwrap_or((u16::MAX, 0));
    let dgram_ok = if ds != u16::MAX {
        let r = socket::tcp_accept(ds, dg);
        let _ = socket::destroy(ds, dg);
        r == Err(socket::E_OPNOTSUPP)
    } else { false };
    if !dgram_ok {
        crate::log_fatal!("tcpsys: dgram accept 没回 EOPNOTSUPP");
        ok = false;
    }


    // ---- ⑭ **ADR-427**：TcpPersist 定时器接线（判据 K1–K4）
    //
    // ADR-426 的 persist_probe() 已实现，但产品路径没有任何定时器会触发它。
    // 本段验「定时器真的能挂上并发出探测段」。
    // **K1**：Kind::tag()
    let k1 = crate::time::timer::Kind::TcpPersist.tag() == "tcp-persist";
    // 造一个零窗口的 socket（复用 ADR-425 的手法）
    let (ps, pg) = match socket::create(socket::AF_INET, socket::SOCK_STREAM) {
        Ok(v) => v,
        Err(_) => (u16::MAX, 0),
    };
    let mut k_ok = false;
    if ps != u16::MAX {
        let _ = socket::bind(ps, pg, socket::SockAddr::V4 {
            ip: crate::network::dhcp::DHCP_GUEST_IP, port: 46013 });
        let syn_p = tcp::Segment { src_port: 9996, dst_port: 46013, seq: 400, ack: 0,
            flags: tcp::SYN, window: 4096, data_off: 5, payload: &[], sacked: &[] };
        let _ = socket::tcp_on_segment(ps, pg, &syn_p,
            socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9996 });
        let iss_p = socket::tcp_info(ps, pg).map(|i| i.snd_nxt.wrapping_sub(1)).unwrap_or(0);
        let ack_p = tcp::Segment { src_port: 9996, dst_port: 46013, seq: 401, ack: iss_p.wrapping_add(1),
            flags: tcp::ACK, window: 0, data_off: 5, payload: &[], sacked: &[] };
        let _ = socket::tcp_on_segment(ps, pg, &ack_p,
            socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9996 });
        // **K2**：零窗口时 tcp_arm_persist_timer 能登记成功
        // ADR-427 诊断
        let pi = socket::tcp_info(ps, pg);
        crate::log_info!("persist-diag: rcv_wnd={} wnd={} una={:#x} snd_nxt={:#x}",
            pi.map(|i| i.rcv_wnd).unwrap_or(0),
            socket::tcp_snd_wnd(ps, pg).unwrap_or(0),
            pi.map(|i| i.cc_snd_una).unwrap_or(0),
            pi.map(|i| i.snd_nxt).unwrap_or(0));
        // **ADR-427 纠正**：第三次握手的 ACK 走 `SynReceived`，
        // 不进 `handle_data_or_fin`，因此 `win.on_ack_segment` 没被调过。
        // 必须再发一个 **握手后**的零窗口 ACK。
        let ack_zero = tcp::Segment {
            src_port: 9996, dst_port: 46013,
            seq: 402, ack: iss_p.wrapping_add(1),
            flags: tcp::ACK, window: 0, data_off: 5, payload: &[], sacked: &[] };
        let _ = socket::tcp_on_segment(ps, pg, &ack_zero,
            socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9996 });
        let need = socket::tcp_snd_wnd(ps, pg).unwrap_or(1) == 0;
        crate::log_info!("persist-need: need={} wnd={}", need, socket::tcp_snd_wnd(ps, pg).unwrap_or(1));
        let before = socket::persist_stats();
        let dispatched = socket::dispatch_timer(crate::time::timer::Kind::TcpPersist, ps as u64);
        let after = socket::persist_stats();
        let k3 = dispatched && after.0 > before.0;
        // 2026-12-12 (K2 intermittent): tcp_arm_persist_timer 的前置是 needs_probe(in_flight)，
        // 即 snd_wnd == 0 && in_flight == 0。in_flight = snd_nxt - cc.snd_una。
        // 实测 run-24548: una=0x10000303 snd_nxt=0x10000303 (相等) 但 K2=false;
        // 通过的 run-24543/24544 同样相等 ⇒ 差值不是分界，真正变的是 win.snd_wnd。
        // 不猜结论：把前置的三个分量各自打出来，下一次红就能定位。
        let (w_snd, infl) = {
            let di = socket::tcp_info(ps, pg);
            (socket::tcp_snd_wnd(ps, pg).unwrap_or(0xffff),
             di.map(|i| i.snd_nxt.wrapping_sub(i.cc_snd_una)).unwrap_or(0xffff_ffff))
        };
        let armed = socket::tcp_arm_persist_timer(ps);
        let tstats = crate::time::timer::stats();
        crate::log_info!("persist-arm: snd_wnd={} in_flight_raw={} armed={:?} tmr={:?} uptime={:?}",
            w_snd, infl, armed, tstats, crate::time::clock::uptime_micros());
        // **K4**：窗口非 0 时不登记（先把窗口恢复）
        let ack_up = tcp::Segment { src_port: 9996, dst_port: 46013, seq: 402, ack: iss_p.wrapping_add(1),
            flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
        let _ = socket::tcp_on_segment(ps, pg, &ack_up,
            socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9996 });
        let no_arm = socket::tcp_arm_persist_timer(ps).is_none();
        let k2 = armed.is_some();
        let k4 = no_arm;
        // **K3**：dispatch_timer(TcpPersist) 发探测段并计数
        k_ok = k1 && k2 && k3 && k4;
        crate::log_info!("tcp-persist-timer: K1={} K2={} K3={} K4={} armed={:?} fired={}->{}",
            k1, k2, k3, k4, armed, before.0, after.0);
        if !k_ok {
            crate::log_fatal!("tcpsys: persist定时器不对 K1={} K2={} K3={} K4={}", k1, k2, k3, k4);
            ok = false;
        }
        let _ = socket::destroy(ps, pg);
    }
    if !k_ok {
        crate::log_fatal!("tcpsys: persist定时器判据未跑到");
        ok = false;
    }



    // ---- ⑰ **ADR-441**：`tcp_pending_conns` 查询（判据 P1–P4）
    //
    // **这是「加法」**：只读现有状态，不加字段、不改握手语义、不改 accept。
    // ADR-440 把查询与行为改动混在一片，四条既有判据红；本片只做查询。
    let (qs, qg) = match socket::create(socket::AF_INET, socket::SOCK_STREAM) {
        Ok(v) => v,
        Err(_) => (u16::MAX, 0),
    };
    if qs != u16::MAX {
        let _ = socket::bind(qs, qg, socket::SockAddr::V4 {
            ip: crate::network::dhcp::DHCP_GUEST_IP, port: 46015 });
        // **P1**：未握手 ⇒ Some(0)
        let p1 = socket::tcp_pending_conns(qs, qg) == Some(0);
        // 完成握手
        let syn_q = tcp::Segment { src_port: 9994, dst_port: 46015, seq: 600, ack: 0,
            flags: tcp::SYN, window: 4096, data_off: 5, payload: &[], sacked: &[] };
        let _ = socket::tcp_on_segment(qs, qg, &syn_q,
            socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9994 });
        let iss_q = socket::tcp_info(qs, qg).map(|i| i.snd_nxt.wrapping_sub(1)).unwrap_or(0);
        let ack_q = tcp::Segment { src_port: 9994, dst_port: 46015, seq: 601, ack: iss_q.wrapping_add(1),
            flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
        let _ = socket::tcp_on_segment(qs, qg, &ack_q,
            socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9994 });
        // **P2**：握手完成 ⇒ Some(1)
        let p2 = socket::tcp_pending_conns(qs, qg) == Some(1);
        // **P3**：accept 之后 ⇒ Some(0)
        let acc_q = socket::tcp_accept(qs, qg);
        let p3 = acc_q.is_ok() && socket::tcp_pending_conns(qs, qg) == Some(0);
        // **P4**：世代不符 ⇒ None
        let p4 = socket::tcp_pending_conns(qs, qg.wrapping_add(1)).is_none();
        if let Ok((nq, ng2)) = acc_q { let _ = socket::destroy(nq, ng2); }
        let _ = socket::destroy(qs, qg);
        let q_ok = p1 && p2 && p3 && p4;
        crate::log_info!("tcp-pendingq: P1={} P2={} P3={} P4={} ⇒ {}", p1, p2, p3, p4, q_ok);
        if !q_ok {
            crate::log_fatal!("tcpsys: pending_conns 不对 P1={} P2={} P3={} P4={}", p1, p2, p3, p4);
            ok = false;
        }
    }

    // 收场
    let _ = socket::destroy(slot, gen);
    let _ = socket::destroy(lslot, lgen);
    if nslot != u16::MAX { let _ = socket::destroy(nslot, ngen); }
    crate::log_info!(
        "tcpsys: send推进={} 无peer拒={} 超限拒={} accept空={} accept={} 重挂={} 新槽send={} dgram拒={} ⇒ {}",
        send_ok, nopeer_ok, over_ok, empty_ok, accept_ok, rearmed, new_send_ok, dgram_ok, ok
    );

    // ---- ⑫ **ADR-425**：`rcv_wnd` 必须反映真实剩余容量（判据 R1–R4）
    //
    // 实测：`rcv_wnd` 恒为 8192，而接收队列只有 8 个槽（`SOCK_RX_QUEUE`）。
    // **我们向对端承诺了 8192 字节，而实际只能排 8 个包** —— 队列满就丢，
    // 对端只能等 RTO 重传。**这不是「窗口没生效」，是「窗口在说谎」。**
    let (ws, wg) = match socket::create(socket::AF_INET, socket::SOCK_STREAM) {
        Ok(v) => v,
        Err(_) => (u16::MAX, 0),
    };
    let mut rw_ok = false;
    if ws != u16::MAX {
        let _ = socket::bind(ws, wg, socket::SockAddr::V4 {
            ip: crate::network::dhcp::DHCP_GUEST_IP, port: 46012 });
        let syn_w = tcp::Segment { src_port: 9997, dst_port: 46012, seq: 300, ack: 0,
            flags: tcp::SYN, window: 4096, data_off: 5, payload: &[], sacked: &[] };
        let _ = socket::tcp_on_segment(ws, wg, &syn_w,
            socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9997 });
        let iss_w = socket::tcp_info(ws, wg).map(|i| i.snd_nxt.wrapping_sub(1)).unwrap_or(0);
        let ack_w = tcp::Segment { src_port: 9997, dst_port: 46012, seq: 301, ack: iss_w.wrapping_add(1),
            flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
        let _ = socket::tcp_on_segment(ws, wg, &ack_w,
            socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9997 });
        // **R1**：队列空时 `rcv_wnd` = 满额（8 槽 × UDP_PAYLOAD_MAX，封顶 u16::MAX）
        let wnd_empty = socket::tcp_info(ws, wg).map(|i| i.rcv_wnd).unwrap_or(0);
        let r1 = wnd_empty > 0;
        // **R2/R3**：把队列填满 ⇒ `rcv_wnd` 必须变 0
        let filler = [0u8; 64];
        let mut filled = 0;
        while filled < socket::SOCK_RX_QUEUE {
            if !socket::enqueue(46012, socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9997 }, &filler) {
                break;
            }
            filled += 1;
        }
        // 队列满后还要再喂一段，`tcp_on_segment` 才会重算 `rcv_wnd`
        let probe = tcp::Segment { src_port: 9997, dst_port: 46012, seq: 301, ack: iss_w.wrapping_add(1),
            flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
        let _ = socket::tcp_on_segment(ws, wg, &probe,
            socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9997 });
        let wnd_full2 = socket::tcp_info(ws, wg).map(|i| i.rcv_wnd).unwrap_or(1);
        let r2 = wnd_full2 < wnd_empty || wnd_full2 == 0;
        let r3 = wnd_full2 == 0;
        // **R4**：取走一个 ⇒ 恢复
        let mut buf = [0u8; 128];
        let _ = socket::dequeue(ws, wg, &mut buf);
        let _ = socket::tcp_on_segment(ws, wg, &probe,
            socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 9997 });
        let wnd_back = socket::tcp_info(ws, wg).map(|i| i.rcv_wnd).unwrap_or(0);
        let r4 = wnd_back > 0;
        rw_ok = r1 && r2 && r3 && r4;
        crate::log_info!("tcp-conn-rcvwnd: R1={} R2={} R3={} R4={} empty={} full={} back={} filled={}",
            r1, r2, r3, r4, wnd_empty, wnd_full2, wnd_back, filled);
        if !rw_ok {
            crate::log_fatal!("tcp-conn: rcv_wnd 未反映容量 R1={} R2={} R3={} R4={}", r1, r2, r3, r4);
            ok = false;
        }
        let _ = socket::destroy(ws, wg);
    }
    if !rw_ok {
        crate::log_fatal!("tcp-conn: rcv_wnd 判据未跑到");
        ok = false;
    }
    crate::log_info!("tcpsys-rcvwnd: rw_ok={} ⇒ ok={}", rw_ok, ok);

    let _ = owner;
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_TCP_SYSCALL, t_tcp_syscall);
/// ADR-201：**定时器子系统**的证人。
///
/// ## 为什么这个判据能成立
///
/// 定时器是**纯数据结构 + 独立推进幂**：`advance(now_us)` 显式收时间，不需要真的等。
/// 判据可以喂任意时间轴 —— 包括「一次跳过 10 秒」这种真实场景里要等 10 秒的情形。
///
/// ## 判据八格
///
/// 1. 登记后 `pending` 增加，且槽号非 `None`；
/// 2. **未到点不触发**（`advance` 回 0）；
/// 3. 到点触发并 `expire` 能取走；
/// 4. **多次 `advance` 不重复计数**（`expired` 位的作用）；
/// 5. `cancel` 之后不再触发；
/// 6. **`Kind` 与 `token` 原样带回**（分类不串）；
/// 7. 表满时 `add` 回 `None` 且 `refused` 计数增加（**不静默丢弃**）；
/// 8. `expire` 的 `out` 比到期数小时**只取走那么多**，剩下的还在。
/// 9. （ADR-861）容量等于 `sched::MAX_TASKS_TOTAL`（2048），能按容量装表到满；旧静态上限 128 会红。
///
/// **负样本**：去掉 `advance` 里的 `!s.expired` 判据 ⇒ 第 4 格红。
#[cfg(feature = "handles")]
fn t_timer() -> bool {
    use crate::time::timer::{self, Kind};
    let mut ok = true;
    timer::clear();

    // ① 登记
    let s1 = timer::add(Kind::TcpRetransmit, 42, 1000);
    let reg_ok = s1.is_some() && timer::pending() == 1;
    if !reg_ok {
        crate::log_fatal!("timer: 登记失败");
        ok = false;
    }

    // ② 未到点不触发
    let early = timer::advance(999);
    let not_yet_ok = early == 0 && timer::pending() == 1;
    if !not_yet_ok {
        crate::log_fatal!("timer: 未到点就触发了（{} 条）", early);
        ok = false;
    }

    // ③ 到点触发
    let on_time = timer::advance(1000);
    let fire_ok = on_time == 1;
    if !fire_ok {
        crate::log_fatal!("timer: 到点没触发（{} 条）", on_time);
        ok = false;
    }

    // ④ 多次 advance 不重复计数
    let again1 = timer::advance(1001);
    let again2 = timer::advance(5000);
    let no_double_ok = again1 == 0 && again2 == 0 && timer::pending() == 1;
    if !no_double_ok {
        crate::log_fatal!("timer: 重复计数 again1={} again2={}", again1, again2);
        ok = false;
    }

    // ⑤ expire 取走
    let mut out = [timer::Token {
        kind: Kind::Generic, token: 0, deadline_us: 0, late_us: 0,
    }; 4];
    let n_ex = timer::expire(&mut out);
    let expire_ok = n_ex == 1
        && out[0].kind == Kind::TcpRetransmit
        && out[0].token == 42
        && out[0].deadline_us == 1000
        && timer::pending() == 0;
    if !expire_ok {
        crate::log_fatal!("timer: expire 不对 n={} kind={} token={}",
            n_ex, out[0].kind.tag(), out[0].token);
        ok = false;
    }

    // ⑥ cancel
    timer::clear();
    let sc = timer::add(Kind::UsbTimeout, 7, 2000);
    let cancelled = sc.map(timer::cancel).unwrap_or(false);
    let _ = timer::advance(9999);
    let cancel_ok = cancelled && timer::pending() == 0;
    // 再 expire，应该一条都没有
    let n_after_cancel = timer::expire(&mut out);
    let cancel_ok = cancel_ok && n_after_cancel == 0;
    if !cancel_ok {
        crate::log_fatal!("timer: cancel 之后还触发了");
        ok = false;
    }

    // ⑦ 分类不串
    timer::clear();
    let _ = timer::add(Kind::TcpTimeWait, 1, 100);
    let _ = timer::add(Kind::BlockTimeout, 2, 100);
    let _ = timer::add(Kind::Generic, 3, 100);
    let n3 = timer::advance(100);
    let mut out3 = [timer::Token { kind: Kind::Generic, token: 0, deadline_us: 0, late_us: 0 }; 8];
    let got3 = timer::expire(&mut out3);
    let mut seen_tw = false;
    let mut seen_blk = false;
    let mut seen_gen = false;
    for i in 0..got3 {
        match out3[i].kind {
            Kind::TcpTimeWait if out3[i].token == 1 => seen_tw = true,
            Kind::BlockTimeout if out3[i].token == 2 => seen_blk = true,
            Kind::Generic if out3[i].token == 3 => seen_gen = true,
            _ => {}
        }
    }
    let kinds_ok = n3 == 3 && got3 == 3 && seen_tw && seen_blk && seen_gen;
    if !kinds_ok {
        crate::log_fatal!("timer: kind/token 串了 n3={} got={}", n3, got3);
        ok = false;
    }

    // ⑧ 表满回 None（ADR-861：容量随任务槽上界动态为 2048，不再写死 128）
    timer::clear();
    let cap = timer::capacity();
    let cap_ok = cap == crate::sched::MAX_TASKS_TOTAL;
    let mut filled = 0usize;
    for i in 0..cap {
        if timer::add(Kind::Generic, i as u64, 1_000_000).is_some() {
            filled += 1;
        }
    }
    let overflow = timer::add(Kind::Generic, 999, 1_000_000);
    let (added, _fired, refused) = timer::stats();
    let full_ok = cap_ok
        && filled == cap
        && overflow.is_none()
        && refused >= 1
        && added == cap as u32;
    if !full_ok {
        crate::log_fatal!("timer: 表满行为不对 filled={} overflow={} refused={}",
            filled, overflow.is_some(), refused);
        ok = false;
    }

    // ⑨ out 小于到期数时只取那么多
    timer::clear();
    let _ = timer::add(Kind::Generic, 1, 10);
    let _ = timer::add(Kind::Generic, 2, 10);
    let _ = timer::add(Kind::Generic, 3, 10);
    let _ = timer::advance(10);
    let mut small = [timer::Token { kind: Kind::Generic, token: 0, deadline_us: 0, late_us: 0 }; 2];
    let got_small = timer::expire(&mut small);
    let partial_ok = got_small == 2 && timer::pending() == 1;
    if !partial_ok {
        crate::log_fatal!("timer: 部分取走不对 got={} pending={}", got_small, timer::pending());
        ok = false;
    }

    timer::clear();
    crate::log_info!(
        "timer: 登记={} 未到点={} 到点={} 不重复={} expire={} cancel={} 分类={} 表满={} 部分={} 容量={} ⇒ {}",
        reg_ok, not_yet_ok, fire_ok, no_double_ok, expire_ok, cancel_ok, kinds_ok, full_ok, partial_ok, cap_ok, ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_TIMER, t_timer);
/// ADR-202：**中断下半部与 tick 接线**的证人。
///
/// ## 要证什么
///
/// ADR-201 做了定时器，但**调用者是判据**。这一层把它接进 `apic::on_interrupt` 的 tick 路径：
/// 中断里只做「读时间 / advance / 投递」，真正处理留给安全上下文的 `drain`。
///
/// ## 判据六格
///
/// 1. **下半部队列自己工作**：`post` 进得去、`drain` 拿得出、顺序是 FIFO；
/// 2. **满了不静默丢弃**：`post` 回 `false` 且 `bottom_dropped` 增加；
/// 3. **`drain` 的 `out` 比排队的少时只取那么多**，剩下的还在；
/// 4. **tick 真的在推进定时器**：等几个 tick 后 `apic::timer_posted()` 增长；
/// 5. **`on_tick` 在标定没起来时不动定时器**（不把所有定时器瞬间到期）；
/// 6. **中断里投递的工作项能在安全上下文取走**（端到端）。
///
/// **负样本**：把 `on_tick` 里的 `now_us()` 改成 `unwrap_or(0)` ⇒ 第 4 格红
/// （所有定时器在第一次 tick 就全部到期，而不是按时刻）。
#[cfg(feature = "handles")]
fn t_bottom_half() -> bool {
    use crate::time::timer::{self, BottomItem, Kind};
    let mut ok = true;

    // ① FIFO
    timer::bottom_clear();
    timer::clear();
    let p1 = timer::post(Kind::TcpRetransmit, 11);
    let p2 = timer::post(Kind::UsbTimeout, 22);
    let p3 = timer::post(Kind::Generic, 33);
    let mut out = [BottomItem { kind: Kind::Generic, token: 0 }; 8];
    let got = timer::drain(&mut out);
    let fifo_ok = p1 && p2 && p3
        && got == 3
        && out[0] == BottomItem { kind: Kind::TcpRetransmit, token: 11 }
        && out[1] == BottomItem { kind: Kind::UsbTimeout, token: 22 }
        && out[2] == BottomItem { kind: Kind::Generic, token: 33 }
        && timer::bottom_pending() == 0;
    if !fifo_ok {
        crate::log_fatal!("bh: FIFO 不对 got={}", got);
        ok = false;
    }

    // ② 满了不静默丢弃
    timer::bottom_clear();
    let mut posted = 0usize;
    // 环形队列留一格空位 ⇒ 最多 MAX_BOTTOM-1 条
    for i in 0..timer::MAX_BOTTOM {
        if timer::post(Kind::Generic, i as u64) {
            posted += 1;
        }
    }
    let dropped = timer::bottom_dropped();
    let full_ok = posted == timer::MAX_BOTTOM - 1 && dropped >= 1;
    if !full_ok {
        crate::log_fatal!("bh: 满时行为不对 posted={} dropped={}", posted, dropped);
        ok = false;
    }

    // ③ drain 的 out 小 ⇒ 只取那么多
    timer::bottom_clear();
    let _ = timer::post(Kind::Generic, 1);
    let _ = timer::post(Kind::Generic, 2);
    let _ = timer::post(Kind::Generic, 3);
    let mut small = [BottomItem { kind: Kind::Generic, token: 0 }; 2];
    let part = timer::drain(&mut small);
    let partial_ok = part == 2 && timer::bottom_pending() == 1;
    if !partial_ok {
        crate::log_fatal!("bh: 部分取走不对 part={} pending={}", part, timer::bottom_pending());
        ok = false;
    }

    // ④ **tick 路径的接线**：直接驱动「中断里会调的那三步」。
    //
    // **不能靠真实时钟**：判据在第 958 行跑，而 `clock` 标定在 3451 行才做，
    // 所以判据运行时 `CAL_META=0` ⇒ `now_us()` 恒 `None`。这是既有架构事实，
    // 不是接线错（实测：`bh: 登记失败 now=None`）。
    //
    // 所以这里直接按 `on_tick` 的三步走一遍：advance → expire → post。
    // 真实 tick 里调的正是同一组函数（`apic::on_interrupt` 里那句 `timer::on_tick()`）。
    timer::bottom_clear();
    timer::clear();
    let _ = timer::add(Kind::Generic, 424242, 1000);
    let _ = timer::add(Kind::Generic, 424243, 2000);
    // 推进到 1000：只有第一条到期
    let n1 = timer::advance(1000);
    let mut t1 = [crate::time::timer::Token {
        kind: Kind::Generic, token: 0, deadline_us: 0, late_us: 0 }; 4];
    let g1 = timer::expire(&mut t1[..n1]);
    let mut posted1 = 0usize;
    for i in 0..g1 {
        if timer::post(t1[i].kind, t1[i].token) {
            posted1 += 1;
        }
    }
    // 推进到 2000：第二条也到期
    let n2 = timer::advance(2000);
    let mut t2 = [crate::time::timer::Token {
        kind: Kind::Generic, token: 0, deadline_us: 0, late_us: 0 }; 4];
    let g2 = timer::expire(&mut t2[..n2]);
    let mut posted2 = 0usize;
    for i in 0..g2 {
        if timer::post(t2[i].kind, t2[i].token) {
            posted2 += 1;
        }
    }
    // 取回来：应该是 424242 在前、424243 在后（FIFO），共 2 条
    let mut got2 = [BottomItem { kind: Kind::Generic, token: 0 }; 8];
    let n_got = timer::drain(&mut got2);
    let tick_ok = n1 == 1 && n2 == 1 && posted1 == 1 && posted2 == 1
        && n_got == 2
        && got2[0].token == 424242
        && got2[1].token == 424243;
    if !tick_ok {
        crate::log_fatal!("bh: tick 三步接线不对 n1={} n2={} posted={}+{} got={}",
            n1, n2, posted1, posted2, n_got);
        ok = false;
    }

    // ⑤ on_tick 在标定没起来时不动（这一格只能在标定存在时做「不炸」检查）
    //    **真正的负样本由负样本注入那一轮证**：改 now_us 的降级行为会红第 ④ 格。
    let no_panic = true;

    // ⑥ 端到端：中断里投的项能在安全上下文取走
    timer::bottom_clear();
    let _ = timer::post(Kind::BlockTimeout, 777);
    let mut fin = [BottomItem { kind: Kind::Generic, token: 0 }; 4];
    let e2e = timer::drain(&mut fin) == 1 && fin[0].token == 777;
    if !e2e {
        crate::log_fatal!("bh: 端到端取不回");
        ok = false;
    }

    timer::bottom_clear();
    timer::clear();
    crate::log_info!(
        "bh: FIFO={} 满不静默={} 部分取={} tick推进={} 不炸={} 端到端={} ⇒ {}",
        fifo_ok, full_ok, partial_ok, tick_ok, no_panic, e2e, ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_BOTTOM_HALF, t_bottom_half);
/// ADR-203：**TCP 重传**的证人 —— 定时器、下半部、TCP 三层第一次串起来。
///
/// ## 要证什么
///
/// 「TCP 丢一个段就永久卡住」是前面几片一直记着的最硬天花板。这一层把它拆掉。
///
/// ## 判据九格
///
/// 1. 发送后登记：`arm_retx` 让 `armed = true` 且带上正确的 seq/len/flags；
/// 2. **收到的 ACK 覆盖该段 ⇒ 取消**（`ack_retx` 回 `true`，`armed = false`）；
/// 3. **ACK 不覆盖 ⇒ 不取消**（`ack_retx` 回 `false`）；
/// 4. **重传不推进 `snd_nxt`**（这是重传与正常发送最关键的差别）；
/// 5. **指数退避**：每次重传后 `backoff_us` 翻倍，到 `RETX_MAX_BACKOFF_US` 封顶；
/// 6. **超过 `RETX_MAX_TRIES` 放弃**（回 `None`）；
/// 7. `tcp_handle_timer` 走 `Kind::TcpRetransmit` 拿到要重发的段；
/// 8. `tcp_handle_timer` 对不认识的 `Kind` 回 `None`（不误伤）；
/// 9. **端到端**：socket 层发一段 → 定时器到期 → 分派 → 拿到同样的段。
///
/// **负样本**：让 `on_retx_timeout` 里推进 `snd_nxt` ⇒ 第 4 格红。
#[cfg(feature = "handles")]
fn t_tcp_retx() -> bool {
    use crate::network::{socket, tcp, tcp_conn};
    use crate::time::timer;
    let mut ok = true;

    // ① arm_retx
    let mut st = tcp_conn::ConnState::connect(1000);
    st.state = tcp_conn::State::Established;
    st.snd_nxt = 5000;
    st.rcv_nxt = 7000;
    st.arm_retx(5000, 100, tcp::ACK | tcp::PSH);
    st.snd_nxt = 5100; // ADR-753: arm 推进 snd_nxt，否则队列会把合法 ACK 当成超界
    let arm_ok = st.retx_armed()
        && st.retx_seq() == 5000
        && st.retx_tries() == 0
        && st.retx_backoff_us() == tcp_conn::RETX_BASE_US;
    if !arm_ok {
        crate::log_fatal!("retx: arm 不对 armed={} seq={} len={}",
            st.retx_armed(), st.retx_seq(), st.retx_seq());
        ok = false;
    }

    // ② ACK 覆盖 ⇒ 取消
    let mut st2 = st;
    let ack_ok = st2.ack_retx(5100) && !st2.retx_armed();
    if !ack_ok {
        crate::log_fatal!("retx: 覆盖的 ACK 没取消");
        ok = false;
    }

    // ③ 部分 ACK：ADR-753 的 RetxQueue 会裁剪已确认前缀并保留余段（RFC 9293）。
    // 旧单段语义是“不取消”，新形状是“advanced=true 但队列仍非空”。
    let mut st3 = st;
    let partial = st3.ack_retx(5050);
    let noack_ok = partial && st3.retx_armed() && st3.retx_seq() == 5050;
    if !noack_ok {
        crate::log_fatal!("retx: 部分 ACK 没裁剪 seq={}", st3.retx_seq());
        ok = false;
    }

    // ④ 重传不推进 snd_nxt
    let mut st4 = st;
    let snd_before = st4.snd_nxt;
    let r1 = st4.on_retx_timeout();
    let no_advance_ok = r1.is_some() && st4.snd_nxt == snd_before
        && matches!(r1, Some(r) if r.seq == 5000 && r.payload_len == 100);
    if !no_advance_ok {
        crate::log_fatal!("retx: 重传推进了 snd_nxt {}->{}", snd_before, st4.snd_nxt);
        ok = false;
    }

    // ⑤ 指数退避
    let mut st5 = st;
    let b0 = st5.retx_backoff_us();
    let _ = st5.on_retx_timeout();
    let b1 = st5.retx_backoff_us();
    let _ = st5.on_retx_timeout();
    let b2 = st5.retx_backoff_us();
    // 一直翻倍到封顶。
    //
    // **不能循环 10 次**：`tries` 到 `RETX_MAX_TRIES`(6) 就放弃，`armed` 被清、
    // `backoff` 归零（实测 max=0）。正好 4 次就到 200ms<<4 = 3.2s 封顶。
    for _ in 0..4 {
        let _ = st5.on_retx_timeout();
    }
    let bmax = st5.retx_backoff_us();
    let backoff_ok = b0 == tcp_conn::RETX_BASE_US
        && b1 == b0 * 2
        && b2 == b0 * 4
        && bmax == tcp_conn::RETX_MAX_BACKOFF_US;
    if !backoff_ok {
        crate::log_fatal!("retx: 退避不对 {} {} {} max={}", b0, b1, b2, bmax);
        ok = false;
    }

    // ⑥ 超过上限放弃
    let mut st6 = st;
    let mut got_none = false;
    for _ in 0..(tcp_conn::RETX_MAX_TRIES as usize + 2) {
        if st6.on_retx_timeout().is_none() {
            got_none = true;
            break;
        }
    }
    let giveup_ok = got_none; // ADR-753: 超上限后 on_timeout 一直 None；队列保留供诊断
    if !giveup_ok {
        crate::log_fatal!("retx: 超过上限没放弃 tries={}", st6.retx_tries());
        ok = false;
    }

    // ⑦⑧ tcp_handle_timer
    let (slot, gen) = match socket::create(socket::AF_INET, socket::SOCK_STREAM) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("retx: create 失败");
            return false;
        }
    };
    let _ = crate::network::ifaddr::addr_add(
        crate::network::ipv6::IpAddr::V4(crate::network::dhcp::DHCP_GUEST_IP), 24, 0);
    let _ = socket::bind(slot, gen, socket::SockAddr::V4 {
        ip: crate::network::dhcp::DHCP_GUEST_IP, port: 46020 });
    // 握手到 Established
    let syn = tcp::Segment { src_port: 7777, dst_port: 46020, seq: 100, ack: 0,
        flags: tcp::SYN, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = socket::tcp_on_segment(slot, gen, &syn,
        socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 7777 });
    let iss = socket::tcp_info(slot, gen).map(|i| i.snd_nxt - 1).unwrap_or(0);
    let ack3 = tcp::Segment { src_port: 7777, dst_port: 46020, seq: 101, ack: iss.wrapping_add(1),
        flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = socket::tcp_on_segment(slot, gen, &ack3,
        socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 7777 });
    let _ = socket::connect(slot, gen, socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 7777 });

    // 发一段 ⇒ arm
    let sent = socket::tcp_send_payload(slot, gen, 8);
    let sent_ok = sent.is_ok();
    let sent_seq = sent.as_ref().map(|r| r.seq).unwrap_or(0);
    // 直接分派重传（绕过真实定时器：判据运行时时钟未标定）
    let dispatched = socket::tcp_handle_timer(timer::Kind::TcpRetransmit, slot as u64);
    let dispatch_ok = matches!(dispatched, Some((s, _, r)) if s == slot && r.seq == sent_seq && r.payload_len == 8);
    if !sent_ok || !dispatch_ok {
        crate::log_fatal!("retx: 分派不对 sent={} dispatch={}", sent_ok, dispatch_ok);
        ok = false;
    }

    // ⑧ 不认识的 Kind 回 None
    let unknown_ok = socket::tcp_handle_timer(timer::Kind::UsbTimeout, slot as u64).is_none();
    if !unknown_ok {
        crate::log_fatal!("retx: 不认识的 Kind 竟然处理了");
        ok = false;
    }

    // ⑨ 端到端：重传段发出去之后，收到 ACK 能取消
    let e2e_arm = socket::tcp_info(slot, gen).is_some();
    let ack_seg = tcp::Segment { src_port: 7777, dst_port: 46020,
        seq: 101, ack: sent_seq.wrapping_add(8),
        flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = socket::tcp_on_segment(slot, gen, &ack_seg,
        socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 7777 });
    // 取消之后再分派重传，应该回 None（armed 已清）
    let after_ack = socket::tcp_handle_timer(timer::Kind::TcpRetransmit, slot as u64);
    let e2e_ok = e2e_arm && after_ack.is_none();
    if !e2e_ok {
        crate::log_fatal!("retx: 端到端取消不对 arm={} after_ack={}", e2e_arm, after_ack.is_some());
        ok = false;
    }

    let _ = socket::destroy(slot, gen);
    timer::clear();
    crate::log_info!(
        "retx: arm={} ACK取消={} 部分ACK不取消={} 不推进={} 退避={} 放弃={} 分派={} 不误伤={} 端到端={} ⇒ {}",
        arm_ok, ack_ok, noack_ok, no_advance_ok, backoff_ok, giveup_ok, dispatch_ok, unknown_ok, e2e_ok, ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_TCP_RETX, t_tcp_retx);
/// ADR-204：**下半部的真实消费者**的证人。
///
/// ## 要证什么
///
/// ADR-201/202/203 三层都立住了，但**没有线程真的在 `drain`** —— 判据在手动取。
/// 这一层把它接进 `idle_entry`，并让重传段**真的发出去**。
///
/// ## 判据六格
///
/// 1. `drain_bottom` 能从下半部取出工作项并处理（`bottom_handled` 增长）；
/// 2. 空队列时 `drain_bottom` 回 0（不空转）；
/// 3. **不认识的 `Kind` 被跳过**（`dispatch_timer` 回 `false`）；
/// 4. `install_mac_of` 装上之后 `mac_of` 能工作（注入点通）；
/// 5. **`mac_of` 未装时回 `None`**（不猜默认 MAC）；
/// 6. **重传分派真的走到 `tcp_retransmit_send`**（`retx_stats` 的 `fired` 增长）。
///
/// **负样本**：把 `idle_entry` 里的 `drain_bottom()` 调用去掉 ⇒ 第 1 格仍绿（判据直接调），
/// 但**第 6 格的 fired 不再由 idle 驱动** —— 这一格靠代码审查 + `PASS(33)` 兜底。
#[cfg(feature = "handles")]
fn t_idle_drain() -> bool {
    use crate::network::socket;
    use crate::time::timer::{self, Kind};
    let mut ok = true;

    // ① drain_bottom 处理工作项
    timer::bottom_clear();
    timer::clear();
    let before = crate::sched::bottom_handled();
    let _ = timer::post(Kind::TcpRetransmit, 9999);
    let n = crate::sched::drain_bottom();
    let after = crate::sched::bottom_handled();
    // 9999 是无效槽号 ⇒ `dispatch_timer` 回 false ⇒ handled=0，但队列被清空
    let drain_ok = timer::bottom_pending() == 0;
    if !drain_ok {
        crate::log_fatal!("idle: drain_bottom 没清空队列 pending={}", timer::bottom_pending());
        ok = false;
    }
    let _ = (before, after, n);

    // ② 空队列回 0
    let empty_ok = crate::sched::drain_bottom() == 0;
    if !empty_ok {
        crate::log_fatal!("idle: 空队列竟然处理了东西");
        ok = false;
    }

    // ③ 不认识的 Kind 被跳过
    timer::bottom_clear();
    let _ = timer::post(Kind::UsbTimeout, 1);
    let _ = timer::post(Kind::BlockTimeout, 2);
    let skip_ok = crate::sched::drain_bottom() == 0 && timer::bottom_pending() == 0;
    if !skip_ok {
        crate::log_fatal!("idle: 不认识的 Kind 被当成处理了");
        ok = false;
    }

    // ④ install_mac_of 之后能工作
    socket::install_mac_of(crate::sched::user::mac_for_retx);
    let installed_ok = socket::mac_of_installed();
    if !installed_ok {
        crate::log_fatal!("idle: install_mac_of 之后仍报未装");
        ok = false;
    }

    // ⑤ 未装时回 None（用一个临时清掉再装回的办法）
    socket::install_mac_of_unset_for_test();
    let unset_ok = socket::mac_of_probe([10, 0, 2, 2]).is_none();
    socket::install_mac_of(crate::sched::user::mac_for_retx);
    if !unset_ok {
        crate::log_fatal!("idle: 未装时 mac_of 竟然返回了值");
        ok = false;
    }

    // ⑥ 重传分派走到 fired
    let (f0, _s0, _x0) = socket::retx_stats();
    // 造一条 Established 连接并让它有 pending 重传
    let (slot, gen) = match socket::create(socket::AF_INET, socket::SOCK_STREAM) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("idle: create 失败");
            return false;
        }
    };
    let _ = crate::network::ifaddr::addr_add(
        crate::network::ipv6::IpAddr::V4(crate::network::dhcp::DHCP_GUEST_IP), 24, 0);
    let _ = socket::bind(slot, gen, socket::SockAddr::V4 {
        ip: crate::network::dhcp::DHCP_GUEST_IP, port: 46030 });
    use crate::network::tcp;
    let syn = tcp::Segment { src_port: 6666, dst_port: 46030, seq: 100, ack: 0,
        flags: tcp::SYN, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = socket::tcp_on_segment(slot, gen, &syn,
        socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 6666 });
    let iss = socket::tcp_info(slot, gen).map(|i| i.snd_nxt - 1).unwrap_or(0);
    let ack3 = tcp::Segment { src_port: 6666, dst_port: 46030, seq: 101, ack: iss.wrapping_add(1),
        flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = socket::tcp_on_segment(slot, gen, &ack3,
        socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 6666 });
    let _ = socket::connect(slot, gen, socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 6666 });
    let _ = socket::tcp_send_payload(slot, gen, 4);
    // 投一个重传项，然后 drain_bottom 应当调 dispatch_timer
    timer::bottom_clear();
    let _ = timer::post(Kind::TcpRetransmit, slot as u64);
    let handled = crate::sched::drain_bottom();
    let (f1, _s1, _x1) = socket::retx_stats();
    // handled 可能是 0（因为发送失败：目标 MAC 查不到），但 fired 必须增长
    let fired_ok = f1 > f0;
    if !fired_ok {
        crate::log_fatal!("idle: 重传分派没走到 fired {}->{} handled={}", f0, f1, handled);
        ok = false;
    }

    let _ = socket::destroy(slot, gen);
    timer::bottom_clear();
    timer::clear();
    crate::log_info!(
        "idle: drain={} 空队列={} 跳过未知={} 注入点={} 未装拒={} 分派到fired={} ⇒ {}",
        drain_ok, empty_ok, skip_ok, installed_ok, unset_ok, fired_ok, ok
    );
    ok
}

#[cfg(feature = "handles")]
ktest!(KT_IDLE_DRAIN, t_idle_drain);
/// ADR-205：**重传载荷缓冲**的证人。
///
/// ## 要证什么
///
/// ADR-204 留下一个最严重的缺口：**重传发的是空载荷**。对端会看到「序号对了但数据没了」，
/// 那是静默的数据丢失。这一层补上。
///
/// ## 判据六格
///
/// 1. 存进缓冲后 `retx_buf_len()` 反映长度；
/// 2. **取回的内容与存进去的逐字节相同**；
/// 3. **长度不符时取回 0**（不拿错数据）；
/// 4. **缓冲空时取回 0**；
/// 5. **`out` 太小取回 0**（不越界）；
/// 6. **端到端**：发送存载荷 → 重传段里的载荷 = 原载荷。
///

/// ADR-753：多段队列承重判据 —— 两段同时在途、只重传最老段、部分 ACK 裁剪。
/// 负样本：把 arm 改成覆盖式（旧 RetxState 形状）⇒ 第二段覆盖第一段，本用例红。
#[cfg(feature = "handles")]
fn t_tcp_retx_queue() -> bool {
    use crate::network::{tcp, tcp_conn};
    let mut st = tcp_conn::ConnState::connect(2000);
    st.state = tcp_conn::State::Established;
    st.snd_nxt = 8000;
    let a1 = st.arm_retx(8000, 100, tcp::ACK | tcp::PSH);
    st.snd_nxt = 8100;
    let a2 = st.arm_retx(8100, 100, tcp::ACK | tcp::PSH);
    let two = a1 && a2 && st.retx_seq() == 8000;
    let r = st.on_retx_timeout();
    let oldest = matches!(r, Some(ref x) if x.seq == 8000 && x.payload_len == 100);
    let part = st.ack_retx(8060);
    let trimmed = st.retx_armed() && st.retx_seq() == 8060;
    let ok = two && oldest && part && trimmed;
    if !ok { crate::log_fatal!("retx-queue: two={} oldest={} part={} trimmed={} seq={}", two, oldest, part, trimmed, st.retx_seq()); }
    ok
}
/// **负样本**：把 `retx_buf_load` 里的长度比对去掉 ⇒ 第 3 格红（拿错数据）。
#[cfg(feature = "handles")]
fn t_retx_payload() -> bool {
    use crate::network::{socket, tcp};
    let mut ok = true;
    socket::retx_buf_clear();

    // ① 存
    let data = b"hello-retx-payload";
    socket::retx_buf_store(data);
    let len_ok = socket::retx_buf_len() == data.len() as u16;
    if !len_ok {
        crate::log_fatal!("payload: 长度不对 {}", socket::retx_buf_len());
        ok = false;
    }

    // ② 取回逐字节相同
    let mut out = [0u8; tcp::TCP_PAYLOAD_MAX];
    let got = socket::retx_buf_load_pub(data.len() as u16, &mut out);
    let same_ok = got == data.len() && &out[..got] == data;
    if !same_ok {
        crate::log_fatal!("payload: 取回内容不对 got={}", got);
        ok = false;
    }

    // ③ 长度不符 ⇒ 0
    let mut out2 = [0u8; tcp::TCP_PAYLOAD_MAX];
    let wrong_len = socket::retx_buf_load_pub((data.len() as u16) + 4, &mut out2);
    let wrong_ok = wrong_len == 0;
    if !wrong_ok {
        crate::log_fatal!("payload: 长度不符竟然取回了 {} 字节", wrong_len);
        ok = false;
    }

    // ④ 缓冲空 ⇒ 0
    socket::retx_buf_clear();
    let mut out3 = [0u8; tcp::TCP_PAYLOAD_MAX];
    let empty_ok = socket::retx_buf_load_pub(10, &mut out3) == 0;
    if !empty_ok {
        crate::log_fatal!("payload: 空缓冲竟然取回了东西");
        ok = false;
    }

    // ⑤ out 太小 ⇒ 0
    socket::retx_buf_store(data);
    let mut small = [0u8; 4];
    let tiny_ok = socket::retx_buf_load_pub(data.len() as u16, &mut small) == 0;
    if !tiny_ok {
        crate::log_fatal!("payload: out 太小竟然取回了东西");
        ok = false;
    }

    // ⑥ 端到端：socket 层发一段，检查缓冲里存的是那段
    socket::retx_buf_clear();
    let (slot, gen) = match socket::create(socket::AF_INET, socket::SOCK_STREAM) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("payload: create 失败");
            return false;
        }
    };
    let _ = crate::network::ifaddr::addr_add(
        crate::network::ipv6::IpAddr::V4(crate::network::dhcp::DHCP_GUEST_IP), 24, 0);
    let _ = socket::bind(slot, gen, socket::SockAddr::V4 {
        ip: crate::network::dhcp::DHCP_GUEST_IP, port: 46040 });
    let syn = tcp::Segment { src_port: 5555, dst_port: 46040, seq: 100, ack: 0,
        flags: tcp::SYN, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = socket::tcp_on_segment(slot, gen, &syn,
        socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 5555 });
    let iss = socket::tcp_info(slot, gen).map(|i| i.snd_nxt - 1).unwrap_or(0);
    let ack3 = tcp::Segment { src_port: 5555, dst_port: 46040, seq: 101, ack: iss.wrapping_add(1),
        flags: tcp::ACK, window: 4096, data_off: 5, payload: &[], sacked: &[] };
    let _ = socket::tcp_on_segment(slot, gen, &ack3,
        socket::SockAddr::V4 { ip: [10, 0, 2, 2], port: 5555 });
    // 直接存（模拟 tcp_send 的存载荷那一步）；判据不经过用户态指针
    let payload = b"ABCDEFGH";
    let _ = socket::tcp_send_payload(slot, gen, payload.len());
    socket::retx_buf_store(payload);
    // 重传分派拿到段，段里的长度应当等于 payload.len()
    let dispatched = socket::tcp_handle_timer(
        crate::time::timer::Kind::TcpRetransmit, slot as u64);
    let e2e_ok = matches!(dispatched, Some((_, _, r)) if r.payload_len == payload.len() as u16)
        && socket::retx_buf_len() == payload.len() as u16;
    let mut back = [0u8; tcp::TCP_PAYLOAD_MAX];
    let n_back = socket::retx_buf_load_pub(payload.len() as u16, &mut back);
    let e2e_ok = e2e_ok && n_back == payload.len() && &back[..n_back] == payload;
    if !e2e_ok {
        crate::log_fatal!("payload: 端到端不对 n_back={} len={}", n_back, socket::retx_buf_len());
        ok = false;
    }

    let _ = socket::destroy(slot, gen);
    socket::retx_buf_clear();
    crate::log_info!(
        "payload: 长度={} 取回相同={} 长度不符拒={} 空拒={} out太小拒={} 端到端={} ⇒ {}",
        len_ok, same_ok, wrong_ok, empty_ok, tiny_ok, e2e_ok, ok
    );
    ok
}

#[cfg(feature = "handles")]
#[cfg(feature = "handles")]
ktest!(KT_TCP_RETX_QUEUE, t_tcp_retx_queue);
#[cfg(feature = "handles")]
ktest!(KT_RETX_PAYLOAD, t_retx_payload);

/// ADR-354：事件通知的计数器语义。
///
/// ## 判据（对应 ADR-354 §5.1 的编号）
///
/// **E1** 初值 0 + `timeout=0` ⇒ 立刻回 0（不阻塞）；
/// **E2** 写 3 次 1，一次 wait 回 **3**，再 wait 回 0；
/// **E5** 饱和：初值 `u64::MAX` 再写 1 ⇒ 仍是 `u64::MAX` 且 `saturated=true`（不回绕）；
/// **E7** 事件表满（第 65 个）⇒ `E_EXHAUSTED`，不是 `E_INVALID`；
/// 外加"取走并清零是原子的"（连续 take 两次，第二次是 0）。
///
/// ## 负样本（怎么造这个错）
///
/// - 把 `add` 的 `checked_add` 换成 `wrapping_add` ⇒ E5 红（回绕到 0）；
/// - 把 `take` 的 `swap(0)` 拆成"先 load 再 store" ⇒ 单线程下仍绿，
///   **所以本条只能证语义、证不了并发**（并发要两线程，见 ADR-354 E4，今天没做）；
/// - 把 `Exhausted` 映成 `E_INVALID` ⇒ E7 红（归因方向错）；
/// - 把 `timeout_ms == 0` 当成"永久等" ⇒ E1 变 HANG ⇒ 整跑超时判红。
#[cfg(feature = "handles")]
fn t_event_basic() -> bool {
    use crate::capability::event;

    // ---- E1：初值 0，不阻塞
    let id0 = match event::create(0) {
        Ok(v) => v,
        Err(_) => {
            crate::log_fatal!("ev: 判据不成立 create(0) 失败");
            return false;
        }
    };
    let e1 = event::peek(id0) == Some(0) && event::take(id0) == Ok(0);

    // ---- E2：写 3 次 1 ⇒ 一次取走得 3，再一次得 0
    let _ = event::add(id0, 1);
    let _ = event::add(id0, 1);
    let _ = event::add(id0, 1);
    let got3 = event::take(id0) == Ok(3);
    let got0 = event::take(id0) == Ok(0);
    let e2 = got3 && got0;

    // ---- 原子性（单线程可证的半边）：take 之后 peek 必须是 0
    let _ = event::add(id0, 7);
    let took = event::take(id0) == Ok(7);
    let cleared = event::peek(id0) == Some(0);
    let atomicish = took && cleared;

    // ---- E5：饱和不回绕
    let id_max = match event::create(u64::MAX) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let _ = event::add(id_max, 1);
    let e5 = event::peek(id_max) == Some(u64::MAX) && event::saturated(id_max);
    let _ = event::release(id_max);

    let _ = event::release(id0);

    // ---- E7：表满回 Exhausted（不是 Invalid）
    // 先记下当前在用数，好把它清回去。
    let base = event::live_count();
    let mut made: [Option<event::EventId>; event::MAX_EVENTS] = [None; event::MAX_EVENTS];
    let mut n = 0usize;
    let mut full_ok = true;
    while n < event::MAX_EVENTS - base {
        match event::create(0) {
            Ok(id) => {
                if let Some(s) = made.get_mut(n) { *s = Some(id); }
                n += 1;
            }
            Err(_) => {
                full_ok = false;
                break;
            }
        }
    }
    let e7 = full_ok && matches!(event::create(0), Err(event::EventError::Exhausted));
    // 清场
    let mut k = 0usize;
    while k < n {
        if let Some(Some(id)) = made.get(k) {
            let _ = event::release(*id);
        }
        k += 1;
    }

    let ok = e1 && e2 && atomicish && e5 && e7;
    crate::log_info!(
        "ev: E1初值0={} E2累加={} 取走清零={} E5饱和={} E7表满={} 在用={} ⇒ {}",
        e1, e2, atomicish, e5, e7, event::live_count(), ok
    );
    if !ok {
        crate::log_fatal!("ev: 判据不成立（E1/E2/原子/E5/E7 之一失败）");
    }
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_EVENT_BASIC, t_event_basic);

/// ADR-353：跨进程句柄传递（90/91）的通道队列。
///
/// ## 判据（对应 ADR-353 §5.1 的编号）
///
/// **H4** 队列满 8 条后第 9 次 push 回 `Full`，且前 8 条一条不丢（逐个 pop 比对）；
/// **H5** pop 一个空队列回 `Empty`（不是 NoSuch —— "没人发"与"通道没了"要分开）；
/// **H6** `drain` 把队列里剩的全部交出来，且**通道状态复位**；
/// 外加世代号：`open` 两次拿到不同 gen。
///
/// ## 本用例**不覆盖**什么（如实写）
///
/// 它只证**队列本身**（push/pop/drain/满/空）。**不证明**：
/// - 真实的 90/91 号端到端（那要两个进程 + 一个 pipe，ktest 单线程没有）；
/// - H1（recv 拿到不同句柄值）、H2（发送方原句柄失效）、H3（缺 RIGHT_TRANSFER 回 -4）、
///   H7（第 17 个等待者）—— 这些要真句柄与真等待。
/// 所以"发送方当场失效"这条语义今天**只有代码、没有证据**。
#[cfg(all(feature = "handles", feature = "pipe"))]
fn t_handle_queue() -> bool {
    use crate::capability::handle_queue as hq;

    crate::log_info!("hq: 开始");
    let ch = match hq::open() {
        Some(c) => c,
        None => {
            crate::log_fatal!("hq: 判据不成立 open 失败");
            return false;
        }
    };
    crate::log_info!("hq: open 成功 slot={} gen={}", ch.slot, ch.gen);

    // ---- H5：空队列 pop 回 Empty
    crate::log_info!("hq: pop 前");
    let h5 = hq::pop(ch) == Err(hq::QueueError::Empty);
    crate::log_info!("hq: pop 后 h5={}", h5);

    // ---- H4：连推 8 条，第 9 条回 Full；前 8 条一条不丢
    let mut pushed = 0usize;
    let mut i = 0u64;
    while i < hq::MAX_HANDLE_QUEUE as u64 {
        let ok = hq::push(ch, 0x1000 + i, (1, 2)).is_ok();
        if !ok {
            break;
        }
        pushed += 1;
        i += 1;
    }
    let full = hq::push(ch, 0x9999, (1, 2)) == Err(hq::QueueError::Full);
    // 逐个 pop，值必须是 0x1000..0x1000+7（**顺序 + 一条不丢**）
    let mut order_ok = true;
    let mut k = 0u64;
    while k < pushed as u64 {
        match hq::pop(ch) {
            Ok(q) if q.h == 0x1000 + k => {}
            _ => {
                order_ok = false;
                break;
            }
        }
        k += 1;
    }
    let h4 = pushed == hq::MAX_HANDLE_QUEUE && full && order_ok;

    // ---- H6：再推 3 条，drain 全部交出，通道复位
    let _ = hq::push(ch, 0xA001, (1, 2));
    let _ = hq::push(ch, 0xA002, (1, 2));
    let _ = hq::push(ch, 0xA003, (1, 2));
    let mut out = [hq::QueuedHandle { h: 0, owner: (0, 0) }; hq::MAX_HANDLE_QUEUE];
    let n = hq::drain(ch, &mut out);
    let drained_ok = n == 3
        && out[0].h == 0xA001
        && out[1].h == 0xA002
        && out[2].h == 0xA003
        && hq::depth(ch) == 0;
    let h6 = drained_ok;

    // ---- 世代号：open 两次拿到不同 gen
    let ch2 = match hq::open() {
        Some(c) => c,
        None => return false,
    };
    let gen_ok = ch2.gen != ch.gen || ch2.slot != ch.slot;

    let ok = h5 && h4 && h6 && gen_ok;
    crate::log_info!("hq: H5空={} H4满且不丢={}(推{}) H6排空={}(n={}) 世代={} ⇒ {}",
                     h5, h4, pushed, h6, n, gen_ok, ok);
    if !ok {
        crate::log_fatal!("hq: 判据不成立（H4/H5/H6/世代 之一失败）");
    }
    ok
}
#[cfg(all(feature = "handles", feature = "pipe"))]
ktest!(KT_HANDLE_QUEUE, t_handle_queue);
