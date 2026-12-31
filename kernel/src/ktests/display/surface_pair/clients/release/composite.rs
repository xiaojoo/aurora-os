//! P2 双窗。只有两个客户能写各自的共享页，只有服务能写合成目标。
//! 合作式客户在 draw 应答后封存该槽，直至 confirm 换下它且收到匹配的 release。
//! 服务按页取独占快照，绝不把可撤销的映射交给合成器或保留到下一次读取。

use super::{connected, counts, Blocks, Check, Grant, Image, Op, Ticket, Window, LEFT, SPAN};
use crate::bus::hw::MmioWindow;
use crate::display::{frame::Frame, submit, surface};
use crate::{mm, proc, sched};
use aui_compositor::{BytePresenter, Compositor, DirtyRect, PresentError, XrgbFrame};
use aui_core::{PixelTarget, Point, Px, Rect};
use aui_input::{Route, Router};

mod abort;
mod loss;
mod retry;

const W: u16 = 520;
const H: u16 = 400;
const BG: u32 = 0x172330;
const RED: u32 = 0xce343a;
const GOLD: u32 = 0xeebe42;
const BLUE: u32 = 0x113fd7;
const GREEN: u32 = 0x11954a;
const A: Rect = window(20, 20);
const B: Rect = window(160, 50);
const MOVED: Rect = window(260, 10);

const fn window(x: u16, y: u16) -> Rect {
    Rect { origin: Point { x: Px(x), y: Px(y) }, w: Px(240), h: Px(320) }
}

struct Snapshot {
    handle: u64,
    connection: u64,
    bytes: mm::KBuf,
    // 开窗时备好第二块。复制中断时保留旧快照，不分配回滚空间。
    staging: mm::KBuf,
}

impl Snapshot {
    fn open(comp: &mut Compositor, rect: Rect, window: &Window<'_>) -> Result<Self, &'static str> {
        let bytes = mm::KBuf::new(SPAN as usize, mm::MOD_TEST).map_err(|_| "双窗快照分配")?;
        let staging = mm::KBuf::new(SPAN as usize, mm::MOD_TEST).map_err(|_| "双窗暂存分配")?;
        let id = comp.add_window(rect).ok_or("双窗开窗")?;
        Ok(Self { handle: comp.handle(id).ok_or("双窗句柄")?,
            connection: window.client.connection(), bytes, staging })
    }

    fn draw(&mut self, window: &mut Window<'_>, rgb: u32) -> Result<Ticket, &'static str> {
        let (ticket, published) = self.copy_frame(window, rgb, |_| Ok(()))?;
        if !published {
            return Err("双窗快照中途退出");
        }
        Ok(ticket)
    }

    // 普通帧和异常帧经过同一个发布点。段间回调只用来安排客户退出，不能指定复制结果。
    fn copy_frame(&mut self, window: &mut Window<'_>, rgb: u32,
                  boundary: impl FnOnce(&Window<'_>) -> Check) -> Result<(Ticket, bool), &'static str> {
        if self.connection != window.client.connection() {
            return Err("双窗跨连接提交");
        }
        let ticket = window.draw(rgb)?;
        let start = window.base + u64::from(ticket.slot) * SPAN;
        let service = window.service;
        let read = |base: u64, dst: &mut [u8]| {
            for (i, page) in dst.chunks_exact_mut(mm::PAGE).enumerate() {
                if !mm::read_user_page(Some(service), base + (i * mm::PAGE) as u64, page) {
                    return Err("双窗只读映射快照");
                }
            }
            Ok(())
        };
        let (first, tail) = self.staging.as_mut_slice().split_at_mut(surface::SEG_PAGES * mm::PAGE);
        read(start, first)?;
        // 此处不持有 VMM 锁。服务只读映射可能比客户活得久，不能用可读性判断存活。
        if let Some(old) = window.current {
            window.reject(old, "读取期间释放当前帧")?;
        }
        window.reject(ticket, "读取期间释放排队帧")?;
        if window.send(Op::Draw, None, 0xddeeff)? {
            return Err("快照未完成即重写");
        }
        boundary(window)?;
        if proc::proc_is_terminated(window.client.pid) {
            return Ok((ticket, false));
        }
        read(start + first.len() as u64, tail)?;
        if proc::proc_is_terminated(window.client.pid) {
            return Ok((ticket, false));
        }
        core::mem::swap(&mut self.bytes, &mut self.staging);
        Ok((ticket, true))
    }

    fn view(&self, changed: bool) -> XrgbFrame<'_> {
        XrgbFrame { handle: self.handle, pixels: self.bytes.as_slice(), changed }
    }

    fn close(self, comp: &mut Compositor) -> Check {
        let id = comp.find(self.handle).ok_or("双窗关闭句柄")?;
        if !comp.close_window(id) || comp.find(self.handle).is_some() {
            return Err("双窗关闭后仍可路由");
        }
        Ok(())
    }
}

// 目标是独立的内核表面，从不向客户映射。每个窗口都只在 image 存活时使用。
// 表面分段可能落在一条扫描线内部，写到段尾必须续写下一段。
struct Target {
    image: Image,
    segments: [MmioWindow; 4],
    failed: bool,
}

impl Target {
    fn new() -> Result<Self, &'static str> {
        let (slot, gen) = surface::create(W.into(), H.into(), 1).map_err(|_| "双窗目标")?;
        let image = Image(slot, gen);
        let info = surface::info(slot, gen).ok_or("双窗目标信息")?;
        let hhdm = crate::limine::hhdm_offset();
        if hhdm == 0 || info.stride != u32::from(W) * 4 || info.segs_len != 4 {
            return Err("双窗目标几何");
        }
        let segment = |i| {
            let s = surface::seg_at(slot, gen, i).ok_or("双窗目标缺段")?;
            let pa = s.base_page.checked_mul(mm::PAGE as u64).ok_or("双窗目标物理地址")?;
            let base = hhdm.checked_add(pa).ok_or("双窗目标映射")?;
            let len = usize::from(s.n) * mm::PAGE;
            base.checked_add(len as u64).ok_or("双窗目标段尾")?;
            Ok::<_, &'static str>(MmioWindow::of_mapped(base, len))
        };
        Ok(Self { image, segments: [segment(0)?, segment(1)?, segment(2)?, segment(3)?], failed: false })
    }

    fn write(&self, mut offset: usize, mut n: usize, pixel: u32) -> Option<()> {
        const SEG: usize = surface::SEG_PAGES * mm::PAGE;
        while n != 0 {
            let part = n.min((SEG - offset % SEG) / 4);
            self.segments.get(offset / SEG)?.write_each(offset % SEG, part, |_| pixel).ok()?;
            offset += part * 4;
            n -= part;
        }
        Some(())
    }

    fn submit(&self, owner: (usize, u32), rects: &[DirtyRect]) -> Result<u64, PresentError> {
        let mut batch = [submit::DirtyRect { x: 0, y: 0, w: 0, h: 0 }; submit::MAX_DIRTY_RECTS];
        let dst = batch.get_mut(..rects.len()).ok_or(PresentError::Invalid)?;
        for (out, r) in dst.iter_mut().zip(rects) {
            *out = submit::DirtyRect { x: r.x, y: r.y, w: r.w, h: r.h };
        }
        submit::present_rects(owner, self.image.0, self.image.1, dst).map_err(|err| match err {
            submit::PresentError::Denied => PresentError::Denied,
            _ => PresentError::Io,
        })
    }
}

impl PixelTarget for Target {
    fn size(&self) -> (Px, Px) { (Px(W), Px(H)) }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        let offset = (usize::from(y) * usize::from(W) + usize::from(x0)) * 4;
        if y >= H || x0 > x1 || x1 > W || self.write(offset, usize::from(x1 - x0), rgba >> 8).is_none() {
            self.failed = true;
        }
    }
}

struct Desktop {
    tag: &'static str,
    comp: Compositor,
    target: Target,
    frame: Frame,
    router: Router,
    owner: (usize, u32),
}

impl Desktop {
    fn hit(&self, x: u16, y: u16) -> Option<usize> {
        let id = self.comp.hit_test(Point { x: Px(x), y: Px(y) })?;
        self.comp.handle(id).map(|h| h as usize)
    }

    fn compose(&mut self, frames: &[XrgbFrame<'_>]) -> Check {
        let stats = self.comp.composite_xrgb(&mut self.target, frames).map_err(|_| "双窗合成")?;
        if self.target.failed || stats.spans == 0 || stats.skipped_uncommitted != 0 {
            return Err("双窗合成目标写入");
        }
        Ok(())
    }

    fn present_checked(&mut self, stage: &str, frames: &[XrgbFrame<'_>], expected: &[(Rect, u32)]) -> Result<usize, &'static str> {
        self.compose(frames)?;
        if stage == "update" {
            // 真实拒绝一次错误持有者的提交。重试必须使用原批和独立目标。
            let batch = self.comp.take_damage_rects();
            let wrong = (self.owner.0, self.owner.1.wrapping_add(1));
            let rejected = self.comp.present(&mut BytePresenter(|rs: &[DirtyRect]| {
                self.target.submit(wrong, rs)
            }));
            if !rejected.called || rejected.ok || batch != self.comp.take_damage_rects()
                || self.comp.composite_xrgb(&mut self.target, frames) != Err(PresentError::Io)
                || self.frame.read_vram(180, 80) != Ok(self.frame.packed(BLUE)) {
                return Err("双窗失败批次未保留");
            }
        }
        self.flush_checked(stage, expected)
    }

    // 重试必须直接使用上次合成的目标。只有普通路径才先调用 compose。
    fn flush_checked(&mut self, stage: &str, expected: &[(Rect, u32)]) -> Result<usize, &'static str> {
        let result = self.comp.present(&mut BytePresenter(|rs: &[DirtyRect]| {
            self.target.submit(self.owner, rs)
        }));
        if !result.called || !result.ok || result.rects == 0 || !self.comp.pending_present().is_empty() {
            return Err("双窗提交不完整");
        }
        self.check_vram(stage, expected)?;
        Ok(result.rects)
    }

    fn check_vram(&self, stage: &str, expected: &[(Rect, u32)]) -> Check {
        self.check_pixels(stage, expected, |x, y| {
            self.frame.read_vram(x.into(), y.into()).map_err(|_| "双窗显存读回")
        }, |rgb| self.frame.packed(rgb))
    }

    // 参考图不使用合成器的层序、脏区或快照。拒绝时分别检查旧显存和新目标。
    fn check_pixels(&self, stage: &str, expected: &[(Rect, u32)],
                    read: impl Fn(u16, u16) -> Result<u32, &'static str>,
                    pack: impl Fn(u32) -> u32) -> Check {
        for y in 0..H {
            for x in 0..W {
                let mut color = BG;
                for &(r, rgb) in expected {
                    let dx = x.wrapping_sub(r.origin.x.0);
                    let dy = y.wrapping_sub(r.origin.y.0);
                    if dx < r.w.0 && dy < r.h.0 {
                        color = if dy == 127 && (101..133).contains(&dx) { 0xffffff } else { rgb };
                    }
                }
                let got = read(x, y)?;
                if got != pack(color) {
                    crate::log_fatal!("{}: {} mismatch ({},{}) got={:#x} expected={:#x}",
                        self.tag, stage, x, y, got, pack(color));
                    return Err("双窗逐像素对账");
                }
            }
        }
        Ok(())
    }

    fn record(&self, stage: &str, rects: usize) -> Check {
        crate::log_info!("{}: frame={} rects={} focus={:?} grab={:?} pixels=208000",
            self.tag, stage, rects, self.router.on_key().id(), self.router.pointer_grab());
        // 给独立 QMP 取证留出窗口。只影响选开本试验的配置。
        let budget = crate::clock::hz().ok_or("双窗时钟")? * 2 / 5;
        let start = crate::tsc::now();
        while crate::tsc::now().wrapping_sub(start) < budget {
            core::hint::spin_loop();
        }
        Ok(())
    }

    fn show(&mut self, stage: &str, frames: &[XrgbFrame<'_>], expected: &[(Rect, u32)]) -> Check {
        let rects = self.present_checked(stage, frames, expected)?;
        self.record(stage, rects)
    }

    fn interact(&mut self, left: Snapshot, right: &Snapshot) -> Check {
        let a = Some(left.handle as usize);
        let b = Some(right.handle as usize);
        let down = self.router.on_button(self.hit(30, 30), true);
        self.router.set_focus(down.id());
        let old = self.comp.find(left.handle).ok_or("双窗置顶句柄")?;
        if down.id() != a || self.router.on_key().id() != a || self.router.pointer_grab() != a
            || !self.comp.raise(old) || self.comp.find(right.handle) != Some(old)
            || self.hit(180, 80) != a {
            return Err("双窗切焦或置顶");
        }
        self.show("raise", &[left.view(false), right.view(false)], &[(B, BLUE), (A, RED)])?;

        // 移动和抬起各选一个只命中 B 的点，二者均须送 A。抬起后移动应立即送 B。
        let over = self.hit(300, 90);
        let route = self.router.on_pointer_move(over);
        let id = route.id().and_then(|h| self.comp.find(h as u64)).ok_or("双窗拖动句柄")?;
        if over != b || route != down || !self.comp.move_window(id, MOVED)
            || self.hit(180, 80) != b || self.hit(300, 90) != a
            || self.router.on_button(self.hit(180, 80), false) != down
            || self.router.pointer_grab().is_some() || self.router.on_key().id() != a
            || self.router.on_pointer_move(self.hit(180, 80)).id() != b {
            return Err("双窗拖动抓取或抬起");
        }
        self.show("drag", &[left.view(false), right.view(false)], &[(B, BLUE), (MOVED, RED)])?;
        left.close(&mut self.comp)?;
        let revealed = self.hit(300, 90);
        self.router.set_focus(revealed);
        if revealed != b || self.router.on_key().id() != b || self.router.on_pointer_move(revealed).id() != b {
            return Err("关闭 A 后焦点未归 B");
        }
        Ok(())
    }
}

fn replay(d: &mut Desktop, job: u16, hj: &Grant, service: &mm::AspaceHandle,
          a_maps: &mut [Blocks; 2], b_maps: &mut [Blocks; 2]) -> Check {
    connected(hj, service, LEFT + 2 * SPAN, b_maps, |b| {
        counts(job, service, 1)?;
        // 只保留 B 的私有快照跨过 A 清退。先开 A 后开 B，初始层序与宿主一致。
        let right = connected(hj, service, LEFT, a_maps, |a| {
            counts(job, service, 2)?;
            if a.client.pid == b.client.pid || a.client.slot == b.client.slot {
                return Err("双窗客户进程不独立");
            }
            crate::log_info!("aui-pair: A={:#x} B={:#x} Job=306 service=300",
                a.client.connection(), b.client.connection());
            let mut left = Snapshot::open(&mut d.comp, A, a)?;
            let mut right = Snapshot::open(&mut d.comp, B, b)?;
            if left.draw(b, RED) != Err("双窗跨连接提交") {
                return Err("B 可写 A 的窗口");
            }
            let a1 = left.draw(a, RED)?;
            let b1 = right.draw(b, BLUE)?;
            d.router.set_focus(d.hit(180, 80));
            if d.router.on_key().id() != Some(right.handle as usize) {
                return Err("双窗初始焦点");
            }
            d.show("overlap", &[left.view(true), right.view(true)], &[(A, RED), (B, BLUE)])?;
            if a.confirm(a1)?.is_some() || b.confirm(b1)?.is_some() {
                return Err("双窗首帧误退");
            }
            let a2 = left.draw(a, GOLD)?;
            d.show("hold", &[left.view(true), right.view(false)], &[(A, GOLD), (B, BLUE)])?;
            if a.confirm(a2)? != Some(a1) { return Err("双窗退役 A1"); }
            a.blocked(RED, GOLD)?;
            let b2 = right.draw(b, GREEN)?;
            d.show("update", &[left.view(false), right.view(true)], &[(A, GOLD), (B, GREEN)])?;
            if b.confirm(b2)? != Some(b1) { return Err("双窗退役 B1"); }
            b.release(b1)?;
            a.blocked(RED, GOLD)?;
            let b3 = right.draw(b, BLUE)?;
            a.release(a1)?;
            let a3 = left.draw(a, RED)?;
            d.show("resume", &[left.view(true), right.view(true)], &[(A, RED), (B, BLUE)])?;
            if a.confirm(a3)? != Some(a2) || b.confirm(b3)? != Some(b2) {
                return Err("双窗恢复后退役帧");
            }
            a.release(a2)?;
            b.release(b2)?;
            d.interact(left, &right)?;
            Ok(right)
        })?;
        counts(job, service, 1)?;
        d.show("close-a", &[right.view(false)], &[(B, BLUE)])?;
        right.close(&mut d.comp)?;
        let hit = d.hit(300, 90);
        d.router.set_focus(hit);
        if !d.comp.is_empty() || d.router.on_key() != Route::Nowhere
            || d.router.on_pointer_move(hit) != Route::Nowhere || d.router.pointer_grab().is_some() {
            return Err("关窗后仍有路由");
        }
        Ok(())
    })?;
    counts(job, service, 0)?;
    d.show("close-b", &[], &[])
}

// 每窗两块 KBuf，物理帧数按分配器的容量取整。与 Job 和服务映射分开核对。
fn snapshots(base: usize, windows: usize) -> Result<usize, &'static str> {
    let live = crate::resource::live_of(mm::MOD_TEST).checked_sub(base).ok_or("快照页账低于基线")?;
    if live != windows * 2 * (SPAN as usize / mm::PAGE).next_power_of_two() {
        return Err("双窗快照页账");
    }
    Ok(live)
}

// 每轮单独构造和销毁桌面，原八帧仍从句柄 1、2 和全屏损伤开始。
#[inline(never)]
fn with_desktop(tag: &'static str, run: impl FnOnce(&mut Desktop) -> Check) -> Check {
    let owner = sched::current_identity().ok_or("双窗显示持有者")?;
    let frame = Frame::output().map_err(|_| "双窗输出")?;
    let (w, h, _) = frame.geom();
    if w < W.into() || h < H.into() { return Err("双窗显示空间不足"); }
    let mut d = Desktop { comp: Compositor::new((BG << 8) | 255), target: Target::new()?,
        tag, frame, router: Router::new(), owner };
    d.comp.add_damage(Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(W), h: Px(H) });
    submit::acquire(owner.0, owner.1).map_err(|_| "双窗申请显示权")?;
    let result = run(&mut d);
    submit::release(owner.0, owner.1).map_err(|_| "双窗归还显示权")?;
    result
}

pub(super) fn exercise(job: u16, hj: &Grant, service: &mm::AspaceHandle,
                       a_maps: &mut [Blocks; 2], b_maps: &mut [Blocks; 2]) -> Check {
    let resources = || (surface::surface_count(), mm::aspace_count(), mm::free_frames(),
                        crate::capability::handle::live(), crate::vmo::vmo_count());
    let before = resources();
    with_desktop("aui-abort", |d| abort::replay(d, job, hj, service, a_maps, b_maps))?;
    counts(job, service, 0)?;
    if resources() != before {
        return Err("中断回放资源未清退");
    }
    crate::log_info!("aui-abort: done Job=0 service=0");
    with_desktop("aui-loss", |d| loss::replay(d, job, hj, service, a_maps, b_maps))?;
    counts(job, service, 0)?;
    if resources() != before {
        return Err("丢失回执回放资源未清退");
    }
    crate::log_info!("aui-loss: done pending=0 Job=0 service=0 snapshots=0");
    with_desktop("aui-retry", |d| retry::replay(d, job, hj, service, a_maps, b_maps))?;
    counts(job, service, 0)?;
    if resources() != before || submit::gfx_owns_display() {
        return Err("拒绝提交后未清退目标或归还显示权");
    }
    crate::log_info!("aui-retry: done Job=0 service=0 snapshots=0 owner=none");
    with_desktop("aui-pair", |d| replay(d, job, hj, service, a_maps, b_maps))
}
