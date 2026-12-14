//! ADR-260：cpio newc initramfs 只读挂载对象。

pub type Initramfs<'a> = host_initramfs::Initramfs<'a>;
pub type File<'a> = host_initramfs::File<'a>;
pub type Entry = host_initramfs::Entry;
pub type EntryKind = host_initramfs::EntryKind;
pub type InitramfsError = host_initramfs::InitramfsError;

use crate::once::Once;

/// ADR-760 第二十三片：原来是 `static mut ROOT: Option<Initramfs<'static>>`，
/// 写一次要一个 `unsafe`、读一次又一个。换成 `Once` 之后"写一次"由 CAS 保证、
/// "之后只读"由 Release/Acquire 保证，两处都不再需要 `unsafe`。
///
/// **重复挂载保留第一次**（`Once::init` 的唯一写者语义）：与 `apic` 的
/// `STATE_COPY` 同一条。本函数在启动阶段只被 `stage_initrd` 调一次，所以
/// 这条语义变化在实际路径上不可观测——但它写在这里，而不是留给下一个人猜。
static ROOT: Once<Initramfs<'static>> = Once::new();

/// 启动期单写者挂载；此后只读。
///
/// **没有 `active` 标志**：只读根一旦挂上就在整个启动生命周期内有效，而唯一的写者
/// （`stage_initrd`）跑在任何产品/ktest 读取之前。一个"是否激活"的布尔既不改变
/// 任何判定，又会给读者一个可以静默返回 `None` 的分支 —— 静默回退是这个仓库反复
/// 记过的坑，不在这里再开一个。
pub fn mount_module(image: &'static [u8]) -> Result<(), InitramfsError> {
    let fs = Initramfs::mount(image)?;
    // 只在 after_switch 的启动阶段调用一次，先于任何用户/ktest 读取。
    let _ = ROOT.init(fs);
    Ok(())
}

/// 已挂载的只读根。`None` = 还没挂（`s2-initrd` 档里那是 BOOT-INVALID 的前兆）。
pub fn root() -> Option<&'static Initramfs<'static>> {
    ROOT.get()
}
