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
/// 授权表里的一条 key 记录：**KeyId + 公钥摘要**。
///
/// **为什么必须有公钥摘要**（ADR-342 决策 2，2026-12-05 修）：
/// 只记 `KeyId` 的话，它与层头里的 `pk_anchor` **毫无约束** ——
/// 而验签用的恰恰是 `pk_anchor`。于是攻击者可以：
///
/// 1. 生成自己的 keypair；
/// 2. 把公钥写到盘上；
/// 3. 把层头的 `pk_anchor` 设成 `sha256(自己的公钥)`；
/// 4. 用自己的私钥签名。
///
/// **自洽，全部通过** —— 因为没有任何东西把「授权表说谁可信」与「层头说自己是哪把公钥」绑起来。
///
/// 记上公钥摘要之后，验证必须同时满足：
/// - `authorizes(role, signer)`：这条记录的 KeyId 被授权；
/// - `sha256(盘上公钥) == 这条记录的 pk_digest`：公钥与授权表说的一致。
///
/// 攻击者要伪造第二条必须找到 SHA-256 原像。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyRef {
    /// 人读的标签（也用于结构判据里的 signer 比对）。
    pub id: KeyId,
    /// 这把 key 的公钥摘要。**验证时核的就是它。**
    pub pk_digest: [u8; DIGEST_BYTES],
}

impl KeyRef {
    pub const EMPTY: Self = Self { id: [0u8; KEY_ID_BYTES], pk_digest: [0u8; DIGEST_BYTES] };

    /// 由公钥摘要造一条记录（KeyId 取摘要前 16 字节，稳定且可复现）。
    pub fn from_pk_digest(pk_digest: [u8; DIGEST_BYTES]) -> Self {
        let mut id = [0u8; KEY_ID_BYTES];
        id.copy_from_slice(&pk_digest[..KEY_ID_BYTES]);
        Self { id, pk_digest }
    }

    /// 显式给 id（测试与「key id 与摘要无关」的旧形状用）。
    pub const fn with_id(id: KeyId, pk_digest: [u8; DIGEST_BYTES]) -> Self {
        Self { id, pk_digest }
    }
}

/// root 授权给**各角色**的 key 列表 + 版本。Root 层签的就是它的摘要。
///
/// **2026-12-05 改（ADR-342）**：原来叫 `TargetsAuthorization`，只列 targets 的 key。
/// 那意味着 snapshot 与 timestamp **没有授权链** —— 它们换钥必须改内核锚点，
/// 而锚点嵌 .rodata ⇒ 换 seed 要重编内核。
///
/// 标准 TUF 的语义是「root 授权**所有**下层角色」。现在补齐。
///
/// **按角色分槽而不是一张扁平表**：扁平表要靠「这个 key 给哪个角色」的额外标注，
/// 而标注本身可伪造。分槽后 `authorizes(role, key)` 直接查，少一处可错语义。
///
/// **每条记录带公钥摘要**（`KeyRef`）：只记 KeyId 的话，它与层头的 `pk_anchor`
/// 毫无约束，攻击者可以自带公钥 + 自带锚点自洽通过（见 `KeyRef` 的说明）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleAuthorization {
    pub version: u64,
    /// 四个角色各自的授权 key。下标 = `role_byte(role) - 1`。
    pub keys: [[KeyRef; MAX_ROLE_KEYS]; 4],
    pub counts: [usize; 4],
}

/// 每个角色最多几把 key。两把 = 「当前 + 下一把」，够做一次平滑轮换。
pub const MAX_ROLE_KEYS: usize = 2;

impl RoleAuthorization {
    pub const EMPTY: Self = Self {
        version: 0,
        keys: [[KeyRef::EMPTY; MAX_ROLE_KEYS]; 4],
        counts: [0; 4],
    };

    /// 第 `role` 个角色的槽位下标。
    #[inline]
    fn slot(role: Role) -> usize {
        usize::from(role_byte(role)) - 1
    }

    pub fn digest(&self) -> [u8; DIGEST_BYTES] {
        let mut buf = [0u8; 8 + 4 + 4 * MAX_ROLE_KEYS * (KEY_ID_BYTES + DIGEST_BYTES)];
        buf[..8].copy_from_slice(&self.version.to_le_bytes());
        for r in 0..4 {
            buf[8 + r] = self.counts[r] as u8;
        }
        for r in 0..4 {
            for i in 0..self.counts[r].min(MAX_ROLE_KEYS) {
                let at = 12 + (r * MAX_ROLE_KEYS + i) * (KEY_ID_BYTES + DIGEST_BYTES);
                buf[at..at + KEY_ID_BYTES].copy_from_slice(&self.keys[r][i].id);
                buf[at + KEY_ID_BYTES..at + KEY_ID_BYTES + DIGEST_BYTES]
                    .copy_from_slice(&self.keys[r][i].pk_digest);
            }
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

    /// 这一把 key 是否被授权**签这个角色**。
    ///
    /// **按角色查，不是全局查** —— 一个被授权签 targets 的 key，**不能**拿去签 snapshot。
    pub fn authorizes(&self, role: Role, key: &KeyId) -> bool {
        let s = Self::slot(role);
        self.keys[s][..self.counts[s].min(MAX_ROLE_KEYS)].iter().any(|k| k.id == *key)
    }

    /// 这个角色被授权的那把 key 的**公钥摘要**。
    ///
    /// 验证时用它核盘上公钥 —— 这是「授权表说谁可信」与「层头说自己是哪把公钥」之间
    /// 唯一的约束点。找不到就 `Unauthorized`。
    pub fn pk_digest_for(&self, role: Role, key: &KeyId) -> Option<[u8; DIGEST_BYTES]> {
        let s = Self::slot(role);
        self.keys[s][..self.counts[s].min(MAX_ROLE_KEYS)]
            .iter()
            .find(|k| k.id == *key)
            .map(|k| k.pk_digest)
    }

    /// 给某个角色授权一把 key。
    pub fn authorize(&mut self, role: Role, key: KeyRef) -> Result<(), ChainError> {
        let s = Self::slot(role);
        if self.counts[s] >= MAX_ROLE_KEYS {
            return Err(ChainError::Shape);
        }
        self.keys[s][self.counts[s]] = key;
        self.counts[s] += 1;
        Ok(())
    }
}

/// 每个角色最多几把 key。两把 = 「当前 + 下一把」，够做一次平滑轮换。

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
    auth: Option<&RoleAuthorization>,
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
    // **按角色授权**（ADR-342）：一个被授权签 targets 的 key，不能拿去签 snapshot。
    // root 层不查授权表 —— 它是信任根，靠锚点。
    if let Some(a) = auth {
        if !a.authorizes(expect_role, &layer.signer) {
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
/// `auth` 是 root 授权给**四个角色**的 key 列表（它自己的摘要必须等于 root 层签的那个）。
/// `floors` 是四层各自的最低可接受版本（防回滚）；传 0 表示不设限。
///
/// **ADR-342：授权链补齐。** 原来只有 targets 查授权表，snapshot 与 timestamp 是 `None`
/// —— 那意味着它们换钥必须改内核锚点。现在三层都查授权表，
/// 只有 root 靠锚点（它是信任根，本该如此）。
pub fn verify_chain(
    chain: &Chain,
    auth: &RoleAuthorization,
    revoked: &RevocationList,
    floors: [u64; 4],
) -> Result<Verified, ChainError> {
    // 1) root 签的是整张授权表的摘要。root 不查授权表 —— 它靠锚点。
    let auth_digest = auth.digest();
    check_layer(&chain.root, Role::Root, &auth_digest, None, revoked, floors[0])?;

    // 2) targets 由 root 授权给 targets 的 key 签，签的是镜像摘要
    let image_digest = chain.targets.payload_digest;
    check_layer(&chain.targets, Role::Targets, &image_digest, Some(auth), revoked, floors[1])?;

    // 3) snapshot 签的是 targets 的**版本号**摘要
    let targets_version_digest = version_digest(Role::Targets, chain.targets.version);
    check_layer(&chain.snapshot, Role::Snapshot, &targets_version_digest, Some(auth), revoked, floors[2])?;

    // 4) timestamp 签的是 snapshot 的**版本号**摘要
    let snapshot_version_digest = version_digest(Role::Snapshot, chain.snapshot.version);
    check_layer(&chain.timestamp, Role::Timestamp, &snapshot_version_digest, Some(auth), revoked, floors[3])?;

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

/// 授权表扇区：magic(8) ver(2) len(2) version(8) counts(4) + keys(4×2×48 = 384) = 412，
/// 其余填零，末 4 字节 crc32c。
///
/// **2026-12-05 改（ADR-342）**：每条记录从 `KeyId(16)` 涨到 `KeyRef(16+32=48)` ——
/// 多出来的 32 字节是**公钥摘要**。没有它，授权表与层头的 `pk_anchor` 毫无约束，
/// 攻击者可以自带公钥 + 自带锚点自洽通过。
pub const AUTH_COUNTS_OFF: usize = 24;
pub const AUTH_KEYS_OFF: usize = 28;
/// 一条记录的字节数：KeyId + 公钥摘要。
pub const AUTH_KEY_BYTES: usize = KEY_ID_BYTES + DIGEST_BYTES;
pub const AUTH_BYTES: usize = AUTH_KEYS_OFF + 4 * MAX_ROLE_KEYS * AUTH_KEY_BYTES;

pub fn encode_auth(auth: &RoleAuthorization, out: &mut [u8; SECTOR_BYTES]) -> Result<(), SectorError> {
    for r in 0..4 {
        if auth.counts[r] > MAX_ROLE_KEYS {
            return Err(SectorError::Count);
        }
    }
    if AUTH_BYTES > LAYER_CHECKSUM_OFFSET {
        return Err(SectorError::Length);
    }
    out.fill(0);
    out[..8].copy_from_slice(AUTH_MAGIC);
    out[8..10].copy_from_slice(&LAYER_VERSION.to_le_bytes());
    out[10..12].copy_from_slice(&(SECTOR_BYTES as u16).to_le_bytes());
    out[16..24].copy_from_slice(&auth.version.to_le_bytes());
    for r in 0..4 {
        out[AUTH_COUNTS_OFF + r] = auth.counts[r] as u8;
        for i in 0..auth.counts[r] {
            let at = AUTH_KEYS_OFF + (r * MAX_ROLE_KEYS + i) * AUTH_KEY_BYTES;
            out[at..at + KEY_ID_BYTES].copy_from_slice(&auth.keys[r][i].id);
            out[at + KEY_ID_BYTES..at + AUTH_KEY_BYTES]
                .copy_from_slice(&auth.keys[r][i].pk_digest);
        }
    }
    let checksum = crc32c(&out[..LAYER_CHECKSUM_OFFSET]);
    out[LAYER_CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
    Ok(())
}

pub fn decode_auth(bytes: &[u8]) -> Result<RoleAuthorization, SectorError> {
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
    let mut counts = [0usize; 4];
    for r in 0..4 {
        let c = bytes[AUTH_COUNTS_OFF + r] as usize;
        if c > MAX_ROLE_KEYS {
            return Err(SectorError::Count);
        }
        counts[r] = c;
    }
    // 保留区：12..16 与「最后一条记录之后到 crc 之前」都必须全零
    if bytes[12..16].iter().any(|b| *b != 0)
        || bytes[AUTH_BYTES..LAYER_CHECKSUM_OFFSET].iter().any(|b| *b != 0)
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
    let mut out = RoleAuthorization::EMPTY;
    out.version = u64::from_le_bytes(version);
    out.counts = counts;
    for r in 0..4 {
        for i in 0..counts[r] {
            let at = AUTH_KEYS_OFF + (r * MAX_ROLE_KEYS + i) * AUTH_KEY_BYTES;
            out.keys[r][i].id.copy_from_slice(&bytes[at..at + KEY_ID_BYTES]);
            out.keys[r][i]
                .pk_digest
                .copy_from_slice(&bytes[at + KEY_ID_BYTES..at + AUTH_KEY_BYTES]);
        }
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
/// 四层链 + 授权表 + 吊销表的扇区数：196 + 2 = 198（**不含**换根过渡区）。
pub const TUF_REGION_SECTORS: usize = CHAIN_SECTORS + 2;
/// 换根过渡区追加在 198 扇区之后，整块 TUF 区 = 198 + 49 = 247 扇区（ADR-343 决策 2）。
pub const TUF_REGION_TOTAL_SECTORS: usize = TUF_REGION_WITH_TRANSITION_SECTORS;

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
#[derive(Clone, Copy)]
pub struct ChainBytes<'a> {
    pub root: &'a [u8],
    pub targets: &'a [u8],
    pub snapshot: &'a [u8],
    pub timestamp: &'a [u8],
    pub auth: &'a [u8],
    pub revoked: &'a [u8],
}

// ============================================================================
// ADR-343 决策 2：换根过渡层（旧 root 签新 root）
// ============================================================================
//
// 布局：TUF 区在 198 扇区（链 + 授权 + 吊销）之后再加 49 扇区，
// 存一条「过渡层」（形状与 root 层完全相同：层头 + 签名 + 公钥）：
//
//   过渡层 = 新 root 的身份摘要（payload_digest = sha256(新 root 层头)）
//          + 旧 root 私钥 对该消息的签名
//          + 旧 root 公钥（16 KiB）
//
// 验证：
//   1. sha256(过渡层公钥) == 内置旧锚点 => 旧钥是真的；
//   2. 旧签名验过过渡层消息             => 旧 root 授权了新 root；
//   3. 过渡层 payload == sha256(当前 root 层头)
//      => 授权的就是这一把新 root。
//
// 当前 root 由最旧锚点直接签过时，过渡区全零（没在换根）。
// 当前 root 由较新锚点签过时，过渡区必须存在且验得过。

/// 过渡层占几个扇区（与一层同形状）。
pub const TRANSITION_SECTORS: usize = LAYER_SECTORS;
/// 过渡区在 TUF 区里的扇区偏移（紧接授权 + 吊销之后）。
pub const TRANSITION_OFFSET_SECTORS: usize = CHAIN_SECTORS + 2;
/// 带过渡区的整块 TUF 区扇区数：198 + 49 = 247。
pub const TUF_REGION_WITH_TRANSITION_SECTORS: usize = TRANSITION_OFFSET_SECTORS + TRANSITION_SECTORS;

/// 过渡区是否「不存在」（全零 = 没在换根）。
pub fn transition_is_absent(transition: &[u8]) -> bool {
    transition.len() == TRANSITION_SECTORS * SECTOR_BYTES && transition.iter().all(|b| *b == 0)
}

/// 带「旧 root 签新 root」过渡区的完整验签。
///
/// `transition` 是 TUF 区末尾的 49 扇区（全零 = 无换根）。
/// `root_anchors` 按版本从旧到新：第 0 把是最旧锚点，其余是换入的新锚点。
///
/// 判据：
/// - 当前 root 由第 0 把签过 => 过渡区必须全零（没在换根却带过渡层，拒绝）；
/// - 当前 root 由第 i>0 把签过 => 过渡区必须存在，由第 0..i-1 把中任一把验过，
///   且其 payload 等于当前 root 层头的 SHA-256（旧 root 签的就是这一把新 root）。
pub fn verify_chain_full_with_transition(
    bytes: ChainBytes<'_>,
    transition: &[u8],
    floors: [u64; 4],
    root_anchors: &[&[u8; DIGEST_BYTES]],
) -> Result<Verified, ChainError> {
    let (verified, root_parts) = verify_chain_core(bytes, floors)?;
    if root_anchors.is_empty() { return Err(ChainError::Shape); }

    // 当前 root 由哪把内置锚点直接签过；None = 不在锚点集里（跨多代）
    let direct = root_anchors.iter().position(|a| {
        verify_layer_signature(&root_parts.layer, root_parts.sig, root_parts.pk, a).is_ok()
    });

    let mut root_hdr = [0u8; SECTOR_BYTES];
    encode_layer(&root_parts.layer, &mut root_hdr).map_err(|_| ChainError::Shape)?;
    let root_hdr_digest = crate::sha256::digest(&root_hdr);

    match direct {
        Some(0) => {
            if !transition_is_absent(transition) { return Err(ChainError::Shape); }
            Ok(verified)
        }
        Some(i) => {
            if transition_is_absent(transition) { return Err(ChainError::Signature); }
            let tr = decode_layer_full(transition).map_err(|_| ChainError::Shape)?;
            let older = &root_anchors[..i];
            if !older.iter().any(|a| verify_layer_signature(&tr.layer, tr.sig, tr.pk, a).is_ok()) {
                return Err(ChainError::Signature);
            }
            if tr.layer.payload_digest != root_hdr_digest { return Err(ChainError::DigestMismatch); }
            Ok(verified)
        }
        None => {
            // 跨多代：root 不在锚点集里。必须有内置锚点签过的过渡层，
            // 且过渡层 payload 指向当前 root 层头摘要。
            if transition_is_absent(transition) { return Err(ChainError::Signature); }
            let tr = decode_layer_full(transition).map_err(|_| ChainError::Shape)?;
            if !root_anchors.iter().any(|a| verify_layer_signature(&tr.layer, tr.sig, tr.pk, a).is_ok()) {
                return Err(ChainError::Signature);
            }
            if tr.layer.payload_digest != root_hdr_digest { return Err(ChainError::DigestMismatch); }
            Ok(verified)
        }
    }
}
/// 逐层拆 + 结构校验 + 真实验签。**任一层失败即整体失败**。
///
/// `root_anchors` 是**内置锚点集合**（ADR-343：旧 + 新两把 root 公钥摘要）。
/// 其余三层的 key 从盘上的授权表来 —— 这是 ADR-342 的核心：
/// **换非 root 钥只需改授权表（盘上），不需要重编内核。**
///
/// 验证顺序（结构在前：结构不过就不必烧 256 次哈希）：
/// 1. `verify_chain` 跑结构判据（角色顺序、版本单调、**按角色授权**、吊销）；
/// 2. root 层：`sha256(盘上公钥)` 命中 `root_anchors` 中任一把 → 逐比特验原像；
/// 3. 其余三层：**`sha256(盘上公钥) == 授权表里该角色的 pk_digest`** → 逐比特验原像。
///
/// **第 3 步是这条链的安全支点**（ADR-342 决策 2）：
/// 若用层头自己的 `pk_anchor` 去核，攻击者可以自带公钥 + 自带锚点 + 自带签名，
/// 三者自洽通过 —— 而授权表里的 `pk_digest` 把「授权表说谁可信」与
/// 「盘上公钥是哪一把」绑起来，伪造它要找到 SHA-256 原像。
pub fn verify_chain_full(
    bytes: ChainBytes<'_>,
    floors: [u64; 4],
    root_anchors: &[&[u8; DIGEST_BYTES]],
) -> Result<Verified, ChainError> {
    let (verified, root_parts) = verify_chain_core(bytes, floors)?;
    if !root_anchors.iter().any(|a| {
        verify_layer_signature(&root_parts.layer, root_parts.sig, root_parts.pk, a).is_ok()
    }) { return Err(ChainError::Signature); }
    Ok(verified)
}

fn verify_chain_core(
    bytes: ChainBytes<'_>,
    floors: [u64; 4],
) -> Result<(Verified, LayerParts<'_>), ChainError> {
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

    // 其余三层：用**授权表里该角色的公钥摘要**核
    let rest: [(&LayerParts, Role); 3] = [
        (&targets_parts, Role::Targets),
        (&snapshot_parts, Role::Snapshot),
        (&timestamp_parts, Role::Timestamp),
    ];
    for (parts, role) in rest {
        let Some(want) = auth.pk_digest_for(role, &parts.layer.signer) else {
            // 结构校验已经查过 authorizes()，走到这里说明授权表与层不一致
            return Err(ChainError::Unauthorized);
        };
        // 层头自称的 pk_anchor 必须与授权表一致（否则「层头说自己是哪把公钥」没人核）
        if parts.layer.pk_anchor != want {
            return Err(ChainError::Signature);
        }
        if verify_layer_signature(&parts.layer, parts.sig, parts.pk, &want).is_err() {
            return Err(ChainError::Signature);
        }
    }
    Ok((verified, root_parts))
}

// miri 下把整组 tuf 用例关掉：它们是纯安全代码（本文件 0 处 unsafe），miri 的
// 借还/越界检查在这里没有可验的东西；而每条链要派生 512 个 Lamport 公钥格 +
// 256 位验签，SHA-256 在解释器下一分钟起步（实测 good_chain 一条 ~180 s），
// 45 条会把 CI 的 miri job 顶到 6 h 上限（12-15 起 s1 的 miri 一直超时）。
// 与 host-initramfs/host-tcp 的 props 模块同一写法：cfg(all(test, not(miri)))。
#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    const KEY_A: KeyId = [0x11; KEY_ID_BYTES];
    const KEY_B: KeyId = [0x22; KEY_ID_BYTES];
    const KEY_C: KeyId = [0x33; KEY_ID_BYTES];
    const IMAGE: [u8; DIGEST_BYTES] = [0xAB; DIGEST_BYTES];

    /// 造一张授权表：把 keys 全部授权给 targets（最常用的形状）。
    ///
    /// **ADR-342 之后 snapshot 与 timestamp 也要授权**，否则它们会 Unauthorized。
    /// 这个辅助函数刻意只授 targets —— 需要授别的角色的用例自己调 authorize()，
    /// 这样「忘了授 snapshot」会红在用例里，而不是被辅助函数掩盖。
    fn auth(version: u64, keys: &[KeyId]) -> RoleAuthorization {
        let mut a = RoleAuthorization::EMPTY;
        a.version = version;
        for k in keys {
            a.authorize(Role::Targets, KeyRef::with_id(*k, [0u8; DIGEST_BYTES])).expect("授权表有空间");
        }
        a
    }

    /// 造一张**四角色齐全**的授权表（正常链用这个）。
    fn auth_all(version: u64, targets: &[KeyId], snapshot: &[KeyId], timestamp: &[KeyId]) -> RoleAuthorization {
        // pk_digest 由 seed 导出（与层头的 pk_anchor 同源），这样 verify_chain_full 才能核过
        let mut a = RoleAuthorization::EMPTY;
        a.version = version;
        for k in targets {
            a.authorize(Role::Targets, KeyRef::with_id(*k, anchor_of(Role::Targets))).expect("空间");
        }
        for k in snapshot {
            a.authorize(Role::Snapshot, KeyRef::with_id(*k, anchor_of(Role::Snapshot))).expect("空间");
        }
        for k in timestamp {
            a.authorize(Role::Timestamp, KeyRef::with_id(*k, anchor_of(Role::Timestamp))).expect("空间");
        }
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
    fn good_chain() -> (Chain, RoleAuthorization, RevocationList) {
        // ADR-342：三个下层角色都要授权，否则 snapshot/timestamp 会 Unauthorized
        let auth = auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]);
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
        //
        // **2026-12-05 改（ADR-342）**：授权表从「只授 targets」变成「四角色分槽」，
        // 格式从 96 字节涨到 152 字节。夹具已按新格式重生成。
        //
        // 注意这个夹具仍是**六扇区**（层头各一扇区，不含签名与公钥）——
        // 它测的是 `decode_layer`/`decode_auth`/`verify_chain` 这一层（结构校验），
        // 不是方案 A 的 198 扇区全链。全链的真实验签由
        // `python_generated_full_chain_verifies` 覆盖 —— 两条各测各的，不互相顶替。
        let bytes: &[u8] = include_bytes!("../fixtures/tuf-sectors.bin");
        assert_eq!(bytes.len(), SECTOR_BYTES * 6, "夹具必须是六个扇区");
        let root = decode_layer(&bytes[0..SECTOR_BYTES]).expect("root 解码");
        let targets = decode_layer(&bytes[SECTOR_BYTES..2 * SECTOR_BYTES]).expect("targets 解码");
        let snapshot = decode_layer(&bytes[2 * SECTOR_BYTES..3 * SECTOR_BYTES]).expect("snapshot 解码");
        let timestamp = decode_layer(&bytes[3 * SECTOR_BYTES..4 * SECTOR_BYTES]).expect("timestamp 解码");
        let auth = decode_auth(&bytes[4 * SECTOR_BYTES..5 * SECTOR_BYTES]).expect("auth 解码");
        let revoked = decode_revocation(&bytes[5 * SECTOR_BYTES..6 * SECTOR_BYTES]).expect("revocation 解码");
        // ADR-342：三个下层角色都必须被授权，否则 verify_chain 会 Unauthorized
        assert!(auth.authorizes(Role::Targets, &KEY_B), "targets 未被授权");
        assert!(auth.authorizes(Role::Snapshot, &KEY_B), "snapshot 未被授权");
        assert!(auth.authorizes(Role::Timestamp, &KEY_B), "timestamp 未被授权");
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
        // ADR-342：counts 现在在偏移 24..28（四个角色各一个字节）
        s[AUTH_COUNTS_OFF] = (MAX_ROLE_KEYS + 1) as u8;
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
        // ADR-342：root 签的是**四角色授权表**的摘要，所以要按同一张表算
        let auth = auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]);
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
        encode_auth(&auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]), &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        let bytes = ChainBytes {
            root: &buf[..l],
            targets: &buf[l..2 * l],
            snapshot: &buf[2 * l..3 * l],
            timestamp: &buf[3 * l..4 * l],
            auth: &auth_sector,
            revoked: &revoke_sector,
        };
        let v = verify_chain_full(bytes, [0; 4], &[&anchors[0]]).expect("真签名链必须通过");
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
        encode_auth(&auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]), &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        let bytes = ChainBytes {
            root: &buf[..l],
            targets: &buf[l..2 * l],
            snapshot: &buf[2 * l..3 * l],
            timestamp: &buf[3 * l..4 * l],
            auth: &auth_sector,
            revoked: &revoke_sector,
        };
        assert_eq!(verify_chain_full(bytes, [0; 4], &[&anchors[0]]), Err(ChainError::Signature));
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
        encode_auth(&auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]), &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        let bytes = ChainBytes {
            root: &buf[..l],
            targets: &buf[l..2 * l],
            snapshot: &buf[2 * l..3 * l],
            timestamp: &buf[3 * l..4 * l],
            auth: &auth_sector,
            revoked: &revoke_sector,
        };
        assert_eq!(verify_chain_full(bytes, [0; 4], &[&anchors[0]]), Err(ChainError::Signature));
    }

    #[test]
    fn full_chain_rejects_wrong_anchor() {
        // 锚点错一个字节 ⇒ 必须是 Signature（不能"锚点松一点"就放过）。
        //
        // **ADR-342 之后只有 root 一个锚点**，所以要改的是 anchors[0]。
        // 改 anchors[1]（targets 的）已经没意义 —— 那个锚点不再被内核用，
        // 下层三层的公钥摘要从盘上授权表来。
        let (buf, mut anchors) = full_chain_bytes();
        anchors[0][0] ^= 0x01;
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let mut auth_sector = [0u8; SECTOR_BYTES];
        let mut revoke_sector = [0u8; SECTOR_BYTES];
        encode_auth(&auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]), &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        let bytes = ChainBytes {
            root: &buf[..l],
            targets: &buf[l..2 * l],
            snapshot: &buf[2 * l..3 * l],
            timestamp: &buf[3 * l..4 * l],
            auth: &auth_sector,
            revoked: &revoke_sector,
        };
        assert_eq!(verify_chain_full(bytes, [0; 4], &[&anchors[0]]), Err(ChainError::Signature));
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
    /// **第二台仪器**：Python 生成的一整条 247 扇区链（含换根过渡区），Rust 侧必须验过。
    ///
    /// 夹具由 `tools/esp_image.py` 的 `tuf_region()` 独立生成（Python 自己算
    /// crc32c / sha256 / Lamport 签名与公钥），Rust 侧只管读与验。
    /// 两台实现各自算一遍，不互相抄 —— 与 `pkg_*` 那套同一条纪律。
    #[test]
    fn python_generated_full_chain_verifies() {
        let bytes: &[u8] = include_bytes!("../fixtures/tuf-region.bin");
        assert_eq!(bytes.len(), TUF_REGION_TOTAL_SECTORS * SECTOR_BYTES, "夹具必须是 247 扇区");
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
        // ADR-342：内核只有 root 一个锚点；其余三层的公钥摘要从盘上授权表来
        let anchors = anchor_of_seeds();
        // ADR-343 决策 2：当前 root 由最旧锚点直接签，过渡区必须全零。
        let transition = &bytes[TUF_REGION_SECTORS * SECTOR_BYTES..];
        assert!(transition_is_absent(transition), "v1 root 直签时过渡区必须全零");
        let v = verify_chain_full_with_transition(chain, transition, [0; 4], &[&anchors[0]])
            .expect("Python 生成的真签名链必须通过");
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
    // ---- ADR-342：授权链补齐与轮换 ----

    /// **本片最关键的一格**：一个被授权签 targets 的 key，**不能**拿去签 snapshot。
    ///
    /// 这就是「按角色分槽」与「一张扁平表」的区别。扁平表要靠额外标注区分角色，
    /// 而标注本身可伪造；分槽后 `authorizes(role, key)` 直接查。
    #[test]
    fn key_authorized_for_targets_cannot_sign_snapshot() {
        // 只把 KEY_B 授权给 targets，snapshot 一把都不授
        let mut auth = RoleAuthorization::EMPTY;
        auth.version = 3;
        auth.authorize(Role::Targets, KeyRef::with_id(KEY_B, anchor_of(Role::Targets))).expect("空间");
        auth.authorize(Role::Timestamp, KeyRef::with_id(KEY_B, anchor_of(Role::Timestamp))).expect("空间");
        // snapshot **故意不授**

        let root = signed(Role::Root, 3, KEY_A, auth.digest());
        let targets = signed(Role::Targets, 7, KEY_B, IMAGE);
        let snapshot = signed(Role::Snapshot, 7, KEY_B, version_digest(Role::Targets, 7));
        let timestamp = signed(Role::Timestamp, 7, KEY_B, version_digest(Role::Snapshot, 7));
        let chain = Chain { root, targets, snapshot, timestamp };
        // KEY_B 能签 targets，但不能签 snapshot ⇒ Unauthorized
        assert_eq!(
            verify_chain(&chain, &auth, &RevocationList::EMPTY, [0; 4]),
            Err(ChainError::Unauthorized)
        );
    }

    /// 换 targets 钥：改授权表 + 重签 root + 重签 targets ⇒ 通过。
    ///
    /// **这条证明「换非 root 钥不需要改内核」** —— 内核里只有 ROOT_ANCHOR，
    /// 而这里 root 的公钥没变，只有 targets 的 KeyId 与授权表变了。
    #[test]
    fn rotating_targets_key_needs_only_auth_table_change() {
        let old_auth = auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]);
        // 换 targets 钥：KEY_B -> KEY_C
        let new_auth = auth_all(4, &[KEY_C], &[KEY_B], &[KEY_B]);
        let root = signed(Role::Root, 4, KEY_A, new_auth.digest());
        let targets = signed(Role::Targets, 8, KEY_C, IMAGE);
        let snapshot = signed(Role::Snapshot, 8, KEY_B, version_digest(Role::Targets, 8));
        let timestamp = signed(Role::Timestamp, 8, KEY_B, version_digest(Role::Snapshot, 8));
        let chain = Chain { root, targets, snapshot, timestamp };
        assert!(verify_chain(&chain, &new_auth, &RevocationList::EMPTY, [0; 4]).is_ok());
        // 旧授权表不认 KEY_C ⇒ Unauthorized
        assert_eq!(
            verify_chain(&chain, &old_auth, &RevocationList::EMPTY, [0; 4]),
            Err(ChainError::DigestMismatch),
            "旧授权表的摘要与 root 签的不同 ⇒ 先撞 DigestMismatch"
        );
    }

    /// 授权表按角色分槽：同一把 key 授给两个角色，两个都能签；但槽位不串。
    #[test]
    fn authorization_slots_do_not_leak_between_roles() {
        let mut a = RoleAuthorization::EMPTY;
        a.version = 1;
        a.authorize(Role::Targets, KeyRef::with_id(KEY_A, anchor_of(Role::Targets))).expect("空间");
        a.authorize(Role::Snapshot, KeyRef::with_id(KEY_B, anchor_of(Role::Snapshot))).expect("空间");
        assert!(a.authorizes(Role::Targets, &KEY_A));
        assert!(!a.authorizes(Role::Snapshot, &KEY_A), "KEY_A 只授给 targets");
        assert!(a.authorizes(Role::Snapshot, &KEY_B));
        assert!(!a.authorizes(Role::Targets, &KEY_B), "KEY_B 只授给 snapshot");
        // root 从不查授权表
        assert!(!a.authorizes(Role::Root, &KEY_A));
    }

    /// 授权表扇区往返（新格式 152 字节）。
    #[test]
    fn role_auth_sector_roundtrip() {
        let a = auth_all(5, &[KEY_A, KEY_B], &[KEY_C], &[KEY_A]);
        let mut s = [0u8; SECTOR_BYTES];
        encode_auth(&a, &mut s).expect("编码");
        let back = decode_auth(&s).expect("解码");
        assert_eq!(back, a);
        assert_eq!(back.counts, [0, 2, 1, 1], "targets 两把、snapshot 一把、timestamp 一把");
    }
    /// **ADR-342 的安全支点负样本**：攻击者自带公钥 + 自带锚点 + 自带签名。
    ///
    /// 这是本片修掉的真漏洞的形状：如果验证时用**层头自己的 pk_anchor** 去核，
    /// 攻击者可以生成自己的 keypair、把公钥写到盘上、把层头锚点设成自己公钥的摘要、
    /// 用自己的私钥签名 —— 三者自洽，全部通过。
    ///
    /// 现在验证用的是**授权表里的 pk_digest**，伪造它要找到 SHA-256 原像。
    #[test]
    fn self_consistent_attacker_key_is_rejected() {
        // 攻击者的 seed（与任何角色的测试种子都不同）
        let evil_seed = [0xEEu8; DIGEST_BYTES];
        let mut evil_pk = [0u8; LAMPORT_PK_BYTES];
        crate::lamport::derive_pk(&evil_seed, &mut evil_pk);
        let evil_anchor = crate::sha256::digest(&evil_pk);

        // 授权表只授 KEY_B 给 targets，pk_digest 是**真** targets 公钥的摘要
        let auth = auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]);

        // 攻击者造一条自洽的 targets 层：
        //   signer = KEY_B（授权表里有这个 id）
        //   pk_anchor = sha256(自己的公钥)  <- 自洽！
        //   签名用自己的私钥
        let evil_targets = SignedRole {
            role: Role::Targets,
            version: 7,
            signer: KEY_B,
            payload_digest: IMAGE,
            pk_anchor: evil_anchor,
        };
        let root = signed(Role::Root, 3, KEY_A, auth.digest());
        let snapshot = signed(Role::Snapshot, 7, KEY_B, version_digest(Role::Targets, 7));
        let timestamp = signed(Role::Timestamp, 7, KEY_B, version_digest(Role::Snapshot, 7));

        // 装成盘上字节
        let mut buf = [0u8; CHAIN_SECTORS * SECTOR_BYTES];
        let layers = [root, evil_targets, snapshot, timestamp];
        for (i, layer) in layers.iter().enumerate() {
            let seed = if i == 1 { evil_seed } else { seed_of(layer.role) };
            let mut pk = [0u8; LAMPORT_PK_BYTES];
            crate::lamport::derive_pk(&seed, &mut pk);
            let mut sig = [0u8; LAMPORT_SIG_BYTES];
            sign_role(&seed, layer, &mut sig);
            let at = i * LAYER_SECTORS * SECTOR_BYTES;
            encode_layer_full(layer, &sig, &pk, &mut buf[at..at + LAYER_SECTORS * SECTOR_BYTES])
                .expect("编码");
        }
        let mut auth_sector = [0u8; SECTOR_BYTES];
        let mut revoke_sector = [0u8; SECTOR_BYTES];
        encode_auth(&auth, &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let bytes = ChainBytes {
            root: &buf[..l],
            targets: &buf[l..2 * l],
            snapshot: &buf[2 * l..3 * l],
            timestamp: &buf[3 * l..4 * l],
            auth: &auth_sector,
            revoked: &revoke_sector,
        };
        // root 锚点用真的（攻击者换不了内核）
        let root_anchor = anchor_of(Role::Root);
        assert_eq!(
            verify_chain_full(bytes, [0; 4], &[&root_anchor]),
            Err(ChainError::Signature),
            "自带公钥 + 自带锚点 + 自带签名必须被拒（pk_anchor 与授权表的 pk_digest 不符）"
        );
    }
    // ---- ADR-343 决策 1：多锚点换根过渡 ----

    /// root 由**第二个内置锚点**（v2）签也能通过 —— 这是换根过渡期「老设备认新 root」。
    #[test]
    fn root_signed_by_second_anchor_is_accepted() {
        let (buf, anchors) = full_chain_bytes();
        // 用 v2 的根 seed 重签 root 层（root 的 signer/payload 不变，只换签名与公钥）
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let mut buf2 = buf.clone();
        let v2_seed = [9u8; DIGEST_BYTES];
        let v2_pk_digest = {
            let mut pk = [0u8; LAMPORT_PK_BYTES];
            crate::lamport::derive_pk(&v2_seed, &mut pk);
            crate::sha256::digest(&pk)
        };
        // root 层头里的 pk_anchor 也要换成 v2 公钥摘要
        let mut root_hdr = [0u8; SECTOR_BYTES];
        root_hdr.copy_from_slice(&buf2[..SECTOR_BYTES]);
        root_hdr[72..104].copy_from_slice(&v2_pk_digest);
        let ck = crate::crc32c(&root_hdr[..LAYER_CHECKSUM_OFFSET]);
        root_hdr[LAYER_CHECKSUM_OFFSET..].copy_from_slice(&ck.to_le_bytes());
        buf2[..SECTOR_BYTES].copy_from_slice(&root_hdr);
        // 重签 root
        let auth = auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]);
        let root_layer = SignedRole {
            role: Role::Root, version: 3, signer: KEY_A,
            payload_digest: auth.digest(), pk_anchor: v2_pk_digest,
        };
        let mut sig = [0u8; LAMPORT_SIG_BYTES];
        sign_role(&v2_seed, &root_layer, &mut sig);
        let mut pk = [0u8; LAMPORT_PK_BYTES];
        crate::lamport::derive_pk(&v2_seed, &mut pk);
        encode_layer_full(&root_layer, &sig, &pk, &mut buf2[..l]).expect("编码");
        // 构造 ChainBytes
        let mut auth_sector = [0u8; SECTOR_BYTES];
        let mut revoke_sector = [0u8; SECTOR_BYTES];
        encode_auth(&auth, &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        let bytes = ChainBytes {
            root: &buf2[..l], targets: &buf2[l..2*l],
            snapshot: &buf2[2*l..3*l], timestamp: &buf2[3*l..4*l],
            auth: &auth_sector, revoked: &revoke_sector,
        };
        // 两个锚点都传：v1 不能验（签里 pk 是 v2），v2 能验
        let v1 = anchors[0];
        let anchors2 = [v1, v2_pk_digest];
        assert!(verify_chain_full(bytes, [0; 4], &[&anchors2[0], &anchors2[1]]).is_ok());
    }

    /// root 由**不在锚点集合里**的钥签 ⇒ 必须拒（陌生钥不能冒充 root）。
    #[test]
    fn root_signed_by_unknown_key_is_rejected() {
        let (buf, anchors) = full_chain_bytes();
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let evil_seed = [0xEEu8; DIGEST_BYTES];
        let evil_pk_digest = {
            let mut pk = [0u8; LAMPORT_PK_BYTES];
            crate::lamport::derive_pk(&evil_seed, &mut pk);
            crate::sha256::digest(&pk)
        };
        let mut buf2 = buf.clone();
        let auth = auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]);
        let root_layer = SignedRole {
            role: Role::Root, version: 3, signer: KEY_A,
            payload_digest: auth.digest(), pk_anchor: evil_pk_digest,
        };
        let mut sig = [0u8; LAMPORT_SIG_BYTES];
        sign_role(&evil_seed, &root_layer, &mut sig);
        let mut pk = [0u8; LAMPORT_PK_BYTES];
        crate::lamport::derive_pk(&evil_seed, &mut pk);
        encode_layer_full(&root_layer, &sig, &pk, &mut buf2[..l]).expect("编码");
        let mut auth_sector = [0u8; SECTOR_BYTES];
        let mut revoke_sector = [0u8; SECTOR_BYTES];
        encode_auth(&auth, &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        let bytes = ChainBytes {
            root: &buf2[..l], targets: &buf2[l..2*l],
            snapshot: &buf2[2*l..3*l], timestamp: &buf2[3*l..4*l],
            auth: &auth_sector, revoked: &revoke_sector,
        };
        // 只给两个合法锚点（都不是 evil）⇒ Signature
        let anchors2 = [anchors[0], [0x11u8; DIGEST_BYTES]];
        assert_eq!(
            verify_chain_full(bytes, [0; 4], &[&anchors2[0], &anchors2[1]]),
            Err(ChainError::Signature)
        );
    }
    // ---- ADR-343 决策 2：旧 root 签新 root 过渡层 ----

    /// 造一个「当前 root 由 v2 签 + 过渡层由 v1 签」的整套字节。
    fn chain_with_transition(include_transition: bool) -> ([u8; TUF_REGION_TOTAL_SECTORS * SECTOR_BYTES], [[u8; DIGEST_BYTES]; 2]) {
        let v1 = seed_of(Role::Root);                // [1;32]
        let v2 = [9u8; DIGEST_BYTES];                // 新 root seed
        let mut region = [0u8; TUF_REGION_TOTAL_SECTORS * SECTOR_BYTES];
        let auth = auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]);
        let l = LAYER_SECTORS * SECTOR_BYTES;

        // 当前 root 身份（v2 的 key id 用 KEY_A）
        let root_layer = SignedRole { role: Role::Root, version: 3, signer: KEY_A, payload_digest: auth.digest(), pk_anchor: [0u8; DIGEST_BYTES] };
        let mut root_pk = [0u8; LAMPORT_PK_BYTES];
        crate::lamport::derive_pk(&v2, &mut root_pk);
        let root_anchor = crate::sha256::digest(&root_pk);
        let mut root_layer = root_layer;
        root_layer.pk_anchor = root_anchor;
        let mut root_sig = [0u8; LAMPORT_SIG_BYTES];
        sign_role(&v2, &root_layer, &mut root_sig);
        encode_layer_full(&root_layer, &root_sig, &root_pk, &mut region[..l]).expect("root");

        // 其余三层照旧（v2 seed 签）
        // 下层三层仍用各自角色种子签（授权表里的 pk_digest 就是它们的摘要）
        let others = [
            (SignedRole { role: Role::Targets, version: 7, signer: KEY_B, payload_digest: IMAGE, pk_anchor: anchor_of(Role::Targets) }, seed_of(Role::Targets)),
            (SignedRole { role: Role::Snapshot, version: 7, signer: KEY_B, payload_digest: version_digest(Role::Targets, 7), pk_anchor: anchor_of(Role::Snapshot) }, seed_of(Role::Snapshot)),
            (SignedRole { role: Role::Timestamp, version: 7, signer: KEY_B, payload_digest: version_digest(Role::Snapshot, 7), pk_anchor: anchor_of(Role::Timestamp) }, seed_of(Role::Timestamp)),
        ];
        for (i, (layer, seed)) in others.iter().enumerate() {
            let mut pk = [0u8; LAMPORT_PK_BYTES];
            crate::lamport::derive_pk(seed, &mut pk);
            let mut sig = [0u8; LAMPORT_SIG_BYTES];
            sign_role(seed, layer, &mut sig);
            let at = (i + 1) * l;
            encode_layer_full(layer, &sig, &pk, &mut region[at..at + l]).expect("layer");
        }

        let mut auth_sector = [0u8; SECTOR_BYTES];
        let mut revoke_sector = [0u8; SECTOR_BYTES];
        encode_auth(&auth, &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        region[4 * l..4 * l + SECTOR_BYTES].copy_from_slice(&auth_sector);
        region[4 * l + SECTOR_BYTES..4 * l + 2 * SECTOR_BYTES].copy_from_slice(&revoke_sector);

        if include_transition {
            // 过渡层：payload = sha256(当前 root 层头)，由 v1 签
            let mut root_hdr = [0u8; SECTOR_BYTES];
            encode_layer(&root_layer, &mut root_hdr).expect("hdr");
            let tr = SignedRole { role: Role::Root, version: 3, signer: KEY_A, payload_digest: crate::sha256::digest(&root_hdr), pk_anchor: anchor_of(Role::Root) };
            let mut tr_sig = [0u8; LAMPORT_SIG_BYTES];
            sign_role(&v1, &tr, &mut tr_sig);
            let mut tr_pk = [0u8; LAMPORT_PK_BYTES];
            crate::lamport::derive_pk(&v1, &mut tr_pk);
            let at = TUF_REGION_SECTORS * SECTOR_BYTES;
            encode_layer_full(&tr, &tr_sig, &tr_pk, &mut region[at..at + l]).expect("transition");
        }
        (region, [anchor_of(Role::Root), root_anchor])
    }

    /// 新 root 有合法的「旧 root 签新 root」过渡层 ⇒ 通过。
    #[test]
    fn root_rotation_with_valid_transition_is_accepted() {
        let (region, anchors) = chain_with_transition(true);
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let chain = ChainBytes { root: &region[..l], targets: &region[l..2*l], snapshot: &region[2*l..3*l], timestamp: &region[3*l..4*l], auth: &region[4*l..4*l+SECTOR_BYTES], revoked: &region[4*l+SECTOR_BYTES..4*l+2*SECTOR_BYTES] };
        let transition = &region[TUF_REGION_SECTORS * SECTOR_BYTES..];
        let a = [&anchors[0], &anchors[1]];
        assert!(verify_chain_full_with_transition(chain, transition, [0; 4], &a).is_ok());
    }

    /// 新 root 却没有过渡层 ⇒ 拒（「新 root 自称新 root」无旧钥背书）。
    #[test]
    fn root_rotation_without_transition_is_rejected() {
        let (region, anchors) = chain_with_transition(false);
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let chain = ChainBytes { root: &region[..l], targets: &region[l..2*l], snapshot: &region[2*l..3*l], timestamp: &region[3*l..4*l], auth: &region[4*l..4*l+SECTOR_BYTES], revoked: &region[4*l+SECTOR_BYTES..4*l+2*SECTOR_BYTES] };
        let transition = &region[TUF_REGION_SECTORS * SECTOR_BYTES..];
        let a = [&anchors[0], &anchors[1]];
        assert_eq!(verify_chain_full_with_transition(chain, transition, [0; 4], &a), Err(ChainError::Signature));
    }
    // ---- ADR-343 补记 3：跨多代换根（root 不在锚点集里）----

    /// 造一条 root 由 `root_seed` 签、过渡层由 `tr_seed` 签的链。
    /// `tr_seed=None` 表示无过渡层；`tr_payload_override` 可造「过渡层指向别的 root」的攻击。
    /// 返回的 anchors 只含 v1（内置锚点）：调用方按需要传子集。
    fn multigen_chain(
        root_seed: &[u8; DIGEST_BYTES],
        tr_seed: Option<&[u8; DIGEST_BYTES]>,
        tr_payload_override: Option<[u8; DIGEST_BYTES]>,
    ) -> ([u8; TUF_REGION_TOTAL_SECTORS * SECTOR_BYTES], [u8; DIGEST_BYTES]) {
        let mut region = [0u8; TUF_REGION_TOTAL_SECTORS * SECTOR_BYTES];
        let auth = auth_all(3, &[KEY_B], &[KEY_B], &[KEY_B]);
        let l = LAYER_SECTORS * SECTOR_BYTES;

        let mut root_pk = [0u8; LAMPORT_PK_BYTES];
        crate::lamport::derive_pk(root_seed, &mut root_pk);
        let root_digest = crate::sha256::digest(&root_pk);
        let root_layer = SignedRole { role: Role::Root, version: 3, signer: KEY_A, payload_digest: auth.digest(), pk_anchor: root_digest };
        let mut root_sig = [0u8; LAMPORT_SIG_BYTES];
        sign_role(root_seed, &root_layer, &mut root_sig);
        encode_layer_full(&root_layer, &root_sig, &root_pk, &mut region[..l]).expect("root");

        let others = [
            (SignedRole { role: Role::Targets, version: 7, signer: KEY_B, payload_digest: IMAGE, pk_anchor: anchor_of(Role::Targets) }, seed_of(Role::Targets)),
            (SignedRole { role: Role::Snapshot, version: 7, signer: KEY_B, payload_digest: version_digest(Role::Targets, 7), pk_anchor: anchor_of(Role::Snapshot) }, seed_of(Role::Snapshot)),
            (SignedRole { role: Role::Timestamp, version: 7, signer: KEY_B, payload_digest: version_digest(Role::Snapshot, 7), pk_anchor: anchor_of(Role::Timestamp) }, seed_of(Role::Timestamp)),
        ];
        for (i, (layer, seed)) in others.iter().enumerate() {
            let mut pk = [0u8; LAMPORT_PK_BYTES];
            crate::lamport::derive_pk(seed, &mut pk);
            let mut sig = [0u8; LAMPORT_SIG_BYTES];
            sign_role(seed, layer, &mut sig);
            let at = (i + 1) * l;
            encode_layer_full(layer, &sig, &pk, &mut region[at..at + l]).expect("layer");
        }
        let mut auth_sector = [0u8; SECTOR_BYTES];
        let mut revoke_sector = [0u8; SECTOR_BYTES];
        encode_auth(&auth, &mut auth_sector).expect("auth");
        encode_revocation(&RevocationList::EMPTY, &mut revoke_sector).expect("revoke");
        region[4 * l..4 * l + SECTOR_BYTES].copy_from_slice(&auth_sector);
        region[4 * l + SECTOR_BYTES..4 * l + 2 * SECTOR_BYTES].copy_from_slice(&revoke_sector);

        if let Some(tr_seed) = tr_seed {
            let mut root_hdr = [0u8; SECTOR_BYTES];
            encode_layer(&root_layer, &mut root_hdr).expect("hdr");
            let payload = tr_payload_override.unwrap_or(crate::sha256::digest(&root_hdr));
            let tr = SignedRole { role: Role::Root, version: 3, signer: KEY_A, payload_digest: payload, pk_anchor: [0u8; DIGEST_BYTES] };
            let mut tr_sig = [0u8; LAMPORT_SIG_BYTES];
            sign_role(tr_seed, &tr, &mut tr_sig);
            let mut tr_pk = [0u8; LAMPORT_PK_BYTES];
            crate::lamport::derive_pk(tr_seed, &mut tr_pk);
            let tr_digest = crate::sha256::digest(&tr_pk);
            let mut tr2 = tr; tr2.pk_anchor = tr_digest;
            let mut tr_sig2 = [0u8; LAMPORT_SIG_BYTES];
            sign_role(tr_seed, &tr2, &mut tr_sig2);
            let at = TUF_REGION_SECTORS * SECTOR_BYTES;
            encode_layer_full(&tr2, &tr_sig2, &tr_pk, &mut region[at..at + l]).expect("transition");
        }
        (region, root_digest)
    }

    /// root 不在锚点集里，但内置锚点签了指向它的过渡层 ⇒ 通过（跨多代换根）。
    #[test]
    fn multigen_root_with_valid_transition_is_accepted() {
        let v1 = seed_of(Role::Root);
        let v3 = [7u8; DIGEST_BYTES];
        let (region, _) = multigen_chain(&v3, Some(&v1), None);
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let chain = ChainBytes { root: &region[..l], targets: &region[l..2*l], snapshot: &region[2*l..3*l], timestamp: &region[3*l..4*l], auth: &region[4*l..4*l+SECTOR_BYTES], revoked: &region[4*l+SECTOR_BYTES..4*l+2*SECTOR_BYTES] };
        let transition = &region[TUF_REGION_SECTORS * SECTOR_BYTES..];
        let a = [anchor_of(Role::Root)];
        let aa = [&a[0]];
        assert!(verify_chain_full_with_transition(chain, transition, [0; 4], &aa).is_ok());
    }

    /// 攻击 A：root 与过渡层都是陌生 key 签的（没有内置锚点背书）⇒ 必须拒。
    #[test]
    fn multigen_attack_both_keys_unknown_is_rejected() {
        let evil = [0xEEu8; DIGEST_BYTES];
        let (region, _) = multigen_chain(&evil, Some(&evil), None);
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let chain = ChainBytes { root: &region[..l], targets: &region[l..2*l], snapshot: &region[2*l..3*l], timestamp: &region[3*l..4*l], auth: &region[4*l..4*l+SECTOR_BYTES], revoked: &region[4*l+SECTOR_BYTES..4*l+2*SECTOR_BYTES] };
        let transition = &region[TUF_REGION_SECTORS * SECTOR_BYTES..];
        let a = [anchor_of(Role::Root)];
        let aa = [&a[0]];
        assert_eq!(verify_chain_full_with_transition(chain, transition, [0; 4], &aa), Err(ChainError::Signature));
    }

    /// 攻击 B：过渡层由内置锚点签，但 payload 指向**别的 root**（重放/错绑）⇒ 必须拒。
    #[test]
    fn multigen_attack_transition_points_to_other_root_is_rejected() {
        let v1 = seed_of(Role::Root);
        let evil = [0xEEu8; DIGEST_BYTES];
        let (region, _) = multigen_chain(&evil, Some(&v1), Some([0xAB; DIGEST_BYTES]));
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let chain = ChainBytes { root: &region[..l], targets: &region[l..2*l], snapshot: &region[2*l..3*l], timestamp: &region[3*l..4*l], auth: &region[4*l..4*l+SECTOR_BYTES], revoked: &region[4*l+SECTOR_BYTES..4*l+2*SECTOR_BYTES] };
        let transition = &region[TUF_REGION_SECTORS * SECTOR_BYTES..];
        let a = [anchor_of(Role::Root)];
        let aa = [&a[0]];
        assert_eq!(verify_chain_full_with_transition(chain, transition, [0; 4], &aa), Err(ChainError::DigestMismatch));
    }

    /// 攻击 C：陌生 root 没有过渡层 ⇒ 必须拒。
    #[test]
    fn multigen_attack_no_transition_is_rejected() {
        let evil = [0xEEu8; DIGEST_BYTES];
        let (region, _) = multigen_chain(&evil, None, None);
        let l = LAYER_SECTORS * SECTOR_BYTES;
        let chain = ChainBytes { root: &region[..l], targets: &region[l..2*l], snapshot: &region[2*l..3*l], timestamp: &region[3*l..4*l], auth: &region[4*l..4*l+SECTOR_BYTES], revoked: &region[4*l+SECTOR_BYTES..4*l+2*SECTOR_BYTES] };
        let transition = &region[TUF_REGION_SECTORS * SECTOR_BYTES..];
        let a = [anchor_of(Role::Root)];
        let aa = [&a[0]];
        assert_eq!(verify_chain_full_with_transition(chain, transition, [0; 4], &aa), Err(ChainError::Signature));
    }
}
