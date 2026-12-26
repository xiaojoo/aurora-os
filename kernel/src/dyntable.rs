//! 启动期动态表框架（ADR-860 首版在 `memory/dyntable`；ADR-861 提升为顶层叶模块）。
//!
//! ## 它是什么
//!
//! 把「按容量 N 定长、生命周期 = 整个内核」的表从 `.bss` 里的静态数组搬到
//! **启动期从 PMM 申请的连续页**：`BootTable` 保存一段已清零区域的 HHDM 基址与字节数，
//! 并按两种方式交给使用者：
//!
//! - `u32s` / `u64s`：4/8 字节原子数组切片（信号表这类无锁表）；
//! - `plain::<T>`：`BootSlice<T>`，锁保护的普通结构体槽（定时器表等，持锁后 `as_mut_slice`）。
//!
//! ## 为什么在 crate 根、不在 `memory` 下
//!
//! 本模块只依赖 `core`，不在任何强连通分量里。第一版放在 `memory` 下、唯一使用者是
//! `sched/signal`，靠一行别名导入才没把 `sched->memory` 环内站点顶上去（ADR-860）。
//! ADR-861 的第二个使用者 `time/timer` 与 `memory` 同在第一个 SCC 里——若继续放在
//! `memory` 下，`time -> memory` 会是一条**新的环内边**（ADR-044 棘轮拒绝）。
//! 因此与 `once` / `percpu` / `scratch` 同律放在 crate 根：`sched -> dyntable`、
//! `time -> dyntable` 都是环外单向边，同时把 `sched->memory` 的站点数降了一处。
//!
//! ## 不变量（使用者必须遵守）
//!
//! 1. `adopt` 只调一次，且在**任何任务/中断读者开始访问之前**（`stage_memory` 引导期，
//!    单核、尚无任务）；第二次 `adopt` 返回 `false` 且不改状态。
//! 2. `adopt` 清零整段区域后才发布基址（`Release`），读者先读基址（`Acquire`）再用。
//! 3. `u32s`/`u64s` 的 `byte_off` 必须按元素对齐；未引导、偏移未对齐、
//!    长度溢出或越界一律返回**空切片**（不 panic、不越界），边界判断由调用方再做。
//! 4. `plain::<T>` 每次 `adopt` 之后**每个区域只取一次**，随后把 `BootSlice<T>` 存进
//!    唯一保护它的锁里；`BootSlice::as_mut_slice` 只能用 `&mut self` 调（锁守卫独占）。
//!    区域按字节清零，所以 `T` 的全零位型必须是合法值（`bool=false`、枚举 0 号变体等）。
//! 5. 区域归 `MOD_BOOT`、永不归还（与 `alloc_handle_slots` 的连续帧同律）。
//!
//! ## unsafe 面
//!
//! 5 处 U2，全在本模块：`adopt` 的 `write_bytes`、`u32s`/`u64s` 的 `from_raw_parts`、
//! `BootSlice::as_mut_slice` 的 `from_raw_parts_mut`，以及 `BootSlice::get` 的共享引用
//! （ADR-863：给 `sync` 的等待队列表用——启动期写一次后存进 `Once`，只读共享）。使用者
//! （`sched/signal`、`time/timer`、`sync`）保持 0 处 unsafe。

use core::marker::PhantomData;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// 见模块头。`empty()` 之后、`adopt` 之前，所有视图都是空的。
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
    /// 调用方（`sched::signal::init` / `time::timer::init` / 宿主单测）保证 `va` 是页对齐、
    /// 可写、独占的连续区且长度不小于 `bytes`；本函数在发布前清零（全零位型对
    /// `AtomicU32`/`AtomicU64` 与 `BootSlice<T>` 的 `T` 合法），发布后区域按模块头第 5 条永不归还。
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

    /// 取 `[byte_off, byte_off + len * size_of::<T>())` 的锁保护普通结构体槽视图。
    ///
    /// 未引导、`byte_off` 未按 `align_of::<T>()` 对齐、`T` 是零尺寸类型、长度溢出或越界
    /// ⇒ 返回空 `BootSlice`（`len()==0`）。`T` 的全零位型必须合法（`adopt` 只清零）。
    ///
    /// **每个区域只调用一次**：返回值存进保护该区域的锁结构里（见模块头第 4 条）；
    /// 多次调用会得到两个都能 `as_mut_slice` 的视图，属调用方违约。
    pub fn plain<T>(&self, byte_off: usize, len: usize) -> BootSlice<T> {
        let elem = core::mem::size_of::<T>();
        let align = core::mem::align_of::<T>();
        let Some((base, bytes)) = self.region() else { return BootSlice::empty() };
        if elem == 0 || len == 0 || byte_off % align != 0 {
            return BootSlice::empty();
        }
        let Some(end) = len.checked_mul(elem).and_then(|n| n.checked_add(byte_off)) else {
            return BootSlice::empty();
        };
        if end > bytes {
            return BootSlice::empty();
        }
        let addr = base.checked_add(byte_off as u64);
        match addr {
            Some(addr) if addr != 0 => BootSlice { base: addr as usize, len, mark: PhantomData },
            _ => BootSlice::empty(),
        }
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

/// 锁保护普通结构体槽的视图（ADR-861，第二个使用者是 `time/timer`）。
///
/// 本身不包含锁：**锁在持有它的调用方结构里**（`IrqSpinLock<Table>`），
/// 所以只能在拿到守卫的 `&mut Table` 之后调 `as_mut_slice`；`&mut self` 借用
/// 让同一时刻只可能有一个可变切片。
///
/// `PhantomData<fn(T)>` 而不是 `*mut T`：视图里只存 `usize` 地址与长度，
/// 自动 `Send + Sync`（`IrqSpinLock<T>` 的 `T: Send` 边界需要它），不必再写 `unsafe impl`。
pub struct BootSlice<T> {
    base: usize,
    len: usize,
    mark: PhantomData<fn(T)>,
}

impl<T> BootSlice<T> {
    /// 空视图（未引导/参数非法）。
    pub const fn empty() -> Self {
        Self { base: 0, len: 0, mark: PhantomData }
    }

    /// 槽数。
    pub fn len(&self) -> usize {
        self.len
    }

    /// 是否为空视图。
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 取整个槽切片（调用方必须持有保护该区域的锁）。
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        if self.len == 0 {
            return &mut [];
        }
        // SAFETY: base 来自 BootTable::plain 对已发布连续区的 checked 切片（区域归 MOD_BOOT、
        // 永不归还）；T 的对齐/元素数已核，清零位型对该 T 合法；BootSlice 只从 plain 取一次
        // 并放进保护该区域的锁里，`&mut self` 保证同一时刻只有一个可变切片。
        unsafe { core::slice::from_raw_parts_mut(self.base as *mut T, self.len) }
    }

    /// 取第 `idx` 个元素的共享引用（只读视图，ADR-863）。
    ///
    /// 给「启动期写一次、之后只读」的表使用：`BootSlice` 存进 `Once<T>` 后只能拿到
    /// `&self`，`as_mut_slice` 永远不可达；共享引用只读，不构造整段可变切片。
    /// 越界、空视图或尚未发布都返回 `None`。
    pub fn get(&self, idx: usize) -> Option<&T>
    where
        T: Sync,
    {
        if idx >= self.len {
            return None;
        }
        // SAFETY: base 来自 BootTable::plain 的 checked 切片（T 对齐/长度已核、区域归
        // MOD_BOOT 且永不归还）；idx < len 只构造单个元素的共享引用；视图发布后只以
        // &self 读取（Once 不暴露 &mut），且 T: Sync 允许跨线程共享 &T。
        Some(unsafe { &*((self.base as *const T).add(idx)) })
    }
}