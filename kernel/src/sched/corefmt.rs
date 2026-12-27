//! ADR-879 C10：纯 ELF64 `ET_CORE` 构图器（无 `crate::` 依赖、无分配、无浮点/向量类型）。
//!
//! 布局与字段偏移全部写死并由 `host-sigcore` 的独立解析器与 Linux 头实测值对账。
//! 前 `DATA_OFF = 4096` 字节放 `Ehdr` + `phdr[]` + `PT_NOTE`（五类 note），
//! 其后紧跟压实后的可读用户页数据（每页 4096 字节，只有整页读成功才产出 `PT_LOAD`）。
#![allow(missing_docs)]

pub const EHDR_BYTES: usize = 64;
pub const PHDR_BYTES: usize = 56;
pub const DATA_OFF: usize = 4096;
pub const SEL_CAP: usize = 64;

pub const ET_CORE: u16 = 4;
pub const EM_X86_64: u16 = 62;
pub const PT_LOAD: u32 = 1;
pub const PT_NOTE: u32 = 4;
pub const PF_X: u32 = 1;
pub const PF_W: u32 = 2;
pub const PF_R: u32 = 4;

pub const NT_PRSTATUS: u32 = 1;
pub const NT_FPREGSET: u32 = 2;
pub const NT_PRPSINFO: u32 = 3;
pub const NT_AUXV: u32 = 6;
pub const NT_FILE: u32 = 0x4649_4C65;

pub const SI_KERNEL: u32 = 0x80;
pub const AT_PAGESZ: u64 = 6;
pub const AT_NULL: u64 = 0;

pub const PRSTATUS_DESC: usize = 336;
pub const PRPSINFO_DESC: usize = 136;
pub const AUXV_DESC: usize = 32;
pub const FPREGSET_DESC: usize = 512;
pub const NT_FILE_DESC: usize = 16;
pub const NOTE_HDR_BYTES: usize = 12;
pub const NOTE_NAME_PADDED: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoreStat {
    pub bytes: usize,
    pub loads: usize,
    pub truncated: bool,
    pub failed_pages: usize,
}

fn w16(b: &mut [u8], off: usize, v: u16) {
    b[off] = v as u8;
    b[off + 1] = (v >> 8) as u8;
}

fn w32(b: &mut [u8], off: usize, v: u32) {
    for i in 0..4 {
        b[off + i] = (v >> (8 * i)) as u8;
    }
}

fn w64(b: &mut [u8], off: usize, v: u64) {
    for i in 0..8 {
        b[off + i] = (v >> (8 * i)) as u8;
    }
}

fn put(b: &mut [u8], off: usize, s: &[u8]) {
    for (i, &v) in s.iter().enumerate() {
        b[off + i] = v;
    }
}

fn align4(n: usize) -> usize {
    (n + 3) & !3
}

fn emit_note(out: &mut [u8], pos: &mut usize, n_type: u32, desc: &[u8], limit: usize) -> bool {
    let end = pos
        .checked_add(NOTE_HDR_BYTES + NOTE_NAME_PADDED + align4(desc.len()))
        .unwrap_or(usize::MAX);
    if end > limit || end > out.len() || end > DATA_OFF {
        return false;
    }
    let p = *pos;
    w32(out, p, 5);
    w32(out, p + 4, desc.len() as u32);
    w32(out, p + 8, n_type);
    put(out, p + 12, b"CORE\0");
    for b in &mut out[p + 17..p + 20] {
        *b = 0;
    }
    put(out, p + 20, desc);
    for b in &mut out[p + 20 + desc.len()..end] {
        *b = 0;
    }
    *pos = end;
    true
}

/// `regs27` 为 Linux `user_regs_struct` 顺序（r15=0 … ss=20 … gs=26）。
/// `candidates` 为 `(va, flags)`，`flags` bit0=可写、bit1=可执行，应已按 VA 升序。
/// `read_page(va, dst)` 必须恰好读 4096B 到 `dst`，返回 false 表示该页读取失败。
pub fn build_core(
    out: &mut [u8],
    page_cap: usize,
    rsp_page: u64,
    scan_truncated: bool,
    signo: u32,
    pid: u32,
    ppid: u32,
    regs27: &[u64; 27],
    fx: &[u8; 512],
    candidates: &[(u64, u8)],
    read_page: &mut dyn FnMut(u64, &mut [u8]) -> bool,
) -> Option<CoreStat> {
    if out.len() < DATA_OFF {
        return None;
    }
    let cap = page_cap.min(SEL_CAP);
    let limit = cap.min(candidates.len());
    let mut sel = [(0u64, 0u8); SEL_CAP];
    let mut sel_n = 0usize;
    let mut truncated = scan_truncated || limit < candidates.len();

    if sel_n < limit && rsp_page != 0 {
        if let Some(&(va, fl)) = candidates.iter().find(|(va, _)| va & !4095 == rsp_page) {
            sel[0] = (va & !4095, fl);
            sel_n = 1;
        }
    }
    for &(va, fl) in candidates.iter() {
        if sel_n >= limit {
            break;
        }
        let page_va = va & !4095;
        let mut seen = false;
        for i in 0..sel_n {
            if sel[i].0 == page_va {
                seen = true;
                break;
            }
        }
        if !seen {
            sel[sel_n] = (page_va, fl);
            sel_n += 1;
        }
    }
    // 候选去重后实际选中的页数少于 limit 说明候选含重复页，不是容量截断。
    let mut kept = [(0u64, 0u8); SEL_CAP];
    let mut loads = 0usize;
    let mut failed_pages = 0usize;
    for i in 0..sel_n {
        if DATA_OFF + (loads + 1) * 4096 > out.len() {
            truncated = true;
            break;
        }
        let end = DATA_OFF + (loads + 1) * 4096;
        let dst = &mut out[DATA_OFF + loads * 4096..end];
        if read_page(sel[i].0, dst) {
            kept[loads] = sel[i];
            loads += 1;
        } else {
            failed_pages += 1;
        }
    }

    let phnum = 1 + loads;
    let note_off = EHDR_BYTES + PHDR_BYTES * phnum;
    if note_off > DATA_OFF {
        return None;
    }
    for b in &mut out[..note_off] {
        *b = 0;
    }

    let mut pos = note_off;
    let mut ps = [0u8; PRSTATUS_DESC];
    w32(&mut ps, 0, signo);
    w32(&mut ps, 4, SI_KERNEL);
    w32(&mut ps, 8, 0);
    w16(&mut ps, 12, signo as u16);
    w32(&mut ps, 32, pid);
    w32(&mut ps, 36, ppid);
    for i in 0..27 {
        w64(&mut ps, 112 + i * 8, regs27[i]);
    }
    w32(&mut ps, 328, 1);
    if !emit_note(out, &mut pos, NT_PRSTATUS, &ps, DATA_OFF) {
        return None;
    }

    let mut pi = [0u8; PRPSINFO_DESC];
    pi[0] = 0;
    pi[1] = b'R';
    w32(&mut pi, 24, pid);
    w32(&mut pi, 28, ppid);
    put(&mut pi, 40, b"aurora");
    put(&mut pi, 56, b"aurora core");
    if !emit_note(out, &mut pos, NT_PRPSINFO, &pi, DATA_OFF) {
        return None;
    }

    let mut aux = [0u8; AUXV_DESC];
    w64(&mut aux, 0, AT_PAGESZ);
    w64(&mut aux, 8, 4096);
    w64(&mut aux, 16, AT_NULL);
    w64(&mut aux, 24, 0);
    if !emit_note(out, &mut pos, NT_AUXV, &aux, DATA_OFF) {
        return None;
    }

    if !emit_note(out, &mut pos, NT_FPREGSET, fx, DATA_OFF) {
        return None;
    }

    let mut nf = [0u8; NT_FILE_DESC];
    w64(&mut nf, 0, 0);
    w64(&mut nf, 8, 4096);
    if !emit_note(out, &mut pos, NT_FILE, &nf, DATA_OFF) {
        return None;
    }

    let note_end = pos;
    for b in &mut out[note_end..DATA_OFF] {
        *b = 0;
    }

    // Ehdr (ELF64)
    put(out, 0, b"\x7fELF");
    out[4] = 2;
    out[5] = 1;
    out[6] = 1;
    w16(out, 16, ET_CORE);
    w16(out, 18, EM_X86_64);
    w32(out, 20, 1);
    w64(out, 24, 0);
    w64(out, 32, EHDR_BYTES as u64);
    w64(out, 40, 0);
    w32(out, 48, 0);
    w16(out, 52, EHDR_BYTES as u16);
    w16(out, 54, PHDR_BYTES as u16);
    w16(out, 56, phnum as u16);
    w16(out, 58, 0);
    w16(out, 60, 0);
    w16(out, 62, 0);

    // phdr[0]: PT_NOTE
    let ph0 = EHDR_BYTES;
    w32(out, ph0, PT_NOTE);
    w32(out, ph0 + 4, PF_R);
    w64(out, ph0 + 8, note_off as u64);
    w64(out, ph0 + 16, 0);
    w64(out, ph0 + 24, 0);
    w64(out, ph0 + 32, (note_end - note_off) as u64);
    w64(out, ph0 + 40, (note_end - note_off) as u64);
    w64(out, ph0 + 48, 4);

    for i in 0..loads {
        let ph = EHDR_BYTES + PHDR_BYTES * (i + 1);
        let (writable, exec) = ((kept[i].1 & 1) != 0, (kept[i].1 & 2) != 0);
        let mut pflags = PF_R;
        if writable {
            pflags |= PF_W;
        }
        if exec {
            pflags |= PF_X;
        }
        w32(out, ph, PT_LOAD);
        w32(out, ph + 4, pflags);
        w64(out, ph + 8, (DATA_OFF + i * 4096) as u64);
        w64(out, ph + 16, kept[i].0);
        w64(out, ph + 24, 0);
        w64(out, ph + 32, 4096);
        w64(out, ph + 40, 4096);
        w64(out, ph + 48, 4096);
    }

    Some(CoreStat {
        bytes: DATA_OFF + loads * 4096,
        loads,
        truncated,
        failed_pages,
    })
}
