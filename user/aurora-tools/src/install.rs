//! `aurora-install`：目标盘选择/分区计划展示/二次确认/GPT 写入/根卷格式化/ESP 流式拷入。
//!
//! 本片范围见 ADR-896：ESP 字节来自 `--esp-image <path>`（宿主预组装的 ESP 镜像），
//! rootfs 骨架安装与重启执行未做；不做隐式抹除，必须显式 `--erase` + `--confirm <token>`。

use crate::{args, block, out, parttool};
use aurora_user_runtime as rt;
use aurorafs_mkfs::gpt::{self, GptError, InstallPlan};
use aurorafs_mkfs::{
    fnv1a64, install_token, parse_token, write_format, FormatWriteError, SectorIo, VOLUME_BLOCKS,
};

const EXIT_OK: u8 = 0;
const EXIT_USAGE: u8 = 2;
const EXIT_CONFIRM: u8 = 3;
const EXIT_IO: u8 = 7;
const DEFAULT_ESP_SECTORS: u32 = 262_144;

fn usage(out: &mut dyn out::Out) {
    out::s(out, "usage: aurora-install --list\n");
    out::s(out, "       aurora-install <port> [--esp-sectors N] [--root-sectors 2048] [--seed HEX]\n");
    out::s(out, "                      [--esp-image PATH] --erase [--confirm <token>]\n");
}

fn gpt_msg(e: GptError<()>) -> &'static str {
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

#[inline(never)]
fn list_devices(out: &mut dyn out::Out) -> u8 {
    let mut devices = [block::Device::EMPTY; 8];
    let n = match block::enumerate(&mut devices) {
        Ok(n) => n,
        Err(code) => {
            out::s(out, "aurora-install: blk_enum failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
    };
    out::s(out, "aurora-install: devices=");
    out::u64d(out, n as u64);
    out::s(out, "\n");
    let mut i = 0usize;
    while i < n {
        if let Some(dev) = devices.get(i) {
            out::s(out, "  dev port=");
            out::u64d(out, u64::from(dev.port));
            out::s(out, " sectors=");
            out::u64d(out, dev.sectors);
            out::s(out, " model=");
            out::bytes(out, dev.model_bytes());
            out::s(out, " serial=");
            out::bytes(out, dev.serial_bytes());
            out::s(out, "\n");
            if rt::part_info(dev.port).is_ok() {
                let _ = parttool::list_partitions(dev.port, out, true);
            } else {
                out::s(out, "    no GPT partition table\n");
            }
        }
        i += 1;
    }
    EXIT_OK
}

struct Params<'a> {
    list: bool,
    port: Option<u8>,
    esp_sectors: u32,
    root_sectors: u32,
    seed: Option<u64>,
    esp_image: Option<&'a [u8]>,
    erase: bool,
    confirm: Option<&'a [u8]>,
}

#[inline(never)]
fn parse<'a>(args: &[&'a [u8]], out: &mut dyn out::Out) -> Option<Params<'a>> {
    let mut p = Params {
        list: false,
        port: None,
        esp_sectors: DEFAULT_ESP_SECTORS,
        root_sectors: VOLUME_BLOCKS,
        seed: None,
        esp_image: None,
        erase: false,
        confirm: None,
    };
    let mut i = 0usize;
    while i < args.len() {
        let a = match args.get(i) {
            Some(v) => *v,
            None => break,
        };
        if a == b"--list" {
            p.list = true;
            i += 1;
            continue;
        }
        if a == b"--erase" {
            p.erase = true;
            i += 1;
            continue;
        }
        if a == b"--esp-sectors" || a == b"--root-sectors" || a == b"--seed" || a == b"--esp-image" || a == b"--confirm" || a == b"--port" {
            i += 1;
            let v = match args.get(i) {
                Some(v) => *v,
                None => {
                    usage(out);
                    return None;
                }
            };
            i += 1;
            if a == b"--esp-sectors" {
                p.esp_sectors = match args::parse_u32(v) {
                    Some(n) if n > 0 => n,
                    _ => return None,
                };
            } else if a == b"--root-sectors" {
                p.root_sectors = match args::parse_u32(v) {
                    Some(n) if n > 0 => n,
                    _ => return None,
                };
            } else if a == b"--seed" {
                p.seed = match args::parse_u64(v) {
                    Some(n) => Some(n),
                    None => return None,
                };
            } else if a == b"--esp-image" {
                p.esp_image = Some(v);
            } else if a == b"--port" {
                p.port = match args::parse_port(v) {
                    Some(n) => Some(n),
                    None => return None,
                };
            } else {
                p.confirm = Some(v);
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

fn validate_esp_image(path: &[u8], esp_sectors: u32) -> Result<u32, i64> {
    let h = rt::file_open(path, 0).map_err(|e| e.0)?;
    let stat = match rt::file_stat(h) {
        Ok(s) => s,
        Err(e) => {
            let _ = rt::handle_close(h);
            return Err(e.0);
        }
    };
    let _ = rt::handle_close(h);
    let size = stat.size();
    if size == 0 || size % 512 != 0 {
        return Err(rt::RTError::INVALID.0);
    }
    let cap = u64::from(esp_sectors) * 512;
    if u64::from(size) > cap {
        return Err(rt::RTError::INVALID.0);
    }
    Ok(size)
}

fn copy_esp_image(port: u8, esp_first: u64, path: &[u8], size: u32) -> Result<(), i64> {
    let h = rt::file_open(path, 0).map_err(|e| e.0)?;
    let total_sectors = u64::from(size) / 512;
    let mut sector = [0u8; 512];
    let mut s = 0u64;
    while s < total_sectors {
        let mut got = 0usize;
        while got < 512 {
            let dst = match sector.get_mut(got..) {
                Some(d) => d,
                None => {
                    let _ = rt::handle_close(h);
                    return Err(rt::RTError::IO.0);
                }
            };
            match rt::file_read(h, dst) {
                Ok(0) => {
                    let _ = rt::handle_close(h);
                    return Err(rt::RTError::IO.0);
                }
                Ok(n) => got += n,
                Err(e) => {
                    let _ = rt::handle_close(h);
                    return Err(e.0);
                }
            }
        }
        let lba = match esp_first.checked_add(s) {
            Some(v) => v,
            None => {
                let _ = rt::handle_close(h);
                return Err(rt::RTError::INVALID.0);
            }
        };
        match rt::blk_write(port, lba, &sector) {
            Ok(512) => {}
            Ok(_) => {
                let _ = rt::handle_close(h);
                return Err(rt::RTError::IO.0);
            }
            Err(e) => {
                let _ = rt::handle_close(h);
                return Err(e.0);
            }
        }
        s += 1;
    }
    let _ = rt::handle_close(h);
    Ok(())
}

fn print_plan(out: &mut dyn out::Out, plan: &InstallPlan, esp_sectors: u32, root_sectors: u32, token: u64) {
    out::s(out, "aurora-install: plan disk_guid=");
    out::guid(out, &plan.disk_guid);
    out::s(out, " disk_sectors=");
    out::u64d(out, plan.layout.disk_sectors);
    out::s(out, " last_usable=");
    out::u64d(out, plan.layout.last_usable);
    out::s(out, "\n");
    out::s(out, "aurora-install: esp first=");
    out::u64d(out, plan.esp_first);
    out::s(out, " last=");
    out::u64d(out, plan.esp_last);
    out::s(out, " sectors=");
    out::u64d(out, u64::from(esp_sectors));
    out::s(out, " uuid=");
    out::guid(out, &plan.esp.unique_guid);
    out::s(out, "\n");
    out::s(out, "aurora-install: root first=");
    out::u64d(out, plan.root_first);
    out::s(out, " last=");
    out::u64d(out, plan.root_last);
    out::s(out, " sectors=");
    out::u64d(out, u64::from(root_sectors));
    out::s(out, " uuid=");
    out::guid(out, &plan.root.unique_guid);
    out::s(out, "\n");
    out::s(out, "aurora-install: token=");
    out::token(out, token);
    out::s(out, "\n");
}

pub fn install_main(args: &[&[u8]], out: &mut dyn out::Out) -> u8 {
    let p = match parse(args, out) {
        Some(p) => p,
        None => {
            usage(out);
            return EXIT_USAGE;
        }
    };
    if p.list {
        return list_devices(out);
    }
    let port = match p.port {
        Some(v) => v,
        None => {
            usage(out);
            return EXIT_USAGE;
        }
    };
    let dev = match block::find_device(port) {
        Ok(Some(d)) => d,
        Ok(None) => {
            out::s(out, "aurora-install: block device not found\n");
            return EXIT_USAGE;
        }
        Err(code) => {
            out::s(out, "aurora-install: blk_enum failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
    };
    out::s(out, "aurora-install: target port=");
    out::u64d(out, u64::from(dev.port));
    out::s(out, " sectors=");
    out::u64d(out, dev.sectors);
    out::s(out, " model=");
    out::bytes(out, dev.model_bytes());
    out::s(out, " serial=");
    out::bytes(out, dev.serial_bytes());
    out::s(out, "\n");
    // 已有分区展示放在 dry-run（无 --confirm）路径：人先跑 dry-run 看清目标，
    // 真正写盘的确认调用不再重复做整表扫描（每次 part_enum 要读 32 个条目扇区）。
    if p.confirm.is_none() {
        if parttool::has_gpt(port) {
            out::s(out, "aurora-install: existing partitions:\n");
            if let Err(code) = parttool::list_partition_records(port, out) {
                out::s(out, "aurora-install: existing partition read failed code=");
                out::i64d(out, code);
                out::s(out, "\n");
            }
        } else {
            out::s(out, "aurora-install: existing partitions: none (no GPT)\n");
        }
    }
    let seed = p.seed.unwrap_or_else(|| fnv1a64(dev.serial_bytes()));
    let plan = match gpt::plan_install(dev.sectors, seed, p.esp_sectors, p.root_sectors) {
        Ok(plan) => plan,
        Err(e) => {
            out::s(out, "aurora-install: invalid geometry: ");
            out::s(out, gpt_msg(e));
            out::s(out, "\n");
            return EXIT_USAGE;
        }
    };
    let token = install_token(dev.serial_bytes(), p.esp_sectors, p.root_sectors);
    print_plan(out, &plan, p.esp_sectors, p.root_sectors, token);
    let esp_size = match p.esp_image {
        Some(path) => match validate_esp_image(path, p.esp_sectors) {
            Ok(size) => {
                out::s(out, "aurora-install: esp image bytes=");
                out::u64d(out, u64::from(size));
                out::s(out, "\n");
                Some(size)
            }
            Err(code) => {
                out::s(out, "aurora-install: invalid --esp-image code=");
                out::i64d(out, code);
                out::s(out, "\n");
                return EXIT_USAGE;
            }
        },
        None => None,
    };
    let confirm = match p.confirm {
        None => {
            out::s(out, "aurora-install: dry-run (no disk writes; real write needs --erase --confirm <token>)\n");
            return EXIT_OK;
        }
        Some(v) => v,
    };
    if !p.erase {
        out::s(out, "aurora-install: --erase explicit choice required; refused\n");
        return EXIT_CONFIRM;
    }
    if parse_token(confirm) != Some(token) {
        out::s(out, "aurora-install: confirm token mismatch; refused\n");
        return EXIT_CONFIRM;
    }
    if let Err(code) = block::backup_gpt(port, dev.sectors) {
        out::s(out, "aurora-install: pre-write GPT backup failed code=");
        out::i64d(out, code);
        out::s(out, "\n");
        return EXIT_IO;
    }
    if let Err(code) = block::backup_range(
        port, plan.root_first, block::MKFS_HEAD_SECTORS, block::PATH_ROOTBAK, block::PATH_ROOTBAK_DAT,
    ) {
        out::s(out, "aurora-install: pre-write root backup failed code=");
        out::i64d(out, code);
        out::s(out, "\n");
        return EXIT_IO;
    }
    let esp_bak_sectors = core::cmp::min(block::MKFS_HEAD_SECTORS, u64::from(p.esp_sectors));
    if let Err(code) = block::backup_range(
        port, plan.esp_first, esp_bak_sectors, block::PATH_ESPBAK, block::PATH_ESPBAK_DAT,
    ) {
        out::s(out, "aurora-install: pre-write ESP backup failed code=");
        out::i64d(out, code);
        out::s(out, "\n");
        return EXIT_IO;
    }
    let mut target = block::BlockTarget { port, base_lba: 0 };
    if let Err(e) = gpt::write(&mut target, &plan.layout, plan.disk_guid, &[plan.esp, plan.root]) {
        out::s(out, "aurora-install: GPT write failed: ");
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
        out::s(out, "aurora-install: GPT flush failed code=");
        out::i64d(out, code);
        out::s(out, "\n");
        return EXIT_IO;
    }
    let mut root_target = block::BlockTarget { port, base_lba: plan.root_first };
    match write_format(p.root_sectors, &mut root_target) {
        Ok(_) => {}
        Err(FormatWriteError::UnsupportedBlocks(_)) => return EXIT_USAGE,
        Err(FormatWriteError::Io(code)) => {
            out::s(out, "aurora-install: root mkfs failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
    }
    if let (Some(path), Some(size)) = (p.esp_image, esp_size) {
        if let Err(code) = copy_esp_image(port, plan.esp_first, path, size) {
            out::s(out, "aurora-install: ESP copy failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
        let mut final_target = block::BlockTarget { port, base_lba: 0 };
        if let Err(code) = final_target.flush() {
            out::s(out, "aurora-install: final flush failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
        out::s(out, "aurora-install: ESP payload copied bytes=");
        out::u64d(out, u64::from(size));
        out::s(out, "\n");
    } else {
        out::s(out, "aurora-install: warning: no --esp-image; ESP partition left untouched\n");
    }
    out::s(out, "aurora-install: ok install complete; reboot from target disk (not performed by tool) token=");
    out::token(out, token);
    out::s(out, "\n");
    EXIT_OK
}