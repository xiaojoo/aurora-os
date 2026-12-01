use crate::arch::x86_64::pvclock::{self, PvclockPage};
use crate::ktest;
use host_pvclock::{
    clocksource_baseline_ns, select_clocksource, uptime_us_since_baseline, ClockSource,
    ClocksourceEvidence, PvclockError,
};

static PAGE: PvclockPage = PvclockPage::new();

fn seed() {
    for index in 0..8 {
        PAGE.set_word(index, 0);
    }
    PAGE.set_word(0, 2);
    PAGE.set_word(2, 1_000);
    PAGE.set_word(4, 5_000);
    PAGE.set_word(6, 1_000_000_000);
    PAGE.set_word(7, (host_pvclock::TSC_STABLE as u32) << 8);
}

fn qualified_evidence() -> ClocksourceEvidence {
    ClocksourceEvidence {
        kvm: true,
        clocksource2: true,
        stable_capability: true,
        all_cpus_registered: true,
        all_cpus_read: true,
        no_errors: true,
        cross_cpu_consistent: true,
        calibrated: true,
        current_cpu_stable: true,
        baseline_nonnegative: true,
    }
}

fn t_pvclock_synthetic() -> bool {
    seed();
    let aligned = core::mem::align_of::<PvclockPage>() == 4096;
    let stable = match pvclock::read_stable(&PAGE, 1_500, 0) {
        Ok(reading) => reading.system_ns == 5_116 && reading.flags == host_pvclock::TSC_STABLE,
        Err(_) => false,
    };
    PAGE.set_word(0, 3);
    let odd_rejected = matches!(pvclock::read_stable(&PAGE, 1_500, 0), Err(PvclockError::RetryExhausted));
    PAGE.set_word(0, 2);
    PAGE.set_word(7, 64);
    let shift_rejected = matches!(pvclock::read_stable(&PAGE, 1_500, 0), Err(PvclockError::InvalidShift));
    let source_selected = select_clocksource(qualified_evidence()) == ClockSource::KvmPvclock;
    let mut missing_evidence_rejected = true;
    for index in 0..10 {
        let mut evidence = qualified_evidence();
        match index {
            0 => evidence.kvm = false,
            1 => evidence.clocksource2 = false,
            2 => evidence.stable_capability = false,
            3 => evidence.all_cpus_registered = false,
            4 => evidence.all_cpus_read = false,
            5 => evidence.no_errors = false,
            6 => evidence.cross_cpu_consistent = false,
            7 => evidence.calibrated = false,
            8 => evidence.current_cpu_stable = false,
            _ => evidence.baseline_nonnegative = false,
        }
        missing_evidence_rejected &= select_clocksource(evidence) == ClockSource::PitTsc;
    }
    let continuity = clocksource_baseline_ns(5_000_000, 2_000) == Some(3_000_000)
        && uptime_us_since_baseline(3_004_000, 3_000_000) == Some(4)
        && clocksource_baseline_ns(1_000, 2).is_none()
        && uptime_us_since_baseline(2_999_999, 3_000_000).is_none();
    let ok = aligned && stable && odd_rejected && shift_rejected
        && source_selected && missing_evidence_rejected && continuity;
    crate::log_info!(
        "pvclock-synthetic: 对齐={} 稳定读={} 奇版本拒={} 坏shift拒={} 源选择={} 缺证据拒={} 连续={} ⇒ {}",
        aligned, stable, odd_rejected, shift_rejected, source_selected,
        missing_evidence_rejected, continuity, ok
    );
    ok
}

ktest!(KT_PVCLOCK_SYNTHETIC, t_pvclock_synthetic);
