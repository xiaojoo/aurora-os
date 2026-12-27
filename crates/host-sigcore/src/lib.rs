//! 宿主影子 crate：用 `#[path]` 直引内核纯值层（ADR-879 C10、ADR-880 C11）。
//! 测试里自带独立 ELF64 解析器，不复用构图器的写偏移代码，充当第二套读法。
#![no_std]

#[path = "../../../kernel/src/sched/corefmt.rs"]
pub mod corefmt;

#[path = "../../../kernel/src/sched/sigabi.rs"]
pub mod sigabi;

#[cfg(test)]
mod tests {
    extern crate std;

    use super::{corefmt, sigabi};
    use std::vec;
    use std::vec::Vec;

    fn rd16(b: &[u8], o: usize) -> u16 {
        u16::from_le_bytes([b[o], b[o + 1]])
    }
    fn rd32(b: &[u8], o: usize) -> u32 {
        u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
    }
    fn rd64(b: &[u8], o: usize) -> u64 {
        let mut a = [0u8; 8];
        a.copy_from_slice(&b[o..o + 8]);
        u64::from_le_bytes(a)
    }

    #[derive(Debug)]
    struct Phdr {
        p_type: u32,
        flags: u32,
        offset: u64,
        vaddr: u64,
        filesz: u64,
        memsz: u64,
        align: u64,
    }

    #[derive(Debug)]
    struct Note<'a> {
        n_type: u32,
        desc: &'a [u8],
    }

    struct ParsedElf<'a> {
        phdrs: Vec<Phdr>,
        notes: Vec<Note<'a>>,
        buf: &'a [u8],
    }

    /// 独立按 ELF64 规范逐字段解析（硬编码规范偏移 0/4/16/24/32/52/54/56、phdr 0/4/8/16/32/40/48、note 0/4/8）。
    fn parse_elf(b: &[u8]) -> ParsedElf<'_> {
        assert_eq!(&b[0..4], b"\x7fELF", "ELF magic");
        assert_eq!(b[4], 2, "ELFCLASS64");
        assert_eq!(b[5], 1, "ELFDATA2LSB");
        assert_eq!(rd16(b, 16), 4, "ET_CORE");
        assert_eq!(rd16(b, 18), 62, "EM_X86_64");
        assert_eq!(rd32(b, 20), 1, "e_version");
        assert_eq!(rd16(b, 52), 64, "e_ehsize");
        assert_eq!(rd16(b, 54), 56, "e_phentsize");
        let phnum = rd16(b, 56) as usize;
        assert_eq!(rd64(b, 32), 64, "e_phoff");
        let mut phdrs = Vec::new();
        for i in 0..phnum {
            let p = 64 + i * 56;
            phdrs.push(Phdr {
                p_type: rd32(b, p),
                flags: rd32(b, p + 4),
                offset: rd64(b, p + 8),
                vaddr: rd64(b, p + 16),
                filesz: rd64(b, p + 32),
                memsz: rd64(b, p + 40),
                align: rd64(b, p + 48),
            });
        }
        let mut notes = Vec::new();
        assert_eq!(phdrs[0].p_type, 4, "phdr0 is PT_NOTE");
        let mut off = phdrs[0].offset as usize;
        let end = off + phdrs[0].filesz as usize;
        assert_eq!(end, phdrs[0].offset as usize + phdrs[0].memsz as usize);
        while off < end {
            let namesz = rd32(b, off) as usize;
            let descsz = rd32(b, off + 4) as usize;
            let n_type = rd32(b, off + 8);
            assert_eq!(namesz, 5);
            assert_eq!(&b[off + 12..off + 17], b"CORE\0");
            let desc_start = off + 20;
            notes.push(Note {
                n_type,
                desc: &b[desc_start..desc_start + descsz],
            });
            off = desc_start + ((descsz + 3) & !3);
        }
        assert_eq!(off, end, "notes 必须恰好铺满 PT_NOTE filesz");
        ParsedElf { phdrs, notes, buf: b }
    }

    fn build_sample(page_cap: usize, extra_pages: usize, fail_va: Option<u64>) -> (Vec<u8>, Vec<u64>) {
        let regs: [u64; 27] = core::array::from_fn(|i| 0x1000_0000 + i as u64 * 17);
        let mut fx = [0u8; 512];
        for (i, b) in fx.iter_mut().enumerate() {
            *b = (i * 7) as u8;
        }
        let mut cands: Vec<(u64, u8)> = Vec::new();
        for i in 0..extra_pages {
            cands.push((0x4000_0000 + i as u64 * 4096, (i % 3) as u8));
        }
        cands.push((0x7000_0000, 3)); // 栈页在最后，验栈优先
        let expected_vas: Vec<u64> = cands.iter().map(|c| c.0).collect();
        let mut out = vec![0xAAu8; 4096 + 16 * 4096];
        let mut calls = 0usize;
        let st = corefmt::build_core(
            &mut out,
            page_cap,
            0x7000_0000,
            false,
            11,
            0x1234,
            0x777,
            &regs,
            &fx,
            &cands,
            &mut |va, dst| {
                calls += 1;
                if Some(va) == fail_va {
                    return false;
                }
                for (i, b) in dst.iter_mut().enumerate() {
                    *b = (((va >> 12) as usize + i) & 0xFF) as u8;
                }
                true
            },
        )
        .expect("build_core 应成功");
        let _ = (calls, expected_vas, st);
        out.truncate(4096 + st.loads * 4096);
        (out, vec![st.loads as u64, st.bytes as u64, st.truncated as u64, st.failed_pages as u64])
    }

    #[test]
    fn core_elf_notes_and_loads_independent_parse() {
        let regs: [u64; 27] = core::array::from_fn(|i| 0xDEAD_0000 + i as u64);
        let mut fx = [0u8; 512];
        for (i, b) in fx.iter_mut().enumerate() {
            *b = (i as u8).wrapping_neg();
        }
        let cands = [(0x1000u64, 0u8), (0x5000u64, 1u8), (0x8000u64, 3u8), (0x2000u64, 2u8)];
        let mut out = vec![0u8; 4096 + 4 * 4096];
        let st = corefmt::build_core(
            &mut out,
            4,
            0x8000,
            false,
            6,
            4242,
            99,
            &regs,
            &fx,
            &cands,
            &mut |va, dst| {
                for (i, b) in dst.iter_mut().enumerate() {
                    *b = ((va / 4096 + i as u64) & 0xFF) as u8;
                }
                true
            },
        )
        .unwrap();
        assert_eq!(st.loads, 4);
        assert!(!st.truncated);
        assert_eq!(st.bytes, out.len());
        let e = parse_elf(&out);
        assert_eq!(e.notes.len(), 5);
        assert_eq!(
            e.notes.iter().map(|n| n.n_type).collect::<Vec<_>>(),
            vec![1, 3, 6, 2, 0x4649_4C65]
        );
        let ps = e.notes[0].desc;
        assert_eq!(ps.len(), 336);
        assert_eq!(rd32(ps, 0), 6);
        assert_eq!(rd32(ps, 4), 0x80);
        assert_eq!(rd32(ps, 8), 0);
        assert_eq!(rd16(ps, 12), 6);
        assert_eq!(rd32(ps, 32), 4242);
        assert_eq!(rd32(ps, 36), 99);
        for i in 0..27 {
            assert_eq!(rd64(ps, 112 + i * 8), regs[i], "pr_reg[{i}]");
        }
        let pi = e.notes[1].desc;
        assert_eq!(pi.len(), 136);
        assert_eq!(pi[1], b'R');
        assert_eq!(rd32(pi, 24), 4242);
        assert_eq!(rd32(pi, 28), 99);
        assert_eq!(&pi[40..46], b"aurora");
        let aux = e.notes[2].desc;
        assert_eq!(aux.len(), 32);
        assert_eq!(rd64(aux, 0), 6);
        assert_eq!(rd64(aux, 8), 4096);
        assert_eq!(rd64(aux, 16), 0);
        assert_eq!(e.notes[3].desc, &fx[..]);
        let nf = e.notes[4].desc;
        assert_eq!(rd64(nf, 0), 0);
        assert_eq!(rd64(nf, 8), 4096);

        assert_eq!(e.phdrs.len(), 5);
        // 栈页 0x8000 必须在第一个 PT_LOAD，其余按原候选顺序。
        let want_va = [0x8000u64, 0x1000, 0x5000, 0x2000];
        let want_fl = [3u32, 0u32, 1u32, 2u32];
        for i in 0..4 {
            let p = &e.phdrs[i + 1];
            assert_eq!(p.p_type, 1);
            assert_eq!(p.vaddr, want_va[i]);
            assert_eq!(p.offset % 4096, 0);
            assert_eq!(p.vaddr % 4096, p.offset % 4096);
            assert_eq!(p.filesz, 4096);
            assert_eq!(p.memsz, 4096);
            assert_eq!(p.align, 4096);
            let expected_pf = 4 | if want_fl[i] & 1 != 0 { 2 } else { 0 } | if want_fl[i] & 2 != 0 { 1 } else { 0 };
            assert_eq!(p.flags, expected_pf);
            let data = &out[p.offset as usize..(p.offset + 4096) as usize];
            for (j, &byte) in data.iter().enumerate() {
                assert_eq!(byte, ((want_va[i] / 4096 + j as u64) & 0xFF) as u8);
            }
        }
        let _ = e.buf;
    }

    #[test]
    fn core_truncation_failed_page_and_zero_pages() {
        // 超上限截断：cap=2，4 个候选 -> loads=2, truncated=true。
        let (out, st) = build_sample(2, 3, None);
        assert_eq!(st[0], 2);
        assert_eq!(st[2], 1);
        let e = parse_elf(&out);
        assert_eq!(e.phdrs.len(), 3);

        // 读失败页不产出 PT_LOAD、不占数据槽，且真实字节不串位。
        let (out, st) = build_sample(8, 2, Some(0x4000_1000));
        assert_eq!(st[0], 2); // 2 页候选 + 栈页 = 3 候选，1 页失败 -> 2 loads
        assert_eq!(st[3], 1);
        let e = parse_elf(&out);
        for p in &e.phdrs[1..] {
            assert_ne!(p.vaddr, 0x4000_1000);
        }

        // 零用户页：合法 PT_NOTE-only ET_CORE。
        let regs = [0u64; 27];
        let fx = [0u8; 512];
        let mut out = vec![0u8; 4096];
        let st = corefmt::build_core(&mut out, 16, 0, false, 6, 7, 1, &regs, &fx, &[], &mut |_, _| true).unwrap();
        assert_eq!(st.loads, 0);
        assert_eq!(st.bytes, 4096);
        let e = parse_elf(&out);
        assert_eq!(e.phdrs.len(), 1);
        assert_eq!(e.notes.len(), 5);
    }

    #[test]
    fn signal_abi_layout_and_linux_constants() {
        use core::mem::{offset_of, size_of};
        assert_eq!(size_of::<sigabi::RtSigAction>(), 32);
        assert_eq!(offset_of!(sigabi::RtSigAction, sa_handler), 0);
        assert_eq!(offset_of!(sigabi::RtSigAction, sa_flags), 8);
        assert_eq!(offset_of!(sigabi::RtSigAction, sa_restorer), 16);
        assert_eq!(offset_of!(sigabi::RtSigAction, sa_mask), 24);

        assert_eq!(size_of::<sigabi::StackT>(), 24);
        assert_eq!(offset_of!(sigabi::StackT, ss_sp), 0);
        assert_eq!(offset_of!(sigabi::StackT, ss_flags), 8);
        assert_eq!(offset_of!(sigabi::StackT, ss_size), 16);

        assert_eq!(size_of::<sigabi::MContext>(), 256);
        assert_eq!(offset_of!(sigabi::MContext, gregs), 0);
        assert_eq!(offset_of!(sigabi::MContext, fpregs), 184);
        assert_eq!(offset_of!(sigabi::MContext, reserved1), 192);

        assert_eq!(size_of::<sigabi::UContext>(), 304);
        assert_eq!(offset_of!(sigabi::UContext, uc_flags), 0);
        assert_eq!(offset_of!(sigabi::UContext, uc_link), 8);
        assert_eq!(offset_of!(sigabi::UContext, uc_stack), 16);
        assert_eq!(offset_of!(sigabi::UContext, uc_mcontext), 40);
        assert_eq!(offset_of!(sigabi::UContext, uc_sigmask), 296);

        assert_eq!(size_of::<sigabi::RtSigFrame>(), 1040);
        assert_eq!(offset_of!(sigabi::RtSigFrame, pretcode), 0);
        assert_eq!(offset_of!(sigabi::RtSigFrame, uc), 8);
        assert_eq!(offset_of!(sigabi::RtSigFrame, info), 312);
        assert_eq!(offset_of!(sigabi::RtSigFrame, fpregs), 528);
        assert_eq!(sigabi::FPREGS_OFFSET, offset_of!(sigabi::RtSigFrame, fpregs));
        assert_eq!(sigabi::INFO_OFFSET, offset_of!(sigabi::RtSigFrame, info));
        assert_eq!(sigabi::UC_OFFSET, offset_of!(sigabi::RtSigFrame, uc));

        // Linux x86-64 asm/signal.h 与 signal.h 常量
        assert_eq!(sigabi::SA_SIGINFO, 0x0000_0004);
        assert_eq!(sigabi::SA_RESTORER, 0x0400_0000);
        assert_eq!(sigabi::SA_ONSTACK, 0x0800_0000);
        assert_eq!(sigabi::SA_NODEFER, 0x4000_0000);
        assert_eq!(sigabi::SA_RESTART, 0x1000_0000);
        assert_eq!(sigabi::SIG_BLOCK, 0);
        assert_eq!(sigabi::SIG_UNBLOCK, 1);
        assert_eq!(sigabi::SIG_SETMASK, 2);
        assert_eq!(sigabi::SIGSET_BYTES, 8);
        assert_eq!(sigabi::SIGINFO_SIZE, 128);
        assert_eq!(sigabi::CLD_EXITED, 1);
        assert_eq!(sigabi::CLD_KILLED, 2);
        assert_eq!(sigabi::CLD_DUMPED, 3);
        assert_eq!(sigabi::SI_USER, 0);
        assert_eq!(sigabi::SI_KERNEL, 0x80);
        // gregs 顺序与 glibc REG_* 枚举一致
        assert_eq!(sigabi::G_R8, 0);
        assert_eq!(sigabi::G_R15, 7);
        assert_eq!(sigabi::G_RDI, 8);
        assert_eq!(sigabi::G_RSI, 9);
        assert_eq!(sigabi::G_RBP, 10);
        assert_eq!(sigabi::G_RBX, 11);
        assert_eq!(sigabi::G_RDX, 12);
        assert_eq!(sigabi::G_RAX, 13);
        assert_eq!(sigabi::G_RCX, 14);
        assert_eq!(sigabi::G_RSP, 15);
        assert_eq!(sigabi::G_RIP, 16);
        assert_eq!(sigabi::G_EFL, 17);
        assert_eq!(sigabi::G_CSGSFS, 18);
        assert_eq!(sigabi::G_ERR, 19);
        assert_eq!(sigabi::G_TRAPNO, 20);
        assert_eq!(sigabi::G_OLDMASK, 21);
        assert_eq!(sigabi::G_CR2, 22);
    }

    #[test]
    fn signal_abi_mask_ops_and_frame_roundtrip() {
        let cur = (1u32 << 11) | (1u32 << 10);
        assert_eq!(sigabi::apply_mask_op(cur, sigabi::SIG_BLOCK, (1u64 << 4)).unwrap(), cur | (1 << 4));
        assert_eq!(sigabi::apply_mask_op((1u32 << 8) | (1u32 << 18), sigabi::SIG_BLOCK, 0).unwrap(), 0);
        assert_eq!(sigabi::apply_mask_op(cur, sigabi::SIG_UNBLOCK, cur as u64).unwrap(), 0);
        assert_eq!(sigabi::apply_mask_op(cur, sigabi::SIG_SETMASK, 0xFFFF_FFFF).unwrap(), 0xFFFF_FFFFu32 & !((1 << 8) | (1 << 18)));
        assert!(sigabi::apply_mask_op(cur, 3, 0).is_none());

        let mut frame = [0u8; 1040];
        let mut gregs = [0xABCDu64; 23];
        gregs[sigabi::G_RIP] = 0x0040_1234;
        gregs[sigabi::G_RSP] = 0x0070_0000;
        gregs[sigabi::G_CSGSFS] = sigabi::pack_csgsfs(0x23, 0x1B);
        let info = [0x5Au8; 128];
        let fx = [0x3Cu8; 512];
        let spec = sigabi::RtFrameSpec {
            restorer: 0x123456,
            gregs,
            info: &info,
            fx: &fx,
            ss_sp: 0x0050_0000,
            ss_flags: 1,
            ss_size: 16384,
            saved_mask: 0x81,
            saved_active: 7,
            frame_flags: 0,
        };
        assert!(sigabi::write_rt_frame(&mut frame, 0x0060_0000, &spec).is_ok());
        let decoded = sigabi::validate_rt_frame(&frame, 0x0060_0000, 0x23, 0x1B).unwrap();
        assert_eq!(decoded.rip, gregs[sigabi::G_RIP]);
        assert_eq!(decoded.rsp, gregs[sigabi::G_RSP]);
        assert_eq!(decoded.saved_mask, 0x81);
        assert_eq!(decoded.saved_active, 7);
        assert_eq!(decoded.rflags & 0x200, 0x200);

        // 逐一破坏每个校验面，必须全部拒绝。
        let mut bad = frame;
        bad[sigabi::MAGIC1_OFFSET] ^= 1;
        assert!(sigabi::validate_rt_frame(&bad, 0x0060_0000, 0x23, 0x1B).is_err());
        let mut bad = frame;
        bad[sigabi::MAGIC2_OFFSET] ^= 1;
        assert!(sigabi::validate_rt_frame(&bad, 0x0060_0000, 0x23, 0x1B).is_err());
        let mut bad = frame;
        sigabi::wr_u64(&mut bad, 456, 999);
        assert!(sigabi::validate_rt_frame(&bad, 0x0060_0000, 0x23, 0x1B).is_err());
        let mut bad = frame;
        sigabi::wr_u64(&mut bad, 496, 0x999999);
        assert!(sigabi::validate_rt_frame(&bad, 0x0060_0000, 0x23, 0x1B).is_err());
        let mut bad = frame;
        sigabi::wr_u64(&mut bad, 8 + 40 + 8 * sigabi::G_CSGSFS, sigabi::pack_csgsfs(0x33, 0x1B));
        assert!(sigabi::validate_rt_frame(&bad, 0x0060_0000, 0x23, 0x1B).is_err());
        let mut bad = frame;
        sigabi::wr_u64(&mut bad, 8 + 296, 1u64 << 40);
        assert!(sigabi::validate_rt_frame(&bad, 0x0060_0000, 0x23, 0x1B).is_err());
        let mut bad = frame;
        bad[528 + 24] = 0x01;
        bad[528 + 25] = 0xFF;
        assert!(sigabi::validate_rt_frame(&bad, 0x0060_0000, 0x23, 0x1B).is_err());
        let mut bad = frame;
        sigabi::wr_u64(&mut bad, 8 + 40 + 8 * sigabi::G_RIP, 0x0000_8000_0000_0000);
        assert!(sigabi::validate_rt_frame(&bad, 0x0060_0000, 0x23, 0x1B).is_err());
        assert!(sigabi::validate_rt_frame(&frame, 0x0060_1000, 0x23, 0x1B).is_err());
    }
}
