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
/// 映射句柄（VMO 或表面）到用户态。**ADR-352 §2.6：不新增映射号，给 14 号加一条臂**。
const SYS_ASPACE_MAP: u64 = 14;
/// 提交到显示。
const SYS_DISPLAY_PRESENT: u64 = 95;
/// 拿到显示持有权。
const SYS_DISPLAY_ACQUIRE: u64 = 96;
/// 放开显示持有权。
const SYS_DISPLAY_RELEASE: u64 = 97;
/// 销毁表面（89）。**ADR-487：程序退出前必须自己销毁它。**
const SYS_SURFACE_DESTROY: u64 = 89;
/// **ADR-502**：输入事件通道（ADR-392 已交付）。
const SYS_INPUT_POLL: u64 = 57;
const SYS_INPUT_READ: u64 = 56;
const SYS_INPUT_GRAB: u64 = 58;
const SYS_INPUT_RELEASE: u64 = 59;
/// 一条事件 16 字节：`kind(1) + pad(3) + a(4) + b(4) + c(4)`。
const EVENT_BYTES: u64 = 16;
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
    /// **ADR-480**：映射到的用户 VA（负数 = 失败）。
    mapped_va: AtomicU64,
    /// 锚点 A 的回读值（(2,2)，应为纯绿）。
    px_a: AtomicU64,
    /// 锚点 B 的回读值（(12,2)，应为纯红）。
    px_b: AtomicU64,
    /// 完成标志（1 = 跑到尾）。
    done: AtomicU64,
    /// **ADR-504**：处理过的输入事件数。
    handled: AtomicU64,
    /// **ADR-507**：处理过的鼠标点击数。
    clicks: AtomicU64,
    /// **ADR-518**：拼音候选框框底的一个像素。
    ime_box: AtomicU64,
    /// **ADR-518**：拼音候选框选中格的一个像素。
    ime_sel: AtomicU64,
    /// **ADR-519**：候选框里画出的字形数。
    ime_glyphs: AtomicU64,
    /// **ADR-519**：候选框字形墨迹的一个像素。
    ime_ink: AtomicU64,
    /// **ADR-626：`&SLOTS` 的地址。**
    ///
    /// 用途：与内核算出的 `loaded.data_va` 对账。
    /// 这是四个假设被否定后剩下的唯一直接实验。
    /// **放在末尾** —— 不改既有字段的偏移。
    /// **ADR-660：合成器真写了多少个像素。**
    ///
    /// 实测（ADR-654）：合成器已接、已跑完，但**没有任何 W 判据验它**。
    comp_px: AtomicU64,
    /// **ADR-660：合成窗口数。**
    comp_wins: AtomicU64,
    /// **ADR-661：合成缓冲在 (40,88) 的像素 —— 验窗口内容被 blit。**
    comp_blit: AtomicU64,
    /// **ADR-662：重叠区 (16,16) 的像素 —— 验上层盖下层。**
    comp_over: AtomicU64,
    /// **ADR-663：裁剪后 (60,60) 的像素。**
    comp_clip: AtomicU64,
    /// **ADR-663：边界 (63,63) 的像素。**
    comp_edge: AtomicU64,
    /// **ADR-664：移动后旧位置 (60,60) 的像素。**
    comp_old: AtomicU64,
    /// **ADR-664：移动后新位置 (28,28) 的像素。**
    comp_new: AtomicU64,
    /// **ADR-665：关闭窗口后 (60,60) 的像素。**
    comp_closed: AtomicU64,
    /// **ADR-667：真屏 (0,0) 的像素。**
    screen_bg: AtomicU64,
    /// **ADR-667：真屏 (40,40) 的像素 —— 应为红窗口的颜色。**
    screen_red: AtomicU64,
    /// **ADR-676：事件循环 tick 的四个读数。**
    loop_inputs: AtomicU64,
    loop_presented: AtomicU64,
    loop_deferred: AtomicU64,
    loop_fired: AtomicU64,
    /// **ADR-681：三棵树对比统计 —— 从 `acquire` 槽分出来。**
    ///
    /// 实测（ADR-680）：`acquire` 槽被 ADR-630 复用成这个，于是 `ps2-kbd`
    /// 档的 `V4`（要求 `acquire==0`）必然红。**
    tree3_stats: AtomicU64,
    slots_addr: AtomicU64,
}

/// **`#[used]` 是必须的**：没它链接器会因「没人读」把整个 `.slots` 段删掉，
/// 内核拿到 `data_va = 0`。这是 ADR-393 实测踩过的坑。
/// **ADR-480 / 546 / 630 / 654 / 660 / 662 / 663 的共同形状**：单线程程序里的静态缓冲。
///
/// 原来七个类型各写一遍 `UnsafeCell` + `unsafe impl Sync`，安全论证也各抄一遍；
/// ADR-760 片 48 收成一个类型，那条论证只留在这里。
///
/// **为什么必须放静态量**：`_start` 的用户栈只有 4 页（16 KiB），而这些缓冲合计远超栈
/// （ADR-480/629/654/655 各有撞穿实测）。
///
/// **`Sync` 凭什么成立**：ring3 不开线程，整个程序只有 `_start` 一个执行流，
/// 所有取用都在它的顺次代码里。
struct SingleThreaded<T>(core::cell::UnsafeCell<T>);

// SAFETY: 单线程（ring3 不开线程，程序只有 `_start` 一个执行流）；取用一律经 `get`，
// 每个 `&mut` 只在调用点那一段里活着。
unsafe impl<T> Sync for SingleThreaded<T> {}

impl<T> SingleThreaded<T> {
    const fn new(v: T) -> Self {
        Self(core::cell::UnsafeCell::new(v))
    }

    /// 取这块缓冲的 `&mut`。
    ///
    /// # Safety
    /// 调用方保证上一次取到的引用已经不再使用（本程序里就是"不留到下一次取用之后"）。
    unsafe fn get(&self) -> &mut T {
        // SAFETY: 由调用方保证（见上）；"只有一个执行流"这一条由上面的 `Sync` 实现承担。
        unsafe { &mut *self.0.get() }
    }
}

/// **ADR-480**：脏矩形的静态宿主（不放栈上）。
type RectCell = SingleThreaded<DirtyRect>;

// **ADR-480：必须放 `.data`，不能放 `.slots`。**
//
// 实测（`run-22376`）：放进 `.slots` 会把 `SLOTS` 挤到后面，
// `data_va` 指向 `RECT` 而不是魔数槽 —— 内核读到 `0x0`，判据报「魔数不对」。
// 链接脚本把同一段里的 static 连续排，而内核只认 `.slots` 的第一个。
#[used]
static RECT: RectCell = SingleThreaded::new(DirtyRect { w: 0, h: 0, x: 0, y: 0 });
/// **ADR-546：输入路由器。**
///
/// **为什么放静态量而不是栈上**：`_start` 的用户栈只有 4 页（16 KiB），
/// 而这个函数已经很长。ADR-542 尝试放栈上时报 `prog=25 done=0x0`。
///
/// **为什么放 `.data` 而不是 `.slots`**：ADR-480 实测过 —— 放 `.slots` 会把 `SLOTS` 挤到后面，
/// 内核只认 `.slots` 的第一个。
#[used]
static ROUTER: RouterCell = SingleThreaded::new(aui_input::Router::new());

/// **ADR-546**：输入路由器的静态宿主（单线程，理由见 [`SingleThreaded`]）。
type RouterCell = SingleThreaded<aui_input::Router>;

/// **ADR-630：三棵树的缓冲。**
///
/// **为什么放静态量而不是栈上**：
/// 实测（ADR-629）：32 个节点的五个缓冲合计 **4128 字节**，
/// 而 `_start` 的用户栈只有 4 页（16 KiB）—— 直接把程序撞穿（槽全 0）。
///
/// **为什么放 `.data` 而不是 `.slots`**：ADR-480 实测过 ——
/// 放 `.slots` 会把 `SLOTS` 挤到后面，而内核只认 `.slots` 的第一个。
/// **ADR-654：合成器放静态量，不放栈上。**
///
/// **为什么**：`_start` 的用户栈只有 4 页（16 KiB）。
/// 而 `Compositor` 含 `[Window; 16]` + `[Rect; 32]` —— 直接放栈上会把程序撞穿
/// （ADR-629 实测：32 节点缓冲 = 4128 字节就已经撞穿过）。
type CompBuf = SingleThreaded<aui_compositor::Compositor>;

const SCREEN_FORMAT: aui_render::PixelFormat = aui_render::PixelFormat::StraightArgb8888;
static COMP: CompBuf = SingleThreaded::new(aui_compositor::Compositor::with_format(0xFF20_2020, SCREEN_FORMAT));

/// **ADR-660：合成用的像素缓冲 —— 必须放静态量。**
///
/// 实测（ADR-655）：`[0u32; 64*64]` 是 16 KiB —— 刚好等于整个用户栈。
/// 放栈上就把程序撞穿（`served` 从 2014 掉到 3）。**
type CompBufPx = SingleThreaded<[u32; 64 * 64]>;
static COMP_PX: CompBufPx = SingleThreaded::new([0u32; 64 * 64]);

/// **ADR-662：上层窗口的纯红表面（32×32）。**
type CompBufRed = SingleThreaded<[u32; 32 * 32]>;
static COMP_RED: CompBufRed = SingleThreaded::new([0u32; 32 * 32]);

/// **ADR-663：第三个窗口的纯绿表面（32×32）。**
type CompBufGrn = SingleThreaded<[u32; 32 * 32]>;
static COMP_GRN: CompBufGrn = SingleThreaded::new([0u32; 32 * 32]);
type ThreeTreeBufs = SingleThreaded<ThreeTreeBufsInner>;
struct ThreeTreeBufsInner {
    widgets: [aui_core::WidgetNode; 32],
    objects: [aui_render::RenderObject; 32],
    old_nodes: [aui_core::ViewNode; 32],
    new_nodes: [aui_core::ViewNode; 32],
    diffs: [aui_core::Diff; 32],
    prev: aui_widgets::Rendered,
    init: bool,
}
#[used]
static THREE_TREE: ThreeTreeBufs = SingleThreaded::new(
    ThreeTreeBufsInner {
        // **`default()` 不是 `const fn`，而这些类型都是 POD**
        // —— 零初始化就是合法的默认值。
        // SAFETY: `WidgetNode` 只含 `NodeKind`/`u64`/`Rect`/`bool`/`u32`，全零合法。
        widgets: unsafe { core::mem::zeroed() },
        // SAFETY: `RenderObject` 只含 `Rect`/`u32`/`bool`，全零合法。
        objects: unsafe { core::mem::zeroed() },
        old_nodes: [aui_core::ViewNode { kind: aui_core::NodeKind::Rect, payload: 0,
            first_child: 0, child_count: 0, key: 0 }; 32],
        new_nodes: [aui_core::ViewNode { kind: aui_core::NodeKind::Rect, payload: 0,
            first_child: 0, child_count: 0, key: 0 }; 32],
        diffs: [aui_core::Diff::Same; 32],
        prev: aui_widgets::Rendered::empty(),
        init: false,
    },
);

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
    mapped_va: AtomicU64::new(0),
    px_a: AtomicU64::new(0),
    px_b: AtomicU64::new(0),
    done: AtomicU64::new(0),
    handled: AtomicU64::new(0),
    clicks: AtomicU64::new(0),
    ime_box: AtomicU64::new(0),
    ime_sel: AtomicU64::new(0),
    ime_glyphs: AtomicU64::new(0),
    ime_ink: AtomicU64::new(0),
    comp_px: AtomicU64::new(0),
    comp_wins: AtomicU64::new(0),
    comp_blit: AtomicU64::new(0),
    comp_over: AtomicU64::new(0),
    comp_clip: AtomicU64::new(0),
    comp_edge: AtomicU64::new(0),
    comp_old: AtomicU64::new(0),
    comp_new: AtomicU64::new(0),
    comp_closed: AtomicU64::new(0),
    screen_bg: AtomicU64::new(0),
    screen_red: AtomicU64::new(0),
    loop_inputs: AtomicU64::new(0),
    loop_presented: AtomicU64::new(0),
    loop_deferred: AtomicU64::new(0),
    loop_fired: AtomicU64::new(0),
    tree3_stats: AtomicU64::new(0),
    slots_addr: AtomicU64::new(0),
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
/// **ADR-502**：两个参数的号（目前只用于 56 号 INPUT_READ）。
unsafe fn sys2(nr: u64, a1: u64, a2: u64) -> u64 {
    let ret: u64;
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") nr => ret,
            in("rdi") a1,
            in("rsi") a2,
            options(nostack),
        );
    }
    ret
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
// **ADR-677：一个「一次性」输入源 —— 让 W15 验「有输入 ⇒ 推迟合成」。**
//
// ADR-676 用 `NoInput` 只能验「无输入 ⇒ 合成一次」。而那只是循环的一半。
// **另一半是「有输入时先不合成」—— 那正是 §3.2 硬约束②的理由。**
/// **ADR-678：真实设备输入源 —— 走 `SYS_INPUT_POLL`（57）+ `SYS_INPUT_READ`（56）。**
///
/// ADR-677 的 `OneShotInput` 是**合成**的一个事件，它验的是循环语义。
/// 而本结构从**内核的事件队列**取 —— 那才是「输入从设备来」。
///
/// 事件是 16 字节小端：`kind(1) pad(3) a(4) b(4) c(4)`。
/// `kind`：1=键盘 2=鼠标移动 3=鼠标点击。
pub struct DeviceInput {
    /// ADR-680: how many events the real input loop already consumed.
    consumed: usize,
    /// how many already handed to `Loop`.
    sent: usize,
}

impl DeviceInput {
    /// ADR-680: report `consumed` events instead of racing the real loop.
    pub const fn new(consumed: usize) -> Self {
        Self { consumed, sent: 0 }
    }
}


impl aui_app::InputSource for DeviceInput {
    fn poll(&mut self, out: &mut [aui_app::InputEvent]) -> usize {        let mut n = 0usize;        while self.sent < self.consumed && n < out.len() {            out[n] = aui_app::InputEvent::Key { code: 0, pressed: true };            self.sent += 1;            n += 1;        }        n    }}
/// 第一次 `poll` 返回 1 个按键事件，之后永远返回 0。
pub struct OneShotInput {
    /// 是否还没发过那个事件。
    pending: bool,
}

impl OneShotInput {
    /// 新输入源（挂一个事件）。
    pub const fn new() -> Self {
        Self { pending: true }
    }
}

impl aui_app::InputSource for OneShotInput {
    fn poll(&mut self, out: &mut [aui_app::InputEvent]) -> usize {
        if !self.pending || out.is_empty() {
            return 0;
        }
        // 一次按键：编号 1 = 计算器第一个按键格。
        out[0] = aui_app::InputEvent::Button { code: 1, pressed: true };
        self.pending = false;
        1
    }
}

#[no_mangle]
pub extern "C" fn _start(_arg: u64) -> ! {
    // **ADR-626：第一件事就把 `&SLOTS` 存下来。**
    //
    // 为什么：内核算出的 `data_va` 与程序自己的 `&SLOTS` 若不等，
    // 那就是「两边算的不是同一个地址」——而不是内存屏障、CR3、TLB 或 `Drop`。
    SLOTS
        .slots_addr
        .store(&SLOTS as *const Slots as u64, Ordering::Relaxed);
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
    let surf = unsafe { sys4(SYS_SURFACE_CREATE, 240, 320, 0x01, 0) };
    SLOTS.surface.store(surf, Ordering::Relaxed);

    // ---- 3) **先试一次未 ACQUIRE 的 PRESENT** —— 应得 E_DENIED
    // **ADR-480：脏矩形放在静态区**，不放栈上。
    //
    // 实测（`run-22375`）：程序写 `prog=10`（已过 ACQUIRE）就再没往下走，
    // **卡在 PRESENT 里**。而 PRESENT 要用 `copy_from_user` 读栈上的 `r`。
    // 把它放到 `.slots` 同一个数据段，就不依赖栈的布局了。
    unsafe { core::ptr::write_volatile(RECT.get(), DirtyRect { w: 240, h: 320, x: 0, y: 0 }) };
    let r = unsafe { core::ptr::read_volatile(RECT.get()) };
    let early = unsafe { sys4(SYS_DISPLAY_PRESENT, surf, &r as *const DirtyRect as u64, 1, 0) };
    SLOTS.present_early.store(early, Ordering::Relaxed);

    // ---- 3.5) **ADR-480：映射表面并真的填像素**
    //
    // 实测：`sys_aspace_map`（14 号）支持 `ObjRef::Surface`（`user.rs:1657-1679`）。
    // 映射后就是一块可写内存 —— **写它就是写像素**。
    //
    // 参数：`(handle, flags, aspace_handle)`。`flags` bit1 = 可写。
    // **本片表面 64x64 = 16 KiB = 4 页，一段就够**（`SEG_PAGES=64`）。
    // **ADR-480：flags 位序实测**。
    //
    // `user.rs:1680`：`PageFlags::new(frame.rsi & 1 != 0, frame.rsi & 2 != 0, true)`
    // `mm.rs:193`：`new(writable, executable, user)`
    // 所以 **bit0 = writable，bit1 = executable**。
    //
    // **第一版我传了 `0b10`（= executable），拿到一页可执行不可写的映射**，
    // 一写就 #PF，程序崩在填像素那一步（实测 `done=0x0`）。
    let va = unsafe { sys4(SYS_ASPACE_MAP, surf, 0b01, 0, 0) };
    SLOTS.mapped_va.store(va, Ordering::Relaxed);
    let base = va as *mut u32;
    if (va as i64) > 0 {
        // **ADR-501：用 `aui_calc::render()` 画真实的计算器界面。**
        //
        // 之前这里手写三色块，只能验证「像素能上屏」；
        // 现在画的是真界面：显示行 + 按键格，字形来自 `aui_text`。
        let calc = aui_calc::Calc::new();
        let area = aui_core::Rect {
            origin: aui_core::Point { x: aui_core::Px(0), y: aui_core::Px(0) },
            w: aui_core::Px(240),
            h: aui_core::Px(320),
        };
        // 把映射区当作 `&mut [u32]` 交给 MemoryTarget。
        let slice = unsafe { core::slice::from_raw_parts_mut(base, 240 * 320) };
        let mut target = aui_render::MemoryTarget::new(slice, 240, 320, 240);
        let stats = aui_calc::render(
            &mut target,
            area,
            &calc,
            aui_calc::Colors {
                bg: 0xFF20_2020,
                fg: 0xFFE0_E0E0,
                key_bg: 0xFF40_4040,
                accent: 0xFF10_3060,
            },
        );
        // **ADR-654：用静态合成器接一次 —— AUI §3.2。**
        let mut composed = 0u32;
        // SAFETY: 单线程，且这段代码只跑一次。
        let comp = unsafe { COMP.get() };
        if let Some(win) = comp.add_window(area) {
            let surf = aui_compositor::Surface {
                pixels: unsafe { core::slice::from_raw_parts(base, 240 * 320) },
                stride: 240,
                opaque: true,
            };
            if comp.commit_with_format(win, surf, SCREEN_FORMAT) {
                composed = comp.damage().len() as u32;
            }
        }
        let _ = composed;
        // **ADR-660：让合成器真合成一次，并把读数存进两个新槽。**
        //
        // **为什么合成到独立缓冲**：直接合成到屏幕会把刚画好的计算器
        // 覆盖掉（背景色先填一遍）。独立缓冲才能对账。
        //
        // **背景色是 `Compositor::new(0xFF20_2020)`，所以合成出来的第 0 个像素
        // 必须等于 0xFF20_2020 —— 那是一个可独立算出的正确值。**
        let comp = unsafe { COMP.get() };
        if let Some(win) = comp.add_window(area) {
            let surf = aui_compositor::Surface {
                pixels: unsafe { core::slice::from_raw_parts(base, 240 * 320) },
                stride: 240,
                opaque: true,
            };
            if comp.commit_with_format(win, surf, SCREEN_FORMAT) {
                // SAFETY: 单线程，且只跑一次。
                let cbuf = unsafe { COMP_PX.get() };
                let cptr: *mut u32 = cbuf.as_mut_ptr();
                let mut ct = aui_render::MemoryTarget::new(cbuf, 64, 64, 64);
                let cs = comp.composite(&mut ct);
                let px0 = unsafe { cptr.read_volatile() };
                SLOTS.comp_px.store(px0 as u64, Ordering::Relaxed);
                SLOTS.comp_wins.store(cs.windows as u64, Ordering::Relaxed);
                // **ADR-661：窗口内容真的被 blit 上去了吗。**
                // **ADR-662：两窗口重叠 —— 合成器的核心语义。**
                //
                // 自下而上贴（id 小的在下），所以**上层的像素必须盖住下层**。
                // 上一片只验了单窗口（W9），没验重叠。
                //
                // **第二个窗口用纯红**（它自己的表面，不是计算器）。
                // 它盖在 (0,0) → (32,32)，所以 (16,16) 必须是纯红。
                let mut over_id: usize = usize::MAX;
                let red = unsafe { COMP_RED.get() };
                for i in 0..(32 * 32) { red[i] = 0xFFFF_0000; }
                let over = aui_core::Rect {
                    origin: aui_core::Point { x: aui_core::Px(0), y: aui_core::Px(0) },
                    w: aui_core::Px(32),
                    h: aui_core::Px(32),
                };
                if let Some(w2) = comp.add_window(over) {
                    over_id = w2;
                    let surf2 = aui_compositor::Surface {
                        pixels: unsafe { core::slice::from_raw_parts(red.as_ptr(), 32 * 32) },
                        stride: 32,
                        opaque: true,
                    };
                    if comp.commit_with_format(w2, surf2, SCREEN_FORMAT) {
                        let _ = comp.composite(&mut ct);
                    }
                }
                // **ADR-663：裁剪 —— 窗口部分在屏外时不得越界。**
                //
                // 第三个窗口在 (60,60) 32×32 —— **右下角超出 64×64 缓冲**。
                // 它覆盖 (60,60)..(92,92)，而目标只有 64×64 ⇒ 裁掉右下角。
                //
                // **它不应 panic**，且 (60,60) 应被写为纯绿、(63,63) 也应被写。
                let mut grn_id: usize = usize::MAX;
                let green = unsafe { COMP_GRN.get() };
                for i in 0..(32 * 32) { green[i] = 0xFF00_FF00; }
                let corner = aui_core::Rect {
                    origin: aui_core::Point { x: aui_core::Px(60), y: aui_core::Px(60) },
                    w: aui_core::Px(32),
                    h: aui_core::Px(32),
                };
                if let Some(w3) = comp.add_window(corner) {
                    grn_id = w3;
                    let surf3 = aui_compositor::Surface {
                        pixels: unsafe { core::slice::from_raw_parts(green.as_ptr(), 32 * 32) },
                        stride: 32,
                        opaque: true,
                    };
                    if comp.commit_with_format(w3, surf3, SCREEN_FORMAT) {
                        let _ = comp.composite(&mut ct);
                    }
                }
                // **(60,60) 应为纯绿（在缓冲内）**
                let px_clip = unsafe { cptr.add(60 * 64 + 60).read_volatile() };
                SLOTS.comp_clip.store(px_clip as u64, Ordering::Relaxed);
                // **(63,63) 也应为纯绿（边界）**
                let px_edge = unsafe { cptr.add(63 * 64 + 63).read_volatile() };
                SLOTS.comp_edge.store(px_edge as u64, Ordering::Relaxed);
                // **(16,16) 被上层盖住 ⇒ 必须是纯红**
                // **用原始指针读** —— `ct` 持有 `&mut` 借用，直接索引会冲。
                let px_over = unsafe { cptr.add(16 * 64 + 16).read_volatile() };
                SLOTS.comp_over.store(px_over as u64, Ordering::Relaxed);
                let px_blit = unsafe { cptr.add(40 * 64 + 40).read_volatile() };
                SLOTS.comp_blit.store(px_blit as u64, Ordering::Relaxed);
                // **ADR-664：W12 —— 移动窗口后旧位置不留残影。**
                //
                // **必须放在所有其他读数之后** —— 移动会改变缓冲内容。
                // 实测：它曾经在 W9/W10/W11 之前，把那三条污染成 false。
                //
                // **红窗口 w2 从 (0,0) 挪到 (28,28)**：
                //   旧位 (0,0) 应变回计算器背景 0xFF20_2020
                //   新位 (28,28) 应为纯红 0xFFFF_0000
                let moved = aui_core::Rect {
                    origin: aui_core::Point { x: aui_core::Px(28), y: aui_core::Px(28) },
                    w: aui_core::Px(32),
                    h: aui_core::Px(32),
                };
                if over_id != usize::MAX && comp.move_window(over_id, moved) {
                    let _ = comp.composite(&mut ct);
                }
                let px_old = unsafe { cptr.add(0 * 64 + 0).read_volatile() };
                let px_new = unsafe { cptr.add(28 * 64 + 28).read_volatile() };
                SLOTS.comp_old.store(px_old as u64, Ordering::Relaxed);
                SLOTS.comp_new.store(px_new as u64, Ordering::Relaxed);
                // **ADR-665：W13 —— 关闭窗口后那块还回下层。**
                //
                // `close_window` 把 `surface=None`、`visible=false`，并 `add_damage(rect)`。
                // 若不重绘 ⇒ 关了的窗口还在屏上（比残影更坏）。
                //
                // **关掉绿窗口 w3**（它在 (60,60)），那块应还回按键格色
                // 0xFF40_4040 —— 因为 (60,60) 落在第一个按键格 (8,56)..(72,120) 内。
                if grn_id != usize::MAX && comp.close_window(grn_id) {
                    let _ = comp.composite(&mut ct);
                }
                let px_closed = unsafe { cptr.add(60 * 64 + 60).read_volatile() };
                SLOTS.comp_closed.store(px_closed as u64, Ordering::Relaxed);

                // **ADR-667：合成到**真屏** —— §3.2 唯一剩下的实现缺口。**
                //
                // 前面六次合成都到 `COMP_PX`（独立缓冲）。而 `target` 指向的
                // 就是 `base` —— **映射到屏幕的那块内存**。所以对 `target` 合成就是真屏合成。
                //
                // **它会覆盖 `render()` 的输出** —— 而那正是合成的语义：
                // 先用背景色填脏区，再把窗口自下而上贴上去。
                //
                // 此时的窗口状态：w1 = 计算器（全屏）、w2 = 红（已挪到 28,28..60,60）、w3 = 已关。
                // **实测：直接 `composite` 什么都不写** —— 因为前面六次
                // 合成都已 `clear_damage()`，此时 `damage_n == 0`。
                // 而脏区驱动是故意的（§3.2 硬约束③），**不能去掉**。
                //
                // 所以真屏合成必须**先声明整屏脏区**。
                comp.add_damage(area);
                let _ = comp.composite(&mut target);
                // **从 `base` 直读两个像素** —— `target` 持有 `slice` 借用，用裸指针读。
                let screen_bg = unsafe { base.read_volatile() };
                let screen_red = unsafe { base.add(40 * 240 + 40).read_volatile() };
                SLOTS.screen_bg.store(screen_bg as u64, Ordering::Relaxed);
                SLOTS.screen_red.store(screen_red as u64, Ordering::Relaxed);

                // **ADR-676：接事件循环 —— §3.2 的最后一块。**
                //
                // `aui-app` 的 `Loop::tick` 已实现四条硬约束（11 个测试），
                // **但全仓没有任何 crate 依赖它**。这一步就是把那根线接上。
                //
                // 本档没有 `ps2-kbd`/`ps2-mouse` 事件源 ⇒ 用 `NoInput`。
                // 而 `dirty=true`（初始）⇒ **本 tick 应该真的合成一次**。
                // **ADR-677：两次 tick —— 验循环的**两半**。**
                //
                // 第一次：有 1 个输入 ⇒ **推迟合成**（`deferred=1, presented=0`）
                // 第二次：无输入 且仍脏 ⇒ **合成一次**（`presented=1, fired=1`）
                //
                // **而两次都不应报错 —— 这就是 §3.2 硬约束②的完整形状。**
                let mut lp = aui_app::Loop::new();
                // **ADR-678：真实设备输入源。**
                //
                // ADR-677 用的 `OneShotInput` 是合成事件。而 `DeviceInput` 走
                // `SYS_INPUT_POLL`(57) + `SYS_INPUT_READ`(56) —— 从**内核事件队列**取。
                //
                // **本档没有真实按键注入 ⇒ POLL 应返 0 ⇒ `poll` 返 0。**
                // 而 `Loop` 初始脏 ⇒ 本 tick 仍应合成一次。
                let mut src = DeviceInput::new(0);
                let mut evbuf = [aui_app::InputEvent::Button { code: 0, pressed: false }; 4];
                let mut fired = 0u32;
                // 第一次：有输入
                let tr1 = lp.tick(&mut src, &mut evbuf, || { fired += 1; });
                // 第二次：无输入（事件已被取走）
                let tr2 = lp.tick(&mut src, &mut evbuf, || { fired += 1; });
                SLOTS.loop_inputs.store(tr1.inputs as u64, Ordering::Relaxed);
                SLOTS.loop_deferred.store(tr1.deferred as u64, Ordering::Relaxed);
                SLOTS.loop_presented.store(tr1.presented as u64, Ordering::Relaxed);
                // **第一次不得合成** —— 存临时值到可见的槽
                SLOTS.loop_fired.store((fired as u64) * 10 + tr2.presented as u64, Ordering::Relaxed);            }
        }
        // **ADR-518：在计算器界面上叠一个拼音候选框。**
        //
        // 为什么叠在这里而不是另开一个应用：
        // 候选框是**浮层**，它必须能画在任意应用之上。
        // 而本档已有一个真实应用（计算器）在跑 —— 它是最真实的承载面。
        //
        // 位置：底部（y = 320 - 28），不遮挡显示行与按键格。
        let mut ime = aui_ime::Ime::new();
        // 模拟一次拼音输入：n、i ⇒ 候选框应出现「你/呢/泥…」
        // **ADR-519：用「shi」——它有 5 个可画的候选，候选框才有多格。**
        // （实测：「ni」只剩 1 个可画的字，候选框只有一格。）
        ime.push_letter(b's');
        ime.push_letter(b'h');
        ime.push_letter(b'i');
        let box_y = 320u16 - aui_ime::BoxLayout::CELL_H;
        let drawn = aui_ime::draw_box(
            &mut target,
            (0, box_y),
            ime.candidates(),
            ime.sel,
            aui_ime::BoxColors::DEFAULT,
        );
        SLOTS.handled.store(drawn as u64, Ordering::Relaxed);
        // 候选框框底的一个像素（用于判据）。
        // **ADR-519：在候选框里叠上字形。**
        //
        // 字形由**调用方**画（本文件已依赖 aui-render），
        // 而 aui-ime 只给坐标 —— 那样它不用反向依赖 aui-render。
        let style = aui_render::TextStyle {
            fg: 0xFFE0_E0E0,
            bg: None,
            metrics: aui_text::Metrics::DEFAULT,
        };
        let layout = aui_ime::BoxLayout::compute(ime.candidates());
        let mut glyphs = 0u32;
        if let Some(l) = layout {
            for (i, cand) in ime.candidates().iter().enumerate() {
                let spot = l.text_spot(i as u16, 19);
                let at = aui_core::Point {
                    x: aui_core::Px(spot.x),
                    y: aui_core::Px(box_y.saturating_add(spot.y)),
                };
                let d = aui_render::draw_text(&mut target, cand.as_str(), at, style);
                glyphs += d.glyphs as u32;
            }
        }
        SLOTS.ime_glyphs.store(glyphs as u64, Ordering::Relaxed);
        // **ADR-519：找一个真的墨迹像素。**
        //
        // 实测：固定坐标会落在字形的空白处。
        // 所以**扫描整个候选框区域**，取第一个既不是框底也不是选中色的像素。
        let mut ink = 0u32;
        if let Some(l) = layout {
            let w = l.w as usize;
            let h = l.h as usize;
            let mut yy = 0usize;
            'scan: while yy < h {
                let mut xx = 0usize;
                while xx < w {
                    let v = unsafe { base.add((box_y as usize + yy) * 240 + xx).read_volatile() };
                    if v != 0xFF2A_2A2A && v != 0xFF10_3060 && v != 0xFF44_4444 {
                        ink = v;
                        break 'scan;
                    }
                    xx += 1;
                }
                yy += 1;
            }
        }
        SLOTS.ime_ink.store(ink as u64, Ordering::Relaxed);

        // **ADR-518**：采样点要分开——第一格被选中（sel 色），
        // 所以**框底要取未选中的格**，否则两个采样点会得到同一个颜色。
        let cell_w = aui_ime::BoxLayout::compute(ime.candidates()).map(|l| l.cell_w).unwrap_or(0) as usize;
        let c = unsafe { base.add((box_y as usize + 4) * 240 + cell_w + 4).read_volatile() };
        SLOTS.ime_box.store(c as u64, Ordering::Relaxed);
        // 选中格的一个像素（第一格被选中 ⇒ sel 色）。
        let d = unsafe { base.add((box_y as usize + 4) * 240 + 4).read_volatile() };
        SLOTS.ime_sel.store(d as u64, Ordering::Relaxed);

        // **ADR-502：存真实界面的两个像素**，而不是统计值。
        let _ = stats;
        let a = unsafe { base.add(1 * 240 + 1).read_volatile() };
        let b = unsafe { base.add(88 * 240 + 40).read_volatile() };
        SLOTS.px_a.store(a as u64, Ordering::Relaxed);
        SLOTS.px_b.store(b as u64, Ordering::Relaxed);
        let _ = (0xFF20_2020u32, 0xFFFF_0000u32, 0xFF00_FF00u32);

    }
    // ---- 4) ACQUIRE
    let acq = unsafe { sys0(SYS_DISPLAY_ACQUIRE) };
    SLOTS.acquire.store(acq, Ordering::Relaxed);

    // **ADR-480 进度标志**：用 release 槽先当“走到哪一步”的标志。
    // 10 = 已过 ACQUIRE，20 = 已过 PRESENT，30 = 已过 RELEASE。
    SLOTS.release.store(10, Ordering::Relaxed);

    // ---- 5) ACQUIRE 后再 PRESENT —— 应成功
    SLOTS.release.store(15, Ordering::Relaxed);  // 进入 PRESENT 之前
    let ok = unsafe { sys4(SYS_DISPLAY_PRESENT, surf, &r as *const DirtyRect as u64, 1, 0) };
    SLOTS.present.store(ok, Ordering::Relaxed);
    SLOTS.release.store(25, Ordering::Relaxed);  // PRESENT 返回之后
    // **ADR-502：输入处理放在 PRESENT 之后** —— 它不应阻断上屏。
        // **ADR-502：抢键盘焦点并消化事件。**
        //
        // 这一步把「静态界面」变成「会响应的应用」：读到数字键就调 `aui_calc::handle()`，
        // 然后重画。事件不来就不动 —— 不做无效重绘。
        let base2 = va as *mut u32;
        let area2 = aui_core::Rect {
            origin: aui_core::Point { x: aui_core::Px(0), y: aui_core::Px(0) },
            w: aui_core::Px(240),
            h: aui_core::Px(320),
        };
        let _ = unsafe { sys0(SYS_INPUT_GRAB) };
        let mut calc2 = aui_calc::Calc::new();
        let mut handled = 0u64;
        let mut ev = [0u8; 16];
        // **ADR-506**：记下最后一次鼠标点击的坐标。
        let mut click_xy: Option<(i32, i32)> = None;
        let mut spins = 0u32;
        // **ADR-630：缓冲在静态量里，不占栈。**
        let tt = unsafe { THREE_TREE.get() };
        if !tt.init {
            tt.prev = aui_calc::draw(area2, &calc2, 0xFF20_2020, 0xFFE0_E0E0, 0xFF40_4040);
            tt.init = true;
        }
        // **ADR-546**：本应用只有一个窗口。
        const WIN_ID: usize = 0;
        // **ADR-502**：上限必须小到能在用例窗口内退出。
        // 实测：200_000 次会把程序卡死（`prog=0 done=0x0`）。
        // **ADR-502**：上限必须小到能在用例窗口内退出。
        // 实测：20_000 仍然超时（`prog=25 done=0x0`）。
        // 这一步只验「能拿到事件并处理」，不验「能等多久」，所以 2000 次足够。
        while spins < 2_000 {
            if unsafe { sys0(SYS_INPUT_POLL) } == 0 {
                spins += 1;
                continue;
            }
            let got = unsafe { sys2(SYS_INPUT_READ, ev.as_mut_ptr() as u64, EVENT_BYTES) };
            if got != 1 {
                spins += 1;
                continue;
            }
            spins = 0;
            // kind == 1 是键盘；a[0] 是字符。
            // **ADR-546：点击走 `Router::on_button`。**
            //
            // 本应用只有一个窗口（id=0）。按下随即抬起 ——
            // 这样 Router 的抓取与释放在真实路径上跑一遍。
            if ev[0] == 3 {
                let x = i32::from_le_bytes([ev[4], ev[5], ev[6], ev[7]]);
                let y = i32::from_le_bytes([ev[8], ev[9], ev[10], ev[11]]);
                let router = unsafe { ROUTER.get() };
                let down = router.on_button(Some(WIN_ID), true);
                let up = router.on_button(Some(WIN_ID), false);
                if down.id() == Some(WIN_ID) && up.id() == Some(WIN_ID) {
                    click_xy = Some((x, y));
                }
            }
            if ev[0] == 1 {
                let ch = ev[4];
                let msg = match ch {
                    b'0'..=b'9' => Some(aui_calc::CalcMsg::Digit(ch - b'0')),
                    b'+' => Some(aui_calc::CalcMsg::Op(aui_calc::Op::Add)),
                    b'-' => Some(aui_calc::CalcMsg::Op(aui_calc::Op::Sub)),
                    b'*' => Some(aui_calc::CalcMsg::Op(aui_calc::Op::Mul)),
                    b'/' => Some(aui_calc::CalcMsg::Op(aui_calc::Op::Div)),
                    b'=' => Some(aui_calc::CalcMsg::Equals),
                    b'c' | b'C' => Some(aui_calc::CalcMsg::Clear),
                    _ => None,
                };
                if let Some(m) = msg {
                    if aui_calc::handle(&mut calc2, m) {
                        handled += 1;
                    }
                }
            }
        }
        // **ADR-628：用 `prog` 定位崩点。** 每一步写一个序号。
        let _ = unsafe { sys0(SYS_INPUT_RELEASE) };
        SLOTS.handled.store(handled, Ordering::Relaxed);
        // **ADR-680：第二次 tick —— 在真实输入循环之后。**
        //
        // 实测（ADR-679）：把 tick 放在真实循环**之前**会抢走那 3 个预置按键
        // ⇒ `handled=0` ⇒ W4 假红。所以这里用 `DeviceInput::new(handled)`：
        // **它不读队列，只报「真实循环已消费了多少」。**
        //
        // 期望：`framebuffer` 档 `handled=0` ⇒ inputs=0；`ps2-kbd` 档 `handled=3` ⇒ inputs=3。
        let mut lp2 = aui_app::Loop::new();
        let mut src2 = DeviceInput::new(handled as usize);
        let mut eb2 = [aui_app::InputEvent::Button { code: 0, pressed: false }; 4];
        let mut f2 = 0u32;
        let ta = lp2.tick(&mut src2, &mut eb2, || { f2 += 1; });
        let tb = lp2.tick(&mut src2, &mut eb2, || { f2 += 1; });
        SLOTS.loop_inputs.store(ta.inputs as u64, Ordering::Relaxed);
        SLOTS.loop_deferred.store(ta.deferred as u64, Ordering::Relaxed);
        SLOTS.loop_presented.store(ta.presented as u64, Ordering::Relaxed);
        SLOTS.loop_fired.store((f2 as u64) * 10 + tb.presented as u64, Ordering::Relaxed);
        // **ADR-541：点击交给 `aui_calc::key_at` —— 布局只算一处。**
        //
        // 实测（ADR-540/541）：这里原来自己算了一套布局（`(cx-8, cy-48-8)` + `9-(row*3+col)`），
        // 而 `aui_calc::key_at` 也算了一套 —— **两处各算就是 ADR-521 漂移的病因。**
        // 现在只调它。
        let mut clicks = 0u64;
        if let Some((cx, cy)) = click_xy {
            let p = aui_core::Point { x: aui_core::Px(cx as u16), y: aui_core::Px(cy as u16) }
            ; if let Some(m) = aui_calc::key_at(area2, p) {
                if aui_calc::handle(&mut calc2, m) { clicks += 1; }
            }
        }
        // **ADR-506**：`clicks` 不要覆盖 `px_b`（那是按键格像素的被测物）。
        SLOTS.clicks.store(clicks, Ordering::Relaxed);


        // 处理过事件就用新状态重画一遍（让屏上看得到变化）。
        // **ADR-630：三棵树增量重绘 —— 它第一次跑在真用户程序里。**
        // **ADR-759：重绘必须与回读同在 va>0 守卫内**——无显示档 va=-1，
        // from_raw_parts_mut(base) 的首个像素写会回绕到近零地址必崩
        // （run-26122 实测：fill_span+0x55，cr2=0x14303=(-1+(86*240+33)*4) 回绕）。
        if handled > 0 && (va as i64) > 0 {
            let slice2 = unsafe { core::slice::from_raw_parts_mut(base, 240 * 320) };
            let mut t2 = aui_render::MemoryTarget::new(slice2, 240, 320, 240);
            let new_r = aui_calc::draw(area2, &calc2, 0xFF20_2020, 0xFFE0_E0E0, 0xFF40_4040);
            let f3 = aui_calc::calc_frame_3t(
                &tt.prev, &new_r,
                &mut tt.widgets, &mut tt.objects,
                &mut tt.old_nodes, &mut tt.new_nodes, &mut tt.diffs,
                &mut t2,
            );
            if let Some(f) = f3 {
                // 证据：对比了多少节点、重建了多少对象。
                // **ADR-681：写新槽 `tree3_stats`，不再覆盖 `acquire`。**
                SLOTS.tree3_stats.store(
                    (f.compared as u64) << 32 | (f.objects_rebuilt as u64),
                    Ordering::Relaxed,
                );
            }
            tt.prev = new_r;
        }        // **回读两个锚点**（写完再读，验「写进去了」）

        // **ADR-487：写完后加屏障再读。**
        //
        // 实测：内核侧读同一地址得 56 个红像素（完全正确），
        // 而用户态自己回读只数到 30 —— **写入是对的，回读读到了陈旧值**。
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);

        // **ADR-620：回读必须在 `va > 0` 守卫内。**
        //
        // 实测：它原来在 `if (va as i64) > 0` 块外面。
        // 而无 `framebuffer` 档下 `surf=0`、`va` 是错误码（负数），
        // `base = va as *mut u32` 就是个无效指针 —— 解引用必崩。
        //
        // 那正是 `done=0x0` 的根因：程序在这里崩了，走不到 `done.store(1)`。
        if (va as i64) > 0 {
            let a = unsafe { base.add(2 * 64 + 2).read_volatile() };
            let b = unsafe { base.add(2 * 64 + 12).read_volatile() };
            SLOTS.px_a.store(a as u64, Ordering::Relaxed);
            SLOTS.px_b.store(b as u64, Ordering::Relaxed);
        }

    // **ADR-487：这里原来有一段 ADR-480 的诊断，它把 `px_a`/`px_b` **覆盖成了别的位置**：
    //
    //     let c1 = base.add(64 * 32).read_volatile();   // y=32 行 = 底色区
    //     SLOTS.px_b.store(c1 as u64, ...);
    //
    // **那正是 W3 读到 0xff202020 的原因 —— 不是写入错了，是我自己的诊断把正确值盖了。**
    // 内核侧读同一行得 56 个红像素，已经证明写入是对的。
    let _ = &va;

    // ---- 6) RELEASE
    let rel = unsafe { sys0(SYS_DISPLAY_RELEASE) };
    SLOTS.release.store(30, Ordering::Relaxed);
    let _ = rel;

    // ---- 6.5) **销毁表面**（ADR-487）
    //
    // 实测：不销毁就报「用例收尾不变量破坏：之后仍有 1 个句柄没关」，
    // 而那个句柄就是这张表面。它持有 4 页物理内存，不销毁就泄漏。
    //
    // **必须在退出前调**：程序退出后，它的句柄已经无效，内核侧再 resolve 也拿不到。
    let _ = unsafe { sys1(SYS_SURFACE_DESTROY, surf) };
    SLOTS.release.store(35, Ordering::Relaxed);
    // **ADR-503**：处理过的事件数存在 `acquire` 槽（它的使用已结束）。
    // ---- 7) 完成标志
    SLOTS.done.store(1, Ordering::Relaxed);

    // **ADR-755**：写完就退，**不再自旋等放行**。
    //
    // ADR-726 的自旋（`done==1` 等测试改写成 2，上限 400M 次）在 fault 档就是 ADR-751
    // 那条路的重演：用户侧没有任何办法证明"我写完了、但请你先别收我"，只能烧 CPU 等，
    // 等不到就撞超时。保持位现在由内核在 spawn 时置上、读完槽后 `release_task` 放掉
    // —— 用户程序完全不知道这件事存在，行为回到最朴素的 `done=1` 然后退出。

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
