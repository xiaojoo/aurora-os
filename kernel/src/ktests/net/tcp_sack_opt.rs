//! ADR-378：SACK 选项序列化的判据。

use crate::ktest;

/// ## 证什么
///
/// | # | 判据 | 负样本 |
/// |---|---|---|
/// | K1 | `sack = &[]` 时头部仍 20 字节、数据偏移 5 | 空也补 NOP ⇒ 偏移变 6 ⇒ 红 |
/// | K2 | `n = 1` 时选项 10 字节 + 2 字节 NOP，数据偏移 8 | 不补 NOP ⇒ 偏移非整数 ⇒ 红 |
/// | K3 | 块的 `l`/`r` 按**大端**写 | 小端 ⇒ 对端读错 ⇒ 红 |
/// | K4 | `n = 4` 时数据偏移 14（56 字节头） | 超 60 字节 ⇒ 红 |
/// | K5 | 带 SACK 时校验和仍正确（覆盖选项区） | 只算到 20 字节 ⇒ 校验和错 ⇒ 红 |
fn t_tcp_sack_opt() -> bool {
    use crate::network::tcp::{build_segment, TCP_HDR_MIN};
    use host_tcp::sack::{Block, MAX_BLOCKS};

    let sip = [10, 0, 2, 15];
    let dip = [10, 0, 2, 2];
    let mut buf = [0u8; 256];

    // ---- K1：不带 SACK
    let n1 = match build_segment(&mut buf, &sip, &dip, 1234, 80, 1000, 2000, 0x10, 8192, &[], &[]) {
        Some(n) => n,
        None => return false,
    };
    // 数据偏移在高 4 位：20 / 4 = 5
    let k1 = n1 == TCP_HDR_MIN && (buf[12] >> 4) == 5;

    // ---- K2：n = 1，选项 10 字节 + 2 NOP ⇒ 头 32 字节 ⇒ 偏移 8
    let one = [Block { l: 0x1111_2222, r: 0x3333_4444 }];
    let n2 = match build_segment(&mut buf, &sip, &dip, 1234, 80, 1000, 2000, 0x10, 8192, &[], &one) {
        Some(n) => n,
        None => return false,
    };
    let k2 = n2 == 32 && (buf[12] >> 4) == 8 && buf[20] == 5 && buf[21] == 10;

    // ---- K3：大端
    let k3 = buf[22] == 0x11 && buf[23] == 0x11 && buf[24] == 0x22 && buf[25] == 0x22
        && buf[26] == 0x33 && buf[27] == 0x33 && buf[28] == 0x44 && buf[29] == 0x44;

    // ---- K4：n = 4 ⇒ 选项 34 字节 + 2 NOP ⇒ 头 56 ⇒ 偏移 14
    let four = [
        Block { l: 1, r: 2 },
        Block { l: 3, r: 4 },
        Block { l: 5, r: 6 },
        Block { l: 7, r: 8 },
    ];
    let n4 = match build_segment(&mut buf, &sip, &dip, 1234, 80, 1000, 2000, 0x10, 8192, &[], &four) {
        Some(n) => n,
        None => return false,
    };
    let k4 = n4 == 56 && (buf[12] >> 4) == 14 && buf[21] == 34;

    // ---- K5：校验和覆盖选项区
    //
    // 做法：手工重算校验和（把校验和字段清零后算），与报文里填的比。
    // **如果实现只算到 20 字节，这里就会不一致。**
    let total = n4;
    let mut saved = [0u8; 2];
    saved.copy_from_slice(&buf[16..18]);
    buf[16] = 0;
    buf[17] = 0;
    let recomputed = crate::network::tcp::tcp_checksum(&sip, &dip, &buf[..total]);
    buf[16..18].copy_from_slice(&saved);
    let k5 = recomputed == u16::from_be_bytes(saved);

    // ---- 额外：超过 MAX_BLOCKS 时被截到 4（不 panic、不越界）
    let five = [
        Block { l: 1, r: 2 },
        Block { l: 3, r: 4 },
        Block { l: 5, r: 6 },
        Block { l: 7, r: 8 },
        Block { l: 9, r: 10 },
    ];
    let n5 = match build_segment(&mut buf, &sip, &dip, 1234, 80, 1000, 2000, 0x10, 8192, &[], &five) {
        Some(n) => n,
        None => return false,
    };
    let clamp_ok = n5 == 56 && (buf[12] >> 4) == 14;

    let ok = k1 && k2 && k3 && k4 && k5 && clamp_ok;
    crate::log_info!(
        "tcp-sack-opt: K1 无选项={}({}B/偏移{}) K2 n=1={}({}B/偏移{}) K3 大端={} K4 n=4={}({}B/偏移{}) K5 校验和={} 截断={} ⇒ {}",
        k1, n1, 5, k2, n2, 8, k3, k4, n4, 14, k5, clamp_ok, ok
    );
    if !ok {
        crate::log_fatal!("tcp-sack-opt: 判据不成立（K1/K2/K3/K4/K5 之一失败）");
    }
    ok
}
ktest!(KT_TCP_SACK_OPT, t_tcp_sack_opt);
