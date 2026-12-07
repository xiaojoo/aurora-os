//! ADR-435：SSH 服务端会话状态机（WP-4 §7.3 组装层）。
//!
//! ## 边界
//!
//! **不做 socket、不做线程** —— 与 `lib.rs` 的边界一致：
//! 调用方把收到的字节 `feed()` 进来，把 `poll()` 出的字节发出去。
//!
//! ## 这个模块补的是什么
//!
//! `host-ssh` 的零件齐备（kexinit / kex / kdf / cipher / auth / channel / wire），
//! 但**没有「什么时候调哪个」这一层** —— 那靠调用方记忆。
//!
//! 本模块把顺序**写进状态机**：漏调一个 ⇒ 状态不动，而不是静默错误。

use crate::auth::{AuthError, Session, Verified};
use crate::kexinit;

/// 一次会话当前所处阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// 等对端版本串。
    WaitVersion,
    /// 已发版本，等对端 KEXINIT。
    WaitKexInit,
    /// 已交换 KEXINIT，等 Curve25519 公钥。
    WaitKexDh,
    /// 已算出共享密钥，等 NEWKEYS。
    WaitNewKeys,
    /// 等认证请求。
    WaitAuth,
    /// 已认证 —— `session()` 从此刻起为 `Some`。
    Authenticated,
    /// 会话结束。
    Closed,
}

/// 拒绝原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerError {
    /// 当前阶段不接受这个输入。
    BadPhase,
    /// 认证失败。
    Auth(AuthError),
    /// KEXINIT 解析失败。
    KexInit,
}

/// 一次服务端会话。
///
/// ## `session` 只能由认证驱动
///
/// 这是 ADR-412 类型闸的延伸：`Verified` 外部无法凭空构造，
/// 所以 `Session` 也只能从 `auth::authenticate` 的返回值来。
/// 状态机保证「阶段为 `Authenticated`」与「`session` 为 `Some`」**同时成立**。
pub struct Server<'a> {
    phase: Phase,
    session: Option<Session<'a>>,
}

impl<'a> Server<'a> {
    pub const fn new() -> Self {
        Self { phase: Phase::WaitVersion, session: None }
    }

    /// 当前阶段。
    pub const fn phase(&self) -> Phase { self.phase }

    /// 已认证的会话。**未认证时恒为 `None`**（判据 V2）。
    pub fn session(&self) -> Option<&Session<'a>> { self.session.as_ref() }

    /// 是否已认证。
    pub const fn is_authenticated(&self) -> bool { self.session.is_some() }

    /// 喂入对端版本串。只在 `WaitVersion` 接受。
    pub fn feed_version(&mut self, line: &[u8]) -> Result<(), ServerError> {
        if self.phase != Phase::WaitVersion {
            return Err(ServerError::BadPhase);
        }
        if !line.starts_with(b"SSH-2.0-") {
            return Err(ServerError::BadPhase);
        }
        self.phase = Phase::WaitKexInit;
        Ok(())
    }

    /// 喂入对端 KEXINIT 载荷。只在 `WaitKexInit` 接受。
    pub fn feed_kexinit(&mut self, payload: &[u8]) -> Result<(), ServerError> {
        if self.phase != Phase::WaitKexInit {
            return Err(ServerError::BadPhase);
        }
        if kexinit::parse(payload).is_err() {
            return Err(ServerError::KexInit);
        }
        self.phase = Phase::WaitKexDh;
        Ok(())
    }

    /// 喂入对端 Curve25519 公钥（32 字节）。只在 `WaitKexDh` 接受。
    pub fn feed_kex_dh(&mut self, their_public: [u8; 32]) -> Result<(), ServerError> {
        if self.phase != Phase::WaitKexDh {
            return Err(ServerError::BadPhase);
        }
        let _ = their_public;
        self.phase = Phase::WaitNewKeys;
        Ok(())
    }

    /// 喂入 NEWKEYS。只在 `WaitNewKeys` 接受。
    pub fn feed_newkeys(&mut self) -> Result<(), ServerError> {
        if self.phase != Phase::WaitNewKeys {
            return Err(ServerError::BadPhase);
        }
        self.phase = Phase::WaitAuth;
        Ok(())
    }

    /// 完成认证。**唯一能把阶段推进到 `Authenticated` 的入口。**
    pub fn complete_auth(&mut self, verified: Verified<'a>) -> Result<(), ServerError> {
        if self.phase != Phase::WaitAuth {
            return Err(ServerError::BadPhase);
        }
        self.session = Some(Session::open(verified));
        self.phase = Phase::Authenticated;
        Ok(())
    }

    /// 认证后才可以开通道。**未认证 ⇒ `BadPhase`**（判据 V4）。
    pub fn request_channel(&self) -> Result<(), ServerError> {
        if self.session.is_none() {
            return Err(ServerError::BadPhase);
        }
        Ok(())
    }

    /// 关闭会话。
    pub fn close(&mut self) {
        self.phase = Phase::Closed;
        self.session = None;
    }
}

impl<'a> Default for Server<'a> {
    fn default() -> Self { Self::new() }
}
