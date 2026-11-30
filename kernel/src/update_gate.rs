use crate::driver::ahci::{self, AhciError};
use host_aurorafs::update::{verify_boot_candidate, BootGateError, Machine, RecordError};

const UPDATE_START_LBA: u64 = 264_200;
const SECTOR_BYTES: usize = 512;
const RECORD_BYTES: usize = 256;

#[derive(Debug)]
pub enum Error {
    Io(AhciError),
    Decode(RecordError),
    Policy(BootGateError),
    Padding,
}

pub fn reject(reason: &'static str) -> ! {
    crate::log_fatal!("update-gate: 拒绝 reason={}", reason);
    crate::diag::exit::boot_invalid("signed-update")
}

pub fn verify_boot(pay_digest: &[u8; 32]) -> Result<(), Error> {
    let port = ahci::boot_port().map_err(Error::Io)?;
    let mut sector = [0u8; SECTOR_BYTES];
    ahci::read_bytes(port, UPDATE_START_LBA, &mut sector).map_err(Error::Io)?;
    if sector[RECORD_BYTES..].iter().any(|byte| *byte != 0) {
        return Err(Error::Padding);
    }
    let mut record = [0u8; RECORD_BYTES];
    record.copy_from_slice(&sector[..RECORD_BYTES]);
    let machine = Machine::decode(&record).map_err(Error::Decode)?;
    let candidate = verify_boot_candidate(&machine, pay_digest).map_err(Error::Policy)?;
    crate::log_info!(
        "update-gate: stage={:?} version={} slot={:?} active={:?} floor={} hash=true ⇒ true",
        machine.stage(), candidate.version, candidate.slot, machine.active_slot(), machine.rollback_floor()
    );
    Ok(())
}
