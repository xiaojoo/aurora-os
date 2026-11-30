use super::Slot;

pub const RECORD_MAGIC: &[u8; 8] = b"AURORAUP";
pub const RECORD_VERSION: u16 = 1;
pub const RECORD_BYTES: usize = 256;
pub const RECORD_CHECKSUM_OFFSET: usize = 252;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub version: u64,
    pub image_hash: [u8; 32],
    pub slot: Slot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Idle,
    Downloaded,
    Verified,
    Staged,
    HealthCheck,
    Committed,
    RolledBack,
    Aborted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Downloaded(Candidate),
    Verified,
    Staged,
    Reboot,
    Healthy,
    Unhealthy,
    Abort,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateError {
    InvalidStage,
    ActiveSlot,
    StaleVersion,
    EmptyHash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Machine {
    stage: Stage,
    active_slot: Slot,
    rollback_floor: u64,
    candidate: Option<Candidate>,
}

impl Machine {
    pub const fn new(active_slot: Slot, rollback_floor: u64) -> Self {
        Self { stage: Stage::Idle, active_slot, rollback_floor, candidate: None }
    }

    pub const fn stage(&self) -> Stage {
        self.stage
    }

    pub const fn active_slot(&self) -> Slot {
        self.active_slot
    }

    pub const fn rollback_floor(&self) -> u64 {
        self.rollback_floor
    }

    pub const fn candidate(&self) -> Option<Candidate> {
        self.candidate
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootGateError {
    Stage,
    HashMismatch,
}

pub fn verify_boot_candidate(machine: &Machine, pay_digest: &[u8; 32]) -> Result<Candidate, BootGateError> {
    if machine.stage() != Stage::Staged {
        return Err(BootGateError::Stage);
    }
    let candidate = machine.candidate().ok_or(BootGateError::Stage)?;
    if candidate.image_hash != *pay_digest {
        return Err(BootGateError::HashMismatch);
    }
    Ok(candidate)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordError {
    Length,
    Magic,
    Version,
    Stage,
    Slot,
    Reserved,
    Checksum,
    Shape,
}

fn stage_byte(stage: Stage) -> u8 {
    match stage {
        Stage::Idle => 0,
        Stage::Downloaded => 1,
        Stage::Verified => 2,
        Stage::Staged => 3,
        Stage::HealthCheck => 4,
        Stage::Committed => 5,
        Stage::RolledBack => 6,
        Stage::Aborted => 7,
    }
}

fn stage_from_byte(value: u8) -> Result<Stage, RecordError> {
    match value {
        0 => Ok(Stage::Idle),
        1 => Ok(Stage::Downloaded),
        2 => Ok(Stage::Verified),
        3 => Ok(Stage::Staged),
        4 => Ok(Stage::HealthCheck),
        5 => Ok(Stage::Committed),
        6 => Ok(Stage::RolledBack),
        7 => Ok(Stage::Aborted),
        _ => Err(RecordError::Stage),
    }
}

fn slot_byte(slot: Slot) -> u8 {
    match slot {
        Slot::A => 0,
        Slot::B => 1,
    }
}

fn slot_from_byte(value: u8) -> Result<Slot, RecordError> {
    match value {
        0 => Ok(Slot::A),
        1 => Ok(Slot::B),
        _ => Err(RecordError::Slot),
    }
}

fn put_u16(bytes: &mut [u8; RECORD_BYTES], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8; RECORD_BYTES], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn read_u16(bytes: &[u8; RECORD_BYTES], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u64(bytes: &[u8; RECORD_BYTES], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3],
        bytes[offset + 4], bytes[offset + 5], bytes[offset + 6], bytes[offset + 7],
    ])
}

impl Machine {
    pub fn encode(&self, out: &mut [u8; RECORD_BYTES]) -> Result<(), RecordError> {
        out.fill(0);
        out[..8].copy_from_slice(RECORD_MAGIC);
        put_u16(out, 8, RECORD_VERSION);
        put_u16(out, 10, RECORD_BYTES as u16);
        out[12] = stage_byte(self.stage);
        out[13] = slot_byte(self.active_slot);
        put_u64(out, 16, self.rollback_floor);
        if let Some(candidate) = self.candidate {
            out[14] = 1;
            put_u64(out, 24, candidate.version);
            out[32] = slot_byte(candidate.slot);
            out[64..96].copy_from_slice(&candidate.image_hash);
        }
        let checksum = super::crc32c(&out[..RECORD_CHECKSUM_OFFSET]);
        out[RECORD_CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
        Ok(())
    }

    pub fn decode(bytes: &[u8; RECORD_BYTES]) -> Result<Self, RecordError> {
        if &bytes[..8] != RECORD_MAGIC {
            return Err(RecordError::Magic);
        }
        if read_u16(bytes, 8) != RECORD_VERSION {
            return Err(RecordError::Version);
        }
        if read_u16(bytes, 10) != RECORD_BYTES as u16 {
            return Err(RecordError::Length);
        }
        if bytes[15] != 0 || bytes[33..64].iter().any(|&byte| byte != 0)
            || bytes[96..RECORD_CHECKSUM_OFFSET].iter().any(|&byte| byte != 0)
        {
            return Err(RecordError::Reserved);
        }
        let expected = u32::from_le_bytes([
            bytes[RECORD_CHECKSUM_OFFSET], bytes[RECORD_CHECKSUM_OFFSET + 1],
            bytes[RECORD_CHECKSUM_OFFSET + 2], bytes[RECORD_CHECKSUM_OFFSET + 3],
        ]);
        if super::crc32c(&bytes[..RECORD_CHECKSUM_OFFSET]) != expected {
            return Err(RecordError::Checksum);
        }
        let stage = stage_from_byte(bytes[12])?;
        let active_slot = slot_from_byte(bytes[13])?;
        let rollback_floor = read_u64(bytes, 16);
        let candidate = if bytes[14] == 1 {
            let version = read_u64(bytes, 24);
            let slot = slot_from_byte(bytes[32])?;
            let mut image_hash = [0u8; 32];
            image_hash.copy_from_slice(&bytes[64..96]);
            let valid_candidate = if stage == Stage::Committed {
                slot == active_slot && version == rollback_floor
            } else {
                slot != active_slot && version > rollback_floor
            };
            if !valid_candidate || image_hash == [0u8; 32] {
                return Err(RecordError::Shape);
            }
            Some(Candidate { version, image_hash, slot })
        } else if bytes[14] == 0 {
            if read_u64(bytes, 24) != 0 || bytes[32] != 0 || bytes[64..96].iter().any(|&byte| byte != 0) {
                return Err(RecordError::Shape);
            }
            None
        } else {
            return Err(RecordError::Shape);
        };
        let needs_candidate = matches!(stage, Stage::Downloaded | Stage::Verified | Stage::Staged | Stage::HealthCheck | Stage::Committed);
        if needs_candidate != candidate.is_some() {
            return Err(RecordError::Shape);
        }
        Ok(Self { stage, active_slot, rollback_floor, candidate })
    }

    pub fn apply(&mut self, event: Event) -> Result<(), UpdateError> {
        match (self.stage, event) {
            (Stage::Idle | Stage::Committed | Stage::RolledBack | Stage::Aborted, Event::Downloaded(candidate)) => {
                if candidate.slot == self.active_slot {
                    return Err(UpdateError::ActiveSlot);
                }
                if candidate.version <= self.rollback_floor {
                    return Err(UpdateError::StaleVersion);
                }
                if candidate.image_hash == [0u8; 32] {
                    return Err(UpdateError::EmptyHash);
                }
                self.candidate = Some(candidate);
                self.stage = Stage::Downloaded;
                Ok(())
            }
            (Stage::Downloaded, Event::Verified) => {
                self.stage = Stage::Verified;
                Ok(())
            }
            (Stage::Verified, Event::Staged) => {
                self.stage = Stage::Staged;
                Ok(())
            }
            (Stage::Staged, Event::Reboot) => {
                self.stage = Stage::HealthCheck;
                Ok(())
            }
            (Stage::HealthCheck, Event::Healthy) => {
                let candidate = self.candidate.ok_or(UpdateError::InvalidStage)?;
                self.active_slot = candidate.slot;
                self.rollback_floor = candidate.version;
                self.stage = Stage::Committed;
                Ok(())
            }
            (Stage::HealthCheck, Event::Unhealthy) => {
                self.candidate = None;
                self.stage = Stage::RolledBack;
                Ok(())
            }
            (Stage::Downloaded | Stage::Verified | Stage::Staged, Event::Abort) => {
                self.candidate = None;
                self.stage = Stage::Aborted;
                Ok(())
            }
            _ => Err(UpdateError::InvalidStage),
        }
    }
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

    fn candidate(version: u64, slot: Slot) -> Candidate {
        Candidate { version, image_hash: [0x5a; 32], slot }
    }

    #[test]
    fn boot_gate_accepts_only_staged_candidate_with_matching_digest() {
        let mut machine = Machine::new(Slot::A, 1);
        must(machine.apply(Event::Downloaded(candidate(2, Slot::B))));
        assert_eq!(verify_boot_candidate(&machine, &[0x5a; 32]), Err(BootGateError::Stage));
        must(machine.apply(Event::Verified));
        assert_eq!(verify_boot_candidate(&machine, &[0x5a; 32]), Err(BootGateError::Stage));
        must(machine.apply(Event::Staged));
        assert_eq!(verify_boot_candidate(&machine, &[0x5a; 32]), Ok(candidate(2, Slot::B)));
        assert_eq!(verify_boot_candidate(&machine, &[0x5b; 32]), Err(BootGateError::HashMismatch));
    }

    #[test]
    fn staged_record_layout_matches_independent_vector() {
        let mut machine = Machine::new(Slot::A, 1);
        must(machine.apply(Event::Downloaded(candidate(2, Slot::B))));
        must(machine.apply(Event::Verified));
        must(machine.apply(Event::Staged));
        let mut record = [0u8; RECORD_BYTES];
        must(machine.encode(&mut record));
        assert_eq!(&record[..8], b"AURORAUP");
        assert_eq!(read_u16(&record, 8), 1);
        assert_eq!(read_u16(&record, 10), 256);
        assert_eq!(record[12], 3);
        assert_eq!(record[13], 0);
        assert_eq!(record[14], 1);
        assert_eq!(read_u64(&record, 16), 1);
        assert_eq!(read_u64(&record, 24), 2);
        assert_eq!(record[32], 1);
        assert_eq!(&record[64..96], &[0x5a; 32]);
        assert_eq!(u32::from_le_bytes([
            record[252], record[253], record[254], record[255],
        ]), 0xd3b7_a1df);
    }

    #[test]
    fn golden_path_commits_inactive_slot_and_advances_floor() {
        let mut machine = Machine::new(Slot::A, 1);
        must(machine.apply(Event::Downloaded(candidate(2, Slot::B))));
        must(machine.apply(Event::Verified));
        must(machine.apply(Event::Staged));
        must(machine.apply(Event::Reboot));
        must(machine.apply(Event::Healthy));
        assert_eq!(machine.stage(), Stage::Committed);
        assert_eq!(machine.active_slot(), Slot::B);
        assert_eq!(machine.rollback_floor(), 2);
    }

    #[test]
    fn unverified_or_unstaged_transitions_are_rejected() {
        let mut machine = Machine::new(Slot::A, 1);
        must(machine.apply(Event::Downloaded(candidate(2, Slot::B))));
        assert_eq!(machine.apply(Event::Staged), Err(UpdateError::InvalidStage));
        must(machine.apply(Event::Verified));
        assert_eq!(machine.apply(Event::Reboot), Err(UpdateError::InvalidStage));
    }

    #[test]
    fn active_slot_stale_version_and_empty_hash_are_rejected() {
        let mut machine = Machine::new(Slot::A, 7);
        assert_eq!(machine.apply(Event::Downloaded(candidate(8, Slot::A))), Err(UpdateError::ActiveSlot));
        assert_eq!(machine.apply(Event::Downloaded(candidate(7, Slot::B))), Err(UpdateError::StaleVersion));
        let mut empty = candidate(8, Slot::B);
        empty.image_hash = [0u8; 32];
        assert_eq!(machine.apply(Event::Downloaded(empty)), Err(UpdateError::EmptyHash));
    }

    #[test]
    fn duplicate_reboot_is_rejected() {
        let mut machine = Machine::new(Slot::A, 1);
        must(machine.apply(Event::Downloaded(candidate(2, Slot::B))));
        must(machine.apply(Event::Verified));
        must(machine.apply(Event::Staged));
        must(machine.apply(Event::Reboot));
        assert_eq!(machine.apply(Event::Reboot), Err(UpdateError::InvalidStage));
    }

    #[test]
    fn unhealthy_boot_rolls_back_without_moving_active_slot() {
        let mut machine = Machine::new(Slot::A, 1);
        must(machine.apply(Event::Downloaded(candidate(2, Slot::B))));
        must(machine.apply(Event::Verified));
        must(machine.apply(Event::Staged));
        must(machine.apply(Event::Reboot));
        must(machine.apply(Event::Unhealthy));
        assert_eq!(machine.stage(), Stage::RolledBack);
        assert_eq!(machine.active_slot(), Slot::A);
        assert_eq!(machine.rollback_floor(), 1);
    }

    #[test]
    fn abort_then_next_update_is_allowed() {
        let mut machine = Machine::new(Slot::A, 1);
        must(machine.apply(Event::Downloaded(candidate(2, Slot::B))));
        must(machine.apply(Event::Abort));
        assert_eq!(machine.stage(), Stage::Aborted);
        must(machine.apply(Event::Downloaded(candidate(3, Slot::B))));
        assert_eq!(machine.stage(), Stage::Downloaded);
    }

    #[test]
    fn committed_floor_blocks_older_followup() {
        let mut machine = Machine::new(Slot::A, 1);
        must(machine.apply(Event::Downloaded(candidate(2, Slot::B))));
        must(machine.apply(Event::Verified));
        must(machine.apply(Event::Staged));
        must(machine.apply(Event::Reboot));
        must(machine.apply(Event::Healthy));
        assert_eq!(machine.apply(Event::Downloaded(candidate(2, Slot::A))), Err(UpdateError::StaleVersion));
    }

    #[test]
    fn update_record_roundtrip_preserves_committed_state() {
        let mut machine = Machine::new(Slot::A, 1);
        must(machine.apply(Event::Downloaded(candidate(2, Slot::B))));
        must(machine.apply(Event::Verified));
        must(machine.apply(Event::Staged));
        must(machine.apply(Event::Reboot));
        must(machine.apply(Event::Healthy));
        let mut record = [0u8; RECORD_BYTES];
        must(machine.encode(&mut record));
        let decoded = must(Machine::decode(&record));
        assert_eq!(decoded.stage(), Stage::Committed);
        assert_eq!(decoded.active_slot(), Slot::B);
        assert_eq!(decoded.rollback_floor(), 2);
        assert_eq!(decoded.candidate(), machine.candidate());
    }

    #[test]
    fn every_single_bit_flip_in_update_record_is_rejected() {
        let machine = Machine::new(Slot::A, 1);
        let mut record = [0u8; RECORD_BYTES];
        must(machine.encode(&mut record));
        for index in 0..RECORD_BYTES {
            for bit in 0..8 {
                let mut changed = record;
                changed[index] ^= 1 << bit;
                assert!(Machine::decode(&changed).is_err(), "accepted update flip at {index}:{bit}");
            }
        }
    }

    #[test]
    fn update_record_requires_candidate_for_active_stages() {
        let machine = Machine::new(Slot::A, 1);
        let mut record = [0u8; RECORD_BYTES];
        must(machine.encode(&mut record));
        record[12] = stage_byte(Stage::Downloaded);
        let checksum = crate::crc32c(&record[..RECORD_CHECKSUM_OFFSET]);
        record[RECORD_CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(Machine::decode(&record), Err(RecordError::Shape));
    }

    #[test]
    fn update_record_reserved_bytes_are_validated() {
        let machine = Machine::new(Slot::A, 1);
        let mut record = [0u8; RECORD_BYTES];
        must(machine.encode(&mut record));
        record[100] = 1;
        let checksum = crate::crc32c(&record[..RECORD_CHECKSUM_OFFSET]);
        record[RECORD_CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(Machine::decode(&record), Err(RecordError::Reserved));
    }

    #[test]
    fn thousand_modeled_interruptions_preserve_commit_guards() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        for iteration in 0..if cfg!(miri) { 100 } else { 1000u64 } {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let floor = 1 + iteration;
            let active = if iteration & 1 == 0 { Slot::A } else { Slot::B };
            let target = match active { Slot::A => Slot::B, Slot::B => Slot::A };
            let mut machine = Machine::new(active, floor);
            let candidate = Candidate {
                version: floor + 1,
                image_hash: [((seed >> 24) as u8) | 1; 32],
                slot: target,
            };
            must(machine.apply(Event::Downloaded(candidate)));
            let path = (seed >> 32) % 6;
            if path == 0 {
                must(machine.apply(Event::Abort));
                assert_eq!(machine.stage(), Stage::Aborted);
                assert_eq!(machine.active_slot(), active);
                assert_eq!(machine.rollback_floor(), floor);
                assert_eq!(machine.candidate(), None);
                continue;
            }
            if path == 5 {
                assert_eq!(machine.apply(Event::Staged), Err(UpdateError::InvalidStage));
            }
            must(machine.apply(Event::Verified));
            if path == 1 {
                must(machine.apply(Event::Abort));
                assert_eq!(machine.stage(), Stage::Aborted);
                assert_eq!(machine.active_slot(), active);
                assert_eq!(machine.rollback_floor(), floor);
                assert_eq!(machine.candidate(), None);
                continue;
            }
            must(machine.apply(Event::Staged));
            if path == 2 {
                must(machine.apply(Event::Abort));
                assert_eq!(machine.stage(), Stage::Aborted);
                assert_eq!(machine.active_slot(), active);
                assert_eq!(machine.rollback_floor(), floor);
                assert_eq!(machine.candidate(), None);
                continue;
            }
            must(machine.apply(Event::Reboot));
            assert_eq!(machine.apply(Event::Reboot), Err(UpdateError::InvalidStage));
            if path == 3 {
                must(machine.apply(Event::Unhealthy));
                assert_eq!(machine.stage(), Stage::RolledBack);
                assert_eq!(machine.active_slot(), active);
                assert_eq!(machine.rollback_floor(), floor);
                assert_eq!(machine.candidate(), None);
            } else {
                must(machine.apply(Event::Healthy));
                assert_eq!(machine.stage(), Stage::Committed);
                assert_eq!(machine.active_slot(), target);
                assert_eq!(machine.rollback_floor(), floor + 1);
                assert_eq!(machine.candidate(), Some(candidate));
            }
        }
    }
}
