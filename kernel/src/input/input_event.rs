//! **ADR-392**：输入事件族的记录格式与取事件逻辑（G5）。
//!
//! ## 为什么单独一个模块
//!
//! `kbd` 与 `mouse` 各自管硬件（扫描码、中断、环形缓冲），
//! 而 **56–59 号需要一个统一的「事件」形状**给用户态。
//! 把拼装逻辑放在这里，是为了让判据能直接测「记录 16 字节长什么样」，
//! 而不必起 QEMU 注入键盘。
//!
//! ## 记录格式（16 字节，固定）
//!
//! ```text
//! u8  kind   (1 = 键盘, 2 = 鼠标移动, 3 = 鼠标点击)
//! u8  pad[3]
//! u32 a      (键盘 = ASCII；鼠标 = x)
//! u32 b      (鼠标 = y)
//! u32 c      (鼠标 = 按键位)
//! ```
//!
//! **为什么固定长度**：判据要能逐字节核对。可变长会让「长度对不对」变成第二个被测物。

/// 一条事件记录的字节数。
pub const EVENT_BYTES: usize = 16;

/// 键盘事件。
pub const KIND_KEY: u8 = 1;
/// 鼠标移动事件。
pub const KIND_MOVE: u8 = 2;
/// 鼠标点击事件。
pub const KIND_CLICK: u8 = 3;

/// 一条事件（**纯数据**，不含取事件的动作）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// 种类（1..=3）。
    pub kind: u8,
    pub a: u32,
    pub b: u32,
    pub c: u32,
}

impl Event {
    /// 键盘事件。
    pub const fn key(ch: u8) -> Self {
        Self { kind: KIND_KEY, a: ch as u32, b: 0, c: 0 }
    }

    /// 鼠标移动。
    pub const fn moved(x: i32, y: i32) -> Self {
        Self { kind: KIND_MOVE, a: x as u32, b: y as u32, c: 0 }
    }

    /// 鼠标点击。
    pub const fn click(x: i32, y: i32, buttons: u8) -> Self {
        Self { kind: KIND_CLICK, a: x as u32, b: y as u32, c: buttons as u32 }
    }

    /// 种类合法（`1..=3`）。判据 I3 直接读它。
    pub const fn kind_valid(&self) -> bool {
        self.kind >= KIND_KEY && self.kind <= KIND_CLICK
    }

    /// 编成 16 字节。**固定长度，小端**（与仓库其它记录一致）。
    pub fn encode(&self) -> [u8; EVENT_BYTES] {
        let mut out = [0u8; EVENT_BYTES];
        out[0] = self.kind;
        // out[1..4] 是 pad，保持 0。
        out[4..8].copy_from_slice(&self.a.to_le_bytes());
        out[8..12].copy_from_slice(&self.b.to_le_bytes());
        out[12..16].copy_from_slice(&self.c.to_le_bytes());
        out
    }
}
