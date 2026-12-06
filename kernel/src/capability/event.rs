//! ADR-354：事件通知对象 —— 对齐 Linux `eventfd` 的 64 位计数器。
//!
//! ## 这个模块为什么存在
//!
//! AUI §2.4 裁决：合成器要能知道"这一帧画完了"，而今天四个原语都给不出这个信号——
//! `object_wait`(19) **只接受 `ObjRef::Proc`**，其余 kind 回 `-4 E_DENIED`；
//! 用 pipe 当 eventfd 有三个实测缺陷（见 ADR-354 §2.4）：
//!
//! | 缺陷 | 依据 |
//! |---|---|
//! | 每帧占 1 字节容量，高频下会写满 | `PIPE_CAPACITY = 4096`，60fps 下约 **68 秒**写满 |
//! | 字节流表达不了计数 | 读回 3 个 0x01 只能"数了三个字节"，不知道是三次通知还是一次三连 |
//! | 一根管道只表达一个事件源 | N 个表面要 N 根管道，而 `MAX_PIPES = 16` |
//!
//! ## 三条语义（每条都对应一条判据，见 ADR-354 §2.3）
//!
//! 1. **write 累加**；溢出时**饱和到 `u64::MAX` 并置 `saturated`**，不回绕——
//!    回绕会让"很多次"变成"很少次"，而那是**看起来成功**的错误。
//! 2. **read 取走并清零**，用一次 `swap(0)` —— 拆成"先读再清"会让两个读者各拿一半。
//! 3. **计数 > 0 时只唤醒一个等待者**（它把计数全部取走）；不做广播。
//!
//! ## 不做的事
//!
//! 不做 epoll 级多路等待（首期用轮询 + 有界退避）、不做超时精度保证、不做信号语义。

use crate::sync::{IrqSpinLock, LockRank, RANK_HANDLE};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// 事件对象数上限。ADR-354 §2.6：10 窗口 x 2 缓冲 + 壳 + 合成器 + 余量。
pub const MAX_EVENTS: usize = 64;

/// 事件表锁等级。与 Pipe 同层（19）：两者都由 `RANK_HANDLE(35)` 之下的句柄操作调用，
/// 且内部不取别的锁。
pub const RANK_EVENT: LockRank = LockRank(19);

/// 事件对象引用（Copy）。槽号 + 世代号，与 `PipeId` 同形。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventId {
    /// 槽号。
    pub slot: u8,
    /// 世代号。槽号会复用，只比槽号会让新对象继承旧句柄。
    pub gen: u32,
}

/// 事件操作失败原因。**每种拒绝各有一个名字**，否则"起不来"看起来像"卡住"。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventError {
    /// 槽号/世代号对不上。
    NoSuch,
    /// 表满（`MAX_EVENTS`）。
    Exhausted,
    /// 输入形状非法（写长度不是 8 字节等）。
    Invalid,
}

/// 一个事件对象。
struct EventState {
    used: AtomicBool,
    gen: AtomicU32,
    /// 64 位计数器。`swap(0)` 取走并清零。
    count: AtomicU64,
    /// 饱和标志：一旦置位，表示"曾经溢出过"，客户端应当自己决定丢帧重来。
    saturated: AtomicBool,
    /// 引用计数（句柄数）。归零时释放槽位。
    refs: AtomicU64,
}

impl EventState {
    const fn new() -> Self {
        Self {
            used: AtomicBool::new(false),
            gen: AtomicU32::new(0),
            count: AtomicU64::new(0),
            saturated: AtomicBool::new(false),
            refs: AtomicU64::new(0),
        }
    }

    fn matches(&self, id: EventId) -> bool {
        self.used.load(Ordering::Acquire) && self.gen.load(Ordering::Acquire) == id.gen
    }
}

/// 表本身只需一把锁来串行化 create/destroy；读写走原子量，不等锁。
struct EventTable {
    /// 一跑里创建过多少对象（判据用）。
    creates: u64,
    /// 一跑里销毁过多少对象（判据用）。
    destroys: u64,
}

const TABLE_EMPTY: EventTable = EventTable { creates: 0, destroys: 0 };

static STATE: [EventState; MAX_EVENTS] = [const { EventState::new() }; MAX_EVENTS];
static TABLE: IrqSpinLock<EventTable> = IrqSpinLock::new(RANK_EVENT, TABLE_EMPTY);
/// 累计写入的计数（第二台仪器：与 ktest 自己累加的数对账）。
static WRITES: AtomicU64 = AtomicU64::new(0);
/// 累计被取走的计数。
static READS: AtomicU64 = AtomicU64::new(0);
/// 累计唤醒次数（`wake_one` 真正叫醒的）。
static WAKES: AtomicU64 = AtomicU64::new(0);

fn state(id: EventId) -> Option<&'static EventState> {
    STATE.get(id.slot as usize).filter(|s| s.matches(id))
}

/// 建一个事件对象，计数器初值 = `init`（**允许 0**，与 Linux eventfd 同口径）。
pub fn create(init: u64) -> Result<EventId, EventError> {
    let mut g = TABLE.lock();
    let mut slot = None;
    let mut i = 0usize;
    while i < MAX_EVENTS {
        if let Some(s) = STATE.get(i) {
            if !s.used.load(Ordering::Acquire) {
                slot = Some(i);
                break;
            }
        }
        i += 1;
    }
    let Some(slot) = slot else { return Err(EventError::Exhausted) };
    let s = match STATE.get(slot) {
        Some(v) => v,
        None => return Err(EventError::Exhausted),
    };
    let prev = s.gen.load(Ordering::Relaxed);
    // 世代号 0 表示"从未分配"，所以跳过 0。
    let gen = if prev == u32::MAX { 1 } else { prev + 1 };
    s.count.store(init, Ordering::Release);
    s.saturated.store(false, Ordering::Release);
    s.refs.store(1, Ordering::Release);
    s.gen.store(gen, Ordering::Release);
    s.used.store(true, Ordering::Release);
    g.get().creates += 1;
    Ok(EventId { slot: slot as u8, gen })
}

/// 对象是否活着。
pub fn live(id: EventId) -> bool {
    state(id).is_some()
}

/// 计数器当前值（**不取走**，只读；判据用）。
pub fn peek(id: EventId) -> Option<u64> {
    state(id).map(|s| s.count.load(Ordering::Acquire))
}

/// 是否曾经饱和过。
pub fn saturated(id: EventId) -> bool {
    state(id).map(|s| s.saturated.load(Ordering::Acquire)).unwrap_or(false)
}

/// **写（累加）**。返回累加后的值。
///
/// 溢出时**饱和**到 `u64::MAX` 并置 `saturated`，**不回绕**——
/// 回绕会让"很多次"变成"很少次"，而那是看起来成功的错误。
pub fn add(id: EventId, n: u64) -> Result<u64, EventError> {
    let s = state(id).ok_or(EventError::NoSuch)?;
    let mut cur = s.count.load(Ordering::Acquire);
    loop {
        let next = match cur.checked_add(n) {
            Some(v) => v,
            None => {
                // 饱和：置标志 + 写 MAX，不再增长。
                s.saturated.store(true, Ordering::Release);
                u64::MAX
            }
        };
        match s.count.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                WRITES.fetch_add(n, Ordering::Relaxed);
                return Ok(next);
            }
            Err(seen) => cur = seen,
        }
    }
}

/// **取走并清零**（一次 `swap(0)`）。返回取走前的值。
///
/// 拆成"先读再清"会让两个读者各拿一半——那是 ADR-354 判据 E4 要打的靶。
pub fn take(id: EventId) -> Result<u64, EventError> {
    let s = state(id).ok_or(EventError::NoSuch)?;
    let v = s.count.swap(0, Ordering::AcqRel);
    if v != 0 {
        READS.fetch_add(v, Ordering::Relaxed);
    }
    Ok(v)
}

/// 计数是否 > 0（等待谓词用；**不取走**）。
pub fn ready(id: EventId) -> bool {
    state(id).map(|s| s.count.load(Ordering::Acquire) != 0).unwrap_or(false)
}

/// 记一次唤醒（`wake_one` 真正叫醒了一个等待者时调）。
pub fn note_wake() {
    WAKES.fetch_add(1, Ordering::Relaxed);
}

/// 增加引用（dup / transfer）。
pub fn retain(id: EventId) -> bool {
    match state(id) {
        Some(s) => {
            let n = s.refs.load(Ordering::Relaxed);
            if n == u64::MAX { return false; }
            s.refs.store(n + 1, Ordering::Release);
            true
        }
        None => false,
    }
}

/// 减少引用；归零时释放槽位。返回是否**最后一个**引用。
pub fn release(id: EventId) -> bool {
    let mut g = TABLE.lock();
    let Some(s) = STATE.get(id.slot as usize).filter(|s| s.matches(id)) else {
        return false;
    };
    let n = s.refs.load(Ordering::Relaxed);
    if n == 0 {
        return false;
    }
    if n == 1 {
        // 保留 gen（与 handle / surface 同律：释放时保留世代，下次 create 在它上面 +1）。
        s.refs.store(0, Ordering::Release);
        s.count.store(0, Ordering::Release);
        s.saturated.store(false, Ordering::Release);
        s.used.store(false, Ordering::Release);
        g.get().destroys += 1;
        true
    } else {
        s.refs.store(n - 1, Ordering::Release);
        false
    }
}

/// 计数快照 `(writes, reads, wakes, creates, destroys)`——第二台仪器对账用。
pub fn counters() -> (u64, u64, u64, u64, u64) {
    let mut g = TABLE.lock();
    let t = g.get();
    (
        WRITES.load(Ordering::Relaxed),
        READS.load(Ordering::Relaxed),
        WAKES.load(Ordering::Relaxed),
        t.creates,
        t.destroys,
    )
}

/// 在用的对象数。
pub fn live_count() -> usize {
    let mut n = 0usize;
    let mut i = 0usize;
    while i < MAX_EVENTS {
        if let Some(s) = STATE.get(i) {
            if s.used.load(Ordering::Acquire) {
                n += 1;
            }
        }
        i += 1;
    }
    n
}
