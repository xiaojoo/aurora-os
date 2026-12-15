//! `Scratch<T>` 的宿主测试（ADR-760 第二十六片）。
//!
//! 这些用例是**负样本导向**的：每条都对应一个"实现写错也不会在启动路径暴露"的错误。
//! 尤其是 `nested_with_returns_none` 与 `reader_sees_payload_written_by_another_thread`：
//! 前者抓"重入被放行"，后者抓"发布序被写弱"——两者在单线程启动路径上都不可能出现。
//!
//! 跑法：
//!
//! ```text
//! cargo test -p host-scratch
//! MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly miri test -p host-scratch
//! ```

use host_scratch::Scratch;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

/// `new` 之后**不需要任何初始化步骤**就能借到初值。
///
/// 这条看着平凡，但它区分了 `Scratch` 与 `Once`：`Once` 的初值是"未发布"，
/// `Scratch` 的初值就是构造时给的那个值，没有三态。
#[test]
fn new_then_with_sees_initial_value() {
    static S: Scratch<u64> = Scratch::new(0xa5a5_0000_1111_2222);
    assert_eq!(S.with(|v| *v), Some(0xa5a5_0000_1111_2222));
}

/// 闭包的返回值原样透出——这是 `with` 唯一的输出通道，
/// 因为借用的切片/引用都带不出去。
#[test]
fn with_propagates_closure_return() {
    static S: Scratch<[u8; 8]> = Scratch::new([0; 8]);
    let sum = S.with(|b| {
        for (i, x) in b.iter_mut().enumerate() {
            *x = i as u8;
        }
        b.iter().map(|x| u32::from(*x)).sum::<u32>()
    });
    assert_eq!(sum, Some(28));
    assert_eq!(S.with(|b| *b), Some([0, 1, 2, 3, 4, 5, 6, 7]));
}

/// **重入返回 `None`**，而且内层那次失败不能干扰外层的借用。
///
/// 这一条就是整个类型的核心。改前那种 `UnsafeCell` + 注释的写法在这里会给出
/// 第二份 `&mut T`，而不会有任何东西报错。
#[test]
fn nested_with_returns_none_and_outer_write_survives() {
    static S: Scratch<u8> = Scratch::new(0);
    let outer = S.with(|o| {
        *o = 42;
        let inner = S.with(|i| {
            *i = 7;
        });
        assert_eq!(inner, None, "重入必须返回 None，不能放行第二份 &mut");
        *o
    });
    assert_eq!(outer, Some(42));
    assert_eq!(
        S.with(|v| *v),
        Some(42),
        "内层那次被拒绝，所以缓冲里只能是外层写的 42"
    );
}

/// 释放之后可以再次进入，且**值保留**（它不是一个需要每次清零的池）。
#[test]
fn buffer_is_reusable_after_release() {
    static S: Scratch<u64> = Scratch::new(1);
    assert_eq!(
        S.with(|v| {
            *v += 1;
            *v
        }),
        Some(2)
    );
    assert_eq!(
        S.with(|v| {
            *v += 1;
            *v
        }),
        Some(3)
    );
}

/// **竞争**：8 个线程各抢 50 轮，任一刻至多一个线程在闭包里。
///
/// 判据有三条：
/// * `peak`（同时在里面的人数的历史最大值）必须是 1；
/// * 必须真的有人进去过，否则那条断言什么也没证明；
/// * 缓冲里的值等于"进入总次数"——每次进入恰好 +1，被 `None` 跳过的轮次不写。
///   这一条同时排掉"两个线程都进去了但只有一个 +1 被保留"的情况。
#[test]
fn concurrent_with_never_overlaps() {
    const N: usize = 8;
    const ROUNDS: usize = 50;
    static S: Scratch<u64> = Scratch::new(0);
    let inside = Arc::new(AtomicU32::new(0));
    let peak = Arc::new(AtomicU32::new(0));
    let entered = Arc::new(AtomicU32::new(0));

    let mut hs = Vec::new();
    for _ in 0..N {
        let ins = Arc::clone(&inside);
        let pk = Arc::clone(&peak);
        let en = Arc::clone(&entered);
        hs.push(thread::spawn(move || {
            for _ in 0..ROUNDS {
                let got = S.with(|v| {
                    let cur = ins.fetch_add(1, Ordering::SeqCst) + 1;
                    pk.fetch_max(cur, Ordering::SeqCst);
                    // 制造一段重叠窗口：如果 CAS 漏了，这里一定会把 peak 顶到 2。
                    for _ in 0..16 {
                        std::hint::spin_loop();
                    }
                    *v += 1;
                    ins.fetch_sub(1, Ordering::SeqCst);
                    *v
                });
                if got.is_some() {
                    en.fetch_add(1, Ordering::SeqCst);
                }
            }
        }));
    }
    for h in hs {
        h.join().expect("线程不该 panic");
    }

    assert_eq!(peak.load(Ordering::SeqCst), 1, "任何时刻至多一个线程在闭包里");
    let total = u64::from(entered.load(Ordering::SeqCst));
    assert!(total > 0, "至少要有人真的进去过，否则这条用例没证明任何事");
    assert_eq!(
        S.with(|v| *v),
        Some(total),
        "每次成功进入恰好 +1；数值不等说明有两次进入共用了一次写"
    );
}

/// **交接可见性**：写线程在闭包里写，读线程在**另一次**闭包里读。
///
/// 两者之间唯一的 happens-before 来自 `busy` 的 `store(Release)` 与
/// `compare_exchange(Acquire)`——刻意**不** `join` 写线程，否则 `join` 本身就是
/// 一次同步，会把这件事掩盖掉。所以这条是"把 `Release`/`Acquire` 写弱"
/// 那个错误的负样本：写弱之后，读者可能借到缓冲却读到半写的值，
/// 在 miri 里这直接是 data race。
#[test]
fn reader_sees_payload_written_by_another_thread() {
    const PAYLOAD: u64 = 0xdead_beef_cafe_1234;
    static S: Scratch<u64> = Scratch::new(0);
    let gate = Arc::new(Barrier::new(2));
    let writer_inside = Arc::new(AtomicBool::new(false));
    let reader_saw_busy = Arc::new(AtomicBool::new(false));
    let g = Arc::clone(&gate);
    let inside = Arc::clone(&writer_inside);
    let proceed = Arc::clone(&reader_saw_busy);
    let writer = thread::spawn(move || {
        g.wait();
        S.with(|v| {
            inside.store(true, Ordering::Release);
            // 等读者先确认 busy 拒绝，再写载荷并靠 busy 的 Release 发布。
            while !proceed.load(Ordering::Acquire) {
                thread::yield_now();
            }
            *v = PAYLOAD;
        })
        .expect("写侧首次借用不该被占用");
    });

    gate.wait();
    // 等写线程真正拿到缓冲：否则读者可能先借到初值 0，把并发顺序当成发布错误。
    while !writer_inside.load(Ordering::Acquire) {
        thread::yield_now();
    }
    assert_eq!(S.with(|_| ()), None, "写线程还在闭包里时，读者必须看到 busy");
    reader_saw_busy.store(true, Ordering::Release);
    loop {
        if let Some(v) = S.with(|v| *v) {
            assert_eq!(v, PAYLOAD, "借到了缓冲却读到半写的值 ⇒ busy 的发布序被写弱了");
            break;
        }
        thread::yield_now();
    }
    writer.join().expect("写侧不该 panic");
}

/// **记录一条事实，不是期望**：闭包 panic（unwind）之后 `busy` 停在 `true`。
///
/// `with` 里刻意没有 drop guard——内核 `panic = "abort"`，进程直接结束，
/// 不存在"下一个调用者"。宿主是 unwind，于是这个状态在宿主上看得见。
/// 这条用例把它钉下来，是为了让"以后要不要加 drop guard"这个问题有一个
/// 可执行的描述，而不是一句"反正内核是 abort"。
#[test]
fn panic_leaves_it_busy_after_unwind() {
    static S: Scratch<u8> = Scratch::new(0);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        S.with(|v| {
            *v = 1;
            panic!("boom");
        });
    }));
    assert!(r.is_err(), "闭包 panic 应当传到调用方");
    assert_eq!(
        S.with(|_| ()),
        None,
        "unwind 之后 busy 停在 true —— 这是记录，不是期望"
    );
}

/// 真实用法那块尺寸（4 KiB，与 `ELF_SCRATCH` 同级）能进 `static`，且 `with` 不复制。
#[test]
fn large_buffer_borrow_does_not_escape() {
    const N: usize = 4096;
    static S: Scratch<[u8; N]> = Scratch::new([0u8; N]);
    let r = S.with(|b| {
        b[0] = 1;
        b[N - 1] = 2;
        u32::from(b[0]) + u32::from(b[N - 1])
    });
    assert_eq!(r, Some(3));
    assert_eq!(S.with(|b| (b[0], b[N - 1])), Some((1, 2)));
}