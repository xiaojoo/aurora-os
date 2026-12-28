//! M2：页表接管 + 物理内存分配 + 映射与所有权。
//!
//! 接管策略的四条依据（协议原文与实测，不是偏好）：
//! * Limine 的页表与它的栈都在 **bootloader 可回收内存**里 ⇒ 建自己的 PML4，一次切换。
//! * 切换后能访问的只有「内核镜像 ∪ HHDM」⇒ 切 CR3 **之前**先把 rsp 挪进 .bss 的启动栈。
//! * rev>=4 保证 HHDM 覆盖 usable / reclaimable / ACPI / 内核镜像 / 帧缓冲 ⇒ 切换后启动信息仍可读；
//!   但**内存映射表要先拷进本模块**，之后才允许回收可回收内存。
//! * HHDM 用 2 MiB 大页（512 MiB 按 4 KiB 铺要 13 万个 PTE），其余 4 KiB；
//!   手册"首期 4 KiB 基础页"指的是**分配粒度**，不约束区域映射。

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use crate::sync::{self, IrqGuard, IrqSpinLock};

use crate::limine;
use super::pcp::FrameCache;

extern "C" {
    static __text_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __bss_end: u8;
}

pub const PAGE: usize = 4096;
pub const LARGE_PAGE: u64 = 2 * 1024 * 1024;

// 页表项位（Intel SDM Vol.3A 4.5）
const P_PRESENT: u64 = 1 << 0;
const P_WRITE: u64 = 1 << 1;
const P_USER: u64 = 1 << 2;
/// PWT/PCD 与 PAT 位决定缓存类型。协议固定了 PAT 表（PROTOCOL.md「x86-64」一节原文：
/// PAT0=WB, PAT1=WT, **PAT2=UC-**, PAT3=UC, PAT4=WP, PAT5=WC），
/// 所以设备页只要 PCD=1、PWT=0、PAT=0 就落在 UC- ——对 LAPIC / I/O APIC 的 MMIO 够用。
const P_PWT: u64 = 1 << 3;
const P_PCD: u64 = 1 << 4;
/// 4 KiB 叶子的 PAT 选择位（bit7）。与 `P_HUGE` 同号：大页在 bit7 是页大小，
/// 4 KiB 叶子在 bit7 才是 PAT；本内核不在大页上设 PAT，故两者不会同时出现。
const P_PAT: u64 = 1 << 7;
const P_HUGE: u64 = 1 << 7;
/// **软件位**：这一页是 COW 页（ADR-177 切片 2）。硬件不解释 bit 9–11，
/// 由内核自己用。选 bit 9 而不是 AVL 之外的位置：Intel SDM Vol.3A 4.5 明写
/// bit 9–11 对软件可用，且现有代码只用了 0/1/2/3/4/7/63，9 是空的。
///
/// **为什么必须有这个位**：COW 页与"普通只读页"在硬件看来**完全一样**
/// （都是 P_WRITE=0 的可读页）。没有这个位，缺页处理就分不清
/// "用户真去写一个只读页（该杀）"和"用户写一个共享页（该复制）"——
/// 分不清的后果是把正常程序杀掉，或者把该杀的程序放过去改了别人的页。
const P_COW: u64 = 1 << 9;
const P_NX: u64 = 1 << 63;
const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// 接管前唯一的物理页来源：静态数组，属于内核镜像，切换后仍映射。
///
/// 容量按 `MAX_PHYS_COVER`（4 GiB）的最坏情况推，不是按本机实测拍：
/// PML4 1 页 + 镜像侧 PDPT/PD/PT 3 页 + HHDM 每 1 GiB 一对 PDPT/PD（4 GiB → 8 页）
/// = **12**，取两倍余量定 24。本机（usable 顶到 503 MiB）实测用 6 页，
/// 这个数字每次启动都打进日志（`pool=`），所以余量是真余量而不是猜测。
/// 用尽不会静默：`early_frame` 先打印再返回 None → `take_over` 以 Err 结束 → 判定 37。
// ADR-178 连带：从 24 抬到 128。
//
// 为什么必须抬：这个池装的是**映射内核镜像**用的页表页（每张 4 KiB 表覆盖 2 MiB）。
// 容量基线扩到 32768 进程后，handles 档的内核 ELF 从 11.6 MiB 涨到 43.9 MiB
// ⇒ 需要约 25 张叶表，而池只有 24 页，**正好卡在边界上**。
// 实测后果（run-9843）：`early page-table pool exhausted (24 pages)` →
// `mm::take_over failed: OutOfMemory` → 判定 37（BOOT-INVALID）。
//
// 为什么是 128 而不是 32：内核大小会继续随容量增长，每次只抬到「刚好够」
// 就会在下一个容量改动时再撞一次。128 页 = 512 KiB（池在 .bss，代价可接受），
// 给到约 256 MiB 内核的余量。
//
// 每次启动都会把实际用量打进日志（`pool=`），余量是真余量不是猜测。
const EARLY_POOL_PAGES: usize = 128;
/// 位图覆盖 4 GiB；超出部分本里程碑明确不支持（BACKLOG 已记）
/// **ADR-451**：引导期位图的**保证覆盖下限**（不是上限）。
///
/// 它只约束 `bitmap` 数组的大小，而位图**只在 `FrameInfo` 接管前使用**
/// （`bit_get`/`bit_set` 的全部调用点都在 `!active` 分支）。
/// 接管后由 `FrameInfo`（**运行时分配**，`frame_info_frames = limit`）负责，**不受 4 GiB 限制**。
///
/// 超 4 GiB 的帧在引导期会被 `bit_get` 当成「已用」（越界返 `true`）——
/// **那是保守的正确行为**：宁可引导期不用，也不越界写。
const MAX_PHYS_COVER_MIN: u64 = 4 * 1024 * 1024 * 1024;
/// **旧名保留**：容量基线登记与门禁按这个名字对账（ADR-450）。
const MAX_PHYS_COVER: u64 = MAX_PHYS_COVER_MIN;
const BITMAP_WORDS: usize = (MAX_PHYS_COVER_MIN as usize / PAGE) / 64;
const MAX_REGIONS: usize = 96;

/// 每帧元数据（ADR-063，W2 P1a）。P1a 阶段它是**影子**：位图仍驱动分配，
/// 它在 init_allocator 两阶段引导里被填好并与位图逐帧对账；P1b 才让它接管分配/释放。
/// `refcnt==0` ⇔ 自由（取代位图的 free 位）；`>=1` ⇔ 活着的主人个数。
#[repr(C)]
struct FrameInfo {
    refcnt: AtomicU32,
    flags: u8,
    owner: ModuleId,
}
const FI_FREE: u8 = 0;
const FI_USED: u8 = 1;
const FI_PINNED: u8 = 2;
/// S4c（ADR-116）：这一帧已经作为**可执行映像**交给过 16 号，此后任何 VMO 写都不许碰它
/// （TOCTOU 封存）。`fi_set_used` 在分配/归还时重写 flags，所以帧被回收再发出去时不带封印。
const FI_SEALED: u8 = 4;
/// ADR-864：这一帧暂存在某个 per-CPU order-0 缓存栈里（refcnt 仍为 0）。
/// 全局扫描器必须跳过它；只有缓存弹出或清空时由 `mm` 自己清掉这一位。
const FI_CACHED: u8 = 8;
/// 本内核的 CPU 槽数（与 arch 的 MAX_CPUS 同一来源）；memory 内定长每 CPU 数组共用，避免重复散写 arch 路径。
const MEM_CPU_SLOTS: usize = crate::arch::x86_64::cpu::MAX_CPUS;
const FRAME_INFO_BYTES: usize = core::mem::size_of::<FrameInfo>();
/// VA 保留登记表容量。**memory 拥有的固定上限**（ADR-065 supersede ADR-041 的派生公式）：
/// 定长 256 + 空闲位图，给 W3 每进程 VA 保留留余量。旧派生公式 `MAX_CPUS*MAX_TASKS_SUPPORTED+16`
/// （当时 8×8+16=80）在 M4 开用户态后就撞过 `L4: VA 保留登记表已满`；24 更是 M2 旧值。
/// 容量与 sched 任务槽策略解耦——`MAX_TASKS_SUPPORTED` 仍管"sched 每 CPU 最多几个任务"的契约
/// （sched.rs 的 const 断言），不再派生 VA 容量。W3 P3 随 sched 的 8→9 同步抬到 9（Q2 裁决），
/// **VA 表仍是 256，不跟着派生**：每任务栈占 5 页 VA，9×8=72 条满配也只用 72 格。
/// 登记不下时**明确失败**而不是发一条没登记的 VA（见 alloc_va_range 的注释）。
/// **2026-11-20（ADR-165）：9 → 12**，随 `sched::MAX_TASKS` 一起抬。
///
/// 这两个数是 memory 与 sched 之间的**容量契约**：`sched/mod.rs` 有编译期断言
/// `assert!(MAX_TASKS <= MAX_TASKS_SUPPORTED)`，所以改一边不改另一边会当场编译失败
/// ——那道断言存在的意义就是逼两边一起改。
///
/// **`MAX_VA_RESERVATIONS` 不跟着派生**（ADR-065 已解耦）：每任务栈占 5 页 VA，
/// 12×8 = 96 条仍远小于 256。
pub const MAX_TASKS_SUPPORTED: usize = 256;
const MAX_VA_RESERVATIONS: usize = 65536;
/// 占用位图字数（bit i=1 表示槽 i 已用）。所有访问都在 VMM 锁内，普通 u64 即可（非原子）。
const VA_BITMAP_WORDS: usize = MAX_VA_RESERVATIONS / 64;
// 位图按整 word 找空槽，容量必须是 64 的倍数，否则末 word 会找出越界槽号。
const _: () = assert!(MAX_VA_RESERVATIONS % 64 == 0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysAddr(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct VirtAddr(pub u64);

impl VirtAddr {
    /// 拒绝非规范地址：高 17 位必须是第 47 位的符号扩展
    pub const fn new(a: u64) -> Option<Self> {
        let top = a >> 47;
        if top == 0 || top == 0x1_FFFF {
            Some(Self(a))
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmError {
    OutOfMemory,
    InvalidAddress,
    Misaligned,
    AlreadyMapped,
    /// 目标 VA 落在一个 2 MiB 大页之内：想在这里铺 4 KiB 叶子，就必须先把大页拆开。
    /// 本里程碑**没有**实现拆分，所以这是一条明确的拒绝，不是"再等等就好"。
    HugeConflict,
    NotMapped,
    DoubleFree,
    /// 台账发现某模块归还的比借出的多：所有权判定已经被绕过（或重复释放走了没登记的路）
    UnbalancedFree,
    WxViolation,
    /// 叶子写了 U/S=1，但**上级表项不让 ring3 走到它**（逐级相与的规则见 walk_leaf）。
    /// 这条必须是**明确失败**而不是"映射成功但用户态一碰就 #PF"：后者的现场
    /// 长得像用户态入口写错了，M4-1 就是这样白排了一次。
    UserChainBlocked,
    NotInit,
    Unsupported,
    /// 已有非内核地址空间存在之后，再往**内核半区**铺新映射（ADR-070 决策 2 的冻结前置）。
    /// 这不是资源不够，是契约违例：内核半区在第一个 AS 创建时就定形，之后只许读。
    KernelHalfFrozen,
    /// 句柄指的 AS 槽已经不存在（ADR-074：柄先丢、映射后丢的契约被反着用了）。
    NoSuchAspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModuleId(pub u16);

pub const MOD_BOOT: ModuleId = ModuleId(1);
pub const MOD_STACK: ModuleId = ModuleId(2);
pub const MOD_TEST: ModuleId = ModuleId(3);
/// 非内核地址空间自己的页表页（ADR-070 决策 6 / BACKLOG §147）。
/// 与 `MOD_BOOT` 的区别就是"有没有主人"：boot 的表页永不归还（内核生命期），
/// 这里的表页在 AS 销毁时经 `frame_put` 归还，台账 live 必须回基线。
pub const MOD_AS_PT: ModuleId = ModuleId(18);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageFlags {
    writable: bool,
    executable: bool,
    user: bool,
    /// 设备/MMIO 页：PCD=1 → 缓存类型 UC-（PAT2）。
    /// 用它的是 LAPIC(0xFEE00000) 与 I/O APIC(0xFEC00000) 这类**寄存器窗口**：
    /// 缓存了的寄存器读出来是旧值，写可能被合并，表现是"中断偶发丢失"这种最难查的故障。
    device: bool,
    /// **写合并帧缓冲**：PAT=1、PWT=1、PCD=0 → PAT5=WC。
    /// 只给线性显存写路径用；绝不能给寄存器窗口用（写延迟合并会改设备语义）。
    /// PAT5 的 WC 类型由 `cpu::init_pat()` 在每核写 IA32_PAT 明确建立，不靠复位默认值。
    wc: bool,
}

impl PageFlags {
    /// W^X 在构造时强制：同时可写与可执行直接失败
    pub const fn new(writable: bool, executable: bool, user: bool) -> Result<Self, MmError> {
        if writable && executable {
            return Err(MmError::WxViolation);
        }
        Ok(Self { writable, executable, user, device: false, wc: false })
    }
    pub const RX: PageFlags = PageFlags { writable: false, executable: true, user: false, device: false, wc: false };
    pub const RW: PageFlags = PageFlags { writable: true, executable: false, user: false, device: false, wc: false };
    /// 设备页一律不可执行、不给用户态，且不可缓存
    pub const DEVICE: PageFlags = PageFlags { writable: true, executable: false, user: false, device: true, wc: false };
    /// 帧缓冲写合并（PAT5=WC）：只写线性显存，不可执行、不给用户态。
    pub const MMIO_WC: PageFlags = PageFlags { writable: true, executable: false, user: false, device: false, wc: true };
    // 用户态组合（M4）。W^X 由 new() 强制，这两条就是它存在的理由：
    // 用户代码页永远不可写、用户数据/栈页永远不可执行。
    pub const USER_RX: PageFlags = PageFlags { writable: false, executable: true, user: true, device: false, wc: false };
    /// 只读且**不可执行**的用户页。第三条是必须的：只有 `USER_RX`/`USER_RW` 时，
    /// 加载器碰到 ELF 的 `r--` 段（`.rodata`）只能二选一——多给 X 或者多给 W，
    /// 两者都比容器要求宽，而"按容器给的最小权限"才是 §6.4 那条承诺的内容。
    pub const USER_R: PageFlags = PageFlags { writable: false, executable: false, user: true, device: false, wc: false };
    pub const USER_RW: PageFlags = PageFlags { writable: true, executable: false, user: true, device: false, wc: false };

    const fn bits(self) -> u64 {
        let mut b = P_PRESENT;
        if self.writable {
            b |= P_WRITE;
        }
        if self.user {
            b |= P_USER;
        }
        if self.device {
            b |= P_PCD;
        }
        if self.wc {
            // WC 的 PAT 索引是 5 = (PAT=1,PCD=0,PWT=1)，见 Intel SDM Vol.3A 表 12-3。
            b |= P_PAT | P_PWT;
        }
        if !self.executable {
            b |= P_NX;
        }
        b
    }
}

/// 拥有一段物理页：丢弃即释放
pub struct OwnedFrames {
    base: PhysAddr,
    order: u8,
    owner: ModuleId,
}

impl OwnedFrames {
    pub fn base(&self) -> PhysAddr {
        self.base
    }
    pub fn count(&self) -> usize {
        1usize << self.order
    }
    pub fn owner(&self) -> ModuleId {
        self.owner
    }
}

impl Drop for OwnedFrames {
    fn drop(&mut self) {
        if let Err(e) = phys_free(self.base, self.order, self.owner) {
            // Drop 里错误无法向上传播，所以按 §9.2 直接升 L4：
            // 继续运行等于让同一物理页同时属于两个所有者
            free_violation(e, self.base, self.owner);
        }
    }
}

/// 一段生效中的映射；丢弃即解映射并把物理页所有权还回来（§6.3 R13）
pub struct Mapping {
    virt: VirtAddr,
    frames: Option<OwnedFrames>,
}

impl Mapping {
    pub fn virt(&self) -> VirtAddr {
        self.virt
    }
    pub fn is_none_mapped(&self) -> bool {
        self.frames.is_none()
    }
}


/// **容器段被解映射的次数**（ADR-228，只用于偶发取证）。
///
/// 为什么是原子量而不是日志：ADR-227 实测 `log_info!` 会让 `t_fs_open_ring3`
/// 的偶发消失（heisenbug）。原子自增不写串口、不取锁、不分配，
/// 对时序的影响小到可忽略，而判据能直接读它。
///
/// **只在 `unmap-trace` 特性下有值**，默认档恒为 0。
static CONTAINER_UNMAPS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 读「容器段被解映射的次数」（ADR-228）。
///
/// 判据用法：窗口开始时读一次、结束时再读一次，差值为 0 说明
/// 窗口内没有任何 `Mapping` 落在容器段被 drop。
pub fn container_unmaps() -> u32 {
    CONTAINER_UNMAPS.load(core::sync::atomic::Ordering::Relaxed)
}
impl Drop for Mapping {
    fn drop(&mut self) {
        let Some(frames) = self.frames.take() else { return };
        // 解映射必须用**当初映射时的那个 VA**。曾经写成 frames.base.into_va(...)，
        // 那清掉的是 HHDM 别名下的表项，真实映射原封不动地留着——测试报
        // “解映射后仍已映射”才暴露。
        {
            let _g = vmm();
            // **ADR-228：容器段的解映射计数（不写串口）**。
            //
            // ADR-227 证明：`log_info!` 那一行会让偶发消失（heisenbug）。
            // 所以这里改成**纯原子自增** —— 不写串口、不取锁、不分配，
            // 时序影响降到最小，判据在窗口结束时读这个计数。
            //
            // 只在 `unmap-trace` 特性下、且只覆盖 fileprobe 的两个 LOAD 段。
            #[cfg(feature = "unmap-trace")]
            if self.virt.0 >= 0x1000_c0000 && self.virt.0 < 0x1000_d0000 {
                CONTAINER_UNMAPS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            }
            unmap_pages(self.virt, frames.count());
            // **VA 保留跟着映射一起放手**（M4-2 的任务退出需要它）。不放手的话，
            // 反复 exec/exit 会把 `MAX_VA_RESERVATIONS` 吃光，表现是
            // `L4: VA 保留登记表已满` —— 一个进程生命周期的问题被报成内核故障。
            // 放在这把锁里面而不是再取一次锁：`IrqSpinLock` 的重入检测会把
            // "同一上下文再拿一次 VMM"当场升 L4（§7.1 R16 的注入就验这条）。
            release_va_locked(self.virt.0);
        }
        // 物理页在 VMM 释放之后才归还：顺序反过来也合法（20 之内叫 30），
        // 但写清楚更省事——`unmap` 之后这块页表项已经不存在，归还时机不该再依赖锁序。
        drop(frames);
    }
}

impl PhysAddr {
    /// HHDM 别名下的虚地址（只在已经确认该帧被 HHDM 覆盖时使用）
    pub fn via_hhdm(self) -> VirtAddr {
        VirtAddr(self.0 + hhdm())
    }
}

#[derive(Clone, Copy)]
#[repr(C, align(4096))]
struct Page([u64; 512]);

#[derive(Debug, Clone, Copy)]
pub struct Region {
    pub base: u64,
    pub length: u64,
    pub kind: limine::MemmapType,
    /// 现在就可以自由分配的 Usable 区间
    pub usable: bool,
    /// bootloader 信息区。**默认不回收**：协议原文说这些区域里可能还住着
    /// 硬件在用的东西（"or, in some cases, hardware, such as for MP trampolines"），
    /// 并且要求可执行文件"make absolutely sure that no data contained in these
    /// regions is still needed"之后才回收。实测：加了 MP 请求之后 AP 是被
    /// bootloader 停在这些区域里的，我们一写过去就是三重故障 -> QEMU 以 0 退出。
    pub boot_reclaimable: bool,
}

#[derive(Clone, Copy)]
struct VaReservation {
    base: u64,
    len: u64,
    // 占用与否由 State.va_used 位图决定（ADR-065，单一真相），这里不再存 used。
}

#[repr(C)]
struct State {
    early_pool: [Page; EARLY_POOL_PAGES],
    early_used: usize,
    /// 镜像 VA 起点与物理基址：早期池在 .bss 内，它的物理地址只能靠这两个值算出来
    img_va_lo: u64,
    img_phys_lo: u64,
    pml4_phys: u64,
    boot_stack: [u8; 64 * 1024],
    region_count: usize,
    /// VA 保留项数组的 HHDM 虚地址（0 = 还没 bootstrap，ADR-179 补记三）。
    ///
    /// **为什么不在 State 里给定长数组**：`MAX_VA_RESERVATIONS=65536` 时
    /// `[VaReservation; 65536]` 是 **1 MiB**，`State` 在 `.bss` 里，
    /// 于是又回到 ADR-179 那个「.bss 推高镜像布局」的问题（实测 65536 时
    /// 连跑 6 次 0 次通过，4096 时 5 次通过）。
    ///
    /// 改成运行时分配后，容量不再进 `.bss`。
    va_res_ptr: AtomicU64,
    /// VA 槽占用位图（bit i=1 表示槽 i 已用，ADR-065）。访问都在 VMM 锁内，普通 u64。
    va_used: [u64; VA_BITMAP_WORDS],
    hhdm: u64,
    max_phys: u64,
    bitmap: [AtomicU64; BITMAP_WORDS],
    free_frames: AtomicUsize,
    total_frames: AtomicUsize,
    ready: AtomicBool,
    /// FrameInfo 影子数组的 HHDM 虚地址（0 = 未引导）；P1a 由 init_allocator 分出并填充。
    frame_info: AtomicU64,
    frame_info_frames: usize,
    /// 每 CPU order-0 页帧缓存（ADR-864）：与 PMM 锁同一临界区，不另设锁。
    pcp: [FrameCache<PCP_CAP>; MEM_CPU_SLOTS],
}

struct StateCell(UnsafeCell<State>);
// SAFETY: 单核、IF=0 的启动与测试路径内使用；M3b 起 AP 前必须换成带锁版本。
// 这个前提是整个模块的前提，不是局部实现细节。
unsafe impl Sync for StateCell {}

static S: StateCell = StateCell(UnsafeCell::new(State {
    early_pool: [Page([0; 512]); EARLY_POOL_PAGES],
    early_used: 0,
    img_va_lo: 0,
    img_phys_lo: 0,
    pml4_phys: 0,
    boot_stack: [0u8; 64 * 1024],
    region_count: 0,
    va_res_ptr: AtomicU64::new(0),
    va_used: [0; VA_BITMAP_WORDS],
    hhdm: 0,
    max_phys: 0,
    bitmap: [const { AtomicU64::new(0) }; BITMAP_WORDS],
    free_frames: AtomicUsize::new(0),
    total_frames: AtomicUsize::new(0),
    ready: AtomicBool::new(false),
    frame_info: AtomicU64::new(0),
    frame_info_frames: 0,
    pcp: [FrameCache::new(); MEM_CPU_SLOTS],
}));

/// memmap 副本单独成一个 static。
///
/// 理由不是审美，是实测：`MemmapType::Reserved` 的判别值是 1（0 是 Usable，
/// 这是协议规定的），所以只要这个非零初值留在 State 里，LLVM 就把**整个 1.8 MiB**
/// 的 State 降级成有文件内容的 `.data`——`objdump -h` 量到 .data=0x1c3068 / .bss=0x100，
/// 拆开后 .data=0x1318 / .bss=0x1c1100。镜像里少背着 1.8 MiB 的零字节走。
#[repr(C, align(64))]
struct RegionsCell(UnsafeCell<[Region; MAX_REGIONS]>);
// SAFETY: 与 StateCell 同一条前提（单核 + IF=0）
unsafe impl Sync for RegionsCell {}

static REGIONS: RegionsCell = RegionsCell(UnsafeCell::new(
    [Region { base: 0, length: 0, kind: limine::MemmapType::Reserved, usable: false, boot_reclaimable: false }; MAX_REGIONS],
));

/// 取 memmap 副本。**只能读 `..region_count()`**：后面的槽位是占位的 Reserved。
#[inline]
fn regs() -> &'static mut [Region; MAX_REGIONS] {
    unsafe { &mut *REGIONS.0.get() }
}

/// 取可变状态。
///
/// SAFETY: 见 StateCell——单核 + IF=0，不存在并发访问；调用方不得持有跨越
/// 其它 mm 调用的引用（本模块内部已按值传递标量规避）。
#[inline]
fn s() -> &'static mut State {
    unsafe { &mut *S.0.get() }
}

const fn align_up(v: u64, a: u64) -> u64 {
    (v + a - 1) & !(a - 1)
}

fn idx(va: u64, level: u8) -> usize {
    ((va >> (12 + 9 * level as u64)) & 0x1ff) as usize
}

/// 内核镜像在物理内存里的**末尾**（ADR-179 补记四）。
///
/// ## 为什么需要它
///
/// ADR-179 用 `max_phys / 2` 作「避开 bootloader 低端区」的起点。那在 512 MiB 机器上
/// 是 256 MiB —— 而 `fs-open` 档的镜像 `phys_base` 已经到 353 MiB，**镜像本身就跨过了
/// 那条线**。于是 `phys_alloc_above(256 MiB)` 向上找 8 MiB 连续块时撞上镜像 ⇒
/// `handle::init 引导失败 OutOfMemory`（实测 `handles,fs-open` 档 BOOT-INVALID）。
///
/// 正确的起点是**镜像末尾**：它一定在镜像之后，也一定在 bootloader 区之上
/// （bootloader 区在镜像之前）。
///
/// 返回 `None` = 镜像边界还没定（`init_allocator` 之前）。
pub fn image_phys_end() -> Option<u64> {
    let st = s();
    if st.img_phys_lo == 0 || st.img_va_lo == 0 {
        return None;
    }
    // 镜像的 VA 末尾 = 链接器给的 `__bss_end`（`.bss` 之后就是镜像末尾）。
    // `kernel/linker.ld` 里有 `PROVIDE(__bss_end = .)`，实测那个符号存在。
    extern "C" {
        static __bss_end: u8;
    }
    // SAFETY: `__bss_end` 是链接器符号，取它的**地址**不是读它的内容。
    let end_va = unsafe { &__bss_end as *const u8 as u64 };
    if end_va < st.img_va_lo {
        return None;
    }
    Some(st.img_phys_lo + (end_va - st.img_va_lo))
}

pub(crate) fn image_phys_of(va: u64) -> Option<u64> {
    let st = s();
    if st.img_phys_lo == 0 || st.img_va_lo == 0 {
        return None;
    }
    let base = &raw const __text_start as u64;
    let offset = va.checked_sub(base)?;
    let phys = st.img_phys_lo.checked_add(offset)?;
    (phys < image_phys_end()?).then_some(phys)
}

#[cfg(feature = "kdump")]
pub fn image_phys_base() -> Option<u64> {
    let st = s();
    (st.img_phys_lo != 0 && st.img_va_lo != 0).then_some(st.img_phys_lo)
}

#[cfg(feature = "kdump")]
pub fn map_capture(va: u64, phys: u64, pages: usize) -> Result<(), MmError> {
    if !is_ready() || pages == 0 {
        return Err(MmError::NotInit);
    }
    let bytes = (pages as u64).checked_mul(PAGE as u64).ok_or(MmError::InvalidAddress)?;
    let end_va = va.checked_add(bytes).ok_or(MmError::InvalidAddress)?;
    let end_pa = phys.checked_add(bytes).ok_or(MmError::InvalidAddress)?;
    if VirtAddr::new(end_va - 1).is_none() || end_pa > s().max_phys {
        return Err(MmError::InvalidAddress);
    }
    let _g = vmm();
    for k in 0..pages {
        let flags = if k * PAGE < aurora_capture::CAPTURE_TEXT_BYTES {
            PageFlags::RX
        } else {
            PageFlags::RW
        };
        set_leaf(va + k as u64 * PAGE as u64, phys + k as u64 * PAGE as u64 | flags.bits(), false, false)?;
    }
    MAPPED_PAGES.fetch_add(pages, Ordering::Relaxed);
    Ok(())
}

pub fn hhdm() -> u64 {
    s().hhdm
}
/// **ADR-453**：HHDM 已铺 2 MiB 大页的**末尾**（不含）。
///
/// 它不等于 `max_phys`：建设代码（`:1113`）用的是
/// `align_up(map_top, LARGE_PAGE)`，而 `map_top` 来自 memmap 的最高可用页，
/// `max_phys` 则是 `align_up(map_top, PAGE)`。**两者差一个大页取整。**
///
/// 判据要在 HHDM 大页里找块尾页，**必须用这个值**，
/// 否则算出来的块可能压根没被大页覆盖（ADR-453 实测）。
pub fn hhdm_huge_end() -> u64 {
    align_up(s().max_phys, LARGE_PAGE)
}
pub fn max_phys() -> u64 {
    s().max_phys
}
pub fn is_ready() -> bool {
    s().ready.load(Ordering::Relaxed)
}
pub fn free_frames() -> usize {
    s().free_frames.load(Ordering::Relaxed)
}
pub fn total_frames() -> usize {
    s().total_frames.load(Ordering::Relaxed)
}
pub fn usable_bytes() -> u64 {
    let n = s().region_count;
    let mut sum = 0u64;
    for r in &regs()[..n] {
        if r.usable {
            sum += r.length;
        }
    }
    sum
}

/// bootloader 信息区有多大：这部分现在是"扣着的钱"，M3b 处理完 AP 才该放出来。
/// 报出来是为了让这笔代价是可观察的数字，而不是一个看不见的决定。
pub fn boot_reclaimable_bytes() -> u64 {
    let n = s().region_count;
    let mut sum = 0u64;
    for r in &regs()[..n] {
        if r.boot_reclaimable {
            sum += r.length;
        }
    }
    sum
}

/// 已经回收过的 bootloader 区数（幂等哨兵）
static BOOT_RECLAIMED: AtomicBool = AtomicBool::new(false);

/// **显式**回收全部 bootloader 信息区。调用前提：已经确认这些区域里没有任何
/// 还在被使用的东西——具体到本机，就是"所有 AP 都已经从 bootloader 给的启动栈上
/// 走开"。M3b 之前不该有人调用它；留在这里是因为"默认不回收"必须是**可关的**，
/// 否则就变成"永远浪费这 几 MiB"，那也是一种没有依据的决定。
#[must_use = "回收了多少帧是要记进内存账的数字，丢弃它等于没记账"]
pub fn reclaim_bootloader_regions() -> usize {
    if BOOT_RECLAIMED.swap(true, Ordering::AcqRel) {
        return 0;
    }
    let _g = pmm();
    let n = s().region_count;
    let limit = s().max_phys / PAGE as u64;
    let mut freed = 0usize;
    for r in &regs()[..n] {
        if !r.boot_reclaimable {
            continue;
        }
        let first = r.base / PAGE as u64;
        for f in first..first + r.length.div_ceil(PAGE as u64) {
            if f < limit && bit_get(f) {
                bit_set(f, false);
                freed += 1;
                s().free_frames.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    freed
}
pub fn region(i: usize) -> Option<Region> {
    let n = s().region_count;
    (i < n).then(|| regs()[i])
}

pub fn region_count() -> usize {
    s().region_count
}

// --------------------------------------------------------- VA 保留登记
//
// 规则：**取新 VA 的唯一入口是 `alloc_va_range`**，找到空闲段就顺手登记；登记过的不再发出。
// 为什么必须是登记而不是"查页表看有没有映射"：`find_unmapped_*` 与堆各自只看页表，
// 会把同一段 VA 各自当成空闲发出去（双重记账）。现场与实测见 §6.3 的 VA 保留那一节。
// 保留区间现在由 `Mapping::drop` 按**包含**关系放手（见 `release_va_locked`）。

/// `va` 落在某条保留里时返回 `(base, end)`；ADR-721 起两因要分开报。
fn reserved_range(va: u64) -> Option<(u64, u64)> {
    let st = s();
    // **与 `release_va_locked` 同一套位图批扫**（ADR-207）。
    //
    // 这里原来是 `for i in 0..MAX_VA_RESERVATIONS` 逐项查 —— `MAX_VA_RESERVATIONS`
    // 从 256 提到 65536 之后，最坏迭代数涨了 256 倍，而**本函数在某些路径上持 VMM 锁**。
    //
    // `release_va_locked` 的注释（ADR-179 补记二）早就记过同一个教训并改成了批扫，
    // **但这里漏了** —— 实测 `t_sdkdemo` 4/10 红，日志里反复出现
    // `va: 保留 0x100002000(+12288B) 第 2 页仍已映射，不放手`。
    //
    // 位图里 0 表示该 word 的 64 个槽全空 —— 直接跳过。实际在用的保留数是个位数到几十，
    // 批扫把迭代数从 65536 降到 ~1。
    for w in 0..VA_BITMAP_WORDS {
        let word = st.va_used[w];
        if word == 0 {
            continue;
        }
        for b in 0..64usize {
            if word >> b & 1 == 0 {
                continue;
            }
            let i = w * 64 + b;
            let r = &va_res_slice()[i];
            if va >= r.base && va < r.base + r.len {
                return Some((r.base, r.base + r.len));
            }
        }
    }
    None
}

/// `va` 落在某条保留里时返回该保留的末（不含），否则 0
fn reserved_end(va: u64) -> u64 {
    reserved_range(va).map_or(0, |r| r.1)
}

/// `[va, va+want)` 与任一已登记保留相交时，返回所有相交保留里最靠后的末（不含），否则 0。
///
/// **只看起点不够**（修复⑪，2026-12-18）：若候选窗的起点恰在某条保留之前、窗尾跨进
/// 保留里，旧 `alloc_va_range_in` 只查 `reserved_end(va)==0` 且逐页 `is_mapped`（保留内
/// 未映射页不算 busy）就放行，造出两条重叠保留。随后 drop 时 `release_va_locked`
/// 按位图第一条包含它的保留认账，另一条永无归还机会 ⇒ 计数永久 +1。
/// 50131094721 P7（run-102）的 `t_q2_workload_slots va23->24` 正是此形：先有 16 MiB
/// 保留（`t_mm_huge_2m` 试探窗，基址前恰剩一页空洞），再有一个 9 页任务栈从空洞起
/// 跨进保留，drop 时被认成 16 MiB 那条（第 335 页仍已映射，不放手）⇒ 小保留泄漏。
fn overlap_reserved_end(va: u64, want: u64) -> u64 {
    let st = s();
    let Some(end) = va.checked_add(want) else { return 0 };
    let mut skip = 0u64;
    for w in 0..VA_BITMAP_WORDS {
        let word = st.va_used[w];
        if word == 0 {
            continue;
        }
        for b in 0..64usize {
            if word >> b & 1 == 0 {
                continue;
            }
            let r = &va_res_slice()[w * 64 + b];
            let r_end = r.base.saturating_add(r.len);
            if va < r_end && r.base < end && r_end > skip {
                skip = r_end;
            }
        }
    }
    skip
}

/// **ADR-729 打点**：`va` 落在哪条保留里（`(base, end)`）——判据要能说"谁登记了它"。
/// 只读查询；ktests 用（不产生新的环内边）。
pub(crate) fn reserved_span(va: u64) -> Option<(u64, u64)> {
    let _g = vmm();
    reserved_range(va)
}

/// 归还一段 VA 保留。**只有当整条保留里一页都没有映射了才真的放手**。
///
/// 这条检查不是洁癖：今天保留与映射大多是 1:1，但"保留 5 页只映射 4 页"
/// （任务栈 + guard 页）这种形状已经存在，"一段保留里铺多个映射"也一定会出现。
/// 少了这道检查，放手就会让下一次 `alloc_va_range` 把**还有主人正在用**的地址发出去——
/// 那正是 M2-b 立登记表要防的同一条错法，只是换了方向（先发给两个人，而第一个还在用）。
/// 不放手就返回 false，由调用方的日志/用例判据暴露，而不是静默留着一条没人用的保留。
///
/// 前置：调用方**已经**持有 VMM 锁（`Mapping::drop` 就是这种调用点）。
fn release_va_locked(base: u64) -> bool {
    let st = s();
    let mut idx = usize::MAX;
    let mut len = 0u64;
    // **按"包含"找，不按"基址相等"找**。`KT_TASK_EXIT` 第一版就是栽在这里：
    // 任务栈与用户栈都是"保留 5 页 / 2 页，只映射上面那几页"（低那一页是 guard，
    // 永不映射），所以 `Mapping` 手里的 `virt` 等于 `保留基址 + 一页`。
    // 按基址相等匹配的结果是那两条保留**永远还不回去**：`reservations` 每轮 +3 地涨，
    // 而页框（`live`）却是 0 —— 两个计数器各说对了一半，只看"重装能不能成功"根本看不出来。
    // **按 word 批扫，跳过全 0 的 word**（ADR-179 补记二的实测教训）：
    //
    // 原来写 `for i in 0..MAX_VA_RESERVATIONS`，逐项查位图。这个循环**在持 VMM 锁时**跑，
    // 而 `MAX_VA_RESERVATIONS` 从 256 提到 65536 之后，最坏迭代数涨了 256 倍 ⇒
    // 持锁时间显著变长 ⇒ 8 核竞争下其他 CPU 的 tick 等锁超时 ⇒ **级联失败**。
    //
    // 实测（同一 ELF 连跑 6 次）：
    //   MAX_VA_RESERVATIONS=65536 ⇒ PASS=2 FAIL=4（有一次 failed=65 的级联）
    //   MAX_VA_RESERVATIONS=4096  ⇒ PASS=5 FAIL=1
    //
    // 位图里 0 表示该 word 的 64 个槽全空——直接跳过，不必逐项查。
    // 实际在用的保留数是个位数到几十，所以这条批扫把迭代数从 65536 降到 ~1。
    for w in 0..VA_BITMAP_WORDS {
        let word = st.va_used[w];
        if word == 0 {
            continue;
        }
        for b in 0..64usize {
            if word >> b & 1 == 0 {
                continue;
            }
            let i = w * 64 + b;
            let r = &va_res_slice()[i];
            if base >= r.base && base < r.base + r.len {
                idx = i;
                len = r.len;
                break;
            }
        }
        if idx != usize::MAX {
            break;
        }
    }
    if idx == usize::MAX {
        return false;
    }
    // 放手要用**保留自己的基址**去逐页检查，不是用传进来的这个映射的基址
    let res_base = va_res_slice()[idx].base;
    let pages = len / PAGE as u64;
    for k in 0..pages {
        if is_mapped(res_base + k * PAGE as u64) {
            crate::log_warn!(
                "va: 保留 {:#x}(+{}B) 第 {} 页仍已映射，不放手（本次来自 {:#x}）",
                res_base, len, k, base
            );
            return false;
        }
    }
    st.va_used[idx / 64] &= !(1u64 << (idx % 64));
    va_res_slice()[idx].base = 0;
    va_res_slice()[idx].len = 0;
    VA_RELEASED.fetch_add(1, Ordering::Relaxed);
    true
}

/// 已经放手的保留条数（用例判"回收真的发生过"的第二台仪器：
/// 光看 `reservation_count()` 变小还不够，它也可能是别的路径没登记上）。
static VA_RELEASED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn va_released() -> u64 {
    VA_RELEASED.load(Ordering::Relaxed)
}

/// 带锁版本（给不在 VMM 临界区里的调用方与用例用）。
pub fn release_va(base: u64) -> bool {
    let _g = vmm();
    release_va_locked(base)
}

/// 某个 base 是否还登记着保留。用例靠它判断"退出的进程有没有把地址空间还回来"。
pub fn is_reserved(base: u64) -> bool {
    let _g = vmm();
    let st = s();
    (0..MAX_VA_RESERVATIONS).any(|i| {
        st.va_used[i / 64] >> (i % 64) & 1 == 1 && va_res_slice()[i].base == base
    })
}

pub fn reservation_count() -> usize {
    let _g = vmm();
    s().va_used.iter().map(|w| w.count_ones() as usize).sum()
}

/// VA 保留项数组的切片。**调用方必须持 VMM 锁**（与 `register_va`/`release_va` 同一前提）。
///
/// 未 bootstrap 时返回空切片 —— 那不是「没有保留」，而是「分配器还没起来」。
/// 启动路径在 `init_allocator` 之后调 `bootstrap_va_res()`，所以产品路径永远是非空的。
fn va_res_slice() -> &'static mut [VaReservation] {
    let st = s();
    let p = st.va_res_ptr.load(Ordering::Acquire);
    if p == 0 {
        return &mut [];
    }
    // SAFETY: 指针来自 `bootstrap_va_res` 的 `phys_alloc_above`（MOD_BOOT 连续帧、永不归还），
    // 长度恒为 MAX_VA_RESERVATIONS；调用方持 VMM 锁 ⇒ 独占。
    unsafe { core::slice::from_raw_parts_mut(p as *mut VaReservation, MAX_VA_RESERVATIONS) }
}

/// 引导 VA 保留项数组（ADR-179 补记三）。**必须在 `init_allocator` 之后、任何 `register_va` 之前**。
///
/// 分配失败往上传：`main` 走 `boot-invalid`。绝不允许空表继续跑（那样第一次
/// `register_va` 会静默失败，症状是「VA 发不出去」而不是「启动失败」）。
pub fn bootstrap_va_res() -> Result<(), MmError> {
    let _g = vmm();
    let bytes = MAX_VA_RESERVATIONS * core::mem::size_of::<VaReservation>();
    let pages = bytes.div_ceil(PAGE);
    if pages == 0 {
        return Ok(());
    }
    let order = (usize::BITS - 1 - pages.leading_zeros()) as u8;
    // 与句柄表同一修法：从 max_phys/2 之上分配，避开 bootloader 占用的低端区。
    // 同 `handle::init`：起点是镜像末尾（ADR-179 补记四）
    let min_phys = image_phys_end().unwrap_or_else(|| max_phys() / 2);
    let frames = phys_alloc_above(order, MOD_BOOT, min_phys)?;
    let base = frames.base().0;
    core::mem::forget(frames);
    let va = hhdm() + base;
    // SAFETY: va 指向刚分配的 2^order 个连续帧（>= MAX_VA_RESERVATIONS 个条目），
    // 启动期单核 IF=0、无并发；归 MOD_BOOT 永不归还。
    unsafe {
        let p = va as *mut VaReservation;
        for i in 0..MAX_VA_RESERVATIONS {
            core::ptr::write(p.add(i), VaReservation { base: 0, len: 0 });
        }
    }
    s().va_res_ptr.store(va, Ordering::Release);
    crate::log_info!("va: 保留项数组引导 base={:#x} len={} pages={}", va, MAX_VA_RESERVATIONS, pages);
    Ok(())
}

fn register_va(base: u64, len: u64) -> bool {
    let st = s();
    // 空闲位图找空槽（O(1) 定位）：4 个 word 里第一个非全 1 的，取反 trailing_zeros 即空位。
    for w in 0..VA_BITMAP_WORDS {
        if st.va_used[w] != u64::MAX {
            let b = (!st.va_used[w]).trailing_zeros() as usize;
            st.va_used[w] |= 1u64 << b;
            va_res_slice()[w * 64 + b] = VaReservation { base, len };
            return true;
        }
    }
    false
}

/// 用户态 VA 窗口的底部。
///
/// **为什么单独一段，而不是复用 `alloc_va_range` 那条内核前沿**：内核的 VA 全在高半区
/// （HHDM 之上）与引导期恒等映射里，那些链上的上级表项是为内核建的（U/S=0）。
/// 用户页要 ring3 可达，整条链都得带 U/S=1；把用户页塞进内核半区就只能靠放宽
/// **共享**的上级表项——那等于把整条内核映射的可达性一起拖进判据，风险远大于收益。
/// 取 4 GiB：正好在恒等映射（`0..max_phys`，本机 512 MiB）之上、属于低半区规范地址，
/// 而 PML4 下标 2 那一整条链是全新的，只可能被用户页用到。
pub const USER_VA_BASE: u64 = 0x0000_0001_0000_0000;
/// 用户窗口上界：1 TiB 为止。够用、且绝不越进高半区。
/// **加载器的窗口比容器的合法范围窄**：`elf::parse` 只要求"低半区"（<2^47），
/// 而加载器只把页装进 `[USER_VA_BASE, USER_VA_TOP)`——那条链上的上级表项必须由
/// 用户映射自己建（见 ADR-026），装到窗口外就得去放宽内核半区的共享条目。
pub const USER_VA_TOP: u64 = 0x0000_0100_0000_0000;
/// 用户窗口内**动态分配**的起点，把窗口切成两段：`[USER_VA_BASE, USER_MMAP_BASE)` 只给
/// 固定镜像（`ET_EXEC` 的 `p_vaddr`），`[USER_MMAP_BASE, USER_VA_TOP)` 只给内核挑的地址（用户栈、脚手架）。
/// 病因是"固定地址的请求与随机地址的请求共用一条前沿"⇒ 谁先跑谁赢，容器装不装得上取决于
/// `.ktests` 的链接顺序。1 MiB 是照 `MAX_OWNED` 那条容量账挑的，两处要一起重看。
/// 论证、现场、负样本与判据：ADR-028、§10.7、BACKLOG ⑪。
pub const USER_MMAP_BASE: u64 = USER_VA_BASE + 0x0000_0000_0010_0000;

/// §8.3：把**已存在的物理区间**（设备 MMIO）映射进来的所有权句柄。
/// 与 `Mapping` 的区别只有一条：这些页框不是 PMM 发出去的，所以 drop 时**不还页框、
/// 不动 free_frames 与资源台账**——只解映射并放手 VA 保留。这条区别是判据要看的
/// （`KT_PCI` 里"一次 map/drop 往返前后 `free_frames()` 不变"）。
pub struct MmioMapping {
    virt: VirtAddr,
    pages: usize,
}

impl MmioMapping {
    pub fn virt(&self) -> VirtAddr {
        self.virt
    }
    pub fn pages(&self) -> usize {
        self.pages
    }
}

impl Drop for MmioMapping {
    fn drop(&mut self) {
        let _g = vmm();
        unmap_pages(self.virt, self.pages);
        release_va_locked(self.virt.0);
    }
}

/// 帧缓冲写合并是否已经由 `cpu::init_pat()` 在本核建立（PAT5=WC）。
/// `map_mmio_wc` 在未建立时明确拒绝，调用方退回 `map_mmio` 的 UC-，不猜 PAT 表。
static WC_PAT_READY: AtomicBool = AtomicBool::new(false);

/// 记录 IA32_PAT 是否已经写成标准表（PAT2=UC-、PAT5=WC 且读回一致）。
pub fn set_pat_wc(ready: bool) {
    WC_PAT_READY.store(ready, Ordering::Release);
}

/// 映射一段设备物理地址。VA 走 `alloc_va_range`（所以它进登记表，drop 时放手），
/// 页标志用 `PageFlags::DEVICE`（PCD ⇒ UC-，不可执行、不给用户态）。
pub fn map_mmio(pa: u64, pages: usize) -> Result<MmioMapping, MmError> {
    map_mmio_with_flags(pa, pages, PageFlags::DEVICE)
}

/// 映射一段设备物理地址（或帧缓冲）。`write_combine=true` 且 PAT5=WC 已由
/// `set_pat_wc(true)` 确认时使用 `PageFlags::MMIO_WC`，否则退回 `PageFlags::DEVICE`
/// （UC-，设备寄存器与不支持 PAT 的 CPU 都保持原语义）。
pub fn map_mmio_mode(pa: u64, pages: usize, write_combine: bool) -> Result<MmioMapping, MmError> {
    let flags = if write_combine && WC_PAT_READY.load(Ordering::Acquire) {
        PageFlags::MMIO_WC
    } else {
        PageFlags::DEVICE
    };
    map_mmio_with_flags(pa, pages, flags)
}

fn map_mmio_with_flags(pa: u64, pages: usize, flags: PageFlags) -> Result<MmioMapping, MmError> {
    if pages == 0 || (pa % PAGE as u64) != 0 {
        return Err(MmError::InvalidAddress);
    }
    if !is_ready() {
        return Err(MmError::NotInit);
    }
    let va = alloc_va_range(pages).ok_or(MmError::OutOfMemory)?;
    if let Some(block) = huge_block_of(va.0) {
        crate::log_warn!("map_mmio refused: {:#x} lies inside 2 MiB huge page {:#x}", va.0, block);
        return Err(MmError::HugeConflict);
    }
    {
        let _g = vmm();
        for k in 0..pages {
            let a = va.0 + (k as u64) * PAGE as u64;
            let p = pa + (k as u64) * PAGE as u64;
            if let Err(e) = set_leaf(a, p | flags.bits(), false, false) {
                for j in 0..k {
                    clear_leaf(VirtAddr(va.0 + (j as u64) * PAGE as u64));
                }
                return Err(e);
            }
            tlb_invalidate(a);
        }
    }
    MAP_CALLS.fetch_add(1, Ordering::Relaxed);
    MAPPED_PAGES.fetch_add(pages, Ordering::Relaxed);
    Ok(MmioMapping { virt: va, pages })
}

/// 取 `pages` 页连续、未映射、且未被登记过的内核 VA，并**就地登记**。
///
/// 失败（包括登记表满）一律返回 None，不发一条没登记的地址：宁可用例红，
/// 也不能让两个主人同时相信一段 VA 属于自己。
pub fn alloc_va_range(pages: usize) -> Option<VirtAddr> {
    let (hhdm, max_phys) = {
        let st = s();
        if !st.ready.load(Ordering::Relaxed) {
            return None;
        }
        (st.hhdm, st.max_phys)
    };
    // 扫描从 HHDM 覆盖上界之后开始：那里以下是引导期铺好的恒等映射，不该再动
    alloc_va_range_in(align_up(hhdm + max_phys, PAGE as u64), 0xffff_ffff_7000_0000, pages)
}

/// 用户窗口版，且**只从动态区发**（见 `USER_MMAP_BASE`）：登记与冲突检查走的是**同一张**
/// `va_res` 表，所以"内核段与用户段各自发了一段重叠 VA"这种错法在结构上就不可能出现
/// （而不是靠两边都守规矩）；而"动态分配把固定镜像的位置吃掉"这一类，靠上面那一刀
/// 在结构上排掉，不靠用例的运行顺序。
pub fn alloc_user_va_range(pages: usize) -> Option<VirtAddr> {
    alloc_va_range_in(USER_MMAP_BASE, USER_VA_TOP, pages)
}

fn alloc_va_range_in(start: u64, top: u64, pages: usize) -> Option<VirtAddr> {
    // 扫描 + 登记必须整体加锁：否则两个上下文会各自认定同一段 VA 属于自己（M2-b 的故障）
    let _g = vmm();
    if pages == 0 {
        return None;
    }
    let want = pages as u64 * PAGE as u64;
    let mut va = align_up(start, PAGE as u64);
    for _ in 0..64 * 1024 {
        if va.checked_add(want)? > top {
            return None;
        }
        if VirtAddr::new(va).is_none() {
            return None;
        }
        let end = reserved_end(va);
        if end != 0 {
            va = end;
            continue;
        }
        // 起点不在保留里还不够：窗尾也可能跨进一条后面才开始的保留（修复⑪）。
        let hit_end = overlap_reserved_end(va, want);
        if hit_end != 0 {
            va = hit_end;
            continue;
        }
        let mut busy = false;
        for k in 0..pages {
            if is_mapped(va + (k as u64) * PAGE as u64) {
                busy = true;
                break;
            }
        }
        if !busy {
            if !register_va(va, want) {
                crate::log_fatal!("L4: VA 保留登记表已满（{} 条），拒绝发放未登记的 VA", MAX_VA_RESERVATIONS);
                crate::exit::finish(crate::exit::Code::ExceptionFatal);
            }
            return Some(VirtAddr(va));
        }
        va += PAGE as u64 * 64;
    }
    None
}

/// **按指定地址**登记一段 VA。ELF 的 `p_vaddr` 是容器定死的（`ET_EXEC` 搬不动，
/// 搬就是 M4-2 还没做的重定位），所以这里的方向与 `alloc_va_range` 相反：
/// 那边是"发一段没人要过的"，这里是"别人要过就必须当场拒绝"。
/// 两道检查都不可省：①不与任何已登记区间重叠；②区间内一页都没映射。
/// 只留②的话会走到 `map` 的 `AlreadyMapped`，那仍然是失败，但已经装好的前几页
/// 要回滚第二遍——把"拒绝"放在登记这一步，回滚就只有没登记的那几种情况。
/// **ADR-721**：`reserve_va_at` 的失败原因 ——「已登记」与「已映射」必须分开报。
///
/// 之前两个条件合成一个 `false`，串口只能说"已被登记或已映射"，ADR-715/716 只能靠
/// warn 行反推 —— 而那行 warn 本身是多块 drop 的正常形状（ADR-718）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VaDenied {
    /// 区间落在一条已登记的保留里。
    Reserved { va: u64, res_base: u64, res_end: u64 },
    /// 某一页已映射、且没有覆盖它的保留（防御分支：`map` 直铺不登记时才会走到）。
    Mapped { va: u64 },
    /// 参数不成立（零长度 / 未对齐 / 溢出）。
    Invalid,
    /// 保留表或分配器还没起来。
    NotReady,
    /// 保留表满了。
    Full,
}

pub(crate) fn reserve_va_at_checked(base: u64, pages: usize) -> Result<(), VaDenied> {
    if pages == 0 || (base % PAGE as u64) != 0 {
        return Err(VaDenied::Invalid);
    }
    let _g = vmm();
    if !s().ready.load(Ordering::Relaxed) {
        return Err(VaDenied::NotReady);
    }
    let want = pages as u64 * PAGE as u64;
    if VirtAddr::new(base).is_none() || base.checked_add(want).is_none() {
        return Err(VaDenied::Invalid);
    }
    for k in 0..pages {
        let va = base + (k as u64) * PAGE as u64;
        if let Some((res_base, res_end)) = reserved_range(va) {
            return Err(VaDenied::Reserved { va, res_base, res_end });
        }
        if is_mapped(va) {
            return Err(VaDenied::Mapped { va });
        }
    }
    if !register_va(base, want) {
        return Err(VaDenied::Full);
    }
    Ok(())
}

pub fn reserve_va_at(base: u64, pages: usize) -> bool {
    reserve_va_at_checked(base, pages).is_ok()
}

/// 在 VMM 锁里跑一段。**为什么要把锁交给调用方而不是塞进某个具体操作里**：
/// §10.3 的 `copy_*_user` 需要"校验 + 开窗 + 拷贝"三者**互相之间不被解映射插队**，
/// 而唯一的保证是它们在同一次持锁期内完成。反过来，窗口内部**不许再取锁**
/// （带着 AC=1 去等锁 = 等待期间整段代码都能读用户页，那才是 §10.3 真正防的事），
/// 所以这条只能拿到锁、不能在锁里再开一层窗口套窗口。
pub fn with_vmm_lock<R>(f: impl FnOnce() -> R) -> R {
    let _g = vmm();
    f()
}

/// 单页版便利入口（#PF 与 guard 探针用）
pub fn alloc_va_page() -> Option<VirtAddr> {
    alloc_va_range(1)
}

// ------------------------------------------------------------ 接管：建表并切换

core::arch::global_asm!(
    r#"
    .text
    .code64
    // rdi = 新 PML4 物理地址, rsi = 新栈顶, rdx = 续体, rcx = 传给续体的参数
    //
    // 必须是 jmp 而不是 ret：这里同时换了 rsp 和 cr3，换栈之后栈上已经没有
    // 调用者的返回地址，`ret` 会弹出新栈顶的垃圾（实测表现为 rip=0、err 的
    // bit4=1 取指令故障），且没有任何可读的错误信息。
    .global mm_relocate
mm_relocate:
    mov rsp, rsi
    mov cr3, rdi
    mov rdi, rcx
    jmp rdx

    // ADR-070（W3 P1）：CR3 读/写原语。放在这里而不是新开 global_asm! 块，
    // 是因为 `core::arch::` 的每一行都算 memory->arch 的引用站点（ADR-044 棘轮只许减），
    // 复用已有的块 = 零新增站点。这两个函数只动 CR3，不碰栈、不碰标志。
    .global aspace_cr3_read
aspace_cr3_read:
    mov rax, cr3
    ret
    .global aspace_cr3_write
aspace_cr3_write:
    mov cr3, rdi
    ret
"#
);

extern "C" {
    /// 读本 CPU 的 CR3（ADR-070 A2 的证人输入）。
    fn aspace_cr3_read() -> u64;
    /// 写本 CPU 的 CR3。调用方保证目标是内核半区等价的有效 PML4。
    fn aspace_cr3_write(pml4: u64);
}

/// 建我们自己的页表并切换。失败即**不切换**，调用方据此尽早失败。
/// 建自己的页表、切栈、切 CR3，然后尾跳进 cont。
/// 成功时本函数不返回（续体是 -> !）；失败时返回 Err 且不改动当前页表。
pub fn take_over(info: &limine::BootInfo, cont: extern "C" fn(usize) -> !, arg: usize) -> Result<(), MmError> {
    let hhdm = info.hhdm_offset;
    if hhdm == 0 || hhdm >= 0xffff_ffff_ffff_f000 || (hhdm & (PAGE as u64 - 1)) != 0 {
        return Err(MmError::InvalidAddress);
    }
    let st = s();
    st.hhdm = hhdm;

    let mut map_top = 0u64;
    let mut phys_top = 0u64;
    let mut n = 0usize;
    for &p in info.mmap_entries {
        // SAFETY: entries 与 entry_count 均来自 bootloader 的 memmap 响应
        let e = unsafe { &*p };
        if n >= MAX_REGIONS {
            return Err(MmError::Unsupported);
        }
        let kind = limine::MemmapType::from_raw(e.kind);
        let end = match e.base.checked_add(e.length) {
            Some(v) => v,
            None => return Err(MmError::InvalidAddress),
        };
        let usable = matches!(kind, limine::MemmapType::Usable);
        let boot_reclaimable = matches!(kind, limine::MemmapType::BootloaderReclaimable);
        // HHDM 上界只按“会用到的内存”算。q35 在 4 GiB 之上放 MMCFG / PCI MMIO，
        // 若把 Reserved 也算进来就会把上界推到 8 GiB+，既浪费页表又把支持范围白白收窄。
        if (usable || boot_reclaimable) && end > map_top {
            map_top = end;
        }
        if end > phys_top {
            phys_top = end;
        }
        // 接管时就拷表：切换后这些结构位于可回收内存，一旦我们把该帧分配出去，
        // 再读原始 entry 就是读别人的内存
        regs()[n] = Region { base: e.base, length: e.length, kind, usable, boot_reclaimable };
        n += 1;
    }
    st.region_count = n;
    // **ADR-451**：只拒零。超 4 GiB 的部分由 `FrameInfo` 接管，
    // 引导期位图对越界帧返「已用」（不越界写），所以放宽是安全的。
    if map_top == 0 {
        return Err(MmError::Unsupported);
    }
    st.max_phys = align_up(map_top, PAGE as u64);

    // 1) 先定镜像边界。早期页表池在 .bss 里，early_frame 要靠 img_va_lo/img_phys_lo
    //    把自己的虚地址换算成物理地址，因此必须在分配任何表之前存好。
    //
    //    镜像 VA 在 higher half，**不在 HHDM 区间内**，物理基址只能取 memmap 的
    //    ExecutableAndModules 项，不能靠 VA - hhdm 反推。
    //    下取整用掩码：`align_up(x)-4096` 对本来已对齐的地址会多退一页，
    //    整张映射就错开一页（表现为切换后无声挂死）。
    let img_lo = ((&raw const __text_start) as u64) & !(PAGE as u64 - 1);
    let split = align_up((&raw const __rodata_end) as u64, PAGE as u64);
    let data_lo = ((&raw const __data_start) as u64) & !(PAGE as u64 - 1);
    let img_hi = align_up((&raw const __bss_end) as u64, PAGE as u64);
    // 判据用镜像自己的 VA 跨度：那条区间的长度必须装得下它（见函数文档）。
    let img_span = img_hi.checked_sub(img_lo).ok_or(MmError::InvalidAddress)?;
    let image_phys = exec_region_phys_base(img_span).ok_or(MmError::InvalidAddress)?;
    st.img_va_lo = img_lo;
    st.img_phys_lo = image_phys;
    if image_phys == 0 || image_phys >= st.max_phys {
        return Err(MmError::InvalidAddress);
    }
    let phys_of = |va: u64| va.checked_sub(img_lo)?.checked_add(image_phys);
    if phys_of(img_hi - 1).map_or(true, |p| p >= st.max_phys) {
        // 推导出的物理范围必须落在已知内存内，否则每次访问都是未知内存
        return Err(MmError::InvalidAddress);
    }

    // 2) PML4 与所有早期表都来自静态池
    let pml4 = early_frame().ok_or(MmError::OutOfMemory)?;
    st.pml4_phys = pml4;

    // 3) 内核镜像：[text..rodata_end) RX、[data..bss_end) RW
    map_image_range(img_lo, split, PageFlags::RX, image_phys)?;
    map_image_range(data_lo.max(split), img_hi, PageFlags::RW, phys_of(data_lo.max(split)).ok_or(MmError::InvalidAddress)?)?;

    // 4) HHDM：2 MiB 大页
    let mut off = 0u64;
    while off < align_up(map_top, LARGE_PAGE) {
        map_huge(hhdm + off, off, PageFlags::RW)?;
        off += LARGE_PAGE;
    }

    // 5) 换栈 + 换表，并尾跳到续体（换栈之后不可能再 ret 回来）
    let stack_top = (core::ptr::addr_of!(st.boot_stack) as u64) + st.boot_stack.len() as u64 - 16;
    crate::log_info!(
        "mm: switching: pml4={:#x} image=[{:#x}..{:#x}) phys_base={:#x} hhdm_top={:#x} stack_top={:#x} pool={}",
        st.pml4_phys, img_lo, img_hi, image_phys, st.max_phys, stack_top, st.early_used
    );
    // 续体依赖 ready 已置位（map/alloc 都先查它），所以在跳之前设
    st.ready.store(true, Ordering::Relaxed);
    // SAFETY: mm_relocate 只做换 rsp、换 cr3、尾跳；新表已覆盖内核镜像与全部已知物理内存。
    unsafe {
        core::arch::asm!(
            "call mm_relocate",
            in("rdi") st.pml4_phys,
            in("rsi") stack_top,
            in("rdx") cont,
            in("rcx") arg,
        );
    }
    // 走到这里说明续体返回了——它被声明为 -> !，所以这是真实不可达的防御分支
    Err(MmError::Unsupported)
}

/// 切换完成后由 `mm_relocate` 尾跳进入，运行在一个全新的栈上。
pub fn mark_switched() {
    // 把内核 PML4 的物理地址交给 asm 侧：AP 是带着 **bootloader 的页表** 进
    // `goto_address` 的（协议："Other than that, the CPU state will be the same as
    // described for the bootstrap processor"——交接时 BSP 用的就是 bootloader 的表）。
    // 所以 AP 的入口例程必须自己 `mov cr3`，而它那一刻能读到的只有内核镜像与 HHDM，
    // 这个量必须放在 .data 里用 RIP 相对寻址取，不能靠参数传。
    let p = s().pml4_phys;
    AURORA_KERNEL_CR3.store(p, Ordering::Release);
    crate::log_info!("mm: page tables switched ok (running on our own stack)");
}
/// 查「当前任务登记的 AS 槽」的函数指针（ADR-193）。
///
/// ## 为什么是函数指针而不是直接调 `sched`
///
/// `memory` 直接调 `sched::current_as_slot` 会形成**双向依赖**：`sched` 已经依赖
/// `memory`（`alloc_va_range`、`map`、`aspace_*`），再加反向边就是新的强连通分量
/// （`check-module-interfaces` 当场红，实测）。
///
/// 与 `handle::install_proc_of`、`sync::install_wait_ops` 同一模式。
static AS_OF_TASK: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// 启动期安装一次（由 `sched` 调）。
pub fn install_as_of_task(f: fn() -> Option<u16>) {
    AS_OF_TASK.store(f as usize as u64, core::sync::atomic::Ordering::Release);
}

/// 查当前任务登记的 AS；没装时回 `None`（**不 panic、不猜**）。
#[inline]
fn current_as_slot() -> Option<u16> {
    let v = AS_OF_TASK.load(core::sync::atomic::Ordering::Acquire);
    if v == 0 {
        return None;
    }
    // SAFETY: 只可能是 `install_as_of_task` 装进来的 `fn() -> Option<u16>`，
    // 签名一一对应；指针启动期装一次、之后只读。
    let f: fn() -> Option<u16> = unsafe { core::mem::transmute(v as usize) };
    f()
}



/// 按 CR3 值反查 AS 槽号（ADR-193）。
///
/// ## 为什么需要它
///
/// 惰性区间表（`LazyRegion`）原来**没有地址空间标识**：`lazy_find(va)` 只按 VA 匹配。
/// 于是两个进程各自 `mmap` 到相同 VA（不同 AS）时，表里会命中**对方的区间**；
/// `munmap(va)` 可能释放别人的映射。
///
/// #PF 修复路径（`demand_zero_try`）拿到的只有 `cr2`，而 `cr3` 是**故障那个 AS 的**
/// （硬件在进 #PF 时已经切到故障 AS 的地址空间）。所以「按 CR3 反查槽」是唯一正确的归属判据。
///
/// 返回 `None` = 这个 CR3 不属于任何活 AS（内核 AS 或已销毁）。
pub fn as_slot_of_cr3(cr3: u64) -> Option<u16> {
    if !is_ready() {
        return None;
    }
    let root = cr3 & !(PAGE as u64 - 1);
    // AS 表是独立静态量（`ASPACES`），不在 `State` 里。
    // SAFETY: 只读快照；调用方要么在 VMM(20) 内（#PF 路径），要么在启动期单核。
    let t = unsafe { &*ASPACES.0.get() };
    for (i, e) in t.items.iter().enumerate() {
        if e.used && e.pml4 != 0 && (e.pml4 & !(PAGE as u64 - 1)) == root {
            return Some(i as u16);
        }
    }
    None
}

/// 内核自己的 PML4 物理地址（0 = 还没切换）。释放 AP 前必须确认它非 0。
pub fn our_cr3() -> u64 {
    AURORA_KERNEL_CR3.load(Ordering::Acquire)
}

/// asm 侧可见的内核 CR3。写在 `.data`：AP 入口在换表**之前**读它，
/// 放 `.bss` 也一样能读，但 `.bss` 的符号在链接脚本里没有单独的段属性要求，
/// 这里跟着 `trap.rs` 里那几张计时表的做法统一放 `.data`，少一种"到底谁映射了它"的疑问。
#[used]
#[no_mangle]
#[link_section = ".data"]
pub static AURORA_KERNEL_CR3: AtomicU64 = AtomicU64::new(0);

fn early_frame() -> Option<u64> {
    let st = s();
    if st.early_used >= EARLY_POOL_PAGES {
        crate::log_fatal!("early page-table pool exhausted ({} pages)", EARLY_POOL_PAGES);
        return None;
    }
    let va = core::ptr::addr_of!(st.early_pool[st.early_used]) as u64;
    st.early_used += 1;
    // 早期池在 .bss 里，属于**内核镜像**而不是 HHDM 区间：
    // 物理地址 = 镜像物理基址 + (VA - 镜像 VA 起点)。用 VA - hhdm 会算出
    // 0x7fff8000xxxx 这种不可能的地址，切换后立刻挂死且没有任何错误信息。
    if st.img_phys_lo == 0 || va < st.img_va_lo {
        return None;
    }
    Some(st.img_phys_lo + (va - st.img_va_lo))
}

/// 取**内核镜像**那一条 `ExecutableAndModules` 区间的物理基址。
///
/// ## 为什么不能取「第一条」（2026-12-03 实测）
///
/// 挂上 Limine `module_path` 之后 memmap 里会出现**两条** `ExecutableAndModules`：
/// 一条是内核镜像、一条是 initrd 模块。哪条在前**不由我们决定**（Limine 按它自己的
/// 分配顺序填表）。本机两次实测：一次内核在前（base=0x165e9000 len=0x17e4000）正常启动；
/// 另一次模块在前（base=0x165ba000 len=0x25000）⇒ 取到模块基址 ⇒ 整张镜像按错误的
/// 物理基址映射 ⇒ 切页表之后**无声挂死**（串口最后一行停在 mm: switching，无异常无 panic）。
///
/// ## 判据：装得下整个镜像跨度
///
/// 内核那条的长度恰好等于镜像 VA 跨度（img_hi - img_lo，两次实测逐字节相等），模块那条
/// 小得多。所以按 `length >= img_span` 挑。**两条都满足就返回 None**（失败关闭，不猜）：
/// 那是「这条信息不足以区分」，而按错的那条映射的代价是静默挂死。
fn exec_region_phys_base(img_span: u64) -> Option<u64> {
    let count = s().region_count;
    let mut found: Option<u64> = None;
    for r in &regs()[..count] {
        if r.kind != limine::MemmapType::ExecutableAndModules || r.length < img_span {
            continue;
        }
        if found.is_some() { return None; }
        found = Some(r.base);
    }
    found
}

/// 内核镜像的 VA 区间映射到 image_phys 起始的物理区间（ Limine 把镜像连续加载）
fn map_image_range(lo: u64, hi: u64, flags: PageFlags, phys_lo: u64) -> Result<(), MmError> {
    let max_phys = s().max_phys;
    let mut va = lo & !(PAGE as u64 - 1);
    let mut phys = phys_lo;
    while va < hi {
        if phys >= max_phys {
            return Err(MmError::InvalidAddress);
        }
        set_leaf(va, phys | flags.bits(), false, flags.user)?;
        va += PAGE as u64;
        phys += PAGE as u64;
    }
    Ok(())
}

/// **ADR-442：用态 2 MiB 大页映射（WP-2 §5.3）。**
///
/// ## 为什么不让 `map()` 自动大页
///
/// `map()` 只铺 4 KiB 叶子，而且会**主动拒绝**落在已有大页内的 VA（`:1481` 的 `HugeConflict`）。
/// 把它改成自动选粒度会动到所有调用方。
///
/// ## 为什么不合格就拒绝而不退化到 4 KiB
///
/// 文档 §5.3 说「边界不足时退化为标准页」。**本片不做退化**：
/// 自动退化会让调用方拿到「成功」但**不知道实际粒度**，
/// 而「大页真的生效」必须是可判据的事实。
/// **与 ADR-441 「回 1 而不是假装有队列」是同一条纪律。**
///
/// 退化策略留作未决 —— 它需要调用方显式选择（`TryHuge` vs `MustHuge`）。
pub fn map_huge_2m(
    va: VirtAddr,
    pa: PhysAddr,
    len: u64,
    flags: PageFlags,
) -> Result<usize, MmError> {
    const HUGE: u64 = 2 * 1024 * 1024;
    if !is_ready() {
        return Err(MmError::NotInit);
    }
    // 三个必要条件：VA 对齐、PA 对齐、len 是大页整数倍
    if (va.0 % HUGE) != 0 || (pa.0 % HUGE) != 0 || len == 0 || (len % HUGE) != 0 {
        return Err(MmError::InvalidAddress);
    }
    if VirtAddr::new(va.0).is_none() {
        return Err(MmError::InvalidAddress);
    }
    let n = (len / HUGE) as usize;
    let _g = vmm();
    for k in 0..n {
        let a = va.0 + (k as u64) * HUGE;
        let p = pa.0 + (k as u64) * HUGE;
        // 已有 4 KiB 叶子的 VA 不能被大页覆盖 —— 那会静默丢掉已有映射
        if is_mapped(a) {
            for j in 0..k {
                clear_leaf(VirtAddr(va.0 + (j as u64) * HUGE));
            }
            return Err(MmError::HugeConflict);
        }
        if let Err(e) = map_huge(a, p, flags) {
            for j in 0..k {
                clear_leaf(VirtAddr(va.0 + (j as u64) * HUGE));
            }
            return Err(e);
        }
        tlb_invalidate(a);
    }
    MAP_CALLS.fetch_add(1, Ordering::Relaxed);
    MAPPED_PAGES.fetch_add(n * (HUGE as usize / PAGE), Ordering::Relaxed);
    Ok(n)
}
fn map_huge(va: u64, phys: u64, flags: PageFlags) -> Result<(), MmError> {
    set_leaf(va, phys | flags.bits() | P_HUGE, true, flags.user)
}

/// 取一个清零的页表页（内核表：生命周期 = 内核，不归还）。
fn new_table_frame() -> Option<u64> {
    new_table_frame_in(None)
}

/// 取一个清零的页表页，**按它属于哪棵树记账**（ADR-074 决策 3）。
/// `None` = 内核表：`MOD_BOOT` + `forget`，与今天逐字相同。
/// `Some(slot)` = 那个 AS 自己的表页：`MOD_AS_PT`，帧号记进 `pt_frames`，
/// AS 销毁时由 `aspace_release` 逐帧 `frame_put` 归还。清单满了就**把这张还回去并失败**，
/// 不发一张没人还的表页（那正是 BACKLOG §147 第 1 条的形状）。
fn new_table_frame_in(as_slot: Option<u16>) -> Option<u64> {
    let phys = if is_ready() {
        let owner = if as_slot.is_some() { MOD_AS_PT } else { MOD_BOOT };
        let f = phys_alloc(0, owner).ok()?;
        let p = f.base().0;
        core::mem::forget(f); // 主人改记在表里（内核表不记，AS 表记 pt_frames）
        if let Some(slot) = as_slot {
            let t = aspaces();
            let e = &mut t.items[usize::from(slot)];
            if !e.used || e.pt_count >= AS_PT_SLOTS {
                // 这里持 VMM(20)，frame_put 取 PMM(30)：正向嵌套，合法（lock-order.md）
                if let Err(err) = frame_put(p / PAGE as u64) {
                    free_violation(err, PhysAddr(p), owner);
                }
                return None;
            }
            e.pt_frames[e.pt_count] = p / PAGE as u64;
            e.pt_count += 1;
            AS_PT_LIVE.fetch_add(1, Ordering::Relaxed);
        }
        p
    } else {
        early_frame()?
    };
    PT_PAGES.fetch_add(1, Ordering::Relaxed);
    let st = s();
    // SAFETY: phys 来自分配器或静态池，HHDM 覆盖全部物理内存
    unsafe { core::ptr::write_bytes((phys + st.hhdm) as *mut u8, 0, PAGE) };
    Some(phys)
}

/// 一个**已经走到的叶子表项**的句柄。
///
/// 为什么需要它（ADR-760 第三十八片）：`walk_leaf_in` 返回 `*mut u64`，于是每个
/// 调用点都要再补一条 `unsafe { *e }`。那一条除了「这个指针有效」表达不了任何东西 ——
/// 而「有效」正是 `walk_leaf_in` 一路走完四级链**已经证明过**的事。
/// 把证明搬进类型，调用点就只剩 `get` / `set` 这两个安全方法。
///
/// 为什么**没有生命周期参数**：它指向的是一张页表页里的槽位，不是 Rust 对象；
/// 存活期由「持 VMM 锁」保证，而这件事没法用生命周期表达。所以它仍然写在
/// `walk_leaf_in` 的 SAFETY 里，而不是假装类型能管住它。
pub struct Leaf {
    p: *mut u64,
}

impl Leaf {
    /// 读整个表项（含 flags）。
    #[inline]
    pub fn get(&self) -> u64 {
        // SAFETY: `p` 由 `walk_leaf_in` 走完四级链得到，指向一份已存在的页表页内、
        //         按 `idx` 定位的表项；持 VMM 锁期间这张表不会被换掉。
        unsafe { *self.p }
    }

    /// 写整个表项（含 flags）。
    #[inline]
    pub fn set(&mut self, v: u64) {
        // SAFETY: 同 `get`。
        unsafe { *self.p = v }
    }

    /// 按位改：`f` 拿到当前值、返回新值。COW 与权限位那些 `cur | X` 都走这里。
    #[inline]
    pub fn update(&mut self, f: impl FnOnce(u64) -> u64) {
        let v = f(self.get());
        self.set(v);
    }

    /// 是否已映射（`P_PRESENT`）。判据里出现得最多，单独给一个。
    #[inline]
    pub fn present(&self) -> bool {
        self.get() & P_PRESENT != 0
    }
}

/// 沿 VA 走到叶子表项。**唯一**的页表遍历入口，避免多处各写一遍而错法不同。
/// `user` 必须**逐级传下去**：Intel 的规则是逐级相与，任一上级 U/S=0 就让用户叶子失效，
/// 而后果不是报错而是"映射成功、ring3 一取指就 #PF"（M4-1 的 `err=0x15`）。
/// 对已存在的上级表项**或**进 P_USER 是安全的：内核自己的叶子都带 U/S=0，相与之后仍只有内核可达
/// ——这条不是推测，`t_user_roundtrip` 用 `effective_flags` 复量了一个内核页。
/// SAFETY: 调用方保证 `va` 是规范地址，且 pml4/hhdm 已初始化。
unsafe fn walk_leaf(va: u64, create: bool, huge: bool, user: bool) -> Option<Leaf> {
    // SAFETY: 同 walk_leaf_in；根取内核那份 PML4，所以既有调用点的语义逐字不变（ADR-074 决策 3）
    unsafe { walk_leaf_in(s().pml4_phys, None, va, create, huge, user) }
}

/// 带根表与 AS 归属的遍历（ADR-074 决策 3）。**入口仍然只有这一个**：
/// `walk_leaf` 是它 `root = 内核 PML4、as_slot = None` 的薄壳。
/// `as_slot = Some(i)` 时按需建的下级表页记进那个 AS 的清单（`new_table_frame_in`）。
/// SAFETY: 调用方保证 `root` 是一份有效 PML4 的物理地址、`va` 规范、持 VMM。
unsafe fn walk_leaf_in(
    root: u64,
    as_slot: Option<u16>,
    va: u64,
    create: bool,
    huge: bool,
    user: bool,
) -> Option<Leaf> {
    let hhdm = s().hhdm;
    let mut table = (root + hhdm) as *mut Page;
    let stop: u8 = if huge { 1 } else { 0 };
    let mut level = 3u8;
    let share = if user { P_USER } else { 0 };
    loop {
        // SAFETY: 调用方保证 table 是有效页表页、va 是规范地址
        let mut entry = Leaf { p: unsafe { &mut (*table).0[idx(va, level)] as *mut u64 } };
        if level == stop {
            return Some(entry);
        }
        let cur = entry.get();
        if cur & P_PRESENT == 0 {
            if !create {
                return None;
            }
            entry.set(new_table_frame_in(as_slot)? | P_PRESENT | P_WRITE | share);
        } else if cur & P_HUGE != 0 {
            // 还要继续下钻，但这一级已经是 2 MiB 大页：**拒绝**。
            // 继续走会把那块数据帧当成下一级页表，页表项就写进了数据里；
            // 而硬件的翻译仍然是那个大页，所以 `set_leaf` 看不到冲突、"映射成功"，
            // 之后每次访问落到的是大页背后的物理帧。HHDM 尾部按 2 MiB 对齐铺大页，
            // 未对齐的区间正好被这样盖住，这条不是假想路径。
            return None;
        } else if user {
            // 上级已经存在：用户叶子需要它也对 ring3 开放（见函数头的论证）
            entry.set(cur | P_USER);
        }
        // SAFETY: 表项里的物理地址经 HHDM 可达
        table = ((entry.get() & ADDR_MASK) + hhdm) as *mut Page;
        level -= 1;
    }
}

/// 写叶子表项；已存在的映射报 AlreadyMapped 而不是静默覆盖
fn set_leaf(va: u64, value: u64, huge: bool, user: bool) -> Result<(), MmError> {
    set_leaf_in(s().pml4_phys, None, va, value, huge, user)
}

/// 往**指定根表**写叶子（ADR-074）。`AlreadyMapped` 在那棵树里判，不查内核树——
/// 这是"同一 VA 在两个 AS 里各自映射互不影响"（ADR-070 A4）的实现点。
fn set_leaf_in(
    root: u64,
    as_slot: Option<u16>,
    va: u64,
    value: u64,
    huge: bool,
    user: bool,
) -> Result<(), MmError> {
    // SAFETY: va 由调用方保证规范，root 是调用方给的有效 PML4，持 VMM
    let mut e = unsafe { walk_leaf_in(root, as_slot, va, true, huge, user).ok_or(MmError::OutOfMemory)? };
    if e.present() {
        return Err(MmError::AlreadyMapped);
    }
    e.set(value);
    Ok(())
}

// ------------------------------------------------------------------ 映射 API

/// 该 VA 是否落在某个 2 MiB 大页之内；是则返回那个大页覆盖的 VA 块基址。
///
/// 单独写一遍遍历而不是复用 `walk_leaf`：`walk_leaf` 现在遇到大页会**拒绝下钻**，
/// 而这里正是要把"遇到大页"这件事本身报出来。两级 huge 只认 level 1（2 MiB），
/// 本内核不在 level 2/3 铺大页，真出现说明表被写坏了，不该在这里猜。
/// **ADR-447**：判据用的 `huge_block_of` 包装。
pub fn huge_block_of_pub(va: u64) -> Option<u64> { huge_block_of(va) }
/// **ADR-447：在指定根表里判是否落在 2 MiB 大页内。**
///
/// 现有 `huge_block_of` 只查**内核 PML4**（`:1472`）；
/// 而 `aspace_map_huge` 映射到的是 `space` 自己的 AS ——
/// **不是同一棵树**。判据要查自己的那棵。
pub fn huge_block_of_in(root: u64, va: u64) -> Option<u64> {
    let st = s();
    let hhdm = st.hhdm;
    // SAFETY: root is a valid PML4 per caller, va is canonical, read-only walk
    unsafe {
        let mut table = (root + hhdm) as *const Page;
        for level in (1u8..=3u8).rev() {
            let entry = (*table).0[idx(va, level)];
            if entry & P_PRESENT == 0 {
                return None;
            }
            if entry & P_HUGE != 0 {
                return if level == 1 { Some(va & !(LARGE_PAGE - 1)) } else { None };
            }
            table = ((entry & ADDR_MASK) + hhdm) as *const Page;
        }
        None
    }
}
fn huge_block_of(va: u64) -> Option<u64> {
    let st = s();
    let hhdm = st.hhdm;
    // SAFETY: 只读遍历自建表，前提与 is_mapped 相同
    unsafe {
        let mut table = (st.pml4_phys + hhdm) as *const Page;
        for level in (1u8..=3u8).rev() {
            let entry = (*table).0[idx(va, level)];
            if entry & P_PRESENT == 0 {
                return None;
            }
            if entry & P_HUGE != 0 {
                return if level == 1 { Some(va & !(LARGE_PAGE - 1)) } else { None };
            }
            table = ((entry & ADDR_MASK) + hhdm) as *const Page;
        }
        None
    }
}

/// 映射侧记账（§12.4.1 P 基线的输入）。
///
/// 为什么要单独计：`t_map_write_unmap` 早就量到“映射一页数据要额外吃掉一整页页表”
/// （free 128991 → 128989），但那是一次性差值，只在那条用例的断言里有意义。
/// 基线要的是**累计**：`page_table_pages / mapped_pages` 就是页表内存的摊销系数。
static MAP_CALLS: AtomicUsize = AtomicUsize::new(0);
static MAPPED_PAGES: AtomicUsize = AtomicUsize::new(0);
static UNMAPPED_PAGES: AtomicUsize = AtomicUsize::new(0);
static PT_PAGES: AtomicUsize = AtomicUsize::new(0);
/// 非内核 AS 的表页**当前存活**数（ADR-070 A3 的证人）。与 `PT_PAGES`（累计）分开：
/// 销毁回基线判的是"现在还剩几张"，不是"一共取过几张"。
static AS_PT_LIVE: AtomicUsize = AtomicUsize::new(0);
/// CR3 实际写入次数（ADR-070 A2 的证人）。只数**真的执行了 `mov cr3`** 的次数，
/// 不数"调用了切换函数"的次数——后者会把"同 AS 不写"这条判据变成空转。
static CR3_WRITES: AtomicUsize = AtomicUsize::new(0);

pub struct MmCounters {
    pub map_calls: usize,
    pub mapped_pages: usize,
    pub unmapped_pages: usize,
    /// 为建表取用的页表页数（含接管期从早期池取的）
    pub page_table_pages: usize,
    /// 早期池占用，用于判断 `EARLY_POOL_PAGES` 的余量是不是真余量
    pub early_pool_used: usize,
    /// 非内核 AS 的表页当前存活数（ADR-070 A3）
    pub as_pt_live: usize,
    /// CR3 实际写入次数（ADR-070 A2）
    pub cr3_writes: usize,
}

pub fn counters() -> MmCounters {
    MmCounters {
        map_calls: MAP_CALLS.load(Ordering::Relaxed),
        mapped_pages: MAPPED_PAGES.load(Ordering::Relaxed),
        unmapped_pages: UNMAPPED_PAGES.load(Ordering::Relaxed),
        page_table_pages: PT_PAGES.load(Ordering::Relaxed),
        early_pool_used: s().early_used,
        as_pt_live: AS_PT_LIVE.load(Ordering::Relaxed),
        cr3_writes: CR3_WRITES.load(Ordering::Relaxed),
    }
}

/// 建立映射并**收下物理页所有权**（§6.3 R13）
pub fn map(va: VirtAddr, frames: OwnedFrames, flags: PageFlags) -> Result<Mapping, MmError> {
    if !is_ready() {
        return Err(MmError::NotInit);
    }
    if VirtAddr::new(va.0).is_none() || (va.0 & (PAGE as u64 - 1)) != 0 {
        return Err(MmError::InvalidAddress);
    }
    // 落在 2 MiB 大页里的 VA 必须先拆大页才能铺叶子；没拆就直接拒绝，
    // 让 `frames` 走 Drop 归还物理页（不能静默把页表项写进那块数据帧里）。
    if let Some(block) = huge_block_of(va.0) {
        crate::log_warn!("map refused: {:#x} lies inside 2 MiB huge page {:#x}", va.0, block);
        return Err(MmError::HugeConflict);
    }
    let _g = vmm();
    for k in 0..frames.count() {
        let a = va.0 + (k as u64) * PAGE as u64;
        let p = frames.base().0 + (k as u64) * PAGE as u64;
        if let Err(e) = set_leaf(a, p | flags.bits(), false, flags.user) {
            // 回滚已建立的部分，不留半截映射
            for j in 0..k {
                clear_leaf(VirtAddr(va.0 + (j as u64) * PAGE as u64));
            }
            return Err(e);
        }
        tlb_invalidate(a);
    }
    // **装完必须验"生效的位"**：`PageFlags` 是意图，可达与否由整条链相与决定。
    // 不做这一步的话，上级表项漏了 U/S=1 会被报成"映射成功"，
    // 而现场是几百行之后一次 ring3 取指故障（M4-1 实测：`err=0x15`，叶子全对）。
    // 失败就整段回滚：宁可不映射，也不留一条对 ring3 假装存在的映射。
    if flags.user {
        for k in 0..frames.count() {
            let a = va.0 + (k as u64) * PAGE as u64;
            if effective_flags(a).is_none_or(|f| !f.user) {
                for j in 0..frames.count() {
                    clear_leaf(VirtAddr(va.0 + (j as u64) * PAGE as u64));
                }
                crate::log_warn!("map refused: {:#x} 是用户叶子但上级表项没放行 eff={:?}", a, effective_flags(a));
                return Err(MmError::UserChainBlocked);
            }
        }
    }
    MAP_CALLS.fetch_add(1, Ordering::Relaxed);
    MAPPED_PAGES.fetch_add(frames.count(), Ordering::Relaxed);
    Ok(Mapping { virt: va, frames: Some(frames) })
}

/// 把一段**固定物理地址**（设备 MMIO 窗口）映射到一个新保留的 VA 上，缓存类型 UC-。
///
/// 与 `map` 的三点不同，都是必要的：
/// 1. 物理地址由调用方指定，不经过 `phys_alloc`——寄存器窗口不在内存映射的可用区间里，
///    把它当页框分配会双重记账（LAPIC 那 4 KiB 在 memmap 里是 Reserved）。
/// 2. VA 由本函数自己经 `alloc_va_range` 保留，所以不会被别的模块再要走。
/// 3. 返回的 `Mapping` **没有** `OwnedFrames`：MMIO 不是我们的内存，丢弃时不该"归还"，
///    也不该解映射（`Mapping::drop` 对 `frames: None` 直接返回）。设备窗口在本内核里
///    是永久映射，M3a 不需要撤销它；真要撤销时得先有新的所有权类型，不能靠静默。
pub fn map_device(phys: u64, pages: usize) -> Result<Mapping, MmError> {
    if !is_ready() {
        return Err(MmError::NotInit);
    }
    if pages == 0 || (phys & (PAGE as u64 - 1)) != 0 {
        return Err(MmError::Misaligned);
    }
    let va = alloc_va_range(pages).ok_or(MmError::OutOfMemory)?;
    if VirtAddr::new(va.0 + (pages as u64 - 1) * PAGE as u64).is_none() {
        return Err(MmError::InvalidAddress);
    }
    let _g = vmm();
    for k in 0..pages {
        let a = va.0 + (k as u64) * PAGE as u64;
        if let Err(e) = set_leaf(a, (phys + (k as u64) * PAGE as u64) | PageFlags::DEVICE.bits(), false, false) {
            for j in 0..k {
                clear_leaf(VirtAddr(va.0 + (j as u64) * PAGE as u64));
            }
            return Err(e);
        }
        tlb_invalidate(a);
    }
    MAP_CALLS.fetch_add(1, Ordering::Relaxed);
    MAPPED_PAGES.fetch_add(pages, Ordering::Relaxed);
    Ok(Mapping { virt: va, frames: None })
}

fn unmap_pages(va: VirtAddr, count: usize) {
    for k in 0..count {
        let a = va.0 + (k as u64) * PAGE as u64;
        clear_leaf(VirtAddr(a));
        // **§6.6 的正身**：本 CPU 清了条目，别的 CPU 还留着。物理帧在 `Mapping::drop` 里
        // 是在本函数返回之后才归还的，所以"等回执"必须发生在归还之前——晚一步就是
        // 另一个 CPU 还在用旧条目翻译，而那块页已经被发给别人写。
        shootdown_others(a);
    }
    UNMAPPED_PAGES.fetch_add(count, Ordering::Relaxed);
}

// ------------------------------------------------------------ §6.6 TLB shootdown

/// 正在被 shootdown 的 VA（0 = 没有）。请求方**持有 VMM 锁**，所以它是唯一写者，
/// 多个 shootdown 不会互相覆盖；处理方在快路径中断里读它，不需要任何锁。
static SD_VA: AtomicU64 = AtomicU64::new(0);
static SD_REQUESTS: AtomicUsize = AtomicUsize::new(0);
static SD_TIMEOUTS: AtomicUsize = AtomicUsize::new(0);
static SD_ACKS: [AtomicUsize; MEM_CPU_SLOTS] = [const { AtomicUsize::new(0) }; MEM_CPU_SLOTS];
static SD_INVLPG: [AtomicUsize; MEM_CPU_SLOTS] = [const { AtomicUsize::new(0) }; MEM_CPU_SLOTS];

/// 等回执的上界（周期）。原值 `20_000_000`（本机 ≈6 ms）在 10 路并发宿主上被 vCPU
/// 暂停吃穿（试跑#3 s20 run-058/run-079：`还差 2 个回执` 后直接 L4）。改成与修复㉕/㉖
/// 同一口径的 20e9 TSC 周期（2GHz 保守折算 ≈10 秒）：目标 CPU 可能正关着中断在一个
/// 持锁的临界区里，或整颗 vCPU 被宿主换下数秒，那条 IPI 要等它回来才被取走。
const SHOOTDOWN_DEADLINE_CYCLES: u64 = 20_000_000_000;

/// 处理方（任意 CPU，由 `trap::isr_stub_shootdown` 调进来）。
///
/// 纪律与 AP 的 tick 快路径相同：**不拿锁、不分配、不打印**。这里连计数都用原子量，
/// 因为请求方正拿着 VMM(20) 锁等回执，处理方再取任何一把锁都可能变成跨 CPU 死锁——
/// 而 `sync` 的重入检测只比令牌，令牌属于别的 CPU，判不出来。
///
/// 一个细节不能省：**即使 `SD_VA` 读出来是 0 也要回执**。请求方是按名单数回执的，
/// 少一个就是它一直等到超时然后把整件事升成 L4——把"我没活儿"当成"我没到账"是错的。
pub fn shootdown_self() {
    let slot = crate::arch::x86_64::cpu::self_slot();
    let va = SD_VA.load(Ordering::Acquire);
    if va != 0 {
        tlb_invalidate(va);
        SD_INVLPG[slot].fetch_add(1, Ordering::Relaxed);
    }
    // 负样本（§12.3.1）：别的都做，**就是不回执**。请求方必须在看门狗到期时把这件事升成 L4，
    // 否则"等不齐也照样归还物理帧"这条路就是两个主人同一块页。
    #[cfg(not(feature = "fault-shootdown-noack"))]
    SD_ACKS[slot].fetch_add(1, Ordering::Release);
    crate::arch::x86_64::apic::eoi_self();
}

/// 请求方：让所有**其它在线** CPU 各回一次执，收不齐就升 L4。
/// 调用前提：持有 VMM 锁（`unmap_pages` 内部）。
fn shootdown_others(va: u64) {
    shootdown_inner(va, None)
}

/// 收窄版（ADR-072）：只通知 `mask` 位图里的在线 CPU（除自己）。
/// 调用前提：持有 VMM 锁。`mask` 的 bit i = CPU i 曾跑过该 AS（`running_on`）。
/// 内核半区 / HHDM 改动仍走 `shootdown_others`（全广播），不走这里。
pub fn shootdown_masked(va: u64, mask: u8) {
    shootdown_inner(va, Some(mask))
}

/// 公共实现：`mask=None` 全广播（原 `shootdown_others`），`Some(m)` 只通知位图里的。
/// 架构引用全在这个函数里（与原来的 `shootdown_others` 同一批行），两个 wrapper 零新增站点。
fn shootdown_inner(va: u64, mask: Option<u8>) {
    let me = crate::arch::x86_64::cpu::self_slot();
    let mut want = 0usize;
    let mut base = [0usize; crate::arch::x86_64::cpu::MAX_CPUS];
    for s2 in 0..crate::arch::x86_64::cpu::MAX_CPUS {
        let in_mask = mask.map_or(true, |m| m & (1 << s2) != 0);
        if s2 != me && in_mask && crate::arch::x86_64::cpu::is_online(s2) {
            base[s2] = SD_ACKS[s2].load(Ordering::Acquire);
            want += 1;
        }
    }
    SD_REQUESTS.fetch_add(1, Ordering::Relaxed);
    if want == 0 {
        return; // 单核或位图里没有别人：本 CPU 的条目已经在 clear_leaf 里清掉了
    }
    SD_VA.store(va, Ordering::Release);
    // 逐点名（不用"除本 CPU 外全体"的缩写：本机实测收不到，理由写在 apic::send_ipi_to 上）。
    // 顺序是"先发布 VA，再发 IPI"：处理方读的就是 SD_VA，反过来它可能读到上一条请求的 VA。
    for s2 in 0..crate::arch::x86_64::cpu::MAX_CPUS {
        let in_mask = mask.map_or(true, |m| m & (1 << s2) != 0);
        if s2 == me || !in_mask || !crate::arch::x86_64::cpu::is_online(s2) {
            continue;
        }
        let Some(dest) = crate::arch::x86_64::cpu::lapic_id_of(s2) else { continue };
        if crate::arch::x86_64::apic::send_ipi_to(dest, crate::arch::x86_64::trap::VEC_SHOOTDOWN as u32).is_err() {
            SD_VA.store(0, Ordering::Release);
            crate::log_fatal!("L4 mm: shootdown 的 IPI 发不出去（ICR 卡在投递中）va={:#x} 目标={:#x}", va, dest);
            crate::exit::finish(crate::exit::Code::ExceptionFatal);
        }
    }
    let t0 = crate::tsc::now();
    loop {
        let missing = (0..crate::arch::x86_64::cpu::MAX_CPUS).filter(|&s2| {
            let in_mask = mask.map_or(true, |m| m & (1 << s2) != 0);
            s2 != me && in_mask && crate::arch::x86_64::cpu::is_online(s2) && SD_ACKS[s2].load(Ordering::Acquire) == base[s2]
        }).count();
        if missing == 0 {
            break;
        }
        if crate::tsc::now().wrapping_sub(t0) > SHOOTDOWN_DEADLINE_CYCLES {
            SD_TIMEOUTS.fetch_add(1, Ordering::Relaxed);
            SD_VA.store(0, Ordering::Release);
            // 收不齐回执就归还物理帧 = 允许两个主人同时持有同一块页（§9.2 直接 L4）。
            // §204 诊断：只说"还差几个"不够——要能点名**是谁**没回执、它当时开没开中断窗口。
            // 三个数组都在**栈上**（故障路径不分配，AGENTS 硬约束 6）；前缀
            // "L4 mm: shootdown 超时" 一字不动，宿主机 l4_exit_cascade 的锚仍命中。
            // 宽度用 SD_ACKS.len() 取，**不新写 arch 路径**：ADR-044 棘轮规定环内
            // memory->arch 站点只许减不许增，为一条诊断加站点会被当场打红（本轮实测）。
            let acks_now: [usize; SD_ACKS.len()] =
                core::array::from_fn(|s2| SD_ACKS[s2].load(Ordering::Acquire));
            crate::log_fatal!(
                "L4 mm: shootdown 超时 va={:#x} 还差 {} 个回执（每个在线 CPU 各等一次，上界 {} 周期）base={:?} acks={:?} me={}",
                va, missing, SHOOTDOWN_DEADLINE_CYCLES, base, acks_now, me
            );
            crate::exit::finish(crate::exit::Code::ExceptionFatal);
        }
        core::hint::spin_loop();
    }
    SD_VA.store(0, Ordering::Release);
}

#[derive(Clone, Copy)]
pub struct ShootdownStats {
    pub requests: usize,
    pub timeouts: usize,
    pub acks: [usize; crate::arch::x86_64::cpu::MAX_CPUS],
    pub invlpg: [usize; crate::arch::x86_64::cpu::MAX_CPUS],
}

pub fn shootdown_stats() -> ShootdownStats {
    let mut acks = [0usize; crate::arch::x86_64::cpu::MAX_CPUS];
    let mut invlpg = [0usize; crate::arch::x86_64::cpu::MAX_CPUS];
    for (i, (a, v)) in acks.iter_mut().zip(invlpg.iter_mut()).enumerate() {
        *a = SD_ACKS[i].load(Ordering::Relaxed);
        *v = SD_INVLPG[i].load(Ordering::Relaxed);
    }
    ShootdownStats {
        requests: SD_REQUESTS.load(Ordering::Relaxed),
        timeouts: SD_TIMEOUTS.load(Ordering::Relaxed),
        acks,
        invlpg,
    }
}

/// 单核 TLB 失效。多核时这条只清本 CPU，别的 CPU 由 `shootdown_others` 通知（§6.6）。
fn tlb_invalidate(va: u64) {
    // SAFETY: invlpg 只作用于本 CPU 的 TLB，不访存
    unsafe { core::arch::asm!("invlpg [{}]", in(reg) va, options(nomem)) };
    core::sync::atomic::compiler_fence(Ordering::SeqCst);
}

fn clear_leaf(va: VirtAddr) {
    // SAFETY: 只走已存在的表
    if let Some(mut e) = unsafe { walk_leaf(va.0, false, false, false) } {
        e.set(0);
        tlb_invalidate(va.0);
    }
}

/// 启动栈换到带 guard 的栈之后的数据区 `[lo, hi)`；0 = 还没换。
///
/// 两个量分开存、判据只用 `lo`：与 `trap` 那对 `KSTACK_LO/HI` 同一条理由 ——
/// 读到半新半旧最多让判断退化成"不知道"，不会误判成溢出。
static BOOT_STACK_LO: AtomicU64 = AtomicU64::new(0);
static BOOT_STACK_HI: AtomicU64 = AtomicU64::new(0);

/// 把执行换到一条**带 guard page** 的启动栈上（ADR-760 第三十四片）。
///
/// 为什么需要：`.bss` 里那条 `[u8; 64 * 1024]` 下面没有 guard page，踩穿它会
/// 静默踩进相邻静态量。而 `t_task_exit` 已经量到 42 KB、余量不到 22 KB
/// （第三十三片）。换成 `alloc_va_range` + `map` 出来的栈之后第一页不映射，
/// 踩穿立刻 `#PF`；`#PF` 在坏栈上再压一帧就是 `#DF`，那条判据（第三十三片）
/// 当场报 `kernel stack overflow`。**两层合起来，溢出从"静默"变成"有名字"。**
///
/// 为什么换栈点选在 `after_switch` 而不是 `take_over` 的 `stack_top`：
/// `take_over` 那一刻 `ready` 还是 false、空闲帧表还没建，`alloc_va_range` 与
/// `phys_alloc` 都跑不起来；而 `after_switch` 一进来这些就都有了。
///
/// 失败时**不换栈**，继续用 `.bss` 那条并打一行 warn：
/// 启动路径上宁可少一层保护，也不能因为一条加固措施起不来。
pub fn relocate_to_guarded_stack(cont: extern "C" fn(usize) -> !) -> ! {
    // 64 页 = 256 KiB：`desktop-ui` 在 debug 下把 `Desktop` 整值放栈上。
    // 历史 32 页（128 KiB）只够音乐并入前的构造峰值；并入安全中心后实测在 `pages=32` 启动栈上
    // 出现 #DF（`cr2` 落在下方未映射 guard 页内，`rsp` 同步下穿 guard），故扩到 64 页保留余量。
    // 第一页是 guard（不映射），所以整段 VA 要 65 页。
    const PAGES: usize = 64;
    if let Some((lo, hi)) = build_guarded_boot_stack(PAGES) {
        // `guard_mapped` 是本片唯一的自证：guard 页没进页表 ⇒ 踩到它必然 `#PF`，
        // 这是分页硬件的保证，不需要真去踩一次。`body_mapped` 是反证 ——
        // 只看前者会被"整段都没映射"蒙过去。
        crate::log_info!(
            "boot stack: 换到带 guard 的栈 pages={} 数据区=[{:#x}..{:#x}) guard=[{:#x}..{:#x}) guard_mapped={} body_mapped={}",
            PAGES, lo, hi, lo - PAGE as u64, lo,
            is_mapped(lo - PAGE as u64), is_mapped(lo));
        // 只换 rsp、写回同一个 CR3、尾跳 —— 复用既有的 `mm_relocate`，不新开 asm。
        // SAFETY: 新栈已映射且由本函数独占；`aspace_cr3_read` 只读控制寄存器
        let cr3 = unsafe { aspace_cr3_read() };
        // SAFETY: 目标栈 32 页全部可写、`cont` 声明为 `-> !`；换栈之后不可能 ret 回来
        unsafe {
            core::arch::asm!(
                "call mm_relocate",
                in("rdi") cr3,
                in("rsi") hi - 16,
                in("rdx") cont,
                in("rcx") 0usize,
            );
        }
        unreachable!()
    }
    crate::log_warn!("boot stack: 分配失败，继续用 .bss 那条（**没有** guard page）");
    cont(0)
}

/// 建一条 `pages` 页数据 + 1 页 guard 的栈，成功返回 `(数据区 lo, 数据区 hi)`。
///
/// 顺序与 `sched::spawn_inner` 完全一致（那边是唯一的另一处建栈）：
/// `alloc_va_range` → `phys_alloc` → `map`，第一页留作 guard。
fn build_guarded_boot_stack(pages: usize) -> Option<(u64, u64)> {
    let va = alloc_va_range(pages + 1)?;
    let frames = phys_alloc(pages.trailing_zeros() as u8, MOD_BOOT).ok()?;
    let map_lo = va.0 + PAGE as u64;
    let m = map(VirtAddr(map_lo), frames, PageFlags::RW).ok()?;
    // 这块栈与内核同寿命：不能让它走 `Mapping::drop` 把映射撤掉、把页框还回去
    core::mem::forget(m);
    let hi = va.0 + (pages as u64 + 1) * PAGE as u64;
    BOOT_STACK_HI.store(hi, Ordering::Release);
    BOOT_STACK_LO.store(map_lo, Ordering::Release);
    Some((map_lo, hi))
}

/// 启动栈是否已经有 guard page。`sched::init_boot_task` 用它填 `Task::guarded`。
pub fn boot_stack_guarded() -> bool {
    BOOT_STACK_LO.load(Ordering::Acquire) != 0
}

/// 启动上下文那条栈的**数据区** VA 区间。`sched` 用它登记任务 0 的栈边界，
/// 这样被抢占时能判断"异常帧确实就在这条栈上"。
///
/// 换到带 guard 的栈之后（第三十四片），返回的是数据区：guard 页不在里面，
/// 所以 `stack_fill` 这类按区间写哨兵的调用不会碰到它。
/// 没换成功时退回 `.bss` 那条 —— 它没有 guard，但那时也没有别的选择。
pub fn boot_stack_range() -> (u64, u64) {
    let lo = BOOT_STACK_LO.load(Ordering::Acquire);
    if lo != 0 {
        return (lo, BOOT_STACK_HI.load(Ordering::Acquire));
    }
    let st = s();
    let l = core::ptr::addr_of!(st.boot_stack) as u64;
    (l, l + st.boot_stack.len() as u64)
}

/// 该 VA 是否已映射（探针必须“确认未映射”，不能猜）。
///
/// **刻意不加锁**：`alloc_va_range` / `map` 在持 VMM 的循环里要读它，加了就是自死锁。
/// 多核之后的正确性论证不是"没人并发写"，而是**所有写者都在 VMM(20) 锁里**：
/// 所以持锁调用（`alloc_va_range` 的扫描、`map` 的冲突检查）看到的必然是稳定状态。
/// 锁**外**的调用（探针、用例、`frontier_covered`）读到的是无保证快照——
/// 今天这些点只出现在 BSP 且中断窗口关着的时候，多核压力测试不能依赖这一点。
pub fn is_mapped(va: u64) -> bool {
    if !is_ready() || VirtAddr::new(va).is_none() {
        return false;
    }
    let hhdm = s().hhdm;
    // SAFETY: 只读遍历自建表
    unsafe {
        let mut table = (s().pml4_phys + hhdm) as *const Page;
        let mut level = 3u8;
        loop {
            let entry = (*table).0[idx(va, level)];
            if entry & P_PRESENT == 0 {
                return false;
            }
            if level == 0 || entry & P_HUGE != 0 {
                return true;
            }
            table = ((entry & ADDR_MASK) + hhdm) as *const Page;
            level -= 1;
        }
    }
}

/// 一个 VA **真正生效**的访问权限。两位规则不同，必须分开算：
/// **P / W / U/S 逐级相与**（每级都许可才许可），**NX 逐级相或**（任一级置了不可执行就算）。
/// 为什么需要它而不是只看叶子：上级表项的 U/S=0 在叶子里根本看不见（ADR-026）。
/// `None` = 这条链没走通（某一级不存在，或撞上 2 MiB 大页而 VA 不在大页首项）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveFlags {
    pub user: bool,
    pub writable: bool,
    pub executable: bool,
    /// 沿途用到的表项数（2..=4）：用例用它确认自己真的走完了整条链
    pub levels: u8,
}

pub fn effective_flags(va: u64) -> Option<EffectiveFlags> {
    if !is_ready() {
        return None;
    }
    effective_flags_in(s().pml4_phys, va)
}

/// **当前 CR3 那棵树**里某个 VA 的生效位。用户缓冲校验必须用它而不是 `effective_flags`：
/// 后者走启动那棵树（`pml4_phys` 只在 take_over 写一次，`aspace_switch` 只动 CR3），
/// 而子进程跑在自己的 AS 里 ⇒ 校验的树与拷贝真正用的树不是同一张。
/// S5c 实测过后果：shell 的 `console_write` 恒 `E_FAULT`，横幅一个字都出不来。
/// ADR-070 A4"同一 VA 在两棵树里各自映射"在用户缓冲这条路上由本函数兑现。
///
/// 与 `effective_flags` 同一纪律：**不取锁**（所有写者都在 VMM(20) 里），
/// 所以能在 `with_vmm_lock` 内部调用。
pub fn current_effective_flags(va: u64) -> Option<EffectiveFlags> {
    if !is_ready() {
        return None;
    }
    // SAFETY: 只读 CR3（ring0 特权读），不写状态、不取锁；原语只动 rax，不碰栈与标志。
    let root = unsafe { aspace_cr3_read() };
    let f = effective_flags_in(root, va);
    // **ADR-725 打点（打点整体在 mm 内部 ⇒ 零新增环内引用）**：
    // 用户页「读不到」时把当时的地址空间身份打出来 —— 这样才能分清是
    // 「读的一刻不在 boot AS」还是「boot AS 里那页没了」。只打前 8 次。
    if f.is_none() && va >= USER_VA_BASE {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= 8 {
            crate::log_info!(
                "mm: 用户页无映射 va={:#x} aslot={:?} cr3={:#x}（第 {} 次）",
                va, as_slot_of_cr3(root), root, n
            );
        }
    }
    f
}

/// 按**槽号**读另一张 AS 里某个 VA 的生效位（P5c-3：15/16 号要校验 entry 可执行、
/// 栈页可写、StartupInfo 页**只读**，而那些页都在子 AS 里，不在当前 CR3 上）。
/// 与 `effective_flags` 共用同一段遍历，差别只有根从哪来。
pub fn aspace_effective_flags(slot: u16, va: u64) -> Option<EffectiveFlags> {
    let root = aspace_root(slot)?;
    effective_flags_in(root, va)
}

/// 同 `aspace_effective_flags`，但**要求调用方已持有 VMM 锁**。
///
/// 为什么要两个版本：`aspace_effective_flags` 经 `aspace_root` **自取锁**，
/// 所以任何已经持锁的组合操作（如 `copy_from_user_in`）调它会撞
/// 「重入获取 rank=20」。
///
/// **这条踩过一次**（BACKLOG §466）：我先把 `aspace_root` 拆出 `_locked` 版给
/// `copy_from_user_in` 用，却漏了 `aspace_effective_flags` 是它的**间接调用者**
/// ⇒ 内核直接 `L4 sync: 重入获取 rank=20` 崩在 `t_load_into_child_as` 之前。
///
/// 前提：调用方持有 VMM 锁。**单次查询用 `aspace_effective_flags`**。
pub fn aspace_effective_flags_locked(slot: u16, va: u64) -> Option<EffectiveFlags> {
    let root = aspace_root_locked(slot)?;
    effective_flags_in(root, va)
}

/// 按**槽号**取那台 AS 的 PML4 物理地址（ADR-175）。
///
/// 从 `aspace_effective_flags` 里提出来的：`copy_from_user_in` 也要取同一个根，
/// 而「怎么取根」只该有一份实现（两处各写一遍就会有一处忘了 `e.used` 判）。
pub fn aspace_root(slot: u16) -> Option<u64> {
    if !is_ready() {
        return None;
    }
    let _g = vmm();
    aspace_root_locked(slot)
}

/// 同 `aspace_root`，但**要求调用方已持有 VMM 锁**。
///
/// 为什么要两个版本：`VMM_LOCK` 是 rank 锁、**不可重入**（`IrqGuard` + rank 断言）。
/// `copy_from_user_in` 要把「取根 → 校验 → 翻译 → 读」放在**同一次持锁期**里
/// （否则校验结论与读到帧之间有窗口，另一颗 CPU 可以在这中间 `aspace_destroy`
/// 并归还帧），所以它必须先拿锁再调这个，不能调自取锁的那个。
///
/// 前提：调用方持有 VMM 锁。**单次查询用 `aspace_root`**。
pub fn aspace_root_locked(slot: u16) -> Option<u64> {
    let e = aspaces().items.get(usize::from(slot))?;
    if !e.used {
        return None;
    }
    Some(e.pml4)
}

fn effective_flags_in(root: u64, va: u64) -> Option<EffectiveFlags> {
    if VirtAddr::new(va).is_none() {
        return None;
    }
    let hhdm = s().hhdm;
    // SAFETY: 只读遍历自建表，前提与 `is_mapped` 相同（所有写者都在 VMM(20) 锁里）
    unsafe {
        let mut table = (root + hhdm) as *const Page;
        let mut level = 3u8;
        let mut permit = !0u64;
        let mut nx_any = 0u64;
        let nlevels;
        loop {
            let entry = (*table).0[idx(va, level)];
            if entry & P_PRESENT == 0 {
                return None;
            }
            permit &= entry;
            nx_any |= entry & P_NX;
            if level == 0 || entry & P_HUGE != 0 {
                nlevels = 4 - level;
                break;
            }
            table = ((entry & ADDR_MASK) + hhdm) as *const Page;
            level -= 1;
        }
        Some(EffectiveFlags {
            user: permit & P_USER != 0,
            writable: permit & P_WRITE != 0,
            executable: nx_any == 0,
            levels: nlevels,
        })
    }
}

// ------------------------------------------------------------------ ADR-066（W2 P4）

/// 只读翻译遍历，返回 va 所在 4 KiB 页的物理基址（ADR-066 翻译等价的第二台仪器）。
/// 前提与 `is_mapped` 同：刻意不加锁，所有写者都在 VMM(20) 内；锁外读是无保证快照。
/// 大页 ⇒ 块物理基 + 块内偏移再下取整到 4 KiB；叶子 ⇒ 叶子物理基。不 present/非规范 ⇒ None。
pub fn phys_of(va: u64) -> Option<u64> {
    if !is_ready() {
        return None;
    }
    phys_of_in(s().pml4_phys, va)
}

/// `phys_of` 的**按根**版本（ADR-175）：走 `root` 这张表翻译 `va`。
///
/// 用途只有一个但很关键：内核上下文要读**另一个 AS** 里的用户页时，
/// 当前 CR3 是内核页表、翻译不出来。Linux 的 `access_process_vm` 对这件事的
/// 说法是一句话：**Do not walk the page table directly, use get_user_pages**——
/// 拿到页框再经 direct map 访问，**不切 CR3**。这里就是那个「拿页框」。
///
/// 前提与 `phys_of` 同：只读遍历，所有写者都在 VMM(20) 锁内；锁外读是无保证快照。
pub fn phys_of_in(root: u64, va: u64) -> Option<u64> {
    if !is_ready() || VirtAddr::new(va).is_none() {
        return None;
    }
    let hhdm = s().hhdm;
    // SAFETY: 只读遍历自建表，前提与 is_mapped 相同
    unsafe {
        let mut table = (root + hhdm) as *const Page;
        let mut level = 3u8;
        loop {
            let entry = (*table).0[idx(va, level)];
            if entry & P_PRESENT == 0 {
                return None;
            }
            if level == 0 {
                return Some(entry & ADDR_MASK);
            }
            if entry & P_HUGE != 0 {
                let span = 1u64 << (12 + 9 * level as u64);
                return Some(((entry & ADDR_MASK) + (va & (span - 1))) & !(PAGE as u64 - 1));
            }
            table = ((entry & ADDR_MASK) + hhdm) as *const Page;
            level -= 1;
        }
    }
}

fn user_pages_walk(
    table_pa: u64,
    level: u8,
    base_va: u64,
    hhdm: u64,
    permit: u64,
    nx_any: u64,
    out: &mut [(u64, u8)],
    n: &mut usize,
    truncated: &mut bool,
) {
    if *n >= out.len() {
        *truncated = true;
        return;
    }
    // SAFETY: `table_pa` 是已分配页表的物理地址（调用方在 VMM(20) 锁内传入根表，
    // 下级只取 PRESENT 项且掩 `ADDR_MASK`），HHDM 直接映射保证读安全；只读 u64 项。
    unsafe {
        let table = (table_pa + hhdm) as *const Page;
        let i_max = if level == 3 { 256 } else { 512 };
        for i in 0..i_max {
            if *n >= out.len() {
                *truncated = true;
                return;
            }
            let entry = (*table).0[i];
            if entry & P_PRESENT == 0 {
                continue;
            }
            let shift = 12 + 9 * level as u32;
            let entry_va = base_va + ((i as u64) << shift);
            let p_permit = permit & entry;
            let p_nx = nx_any | (entry & P_NX);
            let is_leaf = level == 0 || (level <= 2 && entry & P_HUGE != 0);
            if is_leaf {
                if p_permit & P_USER == 0 {
                    continue;
                }
                let span_pages = 1usize << (9 * level as usize);
                let mut fl = 0u8;
                if p_permit & P_WRITE != 0 {
                    fl |= 1;
                }
                if p_nx == 0 {
                    fl |= 2;
                }
                for k in 0..span_pages {
                    if *n >= out.len() {
                        *truncated = true;
                        return;
                    }
                    out[*n] = (entry_va + (k as u64) * 4096, fl);
                    *n += 1;
                }
            } else if level > 0 && p_permit & P_USER != 0 {
                user_pages_walk(
                    entry & ADDR_MASK,
                    level - 1,
                    entry_va,
                    hhdm,
                    p_permit,
                    p_nx,
                    out,
                    n,
                    truncated,
                );
            }
        }
    }
}

/// ADR-879：在 VMM(20) 锁内枚举低半（PML4 0..255）有效 U/S=1 可读用户映射页。
///
/// `aslot = None` 表示当前 CR3（`aspace_cr3_read` 真 CR3，不是启动基树）；`Some(slot)` 查该槽根。
/// `out` 按 VA 升序写入 `(页内首地址 VA, flags)`（`flags` bit0=可写、bit1=可执行）。
/// 返回 `Some((写入条数, truncated))`；`truncated` 表示候选数达到 `out.len()` 而提前停止。
/// 表槽不存在返回 `None`。函数返回时 VMM 锁已释放，调用方不得持锁调用本函数。
pub fn user_pages(aslot: Option<u16>, out: &mut [(u64, u8)]) -> Option<(usize, bool)> {
    if !is_ready() || out.is_empty() {
        return None;
    }
    let mut count = 0usize;
    let mut truncated = false;
    let ok = with_vmm_lock(|| {
        // `s().pml4_phys` 是启动期基树，`aspace_switch` 只改 CR3；当前用户映射必须读真 CR3。
        let cur_root = (unsafe { aspace_cr3_read() }) & !(PAGE as u64 - 1);
        let root = match aslot {
            Some(slot) => aspace_root_locked(slot),
            None => Some(cur_root),
        };
        let Some(root_pa) = root else {
            return false;
        };
        let hhdm = s().hhdm;
        user_pages_walk(root_pa, 3, 0, hhdm, !0u64, 0, out, &mut count, &mut truncated);
        true
    });
    if ok {
        Some((count, truncated))
    } else {
        None
    }
}

/// ADR-879：在 VMM(20) 锁内按目标根表经 HHDM 物理映射读出一整页可读用户内存。
///
/// 不走用户虚拟地址直读，不受当前 CR3、SMAP/AC 位或 trap 页表切换影响；读与页表遍历同持锁。
pub fn read_user_page(aslot: Option<u16>, va: u64, dst: &mut [u8]) -> bool {
    if va & (PAGE as u64 - 1) != 0 || dst.len() != PAGE || !is_ready() {
        return false;
    }
    with_vmm_lock(|| {
        let hhdm = s().hhdm;
        let root = match aslot {
            Some(slot) => aspace_root_locked(slot),
            None => Some((unsafe { aspace_cr3_read() }) & !(PAGE as u64 - 1)),
        };
        let Some(root_pa) = root else {
            return false;
        };
        let mut table_pa = root_pa;
        let mut level = 3u8;
        loop {
            let index = idx(va, level);
            let entry = unsafe { (*((table_pa + hhdm) as *const [u64; 512]))[index] };
            if entry & P_PRESENT == 0 || entry & P_USER == 0 {
                return false;
            }
            if level == 0 || (level <= 2 && entry & P_HUGE != 0) {
                let span = (PAGE as u64).wrapping_mul(1u64 << (9 * level as u64));
                let mask = !span.wrapping_sub(1) & ADDR_MASK;
                let pa = (entry & mask) + (va & !mask);
                let src = (pa + hhdm) as *const u8;
                unsafe {
                    core::ptr::copy_nonoverlapping(src, dst.as_mut_ptr(), PAGE);
                }
                return true;
            }
            table_pa = entry & ADDR_MASK;
            level -= 1;
        }
    })
}

/// 只读回叶子表项原始值（ADR-066 见证行用：宿主机按 PAT 规则独立重算属性位对账）。
/// 大页 VA 返回大页项本身。前提与 `is_mapped` 同。
pub fn leaf_value(va: u64) -> Option<u64> {
    if !is_ready() || VirtAddr::new(va).is_none() {
        return None;
    }
    let hhdm = s().hhdm;
    // SAFETY: 只读遍历自建表，前提与 is_mapped 相同
    unsafe {
        let mut table = (s().pml4_phys + hhdm) as *const Page;
        let mut level = 3u8;
        loop {
            let entry = (*table).0[idx(va, level)];
            if entry & P_PRESENT == 0 {
                return None;
            }
            if level == 0 || entry & P_HUGE != 0 {
                return Some(entry);
            }
            table = ((entry & ADDR_MASK) + hhdm) as *const Page;
            level -= 1;
        }
    }
}

/// 把覆盖 va 的 2 MiB 大页换成 512 个**翻译等价**的 4 KiB 叶子（ADR-066，W2 P4）。
///
/// 协议（顺序有意义）：先取清零 PT 页（失败 ⇒ OutOfMemory，原大页原样）；填 512 叶子
/// （物理沿用同块、属性复制旧项、PAT 从大页 bit12 翻译到叶子 bit7、不复制 P_HUGE）；
/// 单次对齐写换 PD 项（上级 P/W/U/NX 不许变窄）；本 CPU invlpg + 块基址一次 shootdown
/// （INVLPG 失效覆盖该地址的任意条目含 2MiB，ADR-023 协议；TCG 只验协议计数）。
/// 已是 PT ⇒ 幂等空操作；不 present ⇒ NotMapped。PT 页走 new_table_frame 同形
/// （MOD_BOOT、永不归还）⇒ 成功拆分 free_frames 永久 −1，这是明码代价。
/// 上下文 KERNEL/IRQ_OFF，持 VMM(20)，可能阻塞（等回执）；ISR 禁用。
pub fn split_huge(va: VirtAddr) -> Result<(), MmError> {
    if !is_ready() {
        return Err(MmError::NotInit);
    }
    if VirtAddr::new(va.0).is_none() || (va.0 & (PAGE as u64 - 1)) != 0 {
        return Err(MmError::InvalidAddress);
    }
    let block = va.0 & !(LARGE_PAGE - 1);
    let _g = vmm();
    let hhdm = s().hhdm;
    // SAFETY: va 已验规范；自建表经 HHDM 可达；持 VMM，写者串行化
    let pd_entry: *mut u64 = unsafe {
        let mut table = (s().pml4_phys + hhdm) as *mut Page;
        let e3 = &mut (*table).0[idx(block, 3)] as *mut u64;
        if *e3 & P_PRESENT == 0 {
            return Err(MmError::NotMapped);
        }
        if *e3 & P_HUGE != 0 {
            return Err(MmError::Unsupported); // 1 GiB 大页本内核不铺，真出现说明表被写坏
        }
        table = ((*e3 & ADDR_MASK) + hhdm) as *mut Page;
        let e2 = &mut (*table).0[idx(block, 2)] as *mut u64;
        if *e2 & P_PRESENT == 0 {
            return Err(MmError::NotMapped);
        }
        if *e2 & P_HUGE != 0 {
            return Err(MmError::Unsupported);
        }
        table = ((*e2 & ADDR_MASK) + hhdm) as *mut Page;
        &mut (*table).0[idx(block, 1)] as *mut u64
    };
    // SAFETY: pd_entry 是上一步走到的有效 level-1 表项；持 VMM
    let old = unsafe { *pd_entry };
    if old & P_PRESENT == 0 {
        return Err(MmError::NotMapped);
    }
    if old & P_HUGE == 0 {
        return Ok(()); // 已拆过：幂等空操作，不分页、不发 IPI、计数不变
    }
    // 故障注入（ADR-066 验收 OOM 格）：在取 PT 页的调用点强制失败，验证原大页原样。
    let pt: Option<u64> = if cfg!(feature = "fault-split-oom") { None } else { new_table_frame() };
    let Some(pt_phys) = pt else {
        return Err(MmError::OutOfMemory); // 此刻尚未碰 PD 项，原大页原样
    };
    let attr = old & (P_WRITE | P_USER | P_NX | P_PWT | P_PCD);
    // 大页的 PAT 在 bit12，叶子的 PAT 在 bit7：翻译而不复制（复制 P_HUGE 会把 WB 变 UC- 族）
    let pat_leaf = if old & (1 << 12) != 0 { 1 << 7 } else { 0 };
    let base_phys = old & ADDR_MASK;
    // SAFETY: pt_phys 来自 new_table_frame（清零、HHDM 覆盖）；512 项在一页内；
    // PT 尚未挂进 PD，无并发读者；持 VMM
    unsafe {
        let pt_page = (pt_phys + hhdm) as *mut Page;
        for k in 0..512u64 {
            (*pt_page).0[k as usize] = (base_phys + k * PAGE as u64) | P_PRESENT | attr | pat_leaf;
        }
    }
    // 单次 8 字节对齐写发布：读者要么见旧大页、要么见填好的 PT，无半截状态
    let new_pd = pt_phys | P_PRESENT | (old & (P_WRITE | P_USER | P_NX));
    // SAFETY: pd_entry 有效且持 VMM；对齐 8 字节写在 x86 上原子
    unsafe { *pd_entry = new_pd };
    tlb_invalidate(block);
    shootdown_others(block);
    Ok(())
}

/// 公开解映射入口（ADR-066：P4 验收"块内空一叶再 map"、P5 惰性区间 drop 的真实调用者）。
/// 持 VMM 调既有 unmap_pages（逐页 clear_leaf + shootdown）。**不放手 VA 保留**（调用方自理；
/// HHDM VA 本无保留）。只作用于 4 KiB 叶子；对大页/不 present 幂等空操作（要先拆）。
/// **约束（P4 实测踩出）**：不得清"还将被释放的 RAM 帧"的 HHDM 别名——fi_final_free 的毒化
/// 经 HHDM 直写，别名缺失会 ring0 #PF。调用方要么先恢复叶子，要么只用非 HHDM 别名 VA
/// （P5 惰性区间住用户窗口）或 PMM 覆盖外的尾页（P4 用例）。
/// KERNEL；可能阻塞。不改 Mapping::drop 语义。
pub fn unmap(va: VirtAddr, pages: usize) {
    if VirtAddr::new(va.0).is_none() {
        return;
    }
    let _g = vmm();
    unmap_pages(va, pages);
}

/// 把一段 **HHDM 未覆盖** 的物理 MMIO 窗口映射到保留 VA，UC-（ADR-066，原文主语义：
/// 4 GiB 之上的 MMCFG/PCI MMIO 没有映射，按 PAT 用 UC；供 ECAM 多段/MSI-X/NVMe BAR）。
///
/// 检查顺序：参数/ready → 与 usable 相交拒（InvalidAddress，不许把 RAM 别名 UC 化）→
/// 区间内任一页已被 HHDM 映射拒（Unsupported，覆盖内重铺推迟，ADR-066 决策 5）。
/// 与 map_mmio 分工：后者是今天 PCI BAR 路径（自动发 VA、无覆盖检查），不动。
/// 返回 MmioMapping：drop 解映射 + 放手保留、不还帧（既有语义）。
/// **ADR-454**：为 `map_hole` 挑一个合法的 `pa`（判据用）。
///
/// 合法 = 页对齐 + **不在任何 usable 区** + **未被 HHDM 覆盖**。
/// 这三条正是 `map_hole` 自己拒绝的三种情况（`:2155` / `:2168` / `:2174`）。
///
/// 为什么要它：判据原写硬编码 `0xFEC0_0000`（q35 IOAPIC），
/// 而 8 GiB 机器上 HHDM 覆盖到 10 GiB ⇒ 该地址不再合法（ADR-452 实测）。
/// **判据不能假设机器大小。**
pub fn pick_map_hole_pa(pages: usize) -> Option<u64> {
    if pages == 0 || !is_ready() {
        return None;
    }
    let len = pages as u64 * PAGE as u64;
    let n = s().region_count;
    // 起点：HHDM 大页覆盖的末尾之上（那之下全被覆盖）
    let mut pa = hhdm_huge_end();
    // 上限：46 位物理地址空间（避免无限循环）
    const LIMIT: u64 = 1u64 << 46;
    while pa + len <= LIMIT {
        // **ADR-455**：这条检查在结构上**永远不会触发**。
        //
        // 证明：`map_top` = max(所有 usable/boot_reclaimable 区的 end)（`:1070`），
        // HHDM 铺到 `align_up(map_top, LARGE_PAGE)`（`:1113`），
        // 而本函数从 `hhdm_huge_end()` 开始搜索 ⇒ `pa >= map_top >= 所有 usable 区的 end`。
        //
        // **那为什么还留着**：搜索起点是可变的实现细节。
        // 若将来有人把起点改成 0（想找更低的地址），这条检查**立刻变成承重的**；
        // 删它就会让那个改动静默引入「把 RAM 别名 UC 化」的错误。
        //
        // 判据层面：去掉它**两档都不变红**（ADR-454 §715f 实测）—— 那不是「恰好」，是上面那个证明。
        // 所以**它不能被负样本证明**，而不是「偶然没测到」。
        let mut in_usable = false;
        for r in &regs()[..n] {
            if r.usable && pa < r.base + r.length && r.base < pa + len {
                in_usable = true;
                break;
            }
        }
        if !in_usable {
            // 条件二：不能被 HHDM 覆盖
            let mut covered = false;
            for k in 0..pages as u64 {
                if is_mapped(s().hhdm + pa + k * PAGE as u64) {
                    covered = true;
                    break;
                }
            }
            if !covered {
                return Some(pa);
            }
        }
        // 步进：按 2 MiB 跳（HHDM 大页粒度，减少迭代）
        pa += LARGE_PAGE;
    }
    None
}
pub fn map_hole(pa: u64, pages: usize) -> Result<MmioMapping, MmError> {
    if pages == 0 || (pa % PAGE as u64) != 0 {
        return Err(MmError::InvalidAddress);
    }
    if !is_ready() {
        return Err(MmError::NotInit);
    }
    // ADR-070 决策 2：第一个非内核 AS 创建之后，内核半区冻结。map_hole 是今天唯一的
    // 运行期内核半区写点，所以闸在这里；拒绝是契约违例（KernelHalfFrozen），不是资源不够。
    if kernel_half_frozen() {
        return Err(MmError::KernelHalfFrozen);
    }
    let len = pages as u64 * PAGE as u64;
    let n = s().region_count;
    for r in &regs()[..n] {
        if r.usable && pa < r.base + r.length && r.base < pa + len {
            return Err(MmError::InvalidAddress);
        }
    }
    let hhdm = s().hhdm;
    for k in 0..pages as u64 {
        if is_mapped(hhdm + pa + k * PAGE as u64) {
            crate::log_warn!("map_hole refused: {:#x} 已被 HHDM 覆盖（覆盖内重铺推迟，ADR-066）", pa);
            return Err(MmError::Unsupported);
        }
    }
    let va = alloc_va_range(pages).ok_or(MmError::OutOfMemory)?;
    let flags = PageFlags::DEVICE;
    {
        let _g = vmm();
        for k in 0..pages {
            let a = va.0 + (k as u64) * PAGE as u64;
            let p = pa + (k as u64) * PAGE as u64;
            if let Err(e) = set_leaf(a, p | flags.bits(), false, false) {
                for j in 0..k {
                    clear_leaf(VirtAddr(va.0 + (j as u64) * PAGE as u64));
                }
                return Err(e);
            }
            tlb_invalidate(a);
        }
    }
    MAP_CALLS.fetch_add(1, Ordering::Relaxed);
    MAPPED_PAGES.fetch_add(pages, Ordering::Relaxed);
    Ok(MmioMapping { virt: va, pages })
}

// ------------------------------------------------------ ADR-070（W3 P1）地址空间
//
// 第一刀的形状：**没有用户进程**。能建一个"用户半区为空、内核半区与 AS_KERNEL 逐位相等"
// 的地址空间，能在它上面跑一段内核代码（切换按"不同才写 CR3"），能销毁并回基线。
// 产品路径（map/unmap/walk/只读判据）今天仍然只认 AS_KERNEL——把"当前 AS"接进那些路径
// 是 P3 之后进程真跑起来时的事，本轮不动它们（矩阵 45 行因此一行都不该变）。

/// 非内核地址空间的定长表容量。与 `MAX_LAZY_REGIONS` 同一口径：今天无 workload 依据，
/// 按"接缝够用"定尺；P3 的 workload 实测（Q2）之后再重定。
/// AS 表容量。**P5c-3a 从 4 提到 8**，依据是两条真实并存的用量，不是"凑个 2 的幂"：
/// - 进程侧：`proc::MAX_PROCESSES = 4`，而 `process_create` 一进程一张 AS ⇒ 上限 4；
/// - 用例侧：`t_aspace_switch_isolation` 同时持有 2 张（a1/a2，跑的过程中不与进程重叠，
///   但 `t_aspace_map_vmo`/P1 那一族的 2 张与 c-3 用例的 4 张**可能同 boot 串行共存**，
///   因为它们都在 `.ktests` 里注册、彼此只要求"进来得是空的"，不是"全局只许两张"）；
/// - 4 + 2 = 6 是实测会同时要格子的最大组合，取 8 留一格余量。
///   **代价如实写**：`AS_ON` 与表项数组同步变大（每格 `AspaceEntry` 约 152 字节 ⇒ 8 格 1.2 KB，
///   在 `.bss`），且槽号位宽不变（`u8`），`running_on` 只增不减的语义不变。
pub const MAX_ADDR_SPACES: usize = 32768;

/// 表项。全 Copy 数值（与 `LazyRegion` 同律）：PML4 物理地址 + 它自己建的表页帧号清单。
/// **只记自己建的**：高 256 项复制的是*项*，下层表是共享的内核表，销毁时绝不能还它们
/// （BACKLOG §147 的第 1 条结论——还了就是把内核半区抽掉）。
#[derive(Clone, Copy)]
struct AspaceEntry {
    used: bool,
    pml4: u64,
    /// 本 AS 自己取的表页帧号（PML4 那张 + 之后按需的）。0 = 空槽（帧 0 永不可分配）。
    /// 上限：PML4 1 张 + 低半区 256 项 × 每项一棵 3 层树的最坏 3 张 = 769，
    /// 但 P1 只建空 AS（1 张），给 16 是"接缝够用"的尺，不是推导值。
    pt_frames: [u64; AS_PT_SLOTS],
    pt_count: usize,
    /// **对象世代号**（P5c-1，ADR-075 决策 4 的补充）：`aspace_new` 在旧值上 +1，
    /// `aspace_release` 不清零 ⇒ 槽位复用后旧句柄的 `(slot, gen)` 必然对不上。
    gen: u32,
    /// **这张 AS 名下当前映射着的页数**（ADR-132 决策 2 的 `pages` 字段用）。
    /// 记账点在 `map_shared` 成功之后与 `AspaceMapping::drop` 清叶子之后，都在 VMM 里，
    /// 所以它是一个可对账的量；`saturating` 处理"退多了"（那是调用方的账错了，由判据抓）。
    /// **口径**：数的是**映射页**，不是物理常驻页（后者今天没有量具）。
    mapped: u32,
}

const AS_PT_SLOTS: usize = 16;
const AS_EMPTY: AspaceEntry =
    AspaceEntry { used: false, pml4: 0, pt_frames: [0; AS_PT_SLOTS], pt_count: 0, gen: 0, mapped: 0 };

#[derive(Clone, Copy)]
struct AspaceTable {
    items: [AspaceEntry; MAX_ADDR_SPACES],
}

struct AspaceCell(UnsafeCell<AspaceTable>);
// SAFETY: 与 LazyCell 同律——读写全在 VMM(20) 内，互斥由锁提供；载荷全 Copy，无别名逃逸。
unsafe impl Sync for AspaceCell {}

static ASPACES: AspaceCell = AspaceCell(UnsafeCell::new(AspaceTable { items: [AS_EMPTY; MAX_ADDR_SPACES] }));

/// "这颗 CPU 曾跑过这个 AS"的位图，**从表项里搬出来单独放**（ADR-075 决策 2 的实现约束）。
/// bit i = CPU i 曾切入过；只增不减（换走时不摘：摘除要证明"不会再有该 AS 的 TLB 条目"，TCG 观测不到）。
/// 唯一的写点是 `aspace_switch`（换人路径）与 `aspace_register_cpu`（用例），**都不取 VMM**：
/// 换人点在 IF=0 下运行，为了登记位图去取 VMM(20) 会把本 CPU 的 shootdown 回执
/// 绑在"别的 CPU 正持着 VMM 等回执"上 ⇒ 跨 CPU 互等（实测见 M13：每次换人都登记 = `L4 mm: shootdown 超时`）。
/// 复位只发生在 `aspace_new` 发布槽位**之前**：那时还没有任何任务能切进这个槽，
/// 所以不存在"复位吃掉并发登记"的窗口；槽位被复用时同理。
static AS_ON: [AtomicU8; MAX_ADDR_SPACES] = [const { AtomicU8::new(0) }; MAX_ADDR_SPACES];

#[inline]
fn aspaces() -> &'static mut AspaceTable {
    // SAFETY: 调用方持 VMM（本模块内所有调用点都在 vmm() _guard 之后）
    unsafe { &mut *ASPACES.0.get() }
}

/// 地址空间柄（RAII）。丢弃即销毁：解映射低半区（今天为空）、归还**自己建的**表页、
/// 清表项。与 `LazyHandle` 同形：表里记帧号，归还走 `frame_put`（ADR-063 的共享归还路径，
/// 到 0 才真还），不在锁内做可能阻塞的事。
#[must_use = "地址空间柄丢弃即销毁，随手丢弃等于这个 AS 不存在"]
pub struct AspaceHandle {
    slot: u16,
}

impl AspaceHandle {
    /// 这个 AS 的槽号（`AS_ON` 的索引，也是 `Task::as_slot` 里存的那个数）。
    /// 纯数值，不取锁；柄本身已经保证槽号是当初那个 AS 的。
    pub fn slot(&self) -> u16 {
        self.slot
    }

    /// 这个 AS 的 PML4 物理地址（切换要用；表读在 VMM 内）。
    pub fn pml4(&self) -> Option<u64> {
        let _g = vmm();
        let e = aspaces().items[usize::from(self.slot)];
        if e.used { Some(e.pml4) } else { None }
    }

    /// 内核半区（PML4 高 256 项）与 `AS_KERNEL` **逐项相等**的见证（ADR-070 A1）。
    /// 返回 (比对项数, 不等项数)。读的是两张表的 raw 项，含缓存属性位——
    /// "翻译等价"必须连属性一起等价，否则 UC 窗口在两个 AS 里属性不同就是错。
    pub fn kernel_half_matches(&self) -> Option<(usize, usize)> {
        let _g = vmm();
        let e = aspaces().items[usize::from(self.slot)];
        if !e.used {
            return None;
        }
        let hhdm = s().hhdm;
        // SAFETY: 两张表都是本内核自建的页表页，经 HHDM 可达；持 VMM，写者串行化
        unsafe {
            let mine = (e.pml4 + hhdm) as *const Page;
            let kernel = (s().pml4_phys + hhdm) as *const Page;
            let mut diff = 0usize;
            for i in 256..512 {
                if (*mine).0[i] != (*kernel).0[i] {
                    diff += 1;
                }
            }
            Some((256, diff))
        }
    }

    /// 用户半区（PML4 低 256 项）此刻的 present 项数。P1 建的 AS 必须是 0。
    pub fn user_half_present(&self) -> Option<usize> {
        let _g = vmm();
        let e = aspaces().items[usize::from(self.slot)];
        if !e.used {
            return None;
        }
        let hhdm = s().hhdm;
        // SAFETY: 同上
        unsafe {
            let mine = (e.pml4 + hhdm) as *const Page;
            Some((0..256).filter(|&i| (*mine).0[i] & P_PRESENT != 0).count())
        }
    }
}

impl Drop for AspaceHandle {
    fn drop(&mut self) {
        aspace_release(self.slot);
    }
}

/// 建一个非内核地址空间：新 PML4 页（`MOD_AS_PT`，有主人），高 256 项从 `AS_KERNEL`
/// **复制项**（下层表共享，Linux `pgd_alloc` 的形状，Q5 裁决），低 256 项清零。
/// 表满/分配失败返回 None（已取的帧就地归还，不留无主帧）。上下文 KERNEL，取 VMM。
fn aspace_new_slot() -> Option<(u16, u32)> {
    if !is_ready() {
        return None;
    }
    let _g = vmm();
    let t = aspaces();
    let slot = (0..MAX_ADDR_SPACES).find(|&i| !t.items[i].used)?;
    // 取 PML4 页：走 frame_get/frame_put 的共享归还路径（ADR-063），owner 记 MOD_AS_PT。
    // 这里不能拿 OwnedFrames 然后 forget——那正是 MOD_BOOT 的老路，台账回不了基线。
    let f = match phys_alloc(0, MOD_AS_PT) {
        Ok(f) => f,
        Err(_) => return None,
    };
    let pml4 = f.base().0;
    let frame = pml4 / PAGE as u64;
    core::mem::forget(f); // 主人改记在表里（pt_frames），归还走 aspace_release
    let hhdm = s().hhdm;
    // SAFETY: pml4 刚分配、HHDM 覆盖全部物理内存；持 VMM
    unsafe {
        let mine = (pml4 + hhdm) as *mut Page;
        core::ptr::write_bytes(mine as *mut u8, 0, PAGE);
        let kernel = (s().pml4_phys + hhdm) as *const Page;
        for i in 256..512 {
            (*mine).0[i] = (*kernel).0[i];
        }
    }
    AS_ON[slot].store(0, Ordering::Release);
    let gen = t.items[slot].gen.wrapping_add(1);
    t.items[slot] = AspaceEntry { used: true, pml4, pt_frames: [0; AS_PT_SLOTS], pt_count: 0, gen, mapped: 0 };
    t.items[slot].pt_frames[0] = frame;
    t.items[slot].pt_count = 1;
    AS_PT_LIVE.fetch_add(1, Ordering::Relaxed);
    Some((slot as u16, gen))
}

/// 建一张 AS 并交出一个 **RAII 柄**（丢弃即销毁）。用例与内核自己的映射继续用它。
pub fn aspace_new() -> Option<AspaceHandle> {
    let (slot, _) = aspace_new_slot()?;
    Some(AspaceHandle { slot })
}

/// 建一张**内核侧持有**的 AS，返回 `(槽号, 世代)`，**不给 RAII 柄**（P5c-3a，ADR-075 决策 2/3）。
///
/// 为什么要另一种入口：`AspaceHandle` 是 non-Copy 且 `Drop` 里要取 VMM，
/// 放进 `proc::ProcEntry` 既不能 const 初始化、也不可能在 VMM 锁内安全丢弃（P1 就撞过这条）。
/// 所以进程名下那张 AS 的**主人是 proc 表**：`process_create` 记下 `(slot, gen)`，
/// `proc_discard`/`proc_reap` 归还名额时调 `aspace_destroy`。
/// 与 `aspace_new` 共用同一段实体（同一格 `gen` 递增、同一份 `AS_ON` 复位、同样只记自建表页），
/// 差别只在"谁负责收"——ktest 自己的 AS 继续用 RAII，两条路各配自己的证人。
pub fn aspace_new_kernel() -> Option<(u16, u32)> {
    aspace_new_slot()
}

/// 销毁内核侧持有的那张 AS（`aspace_new_kernel` 的另一半）。
/// 槽不存在返回 false（幂等：`proc_reap` 与显式收场都调它，第二次就是无效操作）。
/// **调用前提是这张 AS 上没有活着的任务**（ADR-074 的契约顺序：任务先死、映射再丢、AS 最后销），
/// 这条前提不由本函数检查——它由 `proc` 的 `threads == 0` 闸保证。
pub fn aspace_destroy(slot: u16) -> bool {
    let live = {
        let _g = vmm();
        // `get` 而不是下标：槽号越界必须是"没有这张 AS"，
        // 而不是把越界夹到最后一格去销毁别人的 AS（第一版写成 min 就是这个错）
        aspaces().items.get(usize::from(slot)).map_or(false, |e| e.used)
    };
    if !live {
        return false;
    }
    aspace_release(slot);
    true
}

/// 销毁一个 AS（柄丢弃时调）。P1 的低半区为空，所以今天只做"归还自己建的表页 + 清表项"。
/// **归还顺序**：先清表项（别的上下文从此查不到它），再逐帧 `frame_put`。
/// `frame_put` 自己取 PMM——所以这里**必须先放 VMM**（20 之内取 30 合法，但 frame_put
/// 到 0 会走 fi_final_free → 台账，那条路今天与 VMM 无嵌套冲突；保持"依次获取"最稳）。
fn aspace_release(slot: u16) {
    let frames = {
        let _g = vmm();
        let t = aspaces();
        let e = &mut t.items[usize::from(slot)];
        if !e.used {
            return;
        }
        let n = e.pt_count;
        let mut out = [0u64; AS_PT_SLOTS];
        out[..n].copy_from_slice(&e.pt_frames[..n]);
        // **gen 活过销毁**（P5c-3a 修的那条 ABA，`proc::job_destroy` 同一形状）：
        // 整项写回 AS_EMPTY 会把 gen 复位成 0，下一张 AS 复用这格又变 1
        // ⇒ 旧句柄的 `(slot, gen)` 重新匹配上，世代号就白加了。
        let gen = e.gen;
        *e = AS_EMPTY;
        e.gen = gen;
        (out, n)
    };
    // 锁外归还：frame_put 到 0 才真还（毒化 + 台账 + free_frames），与 SharedFrame::drop 同律
    for i in 0..frames.1 {
        if let Err(e) = frame_put(frames.0[i]) {
            free_violation(e, PhysAddr(frames.0[i] * PAGE as u64), MOD_AS_PT);
        }
    }
    AS_PT_LIVE.fetch_sub(frames.1, Ordering::Relaxed);
}

/// 这张 AS 名下当前映射着的页数（ADR-132）：槽不存在或已销毁返回 `None`。
///
/// **口径**：数的是映射页（`map_shared` 成功 +n、`AspaceMapping::drop` -n），
/// 不是物理常驻页——后者今天没有量具，别把它当 RSS 用。
#[must_use]
pub fn aspace_mapped_pages(slot: u16) -> Option<u32> {
    let _g = vmm();
    aspace_mapped_pages_locked(slot)
}

/// 调用方已持 VMM 锁时的映射页读数（proc_reap 在同一临界区内取走）。
pub fn aspace_mapped_pages_locked(slot: u16) -> Option<u32> {
    let e = aspaces().items.get(usize::from(slot))?;
    if e.used { Some(e.mapped) } else { None }
}

/// 按槽号读它的 PML4 物理地址（槽不存在返回 None）。**给登记路径用一次**：
/// 换人热路径不该为了查根表去取 VMM——那会把别的 CPU 的 shootdown 等待绑到本 CPU 上，
/// 而本 CPU 此刻 IF=0（ADR-075 决策 2 的实现约束）。
pub fn aspace_pml4_of(slot: u16) -> Option<u64> {
    let _g = vmm();
    let e = aspaces().items.get(usize::from(slot))?;
    if e.used { Some(e.pml4) } else { None }
}

/// 这个 AS 槽**当前这次使用**的世代号（不存在返回 None）。句柄要存 `(slot, gen)` 两格，
/// 理由同 `proc::job_gen`：只比槽号会让新 AS 继承旧 AS 的句柄（槽号是复用的）。
pub fn aspace_gen(slot: u16) -> Option<u32> {
    let _g = vmm();
    let e = aspaces().items.get(usize::from(slot))?;
    if e.used { Some(e.gen) } else { None }
}

/// `(槽号, 世代)` 两者都对才算活着（句柄使用前的活性判据）。
pub fn aspace_live(slot: u16, gen: u32) -> bool {
    aspace_gen(slot) == Some(gen)
}

/// 此刻存在的非内核 AS 数（收尾判据与用例自足用）。
pub fn aspace_count() -> usize {
    let _g = vmm();
    aspaces().items.iter().filter(|e| e.used).count()
}

/// 读一个 AS 的 CPU 位图（ADR-072 见证）。slot 不存在返回 None。
/// 位图本体是 `AS_ON`（不取锁的原子）；这里取 VMM 只为了判"这个槽还在不在"。
pub fn aspace_running_on(slot: u16) -> Option<u8> {
    let _g = vmm();
    let e = aspaces().items.get(usize::from(slot))?;
    if e.used { Some(AS_ON[usize::from(slot)].load(Ordering::Acquire)) } else { None }
}

/// 手动把一颗 CPU 登记进 AS 的位图（**用例专用**：产品路径由 `aspace_switch` 自动登记）。
/// 返回登记前的位图。slot 不存在返回 None。
pub fn aspace_register_cpu(slot: u16, cpu: usize) -> Option<u8> {
    let bit = 1u8.checked_shl(cpu as u32)?;
    let _g = vmm();
    let e = aspaces().items.get(usize::from(slot))?;
    if !e.used { return None; }
    let cell = &AS_ON[usize::from(slot)];
    let old = cell.fetch_or(bit, Ordering::AcqRel);
    Some(old)
}

// ------------------------------------------------------ ADR-074（W3 P4）往指定 AS 铺映射

/// 一次 `aspace_map` 能铺的最大页数。与 `MAX_LAZY_PAGES` 同一口径：接缝够用，欠 workload 依据。
pub const MAX_AS_MAP_PAGES: usize = 16;

/// 读**指定 AS** 里某个 VA 的叶子表项（第二台仪器：不靠切 CR3、不碰用户页，所以与 SMAP 无关）。
/// 不存在/不 present 返回 None。ADR-074 的 C6/C7 用它对照两棵树。
/// `aspace_leaf` 的按槽号版（P5c-3：15/16 号要校验 entry/sp/StartupInfo 的 VA 在**子 AS** 里已映射，
/// 而那时手里只有 proc 表记的槽号，没有 RAII 柄）。判据与它逐字相同：槽在、根有效、只走已存在的表。
pub fn aspace_leaf_slot(slot: u16, va: VirtAddr) -> Option<u64> {
    if VirtAddr::new(va.0).is_none() {
        return None;
    }
    let _g = vmm();
    let e = aspaces().items.get(usize::from(slot))?;
    if !e.used {
        return None;
    }
    // SAFETY: 根是表里核对过的有效 PML4，va 规范，持 VMM，create=false 只走已存在的表
    let leaf = unsafe { walk_leaf_in(e.pml4, None, va.0, false, false, false)? };
    let v = leaf.get();
    if v & P_PRESENT == 0 { None } else { Some(v) }
}

pub fn aspace_leaf(space: &AspaceHandle, va: VirtAddr) -> Option<u64> {
    aspace_leaf_slot(space.slot, va)
}

/// 往指定 AS 铺的一段**共享**映射（ADR-074 决策 3）。帧的主人不是它（是 VMO），
/// 这里每页只持一个 `frame_get` 参考。丢弃即"清叶子 + 按位图 shootdown + 逐帧 put"。
///
/// 生命周期契约：**映射柄先丢、AS 柄后丢**。反了也不泄漏帧（Drop 里核对 AS 还在不在，
/// 不在就只还参考——表页已经归还，没有叶子可清），但少一次清叶子，所以用例按契约写。
#[must_use = "映射柄丢弃即解映射并还参考，随手丢弃等于这段映射不存在"]
pub struct AspaceMapping {
    /// `None` = 内核那份 AS（今天所有任务共用它，见 `aspace_map_self`）。
    as_slot: Option<u16>,
    /// 铺映射那一刻槽的世代号。槽被销毁并复用后，即使新 AS 的 PML4 恰好
    /// 拿到同一物理帧，也不能把旧映射的 Drop 认到新 AS 的叶子上（ABA）。
    as_gen: u32,
    root: u64,
    va: VirtAddr,
    pages: usize,
    frames: [u64; MAX_AS_MAP_PAGES],
    /// 只用于归还失败时的 L4 文案（真正的归属在 FrameInfo 里）。
    owner: ModuleId,
}

impl AspaceMapping {
    /// 这份映射铺在哪张 AS 里（`None` = 内核那份）。P6b 的归属搬迁用它认人：
    /// 只搬"目标 AS 是子进程那张"的项，创建者自己的镜像映射不动。
    pub fn as_slot(&self) -> Option<u16> {
        self.as_slot
    }
    pub fn virt(&self) -> VirtAddr {
        self.va
    }
    pub fn pages(&self) -> usize {
        self.pages
    }
}


/// **容器段被 `AsMap` 撤掉的次数**（ADR-237 观测）。
static CONTAINER_ASMAP_DROPS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 读「容器段被 `AsMap` 撤掉的次数」（ADR-237）。
pub fn container_asmap_drops() -> u32 {
    CONTAINER_ASMAP_DROPS.load(core::sync::atomic::Ordering::Relaxed)
}
impl Drop for AspaceMapping {
    fn drop(&mut self) {
        // **ADR-237：`AsMap` 也覆盖容器段**（此前观测只看了 `Map`）。
        //
        // ADR-236 之后 `容器段撤映射=0→0` 但 `末次回收gi=2(含容器=true)` 仍出现 ——
        // 因为那条 `owned` 里的是 `OwnedItem::AsMap`，它走 `walk_leaf_in` 手动清叶子，
        // **不经过 `unmap_pages`**，所以那个计数器不涨。
        #[cfg(feature = "unmap-trace")]
        if self.va.0 >= 0x1000_c0000 && self.va.0 < 0x1000_d0000 {
            CONTAINER_ASMAP_DROPS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        let n = self.pages.min(MAX_AS_MAP_PAGES);
        let mut out = [0u64; MAX_AS_MAP_PAGES];
        out[..n].copy_from_slice(&self.frames[..n]);
        {
            let _g = vmm();
            // 内核 AS 没有表项可核对，它永远在；非内核 AS 要核对"还是当初那一棵"
            let live = match self.as_slot {
                None => true,
                Some(slot) => {
                    let e = &aspaces().items[usize::from(slot)];
                    e.used && e.gen == self.as_gen && e.pml4 == self.root
                }
            };
            if live {
                let mask = match self.as_slot {
                    None => None,
                    Some(slot) => Some(AS_ON[usize::from(slot)].load(Ordering::Acquire)),
                };
                for k in 0..n {
                    let a = self.va.0 + (k as u64) * PAGE as u64;
                    // SAFETY: root 刚核对过（或就是内核根），这段叶子是本结构铺的，持 VMM
                    if let Some(mut leaf) = unsafe { walk_leaf_in(self.root, None, a, false, false, false) } {
                        //
                        // ADR-177 切片 2：**清叶子之前先读它现在指向哪个帧**。
                        // 原来这里只清叶子、归还时按 `self.frames`（构造时记的帧号）put。
                        // COW 换过叶子之后，叶子指的已经不是构造时那一帧了——
                        // 按旧帧号 put 会让旧帧被多 put 一次（DoubleFree，实测撞过
                        // `L4 integrity: DoubleFree base=0x2f000 owner=3`），
                        // 而新帧永远没人归还（静默漏帧）。
                        // 读**叶子实际指向的那一帧**让两边账自然守恒：
                        // COW 负责 put 旧帧，这里负责 put 新帧。
                        let actual = leaf.get();
                        if actual & P_PRESENT != 0 {
                            out[k] = (actual & ADDR_MASK) / PAGE as u64;
                        }
                        leaf.set(0);
                        tlb_invalidate(a);
                        // 清完叶子才等回执，回执收齐之前不还帧（ADR-023/072）。
                        // 非内核 AS 只通知跑过它的 CPU；内核 AS 的改动仍全广播。
                        match mask {
                            Some(m) => shootdown_masked(a, m),
                            None => shootdown_others(a),
                        }
                    }
                }
                // VA 保留跟着映射一起放手（与 Mapping::drop 同律）。用例里那个固定 VA 没有保留，
                // 这一句就是无效操作；syscall 路径的 VA 是 alloc_user_va_range 发的，必须还。
                release_va_locked(self.va.0);
                UNMAPPED_PAGES.fetch_add(n, Ordering::Relaxed);
                // 按 AS 的页计数（ADR-132）：与 map_shared 的 +n 对称；这里同样持 VMM。
                if let Some(slot) = self.as_slot {
                    if let Some(e) = aspaces().items.get_mut(usize::from(slot)) {
                        if e.used {
                            e.mapped = e.mapped.saturating_sub(n as u32);
                        }
                    }
                }
            }
        }
        // 锁外还参考：frame_put 到 0 才真还（毒化 + 台账 + free_frames），与 aspace_release 同律
        for f in out.iter().take(n) {
            if let Err(err) = frame_put(*f) {
                free_violation(err, PhysAddr(*f * PAGE as u64), self.owner);
            }
        }
    }
}

/// 把 `frames`（帧号清单，主人仍是调用方）铺进 `space` 的用户半区 `va` 处。
///
/// 四条前置，每条都是结构性的而不是"再查一遍"：
/// 1. **W^X**：收的是 `PageFlags`，而它只能由 `PageFlags::new` 造，W+X 在构造期就失败了。
/// 2. **只许用户半区**：高 256 项的下层表是与内核**共享**的，写那里等于改内核表
///    （ADR-070 决策 2 的冻结），所以直接 `KernelHalfFrozen`。
/// 3. **冲突在那棵树里判**：`AlreadyMapped` 查的是 `space` 的根，不是内核根——
///    这是"同一 VA 在两个 AS 里各自映射互不影响"（ADR-070 A4）的实现点。
/// 4. **不拥有帧**：每页 `frame_get` 拿一个参考，Drop 里 `frame_put` 还它。
///
/// 上下文 KERNEL，取 VMM；可能阻塞（Drop 里等 shootdown 回执）。失败不留半截映射。
pub fn aspace_map(
    space: &AspaceHandle,
    frames: &[u64],
    va: VirtAddr,
    flags: PageFlags,
    owner: ModuleId,
) -> Result<AspaceMapping, MmError> {
    let _g = vmm();
    let e = &aspaces().items[usize::from(space.slot)];
    if !e.used {
        return Err(MmError::NoSuchAspace);
    }
    let root = e.pml4;
    let gen = e.gen;
    map_shared(root, Some(space.slot), gen, frames, va, flags, owner)
}

/// 铺进**内核那份 AS** 的用户半区（ADR-074 决策 4 的 P4b 形状）。
/// 今天所有任务共用 AS_KERNEL，所以 syscall 14 的"映射进调用者自己的 AS"就是这一份；
/// P5 起每进程一份 AS，那个入口改成查任务的 AS 槽，本函数留给内核自己的映射用。
/// 与 `aspace_map` 的三点不同：根是内核 PML4、新建表页记 `MOD_BOOT`（内核生命周期）、
/// 解映射时**全广播** shootdown（内核 AS 在每颗在线 CPU 上都跑过）。
pub fn aspace_map_self(
    frames: &[u64],
    va: VirtAddr,
    flags: PageFlags,
    owner: ModuleId,
) -> Result<AspaceMapping, MmError> {
    map_shared(s().pml4_phys, None, 0, frames, va, flags, owner)
}

/// 按**槽号**铺映射（ADR-075 决策 6：14 号的 `rdx`=AS 句柄那条路）。
/// 与 `aspace_map` 是同一实体，差别只在引用的来源：那里是"当初建它的 RAII 柄"，
/// 这里是句柄表里核过世代号的槽号 ⇒ 没有柄可依赖，`used` 必须自己核。
/// 槽位在这一步之后被销毁也不危险：`AspaceMapping::drop` 本来就要重核
/// `e.used && e.pml4 == self.root`，核不过就不清叶子（ADR-074 的契约）。
///
/// 上下文 KERNEL，取 VMM；失败不留半截映射。
pub fn aspace_map_slot(
    slot: u16,
    frames: &[u64],
    va: VirtAddr,
    flags: PageFlags,
    owner: ModuleId,
) -> Result<AspaceMapping, MmError> {
    let _g = vmm();
    let e = aspaces().items.get(usize::from(slot)).ok_or(MmError::NoSuchAspace)?;
    if !e.used {
        return Err(MmError::NoSuchAspace);
    }
    map_shared(e.pml4, Some(slot), e.gen, frames, va, flags, owner)
}

/// **ADR-447：大页映射的独立所有权句柄。**
///
/// ## 为什么不用 `AspaceMapping`
///
/// ADR-444 撞在 `MAX_AS_MAP_PAGES = 16`，而一个 2 MiB 大页是 **512** 帧。
/// 把它扩到 512 会让每个 `AspaceMapping` 从 128 字节涨到 4 KiB+，栈上不可接受。
///
/// ## 关键洞察：连续帧不需要逐个记
///
/// `phys_alloc_above`（`:3637`）把基帧号强制按 `n` 对齐：
/// 对 `order=9`（n=512），返回的 512 帧**必然 2 MiB 对齐且连续**。
/// 所以只需记「基帧号 + 大页个数」，**不需要 512 个帧号**。
pub struct HugeMapping {
    as_slot: Option<u16>,
    as_gen: u32,
    root: u64,
    va: VirtAddr,
    /// 基帧号（必然 512 对齐）。
    base_frame: u64,
    /// 2 MiB 大页个数。
    huge_pages: usize,
    owner: ModuleId,
}

impl HugeMapping {
    /// 映射的虚地址。
    pub const fn virt(&self) -> VirtAddr { self.va }
    /// 2 MiB 大页个数。
    pub const fn huge_pages(&self) -> usize { self.huge_pages }
}

impl Drop for HugeMapping {
    fn drop(&mut self) {
        {
            let _g = vmm();
            let live = match self.as_slot {
                None => true,
                Some(slot) => {
                    let e = &aspaces().items[usize::from(slot)];
                    e.used && e.gen == self.as_gen && e.pml4 == self.root
                }
            };
            if live {
                const HUGE: u64 = 2 * 1024 * 1024;
                for k in 0..self.huge_pages {
                    let a = self.va.0 + (k as u64) * HUGE;
                    // SAFETY: root validated, va canonical, VMM held
                    if let Some(mut leaf) = unsafe { walk_leaf_in(self.root, None, a, false, false, false) } {
                        leaf.set(0);
                        tlb_invalidate(a);
                    }
                }
            }
        }
        for k in 0..self.huge_pages {
            let f = self.base_frame + (k as u64) * 512;
            if let Err(e) = frame_put(f) {
                free_violation(e, PhysAddr(f * PAGE as u64), self.owner);
            }
        }
    }
}

/// **ADR-447：建立 2 MiB 大页映射（不碰 `map_shared`）。**
///
/// `base_frame` 必须 512 对齐（`phys_alloc(9)` 保证），`va` 必须 2 MiB 对齐且在低半区。
pub fn aspace_map_huge(
    space: &AspaceHandle,
    base_frame: u64,
    va: VirtAddr,
    huge_pages: usize,
    flags: PageFlags,
    owner: ModuleId,
) -> Result<HugeMapping, MmError> {
    const HUGE: u64 = 2 * 1024 * 1024;
    if !is_ready() {
        return Err(MmError::NotInit);
    }
    if huge_pages == 0 || base_frame % 512 != 0 {
        return Err(MmError::InvalidAddress);
    }
    if VirtAddr::new(va.0).is_none() || (va.0 % HUGE) != 0 {
        return Err(MmError::InvalidAddress);
    }
    if idx(va.0, 3) >= 256 {
        return Err(MmError::KernelHalfFrozen);
    }
    let _g = vmm();
    let e = aspaces().items.get(usize::from(space.slot)).ok_or(MmError::NoSuchAspace)?;
    if !e.used {
        return Err(MmError::NoSuchAspace);
    }
    let root = e.pml4;
    let gen = e.gen;
    for k in 0..huge_pages {
        let a = va.0 + (k as u64) * HUGE;
        // SAFETY: root validated, va canonical and 2MiB aligned, VMM held
        if let Some(leaf) = unsafe { walk_leaf_in(root, None, a, false, false, false) } {
            if leaf.present() {
                return Err(MmError::AlreadyMapped);
            }
        }
    }
    let mut done = 0usize;
    for k in 0..huge_pages {
        let a = va.0 + (k as u64) * HUGE;
        let f = base_frame + (k as u64) * 512;
        let shared = frame_get(f);
        core::mem::forget(shared);
        if let Err(err) = set_leaf_in(root, Some(space.slot), a, f * PAGE as u64 | flags.bits() | P_HUGE, true, flags.user) {
            for j in 0..done {
                let b = va.0 + (j as u64) * HUGE;
                // SAFETY: same as above
                if let Some(mut leaf) = unsafe { walk_leaf_in(root, None, b, false, false, false) } {
                    leaf.set(0);
                    tlb_invalidate(b);
                }
            }
            for j in 0..=done {
                let g = base_frame + (j as u64) * 512;
                if let Err(e2) = frame_put(g) {
                    free_violation(e2, PhysAddr(g * PAGE as u64), owner);
                }
            }
            return Err(err);
        }
        tlb_invalidate(a);
        done += 1;
    }
    MAP_CALLS.fetch_add(1, Ordering::Relaxed);
    MAPPED_PAGES.fetch_add(huge_pages * 512, Ordering::Relaxed);
    Ok(HugeMapping { as_slot: Some(space.slot), as_gen: gen, root, va, base_frame, huge_pages, owner })
}
/// 两个入口共用的铺设体。调用方已持 VMM 并核对过根。
fn map_shared(
    root: u64,
    as_slot: Option<u16>,
    as_gen: u32,
    frames: &[u64],
    va: VirtAddr,
    flags: PageFlags,
    owner: ModuleId,
) -> Result<AspaceMapping, MmError> {
    if !is_ready() {
        return Err(MmError::NotInit);
    }
    if frames.is_empty() || frames.len() > MAX_AS_MAP_PAGES {
        return Err(MmError::InvalidAddress);
    }
    if VirtAddr::new(va.0).is_none() || (va.0 & (PAGE as u64 - 1)) != 0 {
        return Err(MmError::InvalidAddress);
    }
    // 用户半区 = PML4 下标 0..256。高半区的下层表与内核共享，写它就是改内核表。
    if idx(va.0, 3) >= 256 {
        return Err(MmError::KernelHalfFrozen);
    }
    let n = frames.len();
    let mut got = [0u64; MAX_AS_MAP_PAGES];
    // 先整段查冲突：不留"铺了一半才发现冲突"的中间态
    for k in 0..n {
        let a = va.0 + (k as u64) * PAGE as u64;
        // SAFETY: root 是调用方核对过的有效 PML4，va 规范且页对齐，持 VMM
        if let Some(leaf) = unsafe { walk_leaf_in(root, None, a, false, false, false) } {
            if leaf.present() {
                return Err(MmError::AlreadyMapped);
            }
        }
    }
    for k in 0..n {
        let a = va.0 + (k as u64) * PAGE as u64;
        let f = frames[k];
        // frame_get 取 PMM(30)，这里持 VMM(20)：正向嵌套（lock-order.md）
        let shared = frame_get(f);
        got[k] = f;
        // 参考改记在返回的 AspaceMapping 里（与 aspace_new 记 pt_frames 同一手法）
        core::mem::forget(shared);
        if let Err(err) = set_leaf_in(root, as_slot, a, f * PAGE as u64 | flags.bits(), false, flags.user) {
            // 回滚：清掉已铺的叶子，还掉已拿的参考（含这一次）
            for j in 0..=k {
                let b = va.0 + (j as u64) * PAGE as u64;
                // SAFETY: 同上；j == k 那一页可能没写成，清它是幂等空操作
                if let Some(mut leaf) = unsafe { walk_leaf_in(root, None, b, false, false, false) } {
                    leaf.set(0);
                    tlb_invalidate(b);
                }
            }
            for j in 0..=k {
                if let Err(e2) = frame_put(got[j]) {
                    free_violation(e2, PhysAddr(got[j] * PAGE as u64), owner);
                }
            }
            return Err(err);
        }
        tlb_invalidate(a);
    }
    MAP_CALLS.fetch_add(1, Ordering::Relaxed);
    MAPPED_PAGES.fetch_add(n, Ordering::Relaxed);
    // 按 AS 的页计数（ADR-132 的 `pages`）：这里持着 VMM，直接改表项。
    if let Some(s) = as_slot {
        if let Some(e) = aspaces().items.get_mut(usize::from(s)) {
            if e.used {
                e.mapped = e.mapped.saturating_add(n as u32);
            }
        }
    }
    let mut out = AspaceMapping { as_slot, as_gen, root, va, pages: n, frames: [0; MAX_AS_MAP_PAGES], owner };
    out.frames[..n].copy_from_slice(&got[..n]);
    Ok(out)
}

/// 把本 CPU 切到给定 PML4。**只在目标与当前 CR3 不同时才写**（ADR-070 决策 4 / A2 判据）。
/// 返回"这次真的写了 CR3 吗"。调用方必须保证目标表的内核半区与 AS_KERNEL 等价
/// （否则一切换内核代码就取不到指）——这个前提由 `aspace_new` 的构造保证，
/// 而 A1 的见证函数负责把它变成可判的。
///
/// `me` 是调用方的 CPU 槽号（由调用方传入，避免本函数新增 arch:: 引用撞棘轮）。
/// `as_slot` 是目标 AS 的槽号（`None` = 切回内核表）；切换成功后把 `me` 登记进
/// `AS_ON[as_slot]`（ADR-072：只增不减）。
///
/// **本函数不取任何锁**（ADR-075 决策 2 的实现约束）：它的调用点之一是 IF=0 下的换人路径
/// （`sched::preempt_point`，异常出口），在那里取 VMM(20) 会让本 CPU 停在自旋里、
/// 取不到别的 CPU 发来的 shootdown IPI，而那个 CPU 正持着 VMM 等本 CPU 的回执 ⇒ 互等 6 ms 到 L4。
/// 槽号由调用方（`Task.as_slot`，登记时已核对过）传入，所以这里不需要为查表而拿锁。
///
/// # Safety
/// `pml4` 必须是本内核自建、内核半区已复制等价的有效 PML4 物理地址；
/// `as_slot` 必须是 `pml4` 所属 AS 的槽号（错传只会把一个多余的 CPU 位写进别的 AS 的位图，
/// 后果是收窄范围放大，不会漏通知）；调用时 IF 状态由调用方负责（本函数不动 IF）。
pub unsafe fn aspace_switch(pml4: u64, me: usize, as_slot: Option<u16>) -> bool {
    // SAFETY: 读 CR3 是特权读，调用方在 ring0；原语在上方 global_asm 里，只动 CR3
    let cur = unsafe { aspace_cr3_read() };
    if cur == pml4 {
        return false;
    }
    // SAFETY: 调用方保证 pml4 有效且内核半区等价；原语只换表不动栈
    unsafe { aspace_cr3_write(pml4) };
    CR3_WRITES.fetch_add(1, Ordering::Relaxed);
    // ADR-072：登记"这颗 CPU 曾跑过这个 AS"。只增不减（换走时不摘）。
    // 位图在 `AS_ON`（原子，不取锁）——见上面那段"本函数不取任何锁"。
    // 位图是 u8（8 位 = MAX_CPUS），checked_shl 在 me>=8 时返回 None，不引入 arch:: 引用。
    if let (Some(slot), Some(bit)) = (as_slot, 1u8.checked_shl(me as u32)) {
        if let Some(cell) = AS_ON.get(usize::from(slot)) {
            cell.fetch_or(bit, Ordering::AcqRel);
        }
    }
    true
}

/// 切回内核 AS 的便利入口。返回是否真的写了。`me` 同 `aspace_switch`。
///
/// # Safety
/// 同 `aspace_switch`；`our_cr3()` 非 0（启动已切换）。
pub unsafe fn aspace_switch_kernel(me: usize) -> bool {
    // SAFETY: our_cr3 是启动时建的内核表，前提由 take_over 保证；内核表没有 AS 槽
    unsafe { aspace_switch(our_cr3(), me, None) }
}

/// 已有非内核 AS 之后，内核半区的新映射一律拒绝（ADR-070 决策 2 的冻结前置，判据 A6）。
/// 今天唯一的运行期内核半区写点是 `map_hole`（`map`/`map_device` 的 VA 都在启动期定形），
/// 所以闸放在它的入口；将来若新增内核半区写点，必须同样过这道闸。
fn kernel_half_frozen() -> bool {
    let _g = vmm();
    aspaces().items.iter().any(|e| e.used)
}

// ------------------------------------------------------ ADR-067（W2 P5）惰性区间

/// 惰性区间容量（ADR-067 未决 5：今天无 workload 依据，按"接缝够用"定尺）。
pub const MAX_LAZY_REGIONS: usize = 4096;
pub const MAX_LAZY_PAGES: usize = 64;

/// ADR-894：`group` 字段的"无组"哨兵（64 号匿名区间与历史区间）。
pub const NO_GROUP: u16 = u16::MAX;
/// ADR-894：单个文件背/固定 VA 映射组的总页数上限（2048 页 = 8 MiB）。
/// libc.so 689KB≈173 页在此之内；再大须另裁（容量基线登记）。
pub const MAX_FILE_GROUP_PAGES: usize = 2048;
/// ADR-894：组内子区间数上限（= MAX_FILE_GROUP_PAGES / MAX_LAZY_PAGES）。
/// 回滚用栈数组按此小常量开，不跟 MAX_LAZY_REGIONS 走（AGENTS 栈纪律）。
pub const MAX_FILE_GROUP_CHUNKS: usize = 32;

/// 表项。存**数值**而不是 `Option<Mapping>` 数组：后者非 Copy 不能 const 初始化，
/// 且 Mapping::drop 会在已持 VMM 的编排里重入 VMM（重入即 L4）。归还走
/// `unmap + phys_free` 的依次取锁编排，与 Mapping::drop 同律（解映射在归还之前，
/// shootdown 由 unmap_pages 内部兑现，ADR-023）。
#[derive(Clone, Copy)]
struct LazyRegion {
    used: bool,
    base: u64,
    pages: u16,
    /// 已填充位图：占用唯一真相（ADR-065 同律）。
    filled: u16,
    owner: ModuleId,
    /// **这条区间属于哪个地址空间**（ADR-193）。
    ///
    /// ## 为什么必须有
    ///
    /// 原来没有这一格，`lazy_find(va)` 只按 VA 匹配 ⇒ 两个进程各自 `mmap` 到
    /// 相同 VA 时会命中**对方的区间**，`munmap` 可能释放别人的映射。
    ///
    /// `NO_ASPACE` = 内核 AS（或还没绑定）。
    as_slot: u16,
    /// **ADR-730**：这条区间属于哪个任务（全局序号；0 = 无归属）。
    /// mmap 建的区间在任务退出时由 `lazy_release_task` 收回。
    task: u32,
    /// ADR-894：映射权限位（bit0=W、bit1=X；0=只读/历史匿名 RW 语义）。
    prot: u16,
    /// ADR-894：组长槽号（成员指向组长，组长指向自己）；NO_GROUP=无组。
    /// munmap 按组整收；退出回收仍按 task 逐条（lazy_release_task 不变）。
    group: u16,
    /// 已填充页的物理基（帧 0 永不可分配 ⇒ 0 可作"无帧"哨兵）。
    frames: [u64; MAX_LAZY_PAGES],
}

const LAZY_EMPTY: LazyRegion =
    LazyRegion { used: false, base: 0, pages: 0, filled: 0, owner: ModuleId(0), as_slot: u16::MAX /* = NO_ASPACE，断言在 sched 侧 */, task: 0, prot: 0, group: NO_GROUP, frames: [0; MAX_LAZY_PAGES] };

#[derive(Clone, Copy)]
struct LazyTable {
    items: [LazyRegion; MAX_LAZY_REGIONS],
}

struct LazyCell(UnsafeCell<LazyTable>);
// SAFETY: 表的读写全部在 VMM(20) 内（lazy_new/demand_zero_try/lazy_release/查询），
// 互斥由锁提供；锁外只读快照不存在（调用方都持锁）。载荷全为 Copy 数值，无别名逃逸。
unsafe impl Sync for LazyCell {}

static LAZY: LazyCell = LazyCell(UnsafeCell::new(LazyTable { items: [LAZY_EMPTY; MAX_LAZY_REGIONS] }));

#[inline]
fn lazy_items() -> &'static mut LazyTable {
    unsafe { &mut *LAZY.0.get() }
}

static DEMAND_ZERO_COUNT: AtomicUsize = AtomicUsize::new(0);
/// 输家计数：分配了帧、但 map 撞 AlreadyMapped 而把帧归还的次数（ADR-067 决策 5 的证人）。
static DEMAND_ZERO_LOST: AtomicUsize = AtomicUsize::new(0);

/// 输家还帧次数（竞争格的直接判据；绝对帧差不用它，因为别的用例的延迟回收会污染窗口）。
pub fn demand_zero_lost() -> usize {
    DEMAND_ZERO_LOST.load(Ordering::Relaxed)
}

/// 已填页数（需求修复计数，用例与宿主机对账用，ADR-067 决策 7）。
pub fn demand_zero_count() -> usize {
    DEMAND_ZERO_COUNT.load(Ordering::Relaxed)
}

/// 在用区间数（"槽位回基线"判据的证人）。
pub fn lazy_region_count() -> usize {
    let _g = vmm();
    lazy_items().items.iter().filter(|r| r.used).count()
}

/// 惰性区间柄（ADR-067 决策 2）：OwnedSet 的一项挂这个；**丢弃即归还**——
/// 解映射全部已填充页、归还全部帧、放手整段 VA 保留。非 Copy：所有权唯一。
pub struct LazyHandle {
    slot: u16,
}

impl LazyHandle {
    /// **测试专用：把归属改成给定 AS**（ADR-193 的判据需要造「别人的区间」）。
    ///
    /// 生产路径不用它。存在的理由：boot 任务没有真 AS，靠切 AS 造不出「同名 VA
    /// 分属两个 AS」的局面，而那条正是本切片要证的。
    #[cfg(feature = "handles")]
    pub fn force_as_slot(&self, as_slot: u16) {
        let _g = vmm();
        let r = &mut lazy_items().items[usize::from(self.slot)];
        if r.used {
            r.as_slot = as_slot;
        }
    }

    /// **这条区间记下的地址空间归属**（ADR-193 的判据用）。
    ///
    /// 返回 `None` = 槽已释放。`u16::MAX` = 无 AS（内核 AS 或未绑定）。
    pub fn as_slot_of_region(&self) -> Option<u16> {
        let _g = vmm();
        let r = lazy_items().items[usize::from(self.slot)];
        if r.used {
            Some(r.as_slot)
        } else {
            None
        }
    }

    /// 区间起始 VA（用例装桩代码与竞争格需要；表读在 VMM 内）。
    pub fn base(&self) -> Option<u64> {
        let _g = vmm();
        let r = lazy_items().items[usize::from(self.slot)];
        if r.used { Some(r.base) } else { None }
    }
}

impl Drop for LazyHandle {
    fn drop(&mut self) {
        lazy_release(self.slot);
    }
}

/// 登记一段用户窗口内的惰性区间（决策 1/2）。VA 走 `alloc_user_va_range`（动态区、
/// 进共用保留表，ADR-028 分区规则结构兼容）。表满/参数错返回 None（已发的 VA 就地放手，
/// 不留无主保留）。上下文 KERNEL，取 VMM。
#[must_use = "惰性区间柄丢弃即归还，随手丢弃等于区间不存在"]
pub fn lazy_new(pages: usize, owner: ModuleId) -> Option<LazyHandle> {
    lazy_new_tagged(pages, owner, 0)
}

/// **ADR-730**：带任务归属的版本 —— mmap 用它，退出路径才能按任务收。
pub(crate) fn lazy_new_tagged(pages: usize, owner: ModuleId, task: u32) -> Option<LazyHandle> {
    if pages == 0 || pages > MAX_LAZY_PAGES || !is_ready() {
        return None;
    }
    let va = alloc_user_va_range(pages)?;
    let _g = vmm();
    for i in 0..MAX_LAZY_REGIONS {
        let r = &mut lazy_items().items[i];
        if !r.used {
            // **记下归属的 AS**（ADR-193）。
            //
            // **不能取 `our_cr3()`**（实测回归）：mmap syscall 在**内核上下文**里跑，
            // 那时的 CR3 可能还是内核表（boot 任务的），而 #PF 发生在**用户 AS** 里 ⇒
            // 记下的归属与故障 AS 不符 ⇒ `demand_zero_try` 找不到 ⇒
            // `unexpected #PF rip=0x100103000 cr2=0x100103000 err=0x15` ⇒ 任务被杀。
            //
            // 正确做法：取**调用方任务登记的 AS**（`set_aspace` 那一格），
            // 它才是这段 VA 将来真正会被访问时所在的地址空间。
            let as_slot = current_as_slot().unwrap_or(u16::MAX);
            *r = LazyRegion { used: true, base: va.0, pages: pages as u16, filled: 0, owner, as_slot, task, prot: 0, group: NO_GROUP, frames: [0; MAX_LAZY_PAGES] };
            // **ADR-729 打点**：>=16 页的区间只可能是用户程序 mmap 建的 —— 建出来就记一笔，
            // 好和后面"残留区间"的基址对上号（零环内边）。
            if pages >= 16 {
                crate::log_info!("lazy_new: base={:#x} pages={} as_slot={:?} slot={}",
                    va.0, pages, as_slot, i);
            }
            return Some(LazyHandle { slot: i as u16 });
        }
    }
    release_va_locked(va.0);
    None
}

/// ADR-894：文件背/固定 VA 映射组的错误面（121 号据此映射 ABI 错误码）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LazyFileErr {
    /// 形状错（零长/超上限/prot 非法/W+X/未对齐）。
    Invalid,
    /// 固定 VA 冲突或不在用户窗口（要么原样拿到、要么明确拒绝，同 14 号）。
    VaConflict,
    /// 表满/帧分配失败/VA 耗尽。
    Exhausted,
    /// 内容填充失败（调用方读盘错）。
    Fill,
    /// 页表安装失败。
    Map,
}

/// ADR-894（S2.5c 前置）：登记一段**预填**映射组，返回组基 VA。
///
/// 与 `lazy_new_tagged` 的区别：页不是缺页时 demand-zero 填，而是在 **syscall 上下文**
/// 逐页分配＋填充＋安装（故障路径不读盘——页缓存锁等级与忙等形态进不了 #PF，
/// ADR-894 §一.5）。`fill` 是调用方（sched）注入的内容提供者：mm 不认识文件系统
/// （依赖倒置，不新增模块边）；`None` = 匿名清零。文件区间全预填，filled 建满即全置，
/// demand-zero 不应再命中（取指故障若发生即 bug，ADR-067 决策 3 的 Kill 不变）。
///
/// 分组：单区间仍 ≤ MAX_LAZY_PAGES（.bss 成本钉死，ADR-178）；大段切连续子区间，
/// 组长槽号记进每格 `group`，munmap 按组整收。VA 按 chunk 保留（首 chunk 随
/// va_hint/内核发号，后续 chunk 在 base+delta 保留保证连续），回滚按 chunk 放手，
/// 不留无主保留。X 帧经 frame_seal 封存（ADR-116；FI 标志随释放/再分配复位）。
///
/// 锁纪律（demand_zero_try 同律）：查表/登记取 VMM，phys_alloc 取 PMM，fill 在
/// **mm 锁外**跑（调用方可能读盘），map 内取 VMM；依次获取不算嵌套。
pub fn lazy_new_file_group(
    total_pages: usize,
    owner: ModuleId,
    task: u32,
    prot_bits: u16,
    va_hint: u64,
    mut fill: Option<&mut dyn FnMut(&mut [u8]) -> bool>,
) -> Result<u64, LazyFileErr> {
    if total_pages == 0 || total_pages > MAX_FILE_GROUP_PAGES || !is_ready() {
        return Err(LazyFileErr::Invalid);
    }
    if prot_bits & !3 != 0 {
        return Err(LazyFileErr::Invalid);
    }
    let w = prot_bits & 1 != 0;
    let x = prot_bits & 2 != 0;
    let flags = PageFlags::new(w, x, true).map_err(|_| LazyFileErr::Invalid)?;
    if va_hint != 0 && (va_hint & (PAGE as u64 - 1)) != 0 {
        return Err(LazyFileErr::Invalid);
    }
    let as_slot = current_as_slot().unwrap_or(u16::MAX);
    let nchunks = (total_pages + MAX_LAZY_PAGES - 1) / MAX_LAZY_PAGES;
    let mut slots: [u16; MAX_FILE_GROUP_CHUNKS] = [NO_GROUP; MAX_FILE_GROUP_CHUNKS];
    let mut base_out: u64 = 0;
    let mut done: usize = 0;
    for c in 0..nchunks {
        let chunk_pages = core::cmp::min(MAX_LAZY_PAGES, total_pages - done);
        let va = if c == 0 {
            if va_hint != 0 {
                if !reserve_va_at(va_hint, chunk_pages) {
                    lazy_file_rollback(&slots, c);
                    return Err(LazyFileErr::VaConflict);
                }
                va_hint
            } else {
                match alloc_user_va_range(chunk_pages) {
                    Some(v) => v.0,
                    None => {
                        lazy_file_rollback(&slots, c);
                        return Err(LazyFileErr::Exhausted);
                    }
                }
            }
        } else {
            let at = base_out + done as u64 * PAGE as u64;
            if !reserve_va_at(at, chunk_pages) {
                lazy_file_rollback(&slots, c);
                return Err(LazyFileErr::VaConflict);
            }
            at
        };
        if c == 0 {
            base_out = va;
        }
        // 先占槽（filled=0），填充的锁间隙里槽位不被抢；VA 未发布给用户，
        // 同 AS 不会有故障命中这段（demand-zero 竞争窗在文件组里不存在）。
        // 查找与登记同在一段 VMM 内；release_va 必须在锁外（它自取 VMM，重入即 L4）。
        let slot_opt = {
            let _g = vmm();
            let mut found = None;
            for i in 0..MAX_LAZY_REGIONS {
                if !lazy_items().items[i].used {
                    found = Some(i as u16);
                    break;
                }
            }
            if let Some(i) = found {
                let leader = if c == 0 { i } else { slots[0] };
                lazy_items().items[i as usize] = LazyRegion {
                    used: true, base: va, pages: chunk_pages as u16, filled: 0,
                    owner, as_slot, task, prot: prot_bits, group: leader,
                    frames: [0; MAX_LAZY_PAGES],
                };
            }
            found
        };
        let slot = match slot_opt {
            Some(i) => i,
            None => {
                release_va(va);
                lazy_file_rollback(&slots, c);
                return Err(LazyFileErr::Exhausted);
            }
        };
        slots[c] = slot;
        for i in 0..chunk_pages {
            let Ok(frames) = phys_alloc(0, owner) else {
                lazy_file_rollback(&slots, c + 1);
                return Err(LazyFileErr::Exhausted);
            };
            let p = frames.base().0;
            // SAFETY: p 来自 phys_alloc，HHDM 覆盖全部 max_phys；页对齐；帧此刻归本路径独占。
            let buf = unsafe { core::slice::from_raw_parts_mut((p + s().hhdm) as *mut u8, PAGE) };
            let ok = match fill.as_mut() {
                Some(f) => f(buf),
                None => {
                    // SAFETY: 同上，清零整页（自由帧毒化 0xA5，不填就是交陈旧内存，ADR-064 同律）。
                    unsafe { core::ptr::write_bytes(buf.as_mut_ptr(), 0, PAGE) };
                    true
                }
            };
            if !ok {
                if let Err(e) = phys_free(PhysAddr(p), 0, owner) {
                    free_violation(e, PhysAddr(p), owner);
                }
                lazy_file_rollback(&slots, c + 1);
                return Err(LazyFileErr::Fill);
            }
            // ADR-894 片 b：有 AS 的调用方映进它自己的 PML4（aspace_map_slot 走
            // frame_get，与 14 号同律）；boot/内核上下文（as_slot=MAX）走原 map()。
            // 懒子系统原本只为内核 PML4 工作（demand-zero/64 从未在带 AS 的任务上
            // 被产品路径消费过）——文件背映射是第一个真实消费者，必须 AS-aware。
            let mapres = if as_slot == u16::MAX {
                map(VirtAddr(va + i as u64 * PAGE as u64), frames, flags)
                    .map(|m| core::mem::forget(m))
            } else {
                let r = aspace_map_slot(as_slot, &[p / PAGE as u64],
                    VirtAddr(va + i as u64 * PAGE as u64), flags, owner)
                    .map(|m| core::mem::forget(m));
                // phys_free 是 refcnt 感知：frame_get 后 2→1 只减不还，
                // 最后一个 frame_put（lazy_release 的 AS 分支）收。
                drop(frames);
                r
            };
            if mapres.is_err() {
                lazy_file_rollback(&slots, c + 1);
                return Err(LazyFileErr::Map);
            }
            if x {
                frame_seal(p / PAGE as u64);
            }
            let _g = vmm();
            let r = &mut lazy_items().items[slot as usize];
            r.frames[i] = p;
            r.filled |= 1 << i;
        }
        done += chunk_pages;
    }
    Ok(base_out)
}

/// ADR-894：组建立失败时按已占槽逆序回收（lazy_release 同一清理实体，不复制逻辑）。
fn lazy_file_rollback(slots: &[u16; MAX_FILE_GROUP_CHUNKS], n: usize) {
    for k in (0..n).rev() {
        if slots[k] != NO_GROUP {
            lazy_release(slots[k]);
        }
    }
}

/// 改一段惰性区间里**已填充页**的写权限。返回改了几页。
///
/// `writable=true` 走「加 P_WRITE、清 P_COW」；`false` 走「清 P_WRITE、置 P_COW」。
/// 两个方向都走 COW 位，所以「只读化之后再写」会落到 `cow_try` 而不是被当成越权杀进程。
///
/// **未填充页不改**：它们还不存在，权限在 `demand_zero_try` 建页时按当时的 `USER_RW` 定。
/// 这里返回的计数只数真正改到的页——0 表示「一页都没填充」，调用方据此报 `E_NOT_SUPPORTED`。
pub fn lazy_protect(base: u64, writable: bool) -> usize {
    if !is_ready() {
        return 0;
    }
    let _g = vmm();
    // 先找区间（表项是 Copy，取出来就不必一直借表）
    let mut hit: Option<(u16, u16, u16)> = None;
    for r in lazy_items().items.iter() {
        if r.used && r.base == base {
            hit = Some((r.pages, r.filled, r.as_slot));
            break;
        }
    }
    let Some((pages, filled, as_slot)) = hit else { return 0 };
    // ADR-894 片 b：走区间所属的树（MAX=内核根；否则该 AS 的根）。
    let root = if as_slot == u16::MAX {
        our_cr3()
    } else {
        match aspace_root_locked(as_slot) {
            Some(r) => r,
            None => return 0,
        }
    };
    if root == 0 {
        return 0;
    }
    let mut n = 0usize;
    for i in 0..pages as usize {
        if filled & (1 << i) == 0 {
            continue; // 未填充页：不存在，不改
        }
        let va = base + i as u64 * PAGE as u64;
        // SAFETY: root 是当前 PML4；va 页对齐；持 VMM；不建表
        let Some(mut leaf) = (unsafe { walk_leaf_in(root, None, va, false, false, true) }) else {
            continue;
        };
        let v = leaf.get();
        if v & P_PRESENT == 0 {
            continue;
        }
        leaf.set(if writable {
            (v | P_WRITE) & !P_COW
        } else {
            (v & !P_WRITE) | P_COW
        });
        tlb_invalidate(va);
        n += 1;
    }
    n
}
/// ADR-894 片 b：VA 所属惰性区间的页表根（MAX=内核根；否则该 AS 的根）。
/// 懒子系统原只为内核 PML4 工作；文件背映射是第一个带 AS 的真实消费者，
/// protect/读回必须走正确的树。调用方须已持 VMM。
fn lazy_root_of(va: u64) -> Option<u64> {
    let cur_as = current_as_slot().unwrap_or(u16::MAX);
    for r in lazy_items().items.iter() {
        if r.used && r.as_slot == cur_as && va >= r.base && va < r.base + r.pages as u64 * PAGE as u64 {
            return if r.as_slot == u16::MAX { Some(our_cr3()) } else { aspace_root_locked(r.as_slot) };
        }
    }
    None
}

/// ADR-894 片 b：对**任意用户映射**（非惰性表登记，如 rt 14 号的 VMO 段映射）
/// 做 W↔R 的直接 PTE 修改，走调用方当前 AS 的树。ld.so 的 RELRO mprotect 落在
/// 内核装载器铺的段上，不在惰性表里——66 号的这条兜底让它能成功。
/// 返回改了的页数；首页就不存在/非用户 ⇒ 0（调用方报 -8）。
/// 只改 present+user 的叶子；遇到缺页即停（已改的计数返回）。
pub fn mprotect_range(va: u64, len: u64, writable: bool) -> usize {
    if !is_ready() || va == 0 || len == 0 {
        return 0;
    }
    let _g = vmm();
    let cur_as = current_as_slot().unwrap_or(u16::MAX);
    let root = if cur_as == u16::MAX {
        our_cr3()
    } else {
        match aspace_root_locked(cur_as) {
            Some(r) => r,
            None => return 0,
        }
    };
    if root == 0 {
        return 0;
    }
    let mask = if cur_as == u16::MAX { None } else { Some(AS_ON[usize::from(cur_as)].load(Ordering::Acquire)) };
    let start = va & !(PAGE as u64 - 1);
    let end = match (va + len).checked_add(PAGE as u64 - 1) {
        Some(e) => e & !(PAGE as u64 - 1),
        None => return 0,
    };
    let mut n = 0usize;
    let mut a = start;
    while a < end {
        // SAFETY: root 是当前 AS 的 PML4；a 页对齐；持 VMM；不建表。
        let Some(mut leaf) = (unsafe { walk_leaf_in(root, None, a, false, false, true) }) else {
            break;
        };
        let v = leaf.get();
        if v & P_PRESENT == 0 || v & P_USER == 0 {
            break;
        }
        leaf.set(if writable { (v | P_WRITE) & !P_COW } else { (v & !P_WRITE) | P_COW });
        tlb_invalidate(a);
        match mask {
            Some(m) => shootdown_masked(a, m),
            None => shootdown_others(a),
        }
        n += 1;
        a += PAGE as u64;
    }
    n
}

/// 读一个惰性区间某页的**当前可写位**（判据要证 mprotect 真的改了 PTE）。
/// 返回 `None` = 这段不是惰性区间，或那一页还没填充（不存在 ⇒ 没有权限可言）。
pub fn lazy_leaf_writable(va: u64) -> Option<bool> {
    if !is_ready() {
        return None;
    }
    let _g = vmm();
    let root = lazy_root_of(va)?;
    if root == 0 {
        return None;
    }
    // SAFETY: root 是区间所属 PML4；va 页对齐；持 VMM；不建表
    let leaf = unsafe { walk_leaf_in(root, None, va & !(PAGE as u64 - 1), false, false, true) }?;
    let v = leaf.get();
    if v & P_PRESENT == 0 {
        return None;
    }
    Some(v & P_WRITE != 0)
}

/// ADR-894：读一个惰性区间某页的**当前可执行位**（判据要证 RX 映射的 X 位真的置上；
/// 写位 false 只证"不可写"，不证"可执行"——M2 变异去 X 位要能红）。同 lazy_leaf_writable 形状。
pub fn lazy_leaf_executable(va: u64) -> Option<bool> {
    if !is_ready() {
        return None;
    }
    let _g = vmm();
    let root = lazy_root_of(va)?;
    if root == 0 {
        return None;
    }
    // SAFETY: root 是区间所属 PML4；va 页对齐；持 VMM；不建表（lazy_leaf_writable 同律）。
    let leaf = unsafe { walk_leaf_in(root, None, va & !(PAGE as u64 - 1), false, false, true) }?;
    let v = leaf.get();
    if v & P_PRESENT == 0 {
        return None;
    }
    Some(v & P_NX == 0)
}

/// ADR-894：读一个惰性区间某页的帧**是否已封存**（判据要证 X 帧真的过了 frame_seal，
/// M4 变异去封存要能红）。帧号按 VA 查表（VMM 内快照），放锁后再问 frame_sealed
/// （它自取 PMM(30)，不在 VMM(20) 内嵌套）。返回 None = 不是惰性区间/未填充。
pub fn lazy_frame_sealed(va: u64) -> Option<bool> {
    if !is_ready() {
        return None;
    }
    let frame = {
        let _g = vmm();
        let cur_as = current_as_slot().unwrap_or(u16::MAX);
        let mut found = None;
        for r in lazy_items().items.iter() {
            if r.used && r.as_slot == cur_as && va >= r.base && va < r.base + r.pages as u64 * PAGE as u64 {
                let idx = ((va - r.base) / PAGE as u64) as usize;
                if r.filled & (1 << idx) != 0 {
                    found = Some(r.frames[idx]);
                }
                break;
            }
        }
        found
    }?;
    Some(frame_sealed(frame / PAGE as u64))
}

/// #PF 修复入口（ADR-067 决策 3/4）。命中已登记区间才动手：
/// 查表（VMM 内）→ 放锁 → phys_alloc（PMM）→ 清零（HHDM，ADR-064 同律）→ map（VMM）→
/// 回表置位（VMM，并核验槽位身份未变——变了就自我清理走原 Kill 路径）。
/// 依次获取不算嵌套（lock-order.md）；**本路径绝不碰 RUNQ**（§136 教训）。
/// 返回 true = 页此刻已映射，重执行将成功；false = 不修，走既有 Kill/Fatal 判据。
pub fn demand_zero_try(cr2: u64) -> bool {
    if !is_ready() {
        return false;
    }
    let va = cr2 & !(PAGE as u64 - 1);
    // **必须按故障 AS 过滤**（ADR-193）：`cr2` 是故障 VA，`cr3` 是故障 AS 的根。
    //
    // 原来只按 VA 匹配 ⇒ 两个进程各自 `mmap` 到相同 VA 时会命中对方的区间，
    // 于是 A 的 #PF 修好了 B 的页（越界映射）。
    let fault_as = as_slot_of_cr3(our_cr3()).unwrap_or(u16::MAX);
    let hit = {
        let _g = vmm();
        let mut found = None;
        for (i, r) in lazy_items().items.iter().enumerate() {
            if !r.used || cr2 < r.base || cr2 >= r.base + r.pages as u64 * PAGE as u64 {
                continue;
            }
            // 归属不符 ⇒ 不是我们的区间，继续找（**不是**直接返回 false：
            // 同一个 VA 在不同 AS 里可能各有一条区间）。
            if r.as_slot != fault_as {
                continue;
            }
            let idx = (va - r.base) as usize / PAGE;
            found = Some((i, idx, r.filled & (1 << idx) != 0, r.owner));
            break;
        }
        found
    };
    let Some((slot, idx, already, owner)) = hit else { return false };
    if already {
        return true;
    }
    let Ok(frames) = phys_alloc(0, owner) else {
        return false; // 分配失败不吞错、不降级：false ⇒ 走原 Kill 路径
    };
    let p = frames.base().0;
    // 分配即清零：自由帧毒化是 0xA5，不清零就是把陈旧物理内存交出去（ADR-064 决策 2 同理）
    // SAFETY: p 来自 phys_alloc，HHDM 覆盖全部 max_phys；页对齐；帧此刻归本路径独占
    unsafe { core::ptr::write_bytes((p + s().hhdm) as *mut u8, 0, PAGE) };
    // 竞争变体（ADR-067 验收⑥的确定性构造）：把"已查未填 → 分配 → 装页"的窗口拉宽，
    // 让四路竞争者重叠；默认构建不睡，重叠与否由 TCG 现实时序决定。
    // 用定圈 pause 而不是 `tsc::spin`：后者会给环内 memory->time 加引用站点（棘轮只许降）。
    #[cfg(feature = "race-demand-zero")]
    for _ in 0..2_000_000 {
        // 修复⑮（2026-12-18，run-021）：20_000 圈 pause 在负载 CI 上约 1 ms，
        // 后到的 vCPU 仍可能错过窗口（实测 输家还帧=0）。抬到 2_000_000 圈给
        // 宿主机调度留出数十毫秒重叠窗；只在这个测试变体里生效。
        core::hint::spin_loop();
    }
    let m = match map(VirtAddr(va), frames, PageFlags::USER_RW) {
        Ok(m) => m,
        // 输家：别人刚填了同一页。frames 已随 map 的 Err 路径 Drop 归还（毒化+台账），
        // 页此刻已映射 ⇒ 返回 true 让赢家填的那页被重执行读到（结构自带还帧，决策 5）。
        Err(MmError::AlreadyMapped) => {
            DEMAND_ZERO_LOST.fetch_add(1, Ordering::Relaxed);
            return true;
        }
        Err(_) => return false,
    };
    core::mem::forget(m); // 归还唯一入口是 lazy_release（表里记帧号），这里不留柄
    let _g = vmm();
    let r = &mut lazy_items().items[slot];
    if !r.used || r.base != va - idx as u64 * PAGE as u64 {
        // 槽位在锁间隙被回收/复用（W2 单 AS 里构造不出来，防御性走自我清理）
        unmap_locked(VirtAddr(va), 1);
        if let Err(e) = phys_free(PhysAddr(p), 0, owner) {
            free_violation(e, PhysAddr(p), owner);
        }
        return false;
    }
    r.filled |= 1 << idx;
    r.frames[idx] = p;
    DEMAND_ZERO_COUNT.fetch_add(1, Ordering::Relaxed);
    true
}
/// 按 VA 找一个惰性区间并返回它的 (slot, base, pages)。
///
/// **为什么必须有它**：`LazyHandle` 是 RAII，drop 即释放；而 `munmap(va)` 拿到的是
/// 一个裸 VA，手里没有柄。没有这个查询就只能让 syscall 侧自己存一张 slot 表，
/// 那是把「区间归属」这件事写两遍（本仓反复踩过的形状）。
///
/// 返回 `None` = 这段 VA 不是惰性区间（可能是普通映射、或者根本没映射）。
/// 调用方**不要**把 `None` 读成「可以随便释放」。
pub fn lazy_find(va: u64) -> Option<(u16, u64, usize)> {
    if !is_ready() {
        return None;
    }
    let _g = vmm();
    // **按当前 AS 过滤**（ADR-193）：否则同名 VA 会命中别人的区间。
    // **ADR-728：AS 来源与 `lazy_new` 对齐**。`lazy_new` 记的是调用方任务登记的 AS
    // （`current_as_slot()`，ADR-193 的实测教训：内核上下文里 `our_cr3()` 是内核表），
    // 而这里原来取 `as_slot_of_cr3(our_cr3())` ⇒ 内核上下文里两者不同 ⇒ munmap 路径的
    // `lazy_free_at` 找不到自己那条 ⇒ 释放了 VA 却没摘表项（残留 16 页区间，实测）。
    // 两侧同源之后，查得到才算数；`lazy_find_as` 留给判据显式带号。
    let cur_as = current_as_slot().unwrap_or(u16::MAX);
    for (i, r) in lazy_items().items.iter().enumerate() {
        if r.used && r.as_slot == cur_as && va >= r.base && va < r.base + r.pages as u64 * PAGE as u64 {
            return Some((i as u16, r.base, r.pages as usize));
        }
    }
    None
}

/// 按 VA 释放一个惰性区间。返回是否找到了并释放。
///
/// 与 `LazyHandle::drop` 走**同一个** `lazy_release`：不复制清理逻辑。
/// 复制的话，将来 `lazy_release` 改了归还顺序，这里就会变成一个不会红的漏。
pub fn lazy_free_at(va: u64) -> bool {
    let Some((slot, _, _)) = lazy_find(va) else {
        return false;
    };
    // ADR-894：命中文件组（group != NO_GROUP）时按组整收——组长与成员同组号，
    // 逐条快照判定、锁外释放（lazy_release_task 同形）。匿名区间走原单条路径，
    // 65 号返回集合不变（ADR-106 §3）。
    let leader = {
        let _g = vmm();
        let r = &lazy_items().items[slot as usize];
        if r.group == NO_GROUP { None } else { Some(r.group) }
    };
    match leader {
        None => lazy_release(slot),
        Some(l) => {
            let cur_as = current_as_slot().unwrap_or(u16::MAX);
            for i in 0..MAX_LAZY_REGIONS {
                let hit = {
                    let _g = vmm();
                    let r = &lazy_items().items[i];
                    r.used && r.group == l && r.as_slot == cur_as
                };
                if hit {
                    lazy_release(i as u16);
                }
            }
        }
    }
    true
}

/// 归还一个区间（决策 2）。编排：VMM 内快照并清槽 → 放锁 → 逐页 unmap（内含
/// shootdown）+ phys_free（解映射在归还之前，ADR-023）→ release_va 放手整段保留。
/// **不得持有任何锁调用**（handle drop 发生在 release_owned 放掉 RUNQ 之后，§136/ADR-027）。
/// **ADR-730**：释放某个任务名下的全部惰性区间（退出路径用）。返回释放条数。
pub(crate) fn lazy_release_task(tag: u32) -> usize {
    let mut n = 0usize;
    for i in 0..MAX_LAZY_REGIONS {
        let hit = {
            let _g = vmm();
            let r = &lazy_items().items[i];
            r.used && r.task == tag
        };
        if hit {
            lazy_release(i as u16);
            n += 1;
        }
    }
    n
}

fn lazy_release(slot: u16) {
    let snap = {
        let _g = vmm();
        let r = &mut lazy_items().items[usize::from(slot)];
        if !r.used {
            return;
        }
        let s = *r;
        *r = LAZY_EMPTY;
        s
    };
    // ADR-894 片 b：带 AS 的区间走 AS-aware 清理（AspaceMapping::Drop 同律：
    // 读叶子实际帧→清叶子→shootdown_masked→锁外 frame_put）；
    // MAX（boot/内核）区间走原 unmap+phys_free 路径，一字不改。
    if snap.as_slot != u16::MAX {
        let mut actual = [0u64; MAX_LAZY_PAGES];
        let mut n = 0usize;
        {
            let _g = vmm();
            let live = aspace_root_locked(snap.as_slot);
            if let Some(root) = live {
                let mask = AS_ON[usize::from(snap.as_slot)].load(Ordering::Acquire);
                for i in 0..snap.pages as usize {
                    if snap.filled & (1 << i) == 0 {
                        continue;
                    }
                    let a = snap.base + i as u64 * PAGE as u64;
                    // SAFETY: root 刚核对过，叶子是本区间铺的，持 VMM。
                    if let Some(mut leaf) = unsafe { walk_leaf_in(root, None, a, false, false, false) } {
                        let v = leaf.get();
                        if v & P_PRESENT != 0 {
                            actual[n] = (v & ADDR_MASK) / PAGE as u64;
                            n += 1;
                        }
                        leaf.set(0);
                        tlb_invalidate(a);
                        shootdown_masked(a, mask);
                    }
                }
                release_va_locked(snap.base);
                if let Some(e) = aspaces().items.get_mut(usize::from(snap.as_slot)) {
                    if e.used {
                        e.mapped = e.mapped.saturating_sub(n as u32);
                    }
                }
            }
        }
        for f in actual.iter().take(n) {
            if let Err(err) = frame_put(*f) {
                free_violation(err, PhysAddr(*f * PAGE as u64), snap.owner);
            }
        }
        return;
    }
    for i in 0..snap.pages as usize {
        if snap.filled & (1 << i) == 0 {
            continue;
        }
        unmap(VirtAddr(snap.base + i as u64 * PAGE as u64), 1);
        if let Err(e) = phys_free(PhysAddr(snap.frames[i]), 0, snap.owner) {
            free_violation(e, PhysAddr(snap.frames[i]), snap.owner);
        }
    }
    if !release_va(snap.base) {
        crate::log_warn!("lazy: 区间 {:#x} 的 VA 保留没放手（还有映射？）", snap.base);
    }
}

/// demand_zero_try 的锁内变体：仅在**已经**持 VMM 的防御清理分支里用
/// （直接调 unmap 会重入 VMM ⇒ L4）。
fn unmap_locked(va: VirtAddr, pages: usize) {
    unmap_pages(va, pages);
}

// ---------------------------------------------------------------- COW（ADR-177 切片 2）

/// COW 复制成功的次数（判据要能分辨「复制了」与「根本没走到」）。
static COW_COPIED: AtomicUsize = AtomicUsize::new(0);
/// COW 因为**引用计数已经只剩自己**而原地恢复可写的次数。
/// 与 `COW_COPIED` 分开数：两者都让写入成功，但前者分配了新帧、后者没分配。
/// 合成一个数会让「复制真的发生了」这件事没有证据（同 ADR-030 决定 2 的分号理由）。
static COW_EXCLUSIVE: AtomicUsize = AtomicUsize::new(0);
/// COW 失败的次数（分配失败、页表写失败）。失败**不吞**：调用方据此走 Kill 路径。
static COW_FAILED: AtomicUsize = AtomicUsize::new(0);

pub fn cow_copied() -> usize {
    COW_COPIED.load(Ordering::Relaxed)
}
pub fn cow_exclusive() -> usize {
    COW_EXCLUSIVE.load(Ordering::Relaxed)
}
pub fn cow_failed() -> usize {
    COW_FAILED.load(Ordering::Relaxed)
}

/// 把一个可写页登记成 **COW 页**：清 P_WRITE、置 P_COW。
///
/// 调用点只有共享路径（`map_shared` 已经 `frame_get` 过 ⇒ 引用计数 ≥ 2）。
/// 返回是否真的改了页表项。
///
/// **为什么要在映射时就降权**：如果先给可写、等第一次写再降权，那「两个 AS 共享
/// 同一帧但都可写」的窗口里任何一方写都会改到对方的页 —— 这正是 COW 要防的事，
/// 而窗口期恰好是它没防住的时候。
pub fn mark_cow(va: VirtAddr) -> bool {
    if !is_ready() {
        return false;
    }
    let _g = vmm();
    let root = our_cr3();
    if root == 0 {
        return false;
    }
    // SAFETY: root 是本 CPU 当前 PML4；va 页对齐；持 VMM；不建表（create=false）
    let Some(mut leaf) = (unsafe { walk_leaf_in(root, None, va.0, false, false, true) }) else {
        return false;
    };
    let v = leaf.get();
    if v & P_PRESENT == 0 {
        return false;
    }
    leaf.set((v & !P_WRITE) | P_COW);
    tlb_invalidate(va.0);
    true
}

/// 缺页处理里的 COW 分支。**返回 true 表示「这一页已经处理好，重执行即可」**。
///
/// 调用前提（由 `trap.rs` 保证，缺一不可）：
/// 1. 来自 ring3；
/// 2. 是**写**故障（`error_code & 0x2 != 0`）—— 读故障不可能是 COW；
/// 3. 页**存在**（`error_code & 0x1 != 0`）—— 不存在是 demand-zero 的地盘；
/// 4. 不是取指故障（`error_code & 0x10 == 0`）。
///
/// 与 `demand_zero_try` 是**并列**关系不是包含关系：那一条要求「页不存在」，
/// 这一条要求「页存在但不可写」，两个条件互斥。合在一起会分不清「该补页」与
/// 「该复制」，而那两件事的失败后果完全不同（前者是内存不够，后者是共享被破坏）。
pub fn cow_try(cr2: u64) -> bool {
    if !is_ready() {
        return false;
    }
    let va = cr2 & !(PAGE as u64 - 1);
    let root = our_cr3();
    if root == 0 {
        return false;
    }
    // 第一段：只读地确认「这确实是一页 COW 页」，并取出它当前指向的帧。
    // 锁内只做这件事，分配与铺页都在后面 —— 与 demand_zero_try 同一编排。
    let frame = {
        let _g = vmm();
        // SAFETY: root 是当前 PML4；va 页对齐；持 VMM；create=false（COW 不建表）
        let Some(leaf) = (unsafe { walk_leaf_in(root, None, va, false, false, true) }) else {
            return false;
        };
        let v = leaf.get();
        if v & P_PRESENT == 0 {
            return false; // 不存在 ⇒ 不是 COW 的活（demand-zero 或该杀）
        }
        if v & P_COW == 0 {
            return false; // 不是 COW 页 ⇒ 真·只读页被写，交给 Kill 路径
        }
        if v & P_WRITE != 0 {
            // COW 位还在但已经可写：说明别处刚恢复过，直接放行（重执行会成功）
            return true;
        }
        (v & ADDR_MASK) / PAGE as u64
    };

    // 第二段：查引用计数。**只剩自己 ⇒ 不需要复制**，原地恢复可写即可。
    // 这条路径省一次分配，而且它是「共享真的发生过、现在不共享了」的直接证据。
    let exclusive = {
        let _g = pmm();
        frame_refcnt_shared(frame) == 1
    };
    if exclusive {
        let _g = vmm();
        // SAFETY: 重新取叶子（第一段的指针已随锁释放失效）
        if let Some(mut leaf) = unsafe { walk_leaf_in(root, None, va, false, false, true) } {
            let v = leaf.get();
            if v & P_PRESENT != 0 && v & P_COW != 0 && (v & ADDR_MASK) / PAGE as u64 == frame {
                leaf.set((v | P_WRITE) & !P_COW);
                tlb_invalidate(va);
                COW_EXCLUSIVE.fetch_add(1, Ordering::Relaxed);
            }
        }
        // 页表项在锁间隙被别人改了（并发 COW）⇒ 当作已处理，重执行即可
        return true;
    }

    // 第三段：真复制。分配 → 拷内容 → 换叶子 → 放旧引用。
    let Ok(new_frames) = phys_alloc(0, crate::vmo::MOD_VMO) else {
        COW_FAILED.fetch_add(1, Ordering::Relaxed);
        return false; // 分配失败不吞：false ⇒ 走 Kill 路径
    };
    let np = new_frames.base().0;
    let old_pa = frame * PAGE as u64;
    // SAFETY: np 来自 phys_alloc 独占；old_pa 是当前映射着的帧；两者都在 HHDM 覆盖内；
    // 页对齐；拷贝 PAGE 字节不越界。
    unsafe {
        let hhdm = s().hhdm;
        core::ptr::copy_nonoverlapping((old_pa + hhdm) as *const u8, (np + hhdm) as *mut u8, PAGE);
    }
    // 新帧要由「映射」持有：map 会替我们 frame_get 一次，而 phys_alloc 已经给了 1 个引用，
    // 所以先把 phys_alloc 那份 forget 掉，让 map 的引用成为唯一一份。
    core::mem::forget(new_frames);
    let m = match map(VirtAddr(va), owned_frame(np), PageFlags::USER_RW) {
        Ok(m) => m,
        Err(_) => {
            COW_FAILED.fetch_add(1, Ordering::Relaxed);
            if let Err(e) = phys_free(PhysAddr(np), 0, crate::vmo::MOD_VMO) {
                free_violation(e, PhysAddr(np), crate::vmo::MOD_VMO);
            }
            return false;
        }
    };
    core::mem::forget(m); // 与 demand_zero_try 同一手法：归还入口是 unmap 路径
    // 放掉旧帧那一份引用（原来这个 AS 持有它）。计数降到 0 时由 frame_put 自己回收。
    if let Err(e) = frame_put(frame) {
        free_violation(e, PhysAddr(old_pa), crate::vmo::MOD_VMO);
    }
    COW_COPIED.fetch_add(1, Ordering::Relaxed);
    true
}

/// 读帧的引用计数（**公开的只读视图**）。与 `fi_refcnt` 分开：后者要求调用方
/// 已持 PMM 且帧号在界内，是内部助手；这个是给 COW 第二段用的安全入口。
fn frame_refcnt_shared(f: u64) -> u32 {
    let st = s();
    if f >= st.frame_info_frames as u64 {
        return 0;
    }
    let arr = st.frame_info.load(Ordering::Relaxed) as *const FrameInfo;
    // SAFETY: arr 覆盖 frame_info_frames 个条目，f 已在界内；只读原子量。
    unsafe { (*arr.add(f as usize)).refcnt.load(Ordering::Relaxed) }
}

/// 从一个裸帧号造一个 `OwnedFrames`（仅供 COW 的「已 forget 旧引用」路径）。
///
/// **为什么需要它**：`map` 收 `OwnedFrames`，而 COW 手里的新帧是从 `phys_alloc`
/// 来的、已经 forget 过（所有权转给了这里）。没有这个构造器就只能再 alloc 一次，
/// 那是多分配一页。
///
/// SAFETY 由调用方保证：`frame` 是一页、当前无人持有 `OwnedFrames`、owner 是 MOD_VMO。
/// 测试与诊断用：把一个**指定 AS 根**的某一页降权成 COW 页。
///
/// 与 `mark_cow` 的差别只在根的来源：那个用 `our_cr3()`（当前 CPU），这个收一个显式根。
/// **为什么必须有它**：`mark_cow` 只能降权「当前正在用的那张表」，而 COW 的判据要
/// 同时降权两个 AS —— 另一个 AS 不是当前 CR3，`mark_cow` 碰不到它。
pub fn mark_cow_in(root: u64, va: u64) -> bool {
    if !is_ready() || root == 0 {
        return false;
    }
    let _g = vmm();
    // SAFETY: root 由调用方给出（须是有效 PML4）；va 页对齐；持 VMM；不建表
    let Some(mut leaf) = (unsafe { walk_leaf_in(root, None, va, false, false, true) }) else {
        return false;
    };
    let v = leaf.get();
    if v & P_PRESENT == 0 {
        return false;
    }
    leaf.set((v & !P_WRITE) | P_COW);
    tlb_invalidate(va);
    true
}

/// 读一个**指定 AS 根**在某个 VA 上映射的帧号（没映射 ⇒ None）。
/// 判据用它证「复制之后 A 侧换了一个帧」。
pub fn aspace_leaf_frame(root: u64, va: u64) -> Option<u64> {
    if !is_ready() || root == 0 {
        return None;
    }
    let _g = vmm();
    // SAFETY: root 由调用方给出；va 页对齐；持 VMM；不建表
    let leaf = unsafe { walk_leaf_in(root, None, va, false, false, true) }?;
    let v = leaf.get();
    if v & P_PRESENT == 0 {
        return None;
    }
    Some((v & ADDR_MASK) / PAGE as u64)
}

/// 取一个 `AspaceHandle` 的根（判据要拿它调 `*_in` 系列）。
pub fn aspace_root_of(h: &AspaceHandle) -> Option<u64> {
    aspace_root(h.slot())
}

/// `cow_try` 的**显式根**版本：处理某个 AS 根下的 COW 写故障。
///
/// `cow_try` 用 `our_cr3()`（本 CPU 当前表），而判据要处理**另一个 AS** 的页。
/// 两者共享同一套三段落逻辑，所以这里只做「换根」，不复制实现。
pub fn cow_try_for_root(root: u64, va_hint: u64) -> bool {
    if !is_ready() || root == 0 {
        return false;
    }
    let va = va_hint & !(PAGE as u64 - 1);
    let frame = {
        let _g = vmm();
        // SAFETY: root 由调用方给出；va 页对齐；持 VMM；不建表
        let Some(leaf) = (unsafe { walk_leaf_in(root, None, va, false, false, true) }) else {
            return false;
        };
        let v = leaf.get();
        if v & P_PRESENT == 0 || v & P_COW == 0 {
            return false;
        }
        if v & P_WRITE != 0 {
            return true;
        }
        (v & ADDR_MASK) / PAGE as u64
    };
    let exclusive = {
        let _g = pmm();
        frame_refcnt_shared(frame) == 1
    };
    if exclusive {
        let _g = vmm();
        // SAFETY: 重新取叶子；持 VMM
        if let Some(mut leaf) = unsafe { walk_leaf_in(root, None, va, false, false, true) } {
            let v = leaf.get();
            if v & P_PRESENT != 0 && v & P_COW != 0 && (v & ADDR_MASK) / PAGE as u64 == frame {
                leaf.set((v | P_WRITE) & !P_COW);
                tlb_invalidate(va);
                COW_EXCLUSIVE.fetch_add(1, Ordering::Relaxed);
            }
        }
        return true;
    }
    let Ok(new_frames) = phys_alloc(0, crate::vmo::MOD_VMO) else {
        COW_FAILED.fetch_add(1, Ordering::Relaxed);
        return false;
    };
    let np = new_frames.base().0;
    let old_pa = frame * PAGE as u64;
    // SAFETY: np 独占；old_pa 是当前映射着的帧；都在 HHDM 内；页对齐
    unsafe {
        let hhdm = s().hhdm;
        core::ptr::copy_nonoverlapping((old_pa + hhdm) as *const u8, (np + hhdm) as *mut u8, PAGE);
    }
    core::mem::forget(new_frames);
    // 直接换叶子（不走 map：map 用 our_cr3，这里要换的是 root 那张表）
    {
        let _g = vmm();
        // SAFETY: root 有效；va 页对齐；持 VMM
        let Some(mut leaf) = (unsafe { walk_leaf_in(root, None, va, false, false, true) }) else {
            COW_FAILED.fetch_add(1, Ordering::Relaxed);
            let _ = phys_free(PhysAddr(np), 0, crate::vmo::MOD_VMO);
            return false;
        };
        let v = leaf.get();
        leaf.set(((v & !ADDR_MASK) | (np | P_WRITE)) & !P_COW);
        tlb_invalidate(va);
    }
    if let Err(e) = frame_put(frame) {
        free_violation(e, PhysAddr(old_pa), crate::vmo::MOD_VMO);
    }
    COW_COPIED.fetch_add(1, Ordering::Relaxed);
    true
}
fn owned_frame(frame: u64) -> OwnedFrames {
    OwnedFrames { base: PhysAddr(frame * PAGE as u64), order: 0, owner: crate::vmo::MOD_VMO }
}

// ------------------------------------------------------------------ 锁
// 两把**只当令牌用**的锁（载荷是空元组）：保证"同一时刻只有一个上下文在改结构"，
// 状态本体仍住在 `State` 里（`s()` 这套访问已遍布本模块，塞进锁里改动量远大于收益）。
// 顺序依据 `docs/architecture/lock-order.md`：VMM(20) 之内可以叫 PMM(30)，反过来绝不许可。
// **先取后放再取下一个**是合法的（依次获取不算嵌套），前提是 `IrqGuard::drop` 会还原等级栈。
/// 负样本（ADR-081）：把 VMM 标回"中断里也取" ⇒ 等它时不开窗 ⇒ §204 死锁应回来。
#[cfg(feature = "fault-vmm-no-open")]
static VMM_LOCK: IrqSpinLock<()> = IrqSpinLock::new_isr_taken(sync::RANK_VMM, ());
#[cfg(not(feature = "fault-vmm-no-open"))]
static VMM_LOCK: IrqSpinLock<()> = IrqSpinLock::new(sync::RANK_VMM, ());
/// 每 CPU order-0 缓存深度（ADR-864）：32 页 × 8 CPU 上限 1 MiB。
/// 这是缓存上限而不是可用内存容量；满时释放帧留在全局空闲池。
const PCP_CAP: usize = 32;
/// 帧元信息缓存位与逐 CPU 缓存的集中操作（ADR-864）。
static PMM_LOCK: IrqSpinLock<()> = IrqSpinLock::new(sync::RANK_PMM, ());

#[inline]
fn vmm() -> IrqGuard<'static, ()> {
    VMM_LOCK.lock()
}

#[inline]
fn pmm() -> IrqGuard<'static, ()> {
    PMM_LOCK.lock()
}

/// 当前 CPU 的缓存槽；`self_slot` 在 `0..MAX_CPUS` 内，越界兜底回 BSP 槽防索引越界。
fn pcp_cpu() -> usize {
    let cpu = crate::arch::x86_64::cpu::self_slot();
    if cpu < MEM_CPU_SLOTS { cpu } else { 0 }
}

/// 从当前 CPU 缓存弹一帧（调用方已持 PMM 锁）。帧仍是 `refcnt=0 + FI_CACHED`，
/// 调用方负责转成 `FI_USED`、减 free_frames 并记台账（与全局扫描成功路径同口径）。
fn pcp_take_locked() -> Option<u64> {
    if !frame_info_active() {
        return None;
    }
    let cpu = pcp_cpu();
    let frame = s().pcp[cpu].pop();
    frame
}

/// 把刚归还（refcnt=0、已毒化、已记 free_frames）的 order-0 帧压入当前 CPU 缓存。
/// 满或重复时不动缓存，帧留在全局空闲池（不加 `FI_CACHED`）。调用方已持 PMM 锁。
fn pcp_put_locked(frame: u64) {
    if !frame_info_active() {
        return;
    }
    let cpu = pcp_cpu();
    let pushed = {
        let st = s();
        st.pcp[cpu].push(frame).is_ok()
    };
    if pushed {
        fi_set_cached(frame, true);
    }
}

/// 清空所有 CPU 缓存，只清 `FI_CACHED`（帧仍是 refcnt=0，free_frames 不变），
/// 把帧还给全局扫描可见的空闲池；返回清出的帧数。调用方已持 PMM 锁。
fn pcp_flush_all_locked() -> usize {
    let mut n = 0usize;
    for cpu in 0..MEM_CPU_SLOTS {
        loop {
            let popped = s().pcp[cpu].pop();
            match popped {
                Some(f) => {
                    fi_set_cached(f, false);
                    n += 1;
                }
                None => break,
            }
        }
    }
    n
}

// ------------------------------------------------------------------ 物理分配

/// **ADR-451**：`MAX_PHYS_COVER_MIN` 的读数（判据 K3）。
pub const fn max_phys_cover_min() -> u64 { MAX_PHYS_COVER_MIN }
/// **ADR-451**：位图越界安全探针（判据 K2）。
///
/// 用一个远超 BITMAP_WORDS 覆盖范围的帧号去读与写：
/// `bit_get` 必须返 `true`（保守当成已用），`bit_set` 必须不崩。
pub fn bit_probe_out_of_range() -> bool {
    let huge = (BITMAP_WORDS as u64) * 64 + 1024;
    let got = bit_get(huge);
    bit_set(huge, true);
    bit_set(huge, false);
    // 越界必须当成已用（宁可不用，不越界写）
    got
}
fn bit_get(frame: u64) -> bool {
    let st = s();
    let w = (frame / 64) as usize;
    if w >= BITMAP_WORDS {
        return true;
    }
    st.bitmap[w].load(Ordering::Relaxed) >> (frame % 64) & 1 == 1
}

fn bit_set(frame: u64, used: bool) {
    let st = s();
    let w = (frame / 64) as usize;
    if w >= BITMAP_WORDS {
        return;
    }
    if used {
        st.bitmap[w].fetch_or(1 << (frame % 64), Ordering::Relaxed);
    } else {
        st.bitmap[w].fetch_and(!(1 << (frame % 64)), Ordering::Relaxed);
    }
}

/// 接管之后再解析内存映射：全标已用 -> 只放开 Usable ->
/// 再把**已被我们的页表占用的物理页**从空闲里收回（早期池 + PML4 都在 .bss，
/// 属于内核镜像区间，而内核镜像被 memmap 标成 ExecutableAndModules，天然不放开）。
pub fn init_allocator() -> Result<(), MmError> {
    let _g = pmm();
    let st = s();
    for w in &st.bitmap {
        w.store(u64::MAX, Ordering::Relaxed);
    }
    let mut free = 0usize;
    let count = st.region_count;
    let max_phys = st.max_phys;
    // 只放开 Usable。bootloader 信息区由 reclaim_bootloader_regions() 显式回收，
    // 因为里面可能住着 AP 的停车点（实测：过早回收 = 三重故障 = QEMU rc=0）。
    for r in &regs()[..count] {
        if r.usable {
            let first = r.base / PAGE as u64;
            let count = r.length.div_ceil(PAGE as u64);
            for f in first..first + count {
                if f < (max_phys / PAGE as u64) {
                    bit_set(f, false);
                }
            }
        }
    }
    // 低 4 KiB 不用（协议允许 rev>=3 把它标成 usable，但踩它没有好处）
    bit_set(0, true);
    let limit = max_phys / PAGE as u64;
    for f in 0..limit {
        if !bit_get(f) {
            free += 1;
        }
    }
    let st = s();
    st.total_frames.store(limit as usize, Ordering::Relaxed);
    st.free_frames.store(free, Ordering::Relaxed);
    // P1a（ADR-063）：两阶段引导的第二步——分出 FrameInfo 元数组并把位图状态平移进去。
    // 位图仍是分配的唯一真相（影子模式），元数组只供对账；P1b 才接管。
    // 引导失败往上传 MmError，由 integration（main）记日志/停机——mm 不新增 diagnostics 引用
    // （环内 memory->diagnostics 受 ADR-044 棘轮约束，只许减不许增）。
    bootstrap_frame_info(limit)
}

/// 引导 FrameInfo 影子数组（ADR-063 决策 2）。**调用方已持 PMM 锁**（init_allocator）。
/// 阶段 A：用现位图分出元数组自身的连续帧（归 MOD_BOOT、永不归还，与页表页同形）；
/// 阶段 B：逐帧把位图状态平移进 FrameInfo（已用⇒refcnt 1，自由⇒0）。
/// 元数组覆盖到它自己的帧是正常的——那些帧在阶段 A 已被位图标 USED，平移后 refcnt=1。
fn bootstrap_frame_info(limit: u64) -> Result<(), MmError> {
    let st = s();
    let bytes = limit as usize * FRAME_INFO_BYTES;
    let pages = bytes.div_ceil(PAGE);
    if pages == 0 {
        return Ok(());
    }
    let order = (usize::BITS - 1 - pages.leading_zeros()) as u8;
    // 阶段 A：分出元数组帧。forget 掉 OwnedFrames——这些帧永久持有，不走 Drop 归还。
    let frames = phys_alloc_locked(order, MOD_BOOT)?;
    let base = frames.base().0;
    core::mem::forget(frames);
    let hhdm = st.hhdm;
    let arr = (hhdm + base) as *mut FrameInfo;
    // 阶段 B：平移位图状态。每个条目都写满（refcnt/flags/owner），不留引导期的脏字节。
    for f in 0..limit {
        let used = bit_get(f);
        // SAFETY: arr 指向刚分出的 2^order 帧（>= limit 个条目），f<limit 在界内；
        // 此刻单核 IF=0（init），无并发；元数组帧归 MOD_BOOT 永不归还，生命周期是整个内核。
        unsafe {
            let e = &mut *arr.add(f as usize);
            e.refcnt = AtomicU32::new(if used { 1 } else { 0 });
            e.flags = if used { FI_USED } else { FI_FREE };
            e.owner = if used { MOD_BOOT } else { ModuleId(0) };
        }
    }
    st.frame_info.store(hhdm + base, Ordering::Release);
    st.frame_info_frames = limit as usize;
    Ok(())
}

/// FrameInfo 数组的规模（帧条目数, 占用字节）。供启动日志与宿主机对账。
pub fn frame_info_size() -> (usize, usize) {
    let st = s();
    (st.frame_info_frames, st.frame_info_frames * FRAME_INFO_BYTES)
}

/// 从**指定物理地址之上**分配 2^order 个连续页（ADR-179 新增）。
///
/// ## 为什么需要它
///
/// `phys_alloc` 从 `1<<order` 页开始向上找，而**低端物理内存里住着 bootloader 的东西**：
/// `init_allocator` 只按 memmap 的 `usable` 放开位图，但 bootloader 区在 memmap 里
/// 恰好是 usable、内容却**不是零**（Limine 的模块、AP 停车点、mp_info 都住那儿）。
/// 那块要到 `reclaim_bootloader_regions()`（`stop_aps` 之后）才真正可用。
///
/// 实测（ADR-179）：`handle::init()` 在 `stage_memory()` 里调 `phys_alloc(6)`，
/// 分到**物理 2 MiB** ⇒ 清零后 `live()` 仍数出 184470 个句柄（容量 4096）
/// ⇒ 表被 bootloader 区的内容覆盖。
///
/// ## 用法
///
/// 启动早期要一块「保证没人碰」的内存时，传 `min_phys = 内核镜像末尾之上`，
/// 越过 bootloader 占用的低端区。
pub fn phys_alloc_above(order: u8, owner: ModuleId, min_phys: u64) -> Result<OwnedFrames, MmError> {
    let _g = pmm();
    if !s().ready.load(Ordering::Relaxed) {
        return Err(MmError::NotInit);
    }
    let n = 1usize << order;
    let limit = s().max_phys / PAGE as u64;
    let active = frame_info_active();
    // 起点：max(2^order 对齐下界, min_phys 向上取整到 2^order 个页)
    let floor_pages = (min_phys / PAGE as u64).max(1u64 << order);
    let start = (floor_pages + n as u64 - 1) / n as u64 * n as u64;
    let mut attempt = 0u8;
    loop {
        let mut f = start;
        while f + n as u64 <= limit {
            let mut ok = true;
            for k in 0..n as u64 {
                if frame_taken_for_scan(f + k, active) {
                    ok = false;
                    break;
                }
            }
            if ok {
                for k in 0..n as u64 {
                    if active {
                        fi_set_used(f + k, true, owner);
                    } else {
                        bit_set(f + k, true);
                    }
                }
                s().free_frames.fetch_sub(n, Ordering::Relaxed);
                ledger_alloc(owner, n);
                return Ok(OwnedFrames { base: PhysAddr(f * PAGE as u64), order, owner });
            }
            f += n as u64;
        }
        // ADR-864：缓存帧对扫描器不可见；找不到连续块时先清缓存再重试一次，避免假 OOM。
        if attempt == 0 && active && pcp_flush_all_locked() > 0 {
            attempt = 1;
            continue;
        }
        break;
    }
    crate::log_fatal!(
        "phys_alloc_above: 找不到 order={} 连续块（min_phys={:#x} limit_pages={} free={}）",
        order, min_phys, limit, s().free_frames.load(Ordering::Relaxed)
    );
    Err(MmError::OutOfMemory)
}

/// 分配 2^order 个连续物理页
pub fn phys_alloc(order: u8, owner: ModuleId) -> Result<OwnedFrames, MmError> {
    let _g = pmm();
    phys_alloc_locked(order, owner)
}

/// 当前 per-CPU order-0 缓存里的总帧数（ADR-864 对账/ktest；取 PMM 锁）。
pub fn pcp_cached() -> usize {
    let _g = pmm();
    let mut n = 0usize;
    for cpu in 0..MEM_CPU_SLOTS {
        n += s().pcp[cpu].len();
    }
    n
}

/// 清空全部 per-CPU 缓存并归还全局空闲池（ADR-864 对账/ktest；free_frames 不变）。
pub fn pcp_flush() -> usize {
    let _g = pmm();
    pcp_flush_all_locked()
}

/// FrameInfo 是否已接管（引导完成后 frame_info 非 0）。P1b：接管后分配/释放走 refcnt，
/// 位图退化为**仅引导期**的临时分配器（分出元数组那一次）。
fn frame_info_active() -> bool {
    s().frame_info.load(Ordering::Relaxed) != 0
}

/// 标记/清除缓存位（ADR-864）。调用方持 PMM 锁；不动 refcnt/owner/flags 其他位。
/// SAFETY: f 在 frame_info_frames 内才访问；越界直接忽略（与 bit_get 越界保守已用互补）。
fn fi_set_cached(f: u64, cached: bool) {
    let st = s();
    if !frame_info_active() || f >= st.frame_info_frames as u64 {
        return;
    }
    let arr = st.frame_info.load(Ordering::Relaxed) as *mut FrameInfo;
    // SAFETY: arr 覆盖 frame_info_frames 个条目，f 在界内；PMM 锁保证互斥。
    unsafe {
        let e = &mut *arr.add(f as usize);
        if cached {
            e.flags |= FI_CACHED;
        } else {
            e.flags &= !FI_CACHED;
        }
    }
}

/// 帧是否在某个 per-CPU 缓存里（refcnt==0 但全局扫描不得再分出去）。
fn fi_cached(f: u64) -> bool {
    if !frame_info_active() {
        return false;
    }
    let st = s();
    if f >= st.frame_info_frames as u64 {
        return false;
    }
    let arr = st.frame_info.load(Ordering::Relaxed) as *const FrameInfo;
    // SAFETY: arr 覆盖 frame_info_frames 个条目，f 在界内；只读 flags（PMM 锁内可变）。
    unsafe { (*arr.add(f as usize)).flags & FI_CACHED != 0 }
}

/// 扫描器眼中的“占用”：已分配或暂存在 per-CPU 缓存里都不可再分（ADR-864）。
fn frame_taken_for_scan(f: u64, active: bool) -> bool {
    if active {
        fi_refcnt(f) >= 1 || fi_cached(f)
    } else {
        bit_get(f)
    }
}

/// 读一个帧的 refcnt（FrameInfo 已接管时才有意义）。SAFETY: 调用方持 PMM 锁、f<frame_info_frames。
fn fi_refcnt(f: u64) -> u32 {
    let st = s();
    let arr = st.frame_info.load(Ordering::Relaxed) as *const FrameInfo;
    // SAFETY: arr 覆盖 frame_info_frames 个条目，f 在界内（调用方保证）；只读原子量。
    unsafe { (*arr.add(f as usize)).refcnt.load(Ordering::Relaxed) }
}

/// 读一个帧的 owner（台账归账用）。SAFETY: 调用方持 PMM 锁、f<frame_info_frames。
fn fi_owner(f: u64) -> ModuleId {
    let st = s();
    let arr = st.frame_info.load(Ordering::Relaxed) as *const FrameInfo;
    // SAFETY: arr 覆盖 frame_info_frames 个条目，f 在界内；只读 owner（PMM 锁下不变）。
    unsafe { (*arr.add(f as usize)).owner }
}

/// 把一个帧标为已用/自由（独占：refcnt 1/0）。SAFETY: 调用方持 PMM 锁、f<frame_info_frames。
fn fi_set_used(f: u64, used: bool, owner: ModuleId) {
    let st = s();
    let arr = st.frame_info.load(Ordering::Relaxed) as *mut FrameInfo;
    // SAFETY: arr 覆盖 frame_info_frames 个条目，f 在界内；PMM 锁保证互斥；元数组帧永不归还。
    unsafe {
        let e = &mut *arr.add(f as usize);
        e.refcnt.store(if used { 1 } else { 0 }, Ordering::Relaxed);
        e.flags = if used { FI_USED } else { FI_FREE };
        e.owner = if used { owner } else { ModuleId(0) };
    }
}

/// refcnt 加一（共享）。SAFETY: 调用方持 PMM 锁、f<frame_info_frames、该帧活着（调用方已持参考）。
fn fi_inc_refcnt(f: u64) {
    let st = s();
    let arr = st.frame_info.load(Ordering::Relaxed) as *mut FrameInfo;
    // SAFETY: 同上；PMM 锁互斥，fetch_add 原子。
    unsafe { (*arr.add(f as usize)).refcnt.fetch_add(1, Ordering::Relaxed); }
}

/// refcnt 减一（不归还）。SAFETY: 调用方持 PMM 锁、f<frame_info_frames、refcnt>=1。
fn fi_dec_refcnt(f: u64) {
    let st = s();
    let arr = st.frame_info.load(Ordering::Relaxed) as *mut FrameInfo;
    // SAFETY: 同上；PMM 锁互斥，fetch_sub 原子。
    unsafe { (*arr.add(f as usize)).refcnt.fetch_sub(1, Ordering::Relaxed); }
}

/// 共享一个已持有的帧（ADR-063 决策 3，P1c）：refcnt++，返回共享凭证。
/// **前置**：调用方必须已持有一个参考（OwnedFrames 或 SharedFrame）——这保证 get 不会与
/// "1→0 归还"竞争（只要还有人能 get，refcnt 就不会到 0）。弱引用 get（不持参考按帧号查表）
/// 本帖不提供，留到页缓存真有查表调用者那天另起草。frame 是帧号（phys_alloc 的 base/PAGE）。
pub fn frame_get(frame: u64) -> SharedFrame {
    let _g = pmm();
    fi_inc_refcnt(frame);
    SharedFrame { frame }
}

/// 归还一个参考（ADR-063 决策 3，P1c）：refcnt--，**减到 0 才归还**（毒化 + 台账 + free_frames）。
/// refcnt 已 0 再 put ⇒ DoubleFree（沿用 free_violation 升 L4 的语义，这里返回 Err 由调用方处置）。
/// 给一帧打上"执行映像"封印（一次生效、不可撤销；帧被归还后由 `fi_set_used` 清掉）。
/// 帧不存在/未用 ⇒ `false`（调用方据此拒绝启动，不吞这个失败）。
pub fn frame_seal(frame: u64) -> bool {
    let _g = pmm();
    let st = s();
    if frame >= st.frame_info_frames as u64 {
        return false;
    }
    let arr = st.frame_info.load(Ordering::Relaxed) as *mut FrameInfo;
    // SAFETY: arr 覆盖 frame_info_frames 个条目，frame 在界内；PMM 锁保证互斥。
    unsafe {
        let e = &mut *arr.add(frame as usize);
        if e.flags & FI_USED == 0 {
            return false;
        }
        e.flags |= FI_SEALED;
        true
    }
}

/// 这一帧是否已封存。VMO 写路径每次落页前问一遍。
pub fn frame_sealed(frame: u64) -> bool {
    let _g = pmm();
    let st = s();
    if frame >= st.frame_info_frames as u64 {
        return false;
    }
    let arr = st.frame_info.load(Ordering::Relaxed) as *const FrameInfo;
    // SAFETY: 同上；只读一个 u8。
    unsafe { (*arr.add(frame as usize)).flags & FI_SEALED != 0 }
}

/// 分配**恰好 `pages` 个连续页**（不向上取整到 2 的幂）。
///
/// ## 为什么需要它
///
/// `phys_alloc(order)` 只收 order，所以 5632 页会被取整到 `2^14 = 16384` 页（64 MiB）。
/// 那在 512 MiB 机器上找不到连续块（实测 `handle::init` OutOfMemory）。
///
/// 本函数按页数线性扫描，**不浪费 3 倍内存**。
///
/// ## 与 `phys_alloc_above` 的关系
///
/// 两者都从 `min_phys` 之上找，区别只是「块大小」：
/// `phys_alloc_above` 要 2 的幂（给 `OwnedFrames` 的 `order` 字段），
/// 本函数要任意页数（只给 HHDM 地址，不用 `OwnedFrames`）。
/// 归还一段**连续**物理页（`phys_alloc_contig` 的逆）。
///
/// **为什么需要它**：`phys_alloc_contig` 返回的 `OwnedFrames` 把 `order` 填 0 表示"非 2 的幂块"，
/// 而 `OwnedFrames::drop` 按 `1 << order` 归还 ⇒ 一段 N 页的连续块**没有任何公开原语能一次还回去**。
/// ADR-352 的表面对象按段（每段 ≤ 64 页）持有连续块，销毁时必须还——这条是补那个缺口，
/// 不是绕过所有权：内部逐页调既有的私有 `phys_free`，台账与 `free_frames` 记账完全同一条路。
///
/// `base_page` 是**页号**（物理基址 / PAGE），与 `SegRef.base_page` 同口径。
pub fn phys_free_pages(base_page: u64, n: usize, owner: ModuleId) {
    let mut k = 0usize;
    while k < n {
        let pa = PhysAddr((base_page + k as u64) * PAGE as u64);
        if let Err(e) = phys_free(pa, 0, owner) {
            // 归还失败是 L4（同页可能被两个所有者持有）——与 OwnedFrames::drop 的处置一致。
            free_violation(e, pa, owner);
        }
        k += 1;
    }
}

pub fn phys_alloc_contig(pages: usize, owner: ModuleId, min_phys: u64) -> Result<OwnedFrames, MmError> {
    if pages == 0 {
        return Err(MmError::InvalidAddress);
    }
    let _g = pmm();
    if !s().ready.load(Ordering::Relaxed) {
        return Err(MmError::NotInit);
    }
    let n = pages as u64;
    let limit = s().max_phys / PAGE as u64;
    let active = frame_info_active();
    // 起点：min_phys 向上取整到页
    let floor_pages = (min_phys / PAGE as u64).max(1);
    let mut attempt = 0u8;
    loop {
        let mut f = floor_pages;
        while f + n <= limit {
            let mut ok = true;
            let mut k = 0u64;
            while k < n {
                if frame_taken_for_scan(f + k, active) {
                    ok = false;
                    break;
                }
                k += 1;
            }
            if ok {
                let mut k = 0u64;
                while k < n {
                    if active {
                        fi_set_used(f + k, true, owner);
                    } else {
                        bit_set(f + k, true);
                    }
                    k += 1;
                }
                s().free_frames.fetch_sub(pages, Ordering::Relaxed);
                ledger_alloc(owner, pages);
                // `OwnedFrames` 的 `order` 字段是 u8，装不下 14 以上的页数；
                // 这里填 0 表示「不是 2 的幂块」——调用方用 `forget` 之后不依赖它。
                return Ok(OwnedFrames { base: PhysAddr(f * PAGE as u64), order: 0, owner });
            }
            f += 1;
        }
        // ADR-864：缓存帧对扫描器不可见；找不到连续块时先清缓存再重试一次，避免假 OOM。
        if attempt == 0 && active && pcp_flush_all_locked() > 0 {
            attempt = 1;
            continue;
        }
        break;
    }
    crate::log_fatal!(
        "phys_alloc_contig: 找不到 {} 连续页（min_phys={:#x} limit={} free={}）",
        pages, min_phys, limit, s().free_frames.load(Ordering::Relaxed)
    );
    Err(MmError::OutOfMemory)
}

/// 分配句柄槽数组占的**连续页**，返回 HHDM 虚地址（ADR-179/180）。
///
/// ## 为什么收 `pages` 而不是 `order`
///
/// 第一版收 `order`，于是 `pages = 5632` 被向上取整到 `2^14 = 16384` 页（**64 MiB**），
/// 而实际只需要 22 MiB。多要的 3 倍内存在 512 MiB 机器上找不到连续块 ⇒
/// `handle::init 引导失败 OutOfMemory`（实测 `handles,fs-open` 档 BOOT-INVALID，
/// 诊断读数 `找不到 order=14 连续块 min_phys=0x17ceab78`）。
///
/// 所以这里按**实际页数**找连续块，不做 2 的幂取整。
///
/// 与 `alloc_fd_table_pages` 同一理由（那个只有 1 页，取整无害，但保持同一条纪律）。
pub fn alloc_handle_slots(pages: usize, min_phys: u64) -> Result<u64, MmError> {
    alloc_boot_contig(pages, min_phys)
}

/// 启动期**通用**连续页分配（ADR-860，阶段 B 首片）：按实际页数找连续块、
/// 归 `MOD_BOOT`、`forget` 所有权（生命周期 = 整个内核），返回 HHDM 虚地址。
///
/// 与 `alloc_handle_slots` 同一实现（后者保留为句柄表的旧名入口，ADR-179/766 的
/// 调用点与登记不动）。使用者：信号表（`sched::signal::init`）等启动期动态表——
/// 容量由调用方按自己的上界传入，不再把表塞进 `.bss` 或写死 `MAX_*`。
///
/// **不清零**：返回的帧是脏的，调用方必须自己清零（`BootTable::adopt` 在发布前清零）。
pub fn alloc_boot_contig(pages: usize, min_phys: u64) -> Result<u64, MmError> {
    if pages == 0 {
        return Err(MmError::InvalidAddress);
    }
    let frames = phys_alloc_contig(pages, MOD_BOOT, min_phys)?;
    let base = frames.base().0;
    core::mem::forget(frames);
    Ok(hhdm() + base)
}
/// 分配一张 fd 表占的连续页，返回它的 **HHDM 虚地址**（ADR-180）。
///
/// ## 为什么这个函数在 `mm` 而不在 `capability`
///
/// `check-module-interfaces` 抓到过一条新环：`capability -> memory` 让强连通分量
/// 从 10 个模块涨到 12 个（`memory.dependencies` 多了 `capability`、
/// `capability.allowed_callers` 多了 `memory`）。
///
/// `capability` 本来就依赖 `memory`（`aspace_live` 等），所以那条边不是新的；
/// 新的是「`capability` 里出现 `phys_alloc_above`」这个**分配动作**——
/// 那让 `memory` 反过来被算进 `capability` 的调用者集合。
///
/// 把分配搬到 `mm` 侧，`capability` 只拿地址 ⇒ 不新增反向边。
///
/// ## 参数
///
/// `order`：页数的 log2（调用方按 `FD_TABLE_INIT * 8` 字节算）。
/// `min_phys`：从这个物理地址之上分配（避开 bootloader 占用的低端区）。
pub fn alloc_fd_table_pages(order: u8, min_phys: u64) -> Result<u64, MmError> {
    let frames = phys_alloc_above(order, MOD_BOOT, min_phys)?;
    let base = frames.base().0;
    // 永不归还：与 `frame_info` 同律（生命周期 = 整个内核）。
    // 真正的归还走 `release_fd_table`（进程销毁时按帧还）。
    core::mem::forget(frames);
    Ok(hhdm() + base)
}

/// 归还一张 fd 表占的物理页（ADR-180）。**调用方不得持 VMM 锁**。
///
/// ## 为什么单独一个函数
///
/// `proc_discard` 在 `with_vmm_lock` 里，而归还走 `frame_put`（PMM，rank 30）。
/// 从 VMM(20) 里取 PMM(30) 是**正向**嵌套，但 `frame_put` 失败时会回头取 VMM 记账
/// ⇒ 反向 ⇒ L4。所以把归还单独拆出来，由调用方在**放锁之后**调（与 `aspace_destroy` 同律）。
///
/// `base` 是 `FdTable::allocate` 返回的 HHDM 虚地址。
/// `bytes` 是表本体占的字节数（由调用方给，**`mm` 不引用 `capability`**）。
///
/// **为什么要传参而不是在这里读 `handle::FD_TABLE_INIT`**：那会让 `memory -> capability`
/// 成为一条真实边，而 `capability -> memory` 本来就有 ⇒ 两模块进同一个强连通分量，
/// `check-module-interfaces` 当场红（实测：`环内新边 capability->memory 未登记棘轮`）。
/// 依赖方向必须是单向的：**`capability` 可以依赖 `memory`，反之不行**。
/// 精确归还 `alloc_handle_slots` 分配的连续页（ADR-766）。
///
/// 与 `release_fd_table` 的差别：fd 表只占一页且按 2^order 取整无害；句柄表按实际
/// 页数分配（如 `fs-open` 档约 12.5 MiB），必须逐帧还 `bytes.div_ceil(PAGE)` 帧，
/// 不能向上取整到 2 的幂。调用方不得持 VMM/HANDLE 锁；归还走 PMM(30)。
pub fn release_handle_pages(base: u64, bytes: usize) {
    if base == 0 || bytes == 0 {
        return;
    }
    let pages = bytes.div_ceil(PAGE);
    let phys = base - hhdm();
    for k in 0..pages {
        if let Err(e) = frame_put((phys / PAGE as u64) + k as u64) {
            crate::log_fatal!(
                "handle: 归还帧 {} 失败 {:?}（base={:#x} pages={}）",
                (phys / PAGE as u64) + k as u64, e, base, pages);
        }
    }
}

pub fn release_fd_table(base: u64, bytes: usize) {
    if base == 0 {
        return;
    }
    let pages = bytes.div_ceil(PAGE);
    let order = (usize::BITS - 1 - pages.leading_zeros()) as u8;
    let phys = base - hhdm();
    crate::log_info!("fd: release base={:#x} phys={:#x} 帧={} order={}",
        base, phys, phys / PAGE as u64, order);
    // 逐帧归还（`frame_put` 按单帧 refcnt 记账，段级归还会在部分共享时写坏账）。
    for k in 0..(1usize << order) {
        if let Err(e) = frame_put((phys / PAGE as u64) + k as u64) {
            crate::log_fatal!("fd: 归还帧 {} 失败 {:?}（base={:#x} order={}）",
                (phys / PAGE as u64) + k as u64, e, base, order);
        }
    }
}

pub fn frame_put(frame: u64) -> Result<(), MmError> {
    let _g = pmm();
    let rc = fi_refcnt(frame);
    if rc == 0 {
        return Err(MmError::DoubleFree);
    }
    let owner = fi_owner(frame);
    if rc == 1 {
        fi_set_used(frame, false, ModuleId(0));
        fi_final_free(frame, owner)?;
        pcp_put_locked(frame);
    } else {
        fi_dec_refcnt(frame);
    }
    Ok(())
}

/// 共享帧的 RAII 凭证（P1c）：丢弃即 frame_put。与 OwnedFrames 的区别——OwnedFrames 是
/// 分配器交出的**独占**主人（一段连续帧），SharedFrame 是 frame_get 出来的**共享**参考（单帧）。
pub struct SharedFrame {
    frame: u64,
}

impl SharedFrame {
    pub fn frame(&self) -> u64 {
        self.frame
    }
}

impl Drop for SharedFrame {
    fn drop(&mut self) {
        if let Err(e) = frame_put(self.frame) {
            free_violation(e, PhysAddr(self.frame * PAGE as u64), ModuleId(0));
        }
    }
}

/// 内核大块缓冲（ADR-064，W2 P2）：一段连续物理帧经 **HHDM 直接寻址**交出，不占 VA 保留表、
/// 不建页表映射（HHDM 已映射全部 max_phys）。填 ADR-018 留的大缓冲口子——**不经 GlobalAlloc**，
/// 所有权就在自己的 `OwnedFrames` 字段里，失败返回 Result 可传播（不是堆那条 L4 停机路径）。
/// 分配即清零（eager zero）：自由帧上次释放被毒化成 0xA5，不清零会泄漏陈旧物理内存。
/// RAII：无自定义 Drop，`frames` 字段析构自动走 phys_free → refcnt 到 0 归还（ADR-063）。
pub struct KBuf {
    frames: OwnedFrames,
    ptr: *mut u8,
    len: usize,
}

impl KBuf {
    /// 分配至少 `bytes` 字节的连续缓冲（向上取整到 2^order 帧），清零后交出。owner 记台账。
    /// `bytes==0` 拒绝；分不出连续帧返回 OutOfMemory（可传播）。中断上下文禁用（取 PMM 锁、可能 OOM）。
    pub fn new(bytes: usize, owner: ModuleId) -> Result<KBuf, MmError> {
        if bytes == 0 {
            return Err(MmError::InvalidAddress);
        }
        let pages = bytes.div_ceil(PAGE);
        let order = pages.next_power_of_two().trailing_zeros() as u8;
        let frames = phys_alloc(order, owner)?;
        let ptr = frames.base().via_hhdm().0 as *mut u8;
        let cap = frames.count() * PAGE;
        // SAFETY: ptr = HHDM + phys_alloc 分出的连续帧基址，cap 字节都在 max_phys 内（HHDM 覆盖）；
        // 帧归 KBuf 独占，此刻无并发访问；write_bytes 按 u8 对齐（任意对齐合法）。
        unsafe { core::ptr::write_bytes(ptr, 0, cap) };
        Ok(KBuf { frames, ptr, len: bytes })
    }

    pub fn as_ptr(&self) -> *const u8 {
        self.ptr
    }
    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.ptr
    }
    /// 请求的字节数（<= 实际容量 frames.count()*PAGE）。
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: ptr 指向 KBuf 独占的连续帧，len<=cap 在界内；&self 期间帧不被归还（Drop 才归还）；
        // u8 对齐任意合法；调用方不得跨 KBuf 析构持有该切片（生命周期绑定 &self）。
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: 同 as_slice；&mut self 保证独占访问，无别名。
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

/// `phys_alloc` 的持锁内核：调用方**必须已持 PMM 锁**。init_allocator 的两阶段引导在
/// 自己那把 pmm() 里分出 FrameInfo 元数组，不能再取一次 PMM（重入会升 L4），故拆出此函数。
/// 引导期（frame_info 未就绪）走位图；接管后走 FrameInfo 的 refcnt（P1b）。
fn phys_alloc_locked(order: u8, owner: ModuleId) -> Result<OwnedFrames, MmError> {
    if !s().ready.load(Ordering::Relaxed) {
        return Err(MmError::NotInit);
    }
    let n = 1usize << order;
    let limit = s().max_phys / PAGE as u64;
    let active = frame_info_active();
    // ADR-864：order-0 先走当前 CPU 的 per-CPU 缓存（LIFO）。缓存帧已毒化且 free_frames
    // 仍计着它，这里转成 FI_USED 时补减 1 并记单帧台账，与全局扫描成功路径完全同口径。
    if order == 0 && active {
        if let Some(f) = pcp_take_locked() {
            fi_set_used(f, true, owner);
            s().free_frames.fetch_sub(1, Ordering::Relaxed);
            ledger_alloc(owner, 1);
            return Ok(OwnedFrames { base: PhysAddr(f * PAGE as u64), order: 0, owner });
        }
    }
    let mut attempt = 0u8;
    loop {
        let mut f = 1u64 << order;
        while f + n as u64 <= limit {
            let mut ok = true;
            for k in 0..n as u64 {
                if frame_taken_for_scan(f + k, active) {
                    ok = false;
                    break;
                }
            }
            if ok {
                for k in 0..n as u64 {
                    if active {
                        fi_set_used(f + k, true, owner);
                    } else {
                        bit_set(f + k, true);
                    }
                }
                s().free_frames.fetch_sub(n, Ordering::Relaxed);
                // 台账按模块聚合"活着多少"。页表页（owner=MOD_BOOT）永不归还，账上一直挂着——对，不是泄漏。
                // 早期池不记（来自 .bss，没经过分配器）。P1c：记账改**逐帧**，因为共享帧按单帧归还
                // （frame_put 到 0 才记 free），段级记账会在部分归还时把账写坏。Σlive==Σalloc−Σfree 不变；
                // call counts 随帧数变（修订 P1b 的"按段保 call counts"）。记账集中在 ledger_* 两个助手，
                // 全模块对 resource 的引用只此两处（环内 memory->resource 棘轮，ADR-044）。
                ledger_alloc(owner, n);
                return Ok(OwnedFrames { base: PhysAddr(f * PAGE as u64), order, owner });
            }
            f += n as u64;
        }
        // ADR-864：自己缓存空了但别的 CPU 缓存可能还攥着帧；扫描不到时先清全部缓存再试一次。
        if attempt == 0 && active && pcp_flush_all_locked() > 0 {
            attempt = 1;
            continue;
        }
        break;
    }
    Err(MmError::OutOfMemory)
}

/// 台账分配记账（逐帧）。全模块对 resource::account_alloc 的引用**只此一处**（memory->resource 棘轮）。
fn ledger_alloc(owner: ModuleId, n: usize) {
    for _ in 0..n {
        crate::resource::account_alloc(owner, 1);
    }
}

/// 台账归还记账（逐帧）。全模块对 resource::account_free 的引用**只此一处**（memory->resource 棘轮）。
fn ledger_free(owner: ModuleId, n: usize) -> bool {
    for _ in 0..n {
        if !crate::resource::account_free(owner, 1) {
            return false;
        }
    }
    true
}

/// 一个帧最终归还（refcnt 已到 0）：毒化 + 台账单帧归还 + free_frames++。
/// 调用方已持 PMM 锁、已把该帧标自由。phys_free 与 frame_put 共用，保证毒化/记账口径一致。
fn fi_final_free(frame: u64, owner: ModuleId) -> Result<(), MmError> {
    let st = s();
    let base = frame * PAGE as u64;
    // 释放后毒化，让 use-after-free 变成可观察的错误值（§6.7）
    for b in 0..PAGE as u64 {
        // SAFETY: base+off 在 max_phys 内，HHDM 覆盖全部物理内存
        unsafe { core::ptr::write_volatile((st.hhdm + base + b) as *mut u8, 0xa5) };
    }
    if !ledger_free(owner, 1) {
        return Err(MmError::UnbalancedFree);
    }
    s().free_frames.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// 释放：FrameInfo 接管后逐帧减 refcnt，**减到 0 才归还**（共享帧需要，P1c）；位图期整段释放。
/// `owner` 只用于台账——所有权判定靠 refcnt/位图，不靠调用方自报。
fn phys_free(base: PhysAddr, order: u8, owner: ModuleId) -> Result<(), MmError> {
    let _g = pmm();
    let st = s();
    if !st.ready.load(Ordering::Relaxed) {
        return Err(MmError::NotInit);
    }
    let n = 1usize << order;
    if base.0 % (PAGE * n) as u64 != 0 {
        return Err(MmError::Misaligned);
    }
    let first = base.0 / PAGE as u64;
    let active = frame_info_active();
    for k in 0..n as u64 {
        let used = if active { fi_refcnt(first + k) >= 1 } else { bit_get(first + k) };
        if !used {
            return Err(MmError::DoubleFree);
        }
    }
    if active {
        // 逐帧减 refcnt：独占帧 1→0 当场归还；被 frame_get 共享过的帧 >1，只减不归还，
        // 留给最后一个 frame_put 收。这样丢弃 OwnedFrames 不会把别人还持有的共享帧毒化掉。
        for k in 0..n as u64 {
            let f = first + k;
            let rc = fi_refcnt(f);
            if rc == 1 {
                fi_set_used(f, false, ModuleId(0));
                fi_final_free(f, owner)?;
                pcp_put_locked(f);
            } else {
                fi_dec_refcnt(f);
            }
        }
    } else {
        for k in 0..n as u64 {
            bit_set(first + k, false);
        }
        for b in 0..(n * PAGE) as u64 {
            // SAFETY: base+off 在 max_phys 内，HHDM 覆盖全部物理内存
            unsafe { core::ptr::write_volatile((st.hhdm + base.0 + b) as *mut u8, 0xa5) };
        }
        if !ledger_free(owner, n) {
            return Err(MmError::UnbalancedFree);
        }
        s().free_frames.fetch_add(n, Ordering::Relaxed);
    }
    Ok(())
}

/// 故障注入：真的做两次释放，用来验证 §9.2 的 L4 升级不是纸面规则。
/// 只在 `fault-double-free` 构建里被调用。
#[cfg(feature = "fault-double-free")]
pub fn force_double_free_for_test() -> bool {
    let f = match phys_alloc(0, MOD_TEST) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let base = f.base();
    // 第一次正常释放；再构造一个同址的 OwnedFrames 并丢弃，让它走 Drop ->
    // phys_free 返回 Err(DoubleFree) -> free_violation -> L4 停机。
    // 直接调两次 phys_free 是测不到这条链的（那样只会拿到一个 Err 被忽略）。
    core::mem::forget(f);
    let _ = phys_free(base, 0, MOD_TEST);
    let again = OwnedFrames { base, order: 0, owner: MOD_TEST };
    drop(again);
    // 走到这里说明 L4 升级没生效
    false
}

/// 故障注入（P1c / ADR-063）：共享帧归还到 0 之后**再 put 一次**，必须升 L4。
/// 只在 `fault-put-double-free` 构建里被调用。走 frame_put → Err(DoubleFree) → free_violation → L4。
#[cfg(feature = "fault-put-double-free")]
pub fn force_put_double_free_for_test() -> bool {
    let f = match phys_alloc(0, MOD_TEST) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let frame = f.base().0 / PAGE as u64;
    core::mem::forget(f); // 独占主人不自动 drop，手动 put 到 0
    let _ = frame_put(frame); // refcnt 1 -> 0，归还
    let again = SharedFrame { frame }; // 再构造一个凭证并丢弃 -> frame_put -> DoubleFree -> L4
    drop(again);
    false // 走到这里说明 L4 升级没生效
}

pub(crate) fn free_violation(e: MmError, base: PhysAddr, owner: ModuleId) -> ! {
    crate::log_fatal!("L4 integrity: {:?} base={:#x} owner={}", e, base.0, owner.0);
    crate::exit::finish(crate::exit::Code::ExceptionFatal)
}
