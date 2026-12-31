//! Aurora OS 内核 · 第一条垂直切片（手册 §14 的 M1）
//!
//! 链路：Limine 进入 -> 串口自检 -> 校验启动信息 -> 自建 GDT/IDT/TSS ->
//! 受控 #PF 并异常返回 -> 跑 `.ktests` 表 -> 用 isa-debug-exit 的退出码交付判定。
//!
//! 这一条切片同时验掉文档里六个“写了但没测过”的假设：
//! base revision 协商、HHDM 偏移不可硬编码、RSDP 的地址语义（rev4+ 虚拟 / rev3 物理）、
//! 异常栈与 CR2 取值时机、`.ktests` 段注册、以及退出码判定契约本身。

#![no_std]
#![no_main]
// 内核同时带百余个 cargo feature 档；默认档只引用其中一条路径，其余档的 API/常量/方法
// 在本档都是“死代码”。逐项 #[cfg] 或 #[allow] 在这么多组合下不现实，按 Linux 内核对
// Rust lint 的指南（多配置时 expect 不适用、allow(dead_code) 可接受）在 crate 根统一放行。
#![allow(dead_code)]

extern crate alloc;

#[cfg(feature = "fault-heap-oom")]
use alloc::vec::Vec;

use crate::once::Once;
use crate::scratch::Scratch;

#[global_allocator]
static GLOBAL: heap::AuroraGlobal = heap::AuroraGlobal;

// ---------------------------------------------------------------- 模块树（按域分层）
//
// 顶层只剩 16 个域 + `main` 自己。每个域一个文件夹、一个 `mod.rs` 汇总。
// 域名与 `docs/architecture/module-interfaces.toml` 的 18 个逻辑模块是**两套名字**：
// 逻辑模块是架构登记（`driver`/`storage`/`diagnostics`…），域是物理目录分组；
// 两者都保留，因为登记表冻结的是依赖边与 SCC，改名会让整张基线失效。
// 域本身**无条件声明**，门控在各自的 `mod.rs` 里逐成员做——这与重构前
// 「每个文件各自 cfg」的粒度完全一致。若在域上开门控、成员上再开一次，
// 下面那批 `pub(crate) use` 就会指向不存在的模块（实测：默认档 E0432 ×3）。
mod arch;
mod boot;
mod bus;
mod capability;
mod diag;
#[cfg(feature = "kdump")]
mod capture;
mod display;
mod driver;
/// ADR-861：启动期动态表框架提升为 crate 根环外叶模块（once/percpu/scratch 同律）。
mod dyntable;
mod filesystem;
mod input;
mod instructions;
mod irq;
mod ktests;
mod memory;
mod network;
/// ADR-760 第六片：Once<T> 独立成顶层模块（不进 sync，否则 pci->sync 会加胖 SCC）。
mod once;
mod percpu;
mod port;
#[cfg(feature = "block-notify")]
pub(crate) mod notify_broker;
mod resource;
mod scratch;
mod sched;
mod security;
mod sync;
mod sysctl;
mod taskmon;
/// ADR-890：/proc /dev 合成命名空间内容层（顶层环外叶模块，taskmon 先例；默认关）。
#[cfg(feature = "proc-dev")]
mod proc_dev;
mod testing;
mod time;
#[cfg(any(feature = "aurorafs", feature = "tuf-chain-gate"))]
mod update_gate;

// ---------------------------------------------------------------- 旧路径重导出
//
// 目的只有一个：让 `crate::mm::`、`crate::virtio::`、`crate::serial::` 这些既有的
// 绝对路径继续可用。**不改语义、不改可见性**（全部 `pub(crate)`，与原来 `mod x;`
// 在 crate 内的可见范围一致）。
//
// 文件夹名与本文件撞名的（`sched`/`sync`/`irq`/`driver`/`filesystem`/`arch`），
// 成员直接成为 `mod.rs`，`crate::X::` 天然成立，这里不重复导出。
pub(crate) use boot::boot_guard;
pub(crate) use boot::limine;

// `hooks` 是 arch↔sched 的回调表（ADR-040）。物理上在 `arch/`，逻辑上被
// arch 与 sched 两边引用，所以从 crate 根重导出，保持 `crate::hooks::` 可用。
pub(crate) use arch::hooks;

pub(crate) use bus::acpi;
pub(crate) use bus::hw;
pub(crate) use bus::pci;

pub(crate) use diag::crash;
pub(crate) use diag::exit;
pub(crate) use diag::serial;
pub(crate) use diag::state_store;
pub(crate) use diag::watchdog;

#[cfg(feature = "framebuffer")]
pub(crate) use display::fbcon;
#[cfg(feature = "framebuffer")]
pub(crate) use display::frame;

pub(crate) use driver::ahci;
pub(crate) use driver::virtio;
// NVMe 走 `crate::nvme::` 这条路径（`vfs.rs` 的适配器用它），
// 所以单独重导出而不是挂到 `driver::` 下。
#[cfg(feature = "nvme")]
pub(crate) use driver::nvme;

#[cfg(feature = "ps2-kbd")]
pub(crate) use input::kbd;
#[cfg(feature = "ps2-mouse")]
pub(crate) use input::mouse;

pub(crate) use memory::heap;
pub(crate) use memory::mm;
// `sysinfo` 的调用者是 46 号系统调用的产品路径；默认档里那条路径不编，
// 所以这里在默认档无人引用。重导出是**结构需要**（保持 `crate::sysinfo::` 可用），
// 不是死代码，用 allow 标出来而不是删掉。
#[allow(unused_imports)]
pub(crate) use memory::sysinfo;
pub(crate) use memory::vmo;

pub(crate) use sched::elf;
pub(crate) use sched::proc;
pub(crate) use sched::user;

// `cred` 的调用者只在 `a3-*` / `handles` 档（建凭据与授权判定）。
// 与 `sysinfo` 同一条理由：保持 `crate::cred::` 可用，不因某一档没人调就删重导出。
#[allow(unused_imports)]
pub(crate) use security::cred;
#[cfg(feature = "handles")]
pub(crate) use capability::handle;
pub(crate) use security::sign;


pub(crate) use time::clock;
pub(crate) use time::tsc;

pub(crate) use testing::ktest;

// T0.1：跨文件引用保持 `crate::HELLO_ELF` / `crate::P7_CALLS` / `crate::drain_reap` 可用。
#[allow(unused_imports)] // 调用点在 handles 档（capability/handle.rs）；默认档没人引用
pub(crate) use ktests::common::{HELLO_ELF, P7_CALLS, drain_reap};
#[cfg(feature = "fat32-probe")]
pub(crate) use ktests::storage::fs::{FAT_PORT_A, FAT_PORT_B};

use crate::arch::x86_64::{apic, cpu, cpuid, smp, trap};
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicU64, Ordering};

/// 供 #PF 探针使用的地址，运行期算出来并**验证过确实未映射**
pub(crate) static PROBE_ADDR: AtomicU64 = AtomicU64::new(0);

/// 多处理器响应的快照。换页表之后响应结构就在 bootloader 可回收内存里，
/// 那些帧随时可能被我们自己分配走，所以**必须在切换前拷出来**（与 memmap 同一条理由）。
///
/// ADR-760 第二十五片：原来是 `MpCell(UnsafeCell<MpSlot>)` + `unsafe impl Sync` + 读/写各一。
/// 形状是"启动期写一次、之后只读"，正是 `Once`；`Mp` 全部是标量与定长数组
/// （`cpu_ptrs` 特意存成 `[u64; N]` 而不是指针数组，见它的注释），所以 `Mp: Send + Sync`
/// 成立，不需要退成"只快照几个数值字段"。
static MP_SNAP: Once<limine::Mp> = Once::new();

#[inline]
fn mp_store(m: limine::Mp) {
    // 唯一调用点是 kmain 里的 `if let Some(m) = info.mp`，所以这个分支不可达。
    // 与 `MpCell` 的差别只有一处：原来第二次写会静默覆盖，现在会当场报错。
    if MP_SNAP.init(m).is_err() {
        crate::log_fatal!("limine: MP 快照被写了第二次");
        exit::boot_invalid("mp snapshot written twice");
    }
}

/// 返回启动时快照的多处理器信息（换页表前已拷出）；未初始化时为 `None`。
pub fn mp_snapshot() -> Option<limine::Mp> {
    MP_SNAP.get().copied()
}

/// 切换页表前落下来的 RSDP 虚地址（0 表示 bootloader 没给）。
/// 不能等切换后再读启动信息：它位于可回收内存，帧被分配走之后就是别人的数据。
pub(crate) static RSDP_VA: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "s2-initrd")]
static INITRD_PHYS: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "s2-initrd")]
static INITRD_SIZE: AtomicU64 = AtomicU64::new(0);

#[panic_handler]
fn on_panic(info: &PanicInfo) -> ! {
    // panic=abort（ADR-005）：这里是终点，不是可恢复错误。
    // 只打印位置：PanicInfo::message() 返回 PanicMessage，在 no_std 下没有可移植的
    // payload 读法，凭空包一层 Display 只会打出骗人的内容。
    // A2 接线调参期临时扩展：在既有前缀后追加行号（前缀不动，既有判据匹配不受影响；
    // 落地稳定后是否保留由判定行口径定）。
    if let Some(l) = info.location() {
        crate::log_fatal!("kernel panic at {}:{}", l.file(), l.line());
    } else {
        crate::log_fatal!("kernel panic at <unknown location>");
    }
    exit::finish(exit::Code::ExceptionFatal)
}

/// 异常里判定为致命的出口：打印现场后给独立退出码（ExceptionFatal=39）。
pub fn exit_fatal_from_exception(frame: &trap::TrapFrame) -> ! {
    #[cfg(feature = "kdump")]
    {
        let site = crash::Site {
            vector: frame.vector as u32,
            error_code: frame.error_code as u32,
            cr2: frame.cr2,
            rip: frame.rip,
            rsp: frame.rsp,
            rbp: frame.rbp,
        };
        let cpu = cpu::self_slot();
        trap::p3_record_fatal(cpu, tsc::now().wrapping_sub(trap::entry_tsc_of(cpu)));
        serial::unlock_for_halt();
        // SAFETY: 异常帧来自当前 ISR，capture 栈与快照已初始化；入口不再返回普通 ISR。
        unsafe { capture::enter_capture(&site, frame) };
    }
    #[cfg(not(feature = "kdump"))]
    {
    // 无锁现场记录的第一格：**在任何串口写、任何块设备写之前**。抓到的那次挂死 RIP
    // 落在 `dump_site` 里而串口上没有 `[fatal]`——那一行有没有出去从此不再是唯一证据。
    crash::mark_fatal(
        crash::STAGE_FATAL_ENTER,
        0,
        Some(crash::Site {
            vector: frame.vector as u32,
            error_code: frame.error_code as u32,
            cr2: frame.cr2,
            rip: frame.rip,
            rsp: frame.rsp,
            rbp: frame.rbp,
        }),
    );
    // P3 的第二条路径：**在打现场之前**取时间。dump_frame 要吐几百字节，而串口是按字节
    // 忙等的，把它算进"终止路径延迟"就等于让日志长度冒充处置成本。
    // 也就是说这里量的是"判定到可以停机"，崩溃现场打印的成本另有一条字节数可以换算。
    // 槽位在这里读一次是允许的：这条路径马上就要停机，不在任何被测区间之内。
    let cpu = cpu::self_slot();
    let cost = tsc::now().wrapping_sub(trap::entry_tsc_of(cpu));
    trap::p3_record_fatal(cpu, cost);
    trap::dump_frame(frame);
    crash::dump_site(
        crash::Site {
            vector: frame.vector as u32,
            error_code: frame.error_code as u32,
            cr2: frame.cr2,
            rip: frame.rip,
            rsp: frame.rsp,
            rbp: frame.rbp,
        },
        cpu,
    )
    .ok();
    exit::finish(exit::Code::ExceptionFatal)
    }
}

/// 内核入口。Limine 在完成长模式、分页、higher-half 映射后直接跳到这里，
/// 交接状态由协议规定（IF=0、IDT 未定义、FS/GS base=0、栈 ≥64KiB）。
#[no_mangle]
pub extern "C" fn kmain() -> ! {
    // ---- Stage0：串口。先自证能收发，否则后面每条“成功”日志都是假证据
    serial::init();
    if !serial::is_ready() {
        // 默认/测试档：串口是判定证据通道，哑了必须用独立退出码拒启。
        // live-iso 产品档：VMware 默认虚拟机与真机可以没有 COM1，继续走帧缓冲控制台。
        #[cfg(not(feature = "live-iso"))]
        exit::finish(exit::Code::BootInvalid);
        #[cfg(feature = "live-iso")]
        crate::log_warn!("serial: 回环自检失败（无 COM1）⇒ 仅帧缓冲控制台继续启动");
    }
    crate::log_info!("boot-ok: aurora stage0 serial up (com1 0x3f8)");
    #[cfg(feature = "kdump-early-panic")]
    {
        crate::log_fatal!("kdump-early-panic: capture 入口安装前触发");
        exit::finish(exit::Code::ExceptionFatal);
    }
    // B3（ADR-137）：uptime 的启动锚点。放在 stage0 自证之后：再早就可能在
    // 串口失败退出的路径上白记一次，再晚就把 bootloader 那段算漏了。
    clock::record_boot(tsc::now());
    tsc::stage("serial");

    // ---- Stage1：校验启动信息
    if !limine::BASE_REVISION.is_supported() {
        exit::boot_invalid("bootloader rejected requested base revision 5");
    }
    match limine::BASE_REVISION.negotiated() {
        Some(v) => crate::log_info!("limine: negotiated base revision = {}", v),
        None => crate::log_warn!("limine: base revision tag not rewritten (impl is pre-rev3 behaviour)"),
    }

    let Some(info) = limine::collect() else {
        exit::boot_invalid("missing HHDM or memory map response");
    };
    crate::log_info!("hhdm offset = {:#x}", info.hhdm_offset);
    crate::log_info!("memmap entries = {}", info.mmap_entries.len());
    match info.bootloader_name {
        Some(n) => crate::log_info!("bootloader = {}", n),
        None => crate::log_warn!("bootloader did not provide its name/version"),
    }

    let feats = cpuid::detect();
    if let Some(missing) = feats.missing_required() {
        // 必需项缺失就拒绝启动（§5.1），并给独立退出码，不与“测试失败”混在一起
        crate::log_fatal!("required CPU feature missing: {}", missing);
        exit::finish(exit::Code::BootInvalid);
    }
    crate::log_info!("cpu: nx={} smep={} smap={} pcid={} x2apic={} xsave={} rdrand={} tsc_inv={}", feats.nx, feats.smep, feats.smap, feats.pcid, feats.x2apic, feats.xsave, feats.rdrand, feats.tsc_inv);
    crate::log_info!("cpu: hypervisor={} kvm={} kvm_clock={} signature={:?}", feats.hypervisor, feats.kvm, feats.kvm_clock, feats.hypervisor_signature);
    crate::log_info!("tsc: rdtscp_available={}", tsc::rdtscp_available());
    // **ADR-346 WP-1a**：按 CPUID 的结果初始化 FPU 上下文管理。
    //
    // 三件事在这里一次做完（**不硬编码任何掩码**）：
    //   ① 设 `CR4.OSXSAVE`；② 写 `XCR0 = CPUID.(0Dh,0).EAX:EDX`；③ 记下区大小 `CPUID.(0Dh,0).EBX`。
    //
    // 失败**不阻止启动**：没有 XSAVE 的机器照样跑（用户任务拿不到 FPU 状态，
    // `fpu::available()` 为假，换人点跳过）。但**要明确报出来** —— "静默没有 FPU"
    // 会让"用户程序用 SSE 时错数"变成一条查不出的悬案。
    match crate::arch::x86_64::fpu::init() {
        Ok(()) => crate::log_info!(
            "fpu: 可用 区字节={} XCR0合法={:#x}",
            crate::arch::x86_64::fpu::size_bytes(),
            crate::arch::x86_64::fpu::xcr0_valid()
        ),
        Err(e) => crate::log_info!("fpu: 不可用 {:?}（用户任务不会有 FPU 状态）", e),
    }
    tsc::stage("bootinfo+cpu");

    // ---- Stage2：自己的 GDT/TSS/IDT。协议保证交接时 IDT 状态未定义、FS/GS base = 0，
    // 所以这一步不做，任何异常都是三重故障。
    trap::init_cpu_tables(cpu::BSP_SLOT);
    crate::log_info!("cpu tables: gdt/idt/tss loaded for bsp slot 0, 256 gates installed");
    tsc::stage("idt");

    // ---- Stage2：页表接管（M2）。这一步**不返回**：它换栈后尾跳进 after_switch。
    // 因此凡是在切换之后还要用的启动信息，都必须先落到静态量里——`info` 住在旧栈上，
    // 切换后它就是悬垂引用；而 memmap 原始结构位于可回收内存，一旦该帧被分配走也会被复用。
    RSDP_VA.store(info.rsdp.unwrap_or(0), Ordering::Relaxed);
    // MP 必须在 take_over 之前读并拷出来：见 MP_SNAP 的注释
    if let Some(m) = info.mp {
        crate::log_info!(
            "limine: mp present cpus={} bsp_lapic={} x2apic={} all_goto_null={} ids={:?}",
            m.cpu_count, m.bsp_lapic_id, m.x2apic_enabled, m.all_goto_null, &m.lapic_ids[..m.n]
        );
        mp_store(m);
    } else {
        crate::log_warn!("limine: MP request not supported (no response) -- M3b cannot start APs from this boot");
    }
    #[cfg(feature = "s2-initrd")]
    if let Some(m) = info.initrd {
        INITRD_PHYS.store(m.phys, Ordering::Release);
        INITRD_SIZE.store(m.size as u64, Ordering::Release);
    }
    if let Err(e) = mm::take_over(&info, after_switch, 0) {
        // boot_invalid 是 -> !，原因必须先打出来
        crate::log_fatal!("mm::take_over failed: {:?}", e);
        exit::boot_invalid("mm take_over failed");
    }
    unreachable!()
}

/// 页表切换完成后运行在自己的栈上。`_` 是续体参数，留着以便将来传启动句柄。
///
/// 本函数本身没动；**换到带 guard page 的启动栈**插在 `stage_memory()` 之后
/// （ADR-760 第三十四片），理由见那一行上方的注释。
extern "C" fn after_switch(_: usize) -> ! {
    // ADR-040：先把调度器实现装进 arch 的回调表，早于 AP 释放与任何定时器窗口。
    sched::install_arch_hooks();
    // P4b：等待队列的回调表（ADR-053 的反转），与 arch hooks 同一时机装好
    sched::install_wait_ops();
    #[cfg(feature = "handles")]
    sched::install_proc_of();
    sched::install_as_of_task();
    // **MAC 解析的注入点**（ADR-204）：`network` 不能依赖 `sched`，
    // 但重传发段要查 ARP 表。与上面三条同一个模式 —— 这是第四次用它。
    #[cfg(feature = "handles")]
    crate::network::socket::install_mac_of(crate::sched::user::mac_for_retx);
    // Task C（V1.0 §14）：启动编排按阶段函数组织；顺序与日志契约不变。
    stage_memory();
    // **换到带 guard page 的启动栈**（ADR-760 第三十四片）。位置卡在这里是因为
    // `stage_memory` 里的 `bootstrap_va_res` 才把 VA 保留项数组建起来 —— 早一步
    // 调 `alloc_va_range` 会撞上 `va_res_slice()` 返回空切片、`register_va` 越界 panic
    // （第三十四片第一次跑就踩了这条，`mm.rs:821`）。再往前推没有别的可选点：
    // `take_over` 那一刻 `ready` 还是 false。
    mm::relocate_to_guarded_stack(after_stack_relocated)
}

/// 换到带 guard 的启动栈之后：`stage_memory` 之后的全部编排，一字未改。
extern "C" fn after_stack_relocated(_: usize) -> ! {
    #[cfg(feature = "s2-initrd")]
    stage_initrd();
    stage_rand();
    stage_cpu_protections();
    stage_probe_addr();
    stage_acpi_and_pci();
    #[cfg(feature = "acpi-reset-probe")]
    stage_acpi_reset();
    #[cfg(feature = "acpi-s5-probe")]
    stage_acpi_s5();
    #[cfg(feature = "kvm-pvclock-probe")]
    stage_kvm_pvclock();
    // S6c：键盘在 ACPI/MADT 之后开（要查 IRQ1 的 GSI），在 ktests 之前（用例可能要用它）
    #[cfg(feature = "ps2-kbd")]
    stage_keyboard();
    #[cfg(all(feature = "framebuffer", feature = "virtio-gpu"))]
    display::output::start();
    #[cfg(feature = "ps2-mouse")]
    stage_mouse();
    stage_fault_injections();
    stage_storage_guard_crash();
    stage_signature_check();
    // S6a：帧缓冲开在 ktests **之前**——图案一旦画上就再没人动显存，
    // 宿主机要在 QEMU 退出之前拿到 screendump，这个位置等于给对账留整个 ktests 阶段的余量。
    #[cfg(feature = "framebuffer")]
    stage_framebuffer();
    run_ktests_and_finish()
}

/// S6b-2：把 ktests 的结果**真画到屏幕上**，并当场演示一次滚动，然后落冻结契约。
///
/// **为什么放在判定之前、而且这一档要配 `resident-init` 一起跑**：冻结标记一旦打完，
/// 剩下的串口输出只有 `verdict:` 与 `qemu-exit=`（几十字节，几毫秒），宿主机根本来不及
/// 轮询到标记再发 QMP `screendump`。所以取证跑用 `framebuffer,handles,resident-init`：
/// 判定之后系统停在那儿等 init（§237 判据①已经证过那一格），宿主机就有了不限时的窗口。
/// **不用 socket 输入通道**——那条路是 §237 记着的已知坏格子。
///
/// 滚动是**真搬像素**（`scroll_up`：正文区逐像素上移一个字符行），不是只改行号。
/// 判据形状由 `fbcon::Term::fill_body` 的定义决定：正文第 r 行第 c 格是 `'A' + ((r*cols+c) % 26)`；
/// 滚一行之后，屏幕上的第 r 行应当等于**滚动前的第 r+1 行**。宿主机照这条公式独立复算。
#[cfg(feature = "framebuffer")]
fn stage_fbcon_tail(total: usize, failed: usize, table_invalid: bool) {
    // S6g：`fbcon-live` 是**终端**，不是要取样的测试图案：
    // 这条路上不画 A..Z 填充图案、也不落冻结闸门，否则画面会在 init 等待窗口结束后
    // 被一张测试图案盖掉、并且从此再也不刷新（终端就没法用了）。
    #[cfg(feature = "fbcon-live")]
    {
        let _ = (total, failed, table_invalid);
        crate::log_info!("fbcon-live: 终端模式 ⇒ 跳过测试图案与冻结闸门（画面交给实时重画）");
    }
    #[cfg(not(feature = "fbcon-live"))]
    fbcon_test_pattern(total, failed, table_invalid);
}

/// 取样式的一帧：填充图案 + 演示一次滚动 + 镜像最后几行 + 落冻结闸门（§242/§245 的判据靶子）。
#[cfg(all(feature = "framebuffer", not(feature = "fbcon-live")))]
fn fbcon_test_pattern(total: usize, failed: usize, table_invalid: bool) {
    let Ok(f) = crate::frame::Frame::output() else {
        crate::log_warn!("fbcon: tail 阶段拿不到帧缓冲");
        return;
    };
    let Some(term) = crate::fbcon::Term::new(&f) else {
        crate::log_warn!("fbcon: 几何放不下终端栅格（至少要到 {}x{}）",
                         crate::fbcon::CELL_W * 8, crate::fbcon::CELL_H * (crate::fbcon::BAND_ROWS + 2));
        return;
    };
    let (cols, rows) = term.dims();
    let body = term.fill_body(&f);

    let line = crate::fbcon::BAND_TEXT;
    let drew = term.print_scrolled(&f, &line);
    crate::log_info!("fbcon: 滚动一次 末行画出格数={}", drew);
    // S6b-3：把这一跑攒下的日志正文**最后几行**滚动画上去。单独一档 `fbcon-mirror` 是有意的：
    // 它会继续滚动，会顶掉 §242"滚动恰好一次"那条已提交的像素判据 ⇒ 两个判据必须各自可复现。
    #[cfg(feature = "fbcon-mirror")]
    {
        const MIRROR_LINES: usize = 8;
        let (total, drawn) = crate::fbcon::drain_and_draw(&term, &f, MIRROR_LINES);
        crate::log_info!(
            "fbcon: 镜像 旁挂字节={} 现存字节={} 窗口行数={} 画上={} 预算={} 绕过={}",
            crate::serial::mirror_total(), crate::serial::mirror_len(),
            total, drawn, MIRROR_LINES, crate::serial::mirror_wrapped()
        );
    }
    let (band_row, wrote) = term.freeze_band(&f);
    let (bx, by) = term.band_origin();
    crate::log_info!(
        "fbcon: 栅格 {}x{} 正文行={} 冻结带首行像素=({},{}) 带宽字符={} 文本=\"{}\" 用例 总={} 败={} 表无效={}",
        cols, rows, body, bx, by, wrote, line, total, failed, table_invalid
    );
    let before = f.get(bx, by).unwrap_or(u32::MAX);
    term.print_line(&f, band_row, "XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX");
    let after = f.get(bx, by).unwrap_or(u32::MAX);
    crate::log_info!("fbcon: 冻结后再写无效={}（带首像素 {:#010x} vs {:#010x}）", before == after, before, after);
    crate::log_info!("fbcon: 已冻结 带首像素=({},{}) 字宽={} 字高={}", bx, by, crate::fbcon::CELL_W, crate::fbcon::CELL_H);
}

/// S6c：开 PS/2 键盘。失败**必须在串口上看见具体成因**——"键盘不响"和"根本没去开"
/// 是两种完全不同的现场，合成一句 warn 就把下一次排查的时间花掉了。
#[cfg(feature = "ps2-kbd")]
fn stage_keyboard() {
    let Some(m) = acpi::summary().and_then(|s| s.madt) else {
        crate::log_warn!("kbd: 没有 MADT，IRQ1 无从路由");
        return;
    };
    match kbd::enable(&m) {
        Ok(i) => crate::log_info!(
            "kbd: 已开 IRQ={} 环容量={} 命令字节=0x{:02X} 口开={} 中断允许={} 设备ACK=0x{:02X} 预排={} 字节",
            1,
            kbd::ring_cap(),
            i.cmd_byte,
            i.kbd_enabled,
            i.irq_enabled,
            i.dev_ack,
            i.preflush
        ),
        Err(e) => crate::log_warn!("kbd: 开启失败 —— {:?}", e),
    }
}

/// S6o：开鼠标（i8042 第二口 + IRQ12），并把指针放在屏幕中心。
#[cfg(feature = "ps2-mouse")]
fn stage_mouse() {
    let Some(m) = acpi::summary().and_then(|s| s.madt) else {
        crate::log_warn!("mouse: 没有 MADT，IRQ12 无从路由");
        return;
    };
    let Ok(frame) = crate::frame::Frame::output() else {
        crate::log_warn!("mouse: 没有帧缓冲信息，指针位置无从限定");
        return;
    };
    let (width, height, _) = frame.geom();
    match crate::mouse::enable(&m, width as u32, height as u32) {
        Ok(i) => crate::log_info!(
            "mouse: 已开 IRQ={} 命令字节=0x{:02X}->0x{:02X} 设备ACK=0x{:02X} 屏幕={}x{} 设备ID=0x{:02X}",
            crate::mouse::MOUSE_IRQ,
            i.cmd_before,
            i.cmd_after,
            i.dev_ack,
            width,
            height,
            i.dev_id
        ),
        Err(e) => crate::log_warn!("mouse: 开启失败 —— {:?}", e),
    }
}

/// S6a：把帧缓冲开起来、报出几何与两处地址、画一张宿主机能独立复算的图案。
///
/// **串口仍然是权威判据通道**：这一段只**新增**日志行，一个既有字节的顺序都不改
/// （判定表那些行读的仍是串口）。画面本身在这段里不当判据用——它由宿主机侧的
/// QMP screendump 独立取证（BACKLOG §240），两边各自算同一张图案，不互相抄。
#[cfg(feature = "framebuffer")]
fn stage_framebuffer() {
    use crate::frame::Frame;
    let f = match Frame::output() {
        Ok(f) => f,
        Err(e) => {
            // 不吞错、也不"没有画面就当没事"：这一档没成立就要在串口上看见具体成因。
            crate::log_warn!("frame: 帧缓冲不可用 —— {:?}", e);
            return;
        }
    };
    let (w, h, pitch) = f.geom();
    if !display::output::is_gpu() {
        let (pa, len, lva, ours) = f.addrs();
        let (is_hhdm, is_ours, is_mapped_here) = f.limine_relation();
        crate::log_info!(
            "frame: 几何 宽={} 高={} pitch={} bpp=32 掩码(尺寸,移位)=红{:?} 绿{:?} 蓝{:?}",
            w, h, pitch, f.masks()[0], f.masks()[1], f.masks()[2]
        );
        // 这一行是本片真正要的那个数：Limine 给的地址与 HHDM+pa、与我们自己映射的 VA 各是什么关系。
        // 不写死结论——先把它打出来，让"Limine 已给 framebuffer 能直接用"这句话被实测处置。
        crate::log_info!(
            "frame: 地址 memmap基址={:#x} 长度={:#x} limine={:#x} 我们的窗口={:#x} limine==HHDM+pa={} limine==我们的窗口={} 在我们页表里映着={}",
            pa, len, lva, ours, is_hhdm, is_ours, is_mapped_here
        );
        let leaf = mm::leaf_value(ours).unwrap_or(0);
        let wc_mapped = (leaf & (1 << 3)) != 0 && (leaf & (1 << 7)) != 0 && (leaf & (1 << 4)) == 0;
        crate::log_info!(
            "frame: 缓存模式={} leaf={:#x}（帧缓冲 PAT5=WC，其余 MMIO 仍 UC-）",
            if wc_mapped { "WC-写合并" } else { "UC-设备" }, leaf
        );
    }
    // `fbcon-live` 是**终端**：不画测试图案。它会在开场被终端清屏覆盖，
    // 但在那之前（ktests 与 init 启动的几秒里）用户看到的就是下面那三条红绿蓝色带
    // —— 用户两次截图都在问这件事（§250/§251）。取样式变体（framebuffer / fbcon-mirror）照旧画。
    #[cfg(feature = "fbcon-live")]
    {
        crate::log_info!("frame: 终端模式 ⇒ 不画测试图案（几何与地址仍然照报）");
    }
    #[cfg(not(feature = "fbcon-live"))]
    {
    if let Err(e) = f.draw_test_pattern() {
        crate::log_warn!("frame: 画图案失败 —— {:?}", e);
        return;
    }
    if let Err(e) = f.present_checked() {
        crate::log_warn!("frame: 图案提交失败 {:?}", e);
        return;
    }
    // 写后读回：只证明"我们写的字节还在我们映射的窗口里"，**不**证明设备显示出来了。
    // 比的是 packed 后的原生像素值——拿 24 位期望值直接比 read32 会把量具错读成产品错。
    let mut bad = 0usize;
    let pts = f.samples();
    for (name, x, y, want) in &pts {
        let exp = f.packed(*want);
        let got = f.get(*x, *y).unwrap_or(u32::MAX);
        if got != exp {
            bad += 1;
            crate::log_warn!("frame: 采样 {} ({},{}) 读回={:#010x} 期望={:#010x}", name, x, y, got, exp);
        }
    }
    crate::log_info!(
        "frame: 图案已画 采样点数={} 读回不符点数={} —— 这一行只证窗口自洽，画面真伪由宿主机 screendump 对账",
        pts.len(),
        bad
    );
    }
}

/// Stage2a/2b：页表接管后的内存统计与内核堆。
fn stage_memory() {
    mm::mark_switched();
    if let Err(e) = mm::init_allocator() {
        crate::log_fatal!("mm::init_allocator 引导失败 {:?}（FrameInfo 元数组分不出）", e);
        exit::boot_invalid("mm init_allocator failed");
    }
    if !mm::is_ready() {
        crate::log_fatal!("mm not ready after takeover");
        exit::finish(exit::Code::BootInvalid);
    }
    // ADR-179：句柄槽数组从 `.bss` 改为运行时分配。必须在这里（物理分配器已就绪、
    // 还没有任何任务跑起来）。失败走 boot-invalid —— 绝不允许空表继续跑。
    // ADR-179 补记三：VA 保留项数组也改为运行时分配（65536 条 = 1 MiB，
    // 定长放 .bss 会重现「推高镜像布局」的问题）。
    if let Err(e) = mm::bootstrap_va_res() {
        crate::log_fatal!("mm::bootstrap_va_res 失败 {:?}", e);
        exit::boot_invalid("va res bootstrap failed");
    }
    #[cfg(feature = "kdump")]
    if let Err(e) = crate::capture::init() {
        crate::log_fatal!("kdump: capture 预留失败 {:?}", e);
        exit::boot_invalid("kdump capture init failed");
    }
    #[cfg(feature = "kdump")]
    exit::install_capture_enter(crate::capture::enter_capture as usize);
    #[cfg(feature = "handles")]
    if let Err(e) = crate::handle::init() {
        crate::log_fatal!("handle::init 引导失败 {:?}（句柄槽数组分不出）", e);
        exit::boot_invalid("handle init failed");
    }
    // ADR-860：信号表从 `.bss` 静态数组改为启动期动态表（容量 = 任务槽上界）。
    // 连续页由这里（integration）向 mm 申请、signal 自己算布局并清零发布——
    // 不把 mm 引用塞进 sched/signal（ADR-044 环内边站点棘轮 sched->memory 只许减）。
    // 与 handle::init 同一条纪律：物理分配器已就绪、还没有任何任务跑起来；
    // 失败走 boot-invalid —— 绝不允许空表继续跑（空表下信号静默丢失且没有读数）。
    let signal_cap = crate::sched::MAX_TASKS_TOTAL;
    let signal_pages = crate::sched::signal::table_bytes(signal_cap)
        .map_or(0, |n| n.div_ceil(crate::mm::PAGE));
    let signal_min = crate::mm::image_phys_end().unwrap_or_else(|| crate::mm::max_phys() / 2);
    let signal_ready = signal_pages > 0
        && match crate::mm::alloc_boot_contig(signal_pages, signal_min) {
            Ok(va) => crate::sched::signal::init(signal_cap, va),
            Err(_) => false,
        };
    if !signal_ready {
        crate::log_fatal!("signal::init 引导失败（信号表连续页分不出）");
        exit::boot_invalid("signal table init failed");
    }
    // ADR-861：定时器表从 `.bss` 静态 `[Slot; 128]` 改为启动期动态表（容量 = 任务槽上界，
    // 与信号表同一来源）。等待路径每个阻塞任务至多挂一条定时器，故容量下界就是任务槽上界。
    // 分配在 integration 侧、清零发布在 timer::init；失败 boot-invalid，绝不空表继续跑。
    let timer_cap = crate::sched::MAX_TASKS_TOTAL;
    let timer_bytes = crate::time::timer::table_bytes(timer_cap).unwrap_or(0);
    let timer_pages = timer_bytes.div_ceil(crate::mm::PAGE);
    let timer_min = crate::mm::image_phys_end().unwrap_or_else(|| crate::mm::max_phys() / 2);
    let timer_ready = timer_pages > 0
        && match crate::mm::alloc_boot_contig(timer_pages, timer_min) {
            Ok(va) => crate::time::timer::init(timer_cap, va),
            Err(_) => false,
        };
    if !timer_ready {
        crate::log_fatal!("timer::init 引导失败（定时器表连续页分不出）");
        exit::boot_invalid("timer table init failed");
    }
    let wait_cap = crate::sched::MAX_TASKS_TOTAL;
    let wait_bytes = crate::sync::wait_table_bytes(wait_cap).unwrap_or(0);
    let wait_pages = wait_bytes.div_ceil(crate::mm::PAGE);
    let wait_min = crate::mm::image_phys_end().unwrap_or_else(|| crate::mm::max_phys() / 2);
    let wait_ready = wait_pages > 0
        && match crate::mm::alloc_boot_contig(wait_pages, wait_min) {
            Ok(va) => crate::sync::init_wait_tables(wait_cap, va),
            Err(_) => false,
        };
    if !wait_ready {
        crate::log_fatal!("sync::init_wait_tables 引导失败（等待队列表连续页分不出）");
        exit::boot_invalid("wait tables init failed");
    }
    // P1b：FrameInfo 已接管分配/释放（位图退化为引导期临时量）。引导期那次的逐帧对账
    // 已在 P1a 证红；接管后的正确性由 ktest 等价判据与 fault-double-free 链盯，不再拿
    // 已经停更的位图做影子对账（那会在第一次 alloc 后必然不符）。
    crate::log_info!("mm: frames total={} free={} max_phys={:#x}", mm::total_frames(), mm::free_frames(), mm::max_phys());
    let (fi_frames, fi_bytes) = mm::frame_info_size();
    crate::log_info!("mm: frame_info 帧条目={} 字节={} 接管=true（P1b，refcnt 驱动分配）", fi_frames, fi_bytes);
    crate::log_info!("mm: usable memory = {} MiB over {} regions", mm::usable_bytes() / (1024 * 1024), mm::region_count());
    crate::log_info!("mm: bootloader regions held back = {} MiB (AP park area; reclaim is explicit, M3b)", mm::boot_reclaimable_bytes() / (1024 * 1024));
    tsc::stage("mm-takeover");

    // 无锁现场记录表的物理地址，必须在**尽可能早**的地方说出来：宿主机只有拿到它，
    // 才能在挂死那一跑用 `pmemsave` 把表读回。译不出来就明说"取证只剩寄存器"，
    // 不许静默——静默的下一次挂会让人以为探针在位。
    match crash::record_phys() {
        Some(p) => crate::log_info!(
            "fatalrec: 物理={:#x} cpu数={} 每cpu字段={} 字节={}",
            p,
            cpu::MAX_CPUS,
            crash::FATAL_FIELDS,
            cpu::MAX_CPUS * crash::FATAL_FIELDS * 8
        ),
        None => crate::log_warn!("fatalrec: 物理=译不出（页表未就绪？）挂死取证只剩寄存器"),
    }

    // ---- Stage2b：内核堆（M2-b）。堆未就绪时 GlobalAlloc 会返回空指针，
    // 所以在任何可能分配的路径之前先把它建起来。
    match heap::init() {
        Ok(chunks) => crate::log_info!("heap: window ready, pre-mapped {} chunks ({} KiB)", chunks, chunks * 4),
        Err(e) => {
            crate::log_fatal!("heap::init failed: {:?}", e);
            exit::finish(exit::Code::BootInvalid);
        }
    }
    tsc::stage("heap");
    #[cfg(feature = "kvm-pvclock-probe")]
    {
        for slot in 0..cpu::MAX_CPUS {
            let result = mm::image_phys_of(crate::arch::x86_64::pvclock::page_addr(slot))
                .ok_or(crate::arch::x86_64::pvclock::KvmError::InvalidPhys)
                .and_then(|phys| crate::arch::x86_64::pvclock::set_phys(slot, phys));
            if let Err(error) = result {
                crate::log_warn!("kvm-pvclock: cpu={} 静态页地址失败 error={:?}", slot, error);
                crate::arch::x86_64::pvclock::note_error(slot, error);
            }
        }
        match crate::arch::x86_64::pvclock::register_cpu(crate::arch::x86_64::cpu::BSP_SLOT) {
            Ok(()) => crate::log_info!("kvm-pvclock: BSP 注册完成"),
            Err(error) => {
                let code = error.code();
                crate::log_warn!("kvm-pvclock: BSP 注册失败 error={:?} code={}", error, code);
                crate::arch::x86_64::pvclock::note_error(crate::arch::x86_64::cpu::BSP_SLOT, error);
            }
        }
    }
}

#[cfg(feature = "s2-initrd")]
fn stage_initrd() {
    let phys = INITRD_PHYS.load(Ordering::Acquire);
    let size = INITRD_SIZE.load(Ordering::Acquire) as usize;
    if phys == 0 || size == 0 {
        crate::log_fatal!("s2-initrd: Limine 未交付 initrd 模块");
        exit::boot_invalid("missing initrd module");
    }
    let va = phys + mm::hhdm();
    // **先证 HHDM 真盖住了这块模块**，再解引用。
    //
    // 为什么不能假设：本内核的 `map_top` 只按 memmap 的 usable/boot_reclaimable 算，
    // 而 Limine 把模块放进 `KERNEL_AND_MODULES` 那条区间；rev>=4 的 bootloader 会把它
    // 一起铺进 HHDM，但**那是 bootloader 的行为，不是本内核的保证**。
    // 不验就解引用 ⇒ 撞上一条没映射的地址是缺页，而缺页发生在 boot 阶段的表现是
    // 一句没有成因的 EXCEPTION，看起来像别的东西坏了。
    let va_end = va.saturating_add(size as u64 - 1);
    if !mm::is_mapped(va) || !mm::is_mapped(va_end) {
        crate::log_fatal!("s2-initrd: 模块 phys={:#x} size={} 不在 HHDM 映射内", phys, size);
        exit::boot_invalid("initrd not mapped");
    }
    // SAFETY: 上面已按首末两页验过映射；地址来自 Limine 模块响应，已核验落在模块区间。
    let image = unsafe { core::slice::from_raw_parts(va as *const u8, size) };
    if let Err(e) = crate::filesystem::initramfs::mount_module(image) {
        crate::log_fatal!("s2-initrd: mount rejected {:?}", e);
        exit::boot_invalid("bad initrd module");
    }
    let fs = match crate::filesystem::initramfs::root() {
        Some(f) => f,
        None => {
            crate::log_fatal!("s2-initrd: 挂载后取不到根");
            exit::boot_invalid("initrd root missing");
        }
    };
    // 取证：**/init 与 /etc/config 的哈希**。宿主机用自己那份 cpio 字节算同一个数，
    // 两台仪器对同一个文件对不上就红 —— 只报 size 的读数"看起来对"太容易了。
    let (init_sha, init_size) = match fs.open("/init") {
        Ok(file) => (crate::ahci::fnv1a64(file.as_slice()), file.size()),
        Err(e) => {
            crate::log_fatal!("s2-initrd: 打不开 /init {:?}", e);
            exit::boot_invalid("initrd missing /init");
        }
    };
    let (config_sha, config_size) = match fs.open("/etc/config") {
        Ok(file) => (crate::ahci::fnv1a64(file.as_slice()), file.size()),
        Err(e) => {
            crate::log_fatal!("s2-initrd: 打不开 /etc/config {:?}", e);
            exit::boot_invalid("initrd missing /etc/config");
        }
    };
    crate::log_info!(
        "s2-initrd: root=ro entries={} init_size={} init_sha={:016x} config_size={} config_sha={:016x} ⇒ true",
        fs.entry_count(), init_size, init_sha, config_size, config_sha
    );
}


fn stage_rand() {
    let sources = crate::security::rand::init();
    if sources < crate::security::rand::MIN_SOURCES {
        crate::log_warn!("rand: 熵源不足({}<{})，随机数 API 返回 NotSeeded", sources, crate::security::rand::MIN_SOURCES);
    }
    // ADR-266：取 ISN/端口的 per-boot secret。熵不足不阻断启动；`isn_source::ISN_WEAK` 会计数每一次降级。
    if !crate::network::isn_source::init_secret() {
        crate::log_warn!("isn: secret 未取得（rand 未播种）——TCP ISN/临时端口降级为旧可预测公式，ISN_WEAK 计数");
    }
}

/// Stage2c：SMEP/SMAP 必需项与 BSP 的 #DF guard 栈。
fn stage_cpu_protections() {
    // ---- Stage2c：把 BSP 的 #DF 栈从 .bss 那一页换成**带 guard page** 的栈（§6.4）。
    // 顺序要求：MM 就绪之后（要走分配器和页表）、任何 AP 释放之前（IST1 是 per-CPU 的）。
    // 换的只是 TSS 里的一个字段，IDT/GDT 不用重装——硬件每次取 IST 都读 TSS。
    // ---- Stage2c：SMEP/SMAP（§5.1 R17 的 M4 必需项）。开完必须读回来，
    // 因为"设了位"与"这位真的生效"是两件事；cpuid 说支持而 CR4 读不回两位，就是启动失败。
    let (smep_on, smap_on, cr4) = cpu::enable_user_protections();
    // 注入点放在这里而不是别处：这条判据要能动，就必须有人**真的**看到"位没开成"。
    // 见 `tools/aurora.py test` 的 BOOT-INVALID 那一行。
    #[cfg(feature = "fault-no-smap")]
    cpu::clear_smap_for_test();
    let feat = cpuid::detect();
    let (act_smep, act_smap) = cpu::user_protections_active();
    crate::log_info!(
        "cr4: smep={} smap={} cr4={:#x} 复核=({},{}) cpuid=({},{})",
        smep_on, smap_on, cr4, act_smep, act_smap, feat.smep, feat.smap
    );
    // §5.1（R17）把 SMEP/SMAP 列为**必需项**，必需项就得回答"没开成功怎么办"。
    // 答案是 BOOT-INVALID(37)：这两条保护的是"内核不许执行用户页 / 不许随手读用户页"，
    // 带着半开的边界继续跑，M4 之后所有隔离承诺都是空的——这不是可以降级的运行时故障，
    // 是机器不满足前提（§9.2 把"前提不满足"与"故障"分成两级，就是因为处置方式不同：
    // 故障要分级止损，前提不满足要**不启动**）。判据用两位：CPUID 说支持 **且** CR4 读回为 1。
    if !(feat.smep && feat.smap && act_smep && act_smap) {
        crate::log_fatal!(
            "SMEP/SMAP 必需项未满足：cpuid=({},{}) cr4=({},{}) —— 不启动",
            feat.smep, feat.smap, act_smep, act_smap
        );
        exit::finish(exit::Code::BootInvalid);
    }

    // PAT 表每 CPU 一份：BSP 在这里先写标准表并读回；mm 只有在读回一致时才允许帧缓冲 WC 映射。
    // PAT2 保持 UC-（LAPIC/IOAPIC 等设备寄存器语义不动），PAT5=WC 专供线性显存写合并。
    let pat_ok = cpu::init_pat();
    mm::set_pat_wc(pat_ok);
    let pat_seen = if feat.pat { cpu::rdmsr(cpu::MSR_IA32_PAT) } else { 0 };
    crate::log_info!(
        "pat: cpuid={} table={:#x} 读回={:#x} wc_ready={}",
        feat.pat, cpu::PAT_TABLE_WC, pat_seen, pat_ok
    );

    match trap::install_exception_stack(cpu::BSP_SLOT) {
        Ok(si) => crate::log_info!(
            "exstack bsp: guard={:#x} stack=[{:#x}..{:#x}) ist1={:#x} guard_mapped={}",
            si.guard_va, si.stack_lo, si.stack_hi, si.top, mm::is_mapped(si.guard_va)
        ),
        Err(e) => crate::log_fatal!("exstack bsp: 装不上（继续用 .bss 那一页，没有 guard page）: {:?}", e),
    }
}

/// Stage3：用真实页表挑一个确定未映射的探针地址。
fn stage_probe_addr() {
    // ---- Stage3：探针地址现在按**真实页表**判定，不再靠算术推算
    match pick_probe_addr() {
        Some(a) => {
            PROBE_ADDR.store(a, Ordering::Relaxed);
            crate::log_info!("probe address (page-table-verified unmapped) = {:#x}", a);
        }
        None => crate::log_fatal!("no validatable probe address; #PF probe will fail"),
    }
    // 把登记表条数打出来：堆窗口和探针地址必须各占一条，少一条就说明有人在绕过登记发放 VA
    crate::log_info!("mm: VA reservations in force = {}", mm::reservation_count());
    tsc::stage("probe");
}

/// Stage3b/M5-a：ACPI 固定表与 PCI 枚举的只读快照。
fn stage_acpi_and_pci() {
    // ---- Stage3b：ACPI 固定布局表（M2-c / ADR-012a）。放在堆建好之后：解析要用的
    // 缓冲区都是栈上的，但日志格式化会走全局分配器，顺序反了就是"堆未就绪 -> 空指针"。
    match acpi::init(RSDP_VA.load(Ordering::Relaxed)) {
        Ok(s) => crate::log_info!(
            "acpi: root={} tables={} checksum_fail={} unmapped_reads={} rsdp_rev={} rsdp_va={:#x} root_phys={:#x}",
            if s.used_xsdt { "XSDT" } else { "RSDT" },
            s.tables, s.checksum_failures, s.unmapped_reads, s.rsdp_revision, s.rsdp_va, s.root_phys
        ),
        Err(e) => crate::log_fatal!("acpi::init failed: {:?}", e),
    }
    if let Some(s) = acpi::summary() {
        if let Some(m) = s.madt {
            crate::log_info!(
                "acpi: madt lapic_base={:#x} pcat_compat={} cpu={} (enabled {}) ioapic={} overrides={} lapic_ids={:?} acpi_ids={:?}",
                m.lapic_base, m.pcat_compat, m.cpu_total, m.cpu_enabled, m.n_ioapic, m.n_overrides,
                &m.lapic_ids[..m.n_ids], &m.acpi_ids[..m.n_ids]
            );
        }
        if let Some(f) = s.fadt {
            crate::log_info!(
                "acpi: fadt rev={} len={} boot_flags={:?} hw_reduced={:?}",
                f.revision, f.length, f.boot_flags, f.hw_reduced
            );
        }
        crate::log_info!(
            "acpi: mcfg={:?} bus={}..{} dmar_haw={:?} dmar_flags={:?} ivrs={}",
            s.mcfg_base, s.mcfg_bus_start.unwrap_or(0), s.mcfg_bus_end.unwrap_or(0), s.dmar_host_address_width, s.dmar_flags, s.ivrs_present
        );
    }

    // ---- M5-a：PCI 配置空间与设备枚举（§8.7）。放在 ACPI 之后：ECAM 的基址来自 MCFG。
    // 只读配置空间、只映射一段 MMIO，不认领任何中断，所以它对启动判定与性能基线的影响
    // 只体现在多出来的那几行日志上。
    let (mcfg_base, mcfg_bs, mcfg_be) = acpi::summary()
        .map(|s| (s.mcfg_base, s.mcfg_bus_start.unwrap_or(0), s.mcfg_bus_end.unwrap_or(0)))
        .unwrap_or((None, 0, 0));
    match pci::init(mcfg_base, mcfg_bs, mcfg_be) {
        pi => crate::log_info!(
            "pci: backend={} n={} absent={} va={:#x} truncated={}",
            match pi.backend {
                pci::Backend::Ecam => "ECAM",
                pci::Backend::Cam => "CAM",
            },
            pi.n,
            pi.absent,
            pi.va,
            pi.truncated
        ),
    }
    if let Some(pi) = pci::info() {
        for k in 0..pi.n.min(8) {
            if let Some(d) = pci::dev(k) {
                crate::log_info!(
                    "pci: {:04x}:{:02x}.{} vend={:#06x} dev={:#06x} cfg08={:#010x} hdr={:#02x} bar0={:#010x}",
                    d.bdf >> 16,
                    (d.bdf >> 11) & 31,
                    (d.bdf >> 8) & 7,
                    d.vendor,
                    d.device,
                    d.cfg08,
                    d.hdr,
                    d.bar0
                );
                // **只记录「哪条规则会匹配它」，不真的 probe**（ADR-196）。
                //
                // 为什么不在这里 probe：驱动的 `init()` 会真去动设备，而启动路径
                // 今天的顺序是「AHCI 在 `stage_storage_guard_crash` 里认领」。
                // 在这里再 probe 一次会重复初始化（虽然幂等，但日志会乱）。
                //
                // probe 链本身的正确性由 `t_driver_match` 单独证。
                let (c, sc) = d.class_subclass();
                crate::log_info!("pci:   类别={:#04x}/{:#04x} 匹配={}", c, sc, crate::driver::matching_rules(c, sc));
            }
        }
    }
}

#[cfg(feature = "acpi-reset-probe")]
fn stage_acpi_reset() {
    crate::calibrate_clock_once();
    let probe = match crate::time::rtc::probe_with(crate::clock::hz(), |register| {
        // bit7 masks NMI while the CMOS index is selected; the probe ends in reset.
        crate::serial::out8(0x70, 0x80 | (register & 0x7f));
        crate::serial::in8(0x71)
    }) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("rtc-probe: 读取失败 error={:?}", error);
            exit::finish(exit::Code::Failed);
        }
    };
    let first = probe.snapshot;
    let time = first.wall_time;
    crate::log_info!(
        "rtc-probe: {}={:02}-{:02}-{:02} {:02}:{:02}:{:02} binary={} hour24={} 走时={} ⇒ {}",
        if first.binary { "binary" } else { "bcd" },
        time.year, time.month, time.day, time.hour, time.minute, time.second,
        first.binary, first.hour24, probe.advanced, probe.advanced
    );
    if !probe.advanced {
        crate::log_fatal!("rtc-probe: 真实走时失败");
        exit::finish(exit::Code::Failed);
    }
    // ADR-307：两位年份的世纪归属与 Unix epoch 换算。RTC 按 UTC 解释只是**约定**，
    // 由宿主侧的 epoch 对账检验，不在这里冒充已验证的事实。
    #[cfg(feature = "rtc-epoch-probe")]
    {
        if !crate::time::rtc::epoch_synthetic_ok() {
            crate::log_fatal!("rtc-epoch: 合成自测失败");
            exit::finish(exit::Code::Failed);
        }
        let century_register = acpi::summary()
            .and_then(|summary| summary.fadt)
            .and_then(|fadt| crate::time::rtc::century_index(fadt.century));
        let century = century_register.and_then(|register| {
            crate::serial::out8(0x70, 0x80 | (register & 0x7f));
            crate::time::rtc::decode_century(crate::serial::in8(0x71), first.binary)
        });
        let year = crate::time::rtc::full_year(time.year, century);
        let epoch = crate::time::rtc::epoch_seconds(
            year, time.month, time.day, time.hour, time.minute, time.second,
        );
        let fadt_century = acpi::summary()
            .and_then(|summary| summary.fadt)
            .map_or(0, |fadt| fadt.century);
        crate::log_info!(
            "rtc-epoch: fadt_century={:#04x} century={:?} full_year={} civil={:04}-{:02}-{:02}T{:02}:{:02}:{:02} epoch={} 有效={} utc=assumed 合成=true 走时=true ⇒ {}",
            fadt_century, century, year, year, time.month, time.day, time.hour, time.minute,
            time.second, epoch.unwrap_or(0), epoch.is_some(), epoch.is_some()
        );
        if epoch.is_none() {
            crate::log_fatal!("rtc-epoch: 真实历法换算失败 year={} month={} day={}", year, time.month, time.day);
            exit::finish(exit::Code::Failed);
        }
    }
    // ADR-309：从 DSDT 的 `_S5` 包里读出 SLP_TYPa，只读、只打印：它是 `acpi-s5-probe` 那个常量能不能被读出来的证据。
    #[cfg(feature = "dsdt-s5-probe")]
    {
        if !acpi::dsdt_self_test() {
            crate::log_fatal!("dsdt-s5: 合成解析自测失败");
            exit::finish(exit::Code::Failed);
        }
        match acpi::dsdt_s5() {
            Ok(info) => crate::log_info!(
                "dsdt-s5: slp_typa={} slp_typb={} name_off={:#x} len={} 校验和=0 唯一命中=true ⇒ true",
                info.slp_typa, info.slp_typb, info.offset, info.len
            ),
            Err(error) => {
                crate::log_fatal!("dsdt-s5: 读不出 _S5 error={:?}", error);
                exit::finish(exit::Code::Failed);
            }
        }
    }
    if !acpi::reset_self_test() {
        crate::log_fatal!("acpi-reset: 合成解析自测失败");
        exit::finish(exit::Code::Failed);
    }
    let fadt = acpi::summary().and_then(|summary| summary.fadt);
    let Some(register) = fadt.and_then(|fadt| fadt.reset) else {
        let error = fadt.and_then(|fadt| fadt.reset_error);
        crate::log_fatal!("acpi-reset: FADT reset register 缺席或不受支持 error={:?}", error);
        exit::finish(exit::Code::Failed);
    };
    crate::log_info!(
        "acpi-reset: port={:#x} value={:#x} width=8 ⇒ true",
        register.address, register.value
    );
    crate::serial::out8(register.address, register.value);
    trap::halt_forever();
}

#[cfg(feature = "acpi-s5-probe")]
fn stage_acpi_s5() {
    if !acpi::pm1a_cnt_self_test() {
        crate::log_fatal!("acpi-s5: 合成解析自测失败");
        exit::finish(exit::Code::Failed);
    }
    let fadt = acpi::summary().and_then(|summary| summary.fadt);
    let Some(register) = fadt.and_then(|fadt| fadt.pm1a_cnt) else {
        let error = fadt.and_then(|fadt| fadt.pm1a_cnt_error);
        crate::log_fatal!("acpi-s5: FADT PM1a_CNT register 缺席或不受支持 error={:?}", error);
        exit::finish(exit::Code::Failed);
    };
    // QEMU/OVMF 本机 DSDT 的 `\_S5` 固定为类型 0；bit13 是 SLP_EN。
    crate::log_info!(
        "acpi-s5: port={:#x} value=0x2000 width=16 ⇒ true", register.address
    );
    crate::serial::out16(register.address, 0x2000);
    trap::halt_forever();
}

#[cfg(feature = "kvm-pvclock-probe")]
fn stage_kvm_pvclock() {
    let bounds = crate::arch::x86_64::pvclock::validate_phys(0x1000)
        && !crate::arch::x86_64::pvclock::validate_phys(0)
        && !crate::arch::x86_64::pvclock::validate_phys(0x1001)
        && !crate::arch::x86_64::pvclock::validate_phys(0x1_0000_0000);
    if let Err(error) = crate::arch::x86_64::smp::bringup() {
        crate::log_fatal!("kvm-pvclock: SMP bringup 失败 {:?}", error);
        exit::finish(exit::Code::Failed);
    }
    let (registered, read) = crate::arch::x86_64::pvclock::probe_all(crate::tsc::now());
    let first_now = crate::tsc::now();
    let mut spins = 0u32;
    while crate::tsc::now() == first_now && spins < 1_000_000 {
        core::hint::spin_loop();
        spins += 1;
    }
    let consistency = crate::arch::x86_64::pvclock::probe_consistency(first_now, crate::tsc::now());
    crate::log_info!(
        "kvm-pvclock: 一致性 样本={} 每核单调={} stable={} 跨核={} ⇒ {}",
        consistency.samples, consistency.monotonic, consistency.stable, consistency.cross_cpu, consistency.ok
    );
    let expected = cpu::registered();
    let mut errors = 0usize;
    for slot in 0..cpu::MAX_CPUS {
        if cpu::is_registered(slot) && crate::arch::x86_64::pvclock::error_code(slot) != 0 {
            errors += 1;
        }
    }
    let ok = bounds && errors == 0 && registered == expected && read == expected && consistency.ok;
    crate::log_info!(
        "kvm-pvclock: 判定 边界={} cpus={} 注册={} 读回={} 错误={} 一致性={} ⇒ {}",
        bounds, expected, registered, read, errors, consistency.ok, ok
    );
    let before_us = clock::uptime_micros();
    let switch = match before_us {
        Some(before_us) if ok => crate::arch::x86_64::pvclock::try_switch_clocksource(
            crate::tsc::now(), before_us, expected, registered, read, errors, consistency.ok,
        ),
        Some(_) => Err(crate::arch::x86_64::pvclock::KvmError::Unsupported),
        None => Err(crate::arch::x86_64::pvclock::KvmError::Uncalibrated),
    };
    let switch_ok = match switch {
        Ok(()) => crate::arch::x86_64::pvclock::verify_after_switch(
            before_us.unwrap_or(0), clock::uptime_micros(),
        ).is_ok(),
        Err(error) => {
            crate::log_warn!("clocksource: 切换被拒 error={:?}", error);
            false
        }
    };
    let ok = ok && switch_ok;
    let source = if crate::arch::x86_64::pvclock::selected() {
        "kvm-pvclock"
    } else {
        "pit-tsc"
    };
    crate::log_info!(
        "clocksource: 判定 源={} 切换={} ⇒ {}", source, switch_ok, ok,
    );
    if !ok {
        exit::finish(exit::Code::Failed);
    }
}

/// 构建级故障注入（heap OOM / 资源泄漏）；正常构建为空。
fn stage_fault_injections() {
    // ---- 故障注入（ADR-018，阈值随 ADR-867 调整）：向全局分配器要一个超过大对象
    // 页槽上界的分配。`GlobalAlloc::alloc` 返回 null 之后，稳定版唯一的去向是
    // handle_alloc_error → panic → panic=abort → 我们的 handler → 39。
    // 这条只能靠注入证明，正常构建里永远不会有人真的把堆要空，所以它不能只在文档里写"应该会停机"。
    #[cfg(feature = "fault-heap-oom")]
    {
        crate::log_warn!(
            "fault-heap-oom: 按设计向全局分配器要 {} 字节（LARGE_ALLOC_MAX={}，LARGE_MAX={}）",
            heap::LARGE_ALLOC_MAX + 1,
            heap::LARGE_ALLOC_MAX,
            heap::LARGE_MAX
        );
        let mut big: Vec<u8> = Vec::with_capacity(heap::LARGE_ALLOC_MAX + 1);
        big.push(1);
        // 走到这里说明失败没有升级成 L4：那 ADR-018 的出口就是假的，报 FAIL 而不是继续跑绿。
        crate::log_fatal!("fault-heap-oom: 分配失败却没有停机，ADR-018 的 L4 出口不成立");
        exit::finish(exit::Code::Failed);
    }

    // ---- 故障注入 `fault-resource-leak` **不在这里**：负样本必须落在判据的窗口里，
    // 所以它挪进了 `ktests/driver/resource.rs` 的 `t_resource_ledger_balanced`（ADR-720）。
    // 放在启动路径时，台账照样自洽、用例差分也看不见它 —— 负样本从未真的咬过。
}

/// 存储认领、启动循环保护与上一次崩溃的读回。
/// ADR-883：在启动早期（任何 VFS 句柄创建之前）按 Limine `cmdline` 解析 `root=` 选根。
#[cfg(feature = "fs-open")]
fn stage_root_arg_mount() {
    let (ports, n) = crate::driver::ahci::online_running_ports();
    let slice = &ports[..n];
    match crate::limine::boot_cmdline() {
        crate::limine::BootCmdline::Absent => {
            let _ = crate::filesystem::fs_open::boot_root_cmdline(None, slice);
            let _ = crate::filesystem::fs_open::boot_w_cmdline(None, slice);
            let _ = crate::filesystem::fs_open::boot_root_fstype_cmdline(None);
        }
        crate::limine::BootCmdline::Present(bytes) => {
            let _ = crate::filesystem::fs_open::boot_root_cmdline(Some(bytes), slice);
            let _ = crate::filesystem::fs_open::boot_w_cmdline(Some(bytes), slice);
            let _ = crate::filesystem::fs_open::boot_root_fstype_cmdline(Some(bytes));
        }
        crate::limine::BootCmdline::Invalid => {
            let _ = crate::filesystem::fs_open::fail_closed_root(
                crate::filesystem::fs_open::RootFailReason::BadArgument,
            );
            let _ = crate::filesystem::fs_open::fail_closed_w(
                crate::filesystem::fs_open::WFailReason::BadArgument,
            );
        }
    }
    // ADR-891：/proc/processes provider 启动期写一次（任何读者出现之前、单核阶段）。
    // 注入而非直接依赖：proc_dev 编译期不指 sched，避免 sched->capability->proc_dev->sched 新环。
    #[cfg(feature = "proc-dev")]
    {
        let ok = crate::proc_dev::install_proc_provider(
            crate::proc::proc_slots(),
            crate::proc::proc_row_for_dev,
        );
        crate::log_info!("proc-dev: provider installed={}", ok);
    }
}

fn stage_storage_guard_crash() {
    // **先注册驱动，再让 probe 链去认领设备**（ADR-196）。
    //
    // 注册是纯内存操作（4 条表项），放在这里是为了让下面的 `probe_device` 有东西可匹配。
    // **顺序有意义**：AHCI 先于 virtio-blk 注册，所以同一台 class=0x01 的设备
    // 会先被 AHCI 试（它的规则更具体：subclass=0x06 vs 0x00）。
    let n_reg = crate::driver::register_builtin();
    crate::log_info!("boot: 驱动注册 {} 个（上限 {}）", n_reg, crate::driver::MAX_DRIVERS);
    // ---- §9.4 的启动循环保护：必须先有存储，才谈得上"跨重启的那个计数"。
    // 认领提到启动路径里不是顺手多调一次（`ahci::init` 本来就幂等）：`decide()` 要在
    // 任何可能崩的路径**之前**把 `n+1` 写回盘，而驱动与用例都在后面。
    // 存储没起来 ⇒ 状态区读不到 ⇒ 按最坏情况进安全模式（这正是"读不到"该有的处置）。
    match ahci::init() {
        Ok(i) => {
            crate::log_info!("boot: 存储已认领 abar={:#x} 端口={}", i.abar, i.ports);
            #[cfg(feature = "kdump")]
            if let Err(error) = crate::capture::init_io() {
                crate::log_fatal!("kdump: capture AHCI 初始化失败 {:?}", error);
                exit::boot_invalid("kdump capture AHCI init failed");
            }
        }
        Err(e) => {
            crate::log_warn!("boot: 存储没认领上 {:?}，状态区读不到 ⇒ 按最坏情况处理", e)
        }
    }
    {
        // `ahci::init` 只认领 HBA，端口 `start_port` 在 `enumerate`/`boot_port` 内完成；
        // 先预热枚举再取 Running 口列表，避免把尚未启动的 ESP 引导口误判为无状态宿主。
        let _ = crate::driver::ahci::boot_port();
        let (ports, n) = crate::driver::ahci::online_running_ports();
        let wstart = crate::state_store::STATE_START_LBA;
        let wsec = u64::from(crate::state_store::N_SLOTS) * (crate::state_store::SLOT_BYTES as u64) / 512;
        match crate::filesystem::gpt::find_state_host_port(&ports[..n], wstart, wsec) {
            Some(p) => {
                crate::state_store::bind_host(p);
                crate::log_info!("state: 状态区宿主绑定 ESP 口{}", p);
            }
            None => {
                crate::state_store::disable_host();
                crate::log_warn!("state: 无 ESP 未占用状态窗口宿主，禁读写裸状态区");
            }
        }
    }
    boot_guard::decide();
    #[cfg(feature = "fs-open")]
    stage_root_arg_mount();
    // §9.7 的另一半：上一条崩溃在存储就绪之后才读得回来，所以它一定在串口现场之后。
    crash::report_previous();
}

/// 签名包的缓冲（`sign::PKG_BYTES` = 57,856 字节）比分配器上限（2048）大两个数量级，
/// 理由与 `ktests/security/sign.rs` 的 `PkgScratch`、`ktests/syscall/elf.rs` 的 `ElfScratch`
/// 同一条：按外部输入大小去分配，第一次就走 `handle_alloc_error` ⇒ 整机 39（ADR-018/026）。
/// **产品路径自己一份**，不复用用例那份——那份是 `sig-check` 门控的，正常构建里根本不存在。
///
/// ADR-760 第二十六片：原来是 `BootPkgCell(UnsafeCell<..>)` + `unsafe impl Sync` + 使用点
/// 一句"单一访问者、借用不出本次调用"。那句话是约定；`Scratch` 把它变成运行时强制
/// （`with` 独占、借用活在闭包里、第二次进入返回 `None`）。
static BOOT_PKG_BUF: Scratch<[u8; sign::PKG_BYTES]> = Scratch::new([0u8; sign::PKG_BYTES]);

/// 覆盖名字段的定长拷贝（`publish_cover` 要的是数组，不是切片）。
fn path_field_of(pkg: &[u8]) -> [u8; sign::PATH_BYTES] {
    let mut f = [0u8; sign::PATH_BYTES];
    f.copy_from_slice(&pkg[sign::PATH_OFF..sign::PATH_OFF + sign::PATH_BYTES]);
    f
}

/// Stage3c（ADR-080/303）：默认档只检测不拒启；`aurorafs` 开发档失败关闭。
/// 默认档保留既有日志与退出契约，开发档的测试锚点拒启只证明机制，不是生产安全启动。
fn stage_signature_check() {
    const CHUNK: usize = 4096;
    fn publish_unknown() {
        sign::publish_cover(
            sign::COVER_UNKNOWN,
            &[0u8; sign::PATH_BYTES],
            0,
            &[0u8; sign::DIGEST_BYTES],
        );
    }
    // 内核侧注入（cargo 特性，不是改盘）：模拟"读包失败"，走 fail-closed 那一支。
    #[cfg(feature = "fault-pkg-read")]
    {
        publish_unknown();
        #[cfg(not(feature = "aurorafs"))]
        crate::log_warn!("sign-boot: 按注入跳过读包 ⇒ 覆盖未知 拒启=false（fault-pkg-read）");
        #[cfg(feature = "aurorafs")]
        {
            crate::log_warn!("sign-boot: 按注入跳过读包 ⇒ 覆盖未知 拒启=true（fault-pkg-read）");
            update_gate::reject("package-read");
        }
        #[cfg(not(feature = "aurorafs"))]
        return;
    }
    #[cfg(not(feature = "fault-pkg-read"))]
    {
    let port = match ahci::boot_port() {
        Ok(p) => p,
        Err(e) => {
            publish_unknown();
            #[cfg(not(feature = "aurorafs"))]
            crate::log_warn!("sign-boot: 找不到引导口 {:?} ⇒ 覆盖未知（读不到包按拒启）", e);
            #[cfg(feature = "aurorafs")]
            {
                crate::log_warn!("sign-boot: 找不到引导口 {:?} ⇒ 覆盖未知 拒启=true（读不到包按拒启）", e);
                update_gate::reject("package-read");
            }
            #[cfg(not(feature = "aurorafs"))]
            return;
        }
    };
    // ADR-760 第二十六片：读包与验签整段进 `with`。闭包里的 `return;` 与原来的
    // `return` 等价——闭包是函数体的最后一段，提前返回闭包就是提前结束函数。
    let Some(()) = BOOT_PKG_BUF.with(|buf| {
        let mut off = 0usize;
        let mut reads = 0usize;
        while off < sign::PKG_BYTES {
            let n = CHUNK.min(sign::PKG_BYTES - off);
            let lba = sign::PKG_START_LBA + (off / sign::SECTOR_BYTES) as u64;
            if let Err(e) = ahci::read_bytes(port, lba, &mut buf[off..off + n]) {
                publish_unknown();
                #[cfg(not(feature = "aurorafs"))]
                crate::log_warn!(
                    "sign-boot: 读包失败 lba={} 长={} 第{}次 {:?} ⇒ 覆盖未知（读不到包按拒启）",
                    lba, n, reads, e
                );
                #[cfg(feature = "aurorafs")]
                {
                    crate::log_warn!(
                        "sign-boot: 读包失败 lba={} 长={} 第{}次 {:?} ⇒ 覆盖未知 拒启=true（读不到包按拒启）",
                        lba, n, reads, e
                    );
                    update_gate::reject("package-read");
                }
                #[cfg(not(feature = "aurorafs"))]
                return;
            }
            off += n;
            reads += 1;
        }
        match sign::check_package(buf, &sign::PK_ANCHOR) {
            Ok(n) => {
                // S2（ADR-115）：把"已验证记录"发布给 16 号。16 不再重读这一包：
                // 签名在这里对**同一块盘上的字节**验过，之后只读记录比文件（ADR-115 补记三）。
                let pay_digest = sign::digest(&buf[sign::PAY_OFF..sign::PAY_OFF + n]);
                            // ADR-317：TUF 四角色链。新特性隔离，不改已验过的 aurorafs 拒启路径。TUF \u56db\u89d2\u8272\u94fe\u3002\u65b0\u7279\u6027\u9694\u79bb\uff0c\u4e0d\u6539\u5df2\u9a8c\u8fc7\u7684 aurorafs \u62d2\u542f\u8def\u5f84\u3002
                #[cfg(feature = "tuf-chain-gate")]
                if let Err(error) = update_gate::verify_tuf_chain([0; 4]) {
                    crate::log_fatal!("tuf-gate: error={:?}", error);
                    update_gate::reject("tuf-chain");
                }
                #[cfg(feature = "aurorafs")]
                if let Err(error) = update_gate::verify_boot(&pay_digest) {
                    crate::log_fatal!("update-gate: error={:?}", error);
                    update_gate::reject("candidate");
                }
                sign::publish_cover(sign::COVER_VERIFIED, &path_field_of(buf), n, &pay_digest);
                crate::log_info!(
                    "sign-boot: 验签通过 载荷字节={} 读盘次数={} 包字节={} 起始LBA={} 拒启=false",
                    n, reads, sign::PKG_BYTES, sign::PKG_START_LBA
                )
            }
            Err(e) => {
                // 包形坏但名字读得出来 ⇒ 记成 Invalid：16 号对这个名字 fail-closed。
                if sign::covered_path(buf).is_some() {
                    sign::publish_cover(sign::COVER_INVALID, &path_field_of(buf), 0, &[0u8; sign::DIGEST_BYTES]);
                }
                #[cfg(not(feature = "aurorafs"))]
                crate::log_warn!(
                    "sign-boot: 验签被拒 理由={} 附带={} 读盘次数={} 包字节={} 起始LBA={} 拒启=false（ADR-080：只检测不拒启）",
                    sign::reason(e), sign::reason_arg(e), reads, sign::PKG_BYTES, sign::PKG_START_LBA
                );
                #[cfg(feature = "aurorafs")]
                {
                    crate::log_warn!(
                        "sign-boot: 验签被拒 理由={} 附带={} 读盘次数={} 包字节={} 起始LBA={} 拒启=true（ADR-303：开发拒启）",
                        sign::reason(e), sign::reason_arg(e), reads, sign::PKG_BYTES, sign::PKG_START_LBA
                    );
                    update_gate::reject("package-signature");
                }
            }
        }
    }) else {
        // 启动期单线程里出现"已被占用"只可能是同一段被调了两次，按 bug 处理。
        publish_unknown();
        crate::log_fatal!("sign-boot: 签名包缓冲被重入（BOOT_PKG_BUF）");
        // 用 `boot_invalid` 而不是 `update_gate::reject`：后者在 `sig-check` 档下被 cfg 掉了，
        // 而这个分支必须在**所有**编出 `stage_signature_check` 的档里都能 diverge。
        exit::boot_invalid("sign package scratch reentered");
    };
    }
}
/// Stage4：跑 .ktests、报 P1–P5/P4 读数并交付退出码。
/// 用例收尾的账（ADR-050 / ADR-061 / W1 收尾 B2）。
/// 两类残留**分开点名**，因为成因与处置不同：
/// * `stray`：还 `Runnable`/`Running` 而**不在常驻名单**里的任务——原来只数用户任务，
///   今天把"没人收的内核工人"一起数进来，豁免从 blanket 收到 `sched::is_resident`
///   那份**显式名单**（名单在启动路径里写定：每 CPU 的启动/空闲上下文、BSP 的兜底 idle、
///   AP 的工人循环）。新工人忘了登记会当场红，而不是被"它是内核任务"悄悄放过。
/// * `blocked`：还 `Blocked` 的任务 ⇒ 等待槽/轮项漏了（ADR-061）。
/// 范围从"本 CPU"扩到**所有在线 CPU**（ADR-050 未决 2 / ADR-061 未决 2）。
/// 只读快照、不取队列锁：拿着 BSP 的锁去等 AP 的 RUNQ 正是 ADR-047 决策 2 禁止的形状。
pub(crate) struct Sweep {
    pub stray: usize,
    pub first_stray: usize,
    pub stray_cpu: usize,
    pub blocked: usize,
    pub first_blocked: usize,
    pub blocked_cpu: usize,
    /// 名单里被豁免掉的任务数。**防空转格**：这一格要是 0，"豁免是显式的"就是修辞。
    pub residents: usize,
    /// 扫了几颗在线 CPU（含 BSP）
    pub cpus: usize,
    /// W3 P3（ADR-073）：还占着的进程槽数（含僵尸）。同一条收尾律——用例造的记录用例自己收。
    pub procs: usize,
    pub first_proc: u16,
    /// 还存活的 Job 数。
    pub jobs: usize,
    pub first_job: u16,
    /// W3 P4b（ADR-074 的 C9）：还没归还的 VMO 与没关的句柄。同一条收尾律。
    pub vmos: usize,
    pub first_vmo: u8,
    pub handles: usize,
}

/// 句柄表只在 `handles` 特性里编译；别的构建这一格恒 0（读回真实状态，不读"我打算开"）。
fn handles_live() -> usize {
    #[cfg(feature = "handles")]
    {
        crate::handle::live()
    }
    #[cfg(not(feature = "handles"))]
    {
        0
    }
}

pub(crate) fn finish_sweep() -> Sweep {
    let mut s = Sweep {
        stray: 0,
        first_stray: usize::MAX,
        stray_cpu: usize::MAX,
        blocked: 0,
        first_blocked: usize::MAX,
        blocked_cpu: usize::MAX,
        residents: 0,
        cpus: 0,
        procs: 0,
        first_proc: u16::MAX,
        jobs: 0,
        first_job: u16::MAX,
        vmos: 0,
        first_vmo: u8::MAX,
        handles: 0,
    };
    for c in 0..cpu::MAX_CPUS {
        if cpu::is_online(c) {
            s.cpus += 1;
        }
    }
    for i in 0..sched::MAX_TASKS_TOTAL {
        let c = sched::cpu_of(i);
        if !cpu::is_online(c) {
            continue;
        }
        match sched::state_of(i) {
            sched::TaskState::Blocked(_) => {
                s.blocked += 1;
                if s.first_blocked == usize::MAX {
                    s.first_blocked = i;
                    s.blocked_cpu = c;
                }
            }
            sched::TaskState::Runnable | sched::TaskState::Running => {
                if sched::is_resident(i) {
                    s.residents += 1;
                } else {
                    s.stray += 1;
                    if s.first_stray == usize::MAX {
                        s.first_stray = i;
                        s.stray_cpu = c;
                    }
                }
            }
            _ => {}
        }
    }
    // W3 P3（ADR-073）：进程与 Job 上同一条收尾律。两张表是全局的（不属于某个 CPU），
    // 所以不进上面的 CPU 循环；读数不取锁，理由写在 proc::proc_residual 的头注释里。
    let (pr, pf) = proc::proc_residual();
    s.procs = pr;
    s.first_proc = pf;
    let (jr, jf) = proc::job_residual();
    s.jobs = jr;
    s.first_job = jf;
    // VMO 与句柄（ADR-074 的 C9）：VMO 表在 VMM 内读，句柄表它自己那把锁内读，
    // 两把锁不嵌套（依次获取），所以这个扫描仍然不持任何锁进入下一段。
    let (vr, vf) = vmo::vmo_residual();
    s.vmos = vr;
    s.first_vmo = vf;
    s.handles = handles_live();
    s
}

fn run_ktests_and_finish() -> ! {
    // ADR-760 第三十三片诊断：这条函数自己的帧有多深。
    // `t_task_exit` 探针的 `entry` 读数是"进入用例时已经在多深"，
    // 两者相减才知道 42 KB 里有多少是**测试脚手架**、有多少是用例本身。
    //
    // 先登记启动上下文：`tasks[0].kstack_lo` 在此之前是 0，量具读不到数。
    // 这个登记本来就是启动路径欠的一步（今天第一个用到它的用例才补），
    // 放在这里语义正确：此刻 current 就是启动上下文。
    crate::sched::init_boot_task();
    if let Some((r, l)) = crate::sched::stack_where(cpu::self_slot()) {
        crate::log_info!("frame: run_ktests_and_finish 入口 rsp={:#x} lo={:#x} 差={}", r, l, r.wrapping_sub(l));
    }
    // ---- Stage4：跑用例并交付判定
    // P3b-2：先给 BSP 登记兜底 idle，再跑用例。有了它，"没有别人可换"不再是
    // "返回 prev 让 Done 任务永远占着 CPU"，而是切到 idle ⇒ reap 收得到那个槽（ADR-051）。
    let idle_ok = sched::init_idle();
    crate::log_info!("sched idle: 登记={} 下标={}", idle_ok, sched::idle_of(cpu::BSP_SLOT));
    #[cfg(feature = "aui-pair-input")]
    {
        let _ = calibrate_clock_once();
        if let Err(reason) = ktests::pair_input() {
            crate::log_warn!("双窗交互退出 {:?}", reason);
        }
        trap::halt_forever()
    }
    #[cfg(all(feature = "live-iso", not(feature = "aui-pair-input")))]
    {
        live_boot();
    }
    #[cfg(not(feature = "live-iso"))]
    {
    // P3a-2 的收尾不变量：**用例跑完时，任何在线 CPU 都不许留下"没登记的"可运行任务，
    // 也不许留下阻塞任务**。豁免只给启动路径显式登记的常驻工人（`finish_sweep` 的注释）。
    // 为什么这条值得当判据：残留的 ring3 自旋任务会让任何"关窗口让出"或"停掉唯一
    // tick 源"的动作变成整机静默（§111/§114a 两次挂死同一地址 RIP=0x100102040），
    // 而残留的 Blocked 内核工人占着等待槽与轮项（ADR-061）。
    // 它不是调度器的缺陷，是用例没把自己造的东西收干净——所以判据放在用例边界上，
    // 由这里点名是哪一条用例留下的、在哪个 CPU、首个槽号，而不是让每个用例各自扫一遍。
    if let Some((r, l)) = crate::sched::stack_where(cpu::self_slot()) {
        crate::log_info!("frame: run_all 调用前 rsp={:#x} 差={}", r, r.wrapping_sub(l));
    }
    let s = ktest::run_all(|name| {
        // 用例级栈量具（ADR-760 第三十二片）：**必须排在 `finish_sweep` 之前** ——
        // sweep 自己要走很深的一段（它扫调度器、进程表、Job 表），排在它后面就等于
        // 把 sweep 的栈也算进这条用例。读到的数还要顺手把空档重填哨兵，于是下一个
        // 用例读到的才是它**自己**的深度，而不是从建栈那一刻起的累计。
        match crate::sched::stack_case_mark(cpu::self_slot()) {
            Some((used, cap)) => crate::log_info!("stack: case={} used={}/{}", name, used, cap),
            // 没读到也必须说一声（ADR-760 第三十九片）：静默漏几条，读的人只会以为
            // 那几条用例都很浅。
            None => crate::log_info!("stack: case={} 无读数", name),
        }
        let sw = finish_sweep();
        if sw.blocked != 0 {
            crate::log_fatal!(
                "用例收尾不变量破坏：test={} 之后 cpu{} 仍有 {} 个阻塞任务（首个 #{}）⇒ 等待槽/轮项漏了",
                name, sw.blocked_cpu, sw.blocked, sw.first_blocked);
        }
        if sw.stray != 0 {
            crate::log_fatal!(
                "用例收尾不变量破坏：test={} 之后 cpu{} 仍有 {} 个未登记的可运行任务（首个 #{}，用户或内核工人在 `Task::resident` 名单之外）",
                name, sw.stray_cpu, sw.stray, sw.first_stray);
        }
        if sw.procs != 0 {
            crate::log_fatal!(
                "用例收尾不变量破坏：test={} 之后仍有 {} 个进程记录没交出去（首个 #{}）⇒ 僵尸走 proc_reap、没起线程的走 proc_discard",
                name, sw.procs, sw.first_proc);
        }
        if sw.jobs != 0 {
            crate::log_fatal!(
                "用例收尾不变量破坏：test={} 之后仍有 {} 个 Job 没销毁（首个 #{}，名下额度必须已清零）",
                name, sw.jobs, sw.first_job);
        }
        if sw.vmos != 0 {
            crate::log_fatal!(
                "用例收尾不变量破坏：test={} 之后仍有 {} 个 VMO 没归还（首个 #{}）⇒ 最后一个引用要 vmo_unref",
                name, sw.vmos, sw.first_vmo);
        }
        if sw.handles != 0 {
            crate::log_fatal!(
                "用例收尾不变量破坏：test={} 之后仍有 {} 个句柄没关（close 或 revoke_task）",
                name, sw.handles);
        }
        sw.stray == 0 && sw.blocked == 0 && sw.procs == 0 && sw.jobs == 0
            && sw.vmos == 0 && sw.handles == 0
    });
    crate::log_info!("ktests: total={} passed={} failed={} table_invalid={}", s.total, s.passed, s.failed, s.table_invalid);
    verdict_and_exit(s)
    }
}

/// ADR-796：把内核 `Frame` 接到 AUI 的 `PixelTarget`。只做一次像素打包，然后逐像素
/// `put_raw` 写进（双缓冲开启时是离屏 back buffer）；不引入裸指针、不新增 unsafe。
#[cfg(feature = "desktop-ui")]
struct FrameTarget<'a> {
    frame: &'a crate::frame::Frame,
    w: u16,
    h: u16,
}

#[cfg(feature = "desktop-ui")]
impl aui_core::PixelTarget for FrameTarget<'_> {
    fn size(&self) -> (aui_core::Px, aui_core::Px) {
        (aui_core::Px(self.w), aui_core::Px(self.h))
    }

    fn read_pixel(&self, x: u16, y: u16) -> Option<u32> {
        if x >= self.w || y >= self.h {
            return None;
        }
        let raw = self.frame.get(u64::from(x), u64::from(y)).ok()?;
        let masks = self.frame.masks();
        let mut rgb = 0u32;
        let mut i = 0usize;
        while i < 3 {
            let (size, shift) = masks[i];
            if size > 0 && shift < 32 {
                let bits = u32::from(size).min(31);
                let mask = (1u32 << bits) - 1;
                let c = (raw >> shift) & mask;
                let c8 = if bits >= 8 {
                    c >> (bits - 8)
                } else {
                    c << (8 - bits)
                };
                rgb |= (c8 & 0xFF) << (16 - i * 8);
            }
            i += 1;
        }
        Some(0xFF00_0000 | rgb)
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        if y >= self.h {
            return;
        }
        let x1 = x1.min(self.w);
        if x0 >= x1 {
            return;
        }
        let _ = self.frame.fill_span(x0, y, x1 - x0, rgba);
    }

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        let a8 = (argb >> 24) as u8;
        if a8 == 0 || y >= self.h {
            return;
        }
        let x1 = x1.min(self.w);
        if x0 >= x1 {
            return;
        }
        let rgb = argb & 0x00FF_FFFF;
        let mut x = x0;
        while x < x1 {
            let _ = self.frame.put_alpha(u64::from(x), u64::from(y), rgb, a8);
            x += 1;
        }
    }
}

/// ADR-796：AUI 桌面事件循环（`desktop-ui` 档）。
///
/// 返回 `false` 只发生在帧缓冲拿不到或几何为 0 —— 调用方据此回退既有文本产品档；
/// 成功进入画面后不会返回。不起 shell 用户任务，PS/2 字符环由桌面独占消费；
/// 指针移动 / 按下沿点击 / 右键 / 滚轮 / 键盘 / 每秒 uptime 全走 `Desktop` 的事件入口，
/// 每拍把返回的脏矩形裁剪重画后一次 `present()` 上屏。
#[cfg(feature = "desktop-ui")]
fn kernel_system_info() -> aui_desktop::SystemInfo {
    let total_mib = (mm::total_frames().saturating_mul(mm::PAGE) / (1024 * 1024)) as u32;
    let free_mib = (mm::free_frames().saturating_mul(mm::PAGE) / (1024 * 1024)) as u32;
    aui_desktop::SystemInfo {
        cpu_cores: cpu::online_count().min(usize::from(u16::MAX)) as u16,
        mem_total_mib: total_mib,
        mem_free_mib: free_mib.min(total_mib),
    }
}

/** ADR-811：把内核根文件系统真实用量桥接给设置页。 */
#[cfg(feature = "desktop-ui")]
fn kernel_storage_info() -> Result<aui_desktop::StorageInfo, crate::filesystem::vfs_ro::VfsError> {
    let u = crate::filesystem::usage::root_usage()?;
    Ok(aui_desktop::StorageInfo {
        mounted: true,
        read_only: true,
        total_bytes: u.total_bytes,
        data_bytes: u.data_bytes,
        files: u.files,
        dirs: u.dirs,
    })
}

/** ADR-829：把内核任务快照桥接给 AUI 任务监视器（零堆固定容量，逐行拷成 AUI 行）。 */
#[cfg(feature = "desktop-ui")]
fn kernel_task_snapshot() -> aui_desktop::TaskSnapshot {
    let mut rows = [crate::taskmon::TASKMON_ROW_EMPTY; crate::taskmon::TASKMON_ROWS];
    let mut sys = crate::taskmon::SysSnapshot {
        tsc: 0,
        uptime_ms: 0,
        cores: 0,
        mem_total_pages: 0,
        mem_free_pages: 0,
        tasks_total: 0,
        tasks_running: 0,
        tasks_runnable: 0,
        tasks_blocked: 0,
    };
    let n = crate::taskmon::snapshot(&mut rows, &mut sys);
    let mut snap = aui_desktop::TaskSnapshot {
        tsc: sys.tsc,
        uptime_ms: sys.uptime_ms,
        cores_online: sys.cores,
        mem_total_pages: sys.mem_total_pages,
        mem_free_pages: sys.mem_free_pages,
        tasks_total: sys.tasks_total,
        tasks_running: sys.tasks_running,
        tasks_runnable: sys.tasks_runnable,
        tasks_blocked: sys.tasks_blocked,
        row_len: n.min(aui_desktop::MON_TASKS) as u8,
        rows: [aui_desktop::MonTask::EMPTY; aui_desktop::MON_TASKS],
    };
    let count = snap.row_len as usize;
    let mut i = 0usize;
    while i < count {
        let r = rows[i];
        let mut name = [0u8; aui_desktop::MON_NAME_CAP];
        let mut k = 0usize;
        let nl = (r.name_len as usize).min(aui_desktop::MON_NAME_CAP);
        while k < nl {
            name[k] = r.name[k];
            k += 1;
        }
        snap.rows[i] = aui_desktop::MonTask {
            gidx: r.gidx,
            tid: r.tid,
            pid: r.pid,
            ppid: r.ppid,
            cpu: r.cpu,
            state: r.state,
            kind: r.kind,
            flags: r.flags,
            name_len: k as u8,
            name,
            threads: r.threads,
            mem_kb: r.mem_pages.saturating_mul(4),
            cpu_permille: 0,
            cycles: r.cpu_cycles,
            runs: r.runs,
        };
        i += 1;
    }
    snap
}

/// ADR-837：把内核 socket 表快照桥接给 AUI 连接页（零堆固定容量，不新增 syscall）。
#[cfg(feature = "desktop-ui")]
#[inline(never)]
fn apply_kernel_conn_snapshot(desktop: &mut aui_desktop::Desktop) -> aui_desktop::Update {
    let mut krows = [crate::network::socket::ConnRow::EMPTY; crate::network::socket::CONN_ROW_CAP];
    let (n, total) = crate::network::socket::snapshot_conns(&mut krows);
    let cap = n.min(aui_desktop::MON_CONN_CAP);
    let mut rows = [aui_desktop::ConnRow::EMPTY; aui_desktop::MON_CONN_CAP];
    let mut i = 0usize;
    while i < cap {
        let r = krows[i];
        rows[i] = aui_desktop::ConnRow {
            proto: r.proto,
            v6: r.v6,
            local: r.local,
            lport: r.lport,
            remote: r.remote,
            rport: r.rport,
            state: r.state,
        };
        i += 1;
    }
    let snap = aui_desktop::ConnSnapshot {
        len: cap as u8,
        total: total.min(u16::MAX as usize) as u16,
        rows,
    };
    desktop.apply_conn_snapshot(&snap)
}

/** ADR-812：把内核只读 FAT 根卷的真实目录项桥接给文件管理器（零堆快照）。 */
#[cfg(feature = "desktop-ui")]
fn fill_fs_dir(
    fs: &crate::filesystem::vfs_ro::ReadOnlyFs<'_>,
    dir: &crate::filesystem::vfs_ro::Entry,
    out: &mut aui_desktop::FsSnapshotDir,
) -> Result<(), crate::filesystem::vfs_ro::VfsError> {
    let mut cur = fs.dir_cursor(dir)?;
    while let Some(e) = fs.next_entry(&mut cur)? {
        if e.is_volume() {
            continue;
        }
        let name = e.display_name();
        if name == b"." || name == b".." {
            continue;
        }
        if let Ok(s) = core::str::from_utf8(name) {
            let _ = out.push(aui_desktop::FileEntry::from_fs(s, e.is_dir(), e.size, u8::MAX));
        }
    }
    Ok(())
}

/// Live 根卷的 Linux 风格目录树映射：`(slot, parent_slot, path, leaf_name)`。
/// `leaf_name` 用于父目录条目反查子槽位；根目录为空串。
#[cfg(feature = "desktop-ui")]
const FS_LINUX_DIRS: &[(u8, u8, &str, &str)] = &[
    (0, 0, "/", ""),
    (1, 0, "/bin", "bin"),
    (2, 0, "/etc", "etc"),
    (8, 0, "/home", "home"),
    (9, 0, "/lib", "lib"),
    (10, 0, "/sbin", "sbin"),
    (12, 0, "/tmp", "tmp"),
    (13, 0, "/usr", "usr"),
    (14, 0, "/var", "var"),
    (15, 8, "/home/aurora", "aurora"),
    (3, 15, "/home/aurora/Desktop", "Desktop"),
    (4, 15, "/home/aurora/Documents", "Documents"),
    (5, 15, "/home/aurora/Downloads", "Downloads"),
    (6, 15, "/home/aurora/Pictures", "Pictures"),
    (7, 15, "/home/aurora/Music", "Music"),
    (16, 13, "/usr/bin", "bin"),
    (17, 14, "/var/log", "log"),
];

#[cfg(feature = "desktop-ui")]
fn fs_linux_child_slot(parent_slot: u8, name: &str) -> u8 {
    let mut i = 0usize;
    while i < FS_LINUX_DIRS.len() {
        let (slot, parent, _path, leaf) = FS_LINUX_DIRS[i];
        if parent == parent_slot && !leaf.is_empty() && name.eq_ignore_ascii_case(leaf) {
            return slot;
        }
        i += 1;
    }
    u8::MAX
}

#[cfg(feature = "desktop-ui")]
fn build_root_fs_part(
    fs: &crate::filesystem::vfs_ro::ReadOnlyFs<'_>,
) -> Result<(aui_desktop::FsSnapshot, usize, usize), crate::filesystem::vfs_ro::VfsError> {
    let mut snap = aui_desktop::FsSnapshot::empty();
    snap.mounted = true;
    snap.read_only = true;
    let mut root_n = 0usize;
    let mut docs_n = 0usize;
    let mut i = 0usize;
    while i < FS_LINUX_DIRS.len() {
        let (slot, parent, path, _leaf) = FS_LINUX_DIRS[i];
        i += 1;
        let entry = if path == "/" {
            fs.root()
        } else {
            match fs.lookup(path) {
                Ok(e) => e,
                Err(_) => continue,
            }
        };
        if !entry.is_dir() {
            continue;
        }
        let mut dir = aui_desktop::FsSnapshotDir::empty(slot, parent);
        let mut cur = fs.dir_cursor(&entry)?;
        while let Some(e) = fs.next_entry(&mut cur)? {
            if e.is_volume() {
                continue;
            }
            let name = e.display_name();
            if name == b"." || name == b".." {
                continue;
            }
            if let Ok(s) = core::str::from_utf8(name) {
                let child = if e.is_dir() {
                    fs_linux_child_slot(slot, s)
                } else {
                    u8::MAX
                };
                let _ = dir.push(aui_desktop::FileEntry::from_fs(s, e.is_dir(), e.size, child));
            }
        }
        if slot == aui_desktop::FileDir::Root.index() {
            root_n = dir.len();
        } else if slot == aui_desktop::FileDir::Documents.index() {
            docs_n = dir.len();
        }
        snap.push_dir(dir);
    }
    Ok((snap, root_n, docs_n))
}

#[cfg(feature = "desktop-ui")]
fn kernel_fs_snapshot(
) -> Result<(aui_desktop::FsSnapshot, usize, usize, usize, bool), crate::filesystem::vfs_ro::VfsError> {
    // ADR-883：文件管理器根与 `fs_open` 根一致（原先写死常量 `fs_open::PORT`，现跟随运行期根与分区视图）。
    let (mut snap, root_n, docs_n) = crate::filesystem::fs_open::with_root_block(|b| {
        let fs = crate::filesystem::vfs_ro::ReadOnlyFs::mount(b)?;
        build_root_fs_part(&fs)
    })?;
    // ADR-838：口 4 的 `/w` 可写卷（FAT32 8.3 单层根目录）；无数据盘时槽位缺省。
    let mut w_n = 0usize;
    let mut w_mounted = false;
    if let Ok(wfs) = crate::filesystem::fs_rw::mount() {
        let mut w_dir = aui_desktop::FsSnapshotDir::empty(
            aui_desktop::FileDir::Usb.index(),
            aui_desktop::FileDir::Root.index(),
        );
        w_dir.writable = true;
        let wroot = wfs.root();
        if fill_fs_dir(&wfs, &wroot, &mut w_dir).is_ok() {
            w_n = w_dir.len();
            snap.push_dir(w_dir);
            w_mounted = true;
            snap.read_only = false;
        }
    }
    Ok((snap, root_n, docs_n, w_n, w_mounted))
}

#[cfg(feature = "desktop-ui")]
fn apply_kernel_input_settings() {
    let input = crate::sysctl::input();
    crate::mouse::set_pointer_speed_permille(input.pointer_speed_permille);
    crate::mouse::set_primary_button_left(input.primary_button_left);
}

#[cfg(feature = "desktop-ui")]
#[inline(never)]
fn apply_kernel_fs_snapshot(desktop: &mut aui_desktop::Desktop) -> aui_desktop::Update {
    match kernel_fs_snapshot() {
        Ok((snap, root_n, docs_n, w_n, w_mounted)) => {
            let upd = desktop.apply_fs_snapshot(&snap);
            crate::log_info!(
                "desktop-ui: 文件管理器已接入内核 FAT32 根卷 根目录={}项 文档目录={}项 只读=true",
                root_n,
                docs_n
            );
            if w_mounted {
                crate::log_info!("desktop-ui: 文件管理器已接入 /w 可写卷 文件={}项 可写=true", w_n);
            }
            upd
        }
        Err(e) => {
            let snap = aui_desktop::FsSnapshot::empty();
            let upd = desktop.apply_fs_snapshot(&snap);
            crate::log_warn!("desktop-ui: 文件管理器读取真实根卷失败 {:?}（显示未挂载）", e);
            upd
        }
    }
}

/// 只向 /w 新建编辑器副本。锁覆盖查重、空间预检、写入、同步和独立回读。
/// FAT32 没有可靠的替换事务，不删除既有文件。设备出错时新副本可能不完整。
#[cfg(feature = "desktop-ui")]
#[inline(never)]
fn save_editor_copy(copy: &mut aui_desktop::EditorSave<'_>) -> Result<(), aui_desktop::EditorSaveError> {
    use aui_desktop::EditorSaveError as Error;
    use crate::filesystem::{fat32, fs_rw, fsw_lock, vfs_ro};
    use vfs_ro::VfsError;

    let _guard = fsw_lock::lock().ok_or(Error::Unavailable)?;
    let disk = fs_rw::disk();
    let volume = fat32::Volume::mount(disk).map_err(|_| Error::Unavailable)?;
    let v = &volume.bpb;
    if v.fat_type != fat32::FatType::Fat32 {
        return Err(Error::Unavailable);
    }
    match vfs_ro::lookup(disk, v, copy.path()) {
        Ok(_) => return Err(Error::Exists),
        Err(VfsError::NotFound) => {}
        Err(_) => return Err(Error::Io),
    }
    // append_in_dir 在整次追加成功后才写首簇。预先按分配器的范围核实空闲簇，
    // 防止写到中途才发现空间不足，留下没有目录项引用的簇链。
    let mut need = copy.bytes().len().div_ceil(v.cluster_bytes);
    for c in fat32::MIN_CLUSTER..=v.max_good_cluster {
        if need == 0 || u64::from(c - fat32::MIN_CLUSTER) >= v.clusters {
            break;
        }
        if volume.fat_next(c).map_err(|_| Error::Io)? == 0 {
            need -= 1;
        }
    }
    if need != 0 {
        return Err(Error::NoSpace);
    }
    let name = copy.name().as_bytes();
    vfs_ro::create_in_dir(disk, v, v.root_cluster, name).map_err(|e| match e {
        VfsError::AlreadyExists => Error::Exists,
        VfsError::DirFull => Error::NoSpace,
        _ => Error::Io,
    })?;
    let written = vfs_ro::append_in_dir(disk, v, v.root_cluster, name, copy.bytes())
        .map_err(|_| Error::Io)?;
    disk.flush().map_err(|_| Error::Io)?;

    // 重新挂载。裸 lookup 与 read_disk 均不走目录项或内容缓存，包括空文件。
    let reopened = fs_rw::mount().map_err(|_| Error::Io)?;
    let entry = vfs_ro::lookup(disk, &reopened.bpb(), copy.path()).map_err(|_| Error::Io)?;
    let mut cursor = reopened.open(&entry).map_err(|_| Error::Io)?;
    copy.verify(written, |buf| {
        vfs_ro::read_disk(disk, &mut cursor, buf).map_err(|_| Error::Io)
    })
}

/// ADR-838：文件管理器发来的 `/w` 可写卷动作 → 内核 FAT32 8.3 写原语，成功后回填快照。
#[cfg(feature = "desktop-ui")]
#[inline(never)]
fn apply_kernel_files_action(
    desktop: &mut aui_desktop::Desktop,
    action: aui_desktop::FilesAction,
) -> aui_desktop::Update {
    let name = action.name_bytes();
    let ok_name = core::str::from_utf8(name).unwrap_or("?");
    let mut res: Result<(), &'static str> = Ok(());
    if name.is_empty() || core::str::from_utf8(name).is_err() {
        res = Err("文件名超过 FAT 8.3 限制");
    } else if let Some(_guard) = crate::filesystem::fsw_lock::lock() {
        match crate::filesystem::fs_rw::mount() {
            Ok(fs) => {
                let bpb = fs.bpb();
                let root = fs.root();
                let disk = crate::filesystem::fs_rw::disk();
                match action {
                    aui_desktop::FilesAction::CreateFile { .. } => {
                        match crate::filesystem::vfs_ro::create_in_dir(
                            disk,
                            &bpb,
                            root.first_cluster,
                            name,
                        ) {
                            Ok(_) => {}
                            Err(crate::filesystem::vfs_ro::VfsError::AlreadyExists) => {
                                res = Err("同名文件已存在")
                            }
                            Err(_) => res = Err("创建文件失败"),
                        }
                    }
                    aui_desktop::FilesAction::Delete { .. } => {
                        let mut pbuf = [0u8; 16];
                        pbuf[0] = b'/';
                        pbuf[1..1 + name.len()].copy_from_slice(name);
                        let sub = core::str::from_utf8(&pbuf[..1 + name.len()]).unwrap_or("");
                        match fs.lookup(sub) {
                            Ok(e) if e.is_dir() => res = Err("可写卷暂不支持删除目录"),
                            Ok(_) => {
                                if crate::filesystem::vfs_ro::unlink_in_dir(
                                    disk,
                                    &bpb,
                                    root.first_cluster,
                                    name,
                                )
                                .is_err()
                                {
                                    res = Err("删除文件失败");
                                }
                            }
                            Err(_) => res = Err("文件不存在"),
                        }
                    }
                }
            }
            Err(_) => res = Err("可写卷 /w 未挂载"),
        }
    } else {
        res = Err("可写卷忙，请稍后重试");
    }
    let mut upd = apply_kernel_fs_snapshot(desktop);
    match res {
        Ok(()) => {
            crate::log_info!("desktop-ui: 文件管理器 /w 动作 name={} result=ok", ok_name);
            upd.merge(desktop.note_files_action(true, if matches!(action, aui_desktop::FilesAction::CreateFile { .. }) {
                "已新建文本文档"
            } else {
                "已删除文件"
            }));
        }
        Err(msg) => {
            crate::log_info!("desktop-ui: 文件管理器 /w 动作 name={} result=err({})", ok_name, msg);
            upd.merge(desktop.note_files_action(false, msg));
        }
    }
    upd
}

/// ADR-839：性能快照桥接（taskmon 每核累计 + root_usage + virtio 网卡收发）。
#[cfg(feature = "desktop-ui")]
#[inline(never)]
fn kernel_perf_snapshot() -> aui_desktop::PerfSnapshot {
    let mut kp = crate::taskmon::PERFMON_SNAPSHOT_EMPTY;
    crate::taskmon::snapshot_perf(&mut kp);
    let mut snap = aui_desktop::PerfSnapshot::EMPTY;
    snap.tsc = kp.tsc;
    snap.uptime_ms = kp.uptime_ms;
    snap.cores_online = kp.cores;
    let ncpu = (kp.cores as usize)
        .min(aui_desktop::MON_CORES)
        .min(crate::taskmon::PERFMON_CORES);
    let mut i = 0usize;
    while i < ncpu {
        snap.core_busy[i] = kp.core_busy[i];
        i += 1;
    }
    snap.mem_total_pages = kp.mem_total_pages;
    snap.mem_free_pages = kp.mem_free_pages;
    match crate::filesystem::usage::root_usage() {
        Ok(u) => {
            snap.root_mounted = true;
            snap.root_read_only = true;
            snap.root_total_bytes = u.total_bytes;
            snap.root_used_bytes = u.data_bytes;
            snap.root_files = u.files;
            snap.root_dirs = u.dirs;
        }
        Err(_) => {}
    }
    if let Some(info) = crate::virtio::net_info() {
        snap.net_present = true;
        snap.net_mac = info.mac;
        let (ip, _gw, _mask, _dns) = crate::virtio::net_routes();
        snap.net_ip = ip;
    }
    let tr = crate::virtio::net_traffic();
    snap.net_rx_bytes = tr.rx_bytes;
    snap.net_tx_bytes = tr.tx_bytes;
    snap.net_rx_packets = tr.rx_packets;
    snap.net_tx_packets = tr.tx_packets;
    snap
}

/// ADR-840：内核服务注册表位图（AuroraFS/AuroraNet/AuroraDisplay/AuroraClock）。
#[cfg(feature = "desktop-ui")]
#[inline(never)]
fn kernel_service_snapshot() -> aui_desktop::ServiceSnapshot {
    let mut mask = 0u8;
    if crate::filesystem::usage::root_usage().is_ok() {
        mask |= 1 << 0;
    }
    if crate::virtio::net_info().is_some() {
        mask |= 1 << 1;
    }
    mask |= 1 << 2;
    if crate::tsc::now() != 0 {
        mask |= 1 << 3;
    }
    aui_desktop::ServiceSnapshot {
        running_mask: mask,
        total: aui_desktop::LIVE_SVC_COUNT as u8,
    }
}

/// ADR-840：内核启动阶段位图（根卷 / 网络 / 桌面外壳 / 时钟 / 可写卷）。
#[cfg(feature = "desktop-ui")]
#[inline(never)]
fn kernel_startup_snapshot() -> aui_desktop::StartupSnapshot {
    let mut mask = 0u8;
    if crate::filesystem::usage::root_usage().is_ok() {
        mask |= 1 << 0;
    }
    if crate::virtio::net_info().is_some() {
        mask |= 1 << 1;
    }
    mask |= 1 << 2;
    if crate::tsc::now() != 0 {
        mask |= 1 << 3;
    }
    if crate::filesystem::fs_rw::mount().is_ok() {
        mask |= 1 << 4;
    }
    aui_desktop::StartupSnapshot {
        active_mask: mask,
        len: aui_desktop::LIVE_STARTUP_COUNT as u8,
    }
}

/// ADR-840：从 `/w/HISTORY.DAT` 读回 30 天历史（368 字节；缺失/损坏返回 None）。
#[cfg(feature = "desktop-ui")]
#[inline(never)]
fn history_load() -> Option<crate::taskmon::HistoryTable> {
    let _guard = crate::filesystem::fsw_lock::lock()?;
    let fs = crate::filesystem::fs_rw::mount().ok()?;
    let e = fs.lookup("/HISTORY.DAT").ok()?;
    if e.size < crate::taskmon::HISTORY_FILE_BYTES as u32 {
        return None;
    }
    let mut cur = fs.open(&e).ok()?;
    let mut buf = [0u8; crate::taskmon::HISTORY_FILE_BYTES];
    let mut n = 0usize;
    while n < buf.len() {
        match fs.read(&mut cur, &mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    if n < buf.len() {
        return None;
    }
    crate::taskmon::HistoryTable::decode(&buf)
}

/// ADR-840：把 30 天历史落盘到 `/w/HISTORY.DAT`（unlink + create + append，全在 FSW 锁内）。
#[cfg(feature = "desktop-ui")]
#[inline(never)]
fn history_save(t: &crate::taskmon::HistoryTable) -> bool {
    use crate::filesystem::vfs_ro::{
        append_in_dir, create_in_dir, seek_disk, unlink_in_dir, write_at, VfsError,
    };
    let Some(_guard) = crate::filesystem::fsw_lock::lock() else {
        return false;
    };
    let Ok(fs) = crate::filesystem::fs_rw::mount() else {
        return false;
    };
    let bpb = fs.bpb();
    let root = fs.root();
    let disk = crate::filesystem::fs_rw::disk();
    let name = b"HISTORY.DAT";
    let mut bytes = [0u8; crate::taskmon::HISTORY_FILE_BYTES];
    let n = t.encode(&mut bytes);
    if n != crate::taskmon::HISTORY_FILE_BYTES {
        return false;
    }
    // 已有 368B 文件时原位覆写：先写记录区、最后写文件头，避免 unlink 后中途掉电丢整份历史。
    if let Ok(e) = fs.lookup("/HISTORY.DAT") {
        if e.size == crate::taskmon::HISTORY_FILE_BYTES as u32 {
            let Ok(mut cur) = fs.open(&e) else {
                return false;
            };
            let rec_off = crate::taskmon::HISTORY_HEADER_BYTES;
            if seek_disk(disk, &mut cur, rec_off as u32).is_err() {
                return false;
            }
            if write_at(disk, &mut cur, &bytes[rec_off..n]).is_err() {
                return false;
            }
            if seek_disk(disk, &mut cur, 0).is_err() {
                return false;
            }
            return write_at(disk, &mut cur, &bytes[..rec_off]).is_ok();
        }
    }
    // 首次落盘或旧文件长度不符：unlink + create + append。
    match unlink_in_dir(disk, &bpb, root.first_cluster, name) {
        Ok(()) => {}
        Err(VfsError::NotFound) => {}
        Err(_) => return false,
    }
    if create_in_dir(disk, &bpb, root.first_cluster, name).is_err() {
        return false;
    }
    append_in_dir(disk, &bpb, root.first_cluster, name, &bytes[..n]).is_ok()
}

/// ADR-840：把内核历史表转成 AUI 紧凑视图。
#[cfg(feature = "desktop-ui")]
fn kernel_history_snapshot(
    t: &crate::taskmon::HistoryTable,
    writable: bool,
    persisted: bool,
) -> aui_desktop::HistorySnapshot {
    let mut snap = aui_desktop::HistorySnapshot::EMPTY;
    let n = (t.len as usize).min(aui_desktop::MON_DAYS);
    snap.len = n as u8;
    let mut i = 0usize;
    while i < n {
        let r = t.rows[i];
        snap.rows[i] = aui_desktop::HistoryRow {
            day: r.day,
            cpu_pct: r.cpu_pct,
            mem_pct: r.mem_pct,
            disk_pct: r.disk_pct,
            tasks: r.tasks.min(u8::MAX as u16) as u8,
        };
        i += 1;
    }
    snap.writable = writable;
    snap.persisted = persisted;
    snap
}

/// ADR-840：用两拍 PerfSnapshot 差分估算 CPU 平均占用%，并取内存/根卷/任务数写一条历史样本。
#[cfg(feature = "desktop-ui")]
fn history_record_sample(
    t: &mut crate::taskmon::HistoryTable,
    perf: &aui_desktop::PerfSnapshot,
    prev_tsc: u64,
    prev_busy: &[u64; aui_desktop::MON_CORES],
    tasks: u16,
) {
    let mut cpu = 0u8;
    if prev_tsc != 0 && perf.tsc > prev_tsc {
        let dt = perf.tsc - prev_tsc;
        let online = (perf.cores_online as usize)
            .min(aui_desktop::MON_CORES)
            .max(1) as u128;
        let mut delta = 0u64;
        let mut c = 0usize;
        while c < aui_desktop::MON_CORES {
            delta = delta.saturating_add(perf.core_busy[c].saturating_sub(prev_busy[c]));
            c += 1;
        }
        cpu = ((delta as u128 * 100) / (dt as u128 * online)).min(100) as u8;
    }
    let mem = if perf.mem_total_pages > 0 {
        let used = perf.mem_total_pages.saturating_sub(perf.mem_free_pages);
        ((used as u128 * 100) / perf.mem_total_pages as u128).min(100) as u8
    } else {
        0
    };
    let disk = if perf.root_mounted && perf.root_total_bytes > 0 {
        ((perf.root_used_bytes as u128 * 100) / perf.root_total_bytes as u128).min(100) as u8
    } else {
        0
    };
    t.record(cpu, mem, disk, tasks);
}

/// ADR-814 后续：文件管理器点开的真实文件从只读 FAT32 根卷/文档目录读出并交给编辑器。
///
/// 只读：根卷没有可写路径，因此打开后编辑器处于只读状态（保存会被提示拦截）；
/// 缓冲放在 `#[inline(never)]` helper 的栈帧里，不撑大 `desktop_ui_loop` 主帧。
#[cfg(feature = "desktop-ui")]
#[inline(never)]
fn desktop_editor_handle(
    desktop: &mut aui_desktop::Desktop,
    req: aui_desktop::OpenFileRequest,
) -> aui_desktop::Update {
    use crate::filesystem::vfs::AhciDisk;
    use crate::filesystem::vfs_ro::{Entry, ReadOnlyFs};
    let name = req.name();
    let fail = |desktop: &mut aui_desktop::Desktop, msg: &'static str| {
        crate::log_warn!("desktop-ui: 编辑器打开失败 {}：{}", name, msg);
        desktop.fail_editor_file(req, msg)
    };
    let disk = AhciDisk { port: crate::filesystem::fs_open::PORT };
    let mounted = if desktop.editor_on_data_volume() {
        crate::filesystem::fs_rw::mount()
    } else {
        ReadOnlyFs::mount(&disk)
    };
    let fs = match mounted {
        Ok(fs) => fs,
        Err(_) if desktop.editor_on_data_volume() => return fail(desktop, "可写卷 /w 未挂载"),
        Err(_) => return fail(desktop, "只读卷：无法挂载根卷"),
    };
    let root = fs.root();
    let want = name.as_bytes();
    let mut found: Option<Entry> = None;
    if req.docs {
        let mut cur = match fs.dir_cursor(&root) {
            Ok(c) => c,
            Err(_) => return fail(desktop, "只读卷：目录读取失败"),
        };
        let mut docs_dir: Option<Entry> = None;
        loop {
            match fs.next_entry(&mut cur) {
                Ok(Some(e)) => {
                    let n = e.display_name();
                    if e.is_dir()
                        && (n.eq_ignore_ascii_case(b"DOCS") || n.eq_ignore_ascii_case(b"Documents"))
                    {
                        docs_dir = Some(e);
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => return fail(desktop, "只读卷：目录读取失败"),
            }
        }
        let Some(dir) = docs_dir else {
            return fail(desktop, "只读卷：没有文档目录");
        };
        let mut dc = match fs.dir_cursor(&dir) {
            Ok(c) => c,
            Err(_) => return fail(desktop, "只读卷：目录读取失败"),
        };
        loop {
            match fs.next_entry(&mut dc) {
                Ok(Some(e)) => {
                    if !e.is_dir() && e.display_name() == want {
                        found = Some(e);
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => return fail(desktop, "只读卷：目录读取失败"),
            }
        }
    } else {
        let mut cur = match fs.dir_cursor(&root) {
            Ok(c) => c,
            Err(_) => return fail(desktop, "只读卷：目录读取失败"),
        };
        loop {
            match fs.next_entry(&mut cur) {
                Ok(Some(e)) => {
                    if !e.is_dir() && e.display_name() == want {
                        found = Some(e);
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => return fail(desktop, "只读卷：目录读取失败"),
            }
        }
    }
    let Some(entry) = found else {
        return fail(desktop, "只读卷：找不到该文件");
    };
    let size = entry.size;
    if size > aui_desktop::ED_MAX_OPEN_BYTES {
        return fail(desktop, "文件超过 512 MiB 打开上限");
    }
    if size as usize > aui_desktop::ED_BUF {
        let mut cur = match fs.open(&entry) {
            Ok(c) => c,
            Err(_) => return fail(desktop, "只读卷：打开文件失败"),
        };
        let mut buf = [0u8; aui_desktop::ED_BUF];
        let mut n = 0usize;
        while n < aui_desktop::ED_BUF {
            match fs.read(&mut cur, &mut buf[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(_) => return fail(desktop, "只读卷：读取失败"),
            }
        }
        let mut len = n;
        if size as usize > n {
            if let Some(pos) = buf[..n].iter().rposition(|&b| b == b'\n') {
                len = pos + 1;
            } else {
                len = desktop_editor_trim_utf8(&buf[..n], n);
            }
        }
        let at_eof = len as u32 >= size;
        match core::str::from_utf8(&buf[..len]) {
            Ok(s) => {
                let up = desktop.apply_editor_paged_first(req, s, 0, 0, true, size, at_eof);
                crate::log_info!(
                    "desktop-ui: 大文件只读分页打开 {}（{} 字节，首页 {} 字节）",
                    name,
                    size,
                    len
                );
                up
            }
            Err(_) => fail(desktop, "文件不是 UTF-8 文本"),
        }
    } else {
        let mut cur = match fs.open(&entry) {
            Ok(c) => c,
            Err(_) => return fail(desktop, "只读卷：打开文件失败"),
        };
        let mut buf = [0u8; aui_desktop::ED_BUF];
        let mut n = 0usize;
        while n < size as usize {
            match fs.read(&mut cur, &mut buf[n..size as usize]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(_) => return fail(desktop, "只读卷：读取失败"),
            }
        }
        if n != size as usize {
            return fail(desktop, "读取失败：文件不完整");
        }
        match core::str::from_utf8(&buf[..n]) {
            Ok(s) => {
                let up = desktop.apply_editor_file(req, s);
                if !desktop.editor_on_data_volume() {
                    crate::log_info!("desktop-ui: 编辑器已打开 {}（{} 字节，只读=true）", name, n);
                }
                up
            }
            Err(_) => fail(desktop, "文件不是 UTF-8 文本"),
        }
    }
}

/// 把页尾被缓冲上限切断的 UTF-8 尾字节退到完整字符边界；全页非法时返回 0。
#[cfg(feature = "desktop-ui")]
fn desktop_editor_trim_utf8(buf: &[u8], mut len: usize) -> usize {
    while len > 0 && core::str::from_utf8(&buf[..len]).is_err() {
        len -= 1;
    }
    len
}

/// 大文件只读分页：按 `EditorPageRequest` 从只读 FAT32 根卷/文档目录读下一窗口。
#[cfg(feature = "desktop-ui")]
#[inline(never)]
fn desktop_editor_page_handle(
    desktop: &mut aui_desktop::Desktop,
    req: aui_desktop::EditorPageRequest,
) -> aui_desktop::Update {
    use crate::filesystem::vfs::AhciDisk;
    use crate::filesystem::vfs_ro::{Entry, ReadOnlyFs};
    let file = req.file;
    let name = file.name();
    let fail = |desktop: &mut aui_desktop::Desktop, msg: &'static str| {
        crate::log_warn!("desktop-ui: 大文件分页失败 {}：{}", name, msg);
        desktop.note_editor_page_failure(msg)
    };
    let disk = AhciDisk { port: crate::filesystem::fs_open::PORT };
    let mounted = if desktop.editor_on_data_volume() {
        crate::filesystem::fs_rw::mount()
    } else {
        ReadOnlyFs::mount(&disk)
    };
    let fs = match mounted {
        Ok(fs) => fs,
        Err(_) if desktop.editor_on_data_volume() => return fail(desktop, "可写卷 /w 未挂载"),
        Err(_) => return fail(desktop, "分页失败：无法挂载根卷"),
    };
    let root = fs.root();
    let want = name.as_bytes();
    let mut found: Option<Entry> = None;
    if file.docs {
        let mut cur = match fs.dir_cursor(&root) {
            Ok(c) => c,
            Err(_) => return fail(desktop, "分页失败：目录读取失败"),
        };
        let mut docs_dir: Option<Entry> = None;
        loop {
            match fs.next_entry(&mut cur) {
                Ok(Some(e)) => {
                    let n = e.display_name();
                    if e.is_dir()
                        && (n.eq_ignore_ascii_case(b"DOCS") || n.eq_ignore_ascii_case(b"Documents"))
                    {
                        docs_dir = Some(e);
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => return fail(desktop, "分页失败：目录读取失败"),
            }
        }
        let Some(dir) = docs_dir else {
            return fail(desktop, "分页失败：没有文档目录");
        };
        let mut dc = match fs.dir_cursor(&dir) {
            Ok(c) => c,
            Err(_) => return fail(desktop, "分页失败：目录读取失败"),
        };
        loop {
            match fs.next_entry(&mut dc) {
                Ok(Some(e)) => {
                    if !e.is_dir() && e.display_name() == want {
                        found = Some(e);
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => return fail(desktop, "分页失败：目录读取失败"),
            }
        }
    } else {
        let mut cur = match fs.dir_cursor(&root) {
            Ok(c) => c,
            Err(_) => return fail(desktop, "分页失败：目录读取失败"),
        };
        loop {
            match fs.next_entry(&mut cur) {
                Ok(Some(e)) => {
                    if !e.is_dir() && e.display_name() == want {
                        found = Some(e);
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => return fail(desktop, "分页失败：目录读取失败"),
            }
        }
    }
    let Some(entry) = found else {
        return fail(desktop, "分页失败：找不到该文件");
    };
    let size = entry.size;
    let mut cur = match fs.open(&entry) {
        Ok(c) => c,
        Err(_) => return fail(desktop, "分页失败：打开文件失败"),
    };
    let want_off = req.offset.min(size);
    // `align_start`：多读 offset 前一个字节，只有它确实是换行时才说明 offset 本身
    // 已在行首——否则跳过一个整行（Ctrl+End 恰好落在行首时会丢首行）。
    let read_off = if req.align_start && want_off > 0 {
        want_off - 1
    } else {
        want_off
    };
    if fs.seek(&mut cur, read_off).is_err() {
        return fail(desktop, "分页失败：定位失败");
    }
    // align_start 需要多看 offset 前一个字节，所以多读 1 字节，保证对齐后仍能取满 ED_BUF。
    let cap = if req.align_start && want_off > 0 {
        aui_desktop::ED_BUF + 1
    } else {
        aui_desktop::ED_BUF
    };
    let mut buf = [0u8; aui_desktop::ED_BUF + 1];
    let mut n = 0usize;
    while n < cap {
        match fs.read(&mut cur, &mut buf[n..cap]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return fail(desktop, "分页失败：读取失败"),
        }
    }
    let mut skip = 0usize;
    if req.align_start && want_off > 0 && n > 0 {
        if buf[0] == b'\n' {
            skip = 1;
        } else if let Some(pos) = buf[1..n].iter().position(|&b| b == b'\n') {
            skip = pos + 2;
        } else {
            skip = 1;
        }
    }
    let base = read_off.saturating_add(skip as u32);
    let avail = n.saturating_sub(skip);
    let more = base.saturating_add(avail as u32) < size;
    let mut len = avail;
    if more {
        if let Some(pos) = buf[skip..n].iter().rposition(|&b| b == b'\n') {
            len = pos + 1;
        } else {
            len = desktop_editor_trim_utf8(&buf[skip..n], avail);
        }
    }
    let at_eof = base.saturating_add(len as u32) >= size;
    match core::str::from_utf8(&buf[skip..skip + len]) {
        Ok(s) => {
            let up = desktop.apply_editor_paged_page(
                req.back,
                req.scroll_to_end,
                s,
                base,
                req.line_base,
                req.lines_known,
                size,
                at_eof,
            );
            crate::log_info!(
                "desktop-ui: 大文件分页 {} base={} len={} eof={}",
                name,
                base,
                len,
                at_eof
            );
            up
        }
        Err(_) => fail(desktop, "分页失败：内容不是 UTF-8 文本"),
    }
}

/// ADR-820：AUI 终端的内核侧 CLI（对齐无 UI 文件产品档 `user/shell` 的命令面）。
///
/// 终端窗口只负责回显/历史/输入行；回车后的命令在这里执行，数据全来自内核真实接口
/// （只读 FAT32 根卷、PCI 枚举、网络配置/ARP 表、串口日志环、进程表、帧账本、时钟），
/// 输出经 `Desktop::term_output` 流式喂回滚动区。文案与 `user/shell` 的 Linux 风格
/// 输出同形。挂在 `desktop-ui` 档的**内联模块**里，不新增顶层 `mod`（无需 module-interfaces 登记）。
#[cfg(feature = "desktop-ui")]
mod term_cli {
    use aui_desktop::{Desktop, TermRequest, Update};

    use crate::filesystem::vfs::AhciDisk;
    use crate::filesystem::vfs_ro::{self, ReadOnlyFs, VfsError};
    use crate::filesystem::{fs_rw, fsw_lock};

    /// 入口：执行一条命令并把输出喂回终端，返回终端内容区脏矩形。
    #[derive(Clone, Copy)]
    pub(super) enum CliTarget {
        Terminal,
        Editor,
    }

    #[inline(never)]
    pub(super) fn handle(d: &mut Desktop, req: TermRequest, target: CliTarget) -> Update {
        let line = req.command();
        let cwd = req.cwd();
        let mut upd = run(d, line, cwd, target);
        upd.merge(match target {
            CliTarget::Terminal => d.term_finish(),
            CliTarget::Editor => d.editor_cli_finish(),
        });
        upd
    }

    /// 输出写入器：把 `Desktop` 的终端流接口包成 `put_*` 风格的小工具。
    struct Em<'a> {
        d: &'a mut Desktop,
        upd: Update,
        target: CliTarget,
    }

    impl<'a> Em<'a> {
        fn out(&mut self, b: &[u8]) {
            match self.target {
                CliTarget::Terminal => self.d.term_output(b),
                CliTarget::Editor => self.d.editor_cli_output(b),
            }
        }
        fn s(&mut self, s: &str) {
            self.out(s.as_bytes());
        }
        fn b(&mut self, b: &[u8]) {
            self.out(b);
        }
        fn ch(&mut self, c: u8) {
            self.out(&[c]);
        }
        fn nl(&mut self) {
            self.out(b"\n");
        }
        fn clear(&mut self) {
            let u = match self.target {
                CliTarget::Terminal => self.d.term_clear(),
                CliTarget::Editor => self.d.editor_cli_clear(),
            };
            self.merge(u);
        }
        fn set_cwd(&mut self, path: &str) {
            let u = match self.target {
                CliTarget::Terminal => self.d.term_set_cwd(path),
                CliTarget::Editor => self.d.editor_cli_set_cwd(path),
            };
            self.merge(u);
        }
        fn exit(&mut self) {
            let u = match self.target {
                CliTarget::Terminal => self.d.term_close_window(),
                CliTarget::Editor => self.d.editor_cli_exit(),
            };
            self.merge(u);
        }
        fn u(&mut self, mut v: u64) {
            let mut tmp = [0u8; 20];
            let mut n = 0usize;
            if v == 0 {
                self.ch(b'0');
                return;
            }
            while v > 0 && n < 20 {
                tmp[n] = b'0' + (v % 10) as u8;
                v /= 10;
                n += 1;
            }
            while n > 0 {
                n -= 1;
                self.ch(tmp[n]);
            }
        }
        /// 右对齐到 `width` 列（左侧补空格）。
        fn uw(&mut self, v: u64, width: usize) {
            let mut tmp = [0u8; 20];
            let mut n = 0usize;
            let mut x = v;
            if x == 0 {
                tmp[0] = b'0';
                n = 1;
            } else {
                while x > 0 && n < 20 {
                    tmp[n] = b'0' + (x % 10) as u8;
                    x /= 10;
                    n += 1;
                }
            }
            let mut pad = width.saturating_sub(n);
            while pad > 0 {
                self.ch(b' ');
                pad -= 1;
            }
            while n > 0 {
                n -= 1;
                self.ch(tmp[n]);
            }
        }
        /// 左侧零填充到 `width` 列（`uptime` 微秒 / 时间字段）。
        fn u0(&mut self, mut v: u64, width: usize) {
            let mut tmp = [0u8; 20];
            let mut n = 0usize;
            loop {
                tmp[n] = b'0' + (v % 10) as u8;
                v /= 10;
                n += 1;
                if v == 0 || n == 20 {
                    break;
                }
            }
            let mut pad = width.saturating_sub(n);
            while pad > 0 {
                self.ch(b'0');
                pad -= 1;
            }
            while n > 0 {
                n -= 1;
                self.ch(tmp[n]);
            }
        }
        fn hex1(&mut self, v: u8) {
            const H: &[u8; 16] = b"0123456789abcdef";
            self.ch(H[(v & 0xF) as usize]);
        }
        fn hex2(&mut self, v: u8) {
            const H: &[u8; 16] = b"0123456789abcdef";
            self.ch(H[((v >> 4) & 0xF) as usize]);
            self.ch(H[(v & 0xF) as usize]);
        }
        fn hex4(&mut self, v: u16) {
            self.hex2((v >> 8) as u8);
            self.hex2(v as u8);
        }
        fn ip(&mut self, ip: &[u8; 4]) {
            self.u(u64::from(ip[0]));
            self.ch(b'.');
            self.u(u64::from(ip[1]));
            self.ch(b'.');
            self.u(u64::from(ip[2]));
            self.ch(b'.');
            self.u(u64::from(ip[3]));
        }
        fn mac(&mut self, m: &[u8]) {
            let mut i = 0usize;
            while i < 6 {
                if i > 0 {
                    self.ch(b':');
                }
                self.hex2(m.get(i).copied().unwrap_or(0));
                i += 1;
            }
        }
        /// 把内核侧终端操作产生的脏区合并进本命令的 Update。
        fn merge(&mut self, u: Update) {
            self.upd.merge(u);
        }
    }

    fn split_cmd(line: &str) -> (&str, &str) {
        let s = line.trim();
        if s.is_empty() {
            return ("", "");
        }
        match s.find(' ') {
            Some(i) => (&s[..i], &s[i + 1..]),
            None => (s, ""),
        }
    }

    fn arg(rest: &str, idx: usize) -> Option<&str> {
        rest.split(' ').filter(|w| !w.is_empty()).nth(idx)
    }

    fn argc(rest: &str) -> usize {
        rest.split(' ').filter(|w| !w.is_empty()).count()
    }

    fn parse_u32(b: &str) -> Option<u32> {
        if b.is_empty() {
            return None;
        }
        let mut v: u32 = 0;
        for &c in b.as_bytes() {
            if !c.is_ascii_digit() {
                return None;
            }
            v = v.checked_mul(10)?.checked_add(u32::from(c - b'0'))?;
        }
        Some(v)
    }

    /// 把 `cwd` + `arg` 规范化成绝对路径（`/DOCS/NOTES.TXT`）。`.` 跳过、`..` 退一级、
    /// 连续 `/` 折叠、根上的 `..` 仍是根。越界（或非法字节）返回 `None`，不截断。
    fn norm_path(cwd: &str, arg: &str, out: &mut [u8; 160]) -> Option<usize> {
        let mut n = 1usize;
        out[0] = b'/';
        let base = if arg.starts_with('/') { "" } else { cwd };
        for part in base.split('/').chain(arg.split('/')) {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." {
                if n > 1 {
                    let mut k = n - 1;
                    while k > 0 && out[k] != b'/' {
                        k -= 1;
                    }
                    n = if k == 0 { 1 } else { k };
                }
                continue;
            }
            let pl = part.len();
            if n > 1 {
                if n + 1 + pl > out.len() - 1 {
                    return None;
                }
                out[n] = b'/';
                n += 1;
            } else if 1 + pl > out.len() - 1 {
                return None;
            }
            out[n..n + pl].copy_from_slice(part.as_bytes());
            n += pl;
        }
        Some(n)
    }

    /// 解析 `<cwd> + <raw>` 成绝对路径；失败时打印 `<cmd>: <raw>: File name too long`。
    fn abs_path<'a>(w: &mut Em, cwd: &str, cmd: &str, raw: &str, buf: &'a mut [u8; 160]) -> Option<&'a str> {
        let n = match norm_path(cwd, raw, buf) {
            Some(n) => n,
            None => {
                w.s(cmd);
                w.s(": ");
                w.s(raw);
                w.s(": File name too long\n");
                return None;
            }
        };
        match core::str::from_utf8(&buf[..n]) {
            Ok(p) => Some(p),
            Err(_) => {
                w.s(cmd);
                w.s(": ");
                w.s(raw);
                w.s(": Invalid argument\n");
                None
            }
        }
    }

    fn err_suffix(e: VfsError) -> &'static str {
        match e {
            VfsError::NotFound => ": No such file or directory\n",
            VfsError::NotDir => ": Not a directory\n",
            VfsError::IsDir => ": Is a directory\n",
            VfsError::BadName => ": Invalid argument\n",
            VfsError::AlreadyExists => ": File exists\n",
            VfsError::DirFull => ": No space left on device\n",
            VfsError::Busy => ": Device or resource busy\n",
            _ => ": Input/output error\n",
        }
    }

    fn fail(w: &mut Em, cmd: &str, path: &str, e: VfsError) {
        w.s(cmd);
        w.s(": ");
        w.s(path);
        w.s(err_suffix(e));
    }

    static ROOT_DISK: AhciDisk = AhciDisk { port: crate::filesystem::fs_open::PORT };

    /// `/w`（口 4，可写）与 `/`（口 5，只读）双卷路由：返回挂载视图与卷内绝对子路径。
    fn mount_for<'a>(path: &'a str) -> Result<(ReadOnlyFs<'static>, &'a str), VfsError> {
        if path == "/w" {
            Ok((fs_rw::mount()?, "/"))
        } else if path.starts_with("/w/") {
            Ok((fs_rw::mount()?, &path[2..]))
        } else {
            Ok((ReadOnlyFs::mount(&ROOT_DISK)?, path))
        }
    }

    fn run(d: &mut Desktop, line: &str, cwd: &str, target: CliTarget) -> Update {
        let mut w = Em { d, upd: Update::none(), target };
        let (cmd, rest) = split_cmd(line);
        if cmd.is_empty() {
            return w.upd;
        }
        match cmd {
            "help" => w.s(HELP_TEXT),
            "echo" => {
                w.s(rest);
                w.nl();
            }
            "pwd" => {
                w.s(cwd);
                w.nl();
            }
            "cd" => cmd_cd(&mut w, cwd, rest),
            "ls" => cmd_ls(&mut w, cwd, rest, false),
            "ll" => cmd_ls(&mut w, cwd, rest, true),
            "cat" => cmd_cat(&mut w, cwd, rest),
            "stat" => cmd_stat(&mut w, cwd, rest),
            "file" => cmd_file(&mut w, cwd, rest),
            "head" => cmd_head_tail(&mut w, cwd, rest, true),
            "tail" => cmd_head_tail(&mut w, cwd, rest, false),
            "uname" => cmd_uname(&mut w, rest),
            "arch" => cmd_arch(&mut w, rest),
            "meminfo" => cmd_meminfo(&mut w, rest),
            "free" => cmd_free(&mut w, rest),
            "uptime" => cmd_uptime(&mut w, rest),
            "whoami" => cmd_whoami(&mut w, rest, "whoami"),
            "id" => cmd_whoami(&mut w, rest, "id"),
            "mounts" => cmd_mounts(&mut w, rest),
            "ip" => cmd_ip(&mut w, rest),
            "ifconfig" | "ipconfig" => cmd_ifconfig(&mut w, rest),
            "lsdev" => cmd_lsdev(&mut w, rest),
            "devctl" => cmd_devctl(&mut w, rest),
            "lspci" => cmd_lspci(&mut w, rest),
            "part" => cmd_part(&mut w, rest),
            "dmesg" => cmd_dmesg(&mut w, rest),
            "ps" => cmd_ps(&mut w, rest),
            "write" => cmd_write(&mut w, cwd, rest),
        "rm" => cmd_rm(&mut w, cwd, rest),
            "clear" => {
                if !rest.trim().is_empty() {
                    w.s("clear: usage\n");
                    return w.upd;
                }
                w.clear();
                w.s("clear: done\n");
            }
            "exit" => {
                if !rest.trim().is_empty() {
                    w.s("usage: exit\n");
                    return w.upd;
                }
                w.s("bye\n");
                w.exit();
            }
            _ => {
                w.s("unknown command: ");
                w.s(cmd);
                w.s(" (try help)\n");
            }
        }
        w.upd
    }

    const HELP_TEXT: &str = "Usage: <command> [args]\nCommands:\n  arch      cat       cd        clear     devctl    dmesg     echo\n  exit      file      free      head      help      id        ifconfig\n  ip        ipconfig  ll        ls        lspci     lsdev     meminfo\n  mounts    part      ps        pwd       stat      tail      uname\n  rm        uptime    whoami    write\n";

    // ------------------------------------------------------------------ 文件系统命令

    fn cmd_cd(w: &mut Em, cwd: &str, rest: &str) {
        let raw = match arg(rest, 0) {
            Some(a) => a,
            None => {
                w.set_cwd("/");
                return;
            }
        };
        if argc(rest) > 1 {
            w.s("usage: cd <path>\n");
            return;
        }
        let mut abuf = [0u8; 160];
        let Some(path) = abs_path(w, cwd, "cd", raw, &mut abuf) else { return };
        let (fs, sub) = match mount_for(path) {
            Ok(v) => v,
            Err(e) => {
                fail(w, "cd", path, e);
                return;
            }
        };
        match fs.lookup(sub) {
            Ok(e) => {
                if e.is_dir() {
                    w.set_cwd(path);
                } else {
                    w.s("cd: ");
                    w.s(path);
                    w.s(": Not a directory\n");
                }
            }
            Err(e) => fail(w, "cd", path, e),
        }
    }

    /// `ls [-l] [path]` / `ll [path]`：只读根卷真实目录项。
    fn cmd_ls(w: &mut Em, cwd: &str, rest: &str, mut long: bool) {
        let mut target: Option<&str> = None;
        for word in rest.split(' ').filter(|s| !s.is_empty()) {
            if word == "-l" && target.is_none() {
                long = true;
            } else if word.starts_with('-') && target.is_none() {
                w.s("ls: unknown option: ");
                w.s(word);
                w.nl();
                return;
            } else if target.is_none() {
                target = Some(word);
            } else {
                w.s("usage: ls [-l] [path]\n");
                return;
            }
        }
        let raw = target.unwrap_or(cwd);
        let mut abuf = [0u8; 160];
        let Some(path) = abs_path(w, cwd, "ls", raw, &mut abuf) else { return };
        let (fs, sub) = match mount_for(path) {
            Ok(v) => v,
            Err(e) => {
                fail(w, "ls", path, e);
                return;
            }
        };
        let dir = match fs.lookup(sub) {
            Ok(e) => e,
            Err(e) => {
                fail(w, "ls", path, e);
                return;
            }
        };
        if !dir.is_dir() {
            fail(w, "ls", path, VfsError::NotDir);
            return;
        }
        let mut cur = match fs.dir_cursor(&dir) {
            Ok(c) => c,
            Err(e) => {
                fail(w, "ls", path, e);
                return;
            }
        };
        loop {
            match fs.next_entry(&mut cur) {
                Ok(Some(e)) => {
                    if e.is_volume() {
                        continue;
                    }
                    let name = e.display_name();
                    if name == b"." || name == b".." {
                        continue;
                    }
                    if long {
                        let m = ls_mode(e.is_dir(), e.is_readonly());
                        w.b(m);
                        w.s("  ");
                        w.uw(u64::from(e.size), 8);
                        w.s("  ");
                        fat_datetime(w, e.write_date, e.write_time);
                        w.s("  ");
                    }
                    w.b(name);
                    w.nl();
                }
                Ok(None) => break,
                Err(e) => {
                    fail(w, "ls", path, e);
                    return;
                }
            }
        }
    }

    fn ls_mode(is_dir: bool, readonly: bool) -> &'static [u8; 10] {
        match (is_dir, readonly) {
            (true, true) => b"dr-xr-xr-x",
            (true, false) => b"drwxr-xr-x",
            (false, true) => b"-r--r--r--",
            (false, false) => b"-rw-r--r--",
        }
    }

    /// FAT 目录项写回时间 → `YYYY-MM-DD HH:MM`；缺失（全 0）显示 `-`。
    fn fat_datetime(w: &mut Em, date: u16, time: u16) {
        if date == 0 && time == 0 {
            w.ch(b'-');
            return;
        }
        let year = 1980u64 + u64::from((date >> 9) & 0x7F);
        let mon = u64::from((date >> 5) & 0x0F);
        let day = u64::from(date & 0x1F);
        let hh = u64::from((time >> 11) & 0x1F);
        let mm = u64::from((time >> 5) & 0x3F);
        w.u0(year, 4);
        w.ch(b'-');
        w.u0(mon, 2);
        w.ch(b'-');
        w.u0(day, 2);
        w.ch(b' ');
        w.u0(hh, 2);
        w.ch(b':');
        w.u0(mm, 2);
    }

    fn cmd_cat(w: &mut Em, cwd: &str, rest: &str) {
        let raw = match arg(rest, 0) {
            Some(a) => a,
            None => {
                w.s("usage: cat <path>\n");
                return;
            }
        };
        if argc(rest) > 1 {
            w.s("usage: cat <path>\n");
            return;
        }
        let mut abuf = [0u8; 160];
        let Some(path) = abs_path(w, cwd, "cat", raw, &mut abuf) else { return };
        let (fs, sub) = match mount_for(path) {
            Ok(v) => v,
            Err(e) => {
                fail(w, "cat", path, e);
                return;
            }
        };
        let e = match fs.lookup(sub) {
            Ok(e) => e,
            Err(e) => {
                fail(w, "cat", path, e);
                return;
            }
        };
        if e.is_dir() {
            fail(w, "cat", path, VfsError::IsDir);
            return;
        }
        let mut cur = match fs.open(&e) {
            Ok(c) => c,
            Err(e) => {
                fail(w, "cat", path, e);
                return;
            }
        };
        let mut buf = [0u8; 256];
        loop {
            match fs.read(&mut cur, &mut buf) {
                Ok(0) => break,
                Ok(k) => w.b(&buf[..k]),
                Err(e) => {
                    fail(w, "cat", path, e);
                    return;
                }
            }
        }
    }

    fn cmd_stat(w: &mut Em, cwd: &str, rest: &str) {
        let raw = match arg(rest, 0) {
            Some(a) => a,
            None => {
                w.s("stat: usage <path>\n");
                return;
            }
        };
        if argc(rest) > 1 {
            w.s("stat: usage <path>\n");
            return;
        }
        let mut abuf = [0u8; 160];
        let Some(path) = abs_path(w, cwd, "stat", raw, &mut abuf) else { return };
        let (fs, sub) = match mount_for(path) {
            Ok(v) => v,
            Err(e) => {
                fail(w, "stat", path, e);
                return;
            }
        };
        let e = match fs.lookup(sub) {
            Ok(e) => e,
            Err(e) => {
                fail(w, "stat", path, e);
                return;
            }
        };
        w.s("  File: ");
        w.s(path);
        w.nl();
        w.s("  Size: ");
        w.u(u64::from(e.size));
        w.nl();
        w.s("  Type: ");
        let kind = if e.is_dir() {
            if e.is_root_dir() {
                "root directory"
            } else {
                "directory"
            }
        } else if e.is_volume() {
            "unknown"
        } else {
            "regular file"
        };
        w.s(kind);
        w.nl();
        if !e.is_dir() && !e.is_volume() {
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            let mut ok = true;
            match fs.open(&e) {
                Ok(mut cur) => {
                    let mut buf = [0u8; 256];
                    loop {
                        match fs.read(&mut cur, &mut buf) {
                            Ok(0) => break,
                            Ok(k) => {
                                for &b in &buf[..k] {
                                    hash ^= u64::from(b);
                                    hash = hash.wrapping_mul(0x0100_0000_01b3);
                                }
                            }
                            Err(_) => {
                                ok = false;
                                break;
                            }
                        }
                    }
                }
                Err(_) => ok = false,
            }
            w.s("  FNV-1a64: ");
            if ok {
                w.u(hash);
            } else {
                w.ch(b'-');
            }
            w.nl();
        }
    }

    fn cmd_file(w: &mut Em, cwd: &str, rest: &str) {
        let raw = match arg(rest, 0) {
            Some(a) => a,
            None => {
                w.s("file: usage <path>\n");
                return;
            }
        };
        if argc(rest) > 1 {
            w.s("file: usage <path>\n");
            return;
        }
        let mut abuf = [0u8; 160];
        let Some(path) = abs_path(w, cwd, "file", raw, &mut abuf) else { return };
        let (fs, sub) = match mount_for(path) {
            Ok(v) => v,
            Err(e) => {
                fail(w, "file", path, e);
                return;
            }
        };
        let e = match fs.lookup(sub) {
            Ok(e) => e,
            Err(e) => {
                fail(w, "file", path, e);
                return;
            }
        };
        if e.is_dir() {
            w.s(path);
            w.s(": directory\n");
            return;
        }
        let mut cur = match fs.open(&e) {
            Ok(c) => c,
            Err(e) => {
                fail(w, "file", path, e);
                return;
            }
        };
        let mut buf = [0u8; 256];
        let mut total = 0u64;
        let mut head = [0u8; 4];
        let mut printable = true;
        let mut ok = true;
        loop {
            match fs.read(&mut cur, &mut buf) {
                Ok(0) => break,
                Ok(k) => {
                    for &b in &buf[..k] {
                        if total < 4 {
                            head[total as usize] = b;
                        }
                        total += 1;
                        let text = b == b'\t' || b == b'\n' || b == b'\r' || (0x20..=0x7E).contains(&b);
                        if !text {
                            printable = false;
                        }
                    }
                }
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        w.s(path);
        if !ok {
            w.s(": Input/output error\n");
        } else if total == 0 {
            w.s(": empty\n");
        } else if head == *b"\x7fELF" {
            w.s(": ELF\n");
        } else if printable {
            w.s(": ASCII text\n");
        } else {
            w.s(": data\n");
        }
    }

    fn cmd_head_tail(w: &mut Em, cwd: &str, rest: &str, is_head: bool) {
        let cmd = if is_head { "head" } else { "tail" };
        let usage = if is_head { "head: usage [-n N] <path>\n" } else { "tail: usage [-n N] <path>\n" };
        let mut words = [""; 3];
        let mut nw = 0usize;
        for word in rest.split(' ').filter(|s| !s.is_empty()) {
            if nw >= 3 {
                w.s(usage);
                return;
            }
            words[nw] = word;
            nw += 1;
        }
        let mut want: u32 = 10;
        let raw = if nw == 0 {
            w.s(usage);
            return;
        } else if words[0] == "-n" {
            if nw != 3 {
                w.s(usage);
                return;
            }
            match parse_u32(words[1]) {
                Some(v) => {
                    want = v.min(10_000);
                    words[2]
                }
                None => {
                    w.s(usage);
                    return;
                }
            }
        } else if nw == 1 {
            words[0]
        } else {
            w.s(usage);
            return;
        };
        let mut abuf = [0u8; 160];
        let Some(path) = abs_path(w, cwd, cmd, raw, &mut abuf) else { return };
        let (fs, sub) = match mount_for(path) {
            Ok(v) => v,
            Err(e) => {
                fail(w, cmd, path, e);
                return;
            }
        };
        let e = match fs.lookup(sub) {
            Ok(e) => e,
            Err(e) => {
                fail(w, cmd, path, e);
                return;
            }
        };
        if e.is_dir() {
            fail(w, cmd, path, VfsError::IsDir);
            return;
        }
        if want == 0 {
            return;
        }
        if is_head {
            let mut cur = match fs.open(&e) {
                Ok(c) => c,
                Err(e) => {
                    fail(w, cmd, path, e);
                    return;
                }
            };
            let mut buf = [0u8; 256];
            let mut lines = 0u32;
            let mut stopped = false;
            loop {
                if stopped {
                    break;
                }
                let k = match fs.read(&mut cur, &mut buf) {
                    Ok(k) => k,
                    Err(e) => {
                        fail(w, cmd, path, e);
                        return;
                    }
                };
                if k == 0 {
                    break;
                }
                let mut cut = k;
                let mut i = 0usize;
                while i < k && lines < want {
                    if buf[i] == b'\n' {
                        lines += 1;
                        if lines >= want {
                            cut = i + 1;
                            break;
                        }
                    }
                    i += 1;
                }
                if lines >= want {
                    stopped = true;
                }
                let cut = cut.min(k);
                if cut > 0 {
                    w.b(&buf[..cut]);
                }
            }
        } else {
            // tail：第一遍数换行，第二遍跳过前面的行再输出。
            let mut total = 0u32;
            {
                let mut cur = match fs.open(&e) {
                    Ok(c) => c,
                    Err(e) => {
                        fail(w, cmd, path, e);
                        return;
                    }
                };
                let mut buf = [0u8; 256];
                loop {
                    match fs.read(&mut cur, &mut buf) {
                        Ok(0) => break,
                        Ok(k) => {
                            total += buf[..k].iter().filter(|b| **b == b'\n').count() as u32;
                        }
                        Err(e) => {
                            fail(w, cmd, path, e);
                            return;
                        }
                    }
                }
            }
            let skip = total.saturating_sub(want);
            let mut cur = match fs.open(&e) {
                Ok(c) => c,
                Err(e) => {
                    fail(w, cmd, path, e);
                    return;
                }
            };
            let mut buf = [0u8; 256];
            let mut skipped = 0u32;
            loop {
                let k = match fs.read(&mut cur, &mut buf) {
                    Ok(k) => k,
                    Err(e) => {
                        fail(w, cmd, path, e);
                        return;
                    }
                };
                if k == 0 {
                    break;
                }
                let mut from = 0usize;
                while skipped < skip {
                    match buf[from..k].iter().position(|&b| b == b'\n') {
                        Some(rel) => {
                            from += rel + 1;
                            skipped += 1;
                        }
                        None => {
                            from = k;
                            break;
                        }
                    }
                }
                if from < k {
                    w.b(&buf[from..k]);
                }
            }
        }
    }

    fn cmd_write(w: &mut Em, cwd: &str, rest: &str) {
        let trimmed = rest.trim_start();
        let raw = match arg(rest, 0) {
            Some(a) => a,
            None => {
                w.s("write: usage <path> <text>\n");
                return;
            }
        };
        let after = trimmed.get(raw.len()..).unwrap_or("").trim_start();
        if after.is_empty() {
            w.s("write: usage <path> <text>\n");
            return;
        }
        let mut abuf = [0u8; 160];
        let Some(path) = abs_path(w, cwd, "write", raw, &mut abuf) else { return };
        if path != "/w" && !path.starts_with("/w/") {
            // 根卷只读（ADR-838：写路径只给口 4 的 /w 可写卷）。
            w.s("write: ");
            w.s(path);
            w.s(": Read-only file system\n");
            return;
        }
        if path == "/w" {
            w.s("write: ");
            w.s(path);
            w.s(": Is a directory\n");
            return;
        }
        let name = &path[3..];
        if name.is_empty() {
            w.s("write: ");
            w.s(path);
            w.s(": Is a directory\n");
            return;
        }
        if name.contains('/') {
            w.s("write: ");
            w.s(path);
            w.s(": No such file or directory\n");
            return;
        }
        let Some(_guard) = fsw_lock::lock() else {
            w.s("write: ");
            w.s(path);
            w.s(": Resource temporarily unavailable\n");
            return;
        };
        let fs = match fs_rw::mount() {
            Ok(fs) => fs,
            Err(e) => {
                fail(w, "write", path, e);
                return;
            }
        };
        let bpb = fs.bpb();
        let root = fs.root();
        let disk = fs_rw::disk();
        let sub = &path[2..];
        match fs.lookup(sub) {
            Ok(e) => {
                if e.is_dir() {
                    fail(w, "write", path, VfsError::IsDir);
                    return;
                }
                if let Err(e) = vfs_ro::unlink_in_dir(disk, &bpb, root.first_cluster, name.as_bytes()) {
                    fail(w, "write", path, e);
                    return;
                }
            }
            Err(VfsError::NotFound) => {}
            Err(e) => {
                fail(w, "write", path, e);
                return;
            }
        }
        if let Err(e) = vfs_ro::create_in_dir(disk, &bpb, root.first_cluster, name.as_bytes()) {
            fail(w, "write", path, e);
            return;
        }
        match vfs_ro::append_in_dir(disk, &bpb, root.first_cluster, name.as_bytes(), after.as_bytes()) {
            Ok(n) => {
                w.s("已写入 ");
                w.s(path);
                w.s("（");
                w.uw(n as u64, 0);
                w.s(" 字节）\n");
            }
            Err(e) => fail(w, "write", path, e),
        }
    }

    fn cmd_rm(w: &mut Em, cwd: &str, rest: &str) {
        let raw = match arg(rest, 0) {
            Some(a) => a,
            None => {
                w.s("rm: usage <path>\n");
                return;
            }
        };
        if argc(rest) > 1 {
            w.s("rm: usage <path>\n");
            return;
        }
        let mut abuf = [0u8; 160];
        let Some(path) = abs_path(w, cwd, "rm", raw, &mut abuf) else { return };
        if path != "/w" && !path.starts_with("/w/") {
            w.s("rm: ");
            w.s(path);
            w.s(": Read-only file system\n");
            return;
        }
        if path == "/w" {
            w.s("rm: ");
            w.s(path);
            w.s(": Is a directory\n");
            return;
        }
        let name = &path[3..];
        if name.is_empty() {
            w.s("rm: ");
            w.s(path);
            w.s(": Is a directory\n");
            return;
        }
        if name.contains('/') {
            w.s("rm: ");
            w.s(path);
            w.s(": Operation not supported\n");
            return;
        }
        let Some(_guard) = fsw_lock::lock() else {
            w.s("rm: ");
            w.s(path);
            w.s(": Resource temporarily unavailable\n");
            return;
        };
        let fs = match fs_rw::mount() {
            Ok(fs) => fs,
            Err(e) => {
                fail(w, "rm", path, e);
                return;
            }
        };
        let bpb = fs.bpb();
        let root = fs.root();
        let disk = fs_rw::disk();
        match fs.lookup(&path[2..]) {
            Ok(e) => {
                if e.is_dir() {
                    w.s("rm: ");
                    w.s(path);
                    w.s(": Is a directory\n");
                    return;
                }
            }
            Err(e) => {
                fail(w, "rm", path, e);
                return;
            }
        }
        match vfs_ro::unlink_in_dir(disk, &bpb, root.first_cluster, name.as_bytes()) {
            Ok(()) => {
                w.s("已删除 ");
                w.s(name);
                w.nl();
            }
            Err(e) => fail(w, "rm", path, e),
        }
    }

    // ------------------------------------------------------------------ 系统信息命令

    fn cmd_uname(w: &mut Em, rest: &str) {
        if !rest.trim().is_empty() {
            w.s("usage: uname\n");
            return;
        }
        w.s("AuroraOS ");
        w.b(crate::sysinfo::VERSION);
        w.nl();
    }

    fn cmd_arch(w: &mut Em, rest: &str) {
        if !rest.trim().is_empty() {
            w.s("usage: arch\n");
            return;
        }
        w.s("x86_64\n");
    }

    fn mem_kb(pages: u64) -> u64 {
        pages.saturating_mul(crate::mm::PAGE as u64) / 1024
    }

    fn cmd_meminfo(w: &mut Em, rest: &str) {
        if !rest.trim().is_empty() {
            w.s("usage: meminfo\n");
            return;
        }
        let total = crate::mm::total_frames() as u64;
        let free = crate::mm::free_frames() as u64;
        let used = total.saturating_sub(free);
        w.s("MemTotal:");
        w.uw(mem_kb(total), 12);
        w.s(" kB\n");
        w.s("MemFree:");
        w.uw(mem_kb(free), 12);
        w.s(" kB\n");
        w.s("MemUsed:");
        w.uw(mem_kb(used), 12);
        w.s(" kB\n");
        w.s("PageSize:");
        w.uw(crate::mm::PAGE as u64, 12);
        w.s(" B\n");
    }

    fn cmd_free(w: &mut Em, rest: &str) {
        if !rest.trim().is_empty() {
            w.s("usage: free\n");
            return;
        }
        let total = crate::mm::total_frames() as u64;
        let free = crate::mm::free_frames() as u64;
        let used = total.saturating_sub(free);
        w.s("              total        used        free\n");
        w.s("Mem:");
        w.uw(mem_kb(total), 15);
        w.uw(mem_kb(used), 12);
        w.uw(mem_kb(free), 12);
        w.nl();
    }

    fn cmd_uptime(w: &mut Em, rest: &str) {
        if !rest.trim().is_empty() {
            w.s("uptime: usage\n");
            return;
        }
        match crate::clock::uptime_micros() {
            Some(us) => {
                w.s("up ");
                w.u(us / 1_000_000);
                w.ch(b'.');
                w.u0(us % 1_000_000, 6);
                w.s(" sec\n");
            }
            None => w.s("-1\n"),
        }
    }

    /// 内核上下文没有凭据对象：与 shell 在无凭据时同一句 `no cred`，不编 `root`。
    fn cmd_whoami(w: &mut Em, rest: &str, cmd: &str) {
        if !rest.trim().is_empty() {
            w.s("usage: ");
            w.s(cmd);
            w.nl();
            return;
        }
        w.s("no cred\n");
    }

    fn cmd_mounts(w: &mut Em, rest: &str) {
        if !rest.trim().is_empty() {
            w.s("mounts: usage\n");
            return;
        }
        w.s("none on / type fat (ro)\n");
        match crate::filesystem::fs_rw::mount() {
            Ok(_) => w.s("none on /w type fat (rw)\n"),
            Err(_) => w.s("mounts: /w: not mounted\n"),
        }
    }

    // ------------------------------------------------------------------ 网络命令

    fn net_block() -> Option<[u8; 44]> {
        if crate::virtio::bind_net().is_err() {
            return None;
        }
        let v = crate::virtio::net_info()?;
        let (ip, gateway, mask, dns) = crate::virtio::net_routes();
        let mut blk = [0u8; 44];
        blk[0..6].copy_from_slice(&v.mac);
        blk[6..10].copy_from_slice(&ip);
        blk[10..14].copy_from_slice(&gateway);
        blk[14..18].copy_from_slice(&dns);
        blk[18..20].copy_from_slice(&v.mtu.to_le_bytes());
        blk[20..22].copy_from_slice(&v.link.to_le_bytes());
        blk[24..28].copy_from_slice(&mask);
        blk[28..32].copy_from_slice(&v.lease_secs.to_le_bytes());
        blk[32..36].copy_from_slice(&v.lease_age_secs.to_le_bytes());
        blk[36..40].copy_from_slice(&v.dhcp_server);
        Some(blk)
    }

    fn rd_u16(b: &[u8; 44], off: usize) -> u16 {
        u16::from_le_bytes([b[off], b[off + 1]])
    }

    fn rd_u32(b: &[u8; 44], off: usize) -> u32 {
        u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
    }

    fn rd_ip(b: &[u8; 44], off: usize) -> [u8; 4] {
        [b[off], b[off + 1], b[off + 2], b[off + 3]]
    }

    fn mask_prefix(mask: [u8; 4]) -> u32 {
        let mut n = 0u32;
        for b in mask {
            n += u32::from(b.count_ones());
        }
        n
    }

    fn bcast_addr(ip: [u8; 4], mask: [u8; 4]) -> [u8; 4] {
        [ip[0] | !mask[0], ip[1] | !mask[1], ip[2] | !mask[2], ip[3] | !mask[3]]
    }

    fn ip_show_link(w: &mut Em, b: &[u8; 44]) {
        let up = rd_u16(b, 20) != 0;
        w.s("1: eth0: <");
        w.s(if up { "UP" } else { "DOWN" });
        w.s("> mtu ");
        w.u(u64::from(rd_u16(b, 18)));
        w.s(" state ");
        w.s(if up { "UP" } else { "DOWN" });
        w.nl();
        w.s("    link/ether ");
        w.mac(&b[0..6]);
        w.nl();
    }

    fn ip_show_addr(w: &mut Em, b: &[u8; 44]) {
        ip_show_link(w, b);
        let ip = rd_ip(b, 6);
        let gw = rd_ip(b, 10);
        let dns = rd_ip(b, 14);
        let mask = rd_ip(b, 24);
        w.s("    inet ");
        w.ip(&ip);
        w.ch(b'/');
        w.u(u64::from(mask_prefix(mask)));
        w.s(" brd ");
        w.ip(&bcast_addr(ip, mask));
        w.s(" scope global eth0\n");
        w.s("    gateway ");
        w.ip(&gw);
        w.nl();
        w.s("    dns ");
        w.ip(&dns);
        w.nl();
    }

    fn cmd_ip(w: &mut Em, rest: &str) {
        let nargs = argc(rest);
        let sub = arg(rest, 0).unwrap_or("addr");
        match sub {
            "link" => {
                if nargs > 1 {
                    w.s("ip: usage\n");
                    return;
                }
                let Some(b) = net_block() else {
                    w.s("-7\n");
                    return;
                };
                ip_show_link(w, &b);
            }
            "addr" => {
                if nargs > 1 {
                    w.s("ip: usage\n");
                    return;
                }
                let Some(b) = net_block() else {
                    w.s("-7\n");
                    return;
                };
                ip_show_addr(w, &b);
            }
            "route" => {
                if nargs > 1 {
                    w.s("ip: usage\n");
                    return;
                }
                let Some(b) = net_block() else {
                    w.s("-7\n");
                    return;
                };
                let ip = rd_ip(&b, 6);
                let gw = rd_ip(&b, 10);
                let mask = rd_ip(&b, 24);
                let net = [ip[0] & mask[0], ip[1] & mask[1], ip[2] & mask[2], ip[3] & mask[3]];
                w.s("default via ");
                w.ip(&gw);
                w.s(" dev eth0\n");
                w.ip(&net);
                w.ch(b'/');
                w.u(u64::from(mask_prefix(mask)));
                w.s(" dev eth0 proto kernel scope link src ");
                w.ip(&ip);
                w.nl();
            }
            "neigh" => {
                if nargs > 1 {
                    w.s("ip: usage\n");
                    return;
                }
                ip_neigh(w);
            }
            "lease" => {
                if nargs > 1 {
                    w.s("ip: usage\n");
                    return;
                }
                ip_lease(w);
            }
            _ => w.s("ip: usage\n"),
        }
    }

    #[inline(never)]
    fn ip_neigh(w: &mut Em) {
        if crate::virtio::bind_net().is_err() {
            w.s("-7\n");
            return;
        }
        let total = crate::virtio::arp_len();
        let mut buf = [0u8; 80];
        let mut cursor = 0u32;
        loop {
            let n = crate::virtio::arp_read_from(cursor, &mut buf);
            if n == 0 {
                break;
            }
            let mut k = 0usize;
            while k < n {
                let at = k * 10;
                if at + 10 > buf.len() {
                    break;
                }
                let ip = [buf[at], buf[at + 1], buf[at + 2], buf[at + 3]];
                w.ip(&ip);
                w.s(" dev eth0 lladdr ");
                w.mac(&buf[at + 4..at + 10]);
                w.nl();
                k += 1;
            }
            cursor = cursor.saturating_add(n as u32);
            if cursor >= total {
                break;
            }
        }
    }

    #[inline(never)]
    fn ip_lease(w: &mut Em) {
        let Some(b) = net_block() else {
            w.s("-7\n");
            return;
        };
        let ip = rd_ip(&b, 6);
        let gateway = rd_ip(&b, 10);
        let dns = rd_ip(&b, 14);
        let server = rd_ip(&b, 36);
        let lease_secs = rd_u32(&b, 28);
        let age_secs = rd_u32(&b, 32);
        let kind = if ip == [0, 0, 0, 0] {
            "none"
        } else if server == [0, 0, 0, 0] && lease_secs == 0 {
            "static"
        } else {
            "dhcp"
        };
        w.s("type: ");
        w.s(kind);
        w.nl();
        w.s("ip: ");
        w.ip(&ip);
        w.nl();
        w.s("gateway: ");
        w.ip(&gateway);
        w.nl();
        w.s("dns: ");
        w.ip(&dns);
        w.nl();
        if kind == "dhcp" {
            w.s("server: ");
            w.ip(&server);
            w.nl();
            if lease_secs == 0 {
                w.s("lease: unknown age: ");
                w.u(u64::from(age_secs));
                w.s("s\n");
            } else {
                w.s("lease: ");
                w.u(u64::from(lease_secs));
                w.s("s age: ");
                w.u(u64::from(age_secs));
                w.s("s left: ");
                w.u(u64::from(lease_secs.saturating_sub(age_secs)));
                w.s("s\n");
            }
        }
    }

    fn cmd_ifconfig(w: &mut Em, rest: &str) {
        if !rest.trim().is_empty() {
            w.s("usage: ifconfig | ipconfig\n");
            return;
        }
        let Some(b) = net_block() else {
            w.s("-7\n");
            return;
        };
        let up = rd_u16(&b, 20) != 0;
        w.s(if up { "eth0: flags=<UP>  mtu " } else { "eth0: flags=<DOWN>  mtu " });
        w.u(u64::from(rd_u16(&b, 18)));
        w.nl();
        let ip = rd_ip(&b, 6);
        let gw = rd_ip(&b, 10);
        let dns = rd_ip(&b, 14);
        let mask = rd_ip(&b, 24);
        w.s("        inet ");
        w.ip(&ip);
        w.s("  netmask ");
        w.ip(&mask);
        w.s("  broadcast ");
        w.ip(&bcast_addr(ip, mask));
        w.nl();
        w.s("        ether ");
        w.mac(&b[0..6]);
        w.nl();
        w.s("        gateway ");
        w.ip(&gw);
        w.s("  dns ");
        w.ip(&dns);
        w.nl();
    }

    // ------------------------------------------------------------------ 设备与分区

    fn class_name(code: u8) -> (&'static str, usize) {
        match code {
            0x01 => ("blk", 3),
            0x02 => ("net", 3),
            0x03 => ("display", 7),
            0x06 => ("bridge", 6),
            _ => ("other", 5),
        }
    }

    #[inline(never)]
    fn cmd_lsdev(w: &mut Em, rest: &str) {
        if !rest.trim().is_empty() {
            w.s("lsdev usage\n");
            return;
        }
        let mut classes = [0u8; 16];
        let mut counts = [0u32; 16];
        let mut kinds = 0usize;
        if let Some(info) = crate::pci::info() {
            let mut i = 0usize;
            while i < info.n {
                i += 1;
                let Some(d) = crate::pci::dev(i - 1) else { continue };
                let ch = ((d.cfg08 >> 24) & 0xFF) as u8;
                let mut slot = kinds;
                let mut k = 0usize;
                while k < kinds {
                    if classes[k] == ch {
                        slot = k;
                        break;
                    }
                    k += 1;
                }
                if slot == kinds && kinds < 16 {
                    classes[kinds] = ch;
                    kinds += 1;
                }
                if slot < 16 {
                    counts[slot] += 1;
                }
            }
        }
        w.s("CLASS  TYPE      COUNT\n");
        let mut k = 0usize;
        while k < kinds {
            let code = classes[k];
            let (nm, nm_len) = class_name(code);
            w.s("0x");
            w.hex2(code);
            w.s("  ");
            w.s(nm);
            let mut pad = 10usize.saturating_sub(nm_len);
            while pad > 0 {
                w.ch(b' ');
                pad -= 1;
            }
            w.u(u64::from(counts[k]));
            w.nl();
            k += 1;
        }
    }

    #[inline(never)]
    fn cmd_devctl(w: &mut Em, rest: &str) {
        let sub = arg(rest, 0);
        if sub != Some("status") || argc(rest) != 1 {
            w.s("devctl usage\n");
            return;
        }
        let mut counts = [0u32; 16];
        let mut total = 0u32;
        if let Some(info) = crate::pci::info() {
            let mut i = 0usize;
            while i < info.n {
                i += 1;
                let Some(d) = crate::pci::dev(i - 1) else { continue };
                let ch = ((d.cfg08 >> 24) & 0xFF) as u8;
                let k = (ch & 0x0F) as usize;
                counts[k] += 1;
                total += 1;
            }
        }
        w.s("CLASS  COUNT\n");
        let mut k = 0usize;
        while k < 16 {
            if counts[k] != 0 {
                w.s("0x");
                w.hex2(k as u8);
                w.s("  ");
                w.u(u64::from(counts[k]));
                w.nl();
            }
            k += 1;
        }
        w.s("Total: ");
        w.u(u64::from(total));
        w.nl();
    }

    #[inline(never)]
    fn cmd_lspci(w: &mut Em, rest: &str) {
        if !rest.trim().is_empty() {
            w.s("lspci: usage\n");
            return;
        }
        let Some(info) = crate::pci::info() else {
            w.s("lspci: usage\n");
            return;
        };
        let mut i = 0usize;
        while i < info.n {
            i += 1;
            let Some(d) = crate::pci::dev(i - 1) else { continue };
            let (bus, dev, func) = d.bdf_str();
            let class = (d.cfg08 >> 8) & 0x00FF_FFFF;
            w.hex2((bus & 0xFF) as u8);
            w.ch(b':');
            w.hex2((dev & 0x1F) as u8);
            w.ch(b'.');
            w.hex1((func & 0x7) as u8);
            w.s(": ");
            w.hex2(((class >> 16) & 0xFF) as u8);
            w.hex2(((class >> 8) & 0xFF) as u8);
            w.s(": ");
            w.hex4(d.vendor);
            w.ch(b':');
            w.hex4(d.device);
            w.nl();
        }
    }

    #[inline(never)]
    fn cmd_part(w: &mut Em, rest: &str) {
        if argc(rest) > 1 {
            w.s("part: no disk\n");
            return;
        }
        let mut port = crate::filesystem::fs_open::port();
        if let Some(a) = arg(rest, 0) {
            match parse_u32(a) {
                Some(v) if v <= 31 => port = v as u8,
                _ => {
                    w.s("part: no disk\n");
                    return;
                }
            }
        }
        let mut buf = [0u8; crate::filesystem::part::PART_RECORD_LEN * 4];
        let mut cursor = 0u32;
        let mut head_done = false;
        loop {
            match crate::filesystem::part::part_read_from(port, cursor, &mut buf) {
                Ok((info, n)) => {
                    if !head_done {
                        head_done = true;
                        w.s("Disk: entries=");
                        w.u(u64::from(info.entries));
                        w.s(" used=");
                        w.u(u64::from(info.used));
                        w.s(" usable=");
                        w.u(info.first_usable);
                        w.ch(b'-');
                        w.u(info.last_usable);
                        w.nl();
                        w.s("  Start        End  Type\n");
                    }
                    if n == 0 {
                        break;
                    }
                    let rec = crate::filesystem::part::PART_RECORD_LEN;
                    let mut k = 0usize;
                    while k < n {
                        let at = k * rec;
                        if at + rec > buf.len() {
                            break;
                        }
                        let first = u64::from_le_bytes([
                            buf[at + 4],
                            buf[at + 5],
                            buf[at + 6],
                            buf[at + 7],
                            buf[at + 8],
                            buf[at + 9],
                            buf[at + 10],
                            buf[at + 11],
                        ]);
                        let last = u64::from_le_bytes([
                            buf[at + 12],
                            buf[at + 13],
                            buf[at + 14],
                            buf[at + 15],
                            buf[at + 16],
                            buf[at + 17],
                            buf[at + 18],
                            buf[at + 19],
                        ]);
                        w.s("  ");
                        w.uw(first, 8);
                        w.uw(last, 11);
                        w.s("  ");
                        w.s("0x");
                        w.hex2(buf[at + 28]);
                        w.nl();
                        k += 1;
                    }
                    if n < 4 {
                        break;
                    }
                    cursor = cursor.saturating_add(n as u32);
                }
                Err(_) => {
                    if !head_done {
                        w.s("part: no disk\n");
                    }
                    break;
                }
            }
        }
    }

    // ------------------------------------------------------------------ 日志与进程

    #[inline(never)]
    fn cmd_dmesg(w: &mut Em, rest: &str) {
        if !rest.trim().is_empty() {
            w.s("dmesg: usage\n");
            return;
        }
        let mut buf = [0u8; 1024];
        let t = crate::serial::recent_tail(&mut buf);
        let n = (t.bytes as usize).min(buf.len());
        if n > 0 {
            w.b(&buf[..n]);
        }
    }

    #[inline(never)]
    fn cmd_ps(w: &mut Em, rest: &str) {
        if !rest.trim().is_empty() {
            w.s("ps: usage\n");
            return;
        }
        w.s("  PID  GEN  THR  STAT  PAGES\n");
        let slots = crate::proc::proc_slots();
        let mut idx = 0usize;
        while idx < slots {
            if let Some(info) = crate::proc::proc_info(idx) {
                let pages = crate::mm::aspace_mapped_pages(info.aspace).unwrap_or(0);
                w.uw(u64::from(info.pid), 5);
                w.s("  ");
                w.uw(u64::from(info.gen), 3);
                w.s("  ");
                w.uw(u64::from(info.threads), 3);
                w.s("  ");
                w.ch(b' ');
                w.ch(b' ');
                w.ch(b' ');
                w.ch(if info.terminated { b'Z' } else { b'R' });
                w.s("  ");
                w.uw(u64::from(pages), 5);
                w.nl();
            }
            idx += 1;
        }
    }
}

// 64×64 ARGB 暂存占 16 KiB。只在换形时进这个独立栈帧，移动不分配也不重传。
#[cfg(all(feature = "desktop-ui", feature = "virtio-gpu"))]
#[inline(never)]
fn upload_desktop_cursor(desktop: &aui_desktop::Desktop, x: u16, y: u16) -> Result<(), frame::FrameError> {
    let mut image = [0u32; 4096];
    desktop.render_cursor(&mut image);
    display::output::cursor(x, y, Some(&image))
}

#[cfg(all(feature = "desktop-ui", feature = "virtio-gpu"))]
type DesktopCursor = (u16, u16, aui_desktop::CursorKind);

/// 控件在重绘时登记命中，故提交完绘制后才读形状。返回 None 表示本次启动改用软件指针。
#[cfg(all(feature = "desktop-ui", feature = "virtio-gpu"))]
fn sync_desktop_cursor(
    desktop: &mut aui_desktop::Desktop,
    target: &mut FrameTarget<'_>,
    previous: Option<DesktopCursor>,
    control_busy: bool,
) -> Option<DesktopCursor> {
    let (x, y, shape) = desktop.cursor_state();
    // A shape change needs controlq. Defer the entire UPDATE, including
    // its position, so the new hotspot and shape arrive in one receipt.
    // Ordinary motion continues to use the independent cursorq.
    if control_busy && previous.is_some_and(|p| p.2 != shape) {
        return previous;
    }
    if previous == Some((x, y, shape)) {
        return previous;
    }
    let submitted = if previous.is_some_and(|p| p.2 == shape) {
        display::output::cursor(x, y, None)
    } else {
        upload_desktop_cursor(desktop, x, y)
    };
    if submitted.is_err() {
        // output::cursor 已尝试隐藏硬件指针。同一帧补绘软件指针，不再重试故障队列。
        if let Some(clip) = desktop.set_hardware_cursor(false).bounds() {
            desktop.render(target, clip);
        }
        return None;
    }
    Some((x, y, shape))
}

#[cfg(feature = "desktop-ui")]
fn desktop_ui_loop() -> bool {
    let mut frame = match crate::frame::Frame::output() {
        Ok(f) => f,
        Err(e) => {
            crate::log_warn!("desktop-ui: 拿不到帧缓冲（{:?}）⇒ 回退文本产品档", e);
            return false;
        }
    };
    let db = frame.enable_double_buffer();
    let (fw, fh, _pitch) = frame.geom();
    let w = fw.min(u64::from(u16::MAX)) as u16;
    let h = fh.min(u64::from(u16::MAX)) as u16;
    if w == 0 || h == 0 {
        crate::log_warn!("desktop-ui: 帧缓冲几何为 0（{}x{}）⇒ 回退文本产品档", fw, fh);
        return false;
    }
    let mut desktop = aui_desktop::Desktop::new(w, h);
    let info0 = kernel_system_info();
    let _ = desktop.apply_system_info(info0);
    // ADR-829：任务监视器首拍回填（之后每秒随 uptime 秒变化再采）。
    let snap0 = kernel_task_snapshot();
    let _ = desktop.apply_task_snapshot(&snap0);
    crate::log_info!(
        "desktop-ui: 任务监视 首拍 tasks={} running={} cores={} rows={}{}",
        snap0.tasks_total,
        snap0.tasks_running,
        snap0.cores_online,
        snap0.row_len,
        if snap0.tasks_total > snap0.row_len as u16 {
            "（行数截断到上限）"
        } else {
            ""
        }
    );
    match kernel_storage_info() {
        Ok(s) => {
            let _ = desktop.apply_storage_info(s);
            crate::log_info!(
                "desktop-ui: 文件系统回填 FAT32 根卷 总容量={}B 已用={}B 文件={} 目录={} 只读=true",
                s.total_bytes,
                s.data_bytes,
                s.files,
                s.dirs
            );
        }
        Err(e) => {
            let _ = desktop.apply_storage_info(aui_desktop::StorageInfo {
                mounted: false,
                read_only: true,
                total_bytes: 0,
                data_bytes: 0,
                files: 0,
                dirs: 0,
            });
            crate::log_warn!("desktop-ui: 文件系统用量读取失败 {:?}（存储页显示未挂载）", e);
        }
    }
    let _ = apply_kernel_fs_snapshot(&mut desktop);
    // ADR-839/840：性能 / 服务 / 启动 / 30 天历史首拍回填（随后每秒刷新）。
    let _ = crate::virtio::bind_net();
    let perf0 = kernel_perf_snapshot();
    let _ = desktop.apply_perf_snapshot(&perf0);
    let svc0 = kernel_service_snapshot();
    let _ = desktop.apply_service_snapshot(&svc0);
    let st0 = kernel_startup_snapshot();
    let _ = desktop.apply_startup_snapshot(&st0);
    let hist_writable = if let Some(_g) = crate::filesystem::fsw_lock::lock() {
        crate::filesystem::fs_rw::mount().is_ok()
    } else {
        false
    };
    let mut hist = history_load().unwrap_or(crate::taskmon::HISTORY_TABLE_EMPTY);
    let hist_loaded = hist.len;
    let hist_day = hist.begin_session();
    let mut hist_persisted = false;
    let mut hist_prev_tsc = 0u64;
    let mut hist_prev_busy = [0u64; aui_desktop::MON_CORES];
    let mut hist_last_save_sec = 0u32;
    history_record_sample(&mut hist, &perf0, 0, &hist_prev_busy, snap0.tasks_total);
    if hist_writable {
        hist_persisted = history_save(&hist);
    }
    let _ = desktop.apply_history_snapshot(&kernel_history_snapshot(
        &hist,
        hist_writable,
        hist_persisted,
    ));
    crate::log_info!(
        "desktop-ui: 监视器性能/服务/启动/历史已接入 cores={} svc_mask={} startup_mask={} hist_loaded={} hist_len={} writable={} persisted={} day={}",
        perf0.cores_online,
        svc0.running_mask,
        st0.active_mask,
        hist_loaded,
        hist.len,
        hist_writable,
        hist_persisted,
        hist_day
    );
    // ADR-820：AUI 终端的内核侧 CLI —— 启动横幅与无 UI 文件档同一行，首帧即可见。
    desktop.term_output(b"Aurora OS ");
    desktop.term_output(crate::sysinfo::VERSION);
    desktop.term_output(b" (tty1)\n");
    let _ = desktop.term_finish();
    crate::log_info!(
        "desktop-ui: 系统诊断回填 CPU={} 核 内存={} MiB 可用={} MiB",
        info0.cpu_cores,
        info0.mem_total_mib,
        info0.mem_free_mib
    );
    match crate::sysctl::apply_ui_snapshot(desktop.settings_ui(), desktop.settings_overview()) {
        Ok(()) => {
            apply_kernel_input_settings();
            crate::log_info!(
                "desktop-ui: 设置已接入内核 sysctl（18 组配置；指针速度={}‰ 主按键={} 自然滚动={}）",
                crate::mouse::pointer_speed_permille(),
                if crate::mouse::primary_button_left() { "左" } else { "右" },
                crate::sysctl::input().natural_scroll
            );
        }
        Err(e) => crate::log_warn!("desktop-ui: 初始设置快照越界 {:?}（保留内核默认值）", e),
    }
    let mut last_settings_rev = desktop.settings_revision();
    let mut natural_scroll = crate::sysctl::input().natural_scroll;
    let mut last_info_sec = clock::uptime_micros().map(|us| (us / 1_000_000) as u32);
    crate::log_info!(
        "desktop-ui: AUI 桌面启动 分辨率={}x{} 双缓冲={}",
        w,
        h,
        db
    );
    let mut target = FrameTarget { frame: &frame, w, h };
    #[cfg(feature = "virtio-gpu")]
    let use_cursor = display::output::is_gpu();
    #[cfg(feature = "virtio-gpu")]
    let _ = desktop.set_hardware_cursor(use_cursor); // 首帧全屏重绘已覆盖切换区域。
    desktop.render(&mut target, aui_desktop::rect(0, 0, w, h));
    #[cfg(feature = "virtio-gpu")]
    let mut cursor = if use_cursor {
        sync_desktop_cursor(&mut desktop, &mut target, None, false)
    } else {
        None
    };
    if let Err(e) = frame.present_checked() {
        crate::log_warn!("desktop-ui: present failed {:?}", e);
        return false;
    }
    let mut presenter = match frame::DesktopPresenter::new(&frame) {
        Ok(presenter) => presenter,
        Err(e) => {
            crate::log_warn!("desktop-ui: present failed {:?}", e);
            return false;
        }
    };
    // 桌面独占字符环：Esc/Enter 留在环里（不落 UI 单槽），Ctrl+C/V/X 也不被终端快捷键旁路。
    crate::kbd::set_ui_capture(false);
    crate::kbd::set_shortcut_capture(false);
    // `calibrate_clock_once` 收尾会停表；桌面拍与 uptime/调度 tick 需要定时器在跑。
    let timer_was_running = apic::timer_running();
    if !timer_was_running && apic::timer_start().is_err() {
        crate::log_warn!("desktop-ui: APIC 定时器起不来 —— uptime 可能显示 --:--:--");
    }
    crate::log_info!("desktop-ui: ready 事件循环进入（PS/2 键鼠 + 脏矩形重绘）");
    let mut last_ptr = (i32::MIN, i32::MIN);
    let mut last_left = false;
    let mut first_dirty_logged = false;
    loop {
        // 一帧窗口（约 16 ms）：必须开中断自旋，否则 IRQ1/IRQ12 进不来。
        let progress = apic::with_interrupts(|| -> Result<(), frame::FrameError> {
            let t0 = tsc::now();
            let span = clock::window_cycles(1);
            // One nonblocking probe per slice of the existing input window.
            // A busy device cannot extend this loop or stall the next paint.
            #[cfg(feature = "gpu-async")]
            let mut next_poll = 0;
            loop {
                let elapsed = tsc::now().wrapping_sub(t0);
                if elapsed >= span {
                    break;
                }
                #[cfg(feature = "gpu-async")]
                if presenter.pending() && elapsed >= next_poll {
                    presenter.poll()?;
                    next_poll = elapsed.saturating_add((span / 128).max(1));
                }
                core::hint::spin_loop();
            }
            Ok(())
        });
        if let Err(e) = progress {
            crate::log_warn!("desktop-ui: present failed {:?}", e);
            return false;
        }
        let mut dirty = aui_desktop::Update::none();
        // 指针位置 + 左键按住状态（标题栏拖动靠"按住"这一格）。
        let (mx, my) = crate::mouse::pos();
        let px = mx.clamp(0, i32::from(w) - 1) as u16;
        let py = my.clamp(0, i32::from(h) - 1) as u16;
        let buttons = crate::mouse::buttons();
        let left = buttons & 0x01 != 0;
        // 单槽点击保存按下沿坐标，pos() 却可能已是本拍拖动终点。先建立拖动锚，
        // 再分发当前坐标和按键状态；同拍松开也要消掉拖动候选。
        let mut click_handled = false;
        while let Some((cx, cy)) = crate::mouse::take_click() {
            let x = cx.clamp(0, i32::from(w) - 1) as u16;
            let y = cy.clamp(0, i32::from(h) - 1) as u16;
            dirty.merge(desktop.on_click(x, y));
            click_handled = true;
        }
        if click_handled || (mx, my) != last_ptr || left != last_left {
            dirty.merge(desktop.on_pointer_move(px, py, left));
            last_ptr = (mx, my);
            last_left = left;
        }
        while let Some((cx, cy)) = crate::mouse::take_right_click() {
            let x = cx.clamp(0, i32::from(w) - 1) as u16;
            let y = cy.clamp(0, i32::from(h) - 1) as u16;
            dirty.merge(desktop.on_right_click(x, y));
        }
        // ADR-810：设置页状态变化后整组同步进内核 sysctl，并把输入/设备组
        // 立刻落到 PS/2 鼠标驱动（速度/主按键）与滚轮方向消费面。
        if desktop.settings_revision() != last_settings_rev {
            last_settings_rev = desktop.settings_revision();
            let prev_input = crate::sysctl::input();
            match crate::sysctl::apply_ui_snapshot(
                desktop.settings_ui(),
                desktop.settings_overview(),
            ) {
                Ok(()) => {
                    apply_kernel_input_settings();
                    let next_input = crate::sysctl::input();
                    natural_scroll = next_input.natural_scroll;
                    if next_input.pointer_speed_permille != prev_input.pointer_speed_permille
                        || next_input.primary_button_left != prev_input.primary_button_left
                        || next_input.natural_scroll != prev_input.natural_scroll
                    {
                        crate::log_info!(
                            "desktop-ui: 输入设置已同步 指针速度={}‰ 主按键={} 自然滚动={}",
                            crate::mouse::pointer_speed_permille(),
                            if crate::mouse::primary_button_left() { "左" } else { "右" },
                            next_input.natural_scroll
                        );
                    }
                }
                Err(e) => crate::log_warn!("desktop-ui: 设置快照越界 {:?}（本次未提交）", e),
            }
        }
        let wheel = crate::mouse::take_wheel();
        if wheel != 0 {
            let wheel = crate::sysctl::apply_wheel_delta(wheel, natural_scroll);
            dirty.merge(desktop.on_wheel(wheel));
        }
        // 键盘字符环全归桌面（本档不起 shell 用户任务，不存在竞争者）。
        // 文件窗口按字符入环顺序处理带修饰的 Tab，弹层和输入框由 files_list_active 判定。
        while let Some((c, tab_mods)) = crate::kbd::read_char_with_tab_modifiers() {
            if tab_mods != 0 && desktop.focused_app() == Some(aui_desktop::App::Files) {
                dirty.merge(desktop.on_ui_key(aui_desktop::settings_access::UI_TAB | tab_mods));
            } else {
                dirty.merge(desktop.on_key(c));
            }
        }
        // ADR-814：方向键 / Home / End / PageUp / PageDown / Delete（带 Shift/Ctrl 修饰位）
        // 走 UI 单槽，由 AUI 按当前焦点分派。
        while let Some(k) = crate::kbd::take_ui_key() {
            dirty.merge(desktop.on_ui_key(k));
        }
        // ADR-814 后续：文件管理器点开文件后从这里取请求，读只读根卷并灌进编辑器。
        while let Some(req) = desktop.take_editor_open_request() {
            dirty.merge(desktop_editor_handle(&mut desktop, req));
        }
        while let Some(page) = desktop.take_editor_page_request() {
            dirty.merge(desktop_editor_page_handle(&mut desktop, page));
        }
        // ADR-820：终端回车后的命令请求交给内核侧 CLI 执行（输出流式回喂终端）。
        while let Some(req) = desktop.take_editor_cli_request() {
            dirty.merge(term_cli::handle(&mut desktop, req, term_cli::CliTarget::Editor));
        }
        while let Some(req) = desktop.take_term_request() {
            dirty.merge(term_cli::handle(&mut desktop, req, term_cli::CliTarget::Terminal));
        }
        // ADR-838：文件管理器对 `/w` 可写卷的新建/删除动作交给内核 FAT32 写原语。
        while let Some(action) = desktop.take_files_action() {
            dirty.merge(apply_kernel_files_action(&mut desktop, action));
        }
        if let Some(upd) = desktop.service_editor_save(save_editor_copy) {
            dirty.merge(upd);
            dirty.merge(apply_kernel_fs_snapshot(&mut desktop));
        }
        dirty.merge(desktop.tick(clock::uptime_micros()));
        // 每秒把真实 CPU 在线数 / 物理帧账本回填到系统诊断页，替换设计稿占位值。
        let info_sec = clock::uptime_micros().map(|us| (us / 1_000_000) as u32);
        if info_sec != last_info_sec {
            last_info_sec = info_sec;
            dirty.merge(desktop.apply_system_info(kernel_system_info()));
            // ADR-829：每秒一次任务监视快照（真实任务/CPU/内存/磁盘）。
            let snap = kernel_task_snapshot();
            dirty.merge(desktop.apply_task_snapshot(&snap));
            // ADR-839：每秒一次性能快照（每核占用/内存/根卷/网络）。
            let perf = kernel_perf_snapshot();
            dirty.merge(desktop.apply_perf_snapshot(&perf));
            // ADR-840：服务 / 启动注册表位图（真实探测，只读）。
            dirty.merge(desktop.apply_service_snapshot(&kernel_service_snapshot()));
            dirty.merge(desktop.apply_startup_snapshot(&kernel_startup_snapshot()));
            dirty.merge(apply_kernel_conn_snapshot(&mut desktop));
            // ADR-840：30 天历史，每秒并入一个加权样本，每 5 秒落盘 /w/HISTORY.DAT。
            history_record_sample(&mut hist, &perf, hist_prev_tsc, &hist_prev_busy, snap.tasks_total);
            hist_prev_tsc = perf.tsc;
            hist_prev_busy = perf.core_busy;
            let sec_now = info_sec.unwrap_or(0);
            if hist_writable
                && sec_now != 0
                && sec_now % 5 == 0
                && sec_now != hist_last_save_sec
            {
                hist_last_save_sec = sec_now;
                let ok = history_save(&hist);
                if ok != hist_persisted {
                    hist_persisted = ok;
                    if ok {
                        crate::log_info!("desktop-ui: 30 天历史已落盘 /w/HISTORY.DAT len={}", hist.len);
                    } else {
                        crate::log_warn!("desktop-ui: 30 天历史落盘失败 len={}", hist.len);
                    }
                }
            }
            dirty.merge(desktop.apply_history_snapshot(&kernel_history_snapshot(
                &hist,
                hist_writable,
                hist_persisted,
            )));
        }
        // ADR-829：监视器「结束任务」请求 → 内核 taskmon::kill_task，再回执到底栏通知。
        while let Some(action) = desktop.take_monitor_action() {
            match action {
                aui_desktop::MonitorAction::KillTask { gidx } => match crate::taskmon::kill_task(gidx) {
                    Ok(()) => {
                        dirty.merge(desktop.note_monitor_kill(true));
                        crate::log_info!("desktop-ui: 任务监视 kill gidx={} result=ok", gidx);
                    }
                    Err(e) => {
                        dirty.merge(desktop.note_monitor_kill(false));
                        crate::log_info!("desktop-ui: 任务监视 kill gidx={} result=err({:?})", gidx, e);
                    }
                },
            }
        }
        for i in 0..dirty.len() {
            if let Some(r) = dirty.get(i) {
                desktop.render(&mut target, r);
            }
        }
        // 纯移动不产生桌面脏区，也必须发 MOVE。只在回退补绘时额外提交桌面。
        #[cfg(feature = "virtio-gpu")]
        let cursor_redrawn = if cursor.is_some() {
            cursor = sync_desktop_cursor(&mut desktop, &mut target, cursor, presenter.pending());
            cursor.is_none()
        } else {
            false
        };
        #[cfg(not(feature = "virtio-gpu"))]
        let cursor_redrawn = false;
        match presenter.present(!dirty.is_empty() || cursor_redrawn) {
            Ok(true) if !first_dirty_logged => {
                first_dirty_logged = true;
                crate::log_info!("desktop-ui: 首帧脏矩形提交 n={}", dirty.len());
            }
            Ok(_) => {}
            Err(e) => {
                crate::log_warn!("desktop-ui: present failed {:?}", e);
                return false;
            }
        }
    }
}

/// beta ISO/实机产品档入口：跳过仅供 QEMU 判定矩阵使用的 ktests，直接进入多会话桌面。
///
/// 必须与 `live-iso = ["wm", "resident-init"]` 同开：帧缓冲、键鼠与图形终端在
/// `kmain` 前面的 Stage 已经初始化完毕，本函数只负责起 0/1 号 shell 会话并进入
/// 常驻重画循环。默认档与既有测试档在 `#[cfg]` 下整段不编译，串口契约不变。
///
/// ADR-796：叠加 `desktop-ui` 时先试 AUI 系统桌面（拿不到帧缓冲才回退本函数原有文本档）。
#[cfg(feature = "live-iso")]
fn live_boot() -> ! {
    // 补上 TSC/时钟标定：产品档跳过 ktests 时没有别的入口调它，
    // 致使 SYS_CLOCK_UPTIME 返 -1、ping 计时是 `?`。标定幂等：失败时保留原始的 -1，不编数字。
    let _ = crate::calibrate_clock_once();
    #[cfg(feature = "desktop-ui")]
    {
        crate::log_info!("desktop-ui: beta 产品档：跳过 ktests，直接进入 AUI 系统桌面（自研 GUI）");
        if desktop_ui_loop() {
            crate::log_info!("desktop-ui: 事件循环退出（不应发生）");
        }
        crate::log_warn!("desktop-ui: 未进入桌面 ⇒ 回退 live-iso 文本产品档");
    }
    crate::log_info!("live-iso: beta 产品档：跳过 ktests，直接进入多会话桌面");
    let init_task = stage_init_user(0);
    SESSION_TASK[0].store(init_task.unwrap_or(0), Ordering::Relaxed);
    #[cfg(feature = "multisession")]
    {
        let second = stage_init_user(1);
        SESSION_TASK[1].store(second.unwrap_or(0), Ordering::Relaxed);
        crate::log_info!("multisession: 第二个会话 任务={:?}", second);
    }
    stage_fbcon_tail(0, 0, false);
    crate::log_info!("live-iso: 会话已启动 主会话={:?} ⇒ 进入常驻桌面", init_task);
    park_until_init_exits(init_task);
    crate::log_info!("live-iso: 会话已收工，系统停机");
    crate::arch::x86_64::trap::halt_forever()
}

/// `ktest::run_all` 返回之后的全部收尾：读数、判定、交付退出码。
///
/// **为什么单独一个函数**（ADR-760 第三十五片）：第三十四片量到用例链的深栈是
/// 42 KB，而这条函数的帧独占 12,376 字节（三个 `sub rsp, 4096` 的 stack probe +
/// 88）。那 12 KB 里绝大多数是判定段的局部量（`apic::counts()` 的 `irq` 数组、
/// 各 `*_stats()` 的返回结构、几十个 `format_args!` 实参），它们在跑用例时一个都
/// 还没用上，**却整段压在用例头顶**。拆开之后用例链只承担前半段的帧。
///
/// 拆出来的这一半照样可以很深 —— 但它跑在 `run_all` **返回之后**，不再叠在用例
/// 的深栈上，所以对「用例会不会踩穿」没有贡献。
fn verdict_and_exit(s: ktest::Summary) -> ! {
    // §9.6 的账本：开机到现在看过几次心跳、报过几次、处置过几次。处置次数今天必须是 0，
    // 它变成非 0 的那一天就是"把核摘线"真的实现了的那一天（在那之前它只是个计数器）。
    let (wd_samples, wd_windows, wd_events, wd_mask, wd_actions) = watchdog::stats();
    crate::log_info!(
        "watchdog: 采样={} 报警窗口={} 核次={} 末位图={:#x} 处置={}",
        wd_samples,
        wd_windows,
        wd_events,
        wd_mask,
        wd_actions
    );
    // 健康条件：本轮用例一条没红且表不是空的 ⇒ 把连续失败计数清回 0
    if s.failed == 0 && !s.table_invalid {
        boot_guard::mark_healthy();
    }
    // 用例跑完才让 AP 停机（放在用例之间会让同一条用例在两种链接顺序下给出两种结论）。
    // 停机之后再把 per-CPU 的数打出来，免得 hlt 之前的读数被后面的 tick 追改。
    smp::stop_aps();
    // ADR-019 的那次**显式**回收：前提条件此刻才成立——所有 AP 都已经从 bootloader 给的
    // 启动栈上走开并停机（stop_aps 里逐个等到"已关定时器 + 已关 IF"的信号，并把它们摘下线）。
    // 回收必须在 stop_aps 之后、也必须在最后一次用到 mp.cpu_ptrs 之后：
    // 那些 mp_info 结构本身就住在可回收内存里。
    let reclaimed = mm::reclaim_bootloader_regions();
    crate::log_info!(
        "smp final: released={} online={} stuck_online={} cpu_ticks={:?} bsp_ticks={}",
        smp::released_count(), cpu::online_count(), smp::stuck_online_count(), apic::cpu_ticks_all(), sched::ticks_of(cpu::BSP_SLOT)
    );
    crate::log_info!(
        "mm: bootloader regions reclaimed = {} frames ({} MiB) ; free frames now {}",
        reclaimed, reclaimed * mm::PAGE / (1024 * 1024), mm::free_frames()
    );
    let ls = sync::stats();
    crate::log_info!(
        "sync: acquires={} order_violations={} reentrant_hits={} wait_events={} wait_spins={} wait_max={} wait_timeouts={}",
        ls.acquires, ls.order_violations, ls.reentrant_hits, ls.wait_events, ls.wait_spins_total,
        ls.wait_max_cycles, ls.wait_timeouts
    );
    crate::log_info!("percpu: registered={} unmatched_self_lookups={}", cpu::registered(), cpu::unmatched_self_lookups());
    // P5 的见证读数：idle 与 AP 工人真的进了 hlt（内核自报，宿主机解析这一行；
    // 不是独立见证——`-d int` 不记录 hlt，仓库里没有数它的仪器，见 ADR-057）
    crate::log_info!(
        "idle hlt: bsp={} ap={:?}（自报数；判据在 t_percpu_queues）",
        sched::idle_hlt_count(cpu::BSP_SLOT),
        [smp::ap_worker_hlt(1), smp::ap_worker_hlt(2), smp::ap_worker_hlt(3)]);
    // 任务栈水位（ADR-760 第三十六片）：`STACK_USED_*` 从第三十片起就一直在
    // `reap_slot` 里采，但 `stack_watermarks()` 从来没有调用者 —— 数据在采、没人看。
    // 这一行让"产品栈最深到过多少"从黑箱变成读数。`max` 是**历史最深绝对值**，
    // 不是百分比：`stack: task=` 那行只在超过 75% 时才打，所以低于阈值的真实峰值
    // 一直读不到。五个量都是 Relaxed，读数可能不是同一瞬间的快照；这是末日读数，
    // 值本身不需要一致。
    {
        let (covered, uncovered) = sched::stack_sample_resident(cpu::BSP_SLOT);
        let (last, max, max_id, full, samples) = sched::stack_watermarks();
        crate::log_info!(
            "stack: 任务栈水位 观测={} 最深={} 最深任务={} 全满次数={} 最近={} 常驻覆盖={} 未覆盖={}",
            samples,
            max,
            max_id,
            full,
            last,
            covered,
            uncovered
        );
    }
    let c = mm::counters();
    crate::log_info!(
        "mm counters: map_calls={} mapped_pages={} unmapped_pages={} page_table_pages={} early_pool={} as_pt_live={} cr3_writes={}",
        c.map_calls, c.mapped_pages, c.unmapped_pages, c.page_table_pages, c.early_pool_used,
        c.as_pt_live, c.cr3_writes
    );
    tsc::stage("ktests");

    // ---- P3 / P4 交付（§12.4.1）。P3 的两条路径分开报；一条都没取到就是量具坏了，
    // 必须让它进判定条件而不是留一行空数字——量具不出数不等于出数为 0。
    let pr = trap::p3_resume_stats();
    let pf = trap::p3_fatal_stats();
    let p5 = trap::p5_irq_stats();
    #[cfg(not(feature = "fault-no-irq-settle"))]
    apic::with_interrupts(|| tsc::spin(1_000_000));
    let c = apic::counts();
    let rust_irq_total: usize = c.irq.iter().sum::<usize>() + c.unexpected + c.spurious + c.resched;
    let (n1, mean1, min1, max1) = sched::p1_stats();
    crate::log_info!("p1 switch: samples={} mean={} min={} max={} cycles", n1, mean1, min1, max1);
    // P1 也按 CPU 分行（M3b-2b）。注意这里**不能**写"之前 min 涨了是因为混样"：
    // 分行之后 BSP 自己那一行还是 2603（AP 的行 3090~3572），而 AP 不参与调度的 M3b-1
    // 是同一条尺子的 462~987。涨的原因尚未归因（最可能是宿主侧争用），已挂任务 #11。
    // 这一行的用途是让"哪个核的样本进了哪个数"变成可见的，而不是给出因果。
    for (cpu, n, mean, min, max) in sched::p1_with_samples() {
        crate::log_info!("p1 percpu cpu{}: samples={} mean={} min={} max={} cycles", cpu, n, mean, min, max);
    }
    // P2（§12.4 的"驱动接口往返开销"）在这里采：ktests 已经跑完，设备与页框都在
    // 稳态里，探针自己认领、自己撤销
    p2_probe();
    crate::log_info!(
        "p5 irq: samples={} mean={} min={} max={} last_vec={:#x} cycles | rust total={} irq0={} irq1..15={} 按CPU={:?} unexpected={} spurious={} eoi={} | PF_TAKEN={}",
        p5.faults, p5.mean_cycles, p5.min_cycles, p5.max_cycles, trap::p5_last_vec(),
        rust_irq_total, c.irq[0], c.irq[1..].iter().sum::<usize>(), irq::by_cpu(), c.unexpected, c.spurious, c.eois,
        trap::PF_TAKEN.load(Ordering::Relaxed)
    );
    crate::log_info!(
        "p3 resume: faults={} mean={} min={} max={} cycles",
        pr.faults, pr.mean_cycles, pr.min_cycles, pr.max_cycles
    );
    // 边界移动之后的读数说明（ADR-021 同段记录）：P3/P5 的下界从"异常桩第一条指令"
    // 移到"进 Rust 垫片"，上界从"寄存器恢复之后"移到"垫片末尾"，并且整张表按 CPU 分行。
    // 所以这三行与 M3a/M3b-1 存档里的数字**不可直接比**；能比的只有同一构建内部的比值
    // （那正是 §12.4.1 规则 3 的判别方式，bench 就是这么判的）。
    for ps in trap::p_stats_all().iter() {
        if ps.cpu >= crate::arch::x86_64::cpu::registered() && ps.cpu != crate::arch::x86_64::cpu::BSP_SLOT {
            continue;
        }
        if ps.cpu != crate::arch::x86_64::cpu::BSP_SLOT && ps.irq.faults == 0 && ps.resume.faults == 0 {
            continue; // 没登记或没样本的槽位不占一行
        }
        crate::log_info!(
            "p percpu cpu{}: p3(faults={} min={}) p5(faults={} mean={} min={} max={} last_vec={:#x}) fatal(faults={} min={}) p7(faults={} mean={} min={})",
            ps.cpu, ps.resume.faults, ps.resume.min_cycles, ps.irq.faults, ps.irq.mean_cycles,
            ps.irq.min_cycles, ps.irq.max_cycles, ps.last_vec, ps.fatal.faults, ps.fatal.min_cycles,
            ps.syscall.faults, ps.syscall.mean_cycles, ps.syscall.min_cycles
        );
    }
    crate::log_info!(
        "p totals across cpus: p5_samples={} p3_faults={} (对照：apic 侧计数与 PF_TAKEN)",
        trap::p5_samples_total(), trap::p3_faults_total()
    );
    crate::log_info!(
        "p3 fatal: faults={} mean={} min={} max={} cycles (fatal path = detect + stop prep, excludes crash dump emission)",
        pf.faults, pf.mean_cycles, pf.min_cycles, pf.max_cycles
    );
    // µs 列只有在标定成功之后才出现；没标定就只报 cycles，**不回退成"假设 1 GHz"**
    let us = clock::micros(tsc::elapsed());
    match us {
        Some(v) => crate::log_info!(
            "p4: stages={} total={} cycles = ~{} us (estimated: TSC not invariant, so long spans drift) serial_bytes={}",
            tsc::total_stages(), tsc::elapsed(), v, serial::bytes_out()
        ),
        None => crate::log_info!(
            "p4: stages={} total={} cycles (no calibration -> cycles only) serial_bytes={}",
            tsc::total_stages(), tsc::elapsed(), serial::bytes_out()
        ),
    }

    // 量具自检：样本数>0 且 min<=mean<=max。这一条不是装饰——asm 里 min/max 的分支方向
    // 写反时，mean 看着完全正常而 min 停在 u64::MAX、max 停在 0，只有这条链能抓住它。
    // 它不进 ktest 表而进判定，因为表的枚举顺序不由源码顺序决定，用例之间不能假设
    // "前面已经有人触发过故障"。
    let ruler_ok = pr.faults > 0 && pr.min_cycles <= pr.mean_cycles && pr.mean_cycles <= pr.max_cycles;
    crate::log_info!("p3 ruler: samples_ok={} min<=mean<=max={}", pr.faults > 0, pr.min_cycles <= pr.mean_cycles && pr.mean_cycles <= pr.max_cycles);

    // S4a（W5 第一片，BACKLOG §229）：产品路径**真起 ring3**。放在判定之前、ktests 之后，
    // 这样用例读数不受影响，而 hello 的输出能进同一份串口。
    // S5d：接住 init 的任务号——判定之后要不要等它，由 `park_until_init_exits` 说。
    // A3 验收档（ADR-131）：shell 要能 `run` 卷上的 ELF ⇒ 产品路径必须先认领盘
    // （22 号 `fs_open::open` 自 mount 固定卷，但卷得先被驱动 probe 过；此前只有测试路径做）。
    #[cfg(feature = "a3-shell")]
    {
        match crate::ahci::init() {
            Ok(info) => crate::log_info!("a3-shell: AHCI 认领 ports={}", info.ports),
            Err(e) => crate::log_warn!("a3-shell: AHCI 认领失败 {:?}", e),
        }
        // 挂根换卷A（口 3，根目录有 HELLO.ELF）；此刻还没有任何 VFS 句柄。
        // a3-ls-deep：换多级真卷（口 5）——长名（LFN）只在那一块上有。
        let s5_volume = cfg!(feature = "s5-stress") || ahci::enumerate().is_ok_and(|e| e.ports[..e.n].iter().any(|p| p.num == 1 && p.is_sata_disk()));
        let port = if s5_volume { 1 } else if cfg!(feature = "a3-ls-deep") { 5 } else { 3 };
        crate::filesystem::fs_open::set_port(port);
    }
    // A2 切片（ADR-130）：判定档不起交互会话（句柄表 16 格留给判定路径）。
    // init_task 的作用域提到两 cfg 块之外：判定后的 `park_until_init_exits` 两个分支都要它。
    #[cfg(not(feature = "a2-exec"))]
    let init_task = stage_init_user(0);
    #[cfg(feature = "a2-exec")]
    {
        stage_a2_exec();
        SESSION_TASK[0].store(0, core::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(not(feature = "a2-exec"))]
    {
        // S4a（W5 第一片，BACKLOG §229）：产品路径**真起 ring3**。放在判定之前、ktests 之后，
        // 这样用例读数不受影响，而 hello 的输出能进同一份串口。
        // S5d：接住 init 的任务号——判定之后要不要等它，由 `park_until_init_exits` 说。
        // ADR-097：留一份任务号给关闭路径（`×` 关的是会话，不是整机）。
        SESSION_TASK[0].store(init_task.unwrap_or(0), core::sync::atomic::Ordering::Relaxed);
    }
    // S6p：第二个会话（多标签）。**只在新特性下起**：既有变体的任务与句柄账一格不动。
    #[cfg(feature = "multisession")]
    {
        let second = stage_init_user(1);
        // S6q 补记三：窗口条目上的 `×` 要能终止这个会话 ⇒ 任务号留一份给 `LiveTerm` 用。
        SESSION_TASK[1].store(second.unwrap_or(0), Ordering::Relaxed);
        crate::log_info!("multisession: 第二个会话 任务={:?}", second);
    }
    // S6c：init 的交互窗口结束后报键盘的六本账——**放在这里**是因为窗口之内才是按键时间，
    // 放到 verdict 之后就只数得到空闲期的包。
    #[cfg(feature = "ps2-kbd")]
    {
        let (bytes, irqs, pushed, dropped, breaks, ext, swallowed, unmapped, queued) = kbd::stats();
        crate::log_info!(
            "kbd: 字节={} 派发={} 入环={} 丢弃={} break={} 扩展={} 吞掉={} 不映射={} 排队={}",
            bytes,
            irqs,
            pushed,
            dropped,
            breaks,
            ext,
            swallowed,
            unmapped,
            queued
        );
    }
    // S6b-2：把这一跑的用例结果画到屏幕上（画面取证要像素证人，不是串口证人）
    #[cfg(feature = "framebuffer")]
    stage_fbcon_tail(s.total as usize, s.failed as usize, s.table_invalid);

    // S3（ADR-115）：三本账的合计。判定行读它——拒启那格与「无包放行」的计数都在这里。
    #[cfg(feature = "fs-open")]
    {
        let (ok_n, deny_n, uns_n) = crate::user::exec_verify_counters();
        crate::log_info!("exec-verify: 合计 通过={} 拒={} 无覆盖={}", ok_n, deny_n, uns_n);
    }
    // 判定必须同时满足：表可用且非空、无失败、异常确实被取到过、且 P3 的量具真的收到过样本
    let clean = !s.table_invalid
        && s.total > 0
        && s.failed == 0
        && trap::PF_TAKEN.load(Ordering::Relaxed) > 0
        && ruler_ok
        // ADR-889：请求了盘根 PID1 时，必须拿到退出码 0 才判 PASS（缺盘/坏镜像/子任务失败全 FAIL）。
        && (!P2_PID1_REQ.load(Ordering::Relaxed) || P2_PID1_OK.load(Ordering::Relaxed));
    if clean {
        crate::log_info!("verdict: PASS");
        #[cfg(not(feature = "a2-exec"))]
        park_until_init_exits(init_task);
        exit::finish(exit::Code::Success);
    }
    crate::log_warn!("verdict: FAIL");
    #[cfg(not(feature = "a2-exec"))]
    park_until_init_exits(init_task);
    exit::finish(exit::Code::Failed)
}

/// S5d（W5，BACKLOG §237）：`resident-init` 档在判定**打完之后不退出**，一直等到 init 自己收工
/// 才走 `debug-exit`。判定行的位置一字不动 ⇒ 日志契约不变，改的只有"什么时候停机"。
///
/// **为什么是"有界轮询"而不是一个新的无限等待**：`wait_for_task` 每一次自己登记槽、
/// 每条出口都 `task_wait_take` 取回（sched.rs 里那三条返回路径都是这个形状），
/// 所以循环调用不残留注册；而无限等待要动 sched 的等待语义——硬约束①不许顺手改的东西。
/// 顺带一条：轮询对"跨 CPU 的收工唤醒只置标志、不发 IPI"这种情形天然免疫，
/// init 落在哪颗 CPU 上都能推进。
///
/// 非常驻档这个函数体整体不存在（`#[cfg]` 不是 `cfg!`）⇒ 默认档与 `handles` 档产物逐字节不变，
/// 判定表里 `do_run(["handles"])` 那一行更不会受影响。
fn park_until_init_exits(init: Option<usize>) {
    #[cfg(feature = "resident-init")]
    {
        let Some(first) = init else { return };
        // ADR-761 同族（2026-12-17）：resident 常驻期同样要定时器自足。前面停表用例可能把
        // BSP 定时器关了；ring3 自旋任务（如 shell run 起的 HELLO，flag=0 永不自退）在无 tick
        // 时独占 CPU，wait_for_task 的窗口 deadline 靠 task_wake_tick（仅 tick/idle 驱动）永不
        // 推进 ⇒ park 死等、整机 HANG。这里若表停则启表，常驻期保持 tick（终端刷新/键鼠本就
        // 需要），收工 return 前还原。默认/handles 档无 resident-init，整段不存在 ⇒ 产物逐字节不变。
        let timer_was_running = apic::timer_running();
        if !timer_was_running {
            let _ = apic::timer_start();
        }
        let mut gidx: Option<usize> = Some(first);
        #[cfg(feature = "block-notify")]
        let mut notify = {
            let broker = crate::notify_broker::spawn(2);
            if let Ok(broker) = broker.as_ref() {
                crate::log_info!("notify-resident: broker 已起 pid={} gen={}", broker.pid, broker.proc_gen);
            } else {
                crate::log_warn!("notify-resident: broker 创建失败");
            }
            #[cfg(not(feature = "fault-notify-no-product-pump"))]
            if let Ok(port) = ahci::boot_port() {
                let mut sector = [0u8; 512];
                let read = crate::filesystem::block_io::read_checked(
                    &crate::filesystem::vfs::AhciDisk { port }, 0, &mut sector,
                    &crate::filesystem::block_io::Budget::UNBOUNDED,
                );
                crate::log_info!("notify-resident: 产品异步读={:?}", read);
            }
            broker.ok()
        };
        #[cfg(feature = "block-notify")]
        let mut notify_acked = crate::filesystem::block_notify::stats().acked_seq;
        crate::log_info!(
            "resident-init: 判定已出，等 init（任务={}）收工；没人喂命令就不会退出",
            first
        );
        // S6g：判定之后的常驻期画面**继续刷新**（terminal 的意义就在这里）。
        #[cfg(feature = "fbcon-live")]
        let mut live = LiveTerm::open();
        loop {
            // S6u：一拍 1 窗口（约 16 ms）；内容签名每 8 拍算一次。
            let mut woke = false;
            // 新建会话成功时下一拍立刻整窗重画：不再先让 tick() 单独
            // 刷一次标签栏、等最多 7 拍后才重画正文（两段上屏会看见顶部跳/闪）。
            #[cfg(feature = "fbcon-live")]
            let mut force_repaint = false;
            match gidx {
                Some(g) => {
                    woke = apic::with_interrupts(|| {
                        sched::wait_for_task(g, crate::clock::window_cycles(1))
                    });
                }
                None => {
                    // **一个会话都没有**（用户把标签全关了）：不退出，空转等 `+`/新建。
                    // 忙等一个窗口而不是 hlt：这里没有可等的任务，睡眠要动 sched 语义。
                    // **必须开中断自旋**：关着中断自旋时 IRQ1/IRQ12 进不来，
                    // 键鼠全死、画面停帧（用户实测：关完所有会话后界面卡住）。
                    apic::with_interrupts(|| {
                        let t0 = crate::tsc::now();
                        let span = crate::clock::window_cycles(1);
                        while crate::tsc::now().wrapping_sub(t0) < span {
                            core::hint::spin_loop();
                        }
                    });
                }
            }
            if woke {
                let g = gidx.unwrap_or(0);
                let pid_now = crate::sched::task_proc_id(g);
                let code_now = pid_now.map(crate::proc::proc_exit_code);
                crate::log_info!(
                    "resident-init: 0 号任务收工 任务={} 进程={:?} 退出码={:?}",
                    g,
                    pid_now,
                    code_now
                );
                // **用户裁决（2026-11-15）**：`×` = 杀死进程，不自动重开；空出来的会话格
                // 由 `+` / 面板里的"新建 shell" 再起一个**全新**的 shell（新进程、新 Job、
                // 新正文）。只有会话**自己 exit**（自愿）才按 ADR-097 收工停机。
                let mut user_closed = false;
                #[cfg(feature = "fbcon-live")]
                {
                    if CLOSE_REQ[0].swap(false, Ordering::AcqRel) {
                        crate::log_info!("会话 0 已关闭（用户）⇒ 不重开；空转等待新建");
                        gidx = None;
                        user_closed = true;
                    }
                }
                if !user_closed {
                    let ls = crate::serial::line_stats();
                    crate::log_info!(
                        "resident-init: 行锁账 持有={} 竞争={} 重入={} 超时={}",
                        ls.holds,
                        ls.contended,
                        ls.nested,
                        ls.timeouts
                    );
                    #[cfg(feature = "block-notify")]
                    if let Some(broker) = notify.take() {
                        crate::log_info!("notify-resident: broker 停止={:?}", broker.stop());
                    }
                    crate::log_info!("resident-init: init 已收工 ⇒ 系统停机");
                    if !timer_was_running {
                        let _ = apic::timer_stop();
                    }
                    return;
                }
            }
            // **新建请求**（`+` / "新建 shell"）：真正的 spawn 只在这里做。
            #[cfg(feature = "fbcon-live")]
            {
                let req = SPAWN_REQ.swap(0xFF, Ordering::AcqRel);
                if req != 0xFF {
                    let slot = req as usize;
                    crate::serial::mirror_reset_sid(slot);
                    CLOSE_REQ[slot].store(false, Ordering::Release);
                    SESSION_TASK[slot].store(0, Ordering::Relaxed);
                    match stage_init_user(slot as u8) {
                        Some(n) => {
                            SESSION_TASK[slot].store(n, Ordering::Relaxed);
                            if slot == 0 {
                                gidx = Some(n);
                            }
                            crate::user::set_active_session(slot as u8);
                            crate::log_info!("新建: 会话 {} 起来了 任务={}", slot, n);
                            // 新会话正文必须整窗重画一次（增量路径会漏掉新横幅）。
                            if let Some(t) = live.as_mut() {
                                t.sig = (u8::MAX, usize::MAX, u64::MAX, 0, 0, false, u64::MAX, false);
                            }
                            force_repaint = true;
                        }
                        None => crate::log_warn!("新建: 会话 {} 失败（资源墙）句柄表={}/16", slot, crate::handle::used()),
                    }
                }
            }
            #[cfg(all(feature = "block-notify", not(feature = "fault-notify-no-product-pump")))]
            if let Some(broker) = notify.as_ref() {
                match broker.pump() {
                    Ok(written) if written != 0 => {
                        crate::log_info!("notify-resident: 镜像 {} 条完成记录", written);
                    }
                    Err(error) => {
                        crate::log_warn!("notify-resident: broker pump 失败 {:?} ⇒ 重建", error);
                        if let Some(old) = notify.take() {
                            crate::log_info!("notify-resident: 旧 broker 收工={:?}", old.wait());
                        }
                        notify = crate::notify_broker::spawn(2).ok();
                    }
                    _ => {}
                }
                let acked = crate::filesystem::block_notify::stats().acked_seq;
                if acked != notify_acked {
                    crate::log_info!("notify-resident: ring3 已确认 seq={}", acked);
                    notify_acked = acked;
                }
            }
            #[cfg(feature = "fbcon-live")]
            if let Some(t) = live.as_mut() {
                if force_repaint || crate::main_frames() % 8 == 7 {
                    t.repaint();
                } else {
                    t.tick();
                }
            }
        }
    }
    #[cfg(all(not(feature = "resident-init"), feature = "a3-shell"))]
    {
        // A3 验收档：shell 跑完 argv 里那条命令就自己 exit，这里等它收工再交付判定。
        // 窗口给足：一次 `run` 要读卷上 17 KiB（AHCI 逐扇区，遇"发射被吞"还会恢复重发）
        // + shell 侧 5 s 的 17 号等待。8 s 实测不够（0x1e6→0x1ec 就没窗口了），给到 ~30 s。
        if let Some(g) = init {
            // wait_for_task 的超时靠 tick 推进；前面的用例可能把 BSP 定时器停了，
            // 定时器不在跑时窗口永不触发，这里自足启停并还原，避免整机永久挂死。
            let timer_was_running = apic::timer_running();
            if !timer_was_running {
                let _ = apic::timer_start();
            }
            let _ = apic::with_interrupts(|| {
                // A3 验收档收工等待（ADR-761 修复③）：原 wait_for_task 的截止唤醒在
                // KVM 下偶发丢失（§194/195「唤醒先于阻塞投递」竞态）；一旦丢失且 shell
                // 仍阻塞在 wait_for_proc(HELLO)，阻塞等待永不返回 ⇒ 整机挂到 harness 360s
                // （串口停在 verdict: PASS 之后）。改为有界轮询：每轮让出后重读任务状态
                // 与单调时钟，丢唤醒也能在窗口内退出。仅 a3-shell 测试档生效，不改产品
                // 调度唤醒原语；默认/handles 档整段不存在，产物逐字节不变。
                //
                // 修复④（2026-12-18）：预算必须回到修复③之前 `wait_for_task(g, window_cycles(samples))`
                // 的窗口量级。修复③ 写死的 60 s / 120 s / 8 s 比旧窗口小一到两个数量级：
                // KVM 上 a3-shell 收工本来就要 65~70 s（50014673018: a3-shell 65.4 s、
                // a3-cred-guest 70.2 s），s5-stress 1008~1046 s；轮询到点先退 ⇒ argv 后半截
                // 没跑、串口缺行，三行全成 CONTENT-MISMATCH（50084470351/50084450026/50084786762）。
                // 窗口按旧 samples 原样换算成 cycles，用 `tsc::now()` 比截止（不依赖
                // uptime_micros 是否已标定）；丢唤醒仍在窗口内退出，语义与 4f78768 前一致。
                let samples: u64 = if crate::filesystem::fs_open::port() == 1 {
                    if cfg!(feature = "s5-stress") { 60_000 } else { 15_000 }
                } else { 1_500 };
                let deadline_cycles = crate::clock::window_cycles(samples);
                let start_cycles = crate::tsc::now();
                // 修复⑥（2026-12-18）：这里原先还带 `spins >= 10_000_000` 兜底——错。
                // 轮询每轮是一次 `yield_now`（int 0xF0 ⇒ 抢占点 ⇒ pick_next 扫任务表），
                // 一颗 2.7 GHz KVM 宿主上实测 ~2~6 µs/轮 ⇒ 10^7 轮只够烧 20~60 s，
                // 比 tick 窗口中段先到：50112456064 的 s5-stress 只到 `svc:boot 125`
                // 就被这句 break 掉（68.1 s 收工、缺 `stress: spawns=` 行）⇒ 又成
                // CONTENT-MISMATCH。窗口本身就是 cycles 给的上界（tsc 单调），
                // 不再另设轮数闸；丢唤醒也仍在窗口内退出（同 4f78768 前语义）。
                // 修复⑨（2026-12-18）：收工态可能是 Done，也可能已被 reap 回收成 Free。
                // 50131094721 的三行 HANG（S2 PATH、S5 init、S5 stress）都是：shell 已退出、
                // 串口已经打完 `verdict: PASS` 与回收边最后一条 `va: 保留 ... 不放手`，
                // 但 shell 槽已在主循环再次观察前被 reap 标成 Free；这里只认 Done ⇒
                // 空转到 window 上界（samples=1500/15000/60000 ⇒ 数十分钟），先被 harness
                // 180s/1500s 杀掉。`stage_init_user` 的 wait_for_task 同样接受 Free
                //（S4b-2 日志里 `状态=Free 等待收工=true`），这里与它对齐。
                loop {
                    if matches!(
                        sched::state_of(g),
                        sched::TaskState::Done | sched::TaskState::Free
                    ) {
                        break;
                    }
                    if crate::tsc::now().wrapping_sub(start_cycles) >= deadline_cycles {
                        break;
                    }
                    sched::yield_now();
                }
            });
            if !timer_was_running {
                let _ = apic::timer_stop();
            }
            crate::log_info!("a3-shell: 会话收工（或窗口到）");
        }
    }
    #[cfg(all(not(feature = "resident-init"), not(feature = "a3-shell")))]
    {
        let _ = init;
    }
}

/// S4a（W5 第一片）：产品启动路径装载并跑起第一个用户程序。
///
/// **为什么这一片单独存在**：在此之前用户态执行**只在 ktest 里**，产品路径一个用户程序都不跑
/// （`main.rs` 里搜不到 `spawn_user`）⇒ 没有 init、也就不可能有 shell（BACKLOG §229）。
/// 本片只做"装载 + 跑起来 + 看到它自己的输出"；**句柄授予留 S4b**（权限只从句柄来）、
/// **`MAX_TASKS` 余量重算留 S4c**。
///
/// 装载产物用与 ktest 同源的嵌入式夹具（`ktests::common::HELLO_ELF`），
/// 从卷上取 ELF 那条路已在 L3-C 交付，这里不重做。
#[cfg(not(feature = "handles"))]
fn stage_init_user(_sid: u8) -> Option<usize> {
    let loaded = match crate::user::load(crate::ktests::common::HELLO_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_warn!("init-user: 装载失败 —— {} ⇒ 产品路径没起用户程序", crate::user::describe_load(e));
            return None;
        }
    };
    let t = match sched::spawn_user(loaded.entry, loaded.stack_top, 0, loaded.owned) {
        Ok(t) => t,
        Err(e) => {
            crate::log_warn!("init-user: spawn_user 失败 {:?} ⇒ 产品路径没起用户程序", e);
            return None;
        }
    };
    // 用户态要靠时间片轮转才跑得到；表若停着就先开（与用例同一律）。
    apic::timer_start().ok();
    let done = apic::with_interrupts(|| sched::wait_for_task(t, crate::clock::window_cycles(32)));
    // **判据是信箱不是串口**：hello 不打印，它往自己的数据段写 magic/ping/add（user/hello 的 OFF_*）。
    // 所以"产品路径真跑过 ring3"的证据是**这几个槽被用户态写过**，而不是串口出现字符串。
    // bounded_wait_done=false 是预期的：hello 写完就停在自旋里，不会自己收工。
    let magic = crate::user::read_at(loaded.data_va);
    let ping = crate::user::read_at(loaded.data_va + 8);
    let add = crate::user::read_at(loaded.data_va + 16);
    crate::log_info!(
        "init-user: 产品路径起 ring3 任务={} entry={:#x} 栈顶={:#x} 段={} 页={} 等待收工={} 信箱 magic={:?} ping={:?} add={:?}",
        t, loaded.entry, loaded.stack_top, loaded.segs, loaded.pages, done, magic, ping, add
    );
    // S5d：默认档没有控制台句柄可授，谈不上常驻 ⇒ 交回 None。
    None
}

// ---------------------------------------------------------------------------
// A2 切片（ADR-130）：产品路径上的**外部 ELF 执行**取证档。
// 与 S4a init-user 的差别只在"输入从哪来"：SI 页带 **argv 区**（args_off/args_len 赋义）
// 且 std 句柄（ROLE_STDIN/STDOUT/STDERR）经既有 16 号转移进入子进程——内核侧唯一新增
// 是 `sys_process_start` 里的 argv 区校验（决策 2）与三个 role 常量；机制面零改动。
// 正向（a2-exec）：execprobe 读 argv → 写继承的 stdout → exit(7)；
// 负样本（a2-exec-bad）：args_len 覆盖句柄表 ⇒ 16 号校验必须拒 E_INVALID。
#[cfg(feature = "a2-exec")]
fn stage_a2_exec() {
    use crate::arch::x86_64::trap::TrapFrame;
    use crate::handle::{self, Handle, RIGHT_CREATE, RIGHT_DUP, RIGHT_MAP, RIGHT_READ, RIGHT_TRANSFER, RIGHT_WRITE};
    use crate::user::{
        syscall_dispatch, SYS_ASPACE_MAP, SYS_PROCESS_CREATE, SYS_PROCESS_START,
        SYS_THREAD_CREATE, ABI_MAJOR, ABI_MINOR, SI_MAGIC, SI_DESC_BYTES, SI_DESC_HANDLE,
        SI_DESC_ROLE, SI_OFF_ARGS_LEN, SI_OFF_ARGS_OFF, SI_OFF_HANDLES, ROLE_JOB,
        ROLE_STDERR, ROLE_STDIN, ROLE_STDOUT, E_INVALID,
    };
    use crate::{proc, vmo};

    // a3-exec 档：**产品路径认领 AHCI**——22 号的 fs_open::open 自 mount 固定卷，
    // 但卷必须先被驱动 probe 过（此前只有 fs/fs-open 的 ktest 做这一步，产品路径没有；
    // execprobe 实测 open 回 -1）。这是 S3"产品路径授予文件句柄"的驱动半边。
    #[cfg(feature = "a3-exec")]
    {
        match crate::ahci::init() {
            Ok(info) => crate::log_info!("a3-exec: AHCI 认领 ports={}", info.ports),
            Err(e) => crate::log_warn!("a3-exec: AHCI 认领失败 {:?}", e),
        }
        // 挂根换到卷A（口 3，根目录有 HELLO.ELF）。**任何时候只有一个调度者在写这条**：
        // 用例全部跑完之后才走到这里，所以不会有"旧句柄挂新卷"的窗口（见 fs_open::PORT 的约定）。
        crate::filesystem::fs_open::set_port(3);
        crate::log_info!("a3-exec: 挂根=口{}（卷A，目标 /HELLO.ELF）", crate::filesystem::fs_open::port());
    }
    let Some(owner) = sched::current_identity() else {
        crate::log_warn!("a2-exec: 无启动身份 ⇒ 判定行缺席");
        return;
    };
    // 会话 1 的登记先建立（grant_console 按 sid 找会话，顺序不能反——init-user 同款顺序）。
    crate::user::begin_session_load(1);
    let mut f = TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    };
    let Some(madt) = acpi::summary().and_then(|s| s.madt) else {
        crate::log_warn!("a2-exec: 无 MADT，stdout 授不了");
        return;
    };
    if let Err(e) = serial::enable_rx(&madt) {
        crate::log_warn!("a2-exec: 控制台接收初始化失败 {:?}", e);
        return;
    }
    // stdout 句柄（console）：转移给 execprobe 的 ROLE_STDOUT/STDERR（stdin 同句柄）。
    // A2 语义：stdin/stdout/stderr 是**三个独立句柄**——16 号 transfer 同一个句柄
    // 第二次必 -5（第一次就把它从父表移走了）。三份各授各的，DUP 是 grant_console 的
    // 既有约定（init-user 同款）。
    let mut consoles = [Handle(0); 3];
    for (i, c) in consoles.iter_mut().enumerate() {
        match handle::grant_console(owner, RIGHT_READ | RIGHT_WRITE | RIGHT_DUP | RIGHT_TRANSFER, 1) {
            Ok(h) => *c = h,
            Err(e) => { crate::log_warn!("a2-exec: console {} 授予失败 {:?}", i, e); return; }
        }
    }
    // Job 句柄（CREATE）：process_create 的门票（与 init-user 同款）。
    let job = match proc::job_create(None, if cfg!(feature = "pipe") { 1024 } else { 2 }, if cfg!(feature = "pipe") { 4096 } else { 64 }) {
        Ok(v) => v,
        Err(e) => { crate::log_warn!("a2-exec: job_create 失败 {:?}", e); return; }
    };
    let jgen = proc::job_gen(job).unwrap_or(0);
    let hj = match handle::grant_job(owner, job, jgen, RIGHT_READ | RIGHT_CREATE | RIGHT_TRANSFER) {
        Ok(h) => h,
        Err(e) => { crate::log_warn!("a2-exec: grant_job 失败 {:?}", e); return; }
    };
    // 11 号：create 进程对象。
    f.rax = SYS_PROCESS_CREATE; f.rdi = hj.0; f.rsi = 0; f.rdx = 0; f.r10 = 0;
    syscall_dispatch(&mut f);
    let hp = Handle(f.rax);
    let (pid, pgen) = match handle::resolve(hp, owner, 0) {
        Ok((handle::ObjRef::Proc { slot, gen }, _)) => (slot, gen),
        _ => { crate::log_warn!("a2-exec: Proc 句柄解不开 ret={:#x}", f.rax); return; }
    };
    let Some((aslot, _)) = proc::proc_aspace(pid, pgen) else {
        crate::log_warn!("a2-exec: 进程没有 AS");
        return;
    };
    // 装载 execprobe 进子 AS（与 init-user 的会话装载同款：映射归创建者，16 号才搬得动）。
    let loaded = {
        let r = crate::user::load_into(aslot, crate::ktests::common::EXECPROBE_ELF);
        crate::user::end_session_load();
        match r {
            Ok(l) => l,
            Err(e) => { crate::log_warn!("a2-exec: load_into 失败 {}", crate::user::describe_load(e)); return; }
        }
    };
    if let Err(e) = loaded.owned.into_current() {
        crate::log_warn!("a2-exec: 映射归创建者失败 {:?}", e);
        return;
    }
    // SI 页：头 24 字节 + argv 区（280 起）+ 描述表（24 起 4 条）。
    // 负样本（a2-exec-bad）：args_off/args_len 故意压住句柄表 ⇒ 16 号校验必须拒。
    let (args_off, args_len) = if cfg!(feature = "a2-exec-bad") {
        (SI_OFF_HANDLES, 4096usize)
    } else if cfg!(feature = "a3-exec-bad") {
        // S4b：再带一条 argv[2]=`lie`——execprobe 据此在可执行段上改一个字节。
        (280usize, 25usize) // "execprobe\0/HELLO.ELF\0lie\0"
    } else if cfg!(feature = "a3-exec-seal") {
        // S4c：argv[2]=`seal`——启动成功后父进程再写段 VMO，必须被拒。
        (280usize, 26usize) // "execprobe\0/HELLO.ELF\0seal\0"
    } else if cfg!(feature = "a3-exec") {
        // S4（ADR-116）：argv[0] 是 execprobe 自己的名字，目标是 argv[1]。
        // 把目标当自己的名字，16 号的验签闸会把它当成那个文件（实测：映射不符）。
        (280usize, 21usize) // "execprobe\0/HELLO.ELF\0"
    } else {
        (280usize, 10usize)
    };
    let si = match vmo::vmo_create(1) {
        Ok(v) => v,
        Err(e) => { crate::log_warn!("a2-exec: si vmo 失败 {:?}", e); return; }
    };
    let mut hdr = [0u8; SI_OFF_HANDLES];
    hdr[0..4].copy_from_slice(&SI_MAGIC.to_le_bytes());
    hdr[4..6].copy_from_slice(&(ABI_MAJOR as u16).to_le_bytes());
    hdr[6..8].copy_from_slice(&(ABI_MINOR as u16).to_le_bytes());
    hdr[8..12].copy_from_slice(&4u32.to_le_bytes());
    hdr[SI_OFF_ARGS_OFF..SI_OFF_ARGS_OFF + 4].copy_from_slice(&(args_off as u32).to_le_bytes());
    hdr[SI_OFF_ARGS_LEN..SI_OFF_ARGS_LEN + 4].copy_from_slice(&(args_len as u32).to_le_bytes());
    if vmo::vmo_write(si, 0, &hdr) != Ok(hdr.len()) { crate::log_warn!("a2-exec: si 头写失败"); return; }
    // 描述表 4 条：Job + stdin/stdout/stderr（三口同指 console——本内核尚无独立输入源）。
    let roles = [ROLE_JOB, ROLE_STDIN, ROLE_STDOUT, ROLE_STDERR];
    let handles = [hj.0, consoles[0].0, consoles[1].0, consoles[2].0];
    for (i, (&role, &hv)) in roles.iter().zip(handles.iter()).enumerate() {
        let mut d = [0u8; SI_DESC_BYTES];
        d[SI_DESC_ROLE..SI_DESC_ROLE + 4].copy_from_slice(&role.to_le_bytes());
        d[SI_DESC_HANDLE..SI_DESC_HANDLE + 8].copy_from_slice(&hv.to_le_bytes());
        let off = SI_OFF_HANDLES + i * SI_DESC_BYTES;
        if vmo::vmo_write(si, off, &d) != Ok(SI_DESC_BYTES) {
            crate::log_warn!("a2-exec: 描述 {} 写失败", i);
            return;
        }
    }
    // argv 区：首串 "execprobe\0"（execprobe 打印 argv[0] 后判据锚点）。
    if !cfg!(feature = "a2-exec-bad") {
        // 固定 512 缓冲（ARGS_MAX）：args_len 是运行期值，不能做数组长度（E0435）。
        let mut arg = [0u8; 512];
        // a3-exec 档的目标是卷上 /HELLO.ELF（**绝对路径**：vfs_ro::lookup 拒相对路径，
        // 内核侧诊断实测 NotAbsolute）；execprobe 见 ".ELF" 后缀就走 A3 装载器分支。
        let target: &[u8] = if cfg!(feature = "a3-exec-bad") {
            b"execprobe\0/HELLO.ELF\0lie"
        } else if cfg!(feature = "a3-exec-seal") {
            b"execprobe\0/HELLO.ELF\0seal"
        } else if cfg!(feature = "a3-exec") {
            b"execprobe\0/HELLO.ELF"
        } else {
            b"execprobe"
        };
        arg[..target.len()].copy_from_slice(target);
        arg[target.len()] = 0;
        if vmo::vmo_write(si, args_off, &arg[..args_len]) != Ok(args_len) {
            crate::log_warn!("a2-exec: argv 区写失败");
            return;
        }
    }
    // si 页句柄（内核读 si 用 rdx=si 句柄；给子进程的另一份经描述表转移）。
    let si_h = match handle::grant_vmo(owner, si, RIGHT_READ | RIGHT_WRITE | RIGHT_MAP | RIGHT_TRANSFER) {
        Ok(h) => h,
        Err(e) => { crate::log_warn!("a2-exec: si 句柄授予失败 {:?}", e); return; }
    };
    // 15 号：thread。entry/栈来自装载器。
    f.rax = SYS_THREAD_CREATE; f.rdi = hp.0; f.rsi = loaded.entry; f.rdx = loaded.stack_top; f.r10 = 0;
    syscall_dispatch(&mut f);
    let ht = Handle(f.rax);
    // si 页也要经 14 号铺进**子 AS**（与 init-user 同款：地址从全局 VA 表占，登记进会话袋）。
    // a2-exec 档下 init 不起 ⇒ 用 sid=1 的那页地址（0x2_5000_0000 + PAGE）不会撞任何人。
    let si_want = 0x2_5000_0000 + crate::mm::PAGE as u64;
    crate::user::begin_session_load(1);
    f.rax = SYS_ASPACE_MAP; f.rdi = si_h.0; f.rsi = 0; f.rdx = hp.0; f.r10 = si_want;
    syscall_dispatch(&mut f);
    crate::user::end_session_load();
    let si_va = f.rax;
    // 16 号：rdi=proc, rsi=thread, rdx=si_vmo, r10=si_va（子 AS 里映射的 VA）。
    // 16 号前体检：-5 多来源，先分清是哪个句柄（ADR-098 风格）。
    // 四个描述符的 TRANSFER 探测：谁 Stale/NoSuch 一眼定位。
    f.rax = SYS_PROCESS_START; f.rdi = hp.0; f.rsi = ht.0; f.rdx = si_h.0; f.r10 = si_va;
    syscall_dispatch(&mut f);
    if f.rax != 0 {
        if cfg!(feature = "a2-exec-bad") {
            // 负样本判据：校验拒必须点名 E_INVALID(-1)。
            crate::log_info!("a2-exec-bad: argv 校验拒 ret={:#x}（期望 {:#x}）", f.rax as i64, E_INVALID as i64);
            if f.rax as i64 != E_INVALID as i64 {
                crate::log_fatal!("a2-exec-bad: 校验没有拒成 E_INVALID ⇒ 负样本闸没咬");
            }
            return;
        }
        crate::log_warn!("a2-exec: process_start 失败 ret={:#x}", f.rax);
        return;
    }
    if cfg!(feature = "a2-exec-bad") {
        crate::log_fatal!("a2-exec-bad: 越界 argv 竟然通过了校验 ⇒ ADR-130 决策 2 没生效");
        return;
    }
    // 等收工（sched::wait_for_proc 直回退出码，与 17 号同一实体）。execprobe 会 exit(7)。
    let _ = apic::timer_start();
    // 等收工走事件唤醒，预算只在失败路径生效；共享宿主停顿可到数秒，给足 10s 标称窗口。
    let code = apic::with_interrupts(|| sched::wait_for_proc(pid, crate::clock::window_cycles(1_000)));
    // 双锚点第二锚：串口里必须有 execprobe 自己打出的 argv 行（stdout 来自**继承句柄**）。
    // 期望的退出码按档：a2-exec 是探针自己的判定码 7；a3-exec 走完装载器全链后正常收尾（0）。
    let want = if cfg!(feature = "a3-exec") { Some(0u32) } else { Some(7u32) };
    crate::log_info!(
        "a2-exec: execprobe 收工 退出码={:?}（期望 {:?}）args_off={} args_len={}",
        code, want, args_off, args_len
    );

}

/// init 会话要跑的镜像。
///
/// **默认档**仍是嵌进内核的 `SHELL_ELF` 夹具（`include_bytes!`），因为那条路上的
/// 判据吃的是"内嵌字节 == 卷上字节"两仪器对账。
///
/// **`s2-initrd` 档**改成从只读根里 open `/init`：这一档的题目就是「init 从 initrd 来，
/// 不从内核镜像里来」——继续用嵌入夹具等于没验任何东西。取不到就返回空切片，让
/// `load_into` 自己去报「空 ELF」，而不是在这里静默回退到嵌入夹具
/// （静默回退会把「initrd 没挂上」伪装成「跑起来了」）。
#[cfg(feature = "handles")]
fn stage_init_image() -> &'static [u8] {
    #[cfg(feature = "s2-initrd")]
    {
        crate::filesystem::initramfs::root()
            .and_then(|fs| fs.open("/init").ok())
            .map(|f| f.as_slice())
            .unwrap_or(&[])
    }
    #[cfg(not(feature = "s2-initrd"))]
    {
        crate::ktests::common::SHELL_ELF
    }
}

/// ADR-889：cmdline 请求 AuroraFS 盘根 `/sbin/init` 自启时的结果门控。
static P2_PID1_REQ: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static P2_PID1_OK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "aurorafs-rw")]
fn aurora_pid1_cmdline_path() -> Option<&'static str> {
    if !crate::filesystem::fs_open::root_is_aurora() { return None; }
    let crate::limine::BootCmdline::Present(bytes) = crate::limine::boot_cmdline() else { return None };
    for tok in bytes.split(|b| b.is_ascii_whitespace()) {
        if let Some(val) = tok.strip_prefix(b"init=") {
            if val.starts_with(b"/") && val.len() < 120 {
                if let Ok(s) = core::str::from_utf8(val) { return Some(s); }
            }
        }
    }
    None
}
/// ADR-889：从 AuroraFS 卷把指定路径文件读进连续物理页 `mm::KBuf`（非堆分配）。
/// 放在 crate root（main 模块）组装，复用既有 `aurorafs::open` / `cursor.read_chunk`，
/// 使 `storage`（filesystem）不新增对 `memory` 的模块依赖边（`check-module-interfaces`）。
/// ADR-895 S3.1：块视图由调用方给（整盘 `AhciDisk` 或 GPT 分区 `PartitionView`），
/// `port` 是运行期根口（缓存键），不再硬编码 `/aurora` 口 2。
#[cfg(feature = "aurorafs-rw")]
fn aurora_pid1_read_kbuf(disk: &dyn crate::filesystem::vfs::Block, port: u8, path: &str, max_bytes: usize) -> Option<mm::KBuf> {
    use crate::filesystem::aurorafs as afs;
    let afs::AuroraOpened::File { mut cursor, stat } = afs::open(disk, port, path).ok()? else { return None };
    let size = stat.size as usize;
    if size == 0 || size > max_bytes {
        return None;
    }
    let mut kbuf = mm::KBuf::new(size, mm::MOD_BOOT).ok()?;
    let buf = kbuf.as_mut_slice();
    let mut done = 0usize;
    while done < size {
        match cursor.read_chunk(disk, &mut buf[done..]) {
            Ok(0) | Err(_) => return None,
            Ok(n) => done += n,
        }
    }
    Some(kbuf)
}


/// 起一个 shell 会话：`sid` 决定它拿到的控制台句柄属于哪个会话（0 号兼作 init）。
#[cfg(feature = "handles")]
fn stage_init_user(sid: u8) -> Option<usize> {
    use crate::arch::x86_64::trap::TrapFrame;
    use crate::handle::{self, Handle, RIGHT_CREATE, RIGHT_DUP, RIGHT_MAP, RIGHT_READ, RIGHT_TRANSFER, RIGHT_WRITE};
    use crate::user::{
        SYS_ASPACE_MAP, SYS_PROCESS_CREATE, SYS_PROCESS_START, SYS_THREAD_CREATE, syscall_dispatch,
        ABI_MAJOR, ABI_MINOR, SI_MAGIC, SI_OFF_HANDLES, SI_DESC_BYTES, SI_DESC_ROLE, SI_DESC_HANDLE,
        ROLE_JOB, ROLE_LOG, ROLE_SI, ROLE_CONSOLE_ECHO, E_DENIED,
    };
    use crate::{proc, vmo};
    // ADR-098 诊断：**失败不许静默**。每个 `return None` 换成一个带站点的宏；
    // 站点号 = 打补丁时该行的行号（日志里能直接回指源码）。只在失败时打一行。
    macro_rules! bail {
        ($site:literal, $led:expr, $led_n:expr, $owner:expr) => {{
            crate::log_warn!("init-user: 站点 {} 返回 None（ADR-098 诊断）句柄表={}", $site, crate::handle::used());
            for k in 0..$led_n { let _ = handle::close(Handle($led[k]), $owner); }
            crate::log_warn!("init-user: 站点 {} 清理后句柄表={}", $site, crate::handle::used());
            return None;
        }};
    }

    let Some(owner) = sched::current_identity() else {
        crate::log_warn!("init-user: 启动上下文没有身份 ⇒ 产品路径没起用户程序");
        crate::log_warn!("init-user: 站点 1187 返回 None（无身份，无已授句柄）");
        return None;
    };
    #[cfg(feature = "aurorafs-rw")]
    let aurora_pid1_path: Option<&str> = if sid == 0 { aurora_pid1_cmdline_path() } else { None };
    #[cfg(not(feature = "aurorafs-rw"))]
    let aurora_pid1_path: Option<&str> = None;
    if aurora_pid1_path.is_some() {
        P2_PID1_REQ.store(true, Ordering::Relaxed);
        P2_PID1_OK.store(false, Ordering::Relaxed);
    }
    let mut led = [0u64; 9]; // ADR-892：+1 格给 mount 能力句柄
    let mut led_n = 0usize;
    let mut f = TrapFrame {
        cr2: 0, r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0, vector: 0,
        error_code: 0, rip: 0, cs: 0, rflags: 0, rsp: 0, ss: 0,
    };
    // 根 Job 由内核持有，只在这里出示。两个句柄：一个**没有 CREATE**（判据用），一个有。
    #[cfg(feature = "fs-open")]
    let s5_volume = cfg!(feature = "pipe") || cfg!(feature = "live-iso") || crate::filesystem::fs_open::port() == 1;
    #[cfg(not(feature = "fs-open"))]
    let s5_volume = cfg!(feature = "pipe");
    // ADR-889：盘根 PID1 模式（无 pipe 特性时 s5_volume=false）默认只有 64 页额度，
    // 装不下 BusyBox 96 页段映射（job_charge_pages 超额返回 -6）；请求盘根 PID1 时同样给宽额度。
    let wide_job = s5_volume || aurora_pid1_path.is_some();
    let job = match proc::job_create(None, if wide_job { 1024 } else { 2 }, if wide_job { 4096 } else { 64 }) { Ok(v) => v, Err(e) => {
        crate::log_warn!("init-user: job_create 失败 {:?}", e); bail!(1196, led, led_n, owner);
    } };
    let jgen = proc::job_gen(job).unwrap_or(0);
    let hj_plain = match handle::grant_job(owner, job, jgen, RIGHT_READ | RIGHT_DUP) {
        Ok(h) => h, Err(_) => { crate::log_warn!("init-user: grant_job(plain) 失败"); bail!(1200, led, led_n, owner); }
    };
    let hj = match handle::grant_job(owner, job, jgen, RIGHT_READ | RIGHT_DUP | RIGHT_CREATE | RIGHT_TRANSFER) {
        Ok(h) => h, Err(_) => { crate::log_warn!("init-user: grant_job(create) 失败"); bail!(1203, led, led_n, owner); }
    };
    // ADR-892：挂载能力句柄 boot 授一次（scope=0 全局；委托收窄留 S2.2b）。
    #[cfg(feature = "mount")]
    {
        match handle::grant_mount(owner, 0, RIGHT_READ | crate::capability::handle::RIGHT_MOUNT | RIGHT_DUP | RIGHT_TRANSFER) {
            Ok(hm) => {
                crate::log_info!("init-user: mount handle granted h={}", hm.0);
                led[led_n] = hm.0; led_n += 1;
            }
            Err(_) => { crate::log_warn!("init-user: grant_mount 失败"); bail!(1205, led, led_n, owner); }
        }
    }
    // **判据①：无 CREATE 权限的 Job 句柄必须拒 E_DENIED**（权限只从句柄来）。
    f.rax = SYS_PROCESS_CREATE; f.rdi = hj_plain.0; f.rsi = 0; f.rdx = 0; f.r10 = 0;
    syscall_dispatch(&mut f);
    let denied = f.rax == E_DENIED;
    // S6p：这条"无 CREATE"句柄只服务上面那一次拒绝，**用完当场还槽**。
    // 不还的话每个会话都白占一格，而句柄表是全局 16 格（ADR-007）——
    // 第二个会话在 15 号上就是被这 16 格卡死的（`ret=-6`，而槽、袋、si 都还有空）。
    let _ = handle::close(hj_plain, owner);
    led[led_n] = hj.0; led_n += 1;
    f.rax = SYS_PROCESS_CREATE; f.rdi = hj.0;
    syscall_dispatch(&mut f);
    let hp = Handle(f.rax);
    let (pid, pgen) = match handle::resolve(hp, owner, 0) {
        Ok((handle::ObjRef::Proc { slot, gen }, _)) => (slot, gen),
        _ => { crate::log_warn!("init-user: Proc 句柄解不开 ret={:#x}", f.rax); bail!(1218, led, led_n, owner); }
    };
    led[led_n] = hp.0; led_n += 1;
    let Some((aslot, _)) = proc::proc_aspace(pid, pgen) else {
        crate::log_warn!("init-user: 进程没有 AS"); bail!(1221, led, led_n, owner);
    };
    // S4b-1 的装载器：真 ELF 进**子 AS**，映射经 aspace_map_slot（那棵树）。
    // S5c：装的是 shell 而不是 hello——控制台句柄已经在下面按 ROLE_LOG 授予，
    // 这一档的 init 从此是**交互式**的。默认档（无 handles）仍装 hello、判据仍是信箱，
    // 因为那条路没有控制台句柄可授，shell 进去只会 exit(1)。
    // ADR-098：这一段是"这个会话从全局 VA 表里占的东西"（逐段 + 栈）。
    // end 放在 match **之前**执行 ⇒ 任何一条 `return None` 都不会把作用域留在打开状态。
    let pid1_kbuf: mm::KBuf;
    let init_image_bytes: &[u8] = if let Some(p) = aurora_pid1_path {
        #[cfg(feature = "aurorafs-rw")]
        {
            // ADR-895 S3.1：init 从**运行期 Aurora 根**读——整盘根与 GPT 分区根都经
            // `with_root_block` 取同一块视图（口 + 分区），不再硬编码 /aurora 口 2 整盘。
            // 读盘目标路径来自 init= 参数（变异锚点：path 实参）。
            let root_port = crate::filesystem::fs_open::port();
            let read = crate::filesystem::fs_open::with_root_block(|b| {
                Ok::<_, crate::filesystem::vfs_ro::VfsError>(aurora_pid1_read_kbuf(b, root_port, p, 512 * 1024))
            });
            match read {
                Ok(Some(kb)) => {
                    crate::log_info!("p2-pid1: 已从 AuroraFS 盘根读到镜像 path={} bytes={}（非内嵌）", p, kb.len());
                    pid1_kbuf = kb;
                    pid1_kbuf.as_slice()
                }
                _ => {
                    crate::log_warn!("p2-pid1: 盘根读取失败 path={} ⇒ 失败关闭，不回退内嵌夹具", p);
                    bail!(88901, led, led_n, owner);
                }
            }
        }
        #[cfg(not(feature = "aurorafs-rw"))]
        { let _ = p; bail!(88902, led, led_n, owner); }
    } else {
        stage_init_image()
    };
    let loaded = {
        crate::user::begin_session_load(sid);
        let r = crate::user::load_into(aslot, init_image_bytes);
        crate::user::end_session_load();
        match r {
            Ok(l) => l,
            Err(e) => {
                // **ADR-370**：带上具体错误码。只写"内存层拒绝（其它错误码）"无法归因。
                let dbg = crate::user::debug_load(e);
                let n = dbg.iter().position(|&b| b == 0).unwrap_or(dbg.len());
                crate::log_warn!("init-user: load_into 失败 {} [{}]", crate::user::describe_load(e),
                    core::str::from_utf8(&dbg[..n]).unwrap_or("?"));
                bail!(1235, led, led_n, owner);
            }
        }
    };
    // 装载器把映射柄**交回调用方**而不是自动入袋（用例要能自己丢弃并核账）。不归创建者，
    // 这一袋就在本函数返回时落地 ⇒ 子进程的代码/栈被解映射。归了创建者，16 号的
    // `adopt_asmaps` 才搬得动：它只搬"创建者袋里目标 AS = 子 AS"的那些项。
    let owned_n = match loaded.owned.into_current() {
        Ok(n) => n,
        Err(e) => { crate::log_warn!("init-user: 映射归创建者失败 {:?}", e); bail!(1243, led, led_n, owner); }
    };
    let Some(madt) = acpi::summary().and_then(|s| s.madt) else {
        crate::log_warn!("init-user: 没有 MADT，控制台未授予"); bail!(1246, led, led_n, owner);
    };
    if let Err(e) = serial::enable_rx(&madt) {
        // live-iso 产品档：没有 COM1 时串口接收本来就不可用，控制台改走 PS/2 键盘；
        // 不能因此让会话创建失败（否则 init 返 None → 桌面立即停机）。
        #[cfg(feature = "live-iso")]
        crate::log_warn!("init-user: 控制台串口接收不可用 {:?} ⇒ 仅键盘输入", e);
        #[cfg(not(feature = "live-iso"))]
        { crate::log_warn!("init-user: 控制台接收初始化失败 {:?}", e); bail!(1249, led, led_n, owner); }
    }
    let console = match handle::grant_console(owner, RIGHT_READ | RIGHT_WRITE | RIGHT_DUP | RIGHT_TRANSFER, sid) {
        Ok(h) => h, Err(e) => { crate::log_warn!("init-user: 控制台授予失败 {:?}", e); bail!(1252, led, led_n, owner); }
    };
    led[led_n] = console.0; led_n += 1;
    // S6p：控制台反例句柄是**启动路径仪器的**，只发给 init 会话：它只被写进 si 交给
    // 子进程（今天的 shell 不读那一格），而每发一份都占全局 16 格句柄表的一格。
    let foreign = if cfg!(feature = "console-probe") && sid == 0 {
        // ADR-098 补记三：补 `RIGHT_TRANSFER`，否则写进描述表也转不走（每轮漏一格）。
        match handle::grant_console(owner, RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER, sid) {
            Ok(h) => h.0, Err(e) => { crate::log_warn!("init-user: 控制台反例句柄失败 {:?}", e); bail!(1259, led, led_n, owner); }
        }
    } else { 0 };
    if foreign != 0 { led[led_n] = foreign; led_n += 1; }
    let si = match vmo::vmo_create(1) { Ok(v) => v, Err(_) => { crate::log_warn!("init-user: si vmo 失败"); bail!(1262, led, led_n, owner); } };
    let mut hdr = [0u8; SI_OFF_HANDLES];
    hdr[0..4].copy_from_slice(&SI_MAGIC.to_le_bytes());
    hdr[4..6].copy_from_slice(&(ABI_MAJOR as u16).to_le_bytes());
    hdr[6..8].copy_from_slice(&(ABI_MINOR as u16).to_le_bytes());
    // ADR-098 补记三：描述表 2 条（Job/控制台）+ si 自己 + 探针反例（只 sid 0）。
    let n_desc: u32 = 2 + 1 + if foreign != 0 { 1 } else { 0 };
    hdr[8..12].copy_from_slice(&n_desc.to_le_bytes());
    if cfg!(feature = "console-probe") {
        hdr[12..16].copy_from_slice(&512u32.to_le_bytes());
        hdr[16..20].copy_from_slice(&8u32.to_le_bytes());
    }
    // A3 验收档（ADR-131）：给 shell 一条**启动命令**（`sh -c` 语义）。偏移取 280：
    // 描述表最多 4 条（24 + 4×16 = 88），280 在页内且不与表重叠（ADR-130 决策 2 的校验）。
    #[cfg(feature = "a3-shell")]
    {
        const A3_CMD: &[u8] = b"run /HELLO.ELF; ls; cat /NOTES; ps; free; top 2; kill 9999; lspci; uptime; sleep 1100; uptime; top 2; uptime; ping 10.0.2.2; ip link; ip addr; ip neigh; ip route; lsdev; devctl status; whoami; id; clear; ls | wc; ls | grep NOTES; stat /NOTES; file /NOTES; uname; arch; meminfo; nslookup localhost; write /LOG.TXT abc; dmesg ";
        const A3_CMD_DEEP: &[u8] = b"pwd; cd /PROJECT; pwd; ls DOCS; cat DOCS/NESTED.TXT; stat DOCS/NESTED.TXT; cd ..; ls; ps; free ";
        // ADR-348：`$?` 的行为探针；ADR-349：`$NAME` 的探针。**单独一条命令串**，
        // 不改 A3_CMD 一个字节 —— 判定表里 a3-shell 那一行是按 A3_CMD 的完整输出对账的。
        //
        // **必须写成单行**：脚本模式按 `;` 分段、不按换行分段；串里带 `\n` 会让
        // `Parsed::cmd` 在换行处截断，`export` 变成上一条命令的参数
        // （实测读数：`unknown command: \nexport`，五格环境变量判据全废）。
        //
        // $? 五格（ADR-348）：①成功=0 ②失败≠0 ③分段不残留 ④未知命令=1 ⑤拼接位也替换
        // $NAME 六格（ADR-349）：⑥export 后能读回 ⑦未定义展开成空串（不是字面）
        //   ⑧空值 ⑨超长名被拒(退出码≠0) ⑩超长值被拒 ⑪$? 与 $NAME 共存不打架
        const A3_CMD_EXITCODE: &[u8] = b"ls; echo s1=$?; cat /NOPE; echo s2=$?; uname; echo s3=$?; nosuchcmd; echo s4=$?; echo a$?b; export FOO=bar; echo e1=[$FOO]; echo e2=[$NOPE]; export EMPTY=; echo e3=[$EMPTY]; export THIS_NAME_IS_FAR_TOO_LONG_FOR_THE_TABLE=1; echo e4=$?; export K=0123456789012345678901234567890123456789012345678901234567890123456789; echo e5=$?; export A=1; cat /NOPE; echo e6=$?; echo e7=[$A]; unset A; echo u1=[$A]; unset NOPE; echo u2=$?; export 1BAD=x; echo u3=$?; export NOEQ; echo u4=$?; export M=B=C; echo u5=[$M]";
        #[cfg(feature = "s5-stress")]
        const A3_CMD_S5: &[u8] = b"run /STRESS.ELF\0";
        #[cfg(not(feature = "s5-stress"))]
        const A3_CMD_S5: &[u8] = b"run /INIT.ELF; run /PIPE.ELF; /CHELLO.ELF; /CPIPEW.ELF; /NOOP.ELF; /NOOP.ELF | /NOOP.ELF | /NOOP.ELF; /CPIPEW.ELF | /CPIPER.ELF | /CPIPER.ELF; /BBOX.ELF echo busybox-ok; /BBOX.ELF cat /PIPE.TXT | /BBOX.ELF grep alpha | /BBOX.ELF wc -c; /LOGIN.ELF\0";
        let s5_volume = crate::filesystem::fs_open::port() == 1;
        #[cfg_attr(not(feature = "s2-path"), allow(dead_code))]
        const A3_CMD_PATH: &[u8] = b"run ECHO.ELF alpha \"two words\"";
        #[cfg_attr(not(feature = "s2-initrd"), allow(dead_code))]
        // **不许写成 file /init**：initrd 只喂“init 这个 ELF 从哪来”，它**没有**接进
        // shell 的文件命名空间（ROLE_NS_ROOT 那一刀还没做，见 ADR-337）。写 file /init
        // 会让 shell 去 FAT 根上找，打出 file: empty —— 那读数看起来像“initrd 没挂上”，
        // 实际是“shell 本来就看不见 initrd”。这里只证 shell 活着、身份来自内核。
        const A3_CMD_INITRD: &[u8] = b"uname; arch";
        #[cfg_attr(not(feature = "exitcode-probe"), allow(dead_code))]
        let _ = A3_CMD_EXITCODE;
        let cmd: &[u8] = if cfg!(feature = "exitcode-probe") { A3_CMD_EXITCODE }
        else if cfg!(feature = "s2-initrd") { A3_CMD_INITRD }
        else if cfg!(feature = "s2-path") { A3_CMD_PATH }
        else if s5_volume { A3_CMD_S5 }
        else if cfg!(feature = "a3-ls-deep") { A3_CMD_DEEP } else { A3_CMD };
        hdr[12..16].copy_from_slice(&280u32.to_le_bytes());
        hdr[16..20].copy_from_slice(&(cmd.len() as u32).to_le_bytes());
        if vmo::vmo_write(si, 280, cmd) != Ok(cmd.len()) {
            crate::log_warn!("init-user: a3-shell 的 argv 写失败");
            bail!(1275, led, led_n, owner);
        }
    }
    // **ADR-371**：`shell-interactive` 档**不写 argv** ⇒ `rt::args_at` 回 `None`
    // ⇒ shell 走交互模式（读串口）。这是 S-C 产品档唯一能验证箭头键回填的档位：
    // `a3-shell` 走 argv（脚本）模式，**根本不读串口**（实测注入的 echo 到不了它）。
    //
    // 做法是把 `hdr[12..16]`（argv 偏移）与 `hdr[16..20]`（argv 长度）都显式写 0 ——
    // `hdr` 初值就是 0，这里只是**把它写成一条显式的决定**，不让「恰好是 0」冒充「有意为 0」。
    #[cfg(feature = "shell-interactive")]
    {
        hdr[12..16].copy_from_slice(&0u32.to_le_bytes());
        hdr[16..20].copy_from_slice(&0u32.to_le_bytes());
        crate::log_info!("init-user: shell-interactive 档 ⇒ 不写 argv，走交互模式");
    }
    if let Some(p) = aurora_pid1_path {
        if p.len() + 1 > 100 {
            bail!(88903, led, led_n, owner);
        }
        hdr[12..16].copy_from_slice(&280u32.to_le_bytes());
        hdr[16..20].copy_from_slice(&((p.len() + 1) as u32).to_le_bytes());
        if vmo::vmo_write(si, 280, p.as_bytes()) != Ok(p.len()) {
            bail!(88904, led, led_n, owner);
        }
        if vmo::vmo_write(si, 280 + p.len(), &[0u8]) != Ok(1) {
            bail!(88905, led, led_n, owner);
        }
    }
    if vmo::vmo_write(si, 0, &hdr) != Ok(hdr.len()) { crate::log_warn!("init-user: si 头写失败"); bail!(1274, led, led_n, owner); }
    let mut d = [0u8; SI_DESC_BYTES];
    d[SI_DESC_ROLE..SI_DESC_ROLE + 4].copy_from_slice(&ROLE_JOB.to_le_bytes());
    d[SI_DESC_HANDLE..SI_DESC_HANDLE + 8].copy_from_slice(&hj.0.to_le_bytes());
    if vmo::vmo_write(si, SI_OFF_HANDLES, &d) != Ok(SI_DESC_BYTES) { crate::log_warn!("init-user: si 描述写失败"); bail!(1278, led, led_n, owner); }
    d[SI_DESC_ROLE..SI_DESC_ROLE + 4].copy_from_slice(&ROLE_LOG.to_le_bytes());
    d[SI_DESC_HANDLE..SI_DESC_HANDLE + 8].copy_from_slice(&console.0.to_le_bytes());
    if vmo::vmo_write(si, SI_OFF_HANDLES + SI_DESC_BYTES, &d) != Ok(SI_DESC_BYTES) {
        crate::log_warn!("init-user: 控制台描述写失败"); bail!(1282, led, led_n, owner);
    }
    if cfg!(feature = "console-probe") && vmo::vmo_write(si, 512, &foreign.to_le_bytes()) != Ok(8) {
        crate::log_warn!("init-user: 控制台探针参数写失败"); bail!(1285, led, led_n, owner);
    }
    // ADR-098 补记三（裁决：si 页归子任务）：补 `RIGHT_TRANSFER`，才能写进描述表转走。
    let hi = match handle::grant_vmo(owner, si, RIGHT_READ | RIGHT_WRITE | RIGHT_MAP | RIGHT_TRANSFER) {
        Ok(h) => h, Err(_) => { crate::log_warn!("init-user: grant_vmo(si) 失败"); bail!(1289, led, led_n, owner); }
    };
    led[led_n] = hi.0; led_n += 1;
    // ADR-098 补记三：把 si 页与探针反例句柄写进描述表 ⇒ 16 号把它们**转移**给子任务，
    // 于是 `revoke_task(child)` 会连带 `vmo_unref`，创建者身上不再每轮留两格。
    {
        let mut d = [0u8; SI_DESC_BYTES];
        d[SI_DESC_ROLE..SI_DESC_ROLE + 4].copy_from_slice(&ROLE_SI.to_le_bytes());
        d[SI_DESC_HANDLE..SI_DESC_HANDLE + 8].copy_from_slice(&hi.0.to_le_bytes());
        if vmo::vmo_write(si, SI_OFF_HANDLES + 2 * SI_DESC_BYTES, &d) != Ok(SI_DESC_BYTES) {
            crate::log_warn!("init-user: si 描述写失败（ROLE_SI）"); bail!(1298, led, led_n, owner);
        }
        if foreign != 0 {
            d[SI_DESC_ROLE..SI_DESC_ROLE + 4].copy_from_slice(&ROLE_CONSOLE_ECHO.to_le_bytes());
            d[SI_DESC_HANDLE..SI_DESC_HANDLE + 8].copy_from_slice(&foreign.to_le_bytes());
            if vmo::vmo_write(si, SI_OFF_HANDLES + 3 * SI_DESC_BYTES, &d) != Ok(SI_DESC_BYTES) {
                crate::log_warn!("init-user: si 描述写失败（ROLE_CONSOLE_ECHO）"); bail!(1304, led, led_n, owner);
            }
        }
    }
    vmo::vmo_unref(si);
    // si 页也要经 14 号铺进子 AS（rdx = Proc 句柄别名）。
    // S6p：**每个会话要一个自己的 si VA**——`reserve_va_at` 的登记表不是按 AS 分的
    // （单地址空间，ADR-070），第一个会话占住 0x2_5000_0000 之后，第二个会话拿同一个
    // 地址会被当场拒成 -6（实测：`si_va=0xfffffffffffffffa`，而三个生效位一个没读错）。
    let si_want = 0x2_5000_0000 + (sid as u64) * mm::PAGE as u64;
    // ADR-098：si 那一页也是从全局表里占的（固定地址分支），同样要记上。
    crate::user::begin_session_load(sid);
    f.rax = SYS_ASPACE_MAP; f.rdi = hi.0; f.rsi = 0; f.rdx = hp.0; f.r10 = si_want;
    syscall_dispatch(&mut f);
    crate::user::end_session_load();
    let si_va = f.rax;
    // 生效位是**那棵树**里的真值（不是"我请求了什么"）：代码要 user+X+!W、栈要 user+W、
    // si 页要 user+!W。S4b-1 只在用例里核过这三格，产品路径这里补上。
    // **必须在放行之前读**：子进程一旦被杀、AS 被收，这三格就只会读回"没映射"。
    let bits = |va: u64| match mm::aspace_effective_flags(aslot, va) {
        Some(f) => (f.user as u8) | ((f.writable as u8) << 1) | ((f.executable as u8) << 2),
        None => 0xffu8,
    };
    crate::log_info!(
        "init-user(S5c): 生效位 代码={:#x} 栈={:#x} si={:#x}（bit0=user bit1=W bit2=X，0xff=没映射）",
        bits(loaded.entry), bits(loaded.stack_top & !0xfff), bits(si_va)
    );
    // S6p：第二个会话起步时的三道资源墙里，**这道读数管两道**：`si_va` 是不是真地址
    // （-6 = 地址被拒）与创建者袋还剩几格（`MAX_OWNED = 8`）。句柄表那一道见 15 号前的槽读数。
    crate::log_info!(
        "session-va: 会话={} 记={} 条（ADR-098：关会话时按这张表逐条 release_va）",
        sid,
        crate::user::session_va_count(sid)
    );
    crate::log_info!(
        "init-user(S4b-2): 会话={} si_va={:#x} 创建者袋={}",
        sid, si_va, sched::owned_of(owner.0)
    );
    // 15：建一条**停住**的线程。
    // S6p：第二个会话在 15 号上失败过一次（ret=-6），而 -6 在 15 号里对应四种不同原因
    // （`proc_attach_thread` / `spawn_user` 没空槽 / `set_aspace` / `block_task`）。
    // 槽占用是唯一能从外面读出来的那一格：先报它，再让失败行自己说话。
    let mut occ = 0u32;
    for i in 0..sched::MAX_TASKS {
        if !matches!(sched::state_of(i), sched::TaskState::Free) {
            occ |= 1 << i;
        }
    }
    crate::log_info!("init-user(S4b-2): 会话={} BSP 槽占用={:#011b}", sid, occ);
    f.rax = SYS_THREAD_CREATE; f.rdi = hp.0; f.rsi = loaded.entry; f.rdx = loaded.stack_top; f.r10 = 0;
    syscall_dispatch(&mut f);
    let ht = Handle(f.rax);
    let (gidx, _tid) = match handle::resolve(ht, owner, 0) {
        Ok((handle::ObjRef::Thread { gidx, id }, _)) => (gidx, id),
        _ => { crate::log_warn!("init-user: Thread 句柄解不开 ret={:#x}", f.rax); bail!(1358, led, led_n, owner); }
    };
    led[led_n] = ht.0; led_n += 1;
    let stopped = matches!(sched::state_of(gidx), sched::TaskState::Blocked(_));
    // 16：回填 StartupInfo 并放行。
    // ADR-098 诊断：16 号前后的句柄表占格数。`-6` 在这条路上有多个来源
    // （resolve / transfer / grant_* / vmo_read），而**唯一能从外面读出来的**就是占格数；
    // 两数相等且已满 ⇒ "表满"；两数相等且不满 ⇒ 去查 transfer 的权限与世代。
    let hb_before = crate::handle::used();
    f.rax = SYS_PROCESS_START; f.rdi = hp.0; f.rsi = ht.0; f.rdx = hi.0; f.r10 = si_va;
    syscall_dispatch(&mut f);
    let started = f.rax;
    let hb_after = crate::handle::used();
    crate::log_info!(
        "init-user(S4b-3): 会话={} 16号句柄占格={}→{}（上限 {}）start_ret={}",
        sid, hb_before, hb_after, crate::handle::MAX_HANDLES, started
    );
    // S9d：16 号把 hj/console/hi/foreign 转移给子、asmap 搬进子之后，创建者袋里
    // 只剩 hp(Proc)/ht(Thread) 两格纯引用。它们后面不再被用（关闭链走 pid/gidx），
    // 不还就每次 spawn 漏 2 格、约 8 次撞满 16 格墙 ⇒ `+` 失效。成功后当场还。
    if started == 0 {
        let _ = handle::close(hp, owner);
        let _ = handle::close(ht, owner);
        crate::log_info!(
            "新建: 会话 {} 起好 创建者还 hp/ht 句柄表={}/{}",
            sid, handle::used(), handle::MAX_HANDLES
        );
    }
    // ADR-150：会话起来之后**建一个 root 凭据并授给这个线程**。
    // 凭据是对象（表里一项），任务只存 id；`whoami`/`id` 按 id 查表，
    // 查不到就打 `no cred`——不编一个默认身份。
    #[cfg(feature = "handles")]
    if started == 0 {
        // ADR-151：`a3-cred-guest` 档建**低权限**凭据（只有 READ），
        // 用它证明"不同凭据访问同一资源产生授权差异"——验收句的正面证据。
        // **只降权一次**：ktest 起的 shell 与交互式 shell 共用 sid=0（实测 10 个用例
        // 因命令被拒而红），所以按 sid 区分不够。用"本档是否已经建过 guest 凭据"
        // 这个一次性标记：第一个走这条路的会话是产品路径的 shell。
        static GUEST_DONE: core::sync::atomic::AtomicBool =
            core::sync::atomic::AtomicBool::new(false);
        let guest = cfg!(feature = "a3-cred-guest")
            && !GUEST_DONE.swap(true, core::sync::atomic::Ordering::Relaxed);
        let (uid, gid, caps, nm): (u32, u32, u32, &[u8]) = if guest {
            (1000, 1000, crate::cred::CAP_READ, b"guest")
        } else {
            (0, 0, crate::cred::CAP_ALL, b"root")
        };
        match crate::cred::cred_create(uid, gid, caps, nm) {
            Some(cid) => {
                let _ = sched::set_cred(gidx, Some(cid));
                crate::log_info!("init-user: 授凭据 会话={} slot={} gen={}", sid, cid.slot, cid.gen);
            }
            None => crate::log_warn!("init-user: 凭据表满 ⇒ 会话 {} 无凭据", sid),
        }
    }
    // 诊断（S5c）：子进程在入口就 #PF（rip=entry cr2=0 err=4），而三格生效位都对。
    // 只打**原值**：叶子表项（地址位+标志位）与首帧地址，不 deref 任何东西。
    // 上一版顺着叶子走 HHDM 读代码头，实测把内核打挂（cr2=HHDM+0x85000000，而 RAM 只有 512 MiB）
    // ⇒ 先问"表项里到底写了什么"，再决定要不要读它背后的帧。
    let leaf = |va: u64| mm::aspace_leaf_slot(aslot, mm::VirtAddr(va));
    crate::log_info!(
        "init-user(S5c): 叶子 代码={:#x?} 栈={:#x?} si={:#x?} 帧址={:#x?}",
        leaf(loaded.entry), leaf(loaded.stack_top & !0xfff), leaf(si_va), sched::task_frame(gidx)
    );
    apic::timer_start().ok();
    // S9h：活终端档 spawn 只做"放行后短等"，不长等。shell 是常驻 init（不会收工），
    // console-probe 的 1000 窗口（≈16s）会把 park 循环堵死 ⇒ 关/加点击都排队等它，
    // 用户实测"点了很久才反应"。活终端档 4 窗口（≈64ms）足够放行+上屏，随后立即回到
    // park 主循环处理点击。非活终端档保持原口径（probe 1000 / 默认 32）。
    //
    // 这里**不能**走 `LiveTerm::open()` 那类边等边画：每次 spawn 都新开一个 LiveTerm
    // 会执行 `term.clear()` + `present()`，把当前整屏刷成底色——关掉最后一枚会话后
    // 自动新建 shell 时就会看到几帧全黑。等待期间保持旧帧，随后由 park 一次整窗重画。
    let windows = if cfg!(feature = "fbcon-live") {
        4
    } else if cfg!(feature = "console-probe") {
        1000
    } else {
        32
    };
    let done = apic::with_interrupts(|| sched::wait_for_task(gidx, crate::clock::window_cycles(windows)));
    let runs = sched::runs_of(gidx);
    // S5c：`等待收工=false` 在这一档是**预期**——shell 是常驻 init，只有收到 `exit` 才收工。
    // "它真的在跑"这一格由串口上的横幅与提示符作证（宿主机侧读），不靠这个布尔。
    crate::log_info!(
        "init-user(S4b-2): 会话={} 任务={} 状态={:?} 程序=shell 无CREATE拒={} Proc句柄={} 子AS={} 任务AS={} entry={:#x} 栈顶={:#x} 段={} 页={} 归创建者={} 子袋={} 线程停住={} start_ret={} 跑过次数={} 等待收工={} si_va={:#x}",
        sid,
        gidx,
        sched::state_of(gidx),
        denied, hp.0, aslot, sched::aspace_of(gidx), loaded.entry, loaded.stack_top,
        loaded.segs, loaded.pages, owned_n, sched::owned_of(gidx), stopped, started, runs, done, si_va
    );
    // ADR-098 诊断：启动等待期间就收工的（`等待收工=true`）到底是 `exit(n)` 还是故障，
    // 由这一格分：进程记录此刻还在（没人 reap），退出码是 `SYS_EXIT` 带下来的那个数。
    if done {
        // 用本函数的 `pid`（11 号解出来的那个）：`task_proc_id` 在**自愿退出**路径上已被清空，
        // 拿不到号就读不出码——第一版就是这么量成 `进程=None 退出码=None` 的。
        crate::log_info!(
            "init-user(S4b-4): 会话={} 启动期即收工 任务={} 进程={} 退出码={}",
            sid, gidx, pid, crate::proc::proc_exit_code(pid)
        );
    }

    // S6p：**创建者手里这两格在放行之后就是死重**——Proc/Thread 句柄只服务 15/16 号，
    // 之后内核按任务号（`gidx`）等它收工；而 16 号每开一个会话要向子进程补授三格 SELF_*，
    // 全局句柄表只有 16 格（ADR-007）⇒ 不还这两格，第二个会话的 16 号当场 `-6`（实测）。
    // `close` 对 Proc/Thread 只清表项（不像 Vmo 会 `vmo_unref`），所以不牵动对象寿命。
    // **si 的 VMO 句柄 `hi` 不关**：`vmo_unref` 在最后一个引用上会把帧还回去，
    // 而 si 页正映在子进程 AS 里——关它会把子进程的角色表页变成别人的帧（未证，故不动）。
    if started == 0 && aurora_pid1_path.is_some() {
        let code = apic::with_interrupts(|| sched::wait_for_proc(pid as u16, crate::clock::window_cycles(30_000)));
        let _ = proc::proc_reap(pid);
        let ok = matches!(code, Some(0));
        P2_PID1_OK.store(ok, Ordering::Relaxed);
        crate::log_info!("p2-pid1: 来源=AuroraFS盘根 pid={} 退出码={:?} ok={}", pid, code, ok);
    }
    let _ = handle::close(hp, owner);
    let _ = handle::close(ht, owner);
    // S9e：没放行（start_ret!=0）的停住任务不能当活会话存起来，否则僵尸槽 + 反复无效新建。
    if started != 0 {
        for k in 0..led_n { let _ = handle::close(Handle(led[k]), owner); }
        let _ = sched::terminate_task(gidx);
        let _ = proc::proc_reap(pid);
        let _ = proc::job_destroy(job);
        crate::log_warn!("新建: 会话 {} 未放行 start_ret={} 已清理 句柄表={}", sid, started, crate::handle::used());
        return None;
    }

    // S5d：交回 init 的任务号，让 main 在**判定打完之后**等它收工（BACKLOG §237）。
    Some(gidx)
}

/// 每个会话槽的 shell 任务号（0 = 该槽没起）。`×`/窗口关闭要能终止对应任务，
/// 而 `park_until_init_exits` 收到的 `Option<usize>` 在 `LiveTerm` 里看不到。
/// **不挂 cfg**：关闭分支在没有多会话的档里也要编得过。
static SESSION_TASK: [core::sync::atomic::AtomicUsize; crate::serial::SESSIONS] =
    [const { core::sync::atomic::AtomicUsize::new(0) }; crate::serial::SESSIONS];

fn session_task(i: usize) -> usize {
    if i < crate::serial::SESSIONS {
        SESSION_TASK[i].load(Ordering::Relaxed)
    } else {
        0
    }
}

/// **新建会话请求**（进程级）：`0xFF` = 无；否则是目标会话格。
/// UI（`+`、下拉里的"新建 shell"）只发请求，真正的 `stage_init_user` 只在 park 里做——
/// 这样"谁创建进程"只有一处（ADR-099 的同一形状：把决定提升成进程级事实）。
#[cfg(feature = "fbcon-live")]

static SPAWN_REQ: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0xFF);

/// S20 设置页：**整屏模态**，状态放进程级（与 `SPAWN_REQ` 同一形状）——
/// 页面开关/草稿不随视图对象走，避免视图重建后丢掉状态。
#[cfg(feature = "fbcon-live")]
static SET_OPEN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[cfg(feature = "fbcon-live")]
static SET_PANE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
#[cfg(feature = "fbcon-live")]
static SET_PENDING: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(2);
#[cfg(feature = "fbcon-live")]
static SET_DROP: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// 下拉里指针停在哪一项（数值 1..=SESSIONS；0xFF = 没有）。
#[cfg(feature = "fbcon-live")]
static SET_HOVER: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0xFF);
#[cfg(feature = "fbcon-live")]
static SET_DIRTY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// 关页标记：下一拍整窗重画之前要**整屏刷底色**。ADR-779 起实时终端正文铺满整屏
/// （39 行），设置页覆盖的底部区域不先整屏清会留在离屏缓冲里露出来（用户实测）。
#[cfg(feature = "fbcon-live")]
static SET_CLOSED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "fbcon-live")]
fn set_open() -> bool {
    SET_OPEN.load(Ordering::Acquire)
}

/// 发一次"新建"请求：挑一个空闲会话格（只在上限内挑）。都占着 ⇒ 如实报墙，返回 false。
#[cfg(feature = "fbcon-live")]

fn request_spawn() -> bool {
    // S9f：连点防抖。已有一个待处理请求时不再排队——否则快速连点会把同一个会话格
    // 重复 spawn（后一次覆盖前一次的任务号，漏掉前一个任务的句柄），实测句柄表因此爬满。
    if SPAWN_REQ.load(Ordering::Acquire) != 0xFF {
        crate::log_info!("新建: 已有待处理请求，忽略连点");
        return false;
    }
    let limit = crate::serial::session_limit();
    let slot = (0..limit).find(|i| !session_open(*i));
    match slot {
        Some(i) => {
            SPAWN_REQ.store(i as u8, Ordering::Release);
            // `fbcon-live` 不带 `handles` 时这张表根本不存在（欠账③：`fbcon-live,ps2-kbd` 组合
            // 在 HEAD 就编不过）。带表那一半的**日志逐字不变**，不能因为补 cfg 就动既有判据吃的字符串。
            #[cfg(feature = "handles")]
            crate::log_info!("新建: 请求会话格 {}（上限 {}）句柄表={}/{}", i, limit, crate::handle::used(), crate::handle::MAX_HANDLES);
            #[cfg(not(feature = "handles"))]
            crate::log_info!("新建: 请求会话格 {}（上限 {}）本构建没有句柄表", i, limit);
            true
        }
        None => {
            crate::log_warn!("新建: 会话格 {} 个都占着 ⇒ 撞容量墙，不假装成功", limit);
            false
        }
    }
}

/// #58：`∨` 下拉的行。**会话在上、动作在下**（用户裁决 2026-11-14）。
/// 置灰行表示"今天没有动作"——点了要在串口如实报，不假装成功。
#[cfg(feature = "framebuffer")]

/// **会话是否还活着**：以任务表为唯一事实来源（ADR-098 的延伸）。
/// 为什么不再信 `LiveTerm::closed`：视图状态可能与任务表脱节（曾出现画面画着两个
/// 标签、命中表却只有一个，所有图标都点不动）。这里每拍都以同一份任务事实为准。
fn session_open(i: usize) -> bool {
    let g = session_task(i);
    if g == 0 {
        return false;
    }
    !matches!(
        crate::sched::state_of(g),
        crate::sched::TaskState::Free | crate::sched::TaskState::Done
    )
}

/// 活动会话已关闭时落到编号最小的存活会话；一个都没有就保持 0（等 `+`/重开）。
#[cfg(feature = "fbcon-live")]
fn ensure_active_open() {
    let a = crate::user::active_session() as usize;
    if !session_open(a) {
        if let Some(n) = (0..crate::serial::SESSIONS).find(|k| session_open(*k)) {
            crate::user::set_active_session(n as u8);
        }
    }
}

/// ADR-098：**关闭请求是进程级事实，不是视图状态**。
/// 为什么不能继续用 `LiveTerm::closed`：点击若写进另一份视图状态，park 永远读到
/// false ⇒ 任务被杀、"用户按的"标记丢了 ⇒ park 判成自愿收工（BACKLOG §283）。
/// 三个写者是两条关闭路径；读+清只有 `park_until_init_exits` 一处（`swap(false)`）。
static CLOSE_REQ: [core::sync::atomic::AtomicBool; crate::serial::SESSIONS] =
    [const { core::sync::atomic::AtomicBool::new(false) }; crate::serial::SESSIONS];

/// S6g：`fbcon-live` 档的**活终端**——映射只做一次，之后每轮调一次 [`LiveTerm::repaint`]。
///
/// 它不落冻结闸门（`freeze_band` 在这条路上根本不会被调用）：冻结契约是为"取一张确定的
/// 静止画面"服务的，而终端要一直刷新。两个变体因此各自有各自的确定性。
#[cfg(feature = "fbcon-live")]
#[derive(Clone, Copy)]
struct PaneState {
    /// 该窗格标签条里的会话槽位掩码（bit = 会话槽）。
    tabs: u8,
    /// 该窗格当前显示的会话槽位（必须是 tabs 中已置位且活着的槽）。
    active: u8,
}

#[cfg(feature = "fbcon-live")]
impl PaneState {
    const fn empty() -> Self {
        Self { tabs: 0, active: 0 }
    }
}

#[cfg(feature = "fbcon-live")]
struct LiveTerm {
    frame: crate::frame::Frame,
    term: crate::fbcon::Term,
    /// S6q：**上一次整窗重画的判据**。整屏一次是上百万次 UC 设备写（实测一轮里能占到
    /// 上百毫秒），而指针与光标每秒要动好几次；只要这一格没变就**不重画正文**。
    /// (会话号, 该会话环里累计字节, 该会话环里的换行数, 标签数, 活动标签)
    /// —— 换行数是"整窗 vs 只画输入行"的分水岭；最后一格是版面（S6t：标签条 ⇄ 浮窗）。
    sig: (u8, usize, u64, u64, u64, bool, u64, bool),
    /// 光标（下划线）**现在**画在哪一格；`None` = 现在是灭的一相。
    caret: Option<(u64, u64)>,
    /// 下一相光标该在哪一格（整窗重画时由 `redraw_window` 交回来）。
    caret_at: Option<(u64, u64)>,
    /// 平铺分屏聚焦窗格正文视口的像素视口 `(ox, oy, cols, rows)`（ADR-772）。
    /// 非平铺版面为 `None`，光标仍按根 `term` 绘制。
    tile_vp: Option<(u64, u64, u64, u64)>,
    /// 指针当前位置（已画在屏上）与它盖住的 7×11 背景。
    /// **为什么不靠整窗重画擦指针**：那就是"指针跟着整屏一起闪"的来源；
    /// 保存/恢复 77 个像素是 154 次设备写，比一次重画便宜四个数量级。
    ptr: Option<(i32, i32)>,
    ptr_bg: [[u32; 10]; 16],
    /// 四本账：整窗重画 / 指针重画 / 光标翻转 / 只重画输入行各做了多少次
    /// （进日志，宿主机可复算"没内容变化时一个字都不写"）。
    paints: (u32, u32, u32, u32),
    /// 窗口三态（S6q 补记二）：点 `-`/`□` 改它，正文与标签栏的画法由 `fbcon::Chrome` 决定。
    chrome: crate::fbcon::Chrome,
    /// 上一次画的时候是哪个态（换态必须整窗重画）。
    last_chrome: crate::fbcon::Chrome,
    /// 每个窗口自己的"最小化"（列表条目上的 `-`，S6q 补记三）：窗口列表里一项一个。
    mins: [bool; crate::serial::SESSIONS],
    /// 已经关掉的窗口（`×`）。今天的实现只允许从最高的那个往下关。
    closed: [bool; crate::serial::SESSIONS],
    /// S6r：浮窗矩形 / z 序（末尾 = 最上面）/ 最大化前的矩形。
    #[cfg(feature = "wm")]
    wins: [crate::fbcon::WinRect; crate::serial::SESSIONS],
    #[cfg(feature = "wm")]
    saved: [crate::fbcon::WinRect; crate::serial::SESSIONS],
    #[cfg(feature = "wm")]
    z: [usize; crate::serial::SESSIONS],
    /// 每扇窗自己的内容签名 `(累计字节, 换行数)`：**只重画变了的那些矩形**。
    #[cfg(feature = "wm")]
    sigw: [(usize, usize); crate::serial::SESSIONS],
    /// 聚焦窗口 + z 序的签名（变了就要重排遮挡）。
    #[cfg(feature = "wm")]
    zsig: (u8, [usize; crate::serial::SESSIONS]),
    /// S6t：**版面开关**。false = 标签条 + 单正文（默认，与用户给的截图同构），
    /// true = 浮窗。默认不再是浮窗——`wm` 档一开就把标签条整条关掉，是用户截图里
    /// "参考图最显眼的那一条没了"的直接原因。
    #[cfg(feature = "wm")]
    float: bool,
    /// ADR-775：每个叶子窗格持有的 tab 掩码与活动会话（按窗格号索引，最多 SESSIONS 个）。
    panes: [PaneState; crate::serial::SESSIONS],
    /// ADR-775：可嵌套分屏布局树。`split_on=false`（默认）时为空，走单窗全局标签条。
    split_tree: crate::fbcon::LayoutTree,
    /// ADR-775：是否处于右键发起的分屏版面；默认 false（不分屏）。
    split_on: bool,
    /// ADR-775：当前聚焦的窗格号（光标、键盘与 `+` 新建 tab 的去向）。
    focus_pane: u8,
    /// ADR-775：单 tab 窗格分屏时等新 shell 起来再切出新窗格（目标窗格, 方向）。
    pending_split: Option<(u8, crate::fbcon::SplitAxis)>,
    /// ADR-775：tab 右键菜单（左右分屏 / 上下分屏 / 取消分屏）。
    ctx_open: bool,
    ctx_tab: u8,
    ctx_ax: u64,
    ctx_ay: u64,
    ctx_hover: Option<u8>,
    /// ADR-777：右键空白/输出区弹出的会话菜单（列表/新建 shell/设置）。
    pop_open: bool,
    pop_ax: u64,
    pop_ay: u64,
    pop_hover: Option<u8>,
    /// ADR-786：右键会话菜单是否从正文/内容区打开（是 ⇒ 末尾追加 复制/粘贴/剪切 三项）。
    pop_body: bool,
    /// ADR-786：单窗正文选区在当前视口的投影（视图格坐标，仅用于画高亮）。
    sel: Option<crate::fbcon::Sel>,
    /// ADR-787b：内容锚定选区（文档行坐标：0=镜像环最老行，尾行=最后一行）。
    /// 滚动翻页只改视口起点，高亮按 `project_sel` 随内容平移，复制按文档行取原选区内容。
    sel_doc: Option<crate::fbcon::Sel>,
    /// ADR-786/787b：左键按住拖动选区的锚点（文档行, 列）。
    sel_anchor: Option<(u64, u64)>,
    /// ADR-786：选区有效期内最近一次真实内容签名 `(sid, mirror_total, tabs)`。
    /// 与 `self.sig` 分开记账：`invalidate()` 会把 `sig` 清成 MAX（右键弹框也会走它），
    /// 若拿 `sig` 判"内容变了"，一开菜单选区就被误清（实测菜单「复制」拿 0 字节）。
    seen_content: (u8, usize, u64),
    /// ADR-786：连击判定 `(上一击节拍, 行, 列, 次数 1..=3)`（约 32 拍≈0.5 s 内同一格连击累加）。
    #[cfg(feature = "ps2-mouse")]
    click_n: (usize, u64, u64, u8),
    /// ADR-786：粘贴泵——剪贴板字节逐步注入键盘环（环满则下一拍续喂，不丢字节）。
    #[cfg(feature = "ps2-kbd")]
    paste_pos: usize,
    #[cfg(feature = "ps2-kbd")]
    paste_on: bool,
    /// ADR-776：正在拖动的分屏分隔线句柄（左键按住期间有效；松开/取消/删窗格时清空）。
    split_drag: Option<crate::fbcon::SplitHandle>,
    /// ADR-778：单窗全局标签条的横向滚动偏移（第一个可见 tab 序号）；溢出时才有非零值。
    tab_off: u64,
    /// ADR-778：平铺各窗格标签条的横向滚动偏移（按窗格号索引）。
    pane_off: [u64; crate::serial::SESSIONS],
    /// ADR-778：正在拖动的标签滚动条 `(目标：u8::MAX=单窗全局 / 其余=窗格号, 抓取点到滑块左缘px)`。
    #[cfg(feature = "ps2-mouse")]
    tab_scroll_drag: Option<(u8, u64)>,
    /// ADR-779：单窗正文竖向回滚行数（0=贴最新一行；>0 时看历史，输入行/光标隐藏）。
    body_off: u64,
    /// ADR-779：正在拖动正文竖向滚动条时，抓取点到滑块顶缘的像素差。
    #[cfg(feature = "ps2-mouse")]
    body_drag: Option<u64>,
    /// 上一拍是否处于平铺分屏版面：从分屏退回单正文时要整屏刷底，清掉旧窗格。
    last_tiled: bool,
    /// #58：指针停在哪一个标签上（`None` = 不在标签条目上）。**画与命中共用这一格**。
    hover: Option<u8>,
    /// #58：`∨` 下拉开着吗、指针停在第几行。
    /// S16: 条上控制钮的悬停 id（ADR-780 起只恢复 `+`；`∨` 已删，空白恒为 CTRL_NONE）。
    ctrl_hover: u8,
    /// ADR-773：平铺下拉面板的像素锚点（打开菜单时点的那个 `∨` 左缘）。
    menu_anchor: u64,
    /// ADR-774：下拉面板的纵向锚点（打开菜单时那个窗格标签栏的顶像素 y）。
    menu_anchor_y: u64,
    /// S17b: slot whose tab x is under the pointer (None = not on any x)
    close_hover: Option<u8>,
    menu: bool,
    menu_hover: Option<u8>,
    /// 上一次的"会话开/关"快照（每槽一位）：变了要整条重画标签栏、面板开着时还要重画面板。
    open_mask: u8,
    /// #58：上一次看到的指针位置。**面板的选择在这两种输入间仲裁**：
    /// 指针挪了 ⇒ 指针赢（悬停）；指针没动 ⇒ 保留键盘选中的那一行。
    last_ptr: (i32, i32),
    /// #58：每个会话"上次被看过时"的累计字节数；与当前值不同且不是活动标签 ⇒ 未读圆点。
    seen: [usize; crate::serial::SESSIONS],
    /// 首次观察标记：开机那一屏算"已看过"，不给任何标签点未读。
    seen_init: bool,
    /// 桌面签名（哪些窗口开着 + 版面 + 移动序号）：变了要**重铺桌面**，否则关掉的窗、
    /// 切走的版面、被挪走的窗都会把旧像素留在屏幕上（它们已经不在任何矩形的负责范围里了）。
    #[cfg(feature = "wm")]
    desk: (u64, bool, u64),
    /// 拖动中：`(窗口, 抓取点与窗口原点的列差, 行差)`（格）。
    #[cfg(feature = "wm")]
    drag: Option<(usize, u64, u64)>,
    /// 被挪走的窗口的**旧矩形**：下一次重画先按它把桌面铺回去（残影就出在这一步）。
    #[cfg(feature = "wm")]
    old_rects: [Option<crate::fbcon::WinRect>; crate::serial::SESSIONS],
    /// 移动序号：只进桌面签名，用来把"只挪了位置"与"桌面结构变了"分开。
    #[cfg(feature = "wm")]
    mvseq: u64,
}

#[cfg(feature = "fbcon-live")]
impl LiveTerm {
    fn open() -> Option<Self> {
        let mut frame = match crate::frame::Frame::output() {
            Ok(f) => f,
            Err(e) => {
                crate::log_warn!("fbcon-live: 拿不到帧缓冲（{:?}）⇒ 画面不会有内容", e);
                return None;
            }
        };
        // S9k：活终端开双缓冲——整帧先画进离屏 buffer，tick 末尾一次 present 上屏，
        // 单缓冲"边画边扫描"的闪烁（加标签/重画整条）由此根治。几何超容量时自动退回直写。
        let db = frame.enable_double_buffer();
        crate::log_info!("fbcon-live: 双缓冲={}", db);
        let Some(term) = crate::fbcon::Term::new(&frame) else {
            crate::log_warn!("fbcon-live: 几何放不下终端栅格 ⇒ 画面不会有内容");
            return None;
        };
        // 这里不打印：开屏清屏只服务终端模式，画面输出留给 tick/repaint。
        // 终端模式开屏先清屏：启动阶段（S6a）画的测试图案会留在下面 2/3 屏上（用户截图里的红绿蓝）。
        term.clear(&frame);
        // **必须立刻 present**：双缓冲开着时 `clear` 只写离屏 back buffer，不碰显存。
        // 少了这一句，屏幕会一直显示 ktest `t_fb_pattern` 画的红绿蓝，直到第一次 `tick`
        // 走到 `present` —— 而 tick 要等 init 起来才有，中间那几秒用户看到的就是图案。**这是「清屏清对了、但没上屏」的接缝 bug，不是 clear 没清满。**
        frame.present();
        Some(Self {
            frame, term,
            sig: (u8::MAX, usize::MAX, u64::MAX, 0, 0, false, u64::MAX, false),
            caret: None,
            caret_at: None,
            tile_vp: None,
            ptr: None,
            ptr_bg: [[0; 10]; 16],
            hover: None,
            ctrl_hover: crate::fbcon::CTRL_NONE,
            menu_anchor: 0,
        menu_anchor_y: 0,
            close_hover: None,
            menu: false,
            menu_hover: None,
            last_ptr: (0, 0),
            open_mask: u8::MAX,
            seen: [0; crate::serial::SESSIONS],
            seen_init: false,
            paints: (0, 0, 0, 0),
            chrome: crate::fbcon::Chrome::Normal,
            last_chrome: crate::fbcon::Chrome::Normal,
            mins: [false; crate::serial::SESSIONS],
            closed: [false; crate::serial::SESSIONS],
            #[cfg(feature = "wm")]
            wins: [
                // S6t：旧几何 (1,1,56,14) 与 (20,8,56,14) 让下面那扇的标题栏和正文被盖掉
                // 四分之三，截图里看就是"一条空的灰条"。新几何**两扇标题都看得见**，
                // 但仍保留一段交叠——s6r 那条"遮挡由 z 序补"的判据要靠它才有证人。
                crate::fbcon::WinRect { x: 1, y: 1, cols: 70, rows: 11 },
                crate::fbcon::WinRect { x: 6, y: 7, cols: 70, rows: 11 },
                // S20：槽位从 2 个扩到 4 个；2/3 号没有会话（closed 恒 true，不参与绘制）。
                crate::fbcon::WinRect { x: 0, y: 0, cols: 0, rows: 0 },
                crate::fbcon::WinRect { x: 0, y: 0, cols: 0, rows: 0 },
            ],
            #[cfg(feature = "wm")]
            saved: [crate::fbcon::WinRect { x: 0, y: 0, cols: 0, rows: 0 }; crate::serial::SESSIONS],
            #[cfg(feature = "wm")]
            z: [0, 1, 2, 3],
            #[cfg(feature = "wm")]
            sigw: [(usize::MAX, usize::MAX); crate::serial::SESSIONS],
            #[cfg(feature = "wm")]
            zsig: (u8::MAX, [0; crate::serial::SESSIONS]),
            #[cfg(feature = "wm")]
            float: false,
            panes: [PaneState::empty(); crate::serial::SESSIONS],
            split_tree: crate::fbcon::LayoutTree::empty(),
            split_on: false,
            focus_pane: 0,
            pending_split: None,
            ctx_open: false,
            ctx_tab: 0,
            ctx_ax: 0,
            ctx_ay: 0,
            ctx_hover: None,
            pop_open: false,
            pop_ax: 0,
            pop_ay: 0,
            pop_hover: None,
            pop_body: false,
            sel: None,
            sel_doc: None,
            sel_anchor: None,
            seen_content: (u8::MAX, usize::MAX, 0),
            #[cfg(feature = "ps2-mouse")]
            click_n: (usize::MAX, 0, 0, 0),
            #[cfg(feature = "ps2-kbd")]
            paste_pos: 0,
            #[cfg(feature = "ps2-kbd")]
            paste_on: false,
            split_drag: None,
            tab_off: 0,
            pane_off: [0; crate::serial::SESSIONS],
            #[cfg(feature = "ps2-mouse")]
            tab_scroll_drag: None,
            body_off: 0,
            #[cfg(feature = "ps2-mouse")]
            body_drag: None,
            last_tiled: false,
            #[cfg(feature = "wm")]
            desk: (u64::MAX, false, 0),
            #[cfg(feature = "wm")]
            drag: None,
            #[cfg(feature = "wm")]
            old_rects: [None; crate::serial::SESSIONS],
            #[cfg(feature = "wm")]
            mvseq: 0,
        })
    }

    /// **内容重画**：只在正文真的变了的时候写像素。结尾一定走一次 `tick()`——
    /// 整窗重画会把指针与光标擦掉，不立刻补就会缺半拍。
    /// 执行一行（鼠标点击与 Enter 共用）。行号按 `menu_state()` 现算的动作表解释。
    fn menu_run(&mut self, row: u8) -> bool {
        let (_, act, n) = self.menu_state();
        if row as usize >= n {
            return false;
        }
        let mut redraw = false;
        match act[row as usize] {
            s if (s as usize) < crate::serial::SESSIONS => {
                self.focus_session(s as usize);
                crate::log_info!("菜单: 切到会话 {} ⇒ 关", s);
            }
            0x11 => {
                // **新建**：只发请求，真正的 spawn 在 park 里（单一所有者）。
                request_spawn();
            }
            0x12 => self.settings_open(),
            // ADR-786：正文右键菜单的剪贴三项。
            0x13 => {
                let got = self.sel_copy();
                crate::log_info!("会话菜单: 复制 {} 字节", got);
            }
            0x14 => {
                #[cfg(feature = "ps2-kbd")]
                self.paste_begin();
            }
            0x15 => {
                let got = self.sel_copy();
                self.drop_sel();
                crate::log_info!("会话菜单: 剪切 {} 字节（复制并取消选区）", got);
                redraw = true;
            }
            _ => {}
        }
        redraw
    }

    // ------------------------------------------------------------ S20：设置页
    fn set_view(&self) -> crate::fbcon::SetView {
        crate::fbcon::SetView {
            pane: SET_PANE.load(Ordering::Relaxed),
            limit: crate::serial::session_limit() as u8,
            pending: SET_PENDING.load(Ordering::Relaxed),
            drop: SET_DROP.load(Ordering::Relaxed),
            drop_hover: SET_HOVER.load(Ordering::Relaxed),
            open_n: (0..crate::serial::SESSIONS).filter(|i| session_open(*i)).count() as u8,
            cpu_n: crate::arch::x86_64::cpu::registered() as u8,
            abi_major: crate::user::ABI_MAJOR as u8,
            abi_minor: crate::user::ABI_MINOR as u8,
        }
    }

    fn settings_redraw(&mut self) {
        let v = self.set_view();
        // 整页覆盖全屏 ⇒ 指针旧底作废，下一次 `ptr_track` 重新存。
        self.ptr = None;
        self.term.settings_page(&self.frame, &v);
    }

    fn settings_open(&mut self) {
        SET_PENDING.store(crate::serial::session_limit() as u8, Ordering::Relaxed);
        SET_PANE.store(0, Ordering::Relaxed);
        SET_DROP.store(false, Ordering::Relaxed);
        SET_HOVER.store(0xFF, Ordering::Relaxed);
        SET_OPEN.store(true, Ordering::Release);
        SET_DIRTY.store(false, Ordering::Release);
        self.caret = None;
        self.settings_redraw();
        crate::log_info!("设置: 打开（当前上限 {}）", crate::serial::session_limit());
    }

    fn settings_close(&mut self, applied: bool) {
        if applied {
            crate::serial::set_session_limit(SET_PENDING.load(Ordering::Acquire) as usize);
        }
        SET_OPEN.store(false, Ordering::Release);
        SET_DROP.store(false, Ordering::Release);
        SET_HOVER.store(0xFF, Ordering::Release);
        SET_PENDING.store(crate::serial::session_limit() as u8, Ordering::Relaxed);
        SET_CLOSED.store(true, Ordering::Release);
        // 下一拍整窗重画（页面盖掉的正文/标签条全部回来）。
        self.sig = (u8::MAX, usize::MAX, u64::MAX, 0, 0, false, u64::MAX, false);
        self.open_mask = u8::MAX;
        self.caret = None;
        self.ptr = None;
        crate::log_info!("设置: 关闭（保存={}）会话上限={}", applied, crate::serial::session_limit());
    }

    fn settings_click(&mut self, cx: i32, cy: i32) {
        use crate::fbcon::SetHit;
        let (w, h, _) = self.frame.geom();
        let v = self.set_view();
        let hit = crate::fbcon::settings_hit(w, h, cx as u64, cy as u64, &v);
        crate::log_info!("设置: 点击 x={} y={} 命中={:?}", cx, cy, hit);
        match hit {
            SetHit::Close | SetHit::Discard => self.settings_close(false),
            SetHit::Side(p) => {
                SET_PANE.store(p, Ordering::Release);
                SET_DROP.store(false, Ordering::Release);
                SET_HOVER.store(0xFF, Ordering::Release);
                SET_DIRTY.store(true, Ordering::Release);
            }
            SetHit::Drop => {
                SET_DROP.store(!v.drop, Ordering::Release);
                SET_HOVER.store(0xFF, Ordering::Release);
                SET_DIRTY.store(true, Ordering::Release);
            }
            SetHit::Opt(n) => {
                SET_PENDING.store(n, Ordering::Release);
                SET_DROP.store(false, Ordering::Release);
                SET_HOVER.store(0xFF, Ordering::Release);
                SET_DIRTY.store(true, Ordering::Release);
                crate::log_info!("设置: 草稿会话上限={}（未保存）", n);
            }
            SetHit::Save => self.settings_close(true),
            // 点在下拉以外的任何地方：把下拉收起来（用户裁决：点别处要隐藏）。
            SetHit::None => {
                if v.drop {
                    SET_DROP.store(false, Ordering::Release);
                    SET_HOVER.store(0xFF, Ordering::Release);
                    SET_DIRTY.store(true, Ordering::Release);
                    crate::log_info!("设置: 点在下拉外面 ⇒ 收起");
                }
            }
        }
    }

    /// 设置页开着时的每拍：只做页面自己的事（重画/键指针），终端内容一个字不画。
    fn settings_tick(&mut self) {
        if SET_DIRTY.swap(false, Ordering::AcqRel) {
            self.settings_redraw();
        }
        #[cfg(feature = "ps2-kbd")]
        {
            crate::kbd::set_ui_capture(true);
            crate::kbd::set_shortcut_capture(false);
            if let Some(b) = crate::kbd::take_ui_key() {
                if b == 0x1B {
                    self.settings_close(false);
                    return;
                }
            }
        }
        #[cfg(feature = "ps2-mouse")]
        {
            self.ptr_track();
            if let Some((cx, cy)) = crate::mouse::take_click() {
                self.settings_click(cx, cy);
            }
            let _ = crate::mouse::take_right_click();
            if !set_open() {
                return;
            }
            // 下拉开着时算"指针停在哪一项"。变了**只重画列表那一块**：
            // 整页重画是上百万像素，每次悬停都整页重画会把移动拖慢。
            let (w, h, _) = self.frame.geom();
            let (px, py) = crate::mouse::pos();
            let v = self.set_view();
            let hv = if v.drop && v.pane == 0 {
                match crate::fbcon::settings_hit(w, h, px as u64, py as u64, &v) {
                    crate::fbcon::SetHit::Opt(k) => k,
                    _ => 0xFF,
                }
            } else {
                0xFF
            };
            let old = SET_HOVER.swap(hv, Ordering::AcqRel);
            if hv != old && v.drop && v.pane == 0 {
                self.ptr_erase();
                let v2 = self.set_view();
                self.term.settings_drop_redraw(&self.frame, &v2);
                self.ptr = None;
            }
        }
    }

    /// #58：面板开着时键盘归面板（模态）。方向键移动、Enter 执行、Esc 关闭。
    fn menu_keys(&mut self) {
        // 键源只认 UI 槽：面板开着时 kbd 把 Esc/Enter **捕获**到这里（不进字符环），
        // 方向键本来就走这条旁路。串口环是 shell 的单消费者通道，面板不碰。
        let Some(b) = crate::kbd::take_ui_key() else { return };
        match b {
            0x1B => {
                let was_pop = self.pop_open;
                self.menu = false;
                self.menu_hover = None;
                self.pop_open = false;
                self.pop_hover = None;
                self.pop_body = false;
                if was_pop { self.pop_erase(); } else { self.menu_erase(); }
                crate::log_info!("菜单: Esc ⇒ 关");
            }
            0x0D => {
                let row = if self.pop_open { self.pop_hover } else { self.menu_hover }.unwrap_or(0);
                let was_pop = self.pop_open;
                self.menu = false;
                self.menu_hover = None;
                self.pop_open = false;
                self.pop_hover = None;
                if was_pop { self.pop_erase(); } else { self.menu_erase(); }
                crate::log_info!("菜单: Enter 行={}", row);
                let need = self.menu_run(row);
                self.pop_body = false;
                if need {
                    // ADR-786：剪切清掉选区后，把高亮擦掉的那一块重画回最新。
                    self.sync_sel();
                    self.pop_erase();
                }
            }
            k => {
                let n = self.menu_state().2 as u8;
                let cur = if self.pop_open { self.pop_hover } else { self.menu_hover }.unwrap_or(0);
                let next = if k == 0x80 { (cur + n - 1) % n } else { (cur + 1) % n };
                if self.pop_open {
                    self.pop_hover = Some(next);
                    let (rows, _, nrows) = self.menu_state();
                    self.term.ctx_menu_panel(&self.frame, &rows[..nrows], Some(next), self.pop_ax, self.pop_ay);
                } else {
                    self.menu_hover = Some(next);
                }
                crate::log_info!("菜单: 行={}", next);
            }
        }
    }

    /// 关闭一个会话：终止任务 → 收尸 → 销毁 Job → 释放 VA（ADR-097/098）。
    /// 顶部标签的 × 与平铺窗格 tab 条的 × 共用这一份，避免两条路径行为漂移。
    fn close_session(&mut self, i: usize) {
        // ADR-097：`×` **只关这个会话**，包括 0 号。停机只剩两条显式路：
        // shell 里打 `exit`，和标签条右上角那三个按钮里的全局 `×`。
        // ADR-098：关的同时把这条链走完——读 proc_id（terminate 会清掉它）
        // → terminate → **proc_reap**（销毁子 AS）→ **release_va**（放手全局
        // VA 保留）。漏掉后两步的表现就是重开时 `si_va=-6` 与 `创建者袋` 涨。
        // 重开不在这里做：任务的句柄袋要等 Done 走完才回收，所以归 park。
        // 原来那支「全部关闭 ⇒ 系统停机」删掉了：有了重开它不该存在。
        if i < crate::serial::SESSIONS && !self.closed[i] {
            let g = session_task(i);
            let pid = crate::sched::task_proc_id(g);
            // **收尸之前**把 Job 号记下来：`proc_reap` 会把进程记录清空。
            let job = pid.and_then(crate::proc::job_of);
            let killed = g != 0 && crate::sched::terminate_task(g);
            // 视图侧：这一份画面上的标签消失；进程级：记下"用户按的"。
            self.closed[i] = true;
            CLOSE_REQ[i].store(true, Ordering::Release);
            let reaped = match pid {
                Some(p) => crate::proc::proc_reap(p).is_ok(),
                None => false,
            };
            // 收尸后销毁 Job：不销毁的话每次重开漏一个槽，
            // 第三四次就 `job_create 失败 TableFull`（实测就是这个退出）。
            let jd = match job {
                Some(j) => crate::proc::job_destroy(j).is_ok(),
                None => false,
            };
            let (ok, bad) = crate::user::session_release_va(i as u8);
            // 这条日志是 UI 侧取证，不是判定表吃的那条；但没有 `handles` 的构建里
            // 这张表根本不存在（欠账③）。带表那一半的串逐字不变。
            #[cfg(feature = "handles")]
            crate::log_info!(
                "窗口: 关闭会话 {} 终止任务={} 任务={} 收尸={} Job销毁={} VA放手={}/{} 句柄表={}/{}",
                i, killed, g, reaped, jd, ok, bad,
                crate::handle::used(), crate::handle::MAX_HANDLES
            );
            #[cfg(not(feature = "handles"))]
            crate::log_info!(
                "窗口: 关闭会话 {} 终止任务={} 任务={} 收尸={} Job销毁={} VA放手={}/{} 本构建没有句柄表",
                i, killed, g, reaped, jd, ok, bad
            );
            // 条会被重画覆盖 ⇒ 指针旧底作废（否则移动时把旧 × 贴回来）。
            self.ptr = None;
            if crate::user::active_session() as usize == i {
                crate::user::set_active_session(0);
            }
            // S9m（用户裁决）：关掉**最后一枚** ⇒ 立刻起一个**全新** shell，
            // 内容区随 spawn 的 mirror_reset 清空、tab 正常显示 会话1，
            // 而不是留一条空 bar（用户："删除了重新打开一个全新的"）。
            if (0..crate::serial::SESSIONS).all(|k| self.closed[k]) {
                crate::log_info!("窗口: 最后一枚已关 ⇒ 自动新建全新 shell");
                request_spawn();
            }
            // 会话生命周期变化 ⇒ 作废内容签名，下一拍整窗重画（清/显正文）。
            self.sig = (u8::MAX, usize::MAX, u64::MAX, 0, 0, false, u64::MAX, false);
        }
    }

    /// 悬停变化：只重画受影响的两个标签（在 fbcon 里按标签矩形裁）。
    fn bar_hover(&mut self, old: Option<u8>, new: Option<u8>) {
        #[cfg(feature = "ps2-mouse")]
        self.ptr_erase();
        let (_, tabs, active, chrome) = self.layout();
        if self.tiled_rects(tabs, chrome).is_some() {
            self.ptr = None;
            return;
        }
        let open = (0..crate::serial::SESSIONS).filter(|i| !self.closed[*i]).fold(0u64, |m, i| m | (1u64 << i));
        self.term.bar_hover_scrolled(&self.frame, open, active, old, new, self.unread_mask(active),
                                     self.ctrl_hover, self.close_hover, self.tab_off);
        // 条刚被重画 ⇒ 指针保存的旧底作废，否则下一次移动把旧像素贴回 `+`/`∨` 上。
        self.ptr = None;
    }

    /// 只重画标签条那一行。**指针先擦掉**：它盖住的那几十个像素马上就会被重画，
    /// 不擦的话 `ptr_track` 会把旧背景再贴回去（残留一点旧 ×/圆点）。
    fn bar_only(&mut self, active: u64) {
        #[cfg(feature = "ps2-mouse")]
        self.ptr_erase();
        let (_, tabs, _, chrome) = self.layout();
        let open = (0..crate::serial::SESSIONS).filter(|i| !self.closed[*i]).fold(0u64, |m, i| m | (1u64 << i));
        if let Some(rects) = self.tiled_rects(tabs, chrome) {
            let (sid, _, _, _) = self.layout();
            let (cc, cr) = self.tiled_frame(sid, tabs, &rects);
            self.caret = None;
            self.caret_at = if cr != 0 { Some((cc, cr)) } else { None };
            self.ptr = None;
            if self.menu {
                let (rows, _, nrows) = self.menu_state();
                self.term.menu_panel_tiled(&self.frame, &rows[..nrows], self.menu_hover, self.menu_anchor, self.menu_anchor_y);
            }
            return;
        }
        let cols = self.term.dims().0;
        let lay = crate::fbcon::BarLayout::of(cols);
        let total = crate::fbcon::tab_shown(open);
        let max_off = if lay.fit > 0 { total.saturating_sub(lay.fit) } else { 0 };
        self.tab_off = self.tab_off.min(max_off);
        self.term.tab_bar_scrolled(&self.frame, open, active, self.hover, self.unread_mask(active),
                                   self.ctrl_hover, self.close_hover, self.tab_off);
        self.ptr = None;
        if self.menu {
            let (rows, _, nrows) = self.menu_state();
            self.term.menu_panel(&self.frame, open, &rows[..nrows], self.menu_hover);
        }
    }

    /// ADR-778：把单窗全局标签条的活动 tab 拉回可视区（只在活动/标签集合变化时调用，
    /// 拖动滚动条时不调用，否则会跟用户抢滚动位置）。
    fn follow_single_tab(&mut self, open: u64, active: u64) {
        let cols = self.term.dims().0;
        let lay = crate::fbcon::BarLayout::of(cols);
        let total = crate::fbcon::tab_shown(open);
        let active_pos = if active < 64 && (open >> active) & 1 == 1 {
            crate::fbcon::tab_pos_of(open, active)
        } else {
            0
        };
        self.tab_off = crate::fbcon::scroll_off_keep_visible(self.tab_off, total, lay.fit, active_pos);
    }

    /// ADR-778：把某平铺窗格的活动 tab 拉回可视区。
    fn follow_pane_tab(&mut self, p: usize, r: crate::fbcon::WinRect) {
        let st = self.panes[p];
        if st.tabs == 0 {
            self.pane_off[p] = 0;
            return;
        }
        let n = st.tabs.count_ones() as u64;
        if let Some(g) = crate::fbcon::pane_strip_geom_off(r, n, self.pane_off[p]) {
            let ap = crate::fbcon::tab_pos_of(st.tabs as u64, st.active as u64);
            self.pane_off[p] = crate::fbcon::scroll_off_keep_visible(self.pane_off[p], n, g.visible, ap);
            self.pane_off[p] = self.pane_off[p].min(n.saturating_sub(g.visible));
        }
    }

    /// ADR-778：标签集合/活动会话变化后，让单窗或各窗格的活动 tab 自动进入视口。
    fn follow_all_tabs(&mut self) {
        let (_, tabs, active, chrome) = self.layout();
        let open = (0..crate::serial::SESSIONS)
            .filter(|i| !self.closed[*i])
            .fold(0u64, |m, i| m | (1u64 << i));
        if let Some(rects) = self.tiled_rects(tabs, chrome) {
            self.tab_off = 0;
            for p in 0..crate::serial::SESSIONS {
                if let Some(r) = rects[p] {
                    self.follow_pane_tab(p, r);
                }
            }
        } else {
            self.follow_single_tab(open, active);
        }
    }

    /// ADR-778：找到当前标签滚动条的几何（`target == u8::MAX` 是单窗全局条，否则是窗格号）。
    #[cfg(feature = "ps2-mouse")]
    fn scroll_bar_for(&self, target: u8) -> Option<crate::fbcon::ScrollBar> {
        let (_, tabs, _, chrome) = self.layout();
        if target == u8::MAX {
            if self.tiled_rects(tabs, chrome).is_some() {
                return None;
            }
            let open = (0..crate::serial::SESSIONS)
                .filter(|i| !self.closed[*i])
                .fold(0u64, |m, i| m | (1u64 << i));
            let fw = self.frame.geom().0;
            let cols = self.term.dims().0;
            return crate::fbcon::bar_scroll_geom(fw, cols, open, self.tab_off);
        }
        let rects = self.tiled_rects(tabs, chrome)?;
        let p = target as usize;
        if p >= crate::serial::SESSIONS {
            return None;
        }
        let r = rects[p]?;
        let st = self.panes[p];
        let n = st.tabs.count_ones() as u64;
        if n == 0 {
            return None;
        }
        crate::fbcon::pane_scroll_geom(r, n, self.pane_off[p])
    }

    /// ADR-778：屏幕坐标命中的标签滚动条（单窗全局或某个平铺窗格）。底边 3px 细条，
    /// 命中放宽到上方 2px（共 5px 高），避免必须精确压在 3 个像素上。
    #[cfg(feature = "ps2-mouse")]
    fn scroll_bar_at(&self, x_px: u64, y_px: u64) -> Option<(u8, crate::fbcon::ScrollBar)> {
        let (_, tabs, _, chrome) = self.layout();
        if let Some(rects) = self.tiled_rects(tabs, chrome) {
            for p in 0..crate::serial::SESSIONS {
                if rects[p].is_none() {
                    continue;
                }
                if let Some(bar) = self.scroll_bar_for(p as u8) {
                    if y_px >= bar.y.saturating_sub(2)
                        && y_px < bar.y + bar.h
                        && x_px >= bar.x
                        && x_px < bar.x + bar.w
                    {
                        return Some((p as u8, bar));
                    }
                }
            }
            return None;
        }
        if let Some(bar) = self.scroll_bar_for(u8::MAX) {
            if y_px >= bar.y.saturating_sub(2)
                && y_px < bar.y + bar.h
                && x_px >= bar.x
                && x_px < bar.x + bar.w
            {
                return Some((u8::MAX, bar));
            }
        }
        None
    }

    /// ADR-778：拖动滚动条到指针像素处。轨道点击（不在滑块上）先把滑块中心跳到点击处。
    #[cfg(feature = "ps2-mouse")]
    fn scroll_drag_apply(&mut self, px: i32) {
        let Some((target, grab)) = self.tab_scroll_drag else { return };
        let Some(bar) = self.scroll_bar_for(target) else {
            self.tab_scroll_drag = None;
            return;
        };
        let travel = bar.w.saturating_sub(bar.thumb_w);
        let p = px.max(0) as u64;
        let desired = p.saturating_sub(grab).clamp(bar.x, bar.x + travel);
        let off = crate::fbcon::scroll_off_from_thumb(&bar, desired);
        let changed = if target == u8::MAX {
            let old = self.tab_off;
            self.tab_off = off;
            old != off
        } else {
            let idx = target as usize;
            if idx >= crate::serial::SESSIONS {
                return;
            }
            let old = self.pane_off[idx];
            self.pane_off[idx] = off;
            old != off
        };
        if changed {
            let (_, _, active, _) = self.layout();
            self.bar_only(active);
        }
    }

    /// ADR-778：每拍轮询左键；松开时结束滚动条拖动，按住时按指针位置更新偏移。
    #[cfg(feature = "ps2-mouse")]
    fn scroll_drag_step(&mut self) -> bool {
        let Some((target, _)) = self.tab_scroll_drag else { return false };
        if crate::mouse::buttons() & 0x01 == 0 {
            self.tab_scroll_drag = None;
            let off = if target == u8::MAX {
                self.tab_off
            } else {
                self.pane_off.get(target as usize).copied().unwrap_or(0)
            };
            crate::log_info!("标签滚动: 拖动结束 目标={} off={}", target, off);
            return false;
        }
        let (px, _) = crate::mouse::pos();
        self.scroll_drag_apply(px);
        true
    }

    /// ADR-786：把当前选区投影到绘制层（分屏/最小化时不发高亮，免得画到别的窗格里）。
    /// ADR-787b：选区本身锚定文档行（`sel_doc`），这里按当前 `body_off` 投影成视图格坐标；
    /// 滚动后高亮随内容平移，滚出视口的部分不画（`self.sel` 可为 None 但 `sel_doc` 仍在）。
    fn sync_sel(&mut self) {
        let (sid, _, _, chrome) = self.layout();
        let view = if self.split_on || chrome == crate::fbcon::Chrome::Minimized {
            None
        } else {
            let rows = self.term.body_rows();
            self.sel_doc
                .and_then(|d| crate::fbcon::project_sel(sid, rows, self.body_off, &d))
        };
        self.sel = view;
        crate::fbcon::set_view_sel(sid, view);
    }

    /// ADR-786：作废选区（内容/会话/布局变了）。返回此前是否真有选区。
    fn drop_sel(&mut self) -> bool {
        let had = self.sel_doc.is_some() || self.sel.is_some() || crate::fbcon::any_sel();
        self.sel = None;
        self.sel_doc = None;
        self.sel_anchor = None;
        self.sync_sel();
        had
    }

    /// ADR-786：复制当前选区到内核剪贴板，返回复制的字节数（0=无选区）。
    /// ADR-787b：按内容锚定选区（文档行）取原文，滚动后复制仍是原先选中的内容。
    fn sel_copy(&mut self) -> usize {
        let Some(doc) = self.sel_doc else { return 0 };
        let (sid, _, _, _) = self.layout();
        let rows = self.term.body_rows();
        let cols = self.term.dims().0;
        let total = crate::fbcon::body_total_lines(sid);
        let n = crate::fbcon::clip_copy_doc(sid, cols, total, &doc);
        let view = crate::fbcon::project_sel(sid, rows, self.body_off, &doc).unwrap_or(doc);
        crate::log_info!(
            "剪贴板: 复制 {} 字节 选区=({},{})..({},{}) 文档=({},{})..({},{})",
            n, view.r0, view.c0, view.r1, view.c1, doc.r0, doc.c0, doc.r1, doc.c1
        );
        n
    }

    /// ADR-786：开始粘贴剪贴板到当前会话（`\n`→回车 CR；环满由 `paste_pump` 下一拍续喂）。
    #[cfg(feature = "ps2-kbd")]
    fn paste_begin(&mut self) {
        let total = crate::fbcon::clip_len();
        if total == 0 {
            crate::log_info!("剪贴板: 空 ⇒ 粘贴无动作");
            return;
        }
        self.paste_pos = 0;
        self.paste_on = true;
        crate::log_info!("剪贴板: 开始粘贴 字节={}", total);
        self.paste_pump();
    }

    /// ADR-786：把剪贴板剩余字节喂进键盘环；环满就停，下一拍继续（不丢字节，不等锁）。
    #[cfg(feature = "ps2-kbd")]
    fn paste_pump(&mut self) {
        if !self.paste_on {
            return;
        }
        let total = crate::fbcon::clip_len();
        while self.paste_pos < total {
            let b = crate::fbcon::clip_byte(self.paste_pos);
            let ch = if b == b'\n' { 0x0D } else { b };
            if !crate::kbd::inject_char(ch) {
                return;
            }
            self.paste_pos += 1;
        }
        self.paste_on = false;
        crate::log_info!("剪贴板: 粘贴完成 字节={}", self.paste_pos);
    }

    /// ADR-786：键盘快捷键 Ctrl+C/V/X。返回 true 表示选区/画面变了，需要整窗重画。
    #[cfg(feature = "ps2-kbd")]
    fn shortcut_key(&mut self, k: u8) -> bool {
        match k {
            0x03 => {
                if self.sel_doc.is_some() {
                    let n = self.sel_copy();
                    crate::log_info!("快捷键: Ctrl+C 复制 {} 字节（不送 shell）", n);
                } else {
                    let ok = crate::kbd::inject_char(0x03);
                    crate::log_info!("快捷键: Ctrl+C 无选区 ⇒ 透传 shell ok={}", ok);
                }
                false
            }
            0x16 => {
                self.paste_begin();
                false
            }
            0x18 => {
                if self.sel_doc.is_some() {
                    let n = self.sel_copy();
                    self.drop_sel();
                    crate::log_info!("快捷键: Ctrl+X 剪切 {} 字节（复制并取消选区）", n);
                    true
                } else {
                    let ok = crate::kbd::inject_char(0x18);
                    crate::log_info!("快捷键: Ctrl+X 无选区 ⇒ 透传 shell ok={}", ok);
                    false
                }
            }
            _ => false,
        }
    }

    /// ADR-786：屏幕像素 → 单窗正文格 `(row, col)`；在正文视口外（标签栏/滚动条/留白）返回 None。
    fn body_cell_at(&self, x: u64, y: u64) -> Option<(u64, u64)> {
        let (ox, oy) = self.term.origin();
        let (cols, rows) = self.term.dims();
        if x < ox || y < oy {
            return None;
        }
        let (c, r) = ((x - ox) / crate::fbcon::CELL_W, (y - oy) / crate::fbcon::CELL_H);
        if c < cols && r < rows { Some((r, c)) } else { None }
    }

    /// ADR-786：拖动中的指针夹到正文最近一格（拖出正文外仍能选到行尾/末行）。
    #[cfg(feature = "ps2-mouse")]
    fn body_cell_clamped(&self, px: i32, py: i32) -> Option<(u64, u64)> {
        let (ox, oy) = self.term.origin();
        let (cols, rows) = self.term.dims();
        if cols == 0 || rows == 0 {
            return None;
        }
        let dx = (px.max(0) as u64).saturating_sub(ox).min(cols * crate::fbcon::CELL_W - 1);
        let dy = (py.max(0) as u64).saturating_sub(oy).min(rows * crate::fbcon::CELL_H - 1);
        Some((dy / crate::fbcon::CELL_H, dx / crate::fbcon::CELL_W))
    }

    /// ADR-786：左键按下正文格：1 击起锚（清旧选区），2 击选整行，3 击全选（32 拍内同格累加）。
    /// ADR-787b：选区按文档行坐标建立（三击全选=当前视口可见内容行；双击=整行文档行）。
    #[cfg(feature = "ps2-mouse")]
    fn sel_press(&mut self, row: u64, col: u64, tick: usize) {
        let (t0, r0, c0, n0) = self.click_n;
        let cnt = if tick.wrapping_sub(t0) <= 32 && (row, col) == (r0, c0) {
            (n0 + 1).min(3)
        } else {
            1
        };
        self.click_n = (tick, row, col, cnt);
        let (cols, rows) = self.term.dims();
        let (sid, _, _, _) = self.layout();
        // ADR-786：选区只覆盖有正文的行；视口底部没输出的黑屏行不参与三击全选/双击/拖选。
        let content = crate::fbcon::body_content_rows(sid, rows as usize, self.body_off);
        let doc_row = crate::fbcon::body_view_doc_line(sid, rows as usize, self.body_off, row as usize);
        self.sel_doc = match cnt {
            2 => {
                if row < content {
                    doc_row.map(|d| crate::fbcon::sel_line(d, cols))
                } else {
                    None
                }
            }
            3 => {
                if content > 0 {
                    let start = crate::fbcon::body_view_first_doc(sid, rows as usize, self.body_off);
                    Some(crate::fbcon::Sel { r0: start, c0: 0, r1: start + content, c1: 0 })
                } else {
                    None
                }
            }
            _ => None,
        };
        self.sel_anchor = if cnt == 1 && row < content {
            doc_row.map(|d| (d, col))
        } else {
            None
        };
        self.sync_sel();
        crate::log_info!(
            "选区: 点击 row={} col={} 连击={} 选中={:?}",
            row, col, cnt, self.sel
        );
    }

    /// ADR-786：按住拖动正文选区：每拍按指针当前格重算（与锚点同格=未选出）；松开收尾。
    /// ADR-787b：锚点/焦点都换算成文档行，选区内容不随滚动偏移漂移。
    /// 按住期间返回 true（吞掉这一拍的其余处理，与正文滚动条拖动同一形状）。
    #[cfg(feature = "ps2-mouse")]
    fn sel_drag_step(&mut self) -> bool {
        let Some((ar, ac)) = self.sel_anchor else { return false };
        if crate::mouse::buttons() & 0x01 == 0 {
            self.sel_anchor = None;
            crate::log_info!("选区: 拖动结束 选中={:?}", self.sel);
            return false;
        }
        let (px, py) = crate::mouse::pos();
        let Some((fr, fc)) = self.body_cell_clamped(px, py) else { return true };
        let (cols, rows) = self.term.dims();
        // ADR-786：拖到视口底部的黑屏区时焦点夹在最后一行正文，不把空白行选进去。
        let (sid, _, _, _) = self.layout();
        let content = crate::fbcon::body_content_rows(sid, rows as usize, self.body_off).max(1).min(rows);
        let fr = fr.min(content - 1);
        let Some(doc_fr) = crate::fbcon::body_view_doc_line(sid, rows as usize, self.body_off, fr as usize) else {
            return true;
        };
        let total = crate::fbcon::body_total_lines(sid);
        let s = crate::fbcon::sel_normalize(ar, ac, doc_fr, fc, total, cols);
        if s != self.sel_doc {
            self.sel_doc = s;
            self.sync_sel();
            self.redraw_body_scrolled();
            crate::log_info!("选区: 拖动到 row={} col={} 选中={:?}", fr, fc, self.sel);
        }
        true
    }

    /// ADR-779：单窗正文竖向滚动条的当前几何（分屏窗格不在此路径；正文未溢出返回 None）。
    #[cfg(feature = "ps2-mouse")]
    fn body_scroll_bar(&self) -> Option<crate::fbcon::VScrollBar> {
        let (sid, tabs, _, chrome) = self.layout();
        if self.tiled_rects(tabs, chrome).is_some() {
            return None;
        }
        let total = crate::serial::mirror_newlines_sid(sid) as u64 + 1;
        let rows = self.term.body_rows() as u64;
        self.term.vscroll_geom(total, rows, self.body_off)
    }

    /// 屏幕坐标是否落在正文右缘竖向滚动条上（命中区用共享 `vscroll_hit_x`：
    /// 指针 10px 宽被钳在屏内，命中区必须向左侧覆盖指针能到达的右缘带）。
    #[cfg(feature = "ps2-mouse")]
    fn body_scroll_at(&self, x_px: u64, y_px: u64) -> Option<(crate::fbcon::VScrollBar, u64)> {
        let bar = self.body_scroll_bar()?;
        if !crate::fbcon::vscroll_hit_x(&bar, self.frame.geom().0, x_px)
            || y_px < bar.y
            || y_px >= bar.y + bar.h
        {
            return None;
        }
        let grab = if y_px >= bar.thumb_y && y_px < bar.thumb_y + bar.thumb_h {
            y_px - bar.thumb_y
        } else {
            bar.thumb_h / 2
        };
        Some((bar, grab))
    }

    /// 重画单窗标签条 + 正文（拖动正文滚动条时每拍调用，不触发 tick 重入）。
    fn redraw_body_scrolled(&mut self) {
        #[cfg(feature = "ps2-mouse")]
        self.ptr_erase();
        // ADR-786：选区高亮跟着整窗重画走（同步全局选区再画）。
        self.sync_sel();
        let rows = self.term.body_rows();
        let (sid, tabs, active, chrome) = self.layout();
        let (cc, cr) = self.tabbed_frame(false, sid, tabs, active, chrome, rows);
        self.caret = None;
        self.caret_at = if cr != 0 { Some((cc, cr)) } else { None };
        self.ptr = None;
    }

    /// ADR-779：拖动正文竖向滚动条到指针 y 处（轨道点击把滑块中心跳过去）。
    #[cfg(feature = "ps2-mouse")]
    fn body_drag_apply(&mut self, py: i32) {
        let Some(grab) = self.body_drag else { return };
        let Some(bar) = self.body_scroll_bar() else {
            self.body_drag = None;
            return;
        };
        let travel = bar.h.saturating_sub(bar.thumb_h);
        let bottom = bar.y + travel;
        let p = py.max(0) as u64;
        let desired = p.saturating_sub(grab).clamp(bar.y, bottom);
        let off = crate::fbcon::vscroll_off_from_thumb(&bar, desired);
        if off != self.body_off {
            self.body_off = off;
            // ADR-787b：滚动翻页不取消选区；内容锚定选区按新 off 投影，高亮随内容平移，
            // 复制仍按原选中文档行取字。
            self.redraw_body_scrolled();
            crate::log_info!(
                "选区: 滚动保持 off={} 视口={:?} 文档={:?}",
                off, self.sel, self.sel_doc
            );
        }
    }

    /// ADR-779：每拍轮询左键；松开结束正文滚动条拖动，按住按指针 y 更新回滚行数。
    #[cfg(feature = "ps2-mouse")]
    fn body_drag_step(&mut self) -> bool {
        if self.body_drag.is_none() {
            return false;
        }
        if crate::mouse::buttons() & 0x01 == 0 {
            self.body_drag = None;
            crate::log_info!("正文滚动: 拖动结束 off={}", self.body_off);
            return false;
        }
        let (_, py) = crate::mouse::pos();
        self.body_drag_apply(py);
        true
    }

    /// ADR-781：滚轮滚动正文（单窗；分屏窗格暂无独立竖向滚动）。每格 3 行：
    /// 向上滚回看历史、向下滚回最新；正文未溢出或已到边界时不动也不重画。
    #[cfg(feature = "ps2-mouse")]
    fn wheel_step(&mut self) -> bool {
        let d = crate::mouse::take_wheel();
        if d == 0 {
            return false;
        }
        let Some(bar) = self.body_scroll_bar() else { return false };
        let off = crate::fbcon::wheel_off_step(self.body_off, bar.max_off, d);
        if off == self.body_off {
            return false;
        }
        self.body_off = off;
        // ADR-787b：滚动翻页不取消选区；内容锚定选区按新 off 投影，高亮随内容平移。
        crate::log_info!("正文滚动: 滚轮 {} off={}", d, off);
        self.redraw_body_scrolled();
        crate::log_info!(
            "选区: 滚动保持 off={} 视口={:?} 文档={:?}",
            off, self.sel, self.sel_doc
        );
        true
    }

    /// 面板行**每次现算**：会话页关掉后列表要跟着变（用户裁决：
    /// "下拉弹框里面的 tab 列表要随界面的列表实时更新"）。
    /// 面板行**现算**：只列**活着的会话**（关掉的那页不再出现），后面跟三条动作。
    /// 返回 `(行, 行对应的动作, 行数)`；`动作` = 会话槽号，`0x10` 浮窗版面，`0x11` 新建 shell，
    /// `0x12` 设置。行号在**同一次调用**里与绘制/命中一致，关掉一页后列表自动变短、行号跟着重排。
    /// 会话标签按**压缩位置**编号（与标签条一致）：关掉左边那页后右边自动变成 会话1。
    fn menu_state(&self) -> ([crate::fbcon::MenuRow; crate::fbcon::MENU_MAX_ROWS as usize], [u8; crate::fbcon::MENU_MAX_ROWS as usize], usize) {
        use crate::fbcon::MenuRow;
        const NAMES: [&str; 4] = ["会话1", "会话2", "会话3", "会话4"];
        const HINTS: [&str; 4] = ["Ctrl+Shift+1", "Ctrl+Shift+2", "Ctrl+Shift+3", "Ctrl+Shift+4"];
        let mut rows = [MenuRow { label: "", hint: "", dim: false }; crate::fbcon::MENU_MAX_ROWS as usize];
        let mut act = [0u8; crate::fbcon::MENU_MAX_ROWS as usize];
        let mut n = 0usize;
        let mut pos = 0usize;
        for i in 0..crate::serial::SESSIONS {
            if session_open(i) {
                let k = pos.min(NAMES.len() - 1);
                rows[n] = MenuRow { label: NAMES[k], hint: HINTS[k], dim: false };
                act[n] = i as u8;
                n += 1;
                pos += 1;
            }
        }
        // "新建 shell"：上限内还有空格就可用；占满就置灰并如实报容量墙。
        let limit = crate::serial::session_limit();
        let free_n = (0..limit).filter(|i| !session_open(*i)).count();
        rows[n] = MenuRow {
            label: "新建 shell",
            hint: match free_n {
                0 => "已满",
                1 => "空 1 格",
                2 => "空 2 格",
                _ => "空 3 格",
            },
            dim: free_n == 0,
        };
        act[n] = 0x11;
        n += 1;
        rows[n] = MenuRow { label: "设置", hint: "", dim: false };
        act[n] = 0x12;
        n += 1;
        // ADR-786：从正文/内容区右键打开的会话菜单，末尾追加 复制 / 粘贴 / 剪切。
        if self.pop_body {
            let has_sel = self.sel_doc.is_some();
            let has_clip = crate::fbcon::clip_len() > 0;
            rows[n] = MenuRow { label: "复制", hint: "Ctrl+C", dim: !has_sel };
            act[n] = 0x13;
            n += 1;
            rows[n] = MenuRow { label: "粘贴", hint: "Ctrl+V", dim: !has_clip };
            act[n] = 0x14;
            n += 1;
            rows[n] = MenuRow { label: "剪切", hint: "Ctrl+X", dim: !has_sel };
            act[n] = 0x15;
            n += 1;
        }
        (rows, act, n)
    }

    /// 收起面板：把**被它盖住的正文行**重画回来（不整窗重画，否则会闪）。
    fn menu_erase(&mut self) {
        // S12：先把指针 restore 回来再重画面板——否则指针在条里时，面板重画不覆盖条，残影留着。
        #[cfg(feature = "ps2-mouse")]
        self.ptr_erase();
        // ADR-786：选区高亮在场时不能只按列段回铺（会把蓝底擦掉）⇒ 走整窗重画那条路。
        if crate::fbcon::any_sel() {
            self.pop_erase();
            return;
        }
        // 平铺分屏：面板盖住的是多个窗格，旧单窗 `redraw_rows_range` 会把别的窗格写花；
        // 直接按当前分屏整帧重画回离屏 buffer（不 present，交给调用方这一拍统一上屏）。
        {
            let (sid, tabs, _, chrome) = self.layout();
            if let Some(rects) = self.tiled_rects(tabs, chrome) {
                let (cc, cr) = self.tiled_frame(sid, tabs, &rects);
                self.caret = None;
                self.caret_at = if cr != 0 { Some((cc, cr)) } else { None };
                self.ptr = None;
                return;
            }
        }
        let cols = self.term.dims().0;
        let (_, tabs, _, _) = self.layout();
        let (_, my, n) = crate::fbcon::menu_rect(cols, tabs, self.menu_state().2 as u64);
        let y1 = my
            + crate::fbcon::MENU_PAD_T
            + n * crate::fbcon::MENU_ROW_H
            + crate::fbcon::MENU_PAD_B;
        let rows = self.term.body_rows();
        let r1 = ((y1.saturating_sub(crate::fbcon::BAR_H + crate::fbcon::BODY_PAD))
            / crate::fbcon::CELL_H)
            .min(rows.saturating_sub(1) as u64);
        self.term.clear_gap(&self.frame);
        // 先**整块清面板矩形**（含 4px 上缝与底部留白），再按列段把正文铺回来。
        let (mx, my, nn) = crate::fbcon::menu_rect(cols, tabs, self.menu_state().2 as u64);
        let panel_h = crate::fbcon::MENU_PAD_T
            + nn * crate::fbcon::MENU_ROW_H
            + crate::fbcon::MENU_PAD_B;
        self.term.clear_rect(
            &self.frame,
            mx * crate::fbcon::CELL_W,
            my.saturating_sub(crate::fbcon::MENU_GAP),
            crate::fbcon::MENU_W * crate::fbcon::CELL_W,
            panel_h + crate::fbcon::MENU_GAP,
        );
        // **只铺回面板覆盖的那几列**（整行重画会让整段文字闪一下）。
        let (mx, _, _) = crate::fbcon::menu_rect(cols, tabs, self.menu_state().2 as u64);
        let c0 = mx.saturating_sub(1);
        let c1 = (mx + crate::fbcon::MENU_W + 1).min(cols);
        crate::fbcon::redraw_rows_range(
            &self.term, &self.frame, rows, crate::user::active_session() as usize, 0, r1, c0, c1,
        );
        self.caret_at = None;
        // **指针保存的旧底作废**：那块像素已被上面的重画覆盖，若还拿旧底去"擦旧指针"，
        // 会在原位置把面板色贴回来（实测：点了选项再动鼠标，出现一小块残留）。
        // 指针已在开头 erase，这里不再 ptr=None（否则会把条里的指针像素留成残影）
    }

    /// 悬停行变化：只重画旧行与新行。
    fn menu_rows(&mut self, old: Option<u8>, new: Option<u8>) {
        #[cfg(feature = "ps2-mouse")]
        self.ptr_erase();
        let (_, tabs, _, chrome) = self.layout();
        let tiled = self.tiled_rects(tabs, chrome).is_some();
        let open = self.bar_anchor_tabs(tabs, chrome);
        let (rows, _, nrows) = self.menu_state();
        if let Some(o) = old {
            if tiled {
                self.term.menu_row_tiled(&self.frame, &rows[..nrows], o, new, self.menu_anchor, self.menu_anchor_y);
            } else {
                self.term.menu_row(&self.frame, open, &rows[..nrows], o, new);
            }
        }
        if let Some(n) = new {
            if Some(n) != old {
                if tiled {
                    self.term.menu_row_tiled(&self.frame, &rows[..nrows], n, new, self.menu_anchor, self.menu_anchor_y);
                } else {
                    self.term.menu_row(&self.frame, open, &rows[..nrows], n, new);
                }
            }
        }
    }

    /// 只重画面板那一块（面板自己不透明，局部重画是安全的）。
    fn menu_only(&mut self) {
        #[cfg(feature = "ps2-mouse")]
        self.ptr_erase();
        let (_, tabs, _, chrome) = self.layout();
        let tiled = self.tiled_rects(tabs, chrome).is_some();
        let open = self.bar_anchor_tabs(tabs, chrome);
        let (rows, _, nrows) = self.menu_state();
        if tiled {
            self.term.menu_panel_tiled(&self.frame, &rows[..nrows], self.menu_hover, self.menu_anchor, self.menu_anchor_y);
        } else {
            self.term.menu_panel(&self.frame, open, &rows[..nrows], self.menu_hover);
        }
    }

    /// #58：未读位图——"该会话自上次被看过以来有新字节，且它不是当前活动标签"。
    fn unread_mask(&self, active: u64) -> u64 {
        let mut m = 0u64;
        for i in 0..crate::serial::SESSIONS {
            if i as u64 == active || self.closed[i] {
                continue;
            }
            if crate::serial::mirror_total_sid(i) != self.seen[i] {
                m |= 1u64 << i;
            }
        }
        m
    }

    /// 当前版面四元组：会话号 / 标签数 / 活动标签 / 三态。
    /// `repaint`（算内容签名）与 `tick`（判点击命中哪一格）**必须共用这一份**：
    /// 两处各算一遍，命中就会按另一套标签数走。
    fn layout(&self) -> (usize, u64, u64, crate::fbcon::Chrome) {
        #[cfg(feature = "handles")]
        let sid = crate::user::active_session() as usize;
        #[cfg(not(feature = "handles"))]
        let sid = 0usize;
        // S6q 补记三：窗口列表里"没关掉的有几项"决定标签条上画几项。
        #[cfg(feature = "handles")]
        let tabs = (0..crate::serial::SESSIONS).filter(|i| !self.closed[*i]).fold(0u64, |m, i| m | (1u64 << i));
        #[cfg(not(feature = "handles"))]
        let tabs = 1u64;
        let active = sid as u64;
        #[cfg(feature = "handles")]
        let chrome = if self.mins.get(sid).copied().unwrap_or(false) {
            crate::fbcon::Chrome::Minimized
        } else {
            self.chrome
        };
        #[cfg(not(feature = "handles"))]
        let chrome = self.chrome;
        (sid, tabs, active, chrome)
    }

    /// ADR-775：统一失效签名，下一拍 `repaint` 整窗重画。
    fn invalidate(&mut self) {
        self.sig = (u8::MAX, usize::MAX, u64::MAX, 0, 0, false, u64::MAX, false);
        self.caret_at = None;
    }

    /// 当前活着的会话槽位掩码（以任务表为唯一事实来源）。
    fn open_bits(&self) -> u64 {
        (0..crate::serial::SESSIONS)
            .filter(|i| session_open(*i))
            .fold(0u64, |m, i| m | (1u64 << i))
    }

    fn first_tab(mask: u8) -> Option<usize> {
        (0..crate::serial::SESSIONS).find(|i| (mask >> *i) & 1 == 1)
    }

    fn nth_tab(mask: u8, pos: usize) -> Option<usize> {
        let mut seen = 0usize;
        for i in 0..crate::serial::SESSIONS {
            if (mask >> i) & 1 == 1 {
                if seen == pos {
                    return Some(i);
                }
                seen += 1;
            }
        }
        None
    }

    /// 会话标签名按当前打开列表压缩编号（关掉左边那页，右边自动变 会话1）。
    fn session_label(&self, slot: usize) -> &'static str {
        const NAMES: [&str; 4] = ["会话1", "会话2", "会话3", "会话4"];
        let mut pos = 0usize;
        for i in 0..crate::serial::SESSIONS {
            if session_open(i) {
                if i == slot {
                    return NAMES[pos.min(NAMES.len() - 1)];
                }
                pos += 1;
            }
        }
        NAMES[slot.min(NAMES.len() - 1)]
    }

    fn reset_split_state(&mut self) {
        self.split_drag = None;
        self.pop_open = false;
        self.pop_hover = None;
        self.pop_body = false;
        self.split_on = false;
        self.split_tree = crate::fbcon::LayoutTree::empty();
        self.panes = [PaneState::empty(); crate::serial::SESSIONS];
        self.focus_pane = 0;
        self.pending_split = None;
        // ADR-786：单窗选区在分屏布局里没有意义，取消分屏/失败回退时一并作废。
        self.drop_sel();
    }

    fn pane_of(&self, slot: usize) -> Option<u8> {
        if !self.split_on {
            return None;
        }
        for p in 0..crate::serial::SESSIONS {
            if (self.panes[p].tabs >> slot) & 1 == 1 {
                return Some(p as u8);
            }
        }
        None
    }

    fn pane_is_leaf(&self, p: u8) -> bool {
        let (leaves, n) = self.split_tree.leaves();
        (0..n).any(|k| leaves[k] == p)
    }

    fn free_pane(&self) -> Option<u8> {
        let (leaves, n) = self.split_tree.leaves();
        (0..crate::serial::SESSIONS as u8).find(|p| !(0..n).any(|k| leaves[k] == *p))
    }

    fn geom_ok_tree(&self, tree: &crate::fbcon::LayoutTree) -> bool {
        if tree.root == crate::fbcon::LAYOUT_NONE {
            return false;
        }
        let (fw, fh, _) = self.frame.geom();
        let (cols, rows) = (fw / crate::fbcon::CELL_W, fh / crate::fbcon::CELL_H);
        let rects = tree.layout_rects(cols, rows);
        let (leaves, n) = tree.leaves();
        n >= 2 && (0..n).all(|k| {
            let p = leaves[k] as usize;
            p < crate::serial::SESSIONS && rects[p].is_some()
        })
    }

    /// ADR-775：把窗格分配、焦点与布局树混进内容签名，任何分屏变化都触发整窗重画。
    fn split_hash(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        };
        mix(self.split_on as u64);
        mix(self.focus_pane as u64);
        for p in 0..crate::serial::SESSIONS {
            mix(self.panes[p].tabs as u64);
            mix(self.panes[p].active as u64);
        }
        mix(self.split_tree.root as u64);
        mix(self.split_tree.used as u64);
        for k in 0..crate::serial::SESSIONS * 2 - 1 {
            let n = self.split_tree.nodes[k];
            let axis = match n.axis {
                crate::fbcon::SplitAxis::LeftRight => 0u64,
                crate::fbcon::SplitAxis::TopBottom => 1u64,
            };
            mix((n.leaf as u64)
                | ((n.a as u64) << 8)
                | ((n.b as u64) << 16)
                | (axis << 24)
                | ((n.ratio as u64) << 32));
        }
        h
    }

    /// 设置页写着「会话上限」，退出/重开/新增会话都从这里对齐窗格分配（ADR-775）：
    /// 关掉的会话从所有窗格里摘掉，空窗格折叠；新会话按 `pending_split` 或聚焦窗格落位。
    fn sync_panes(&mut self) {
        let open = self.open_bits();
        if !self.split_on {
            self.split_drag = None;
            self.split_tree = crate::fbcon::LayoutTree::empty();
            self.panes = [PaneState::empty(); crate::serial::SESSIONS];
            self.focus_pane = 0;
            self.pending_split = None;
            return;
        }
        let mut changed = false;
        let (leaves, ln) = self.split_tree.leaves();
        for k in 0..ln {
            let p = leaves[k] as usize;
            if p >= crate::serial::SESSIONS {
                continue;
            }
            let live = self.panes[p].tabs & (open as u8);
            if live != self.panes[p].tabs {
                self.panes[p].tabs = live;
                changed = true;
            }
            if live == 0 {
                self.split_tree = self.split_tree.remove_pane(p as u8);
                self.panes[p] = PaneState::empty();
                changed = true;
            } else if (self.panes[p].tabs >> self.panes[p].active) & 1 == 0 {
                self.panes[p].active = Self::first_tab(self.panes[p].tabs).unwrap_or(0) as u8;
                changed = true;
            }
        }
        let leaf_n = self.split_tree.leaf_count();
        if leaf_n == 0 || (leaf_n < 2 && self.pending_split.is_none()) {
            self.split_drag = None;
            self.split_on = false;
            self.split_tree = crate::fbcon::LayoutTree::empty();
            self.panes = [PaneState::empty(); crate::serial::SESSIONS];
            self.focus_pane = 0;
            self.pending_split = None;
            if !session_open(crate::user::active_session() as usize) {
                if let Some(sl) = (0..crate::serial::SESSIONS).find(|i| session_open(*i)) {
                    crate::user::set_active_session(sl as u8);
                }
            }
            if changed {
                self.invalidate();
            }
            return;
        }
        let mut assigned = 0u8;
        for p in 0..crate::serial::SESSIONS {
            assigned |= self.panes[p].tabs;
        }
        let mut rest = (open as u8) & !assigned;
        if let Some((target, axis)) = self.pending_split {
            if rest != 0 {
                let slot = Self::first_tab(rest).unwrap_or(0);
                if self.pane_is_leaf(target) {
                    if let Some(q) = self.free_pane() {
                        if let Some(nt) = self.split_tree.split_leaf(target, q, axis) {
                            if self.geom_ok_tree(&nt) {
                                self.panes[q as usize] = PaneState { tabs: 1u8 << slot, active: slot as u8 };
                                self.split_tree = nt;
                                self.focus_pane = q;
                                crate::user::set_active_session(slot as u8);
                                crate::log_info!(
                                    "分屏: 新会话 {} 在窗格 {} 的{}侧成窗",
                                    slot, target,
                                    if matches!(axis, crate::fbcon::SplitAxis::LeftRight) { "右" } else { "下" }
                                );
                                changed = true;
                            }
                        }
                    }
                }
                rest &= !(1u8 << slot);
                self.pending_split = None;
            }
        }
        while rest != 0 {
            let slot = Self::first_tab(rest).unwrap_or(0);
            rest &= !(1u8 << slot);
            let (ls, n) = self.split_tree.leaves();
            let mut target = self.focus_pane as usize;
            if !(0..n).any(|k| ls[k] as usize == target) {
                target = ls[0] as usize;
            }
            if target < crate::serial::SESSIONS {
                self.panes[target].tabs |= 1u8 << slot;
                self.panes[target].active = slot as u8;
                self.focus_pane = target as u8;
                crate::user::set_active_session(slot as u8);
                crate::log_info!("分屏: 新会话 {} 加入窗格 {} 标签条", slot, target);
                changed = true;
            }
        }
        // 焦点窗格/活动会话自洽：活动会话被关或不在聚焦窗格里时落到该窗格的活动 tab。
        let mut fp = self.focus_pane as usize;
        let (ls2, n2) = self.split_tree.leaves();
        if !(0..n2).any(|k| ls2[k] as usize == fp) && n2 > 0 {
            fp = ls2[0] as usize;
            self.focus_pane = fp as u8;
            changed = true;
        }
        if fp < crate::serial::SESSIONS {
            let want = self.panes[fp].active;
            if crate::user::active_session() != want && session_open(want as usize) {
                crate::user::set_active_session(want);
                changed = true;
            }
        }
        if changed {
            self.split_drag = None;
            self.invalidate();
        }
    }

    /// 聚焦/切换某个会话：先找它所在的窗格（分屏时），并设为该窗格活动 tab。
    fn focus_session(&mut self, slot: usize) {
        if !session_open(slot) {
            return;
        }
        crate::user::set_active_session(slot as u8);
        if self.split_on {
            if let Some(p) = self.pane_of(slot) {
                self.panes[p as usize].active = slot as u8;
                self.focus_pane = p;
            }
        }
        self.invalidate();
    }

    /// 右键 tab 能否按 `axis` 切分：多 tab 窗格把选中的 tab 切出去成新窗格；
    /// 单 tab 窗格需要一个可新建的空会话格（新 shell 起来后落入新窗格）。
    fn can_split_tab(&self, slot: usize, axis: crate::fbcon::SplitAxis) -> bool {
        if !session_open(slot) {
            return false;
        }
        let open_n = self.open_bits().count_ones() as usize;
        if !self.split_on {
            if open_n >= 2 {
                if let Some(nt) = crate::fbcon::LayoutTree::one_pane(0).split_leaf(0, 1, axis) {
                    return self.geom_ok_tree(&nt);
                }
                return false;
            }
            return self.pending_split.is_none()
                && open_n < crate::serial::session_limit()
                && open_n < crate::serial::SESSIONS;
        }
        let Some(p) = self.pane_of(slot) else { return false };
        let tabs = self.panes[p as usize].tabs;
        if tabs.count_ones() >= 2 {
            let Some(q) = self.free_pane() else { return false };
            let Some(nt) = self.split_tree.split_leaf(p, q, axis) else { return false };
            return self.geom_ok_tree(&nt);
        }
        self.pending_split.is_none()
            && open_n < crate::serial::session_limit()
            && open_n < crate::serial::SESSIONS
    }

    /// 执行右键分屏（ADR-775）：只切右键选中的那个 tab / 窗格，不改变其他窗格。
    fn split_tab(&mut self, slot: usize, axis: crate::fbcon::SplitAxis) -> bool {
        use crate::fbcon::SplitAxis;
        if !session_open(slot) {
            return false;
        }
        let was_on = self.split_on;
        if !was_on {
            let open = self.open_bits() as u8;
            self.panes = [PaneState::empty(); crate::serial::SESSIONS];
            self.panes[0] = PaneState { tabs: open, active: crate::user::active_session() };
            self.split_tree = crate::fbcon::LayoutTree::one_pane(0);
            self.split_on = true;
            self.focus_pane = 0;
            self.pop_body = false;
            self.drop_sel();
        }
        let Some(p) = self.pane_of(slot) else {
            if !was_on { self.reset_split_state(); }
            return false;
        };
        let tabs = self.panes[p as usize].tabs;
        if tabs.count_ones() >= 2 {
            let Some(q) = self.free_pane() else {
                if !was_on { self.reset_split_state(); }
                return false;
            };
            let Some(nt) = self.split_tree.split_leaf(p, q, axis) else {
                if !was_on { self.reset_split_state(); }
                return false;
            };
            if !self.geom_ok_tree(&nt) {
                crate::log_warn!("分屏: 窗口太小，放不下新窗格 ⇒ 不切");
                if !was_on { self.reset_split_state(); }
                return false;
            }
            let rest = tabs & !(1u8 << slot);
            self.panes[p as usize].tabs = rest;
            if (rest >> self.panes[p as usize].active) & 1 == 0 {
                self.panes[p as usize].active = Self::first_tab(rest).unwrap_or(0) as u8;
            }
            self.panes[q as usize] = PaneState { tabs: 1u8 << slot, active: slot as u8 };
            self.split_tree = nt;
            self.focus_pane = q;
            crate::user::set_active_session(slot as u8);
            self.invalidate();
            crate::log_info!(
                "分屏: 会话 {} 从窗格 {} 切出到窗格 {}（{}）",
                slot, p, q, if matches!(axis, SplitAxis::LeftRight) { "左右" } else { "上下" }
            );
            true
        } else {
            let open_n = self.open_bits().count_ones() as usize;
            if self.pending_split.is_some()
                || open_n >= crate::serial::session_limit()
                || open_n >= crate::serial::SESSIONS
            {
                if !was_on { self.reset_split_state(); }
                crate::log_warn!("分屏: 单标签窗格且无空闲会话格 ⇒ 不切");
                return false;
            }
            if !request_spawn() {
                if !was_on { self.reset_split_state(); }
                return false;
            }
            self.pending_split = Some((p, axis));
            self.invalidate();
            crate::log_info!(
                "分屏: 窗格 {} 单标签，请求新 shell 作{}侧窗格",
                p, if matches!(axis, SplitAxis::LeftRight) { "右" } else { "下" }
            );
            true
        }
    }

    /// 取消分屏：所有活会话合并回单窗全局标签条（默认版面）。
    fn cancel_split(&mut self) {
        if !self.split_on && self.pending_split.is_none() {
            crate::log_info!("分屏: 当前未分屏 ⇒ 取消无动作");
            return;
        }
        self.reset_split_state();
        self.invalidate();
        crate::log_info!("分屏: 取消分屏 ⇒ 合并为单窗");
    }

    fn ctx_state(&self, slot: u8) -> ([crate::fbcon::MenuRow; 3], [u8; 3], usize) {
        use crate::fbcon::{MenuRow, SplitAxis};
        let can_lr = self.can_split_tab(slot as usize, SplitAxis::LeftRight);
        let can_tb = self.can_split_tab(slot as usize, SplitAxis::TopBottom);
        let rows = [
            MenuRow { label: "左右分屏", hint: "Split Right", dim: !can_lr },
            MenuRow { label: "上下分屏", hint: "Split Down", dim: !can_tb },
            MenuRow { label: "取消分屏", hint: "合并", dim: !self.split_on },
        ];
        (rows, [0, 1, 2], 3)
    }

    fn open_ctx(&mut self, slot: u8, ax: u64, ay: u64) {
        self.menu = false;
        self.menu_hover = None;
        self.pop_open = false;
        self.pop_hover = None;
        self.pop_body = false;
        self.ctx_open = true;
        self.ctx_tab = slot;
        self.ctx_ax = ax;
        self.ctx_ay = ay;
        self.ctx_hover = None;
        self.invalidate();
        crate::log_info!("右键菜单: tab 会话{} 打开分屏菜单 x={} y={}", slot, ax, ay);
    }

    /// ADR-777：右键空白 tab 栏/输出会话区弹出会话菜单（列表现算，锚在点击像素处）。
    /// ADR-786：`body=true` 表示从正文内容区打开，菜单末尾追加 复制/粘贴/剪切。
    fn open_pop(&mut self, ax: u64, ay: u64, pane: Option<usize>, body: bool) {
        self.menu = false;
        self.menu_hover = None;
        self.ctx_open = false;
        self.ctx_hover = None;
        self.pop_open = true;
        self.pop_ax = ax;
        self.pop_ay = ay;
        self.pop_hover = None;
        self.pop_body = body;
        if let Some(p) = pane {
            self.focus_pane = p as u8;
            let st = self.panes[p];
            if st.tabs != 0 && session_open(st.active as usize) {
                crate::user::set_active_session(st.active);
            }
            crate::log_info!("右键菜单: 窗格 {} 空白/输出区 打开会话菜单 x={} y={}", p, ax, ay);
        } else {
            crate::log_info!("右键菜单: 空白/输出区 打开会话菜单 x={} y={}", ax, ay);
        }
        self.invalidate();
    }

    /// ADR-777：撤掉会话右键弹框并整块重画底下的标签栏/正文（无 present，由 tick 末尾统一上屏）。
    fn pop_erase(&mut self) {
        #[cfg(feature = "ps2-mouse")]
        self.ptr_erase();
        let (sid, tabs, active, chrome) = self.layout();
        if let Some(rects) = self.tiled_rects(tabs, chrome) {
            let (cc, cr) = self.tiled_frame(sid, tabs, &rects);
            self.caret = None;
            self.caret_at = if cr != 0 { Some((cc, cr)) } else { None };
            self.ptr = None;
            return;
        }
        self.term.clear(&self.frame);
        let rows = self.term.body_rows();
        let (cc, cr) = self.tabbed_frame(false, sid, tabs, active, chrome, rows);
        self.caret = None;
        self.caret_at = if cr != 0 { Some((cc, cr)) } else { None };
        self.ptr = None;
    }

    fn ctx_run(&mut self, slot: u8, row: u8) {
        let (rows, _, n) = self.ctx_state(slot);
        if row as usize >= n || rows[row as usize].dim {
            crate::log_warn!("右键菜单: 行 {} 置灰/越界 ⇒ 不执行", row);
            return;
        }
        match row {
            0 => {
                let _ = self.split_tab(slot as usize, crate::fbcon::SplitAxis::LeftRight);
            }
            1 => {
                let _ = self.split_tab(slot as usize, crate::fbcon::SplitAxis::TopBottom);
            }
            2 => self.cancel_split(),
            _ => {}
        }
    }

    /// ADR-776：分屏分隔线拖动的一拍。左键还按着就按当前指针像素重算该内部结点比例；
    /// 松开或比例真正变化时返回 true，由 `tick` 立刻整帧重画（松手去掉高亮；拖动跟手）。
    #[cfg(feature = "ps2-mouse")]
    fn split_drag_step(&mut self) -> bool {
        let Some(h) = self.split_drag else { return false };
        let (fw, fh, _) = self.frame.geom();
        let (cols, rows) = (fw / crate::fbcon::CELL_W, fh / crate::fbcon::CELL_H);
        if crate::mouse::buttons() & 0x01 == 0 {
            self.split_drag = None;
            let ratio = self.split_tree.nodes.get(h.node as usize).map(|n| n.ratio).unwrap_or(0);
            let first = self.split_tree.handle_of(h.node, cols, rows).map(|x| x.first).unwrap_or(0);
            crate::log_info!(
                "分屏: 拖动结束 节点={} 方向={} first={} ratio={}",
                h.node,
                if matches!(h.axis, crate::fbcon::SplitAxis::LeftRight) { "左右" } else { "上下" },
                first, ratio
            );
            self.invalidate();
            return true;
        }
        let (px, py) = crate::mouse::pos();
        if px < 0 || py < 0 {
            return false;
        }
        if self.split_tree.drag_node(&h, px as u64, py as u64) {
            return true;
        }
        false
    }

    /// 屏幕坐标落在哪个 tab 上（全局条或任一窗格标签条；只认 tab 本体，不认 `+`/`∨`/正文）。
    fn tab_under(&self, x_px: u64, y_px: u64) -> Option<u8> {
        let (_sid, tabs, active, chrome) = self.layout();
        if let Some(rects) = self.tiled_rects(tabs, chrome) {
            for p in 0..crate::serial::SESSIONS {
                let Some(r) = rects[p] else { continue };
                let st = self.panes[p];
                if st.tabs == 0 {
                    continue;
                }
                let n = st.tabs.count_ones() as u64;
                if let Some((pos, _)) = crate::fbcon::pane_tab_hit_off(r, n, self.pane_off[p], x_px, y_px) {
                    if let Some(slot) = Self::nth_tab(st.tabs, pos) {
                        return Some(slot as u8);
                    }
                }
            }
            return None;
        }
        let cols = self.term.dims().0;
        let fb_w = self.frame.geom().0;
        match crate::fbcon::hit_test_scrolled(cols, tabs, x_px, y_px, chrome, active, self.hover, fb_w, self.tab_off) {
            crate::fbcon::Hit::Tab(i) | crate::fbcon::Hit::TabClose(i) => Some(i),
            _ => None,
        }
    }

    /// 右键：tab 本体 → 分屏菜单（ADR-775）；窗格标签栏空白/控件区或输出/会话正文区 →
    /// 会话菜单（ADR-777，锚在点击像素处）。返回是否需要整窗重画。
    fn handle_right_click(&mut self, rx: i32, ry: i32) -> bool {
        if rx < 0 || ry < 0 {
            return false;
        }
        let (x, y) = (rx as u64, ry as u64);
        if let Some(slot) = self.tab_under(x, y) {
            self.open_ctx(slot, x, y);
            return true;
        }
        let (_, tabs, _, chrome) = self.layout();
        if let Some(rects) = self.tiled_rects(tabs, chrome) {
            for p in 0..crate::serial::SESSIONS {
                let Some(r) = rects[p] else { continue };
                let st = self.panes[p];
                if st.tabs == 0 {
                    continue;
                }
                let n = st.tabs.count_ones() as u64;
                if crate::fbcon::pane_menu_spot_off(r, n, self.pane_off[p], x, y) {
                    self.open_pop(x, y, Some(p), false);
                    return true;
                }
            }
            if self.pop_open || self.ctx_open {
                self.pop_open = false;
                self.pop_hover = None;
                self.pop_body = false;
                self.ctx_open = false;
                self.ctx_hover = None;
                self.invalidate();
                crate::log_info!("右键菜单: 点在外面 ⇒ 关");
                return true;
            }
            return false;
        }
        let (fw, fh, _) = self.frame.geom();
        if x < fw && y < fh {
            // ADR-786：右键落在正文内容区 ⇒ 会话菜单末尾追加 复制/粘贴/剪切。
            #[cfg(feature = "wm")]
            let floating = self.float;
            #[cfg(not(feature = "wm"))]
            let floating = false;
            let in_body = !floating
                && self.chrome != crate::fbcon::Chrome::Minimized
                && self.body_cell_at(x, y).is_some();
            self.open_pop(x, y, None, in_body);
            return true;
        }
        if self.pop_open || self.ctx_open {
            self.pop_open = false;
            self.pop_hover = None;
            self.pop_body = false;
            self.ctx_open = false;
            self.ctx_hover = None;
            self.invalidate();
            crate::log_info!("右键菜单: 点在外面 ⇒ 关");
            return true;
        }
        false
    }

    /// 分屏窗格点击（ADR-775/779/780）：tab 本体（切换或关闭；带横向滚动偏移）/
    /// `+` 新建按钮 / 标签栏空白或正文（聚焦该窗格）。`∨` 保持删除，会话菜单走右键入口。
    /// 返回 0=无动作, 1=需要重画, 2=关闭了会话。
    fn pane_click(
        &mut self,
        rects: &[Option<crate::fbcon::WinRect>; crate::serial::SESSIONS],
        x_px: u64,
        y_px: u64,
    ) -> u8 {
        use crate::fbcon::{CELL_H, CELL_W};
        for p in 0..crate::serial::SESSIONS {
            let Some(r) = rects[p] else { continue };
            let st = self.panes[p];
            if st.tabs == 0 {
                continue;
            }
            let x0 = r.x * CELL_W;
            let x1 = (r.x + r.cols) * CELL_W;
            let y0 = r.y * CELL_H;
            let y1 = (r.y + r.rows) * CELL_H;
            if x_px < x0 || x_px >= x1 || y_px < y0 || y_px >= y1 {
                continue;
            }
            let n = st.tabs.count_ones() as u64;
            if let Some((pos, close)) = crate::fbcon::pane_tab_hit_off(r, n, self.pane_off[p], x_px, y_px) {
                let Some(slot) = Self::nth_tab(st.tabs, pos) else { return 0 };
                if close {
                    crate::log_info!("分屏: 窗格 {} 关闭会话 {} ×", p, slot);
                    self.close_session(slot);
                    return 2;
                }
                if session_open(slot) {
                    self.panes[p].active = slot as u8;
                    self.focus_pane = p as u8;
                    crate::user::set_active_session(slot as u8);
                    self.follow_pane_tab(p, r);
                    self.invalidate();
                    crate::log_info!("分屏: 窗格 {} 切到会话 {} tab", p, slot);
                    return 1;
                }
                return 0;
            }
            // ADR-780：窗格标签条 `+` 新建 shell，新会话加入当前焦点窗格。
            if crate::fbcon::pane_plus_hit(r, n, self.pane_off[p], x_px, y_px) {
                self.focus_pane = p as u8;
                if session_open(st.active as usize) {
                    crate::user::set_active_session(st.active);
                }
                crate::log_info!("新建: 分屏窗格 {} 点了 +", p);
                request_spawn();
                return 1;
            }
            // 标签栏空白处或正文：聚焦该窗格（活动 tab 不变）。
            if session_open(st.active as usize)
                && (self.focus_pane != p as u8 || crate::user::active_session() != st.active)
            {
                self.focus_pane = p as u8;
                crate::user::set_active_session(st.active);
                self.invalidate();
                crate::log_info!("分屏: 点击窗格 {} ⇒ 聚焦会话 {}", p, st.active);
                return 1;
            }
            return 0;
        }
        0
    }

    /// 分屏时顶部条不再有会话标签（ADR-771），菜单锚点按 `tabs=0` 算；其余版面按原标签数。
    fn bar_anchor_tabs(&self, tabs: u64, chrome: crate::fbcon::Chrome) -> u64 {
        if self.tiled_rects(tabs, chrome).is_some() { 0 } else { tabs }
    }

    /// ADR-775：分屏几何只由右键建立的布局树决定（默认 `split_on=false` 返回 None ⇒ 单窗
    /// 全局标签条，不再因为开了两个会话就自动平铺）。返回值按**窗格号**索引。
    fn tiled_rects(
        &self,
        _tabs: u64,
        chrome: crate::fbcon::Chrome,
    ) -> Option<[Option<crate::fbcon::WinRect>; crate::serial::SESSIONS]> {
        #[cfg(feature = "wm")]
        let is_float = self.float;
        #[cfg(not(feature = "wm"))]
        let is_float = false;
        if !self.split_on || is_float || chrome != crate::fbcon::Chrome::Normal
            || self.split_tree.leaf_count() < 2
        {
            return None;
        }
        let (fw, fh, _) = self.frame.geom();
        let (cols, rows) = (fw / crate::fbcon::CELL_W, fh / crate::fbcon::CELL_H);
        let rects = self.split_tree.layout_rects(cols, rows);
        let (leaves, n) = self.split_tree.leaves();
        let ok = n >= 2 && (0..n).all(|k| {
            let p = leaves[k] as usize;
            p < crate::serial::SESSIONS && rects[p].is_some()
        });
        if ok { Some(rects) } else { None }
    }

    /// 分屏内容签名：所有存活会话的累计字节/换行数 + 窗格布局树混成一个 u64。
    fn tile_hash(&self, tabs: u64) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for i in 0..crate::serial::SESSIONS {
            if (tabs >> i) & 1 == 0 {
                continue;
            }
            let t = crate::serial::mirror_total_sid(i) as u64;
            let n = crate::serial::mirror_newlines_sid(i) as u64;
            h ^= ((i as u64) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                ^ t.rotate_left(17)
                ^ n.rotate_left(41);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= self.split_hash();
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        h
    }

    /// **可分屏窗格**（ADR-775）：没有独立全局顶栏；每扇窗格自己的标签栏贴顶 38 px，
    /// 标签栏里可并排多个 tab（VS Code 编辑器组），活动 tab 下方是该窗格正文。
    /// ADR-780：`+` 紧跟在本窗格最后一个可见 tab 右边（`∨` 已删）；窗格号索引 `rects`。
    fn tiled_frame(
        &mut self,
        _active_sid: usize,
        _tabs: u64,
        rects: &[Option<crate::fbcon::WinRect>; crate::serial::SESSIONS],
    ) -> (u64, u64) {
        use crate::fbcon::{Term, BODY_LEFT, CELL_H, CELL_W, PANE_BAR_H, PANE_TAB_ROWS};
        self.term.clear(&self.frame);
        self.tile_vp = None;
        let mut caret = (0u64, 0u64);
        for p in 0..crate::serial::SESSIONS {
            let Some(r) = rects[p] else { continue };
            let st = self.panes[p];
            if st.tabs == 0 {
                continue;
            }
            let n = st.tabs.count_ones() as u64;
            let focused = p as u8 == self.focus_pane;
            let active = st.active as usize;
            let mut off = self.pane_off[p];
            if let Some(g) = crate::fbcon::pane_strip_geom_off(r, n, off) {
                off = g.off;
                self.pane_off[p] = off;
            }
            self.term.paint_pane_bar(&self.frame, r);
            let mut bits = st.tabs;
            let mut pos = 0usize;
            while bits != 0 {
                let slot = Self::first_tab(bits).unwrap_or(0);
                bits &= !(1u8 << slot);
                let label = self.session_label(slot);
                self.term.paint_pane_tab_item_off(
                    &self.frame, r, n, off, pos, label, slot == active, focused,
                );
                pos += 1;
            }
            self.term.paint_pane_plus_off(&self.frame, r, n, off);
            self.term.paint_pane_scroll_geom_off(&self.frame, r, n, off);
            let px = r.x * CELL_W;
            let py = r.y * CELL_H;
            let pw = r.cols * CELL_W;
            let bcols = pw.saturating_sub(BODY_LEFT) / CELL_W;
            let brows = r.rows.saturating_sub(PANE_TAB_ROWS);
            if bcols >= 8 && brows > 0 {
                if let Some(b) = Term::at_px(&self.frame, px + BODY_LEFT, py + PANE_BAR_H, bcols, brows) {
                    let (cc, cr) = crate::fbcon::redraw_pane(&b, &self.frame, brows as usize, active);
                    if focused {
                        caret = (cc, cr);
                        self.tile_vp = Some((px + BODY_LEFT, py + PANE_BAR_H, bcols, brows));
                    }
                }
            }
        }
        self.term.paint_tile_dividers(&self.frame, rects);
        self.paints.0 += 1;
        caret
    }

    fn repaint(&mut self) {
        self.sync_sessions();
        // 设置页是整屏模态：终端正文/标签条这一拍一个字都不画（画面归页面）。
        if set_open() {
            self.tick();
            return;
        }
        // 从设置页回来：终端正文铺满整屏，设置页盖过的底部区域必须先刷底。
        if SET_CLOSED.swap(false, Ordering::AcqRel) {
            self.term.clear(&self.frame);
        }
        let rows = self.term.body_rows();
        let (sid, tabs, active, chrome) = self.layout();
        let chrome_changed = self.chrome != self.last_chrome || chrome != self.last_chrome;
        // S6q：**只有内容真的变了才画**。两档判据：
        //   · 换行数变了 / 换会话 / 换标签 ⇒ 整窗重画（正文真的动了）；
        //   · 只有尾部半行在长（换行数没变）⇒ **只重画输入行**（一个键不再拖整屏）；
        //   · 什么都没变 ⇒ 一个字都不写。指针与光标不在这两条判据里。
        let total = crate::serial::mirror_total_sid(sid);
        let nl = crate::serial::mirror_newlines_sid(sid);
        // ADR-786：内容/会话/标签集合**真的**变了 ⇒ 选区作废（视图格坐标不再对应原来的字），
        // 并强制整窗重画把旧高亮擦掉（清 sig.1 走 overlay_dirty 的整屏重画那条路）。
        // 基线用独立的 `seen_content`，不用 `self.sig`：`invalidate()`（右键开菜单/弹框/换版面）
        // 会把 sig 全清成 MAX，拿它比较会把「开菜单」误判成内容变化而清掉选区。
        let csig = (sid as u8, total, tabs);
        let content_changed = csig != self.seen_content;
        if content_changed {
            self.seen_content = csig;
            if self.sel_doc.is_some() || self.sel.is_some() {
                self.drop_sel();
                self.sig.1 = usize::MAX;
            }
        }
        if self.split_on && (self.sel_doc.is_some() || self.sel.is_some() || crate::fbcon::any_sel()) {
            self.drop_sel();
        }
        self.sync_sel();
        // ADR-779：新输出/换会话/换标签集合 ⇒ 回到贴最新行；若刚才在看历史（body_off>0），
        // 这一拍必须整窗重画（增量只画输入行，会把旧的回滚画面留在屏上）。
        // ADR-787：只有内容/会话/标签**真的**变了才回最新；`invalidate()`（右键开菜单/弹框）
        // 把 self.sig 清成 MAX 不算内容变化，否则回滚视图里一开菜单就被拉回底部、复制到错行。
        let mut was_scrolled = self.body_off != 0;
        if content_changed && self.body_off != 0 {
            self.body_off = 0;
            was_scrolled = true;
        }
        // S6t：**版面也进签名**。标签条 ⇄ 浮窗切换时环里的字节一个字没变，不这么写
        // 就要等下一次内容变化才换版面（实测过的那种"点了没反应"）。
        #[cfg(feature = "wm")]
        let lay = self.float;
        #[cfg(not(feature = "wm"))]
        let lay = false;
        // **悬停、面板选中行、面板开没开都不进签名**：它们只影响标签条那一行 / 面板那一块。
        // 进签名就等于"每动一下整屏重画一次"——用户实测的闪烁就是这个。
        // 面板开/关改由 `tick` 的局部绘制（`menu_only` / `menu_erase`）负责。
        let thash = self.tile_hash(tabs);
        let sig = (sid as u8, total, nl as u64, tabs, active, lay, thash, false);
        // S6t：**浮窗里"只改 z 序/桌面"的点击不会动内容签名**，只看 `sig` 的话置顶永远
        // 不生效（实测：点 win0 标题后 base 与 raised 只差 120 个像素=光标与指针，
        // 而点关闭之后差 38610——因为关闭顺带改了内容）。所以把浮窗的脏判定也接进这一格。
        #[cfg(feature = "wm")]
        let need = sig != self.sig || chrome_changed || (self.float && self.wm_pending());
        #[cfg(not(feature = "wm"))]
        let need = sig != self.sig || chrome_changed;
        if need {
            // 先把指针的像素还回去（它盖住的那 77 个像素是上一帧的背景）；
            // 整窗重画也会覆盖它，但**输入行那一路只动一行**——行外的指针必须自己擦。
            self.ptr_erase();
            let tiled_now = self.tiled_rects(tabs, chrome);
            let overlay_dirty = self.menu || self.ctx_open || self.pop_open || self.sig.1 == usize::MAX;
            let incremental = !chrome_changed
                && tiled_now.is_none()
                && !self.last_tiled
                && self.sig.0 == sid as u8
                && self.sig.2 == nl as u64
                && self.sig.1 != usize::MAX
                && self.sig.3 == tabs
                && self.sig.5 == lay
                && self.sig.6 == thash
                && !self.sig.7
                && !was_scrolled
                && !crate::fbcon::any_sel();
            #[cfg(feature = "wm")]
            let (cc, cr) = if self.float {
                self.wm_frame()
            } else {
                // 从浮窗切回来：窗口矩形之外的桌面没人负责，先把旧像素铺掉再画标签条版面。
                // ADR-778：invalidate/弹框重绘也必须整屏清底——不先 clear 的话旧弹框会留在屏上成为残影。
                // ADR-779 起单窗正文铺满整屏，重绘覆盖全部正文行。
                if self.sig.5 || overlay_dirty {
                    self.term.clear(&self.frame);
                    self.desk = (u64::MAX, false, 0);
                }
                if let Some(rects) = tiled_now {
                    self.tiled_frame(sid, tabs, &rects)
                } else {
                    // 从平铺分屏退回单正文：旧窗格标题/正文不在单窗重画范围内，先整屏刷底。
                    if self.last_tiled {
                        self.term.clear(&self.frame);
                    }
                    self.tabbed_frame(incremental, sid, tabs, active, chrome, rows)
                }
            };
            #[cfg(not(feature = "wm"))]
            let (cc, cr) = if let Some(rects) = tiled_now {
                self.tiled_frame(sid, tabs, &rects)
            } else {
                if self.last_tiled || overlay_dirty {
                    self.term.clear(&self.frame);
                }
                self.tabbed_frame(incremental, sid, tabs, active, chrome, rows)
            };
            self.last_tiled = tiled_now.is_some();
            if !self.last_tiled {
                self.tile_vp = None;
            }
            // ADR-776：拖动分隔线期间在边界叠画 3px 高亮（用树里最新 first 重算）。
            if self.last_tiled {
                if let Some(h) = self.split_drag {
                    let (fw, fh, _) = self.frame.geom();
                    let (cols, rows) = (fw / crate::fbcon::CELL_W, fh / crate::fbcon::CELL_H);
                    if let Some(cur) = self.split_tree.handle_of(h.node, cols, rows) {
                        self.term.paint_split_highlight(&self.frame, &cur);
                    }
                }
            }
            if self.menu {
                let (rows, _, nrows) = self.menu_state();
                if self.last_tiled {
                    self.term.menu_panel_tiled(&self.frame, &rows[..nrows], self.menu_hover, self.menu_anchor, self.menu_anchor_y);
                } else {
                    self.term.menu_panel(&self.frame, tabs, &rows[..nrows], self.menu_hover);
                }
            }
            if self.ctx_open {
                let (rows, _, nrows) = self.ctx_state(self.ctx_tab);
                self.term.ctx_menu_panel(&self.frame, &rows[..nrows], self.ctx_hover, self.ctx_ax, self.ctx_ay);
            }
            if self.pop_open {
                let (rows, _, nrows) = self.menu_state();
                self.term.ctx_menu_panel(&self.frame, &rows[..nrows], self.pop_hover, self.pop_ax, self.pop_ay);
            }
            self.sig = sig;
            // 本拍已经按最新会话位图重画过标签条（整窗/浮窗都会画），
            // 记下它，免得紧随其后的 tick() 再因 open_mask 不一致整条重画一次。
            self.open_mask = (0..crate::serial::SESSIONS)
                .filter(|i| session_open(*i))
                .fold(0u8, |m, i| m | (1u8 << i));
            self.last_chrome = chrome;
            // 画过的像素一律作废：光标靠下一相重画，指针靠下面 `ptr_track` 重画。
            self.caret = None;
            self.caret_at = if cr != 0 { Some((cc, cr)) } else { None };
            if incremental {
                self.paints.3 += 1;
            } else {
                self.paints.0 += 1;
            }
        }
        self.tick();
    }

    /// **一次节拍**（S6u）：指针、光标眨眼、点击拾取。这三样都不需要读内容签名——
    /// `mirror_newlines_sid` 每次要扫完整段环（最多 8 KiB），拿它当指针的节拍就是
    /// 用约 140 ms 的代价换约 16 ms 的观感。用户说的"鼠标移动卡顿"就是这个数。
    /// 把 `closed[]` 与任务表对齐（单一事实来源）。**repaint 开头也要调**：
    /// 签名是在 repaint 开头算的，只在 tick 里对齐的话，关掉标签那一拍签名还以为
    /// 两个都开着 ⇒ 不重画 ⇒ 旧标签/旧悬停底留在屏上（实测）。
    fn sync_sessions(&mut self) {
        for i in 0..crate::serial::SESSIONS {
            self.closed[i] = !session_open(i);
        }
        self.sync_panes();
    }

    fn tick(&mut self) {
        self.sync_sessions();
        // 设置页模态：只走页面自己的路径；终端内容与光标/悬停全部停摆。
        if set_open() {
            // ADR-781：设置页期间滚轮当场丢掉，不让它攒到关页后补跳一段。
            #[cfg(feature = "ps2-mouse")]
            {
                let _ = crate::mouse::take_wheel();
            }
            self.settings_tick();
            if set_open() {
                self.frame.present();
                return;
            }
            // 设置页在这一拍刚被关掉（Esc/×/保存/放弃）：不要把旧设置页再 present 一帧，
            // 立刻整窗重画终端；repaint 末尾的 tick() 会把新画面一次上屏。
            self.repaint();
            return;
        }
        // 会话开关状态变了 ⇒ **整条标签栏重画**（标签数变了，`+`/`∨` 的位置也跟着变），
        // 面板开着时连面板一起重画（列表要实时反映"哪一页关了"）。
        let st = (0..crate::serial::SESSIONS).filter(|i| session_open(*i)).fold(0u8, |m, i| m | (1u8 << i));
        if st != self.open_mask {
            self.open_mask = st;
            // 会话开/关位图变化会同时改变标签条布局与正文（关的是活动页时要换页）。
            // 不能只刷标签条再等最多 7 拍才整窗重画：那会露出“标签已没了、正文还是旧页”
            // 的中间帧（关闭会话时可见闪烁）。直接整窗 repaint，只 present 一次。
            ensure_active_open();
            self.follow_all_tabs();
            self.repaint();
            return;
        }
        // #58：面板开着 ⇒ **键盘归面板**（模态）：方向键移动、Enter 执行、Esc 关闭。
        // 捕获开关每拍同步一次（原子写）：面板关着时 Enter 仍由 shell 取，语义不变。
        #[cfg(feature = "ps2-kbd")]
        {
            let menu_modal = self.menu || self.pop_open;
            crate::kbd::set_ui_capture(menu_modal);
            // ADR-786：面板没开时 Ctrl+C/V/X 归终端 UI（有选区复制/剪切、Ctrl+V 粘贴）；
            // 无选区 Ctrl+C/X 由 `shortcut_key` 原样送回控制台环，shell 语义不变。
            crate::kbd::set_shortcut_capture(!menu_modal);
            let mut sel_repaint = false;
            if menu_modal {
                self.menu_keys();
            } else {
                // ADR-789：面板关着时方向键归控制台行编辑（shell 历史）：把 UI 槽里的
                // 上/下（0x80/0x81）翻成 `ESC [ A/B` 注入字符环。其余 UI 键没有别的
                // 用主，取走丢掉，否则会在下一次开面板时补跳一格。
                if let Some(k) = crate::kbd::take_ui_key() {
                    if !crate::kbd::inject_arrow(k) {
                        crate::log_info!("键盘: 方向键注入失败 ring_full=1");
                    }
                }
                if let Some(k) = crate::kbd::take_shortcut() {
                    sel_repaint = self.shortcut_key(k);
                }
            }
            // ADR-786：粘贴泵（剪贴板大于键盘环容量时分拍续喂）。
            self.paste_pump();
            if sel_repaint {
                self.invalidate();
                self.repaint();
                return;
            }
        }
        // 键盘在菜单里选了“设置”：趁还没进入指针/悬停绘制前就切到设置页路径，
        // 否则同一拍后面的 bar_only/bar_hover 会把终端标签条画到设置页上。
        if set_open() {
            self.settings_tick();
            if set_open() {
                self.frame.present();
                return;
            }
            self.repaint();
            return;
        }
        // ADR-776：分隔线拖动优先于悬停/点击/右键；按住期间每拍按指针更新比例。
        #[cfg(feature = "ps2-mouse")]
        {
            if self.split_drag_step() {
                self.repaint();
                return;
            }
            if self.split_drag.is_some() {
                self.ptr_track();
                self.frame.present();
                return;
            }
            // ADR-778：滚动条拖动优先于悬停/点击；按住期间按指针更新偏移并整条重画。
            if self.tab_scroll_drag.is_some() {
                if self.scroll_drag_step() {
                    self.ptr_track();
                    self.frame.present();
                    return;
                }
            }
            // ADR-779：正文竖向滚动条拖动同样每拍轮询（拖动期间直接整窗重画正文并上屏）。
            if self.body_drag.is_some() {
                if self.body_drag_step() {
                    self.ptr_track();
                    self.frame.present();
                    return;
                }
            }
            // ADR-786：正文选区的左键拖动同样每拍轮询（按住期间更新焦点；松开收尾）。
            if self.sel_anchor.is_some() {
                if self.sel_drag_step() {
                    self.ptr_track();
                    self.frame.present();
                    return;
                }
            }
            // ADR-781：滚轮滚动（非拖动期间即时生效；单窗正文回看/回最新）。
            if self.wheel_step() {
                self.ptr_track();
                self.frame.present();
                return;
            }
        }
        // ADR-775：右键 tab 打开分屏菜单（只对 tab 生效；只重画不改布局的其它区域）。
        #[cfg(feature = "ps2-mouse")]
        if let Some((rx, ry)) = crate::mouse::take_right_click() {
            if self.handle_right_click(rx, ry) {
                self.repaint();
                return;
            }
        }
        // #58：每拍算一次"指针停在哪一个标签上"。
        // **只在有鼠标的档里**：`s6d` 那类无 `ps2-mouse` 的构建没有 `crate::mouse`。
        #[cfg(feature = "ps2-mouse")]
        {
            let (cols, _rows) = self.term.dims();
            let (px, py) = crate::mouse::pos();
            let (_, tabs, active, chrome) = self.layout();
            let fb_w = self.frame.geom().0;
            let fh = self.frame.geom().1;
            let tiled_hover = self.tiled_rects(tabs, chrome);
            let btabs = self.bar_anchor_tabs(tabs, chrome);
            let moved = (px, py) != self.last_ptr;
            self.last_ptr = (px, py);
            if self.pop_open {
                // ADR-777：会话右键弹框模态：只更新菜单行悬停，底下的标签条/正文不局部重画。
                let nrows = self.menu_state().2 as u64;
                let mh = crate::fbcon::ctx_menu_hit(
                    fb_w / crate::fbcon::CELL_W, fh, px as u64, py as u64,
                    self.pop_ax, self.pop_ay, nrows,
                );
                if mh != self.pop_hover {
                    self.ptr_erase();
                    let old_h = self.pop_hover;
                    self.pop_hover = mh;
                    let (rows, _, n) = self.menu_state();
                    // ADR-778：只重画悬停变化的两行，不整块重画面板（外框圆角按采样底色混合）。
                    if let Some(prev) = old_h {
                        if (prev as usize) < n {
                            self.term.ctx_menu_row_at(&self.frame, &rows[..n], prev, None, self.pop_ax, self.pop_ay);
                        }
                    }
                    if let Some(cur) = mh {
                        if (cur as usize) < n {
                            self.term.ctx_menu_row_at(&self.frame, &rows[..n], cur, Some(cur), self.pop_ax, self.pop_ay);
                        }
                    }
                    self.ptr = None;
                }
            } else if self.ctx_open {
                // 右键菜单模态：只更新菜单行悬停，底下的标签条/正文不局部重画。
                let nrows = self.ctx_state(self.ctx_tab).2 as u64;
                let mh = crate::fbcon::ctx_menu_hit(
                    fb_w / crate::fbcon::CELL_W, fh, px as u64, py as u64,
                    self.ctx_ax, self.ctx_ay, nrows,
                );
                if mh != self.ctx_hover {
                    self.ptr_erase();
                    let old_h = self.ctx_hover;
                    self.ctx_hover = mh;
                    let (rows, _, n) = self.ctx_state(self.ctx_tab);
                    // ADR-778：只重画悬停变化的两行，不整块重画面板（保住外框圆角的底像素采样）。
                    if let Some(prev) = old_h {
                        if (prev as usize) < n {
                            self.term.ctx_menu_row_at(&self.frame, &rows[..n], prev, None, self.ctx_ax, self.ctx_ay);
                        }
                    }
                    if let Some(cur) = mh {
                        if (cur as usize) < n {
                            self.term.ctx_menu_row_at(&self.frame, &rows[..n], cur, Some(cur), self.ctx_ax, self.ctx_ay);
                        }
                    }
                    self.ptr = None;
                }
            } else {
                let hit = if tiled_hover.is_some() {
                    crate::fbcon::Hit::Body
                } else {
                    crate::fbcon::hit_test_scrolled(cols, btabs, px as u64, py as u64, chrome, active, self.hover, fb_w, self.tab_off)
                };
                let hv = if tiled_hover.is_some() {
                    None
                } else {
                    match hit {
                        crate::fbcon::Hit::Tab(i) | crate::fbcon::Hit::TabClose(i) => Some(i),
                        _ => None,
                    }
                };
                if hv != self.hover {
                    let prev = self.hover;
                    self.hover = hv;
                    crate::log_info!("版面: 悬停={:?}", hv);
                    if tiled_hover.is_none() {
                        self.bar_hover(prev, hv);
                    }
                }
                // ADR-780：`hit_test_scrolled` 的 `+` 返回 Hit::NewTab ⇒ ctrl_of=0（悬停底色）。
                if tiled_hover.is_none() {
                    let cid = crate::fbcon::ctrl_of(hit);
                    if cid != self.ctrl_hover {
                        self.ctrl_hover = cid;
                        self.bar_only(active);
                    }
                }
                // S17b: x square only when pointer is ON the x
                let chv = if tiled_hover.is_some() {
                    None
                } else {
                    match hit { crate::fbcon::Hit::TabClose(i) => Some(i), _ => None }
                };
                if chv != self.close_hover {
                    self.close_hover = chv;
                    self.bar_only(active);
                }
                // #58：面板开着时，悬停落在面板的哪一行（面板盖住标签条以下，所以分开算）。
                if self.menu && moved {
                    let nrows = self.menu_state().2;
                    let mh = if tiled_hover.is_some() {
                        let tcols = fb_w / crate::fbcon::CELL_W;
                        crate::fbcon::tiled_menu_hit(tcols, nrows as u64, px as u64, py as u64, self.menu_anchor, self.menu_anchor_y)
                    } else {
                        crate::fbcon::menu_hit(cols, btabs, nrows as u64, px as u64, py as u64)
                    };
                    if mh != self.menu_hover {
                        let prev = self.menu_hover;
                        self.menu_hover = mh;
                        self.menu_rows(prev, mh);
                    }
                }
            }
        }
        {
            // **首次观察即视为已读**：开机会话自己的横幅不该变成"未读圆点"
            // （实测：不这么做 tab1 从开机起就有一个 36 像素的点）。
            let (_, tabs, active, chrome) = self.layout();
            if !self.seen_init {
                for i in 0..crate::serial::SESSIONS {
                    self.seen[i] = crate::serial::mirror_total_sid(i);
                }
                self.seen_init = true;
            }
            if self.tiled_rects(tabs, chrome).is_some() {
                // 平铺分屏里所有窗格都看得见 ⇒ 不算未读，避免标签条上出现多余的小圆点。
                for i in 0..crate::serial::SESSIONS {
                    if (tabs >> i) & 1 == 1 {
                        self.seen[i] = crate::serial::mirror_total_sid(i);
                    }
                }
            } else {
                let a = active as usize;
                if a < crate::serial::SESSIONS {
                    self.seen[a] = crate::serial::mirror_total_sid(a);
                }
            }
        }
        let n = FRAMES.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        // 眨眼：每 32 拍翻一次 ⇒ 约 0.5 s 亮／0.5 s 灭，与拆出来之前同速（原来是每 4 个
        // 约 140 ms 的轮次）。
        let on = (n / 32) % 2 == 0;
        // 光标：只翻那一格的三行半格宽（24 个像素），不再为一次眨眼重写整屏。
        let tile_vp = self.tile_vp;
        // ADR-786：选区高亮在场时不闪光标（否则光标/擦除会把蓝底戳一块洞）；进入选区时擦掉已在屏上的光标。
        if crate::fbcon::any_sel() {
            if let Some((c, r)) = self.caret {
                if let Some((ox, oy, vc, vr)) = tile_vp {
                    if let Some(vt) = crate::fbcon::Term::at_px(&self.frame, ox, oy, vc, vr) {
                        vt.caret_erase(&self.frame, c, r);
                    }
                } else {
                    self.term.caret_erase(&self.frame, c, r);
                }
                self.caret = None;
                self.paints.2 += 1;
            }
        } else {
        match (on, self.caret, self.caret_at) {
            (true, None, Some((c, r))) => {
                if let Some((ox, oy, vc, vr)) = tile_vp {
                    if let Some(vt) = crate::fbcon::Term::at_px(&self.frame, ox, oy, vc, vr) {
                        vt.caret(&self.frame, c, r);
                    }
                } else {
                    self.term.caret(&self.frame, c, r);
                }
                self.caret = Some((c, r));
                self.paints.2 += 1;
            }
            (false, Some((c, r)), _) => {
                if let Some((ox, oy, vc, vr)) = tile_vp {
                    if let Some(vt) = crate::fbcon::Term::at_px(&self.frame, ox, oy, vc, vr) {
                        vt.caret_erase(&self.frame, c, r);
                    }
                } else {
                    self.term.caret_erase(&self.frame, c, r);
                }
                self.caret = None;
                self.paints.2 += 1;
            }
            _ => {}
        }
        }
        // #57：拖动**必须在这里轮询**——点击事件只在按下沿发一次，
        // 按住期间的中间帧只有"按键还按着"这一格可读。
        #[cfg(feature = "wm")]
        self.drag_step();
        // 指针：位置变了才擦旧画新（保存/恢复 77 个背景像素）。
        #[cfg(feature = "ps2-mouse")]
        {
            self.ptr_track();
            // 点击的**打印在任务上下文**：`repaint` 只从两个等待循环里调，ISR 走不到这里。
            // 放在这里而不是只放常驻循环：**等待期也会点**（实测：只在 park 里取，
            // 等待期那几下点击就永远读不到）。
            if let Some((cx, cy)) = crate::mouse::take_click() {
                // ADR-777：空白/输出区弹出的会话菜单开着时，这一击归菜单（点行执行/点外面关）。
                if self.pop_open {
                    let (fw, fh, _) = self.frame.geom();
                    let nrows = self.menu_state().2 as u64;
                    let row = crate::fbcon::ctx_menu_hit(
                        fw / crate::fbcon::CELL_W, fh, cx as u64, cy as u64,
                        self.pop_ax, self.pop_ay, nrows,
                    );
                    self.pop_open = false;
                    self.pop_hover = None;
                    self.pop_erase();
                    if let Some(r) = row {
                        crate::log_info!("会话菜单: 点击 x={} y={} 行={}", cx, cy, r);
                        let need = self.menu_run(r);
                        self.pop_body = false;
                        if set_open() {
                            self.settings_tick();
                        } else if need {
                            // ADR-786：剪切清掉选区后，把高亮擦掉的那一块重画回最新。
                            self.sync_sel();
                            self.pop_erase();
                        }
                    } else {
                        self.pop_body = false;
                        crate::log_info!("会话菜单: 点在外面 ⇒ 关");
                    }
                    self.frame.present();
                    return;
                }
                // ADR-775：tab 右键菜单开着时，这一击归菜单（点行执行/点外面关）。
                if self.ctx_open {
                    let (fw, fh, _) = self.frame.geom();
                    let row = crate::fbcon::ctx_menu_hit(
                        fw / crate::fbcon::CELL_W, fh, cx as u64, cy as u64,
                        self.ctx_ax, self.ctx_ay, 3,
                    );
                    let slot = self.ctx_tab;
                    self.ctx_open = false;
                    self.ctx_hover = None;
                    if let Some(r) = row {
                        crate::log_info!("右键菜单: 点击 x={} y={} 行={}", cx, cy, r);
                        self.ctx_run(slot, r);
                    } else {
                        crate::log_info!("右键菜单: 点在外面 ⇒ 关");
                    }
                    self.invalidate();
                    self.repaint();
                    return;
                }
                // #58：面板开着时这一击归面板——点行执行、点外面只关。
                // **消费掉就不再往下走**：否则关面板的那一下会顺手点到正文/标签。
                // 先算标签条层面的命中：面板开着时要用它判断"点在外面"落在了什么上。
                let (_, tabs, _, chrome) = self.layout();
                let tiled_click = self.tiled_rects(tabs, chrome);
                let btabs = if tiled_click.is_some() { 0 } else { tabs };
                let fb_w = self.frame.geom().0;
                let hit_bar = if tiled_click.is_some() {
                    crate::fbcon::Hit::Body
                } else {
                    crate::fbcon::hit_test_scrolled(
                        self.term.dims().0, btabs, cx as u64, cy as u64, chrome,
                        crate::user::active_session() as u64, self.hover, fb_w, self.tab_off)
                };
                if self.menu {
                    let row = if tiled_click.is_some() {
                        let tcols = fb_w / crate::fbcon::CELL_W;
                        crate::fbcon::tiled_menu_hit(
                            tcols, self.menu_state().2 as u64, cx as u64, cy as u64,
                            self.menu_anchor, self.menu_anchor_y)
                    } else {
                        crate::fbcon::menu_hit(
                            self.term.dims().0, btabs, self.menu_state().2 as u64, cx as u64, cy as u64)
                    };
                    if let Some(r) = row {
                        self.menu = false;
                        self.menu_hover = None;
                        self.menu_erase();
                        let need = self.menu_run(r);
                        // 点“设置”后同一拍就把整页结果上屏，避免旧终端画面再留一拍。
                        if set_open() {
                            self.settings_tick();
                        } else if need {
                            self.sync_sel();
                            self.menu_erase();
                        }
                        self.frame.present();
                        return;
                    }
                    // `∨` 自己：只负责"关"，不再往下派发（否则同一次点击会关掉又立刻打开，
                    // 看起来像没反应）。下一次点它时面板已关 ⇒ 走 `Hit::Layout` 打开。
                    if matches!(hit_bar, crate::fbcon::Hit::Layout) {
                        self.menu = false;
                        self.menu_hover = None;
                        self.menu_erase();
                        crate::log_info!("菜单: 点 ∨ ⇒ 关");
                        return;
                    }
                    // **点在外面**：先关，然后把这一击**继续派发**下去（用户裁决：
                    // 关面板不该吃掉这一击）。
                    self.menu = false;
                    self.menu_hover = None;
                    self.menu_erase();
                    crate::log_info!("菜单: 点在外面 ⇒ 关，并继续派发");
                }
                // ADR-779：正文右缘竖向滚动条命中优先于正文/表头点击。
                if cx >= 0 && cy >= 0 {
                    if let Some((bar, grab)) = self.body_scroll_at(cx as u64, cy as u64) {
                        #[cfg(feature = "ps2-mouse")]
                        self.ptr_erase();
                        self.body_drag = Some(grab);
                        self.body_drag_apply(cy);
                        crate::log_info!(
                            "正文滚动: 开始拖动 x={} y={} thumb={} h={}",
                            cx, cy, bar.thumb_y, bar.thumb_h
                        );
                        self.frame.present();
                        return;
                    }
                }
                // ADR-778：标签横向滚动条命中优先于 tab/窗格点击（底边 3px 同时压在 tab 矩形里）。
                if cx >= 0 && cy >= 0 {
                    if let Some((target, bar)) = self.scroll_bar_at(cx as u64, cy as u64) {
                        let grab = if cx as u64 >= bar.thumb_x && (cx as u64) < bar.thumb_x + bar.thumb_w {
                            cx as u64 - bar.thumb_x
                        } else {
                            bar.thumb_w / 2
                        };
                        self.tab_scroll_drag = Some((target, grab));
                        self.scroll_drag_apply(cx);
                        crate::log_info!("标签滚动: 开始拖动 目标={} x={} thumb={} w={}", target, cx, bar.thumb_x, bar.thumb_w);
                        self.frame.present();
                        return;
                    }
                }
                // ADR-776：分屏分隔线优先于窗格 tab/正文命中；按下时记住句柄，
                // 按住期间由 split_drag_step 每拍更新 ratio，松开结束。
                if tiled_click.is_some() && cx >= 0 && cy >= 0 {
                    let (fw, fh, _) = self.frame.geom();
                    let tcols = fw / crate::fbcon::CELL_W;
                    let trows = fh / crate::fbcon::CELL_H;
                    if let Some(h) = self.split_tree.divider_at(tcols, trows, cx as u64, cy as u64) {
                        self.split_drag = Some(h);
                        self.ctx_open = false;
                        self.ctx_hover = None;
                        crate::log_info!(
                            "分屏: 开始拖动分隔线 节点={} 方向={} first={}",
                            h.node,
                            if matches!(h.axis, crate::fbcon::SplitAxis::LeftRight) { "左右" } else { "上下" },
                            h.first
                        );
                        self.repaint();
                        return;
                    }
                }
                // ADR-786：单窗正文左键 = 文字选区（单击起锚/双击整行/三击全选；按住拖动扩选）。
                #[cfg(feature = "ps2-mouse")]
                {
                    #[cfg(feature = "wm")]
                    let floating = self.float;
                    #[cfg(not(feature = "wm"))]
                    let floating = false;
                    if tiled_click.is_none()
                        && !floating
                        && cx >= 0
                        && cy >= 0
                        && self.chrome != crate::fbcon::Chrome::Minimized
                    {
                        if let Some((row, col)) = self.body_cell_at(cx as u64, cy as u64) {
                            self.sel_press(row, col, n);
                            self.redraw_body_scrolled();
                            self.ptr_track();
                            self.frame.present();
                            return;
                        }
                    }
                }
                // S6t：**版面决定点击归谁**。默认是标签条版面 ⇒ 走 `hit_test` 与那套窗口动作；
                // 浮窗版面才走 `wm_click`（旧代码在 wm 档无条件走 wm_click，把标签条的动作全废了）。
                #[cfg(feature = "wm")]
                let float = self.float;
                #[cfg(not(feature = "wm"))]
                let float = false;
                // 注意 cfg 加在**调用语句**上：`float` 在两个档都存在（非 wm 档恒 false），
                // 但 `wm_click` 这个方法只在 wm 档有——不加就是 b721070 那个 cfg 洞的形状。
                #[cfg(feature = "wm")]
                let on_win = float && self.wm_click(cx, cy);
                #[cfg(not(feature = "wm"))]
                let on_win = false;
                let hit = if on_win { crate::fbcon::Hit::Body } else { hit_bar };
                crate::log_info!("mouse: 点击 x={} y={} 命中={}", cx, cy, hit.name());
                // ADR-775：分屏窗格点击（tab / 关闭 × / 控件 / 正文聚焦）走窗格自己的命中。
                if !on_win {
                    if let Some(rects) = tiled_click {
                        let changed = self.pane_click(&rects, cx as u64, cy as u64);
                        if changed == 1 {
                            self.repaint();
                            return;
                        }
                    }
                }
                // S6q 补记二：三个窗口按钮**有动作了**——但各自的口径要写清楚：
                //   · `-` 最小化：正文整块收起（只留标签栏），再点一次恢复；
                //   · `□` 最大化：收起标签栏、正文从第 0 行开始（多一行），再点一次恢复；
                //   · `×` 关闭窗口：关掉那个会话，最后一个也关掉才停机（S6q 补记三裁决）。
                // 三态互斥且都可逆，所以"点错了"能点回来——不可逆的只有关闭。
                // S6t：这一套动作在**没被窗口收下**的点击上生效（浮窗里点窗口自带另一套动作）。
                if !on_win && tiled_click.is_none() {
                    match hit {
                        crate::fbcon::Hit::Min => {
                            // 最小化时点标签就能恢复：标签栏一直画着，用户不会被困住。
                            self.chrome = if self.chrome == crate::fbcon::Chrome::Minimized {
                                crate::fbcon::Chrome::Normal
                            } else {
                                crate::fbcon::Chrome::Minimized
                            };
                            crate::log_info!("窗口: 最小化={}", self.chrome == crate::fbcon::Chrome::Minimized);
                        }
                        crate::fbcon::Hit::Max => {
                            self.chrome = if self.chrome == crate::fbcon::Chrome::Maximized {
                                crate::fbcon::Chrome::Normal
                            } else {
                                crate::fbcon::Chrome::Maximized
                            };
                            crate::log_info!("窗口: 最大化={}", self.chrome == crate::fbcon::Chrome::Maximized);
                        }
                        crate::fbcon::Hit::Close => {
                            crate::log_info!("窗口: 关闭 ⇒ 系统停机");
                            crate::exit::finish(crate::exit::Code::Success);
                        }
                        // S6q 补记三：**每个窗口条目**自己的 `-` 与 `×`。
                        crate::fbcon::Hit::TabClose(i) => {
                            self.close_session(i as usize);
                        }
                        // S6t：标签条上的 `∨` **有动作了**——切换版面（标签条 ⇄ 浮窗）。
                        // 非 `wm` 档没有浮窗可切，只如实报读数，不假装切了。
                        crate::fbcon::Hit::NewTab => {
                            // `+` = 新建一个**全新的** shell（发进程级请求，spawn 在 park 里做）。
                            crate::log_info!("新建: 点了 +");
                            request_spawn();
                        }
                        crate::fbcon::Hit::Layout => {
                            // #58：`∨` 现在是**下拉**（参考图的语义）；浮窗版面搬进面板第 3 行。
                            // 开/关都只动面板那一块（不进签名 ⇒ 不整窗重画，否则会闪）。
                            self.menu = !self.menu;
                            self.menu_hover = None;
                            self.pop_body = false;
                            if self.menu {
                                // S13：先把指针 restore 回来，再用面板覆上；否则指针挪走时把
                                // 面板前的旧底（黑底）贴回来 ⇒ 面板上一块被黑色盖住。
                                #[cfg(feature = "ps2-mouse")]
                                self.ptr_erase();
                                let (rows, _, nrows) = self.menu_state();
                                let open = (0..crate::serial::SESSIONS)
                                    .filter(|i| !self.closed[*i]).fold(0u64, |m, i| m | (1u64 << i));
                                self.term.menu_panel(&self.frame, open, &rows[..nrows], None);
                            } else {
                                // 点 ∨ 收起 ⇒ 也要把面板撤掉（否则面板一直留在屏上）。
                                self.menu_erase();
                            }
                            crate::log_info!("菜单: 开={}", self.menu);
                        }
                        _ => {}
                    }
                    // S6p：点在标签上就**切会话**；关闭符只记读数（0 号是 init，不能关）
                    #[cfg(feature = "handles")]
                    match hit {
                        crate::fbcon::Hit::Tab(i) => {
                            // 最小化时点标签 = 恢复正文（否则正文收着、用户只剩一个看不清的条）。
                            if self.chrome == crate::fbcon::Chrome::Minimized {
                                self.chrome = crate::fbcon::Chrome::Normal;
                                crate::log_info!("窗口: 最小化=false（点标签恢复）");
                            }
                            crate::user::set_active_session(i);
                            let open = (0..crate::serial::SESSIONS)
                                .filter(|k| !self.closed[*k])
                                .fold(0u64, |m, k| m | (1u64 << k));
                            self.follow_single_tab(open, i as u64);
                            crate::log_info!("multisession: 切到会话 {}", i);
                        }
                        _ => {}
                    }
                }
                // 点击关闭了会话（标签 × 或浮窗 ×）：会话位图变了就立即整窗重画一次，
                // 不在 tick 末尾先把旧帧 present 出去，也不等下一拍 bar_only 留下中间帧。
                let st_now = (0..crate::serial::SESSIONS)
                    .filter(|i| session_open(*i))
                    .fold(0u8, |m, i| m | (1u8 << i));
                if st_now != self.open_mask && st_now != 0 {
                    ensure_active_open();
                    self.follow_all_tabs();
                    self.sig = (u8::MAX, usize::MAX, u64::MAX, 0, 0, false, u64::MAX, false);
                    self.repaint();
                    return;
                }
                // st_now == 0：最后一枚已关，request_spawn 已在上面排队；保持旧帧，
                // 等 park 下一拍起好新会话后一次整窗重画（不先清空屏再画新页）。
            }
            // S6q：**不再每 8 帧打一行统计**。那一行日志本身就会让正文整窗重画一次
            // （每秒一次、约 94 万次 UC 写）⇒ 用户看到的"鼠标一直在闪"有一半是它造成的。
            // 读数改在收工那一刻报一次（`鼠标收工` 行），判据仍可复算。
            if n % 256 == 0 {
                // S6q：三本账——正文整画 / 指针重画 / 光标翻转各做了多少次。
                // 判据用它们证明"指针不再跟着整屏重画"（全画数应远小于帧数）。
                crate::log_info!(
                    "fbcon-live: 帧={} 整画={} 指针={} 光标={} 行画={}",
                    n, self.paints.0, self.paints.1, self.paints.2, self.paints.3
                );
            }
        }
        // S9k：双缓冲一次上屏。本 tick 内所有绘制（条/正文/面板/指针）都先落在离屏
        // buffer，这里整帧搬一次 ⇒ 显示器不会抓到"画了一半"的中间帧（闪烁根治）。
        self.frame.present();
    }

    /// **标签条版面**的重画（S6t 起的默认版面，与参考截图同构）：
    /// 换行数变了 ⇒ 整窗重画；只有尾部半行在长 ⇒ 只重画输入行。
    /// 浮窗版面（`self.float`）不走这里，它有自己的矩形重画。
    fn tabbed_frame(
        &self,
        incremental: bool,
        sid: usize,
        tabs: u64,
        active: u64,
        chrome: crate::fbcon::Chrome,
        rows: usize,
    ) -> (u64, u64) {
        // S9l：tabs==0（最后一个标签关掉）必须走整窗重画清空正文；增量路径只画输入行，
        // 会留下已死会话的旧内容（用户实测"tab 删了内容还在"）。
        if incremental && tabs != 0 && self.body_off == 0 && !crate::fbcon::any_sel() {
            crate::fbcon::redraw_input(&self.term, &self.frame, rows, sid, chrome)
        } else {
            let (_, cc, cr) = crate::fbcon::redraw_window_off(
                &self.term, &self.frame, rows, sid, tabs, active, chrome,
                self.hover, self.unread_mask(active), self.ctrl_hover, self.close_hover,
                self.tab_off, self.body_off);
            (cc, cr)
        }
    }

    /// **只重画一扇窗的矩形**（S6r）：标题栏一行 + 正文整块（每行补空格 ⇒ 矩形内是自足的）。
    /// 返回聚焦窗口的光标 `(列, 行)`（屏幕绝对行），非聚焦窗口返回 `(0,0)`。
    #[cfg(feature = "wm")]
    fn paint_win(&mut self, i: usize) -> (u64, u64) {
        use crate::fbcon::Term;
        let w = self.wins[i];
        let focused = crate::user::active_session() as usize == i;
        if let Some(t) = Term::at(&self.frame, w.x, w.y, w.cols, 1) {
            let title = if i == 0 { "Aurora shell" } else { "shell 1" };
            t.paint_title(&self.frame, title, focused);
        }
        let mut caret = (0u64, 0u64);
        if let Some(b) = w.body() {
            if let Some(t) = Term::at(&self.frame, b.x, b.y, b.cols, b.rows) {
                if self.mins[i] {
                    for r in 0..b.rows {
                        t.print_line(&self.frame, r, "");
                    }
                } else {
                    let (_, cc, cr) = crate::fbcon::redraw_window(
                        &t, &self.frame, b.rows as usize, i, 0, 0, crate::fbcon::Chrome::Floating,
                        None, 0, crate::fbcon::CTRL_NONE, None, 0);
                    if focused && cr != 0 {
                        caret = (cc, b.y + cr);
                    }
                }
            }
        }
        self.sigw[i] = (crate::serial::mirror_total_sid(i), crate::serial::mirror_newlines_sid(i));
        self.paints.0 += 1;
        caret
    }

    /// #57：拖动的一拍。键还按着就把窗口挪到"指针格 - 抓取差"（夹在屏幕内）；
    /// 松开就结束。每次挪动把旧矩形记进 `old_rects`，由 `wm_frame` 负责铺回桌面。
    #[cfg(feature = "wm")]
    fn drag_step(&mut self) {
        let Some((i, gx, gy)) = self.drag else { return };
        if crate::mouse::buttons() & 0x01 == 0 {
            self.drag = None;
            crate::log_info!(
                "wm: 拖动结束 窗口={} 位置=({},{})",
                i, self.wins[i].x, self.wins[i].y
            );
            return;
        }
        let (px, py) = crate::mouse::pos();
        let (cols, rows) = self.term.dims();
        let w = self.wins[i];
        let nx = (px as u64 / crate::fbcon::CELL_W)
            .saturating_sub(gx)
            .min(cols.saturating_sub(w.cols));
        let ny = (py as u64 / crate::fbcon::CELL_H)
            .saturating_sub(gy)
            .min(rows.saturating_sub(w.rows));
        if (nx, ny) == (w.x, w.y) {
            return;
        }
        // **累积并集，不能只存最后一次**：`drag_step` 每拍跑、`repaint` 每 8 拍一次，
        // 只存一个格子的话中间那几次的旧矩形会被覆盖掉，残影就留在最早那几个位置上
        // （实测：7 次移动只铺回了最后一个 `(5,8)`）。
        self.old_rects[i] = Some(match self.old_rects[i] {
            None => w,
            Some(o) => {
                let x0 = o.x.min(w.x);
                let y0 = o.y.min(w.y);
                let x1 = (o.x + o.cols).max(w.x + w.cols);
                let y1 = (o.y + o.rows).max(w.y + w.rows);
                crate::fbcon::WinRect { x: x0, y: y0, cols: x1 - x0, rows: y1 - y0 }
            }
        });
        self.wins[i] = crate::fbcon::WinRect { x: nx, y: ny, ..w };
        self.mvseq = self.mvseq.wrapping_add(1);
        crate::log_info!("wm: 拖动 窗口={} → ({},{})", i, nx, ny);
    }

    /// **浮窗点击**（S6r）：从最上面一扇往下找，第一个命中的窗口收下这次点击。
    /// 点标题栏/正文 = 置顶 + 聚焦；`-`/`□`/`×` 作用于**那扇窗**。
    /// 返回 `false` = 没落在任何窗上 ⇒ 调用方按**标签条版面**处理这一击（S6t：
    /// 浮窗模式下标签条仍然画着，`∨` 必须还能点，否则浮窗就是一扇单向门）。
    #[cfg(feature = "wm")]
    fn wm_click(&mut self, cx: i32, cy: i32) -> bool {
        use crate::fbcon::{win_hit, WinHit};
        for k in (0..crate::serial::SESSIONS).rev() {
            let i = self.z[k];
            if self.closed[i] {
                continue;
            }
            let hit = win_hit(self.wins[i], cx as u64, cy as u64);
            if hit == WinHit::None {
                continue;
            }
            // 置顶：把这扇窗挪到 z 数组末尾（z 序变了 ⇒ 下一帧整栈重排）
            for j in k..crate::serial::SESSIONS - 1 {
                self.z[j] = self.z[j + 1];
            }
            self.z[crate::serial::SESSIONS - 1] = i;
            if crate::user::active_session() as usize != i {
                crate::user::set_active_session(i as u8);
                crate::log_info!("wm: 聚焦窗口 {}", i);
            }
            // #57：按住标题就开始拖。抓取点存成"指针格 - 窗口原点"的差，
            // 这样拖动时窗口跟着指针走，而不是把标题格吸到指针上。
            if hit == WinHit::Title {
                let pc = cx as u64 / crate::fbcon::CELL_W;
                let pr = cy as u64 / crate::fbcon::CELL_H;
                self.drag = Some((
                    i,
                    pc.saturating_sub(self.wins[i].x),
                    pr.saturating_sub(self.wins[i].y),
                ));
            }
            match hit {
                WinHit::Min => {
                    if self.mins[i] {
                        self.wins[i] = self.saved[i];
                        self.mins[i] = false;
                    } else {
                        self.saved[i] = self.wins[i];
                        self.mins[i] = true;
                    }
                    crate::log_info!("wm: 窗口 {} 最小化={}", i, self.mins[i]);
                }
                WinHit::Max => {
                    let (cols, rows) = self.term.dims();
                    if self.wins[i].cols == cols && self.wins[i].y == 0 {
                        self.wins[i] = self.saved[i];
                        crate::log_info!("wm: 窗口 {} 还原", i);
                    } else {
                        self.saved[i] = self.wins[i];
                        self.wins[i] = crate::fbcon::WinRect { x: 0, y: 0, cols, rows };
                        crate::log_info!("wm: 窗口 {} 最大化", i);
                    }
                }
                WinHit::Close => {
                    // ADR-097 + ADR-098：与标签条上的 `×` 同一条链（读 proc_id → terminate
                    // → proc_reap → release_va），只关这一扇对应的会话，不停机。
                    let g = session_task(i);
                    let pid = crate::sched::task_proc_id(g);
                    let job = pid.and_then(crate::proc::job_of);
                    let killed = g != 0 && crate::sched::terminate_task(g);
                    self.closed[i] = true;
                    CLOSE_REQ[i].store(true, Ordering::Release);
                    let reaped = match pid {
                        Some(p) => crate::proc::proc_reap(p).is_ok(),
                        None => false,
                    };
                    let jd = match job {
                        Some(j) => crate::proc::job_destroy(j).is_ok(),
                        None => false,
                    };
                    let (ok, bad) = crate::user::session_release_va(i as u8);
                    crate::log_info!(
                        "wm: 关闭窗口 {} 终止任务={} 任务={} 收尸={} Job销毁={} VA放手={}/{}",
                        i, killed, g, reaped, jd, ok, bad
                    );
                    if i != 0 {
                        crate::user::set_active_session(0);
                    }
                }
                _ => {}
            }
            return true;
        }
        false
    }

    /// **重画一扇窗 + 补它上面被它破坏的那些**（S6r 的核心口径）：
    /// 只重画矩形是省钱的，但压在这块矩形上的高 z 窗会被写花 ⇒ 按 z 序把它们**再画一遍**
    /// （画的是整矩形，不是交集——交集的簿记不值那点像素，两扇窗的重画仍然是全屏的零头）。
    #[cfg(feature = "wm")]
    fn repaint_stack(&mut self, from: usize) -> (u64, u64) {
        let mut caret = (0u64, 0u64);
        let rect = self.wins[from];
        let mut above = false;
        for k in 0..crate::serial::SESSIONS {
            let i = self.z[k];
            if self.closed[i] {
                continue;
            }
            if i == from {
                above = true;
                caret = self.paint_win(i);
            } else if above && crate::fbcon::WinRect::intersects(&self.wins[i], &rect) {
                let c = self.paint_win(i);
                if c != (0, 0) {
                    caret = c;
                }
            }
        }
        caret
    }

    /// 一帧的 WM 重画：内容变了才画那一扇（+ 补遮挡）；聚焦/z 变了就整栈重排（两扇，很便宜）。
    #[cfg(feature = "wm")]
    /// 浮窗版面**要不要画**：z 序、桌面（开着哪些窗 / 在不在浮窗）、任一扇窗的内容，
    /// 三者之一变了才画。`repaint` 与 `wm_frame` 共用这一份判定——两边各算一遍的话，
    /// "只改 z 序的置顶"就会在一边算成脏、在另一边算成干净。
    #[cfg(feature = "wm")]
    fn wm_pending(&self) -> bool {
        if (crate::user::active_session() as u8, self.z) != self.zsig {
            return true;
        }
        for i in 0..crate::serial::SESSIONS {
            if self.closed[i] {
                continue;
            }
            if (crate::serial::mirror_total_sid(i), crate::serial::mirror_newlines_sid(i))
                != self.sigw[i]
            {
                return true;
            }
        }
        self.wm_desk() != self.desk
    }

    /// 桌面签名：开着哪些窗（位图）+ 当前是不是浮窗版面。
    #[cfg(feature = "wm")]
    fn wm_desk(&self) -> (u64, bool, u64) {
        let mask: u64 = (0..crate::serial::SESSIONS)
            .filter(|i| !self.closed[*i])
            .map(|i| 1u64 << i)
            .sum();
        (mask, true, self.mvseq)
    }

    /// 浮窗版面的一帧：桌面（变了就重铺）→ 标签条 → 按 z 序从下往上画每扇窗的矩形。
    /// cfg 加在**定义**上（不是只加在调用点）——那是 b721070 的教训，这一片又踩了一次：
    /// 插两个新方法时把原来这行 `#[cfg]` 顶掉了，`fbcon-live` 无 `wm` 的档当场编不过，
    /// 而 `check` 17 道全是静态门禁，看不见这种跨特性断裂。
    #[cfg(feature = "wm")]
    fn wm_frame(&mut self) -> (u64, u64) {
        let active = crate::user::active_session() as u8;
        let desk = self.wm_desk();
        // 结构（开着的窗 / 版面）变了 ⇒ 整屏重铺；**只是挪了位置** ⇒ 只把旧矩形铺回桌面。
        let desk_changed = desk.0 != self.desk.0 || desk.1 != self.desk.1;
        let moved = desk.2 != self.desk.2;
        if !self.wm_pending() {
            return (0, 0);
        }
        self.zsig = (active, self.z);
        self.desk = desk;
        // 桌面变了（关窗 / 切进来）⇒ 先重铺：关掉的窗与切走的版面已经不在任何矩形的负责
        // 范围里，不铺就把旧像素留在屏上。
        if desk_changed {
            self.term.clear(&self.frame);
            // 结构重铺之后旧矩形记录一律作废（整屏已经铺过一遍）。
            for r in self.old_rects.iter_mut() {
                *r = None;
            }
        } else if moved {
            // **残影就出在这里**：被挪走的窗已经不在旧矩形上，没人负责那一块 ⇒ 铺回桌面底色。
            for r in self.old_rects.iter_mut() {
                if let Some(old) = r.take() {
                    let hit = crate::fbcon::Term::at(&self.frame, old.x, old.y, old.cols, old.rows);
                    crate::log_info!(
                        "wm: 铺旧矩形 旧=({},{},{},{}) 视图={}",
                        old.x, old.y, old.cols, old.rows, hit.is_some()
                    );
                    if let Some(t) = hit {
                        for row in 0..old.rows {
                            t.print_line(&self.frame, row, "");
                        }
                    }
                }
            }
        }
        // S6t：**浮窗模式下标签条仍然画着**。旧版把标签条整条收掉，于是浮窗是一扇单向门
        // ——`∨` 没了，切不回去（实测：第二次点同一格串口只有 `浮窗=true`、没有 `false`）。
        // 窗口从第 1 格行开始，与标签条那一行不重叠。
        let open = (0..crate::serial::SESSIONS)
            .filter(|i| !self.closed[*i]).fold(0u64, |m, i| m | (1u64 << i));
        self.term.tab_bar_scrolled(&self.frame, open, active as u64, self.hover, self.unread_mask(active as u64), self.ctrl_hover, self.close_hover, self.tab_off);
        // 整栈从最下面一扇开始画；每扇只画自己的矩形 ⇒ 这就是"每扇窗只重画矩形"。
        let mut caret = (0u64, 0u64);
        for k in 0..crate::serial::SESSIONS {
            let i = self.z[k];
            if self.closed[i] {
                continue;
            }
            let c = self.paint_win(i);
            if c != (0, 0) {
                caret = c;
            }
        }
        caret
    }

    /// 指针跟随：位置变了才擦旧画新。**保存的背景是"画之前"的像素**（`get` 读回的原生值，
    /// 用 `put_raw` 原样写回），所以擦除不会做第二次 24→32 位打包（§S6b 的同一教训）。
    #[cfg(feature = "ps2-mouse")]
    fn ptr_track(&mut self) {
        let (px, py) = crate::mouse::pos();
        if self.ptr == Some((px, py)) {
            return;
        }
        self.ptr_erase();
        let (fw, fh, _) = self.frame.geom();
        for r in 0..16usize {
            for c in 0..10usize {
                let (x, y) = (px + c as i32, py + r as i32);
                if x < 0 || y < 0 || (x as u64) >= fw || (y as u64) >= fh {
                    continue;
                }
                if let Ok(v) = self.frame.get(x as u64, y as u64) {
                    self.ptr_bg[r][c] = v;
                }
            }
        }
        self.term.draw_pointer(&self.frame, px, py);
        self.ptr = Some((px, py));
        self.paints.1 += 1;
    }

    fn ptr_erase(&mut self) {
        let Some((px, py)) = self.ptr.take() else { return };
        let (fw, fh, _) = self.frame.geom();
        for r in 0..16usize {
            for c in 0..10usize {
                let (x, y) = (px + c as i32, py + r as i32);
                if x < 0 || y < 0 || (x as u64) >= fw || (y as u64) >= fh {
                    continue;
                }
                let _ = self.frame.put_raw(x as u64, y as u64, self.ptr_bg[r][c]);
            }
        }
    }
}

/// 已经画过多少帧。光标闪烁按帧数除（常驻期一轮 8 窗口），鼠标跟手则靠轮询变勤。
#[cfg(feature = "fbcon-live")]
/// S6u：**节拍计数**（一拍 = 一次 `tick()`，常驻循环里约 16 ms）。
/// 拆之前它是"内容轮次"（约 140 ms 一轮），指针/光标/点击都跟着它 ⇒ 画面上的指针只有约 7 fps。
/// `fbcon-live: 帧=` 那行日志的**格式一字未动**，变的只是这个计数的单位——读数按
/// "帧≈16 ms"来读，别再拿它乘 140 ms。
static FRAMES: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// 当前拍数（常驻循环用它决定"这一拍要不要算内容签名"）。
/// cfg 跟着 `FRAMES` 走：那个静态量只在 `fbcon-live` 档存在。
#[cfg(feature = "fbcon-live")]
pub fn main_frames() -> usize {
    FRAMES.load(core::sync::atomic::Ordering::Relaxed)
}

/// 用页表本身找一个确定未映射的页：先问 `mm::is_mapped`，不再靠区间算术推断。
/// 取到即登记，堆窗口之后不可能再拿到同一页。
fn pick_probe_addr() -> Option<u64> {
    mm::alloc_va_page().map(|v| v.0)
}

// ------------------------------------------------------------------ 用例

// ---------------------------------------------------------------- M2 内存用例

// ---------------------------------------------------------------- ACPI 用例

// ---------------------------------------------------------------- M3a：中断

/// **幂等**的标定：已经标定过就直接回读数。
///
/// 为什么要有这个函数而不是让用例自己标定：AP 的本地定时器初值要用 `tsc_hz` 反推，
/// 而 `.ktests` 的枚举顺序由链接顺序决定、不由源码顺序决定。把"谁先跑"当成前提
/// 就等于写一个偶发的"AP 起不来"。所以 `smp::bringup` 自己补一次标定，
/// 用例也走同一个入口——两个调用点，一份实现。
pub fn calibrate_clock_once() -> Option<clock::Calibration> {
    if let Some(c) = clock::current() {
        return Some(c);
    }
    let s = acpi::summary()?;
    let m = s.madt?;
    if apic::get_or_init(&m).is_err() {
        crate::log_fatal!("clock: APIC 起不来，标定无从谈起");
        return None;
    }
    // 先停表再清统计，避免 start 与 reset 之间漏进一发在途 tick。watchdog 停表后的
    // 第一次窗口仍可能撞上设备残留，因此最多重建两次；每次都执行完整停表→清统计→启动，
    // 不放宽 from_pit_window 的任何判据，两次都拒才报 fatal。
    let mut last_error = None;
    for _attempt in 0..2 {
        apic::timer_stop().ok();
        let base_ticks = apic::reset_tick_stats();
        if apic::timer_start().is_err() {
            crate::log_fatal!("clock: cannot start timer");
            return None;
        }
        // 窗口里**一行日志都不打**：串口按字节忙等，一次输出就是几十毫秒，
        // 期间必然跳过好几个 tick，而"观察到的相邻间隔"会把漏掉的 tick 算成更长的周期。
        // 窗口按 cycles 给上界，样本目标 20 次；上界取 `window_cycles(MIN_SAMPLES + 4)`。
        // 四个周期刚好等于 MIN_SAMPLES 时没有相位余量，宿主一抖就可能只数到 3 个；多取
        // 四个周期只增加采样，不放宽 `from_pit_window` 的任何判据或 5GHz 端点（ADR-036）。
        // 原先这里写的是 `r < 4000` 轮：KVM 对照档实测同一颗 QEMU 只换 accel，
        // 4000 轮在 tcg 档值 2.08 亿 cycles（数到 6 个 tick）、在 kvm 档只值 1.01 亿（数到 4 个），
        // 样本数正好压在门槛上——第一次调用 3 个就报 NoSamples，第二次同样代码却有 4 个。
        let tsc_lo = crate::tsc::now();
        let w = apic::wait_ticks(base_ticks, 20, clock::window_cycles(clock::MIN_SAMPLES + 4));
        apic::timer_stop().ok();
        let inv = cpuid::detect().tsc_inv;
        // **一致性快照（2026-12-04 修）**：`timer_stop` 只屏蔽 IOAPIC RTE 与停 PIT，
        // 它**不排空在途 ISR** —— 已经进了中断门的那一发照跑。而 `w.cycles` 在
        // `wait_ticks` 退出时就定死了，之后才读 `ticks`/`sum`/`n`。
        //
        // 于是"退出 → 停表 → 读 sum"这段里若有 tick 落地，它同时进 `ticks` 与 `sum/n`，
        // 但窗口 cycles 不再增长 ⇒ 出现两种自相矛盾的形状：
        //   · `sum > total`（间隔和比它所在的窗口还长）→ WindowVsIntervals
        //   · `interval_n + 1 != samples`（多出一段间隔）
        // 实测（run-21427）：`total=640,044,604` 而 `sum=605,362,297` + 两端的半段，
        // 差 34.7M cycles（约 1.09 个 tick）；同一跑第二次 `samples=19 interval_n=19`。
        //
        // 修法不是放宽判据，而是**取一份自洽的快照**：读 sum 前后各读一次 tick 数，
        // 两次相等才认为这段时间没有 tick 落地，并用它当 `samples`。
        // 判据本身（sum ≤ total ≤ sum + 2·max_tick_period、interval_n+1 == samples）一个字没改。
        let t_before = apic::ticks();
        let ints = apic::tick_delta_sum();
        let t_after = apic::ticks();
        // 窗口的**结束时刻放在最后**：`total` 必须盖住 `samples` 覆盖的那段。
        // 反过来（先量 tsc_hi 再读 ticks）会让落在 [tsc_hi, t_before] 的那一发
        // 只进 `samples` 不进 `total` ⇒ 正好造出 `sum > total`。
        // 现在 `total` 至多比 `samples` 覆盖的区间多出「t_after 到 tsc_hi」那一小段，
        // 由判据自带的 `2 × max_tick_period_cycles` 容差吸收 —— 那正是它存在的理由。
        let tsc_hi = crate::tsc::now();
        if t_after != t_before {
            last_error = Some(clock::CalibrationError::WindowVsIntervals {
                total_cycles: w.cycles, sum: ints.0, n: ints.1,
            });
            if _attempt == 0 {
                crate::log_warn!("clock: 读 sum 期间有 tick 落地（{} -> {}），重来", t_before, t_after);
            }
            continue;
        }
        // 窗口用**我们自己量的** tsc_hi - tsc_lo，不用 `w.cycles`：
        // `wait_ticks` 的 cycles 是它循环内最后一次采样，比真实退出时刻早最多一轮 spin(50_000)；
        // 而 `sum` 是退出之后读的 ⇒ 两者不是同一个区间。自己夹一次，区间才闭合。
        let total = tsc_hi.wrapping_sub(tsc_lo);
        let samples = (t_before - base_ticks) as u64;
        if total < w.cycles {
            // 自检：自己量的窗口不该比 wait_ticks 报的还短（TSC 单调）。
            last_error = Some(clock::CalibrationError::WindowVsIntervals {
                total_cycles: total, sum: ints.0, n: ints.1,
            });
            if _attempt == 0 {
                crate::log_warn!("clock: 自量窗口 {} < wait_ticks 报的 {}（TSC 非单调？），重来", total, w.cycles);
            }
            continue;
        }
        let cal = match clock::from_pit_window(total, samples, apic::tick_delta_max_cycles(), ints, inv) {
            Ok(c) => c,
            Err(e) => {
                last_error = Some(e);
                if _attempt == 0 {
                    crate::log_warn!("clock: first calibration rejected {:?}; retry once", e);
                }
                continue;
            }
        };
        crate::log_info!(
            "clock: {} ticks in {} cycles -> tsc_hz={} Hz, tick ~ {:?} us, max_gap={} (PIT divisor {} Hz/{} Hz, invariant={}) 窗口={} cycles 轮数={}",
            cal.samples, w.cycles, cal.tsc_hz, clock::micros(cal.tick_period_cycles),
            apic::tick_delta_max_cycles(), clock::PIT_HZ, clock::PIT_DIVISOR, inv,
            clock::window_cycles(clock::MIN_SAMPLES + 4), w.rounds
        );
        // 两把尺子并排印出来：窗口均值（含两端切掉的半段，必然偏高）与 ISR 自己量的相邻间隔均值。
        // 那条硬不等式在 `clock::from_pit_window` 里判——红起来是标定当场拒，不是一个打印出来的数。
        crate::log_info!(
            "clock 两把尺子: 窗口 total={} ÷ ticks={} ⇒ 窗口均值={}；ISR 相邻间隔 n={} 和={} ⇒ 均值={}（估计器用后者）；容许区间={}..{}（上界=和+2×每 tick 最长 {} cycles）",
            w.cycles, cal.samples, w.cycles / cal.samples as u64,
            cal.interval_n, ints.0, cal.interval_mean,
            ints.0, ints.0 + 2 * clock::max_tick_period_cycles(), clock::max_tick_period_cycles(),
        );
        return Some(cal);
    }
    crate::log_fatal!("clock: calibration refused: {:?}", last_error);
    None
}


// ---------------------------------------------------------------- M3b：多核

// ---------------------------------------------------------------- M4：用户态

/// P2 的采样次数与单条测量的窗口（写成模块级常量，`p2_one` 是被测闭包的通用包装，
/// 闭包参数不能是 `impl Trait` ⇒ 只能做成泛型函数而不是嵌套闭包）
const P2_SAMPLES: u64 = 64;

fn p2_one<F: Fn()>(inner: F) -> (u64, u64, u64) {
    let (mut sum, mut mn, mut mx) = (0u64, u64::MAX, 0u64);
    for _ in 0..P2_SAMPLES {
        let a = tsc::now();
        inner();
        let d = tsc::now().wrapping_sub(a);
        sum += d;
        mn = mn.min(d);
        mx = mx.max(d);
    }
    (sum / P2_SAMPLES, mn, mx)
}

/// §12.4 的 P2：`DriverCtx` 一次 MMIO 读 / 一次 MMIO 写 / 一次 DMA 映射+撤销的往返开销。
/// 手册给它的理由是"§8.5 那条'同一份驱动代码迁到用户态'到底要付多少"——没有这一行，
/// §2.4 那张表里"微内核的 IPC 代价"那一列就永远是修辞。
///
/// 三条线之外还有一条 `p2 ruler`：同一次测量做 1 遍与做 4 遍，`min` 必须按比例走。
/// 不按比例说明这把尺子量的不是这件事（§12.4.1 规则 3：先证明量具能分辨，再谈数字）。
fn p2_probe() {
    let Some(dev) = pci::first_of_triple(0x01, 0x06, 0x01) else {
        crate::log_warn!("p2: 枚举表里没有 SATA-AHCI 设备，这条基线出不了数");
        return;
    };
    // 自己认领一份 ctx（owner 用 MOD_TEST：这条探针不是驱动的一部分，不该记到驱动台账上）。
    // 用完必须撤销，否则 `mm counters` 与句柄表占用会把"探针跑过"当成常态状态留给后面的读数。
    let ctx = driver::DriverCtx::for_device(mm::MOD_TEST, dev);
    let Ok(h) = ctx.map_mmio(5) else {
        crate::log_warn!("p2: 映射 BAR5 失败，这条基线出不了数");
        return;
    };
    // 写方向选 `GHC`：先读回当前值再原样写回去，这一格是幂等的（AE 已经置着，
    // 绝不能测 `HR`——那位一写就是整个控制器复位，会把 AHCI 的端口全打回复位态）
    let ghc = ctx.read32(h, ahci::REG_GHC).unwrap_or(0);
    let (rd_mean, rd_min, rd_max) = p2_one(|| {
        core::hint::black_box(ctx.read32(h, ahci::REG_CAP).unwrap_or(0));
    });
    let (wr_mean, wr_min, wr_max) = p2_one(|| {
        core::hint::black_box(ctx.write32(h, ahci::REG_GHC, ghc).is_err());
    });
    let (dma_mean, dma_min, dma_max) = p2_one(|| {
        if let Ok(d) = ctx.alloc_dma(mm::PAGE) {
            core::hint::black_box(ctx.bus_addr(d).unwrap_or(0));
            ctx.release_dma(d).ok();
        }
    });
    // 尺子自证：一次读 vs 连着四次读。四次里省掉的是两次 `tsc::now()`，
    // 所以要求不是严格的 4 倍，而是"至少两倍"——连两倍都不到就说明这两次测量
    // 测的是同一个别的东西（比如被外层循环摊平了）
    let (_, four_min, _) = p2_one(|| {
        for _ in 0..4 {
            core::hint::black_box(ctx.read32(h, ahci::REG_CAP).unwrap_or(0));
        }
    });
    let ruler_ok = four_min > rd_min.saturating_mul(2);
    ctx.release_mmio(h).ok();
    crate::log_info!(
        "p2 mmio-rd: samples={} mean={} min={} max={} cycles",
        P2_SAMPLES,
        rd_mean,
        rd_min,
        rd_max
    );
    crate::log_info!("p2 mmio-wr: samples={} mean={} min={} max={} cycles", P2_SAMPLES, wr_mean, wr_min, wr_max);
    crate::log_info!("p2 dma: samples={} mean={} min={} max={} cycles", P2_SAMPLES, dma_mean, dma_min, dma_max);
    crate::log_info!(
        "p2 ruler: 1次min={} 4次min={} 比值x100={} 能分辨={}",
        rd_min,
        four_min,
        four_min.saturating_mul(100) / rd_min.max(1),
        ruler_ok
    );
    if !ruler_ok {
        crate::log_fatal!("p2: 这把尺子分辨不出 1 次与 4 次，上面的数字不能当基线用");
    }
}









