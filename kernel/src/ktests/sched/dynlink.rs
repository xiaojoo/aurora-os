//! ADR-893（S2.5a）：elf.rs 动态链接解析判据（dynlink 档）。
//!
//! 合成 ELF（栈上 512B）驱动 `elf::parse` 与 `elf::has_interp`：
//!   ① ET_EXEC+PT_INTERP 放行且路径逐字节；② ET_DYN+PT_INTERP 放行 is_dyn；
//!   ③ 裸 ET_DYN 仍拒 RelocationUnsupported（D8）；④ ET_EXEC 无 interp 回归；
//!   ⑤–⑧ PT_INTERP 四种坏形状各拒 BadInterp；⑨ has_interp 真/假；⑩ .o 拒。

fn build_elf(buf: &mut [u8; 512], e_type: u16, interp: Option<&[u8]>, fsz_override: Option<u64>, entry: u64, vaddr: u64) {
    *buf = [0u8; 512];
    buf[0..4].copy_from_slice(b"\x7fELF");
    buf[4] = 2;
    buf[5] = 1;
    buf[6] = 1;
    buf[16..18].copy_from_slice(&e_type.to_le_bytes());
    buf[18..20].copy_from_slice(&0x3eu16.to_le_bytes());
    buf[20..24].copy_from_slice(&1u32.to_le_bytes());
    buf[24..32].copy_from_slice(&entry.to_le_bytes());
    let phnum: u16 = if interp.is_some() { 2 } else { 1 };
    buf[32..40].copy_from_slice(&64u64.to_le_bytes());
    buf[54..56].copy_from_slice(&56u16.to_le_bytes());
    buf[56..58].copy_from_slice(&phnum.to_le_bytes());
    let mut idx = 0usize;
    if let Some(path) = interp {
        let o = 64usize;
        let path_off = 64 + phnum as usize * 56;
        buf[o..o + 4].copy_from_slice(&3u32.to_le_bytes());
        buf[o + 8..o + 16].copy_from_slice(&(path_off as u64).to_le_bytes());
        let fsz = fsz_override.unwrap_or(path.len() as u64 + 1);
        buf[o + 32..o + 40].copy_from_slice(&fsz.to_le_bytes());
        if path_off + path.len() + 1 <= 512 {
            buf[path_off..path_off + path.len()].copy_from_slice(path);
            buf[path_off + path.len()] = 0;
        }
        idx = 1;
    }
    let o = 64 + idx * 56;
    buf[o..o + 4].copy_from_slice(&1u32.to_le_bytes());
    buf[o + 4..o + 8].copy_from_slice(&5u32.to_le_bytes());
    buf[o + 8..o + 16].copy_from_slice(&0u64.to_le_bytes());
    buf[o + 16..o + 24].copy_from_slice(&vaddr.to_le_bytes());
    buf[o + 32..o + 40].copy_from_slice(&512u64.to_le_bytes());
    buf[o + 40..o + 48].copy_from_slice(&512u64.to_le_bytes());
    buf[o + 48..o + 56].copy_from_slice(&4096u64.to_le_bytes());
}

fn t_dynlink_elf() -> bool {
    use crate::sched::elf::{self, ElfError};
    let mut b = [0u8; 512];
    let path = b"/lib/ld-musl-x86_64.so.1";

    // ① ET_EXEC + interp
    build_elf(&mut b, 2, Some(path), None, 0x100100, 0x100000);
    let p1 = elf::parse(&b);
    let ok1 = match p1 {
        Ok(p) => p.interp_len as usize == path.len() && &p.interp[..p.interp_len as usize] == path && !p.is_dyn,
        Err(_) => false,
    };
    let hi1 = elf::has_interp(&b);

    // ② ET_DYN + interp
    build_elf(&mut b, 3, Some(path), None, 0x100, 0);
    let ok2 = match elf::parse(&b) {
        Ok(p) => p.is_dyn && p.interp_len as usize == path.len(),
        Err(_) => false,
    };

    // ③ 裸 ET_DYN 仍拒
    build_elf(&mut b, 3, None, None, 0x100, 0);
    let ok3 = matches!(elf::parse(&b), Err(ElfError::RelocationUnsupported));
    let hi3 = !elf::has_interp(&b);

    // ④ ET_EXEC 无 interp 回归
    build_elf(&mut b, 2, None, None, 0x100100, 0x100000);
    let ok4 = matches!(elf::parse(&b), Ok(p) if p.interp_len == 0 && !p.is_dyn);

    // ⑤ fsz > 64
    build_elf(&mut b, 2, Some(path), Some(65), 0x100100, 0x100000);
    let ok5 = matches!(elf::parse(&b), Err(ElfError::BadInterp));

    // ⑥ 无 NUL（fsz = path.len()，末字节非 0）
    build_elf(&mut b, 2, Some(path), Some(path.len() as u64), 0x100100, 0x100000);
    let ok6 = matches!(elf::parse(&b), Err(ElfError::BadInterp));

    // ⑦ 内嵌 NUL：路径中间放 0
    build_elf(&mut b, 2, Some(path), None, 0x100100, 0x100000);
    let path_off = 64 + 2 * 56;
    b[path_off + 4] = 0;
    let ok7 = matches!(elf::parse(&b), Err(ElfError::BadInterp));

    // ⑧ 路径越出文件（fsz 巨大但 checked_add 夹住）
    build_elf(&mut b, 2, Some(path), Some(500), 0x100100, 0x100000);
    let ok8 = matches!(elf::parse(&b), Err(ElfError::BadInterp));

    // ⑩ .o（e_type=1）拒
    build_elf(&mut b, 1, None, None, 0x100100, 0x100000);
    let ok10 = matches!(elf::parse(&b), Err(ElfError::NotExecutableImage));

    let ok = ok1 && ok2 && ok3 && ok4 && ok5 && ok6 && ok7 && ok8 && ok10 && hi1 && hi3;
    crate::log_info!(
        "dynlink-elf: exec_interp={} dyn_interp={} bare_dyn_rej={} exec_plain={} bad_fsz={} bad_nul={} bad_inner={} bad_oob={} reloc_rej={} has_interp={} ⇒ {}",
        ok1, ok2, ok3, ok4, ok5, ok6, ok7, ok8, ok10, hi1 && hi3, ok
    );
    ok
}

crate::ktest!(KT_DYNLINK_ELF, t_dynlink_elf);

/// ADR-893 S2.5b：120 号 arch_prctl SET_FS/GET_FS 往返 + 负样本。
fn t_arch_prctl() -> bool {
    if crate::sched::current_identity().is_none() {
        crate::sched::init_boot_task();
    }
    let Some(va) = crate::mm::alloc_user_va_range(1) else { return false };
    let Ok(frames) = crate::mm::phys_alloc(0, crate::mm::MOD_TEST) else { return false };
    let Ok(flags) = crate::mm::PageFlags::new(true, false, true) else { return false };
    let Ok(_map) = crate::mm::map(va, frames, flags) else { return false };
    let mut fr = crate::ktests::common::frame0();
    let set = crate::ktests::common::call(&mut fr, 120, 0x1002, va.0, 0);
    let get = crate::ktests::common::call(&mut fr, 120, 0x1003, va.0 + 256, 0);
    let mut got = [0u8; 8];
    let g = crate::ktests::common::get_user(va.0, 256, &mut got);
    let roundtrip = set == 0 && get == 0 && g && u64::from_le_bytes(got) == va.0;
    let bad_addr = crate::ktests::common::call(&mut fr, 120, 0x1002, 0xFFFF_8000_0000_0000, 0);
    let bad_sub = crate::ktests::common::call(&mut fr, 120, 0x9999, 0, 0);
    let _ = crate::ktests::common::call(&mut fr, 120, 0x1002, 0, 0);
    let ok = roundtrip && bad_addr == crate::user::E_INVALID && bad_sub == crate::user::E_NOT_SUPPORTED;
    crate::log_info!(
        "arch-prctl: set={} get={} roundtrip={} badaddr={} badsub={} ⇒ {}",
        set, get, roundtrip, bad_addr == crate::user::E_INVALID, bad_sub == crate::user::E_NOT_SUPPORTED, ok
    );
    ok
}

crate::ktest!(KT_ARCH_PRCTL, t_arch_prctl);