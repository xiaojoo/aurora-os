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
pub const PATH_FULLBAK: &[u8] = b"/w/FULLBAK.BIN";
pub const PATH_FULLBAK_DAT: &[u8] = b"/w/FULLBAK.DAT";

/// 备份头文件固定长度（一扇区；数据文件只存非零扇区）。
pub const BAK_HEADER_BYTES: u64 = 512;
/// 备份头最多覆盖 512 个扇区（位图 64 字节，v1 格式）。
pub const BAK_MAX_SECTORS: u64 = 512;
const BAK_MAGIC: &[u8; 8] = b"AURBAK01";
const BAK2_MAGIC: &[u8; 8] = b"AURBAK02";
const BAK3_MAGIC: &[u8; 8] = b"AURBAK03";
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const BAK3_BM_CHUNK: usize = 64; // 64 字节位图 = 512 个扇区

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

/// 枚举全部块设备（最多 `out.len()` 条）：AHCI 端口 0..31、virtio-blk `0x40..=0x7F`、
/// NVMe `0x80`。设备号与 `SYS_BLK_ENUM` 记录首字节一致。返回条数。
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

fn fnv_update(mut h: u64, bytes: &[u8]) -> u64 {
    let mut i = 0usize;
    while i < bytes.len() {
        h ^= u64::from(bytes[i]);
        h = h.wrapping_mul(0x100_0000_01b3);
        i += 1;
    }
    h
}

/// v3 稀疏整段备份（ADR-898）：覆盖 `[start_lba, start_lba+count)` 任意长度，
/// 数据文件布局为 `位图(按 512 扇区对齐到 64B 块) + 非零扇区原始 512B 流`。
/// 头文件仍固定 512B，记 start/count/位图长度/非零计数/FNV-1a 校验和。
///
/// 为什么不是 v2 连续流：目标盘 16 MiB，而 `/w` 可写卷只有 1 MiB；v2 写满 16 MiB
/// 既放不下，也在 FAT 追加时随链长退化。稀疏 v3 只存非零扇区（新装机盘通常几百
/// 扇区），并且恢复时先校验长度+校验和再写回，保留“拒写坏备份”的语义。
#[inline(never)]
pub fn backup_full_range(
    port: u8, start_lba: u64, count: u64, header_path: &[u8], data_path: &[u8],
) -> Result<(), i64> {
    if count == 0 {
        return Err(rt::RTError::INVALID.0);
    }
    let _last = start_lba.checked_add(count - 1).ok_or(rt::RTError::INVALID.0)?;
    let bm_len = count.checked_add(7).ok_or(rt::RTError::INVALID.0)? / 8;
    let bm_stored = (bm_len + 63) / 64 * 64;
    if bm_stored == 0 || bm_stored > u64::from(u32::MAX) {
        return Err(rt::RTError::INVALID.0);
    }
    backup_create(header_path, data_path)?;
    let mut sector = [0u8; 512];
    let mut bm = [0u8; BAK3_BM_CHUNK];
    let mut nonzero = 0u64;
    let mut checksum = FNV_OFFSET;
    let mut i = 0u64;
    while i < count {
        let lba = start_lba.checked_add(i).ok_or(rt::RTError::INVALID.0)?;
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
        let bpos = (i % 512) as usize;
        if nz {
            bm[bpos / 8] |= 1u8 << ((bpos % 8) as u8);
            nonzero += 1;
            checksum = fnv_update(checksum, &sector);
        }
        if bpos == 511 || i + 1 == count {
            backup_append_exact(data_path, &bm)?;
            bm = [0u8; BAK3_BM_CHUNK];
        }
        i += 1;
    }
    // 第二遍只把非零扇区追加到数据文件位图之后。
    i = 0;
    while i < count {
        let lba = start_lba.checked_add(i).ok_or(rt::RTError::INVALID.0)?;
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
        }
        i += 1;
    }
    let mut h = [0u8; 512];
    h[0..8].copy_from_slice(BAK3_MAGIC);
    h[8..16].copy_from_slice(&start_lba.to_le_bytes());
    h[16..24].copy_from_slice(&count.to_le_bytes());
    put_u32(&mut h, 24, bm_stored as u32);
    put_u32(&mut h, 28, nonzero as u32);
    h[32..40].copy_from_slice(&checksum.to_le_bytes());
    put_u64(&mut h, 40, bm_stored + nonzero * 512);
    backup_append_exact(header_path, &h)
}

/// 整盘备份（ADR-898）：目标盘所有扇区按 v3 稀疏格式写入 `/w/FULLBAK.DAT`。
pub fn backup_full_disk(port: u8, disk_sectors: u64) -> Result<(), i64> {
    if disk_sectors == 0 {
        return Err(rt::RTError::INVALID.0);
    }
    backup_full_range(port, 0, disk_sectors, PATH_FULLBAK, PATH_FULLBAK_DAT)
}

fn read_exact_file(h: rt::Handle, buf: &mut [u8]) -> Result<(), i64> {
    let mut got = 0usize;
    while got < buf.len() {
        let dst = buf.get_mut(got..).ok_or(rt::RTError::IO.0)?;
        match rt::file_read(h, dst) {
            Ok(0) => return Err(rt::RTError::IO.0),
            Ok(n) => got += n,
            Err(e) => return Err(e.0),
        }
    }
    Ok(())
}

fn write_sector_checked(port: u8, lba: u64, sector: &[u8; 512]) -> Result<(), i64> {
    match rt::blk_write(port, lba, sector) {
        Ok(512) => Ok(()),
        Ok(_) => Err(rt::RTError::IO.0),
        Err(e) => Err(e.0),
    }
}

/// 从一对 v1/v2 备份文件恢复盘面。自动识别头魔数：
/// - `AURBAK01`：位图稀疏恢复（segments 1..=2，每段最多 512 扇区总和）；
/// - `AURBAK02`：连续全量恢复（先做长度与 FNV-1a 预检，再逐扇区写回并 flush）。
/// 返回恢复的扇区总数。
#[inline(never)]
pub fn restore_pair(port: u8, header_path: &[u8], data_path: &[u8]) -> Result<u64, i64> {
    let mut header = [0u8; 512];
    match rt::read_file_into(header_path, &mut header) {
        Ok(512) => {}
        _ => return Err(rt::RTError::INVALID.0),
    }
    if &header[0..8] == BAK3_MAGIC {
        let mut s8 = [0u8; 8];
        s8.copy_from_slice(&header[8..16]);
        let start = u64::from_le_bytes(s8);
        s8.copy_from_slice(&header[16..24]);
        let count = u64::from_le_bytes(s8);
        let bm_stored = u64::from(u32::from_le_bytes([
            header[24], header[25], header[26], header[27],
        ]));
        let nonzero = u64::from(u32::from_le_bytes([
            header[28], header[29], header[30], header[31],
        ]));
        s8.copy_from_slice(&header[32..40]);
        let want_sum = u64::from_le_bytes(s8);
        let want_bm = ((count.checked_add(7).ok_or(rt::RTError::INVALID.0)? / 8) + 63) / 64 * 64;
        if count == 0 || nonzero > count || bm_stored != want_bm {
            return Err(rt::RTError::INVALID.0);
        }
        let want_bytes = bm_stored
            .checked_add(nonzero.checked_mul(512).ok_or(rt::RTError::INVALID.0)?)
            .ok_or(rt::RTError::INVALID.0)?;
        // 第一遍：核对数据文件长度与 FNV-1a（跳过位图，只校验非零扇区流）。
        let h = rt::file_open(data_path, 0).map_err(|e| e.0)?;
        let stat = rt::file_stat(h).map_err(|e| e.0)?;
        if u64::from(stat.size()) != want_bytes {
            let _ = rt::handle_close(h);
            return Err(rt::RTError::INVALID.0);
        }
        if bm_stored > 0 {
            if let Err(e) = rt::file_seek(h, rt::Whence::SET, bm_stored as i64) {
                let _ = rt::handle_close(h);
                return Err(e.0);
            }
        }
        let mut sector = [0u8; 512];
        let mut sum = FNV_OFFSET;
        let mut i = 0u64;
        while i < nonzero {
            if let Err(code) = read_exact_file(h, &mut sector) {
                let _ = rt::handle_close(h);
                return Err(code);
            }
            sum = fnv_update(sum, &sector);
            i += 1;
        }
        let _ = rt::handle_close(h);
        if sum != want_sum {
            return Err(rt::RTError::IO.0);
        }
        // 第二遍：bh 读位图块；dh 定位到非零流逐扇区读。逐块解码 512 位并写回。
        let bh = rt::file_open(data_path, 0).map_err(|e| e.0)?;
        let dh = rt::file_open(data_path, 0).map_err(|e| e.0)?;
        if bm_stored > 0 {
            if let Err(e) = rt::file_seek(dh, rt::Whence::SET, bm_stored as i64) {
                let _ = rt::handle_close(bh);
                let _ = rt::handle_close(dh);
                return Err(e.0);
            }
        }
        let mut bm = [0u8; BAK3_BM_CHUNK];
        let mut idx = 0u64;
        let chunks = bm_stored / BAK3_BM_CHUNK as u64;
        let mut ci = 0u64;
        while ci < chunks {
            if let Err(code) = read_exact_file(bh, &mut bm) {
                let _ = rt::handle_close(bh);
                let _ = rt::handle_close(dh);
                return Err(code);
            }
            let mut bp = 0usize;
            while bp < 512 && idx < count {
                let set = bm[bp / 8] & (1u8 << ((bp % 8) as u8)) != 0;
                if set {
                    if let Err(code) = read_exact_file(dh, &mut sector) {
                        let _ = rt::handle_close(bh);
                        let _ = rt::handle_close(dh);
                        return Err(code);
                    }
                } else {
                    sector = [0u8; 512];
                }
                let lba = start.checked_add(idx).ok_or(rt::RTError::INVALID.0)?;
                if let Err(code) = write_sector_checked(port, lba, &sector) {
                    let _ = rt::handle_close(bh);
                    let _ = rt::handle_close(dh);
                    return Err(code);
                }
                idx += 1;
                bp += 1;
            }
            ci += 1;
        }
        let _ = rt::handle_close(bh);
        let _ = rt::handle_close(dh);
        rt::blk_flush(port).map_err(|e| e.0)?;
        return Ok(count);
    }
    if &header[0..8] == BAK2_MAGIC {
        let mut sb = [0u8; 8];
        sb.copy_from_slice(&header[8..16]);
        let start = u64::from_le_bytes(sb);
        sb.copy_from_slice(&header[16..24]);
        let count = u64::from_le_bytes(sb);
        sb.copy_from_slice(&header[24..32]);
        let want_sum = u64::from_le_bytes(sb);
        if count == 0 {
            return Err(rt::RTError::INVALID.0);
        }
        let want_bytes = count.checked_mul(512).ok_or(rt::RTError::INVALID.0)?;
        // 第一遍：核对数据文件长度与校验和，避免把损坏备份写回盘。
        let h = rt::file_open(data_path, 0).map_err(|e| e.0)?;
        let stat = rt::file_stat(h).map_err(|e| e.0)?;
        if u64::from(stat.size()) != want_bytes {
            let _ = rt::handle_close(h);
            return Err(rt::RTError::INVALID.0);
        }
        let mut sector = [0u8; 512];
        let mut sum = 0xcbf2_9ce4_8422_2325u64;
        let mut i = 0u64;
        while i < count {
            if let Err(code) = read_exact_file(h, &mut sector) {
                let _ = rt::handle_close(h);
                return Err(code);
            }
            sum = fnv_update(sum, &sector);
            i += 1;
        }
        let _ = rt::handle_close(h);
        if sum != want_sum {
            return Err(rt::RTError::IO.0);
        }
        // 第二遍：写回并 flush。
        let h = rt::file_open(data_path, 0).map_err(|e| e.0)?;
        let mut i = 0u64;
        while i < count {
            if let Err(code) = read_exact_file(h, &mut sector) {
                let _ = rt::handle_close(h);
                return Err(code);
            }
            let lba = start.checked_add(i).ok_or(rt::RTError::INVALID.0)?;
            if let Err(code) = write_sector_checked(port, lba, &sector) {
                let _ = rt::handle_close(h);
                return Err(code);
            }
            i += 1;
        }
        let _ = rt::handle_close(h);
        rt::blk_flush(port).map_err(|e| e.0)?;
        return Ok(count);
    }
    if &header[0..8] != BAK_MAGIC {
        return Err(rt::RTError::INVALID.0);
    }
    let mut b4 = [0u8; 4];
    b4.copy_from_slice(&header[8..12]);
    let seg_count = u32::from_le_bytes(b4);
    if seg_count == 0 || seg_count > 2 {
        return Err(rt::RTError::INVALID.0);
    }
    let mut segs = [(0u64, 0u64); 2];
    let mut si = 0usize;
    while si < seg_count as usize {
        let off = 16 + si * 16;
        let mut s8 = [0u8; 8];
        s8.copy_from_slice(&header[off..off + 8]);
        let start = u64::from_le_bytes(s8);
        b4.copy_from_slice(&header[off + 8..off + 12]);
        let count = u64::from(u32::from_le_bytes(b4));
        if count == 0 || count > BAK_MAX_SECTORS {
            return Err(rt::RTError::INVALID.0);
        }
        segs[si] = (start, count);
        si += 1;
    }
    let mut bits = [0u8; 64];
    bits.copy_from_slice(&header[56..120]);
    let h = rt::file_open(data_path, 0).map_err(|e| e.0)?;
    let mut sector = [0u8; 512];
    let mut idx = 0u64;
    let mut restored = 0u64;
    let mut si = 0usize;
    while si < seg_count as usize {
        let (start, count) = segs[si];
        let mut j = 0u64;
        while j < count {
            let lba = start.checked_add(j).ok_or(rt::RTError::INVALID.0)?;
            let set = bits
                .get((idx / 8) as usize)
                .map_or(false, |b| b & (1u8 << ((idx % 8) as u8)) != 0);
            if set {
                if let Err(code) = read_exact_file(h, &mut sector) {
                    let _ = rt::handle_close(h);
                    return Err(code);
                }
            } else {
                sector = [0u8; 512];
            }
            if let Err(code) = write_sector_checked(port, lba, &sector) {
                let _ = rt::handle_close(h);
                return Err(code);
            }
            idx += 1;
            restored += 1;
            j += 1;
        }
        si += 1;
    }
    let _ = rt::handle_close(h);
    rt::blk_flush(port).map_err(|e| e.0)?;
    Ok(restored)
}

/// 按优先级自动尝试恢复（整盘 → GPT → ESP → 根卷元数据 → mkfs 元数据）。
/// 返回恢复的扇区总数与命中备份类别编号（0=full,1=gpt,2=esp,3=root,4=mkfs）。
pub fn auto_restore(port: u8) -> Result<(u64, u8), i64> {
    let pairs: [(&[u8], &[u8]); 5] = [
        (PATH_FULLBAK, PATH_FULLBAK_DAT),
        (PATH_GPTBAK, PATH_GPTBAK_DAT),
        (PATH_ESPBAK, PATH_ESPBAK_DAT),
        (PATH_ROOTBAK, PATH_ROOTBAK_DAT),
        (PATH_MKFSBAK, PATH_MKFSBAK_DAT),
    ];
    let mut i = 0usize;
    while i < pairs.len() {
        if rt::read_file_into(pairs[i].0, &mut [0u8; 512]).is_ok() {
            let sectors = restore_pair(port, pairs[i].0, pairs[i].1)?;
            return Ok((sectors, i as u8));
        }
        i += 1;
    }
    Err(rt::RTError::NOTFOUND.0)
}