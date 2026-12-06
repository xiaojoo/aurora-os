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
