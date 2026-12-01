use crate::tsc;

const STATUS_A: u8 = 0x0a;
const STATUS_B: u8 = 0x0b;
const UIP: u8 = 1 << 7;
const BCD: u8 = 1 << 2;
const HOUR_24: u8 = 1 << 1;
const SET: u8 = 1 << 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtcError {
    Synthetic,
    ClockUnavailable,
    UpdateTimeout,
    Unstable,
    Setting,
    InvalidBcd,
    InvalidTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtcTime {
    pub second: u8,
    pub minute: u8,
    pub hour: u8,
    pub day: u8,
    pub month: u8,
    pub year: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtcSnapshot {
    pub wall_time: RtcTime,
    pub binary: bool,
    pub hour24: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtcProbe {
    pub snapshot: RtcSnapshot,
    pub advanced: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RawTime {
    second: u8,
    minute: u8,
    hour: u8,
    day: u8,
    month: u8,
    year: u8,
    status_b: u8,
}

fn wait_uip_with(
    mut status_a: impl FnMut() -> u8,
    mut now: impl FnMut() -> u64,
    max_cycles: u64,
) -> Result<(), RtcError> {
    let started = now();
    loop {
        if status_a() & UIP == 0 {
            return Ok(());
        }
        if now().wrapping_sub(started) >= max_cycles {
            return Err(RtcError::UpdateTimeout);
        }
        core::hint::spin_loop();
    }
}

fn read_raw(read_register: &mut impl FnMut(u8) -> u8) -> RawTime {
    RawTime {
        second: read_register(0),
        minute: read_register(2),
        hour: read_register(4),
        day: read_register(7),
        month: read_register(8),
        year: read_register(9),
        status_b: read_register(STATUS_B),
    }
}

fn decode_bcd(value: u8) -> Result<u8, RtcError> {
    let high = value >> 4;
    let low = value & 0x0f;
    if high > 9 || low > 9 {
        return Err(RtcError::InvalidBcd);
    }
    Ok(high * 10 + low)
}

fn decode_field(value: u8, binary: bool) -> Result<u8, RtcError> {
    if binary { Ok(value) } else { decode_bcd(value) }
}

fn days_in_month(month: u8, year: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

fn calibrated_hz(value: Option<u64>) -> Result<u64, RtcError> {
    value.ok_or(RtcError::ClockUnavailable)
}

fn seconds_advanced(first: u8, second: u8) -> bool {
    first != second
}

fn decode_time(raw: RawTime) -> Result<RtcSnapshot, RtcError> {
    if raw.status_b & SET != 0 {
        return Err(RtcError::Setting);
    }
    let binary = raw.status_b & BCD != 0;
    let hour24 = raw.status_b & HOUR_24 != 0;
    let second = decode_field(raw.second, binary)?;
    let minute = decode_field(raw.minute, binary)?;
    let mut hour = decode_field(raw.hour & 0x7f, binary)?;
    let day = decode_field(raw.day, binary)?;
    let month = decode_field(raw.month, binary)?;
    let year = decode_field(raw.year, binary)?;
    if !hour24 {
        let pm = raw.hour & 0x80 != 0;
        if hour == 0 || hour > 12 {
            return Err(RtcError::InvalidTime);
        }
        hour = (hour % 12) + if pm { 12 } else { 0 };
    }
    if second > 59 || minute > 59 || hour > 23 || month == 0 || month > 12
        || day == 0 || day > days_in_month(month, year)
    {
        return Err(RtcError::InvalidTime);
    }
    Ok(RtcSnapshot {
        wall_time: RtcTime { second, minute, hour, day, month, year },
        binary,
        hour24,
    })
}

pub fn read_snapshot_with(
    max_cycles: u64,
    mut read_register: impl FnMut(u8) -> u8,
) -> Result<RtcSnapshot, RtcError> {
    for _ in 0..8 {
        wait_uip_with(
            || read_register(STATUS_A),
            tsc::now,
            max_cycles,
        )?;
        let first = read_raw(&mut read_register);
        let second = read_raw(&mut read_register);
        if first == second {
            return decode_time(first);
        }
    }
    Err(RtcError::Unstable)
}

pub fn synthetic_ok() -> bool {
    let bcd = RawTime {
        second: 0x58,
        minute: 0x59,
        hour: 0x23,
        day: 0x31,
        month: 0x12,
        year: 0x26,
        status_b: HOUR_24,
    };
    let binary = RawTime {
        second: 58,
        minute: 59,
        hour: 23,
        day: 31,
        month: 12,
        year: 26,
        status_b: BCD | HOUR_24,
    };
    let twelve_pm = RawTime { hour: 0x80 | 0x12, status_b: 0, ..bcd };
    let valid = decode_time(bcd).is_ok()
        && decode_time(binary).is_ok()
        && decode_time(twelve_pm).is_ok_and(|value| value.wall_time.hour == 12);
    let invalid_bcd = decode_time(RawTime { second: 0x6a, ..bcd }).is_err();
    let invalid_date = decode_time(RawTime { day: 0x31, month: 0x02, ..bcd }).is_err();
    let mut tick = 0u64;
    let timeout = wait_uip_with(|| UIP, || { tick += 1; tick }, 10).is_err();
    let clock_checked = calibrated_hz(None).is_err() && calibrated_hz(Some(1)).is_ok();
    let jump_checked = seconds_advanced(59, 0) && !seconds_advanced(7, 7);
    valid && invalid_bcd && invalid_date && timeout && clock_checked && jump_checked
}

pub fn probe_with(hz: Option<u64>, mut read_register: impl FnMut(u8) -> u8) -> Result<RtcProbe, RtcError> {
    if !synthetic_ok() {
        return Err(RtcError::Synthetic);
    }
    let hz = calibrated_hz(hz)?;
    let max_cycles = hz / 2;
    let first = read_snapshot_with(max_cycles, &mut read_register)?;
    let started = tsc::now();
    let mut second = first;
    let mut advanced = false;
    while tsc::now().wrapping_sub(started) < hz * 2 {
        if let Ok(value) = read_snapshot_with(max_cycles, &mut read_register) {
            second = value;
            if seconds_advanced(first.wall_time.second, second.wall_time.second) {
                advanced = true;
                break;
            }
        }
        core::hint::spin_loop();
    }
    Ok(RtcProbe {
        snapshot: first,
        advanced,
    })
}

/// FADT 的 Century 寄存器是一个 CMOS 索引：ACPI 写的是「0 或 50..FF」，其中的 50 是**十进制**，
/// 即索引 0x32（传统世纪字节）；0 表示平台没有该寄存器。按 `0x50` 比会把 QEMU 的 0x32 判成缺席。
pub fn century_index(value: u8) -> Option<u8> {
    (value >= 50).then_some(value)
}

/// Century 寄存器本身按 Status B 的 DM 位解 BCD/二进制；非法 BCD 记 None ⇒ 回落到窗口规则。
pub fn decode_century(raw: u8, binary: bool) -> Option<u8> {
    decode_field(raw, binary).ok()
}

/// 两位年份的世纪归属是**约定**而不是硬件事实：Century 寄存器给出且在 19..=21 内就用它，
/// 否则用 70 年窗口（`year < 70 ⇒ 20xx`，其余 `⇒ 19xx`）——与 Linux `rtc-cmos` 的
/// `tm_year < 70 ⇒ +100`（1900 基）等价。窗口边界两侧都必须有判据，不能只测当年。
pub fn full_year(year: u8, century: Option<u8>) -> u16 {
    match century {
        Some(century) if (19..=21).contains(&century) => century as u16 * 100 + year as u16,
        _ => if year < 70 { 2000 + year as u16 } else { 1900 + year as u16 },
    }
}

pub fn is_leap(year: u16) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_civil_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// 民用历 → Unix epoch 秒（Howard Hinnant 的 days_from_civil，无需月份查找表）。
pub fn epoch_seconds(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Option<u64> {
    if month == 0 || month > 12 || day == 0 || day > days_in_civil_month(year, month)
        || hour > 23 || minute > 59 || second > 59
    {
        return None;
    }
    let year = i64::from(year) - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month = i64::from(month);
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    if days < 0 {
        return None;
    }
    Some(days as u64 * 86_400 + u64::from(hour) * 3600 + u64::from(minute) * 60 + u64::from(second))
}

/// 世纪归属与 epoch 换算的合成自测。每一格单独变异都必须让它红（ADR-307）。
pub fn epoch_synthetic_ok() -> bool {
    let window = full_year(26, None) == 2026
        && full_year(69, None) == 2069
        && full_year(70, None) == 1970
        && full_year(99, None) == 1999;
    let century = century_index(0x32) == Some(0x32)
        && century_index(0) == None
        && century_index(49) == None
        && century_index(0xff) == Some(0xff)
        && full_year(26, Some(20)) == 2026
        && full_year(26, Some(18)) == 2026
        && full_year(26, Some(22)) == 2026
        && full_year(26, Some(0)) == 2026;
    let leap = is_leap(2000) && is_leap(2024) && !is_leap(1900) && !is_leap(2100) && !is_leap(2023)
        && days_in_civil_month(2024, 2) == 29
        && days_in_civil_month(2023, 2) == 28
        && days_in_civil_month(2100, 2) == 28;
    let anchors = epoch_seconds(1970, 1, 1, 0, 0, 0) == Some(0)
        && epoch_seconds(2000, 1, 1, 0, 0, 0) == Some(946_684_800)
        && epoch_seconds(2024, 2, 29, 12, 0, 0) == Some(1_709_208_000)
        && epoch_seconds(2026, 1, 1, 0, 0, 0) == Some(1_767_225_600);
    let continuity = epoch_seconds(2099, 12, 31, 23, 59, 59).and_then(|before| {
        epoch_seconds(2100, 1, 1, 0, 0, 0).map(|after| before + 1 == after)
    }) == Some(true)
        && epoch_seconds(2024, 2, 28, 23, 59, 59).and_then(|before| {
            epoch_seconds(2024, 2, 29, 0, 0, 0).map(|after| before + 1 == after)
        }) == Some(true);
    let rejects = epoch_seconds(2026, 13, 1, 0, 0, 0).is_none()
        && epoch_seconds(2026, 2, 29, 0, 0, 0).is_none()
        && epoch_seconds(2100, 2, 29, 0, 0, 0).is_none()
        && epoch_seconds(2026, 1, 1, 24, 0, 0).is_none()
        && epoch_seconds(2026, 1, 1, 0, 60, 0).is_none()
        && epoch_seconds(2026, 1, 1, 0, 0, 60).is_none()
        && epoch_seconds(1969, 12, 31, 23, 59, 59).is_none();
    let ok = window && century && leap && anchors && continuity && rejects;
    crate::log_info!(
        "rtc-epoch-synthetic: window={} century={} leap={} anchors={} continuity={} rejects={} ⇒ {}",
        window, century, leap, anchors, continuity, rejects, ok
    );
    ok
}
