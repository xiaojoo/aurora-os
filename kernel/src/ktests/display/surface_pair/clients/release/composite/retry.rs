//! P2 持续拒绝显示提交。先恢复原批再处理移窗，第二批放弃重试并销毁整个桌面。
//! 两个客户各保留一张当前帧、一张排队帧。设备从未接收被拒的批次。

use super::{connected, counts, snapshots, submit, surface, Blocks, Check, Desktop, Grant, Snapshot,
            Ticket, Window, A, B, BLUE, GOLD, GREEN, LEFT, MOVED, RED, SPAN, W};
use crate::{mm, resource, vmo};
use aui_compositor::{BytePresenter, DirtyRect, PresentError, XrgbFrame};
use aui_core::Rect;
use aui_input::Route;

const INITIAL: [(Rect, u32); 2] = [(B, BLUE), (A, RED)];
const RECOVERED: [(Rect, u32); 2] = [(B, GREEN), (A, GOLD)];
const DEFERRED: [(Rect, u32); 2] = [(B, GREEN), (MOVED, GOLD)];
const ABANDONED: [(Rect, u32); 2] = [(B, BLUE), (MOVED, RED)];

// 前两帧在槽 0、1，合法释放后第三帧才可复用槽 0。每次拒绝都向真实客户
// 尝试提前释放和绘制，再从控制页及两块共享表面检查序号和像素。
fn frozen(w: &mut Window<'_>, current: Ticket, queued: Ticket, colors: [u32; 2]) -> Check {
    if w.current != Some(current) || queued.connection != current.connection
        || queued.sequence != current.sequence + 1 || queued.slot == current.slot {
        return Err("拒绝期间当前帧或排队票据变化");
    }
    w.reject(current, "拒绝期间释放当前帧")?;
    w.reject(queued, "拒绝期间释放排队帧")?;
    w.blocked(colors[0], colors[1])?;
    let (first, second) = if current.slot == 0 { (current, queued) } else { (queued, current) };
    w.check_slots(first, second)
}

fn deny(d: &mut Desktop, frames: &[XrgbFrame<'_>], recover: bool,
        mut check_clients: impl FnMut() -> Check) -> Check {
    let (phase, old, next) = if recover {
        ("recover", &INITIAL, &RECOVERED)
    } else {
        ("abandon", &DEFERRED, &ABANDONED)
    };
    d.compose(frames)?;
    let pending = [next[0].0, next[1].0];
    let deferred: &[Rect] = if recover { &[A, MOVED] } else { &[] };
    let wrong = (d.owner.0, d.owner.1.wrapping_add(1));
    let before = submit::counters();
    let (batch, len) = d.comp.take_damage_rects();
    if len != pending.len() || !d.comp.damage().is_empty() {
        return Err("拒绝前批次不完整");
    }
    for attempt in 1..=4 {
        let mut denied = false;
        let result = d.comp.present(&mut BytePresenter(|rs: &[DirtyRect]| {
            let sent = d.target.submit(wrong, rs);
            denied = rs == &batch[..len] && sent == Err(PresentError::Denied);
            sent
        }));
        if !denied || !result.called || result.ok || result.rects != 0 || !submit::owns_display(d.owner) {
            return Err("未按原批拒绝显示提交");
        }
        // 第一次失败之后才移窗。旧位置和新位置只能进入下一批。
        if recover && attempt == 1 {
            let id = d.comp.find(frames[1].handle).ok_or("拒绝期间窗口句柄")?;
            if !d.comp.move_window(id, MOVED) { return Err("拒绝期间移窗"); }
        }
        if d.comp.composite_xrgb(&mut d.target, frames) != Err(PresentError::Io)
            || d.comp.pending_present() != pending || d.comp.damage() != deferred {
            return Err("拒绝期间覆盖在途批次或丢失后续损伤");
        }
        check_clients()?;
        d.check_vram(phase, old)?;
        d.check_pixels("pending", next, |x, y| {
            const SEG: usize = surface::SEG_PAGES * mm::PAGE;
            let offset = (usize::from(y) * usize::from(W) + usize::from(x)) * 4;
            d.target.segments[offset / SEG].read32(offset % SEG).map_err(|_| "拒绝期间目标读回")
        }, |rgb| rgb)?;
        let after = submit::counters();
        if after != before { return Err("拒绝期间提交计数变化"); }
        crate::log_info!("aui-retry: phase={} attempt={} pending={} deferred={} presents={} bytes={}",
            phase, attempt, d.comp.pending_present().len(), d.comp.damage().len(),
            after.0.wrapping_sub(before.0), after.1.wrapping_sub(before.1));
    }
    d.record(if recover { "denied" } else { "abandoned" }, 0)
}

fn one_batch(before: (u8, u64)) -> Check {
    // 每个矩形单独搬运，交叠部分两次计费。
    if submit::counters() != (before.0.wrapping_add(1), before.1 + 2 * SPAN) {
        return Err("恢复提交次数或字节数");
    }
    Ok(())
}

pub(super) fn replay(d: &mut Desktop, job: u16, hj: &Grant, service: &mm::AspaceHandle,
                     a_maps: &mut [Blocks; 2], b_maps: &mut [Blocks; 2]) -> Check {
    let base = resource::live_of(mm::MOD_TEST);
    let live = || (resource::live_of(vmo::MOD_VMO), resource::live_of(mm::MOD_AS_PT),
                   resource::live_of(mm::MOD_TEST));
    let stopped = connected(hj, service, LEFT + 2 * SPAN, b_maps, |b| {
        counts(job, service, 1)?;
        let mut right = Snapshot::open(&mut d.comp, B, b)?;
        let b_only = live();
        let stopped = connected(hj, service, LEFT, a_maps, |a| {
            counts(job, service, 2)?;
            let mut left = Snapshot::open(&mut d.comp, A, a)?;
            d.router.set_focus(d.hit(180, 80));
            if a.client.pid == b.client.pid || a.client.slot == b.client.slot
                || d.router.focus() != Some(left.handle as usize) {
                return Err("拒绝试验客户或焦点");
            }
            crate::log_info!("aui-retry: A={:#x} B={:#x} Job=306 service=300 snapshots={}",
                left.connection, right.connection, snapshots(base, 2)?);
            let a1 = left.draw(a, RED)?;
            let b1 = right.draw(b, BLUE)?;
            d.show("baseline", &[right.view(true), left.view(true)], &INITIAL)?;
            if a.confirm(a1)?.is_some() || b.confirm(b1)?.is_some() {
                return Err("拒绝前首帧误退");
            }
            let a2 = left.draw(a, GOLD)?;
            let b2 = right.draw(b, GREEN)?;
            let both = live();
            let stable = || {
                counts(job, service, 2)?;
                if live() != both { return Err("重试期间资源增长"); }
                Ok(())
            };
            deny(d, &[right.view(true), left.view(true)], true, || {
                frozen(a, a1, a2, [RED, GOLD])?;
                frozen(b, b1, b2, [BLUE, GREEN])?;
                stable()
            })?;
            let before = submit::counters();
            let n = d.flush_checked("recovered", &RECOVERED)?;
            one_batch(before)?;
            if d.comp.damage() != [A, MOVED] || a.confirm(a2)? != Some(a1) || b.confirm(b2)? != Some(b1) {
                return Err("恢复后损伤或退役帧错误");
            }
            a.release(a1)?;
            b.release(b1)?;
            d.record("recovered", n)?;
            let before = submit::counters();
            d.show("deferred", &[right.view(false), left.view(false)], &DEFERRED)?;
            one_batch(before)?;
            if !d.comp.damage().is_empty() { return Err("移窗后损伤残留"); }

            let a3 = left.draw(a, RED)?;
            let b3 = right.draw(b, BLUE)?;
            let stopped = submit::counters();
            deny(d, &[right.view(true), left.view(true)], false, || {
                frozen(a, a2, a3, [RED, GOLD])?;
                frozen(b, b2, b3, [BLUE, GREEN])?;
                stable()
            })?;
            // 不发送成功确认或释放。关闭客户只撤窗口、快照和映射，目标仍由桌面独占。
            left.close(&mut d.comp)?;
            d.router.set_focus(d.hit(180, 80));
            if d.router.focus() != Some(right.handle as usize) || d.hit(480, 30).is_some() {
                return Err("放弃重试后关闭 A 路由残留");
            }
            Ok(stopped)
        })?;
        counts(job, service, 1)?;
        if live() != b_only { return Err("放弃重试后未回到 B 基线"); }
        crate::log_info!("aui-retry: closed Job=153 service=150 snapshots={}", snapshots(base, 1)?);
        right.close(&mut d.comp)?;
        d.router.set_focus(None);
        Ok(stopped)
    })?;
    counts(job, service, 0)?;
    snapshots(base, 0)?;
    if !d.comp.is_empty() || d.router.on_key() != Route::Nowhere || d.router.pointer_grab().is_some()
        || d.router.on_pointer_move(d.hit(180, 80)) != Route::Nowhere
        || submit::counters() != stopped || d.comp.pending_present() != [B, MOVED] {
        return Err("放弃重试后路由残留或误提交");
    }
    // 整个桌面即将销毁。保持最后一次成功的显存，不把被拒帧或清屏伪报为成功。
    d.check_vram("detached", &DEFERRED)?;
    d.record("detached", 0)
}
