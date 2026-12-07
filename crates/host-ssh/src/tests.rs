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

// ---------------------------------------------------------------- ADR-384

use crate::kex::exchange_hash;

fn sample_h_args() -> (&'static [u8], &'static [u8], &'static [u8], &'static [u8], &'static [u8], [u8; 32], [u8; 32], [u8; 32]) {
    (
        b"SSH-2.0-Client",
        b"SSH-2.0-Aurora_1.0",
        b"KEXINIT-C",
        b"KEXINIT-S",
        b"HOSTKEY",
        [0x80u8; 32], // Q_C：最高位为 1，专门用来咬「mpint 会多补 0x00」
        [0xFFu8; 32], // Q_S：同上
        [0x7Fu8; 32], // K：最高位为 0
    )
}

/// H1：`Q_C`/`Q_S` 按 **string** 编码（32 字节 + 4 长度）。
///
/// 做法：把同样的字段按 `string` 手工拼一遍，与 `exchange_hash` 的结果比。
/// 若实现误用 mpint（最高位为 1 时补零），结果会不同。
#[test]
fn h1_q_is_string_not_mpint() {
    use sha2::{Digest, Sha256};
    let (vc, vs, ic, is, ks, qc, qs, k) = sample_h_args();
    let mut got = [0u8; 32];
    assert!(exchange_hash(&mut got, vc, vs, ic, is, ks, &qc, &qs, &k));

    // 手工按 string 拼（Q 是 32 字节固定长度，不加 mpint 的补零）
    let mut d = Sha256::new();
    for s in [vc, vs, ic, is, ks] {
        d.update((s.len() as u32).to_be_bytes());
        d.update(s);
    }
    for q in [&qc[..], &qs[..]] {
        assert_eq!(q.len(), 32);
        d.update(32u32.to_be_bytes());
        d.update(q);
    }
    // K 按 mpint（最高位 0x7F < 0x80 ⇒ 不补零）
    d.update(32u32.to_be_bytes());
    d.update(&k[..]);
    let want = d.finalize();
    assert_eq!(&got[..], &want[..], "Q 必须按 string 编码");

    // 反面：若按 mpint 编码（补零），结果**必须不同**
    let mut d2 = Sha256::new();
    for s in [vc, vs, ic, is, ks] {
        d2.update((s.len() as u32).to_be_bytes());
        d2.update(s);
    }
    for q in [&qc[..], &qs[..]] {
        // mpint：最高位为 1 ⇒ 33 字节，前面补 0x00
        d2.update(33u32.to_be_bytes());
        d2.update([0u8]);
        d2.update(q);
    }
    d2.update(32u32.to_be_bytes());
    d2.update(&k[..]);
    let wrong = d2.finalize();
    assert_ne!(&got[..], &wrong[..], "string 与 mpint 两种编码必须给出不同的 H");
}

/// H2：字段顺序与 RFC 5656 §4 逐字节一致。
#[test]
fn h2_field_order() {
    let (vc, vs, ic, is, ks, qc, qs, k) = sample_h_args();
    let mut got = [0u8; 32];
    assert!(exchange_hash(&mut got, vc, vs, ic, is, ks, &qc, &qs, &k));
    // 换两个字段（i_c 与 i_s）⇒ H 必须不同
    let mut swapped = [0u8; 32];
    assert!(exchange_hash(&mut swapped, vc, vs, is, ic, ks, &qc, &qs, &k));
    assert_ne!(got, swapped, "I_C 与 I_S 顺序不能换");
}

/// H3：双方算出同一个 H（端到端的 KEX 一半）。
#[test]
fn h3_both_sides_same_h() {
    let (vc, vs, ic, is, ks, qc, qs, k) = sample_h_args();
    let mut a = [0u8; 32];
    let mut b = [0u8; 32];
    assert!(exchange_hash(&mut a, vc, vs, ic, is, ks, &qc, &qs, &k));
    assert!(exchange_hash(&mut b, vc, vs, ic, is, ks, &qc, &qs, &k));
    assert_eq!(a, b);
}

/// H4：`K` 按 **mpint** 编码（最高位为 1 时补零）。
#[test]
fn h4_k_is_mpint() {
    use sha2::{Digest, Sha256};
    let (vc, vs, ic, is, ks, qc, qs, _) = sample_h_args();
    // 把 K 的最高位设成 1 ⇒ mpint 要补 0x00
    let k = [0x80u8; 32];
    let mut got = [0u8; 32];
    assert!(exchange_hash(&mut got, vc, vs, ic, is, ks, &qc, &qs, &k));

    let mut d = Sha256::new();
    for s in [vc, vs, ic, is, ks] {
        d.update((s.len() as u32).to_be_bytes());
        d.update(s);
    }
    for q in [&qc[..], &qs[..]] {
        d.update(32u32.to_be_bytes());
        d.update(q);
    }
    // mpint：33 字节，前面 0x00
    d.update(33u32.to_be_bytes());
    d.update([0u8]);
    d.update(&k[..]);
    let want = d.finalize();
    assert_eq!(&got[..], &want[..], "K 必须按 mpint 编码（最高位为 1 时补零）");
}

/// H5：改任一字段 ⇒ H 变化。
#[test]
fn h5_every_field_matters() {
    let (vc, vs, ic, is, ks, qc, qs, k) = sample_h_args();
    let mut base = [0u8; 32];
    assert!(exchange_hash(&mut base, vc, vs, ic, is, ks, &qc, &qs, &k));

    let mut v = [0u8; 32];
    // 改 V_C
    assert!(exchange_hash(&mut v, b"X", vs, ic, is, ks, &qc, &qs, &k));
    assert_ne!(base, v, "V_C 必须进哈希");
    // 改 K_S
    assert!(exchange_hash(&mut v, vc, vs, ic, is, b"X", &qc, &qs, &k));
    assert_ne!(base, v, "K_S 必须进哈希");
    // 改 Q_S 的一个字节
    let mut qs2 = qs;
    qs2[0] ^= 1;
    assert!(exchange_hash(&mut v, vc, vs, ic, is, ks, &qc, &qs2, &k));
    assert_ne!(base, v, "Q_S 必须进哈希");
}

/// **H6：端到端 —— 双方 KEX → 算 H → 派生密钥 ⇒ 两边的 K_1/K_2 相同。**
///
/// 这是「KDF 真能用」的直接证据：把 ADR-381 的 KEX、ADR-384 的 H、ADR-383 的 KDF
/// 串成一条链。
#[test]
fn h6_end_to_end_keys_match() {
    let vc: &[u8] = b"SSH-2.0-Client";
    let vs: &[u8] = b"SSH-2.0-Aurora_1.0";
    let ic: &[u8] = b"KEXINIT-C";
    let is: &[u8] = b"KEXINIT-S";
    let ks: &[u8] = b"HOSTKEY";

    // ① 双方各生成临时密钥对
    let mut client = Kex::new([0x11u8; 32]);
    let mut server = Kex::new([0x22u8; 32]);
    let qc = client.public_bytes();
    let qs = server.public_bytes();

    // ② 交换公钥
    client.accept(qs).expect("client accept");
    server.accept(qc).expect("server accept");
    let kc = client.shared_secret().expect("client K");
    let ks_ = server.shared_secret().expect("server K");
    assert_eq!(kc, ks_, "共享秘密必须相同");

    // ③ 双方各算 H（用同一个 K）
    let mut hc = [0u8; 32];
    let mut hs = [0u8; 32];
    assert!(exchange_hash(&mut hc, vc, vs, ic, is, ks, &qc, &qs, &kc));
    assert!(exchange_hash(&mut hs, vc, vs, ic, is, ks, &qc, &qs, &ks_));
    assert_eq!(hc, hs, "双方 H 必须相同");

    // ④ 用 H 做 session_id，双方各派生 64 字节（K_2 || K_1）
    let mut kb_c = [0u8; 64];
    let mut kb_s = [0u8; 64];
    derive(&kc, &hc, &hc, Label::KeyC2S, 64, &mut kb_c).expect("client kdf");
    derive(&ks_, &hs, &hs, Label::KeyC2S, 64, &mut kb_s).expect("server kdf");
    assert_eq!(kb_c, kb_s, "双方派生的密钥必须相同 —— 这是「KDF 真能用」的证据");

    // ⑤ 用派生出的密钥跑一次真实的加解密
    let ck = Keys::from_kdf_bytes(&kb_c);
    let sk = Keys::from_kdf_bytes(&kb_s);
    let pt = b"hello over ssh";
    let mut ct = [0u8; 128];
    let n = ck.seal(0, pt, &mut ct).expect("seal");
    let mut back = [0u8; 128];
    let m = sk.open(0, &ct[..n], &mut back).expect("open with peer key");
    assert_eq!(&back[..m], pt, "用对端派生的密钥必须能解开");
}

// ---------------------------------------------------------------- ADR-385

use crate::kexinit::{encode as kxe, negotiate, parse as kxp, KexInitError, MACS, MSG_KEXINIT, NAME_LISTS};

fn sample_lists() -> [&'static [&'static [u8]]; NAME_LISTS] {
    [
        crate::kexinit::KEX_ALGS,
        crate::kexinit::HOSTKEY_ALGS,
        crate::kexinit::CIPHERS,
        crate::kexinit::CIPHERS,
        MACS,
        MACS,
        crate::kexinit::COMPRESSIONS,
        crate::kexinit::COMPRESSIONS,
        &[],
        &[],
    ]
}

/// K1：报文号是 20，后 16 字节是 cookie。
#[test]
fn k1_header_and_cookie() {
    let mut out = [0u8; crate::kexinit::MAX_KEXINIT];
    let cookie = [0xABu8; 16];
    let n = kxe(&mut out, &cookie, sample_lists(), false).expect("encode");
    assert_eq!(out[0], MSG_KEXINIT);
    assert_eq!(20, MSG_KEXINIT);
    assert_eq!(&out[1..17], &cookie[..]);
    assert!(n > 17);
}

/// K2 / K3：10 个 name-list 编解码往返一致。
#[test]
fn k2_k3_roundtrip() {
    let mut out = [0u8; crate::kexinit::MAX_KEXINIT];
    let cookie = [0x11u8; 16];
    let n = kxe(&mut out, &cookie, sample_lists(), true).expect("encode");
    let k = kxp(&out[..n]).expect("parse");
    assert_eq!(k.lists[0], b"curve25519-sha256");
    assert_eq!(k.lists[1], b"ssh-ed25519");
    assert_eq!(k.lists[2], b"chacha20-poly1305@openssh.com");
    // MAC 是空 list（AEAD 不需要）
    assert_eq!(k.lists[4], b"");
    assert_eq!(k.lists[6], b"none");
    // 语言列表为空
    assert_eq!(k.lists[8], b"");
    assert_eq!(k.lists[9], b"");
    assert!(k.guess_follows);
}

/// K4：`reserved` 必须为 0。
#[test]
fn k4_reserved_must_be_zero() {
    let mut out = [0u8; crate::kexinit::MAX_KEXINIT];
    let cookie = [0x22u8; 16];
    let n = kxe(&mut out, &cookie, sample_lists(), false).expect("encode");
    // 篡改最后 4 字节（reserved）
    out[n - 1] = 1;
    assert!(matches!(kxp(&out[..n]), Err(KexInitError::BadReserved)));
}

/// K5：协商按**客户端顺序**优先。
#[test]
fn k5_client_order_wins() {
    // 客户端首选 B，服务端首选 A；两边都有 A 和 B ⇒ 选 B（客户端顺序）
    let c = b"B,A";
    let s = b"A,B";
    let got = negotiate(c, s, false).expect("neg");
    assert_eq!(got, b"B");
}

/// K6：无交集 ⇒ 失败（不许静默取第一个）。
#[test]
fn k6_no_common_fails() {
    let c = b"X,Y";
    let s = b"A,B";
    assert_eq!(negotiate(c, s, false), Err(KexInitError::NoCommonAlgorithm));
}

/// K7：`kex` 有猜测机制 —— 双方首项相同就用首项。
#[test]
fn k7_kex_guess() {
    // 双方首项都是 Z（且都在列表里）；按猜测应该直接选 Z
    let c = b"Z,A";
    let s = b"Z,B";
    let got = negotiate(c, s, true).expect("neg");
    assert_eq!(got, b"Z");
    // 换成非 kex 类别：仍按客户端顺序，也是 Z（因为首项相同）
    let got2 = negotiate(c, s, false).expect("neg");
    assert_eq!(got2, b"Z");
    // 但首项不同时，kex 的猜测不生效，回落到客户端顺序
    let c2 = b"A,Z";
    let s2 = b"Z,A";
    let got3 = negotiate(c2, s2, true).expect("neg");
    assert_eq!(got3, b"A");
}

/// **K8：编出的 KEXINIT 能喂进 `exchange_hash`**（与 ADR-384 串起来）。
#[test]
fn k8_kexinit_feeds_exchange_hash() {
    let mut ic = [0u8; crate::kexinit::MAX_KEXINIT];
    let mut is = [0u8; crate::kexinit::MAX_KEXINIT];
    let nc = kxe(&mut ic, &[0x01u8; 16], sample_lists(), false).expect("c");
    let ns = kxe(&mut is, &[0x02u8; 16], sample_lists(), false).expect("s");

    let vc: &[u8] = b"SSH-2.0-Client";
    let vs: &[u8] = b"SSH-2.0-Aurora_1.0";
    let ks: &[u8] = b"HOSTKEY";
    let qc = [0x33u8; 32];
    let qs = [0x44u8; 32];
    let k = [0x55u8; 32];

    let mut h = [0u8; 32];
    assert!(crate::kex::exchange_hash(
        &mut h, vc, vs, &ic[..nc], &is[..ns], ks, &qc, &qs, &k
    ));
    assert!(h.iter().any(|&x| x != 0), "H 不能全零");

    // 换 cookie ⇒ I_C 变 ⇒ H 必须变
    let mut ic2 = [0u8; crate::kexinit::MAX_KEXINIT];
    let nc2 = kxe(&mut ic2, &[0x99u8; 16], sample_lists(), false).expect("c2");
    let mut h2 = [0u8; 32];
    assert!(crate::kex::exchange_hash(
        &mut h2, vc, vs, &ic2[..nc2], &is[..ns], ks, &qc, &qs, &k
    ));
    assert_ne!(h, h2, "cookie 变了 I_C 就变，H 必须变");
}

// ---------------------------------------------------------------- ADR-412：认证闸

use crate::auth::{authenticate, Session, Verified};

/// 造 SSH 公钥 blob：`string "ssh-ed25519" || string key`（与 ADR-383 那几条同形）。
fn mk_ed25519_blob(vk: &ed25519_dalek::VerifyingKey, out: &mut [u8; 64]) -> usize {
    let kb = vk.to_bytes();
    let mut at = 0usize;
    out[at..at + 4].copy_from_slice(&11u32.to_be_bytes());
    at += 4;
    out[at..at + 11].copy_from_slice(b"ssh-ed25519");
    at += 11;
    out[at..at + 4].copy_from_slice(&32u32.to_be_bytes());
    at += 4;
    out[at..at + 32].copy_from_slice(&kb);
    at += 32;
    at
}


/// **A1：认证成功才产出 `Verified`；失败分支不产出。**
#[test]
fn a1_verified_only_on_success() {
    // 造一对真密钥
    let sk = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    let vk = sk.verifying_key();
    let mut blob = [0u8; 64];
    let n = mk_ed25519_blob(&vk, &mut blob);
    let sid = b"session-1";
    let user = b"admin";
    let service = b"ssh-connection";
    let mut data = [0u8; 512];
    let dn = crate::auth::build_signed_data(&mut data, sid, user, service, &blob[..n]).expect("data");
    use ed25519_dalek::Signer;
    let sig = sk.sign(&data[..dn]);

    let ok = authenticate(&blob[..n], sid, user, service, &sig.to_bytes());
    assert!(ok.is_ok(), "正确签名必须产出 Verified");
    assert_eq!(ok.expect("v").user(), user, "A3：证明必须属于请求的那个用户");

    // 错签名 ⇒ 不产出
    let mut bad = sig.to_bytes();
    bad[0] ^= 0xFF;
    assert!(authenticate(&blob[..n], sid, user, service, &bad).is_err(), "坏签名不许产出 Verified");

    // 错用户名 ⇒ 不产出（签名覆盖了 user）
    assert!(authenticate(&blob[..n], sid, b"other", service, &sig.to_bytes()).is_err(), "换用户名必须验签失败");
}

/// **A2：`Session` 只能由 `Verified` 构造。**
///
/// **这条判据的负样本是编译错误** —— 那正是它的价值。
/// 绕过它需要的不是「改一行」，而是「加一个公开构造函数」，而那在 review 里看得见。
#[test]
fn a2_session_requires_verified() {
    let sk = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
    let vk = sk.verifying_key();
    let mut blob = [0u8; 64];
    let n = mk_ed25519_blob(&vk, &mut blob);
    let sid = b"s2";
    let user = b"ops";
    let service = b"ssh-connection";
    let mut data = [0u8; 512];
    let dn = crate::auth::build_signed_data(&mut data, sid, user, service, &blob[..n]).expect("data");
    use ed25519_dalek::Signer;
    let sig = sk.sign(&data[..dn]);

    let proof: Verified = authenticate(&blob[..n], sid, user, service, &sig.to_bytes()).expect("auth");
    let session = Session::open(proof);
    assert_eq!(session.user(), user);
    // 下面这行**编译不过**，那就是 A2：
    //     let fake = Session { proof: todo!() };   // 字段私有
    //     let fake = Session::new();               // 没有这个函数
}

/// **A3：`Verified` 带的是请求里的那个用户。**
#[test]
fn a3_verified_carries_requested_user() {
    let sk = ed25519_dalek::SigningKey::from_bytes(&[11u8; 32]);
    let vk = sk.verifying_key();
    let mut blob = [0u8; 64];
    let n = mk_ed25519_blob(&vk, &mut blob);
    let sid = b"s3";
    let user = b"alice";
    let service = b"ssh-connection";
    let mut data = [0u8; 512];
    let dn = crate::auth::build_signed_data(&mut data, sid, user, service, &blob[..n]).expect("data");
    use ed25519_dalek::Signer;
    let sig = sk.sign(&data[..dn]);
    let p = authenticate(&blob[..n], sid, user, service, &sig.to_bytes()).expect("auth");
    assert_eq!(p.user(), b"alice", "不许串到别的用户");
}

/// **A4：不泄露用户是否存在**（§7.6 防用户名枚举）。
///
/// 用**同一个坏签名**分别对已知与未知用户验一次：
/// 两者必须返回**同一个错误** —— 否则攻击者能靠错误码枚举出哪些用户存在。
///
/// **第一版写错了**：用对应的签名验已知用户，当然通过（签名就是给它签的），
/// 于是 `e_known.is_err()` 断言失败。那是**判据写错**，不是实现错。
#[test]
fn a4_no_user_enumeration() {
    let sk = ed25519_dalek::SigningKey::from_bytes(&[13u8; 32]);
    let vk = sk.verifying_key();
    let mut blob = [0u8; 64];
    let n = mk_ed25519_blob(&vk, &mut blob);
    let sid = b"s4";
    let service = b"ssh-connection";
    let mut data = [0u8; 512];
    let dn = crate::auth::build_signed_data(&mut data, sid, b"known", service, &blob[..n]).expect("data");
    use ed25519_dalek::Signer;
    let mut bad = sk.sign(&data[..dn]).to_bytes();
    bad[0] ^= 0xFF;  // 坏签名

    // 同一个坏签名，分别对已知与未知用户
    let e_known = authenticate(&blob[..n], sid, b"known", service, &bad);
    let e_unknown = authenticate(&blob[..n], sid, b"nobody", service, &bad);
    assert!(e_known.is_err(), "坏签名必须拒");
    assert!(e_unknown.is_err(), "未知用户必须拒");
    // **两者必须是同一个错误** —— 否则可以枚举用户
    assert_eq!(
        e_known.err(),
        e_unknown.err(),
        "A4：已知/未知用户的失败必须不可区分（防用户名枚举）"
    );
}

// ---------------------------------------------------------------- ADR-435：服务端会话状态机

use crate::server::{Phase, Server, ServerError};

/// 造一个真实的 `Verified`（走 `authenticate`，不绕过类型闸）。
fn mk_verified() -> Verified<'static> {
    let sk = ed25519_dalek::SigningKey::from_bytes(&[11u8; 32]);
    let vk = sk.verifying_key();
    let mut blob = [0u8; 64];
    let n = mk_ed25519_blob(&vk, &mut blob);
    let sid: &'static [u8] = b"srv-1";
    let user: &'static [u8] = b"admin";
    let service: &'static [u8] = b"ssh-connection";
    let mut data = [0u8; 512];
    let dn = crate::auth::build_signed_data(&mut data, sid, user, service, &blob[..n]).expect("data");
    use ed25519_dalek::Signer;
    let sig = sk.sign(&data[..dn]);
    authenticate(&blob[..n], sid, user, service, &sig.to_bytes()).expect("verified")
}

/// **V1**：初始 `WaitVersion`，喂版本串后到 `WaitKexInit`。
#[test]
fn v1_version_advances_phase() {
    let mut s = Server::new();
    assert_eq!(s.phase(), Phase::WaitVersion);
    assert!(s.feed_version(b"SSH-2.0-OpenSSH_9.0").is_ok());
    assert_eq!(s.phase(), Phase::WaitKexInit);
    // 非 SSH 版本串被拒，阶段不动
    let mut t = Server::new();
    assert_eq!(t.feed_version(b"HTTP/1.1 200"), Err(ServerError::BadPhase));
    assert_eq!(t.phase(), Phase::WaitVersion);
}

/// **V2（承重）**：未认证时 `session()` 恒为 `None`。
#[test]
fn v2_no_session_before_auth() {
    let mut s = Server::new();
    assert!(s.session().is_none());
    let _ = s.feed_version(b"SSH-2.0-x");
    assert!(s.session().is_none(), "过版本不该产出会话");
    assert!(!s.is_authenticated());
}

/// **V3（承重）**：走完全流程后 `Authenticated` 且 `session()` 为 `Some`。
#[test]
fn v3_full_flow_reaches_authenticated() {
    let mut s = Server::new();
    assert!(s.feed_version(b"SSH-2.0-x").is_ok());
    // 造一个可解析的 KEXINIT：用本 crate 的 `encode`，每个 name-list 至少一项
    let mut buf = [0u8; 1024];
    let cookie = [0u8; 16];
    let one: &[&[u8]] = &[b"a"];
    let lists: [&[&[u8]]; crate::kexinit::NAME_LISTS] = [one; crate::kexinit::NAME_LISTS];
    let n = crate::kexinit::encode(&mut buf, &cookie, lists, false).expect("encode");
    assert!(s.feed_kexinit(&buf[..n]).is_ok());
    assert!(s.feed_kex_dh([3u8; 32]).is_ok());
    assert!(s.feed_newkeys().is_ok());
    assert_eq!(s.phase(), Phase::WaitAuth);
    let v = mk_verified();
    assert!(s.complete_auth(v).is_ok());
    assert_eq!(s.phase(), Phase::Authenticated);
    assert!(s.session().is_some(), "认证后必须有会话");
    assert_eq!(s.session().expect("s").user(), b"admin");
}

/// **V4（承重）**：未认证直接请求通道 ⇒ 拒绝。
#[test]
fn v4_channel_requires_auth() {
    let s = Server::new();
    assert_eq!(s.request_channel(), Err(ServerError::BadPhase));
    let mut t = Server::new();
    let _ = t.feed_version(b"SSH-2.0-x");
    assert_eq!(t.request_channel(), Err(ServerError::BadPhase), "未认证不许开通道");
}

/// **V5**：乱序（未 KEX 就发认证）⇒ 拒绝。
#[test]
fn v5_out_of_order_rejected() {
    let mut s = Server::new();
    // 还没过版本就发 KEXINIT
    assert_eq!(s.feed_kexinit(&[0u8; 16]), Err(ServerError::BadPhase));
    // 还没到 WaitAuth 就认证
    let _ = s.feed_version(b"SSH-2.0-x");
    let v = mk_verified();
    assert_eq!(s.complete_auth(v), Err(ServerError::BadPhase), "跳过 KEX 不许认证");
    assert!(s.session().is_none());
}
