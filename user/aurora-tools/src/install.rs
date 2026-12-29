//! `aurora-install`：目标盘选择/分区计划展示/二次确认/GPT 写入/根卷格式化/ESP 流式拷入。
//!
//! 本片范围见 ADR-896：ESP 字节来自 `--esp-image <path>`（宿主预组装的 ESP 镜像），
//! rootfs 骨架安装与重启执行未做；不做隐式抹除，必须显式 `--erase` + `--confirm <token>`。

use crate::{args, block, out, parttool};
use aurora_user_runtime as rt;
use aurorafs_mkfs::fat32::{EspSizes, Fat32Error, Fat32Plan};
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
    out::s(out, "                      (--erase | --preserve) [--esp-image PATH | --esp-src DIR]\n");
    out::s(out, "                      [--rootfs-image PATH] [--rootfs-src DIR --mount-handle N\n");
    out::s(out, "                       --mount-point PATH] [--confirm <token>] [--reboot]\n");
    out::s(out, "       aurora-install --restore <port> [--header PATH --data PATH | --auto]\n");
    out::s(out, "       aurora-install --backup <port> --full\n");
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
    restore: bool,
    backup: bool,
    backup_full: bool,
    auto_restore: bool,
    header: Option<&'a [u8]>,
    data: Option<&'a [u8]>,
    port: Option<u8>,
    esp_sectors: u32,
    root_sectors: u32,
    seed: Option<u64>,
    esp_image: Option<&'a [u8]>,
    esp_src: Option<&'a [u8]>,
    rootfs_image: Option<&'a [u8]>,
    rootfs_src: Option<&'a [u8]>,
    mount_handle: Option<u64>,
    mount_point: Option<&'a [u8]>,
    erase: bool,
    preserve: bool,
    confirm: Option<&'a [u8]>,
    reboot: bool,
}

#[inline(never)]
fn parse<'a>(args: &[&'a [u8]], out: &mut dyn out::Out) -> Option<Params<'a>> {
    let mut p = Params {
        list: false,
        restore: false,
        backup: false,
        backup_full: false,
        auto_restore: false,
        header: None,
        data: None,
        port: None,
        esp_sectors: DEFAULT_ESP_SECTORS,
        root_sectors: VOLUME_BLOCKS,
        seed: None,
        esp_image: None,
        esp_src: None,
        rootfs_image: None,
        rootfs_src: None,
        mount_handle: None,
        mount_point: None,
        erase: false,
        preserve: false,
        confirm: None,
        reboot: false,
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
        if a == b"--restore" {
            p.restore = true;
            i += 1;
            continue;
        }
        if a == b"--backup" {
            p.backup = true;
            i += 1;
            continue;
        }
        if a == b"--full" {
            p.backup_full = true;
            i += 1;
            continue;
        }
        if a == b"--auto" {
            p.auto_restore = true;
            i += 1;
            continue;
        }
        if a == b"--erase" {
            p.erase = true;
            i += 1;
            continue;
        }
        if a == b"--preserve" {
            p.preserve = true;
            i += 1;
            continue;
        }
        if a == b"--reboot" {
            p.reboot = true;
            i += 1;
            continue;
        }
        if a == b"--esp-sectors"
            || a == b"--root-sectors"
            || a == b"--seed"
            || a == b"--esp-image"
            || a == b"--esp-src"
            || a == b"--rootfs-image"
            || a == b"--rootfs-src"
            || a == b"--mount-handle"
            || a == b"--mount-point"
            || a == b"--confirm"
            || a == b"--header"
            || a == b"--data"
            || a == b"--port"
        {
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
            } else if a == b"--esp-src" {
                p.esp_src = Some(v);
            } else if a == b"--rootfs-image" {
                p.rootfs_image = Some(v);
            } else if a == b"--rootfs-src" {
                p.rootfs_src = Some(v);
            } else if a == b"--mount-handle" {
                p.mount_handle = match args::parse_u64(v) {
                    Some(n) => Some(n),
                    None => return None,
                };
            } else if a == b"--mount-point" {
                p.mount_point = Some(v);
            } else if a == b"--header" {
                p.header = Some(v);
            } else if a == b"--data" {
                p.data = Some(v);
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

fn join_path(base: &[u8], name: &[u8], out: &mut [u8; 256]) -> Option<usize> {
    let mut n = 0usize;
    for &b in base {
        if n >= out.len() {
            return None;
        }
        out[n] = b;
        n += 1;
    }
    if base.last().copied() != Some(b'/') {
        if n >= out.len() {
            return None;
        }
        out[n] = b'/';
        n += 1;
    }
    for &b in name {
        if n >= out.len() {
            return None;
        }
        out[n] = b;
        n += 1;
    }
    Some(n)
}

fn existing_size(path: &[u8]) -> Result<u64, i64> {
    let h = rt::file_open(path, 0).map_err(|e| e.0)?;
    let stat = match rt::file_stat(h) {
        Ok(s) => s,
        Err(e) => {
            let _ = rt::handle_close(h);
            return Err(e.0);
        }
    };
    let _ = rt::handle_close(h);
    Ok(u64::from(stat.size()))
}

/// 从 `--esp-src` 目录读四个固定组件的大小：BOOTX64.EFI / LIMINE.CNF / LIMINE.SYS / KERNEL.ELF。
fn esp_source_sizes(dir: &[u8]) -> Result<EspSizes, i64> {
    let names: [&[u8]; 4] = [b"BOOTX64.EFI", b"LIMINE.CNF", b"LIMINE.SYS", b"KERNEL.ELF"];
    let mut sizes = [0u64; 4];
    let mut p = [0u8; 256];
    for i in 0..4 {
        let n = join_path(dir, names[i], &mut p).ok_or(rt::RTError::TOOLONG.0)?;
        let sz = existing_size(&p[..n])?;
        if sz == 0 || sz > u64::from(u32::MAX) {
            return Err(rt::RTError::INVALID.0);
        }
        sizes[i] = sz;
    }
    Ok(EspSizes {
        bootx64: sizes[0],
        limine_conf: sizes[1],
        limine_sys: sizes[2],
        kernel: sizes[3],
    })
}

/// 以最小 FAT32 计划装配 ESP（ADR-898）：元数据 + 四文件逐扇区流式写入。
#[inline(never)]
fn assemble_esp_from_dir(
    port: u8, esp_first: u64, esp_sectors: u32, dir: &[u8], sizes: EspSizes,
) -> Result<u64, i64> {
    let plan = Fat32Plan::plan(esp_sectors, sizes).map_err(|e| match e {
        Fat32Error::TooSmall => rt::RTError::INVALID.0,
        Fat32Error::FileEmpty => rt::RTError::INVALID.0,
        Fat32Error::FileTooLarge => rt::RTError::INVALID.0,
        Fat32Error::BadSize => rt::RTError::INVALID.0,
    })?;
    let mut target = block::BlockTarget { port, base_lba: esp_first };
    plan.write_metadata(&mut target)?;
    let names: [&[u8]; 4] = [b"BOOTX64.EFI", b"LIMINE.CNF", b"LIMINE.SYS", b"KERNEL.ELF"];
    let mut p = [0u8; 256];
    let mut sector = [0u8; 512];
    let mut i = 0usize;
    while i < 4 {
        let n = join_path(dir, names[i], &mut p).ok_or(rt::RTError::TOOLONG.0)?;
        let h = rt::file_open(&p[..n], 0).map_err(|e| e.0)?;
        let (_, count) = plan.file_clusters(i).ok_or(rt::RTError::INVALID.0)?;
        let mut s = 0u32;
        while s < count {
            let mut got = 0usize;
            while got < 512 {
                match rt::file_read(h, &mut sector[got..]) {
                    Ok(0) => break,
                    Ok(k) => got += k,
                    Err(e) => {
                        let _ = rt::handle_close(h);
                        return Err(e.0);
                    }
                }
            }
            if got == 0 {
                // 长度已在计划里预检；走到这里说明源文件在读取期间变短。
                let _ = rt::handle_close(h);
                return Err(rt::RTError::IO.0);
            }
            while got < 512 {
                sector[got] = 0;
                got += 1;
            }
            let rel = plan
                .file_data_sector(i, s)
                .ok_or(rt::RTError::INVALID.0)?;
            target.write_sector(rel, &sector)?;
            s += 1;
        }
        let _ = rt::handle_close(h);
        i += 1;
    }
    target.flush()?;
    Ok(plan.total_sectors() as u64)
}

fn copy_file_to_lba(port: u8, base_lba: u64, path: &[u8], size: u64) -> Result<(), i64> {
    if size == 0 || size % 512 != 0 {
        return Err(rt::RTError::INVALID.0);
    }
    let h = rt::file_open(path, 0).map_err(|e| e.0)?;
    let total = size / 512;
    let mut sector = [0u8; 512];
    let mut s = 0u64;
    while s < total {
        let mut got = 0usize;
        while got < 512 {
            match rt::file_read(h, &mut sector[got..]) {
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
        let lba = base_lba.checked_add(s).ok_or(rt::RTError::INVALID.0)?;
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

fn ensure_dir(path: &[u8]) -> Result<(), i64> {
    match rt::file_open(path, 0) {
        Ok(h) => {
            let _ = rt::handle_close(h);
            Ok(())
        }
        Err(_) => rt::mkdir(path).map_err(|e| e.0),
    }
}

#[inline(never)]
fn copy_one_file(src: &[u8], dst: &[u8]) -> Result<u64, i64> {
    let sh = rt::file_open(src, 0).map_err(|e| e.0)?;
    let size = match rt::file_stat(sh) {
        Ok(st) => u64::from(st.size()),
        Err(e) => {
            let _ = rt::handle_close(sh);
            return Err(e.0);
        }
    };
    let dh = match rt::file_open(dst, 1) {
        Ok(h) => h,
        Err(e) => {
            let _ = rt::handle_close(sh);
            return Err(e.0);
        }
    };
    let mut buf = [0u8; 512];
    let mut copied = 0u64;
    loop {
        let n = match rt::file_read(sh, &mut buf) {
            Ok(n) => n,
            Err(e) => {
                let _ = rt::handle_close(dh);
                let _ = rt::handle_close(sh);
                return Err(e.0);
            }
        };
        if n == 0 {
            break;
        }
        let mut off = 0usize;
        while off < n {
            match rt::file_write(dh, &buf[off..n]) {
                Ok(w) if w > 0 => off += w as usize,
                Ok(_) => {
                    let _ = rt::handle_close(dh);
                    let _ = rt::handle_close(sh);
                    return Err(rt::RTError::IO.0);
                }
                Err(e) => {
                    let _ = rt::handle_close(dh);
                    let _ = rt::handle_close(sh);
                    return Err(e.0);
                }
            }
        }
        copied += n as u64;
    }
    let sync = rt::fsync(dh);
    let _ = rt::handle_close(dh);
    let _ = rt::handle_close(sh);
    sync.map_err(|e| e.0)?;
    if copied != size {
        return Err(rt::RTError::IO.0);
    }
    Ok(copied)
}

/// 临时挂载目标 AuroraFS 根分区（`--mount-point`），把骨架文件拷进去后卸载（ADR-898）：
/// `SRC/INIT.ELF -> /sbin/init`，`SRC/MOTD.TXT -> /etc/motd`，可选
/// `SRC/BB.ELF -> /bin/busybox`。
#[inline(never)]
fn copy_rootfs_skeleton(mount_point: &[u8], src_dir: &[u8]) -> Result<u64, i64> {
    let mut path = [0u8; 256];
    let dirs: [&[u8]; 3] = [b"sbin", b"etc", b"bin"];
    for d in dirs {
        let n = join_path(mount_point, d, &mut path).ok_or(rt::RTError::TOOLONG.0)?;
        ensure_dir(&path[..n])?;
    }
    let mut total = 0u64;
    let mut dstp = [0u8; 256];
    let items: [(&[u8], &[u8], bool); 3] = [
        (b"INIT.ELF", b"sbin/init", true),
        (b"MOTD.TXT", b"etc/motd", false),
        (b"BB.ELF", b"bin/busybox", false),
    ];
    for (src_name, dst_rel, required) in items {
        let sn = join_path(src_dir, src_name, &mut path).ok_or(rt::RTError::TOOLONG.0)?;
        if !required && existing_size(&path[..sn]).is_err() {
            continue;
        }
        // copy_one_file 可能再次读源路径；先算出目标路径再传两个切片。
        let dn = join_path(mount_point, dst_rel, &mut dstp).ok_or(rt::RTError::TOOLONG.0)?;
        total += copy_one_file(&path[..sn], &dstp[..dn])?;
    }
    Ok(total)
}

#[inline(never)]
fn mount_and_copy_rootfs(
    port: u8, root_guid: &[u8; 16], mount_point: &[u8], mount_handle: u64, src_dir: &[u8],
) -> Result<u64, i64> {
    let _ = port;
    let mut source = [0u8; 45];
    let prefix = b"PARTUUID=";
    source[..prefix.len()].copy_from_slice(prefix);
    let g = parttool::format_guid(root_guid);
    source[prefix.len()..prefix.len() + 36].copy_from_slice(&g);
    let mh = mount_handle;
    rt::mount(&source[..45], mount_point, 2, 0, mh).map_err(|e| e.0)?;
    let result = copy_rootfs_skeleton(mount_point, src_dir);
    let un = rt::umount(mount_point, mh);
    let copied = result?;
    un.map_err(|e| e.0)?;
    Ok(copied)
}

fn run_restore(p: &Params, port: u8, out: &mut dyn out::Out) -> u8 {
    let result = if p.header.is_some() || p.data.is_some() {
        match (p.header, p.data) {
            (Some(h), Some(d)) => block::restore_pair(port, h, d).map(|n| (n, 9u8)),
            _ => Err(rt::RTError::INVALID.0),
        }
    } else {
        block::auto_restore(port)
    };
    match result {
        Ok((sectors, kind)) => {
            out::s(out, "aurora-install: restore ok sectors=");
            out::u64d(out, sectors);
            out::s(out, " backup=");
            out::u64d(out, u64::from(kind));
            out::s(out, "\n");
            EXIT_OK
        }
        Err(code) => {
            out::s(out, "aurora-install: restore failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            EXIT_IO
        }
    }
}

fn run_backup(p: &Params, dev: block::Device, out: &mut dyn out::Out) -> u8 {
    if !p.backup_full {
        out::s(out, "aurora-install: --backup requires --full\n");
        return EXIT_USAGE;
    }
    match block::backup_full_disk(dev.port, dev.sectors) {
        Ok(()) => {
            out::s(out, "aurora-install: full disk backup ok sectors=");
            out::u64d(out, dev.sectors);
            out::s(out, "\n");
            EXIT_OK
        }
        Err(code) => {
            out::s(out, "aurora-install: full disk backup failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            EXIT_IO
        }
    }
}

struct Preserved {
    esp_first: u64,
    esp_last: u64,
    esp_sectors: u32,
    esp_entry: u32,
    root_first: u64,
    root_last: u64,
    root_sectors: u32,
    root_entry: u32,
}

fn find_preserved(port: u8) -> Result<Preserved, i64> {
    let empty = parttool::PartRec {
        index: 0,
        first: 0,
        last: 0,
        type_guid: [0u8; 16],
    };
    let mut parts = [empty; 8];
    let n = parttool::read_partitions(port, &mut parts)?;
    let mut esp: Option<parttool::PartRec> = None;
    let mut root: Option<parttool::PartRec> = None;
    let mut i = 0usize;
    while i < n {
        let r = parts[i];
        if r.type_guid == gpt::ESP_TYPE_GUID && esp.is_none() {
            esp = Some(r);
        } else if r.type_guid == gpt::LINUX_DATA_GUID && root.is_none() {
            root = Some(r);
        }
        i += 1;
    }
    let (e, r) = match (esp, root) {
        (Some(e), Some(r)) => (e, r),
        _ => return Err(rt::RTError::NOTFOUND.0),
    };
    let es = e.sectors();
    let rs = r.sectors();
    if es == 0 || rs == 0 || es > u64::from(u32::MAX) || rs > u64::from(u32::MAX) {
        return Err(rt::RTError::INVALID.0);
    }
    Ok(Preserved {
        esp_first: e.first,
        esp_last: e.last,
        esp_sectors: es as u32,
        esp_entry: e.index,
        root_first: r.first,
        root_last: r.last,
        root_sectors: rs as u32,
        root_entry: r.index,
    })
}

fn print_preserved(out: &mut dyn out::Out, p: &Preserved, token: u64) {
    out::s(out, "aurora-install: preserve=1 esp first=");
    out::u64d(out, p.esp_first);
    out::s(out, " last=");
    out::u64d(out, p.esp_last);
    out::s(out, " sectors=");
    out::u64d(out, u64::from(p.esp_sectors));
    out::s(out, "\n");
    out::s(out, "aurora-install: root first=");
    out::u64d(out, p.root_first);
    out::s(out, " last=");
    out::u64d(out, p.root_last);
    out::s(out, " sectors=");
    out::u64d(out, u64::from(p.root_sectors));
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
    if p.restore {
        return run_restore(&p, port, out);
    }
    if p.backup {
        return run_backup(&p, dev, out);
    }
    if p.erase && p.preserve {
        out::s(out, "aurora-install: --erase and --preserve are mutually exclusive\n");
        return EXIT_USAGE;
    }
    if p.esp_image.is_some() && p.esp_src.is_some() {
        out::s(out, "aurora-install: --esp-image and --esp-src are mutually exclusive\n");
        return EXIT_USAGE;
    }

    // 已有分区展示放在 dry-run（无 --confirm）路径：人先跑 dry-run 看清目标，
    // 真正写盘的确认调用不再重复做整表扫描（每次 part_enum 要读 32 个条目扇区）。
    if p.confirm.is_none() && !p.preserve {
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

    let preserved = if p.preserve {
        if !parttool::has_gpt(port) {
            out::s(out, "aurora-install: --preserve requires an existing GPT; refused\n");
            return EXIT_USAGE;
        }
        match find_preserved(port) {
            Ok(v) => Some(v),
            Err(code) => {
                out::s(out, "aurora-install: --preserve needs ESP + Linux root partitions code=");
                out::i64d(out, code);
                out::s(out, "\n");
                return EXIT_USAGE;
            }
        }
    } else {
        None
    };

    let seed = p.seed.unwrap_or_else(|| fnv1a64(dev.serial_bytes()));
    let mut plan_opt: Option<InstallPlan> = None;
    let mut esp_sectors = p.esp_sectors;
    let mut root_sectors = p.root_sectors;
    if let Some(ref pr) = preserved {
        esp_sectors = pr.esp_sectors;
        root_sectors = pr.root_sectors;
    } else {
        match gpt::plan_install(dev.sectors, seed, p.esp_sectors, p.root_sectors) {
            Ok(plan) => plan_opt = Some(plan),
            Err(e) => {
                out::s(out, "aurora-install: invalid geometry: ");
                out::s(out, gpt_msg(e));
                out::s(out, "\n");
                return EXIT_USAGE;
            }
        }
    }
    let token = install_token(dev.serial_bytes(), esp_sectors, root_sectors);
    if let Some(ref pr) = preserved {
        print_preserved(out, pr, token);
    } else if let Some(ref plan) = plan_opt {
        print_plan(out, plan, esp_sectors, root_sectors, token);
    }

    let mut esp_size: Option<u32> = None;
    let mut esp_src_sizes: Option<EspSizes> = None;
    if let Some(path) = p.esp_image {
        match validate_esp_image(path, esp_sectors) {
            Ok(size) => {
                out::s(out, "aurora-install: esp image bytes=");
                out::u64d(out, u64::from(size));
                out::s(out, "\n");
                esp_size = Some(size);
            }
            Err(code) => {
                out::s(out, "aurora-install: invalid --esp-image code=");
                out::i64d(out, code);
                out::s(out, "\n");
                return EXIT_USAGE;
            }
        }
    }
    if let Some(dir) = p.esp_src {
        match esp_source_sizes(dir) {
            Ok(sizes) => {
                out::s(out, "aurora-install: esp src components=4\n");
                esp_src_sizes = Some(sizes);
            }
            Err(code) => {
                out::s(out, "aurora-install: invalid --esp-src code=");
                out::i64d(out, code);
                out::s(out, "\n");
                return EXIT_USAGE;
            }
        }
    }
    let mut rootfs_image_size: Option<u64> = None;
    if let Some(path) = p.rootfs_image {
        match existing_size(path) {
            Ok(size)
                if size > 0
                    && size % 512 == 0
                    && size <= u64::from(root_sectors) * 512 => {
                out::s(out, "aurora-install: rootfs image bytes=");
                out::u64d(out, size);
                out::s(out, "\n");
                rootfs_image_size = Some(size);
            }
            _ => {
                out::s(out, "aurora-install: invalid --rootfs-image\n");
                return EXIT_USAGE;
            }
        }
    }
    if p.rootfs_src.is_some() && !p.preserve {
        // 擦除分支也允许；但需要挂载能力句柄和已存在挂载点。
    }
    if p.rootfs_src.is_some() && (p.mount_handle.is_none() || p.mount_point.is_none()) {
        out::s(out, "aurora-install: --rootfs-src requires --mount-handle and --mount-point\n");
        return EXIT_USAGE;
    }

    let confirm = match p.confirm {
        None => {
            out::s(out, "aurora-install: dry-run (no disk writes; real write needs --erase|--preserve --confirm <token>)\n");
            return EXIT_OK;
        }
        Some(v) => v,
    };
    if !p.erase && !p.preserve {
        out::s(out, "aurora-install: --erase or --preserve explicit choice required; refused\n");
        return EXIT_CONFIRM;
    }
    if parse_token(confirm) != Some(token) {
        out::s(out, "aurora-install: confirm token mismatch; refused\n");
        return EXIT_CONFIRM;
    }

    let esp_first: u64;
    let root_first: u64;
    if let Some(ref pr) = preserved {
        esp_first = pr.esp_first;
        root_first = pr.root_first;
    } else {
        let plan = match plan_opt.as_ref() {
            Some(p) => p,
            None => return EXIT_USAGE,
        };
        esp_first = plan.esp_first;
        root_first = plan.root_first;
    }

    // 1) 写前备份（失败即拒写）。
    if let Err(code) = block::backup_gpt(port, dev.sectors) {
        out::s(out, "aurora-install: pre-write GPT backup failed code=");
        out::i64d(out, code);
        out::s(out, "\n");
        return EXIT_IO;
    }
    if let Err(code) = block::backup_range(
        port, root_first, block::MKFS_HEAD_SECTORS, block::PATH_ROOTBAK, block::PATH_ROOTBAK_DAT,
    ) {
        out::s(out, "aurora-install: pre-write root backup failed code=");
        out::i64d(out, code);
        out::s(out, "\n");
        return EXIT_IO;
    }
    if let Some(ref pr) = preserved {
        // 保留分区模式：ESP 会被整段重写，先做 v2 全量备份（不再只备份前 12 扇区）。
        if let Err(code) = block::backup_full_range(
            port, pr.esp_first, u64::from(pr.esp_sectors), block::PATH_ESPBAK, block::PATH_ESPBAK_DAT,
        ) {
            out::s(out, "aurora-install: pre-write full ESP backup failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
    } else {
        let esp_bak_sectors = core::cmp::min(block::MKFS_HEAD_SECTORS, u64::from(esp_sectors));
        if let Err(code) = block::backup_range(
            port, esp_first, esp_bak_sectors, block::PATH_ESPBAK, block::PATH_ESPBAK_DAT,
        ) {
            out::s(out, "aurora-install: pre-write ESP backup failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
    }

    // 2) 分区表：擦除分支写新 GPT；保留分支不改 GPT。
    if let Some(ref plan) = plan_opt {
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
    }

    // 3) 根分区：可写预置镜像，或 mkfs + 可选临时挂载拷 rootfs 骨架。
    if let (Some(path), Some(size)) = (p.rootfs_image, rootfs_image_size) {
        if let Err(code) = copy_file_to_lba(port, root_first, path, size) {
            out::s(out, "aurora-install: rootfs image copy failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
        out::s(out, "aurora-install: rootfs image copied bytes=");
        out::u64d(out, size);
        out::s(out, "\n");
    } else {
        let mut root_target = block::BlockTarget { port, base_lba: root_first };
        match write_format(root_sectors, &mut root_target) {
            Ok(_) => {}
            Err(FormatWriteError::UnsupportedBlocks(_)) => return EXIT_USAGE,
            Err(FormatWriteError::Io(code)) => {
                out::s(out, "aurora-install: root mkfs failed code=");
                out::i64d(out, code);
                out::s(out, "\n");
                return EXIT_IO;
            }
        }
        if let Some(src_dir) = p.rootfs_src {
            let mh = p.mount_handle.unwrap_or(0);
            let mp = p.mount_point.unwrap_or(b"/");
            let guid = if let Some(ref pr) = preserved {
                match parttool::partition_unique_guid(port, pr.root_entry) {
                    Ok(g) => g,
                    Err(code) => {
                        out::s(out, "aurora-install: read root PARTUUID failed code=");
                        out::i64d(out, code);
                        out::s(out, "\n");
                        return EXIT_IO;
                    }
                }
            } else {
                match plan_opt.as_ref() {
                    Some(pl) => pl.root.unique_guid,
                    None => return EXIT_USAGE,
                }
            };
            match mount_and_copy_rootfs(port, &guid, mp, mh, src_dir) {
                Ok(bytes) => {
                    out::s(out, "aurora-install: rootfs skeleton copied bytes=");
                    out::u64d(out, bytes);
                    out::s(out, "\n");
                }
                Err(code) => {
                    out::s(out, "aurora-install: rootfs skeleton copy failed code=");
                    out::i64d(out, code);
                    out::s(out, "\n");
                    return EXIT_IO;
                }
            }
        }
    }

    // 4) ESP：装配四组件（--esp-src）或整镜像拷入（--esp-image）。
    if let (Some(dir), Some(sizes)) = (p.esp_src, esp_src_sizes) {
        match assemble_esp_from_dir(port, esp_first, esp_sectors, dir, sizes) {
            Ok(_) => {
                out::s(out, "aurora-install: ESP assembled components=4 sectors=");
                out::u64d(out, u64::from(esp_sectors));
                out::s(out, "\n");
            }
            Err(code) => {
                out::s(out, "aurora-install: ESP assembly failed code=");
                out::i64d(out, code);
                out::s(out, "\n");
                return EXIT_IO;
            }
        }
    } else if let (Some(path), Some(size)) = (p.esp_image, esp_size) {
        if let Err(code) = copy_esp_image(port, esp_first, path, size) {
            out::s(out, "aurora-install: ESP copy failed code=");
            out::i64d(out, code);
            out::s(out, "\n");
            return EXIT_IO;
        }
        out::s(out, "aurora-install: ESP payload copied bytes=");
        out::u64d(out, u64::from(size));
        out::s(out, "\n");
    } else {
        out::s(out, "aurora-install: warning: no --esp-image/--esp-src; ESP partition left untouched\n");
    }

    if let Err(e) = rt::blk_flush(port) {
        out::s(out, "aurora-install: final flush failed code=");
        out::i64d(out, e.0);
        out::s(out, "\n");
        return EXIT_IO;
    }
    out::s(out, "aurora-install: ok install complete; reboot required to boot target; token=");
    out::token(out, token);
    out::s(out, "\n");
    if p.reboot {
        out::s(out, "aurora-install: reboot requested via ACPI reset\n");
        match rt::reboot() {
            Ok(()) => {}
            Err(e) => {
                out::s(out, "aurora-install: reboot trigger failed code=");
                out::i64d(out, e.0);
                out::s(out, "\n");
                return EXIT_IO;
            }
        }
    }
    EXIT_OK
}