//! AuroraFS 与 GPT 的**共享纯格式库**（ADR-895 D7 / ADR-896）。
//!
//! 这里只做确定性的字节装配，不碰磁盘、不依赖内核、不带分配器：
//! - 宿主工具 `host-format` 用 [`SectorIo`] 把计划写进镜像；
//! - Ring3 的 `mkfs.aurora` / `parttool` / `aurora-install` 用同一份计划，
//!   经块设备 syscall 写盘；
//! - Python 第二仪器（`tools/verify_install_tool.py`）独立解析盘面字节，
//!   与 [`FormatPlan`] / [`gpt`] 的字段对账。
//!
//! **为什么单独成一个 crate**：`host-aurorafs` 被内核 no_std 链入，
//! 而安装器的 mkfs 逻辑只在宿主工具与 Ring3 工具里跑（ADR-895 D7
//! 「不在内核 no_std 小堆链入」）。本 crate 零依赖、零 unsafe、零 alloc。

#![no_std]
#![forbid(unsafe_code)]
#![allow(missing_docs)]

#[cfg(test)]
extern crate std;

pub mod fat32;
pub mod gpt;

pub const SECTOR_BYTES: usize = 512;
/// AuroraFS 卷的扇区数：与 `host_aurorafs::alloc::BITMAP_BLOCKS`（2048）同值。
/// 分配器位图只覆盖 2048 块，所以 mkfs 只接受这个容量（参数保留在 CLI 里，
/// 其它值会被点名拒绝——ADR-887 的容量裁决前不静默截断）。
pub const VOLUME_BLOCKS: u32 = 2048;
/// 新卷元数据占用的连续扇区数（LBA 0..=11）。
pub const FORMAT_SECTORS: usize = 12;
pub const OCCUPIED_BLOCKS: u32 = FORMAT_SECTORS as u32;

// 布局（与 ADR-297 的双代回退同形：A=gen1 旧根，B=gen2 新根）：
pub const LBA_SB_A: u64 = 0;
pub const LBA_SB_B: u64 = 1;
pub const LBA_REC_A: u64 = 2;
pub const LBA_REC_B: u64 = 3;
pub const LBA_ROOT_B: u64 = 4;
pub const LBA_ROOT_B_PAYLOAD: u64 = 5;
pub const LBA_ROOT_A: u64 = 6;
pub const LBA_ROOT_A_PAYLOAD: u64 = 7;
pub const LBA_INODE_A: u64 = 8;
pub const LBA_TREE_A: u64 = 9;
pub const LBA_INODE_B: u64 = 10;
pub const LBA_TREE_B: u64 = 11;
pub const ROOT_GEN_A: u64 = 1;
pub const ROOT_GEN_B: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatError {
    /// 容量不是 2048 块（当前位图上限）。
    UnsupportedBlocks(u32),
}

/// `write_format` 的错误：容量不支持或底层扇区写入/flush 失败。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatWriteError<E> {
    UnsupportedBlocks(u32),
    Io(E),
}

/// 扇区写目标。`flush` 必须把设备缓存落盘（mkfs 完成前调用）。
pub trait SectorIo {
    type Error;
    fn write_sector(&mut self, lba: u64, bytes: &[u8; SECTOR_BYTES]) -> Result<(), Self::Error>;
    fn flush(&mut self) -> Result<(), Self::Error>;
}

/// 一次新卷格式化的完整计划：LBA 0..=11 的十二个扇区，逐字节确定。
pub struct FormatPlan {
    blocks: u32,
    sectors: [[u8; SECTOR_BYTES]; FORMAT_SECTORS],
}

impl FormatPlan {
    pub const fn blocks(&self) -> u32 {
        self.blocks
    }

    pub const fn sector_count(&self) -> usize {
        FORMAT_SECTORS
    }

    pub fn sector(&self, index: usize) -> Option<&[u8; SECTOR_BYTES]> {
        self.sectors.get(index)
    }

    /// 把计划写到 `io` 的 LBA 0..=11 并 flush。返回写入扇区数。
    pub fn write_to<W: SectorIo>(&self, io: &mut W) -> Result<usize, W::Error> {
        for (index, sector) in self.sectors.iter().enumerate() {
            io.write_sector(index as u64, sector)?;
        }
        io.flush()?;
        Ok(self.sectors.len())
    }

    /// 计划内容的 FNV-1a 64 摘要（日志/对账用）。
    pub fn digest(&self) -> u64 {
        let mut hash = FNV_OFFSET;
        for sector in &self.sectors {
            hash = fnv1a_update(hash, sector);
        }
        hash
    }
}

/// 构造一个 / 目录为单条目的空 AuroraFS 卷计划。
pub fn format_plan(blocks: u32) -> Result<FormatPlan, FormatError> {
    if blocks != VOLUME_BLOCKS {
        return Err(FormatError::UnsupportedBlocks(blocks));
    }
    let mut sectors = [[0u8; SECTOR_BYTES]; FORMAT_SECTORS];
    for (index, sector) in sectors.iter_mut().enumerate() {
        fill_format_sector(index, sector);
    }
    Ok(FormatPlan { blocks, sectors })
}

/// 流式写出 12 个格式扇区并 flush。**Ring3 单页栈用**：任一时刻只在栈上保留
/// 一个 512 字节扇区（以及 manifest 分支的第二个 512 字节临时），不构造整个
/// 6 KiB 的 `FormatPlan`。字节结果与 [`format_plan`] + [`FormatPlan::write_to`] 逐字节相同。
pub fn write_format<W: SectorIo>(blocks: u32, io: &mut W) -> Result<usize, FormatWriteError<W::Error>> {
    if blocks != VOLUME_BLOCKS {
        return Err(FormatWriteError::UnsupportedBlocks(blocks));
    }
    for index in 0..FORMAT_SECTORS {
        let mut sector = [0u8; SECTOR_BYTES];
        fill_format_sector(index, &mut sector);
        io.write_sector(index as u64, &sector).map_err(FormatWriteError::Io)?;
    }
    io.flush().map_err(FormatWriteError::Io)?;
    Ok(FORMAT_SECTORS)
}

fn fill_format_sector(index: usize, out: &mut [u8; SECTOR_BYTES]) {
    if index == LBA_SB_A as usize {
        encode_superblock(out, 0, ROOT_GEN_A, LBA_ROOT_A, ROOT_GEN_A, 0, 0);
    } else if index == LBA_SB_B as usize {
        encode_superblock(out, 0, ROOT_GEN_B, LBA_ROOT_B, ROOT_GEN_B, 0, 0);
    } else if index == LBA_REC_A as usize || index == LBA_REC_B as usize {
        let mut occupied = [0u64; 4];
        for block in 0..OCCUPIED_BLOCKS {
            occupied[(block / 64) as usize] |= 1u64 << (block % 64);
        }
        let (slot, generation) = if index == LBA_REC_A as usize {
            (0u8, ROOT_GEN_A)
        } else {
            (1u8, ROOT_GEN_B)
        };
        encode_record(out, slot, generation, OCCUPIED_BLOCKS, &occupied);
    } else if index == LBA_ROOT_A as usize || index == LBA_ROOT_B as usize {
        let (generation, tree_lba) = if index == LBA_ROOT_A as usize {
            (ROOT_GEN_A, LBA_TREE_A)
        } else {
            (ROOT_GEN_B, LBA_TREE_B)
        };
        // 就地把同一扇区先装成 manifest 算 CRC，再重写数据头：不占第二个 512 字节栈槽。
        fill_manifest(out, generation, tree_lba, 1);
        let payload_crc = crc32c(out);
        fill_data_header(out, generation, payload_crc);
    } else if index == LBA_ROOT_A_PAYLOAD as usize || index == LBA_ROOT_B_PAYLOAD as usize {
        let (generation, tree_lba) = if index == LBA_ROOT_A_PAYLOAD as usize {
            (ROOT_GEN_A, LBA_TREE_A)
        } else {
            (ROOT_GEN_B, LBA_TREE_B)
        };
        fill_manifest(out, generation, tree_lba, 1);
    } else if index == LBA_INODE_A as usize || index == LBA_INODE_B as usize {
        encode_root_inode(out);
    } else if index == LBA_TREE_A as usize {
        encode_root_tree(out, LBA_INODE_A);
    } else if index == LBA_TREE_B as usize {
        encode_root_tree(out, LBA_INODE_B);
    } else {
        out.fill(0);
    }
}

// ------------------------------------------------------------------ 基础编码

pub fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0x82f6_3b78 } else { crc >> 1 };
        }
    }
    !crc
}

fn put_u16(out: &mut [u8], at: usize, value: u16) {
    out[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut [u8], at: usize, value: u64) {
    out[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn seal(out: &mut [u8; SECTOR_BYTES]) {
    let crc = crc32c(&out[..508]);
    out[508..512].copy_from_slice(&crc.to_le_bytes());
}

fn encode_superblock(
    out: &mut [u8; SECTOR_BYTES],
    _slot: u8,
    generation: u64,
    root_lba: u64,
    root_generation: u64,
    snapshot: u64,
    parent: u64,
) {
    out.fill(0);
    out[..8].copy_from_slice(b"AURORAFS");
    put_u16(out, 8, 1);
    put_u16(out, 10, SECTOR_BYTES as u16);
    put_u32(out, 12, 0);
    put_u64(out, 16, generation);
    put_u64(out, 24, root_lba);
    put_u64(out, 32, root_generation);
    put_u64(out, 40, snapshot);
    put_u64(out, 48, parent);
    seal(out);
}

fn encode_record(
    out: &mut [u8; SECTOR_BYTES],
    slot: u8,
    generation: u64,
    used: u32,
    bitmap_low: &[u64; 4],
) {
    out.fill(0);
    out[..8].copy_from_slice(b"AURORAAL");
    put_u16(out, 8, 2);
    put_u16(out, 10, SECTOR_BYTES as u16);
    out[12] = slot;
    put_u64(out, 16, generation);
    put_u32(out, 24, used);
    for (index, word) in bitmap_low.iter().enumerate() {
        put_u64(out, 32 + index * 8, *word);
    }
    seal(out);
}

fn fill_manifest(out: &mut [u8; SECTOR_BYTES], generation: u64, tree_lba: u64, entry_count: u64) {
    let _ = generation;
    out.fill(0);
    out[..8].copy_from_slice(b"AURORAN\0");
    put_u16(out, 8, 1);
    put_u16(out, 10, SECTOR_BYTES as u16);
    put_u64(out, 16, tree_lba);
    put_u64(out, 24, entry_count);
    seal(out);
}

fn fill_data_header(out: &mut [u8; SECTOR_BYTES], generation: u64, payload_crc: u32) {
    out.fill(0);
    out[..8].copy_from_slice(b"AURORAD\0");
    put_u16(out, 8, 1);
    put_u16(out, 10, SECTOR_BYTES as u16);
    put_u64(out, 16, generation);
    put_u32(out, 24, SECTOR_BYTES as u32);
    put_u32(out, 28, 1);
    put_u32(out, 32, payload_crc);
    seal(out);
}

fn encode_root_inode(out: &mut [u8; SECTOR_BYTES]) {
    out.fill(0);
    out[..8].copy_from_slice(b"AURORAI\0");
    put_u16(out, 8, 1);
    out[10] = 1; // Dir
    put_u16(out, 12, 1); // path_len
    put_u64(out, 16, 0);
    put_u64(out, 24, 0);
    out[32] = b'/';
    seal(out);
}

pub fn path_hash(path: &[u8]) -> u64 {
    fnv1a_update(FNV_OFFSET, path)
}

fn encode_root_tree(out: &mut [u8; SECTOR_BYTES], inode_lba: u64) {
    out.fill(0);
    out[..8].copy_from_slice(b"AURORAB\0");
    put_u16(out, 8, 1);
    out[10] = 0; // Leaf
    out[11] = 0; // height
    put_u16(out, 12, 1); // count
    put_u64(out, 16, path_hash(b"/"));
    put_u64(out, 136, inode_lba);
    seal(out);
}

// ------------------------------------------------------------------ 确认摘要

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a_update(mut hash: u64, bytes: &[u8]) -> u64 {
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    fnv1a_update(FNV_OFFSET, bytes)
}

fn token_mix(tag: &[u8], serial: &[u8], a: u32, b: u32) -> u64 {
    let mut hash = fnv1a_update(FNV_OFFSET, tag);
    hash = fnv1a_update(hash, b":");
    hash = fnv1a_update(hash, serial);
    hash = fnv1a_update(hash, b":");
    hash = fnv1a_update(hash, &a.to_le_bytes());
    hash = fnv1a_update(hash, &b.to_le_bytes());
    hash
}

/// mkfs 的确认摘要：`FNV1a("mkfs:" + serial + ":" + blocks_le32 + blocks_le32)`。
pub fn mkfs_token(serial: &[u8], blocks: u32) -> u64 {
    token_mix(b"mkfs", serial, blocks, blocks)
}

/// parttool 的确认摘要：
/// `FNV1a("part:" + serial + ":" + esp_sectors_le32 + root_sectors_le32)`。
pub fn part_token(serial: &[u8], esp_sectors: u32, root_sectors: u32) -> u64 {
    token_mix(b"part", serial, esp_sectors, root_sectors)
}

/// aurora-install 的确认摘要：
/// `FNV1a("install:" + serial + ":" + esp_sectors_le32 + root_sectors_le32)`。
pub fn install_token(serial: &[u8], esp_sectors: u32, root_sectors: u32) -> u64 {
    token_mix(b"install", serial, esp_sectors, root_sectors)
}

/// 把 64 位摘要写成 16 位小写十六进制 ASCII。
pub fn format_token(token: u64, out: &mut [u8; 16]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for index in 0..16 {
        let nibble = ((token >> (60 - index * 4)) & 0xF) as usize;
        out[index] = HEX[nibble];
    }
}

/// 解析 16 位十六进制 ASCII。大小写都接受；长度不对返回 None。
pub fn parse_token(bytes: &[u8]) -> Option<u64> {
    if bytes.len() != 16 {
        return None;
    }
    let mut value = 0u64;
    for &byte in bytes {
        let digit = match byte {
            b'0'..=b'9' => u64::from(byte - b'0'),
            b'a'..=b'f' => u64::from(byte - b'a') + 10,
            b'A'..=b'F' => u64::from(byte - b'A') + 10,
            _ => return None,
        };
        value = (value << 4) | digit;
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_aurorafs::{alloc, data, namespace, select_latest, Slot};

    struct MemStore([[u8; 512]; FORMAT_SECTORS]);
    struct MemIo {
        sectors: [[u8; 512]; FORMAT_SECTORS],
        flushes: usize,
    }
    impl SectorIo for MemIo {
        type Error = ();
        fn write_sector(&mut self, lba: u64, bytes: &[u8; 512]) -> Result<(), ()> {
            let slot = self.sectors.get_mut(lba as usize).ok_or(())?;
            *slot = *bytes;
            Ok(())
        }
        fn flush(&mut self) -> Result<(), ()> {
            self.flushes += 1;
            Ok(())
        }
    }
    fn imap() -> MemIo {
        MemIo { sectors: [[0u8; 512]; FORMAT_SECTORS], flushes: 0 }
    }

    #[test]
    fn format_plan_is_deterministic_and_self_consistent() {
        let plan = format_plan(VOLUME_BLOCKS).expect("plan");
        assert_eq!(plan.sector_count(), FORMAT_SECTORS);
        let a = plan.digest();
        let b = format_plan(VOLUME_BLOCKS).expect("plan").digest();
        assert_eq!(a, b);
        assert!(matches!(format_plan(1024), Err(FormatError::UnsupportedBlocks(1024))));
    }

    #[test]
    fn crc32c_known_vector() {
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
    }

    #[test]
    fn plan_decodes_with_host_aurorafs() {
        let plan = format_plan(VOLUME_BLOCKS).expect("plan");
        let mut io = imap();
        assert_eq!(plan.write_to(&mut io), Ok(FORMAT_SECTORS));
        assert_eq!(io.flushes, 1);
        let store = MemStore(io.sectors);

        // 超级块 A/B 各自可解；B 更新。
        let sel = select_latest(&store.0[0], &store.0[1]).expect("select");
        assert_eq!(sel.slot, Slot::B);
        assert_eq!(sel.superblock.generation, ROOT_GEN_B);
        assert_eq!(sel.superblock.root_lba, LBA_ROOT_B);
        assert_eq!(sel.superblock.root_generation, ROOT_GEN_B);

        // 分配器记录两槽都可解且位图一致。
        for (index, slot, generation) in [(2, Slot::A, ROOT_GEN_A), (3, Slot::B, ROOT_GEN_B)] {
            let rec = alloc::decode_record_sector(&store.0[index]).expect("record");
            assert_eq!(rec.slot, slot);
            assert_eq!(rec.generation, generation);
            assert_eq!(rec.used, OCCUPIED_BLOCKS);
            let bits: u32 = rec.bitmap.iter().map(|w| w.count_ones()).sum();
            assert_eq!(bits, OCCUPIED_BLOCKS);
            assert_eq!(rec.bitmap[0], (1u64 << OCCUPIED_BLOCKS) - 1);
            for block in OCCUPIED_BLOCKS..2048 {
                let word = (block / 64) as usize;
                let bit = block % 64;
                assert_eq!(rec.bitmap[word] & (1u64 << bit), 0);
            }
        }

        // 根数据头 + 载荷 CRC + manifest。
        let header = data::decode_header(&store.0[LBA_ROOT_B as usize]).expect("header");
        assert_eq!(header.generation, ROOT_GEN_B);
        assert_eq!(header.payload_bytes, 512);
        assert_eq!(header.payload_sectors, 1);
        data::verify_payload(header, &store.0[LBA_ROOT_B_PAYLOAD as usize]).expect("payload");
        let manifest = namespace::decode_manifest(&store.0[LBA_ROOT_B_PAYLOAD as usize]).expect("manifest");
        assert_eq!(manifest.btree_root_lba, LBA_TREE_B);
        assert_eq!(manifest.entry_count, 1);

        // 旧根也能解（双代回退）。
        let old_header = data::decode_header(&store.0[LBA_ROOT_A as usize]).expect("old header");
        data::verify_payload(old_header, &store.0[LBA_ROOT_A_PAYLOAD as usize]).expect("old payload");

        // inode 与 B+ 树根可解，键就是 "/"。
        let inode_bytes = &store.0[LBA_INODE_B as usize];
        let inode = namespace::decode_inode(inode_bytes).expect("inode");
        assert_eq!(inode.path().expect("path"), "/");
        let node = host_aurorafs::btree::BTreeNode::decode(&store.0[LBA_TREE_B as usize]).expect("node");
        assert_eq!(node.count, 1);
        assert_eq!(node.keys[0], path_hash(b"/"));
        assert_eq!(node.slots[0], LBA_INODE_B);
    }

    #[test]
    fn token_roundtrip_and_domains_differ() {
        let mut hex = [0u8; 16];
        let mk = mkfs_token(b"SER123", VOLUME_BLOCKS);
        format_token(mk, &mut hex);
        assert_eq!(parse_token(&hex), Some(mk));
        assert_ne!(mk, part_token(b"SER123", VOLUME_BLOCKS, VOLUME_BLOCKS));
        assert_ne!(
            part_token(b"SER123", 4096, 2048),
            install_token(b"SER123", 4096, 2048)
        );
        assert_eq!(parse_token(b"zzzzzzzzzzzzzzzz"), None);
        assert_eq!(parse_token(b"123"), None);
    }
}