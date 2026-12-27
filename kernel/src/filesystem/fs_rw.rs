//! ADR-111：可写卷的挂载点（口 4）。
//!
//! 单独一个模块而不是塞进 `fs_open`：`fs-open` 那一档带着一整套只读判据（它们要口 5 上的多级卷），
//! 写方向不需要那些，也不该因为"想用一句 mount"就把它们一起编进来。
//! 这里只做一件事：把口 4 那块**每次现算、跑完即丢**的卷挂成单根。

use crate::filesystem::vfs::AhciDisk;
use crate::filesystem::vfs_ro::{ReadOnlyFs, VfsError};

/// 口号与 `tools/aurora.py` 的 `FS_RW_PORTS` 各写一份，由 `check-fat32-ports` 对账。
/// 为什么不是 6：q35 的 ich9-ahci 只把 ide 口 0..5 映射出来，`index=6` 直接"不支持";
/// 这一档不编 FAT 探针，口 4 空着，就用它——不新造一条没量过的挂线方式。
pub const PORT: u8 = 4;

static DISK: AhciDisk = AhciDisk { port: PORT };

/// 挂载可写卷。今天没有"挂载选项"这一层：能不能写由 `Block::write_sectors` 与卷共同决定，
/// 这块卷走的是 `AhciDisk`（真控制器），所以写是真的落盘。
pub fn mount() -> Result<ReadOnlyFs<'static>, VfsError> {
    ReadOnlyFs::mount(&DISK)
}

/// ADR-879：持 FSW 锁在口 4 读写卷根目录把 `name` 覆盖写为 `bytes`。
/// 调用方不得持有 VMM / RUNQ / 信号表锁。FSW 锁有 `MAX_YIELDS` 上界，拿不到立即失败。
/// 覆盖序列：unlink（NotFound 允许）→ create → append（必须写满 `bytes.len()` 字节）。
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

/// 口 4 那块盘本身（写方向要拿它当 `&dyn Block`：`create`/`unlink` 直接改扇区，
/// 不走 `ReadOnlyFs` 的只读视图）。
///
/// 返回 `&'static` 是因为 `DISK` 是 static 且 `AhciDisk` 无状态（只有一个口号）。
pub fn disk() -> &'static dyn crate::filesystem::vfs::Block {
    &DISK
}
