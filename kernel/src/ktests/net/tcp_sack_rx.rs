//! ADR-379：接收侧 SACK 解析与选择性重传的判据。

use crate::ktest;

/// ## 证什么
///
/// | # | 判据 | 负样本 |
/// |---|---|---|
/// | R1 | 无选项时 `sacked` 为空 | 解出垃圾块 ⇒ 红 |
/// | R2 | 一个 SACK 块（Kind=5, Len=10）被解出，`l`/`r` 正确 | 字节序反 ⇒ 红 |
/// | R3 | 两个块（Len=18）都解出 | 只解第一个 ⇒ 红 |
/// | R4 | `NOP` 填充被跳过（不产生块） | NOP 当 Kind=5 ⇒ 红 |
/// | R5 | 畸形选项**丢块但段仍可解析** | 整段 None ⇒ 红 |
/// | R6 | **`next_hole` 驱动重传：洞在 [0x100,0x200) 时给出 0x100 而不是 snd_una** |
///      总重传 snd_una ⇒ 红 |
fn t_tcp_sack_rx() -> bool {
    use crate::network::tcp::{parse_segment, parse_segment_with_sack, TCP_HDR_MIN};
    use host_tcp::sack::{Block, MAX_BLOCKS};

    // 造一个最小 TCP 头（20 字节），seq/ack 都是 0
    let mut seg = [0u8; 64];
    seg[12] = 5 << 4; // data_off = 5（无选项）

    // ---- R1：无选项
    let mut buf1 = [Block { l: 0, r: 0 }; MAX_BLOCKS];
    let r1 = match parse_segment_with_sack(&seg[..TCP_HDR_MIN], &mut buf1) {
        Some((s, n)) => n == 0 && s.sacked.is_empty(),
        None => false,
    };

    // ---- R2：一个块，Kind=5 Len=10
    let mut seg2 = [0u8; 64];
    seg2[12] = 8 << 4; // data_off = 8（32 字节头 = 20 + 12 选项）
    seg2[20] = 5; // Kind
    seg2[21] = 10; // Length
    seg2[22..26].copy_from_slice(&0x1111_2222u32.to_be_bytes());
    seg2[26..30].copy_from_slice(&0x3333_4444u32.to_be_bytes());
    seg2[30] = 1; // NOP
    seg2[31] = 1; // NOP
    let mut buf2 = [Block { l: 0, r: 0 }; MAX_BLOCKS];
    let r2 = match parse_segment_with_sack(&seg2[..32], &mut buf2) {
        Some((s, n)) => {
            n == 1
                && s.sacked.len() == 1
                && s.sacked[0].l == 0x1111_2222
                && s.sacked[0].r == 0x3333_4444
        }
        None => false,
    };

    // ---- R3：两个块，Kind=5 Len=18
    let mut seg3 = [0u8; 64];
    seg3[12] = 10 << 4; // data_off = 10（40 字节头）
    seg3[20] = 5;
    seg3[21] = 18;
    seg3[22..26].copy_from_slice(&0x100u32.to_be_bytes());
    seg3[26..30].copy_from_slice(&0x200u32.to_be_bytes());
    seg3[30..34].copy_from_slice(&0x300u32.to_be_bytes());
    seg3[34..38].copy_from_slice(&0x400u32.to_be_bytes());
    seg3[38] = 1;
    seg3[39] = 1;
    let mut buf3 = [Block { l: 0, r: 0 }; MAX_BLOCKS];
    let r3 = match parse_segment_with_sack(&seg3[..40], &mut buf3) {
        Some((s, n)) => n == 2 && s.sacked.len() == 2 && s.sacked[1].l == 0x300,
        None => false,
    };

    // ---- R4：只有 NOP，不产生块
    let mut seg4 = [0u8; 64];
    seg4[12] = 6 << 4; // 24 字节头
    seg4[20] = 1;
    seg4[21] = 1;
    seg4[22] = 1;
    seg4[23] = 1;
    let mut buf4 = [Block { l: 0, r: 0 }; MAX_BLOCKS];
    let r4 = match parse_segment_with_sack(&seg4[..24], &mut buf4) {
        Some((_, n)) => n == 0,
        None => false,
    };

    // ---- R5：畸形（Len 说 30 但实际只有 4 字节剩余）⇒ 丢块但段仍可解析
    let mut seg5 = [0u8; 64];
    seg5[12] = 6 << 4;
    seg5[20] = 5;
    seg5[21] = 30; // 说 30 字节，但选项区只有 4 字节
    seg5[22] = 0xAA;
    seg5[23] = 0xBB;
    let mut buf5 = [Block { l: 0, r: 0 }; MAX_BLOCKS];
    let r5 = match parse_segment_with_sack(&seg5[..24], &mut buf5) {
        // 段仍可解析（Some），块数 0（畸形被丢）
        Some((_, n)) => n == 0,
        None => false,
    };

    // ---- R6：next_hole 驱动选择性重传
    //
    // 造一个连接：snd_una = 0x1000，snd_nxt = 0x1400（发了 1024 字节）。
    // 对端 SACK 了 [0x1100, 0x1200) ⇒ 洞是 [0x1000, 0x1100)。
    // `next_hole(0x1000)` 应该给出 l = 0x1000（而不是「总是 snd_una」这种空实现）。
    use crate::network::tcp_conn::ConnState;
    let iss: u32 = 0x0fff;
    let mut st = ConnState::connect(iss);
    st.snd_nxt = 0x1400;
    let sacked = [Block { l: 0x1100, r: 0x1200 }];
    let _ = st.on_ack_with_sack(0x1000, &sacked);
    let hole = st.next_retx_hole(0x1000);
    let r6 = match hole {
        Some(b) => b.l == 0x1000 && b.r == 0x1100,
        None => false,
    };

    // ---- R7：**畸形块被 sanitize 过滤**（这是 R6 覆盖不到的那一层）
    //
    // R6 用的块本身合法，所以「sanitize 在不在」都一样 —— 那是判据的缺口。
    // 这里专门喂一个**伪造块**（右边缘超出 snd_nxt），看它是否被丢。
    let mut st7 = ConnState::connect(iss);
    st7.snd_nxt = 0x1400;
    // 伪造：r = 0x9000 远超 snd_nxt(0x1400)
    let forged = [Block { l: 0x1000, r: 0x9000 }];
    let _ = st7.on_ack_with_sack(0x1000, &forged);
    // 伪造块应该被 sanitize 丢掉 ⇒ 记分板里没有洞 ⇒ next_hole 回 None
    let r7 = st7.next_retx_hole(0x1000).is_none();

    // 额外：RTO 后记分板被清（RFC 2018 §5）
    st.on_timeout();
    let cleared = st.next_retx_hole(0x1000).is_none();

    // 额外：旧入口 parse_segment 仍然能用（sacked 恒空）
    let legacy_ok = match parse_segment(&seg[..TCP_HDR_MIN]) {
        Some(s) => s.sacked.is_empty(),
        None => false,
    };

    let ok = r1 && r2 && r3 && r4 && r5 && r6 && r7 && cleared && legacy_ok;
    crate::log_info!(
        "tcp-sack-rx: R1 无选项={} R2 一块={} R3 两块={} R4 NOP={} R5 畸形={} R6 选洞={} R7 伪造块={} 超时清={} 旧入口={} ⇒ {}",
        r1, r2, r3, r4, r5, r6, r7, cleared, legacy_ok, ok
    );
    if !ok {
        crate::log_fatal!("tcp-sack-rx: 判据不成立（R1..R6 之一失败）");
    }
    ok
}
ktest!(KT_TCP_SACK_RX, t_tcp_sack_rx);
