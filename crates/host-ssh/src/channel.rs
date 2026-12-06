//! 会话通道（RFC 4254）。
//!
//! ## 本片的范围
//!
//! **只做报文类型常量与最小的编解码**，不做完整的通道状态机 ——
//! 状态机要等 TCP 接线（ADR-383 §6）。
//!
//! 这样做的理由：常量与字段顺序是**可独立验证**的（判据能咬），
//! 而状态机脱离真实连接只能测自己，那是自证。

/// 打开一个通道。
pub const MSG_CHANNEL_OPEN: u8 = 90;
/// 打开确认。
pub const MSG_CHANNEL_OPEN_CONFIRMATION: u8 = 91;
/// 打开失败。
pub const MSG_CHANNEL_OPEN_FAILURE: u8 = 92;
/// 窗口调整。
pub const MSG_CHANNEL_WINDOW_ADJUST: u8 = 93;
/// 通道数据。
pub const MSG_CHANNEL_DATA: u8 = 94;
/// 扩展数据（如 `stderr`）。
pub const MSG_CHANNEL_EXTENDED_DATA: u8 = 95;
/// 通道 EOF。
pub const MSG_CHANNEL_EOF: u8 = 96;
/// 通道关闭。
pub const MSG_CHANNEL_CLOSE: u8 = 97;
/// 请求（如 `pty-req`、`shell`、`exec`）。
pub const MSG_CHANNEL_REQUEST: u8 = 98;
/// 请求成功。
pub const MSG_CHANNEL_SUCCESS: u8 = 99;
/// 请求失败。
pub const MSG_CHANNEL_FAILURE: u8 = 100;

/// 会话通道类型名。
pub const CHANNEL_SESSION: &[u8] = b"session";

/// `stderr` 的扩展数据类型码（RFC 4254 §5.2）。
pub const EXTENDED_DATA_STDERR: u32 = 1;

/// 编解码失败原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelError {
    /// 报文太短。
    TooShort,
    /// 输出缓冲不够。
    NoSpace,
}

/// 一个「通道数据」报文的载荷（**不含**报文号，那是调用方的事）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataHeader {
    /// 接收方通道号。
    pub recipient: u32,
    /// 数据长度。
    pub len: u32,
}

/// 编一个 `CHANNEL_DATA` 的头部（报文号 + 通道号 + 长度）。
pub fn encode_data_header(
    out: &mut [u8],
    recipient: u32,
    len: u32,
) -> Result<usize, ChannelError> {
    if out.len() < 9 {
        return Err(ChannelError::NoSpace);
    }
    out[0] = MSG_CHANNEL_DATA;
    out[1..5].copy_from_slice(&recipient.to_be_bytes());
    out[5..9].copy_from_slice(&len.to_be_bytes());
    Ok(9)
}

/// 解一个 `CHANNEL_DATA` 的头部。
pub fn decode_data_header(buf: &[u8]) -> Result<DataHeader, ChannelError> {
    if buf.len() < 9 || buf[0] != MSG_CHANNEL_DATA {
        return Err(ChannelError::TooShort);
    }
    Ok(DataHeader {
        recipient: u32::from_be_bytes([buf[1], buf[2], buf[3], buf[4]]),
        len: u32::from_be_bytes([buf[5], buf[6], buf[7], buf[8]]),
    })
}

/// 编一个 `CHANNEL_REQUEST` 里「`exec` 请求」的载荷（不含报文号）。
///
/// 形状（RFC 4254 §6.5）：
/// ```text
/// uint32   接收方通道号
/// string   "exec"
/// boolean  want_reply
/// string   command
/// ```
pub fn encode_exec_request(
    out: &mut [u8],
    recipient: u32,
    command: &[u8],
    want_reply: bool,
) -> Result<usize, ChannelError> {
    let need = 4 + 4 + 4 + 1 + 4 + command.len();
    if out.len() < need {
        return Err(ChannelError::NoSpace);
    }
    out[0..4].copy_from_slice(&recipient.to_be_bytes());
    let name = b"exec";
    out[4..8].copy_from_slice(&(name.len() as u32).to_be_bytes());
    out[8..12].copy_from_slice(name);
    out[12] = if want_reply { 1 } else { 0 };
    out[13..17].copy_from_slice(&(command.len() as u32).to_be_bytes());
    out[17..17 + command.len()].copy_from_slice(command);
    Ok(need)
}
