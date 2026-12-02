//! SHA-256（FIPS 180-4）：**零依赖、零 `unsafe`**，供 TUF 链做真实签名用。
//!
//! ## 与 `kernel/src/security/sign.rs` 的关系
//!
//! 那份是内核侧的第一实现（M9 的地基），本文件是**同一算法的第二份**，
//! 放在 `host-aurorafs` 里是因为 TUF 链在宿主测试与内核两侧都要用，
//! 而 `host-aurorafs` 是 `no_std` 零依赖 crate，引不进 `kernel`。
//!
//! **两份必须给同一个数。** 这不是「大概一致」：`crates/host-aurorafs` 的测试里有一条
//! 拿 FIPS 180-4 的官方向量（`abc`、空串、448 位边界）对账，
//! 而内核侧 `check-sha-primitives` 每轮按 K/IV 的定义重算一遍常量表。
//! 两台仪器各自独立：这里错 ⇒ 向量测试红；那边表错 ⇒ 门禁红。
//!
//! 为什么需要它：ADR-316 的 `placeholder_sign` 是 crc32c 混合，**不是签名** ——
//! 挡不住「知道算法就能重算」。真实签名必须建在密码学哈希上。

/// 初始哈希值（前 8 个素数平方根的小数前 32 位）
pub const IV: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// 轮常数（前 64 个素数立方根的小数前 32 位）
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub const DIGEST_BYTES: usize = 32;
const BLOCK: usize = 64;

fn compress(h: &mut [u32; 8], blk: &[u8]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        let j = i * 4;
        w[i] = u32::from_be_bytes([blk[j], blk[j + 1], blk[j + 2], blk[j + 3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        hh = g; g = f; f = e; e = d.wrapping_add(t1);
        d = c; c = b; b = a; a = t1.wrapping_add(t2);
    }
    h[0] = h[0].wrapping_add(a);
    h[1] = h[1].wrapping_add(b);
    h[2] = h[2].wrapping_add(c);
    h[3] = h[3].wrapping_add(d);
    h[4] = h[4].wrapping_add(e);
    h[5] = h[5].wrapping_add(f);
    h[6] = h[6].wrapping_add(g);
    h[7] = h[7].wrapping_add(hh);
}

/// 一次算完的摘要。补位边界（55/56/63/64/119/120）必须现场量，不能只测 `abc`。
pub fn digest(msg: &[u8]) -> [u8; DIGEST_BYTES] {
    let mut h = IV;
    let mut i = 0usize;
    while i + BLOCK <= msg.len() {
        compress(&mut h, &msg[i..i + BLOCK]);
        i += BLOCK;
    }
    let bits = (msg.len() as u64).wrapping_mul(8);
    let rem = msg.len() - i;
    let mut blk = [0u8; BLOCK];
    blk[..rem].copy_from_slice(&msg[i..]);
    blk[rem] = 0x80;
    if rem >= BLOCK - 8 {
        compress(&mut h, &blk);
        blk = [0u8; BLOCK];
    }
    blk[BLOCK - 8..].copy_from_slice(&bits.to_be_bytes());
    compress(&mut h, &blk);
    let mut out = [0u8; DIGEST_BYTES];
    for (j, w) in h.iter().enumerate() {
        out[j * 4..j * 4 + 4].copy_from_slice(&w.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(d: &[u8; DIGEST_BYTES]) -> [u8; 64] {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = [0u8; 64];
        for (i, b) in d.iter().enumerate() {
            out[i * 2] = HEX[(b >> 4) as usize];
            out[i * 2 + 1] = HEX[(b & 0x0f) as usize];
        }
        out
    }

    #[test]
    fn fips_180_4_abc_vector() {
        // FIPS 180-4 官方示例：SHA-256("abc")
        let want = b"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(&hex(&digest(b"abc"))[..], &want[..]);
    }

    #[test]
    fn fips_180_4_empty_vector() {
        let want = b"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(&hex(&digest(b""))[..], &want[..]);
    }

    #[test]
    fn fips_180_4_448_bit_vector() {
        // 官方 448 位（56 字节）向量：正好踩在「rem >= BLOCK-8」那条边界上
        let msg = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(msg.len(), 56);
        let want = b"248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1";
        assert_eq!(&hex(&digest(msg))[..], &want[..]);
    }

    #[test]
    fn padding_boundaries_all_agree_with_known_lengths() {
        // 55/56/63/64/119/120 这六个长度各走不同块数；只测 "abc" 会让补位错静默通过。
        // 判据：同一条消息多一个字节，摘要必须变；且 55 与 56 必须不同（不同块数）。
        let base = [0x61u8; 200];
        let d55 = digest(&base[..55]);
        let d56 = digest(&base[..56]);
        let d63 = digest(&base[..63]);
        let d64 = digest(&base[..64]);
        assert_ne!(d55, d56);
        assert_ne!(d63, d64);
        assert_ne!(d55, d63);
        assert_ne!(digest(&base[..119]), digest(&base[..120]));
    }

    #[test]
    fn single_bit_flip_changes_digest() {
        let a = digest(b"aurora-os");
        let mut m = *b"aurora-os";
        m[0] ^= 0x01;
        assert_ne!(a, digest(&m));
    }
}
