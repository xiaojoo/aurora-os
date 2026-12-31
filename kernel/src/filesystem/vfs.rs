//! 文件系统对下只要一样东西：**按扇区读**。
//!
//! 为什么是 trait 而不是直接叫 `ahci::read_bytes`：同一个解析器要能对着 AHCI 的第二块盘、
//! virtio-blk，以及**内存里的夹具镜像**跑同一套判据。第三条尤其关键——没有它，
//! "解析器对不对"只能靠真盘上的真文件验证，而那次失败没法区分是解析错还是传输错。
//! 今天有三个实现：`AhciDisk`（真控制器，两块卷挂在两个口）、`VirtioDisk`（单设备
//! virtio-blk，AGENTS 缺口 4 的第一格）与 `MemDisk`（内存里那块 11,264 字节的合成卷）。
//! 第二个 virtio 设备仍要先把 `virtio::DEV` 从单设备静态改成按 BDF 的表（ADR-110 决策 3
//! 的 110-b），那一刀会动到已绿的第 22/33 行与 MSI-X 变体，不在这里顺带做。
//!
//! 三个互相作证的实现之外还有两台仪器：宿主机 `tools/aurora.py` 用 Python 把同一块卷再解析一遍，
//! 以及造夹具的 `mtools`（`minfo` 的原文记在 BACKLOG 78）。

use crate::ahci::{self, AhciError, AhciIoCompletion};
use crate::virtio;

/// 块设备的一次读失败。**每一格一个成因**，不许合并——合并之后"设备没接走这条命令"和
/// "上层参数写错"会长成同一个数，而那正是最该分开的两种。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockError {
    /// 控制器、端口或句柄根本不在位：这一次读没发出去
    NoDevice,
    /// 写了 `PxCI` 读回来是 0：设备没把命令接走
    NotIssued,
    /// 命令被接走但没在完成时限内落定（`wait_settled` 那一族超时）
    NotSettled,
    /// 设备正常完成了，但状态里带着错
    DeviceError,
    /// §8.2 的隔离把这个端口摘线了：命令没有下发
    Quarantined,
    /// 参数形状被拒（长度不是整扇区、扇区数超过环形缓冲容量、句柄层拒绝）
    Refused,
    /// 分区视图里越过了 GPT 给的那个区间（S2b）。**与 `Refused` 分开**：
    /// 一个是"这次请求的形状不对"，一个是"请求的形状对但要读的字节不属于这个分区"。
    /// 合成一个码，负样本就再也分不开"越界被拒"与"长度不是整扇区被拒"。
    BeyondPartition,
}

/// 一个分区在整盘上的区间，两端都是**整盘 LBA**、含末扇区。
/// 来源只有一个：GPT 条目（`gpt::Entry` 的 `first_lba`/`last_lba`）。
/// **这不是块层新开的容量账**：`Block` 那条"越过盘末尾由设备自己报"的承诺不变，
/// 这里判的是"这个分区到哪儿为止"，而那个界是分区表说的，不是块层猜的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Partition {
    pub base: u64,
    pub last: u64,
}

impl Partition {
    /// 区间里的扇区数。`last < base` ⇒ 0（空区间，任何读都该被拒，而不是绕回整盘）。
    pub fn sectors(&self) -> u64 {
        self.last.checked_sub(self.base).map_or(0, |d| d + 1)
    }
}

/// 分区视图：把"分区内 LBA"翻成"整盘 LBA"，**翻之前**按 GPT 给的区间判越界。
///
/// 为什么是包装而不是给 `Volume::mount` 加一个 base 参数：ADR-078 决定"分区能力与 mount
/// 语义分离"，`mount` 认的一直是"这块 Block 的 LBA0 就是引导扇区"。偏移只活在这一层，
/// 于是 FAT12/16/32 那三族解析、游标、走链**一个字都不用改**，两块 superfloppy 真卷的
/// 读数也天然逐字不动（它们走的是 `AhciDisk`/`MemDisk`，根本不经过这里）。
pub struct PartitionView<'a> {
    pub inner: &'a dyn Block,
    pub part: Partition,
}

impl Block for PartitionView<'_> {
    fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
        if dst.is_empty() || dst.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        let n = (dst.len() / SECTOR_BYTES) as u64;
        // 越界必须在**翻译之前**拒。交给 inner 去拒的话，`base + lba` 已经落到下一个分区
        // 或整盘末尾：那可能是"读成功但读到别人的字节"，判据就分不开"拒了"与"读错了"。
        let end = lba.checked_add(n).ok_or(BlockError::BeyondPartition)?;
        if end > self.part.sectors() {
            return Err(BlockError::BeyondPartition);
        }
        let abs = self.part.base.checked_add(lba).ok_or(BlockError::BeyondPartition)?;
        self.inner.read_sectors(abs, dst)
    }

    fn ensure_readable(&self) -> Result<(), BlockError> {
        if self.part.last < self.part.base {
            return Err(BlockError::BeyondPartition);
        }
        self.inner.ensure_readable()
    }

    fn flush(&self) -> Result<(), BlockError> {
        self.inner.flush()
    }

    /// 分区不是一台盘：身份原样取内层（ADR-113）。同一个口上的两个分区落同一桶。
    fn disk_key(&self) -> DiskKey {
        self.inner.disk_key()
    }

    /// 写走**同一套**越界判据（ADR-111 决策 2）：翻译之前拒，否则写会落到下一个分区，
    /// 而"写成功但写到别人家"比"被拒"难看得多。
    fn write_sectors(&self, lba: u64, src: &[u8]) -> Result<(), BlockError> {
        if src.is_empty() || src.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        let n = (src.len() / SECTOR_BYTES) as u64;
        let end = lba.checked_add(n).ok_or(BlockError::BeyondPartition)?;
        if end > self.part.sectors() {
            return Err(BlockError::BeyondPartition);
        }
        let abs = self.part.base.checked_add(lba).ok_or(BlockError::BeyondPartition)?;
        self.inner.write_sectors(abs, src)
    }

    #[cfg(any(feature = "fs-rw", feature = "fs-ro"))]
    fn read_modify_write(&self, lba: u64, offset: usize, src: &[u8]) -> Result<(), BlockError> {
        if src.is_empty() || offset >= SECTOR_BYTES || src.len() > SECTOR_BYTES - offset {
            return Err(BlockError::Refused);
        }
        if lba >= self.part.sectors() {
            return Err(BlockError::BeyondPartition);
        }
        let abs = self.part.base.checked_add(lba).ok_or(BlockError::BeyondPartition)?;
        self.inner.read_modify_write(abs, offset, src)
    }

    /// 分区视图把区间折进缓存身份，避免同一物理盘上同 BPB 几何的两个分区串缓存（ADR-883）。
    fn volume_cache_salt(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for value in [self.part.base, self.part.last] {
            for b in value.to_le_bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        h | 1
    }
}

impl BlockError {
    pub fn tag(self) -> &'static str {
        match self {
            BlockError::NoDevice => "无设备",
            BlockError::NotIssued => "未接走",
            BlockError::NotSettled => "未落定",
            BlockError::DeviceError => "设备报错",
            BlockError::Quarantined => "已隔离",
            BlockError::Refused => "参数被拒",
            BlockError::BeyondPartition => "越出分区",
        }
    }
}

/// 块层唯一承诺的扇区大小。`fat32` 用的是同一个常数，不是"看起来一样的第二个 512"。
pub const SECTOR_BYTES: usize = 512;

/// 一次能读多少字节由调用方给的缓冲区决定，所以这里只承诺"读完这些扇区"。
/// 一台块设备的身份（ADR-113）。只用于请求层分桶：`block_io` 的五计数按它各记一份。
///
/// 不是句柄/分区身份：`PartitionView` 会把内层盘的身份原样透上来——"同一个口上的两个分区"
/// 仍算同一台盘（分区级配额是另一件事）。夹具盘（`MemDisk`、ktest 的盘）不各造身份，
/// 落进 `Unknown` 一桶就够定位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskKey {
    Unknown,
    Ahci(u8),
    Virtio(u8),
    /// NVMe（ADR-169）。槽号恒 0：今天只支持单台，表化留给需要时。
    Nvme(u8),
    Mem,
}

pub trait Block {
    /// 从 `lba` 开始读 `dst.len() / 512` 个扇区填进 `dst`。
    /// 长度必须是 512 的整数倍且不为 0——不是的话返回 `Refused`，不许静默截断。
    ///
    /// 越过盘末尾不单独设一种错误：那是设备自己报的（`DeviceError`），块层不维护第二份容量账。
    fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError>;

    /// 从 `lba` 起写 `src.len() / 512` 个扇区。形状与读一样：空/非整扇区 ⇒ `Refused`。
    ///
    /// **默认实现是拒绝**（ADR-111 决策 2）：只读实现（`MemDisk`、ktest 的 `TestDisk`）
    /// 不需要为"我不支持写"说任何话，而"忘了实现写"会表现成 `Refused` 而不是静默成功。
    fn write_sectors(&self, lba: u64, src: &[u8]) -> Result<(), BlockError> {
        let _ = (lba, src);
        Err(BlockError::Refused)
    }

    /// 把此前写命令的完成状态推进到设备可报告持久化的点。
    /// 默认没有持久化保证，返回 `NotSettled`；只有真实实现 flush 的设备才能用于 AuroraFS root 发布。
    fn flush(&self) -> Result<(), BlockError> {
        Err(BlockError::NotSettled)
    }

    /// 原子完成一个扇区内的读-改-写；默认拒绝，避免驱动静默退回有竞态的两次调用。
    #[cfg(any(feature = "fs-rw", feature = "fs-ro"))]
    fn read_modify_write(&self, lba: u64, offset: usize, src: &[u8]) -> Result<(), BlockError> {
        let _ = (lba, offset, src);
        Err(BlockError::Refused)
    }

    /// 缓存命中前也必须过的设备健康闸；默认实现没有额外隔离状态。
    fn ensure_readable(&self) -> Result<(), BlockError> {
        Ok(())
    }

    /// 请求层给这台盘分桶用的身份（ADR-113）。默认"未知"：
    /// 新增一个夹具/测试盘不必为了编译去编一个假身份，而真驱动一律覆写它。
    fn disk_key(&self) -> DiskKey {
        DiskKey::Unknown
    }

    /// 卷与目录项缓存身份使用的视图盐（与物理 I/O 分桶 `disk_key` 正交，ADR-883）。
    ///
    /// 默认 0：整盘实现不覆写，`volume_fingerprint` 与 `dentry_vol_id` 输出逐位不变。
    /// 只参与内存缓存键计算，禁止在这里发起块 I/O（ADR-221 锁序纪律）。
    fn volume_cache_salt(&self) -> u64 {
        0
    }

    /// **一次传输最多几个扇区**（ADR-194 补记）。
    ///
    /// 默认 **1 = 不可合并**：
    ///
    /// - 测试盘（`TestDisk`/`BudgetDisk`）按**调用序号**造失败（`fail_at`），
    ///   合并会让调用序号对不上 ⇒ 那些判据失效（实测 `t_block_io_budget` 半途/计数两格红）。
    /// - 夹具盘（`MemDisk`）没必要合并（内存拷贝，没有命令开销）。
    ///
    /// 真驱动覆写成设备的上限（AHCI 是 928，这里取 128 留余量）。
    fn max_transfer_sectors(&self) -> u32 {
        1
    }

    /// 真驱动给出异步视图；内存盘/旧测试盘默认没有，请求层保留同步回退。
    fn as_async(&self) -> Option<&dyn AsyncBlock> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoLease(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoRequest {
    pub lba: u64,
    pub sectors: u32,
    pub token: u64,
    pub write: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoCompletion {
    pub local_id: u64,
    pub sectors_done: u32,
    pub error: Option<BlockError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelResult {
    Cancelled,
    InFlight,
    NotFound,
    Completed,
}

/// 驱动适配器：`submit` 返回的 local_id 必须单调且不复用；`reap/cancel/submit` 由 block_io 的驱动门闩串行化。
/// `submit` 的 `Err` 只表示确定未发射、租约仍归调用方；发射后不确定错误必须返回 `Ok(local_id)`，
/// 由 `reap` 在真实完成上交付原始错误与真实 `sectors_done`，不能提前释放仍可能被设备写入的 DMA。
pub trait AsyncBlock {
    fn adapter_id(&self) -> AdapterId;
    fn alloc_lease(&self, sectors: u32) -> Result<IoLease, BlockError>;
    fn copy_in(&self, lease: IoLease, src: &[u8]) -> Result<(), BlockError>;
    fn copy_out(&self, lease: IoLease, dst: &mut [u8]) -> Result<(), BlockError>;
    fn submit(&self, request: IoRequest, lease: IoLease) -> Result<u64, BlockError>;
    fn reap(&self, out: &mut [IoCompletion]) -> usize;
    fn cancel(&self, local_id: u64) -> CancelResult;
    fn release_lease(&self, lease: IoLease) -> Result<(), BlockError>;
    fn max_transfer_sectors(&self) -> u32 {
        1
    }
}

/// 打开一个文件要交回来的东西：大小、起始簇，以及**扫描的覆盖面**。
///
/// `entries_seen` 与 `lfn_entries` 不是装饰：前者证明扫描真的走过了若干条目录项而不是
/// "第一条就命中"（后者在别的夹具上会假绿），后者是"长名今天没实现"这件事的现场计数——
/// 判据要求它为 0，等于要求这条判据跑在真被实现的那条路上。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStat {
    pub size: u32,
    pub first_cluster: u32,
    pub entries_seen: u32,
    pub lfn_entries: u32,
}

/// `Block` 的唯一生产实现：AHCI 上的第 `port` 号口。
///
/// 适配器放在这一侧而不是 `ahci.rs` 里，是因为依赖方向只有一条：文件系统压在块设备上面。
/// 让驱动去 `impl` 文件系统的 trait，就把这条边反过来了。
#[derive(Debug, Clone, Copy)]
pub struct AhciDisk {
    pub port: u8,
}

/// Live-iso 内嵌只读根：仅 `live-iso` 档存在。口 5 是该档的运行期根
/// （`fs_open::PORT`），没有 AHCI 盘时由它从 `.rodata` 提供 FAT32 字节。
#[cfg(feature = "live-iso")]
pub const LIVE_ROOT_IMG: &[u8] = include_bytes!("../../fixtures/live-root.fat");

/// 口上是否真有一块在位的 SATA 盘。读的是 `PxSSTS/PxSIG` 只读寄存器，
/// 不发任何命令：没插盘的口如果直接下发 READ DMA，会卡在完成超时里把整个 6 号调用拖住。
fn ahci_port_online(port: u8) -> bool {
    matches!(ahci::read_port(port), Ok(p) if p.is_sata_disk())
}

impl Block for AhciDisk {
    fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
        if dst.is_empty() || dst.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        #[cfg(feature = "live-iso")]
        if self.port == 5 && !ahci_port_online(5) {
            let start = (lba as usize).checked_mul(SECTOR_BYTES).ok_or(BlockError::Refused)?;
            let end = start.checked_add(dst.len()).ok_or(BlockError::Refused)?;
            if end > LIVE_ROOT_IMG.len() {
                return Err(BlockError::Refused);
            }
            dst.copy_from_slice(&LIVE_ROOT_IMG[start..end]);
            return Ok(());
        }
        if !ahci_port_online(self.port) {
            return Err(BlockError::NoDevice);
        }
        for (i, chunk) in dst.chunks_mut(SECTOR_BYTES).enumerate() {
            // `Xfer` 里的取证读数（完成状态、内容哈希）在这一层被丢掉：上层要的是字节本身。
            // 丢掉的是**这一层用不上的读数**，成因仍从 `Err` 一路带上去。
            ahci::read_bytes(self.port, lba + i as u64, chunk).map_err(block_err)?;
        }
        Ok(())
    }

    fn write_sectors(&self, lba: u64, src: &[u8]) -> Result<(), BlockError> {
        if src.is_empty() || src.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        #[cfg(feature = "live-iso")]
        if self.port == 5 {
            return Err(BlockError::Refused);
        }
        if !ahci_port_online(self.port) {
            return Err(BlockError::NoDevice);
        }
        for (i, chunk) in src.chunks(SECTOR_BYTES).enumerate() {
            // 与读同构：取证读数留在驱动里，成因从 `Err` 一路上来。
            ahci::write_bytes(self.port, lba + i as u64, chunk).map_err(block_err)?;
        }
        Ok(())
    }

    fn flush(&self) -> Result<(), BlockError> {
        #[cfg(feature = "live-iso")]
        if self.port == 5 {
            return Ok(());
        }
        if !ahci_port_online(self.port) {
            return Err(BlockError::NoDevice);
        }
        ahci::flush(self.port).map_err(block_err)
    }

    #[cfg(feature = "fs-rw")]
    fn read_modify_write(&self, lba: u64, offset: usize, src: &[u8]) -> Result<(), BlockError> {
        if src.is_empty() || offset >= SECTOR_BYTES || src.len() > SECTOR_BYTES - offset {
            return Err(BlockError::Refused);
        }
        if !ahci_port_online(self.port) {
            return Err(BlockError::NoDevice);
        }
        ahci::read_modify_write(self.port, lba, offset, src).map(|_| ()).map_err(block_err)
    }

    fn ensure_readable(&self) -> Result<(), BlockError> {
        #[cfg(feature = "live-iso")]
        if self.port == 5 {
            return Ok(());
        }
        if !ahci_port_online(self.port) {
            return Err(BlockError::NoDevice);
        }
        if ahci::state(self.port) == ahci::State::Quarantined
            || ahci::async_stats().is_some_and(|s| s.poisoned)
        {
            Err(BlockError::Quarantined)
        } else {
            Ok(())
        }
    }

    fn disk_key(&self) -> DiskKey {
        #[cfg(feature = "live-iso")]
        if self.port == 5 {
            return DiskKey::Mem;
        }
        DiskKey::Ahci(self.port)
    }
    /// 真驱动可以合并（ADR-194 补记）：128 扇区留足余量。
    fn max_transfer_sectors(&self) -> u32 {
        128
    }

    fn as_async(&self) -> Option<&dyn AsyncBlock> {
        #[cfg(feature = "live-iso")]
        if self.port == 5 {
            return None;
        }
        // 空口不走异步队列：否则会先提交一条没人接的 READ DMA 再等死线。
        // 回落到同步路径，由 read_sectors 的 NoDevice 闸立即返回。
        if !ahci_port_online(self.port) {
            return None;
        }
        Some(self)
    }
}

impl AsyncBlock for AhciDisk {
    fn adapter_id(&self) -> AdapterId {
        // 端口号稳定映射到独立命名空间，不与 virtio 的 0x5600_0000 冲突。
        AdapterId(0x4100_0000 | u64::from(self.port))
    }

    fn alloc_lease(&self, sectors: u32) -> Result<IoLease, BlockError> {
        if !ahci_port_online(self.port) {
            return Err(BlockError::NoDevice);
        }
        ahci::async_alloc_lease(self.port, sectors).map(IoLease).map_err(block_err)
    }

    fn copy_in(&self, lease: IoLease, src: &[u8]) -> Result<(), BlockError> {
        ahci::async_copy_in(self.port, lease.0, src).map_err(block_err)
    }

    fn copy_out(&self, lease: IoLease, dst: &mut [u8]) -> Result<(), BlockError> {
        ahci::async_copy_out(self.port, lease.0, dst).map_err(block_err)
    }

    fn submit(&self, request: IoRequest, lease: IoLease) -> Result<u64, BlockError> {
        if !ahci_port_online(self.port) {
            return Err(BlockError::NoDevice);
        }
        let count = u16::try_from(request.sectors).map_err(|_| BlockError::Refused)?;
        ahci::async_submit(self.port, lease.0, request.lba, count, request.write).map_err(block_err)
    }

    fn reap(&self, out: &mut [IoCompletion]) -> usize {
        let cap = out.len().min(1);
        let mut done = [AhciIoCompletion { local_id: 0, sectors_done: 0, error: None }; 2];
        #[cfg(not(feature = "fault-ahci-reap-drop"))]
        let n = ahci::async_reap(self.port, &mut done[..cap]).min(cap);
        #[cfg(feature = "fault-ahci-reap-drop")]
        let n = ahci::async_reap(self.port, &mut done).min(cap);
        for i in 0..n {
            out[i] = IoCompletion {
                local_id: done[i].local_id,
                sectors_done: done[i].sectors_done,
                error: done[i].error.map(block_err),
            };
        }
        n
    }

    fn cancel(&self, local_id: u64) -> CancelResult {
        match ahci::async_cancel(self.port, local_id) {
            ahci::AhciCancel::Cancelled => CancelResult::Cancelled,
            ahci::AhciCancel::InFlight => CancelResult::InFlight,
            ahci::AhciCancel::NotFound => CancelResult::NotFound,
            ahci::AhciCancel::Completed => CancelResult::Completed,
        }
    }

    fn release_lease(&self, lease: IoLease) -> Result<(), BlockError> {
        ahci::async_release(self.port, lease.0).map_err(block_err)
    }

    fn max_transfer_sectors(&self) -> u32 {
        128
    }
}

/// virtio-blk 的 `Block` 适配器（AGENTS 缺口 4 / BACKLOG 78h-3 的第一格）。
///
/// `index` 是设备表里的槽号（ADR-112 的 BDF 序）：第 0 台是主设备，多台时按槽号各取各的。
/// 形状与 `AhciDisk` 一样逐扇区；错误按 `VirtioError` 归因，不合并成"设备坏了"一种。
#[derive(Debug, Clone, Copy)]
pub struct VirtioDisk {
    pub index: u8,
}

impl Block for VirtioDisk {
    fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
        if dst.is_empty() || dst.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        for (i, chunk) in dst.chunks_mut(SECTOR_BYTES).enumerate() {
            virtio::read_block_at(self.index as usize, lba + i as u64, chunk)
                .map_err(virtio_block_err)?;
        }
        Ok(())
    }

    fn write_sectors(&self, lba: u64, src: &[u8]) -> Result<(), BlockError> {
        if src.is_empty() || src.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        for (i, chunk) in src.chunks(SECTOR_BYTES).enumerate() {
            virtio::write_block_at(self.index as usize, lba + i as u64, chunk)
                .map_err(virtio_block_err)?;
        }
        Ok(())
    }

    #[cfg(feature = "fs-rw")]
    fn read_modify_write(&self, lba: u64, offset: usize, src: &[u8]) -> Result<(), BlockError> {
        if src.is_empty() || offset >= SECTOR_BYTES || src.len() > SECTOR_BYTES - offset {
            return Err(BlockError::Refused);
        }
        virtio::read_modify_write(self.index as usize, lba, offset, src).map(|_| ()).map_err(virtio_block_err)
    }

    fn disk_key(&self) -> DiskKey {
        DiskKey::Virtio(self.index)
    }
    /// 真驱动可以合并（ADR-194 补记）：128 扇区留足余量。
    fn max_transfer_sectors(&self) -> u32 {
        128
    }

    fn as_async(&self) -> Option<&dyn AsyncBlock> {
        Some(self)
    }
}

impl AsyncBlock for VirtioDisk {
    fn adapter_id(&self) -> AdapterId {
        AdapterId(0x5600_0000 | u64::from(self.index))
    }

    fn alloc_lease(&self, sectors: u32) -> Result<IoLease, BlockError> {
        if sectors == 0 || sectors > virtio::ASYNC_MAX_SECTORS {
            return Err(BlockError::Refused);
        }
        virtio::async_alloc_lease(self.index as usize, sectors).map(IoLease).map_err(virtio_block_err)
    }

    fn copy_in(&self, lease: IoLease, src: &[u8]) -> Result<(), BlockError> {
        virtio::async_copy_in(self.index as usize, lease.0, src).map_err(virtio_block_err)
    }

    fn copy_out(&self, lease: IoLease, dst: &mut [u8]) -> Result<(), BlockError> {
        virtio::async_copy_out(self.index as usize, lease.0, dst).map_err(virtio_block_err)
    }

    fn submit(&self, request: IoRequest, lease: IoLease) -> Result<u64, BlockError> {
        virtio::async_submit(self.index as usize, lease.0, request.lba, request.sectors, request.write)
            .map_err(virtio_block_err)
    }

    fn reap(&self, out: &mut [IoCompletion]) -> usize {
        let cap = out.len().min(virtio::ASYNC_SLOTS);
        let mut done = [virtio::VirtioIoCompletion { local_id: 0, sectors_done: 0, error: None }; virtio::ASYNC_SLOTS];
        #[cfg(not(feature = "fault-virtio-reap-drop"))]
        let n = virtio::async_reap(self.index as usize, &mut done[..cap]).min(cap);
        #[cfg(feature = "fault-virtio-reap-drop")]
        let n = virtio::async_reap(self.index as usize, &mut done).min(cap);
        for i in 0..n {
            out[i] = IoCompletion {
                local_id: done[i].local_id,
                sectors_done: done[i].sectors_done,
                error: done[i].error.map(virtio_block_err),
            };
        }
        n
    }

    fn cancel(&self, local_id: u64) -> CancelResult {
        match virtio::async_cancel(self.index as usize, local_id) {
            virtio::VirtioCancel::Cancelled => CancelResult::Cancelled,
            virtio::VirtioCancel::InFlight => CancelResult::InFlight,
            virtio::VirtioCancel::NotFound => CancelResult::NotFound,
        }
    }

    fn release_lease(&self, lease: IoLease) -> Result<(), BlockError> {
        virtio::async_release(self.index as usize, lease.0).map_err(virtio_block_err)
    }

    fn max_transfer_sectors(&self) -> u32 {
        virtio::ASYNC_MAX_SECTORS
    }
}

fn virtio_block_err(e: virtio::VirtioError) -> BlockError {
    use virtio::VirtioError as V;
    match e {
        // 设备/能力/认证这一族 = "这台设备不能用"，与"这条命令超时"分开。
        V::NoDevice
        | V::NoCommonCap
        | V::BadCapability(_)
        | V::MissingFeatures(_)
        | V::BadBar(_)
        | V::StructBeyondBar { .. }
        | V::Ctx(_)
        | V::CapLoop
        | V::NoMsixCap
        | V::MsixTooSmall(_)
        | V::StatusStuck(_)
        | V::DeviceRefused(_)
        | V::BadQueue(_) => BlockError::NoDevice,
        V::UsedTimeout => BlockError::NotSettled,
        V::AsyncBusy => BlockError::NotSettled,
        V::BadLen(_) => BlockError::Refused,
        // 块路径上收到网卡的解析错，说明调用方向错了——不当"超时"也不当"没设备"。
        V::NotV4 { .. } | V::BadCompletion { .. } => BlockError::DeviceError,
    }
}

/// NVMe 的 `Block` 适配器（ADR-169）。
///
/// 形状与 `AhciDisk`/`VirtioDisk` 一样**逐扇区**：`block_io` 本来就是逐扇区提交
/// （ADR-110 决策 1），所以「一次一页 PRP」与既有契约天然对齐，不需要 PRP List。
///
/// 死线、取消、半途读数全部由 `block_io` 负责，这一层不重复实现——
/// ADR-110 存在的理由就是「两份算术会漂」。
#[cfg(feature = "nvme")]
#[derive(Debug, Clone, Copy)]
pub struct NvmeDisk;

#[cfg(feature = "nvme")]
impl Block for NvmeDisk {
    fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
        if dst.is_empty() || dst.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        for (i, chunk) in dst.chunks_mut(SECTOR_BYTES).enumerate() {
            crate::nvme::read_lba(lba + i as u64, chunk).map_err(nvme_block_err)?;
        }
        Ok(())
    }

    fn write_sectors(&self, lba: u64, src: &[u8]) -> Result<(), BlockError> {
        if src.is_empty() || src.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        for (i, chunk) in src.chunks(SECTOR_BYTES).enumerate() {
            crate::nvme::write_lba(lba + i as u64, chunk).map_err(nvme_block_err)?;
        }
        Ok(())
    }

    #[cfg(feature = "fs-rw")]
    fn read_modify_write(&self, lba: u64, offset: usize, src: &[u8]) -> Result<(), BlockError> {
        if src.is_empty() || offset >= SECTOR_BYTES || src.len() > SECTOR_BYTES - offset {
            return Err(BlockError::Refused);
        }
        crate::nvme::read_modify_write(lba, offset, src).map_err(nvme_block_err)
    }

    fn disk_key(&self) -> DiskKey {
        // 今天只支持单台，所以槽号恒 0。表化留给「多台 NVMe」那次。
        DiskKey::Nvme(0)
    }
    fn ensure_readable(&self) -> Result<(), BlockError> {
        if crate::nvme::async_stats().is_some_and(|s| s.poisoned) {
            Err(BlockError::Quarantined)
        } else {
            Ok(())
        }
    }
    /// 真驱动可以合并（ADR-194 补记）：128 扇区留足余量。
    fn max_transfer_sectors(&self) -> u32 {
        128
    }

    fn as_async(&self) -> Option<&dyn AsyncBlock> {
        Some(self)
    }
}

#[cfg(feature = "nvme")]
impl AsyncBlock for NvmeDisk {
    fn adapter_id(&self) -> AdapterId {
        // 单台 NVMe 的稳定身份；与 AHCI 0x41…、virtio-blk 0x56… 分隔。
        AdapterId(0x6100_0000)
    }

    fn alloc_lease(&self, sectors: u32) -> Result<IoLease, BlockError> {
        crate::nvme::async_alloc_lease(sectors).map(IoLease).map_err(nvme_block_err)
    }

    fn copy_in(&self, lease: IoLease, src: &[u8]) -> Result<(), BlockError> {
        crate::nvme::async_copy_in(lease.0, src).map_err(nvme_block_err)
    }

    fn copy_out(&self, lease: IoLease, dst: &mut [u8]) -> Result<(), BlockError> {
        crate::nvme::async_copy_out(lease.0, dst).map_err(nvme_block_err)
    }

    fn submit(&self, request: IoRequest, lease: IoLease) -> Result<u64, BlockError> {
        crate::nvme::async_submit(lease.0, request.lba, request.sectors, request.write)
            .map_err(nvme_block_err)
    }

    fn reap(&self, out: &mut [IoCompletion]) -> usize {
        #[cfg(not(feature = "fault-nvme-multi-drop"))]
        let cap = out.len().min(crate::nvme::DATA_SLOTS);
        #[cfg(feature = "fault-nvme-multi-drop")]
        let cap = out.len().min(1);
        let mut done = [crate::nvme::NvmeIoCompletion { local_id: 0, sectors_done: 0, error: None }; crate::nvme::DATA_SLOTS];
        #[cfg(not(feature = "fault-nvme-reap-drop"))]
        let n = crate::nvme::async_reap(&mut done[..cap]).min(cap);
        #[cfg(feature = "fault-nvme-reap-drop")]
        let n = {
            // 变异：先消费真实完成，再故意不交给调用方，证“回执不能丢”。
            let _ = crate::nvme::async_reap(&mut done);
            0
        };
        for i in 0..n {
            out[i] = IoCompletion {
                local_id: done[i].local_id,
                sectors_done: done[i].sectors_done,
                error: done[i].error.map(nvme_block_err),
            };
        }
        n
    }

    fn cancel(&self, local_id: u64) -> CancelResult {
        match crate::nvme::async_cancel(local_id) {
            crate::nvme::NvmeCancel::Cancelled => CancelResult::Cancelled,
            crate::nvme::NvmeCancel::InFlight => CancelResult::InFlight,
            crate::nvme::NvmeCancel::NotFound => CancelResult::NotFound,
            crate::nvme::NvmeCancel::Completed => CancelResult::Completed,
        }
    }

    fn release_lease(&self, lease: IoLease) -> Result<(), BlockError> {
        crate::nvme::async_release(lease.0).map_err(nvme_block_err)
    }
}

/// `NvmeError` → `BlockError`。**按成因分族，不合并成「设备坏了」一种**：
/// 超时（`NotSettled`）与「这台设备不能用」（`NoDevice`）对调用方的处置完全不同。
#[cfg(feature = "nvme")]
fn nvme_block_err(e: crate::nvme::NvmeError) -> BlockError {
    use crate::nvme::NvmeError as N;
    match e {
        N::NoDevice | N::BadRegs { .. } | N::ControllerFatal { .. } => BlockError::NoDevice,
        N::NotReady { .. } | N::CmdTimeout { .. } => BlockError::NotSettled,
        N::QueueTooDeep { .. } | N::Ctx(_) | N::CmdFailed { .. } => BlockError::DeviceError,
        // **折衷**：`BlockError` 没有「我们还没实现」这个变体。
        // 用 `NoDevice` 而不是 `DeviceError` 是因为前者会被上层读成
        // 「这台盘用不了」，而 I/O 队列没建恰恰就是「今天还用不了」；
        // 后者会被读成「设备报了错」，那是**推卸**。
        // 真正该做的是给 `BlockError` 加一个 `NotImplemented`——
        // 那要改块层的公开契约，留给 ADR-169 的下一轮。
        N::IoQueueNotReady => BlockError::NoDevice,
        N::AsyncBusy => BlockError::NotSettled,
        N::BadLen { .. } => BlockError::Refused,
    }
}

/// 内存里的夹具卷：整块镜像是一段 `.rodata`，读扇区就是切片拷贝。
///
/// 它的用途不是"另一台设备"，而是**便宜的分支覆盖**：环链走到 `MAX_CLUSTERS_WALKED`
/// 在真卷上是六万次块命令，在这里是一次循环。几何/偏移表的可信度由另一处担保——
/// 同一个 `parse_boot_sector` 必须也把 mtools 造的两块真卷读成同样的形状。
#[derive(Debug, Clone, Copy)]
pub struct MemDisk<'a> {
    pub img: &'a [u8],
}/// MemDisk 的 `read_sectors` 调用计数（ADR-194 的判据用）。
///
/// **只给判据用**：合并读的效果只能靠「发了几条命令」证明，不能靠耗时（那是量具噪声）。
static MEMDISK_READS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 读计数器当前值。
pub fn memdisk_read_calls() -> u32 {
    MEMDISK_READS.load(core::sync::atomic::Ordering::Acquire)
}

/// 把计数器清零（每个判据格开始前调）。
pub fn memdisk_reset_calls() {
    MEMDISK_READS.store(0, core::sync::atomic::Ordering::Release);
}



impl Block for MemDisk<'_> {
    fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
        if dst.is_empty() || dst.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        let start = lba as usize * SECTOR_BYTES;
        let end = start + dst.len();
        // 越界在这里是**参数错**而不是设备错：这块"盘"没有会回话的对端，
        // 而真盘上越界读是设备自己报的（M5-d ㉞）。两种读法不能混成一个成因。
        if end > self.img.len() {
            return Err(BlockError::Refused);
        }
        MEMDISK_READS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        dst.copy_from_slice(&self.img[start..end]);
        Ok(())
    }

    fn flush(&self) -> Result<(), BlockError> {
        Ok(())
    }

    fn disk_key(&self) -> DiskKey {
        DiskKey::Mem
    }
}

/// 逐个变体列举、**不写通配分支**：将来 `AhciError` 加一种错，这里会编译不过，
/// 而不是被悄悄归成一类。
fn block_err(e: AhciError) -> BlockError {
    match e {
        AhciError::NoController
        | AhciError::NotAhci(_)
        | AhciError::NoBar
        | AhciError::NotDecoding
        | AhciError::NoApic
        | AhciError::NoMsi
        | AhciError::MsiMismatch
        | AhciError::NotClaimed
        | AhciError::Ctx(_) => BlockError::NoDevice,
        AhciError::IssueStuck(_) => BlockError::NotIssued,
        AhciError::CmdTimeout
        | AhciError::AsyncBusy
        | AhciError::CrTimeout(_)
        | AhciError::FrTimeout(_)
        | AhciError::StopTimeout(_)
        | AhciError::DrainStuck(_)
        | AhciError::ResetTimeout(_)
        | AhciError::AeStuck(_)
        | AhciError::PortCmdNotWritable(_)
        | AhciError::ResetScope(..) => BlockError::NotSettled,
        AhciError::BadCompletion { .. } => BlockError::DeviceError,
        AhciError::Quarantined => BlockError::Quarantined,
        AhciError::TooBig(_) | AhciError::Denied(_) => BlockError::Refused,
        AhciError::PhysAbove4G(_) | AhciError::VersionTooOld(_) => BlockError::NoDevice,
        AhciError::PortsDisagree { .. }
        | AhciError::RegionTooSmall { .. }
        | AhciError::TooManyPorts(_)
        | AhciError::FisSlotsExceeded { .. } => {
            BlockError::NoDevice
        }
    }
}
