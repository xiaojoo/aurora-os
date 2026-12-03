//! ADR-260：cpio newc initramfs 只读挂载对象。

pub type Initramfs<'a> = host_initramfs::Initramfs<'a>;
pub type File<'a> = host_initramfs::File<'a>;
pub type Entry = host_initramfs::Entry;
pub type EntryKind = host_initramfs::EntryKind;
pub type InitramfsError = host_initramfs::InitramfsError;

static mut ROOT: Option<Initramfs<'static>> = None;

/// 启动期单写者挂载；此后只读。
///
/// **没有 `active` 标志**：只读根一旦挂上就在整个启动生命周期内有效，而唯一的写者
/// （`stage_initrd`）跑在任何产品/ktest 读取之前。一个"是否激活"的布尔既不改变
/// 任何判定，又会给读者一个可以静默返回 `None` 的分支 —— 静默回退是这个仓库反复
/// 记过的坑，不在这里再开一个。
pub fn mount_module(image: &'static [u8]) -> Result<(), InitramfsError> {
    let fs = Initramfs::mount(image)?;
    // SAFETY: 只在 after_switch 的启动阶段调用一次，先于任何用户/ktest 读取；
    // 之后整个内核生命周期内只读。
    unsafe { ROOT = Some(fs) };
    Ok(())
}

/// 已挂载的只读根。`None` = 还没挂（`s2-initrd` 档里那是 BOOT-INVALID 的前兆）。
pub fn root() -> Option<&'static Initramfs<'static>> {
    // SAFETY: 挂载完成后只读；写者只有 `mount_module`，且先于所有并发读者。
    unsafe { ROOT.as_ref() }
}
