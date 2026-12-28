//! ADR-890（S2.1 首片）：/proc /dev 合成命名空间的真实分派表判据。
//!
//! 调用者是 ring0 ktest，但全部经 `syscall_dispatch` 打 22/10/24/25/26/23/105，
//! 与用户态同一条路。七组判据：
//!   ① version 逐字节 + StatV1 形状（size=0、后端标志 0x40）；
//!   ② uptime 格式（未标定 -1 不编数；已标定落在读前/读后两个单调采样之间）；
//!   ③ meminfo 四行格式与活计数一致（kB 换算、宽 12 右对齐、Total-Free=Used）；
//!   ④ 两目录 readdir 名单与顺序、EOF；
//!   ⑤ 三设备读写语义（zero 填零、null EOF/消费、console 串口见证行）；
//!   ⑥ 负样本：/proc 写打开 -15、未知路径 -ENOENT、/dev 目录写 -15、
//!      读目录 -EISDIR、文件 readdir -ENOTDIR、只读句柄写 -Denied、mkdirat 本档 -ENOSYS；
//!   ⑦ seek-0 重读逐字节一致；
//!   ⑧ ADR-891：/proc/processes 读回与 ktest 直扫 proc_info 独立格式化的期望文本
//!      逐字节一致（两条独立代码路径互为第二仪器），写打开 -15，行数非空。
//!
//! 证据行 `proc-dev-ns:` 带读回字节的 FNV-1a 64 与采样计数，宿主机
//! `check_proc_dev_ns` 独立重算 version/meminfo 文本对账（第二台仪器）。

/// FNV-1a 64（与宿主机 check_proc_dev_ns 同一份参数，两份独立实现）。
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 解析 meminfo 一行：label 后必须是宽 12 右对齐空格填充的十进制数 + 后缀。
/// 返回（数值, 形状是否合规）。
fn mem_line(text: &[u8], label: &[u8], suffix: &[u8]) -> Option<(u64, bool)> {
    for line in text.split(|&c| c == b'\n') {
        if !line.starts_with(label) {
            continue;
        }
        let rest = &line[label.len()..];
        if rest.len() != 12 + suffix.len() || !rest.ends_with(suffix) {
            return Some((0, false));
        }
        let field = &rest[..12];
        let mut val: u64 = 0;
        let mut seen_digit = false;
        let mut shape = true;
        for &c in field {
            if c == b' ' {
                if seen_digit {
                    shape = false; // 数字之后不许再有空格（右对齐）
                }
            } else if c.is_ascii_digit() {
                seen_digit = true;
                val = val.saturating_mul(10).saturating_add(u64::from(c - b'0'));
            } else {
                shape = false;
            }
        }
        if !seen_digit {
            shape = false;
        }
        return Some((val, shape));
    }
    None
}

/// ktest 自己的十进制追加（与内容层 put_dec 独立实现，第二台仪器）。
fn kdec(b: &mut [u8], o: usize, v: u64) -> usize {
    let mut tmp = [0u8; 20];
    let mut n = 0usize;
    let mut x = v;
    loop {
        tmp[n] = b'0' + (x % 10) as u8;
        x /= 10;
        n += 1;
        if x == 0 {
            break;
        }
    }
    let mut o = o;
    while n > 0 {
        n -= 1;
        b[o] = tmp[n];
        o += 1;
    }
    o
}

fn t_proc_dev_ns() -> bool {
    if crate::sched::current_identity().is_none() {
        crate::sched::init_boot_task();
    }
    if crate::sched::current_identity().is_none() {
        return false;
    }
    let Some(va) = crate::mm::alloc_user_va_range(1) else {
        crate::log_fatal!("proc-dev-ns: 用户 VA 分配失败");
        return false;
    };
    let Ok(frames) = crate::mm::phys_alloc(0, crate::mm::MOD_TEST) else {
        crate::log_fatal!("proc-dev-ns: 用户页帧分配失败");
        return false;
    };
    let Ok(flags) = crate::mm::PageFlags::new(true, false, true) else {
        return false;
    };
    // _map 必须绑变量活到用例结束（RAII，同 t_aurorafs_user_write 的教训）。
    let Ok(_map) = crate::mm::map(va, frames, flags) else {
        crate::log_fatal!("proc-dev-ns: 用户页映射失败");
        return false;
    };
    let mut fr = crate::ktests::common::frame0();
    const BUF: usize = 512;
    const STAT: usize = 2048;
    const WDATA: usize = 2560;

    let open = |fr: &mut crate::arch::x86_64::trap::TrapFrame, path: &[u8], flags: u64| -> u64 {
        let _ = crate::ktests::common::put_user(va.0, 0, path);
        crate::ktests::common::call(fr, crate::user::SYS_FILE_OPEN, va.0, path.len() as u64, flags)
    };
    let close = |fr: &mut crate::arch::x86_64::trap::TrapFrame, h: u64| {
        if (h as i64) > 0 {
            let _ = crate::ktests::common::call(fr, crate::user::SYS_HANDLE_CLOSE, h, 0, 0);
        }
    };

    // ---- ① /proc/version 逐字节 + stat 形状 ----
    let mut want_ver = [0u8; 64];
    let mut o = 0usize;
    for &c in b"AuroraOS " {
        want_ver[o] = c;
        o += 1;
    }
    for &c in crate::sysinfo::VERSION {
        want_ver[o] = c;
        o += 1;
    }
    for &c in b" x86_64\n" {
        want_ver[o] = c;
        o += 1;
    }
    let hv = open(&mut fr, b"/proc/version", 0);
    let nv = if (hv as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hv, va.0 + BUF as u64, 64)
    } else {
        0
    };
    let mut got_ver = [0u8; 64];
    let gv = crate::ktests::common::get_user(va.0, BUF, &mut got_ver);
    let sv = if (hv as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_STAT, hv, va.0 + STAT as u64, 48)
    } else {
        u64::MAX
    };
    let mut st = [0u8; 48];
    let gs = crate::ktests::common::get_user(va.0, STAT, &mut st);
    close(&mut fr, hv);
    let stat_shape = sv == 0 && gs
        && u32::from_le_bytes([st[0], st[1], st[2], st[3]]) == 0x5346_5541
        && st[7] == 1
        && u32::from_le_bytes([st[8], st[9], st[10], st[11]]) == 0
        && st[12] & 0x40 != 0
        && st[43] == 0x40;
    let ver_ok = (hv as i64) > 0 && nv == o as u64 && gv && got_ver[..o] == want_ver[..o] && stat_shape;
    let vhash = fnv1a64(&got_ver[..nv as usize]);

    // ---- ② /proc/uptime 格式 ----
    let us_before = crate::clock::uptime_micros();
    let hu = open(&mut fr, b"/proc/uptime", 0);
    let nu = if (hu as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hu, va.0 + BUF as u64, 32)
    } else {
        0
    };
    let mut up_buf = [0u8; 32];
    let gu = crate::ktests::common::get_user(va.0, BUF, &mut up_buf);
    close(&mut fr, hu);
    let us_after = crate::clock::uptime_micros();
    let up_text = &up_buf[..nu as usize];
    let up_ok = (hu as i64) > 0 && gu && match (us_before, us_after) {
        (None, _) => up_text == b"-1\n",
        (Some(b), Some(a)) => {
            // 形状：<十进制>.<6位数字>\n；数值落在读前/读后两个单调采样之间。
            let mut shape = up_text.last() == Some(&b'\n');
            let body = &up_text[..up_text.len().saturating_sub(1)];
            let mut parts = body.split(|&c| c == b'.');
            let sec = parts.next().unwrap_or(&[]);
            let frac = parts.next().unwrap_or(&[]);
            shape &= parts.next().is_none() && frac.len() == 6 && !sec.is_empty();
            shape &= sec.iter().all(u8::is_ascii_digit) && frac.iter().all(u8::is_ascii_digit);
            let mut parsed: u64 = 0;
            for &c in sec {
                parsed = parsed.saturating_mul(10).saturating_add(u64::from(c - b'0'));
            }
            let mut frac_val: u64 = 0;
            for &c in frac {
                frac_val = frac_val.saturating_mul(10).saturating_add(u64::from(c - b'0'));
            }
            let us_parsed = parsed.saturating_mul(1_000_000).saturating_add(frac_val);
            shape && us_parsed >= b && us_parsed <= a
        }
        _ => false,
    };
    let us_evidence = us_before.map_or(-1i64, |v| v as i64);

    // ---- ③ /proc/meminfo 四行格式与活计数 ----
    // 先采样再读：ktest 上下文无分配、tick 不分配（fault-alloc-in-irq 门禁），
    // 两个相邻采样之间计数稳定；不稳定则本格红（不放宽判据）。
    let total = crate::mm::total_frames() as u64;
    let free = crate::mm::free_frames() as u64;
    let page = crate::mm::PAGE as u64;
    let kb = |p: u64| p.saturating_mul(page) / 1024;
    let hm = open(&mut fr, b"/proc/meminfo", 0);
    let nm = if (hm as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hm, va.0 + BUF as u64, 128)
    } else {
        0
    };
    let mut mem_buf = [0u8; 128];
    let gm = crate::ktests::common::get_user(va.0, BUF, &mut mem_buf);
    close(&mut fr, hm);
    let mem_text = &mem_buf[..nm as usize];
    let l_total = mem_line(mem_text, b"MemTotal:", b" kB");
    let l_free = mem_line(mem_text, b"MemFree:", b" kB");
    let l_used = mem_line(mem_text, b"MemUsed:", b" kB");
    let l_page = mem_line(mem_text, b"PageSize:", b" B");
    let mem_ok = (hm as i64) > 0 && gm
        && match (l_total, l_free, l_used, l_page) {
            (Some((t, s1)), Some((f, s2)), Some((u, s3)), Some((p, s4))) => {
                s1 && s2 && s3 && s4
                    && t == kb(total) && f == kb(free) && u == kb(total.saturating_sub(free))
                    && p == page && t.saturating_sub(f) == u
            }
            _ => false,
        };
    let mhash = fnv1a64(mem_text);

    // ---- ④ 两目录 readdir 名单与 EOF ----
    let dirs_ok = (|| -> bool {
        let mut check_dir = |path: &[u8], names: &[&[u8]]| -> bool {
            let hd = open(&mut fr, path, 0);
            if (hd as i64) <= 0 {
                return false;
            }
            let req = (names.len() * 512) as u64;
            let n = crate::ktests::common::call(&mut fr, crate::user::SYS_DIR_READ, hd, va.0 + BUF as u64, req);
            let mut db = [0u8; 2048];
            let gd = crate::ktests::common::get_user(va.0, BUF, &mut db);
            let n2 = crate::ktests::common::call(&mut fr, crate::user::SYS_DIR_READ, hd, va.0 + BUF as u64, 512);
            close(&mut fr, hd);
            if n != names.len() as u64 || !gd || n2 != 0 {
                return false;
            }
            for i in 0..names.len() {
                let r = &db[i * 512..(i + 1) * 512];
                let magic = u32::from_le_bytes([r[0], r[1], r[2], r[3]]);
                let nl = r[8] as usize;
                if magic != 0x4446_5541 || r[7] != 1 || r[12] & 0x40 == 0 || nl != names[i].len() {
                    return false;
                }
                if &r[48..48 + nl] != names[i] {
                    return false;
                }
            }
            true
        };
        check_dir(b"/proc", &[b"version", b"uptime", b"meminfo", b"processes"])
            && check_dir(b"/dev", &[b"null", b"zero", b"console"])
    })();

    // ---- ⑤ 三设备读写语义 ----
    let hz = open(&mut fr, b"/dev/zero", 0);
    let nz = if (hz as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hz, va.0 + BUF as u64, 64)
    } else {
        0
    };
    let mut zb = [0u8; 64];
    let gz = crate::ktests::common::get_user(va.0, BUF, &mut zb);
    close(&mut fr, hz);
    let zero_ok = (hz as i64) > 0 && nz == 64 && gz && zb.iter().all(|&c| c == 0);

    let hn = open(&mut fr, b"/dev/null", 0);
    let nn = if (hn as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hn, va.0 + BUF as u64, 16)
    } else {
        u64::MAX
    };
    close(&mut fr, hn);
    let null_read_ok = (hn as i64) > 0 && nn == 0;

    let payload = b"PDNS-WD8";
    let _ = crate::ktests::common::put_user(va.0, WDATA, payload);
    let hnw = open(&mut fr, b"/dev/null", 1);
    let wn = if (hnw as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, hnw, va.0 + WDATA as u64, 8)
    } else {
        0
    };
    close(&mut fr, hnw);
    let hzw = open(&mut fr, b"/dev/zero", 1);
    let wz = if (hzw as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, hzw, va.0 + WDATA as u64, 8)
    } else {
        0
    };
    close(&mut fr, hzw);
    const WITNESS: &[u8] = b"PDNS-CONSOLE-WITNESS\n";
    let _ = crate::ktests::common::put_user(va.0, WDATA, WITNESS);
    let hc = open(&mut fr, b"/dev/console", 1);
    let wc = if (hc as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, hc, va.0 + WDATA as u64, WITNESS.len() as u64)
    } else {
        0
    };
    close(&mut fr, hc);
    let dev_ok = zero_ok && null_read_ok && wn == 8 && wz == 8 && wc == WITNESS.len() as u64;

    // ---- ⑥ 负样本 ----
    let ro_write_open = open(&mut fr, b"/proc/version", 1);
    let unknown = open(&mut fr, b"/proc/nope", 0);
    let dev_dir_write = open(&mut fr, b"/dev", 1);
    let hpd = open(&mut fr, b"/proc", 0);
    let read_dir = if (hpd as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hpd, va.0 + BUF as u64, 16)
    } else {
        0
    };
    close(&mut fr, hpd);
    let hv2 = open(&mut fr, b"/proc/version", 0);
    let readdir_file = if (hv2 as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_DIR_READ, hv2, va.0 + BUF as u64, 512)
    } else {
        0
    };
    close(&mut fr, hv2);
    let hro = open(&mut fr, b"/dev/null", 0);
    let ro_write = if (hro as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_WRITE, hro, va.0 + WDATA as u64, 8)
    } else {
        0
    };
    close(&mut fr, hro);
    // mkdirat：proc-dev 档不含 aurorafs-rw，105 号分派是 nosys() ⇒ -18。
    // （aurorafs-rw 档下后端过滤回 Unsupported 的判据由既有 *at 用例覆盖。）
    let _ = crate::ktests::common::put_user(va.0, 0, b"/proc/x");
    let mk = crate::ktests::common::call(&mut fr, crate::user::SYS_MKDIRAT, (-100i64) as u64, va.0, 7);
    let ro_ok = ro_write_open == crate::user::E_NOT_SUPPORTED
        && unknown == crate::user::E_NOT_FOUND
        && dev_dir_write == crate::user::E_NOT_SUPPORTED
        && read_dir == crate::user::E_IS_DIR
        && readdir_file == crate::user::E_NOT_DIR
        && ro_write == crate::user::E_DENIED
        && mk == crate::user::E_NOSYS;

    // ---- ⑦ seek-0 重读 ----
    let hs = open(&mut fr, b"/proc/version", 0);
    let sk = if (hs as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_SEEK, hs, 0, 0)
    } else {
        u64::MAX
    };
    let ns2 = if (hs as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hs, va.0 + BUF as u64, 64)
    } else {
        0
    };
    let mut got2 = [0u8; 64];
    let g2 = crate::ktests::common::get_user(va.0, BUF, &mut got2);
    close(&mut fr, hs);
    let seek_ok = (hs as i64) > 0 && sk == 0 && ns2 == o as u64 && g2 && got2[..o] == want_ver[..o];

    // ---- ⑧ ADR-891：/proc/processes 与直扫 proc_info 对账 ----
    // ktest 阶段进程表为空（boot 任务不进 proc表）：临时建 job + 父 + 子
    // 给 /proc/processes 真实观测对象（子进程覆盖 parent_pid 格），测后归还。
    let Ok(pjob) = crate::proc::job_create(None, 4, 64) else {
        crate::log_fatal!("proc-dev-ns: job_create 失败");
        return false;
    };
    let Ok(ppid) = crate::proc::proc_create(pjob) else {
        let _ = crate::proc::job_destroy(pjob);
        return false;
    };
    let Ok(cpid) = crate::proc::proc_create_with_parent(pjob, ppid) else {
        let _ = crate::proc::proc_discard(ppid);
        let _ = crate::proc::job_destroy(pjob);
        return false;
    };
    let hp = open(&mut fr, b"/proc/processes", 0);
    let np = if (hp as i64) > 0 {
        crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, hp, va.0 + BUF as u64, 2048)
    } else {
        0
    };
    let mut pbuf = [0u8; 2048];
    let gp = crate::ktests::common::get_user(va.0, BUF, &mut pbuf);
    close(&mut fr, hp);
    let ptext = &pbuf[..np as usize];
    // 期望文本：ktest 直扫进程表 + 自己的格式化器（与内容层两条独立路径）。
    // 进程表在本用例上下文稳定（无并发 spawn/exit，AP 空闲任务不进表）。
    let mut exp = [0u8; 2048];
    let mut eo = 0usize;
    let mut fit = true;
    for &c in b"PID GEN THREADS JOB STATE EXIT PARENT\n" {
        exp[eo] = c;
        eo += 1;
    }
    for idx in 0..crate::proc::proc_slots() {
        let Some(i) = crate::proc::proc_info(idx) else { continue };
        if eo + 64 > exp.len() {
            fit = false;
            break;
        }
        eo = kdec(&mut exp, eo, u64::from(i.pid));
        exp[eo] = b' '; eo += 1;
        eo = kdec(&mut exp, eo, u64::from(i.gen));
        exp[eo] = b' '; eo += 1;
        eo = kdec(&mut exp, eo, u64::from(i.threads));
        exp[eo] = b' '; eo += 1;
        eo = kdec(&mut exp, eo, u64::from(i.job));
        exp[eo] = b' '; eo += 1;
        let state: &[u8] = if i.terminated { b"zombie" } else { b"live" };
        for &c in state {
            exp[eo] = c;
            eo += 1;
        }
        exp[eo] = b' '; eo += 1;
        eo = kdec(&mut exp, eo, u64::from(i.exit_code));
        exp[eo] = b' '; eo += 1;
        eo = kdec(&mut exp, eo, u64::from(i.parent_pid));
        exp[eo] = b'\n'; eo += 1;
    }
    let prows = ptext.iter().filter(|&&c| c == b'\n').count().saturating_sub(1);
    let phash = fnv1a64(ptext);
    let hpw = open(&mut fr, b"/proc/processes", 1);
    let cleaned = crate::proc::proc_discard(cpid).is_ok()
        && crate::proc::proc_discard(ppid).is_ok()
        && crate::proc::job_destroy(pjob).is_ok();
    let procs_ok = (hp as i64) > 0 && gp && fit && np == eo as u64 && ptext == &exp[..eo]
        && prows >= 1 && hpw == crate::user::E_NOT_SUPPORTED && cleaned;

    let ok = ver_ok && up_ok && mem_ok && dirs_ok && dev_ok && ro_ok && seek_ok && procs_ok;
    crate::log_info!(
        "proc-dev-ns: ver={} up={} mem={} dirs={} dev={} ro={} seek={} total={} free={} page={} us={} vhash={:016x} mhash={:016x} procs={} prows={} phash={:016x} ⇒ {}",
        ver_ok, up_ok, mem_ok, dirs_ok, dev_ok, ro_ok, seek_ok,
        total, free, page, us_evidence, vhash, mhash, procs_ok, prows, phash, ok
    );
    ok
}

crate::ktest!(KT_PROC_DEV_NS, t_proc_dev_ns);