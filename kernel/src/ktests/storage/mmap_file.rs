//! ADR-894（S2.5c 前置）：121 号文件背/固定 VA 映射的真实分派判据。
//!
//! 全部经 `syscall_dispatch` 打 121/65/66（与用户态同一条路），寄存器手工装填。
//! 文件源用根卷 `/SMALL.BIN`（make_fat32_deep 造，根目录 100 字节）；
//! 内容对账走两条独立路径：SYS_FILE_READ 读回 vs 映射页直读。判据组：
//!   ① 文件背 R 映射内容与 FILE_READ 逐字节一致；
//!   ② RX 映射 X 生效（写位 false＋NX 清）且内容仍对；
//!   ③ W+X 拒 -4、匿名 X 拒 -4；
//!   ④ 固定 VA 原样拿到 / 冲突拒 -15 / 未对齐拒 -1；
//!   ⑤ 匿名模式清零 RW；
//!   ⑥ 130 页组 → 3 区间，munmap 按组整收回基线；
//!   ⑦ RELRO：RW 映射经 66 号 W→R 后写位 false；
//!   ⑧ 退出回收：tag 999 的组由 lazy_release_task 整收；
//!   ⑨ 偏移未对齐拒 / 越 EOF 拒；
//!   ⑩ RX 映射的帧已封存（ADR-116，M4 变异靶）。
//!
//! 证据行 `mmap-file:` 十格；宿主第二仪器核 witness 行与格值。

fn t_mmap_file() -> bool {
    if crate::sched::current_identity().is_none() {
        crate::sched::init_boot_task();
    }
    let Some(_owner) = crate::sched::current_identity() else { return false };
    let Some(va) = crate::mm::alloc_user_va_range(1) else { return false };
    let Ok(frames) = crate::mm::phys_alloc(0, crate::mm::MOD_TEST) else { return false };
    let Ok(flags) = crate::mm::PageFlags::new(true, false, true) else { return false };
    let Ok(_map) = crate::mm::map(va, frames, flags) else { return false };
    let mut fr = crate::ktests::common::frame0();
    const PATH: usize = 0;
    const BUF: usize = 128;

    let path = b"/SMALL.BIN";
    let _ = crate::ktests::common::put_user(va.0, PATH, path);
    let h = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_OPEN, va.0 + PATH as u64, path.len() as u64, 0);
    if (h as i64) <= 0 {
        return false;
    }
    let n = crate::ktests::common::call(&mut fr, crate::user::SYS_FILE_READ, h, va.0 + BUF as u64, 64);
    let mut ref64 = [0u8; 64];
    let _ = crate::ktests::common::get_user(va.0, BUF, &mut ref64);
    let read_ok = n == 64;

    let m121 = |fr: &mut crate::arch::x86_64::trap::TrapFrame, h: u64, off: u64, len: u64, prot: u64, addr: u64| -> u64 {
        fr.rax = crate::user::SYS_MMAP_FILE;
        fr.rdi = h;
        fr.rsi = off;
        fr.rdx = len;
        fr.r10 = prot;
        fr.r8 = addr;
        fr.r9 = 0;
        crate::sched::user::syscall_dispatch(fr);
        fr.rax
    };
    let mun = |fr: &mut crate::arch::x86_64::trap::TrapFrame, addr: u64| {
        let _ = crate::ktests::common::call(fr, crate::user::SYS_MUNMAP, addr, 0, 0);
    };
    let cnt = || crate::mm::lazy_region_count();

    // ---- ① 文件背 R 映射内容对账 ----
    let b1 = m121(&mut fr, h, 0, 64, 0, 0);
    let c1 = if (b1 as i64) > 0 {
        // 映射页是用户页：SMAP 下内核裸读会保护错，走 copy_from_user（get_user 同律）。
        let mut mapped = [0u8; 64];
        let got = crate::ktests::common::get_user(b1, 0, &mut mapped);
        read_ok && got && mapped == ref64
    } else {
        false
    };
    if (b1 as i64) > 0 {
        mun(&mut fr, b1);
    }

    // ---- ② RX：X 生效（写位 false＋NX 清）＋内容仍对；⑩ X 帧已封存 ----
    let b2 = m121(&mut fr, h, 0, 64, 2, 0);
    let mut c10 = false;
    let c2 = if (b2 as i64) > 0 {
        let mut mapped = [0u8; 64];
        let got = crate::ktests::common::get_user(b2, 0, &mut mapped);
        c10 = crate::mm::lazy_frame_sealed(b2) == Some(true);
        crate::mm::lazy_leaf_writable(b2) == Some(false)
            && crate::mm::lazy_leaf_executable(b2) == Some(true)
            && got && mapped == ref64
    } else {
        false
    };
    if (b2 as i64) > 0 {
        mun(&mut fr, b2);
    }

    // ---- ③ W+X 拒 / 匿名 X 拒 ----
    let c3 = m121(&mut fr, h, 0, 64, 3, 0) == crate::user::E_DENIED
        && m121(&mut fr, u64::MAX, 0, 4096, 2, 0) == crate::user::E_DENIED;

    // ---- ④ 固定 VA：原样拿到 / 冲突拒 / 未对齐拒 ----
    let Some(fva) = crate::mm::alloc_user_va_range(2) else { return false };
    let _ = crate::mm::release_va(fva.0);
    let f1 = m121(&mut fr, u64::MAX, 0, 4096, 1, fva.0);
    let f2 = m121(&mut fr, u64::MAX, 0, 4096, 1, fva.0);
    let f3 = m121(&mut fr, u64::MAX, 0, 4096, 1, fva.0 + 1);
    let c4 = f1 == fva.0 && f2 == crate::user::E_NOT_SUPPORTED && f3 == crate::user::E_INVALID;
    if (f1 as i64) > 0 {
        mun(&mut fr, f1);
    }

    // ---- ⑤ 匿名清零 RW ----
    let b5 = m121(&mut fr, u64::MAX, 0, 8192, 1, 0);
    let c5 = if (b5 as i64) > 0 {
        // 逐 512B 块验零（栈数组不跟容量走）；用户页读走 get_user。
        let mut z = [0u8; 512];
        let mut all_zero = true;
        for off in (0..8192usize).step_by(512) {
            if !crate::ktests::common::get_user(b5, off, &mut z) || z.iter().any(|&x| x != 0) {
                all_zero = false;
                break;
            }
        }
        crate::mm::lazy_leaf_writable(b5) == Some(true) && all_zero
    } else {
        false
    };
    if (b5 as i64) > 0 {
        mun(&mut fr, b5);
    }

    // ---- ⑥ 组：130 页 → 3 区间；munmap 整收回基线 ----
    let base_cnt = cnt();
    let b6 = m121(&mut fr, u64::MAX, 0, 130 * 4096, 1, 0);
    let c6a = (b6 as i64) > 0 && cnt() == base_cnt + 3;
    if (b6 as i64) > 0 {
        mun(&mut fr, b6);
    }
    let c6 = c6a && cnt() == base_cnt;

    // ---- ⑦ RELRO：RW → 66 号 W→R（66 号返回改动页数，1 页区即 1）----
    let b7 = m121(&mut fr, u64::MAX, 0, 4096, 1, 0);
    let p7 = crate::ktests::common::call(&mut fr, crate::user::SYS_MPROTECT, b7, 4096, 0);
    let c7 = (b7 as i64) > 0 && p7 == 1 && crate::mm::lazy_leaf_writable(b7) == Some(false);
    if (b7 as i64) > 0 {
        mun(&mut fr, b7);
    }

    // ---- ⑧ 退出回收：tag 999 的组由 lazy_release_task 整收 ----
    let g8 = crate::mm::lazy_new_file_group(2, crate::mm::MOD_TEST, 999, 0, 0, None);
    let c8a = g8.is_ok() && cnt() == base_cnt + 1;
    let rel = crate::mm::lazy_release_task(999);
    let c8 = c8a && rel == 1 && cnt() == base_cnt;

    // ---- ⑨ 偏移形状：未对齐拒 / 越 EOF 拒 ----
    let c9 = m121(&mut fr, h, 1, 64, 0, 0) == crate::user::E_INVALID
        && m121(&mut fr, h, 0x1000_0000, 64, 0, 0) == crate::user::E_INVALID;

    let _ = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_CLOSE, h, 0, 0);
    let ok = c1 && c2 && c3 && c4 && c5 && c6 && c7 && c8 && c9 && c10;
    crate::log_info!(
        "mmap-file: ①{} ②{} ③{} ④{} ⑤{} ⑥{} ⑦{} ⑧{} ⑨{} ⑩{} ⇒ {}",
        c1, c2, c3, c4, c5, c6, c7, c8, c9, c10, ok
    );
    ok
}

crate::ktest!(KT_MMAP_FILE, t_mmap_file);