//! `root=` 引导命令行的纯解析（ADR-883）。
//!
//! 本文件只用字节切片算术：不碰外设、不分配内存、不依赖内核其它模块，
//! 可由宿主影子测试 crate `crates/host-blocksrc` 通过 `#[path]` 原样引入。

/// Limine `cmdline` 字符串的有界扫描字节上限（与 Linux x86 `COMMAND_LINE_SIZE` 同量级取舍）。
pub const MAX_ROOT_CMDLINE_BYTES: usize = 1024;

/// 解析后的根卷选择器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootSelector {
    /// 命令行里没有出现 `root=`（或 cmdline 整体为空）：保持既有默认根行为。
    Default,
    /// `root=PARTUUID=<8-4-4-4-12>`：16 字节 GPT 混合端序 GUID（与 `gpt::Entry.unique_guid` 一致）。
    PartUuid([u8; 16]),
    /// `root=UUID=<8hex>`：FAT 32 位卷序列号（`BPB_VolID`）。
    FatVolId(u32),
}

/// `root=` 参数解析错误（每种畸形输入分开，方便日志点名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootArgError {
    /// `root=` 值为空，或不是受支持的 `PARTUUID=` / `UUID=` 前缀。
    UnknownRootScheme,
    /// `PARTUUID` 的 GUID 长度、连字符位置或十六进制字符不符。
    BadPartUuidFormat,
    /// `UUID` 的 8 位十六进制卷序列号格式不符。
    BadFatUuidFormat,
    /// `rootfstype=` 的值不是受支持的 `aurorafs` 或 `fat`（含空值）。
    BadRootFsType,
}

#[inline]
fn hex_digit(b: u8) -> Option<u32> {
    match b {
        b'0'..=b'9' => Some(u32::from(b - b'0')),
        b'a'..=b'f' => Some(u32::from(b - b'a' + 10)),
        b'A'..=b'F' => Some(u32::from(b - b'A' + 10)),
        _ => None,
    }
}

fn parse_hex_u32(bytes: &[u8]) -> Option<u32> {
    let mut v: u32 = 0;
    for &b in bytes {
        v = v.checked_mul(16)?.checked_add(hex_digit(b)?)?;
    }
    Some(v)
}

fn parse_partuuid(s: &[u8]) -> Result<[u8; 16], RootArgError> {
    if s.len() != 36 || s[8] != b'-' || s[13] != b'-' || s[18] != b'-' || s[23] != b'-' {
        return Err(RootArgError::BadPartUuidFormat);
    }
    let a = parse_hex_u32(&s[0..8]).ok_or(RootArgError::BadPartUuidFormat)?;
    let b = parse_hex_u32(&s[9..13]).ok_or(RootArgError::BadPartUuidFormat)?;
    let c = parse_hex_u32(&s[14..18]).ok_or(RootArgError::BadPartUuidFormat)?;
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a.to_le_bytes());
    out[4..6].copy_from_slice(&(b as u16).to_le_bytes());
    out[6..8].copy_from_slice(&(c as u16).to_le_bytes());
    // 第 4 段（连字符两侧各 4 位与 12 位十六进制）按字节顺序原样存放，不反转端序。
    let mut pos = 8usize;
    for &idx_range in &[(19usize, 23usize), (24usize, 36usize)] {
        let mut i = idx_range.0;
        while i < idx_range.1 {
            let hi = hex_digit(s[i]).ok_or(RootArgError::BadPartUuidFormat)?;
            let lo = hex_digit(s[i + 1]).ok_or(RootArgError::BadPartUuidFormat)?;
            out[pos] = ((hi << 4) | lo) as u8;
            pos += 1;
            i += 2;
        }
    }
    Ok(out)
}

fn parse_vol_id(s: &[u8]) -> Result<u32, RootArgError> {
    if s.len() != 8 {
        return Err(RootArgError::BadFatUuidFormat);
    }
    parse_hex_u32(s).ok_or(RootArgError::BadFatUuidFormat)
}

fn parse_root_value(v: &[u8]) -> Result<RootSelector, RootArgError> {
    if let Some(rest) = v.strip_prefix(b"PARTUUID=") {
        return parse_partuuid(rest).map(RootSelector::PartUuid);
    }
    if let Some(rest) = v.strip_prefix(b"UUID=") {
        return parse_vol_id(rest).map(RootSelector::FatVolId);
    }
    Err(RootArgError::UnknownRootScheme)
}

/// 解析命令行字节串中的 `root=`。
///
/// - 未出现 `root=` 返回 `Ok(RootSelector::Default)`；
/// - 多次出现 `root=` 按「后写覆盖前写」取最后一个：前一次非法会被后一次有效值覆盖，
///   但最后一次非法整体返回 `Err`（绝不静默退回默认盘）。
fn parse_prefixed(cmdline: &[u8], key: &[u8]) -> Result<RootSelector, RootArgError> {
    let mut last: Option<Result<RootSelector, RootArgError>> = None;
    let mut i = 0usize;
    while i < cmdline.len() {
        while i < cmdline.len() && cmdline[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < cmdline.len() && !cmdline[i].is_ascii_whitespace() {
            i += 1;
        }
        let tok = &cmdline[start..i];
        if let Some(rest) = tok.strip_prefix(key) {
            last = Some(parse_root_value(rest));
        }
    }
    last.unwrap_or(Ok(RootSelector::Default))
}

/// 解析 `root=`（规则见 `parse_prefixed`）。
pub fn parse(cmdline: &[u8]) -> Result<RootSelector, RootArgError> {
    parse_prefixed(cmdline, b"root=")
}

/// 解析 `w=` 可写卷选择器（ADR-884）：语法与规则同 `root=`（`PARTUUID=`/`UUID=`、后写覆盖前写、末次非法报 `Err`）。
pub fn parse_w(cmdline: &[u8]) -> Result<RootSelector, RootArgError> {
    parse_prefixed(cmdline, b"w=")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootFsType {
    Fat,
    Aurora,
}

fn parse_root_fs_value(v: &[u8]) -> Result<RootFsType, RootArgError> {
    match v {
        b"fat" => Ok(RootFsType::Fat),
        b"aurorafs" => Ok(RootFsType::Aurora),
        _ => Err(RootArgError::BadRootFsType),
    }
}

/// 解析 `rootfstype=`（ADR-885 S1.3）。规则同 `root=`：未出现 `Ok(None)`、后写覆盖前写、末次非法 `Err`。
pub fn parse_root_fstype(cmdline: &[u8]) -> Result<Option<RootFsType>, RootArgError> {
    let mut last: Option<Result<RootFsType, RootArgError>> = None;
    let mut i = 0usize;
    while i < cmdline.len() {
        while i < cmdline.len() && cmdline[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < cmdline.len() && !cmdline[i].is_ascii_whitespace() {
            i += 1;
        }
        let tok = &cmdline[start..i];
        if let Some(rest) = tok.strip_prefix(b"rootfstype=") {
            last = Some(parse_root_fs_value(rest));
        }
    }
    match last {
        None => Ok(None),
        Some(r) => r.map(Some),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtJoinError {
    BadPath,
    TooLong,
    TooManyComponents,
}

/// `*at` 路径拼接与归一化纯函数（进程 cwd 由调用方显式传入，不读全局状态）：
/// - `raw` 以 `/` 开头：忽略 `dir_base`（同 Linux）；
/// - `raw` 相对且 `dir_base` 为 `Some`：拼 `dir_base + raw`（按斜杠衔接）；
/// - `raw` 相对且 `dir_base` 为 `None`：拒绝（调用方若代表 `AT_FDCWD` 须先传当前 cwd）。
/// 归一化消除 `.`、重复 `/`，`..` 回退一级但绝不越过根 `/`；组件数上限 16。
pub fn join_at_path(dir_base: Option<&[u8]>, raw: &[u8], out: &mut [u8]) -> Result<usize, AtJoinError> {
    if raw.is_empty() {
        return Err(AtJoinError::BadPath);
    }
    let mut full = [0u8; 512];
    let flen = if raw[0] == b'/' {
        if raw.len() > full.len() { return Err(AtJoinError::TooLong); }
        full[..raw.len()].copy_from_slice(raw);
        raw.len()
    } else {
        let base = dir_base.ok_or(AtJoinError::BadPath)?;
        if base.is_empty() || base[0] != b'/' {
            return Err(AtJoinError::BadPath);
        }
        let need_sep = base[base.len() - 1] != b'/';
        let total = base.len() + if need_sep { 1 } else { 0 } + raw.len();
        if total > full.len() {
            return Err(AtJoinError::TooLong);
        }
        full[..base.len()].copy_from_slice(base);
        let mut p = base.len();
        if need_sep {
            full[p] = b'/';
            p += 1;
        }
        full[p..p + raw.len()].copy_from_slice(raw);
        p + raw.len()
    };
    if !full[..flen].iter().all(|b| (0x21..=0x7e).contains(b)) {
        return Err(AtJoinError::BadPath);
    }

    let mut stack_lens = [0usize; 16];
    let mut stack_n = 0usize;
    let mut wpos = 1usize;
    if out.is_empty() {
        return Err(AtJoinError::TooLong);
    }
    out[0] = b'/';
    let mut i = 1usize;
    while i < flen {
        while i < flen && full[i] == b'/' {
            i += 1;
        }
        if i >= flen {
            break;
        }
        let start = i;
        while i < flen && full[i] != b'/' {
            i += 1;
        }
        let seg = &full[start..i];
        if seg == b"." {
            continue;
        }
        if seg == b".." {
            if stack_n > 0 {
                stack_n -= 1;
                wpos = stack_lens[stack_n];
            }
            continue;
        }
        if stack_n >= 16 {
            return Err(AtJoinError::TooManyComponents);
        }
        stack_lens[stack_n] = wpos;
        stack_n += 1;
        if stack_n > 1 {
            if wpos >= out.len() {
                return Err(AtJoinError::TooLong);
            }
            out[wpos] = b'/';
            wpos += 1;
        }
        if wpos + seg.len() > out.len() {
            return Err(AtJoinError::TooLong);
        }
        out[wpos..wpos + seg.len()].copy_from_slice(seg);
        wpos += seg.len();
    }
    Ok(wpos)
}

/// 闭区间相交判定（ADR-884）。空区间（`last < first`）与任何区间都不相交。
pub fn ranges_overlap(a_first: u64, a_last: u64, b_first: u64, b_last: u64) -> bool {
    a_first <= a_last && b_first <= b_last && a_first <= b_last && b_first <= a_last
}

const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

/// 把 16 字节 GPT 二进制 GUID 格式化回规范大写 `8-4-4-4-12` 字符串（36 字节定长数组）。
pub fn format_partuuid(guid: &[u8; 16]) -> [u8; 36] {
    // `parse_partuuid` 把前三段按小端写进二进制，逆运算先把二进制前三段还原为数值，
    // 再按大端十六进制字段顺序输出（最后 8 字节原序输出）。
    let a = u32::from_le_bytes([guid[0], guid[1], guid[2], guid[3]]).to_be_bytes();
    let b = u16::from_le_bytes([guid[4], guid[5]]).to_be_bytes();
    let c = u16::from_le_bytes([guid[6], guid[7]]).to_be_bytes();
    let mut canon = [0u8; 16];
    canon[0..4].copy_from_slice(&a);
    canon[4..6].copy_from_slice(&b);
    canon[6..8].copy_from_slice(&c);
    canon[8..16].copy_from_slice(&guid[8..16]);
    let mut nibbles = [0u8; 32];
    for (i, b) in canon.iter().enumerate() {
        nibbles[i * 2] = b >> 4;
        nibbles[i * 2 + 1] = b & 0x0F;
    }
    let mut out = [0u8; 36];
    let mut k = 0usize;
    for (pos, slot) in out.iter_mut().enumerate() {
        if pos == 8 || pos == 13 || pos == 18 || pos == 23 {
            *slot = b'-';
        } else {
            *slot = HEX_UPPER[usize::from(nibbles[k])];
            k += 1;
        }
    }
    out
}
