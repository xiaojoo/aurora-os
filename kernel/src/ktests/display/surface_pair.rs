//! P2：两个客户各自可写一张或两张表面，服务在另一个地址空间只读。
//! 直接查页表与分段表，不通过虚拟地址解引用用户页。

use crate::capability::handle;
use crate::display::surface;
use crate::memory::mm;
use crate::sched::{self, user::surface_map_blocks_pub};
use alloc::vec::Vec;

mod capacity;
mod clients;
#[cfg(feature = "aui-pair-input")]
pub(crate) use clients::interactive;

const PAGES: usize = 75; // 240 × 320 × 4 / 4096
const BLOCKS: usize = 5; // 16 + 16 + 16 + 16 + 11
const PAGE: u64 = mm::PAGE as u64;
// 三张新建的空地址空间使用用户窗口末端，避开镜像和动态区起点的保留。
const BASE: u64 = mm::USER_VA_TOP - 0x20_0000;
const LEFT: u64 = BASE + 64 * PAGE;
const RIGHT: u64 = LEFT + PAGES as u64 * PAGE;
type Blocks = Vec<mm::AspaceMapping>;
type Check = Result<(), &'static str>;

struct Image(u16, u32);

impl Drop for Image {
    fn drop(&mut self) {
        // 外层还会独立核对表面数和空闲物理页数。
        let _ = surface::destroy(self.0, self.1);
    }
}

impl Image {
    fn new() -> Result<Self, &'static str> {
        let (slot, gen) = surface::create(240, 320, 0x01).map_err(|_| "创建表面")?;
        let image = Self(slot, gen);
        let info = surface::info(slot, gen).ok_or("表面信息")?;
        if info.stride != 960 || info.pages != PAGES as u32 || info.segs_len != 2 {
            return Err("表面几何");
        }
        Ok(image)
    }

    fn map(&self, space: &mm::AspaceHandle, base: u64, writable: bool, out: &mut Blocks) -> Check {
        let flags = if writable { mm::PageFlags::USER_RW } else { mm::PageFlags::USER_R };
        surface_map_blocks_pub(self.0, self.1, Some(space.slot()), mm::VirtAddr(base), flags, out)
            .map_err(|_| "多段映射")?;
        if out.len() != BLOCKS || out.iter().enumerate().any(|(i, b)| {
            b.as_slot() != Some(space.slot()) || b.virt().0 != base + i as u64 * 16 * PAGE
                || b.pages() != if i == 4 { 11 } else { 16 }
        }) {
            return Err("分块边界");
        }
        self.verify_view(space.slot(), base, writable)
    }

    fn verify_view(&self, slot: u16, base: u64, writable: bool) -> Check {
        let root = mm::aspace_pml4_of(slot).ok_or("页表根")?;
        for (i, n) in [64u16, 11].into_iter().enumerate() {
            let seg = surface::seg_at(self.0, self.1, i).ok_or("表面分段")?;
            if seg.n != n {
                return Err("分段页数");
            }
            for page in 0..u64::from(n) {
                let va = base + (i as u64 * 64 + page) * PAGE;
                let f = mm::aspace_effective_flags(slot, va).ok_or("缺失页权限")?;
                if !f.user || f.executable || f.writable != writable || f.levels != 4 {
                    return Err("读写权限");
                }
                // 表由当前用例独占。phys_of_in 只读，不会修补上级表项的 U/S 位。
                if mm::phys_of_in(root, va) != Some((seg.base_page + page) * PAGE) {
                    return Err("共享页帧");
                }
            }
        }
        Ok(())
    }
}

fn unmapped(space: &mm::AspaceHandle, base: u64, pages: usize) -> bool {
    (0..pages).all(|i| mm::aspace_leaf(space, mm::VirtAddr(base + i as u64 * PAGE)).is_none())
}

fn exercise(maps: [Blocks; 4]) -> Check {
    // AspaceMapping::drop 会按任一块的地址查全局保留表。仅使用未登记的
    // 固定测试窗口，不能在清理这三张私有页表时误还其他用例的保留。
    if (BASE..LEFT + 4 * PAGES as u64 * PAGE).step_by(mm::PAGE).any(|va| mm::reserved_span(va).is_some()) {
        return Err("固定测试窗口已被保留");
    }
    let a = Image::new()?;
    let b = Image::new()?;
    let client_a = mm::aspace_new().ok_or("客户 A 地址空间")?;
    let client_b = mm::aspace_new().ok_or("客户 B 地址空间")?;
    let service = mm::aspace_new().ok_or("服务地址空间")?;
    // 映射柄后声明，保证出错返回时也先撤映射，再释放地址空间和表面。
    let [mut ca, mut cb, mut sa, mut sb] = maps;
    let counts = |x, y, z| {
        mm::aspace_mapped_pages(client_a.slot()) == Some(x)
            && mm::aspace_mapped_pages(client_b.slot()) == Some(y)
            && mm::aspace_mapped_pages(service.slot()) == Some(z)
    };
    a.map(&client_a, BASE, true, &mut ca)?;
    b.map(&client_b, BASE, true, &mut cb)?;
    a.map(&service, LEFT, false, &mut sa)?;

    // B 的第 65 页与服务已映射的 A 首页冲突。ADR-359 由调用方撤回前四块。
    let partial = surface_map_blocks_pub(
        b.0, b.1, Some(service.slot()), mm::VirtAddr(BASE), mm::PageFlags::USER_R, &mut sb,
    );
    if partial != Err(crate::vmo::VmoError::Mm(mm::MmError::AlreadyMapped))
        || sb.len() != 4 || !counts(75, 75, 139) {
        return Err("第五块冲突");
    }
    sb.clear();
    if !counts(75, 75, 75) || !unmapped(&service, BASE, 64) {
        return Err("部分失败回滚");
    }
    a.verify_view(service.slot(), LEFT, false)?;
    b.map(&service, RIGHT, false, &mut sb)?;
    if !counts(75, 75, 150) {
        return Err("双客户页账");
    }
    ca.clear();
    if !counts(0, 75, 150) || !unmapped(&client_a, BASE, PAGES) {
        return Err("客户 A 释放");
    }
    a.verify_view(service.slot(), LEFT, false)?;
    b.verify_view(client_b.slot(), BASE, true)?;
    cb.clear();
    if !counts(0, 0, 150) || !unmapped(&client_b, BASE, PAGES) {
        return Err("客户 B 释放");
    }
    clients::exercise(&a, &b, &service)?;
    sa.clear();
    sb.clear();
    if !counts(0, 0, 0) || !unmapped(&client_b, BASE, PAGES) || !unmapped(&service, LEFT, 2 * PAGES) {
        return Err("撤映射");
    }
    capacity::verify(&a, &client_a, &client_b)?;
    drop((a, b, client_a, client_b));
    #[cfg(feature = "aui-pair")]
    clients::restart_service()?;
    #[cfg(feature = "aui-pair")]
    clients::restart_duo()?;
    // 复用计量前已留好的四份暂存空间，双缓冲按连接重新创建表面。
    clients::reconnect(&service, [ca, cb, sa, sb])
}

pub(super) fn verify() -> bool {
    if sched::current_identity().is_none() {
        sched::init_boot_task();
    }
    // 跳板必须在创建私有页表之前就绪，不能把一次性初始化算成用例泄漏。
    if sched::user::ensure_trampoline().is_none() {
        return false;
    }
    sched::start_workers();
    if crate::clock::current().is_none() {
        crate::calibrate_clock_once();
    }
    sched::reap(crate::arch::x86_64::cpu::self_slot());
    // 堆首次扩展可能占用物理页，先预留四份独立的小缓冲再计量。
    const _: () = assert!(BLOCKS * core::mem::size_of::<mm::AspaceMapping>() <= 2048);
    let mut maps: [Blocks; 4] = core::array::from_fn(|_| Vec::new());
    for v in &mut maps {
        if v.try_reserve_exact(BLOCKS).is_err() {
            crate::log_fatal!("surface-map: 判据不成立 双客户暂存空间不足");
            return false;
        }
    }
    let baseline = || (
        surface::surface_count(),
        mm::aspace_count(),
        mm::counters().as_pt_live,
        mm::reservation_count(),
        mm::free_frames(),
        handle::live(),
        sched::owned_of(sched::current_id()),
        crate::proc::proc_residual().0,
        crate::proc::job_residual().0,
        crate::vmo::vmo_count(),
    );
    let before = baseline();
    let result = exercise(maps);
    let after = baseline();
    if result.is_err() || before != after {
        crate::log_fatal!("surface-map: 判据不成立 双客户 {:?} 资源 {:?}→{:?}", result, before, after);
        return false;
    }
    true
}
