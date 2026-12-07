//! TCP 连接状态机（ADR-198）。
//!
//! ## 这一层的核心设计：状态机是**纯函数**
//!
//! ```
//! pub fn on_segment(st: &mut ConnState, seg: &Segment) -> Reaction
//! ```
//!
//! **不持锁、不碰表、不发包。** 输入是「当前状态 + 收到的段」，输出是「新状态 + 要回什么段」。
//!
//! 这样做的理由与 ADR-197 同一条：**只有纯函数能被判据完整证伪**。
//! 判据可以在一段栈内存上跑完整条握手/挥手路径，不需要网卡、不需要对端、不需要时序。
//!
//! ## 不做的部分（明确）
//!
//! - **重传**：没有定时器，收了就处理，丢了就丢了
//! - **滑动窗口**：窗口字段照填，但**不按对端窗口限制发送**
//! - **拥塞控制**：不读、不算、不实现
//! - **乱序重组**：收到的段必须正好是期望序号，否则丢弃
//!
//! 这些都是「可靠性层」，不在本 ADR 的范围。本 ADR 只证**状态转移本身是对的**。

use core::sync::atomic::{AtomicU32, Ordering};

use crate::network::tcp::{self, Segment};

/// 连接状态（RFC 793 的 11 个状态，`CLOSED` 用槽的 `used=false` 表示）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// 监听：等 SYN。
    Listen,
    /// 已发 SYN，等 SYN-ACK。
    SynSent,
    /// 已收 SYN、已回 SYN-ACK，等 ACK。
    SynReceived,
    /// 连接建立，可收发。
    Established,
    /// 已发 FIN，等对端 ACK。
    FinWait1,
    /// FIN 已确认，等对端 FIN。
    FinWait2,
    /// 收到对端 FIN，已回 ACK（本端还能发）。
    CloseWait,
    /// 已发 FIN 且对端也发了 FIN，等最后的 ACK。
    Closing,
    /// 对端 FIN 已确认，等本端应用关。
    LastAck,
    /// 双方都关了，等 2MSL（今天不实现定时器，直接当终态）。
    TimeWait,
}

impl State {
    /// 这个名字用于日志与判据（**不参与逻辑**）。
    pub fn tag(self) -> &'static str {
        match self {
            State::Listen => "LISTEN",
            State::SynSent => "SYN_SENT",
            State::SynReceived => "SYN_RCVD",
            State::Established => "ESTABLISHED",
            State::FinWait1 => "FIN_WAIT1",
            State::FinWait2 => "FIN_WAIT2",
            State::CloseWait => "CLOSE_WAIT",
            State::Closing => "CLOSING",
            State::LastAck => "LAST_ACK",
            State::TimeWait => "TIME_WAIT",
        }
    }

    /// 这个状态下能不能发数据。
    ///
    /// **`CloseWait` 也算能发**：对端关了写方向，本端还能读到 EOF 之前把剩余数据写完
    /// （RFC 793 §3.5 的「半关闭」）。
    pub fn can_send(self) -> bool {
        matches!(self, State::Established | State::CloseWait)
    }
}

/// 未确认段的记录（ADR-203）。
///
/// `armed = false` 表示「没有待重传的段」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetxState {
    /// 这一段起始序号。
    pub seq: u32,
    /// 这一段载荷长度（重传时原样再发）。
    pub len: u16,
    /// 标志位（重传时原样带）。
    pub flags: u8,
    /// 已经重传了几次（第一次发送时是 0）。
    pub tries: u8,
    /// 当前退避间隔（µs）。每次重传翻倍，上限 `RETX_MAX_BACKOFF_US`。
    pub backoff_us: u32,
    /// 有没有待重传的段。
    pub armed: bool,
}

impl RetxState {
    /// 空的（没有待重传）。
    pub const EMPTY: Self = Self {
        seq: 0, len: 0, flags: 0, tries: 0, backoff_us: 0, armed: false,
    };
}

/// 首次重传间隔（ADR-203 补记）：**1 s**（RFC 6298 §2.1 初值与 (2.4) 下限）。
///
/// 原为 200 ms。公网 RTT 下 200 ms 易产生伪重传；代价是放弃总等待升至约 123 s。
pub const RETX_BASE_US: u32 = 1_000_000;

/// **ADR-376**：MSS（最大段大小）。
///
/// 取 1460 = 1500（以太网 MTU）− 20（IP 头）− 20（TCP 头）。
/// 这是 IPv4 over 以太网的经典值，也是 Linux 在 MTU 1500 链路上的默认 MSS。
pub const TCP_MSS: u32 = 1460;

/// **ADR-424**：`flight` 钳位计数 —— 合法小负差（SYN 占一格）。
///
/// 每个连接握手时都会发生一次（`snd_nxt == iss`、`snd_una == iss+1`），属设计内。
pub static FLIGHT_CLAMP_TINY: AtomicU32 = AtomicU32::new(0);

/// **ADR-424**：`flight` 钳位计数 —— **异常大负差**（结构性错位）。
///
/// **正常路径下应恒为 0。** 非 0 意味着序号来源又分岉了。
///
/// 为什么要它：ADR-421 之前那个 20 亿的错位被钳位**静默吞掉**，
/// 没有计数、没有日志 —— 三次失败才找到它。
pub static FLIGHT_CLAMP_WILD: AtomicU32 = AtomicU32::new(0);

/// 退避上限：**60 s**（RFC 6298 (2.5)：上限须 ≥ 60 s）。
pub const RETX_MAX_BACKOFF_US: u32 = 60_000_000;

/// 最多重传几次（ADR-203）：**6 次**。
///
/// 6 次指数退避累计约 **123 s**（1+2+4+8+16+32+60）才放弃。
pub const RETX_MAX_TRIES: u8 = 6;

/// 连接的状态（**纯数据**，不含锁、不含槽号）。
#[derive(Clone, Copy, Debug)]
pub struct ConnState {

    pub state: State,
    /// 本端下一个要发的序号（SND.NXT）。
    pub snd_nxt: u32,
    /// 本端已确认的对端序号（RCV.NXT）—— 期望收到的下一个字节。
    pub rcv_nxt: u32,
    /// 初始发送序号（ISS）。挥手判据需要它来算「FIN 的序号」。
    pub iss: u32,
    /// 本端通告的窗口（**今天恒为固定值**，不做窗口缩放）。
    pub rcv_wnd: u16,
    /// **重传状态**（ADR-203）。
    ///
    /// 今天只有一条：记「最近发出、尚未被确认的那一段」。真实 TCP 有队列，
    /// 连续发两段时第一段的记录会被第二段覆盖 —— **这是真实的能力缺失**，已记进未决 1。
    pub retx: RetxState,
    /// **ADR-376**：拥塞控制（NewReno，RFC 5681 + RFC 6582）。
    ///
    /// 它决定「还能发多少」：`flight < cwnd()` 才允许再发。今天没有这道闸 ——
    /// 发送路径一次把数据全推出去，拥塞控制完全缺失。
    ///
    /// `snd_una` 在握手完成时初始化为 `iss + 1`（SYN 已确认后的首个未确认序号）。
    pub cc: host_tcp::cc::NewReno,
    /// **ADR-377**：SACK 接收侧（RFC 2018）。
    ///
    /// 它记「收到了哪些乱序段」，让回给对端的 ACK 带上块。
    /// 今天乱序段是**直接丢弃**的（`:444` 的注释写着「简化，丢弃」）——
    /// 那意味着对端只能等 RTO 重传，是真实的性能缺陷。
    pub sack: host_tcp::sack::SackRx,
    /// **ADR-379**：发送侧 SACK 记分板（RFC 2018 发端）。
    ///
    /// 它记「对端告诉我们的哪些段已收到」，用来找洞做选择性重传。
    /// 与 `sack`（收端）配对：一个说「我收到了什么」，一个记「对端收到了什么」。
    pub scoreboard: host_tcp::sack::Scoreboard,
    /// **ADR-413**：乱序重组的**区间簿记**。
    ///
    /// `Reasm` **不存载荷字节**（它自己的文档写着），它只回答
    /// 「现在 `rcv_nxt` 能推进到哪」。本字段让乱序段从「丢弃」变成「记账」。
    pub reasm: host_tcp::reasm::Reasm<8>,
    /// **ADR-410**：RFC 6298 退避的**唯一真源**。
    ///
    /// `host_tcp::rto::Rto` 已经是完整实现（SRTT/RTTVAR/Karn 口径），
    /// 而本文件又手写了一份 `backoff_us.saturating_mul(2).min(MAX)` —— 那是重复实现。
    pub rto: host_tcp::rto::Rto,
    /// **ADR-414**：发送窗口（对端通告 + 在途字节）。
    ///
    /// 本文件模块头注释自己写着「窗口字段照填，但**不按对端窗口限制发送**」。
    /// 本字段把那一条补上：`usable_to_send()` 同时管住 `snd_wnd` 与 `cwnd`。
    pub win: host_tcp::window::SendWindow,
}


// ---------------------------------------------------------------- ADR-415：SYN cookie 判定点

/// SYN cookie 的**开关**（ADR-415）。
///
/// **默认 `Off`**：本片不改变现有握手行为（判据 C1）。
/// 开成 `On` 之后，`Listen` 收到 SYN 回的是无状态 cookie，**不进 `SynReceived`**（判据 C2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookieMode {
    /// 有状态握手（现状）。
    Off,
    /// 无状态：cookie 当 `seq`，不占连接槽。
    On,
}

/// 一个已开 cookie 模式的监听连接需要记住的东西。
#[derive(Clone, Copy, Debug)]
pub struct CookieCtx {
    /// 当前时间片（64 秒一格）。由调用方给 —— 本层不读时钟。
    pub now_slice: u32,
}

/// 把四元组 + 序号 + 时间片 + 标志揉成一个 32 位 PRF 输出。
///
/// **用 `crate::security::sign::digest`（SHA-256）**，`cookie.rs` 的文档指名它可以先用：
/// 「内核侧可先接 S1 已有的 `crate::sign::digest`（SHA-256，已被宿主机 hashlib 第二仪器对账），
/// 慢但正确。」
fn cookie_prf(tp: &host_tcp::cookie::Tuple, isn: u32, t: u32, flags: u8) -> u32 {
    let mut buf = [0u8; 4 + 4 + 4 + 2 + 2 + 4 + 4 + 1];
    buf[0..4].copy_from_slice(&tp.src);
    buf[4..8].copy_from_slice(&tp.dst);
    buf[8..10].copy_from_slice(&tp.sport.to_be_bytes());
    buf[10..12].copy_from_slice(&tp.dport.to_be_bytes());
    buf[12..16].copy_from_slice(&isn.to_be_bytes());
    buf[16..20].copy_from_slice(&t.to_be_bytes());
    buf[20] = flags;
    // **复用 `isn_source::prf32`**，不自己调 `digest` ——
    // 那会新增一个 `network->security` 站点，而 ADR-044 棘轮只许减不许增。
    crate::network::isn_source::prf32(&[&buf]).map(|v| v.to_be()).unwrap_or(0)
}

/// **C2 的承重实现**：以无状态方式回 SYN-ACK。
///
/// 返回 `(reply, cookie)`。**不修改 `st.state`** —— 那正是「不占槽」。
///
/// 调用方在 `CookieMode::On` 时用它替代 `on_segment` 的 LISTEN 分支。
pub fn cookie_reply(
    st: &ConnState,
    tp: &host_tcp::cookie::Tuple,
    seg: &Segment<'_>,
    ctx: CookieCtx,
) -> Option<(Reply, u32)> {
    if !seg.is_syn() || seg.is_rst() {
        return None;
    }
    let mss_idx = host_tcp::cookie::mss_index(seg.payload.len() as u16 + TCP_MSS as u16);
    let cookie = host_tcp::cookie::make(
        tp,
        seg.seq,
        mss_idx,
        true,   // SACK 支持
        false,  // 不做窗口缩放
        ctx.now_slice,
        &cookie_prf,
    );
    // SYN-ACK 的 seq 是 cookie；ack 是对端 ISN + 1（SYN 占一格）。
    let r = Reply::plain(cookie, seg.seq.wrapping_add(1), tcp::SYN | tcp::ACK, st.rcv_wnd, 0);
    Some((r, cookie))
}

/// 校验无状态握手的最终 ACK。通过则返回解出的参数。
pub fn cookie_accept(
    tp: &host_tcp::cookie::Tuple,
    seg_ack: u32,
    seg_seq: u32,
    ctx: CookieCtx,
) -> Option<host_tcp::cookie::Decoded> {
    host_tcp::cookie::check(tp, seg_ack, seg_seq, ctx.now_slice, &cookie_prf)
}

/// 状态机对收到的一个段的**反应**。
///
/// **不是 `Option<Segment>`**：收段之后有三种可能，用 `Option` 会把「什么都不做」
/// 和「不回但状态变了」混在一起。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reaction {
    /// 什么都不做（状态也没变）。
    Ignore,
    /// 状态变了，但不回段。
    Silent,
    /// 要回一个段（状态可能也变了）。
    Reply(Reply),
}

/// 要回的段。**只描述字段，不构造字节**（构造是 `tcp::build_segment` 的事）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    /// 载荷长度（回段一般不带载荷；`Reply` 不持有载荷本体）。
    pub payload_len: u16,
    /// **ADR-377**：SACK 块（RFC 2018）。`nblocks == 0` 表示不带 SACK 选项。
    ///
    /// 只有**乱序**分支会填它 —— 顺序段的 ACK 不该带块（带了会让对端以为有洞）。
    pub sack_blocks: [host_tcp::sack::Block; host_tcp::sack::MAX_BLOCKS],
    /// SACK 块个数（`0..=MAX_BLOCKS`）。
    pub sack_n: usize,
}

/// **ADR-377**：`Reply` 的 `Default` —— 不带 SACK 块，与接线前的行为逐字一致。
///
/// 用它改写十几处构造点，比逐处手写两个新字段安全（漏一处就是编译错，不是静默错）。
impl Reply {
    /// 造一个**不带 SACK** 的回段（绝大多数调用点用这个）。
    pub const fn plain(seq: u32, ack: u32, flags: u8, window: u16, payload_len: u16) -> Self {
        Self {
            seq,
            ack,
            flags,
            window,
            payload_len,
            sack_blocks: [host_tcp::sack::Block { l: 0, r: 0 }; host_tcp::sack::MAX_BLOCKS],
            sack_n: 0,
        }
    }
}

impl ConnState {
    /// 新建一个**监听**连接。
    pub fn listen(iss: u32) -> Self {
        Self {
            state: State::Listen,
            snd_nxt: iss,
            rcv_nxt: 0,
            iss,
            rcv_wnd: 8192,
            retx: RetxState::EMPTY,
            // SYN 会占一个序号，所以握手完成后的 snd_una 是 iss+1。
            cc: host_tcp::cc::NewReno::new(TCP_MSS, iss.wrapping_add(1)),
            sack: host_tcp::sack::SackRx::new(0),
            scoreboard: host_tcp::sack::Scoreboard::new(iss.wrapping_add(1)),
            // **ADR-410**：与 `RETX_BASE_US`/`RETX_MAX_BACKOFF_US` 同口径（门禁 W3 对账）。
            rto: host_tcp::rto::Rto::adr203(),
            // **ADR-413**：8 个乱序区间，窗口外上限 64 KiB。
            // 容量取值与 `MAX_LAZY_PAGES` 无关 —— 这是 TCP 接收侧的有界缓存（§6.1）。
            reasm: host_tcp::reasm::Reasm::new(64 * 1024),
            // **ADR-414**：初始对端窗口取 8192（与 `rcv_wnd` 同量级）。
            // 真实值在握手第三步的 ACK 里由 `on_ack_segment` 更新。
            win: host_tcp::window::SendWindow::new(iss.wrapping_add(1), 8192),
        }
    }

    /// 新建一个**主动连接**（SYN_SENT）。
    pub fn connect(iss: u32) -> Self {
        Self {
            state: State::SynSent,
            snd_nxt: iss,
            rcv_nxt: 0,
            iss,
            rcv_wnd: 8192,
            retx: RetxState::EMPTY,
            cc: host_tcp::cc::NewReno::new(TCP_MSS, iss.wrapping_add(1)),
            sack: host_tcp::sack::SackRx::new(0),
            scoreboard: host_tcp::sack::Scoreboard::new(iss.wrapping_add(1)),
            // **ADR-410**：与 `RETX_BASE_US`/`RETX_MAX_BACKOFF_US` 同口径（门禁 W3 对账）。
            rto: host_tcp::rto::Rto::adr203(),
            // **ADR-413**：8 个乱序区间，窗口外上限 64 KiB。
            // 容量取值与 `MAX_LAZY_PAGES` 无关 —— 这是 TCP 接收侧的有界缓存（§6.1）。
            reasm: host_tcp::reasm::Reasm::new(64 * 1024),
            // **ADR-414**：初始对端窗口取 8192（与 `rcv_wnd` 同量级）。
            // 真实值在握手第三步的 ACK 里由 `on_ack_segment` 更新。
            win: host_tcp::window::SendWindow::new(iss.wrapping_add(1), 8192),
        }
    }

    /// 本端要发 SYN 时的段（主动连接用）。
    /// **ADR-376**：还能不能再发一个满 MSS 的段。
    ///
    /// 判据是 `flight < cwnd`，其中 `flight = snd_nxt - snd_una`（在途字节数）。
    /// **今天没有这道闸** —— 发送路径一次把数据全推出去，拥塞控制完全缺失。
    ///
    /// 返回 `true` 表示「可以再发至少一个 MSS」。
    pub fn can_send(&self) -> bool {
        use host_tcp::cc::CongestionOps;
        // **ADR-376**：`snd_nxt` 可能**小于** `snd_una` —— `connect()` 时
        // `snd_nxt == iss` 而 `snd_una == iss+1`（SYN 占一个序号）。
        // 直接 `wrapping_sub` 会得到 0xFFFFFFFF，`flight < cwnd` 恒假 ⇒ **一次都发不出去**。
        // 实测：W5 的「起=false」就是它。
        //
        // 所以按**有符号**算：`snd_nxt < snd_una` 时在途量是 0（没有未确认的数据）。
        let una = self.cc.snd_una();
        let flight = if self.snd_nxt.wrapping_sub(una) > 0x8000_0000 {
            // **ADR-424**：拆两类计数。** `0xFFFF_FFFF`（即 -1）是 SYN 占一格的
            // 合法小负差；其它都是不该发生的结构性错位。
            if self.snd_nxt.wrapping_sub(una) == 0xFFFF_FFFF {
                FLIGHT_CLAMP_TINY.fetch_add(1, Ordering::Relaxed);
            } else {
                FLIGHT_CLAMP_WILD.fetch_add(1, Ordering::Relaxed);
            }
            0
        } else {
            self.snd_nxt.wrapping_sub(una)
        };
        flight < self.cc.cwnd()
    }

    /// **ADR-376**：把收到的 ACK 喂给拥塞控制。
    ///
    /// **必须在 `snd_nxt` 更新之后调**（`on_ack` 要用它算在途量）。
    /// 返回 `AckEvent` 供调用方判断是否要触发快速重传。
    pub fn on_ack(&mut self, ack: u32) -> host_tcp::cc::AckEvent {
        self.on_ack_with_sack(ack, &[])
    }

    /// **ADR-379**：带 SACK 块的 ACK 处理。
    ///
    /// 顺序：先 `sanitize`（过滤畸形块）→ 喂 `Scoreboard` → 喂 `cc`。
    /// **`sanitize` 必须在 `Scoreboard` 之前**：伪造的块（超出 `snd_nxt`、
    /// 左边缘早于 `snd_una`）会让记分板记出不存在的洞，重传就打到没发过的序号上。
    pub fn on_ack_with_sack(
        &mut self,
        ack: u32,
        sacked: &[host_tcp::sack::Block],
    ) -> host_tcp::cc::AckEvent {
        use host_tcp::cc::CongestionOps;
        // ① sanitize：过滤畸形块。
        let mut clean = [host_tcp::sack::Block { l: 0, r: 0 }; host_tcp::sack::MAX_BLOCKS];
        let n = host_tcp::sack::sanitize_blocks(sacked, self.cc.snd_una(), self.snd_nxt, &mut clean);
        // ② 记分板。
        self.scoreboard.update(ack, &clean[..n]);
        // ③ 拥塞控制。
        self.cc.on_ack(ack, self.snd_nxt)
    }

    /// **ADR-379**：下一个要重传的洞（选择性重传）。
    ///
    /// `None` 表示没有洞（要么全收到了，要么还没有 SACK 信息）。
    pub fn next_retx_hole(&self, from: u32) -> Option<host_tcp::sack::Block> {
        self.scoreboard.next_hole(from)
    }

    /// **ADR-376**：RTO 超时时喂给拥塞控制（`cwnd` 回 IW、`ssthresh` 减半）。
    pub fn on_timeout(&mut self) {
        use host_tcp::cc::CongestionOps;
        self.cc.on_timeout(self.snd_nxt);
        // **RFC 2018 §5**：RTO 时清空所有 SACK 信息。
        // 超时说明网络状况变了，旧的 SACK 块不能再用来选洞。
        self.scoreboard.on_timeout();
    }

    /// 当前拥塞窗口（字节）。判据用。
    pub fn cwnd(&self) -> u32 {
        use host_tcp::cc::CongestionOps;
        self.cc.cwnd()
    }

    pub fn syn_segment(&self) -> Reply {
        Reply::plain(self.iss, 0, tcp::SYN, self.rcv_wnd, 0)
    }
}

/// **状态转移的纯函数**（ADR-198 的核心）。
///
/// 输入：当前状态（可变）+ 收到的段。输出：反应。
///
/// ## 序号语义
///
/// - `snd_nxt` 在**发出**带 SYN/FIN 的段时前进一格，发数据时前进数据长度；
/// - `rcv_nxt` 在**收到**带 SYN/FIN 的段时前进一格，收数据时前进数据长度；
/// - **两者不同步是常态**（TCP 是全双工）。
pub fn on_segment(st: &mut ConnState, seg: &Segment<'_>) -> Reaction {
    match st.state {
        // ---- LISTEN：等 SYN
        State::Listen => {
            if seg.is_rst() {
                return Reaction::Ignore;
            }
            if !seg.is_syn() {
                // 没 SYN 的段在 LISTEN 上无意义（RFC 793 说可以回 RST，今天选择静默）
                return Reaction::Ignore;
            }
            // 收到 SYN：对端序号 = seg.seq，期望下一个 = seg.seq + 1
            st.rcv_nxt = seg.seq.wrapping_add(1);
            st.state = State::SynReceived;
            // 回 SYN-ACK：本端序号 = iss，确认 = rcv_nxt；**SYN 也占自己一格**
            let r = Reply::plain(st.iss, st.rcv_nxt, tcp::SYN | tcp::ACK, st.rcv_wnd, 0);
            st.snd_nxt = st.iss.wrapping_add(1);
            Reaction::Reply(r)
        }

        // ---- SYN_SENT：等 SYN-ACK
        State::SynSent => {
            if seg.is_rst() {
                st.state = State::Listen; // 退回（简化：没有 CLOSED 态，用 Listen 当终态）
                return Reaction::Silent;
            }
            if !seg.is_syn() || !seg.is_ack() {
                return Reaction::Ignore;
            }
            // SYN-ACK：确认号必须是我们的 iss+1
            if seg.ack != st.iss.wrapping_add(1) {
                return Reaction::Ignore;
            }
            st.rcv_nxt = seg.seq.wrapping_add(1);
            st.snd_nxt = st.iss.wrapping_add(1);
            st.state = State::Established;
            // 回 ACK（三次握手的第三步）
            Reaction::Reply(Reply::plain(st.snd_nxt, st.rcv_nxt, tcp::ACK, st.rcv_wnd, 0))
        }

        // ---- SYN_RECEIVED：等第三次握手的 ACK
        State::SynReceived => {
            if seg.is_rst() {
                st.state = State::Listen;
                return Reaction::Silent;
            }
            if !seg.is_ack() {
                return Reaction::Ignore;
            }
            if seg.ack != st.snd_nxt {
                return Reaction::Ignore;
            }
            st.state = State::Established;
            Reaction::Silent
        }

        // ---- ESTABLISHED：数据 + FIN
        State::Established => handle_data_or_fin(st, seg),

        // ---- CLOSE_WAIT：对端已关写方向，本端还能发
        State::CloseWait => {
            if seg.is_fin() {
                return Reaction::Ignore; // 重复 FIN：ACK 一下（简化：忽略）
            }
            // 还能收数据（对端可能在半关闭前发的还在路上）
            if !seg.payload.is_empty() {
                if seg.seq != st.rcv_nxt {
                    return Reaction::Ignore;
                }
                st.rcv_nxt = st.rcv_nxt.wrapping_add(seg.payload.len() as u32);
            }
            // 迟到的 ACK 不改变状态
            Reaction::Silent
        }

        // ---- FIN_WAIT1：等本端 FIN 的 ACK
        State::FinWait1 => {
            if seg.is_ack() && seg.ack == st.snd_nxt {
                // 本端 FIN 被确认
                if seg.is_fin() {
                    // 对端同时关了（FIN 与 ACK 同来）
                    st.rcv_nxt = seg.seq.wrapping_add(1);
                    st.state = State::TimeWait;
                    return Reaction::Reply(Reply::plain(st.snd_nxt, st.rcv_nxt, tcp::ACK, st.rcv_wnd, 0));
                }
                st.state = State::FinWait2;
                return Reaction::Silent;
            }
            Reaction::Ignore
        }

        // ---- FIN_WAIT2：等对端 FIN
        State::FinWait2 => {
            if seg.is_fin() {
                if seg.seq != st.rcv_nxt {
                    return Reaction::Ignore;
                }
                st.rcv_nxt = st.rcv_nxt.wrapping_add(1);
                st.state = State::TimeWait;
                return Reaction::Reply(Reply::plain(st.snd_nxt, st.rcv_nxt, tcp::ACK, st.rcv_wnd, 0));
            }
            Reaction::Ignore
        }

        // ---- LAST_ACK：等本端 FIN 的 ACK
        State::LastAck => {
            if seg.is_ack() && seg.ack == st.snd_nxt {
                st.state = State::TimeWait;
                return Reaction::Silent;
            }
            Reaction::Ignore
        }

        // ---- CLOSING：等都确认
        State::Closing => {
            if seg.is_ack() && seg.ack == st.snd_nxt {
                st.state = State::TimeWait;
                return Reaction::Silent;
            }
            Reaction::Ignore
        }

        // ---- TIME_WAIT：终态（2MSL 定时器不实现）
        State::TimeWait => Reaction::Ignore,
    }
}

/// `ESTABLISHED` 与 `CLOSE_WAIT` 共用的「数据或 FIN」处理。
fn handle_data_or_fin(st: &mut ConnState, seg: &Segment<'_>) -> Reaction {
    if seg.is_rst() {
        st.state = State::Listen;
        return Reaction::Silent;
    }
    // **ADR-419：把 ACK 喂给拥塞控制。**
    //
    // `on_ack_with_sack`（:389）是**唯一**推进 `cc.snd_una` 的地方，
    // 而它只被 `on_ack` 调用，`on_ack` 只被测试调用。
    //
    // **后果（实测 ADR-418）**：收到的 ACK 只推进状态机，**不推进拥塞控制**，
    // 于是 `cc.snd_una` 停在 `iss+1`、`flight` 单调增大、`can_send()` 发满一个窗口后**永久为 false**。
    //
    // **为什么带条件**：非法 ACK（超出 `snd_nxt`、早于 `snd_una`）不该进拥塞控制 ——
    // 那会让 `cwnd` 被伪造的 ACK 打乱。
    //
    // **为什么用 `on_ack_with_sack` 而不是 `on_ack`**：`seg.sacked` 已经解出来了（ADR-379），
    // 丢掉它等于白算。
    if seg.is_ack() {
        use host_tcp::cc::CongestionOps;
        let una = st.cc.snd_una();
        // 合法区间：`una <= ack <= snd_nxt`
        if !host_tcp::seq_lt(st.snd_nxt, seg.ack) && !host_tcp::seq_lt(seg.ack, una) {
            let _ = st.on_ack_with_sack(seg.ack, seg.sacked);
            // **ADR-423：对端通告窗口。**
            //
            // `win.on_ack_segment` 的调用者之前**只有测试**（`user.rs:2660`），
            // 于是 `win.snd_wnd` 永远停在构造时的 8192 —— 对端通告多少都不生效。
            // `tcp_conn.rs:323` / `:346` 的注释自己写着「真实值在握手第三步的 ACK 里由
            // `on_ack_segment` 更新」—— 那句承诺从 ADR-414 起就没兑现过。
            //
            // **为什么放在同一个条件里**：`SendWindow::on_ack_segment` 内部有 WL1/WL2
            // 防旧段更新窗口的逻辑，但它**不检查 `ack` 是否在合法区间** —— 那由外层保证。
            // **ADR-427 实测纠正**：`SendWindow` 自带一对 `snd_una`/`snd_nxt`，
            // 而它们**从不随发送推进** —— `SendWindow::new` 把两者都定在 `iss+1`。
            //
            // 于是 `on_ack_segment` 的第一道闸 `seq_lt(self.snd_nxt, seg_ack)` 恒为真
            // ⇒ **每个 ACK 都被当成「超出已发送」拒掉** ⇒ `snd_wnd` 永远停在 8192。
            //
            // 与 ADR-422 同一手法：**调用前先把它对齐到连接的当前序号**。
            // 这里对齐是安全的：`usable_to_send()`（ADR-417）已不用 `win` 的序号，
            // `win` 只剩「通告窗口 + WL1/WL2」这一个职责。
            st.win.snd_nxt = st.snd_nxt;
            st.win.snd_una = una;
            let _ = st.win.on_ack_segment(seg.seq, seg.ack, seg.window as u32);
        }
    }
    // FIN 先处理：它会消耗一个序号
    if seg.is_fin() {
        // FIN 的序号 = seg.seq + payload 长度
        let fin_seq = seg.seq.wrapping_add(seg.payload.len() as u32);
        if seg.seq != st.rcv_nxt {
            return Reaction::Ignore; // 序号不对：简化，丢弃
        }
        let _ = fin_seq;
        st.rcv_nxt = seg.seq.wrapping_add(seg.payload.len() as u32).wrapping_add(1);
        // 本端进入 CLOSE_WAIT（对端关了写方向）
        st.state = State::CloseWait;
        return Reaction::Reply(Reply::plain(st.snd_nxt, st.rcv_nxt, tcp::ACK, st.rcv_wnd, 0));
    }
    // 纯数据
    if !seg.payload.is_empty() {
        if seg.seq != st.rcv_nxt {
            // **ADR-377**：乱序段不再直接丢 —— 记进 SACK，回带块的 ACK。
            //
            // 原来这里 `return Reaction::Ignore`（注释写着「简化，丢弃」），
            // 后果是对端只能等 RTO 重传 —— 那是真实的性能缺陷。
            //
            // 现在：把段的范围记进 SACK，回 ACK 时带上块，对端据此只重传缺的那段。
            // **注意：数据本身仍然不交付给用户态**（那要 reasm 重组缓冲，本片不做）。
            // 所以这是「告诉对端我收到了」而不是「我把它交给了应用」——
            // 两者必须分清，否则会以为乱序数据已经可读。
            // **ADR-377 补记：`SackRx` 的 `rcv_nxt` 必须先与连接同步**。
            //
            // `SackRx` 有**自己的** `rcv_nxt`（它按 RFC 2018 判「这是不是乱序」），
            // 而连接状态里的 `st.rcv_nxt` 是另一个字段。两者的初值都是 0，
            // 但连接一路推进 `st.rcv_nxt` 时**从没写过 `st.sack.rcv_nxt`** ——
            // 于是 `seq_le(seq, self.rcv_nxt)` 恒为假（0 很小），
            // 任何段都被判成「推进左边缘」而不是「乱序」，SACK 块永远记不上，
            // 回的 ACK 也不带块。
            //
            // 实测（run-22142）：`t_tcp_conn` 的 ⑤ 报 `reaction=Reply` 但判据仍红 ——
            // 因为 `sack_n=0`。**这条从 ADR-377 起就没真正工作过**，
            // 而 `t_tcp_sack_rx` 用的是直接的 `SackRx` 用例，绕开了这个连接，
            // 所以没抓到。
            st.sack.rcv_nxt = st.rcv_nxt;
            let out = st.sack.on_segment(
                seg.seq,
                seg.payload.len() as u32,
                host_tcp::sack::MAX_BLOCKS,
            );
            let mut r = Reply::plain(
                st.snd_nxt,
                out.ack,
                tcp::ACK,
                st.rcv_wnd,
                0,
            );
            r.sack_blocks = out.blocks;
            r.sack_n = out.nblocks;
            // **ADR-413**：乱序段进 `reasm` 账本。
            //
            // 第一版只记 SACK、不记 reasm —— 于是「记账」与「丢弃」
            // 在外部观察上**完全一样**（两者都不推进 `rcv_nxt`）。
            // 现在记下区间，等补洞段到达时才能推进。
            match st.reasm.insert(st.rcv_nxt, seg.seq, seg.payload.len() as u32) {
                // 补洞了：**推进 `rcv_nxt`**（判据 R2）
                host_tcp::reasm::Insert::Advanced(n) => st.rcv_nxt = n,
                // 其它三种不推进 —— 丢弃/重复/缓存都不能让序号前进
                _ => {}
            }
            return Reaction::Reply(r);
        }
        // **ADR-377**：顺序段补齐了空洞 ⇒ 让 SACK 把已被覆盖的块移除，
        // 否则会永远报旧块（对端会以为那里还有洞）。
        let _ = st.sack.on_segment(seg.seq, seg.payload.len() as u32, host_tcp::sack::MAX_BLOCKS);
        // **ADR-413：顺序段到达后，要看「洞是否被填上了」**。
        //
        // **第一版写错了**：只把顺序段自己推进了 `rcv_nxt`，
        // 没去问 `reasm` 「现在能推到哪」。实测（run 日志）：
        // 先收 base+10 的乱序段（记账），再收 base 的补洞段 ⇒ `rcv_nxt` 只到 base+10，
        // 而正确值是 base+20（补洞段 10 + 已记账的 10）。
        //
        // 正确顺序：先把这个顺序段交给 `reasm`（它会走 `Advanced（base+10）`），
        // 然后**用它返回的值直接设 `rcv_nxt`** —— 那个值已经吃掉了相邻区间。
        match st.reasm.insert(st.rcv_nxt, seg.seq, seg.payload.len() as u32) {
            host_tcp::reasm::Insert::Advanced(n) => st.rcv_nxt = n,
            // 理论上不会走到这里（顺序段必然 Advanced），但不能假设
            _ => st.rcv_nxt = st.rcv_nxt.wrapping_add(seg.payload.len() as u32),
        }
        return Reaction::Reply(Reply::plain(st.snd_nxt, st.rcv_nxt, tcp::ACK, st.rcv_wnd, 0));
    }
    // 纯 ACK：不改变状态
    Reaction::Silent
}

/// 本端主动关：返回要发的 FIN 段（并推进 `snd_nxt`）。
///
/// **状态不对时回 `None`**：只有 `ESTABLISHED` 能主动关。
pub fn close_send_fin(st: &mut ConnState) -> Option<Reply> {
    if st.state != State::Established {
        return None;
    }
    st.state = State::FinWait1;
    let r = Reply::plain(st.snd_nxt, st.rcv_nxt, tcp::FIN | tcp::ACK, st.rcv_wnd, 0);
    st.snd_nxt = st.snd_nxt.wrapping_add(1); // FIN 占一格
    Some(r)
}

/// 本端从 `CLOSE_WAIT` 关：返回要发的 FIN 段。
pub fn close_send_fin_from_close_wait(st: &mut ConnState) -> Option<Reply> {
    if st.state != State::CloseWait {
        return None;
    }
    st.state = State::LastAck;
    let r = Reply::plain(st.snd_nxt, st.rcv_nxt, tcp::FIN | tcp::ACK, st.rcv_wnd, 0);
    st.snd_nxt = st.snd_nxt.wrapping_add(1);
    Some(r)
}

// ---------------------------------------------------------------- ADR-203：重传

impl ConnState {
    /// **发出一个数据段之后登记重传**（ADR-203）。
    ///
    /// 由 `tcp_send_payload` 在推进 `snd_nxt` 之后调用。
    ///
    /// ## 为什么在这里记「段内容」
    ///
    /// 重传要**原样再发一次**（同样的 seq、同样的载荷、同样的标志）。
    /// 所以必须记住长度与标志 —— 只记序号不够，因为重发时不知道该发多少字节。
    pub fn arm_retx(&mut self, seq: u32, len: u16, flags: u8) {
        self.retx = RetxState {
            seq,
            len,
            flags,
            tries: 0,
            backoff_us: RETX_BASE_US,
            armed: true,
        };
    }

    /// **收到对该段的确认 ⇒ 取消重传**（ADR-203）。
    ///
    /// 判据：`ack >= seq + len`（对端确认了这一段的所有字节）。
    /// 返回**是否真的取消了一条**（`false` = 本来就没有 / ack 还不够）。
    ///
    /// ## 为什么用 `>=` 而不是 `==`
    ///
    /// 真实 TCP 的 ACK 可以累积确认（一个 ACK 确认多个段）。今天只发一段，
    /// 所以 `==` 也对；但用 `>=` 是**更安全的写法** —— 它不会因为对端回了个
    /// 更大的 ack（比如重复确认）而漏掉取消。
    pub fn ack_retx(&mut self, ack: u32) -> bool {
        if !self.retx.armed {
            return false;
        }
        let end = self.retx.seq.wrapping_add(self.retx.len as u32);
        // 序号回绕安全的「ack >= end」判断
        if ack.wrapping_sub(end) < 0x8000_0000 {
            self.retx = RetxState::EMPTY;
            true
        } else {
            false
        }
    }

    /// **该重传了**：检查次数上限，翻倍退避，返回要重发的段（ADR-203）。
    ///
    /// 返回 `None` = **放弃**（超过 `RETX_MAX_TRIES`），调用方应当判连接死亡。
    ///
    /// ## 这里不动 `snd_nxt`
    ///
    /// 重传**不推进**序号 —— 发的是同一段数据。
    /// 这是重传与正常发送最关键的差别，也是最容易写错的地方。
    pub fn on_retx_timeout(&mut self) -> Option<Reply> {
        if !self.retx.armed {
            return None;
        }
        if self.retx.tries >= RETX_MAX_TRIES {
            // 放弃：连接判死
            self.retx = RetxState::EMPTY;
            return None;
        }
        self.retx.tries += 1;
        // **ADR-410**：退避走 `Rto::on_timeout`（RFC 6298 §5.5），不再手写翻倍。
        //
        // 第一版是 `backoff_us.saturating_mul(2).min(RETX_MAX_BACKOFF_US)`：
        // 数值与 `Rto::adr203()` 当前一致，但那是**两份实现恰好相等**。
        // 现在 `Rto` 是唯一真源，`backoff_us` 从它镜像。
        self.rto.on_timeout();
        self.retx.backoff_us = self.rto.rto_us();
        Some(Reply::plain(self.retx.seq, self.rcv_nxt, self.retx.flags, self.rcv_wnd, self.retx.len))
    }

    /// **ADR-414**：现在最多能发多少字节。
    ///
    /// 同时管住两件事：对端通告窗口 `snd_wnd` 与拥塞窗口 `cwnd`，取小。
    ///
    /// **为什么两个都要看**：只看 `snd_wnd` 是「只接了一半」——
    /// 那会让拥塞控制形同虚设（丢包后仍然全速发）。
    /// **ADR-426**：零窗口持续探测（RFC 9293 §3.8.6.1）。
    ///
    /// 当对端窗口为 0 且无在途数据时，当前无法发送。
    /// 若窗口更新 ACK **丢了**，发送方会永远等下去（死锁）。
    ///
    /// 唯一出路：发 1 字节探测，强迫对端回一个带当前窗口的 ACK。
    ///
    /// `needs_probe()`（`window.rs:45`）从 ADR-414 起就写好了，
    /// **但产品路径从未调过它** —— 那句「应由持续定时器探测」的注释一直是空话。
    pub fn persist_probe(&self) -> Option<Reply> {
        if !self.win.needs_probe() {
            return None;
        }
        // **为什么探 `snd_nxt - 1` 而不是 `snd_nxt`**：
        // RFC 9293 说探测的是窗口右边界**之前**那一字节。
        // 若发 `snd_nxt`，对端在窗口为 0 时不会接受，也不会回 ACK —— 死锁依旧。
        // 重发已确认的那一字节不会重复交付给应用，但会引出对端回 ACK。
        Some(Reply::plain(
            self.snd_nxt.wrapping_sub(1),
            self.rcv_nxt,
            tcp::ACK,
            self.rcv_wnd,
            1,
        ))
    }

    pub fn usable_to_send(&self) -> u32 {
        use host_tcp::cc::CongestionOps;
        // **ADR-417：在途量用「与 `can_send` 同一口径」的算法。**
        //
        // ADR-416 四版失败，根因是在 `SendWindow` 那边**重新造了一遍**在途量：
        // `win` 自带 `snd_una`/`snd_nxt`，而连接也有一对，两份状态各自演进。
        // **而正确算法就在本文件 `can_send()`（:366）**，隔着一百多行。
        //
        // `snd_nxt < snd_una` 时（`connect()` 的 `iss` vs `iss+1`，SYN 占一格）
        // 在途量当 0 —— 否则 `wrapping_sub` 会得到 `0xFFFFFFFF`，一次都发不出去。
        // 那正是 ADR-416 第 2 版的 `sent=0`。
        let una = self.cc.snd_una();
        let flight = if self.snd_nxt.wrapping_sub(una) > 0x8000_0000 {
            // **ADR-424**：拆两类计数。** `0xFFFF_FFFF`（即 -1）是 SYN 占一格的
            // 合法小负差；其它都是不该发生的结构性错位。
            if self.snd_nxt.wrapping_sub(una) == 0xFFFF_FFFF {
                FLIGHT_CLAMP_TINY.fetch_add(1, Ordering::Relaxed);
            } else {
                FLIGHT_CLAMP_WILD.fetch_add(1, Ordering::Relaxed);
            }
            0
        } else {
            self.snd_nxt.wrapping_sub(una)
        };
        // 对端通告窗口仍由 `win` 管（它还有 WL1/WL2 防旧段更新窗口的逻辑）。
        let lim = self.win.snd_wnd.min(self.cc.cwnd());
        lim.saturating_sub(flight)
    }

    /// 当前应当等多长时间（µs）再重传。`0` = 没有待重传。
    pub fn retx_backoff_us(&self) -> u32 {
        if self.retx.armed {
            self.retx.backoff_us
        } else {
            0
        }
    }
}
