#![no_std]
#![no_main]

use aurora_user_runtime as rt;
use core::sync::atomic::{AtomicBool, Ordering};

static mut A: [u8; 4096] = [0; 4096];
static mut B: [u8; 4096] = [0; 4096];
#[no_mangle]
static PIPE_SEEN: AtomicBool = AtomicBool::new(false);
static MSG: [u8; 30] = *b"pipeprobe: ok\npipeprobe: fail\n";

extern "C" { fn aurora_pipe_handler(sig: u64); }
core::arch::global_asm!(
    ".global aurora_pipe_handler",
    "aurora_pipe_handler:",
    "mov byte ptr [rip + PIPE_SEEN], 1",
    "mov eax, 68",
    "xor edi, edi",
    "xor esi, esi",
    "xor edx, edx",
    "xor r10d, r10d",
    "int 0x80",
    "ud2",
);

#[inline(never)]
fn msg(off: usize, len: usize) -> &'static [u8] {
    let p: *const u8;
    // SAFETY: RIP 相对取址；MSG 是自家静态只读数组。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym MSG, options(nomem, nostack, preserves_flags)); }
    // SAFETY: 偏移/长度由本文件常量给出，恒在 MSG 内。
    unsafe { core::slice::from_raw_parts(p.add(off), len) }
}

fn a() -> &'static mut [u8; 4096] {
    let p: *mut u8;
    // SAFETY: RIP 相对取址；A 是自家静态数组，程序单线程。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym A, options(nomem, nostack, preserves_flags)); }
    // SAFETY: 单线程独占 A。
    unsafe { &mut *p.cast::<[u8; 4096]>() }
}

fn b() -> &'static mut [u8; 4096] {
    let p: *mut u8;
    // SAFETY: RIP 相对取址；B 是自家静态数组，程序单线程。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym B, options(nomem, nostack, preserves_flags)); }
    // SAFETY: 单线程独占 B。
    unsafe { &mut *p.cast::<[u8; 4096]>() }
}

fn pattern(buf: &mut [u8], start: usize) {
    let mut i = 0usize;
    while i < buf.len() {
        if let Some(s) = buf.get_mut(i) { *s = ((start + i) % 251) as u8; }
        i += 1;
    }
}

fn same(buf: &[u8], start: usize) -> bool {
    let mut i = 0usize;
    while i < buf.len() {
        if buf.get(i).copied() != Some(((start + i) % 251) as u8) { return false; }
        i += 1;
    }
    true
}

#[no_mangle]
pub extern "C" fn _start(si_va: u64) -> ! {
    // SAFETY: si_va 来自内核校验过的 StartupInfo。
    let out = unsafe { rt::handle_of_role(si_va, rt::ROLE_LOG) };
    let Some(out) = out else { rt::exit(10) };
    let mut ok = true;
    let fds = match rt::pipe2(rt::O_NONBLOCK) { Ok(v) => v, Err(_) => rt::exit(11) };
    ok &= rt::fcntl(fds[0], 3, 0) == Ok(rt::O_NONBLOCK);
    ok &= rt::fd_read(fds[0], &mut b()[..1]) == Err(rt::RTError::AGAIN);
    pattern(a(), 0);
    ok &= rt::fd_write(fds[1], a()) == Ok(4096);
    let one = [1u8; 1];
    ok &= rt::fd_write(fds[1], &one) == Err(rt::RTError::AGAIN);
    ok &= rt::fd_read(fds[0], &mut b()[..3000]) == Ok(3000);
    ok &= same(&b()[..3000], 0);
    b().fill(b'Z');
    ok &= rt::fd_write(fds[1], &b()[..1000]) == Ok(1000);
    ok &= rt::dup2(fds[0], 10) == Ok(10);
    ok &= rt::fd_read(10, &mut b()[..2096]) == Ok(2096);
    ok &= same(&b()[..1096], 3000);
    ok &= b()[1096..2096].iter().all(|&x| x == b'Z');
    ok &= rt::fd_close(fds[1]).is_ok();
    ok &= rt::fd_read(10, &mut b()[..1]) == Ok(0);
    ok &= rt::fd_close(10).is_ok();

    let p = match rt::pipe2(0) { Ok(v) => v, Err(_) => rt::exit(12) };
    ok &= rt::fd_close(p[0]).is_ok();
    let handler: u64;
    // SAFETY: RIP 相对取自家 aurora_pipe_handler 函数地址，不访存。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) handler, sym = sym aurora_pipe_handler, options(nomem, nostack, preserves_flags)); }
    // SAFETY: handler 是上面取得的用户态函数地址，信号 13 有效。
    ok &= unsafe { rt::sigaction_addr(13, handler) }.is_ok();
    ok &= rt::fd_write(p[1], &one) == Err(rt::RTError::PIPE);
    ok &= PIPE_SEEN.load(Ordering::Acquire);
    ok &= rt::fd_close(p[1]).is_ok();
    ok &= rt::pipe2(1).is_err();
    ok &= rt::fcntl(p[1], 4, rt::O_NONBLOCK).is_err();

    PIPE_SEEN.store(false, Ordering::Release);
    let q = match rt::pipe2(0) { Ok(v) => v, Err(_) => rt::exit(13) };
    let old_stderr = match rt::fd_lookup(2) { Ok(v) => v, Err(_) => rt::exit(14) };
    ok &= rt::dup2(q[1], 2) == Ok(2);
    ok &= rt::handle_close(old_stderr) == Err(rt::RTError::BADHANDLE);
    ok &= rt::fd_close(q[0]).is_ok();
    ok &= rt::fd_write(q[1], &one) == Err(rt::RTError::PIPE);
    ok &= PIPE_SEEN.load(Ordering::Acquire);
    ok &= rt::fd_close(2).is_ok();
    ok &= rt::fd_close(q[1]).is_ok();

    if ok {
        let _ = rt::console_write(out, msg(0, 14));
        rt::exit(0);
    }
    let _ = rt::console_write(out, msg(14, 16));
    rt::exit(20)
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { rt::exit(2) }
