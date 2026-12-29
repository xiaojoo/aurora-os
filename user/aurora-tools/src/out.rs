//! 工具输出抽象：真实二进制走控制台，探针可接管为有界缓冲。

use aurora_user_runtime as rt;

/// 最小输出槽。实现不得 panic。
pub trait Out {
    fn write(&mut self, bytes: &[u8]);
}

/// 控制台句柄输出（按 128 字节分块，单次调用不超过内核 console_write 上限）。
pub struct ConsoleOut {
    pub handle: rt::Handle,
}

impl Out for ConsoleOut {
    fn write(&mut self, bytes: &[u8]) {
        let mut off = 0usize;
        while off < bytes.len() {
            let end = core::cmp::min(off + 128, bytes.len());
            if let Some(chunk) = bytes.get(off..end) {
                let _ = rt::console_write(self.handle, chunk);
            }
            off = end;
        }
    }
}

/// 写 ASCII 文本（库内常量保证为 ASCII）。
pub fn s(out: &mut dyn Out, text: &str) {
    out.write(text.as_bytes());
}

/// 写字节串。
pub fn bytes(out: &mut dyn Out, data: &[u8]) {
    out.write(data);
}

/// 写十进制 u64。
pub fn u64d(out: &mut dyn Out, mut value: u64) {
    if value == 0 {
        out.write(b"0");
        return;
    }
    let mut buf = [0u8; 20];
    let mut n = 0usize;
    while value > 0 && n < 20 {
        buf[n] = b'0' + (value % 10) as u8;
        value /= 10;
        n += 1;
    }
    let mut rev = [0u8; 20];
    let mut i = 0usize;
    while i < n {
        rev[i] = buf[n - 1 - i];
        i += 1;
    }
    out.write(&rev[..n]);
}

/// 写十进制 i64（含负号）。
pub fn i64d(out: &mut dyn Out, value: i64) {
    if value < 0 {
        out.write(b"-");
        let mag = value.unsigned_abs();
        u64d(out, mag);
    } else {
        u64d(out, value as u64);
    }
}

/// 写 16 位小写十六进制确认摘要。
pub fn token(out: &mut dyn Out, value: u64) {
    let mut buf = [0u8; 16];
    aurorafs_mkfs::format_token(value, &mut buf);
    out.write(&buf);
}

/// 写 `digits` 位小写十六进制（digits <= 16）。
pub fn hex(out: &mut dyn Out, value: u64, digits: usize) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 16];
    let n = core::cmp::min(digits, 16);
    let mut i = 0usize;
    while i < n {
        let shift = (n - 1 - i) * 4;
        let nib = ((value >> shift) & 0xF) as usize;
        buf[i] = HEX[nib];
        i += 1;
    }
    out.write(&buf[..n]);
}

/// 把 16 字节混合端序 GUID 写成标准 `8-4-4-4-12` 大写形式。
pub fn guid(out: &mut dyn Out, g: &[u8; 16]) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    // 标准 GUID 前三个字段按小端解释。
    let mut order = [0u8; 16];
    order[0] = g[3];
    order[1] = g[2];
    order[2] = g[1];
    order[3] = g[0];
    order[4] = g[5];
    order[5] = g[4];
    order[6] = g[7];
    order[7] = g[6];
    let mut i = 8usize;
    while i < 16 {
        order[i] = g[i];
        i += 1;
    }
    let mut k = 0usize;
    while k < 16 {
        if k == 4 || k == 6 || k == 8 || k == 10 {
            out.write(b"-");
        }
        let byte = order[k];
        let pair = [HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 0xF)]];
        out.write(&pair);
        k += 1;
    }
}