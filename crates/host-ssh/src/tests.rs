//! ADR-382 的判据（E1–E5）+ ADR-381 的 N1–N8。

// 测试在宿主机上跑：`no_std` 库的测试需要显式引入 std 与 alloc。
extern crate std;
extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;

use crate::cipher::{CipherError, Keys, LEN_BYTES, TAG_BYTES};
use crate::kex::{Kex, KexError};
use crate::wire::{decode, encode, get_string, put_string, WireError, BLOCK, MAX_PACKET, MIN_PAD};

fn keys() -> Keys {
    let mut b = [0u8; 64];
    for (i, x) in b.iter_mut().enumerate() {
        *x = i as u8;
    }
    Keys::from_kdf_bytes(&b)
}

/// E1：长度字段确实被加密（与明文不同）。
#[test]
fn e1_length_is_encrypted() {
    let k = keys();
    let pt = vec![0u8; 32];
    let mut out = [0u8; 128];
    let n = k.seal(0, &pt, &mut out).expect("seal");
    assert_eq!(n, LEN_BYTES + 32 + TAG_BYTES);
    let plain_len = (32u32).to_be_bytes();
    assert_ne!(&out[..LEN_BYTES], &plain_len[..], "长度字段必须被加密");
}

/// E2：往返。
#[test]
fn e2_roundtrip() {
    let k = keys();
    for len in [0usize, 1, 15, 16, 17, 100] {
        let pt: Vec<u8> = (0..len).map(|i| i as u8).collect();
        let mut ct = [0u8; 256];
        let n = k.seal(7, &pt, &mut ct).expect("seal");
        let mut back = [0u8; 256];
        let m = k.open(7, &ct[..n], &mut back).expect("open");
        assert_eq!(m, len);
        assert_eq!(&back[..m], &pt[..]);
    }
}

/// E3：**篡改长度字段 ⇒ MAC 失败**（证 MAC 覆盖了长度）。
#[test]
fn e3_tamper_length_bad_mac() {
    let k = keys();
    let pt = vec![0xAAu8; 32];
    let mut ct = [0u8; 128];
    let n = k.seal(1, &pt, &mut ct).expect("seal");
    // 翻掉长度字段的一位
    ct[0] ^= 0x01;
    let mut out = [0u8; 128];
    assert_eq!(k.open(1, &ct[..n], &mut out), Err(CipherError::BadMac));
}

/// E4：**篡改载荷 ⇒ MAC 失败**。
#[test]
fn e4_tamper_payload_bad_mac() {
    let k = keys();
    let pt = vec![0xBBu8; 32];
    let mut ct = [0u8; 128];
    let n = k.seal(2, &pt, &mut ct).expect("seal");
    ct[LEN_BYTES + 5] ^= 0x80;
    let mut out = [0u8; 128];
    assert_eq!(k.open(2, &ct[..n], &mut out), Err(CipherError::BadMac));
}

/// E5：**用错序号 ⇒ 解密失败**（证序号真的进了 nonce）。
#[test]
fn e5_wrong_seq_fails() {
    let k = keys();
    let pt = vec![0xCCu8; 32];
    let mut ct = [0u8; 128];
    let n = k.seal(10, &pt, &mut ct).expect("seal");
    let mut out = [0u8; 128];
    // 用序号 11 去解序号 10 的包：MAC 应该失败。
    assert_eq!(k.open(11, &ct[..n], &mut out), Err(CipherError::BadMac));
}

/// **E6：MAC 必须覆盖长度字段 —— 用独立的第二台仪器判。**
///
/// ## 为什么这条不能用「seal 再 open」判
///
/// 实测：把 `mac()` 里的 `update_padded(enc_len)` 删掉，`e3` **仍然通过** ——
/// 因为 `seal` 与 `open` 调同一个 `mac`，改一处两边都变，**自洽**。
///
/// 所以这里**手工按规格重算一遍 MAC**（draft §4：Poly1305 覆盖
/// `加密长度 || 密文`），与 `seal` 输出比对。这是**同一规格的第二份实现**，
/// 不是同一份代码调两次。
#[test]
fn e6_mac_covers_length_independently() {
    use chacha20::cipher::{KeyIvInit, StreamCipher, StreamCipherSeek};
    use chacha20::cipher::generic_array::GenericArray;
    use chacha20::ChaCha20Legacy;
    use poly1305::universal_hash::{KeyInit as _, UniversalHash as _};
    use poly1305::{Key as PolyKey, Poly1305};

    let k = keys();
    let pt = vec![0x11u8; 20];
    let mut ct = [0u8; 128];
    let n = k.seal(3, &pt, &mut ct).expect("seal");
    assert_eq!(n, LEN_BYTES + 20 + TAG_BYTES);

    // 独立重算：K_2 = 字节 0..32，nonce = seq 大端 8 字节。
    let mut kdf = [0u8; 64];
    for (i, x) in kdf.iter_mut().enumerate() {
        *x = i as u8;
    }
    let k2 = &kdf[..32];
    let nonce = (3u64).to_be_bytes();

    // Poly1305 一次性密钥 = K_2 + nonce + 计数器 0 的前 32 字节。
    let mut block = [0u8; 32];
    let mut c = ChaCha20Legacy::new(
        GenericArray::from_slice(k2),
        GenericArray::from_slice(&nonce),
    );
    c.seek(0);
    c.apply_keystream(&mut block);
    let pk = *PolyKey::from_slice(&block);

    let mut p = Poly1305::new(&pk);
    // **关键**：先喂加密长度，再喂密文（draft §4）。
    p.update_padded(&ct[..LEN_BYTES]);
    p.update_padded(&ct[LEN_BYTES..LEN_BYTES + 20]);
    let tag = p.finalize();

    assert_eq!(
        &ct[LEN_BYTES + 20..n],
        tag.as_slice(),
        "MAC 必须等于「加密长度 || 密文」的 Poly1305"
    );
}

/// 额外：不同序号的密文不同（nonce 真的在变）。
#[test]
fn extra_seq_changes_ciphertext() {
    let k = keys();
    let pt = vec![0xDDu8; 32];
    let mut a = [0u8; 128];
    let mut b = [0u8; 128];
    k.seal(0, &pt, &mut a).expect("a");
    k.seal(1, &pt, &mut b).expect("b");
    assert_ne!(&a[..LEN_BYTES + 32], &b[..LEN_BYTES + 32]);
}

// ---------------------------------------------------------------- ADR-381

/// N1：输出长度是 8 的倍数。
#[test]
fn n1_block_aligned() {
    let mut out = [0u8; 256];
    for len in 0..40usize {
        let payload = vec![0xAAu8; len];
        let n = encode(&mut out, &payload).expect("encode");
        assert_eq!(n % BLOCK, 0, "len={len} 时 {n} 不是 {BLOCK} 的倍数");
    }
}

/// N2：填充至少 MIN_PAD。
#[test]
fn n2_min_padding() {
    let mut out = [0u8; 256];
    for len in 0..40usize {
        let payload = vec![0u8; len];
        let n = encode(&mut out, &payload).expect("encode");
        let pad = out[4] as usize;
        assert!(pad >= MIN_PAD, "len={len} 时 pad={pad} < {MIN_PAD}");
        assert_eq!(n, 4 + 1 + len + pad);
    }
}

/// N3：往返。
#[test]
fn n3_roundtrip() {
    let mut out = [0u8; 256];
    for len in 0..40usize {
        let payload: Vec<u8> = (0..len).map(|i| i as u8).collect();
        let n = encode(&mut out, &payload).expect("encode");
        let (got, used) = decode(&out[..n]).expect("decode");
        assert_eq!(used, n);
        assert_eq!(got, &payload[..], "len={len}");
    }
}

/// N4：超长拒绝。
#[test]
fn n4_too_long() {
    let big = vec![0u8; MAX_PACKET];
    let mut out = vec![0u8; MAX_PACKET + 64];
    assert_eq!(encode(&mut out, &big), Err(WireError::TooLong));
}

/// N5：padding < MIN_PAD 的报文被拒。
#[test]
fn n5_bad_padding() {
    let mut buf = [0u8; 16];
    buf[0..4].copy_from_slice(&8u32.to_be_bytes());
    buf[4] = 2; // pad = 2 < 4
    assert_eq!(decode(&buf), Err(WireError::BadPadding));
}

/// N6：string 往返。
#[test]
fn n6_string_roundtrip() {
    let mut out = [0u8; 64];
    let s = b"hello-ssh";
    let n = put_string(&mut out, 0, s).expect("put");
    let (got, used) = get_string(&out[..n]).expect("get");
    assert_eq!(used, n);
    assert_eq!(got, s);
}

/// N7：双方算出同一个共享秘密（**核心判据**）。
#[test]
fn n7_shared_secret_matches() {
    let mut a = Kex::new([1u8; 32]);
    let mut b = Kex::new([2u8; 32]);
    let apub = a.public_bytes();
    let bpub = b.public_bytes();
    a.accept(bpub).expect("a accept");
    b.accept(apub).expect("b accept");
    let sa = a.shared_secret().expect("a secret");
    let sb = b.shared_secret().expect("b secret");
    assert_eq!(sa, sb, "双方共享秘密必须相同");
    assert!(sa.iter().any(|&x| x != 0));
}

/// N8：全零公钥（低阶点）被拒。
#[test]
fn n8_low_order_rejected() {
    let mut a = Kex::new([3u8; 32]);
    assert_eq!(a.accept([0u8; 32]), Err(KexError::LowOrderPoint));
}

/// 额外：没 accept 就取 secret 返回 None（不 panic）。
#[test]
fn extra_no_accept_no_secret() {
    let a = Kex::new([4u8; 32]);
    assert!(a.shared_secret().is_none());
}
