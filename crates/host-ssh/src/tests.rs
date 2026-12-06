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

// ---------------------------------------------------------------- ADR-383

use crate::auth::{build_signed_data, parse_ed25519_blob, verify_publickey, AuthError};
use crate::channel::{decode_data_header, encode_data_header, encode_exec_request};
use crate::kdf::{derive, put_mpint, Label};

/// D1：`mpint` 最高位为 1 时补 `0x00`。
#[test]
fn d1_mpint_high_bit_padding() {
    let mut out = [0u8; 16];
    // 0x80 最高位为 1 ⇒ 要补 0x00
    let n = put_mpint(&mut out, 0, &[0x80]).expect("put");
    assert_eq!(n, 6);
    assert_eq!(&out[..4], &2u32.to_be_bytes());
    assert_eq!(&out[4..6], &[0x00, 0x80]);
    // 0x7F 最高位为 0 ⇒ 不补
    let n = put_mpint(&mut out, 0, &[0x7F]).expect("put");
    assert_eq!(n, 5);
    assert_eq!(&out[4..5], &[0x7F]);
}

/// D2：`mpint` 值为 0 ⇒ 零长度。
#[test]
fn d2_mpint_zero_is_empty() {
    let mut out = [0u8; 16];
    let n = put_mpint(&mut out, 0, &[0]).expect("put");
    assert_eq!(n, 4);
    assert_eq!(&out[..4], &0u32.to_be_bytes());
    // 前导零也要去掉
    let n = put_mpint(&mut out, 0, &[0, 0, 0x01]).expect("put");
    assert_eq!(n, 5);
    assert_eq!(&out[4..5], &[0x01]);
}

/// D3：同一输入派生结果稳定。
#[test]
fn d3_derive_stable() {
    let k = [0x11u8; 32];
    let h = [0x22u8; 32];
    let sid = h;
    let mut a = [0u8; 32];
    let mut b = [0u8; 32];
    derive(&k, &h, &sid, Label::KeyC2S, 32, &mut a).expect("a");
    derive(&k, &h, &sid, Label::KeyC2S, 32, &mut b).expect("b");
    assert_eq!(a, b);
}

/// D4：六个标签派生出两两不同的密钥。
#[test]
fn d4_labels_differ() {
    let k = [0x33u8; 32];
    let h = [0x44u8; 32];
    let sid = h;
    let labels = [Label::IvC2S, Label::IvS2C, Label::KeyC2S, Label::KeyS2C, Label::MacC2S, Label::MacS2C];
    let mut seen: Vec<[u8; 32]> = Vec::new();
    for l in labels {
        let mut out = [0u8; 32];
        derive(&k, &h, &sid, l, 32, &mut out).expect("derive");
        assert!(!seen.contains(&out), "标签 {:?} 派生出了重复的密钥", l);
        seen.push(out);
    }
    assert_eq!(seen.len(), 6);
}

/// D5：超 HASH 长度时正确扩展（K2/K3 链）。
#[test]
fn d5_derive_extends() {
    let k = [0x55u8; 32];
    let h = [0x66u8; 32];
    let sid = h;
    let mut long = [0u8; 96];
    derive(&k, &h, &sid, Label::KeyC2S, 96, &mut long).expect("derive");
    // 前 32 字节应该与派生 32 字节时相同（K1 一样）
    let mut short = [0u8; 32];
    derive(&k, &h, &sid, Label::KeyC2S, 32, &mut short).expect("short");
    assert_eq!(&long[..32], &short[..]);
    // 后 64 字节不应该全是 0（真的扩展了）
    assert!(long[32..].iter().any(|&x| x != 0), "扩展段全是 0 ⇒ 没有真的扩展");
    // 三段应该两两不同
    assert_ne!(&long[..32], &long[32..64]);
    assert_ne!(&long[32..64], &long[64..96]);
}

/// D6 / D7：Ed25519 验签。
#[test]
fn d6_d7_ed25519_verify() {
    use ed25519_dalek::{Signer, SigningKey};

    // 用固定种子造一对密钥（测试里不需要真随机）。
    let sk = SigningKey::from_bytes(&[7u8; 32]);
    let vk = sk.verifying_key();
    let vkb = vk.to_bytes();

    // 造 SSH 公钥 blob：string "ssh-ed25519" || string key
    let mut blob = Vec::new();
    blob.extend_from_slice(&11u32.to_be_bytes());
    blob.extend_from_slice(b"ssh-ed25519");
    blob.extend_from_slice(&32u32.to_be_bytes());
    blob.extend_from_slice(&vkb);

    // 解析
    let parsed = parse_ed25519_blob(&blob).expect("parse");
    assert_eq!(parsed.to_bytes(), vkb);

    // 造签名数据
    let sid = [0x99u8; 32];
    let user = b"aurora";
    let service = b"ssh-connection";
    let mut data = [0u8; 512];
    let n = build_signed_data(&mut data, &sid, user, service, &blob).expect("build");
    let sig = sk.sign(&data[..n]);

    // D6：正确签名通过
    verify_publickey(&blob, &sid, user, service, &sig.to_bytes()).expect("verify");

    // D6 反面：错误签名拒绝
    let mut bad = sig.to_bytes();
    bad[0] ^= 0xFF;
    assert_eq!(
        verify_publickey(&blob, &sid, user, service, &bad),
        Err(AuthError::VerifyFailed)
    );

    // D8：字段顺序错了（换 service）⇒ 真签名也验不过
    assert_eq!(
        verify_publickey(&blob, &sid, user, b"ssh-other", &sig.to_bytes()),
        Err(AuthError::VerifyFailed)
    );
}

/// D8：签名数据的字段顺序（逐字节核对）。
#[test]
fn d8_signed_data_layout() {
    let sid = [0xAAu8; 4];
    let user = b"u";
    let service = b"s";
    let blob = b"K";
    let mut data = [0u8; 128];
    let n = build_signed_data(&mut data, &sid, user, service, blob).expect("build");
    // string sid(4) + byte 50 + string user + string service + string "publickey"
    // + boolean + string "ssh-ed25519" + string blob
    let mut want: Vec<u8> = Vec::new();
    want.extend_from_slice(&4u32.to_be_bytes());
    want.extend_from_slice(&sid);
    want.push(50);
    want.extend_from_slice(&1u32.to_be_bytes());
    want.extend_from_slice(user);
    want.extend_from_slice(&1u32.to_be_bytes());
    want.extend_from_slice(service);
    want.extend_from_slice(&9u32.to_be_bytes());
    want.extend_from_slice(b"publickey");
    want.push(1);
    want.extend_from_slice(&11u32.to_be_bytes());
    want.extend_from_slice(b"ssh-ed25519");
    want.extend_from_slice(&1u32.to_be_bytes());
    want.extend_from_slice(blob);
    assert_eq!(&data[..n], &want[..], "签名数据的字段顺序必须与 RFC 4252 §7 一致");
}

/// 额外：channel 编解码往返。
#[test]
fn extra_channel_roundtrip() {
    let mut out = [0u8; 64];
    let n = encode_data_header(&mut out, 7, 100).expect("enc");
    assert_eq!(n, 9);
    let h = decode_data_header(&out[..n]).expect("dec");
    assert_eq!(h.recipient, 7);
    assert_eq!(h.len, 100);

    let n = encode_exec_request(&mut out, 3, b"ls", true).expect("exec");
    assert_eq!(n, 17 + 2);
    assert_eq!(&out[4..8], &4u32.to_be_bytes());
    assert_eq!(&out[8..12], b"exec");
    assert_eq!(out[12], 1);
}
