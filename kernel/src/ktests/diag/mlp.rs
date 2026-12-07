//! **ADR-406**：WP-6 L0 —— 量化 MLP 前向推理的数值一致性判据。
//!
//! ## 判据
//!
//! | # | 判据 |
//! |---|---|
//! | M1 | 前向推理得到**确定的** 4 维输出（逐元素等于宿主参考值）|
//! | M2 | 与**宿主侧 Python 独立重算**逐元素相等 |
//! | M3 | 同一输入连跑 3 次结果相同 |
//! | M4 | 换一个输入输出**必须变**（不是常量函数）|
//!
//! **M2 是核心**：它是 §9.3 那句「与参考实现一致」的落地。
//! 宿主侧用 Python 独立重算（**不是**调用同一份 Rust 代码），那是真正的第二台仪器。

use crate::ktest;
use crate::ktests::common::MLPROBE_ELF;

/// 槽偏移（与 `user/mlprobe/src/main.rs` 的 `OFF_*` 一一对应）。
const OFF_OUT1: u64 = 8;
const OFF_OUT2: u64 = 24;
const OFF_DET: u64 = 40;
const OFF_DISTINCT: u64 = 48;
const OFF_DONE: u64 = 56;

/// **宿主侧参考值**（`tools/` 之外用 Python 独立重算得到的）。
///
/// 算法：LCG `s = s*1103515245 + 12345 & 0x7FFFFFFF`，取 `(s>>16)&0xFF` 当 i8；
/// 前向：`i32` 累加 + `>>6` 再量化 + ReLU（隐藏层）。
///
/// **这些数不是从 Rust 侧抄的** —— 它们由 Python 脚本独立算出，两边只共享算法定义。
const REF_OUT1: [i32; 4] = [-239, -154, 139, 15];
const REF_OUT2: [i32; 4] = [-386, -265, 175, -300];

fn unpack(lo: u64, hi: u64) -> [i32; 4] {
    [
        lo as u32 as i32,
        (lo >> 32) as u32 as i32,
        hi as u32 as i32,
        (hi >> 32) as u32 as i32,
    ]
}

fn t_l0_mlp() -> bool {
    let loaded = match crate::sched::user::load(MLPROBE_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!("mlprobe: 装载失败 —— {}", crate::sched::user::describe_load(e));
            return false;
        }
    };
    let base = loaded.data_va;
    let t = match crate::sched::spawn_user(loaded.entry, loaded.stack_top, 0, loaded.owned) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("mlprobe: spawn_user 失败 {:?}", e);
            return false;
        }
    };
    let _ = crate::apic::with_interrupts(|| {
        crate::sched::wait_for_task(t, crate::clock::window_cycles(64))
    });
    // 收尾必须在读槽之后（与 sdkdemo 同一条）。
    let slot = |off: u64| crate::user::read_at(base + off);
    let (Some(o1a), Some(o1b), Some(o2a), Some(o2b), Some(det), Some(distinct), Some(done)) = (
        slot(OFF_OUT1),
        slot(OFF_OUT1 + 8),
        slot(OFF_OUT2),
        slot(OFF_OUT2 + 8),
        slot(OFF_DET),
        slot(OFF_DISTINCT),
        slot(OFF_DONE),
    ) else {
        crate::log_fatal!("mlprobe: 槽读不到（base={:#x}）", base);
        let _ = crate::sched::terminate_task(t);
        let _ = crate::ktests::common::drain_reap_for(t);
        return false;
    };
    let _ = crate::sched::terminate_task(t);
    let _ = crate::ktests::common::drain_reap_for(t);

    let got1 = unpack(o1a, o1b);
    let got2 = unpack(o2a, o2b);

    // M1 + M2：两个输入都必须等于宿主参考值
    let m1 = got1 == REF_OUT1;
    let m2 = got2 == REF_OUT2;
    // M3：确定性
    let m3 = det == 1;
    // M4：不是常量函数
    let m4 = distinct == 1 && got1 != got2;
    let ok = done == 1 && m1 && m2 && m3 && m4;
    crate::log_info!(
        "mlp-l0: M1 输入1={:?} 期望{:?} ⇒ {} | M2 输入2={:?} 期望{:?} ⇒ {} | M3 确定性={} | M4 非常量={} ⇒ {}",
        got1, REF_OUT1, m1, got2, REF_OUT2, m2, m3, m4, ok
    );
    if !ok {
        crate::log_fatal!("mlp-l0: 判据不成立（M1..M4 之一失败）");
    }
    ok
}
ktest!(KT_L0_MLP, t_l0_mlp);
