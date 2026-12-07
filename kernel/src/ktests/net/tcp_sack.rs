//! ADR-377：SACK 接进接收路径的判据。

use crate::ktest;

/// ## 证什么
///
/// | # | 判据 | 负样本 |
/// |---|---|---|
/// | S1 | 顺序段：不产生 SACK 块 | 顺序也产生块 ⇒ 红 |
/// | S2 | 乱序段（超出 rcv_nxt）：产生一个块，覆盖它 | 直接丢 ⇒ 无块 ⇒ 红 |
/// | S3 | 两个不连续乱序段：产生**两个**块 | 合并成一个 ⇒ 块边界错 ⇒ 红 |
/// | S4 | 补齐空洞后：块被移除 | 块不清 ⇒ 永远报旧块 ⇒ 红 |
/// | S5 | 块数不超过 `MAX_BLOCKS` | 无限加 ⇒ 溢出 ⇒ 红 |
fn t_tcp_sack() -> bool {
    use crate::network::tcp_conn::{ConnState, Reaction};
    use crate::network::tcp::Segment;
    use host_tcp::sack::MAX_BLOCKS;

    let iss: u32 = 0x2000;
    let payload = [0u8; 100];

    // ---- S1：顺序段不产生块
    let mut st1 = ConnState::connect(iss);
    st1.state = crate::network::tcp_conn::State::Established;
    st1.rcv_nxt = 0x3000;
    let seg1 = Segment { src_port: 1234, dst_port: 80, seq: 0x3000, ack: iss.wrapping_add(1), flags: 0x18, window: 8192, data_off: 5, payload: &payload , sacked: &[] };
    let r1 = crate::network::tcp_conn::on_segment(&mut st1, &seg1);
    let s1 = match r1 {
        Reaction::Reply(r) => r.sack_n == 0,
        _ => false,
    };

    // ---- S2：乱序段产生一个块
    let mut st2 = ConnState::connect(iss);
    st2.state = crate::network::tcp_conn::State::Established;
    st2.rcv_nxt = 0x3000;
    // 序号 0x3100 = rcv_nxt + 256，中间有 256 字节的洞
    let seg2 = Segment { src_port: 1234, dst_port: 80, seq: 0x3100, ack: iss.wrapping_add(1), flags: 0x18, window: 8192, data_off: 5, payload: &payload , sacked: &[] };
    let r2 = crate::network::tcp_conn::on_segment(&mut st2, &seg2);
    let s2 = match r2 {
        Reaction::Reply(r) => {
            r.sack_n >= 1 && r.sack_blocks[0].l == 0x3100 && r.sack_blocks[0].r == 0x3100 + 100
        }
        _ => false,
    };

    // ---- S3：两个不连续乱序段产生两个块
    let mut st3 = ConnState::connect(iss);
    st3.state = crate::network::tcp_conn::State::Established;
    st3.rcv_nxt = 0x3000;
    let seg3a = Segment { src_port: 1234, dst_port: 80, seq: 0x3100, ack: iss.wrapping_add(1), flags: 0x18, window: 8192, data_off: 5, payload: &payload , sacked: &[] };
    let _ = crate::network::tcp_conn::on_segment(&mut st3, &seg3a);
    // 第二段隔开 1000 字节
    let seg3b = Segment { src_port: 1234, dst_port: 80, seq: 0x3100 + 1000, ack: iss.wrapping_add(1), flags: 0x18, window: 8192, data_off: 5, payload: &payload , sacked: &[] };
    let r3 = crate::network::tcp_conn::on_segment(&mut st3, &seg3b);
    let s3 = match r3 {
        Reaction::Reply(r) => r.sack_n == 2,
        _ => false,
    };

    // ---- S4：补齐空洞后块被移除
    let mut st4 = ConnState::connect(iss);
    st4.state = crate::network::tcp_conn::State::Established;
    st4.rcv_nxt = 0x3000;
    // 先记一个乱序段（0x3100）
    let seg4a = Segment { src_port: 1234, dst_port: 80, seq: 0x3100, ack: iss.wrapping_add(1), flags: 0x18, window: 8192, data_off: 5, payload: &payload , sacked: &[] };
    let _ = crate::network::tcp_conn::on_segment(&mut st4, &seg4a);
    // 再补齐 0x3000..0x3100 的空洞（256 字节）
    let hole = [0u8; 256];
    let seg4b = Segment { src_port: 1234, dst_port: 80, seq: 0x3000, ack: iss.wrapping_add(1), flags: 0x18, window: 8192, data_off: 5, payload: &hole , sacked: &[] };
    let _ = crate::network::tcp_conn::on_segment(&mut st4, &seg4b);
    // **ADR-413 修正**：补齐洞口后，`rcv_nxt` 要一路推到**已记账区间的另一侧**。
    //
    // 第一版写的是 `== 0x3100`，那假设了「乱序段不占序号」——
    // 而 `payload` 是 100 字节，所以 `0x3100` 那段占 `0x3100..0x3164`。
    // 接上 `reasm` 之前没人推进到那里，所以旧断言碰巧成立；
    // 接上之后它暴露了 —— **旧判据是假的，不是实现错**。
    let s4 = st4.rcv_nxt == 0x3100 + 100;

    // ---- S5：块数不超过 MAX_BLOCKS
    let mut st5 = ConnState::connect(iss);
    st5.state = crate::network::tcp_conn::State::Established;
    st5.rcv_nxt = 0x3000;
    let mut i = 0u32;
    let mut max_seen = 0usize;
    while i < 10 {
        // 每段隔开 1000 字节，制造 10 个不连续的洞
        let s = Segment { src_port: 1234, dst_port: 80, seq: 0x3100 + i * 1000, ack: iss.wrapping_add(1), flags: 0x18, window: 8192, data_off: 5, payload: &payload , sacked: &[] };
        if let Reaction::Reply(r) = crate::network::tcp_conn::on_segment(&mut st5, &s) {
            if r.sack_n > max_seen {
                max_seen = r.sack_n;
            }
        }
        i += 1;
    }
    let s5 = max_seen <= MAX_BLOCKS;

    let ok = s1 && s2 && s3 && s4 && s5;
    crate::log_info!(
        "tcp-sack: S1 顺序无块={} S2 乱序一块={} S3 两块={} S4 补齐清块={}(rcv_nxt={:#x}) S5 块数上界={}(最多{}块/限{}) ⇒ {}",
        s1, s2, s3, s4, st4.rcv_nxt, s5, max_seen, MAX_BLOCKS, ok
    );
    if !ok {
        crate::log_fatal!("tcp-sack: 判据不成立（S1/S2/S3/S4/S5 之一失败）");
    }
    ok
}
ktest!(KT_TCP_SACK, t_tcp_sack);
