//! ADR-893 S2.5c：真实 musl 动态 hello 端到端探针。
//! 装载 /hello_dyn.elf（PIE + PT_INTERP=/lib/ld-musl-x86_64.so.1 + DT_NEEDED=libc.so），
//! ld-musl 在用户态自重定位并加载 libc.so，hello 经 musl printf 打 DYN-MUSL-HELLO-OK。
//! 本探针等子进程退出 0 即打 MUSL-DYN-OK。

#![no_std]
#![no_main]

use aurora_user_runtime as rt;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

fn say(out: u64, b: &[u8]) {
    let _ = rt::console_write(out, b);
}

#[no_mangle]
pub extern "C" fn _start(si_va: u64) -> ! {
    // SAFETY: 内核映射的只读 StartupInfo 页。
    let job = unsafe { rt::handle_of_role(si_va, rt::ROLE_JOB) };
    let out = unsafe { rt::handle_of_role(si_va, rt::ROLE_LOG) };
    let (Some(job_h), Some(out_h)) = (job, out) else {
        rt::exit(10);
    };
    say(out_h, b"muslprobe: S2.5c real musl dynamic probe\n");
    let dl = match rt::exec::load_dyn(b"/hello_dyn.elf") {
        Ok(d) => d,
        Err(_) => {
            say(out_h, b"muslprobe: load_dyn failed\n");
            rt::exit(90);
        }
    };
    let argv: [&[u8]; 1] = [b"/hello_dyn.elf"];
    let handles = [rt::exec::SpawnHandle {
        role: rt::ROLE_LOG,
        handle: out_h,
        rights: rt::RIGHT_READ | rt::RIGHT_WRITE | rt::RIGHT_TRANSFER,
    }];
    let proc = match rt::exec::spawn_dyn(
        &dl,
        job_h,
        &rt::exec::SpawnAttr { argv: &argv, handles: &handles, stack_pages: 8 },
    ) {
        Ok(p) => p,
        Err(e) => {
            say(out_h, b"muslprobe: spawn_dyn failed err=");
            let mut tmp = [0u8; 24];
            let mut i = tmp.len();
            let mut u = (e.0 as i64).unsigned_abs();
            if u == 0 {
                i -= 1;
                tmp[i] = b'0';
            }
            while u > 0 {
                i -= 1;
                tmp[i] = b'0' + (u % 10) as u8;
                u /= 10;
            }
            say(out_h, b"-");
            say(out_h, &tmp[i..]);
            say(out_h, b"\n");
            rt::exit(91);
        }
    };
    match rt::exec::wait_and_reap(proc, 30_000) {
        Ok(Some(0)) => {
            say(out_h, b"muslprobe: MUSL-DYN-OK\n");
            rt::exit(0);
        }
        Ok(Some(code)) => {
            say(out_h, b"muslprobe: child exit nonzero\n");
            let mut tmp = [0u8; 24];
            let mut i = tmp.len();
            let mut u = code;
            if u == 0 {
                i -= 1;
                tmp[i] = b'0';
            }
            while u > 0 {
                i -= 1;
                tmp[i] = b'0' + (u % 10) as u8;
                u /= 10;
            }
            say(out_h, &tmp[i..]);
            say(out_h, b"\n");
            rt::exit(92);
        }
        _ => {
            say(out_h, b"muslprobe: wait timeout/err\n");
            rt::exit(93);
        }
    }
}