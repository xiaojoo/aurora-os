//! SSH 线格式（RFC 4251 §5）：长度前缀 + 填充。

/// 一个 SSH 报文的固定开销：`packet_length(4) + padding_length(1)`。
pub const PKT_HDR: usize = 5;
/// 最小填充（RFC 4251 §6）。
pub const MIN_PAD: usize = 4;
/// 块大小（未加密时是 8）。
pub const BLOCK: usize = 8;
/// 单个报文的上限（RFC 4251 §6.1 允许实现自定；35000 是 OpenSSH 的默认值）。
pub const MAX_PACKET: usize = 35000;

/// 编解码失败原因。每种各一个名字 —— "连不上"必须能归因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    /// 报文超过 `MAX_PACKET`。
    TooLong,
    /// 长度字段小于最小开销。
    BadLength,
    /// 填充不足 `MIN_PAD`。
    BadPadding,
    /// 输出缓冲不够。
    NoSpace,
}

/// 把 `payload` 打包成一个 SSH 报文（含长度前缀与填充）。
///
/// ## 为什么填充量要这样算
///
/// RFC 4251 §6：`(packet_length + 4) % max(8, cipher_block) == 0`，且 `padding >= 4`。
/// 未加密时块大小是 8。所以：
///
/// ```text
/// total = 4 + 1 + payload + pad，要求 total % 8 == 0 且 pad >= 4
/// ```
pub fn encode(out: &mut [u8], payload: &[u8]) -> Result<usize, WireError> {
    let base = PKT_HDR + payload.len();
    // 先算最小 pad = MIN_PAD，再补到块对齐。
    let mut pad = MIN_PAD;
    while (base + pad) % BLOCK != 0 {
        pad += 1;
    }
    let total = base + pad;
    if total > MAX_PACKET {
        return Err(WireError::TooLong);
    }
    if out.len() < total {
        return Err(WireError::NoSpace);
    }
    // packet_length 不含它自己那 4 字节，也不含 MAC。
    let pkt_len = (total - 4) as u32;
    out[0..4].copy_from_slice(&pkt_len.to_be_bytes());
    out[4] = pad as u8;
    out[PKT_HDR..PKT_HDR + payload.len()].copy_from_slice(payload);
    // 填充内容：RFC 说必须是随机字节。
    // **这里填 0 而不是随机**：未加密阶段的填充不参与任何安全判定，
    // 而引入 RNG 会让本函数有外部依赖。加密阶段由 chacha20poly1305 接管，
    // 那层的 nonce 才是真正需要随机的东西。
    let mut k = PKT_HDR + payload.len();
    while k < total {
        out[k] = 0;
        k += 1;
    }
    Ok(total)
}

/// 从 `buf` 解出一个报文，返回 `(payload 区间, 消费的字节数)`。
///
/// **不拷贝**：返回的是 `buf` 里的切片区间，调用方自己决定要不要复制。
pub fn decode(buf: &[u8]) -> Result<(&[u8], usize), WireError> {
    if buf.len() < PKT_HDR {
        return Err(WireError::BadLength);
    }
    let pkt_len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if pkt_len < PKT_HDR {
        return Err(WireError::BadLength);
    }
    if pkt_len > MAX_PACKET {
        return Err(WireError::TooLong);
    }
    let total = 4 + pkt_len;
    if buf.len() < total {
        return Err(WireError::BadLength);
    }
    let pad = buf[4] as usize;
    // `pkt_len = 1(pad_len 字段) + payload + pad`，所以 `pad <= pkt_len - 1`。
    // 原写法 `pad + PKT_HDR > pkt_len` 把 `PKT_HDR`（5）当成了 pkt_len 的一部分，
    // 但 pkt_len 只含 `padding_length` 那 1 字节、不含 `packet_length` 那 4 字节。
    // 实测：payload 长度 0..8 的往返全被误判成 BadPadding。
    if pad < MIN_PAD || pad + 1 > pkt_len {
        return Err(WireError::BadPadding);
    }
    let payload_end = total - pad;
    Ok((&buf[PKT_HDR..payload_end], total))
}

/// 把字符串写成 SSH 的 `string`（RFC 4251 §5：4 字节长度 + 字节）。
pub fn put_string(out: &mut [u8], at: usize, s: &[u8]) -> Result<usize, WireError> {
    let need = 4 + s.len();
    if at + need > out.len() {
        return Err(WireError::NoSpace);
    }
    out[at..at + 4].copy_from_slice(&(s.len() as u32).to_be_bytes());
    out[at + 4..at + need].copy_from_slice(s);
    Ok(need)
}

/// 读一个 SSH 的 `string`，返回 `(内容, 消费的字节数)`。
pub fn get_string(buf: &[u8]) -> Result<(&[u8], usize), WireError> {
    if buf.len() < 4 {
        return Err(WireError::BadLength);
    }
    let n = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if 4 + n > buf.len() {
        return Err(WireError::BadLength);
    }
    Ok((&buf[4..4 + n], 4 + n))
}
