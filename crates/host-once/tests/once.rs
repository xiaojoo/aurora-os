//! `Once<T>` 的宿主测试（ADR-760 第六片）。
//!
//! 这些用例是**负样本导向**的：每条都对应一个"实现写错也不会在单核启动路径暴露"的错误。
//! 跑法：
//!
//! ```text
//! cargo test -p host-once
//! MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly miri test -p host-once
//! ```

use host_once::Once;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

/// 空槽 → init → get 的基本形状。
#[test]
fn empty_then_init_then_get() {
    static X: Once<u64> = Once::new();
    assert!(!X.is_ready());
    assert_eq!(X.get(), None);
    assert!(X.init(0xdead_beef).is_ok());
    assert!(X.is_ready());
    assert_eq!(X.get(), Some(&0xdead_beef));
}

/// 重复 `init` **返回 Err 并把值还回来**——不是静默丢弃，也不是覆盖。
///
/// 这是把 `std::sync::OnceLock::set` 的语义照抄过来：启动编排里"重复初始化"
/// 是一个值得被看见的事实，而不是一个可以静默吞掉的错误。
#[test]
fn second_init_returns_value_unchanged() {
    static Y: Once<u32> = Once::new();
    assert!(Y.init(7).is_ok());
    match Y.init(99) {
        Ok(()) => panic!("第二次 init 不该成功"),
        Err(v) => assert_eq!(v, 99, "Err 里必须是调用方给的那个值"),
    }
    assert_eq!(Y.get(), Some(&7), "已发布的值不能被覆盖");
}

/// 先失败两次、第三次才成功：失败不该破坏槽位。
#[test]
fn failed_inits_leave_slot_usable() {
    static Z: Once<u8> = Once::new();
    assert!(Z.init(1).is_ok());
    assert!(Z.init(2).is_err());
    assert!(Z.init(3).is_err());
    assert_eq!(Z.get(), Some(&1));
}

/// 发布出去的必须是**完整的 T**，不是半写的。
///
/// 用一个够大的结构体，让"写到一半被读到"这件事如果发生就有机会被看见。
#[test]
fn published_value_is_complete() {
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    struct Big {
        a: [u64; 32],
        tail: u64,
    }
    static B: Once<Big> = Once::new();
    let mut a = [0u64; 32];
    for (i, x) in a.iter_mut().enumerate() {
        *x = i as u64;
    }
    assert!(B.init(Big { a, tail: 0x55aa }).is_ok());
    let got = B.get().expect("刚 init 过");
    for (i, x) in got.a.iter().enumerate() {
        assert_eq!(*x, i as u64, "第 {i} 个字段不完整");
    }
    assert_eq!(got.tail, 0x55aa);
}

/// **竞争**：16 个线程同时抢 `init`，恰好一个成功，其余都拿回自己的值。
///
/// 这条用例的价值在于它同时压三件事：
/// * CAS 只能有一个赢家（否则会出现"两次 write"）；
/// * 输家要么看到 `BUSY` 自旋、要么直接 `Err`，但**绝不能**成功；
/// * 结束后 `get` 必须是赢家那份值——用"每个线程写自己的编号"来断言，
///   如果被第二个写者覆盖，最终值就会与唯一成功者返回的编号不符。
#[test]
fn concurrent_init_has_exactly_one_winner() {
    const N: u32 = 16;
    static W: Once<u32> = Once::new();
    let barrier = Arc::new(Barrier::new(N as usize));
    let ok_count = Arc::new(AtomicU32::new(0));
    let winner = Arc::new(AtomicU32::new(u32::MAX));

    let mut hs = Vec::new();
    for i in 0..N {
        let b = Arc::clone(&barrier);
        let ok = Arc::clone(&ok_count);
        let win = Arc::clone(&winner);
        hs.push(thread::spawn(move || {
            b.wait();
            match W.init(i) {
                Ok(()) => {
                    ok.fetch_add(1, Ordering::SeqCst);
                    win.store(i, Ordering::SeqCst);
                }
                Err(v) => assert_eq!(v, i, "输家拿回的必须是自己的值"),
            }
        }));
    }
    for h in hs {
        h.join().expect("线程不该 panic");
    }

    assert_eq!(ok_count.load(Ordering::SeqCst), 1, "只能有一个赢家");
    let published = *W.get().expect("有一个赢家就必然已发布");
    assert_eq!(
        published,
        winner.load(Ordering::SeqCst),
        "发布的值必须是赢家写的那份（被覆盖说明出现了第二个写者）"
    );
}

/// 发布之后的并发读：每个线程都必须看到同一个值。
#[test]
fn concurrent_reads_all_see_published_value() {
    static R: Once<u64> = Once::new();
    assert!(R.init(0x1234_5678_9abc_def0).is_ok());
    let mut hs = Vec::new();
    for _ in 0..16 {
        hs.push(thread::spawn(|| {
            for _ in 0..1000 {
                assert_eq!(R.get(), Some(&0x1234_5678_9abc_def0));
            }
        }));
    }
    for h in hs {
        h.join().expect("读侧不该 panic");
    }
}

/// **内存序的负样本**：读者只在 `state` 那一根线上等，不经过 join。
///
/// 这条用例针对的是"把发布写成 `Relaxed`"这个错误。前几条用例都抓不到它——
/// 因为它们读 `get()` 之前都先 `join` 过写线程，而 `join` 本身就是一次
/// happens-before，会把 `v` 的写一起带过来。这里刻意**不 join**：
/// 读者与写者之间唯一的同步是 `Once::state`，所以发布序一旦写弱，
/// 读者就可能看到"就绪"而看不到值——在 miri 里这会当场变成
/// "读未初始化内存"的 UB。
///
/// 用法：先自旋等就绪，读到值立刻断言。写者错开一点，让读者先进入自旋。
#[test]
fn reader_in_spin_sees_complete_value() {
    const PAYLOAD: u64 = 0xdead_beef_cafe_1234;
    static P: Once<u64> = Once::new();
    let gate = Arc::new(Barrier::new(2));
    let g = Arc::clone(&gate);
    let reader = thread::spawn(move || {
        g.wait();
        loop {
            if let Some(v) = P.get() {
                assert_eq!(*v, PAYLOAD, "看到就绪但值不完整 ⇒ 发布序被写弱了");
                return;
            }
            std::hint::spin_loop();
        }
    });
    gate.wait();
    thread::yield_now();
    assert!(P.init(PAYLOAD).is_ok());
    reader.join().expect("读者不该 panic");
}