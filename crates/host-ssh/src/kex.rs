//! 密钥交换（RFC 4253 §8，curve25519-sha256）。
//!
//! ## 只做一种 KEX
//!
//! `curve25519-sha256`（RFC 8731）。**不做** `diffie-hellman-group*`（大素数，慢且实现复杂）
//! 也不做 `ecdh-sha2-nistp256`（要另一条曲线）。
//!
//! ## 为什么这样够
//!
//! OpenSSH 8.0+ 默认首选就是 `curve25519-sha256`。只支持一种算法时，
//! 协商会退到它 —— 而它本来就是首选，**不会降级**。

use x25519_dalek::{PublicKey, StaticSecret};

/// 本端在 KEX 里的角色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// 客户端（发起方）。
    Client,
    /// 服务端（接受方）。
    Server,
}

/// KEX 失败原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KexError {
    /// 对端公钥是全零（RFC 7748 §6.1 的低阶点检查）。
    LowOrderPoint,
    /// 角色不对（客户端不该收到客户端的公钥）。
    WrongRole,
}

/// 一个 KEX 会话：本端私钥 + 已收到的对端公钥。
pub struct Kex {
    secret: StaticSecret,
    /// 本端公钥（要发出去）。
    pub ours: PublicKey,
    /// 对端公钥（收到后填）。
    theirs: Option<PublicKey>,
}

/// **ADR-384**：exchange hash（RFC 5656 §4，`curve25519-sha256` 用它的结构）。
///
/// ## 字段顺序（8 个，**顺序不能错**）
///
/// ```text
/// string V_C, string V_S, string I_C, string I_S, string K_S,
/// string Q_C, string Q_S, mpint K
/// ```
///
/// ## **`Q_C`/`Q_S` 是 `string`，不是 `mpint`**（最容易错的一条）
///
/// RFC 4253 §8 的 DH group 版本用的是 `mpint e` / `mpint f`；
/// 而 RFC 8731 §3 说 curve25519 的 exchange hash「identical to Section 4 of RFC 5656」，
/// 那里是 `string Q_C` / `string Q_S`。
///
/// **为什么危险**：X25519 公钥 32 字节，最高位**可能是 1**。若误按 mpint 编码会多补
/// 一个 `0x00`（33 字节）⇒ H 完全不同 ⇒ 派生密钥错 ⇒ 握手失败，且**看不出哪步错的**。
///
/// 只有 `K`（共享秘密）是 `mpint`。
///
/// 返回 H 的 32 字节。`out` 不够时返回 `false`。
#[allow(clippy::too_many_arguments)]
pub fn exchange_hash(
    out: &mut [u8; 32],
    v_c: &[u8],
    v_s: &[u8],
    i_c: &[u8],
    i_s: &[u8],
    k_s: &[u8],
    q_c: &[u8; 32],
    q_s: &[u8; 32],
    k: &[u8],
) -> bool {
    use sha2::{Digest, Sha256};
    let mut d = Sha256::new();
    // 一个 string = 4 字节长度 + 内容。
    fn put_str(d: &mut Sha256, s: &[u8]) {
        d.update((s.len() as u32).to_be_bytes());
        d.update(s);
    }
    put_str(&mut d, v_c);
    put_str(&mut d, v_s);
    put_str(&mut d, i_c);
    put_str(&mut d, i_s);
    put_str(&mut d, k_s);
    // **`Q_C`/`Q_S` 是 string**（不是 mpint）。
    put_str(&mut d, q_c);
    put_str(&mut d, q_s);
    // **`K` 是 mpint**（要补零规则）。
    let mut kbuf = [0u8; 64];
    let kn = match crate::kdf::put_mpint(&mut kbuf, 0, k) {
        Some(n) => n,
        None => return false,
    };
    d.update(&kbuf[..kn]);
    let h = d.finalize();
    out.copy_from_slice(&h);
    true
}

impl Kex {
    /// 用给定的 32 字节私钥材料建一个 KEX 会话。
    ///
    /// **调用方负责给出真随机**：本函数不做 RNG（那会让它依赖 `rand`）。
    pub fn new(secret_bytes: [u8; 32]) -> Self {
        let secret = StaticSecret::from(secret_bytes);
        let ours = PublicKey::from(&secret);
        Self { secret, ours, theirs: None }
    }

    /// 本端公钥的 32 字节（发 `SSH_MSG_KEX_ECDH_INIT` / `REPLY` 用）。
    pub fn public_bytes(&self) -> [u8; 32] {
        self.ours.to_bytes()
    }

    /// 收下对端公钥。**做低阶点检查**（RFC 7748 §6.1）。
    ///
    /// 全零的共享秘密意味着对端给了低阶点 —— 那是一个已知的攻击面，必须拒。
    pub fn accept(&mut self, their_bytes: [u8; 32]) -> Result<(), KexError> {
        let theirs = PublicKey::from(their_bytes);
        let shared = self.secret.diffie_hellman(&theirs);
        // 低阶点检查：共享秘密全零。
        if shared.as_bytes().iter().all(|&b| b == 0) {
            return Err(KexError::LowOrderPoint);
        }
        self.theirs = Some(theirs);
        Ok(())
    }

    /// 共享秘密（K）。**必须先 `accept` 成功**。
    pub fn shared_secret(&self) -> Option<[u8; 32]> {
        let theirs = self.theirs?;
        Some(self.secret.diffie_hellman(&theirs).to_bytes())
    }
}
