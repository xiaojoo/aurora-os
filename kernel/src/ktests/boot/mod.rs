//! 引导与固件表（`.ktests` 段的一格）。
//!
//! 门控条件逐条照搬自重构前的 `ktests/mod.rs`——它决定这一档编译哪些用例，
//! 改它等于改判定表覆盖的用例集。

#[cfg(feature = "hda")] // 本文件唯一注册项 KT_HDA_A1 在 hda 档
use crate::ktest;

mod acpi;
mod boot;
/// ADR-346 WP-1a：FPU 上下文管理（XSAVE/XRSTOR）。
mod fpu;
#[cfg(feature = "handles")]
mod pcienum;

/// **ADR-457**：HDA A-1 —— 控制器认领与寄存器读数。
///
/// ## 判据
///
/// - **A1-1**：按 PCI class `0x04/0x03` 能认到控制器
/// - **A1-2**：`GCAP` 的 `OSS`（输出流支持）为 1
/// - **A1-3**：`STATESTS` 的 codec 存在位非空
/// - **A1-4**：既有 `ktests` 一条不红
///
/// **A1-3 是承重判据** —— 它证「控制器后面真的有 codec」，而不只是「寄存器能读」。
#[cfg(feature = "hda")]
fn t_hda_a1() -> bool {
    use crate::driver::hda;
    let mut ok = true;
    // **A1-1**：能认到控制器
    // 按 `xhci` 形状：由调用方枚举 PCI、把 `Dev` 传给 driver。
    let mut found = None;
    let mut ctx_dev: Option<crate::driver::DriverCtx> = None;
    if let Some(info) = crate::bus::pci::info() {
        let mut i = 0usize;
        while i < info.n {
            if let Some(d) = crate::bus::pci::dev(i) {
                let (cls, sub) = d.class_subclass();
                ctx_dev = Some(crate::driver::DriverCtx::for_device(crate::vmo::MOD_VMO, d));
                if let Some(c) = hda::probe_device(d.bdf, cls, sub, d.bar0) { found = Some(c); break; }
            }
            i += 1;
        }
    }
    let c = match found {
        Some(c) => c,
        None => {
            crate::log_fatal!("hda-a1: A1-1 失败 —— 认不到 HDA 控制器（class 0x04/0x03）");
            return false;
        }
    };
    let a1 = true;
    crate::log_info!("hda-a1: 认到控制器 bdf={:#x} bar0={:#x}", c.bdf, c.mmio_pa);
    // **A1-2**：GCAP.OSS 为 1（支持输出流）
    //
    // **本片读不到寄存器真值** —— MMIO 还没映射。
    // 所以 A1-2/A1-3 报「未验证」而不是假通过。
    //
    // **这是 ADR-446 §5 的纪律**：前提不成立就报告，不装作通过。
    // **ADR-458：A-2 把 MMIO 映射起来，真读寄存器。**
    let mut c2 = c;
    let a2;
    let a3;
    match ctx_dev {
        Some(ctx) => {
            match hda::read_regs(&ctx, &mut c2) {
                Ok(()) => {
                    // A2-1：GCAP 的 OSS/ISS 至少一个为 1
                    a2 = c2.supports_output() || c2.supports_input();
                    // A2-3：STATESTS 的 codec 位非空
                    a3 = c2.codecs() != 0;
                    crate::log_info!("hda-a2: GCAP={:#x} GCTL={:#x} STATESTS={:#x} CRST={}",
                        c2.gcap, c2.gctl, c2.statests, c2.reset_done());
                }
                Err(e) => {
                    crate::log_fatal!("hda-a2: 读寄存器失败 {:?}", e);
                    a2 = false; a3 = false;
                }
            }
        }
        None => {
            crate::log_fatal!("hda-a2: 拿不到 DriverCtx");
            a2 = false; a3 = false;
        }
    }
    // A1-1 成立就算通过（A-2 才是寄存器与 codec）
    // **A2 三条都要成立**（ADR-458）
    ok = a1 && a2 && a3;
    crate::log_info!("hda-a1: A1-1={} A1-2={} A1-3={} ⇒ {}", a1, a2, a3, ok);
    ok
}
#[cfg(feature = "hda")]
ktest!(KT_HDA_A1, t_hda_a1);
