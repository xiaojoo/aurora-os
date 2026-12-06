//! ADR-381 的判据（N1–N8）。

// 测试在宿主机上跑：`no_std` 库的测试需要显式引入 std 与 alloc。
extern crate std;
extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use crate::kex::{Kex, KexError};
use crate::wire::{decode, encode, get_string, put_string, WireError, BLOCK, MAX_PACKET, MIN_PAD};

/// N1：输出长度是 8 的倍数。
#[test]
fn n1_block_aligned() {
    let mut out = [0u8; 256];
    for len in 0..40usize {
        let payload = vec![0xAAu8; len];
        let n = encode(&mut out, &payload).expect("encode");
        assert_eq!(n % BLOCK, 0, "len={len} 时 {n} 不是 {BLOCK} 的倍数");
        assert_eq!((4 + n - 4) % BLOCK, 0);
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
    // 且不是全零（否则就是低阶点）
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
