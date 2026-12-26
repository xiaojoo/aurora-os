//! `BootTable` / `BootSlice<T>` 的宿主测试（ADR-866，阶段 B 第五片）。
//!
//! 这些用例是**负样本导向**的：每条都对应一个「实现写错也不会在启动路径暴露」的错误：
//! 未对齐/越界/溢出被放行、`adopt` 重复清零、`get` 越界、只读视图看不到写入、
//! 发布序写弱导致读者看不到清零后的区域等。
//!
//! 跑法：
//!
//! ```text
//! cargo test -p host-dyntable
//! MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly miri test -p host-dyntable
//! ```

use core::sync::atomic::{AtomicU32, Ordering};

use host_dyntable::{BootSlice, BootTable};

/// 页对齐的真实宿主内存：`adopt` 会按字节清零并通过裸指针发布视图。
#[repr(C, align(4096))]
struct Page([u8; 4096]);

fn page() -> Box<Page> {
    Box::new(Page([0u8; 4096]))
}

/// 取 `&mut Page` 的裸地址作为 `u64`（内核里这里是 HHDM 虚地址）。
fn addr(page: &mut Page) -> u64 {
    (page as *mut Page) as u64
}

/// 普通结构体槽：全零位型合法（`AtomicU32=0`、`u64=0`），对齐 8。
#[repr(C)]
struct Slot {
    tag: AtomicU32,
    value: u64,
}

/// 零尺寸类型：`plain::<Zst>` 必须返回空视图。
struct Zst;

#[test]
fn empty_table_views_are_empty_and_invalid_adopt_rejected() {
    let table = BootTable::empty();
    assert_eq!(table.base(), 0);
    assert_eq!(table.bytes(), 0);
    assert!(table.u32s(0, 1).is_empty());
    assert!(table.u64s(0, 1).is_empty());
    let mut plain = table.plain::<Slot>(0, 1);
    assert_eq!(plain.len(), 0);
    assert!(plain.is_empty());
    assert!(plain.as_mut_slice().is_empty());
    assert!(plain.get(0).is_none());

    let mut p = page();
    let va = addr(&mut p);
    assert!(!table.adopt(0, 64), "va==0 必须拒绝");
    assert!(!table.adopt(va, 0), "bytes==0 必须拒绝");
    assert_eq!(table.base(), 0);
    assert_eq!(table.bytes(), 0);
    assert!(table.u32s(0, 1).is_empty());
}

#[test]
fn adopt_zeroes_bytes_and_publishes_base_and_size() {
    let mut p = page();
    for b in p.0.iter_mut() {
        *b = 0xA5;
    }
    let va = addr(&mut p);
    let table = BootTable::empty();
    assert!(table.adopt(va, 256));
    assert_eq!(table.base(), va);
    assert_eq!(table.bytes(), 256);
    assert!(p.0[..256].iter().all(|&b| b == 0), "adopt 必须清零前 256 字节");
    assert!(p.0[256..].iter().all(|&b| b == 0xA5), "adopt 不得越界清零 bytes 之后的内存");

    // 发布后的三种视图都非空，且读到的是清零后的值。
    assert_eq!(table.u32s(0, 4).len(), 4);
    assert_eq!(table.u64s(0, 2).len(), 2);
    assert_eq!(table.u32s(0, 4)[0].load(Ordering::Relaxed), 0);
    assert_eq!(table.u64s(0, 2)[1].load(Ordering::Relaxed), 0);
}

#[test]
fn second_adopt_is_rejected_without_touching_state_or_memory() {
    let mut p1 = page();
    let mut p2 = page();
    for b in p2.0.iter_mut() {
        *b = 0x3C;
    }
    let va1 = addr(&mut p1);
    let va2 = addr(&mut p2);
    let table = BootTable::empty();
    assert!(table.adopt(va1, 128));
    assert_eq!(table.base(), va1);
    assert_eq!(table.bytes(), 128);

    assert!(!table.adopt(va2, 128), "第二次 adopt 必须返回 false");
    assert_eq!(table.base(), va1, "被拒绝的 adopt 不得改 base");
    assert_eq!(table.bytes(), 128, "被拒绝的 adopt 不得改 bytes");
    assert!(p2.0.iter().all(|&b| b == 0x3C), "被拒绝的 adopt 不得清零第二段内存");
}

#[test]
fn u32s_honors_alignment_bounds_and_zero_length() {
    let mut p = page();
    let va = addr(&mut p);
    let table = BootTable::empty();
    assert!(table.adopt(va, 128));

    let full = table.u32s(0, 32);
    assert_eq!(full.len(), 32);
    full[0].store(0x1234_5678, Ordering::Relaxed);
    full[31].store(0x9ABC_DEF0, Ordering::Relaxed);
    assert_eq!(table.u32s(0, 32)[0].load(Ordering::Relaxed), 0x1234_5678);
    assert_eq!(table.u32s(0, 32)[31].load(Ordering::Relaxed), 0x9ABC_DEF0);

    assert_eq!(table.u32s(4, 31).len(), 31);
    assert_eq!(table.u32s(124, 1).len(), 1);
    assert!(table.u32s(0, 0).is_empty(), "len==0 返回空切片");
    assert!(table.u32s(2, 1).is_empty(), "byte_off 未按 4 对齐");
    assert!(table.u32s(124, 2).is_empty(), "越过 bytes 末尾");
    assert!(table.u32s(128, 1).is_empty(), "起点等于 bytes 末尾");
    assert!(table.u32s(0, usize::MAX / 4 + 1).is_empty(), "len*4 溢出");
    assert!(table.u32s(4, usize::MAX / 4).is_empty(), "byte_off+len*4 溢出");
}

#[test]
fn u64s_honors_alignment_bounds_and_overflow() {
    let mut p = page();
    let va = addr(&mut p);
    let table = BootTable::empty();
    assert!(table.adopt(va, 128));

    let all = table.u64s(0, 16);
    assert_eq!(all.len(), 16);
    all[0].store(0x0102_0304_0506_0708, Ordering::Relaxed);
    all[15].store(0xFFFF_EEEE_DDDD_CCCC, Ordering::Relaxed);
    let again = table.u64s(0, 16);
    assert_eq!(again[0].load(Ordering::Relaxed), 0x0102_0304_0506_0708);
    assert_eq!(again[15].load(Ordering::Relaxed), 0xFFFF_EEEE_DDDD_CCCC);

    assert_eq!(table.u64s(8, 15).len(), 15);
    assert_eq!(table.u64s(120, 1).len(), 1);
    assert!(table.u64s(0, 0).is_empty(), "len==0 返回空切片");
    assert!(table.u64s(4, 1).is_empty(), "byte_off 未按 8 对齐");
    assert!(table.u64s(120, 2).is_empty(), "越过 bytes 末尾");
    assert!(table.u64s(128, 1).is_empty(), "起点等于 bytes 末尾");
    assert!(table.u64s(0, usize::MAX / 8 + 1).is_empty(), "len*8 溢出");
    assert!(table.u64s(8, usize::MAX / 8).is_empty(), "byte_off+len*8 溢出");
}

#[test]
fn plain_typed_view_mut_and_shared_access() {
    let mut p = page();
    let va = addr(&mut p);
    let table = BootTable::empty();
    assert!(table.adopt(va, 128));

    let mut view = table.plain::<Slot>(16, 2);
    assert_eq!(view.len(), 2);
    assert!(!view.is_empty());
    {
        let s = view.as_mut_slice();
        s[0].tag.store(7, Ordering::Relaxed);
        s[0].value = 11;
        s[1].tag.store(8, Ordering::Relaxed);
        s[1].value = 22;
    }
    assert_eq!(view.get(0).map(|s| (s.tag.load(Ordering::Relaxed), s.value)), Some((7, 11)));
    assert_eq!(view.get(1).map(|s| (s.tag.load(Ordering::Relaxed), s.value)), Some((8, 22)));
    assert!(view.get(2).is_none(), "get 越界必须返回 None");

    // 同一区域再取一个 1 槽视图（只读共享测试用）：读到的是同一个首元素。
    let mut one = table.plain::<Slot>(16, 1);
    assert_eq!(one.as_mut_slice()[0].value, 11);
    assert_eq!(one.get(0).map(|s| s.value), Some(11));
}

#[test]
fn plain_rejects_zst_misalignment_overflow_and_bounds() {
    let mut p = page();
    let va = addr(&mut p);
    let table = BootTable::empty();
    assert!(table.adopt(va, 128));

    assert_eq!(table.plain::<Slot>(0, 8).len(), 8, "128/16=8 槽恰好到末尾");
    assert!(table.plain::<Slot>(4, 1).is_empty(), "byte_off 未按 align_of::<Slot>()=8 对齐");
    assert!(table.plain::<Zst>(0, 4).is_empty(), "零尺寸类型必须拒绝");
    assert!(table.plain::<Slot>(0, 0).is_empty(), "len==0 返回空视图");
    assert!(table.plain::<Slot>(112, 2).is_empty(), "越过 bytes 末尾");
    assert!(table.plain::<Slot>(128, 1).is_empty(), "起点等于 bytes 末尾");
    assert!(table.plain::<Slot>(0, usize::MAX / 16 + 1).is_empty(), "len*size 溢出");
    assert!(table.plain::<Slot>(16, usize::MAX / 16).is_empty(), "offset+len*size 溢出");

    let mut empty = BootSlice::<Slot>::empty();
    assert!(empty.is_empty());
    assert_eq!(empty.len(), 0);
    assert!(empty.as_mut_slice().is_empty());
    assert!(empty.get(0).is_none());
}

#[test]
fn reader_sees_region_after_adopt_release() {
    let mut p = page();
    let va = addr(&mut p);
    let table = BootTable::empty();
    let ready = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let t = &table;
        let r = &ready;
        let reader = scope.spawn(move || {
            while t.base() == 0 {
                std::hint::spin_loop();
            }
            let words = t.u64s(0, 2);
            let seen = words.len() == 2
                && t.bytes() == 128
                && words[0].load(Ordering::Acquire) == 0
                && words[1].load(Ordering::Acquire) == 0;
            words[0].store(0x55AA, Ordering::Release);
            r.store(seen, Ordering::Release);
        });
        assert!(table.adopt(va, 128));
        while !ready.load(Ordering::Acquire) {
            std::hint::spin_loop();
        }
        reader.join().unwrap();
    });
    assert!(ready.load(Ordering::Acquire), "读者必须在 Release/Acquire 后看到清零后的区域");
    assert_eq!(table.u64s(0, 2)[0].load(Ordering::Acquire), 0x55AA);
    let _ = &mut p;
}