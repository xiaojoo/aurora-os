//! `parttool`：GPT 只读列表与带二次确认的写入（写前备份主/备 GPT 区）。

use crate::{args, block, out};
use aurora_user_runtime as rt;
use aurorafs_mkfs::gpt::{self, GptError, InstallPlan};
use aurorafs_mkfs::{fnv1a64, parse_token, part_token, SectorIo};

const EXIT_OK: u8 = 0;
const EXIT_USAGE: u8 = 2;
const EXIT_CONFIRM: u8 = 3;
const EXIT_IO: u8 = 7;

const DEFAULT_ESP_SECTORS: u32 = 262_144;

fn usage(out: &mut dyn out::Out) {
    out::s(out, "usage: parttool list <port>\n");
    out::s(out, "       parttool write <port> [--esp-sectors N] [--root-sectors 2048] [--seed HEX] [--confirm <token>]\n");
}

fn gpt_err(e: GptError<()>) -> &'static str {
    match e {
        GptError::Io(()) => "io",
        GptError::DiskTooSmall(_) => "disk too small",
        GptError::TooManyPartitions => "too many partitions",
        GptError::PartitionOutOfRange => "partition out of range",
        GptError::PartitionOverlap => "partition overlap",
        GptError::BadUniqueGuid => "bad unique guid",
        GptError::BadGeometry => "bad geometry",
    }
}

fn print_record(out: &mut dyn out::Out, rec: &[u8]) {
    let mut idx = [0u8; 4];
    idx.copy_from_slice(&rec[0..4]);
    let mut first = [0u8; 8];
    first.copy_from_slice(&rec[4..12]);
    let mut last = [0u8; 8];
    last.copy_from_slice(&rec[12..20]);
    let mut attrs = [0u8; 8];
    attrs.copy_from_slice(&rec[20..28]);
    let mut guid = [0u8; 16];
    if let Some(g) = rec.get(28..44) {
        guid.copy_from_slice(g);
    }
    out::s(out, "  part[");
    out::u64d(out, u64::from(u32::from_le_bytes(idx)));
    out::s(out, "] first=");
    out::u64d(out, u64::from_le_bytes(first));
    out::s(out, " last=");
    out::u64d(out, u64::from_le_bytes(last));
    out::s(out, " attrs=");
    out::hex(out, u64::from_le_bytes(attrs), 16);
    out::s(out, " type=");
    out::guid(out, &guid);
    out::s(out, "\n");
}

/// 只读探测 LBA1 的 GPT 签名（1 个扇区；用于安装器决定是否展示已有分区）。
pub(crate) fn has_gpt(port: u8) -> bool {
    let mut sig = [0u8; 512];
    match rt::blk_read(port, 1, &mut sig) {
        Ok(512) => &sig[0..8] == b"EFI PART",
        _ => false,
    }
}

#[derive(Clone, Copy)]
pub struct PartRec {
    pub index: u32,
    pub first: u64,
    pub last: u64,
    pub type_guid: [u8; 16],
}

impl PartRec {
    pub(crate) fn sectors(&self) -> u64 {
        if self.last >= self.first {
            self.last - self.first + 1
        } else {
            0
        }
    }
}

/// 读出最多 `out.len()` 个已有分区（ADR-898 保留分区安装用）。
pub fn read_partitions(port: u8, out: &mut [PartRec]) -> Result<usize, i64> {
    let mut cursor = 0u32;
    let mut buf = [0u8; 480];
    let max_records = buf.len() / 48;
    let mut count = 0usize;
    loop {
        let (next, n) = rt::part_enum(port, cursor, &mut buf).map_err(|e| e.0)?;
        let n = n as usize;
        if n == 0 {
            break;
        }
        let mut i = 0usize;
        while i < n {
            let base = i * 48;
            if let Some(rec) = buf.get(base..base + 48) {
                if count < out.len() {
                    let mut idx = [0u8; 4];
                    idx.copy_from_slice(&rec[0..4]);
                    let mut first = [0u8; 8];
                    first.copy_from_slice(&rec[4..12]);
                    let mut last = [0u8; 8];
                    last.copy_from_slice(&rec[12..20]);
                    let mut guid = [0u8; 16];
                    guid.copy_from_slice(&rec[28..44]);
                    out[count] = PartRec {
                        index: u32::from_le_bytes(idx),
                        first: u64::from_le_bytes(first),
                        last: u64::from_le_bytes(last),
                        type_guid: guid,
                    };
                    count += 1;
                }
            }
            i += 1;
        }
        if n < max_records || next <= cursor {
            break;
        }
        cursor = next;
    }
    Ok(count)
}

/// 从 GPT 条目数组（LBA 2 起，每项 128B）读该条目的 unique_guid（偏移 16..32）。
pub fn partition_unique_guid(port: u8, index: u32) -> Result<[u8; 16], i64> {
    let lba = 2u64 + u64::from(index / 4);
    let slot = (index % 4) as usize;
    let mut sec = [0u8; 512];
    match rt::blk_read(port, lba, &mut sec) {
        Ok(512) => {}
        Ok(_) => return Err(rt::RTError::IO.0),
        Err(e) => return Err(e.0),
    }
    let at = slot * 128 + 16;
    let mut guid = [0u8; 16];
    guid.copy_from_slice(&sec[at..at + 16]);
    Ok(guid)
}

/// 把混合端序 GUID 写成标准 36 字节小写文本（无 NUL）。
pub fn format_guid(raw: &[u8; 16]) -> [u8; 36] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; 36];
    let order = [3usize, 2, 1, 0, 255, 5, 4, 255, 7, 6, 255, 8, 9, 255, 10, 11, 12, 13, 14, 15];
    let mut oi = 0usize;
    let mut i = 0usize;
    while i < order.len() {
        let k = order[i];
        if k == 255 {
            out[oi] = b'-';
            oi += 1;
        } else {
            let b = raw[k];
            out[oi] = HEX[(b >> 4) as usize];
            out[oi + 1] = HEX[(b & 0xf) as usize];
            oi += 2;
        }
        i += 1;
    }
    out
}

/// 只列出已有分区记录（不打印 GPT 头读数）。
/// `part_enum` 每次内部重扫全表；放满一页才继续翻页，否则 n 小于页容量即已到表尾。
pub(crate) fn list_partition_records(port: u8, out: &mut dyn out::Out) -> Result<(), i64> {
    let mut cursor = 0u32;
    let mut buf = [0u8; 480];
    let max_records = buf.len() / 48;
    loop {
        let (next, n) = rt::part_enum(port, cursor, &mut buf).map_err(|e| e.0)?;
        let n = n as usize;
        if n == 0 {
            break;
        }
        let mut i = 0usize;
        while i < n {
            let base = i * 48;
            if let Some(rec) = buf.get(base..base + 48) {
                print_record(out, rec);
            }
            i += 1;
        }
        if n < max_records || next <= cursor {
            break;
        }
        cursor = next;
    }
    Ok(())
}

pub(crate) fn list_partitions(port: u8, out: &mut dyn out::Out, show_header: bool) -> Result<(), i64> {
    if show_header {
        let info = rt::part_info(port).map_err(|e| e.0)?;
        let mut entries = [0u8; 4];
        entries.copy_from_slice(&info[0..4]);
        let mut used = [0u8; 4];
        used.copy_from_slice(&info[4..8]);
        let mut fu = [0u8; 8];
        fu.copy_from_slice(&info[8..16]);
        let mut lu = [0u8; 8];
        lu.copy_from_slice(&info[16..24]);
        out::s(out, "  gpt: entries=");
        out::u64d(out, u64::from(u32::from_le_bytes(entries)));
        out::s(out, " used=");
        out::u64d(out, u64::from(u32::from_le_bytes(used)));
        out::s(out, " first_usable=");
        out::u64d(out, u64::from_le_bytes(fu));
        out::s(out, " last_usable=");
        out::u64d(out, u64::from_le_bytes(lu));
        out::s(out, "\n");
    }
    list_partition_records(port, out)
}

#[inline(never)]
fn cmd_list(args: &[&[u8]], out: &mut dyn out::Out) -> u8 {
    let port = args.iter().find_map(|a| args::parse_port(a));
    let port = match port {
        Some(p) => p,
        None => {
            usage(out);
            return EXIT_USAGE;
        }
    };
    let dev = match block::find_device(port) {
        Ok(Some(d)) => d,
        Ok(None) => {
            out::s(out, "parttool: block device not found\n");
            return EXIT_USAGE;
        }
        Err(code) => {
            out::s(out, "parttool: blk_enum failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
    };
    out::s(out, "parttool: port=");
    out::u64d(out, u64::from(dev.port));
    out::s(out, " model=");
    out::bytes(out, dev.model_bytes());
    out::s(out, " serial=");
    out::bytes(out, dev.serial_bytes());
    out::s(out, " sectors=");
    out::u64d(out, dev.sectors);
    out::s(out, "\n");
    match list_partitions(port, out, true) {
        Ok(()) => EXIT_OK,
        Err(code) => {
            out::s(out, "parttool: no readable GPT code=");
            out::i64d(out, code);
            out::s(out, "\n");
            EXIT_IO
        }
    }
}

fn print_plan(out: &mut dyn out::Out, plan: &InstallPlan, esp_sectors: u32, root_sectors: u32, token: u64) {
    out::s(out, "parttool: plan disk_sectors=");
    out::u64d(out, plan.layout.disk_sectors);
    out::s(out, " first_usable=");
    out::u64d(out, plan.layout.first_usable);
    out::s(out, " last_usable=");
    out::u64d(out, plan.layout.last_usable);
    out::s(out, "\n");
    out::s(out, "parttool: disk_guid=");
    out::guid(out, &plan.disk_guid);
    out::s(out, "\n");
    out::s(out, "parttool: esp first=");
    out::u64d(out, plan.esp_first);
    out::s(out, " last=");
    out::u64d(out, plan.esp_last);
    out::s(out, " sectors=");
    out::u64d(out, u64::from(esp_sectors));
    out::s(out, " type=");
    out::guid(out, &plan.esp.type_guid);
    out::s(out, " uuid=");
    out::guid(out, &plan.esp.unique_guid);
    out::s(out, "\n");
    out::s(out, "parttool: root first=");
    out::u64d(out, plan.root_first);
    out::s(out, " last=");
    out::u64d(out, plan.root_last);
    out::s(out, " sectors=");
    out::u64d(out, u64::from(root_sectors));
    out::s(out, " type=");
    out::guid(out, &plan.root.type_guid);
    out::s(out, " uuid=");
    out::guid(out, &plan.root.unique_guid);
    out::s(out, "\n");
    out::s(out, "parttool: token=");
    out::token(out, token);
    out::s(out, "\n");
}

#[inline(never)]
fn cmd_write(args: &[&[u8]], out: &mut dyn out::Out) -> u8 {
    let mut port: Option<u8> = None;
    let mut esp_sectors = DEFAULT_ESP_SECTORS;
    let mut root_sectors: u32 = aurorafs_mkfs::VOLUME_BLOCKS;
    let mut seed: Option<u64> = None;
    let mut confirm: Option<&[u8]> = None;
    let mut i = 0usize;
    while i < args.len() {
        let a = match args.get(i) {
            Some(v) => *v,
            None => break,
        };
        if a == b"--esp-sectors" || a == b"--root-sectors" || a == b"--seed" || a == b"--confirm" {
            i += 1;
            let v = match args.get(i) {
                Some(v) => *v,
                None => {
                    usage(out);
                    return EXIT_USAGE;
                }
            };
            i += 1;
            if a == b"--esp-sectors" {
                esp_sectors = match args::parse_u32(v) {
                    Some(n) if n > 0 => n,
                    _ => return EXIT_USAGE,
                };
            } else if a == b"--root-sectors" {
                root_sectors = match args::parse_u32(v) {
                    Some(n) if n > 0 => n,
                    _ => return EXIT_USAGE,
                };
            } else if a == b"--seed" {
                seed = match args::parse_u64(v) {
                    Some(n) => Some(n),
                    None => return EXIT_USAGE,
                };
            } else {
                confirm = Some(v);
            }
            continue;
        }
        if port.is_none() {
            port = match args::parse_port(a) {
                Some(p) => Some(p),
                None => {
                    usage(out);
                    return EXIT_USAGE;
                }
            };
            i += 1;
            continue;
        }
        usage(out);
        return EXIT_USAGE;
    }
    let port = match port {
        Some(p) => p,
        None => {
            usage(out);
            return EXIT_USAGE;
        }
    };
    let dev = match block::find_device(port) {
        Ok(Some(d)) => d,
        Ok(None) => {
            out::s(out, "parttool: block device not found\n");
            return EXIT_USAGE;
        }
        Err(code) => {
            out::s(out, "parttool: blk_enum failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
    };
    let seed = seed.unwrap_or_else(|| fnv1a64(dev.serial_bytes()));
    let plan = match gpt::plan_install(dev.sectors, seed, esp_sectors, root_sectors) {
        Ok(p) => p,
        Err(e) => {
            out::s(out, "parttool: invalid geometry: ");
            out::s(out, gpt_err(e));
            out::s(out, "\n");
            return EXIT_USAGE;
        }
    };
    let token = part_token(dev.serial_bytes(), esp_sectors, root_sectors);
    print_plan(out, &plan, esp_sectors, root_sectors, token);
    let confirm = match confirm {
        None => {
            out::s(out, "parttool: dry-run (no disk writes; pass --confirm <token> to write)\n");
            return EXIT_OK;
        }
        Some(v) => v,
    };
    if parse_token(confirm) != Some(token) {
        out::s(out, "parttool: confirm token mismatch; refused\n");
        return EXIT_CONFIRM;
    }
    if let Err(code) = block::backup_gpt(port, dev.sectors) {
        out::s(out, "parttool: pre-write GPT backup failed code=");
        out::i64d(out, code);
        out::s(out, "; refused\n");
        return EXIT_IO;
    }
    let mut target = block::BlockTarget { port, base_lba: 0 };
    if let Err(e) = gpt::write(&mut target, &plan.layout, plan.disk_guid, &[plan.esp, plan.root]) {
        out::s(out, "parttool: GPT write failed: ");
        match e {
            GptError::Io(code) => {
                out::s(out, "io code=");
                out::i64d(out, code);
            }
            GptError::DiskTooSmall(_) => out::s(out, "disk too small"),
            GptError::TooManyPartitions => out::s(out, "too many partitions"),
            GptError::PartitionOutOfRange => out::s(out, "partition out of range"),
            GptError::PartitionOverlap => out::s(out, "partition overlap"),
            GptError::BadUniqueGuid => out::s(out, "bad unique guid"),
            GptError::BadGeometry => out::s(out, "bad geometry"),
        }
        out::s(out, "\n");
        return EXIT_IO;
    }
    if let Err(code) = target.flush() {
        out::s(out, "parttool: flush failed code=");
        out::i64d(out, code);
        out::s(out, "\n");
        return EXIT_IO;
    }
    out::s(out, "parttool: ok GPT written; token=");
    out::token(out, token);
    out::s(out, "\n");
    EXIT_OK
}

pub fn parttool_main(args: &[&[u8]], out: &mut dyn out::Out) -> u8 {
    let sub = match args.first() {
        Some(v) => *v,
        None => {
            usage(out);
            return EXIT_USAGE;
        }
    };
    let rest = args.get(1..).unwrap_or(&[]);
    if sub == b"list" {
        cmd_list(rest, out)
    } else if sub == b"write" {
        cmd_write(rest, out)
    } else {
        usage(out);
        EXIT_USAGE
    }
}