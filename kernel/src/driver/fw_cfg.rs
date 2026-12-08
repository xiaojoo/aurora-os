//! ADR-364：QEMU `fw_cfg` 的最小驱动 —— 只做 `ramfb` 需要的那三件事。
//!
//! ## 为什么需要它
//!
//! ADR-363 的裁决：显示域第二台仪器（QEMU `screendump`）失效，是因为 OVMF 的 GOP 缓冲
//! （`0x80000000`）与 QEMU 的 `vga.vram`（`0xfd000000`）不是同一块内存。
//! **主流系统的解法是 OS 自己拥有扫描输出**，而 QEMU 上对应的机制就是 `ramfb`：
//! 把"我要用哪块内存当扫描缓冲"写回 `fw_cfg`，QEMU 就从那里读。
//!
//! ## 协议（QEMU `docs/specs/fw_cfg.txt`）
//!
//! ```text
//! 0x510  16 位  selector  写：选中一个条目
//! 0x511   8 位  data      读/写：按 8 位粒度传数据
//! 0x514  16 位  dma       （本驱动不用 DMA，只走 PIO）
//! ```
//!
//! 找条目：selector `FW_CFG_FILE_DIR`(0x19) 指向一个目录，格式是
//! `u32 count` 后跟 `count` 条 `FWCfgFile { u32 size; u16 select; u16 reserved; char name[56] }`。
//! 名字是 **56 字节定长、不是 NUL 结尾**，所以比较必须按长度来——用 `strcmp` 会读过界。
//!
//! ## 为什么这个文件受 `check-driver-ctx` 管
//!
//! 它直接 `in`/`out` 端口，绕过 `DriverCtx` 的句柄表。ADR-030 决定 4 允许 `driver/mod.rs`
//! 含 volatile 访问器（它自己就是那层），**但新驱动不许**。
//! 本文件已加进 `tools/aurora.py` 的 `DRIVER_MODULES`，从第一天起受同一条门禁约束——
//! 门禁会拒绝这里出现 `read_volatile`/`write_volatile`/`from_raw_parts`/`ptr::`。
//! 端口访问走 `hw::inb/outb/inw/outw`（`bus/hw.rs` 里既有的合规入口）。

use crate::bus::hw;

/// selector 端口。
const FW_CFG_SELECTOR: u16 = 0x510;
/// data 端口（8 位）。
const FW_CFG_DATA: u16 = 0x511;
/// 文件目录条目的 selector。
const FW_CFG_FILE_DIR: u16 = 0x19;
/// 名字字段宽度（**定长、不 NUL 结尾**）。
const NAME_LEN: usize = 56;
/// 目录条目除名字外的字节数：`u32 size + u16 select + u16 reserved`。
const ENTRY_HEAD: usize = 8;
/// 目录条目总数上限。QEMU 实际只有十几个，256 是防呆。
const MAX_ENTRIES: usize = 256;

/// `fw_cfg` 失败原因。每种各一个名字 —— "起不来"必须能归因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FwCfgError {
    /// 目录读不出来（QEMU 没给 / 不是 QEMU）。
    NoDirectory,
    /// 目录条目数荒谬（0 或超过 `MAX_ENTRIES`）。
    BadCount,
    /// 找不到指定名字的条目。
    NotFound,
    /// 条目大小与预期不符（例如 `etc/ramfb` 不是 28 字节）。
    BadSize,
}

fn select(sel: u16) {
    hw::outw(FW_CFG_SELECTOR, sel);
}

fn read_u8() -> u8 {
    hw::inb(FW_CFG_DATA)
}

fn read_u16() -> u16 {
    let lo = u16::from(read_u8());
    let hi = u16::from(read_u8());
    lo | (hi << 8)
}

fn read_u32() -> u32 {
    let lo = u32::from(read_u16());
    let hi = u32::from(read_u16());
    lo | (hi << 16)
}

fn write_u8(v: u8) {
    hw::outb(FW_CFG_DATA, v);
}

fn write_u16(v: u16) {
    write_u8(v as u8);
    write_u8((v >> 8) as u8);
}

fn write_u32(v: u32) {
    write_u16(v as u16);
    write_u16((v >> 16) as u16);
}

/// 在目录里找一个条目，返回 `(selector, size)`。
///
/// **名字比较按 56 字节定长做，遇到 NUL 就停** —— 不能假设它以 NUL 结尾，
/// 也不能假设它后面全是零（QEMU 的填充不保证）。
pub fn find(name: &[u8]) -> Result<(u16, u32), FwCfgError> {
    if name.is_empty() || name.len() > NAME_LEN {
        return Err(FwCfgError::NotFound);
    }
    select(FW_CFG_FILE_DIR);
    // **ADR-495：`FW_CFG_FILE_DIR` 的所有多字节字段都是「大端」。**
    //
    // 实测：直接读得 `count=234881024` = `0x0E000000`；QEMU 实际只有 **14** 个条目。
    // 高字节在前 ⇒ 字段是大端，而 `read_u32` 按小端组装。
    let count = read_u32().swap_bytes();
    if count == 0 || count as usize > MAX_ENTRIES {
        return Err(FwCfgError::BadCount);
    }
    let mut i = 0u32;
    while i < count {
        // 同样是大端（见上）。
        let size = read_u32().swap_bytes();
        let sel = read_u16().swap_bytes();
        let _reserved = read_u16();
        // 读名字：先收进本地缓冲，再比。
        let mut buf = [0u8; NAME_LEN];
        let mut k = 0usize;
        while k < NAME_LEN {
            let b = read_u8();
            if let Some(dst) = buf.get_mut(k) {
                *dst = b;
            }
            k += 1;
        }
        // 定长比较：只比到 name 的长度，且要求 buf 在 name 之后是 NUL 或名字边界。
        if name_matches(&buf, name) {
            return Ok((sel, size));
        }
        i += 1;
    }
    Err(FwCfgError::NotFound)
}

/// `buf`（56 字节定长）的前 `name.len()` 字节是否等于 `name`，且后面紧跟 NUL。
fn name_matches(buf: &[u8; NAME_LEN], name: &[u8]) -> bool {
    let mut i = 0usize;
    while i < name.len() {
        match (buf.get(i), name.get(i)) {
            (Some(&a), Some(&b)) if a == b => {}
            _ => return false,
        }
        i += 1;
    }
    // 名字必须在这里结束：要么是 NUL，要么正好用满 56 字节。
    name.len() == NAME_LEN || buf.get(name.len()) == Some(&0)
}

/// `ramfb` 配置结构（QEMU `hw/display/ramfb.c`，**28 字节**）。
///
/// ```text
/// u64 addr;      // 扫描缓冲的**物理地址**
/// u32 fourcc;    // 像素格式（DRM fourcc）
/// u32 flags;     // bit0 = 大端
/// u32 width;
/// u32 height;
/// u32 stride;    // 字节/行
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RamfbConfig {
    /// 扫描缓冲的物理地址。
    pub addr: u64,
    /// DRM fourcc 格式码。
    pub fourcc: u32,
    /// 标志位（bit0 = 大端）。
    pub flags: u32,
    /// 宽（像素）。
    pub width: u32,
    /// 高（像素）。
    pub height: u32,
    /// 步长（字节/行）。
    pub stride: u32,
}

/// `RamfbConfig` 的字节数。
pub const RAMFB_CONFIG_BYTES: usize = 28;
/// DRM fourcc `XR24`（XRGB8888，本仓库帧缓冲的格式）。
pub const FOURCC_XR24: u32 = 0x3432_5258;

impl RamfbConfig {
    /// 按小端序列化（QEMU 期望的就是小端）。
    pub fn to_bytes(&self) -> [u8; RAMFB_CONFIG_BYTES] {
        let mut o = [0u8; RAMFB_CONFIG_BYTES];
        let a = self.addr.to_le_bytes();
        let mut i = 0usize;
        while i < 8 {
            if let (Some(d), Some(s)) = (o.get_mut(i), a.get(i)) {
                *d = *s;
            }
            i += 1;
        }
        let rest = [
            self.fourcc.to_le_bytes(),
            self.flags.to_le_bytes(),
            self.width.to_le_bytes(),
            self.height.to_le_bytes(),
            self.stride.to_le_bytes(),
        ];
        let mut k = 0usize;
        while k < rest.len() {
            if let Some(chunk) = rest.get(k) {
                let mut j = 0usize;
                while j < 4 {
                    if let (Some(d), Some(s)) = (o.get_mut(8 + k * 4 + j), chunk.get(j)) {
                        *d = *s;
                    }
                    j += 1;
                }
            }
            k += 1;
        }
        o
    }
}

/// 把 `ramfb` 配置写回 `fw_cfg`。**这是"OS 拥有扫描输出"的那一下。**
pub fn set_ramfb(cfg: &RamfbConfig) -> Result<(), FwCfgError> {
    let (sel, size) = find(b"etc/ramfb")?;
    if size as usize != RAMFB_CONFIG_BYTES {
        return Err(FwCfgError::BadSize);
    }
    select(sel);
    let bytes = cfg.to_bytes();
    let mut i = 0usize;
    while i < RAMFB_CONFIG_BYTES {
        if let Some(&b) = bytes.get(i) {
            write_u8(b);
        }
        i += 1;
    }
    Ok(())
}
