//! KVM pvclock 合成原子页解析与时钟源选择纯逻辑层（内部 `no_std` 共享 crate）。
//!
//! //! 不对外发布，公开项按共享实现直接暴露；因此关闭 `missing_docs`（其余 lint 不变）。
#![no_std]
#![allow(missing_docs)]

pub const PAGE_BYTES: usize = 32;
pub const TSC_STABLE: u8 = 1 << 0;
pub const GUEST_STOPPED: u8 = 1 << 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub system_ns: u64,
    pub tsc_timestamp: u64,
    pub multiplier: u32,
    pub shift: i8,
    pub flags: u8,
    pub version: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PvclockError {
    RetryExhausted,
    InvalidMultiplier,
    InvalidShift,
    Overflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockSource {
    PitTsc,
    KvmPvclock,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClocksourceEvidence {
    pub kvm: bool,
    pub clocksource2: bool,
    pub stable_capability: bool,
    pub all_cpus_registered: bool,
    pub all_cpus_read: bool,
    pub no_errors: bool,
    pub cross_cpu_consistent: bool,
    pub calibrated: bool,
    pub current_cpu_stable: bool,
    pub baseline_nonnegative: bool,
}

impl ClocksourceEvidence {
    pub fn qualifies(&self) -> bool {
        self.kvm
            && self.clocksource2
            && self.stable_capability
            && self.all_cpus_registered
            && self.all_cpus_read
            && self.no_errors
            && self.cross_cpu_consistent
            && self.calibrated
            && self.current_cpu_stable
            && self.baseline_nonnegative
    }
}

pub fn select_clocksource(evidence: ClocksourceEvidence) -> ClockSource {
    if evidence.qualifies() {
        ClockSource::KvmPvclock
    } else {
        ClockSource::PitTsc
    }
}

pub fn clocksource_baseline_ns(system_ns: u64, uptime_us: u64) -> Option<u64> {
    system_ns.checked_sub(uptime_us.checked_mul(1_000)?)
}

pub fn uptime_us_since_baseline(system_ns: u64, baseline_ns: u64) -> Option<u64> {
    system_ns.checked_sub(baseline_ns).map(|ns| ns / 1_000)
}

fn read_u64_with(mut read: impl FnMut(usize) -> u32, offset: usize) -> u64 {
    u64::from(read(offset)) | (u64::from(read(offset + 4)) << 32)
}

fn convert(tsc_timestamp: u64, system_time: u64, multiplier: u32, shift: i8, now_tsc: u64) -> Result<u64, PvclockError> {
    if multiplier == 0 {
        return Err(PvclockError::InvalidMultiplier);
    }
    if !(-63..=63).contains(&shift) {
        return Err(PvclockError::InvalidShift);
    }
    let delta = now_tsc.wrapping_sub(tsc_timestamp);
    let shifted = if shift >= 0 {
        u128::from(delta) << shift
    } else {
        u128::from(delta) >> (-i16::from(shift))
    };
    let scaled = shifted.checked_mul(u128::from(multiplier)).ok_or(PvclockError::Overflow)?;
    let value = u128::from(system_time) + (scaled >> 32);
    u64::try_from(value).map_err(|_| PvclockError::Overflow)
}

pub fn read_stable_with(
    mut read: impl FnMut(usize) -> u32,
    now_tsc: u64,
    max_retries: u32,
) -> Result<Reading, PvclockError> {
    let mut attempt = 0u32;
    loop {
        let version1 = read(0);
        if version1 & 1 == 0 {
            let tsc_timestamp = read_u64_with(&mut read, 8);
            let system_time = read_u64_with(&mut read, 16);
            let multiplier = read(24);
            let shift_flags = read(28);
            let version2 = read(0);
            if version1 == version2 && version2 & 1 == 0 {
                let shift = shift_flags as u8 as i8;
                let flags = (shift_flags >> 8) as u8;
                let system_ns = convert(tsc_timestamp, system_time, multiplier, shift, now_tsc)?;
                return Ok(Reading { system_ns, tsc_timestamp, multiplier, shift, flags, version: version2 });
            }
        }
        if attempt >= max_retries {
            return Err(PvclockError::RetryExhausted);
        }
        attempt += 1;
    }
}

pub fn read_stable(bytes: &[u8; PAGE_BYTES], now_tsc: u64, max_retries: u32) -> Result<Reading, PvclockError> {
    read_stable_with(
        |offset| {
            let start = offset.min(PAGE_BYTES - 4);
            u32::from_le_bytes([bytes[start], bytes[start + 1], bytes[start + 2], bytes[start + 3]])
        },
        now_tsc,
        max_retries,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn must<T, E: core::fmt::Debug>(result: Result<T, E>) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("unexpected error: {error:?}"),
        }
    }

    fn page() -> [u8; PAGE_BYTES] {
        let mut bytes = [0u8; PAGE_BYTES];
        bytes[0..4].copy_from_slice(&2u32.to_le_bytes());
        bytes[8..16].copy_from_slice(&1_000u64.to_le_bytes());
        bytes[16..24].copy_from_slice(&5_000u64.to_le_bytes());
        bytes[24..28].copy_from_slice(&1_000_000_000u32.to_le_bytes());
        bytes[28] = 0;
        bytes[29] = TSC_STABLE;
        bytes
    }

    #[test]
    fn realistic_multiplier_uses_fixed_point_scaling_and_flags() {
        let reading = must(read_stable(&page(), 1_500, 0));
        assert_eq!(reading.system_ns, 5_116);
        assert_eq!(reading.flags, TSC_STABLE);
    }

    #[test]
    fn positive_and_negative_shift() {
        let mut bytes = page();
        bytes[28] = 2;
        assert_eq!(must(read_stable(&bytes, 1_004, 0)).system_ns, 5_003);
        bytes[28] = (-2i8) as u8;
        assert_eq!(must(read_stable(&bytes, 1_004, 0)).system_ns, 5_000);
    }

    #[test]
    fn odd_version_retries() {
        let bytes = page();
        let mut versions = [1u32, 2].into_iter();
        let reading = must(read_stable_with(
            |offset| {
                if offset == 0 {
                    versions.next().unwrap_or(2)
                } else {
                    let start = offset.min(PAGE_BYTES - 4);
                    u32::from_le_bytes([bytes[start], bytes[start + 1], bytes[start + 2], bytes[start + 3]])
                }
            },
            1_500,
            1,
        ));
        assert_eq!(reading.version, 2);
    }

    #[test]
    fn changed_version_is_rejected() {
        let bytes = page();
        let mut versions = [2u32, 4].into_iter();
        let result = read_stable_with(
            |offset| {
                if offset == 0 {
                    versions.next().unwrap_or(4)
                } else {
                    let start = offset.min(PAGE_BYTES - 4);
                    u32::from_le_bytes([bytes[start], bytes[start + 1], bytes[start + 2], bytes[start + 3]])
                }
            },
            1_500,
            0,
        );
        assert_eq!(result, Err(PvclockError::RetryExhausted));
    }

    #[test]
    fn wrapping_tsc_delta_is_defined() {
        let mut bytes = page();
        bytes[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(must(read_stable(&bytes, 4, 0)).system_ns, 5_001);
    }

    #[test]
    fn wide_intermediate_avoids_64_bit_wrap_and_reports_overflow() {
        let mut bytes = page();
        bytes[8..16].copy_from_slice(&0u64.to_le_bytes());
        bytes[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
        bytes[24..28].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(read_stable(&bytes, 1u64 << 63, 0), Err(PvclockError::Overflow));
    }

    #[test]
    fn zero_multiplier_is_invalid() {
        let mut bytes = page();
        bytes[24..28].fill(0);
        assert_eq!(read_stable(&bytes, 1_500, 0), Err(PvclockError::InvalidMultiplier));
    }

    #[test]
    fn out_of_range_shift_is_invalid() {
        let mut bytes = page();
        bytes[28] = 64;
        assert_eq!(read_stable(&bytes, 1_500, 0), Err(PvclockError::InvalidShift));
        bytes[28] = (-64i8) as u8;
        assert_eq!(read_stable(&bytes, 1_500, 0), Err(PvclockError::InvalidShift));
    }

    #[test]
    fn wide_shift_multiplication_overflow_is_reported() {
        let mut bytes = page();
        bytes[8..16].copy_from_slice(&0u64.to_le_bytes());
        bytes[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        bytes[28] = 63;
        assert_eq!(read_stable(&bytes, u64::MAX, 0), Err(PvclockError::Overflow));
    }

    #[test]
    fn converted_time_is_monotonic_for_increasing_tsc() {
        let bytes = page();
        let first = must(read_stable(&bytes, 1_500, 0));
        let second = must(read_stable(&bytes, 1_600, 0));
        assert!(second.system_ns >= first.system_ns);
    }

    #[test]
    fn clocksource_selection_requires_complete_evidence() {
        let evidence = ClocksourceEvidence {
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
        };
        assert_eq!(select_clocksource(evidence), ClockSource::KvmPvclock);
    }

    #[test]
    fn missing_any_clocksource_evidence_falls_back_to_pit_tsc() {
        let base = ClocksourceEvidence {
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
        };
        for index in 0..10 {
            let mut evidence = base;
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
            assert_eq!(select_clocksource(evidence), ClockSource::PitTsc, "missing evidence {index}");
        }
    }

    #[test]
    fn clocksource_baseline_preserves_continuity_and_rejects_backwards_time() {
        assert_eq!(clocksource_baseline_ns(5_000_000, 2_000), Some(3_000_000));
        assert_eq!(uptime_us_since_baseline(3_004_000, 3_000_000), Some(4));
        assert_eq!(clocksource_baseline_ns(1_000, 2), None);
        assert_eq!(uptime_us_since_baseline(2_999_999, 3_000_000), None);
        assert_eq!(clocksource_baseline_ns(1, u64::MAX / 999), None);
    }
}
