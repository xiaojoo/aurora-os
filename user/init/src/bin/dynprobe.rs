//! ADR-893（S2.5a）：动态链接端到端探针（不内嵌，经 init= 从盘根启动）。
//!
//! 装载 /MAIN.DYN（ET_DYN + PT_INTERP="/INTERP.STUB"）→ spawn_dyn 布 Linux 初始栈/auxv
//! → 跳解释器入口。INTERP.STUB 校验 auxv 四值（AT_BASE/AT_ENTRY/AT_PHDR/AT_PAGESZ）
//! 后 exit(0)；任一不符 exit(100+i)。本探针等子进程退出码 0 即打见证行并 exit(0)。
//! 真实 musl ld.so 的端到端归 S2.5b/c（tools/s5 动态管线）。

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
    // SAFETY: si_va 是内核映射的只读 StartupInfo 页（同 p2init）。
    let job = unsafe { rt::handle_of_role(si_va, rt::ROLE_JOB) };
    let out = unsafe { rt::handle_of_role(si_va, rt::ROLE_LOG) };
    let (Some(job_h), Some(out_h)) = (job, out) else {
        rt::exit(10);
    };
    say(out_h, b"dynprobe: S2.5a dynamic-link probe\n");
    // 分段诊断：主镜像与解释器分别装载（定位 load_dyn 失败点）。
    match rt::exec::load(b"/MAIN.DYN") {
        Ok(l) => {
            say(out_h, b"dynprobe: main load ok\n");
            rt::exec::close_segs(&l.segs, l.img.nseg);
        }
        Err(_) => {
            say(out_h, b"dynprobe: main load FAIL\n");
            rt::exit(94);
        }
    }
    match rt::exec::load_interp(b"/INTERP.STUB") {
        Ok(l) => {
            say(out_h, b"dynprobe: interp load ok\n");
            rt::exec::close_segs(&l.segs, l.img.nseg);
        }
        Err(e) => {
            say(out_h, b"dynprobe: interp load FAIL\n");
            rt::exit(100 + (-e.0) as u64);
        }
    }
    let dl = match rt::exec::load_dyn(b"/MAIN.DYN") {
        Ok(d) => d,
        Err(e) => {
            say(out_h, b"dynprobe: load_dyn failed err=");
            let mut tmp = [0u8; 24];
            let mut i = tmp.len();
            let mut u = e.0;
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
            rt::exit(90);
        }
    };
    let argv: [&[u8]; 1] = [b"/MAIN.DYN"];
    let handles = [rt::exec::SpawnHandle {
        role: rt::ROLE_LOG,
        handle: out_h,
        rights: rt::RIGHT_READ | rt::RIGHT_WRITE | rt::RIGHT_TRANSFER,
    }];
    let proc = match rt::exec::spawn_dyn(
        &dl,
        job_h,
        &rt::exec::SpawnAttr { argv: &argv, handles: &handles, stack_pages: 4 },
    ) {
        Ok(p) => p,
        Err(_) => {
            say(out_h, b"dynprobe: spawn_dyn failed\n");
            rt::exit(91);
        }
    };
    match rt::exec::wait_and_reap(proc, 20_000) {
        Ok(Some(0)) => {
            say(out_h, b"dynprobe: DYNLINK-E2E-OK\n");
            // 第二案例：非对齐段（证明 rt 页圆整 lead>0 路径）。
            let dl2 = match rt::exec::load_dyn(b"/MAIN2.DYN") {
                Ok(d) => d,
                Err(_) => {
                    say(out_h, b"dynprobe: MAIN2 load failed\n");
                    rt::exit(96);
                }
            };
            let proc2 = match rt::exec::spawn_dyn(
                &dl2,
                job_h,
                &rt::exec::SpawnAttr { argv: &argv, handles: &handles, stack_pages: 4 },
            ) {
                Ok(p) => p,
                Err(_) => {
                    say(out_h, b"dynprobe: MAIN2 spawn failed\n");
                    rt::exit(97);
                }
            };
            match rt::exec::wait_and_reap(proc2, 20_000) {
                Ok(Some(0)) => {
                    say(out_h, b"dynprobe: DYNLINK-NA-OK\n");
                    rt::exit(0);
                }
                _ => {
                    say(out_h, b"dynprobe: MAIN2 child failed\n");
                    rt::exit(98);
                }
            }
        }
        Ok(Some(code)) => {
            say(out_h, b"dynprobe: interp exit nonzero\n");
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
            say(out_h, b"dynprobe: wait timeout/err\n");
            rt::exit(93);
        }
    }
}