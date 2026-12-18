//! ADR-137：32 号 `SYS_CLOCK_UPTIME` 的判据——用户态读 uptime。
//!
//! 只测**约定面**（不测标定本身，`ktests/time.rs` 的 `t_clock_calibrated_by_pit`
//! 已把频率与宿主机对过表）：
//! 1. **单调不减**：连读两次，第二次 ≥ 第一次（TSC 只前进；相等也算过，
//!    两次 syscall 间隔可能小于 1 µs）；
//! 2. **与既有量具对账**：读数必须 ≥ 本用例自证消耗的 ticks 换算出的微秒数
//!    ——`apic::wait_ticks` 等 2 个 tick 再读，uptime 必须 ≥ 2×tick_period
//!    换算的微秒（两条独立路径：32 号走 `BOOT_TSC` 锚 + `micros`，
//!    ticks 走 APIC 计数器；共同源只有标定参数）；
//! 3. **理性区间**：读数必须 ≤ 整个用例运行期的物理上限——用 TSC 直接量
//!    本用例从起跑到读数的 cycles，换算后 uptime 不可能超过它
//!    （锚点在 kmain 早期 ⇒ uptime ≤ 任意一点到锚的时长 ≤ "任意两点的时长上界"）；
//! 4. **重锚计数为 0**：有人重锚就把 uptime 拉回 0，那是骗人。
//!
//! 不测的：微秒级精度（TSC 频率本身有 ±几个 % 的标定误差，判据用的是
//! 数量级区间而不是精确值——与 `t_clock_calibrated_by_pit` 的 9..11 ms 同一口径）。

use crate::arch::x86_64::trap::TrapFrame;
use crate::ktest;
use crate::user::{self, syscall_dispatch};
use crate::{clock, sched};

fn frame0() -> TrapFrame {
    TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    }
}

fn read_uptime() -> i64 {
    let mut f = frame0();
    f.rax = user::SYS_CLOCK_UPTIME;
    syscall_dispatch(&mut f);
    f.rax as i64
}

fn t_clock_uptime() -> bool {
    crate::log_info!("uptime: 起（32 号的判据）");
    if sched::current_identity().is_none() {
        sched::init_boot_task();
    }

    // ---- ⓪ **先分档**：PIT 标定没跑的档（如 a2-exec-bad，实测 a=-1）里，
    //     32 号回 `-1` 是**正确行为**（clock.rs 的纪律：没标定不编数字）——
    //     这时只验"-1 的形状 + 重锚为 0"，换算格全部跳过（没有标定就没有换算）。
    //     有标定的档走完整四格。
    if clock::hz().is_none() {
        let a = read_uptime();
        let b = read_uptime();
        let ok = a == -1 && b == -1 && clock::reanchors() == 0;
        crate::log_info!(
            "uptime: 判据={} 无标定档 a={} b=-1 形状={} 无重锚={}",
            ok, a, a == -1 && b == -1, clock::reanchors() == 0
        );
        return ok;
    }

    // ---- ① 单调不减：连读两次。
    let a = read_uptime();
    let b = read_uptime();
    let monotonic_ok = a >= 0 && b >= a;

    // ---- ② 与 ticks 对账：等 3 个 tick，uptime 增量必须 ≥ 1 个 tick 周期的微秒。
    //     等待需要定时器在跑；`.ktests` 次序由链接器决定，本用例自足于时钟状态
    //     （与 `t_wait_timeout` 同一条纪律：先探，停了才开，用完还原）。
    let was_running = crate::arch::x86_64::apic::timer_running();
    if !was_running {
        crate::arch::x86_64::apic::timer_start().ok();
    }
    // 测试入口的 IF 是关的，LAPIC IRR 上最多挂一发 tick（硬件只保留一个 pending）。
    // 先排空一次；但排空与 t0 之间仍可能再 latch 一发，所以按 3 发观测：
    // 第一发即使立即兑现（0 耗时），第 2、3 发之间也必然跨过一个完整 tick 周期。
    //
    // 修复⑦（2026-12-18）：上面这条只在「tick 按 10 ms 均匀到」时成立。重载宿主上
    // KVM 会把漏掉的 PIT tick 成簇补发（reinject）——50112456064 一颗宿主上 13 行
    // 同一形状红：3 发 tick 只用 0.07~9.8 ms 就到齐（`3tick 增量=67..9834us`，
    // 窗口 < 1 个周期）。成簇窗口的增量本来就可能 < 1 个周期：是取样撞上补发簇，
    // 不是 32 号算错。判据与区间不松：**成簇窗口不作数**（窗口 cycles < 1 个 tick
    // 周期 ⇒ 排空重采），至多 6 次；采到非成簇窗口（跨了 ≥1 周期）仍对不上就照旧
    // 判红。恒 42 的变异（增量=0）永远采不到对少 ⇒ 仍红。
    let tp_cycles = clock::current().map_or(0, |c| c.tick_period_cycles);
    let mut ticks_ok = false;
    let mut tries = 0u32;
    let mut last_inc: i64 = 0;
    let mut last_lo_us: Option<u64> = None;
    let mut last_hi_us: Option<u64> = None;
    let mut last_cycles: u64 = 0;
    let mut last_rounds: u64 = 0;
    while tries < 6 {
        tries += 1;
        // 修复⑱（2026-12-18，run 50253542817）：KVM 在长日志/关中断段后会把积压的 PIT
        // tick 连续重放；只采 6 组样本时整段都可能落在重放簇里（run-031/032/109：3 发
        // 只用 68~114 µs，6 次重采全撞上）。先等到连续 tp_cycles/2（半个 tick 周期）
        // 没有新 tick，把积压排空；正常节拍下相邻 tick 间隔 ≈ 1 周期，必然会出现这段
        // 静默。然后再采 3 发 tick 的窗口；若仍落在簇内（窗口 < 1 周期）照旧重试。
        let _ = crate::arch::x86_64::apic::with_interrupts(|| {
            let start = crate::tsc::now();
            let mut last_n = crate::arch::x86_64::apic::ticks();
            let mut last_t = start;
            while crate::tsc::now().wrapping_sub(start) < clock::window_cycles(4) {
                crate::tsc::spin(20_000);
                let now = crate::tsc::now();
                let cur = crate::arch::x86_64::apic::ticks();
                if cur != last_n {
                    last_n = cur;
                    last_t = now;
                } else if now.wrapping_sub(last_t) >= tp_cycles / 2 {
                    break;
                }
            }
        });
        let t0 = read_uptime();
        let w = crate::arch::x86_64::apic::wait_ticks(
            crate::arch::x86_64::apic::ticks(),
            3,
            clock::window_cycles(2),
        );
        let t1 = read_uptime();
        // **对账口径**：观测到 3 发 tick，最多一发是入口前已挂起的（立即兑现），
        // 其余两发是真实新到的边界 ⇒ 第一发到第三发必然跨过至少 1 个完整周期。
        // 初版按 2 发 + 下界 2 个周期不成立（中途开始只跨 [1,2] 周期，§399 同族）；
        // 按 2 发取下界 1 周期又会被入口迟到的一发击穿（实测增量 540~8033 µs < 10 ms）。
        // 3 发把这两种边界一并覆盖：
        //   下界 = 1 个 tick 周期；
        //   上界 = 窗口 cycles + 2 个 tick 周期（窗口 + 最多两段新边界；若第一发是
        //          pending，则第三发最多落在 t0 + 2T 处）。`t1` 在 wait_ticks 返回后
        //          才读，再留 +1 µs 吸收读表指令的余量。
        let (lo_us, hi_us) = clock::current().map_or((None, None), |c| {
            (
                clock::micros(c.tick_period_cycles),
                clock::micros(
                    w.cycles
                        .saturating_add(c.tick_period_cycles)
                        .saturating_add(c.tick_period_cycles),
                ),
            )
        });
        last_cycles = w.cycles;
        last_rounds = w.rounds;
        last_lo_us = lo_us;
        last_hi_us = hi_us;
        let inc = if t1 >= t0 { t1 - t0 } else { -1 };
        last_inc = inc;
        if let (Some(lo), Some(hi)) = (lo_us, hi_us) {
            if t1 >= t0 && inc >= lo as i64 && inc <= hi as i64 + 1 {
                ticks_ok = true;
                break;
            }
        }
        // 非成簇窗口仍对不上 ⇒ 照旧判红，不重采。
        if w.cycles >= tp_cycles {
            break;
        }
    }
    if !was_running {
        crate::arch::x86_64::apic::timer_stop().ok();
    }
    crate::log_info!(
        "uptime: 3tick 等待={} 增量={}us 区间=[{}..{}]us (窗口={} cycles 轮数={})",
        was_running, last_inc,
        last_lo_us.unwrap_or(0), last_hi_us.unwrap_or(0), last_cycles, last_rounds
    );

    // ---- ③ 理性上界：本用例起跑时刻用 TSC 直接量，uptime(现在) − uptime(那时)
    //     不可能超过"两次 TSC 读数的差"换算出的微秒（同一把尺子的两种走法，
    //     走 syscall 的那条绕了 trap+分派，只会更慢不会更快）。
    // **§482 修：TSC 的取样区间必须覆盖两次 uptime 读数的全程。**
    //
    // 原来的写法是 `c0 → u0 → c1 → u1`，`span = c1 - c0` 只量了两次 uptime 调用
    // **之间**的空隙，而 `u1 - u0` 包含的是**两次调用本身的耗时**（每次约 22 µs 的
    // syscall 路径）。于是判据 `u1 - u0 <= span` 在结构上就不可能成立——
    // 除非 `read_uptime` 是零开销的。
    //
    // 实测（§482 整链，`A2越界argv被校验拒` 那一行）：`a=3824170 b=3824238` ⇒ 68 cycles
    // ≈ 0.02 µs，而 `u0=3861321 u1=3861366` ⇒ 45 µs。**45 >> 0.02**，必红。
    // 它偶尔绿，是因为两次调用落在同一个 tick 内、`u1 - u0 == 0`。
    //
    // 正确的区间：`c_lo` 在**第一次读之前**、`c_hi` 在**第二次读之后**，
    // 于是 `u1 - u0` 必然落在 `[c_lo, c_hi]` 之内——那才是这条判据想证的
    // 「uptime 不会比 TSC 走得快」。
    let c_lo = crate::tsc::now();
    let u0 = read_uptime();
    let c1 = crate::tsc::now();
    let u1 = read_uptime();
    let c_hi = crate::tsc::now();
    let span_us = clock::micros(c_hi.wrapping_sub(c_lo)).unwrap_or(0);
    // `+1` 是微秒换算的取整余量（两次 `micros` 各可能丢不到 1 µs）。
    let bound_ok = u1 >= u0 && (u1 - u0) <= span_us as i64 + 1;
    let _ = c1; // 中间那次读数留着：它是「两次调用之间确实有空隙」的证人，不参与判据

    // ---- ④ 重锚计数为 0。
    let reanchor_ok = clock::reanchors() == 0;

    let ok = monotonic_ok && ticks_ok && bound_ok && reanchor_ok;
    crate::log_info!(
        "uptime: 判据={} 单调={} 对ticks={} 上界={} 无重锚={} (a={} b={} u0={} u1={})",
        ok, monotonic_ok, ticks_ok, bound_ok, reanchor_ok, a, b, u0, u1
    );
    ok
}

ktest!(KT_CLOCK_UPTIME, t_clock_uptime);

fn t_hypervisor_detect() -> bool {
    let features = crate::arch::x86_64::cpuid::detect();
    let raw_ok = if features.hypervisor {
        let hv = core::arch::x86_64::__cpuid(0x4000_0000);
        let mut signature = [0u8; 12];
        signature[0..4].copy_from_slice(&hv.ebx.to_le_bytes());
        signature[4..8].copy_from_slice(&hv.ecx.to_le_bytes());
        signature[8..12].copy_from_slice(&hv.edx.to_le_bytes());
        signature == features.hypervisor_signature
    } else {
        features.hypervisor_signature == [0u8; 12]
    };
    let raw_clock = if features.kvm { core::arch::x86_64::__cpuid(0x4000_0001).eax } else { 0 };
    let decoded = crate::arch::x86_64::cpuid::classify_kvm_clock(raw_clock);
    let class_ok = features.kvm == crate::arch::x86_64::cpuid::is_kvm_signature(&features.hypervisor_signature)
        && features.kvm_clock_legacy == decoded.legacy
        && features.kvm_clock2 == decoded.clocksource2
        && features.kvm_stable_bit == decoded.stable_bit
        && features.kvm_clock == (features.kvm && (decoded.legacy || decoded.clocksource2));
    use crate::arch::x86_64::cpuid::KvmClockFeatures;
    let synthetic_ok = [
        (0, KvmClockFeatures::default()),
        (1 << 1, KvmClockFeatures::default()),
        (1 << 0, KvmClockFeatures { legacy: true, ..Default::default() }),
        (1 << 3, KvmClockFeatures { clocksource2: true, ..Default::default() }),
        (1 << 24, KvmClockFeatures { stable_bit: true, ..Default::default() }),
    ].into_iter().all(|(raw, expected)| crate::arch::x86_64::cpuid::classify_kvm_clock(raw) == expected);
    let mut known = *b"KVMKVMKVM\0\0\0";
    let known_ok = crate::arch::x86_64::cpuid::is_kvm_signature(&known);
    known[0] ^= 1;
    let known_ok = known_ok && !crate::arch::x86_64::cpuid::is_kvm_signature(&known);
    let ok = raw_ok && class_ok && synthetic_ok && known_ok;
    crate::log_info!(
        "hypervisor: present={} kvm={} clock={} legacy={} new={} stable={} raw={} class={} synthetic={} known={} ⇒ {}",
        features.hypervisor, features.kvm, features.kvm_clock, features.kvm_clock_legacy,
        features.kvm_clock2, features.kvm_stable_bit, raw_ok, class_ok, synthetic_ok, known_ok, ok
    );
    ok
}

ktest!(KT_HYPERVISOR_DETECT, t_hypervisor_detect);
