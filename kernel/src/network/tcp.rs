//! TCP 段格式与校验和（ADR-197）。
//!
//! ## 这一层只做「字节」
//!
//! 与 `udp.rs` 同一条纪律：**只处理字节，不碰设备、不碰状态机**。
//! 连接状态机、重传队列、滑动窗口在 `tcp_conn.rs` 里。
//!
//! ## 为什么 TCP 不能像 UDP 那样一个函数搞定
//!
//! UDP 的「帧」是一个完整的语义单位（一问一答）。TCP 的段不是：
//! 它有**序号空间**（seq/ack 各自单调）、**标志位组合**（SYN/FIN/ACK/RST/PSH 各有含义）、
//! 还有**伪首部校验和**。所以这里只解析/构造段，语义交给上层。

pub const TCP_HDR_MIN: usize = 20;

/// TCP 数据偏移字段的最大值（4 位 × 4 字节 = 60）。
pub const TCP_HDR_MAX: usize = 60;

/// 一个 TCP 段的载荷上限：IPv4 MTU 1500 − 20(IP) − 20(TCP) = 1460。
///
/// **这不是「越大越好」**：超了要分段，而分段要 IP 层重组，那是另一个子系统。
pub const TCP_PAYLOAD_MAX: usize = 1460;

// ---- 标志位（RFC 793 的 6 位 + ECN 的 2 位）
pub const FIN: u8 = 0x01;
pub const SYN: u8 = 0x02;
pub const RST: u8 = 0x04;
pub const PSH: u8 = 0x08;
pub const ACK: u8 = 0x10;
pub const URG: u8 = 0x20;

/// 解析出来的一个 TCP 段。
///
/// 载荷是 `&[u8]` 借用：调用方拿到的是**网卡收包缓冲里的那一段**，不是副本。
/// 要留住必须自己复制（`Datagram` 就是这么做的）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment<'a> {
    pub src_port: u16,
    pub dst_port: u16,
    pub seq: u32,
    /// **只有 `ACK` 置位时这个值才有意义**（RFC 793 §3.1）。
    pub ack: u32,
    /// 标志位打包（`FIN`/`SYN`/`RST`/`PSH`/`ACK`/`URG`）。
    pub flags: u8,
    /// 窗口大小：**本端还能收多少字节**。
    pub window: u16,
    /// 数据偏移（头部长度，单位 32 位字）。
    pub data_off: u8,
    /// 载荷。空段（纯 SYN/ACK/FIN）这里是空的。
    pub payload: &'a [u8],
    /// **ADR-379**：对端发来的 SACK 块（RFC 2018，已解出）。
    ///
    /// 空切片 = 报文里没有 SACK 选项，或选项畸形（**畸形丢块不丢段**）。
    /// 这些块喂给 `sack::Scoreboard`，用于选择性重传。
    pub sacked: &'a [host_tcp::sack::Block],
}

impl<'a> Segment<'a> {
    pub fn is_syn(&self) -> bool {
        self.flags & SYN != 0
    }
    pub fn is_ack(&self) -> bool {
        self.flags & ACK != 0
    }
    pub fn is_fin(&self) -> bool {
        self.flags & FIN != 0
    }
    pub fn is_rst(&self) -> bool {
        self.flags & RST != 0
    }
    /// 这个段在序号空间里占几个字节（SYN/FIN 各占一个）。
    ///
    /// **这是 TCP 最容易写错的地方之一**：`SYN` 和 `FIN` 不携带数据，但它们**消耗序号**。
    /// 漏了它们，握手与挥手的序号会差一格，而那种错在「传数据」时看不出来。
    pub fn seq_len(&self) -> u32 {
        let mut n = self.payload.len() as u32;
        if self.is_syn() {
            n += 1;
        }
        if self.is_fin() {
            n += 1;
        }
        n
    }
}

/// 伪首部 + TCP 段的校验和（RFC 793）。
///
/// 与 `udp::udp_checksum` 同一形状：伪首部是 `src(4) + dst(4) + zero + proto + len`。
/// `proto = 6`（TCP）。
pub fn tcp_checksum(src_ip: &[u8; 4], dst_ip: &[u8; 4], tcp_seg: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    // 伪首部
    sum += u16::from_be_bytes([src_ip[0], src_ip[1]]) as u32;
    sum += u16::from_be_bytes([src_ip[2], src_ip[3]]) as u32;
    sum += u16::from_be_bytes([dst_ip[0], dst_ip[1]]) as u32;
    sum += u16::from_be_bytes([dst_ip[2], dst_ip[3]]) as u32;
    sum += 6u32; // 协议号 TCP
    sum += tcp_seg.len() as u32;
    // 段本体（奇数长度补 0）
    let mut i = 0usize;
    while i + 1 < tcp_seg.len() {
        sum += u16::from_be_bytes([tcp_seg[i], tcp_seg[i + 1]]) as u32;
        i += 2;
    }
    if i < tcp_seg.len() {
        sum += u16::from_be_bytes([tcp_seg[i], 0]) as u32;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// 构造一个 TCP 段（不含 IP 头）到 `out`，返回写入的字节数。
///
/// ## 参数顺序照 RFC 793 的字段顺序
///
/// 故意**不做「自动填窗口」那种便利**：窗口是连接状态，调用方必须显式给。
#[allow(clippy::too_many_arguments)]
pub fn build_segment(
    out: &mut [u8],
    src_ip: &[u8; 4],
    dst_ip: &[u8; 4],
    src_port: u16,
    dst_port: u16,
    seq: u32,
    ack: u32,
    flags: u8,
    window: u16,
    payload: &[u8],
    // **ADR-378**：SACK 块（RFC 2018）。空切片 = 不带选项。
    //
    // 用 `&[Block]` 而不是「两个字段」：调用方传 `&[]` 就表示不带，
    // 传 `&reply.sack_blocks[..reply.sack_n]` 就带 —— 一个参数表达两件事，
    // 不会出现「n=0 但 blocks 有值」的错配。
    sack: &[host_tcp::sack::Block],
) -> Option<usize> {
    if payload.len() > TCP_PAYLOAD_MAX {
        return None;
    }
    // **ADR-378**：编码 SACK 选项（RFC 2018）。
    //
    // 选项形状：`Kind=5 | Length=2+8n | (left, right) × n`，每块 8 字节大端。
    // **选项区必须 4 字节对齐**，不足补 `NOP`（Kind=1）。
    //
    // `n` 的上限由「TCP 头 ≤ 60 字节」反推：`20 + 2 + 8n + pad <= 60`
    // ⇒ `n <= 4`（`n=4` 时 `2+32=34`，补 2 字节 NOP ⇒ 头 56 字节）。
    let n = if sack.len() > host_tcp::sack::MAX_BLOCKS {
        host_tcp::sack::MAX_BLOCKS
    } else {
        sack.len()
    };
    // 选项区字节数（未对齐）。`n == 0` 时是 0，**一个字节都不加**。
    let opt_raw = if n == 0 { 0 } else { 2 + 8 * n };
    // 补到 4 的倍数。
    let opt_len = (opt_raw + 3) & !3;
    let hdr = TCP_HDR_MIN + opt_len;
    if hdr > TCP_HDR_MAX {
        return None;
    }
    let total = hdr + payload.len();
    if out.len() < total {
        return None;
    }
    out[0..2].copy_from_slice(&src_port.to_be_bytes());
    out[2..4].copy_from_slice(&dst_port.to_be_bytes());
    out[4..8].copy_from_slice(&seq.to_be_bytes());
    out[8..12].copy_from_slice(&ack.to_be_bytes());
    // 数据偏移以 **32 位字**为单位，在高 4 位。
    out[12] = ((hdr / 4) as u8) << 4;
    out[13] = flags;
    out[14..16].copy_from_slice(&window.to_be_bytes());
    // 校验和字段先清零，算完再填
    out[16] = 0;
    out[17] = 0;
    out[18..20].copy_from_slice(&0u16.to_be_bytes()); // 紧急指针
    // 选项区：只有 `n > 0` 才写。
    if n > 0 {
        out[20] = 5; // Kind = SACK
        out[21] = (2 + 8 * n) as u8; // Length
        let mut k = 0usize;
        while k < n {
            let b = match sack.get(k) {
                Some(v) => *v,
                None => break,
            };
            let at = 22 + k * 8;
            out[at..at + 4].copy_from_slice(&b.l.to_be_bytes());
            out[at + 4..at + 8].copy_from_slice(&b.r.to_be_bytes());
            k += 1;
        }
        // 对齐填充：`NOP`（Kind=1）。
        let mut pad = 22 + 8 * n;
        while pad < hdr {
            out[pad] = 1;
            pad += 1;
        }
    }
    out[hdr..total].copy_from_slice(payload);
    // **校验和必须覆盖选项区** —— 只算到 20 字节的话报文会被对端丢弃（判据 K5）。
    let ck = tcp_checksum(src_ip, dst_ip, &out[..total]);
    out[16..18].copy_from_slice(&ck.to_be_bytes());
    Some(total)
}

/// 解析一个 TCP 段。**任何形状不对都回 `None`**（不猜、不截短）。
/// **ADR-379**：解析 TCP 选项区里的 SACK 块（RFC 2018）。
///
/// ## 为什么不返回 `Result`
///
/// **畸形选项丢块不丢段**：选项坏了不代表数据坏了。返回 `(块数组, 块数)`，
/// 畸形处**停止解析**、保留已解出的块。
///
/// ## 形状
///
/// ```text
/// Kind=0 (EOL)  => 停止
/// Kind=1 (NOP)  => 跳过 1 字节
/// Kind=5 (SACK) => Length 字节，内含 (2..Length) 每 8 字节一块
/// 其它 Kind      => Length 字节跳过（Length 缺失则停，不猜）
/// ```
fn parse_sack_opts(opts: &[u8], out: &mut [host_tcp::sack::Block; host_tcp::sack::MAX_BLOCKS]) -> usize {
    let mut n = 0usize;
    let mut i = 0usize;
    while i < opts.len() {
        let kind = opts[i];
        if kind == 0 {
            break; // EOL
        }
        if kind == 1 {
            i += 1; // NOP
            continue;
        }
        // 其它 Kind 都要 Length 字节；取不到就停（不猜）。
        let len = match opts.get(i + 1) {
            Some(v) => *v as usize,
            None => break,
        };
        if len < 2 || i + len > opts.len() {
            break; // 畸形：停止，保留已解出的
        }
        if kind == 5 {
            // SACK：从 i+2 起每 8 字节一块。
            let body = &opts[i + 2..i + len];
            let mut k = 0usize;
            while k + 8 <= body.len() {
                if n >= host_tcp::sack::MAX_BLOCKS {
                    break;
                }
                let l = u32::from_be_bytes([body[k], body[k + 1], body[k + 2], body[k + 3]]);
                let r = u32::from_be_bytes([body[k + 4], body[k + 5], body[k + 6], body[k + 7]]);
                out[n] = host_tcp::sack::Block { l, r };
                n += 1;
                k += 8;
            }
        }
        i += len;
    }
    n
}

/// **ADR-379**：解析时把 SACK 块写进调用方给的缓冲。
///
/// 为什么不放在 `Segment` 内部：块是**解码后**的值（8 字节 → 两个 u32），
/// 不是原字节的切片，所以借不到 `seg` 的生命周期。调用方给一个栈上数组最省事。
pub fn parse_segment_with_sack<'a>(
    seg: &'a [u8],
    sack_buf: &'a mut [host_tcp::sack::Block; host_tcp::sack::MAX_BLOCKS],
) -> Option<(Segment<'a>, usize)> {
    if seg.len() < TCP_HDR_MIN {
        return None;
    }
    let src_port = u16::from_be_bytes([seg[0], seg[1]]);
    let dst_port = u16::from_be_bytes([seg[2], seg[3]]);
    let seq = u32::from_be_bytes([seg[4], seg[5], seg[6], seg[7]]);
    let ack = u32::from_be_bytes([seg[8], seg[9], seg[10], seg[11]]);
    let data_off = seg[12] >> 4;
    let flags = seg[13];
    let window = u16::from_be_bytes([seg[14], seg[15]]);
    // 头部长度必须 >= 20 且 <= 60，且不能超过实际长度
    let hdr = data_off as usize * 4;
    if hdr < TCP_HDR_MIN || hdr > TCP_HDR_MAX || hdr > seg.len() {
        return None;
    }
    // **ADR-379**：解析选项区里的 SACK 块。
    let sack_n = if hdr > TCP_HDR_MIN {
        parse_sack_opts(&seg[TCP_HDR_MIN..hdr], sack_buf)
    } else {
        0
    };
    Some((
        Segment {
            src_port,
            dst_port,
            seq,
            ack,
            flags,
            window,
            data_off,
            payload: &seg[hdr..],
            sacked: &sack_buf[..sack_n],
        },
        sack_n,
    ))
}

/// 旧入口：不解析 SACK（`sacked` 恒为空）。
///
/// **保留它是因为调用点多**；要用 SACK 的地方改调 `parse_segment_with_sack`。
pub fn parse_segment(seg: &[u8]) -> Option<Segment<'_>> {
    // **不能**用 `parse_segment_with_sack` 包装：返回的 `Segment.sacked` 会借
    // 局部的 `buf`，编译不过（E0515）。所以这里写一份**不带 SACK** 的解析 ——
    // `sacked` 恒为空切片，静态生命周期。
    if seg.len() < TCP_HDR_MIN {
        return None;
    }
    let src_port = u16::from_be_bytes([seg[0], seg[1]]);
    let dst_port = u16::from_be_bytes([seg[2], seg[3]]);
    let seq = u32::from_be_bytes([seg[4], seg[5], seg[6], seg[7]]);
    let ack = u32::from_be_bytes([seg[8], seg[9], seg[10], seg[11]]);
    let data_off = seg[12] >> 4;
    let flags = seg[13];
    let window = u16::from_be_bytes([seg[14], seg[15]]);
    let hdr = data_off as usize * 4;
    if hdr < TCP_HDR_MIN || hdr > TCP_HDR_MAX || hdr > seg.len() {
        return None;
    }
    Some(Segment {
        src_port,
        dst_port,
        seq,
        ack,
        flags,
        window,
        data_off,
        payload: &seg[hdr..],
        sacked: &[],
    })
}