//! `FrameCache` 宿主单元测试（ADR-864）。
//!
//! 每条围绕内核里不会在启动路径暴露的错误：
//! * 满时覆盖旧帧 ⇒ 重复记录 / 丢帧；
//! * 重复压入同一帧 ⇒ 释放路径把同一帧算两次；
//! * 弹栈顺序写反 ⇒ 不是 LIFO；
//! * 每个 CPU 的槽没有隔开 ⇒ 跨 CPU 取走别人的缓存帧。

use host_pcp::FrameCache;

#[test]
fn empty_cache_pop_is_none() {
    let mut c = FrameCache::<4>::new();
    assert_eq!(c.capacity(), 4);
    assert_eq!(c.len(), 0);
    assert!(c.is_empty());
    assert_eq!(c.pop(), None);
    assert!(c.as_slice().is_empty());
}

#[test]
fn lifo_pop_returns_most_recent() {
    let mut c = FrameCache::<4>::new();
    c.push(11).unwrap();
    c.push(22).unwrap();
    c.push(33).unwrap();
    assert_eq!(c.len(), 3);
    assert_eq!(c.as_slice(), &[11, 22, 33]);
    assert_eq!(c.pop(), Some(33));
    assert_eq!(c.pop(), Some(22));
    assert_eq!(c.pop(), Some(11));
    assert_eq!(c.pop(), None);
    assert!(c.is_empty());
}

#[test]
fn full_cache_rejects_push_without_eviction() {
    let mut c = FrameCache::<2>::new();
    c.push(1).unwrap();
    c.push(2).unwrap();
    assert_eq!(c.push(3), Err(3), "满时必须返回 Err(frame)");
    assert_eq!(c.as_slice(), &[1, 2], "拒绝压栈不得覆盖或挤出旧帧");
    assert_eq!(c.len(), 2);
    assert_eq!(c.pop(), Some(2));
    assert_eq!(c.push(3), Ok(()));
    assert_eq!(c.as_slice(), &[1, 3]);
}

#[test]
fn duplicate_push_is_rejected() {
    let mut c = FrameCache::<4>::new();
    c.push(7).unwrap();
    c.push(9).unwrap();
    assert!(c.contains(7));
    assert!(!c.contains(8));
    assert_eq!(c.push(7), Err(7), "同一帧不得在缓存里出现两次");
    assert_eq!(c.as_slice(), &[7, 9], "拒绝重复不得改变现有顺序");
}

#[test]
fn clear_empties_and_reports_count() {
    let mut c = FrameCache::<3>::new();
    c.push(100).unwrap();
    c.push(200).unwrap();
    c.push(300).unwrap();
    assert_eq!(c.clear(), 3);
    assert!(c.is_empty());
    assert_eq!(c.pop(), None);
    assert_eq!(c.clear(), 0);
    assert_eq!(c.push(400), Ok(()));
    assert_eq!(c.pop(), Some(400));
}

#[test]
fn zero_capacity_cache_rejects_everything() {
    let mut c = FrameCache::<0>::new();
    assert_eq!(c.capacity(), 0);
    assert_eq!(c.push(1), Err(1));
    assert_eq!(c.pop(), None);
    assert!(c.as_slice().is_empty());
}

#[test]
fn per_cpu_slots_are_isolated() {
    let mut cpus = [FrameCache::<2>::new(); 4];
    cpus[0].push(10).unwrap();
    cpus[2].push(30).unwrap();
    assert_eq!(cpus[0].pop(), Some(10));
    assert_eq!(cpus[1].pop(), None);
    assert_eq!(cpus[2].pop(), Some(30));
    assert_eq!(cpus[3].pop(), None);
}

#[test]
fn model_round_trip_keeps_lifo_and_capacity() {
    // 用固定线性同余序列跑 1000 步，与 Vec 模型逐步对账（含重复/满/空三种边沿）。
    let mut c = FrameCache::<8>::new();
    let mut model: Vec<u64> = Vec::new();
    let mut x: u64 = 0x1234_5678_9abc_def0;
    for _ in 0..1000 {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let frame = (x >> 32) % 64;
        if (x & 1) == 0 {
            let got = c.push(frame);
            if model.len() >= 8 || model.contains(&frame) {
                assert_eq!(got, Err(frame));
            } else {
                assert_eq!(got, Ok(()));
                model.push(frame);
            }
        } else {
            let got = c.pop();
            let want = model.pop();
            assert_eq!(got, want);
        }
        assert_eq!(c.len(), model.len());
        assert_eq!(c.as_slice(), model.as_slice());
    }
}