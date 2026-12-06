//! ADR-353：跨进程句柄传递的**通道队列**（90/91 号的骨架）。
//!
//! ## 这个模块为什么存在
//!
//! `handle::transfer`（`capability/handle.rs:1956`）已经能把句柄从一个主人转到另一个，
//! 但它今天**只有一个产品调用者**：`SYS_PROCESS_START`(16) 的 StartupInfo 回填（一次性、最多 13 个）。
//! 运行期"把这个表面给合成器"没有路——`SYS_FD_INSTALL/LOOKUP`(72/73) 只能在同一个进程里装/查。
//!
//! ## 三条裁决（ADR-353 §2）
//!
//! 1. **channel 复用已有的 socket / pipe 句柄，不新造 IPC 原语**。
//! 2. **队列挂在 channel 对象上**，不占 pipe 的字节容量（字节流没有消息边界，
//!    接收方无法区分"半个句柄"与"完整句柄"——`ReadOutcome` 只有 `Data/Eof/Empty`）。
//! 3. **两次 transfer**：`send` = 从发送方转到队列；`recv` = 从队列转到接收方。
//!    于是"发送方原句柄当场失效"与"接收方拿新句柄"是**同一条现成语义**，没有第二份实现。
//!
//! ## 队列里的句柄是"第三态主人"
//!
//! 它既不属于发送方也不属于接收方，所以在 `revoke_task` 的覆盖范围之外——
//! **通道销毁时必须单独回收**（`drain`），否则每崩一个客户端就漏 8 个句柄。
//! 这是 ADR-353 §4 点名的"最容易漏的一处"。

/// 每通道队列深度。ADR-353 §2.4 的裁决值。
pub const MAX_HANDLE_QUEUE: usize = 8;
/// 通道表容量：与 `MAX_SOCKETS = 256` 同量级（socket 是主用通道）。
///
/// 队列挂在通道上 ⇒ 这张表的每条就是"某个通道的待收句柄"。
pub const MAX_HANDLE_CHANNELS: usize = 16;

/// 队列里的一条：**已转移**到队列名下的句柄值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuedHandle {
    /// 句柄值（已由 `handle::transfer` 生成的新名字）。
    pub h: u64,
    /// 队列当前的主人身份（用于 `recv` 时再转一次）。
    pub owner: (usize, u32),
}

const EMPTY_Q: QueuedHandle = QueuedHandle { h: 0, owner: (0, 0) };

/// 队列失败原因。**三种分开**（ADR-353 §2.2），因为处置方向不同：
/// "去要权限" / "这个句柄不能用了" / "等接收方取走再来"。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueError {
    /// 队列已满 8 条。处置：等接收方取走。
    Full,
    /// 队列空。处置：等发送方来。
    Empty,
    /// 通道槽不存在 / 世代不符。
    NoSuch,
}

/// 一个通道的队列。**定长、无堆**（ADR-353 §2.4：8 条 x 16 B = 128 B/通道）。
#[derive(Clone, Copy)]
pub struct HandleQueue {
    slots: [QueuedHandle; MAX_HANDLE_QUEUE],
    head: u8,
    len: u8,
    /// 世代号：槽号会复用，只比槽号会让新通道继承旧队列。
    gen: u32,
    used: bool,
}

impl HandleQueue {
    const fn new() -> Self {
        Self {
            slots: [EMPTY_Q; MAX_HANDLE_QUEUE],
            head: 0,
            len: 0,
            gen: 0,
            used: false,
        }
    }
}

/// 通道标识：槽号 + 世代号（与 `PipeId`/`EventId` 同形）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelId {
    /// 槽号。
    pub slot: u8,
    /// 世代号。
    pub gen: u32,
}

struct Table {
    q: [HandleQueue; MAX_HANDLE_CHANNELS],
    /// 累计 send / recv / drain（判据用第二台仪器）。
    sends: u64,
    recvs: u64,
    drains: u64,
}

const TABLE_EMPTY: Table = Table {
    q: [HandleQueue::new(); MAX_HANDLE_CHANNELS],
    sends: 0,
    recvs: 0,
    drains: 0,
};

/// 队列表锁。等级取 **19**（与 `RANK_PIPE`/`RANK_EVENT` 同级、从不互相嵌套）：
/// 它只做队列指针移动，**转移在锁外做**（ADR-353 §2.7 的硬约束 1）。
static TABLE: crate::sync::IrqSpinLock<Table> =
    crate::sync::IrqSpinLock::new(crate::capability::pipe::RANK_PIPE, TABLE_EMPTY);

/// 为一个新通道建队列。返回 `ChannelId`（世代号从 1 起，0 表示"从未分配"）。
pub fn open() -> Option<ChannelId> {
    let mut g = TABLE.lock();
    let t = g.get();
    let mut free = None;
    let mut i = 0usize;
    while i < MAX_HANDLE_CHANNELS {
        if let Some(q) = t.q.get(i) {
            if !q.used {
                free = Some(i);
                break;
            }
        }
        i += 1;
    }
    let slot = free?;
    let q = t.q.get_mut(slot)?;
    let prev = q.gen;
    let gen = if prev == u32::MAX { 1 } else { prev + 1 };
    *q = HandleQueue::new();
    q.gen = gen;
    q.used = true;
    Some(ChannelId { slot: slot as u8, gen })
}

/// 通道是否活着。
pub fn live(id: ChannelId) -> bool {
    let mut g = TABLE.lock();
    match g.get().q.get(id.slot as usize) {
        Some(q) => q.used && q.gen == id.gen,
        None => false,
    }
}

/// 把一条**已转移**的句柄放进队列。满则 `Full`（**不覆盖、不丢弃**）。
pub fn push(id: ChannelId, h: u64, owner: (usize, u32)) -> Result<(), QueueError> {
    let mut g = TABLE.lock();
    let t = g.get();
    let q = match t.q.get_mut(id.slot as usize) {
        Some(q) if q.used && q.gen == id.gen => q,
        _ => return Err(QueueError::NoSuch),
    };
    if q.len as usize >= MAX_HANDLE_QUEUE {
        return Err(QueueError::Full);
    }
    let tail = (q.head as usize + q.len as usize) % MAX_HANDLE_QUEUE;
    if let Some(s) = q.slots.get_mut(tail) {
        *s = QueuedHandle { h, owner };
    }
    q.len += 1;
    t.sends += 1;
    Ok(())
}

/// 取一条出队。空则 `Empty`。
pub fn pop(id: ChannelId) -> Result<QueuedHandle, QueueError> {
    let mut g = TABLE.lock();
    let t = g.get();
    let q = match t.q.get(id.slot as usize) {
        Some(q) if q.used && q.gen == id.gen => q,
        _ => return Err(QueueError::NoSuch),
    };
    if q.len == 0 {
        return Err(QueueError::Empty);
    }
    let head = q.head as usize;
    let out = match q.slots.get(head) {
        Some(s) => *s,
        None => return Err(QueueError::Empty),
    };
    let t = match g.get().q.get_mut(id.slot as usize) {
        Some(q) => q,
        None => return Err(QueueError::NoSuch),
    };
    t.head = ((head + 1) % MAX_HANDLE_QUEUE) as u8;
    t.len -= 1;
    g.get().recvs += 1;
    Ok(out)
}

/// 队列当前深度（等待谓词用；**不取走**）。
pub fn depth(id: ChannelId) -> usize {
    let mut g = TABLE.lock();
    let t = g.get();
    match t.q.get(id.slot as usize) {
        Some(q) if q.used && q.gen == id.gen => q.len as usize,
        _ => 0,
    }
}

/// 关掉通道，把**队列里剩的句柄全部交出来**让调用方逐个 `close`。
///
/// **为什么必须单独做**（ADR-353 §2.4）：队列里的句柄是"第三态主人"，
/// `revoke_task` 覆盖不到；不回收就是每崩一个客户端漏 8 个句柄。
///
/// 产出写进调用方给的切片（最多 `MAX_HANDLE_QUEUE` 条），返回条数。
pub fn drain(id: ChannelId, out: &mut [QueuedHandle]) -> usize {
    let mut g = TABLE.lock();
    let t = g.get();
    let q = match t.q.get(id.slot as usize) {
        Some(q) if q.used && q.gen == id.gen => q,
        _ => return 0,
    };
    let n = (q.len as usize).min(out.len());
    let mut k = 0usize;
    while k < n {
        let idx = (q.head as usize + k) % MAX_HANDLE_QUEUE;
        if let (Some(dst), Some(src)) = (out.get_mut(k), q.slots.get(idx)) {
            *dst = *src;
        }
        k += 1;
    }
    let t = match g.get().q.get_mut(id.slot as usize) {
        Some(q) => q,
        None => return 0,
    };
    *t = HandleQueue { gen: t.gen, ..HandleQueue::new() };
    g.get().drains += 1;
    n
}

/// 计数快照 `(sends, recvs, drains)`。
pub fn counters() -> (u64, u64, u64) {
    let mut g = TABLE.lock();
    let t = g.get();
    (t.sends, t.recvs, t.drains)
}
