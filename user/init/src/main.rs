#![no_std]
#![no_main]

use aurora_user_runtime as rt;
use rt::supervise::{State, Supervisor, POLL_MS};

static MSGS: [u8; 105] = *b"init: error=\ninit: done restarts= state= free_before= free_after=\n0123456789/INIT.SVC/STRESS.SVC/NOOP.ELF";
static STRESS_MSG: [u8; 36] = *b"stress: spawns= kills= procs= free=\n";
static COUNTERS_MSG: [u8; 23] = *b" rounds= tries= kills=\n";
static STRESS_EXE: [u8; 11] = *b"/STRESS.ELF";
static SLASH: [u8; 1] = *b"/";
static mut UNIT_BUF: [u8; 512] = [0; 512];

#[inline(never)]
fn msgs_base() -> u64 {
    let p: u64;
    // SAFETY: RIP 相对取址不访存；MSGS 是静态只读字节。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym MSGS, options(nomem, nostack, preserves_flags)); }
    p
}

#[inline(never)]
fn stress_base() -> u64 {
    let p: u64;
    // SAFETY: RIP 相对取址不访存；STRESS_MSG 是静态只读字节。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym STRESS_MSG, options(nomem, nostack, preserves_flags)); }
    p
}

#[inline(never)]
fn counters_base() -> u64 {
    let p: u64;
    // SAFETY: RIP 相对取址不访存；COUNTERS_MSG 是静态只读字节。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym COUNTERS_MSG, options(nomem, nostack, preserves_flags)); }
    p
}

fn msg(off: usize, len: usize) -> &'static [u8] {
    // SAFETY: 本文件常量范围恒在 MSGS 内。
    unsafe { core::slice::from_raw_parts((msgs_base() + off as u64) as *const u8, len) }
}

fn stress_msg(off: usize, len: usize) -> &'static [u8] {
    // SAFETY: 本文件常量范围恒在 STRESS_MSG 内。
    unsafe { core::slice::from_raw_parts((stress_base() + off as u64) as *const u8, len) }
}

fn counters_msg(off: usize, len: usize) -> &'static [u8] {
    // SAFETY: 本文件常量范围恒在 COUNTERS_MSG 内。
    unsafe { core::slice::from_raw_parts((counters_base() + off as u64) as *const u8, len) }
}

fn next_random(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    *seed
}

#[inline(never)]
fn is_stress(args: Option<&[u8]>) -> bool {
    let p: u64;
    // SAFETY: RIP 相对取址不访存；STRESS_EXE 是静态只读字节。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym STRESS_EXE, options(nomem, nostack, preserves_flags)); }
    // SAFETY: 长度按 STRESS_EXE 常量。
    let path = unsafe { core::slice::from_raw_parts(p as *const u8, 11) };
    args.and_then(|a| a.split(|&b| b == 0).next()) == Some(path)
}

#[inline(never)]
fn slash() -> &'static [u8] {
    let p: u64;
    // SAFETY: RIP 相对取址不访存；SLASH 是静态只读字节。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym SLASH, options(nomem, nostack, preserves_flags)); }
    // SAFETY: 长度按 SLASH 常量。
    unsafe { core::slice::from_raw_parts(p as *const u8, 1) }
}

#[inline(never)]
fn unit_buf() -> &'static mut [u8] {
    let p: *mut u8;
    // SAFETY: RIP 相对取址；init 单线程独占 UNIT_BUF。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym UNIT_BUF, options(nomem, nostack, preserves_flags)); }
    // SAFETY: 同上，长度按静态数组常量。
    unsafe { core::slice::from_raw_parts_mut(p, 512) }
}

fn put_u64(out: rt::Handle, mut v: u64) {
    let mut b = [0u8; 20];
    let mut n = 0usize;
    loop {
        if let Some(slot) = b.get_mut(n) { *slot = b'0' + (v % 10) as u8; }
        n += 1;
        v /= 10;
        if v == 0 { break; }
    }
    while n > 0 {
        n -= 1;
        if let Some(one) = b.get(n..n + 1) { let _ = rt::console_write(out, one); }
    }
}

fn free_pages() -> Result<u64, rt::RTError> {
    let r = rt::sysinfo()?;
    let mut v = 0u64;
    let mut i = 0usize;
    while i < 8 { v |= u64::from(r[24 + i]) << (8 * i); i += 1; }
    Ok(v)
}

fn job_processes(job: rt::Handle) -> Result<u32, rt::RTError> {
    let mut b = [0u8; rt::PROC_RECORD_LEN * 8];
    let mut cur = 0u32;
    let mut total = 0u32;
    loop {
        let (next, n) = rt::proc_enum(job, cur, &mut b)?;
        total += n;
        if next == 0 { return Ok(total); }
        cur = next;
    }
}

#[no_mangle]
pub extern "C" fn _start(si_va: u64) -> ! {
    // SAFETY: si_va 来自内核校验过的 StartupInfo。
    let out = unsafe { rt::handle_of_role(si_va, rt::ROLE_LOG) };
    // SAFETY: 同上。
    let self_proc = unsafe { rt::find_role(si_va, rt::ROLE_SELF_PROC) };
    // SAFETY: 同上。
    let job = unsafe { rt::handle_of_role(si_va, rt::ROLE_JOB) };
    let (Some(out), Some(self_proc), Some(job)) = (out, self_proc, job) else { rt::exit(10) };
    // SAFETY: si_va 来自内核校验过的 StartupInfo。
    let args = unsafe { rt::args_at(si_va) };
    let stress = is_stress(args);
    let unit_path = if stress { msg(85, 11) } else { msg(76, 9) };
    let target_restarts = if stress { 1000u32 } else { 10u32 };
    let sleep_start = match rt::uptime_us() { Ok(v) => v, Err(_) => rt::exit(16) };
    if Supervisor::nap(self_proc, 10).is_err() { rt::exit(17); }
    let slept_us = match rt::uptime_us() { Ok(v) => v.wrapping_sub(sleep_start), Err(_) => rt::exit(16) };
    if slept_us < 5_000 {
        let _ = rt::console_write(out, msg(0, 13));
        put_u64(out, slept_us);
        rt::exit(29);
    }
    let procs_before = match job_processes(job) { Ok(v) => v, Err(_) => rt::exit(12) };
    let n = match rt::exec::read_small(unit_path, unit_buf()) { Ok(v) => v, Err(e) => { let _ = rt::console_write(out, msg(0, 13)); put_u64(out, e.0 as u64); rt::exit(13) } };
    let parsed = match unit_buf().get(..n) { Some(b) => host_svc::parse_unit(b), None => rt::exit(14) };
    let unit = match parsed { Ok(u) => u, Err(_) => rt::exit(14) };
    let mut sup = Supervisor::new(out, job);
    if sup.add(unit).is_err() { rt::exit(15); }
    let mut now = match rt::uptime_us() { Ok(v) => v / 1000, Err(_) => rt::exit(16) };
    sup.start_all(now);
    if !sup.svc(0).is_some_and(|s| s.state() == State::Running) {
        if let Some(e) = sup.last_error() {
            let _ = rt::console_write(out, msg(0, 13));
            put_u64(out, e.0 as u64);
        }
        rt::exit(19);
    }
    // 帧框基线取**稳态**：服务已经跑起来之后再取，两次相隔 10ms 取大者。
    //
    // 旧写法在 `start_all` **之前**取，于是 `after >= before` 实际要求"被杀掉那个服务的全部
    // footprint（含装载它时进页缓存的 ELF 页）都还回来"——那不是泄漏判据。同一份代码的
    // 10000 spawn / 1000 kill 长压跑完 `free=` 前后逐字相同（run-19938 起 8 条），拆解不漏。
    // 现在两格都是"服务活着的稳态"，差才是这 10 次重启漏的量。
    let mut before = match free_pages() { Ok(v) => v, Err(e) => { let _ = rt::console_write(out, msg(0, 13)); put_u64(out, e.0 as u64); rt::exit(11) } };
    if Supervisor::nap(self_proc, 10).is_err() { rt::exit(21); }
    before = before.max(free_pages().unwrap_or(0));
    let mut rounds = 0u32;
    let mut kill_attempts = 0u32;
    let mut kills = 0u32;
    let mut rng = 0x4d595df4d0f33173u64;
    while rounds < 200_000 {
        if let Some(s) = sup.svc(0) {
            if s.state() == State::Running && s.running_for(now) >= 100
                && ((!stress && rounds % 5 == 0)
                    || (stress && rounds >= 3 && next_random(&mut rng) % 7 == 0))
            {
                kill_attempts += 1;
                if rt::process_kill(s.proc()).is_ok() { kills += 1; }
            }
        }
        sup.tick(now);
        if sup.svc(0).is_some_and(|s| s.restarts() >= target_restarts) { break; }
        if Supervisor::nap(self_proc, POLL_MS).is_err() { rt::exit(17); }
        now = match rt::uptime_us() { Ok(v) => v / 1000, Err(_) => rt::exit(18) };
        rounds += 1;
    }
    if Supervisor::nap(self_proc, 20).is_err() { rt::exit(21); }
    // 这一格也在**服务还活着**时取：与上面的 before 同一个稳态（见那段注释）。
    let mut after = free_pages().unwrap_or(0);
    let mut settle = 0u32;
    while settle < 100 && after < before {
        if Supervisor::nap(self_proc, 10).is_err() { rt::exit(21); }
        after = after.max(free_pages().unwrap_or(0));
        settle += 1;
    }
    let reaped = sup.kill(0).unwrap_or(false);
    let procs_after = job_processes(job).unwrap_or(u32::MAX);
    let restarts = sup.svc(0).map_or(0, |s| s.restarts());
    if restarts < target_restarts {
        let _ = rt::console_write(out, msg(0, 13));
        put_u64(out, sup.last_error().map_or(0, |e| e.0 as u64));
        let _ = rt::console_write(out, counters_msg(0, 8));
        put_u64(out, u64::from(rounds));
        let _ = rt::console_write(out, counters_msg(8, 7));
        put_u64(out, u64::from(kill_attempts));
        let _ = rt::console_write(out, counters_msg(15, 7));
        put_u64(out, u64::from(kills));
        let _ = rt::console_write(out, counters_msg(22, 1));
        let _ = rt::console_write(out, msg(13, 20));
        put_u64(out, u64::from(restarts));
        let _ = rt::console_write(out, msg(33, 7));
        put_u64(out, sup.svc(0).map_or(99, |s| s.state() as u8) as u64);
        rt::exit(19);
    }
    let mut spawn_done = 0u32;
    let mut spawn_before = after;
    let mut spawn_after = after;
    let mut procs_after_spawn = procs_after;
    if stress {
        spawn_before = match free_pages() { Ok(v) => v, Err(_) => rt::exit(22) };
        let noop = msg(96, 9);
        let loaded = match rt::exec::load(noop) { Ok(v) => v, Err(_) => rt::exit(23) };
        while spawn_done < 10_000 {
            let attr = rt::exec::SpawnAttr { argv: &[noop], handles: &[], stack_pages: 1 };
            let proc = match rt::exec::spawn_ref(&loaded, job, &attr) {
                Ok(v) => v,
                Err(_) => { rt::exec::close_segs(&loaded.segs, loaded.img.nseg); rt::exit(24); }
            };
            match rt::exec::wait_and_reap(proc, 1_000) {
                Ok(Some(0)) => {}
                result => {
                    let code = match result { Ok(Some(c)) => u64::from(c), Ok(None) => 999, Err(e) => e.0 as u64 };
                    let _ = rt::console_write(out, stress_msg(0, 15));
                    put_u64(out, u64::from(spawn_done));
                    let _ = rt::console_write(out, msg(0, 13));
                    put_u64(out, code);
                    rt::exec::close_segs(&loaded.segs, loaded.img.nseg);
                    rt::exit(25);
                }
            }
            spawn_done += 1;
        }
        rt::exec::close_segs(&loaded.segs, loaded.img.nseg);
        spawn_after = match free_pages() { Ok(v) => v, Err(_) => rt::exit(26) };
        procs_after_spawn = job_processes(job).unwrap_or(u32::MAX);
        let _ = rt::console_write(out, stress_msg(0, 15));
        put_u64(out, u64::from(spawn_done));
        let _ = rt::console_write(out, stress_msg(15, 7));
        put_u64(out, u64::from(kills));
        let _ = rt::console_write(out, stress_msg(22, 7));
        put_u64(out, u64::from(procs_before));
        let _ = rt::console_write(out, slash());
        put_u64(out, u64::from(procs_after_spawn));
        let _ = rt::console_write(out, stress_msg(29, 6));
        put_u64(out, spawn_before);
        let _ = rt::console_write(out, slash());
        put_u64(out, spawn_after);
        let _ = rt::console_write(out, stress_msg(35, 1));
    } else {
        let _ = rt::console_write(out, msg(13, 20));
        put_u64(out, u64::from(restarts));
        let _ = rt::console_write(out, msg(33, 7));
        put_u64(out, sup.svc(0).map_or(99, |s| s.state() as u8) as u64);
        let _ = rt::console_write(out, msg(40, 13));
        put_u64(out, before);
        let _ = rt::console_write(out, msg(53, 13));
        put_u64(out, after);
    }
    let ok = restarts >= target_restarts && kills >= target_restarts && reaped && procs_after == procs_before && after >= before
        && (!stress || (spawn_done == 10_000 && procs_after_spawn == procs_before && spawn_after >= spawn_before));
    rt::exit(if ok { 0 } else { 20 });
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { rt::exit(2) }
