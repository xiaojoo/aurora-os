//! §8.2 / §8.5：驱动能触达内核的全部途径。
//!
//! 手册里那句"唯一的接口"要有牙齿，句柄就**不能是指针**：这里发出去的是
//! `槽号 + 世代号`，资源本体只活在这张表里。四条硬性质，每条都有用例打
//! （`KT_DRIVER_CTX`），不是写在注释里的承诺：
//!
//! 1. **撤销后旧句柄必须被拒**。槽位会被复用，所以"没拒"不是小事——那等于
//!    拿着上一份资源的钥匙去开这一份资源（世代号不等 ⇒ `StaleHandle`）。
//! 2. **句柄认主人**。表项记着 `ModuleId`，别的模块拿着正确的 `slot+gen` 也用不了。
//! 3. **窗口与对齐由表检查**，不靠驱动自觉（底层就是 §8.3 的 `hw::MmioRegion`）。
//! 4. **建/撤资源不许在中断上下文**（§7.1：那里面不许分配）。
//!
//! DMA 缓冲区**不暴露 `&[u8]` / `&mut [u8]`**：设备随时可能写那块内存，把它当成
//! 一段 Rust 可读写的切片就是语言层面的未定义行为。这里只给带偏移的 volatile
//! 访问器；总线地址（`bus_addr`）是拿去填描述符的整数，解不开引用。
//!
//! 没做的方法：`set_timer`、`log`。接口的方法表要跟着被兑现的能力
//! 一起长——先把没人调的签名摆在这里，就是把手册的目录当成实现（BACKLOG 记着）。
//! `request_irq` 已在 M5-g② 兑现（调用者是 AHCI），所以它出现在下面而不是这里。

// 第十九片（ADR-760）：这条属性管的是**整个 `driver` 模块树**，不是这一个文件。
// 第十八片时它加不上——`ahci.rs` 还有 4 处 `ARM`（实测 4 条 `usage of an unsafe block`
// + 2 条 `implementation of an unsafe trait`）。把 `ARM` 改成一个 `AtomicU64`
// 打包/解包之后，`driver/` 下四个实现文件（mod/ahci/virtio/nvme/xhci）全为 0。
#![forbid(unsafe_code)]

use crate::arch::x86_64::apic;
use crate::hw::{self, HwError, MmioRegion, MmioWindow};
use crate::irq;
use crate::mm::{self, Mapping, ModuleId, PageFlags, PAGE, phys_alloc};
use crate::pci::Dev;
use crate::sync::{IrqSpinLock, RANK_DRIVER_TABLE};

/// MMIO 句柄槽数。
///
/// **2026-11-20（ADR-165）：8 → 16。** 8 格是「首期只有 AHCI」时代的数，
/// 而实测占用已经是 AHCI(1) + 2×virtio-blk(2) + virtio-net(1) ≈ 4 格，
/// 且 `virtio::probe()` 还会临时多占 1 格。
///
/// ADR-162/163/164 推翻三条裁决之后要挂的：NVMe(1) + xHCI(1) + HDA(1)
/// ⇒ 全挂齐 7 MMIO。16 格给到两倍余量。
const MMIO_SLOTS: usize = 16;
/// DMA 句柄槽数。
///
/// **8 → 16（同上）。** 实测占用 AHCI(1) + 2×virtio-blk(2) + net(2) = 5 格。
/// NVMe 一台就要 5 格（Admin SQ/CQ + I/O SQ/CQ + 数据页）——但那是**没做队列合并**
/// 的数；ADR-165 决策 2 要求把它压到 2 格（四个环塞进同一块 `alloc_dma`，
/// 用 `DmaHandle` 的 `off` 参数切偏移）。合并之后全挂齐是 10 格，16 剩 6 格。
const DMA_SLOTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverError {
    /// 配置空间里没有这块 BAR，或它不是内存型 BAR
    NoDevice,
    /// 设备侧超时（首期不产生，留给中断/命令等待那一步）
    Timeout,
    /// 一次设备访问失败，不带具体形状
    Io,
    /// 句柄表满了，或页框/VA 不够
    ResourceExhausted,
    /// 这个接口现在还不提供这件事
    Unsupported,
    /// 内部不变量破了
    Internal,
    /// 表里没有这一格（从没发过，或槽号超出表长）
    NoSuchHandle(u16),
    /// 槽号对但世代号不对：资源已撤销，或这一格已经换成了别人的
    StaleHandle { slot: u16, want: u32, have: u32 },
    /// 句柄是发给别的模块的
    NotOwner { slot: u16, owner: ModuleId },
    /// 越界 / 未对齐 / 映射失败，把底层的原始理由带上（压成一个字就没法归因）
    Access(HwError),
    /// 在不许做这件事的上下文里调用（中断里分配）
    WrongContext,
    /// 参数形状不对（长度不是整页、偏移溢出……），理由写成字符串免得靠猜
    Denied(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MmioHandle {
    slot: u16,
    gen: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaHandle {
    slot: u16,
    gen: u32,
}

/// 中断句柄就是认领表里那个（表在内核，见 `irq.rs` 开头那句"为什么这张表不在驱动里"），
/// 这里只给它一个驱动侧的名字，保持三颗资源的读法一致。
pub type IrqHandle = irq::Handle;

/// 一块已映射的设备窗口 + 它的授权证据
struct MmioEntry {
    gen: u32,
    owner: ModuleId,
    region: MmioRegion,
    /// `enable_command` 置完之后读回来的命令寄存器：授权是**看到的**，不是假设的
    authorized: u16,
}

/// 一段连续物理内存 + 它的 UC 映射。drop 即解映射并把页框还给 PMM（`Mapping` 负责）
struct DmaEntry {
    gen: u32,
    owner: ModuleId,
    /// 只作**存活**用：drop 就解映射、还页框。读写一律走 `win`。
    map: Mapping,
    /// **ADR-760 第十三片**：`map.virt()` 的类型化视图。原来 9 个访问器各写一遍
    /// "算地址 + `read_volatile`/`write_volatile`"，边界检查在 `at()` 里、volatile 在
    /// 每个访问器里；现在对齐、越界、volatile 全在 `MmioWindow`（`bus/hw.rs`）。
    win: MmioWindow,
    bus: u64,
    len: usize,
}

struct Table {
    mmio: [Option<MmioEntry>; MMIO_SLOTS],
    dma: [Option<DmaEntry>; DMA_SLOTS],
    /// 世代号全局递增：撤销后复用同一格也会拿到新的号
    next_gen: u32,
}

impl Table {
    const fn empty() -> Self {
        Self { mmio: [const { None }; MMIO_SLOTS], dma: [const { None }; DMA_SLOTS], next_gen: 1 }
    }

    fn fresh_gen(&mut self) -> u32 {
        let g = self.next_gen;
        self.next_gen = if g + 1 == 0 { 1 } else { g + 1 };
        g
    }

    fn free_mmio_slot(&self) -> Option<usize> {
        self.mmio.iter().position(|e| e.is_none())
    }

    fn free_dma_slot(&self) -> Option<usize> {
        self.dma.iter().position(|e| e.is_none())
    }
}

/// 驱动资源表本体。**数据和它的锁是同一个值**（ADR-760 第十八片）：不拿锁就碰不到表。
///
/// 原注释的理由是"只在 BSP 驱动初始化与 ktest 序列里写，没有并发写者"——那句对**写**成立，
/// 对**读**不成立：`dma_read8` 这类访问器会在驱动自己的中断处理里被调，那时 BSP 完全可能
/// 在任务上下文里跑 `alloc_dma`。所以这里要的不是"没有写者"，是"读侧也要排他"。
///
/// 用 `new_isr_taken`：访问器可能在 ISR 里取它，于是自旋期间不开中断窗（ADR-081 决策 1 的条件 1）。
static TABLE: IrqSpinLock<Table> = IrqSpinLock::new_isr_taken(RANK_DRIVER_TABLE, Table::empty());

/// 驱动侧拿到的那个"上下文"。它是**令牌**而不是资源：只带身份（哪个模块、哪台设备）。
#[derive(Clone, Copy, Debug)]
pub struct DriverCtx {
    owner: ModuleId,
    dev: Dev,
}

fn check_m(e: &MmioEntry, slot: u16, gen: u32, owner: ModuleId) -> Result<(), DriverError> {
    if e.gen != gen {
        return Err(DriverError::StaleHandle { slot, want: gen, have: e.gen });
    }
    if e.owner != owner {
        return Err(DriverError::NotOwner { slot, owner: e.owner });
    }
    Ok(())
}

fn check_d(e: &DmaEntry, slot: u16, gen: u32, owner: ModuleId) -> Result<(), DriverError> {
    if e.gen != gen {
        return Err(DriverError::StaleHandle { slot, want: gen, have: e.gen });
    }
    if e.owner != owner {
        return Err(DriverError::NotOwner { slot, owner: e.owner });
    }
    Ok(())
}

impl DriverCtx {
    pub fn for_device(owner: ModuleId, dev: Dev) -> Self {
        Self { owner, dev }
    }

    pub fn owner(&self) -> ModuleId {
        self.owner
    }

    pub fn device(&self) -> Dev {
        self.dev
    }

    // ---------------------------------------------------------------- MMIO

    /// 映射一块内存型 BAR：自己量尺寸、自己开 `MSE|BME` 并把读回来的命令寄存器一起
    /// 存进表里。驱动侧从头到尾没有拿到物理地址，也没有拿到指针。
    pub fn map_mmio(&self, bar: u8) -> Result<MmioHandle, DriverError> {
        if apic::in_isr() {
            return Err(DriverError::WrongContext);
        }
        let bs = self.dev.size_mem_bar(u32::from(bar));
        if !bs.restored {
            return Err(DriverError::Denied("尺寸探测后 BAR 没能还原"));
        }
        if bs.size == 0 {
            return Err(DriverError::NoDevice);
        }
        let (raw, _is64) = self.dev.mem_bar(u32::from(bar)).ok_or(DriverError::NoDevice)?;
        // bit1 = Memory Space Enable，bit2 = Bus Master Enable。不开 MSE 寄存器读回来全 1，
        // 不开 BME 的 DMA 方向永远不会动——所以这两位是映射的前置条件，不是可选项。
        let cmd = self.dev.enable_command(0b110);
        if cmd & 0b110 != 0b110 {
            return Err(DriverError::Denied("命令寄存器没接受 MSE|BME"));
        }
        let region = MmioRegion::map(raw & !0xFFF, bs.size as usize).map_err(DriverError::Access)?;
        let mut g = TABLE.lock();
        let t = g.get();
        let slot = t.free_mmio_slot().ok_or(DriverError::ResourceExhausted)?;
        let gen = t.fresh_gen();
        t.mmio[slot] = Some(MmioEntry { gen, owner: self.owner, region, authorized: cmd as u16 });
        Ok(MmioHandle { slot: slot as u16, gen })
    }

    /// 校验句柄并在**锁内**跑 `f`。
    ///
    /// 为什么是闭包而不是像原来那样返回 `&MmioEntry`：`MmioRegion` 里有一个 `Mapping`（有 `Drop`），
    /// 所以它不能 `Copy`，引用一放锁就失效。闭包把"用它的那半步"搬进临界区，
    /// 而临界区里只有一次 volatile 读/写，没有等待链。
    fn mmio_do<R>(h: MmioHandle, owner: ModuleId, f: impl FnOnce(&MmioEntry) -> R) -> Result<R, DriverError> {
        let i = usize::from(h.slot);
        if i >= MMIO_SLOTS {
            return Err(DriverError::NoSuchHandle(h.slot));
        }
        let mut g = TABLE.lock();
        let e = g.get().mmio[i].as_ref().ok_or(DriverError::NoSuchHandle(h.slot))?;
        check_m(e, h.slot, h.gen, owner)?;
        Ok(f(e))
    }

    /// 句柄背后那块窗口有多大（用例据此确认"越界"那条判据用的偏移确实在窗口外）
    pub fn mmio_len(&self, h: MmioHandle) -> Result<usize, DriverError> {
        Self::mmio_do(h, self.owner, |e| e.region.len())
    }

    /// 映射时 `MSE|BME` 读回来的命令寄存器值
    pub fn mmio_authorized(&self, h: MmioHandle) -> Result<u16, DriverError> {
        Self::mmio_do(h, self.owner, |e| e.authorized)
    }

    pub fn read32(&self, h: MmioHandle, off: usize) -> Result<u32, DriverError> {
        Self::mmio_do(h, self.owner, |e| e.region.read32(off).map_err(DriverError::Access))?
    }

    pub fn write32(&self, h: MmioHandle, off: usize, v: u32) -> Result<(), DriverError> {
        Self::mmio_do(h, self.owner, |e| e.region.write32(off, v).map_err(DriverError::Access))?
    }

    pub fn read8(&self, h: MmioHandle, off: usize) -> Result<u8, DriverError> {
        Self::mmio_do(h, self.owner, |e| e.region.read8(off).map_err(DriverError::Access))?
    }

    pub fn read16(&self, h: MmioHandle, off: usize) -> Result<u16, DriverError> {
        Self::mmio_do(h, self.owner, |e| e.region.read16(off).map_err(DriverError::Access))?
    }

    pub fn write8(&self, h: MmioHandle, off: usize, v: u8) -> Result<(), DriverError> {
        Self::mmio_do(h, self.owner, |e| e.region.write8(off, v).map_err(DriverError::Access))?
    }

    pub fn write16(&self, h: MmioHandle, off: usize, v: u16) -> Result<(), DriverError> {
        Self::mmio_do(h, self.owner, |e| e.region.write16(off, v).map_err(DriverError::Access))?
    }

    /// 撤销：解映射并放手 VA 保留（都在 `MmioRegion`/`MmioMapping` 的 `Drop` 里）。
    /// 这一格从此空出来，可以发给下一次 `map_mmio`，而旧句柄因世代号变化必然被拒。
    pub fn release_mmio(&self, h: MmioHandle) -> Result<(), DriverError> {
        let i = usize::from(h.slot);
        if i >= MMIO_SLOTS {
            return Err(DriverError::NoSuchHandle(h.slot));
        }
        // 先检查再摘走：检查不过的时候表必须一点没动
        Self::mmio_do(h, self.owner, |_| ())?;
        // 摘出来之后**在锁外** drop：`MmioEntry` 里那个 `Mapping` 的 Drop 会解映射，
        // 而解映射要取 VMM(20) —— 持着 45 去取 20 就是锁序违规。
        let taken = {
            let mut g = TABLE.lock();
            g.get().mmio[i].take()
        };
        match taken {
            Some(_) => Ok(()),
            None => Err(DriverError::NoSuchHandle(h.slot)),
        }
    }

    // ----------------------------------------------------------------- DMA

    pub(crate) fn in_isr() -> bool {
        apic::in_isr()
    }

    /// 申请一段**连续物理内存**并映射成 Uncacheable。页数必须是 2 的幂。
    /// 页框分配按 2 的幂走，而把"向上取整"藏在接口里会让调用方以为自己拿到了
    /// 请求的那个长度（对齐、边界、回收三处都会跟着错）。
    pub fn alloc_dma(&self, len: usize) -> Result<DmaHandle, DriverError> {
        if apic::in_isr() {
            return Err(DriverError::WrongContext);
        }
        if len == 0 || len % PAGE != 0 {
            return Err(DriverError::Denied("长度必须是整页的非零倍数"));
        }
        // **页数必须是 2 的幂**：`ilog2()` 向下取整，传 5 页会静默变成 4 页。
        // 实测教训（ADR-169）：NVMe 驱动第一版传 5 页，第 5 页的偏移当场 #PF，
        // 而错误现场只说「写不存在的页」，看不出是这里截断的。
        let pages = len / PAGE;
        if !pages.is_power_of_two() {
            return Err(DriverError::Denied("DMA 页数必须是 2 的幂"));
        }
        let order = pages.ilog2();
        let order = u8::try_from(order).map_err(|_| DriverError::Denied("跨度过大"))?;
        let frames = phys_alloc(order, self.owner).map_err(|_| DriverError::ResourceExhausted)?;
        let bus = frames.base().0;
        let n = frames.count();
        let va = match mm::alloc_va_range(n) {
            Some(v) => v,
            None => return Err(DriverError::ResourceExhausted),
        };
        let map = match mm::map(va, frames, PageFlags::DEVICE) {
            Ok(m) => m,
            // 映射失败时 `OwnedFrames` 已经被消费掉，它自己的 `Drop` 会把页框还回去；
            // 但那次 VA 保留没人放手，所以这里必须自己还，否则反复失败会吃光登记表
            // （`L4: VA 保留登记表已满` 那个形状在 M4-2 就出现过一次）。
            Err(e) => {
                mm::release_va(va.0);
                return Err(DriverError::Access(hw::HwError::Map(e)));
            }
        };
        let mut g = TABLE.lock();
        let t = g.get();
        let slot = t.free_dma_slot().ok_or(DriverError::ResourceExhausted)?;
        let gen = t.fresh_gen();
        t.dma[slot] = Some(DmaEntry { gen, owner: self.owner, win: MmioWindow::of_mapped(map.virt().0, len), map, bus, len });
        Ok(DmaHandle { slot: slot as u16, gen })
    }

    #[cfg(feature = "kdump")]
    pub(crate) fn adopt_capture_dma(&self, phys: u64, len: usize) -> Result<DmaHandle, DriverError> {
        if len == 0 || len % PAGE != 0 || phys == 0 || phys & (PAGE as u64 - 1) != 0 {
            return Err(DriverError::Denied("capture DMA 必须是非零整页且物理基址页对齐"));
        }
        let pages = len / PAGE;
        let end = phys.checked_add(len as u64).ok_or(DriverError::Denied("capture DMA 范围溢出"))?;
        if end > 4 * 1024 * 1024 * 1024 {
            return Err(DriverError::Denied("capture DMA 越过 32 位 ABAR 边界"));
        }
        let map = mm::map_device(phys, pages).map_err(|e| DriverError::Access(HwError::Map(e)))?;
        let mut g = TABLE.lock();
        let t = g.get();
        let slot = t.free_dma_slot().ok_or(DriverError::ResourceExhausted)?;
        let gen = t.fresh_gen();
        t.dma[slot] = Some(DmaEntry { gen, owner: self.owner, win: MmioWindow::of_mapped(map.virt().0, len), map, bus: phys, len });
        Ok(DmaHandle { slot: slot as u16, gen })
    }

    /// 校验句柄并把**两个 Copy 字段**（窗口视图与长度）复制出来。
    ///
    /// DMA 侧不需要闭包：`DmaEntry` 里真正要用的只有 `win`（`MmioWindow`，`Copy`）与 `len`，
    /// 那个 `Mapping` 只负责 drop 时解映射，从不参与访问。所以锁只包住"校验 + 复制"，
    /// 之后的 volatile 读写全在锁外——批量填一块 512 字节的缓冲区不该占着表锁。
    fn dma_do<R>(h: DmaHandle, owner: ModuleId, f: impl FnOnce(&DmaEntry) -> R) -> Result<R, DriverError> {
        let i = usize::from(h.slot);
        if i >= DMA_SLOTS {
            return Err(DriverError::NoSuchHandle(h.slot));
        }
        let mut g = TABLE.lock();
        let e = g.get().dma[i].as_ref().ok_or(DriverError::NoSuchHandle(h.slot))?;
        check_d(e, h.slot, h.gen, owner)?;
        Ok(f(e))
    }

    /// `dma_do` 的常用形态：把访问要用的两个 `Copy` 字段一次取出来。
    fn dma_win(h: DmaHandle, owner: ModuleId) -> Result<(MmioWindow, usize), DriverError> {
        Self::dma_do(h, owner, |e| (e.win, e.len))
    }

    /// 给描述符用的总线地址。它是个整数：填进 `PxCLB`/PRDT 可以，解引用不行。
    pub fn bus_addr(&self, h: DmaHandle) -> Result<u64, DriverError> {
        Self::dma_do(h, self.owner, |e| e.bus)
    }

    pub fn dma_len(&self, h: DmaHandle) -> Result<usize, DriverError> {
        Self::dma_do(h, self.owner, |e| e.len)
    }

    /// 偏移窗口检查曾经在这里（`at()` 返回裸地址，9 个访问器各自 volatile）。
    /// 第十三片起它随访问器一起进了 `MmioWindow`：对齐与越界在那里只有一份实现。
    /// 这里保留一个薄壳给"只想验一下偏移"的调用方。
    fn at(win: MmioWindow, len: usize, off: usize, w: usize) -> Result<u64, DriverError> {
        let n = usize::try_from(w).map_err(|_| DriverError::Denied("长度溢出"))?;
        if off.checked_add(n).ok_or(DriverError::Denied("偏移溢出"))? > len {
            return Err(DriverError::Denied("偏移落在缓冲区外"));
        }
        Ok(win.base() + off as u64)
    }

    pub fn dma_read8(&self, h: DmaHandle, off: usize) -> Result<u8, DriverError> {
        let (win, len) = Self::dma_win(h, self.owner)?;
        // `at()` 仍在前：越界要报 `Denied`（原实现的错误变体），
        // 窗口的 `OutOfRange` 只在绕过 `at()` 的路径上才可能出现。
        Self::at(win, len, off, 1)?;
        win.read8(off).map_err(DriverError::Access)
    }

    pub fn dma_read32(&self, h: DmaHandle, off: usize) -> Result<u32, DriverError> {
        let (win, len) = Self::dma_win(h, self.owner)?;
        Self::at(win, len, off, 4)?;
        win.read32(off).map_err(DriverError::Access)
    }

    pub fn dma_read16(&self, h: DmaHandle, off: usize) -> Result<u16, DriverError> {
        // PCIe 描述符环里一半的字段是 u16：没有 16 位读就只能拆成两次字节访问
        // （那会把一次读拆成"两次之间被设备改写"的窗口）。
        let (win, len) = Self::dma_win(h, self.owner)?;
        Self::at(win, len, off, 2)?;
        win.read16(off).map_err(DriverError::Access)
    }

    pub fn dma_write8(&self, h: DmaHandle, off: usize, v: u8) -> Result<(), DriverError> {
        let (win, len) = Self::dma_win(h, self.owner)?;
        Self::at(win, len, off, 1)?;
        win.write8(off, v).map_err(DriverError::Access)
    }

    pub fn dma_write16(&self, h: DmaHandle, off: usize, v: u16) -> Result<(), DriverError> {
        let (win, len) = Self::dma_win(h, self.owner)?;
        Self::at(win, len, off, 2)?;
        win.write16(off, v).map_err(DriverError::Access)
    }

    pub fn dma_write32(&self, h: DmaHandle, off: usize, v: u32) -> Result<(), DriverError> {
        let (win, len) = Self::dma_win(h, self.owner)?;
        Self::at(win, len, off, 4)?;
        win.write32(off, v).map_err(DriverError::Access)
    }

    /// 同步显示上传。每个连续像素段只核对一次句柄，窗口再核对对齐及末端。
    #[cfg(all(feature = "virtio-gpu", feature = "framebuffer"))]
    pub(super) fn dma_write_pixels(
        &self, h: DmaHandle, off: usize, src: &[core::sync::atomic::AtomicU32],
    ) -> Result<(), DriverError> {
        let (win, len) = Self::dma_win(h, self.owner)?;
        let bytes = src.len().checked_mul(4).ok_or(DriverError::Denied("像素段长度溢出"))?;
        Self::at(win, len, off, bytes)?;
        win.write_each(off, src.len(), |i| src[i].load(core::sync::atomic::Ordering::Relaxed))
            .map_err(DriverError::Access)
    }

    /// 填一段。设备缓冲区不交出切片，所以填内容只能走这里。
    /// 把一段任意字节写进设备缓冲区：与 `dma_copy_out` 对称，边界只检查一次。
    /// 没有它，调用方只能用 `dma_write8` 一字节一字节地填（那会把一次越界检查摊成 512 次，
    /// 而且中间的字节写失败时缓冲里留下的是"半张图"，看不出来）。
    pub fn dma_copy_in(&self, h: DmaHandle, off: usize, src: &[u8]) -> Result<(), DriverError> {
        let (win, len) = Self::dma_win(h, self.owner)?;
        // **先整段验一次**：原来 `at()` 在循环外，越界时一个字节都不写；
        // 逐字节写会把"要么整段、要么不写"退化成"写到越界处为止"（半张图）。
        Self::at(win, len, off, src.len())?;
        for (i, b) in src.iter().enumerate() {
            win.write8(off + i, *b).map_err(DriverError::Access)?;
        }
        Ok(())
    }

    pub fn dma_fill(&self, h: DmaHandle, off: usize, pat: u8, n: usize) -> Result<(), DriverError> {
        let (win, len) = Self::dma_win(h, self.owner)?;
        // 同 `dma_copy_in`：整段先验，越界一个字节都不写。
        Self::at(win, len, off, n)?;
        for i in 0..n {
            win.write8(off + i, pat).map_err(DriverError::Access)?;
        }
        Ok(())
    }

    /// 读回一段到调用方给的普通切片：这一刻起内容归调用方，而设备随时可写的那块内存
    /// 本身不逃逸出这张表。
    pub fn dma_copy_out(&self, h: DmaHandle, off: usize, out: &mut [u8]) -> Result<(), DriverError> {
        let (win, len) = Self::dma_win(h, self.owner)?;
        // 读侧同样整段先验：越界时调用方的 `out` 保持原样（半个结果比失败更难查）。
        Self::at(win, len, off, out.len())?;
        for (i, o) in out.iter_mut().enumerate() {
            *o = win.read8(off + i).map_err(DriverError::Access)?;
        }
        Ok(())
    }

    /// 撤销：解映射并把页框还给 PMM（`Mapping` 的 `Drop` 干这两件事，台账跟着减）。
    pub fn release_dma(&self, h: DmaHandle) -> Result<(), DriverError> {
        let i = usize::from(h.slot);
        if i >= DMA_SLOTS {
            return Err(DriverError::NoSuchHandle(h.slot));
        }
        Self::dma_win(h, self.owner)?;
        // 同 `release_dma` 的兄弟：`Mapping` 的 Drop 在锁外跑（它要还页框，取 PMM(30)）。
        let taken = {
            let mut g = TABLE.lock();
            g.get().dma[i].take()
        };
        match taken {
            Some(_) => Ok(()),
            None => Err(DriverError::NoSuchHandle(h.slot)),
        }
    }

    /// 认领一颗外部中断：向量由核内分配，处理函数由驱动给。规矩与 `map_mmio`/`alloc_dma`
    /// 同一条——**中断上下文里不许建**（`WrongContext`）。
    /// 驱动拿到的是句柄，向量只是句柄上一个可以打印的数：分到了不等于那格归它，
    /// 归它是由表里的 `owner` 说的。
    pub fn request_irq(&self, handler: fn() -> bool) -> Result<IrqHandle, DriverError> {
        irq::request(self.owner, handler).map_err(DriverCtx::irq_err)
    }

    /// 这颗中断要往设备的 MSI 结构里写的三个 DWORD（低地址 / 高地址 / 数据）。
    /// 为什么由核内算而不是驱动自己拼：位数算错的失败形状是"一个中断都不来"，
    /// 而不是任何错误码——所以这件事不能有第二个实现散在驱动里。
    /// 写下去之后**必须读回来对账**（判据在 `KT_IRQ_AHCI` 第一格）。
    pub fn irq_message(&self, h: IrqHandle) -> Result<(u32, u32, u32), DriverError> {
        let m = irq::message(h, self.owner).map_err(DriverCtx::irq_err)?;
        Ok((m.addr_lo, m.addr_hi, m.data))
    }

    /// 这颗中断的两次计数：`(到过处理函数手里的发数, 它认领了的发数)`。
    /// 分成两本账是同一条规矩：只有一个数的话，"来了但它说不是我的"与"根本没来"读起来一样。
    pub fn irq_counts(&self, h: IrqHandle) -> Result<(usize, usize), DriverError> {
        irq::counts(h, self.owner).map_err(DriverCtx::irq_err)
    }

    /// L3-B：换目的地，并把核内**重算出来的那条消息**交回给驱动去编程。
    /// 返回值不是装饰：只有驱动把它写进设备，"表里说的"与"设备发的"才是同一颗 CPU。
    pub fn irq_set_affinity(&self, h: IrqHandle, lapic_id: u8) -> Result<irq::Msg, DriverError> {
        irq::set_affinity(h, self.owner, lapic_id).map_err(Self::irq_err)
    }

    /// 这颗中断现在的目的地（本地 APIC id）。判据拿它与"按 CPU 的投递分布"对账。
    pub fn irq_dest(&self, h: IrqHandle) -> Result<u8, DriverError> {
        irq::dest(h, self.owner).map_err(Self::irq_err)
    }

    /// 撤销认领。**不动设备**：MSI 的 enable 位是驱动自己开的，也就该由它自己关——
    /// 表里删掉一格而设备还在朝那个向量写，等于把一发中断扔进没人认领的账里。
    pub fn release_irq(&self, h: IrqHandle) -> Result<(), DriverError> {
        irq::release(self.owner, h).map_err(DriverCtx::irq_err)
    }

    /// 认领表的错误压回驱动侧那套拒绝形状：不改种类，只换外壳
    fn irq_err(e: irq::IrqError) -> DriverError {
        match e {
            irq::IrqError::Exhausted => DriverError::ResourceExhausted,
            irq::IrqError::WrongContext => DriverError::WrongContext,
            irq::IrqError::NoApic => DriverError::Denied("本地 APIC 还没初始化"),
            irq::IrqError::NoSuchHandle(s) => DriverError::NoSuchHandle(s),
            irq::IrqError::StaleHandle { slot, want, have } => DriverError::StaleHandle { slot, want, have },
            irq::IrqError::NotOwner { slot, owner } => DriverError::NotOwner { slot, owner },
            irq::IrqError::NoSuchCpu(_) => DriverError::Denied("目的地这个 APIC id 不在登记表里"),
            irq::IrqError::Offline(_) => DriverError::Denied("目的地那颗 CPU 还没上线"),
        }
    }
}

/// 表里当前占着几格 MMIO / DMA。用例用它证明"撤销真的把资源还回来了"，
/// 而不是只看返回值好不好看。
pub fn occupancy() -> (usize, usize) {
    let mut g = TABLE.lock();
    let t = g.get();
    (t.mmio.iter().filter(|e| e.is_some()).count(), t.dma.iter().filter(|e| e.is_some()).count())
}

/// 只给用例用的后门：造一个"看起来像那么回事"的句柄（错的世代号、别人的槽号），
/// 判据才有得打。真实驱动代码不许调用，所以它们不在 `DriverCtx` 上。
pub const fn mmio_handle_at(slot: u16, gen: u32) -> MmioHandle {
    MmioHandle { slot, gen }
}

pub const fn dma_handle_at(slot: u16, gen: u32) -> DmaHandle {
    DmaHandle { slot, gen }
}

/// 句柄里的槽号（判据"撤销后复用同一格"要用它）
pub const fn mmio_slot(h: MmioHandle) -> u16 {
    h.slot
}

pub const fn mmio_gen(h: MmioHandle) -> u32 {
    h.gen
}

pub const fn dma_slot(h: DmaHandle) -> u16 {
    h.slot
}

/// 表里第 `slot` 格 MMIO 现在的世代号（空着就返回 `None`）。
/// 用例用它确认"撤销后复用同一格"真的发生了——不然 `StaleHandle` 可能只是因为
/// 那一格干脆空着，两种情形得分开。
pub fn mmio_gen_at(slot: u16) -> Option<u32> {
    let mut g = TABLE.lock();
    g.get().mmio[usize::from(slot)].as_ref().map(|e| e.gen)
}

// ---------------------------------------------------------------- 同层成员
//
// `ahci` 与 `virtio` 放进 driver 域。注意这**不改变依赖边**：登记表里
// ahci / virtio 本来就与 driver 同属一个逻辑模块，所以环 A 与棘轮基线一格不动。
pub(crate) mod ahci;
/// ADR-882：AHCI 端口几何与接收 FIS 槽位容量纯计算（零 unsafe、不碰寄存器）。
pub(crate) mod ahci_geom;
/// ADR-364：QEMU fw_cfg 最小驱动（只做 ramfb 需要的那三件事）。
pub(crate) mod fw_cfg;
pub(crate) mod virtio;
#[cfg(feature = "virtio-gpu")]
#[path = "virtio/gpu/mod.rs"]
pub(crate) mod virtio_gpu;
/// Intel 8254x (e1000)：VMware 默认虚拟网卡的轮询收发后端（ADR-xxxx live-iso 完整版）。
pub(crate) mod e1000;
/// NVMe（ADR-169）。挂在 `nvme` 特性下：新驱动先按特性落地、判据跑过再谈常开
/// （AHCI/virtio 都是这个顺序）。
#[cfg(feature = "nvme")]
pub(crate) mod nvme;
pub(crate) mod xhci;
/// **ADR-457**：Intel HDA 音频控制器（ADR-163 分片 A-1）。
pub(crate) mod hda;

// ---------------------------------------------------------------- ADR-196：驱动注册表与 probe 链

/// 一个驱动的**匹配规则**（ADR-196）。
///
/// ## 为什么需要它
///
/// 今天驱动是 `main.rs` 里**硬编码调用**的：
///
/// ```rust
/// match ahci::init() { ... }
/// ```
///
/// 加一块新设备就要改一次 `main.rs`。这不是「少了某个功能」，而是**设备模型不存在**。
///
/// ## 规则怎么表达
///
/// 只按 **PCI class/subclass** 匹配（今天够用）：
///
/// - `class = 0x01, subclass = 0x06` ⇒ AHCI（SATA 控制器）
/// - `class = 0x01, subclass = 0x08` ⇒ NVMe
/// - `class = 0x02, subclass = 0x00` ⇒ 以太网（virtio-net）
/// - `class = 0x01, subclass = 0x00` ⇒ SCSI/其它块设备（virtio-blk）
///
/// **不按 vendor/device 匹配**：那会把规则变成一张永远填不完的表，而 class 是设备自己声明的能力。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchRule {
    /// PCI class。
    pub class: u8,
    /// PCI subclass。
    pub subclass: u8,
    /// 允许 subclass 为任意值。
    pub any_subclass: bool,
}

impl MatchRule {
    pub const fn new(class: u8, subclass: u8) -> Self {
        Self { class, subclass, any_subclass: false }
    }

    pub const fn class_only(class: u8) -> Self {
        Self { class, subclass: 0, any_subclass: true }
    }

    /// 这个规则是否匹配一台设备。
    pub fn matches(&self, dev: &crate::bus::pci::Dev) -> bool {
        let (c, s) = dev.class_subclass();
        c == self.class && (self.any_subclass || s == self.subclass)
    }
}

/// probe 的结果（ADR-196）。
///
/// **不用 `Result<(), E>`**：`Claimed` 与 `NotMine` 是两种完全不同的结果，
/// 而「probe 失败」又要和「不是我的设备」分开 —— 前者是错误，后者是正常。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// 认领成功。
    Claimed,
    /// 不是我的设备（规则匹配了但驱动自己判断不是）。**不是错误。**
    NotMine,
    /// 是我的，但初始化失败。**是错误。**
    Failed(DriverError),
}

/// 一个驱动：匹配规则 + probe 函数 + 名字（ADR-196）。
#[derive(Clone, Copy)]
pub struct DriverEntry {
    /// 驱动名（日志与判据用，**不参与匹配**）。
    pub name: &'static str,
    /// 匹配规则。
    pub rule: MatchRule,
    /// probe 入口。
    pub probe: fn(&crate::bus::pci::Dev) -> ProbeOutcome,
}

/// 驱动注册表容量（ADR-196）。
///
/// **8 是接缝尺，不是推导值**：今天 4 个驱动，留一倍余量。超了 `register` 回 `false`。
pub const MAX_DRIVERS: usize = 8;

struct Registry {
    entries: [Option<DriverEntry>; MAX_DRIVERS],
    n: usize,
}

/// 驱动注册表本体。**数据和它的锁是同一个值**（ADR-760 第十八片）。
///
/// 载荷全为 `Copy`（`DriverEntry` 是 `Clone + Copy`），所以这张表可以是纯叶子：
/// 锁内只读/写表项，没有任何 `Drop` 要在锁外跑。唯一的坑是 `probe_device`——
/// 它在锁内调 `probe` 链，而 probe 会调 `alloc_mmio`（取 `TABLE`，**同 rank 45**）。
/// 同 rank 嵌套当场就是锁序违规，所以 `probe_device` 先把表项快照到栈上再出锁。
///
/// 用 `new`（非 `new_isr_taken`）：注册与 probe 链都只在启动期任务上下文跑，从不在 ISR 里取。
static REGISTRY: IrqSpinLock<Registry> =
    IrqSpinLock::new(RANK_DRIVER_TABLE, Registry { entries: [None; MAX_DRIVERS], n: 0 });

/// 注册一个驱动。**启动期调用**；表满回 `false`（不静默丢弃）。
pub fn register(e: DriverEntry) -> bool {
    let mut g = REGISTRY.lock();
    let r = g.get();
    if r.n >= MAX_DRIVERS {
        return false;
    }
    r.entries[r.n] = Some(e);
    r.n += 1;
    true
}

/// 已注册的驱动数（判据用）。
pub fn registered() -> usize {
    REGISTRY.lock().get().n
}

/// 已注册的驱动名（判据用；越界回 `None`）。
pub fn driver_name(i: usize) -> Option<&'static str> {
    REGISTRY.lock().get().entries.get(i).and_then(|e| e.as_ref()).map(|e| e.name)
}

/// 清空注册表（判据用）。
pub fn registry_clear() {
    let mut g = REGISTRY.lock();
    let r = g.get();
    for e in r.entries.iter_mut() {
        *e = None;
    }
    r.n = 0;
}

/// 对一台设备跑 probe 链，返回**第一个**认领它的驱动名（ADR-196）。
///
/// ## 语义
///
/// - 规则不匹配 ⇒ 跳过（不算失败）；
/// - 规则匹配但驱动回 `NotMine` ⇒ 继续试下一个；
/// - 回 `Claimed` ⇒ **立即返回**（一台设备只归一个驱动）；
/// - 回 `Failed` ⇒ **也立即返回**（是我的但坏了，不该让下一个驱动再试 —— 那会掩盖错误）。
pub fn probe_device(dev: &crate::bus::pci::Dev) -> Option<(&'static str, ProbeOutcome)> {
    // 先把表项快照到栈上再出锁：`(e.probe)(dev)` 会调 `driver::alloc_mmio`，
    // 而那一步要取 `TABLE` —— 与本表**同 rank(45)**。持锁调用就是同 rank 嵌套 ⇒ 当场 L4。
    // `DriverEntry` 是 `Copy`，8 个槽整个复制进栈只是一个 8×24 字节的 memcpy。
    let (buf, n) = {
        let mut g = REGISTRY.lock();
        let r = g.get();
        (r.entries, r.n)
    };
    for e in buf[..n].iter().flatten() {
        if !e.rule.matches(dev) {
            continue;
        }
        match (e.probe)(dev) {
            ProbeOutcome::Claimed => return Some((e.name, ProbeOutcome::Claimed)),
            ProbeOutcome::Failed(err) => return Some((e.name, ProbeOutcome::Failed(err))),
            ProbeOutcome::NotMine => continue,
        }
    }
    None
}

// ---------------------------------------------------------------- ADR-196：四个驱动的 probe 适配器

/// AHCI 的 probe 适配器：`class=0x01, subclass=0x06`（SATA 控制器）。
///
/// **不检查 vendor/device**：AHCI 是一个接口规范，任何厂商的 SATA 控制器都该走它。
fn probe_ahci(_dev: &crate::bus::pci::Dev) -> ProbeOutcome {
    match crate::ahci::init() {
        Ok(_) => ProbeOutcome::Claimed,
        // `init` 的失败分两类，这里**不细分**（那是 `ahci.rs` 的事）：
        // 一律当 `Failed` 报出去，由调用方决定是否降级。
        Err(_) => ProbeOutcome::Failed(DriverError::NoDevice),
    }
}

/// virtio 的 probe 适配器：`class=0x01, subclass=0x00`（块）与 `class=0x02, subclass=0x00`（网）。
///
/// 只读匹配到的 BDF 的能力链。探测网卡时不能重置已经在用的块设备。
fn probe_virtio(dev: &crate::bus::pci::Dev) -> ProbeOutcome {
    match crate::virtio::common_bar(dev) {
        Ok(_) => ProbeOutcome::Claimed,
        Err(_) => ProbeOutcome::NotMine,
    }
}

/// NVMe 的 probe 适配器：`class=0x01, subclass=0x08`。
///
/// **门控在 `nvme` 特性下**：那个模块本身是 `#[cfg(feature = "nvme")]` 的。
#[cfg(feature = "nvme")]
fn probe_nvme(_dev: &crate::bus::pci::Dev) -> ProbeOutcome {
    match crate::driver::nvme::init() {
        Ok(_) => ProbeOutcome::Claimed,
        Err(_) => ProbeOutcome::NotMine,
    }
}

/// xHCI 的 probe 适配器：`class=0x0c, subclass=0x03`（USB 控制器，ADR-210）。
///
/// ## 今天只做「读能力寄存器并校验」
///
/// 控制器初始化序列（ADR-209 的 `plan_init`）**还没接到真设备** ——
/// 那一步要真的写 USBCMD/CRCR/DCBAAP，且要等 CNR=0，属于下一层。
///
/// 今天证的是：**设备在、BAR 能映射、CAP 能读出且形状合法**。
/// 这三件事任一失败都回 `NotMine`（让别的驱动试），而不是 `Failed` ——
/// 因为「读不到能力寄存器」可能只是这一台设备还没上电。
#[cfg(feature = "xhci")]
fn probe_xhci(dev: &crate::bus::pci::Dev) -> ProbeOutcome {
    match crate::driver::xhci::probe_device(dev) {
        Ok(_) => ProbeOutcome::Claimed,
        Err(_) => ProbeOutcome::NotMine,
    }
}

/// 注册全部内置驱动（ADR-196）。**启动期调一次**。
///
/// 返回注册成功的个数；表满或重复注册由调用方看返回值（不静默）。
pub fn register_builtin() -> usize {
    let mut n = 0;
    if register(DriverEntry {
        name: "ahci",
        rule: MatchRule::new(0x01, 0x06),
        probe: probe_ahci,
    }) {
        n += 1;
    }
    // virtio-blk：class 0x01 subclass 0x00（SCSI/其它块设备）
    if register(DriverEntry {
        name: "virtio-blk",
        rule: MatchRule::new(0x01, 0x00),
        probe: probe_virtio,
    }) {
        n += 1;
    }
    // virtio-net：class 0x02 subclass 0x00（以太网）
    if register(DriverEntry {
        name: "virtio-net",
        rule: MatchRule::new(0x02, 0x00),
        probe: probe_virtio,
    }) {
        n += 1;
    }
    // xHCI：class 0x0c subclass 0x03（USB 控制器，ADR-210）
    #[cfg(feature = "xhci")]
    if register(DriverEntry {
        name: "xhci",
        rule: MatchRule::new(0x0c, 0x03),
        probe: probe_xhci,
    }) {
        n += 1;
    }
    // NVMe：class 0x01 subclass 0x08（门控在 `nvme` 特性下）
    #[cfg(feature = "nvme")]
    if register(DriverEntry {
        name: "nvme",
        rule: MatchRule::new(0x01, 0x08),
        probe: probe_nvme,
    }) {
        n += 1;
    }
    n
}

/// 有多少条规则会匹配 `(class, subclass)`（ADR-196 的启动期记录用）。
///
/// **不 probe**：只数规则。启动路径不该为了打一行日志去动设备。
pub fn matching_rules(class: u8, subclass: u8) -> usize {
    let mut g = REGISTRY.lock();
    let r = g.get();
    r.entries
        .iter()
        .flatten()
        .filter(|e| e.rule.class == class && (e.rule.any_subclass || e.rule.subclass == subclass))
        .count()
}
