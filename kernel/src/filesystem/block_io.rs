//! ADR-110 决策 1：块请求层——在 `Block` **之上**逐扇区提交，带死线、取消与半途读数。
//!
//! 为什么放在 `Block` 之上而不是塞进每个驱动：`Block` 的四个实现（`AhciDisk`、`MemDisk`、
//! `PartitionView`、ktest 的 `TestDisk`）各自只该回答"这一扇区读成了没有"。死线、取消与
//! "失败时已经落地几个扇区"是**调用方的策略**，每个驱动各写一份就是四份会漂的算术。
//!
//! 三条语义（ADR-110 写死的那三条）：
//! 1. **逐扇区提交**：`Outcome::sectors_done` 是"真落了地的扇区数"，失败时小于请求数；
//!    "半途放弃"与"整条没发"靠这个数分开。
//! 2. **取消只在扇区边界生效**：下一扇区不再下发，`error = Some(Refused)`（复用，不新增变体）。
//!    不在占用中撤销——那要驱动支持，属于 110-b。
//! 3. **错误归因不合并**：盘给的 `BlockError` 原样带出，`sectors_done` 与它一起上报；
//!    句柄层再走 ADR-108 的映射。
//!
//! 时钟由 `Budget` 注入（用户裁决 2026-11-16：**用 tick，不用 TSC**；本仓库多处记过
//! QEMU 下 TSC 不稳）。`block_io` 不依赖 `sched`：调用方把"读 tick 的函数"放进 `Budget`，
//! 全不设死线时（`deadline == u64::MAX`）这个函数一次都不会被调。
// 这里是 `deny` 而不是 `forbid`：本文件有一条 `crate::ktest!` 注册，宏展开的
// `#[link_section]` 是 unsafe attribute，而 `forbid(unsafe_code)` 连宏内部的 `allow`
// 都不吃（实测：`--features handles` 编译失败在 ktest 注册那一行）。
// `deny` 仍会让任何新增的真实 unsafe 报错，只是多了一条"显式 allow 才能破例"的口子。
#![deny(unsafe_code)]

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::vfs::{AdapterId, AsyncBlock, Block, BlockError, CancelResult, DiskKey, IoCompletion, IoLease, IoRequest, SECTOR_BYTES};

/// 一次请求的预算。`deadline` 是**绝对 tick**，`clock` 是"现在几点"的注入源；
/// `cancel` 指向调用方那一格旗（通常是它自己任务里的一个 `AtomicBool`）。
pub struct Budget<'a> {
    pub deadline: u64,
    pub clock: fn() -> u64,
    pub cancel: &'a AtomicBool,
}

static NEVER_CANCEL: AtomicBool = AtomicBool::new(false);

fn no_clock() -> u64 {
    0
}

impl<'a> Budget<'a> {
    /// 没有死线、没有取消位。16 处既有调用点用它接入请求层：读路径的**形状**先统一，
    /// 死线与取消由真正需要的调用方（今天只有判据；将来是 23 号/异步路径）自己构造。
    pub const UNBOUNDED: Budget<'static> = Budget {
        deadline: u64::MAX,
        clock: no_clock,
        cancel: &NEVER_CANCEL,
    };

    /// 有没有可能被取消（ADR-194）。
    ///
    /// 合并窗口用它决定段长：有取消位时段要短，否则取消要等一整个大段读完。
    /// 判据是「指针不是那个永假静态量」——**不是**读它的值（值随时可能被置位，
    /// 而「会不会被取消」是构造时决定的）。
    #[inline]
    pub fn has_cancel(&self) -> bool {
        !core::ptr::eq(self.cancel, &NEVER_CANCEL)
    }
}

/// 一次请求的结果。`error == None` 当且仅当 `sectors_done == 请求的扇区数`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub sectors_done: u32,
    pub error: Option<BlockError>,
}

/// 五计数（ADR-110 / ADR-113）。**按盘分桶**：桶由 `Block::disk_key()` 决定。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// 调用次数（形状被拒的也算——它是"试过"，不是"没发生"）
    pub requests: u64,
    /// 真落了地的扇区数
    pub sectors_ok: u64,
    /// 撞死线而停的次数
    pub timeouts: u64,
    /// 观察到取消位而停的次数
    pub cancels: u64,
    /// 形状被拒（空/非整扇区/`lba` 越界）的次数
    pub refused: u64,
}

struct Bucket {
    requests: AtomicU64,
    sectors_ok: AtomicU64,
    timeouts: AtomicU64,
    cancels: AtomicU64,
    refused: AtomicU64,
}

impl Bucket {
    const fn new() -> Self {
        Bucket {
            requests: AtomicU64::new(0),
            sectors_ok: AtomicU64::new(0),
            timeouts: AtomicU64::new(0),
            cancels: AtomicU64::new(0),
            refused: AtomicU64::new(0),
        }
    }
}

/// 桶号：Unknown=0、Ahci(p)=1+p(0..31)、Virtio(i)=33+i(0..7)、Mem=41、
/// Nvme(s)=42+s(0..1)。
///
/// **2026-11-20（ADR-169）：42 → 44**，给 NVMe 两格。
/// 只留 2 格是因为 NVMe 表化（多台）还没做——把 8 格留给一个不存在的场景
/// 是过度设计；真要多台时再扩，扩桶表是纯机械改动。
///
/// 「超出表宽的 key 折回 0」那条规则是为了**不越界写静态**，
/// 不是为了**让新设备默默消失**：新设备必须有自己的桶，否则它的请求计数永远读不到。
const BUCKETS: usize = 44;
static STATS: [Bucket; BUCKETS] = [const { Bucket::new() }; BUCKETS];

fn bucket_index(k: DiskKey) -> usize {
    match k {
        DiskKey::Unknown => 0,
        DiskKey::Ahci(p) => 1 + (p as usize & 31),
        DiskKey::Virtio(v) => 33 + (v as usize & 7),
        DiskKey::Mem => 41,
        // 今天只支持单台 NVMe，所以 & 1 只是防越界；表化时把 1 改大。
        DiskKey::Nvme(s) => 42 + (s as usize & 1),
    }
}

fn bucket_of(k: DiskKey) -> &'static Bucket {
    &STATS[bucket_index(k)]
}

/// 全部桶的合计（既有判据读的就是这个数，语义不变）。
pub fn stats() -> Stats {
    let mut s = Stats::default();
    for b in STATS.iter() {
        s.requests += b.requests.load(Ordering::Relaxed);
        s.sectors_ok += b.sectors_ok.load(Ordering::Relaxed);
        s.timeouts += b.timeouts.load(Ordering::Relaxed);
        s.cancels += b.cancels.load(Ordering::Relaxed);
        s.refused += b.refused.load(Ordering::Relaxed);
    }
    s
}

/// 单台盘的五个数（ADR-113）。读不到的就是 0，不区分"没这台"与"它一次都没动过"。
pub fn stats_of(k: DiskKey) -> Stats {
    let b = bucket_of(k);
    Stats {
        requests: b.requests.load(Ordering::Relaxed),
        sectors_ok: b.sectors_ok.load(Ordering::Relaxed),
        timeouts: b.timeouts.load(Ordering::Relaxed),
        cancels: b.cancels.load(Ordering::Relaxed),
        refused: b.refused.load(Ordering::Relaxed),
    }
}

/// 从 `lba` 读 `dst.len() / 512` 个扇区，逐扇区判取消与死线。
///
/// 顺序是**先判停、再下发**：取消位在上一扇区的驱动里被置起时，这一扇区不再发；
/// 死线同样在扇区边界判。两者都不做"占用中撤销"（那要驱动配合）。
pub fn read_at(disk: &dyn Block, lba: u64, dst: &mut [u8], budget: &Budget<'_>) -> Outcome {
    let b = bucket_of(disk.disk_key());
    b.requests.fetch_add(1, Ordering::Relaxed);
    if dst.is_empty() || dst.len() % SECTOR_BYTES != 0 {
        b.refused.fetch_add(1, Ordering::Relaxed);
        return Outcome { sectors_done: 0, error: Some(BlockError::Refused) };
    }
    let n = (dst.len() / SECTOR_BYTES) as u32;
    let bounded = budget.deadline != u64::MAX;
    // **合并传输**（ADR-194）：连续扇区合成一次 `read_sectors`。
    //
    // 第一版逐扇区调（每次 512 字节）⇒ 读 64 KiB 要发 128 条命令，每条约 20 µs，
    // 多花 2.5 ms；而 AHCI 单次能吃 928 扇区。
    //
    // 段长：无界 128 扇区（64 KiB），有死线/取消时 8 扇区（粒度细）。
    // **内联而不抽函数**：抽成 `impl Iterator` 会让 `.text` 布局变化，
    // 实测那个变化触发了收尾路径的 `unexpected vector=13`（本轮踩过）。
    // **有死线或取消位时，段长必须是 1**（ADR-194 补记）：
    //
    // 第一版写 8，实测 `t_block_io_budget` 的「半途」与「取消」两格都变 false ——
    // 因为取消只在**段边界**检查，段长 8 意味着最坏要等 8 个扇区读完才停。
    // 而那两个判据要求的是「读了几扇区就停在第几扇区」。
    //
    // 合并只在**完全无界**时做：那时没有任何东西要求中途停。
    // 段长 = min(设备上限, 128)；有死线/取消时压到 1（见上面那条补记）。
    let dev_cap = disk.max_transfer_sectors().max(1).min(128);
    let cap: u32 = if budget.deadline == u64::MAX && !budget.has_cancel() {
        dev_cap
    } else {
        1
    };
    let mut done = 0u32;
    while done < n {
        let mut take = (n - done).min(cap);
        while take > 0 && lba.checked_add(u64::from(done) + u64::from(take)).is_none() {
            take -= 1;
        }
        if take == 0 {
            b.refused.fetch_add(1, Ordering::Relaxed);
            return Outcome { sectors_done: done, error: Some(BlockError::Refused) };
        }
        let at = lba + u64::from(done);
        if budget.cancel.load(Ordering::Relaxed) {
            b.cancels.fetch_add(1, Ordering::Relaxed);
            return Outcome { sectors_done: done, error: Some(BlockError::Refused) };
        }
        if bounded && (budget.clock)() >= budget.deadline {
            b.timeouts.fetch_add(1, Ordering::Relaxed);
            return Outcome { sectors_done: done, error: Some(BlockError::NotSettled) };
        }
        let off = done as usize * SECTOR_BYTES;
        let end = off + take as usize * SECTOR_BYTES;
        match disk.read_sectors(at, &mut dst[off..end]) {
            Ok(()) => {
                b.sectors_ok.fetch_add(take as u64, Ordering::Relaxed);
                done += take;
            }
            Err(_) if take > 1 => {
                // **段读失败时退回逐扇区**（ADR-194 补记）：
                //
                // 合并把「第 3 个扇区坏」变成「整段失败」⇒ `sectors_done` 语义变了。
                // 实测 `t_block_io_budget` 的「半途」那一格：期望 `sectors_done=2`，
                // 合并后拿到 0。
                //
                // 退回逐扇区重试这一段，保住原语义（代价只在**出错路径**上）。
                let mut k = 0u32;
                while k < take {
                    let so = off + k as usize * SECTOR_BYTES;
                    match disk.read_sectors(at + u64::from(k), &mut dst[so..so + SECTOR_BYTES]) {
                        Ok(()) => {
                            b.sectors_ok.fetch_add(1, Ordering::Relaxed);
                            done += 1;
                            k += 1;
                        }
                        Err(e2) => {
                            return Outcome { sectors_done: done, error: Some(e2) };
                        }
                    }
                }
            }
            Err(e) => return Outcome { sectors_done: done, error: Some(e) },
        }
    }
    Outcome { sectors_done: n, error: None }
}

const ASYNC_WRAP_WAIT_CYCLES: u64 = 1_000_000_000;

fn wait_async_segment(
    disk: &dyn AsyncBlock,
    request: RequestId,
    sectors: u32,
    dst: &mut [u8],
    budget: &Budget<'_>,
) -> Outcome {
    let bounded = budget.deadline != u64::MAX;
    let mut started = 0u64;
    loop {
        let now = if bounded { (budget.clock)() } else { u64::MAX };
        let _ = async_poll_at(disk, now);
        #[cfg(not(feature = "fault-block-wrap-take-any"))]
        let claim = async_take_completion_request(request);
        #[cfg(feature = "fault-block-wrap-take-any")]
        let claim = async_take_completion(request.target);
        let Some(mut claim) = claim else {
            if budget.cancel.load(Ordering::Relaxed) {
                return Outcome { sectors_done: 0, error: Some(BlockError::Refused) };
            }
            if bounded && (budget.clock)() >= budget.deadline {
                return Outcome { sectors_done: 0, error: Some(BlockError::NotSettled) };
            }
            if started == 0 {
                started = crate::tsc::now();
            } else if crate::tsc::now().wrapping_sub(started) >= ASYNC_WRAP_WAIT_CYCLES {
                return Outcome { sectors_done: 0, error: Some(BlockError::NotSettled) };
            }
            for _ in 0..64 {
                core::hint::spin_loop();
            }
            continue;
        };
        let landed = claim.sectors_done.min(sectors);
        let copied = if landed == 0 {
            Ok(())
        } else {
            async_copy_out(disk, &claim, &mut dst[..landed as usize * SECTOR_BYTES])
        };
        let released = async_release(disk, &mut claim);
        if let Err(error) = released {
            return Outcome { sectors_done: landed, error: Some(error) };
        }
        if let Err(error) = copied {
            return Outcome { sectors_done: landed, error: Some(error) };
        }
        return match claim.error {
            Some(error) => Outcome { sectors_done: landed, error: Some(error) },
            None if landed == sectors => Outcome { sectors_done: sectors, error: None },
            None => Outcome { sectors_done: landed, error: Some(BlockError::DeviceError) },
        };
    }
}

fn read_at_async(disk: &dyn Block, async_disk: &dyn AsyncBlock, lba: u64, dst: &mut [u8], budget: &Budget<'_>) -> Outcome {
    let b = bucket_of(disk.disk_key());
    b.requests.fetch_add(1, Ordering::Relaxed);
    if dst.is_empty() || dst.len() % SECTOR_BYTES != 0 {
        b.refused.fetch_add(1, Ordering::Relaxed);
        return Outcome { sectors_done: 0, error: Some(BlockError::Refused) };
    }
    let n = (dst.len() / SECTOR_BYTES) as u32;
    let bounded = budget.deadline != u64::MAX;
    let dev_cap = async_disk.max_transfer_sectors().max(1).min(128);
    let cap = if !bounded && !budget.has_cancel() { dev_cap } else { 1 };
    let target = TargetId(async_disk.adapter_id().0);
    let mut done = 0u32;
    while done < n {
        let mut take = (n - done).min(cap);
        while take > 0 && lba.checked_add(u64::from(done) + u64::from(take)).is_none() {
            take -= 1;
        }
        if take == 0 {
            b.refused.fetch_add(1, Ordering::Relaxed);
            return Outcome { sectors_done: done, error: Some(BlockError::Refused) };
        }
        let at = lba + u64::from(done);
        if budget.cancel.load(Ordering::Relaxed) {
            b.cancels.fetch_add(1, Ordering::Relaxed);
            return Outcome { sectors_done: done, error: Some(BlockError::Refused) };
        }
        if bounded && (budget.clock)() >= budget.deadline {
            b.timeouts.fetch_add(1, Ordering::Relaxed);
            return Outcome { sectors_done: done, error: Some(BlockError::NotSettled) };
        }
        let off = done as usize * SECTOR_BYTES;
        let mut request_sectors = take;
        let request = loop {
            match async_submit_deadline(async_disk, target, at, request_sectors, false, 0, budget.deadline, None) {
                Ok(request) => break request,
                Err(SubmitError::Block(BlockError::Refused)) if request_sectors > 1 => {
                    request_sectors = 1;
                }
                Err(SubmitError::Full) => {
                    b.timeouts.fetch_add(1, Ordering::Relaxed);
                    return Outcome { sectors_done: done, error: Some(BlockError::NotSettled) };
                }
                Err(SubmitError::Block(error)) => {
                    return Outcome { sectors_done: done, error: Some(error) };
                }
            }
        };
        let segment = wait_async_segment(async_disk, request, request_sectors, &mut dst[off..off + request_sectors as usize * SECTOR_BYTES], budget);
        if segment.sectors_done == 0 && segment.error == Some(BlockError::NotSettled) {
            b.timeouts.fetch_add(1, Ordering::Relaxed);
        }
        b.sectors_ok.fetch_add(u64::from(segment.sectors_done), Ordering::Relaxed);
        done += segment.sectors_done;
        if let Some(error) = segment.error {
            return Outcome { sectors_done: done, error: Some(error) };
        }
    }
    Outcome { sectors_done: n, error: None }
}

/// 既有调用点用的薄包装：真驱动走 AsyncBlock 等待，内存盘/旧测试盘保留同步回退。
/// 计数、取消、死线仍由请求层拥有；设备不确认取消时等待迟到真实完成，不提前还租约。
pub fn read_checked(
    disk: &dyn Block,
    lba: u64,
    dst: &mut [u8],
    budget: &Budget<'_>,
) -> Result<(), BlockError> {
    #[cfg(not(feature = "fault-block-wrap-sync"))]
    if let Some(async_disk) = disk.as_async() {
        return match read_at_async(disk, async_disk, lba, dst, budget).error {
            None => Ok(()),
            Some(error) => Err(error),
        };
    }
    match read_at(disk, lba, dst, budget).error {
        None => Ok(()),
        Some(error) => Err(error),
    }
}

// ---------------------------------------------------------------- ADR-214：请求队列

/// 队列容量（ADR-214）。
///
/// ## 为什么是 32
///
/// 每条 `Request` 约 40 字节 ⇒ 32 条 = **1.25 KiB**，进 `.bss` 可忽略。
///
/// 需求侧：一次文件读可能拆成十几条块请求（FAT 链跳转 + 目录项扫描），
/// 32 覆盖「一条路径解析」的量级。满了 `submit` 回 `None`（不静默丢弃）。
pub const QUEUE_MAX: usize = 32;
pub const ASYNC_MAX: usize = 32;

/// 一条待执行的请求（ADR-214）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub lba: u64,
    pub sectors: u32,
    /// 调用方的标识（回调时原样带回）。**不解释它的含义** —— 那是调用方的事。
    pub token: u64,
    /// 提交顺序（用于稳定排序：同 LBA 时保持提交序）。
    pub seq: u32,
}

/// 队列的执行结果（ADR-214）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrainReport {
    /// 实际下发的请求数（合并之后）。
    pub issued: u32,
    /// 合并掉了多少条（原始提交数 - issued）。
    pub merged: u32,
    /// 成功完成的扇区总数。
    pub sectors_ok: u64,
    /// 第一条失败的请求（`None` = 全成功）。
    pub failed_at: Option<u64>,
}

struct Queue {
    items: [Request; QUEUE_MAX],
    /// 已入队的条数（未排序）。
    len: usize,
    /// 提交序号（单调递增，用于稳定排序）。
    seq: u32,
    /// 累计统计（判据用）。
    submitted: u32,
    drained: u32,
    refused: u32,
    async_entries: [AsyncEntry; ASYNC_MAX],
    async_ready: [Completion; ASYNC_MAX],
    async_ready_len: usize,
    async_seq: u64,
    async_submitted: u32,
    async_completed: u32,
    async_cancelled: u32,
    async_duplicates: u32,
    async_timeouts: u32,
    async_late: u32,
}

const QUEUE_EMPTY: Queue = Queue {
    items: [Request { lba: 0, sectors: 0, token: 0, seq: 0 }; QUEUE_MAX],
    len: 0,
    seq: 0,
    submitted: 0,
    drained: 0,
    refused: 0,
    async_entries: [ASYNC_ENTRY_EMPTY; ASYNC_MAX],
    async_ready: [ASYNC_COMPLETION_EMPTY; ASYNC_MAX],
    async_ready_len: 0,
    async_seq: 0,
    async_submitted: 0,
    async_completed: 0,
    async_cancelled: 0,
    async_duplicates: 0,
    async_timeouts: 0,
    async_late: 0,
};

/// 两个批量池**共用同一把锁**（ADR-760 第四片）。
///
/// 为什么合并成一个结构而不是各配一把锁：它们原本就共用 `QUEUE_LOCK`（`RANK_BLOCK`）。
/// 拆成两把同 rank 的锁会让"某处同时看两池"变成同级嵌套 —— 那是锁序自检该报的形状；
/// 而保持一把锁则**锁粒度与语义一个字都没变**，只是数据从 `UnsafeCell` 挪进了锁里。
struct BlockQueues {
    /// 未分目标的提交队列（ADR-214）。
    q: Queue,
    /// 按目标分池的批量队列（ADR-251）。
    k: KeyedQueue,
}

const BLOCK_QUEUES_EMPTY: BlockQueues = BlockQueues { q: QUEUE_EMPTY, k: KeyedQueue::new() };

/// 两个队列与它们的锁**同体**：不拿 `RANK_BLOCK` 就碰不到任何一条 `Request`。
static QUEUES: crate::sync::IrqSpinLock<BlockQueues> =
    crate::sync::IrqSpinLock::new(crate::sync::RANK_BLOCK, BLOCK_QUEUES_EMPTY);

fn with_queue<R>(f: impl FnOnce(&mut Queue) -> R) -> R {
    let mut g = QUEUES.lock();
    f(&mut g.get().q)
}

static ASYNC_DRIVER_GATE: crate::sync::IrqSpinLock<()> =
    crate::sync::IrqSpinLock::new(crate::sync::RANK_BLOCK_DRIVER, ());

/// **提交一条请求**（ADR-214）。
///
/// 返回 `false` = 队列满（**不静默丢弃**，调用方必须处理）。
///
/// ## 为什么不在这里执行
///
/// 与 ADR-201 的定时器同一条纪律：**入队与执行分开**。
/// 入队要能在任何上下文（包括中断）里做；执行要碰设备。
pub fn submit(lba: u64, sectors: u32, token: u64) -> bool {
    if sectors == 0 {
        return false;
    }
    let mut g = QUEUES.lock();
    let q = &mut g.get().q;
    if q.len >= QUEUE_MAX {
        q.refused += 1;
        return false;
    }
    q.seq = q.seq.wrapping_add(1);
    q.items[q.len] = Request { lba, sectors, token, seq: q.seq };
    q.len += 1;
    q.submitted += 1;
    true
}

/// 队列里排着几条（判据用）。
pub fn pending() -> usize {
    let mut g = QUEUES.lock();
    g.get().q.len
}

/// `(提交, 执行, 拒收)` 累计（判据用）。
pub fn queue_stats() -> (u32, u32, u32) {
    let mut g = QUEUES.lock();
    let q = &g.get().q;
    (q.submitted, q.drained, q.refused)
}

/// 清空队列（判据用）。
pub fn queue_clear() {
    if crate::arch::x86_64::apic::in_isr() {
        return;
    }
    let _driver = ASYNC_DRIVER_GATE.lock();
    let mut g = QUEUES.lock();
    let q = &mut g.get().q;
    q.len = 0;
    q.seq = 0;
    q.submitted = 0;
    q.drained = 0;
    q.refused = 0;
    if q.async_entries.iter().all(|e| e.state == AsyncState::Empty) {
        q.async_entries = [ASYNC_ENTRY_EMPTY; ASYNC_MAX];
        q.async_ready = [ASYNC_COMPLETION_EMPTY; ASYNC_MAX];
        q.async_ready_len = 0;
        q.async_seq = 0;
        q.async_submitted = 0;
        q.async_completed = 0;
        q.async_cancelled = 0;
        q.async_duplicates = 0;
        q.async_timeouts = 0;
        q.async_late = 0;
    }
}

/// **把队列排序并合并相邻请求**（ADR-214）。
///
/// ## 排序：按 LBA 升序，同 LBA 按提交序
///
/// 这是**电梯算法的静态形态**：把「按提交顺序下发」换成「按盘上位置下发」，
/// 减少磁头/寻道来回（对 AHCI 是减少命令切换，对真盘是减少寻道）。
///
/// 同 LBA 按提交序保持**稳定**：判据要能预期输出。
///
/// ## 合并规则
///
/// 两条请求满足「前一条的末尾 == 后一条的开头」就合并成一条。
/// 合并后 `token` 取**前一条的** —— 这是有意的简化：一条合并请求只回调一次，
/// 用第一个提交者的 token。已写进未决 1。
fn sort_and_merge(items: &mut [Request], len: usize) -> usize {
    // 插入排序：len <= 32，且它**稳定**（同 LBA 保持提交序）。
    for i in 1..len {
        let key = items[i];
        let mut j = i;
        while j > 0 {
            let prev = items[j - 1];
            let swap = prev.lba > key.lba || (prev.lba == key.lba && prev.seq > key.seq);
            if !swap {
                break;
            }
            items[j] = items[j - 1];
            j -= 1;
        }
        items[j] = key;
    }
    // 合并相邻
    let mut out = 0usize;
    for i in 0..len {
        if out > 0 {
            let prev = items[out - 1];
            if let Some(end) = prev.lba.checked_add(u64::from(prev.sectors)) {
                if end == items[i].lba {
                    if let Some(sectors) = prev.sectors.checked_add(items[i].sectors) {
                        items[out - 1].sectors = sectors;
                        continue;
                    }
                }
            }
        }
        items[out] = items[i];
        out += 1;
    }
    out
}

#[cfg(feature = "handles")]
fn t_block_merge_overflow() -> bool {
    let mut items = [Request { lba: 0, sectors: 0, token: 0, seq: 0 }; 2];
    items[0] = Request { lba: 0, sectors: u32::MAX, token: 1, seq: 1 };
    items[1] = Request { lba: u32::MAX as u64, sectors: 1, token: 2, seq: 2 };
    let issued = sort_and_merge(&mut items, 2);
    let ok = issued == 2 && items[0].sectors == u32::MAX && items[1].sectors == 1;
    crate::log_info!("block-merge-overflow: 不合并={} 前请求完整={} 后请求完整={} ⇒ {}",
        issued == 2, items[0].sectors == u32::MAX, items[1].sectors == 1, ok);
    ok
}
#[cfg(feature = "handles")]
crate::ktest!(KT_BLOCK_MERGE_OVERFLOW, t_block_merge_overflow);

/// **执行整个队列**（ADR-214）。
///
/// 排序 → 合并 → 逐条调 `disk.read_sectors`（经 `read_at` 保留死线/取消语义）。
///
/// 返回执行报告；**第一条失败就停**（不继续发后面的，因为失败通常意味着盘没了）。
pub fn drain(disk: &dyn Block, budget: &Budget<'_>) -> DrainReport {
    let mut items = [Request { lba: 0, sectors: 0, token: 0, seq: 0 }; QUEUE_MAX];
    let len = {
        let mut g = QUEUES.lock();
        let q = &mut g.get().q;
        let n = q.len;
        items[..n].copy_from_slice(&q.items[..n]);
        q.len = 0;
        q.drained += 1;
        n
    };
    if len == 0 {
        return DrainReport { issued: 0, merged: 0, sectors_ok: 0, failed_at: None };
    }
    let issued = sort_and_merge(&mut items, len);
    let mut sectors_ok = 0u64;
    let mut failed_at = None;
    for i in 0..issued {
        let r = items[i];
        // 逐扇区读（保持 `read_at` 的死线/取消语义）
        let mut buf = [0u8; 512];
        let mut done = 0u32;
        while done < r.sectors {
            let out = read_at(disk, r.lba + u64::from(done), &mut buf, budget);
            if out.error.is_some() {
                sectors_ok += u64::from(done);
                failed_at = Some(r.token);
                break;
            }
            done += 1;
        }
        if failed_at.is_some() {
            break;
        }
        sectors_ok += u64::from(r.sectors);
    }
    DrainReport {
        issued: issued as u32,
        merged: (len - issued) as u32,
        sectors_ok,
        failed_at,
    }
}

// ---------------------------------------------------------------- ADR-251：按目标延迟完成

/// 调用方定义的块地址空间身份。DiskKey 只是统计桶，不能单独区分同口分区或多个 MemDisk。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetId(pub u64);

const EMPTY_REQUEST: Request = Request { lba: 0, sectors: 0, token: 0, seq: 0 };

#[derive(Clone, Copy)]
struct KeyedRequest {
    req: Request,
    target: TargetId,
}

const EMPTY_KEYED: KeyedRequest = KeyedRequest { req: EMPTY_REQUEST, target: TargetId(0) };

struct KeyedQueue {
    items: [KeyedRequest; QUEUE_MAX],
    len: usize,
    seq: u32,
    submitted: u32,
    drained: u32,
    refused: u32,
}

impl KeyedQueue {
    const fn new() -> Self {
        Self {
            items: [EMPTY_KEYED; QUEUE_MAX],
            len: 0,
            seq: 0,
            submitted: 0,
            drained: 0,
            refused: 0,
        }
    }
}

/// 按目标提交一条批量请求；只入队，不碰设备（ADR-251）。
pub fn submit_for(target: TargetId, lba: u64, sectors: u32, token: u64) -> bool {
    if sectors == 0 {
        return false;
    }
    let mut g = QUEUES.lock();
    let q = &mut g.get().k;
    if q.len >= QUEUE_MAX {
        q.refused += 1;
        return false;
    }
    q.seq = q.seq.wrapping_add(1);
    q.items[q.len] = KeyedRequest {
        req: Request { lba, sectors, token, seq: q.seq },
        target,
    };
    q.len += 1;
    q.submitted += 1;
    true
}

/// 该目标仍在队列里、尚未被 drain 摘出的请求数；不包含正在执行的快照。
pub fn pending_for(target: TargetId) -> usize {
    let mut g = QUEUES.lock();
    let q = &g.get().k;
    q.items[..q.len].iter().filter(|r| r.target == target).count()
}

/// 新批量池的 `(提交, drain调用次数, 拒收)` 累计；drained 含空调用。
pub fn disk_queue_stats() -> (u32, u32, u32) {
    let mut g = QUEUES.lock();
    let q = &g.get().k;
    (q.submitted, q.drained, q.refused)
}

/// 清掉该目标尚未摘出的请求，其他目标原样保留；不清累计统计。
pub fn queue_clear_for(target: TargetId) {
    let mut g = QUEUES.lock();
    let q = &mut g.get().k;
    let mut out = 0usize;
    for i in 0..q.len {
        let item = q.items[i];
        if item.target != target {
            q.items[out] = item;
            out += 1;
        }
    }
    q.len = out;
}

/// 清空新批量池与累计统计（判据用）。
pub fn disk_queue_clear() {
    let mut g = QUEUES.lock();
    let q = &mut g.get().k;
    q.len = 0;
    q.seq = 0;
    q.submitted = 0;
    q.drained = 0;
    q.refused = 0;
}

/// 只执行该目标的请求；target 必须唯一对应传入 disk 的地址空间。
pub fn drain_for(target: TargetId, disk: &dyn Block, budget: &Budget<'_>) -> DrainReport {
    let mut items = [EMPTY_REQUEST; QUEUE_MAX];
    let len = {
        let mut g = QUEUES.lock();
        let q = &mut g.get().k;
        let mut taken = 0usize;
        let mut kept = 0usize;
        for i in 0..q.len {
            let item = q.items[i];
            if item.target == target {
                items[taken] = item.req;
                taken += 1;
            } else {
                q.items[kept] = item;
                kept += 1;
            }
        }
        q.len = kept;
        q.drained += 1;
        taken
    };
    if len == 0 {
        return DrainReport { issued: 0, merged: 0, sectors_ok: 0, failed_at: None };
    }
    let issued = sort_and_merge(&mut items, len);
    let mut sectors_ok = 0u64;
    let mut failed_at = None;
    for i in 0..issued {
        let r = items[i];
        let mut done = 0u32;
        while done < r.sectors {
            let out = read_at(disk, r.lba + u64::from(done), &mut [0u8; SECTOR_BYTES], budget);
            if out.error.is_some() {
                sectors_ok += u64::from(done);
                failed_at = Some(r.token);
                break;
            }
            done += 1;
        }
        if failed_at.is_some() {
            break;
        }
        sectors_ok += u64::from(r.sectors);
    }
    DrainReport {
        issued: issued as u32,
        merged: (len - issued) as u32,
        sectors_ok,
        failed_at,
    }
}

// ---------------------------------------------------------------- ADR-259：真异步核心

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId {
    pub adapter: AdapterId,
    pub target: TargetId,
    pub seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    pub request: RequestId,
    pub token: u64,
    pub lease: IoLease,
    pub sectors: u32,
    pub sectors_done: u32,
    pub error: Option<BlockError>,
}

pub struct LeaseClaim {
    completion: Completion,
    released: bool,
}

impl core::ops::Deref for LeaseClaim {
    type Target = Completion;
    fn deref(&self) -> &Self::Target {
        &self.completion
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitError {
    Full,
    Block(BlockError),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AsyncState {
    Empty,
    Submitting,
    InFlight,
    TimedOut,
    Ready,
}

#[derive(Clone, Copy)]
struct AsyncEntry {
    state: AsyncState,
    adapter: AdapterId,
    target: TargetId,
    seq: u64,
    local_id: u64,
    lease: IoLease,
    sectors: u32,
    deadline: u64,
    token: u64,
}

const ASYNC_ENTRY_EMPTY: AsyncEntry = AsyncEntry {
    state: AsyncState::Empty,
    adapter: AdapterId(0),
    target: TargetId(0),
    seq: 0,
    local_id: 0,
    lease: IoLease(0),
    sectors: 0,
    deadline: u64::MAX,
    token: 0,
};

const ASYNC_COMPLETION_EMPTY: Completion = Completion {
    request: RequestId { adapter: AdapterId(0), target: TargetId(0), seq: 0 },
    token: 0,
    lease: IoLease(0),
    sectors: 0,
    sectors_done: 0,
    error: None,
};

pub fn async_submit(
    disk: &dyn AsyncBlock,
    target: TargetId,
    lba: u64,
    sectors: u32,
    write: bool,
    token: u64,
    src: Option<&[u8]>,
) -> Result<RequestId, SubmitError> {
    async_submit_deadline(disk, target, lba, sectors, write, token, u64::MAX, src)
}

pub fn async_submit_deadline(
    disk: &dyn AsyncBlock,
    target: TargetId,
    lba: u64,
    sectors: u32,
    write: bool,
    token: u64,
    deadline: u64,
    src: Option<&[u8]>,
) -> Result<RequestId, SubmitError> {
    if crate::arch::x86_64::apic::in_isr() {
        return Err(SubmitError::Block(BlockError::Refused));
    }
    let _driver = ASYNC_DRIVER_GATE.lock();
    let adapter = disk.adapter_id();
    if sectors == 0 || (write && src.is_none()) || (!write && src.is_some()) {
        return Err(SubmitError::Block(BlockError::Refused));
    }
    let want = sectors.checked_mul(SECTOR_BYTES as u32).ok_or(SubmitError::Block(BlockError::Refused))? as usize;
    if write && src.is_some_and(|src| src.len() != want) {
        return Err(SubmitError::Block(BlockError::Refused));
    }
    let lease = disk.alloc_lease(sectors).map_err(SubmitError::Block)?;
    if let Some(src) = src {
        if let Err(e) = disk.copy_in(lease, src) {
            let _ = disk.release_lease(lease);
            return Err(SubmitError::Block(e));
        }
    }
    let reserved = with_queue(|q| {
        let slot = q.async_entries.iter().position(|e| e.state == AsyncState::Empty)?;
        q.async_seq = q.async_seq.wrapping_add(1);
        let seq = q.async_seq;
        q.async_entries[slot] = AsyncEntry {
            state: AsyncState::Submitting,
            adapter,
            target,
            seq,
            local_id: 0,
            lease,
            sectors,
            deadline,
            token,
        };
        Some((slot, seq))
    });
    let Some((slot, seq)) = reserved else {
        let _ = disk.release_lease(lease);
        return Err(SubmitError::Full);
    };
    let request = IoRequest { lba, sectors, token, write };
    match disk.submit(request, lease) {
        Ok(local_id) => {
            with_queue(|q| {
                q.async_entries[slot].state = AsyncState::InFlight;
                q.async_entries[slot].local_id = local_id;
                q.async_submitted += 1;
            });
            #[cfg(feature = "fault-async-early-release")]
            let _ = disk.release_lease(lease);
            Ok(RequestId { adapter, target, seq })
        }
        Err(e) => {
            with_queue(|q| q.async_entries[slot] = ASYNC_ENTRY_EMPTY);
            let _ = disk.release_lease(lease);
            Err(SubmitError::Block(e))
        }
    }
}

fn ready_async(q: &mut Queue, slot: usize, sectors_done: u32, error: Option<BlockError>) -> bool {
    if q.async_ready_len >= ASYNC_MAX {
        return false;
    }
    let entry = q.async_entries[slot];
    q.async_ready[q.async_ready_len] = Completion {
        request: RequestId { adapter: entry.adapter, target: entry.target, seq: entry.seq },
        token: entry.token,
        lease: entry.lease,
        sectors: entry.sectors,
        sectors_done,
        error,
    };
    q.async_ready_len += 1;
    q.async_entries[slot].state = AsyncState::Ready;
    true
}

fn adapter_matches_id(actual: AdapterId, expected: AdapterId) -> bool {
    #[cfg(not(feature = "fault-async-skip-adapter-check"))]
    {
        actual == expected
    }
    #[cfg(feature = "fault-async-skip-adapter-check")]
    {
        let _ = (actual, expected);
        true
    }
}

pub fn async_poll(disk: &dyn AsyncBlock) -> usize {
    async_poll_at(disk, u64::MAX)
}

pub fn async_poll_at(disk: &dyn AsyncBlock, now: u64) -> usize {
    if crate::arch::x86_64::apic::in_isr() {
        return 0;
    }
    let _driver = ASYNC_DRIVER_GATE.lock();
    let adapter = disk.adapter_id();
    #[cfg(feature = "fault-async-gate-reenter")]
    let _bad = ASYNC_DRIVER_GATE.lock();
    let mut expired = 0usize;
    #[cfg(not(feature = "fault-async-no-timeout"))]
    let scan = if now == u64::MAX { 0 } else { ASYNC_MAX };
    #[cfg(feature = "fault-async-no-timeout")]
    let scan = 0;
    #[cfg(not(feature = "fault-async-no-timeout"))]
    for slot in 0..scan {
        let pending = with_queue(|q| {
            let e = q.async_entries[slot];
            if adapter_matches_id(e.adapter, adapter)
                && matches!(e.state, AsyncState::InFlight | AsyncState::TimedOut)
                && e.deadline != u64::MAX && now != u64::MAX && now >= e.deadline
            {
                Some((e.local_id, e.state, e.target))
            } else {
                None
            }
        });
        let Some((local_id, state, _entry_target)) = pending else { continue };
        if disk.cancel(local_id) == CancelResult::Cancelled {
            let queued = with_queue(|q| {
                if !matches!(q.async_entries[slot].state, AsyncState::InFlight | AsyncState::TimedOut) {
                    return false;
                }
                let _token = q.async_entries[slot].token;
                let ok = ready_async(q, slot, 0, Some(BlockError::NotSettled));
                if ok {
                    q.async_completed += 1;
                    q.async_timeouts += 1;
                    #[cfg(all(feature = "block-notify", not(feature = "fault-notify-drop-wire")))]
                    let _ = crate::filesystem::block_notify::publish(
                        _token, _entry_target.0, 0, Some(BlockError::NotSettled), [0; 16],
                    );
                }
                ok
            });
            if queued { expired += 1; }
        } else if state == AsyncState::InFlight {
            with_queue(|q| {
                if q.async_entries[slot].state == AsyncState::InFlight {
                    q.async_entries[slot].state = AsyncState::TimedOut;
                }
            });
        }
    }
    let mut done = [IoCompletion { local_id: 0, sectors_done: 0, error: None }; ASYNC_MAX];
    let n = disk.reap(&mut done).min(ASYNC_MAX);
    with_queue(|q| {
        let mut accepted = expired;
        for item in &done[..n] {
            let Some(slot) = q.async_entries.iter().position(|e| {
                adapter_matches_id(e.adapter, adapter) && matches!(e.state, AsyncState::InFlight | AsyncState::TimedOut)
                    && e.local_id == item.local_id
            }) else {
                q.async_duplicates += 1;
                continue;
            };
            let was_late = q.async_entries[slot].state == AsyncState::TimedOut;
            let entry = q.async_entries[slot];
            #[cfg(not(feature = "fault-async-drop-token"))]
            let token = entry.token;
            #[cfg(feature = "fault-async-drop-token")]
            let token = 0;
            q.async_entries[slot].token = token;
            if !ready_async(q, slot, item.sectors_done, item.error) {
                q.async_duplicates += 1;
                continue;
            }
            q.async_completed += 1;
            #[cfg(not(feature = "fault-async-drop-late"))]
            if was_late { q.async_late += 1; }
            #[cfg(all(feature = "block-notify", not(feature = "fault-notify-drop-wire")))]
            let _ = crate::filesystem::block_notify::publish(
                token, entry.target.0, item.sectors_done, item.error, [0; 16],
            );
            accepted += 1;
            #[cfg(feature = "fault-async-duplicate-complete")]
            if q.async_ready_len < ASYNC_MAX {
                q.async_ready[q.async_ready_len] = q.async_ready[q.async_ready_len - 1];
                q.async_ready_len += 1;
                q.async_completed += 1;
                accepted += 1;
            }
        }
        accepted
    })
}

pub fn async_take_completion(target: TargetId) -> Option<LeaseClaim> {
    if crate::arch::x86_64::apic::in_isr() {
        return None;
    }
    with_queue(|q| {
        #[cfg(feature = "fault-async-gate-order")]
        let _bad = ASYNC_DRIVER_GATE.lock();
        let pos = q.async_ready[..q.async_ready_len].iter().position(|c| c.request.target == target)?;
        let completion = q.async_ready[pos];
        q.async_ready[pos] = q.async_ready[q.async_ready_len - 1];
        q.async_ready_len -= 1;
        if let Some(slot) = q.async_entries.iter().position(|e| {
            e.target == target && e.seq == completion.request.seq && e.state == AsyncState::Ready
        }) {
            q.async_entries[slot] = ASYNC_ENTRY_EMPTY;
        }
        Some(LeaseClaim { completion, released: false })
    })
}

pub(crate) fn async_take_completion_request(request: RequestId) -> Option<LeaseClaim> {
    if crate::arch::x86_64::apic::in_isr() {
        return None;
    }
    with_queue(|q| {
        let pos = q.async_ready[..q.async_ready_len].iter().position(|completion| completion.request == request)?;
        let completion = q.async_ready[pos];
        q.async_ready[pos] = q.async_ready[q.async_ready_len - 1];
        q.async_ready_len -= 1;
        if let Some(slot) = q.async_entries.iter().position(|entry| {
            entry.adapter == request.adapter && entry.target == request.target
                && entry.seq == request.seq && entry.state == AsyncState::Ready
        }) {
            q.async_entries[slot] = ASYNC_ENTRY_EMPTY;
        }
        Some(LeaseClaim { completion, released: false })
    })
}

pub fn async_copy_out(disk: &dyn AsyncBlock, claim: &LeaseClaim, dst: &mut [u8]) -> Result<(), BlockError> {
    if crate::arch::x86_64::apic::in_isr() || claim.released {
        return Err(BlockError::Refused);
    }
    #[cfg(not(feature = "fault-async-skip-adapter-check"))]
    if disk.adapter_id() != claim.request.adapter {
        return Err(BlockError::Refused);
    }
    let cap = claim.sectors.checked_mul(SECTOR_BYTES as u32).ok_or(BlockError::Refused)? as usize;
    if dst.len() > cap {
        return Err(BlockError::Refused);
    }
    let _driver = ASYNC_DRIVER_GATE.lock();
    disk.copy_out(claim.lease, dst)
}

pub fn async_release(disk: &dyn AsyncBlock, claim: &mut LeaseClaim) -> Result<(), BlockError> {
    if crate::arch::x86_64::apic::in_isr() || claim.released {
        return Err(BlockError::Refused);
    }
    #[cfg(not(feature = "fault-async-skip-adapter-check"))]
    if disk.adapter_id() != claim.request.adapter {
        return Err(BlockError::Refused);
    }
    let _driver = ASYNC_DRIVER_GATE.lock();
    disk.release_lease(claim.lease)?;
    claim.released = true;
    Ok(())
}

pub fn async_cancel(disk: &dyn AsyncBlock, request: RequestId) -> CancelResult {
    if crate::arch::x86_64::apic::in_isr() {
        return CancelResult::InFlight;
    }
    let _driver = ASYNC_DRIVER_GATE.lock();
    let plan: Result<(u64, IoLease), CancelResult> = with_queue(|q| {
        let e = q.async_entries.iter().find(|e| {
            e.adapter == disk.adapter_id() && e.target == request.target && e.seq == request.seq && e.state != AsyncState::Empty
        }).ok_or(CancelResult::NotFound)?;
        match e.state {
            AsyncState::Ready => Err(CancelResult::Completed),
            AsyncState::Submitting => Err(CancelResult::InFlight),
            AsyncState::InFlight | AsyncState::TimedOut => Ok((e.local_id, e.lease)),
            AsyncState::Empty => unreachable!(),
        }
    });
    let (local_id, lease) = match plan {
        Ok(v) => v,
        Err(e) => return e,
    };
    match disk.cancel(local_id) {
        CancelResult::Cancelled => {
            let (release, result) = with_queue(|q| {
                if let Some(slot) = q.async_entries.iter().position(|e| {
                    e.adapter == disk.adapter_id() && e.target == request.target && e.seq == request.seq && e.state != AsyncState::Empty
                }) {
                    if q.async_entries[slot].state == AsyncState::Ready {
                        (false, CancelResult::Completed)
                    } else {
                        q.async_entries[slot] = ASYNC_ENTRY_EMPTY;
                        q.async_cancelled += 1;
                        (true, CancelResult::Cancelled)
                    }
                } else {
                    (true, CancelResult::Cancelled)
                }
            });
            if release {
                let _ = disk.release_lease(lease);
            }
            result
        }
        other => other,
    }
}

pub fn async_pending(target: TargetId) -> usize {
    if crate::arch::x86_64::apic::in_isr() {
        return 0;
    }
    with_queue(|q| q.async_entries.iter().filter(|e| e.target == target && e.state != AsyncState::Empty).count())
}

pub fn async_stats() -> (u32, u32, u32, u32, usize, usize, u32, u32) {
    if crate::arch::x86_64::apic::in_isr() {
        return (0, 0, 0, 0, 0, 0, 0, 0);
    }
    with_queue(|q| (
        q.async_submitted,
        q.async_completed,
        q.async_cancelled,
        q.async_duplicates,
        q.async_entries.iter().filter(|e| e.state != AsyncState::Empty).count(),
        q.async_ready_len,
        q.async_timeouts,
        q.async_late,
    ))
}
