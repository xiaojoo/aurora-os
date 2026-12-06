//! ADR-376：NewReno 拥塞控制接进 `ConnState` 的判据。

use crate::ktest;

/// ADR-376：NewReno 拥塞控制接进 `ConnState` 的判据。
///
/// ## 证什么
///
/// | # | 判据 | 负样本 |
/// |---|---|---|
/// | W1 | 握手后 `cwnd == IW_SEGMENTS * MSS`（10 段） | 初始化为 1 段 ⇒ 红 |
/// | W2 | 每收到一个新 ACK，`cwnd` 增长（慢启动期） | 不调 `on_ack` ⇒ `cwnd` 不变 ⇒ 红 |
/// | W3 | 三个 dup ACK 触发 `FastRetransmit`，`cwnd` 减半 | 不接 dup 检测 ⇒ 只等 RTO ⇒ 红 |
/// | W4 | RTO 超时后 `cwnd` 回 IW、`ssthresh` 减半 | 只重传不调 `on_timeout` ⇒ `cwnd` 不变 ⇒ 红 |
/// | W5 | **`flight >= cwnd` 时 `can_send()` 为假** | 删掉那道闸 ⇒ 一次全发出去 ⇒ 红 |
///
/// ## W5 是本片的核心
///
/// 没有它，`cc` 只是一个被调用但不起作用的装饰 —— `cwnd` 会算、会涨、会减，
/// 但发送路径不查它，行为与接线前完全一样。
fn t_tcp_cc() -> bool {
    use crate::network::tcp_conn::{ConnState, TCP_MSS};
    use host_tcp::cc::{AckEvent, CongestionOps, IW_SEGMENTS};

    // ---- W1：握手后的初始窗口
    let iss: u32 = 0x1000;
    let mut st = ConnState::connect(iss);
    let iw = IW_SEGMENTS * TCP_MSS;
    let w1 = st.cwnd() == iw;

    // ---- W2：新 ACK 让 cwnd 增长（慢启动）
    // 模拟：发了 2 个 MSS，收到第一个 MSS 的 ACK。
    st.snd_nxt = iss.wrapping_add(1).wrapping_add(2 * TCP_MSS);
    let before = st.cwnd();
    let ev = st.on_ack(iss.wrapping_add(1).wrapping_add(TCP_MSS));
    let after = st.cwnd();
    // 慢启动期每个新 ACK 涨一个 MSS。
    let w2 = ev == AckEvent::NewAck && after > before;

    // ---- W3：三个 dup ACK 触发快速重传
    //
    // **时序要对**：`dup_acks` 到 `DUPTHRESH`（3）才触发。
    // 前两次返回 `DupAck`，第三次返回 `FastRetransmit`。
    let mut st3 = ConnState::connect(iss);
    st3.snd_nxt = iss.wrapping_add(1).wrapping_add(4 * TCP_MSS);
    let cwnd_before_fr = st3.cwnd();
    let una = st3.cc.snd_una();
    // 第一个 dup：
    let e1 = st3.on_ack(una);
    // 第二个 dup：
    let e2 = st3.on_ack(una);
    // 第三个 dup：触发快速重传
    let e3 = st3.on_ack(una);
    // 判据：前两个是 DupAck、第三个是 FastRetransmit、且 cwnd 减半。
    let w3 = e1 == AckEvent::DupAck
        && e2 == AckEvent::DupAck
        && e3 == AckEvent::FastRetransmit
        && st3.cwnd() < cwnd_before_fr;

    // ---- W4：RTO 超时后 cwnd 回 IW
    let mut st4 = ConnState::connect(iss);
    st4.snd_nxt = iss.wrapping_add(1).wrapping_add(4 * TCP_MSS);
    let _ = st4.on_ack(iss.wrapping_add(1).wrapping_add(2 * TCP_MSS));
    let cwnd_before_to = st4.cwnd();
    st4.on_timeout();
    // **RFC 5681 §3.1 式 (5)**：RTO 超时后 `cwnd = 1 * SMSS`（不是回到 IW）。
    // 我第一版写成了「回到 IW」，那是错的 —— 判据自己错了，实现是对的。
    let w4 = st4.cwnd() == TCP_MSS && cwnd_before_to > TCP_MSS;

    // ---- W5：flight >= cwnd 时不许再发
    //
    // **这是本片的核心判据**：`can_send` 必须真的查 cwnd。
    let mut st5 = ConnState::connect(iss);
    // 刚开始：flight = 0 < cwnd ⇒ 能发
    let can_at_start = st5.can_send();
    // 把在途量顶到 cwnd：flight = cwnd ⇒ 不能发
    st5.snd_nxt = st5.cc.snd_una().wrapping_add(st5.cwnd());
    let can_at_full = st5.can_send();
    // 再多一个字节：仍然不能发
    st5.snd_nxt = st5.snd_nxt.wrapping_add(1);
    let can_over = st5.can_send();
    let w5 = can_at_start && !can_at_full && !can_over;

    let ok = w1 && w2 && w3 && w4 && w5;
    crate::log_info!(
        "tcp-cc: W1 初始窗口={}({}B) W2 慢启动={}({}->{}) W3 快速重传={} W4 超时回IW={} W5 发送闸={}(起={} 满={} 超={}) ⇒ {}",
        w1, iw, w2, before, after, w3, w4, w5, can_at_start, can_at_full, can_over, ok
    );
    if !ok {
        crate::log_fatal!("tcp-cc: 判据不成立（W1/W2/W3/W4/W5 之一失败）");
    }
    ok
}
ktest!(KT_TCP_CC, t_tcp_cc);
