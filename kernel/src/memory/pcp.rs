//! 每 CPU 的 order-0 页帧缓存核心（ADR-864，阶段 B 第四片）。
//!
//! 这个文件是**纯数据结构**：只保存页帧号栈，不碰 `FrameInfo`、PMM 锁或台账。
//! 内核在 `mm::State.pcp` 里按 `MAX_CPUS` 各放一份 `FrameCache<32>`，所有入口都在
//! 既有 PMM 锁内；宿主测试副本见 `crates/host-pcp`（`#[path]` 引本文件，不抄第二份）。
//!
//! 为什么是 LIFO：刚释放的帧最可能还在同一 CPU 的缓存里，下一次 order-0 分配直接
//! 拿回同一帧；满时返回 `Err(frame)` 让调用方把帧留在全局空闲池，绝不在缓存里做
//! 覆盖（覆盖会重复记录同一帧，释放路径会把它当两次归还）。

/// 固定深度的页帧号栈。`N` 由调用方（内核是 `PCP_CAP`，宿主测试用小值）决定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameCache<const N: usize> {
    frames: [u64; N],
    len: usize,
}

impl<const N: usize> FrameCache<N> {
    /// 空缓存。
    pub const fn new() -> Self {
        Self { frames: [0; N], len: 0 }
    }

    /// 容量（最多能暂存多少帧）。
    pub const fn capacity(&self) -> usize {
        N
    }

    /// 当前暂存的帧数。
    pub const fn len(&self) -> usize {
        self.len
    }

    /// 是否为空。
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 帧号是否已在缓存里（`push` 的重复防御）。
    pub fn contains(&self, frame: u64) -> bool {
        let mut i = 0;
        while i < self.len {
            if self.frames[i] == frame {
                return true;
            }
            i += 1;
        }
        false
    }

    /// 压栈。满或重复时返回 `Err(frame)`，**不改变缓存内容**。
    pub fn push(&mut self, frame: u64) -> Result<(), u64> {
        if self.len >= N || self.contains(frame) {
            return Err(frame);
        }
        self.frames[self.len] = frame;
        self.len += 1;
        Ok(())
    }

    /// 弹栈（LIFO）。空返回 `None`。
    pub fn pop(&mut self) -> Option<u64> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        let frame = self.frames[self.len];
        self.frames[self.len] = 0;
        Some(frame)
    }

    /// 清空并返回清出的帧数。
    pub fn clear(&mut self) -> usize {
        let n = self.len;
        self.frames = [0; N];
        self.len = 0;
        n
    }

    /// 当前有效内容（栈底到栈顶）。
    pub fn as_slice(&self) -> &[u64] {
        &self.frames[..self.len]
    }
}