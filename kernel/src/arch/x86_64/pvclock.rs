use core::sync::atomic::{AtomicU32, Ordering};
#[cfg(feature = "kvm-pvclock-probe")]
use core::sync::atomic::AtomicU64;

#[cfg(feature = "kvm-pvclock-probe")]
use host_pvclock::{
    clocksource_baseline_ns, select_clocksource, uptime_us_since_baseline, ClockSource,
    ClocksourceEvidence, TSC_STABLE,
};
use host_pvclock::{PvclockError, Reading};

#[repr(C, align(4096))]
pub struct PvclockPage {
    words: [AtomicU32; 8],
}

impl PvclockPage {
    pub const fn new() -> Self {
        Self { words: [const { AtomicU32::new(0) }; 8] }
    }

    pub fn set_word(&self, index: usize, value: u32) {
        self.words[index].store(value, Ordering::Relaxed);
    }

    fn read_word(&self, offset: usize) -> u32 {
        self.words[offset / 4].load(Ordering::Relaxed)
    }
}

pub fn read_stable(page: &PvclockPage, now_tsc: u64, max_retries: u32) -> Result<Reading, PvclockError> {
    host_pvclock::read_stable_with(|offset| page.read_word(offset), now_tsc, max_retries)
}

#[cfg(feature = "kvm-pvclock-probe")]
const PAGE_BYTES: u64 = 4096;
#[cfg(feature = "kvm-pvclock-probe")]
const MSR_KVM_SYSTEM_TIME: u32 = 0x12;
#[cfg(feature = "kvm-pvclock-probe")]
const MSR_KVM_SYSTEM_TIME_NEW: u32 = 0x4b56_4d01;
#[cfg(feature = "kvm-pvclock-probe")]
static PAGES: [PvclockPage; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { PvclockPage::new() }; crate::arch::x86_64::cpu::MAX_CPUS];
#[cfg(feature = "kvm-pvclock-probe")]
static PHYS: [AtomicU64; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { AtomicU64::new(0) }; crate::arch::x86_64::cpu::MAX_CPUS];
#[cfg(feature = "kvm-pvclock-probe")]
static REGISTERED: [core::sync::atomic::AtomicBool; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { core::sync::atomic::AtomicBool::new(false) }; crate::arch::x86_64::cpu::MAX_CPUS];
#[cfg(feature = "kvm-pvclock-probe")]
static ERRORS: [AtomicU32; crate::arch::x86_64::cpu::MAX_CPUS] =
    [const { AtomicU32::new(0) }; crate::arch::x86_64::cpu::MAX_CPUS];
#[cfg(feature = "kvm-pvclock-probe")]
static CLOCK_SELECTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[cfg(feature = "kvm-pvclock-probe")]
static CLOCK_BASE_NS: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "kvm-pvclock-probe")]
#[derive(Debug)]
pub enum KvmError {
    Unsupported,
    WrongCpu,
    InvalidPhys,
    MsrMismatch { msr: u32, phys: u64, seen: u64 },
    NotRegistered,
    NotStable,
    Uncalibrated,
    Backwards,
    Host(PvclockError),
}

#[cfg(feature = "kvm-pvclock-probe")]
impl KvmError {
    pub(crate) fn code(&self) -> u32 {
        match self {
            Self::Unsupported => 1,
            Self::WrongCpu => 2,
            Self::InvalidPhys => 3,
            Self::MsrMismatch { .. } => 4,
            Self::NotRegistered => 5,
            Self::NotStable => 7,
            Self::Uncalibrated => 8,
            Self::Backwards => 9,
            Self::Host(_) => 6,
        }
    }
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn validate_phys(phys: u64) -> bool {
    phys != 0 && phys & (PAGE_BYTES - 1) == 0 && phys <= u32::MAX as u64
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn page_addr(slot: usize) -> u64 {
    PAGES.get(slot).map_or(0, |page| page as *const PvclockPage as u64)
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn set_phys(slot: usize, phys: u64) -> Result<(), KvmError> {
    if slot >= PHYS.len() || !validate_phys(phys) {
        return Err(KvmError::InvalidPhys);
    }
    PHYS[slot].store(phys, Ordering::Release);
    Ok(())
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn register_cpu(slot: usize) -> Result<(), KvmError> {
    if slot >= PAGES.len() || crate::arch::x86_64::cpu::self_slot() != slot {
        return Err(KvmError::WrongCpu);
    }
    if REGISTERED[slot].load(Ordering::Acquire) {
        return Ok(());
    }
    let features = crate::arch::x86_64::cpuid::detect();
    if !features.kvm || (!features.kvm_clock_legacy && !features.kvm_clock2) {
        return Err(KvmError::Unsupported);
    }
    let phys = PHYS[slot].load(Ordering::Acquire);
    if !validate_phys(phys) {
        return Err(KvmError::InvalidPhys);
    }
    let msr = if features.kvm_clock2 { MSR_KVM_SYSTEM_TIME_NEW } else { MSR_KVM_SYSTEM_TIME };
    let seen = crate::arch::x86_64::cpu::wrmsr(msr, phys | 1);
    if seen & 1 == 0 || (seen & !1) & u32::MAX as u64 != phys {
        let _ = crate::arch::x86_64::cpu::wrmsr(msr, 0);
        return Err(KvmError::MsrMismatch { msr, phys, seen });
    }
    REGISTERED[slot].store(true, Ordering::Release);
    ERRORS[slot].store(0, Ordering::Release);
    Ok(())
}

#[cfg(feature = "kvm-pvclock-probe")]
fn read_cpu(slot: usize, now_tsc: u64) -> Result<Reading, KvmError> {
    if !REGISTERED.get(slot).is_some_and(|value| value.load(Ordering::Acquire)) {
        return Err(KvmError::NotRegistered);
    }
    read_stable(&PAGES[slot], now_tsc, 64).map_err(KvmError::Host)
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn probe_all(now_tsc: u64) -> (usize, usize) {
    let mut registered = 0usize;
    let mut read = 0usize;
    for slot in 0..crate::arch::x86_64::cpu::MAX_CPUS {
        if !crate::arch::x86_64::cpu::is_registered(slot) {
            continue;
        }
        if REGISTERED[slot].load(Ordering::Acquire) {
            registered += 1;
        }
        match read_cpu(slot, now_tsc) {
            Ok(value) => {
                read += 1;
                crate::log_info!(
                    "kvm-pvclock: cpu={} version={} system_ns={} multiplier={} shift={} flags={}",
                    slot, value.version, value.system_ns, value.multiplier, value.shift, value.flags
                );
            }
            Err(error) => {
                let code = error.code();
                crate::log_warn!("kvm-pvclock: cpu={} error={:?} code={}", slot, error, code);
                note_error(slot, error);
            }
        }
    }
    (registered, read)
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) struct Consistency {
    pub samples: usize,
    pub monotonic: bool,
    pub stable: bool,
    pub cross_cpu: bool,
    pub ok: bool,
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn probe_consistency(first_now: u64, second_now: u64) -> Consistency {
    let mut first = [None; crate::arch::x86_64::cpu::MAX_CPUS];
    let mut second = [None; crate::arch::x86_64::cpu::MAX_CPUS];
    let mut samples = 0usize;
    for slot in 0..crate::arch::x86_64::cpu::MAX_CPUS {
        if !crate::arch::x86_64::cpu::is_registered(slot) {
            continue;
        }
        match (read_cpu(slot, first_now), read_cpu(slot, second_now)) {
            (Ok(a), Ok(b)) => {
                first[slot] = Some(a);
                second[slot] = Some(b);
                samples += 2;
            }
            (a, b) => {
                for error in [a.err(), b.err()].into_iter().flatten() {
                    let code = error.code();
                    crate::log_warn!("kvm-pvclock: cpu={} 一致性读失败 error={:?} code={}", slot, error, code);
                    note_error(slot, error);
                }
            }
        }
    }
    let expected = crate::arch::x86_64::cpu::registered();
    let mut monotonic = samples == expected * 2;
    let mut stable = monotonic;
    let mut first_max = 0u64;
    let mut second_min = u64::MAX;
    for slot in 0..crate::arch::x86_64::cpu::MAX_CPUS {
        if let (Some(a), Some(b)) = (first[slot], second[slot]) {
            monotonic &= b.system_ns >= a.system_ns;
            stable &= a.flags & host_pvclock::TSC_STABLE != 0 && b.flags & host_pvclock::TSC_STABLE != 0;
            first_max = first_max.max(a.system_ns);
            second_min = second_min.min(b.system_ns);
        }
    }
    let cross_cpu = stable && first_max <= second_min;
    let ok = monotonic && stable && cross_cpu;
    Consistency { samples, monotonic, stable, cross_cpu, ok }
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn error_code(slot: usize) -> u32 {
    ERRORS.get(slot).map_or(u32::MAX, |value| value.load(Ordering::Acquire))
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn note_error(slot: usize, error: KvmError) {
    let code = error.code();
    if let Some(cell) = ERRORS.get(slot) {
        cell.store(code, Ordering::Release);
    }
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn selected() -> bool {
    CLOCK_SELECTED.load(Ordering::Acquire)
}

#[cfg(feature = "kvm-pvclock-probe")]
fn uptime_with(now_tsc: u64) -> Option<u64> {
    let slot = crate::arch::x86_64::cpu::self_slot();
    let reading = read_cpu(slot, now_tsc).ok()?;
    if reading.flags & TSC_STABLE == 0 {
        return None;
    }
    uptime_us_since_baseline(reading.system_ns, CLOCK_BASE_NS.load(Ordering::Acquire))
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn uptime_or_fallback(now_tsc: u64) -> Option<Option<u64>> {
    if !selected() {
        return None;
    }
    Some(uptime_with(now_tsc))
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn try_switch_clocksource(
    now_tsc: u64,
    before_us: u64,
    online: usize,
    registered: usize,
    read: usize,
    errors: usize,
    cross_cpu_consistent: bool,
) -> Result<(), KvmError> {
    let slot = crate::arch::x86_64::cpu::self_slot();
    let first = read_cpu(slot, now_tsc)?;
    let features = crate::arch::x86_64::cpuid::detect();
    crate::log_info!(
        "clocksource: cpuid kvm={} new={} stable={}",
        features.kvm, features.kvm_clock2, features.kvm_stable_bit
    );
    let Some(baseline_ns) = clocksource_baseline_ns(first.system_ns, before_us) else {
        return Err(KvmError::Backwards);
    };
    let evidence = ClocksourceEvidence {
        kvm: features.kvm,
        clocksource2: features.kvm_clock2,
        stable_capability: features.kvm_stable_bit,
        all_cpus_registered: online != 0 && registered == online,
        all_cpus_read: online != 0 && read == online,
        no_errors: errors == 0,
        cross_cpu_consistent,
        calibrated: true,
        current_cpu_stable: first.flags & TSC_STABLE != 0,
        baseline_nonnegative: true,
    };
    if select_clocksource(evidence) != ClockSource::KvmPvclock {
        return Err(if evidence.current_cpu_stable {
            KvmError::Unsupported
        } else {
            KvmError::NotStable
        });
    }
    CLOCK_BASE_NS.store(baseline_ns, Ordering::Release);
    CLOCK_SELECTED.store(true, Ordering::Release);
    Ok(())
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn verify_after_switch(before_us: u64, after_us: Option<u64>) -> Result<(), KvmError> {
    match after_us {
        Some(after_us) if after_us >= before_us => {
            crate::log_info!(
                "clocksource: 源=kvm-pvclock 基线ns={} 前={}us 后={}us 连续=true ⇒ true",
                CLOCK_BASE_NS.load(Ordering::Acquire), before_us, after_us
            );
            Ok(())
        }
        Some(_) => {
            disable();
            Err(KvmError::Backwards)
        }
        None => {
            disable();
            Err(KvmError::NotStable)
        }
    }
}

#[cfg(feature = "kvm-pvclock-probe")]
pub(crate) fn disable() {
    CLOCK_SELECTED.store(false, Ordering::Release);
    CLOCK_BASE_NS.store(0, Ordering::Release);
}
