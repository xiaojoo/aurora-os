#![no_std]
#![no_main]

use aurora_user_runtime as rt;

#[no_mangle]
pub extern "C" fn _start(si_va: u64) -> ! {
    // SAFETY: StartupInfo 由内核 16 号校验并映射为 user+只读。
    let console = match unsafe { rt::find_console(si_va) } {
        Some(h) => h,
        None => rt::exit(2),
    };
    // SAFETY: argv 区由内核校验在 SI 页内且不与句柄表重叠。
    let args = match unsafe { rt::args_at(si_va) } {
        Some(a) => a,
        None => rt::exit(3),
    };
    let mut start = 0usize;
    let mut i = 0usize;
    while i <= args.len() {
        let end = i == args.len() || args.get(i) == Some(&0);
        if end {
            if i > start {
                match args.get(start..i) {
                    Some(arg) => {
                        if rt::console_write(console, arg).is_err() {
                            rt::exit(4);
                        }
                        let nl = [b'\n'];
                        if rt::console_write(console, &nl).is_err() {
                            rt::exit(4);
                        }
                    }
                    None => rt::exit(5),
                }
            }
            start = i + 1;
        }
        i += 1;
    }
    rt::exit(0)
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    rt::exit(6)
}
