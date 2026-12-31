//! 最小 FAT32 ESP 镜像装配（ADR-898 S3.2 补全）。
//!
//! 只支持安装器固定需要的四个文件（8.3 短名，无 LFN）：
//! - `EFI/BOOT/BOOTX64.EFI`
//! - `limine.conf`
//! - `limine/limine.sys`
//! - `kernel.elf`
//!
//! 布局固定：32 个保留扇区、2 份 FAT、每簇 1 扇区；目录簇 2..=5 各占一簇，
//! 文件按顺序连续分配。元数据与数据由调用方经同一个 [`SectorIo`] 写入，
//! 这里不分配内存、不读文件字节，只给出确定性计划。

use crate::{SectorIo, SECTOR_BYTES};

pub const RESERVED_SECTORS: u32 = 32;
pub const NUM_FATS: u32 = 2;
pub const SECTORS_PER_CLUSTER: u32 = 1;
pub const DIR_CLUSTERS: u32 = 4;
pub const FILE_COUNT: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fat32Error {
    TooSmall,
    FileEmpty,
    FileTooLarge,
    BadSize,
}

/// 由调用方提供的四个文件长度（按固定 catalog 顺序）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EspSizes {
    pub bootx64: u64,
    pub limine_conf: u64,
    pub limine_sys: u64,
    pub kernel: u64,
}

impl EspSizes {
    pub fn as_array(&self) -> [u64; FILE_COUNT] {
        [self.bootx64, self.limine_conf, self.limine_sys, self.kernel]
    }
}

pub struct Fat32Plan {
    total_sectors: u32,
    fat_sectors: u32,
    data_start: u32,
    sizes: [u64; FILE_COUNT],
    clusters: [u32; FILE_COUNT],
    counts: [u32; FILE_COUNT],
    next_free_cluster: u32,
}

const FILE_PATHS: [&[u8]; FILE_COUNT] = [
    b"EFI/BOOT/BOOTX64.EFI",
    b"limine.conf",
    b"limine/limine.sys",
    b"kernel.elf",
];

impl Fat32Plan {
    /// 计算确定性布局。`total_sectors` 是 ESP 分区扇区数。
    pub fn plan(total_sectors: u32, sizes: EspSizes) -> Result<Self, Fat32Error> {
        if total_sectors < RESERVED_SECTORS + 4 {
            return Err(Fat32Error::TooSmall);
        }
        let mut fat_sectors = 1u32;
        loop {
            let overhead = RESERVED_SECTORS
                .checked_add(
                    fat_sectors
                        .checked_mul(NUM_FATS)
                        .ok_or(Fat32Error::TooSmall)?,
                )
                .ok_or(Fat32Error::TooSmall)?;
            if overhead >= total_sectors {
                return Err(Fat32Error::TooSmall);
            }
            let data_sectors = total_sectors - overhead;
            let data_clusters = data_sectors / SECTORS_PER_CLUSTER;
            let entries = data_clusters + 2;
            let needed = (entries
                .checked_mul(4)
                .ok_or(Fat32Error::TooSmall)?
                + u32::from(SECTOR_BYTES as u16)
                - 1)
                / u32::from(SECTOR_BYTES as u16);
            if needed <= fat_sectors {
                // 再用当前 fat_sectors 复算一次，确保 entries 不超过 FAT 容量。
                let cap_entries = fat_sectors * (SECTOR_BYTES as u32 / 4);
                if entries <= cap_entries {
                    break;
                }
            }
            fat_sectors = needed.max(fat_sectors + 1);
            if fat_sectors > total_sectors {
                return Err(Fat32Error::TooSmall);
            }
        }
        let overhead = RESERVED_SECTORS + fat_sectors * NUM_FATS;
        if overhead >= total_sectors {
            return Err(Fat32Error::TooSmall);
        }
        let data_start = overhead;
        let data_clusters = (total_sectors - data_start) / SECTORS_PER_CLUSTER;
        let arr = sizes.as_array();
        let mut clusters = [0u32; FILE_COUNT];
        let mut counts = [0u32; FILE_COUNT];
        let mut next = 2 + DIR_CLUSTERS;
        for i in 0..FILE_COUNT {
            let len = arr[i];
            if len == 0 {
                return Err(Fat32Error::FileEmpty);
            }
            if len > u64::from(u32::MAX) {
                return Err(Fat32Error::FileTooLarge);
            }
            let sectors = ((len + u64::from(SECTOR_BYTES as u16) - 1)
                / u64::from(SECTOR_BYTES as u16)) as u32;
            if sectors == 0 {
                return Err(Fat32Error::FileEmpty);
            }
            let end = next.checked_add(sectors).ok_or(Fat32Error::TooSmall)?;
            // 簇号 2..(data_clusters+2) 有效。
            if end > data_clusters + 2 {
                return Err(Fat32Error::TooSmall);
            }
            clusters[i] = next;
            counts[i] = sectors;
            next = end;
        }
        Ok(Self {
            total_sectors,
            fat_sectors,
            data_start,
            sizes: arr,
            clusters,
            counts,
            next_free_cluster: next,
        })
    }

    pub fn total_sectors(&self) -> u32 {
        self.total_sectors
    }

    pub fn fat_sectors(&self) -> u32 {
        self.fat_sectors
    }

    pub fn data_start(&self) -> u32 {
        self.data_start
    }

    pub fn file_size(&self, index: usize) -> Option<u64> {
        self.sizes.get(index).copied()
    }

    pub fn file_clusters(&self, index: usize) -> Option<(u32, u32)> {
        if index >= FILE_COUNT {
            return None;
        }
        Some((self.clusters[index], self.counts[index]))
    }

    pub fn file_path(&self, index: usize) -> Option<&'static [u8]> {
        FILE_PATHS.get(index).copied()
    }

    /// 把元数据（引导扇区、FSInfo、双 FAT、四个目录簇）写进 `io`。
    /// 返回写入扇区数；调用方写完文件数据后再 `flush()`。
    pub fn write_metadata<S: SectorIo>(&self, io: &mut S) -> Result<u64, S::Error> {
        let mut sector = [0u8; SECTOR_BYTES];
        self.encode_boot(&mut sector);
        io.write_sector(0, &sector)?;
        self.encode_fsinfo(&mut sector);
        io.write_sector(1, &sector)?;
        self.encode_boot(&mut sector);
        io.write_sector(6, &sector)?;
        self.encode_fsinfo(&mut sector);
        io.write_sector(7, &sector)?;
        let mut written = 4u64;

        // 两份 FAT。
        for copy in 0..NUM_FATS {
            let base = u64::from(RESERVED_SECTORS) + u64::from(copy) * u64::from(self.fat_sectors);
            for s in 0..self.fat_sectors {
                self.encode_fat_sector(s, &mut sector);
                io.write_sector(base + u64::from(s), &sector)?;
                written += 1;
            }
        }

        // 目录簇 2..=5。
        for cluster in 2u32..(2 + DIR_CLUSTERS) {
            self.encode_dir_cluster(cluster, &mut sector);
            io.write_sector(self.cluster_lba(cluster), &sector)?;
            written += 1;
        }
        Ok(written)
    }

    pub fn cluster_lba(&self, cluster: u32) -> u64 {
        u64::from(self.data_start)
            + u64::from(cluster.saturating_sub(2)) * u64::from(SECTORS_PER_CLUSTER)
    }

    /// 文件 `index` 的扇区号相对值（从 0 开始）。
    pub fn file_data_sector(&self, index: usize, sector_index: u32) -> Option<u64> {
        if index >= FILE_COUNT || sector_index >= self.counts[index] {
            return None;
        }
        Some(self.cluster_lba(self.clusters[index]) + u64::from(sector_index))
    }

    pub fn last_cluster(&self, index: usize) -> Option<u32> {
        if index >= FILE_COUNT {
            return None;
        }
        Some(self.clusters[index] + self.counts[index] - 1)
    }

    fn fat_entry(&self, cluster: u32) -> u32 {
        match cluster {
            0 => 0x0FFF_FFF8,
            1 => 0x0FFF_FFFF,
            2..=5 => 0x0FFF_FFFF,
            _ => {
                for i in 0..FILE_COUNT {
                    let start = self.clusters[i];
                    let end = start + self.counts[i];
                    if cluster >= start && cluster < end {
                        return if cluster + 1 == end {
                            0x0FFF_FFFF
                        } else {
                            cluster + 1
                        };
                    }
                }
                0
            }
        }
    }

    fn encode_fat_sector(&self, sector_index: u32, out: &mut [u8; SECTOR_BYTES]) {
        out.fill(0);
        let base = sector_index * (SECTOR_BYTES as u32 / 4);
        for slot in 0..(SECTOR_BYTES as u32 / 4) {
            let cluster = base + slot;
            let entry = if cluster <= self.next_free_cluster {
                self.fat_entry(cluster)
            } else {
                0
            };
            let at = (slot as usize) * 4;
            out[at..at + 4].copy_from_slice(&entry.to_le_bytes());
        }
    }

    fn encode_boot(&self, out: &mut [u8; SECTOR_BYTES]) {
        out.fill(0);
        out[0] = 0xEB;
        out[1] = 0x58;
        out[2] = 0x90;
        out[3..11].copy_from_slice(b"MSWIN4.1");
        out[11..13].copy_from_slice(&(SECTOR_BYTES as u16).to_le_bytes());
        out[13] = SECTORS_PER_CLUSTER as u8;
        out[14..16].copy_from_slice(&(RESERVED_SECTORS as u16).to_le_bytes());
        out[16] = NUM_FATS as u8;
        out[17..19].copy_from_slice(&0u16.to_le_bytes());
        out[19..21].copy_from_slice(&0u16.to_le_bytes());
        out[21] = 0xF8;
        out[22..24].copy_from_slice(&0u16.to_le_bytes());
        out[24..26].copy_from_slice(&63u16.to_le_bytes());
        out[26..28].copy_from_slice(&255u16.to_le_bytes());
        out[28..32].copy_from_slice(&0u32.to_le_bytes());
        out[32..36].copy_from_slice(&self.total_sectors.to_le_bytes());
        out[36..40].copy_from_slice(&self.fat_sectors.to_le_bytes());
        out[40..42].copy_from_slice(&0u16.to_le_bytes());
        out[42..44].copy_from_slice(&0u16.to_le_bytes());
        out[44..48].copy_from_slice(&2u32.to_le_bytes());
        out[48..50].copy_from_slice(&1u16.to_le_bytes());
        out[50..52].copy_from_slice(&6u16.to_le_bytes());
        out[52..64].fill(0);
        out[64] = 0x80;
        out[65] = 0;
        out[66] = 0x29;
        out[67..71].copy_from_slice(&0x4155_524F_u32.to_le_bytes());
        out[71..82].copy_from_slice(b"AURORAESP  ");
        out[82..90].copy_from_slice(b"FAT32   ");
        out[510] = 0x55;
        out[511] = 0xAA;
    }

    fn encode_fsinfo(&self, out: &mut [u8; SECTOR_BYTES]) {
        out.fill(0);
        out[0..4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
        out[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
        let data_clusters = (self.total_sectors - self.data_start) / SECTORS_PER_CLUSTER;
        let free_count = data_clusters.saturating_sub(self.next_free_cluster - 2);
        out[488..492].copy_from_slice(&free_count.to_le_bytes());
        out[492..496].copy_from_slice(&self.next_free_cluster.to_le_bytes());
        out[508..512].copy_from_slice(&0xAA55_0000u32.to_le_bytes());
    }

    fn encode_dir_cluster(&self, cluster: u32, out: &mut [u8; SECTOR_BYTES]) {
        out.fill(0);
        // 8.3 名称在 32 字节目录项里占 11 字节（name[8] + ext[3]）。
        const N_EFI: [u8; 11] = *b"EFI        ";
        const N_BOOT: [u8; 11] = *b"BOOT       ";
        const N_BOOTX64: [u8; 11] = *b"BOOTX64 EFI";
        const N_LIMINE_DIR: [u8; 11] = *b"LIMINE     ";
        const N_LIMINE_CNF: [u8; 11] = *b"LIMINE  CNF";
        const N_LIMINE_SYS: [u8; 11] = *b"LIMINE  SYS";
        const N_KERNEL: [u8; 11] = *b"KERNEL  ELF";
        match cluster {
            2 => {
                put_dentry(out, 0, &N_EFI, 0x10, 3, 0);
                put_lfn_one(out, 1, &N_LIMINE_CNF, b"limine.conf");
                put_dentry(out, 2, &N_LIMINE_CNF, 0x20, self.clusters[1], self.sizes[1] as u32);
                put_dentry(out, 3, &N_LIMINE_DIR, 0x10, 5, 0);
                put_dentry(out, 4, &N_KERNEL, 0x20, self.clusters[3], self.sizes[3] as u32);
            }
            3 => {
                put_dentry(out, 0, &N_BOOT, 0x10, 4, 0);
            }
            4 => {
                put_dentry(out, 0, &N_BOOTX64, 0x20, self.clusters[0], self.sizes[0] as u32);
            }
            5 => {
                put_dentry(out, 0, &N_LIMINE_SYS, 0x20, self.clusters[2], self.sizes[2] as u32);
            }
            _ => {}
        }
    }
}

fn put_dentry(
    out: &mut [u8; SECTOR_BYTES],
    slot: usize,
    name: &[u8; 11],
    attr: u8,
    first: u32,
    size: u32,
) {
    let at = slot * 32;
    if at + 32 > SECTOR_BYTES {
        return;
    }
    out[at..at + 11].copy_from_slice(name);
    out[at + 11] = attr;
    out[at + 12] = 0;
    out[at + 13] = 0;
    out[at + 14..at + 16].copy_from_slice(&0u16.to_le_bytes());
    out[at + 16..at + 18].copy_from_slice(&0u16.to_le_bytes());
    out[at + 18..at + 20].copy_from_slice(&0u16.to_le_bytes());
    out[at + 20..at + 22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
    out[at + 22..at + 24].copy_from_slice(&0u16.to_le_bytes());
    out[at + 24..at + 26].copy_from_slice(&0u16.to_le_bytes());
    out[at + 26..at + 28].copy_from_slice(&(first as u16).to_le_bytes());
    out[at + 28..at + 32].copy_from_slice(&size.to_le_bytes());
}

fn put_lfn_one(out: &mut [u8; SECTOR_BYTES], slot: usize, short: &[u8; 11], name: &[u8]) {
    let at = slot * 32;
    if at + 32 > SECTOR_BYTES {
        return;
    }
    out[at] = 0x41; // 单条 LFN，末条 + 序号 1
    let mut utf = [0u16; 13];
    for (i, &b) in name.iter().enumerate() {
        if i < 13 {
            utf[i] = u16::from(b);
        }
    }
    let mut checksum = 0u8;
    for &b in short {
        checksum = ((checksum & 1) << 7).wrapping_add(checksum >> 1).wrapping_add(b);
    }
    out[at + 11] = 0x0F;
    out[at + 12] = 0;
    out[at + 13] = checksum;
    out[at + 26..at + 28].copy_from_slice(&0u16.to_le_bytes());
    // 13 个 UTF-16 槽位：offset 1..11 (5), 14..26 (6), 28..32 (2)
    for idx in 0..13usize {
        let off = if idx < 5 {
            at + 1 + idx * 2
        } else if idx < 11 {
            at + 14 + (idx - 5) * 2
        } else {
            at + 28 + (idx - 11) * 2
        };
        out[off..off + 2].copy_from_slice(&utf[idx].to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    struct MemIo {
        sectors: Vec<[u8; 512]>,
    }
    impl SectorIo for MemIo {
        type Error = ();
        fn write_sector(&mut self, lba: u64, bytes: &[u8; 512]) -> Result<(), ()> {
            let slot = self.sectors.get_mut(lba as usize).ok_or(())?;
            *slot = *bytes;
            Ok(())
        }
        fn flush(&mut self) -> Result<(), ()> {
            Ok(())
        }
    }

    #[test]
    fn plan_writes_boot_fsinfo_fats_and_dirs() {
        let plan = Fat32Plan::plan(
            4096,
            EspSizes { bootx64: 1024, limine_conf: 100, limine_sys: 513, kernel: 2048 },
        )
        .expect("plan");
        assert!(plan.fat_sectors() >= 32);
        let mut sectors = Vec::new();
        sectors.resize(4096, [0u8; 512]);
        let mut io = MemIo { sectors };
        plan.write_metadata(&mut io).expect("meta");
        assert_eq!(&io.sectors[0][82..90], b"FAT32   ");
        assert_eq!(&io.sectors[0][510..512], &[0x55, 0xAA]);
        assert_eq!(&io.sectors[0][32..36], &4096u32.to_le_bytes());
        assert_eq!(&io.sectors[0][44..48], &2u32.to_le_bytes());
        assert_eq!(&io.sectors[1][0..4], &0x4161_5252u32.to_le_bytes());
        // FAT1 与 FAT2 相同，且前两个媒体保留项与目录 EOC 正确。
        let f1 = u64::from(RESERVED_SECTORS);
        let f2 = f1 + u64::from(plan.fat_sectors());
        assert_eq!(io.sectors[f1 as usize], io.sectors[f2 as usize]);
        let fat0 = u32::from_le_bytes(io.sectors[f1 as usize][0..4].try_into().unwrap());
        assert_eq!(fat0, 0x0FFF_FFF8);
        let dir2 = u32::from_le_bytes(io.sectors[f1 as usize][8..12].try_into().unwrap());
        assert_eq!(dir2, 0x0FFF_FFFF);
        // 根目录第一条 EFI 项，起始簇 3、attr 0x10。
        let root = &io.sectors[plan.cluster_lba(2) as usize];
        assert_eq!(&root[0..11], b"EFI        ");
        assert_eq!(root[11], 0x10);
        let high = u16::from_le_bytes([root[20], root[21]]);
        let low = u16::from_le_bytes([root[26], root[27]]);
        assert_eq!((u32::from(high) << 16) | u32::from(low), 3);
        // BOOTX64.EFI 长 1024 字节，恰占两个扇区。不能越界读到下一个文件。
        let first = plan.file_data_sector(0, 0).unwrap();
        assert!(first + 1 < 4096);
        assert_eq!(plan.file_data_sector(0, 1), Some(first + 1));
        assert_eq!(plan.file_data_sector(0, 2), None);
        assert_eq!(plan.file_data_sector(1, 0), Some(first + 2));
    }

    #[test]
    fn rejects_empty_and_too_large() {
        assert!(matches!(
            Fat32Plan::plan(4096, EspSizes { bootx64: 0, limine_conf: 1, limine_sys: 1, kernel: 1 }),
            Err(Fat32Error::FileEmpty)
        ));
        assert!(matches!(
            Fat32Plan::plan(4096, EspSizes { bootx64: 1, limine_conf: 1, limine_sys: 1, kernel: 4096 * 512 }),
            Err(Fat32Error::TooSmall)
        ));
        assert!(matches!(
            Fat32Plan::plan(32, EspSizes { bootx64: 1, limine_conf: 1, limine_sys: 1, kernel: 1 }),
            Err(Fat32Error::TooSmall)
        ));
    }
}
