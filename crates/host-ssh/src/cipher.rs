//! `chacha20-poly1305@openssh.com` 的加解密（ADR-382）。
//!
//! ## **这不是标准 AEAD**
//!
//! 规格见 `draft-josefsson-ssh-chacha20-poly1305-openssh-00` §3/§4。与标准
//! `ChaCha20Poly1305` 的差别：
//!
//! | 项 | 标准 AEAD | 本 cipher |
//! |---|---|---|
//! | 密钥 | 1 个 | **2 个**：`K_1`（长度）+ `K_2`（载荷与 MAC） |
//! | 长度字段 | AAD | **单独用 `K_1` 流加密** |
//! | Poly1305 覆盖 | 密文 | **`加密长度 || 密文`** |
//! | 块计数器 | 0 | `K_1` 恒 0；`K_2` 取 MAC key 用 0、加密用 **1** |
//!
//! **为什么这样设计**（draft §3 原文）：用独立密钥加密长度，使攻击者无法把包长处理
//! 当作解密 oracle 去获知载荷内容或 MAC。这是**安全属性**，照抄标准 AEAD 会丢掉它。

use chacha20::cipher::{KeyIvInit, StreamCipher, StreamCipherSeek};
use chacha20::cipher::generic_array::GenericArray;
use poly1305::universal_hash::UniversalHash as _;
// **必须用 `ChaCha20Legacy`**：它是原始 ChaCha20（**64 位 nonce**，djb 变体）。
// `ChaCha20` 是 RFC 7539 变体（96 位 nonce），用它会让 `GenericArray::from_slice`
// 在长度断言处 panic（实测：left 8 / right 12）。
// OpenSSH 的 `chacha20-poly1305@openssh.com` 用的是 64 位 nonce。
use chacha20::ChaCha20Legacy;
use poly1305::universal_hash::{KeyInit as _, UniversalHash};
use poly1305::{Poly1305, Key as PolyKey};

/// 长度字段的字节数。
pub const LEN_BYTES: usize = 4;
/// Poly1305 标签的字节数。
pub const TAG_BYTES: usize = 16;

/// 解密失败原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CipherError {
    /// 报文太短（连长度 + 标签都不够）。
    TooShort,
    /// **MAC 校验失败**。这是最重要的一条：长度或载荷被篡改，或序号错。
    BadMac,
    /// 输出缓冲不够。
    NoSpace,
}

/// 一个方向的会话密钥（`K_1` 与 `K_2`）。
///
/// **两个方向各有一对**（RFC 4253 §7.2）：本端发送用一对，接收用另一对。
pub struct Keys {
    k1: [u8; 32],
    k2: [u8; 32],
}

impl Keys {
    /// 从 KEX 派生出的 64 字节建一对密钥（前 32 = `K_2`，后 32 = `K_1`）。
    ///
    /// **顺序容易搞反**：draft §3 说「This forms two 256 bit keys (K_1 and K_2)」，
    /// 而 SSH 的密钥派生把**第一个** 32 字节给 `K_2`（用于载荷与 MAC），第二个给 `K_1`
    /// （只用于长度）。这里按「先 K_2 后 K_1」的字节顺序收。
    pub fn from_kdf_bytes(b: &[u8; 64]) -> Self {
        let mut k2 = [0u8; 32];
        let mut k1 = [0u8; 32];
        k2.copy_from_slice(&b[..32]);
        k1.copy_from_slice(&b[32..]);
        Self { k1, k2 }
    }

    /// 序号 → ChaCha20 的 64 位 nonce（SSH wire 大端）。
    fn nonce(seq: u32) -> [u8; 8] {
        (seq as u64).to_be_bytes()
    }

    /// 用 `K_1` 加密/解密长度字段（流加密，加解密同操作）。
    fn len_crypt(&self, seq: u32, buf: &mut [u8; LEN_BYTES]) {
        let n = Self::nonce(seq);
        let mut c = ChaCha20Legacy::new(GenericArray::from_slice(&self.k1), GenericArray::from_slice(&n));
        c.apply_keystream(buf);
    }

    /// 用 `K_2` 加密/解密载荷，块计数器从 `counter` 开始。
    fn payload_crypt(&self, seq: u32, counter: u32, buf: &mut [u8]) {
        let n = Self::nonce(seq);
        let mut c = ChaCha20Legacy::new(GenericArray::from_slice(&self.k2), GenericArray::from_slice(&n));
        // 块计数器：ChaCha20 的计数器单位是 64 字节块，所以要乘 64。
        c.seek(counter as u64 * 64);
        c.apply_keystream(buf);
    }

    /// 生成这个报文的 Poly1305 一次性密钥（`K_2` + 序号 nonce + 计数器 0 的前 32 字节）。
    fn poly_key(&self, seq: u32) -> PolyKey {
        let mut block = [0u8; 32];
        self.payload_crypt(seq, 0, &mut block);
        *PolyKey::from_slice(&block)
    }

    /// 算 MAC：Poly1305 覆盖 **`加密后的长度 || 密文`**（draft §4）。
    fn mac(&self, seq: u32, enc_len: &[u8; LEN_BYTES], ct: &[u8]) -> [u8; TAG_BYTES] {
        let mut p = Poly1305::new(&self.poly_key(seq));
        // **先喂加密长度，再喂密文** —— 顺序不能反。
        p.update_padded(enc_len);
        p.update_padded(ct);
        let tag = p.finalize();
        let mut out = [0u8; TAG_BYTES];
        out.copy_from_slice(tag.as_slice());
        out
    }

    /// 加密一个明文载荷，输出 `加密长度 || 密文 || 标签`。
    ///
    /// 返回写进 `out` 的字节数（`4 + pt.len() + 16`）。
    pub fn seal(&self, seq: u32, pt: &[u8], out: &mut [u8]) -> Result<usize, CipherError> {
        let need = LEN_BYTES + pt.len() + TAG_BYTES;
        if out.len() < need {
            return Err(CipherError::NoSpace);
        }
        // ① 明文长度 = `padding_length(1) + payload`，**不含** `packet_length` 那 4 字节
        //    （那是被加密的那 4 字节本身）。
        let mut enc_len = (pt.len() as u32).to_be_bytes();
        self.len_crypt(seq, &mut enc_len);
        out[..LEN_BYTES].copy_from_slice(&enc_len);
        // ② 密文 = 载荷用 K_2、计数器 1 起。
        out[LEN_BYTES..LEN_BYTES + pt.len()].copy_from_slice(pt);
        self.payload_crypt(seq, 1, &mut out[LEN_BYTES..LEN_BYTES + pt.len()]);
        // ③ MAC 覆盖「加密长度 || 密文」。
        let tag = self.mac(seq, &enc_len, &out[LEN_BYTES..LEN_BYTES + pt.len()]);
        out[LEN_BYTES + pt.len()..need].copy_from_slice(&tag);
        Ok(need)
    }

    /// 解密一个报文（`加密长度 || 密文 || 标签`），**先验 MAC 再解密**（draft §4）。
    pub fn open(&self, seq: u32, packet: &[u8], out: &mut [u8]) -> Result<usize, CipherError> {
        if packet.len() < LEN_BYTES + TAG_BYTES {
            return Err(CipherError::TooShort);
        }
        let mut enc_len = [0u8; LEN_BYTES];
        enc_len.copy_from_slice(&packet[..LEN_BYTES]);
        let ct = &packet[LEN_BYTES..packet.len() - TAG_BYTES];
        let tag = &packet[packet.len() - TAG_BYTES..];
        // ① **先验 MAC**：这是安全边界 —— 验过之前不碰载荷。
        let want = self.mac(seq, &enc_len, ct);
        // 常量时间比较（`poly1305` 的 `verify` 内部就是这样做的等价物）。
        let mut diff = 0u8;
        for i in 0..TAG_BYTES {
            diff |= want[i] ^ tag[i];
        }
        if diff != 0 {
            return Err(CipherError::BadMac);
        }
        // ② 解密长度。
        let mut len = enc_len;
        self.len_crypt(seq, &mut len);
        let plain_len = u32::from_be_bytes(len) as usize;
        if plain_len != ct.len() {
            return Err(CipherError::BadMac);
        }
        if out.len() < plain_len {
            return Err(CipherError::NoSpace);
        }
        // ③ 解密载荷。
        out[..plain_len].copy_from_slice(ct);
        self.payload_crypt(seq, 1, &mut out[..plain_len]);
        Ok(plain_len)
    }
}
