//! ADR-892（S2.2）：mount/umount2/switch_root 的真实分派判据。
//!
//! 全部经 `syscall_dispatch` 打 110/111/112（与用户态同一条路），六寄存器手工装填。
//! 卷源用当前根卷的 UUID（读扇区 0 偏移 67 的 BPB_VolID，与宿主第二仪器同口径）；
//! 挂载点用根卷上现存的 `/PROJECT` 目录（make_fat32_deep 造）。判据组：
//!   ① 无权句柄拒 -4、坏 fstype/保护前缀拒 -15；
//!   ② 挂载成功 + 挂载点下读文件与根路径读同卷同字节；
//!   ③ 有开句柄拒卸 -16，关后卸成功；
//!   ④ dup 计数：原句柄关后 dup 仍挡卸；
//!   ⑤ RDONLY 挂载写打开拒 -15，可写挂载写打开过闸；
//!   ⑥ switch_root 根重绑 + put_old 旧根可达 + 切回；
//!   ⑦ 重复挂载 -21、未知卸载 -2；
//!   ⑧ 锁序闸：持 DYN 再取 DYN 被拒（mount_lock_reentry_guard）。
//!
//! 证据行 `mount-ns:` 九格；宿主 `check_mount_ns` 核 witness 行与格值。

use crate::filesystem::vfs::Block;

fn t_mount_ns() -> bool {
    if crate::sched::current_identity().is_none() {
        crate::sched::init_boot_task();
    }
    let Some(owner) = crate::sched::current_identity() else { return false };
    crate::filesystem::fs_open::mount_reset_for_test();
    let Some(va) = crate::mm::alloc_user_va_range(1) else { return false };
    let Ok(frames) = crate::mm::phys_alloc(0, crate::mm::MOD_TEST) else { return false };
    let Ok(flags) = crate::mm::PageFlags::new(true, false, true) else { return false };
    let Ok(_map) = crate::mm::map(va, frames, flags) else { return false };
    let mut fr = crate::ktests::common::frame0();
    const SRC: usize = 0;
    const TGT: usize = 128;
    const PO: usize = 192;
    const BUF: usize = 512;

    let Ok(hm) = crate::capability::handle::grant_mount(
        owner, 0,
        crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_MOUNT
            | crate::capability::handle::RIGHT_DUP | crate::capability::handle::RIGHT_TRANSFER,
    ) else { return false };
    let Ok(hp) = crate::capability::handle::grant_mount(owner, 0, crate::capability::handle::RIGHT_READ) else { return false };

    // 当前根卷的 BPB_VolID（扇区 0 偏移 67，BootSig 0x28/0x29）。
    let root_port = crate::filesystem::fs_open::port();
    let disk = crate::filesystem::vfs::AhciDisk { port: root_port };
    let mut sec = [0u8; 512];
    if disk.read_sectors(0, &mut sec).is_err() {
        return false;
    }
    let volid = u32::from_le_bytes([sec[67], sec[68], sec[69], sec[70]]);
    let mut srcbuf = [0u8; 13];
    srcbuf[..5].copy_from_slice(b"UUID=");
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for i in 0..8usize {
        srcbuf[5 + i] = HEX[((volid >> (28 - 4 * i)) & 0xf) as usize];
    }
    let _ = crate::ktests::common::put_user(va.0, SRC, &srcbuf);

    // 六寄存器手工装填 + 真实分派。
    let mount_call = |fr: &mut crate::arch::x86_64::trap::TrapFrame, h: u64, tgt: &[u8], fstype: u64, mflags: u64| -> u64 {
        let _ = crate::ktests::common::put_user(va.0, TGT, tgt);
        fr.rax = crate::user::SYS_MOUNT;
        fr.rdi = va.0 + SRC as u64;
        fr.rsi = 13;
        fr.rdx = va.0 + TGT as u64;
        fr.r10 = tgt.len() as u64;
        fr.r8 = h;
        fr.r9 = mflags | (fstype << 8);
        crate::sched::user::syscall_dispatch(fr);
        fr.rax
    };
    let umount_call = |fr: &mut crate::arch::x86_64::trap::TrapFrame, h: u64, tgt: &[u8]| -> u64 {
        let _ = crate::ktests::common::put_user(va.0, TGT, tgt);
        fr.rax = crate::user::SYS_UMOUNT2;
        fr.rdi = va.0 + TGT as u64;
        fr.rsi = tgt.len() as u64;
        fr.rdx = 0;
        fr.r8 = h;
        crate::sched::user::syscall_dispatch(fr);
        fr.rax
    };
    let switch_call = |fr: &mut crate::arch::x86_64::trap::TrapFrame, h: u64, nr: &[u8], po: &[u8]| -> u64 {
        let _ = crate::ktests::common::put_user(va.0, TGT, nr);
        let _ = crate::ktests::common::put_user(va.0, PO, po);
        fr.rax = crate::user::SYS_SWITCH_ROOT;
        fr.rdi = va.0 + TGT as u64;
        fr.rsi = nr.len() as u64;
        fr.rdx = va.0 + PO as u64;
        fr.r10 = po.len() as u64;
        fr.r8 = h;
        crate::sched::user::syscall_dispatch(fr);
        fr.rax
    };
    let open_path = |fr: &mut crate::arch::x86_64::trap::TrapFrame, path: &[u8], oflags: u64| -> u64 {
        let _ = crate::ktests::common::put_user(va.0, TGT, path);
        crate::ktests::common::call(fr, crate::user::SYS_FILE_OPEN, va.0 + TGT as u64, path.len() as u64, oflags)
    };
    let read_head = |fr: &mut crate::arch::x86_64::trap::TrapFrame, h: u64, out: &mut [u8; 64]| -> u64 {
        let n = crate::ktests::common::call(fr, crate::user::SYS_FILE_READ, h, va.0 + BUF as u64, 64);
        let _ = crate::ktests::common::get_user(va.0, BUF, out);
        n
    };
    let close = |fr: &mut crate::arch::x86_64::trap::TrapFrame, h: u64| {
        if (h as i64) > 0 {
            let _ = crate::ktests::common::call(fr, crate::user::SYS_HANDLE_CLOSE, h, 0, 0);
        }
    };

    // ---- ① 负样本：无权 / 坏 fstype / 保护前缀 ----
    let n_auth = mount_call(&mut fr, hp.0, b"/PROJECT", 1, 0);
    let n_fstype = mount_call(&mut fr, hm.0, b"/PROJECT", 3, 0);
    let n_root = mount_call(&mut fr, hm.0, b"/", 1, 0);
    let n_proc = mount_call(&mut fr, hm.0, b"/proc", 1, 0);
    let auth_ok = n_auth == crate::user::E_DENIED
        && n_fstype == crate::user::E_NOT_SUPPORTED
        && n_root == crate::user::E_INVALID
        && n_proc == crate::user::E_NOT_SUPPORTED;

    // ---- ② 挂载 + 同卷双路径读对账 ----
    let m1 = mount_call(&mut fr, hm.0, b"/PROJECT", 1, 0);
    let h1 = open_path(&mut fr, b"/PROJECT/SMALL.BIN", 0);
    let mut a = [0u8; 64];
    let na = read_head(&mut fr, h1, &mut a);
    let h2 = open_path(&mut fr, b"/SMALL.BIN", 0);
    let mut b = [0u8; 64];
    let nb = read_head(&mut fr, h2, &mut b);
    let read_ok = m1 == 0 && (h1 as i64) > 0 && (h2 as i64) > 0 && na == nb && na > 0 && a == b;
    let o1 = crate::filesystem::fs_open::mount_opens_for(root_port, None);

    // ---- ③ busy 拒卸 ----
    let u_busy = umount_call(&mut fr, hm.0, b"/PROJECT");
    close(&mut fr, h1);
    close(&mut fr, h2);
    let u_ok = umount_call(&mut fr, hm.0, b"/PROJECT");
    let busy_ok = u_busy == crate::user::E_AGAIN && u_ok == 0;

    // ---- ④ 多句柄计数 + dup 权限形状 + 直接授权 dup 计数 ----
    let m2 = mount_call(&mut fr, hm.0, b"/PROJECT", 1, 0);
    let h3 = open_path(&mut fr, b"/PROJECT/SMALL.BIN", 0);
    let h3b = open_path(&mut fr, b"/PROJECT/SMALL.BIN", 0);
    close(&mut fr, h3);
    let u_dup = umount_call(&mut fr, hm.0, b"/PROJECT");
    close(&mut fr, h3b);
    let u_dup2 = umount_call(&mut fr, hm.0, b"/PROJECT");
    // syscall open 不授 RIGHT_DUP（既有 ABI）⇒ dup 拒 -4。
    let m2c = mount_call(&mut fr, hm.0, b"/PROJECT", 1, 0);
    let h3c = open_path(&mut fr, b"/PROJECT/SMALL.BIN", 0);
    let hd = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_DUP, h3c, crate::capability::handle::RIGHT_READ as u64, 0);
    close(&mut fr, h3c);
    let u3c = umount_call(&mut fr, hm.0, b"/PROJECT");
    // 直接授权（带 RIGHT_DUP）+ 手工计数（模拟 user 层钩子）⇒ dup 成功且计数挡卸。
    let m2b = mount_call(&mut fr, hm.0, b"/PROJECT", 1, 0);
    let dup_direct = (|| -> bool {
        let Ok(crate::filesystem::fs_open::OpenedNode::File { port, part, cursor, stat, node, mgen }) =
            crate::filesystem::fs_open::open_node_product("/PROJECT/SMALL.BIN", 0) else { return false };
        let Ok(hg) = crate::capability::handle::grant_vfs_file_node(
            owner, port, part, cursor, stat,
            crate::capability::handle::RIGHT_READ | crate::capability::handle::RIGHT_DUP, node,
        ) else { return false };
        if crate::filesystem::fs_open::mount_open_inc(port, part, mgen).is_err() {
            return false;
        }
        let hd2 = crate::ktests::common::call(&mut fr, crate::user::SYS_HANDLE_DUP, hg.0, crate::capability::handle::RIGHT_READ as u64, 0);
        close(&mut fr, hg.0);
        let ub = umount_call(&mut fr, hm.0, b"/PROJECT");
        close(&mut fr, hd2);
        let ub2 = umount_call(&mut fr, hm.0, b"/PROJECT");
        crate::log_info!("mount-ns dd: hd2={} ub={} ub2={}", hd2 as i64, ub as i64, ub2 as i64);
        (hd2 as i64) > 0 && ub == crate::user::E_AGAIN && ub2 == 0
    })();
    let dup_ok = m2 == 0 && (h3 as i64) > 0 && (h3b as i64) > 0
        && u_dup == crate::user::E_AGAIN && u_dup2 == 0
        && m2c == 0 && (h3c as i64) > 0 && hd == crate::user::E_DENIED && u3c == 0 && m2b == 0 && dup_direct;

    // ---- ⑤ RDONLY 写闸 ----
    let m3 = mount_call(&mut fr, hm.0, b"/PROJECT", 1, 0);
    let hw = open_path(&mut fr, b"/PROJECT/SMALL.BIN", 1);
    close(&mut fr, hw);
    let u3 = umount_call(&mut fr, hm.0, b"/PROJECT");
    let m4 = mount_call(&mut fr, hm.0, b"/PROJECT", 1, 1); // RDONLY
    let hr = open_path(&mut fr, b"/PROJECT/SMALL.BIN", 1);
    let hr2 = open_path(&mut fr, b"/PROJECT/SMALL.BIN", 0);
    close(&mut fr, hr2);
    let u4 = umount_call(&mut fr, hm.0, b"/PROJECT");
    let ro_ok = m3 == 0 && (hw as i64) > 0 && u3 == 0 && m4 == 0
        && hr == crate::user::E_NOT_SUPPORTED && (hr2 as i64) > 0 && u4 == 0;

    // ---- ⑦ 重复挂载 / 未知卸载（须在根重绑前：重绑后根覆盖项占同卷，同卷再挂正确拒 -21）----
    let m6 = mount_call(&mut fr, hm.0, b"/PROJECT", 1, 0);
    let m7 = mount_call(&mut fr, hm.0, b"/PROJECT", 1, 0);
    let u_unknown = umount_call(&mut fr, hm.0, b"/NOSUCH");
    let u5 = umount_call(&mut fr, hm.0, b"/PROJECT");
    let dup_mnt_ok = m6 == 0 && m7 == crate::user::E_EXISTS && u_unknown == crate::user::E_NOT_FOUND && u5 == 0;

    // ---- ⑥ switch_root 根重绑 + 切回 ----
    let m5 = mount_call(&mut fr, hm.0, b"/PROJECT", 1, 0);
    let s1 = switch_call(&mut fr, hm.0, b"/PROJECT", b"/PROJECT/PROJECT");
    let h5 = open_path(&mut fr, b"/SMALL.BIN", 0);
    let mut c = [0u8; 64];
    let nc = read_head(&mut fr, h5, &mut c);
    let h6 = open_path(&mut fr, b"/PROJECT/PROJECT/SMALL.BIN", 0);
    let mut d = [0u8; 64];
    let nd = read_head(&mut fr, h6, &mut d);
    close(&mut fr, h5);
    close(&mut fr, h6);
    let switch_ok = m5 == 0 && s1 == 0 && (h5 as i64) > 0 && (h6 as i64) > 0 && nc == nd && nc > 0 && c == d;
    let s2 = switch_call(&mut fr, hm.0, b"/PROJECT/PROJECT", b"/PROJECT/PROJECT/PROJECT");
    let h7 = open_path(&mut fr, b"/SMALL.BIN", 0);
    let mut e = [0u8; 64];
    let ne = read_head(&mut fr, h7, &mut e);
    close(&mut fr, h7);
    let u_old = umount_call(&mut fr, hm.0, b"/PROJECT/PROJECT/PROJECT");
    let back_ok = s2 == 0 && (h7 as i64) > 0 && ne == nc && e == c && u_old == 0;

    // ---- ⑧ 锁序闸 ----
    let guard_ok = crate::filesystem::fs_open::mount_lock_reentry_guard();

    close(&mut fr, hm.0);
    close(&mut fr, hp.0);
    let ok = auth_ok && read_ok && busy_ok && dup_ok && ro_ok && switch_ok && back_ok && dup_mnt_ok && guard_ok;
    crate::filesystem::fs_open::mount_reset_for_test();
    crate::log_info!(
        "mount-ns dbg: n_auth={} n_fs={} n_root={} n_proc={} o1={} u_busy={} u_ok={} u_dup={} u_dup2={} hd={} dd={} m6={} m7={} uunk={} u5={}",
        n_auth as i64, n_fstype as i64, n_root as i64, n_proc as i64,
        o1, u_busy as i64, u_ok as i64, u_dup as i64, u_dup2 as i64, hd as i64, dup_direct,
        m6 as i64, m7 as i64, u_unknown as i64, u5 as i64
    );
    crate::log_info!(
        "mount-ns: auth={} mnt={} read={} busy={} dup={} ro={} switch={} back={} guard={} dupmnt={} ⇒ {}",
        auth_ok, m1 == 0, read_ok, busy_ok, dup_ok, ro_ok, switch_ok, back_ok, guard_ok, dup_mnt_ok, ok
    );
    ok
}

crate::ktest!(KT_MOUNT_NS, t_mount_ns);