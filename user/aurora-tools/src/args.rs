//! 极简命令行参数/数字解析（不分配，不 panic）。

/// 十进制或 `0x` 十六进制 u64。
pub fn parse_u64(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() {
        return None;
    }
    let (digits, radix) = if bytes.len() >= 3 && bytes[0] == b'0' && (bytes[1] == b'x' || bytes[1] == b'X') {
        (&bytes[2..], 16u64)
    } else {
        (bytes, 10u64)
    };
    if digits.is_empty() {
        return None;
    }
    let mut value = 0u64;
    for &b in digits {
        let d = match b {
            b'0'..=b'9' => u64::from(b - b'0'),
            b'a'..=b'f' if radix == 16 => u64::from(b - b'a') + 10,
            b'A'..=b'F' if radix == 16 => u64::from(b - b'A') + 10,
            _ => return None,
        };
        if d >= radix {
            return None;
        }
        value = value.checked_mul(radix)?.checked_add(d)?;
    }
    Some(value)
}

pub fn parse_u32(bytes: &[u8]) -> Option<u32> {
    u32::try_from(parse_u64(bytes)?).ok()
}

pub fn parse_port(bytes: &[u8]) -> Option<u8> {
    let v = parse_u64(bytes)?;
    if v <= 31 {
        Some(v as u8)
    } else {
        None
    }
}

/// 按 NUL/空白切分 argv blob，跳过第一个 token（argv[0]）。返回参数个数。
pub fn split_argv<'a>(blob: &'a [u8], out: &mut [&'a [u8]]) -> usize {
    let mut count = 0usize;
    let mut i = 0usize;
    let mut token_index = 0usize;
    while i < blob.len() {
        while i < blob.len() && is_sep(blob[i]) {
            i += 1;
        }
        let start = i;
        while i < blob.len() && !is_sep(blob[i]) {
            i += 1;
        }
        if i > start {
            if token_index > 0 && count < out.len() {
                if let Some(tok) = blob.get(start..i) {
                    out[count] = tok;
                    count += 1;
                }
            }
            token_index += 1;
        }
    }
    count
}

fn is_sep(b: u8) -> bool {
    b == 0 || b == b' ' || b == b'\t' || b == b'\r' || b == b'\n'
}