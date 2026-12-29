//! 块设备访问与 LBA 备份（只经 `aurora-user-runtime` 的 122–125 号）。

use aurora_user_runtime as rt;
use aurorafs_mkfs::SectorIo;

pub const PATH_GPTBAK: &[u8] = b"/w/GPTBAK.BIN";
pub const PATH_GPTBAK_DAT: &[u8] = b"/w/GPTBAK.DAT";
pub const PATH_ROOTBAK: &[u8] = b"/w/ROOTBAK.BIN";
pub const PATH_ROOTBAK_DAT: &[u8] = b"/w/ROOTBAK.DAT";
pub const PATH_ESPBAK: &[u8] = b"/w/ESPBAK.BIN";
pub const PATH_ESPBAK_DAT: &[u8] = b"/w/ESPBAK.DAT";
pub const PATH_MKFSBAK: &[u8] = b"/w/MKFSBAK.BIN";
pub const PATH_MKFSBAK_DAT: &[u8] = b"/w/MKFSBAK.DAT";

/// 备份头文件固定长度（一扇区；数据文件只存非零扇区）。
pub const BAK_HEADER_BYTES: u64 = 512;
/// 备份头最多覆盖 512 个扇区（位图 64 字节）。
pub const BAK_MAX_SECTORS: u64 = 512;
const BAK_MAGIC: &[u8; 8] = b"AURBAK01";

/// GPT 写会覆盖的扇区数：主表区 LBA 0..=33（34 扇区）＋备份表区最后 33 扇区。
pub const GPT_HEAD_SECTORS: u64 = 34;
pub const GPT_TAIL_SECTORS: u64 = 33;
/// mkfs 写前备份的扇区数（新卷元数据 12 扇区）。
pub const MKFS_HEAD_SECTORS: u64 = 12;

/// 以 `base_lba` 为分区起点的扇区写目标（供共享 mkfs/GPT 库使用）。
#[derive(Clone, Copy)]
pub struct BlockTarget {
    pub port: u8,
    pub base_lba: u64,
}

impl SectorIo for BlockTarget {
    type Error = i64;

    fn write_sector(&mut self, lba: u64, bytes: &[u8; 512]) -> Result<(), i64> {
        let at = self.base_lba.checked_add(lba).ok_or(rt::RTError::INVALID.0)?;
        match rt::blk_write(self.port, at, bytes) {
            Ok(512) => Ok(()),
            Ok(_) => Err(rt::RTError::IO.0),
            Err(e) => Err(e.0),
        }
    }

    fn flush(&mut self) -> Result<(), i64> {
        rt::blk_flush(self.port).map_err(|e| e.0)
    }
}

/// 一条已识别盘的身份信息。
#[derive(Clone, Copy)]
pub struct Device {
    pub port: u8,
    pub sectors: u64,
    pub model: [u8; 24],
    pub model_len: usize,
    pub serial: [u8; 20],
    pub serial_len: usize,
}

impl Device {
    pub const EMPTY: Device = Device {
        port: 0,
        sectors: 0,
        model: [0u8; 24],
        model_len: 0,
        serial: [0u8; 20],
        serial_len: 0,
    };

    pub fn serial_bytes(&self) -> &[u8] {
        self.serial.get(..self.serial_len).unwrap_or(&[])
    }

    pub fn model_bytes(&self) -> &[u8] {
        self.model.get(..self.model_len).unwrap_or(&[])
    }
}

fn trim_tail(buf: &[u8]) -> usize {
    let mut len = buf.len();
    while len > 0 {
        let last = buf[len - 1];
        if last == 0 || last == b' ' {
            len -= 1;
        } else {
            break;
        }
    }
    len
}

fn parse_record(rec: &[u8]) -> Option<Device> {
    if rec.len() < 64 {
        return None;
    }
    let mut sectors_le = [0u8; 8];
    sectors_le.copy_from_slice(rec.get(8..16)?);
    let mut model = [0u8; 24];
    model.copy_from_slice(rec.get(16..40)?);
    let mut serial = [0u8; 20];
    serial.copy_from_slice(rec.get(40..60)?);
    Some(Device {
        port: rec[0],
        sectors: u64::from_le_bytes(sectors_le),
        model_len: trim_tail(&model),
        model: model,
        serial_len: trim_tail(&serial),
        serial: serial,
    })
}

/// 枚举全部 AHCI 盘（最多 `out.len()` 条）。返回条数。
pub fn enumerate(out: &mut [Device]) -> Result<usize, i64> {
    let mut count = 0usize;
    let mut cursor = 0u32;
    // 每次只取一条记录（64 字节），保持 Ring3 单页用户栈占用最小。
    let mut raw = [0u8; 64];
    loop {
        let (next, n) = rt::blk_enum(cursor, &mut raw).map_err(|e| e.0)?;
        let n = n as usize;
        if n == 0 {
            break;
        }
        if n > 1 {
            return Err(rt::RTError::IO.0);
        }
        if let Some(dev) = parse_record(&raw) {
            if count < out.len() {
                out[count] = dev;
                count += 1;
            }
        }
        if next <= cursor {
            break;
        }
        cursor = next;
        if count >= out.len() {
            break;
        }
    }
    Ok(count)
}

pub fn find_device(port: u8) -> Result<Option<Device>, i64> {
    let mut cursor = 0u32;
    let mut raw = [0u8; 64];
    loop {
        let (next, n) = rt::blk_enum(cursor, &mut raw).map_err(|e| e.0)?;
        let n = n as usize;
        if n == 0 {
            return Ok(None);
        }
        if n > 1 {
            return Err(rt::RTError::IO.0);
        }
        if let Some(d) = parse_record(&raw) {
            if d.port == port {
                return Ok(Some(d));
            }
        }
        if next <= cursor {
            return Ok(None);
        }
        cursor = next;
    }
}

fn read_sector_into(port: u8, lba: u64, buf: &mut [u8; 512]) -> Result<(), i64> {
    match rt::blk_read(port, lba, buf) {
        Ok(512) => Ok(()),
        Ok(_) => Err(rt::RTError::IO.0),
        Err(e) => Err(e.0),
    }
}

fn backup_create(header_path: &[u8], data_path: &[u8]) -> Result<(), i64> {
    for path in [header_path, data_path] {
        match rt::fs_unlink(path) {
            Ok(()) | Err(rt::RTError::NOTFOUND) => {}
            Err(e) => return Err(e.0),
        }
    }
    rt::fs_create(header_path).map_err(|e| e.0)?;
    rt::fs_create(data_path).map_err(|e| e.0)
}

fn backup_append_exact(path: &[u8], bytes: &[u8]) -> Result<(), i64> {
    match rt::file_append(path, bytes) {
        Ok(n) if n == bytes.len() => Ok(()),
        Ok(_) => Err(rt::RTError::IO.0),
        Err(e) => Err(e.0),
    }
}

fn put_u32(buf: &mut [u8; 512], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_u64(buf: &mut [u8; 512], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

/// 把若干段 `[(start_lba, count)]` 扇区流式备份到一对 FAT 文件：
/// `header_path` 固定 512 字节（魔数、段表、非零位图），`data_path` 只存非零扇区的原始 512 字节。
/// 全零扇区不写入数据文件，靠位图记为“原样为零”；备份头最后写入，失败时调用方必须拒绝写盘。
/// 任何一步失败立即返回错误。
#[inline(never)]
fn backup_segments(
    port: u8, segs: &[(u64, u64)], header_path: &[u8], data_path: &[u8],
) -> Result<(), i64> {
    if segs.is_empty() || segs.len() > 2 {
        return Err(rt::RTError::INVALID.0);
    }
    let mut total = 0u64;
    let mut si = 0usize;
    while si < segs.len() {
        total = total
            .checked_add(segs[si].1)
            .ok_or(rt::RTError::INVALID.0)?;
        si += 1;
    }
    if total == 0 || total > BAK_MAX_SECTORS {
        return Err(rt::RTError::INVALID.0);
    }
    backup_create(header_path, data_path)?;
    let mut sector = [0u8; 512];
    let mut bits = [0u8; 64];
    let mut idx = 0u64;
    let mut nonzero = 0u32;
    let mut si = 0usize;
    while si < segs.len() {
        let (start, count) = segs[si];
        let mut j = 0u64;
        while j < count {
            let lba = start.checked_add(j).ok_or(rt::RTError::INVALID.0)?;
            read_sector_into(port, lba, &mut sector)?;
            let mut nz = false;
            let mut k = 0usize;
            while k < 512 {
                if sector[k] != 0 {
                    nz = true;
                    break;
                }
                k += 1;
            }
            if nz {
                backup_append_exact(data_path, &sector)?;
                bits[(idx / 8) as usize] |= 1u8 << ((idx % 8) as u8);
                nonzero += 1;
            }
            idx += 1;
            j += 1;
        }
        si += 1;
    }
    let h = &mut sector;
    let mut k = 0usize;
    while k < 512 {
        h[k] = 0;
        k += 1;
    }
    h[0..8].copy_from_slice(BAK_MAGIC);
    put_u32(h, 8, segs.len() as u32);
    put_u32(h, 12, 0);
    put_u64(h, 16, segs[0].0);
    put_u32(h, 24, segs[0].1 as u32);
    if segs.len() == 2 {
        put_u64(h, 32, segs[1].0);
        put_u32(h, 40, segs[1].1 as u32);
    }
    put_u32(h, 48, total as u32);
    put_u32(h, 52, nonzero);
    h[56..120].copy_from_slice(&bits);
    backup_append_exact(header_path, &h[..])
}

/// 把 `port` 的 `[start_lba, start_lba + count)` 扇区流式备份到一对 FAT 文件。
pub fn backup_range(
    port: u8, start_lba: u64, count: u64, header_path: &[u8], data_path: &[u8],
) -> Result<(), i64> {
    if count == 0 {
        return Ok(());
    }
    backup_segments(port, &[(start_lba, count)], header_path, data_path)
}

/// 备份 GPT 主表区（LBA 0..=33）与备份表区（最后 33 扇区）。
pub fn backup_gpt(port: u8, disk_sectors: u64) -> Result<(), i64> {
    if disk_sectors <= GPT_HEAD_SECTORS + GPT_TAIL_SECTORS {
        return Err(rt::RTError::INVALID.0);
    }
    let segs = [
        (0u64, GPT_HEAD_SECTORS),
        (disk_sectors - GPT_TAIL_SECTORS, GPT_TAIL_SECTORS),
    ];
    backup_segments(port, &segs, PATH_GPTBAK, PATH_GPTBAK_DAT)
}