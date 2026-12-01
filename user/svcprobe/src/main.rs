#![no_std]
#![no_main]

use aurora_user_runtime as rt;

static MSG: [u8; 10] = *b"svc:boot \n";

#[inline(never)]
fn msg_base() -> u64 {
    let p: u64;
    // SAFETY: RIP 相对取址不访存；MSG 是静态只读字节。
    unsafe { core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym MSG, options(nomem, nostack, preserves_flags)); }
    p
}

#[no_mangle]
pub extern "C" fn _start(si_va: u64) -> ! {
    // SAFETY: si_va 由内核 StartupInfo 契约提供，角色读取范围由运行时夹在一页内。
    let args = unsafe { rt::args_at(si_va) };
    if args.and_then(|a| a.split(|&b| b == 0).next()) == Some(b"/NOOP.ELF".as_slice()) {
        rt::exit(0);
    }
    // SAFETY: 同上。
    let self_proc = unsafe { rt::find_role(si_va, rt::ROLE_SELF_PROC) };
    // SAFETY: 同上。
    let out = unsafe { rt::handle_of_role(si_va, rt::ROLE_STDOUT) }
        .or_else(|| unsafe { rt::handle_of_role(si_va, rt::ROLE_LOG) });
    if let (Some(h), Some(o)) = (self_proc, out) {
        // SAFETY: 固定 9 字节前缀位于 MSG 内。
        let m = unsafe { core::slice::from_raw_parts(msg_base() as *const u8, 9) };
        let _ = rt::console_write(o, m);
        if let Some(seq) = args.and_then(|a| a.split(|&b| b == 0).nth(1)) {
            let _ = rt::console_write(o, seq);
        }
        // SAFETY: MSG 最后一个字节是换行。
        let nl = unsafe { core::slice::from_raw_parts((msg_base() + 9) as *const u8, 1) };
        let _ = rt::console_write(o, nl);
        loop {
            if rt::sleep_ms(h, 10).is_err() { rt::exit(2); }
        }
    }
    rt::exit(1)
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { rt::exit(2) }
