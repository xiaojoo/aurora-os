//! **ADR-477**：第一个真跑在 **ring3** 的 AUI 应用 —— 计算器。
//!
//! ## 它做什么
//!
//! ```text
//! 读 DISPLAY_INFO → 创建表面 → 填像素 → ACQUIRE → PRESENT → 写证据 → EXIT
//! ```
//!
//! ## 为什么只能用 `aui-core` + `aui-calc`
//!
//! | crate | 能进 ring3？ |
//! |---|---|
//! | `aui-core` / `aui-calc` | ✅ `no_std` 零依赖 |
//! | `aui-host` | ❌ `std` |
//! | `aui-render` | ✅ `no_std`（但本片只需填像素）|
//!
//! ## **顺序不能错**
//!
//! `SYS_DISPLAY_PRESENT` 要已 ACQUIRE（`submit::gfx_owns_display()`），否则 `E_DENIED`。
//! 所以 `ACQUIRE → PRESENT → RELEASE`，且**本片先试一次未 ACQUIRE 的 PRESENT**，
//! 把那个错误码也写进证据槽。

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU64, Ordering};

// --------------------------------------------------------------------------- 系统调用号

/// 创建表面。
const SYS_SURFACE_CREATE: u64 = 88;
/// 读显示信息。
const SYS_DISPLAY_INFO: u64 = 94;
/// 提交到显示。
const SYS_DISPLAY_PRESENT: u64 = 95;
/// 拿到显示持有权。
const SYS_DISPLAY_ACQUIRE: u64 = 96;
/// 放开显示持有权。
const SYS_DISPLAY_RELEASE: u64 = 97;
/// 退出。
const SYS_EXIT: u64 = 3;

// --------------------------------------------------------------------------- 证据槽

/// `.slots` 第一个 8 字节：内核用例靠它确认槽基址。
/// **与其它产物的魔数不同**。
pub const SLOTS_MAGIC: u64 = 0xa1c0_a1c0_4770_0001;

/// 证据槽布局。
///
/// **字段顺序就是内存顺序**，内核侧按偏移取值。
#[repr(C)]
struct Slots {
    magic: AtomicU64,
    /// `SYS_DISPLAY_INFO` 的返回值（字节数）。
    info_ret: AtomicU64,
    /// 屏幕宽（从 DISPLAY_INFO 读出）。
    screen_w: AtomicU64,
    /// 屏幕高。
    screen_h: AtomicU64,
    /// `SYS_SURFACE_CREATE` 的返回值（句柄或负错码）。
    surface: AtomicU64,
    /// **未 ACQUIRE 就 PRESENT** 的返回值（应为 `E_DENIED`）。
    present_early: AtomicU64,
    /// `SYS_DISPLAY_ACQUIRE` 的返回值。
    acquire: AtomicU64,
    /// ACQUIRE 后 `SYS_DISPLAY_PRESENT` 的返回值。
    present: AtomicU64,
    /// `SYS_DISPLAY_RELEASE` 的返回值。
    release: AtomicU64,
    /// 完成标志（1 = 跑到尾）。
    done: AtomicU64,
}

/// **`#[used]` 是必须的**：没它链接器会因「没人读」把整个 `.slots` 段删掉，
/// 内核拿到 `data_va = 0`。这是 ADR-393 实测踩过的坑。
#[used]
#[link_section = ".slots"]
static SLOTS: Slots = Slots {
    magic: AtomicU64::new(SLOTS_MAGIC),
    info_ret: AtomicU64::new(0),
    screen_w: AtomicU64::new(0),
    screen_h: AtomicU64::new(0),
    surface: AtomicU64::new(0),
    present_early: AtomicU64::new(0),
    acquire: AtomicU64::new(0),
    present: AtomicU64::new(0),
    release: AtomicU64::new(0),
    done: AtomicU64::new(0),
};

// --------------------------------------------------------------------------- 系统调用

/// 四参数系统调用（`int 0x80`，号在 `rax`，参数 `rdi/rsi/rdx/r10`，返回 `rax`）。
///
/// **与 `user/runtime` 同一条约定**：`int 0x80` 不动 `rcx`/`r11`，所以不声明它们被破坏。
/// 第四个参数走 `r10`。
unsafe fn sys4(nr: u64, a1: u64, a2: u64, a3: u64, a4: u64) -> u64 {
    let ret: u64;
    // SAFETY: 只有内核能处理这条中断；号走 rax、参数走 rdi/rsi/rdx/r10、返回 rax。
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") nr => ret,
            in("rdi") a1,
            in("rsi") a2,
            in("rdx") a3,
            in("r10") a4,
            options(nostack),
        );
    }
    ret
}

/// 一参数系统调用。
unsafe fn sys1(nr: u64, a1: u64) -> u64 {
    unsafe { sys4(nr, a1, 0, 0, 0) }
}

/// 无参数系统调用。
unsafe fn sys0(nr: u64) -> u64 {
    unsafe { sys4(nr, 0, 0, 0, 0) }
}

// --------------------------------------------------------------------------- 一个脏矩形

/// 与内核 `submit::DirtyRect` **逐位一致**（w/h/x/y 各 u32，16 字节）。
#[repr(C)]
#[derive(Clone, Copy)]
struct DirtyRect {
    w: u32,
    h: u32,
    x: u32,
    y: u32,
}

// --------------------------------------------------------------------------- 入口

/// 入口。`_arg` 是内核传进来的参数（本片不用）。
#[no_mangle]
pub extern "C" fn _start(_arg: u64) -> ! {
    // ---- 1) 读显示信息（32 字节）
    let mut info = [0u8; 32];
    let n = unsafe { sys1(SYS_DISPLAY_INFO, info.as_mut_ptr() as u64) };
    SLOTS.info_ret.store(n, Ordering::Relaxed);
    // **ADR-479**：`DisplayInfoV1` 的**真实**布局（`submit.rs:365-367`）：
    //   magic u32 | version u16 | format u16 | **w u16 | h u16** | stride u16 | flags u16 | ...
    //
    // 第一版我按 `magic(u32) / width(u32) / height(u32)` 读（偏移 4/8），
    // 实测读出 `65537x52430080` —— **那是把 version+format 当成了宽、w+h 当成了高**。
    // **字段宽度不是猜的，必须去读写入方的代码。**
    if n >= 12 {
        let w = u16::from_le_bytes([info[8], info[9]]) as u64;
        let h = u16::from_le_bytes([info[10], info[11]]) as u64;
        SLOTS.screen_w.store(w, Ordering::Relaxed);
        SLOTS.screen_h.store(h, Ordering::Relaxed);
    }

    // ---- 2) 创建表面（64x64，XRGB8888 = 0）
    // **ADR-479**：format 白名单是 `0x01`(Xrgb8888) / `0x02`(Argb8888)（`surface.rs:59-65`）。
    // 第一版我传了 `0`，实测拿到 `-1`（`E_INVALID`）—— **拒得对**，是我传错了。
    let surf = unsafe { sys4(SYS_SURFACE_CREATE, 64, 64, 0x01, 0) };
    SLOTS.surface.store(surf, Ordering::Relaxed);

    // ---- 3) **先试一次未 ACQUIRE 的 PRESENT** —— 应得 E_DENIED
    let r = DirtyRect { w: 64, h: 64, x: 0, y: 0 };
    let early = unsafe { sys4(SYS_DISPLAY_PRESENT, surf, &r as *const DirtyRect as u64, 1, 0) };
    SLOTS.present_early.store(early, Ordering::Relaxed);

    // ---- 4) ACQUIRE
    let acq = unsafe { sys0(SYS_DISPLAY_ACQUIRE) };
    SLOTS.acquire.store(acq, Ordering::Relaxed);

    // ---- 5) ACQUIRE 后再 PRESENT —— 应成功
    let ok = unsafe { sys4(SYS_DISPLAY_PRESENT, surf, &r as *const DirtyRect as u64, 1, 0) };
    SLOTS.present.store(ok, Ordering::Relaxed);

    // ---- 6) RELEASE
    let rel = unsafe { sys0(SYS_DISPLAY_RELEASE) };
    SLOTS.release.store(rel, Ordering::Relaxed);

    // ---- 7) 完成标志
    SLOTS.done.store(1, Ordering::Relaxed);

    // ---- 8) 退出
    unsafe { sys1(SYS_EXIT, 0) };
    loop {
        core::hint::spin_loop();
    }
}

/// 缺失 panic handler（`no_std` 必需）。
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    // **不挂死**：写一个“没跑到尾”的标志再退出。
    SLOTS.done.store(0xDEAD, Ordering::Relaxed);
    unsafe { sys1(SYS_EXIT, 1) };
    loop {
        core::hint::spin_loop();
    }
}
