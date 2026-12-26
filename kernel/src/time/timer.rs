//! 定时器子系统（ADR-201）。
//!
//! ## 为什么需要它
//!
//! 三件事同时缺它：
//!
//! | 用途 | 现在怎么做 | 缺什么 |
//! |---|---|---|
//! | TCP 重传 | **没做** | 到点重发 |
//! | USB 传输超时 | **没做** | 到点放弃 |
//! | 块层异步完成 | 同步等 | 到点判超时 |
//!
//! ## 设计：**纯数据结构 + 独立推进函数**
//!
//! ```
//! pub fn add(deadline_us: u64, token: u64) -> Option<u16>   // 登记
//! pub fn advance(now_us: u64) -> usize                       // 推进，返回到期数
//! pub fn expire(out: &mut [Token]) -> usize                  // 取到期项
//! ```
//!
//! **不持锁跨调用、不在推进时回调任意代码。** 推进只「标记到期」，取走是另一步。
//!
//! 理由与前九片同一条：**只有纯数据结构能被判据完整证伪**。判据可以喂任意时间轴，
//! 不需要真的等——而真等会让判据变慢、变脆。
//!
//! ## 为什么不是「每个定时器一个回调」
//!
//! 回调要在**中断上下文**里跑，而中断上下文里能做的事极其有限（不分配、不阻塞、不取
//! 可能被别人持有的锁）。把「到点」和「做什么」分开，让调用方在**安全上下文**里处理。
//!
//! ## 表是启动期动态表（ADR-861，阶段 B 第二片）
//!
//! 原先是 `.bss` 里写死 `MAX_TIMERS = 128` 的静态 `[Slot; 128]`。现在槽数由
//! `main.rs::stage_memory` 在引导期传入 `sched::MAX_TASKS_TOTAL`（2048）：
//! `table_bytes(cap)` 算布局，`init(cap, va)` 用 `crate::dyntable::BootTable` 清零并发布
//! 连续页，锁内持有 `BootSlice<Slot>` 视图。等待路径（`wait_while_until`）每个阻塞任务
//! 最多挂一条定时器，因此容量下界就是任务槽上界；满了 `add` 仍回 `None` 并记 `refused`。
//! `dyntable` 是 crate 根环外叶模块（ADR-861），本模块不引用 `memory`。
#![forbid(unsafe_code)]

/// 定时器槽数不再写死常量（ADR-861）：容量由 `init(cap, va)` 在启动期传入。
/// 旧注释「128 x ~24 B = 3 KiB，进 .bss 可忽略」留作历史对照；今天 2048 槽约 64 KiB，
/// 走 `MOD_BOOT` 连续页，不推高 `.bss` / 镜像布局。

/// 定时器在做什么（ADR-201）。
///
/// **判据用这个枚举区分类别**，而不是靠 `token` 的数值约定 —— 后者会把
/// 「哪个模块占用了哪个号段」变成隐式契约。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// TCP 重传。`token` = 连接槽号。
    TcpRetransmit,
    /// TCP 的 TIME_WAIT（2MSL）。`token` = 连接槽号。
    TcpTimeWait,
    /// TCP 零窗口持续探测。`token` = 连接槽号（ADR-427）。
    TcpPersist,
    /// USB 传输超时。`token` = 端点号。
    UsbTimeout,
    /// 块层请求超时。`token` = 请求号。
    BlockTimeout,
    /// 网卡 RX 待处理（ADR-765）。`token` 未使用。
    NetRx,
    /// 通用（判据与其它子系统用）。
    Generic,
}

impl Kind {
    pub fn tag(self) -> &'static str {
        match self {
            Kind::TcpRetransmit => "tcp-retx",
            Kind::TcpTimeWait => "tcp-tw",
            Kind::TcpPersist => "tcp-persist",
            Kind::UsbTimeout => "usb",
            Kind::BlockTimeout => "block",
            Kind::NetRx => "net-rx",
            Kind::Generic => "generic",
        }
    }
}

/// 一个到期项（ADR-201）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub token: u64,
    /// 登记时给的截止时刻（µs）。
    pub deadline_us: u64,
    /// **超期了多少**（µs）。判据用它区分「准点」与「晚到」——
    /// 而晚到在中断被长时间屏蔽时是正常的，不该当成错误。
    pub late_us: u64,
}

#[derive(Clone, Copy)]
struct Slot {
    used: bool,
    kind: Kind,
    token: u64,
    deadline_us: u64,
    /// 已经到期但还没被取走（防止重复计入 `advance` 的返回数）。
    expired: bool,
}

const SLOT_EMPTY: Slot = Slot {
    used: false,
    kind: Kind::Generic,
    token: 0,
    deadline_us: 0,
    expired: false,
};

/// 锁保护的表本体：槽视图指向启动期动态表的连续页（ADR-861）。
///
/// 全零位型对本结构合法：`used=false`、`expired=false`、`Kind` 的 0 号变体是合法枚举值
/// （未使用的槽不会被解引用读 `kind`），`token`/`deadline_us` 为 0。
struct Table {
    slots: crate::dyntable::BootSlice<Slot>,
    /// 累计统计（判据用）。
    added: u32,
    fired: u32,
    refused: u32,
}

/// 动态槽区的引导期发布器（ADR-861）：与 `signal.rs` 同用 `dyntable::BootTable`。
static STORAGE: crate::dyntable::BootTable = crate::dyntable::BootTable::empty();

/// 定时器表与它的锁**同体**（ADR-760）：不拿 `RANK_TIMER(6)` 就碰不到这些 `Slot`。
///
/// **必须 `new_isr_taken`**（ADR-081 决策 2）：`RANK_TIMER(6)` 按约定在中断上下文里取。
/// 标成「从不在中断里取」会让等它时开窗 —— 而等它的可能正是中断，那就自死锁。
/// 这是 `check-fat32-ports` 抓出来的，不是我看出来的。
static TABLE: crate::sync::IrqSpinLock<Table> = crate::sync::IrqSpinLock::new_isr_taken(
    crate::sync::RANK_TIMER,
    Table { slots: crate::dyntable::BootSlice::empty(), added: 0, fired: 0, refused: 0 },
);

/// 给定容量的槽区字节数；`cap == 0` 或溢出返回 `None`（ADR-861，供 `main.rs` 算页数）。
pub fn table_bytes(cap: usize) -> Option<usize> {
    if cap == 0 {
        return None;
    }
    cap.checked_mul(core::mem::size_of::<Slot>())
}

/// 引导期初始化定时器表（ADR-861）：清零并发布 `va` 起的连续页为 `cap` 个槽。
///
/// 只在 `main.rs::stage_memory`（尚无任务/中断读者）调用一次；`cap == 0`、`cap` 超出
/// `u16` 槽号（> 65536）、`va == 0` 或重复初始化都返回 `false` 且不改表状态。
pub fn init(cap: usize, va: u64) -> bool {
    // 槽号用 u16 返回：下标必须落在 0..=u16::MAX。
    if cap == 0 || cap > u16::MAX as usize + 1 {
        return false;
    }
    let Some(bytes) = table_bytes(cap) else {
        return false;
    };
    if !STORAGE.adopt(va, bytes) {
        return false;
    }
    let view = STORAGE.plain::<Slot>(0, cap);
    if view.len() != cap {
        return false;
    }
    {
        let mut g = TABLE.lock();
        let t = g.get();
        if !t.slots.is_empty() {
            return false;
        }
        t.slots = view;
    }
    // 页大小固定 4 KiB；这里不引用 memory::PAGE（time 不新增到 memory 的环内边）。
    crate::log_info!(
        "timer: 动态表 槽={} 字节={} 页={} base={:#x}",
        cap,
        bytes,
        bytes.div_ceil(4096),
        va
    );
    true
}

/// 当前定时器表槽数（判据用）；未初始化时 0。
pub fn capacity() -> usize {
    let mut g = TABLE.lock();
    g.get().slots.len()
}

/// **登记一个定时器**（ADR-201）。
///
/// `deadline_us` 是 `clock::uptime_micros()` 的口径（不是相对值）。
///
/// 返回槽号；表满回 `None`（**不静默丢弃**，调用方必须处理）。
pub fn add(kind: Kind, token: u64, deadline_us: u64) -> Option<u16> {
    let mut g = TABLE.lock();
    let t = g.get();
    let slots = t.slots.as_mut_slice();
    let idx = slots.iter().position(|s| !s.used);
    match idx {
        Some(i) => {
            slots[i] = Slot { used: true, kind, token, deadline_us, expired: false };
            t.added += 1;
            Some(i as u16)
        }
        None => {
            t.refused += 1;
            None
        }
    }
}

/// **取消一个定时器**（ADR-201）。
///
/// 返回是否真的取消了一条（`false` = 那条本来就不在）。
///
/// ## 为什么取消要单独一个函数而不是「到期时判」
///
/// TCP 的重传定时器在收到 ACK 时**必须**取消。否则那个定时器到点后会触发一次
/// 多余的重传 —— 而「多发一个重复段」在 TCP 里是真实故障（对端要回重复 ACK）。
pub fn cancel(slot: u16) -> bool {
    let mut g = TABLE.lock();
    let t = g.get();
    match t.slots.as_mut_slice().get_mut(slot as usize) {
        Some(s) if s.used => {
            *s = SLOT_EMPTY;
            true
        }
        _ => false,
    }
}

/// **推进时间**：把到期的标出来，返回**本次新到期**的条数（ADR-201）。
///
/// ## `expired` 那一位的作用
///
/// 同一条定时器在 `expire` 取走之前可能被 `advance` 多次扫到（心跳每毫秒一次）。
/// 没有 `expired` 位，计数会虚高 —— 而「虚高」在判据里就是假绿。
pub fn advance(now_us: u64) -> usize {
    let mut g = TABLE.lock();
    let t = g.get();
    let mut n = 0usize;
    for s in t.slots.as_mut_slice().iter_mut() {
        if s.used && !s.expired && now_us >= s.deadline_us {
            s.expired = true;
            n += 1;
        }
    }
    t.fired += n as u32;
    n
}

/// **取走到期项**：把 `out` 填满，返回取走几条（ADR-201）。
///
/// 取走之后槽就空了 —— **调用方必须处理**，没有「稍后再取」。
/// 这样「到点但没人管」不会静默堆积（那会让表慢慢耗尽）。
pub fn expire(out: &mut [Token]) -> usize {
    let mut g = TABLE.lock();
    let t = g.get();
    let mut n = 0usize;
    for s in t.slots.as_mut_slice().iter_mut() {
        if n >= out.len() {
            break;
        }
        if s.used && s.expired {
            out[n] = Token {
                kind: s.kind,
                token: s.token,
                deadline_us: s.deadline_us,
                late_us: 0,
            };
            *s = SLOT_EMPTY;
            n += 1;
        }
    }
    n
}

/// 还活着几条（判据用）。
pub fn pending() -> usize {
    let mut g = TABLE.lock();
    let t = g.get();
    t.slots.as_mut_slice().iter().filter(|s| s.used).count()
}

/// `(登记, 到期, 拒收)` 累计计数（判据用）。
pub fn stats() -> (u32, u32, u32) {
    let mut g = TABLE.lock();
    let t = g.get();
    (t.added, t.fired, t.refused)
}

/// 清空（判据用；也供「子系统整体重置」时清）。
pub fn clear() {
    let mut g = TABLE.lock();
    let t = g.get();
    for s in t.slots.as_mut_slice().iter_mut() {
        *s = SLOT_EMPTY;
    }
    t.added = 0;
    t.fired = 0;
    t.refused = 0;
}

/// 当前时刻（µs）。**标定没起来时回 `None`**，调用方自己决定降级策略。
///
/// **不返回 0 冒充「时间到了」**：那会让所有定时器瞬间到期。
pub fn now_us() -> Option<u64> {
    crate::time::clock::uptime_micros()
}

/// 便捷：按「从现在起 `delta_ms` 毫秒后」登记。
pub fn add_after_ms(kind: Kind, token: u64, delta_ms: u64) -> Option<u16> {
    let now = now_us()?;
    add(kind, token, now.saturating_add(delta_ms.saturating_mul(1000)))
}

// ---------------------------------------------------------------- ADR-202：中断下半部（最小形态）

/// 下半部队列容量（ADR-202）。
///
/// ## 为什么是 32
///
/// 一条 `BottomItem` 约 24 字节 ⇒ 32 条 = **768 B**，可忽略。
///
/// **溢出时不能静默丢弃**：那会让 TCP 重传悄悄消失。所以满了计数，`drain` 时能看见。
pub const MAX_BOTTOM: usize = 32;

/// 一条下半部工作项（ADR-202）。
///
/// 与 `Token` 的区别：`Token` 是「定时器到期了」这个事实，`BottomItem` 是
/// 「**请你在安全上下文里处理它**」这个请求。两者的生命周期不同：
/// `Token` 从 `expire` 取走就没了，`BottomItem` 要等 `drain`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BottomItem {
    pub kind: Kind,
    pub token: u64,
}

struct Bottom {
    items: [BottomItem; MAX_BOTTOM],
    head: usize,
    tail: usize,
    /// 本轮**丢弃**了几条（满了）。
    dropped: u32,
}

/// 下半部队列与它的锁**同体**（ADR-760）：`new_isr_taken`（ISR 里会调 `post`），等级不变。
static BOTTOM: crate::sync::IrqSpinLock<Bottom> = crate::sync::IrqSpinLock::new_isr_taken(
    crate::sync::RANK_TIMER,
    Bottom { items: [BottomItem { kind: Kind::Generic, token: 0 }; MAX_BOTTOM], head: 0, tail: 0, dropped: 0 },
);

/// **在中断上下文里投递一个工作项**（ADR-202）。
///
/// 这是「中断里只做最少的事」那个原则的落点：中断里只把「要做什么」记下来，
/// 真正的处理留给安全上下文。
///
/// **必须能在 ISR 里调**：不分配、不打印、不取除 `BOTTOM` 那把锁以外的锁。
/// 返回是否成功入队（满了回 `false` 并计数）。
pub fn post(kind: Kind, token: u64) -> bool {
    let mut g = BOTTOM.lock();
    let b = g.get();
    let next = (b.tail + 1) % MAX_BOTTOM;
    if next == b.head {
        // 满
        b.dropped += 1;
        return false;
    }
    b.items[b.tail] = BottomItem { kind, token };
    b.tail = next;
    true
}

/// **在安全上下文里取走全部工作项**（ADR-202）。
///
/// 返回取走几条。`dropped` 由 `bottom_dropped()` 单独查 —— **不合并进返回值**，
/// 因为「取走了 3 条」和「另外还漏了 2 条」是两件不同的事。
pub fn drain(out: &mut [BottomItem]) -> usize {
    let mut g = BOTTOM.lock();
    let b = g.get();
    let mut n = 0usize;
    while b.head != b.tail && n < out.len() {
        out[n] = b.items[b.head];
        b.head = (b.head + 1) % MAX_BOTTOM;
        n += 1;
    }
    n
}

/// 下半部还排着几条（判据用）。
pub fn bottom_pending() -> usize {
    let mut g = BOTTOM.lock();
    let b = g.get();
    (b.tail + MAX_BOTTOM - b.head) % MAX_BOTTOM
}

/// 累计丢弃了几条（ADR-202：**必须可查**，不能静默）。
pub fn bottom_dropped() -> u32 {
    let mut g = BOTTOM.lock();
    let b = g.get();
    b.dropped
}

/// 清空下半部（判据用）。
pub fn bottom_clear() {
    let mut g = BOTTOM.lock();
    let b = g.get();
    b.head = 0;
    b.tail = 0;
    b.dropped = 0;
}

/// **中断里的「定时器到点」处理**（ADR-202）—— 这是 `advance` 的真实调用者。
///
/// ## 做什么、不做什么
///
/// 做：读 `now_us`、`advance`、把到期项搬进下半部队列。
///
/// **不做**：真正处理（TCP 重传要发包、USB 超时要动设备、块层超时要回完成）——
/// 那些都留给 `drain` 的调用方在安全上下文里做。
///
/// ## 为什么这里可以直接调 `advance`
///
/// `advance` 只取 `TABLE` 那把锁（`RANK_TIMER`，`new_isr_taken`），不分配、不打印。
/// **这依赖那条 rank 声明是对的** —— 而 `check-fat32-ports` 就在查这件事。
///
/// 返回本次投递了几条（不含丢弃的）。
pub fn on_tick() -> usize {
    let Some(now) = now_us() else {
        // 标定没起来：**不动定时器**，也不把它当成「所有都到期」。
        return 0;
    };
    let n = advance(now);
    if n == 0 {
        return 0;
    }
    // 取走并投递：容量不再是编译期常量（ADR-861，2048 槽），不能按容量开栈数组
    // （AGENTS「栈数组不许跟容量走」）。按固定小批循环 `expire`，直到取空为止；
    // 下半部队列只有 `MAX_BOTTOM - 1` 个可用位，满了 `post` 已经记 `dropped`。
    let mut out = [Token { kind: Kind::Generic, token: 0, deadline_us: 0, late_us: 0 }; 16];
    let mut posted = 0usize;
    loop {
        let got = expire(&mut out);
        if got == 0 {
            break;
        }
        for i in 0..got {
            if post(out[i].kind, out[i].token) {
                posted += 1;
            }
            // 满了：`post` 已经记了 `dropped`，这里不重复计
        }
        if got < out.len() {
            break;
        }
    }
    posted
}