//! 宿主工具：用共享纯库 `aurorafs-mkfs` 造一份真镜像（ADR-895 D7 的宿主调用者）。
//!
//! 用法：
//!   host-format mkfs <out.img> [blocks]
//!   host-format gpt  <out.img> <disk_sectors> <esp_sectors> <root_sectors> <seed>

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::process::ExitCode;

use aurorafs_mkfs::gpt;
use aurorafs_mkfs::{format_plan, SectorIo, SECTOR_BYTES, VOLUME_BLOCKS};

struct FileTarget {
    file: File,
}

impl SectorIo for FileTarget {
    type Error = std::io::Error;

    fn write_sector(&mut self, lba: u64, bytes: &[u8; SECTOR_BYTES]) -> Result<(), Self::Error> {
        self.file.seek(SeekFrom::Start(lba * SECTOR_BYTES as u64))?;
        self.file.write_all(bytes)
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.file.sync_all()
    }
}

fn create_image(path: &str, sectors: u64) -> Result<FileTarget, String> {
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(true)
        .open(path)
        .map_err(|e| format!("open {path}: {e}"))?;
    file.set_len(sectors * SECTOR_BYTES as u64)
        .map_err(|e| format!("set_len {path}: {e}"))?;
    Ok(FileTarget { file })
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        return Err("用法: host-format mkfs <img> [blocks] | gpt <img> <disk> <esp> <root> <seed>".into());
    }
    match args[1].as_str() {
        "mkfs" => {
            let blocks: u32 = if args.len() >= 4 {
                args[3].parse().map_err(|_| "blocks 不是数字".to_string())?
            } else {
                VOLUME_BLOCKS
            };
            let plan = format_plan(blocks).map_err(|e| format!("format_plan: {e:?}"))?;
            let mut target = create_image(&args[2], u64::from(VOLUME_BLOCKS))?;
            let written = plan.write_to(&mut target).map_err(|e| format!("write: {e}"))?;
            println!(
                "mkfs: {} locked={} written={} digest={:016x}",
                args[2],
                VOLUME_BLOCKS,
                written,
                plan.digest()
            );
            Ok(())
        }
        "gpt" => {
            if args.len() != 7 {
                return Err("用法: host-format gpt <img> <disk> <esp> <root> <seed>".into());
            }
            let disk: u64 = args[3].parse().map_err(|_| "disk 不是数字".to_string())?;
            let esp: u32 = args[4].parse().map_err(|_| "esp 不是数字".to_string())?;
            let root: u32 = args[5].parse().map_err(|_| "root 不是数字".to_string())?;
            let seed = if args[6].starts_with("0x") {
                u64::from_str_radix(&args[6][2..], 16).map_err(|_| "seed 不是十六进制".to_string())?
            } else {
                args[6].parse().map_err(|_| "seed 不是数字".to_string())?
            };
            let plan = gpt::plan_install(disk, seed, esp, root).map_err(|e| format!("plan: {e:?}"))?;
            let mut target = create_image(&args[2], disk)?;
            gpt::write(&mut target, &plan.layout, plan.disk_guid, &[plan.esp, plan.root])
                .map_err(|e| format!("gpt write: {e:?}"))?;
            target.flush().map_err(|e| format!("flush: {e}"))?;
            println!(
                "gpt: {} disk={} esp=[{},{}] root=[{},{}]",
                args[2], disk, plan.esp_first, plan.esp_last, plan.root_first, plan.root_last
            );
            Ok(())
        }
        other => Err(format!("未知子命令 {other}")),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("host-format: {message}");
            ExitCode::FAILURE
        }
    }
}