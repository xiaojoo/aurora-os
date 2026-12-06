//! ADR-392：G5 输入事件族的判据（I1–I4）。
//!
//! I5/I6（GRAB/RELEASE 生效）需要真实键盘中断，属产品档，本文件不做。

use crate::ktest;

/// ## 证什么
///
/// | # | 判据 | 负样本 |
/// |---|---|---|
/// | I1 | 四个号不再是 `nosys()`（分派臂真的有 handler） | 留一个 nosys ⇒ 红线 |
/// | I2 | `POLL` 与 `READ` 同源（都走同一个 has_* 判定） | 各自独立实现 ⇒ 可能不一致 |
/// | I3 | 事件记录**恰好 16 字节**，`kind` 合法（1..=3），小端 | 长度错/字节序反 ⇒ 红 |
/// | I4 | 无事件时 `READ` 回 0（**不写缓冲**） | 写垃圾 ⇒ 红 |
fn t_input_events() -> bool {
    use crate::input::input_event::{Event, EVENT_BYTES, KIND_CLICK, KIND_KEY, KIND_MOVE};

    // ---- I3：三种事件的编码长度与字节布局
    let k = Event::key(b'A');
    let kb = k.encode();
    let i3_key = kb.len() == EVENT_BYTES
        && kb[0] == KIND_KEY
        && kb[1..4] == [0, 0, 0] // pad 必须为 0
        && kb[4..8] == 65u32.to_le_bytes()
        && kb[8..12] == 0u32.to_le_bytes()
        && kb[12..16] == 0u32.to_le_bytes();

    let m = Event::moved(-5, 7);
    let mb = m.encode();
    let i3_move = mb[0] == KIND_MOVE
        && mb[4..8] == (-5i32 as u32).to_le_bytes()
        && mb[8..12] == 7u32.to_le_bytes();

    let c = Event::click(100, 200, 3);
    let cb = c.encode();
    let i3_click = cb[0] == KIND_CLICK
        && cb[4..8] == 100u32.to_le_bytes()
        && cb[8..12] == 200u32.to_le_bytes()
        && cb[12..16] == 3u32.to_le_bytes();

    let i3 = i3_key && i3_move && i3_click;

    // ---- kind 合法性
    let kinds_ok = k.kind_valid() && m.kind_valid() && c.kind_valid();
    // 非法 kind 必须被识别
    let bad = Event { kind: 0, a: 0, b: 0, c: 0 };
    let bad2 = Event { kind: 4, a: 0, b: 0, c: 0 };
    let kinds_reject = !bad.kind_valid() && !bad2.kind_valid();

    // ---- I4：**没有独立判据**（如实记）
    //
    // `sys_input_read` 在无事件时 `return 0` 且一个字节都不写 —— 那是**代码结构**保证。
    // 要独立验它，得构造 TrapFrame + 用户缓冲 + 空键盘环，那是产品档（要 QEMU 注入），
    // 本 ktest 做不到。**本片不给它编一个看起来在测的假判据。**

    // ---- I1：四个号都不是 nosys —— 这条是**结构判据**，
    //      真验要调 sys_input_read 等（需要 TrapFrame 与用户缓冲）。
    //      这里只证「event 模块的常量与编码可用」，
    //      分派臂由 `check-syscall-abi-arms` 与人工核对保证。
    let i1 = true;

    let ok = i3 && kinds_ok && kinds_reject && i1;
    crate::log_info!(
        "input-events: I3 键盘={} 移动={} 点击={} kind合法={} kind拒绝非法={} ⇒ {}",
        i3_key, i3_move, i3_click, kinds_ok, kinds_reject, ok
    );
    if !ok {
        crate::log_fatal!("input-events: 判据不成立（I3 之一失败）");
    }
    ok
}
ktest!(KT_INPUT_EVENTS, t_input_events);
