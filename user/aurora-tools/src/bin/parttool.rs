#![no_std]
#![no_main]

use aurora_tools as tools;
use aurora_user_runtime as rt;
use tools::out::{ConsoleOut, Out};

#[no_mangle]
pub extern "C" fn _start(si_va: u64) -> ! {
    // SAFETY: si_va 由内核 process_start 映射并校验为 user+只读 StartupInfo 页。
    let console = match unsafe { rt::find_console(si_va) } {
        Some(h) => h,
        None => rt::exit(2),
    };
    // SAFETY: 同 `find_console`，si_va 指向内核校验过的 SI 页。
    let blob = match unsafe { rt::args_at(si_va) } {
        Some(v) => v,
        None => &[][..],
    };
    let mut tokens: [&[u8]; 24] = [&[][..]; 24];
    let n = tools::args::split_argv(blob, &mut tokens);
    let mut out = ConsoleOut { handle: console };
    let code = tools::parttool_main(&tokens[..n], &mut out as &mut dyn Out);
    rt::exit(u64::from(code))
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    rt::exit(6)
}