//! ADR-260：cpio newc initramfs 只读挂载对象。

pub type Initramfs<'a> = host_initramfs::Initramfs<'a>;
pub type File<'a> = host_initramfs::File<'a>;
pub type Entry = host_initramfs::Entry;
pub type EntryKind = host_initramfs::EntryKind;
pub type InitramfsError = host_initramfs::InitramfsError;

static mut ROOT: Option<Initramfs<'static>> = None;
static mut ACTIVE: bool = false;

/// 产品会话开始前把只读根切到 initrd；ktest 仍走 FAT 根。
pub fn activate() {
    // SAFETY: 启动期单写者，先于所有产品文件系统调用。
    unsafe { ACTIVE = true };
}

pub fn active() -> bool {
    // SAFETY: 启动后只读。
    unsafe { ACTIVE }
}

pub fn open_file(path: &str) -> Option<&'static [u8]> {
    if !active() { return None; }
    root()?.open(path).ok().map(|f| f.as_slice())
}

pub fn dir_offset(path: &str) -> Option<u32> {
    if !active() { return None; }
    root()?.dir_offset_of(path)
}

/// 启动期单写者挂载；此后只读。
pub fn mount_module(image: &'static [u8]) -> Result<(), InitramfsError> {
    let fs = Initramfs::mount(image)?;
    // SAFETY: 只在 after_switch 的启动阶段调用一次，先于任何用户/ktest 读取。
    unsafe { ROOT = Some(fs) };
    Ok(())
}

pub fn root() -> Option<&'static Initramfs<'static>> {
    // SAFETY: 挂载完成后只读，且启动阶段先于所有并发读者。
    unsafe { ROOT.as_ref() }
}
