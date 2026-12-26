//! ADR-811：供设置页与诊断读取的真实文件系统用量（零堆、只读遍历）。
//!
//! 只测算**已挂载的只读卷**（当前为 `live-root.fat` 根卷）：容量来自 BPB，
//! 文件/目录数来自真实目录项遍历，数据字节来自目录项 `size` 求和。遍历受
//! [`DEPTH_LIMIT`] 限制，避免坏卷环形目录把内核栈打穿；超过深度的分支不再
//! 下钻（调用方看到的计数就是可安全枚举到的真实下界）。

use crate::filesystem::vfs::{AhciDisk, Block};
use crate::filesystem::vfs_ro::{Entry, ReadOnlyFs, VfsError};

const DEPTH_LIMIT: u8 = 12;

/// 一个 FAT 卷的真实用量快照。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumeUsage {
    /// BPB 声明的卷总容量（`total_sectors × bytes_per_sector`）。
    pub total_bytes: u64,
    /// 目录项声明的大小之和（不含簇尾浪费与元数据）。
    pub data_bytes: u64,
    /// 普通文件数（不含 `.`/`..` 与卷标项）。
    pub files: u32,
    /// 子目录数（不含根目录本身）。
    pub dirs: u32,
    /// 卷的数据簇数（BPB 几何，供诊断对账）。
    pub clusters: u64,
    /// 每簇字节数。
    pub cluster_bytes: u32,
}

/// 实测一块 FAT 卷的用量。合成卷（`MemDisk`）与真盘走同一函数。
pub fn measure(disk: &dyn Block) -> Result<VolumeUsage, VfsError> {
    let fs = ReadOnlyFs::mount(disk)?;
    let bpb = fs.bpb();
    let total_bytes = bpb
        .total_sectors
        .saturating_mul(u64::from(bpb.bytes_per_sector));
    let mut usage = VolumeUsage {
        total_bytes,
        data_bytes: 0,
        files: 0,
        dirs: 0,
        clusters: bpb.clusters,
        cluster_bytes: bpb.cluster_bytes as u32,
    };
    let root = fs.root();
    walk(&fs, &root, 0, &mut usage)?;
    Ok(usage)
}

fn walk(fs: &ReadOnlyFs<'_>, dir: &Entry, depth: u8, usage: &mut VolumeUsage) -> Result<(), VfsError> {
    if depth >= DEPTH_LIMIT {
        return Ok(());
    }
    let mut cur = fs.dir_cursor(dir)?;
    while let Some(e) = fs.next_entry(&mut cur)? {
        if e.is_volume() {
            continue;
        }
        let name = e.display_name();
        if name == b"." || name == b".." {
            continue;
        }
        if e.is_dir() {
            usage.dirs = usage.dirs.saturating_add(1);
            walk(fs, &e, depth + 1, usage)?;
        } else {
            usage.files = usage.files.saturating_add(1);
            usage.data_bytes = usage.data_bytes.saturating_add(u64::from(e.size));
        }
    }
    Ok(())
}

/// 当前产品根卷（`fs_open::PORT`，`live-iso` 下是内嵌只读 FAT32 根）的用量。
#[cfg(feature = "fs-open")]
pub fn root_usage() -> Result<VolumeUsage, VfsError> {
    let disk = AhciDisk { port: crate::filesystem::fs_open::PORT };
    measure(&disk)
}