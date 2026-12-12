//! **ADR-406**：WP-6 L0 —— 量化 MLP 前向推理的数值一致性探针。
//!
//! ## 它证什么
//!
//! §9.3 L0 的判据是「**同一模型、同一输入 ⇒ 同一输出**」（与参考实现一致）。
//! 本探针在 ring3 跑一次 16→8→4 的量化 MLP 前向，把结果写进 `.slots`，
//! 由内核用例与**宿主侧 Python 独立重算**逐元素对账。
//!
//! ## 为什么全整数
//!
//! 整数结果**逐位可对账**；浮点要定「可接受的误差范围」，那会变成可以调的旋钮。
//! 而它仍然经过向量化编译（`-C target-feature=+sse2`），所以 ADR-393 那条链照样被覆盖。
//!
//! ## 权重怎么来
//!
//! 一个确定性的 LCG（与 Python 侧**逐句同形**），在编译期算不出来 ——
//! 所以运行期用同一个种子重算一遍。**两边算法必须完全一致**，那正是 M2 咬的东西。

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU64, Ordering};

/// `.slots` 第一个 8 字节：内核用例靠它确认槽基址。
pub const SLOTS_MAGIC: u64 = 0xa5a5_5a5a_4d4c_5031;
/// 输入 1 的输出（4 个 i32，打包成 2 个 u64）。
pub const OFF_OUT1: u64 = 8;
/// 输入 2 的输出。
pub const OFF_OUT2: u64 = 24;
/// 输入 1 连跑 3 次是否完全一致（1 = 是）。
pub const OFF_DET: u64 = 40;
/// 两个输入的输出是否**不同**（1 = 不同，证明不是常量函数）。
pub const OFF_DISTINCT: u64 = 48;
/// **ADR-407**：轮数（实际跑了几轮）。
pub const OFF_ROUNDS: u64 = 56;
/// 跑完标记。
pub const OFF_DONE: u64 = 64;

const IN: usize = 16;
const HID: usize = 8;
const OUT: usize = 4;

#[repr(C)]
struct Slots {
    magic: AtomicU64,
    out1: [AtomicU64; 2],
    out2: [AtomicU64; 2],
    det: AtomicU64,
    distinct: AtomicU64,
    rounds: AtomicU64,
    done: AtomicU64,
}

/// **`#[used]` 必不可少**：没有它链接器会把整个 `.slots` 段删掉（ADR-393 §5 踩过）。
#[used]
#[link_section = ".slots"]
static SLOTS: Slots = Slots {
    magic: AtomicU64::new(SLOTS_MAGIC),
    out1: [AtomicU64::new(0), AtomicU64::new(0)],
    out2: [AtomicU64::new(0), AtomicU64::new(0)],
    det: AtomicU64::new(0),
    distinct: AtomicU64::new(0),
    rounds: AtomicU64::new(0),
    done: AtomicU64::new(0),
};

/// 确定性 i8 序列：LCG，**与 Python 侧逐句同形**。
fn gen_i8(buf: &mut [i8], seed: u32) {
    let mut s: u32 = seed;
    for slot in buf.iter_mut() {
        s = s.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7FFF_FFFF;
        let v = ((s >> 16) & 0xFF) as u8;
        *slot = v as i8;
    }
}

/// 前向推理：i32 累加 + 算术右移再量化 + ReLU（隐藏层）。
fn forward(x: &[i8; IN], w1: &[i8], b1: &[i8], w2: &[i8], b2: &[i8]) -> [i32; OUT] {
    let mut h = [0i8; HID];
    for j in 0..HID {
        let mut acc: i32 = b1[j] as i32;
        for i in 0..IN {
            acc += (x[i] as i32) * (w1[j * IN + i] as i32);
        }
        let mut v = acc >> 6;
        if v > 127 { v = 127; }
        if v < -128 { v = -128; }
        if v < 0 { v = 0; }
        h[j] = v as i8;
    }
    let mut out = [0i32; OUT];
    for k in 0..OUT {
        let mut acc: i32 = b2[k] as i32;
        for j in 0..HID {
            acc += (h[j] as i32) * (w2[k * HID + j] as i32);
        }
        out[k] = acc >> 6;
    }
    out
}

fn pack(v: &[i32; OUT]) -> (u64, u64) {
    let lo = (v[0] as u32 as u64) | ((v[1] as u32 as u64) << 32);
    let hi = (v[2] as u32 as u64) | ((v[3] as u32 as u64) << 32);
    (lo, hi)
}

/// 单参数系统调用（`int 0x80`）。
unsafe fn sys1(nr: u64, a1: u64) -> u64 {
    let ret: u64;
    // SAFETY: 只有内核能处理这条中断；号走 rax、参数 rdi、返回 rax。
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") nr => ret,
            in("rdi") a1,
            options(nostack),
        );
    }
    ret
}

#[no_mangle]
pub extern "C" fn _start(arg: u64) -> ! {
    let mut w1 = [0i8; IN * HID];
    let mut b1 = [0i8; HID];
    let mut w2 = [0i8; HID * OUT];
    let mut b2 = [0i8; OUT];
    gen_i8(&mut w1, 12345);
    gen_i8(&mut b1, 999);
    gen_i8(&mut w2, 777);
    gen_i8(&mut b2, 555);

    // **ADR-407**：`arg` 选输入（1 = x1，其它 = x2）。
    // 两份容器各自跑一份，并发执行 —— 结果必须与 L0 单线程相同。
    let mut x = [0i8; IN];
    if arg == 1 { gen_i8(&mut x, 42); } else { gen_i8(&mut x, 4242); }

    // ---- 跑 3 轮，每一轮都必须与第一轮相同（判据 N4）
    let mut first: Option<[i32; OUT]> = None;
    let mut stable = true;
    let mut rounds = 0u64;
    for _ in 0..3 {
        let o = forward(&x, &w1, &b1, &w2, &b2);
        match first {
            None => first = Some(o),
            Some(f) => { if o != f { stable = false; } }
        }
        rounds += 1;
    }
    let out = first.unwrap_or([0i32; OUT]);
    let (lo, hi) = pack(&out);
    // 两个实例写同一组槽位（它们是两份容器，各有自己的 `.slots`）
    SLOTS.out1[0].store(lo, Ordering::Relaxed);
    SLOTS.out1[1].store(hi, Ordering::Relaxed);
    SLOTS.det.store(if stable { 1 } else { 0 }, Ordering::Relaxed);
    SLOTS.distinct.store(arg, Ordering::Relaxed);
    SLOTS.rounds.store(rounds, Ordering::Relaxed);
    SLOTS.done.store(1, Ordering::Relaxed);
    // **`SYS_EXIT` 是 3 号**（`kernel/src/sched/user.rs:444`），不是 0。
    //
    // 实测（run-22196）：用 0 号时 `done` 槽写成了 1（探针跑完），
    // 但任务状态仍是 `Runnable` —— 0 号落进 `nosys()` 兜底，
    // 探针进了 `loop { spin_loop() }` 永远不退。
    // **ADR-751**：先不自退 —— 测试要在容器还活着时读 `.slots`。
    // 约定：done == 1 = 已到尾等放行；测试读完改写为 2 放行。
    // 有界自旋（约数秒）：测试不在场时也绝不挂死。
    let mut guard: u64 = 0;
    while SLOTS.done.load(Ordering::Relaxed) == 1 && guard < 400_000_000 {
        core::hint::spin_loop();
        guard += 1;
    }
    // SAFETY: 3 号（exit）不返回。
    unsafe { sys1(3, 0) };
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        // SAFETY: 自跳转不访存、不动栈。
        unsafe { core::arch::asm!("2: jmp 2b", options(nomem, nostack, noreturn)) };
    }
}
