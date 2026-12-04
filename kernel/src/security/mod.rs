//! 安全层：签名与凭据。
//!
//! 两者串成一条链：`sign` 回答"这份字节是不是我们签的"，`cred` 回答"现在是谁、它被允许做什么"。
//! 句柄（`capability` 逻辑模块）**不在这一层**：它有自己的锁等级与负样本，单独一个域。

pub(crate) mod cred;
pub(crate) mod rand;
pub(crate) mod sign;
/// ADR-340：TUF 四角色链的内置锚点（方案 A 上盘布局）。
#[cfg(feature = "tuf-chain-gate")]
pub(crate) mod tuf_anchor;
