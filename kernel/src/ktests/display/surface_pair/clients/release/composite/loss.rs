//! A 的第一张释放回执始终不送达。B 不等待 A，旧连接退出后原址重连。

use super::{connected, counts, snapshots, Blocks, Check, Desktop, Grant, Op, Snapshot, Ticket, Window,
            A, B, BLUE, GOLD, GREEN, LEFT, RED, SPAN};
use crate::{mm, resource, vmo};
use aui_input::Route;

// 每个双缓冲窗口最多有一个退役槽。丢包时保留这一个待发项，关窗时取消，
// 不把它放回发送路径。重连试验只保留一份用来注入过期票据的副本。
#[derive(Default)]
struct Pending(Option<Ticket>);

impl Pending {
    fn hold(&mut self, retired: Ticket) -> Check {
        if self.0.is_some() {
            return Err("待发回执被覆盖");
        }
        self.0 = Some(retired);
        Ok(())
    }

    fn cancel(&mut self, connection: u64) -> Check {
        if self.0.map(|t| t.connection) != Some(connection) {
            return Err("关闭时待发回执归属错误");
        }
        self.0 = None;
        Ok(())
    }
}

fn stalled(a: &mut Window<'_>, pending: &Pending, first: Ticket, second: Ticket) -> Check {
    if pending.0 != Some(first) || a.current != Some(second) {
        return Err("等待期间丢失退役票据或替换当前帧");
    }
    // 绘制重试只尝试轮到的槽 0。再独立读取客户两个槽的占用序号，
    // 防止仅凭画面未变就误判当前槽 1 仍被封存。
    a.blocked(RED, GOLD)?;
    a.check_slots(first, second)
}

fn close_left(d: &mut Desktop, left: Snapshot, right: &Snapshot) -> Check {
    left.close(&mut d.comp)?;
    let revealed = d.hit(180, 80);
    d.router.set_focus(revealed);
    if revealed != Some(right.handle as usize) || d.hit(30, 30).is_some()
        || d.router.on_key().id() != revealed || d.router.on_pointer_move(revealed).id() != revealed
        || d.router.hot() != revealed || d.router.pointer_grab().is_some()
        || d.router.last_button().is_some() {
        return Err("丢失回执关窗后焦点或抓取残留");
    }
    Ok(())
}

fn rejoin(d: &mut Desktop, right: &Snapshot, a: &mut Window<'_>, stale: Ticket,
          old_handle: u64, base: usize) -> Check {
    let mut left = Snapshot::open(&mut d.comp, A, a)?;
    let pages = snapshots(base, 2)?;
    let focus = d.hit(180, 80);
    d.router.set_focus(focus);
    if d.comp.find(old_handle).is_some() || focus != Some(left.handle as usize)
        || d.router.pointer_grab().is_some() || a.current.is_some() {
        return Err("丢失回执重连继承旧窗口状态");
    }
    let first = left.draw(a, RED)?;
    if first.connection == stale.connection || first.connection as u32 != stale.connection as u32
        || first.slot != stale.slot || first.sequence != stale.sequence {
        return Err("丢失回执重连未复用原进程号、槽和序号");
    }
    if a.send(Op::Confirm, Some(stale), 0)? {
        return Err("丢失回执旧确认推进新连接");
    }
    d.present_checked("fresh-first", &[right.view(false), left.view(true)], &[(B, GREEN), (A, RED)])?;
    if a.confirm(first)?.is_some() { return Err("丢失回执重连首帧误退"); }
    // 必须先换下新连接的槽 0，避免用“当前帧不可释放”掩盖代次检查缺失。
    let second = left.draw(a, GOLD)?;
    d.present_checked("fresh-second", &[right.view(false), left.view(true)], &[(B, GREEN), (A, GOLD)])?;
    if a.confirm(second)? != Some(first) { return Err("丢失回执重连首帧未退役"); }
    a.reject(stale, "丢失回执旧释放解锁新连接")?;
    a.blocked(RED, GOLD)?;
    a.release(first)?;
    let third = left.draw(a, RED)?;
    if third.slot != first.slot || third.sequence != 3 {
        return Err("丢失回执重连合法释放未恢复复用");
    }
    let rects = d.present_checked("fresh", &[right.view(false), left.view(true)], &[(B, GREEN), (A, RED)])?;
    if a.confirm(third)? != Some(second) { return Err("丢失回执重连第二帧未退役"); }
    a.release(second)?;
    crate::log_info!("aui-loss: reconnect={:#x} slot={} seq={} confirm=rejected release=rejected Job=306 service=300 snapshots={}",
        first.connection, first.slot, first.sequence, pages);
    d.record("fresh", rects)?;
    close_left(d, left, right)
}

pub(super) fn replay(d: &mut Desktop, job: u16, hj: &Grant, service: &mm::AspaceHandle,
                     a_maps: &mut [Blocks; 2], b_maps: &mut [Blocks; 2]) -> Check {
    let base = resource::live_of(mm::MOD_TEST);
    let mut pending = Pending::default();
    connected(hj, service, LEFT + 2 * SPAN, b_maps, |b| {
        counts(job, service, 1)?;
        let mut right = Snapshot::open(&mut d.comp, B, b)?;
        snapshots(base, 1)?;
        // ADR-395：只比较表面、页表和快照所属模块，不受其他模块分配影响。
        let live = || (resource::live_of(vmo::MOD_VMO), resource::live_of(mm::MOD_AS_PT),
                       resource::live_of(mm::MOD_TEST));
        let b_only = live();
        let (stale, old_handle) = connected(hj, service, LEFT, a_maps, |a| {
            counts(job, service, 2)?;
            if a.client.pid == b.client.pid || a.client.slot == b.client.slot {
                return Err("丢失回执客户不独立");
            }
            let mut left = Snapshot::open(&mut d.comp, A, a)?;
            crate::log_info!("aui-loss: A={:#x} B={:#x} Job=306 service=300 snapshots={}",
                left.connection, right.connection, snapshots(base, 2)?);
            let down = d.router.on_button(d.hit(180, 80), true);
            d.router.set_focus(down.id());
            if down.id() != Some(left.handle as usize) || d.router.pointer_grab() != down.id()
                || d.router.on_pointer_move(d.hit(300, 90)) != down {
                return Err("丢失回执前 A 未抓取");
            }
            let first = left.draw(a, RED)?;
            let initial = right.draw(b, BLUE)?;
            d.present_checked("initial", &[right.view(true), left.view(true)], &[(B, BLUE), (A, RED)])?;
            if a.confirm(first)?.is_some() || b.confirm(initial)?.is_some() {
                return Err("丢失回执初帧误退");
            }
            let second = left.draw(a, GOLD)?;
            let rects = d.present_checked("lost", &[right.view(false), left.view(true)], &[(B, BLUE), (A, GOLD)])?;
            let retired = a.confirm(second)?.ok_or("丢失回执首帧未退役")?;
            pending.hold(retired)?;
            stalled(a, &pending, first, second)?;
            crate::log_info!("aui-loss: pending={} limit=1 slot={} seq={}",
                pending.0.iter().count(), retired.slot, retired.sequence);
            d.record("lost", rects)?;
            let mut current = initial;
            for (stage, color) in [("progress", GREEN), ("again", BLUE)] {
                let next = right.draw(b, color)?;
                let rects = d.present_checked(stage, &[right.view(true), left.view(false)],
                                              &[(B, color), (A, GOLD)])?;
                if b.confirm(next)? != Some(current) { return Err("丢失回执期间 B 未独立退役"); }
                b.release(current)?;
                current = next;
                stalled(a, &pending, first, second)?;
                counts(job, service, 2)?;
                snapshots(base, 2)?;
                d.record(stage, rects)?;
            }
            let old = left.handle;
            if d.router.release_grab() != Some(old as usize) { return Err("丢失回执未撤销 A 抓取"); }
            pending.cancel(left.connection)?;
            close_left(d, left, &right)?;
            Ok((retired, old))
        })?;
        counts(job, service, 1)?;
        if pending.0.is_some() || live() != b_only {
            return Err("丢失回执关窗未回到 B 基线");
        }
        crate::log_info!("aui-loss: closed pending={} Job=153 service=150 snapshots={}",
            pending.0.iter().count(), snapshots(base, 1)?);
        let prev = b.current.ok_or("丢失回执后 B 当前帧")?;
        let next = right.draw(b, GREEN)?;
        d.show("alone", &[right.view(true)], &[(B, GREEN)])?;
        if b.confirm(next)? != Some(prev) { return Err("丢失回执后 B 不能换帧"); }
        b.release(prev)?;
        connected(hj, service, LEFT, a_maps, |a| {
            counts(job, service, 2)?;
            rejoin(d, &right, a, stale, old_handle, base)
        })?;
        counts(job, service, 1)?;
        snapshots(base, 1)?;
        if live() != b_only { return Err("重连关闭未回到 B 基线"); }
        right.close(&mut d.comp)?;
        d.router.set_focus(None);
        if !d.comp.is_empty() || d.router.on_key() != Route::Nowhere
            || d.router.on_pointer_move(d.hit(180, 80)) != Route::Nowhere
            || d.router.pointer_grab().is_some() || d.router.last_button().is_some() {
            return Err("丢失回执关闭后路由残留");
        }
        Ok(())
    })?;
    counts(job, service, 0)?;
    snapshots(base, 0)?;
    d.show("empty", &[], &[])
}
