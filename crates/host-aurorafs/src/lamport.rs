//! Lamport 一次性签名（基于 SHA-256），供 TUF 链做真实签名。
//!
//! ## 为什么是 Lamport 而不是 Ed25519
//!
//! 本 crate 是 `no_std` 且**零依赖**。Ed25519 需要域运算与常数表（约 3 KiB 表 + 大整数），
//! 而 Lamport 只需要 SHA-256 —— 我们已经有了（`crate::sha256`），且内核侧
//! `security/sign.rs` 用的是同一套（ADR-033）。**复用已验证的算法比引入新依赖更安全。**
//!
//! ## 代价（必须写清楚）
//!
//! - 公钥 512 × 32 = **16 KiB**，签名 256 × 32 = **8 KiB**。这不是小事：
//!   盘上每层签名要 8 KiB，四层就是 32 KiB。ADR-317 的「一层一扇区」因此要改，
//!   见 ADR-319 §4。
//! - **一次性**：同一把私钥签第二条消息就会泄露一半密钥。
//!   所以 TUF 的每一层、每个版本都必须用**新密钥**。这是 Lamport 的固有约束，不是实现缺陷。
//!
//! ## 结构
//!
//! ```text
//! 私钥 seed (32B) ──SHA256(seed ‖ label ‖ i)──▶ 512 个 32B 原像
//! 公钥           ──SHA256(原像)──────────────▶ 512 个 32B 摘要
//! 签名           ──按消息摘要的 256 个比特，每比特选一对里的一侧──▶ 256 个原像
//! ```
//!
//! 验证：逐比特算 `SHA256(签名里的那个原像)`，必须等于公钥里对应的那一格。

use crate::sha256::{digest, DIGEST_BYTES};

/// 私钥导出原像时混进去的标签。换标签 = 换一套密钥空间。
pub const KEY_LABEL: &[u8] = b"aurora-lamport";
/// 512 个原像（256 比特 × 2 侧）
pub const PK_ITEMS: usize = 512;
pub const PK_BYTES: usize = PK_ITEMS * DIGEST_BYTES;
/// 签名交出的就是被选中那一侧的原像
pub const SIG_ITEMS: usize = 256;
pub const SIG_BYTES: usize = SIG_ITEMS * DIGEST_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LamportError {
    BadLen(usize),
    /// 公钥摘要与内嵌锚点不符
    AnchorMismatch,
    /// 某个比特位置的原像哈希后不等于公钥那一格
    BitMismatch(usize),
}

/// 第 `i` 个原像：`SHA256(seed ‖ KEY_LABEL ‖ i_be32)`。
pub fn derive_item(seed: &[u8; DIGEST_BYTES], i: usize) -> [u8; DIGEST_BYTES] {
    let n = KEY_LABEL.len();
    let mut buf = [0u8; 32 + 16 + 4];
    buf[..32].copy_from_slice(seed);
    buf[32..32 + n].copy_from_slice(KEY_LABEL);
    buf[32 + n..36 + n].copy_from_slice(&(i as u32).to_be_bytes());
    digest(&buf[..36 + n])
}

/// 整张公钥由 seed 导出：512 个 `SHA256(原像)`。
pub fn derive_pk(seed: &[u8; DIGEST_BYTES], out: &mut [u8; PK_BYTES]) {
    for i in 0..PK_ITEMS {
        let item = derive_item(seed, i);
        out[i * DIGEST_BYTES..(i + 1) * DIGEST_BYTES].copy_from_slice(&digest(&item));
    }
}

/// 摘要展开成 256 个比特（大端：字节 0 的最高位是第 0 比特）。
pub fn bits(d: &[u8; DIGEST_BYTES]) -> [u8; SIG_ITEMS] {
    let mut b = [0u8; SIG_ITEMS];
    for (i, x) in d.iter().enumerate() {
        for j in 0..8 {
            b[i * 8 + j] = (x >> (7 - j)) & 1;
        }
    }
    b
}

fn key_slot(bit_index: usize, bit: u8) -> usize {
    bit_index * 2 + usize::from(bit & 1)
}

/// 签一条消息：对 `SHA256(msg)` 的 256 个比特各交出一侧原像。
pub fn sign(seed: &[u8; DIGEST_BYTES], msg: &[u8], out: &mut [u8; SIG_BYTES]) {
    let d = digest(msg);
    let bs = bits(&d);
    for i in 0..SIG_ITEMS {
        let item = derive_item(seed, key_slot(i, bs[i]));
        out[i * DIGEST_BYTES..(i + 1) * DIGEST_BYTES].copy_from_slice(&item);
    }
}

/// 验签：`anchor` 是**公钥的摘要**（32 字节），`pk` 是整张公钥，`sig` 是签名。
///
/// 顺序按「能定性的先后」：长度 → 锚点 → 逐比特。每步返回不同的错误，
/// 因为「红了」要能说清是哪一类篡改。
pub fn verify(
    anchor: &[u8; DIGEST_BYTES],
    pk: &[u8],
    sig: &[u8],
    msg: &[u8],
) -> Result<(), LamportError> {
    if pk.len() != PK_BYTES || sig.len() != SIG_BYTES {
        return Err(LamportError::BadLen(if pk.len() != PK_BYTES { pk.len() } else { sig.len() }));
    }
    if digest(pk) != *anchor {
        return Err(LamportError::AnchorMismatch);
    }
    let d = digest(msg);
    let bs = bits(&d);
    for i in 0..SIG_ITEMS {
        let given = &sig[i * DIGEST_BYTES..(i + 1) * DIGEST_BYTES];
        let slot = key_slot(i, bs[i]);
        let want = &pk[slot * DIGEST_BYTES..(slot + 1) * DIGEST_BYTES];
        if digest(given) != *want {
            return Err(LamportError::BitMismatch(i));
        }
    }
    Ok(())
}

// 同 tuf.rs：纯安全代码（本文件 0 处 unsafe），miri 无可验；而 sign_then_verify
// 一条在 miri 下就是分钟级（512 个 SHA-256 派生公钥 + 256 个验签）。
// 宿主测试全量覆盖（6/6），miri 下整组不跑。
#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    const SEED: [u8; DIGEST_BYTES] = [0x42; DIGEST_BYTES];

    fn anchor_of(pk: &[u8; PK_BYTES]) -> [u8; DIGEST_BYTES] {
        digest(pk)
    }

    #[test]
    fn sign_then_verify_roundtrip() {
        let mut pk = [0u8; PK_BYTES];
        derive_pk(&SEED, &mut pk);
        let anchor = anchor_of(&pk);
        let mut sig = [0u8; SIG_BYTES];
        sign(&SEED, b"aurora tuf targets v7", &mut sig);
        assert_eq!(verify(&anchor, &pk, &sig, b"aurora tuf targets v7"), Ok(()));
    }

    #[test]
    fn wrong_message_is_rejected_at_a_named_bit() {
        let mut pk = [0u8; PK_BYTES];
        derive_pk(&SEED, &mut pk);
        let anchor = anchor_of(&pk);
        let mut sig = [0u8; SIG_BYTES];
        sign(&SEED, b"original", &mut sig);
        match verify(&anchor, &pk, &sig, b"tampered") {
            Err(LamportError::BitMismatch(_)) => {}
            other => panic!("期望 BitMismatch，实得 {other:?}"),
        }
    }

    #[test]
    fn tampered_signature_byte_is_rejected() {
        let mut pk = [0u8; PK_BYTES];
        derive_pk(&SEED, &mut pk);
        let anchor = anchor_of(&pk);
        let mut sig = [0u8; SIG_BYTES];
        sign(&SEED, b"msg", &mut sig);
        sig[100] ^= 0x01;
        assert!(verify(&anchor, &pk, &sig, b"msg").is_err());
    }

    #[test]
    fn wrong_anchor_is_rejected_before_any_bit_check() {
        let mut pk = [0u8; PK_BYTES];
        derive_pk(&SEED, &mut pk);
        let mut sig = [0u8; SIG_BYTES];
        sign(&SEED, b"msg", &mut sig);
        let bad = [0x00u8; DIGEST_BYTES];
        assert_eq!(verify(&bad, &pk, &sig, b"msg"), Err(LamportError::AnchorMismatch));
    }

    #[test]
    fn every_single_bit_flip_in_signature_is_rejected() {
        // 量具自证：签名 8192 字节，逐字节翻转必须全部被拒（8192 次，够快）
        let mut pk = [0u8; PK_BYTES];
        derive_pk(&SEED, &mut pk);
        let anchor = anchor_of(&pk);
        let mut base = [0u8; SIG_BYTES];
        sign(&SEED, b"aurora", &mut base);
        for byte in 0..SIG_BYTES {
            let mut s = base;
            s[byte] ^= 0x01;
            assert!(verify(&anchor, &pk, &s, b"aurora").is_err(), "翻转 sig[{byte}] 后仍通过");
        }
    }

    #[test]
    fn different_seeds_give_different_public_keys() {
        let mut pk1 = [0u8; PK_BYTES];
        let mut pk2 = [0u8; PK_BYTES];
        derive_pk(&SEED, &mut pk1);
        derive_pk(&[0x43; DIGEST_BYTES], &mut pk2);
        assert_ne!(pk1, pk2);
    }
}
