use crate::driver::ahci::{self, AhciError};
use host_aurorafs::update::{verify_boot_candidate, BootGateError, Machine, RecordError};
#[cfg(feature = "tuf-chain-gate")]
use host_aurorafs::tuf::{
    decode_auth, decode_layer, decode_revocation, verify_chain, Chain, ChainError,
    SectorError, Verified,
};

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

// ============================================================================
// ADR-317：TUF 四角色链的盘上接线（新特性 tuf-chain-gate 隔离）
// ============================================================================

/// 六层扇区的起始 LBA：紧接在 256 字节更新记录（UPDATE_START_LBA）之后。
/// 之所以不塞进同一个扇区：任何一层的更新都不该重写其他层 ——
/// root 一年换一次、timestamp 可能一天换一次，放一起等于把离线 root 拉回在线。
#[cfg(feature = "tuf-chain-gate")]
pub const TUF_START_LBA: u64 = UPDATE_START_LBA + 1;

#[cfg(feature = "tuf-chain-gate")]
#[derive(Debug)]
pub enum TufError {
    Io(AhciError),
    Sector(SectorError),
    Chain(ChainError),
}

/// 读六个扇区、解出四层链 + 授权表 + 吊销表，然后逐层验证。
///
/// **失败即拒绝，不降级。** 任何一扇区读失败、校验和错、保留区非零、链上任何一条判据不成立，
/// 都走 reject() —— 不存在「读到几层算几层」这种部分可信。
#[cfg(feature = "tuf-chain-gate")]
pub fn verify_tuf_chain(floors: [u64; 4]) -> Result<Verified, TufError> {
    let port = ahci::boot_port().map_err(TufError::Io)?;
    let mut root = [0u8; SECTOR_BYTES];
    let mut targets = [0u8; SECTOR_BYTES];
    let mut snapshot = [0u8; SECTOR_BYTES];
    let mut timestamp = [0u8; SECTOR_BYTES];
    let mut auth_sector = [0u8; SECTOR_BYTES];
    let mut revoke_sector = [0u8; SECTOR_BYTES];
    ahci::read_bytes(port, TUF_START_LBA, &mut root).map_err(TufError::Io)?;
    ahci::read_bytes(port, TUF_START_LBA + 1, &mut targets).map_err(TufError::Io)?;
    ahci::read_bytes(port, TUF_START_LBA + 2, &mut snapshot).map_err(TufError::Io)?;
    ahci::read_bytes(port, TUF_START_LBA + 3, &mut timestamp).map_err(TufError::Io)?;
    ahci::read_bytes(port, TUF_START_LBA + 4, &mut auth_sector).map_err(TufError::Io)?;
    ahci::read_bytes(port, TUF_START_LBA + 5, &mut revoke_sector).map_err(TufError::Io)?;
    let chain = Chain {
        root: decode_layer(&root).map_err(TufError::Sector)?,
        targets: decode_layer(&targets).map_err(TufError::Sector)?,
        snapshot: decode_layer(&snapshot).map_err(TufError::Sector)?,
        timestamp: decode_layer(&timestamp).map_err(TufError::Sector)?,
    };
    let auth = decode_auth(&auth_sector).map_err(TufError::Sector)?;
    let revoked = decode_revocation(&revoke_sector).map_err(TufError::Sector)?;
    let verified = verify_chain(&chain, &auth, &revoked, floors).map_err(TufError::Chain)?;
    crate::log_info!(
        "tuf-gate: root={} targets={} snapshot={} timestamp={} image_hash=true 吊销={} ⇒ true",
        verified.root_version, verified.targets_version, verified.snapshot_version,
        verified.timestamp_version, revoked.count
    );
    Ok(verified)
}