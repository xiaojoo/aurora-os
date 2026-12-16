use crate::driver::ahci::{self, AhciError};
#[cfg(feature = "tuf-chain-gate")]
use crate::scratch::Scratch;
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
// ADR-317 / ADR-340：TUF 四角色链的盘上接线（方案 A：一层 49 扇区）
// ============================================================================
//
// **布局**（`tools/esp_image.py` 的 `TUF_*` 常量与此逐字对账）：
//
//   TUF_START_LBA = PKG_START_LBA + PKG_SECTORS = 264321
//   [0]     root     层头 1 + 签名 16 + 公钥 32 = 49 扇区
//   [49]    targets  同上
//   [98]    snapshot 同上
//   [147]   timestamp 同上
//   [196]   授权表   1 扇区
//   [197]   吊销表   1 扇区
//   合计 198 扇区 = 101,376 字节
//
// **为什么从 `UPDATE_START_LBA + 1` 挪到这里**（2026-12-05）：
// 原位置 264201 之后只有 7 个扇区就到签名包（264208），而方案 A 要 198 个。
// 挪到签名包**之后**是唯一不覆盖别人的位置；备份 GPT 从 524254 起，余量 259,735 扇区。
//
// **为什么公钥也上盘**：Lamport 验签需要整张公钥（16 KiB），而内核只嵌 32 字节摘要。
// 光有摘要验不了签名。锚点嵌内核、公钥随层交付 —— 这个组合才不是自指。

/// 六段区域的起始 LBA。**紧跟签名包之后**（见上面的布局说明）。
#[cfg(feature = "tuf-chain-gate")]
pub const TUF_START_LBA: u64 = crate::security::sign::PKG_START_LBA + crate::security::sign::PKG_SECTORS as u64;

/// 整条链占的字节数（198 × 512 = 101,376）。
#[cfg(feature = "tuf-chain-gate")]
pub const TUF_REGION_BYTES: usize = host_aurorafs::tuf::TUF_REGION_TOTAL_SECTORS * host_aurorafs::tuf::SECTOR_BYTES;   // ADR-343: 247 sectors

#[cfg(feature = "tuf-chain-gate")]
#[derive(Debug)]
pub enum TufError {
    Io(AhciError),
    Sector(SectorError),
    Chain(ChainError),
    /// 链区缓冲已被占用。启动期单线程路径上只可能是同一段被调了两次（ADR-760 第二十六片）。
    Busy,
}

/// 一次读盘用的缓冲。
///
/// **为什么是 `static` 而不是栈数组**：101,376 字节远超 `LARGE_MAX = 2048`，
/// 也超过内核栈（4 页 = 16,384）。按容量开栈数组会把栈打穿 ——
/// 那条纪律在 AGENTS.md 里写着，`BOOT_PKG_BUF` 是同一手法的先例。
///
/// ADR-760 第二十六片：原来是 `TufRegionCell(UnsafeCell<..>)` + `unsafe impl Sync`；
/// 换成 `Scratch` 之后"单一访问者"从注释变成运行时强制，而且读盘那 25 次循环是在
/// `with` 的闭包里跑的 —— `Scratch` 不是锁，所以那条路径不需要在锁序表里新增任何边。
#[cfg(feature = "tuf-chain-gate")]
static TUF_REGION: Scratch<[u8; TUF_REGION_BYTES]> = Scratch::new([0u8; TUF_REGION_BYTES]);

/// 读 198 扇区、解出四层链 + 授权表 + 吊销表，然后**逐层真实验签**。
///
/// **失败即拒绝，不降级。** 任何一扇区读失败、校验和错、保留区非零、
/// 结构判据不成立、签名验不过、公钥摘要对不上锚点 —— 全部走 reject()。
/// 不存在「读到几层算几层」这种部分可信。
#[cfg(feature = "tuf-chain-gate")]
pub fn verify_tuf_chain(floors: [u64; 4]) -> Result<Verified, TufError> {
    let port = ahci::boot_port().map_err(TufError::Io)?;
    let Some(r) = TUF_REGION.with(|region| verify_region(port, region, floors)) else {
        return Err(TufError::Busy);
    };
    r
}

/// 链区的读盘与验签。**只从 [`verify_tuf_chain`] 的 `with` 闭包里调**，所以它拿到的
/// `&mut` 一定是独占的；这也让"区缓冲只有一个访问者"从约定变成调用结构。
#[cfg(feature = "tuf-chain-gate")]
fn verify_region(
    port: u8,
    region: &mut [u8; TUF_REGION_BYTES],
    floors: [u64; 4],
) -> Result<Verified, TufError> {
    use host_aurorafs::tuf::{
        ChainBytes, LAYER_SECTORS, SECTOR_BYTES, TUF_REGION_TOTAL_SECTORS,
        TRANSITION_OFFSET_SECTORS,
    };
    // 分块读：`read_bytes` 一次最多读 CHUNK，198 扇区要分 25 次。
    const CHUNK: usize = 4096;
    let mut off = 0usize;
    while off < TUF_REGION_BYTES {
        let n = CHUNK.min(TUF_REGION_BYTES - off);
        let lba = TUF_START_LBA + (off / SECTOR_BYTES) as u64;
        ahci::read_bytes(port, lba, &mut region[off..off + n]).map_err(TufError::Io)?;
        off += n;
    }
    debug_assert_eq!(region.len(), TUF_REGION_TOTAL_SECTORS * SECTOR_BYTES);
    let layer = LAYER_SECTORS * SECTOR_BYTES;
    let chain = ChainBytes {
        root: &region[..layer],
        targets: &region[layer..2 * layer],
        snapshot: &region[2 * layer..3 * layer],
        timestamp: &region[3 * layer..4 * layer],
        auth: &region[4 * layer..4 * layer + SECTOR_BYTES],
        revoked: &region[4 * layer + SECTOR_BYTES..4 * layer + 2 * SECTOR_BYTES],
    };
    // ADR-342：内核只有 **root 一个锚点**。其余三层的 key 从盘上授权表来，
    // 所以换非 root 钥不需要重编内核。
    let verified = host_aurorafs::tuf::verify_chain_full_with_transition(
        chain,
        &region[TRANSITION_OFFSET_SECTORS * SECTOR_BYTES..TRANSITION_OFFSET_SECTORS * SECTOR_BYTES + layer],
        floors,
        &crate::security::tuf_anchor::ROOT_ANCHORS,   // ADR-343：旧+新两个内置锚点
    )
    .map_err(TufError::Chain)?;
    crate::log_info!(
        "tuf-gate: root={} targets={} snapshot={} timestamp={} 签名=真 锚点=2(root旧+新) 区={}扇区 ⇒ true",
        verified.root_version, verified.targets_version, verified.snapshot_version,
        verified.timestamp_version, TUF_REGION_TOTAL_SECTORS
    );
    // **ADR-342 决策 4 撤回**（2026-12-05 实施时发现判据本身是错的，见下）：
    //
    // 原计划「把本轮 (role, version) 与状态区历史比对，重复即拒启」。
    // 实测发现那会让这台机器**只能启动一次** —— 同一份镜像每次启动的
    // (role, version) 完全相同，第二次就被判成「重复用 seed」。
    //
    // 错在把「同一条消息被**验**了两次」当成「同一把 seed **签**了两条消息」。
    // **验签不泄露任何东西**；泄露发生在签名方。内核看不到 seed，也不该猜。
    //
    // 内核能做的只有 version 回退检测，那正是 floors 已经在做的事。
    // 所以这一格不写 —— 见 ADR-342 补记 3。
    Ok(verified)
}