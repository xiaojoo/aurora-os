//! `mkfs.aurora`：在指定盘的分区/起始 LBA 上创建空 AuroraFS 卷。
//!
//! 默认 dry-run；`--confirm <序列号摘要>` 必须匹配才真写。
//! 真写前先把目标前 12 扇区备份到 `/w/MKFSBAK.BIN`，备份失败拒绝格式化。

use crate::{args, block, out};
use aurora_user_runtime as rt;
use aurorafs_mkfs::{
    mkfs_token, parse_token, write_format, FormatWriteError, FORMAT_SECTORS, VOLUME_BLOCKS,
};

const EXIT_OK: u8 = 0;
const EXIT_USAGE: u8 = 2;
const EXIT_CONFIRM: u8 = 3;
const EXIT_IO: u8 = 7;

struct Params<'a> {
    port: Option<u8>,
    part: Option<u32>,
    lba: Option<u64>,
    blocks: u32,
    confirm: Option<&'a [u8]>,
}

fn usage(out: &mut dyn out::Out) {
    out::s(out, "usage: mkfs.aurora <port> (--part N | --lba L) [--blocks 2048] [--confirm <token>]\n");
}

fn parse<'a>(args: &[&'a [u8]], out: &mut dyn out::Out) -> Option<Params<'a>> {
    let mut p = Params { port: None, part: None, lba: None, blocks: VOLUME_BLOCKS, confirm: None };
    let mut i = 0usize;
    while i < args.len() {
        let a = match args.get(i) {
            Some(v) => *v,
            None => break,
        };
        if a == b"--part" || a == b"--lba" || a == b"--blocks" || a == b"--confirm" || a == b"--port" {
            i += 1;
            let v = match args.get(i) {
                Some(v) => *v,
                None => {
                    usage(out);
                    return None;
                }
            };
            i += 1;
            if a == b"--part" {
                let n = match args::parse_u32(v) {
                    Some(n) if n > 0 => n,
                    _ => return None,
                };
                p.part = Some(n);
            } else if a == b"--lba" {
                p.lba = Some(match args::parse_u64(v) {
                    Some(n) => n,
                    None => return None,
                });
            } else if a == b"--blocks" {
                p.blocks = match args::parse_u32(v) {
                    Some(n) => n,
                    None => return None,
                };
            } else if a == b"--port" {
                p.port = match args::parse_port(v) {
                    Some(n) => Some(n),
                    None => return None,
                };
            } else if a == b"--confirm" {
                p.confirm = Some(v);
            } else {
                return None;
            }
            continue;
        }
        if p.port.is_none() {
            p.port = match args::parse_port(a) {
                Some(v) => Some(v),
                None => {
                    usage(out);
                    return None;
                }
            };
            i += 1;
            continue;
        }
        usage(out);
        return None;
    }
    Some(p)
}

fn find_partition(port: u8, number: u32) -> Result<Option<(u64, u64)>, i64> {
    let mut cursor = 0u32;
    let mut buf = [0u8; 480];
    loop {
        let (next, n) = rt::part_enum(port, cursor, &mut buf).map_err(|e| e.0)?;
        let n = n as usize;
        if n == 0 {
            return Ok(None);
        }
        let mut i = 0usize;
        while i < n {
            let base = i * 48;
            if let Some(rec) = buf.get(base..base + 48) {
                let mut idx = [0u8; 4];
                idx.copy_from_slice(&rec[0..4]);
                let index = u32::from_le_bytes(idx);
                if index.checked_add(1) == Some(number) {
                    let mut f = [0u8; 8];
                    f.copy_from_slice(&rec[4..12]);
                    let mut l = [0u8; 8];
                    l.copy_from_slice(&rec[12..20]);
                    return Ok(Some((u64::from_le_bytes(f), u64::from_le_bytes(l))));
                }
            }
            i += 1;
        }
        if next <= cursor {
            return Ok(None);
        }
        cursor = next;
    }
}

pub fn mkfs_main(args: &[&[u8]], out: &mut dyn out::Out) -> u8 {
    let p = match parse(args, out) {
        Some(p) => p,
        None => {
            usage(out);
            return EXIT_USAGE;
        }
    };
    let port = match p.port {
        Some(v) => v,
        None => {
            usage(out);
            return EXIT_USAGE;
        }
    };
    if p.part.is_some() == p.lba.is_some() {
        out::s(out, "mkfs.aurora: need exactly one of --part N or --lba L\n");
        return EXIT_USAGE;
    }
    if p.blocks != VOLUME_BLOCKS {
        out::s(out, "mkfs.aurora: unsupported --blocks ");
        out::u64d(out, u64::from(p.blocks));
        out::s(out, " (only 2048 blocks supported)\n");
        return EXIT_USAGE;
    }
    let dev = match block::find_device(port) {
        Ok(Some(d)) => d,
        Ok(None) => {
            out::s(out, "mkfs.aurora: block device not found port=");
            out::u64d(out, u64::from(port));
            out::s(out, "\n");
            return EXIT_USAGE;
        }
        Err(code) => {
            out::s(out, "mkfs.aurora: blk_enum failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
    };
    let base_lba = if let Some(lba) = p.lba {
        lba
    } else if let Some(part) = p.part {
        match find_partition(port, part) {
            Ok(Some((first, last))) => {
                let need_last = match first.checked_add(u64::from(VOLUME_BLOCKS) - 1) {
                    Some(v) => v,
                    None => {
                        out::s(out, "mkfs.aurora: partition range overflow\n");
                        return EXIT_USAGE;
                    }
                };
                if need_last > last {
                    out::s(out, "mkfs.aurora: partition too small for 2048 blocks\n");
                    return EXIT_USAGE;
                }
                first
            }
            Ok(None) => {
                out::s(out, "mkfs.aurora: partition not found\n");
                return EXIT_USAGE;
            }
            Err(code) => {
                out::s(out, "mkfs.aurora: part_enum failed code=");
                out::i64d(out, code);
                out::s(out, "\n");
                return EXIT_IO;
            }
        }
    } else {
        return EXIT_USAGE;
    };
    let end_lba = match base_lba.checked_add(u64::from(VOLUME_BLOCKS)) {
        Some(v) if v <= dev.sectors => v,
        _ => {
            out::s(out, "mkfs.aurora: target range exceeds device capacity\n");
            return EXIT_USAGE;
        }
    };
    let token = mkfs_token(dev.serial_bytes(), p.blocks);

    out::s(out, "mkfs.aurora: port=");
    out::u64d(out, u64::from(dev.port));
    out::s(out, " model=");
    out::bytes(out, dev.model_bytes());
    out::s(out, " serial=");
    out::bytes(out, dev.serial_bytes());
    out::s(out, " sectors=");
    out::u64d(out, dev.sectors);
    out::s(out, "\n");
    out::s(out, "mkfs.aurora: target base_lba=");
    out::u64d(out, base_lba);
    out::s(out, " end_lba=");
    out::u64d(out, end_lba - 1);
    out::s(out, " blocks=");
    out::u64d(out, u64::from(p.blocks));
    out::s(out, " token=");
    out::token(out, token);
    out::s(out, "\n");

    let confirm = match p.confirm {
        None => {
            out::s(out, "mkfs.aurora: dry-run (no disk writes; pass --confirm <token> to write)\n");
            return EXIT_OK;
        }
        Some(v) => v,
    };
    if parse_token(confirm) != Some(token) {
        out::s(out, "mkfs.aurora: confirm token mismatch; refused\n");
        return EXIT_CONFIRM;
    }
    if let Err(code) = block::backup_range(
        port, base_lba, block::MKFS_HEAD_SECTORS, block::PATH_MKFSBAK, block::PATH_MKFSBAK_DAT,
    ) {
        out::s(out, "mkfs.aurora: pre-write LBA backup failed code=");
        out::i64d(out, code);
        out::s(out, "; refused\n");
        return EXIT_IO;
    }
    let mut target = block::BlockTarget { port, base_lba };
    match write_format(p.blocks, &mut target) {
        Ok(written) => {
            out::s(out, "mkfs.aurora: ok written_sectors=");
            out::u64d(out, written as u64);
            out::s(out, " format=");
            out::u64d(out, FORMAT_SECTORS as u64);
            out::s(out, " token=");
            out::token(out, token);
            out::s(out, "\n");
            EXIT_OK
        }
        Err(FormatWriteError::UnsupportedBlocks(_)) => EXIT_USAGE,
        Err(FormatWriteError::Io(code)) => {
            out::s(out, "mkfs.aurora: write failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            EXIT_IO
        }
    }
}