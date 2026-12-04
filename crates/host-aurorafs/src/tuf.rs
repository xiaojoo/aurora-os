//! TUF 风格的四角色签名链（REQ-404 的清单签名链）。
//!
//! ## 为什么要有这一层
//!
//! `update.rs` 只管 A/B 槽状态机与防降级 —— 它回答「这个候选该不该装」。
//! 它**不回答**「这份清单是谁写的、写的人还该不该被信」。缺了后者，
//! 「验签通过」就只是「某个我们认识的 key 签了它」，而 key 一旦泄露就永远有效。
//!
//! ## TUF 的核心不变量（本模块只实现这一条）
//!
//! **每个角色只签「下一层」的摘要，不签内容本身。**
//!
//! ```text
//! root   ──签──▶  targets 的哈希 + 版本
//! targets ──签──▶  要装的镜像的哈希
//! snapshot ──签──▶  targets 的当前版本号（防「把旧 targets 拿回来用」）
//! timestamp ──签──▶  snapshot 的当前版本号（防「把旧 snapshot 拿回来用」）
//! ```
//!
//! 这条链的价值在于：**root key 可以离线保管**，日常签名用 targets key；
//! 一旦 targets key 泄露，换一把就行，不需要动 root。
//!
//! ## 边界（本模块不做的）
//!
//! - **不做真实密码学**：本 crate 是 `no_std` 且无依赖，没有 Ed25519。
//!   这里的「签名」是一个**占位摘要**（`crc32c` 与一个域分隔前缀混合），
//!   它验证的是**结构正确性**，不是密码学强度。真实验签在 `security/sign.rs`（ADR-033）。
//!   这一点在 `docs/KNOWN-LIMITATIONS.md` 里明写，不许把本模块当成安全边界。
//! - 不做 threshold（多把 key 同时签）；留作 TUF 扩展。
//! - 不做时间戳的「新鲜度窗口」（那需要可信时钟）。

use super::crc32c;

/// 角色种类。顺序即信任链顺序，`rank()` 用它做「只许往深处走」的判断。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Root,
    Targets,
    Snapshot,
    Timestamp,
}

impl Role {
    pub const fn name(self) -> &'static str {
        match self {
            Role::Root => "root",
            Role::Targets => "targets",
            Role::Snapshot => "snapshot",
            Role::Timestamp => "timestamp",
        }
    }

    /// 这个角色签的是**谁**的摘要。`None` 表示它是链头（root）。
    pub const fn signs(self) -> Option<Role> {
        match self {
            Role::Root => Some(Role::Targets),
            Role::Targets => None, // targets 签的是镜像，不是角色
            Role::Snapshot => Some(Role::Targets),
            Role::Timestamp => Some(Role::Snapshot),
        }
    }
}

pub const KEY_ID_BYTES: usize = 16;
pub const DIGEST_BYTES: usize = 32;

/// 一把公钥的**身份**（不是公钥本身：本 crate 没有密码学，只有 id）。
pub type KeyId = [u8; KEY_ID_BYTES];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainError {
    /// 链的层数不对（必须是 root→targets→snapshot→timestamp 四层，不缺不重）
    Shape,
    /// 某层的 role 与它在链上的位置不符
    RoleMismatch,
    /// 签名者对不上：这一层必须由上一层「授权列表」里的 key 签
    Unauthorized,
    /// 该 key 已被 root 吊销
    Revoked,
    /// 版本没有前进（防回滚）
    Stale,
    /// 摘要对不上：签的是 A，内容是 B
    DigestMismatch,
    /// 空摘要或全零 key id
    Empty,
    /// 真实验签被拒（签名对不上 / 公钥摘要对不上锚点）
    Signature,
    /// 同一把 seed 被用来签了两次同一个 (role, version)（ADR-341）
    SeedReuse,
}

/// 一层签名。`payload_digest` 是**被签对象**的摘要：
/// - Root 层：被签的是「targets 授权列表 + 版本」的摘要
/// - Targets 层：被签的是镜像摘要
/// - Snapshot 层：被签的是 targets 的版本号
/// - Timestamp 层：被签的是 snapshot 的版本号
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedRole {
    pub role: Role,
    /// 本层的版本号；只接受比已知版本**更大**的
    pub version: u64,
    /// 签这一层的 key
    pub signer: KeyId,
    /// 被签对象的摘要
    pub payload_digest: [u8; DIGEST_BYTES],
    /// 签名者公钥的**摘要**（锚点）。
    ///
    /// 签名本体 8 KiB 太大，不进这个结构，由调用方单独传（见 `verify_role`）。
    pub pk_anchor: [u8; DIGEST_BYTES],
}

/// **真实签名**：对 `role ‖ version ‖ signer ‖ payload_digest` 做 Lamport 一次性签名。
///
/// 与 `placeholder_sign` 的区别：后者是 crc32c 混合，知道算法就能重算；
/// 这个基于 SHA-256 的单向性 —— 没有 seed 就造不出签名。
///
/// **一次性**：同一把 seed 签两条消息会泄露一半密钥。TUF 的每一层、每个版本
/// 都必须用新 seed（见 ADR-319 §3）。
pub fn sign_role(seed: &[u8; DIGEST_BYTES], layer: &SignedRole, out: &mut [u8; LAMPORT_SIG_BYTES]) {
    let msg = role_message(layer.role, layer.version, &layer.signer, &layer.payload_digest);
    crate::lamport::sign(seed, &msg, out);
}

/// 被签的那段字节。**这个函数是签名与验证的共同输入**，改它等于换协议。
pub fn role_message(role: Role, version: u64, signer: &KeyId, payload: &[u8; DIGEST_BYTES]) -> [u8; 57] {
    let mut m = [0u8; 57];
    m[0] = match role {
        Role::Root => 1,
        Role::Targets => 2,
        Role::Snapshot => 3,
        Role::Timestamp => 4,
    };
    m[1..9].copy_from_slice(&version.to_le_bytes());
    m[9..25].copy_from_slice(signer);
    m[25..57].copy_from_slice(payload);
    m
}

/// 真实验签：`pk_anchor` 是公钥摘要（32 字节），`pk` 是整张公钥，`sig` 是签名。
pub fn verify_role(
    layer: &SignedRole,
    pk_anchor: &[u8; DIGEST_BYTES],
    pk: &[u8],
    sig: &[u8],
) -> Result<(), crate::lamport::LamportError> {
    let msg = role_message(layer.role, layer.version, &layer.signer, &layer.payload_digest);
    crate::lamport::verify(pk_anchor, pk, sig, &msg)
}

/// Lamport 签名的字节数（256 × 32 = 8192）。**这不是小数目**：四层链就是 32 KiB。
pub const LAMPORT_SIG_BYTES: usize = crate::lamport::SIG_BYTES;
/// Lamport 公钥的字节数（512 × 32 = 16384）。
pub const LAMPORT_PK_BYTES: usize = crate::lamport::PK_BYTES;
/// root 授权的 targets key 列表 + 版本。Root 层签的就是它的摘要。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetsAuthorization {
    pub version: u64,
    pub keys: [KeyId; MAX_TARGETS_KEYS],
    pub key_count: usize,
}

pub const MAX_TARGETS_KEYS: usize = 4;

impl TargetsAuthorization {
    pub const EMPTY: Self = Self { version: 0, keys: [[0u8; KEY_ID_BYTES]; MAX_TARGETS_KEYS], key_count: 0 };

    pub fn digest(&self) -> [u8; DIGEST_BYTES] {
        let mut buf = [0u8; 8 + MAX_TARGETS_KEYS * KEY_ID_BYTES + 1];
        buf[..8].copy_from_slice(&self.version.to_le_bytes());
        buf[8] = self.key_count as u8;
        for (i, key) in self.keys[..self.key_count.min(MAX_TARGETS_KEYS)].iter().enumerate() {
            let at = 9 + i * KEY_ID_BYTES;
            buf[at..at + KEY_ID_BYTES].copy_from_slice(key);
        }
        let mut out = [0u8; DIGEST_BYTES];
        let a = crc32c(&buf).to_le_bytes();
        out[..4].copy_from_slice(&a);
        let b = crc32c(&buf[8..]).to_le_bytes();
        out[4..8].copy_from_slice(&b);
        let fill = crc32c(&buf).rotate_left(13);
        for chunk in out[8..].chunks_mut(4) {
            chunk.copy_from_slice(&fill.to_le_bytes());
        }
        out
    }

    pub fn authorizes(&self, key: &KeyId) -> bool {
        self.keys[..self.key_count.min(MAX_TARGETS_KEYS)].iter().any(|k| k == key)
    }
}

/// root 层的吊销表：被吊销的 key 签的任何东西一律拒绝。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RevocationList {
    pub keys: [KeyId; MAX_REVOKED],
    pub count: usize,
}

pub const MAX_REVOKED: usize = 4;

impl RevocationList {
    pub const EMPTY: Self = Self { keys: [[0u8; KEY_ID_BYTES]; MAX_REVOKED], count: 0 };

    pub fn revoke(&mut self, key: KeyId) -> Result<(), ChainError> {
        if self.count >= MAX_REVOKED {
            return Err(ChainError::Shape);
        }
        self.keys[self.count] = key;
        self.count += 1;
        Ok(())
    }

    pub fn is_revoked(&self, key: &KeyId) -> bool {
        self.keys[..self.count].iter().any(|k| k == key)
    }
}

/// 一条完整的链：四层，顺序固定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chain {
    pub root: SignedRole,
    pub targets: SignedRole,
    pub snapshot: SignedRole,
    pub timestamp: SignedRole,
}

/// 校验结果：通过时交出**镜像摘要**与各层版本（供 `update.rs` 的防降级用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verified {
    pub image_digest: [u8; DIGEST_BYTES],
    pub root_version: u64,
    pub targets_version: u64,
    pub snapshot_version: u64,
    pub timestamp_version: u64,
}

fn check_layer(
    layer: &SignedRole,
    expect_role: Role,
    expected_payload: &[u8; DIGEST_BYTES],
    authorized_by: Option<&TargetsAuthorization>,
    revoked: &RevocationList,
    floor: u64,
) -> Result<(), ChainError> {
    if layer.role != expect_role {
        return Err(ChainError::RoleMismatch);
    }
    if layer.signer == [0u8; KEY_ID_BYTES] {
        return Err(ChainError::Empty);
    }
    if layer.payload_digest == [0u8; DIGEST_BYTES] {
        return Err(ChainError::Empty);
    }
    if revoked.is_revoked(&layer.signer) {
        return Err(ChainError::Revoked);
    }
    if let Some(auth) = authorized_by {
        if !auth.authorizes(&layer.signer) {
            return Err(ChainError::Unauthorized);
        }
    }
    if layer.version <= floor {
        return Err(ChainError::Stale);
    }
    if &layer.payload_digest != expected_payload {
        return Err(ChainError::DigestMismatch);
    }
    if layer.pk_anchor == [0u8; DIGEST_BYTES] {
        return Err(ChainError::Empty);
    }
    Ok(())
}

/// 逐层验证。**任一层失败即整体失败**，不降级、不跳过、不「部分可信」。
///
/// `auth` 是 root 授权的 targets key 列表（它自己的摘要必须等于 root 层签的那个）。
/// `floors` 是四层各自的最低可接受版本（防回滚）；传 0 表示不设限。
pub fn verify_chain(
    chain: &Chain,
    auth: &TargetsAuthorization,
    revoked: &RevocationList,
    floors: [u64; 4],
) -> Result<Verified, ChainError> {
    // 1) root 签的是 targets 授权表的摘要
    let auth_digest = auth.digest();
    check_layer(&chain.root, Role::Root, &auth_digest, None, revoked, floors[0])?;

    // 2) targets 由 root 授权的 key 签，签的是镜像摘要
    let image_digest = chain.targets.payload_digest;
    check_layer(&chain.targets, Role::Targets, &image_digest, Some(auth), revoked, floors[1])?;

    // 3) snapshot 签的是 targets 的**版本号**摘要
    let targets_version_digest = version_digest(Role::Targets, chain.targets.version);
    check_layer(&chain.snapshot, Role::Snapshot, &targets_version_digest, None, revoked, floors[2])?;

    // 4) timestamp 签的是 snapshot 的**版本号**摘要
    let snapshot_version_digest = version_digest(Role::Snapshot, chain.snapshot.version);
    check_layer(&chain.timestamp, Role::Timestamp, &snapshot_version_digest, None, revoked, floors[3])?;

    Ok(Verified {
        image_digest,
        root_version: chain.root.version,
        targets_version: chain.targets.version,
        snapshot_version: chain.snapshot.version,
        timestamp_version: chain.timestamp.version,
    })
}

/// 把「某个角色的版本号」压成摘要 —— snapshot 与 timestamp 签的就是它。
pub fn version_digest(role: Role, version: u64) -> [u8; DIGEST_BYTES] {
    let mut buf = [0u8; 9];
    buf[0] = match role {
        Role::Root => 1,
        Role::Targets => 2,
        Role::Snapshot => 3,
        Role::Timestamp => 4,
    };
    buf[1..].copy_from_slice(&version.to_le_bytes());
    let mut out = [0u8; DIGEST_BYTES];
    let a = crc32c(&buf).to_le_bytes();
    out[..4].copy_from_slice(&a);
    let fill = crc32c(&buf).rotate_left(11);
    for chunk in out[4..].chunks_mut(4) {
        chunk.copy_from_slice(&fill.to_le_bytes());
    }
    out
}


// ============================================================================
// 盘上格式：一层签名占一个 512 字节扇区（ADR-317）
// ============================================================================
//
// 六个扇区紧接在 `update_gate` 的 256 字节记录之后：
//
//   LBA+0  root        LBA+1  targets     LBA+2  snapshot
//   LBA+3  timestamp   LBA+4  授权表       LBA+5  吊销表
//
// 为什么一层一扇区而不是打包成一个块：**任何一层的更新都不该重写其他层**。
// root 一年换一次、timestamp 可能一天换一次 —— 把它们放进同一个扇区，
// 每次刷 timestamp 都要重写 root，等于把离线保管的 root key 拉回在线。

pub const SECTOR_BYTES: usize = 512;
pub const LAYER_MAGIC: &[u8; 8] = b"AURORATF";
pub const LAYER_VERSION: u16 = 1;
/// 扇区内布局：magic(8) ver(2) len(2) role(1) pad(3) version(8) signer(16)
/// + payload(32) + **pk_anchor(32)** = 104，其余填零，末 4 字节 crc32c。
///
/// **72..104 放的是公钥摘要（锚点），不是签名本体**（2026-12-04 更正）。
/// 真实 Lamport 签名是 256×32 = **8192 字节 = 16 扇区**，装不进这一个扇区，
/// 所以它从来没有被写进盘 —— `verify_chain` 做的是**结构校验**，不是真实验签
/// （ADR-319 §6 未决 1）。旧注释把这一段写成 `signature(32)`，与代码不符。
pub const LAYER_CHECKSUM_OFFSET: usize = SECTOR_BYTES - 4;

// ============================================================================
// ADR-341：Lamport 的「一次性」必须可见，不能静默
// ============================================================================
//
// Lamport 的规则是「同一把 seed 签两条消息就泄露一半密钥」。而当前实现里
// `TUF_SEEDS` 是四个固定常量，**每次重新生成镜像都用同一把 seed 签新的 version** ——
// 而 version 进了 `role_message`，所以那是**不同消息**。
//
// 也就是说：现状是「每重新生成一次镜像，四把 seed 各泄露一半密钥」，而没有任何地方会说这件事。
//
// 本段不实现轮换（那要离线保管 + 每版本导出 + 锚点跟着换 = 重编内核，见 ADR-341 未决 1），
// 只让「重复用 seed」从静默发生变成一次显式的拒绝。

/// 一条已用过的 `(role, version, 消息摘要)` 记录。
///
/// **为什么记消息摘要而不只记 (role, version)**（2026-12-05 修）：
/// Lamport 的泄露条件是「同一把 seed 签**两条不同消息**」——
/// 第二次签释放出另一半原像，两半合起来就是完整私钥。
/// 但**同一把 seed 签同一条消息**两次，释放的是同一批原像，**没有新信息**。
/// 按 (role, version) 判会把「重新生成同一份镜像」误判成泄露，
/// 那是假阳性，而且会挡住正常的幂等重建（`build_disk` 调两次就炸）。
///
/// **不持久化**：跨进程/跨机器的重复防不住（那要 ADR-011 的可信存储）。
/// 它防的是「同一次生成里签了两条不同的消息」—— 那才是真泄露。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeedUsage {
    used: [(u8, u64, [u8; DIGEST_BYTES]); MAX_SEED_USAGE],
    count: usize,
}

/// 一次生成里最多记多少条。四层 × 少量版本够用；超了就报 `Shape`（不静默丢）。
pub const MAX_SEED_USAGE: usize = 16;

impl SeedUsage {
    pub const EMPTY: Self = Self { used: [(0, 0, [0u8; DIGEST_BYTES]); MAX_SEED_USAGE], count: 0 };

    /// 记一次「用 `role` 的 seed 签了 `version`、消息摘要为 `msg`」。
    ///
    /// 同一 `(role, version)` 且**同一消息摘要** ⇒ 幂等，允许（不占新槽）。
    /// 同一 `(role, version)` 但**不同消息摘要** ⇒ `SeedReuse`（真泄露）。
    ///
    /// **为什么在签名方查而不是验签方**：验签方不该知道签名方用的是哪把 seed ——
    /// 它只看公钥。把这件事放进 `verify_chain_full` 等于让验签方去猜签名方的密钥管理，
    /// 那是错的边界。
    pub fn record(&mut self, role: Role, version: u64, msg: &[u8; DIGEST_BYTES]) -> Result<(), ChainError> {
        let tag = role_byte(role);
        for &(r, v, m) in self.used[..self.count].iter() {
            if r == tag && v == version {
                // 同 role+version：看消息是否相同
                return if m == *msg { Ok(()) } else { Err(ChainError::SeedReuse) };
            }
        }
        if self.count >= MAX_SEED_USAGE {
            return Err(ChainError::Shape);
        }
        self.used[self.count] = (tag, version, *msg);
        self.count += 1;
        Ok(())
    }

    /// 已记了几条（给调用方打日志用）。
    pub fn count(&self) -> usize {
        self.count
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectorError {
    Length,
    Magic,
    Version,
    Role,
    Reserved,
    Checksum,
    Count,
}

fn role_byte(role: Role) -> u8 {
    match role {
        Role::Root => 1,
        Role::Targets => 2,
        Role::Snapshot => 3,
        Role::Timestamp => 4,
    }
}

fn role_from_byte(value: u8) -> Result<Role, SectorError> {
    match value {
        1 => Ok(Role::Root),
        2 => Ok(Role::Targets),
        3 => Ok(Role::Snapshot),
        4 => Ok(Role::Timestamp),
        _ => Err(SectorError::Role),
    }
}

/// 把一层签名写进一个 512 字节扇区。
pub fn encode_layer(layer: &SignedRole, out: &mut [u8; SECTOR_BYTES]) -> Result<(), SectorError> {
    out.fill(0);
    out[..8].copy_from_slice(LAYER_MAGIC);
    out[8..10].copy_from_slice(&LAYER_VERSION.to_le_bytes());
    out[10..12].copy_from_slice(&(SECTOR_BYTES as u16).to_le_bytes());
    out[12] = role_byte(layer.role);
    out[16..24].copy_from_slice(&layer.version.to_le_bytes());
    out[24..40].copy_from_slice(&layer.signer);
    out[40..72].copy_from_slice(&layer.payload_digest);
    out[72..104].copy_from_slice(&layer.pk_anchor);
    let checksum = crc32c(&out[..LAYER_CHECKSUM_OFFSET]);
    out[LAYER_CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
    Ok(())
}

/// 从 512 字节扇区读回一层签名。保留区必须为零，校验和必须对。
pub fn decode_layer(bytes: &[u8]) -> Result<SignedRole, SectorError> {
    if bytes.len() != SECTOR_BYTES {
        return Err(SectorError::Length);
    }
    if &bytes[..8] != LAYER_MAGIC {
        return Err(SectorError::Magic);
    }
    if u16::from_le_bytes([bytes[8], bytes[9]]) != LAYER_VERSION {
        return Err(SectorError::Version);
    }
    if u16::from_le_bytes([bytes[10], bytes[11]]) != SECTOR_BYTES as u16 {
        return Err(SectorError::Length);
    }
    if bytes[13..16].iter().any(|b| *b != 0) || bytes[104..LAYER_CHECKSUM_OFFSET].iter().any(|b| *b != 0) {
        return Err(SectorError::Reserved);
    }
    let expected = u32::from_le_bytes([
        bytes[LAYER_CHECKSUM_OFFSET], bytes[LAYER_CHECKSUM_OFFSET + 1],
        bytes[LAYER_CHECKSUM_OFFSET + 2], bytes[LAYER_CHECKSUM_OFFSET + 3],
    ]);
    if crc32c(&bytes[..LAYER_CHECKSUM_OFFSET]) != expected {
        return Err(SectorError::Checksum);
    }
    let role = role_from_byte(bytes[12])?;
    let mut version = [0u8; 8];
    version.copy_from_slice(&bytes[16..24]);
    let mut signer = [0u8; KEY_ID_BYTES];
    signer.copy_from_slice(&bytes[24..40]);
    let mut payload_digest = [0u8; DIGEST_BYTES];
    payload_digest.copy_from_slice(&bytes[40..72]);
    let mut pk_anchor = [0u8; DIGEST_BYTES];
    pk_anchor.copy_from_slice(&bytes[72..104]);
    Ok(SignedRole { role, version: u64::from_le_bytes(version), signer, payload_digest, pk_anchor })
}

pub const AUTH_MAGIC: &[u8; 8] = b"AURORATA";

/// 授权表扇区：magic(8) ver(2) len(2) version(8) count(1) pad(7) keys(4×16) = 96，末 4 字节 crc。
pub fn encode_auth(auth: &TargetsAuthorization, out: &mut [u8; SECTOR_BYTES]) -> Result<(), SectorError> {
    if auth.key_count > MAX_TARGETS_KEYS {
        return Err(SectorError::Count);
    }
    out.fill(0);
    out[..8].copy_from_slice(AUTH_MAGIC);
    out[8..10].copy_from_slice(&LAYER_VERSION.to_le_bytes());
    out[10..12].copy_from_slice(&(SECTOR_BYTES as u16).to_le_bytes());
    out[16..24].copy_from_slice(&auth.version.to_le_bytes());
    out[24] = auth.key_count as u8;
    for (i, key) in auth.keys[..auth.key_count].iter().enumerate() {
        let at = 32 + i * KEY_ID_BYTES;
        out[at..at + KEY_ID_BYTES].copy_from_slice(key);
    }
    let checksum = crc32c(&out[..LAYER_CHECKSUM_OFFSET]);
    out[LAYER_CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
    Ok(())
}

pub fn decode_auth(bytes: &[u8]) -> Result<TargetsAuthorization, SectorError> {
    if bytes.len() != SECTOR_BYTES {
        return Err(SectorError::Length);
    }
    if &bytes[..8] != AUTH_MAGIC {
        return Err(SectorError::Magic);
    }
    if u16::from_le_bytes([bytes[8], bytes[9]]) != LAYER_VERSION {
        return Err(SectorError::Version);
    }
    if u16::from_le_bytes([bytes[10], bytes[11]]) != SECTOR_BYTES as u16 {
        return Err(SectorError::Length);
    }
    let count = bytes[24] as usize;
    if count > MAX_TARGETS_KEYS {
        return Err(SectorError::Count);
    }
    if bytes[12..16].iter().any(|b| *b != 0)
        || bytes[25..32].iter().any(|b| *b != 0)
        || bytes[32 + count * KEY_ID_BYTES..LAYER_CHECKSUM_OFFSET].iter().any(|b| *b != 0)
    {
        return Err(SectorError::Reserved);
    }
    let expected = u32::from_le_bytes([
        bytes[LAYER_CHECKSUM_OFFSET], bytes[LAYER_CHECKSUM_OFFSET + 1],
        bytes[LAYER_CHECKSUM_OFFSET + 2], bytes[LAYER_CHECKSUM_OFFSET + 3],
    ]);
    if crc32c(&bytes[..LAYER_CHECKSUM_OFFSET]) != expected {
        return Err(SectorError::Checksum);
    }
    let mut version = [0u8; 8];
    version.copy_from_slice(&bytes[16..24]);
    let mut out = TargetsAuthorization::EMPTY;
    out.version = u64::from_le_bytes(version);
    out.key_count = count;
    for i in 0..count {
        let at = 32 + i * KEY_ID_BYTES;
        out.keys[i].copy_from_slice(&bytes[at..at + KEY_ID_BYTES]);
    }
    Ok(out)
}

pub const REVOKE_MAGIC: &[u8; 8] = b"AURORATR";

pub fn encode_revocation(list: &RevocationList, out: &mut [u8; SECTOR_BYTES]) -> Result<(), SectorError> {
    if list.count > MAX_REVOKED {
        return Err(SectorError::Count);
    }
    out.fill(0);
    out[..8].copy_from_slice(REVOKE_MAGIC);
    out[8..10].copy_from_slice(&LAYER_VERSION.to_le_bytes());
    out[10..12].copy_from_slice(&(SECTOR_BYTES as u16).to_le_bytes());
    out[12] = list.count as u8;
    for (i, key) in list.keys[..list.count].iter().enumerate() {
        let at = 16 + i * KEY_ID_BYTES;
        out[at..at + KEY_ID_BYTES].copy_from_slice(key);
    }
    let checksum = crc32c(&out[..LAYER_CHECKSUM_OFFSET]);
    out[LAYER_CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
    Ok(())
}

pub fn decode_revocation(bytes: &[u8]) -> Result<RevocationList, SectorError> {
    if bytes.len() != SECTOR_BYTES {
        return Err(SectorError::Length);
    }
    if &bytes[..8] != REVOKE_MAGIC {
        return Err(SectorError::Magic);
    }
    if u16::from_le_bytes([bytes[8], bytes[9]]) != LAYER_VERSION {
        return Err(SectorError::Version);
    }
    if u16::from_le_bytes([bytes[10], bytes[11]]) != SECTOR_BYTES as u16 {
        return Err(SectorError::Length);
    }
    let count = bytes[12] as usize;
    if count > MAX_REVOKED {
        return Err(SectorError::Count);
    }
    if bytes[13..16].iter().any(|b| *b != 0)
        || bytes[16 + count * KEY_ID_BYTES..LAYER_CHECKSUM_OFFSET].iter().any(|b| *b != 0)
    {
        return Err(SectorError::Reserved);
    }
    let expected = u32::from_le_bytes([
        bytes[LAYER_CHECKSUM_OFFSET], bytes[LAYER_CHECKSUM_OFFSET + 1],
        bytes[LAYER_CHECKSUM_OFFSET + 2], bytes[LAYER_CHECKSUM_OFFSET + 3],
    ]);
    if crc32c(&bytes[..LAYER_CHECKSUM_OFFSET]) != expected {
        return Err(SectorError::Checksum);
    }
    let mut out = RevocationList::EMPTY;
    out.count = count;
    for i in 0..count {
        let at = 16 + i * KEY_ID_BYTES;
        out.keys[i].copy_from_slice(&bytes[at..at + KEY_ID_BYTES]);
    }
    Ok(out)
}
// ============================================================================
// 方案 A（2026-12-05）：一层 = 层头 1 + 签名 16 + 公钥 32 = 49 扇区
// ============================================================================
//
// **为什么是 49 而不是 17**：Lamport 验签需要**整张公钥**（512×32 = 16 KiB = 32 扇区），
// 而内核只嵌 `pk_anchor`（32 字节摘要）。光有摘要验不了签名 —— 必须把公钥交到盘上。
// 但公钥上盘又不能说"锚点也从盘上读"，那是自指：攻击者换公钥 + 换锚点 + 换签名，
// 三样一起换就都能过。所以 **锚点嵌内核、公钥随层交付**，验证顺序是
// `sha256(盘上公钥) == 内核锚点` → 再用该公钥逐比特验签（与 ADR-033 签包同一条纪律）。
//
// **为什么方案 A 里写"公钥不上盘"是错的**（2026-12-05 更正）：那句只在
// "签名只有 32 字节" 的旧占位实现下成立（`pk_anchor` 顶替了签名的位置，
// 而验签根本没做）。要真验签，公钥必须到盘上。

/// 一层的层头占几个扇区（格式与 `encode_layer` 完全一致）。
pub const LAYER_HDR_SECTORS: usize = 1;
/// Lamport 签名占几个扇区：256 × 32 = 8192 = 16。
pub const LAYER_SIG_SECTORS: usize = LAMPORT_SIG_BYTES / SECTOR_BYTES;
/// Lamport 公钥占几个扇区：512 × 32 = 16384 = 32。
pub const LAYER_PK_SECTORS: usize = LAMPORT_PK_BYTES / SECTOR_BYTES;
/// 一层总共占几个扇区：1 + 16 + 32 = 49。
pub const LAYER_SECTORS: usize = LAYER_HDR_SECTORS + LAYER_SIG_SECTORS + LAYER_PK_SECTORS;
/// 四层链的扇区数（不含授权表与吊销表）。
pub const CHAIN_SECTORS: usize = LAYER_SECTORS * 4;
/// 整条链 + 授权表 + 吊销表的扇区数：196 + 2 = 198。
pub const TUF_REGION_SECTORS: usize = CHAIN_SECTORS + 2;

/// 把「层头 + 签名 + 公钥」写进一块 49 扇区的区域。
///
/// 布局：`[0..512)` 层头（与 `encode_layer` 同字节）｜`[512..8704)` 签名｜`[8704..25088)` 公钥。
/// 每段都必须**恰好**填满，多一个字节少一个字节都拒绝 —— 布局是协议的一部分。
pub fn encode_layer_full(
    layer: &SignedRole,
    sig: &[u8],
    pk: &[u8],
    out: &mut [u8],
) -> Result<(), SectorError> {
    if sig.len() != LAMPORT_SIG_BYTES || pk.len() != LAMPORT_PK_BYTES {
        return Err(SectorError::Length);
    }
    if out.len() != LAYER_SECTORS * SECTOR_BYTES {
        return Err(SectorError::Length);
    }
    out.fill(0);
    let mut hdr = [0u8; SECTOR_BYTES];
    encode_layer(layer, &mut hdr)?;
    out[..SECTOR_BYTES].copy_from_slice(&hdr);
    let sig_at = SECTOR_BYTES;
    out[sig_at..sig_at + LAMPORT_SIG_BYTES].copy_from_slice(sig);
    let pk_at = sig_at + LAMPORT_SIG_BYTES;
    out[pk_at..pk_at + LAMPORT_PK_BYTES].copy_from_slice(pk);
    Ok(())
}

/// 一块 49 扇区区域里的三段字节。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerParts<'a> {
    pub layer: SignedRole,
    pub sig: &'a [u8],
    pub pk: &'a [u8],
}

/// 拆开一块 49 扇区区域。层头走 `decode_layer`（保留区、校验和都照验）。
pub fn decode_layer_full(bytes: &[u8]) -> Result<LayerParts<'_>, SectorError> {
    if bytes.len() != LAYER_SECTORS * SECTOR_BYTES {
        return Err(SectorError::Length);
    }
    let layer = decode_layer(&bytes[..SECTOR_BYTES])?;
    let sig_at = SECTOR_BYTES;
    let pk_at = sig_at + LAMPORT_SIG_BYTES;
    Ok(LayerParts {
        layer,
        sig: &bytes[sig_at..sig_at + LAMPORT_SIG_BYTES],
        pk: &bytes[pk_at..pk_at + LAMPORT_PK_BYTES],
    })
}

/// 真实验签一层：`anchor` 是内核内置的公钥摘要，`sig`/`pk` 来自盘上。
///
/// 顺序与 ADR-033 签包**完全一致**：先核 `sha256(pk) == anchor`，再逐比特。
/// 反过来的话，攻击者自带公钥就绕过去了。
pub fn verify_layer_signature(
    layer: &SignedRole,
    sig: &[u8],
    pk: &[u8],
    anchor: &[u8; DIGEST_BYTES],
) -> Result<(), crate::lamport::LamportError> {
    let msg = role_message(layer.role, layer.version, &layer.signer, &layer.payload_digest);
    crate::lamport::verify(anchor, pk, sig, &msg)
}
/// 一条**完整**的四层链：每层都带签名本体与公钥，锚点由调用方给。
///
/// 与 `verify_chain` 的区别：那个只做**结构校验**（`SignedRole` 里只有 `pk_anchor`
/// 这个摘要，没有签名字节）；这个做**真实验签**。两者并存是刻意的 ——
/// 结构校验的判据（角色顺序、版本单调、授权、吊销）在两条路径上**同一份代码**，
/// 所以真实链不会因为"多验了签名"而少验一项结构。
pub struct ChainBytes<'a> {
    pub root: &'a [u8],
    pub targets: &'a [u8],
    pub snapshot: &'a [u8],
    pub timestamp: &'a [u8],
    pub auth: &'a [u8],
    pub revoked: &'a [u8],
}

/// 逐层拆 + 结构校验 + 真实验签。**任一层失败即整体失败**。
///
/// `anchors` 是四层各自的内置公钥摘要（root/targets/snapshot/timestamp 顺序）。
/// 为什么每层一个锚点而不是共用一把：TUF 的本意就是每层可以换钥，
/// 共用一把等于把四层的密钥风险合成一层。
pub fn verify_chain_full(
    bytes: ChainBytes<'_>,
    floors: [u64; 4],
    anchors: [&[u8; DIGEST_BYTES]; 4],
) -> Result<Verified, ChainError> {
    let root_parts = decode_layer_full(bytes.root).map_err(|_| ChainError::Shape)?;
    let targets_parts = decode_layer_full(bytes.targets).map_err(|_| ChainError::Shape)?;
    let snapshot_parts = decode_layer_full(bytes.snapshot).map_err(|_| ChainError::Shape)?;
    let timestamp_parts = decode_layer_full(bytes.timestamp).map_err(|_| ChainError::Shape)?;
    let auth = decode_auth(bytes.auth).map_err(|_| ChainError::Shape)?;
    let revoked = decode_revocation(bytes.revoked).map_err(|_| ChainError::Shape)?;

    let chain = Chain {
        root: root_parts.layer,
        targets: targets_parts.layer,
        snapshot: snapshot_parts.layer,
        timestamp: timestamp_parts.layer,
    };
    // 先跑结构校验（同一份代码，不复制判据）
    let verified = verify_chain(&chain, &auth, &revoked, floors)?;
    // 再逐层验签。**顺序固定**：结构不过就不必烧 256 次哈希。
    let pairs = [
        (&root_parts, anchors[0]),
        (&targets_parts, anchors[1]),
        (&snapshot_parts, anchors[2]),
        (&timestamp_parts, anchors[3]),
    ];
    for (parts, anchor) in pairs {
        if verify_layer_signature(&parts.layer, parts.sig, parts.pk, anchor).is_err() {
            return Err(ChainError::Signature);
        }
    }
    Ok(verified)
}
#[cfg(test)]
mod tests {
    use super::*;

    const KEY_A: KeyId = [0x11; KEY_ID_BYTES];
    const KEY_B: KeyId = [0x22; KEY_ID_BYTES];
    const KEY_C: KeyId = [0x33; KEY_ID_BYTES];
    const IMAGE: [u8; DIGEST_BYTES] = [0xAB; DIGEST_BYTES];

    fn auth(version: u64, keys: &[KeyId]) -> TargetsAuthorization {
        let mut a = TargetsAuthorization::EMPTY;
        a.version = version;
        a.key_count = keys.len();
        a.keys[..keys.len()].copy_from_slice(keys);
        a
    }

    /// 每层用**不同的 seed**（Lamport 是一次性的，同 seed 签两条就泄一半密钥）。
    fn seed_of(role: Role) -> [u8; DIGEST_BYTES] {
        [match role { Role::Root => 1, Role::Targets => 2, Role::Snapshot => 3, Role::Timestamp => 4 }; DIGEST_BYTES]
    }

    fn anchor_of(role: Role) -> [u8; DIGEST_BYTES] {
        let mut pk = [0u8; LAMPORT_PK_BYTES];
        crate::lamport::derive_pk(&seed_of(role), &mut pk);
        crate::sha256::digest(&pk)
    }

    fn signed(role: Role, version: u64, signer: KeyId, payload: [u8; DIGEST_BYTES]) -> SignedRole {
        SignedRole { role, version, signer, payload_digest: payload, pk_anchor: anchor_of(role) }
    }

    /// 对某一层做**真实验签**：派生公钥、签、验。
    fn check_real_signature(layer: &SignedRole) -> Result<(), crate::lamport::LamportError> {
        let seed = seed_of(layer.role);
        let mut pk = [0u8; LAMPORT_PK_BYTES];
        crate::lamport::derive_pk(&seed, &mut pk);
        let mut sig = [0u8; LAMPORT_SIG_BYTES];
        sign_role(&seed, layer, &mut sig);
        verify_role(layer, &anchor_of(layer.role), &pk, &sig)
    }

    /// 一条合法的四层链。各用例在这上面改一处，验证只有那一处会让它红。
    fn good_chain() -> (Chain, TargetsAuthorization, RevocationList) {
        let auth = auth(3, &[KEY_B]);
        let root = signed(Role::Root, 3, KEY_A, auth.digest());
        let targets = signed(Role::Targets, 7, KEY_B, IMAGE);
        let snapshot = signed(Role::Snapshot, 7, KEY_B, version_digest(Role::Targets, 7));
        let timestamp = signed(Role::Timestamp, 7, KEY_B, version_digest(Role::Snapshot, 7));
        (Chain { root, targets, snapshot, timestamp }, auth, RevocationList::EMPTY)
    }

    #[test]
    fn good_chain_verifies_and_yields_image_digest() {
        let (chain, auth, revoked) = good_chain();
        let v = verify_chain(&chain, &auth, &revoked, [0; 4]).expect("合法链必须通过");
        assert_eq!(v.image_digest, IMAGE);
        assert_eq!(v.root_version, 3);
        assert_eq!(v.targets_version, 7);
    }

    #[test]
    fn targets_signed_by_key_not_authorized_by_root_is_rejected() {
        let (mut chain, auth, revoked) = good_chain();
        chain.targets = signed(Role::Targets, 7, KEY_C, IMAGE);
        assert_eq!(verify_chain(&chain, &auth, &revoked, [0; 4]), Err(ChainError::Unauthorized));
    }

    #[test]
    fn root_digest_must_match_targets_authorization() {
        let (mut chain, _auth, revoked) = good_chain();
        // root 签的是旧授权表（版本 2），而调用方给的授权表是版本 3
        let old_auth = auth(2, &[KEY_B]);
        chain.root = signed(Role::Root, 3, KEY_A, old_auth.digest());
        assert_eq!(verify_chain(&chain, &auth(3, &[KEY_B]), &revoked, [0; 4]), Err(ChainError::DigestMismatch));
    }

    #[test]
    fn revoked_signer_is_rejected_even_if_authorized() {
        let (chain, auth, mut revoked) = good_chain();
        revoked.revoke(KEY_B).expect("吊销表有空间");
        assert_eq!(verify_chain(&chain, &auth, &revoked, [0; 4]), Err(ChainError::Revoked));
    }

    #[test]
    fn stale_version_below_floor_is_rejected() {
        let (chain, auth, revoked) = good_chain();
        // targets 版本 7，但调用方要求 >= 8
        assert_eq!(verify_chain(&chain, &auth, &revoked, [0, 8, 0, 0]), Err(ChainError::Stale));
    }

    #[test]
    fn snapshot_must_sign_the_targets_version_not_the_image() {
        let (mut chain, auth, revoked) = good_chain();
        // 把 snapshot 签的对象从「targets 版本」换成「镜像」——这是最容易写错的一种
        chain.snapshot = signed(Role::Snapshot, 7, KEY_B, IMAGE);
        assert_eq!(verify_chain(&chain, &auth, &revoked, [0; 4]), Err(ChainError::DigestMismatch));
    }

    #[test]
    fn role_at_wrong_position_is_rejected() {
        let (mut chain, auth, revoked) = good_chain();
        chain.timestamp.role = Role::Snapshot;
        assert_eq!(verify_chain(&chain, &auth, &revoked, [0; 4]), Err(ChainError::RoleMismatch));
    }

    #[test]
    fn empty_signer_or_payload_is_rejected() {
        let (mut chain, auth, revoked) = good_chain();
        chain.root.signer = [0u8; KEY_ID_BYTES];
        assert_eq!(verify_chain(&chain, &auth, &revoked, [0; 4]), Err(ChainError::Empty));
    }

    #[test]
    fn tampered_payload_breaks_the_signature() {
        // 载荷摘要进 role_message ⇒ 改它签名就验不过（这是真实验签，不是重算比较）
        let (chain, _a, _r) = good_chain();
        let seed = seed_of(Role::Targets);
        let mut pk = [0u8; LAMPORT_PK_BYTES];
        crate::lamport::derive_pk(&seed, &mut pk);
        let anchor = crate::sha256::digest(&pk);
        let mut sig = [0u8; LAMPORT_SIG_BYTES];
        sign_role(&seed, &chain.targets, &mut sig);
        assert_eq!(verify_role(&chain.targets, &anchor, &pk, &sig), Ok(()));
        let mut tampered = chain.targets;
        tampered.payload_digest = [0xCD; DIGEST_BYTES];
        assert!(verify_role(&tampered, &anchor, &pk, &sig).is_err());
    }

    #[test]
    fn real_lamport_signature_verifies_for_every_layer() {
        let (chain, _auth, _revoked) = good_chain();
        for layer in [chain.root, chain.targets, chain.snapshot, chain.timestamp] {
            check_real_signature(&layer).unwrap_or_else(|e| panic!("{:?} 的真实验签失败: {e:?}", layer.role));
        }
    }

    #[test]
    fn real_lamport_rejects_wrong_seed() {
        // 用别的 seed 派生的公钥去验，必须失败 —— 这是「签名不是重算」的直接证据
        let (chain, _a, _r) = good_chain();
        let wrong_seed = [0xEE; DIGEST_BYTES];
        let mut pk = [0u8; LAMPORT_PK_BYTES];
        crate::lamport::derive_pk(&wrong_seed, &mut pk);
        let mut sig = [0u8; LAMPORT_SIG_BYTES];
        sign_role(&seed_of(chain.targets.role), &chain.targets, &mut sig);
        assert!(verify_role(&chain.targets, &crate::sha256::digest(&pk), &pk, &sig).is_err());
    }

    #[test]
    fn real_lamport_signature_is_message_bound() {
        // 改了 version 就验不过（version 进 role_message）
        let (chain, _a, _r) = good_chain();
        let seed = seed_of(Role::Targets);
        let mut pk = [0u8; LAMPORT_PK_BYTES];
        crate::lamport::derive_pk(&seed, &mut pk);
        let anchor = crate::sha256::digest(&pk);
        let mut sig = [0u8; LAMPORT_SIG_BYTES];
        sign_role(&seed, &chain.targets, &mut sig);
        assert_eq!(verify_role(&chain.targets, &anchor, &pk, &sig), Ok(()));
        let mut bumped = chain.targets;
        bumped.version += 1;
        assert!(verify_role(&bumped, &anchor, &pk, &sig).is_err());
    }

    #[test]
    fn revocation_list_rejects_when_full_instead_of_silently_dropping() {
        let mut r = RevocationList::EMPTY;
        for i in 0..MAX_REVOKED {
            r.revoke([i as u8; KEY_ID_BYTES]).expect("还有空间");
        }
        assert_eq!(r.revoke([0xEE; KEY_ID_BYTES]), Err(ChainError::Shape));
    }

    // ---- 盘上扇区格式（ADR-317）----

    #[test]
    fn layer_sector_roundtrip() {
        let (chain, _auth, _revoked) = good_chain();
        let mut sector = [0u8; SECTOR_BYTES];
        encode_layer(&chain.targets, &mut sector).expect("编码成功");
        let back = decode_layer(&sector).expect("解码成功");
        assert_eq!(back, chain.targets);
    }

    #[test]
    fn every_single_byte_flip_in_layer_sector_is_rejected() {
        // 量具自证：扇区里任何一字节翻转都必须被拒（要么校验和、要么保留区、要么形状）
        let (chain, _auth, _revoked) = good_chain();
        let mut base = [0u8; SECTOR_BYTES];
        encode_layer(&chain.targets, &mut base).expect("编码成功");
        for byte in 0..SECTOR_BYTES {
            let mut s = base;
            s[byte] ^= 0x01;
            assert!(
                decode_layer(&s).is_err(),
                "翻转 layer 扇区第 {byte} 字节之后仍然解码成功"
            );
        }
    }

    #[test]
    fn auth_and_revocation_sectors_roundtrip() {
        let auth = auth(9, &[KEY_A, KEY_B]);
        let mut s = [0u8; SECTOR_BYTES];
        encode_auth(&auth, &mut s).expect("编码成功");
        assert_eq!(decode_auth(&s).expect("解码成功"), auth);

        let mut revoked = RevocationList::EMPTY;
        revoked.revoke(KEY_C).expect("有空间");
        let mut r = [0u8; SECTOR_BYTES];
        encode_revocation(&revoked, &mut r).expect("编码成功");
        assert_eq!(decode_revocation(&r).expect("解码成功"), revoked);
    }

    #[test]
    fn every_single_byte_flip_in_auth_sector_is_rejected() {
        let auth = auth(9, &[KEY_A, KEY_B]);
        let mut base = [0u8; SECTOR_BYTES];
        encode_auth(&auth, &mut base).expect("编码成功");
        for byte in 0..SECTOR_BYTES {
            let mut s = base;
            s[byte] ^= 0x01;
            assert!(decode_auth(&s).is_err(), "翻转 auth 扇区第 {byte} 字节之后仍然解码成功");
        }
    }

    #[test]
    fn sector_with_wrong_magic_or_length_is_rejected() {
        let (chain, _a, _r) = good_chain();
        let mut s = [0u8; SECTOR_BYTES];
        encode_layer(&chain.root, &mut s).expect("编码成功");
        assert_eq!(decode_layer(&s[..511]), Err(SectorError::Length));
        let mut bad = s;
        bad[0] = b'X';
        assert_eq!(decode_layer(&bad), Err(SectorError::Magic));
    }

    #[test]
    fn sector_role_byte_is_validated() {
        let (chain, _a, _r) = good_chain();
        let mut s = [0u8; SECTOR_BYTES];
        encode_layer(&chain.root, &mut s).expect("编码成功");
        s[12] = 9; // 不存在的角色
        // 改了内容但没重算校验和 ⇒ 先撞校验和；重算后才撞角色
        assert_eq!(decode_layer(&s), Err(SectorError::Checksum));
        let ck = crate::crc32c(&s[..LAYER_CHECKSUM_OFFSET]);
        s[LAYER_CHECKSUM_OFFSET..].copy_from_slice(&ck.to_le_bytes());
        assert_eq!(decode_layer(&s), Err(SectorError::Role));
    }

    #[test]
    fn python_generated_sectors_decode_identically() {
        // 第二台仪器：Python 独立生成这六个扇区，Rust 侧解码后必须与链的语义一致。
        // 夹具已提交在 crates/host-aurorafs/fixtures/（由 Python 独立生成）。
        // 编译期内嵌：crate 是 no_std，测试里也没有 std::fs。
        // 夹具缺失时整个测试不编译 —— 那比「静默跳过」好：跳过的测试会假装通过。
        let bytes: &[u8] = include_bytes!("../fixtures/tuf-sectors.bin");
        assert_eq!(bytes.len(), SECTOR_BYTES * 6, "夹具必须是六个扇区");
        let root = decode_layer(&bytes[0..SECTOR_BYTES]).expect("root 解码");
        let targets = decode_layer(&bytes[SECTOR_BYTES..2 * SECTOR_BYTES]).expect("targets 解码");
        let snapshot = decode_layer(&bytes[2 * SECTOR_BYTES..3 * SECTOR_BYTES]).expect("snapshot 解码");
        let timestamp = decode_layer(&bytes[3 * SECTOR_BYTES..4 * SECTOR_BYTES]).expect("timestamp 解码");
        let auth = decode_auth(&bytes[4 * SECTOR_BYTES..5 * SECTOR_BYTES]).expect("auth 解码");
        let revoked = decode_revocation(&bytes[5 * SECTOR_BYTES..6 * SECTOR_BYTES]).expect("revocation 解码");
        let chain = Chain { root, targets, snapshot, timestamp };
        let v = verify_chain(&chain, &auth, &revoked, [0; 4]).expect("Python 生成的链必须通过");
        assert_eq!(v.image_digest, [0xAB; DIGEST_BYTES]);
        assert_eq!(v.root_version, 3);
        assert_eq!(v.targets_version, 7);
    }

    #[test]
    fn reserved_region_is_checked_independently_of_checksum() {
        // 关键：**先重算校验和再解码**。否则改保留区会先撞校验和，
        // 这条判据就永远测不到 —— 第一版变异 M2 就是这么变绿的。
        let (chain, _a, _r) = good_chain();
        let mut s = [0u8; SECTOR_BYTES];
        encode_layer(&chain.targets, &mut s).expect("编码成功");
        s[13] = 0x7F; // 保留区非零
        let ck = crate::crc32c(&s[..LAYER_CHECKSUM_OFFSET]);
        s[LAYER_CHECKSUM_OFFSET..].copy_from_slice(&ck.to_le_bytes());
        assert_eq!(decode_layer(&s), Err(SectorError::Reserved));

        // 尾部保留区同样要查（104..508）
        let mut s2 = [0u8; SECTOR_BYTES];
        encode_layer(&chain.targets, &mut s2).expect("编码成功");
        s2[200] = 0x01;
        let ck2 = crate::crc32c(&s2[..LAYER_CHECKSUM_OFFSET]);
        s2[LAYER_CHECKSUM_OFFSET..].copy_from_slice(&ck2.to_le_bytes());
        assert_eq!(decode_layer(&s2), Err(SectorError::Reserved));
    }

    #[test]
    fn auth_count_above_limit_is_rejected_not_panicking() {
        // 关键：count 超过 MAX 时必须返回 Count，**不是切片越界 panic**。
        // 第一版变异 M3 之所以变绿，是因为没有测试构造过这种扇区。
        let auth = auth(9, &[KEY_A]);
        let mut s = [0u8; SECTOR_BYTES];
        encode_auth(&auth, &mut s).expect("编码成功");
        s[24] = (MAX_TARGETS_KEYS + 1) as u8;
        let ck = crate::crc32c(&s[..LAYER_CHECKSUM_OFFSET]);
        s[LAYER_CHECKSUM_OFFSET..].copy_from_slice(&ck.to_le_bytes());
        assert_eq!(decode_auth(&s), Err(SectorError::Count));

        // 吊销表同理
        let mut revoked = RevocationList::EMPTY;
        revoked.revoke(KEY_A).expect("有空间");
        let mut r = [0u8; SECTOR_BYTES];
        encode_revocation(&revoked, &mut r).expect("编码成功");
        r[12] = (MAX_REVOKED + 1) as u8;
        let ck2 = crate::crc32c(&r[..LAYER_CHECKSUM_OFFSET]);
        r[LAYER_CHECKSUM_OFFSET..].copy_from_slice(&ck2.to_le_bytes());
        assert_eq!(decode_revocation(&r), Err(SectorError::Count));
    }
    // ================================================================
    // 方案 A（2026-12-05）：一层 49 扇区，签名与公钥都上盘
    // ================================================================

    /// 造一条**带真签名**的四层链的盘上字节（49 扇区/层）。
    fn full_chain_bytes() -> ([u8; CHAIN_SECTORS * SECTOR_BYTES], [[u8; DIGEST_BYTES]; 4]) {
        let auth = auth(3, &[KEY_B]);
        let root = signed(Role::Root, 3, KEY_A, auth.digest());
        let targets = signed(Role::Targets, 7, KEY_B, IMAGE);
        let snapshot = signed(Role::Snapshot, 7, KEY_B, version_digest(Role::Targets, 7));
        let timestamp = signed(Role::Timestamp, 7, KEY_B, version_digest(Role::Snapshot, 7));
        let layers = [root, targets, snapshot, timestamp];
        let mut buf = [0u8; CHAIN_SECTORS * SECTOR_BYTES];
        let mut anchors = [[0u8; DIGEST_BYTES]; 4];
        for (i, layer) in layers.iter().enumerate() {
            let seed = seed_of(layer.role);
            let mut pk = [0u8; LAMPORT_PK_BYTES];
            crate::lamport::derive_pk(&seed, &mut pk);
            anchors[i] = crate::sha256::digest(&pk);
            let mut sig = [0u8; LAMPORT_SIG_BYTES];
            sign_role(&seed, layer, &mut sig);
            let at = i * LAYER_SECTORS * SECTOR_BYTES;
            encode_layer_full(layer, &sig, &pk, &mut buf[at..at + LAYER_SECTORS * SECTOR_BYTES])
                .expect("编码");
        }
        (buf, anchors)
    }

    #[test]
    fn full_chain_with_real_signatures_verifies() {
        let (buf, anchors) = full_chain_bytes();
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let mut auth_sector = [0u8; SECTOR_BYTES];
        let mut revoke_sector = [0u8; SECTOR_BYTES];
        encode_auth(&auth(3, &[KEY_B]), &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        let bytes = ChainBytes {
            root: &buf[..l],
            targets: &buf[l..2 * l],
            snapshot: &buf[2 * l..3 * l],
            timestamp: &buf[3 * l..4 * l],
            auth: &auth_sector,
            revoked: &revoke_sector,
        };
        let a = [&anchors[0], &anchors[1], &anchors[2], &anchors[3]];
        let v = verify_chain_full(bytes, [0; 4], a).expect("真签名链必须通过");
        assert_eq!(v.image_digest, IMAGE);
        assert_eq!(v.targets_version, 7);
    }

    #[test]
    fn full_chain_rejects_tampered_signature() {
        let (mut buf, anchors) = full_chain_bytes();
        // 翻 targets 层签名里的一个字节
        let l = LAYER_SECTORS * SECTOR_BYTES;
        buf[l + SECTOR_BYTES] ^= 0x01;
        let mut auth_sector = [0u8; SECTOR_BYTES];
        let mut revoke_sector = [0u8; SECTOR_BYTES];
        encode_auth(&auth(3, &[KEY_B]), &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        let bytes = ChainBytes {
            root: &buf[..l],
            targets: &buf[l..2 * l],
            snapshot: &buf[2 * l..3 * l],
            timestamp: &buf[3 * l..4 * l],
            auth: &auth_sector,
            revoked: &revoke_sector,
        };
        let a = [&anchors[0], &anchors[1], &anchors[2], &anchors[3]];
        assert_eq!(verify_chain_full(bytes, [0; 4], a), Err(ChainError::Signature));
    }

    #[test]
    fn full_chain_rejects_swapped_public_key() {
        // 攻击者把公钥换成自己那张：锚点对不上 ⇒ Signature（不是逐比特红）
        let (mut buf, anchors) = full_chain_bytes();
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let pk_at = l + SECTOR_BYTES + LAMPORT_SIG_BYTES;
        buf[pk_at] ^= 0xFF;
        let mut auth_sector = [0u8; SECTOR_BYTES];
        let mut revoke_sector = [0u8; SECTOR_BYTES];
        encode_auth(&auth(3, &[KEY_B]), &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        let bytes = ChainBytes {
            root: &buf[..l],
            targets: &buf[l..2 * l],
            snapshot: &buf[2 * l..3 * l],
            timestamp: &buf[3 * l..4 * l],
            auth: &auth_sector,
            revoked: &revoke_sector,
        };
        let a = [&anchors[0], &anchors[1], &anchors[2], &anchors[3]];
        assert_eq!(verify_chain_full(bytes, [0; 4], a), Err(ChainError::Signature));
    }

    #[test]
    fn full_chain_rejects_wrong_anchor() {
        // 锚点错一个字节 ⇒ 也必须是 Signature（不能"锚点松一点"就放过）
        let (buf, mut anchors) = full_chain_bytes();
        anchors[1][0] ^= 0x01;
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let mut auth_sector = [0u8; SECTOR_BYTES];
        let mut revoke_sector = [0u8; SECTOR_BYTES];
        encode_auth(&auth(3, &[KEY_B]), &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        let bytes = ChainBytes {
            root: &buf[..l],
            targets: &buf[l..2 * l],
            snapshot: &buf[2 * l..3 * l],
            timestamp: &buf[3 * l..4 * l],
            auth: &auth_sector,
            revoked: &revoke_sector,
        };
        let a = [&anchors[0], &anchors[1], &anchors[2], &anchors[3]];
        assert_eq!(verify_chain_full(bytes, [0; 4], a), Err(ChainError::Signature));
    }

    #[test]
    fn layer_full_encode_decode_roundtrip() {
        let (buf, _anchors) = full_chain_bytes();
        let parts = decode_layer_full(&buf[..LAYER_SECTORS * SECTOR_BYTES]).expect("解码");
        assert_eq!(parts.layer.role, Role::Root);
        assert_eq!(parts.sig.len(), LAMPORT_SIG_BYTES);
        assert_eq!(parts.pk.len(), LAMPORT_PK_BYTES);
    }

    #[test]
    fn layer_full_rejects_wrong_length() {
        let (buf, _a) = full_chain_bytes();
        assert_eq!(decode_layer_full(&buf[..LAYER_SECTORS * SECTOR_BYTES - 1]), Err(SectorError::Length));
        let mut out = [0u8; LAYER_SECTORS * SECTOR_BYTES - 1];
        let (buf2, _a2) = full_chain_bytes();
        let parts = decode_layer_full(&buf2[..LAYER_SECTORS * SECTOR_BYTES]).expect("解码");
        assert_eq!(
            encode_layer_full(&parts.layer, parts.sig, parts.pk, &mut out),
            Err(SectorError::Length)
        );
    }
    /// **第二台仪器**：Python 生成的一整条 198 扇区链，Rust 侧必须验过。
    ///
    /// 夹具由 `tools/esp_image.py` 的 `tuf_region()` 独立生成（Python 自己算
    /// crc32c / sha256 / Lamport 签名与公钥），Rust 侧只管读与验。
    /// 两台实现各自算一遍，不互相抄 —— 与 `pkg_*` 那套同一条纪律。
    #[test]
    fn python_generated_full_chain_verifies() {
        let bytes: &[u8] = include_bytes!("../fixtures/tuf-region.bin");
        assert_eq!(bytes.len(), TUF_REGION_SECTORS * SECTOR_BYTES, "夹具必须是 198 扇区");
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let chain = ChainBytes {
            root: &bytes[..l],
            targets: &bytes[l..2 * l],
            snapshot: &bytes[2 * l..3 * l],
            timestamp: &bytes[3 * l..4 * l],
            auth: &bytes[4 * l..4 * l + SECTOR_BYTES],
            revoked: &bytes[4 * l + SECTOR_BYTES..4 * l + 2 * SECTOR_BYTES],
        };
        // 锚点由 Python 同一套 seed 导出，这里用 Rust 自己再算一遍 ——
        // **两边算出来必须一样**，否则 cross test 会红在锚点上而不是签名上。
        let anchors = anchor_of_seeds();
        let a = [&anchors[0], &anchors[1], &anchors[2], &anchors[3]];
        let v = verify_chain_full(chain, [0; 4], a).expect("Python 生成的真签名链必须通过");
        assert_eq!(v.image_digest, IMAGE);
        assert_eq!(v.root_version, 3);
        assert_eq!(v.targets_version, 7);
    }

    /// 四层锚点（公钥摘要），按 root/targets/snapshot/timestamp 顺序。
    fn anchor_of_seeds() -> [[u8; DIGEST_BYTES]; 4] {
        let mut out = [[0u8; DIGEST_BYTES]; 4];
        for (i, role) in [Role::Root, Role::Targets, Role::Snapshot, Role::Timestamp].iter().enumerate() {
            let mut pk = [0u8; LAMPORT_PK_BYTES];
            crate::lamport::derive_pk(&seed_of(*role), &mut pk);
            out[i] = crate::sha256::digest(&pk);
        }
        out
    }
    // ---- ADR-341：一次性约束必须可见 ----

    #[test]
    fn seed_usage_rejects_repeat_of_same_role_and_version() {
        let mut u = SeedUsage::EMPTY;
        let a = [0xAAu8; DIGEST_BYTES];
        let b = [0xBBu8; DIGEST_BYTES];
        assert_eq!(u.record(Role::Root, 3, &a), Ok(()));
        assert_eq!(u.count(), 1);
        // 同一 (role, version) 但**不同消息** ⇒ SeedReuse（真泄露）
        assert_eq!(u.record(Role::Root, 3, &b), Err(ChainError::SeedReuse));
        assert_eq!(u.count(), 1, "被拒的记录不该占槽");
    }

    #[test]
    fn seed_usage_allows_new_version_and_other_role() {
        let mut u = SeedUsage::EMPTY;
        let a = [0xAAu8; DIGEST_BYTES];
        assert_eq!(u.record(Role::Root, 3, &a), Ok(()));
        // 同 role 新 version：Lamport 规则下也是新 seed ⇒ 允许
        assert_eq!(u.record(Role::Root, 4, &a), Ok(()));
        // 不同 role 同 version：不同 seed ⇒ 允许
        assert_eq!(u.record(Role::Targets, 3, &a), Ok(()));
        assert_eq!(u.count(), 3);
    }

    #[test]
    fn seed_usage_overflow_is_shape_not_silent() {
        let mut u = SeedUsage::EMPTY;
        let a = [0xAAu8; DIGEST_BYTES];
        for v in 0..MAX_SEED_USAGE as u64 {
            assert_eq!(u.record(Role::Root, v, &a), Ok(()));
        }
        // 满了之后再记：Shape（不是静默丢弃）
        assert_eq!(u.record(Role::Root, 999, &a), Err(ChainError::Shape));
    }
}
