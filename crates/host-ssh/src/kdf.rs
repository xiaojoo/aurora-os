//! 密钥派生（RFC 4253 §7.2）。
//!
//! ## 规格
//!
//! ```text
//! K1 = HASH(K || H || X || session_id)   (X 是 "A".."F")
//! K2 = HASH(K || H || K1)
//! K3 = HASH(K || H || K1 || K2)
//! key = K1 || K2 || K3 || ...
//! ```
//!
//! ## 两个容易错的点
//!
//! 1. **`K` 按 `mpint` 编码**（原文：「Here K is encoded as mpint」）—— 不是裸的 32 字节。
//!    `mpint` 是 SSH 的任意精度整数编码：4 字节长度 + 大端字节，
//!    **最高位为 1 时前面补一个 0x00**。少了补零，派生出的密钥全错。
//! 2. **`H` 与 `session_id` 是原始字节**，不编码。

use sha2::{Digest, Sha256};

/// HASH 输出长度（本片固定用 SHA-256）。
pub const HASH_LEN: usize = 32;

/// 派生用的六个标签（RFC 4253 §7.2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Label {
    /// `"A"`：初始 IV，client→server。
    IvC2S,
    /// `"B"`：初始 IV，server→client。
    IvS2C,
    /// `"C"`：加密密钥，client→server。
    KeyC2S,
    /// `"D"`：加密密钥，server→client。
    KeyS2C,
    /// `"E"`：完整性密钥，client→server。
    MacC2S,
    /// `"F"`：完整性密钥，server→client。
    MacS2C,
}

impl Label {
    /// 标签的字节（`"A"`..`"F"`）。
    pub const fn byte(self) -> u8 {
        match self {
            Label::IvC2S => b'A',
            Label::IvS2C => b'B',
            Label::KeyC2S => b'C',
            Label::KeyS2C => b'D',
            Label::MacC2S => b'E',
            Label::MacS2C => b'F',
        }
    }
}

/// 把非负整数编成 SSH 的 `mpint`（RFC 4251 §5）。
///
/// ## 两条规则（都很容易写错）
///
/// 1. **值为 0 ⇒ 零长度**（`00 00 00 00`），不是 `00 00 00 01 00`；
/// 2. **最高位为 1 ⇒ 前面补 `0x00`**，否则对端会读成负数。
pub fn put_mpint(out: &mut [u8], at: usize, v: &[u8]) -> Option<usize> {
    // 去掉前导零。
    let mut start = 0usize;
    while start < v.len() && v[start] == 0 {
        start += 1;
    }
    let body = &v[start..];
    if body.is_empty() {
        // 值 0：零长度。
        if at + 4 > out.len() {
            return None;
        }
        out[at..at + 4].copy_from_slice(&0u32.to_be_bytes());
        return Some(4);
    }
    // 最高位为 1 要补 0x00。
    let pad = if body[0] & 0x80 != 0 { 1 } else { 0 };
    let need = 4 + pad + body.len();
    if at + need > out.len() {
        return None;
    }
    out[at..at + 4].copy_from_slice(&((pad + body.len()) as u32).to_be_bytes());
    let mut k = at + 4;
    if pad == 1 {
        out[k] = 0;
        k += 1;
    }
    out[k..k + body.len()].copy_from_slice(body);
    Some(need)
}

/// 从一个标签派生 `want` 字节的密钥（RFC 4253 §7.2 的扩展规则）。
///
/// `k` 是 KEX 的共享秘密（裸字节，本函数内部按 `mpint` 编码）；
/// `h` 是 exchange hash；`session_id` 是第一次 KEX 的 `h`。
pub fn derive(
    k: &[u8],
    h: &[u8],
    session_id: &[u8],
    label: Label,
    want: usize,
    out: &mut [u8],
) -> Option<usize> {
    if out.len() < want {
        return None;
    }
    // 先把 K 编成 mpint。最大 32 字节 + 4 长度 + 1 补零 = 37。
    let mut kbuf = [0u8; 64];
    let kn = put_mpint(&mut kbuf, 0, k)?;
    let kmp = &kbuf[..kn];

    let mut written = 0usize;
    let mut first = true;
    // 已产出的全部密钥材料（用于 K2/K3 的链）。
    let mut so_far = [0u8; 256];
    let mut so_far_n = 0usize;

    while written < want {
        let mut d = Sha256::new();
        d.update(kmp);
        d.update(h);
        if first {
            // K1 = HASH(K || H || X || session_id)
            d.update([label.byte()]);
            d.update(session_id);
        } else {
            // Kn = HASH(K || H || K1 || ... || K(n-1))
            d.update(&so_far[..so_far_n]);
        }
        let block = d.finalize();
        let take = core::cmp::min(HASH_LEN, want - written);
        out[written..written + take].copy_from_slice(&block[..take]);
        written += take;
        // 记录到 so_far（供下一轮）。
        if so_far_n + HASH_LEN <= so_far.len() {
            so_far[so_far_n..so_far_n + HASH_LEN].copy_from_slice(&block);
            so_far_n += HASH_LEN;
        } else {
            return None;
        }
        first = false;
    }
    Some(written)
}
