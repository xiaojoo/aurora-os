//! ADR-889：从 AuroraFS 根卷 `/sbin/init` 启动的 PID1（不内嵌进内核）。
//!
//! 判据链：
//! ① 读根文件系统 `/etc/MOTD.TXT` 并与预置内容逐字节一致；
//! ② 在根目录写 `/P2INIT.TXT` + `fsync`（98 号）落 COW 盘事务，重开读回逐字节一致；
//! ③ 经 22/10 号从根命名空间装载 `/bin/busybox` 并运行 `echo P2_BUSYBOX_FROM_DISK_OK`，等子进程退出码 0。
//! 三步全过打印 `p2-init: VERDICT PASS` 并退出 0，否则打印 FAIL 并退出非 0。
//! 链接纪律与 `user/shell` 相同（PIC + `-no-pie` + `user/shell/link.ld`，静态 ET_EXEC、无 PT_INTERP）。

#![no_std]
#![no_main]

use aurora_user_runtime as rt;

const MOTD_EXPECT: &[u8] = b"AuroraFS rootfs MOTD: P2 disk init\n";
const MARKER: &[u8] = b"P2_INIT_WROTE_THIS_ON_DISK\n";
const BB_PATH: &[u8] = b"/bin/busybox";

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// 既有 98 号 `SYS_FSYNC` 的本地封装（参数为句柄而非 fd）。放在本 bin 而不改 `lib.rs`，
/// 避免 `aurora-user-runtime` 库字节变化连带改写 `shell.elf`/`heapprobe.elf` 等内嵌夹具。
fn file_fsync(h: u64) -> Result<(), ()> {
    let ret: i64;
    // SAFETY: 98 号 ABI 只把句柄值 h 放在 rdi，无用户指针参数；int 0x80 经内核中断门往返，iretq 恢复 flags。
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") 98u64 => ret,
            in("rdi") h,
            in("rsi") 0u64,
            in("rdx") 0u64,
            in("r10") 0u64,
            options(preserves_flags)
        );
    }
    if ret < 0 { Err(()) } else { Ok(()) }
}

fn say(out: u64, bytes: &[u8]) {
    let _ = rt::console_write(out, bytes);
}

fn report_step(out: u64, label: &[u8], ok: bool) {
    say(out, b"p2-init: step ");
    say(out, label);
    say(out, if ok { b" ok=true\n" } else { b" ok=false\n" });
}

fn read_exact_path(path: &[u8], expect: &[u8]) -> bool {
    let Ok(h) = rt::file_open(path, 0) else { return false };
    let mut buf = [0u8; 256];
    if expect.len() > buf.len() {
        let _ = rt::handle_close(h);
        return false;
    }
    let mut got = 0usize;
    while got < expect.len() {
        match rt::file_read(h, &mut buf[got..expect.len()]) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
    }
    let _ = rt::handle_close(h);
    got == expect.len() && &buf[..got] == expect
}

fn write_and_verify_marker() -> bool {
    let Ok(hw) = rt::file_open(b"/P2INIT.TXT", rt::OPEN_WRITE) else { return false };
    let w_ok = matches!(rt::file_write(hw, MARKER), Ok(n) if n == MARKER.len() as u64);
    let sync_ok = file_fsync(hw).is_ok();
    let _ = rt::handle_close(hw);
    w_ok && sync_ok && read_exact_path(b"/P2INIT.TXT", MARKER)
}

fn say_i64(out: u64, v: i64) {
    let mut tmp = [0u8; 24];
    let mut i = tmp.len();
    let neg = v < 0;
    let mut u = if neg { (v as u64).wrapping_neg() } else { v as u64 };
    if u == 0 {
        i -= 1;
        tmp[i] = b'0';
    }
    while u > 0 {
        i -= 1;
        tmp[i] = b'0' + (u % 10) as u8;
        u /= 10;
    }
    if neg {
        i -= 1;
        tmp[i] = b'-';
    }
    say(out, &tmp[i..]);
}

fn run_busybox(job: u64, out: u64, args: &[&[u8]]) -> bool {
    let loaded = match rt::exec::load(BB_PATH) {
        Ok(l) => l,
        Err(e) => {
            say(out, b"p2-init: busybox load failed err=");
            say_i64(out, e.0);
            say(out, b"\n");
            return false;
        }
    };
    say(out, b"p2-init: busybox loaded bytes=");
    say_i64(out, loaded.bytes as i64);
    say(out, b"\n");
    let mut argv_storage: [&[u8]; 8] = [BB_PATH, b"", b"", b"", b"", b"", b"", b""];
    let n = args.len().min(7);
    for i in 0..n {
        argv_storage[i + 1] = args[i];
    }
    let argv = &argv_storage[..n + 1];
    let handles = [rt::exec::SpawnHandle {
        role: rt::ROLE_LOG,
        handle: out,
        rights: rt::RIGHT_READ | rt::RIGHT_WRITE | rt::RIGHT_TRANSFER,
    }];
    let spawned = rt::exec::spawn(
        loaded,
        job,
        &rt::exec::SpawnAttr { argv, handles: &handles, stack_pages: 4 },
    );
    let proc = match spawned {
        Ok(p) => p,
        Err(e) => {
            say(out, b"p2-init: busybox spawn failed err=");
            say_i64(out, e.0);
            say(out, b"\n");
            return false;
        }
    };
    match rt::exec::wait_and_reap(proc, 30_000) {
        Ok(Some(code)) => {
            say(out, b"p2-init: busybox exit=");
            say_i64(out, code as i64);
            say(out, b"\n");
            code == 0
        }
        Ok(None) => {
            say(out, b"p2-init: busybox wait timeout\n");
            false
        }
        Err(e) => {
            say(out, b"p2-init: busybox wait err=");
            say_i64(out, e.0);
            say(out, b"\n");
            false
        }
    }
}

fn run_busybox_echo(job: u64, out: u64) -> bool {
    run_busybox(job, out, &[b"echo", b"P2_BUSYBOX_FROM_DISK_OK"])
}

fn path_exists(path: &[u8]) -> bool {
    match rt::file_open(path, 0) {
        Ok(h) => {
            let _ = rt::handle_close(h);
            true
        }
        Err(_) => false,
    }
}

fn run_applet(job: u64, out: u64, label: &[u8], args: &[&[u8]]) -> bool {
    say(out, b"p2-init: applet ");
    say(out, label);
    say(out, b"\n");
    run_busybox(job, out, args)
}

/// ADR-902（S2.4 首片）：在 AuroraFS 根上用真实数据跑通文件/目录基础 applet。
fn applet_suite(job: u64, out: u64) -> bool {
    let mut ok = true;
    ok &= run_applet(job, out, b"mkdir", &[b"mkdir", b"/APPTEST"]);
    ok &= run_applet(job, out, b"cp", &[b"cp", b"/etc/MOTD.TXT", b"/APPTEST/COPY.TXT"]);
    let cp_data = read_exact_path(b"/APPTEST/COPY.TXT", MOTD_EXPECT);
    report_step(out, b"applet-cp-data", cp_data);
    ok &= cp_data;
    ok &= run_applet(job, out, b"ls", &[b"ls", b"/APPTEST"]);
    ok &= run_applet(job, out, b"mv", &[b"mv", b"/APPTEST/COPY.TXT", b"/APPTEST/MOVED.TXT"]);
    let mv_data = read_exact_path(b"/APPTEST/MOVED.TXT", MOTD_EXPECT) && !path_exists(b"/APPTEST/COPY.TXT");
    report_step(out, b"applet-mv-data", mv_data);
    ok &= mv_data;
    ok &= run_applet(job, out, b"head", &[b"head", b"/etc/MOTD.TXT"]);
    ok &= run_applet(job, out, b"tail", &[b"tail", b"/etc/MOTD.TXT"]);
    ok &= run_applet(job, out, b"sort", &[b"sort", b"/etc/MOTD.TXT"]);
    ok &= run_applet(job, out, b"pwd", &[b"pwd"]);
    // ADR-903（S2.4 续）：find / sed / awk / tar 真数据落盘与读回。
    ok &= run_applet(job, out, b"find", &[b"find", b"/APPTEST", b"-type", b"f", b"-name", b"*.TXT"]);
    ok &= run_applet(job, out, b"awk", &[
        b"awk",
        b"BEGIN{print \"AWK_OK\" > \"/APPTEST/AWK.TXT\"}",
    ]);
    let awk_data = read_exact_path(b"/APPTEST/AWK.TXT", b"AWK_OK\n");
    report_step(out, b"applet-awk-data", awk_data);
    ok &= awk_data;
    ok &= run_applet(job, out, b"sed", &[
        b"sed",
        b"-n",
        b"s/AuroraFS/AFS/w /APPTEST/SED.TXT",
        b"/etc/MOTD.TXT",
    ]);
    let sed_data = read_exact_path(b"/APPTEST/SED.TXT", b"AFS rootfs MOTD: P2 disk init\n");
    report_step(out, b"applet-sed-data", sed_data);
    ok &= sed_data;
    ok &= run_applet(job, out, b"mkdir-tarx", &[b"mkdir", b"/APPTEST/TARX"]);
    ok &= run_applet(job, out, b"tar-create", &[
        b"tar",
        b"-cf",
        b"/APPTEST/A.TAR",
        b"-C",
        b"/etc",
        b"MOTD.TXT",
    ]);
    ok &= run_applet(job, out, b"tar-extract", &[
        b"tar",
        b"-xf",
        b"/APPTEST/A.TAR",
        b"-C",
        b"/APPTEST/TARX",
    ]);
    let tar_data = read_exact_path(b"/APPTEST/TARX/MOTD.TXT", MOTD_EXPECT);
    report_step(out, b"applet-tar-data", tar_data);
    ok &= tar_data;
    ok &= run_applet(job, out, b"rm-apptest", &[b"rm", b"-rf", b"/APPTEST"]);
    let rm_ok = !path_exists(b"/APPTEST");
    report_step(out, b"applet-rm-data", rm_ok);
    ok &= rm_ok;
    ok
}

/// ADR-903：每进程 cwd —— chdir/getcwd、相对路径、子进程继承与清理。
fn cwd_suite(job: u64, out: u64) -> bool {
    fn cwd_is(want: &[u8]) -> bool {
        let mut buf = [0u8; 64];
        match rt::getcwd(&mut buf) {
            Ok(n) => n == want.len() + 1 && &buf[..want.len()] == want && buf[want.len()] == 0,
            Err(_) => false,
        }
    }
    let mut ok = cwd_is(b"/");
    report_step(out, b"cwd-initial-root", ok);
    let mk = rt::mkdir(b"/CWD").is_ok();
    report_step(out, b"cwd-mkdir-CWD", mk);
    ok &= mk;
    let ch = rt::chdir(b"/CWD").is_ok() && cwd_is(b"/CWD");
    report_step(out, b"cwd-chdir-abs", ch);
    ok &= ch;
    // 负样本：不存在目录/普通文件必须 chdir 失败且不改旧 cwd；过小 getcwd 缓冲必须失败。
    let mut tiny = [0u8; 2];
    let fail_closed = rt::chdir(b"/NO_SUCH_CWD").is_err()
        && rt::chdir(b"/etc/MOTD.TXT").is_err()
        && cwd_is(b"/CWD")
        && rt::getcwd(&mut tiny).is_err();
    report_step(out, b"cwd-fail-closed", fail_closed);
    ok &= fail_closed;
    // 子进程继承 /CWD；相对 mkdir REL 落在 /CWD/REL（而不是根 /REL）。
    let rel_mk = run_applet(job, out, b"mkdir-rel", &[b"mkdir", b"REL"]);
    let rel_seen = path_exists(b"/CWD/REL");
    let rel_root_absent = !path_exists(b"/REL");
    report_step(out, b"cwd-child-inherit-relative-mkdir", rel_mk && rel_seen && rel_root_absent);
    ok &= rel_mk && rel_seen && rel_root_absent;
    let ch_rel = rt::chdir(b"REL").is_ok() && cwd_is(b"/CWD/REL");
    report_step(out, b"cwd-chdir-relative", ch_rel);
    ok &= ch_rel;
    let ls_rel = run_applet(job, out, b"ls-dotdot", &[b"ls", b".."]);
    ok &= ls_rel;
    let ch_up = rt::chdir(b"..").is_ok() && cwd_is(b"/CWD");
    report_step(out, b"cwd-chdir-dotdot", ch_up);
    ok &= ch_up;
    let ch_root = rt::chdir(b"/").is_ok() && cwd_is(b"/");
    report_step(out, b"cwd-chdir-root", ch_root);
    ok &= ch_root;
    let clean = run_applet(job, out, b"rmdir-rel", &[b"rmdir", b"/CWD/REL"])
        && run_applet(job, out, b"rmdir-cwd", &[b"rmdir", b"/CWD"])
        && !path_exists(b"/CWD");
    report_step(out, b"cwd-cleanup", clean);
    ok &= clean;
    ok
}

#[no_mangle]
pub extern "C" fn _start(si_va: u64) -> ! {
    // SAFETY: si_va 是内核 16 号映射给本进程且只读的 StartupInfo 页，生命周期覆盖整个调用。
    let job = unsafe { rt::handle_of_role(si_va, rt::ROLE_JOB) };
    // SAFETY: 同上一行，只读页内带界查找角色描述符。
    let out = unsafe { rt::handle_of_role(si_va, rt::ROLE_LOG) };
    let (Some(job_h), Some(out_h)) = (job, out) else {
        rt::exit(10);
    };
    say(out_h, b"p2-init: boot from AuroraFS disk root\n");
    let motd_ok = read_exact_path(b"/etc/MOTD.TXT", MOTD_EXPECT);
    report_step(out_h, b"motd-read", motd_ok);
    let marker_ok = write_and_verify_marker();
    report_step(out_h, b"rootfs-write-fsync-readback", marker_ok);
    let bb_ok = run_busybox_echo(job_h, out_h);
    report_step(out_h, b"busybox-exec-exit0", bb_ok);
    let applets_ok = applet_suite(job_h, out_h);
    report_step(out_h, b"applet-suite", applets_ok);
    let cwd_ok = cwd_suite(job_h, out_h);
    report_step(out_h, b"cwd-suite", cwd_ok);
    if motd_ok && marker_ok && bb_ok && applets_ok && cwd_ok {
        say(out_h, b"p2-init: VERDICT PASS\n");
        rt::exit(0);
    }
    say(out_h, b"p2-init: VERDICT FAIL\n");
    rt::exit(1);
}
