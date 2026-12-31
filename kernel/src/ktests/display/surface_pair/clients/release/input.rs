//! 独占式 P2 交互入口。两名 Ring 3 客户只能写自己的双缓冲。
//! 内核代行窗口服务。每次只处理一个输入，完成前不改合成目标，也不发确认或释放。
#![forbid(unsafe_code)]

use super::super::create_process;
use super::{
    apic, counts, handle, mm, proc, sched, with_job, Attempt, Blocks, Channel, Check, Client,
    Grant, Image, Op, Ticket, CHARGE, LEFT, RIGHT_CREATE, SPAN,
};
use crate::display::{frame::{DesktopPresenter, Frame}, submit, surface};
use crate::{kbd, mouse};
use aui_compositor::{Compositor, DirtyRect, PresentError, Presenter, XrgbFrame};
use aui_core::{Point, Px, Rect};
use aui_input::Router;

mod paint;

const COLORS: [[u32; 2]; 2] = [[0xce343a, 0xeebe42], [0x113fd7, 0x11954a]];

fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect { origin: Point { x: Px(x), y: Px(y) }, w: Px(w), h: Px(h) }
}

// 正常关窗在露出区提交完成后回收。异常清退不发送任何成功回执。
// 字段析构顺序保证先撤服务映射，再销毁共享表面。设备只读取自己的扫描缓冲。
struct App {
    handle: usize,
    channel: Channel<Client>,
    queued: Option<Ticket>,
    pixels: mm::KBuf,
    _maps: [Blocks; 2],
    _images: [Image; 2],
}

impl App {
    fn open(job: &Grant, service: &mm::AspaceHandle, index: usize, handle: usize)
        -> Result<Self, &'static str>
    {
        let base = LEFT + 2 * index as u64 * SPAN;
        let images = [Image::new()?, Image::new()?];
        let mut maps = [Blocks::new(), Blocks::new()];
        for (i, image) in images.iter().enumerate() {
            maps[i].try_reserve_exact(super::super::super::BLOCKS).map_err(|_| "交互映射暂存")?;
            image.map(service, base + i as u64 * SPAN, false, &mut maps[i])?;
        }
        let pixels = mm::KBuf::new(SPAN as usize, mm::MOD_TEST).map_err(|_| "交互快照")?;
        let mut client = create_process(job)?;
        if let Err(reason) = client.start_mapped(job.1, &images[0], Attempt::Run, Some(&images[1])) {
            client.reap()?;
            return Err(reason);
        }
        let channel = Channel {
            client, service: service.slot(), base, request: 0, current: None, epoch: 0,
        };
        Ok(Self { handle, channel, queued: None, pixels, _maps: maps, _images: images })
    }

    fn draw(&mut self, index: usize) -> Check {
        if self.queued.is_some() { return Err("交互重画排队槽"); }
        let slot = self.channel.current.map_or(0, |t| 1 - t.slot as usize);
        let ticket = self.channel.draw(COLORS[index][slot])?;
        let base = self.channel.base + u64::from(ticket.slot) * SPAN;
        for (i, page) in self.pixels.as_mut_slice().chunks_exact_mut(mm::PAGE).enumerate() {
            if !mm::read_user_page(Some(self.channel.service), base + (i * mm::PAGE) as u64, page) {
                return Err("交互快照读页");
            }
        }
        self.queued = Some(ticket);
        Ok(())
    }

    fn verify_pending(&mut self) -> Check {
        if let (Some(old), Some(new)) = (self.channel.current, self.queued) {
            self.channel.reject(old, "在途旧帧被释放")?;
            self.channel.reject(new, "在途新帧被释放")?;
            if self.channel.send(Op::Draw, None, 0xddeeff)? {
                return Err("设备完成前允许重画");
            }
            let (first, second) = if old.slot == 0 { (old, new) } else { (new, old) };
            self.channel.check_slots(first, second)?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Check {
        if let Some(ticket) = self.queued.take() {
            if let Some(old) = self.channel.confirm(ticket)? {
                self.channel.release(old)?;
            }
        }
        Ok(())
    }

    fn stop(mut self, normal: bool) -> Check {
        let exit = if normal { self.channel.send(Op::Exit, None, 0) } else { Ok(false) };
        let code = self.channel.client.reap()?;
        if normal && (!exit? || code != 0) { return Err("交互客户退出"); }
        Ok(())
    }
}

type Apps = [Option<App>; 2];

// 保留合成器的同步整批语义。Ok(true) 只表示设备接收，poll 成功也可能仍有在途命令。
// 最后一条 FLUSH 完成后才返回矩形数。驱动负责逐命令超时，失败时不重投或改走别的后端。
struct Batch<'a, 'f> {
    frame: &'f Frame,
    output: &'a mut Option<DesktopPresenter<'f>>,
    apps: &'a mut Apps,
    number: u64,
    failure: Option<&'static str>,
}

impl Batch<'_, '_> {
    fn send(&mut self) -> Check {
        if let Some(output) = self.output {
            if output.pending() || !output.present(true).map_err(|_| "交互设备提交失败")? {
                return Err("交互设备未接收");
            }
        } else {
            self.frame.present_checked().map_err(|_| "交互首帧失败")?;
        }
        let pending = self.output.as_ref().is_some_and(DesktopPresenter::pending);
        crate::log_info!("aui-input: accepted={} pending={}", self.number, u8::from(pending));
        if pending {
            for app in self.apps.iter_mut().flatten() { app.verify_pending()?; }
            #[cfg(feature = "gpu-async")]
            if let Some(output) = self.output {
                apic::with_interrupts(|| -> Check {
                    while output.pending() {
                        output.poll().map_err(|_| "交互换帧未完成")?;
                        core::hint::spin_loop();
                    }
                    Ok(())
                })?;
            }
        }
        if self.output.as_ref().is_some_and(DesktopPresenter::pending) {
            return Err("交互输出仍在途");
        }
        Ok(())
    }
}

impl Presenter for Batch<'_, '_> {
    fn present(&mut self, rects: &[DirtyRect]) -> Result<usize, PresentError> {
        if let Err(e) = self.send() {
            self.failure = Some(e);
            return Err(PresentError::Io);
        }
        Ok(rects.len())
    }
}

struct Desk {
    comp: Compositor,
    router: Router,
    apps: Apps,
    size: (u16, u16),
    pos: (u16, u16),
    pressed: bool,
    anchor: Option<(u16, u16)>,
    number: u64,
}

impl Desk {
    fn hit(&self) -> Option<usize> {
        let id = self.comp.hit_test(Point { x: Px(self.pos.0), y: Px(self.pos.1) })?;
        self.comp.handle(id).map(|h| h as usize)
    }

    fn focus(&mut self, focus: Option<usize>) -> Check {
        self.router.set_focus(focus);
        for (i, app) in self.apps.iter_mut().enumerate() {
            let Some(app) = app else { continue };
            if let Some(id) = self.comp.find(app.handle as u64) {
                let r = self.comp.window_rect(id).ok_or("交互标题栏")?;
                self.comp.add_damage(Rect { h: Px(28), ..r });
                paint::title(app.pixels.as_mut_slice(), i, focus == Some(app.handle));
            }
        }
        Ok(())
    }

    fn show<'f>(&mut self, frame: &'f Frame, output: &mut Option<DesktopPresenter<'f>>,
                event: &str, hit: Option<usize>, route: Option<usize>) -> Check {
        let owner = sched::current_identity().ok_or("交互显示持有者")?;
        if !submit::owns_display(owner) { return Err("交互显示权丢失"); }
        let mut views = [XrgbFrame { handle: 0, pixels: &[], changed: false }; 2];
        let mut n = 0;
        for app in self.apps.iter().flatten() {
            let handle = app.handle as u64;
            if self.comp.find(handle).is_some() {
                views[n] = XrgbFrame { handle, pixels: app.pixels.as_slice(), changed: app.queued.is_some() };
                n += 1;
            }
        }
        paint::scene(frame, self.size, self.pos, &mut self.comp, &views[..n])?;
        self.number += 1;
        let mut batch = Batch { frame, output, apps: &mut self.apps, number: self.number, failure: None };
        let result = self.comp.present(&mut batch);
        if let Some(reason) = batch.failure { return Err(reason); }
        if !result.ok || result.rects == 0 || !self.comp.pending_present().is_empty() {
            return Err("交互整批未完成");
        }
        for app in &mut self.apps {
            if app.as_ref().is_some_and(|a| self.comp.find(a.handle as u64).is_none()) {
                app.take().ok_or("交互关窗")?.stop(true)?;
            } else if let Some(app) = app {
                app.finish()?;
            }
        }
        if output.is_none() {
            *output = Some(DesktopPresenter::new(frame).map_err(|_| "交互输出初始化")?);
        }
        let sequence = |i: usize| self.apps[i].as_ref().and_then(|a| a.channel.current).map_or(0, |t| t.sequence);
        crate::log_info!("aui-input: frame={} event={} x={} y={} hit={} route={} focus={} grab={} A={} B={}",
            self.number, event, self.pos.0, self.pos.1, hit.unwrap_or(0), route.unwrap_or(0),
            self.router.focus().unwrap_or(0), self.router.pointer_grab().unwrap_or(0), sequence(0), sequence(1));
        Ok(())
    }

    fn pointer(&mut self, pos: (u16, u16), pressed: bool)
        -> Result<(&'static str, Option<usize>, Option<usize>), &'static str>
    {
        self.comp.add_damage(rect(self.pos.0, self.pos.1, 16, 20));
        self.pos = pos;
        let hit = self.hit();
        let (event, route) = if pressed != self.pressed {
            self.pressed = pressed;
            let route = self.router.on_button(hit, pressed).id();
            self.anchor = None;
            if pressed {
                if let Some(handle) = route {
                    let id = self.comp.find(handle as u64).ok_or("交互按下句柄")?;
                    let origin = self.comp.window_rect(id).ok_or("交互窗口位置")?.origin;
                    if pos.1 - origin.y.0 < 28 {
                        self.anchor = Some((pos.0 - origin.x.0, pos.1 - origin.y.0));
                    }
                    if !self.comp.raise(id) { return Err("交互置顶"); }
                }
                self.focus(route)?;
            }
            (if pressed { "down" } else { "up" }, route)
        } else {
            let route = self.router.on_pointer_move(hit).id();
            if let (Some((dx, dy)), Some(handle)) = (self.anchor, route) {
                let id = self.comp.find(handle as u64).ok_or("交互拖动句柄")?;
                let x = pos.0.saturating_sub(dx).min(self.size.0 - 240);
                let y = pos.1.saturating_sub(dy).clamp(80, self.size.1 - 320);
                if !self.comp.move_window(id, rect(x, y, 240, 320)) { return Err("交互移窗"); }
                ("drag", route)
            } else {
                ("move", route)
            }
        };
        Ok((event, hit, route))
    }

    fn key(&mut self, key: u8, handle: usize) -> Result<&'static str, &'static str> {
        let i = self.apps.iter().position(|a| a.as_ref().is_some_and(|a| a.handle == handle))
            .ok_or("交互失效焦点")?;
        if key == b' ' {
            self.apps[i].as_mut().ok_or("交互重画句柄")?.draw(i)?;
            self.focus(Some(handle))?;
            return Ok("paint");
        }
        let id = self.comp.find(handle as u64).ok_or("交互关闭句柄")?;
        if !self.comp.close_window(id) { return Err("交互关闭失败"); }
        self.router.release_grab();
        self.anchor = None;
        self.router.on_pointer_move(self.hit());
        let next = self.apps.iter().flatten().find(|a| a.handle != handle).map(|a| a.handle);
        self.focus(next)?;
        Ok("close")
    }

    fn run(&mut self, frame: &Frame, job: u16, hj: &Grant, service: &mm::AspaceHandle) -> Check {
        let (cx, cy) = (self.size.0 / 2, self.size.1 / 2);
        for (i, (x, y)) in [(cx - 180, cy - 170), (cx - 60, cy - 140)].into_iter().enumerate() {
            let id = self.comp.add_window(rect(x, y, 240, 320)).ok_or("交互开窗")?;
            let handle = self.comp.handle(id).ok_or("交互句柄")? as usize;
            self.apps[i] = Some(App::open(hj, service, i, handle)?);
            self.apps[i].as_mut().ok_or("交互客户")?.draw(i)?;
        }
        counts(job, service, 2)?;
        self.focus(self.hit())?;
        self.comp.add_damage(rect(0, 0, self.size.0, self.size.1));
        let mut output = None;
        self.show(frame, &mut output, "ready", self.hit(), None)?;
        loop {
            apic::with_interrupts(|| crate::tsc::spin(200_000));
            let clamp = |(x, y): (i32, i32)| {
                (x.clamp(0, i32::from(self.size.0) - 1) as u16, y.clamp(0, i32::from(self.size.1) - 1) as u16)
            };
            // 点击槽保留按下位置。即使本拍已松开，也先按下，下一拍再按当前位置处理。
            let pos = clamp(mouse::pos());
            let left = mouse::buttons() & 1 != 0;
            let input = if !self.pressed && mouse::has_click() {
                let down = mouse::take_click().ok_or("交互按下事件")?;
                Some(self.pointer(clamp(down), true)?)
            } else if pos != self.pos || left != self.pressed {
                // 抬起包也可能带位移。保留最后一次拖动，再交付抬起。
                Some(self.pointer(pos, left || (pos != self.pos && self.pressed))?)
            } else if let Some(key) = kbd::read_char() {
                if key == 27 { return Ok(()); }
                match (key, self.router.on_key().id()) {
                    (b' ' | b'x' | b'X', Some(h)) => {
                        let hit = self.hit();
                        Some((self.key(key, h)?, hit, Some(h)))
                    }
                    _ => None,
                }
            } else { None };
            if let Some((event, hit, route)) = input {
                self.show(frame, &mut output, event, hit, route)?;
                counts(job, service, self.comp.len() as u32)?;
            }
        }
    }
}

pub(crate) fn interactive() -> Check {
    if !kbd::enabled() || !mouse::enabled() || crate::clock::current().is_none() {
        return Err("交互需要 PS/2 键鼠和时钟");
    }
    if (LEFT..LEFT + 4 * SPAN).step_by(mm::PAGE).any(|va| mm::reserved_span(va).is_some()) {
        return Err("交互映射地址冲突");
    }
    sched::user::ensure_trampoline().ok_or("交互跳板")?;
    sched::start_workers();
    kbd::set_ui_capture(false);
    kbd::set_shortcut_capture(false);
    let owner = sched::current_identity().ok_or("交互父任务")?;
    let mut frame = Frame::output().map_err(|_| "交互显示输出")?;
    let (w, h, _) = frame.geom();
    if w < 520 || h < 500 || !frame.enable_double_buffer() { return Err("交互画布尺寸"); }
    let size = (w as u16, h as u16);
    let baseline = || (surface::surface_count(), mm::aspace_count(), handle::live(),
        proc::proc_residual().0, proc::job_residual().0, crate::vmo::vmo_count(),
        crate::resource::live_of(mm::MOD_TEST), sched::owned_of(owner.0));
    let before = baseline();
    submit::acquire(owner.0, owner.1).map_err(|_| "交互获取显示权")?;
    let result = with_job(2 * CHARGE, |job| {
        let gen = proc::job_gen(job).ok_or("交互 Job 世代")?;
        let hj = Grant(handle::grant_job(owner, job, gen, RIGHT_CREATE).map_err(|_| "交互 Job 授权")?, owner);
        let service = mm::aspace_new().ok_or("交互服务页表")?;
        let mut desk = Desk {
            comp: Compositor::new(0x172330ff), router: Router::new(), apps: [None, None],
            size, pos: (size.0 / 2, size.1 / 2), pressed: false, anchor: None, number: 0,
        };
        let result = desk.run(&frame, job, &hj, &service);
        // 一个客户清退失败也必须尝试回收另一个。
        let mut cleanup = Ok(());
        for app in desk.apps.into_iter().flatten() {
            cleanup = cleanup.and(app.stop(result.is_ok()));
        }
        cleanup?;
        counts(job, &service, 0)?;
        result
    });
    submit::release(owner.0, owner.1).map_err(|_| "交互归还显示权")?;
    result?;
    if submit::gfx_owns_display() || baseline() != before { return Err("交互清退资源不符"); }
    crate::log_info!("aui-input: done Job=0 service=0 owner=none");
    Ok(())
}
