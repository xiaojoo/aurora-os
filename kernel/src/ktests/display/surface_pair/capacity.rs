//! 从 14 号分派入口验证表面映射的提交边界。仅在读数之后清理夹具。

use super::{BASE, BLOCKS, Check, Image, LEFT, PAGE, PAGES, RIGHT};
use crate::capability::handle::{self, Handle, RIGHT_MAP};
use crate::display::surface;
use crate::ktests::common::{call, frame0};
use crate::memory::mm;
use crate::proc;
use crate::sched::{self, user};

// 仅在 ktest 期间借用空会话，避开 0、1 两个默认会话和通知代理的 3 号。
const SID: u8 = 2;

struct Target {
    owner: (usize, u32),
    job: u16,
    slot: u16,
    handle: Handle,
}

impl Target {
    fn map(&self, image: &Image, base: u64) -> Result<u64, &'static str> {
        let h = handle::grant_surface(self.owner, image.0, image.1, RIGHT_MAP)
            .map_err(|_| "表面句柄")?;
        let mut f = frame0();
        f.r10 = base;
        user::begin_session_load(SID);
        let rc = call(&mut f, user::SYS_ASPACE_MAP, h.0, 0, self.handle.0);
        user::end_session_load();
        handle::close(h, self.owner).map_err(|_| "关闭表面句柄")?;
        Ok(rc)
    }

    fn counts(&self) -> (usize, Option<u32>, Option<u64>, usize) {
        (sched::owned_of(self.owner.0), mm::aspace_mapped_pages(self.slot),
         proc::job_used_pages(self.job), mm::reservation_count())
    }

    fn reject(&self, image: &Image, base: u64, empty: usize, mapped: usize, stage: &'static str) -> Check {
        let before = self.counts();
        let guard = mm::aspace_leaf_slot(self.slot, mm::VirtAddr(LEFT)).ok_or("缺少哨兵页")?;
        if mm::reserved_span(base).is_some() {
            return Err("测试 VA 已占用");
        }
        let releases = mm::va_released();
        let start = mm::counters();
        let rc = self.map(image, base)?;
        let end = mm::counters();
        let added = end.mapped_pages - start.mapped_pages;
        let removed = end.unmapped_pages - start.unmapped_pages;
        let after = self.counts();
        let noted = user::session_va_count(SID);
        let clear = (0..empty).all(|i| {
            mm::aspace_leaf_slot(self.slot, mm::VirtAddr(base + i as u64 * PAGE)).is_none()
        });
        let intact = mm::aspace_leaf_slot(self.slot, mm::VirtAddr(LEFT)) == Some(guard);
        // 必须确实取得并归还一次保留，不能把 VA 预检冲突误报成容量不足。
        let released = mm::reserved_span(base).is_none() && mm::va_released() == releases + 1;
        crate::log_info!(
            "surface-map: {} rc={} (袋,页,额度,保留) {:?}→{:?} 铺/撤={}/{} 会话={} 空={} 哨兵={} 归还={}",
            stage, rc as i64, before, after, added, removed, noted, clear, intact, released
        );
        if rc != user::E_EXHAUSTED || before != after || added != mapped || removed != mapped
            || noted != 0 || !clear || !intact || !released {
            return Err(stage);
        }
        Ok(())
    }
}

// 两张空的客户 AS 仅用于占位，分别摘除，不碰调用者原有的任何资源。
fn fill(slot: u16, frame: u64, n: usize) -> Check {
    for i in 0..n {
        let va = mm::VirtAddr(BASE + (256 + i as u64) * PAGE);
        if mm::reserved_span(va.0).is_some() {
            return Err("占位 VA 冲突");
        }
        let m = mm::aspace_map_slot(slot, &[frame], va, mm::PageFlags::USER_R, crate::vmo::MOD_VMO)
            .map_err(|_| "占位映射")?;
        sched::own_current(sched::OwnedItem::AsMap(m)).map_err(|_| "占位登记")?;
    }
    Ok(())
}

fn exercise(t: &Target, image: &Image, bulk: u16, last: u16) -> Check {
    let frame = surface::seg_at(image.0, image.1, 0).ok_or("哨兵帧")?.base_page;
    let _guard = mm::aspace_map_slot(t.slot, &[frame], mm::VirtAddr(LEFT),
        mm::PageFlags::USER_R, crate::vmo::MOD_VMO).map_err(|_| "哨兵映射")?;
    // 保留非零额度，防止饱和减掩盖多退。冲突发生在第五块的第一页。
    proc::job_charge_pages(t.job, 1).map_err(|_| "哨兵额度")?;
    t.reject(image, BASE, 64, 64, "第五块冲突")?;

    let me = t.owner.0;
    let exact = sched::MAX_OWNED - BLOCKS;
    let n = exact.checked_sub(sched::owned_of(me)).ok_or("原有资源过多")?;
    fill(bulk, frame, n)?;
    fill(last, frame, 1)?;
    if sched::owned_of(me) != exact + 1 {
        return Err("占位数");
    }
    t.reject(image, RIGHT, PAGES, PAGES, "资源袋差一项")?;
    if sched::discard_asmaps(me, last) != 1 || sched::owned_of(me) != exact
        || mm::aspace_mapped_pages(bulk) != Some(n as u32) {
        return Err("释放一个槽");
    }
    // 空出一个槽后，额度差一页也必须失败，随后同址重试恰好装满。
    let extra = (surface::MAX_SURFACE_PAGES - PAGES + 1) as u64;
    proc::job_charge_pages(t.job, extra).map_err(|_| "占用额度")?;
    t.reject(image, RIGHT, PAGES, PAGES, "额度差一页")?;
    proc::job_refund_pages(t.job, extra);
    let reservations = mm::reservation_count();
    let rc = t.map(image, RIGHT)?;
    let counts = t.counts();
    crate::log_info!("surface-map: 同址重试 rc={:#x} (袋,页,额度,保留) {:?}", rc, counts);
    if rc != RIGHT || counts != (sched::MAX_OWNED, Some(76), Some(76), reservations + 1)
        || user::session_va_count(SID) != 1 || user::session_va_at(SID, 0) != RIGHT {
        return Err("恰好装满");
    }
    image.verify_view(t.slot, RIGHT, false)?;
    if user::session_release_va(SID) != (1, 0) {
        return Err("会话归还 VA");
    }
    // 只摘成功提交的五块。应由 discard_asmaps 退还 75 页，留下哨兵的 1 页。
    if sched::discard_asmaps(me, t.slot) != BLOCKS {
        return Err("成功块回收");
    }
    if t.counts() != (exact, Some(1), Some(1), reservations)
        || sched::discard_asmaps(me, bulk) != n {
        return Err("重试后回收");
    }
    let (slot, gen) = surface::create(1280, 800, 0x01).map_err(|_| "满屏表面")?;
    let full = Image(slot, gen);
    let info = surface::info(slot, gen).ok_or("满屏信息")?;
    if info.pages != 1000 || (info.pages as usize).div_ceil(mm::MAX_AS_MAP_PAGES) != 63 {
        return Err("满屏分块");
    }
    t.reject(&full, BASE - 0x40_0000, 1000, 0, "满屏 63 块")?;
    proc::job_refund_pages(t.job, 1);
    Ok(())
}

pub(super) fn verify(image: &Image, a: &mm::AspaceHandle, b: &mm::AspaceHandle) -> Check {
    if user::session_va_count(SID) != 0 {
        return Err("测试会话已占用");
    }
    let owner = sched::current_identity().ok_or("当前任务")?;
    let job = proc::job_create(None, 1, surface::MAX_SURFACE_PAGES as u64 + 1)
        .map_err(|_| "创建 Job")?;
    let result = (|| {
        let pid = proc::proc_create(job).map_err(|_| "创建进程")?;
        let result = (|| {
            let (slot, gen) = mm::aspace_new_kernel().ok_or("进程地址空间")?;
            if proc::proc_set_aspace(pid, slot, gen).is_err() {
                mm::aspace_destroy(slot);
                return Err("绑定进程地址空间");
            }
            let h = handle::grant_aspace(owner, slot, RIGHT_MAP).map_err(|_| "地址空间句柄")?;
            let target = Target { owner, job, slot, handle: h };
            let result = exercise(&target, image, a.slot(), b.slot());
            if user::session_va_count(SID) != 0 {
                user::session_release_va(SID);
            }
            for s in [slot, a.slot(), b.slot()] {
                sched::discard_asmaps(owner.0, s);
            }
            handle::close(h, owner).map_err(|_| "关闭地址空间句柄")?;
            result
        })();
        proc::proc_discard(pid).map_err(|_| "回收进程")?;
        result
    })();
    proc::job_destroy(job).map_err(|_| "回收 Job")?;
    result
}
