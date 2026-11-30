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
