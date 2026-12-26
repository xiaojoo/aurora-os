//! 启动期动态表框架（ADR-860，阶段 B 首片）。
//!
//! ## 它是什么
//!
//! 把「按容量 N 定长、生命周期 = 整个内核」的表从 `.bss` 里的静态数组搬到
//! **启动期从 PMM 申请的连续页**：`BootTable` 保存一段已清零区域的 HHDM 基址与字节数，
//! 并按 4/8 字节原子数组切片的方式交给使用者（`u32s` / `u64s`）。
//!
//! ## 为什么（ADR-179 / ADR-858）
//!
//! - 静态数组的容量只能写死常量：信号表原来写死 `MAX_SIG_TASKS = 96`，而任务槽上界是
//!   `MAX_TASKS_TOTAL = 2048`，第 97 个任务起 `sigaction`/`raise`/`deliver` 静默失效
//!   （ADR-858 记录的新发现）。
//! - 把静态数组直接调到 2048 会把约 536 KiB 塞进 `.bss`，推高镜像布局，并可能撞上
//!   `phys_alloc_above` 的连续块（ADR-179 的实测教训：「不靠把 `MAX_*` 调大来解决问题」）。
//! - 容量由调用方在 `init` 时传入（信号表传 `sched::MAX_TASKS_TOTAL`），
//!   数字只有一个来源，不再需要「两份数字靠一个不存在的用例对账」。
//!
//! ## 不变量（使用者必须遵守）
//!
//! 1. `adopt` 只调一次，且在**任何任务/中断读者开始访问之前**（`stage_memory` 引导期，
//!    单核、尚无任务）；第二次 `adopt` 返回 `false` 且不改状态。
//! 2. `adopt` 清零整段区域后才发布基址（`Release`），读者先读基址（`Acquire`）再用。
//! 3. `u32s`/`u64s` 的 `byte_off` 必须按元素对齐；未引导、偏移未对齐、
//!    长度溢出或越界一律返回**空切片**（不 panic、不越界），边界判断由调用方再做。
//! 4. 区域归 `MOD_BOOT`、永不归还（与 `alloc_handle_slots` 的连续帧同律）。
//!
//! ## 为什么只有 u32/u64 两种切片
//!
//! 今天唯一的使用者是信号表：`pending`/`active`/`mask` 是 `AtomicU32`，
//! `handlers` 是 `AtomicU64`。定时器表与等待队列表（ADR-858 阶段 B 余项）是锁保护的
//! 普通结构，等它们迁移时再加对应视图，不预先造空接口（AGENTS 硬约束第 2 条）。

use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// 见模块头。`empty()` 之后、`adopt` 之前，所有切片视图都是空的。
pub struct BootTable {
    /// 段基址（HHDM 虚地址）；0 = 尚未引导。写一次（`Release`），之后只读。
    base: AtomicU64,
    /// 段总字节数；0 = 尚未引导。写在 `base` 的 `Release` 之前，读者看到非零 `base` 即可见。
    bytes: AtomicUsize,
}

impl BootTable {
    /// 空的表（尚未引导）：所有视图都返回空切片。
    pub const fn empty() -> Self {
        Self { base: AtomicU64::new(0), bytes: AtomicUsize::new(0) }
    }

    /// 段基址（`0` = 尚未引导）。
    pub fn base(&self) -> u64 {
        self.base.load(Ordering::Acquire)
    }

    /// 段总字节数（`0` = 尚未引导）。
    pub fn bytes(&self) -> usize {
        if self.base.load(Ordering::Acquire) == 0 {
            0
        } else {
            self.bytes.load(Ordering::Acquire)
        }
    }

    /// 清零 `va` 起的 `bytes` 字节并发布为表区域；返回是否发布成功。
    ///
    /// 返回 `false`（且不改状态）= `va == 0` / `bytes == 0` / 已经发布过。
    ///
    /// ## 谁保证不变量
    ///
    /// 调用方（`sched::signal::init` / 宿主单测）保证 `va` 是页对齐、可写、独占的连续区
    /// 且长度不小于 `bytes`；本函数在发布前清零（全零位型对 `AtomicU32`/`AtomicU64` 合法），
    /// 发布后区域按模块头第 4 条永不归还。
    pub fn adopt(&self, va: u64, bytes: usize) -> bool {
        if va == 0 || bytes == 0 || self.base.load(Ordering::Acquire) != 0 {
            return false;
        }
        // SAFETY: va/bytes 来自调用方保证的独占连续区（内核里是 `alloc_boot_contig`
        // 返回的 MOD_BOOT 页，页对齐、永不归还）；发布之前无读者；写全零字节。
        unsafe {
            core::ptr::write_bytes(va as *mut u8, 0, bytes);
        }
        self.bytes.store(bytes, Ordering::Relaxed);
        self.base.store(va, Ordering::Release);
        true
    }

    /// 取 `[byte_off, byte_off + len*4)` 的 `AtomicU32` 切片视图。
    ///
    /// 未引导、`byte_off` 未 4 字节对齐、长度溢出或越界 ⇒ 返回空切片。
    pub fn u32s(&self, byte_off: usize, len: usize) -> &'static [AtomicU32] {
        let Some((base, bytes)) = self.region() else { return &[] };
        if byte_off % 4 != 0 || len == 0 {
            return &[];
        }
        let Some(end) = len.checked_mul(4).and_then(|n| n.checked_add(byte_off)) else {
            return &[];
        };
        if end > bytes {
            return &[];
        }
        // SAFETY: base 是已清零发布的连续页（HHDM VA，页对齐）；`[byte_off, end)` 在
        // bytes 之内且 4 字节对齐；全零位型对 AtomicU32 合法；区域永不归还 ⇒ 'static 成立。
        unsafe { core::slice::from_raw_parts((base + byte_off as u64) as *const AtomicU32, len) }
    }

    /// 取 `[byte_off, byte_off + len*8)` 的 `AtomicU64` 切片视图。
    ///
    /// 未引导、`byte_off` 未 8 字节对齐、长度溢出或越界 ⇒ 返回空切片。
    pub fn u64s(&self, byte_off: usize, len: usize) -> &'static [AtomicU64] {
        let Some((base, bytes)) = self.region() else { return &[] };
        if byte_off % 8 != 0 || len == 0 {
            return &[];
        }
        let Some(end) = len.checked_mul(8).and_then(|n| n.checked_add(byte_off)) else {
            return &[];
        };
        if end > bytes {
            return &[];
        }
        // SAFETY: 同 `u32s`，只是元素换成 8 字节对齐的 AtomicU64。
        unsafe { core::slice::from_raw_parts((base + byte_off as u64) as *const AtomicU64, len) }
    }

    /// 已发布区域 `(base, bytes)`；未引导返回 `None`。
    fn region(&self) -> Option<(u64, usize)> {
        let base = self.base.load(Ordering::Acquire);
        if base == 0 {
            return None;
        }
        let bytes = self.bytes.load(Ordering::Acquire);
        if bytes == 0 {
            None
        } else {
            Some((base, bytes))
        }
    }
}