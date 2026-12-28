//! ADR-111：可写卷的挂载点（默认口 4）。ADR-884：支持 `w=PARTUUID=`/`w=UUID=` 运行期改绑分区/整盘。
//!
//! 单独一个模块而不是塞进 `fs_open`：`fs-open` 那一档带着一整套只读判据（它们要口 5 上的多级卷），
//! 写方向不需要那些，也不该因为"想用一句 mount"就把它们一起编进来。
//! 缺省（未给 `w=`）时目标仍是口 4 整盘，既有测试与 `check-fat32-ports` 行为不变；
//! 给了 `w=` 后，`mount()` 与 `disk()` 统一经 `RwViewDisk` 走同一个 `(w_port(), w_part())` 与 `PartitionView` 边界。

use crate::filesystem::vfs::{AhciDisk, Block, BlockError, DiskKey, PartitionView};
use crate::filesystem::vfs_ro::{ReadOnlyFs, VfsError};

/// 默认口号与 `tools/aurora.py` 的 `FS_RW_PORTS` 各写一份，由 `check-fat32-ports` 对账。
pub const PORT: u8 = 4;

use crate::filesystem::fs_open::{w_part, w_port};

/// 可写卷统一块视图：每次 I/O 按当前 `w_port()`/`w_part()` 在局部构造 `AhciDisk` 或 `PartitionView` 转发。
/// 零字段 unit struct，天然 `&'static` 且 `Sync`，无需 `unsafe` 或新锁；`w_part` 非空时所有 LBA 先过 `PartitionView` 边界闸。
pub struct RwViewDisk;

impl RwViewDisk {
    fn with_view<R>(&self, f: impl FnOnce(&dyn Block) -> Result<R, BlockError>) -> Result<R, BlockError> {
        let disk = AhciDisk { port: w_port() };
        match w_part() {
            None => f(&disk),
            Some(pt) => {
                let pv = PartitionView { inner: &disk, part: pt };
                f(&pv)
            }
        }
    }
}

impl Block for RwViewDisk {
    fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
        self.with_view(|b| b.read_sectors(lba, dst))
    }

    fn write_sectors(&self, lba: u64, src: &[u8]) -> Result<(), BlockError> {
        self.with_view(|b| b.write_sectors(lba, src))
    }

    fn flush(&self) -> Result<(), BlockError> {
        self.with_view(|b| b.flush())
    }

    #[cfg(any(feature = "fs-rw", feature = "fs-ro"))]
    fn read_modify_write(&self, lba: u64, offset: usize, src: &[u8]) -> Result<(), BlockError> {
        self.with_view(|b| b.read_modify_write(lba, offset, src))
    }

    fn ensure_readable(&self) -> Result<(), BlockError> {
        self.with_view(|b| b.ensure_readable())
    }

    fn disk_key(&self) -> DiskKey {
        AhciDisk { port: w_port() }.disk_key()
    }

    fn volume_cache_salt(&self) -> u64 {
        let disk = AhciDisk { port: w_port() };
        match w_part() {
            None => disk.volume_cache_salt(),
            Some(pt) => PartitionView { inner: &disk, part: pt }.volume_cache_salt(),
        }
    }
}

static W_DISK: RwViewDisk = RwViewDisk;

/// 挂载当前可写卷（默认口 4 整盘，或 `w=` 指定的运行期目标）。
pub fn mount() -> Result<ReadOnlyFs<'static>, VfsError> {
    ReadOnlyFs::mount(&W_DISK)
}

/// 持 FSW 锁在当前可写卷根目录把 `name` 覆盖写为 `bytes`（ADR-879 覆盖序列不变，目标改由 `w` 视图决定）。
pub fn write_root_file(name: &[u8], bytes: &[u8]) -> bool {
    if name.is_empty() || bytes.is_empty() {
        return false;
    }
    let Some(_fsw) = crate::filesystem::fsw_lock::lock() else {
        return false;
    };
    let Ok(fs) = mount() else {
        return false;
    };
    let v = fs.bpb();
    let root = v.root_cluster;
    let d = disk();
    match crate::filesystem::vfs_ro::unlink_in_dir(d, &v, root, name) {
        Ok(()) | Err(VfsError::NotFound) => {}
        Err(_) => return false,
    }
    if crate::filesystem::vfs_ro::create_in_dir(d, &v, root, name).is_err() {
        return false;
    }
    matches!(
        crate::filesystem::vfs_ro::append_in_dir(d, &v, root, name, bytes),
        Ok(n) if n == bytes.len()
    )
}

/// 当前可写卷的块视图（所有写与 RMW 均经 `RwViewDisk` 的当前目标与分区边界）。
pub fn disk() -> &'static dyn crate::filesystem::vfs::Block {
    &W_DISK
}
