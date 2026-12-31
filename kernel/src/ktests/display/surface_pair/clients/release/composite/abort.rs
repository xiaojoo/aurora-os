//! A 持有抓取时在第二帧第 64 页退出。B 从始至终是同一个进程。

use super::super::{connected_expected, PAGES};
use super::{connected, counts, Blocks, Check, Desktop, Grant, Op, Snapshot, Ticket, Window,
            A, B, BLUE, GOLD, GREEN, LEFT, RED, SPAN};
use crate::display::surface;
use crate::ktests::common::{call, frame0};
use crate::{heap, mm, proc, resource, user};
use aui_input::Route;

const _: () = assert!(surface::SEG_PAGES == 64 && PAGES == 75);

fn interrupt(left: &mut Snapshot, a: &mut Window<'_>) -> Result<Ticket, &'static str> {
    let current = a.current.ok_or("中断前缺少 A 当前帧")?;
    let allocations = || (heap::stats().alloc_calls, resource::totals().sum_alloc);
    let before = allocations();
    let (late, published) = left.copy_frame(a, GOLD, |window| {
        let killed = call(&mut frame0(), user::SYS_PROCESS_KILL, window.client.process.0, 0, 0);
        if killed != 1 || !proc::proc_is_terminated(window.client.pid)
            || proc::proc_exit_code(window.client.pid) != 137 {
            return Err("双窗中途终止 A");
        }
        Ok(())
    })?;
    if allocations() != before {
        return Err("中断复制期间发生分配");
    }
    if published || a.current != Some(current) || late.slot != 1 || late.sequence != 2 {
        return Err("中断帧发布或确认");
    }
    // 首帧换下的是开窗时的零缓冲。核实第一段末像素和整段未读尾部。
    let (first, tail) = left.staging.as_slice().split_at(surface::SEG_PAGES * mm::PAGE);
    if !first.ends_with(&GOLD.to_le_bytes()) || tail.iter().any(|&b| b != 0) {
        return Err("中断复制边界错误");
    }
    Ok(late)
}

// A 的最后一张图可以留在显存，恢复输入时只能找到 B。
fn dismiss(d: &mut Desktop, left: Snapshot, right: &Snapshot) -> Check {
    left.close(&mut d.comp)?;
    let peer = Some(right.handle as usize);
    let revealed = d.hit(180, 80);
    d.router.set_focus(revealed);
    if d.hit(30, 30).is_some() || revealed != peer || d.router.on_key().id() != peer
        || d.router.on_pointer_move(revealed).id() != peer || d.router.hot() != peer
        || d.router.pointer_grab().is_some() || d.router.last_button().is_some() {
        return Err("中断试验关闭 A 后路由未归 B");
    }
    Ok(())
}

fn rejoin(d: &mut Desktop, a: &mut Window<'_>, right: &Snapshot,
          old_handle: u64, late: Ticket) -> Check {
    let mut left = Snapshot::open(&mut d.comp, A, a)?;
    let focus = d.hit(180, 80);
    d.router.set_focus(focus);
    if d.comp.find(old_handle).is_some() || focus != Some(left.handle as usize)
        || d.router.pointer_grab().is_some() {
        return Err("重连复用旧句柄或抓取");
    }
    // 两次内部换帧都在显存对账后确认，直至新槽 1 真正具备可释放条件。
    let first = left.draw(a, RED)?;
    d.present_checked("new-first", &[right.view(false), left.view(true)], &[(B, BLUE), (A, RED)])?;
    if a.confirm(first)?.is_some() { return Err("重连首帧误退"); }
    let second = left.draw(a, GREEN)?;
    if second.connection == late.connection || second.connection as u32 != late.connection as u32
        || second.sequence != late.sequence || second.slot != late.slot {
        return Err("中断后未构造同号同槽同序重连");
    }
    if a.send(Op::Confirm, Some(late), 0)? {
        return Err("中断旧确认推进重连帧");
    }
    a.blocked(RED, GREEN)?;
    d.present_checked("new-second", &[right.view(false), left.view(true)], &[(B, BLUE), (A, GREEN)])?;
    if a.confirm(second)? != Some(first) { return Err("重连首帧退役"); }
    a.release(first)?;
    let third = left.draw(a, GOLD)?;
    let rects = d.present_checked("rejoined", &[right.view(false), left.view(true)],
                                  &[(B, BLUE), (A, GOLD)])?;
    if a.confirm(third)? != Some(second) { return Err("重连第二帧退役"); }
    a.reject(late, "中断旧释放解锁重连帧")?;
    a.blocked(GOLD, GREEN)?;
    a.release(second)?;
    crate::log_info!("aui-abort: reconnect={:#x} slot={} seq={} confirm=rejected release=rejected Job=306 service=300",
        second.connection, second.slot, second.sequence);
    d.record("rejoined", rects)?;
    dismiss(d, left, right)
}

pub(super) fn replay(d: &mut Desktop, job: u16, hj: &Grant, service: &mm::AspaceHandle,
                     a_maps: &mut [Blocks; 2], b_maps: &mut [Blocks; 2]) -> Check {
    connected(hj, service, LEFT + 2 * SPAN, b_maps, |b| {
        counts(job, service, 1)?;
        let (left, late, mut right, b1) = connected_expected(hj, service, LEFT, a_maps, 137, |a| {
            counts(job, service, 2)?;
            if a.client.pid == b.client.pid || a.client.slot == b.client.slot {
                return Err("中断试验客户不独立");
            }
            crate::log_info!("aui-abort: A={:#x} B={:#x} Job=306 service=300",
                a.client.connection(), b.client.connection());
            let mut left = Snapshot::open(&mut d.comp, A, a)?;
            let mut right = Snapshot::open(&mut d.comp, B, b)?;
            let a1 = left.draw(a, RED)?;
            let b1 = right.draw(b, BLUE)?;
            let id = d.comp.find(left.handle).ok_or("中断前 A 句柄")?;
            let down = d.router.on_button(d.hit(30, 30), true);
            d.router.set_focus(down.id());
            if down.id() != Some(left.handle as usize) || d.router.pointer_grab() != down.id()
                || !d.comp.raise(id) || d.hit(180, 80) != down.id()
                || d.router.on_pointer_move(d.hit(300, 90)) != down {
                return Err("中断前 A 未抓取");
            }
            d.show("grabbed", &[left.view(true), right.view(true)], &[(B, BLUE), (A, RED)])?;
            if a.confirm(a1)?.is_some() || b.confirm(b1)?.is_some() {
                return Err("中断前首帧误退");
            }
            let late = interrupt(&mut left, a)?;
            Ok((left, late, right, b1))
        })?;
        // 此时 A 已回收并撤掉两个服务映射，余下的像素只能来自独立快照。
        counts(job, service, 1)?;
        crate::log_info!("aui-abort: copied={}/{} slot={} seq={} exit=137 Job=153 service=150",
            surface::SEG_PAGES, PAGES, late.slot, late.sequence);
        let old_handle = left.handle;
        d.router.set_focus(None);
        if d.router.release_grab() != Some(old_handle as usize) || d.router.last_button().is_some() {
            return Err("中断后未撤销 A 抓取");
        }
        d.check_vram("interrupted", &[(B, BLUE), (A, RED)])?;
        let b2 = right.draw(b, GREEN)?;
        // 暂停输入，强制重画 A 的全部区域。提交后先撤销旧句柄再对交叠点恢复路由。
        let rects = d.present_checked("preserved", &[right.view(true), left.view(true)],
                                      &[(B, GREEN), (A, RED)])?;
        dismiss(d, left, &right)?;
        if b.confirm(b2)? != Some(b1) { return Err("中断后 B 首帧退役"); }
        b.release(b1)?;
        d.record("preserved", rects)?;
        let b3 = right.draw(b, BLUE)?;
        d.show("survivor", &[right.view(true)], &[(B, BLUE)])?;
        if b.confirm(b3)? != Some(b2) { return Err("中断后 B 第二帧退役"); }
        b.release(b2)?;
        connected(hj, service, LEFT, a_maps, |a| {
            counts(job, service, 2)?;
            rejoin(d, a, &right, old_handle, late)
        })?;
        counts(job, service, 1)?;
        right.close(&mut d.comp)?;
        d.router.set_focus(None);
        if !d.comp.is_empty() || d.router.on_key() != Route::Nowhere
            || d.router.on_pointer_move(d.hit(180, 80)) != Route::Nowhere
            || d.router.pointer_grab().is_some() || d.router.last_button().is_some() {
            return Err("中断试验关窗后仍可路由");
        }
        Ok(())
    })?;
    counts(job, service, 0)?;
    d.show("cleared", &[], &[])
}
