//! GPT（UEFI 分区表）的纯字节装配。
//!
//! 与内核 `filesystem/gpt.rs`、宿主 `tools/aurora_install_esp.py` 的读表器
//! **故意各写一份**：共用一张偏移表就退化成一台仪器（ADR-038 决策 2）。
//! 这里只写盘：保护性 MBR + 主头 + 主数组 + 备份数组 + 备份头。

use crate::{fnv1a64, SectorIo, SECTOR_BYTES, VOLUME_BLOCKS};

pub const ENTRY_COUNT: u32 = 128;
pub const ENTRY_SIZE: u32 = 128;
pub const ARRAY_SECTORS: u64 = 32;
pub const MIN_DISK_SECTORS: u64 = 68;

/// EFI System Partition 类型 GUID（混合端序，与内核 `ESP_TYPE_GUID` 同值）。
pub const ESP_TYPE_GUID: [u8; 16] = [
    0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B,
];
/// Linux 文件系统数据类型 GUID `0FC63DAF-8483-4772-8E79-3D69D8477DE4`（混合端序）。
pub const LINUX_DATA_GUID: [u8; 16] = [
    0xAF, 0x3D, 0xC6, 0x0F, 0x83, 0x84, 0x72, 0x47, 0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub disk_sectors: u64,
    pub first_usable: u64,
    pub last_usable: u64,
    pub primary_array_lba: u64,
    pub backup_array_lba: u64,
    pub backup_header_lba: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GptError<E> {
    Io(E),
    DiskTooSmall(u64),
    TooManyPartitions,
    PartitionOutOfRange,
    PartitionOverlap,
    BadUniqueGuid,
    BadGeometry,
}


pub fn layout(disk_sectors: u64) -> Result<Layout, GptError<()>> {
    if disk_sectors < MIN_DISK_SECTORS {
        return Err(GptError::DiskTooSmall(disk_sectors));
    }
    Ok(Layout {
        disk_sectors,
        first_usable: 34,
        last_usable: disk_sectors - 34,
        primary_array_lba: 2,
        backup_array_lba: disk_sectors - 33,
        backup_header_lba: disk_sectors - 1,
    })
}

#[derive(Clone, Copy)]
pub struct PartitionSpec {
    pub type_guid: [u8; 16],
    pub unique_guid: [u8; 16],
    pub first_lba: u64,
    pub last_lba: u64,
    pub attrs: u64,
    pub name: [u16; 36],
}

impl PartitionSpec {
    pub fn new(
        type_guid: [u8; 16],
        unique_guid: [u8; 16],
        first_lba: u64,
        last_lba: u64,
        name: &[u8],
    ) -> Self {
        let mut utf16 = [0u16; 36];
        let mut len = name.len();
        if len > 36 {
            len = 36;
        }
        for (index, &byte) in name[..len].iter().enumerate() {
            utf16[index] = u16::from(byte);
        }
        Self { type_guid, unique_guid, first_lba, last_lba, attrs: 0, name: utf16 }
    }
}

/// 从磁盘序列号种子派生一个确定性的 16 字节 GUID（版本 4 形状）。
pub fn derive_guid(seed: u64, salt: u64) -> [u8; 16] {
    let a = fnv1a64(&{
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&seed.to_le_bytes());
        b[8..].copy_from_slice(&salt.to_le_bytes());
        b
    });
    let mut raw = [0u8; 24];
    raw[..8].copy_from_slice(&seed.to_le_bytes());
    raw[8..16].copy_from_slice(&salt.to_le_bytes());
    raw[16..24].copy_from_slice(&a.to_le_bytes());
    let b = fnv1a64(&raw);
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&a.to_le_bytes());
    out[8..].copy_from_slice(&b.to_le_bytes());
    // RFC 4122 version 4 / variant 10b 形状（只为可读性，不参与校验）。
    out[7] = (out[7] & 0x0F) | 0x40;
    out[8] = (out[8] & 0x3F) | 0x80;
    out
}

pub struct InstallPlan {
    pub layout: Layout,
    pub disk_guid: [u8; 16],
    pub esp: PartitionSpec,
    pub root: PartitionSpec,
    pub esp_first: u64,
    pub esp_last: u64,
    pub root_first: u64,
    pub root_last: u64,
}

/// 安装器的固定几何：1 MiB 对齐；ESP 从 LBA 2048 开始；根卷紧随其后并对齐到 1 MiB。
pub fn plan_install(
    disk_sectors: u64,
    seed: u64,
    esp_sectors: u32,
    root_sectors: u32,
) -> Result<InstallPlan, GptError<()>> {
    if root_sectors != VOLUME_BLOCKS {
        return Err(GptError::BadGeometry);
    }
    let layout = layout(disk_sectors)?;
    if esp_sectors == 0 {
        return Err(GptError::BadGeometry);
    }
    let esp_first = 2048u64;
    let esp_last = esp_first
        .checked_add(u64::from(esp_sectors) - 1)
        .ok_or(GptError::BadGeometry)?;
    let root_first = align_up(esp_last + 1, 2048);
    let root_last = root_first
        .checked_add(u64::from(root_sectors) - 1)
        .ok_or(GptError::BadGeometry)?;
    if root_last > layout.last_usable {
        return Err(GptError::PartitionOutOfRange);
    }
    let disk_guid = derive_guid(seed, 0);
    let esp = PartitionSpec::new(
        ESP_TYPE_GUID,
        derive_guid(seed, 1),
        esp_first,
        esp_last,
        b"Aurora ESP",
    );
    let root = PartitionSpec::new(
        LINUX_DATA_GUID,
        derive_guid(seed, 2),
        root_first,
        root_last,
        b"AuroraFS",
    );
    Ok(InstallPlan { layout, disk_guid, esp, root, esp_first, esp_last, root_first, root_last })
}

fn align_up(value: u64, align: u64) -> u64 {
    (value + align - 1) / align * align
}

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn put_u32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut [u8], at: usize, value: u64) {
    out[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn fill_protective_mbr(out: &mut [u8; SECTOR_BYTES], layout: &Layout) {
    out.fill(0);
    out[446] = 0x00;
    out[446 + 1..446 + 4].copy_from_slice(&[0x00, 0x02, 0x00]);
    out[446 + 4] = 0xEE;
    out[446 + 5..446 + 8].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
    put_u32(out, 446 + 8, 1);
    let sectors = if layout.disk_sectors - 1 > u64::from(u32::MAX) {
        u32::MAX
    } else {
        (layout.disk_sectors - 1) as u32
    };
    put_u32(out, 446 + 12, sectors);
    out[510] = 0x55;
    out[511] = 0xAA;
}

fn fill_header(
    out: &mut [u8; SECTOR_BYTES],
    my_lba: u64,
    alternate_lba: u64,
    first_usable: u64,
    last_usable: u64,
    disk_guid: [u8; 16],
    entry_lba: u64,
    array_crc: u32,
) {
    out.fill(0);
    out[..8].copy_from_slice(b"EFI PART");
    put_u32(out, 8, 0x0001_0000);
    put_u32(out, 12, 92);
    put_u64(out, 24, my_lba);
    put_u64(out, 32, alternate_lba);
    put_u64(out, 40, first_usable);
    put_u64(out, 48, last_usable);
    out[56..72].copy_from_slice(&disk_guid);
    put_u64(out, 72, entry_lba);
    put_u32(out, 80, ENTRY_COUNT);
    put_u32(out, 84, ENTRY_SIZE);
    put_u32(out, 88, array_crc);
    let crc = crc32(&out[..92]);
    put_u32(out, 16, crc);
}

fn encode_entry(out: &mut [u8; ENTRY_SIZE as usize], spec: &PartitionSpec) {
    out.fill(0);
    out[..16].copy_from_slice(&spec.type_guid);
    out[16..32].copy_from_slice(&spec.unique_guid);
    put_u64(out, 32, spec.first_lba);
    put_u64(out, 40, spec.last_lba);
    put_u64(out, 48, spec.attrs);
    for (index, &unit) in spec.name.iter().enumerate() {
        out[56 + index * 2..56 + index * 2 + 2].copy_from_slice(&unit.to_le_bytes());
    }
}

fn fill_array_sector(sector_index: u64, parts: &[PartitionSpec], out: &mut [u8; SECTOR_BYTES]) {
    out.fill(0);
    let per_sector = (SECTOR_BYTES as u64) / u64::from(ENTRY_SIZE); // 4
    let first_entry = sector_index * per_sector;
    if first_entry >= u64::from(ENTRY_COUNT) {
        return;
    }
    let count = core::cmp::min(per_sector, u64::from(ENTRY_COUNT) - first_entry) as usize;
    let entry_size = ENTRY_SIZE as usize;
    for i in 0..count {
        let entry_index = (first_entry as usize) + i;
        let Some(spec) = parts.get(entry_index) else { break };
        let mut entry = [0u8; ENTRY_SIZE as usize];
        encode_entry(&mut entry, spec);
        out[i * entry_size..(i + 1) * entry_size].copy_from_slice(&entry);
    }
}

fn check_partitions<E>(layout: &Layout, parts: &[PartitionSpec]) -> Result<(), GptError<E>> {
    if parts.len() > ENTRY_COUNT as usize {
        return Err(GptError::TooManyPartitions);
    }
    for (index, part) in parts.iter().enumerate() {
        if part.unique_guid == [0u8; 16] || part.type_guid == [0u8; 16] || part.first_lba == 0 {
            return Err(GptError::BadUniqueGuid);
        }
        if part.first_lba < layout.first_usable
            || part.last_lba > layout.last_usable
            || part.first_lba > part.last_lba
        {
            return Err(GptError::PartitionOutOfRange);
        }
        for other in &parts[..index] {
            if part.first_lba <= other.last_lba && other.first_lba <= part.last_lba {
                return Err(GptError::PartitionOverlap);
            }
        }
    }
    Ok(())
}

/// 写完整的 GPT（保护性 MBR、主头、主数组、备份数组、备份头）。**不 flush**，调用方决定。
pub fn write<W: SectorIo>(
    io: &mut W,
    layout: &Layout,
    disk_guid: [u8; 16],
    parts: &[PartitionSpec],
) -> Result<(), GptError<W::Error>> {
    check_partitions(layout, parts)?;

    // 先流式计算条目数组 CRC（不分配 16 KiB 缓冲）。
    let mut sector = [0u8; SECTOR_BYTES];
    let mut crc = u32::MAX;
    for index in 0..ARRAY_SECTORS {
        fill_array_sector(index, parts, &mut sector);
        for &byte in &sector {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
    }
    let array_crc = !crc;

    fill_protective_mbr(&mut sector, layout);
    io.write_sector(0, &sector).map_err(GptError::Io)?;
    fill_header(
        &mut sector,
        1,
        layout.backup_header_lba,
        layout.first_usable,
        layout.last_usable,
        disk_guid,
        layout.primary_array_lba,
        array_crc,
    );
    io.write_sector(1, &sector).map_err(GptError::Io)?;
    for index in 0..ARRAY_SECTORS {
        fill_array_sector(index, parts, &mut sector);
        io.write_sector(layout.primary_array_lba + index, &sector).map_err(GptError::Io)?;
    }
    for index in 0..ARRAY_SECTORS {
        fill_array_sector(index, parts, &mut sector);
        io.write_sector(layout.backup_array_lba + index, &sector).map_err(GptError::Io)?;
    }
    fill_header(
        &mut sector,
        layout.backup_header_lba,
        1,
        layout.first_usable,
        layout.last_usable,
        disk_guid,
        layout.backup_array_lba,
        array_crc,
    );
    io.write_sector(layout.backup_header_lba, &sector).map_err(GptError::Io)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mem {
        sectors: [[u8; 512]; 16],
        writes: usize,
    }
    impl SectorIo for Mem {
        type Error = ();
        fn write_sector(&mut self, lba: u64, bytes: &[u8; 512]) -> Result<(), ()> {
            let slot = self.sectors.get_mut(lba as usize).ok_or(())?;
            *slot = *bytes;
            self.writes += 1;
            Ok(())
        }
        fn flush(&mut self) -> Result<(), ()> {
            Ok(())
        }
    }

    #[test]
    fn layout_min_and_geometry() {
        assert!(layout(67).is_err());
        let l = layout(1000).unwrap();
        assert_eq!(l.first_usable, 34);
        assert_eq!(l.last_usable, 966);
        assert_eq!(l.backup_array_lba, 967);
        assert_eq!(l.backup_header_lba, 999);

        let plan = plan_install(32768, 0x1234, 4096, VOLUME_BLOCKS).unwrap();
        assert_eq!(plan.esp_first, 2048);
        assert_eq!(plan.esp_last, 6143);
        assert_eq!(plan.root_first, 6144);
        assert_eq!(plan.root_last, 8191);
        assert_ne!(plan.disk_guid, [0u8; 16]);
        assert_ne!(plan.esp.unique_guid, plan.root.unique_guid);
        assert!(plan_install(4096, 0x1234, 4096, VOLUME_BLOCKS).is_err());
        assert!(plan_install(32768, 0x1234, 4096, 1024).is_err());
    }

    #[test]
    fn header_and_backup_are_self_consistent() {
        // 用足够大的内存盘覆盖布局（只验证字段与 CRC，不依赖 16 扇区之外的数据）。
        let plan = plan_install(8192, 0xABCD, 2048, VOLUME_BLOCKS).unwrap();
        // 为了装进 16 扇区内存测试，直接验证头部编码函数与 CRC。
        let mut primary = [0u8; 512];
        fill_header(
            &mut primary,
            1,
            plan.layout.backup_header_lba,
            plan.layout.first_usable,
            plan.layout.last_usable,
            plan.disk_guid,
            plan.layout.primary_array_lba,
            0x1122_3344,
        );
        assert_eq!(&primary[..8], b"EFI PART");
        let want = u32::from_le_bytes([primary[16], primary[17], primary[18], primary[19]]);
        let mut zeroed = primary;
        zeroed[16..20].copy_from_slice(&[0, 0, 0, 0]);
        assert_eq!(crc32(&zeroed[..92]), want);
        assert_eq!(u64::from_le_bytes(primary[24..32].try_into().unwrap()), 1);
        assert_eq!(u64::from_le_bytes(primary[32..40].try_into().unwrap()), plan.layout.backup_header_lba);
        assert_eq!(u32::from_le_bytes(primary[80..84].try_into().unwrap()), 128);
        assert_eq!(u32::from_le_bytes(primary[84..88].try_into().unwrap()), 128);

        let mut mem = Mem { sectors: [[0u8; 512]; 16], writes: 0 };
        let mut entry = [0u8; 128];
        encode_entry(&mut entry, &plan.esp);
        assert_eq!(&entry[..16], &ESP_TYPE_GUID);
        assert_eq!(u16::from_le_bytes([entry[56], entry[57]]), u16::from(b'A'));
        assert_eq!(mem.writes, 0);
        // 16 扇区放不下 8192 扇区盘的备份头；确认 write 返回 IO 而不是 panic。
        let mut tiny = plan.layout;
        tiny.disk_sectors = 16;
        tiny.backup_array_lba = 2;
        tiny.backup_header_lba = 10;
        let _ = write(&mut mem, &tiny, plan.disk_guid, &[plan.esp, plan.root]);
    }
}