//! ACPI **固定布局**表解析（手册 §4.1 的 M2/M3b 一级，ADR-012a）。
//!
//! 边界（与 V1.2 R11 的拆分一致）：本文件只读那些"字段偏移由规范定死"的表
//! （RSDP / XSDT / RSDT / FADT / MADT / MCFG / DMAR / IVRS）。**AML 解释器不在这里**，
//! 那是 M5b 的 ADR-012b。之所以先把固定布局做掉：M3b 的多核启动要 MADT 里的
//! LAPIC 基址、IO APIC 地址与中断覆盖；M5 的 PCIe ECAM 要 MCFG 的基址；
//! IOMMU 要 DMAR/IVRS。这些都不需要解释 AML。
//!
//! 三条读内存的纪律，都是本文件形状的原因：
//! 1. **每次读之前先问页表**。HHDM 只按 usable/reclaimable 的上界铺开，ACPI 表可能
//!    落在 `ACPI_reclaimable` / `NVS` / `Reserved` 里；不看页表就解引用，故障现场是
//!    "unexpected #PF"，归因要到异常栈里，而这里一句 `Unmapped` 就能定位。
//! 2. **长度按表头自己说**。每张表的 `Length` 字段决定读多少，不信任任何固定尺寸，
//!    短于最小长度的表直接判 `Truncated`（真机固件上这是常见错误）。
//! 3. **校验和必须整表算**。ACPI 描述符校验和的定义是：整表（含校验和字段本身）
//!    按字节相加，低 8 位为 0。这条是 §12.4 "尺子先证明能分辨"的用武之地——
//!    用例里同时算一次"把一个字节取反后的和"，那个和**必须**不为 0（见
//!    `checksum_with_byte_flipped` 的注释：这是可证明的，不是碰运气）。

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub const MAX_TABLES: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpiError {
    /// bootloader 没给 RSDP（RSDP 请求返回空）
    NoRsdp,
    /// RSDP 签名不对，或所在页没映射
    BadRsdp,
    /// revision>=2 却拿不到 XSDT，且 XSDT 所在页不可读
    NoXsdt,
    /// 只有 RSDT（32 位地址），本内核按 HHDM 读它
    RsdtOnly,
    /// 表头声明的长度小于该表的最小长度
    Truncated,
    /// 目标地址不在我们的页表里（见模块头第 1 条）
    Unmapped,
    /// 表数量超过 MAX_TABLES
    TooManyTables,
    /// Reset register 存在，但本片只支持 8-bit SystemIO 字节访问。
    #[cfg(feature = "acpi-reset-probe")]
    UnsupportedReset,
    /// PM1a_CNT register 存在，但本片只支持 16-bit SystemIO 访问。
    #[cfg(feature = "acpi-s5-probe")]
    UnsupportedPm1Cnt,
    /// FADT 里既没有 `X_DSDT` 也没有 32 位 `DSDT`（两者都是 0）。
    NoDsdt,
    /// DSDT 的签名/长度字段不成形（不是 `DSDT`，或长度 < 36、或越过表尾）。
    BadDsdt,
    /// DSDT 整表校验和非 0；读出实际和，不吞。
    DsdtChecksum(u8),
    /// DSDT 里一个 `_S5_` 名字段都没有。
    S5Absent,
    /// 出现不止一个 `_S5_`（本片不猜哪一个才算数）。
    S5Ambiguous(usize),
    /// `_S5` 后面不是一个 4 元素全整数的 Package（arity/元素种类不对）。
    BadS5Package,
    /// `SLP_TYPa` 超出 ACPI 规定的 3 位（0..=7）。
    SlpTypeRange(u64),
    /// MCFG 的长度字段没有正好覆盖表头(36) + 保留(8) + N 条 16 字节记录。
    BadMcfgLength,
    /// MCFG 某条记录的 `Reserved` 非 0（ACPI 6.5 §5.2.25.1 要求它为 0）。
    BadMcfgReserved,
    /// MCFG 记录的 `EndBusNumber < StartBusNumber`。
    McfgBusRange(u16, u16),
    /// MCFG 记录的 `EndBusNumber > 255`（总线号只有 8 位）。
    McfgBusTooHigh(u16),
}

#[cfg(all(feature = "acpi-reset-probe", feature = "acpi-s5-probe"))]
compile_error!("acpi-reset-probe 与 acpi-s5-probe 的终态动作相反，不能同档启用");

/// 一张被登记的表。`va` 是**经 HHDM 可达的虚拟地址**。
#[derive(Debug, Clone, Copy)]
pub struct TableRef {
    pub signature: [u8; 4],
    pub va: u64,
    pub length: usize,
    pub revision: u8,
    pub checksum_zero: bool,
}

impl TableRef {
    pub fn matches(&self, s: &[u8; 4]) -> bool {
        &self.signature == s
    }
}

pub const MAX_CPUS: usize = 8;
pub const MAX_IOAPICS: usize = 4;
pub const MAX_OVERRIDES: usize = 24;
/// 读进栈缓冲区的 MADT 上限。本机实测 144 字节；4 KiB 是"固件长度字段不可信"的防线
pub const MADT_MAX_BYTES: usize = 4096;

/// MADT type-1：一个 I/O APIC 的位置与它的 GSI 起点。
/// `addr` 是**物理** MMIO 地址，用之前必须经 HHDM 翻译（而且它不在 memmap 的可用区间里，
/// 见 BACKLOG 的"4 GiB 之上 MMIO 未映射"那条同源问题）。
#[derive(Debug, Clone, Copy)]
pub struct IoApic {
    pub id: u8,
    pub addr: u64,
    pub gsi_base: u32,
}

impl IoApic {
    pub const EMPTY: IoApic = IoApic { id: 0, addr: 0, gsi_base: 0 };
}

/// MADT type-2：ISA IRQ → GSI 的重映射，外加极性/触发方式。
/// flags 位：bit0 一致性、bit1 极性(1=下拉/低有效)、bit2 触发(1=电平)、bit3 屏蔽。
#[derive(Debug, Clone, Copy)]
pub struct Override {
    pub bus: u8,
    pub source: u8,
    pub gsi: u32,
    pub flags: u16,
}

impl Override {
    pub const EMPTY: Override = Override { bus: 0, source: 0, gsi: 0, flags: 0 };
}

/// ISA 中断 → GSI：有覆盖就用覆盖，没有就 1:1。这条函数是中断路径唯一的映射来源，
/// 所以它必须能脱离真表被测试（`gsi_for` 的入参是已解析好的表，不是内存）。
pub fn gsi_for(m: &Madt, isa_irq: u8) -> u32 {
    for o in &m.overrides[..m.n_overrides] {
        if o.bus == 0 && o.source == isa_irq {
            return o.gsi;
        }
    }
    isa_irq as u32
}

/// GSI → (用哪个 I/O APIC, 表内索引)。找不到返回 None，绝不"就当成第一个 APIC 的第 N 条"。
pub fn ioapic_for(m: &Madt, gsi: u32) -> Option<(usize, u8)> {
    for (i, a) in m.ioapic[..m.n_ioapic].iter().enumerate() {
        if gsi >= a.gsi_base && gsi < a.gsi_base + 24 {
            return Some((i, (gsi - a.gsi_base) as u8));
        }
    }
    None
}

#[derive(Debug, Clone, Copy)]
pub struct Madt {
    pub lapic_base: u64,
    pub pcat_compat: bool,
    /// type-0（本地 APIC）与 type-9（x2APIC）条目里被使能的 CPU 数
    pub cpu_enabled: usize,
    /// flags bit1 = Online capable（ACPI 6.3 起）。**不是** bootable：
    /// MADT 里根本没有"哪个是 BSP"这一位——那是 MP spec 的老标志位，ACPI 换成
    /// "Enabled / Online capable" 两个位。想认 BSP 只能问启动我们那位的人
    /// （limine 的多处理器响应给 boot CPU id），不能从 MADT 猜。
    pub cpu_online_capable: usize,
    pub cpu_total: usize,
    /// 使能 CPU 的 APIC id（type-0 偏移 +3，**不是** +2 的 ACPI processor id）
    pub lapic_ids: [u32; MAX_CPUS],
    /// 同一批条目的 ACPI processor id（type-0 偏移 +2）。与上面分开存，
    /// 因为两者在 QEMU 上恰好相等、在真机上可以差很远。
    pub acpi_ids: [u32; MAX_CPUS],
    pub n_ids: usize,
    /// 使能条目多于 MAX_CPUS 时的溢出数（不是 0 就说明这份清单不完整）
    pub ids_overflow: usize,
    pub ioapic: [IoApic; MAX_IOAPICS],
    pub n_ioapic: usize,
    pub ioapic_overflow: usize,
    pub overrides: [Override; MAX_OVERRIDES],
    pub n_overrides: usize,
    pub override_overflow: usize,
    /// MADT 声明但读不到/畸形的条目数（必须是 0 才算解析完整）
    pub skipped_entries: usize,
    /// 表比 44 字节还短（合成表测试里用来验证这条不会静默出好结果）
    pub truncated: bool,
}

#[cfg(feature = "acpi-reset-probe")]
#[derive(Debug, Clone, Copy)]
pub struct ResetRegister {
    pub address: u16,
    pub value: u8,
}

#[cfg(feature = "acpi-s5-probe")]
#[derive(Debug, Clone, Copy)]
pub struct Pm1ControlRegister {
    pub address: u16,
}

#[derive(Debug, Clone, Copy)]
pub struct Fadt {
    pub revision: u8,
    pub length: usize,
    /// `IAPC_BOOT_ARCH`（ACPICA `struct acpi_table_fadt` 偏移 **109**，**u16**；ACPI 2.0 起）。
    /// 不是偏移 96：96 是 `P_LVL2_LAT`/`P_LVL3_LAT` 那一对 u16，本机读出来是 0x0FFF0FFF
    /// （QEMU 用它表示“C2/C3 不支持”）。表短于 111 字节 ⇒ `None`。
    pub boot_flags: Option<u16>,
    /// `Flags`（ACPICA 偏移 **112**，u32）里的 **bit20 `HW_REDUCED`**（ACPI 5.0 起）。
    /// 不是偏移 108 的 bit19：108 是 `Century`（CMOS 索引，本机 0x32），
    /// 而 bit19 是 `APIC_PHYSICAL`（xAPIC 目的模式）。表短于 116 字节 ⇒ `None`。
    pub hw_reduced: Option<bool>,
    /// 偏移 116 的 12 字节 Reset Register GAS + 偏移 128 的 reset value。
    #[cfg(feature = "acpi-reset-probe")]
    pub reset: Option<ResetRegister>,
    /// reset 形状存在但本片不支持；默认 ACPI 初始化不因此失败。
    #[cfg(feature = "acpi-reset-probe")]
    pub reset_error: Option<AcpiError>,
    /// 偏移 172 的 12 字节 `X_PM1a_CNT_BLK` GAS（ACPI 6.x FADT）。
    #[cfg(feature = "acpi-s5-probe")]
    pub pm1a_cnt: Option<Pm1ControlRegister>,
    /// PM1a_CNT 形状存在但本片不支持；默认 ACPI 初始化不因此失败。
    #[cfg(feature = "acpi-s5-probe")]
    pub pm1a_cnt_error: Option<AcpiError>,
    /// ACPICA `struct acpi_table_fadt` 的 `Century`（偏移 108 的一个 CMOS 索引；0 = 平台不提供）。
    #[cfg(feature = "rtc-epoch-probe")]
    pub century: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct Summary {
    pub ready: bool,
    pub rsdp_va: u64,
    /// 根表（XSDT/RSDT）的**物理**地址；日志里和它一起打的虚地址才是我们读的
    pub root_phys: u64,
    pub rsdp_revision: u8,
    pub used_xsdt: bool,
    pub tables: usize,
    pub checksum_failures: usize,
    pub madt: Option<Madt>,
    pub fadt: Option<Fadt>,
    pub mcfg_base: Option<u64>,
    pub mcfg_bus_start: Option<u16>,
    pub mcfg_bus_end: Option<u16>,
    pub dmar_host_address_width: Option<u8>,
    pub dmar_flags: Option<u8>,
    pub ivrs_present: bool,
    pub unmapped_reads: usize,
}

// 解析结果放静态量：ktest 只读，不重复解析（解析本身要碰固件给的内存，跑两次
// 会得到两次同样的结论却花两倍的风险）。
static SUMMARY: AtomicU64 = AtomicU64::new(0); // 仅作 ready 的存在性哨兵，正体在 SUM_CELL
static UNMAPPED_READS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
struct SumCell {
    inner: Option<Summary>,
}
struct SumCellSync(UnsafeCell<SumCell>);
// SAFETY: 与 mm::State 同一条前提——单核 + IF=0 阶段写入一次、之后只读。
unsafe impl Sync for SumCellSync {}
static SUM_CELL: SumCellSync = SumCellSync(UnsafeCell::new(SumCell { inner: None }));

#[inline]
fn sum_set(s: Summary) {
    // SAFETY: 见 SumCellSync——单核启动阶段，写入发生在任何并发读者出现之前。
    unsafe { (*SUM_CELL.0.get()).inner = Some(s) };
    SUMMARY.store(1, Ordering::Release);
}

pub fn summary() -> Option<Summary> {
    if SUMMARY.load(Ordering::Acquire) == 0 {
        return None;
    }
    // SAFETY: 上面已确认 ready 标志置位，此后本文件不再写 SUM_CELL
    unsafe { (*SUM_CELL.0.get()).inner }
}

pub fn unmapped_reads() -> usize {
    UNMAPPED_READS.load(Ordering::Relaxed)
}

// ------------------------------------------------------------------ 读原语

/// ACPI 表内部的指针都是物理地址，必须经 HHDM 才能读。
///
/// 这里**不做**"地址低于 max_phys"之外的判断：翻译本身只是一次加法，越界交给
/// `span_mapped` 去拒。反过来，如果哪天要在没有 HHDM 的地址空间里读表（例如
/// 用户态映射），这条就是唯一要改的出口。
#[inline]
fn phys_to_virt(phys: u64) -> u64 {
    phys + crate::mm::hhdm()
}

/// 该 VA 跨度（`len` 字节）是否全部落在已映射的页里。
fn span_mapped(va: u64, len: usize) -> bool {
    if len == 0 {
        return mm_is_mapped(va);
    }
    let first = va & !(PAGE as u64 - 1);
    let last = (va + len as u64 - 1) & !(PAGE as u64 - 1);
    let mut p = first;
    while p <= last {
        if !mm_is_mapped(p) {
            return false;
        }
        p += PAGE as u64;
    }
    true
}

// 让本文件不直接依赖 mm 的名字，便于 §2.5 拆 crate 时只换这一层
#[inline]
fn mm_is_mapped(va: u64) -> bool {
    crate::mm::is_mapped(va)
}

const PAGE: usize = 4096;

fn read_bytes(va: u64, out: &mut [u8]) -> Result<(), AcpiError> {
    if !span_mapped(va, out.len()) {
        UNMAPPED_READS.fetch_add(1, Ordering::Relaxed);
        return Err(AcpiError::Unmapped);
    }
    for (i, o) in out.iter_mut().enumerate() {
        // SAFETY: 上一步已确认 [va, va+len) 整段落在已映射页内；volatile 是因为
        // 固件表可能被别的持有者改写（我们不做缓存假设），且长度受控不越页。
        *o = unsafe { core::ptr::read_volatile((va as usize + i) as *const u8) };
    }
    Ok(())
}

fn read_u8(va: u64) -> Result<u8, AcpiError> {
    let mut b = [0u8; 1];
    read_bytes(va, &mut b)?;
    Ok(b[0])
}

fn read_u16(va: u64) -> Result<u16, AcpiError> {
    let mut b = [0u8; 2];
    read_bytes(va, &mut b)?;
    Ok(u16::from_le_bytes(b))
}

fn read_u32(va: u64) -> Result<u32, AcpiError> {
    let mut b = [0u8; 4];
    read_bytes(va, &mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64(va: u64) -> Result<u64, AcpiError> {
    let mut b = [0u8; 8];
    read_bytes(va, &mut b)?;
    Ok(u64::from_le_bytes(b))
}

/// 整表按字节相加取低 8 位。ACPI 规定合法表此值为 0。
pub fn checksum(va: u64, len: usize) -> Result<u8, AcpiError> {
    if !span_mapped(va, len) {
        UNMAPPED_READS.fetch_add(1, Ordering::Relaxed);
        return Err(AcpiError::Unmapped);
    }
    let mut sum = 0u8;
    let mut off = 0usize;
    while off < len {
        let n = core::cmp::min(64, len - off);
        let mut buf = [0u8; 64];
        read_bytes(va + off as u64, &mut buf[..n])?;
        for b in &buf[..n] {
            sum = sum.wrapping_add(*b);
        }
        off += n;
    }
    Ok(sum)
}

/// **量具自检用**：把偏移 `at` 处的字节取反后的表和。
///
/// 为什么这是可证明的而不是碰运气：设整表和 S≡0 (mod 256)，字节 b 被换成 255−b，
/// 新和 ≡ 255 − 2b (mod 256)。`2b` 恒为偶数、`255` 为奇数，所以新和恒为奇数，
/// **永远不可能 ≡ 0**。也就是说：只要 `checksum` 真的在整表上求和，这个函数
/// 必然报"不为 0"；哪天它报了 0，就是求和的长度或分块写坏了——这正是
/// §12.4 要的"换一把仪器再数一次"。
pub fn checksum_with_byte_flipped(va: u64, len: usize, at: usize) -> Result<u8, AcpiError> {
    let b = read_u8(va + at as u64)?;
    let s = checksum(va, len)?;
    Ok(s.wrapping_add(255).wrapping_sub(b).wrapping_sub(b))
}

// ------------------------------------------------------------------ 结构偏移

/// 通用表头（36 字节）里 `Length` 的偏移
const SDT_LENGTH: u64 = 4;
const SDT_REVISION: u64 = 8;
const SDT_CHECKSUM: u64 = 9;
const SDT_HEADER_SIZE: usize = 36;

/// 读表头并登记一张表；长度不合法/不可读都返回 Err，由调用方计成失败而不是跳过。
fn register(entry_va: u64, refs: &mut [Option<TableRef>; MAX_TABLES], n: &mut usize) -> Result<(), AcpiError> {
    if *n >= MAX_TABLES {
        return Err(AcpiError::TooManyTables);
    }
    let len = read_u32(entry_va + SDT_LENGTH)? as usize;
    let rev = read_u8(entry_va + SDT_REVISION)?;
    let mut sig = [0u8; 4];
    read_bytes(entry_va, &mut sig)?;
    if len < SDT_HEADER_SIZE {
        return Err(AcpiError::Truncated);
    }
    // 校验和字段自己也在求和范围内，所以整表和必须为 0
    let sum = checksum(entry_va, len)?;
    refs[*n] = Some(TableRef { signature: sig, va: entry_va, length: len, revision: rev, checksum_zero: sum == 0 });
    *n += 1;
    Ok(())
}

/// 解析入口。`rsdp_va` 是 limine RSDP 响应给的**虚拟地址**（base revision>=4 的语义；
/// rev3 是物理地址，那种情况由 main.rs 的 KT_RSDP 先拒掉）。
pub fn init(rsdp_va: u64) -> Result<Summary, AcpiError> {
    let mut s = Summary {
        ready: false,
        rsdp_va,
        root_phys: 0,
        rsdp_revision: 0,
        used_xsdt: false,
        tables: 0,
        checksum_failures: 0,
        madt: None,
        fadt: None,
        mcfg_base: None,
        mcfg_bus_start: None,
        mcfg_bus_end: None,
        dmar_host_address_width: None,
        dmar_flags: None,
        ivrs_present: false,
        unmapped_reads: 0,
    };
    if rsdp_va == 0 {
        return Err(AcpiError::NoRsdp);
    }
    // ---- RSDP：签名 "RSD PTR "，rev0 校验和覆盖前 20 字节，rev>=2 再覆盖后 20 字节
    let mut sig = [0u8; 8];
    read_bytes(rsdp_va, &mut sig)?;
    if &sig != b"RSD PTR " {
        return Err(AcpiError::BadRsdp);
    }
    let rev = read_u8(rsdp_va + 15)?;
    s.rsdp_revision = rev;
    let c0 = checksum(rsdp_va, 20)?;
    // 前 20 字节的校验和必须为 0；这条是"固件给的表能不能信"的第一道闸
    if c0 != 0 {
        return Err(AcpiError::BadRsdp);
    }
    s.used_xsdt = rev >= 2;
    // **本模块最容易犯的错，写成一条规则**：limine 的 RSDP 响应给的是**虚拟**地址
    // （base revision>=4 的语义），但 RSDP 里面的 RSDT/XSDT 指针、以及 XSDT 每一项，
    // 都是固件按 ACPI 规范写的**物理**地址。两者混用不会崩溃，只会"读不到表"——
    // 第一版就是这么挂在 NoXsdt 上的：`mm_is_mapped(0x1feb6000)` 当然是 false。
    let root_phys = if rev >= 2 {
        let len = read_u32(rsdp_va + 20)? as usize;
        let cx = checksum(rsdp_va, core::cmp::max(len, 36))?;
        if cx != 0 || len < 36 {
            return Err(AcpiError::BadRsdp);
        }
        read_u64(rsdp_va + 24)?
    } else {
        read_u32(rsdp_va + 16)? as u64
    };
    s.root_phys = root_phys;
    let root_va = if root_phys == 0 { 0 } else { phys_to_virt(root_phys) };
    if root_va == 0 || !mm_is_mapped(root_va) {
        return Err(if s.used_xsdt { AcpiError::NoXsdt } else { AcpiError::RsdtOnly });
    }

    // ---- XSDT / RSDT：表头之后是地址数组
    let root_len = read_u32(root_va + SDT_LENGTH)? as usize;
    if root_len < SDT_HEADER_SIZE {
        return Err(AcpiError::Truncated);
    }
    let mut refs = [None; MAX_TABLES];
    let mut n = 0usize;
    let entry_size: usize = if s.used_xsdt { 8 } else { 4 };
    let count = (root_len - SDT_HEADER_SIZE) / entry_size;
    if count > MAX_TABLES {
        return Err(AcpiError::TooManyTables);
    }
    for i in 0..count {
        let e = root_va + (SDT_HEADER_SIZE as u64) + (i * entry_size) as u64;
        let tv_phys = if s.used_xsdt { read_u64(e)? } else { read_u32(e)? as u64 };
        if tv_phys == 0 {
            continue;
        }
        register(phys_to_virt(tv_phys), &mut refs, &mut n)?;
    }
    s.tables = n;
    // 把整份登记表留在静态量里（见 REFS 的注释）：之后只有 Summary 的派生字段被
    // init 消化，但用例需要逐张复核签名与校验和。
    for i in 0..n {
        // SAFETY: 见 RefsCell——此刻仍是单核启动阶段，写完后本文件不再写
        unsafe { (*REFS.0.get())[i] = refs[i] };
    }
    for r in refs.iter().flatten() {
        if !r.checksum_zero {
            s.checksum_failures += 1;
        }
        if r.matches(b"APIC") {
            s.madt = Some(parse_madt(r)?);
        } else if r.matches(b"FACP") {
            s.fadt = Some(parse_fadt(r)?);
        } else if r.matches(b"MCFG") {
            let (base, bs, be) = parse_mcfg(r)?;
            s.mcfg_base = Some(base);
            s.mcfg_bus_start = Some(bs);
            s.mcfg_bus_end = Some(be);
        } else if r.matches(b"DMAR") {
            s.dmar_host_address_width = Some(read_u8(r.va + 36)?);
            s.dmar_flags = Some(read_u8(r.va + 37)?);
        } else if r.matches(b"IVRS") {
            s.ivrs_present = true;
        }
    }
    s.unmapped_reads = unmapped_reads();
    s.ready = true;
    sum_set(s);
    Ok(s)
}

/// MADT：偏移 36 起 `Local APIC Address`(u32) + `Flags`(u32)，之后是条目流。
///
/// 先把整表读进栈上的缓冲区，再用字节切片的纯函数解析（`madt_from_bytes`）。
/// 不是为了"抽象"，是为了**能拿合成数据测偏移**：Processor Local APIC 条目里
/// `ACPI processor id` 在 +2、`APIC id` 在 +3，本机 QEMU 上两者恰好都是 0..3，
/// 取错偏移**不会**在这台机器上暴露（上一版取的就是 +2）。真机上这两个值不同，
/// 那时错一位就是把中断路由到不存在的核上——所以这里用合成表把它钉死。
/// `MADT_MAX_BYTES` 是对固件声明长度的防御，不是尺寸假设：超了直接报 Truncated。
fn parse_madt(t: &TableRef) -> Result<Madt, AcpiError> {
    if t.length < 44 {
        return Err(AcpiError::Truncated);
    }
    if t.length > MADT_MAX_BYTES {
        crate::log_fatal!("acpi: MADT 声明长度 {} 超过本模块上限 {}", t.length, MADT_MAX_BYTES);
        return Err(AcpiError::Truncated);
    }
    let mut buf = [0u8; MADT_MAX_BYTES];
    read_bytes(t.va, &mut buf[..t.length])?;
    Ok(madt_from_bytes(&buf[..t.length]))
}

#[inline]
fn u8_at(b: &[u8], i: usize) -> u8 {
    b.get(i).copied().unwrap_or(0)
}

#[inline]
fn u32_at(b: &[u8], i: usize) -> u32 {
    let w = [u8_at(b, i), u8_at(b, i + 1), u8_at(b, i + 2), u8_at(b, i + 3)];
    u32::from_le_bytes(w)
}

/// 纯解析：给定 MADT 原始字节（含 36 字节表头），返回结构化结果。
/// 没有任何内存访问，因此可以喂合成数据——这是本函数存在的理由。
pub fn madt_from_bytes(b: &[u8]) -> Madt {
    let mut m = Madt {
        lapic_base: u32_at(b, 36) as u64,
        pcat_compat: u32_at(b, 40) & 0x1 != 0,
        cpu_enabled: 0,
        cpu_online_capable: 0,
        cpu_total: 0,
        lapic_ids: [0; MAX_CPUS],
        acpi_ids: [0; MAX_CPUS],
        n_ids: 0,
        ids_overflow: 0,
        ioapic: [IoApic::EMPTY; MAX_IOAPICS],
        n_ioapic: 0,
        ioapic_overflow: 0,
        overrides: [Override::EMPTY; MAX_OVERRIDES],
        n_overrides: 0,
        override_overflow: 0,
        skipped_entries: 0,
        truncated: b.len() < 44,
    };
    let mut off = 44usize;
    while off + 2 <= b.len() {
        let ty = u8_at(b, off);
        let len = u8_at(b, off + 1) as usize;
        // len < 2 会让游标不动而永远转不完；条目越过表尾同样是畸形表。
        // 两种都**计数后停住**，绝不静默跳过——少报一个 CPU 的代价要等起不来核那天才付。
        if len < 2 || off + len > b.len() {
            m.skipped_entries += 1;
            break;
        }
        match (ty, len) {
            (0, 8) => {
                let acpi_id = u8_at(b, off + 2) as u32;
                let apic_id = u8_at(b, off + 3) as u32;
                let f = u32_at(b, off + 4);
                m.cpu_total += 1;
                if f & 0x1 != 0 {
                    m.cpu_enabled += 1;
                    if m.n_ids < MAX_CPUS {
                        m.lapic_ids[m.n_ids] = apic_id;
                        m.acpi_ids[m.n_ids] = acpi_id;
                        m.n_ids += 1;
                    } else {
                        m.ids_overflow += 1;
                    }
                }
                if f & 0x2 != 0 {
                    m.cpu_online_capable += 1;
                }
            }
            (1, 12) => {
                // I/O APIC：+2 id, +4 MMIO 地址(u32), +8 GSI base(u32)
                let e = IoApic { id: u8_at(b, off + 2), addr: u32_at(b, off + 4) as u64, gsi_base: u32_at(b, off + 8) };
                if m.n_ioapic < MAX_IOAPICS {
                    m.ioapic[m.n_ioapic] = e;
                    m.n_ioapic += 1;
                } else {
                    m.ioapic_overflow += 1;
                }
            }
            (2, 10) => {
                // Interrupt Source Override：+2 bus, +3 source(ISA IRQ), +4 GSI(u32), +8 flags(u16)
                let o = Override {
                    bus: u8_at(b, off + 2),
                    source: u8_at(b, off + 3),
                    gsi: u32_at(b, off + 4),
                    flags: (u8_at(b, off + 9) as u16) << 8 | u8_at(b, off + 8) as u16,
                };
                if m.n_overrides < MAX_OVERRIDES {
                    m.overrides[m.n_overrides] = o;
                    m.n_overrides += 1;
                } else {
                    m.override_overflow += 1;
                }
            }
            (9, 16) => {
                // Local x2APIC：+2 ACPI processor id(u32), +6 x2APIC id(u32), +10 flags
                let acpi_id = u32_at(b, off + 2);
                let apic_id = u32_at(b, off + 6);
                let f = u32_at(b, off + 10);
                m.cpu_total += 1;
                if f & 0x1 != 0 {
                    m.cpu_enabled += 1;
                    if m.n_ids < MAX_CPUS {
                        m.lapic_ids[m.n_ids] = apic_id;
                        m.acpi_ids[m.n_ids] = acpi_id;
                        m.n_ids += 1;
                    } else {
                        m.ids_overflow += 1;
                    }
                }
            }
            (5, _) | (10, _) | (11, _) | (12, _) | (17, _) => {
                // 其余 per-CPU 条目（NMI / LAPIC_NMI / GICC / GICDT）本切片只登记不取字段：
                // 取什么要按 ADR-014 的 x2APIC 决策一起定，不在这里猜。
            }
            _ => {}
        }
        off += len;
    }
    m
}


#[cfg(feature = "acpi-reset-probe")]
pub(crate) fn decode_reset(bytes: &[u8]) -> Result<Option<ResetRegister>, AcpiError> {
    if bytes.len() < 129 {
        return Err(AcpiError::Truncated);
    }
    let address = u64::from_le_bytes([
        bytes[120], bytes[121], bytes[122], bytes[123],
        bytes[124], bytes[125], bytes[126], bytes[127],
    ]);
    if address == 0 {
        return Ok(None);
    }
    let space = bytes[116];
    let width = bytes[117];
    let offset = bytes[118];
    let access = bytes[119];
    if space != 1 || width != 8 || offset != 0 || access > 1 || address > u16::MAX as u64 {
        return Err(AcpiError::UnsupportedReset);
    }
    Ok(Some(ResetRegister { address: address as u16, value: bytes[128] }))
}

#[cfg(feature = "acpi-reset-probe")]
pub(crate) fn reset_self_test() -> bool {
    let mut bytes = [0u8; 129];
    bytes[116] = 1;
    bytes[117] = 8;
    bytes[118] = 0;
    bytes[119] = 1;
    bytes[120..128].copy_from_slice(&0xcf9u64.to_le_bytes());
    bytes[128] = 6;
    let valid = matches!(decode_reset(&bytes), Ok(Some(reg)) if reg.address == 0xcf9 && reg.value == 6);
    bytes[120..128].fill(0);
    let absent = matches!(decode_reset(&bytes), Ok(None));
    bytes[120..128].copy_from_slice(&0xcf9u64.to_le_bytes());
    bytes[117] = 16;
    let bad_width = matches!(decode_reset(&bytes), Err(AcpiError::UnsupportedReset));
    bytes[117] = 8;
    bytes[116] = 0;
    let bad_space = matches!(decode_reset(&bytes), Err(AcpiError::UnsupportedReset));
    bytes[116] = 1;
    bytes[118] = 1;
    let bad_offset = matches!(decode_reset(&bytes), Err(AcpiError::UnsupportedReset));
    let truncated = matches!(decode_reset(&bytes[..128]), Err(AcpiError::Truncated));
    let ok = valid && absent && bad_width && bad_space && bad_offset && truncated;
    crate::log_info!(
        "acpi-reset-synthetic: valid={} absent={} bad_width={} bad_space={} bad_offset={} truncated={} ⇒ {}",
        valid, absent, bad_width, bad_space, bad_offset, truncated, ok
    );
    ok
}

/// FADT 的 `PM1a_CNT_BLK` 有两条字段：偏移 64 的 32 位 legacy 端口与偏移 172 的
/// 12 字节 `X_PM1a_CNT_BLK` GAS（space/width/bit offset/access = 172..175，地址 176..184）。
/// 本片只认 GAS——legacy 字段没有访问宽度，按它写会把 16 位寄存器拆成两次字节写。
#[cfg(feature = "acpi-s5-probe")]
pub(crate) fn decode_pm1a_cnt(bytes: &[u8]) -> Result<Option<Pm1ControlRegister>, AcpiError> {
    if bytes.len() < 184 {
        return Err(AcpiError::Truncated);
    }
    let address = u64::from_le_bytes([
        bytes[176], bytes[177], bytes[178], bytes[179],
        bytes[180], bytes[181], bytes[182], bytes[183],
    ]);
    if address == 0 {
        return Ok(None);
    }
    let space = bytes[172];
    let width = bytes[173];
    let offset = bytes[174];
    let access = bytes[175];
    if space != 1 || width != 16 || offset != 0 || access > 3 || address > u16::MAX as u64 {
        return Err(AcpiError::UnsupportedPm1Cnt);
    }
    Ok(Some(Pm1ControlRegister { address: address as u16 }))
}

#[cfg(feature = "acpi-s5-probe")]
pub(crate) fn pm1a_cnt_self_test() -> bool {
    let mut bytes = [0u8; 184];
    bytes[172] = 1;
    bytes[173] = 16;
    bytes[174] = 0;
    bytes[175] = 3;
    bytes[176..184].copy_from_slice(&0x604u64.to_le_bytes());
    let valid = matches!(decode_pm1a_cnt(&bytes), Ok(Some(reg)) if reg.address == 0x604);
    bytes[176..184].fill(0);
    let absent = matches!(decode_pm1a_cnt(&bytes), Ok(None));
    bytes[176..184].copy_from_slice(&0x604u64.to_le_bytes());
    bytes[173] = 8;
    let bad_width = matches!(decode_pm1a_cnt(&bytes), Err(AcpiError::UnsupportedPm1Cnt));
    bytes[173] = 16;
    bytes[172] = 0;
    let bad_space = matches!(decode_pm1a_cnt(&bytes), Err(AcpiError::UnsupportedPm1Cnt));
    bytes[172] = 1;
    bytes[174] = 1;
    let bad_offset = matches!(decode_pm1a_cnt(&bytes), Err(AcpiError::UnsupportedPm1Cnt));
    bytes[174] = 0;
    let truncated = matches!(decode_pm1a_cnt(&bytes[..183]), Err(AcpiError::Truncated));
    let ok = valid && absent && bad_width && bad_space && bad_offset && truncated;
    crate::log_info!(
        "acpi-s5-synthetic: valid={} absent={} bad_width={} bad_space={} bad_offset={} truncated={} ⇒ {}",
        valid, absent, bad_width, bad_space, bad_offset, truncated, ok
    );
    ok
}

/// FADT 里 32 位 `DSDT` 的偏移（ACPI 1.0 起）。
pub const FADT_DSDT_OFF: usize = 40;
/// FADT 里 64 位 `X_DSDT` 的偏移（ACPI 2.0 起）；非 0 时优先于 32 位那一格。
pub const FADT_X_DSDT_OFF: usize = 140;

/// `_S5` 的 AML 编码：NameOp(`0x08`) + NameSeg(`_S5_`) + PackageOp(`0x12`)。
/// 名字段 4 字节定长，所以这条 6 字节模式不会跨进别的名字里（`_S5X` 那种写法不存在）。
pub const S5_PATTERN: [u8; 6] = [0x08, 0x5F, 0x53, 0x35, 0x5F, 0x12];

/// `_S5` 解析结果：`slp_typa` 就是写进 PM1a_CNT 的那 3 位（bit12..=14），`SLP_EN` 是 bit13 的写法之外的独立位。
#[derive(Debug, Clone, Copy)]
pub struct S5Info {
    pub slp_typa: u8,
    pub slp_typb: u8,
    /// 该名字段在 DSDT 里的偏移（取证用；不参与判断）
    pub offset: usize,
    /// 读到的 DSDT 表长（来自表头，已验过上限）
    pub len: usize,
}

/// 从 AML 的**名字段**找 `_S5`：全表必须恰好命中一处，然后紧跟一个 Package。
///
/// 三条拒绝，都是为了不在真机上猜：
/// 1. 一处都没有 ⇒ `S5Absent`（本片没有 `_S5` 就不该假装 S5 可用）；
/// 2. 多于一处 ⇒ `S5Ambiguous`（哪个生效要看作用域，本片不解释 AML 作用域）；
/// 3. Package 形状不对 ⇒ `BadS5Package`（arity 必须 4、四个元素必须都是整数，
///    与 QEMU `aml_package(4)` 和 ACPI 规范 §7.3.4.1 一致）。
pub fn find_s5(bytes: &[u8]) -> Result<S5Info, AcpiError> {
    let mut hits = [0usize; 4];
    let mut n = 0usize;
    let mut i = 0usize;
    while i + S5_PATTERN.len() <= bytes.len() {
        if bytes[i..i + S5_PATTERN.len()] == S5_PATTERN {
            if n == hits.len() {
                return Err(AcpiError::S5Ambiguous(n + 1));
            }
            hits[n] = i;
            n += 1;
            i += S5_PATTERN.len();
        } else {
            i += 1;
        }
    }
    match n {
        0 => Err(AcpiError::S5Absent),
        1 => parse_s5_package(bytes, hits[0] + S5_PATTERN.len(), hits[0], bytes.len()),
        _ => Err(AcpiError::S5Ambiguous(n)),
    }
}

/// Package 的编码：`PackageOp` 之后是 PkgLength（1/2/3/4 字节，前导位数决定），再是 NumElements。
/// 这里只接受 1 字节 PkgLength——`_S5` 的包体是 4 个整数，最长也就 20 字节，
/// 真机上出现 2 字节长度说明我们扫到的不是 `_S5`（宁可拒绝，也不按位猜）。
fn parse_s5_package(bytes: &[u8], after_op: usize, name_off: usize, table_len: usize) -> Result<S5Info, AcpiError> {
    if after_op >= bytes.len() {
        return Err(AcpiError::BadS5Package);
    }
    let pkg_len = bytes[after_op] as usize;
    if pkg_len & 0xC0 != 0 {
        return Err(AcpiError::BadS5Package);
    }
    let body = after_op + 1;
    if body >= bytes.len() || bytes[body] != 4 {
        return Err(AcpiError::BadS5Package);
    }
    let mut at = body + 1;
    let mut vals = [0u64; 4];
    for slot in vals.iter_mut() {
        let (v, next) = decode_integer(bytes, at).ok_or(AcpiError::BadS5Package)?;
        *slot = v;
        at = next;
    }
    if vals[0] > 7 || vals[1] > 7 {
        return Err(AcpiError::SlpTypeRange(vals[0].max(vals[1])));
    }
    Ok(S5Info {
        slp_typa: vals[0] as u8,
        slp_typb: vals[1] as u8,
        offset: name_off,
        len: table_len,
    })
}

/// AML 的整数前缀：`0x00` ZeroOp / `0x01` OneOp / `0xFF` OnesOp / `0x0A` Byte / `0x0B` Word /
/// `0x0C` DWord / `0x0E` QWord。返回 (值, 下一个字节位置)；不认识的字节返回 None（不猜）。
fn decode_integer(bytes: &[u8], at: usize) -> Option<(u64, usize)> {
    let op = *bytes.get(at)?;
    Some(match op {
        0x00 => (0, at + 1),
        0x01 => (1, at + 1),
        0xFF => (u64::MAX, at + 1),
        0x0A => (*bytes.get(at + 1)? as u64, at + 2),
        0x0B => (u16::from_le_bytes([*bytes.get(at + 1)?, *bytes.get(at + 2)?]) as u64, at + 3),
        0x0C => (
            u32::from_le_bytes([
                *bytes.get(at + 1)?,
                *bytes.get(at + 2)?,
                *bytes.get(at + 3)?,
                *bytes.get(at + 4)?,
            ]) as u64,
            at + 5,
        ),
        0x0E => {
            let mut b = [0u8; 8];
            for (k, slot) in b.iter_mut().enumerate() {
                *slot = *bytes.get(at + 1 + k)?;
            }
            (u64::from_le_bytes(b), at + 9)
        }
        _ => return None,
    })
}

/// ADR-309 的合成自测：七格，每一格对应 `find_s5` 的一条拒绝路径。
/// 给一段合成表算并写入校验和字节（偏移 9）：整表按字节相加后低 8 位必须为 0。
/// 这条只在自测里用——真表的校验和由固件负责，我们只**验**不**改**。
pub fn seal_checksum(table: &mut [u8]) {
    if table.len() < 10 {
        return;
    }
    table[9] = 0;
    let mut sum = 0u8;
    for b in table.iter() {
        sum = sum.wrapping_add(*b);
    }
    table[9] = 0u8.wrapping_sub(sum);
}

/// 纯函数版的「验表 + 找 `_S5`」：`dsdt_s5` 与自测共用它，所以自测证的就是真跑那条路。
///
/// 顺序是有意的：**先验整表校验和，再找 `_S5`**。反过来会在坏表上给出一个「看起来对」的
/// `SLP_TYPa`，而坏表里的任何字段都不值得信。
pub fn find_s5_in(bytes: &[u8]) -> Result<S5Info, AcpiError> {
    if bytes.len() < 36 || &bytes[0..4] != b"DSDT" {
        return Err(AcpiError::BadDsdt);
    }
    let len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if len < 36 || len > bytes.len() {
        return Err(AcpiError::BadDsdt);
    }
    let mut sum = 0u8;
    for b in &bytes[..len] {
        sum = sum.wrapping_add(*b);
    }
    if sum != 0 {
        return Err(AcpiError::DsdtChecksum(sum));
    }
    find_s5(&bytes[..len])
}

/// ADR-309 的合成自测：九格，每一格对应 `find_s5_in` 的一条拒绝路径。
///
/// 夹具是**带 36 字节真表头的整表**：`_S5` 落在偏移 36 之后，不和校验和字节（9）撞车。
/// 这一版之前 `_S5` 直接放在偏移 6，于是「校验和」那一格根本造不出来 —— 判据在空转。
pub fn dsdt_self_test() -> bool {
    fn table_with(pkg_body: &[u8], at: usize) -> [u8; 128] {
        let mut b = [0u8; 128];
        b[0..4].copy_from_slice(b"DSDT");
        let len = at + 8 + pkg_body.len();
        b[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        b[8] = 1; // Revision
        b[10..16].copy_from_slice(b"AURORA");
        b[16..24].copy_from_slice(b"SYNTHS5 ");
        b[24..28].copy_from_slice(&1u32.to_le_bytes());
        b[28..32].copy_from_slice(b"AUR0");
        b[32..36].copy_from_slice(&1u32.to_le_bytes());
        b[at..at + 6].copy_from_slice(&S5_PATTERN);
        b[at + 6] = (1 + pkg_body.len()) as u8;
        b[at + 7] = 4;
        b[at + 8..at + 8 + pkg_body.len()].copy_from_slice(pkg_body);
        seal_checksum(&mut b[..len]);
        b
    }
    // 4 个整数：Byte 0 / Byte 0 / Zero / Zero
    let good = table_with(&[0x0A, 0x00, 0x0A, 0x00, 0x00, 0x00], 36);
    let hit = matches!(find_s5_in(&good), Ok(info) if info.slp_typa == 0 && info.slp_typb == 0 && info.offset == 36);
    // 第九格：**校验和必须被验**。封好 → 通过；把 OEM 表 ID 改一个字节 → 必须报 DsdtChecksum。
    let mut tampered = good;
    tampered[16] ^= 0x01;
    let checksum = matches!(find_s5_in(&tampered), Err(AcpiError::DsdtChecksum(_)));
    // 没有 `_S5`：把好表里那 6 字节模式抹掉再封好——建造器总是写模式，所以这一格必须手动抹。
    let mut blank = good;
    blank[36..42].fill(0);
    seal_checksum(&mut blank[..50]);
    let absent = matches!(find_s5_in(&blank), Err(AcpiError::S5Absent));
    // 第二处模式必须落在声明长度之**内**，否则扫不到它，这一格就是空转。
    let mut twice = good;
    twice[44..50].copy_from_slice(&S5_PATTERN);
    seal_checksum(&mut twice[..50]);
    let ambiguous = matches!(find_s5_in(&twice), Err(AcpiError::S5Ambiguous(_)));
    // 截断点必须切进**包体**：声明长度 43 恰好到 NumElements 之前。
    let mut truncated = good;
    truncated[4..8].copy_from_slice(&43u32.to_le_bytes());
    seal_checksum(&mut truncated[..43]);
    let bad_len = matches!(find_s5_in(&truncated), Err(AcpiError::BadS5Package));
    let mut arity = good;
    arity[36 + 7] = 3;
    seal_checksum(&mut arity[..96]);
    let bad_arity = matches!(find_s5_in(&arity), Err(AcpiError::BadS5Package));
    let mut range = good;
    range[36 + 8] = 0x0A;
    range[36 + 9] = 0x08;
    seal_checksum(&mut range[..96]);
    let bad_range = matches!(find_s5_in(&range), Err(AcpiError::SlpTypeRange(8)));
    let mut junk = good;
    junk[36 + 8] = 0x5B;
    seal_checksum(&mut junk[..96]);
    let bad_op = matches!(find_s5_in(&junk), Err(AcpiError::BadS5Package));
    // 表头签名不对：连扫都不该扫
    let mut wrong_sig = good;
    wrong_sig[0] = b'X';
    let bad_sig = matches!(find_s5_in(&wrong_sig), Err(AcpiError::BadDsdt));
    let ok = hit && checksum && absent && ambiguous && bad_len && bad_arity && bad_range && bad_op && bad_sig;
    crate::log_info!(
        "dsdt-s5-synthetic: hit={} checksum={} absent={} ambiguous={} bad_len={} arity={} range={} bad_op={} sig={} ⇒ {}",
        hit, checksum, absent, ambiguous, bad_len, bad_arity, bad_range, bad_op, bad_sig, ok
    );
    ok
}
/// 读 DSDT：先取 FADT 的 `X_DSDT`（非 0 优先），再退回 32 位 `DSDT`；**整表校验和必须为 0**。
/// 长度取表头自己声明的 `Length`，上限 `DSDT_MAX_BYTES`（固件长度字段不可信）。
#[cfg(feature = "dsdt-s5-probe")]
pub fn dsdt_s5() -> Result<S5Info, AcpiError> {
    let Some(t) = (0..summary().map_or(0, |s| s.tables))
        .find_map(|i| table(i).filter(|t| t.matches(b"FACP")))
    else {
        return Err(AcpiError::NoRsdp);
    };
    let x = read_u64(t.va + FADT_X_DSDT_OFF as u64)?;
    let legacy = read_u32(t.va + FADT_DSDT_OFF as u64)?;
    let phys = if x != 0 { x } else { legacy as u64 };
    if phys == 0 {
        return Err(AcpiError::NoDsdt);
    }
    let va = phys_to_virt(phys);
    let mut head = [0u8; 36];
    read_bytes(va, &mut head)?;
    if &head[0..4] != b"DSDT" {
        return Err(AcpiError::BadDsdt);
    }
    let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    if len < 36 || len > DSDT_MAX_BYTES {
        return Err(AcpiError::BadDsdt);
    }
    // 整表校验和与 `_S5` 都在 `find_s5_in` 里：读出来以后走**同一条**纯函数路径，
    // 自测证的就是真跑这一条（否则自测只证了一份平行实现）。
    let mut sum = 0u8;
    let mut off = 0usize;
    while off < len {
        let n = core::cmp::min(64, len - off);
        let mut buf = [0u8; 64];
        read_bytes(va + off as u64, &mut buf[..n])?;
        for b in &buf[..n] {
            sum = sum.wrapping_add(*b);
        }
        off += n;
    }
    if sum != 0 {
        return Err(AcpiError::DsdtChecksum(sum));
    }
    // DSDT 通常几 KiB：按 256 字节分块扫，不一次性开整表缓冲（ADR-018/026 的堆纪律）。
    find_s5_stream(va, len)
}

/// `DSDT` 的读取上限：本机实测约 6 KiB；256 KiB 是"固件长度字段不可信"的防线。
#[cfg(feature = "dsdt-s5-probe")]
pub const DSDT_MAX_BYTES: usize = 256 * 1024;

/// 分块版的 `find_s5`：模式 6 字节可能跨块，所以每块保留前 5 字节的尾巴。
#[cfg(feature = "dsdt-s5-probe")]
fn find_s5_stream(va: u64, len: usize) -> Result<S5Info, AcpiError> {
    let mut hits = [0usize; 4];
    let mut n = 0usize;
    let mut carry = [0u8; 5];
    let mut carry_len = 0usize;
    let mut off = 0usize;
    while off < len {
        let chunk = core::cmp::min(256, len - off);
        let mut buf = [0u8; 256];
        read_bytes(va + off as u64, &mut buf[..chunk])?;
        let mut window = [0u8; 261];
        window[..carry_len].copy_from_slice(&carry[..carry_len]);
        window[carry_len..carry_len + chunk].copy_from_slice(&buf[..chunk]);
        let total = carry_len + chunk;
        let mut i = 0usize;
        while i + S5_PATTERN.len() <= total {
            if window[i..i + S5_PATTERN.len()] == S5_PATTERN {
                if n == hits.len() {
                    return Err(AcpiError::S5Ambiguous(n + 1));
                }
                hits[n] = off + i - carry_len;
                n += 1;
                i += S5_PATTERN.len();
            } else {
                i += 1;
            }
        }
        let keep = core::cmp::min(5, total);
        carry[..keep].copy_from_slice(&window[total - keep..total]);
        carry_len = keep;
        off += chunk;
    }
    match n {
        0 => Err(AcpiError::S5Absent),
        1 => {
            // 命中点可能落在上一块的尾巴里：从命中点起读最多 32 字节再解包。
            let mut body = [0u8; 32];
            let want = core::cmp::min(body.len(), len - hits[0]);
            read_bytes(va + hits[0] as u64, &mut body[..want])?;
            if want < S5_PATTERN.len() + 1 {
                return Err(AcpiError::BadS5Package);
            }
            parse_s5_package(&body, S5_PATTERN.len(), hits[0], len)
        }
        _ => Err(AcpiError::S5Ambiguous(n)),
    }
}
/// `IAPC_BOOT_ARCH` 在 ACPICA `struct acpi_table_fadt` 里的**字节**偏移（u16，ACPI 2.0 起）。
pub const FADT_BOOT_FLAGS_OFF: usize = 109;
/// `Flags` 的字节偏移（u32，ACPI 1.0 起）。
pub const FADT_FLAGS_OFF: usize = 112;
/// `Flags` 里 `HW_REDUCED` 的位号（ACPI 5.0 起）。
pub const FADT_HW_REDUCED_BIT: u32 = 20;

/// 纯解码：`IAPC_BOOT_ARCH`（u16）。`rev1` 的表这一格是保留位，`None` 不表示“读不到”。
pub fn decode_boot_flags(bytes: &[u8], revision: u8) -> Result<Option<u16>, AcpiError> {
    if revision < 2 {
        return Ok(None);
    }
    if bytes.len() < FADT_BOOT_FLAGS_OFF + 2 {
        return Err(AcpiError::Truncated);
    }
    Ok(Some(u16::from_le_bytes([
        bytes[FADT_BOOT_FLAGS_OFF],
        bytes[FADT_BOOT_FLAGS_OFF + 1],
    ])))
}

/// 纯解码：`Flags`（u32）里的 `HW_REDUCED` 位。
pub fn decode_hw_reduced(bytes: &[u8], revision: u8) -> Result<Option<bool>, AcpiError> {
    if revision < 2 {
        return Ok(None);
    }
    if bytes.len() < FADT_FLAGS_OFF + 4 {
        return Err(AcpiError::Truncated);
    }
    let flags = u32::from_le_bytes([
        bytes[FADT_FLAGS_OFF],
        bytes[FADT_FLAGS_OFF + 1],
        bytes[FADT_FLAGS_OFF + 2],
        bytes[FADT_FLAGS_OFF + 3],
    ]);
    Ok(Some(flags & (1 << FADT_HW_REDUCED_BIT) != 0))
}

/// ADR-308 的合成自测：七格必须**各自**能分辨，少一格就等于判据在空转。
/// 1. 正确布局读得出 `boot_flags`/`hw_reduced`；
/// 2. 偏移 96 的 C2/C3 延迟（0x0FFF0FFF）**不许**被当成 boot_flags；
/// 3. 108 的 `Century`（0x32）与 112 的 flags 只隔 3 字节，改 108 必须改变结论；
/// 4. `HW_REDUCED` 是 bit20 不是 bit19：只置 bit19 时结论必须是 `false`；
/// 5. `boot_flags` 是 u16 不是 u8：高字节（bit8=NO_CMOS_RTC）必须读得出来；
/// 6. 短表必须 `Truncated`，不许静默给出 `false`。
pub fn fadt_self_test() -> bool {
    let mut bytes = [0u8; 116];
    bytes[FADT_BOOT_FLAGS_OFF] = 0x02;
    bytes[FADT_BOOT_FLAGS_OFF + 1] = 0x01;
    bytes[FADT_FLAGS_OFF + 2] = 0x10; // bit20
    let ok_boot = matches!(decode_boot_flags(&bytes, 3), Ok(Some(0x0102)));
    let ok_red = matches!(decode_hw_reduced(&bytes, 3), Ok(Some(true)));
    let mut latency = bytes;
    latency[96..100].copy_from_slice(&0x0FFF_0FFFu32.to_le_bytes());
    let latency_ignored = matches!(decode_boot_flags(&latency, 3), Ok(Some(0x0102)));
    let mut moved = bytes;
    moved[108] = 0x32;
    let century_not_flags = matches!(decode_hw_reduced(&moved, 3), Ok(Some(true)));
    let mut bit19 = bytes;
    bit19[FADT_FLAGS_OFF + 2] = 0x08; // bit19 only
    let bit_number = matches!(decode_hw_reduced(&bit19, 3), Ok(Some(false)));
    let wide = matches!(decode_boot_flags(&bytes, 3), Ok(Some(v)) if v & 0x0100 != 0);
    let short = matches!(decode_boot_flags(&bytes[..110], 3), Err(AcpiError::Truncated))
        && matches!(decode_hw_reduced(&bytes[..115], 3), Err(AcpiError::Truncated));
    let ok = ok_boot && ok_red && latency_ignored && century_not_flags && bit_number && wide && short;
    crate::log_info!(
        "acpi-fadt-synthetic: boot={} hw_reduced={} latency_ignored={} century_not_flags={} bit20={} u16={} truncated={} ⇒ {}",
        ok_boot, ok_red, latency_ignored, century_not_flags, bit_number, wide, short, ok
    );
    ok
}

/// FADT：取固定布局字段；可选 reset 的缺失/不支持单独记录，不使整表解析失败。
fn parse_fadt(t: &TableRef) -> Result<Fadt, AcpiError> {
    let mut head = [0u8; FADT_FLAGS_OFF + 4];
    let head_len = core::cmp::min(t.length, head.len());
    read_bytes(t.va, &mut head[..head_len])?;
    let boot_flags = decode_boot_flags(&head[..head_len], t.revision).ok().flatten();
    let hw_reduced = decode_hw_reduced(&head[..head_len], t.revision).ok().flatten();
    let mut fadt = Fadt {
        revision: t.revision,
        length: t.length,
        boot_flags,
        hw_reduced,
        #[cfg(feature = "acpi-reset-probe")]
        reset: None,
        #[cfg(feature = "acpi-reset-probe")]
        reset_error: None,
        #[cfg(feature = "acpi-s5-probe")]
        pm1a_cnt: None,
        #[cfg(feature = "acpi-s5-probe")]
        pm1a_cnt_error: None,
        #[cfg(feature = "rtc-epoch-probe")]
        century: 0,
    };
    #[cfg(feature = "rtc-epoch-probe")]
    {
        // `Century` 紧贴 `IAPC_BOOT_ARCH` 之前，且 ACPICA 在这两者之间留了 3 字节
        // `reserved[3]`（ACPICA `struct acpi_table_fadt` 的布局）。所以 108 只放得下 1 字节，
        // 109 起的 u16 才是 boot flags —— 见 ADR-308。
        fadt.century = if t.length >= FADT_BOOT_FLAGS_OFF { read_u8(t.va + 108)? } else { 0 };
    }
    #[cfg(feature = "acpi-reset-probe")]
    {
        let (reset, reset_error) = if t.length >= 129 {
            let mut bytes = [0u8; 129];
            read_bytes(t.va, &mut bytes)?;
            match decode_reset(&bytes) {
                Ok(reset) => (reset, None),
                Err(error) => (None, Some(error)),
            }
        } else {
            (None, Some(AcpiError::Truncated))
        };
        fadt.reset = reset;
        fadt.reset_error = reset_error;
    }
    #[cfg(feature = "acpi-s5-probe")]
    {
        let (pm1a_cnt, pm1a_cnt_error) = if t.length >= 184 {
            let mut bytes = [0u8; 184];
            read_bytes(t.va, &mut bytes)?;
            match decode_pm1a_cnt(&bytes) {
                Ok(register) => (register, None),
                Err(error) => (None, Some(error)),
            }
        } else {
            (None, Some(AcpiError::Truncated))
        };
        fadt.pm1a_cnt = pm1a_cnt;
        fadt.pm1a_cnt_error = pm1a_cnt_error;
    }
    Ok(fadt)
}

/// MCFG 表头之后：保留 8 字节（36..44），然后每条 16 字节
/// `base(u64) / segment(u16) / start_bus(u16) / end_bus(u16) / reserved(u32)`。
pub const MCFG_RECORD_BYTES: usize = 16;
/// 第一条记录里各字段的字节偏移（表头 36 + 保留 8 = 44 起）。
pub const MCFG_BASE_OFF: usize = 44;
pub const MCFG_SEGMENT_OFF: usize = 52;
/// `StartBusNumber` 是**一个字节**（ACPICA `acpi_mcfg_allocation`），不是 u16。
pub const MCFG_START_BUS_OFF: usize = 54;
/// `EndBusNumber` 同样是一个字节，紧跟其后。
pub const MCFG_END_BUS_OFF: usize = 55;
pub const MCFG_RESERVED_OFF: usize = 56;

/// 纯函数：解析**第一条** MCFG 记录。
///
/// ADR-310 之前这里把 `start_bus` 当成 `end_bus` 返回（`Ok((base, bus, bus))`），
/// 于是「窗口到哪条总线为止」这个问题从来没被问过：本机 QEMU 声明 `0..=255`，
/// 内核却只映射了 1 条总线的窗口。本机 `bus=0..0` 看起来完全正常，是因为
/// 这个错误**恰好和单总线机的正确值相同** —— 只有多总线机器才会暴露。
///
/// 三条拒绝：长度必须正好覆盖整数条记录、`Reserved` 必须为 0、总线区间必须 `start <= end <= 255`。
pub fn decode_mcfg(bytes: &[u8]) -> Result<(u64, u16, u16), AcpiError> {
    if bytes.len() < 36 + 8 + MCFG_RECORD_BYTES {
        return Err(AcpiError::Truncated);
    }
    let len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if len < 36 + 8 + MCFG_RECORD_BYTES || len > bytes.len() {
        return Err(AcpiError::Truncated);
    }
    let rest = len - 44;
    if rest % MCFG_RECORD_BYTES != 0 {
        return Err(AcpiError::BadMcfgLength);
    }
    let base = u64::from_le_bytes([
        bytes[MCFG_BASE_OFF], bytes[MCFG_BASE_OFF + 1],
        bytes[MCFG_BASE_OFF + 2], bytes[MCFG_BASE_OFF + 3],
        bytes[MCFG_BASE_OFF + 4], bytes[MCFG_BASE_OFF + 5],
        bytes[MCFG_BASE_OFF + 6], bytes[MCFG_BASE_OFF + 7],
    ]);
    let start = bytes[MCFG_START_BUS_OFF] as u16;
    let end = bytes[MCFG_END_BUS_OFF] as u16;
    let reserved = u32::from_le_bytes([
        bytes[MCFG_RESERVED_OFF], bytes[MCFG_RESERVED_OFF + 1],
        bytes[MCFG_RESERVED_OFF + 2], bytes[MCFG_RESERVED_OFF + 3],
    ]);
    if reserved != 0 {
        return Err(AcpiError::BadMcfgReserved);
    }
    if end < start {
        return Err(AcpiError::McfgBusRange(start, end));
    }
    if end > 255 {
        return Err(AcpiError::McfgBusTooHigh(end));
    }
    Ok((base, start, end))
}

/// ADR-310 的合成自测：五格。
pub fn mcfg_self_test() -> bool {
    fn table(start: u16, end: u16, reserved: u32, extra: usize) -> [u8; 128] {
        let mut b = [0u8; 128];
        b[0..4].copy_from_slice(b"MCFG");
        let len = 44 + MCFG_RECORD_BYTES + extra;
        b[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        b[8] = 1;
        b[36..40].copy_from_slice(b"AUR0");
        b[MCFG_BASE_OFF..MCFG_BASE_OFF + 8].copy_from_slice(&0xE000_0000u64.to_le_bytes());
        b[MCFG_START_BUS_OFF] = start as u8;
        b[MCFG_END_BUS_OFF] = end as u8;
        b[MCFG_RESERVED_OFF..MCFG_RESERVED_OFF + 4].copy_from_slice(&reserved.to_le_bytes());
        b
    }
    let good = table(0, 255, 0, 0);
    let ok = matches!(decode_mcfg(&good), Ok((0xE000_0000, 0, 255)));
    let inverted = matches!(decode_mcfg(&table(200, 100, 0, 0)), Err(AcpiError::McfgBusRange(200, 100)));
    // 总线号只有 8 位：0xFF 必须合法，且解析出来的值就是 255。
    let top = matches!(decode_mcfg(&table(0, 255, 0, 0)), Ok((0xE000_0000, 0, 255)));
    let too_high = !matches!(decode_mcfg(&table(0, 255, 0, 0)), Err(AcpiError::McfgBusTooHigh(_)));
    let reserved = matches!(decode_mcfg(&table(0, 255, 1, 0)), Err(AcpiError::BadMcfgReserved));
    let bad_len = matches!(decode_mcfg(&table(0, 255, 0, 8)), Err(AcpiError::BadMcfgLength));
    // 第六格：总线号是 **u8** 不是 u16。
    // 本机 QEMU 的 end=0xFF、reserved=0，所以按 u16 读出来也是 255——这个错在 QEMU 上不可见。要让它可见，得让两读法给出不同的结论。
    // end=0x7F 且 reserved[0]=1：正确代码应该先报 BadMcfgReserved；
    // 而按 u16 读时 end 会变成 0x017F=383，报的是 McfgBusTooHigh。
    let wide_end = matches!(decode_mcfg(&table(0, 0x7F, 1, 0)), Err(AcpiError::BadMcfgReserved));
    // 第七格（2026-12-04）：**2 段表必须被接受，且解析出的是第一条记录**。
    //
    // 为什么要有这一格：`KNOWN-LIMITATIONS.md` §3.2 曾写"多主桥机器会被拒绝"，
    // 而代码实际是"接受但只看第一条"。文档纠正之后必须有一条机器判据钉住这个事实；
    // 否则下次谁把 `decode_mcfg` 改成"多段一律拒绝"，文档就又变成对的了 ——
    // 「文档与代码各自漂移、互相背书」正是本仓库记过多次的坑。
    //
    // 造法：`table(.., extra = 16)` 的 len 就是 `44 + 2×16 = 76`（两条记录），
    // 第二条初始全零；把它改成**不同**的 base/bus，于是"解析出的是哪一条"可判。
    let mut two = table(0, 3, 0, MCFG_RECORD_BYTES);
    let off = MCFG_RECORD_BYTES;
    two[MCFG_BASE_OFF + off..MCFG_BASE_OFF + off + 8].copy_from_slice(&0xE100_0000u64.to_le_bytes());
    two[MCFG_START_BUS_OFF + off] = 0x40;
    two[MCFG_END_BUS_OFF + off] = 0x7F;
    let multi = matches!(
        decode_mcfg(&two[..44 + 2 * MCFG_RECORD_BYTES]),
        Ok((0xE000_0000, 0, 3))
    );
    let self_ok = ok && top && inverted && too_high && reserved && bad_len && wide_end && multi;
    crate::log_info!(
        "acpi-mcfg-synthetic: ok={} top={} inverted={} too_high={} reserved={} bad_len={} wide_end={} 多段首条={} ⇒ {}",
        ok, top, inverted, too_high, reserved, bad_len, wide_end, multi, self_ok
    );
    self_ok
}

/// 读真 MCFG：表长从表头取，整表读进栈上 128 字节（本机 60 字节）。
///
/// **多段表的真实行为（2026-12-04 按代码复算，不是印象）**：`60..=128` 字节这道的闸之外，
/// 还有 `(len-44) % 16 == 0` 的整齐性检查。结果是 **2~5 段（表长 76~124）被接受**，
/// 但 `decode_mcfg` 只读第一条记录 ⇒ 这类机器**能启动、只看得见第一个 host bridge**，
/// 而不是起不来。6 段以上（>=140 字节）才拒启，原因是 `Truncated`（超这个栈缓冲），
/// **不是** `BadMcfgLength` —— 后者只在 `(len-44) % 16 != 0` 时触发，合规表永远满足。
/// 旧注释写的是"多段表会被 `BadMcfgLength` 拒绝"，两句都错，见 ADR-310 补记。
fn parse_mcfg(t: &TableRef) -> Result<(u64, u16, u16), AcpiError> {
    if t.length < 60 || t.length > 128 {
        return Err(AcpiError::Truncated);
    }
    let mut bytes = [0u8; 128];
    read_bytes(t.va, &mut bytes[..t.length])?;
    decode_mcfg(&bytes[..t.length])
}

/// 供用例与日志逐张复核的登记表。
///
/// 为什么要留这份数组而不是只留派生字段：校验和的"量具自检"（见
/// `checksum_with_byte_flipped`）必须作用在**一张真表**上，而用例还要能在
/// "固件给了 20 张表、我只认得 4 张"的情况下把签名列出来——只留派生字段就说不清
/// 剩下那 16 张是什么。
#[repr(C, align(64))]
struct RefsCell(UnsafeCell<[Option<TableRef>; MAX_TABLES]>);
// SAFETY: 与 mm::State 同一条前提（单核 + IF=0，init 一次、之后只读）
unsafe impl Sync for RefsCell {}
static REFS: RefsCell = RefsCell(UnsafeCell::new([None; MAX_TABLES]));

pub fn table(i: usize) -> Option<TableRef> {
    let n = summary().map(|s| s.tables).unwrap_or(0);
    if i >= n {
        return None;
    }
    // SAFETY: 见 RefsCell；n 由已置位的 Summary 给出，读的是 init 期间写满的槽位
    unsafe { (*REFS.0.get())[i] }
}

/// 4 字节签名按大端打包成 u32：日志里 `APIC` 打成 `0x41504943`，肉眼可对照规范。
/// 不打印 &str，因为本内核唯一的日志通道是 115200 波特按字节忙等的串口，
/// 为一条签名再走一遍字符串化不值得（而且 `check-nofloat` 之外我们还盯着字节数）。
pub fn sig_be(t: TableRef) -> u32 {
    u32::from_be_bytes(t.signature)
}
