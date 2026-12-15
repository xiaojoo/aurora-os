//! 发送窗口（对端通告窗口限速）。
//!
//! 可发字节数 = min(cwnd, snd_wnd) - 在途字节，其中在途由**调用方**算好传入。
//!
//! ## **ADR-428：本模块不持有序号**
//!
//! 这里曾经自带一对 `snd_una`/`snd_nxt`，与 `ConnState` 重复。那份重复绊倒过三次：
//! ADR-417（`usable_to_send` 用错在途量）、ADR-422（窗口闸误拦）、
//! ADR-427（`on_ack_segment` 恒拒所有 ACK）。
//!
//! **三次都是「绕过」，没有一次是「消除」** —— 于是它还会再来。
//! 现在序号只剩一份（在 `ConnState`），本模块只持「对端通告窗口」与 WL1/WL2。
//!
//! **忘了传参数 ⇒ 编译错**，而不是运行期静默不同步。
//!
//! 零窗口：`snd_wnd==0` 时不发新数据，改由持续定时器（persist）探测 1 字节（RFC 9293 §3.8.6.1）。
use crate::{seq_le, seq_lt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// 对端通告窗口与最近一次窗口更新的坐标。
pub struct SendWindow {
    /// 对端通告窗口（字节，已按窗口缩放换算；当前无缩放则等于头部 window 字段）。
    pub snd_wnd: u32,
    /// 上次更新窗口所用段的 (seq, ack)，用于 RFC 9293 §3.10.7.4 的“防旧段更新窗口”判据。
    ///
    /// **这两个留在窗口里是对的**：它们是「上一次窗口更新的坐标」，不是连接序号。
    wl1: u32,
    wl2: u32,
}

impl SendWindow {
    /// 以初始对端窗口 `wnd` 构造（尚无窗口更新坐标）。
    pub const fn new(wnd: u32) -> Self {
        SendWindow { snd_wnd: wnd, wl1: 0, wl2: 0 }
    }

    /// 现在最多还能发多少字节。
    ///
    /// `cwnd` 由拥塞控制给（尚无则传 `u32::MAX`）；
    /// `in_flight` 由调用方算好传入 —— **本模块不再自己算，因为那需要一份它不该有的序号**。
    pub fn usable(&self, cwnd: u32, in_flight: u32) -> u32 {
        let lim = self.snd_wnd.min(cwnd);
        lim.saturating_sub(in_flight)
    }

    /// 收到 ACK 段时更新窗口。返回 ACK 是否可接受（落在 `(snd_una, snd_nxt]`）。
    ///
    /// 窗口更新条件（RFC 9293 §3.10.7.4）：SND.WL1 < SEG.SEQ，或 (SND.WL1 == SEG.SEQ 且 SND.WL2 <= SEG.ACK)。
    ///
    /// **`snd_una`/`snd_nxt` 由调用方传**（ADR-428）—— 那是连接的序号，不是窗口的。
    pub fn on_ack_segment(
        &mut self,
        seg_seq: u32,
        seg_ack: u32,
        seg_wnd: u32,
        snd_una: u32,
        snd_nxt: u32,
    ) -> bool {
        // 旧 ACK / 未发送数据的 ACK：不可接受
        if seq_lt(snd_nxt, seg_ack) { return false; }
        if seq_lt(seg_ack, snd_una) { return false; }
        if seq_lt(self.wl1, seg_seq) || (self.wl1 == seg_seq && seq_le(self.wl2, seg_ack)) {
            self.snd_wnd = seg_wnd; self.wl1 = seg_seq; self.wl2 = seg_ack;
        }
        true
    }

    /// 是否应由持续定时器发 1 字节探测：对端窗口为 0 且无在途数据。
    pub fn needs_probe(&self, in_flight: u32) -> bool {
        self.snd_wnd == 0 && in_flight == 0
    }
}
