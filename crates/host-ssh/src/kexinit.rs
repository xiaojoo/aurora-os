//! KEXINIT 算法协商（RFC 4253 §7.1）。
//!
//! ## 报文形状
//!
//! ```text
//! byte         SSH_MSG_KEXINIT (20)
//! byte[16]     cookie
//! name-list ×10
//! boolean      first_kex_packet_follows
//! uint32       0 (reserved)
//! ```
//!
//! ## 三个算法类别，**两条不同规则**
//!
//! | 类别 | 规则 |
//! |---|---|
//! | `kex_algorithms` | 先按**猜测**（双方首项相同则用它），否则按客户端顺序 |
//! | 其余 | 按**客户端顺序**找第一个服务端也支持的 |
//!
//! 这个差别容易漏：KEX 有「猜测」机制（配合 `first_kex_packet_follows`），其余没有。

/// 报文号。
pub const MSG_KEXINIT: u8 = 20;
/// 协议里 name-list 的个数（固定 10 个）。
pub const NAME_LISTS: usize = 10;
/// 一个 KEXINIT 报文的最大编码长度（实测本 crate 的固定算法名远小于此）。
pub const MAX_KEXINIT: usize = 512;

/// 本 crate 支持的算法名（刻意收窄：每种都对应已实现的判据）。
pub const KEX_ALGS: &[&[u8]] = &[b"curve25519-sha256"];
/// 主机密钥算法。
pub const HOSTKEY_ALGS: &[&[u8]] = &[b"ssh-ed25519"];
/// 加密算法（AEAD：不需要单独 MAC）。
pub const CIPHERS: &[&[u8]] = &[b"chacha20-poly1305@openssh.com"];
/// MAC 算法（AEAD 场景为空）。
pub const MACS: &[&[u8]] = &[];
/// 压缩算法。
pub const COMPRESSIONS: &[&[u8]] = &[b"none"];

/// 解析/协商失败原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KexInitError {
    /// 报文太短或报文号不对。
    BadPacket,
    /// 某个 name-list 越界。
    BadNameList,
    /// `reserved` 字段不是 0。
    BadReserved,
    /// **没有共同算法** —— 必须失败，不许静默取第一个。
    NoCommonAlgorithm,
    /// 输出缓冲不够。
    NoSpace,
}

/// 一个 KEXINIT 报文解析后的样子。
///
/// 用 `Vec` 装是因为 name-list 是变长且个数固定 10 —— `no_std` 下 `alloc` 可用
/// （本 crate 已依赖 `alloc` 的产品路径由调用方决定；这里用固定容量的切片数组更省）。
pub struct KexInit<'a> {
    /// 10 个 name-list 的原始字节（逗号分隔，未拆分）。
    pub lists: [&'a [u8]; NAME_LISTS],
    /// `first_kex_packet_follows`。
    pub guess_follows: bool,
}

/// 写一个 `name-list`：`uint32 长度 || 逗号分隔的名字`。
fn put_name_list(out: &mut [u8], at: usize, items: &[&[u8]]) -> Result<usize, KexInitError> {
    // 先算内容长度。
    let mut content = 0usize;
    for (i, it) in items.iter().enumerate() {
        content += it.len();
        if i + 1 < items.len() {
            content += 1; // 逗号
        }
    }
    if at + 4 + content > out.len() {
        return Err(KexInitError::NoSpace);
    }
    out[at..at + 4].copy_from_slice(&(content as u32).to_be_bytes());
    let mut k = at + 4;
    for (i, it) in items.iter().enumerate() {
        out[k..k + it.len()].copy_from_slice(it);
        k += it.len();
        if i + 1 < items.len() {
            out[k] = b',';
            k += 1;
        }
    }
    Ok(4 + content)
}

/// 读一个 `name-list`，返回 `(内容, 消费字节)`。
fn get_name_list(buf: &[u8]) -> Result<(&[u8], usize), KexInitError> {
    if buf.len() < 4 {
        return Err(KexInitError::BadNameList);
    }
    let n = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if 4 + n > buf.len() {
        return Err(KexInitError::BadNameList);
    }
    Ok((&buf[4..4 + n], 4 + n))
}

/// 编码一个 KEXINIT 报文（**不含** SSH 的 `packet_length` 外层，那是 `wire::encode` 的事）。
///
/// `lists` 是 10 个 name-list，顺序按 RFC 4253 §7.1。
pub fn encode(
    out: &mut [u8],
    cookie: &[u8; 16],
    lists: [&[&[u8]]; NAME_LISTS],
    guess_follows: bool,
) -> Result<usize, KexInitError> {
    if out.len() < 1 + 16 {
        return Err(KexInitError::NoSpace);
    }
    out[0] = MSG_KEXINIT;
    out[1..17].copy_from_slice(cookie);
    let mut at = 17usize;
    for l in lists {
        at += put_name_list(out, at, l)?;
    }
    if at + 1 + 4 > out.len() {
        return Err(KexInitError::NoSpace);
    }
    out[at] = if guess_follows { 1 } else { 0 };
    at += 1;
    // reserved 必须是 0。
    out[at..at + 4].copy_from_slice(&0u32.to_be_bytes());
    at += 4;
    Ok(at)
}

/// 解析一个 KEXINIT 报文。
pub fn parse(buf: &[u8]) -> Result<KexInit<'_>, KexInitError> {
    if buf.len() < 1 + 16 || buf[0] != MSG_KEXINIT {
        return Err(KexInitError::BadPacket);
    }
    let mut at = 17usize;
    let mut lists: [&'_ [u8]; NAME_LISTS] = [&[]; NAME_LISTS];
    let mut i = 0usize;
    while i < NAME_LISTS {
        let (content, used) = get_name_list(&buf[at..])?;
        lists[i] = content;
        at += used;
        i += 1;
    }
    if at + 1 + 4 > buf.len() {
        return Err(KexInitError::BadPacket);
    }
    let guess_follows = buf[at] != 0;
    at += 1;
    let reserved = u32::from_be_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]]);
    if reserved != 0 {
        return Err(KexInitError::BadReserved);
    }
    Ok(KexInit { lists, guess_follows })
}

/// 在逗号分隔的 list 里逐个找 `want`。
pub fn list_contains(list: &[u8], want: &[u8]) -> bool {
    for item in list.split(|&b| b == b',') {
        if item == want {
            return true;
        }
    }
    false
}

/// 取 list 的第一个名字（空 list 返回空切片）。
pub fn list_first(list: &[u8]) -> &[u8] {
    match list.split(|&b| b == b',').next() {
        Some(s) => s,
        None => &[],
    }
}

/// **协商一个算法类别**（RFC 4253 §7.1）。
///
/// ## 两条规则
///
/// * `is_kex = true`：先按**猜测**——双方首项相同就用首项；否则按客户端顺序。
/// * `is_kex = false`：直接按**客户端顺序**找第一个服务端也支持的。
///
/// **没有交集必须返回 `NoCommonAlgorithm`**，不许静默取第一个（那是安全缺陷）。
pub fn negotiate<'a>(
    client: &'a [u8],
    server: &[u8],
    is_kex: bool,
) -> Result<&'a [u8], KexInitError> {
    // 猜测机制：双方首项相同 ⇒ 用它。
    if is_kex {
        let cf = list_first(client);
        let sf = list_first(server);
        if !cf.is_empty() && cf == sf {
            return Ok(cf);
        }
    }
    // 否则按客户端顺序找第一个服务端也有的。
    for item in client.split(|&b| b == b',') {
        if item.is_empty() {
            continue;
        }
        if list_contains(server, item) {
            return Ok(item);
        }
    }
    Err(KexInitError::NoCommonAlgorithm)
}
