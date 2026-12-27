//! ADR-879 C10：Core ELF64 构图与真 ring3 默认动作 e2e（隔离在 `core-probe` 特性）。
//!
//! 判据独立解析 ELF64 字节（不调用 `corefmt` 的任何写函数），核对五类 note 与 PT_LOAD 数据。

use crate::filesystem::fs_rw;
use crate::filesystem::vfs_ro::{self, VfsError};
use crate::ktest;
use crate::ktests::common::drain_reap_for;
use crate::sched::{coredump, proc, signal};
use crate::{apic, sched, tsc, user};

const SENTINEL_CORE: u64 = 0xC0E6_D117_9A5B_3C21;
const STACK_SENTINEL_OFF: u64 = 0x800;

fn rd16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn rd32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn rd64(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}

/// 独立解析 `ET_CORE`，核对 5 个 note、PRSTATUS 字段和包含哨兵的 PT_LOAD 字节。
fn verify_core_elf(
    buf: &[u8],
    signo: u32,
    pid: u32,
    ppid: u32,
    sentinel_va: u64,
    sentinel: u64,
) -> bool {
    if buf.len() < 4096 || &buf[0..4] != b"\x7fELF" || buf[4] != 2 || buf[5] != 1 {
        return false;
    }
    if rd16(buf, 16) != 4 || rd16(buf, 18) != 62 || rd32(buf, 20) != 1 || rd16(buf, 52) != 64 || rd16(buf, 54) != 56 {
        return false;
    }
    let phnum = rd16(buf, 56) as usize;
    if phnum < 1 || 64 + 56 * phnum > 4096 {
        return false;
    }
    let ph0 = 64;
    if rd32(buf, ph0) != 4 || rd32(buf, ph0 + 4) & 4 == 0 {
        return false;
    }
    let note_off = rd64(buf, ph0 + 8) as usize;
    let note_filesz = rd64(buf, ph0 + 32) as usize;
    if note_off != 64 + 56 * phnum || note_off + note_filesz > 4096 {
        return false;
    }
    let want_types = [1u32, 3, 6, 2, 0x4649_4C65];
    let mut pos = note_off;
    for want_t in want_types {
        if pos + 20 > note_off + note_filesz {
            return false;
        }
        if rd32(buf, pos) != 5 || rd32(buf, pos + 8) != want_t || &buf[pos + 12..pos + 17] != b"CORE\0" {
            return false;
        }
        let descsz = rd32(buf, pos + 4) as usize;
        let ds = pos + 20;
        if ds + descsz > note_off + note_filesz {
            return false;
        }
        match want_t {
            1 => {
                if descsz != 336
                    || rd32(buf, ds) != signo
                    || rd32(buf, ds + 4) != 0x80
                    || rd16(buf, ds + 12) != signo as u16
                    || rd32(buf, ds + 32) != pid
                    || rd32(buf, ds + 36) != ppid
                {
                    return false;
                }
            }
            3 => {
                if descsz != 136 || rd32(buf, ds + 24) != pid || rd32(buf, ds + 28) != ppid || &buf[ds + 40..ds + 46] != b"aurora" {
                    return false;
                }
            }
            6 => {
                if descsz != 32 || rd64(buf, ds) != 6 || rd64(buf, ds + 8) != 4096 || rd64(buf, ds + 16) != 0 {
                    return false;
                }
            }
            2 => {
                if descsz != 512 {
                    return false;
                }
            }
            _ => {
                if descsz != 16 || rd64(buf, ds) != 0 || rd64(buf, ds + 8) != 4096 {
                    return false;
                }
            }
        }
        pos = ds + ((descsz + 3) & !3);
    }
    if pos != note_off + note_filesz {
        return false;
    }
    let mut loads = 0usize;
    let mut found_sentinel = false;
    for i in 1..phnum {
        let p = 64 + 56 * i;
        if rd32(buf, p) != 1 {
            return false;
        }
        let off = rd64(buf, p + 8);
        let va = rd64(buf, p + 16);
        let filesz = rd64(buf, p + 32);
        let memsz = rd64(buf, p + 40);
        if filesz != 4096 || memsz != 4096 || off % 4096 != 0 || va % 4096 != 0 || rd32(buf, p + 4) & 4 == 0 {
            return false;
        }
        if off + filesz > buf.len() as u64 {
            return false;
        }
        if va <= sentinel_va && sentinel_va + 8 <= va + 4096 {
            let at = off as usize + (sentinel_va - va) as usize;
            if rd64(buf, at) != sentinel {
                return false;
            }
            found_sentinel = true;
        }
        loads += 1;
    }
    let _ = loads;
    found_sentinel || (phnum == 1 && sentinel_va == 0)
}

static READ_BUF: crate::scratch::Scratch<[u8; coredump::CORE_BUF_BYTES]> =
    crate::scratch::Scratch::new([0u8; coredump::CORE_BUF_BYTES]);

fn remove_core_file() -> bool {
    let Some(_fsw) = crate::filesystem::fsw_lock::lock() else {
        return false;
    };
    let Ok(fs) = fs_rw::mount() else {
        return false;
    };
    let v = fs.bpb();
    match vfs_ro::unlink_in_dir(fs_rw::disk(), &v, v.root_cluster, b"CORE.DMP") {
        Ok(()) | Err(VfsError::NotFound) => true,
        Err(_) => false,
    }
}

fn core_file_exists() -> bool {
    match fs_rw::mount() {
        Ok(fs) => fs.lookup("/CORE.DMP").is_ok(),
        Err(_) => false,
    }
}

fn read_core_file(out: &mut [u8]) -> Option<usize> {
    let fs = fs_rw::mount().ok()?;
    let e = fs.lookup("/CORE.DMP").ok()?;
    let mut cur = fs.open(&e).ok()?;
    let mut done = 0usize;
    loop {
        if done >= out.len() {
            return None;
        }
        match fs.read(&mut cur, &mut out[done..]) {
            Ok(0) => return Some(done),
            Ok(n) => done += n,
            Err(_) => return None,
        }
    }
}

fn t_core_fmt_and_notes_body() -> bool {
    let regs: [u64; 27] = core::array::from_fn(|i| 0xA500_0000 + i as u64 * 33);
    let mut fx = [0u8; 512];
    for (i, b) in fx.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    let cands = [(0x1000u64, 0u8), (0x5000u64, 1u8), (0x7FFF_F000u64, 3u8)];
    let sentinel_va = 0x7FFF_F000u64 + 0x120;
    let mut out = [0u8; 4096 + 3 * 4096];
    let st = crate::sched::corefmt::build_core(
        &mut out,
        3,
        0x7FFF_F000,
        false,
        11,
        0x4321,
        0x44,
        &regs,
        &fx,
        &cands,
        &mut |va, dst| {
            for (i, b) in dst.iter_mut().enumerate() {
                *b = ((va / 4096 + i as u64) & 0xFF) as u8;
            }
            if va == 0x7FFF_F000 {
                dst[0x120..0x128].copy_from_slice(&SENTINEL_CORE.to_le_bytes());
            }
            true
        },
    );
    let Some(st) = st else {
        crate::log_fatal!("core-fmt: build_core 返回 None");
        return false;
    };
    if st.loads != 3 || st.truncated || st.bytes != out.len() {
        crate::log_fatal!("core-fmt: 统计不符 loads={} trunc={}", st.loads, st.truncated);
        return false;
    }
    let ok = verify_core_elf(&out, 11, 0x4321, 0x44, sentinel_va, SENTINEL_CORE);
    crate::log_info!("core-fmt: 独立解析结果={} loads={} bytes={}", ok, st.loads, st.bytes);
    ok
}

fn t_core_fmt_and_notes() -> bool {
    t_core_fmt_and_notes_body()
}

fn wait_task_done(g: usize, window_ticks: usize) -> bool {
    let budget = (window_ticks as u64).saturating_mul(20_000_000).min(2_000_000_000);
    apic::with_interrupts(|| {
        let t0 = tsc::now();
        while !matches!(sched::state_of(g), sched::TaskState::Done | sched::TaskState::Free)
            && tsc::now().wrapping_sub(t0) < budget
        {
            tsc::spin(20_000);
        }
        let _ = sched::wait_for_boot_task(300_000_000);
        matches!(sched::state_of(g), sched::TaskState::Done | sched::TaskState::Free)
    })
}

fn spin_window(tsc_cycles: u64) {
    apic::with_interrupts(|| {
        let t0 = tsc::now();
        while tsc::now().wrapping_sub(t0) < tsc_cycles {
            tsc::spin(20_000);
        }
        let _ = sched::wait_for_boot_task(300_000_000);
    });
}

fn spawn_in_job(job: u16, ppid: u16, mode: u64, write_sentinel: bool) -> Option<(usize, u16, u64, u64)> {
    let c = proc::proc_create_with_parent(job, ppid).ok()?;
    let loaded = match user::load(crate::ktests::common::SIGPROBE_ELF) {
        Ok(l) => l,
        Err(_) => {
            let _ = proc::proc_discard(c);
            return None;
        }
    };
    let stack_top = loaded.stack_top;
    let sentinel_va = stack_top - STACK_SENTINEL_OFF;
    if write_sentinel {
        user::write_at(sentinel_va, SENTINEL_CORE);
        if user::read_at(sentinel_va) != Some(SENTINEL_CORE) {
            let _ = proc::proc_discard(c);
            return None;
        }
    }
    let t = match sched::spawn_user_held(loaded.entry, stack_top, mode, loaded.owned) {
        Ok(t) => t,
        Err(_) => {
            let _ = proc::proc_discard(c);
            return None;
        }
    };
    if !matches!(proc::proc_attach_thread(c), Ok(())) {
        sched::release_task(t);
        let _ = sched::terminate_task(t);
        let _ = proc::proc_discard(c);
        return None;
    }
    if !sched::set_proc_id(t, c) || !sched::release_task(t) {
        let had_proc = sched::proc_id_of(t) != proc::NO_PROC;
        let _ = sched::terminate_task(t);
        let _ = drain_reap_for(t);
        if !had_proc {
            let _ = proc::proc_thread_exited(c, 1);
        }
        return None;
    }
    Some((t, c, sentinel_va, loaded.data_va))
}

fn t_core_real_ring3_body() -> bool {
    sched::init_boot_task();
    sched::start_workers();
    if fs_rw::mount().is_err() {
        crate::log_fatal!("core e2e: 读写 FAT32 卷不可挂载");
        return false;
    }
    let me = sched::current_id();
    let old_pid = sched::proc_id_of(me);
    let saved_mask = signal::mask_of(me);
    let job = match proc::job_create(None, 8, 128) {
        Ok(j) => j,
        Err(e) => {
            crate::log_fatal!("core e2e: job_create 失败 {:?}", e);
            return false;
        }
    };
    let ppid = match proc::proc_create(job) {
        Ok(p) => p,
        Err(e) => {
            let _ = proc::job_destroy(job);
            crate::log_fatal!("core e2e: proc_create 父进程失败 {:?}", e);
            return false;
        }
    };
    if !sched::set_proc_id(me, ppid) {
        let _ = proc::proc_discard(ppid);
        let _ = proc::job_destroy(job);
        crate::log_fatal!("core e2e: set_proc_id 到父进程失败");
        return false;
    }

    let timer_was_running = apic::timer_running();
    if !timer_was_running {
        if crate::clock::current().is_none() {
            crate::calibrate_clock_once();
        }
        let _ = apic::timer_start();
    }

    let mut ok = true;

    // ① Ignore（默认忽略 17）：不产 core，子任务继续活。
    let rm0 = remove_core_file();
    if !rm0 || core_file_exists() {
        ok = false;
    }
    if let Some((t, c, _, _)) = spawn_in_job(job, ppid, 1, false) {
        let d0 = coredump::dumped();
        let raised = signal::raise(t, 17);
        spin_window(30_000_000);
        let alive = !matches!(sched::state_of(t), sched::TaskState::Done | sched::TaskState::Free);
        let no_core = !core_file_exists() && coredump::dumped() == d0;
        signal::raise(t, 15);
        let ended = wait_task_done(t, 200);
        let drained = if ended { drain_reap_for(t) } else { false };
        let reaped = if ended { proc::proc_reap(c).is_ok() } else { false };
        crate::log_info!(
            "core e2e[ignore17]: raise={} alive={} no_core={} end={} drain={} reap={}",
            raised, alive, no_core, ended, drained, reaped
        );
        // `signal::raise` 对默认 Ignore 在入队阶段就丢弃并返回 false、累计 IGNORED —— 断言 `!raised`。
        ok = ok && !raised && alive && no_core && ended && drained && reaped;
    } else {
        crate::log_fatal!("core e2e[ignore17]: 子任务装载失败");
        ok = false;
    }

    // ② Terminate（15）：零 core 文件，退出码 143，父 SIGCHLD = CLD_KILLED(2)。
    if !remove_core_file() || core_file_exists() {
        ok = false;
    }
    if let Some((t, c, _, _)) = spawn_in_job(job, ppid, 1, false) {
        let d0 = coredump::dumped();
        let raised = signal::raise(t, 15);
        let ended = wait_task_done(t, 200);
        let info = signal::stored_siginfo(me);
        let exited = proc::proc_exit_code(c);
        let no_core = !core_file_exists() && coredump::dumped() == d0;
        let sig_ok = info.code() == signal::CLD_KILLED && info.child_status() == 15 && info.child_pid() == u32::from(c);
        let drained = if ended { drain_reap_for(t) } else { false };
        let reaped = if ended { proc::proc_reap(c).is_ok() } else { false };
        crate::log_info!(
            "core e2e[terminate15]: raise={} end={} exit={} no_core={} si_code={} si_status={} si_pid={} reap={}",
            raised, ended, exited, no_core, info.code(), info.child_status(), info.child_pid(), reaped
        );
        ok = ok
            && raised
            && ended
            && exited == 143
            && no_core
            && sig_ok
            && drained
            && reaped;
    } else {
        crate::log_fatal!("core e2e[terminate15]: 子任务装载失败");
        ok = false;
    }

    // ③ Core 但 Scratch 占用（写不了）：failed+1，仍按 128+6=134 收工，父 SIGCHLD 仍 CLD_DUMPED。
    if !remove_core_file() {
        ok = false;
    }
    if let Some((t, c, _, _)) = spawn_in_job(job, ppid, 1, false) {
        let d0 = coredump::dumped();
        let f0 = coredump::failed();
        let ended_in_busy = coredump::with_core_buf_busy_for_test(|| {
            signal::raise(t, 6);
            wait_task_done(t, 200)
        });
        let ended = match ended_in_busy {
            Some(v) => v,
            None => false,
        };
        let info = signal::stored_siginfo(me);
        let exited = proc::proc_exit_code(c);
        let f_fail = coredump::failed() == f0 + 1 && coredump::dumped() == d0;
        let sig_ok = info.code() == signal::CLD_DUMPED && info.child_status() == 6;
        let drained = if ended { drain_reap_for(t) } else { false };
        let reaped = if ended { proc::proc_reap(c).is_ok() } else { false };
        crate::log_info!(
            "core e2e[core-busy6]: end={} exit={} failed_inc={} si_code={} si_status={} reap={}",
            ended, exited, f_fail, info.code(), info.child_status(), reaped
        );
        ok = ok && ended && exited == 134 && f_fail && sig_ok && drained && reaped;
    } else {
        crate::log_fatal!("core e2e[core-busy6]: 子任务装载失败");
        ok = false;
    }

    // ④ 正向 Core（11 SIGSEGV）：真实写 `/CORE.DMP`，栈页哨兵在 PT_LOAD，CLD_DUMPED + status=11。
    // 最后执行，把 `/CORE.DMP` 留在卷上给宿主机第二台仪器独立解析。
    if !remove_core_file() || core_file_exists() {
        ok = false;
    }
    if let Some((t, c, sentinel_va, _)) = spawn_in_job(job, ppid, 1, true) {
        let d0 = coredump::dumped();
        let raised = signal::raise(t, 11);
        let ended = wait_task_done(t, 200);
        let info = signal::stored_siginfo(me);
        let exited = proc::proc_exit_code(c);
        let d_ok = coredump::dumped() == d0 + 1;
        // 显式在单次 Scratch 借用里完成读回 + 独立解析。
        let parsed_ok = matches!(
            READ_BUF.with(|buf| {
                match read_core_file(buf) {
                    Some(len) => verify_core_elf(&buf[..len], 11, u32::from(c), u32::from(ppid), sentinel_va, SENTINEL_CORE),
                    None => false,
                }
            }),
            Some(true)
        );
        let sig_ok = info.code() == signal::CLD_DUMPED
            && info.child_status() == 11
            && info.child_pid() == u32::from(c);
        crate::log_info!(
            "core: e2e-summary signo=11 expect_pid={} expect_ppid={} sentinel_va={} ok={}",
            c, ppid, sentinel_va, parsed_ok
        );
        crate::log_info!(
            "core e2e[core11]: raise={} end={} exit={} d_inc={} parsed_ok={} si_code={} si_status={} si_pid={}",
            raised, ended, exited, d_ok, parsed_ok, info.code(), info.child_status(), info.child_pid()
        );
        let drained = if ended { drain_reap_for(t) } else { false };
        let reaped = if ended { proc::proc_reap(c).is_ok() } else { false };
        ok = ok && raised && ended && exited == 139 && d_ok && parsed_ok && sig_ok && drained && reaped;
    } else {
        crate::log_fatal!("core e2e[core11]: 子任务装载失败");
        ok = false;
    }

    if !timer_was_running {
        apic::timer_stop().ok();
    }
    sched::set_proc_id(me, old_pid);
    signal::clear_task(me);
    signal::set_mask(me, saved_mask);
    let parent_clean = proc::proc_discard(ppid).is_ok();
    let job_clean = proc::job_destroy(job).is_ok();
    ok && parent_clean && job_clean
}

fn t_core_real_ring3_actions() -> bool {
    t_core_real_ring3_body()
}

ktest!(T_CORE_FMT_AND_NOTES, t_core_fmt_and_notes);
ktest!(T_CORE_REAL_RING3_ACTIONS, t_core_real_ring3_actions);
