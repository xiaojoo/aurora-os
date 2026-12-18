//! `PerCpu<T, N>` 的宿主测试（ADR-760 第二十片）。
//!
//! 这些用例是**负样本导向**的：每条都对应一个"实现写错、单核启动路径也照样过"的错误。
//! 跑法：
//!
//! ```text
//! cargo test -p host-percpu
//! $env:MIRI_SYSROOT="H:/aurora-os/target/miri-sysroot"
//! cargo +nightly miri test -p host-percpu
//! ```

use host_percpu::PerCpu;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

/// miri 下把循环次数压下来（它按指令数算时间，1 万次会跑到天亮）。
fn rounds() -> u64 {
    if cfg!(miri) {
        10
    } else {
        10_000
    }
}

/// 与 `ApBoot` 同形的三字段结构：用来验"整体覆盖"而不是"逐字段写"。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Trio {
    a: u64,
    b: u64,
    c: u64,
}

/// `new` 把每个槽都填成同一个初值。
///
/// 负样本：如果实现写成 `slots: [Slot::new(init); N]` 但漏了某一维度的展开，
/// 只有槽 0 有值、其余是未初始化——单核启动时恰好看不到。
#[test]
fn new_fills_every_slot() {
    let p = PerCpu::<u32, 4>::new(7);
    for i in 0..4 {
        assert_eq!(*p.get(i), 7, "slot {i}");
    }
}

/// `set` 只动自己那个槽。
///
/// 这条是索引算错的负样本：`slots[cpu]` 写成 `slots[0]`、或者基址加错了量纲，
/// 会立刻让其它槽跟着变。
#[test]
fn set_touches_only_its_own_slot() {
    let p = PerCpu::<u32, 4>::new(0);
    p.set(2, 0xdead);
    assert_eq!(*p.get(0), 0);
    assert_eq!(*p.get(1), 0);
    assert_eq!(*p.get(2), 0xdead);
    assert_eq!(*p.get(3), 0);
}

/// `set` 是**整体覆盖**：三个字段一起换，不会出现"新 a 配旧 b"。
///
/// 对应 `AP_ARGS` 的真实形状——BSP 一次写 `stack_top/slot/expect_lapic` 三份，
/// AP 读到的必须是同一批。
#[test]
fn set_replaces_the_whole_value() {
    let p = PerCpu::<Trio, 2>::new(Trio { a: 1, b: 2, c: 3 });
    p.set(1, Trio { a: 0xaa, b: 0xbb, c: 0xcc });
    assert_eq!(*p.get(0), Trio { a: 1, b: 2, c: 3 });
    assert_eq!(*p.get(1), Trio { a: 0xaa, b: 0xbb, c: 0xcc });
}

/// 每槽独占一条 cache line，且类型自身大小 = `N × 64`。
///
/// 负样本：`Slot` 上漏掉 `#[repr(C, align(64))]`。漏了之后槽会挤在一起
/// （`u8` 的 8 槽只占 8 字节）——功能测试全绿，真机上表现为"每 CPU 计数器
/// 互相把对方的 cache line 打掉"，而这种事在单核 QEMU 里看不出来。
#[test]
fn slots_are_cache_line_separated() {
    let p = PerCpu::<u8, 8>::new(0);
    let base = p.slot_ptr(0) as usize;
    for i in 1..8 {
        let delta = (p.slot_ptr(i) as usize) - base;
        assert_eq!(delta, 64 * i, "slot {i} 的偏移是 {delta}，不是 64 的整数倍");
    }
    assert_eq!(std::mem::size_of::<PerCpu<u8, 8>>(), 8 * 64);
}

/// `slot_ptr` 与 `get` 指同一个地址——`release_mp_cpu` 传出去的那个地址，
/// 就是 AP 用 `get` 读到的那个对象。
#[test]
fn slot_ptr_agrees_with_get() {
    let p = PerCpu::<u64, 4>::new(11);
    for i in 0..4 {
        assert_eq!(p.slot_ptr(i) as *const u64, p.get(i) as *const u64, "slot {i}");
    }
}

/// `try_get` 越界回 `None`；`get` 越界 panic。
#[test]
fn try_get_is_none_past_the_end() {
    let p = PerCpu::<u32, 2>::new(0);
    assert!(p.try_get(1).is_some());
    assert!(p.try_get(2).is_none());
}

#[test]
#[should_panic(expected = "out of range")]
fn get_panics_past_the_end() {
    let p = PerCpu::<u32, 2>::new(0);
    let _ = p.get(2);
}

/// 多个线程各写各槽：**没有数据竞争**，结束后每槽等于自己那份的累计。
///
/// 这是 `unsafe impl Sync` 承诺的核心：不同槽可以被不同线程同时访问。
/// miri 会把"实现偷偷共享了一个 `&mut`"抓成 `Data race`。
#[test]
fn threads_write_disjoint_slots() {
    let p = Arc::new(PerCpu::<u64, 8>::new(0));
    let barrier = Arc::new(Barrier::new(8));
    let n = rounds();
    let mut hs = Vec::new();
    for i in 0..8usize {
        let p = p.clone();
        let b = barrier.clone();
        hs.push(thread::spawn(move || {
            b.wait();
            for k in 1..=n {
                p.set(i, k);
            }
        }));
    }
    for h in hs {
        h.join().unwrap();
    }
    for i in 0..8 {
        assert_eq!(*p.get(i), n, "slot {i}");
    }
}

/// 一个读者反复读槽 0，其余线程写自己的槽：读写落在不同槽上，**无竞争**。
///
/// 负样本：如果 `get` 内部做了什么"全局登记"（比如一把共享锁或一个共享计数器），
/// 这里在 miri 下会暴露出来。
#[test]
fn one_reader_while_others_write() {
    static SEEN: AtomicUsize = AtomicUsize::new(0);
    let p = Arc::new(PerCpu::<u64, 4>::new(0x5a5a));
    p.set(0, 0x5a5a);
    let stop = Arc::new(AtomicUsize::new(0));
    let n = rounds();

    let reader = {
        let p = p.clone();
        let stop = stop.clone();
        thread::spawn(move || {
            while stop.load(Ordering::Relaxed) == 0 {
                assert_eq!(*p.get(0), 0x5a5a);
                SEEN.fetch_add(1, Ordering::Relaxed);
            }
        })
    };

    // 修复㉔（2026-12-18，run 50288747314）：负载 CI 宿主上写线程的 rounds() 次 set 很短，
    // 读者线程可能从 spawn 到 stop 一次都没被调度（实测「读者一次都没跑到」，§二十八同款偶发）。
    // 在放写线程之前先让位等读者真正读到一次（有界 10s；读者循环条件是 stop==0，宿主活着
    // 就必然被调度），既消掉调度偶发，又把「读者已在跑、写线程随后并发写」的重叠见证坐实。
    let t0 = std::time::Instant::now();
    while SEEN.load(Ordering::Relaxed) == 0
        && t0.elapsed() < std::time::Duration::from_secs(10)
    {
        thread::yield_now();
    }
    let mut hs = Vec::new();
    for i in 1..4usize {
        let p = p.clone();
        hs.push(thread::spawn(move || {
            for k in 1..=n {
                p.set(i, k);
            }
        }));
    }
    for h in hs {
        h.join().unwrap();
    }
    stop.store(1, Ordering::Relaxed);
    reader.join().unwrap();
    assert!(SEEN.load(Ordering::Relaxed) > 0, "读者一次都没跑到");
    for i in 1..4 {
        assert_eq!(*p.get(i), n, "slot {i}");
    }
}