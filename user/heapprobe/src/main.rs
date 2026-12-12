//! **ADR-529**：用户态堆的**端到端探针**。
//!
//! ## 为什么要有它
//!
//! ADR-528 建了堆的**层**（`mmap` 封装 + bump 分配器 + 五个测试），
//! 但那些测试**不调 syscall** —— 它们只验了公式。
//!
//! 文档 §1.3 说的是「`user/` 全树 0 处 `global_allocator`」。
//! **本片把那个 0 变成 1**，并且让它真的跑起来。
//!
//! ## 为什么用共享内存槽而不是串口
//!
//! 实测（本片）：初版试图用 `rt::console_write` 打串口，而那需要
//! `rt::find_console(si_va)`。但 `spawn_user(entry, stack, 0, owned)` 的第三参是 `rdi`，
//! 传 0 就拿不到 StartupInfo 页 ⇒ **一个字节都没打出来**。
//!
//! 共享内存槽是与 `auicalc` 同一条路径，而那条路径已实测可用。
//!
//! ## 三个槽
//!
//! | 槽 | 含义 |
//! |---|---|
//! | 0 | 哨兵魔数 `0x4845_4150`（"HEAP"）|
//! | 1 | `mmap` 返回的堆基址（非 0 才算拿到）|
//! | 2 | `Vec::push` 之后已用字节数 |
//! | 3 | 完成标志（1 = 跑到尾）|

#![no_std]
#![no_main]

use aurora_user_runtime as rt;
use core::sync::atomic::{AtomicU64, Ordering};

/// **哨兵魔数。** 内核靠它确认「它以为的槽位地址」就是真的槽位地址。
const MAGIC: u64 = 0x4845_4150;

/// 四个槽。`/// **四个槽放在一个结构体里**——与 `auicalc` 同一做法。
///
/// 实测（本片）：四个独立 `static` 会被链接器分开排，
/// 于是 `.slots` 段里只有第一个，后三个落到了 `.data`。
/// **一个结构体才能保证它们连续。**
#[repr(C)]
struct Slots {
    magic: AtomicU64,
    heap: AtomicU64,
    used: AtomicU64,
    done: AtomicU64,
    max_pages: AtomicU64,
    probe_rounds: AtomicU64,
}

#[used]
#[no_mangle]
#[link_section = ".slots"]
static SLOTS: Slots = Slots {
    magic: AtomicU64::new(0),
    heap: AtomicU64::new(0),
    used: AtomicU64::new(0),
    done: AtomicU64::new(0),
    max_pages: AtomicU64::new(0),
    probe_rounds: AtomicU64::new(0),
};

// ---- **ADR-529：登记一个真的 `global_allocator`** ----

/// 全局 bump 分配器。
struct Heap;

/// 单线程分配器宿主。
///
/// **不用 Mutex**：ring3 不开线程，而 `Mutex::lock` 需要 `Sleeper` 参数、
/// 在 `GlobalAlloc` 里调它会把分配变成一次可能睡眠的操作。
struct AllocCell(core::cell::UnsafeCell<rt::BumpAlloc>);

// SAFETY: 单线程；ring3 不开线程，且本程序只在 `_start` 里分配。
unsafe impl Sync for AllocCell {}

static ALLOC: AllocCell = AllocCell(core::cell::UnsafeCell::new(rt::BumpAlloc::new()));

unsafe impl core::alloc::GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        // SAFETY: 单线程，且分配器不重入（它不调任何会分配的代码）。
        let a = unsafe { &mut *ALLOC.0.get() };
        unsafe { a.alloc(layout.size(), layout.align()) }
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: core::alloc::Layout) {
        // **bump 不回收** —— 见 ADR-528 的容量说明。
    }
}

#[global_allocator]
static GLOBAL: Heap = Heap;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // **ADR-529**：本探针不抛 panic。真到这里就把 done 标成 0xDEAD 并退。
    SLOTS.done.store(0xDEAD, Ordering::Relaxed);
    rt::exit(1)
}

#[no_mangle]
pub extern "C" fn _start(_arg: u64) -> ! {
    // **① 先立哨兵** —— 内核拿到槽地址后先看它对不对。
    SLOTS.magic.store(MAGIC, Ordering::Relaxed);

    // **② 真的申请一块堆。**
    let heap = rt::mmap(rt::BumpAlloc::CHUNK).unwrap_or(core::ptr::null_mut());
    SLOTS.heap.store(heap as u64, Ordering::Relaxed);

    // **②b ADR-532：二分探测 `mmap` 的真实上限。**
    //
    // 实测（ADR-531）：64 KiB（16 页）可用，256 KiB（64 页）不可用。
    // 但那两个数之间**哪里是边界不知道** —— 本片用二分把它测出来。
    //
    // 边界只能是 1..=64 页（内核 `MAX_LAZY_PAGES = 64`）。
    // 每次探一个值：成功就记下它，失败就往小走。
    let mut lo = 1u64;
    let mut hi = 64u64;
    let mut best = 0u64;
    // 二分：最多 6 次（log2 64）。
    let mut rounds = 0;
    while lo <= hi && rounds < 8 {
        let mid = (lo + hi) / 2;
        let len = (mid * 4096) as usize;
        match rt::mmap(len) {
            Ok(p) => {
                best = mid;
                let _ = rt::munmap(p, len);
                lo = mid + 1;
            }
            Err(_) => {
                if mid == 0 {
                    break;
                }
                hi = mid - 1;
            }
        }
        rounds += 1;
    }
    SLOTS.max_pages.store(best, Ordering::Relaxed);
    SLOTS.probe_rounds.store(rounds as u64, Ordering::Relaxed);

    // **③ 真的 `Vec::push`** —— 这一步会走 `global_allocator`。
    let mut v: MiniVec<u64> = MiniVec::new();
    let mut k = 0u64;
    while k < 8 {
        v.push(k);
        k += 1;
    }
    let used = v.len() * core::mem::size_of::<u64>();
    SLOTS.used.store(used as u64, Ordering::Relaxed);

    // **④ 标完成并退。**
    SLOTS.done.store(1, Ordering::Relaxed);
    // ADR-751/726: wait for the kernel test to release us after it has read the slots.
    // Bounded spin (test absent => self-exit), no syscall while spinning.
    let mut guard: u64 = 0;
    while SLOTS.done.load(Ordering::Relaxed) == 1 && guard < 400_000_000 {
        core::hint::spin_loop();
        guard += 1;
    }
    rt::exit(0);
}

/// **最小的 `Vec` —— 只用堆，不用 `alloc` crate 的高级 API。**
///
/// 为什么不直接 `extern crate alloc`：那会引入 `alloc` 的整个面，
/// 而本片要验的只是「`global_allocator` 能被调到」。
/// **用最小的东西验最关键的事。**
struct MiniVec<T> {
    ptr: *mut T,
    len: usize,
    cap: usize,
}

impl<T: Copy> MiniVec<T> {
    const fn new() -> Self {
        Self { ptr: core::ptr::null_mut(), len: 0, cap: 0 }
    }

    fn push(&mut self, v: T) {
        if self.len == self.cap {
            let new_cap = if self.cap == 0 { 8 } else { self.cap * 2 };
            let sz = core::mem::size_of::<T>();
            let layout = match core::alloc::Layout::from_size_align(
                new_cap * sz,
                core::mem::align_of::<T>(),
            ) {
                Ok(l) => l,
                Err(_) => return,
            };
            // SAFETY: layout 已构造成功；新块由 global_allocator 给出。
            let np = unsafe { core::alloc::GlobalAlloc::alloc(&GLOBAL, layout) } as *mut T;
            if np.is_null() {
                return;
            }
            let mut i = 0usize;
            while i < self.len {
                // SAFETY: 两块都至少 self.len 个 T。
                unsafe { core::ptr::write(np.add(i), core::ptr::read(self.ptr.add(i))) };
                i += 1;
            }
            self.ptr = np;
            self.cap = new_cap;
        }
        // SAFETY: len < cap，写在容量内。
        unsafe { core::ptr::write(self.ptr.add(self.len), v) };
        self.len += 1;
    }

    fn len(&self) -> usize {
        self.len
    }
}
