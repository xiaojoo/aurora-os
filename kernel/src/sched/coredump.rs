//! ADR-879 C10：在 `user::deliver` 默认 `Action::Core` 路径上生成并落盘 ELF64 `ET_CORE`。
//!
//! 边界（全部写死在 ADR-879）：
//! - 目标固定为读写 FAT32 卷（端口 4）根目录 `/CORE.DMP`，覆盖写；配置缺位 = 内建默认路径。
//! - 最多 `CORE_PAGE_CAP = 16` 个用户可读页（64 KiB 用户字节），固定静态 `Scratch` 68 KiB，
//!   不碰堆（`LARGE_MAX=2048`），不分配在故障/投递路径。
//! - 先拼好完整 ELF 字节，再释放 VMM 锁写盘；不持任何 RUNQ/信号表/VMM 锁进入 FAT32 写。
//! - 返回 `true` 仅代表文件真的写满落盘；失败返回 `false` 并由调用方照常终止 `128+signo`。

use core::sync::atomic::{AtomicU64, Ordering};

use crate::{arch as a_tree, memory as m_tree};
use a_tree::x86_64 as ax_tree;
use ax_tree::{fpu as fp_leaf, trap as tr_leaf};
use m_tree::mm as mm_leaf;
#[cfg(all(feature = "handles", feature = "fs-open", feature = "fs-rw"))]
use crate::{filesystem as f_tree};
#[cfg(all(feature = "handles", feature = "fs-open", feature = "fs-rw"))]
use f_tree::fs_rw as fs_leaf;
use crate::sched::corefmt;
use tr_leaf::TrapFrame;
use crate::scratch::Scratch;

pub const CORE_PAGE_CAP: usize = 16;
pub const CORE_SCAN_CAP: usize = 256;
pub const CORE_BUF_BYTES: usize = corefmt::DATA_OFF + CORE_PAGE_CAP * 4096;
pub const CORE_PATH_NAME: &[u8] = b"CORE.DMP";

static CORE_BUF: Scratch<[u8; CORE_BUF_BYTES]> = Scratch::new([0u8; CORE_BUF_BYTES]);
static DUMPED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static TRUNCATED: AtomicU64 = AtomicU64::new(0);

pub fn dumped() -> u64 {
    DUMPED.load(Ordering::Relaxed)
}

pub fn failed() -> u64 {
    FAILED.load(Ordering::Relaxed)
}

pub fn truncated() -> u64 {
    TRUNCATED.load(Ordering::Relaxed)
}

pub fn reset_counters() {
    DUMPED.store(0, Ordering::Relaxed);
    FAILED.store(0, Ordering::Relaxed);
    TRUNCATED.store(0, Ordering::Relaxed);
}

/// 仅测试钩子（ADR-879）：在 `CORE_BUF` 被本闭包占用期间执行 `f`，证 Scratch 冲突失败不挂死。
#[cfg(feature = "core-probe")]
pub(crate) fn with_core_buf_busy_for_test<R>(f: impl FnOnce() -> R) -> Option<R> {
    CORE_BUF.with(|_| f())
}

fn regs27_from_trap(f: &TrapFrame) -> [u64; 27] {
    [
        f.r15, f.r14, f.r13, f.r12, f.rbp, f.rbx, f.r11, f.r10, f.r9, f.r8, f.rax, f.rcx, f.rdx,
        f.rsi, f.rdi, 0, f.rip, f.cs, f.rflags, f.rsp, f.ss, 0, 0, 0, 0, 0, 0,
    ]
}

#[cfg(all(feature = "handles", feature = "fs-open", feature = "fs-rw"))]
fn write_core_file(bytes: &[u8]) -> bool {
    fs_leaf::write_root_file(CORE_PATH_NAME, bytes)
}

#[cfg(not(all(feature = "handles", feature = "fs-open", feature = "fs-rw")))]
fn write_core_file(_bytes: &[u8]) -> bool {
    false
}

/// 从当前正在执行的用户任务抓现场并写 `/CORE.DMP`。在 `park_fields` 之前调用。
pub fn dump_current(frame: &TrapFrame, signo: u32) -> bool {
    let task = crate::sched::current_id();
    let pid_raw = crate::sched::proc_id_of(task);
    let pid = u32::from(pid_raw);
    let ppid = if pid_raw == crate::proc::NO_PROC {
        0u32
    } else {
        u32::from(crate::proc::parent_pid_of(pid_raw))
    };
    let regs = regs27_from_trap(frame);
    let mut fx = [0u8; 512];
    let _ = fp_leaf::save_fx(&mut fx);

    let as_slot = crate::sched::aspace_of(task);
    let aslot = if as_slot == crate::sched::NO_ASPACE { None } else { Some(as_slot) };
    let mut all = [(0u64, 0u8); CORE_SCAN_CAP];
    let (n, scan_trunc) = match mm_leaf::user_pages(aslot, &mut all) {
        Some(v) => v,
        None => (0usize, false),
    };

    let outcome: Option<(corefmt::CoreStat, bool)> = CORE_BUF.with(|buf| -> Option<(corefmt::CoreStat, bool)> {
        let built = corefmt::build_core(
            buf,
            CORE_PAGE_CAP,
            frame.rsp & !4095,
            scan_trunc,
            signo,
            pid,
            ppid,
            &regs,
            &fx,
            &all[..n],
            &mut |va, dst| mm_leaf::read_user_page(aslot, va, dst),
        );
        match built {
            Some(st) => {
                let len = st.bytes.min(CORE_BUF_BYTES);
                let ok = write_core_file(&buf[..len]);
                Some((st, ok))
            }
            None => None,
        }
    }).flatten();

    match outcome {
        Some((st, true)) => {
            DUMPED.fetch_add(1, Ordering::Relaxed);
            if st.truncated {
                TRUNCATED.fetch_add(1, Ordering::Relaxed);
            }
            crate::log_info!(
                "core: dump ok path=/CORE.DMP signo={} pid={} ppid={} cands={} loads={} failed_pages={} bytes={} truncated={}",
                signo, pid, ppid, n, st.loads, st.failed_pages, st.bytes, if st.truncated { 1 } else { 0 }
            );
            true
        }
        Some((st, false)) => {
            FAILED.fetch_add(1, Ordering::Relaxed);
            crate::log_info!(
                "core: dump failed signo={} pid={} loads={} reason=write-failed",
                signo, pid, st.loads
            );
            false
        }
        None => {
            FAILED.fetch_add(1, Ordering::Relaxed);
            crate::log_info!(
                "core: dump failed signo={} pid={} reason=build-or-scratch-failed",
                signo, pid
            );
            false
        }
    }
}
