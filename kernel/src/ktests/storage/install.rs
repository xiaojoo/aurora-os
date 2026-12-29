//! ADR-896（S3.2）：Ring3 安装工具链（mkfs.aurora / parttool / aurora-install）
//! 经 122–125 号块设备 syscall 在 AHCI 口 3 的真盘上跑完整流程，并核对
//! capability 边界（无 CAP_DEV 全拒、只有 CAP_DEV 可读不可写）。
//!
//! 三跑共用一个 ring3 探针 ELF，由内核在 release 前把模式写进用户信箱 `.slots[1]`；
//! 判据只读探针退出后的信箱槽位与日志，不依赖串口句柄。

use crate::cred::{CredId, CAP_ALL, CAP_DEV, CAP_READ};
use crate::ktests::common::{INSTALLPROBE_ELF, drain_reap};
use crate::user;

const MAGIC: u64 = 0x4933_3250_524F_4245; // "I32PROBE"
const DONE: u64 = 0xD04E_0001;
const SECTORS: u64 = 32768; // 16 MiB 空盘
const BAK_GPT: u64 = 512 + 5 * 512;
const BAK_ROOT: u64 = 512 + 12 * 512;
const BAK_ZERO: u64 = 512;

fn slot(v: &[u64; 48], i: usize) -> u64 {
    if i < v.len() {
        v[i]
    } else {
        0
    }
}

fn s_i64(v: &[u64; 48], i: usize) -> i64 {
    slot(v, i) as i64
}

/// 跑一遍探针；成功返回 48 个信箱槽位与清理状态。
fn run_probe(mode: u64, cred: Option<CredId>) -> Option<([u64; 48], bool)> {
    let loaded = match user::load(INSTALLPROBE_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!("install-probe: 装载失败 —— {}", user::describe_load(e));
            return None;
        }
    };
    let base = loaded.data_va;
    if user::read_at(base) != Some(MAGIC) {
        crate::log_fatal!("install-probe: 信箱魔数不对 data_va={:#x}", base);
        return None;
    }
    let _ = user::write_at(base + 8, mode);
    let t = match crate::sched::spawn_user_held(loaded.entry, loaded.stack_top, 0, loaded.owned) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("install-probe: spawn_user_held 失败 mode={} {:?}", mode, e);
            return None;
        }
    };
    if !crate::sched::held_of(t) {
        crate::log_fatal!("install-probe: mode={} 没有保持位", mode);
        let _ = crate::sched::release_task(t);
        let _ = crate::sched::terminate_task(t);
        let _ = drain_reap();
        return None;
    }
    let _old = crate::sched::set_cred(t, cred);
    if mode == 5 {
        let Some(owner) = crate::sched::identity_of(t) else {
            crate::log_fatal!("install-probe: mode5 取 owner 失败");
            let _ = crate::sched::release_task(t);
            let _ = crate::sched::terminate_task(t);
            let _ = drain_reap();
            return None;
        };
        let Ok(hm) = crate::capability::handle::grant_mount(
            owner,
            0,
            crate::capability::handle::RIGHT_READ
                | crate::capability::handle::RIGHT_WRITE
                | crate::capability::handle::RIGHT_MOUNT
                | crate::capability::handle::RIGHT_DUP
                | crate::capability::handle::RIGHT_TRANSFER,
        ) else {
            crate::log_fatal!("install-probe: mode5 grant_mount 失败");
            let _ = crate::sched::release_task(t);
            let _ = crate::sched::terminate_task(t);
            let _ = drain_reap();
            return None;
        };
        user::write_at(base + 47 * 8, hm.0);
    }
    // 模式5/6 要整段备份/恢复 ESP 或整盘（v3 稀疏），比前三个模式多一个量级；
    // 模式6 额外做 32768 扇区整盘两遍扫描与整盘写回，给 90 秒窗口。模式8 同样整盘写回。
    let wait_ms = if mode == 6 || mode == 8 {
        90_000
    } else if mode == 5 || mode == 7 {
        30_000
    } else {
        2_500
    };
    let waited = crate::apic::with_interrupts(|| {
        crate::sched::wait_for_task(t, crate::clock::window_cycles(wait_ms))
    });
    crate::sched::yield_now();
    let mut slots = [0u64; 48];
    let mut readable = true;
    let mut i = 0usize;
    while i < slots.len() {
        match user::read_at(base + (i as u64) * 8) {
            Some(v) => slots[i] = v,
            None => readable = false,
        }
        i += 1;
    }
    let done_ok = slot(&slots, 2) == DONE;
    // 清理（与 sdkdemo 同形：先读后收，release 放保持位，terminate 收活任务，drain_reap 收页）
    let _ = crate::sched::release_task(t);
    let _ = crate::sched::terminate_task(t);
    crate::sched::yield_now();
    let _ = drain_reap();
    let released = !crate::mm::is_reserved(loaded.image_lo)
        && !crate::mm::is_mapped(loaded.entry)
        && !crate::sched::held_of(t);
    if mode == 5 {
        crate::log_info!(
            "install-probe: mode5 diag fixture={} written={} err={} panic_line={} panic_col={}",
            slot(&slots, 41), slot(&slots, 42), slot(&slots, 43),
            slot(&slots, 44), slot(&slots, 45)
        );
    }
    crate::log_info!(
        "install-probe: mode={} 等完={} 读完={} done={} status={} 回收={}",
        mode, waited, readable, done_ok, slot(&slots, 3), released
    );
    if readable && done_ok {
        Some((slots, released))
    } else {
        crate::log_fatal!("install-probe: mode={} 探针未正常结束（readable={} done={}）",
            mode, readable, done_ok);
        None
    }
}

/// ADR-898 真实断电注入：由宿主机在 Limine 可执行 cmdline 里放 `aurora.powercut=1|2`。
/// 1=断电前（备份/破坏/写标记后自旋，等宿主机硬杀 QEMU）；2=重启后（只跑自动恢复探针）。
fn powercut_phase() -> u8 {
    use crate::boot::limine::BootCmdline;
    let BootCmdline::Present(c) = crate::boot::limine::boot_cmdline() else {
        return 0;
    };
    if c.windows(17).any(|w| w == &b"aurora.powercut=1"[..]) {
        1
    } else if c.windows(17).any(|w| w == &b"aurora.powercut=2"[..]) {
        2
    } else {
        0
    }
}

fn t_install_tools() -> bool {
    crate::sched::init_boot_task();
    crate::sched::start_workers();
    crate::arch::x86_64::apic::timer_start().ok();

    let Some(root) = crate::cred::cred_create(0, 0, CAP_ALL, b"instroot") else {
        crate::log_fatal!("install-probe: root 凭据创建失败");
        return false;
    };
    let pc = powercut_phase();
    if pc == 1 {
        let Some((p, okp)) = run_probe(7, Some(root)) else {
            return false;
        };
        crate::log_fatal!(
            "install-probe: powercut phase1 意外返回（宿主机未硬杀）ok={} status={}",
            okp, slot(&p, 3)
        );
        return false;
    }
    if pc == 2 {
        let Some((p, okp)) = run_probe(8, Some(root)) else {
            return false;
        };
        let ok = okp
            && slot(&p, 3) == 0
            && slot(&p, 31) == 0
            && slot(&p, 32) == 1
            && slot(&p, 33) == 1
            && slot(&p, 34) == 1
            && slot(&p, 35) == 1
            && slot(&p, 36) == 6;
        crate::log_info!(
            "install-probe: powercut 恢复={} rc={} 断电现场={} 还原={} 备份={} 标记={} 扇区={} ⇒ {}",
            ok, slot(&p, 31), slot(&p, 32), slot(&p, 33), slot(&p, 34), slot(&p, 35), slot(&p, 36), ok
        );
        if !ok {
            crate::log_fatal!("install-probe: powercut 恢复判据不成立");
        }
        return ok;
    }
    let Some(guest) = crate::cred::cred_create(1000, 1000, CAP_READ, b"instguest") else {
        crate::log_fatal!("install-probe: guest 凭据创建失败");
        return false;
    };
    let Some(devonly) = crate::cred::cred_create(1000, 1000, CAP_DEV, b"instdev") else {
        crate::log_fatal!("install-probe: dev-only 凭据创建失败");
        return false;
    };

    let Some((r, ok1)) = run_probe(1, Some(root)) else {
        return false;
    };
    let Some((g, ok2)) = run_probe(2, Some(guest)) else {
        return false;
    };
    let Some((d, ok3)) = run_probe(3, Some(devonly)) else {
        return false;
    };
    let Some((m, okm)) = run_probe(5, Some(root)) else {
        return false;
    };
    let Some((f, okf)) = run_probe(6, Some(root)) else {
        return false;
    };

    let dev_ok = slot(&r, 4) == 3 && slot(&r, 5) == SECTORS;
    let serial0 = slot(&r, 6);
    let serial1 = slot(&r, 7);
    let tok_mkfs = slot(&r, 8);
    let tok_part = slot(&r, 9);
    let tok_inst = slot(&r, 10);
    let tokens_ok = tok_mkfs != 0
        && tok_part != 0
        && tok_inst != 0
        && tok_mkfs != tok_part
        && tok_part != tok_inst
        && tok_mkfs != tok_inst;
    let rcs_ok = slot(&r, 11) == 0
        && slot(&r, 12) == 0
        && slot(&r, 13) == 3
        && slot(&r, 14) == 0
        && slot(&r, 15) == 0
        && slot(&r, 16) == 3
        && slot(&r, 17) == 0
        && slot(&r, 18) == 0
        && slot(&r, 19) == 3
        && slot(&r, 20) == 3
        && slot(&r, 21) == 0;
    let flags_ok = slot(&r, 22) == 0x7f;
    let disk_ok = slot(&r, 23) == 1
        && slot(&r, 24) == 1
        && slot(&r, 25) == 1
        && slot(&r, 26) == 1;
    // ADR-898 v3 稀疏备份：无数据时 512 字节头，有非零扇区时带位图块+数据；
    // ESP/MKFS 头部 12 扇区视前序用例留下的内容而变，合法区间是 [512, 512+12*512]。
    let baks_ok = slot(&r, 27) == BAK_GPT
        && slot(&r, 28) == BAK_ROOT
        && slot(&r, 29) >= BAK_ZERO
        && slot(&r, 29) <= BAK_ROOT
        && slot(&r, 30) >= BAK_ZERO
        && slot(&r, 30) <= BAK_ROOT;
    let root_pass = slot(&r, 3) == 0 && ok1 && dev_ok && tokens_ok && rcs_ok && flags_ok && disk_ok && baks_ok;

    let preserve_ok = slot(&m, 3) == 0
        && okm
        && slot(&m, 31) == 0
        && slot(&m, 32) == 1
        && slot(&m, 33) == 1
        && slot(&m, 34) == 1
        && slot(&m, 35) == 0
        && slot(&m, 36) == 1;

    let guest_ok = slot(&g, 3) == 0
        && ok2
        && s_i64(&g, 32) == -4
        && s_i64(&g, 33) == -4
        && s_i64(&g, 34) == -4
        && s_i64(&g, 35) == -4;
    let dev_only_ok = slot(&d, 3) == 0
        && ok3
        && s_i64(&d, 32) == 0
        && slot(&d, 36) > 0
        && s_i64(&d, 33) == 0
        && s_i64(&d, 34) == -4
        && s_i64(&d, 35) == -4;

    let full_ok = slot(&f, 3) == 0
        && okf
        && slot(&f, 31) == 0
        && slot(&f, 32) == 1
        && slot(&f, 33) == 0
        && slot(&f, 34) == 1
        && slot(&f, 35) > 0
        && slot(&f, 36) == 1;

    let ok = root_pass && guest_ok && dev_only_ok && preserve_ok && full_ok;
    crate::log_info!(
        "install-probe: preserve 保留安装={} 槽 rc={} 骨架={} ESP={} GPT未改={} 恢复 rc={} 还原={}",
        preserve_ok, slot(&m, 31), slot(&m, 32), slot(&m, 33), slot(&m, 34), slot(&m, 35), slot(&m, 36)
    );
    crate::log_info!(
        "install-probe: full 整盘备份={} 备份 rc={} 破坏={} 自动恢复 rc={} 还原={} 数据字节={} 头OK={}",
        full_ok, slot(&f, 31), slot(&f, 32), slot(&f, 33), slot(&f, 34), slot(&f, 35), slot(&f, 36)
    );
    crate::log_info!(
        "install-probe: 根流程={} dev={}/{} 令牌={}({:016x},{:016x},{:016x}) 返回码={} 屏蔽={} 盘面={} 备份={} \
         serial=({:016x},{:016x})",
        root_pass, slot(&r, 4), slot(&r, 5), tokens_ok, tok_mkfs, tok_part, tok_inst, rcs_ok,
        flags_ok, disk_ok, baks_ok, serial0, serial1
    );
    crate::log_info!(
        "install-probe: 读回 rc list={} part={}/{}/{} mkfs={}/{}/{} inst={}/{}/{}/{} \
         标志={:#x} GPT={}/{} root={} ESP={} 备份={}/{}/{}/{}",
        slot(&r, 11), slot(&r, 12), slot(&r, 13), slot(&r, 14),
        slot(&r, 15), slot(&r, 16), slot(&r, 17),
        slot(&r, 18), slot(&r, 19), slot(&r, 20), slot(&r, 21),
        slot(&r, 22), slot(&r, 23), slot(&r, 24), slot(&r, 25), slot(&r, 26),
        slot(&r, 27), slot(&r, 28), slot(&r, 29), slot(&r, 30)
    );
    crate::log_info!(
        "install-probe: guest(无CAP_DEV)={} 码={}/{}/{}/{}  dev(仅CAP_DEV)={} 码={}/{}/{}/{} 枚举={}",
        guest_ok, s_i64(&g, 32), s_i64(&g, 33), s_i64(&g, 34), s_i64(&g, 35),
        dev_only_ok, s_i64(&d, 32), s_i64(&d, 33), s_i64(&d, 34), s_i64(&d, 35), slot(&d, 36)
    );
    crate::log_info!(
        "install-probe: 判据 根流程={} guest拒={} dev只读={} ⇒ {}",
        root_pass, guest_ok, dev_only_ok, ok
    );
    if !ok {
        crate::log_fatal!("install-probe: 判据不成立");
    }
    ok
}

// 依赖全局调度/文件系统与 AHCI 口 3 目标盘，放在普通 .ktests 之后。
#[used]
#[link_section = ".ktests_late"]
static KT_INSTALL_TOOLS: crate::ktest::KTest = crate::ktest::KTest {
    name: stringify!(t_install_tools),
    run: t_install_tools,
};

/// ADR-896 补齐：同一套 122–125 号 syscall 对 virtio-blk（0x40）与 NVMe（0x80）
/// 也能枚举、读、写、刷盘；仅在 blockdev+virtio-blk+nvme 组合档运行（QEMU 同时挂三块盘）。
#[cfg(all(feature = "blockdev", feature = "virtio-blk", feature = "nvme"))]
fn t_install_multi_backend() -> bool {
    crate::sched::init_boot_task();
    crate::sched::start_workers();
    crate::arch::x86_64::apic::timer_start().ok();
    let Some(root) = crate::cred::cred_create(0, 0, CAP_ALL, b"multiroot") else {
        return false;
    };
    let Some((r, ok)) = run_probe(4, Some(root)) else {
        return false;
    };
    let ports_ok = slot(&r, 37) == 0x40 && slot(&r, 38) == 0x80;
    let rw_ok = slot(&r, 39) == 0
        && slot(&r, 40) == 0
        && slot(&r, 41) == 0
        && slot(&r, 45) == 1
        && slot(&r, 42) == 0
        && slot(&r, 43) == 0
        && slot(&r, 44) == 0
        && slot(&r, 46) == 1;
    let pass = ok && slot(&r, 3) == 0 && ports_ok && rw_ok;
    crate::log_info!(
        "install-probe: virtio/nvme 后端={} 口={:#x}/{:#x} rc 读/写/刷={}/{}/{} 与 {}/{}/{} 校验={}/{} ⇒ {}",
        pass, slot(&r, 37), slot(&r, 38), slot(&r, 39), slot(&r, 40), slot(&r, 41),
        slot(&r, 42), slot(&r, 43), slot(&r, 44), slot(&r, 45), slot(&r, 46), pass
    );
    pass
}

#[cfg(all(feature = "blockdev", feature = "virtio-blk", feature = "nvme"))]
#[used]
#[link_section = ".ktests_late"]
static KT_INSTALL_MULTI_BACKEND: crate::ktest::KTest = crate::ktest::KTest {
    name: stringify!(t_install_multi_backend),
    run: t_install_multi_backend,
};
