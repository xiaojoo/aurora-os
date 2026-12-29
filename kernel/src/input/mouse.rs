//! S6o：PS/2 鼠标（i8042 第二口 + IRQ12）——屏幕指针与点击命中。
//!
//! 与键盘（`kbd.rs`）同一套形状，差别只有三处，每处都是实测决定的：
//! 1. **命令字节必须写**：本机读回 0x67（`ATT1|AUXDIS|IGNKEY|KBDINT`）⇒ 鼠标口**是关的**
//!    （bit5=AUXDIS）、鼠标中断也没允许（bit1）⇒ 必须把它改成 `0x47`（清 AUXDIS、置 AUXINT）。
//!    键盘那条不用写，是因为它的口本来就开着（§246）；
//! 2. 设备命令要先发 `0xD4`（"下一字节写给 aux 口"）再发 `0xF6`/`0xF4`；
//! 3. 数据是**3 字节包**，首字节 bit3 恒 1（同步位）。同步失败就丢这个字节，
//!    不要把它当包首——错位之后会一直错位，表现为"指针自己乱跑"。
//!
//! **ISR 只做三件事**：攒包、更新原子量（位置/按钮/脏标记）、记一次点击。不打印、不取锁。
//! 打印是**任务上下文**的事（park 循环每轮取一次），因为串口行锁不能在 ISR 里拿。

use crate::arch::x86_64::apic;
use crate::serial::{in8, out8};
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU8, AtomicUsize, Ordering};

const KBD_DATA: u16 = 0x60;
const KBD_CMD: u16 = 0x64;
const STS_OBF: u8 = 0x01;
const STS_IBF: u8 = 0x02;
/// 鼠标的 IRQ 是 12（键盘是 1）
pub const MOUSE_IRQ: u8 = 12;

const CMD_RD_CMD_BYTE: u8 = 0x20;
const CMD_WR_CMD_BYTE: u8 = 0x60;
const CMD_WRITE_AUX: u8 = 0xD4;
const CTR_AUXDIS: u8 = 0x20;
const CTR_AUXINT: u8 = 0x02;
const MOUSE_SET_DEFAULTS: u8 = 0xF6;
const MOUSE_ENABLE_REPORTING: u8 = 0xF4;
const ACK: u8 = 0xFA;

#[derive(Debug)]
pub enum MouseError {
    WrongContext,
    PortTimeout,
    WriteDenied(u8),
    PortDisabled(u8),
    IrqDisabled(u8),
    NotAck(u8),
    Irq(crate::irq::IrqError),
    Apic(crate::arch::x86_64::apic::ApicError),
}

/// 开启成功时交出的**原值**（与键盘同一口径：读数自己说话，不让代码的意图说话）。
#[derive(Debug)]
pub struct EnableInfo {
    pub cmd_before: u8,
    pub cmd_after: u8,
    pub dev_ack: u8,
    /// **ADR-513/781**：切换后读到的设备 ID（0x00 = 标准 3 字节；0x03/0x04 = 4 字节）。
    pub dev_id: u8,
}

static ON: AtomicBool = AtomicBool::new(false);
/// 指针位置（屏幕像素）。初始在屏幕中心，由 `set_bounds` 在开启时定。
static X: AtomicI32 = AtomicI32::new(0);
static Y: AtomicI32 = AtomicI32::new(0);
static W: AtomicU32 = AtomicU32::new(0);
static H: AtomicU32 = AtomicU32::new(0);
/// 当前按键位（bit0 左、bit1 右、bit2 中），与 PS/2 包首字节同序。
static BTNS: AtomicU8 = AtomicU8::new(0);
/// 位置变过就置位；画面侧取走并清零。
static MOVED: AtomicBool = AtomicBool::new(false);

// 攒包状态。只在 ISR 里读写（同一 IRQ 不嵌套）⇒ 单所有者。
//
// **ADR-513**：缓冲区扩到 4 字节，但**包长由 `PKT_LEN` 决定**
// —— 3 字节（普通 PS/2）与 4 字节（IntelliMouse 扩展）共用同一个缓冲区。
static PKT: [AtomicU8; 4] = [const { AtomicU8::new(0) }; 4];
/// 当前包长：3 或 4。默认 3（没切过去的设备）。
static PKT_LEN: AtomicUsize = AtomicUsize::new(3);
static PKT_IDX: AtomicUsize = AtomicUsize::new(0);
static BAD_SYNC: AtomicUsize = AtomicUsize::new(0);
static PACKETS: AtomicUsize = AtomicUsize::new(0);
/// **ADR-514**：累计收到的**字节数**。用来反推包长：
/// 包数×3 与 包数×4 哪一个对得上，就能知道设备实际发的是几字节包。
static BYTES: AtomicUsize = AtomicUsize::new(0);

/// 一次按下事件的记录（由 ISR 写、任务上下文取走打印）。
static CLICK_X: AtomicI32 = AtomicI32::new(0);
static CLICK_Y: AtomicI32 = AtomicI32::new(0);
static CLICK_PENDING: AtomicBool = AtomicBool::new(false);
static CLICKS: AtomicUsize = AtomicUsize::new(0);

/// ADR-775：右键（bit1）按下沿单独排队。左键队列不带按键类别，混用会让
/// tab 右键菜单被当成普通点击消费掉；分开存位置与待处理位即可保持旧路径不变。
static RCLICK_X: AtomicI32 = AtomicI32::new(0);
static RCLICK_Y: AtomicI32 = AtomicI32::new(0);
static RCLICK_PENDING: AtomicBool = AtomicBool::new(false);
static RCLICKS: AtomicUsize = AtomicUsize::new(0);

/// ADR-781：滚轮增量累计（正=向上滚）。ISR 只 `fetch_add`，任务上下文 `take_wheel` 取走清零。
static WHEEL_DELTA: AtomicI32 = AtomicI32::new(0);

// ADR-810：设置页「输入与设备」的内核消费面。
// - pointer speed：550（设置页默认值）= 1.0×，0 = 0.5×，1000 = 1.5×
//   （默认值保持与旧行为逐字节一致，避免默认识别/脚本漂移）；
// - primary button：false 时把 PS/2 物理左/右键在 ISR 里互换后再进入点击队列；
// - 余数只在 IRQ12 单所有者里读写，用小原子量保存跨包小数，避免低速时丢移动。
static SPEED_PERMILLE: AtomicU32 = AtomicU32::new(550);
static SWAP_BUTTONS: AtomicBool = AtomicBool::new(false);
static REM_X: AtomicI32 = AtomicI32::new(0);
static REM_Y: AtomicI32 = AtomicI32::new(0);

/// 设置指针速度（千分比 0..=1000，550 = 1.0×）。越界夹到 1000 不报错：
/// 这是内核热路径的驱动配置，UI 侧已由设置页滑块限幅。
pub fn set_pointer_speed_permille(permille: u16) {
    let next = u32::from(permille.min(1000));
    if SPEED_PERMILLE.swap(next, Ordering::Relaxed) != next {
        // 速度切换时丢掉旧速度留下的亚像素余数，避免「调慢一下指针自己跳一格」。
        REM_X.store(0, Ordering::Relaxed);
        REM_Y.store(0, Ordering::Relaxed);
    }
}

/// 当前指针速度（千分比）。
pub fn pointer_speed_permille() -> u16 {
    SPEED_PERMILLE.load(Ordering::Relaxed).min(1000) as u16
}

/// 设置主按键：`true` = 物理左键为主按键（默认），`false` = 物理右键为主按键。
pub fn set_primary_button_left(left: bool) {
    SWAP_BUTTONS.store(!left, Ordering::Relaxed);
}

/// 当前主按键配置。
pub fn primary_button_left() -> bool {
    !SWAP_BUTTONS.load(Ordering::Relaxed)
}

/// 给**aux 设备**发一条命令：`0xD4`（下一字节写给鼠标）→ 设备命令 → 等设备的 ACK。
///
/// 控制器对 `0xD4` 自己回不回 `0xFA` 是实现相关的（本机 QEMU 实测**不回**，写成"等 ACK"
/// 会 20 ms 后 PortTimeout）。所以发完 0xD4 只把可能存在的杂字节排掉，判据放在**设备**的回包上。
fn aux_cmd(v: u8, spins: usize) -> Result<u8, MouseError> {
    for _ in 0..spins {
        if in8(KBD_CMD) & STS_IBF == 0 {
            out8(KBD_CMD, CMD_WRITE_AUX);
            break;
        }
    }
    // 排掉 0xD4 自己的回包（如果有）
    let mut drained = 0;
    while drained < 2 && in8(KBD_CMD) & STS_OBF != 0 {
        let _ = in8(KBD_DATA);
        drained += 1;
    }
    xfer(KBD_DATA, v, spins).map_err(|_| MouseError::WriteDenied(v))
}

/// **ADR-513**：发 `0xF2`（读设备 ID）并取**第二个字节**。
///
/// ## 为什么不能用 `aux_cmd`
///
/// 实测（本片）：`aux_cmd(0xF2, …)` 返回 **0xFA**（ACK）。
/// 而设备 ID 是**紧随 ACK 之后的那个字节**。
/// 只取第一个字节会把 ACK 当成 ID，于是永远得不到 0x03/0x04。
///
/// 返回 `None` 表示超时。
fn aux_read_id(spins: usize) -> Option<u8> {
    // 发 0xD4 → 0xF2
    for _ in 0..spins {
        if in8(KBD_CMD) & STS_IBF == 0 {
            out8(KBD_CMD, CMD_WRITE_AUX);
            break;
        }
    }
    let mut drained = 0;
    while drained < 2 && in8(KBD_CMD) & STS_OBF != 0 {
        let _ = in8(KBD_DATA);
        drained += 1;
    }
    if xfer(KBD_DATA, 0xF2, spins).is_err() {
        return None;
    }
    // 第一个字节已由 xfer 读走（应是 ACK 0xFA）；再读一个就是 ID。
    for _ in 0..spins {
        if in8(KBD_CMD) & STS_OBF != 0 {
            return Some(in8(KBD_DATA));
        }
    }
    None
}

fn xfer(port: u16, v: u8, spins: usize) -> Result<u8, MouseError> {
    for _ in 0..spins {
        if in8(KBD_CMD) & STS_IBF == 0 {
            out8(port, v);
            for _ in 0..spins {
                if in8(KBD_CMD) & STS_OBF != 0 {
                    return Ok(in8(KBD_DATA));
                }
            }
            return Err(MouseError::PortTimeout);
        }
    }
    Err(MouseError::PortTimeout)
}

/// 只取一段 3 字节包的解码（纯函数，可测）：返回 `(dx, dy, buttons, 是否合法包)`。
///
/// `dy` 已经**反号**：PS/2 的 y 越大越向上，屏幕坐标是向下为正。
pub fn decode(p0: u8, p1: u8, p2: u8) -> Option<(i32, i32, u8)> {
    if p0 & 0x08 == 0 {
        return None; // 同步位不对：不是包首
    }
    let dx = if p0 & 0x10 != 0 {
        -((256 - p1 as i32) & 0xFF)
    } else {
        p1 as i32
    };
    let dy_raw = if p0 & 0x20 != 0 {
        -((256 - p2 as i32) & 0xFF)
    } else {
        p2 as i32
    };
    Some((dx, -dy_raw, p0 & 0x07))
}

/// **ADR-511**：**IntelliMouse 扩展包的 4 字节解码**（纯函数，可测）。
///
/// ## 为什么要有它
///
/// 文档（AUI §7.3、§7.5）要求滚轮，而 PS/2 鼠标的**默认 3 字节包里没有滚轮**。
/// 滚轮只在 IntelliMouse 扩展包（4 字节）里，需要先向设备发
/// `0xF3 0xC8 0xF3 0x64 0xF3 0x50` 序列把它切过去。
///
/// ADR-781：切换序列与滚轮队列已接通——`enable` 先 `0xF6` 复位再发魔法序列，
/// ISR 累计滚轮增量，`take_wheel` 取走。
///
/// ## 第四字节的符号
///
/// 它是**有符号 8 位**（-8..=7），不是无符号。这一点很容易错：
/// 把 `0xFF`当成 `255` 会让「向上滚一格」变成「向上滚二百五十五格」。
pub fn decode4(p0: u8, p1: u8, p2: u8, p3: u8) -> Option<(i32, i32, u8, i32)> {
    let (dx, dy, btns) = decode(p0, p1, p2)?;
    // 第四字节：低 4 位是滚轮增量，高 4 位是第 4/第 5 按键。
    // 这里只取滚轮（与文档一致：当前只需要滚轮）。
    let wheel = ((p3 & 0x0F) as i8) << 4 >> 4;
    Some((dx, dy, btns, wheel as i32))
}

// 指针点阵尺寸（与 fbcon::draw_pointer 的 ARROW 10×16 保持一致）。
// S15：指针限制在**全身进屏**的范围内，不再半截在右/下边 ⇒ 不再留一条 1px 垂直残影。
const PTR_W: u32 = 10;
const PTR_H: u32 = 16;

fn clamp(v: i32, hi: u32) -> i32 {
    if v < 0 {
        0
    } else if v as u32 >= hi {
        (hi as i32) - 1
    } else {
        v
    }
}

/// IRQ12：只攒包与更新原子量。
pub fn isr() -> bool {
    if !ON.load(Ordering::Relaxed) {
        return false;
    }
    let st = in8(KBD_CMD);
    if st & STS_OBF == 0 {
        return false;
    }
    // 共用 0x60：状态位 bit5=1 才是鼠标口的字节（键盘 ISR 也按同一口径分流）。
    if st & 0x20 == 0 {
        return false;
    }
    let b = in8(KBD_DATA);
    BYTES.fetch_add(1, Ordering::Relaxed);
    let idx = PKT_IDX.load(Ordering::Relaxed);
    PKT[idx].store(b, Ordering::Relaxed);
    // **ADR-513**：包长由 `PKT_LEN` 决定，不是写死的 3。
    let len = PKT_LEN.load(Ordering::Relaxed);
    let next = (idx + 1) % len;
    PKT_IDX.store(next, Ordering::Relaxed);
    if next != 0 {
        return true;
    }
    PACKETS.fetch_add(1, Ordering::Relaxed);
    let p0 = PKT[0].load(Ordering::Relaxed);
    let p1 = PKT[1].load(Ordering::Relaxed);
    let p2 = PKT[2].load(Ordering::Relaxed);
    // **ADR-513**：4 字节模式下走 `decode4`，否则走 3 字节 `decode`。
    let decoded = if len == 4 {
        decode4(p0, p1, p2, PKT[3].load(Ordering::Relaxed)).map(|(x, y, b, w)| {
            // ADR-781：滚轮增量进独立队列（不再丢弃）；正=向上滚。
            if w != 0 {
                WHEEL_DELTA.fetch_add(w, Ordering::Relaxed);
            }
            (x, y, b)
        })
    } else {
        decode(p0, p1, p2)
    };
    let Some((dx, dy, btns)) = decoded else {
        BAD_SYNC.fetch_add(1, Ordering::Relaxed);
        return true;
    };
    let w = W.load(Ordering::Relaxed);
    let h = H.load(Ordering::Relaxed);
    if w == 0 || h == 0 {
        return true;
    }
    // ADR-810：应用设置页同步来的指针速度与主按键交换；默认 500/左键时
    // `scale_pointer_axis` 恒等、`map_primary_buttons` 恒等，既有指针行为不变。
    let speed = SPEED_PERMILLE.load(Ordering::Relaxed).min(1000) as u16;
    let mut rx = REM_X.load(Ordering::Relaxed);
    let mut ry = REM_Y.load(Ordering::Relaxed);
    let dx = crate::sysctl::scale_pointer_axis(dx, speed, &mut rx);
    let dy = crate::sysctl::scale_pointer_axis(dy, speed, &mut ry);
    REM_X.store(rx, Ordering::Relaxed);
    REM_Y.store(ry, Ordering::Relaxed);
    let primary_left = !SWAP_BUTTONS.load(Ordering::Relaxed);
    let btns = crate::sysctl::map_primary_buttons(btns, primary_left);
    // 保证整个指针在屏内：最大坐标 = w-PTR_W / h-PTR_H。
    let nx = clamp(X.load(Ordering::Relaxed) + dx, w.saturating_sub(PTR_W - 1));
    let ny = clamp(Y.load(Ordering::Relaxed) + dy, h.saturating_sub(PTR_H - 1));
    X.store(nx, Ordering::Relaxed);
    Y.store(ny, Ordering::Relaxed);
    MOVED.store(true, Ordering::Relaxed);
    let prev = BTNS.swap(btns, Ordering::Relaxed);
    // 按下沿（bit0 左键）才记一次点击：按住不放不会刷屏
    if btns & 0x01 != 0 && prev & 0x01 == 0 {
        CLICK_X.store(nx, Ordering::Relaxed);
        CLICK_Y.store(ny, Ordering::Relaxed);
        CLICK_PENDING.store(true, Ordering::Relaxed);
        CLICKS.fetch_add(1, Ordering::Relaxed);
    }
    // ADR-775：右键（bit1）按下沿同样只记一次，供 tab 右键分屏菜单取用。
    if btns & 0x02 != 0 && prev & 0x02 == 0 {
        RCLICK_X.store(nx, Ordering::Relaxed);
        RCLICK_Y.store(ny, Ordering::Relaxed);
        RCLICK_PENDING.store(true, Ordering::Release);
        RCLICKS.fetch_add(1, Ordering::Relaxed);
    }
    true
}

/// 当前按键字节（bit0 = 左键按下）。**拖动要用"按住"这一格**：
/// 点击事件只在按下沿发一次，拖动的中间帧只能靠轮询这个状态。
pub fn buttons() -> u8 {
    BTNS.load(Ordering::Relaxed)
}

/// ADR-908：分辨率变更同步（显示输出切换/GPU 模式自报与 Limine 帧缓冲不同的大小）。
/// 只改边界并把现有位置夹回新边界；不重启 IRQ，也不丢按键状态。
pub fn set_bounds(w: u32, h: u32) {
    if w == 0 || h == 0 {
        return;
    }
    W.store(w, Ordering::Relaxed);
    H.store(h, Ordering::Relaxed);
    let x = clamp(X.load(Ordering::Relaxed), w.saturating_sub(PTR_W - 1));
    let y = clamp(Y.load(Ordering::Relaxed), h.saturating_sub(PTR_H - 1));
    X.store(x, Ordering::Relaxed);
    Y.store(y, Ordering::Relaxed);
}

/// 指针位置与"有没有动过"（画面侧每帧读）。
pub fn pos() -> (i32, i32) {
    (X.load(Ordering::Relaxed), Y.load(Ordering::Relaxed))
}

/// 取走"动过"标记。
/// **ADR-392**：有没有待取移动（不消费）。
pub fn has_moved() -> bool {
    MOVED.load(Ordering::Relaxed)
}

pub fn take_moved() -> bool {
    MOVED.swap(false, Ordering::Relaxed)
}

/// **ADR-508**：往点击信号里**直接放一次点击**。仅供内核用例做「预置点击」。
///
/// 实测（ADR-507）：宿主机用 QMP 注入点击时，那个事件到达的时刻
/// 与用户程序开始轮询的时刻**对不上** ⇒ 事件被丢。
///
/// 而「点击能不能驱动按键」是**一个逻辑命题**，不应该取决于两个时钟的相对快慢。
/// 预置把它变成确定性的：点击**已经在信号里**，程序一轮询就能拿到。
///
/// **不是伪造**：它只把点击写进与 ISR 同一组变量，
/// 之后的取事件路径（`has_click` / `take_click` / `INPUT_POLL` / `INPUT_READ`）**一模一样**。
///
/// 与 ISR 的区别：ISR 只在**按下沿**记一次；这里显式调用就记一次。
pub fn inject_click(x: i32, y: i32) {
    CLICK_X.store(x, Ordering::Relaxed);
    CLICK_Y.store(y, Ordering::Relaxed);
    CLICK_PENDING.store(true, Ordering::Release);
    CLICKS.fetch_add(1, Ordering::Relaxed);
}

/// 取走一次点击（任务上下文用；返回 (x, y)）。
/// **ADR-392**：有没有待取点击（不消费）。
pub fn has_click() -> bool {
    CLICK_PENDING.load(Ordering::Relaxed)
}

/// ADR-775：预置一次**右键**按下沿，仅供内核用例/取证脚本走与 ISR 同一取事件路径。
pub fn inject_right_click(x: i32, y: i32) {
    RCLICK_X.store(x, Ordering::Relaxed);
    RCLICK_Y.store(y, Ordering::Relaxed);
    RCLICK_PENDING.store(true, Ordering::Release);
    RCLICKS.fetch_add(1, Ordering::Relaxed);
}

/// 取走一次右键点击（任务上下文用；返回 (x, y)）。
pub fn has_right_click() -> bool {
    RCLICK_PENDING.load(Ordering::Acquire)
}

pub fn take_right_click() -> Option<(i32, i32)> {
    if !RCLICK_PENDING.swap(false, Ordering::AcqRel) {
        return None;
    }
    Some((RCLICK_X.load(Ordering::Relaxed), RCLICK_Y.load(Ordering::Relaxed)))
}

/// ADR-781：取走累计的滚轮增量（正=向上滚，负=向下滚；0=无滚轮活动）。
pub fn take_wheel() -> i32 {
    WHEEL_DELTA.swap(0, Ordering::AcqRel)
}

/// ADR-781：有没有待取滚轮增量（不消费）。
pub fn has_wheel() -> bool {
    WHEEL_DELTA.load(Ordering::Acquire) != 0
}

/// ADR-781：预置一次滚轮增量，仅供内核用例走与 ISR 同一取事件路径（同 `inject_click` 口径）。
pub fn inject_wheel(delta: i32) {
    WHEEL_DELTA.fetch_add(delta, Ordering::Relaxed);
}

pub fn take_click() -> Option<(i32, i32)> {
    if !CLICK_PENDING.swap(false, Ordering::Relaxed) {
        return None;
    }
    Some((CLICK_X.load(Ordering::Relaxed), CLICK_Y.load(Ordering::Relaxed)))
}

pub fn stats() -> (usize, usize, usize, usize, usize, usize) {
    (
        PACKETS.load(Ordering::Relaxed),
        BAD_SYNC.load(Ordering::Relaxed),
        CLICKS.load(Ordering::Relaxed),
        PKT_IDX.load(Ordering::Relaxed),
        BYTES.load(Ordering::Relaxed),
        PKT_LEN.load(Ordering::Relaxed),
    )
}

/// **ADR-513**：把鼠标切到 **IntelliMouse 扩展包**（4 字节），返回切换后读到的设备 ID。
///
/// ## 序列与为什么是这三对
///
/// `0xF3 <采样率>` 是「设采样率」。鼠标把**特定的三个采样率序列**
/// 当成一个手势，看到它就自己升级包长：
///
/// ```text
/// 0xF3 0xC8   (200)
/// 0xF3 0x64   (100)
/// 0xF3 0x50   (80)   → 读 ID 应得 0x03（IntelliMouse）或 0x04（Explorer）
/// ```
///
/// **ADR-781 勘误**：标准鼠标 ID 是 0x00；0x03/0x04 都是 4 字节包。
/// 旧注释把「200 之后读 0x03、序列完读 0x04」当协议，前提从不成立。
///
/// ## 为什么要读 ID 而不是直接假设成功
///
/// 实测经验（ADR-495 fw_cfg、ADR-310 MCFG）：**「我发了就算它收到了」是错的**。
/// 设备可以不认识这个手势（老鼠标、非标准固件），那时它仍然发 3 字节包。
/// 若我们自己把 `PKT_LEN` 改成 4，就会**永远错一位**—— 那比不切更坏。
///
/// 所以只有读到 ID = 0x03/0x04 才把 `PKT_LEN` 改成 4（ADR-781 勘误）。
fn switch_to_intellimouse() -> u8 {
    // 魔法序列：0xF3 200 → 0xF3 100 → 0xF3 80，然后 0xF2 读 ID。
    // ADR-781：中途**不读 ID**——标准鼠标 ID 本来就是 0x00，旧代码在 200 之后
    // 要求读到 0x03 才继续，那个前提从不成立，于是序列永远走不完。
    for v in [0xC8u8, 0x64, 0x50] {
        if aux_cmd(0xF3, 20000).is_err() || aux_cmd(v, 20000).is_err() {
            return 0;
        }
    }
    let id_final = aux_read_id(20000).unwrap_or(0);
    // 0x03 = IntelliMouse（滚轮，4 字节包）；0x04 = Explorer（5 键，同样 4 字节）。
    // 只有读到这两个之一才改包长——设备不认手势时仍发 3 字节包，不猜。
    if id_final == 0x03 || id_final == 0x04 {
        PKT_LEN.store(4, Ordering::Release);
        PKT_IDX.store(0, Ordering::Relaxed);
    }
    crate::log_info!(
        "mouse: IntelliMouse 切换 ID=0x{:02X} 包长={}",
        id_final,
        PKT_LEN.load(Ordering::Relaxed)
    );
    id_final
}

/// ADR-781：写 i8042 命令字节（0x60）。这条命令**不等 ACK**（本机 QEMU 实测不回），
/// 写完排掉可能的杂字节；调用方必须用 0x20 读回核对，读数自己说话。
fn write_cmd_byte(want: u8) {
    for _ in 0..20000 {
        if in8(KBD_CMD) & STS_IBF == 0 {
            break;
        }
    }
    out8(KBD_CMD, CMD_WR_CMD_BYTE);
    out8(KBD_DATA, want);
    let mut drained = 0;
    while drained < 8 && in8(KBD_CMD) & STS_OBF != 0 {
        let _ = in8(KBD_DATA);
        drained += 1;
    }
}

/// 开鼠标：认领 IRQ12 → 路由 IOAPIC → 改命令字节（开 aux 口与 aux 中断）→ 让鼠标开始上报。
pub fn enable(m: &crate::acpi::Madt, w: u32, h: u32) -> Result<EnableInfo, MouseError> {
    use crate::arch::x86_64::cpu;
    if apic::in_isr() || cpu::self_slot() != 0 {
        return Err(MouseError::WrongContext);
    }
    apic::get_or_init(m).map_err(MouseError::Apic)?;
    let slot = crate::irq::request(crate::mm::MOD_BOOT, isr).map_err(MouseError::Irq)?;
    if let Err(e) = apic::ioapic_route(m, MOUSE_IRQ, slot.vector) {
        crate::irq::release(crate::mm::MOD_BOOT, slot).map_err(MouseError::Irq)?;
        return Err(MouseError::Apic(e));
    }
    W.store(w, Ordering::Relaxed);
    H.store(h, Ordering::Relaxed);
    X.store((w / 2) as i32, Ordering::Relaxed);
    Y.store((h / 2) as i32, Ordering::Relaxed);
    // ADR-781：命令交换期间 ON 保持 false 且 AUXINT 屏蔽——ISR 与轮询代码共用 0x60，
    // 提前开闸会抢走 ACK/ID 字节（ADR-513 设备 ID 读 0x00 的真凶）。交换完成后才开。

    let r = (|| -> Result<EnableInfo, MouseError> {
        // 排空输出缓冲区（里面可能有键盘/鼠标的旧包）
        let mut flushed = 0;
        while flushed < 16 && in8(KBD_CMD) & STS_OBF != 0 {
            let _ = in8(KBD_DATA);
            flushed += 1;
        }
        let cmd_before = xfer(KBD_CMD, CMD_RD_CMD_BYTE, 20000)
            .map_err(|_| MouseError::WriteDenied(0x20))?;
        // ADR-781：先只开 aux 口（清 AUXDIS），AUXINT 保持屏蔽——整个命令交换
        // 用轮询读回包，不受 ISR 抢字节干扰。
        if cmd_before & CTR_AUXDIS != 0 {
            write_cmd_byte(cmd_before & !CTR_AUXDIS & !CTR_AUXINT);
        }
        // 0xF6：恢复默认。**必须在魔法序列之前**：它会复位采样率/包长，
        // 旧顺序（先切换后 0xF6）会把切换结果整个取消掉。
        let a1 = aux_cmd(MOUSE_SET_DEFAULTS, 20000)?;
        if a1 != ACK {
            return Err(MouseError::NotAck(a1));
        }
        // **ADR-513**：试切 IntelliMouse 扩展包。失败不是错误——老鼠标不认这个手势，
        // 那时继续用 3 字节包（只有读到 ID=4 才改 PKT_LEN，不猜）。
        let dev_id = switch_to_intellimouse();
        // 0xF4：开始上报。**设备**的 ACK 才是判据。
        let a2 = aux_cmd(MOUSE_ENABLE_REPORTING, 20000)?;
        if a2 != ACK {
            return Err(MouseError::NotAck(a2));
        }
        // 命令交换完成：开 aux 中断并**读回核对**（与键盘同一口径，读数自己说话）。
        write_cmd_byte((cmd_before & !CTR_AUXDIS) | CTR_AUXINT);
        let cmd_after = xfer(KBD_CMD, CMD_RD_CMD_BYTE, 20000)
            .map_err(|_| MouseError::WriteDenied(0x21))?;
        if cmd_after & CTR_AUXDIS != 0 {
            return Err(MouseError::PortDisabled(cmd_after));
        }
        if cmd_after & CTR_AUXINT == 0 {
            return Err(MouseError::IrqDisabled(cmd_after));
        }
        Ok(EnableInfo {
            cmd_before,
            cmd_after,
            dev_ack: a2,
            dev_id,
        })
    })();
    match r {
        Ok(info) => {
            // ADR-781：命令交换全部完成才开 ISR 闸门。
            ON.store(true, Ordering::Release);
            Ok(info)
        }
        Err(e) => {
            ON.store(false, Ordering::Release);
            crate::irq::release(crate::mm::MOD_BOOT, slot).map_err(MouseError::Irq)?;
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- **ADR-511：IntelliMouse 扩展包的滚轮符号** ----

    /// 正向滚轮（1..=7）。
    #[test]
    fn wheel_positive() {
        // p0 = 0x08（同步位），无位移，无按键；p3 低 4 位 = 1
        let r = decode4(0x08, 0, 0, 0x01).expect("合法包");
        assert_eq!(r.3, 1, "滚轮应为 +1");
    }

    /// **负向滚轮（-8..=-1）—— 这一格是量具的试金石。**
    ///
    /// 把第四字节当无符号读会得到 15 而不是 -1；
    /// 那会让「向上滚一格」变成「向上滚十五格」。
    #[test]
    fn wheel_negative() {
        let r = decode4(0x08, 0, 0, 0x0F).expect("合法包");
        assert_eq!(r.3, -1, "滚轮应为 -1，不是 15");
    }

    /// 滚轮为 0 时不应误报。
    #[test]
    fn wheel_zero() {
        let r = decode4(0x08, 0, 0, 0x00).expect("合法包");
        assert_eq!(r.3, 0);
    }

    /// 同步位不对时仍然拒绝 —— 4 字节版不能把这个约束弄丢。
    #[test]
    fn decode4_rejects_bad_sync() {
        assert!(decode4(0x00, 0, 0, 0x01).is_none());
    }

    /// 既有 3 字节解码的基本目标不变（回归保护）。
    #[test]
    fn decode3_still_works() {
        let r = decode(0x08, 5, 3).expect("合法包");
        assert_eq!((r.0, r.1, r.2), (5, -3, 0));
    }
}
