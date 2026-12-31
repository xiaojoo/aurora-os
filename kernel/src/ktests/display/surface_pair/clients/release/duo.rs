//! 双窗的合成和 95 号调用均在第三个 Ring 3 进程。父任务只发屏障、
//! 转送票据和验图。依次验证显式重连两名客户、原客户存活只重启服务。

use super::super::{service, with_limits, Owner};
use super::{
    with_process, Attempt, Check, Client, Grant, Image, Op, Ticket, Window, BACK, CHARGE, LEFT,
    PAGE, PAGES, SPAN, STACK,
};
use crate::capability::handle::{self, RIGHT_CREATE};
use crate::display::{frame::Frame, submit};
use crate::ktests::common::{call, frame0};
use crate::{mm, proc, sched, user};

const SERVICE: u64 = 3 + 5 * PAGES as u64;
const TOTAL: u64 = SERVICE + 2 * CHARGE;
const B: u64 = LEFT + 2 * SPAN;
const _: () = assert!(SPAN == 307200 && B + 2 * SPAN <= mm::USER_VA_TOP);
type Colors = [u32; 2];
type Batch = [Ticket; 2];
const LIVE: Colors = [0xce343a, 0x113fd7];
const PENDING: Colors = [0xeebe42, 0x11954a];
const FIRST: Colors = [0x11954a, 0xeebe42];
const SECOND: Colors = [0x113fd7, 0xce343a];
const FOURTH: Colors = [0x405060, 0x7090ab];

// 单窗控制区另用 +2/+3 传入 A/B 槽号，+16/+48 各自的槽 0。+24 是独立目标。
// 1 取得显示权，2 合成完等待，3 提交完等待，可再走 2 或转 4 归还、5 退出。
// 每行 240 像素，B 置于 (80,80)，裁到目标可见的 160×240。只用启动表中的输出句柄。
#[rustfmt::skip]
const PROGRAM: &[u8] = &[
    0x48, 0x8d, 0x9f, 0, 0xf0, 0xff, 0xff, // lea rbx,[rdi-4096]
    0x4c, 0x8b, 0x67, 32,                   // mov r12,[rdi+32]
    0xb8, user::SYS_DISPLAY_ACQUIRE as u8, 0, 0, 0, 0xcd, 0x80,
    0xe8, 0x8b, 0, 0, 0,                   // call ack
    0x0f, 0xb6, 0x73, 2,                   // compose: movzx esi,byte [rbx+2]
    0x69, 0xf6, 0, 0xb0, 4, 0,             // imul esi,esi,307200
    0x48, 0x03, 0x73, 16,                  // add rsi,[rbx+16]
    0x48, 0x8b, 0x7b, 24,                  // mov rdi,[rbx+24]
    0xb9, 0, 0x2c, 1, 0, 0xf3, 0xa5,       // mov ecx,76800 / rep movsd
    0x0f, 0xb6, 0x73, 3,                   // movzx esi,byte [rbx+3]
    0x69, 0xf6, 0, 0xb0, 4, 0,
    0x48, 0x03, 0x73, 48,                  // add rsi,[rbx+48]
    0x48, 0x8b, 0x7b, 24,
    0x48, 0x81, 0xc7, 0x40, 0x2d, 1, 0,    // add rdi,(80*240+80)*4
    0xba, 240, 0, 0, 0,                    // mov edx,240
    0xb9, 160, 0, 0, 0, 0xf3, 0xa5,        // row: mov ecx,160 / rep movsd
    0x48, 0x81, 0xc6, 0x40, 1, 0, 0,       // add rsi,320
    0x48, 0x81, 0xc7, 0x40, 1, 0, 0,       // add rdi,320
    0xff, 0xca, 0x75, 0xe7,                // dec edx / jnz row
    0x31, 0xc0, 0xe8, 0x34, 0, 0, 0,      // xor eax,eax / call ack
    0x4c, 0x89, 0xe7,                      // mov rdi,r12
    0x48, 0x8d, 0x73, 32,                  // lea rsi,[rbx+32]
    0xba, 1, 0, 0, 0,                      // mov edx,1
    0xb8, user::SYS_DISPLAY_PRESENT as u8, 0, 0, 0, 0xcd, 0x80,
    0xe8, 0x1c, 0, 0, 0,                  // call ack
    0x80, 0x3b, 2, 0x74, 0x8c,             // cmp byte [rbx],2 / je compose
    0xb8, user::SYS_DISPLAY_RELEASE as u8, 0, 0, 0, 0xcd, 0x80,
    0xe8, 0x0b, 0, 0, 0,
    0x31, 0xff, 0xb8, user::SYS_EXIT as u8, 0, 0, 0, 0xcd, 0x80, 0x0f, 0x0b,
    0x48, 0x89, 0x43, 8,                   // ack: mov [rbx+8],rax
    0x8a, 0x03, 0x88, 0x43, 1,             // mov al,[rbx] / mov [rbx+1],al
    0xf3, 0x90, 0x3a, 0x03, 0x74, 0xfa, 0xc3, // pause / cmp al,[rbx] / je / ret
];

pub(in super::super) fn prepare(control: &mut [u8]) -> &'static [u8] {
    control[16..24].copy_from_slice(&LEFT.to_le_bytes());
    control[48..56].copy_from_slice(&B.to_le_bytes());
    PROGRAM
}

fn pixel(x: u64, y: u64, [a, b]: Colors) -> u32 {
    if x < 80 || y < 80 {
        a
    } else if y == 207 && (181..213).contains(&x) {
        0xffffff
    } else {
        b
    }
}

// 分别验服务私有目标和显存，待提交阶段二者应当不同。
fn compose(server: &Client, tickets: Batch, colors: Colors) -> Check {
    let slots = tickets.map(|t| t.slot as u8);
    if tickets.iter().any(|t| t.slot > 1)
        || user::copy_to_user_in(server.slot, STACK + 2, &slots) != Ok(2)
    {
        return Err("双窗服务选择源槽");
    }
    service::step(server, 2, 0)?;
    let mut row = [0; 960];
    for y in 0..320 {
        if user::copy_from_user_in(server.slot, BACK + y * 960, &mut row) != Ok(row.len())
            || row
                .chunks_exact(4)
                .enumerate()
                .any(|(x, p)| p != pixel(x as u64, y, colors).to_le_bytes())
        {
            return Err("双窗服务目标合成错误");
        }
    }
    Ok(())
}

struct Output {
    before: (u8, u64),
    stay: bool,
}

impl Output {
    fn tag(&self) -> &'static str {
        if self.stay {
            "stay"
        } else {
            "duo"
        }
    }

    fn count(&self, n: u8) -> Check {
        let (count, bytes) = self.before;
        if submit::counters()
            != (
                count.wrapping_add(n),
                bytes.wrapping_add(u64::from(n) * SPAN),
            )
        {
            return Err("双窗服务提交次数或字节");
        }
        Ok(())
    }

    fn frame(&self, stage: &str, colors: Colors, n: u8) -> Check {
        self.count(n)?;
        let f = Frame::output().map_err(|_| "双窗服务显示输出")?;
        for y in 0..320 {
            for x in 0..240 {
                if f.read_vram(x, y).ok() != Some(f.packed(pixel(x, y, colors))) {
                    return Err("双窗服务显存像素");
                }
            }
        }
        crate::log_info!(
            "aui-{}: frame={}-{} a={:06x} b={:06x} presents={} bytes={}",
            self.tag(),
            self.tag(),
            stage,
            colors[0],
            colors[1],
            n,
            u64::from(n) * SPAN
        );
        let budget = crate::clock::hz().ok_or("双窗服务时钟")? * 2 / 5;
        let start = crate::tsc::now();
        while crate::tsc::now().wrapping_sub(start) < budget {
            core::hint::spin_loop();
        }
        Ok(())
    }
}

struct Interrupted {
    service: u64,
    current: Batch,
    pending: Batch,
}

fn draw(windows: &mut [Window<'_>; 2], colors: Colors) -> Result<Batch, &'static str> {
    Ok([windows[0].draw(colors[0])?, windows[1].draw(colors[1])?])
}

// 重建客户时仅客户代次不同，保留客户时仅服务代次不同。
// 紧接着发送相同槽号、相同序号的真回执，防止一律拒绝也能通过。
fn confirm(windows: &mut [Window<'_>; 2], fresh: Batch, stale: Option<Batch>) -> Check {
    for (i, window) in windows.iter_mut().enumerate() {
        if let Some(old) = stale {
            let (prev, next) = (old[i], fresh[i]);
            let changed = if window.epoch == 0 {
                prev.epoch == 0
                    && prev.connection != next.connection
                    && prev.connection as u32 == next.connection as u32
            } else {
                prev.connection == next.connection && prev.epoch != 0 && prev.epoch < next.epoch
            };
            if !changed || prev.slot != next.slot || prev.sequence != next.sequence {
                return Err("双窗重连未复用原 PID 和槽序号");
            }
            if window.send(Op::Confirm, Some(old[i]), 0)? {
                return Err(if i == 0 {
                    "双窗 A 旧确认被接受"
                } else {
                    "双窗 B 旧确认被接受"
                });
            }
        }
        let before = window.current;
        if window.confirm(fresh[i])? != before {
            return Err("双窗确认未退役原票据");
        }
    }
    Ok(())
}

fn interrupt(
    windows: &mut [Window<'_>; 2],
    server: &Client,
    output: &Output,
) -> Result<Interrupted, &'static str> {
    let current = draw(windows, LIVE)?;
    compose(server, current, LIVE)?;
    service::step(server, 3, SPAN)?;
    output.frame("live", LIVE, 1)?;
    confirm(windows, current, None)?;
    let pending = draw(windows, PENDING)?;
    compose(server, pending, PENDING)?;
    output.frame("pending", LIVE, 1)?;
    if call(
        &mut frame0(),
        user::SYS_PROCESS_KILL,
        server.process.0,
        0,
        0,
    ) != 1
        || !proc::proc_is_terminated(server.pid)
        || proc::proc_exit_code(server.pid) != 137
        || submit::gfx_owns_display()
        || mm::aspace_mapped_pages(server.slot) != Some(0)
    {
        return Err("双窗服务待提交中断未清退");
    }
    Ok(Interrupted {
        service: server.connection(),
        current,
        pending,
    })
}

// 父任务仅在 83 号之后授权。客户程序比较旧代次并清空两个槽及提交、确认序号。
// 旧服务已无映射，新服务停在合成前，期间四张表面始终归原客户所有。
fn bind(window: &mut Window<'_>, expected: Ticket, next: u32) -> Check {
    if !window.send(Op::Rebind, Some(expected), next)? {
        return Err("存活客户拒绝新服务");
    }
    let mut state = [0; 20];
    if user::copy_from_user_in(window.client.slot, STACK + 40, &mut state) != Ok(state.len())
        || state[..16] != [0; 16]
        || state[16..] != next.to_le_bytes()
    {
        return Err("存活客户换代后槽未回收");
    }
    window.epoch = next;
    window.current = None;
    Ok(())
}

fn rebind(windows: &mut [Window<'_>; 2], old: &Interrupted, next: u32) -> Check {
    let before = (old.service >> 32) as u32;
    for (i, window) in windows.iter_mut().enumerate() {
        let ticket = old.current[i];
        if window.current != Some(ticket)
            || ticket.epoch != before
            || old.pending[i].epoch != before
            || next <= before
        {
            return Err("存活客户原连接或服务代次");
        }
        if window.send(Op::Rebind, Some(ticket), before)? {
            return Err("存活客户未拒绝同代绑定");
        }
        window.check_slots(ticket, old.pending[i])?;
        window.blocked(LIVE[i], PENDING[i])?;
        bind(window, ticket, next)?;
        // 故意给更大的目标代次，必须靠旧代次不符拒绝，不能只比较新值。
        let later = next.checked_add(1).ok_or("服务代次耗尽")?;
        if window.send(Op::Rebind, Some(ticket), later)? {
            return Err("存活客户接受过期换代");
        }
    }
    crate::log_info!(
        "aui-stay: rebound old={} new={} slots=0,0,0,0 stale=2",
        before,
        next
    );
    Ok(())
}

fn resume(
    windows: &mut [Window<'_>; 2],
    server: &Client,
    output: &Output,
    old: &Interrupted,
) -> Check {
    if old.service == server.connection() || old.service as u32 != u32::from(server.pid) {
        return Err("双窗服务重启未同 PID 换代");
    }
    output.frame("resume", LIVE, 1)?;
    if output.stay {
        rebind(windows, old, server.generation)?;
    }
    let first = draw(windows, FIRST)?;
    compose(server, first, FIRST)?;
    service::step(server, 3, SPAN)?;
    output.frame("first", FIRST, 2)?;
    confirm(windows, first, Some(old.current))?;
    let second = draw(windows, SECOND)?;
    compose(server, second, SECOND)?;
    service::step(server, 3, SPAN)?;
    output.frame("second", SECOND, 3)?;
    confirm(windows, second, Some(old.pending))?;
    for (i, window) in windows.iter_mut().enumerate() {
        window.reject(
            old.current[i],
            if i == 0 {
                "双窗 A 旧释放被接受"
            } else {
                "双窗 B 旧释放被接受"
            },
        )?;
        window.check_slots(first[i], second[i])?;
        window.blocked(FIRST[i], SECOND[i])?;
        window.release(first[i])?;
    }
    let third = draw(windows, PENDING)?;
    compose(server, third, PENDING)?;
    service::step(server, 3, SPAN)?;
    output.frame("reuse", PENDING, 4)?;
    confirm(windows, third, None)?;
    for (i, window) in windows.iter_mut().enumerate() {
        window.reject(
            old.pending[i],
            if i == 0 {
                "双窗 A 在途旧释放被接受"
            } else {
                "双窗 B 在途旧释放被接受"
            },
        )?;
        window.check_slots(third[i], second[i])?;
        window.blocked(PENDING[i], SECOND[i])?;
        window.release(second[i])?;
    }
    if output.stay {
        let fourth = draw(windows, FOURTH)?;
        compose(server, fourth, FOURTH)?;
        service::step(server, 3, SPAN)?;
        output.frame("fourth", FOURTH, 5)?;
        confirm(windows, fourth, None)?;
        for (i, window) in windows.iter_mut().enumerate() {
            window.check_slots(third[i], fourth[i])?;
            window.release(third[i])?;
        }
    }
    crate::log_info!(
        "aui-{}: rejected a=confirm1,confirm2,release1,release2 b=confirm1,confirm2,release1,release2",
        output.tag()
    );
    service::step(server, 4, 0)?;
    if submit::gfx_owns_display() {
        return Err("双窗服务主动归还失败");
    }
    service::step(server, 5, 0)
}

fn run_service(
    job: u16,
    hj: &Grant,
    output: &Output,
    windows: &mut [Window<'_>; 2],
    sources: &[Image; 4],
    previous: Option<&Interrupted>,
) -> Result<Option<Interrupted>, &'static str> {
    let target = Image::new()?;
    let mut keep = None;
    let mut owner: Option<Owner> = None;
    let result = with_process(hj, |server| {
        let id = service::launch(
            server,
            hj.1,
            &sources[0],
            &target,
            &[&sources[1], &sources[2], &sources[3]],
        )?;
        owner = Some(id);
        service::step(server, 1, 0)?;
        if !submit::owns_display(id)
            || windows[0].client.slot == windows[1].client.slot
            || windows[0].client.pid == windows[1].client.pid
            || proc::job_used_pages(job) != Some(TOTAL)
            || proc::job_used_procs(job) != Some(3)
            || mm::aspace_mapped_pages(server.slot) != Some(SERVICE as u32)
        {
            return Err("双窗服务显示权或页账");
        }
        for window in windows.iter_mut() {
            let client = window.client;
            if server.pid == client.pid
                || server.slot == client.slot
                || !proc::proc_live(client.pid, client.generation)
                || proc::proc_is_terminated(client.pid)
                || mm::aspace_mapped_pages(client.slot) != Some(CHARGE as u32)
            {
                return Err("双窗客户地址空间或页账");
            }
            window.service = server.slot;
            if output.stay && previous.is_none() {
                let initial = Ticket {
                    connection: client.connection(),
                    epoch: 0,
                    slot: 0,
                    sequence: 0,
                };
                bind(window, initial, server.generation)?;
            }
        }
        let label = if previous.is_some() {
            "restart"
        } else {
            "start"
        };
        crate::log_info!(
            "aui-{}: {} a={} b={} service={} Job={} procs=3",
            output.tag(),
            label,
            windows[0].client.connection(),
            windows[1].client.connection(),
            server.connection(),
            TOTAL
        );
        if let Some(old) = previous {
            resume(windows, server, output, old)?;
        } else {
            keep = Some(interrupt(windows, server, output)?);
        }
        Ok(())
    });
    if let (Err(_), Some(id)) = (&result, owner) {
        if submit::owns_display(id) {
            submit::release(id.0, id.1).map_err(|_| "双窗服务失败清退")?;
        }
    }
    if result? != if previous.is_some() { 0 } else { 137 }
        || submit::gfx_owns_display()
        || proc::job_used_pages(job) != Some(2 * CHARGE)
        || proc::job_used_procs(job) != Some(2)
        || (0..4 * PAGES as u64).any(|i| mm::reserved_span(LEFT + i * PAGE).is_some())
    {
        return Err("双窗服务未退回双客户基线");
    }
    if let Some(old) = &keep {
        for (i, window) in windows.iter_mut().enumerate() {
            window.check_slots(old.current[i], old.pending[i])?;
            window.reject(old.current[i], "中断后提前释放当前帧")?;
            window.reject(old.pending[i], "中断后提前释放排队帧")?;
            // 服务已退出，仅通过客户地址空间核对仍在途的两槽。
            if window.send(Op::Draw, None, 0xddeeff)? {
                return Err("中断后提前复用槽");
            }
            window.check_slots(old.current[i], old.pending[i])?;
            super::check_frame(window.client.slot, super::PIXELS, LIVE[i])?;
            super::check_frame(window.client.slot, BACK, PENDING[i])?;
        }
        output.count(1)?;
        crate::log_info!(
            "aui-{}: killed exit=137 owner=none Job={} procs=2 pending=2",
            output.tag(),
            2 * CHARGE
        );
    } else if output.stay {
        crate::log_info!(
            "aui-stay: released exit=0 owner=none Job={} procs=2",
            2 * CHARGE
        );
    }
    Ok(keep)
}

// 同一批客户进程与源表面只创建一次。两次服务启动之间核对 AS 代次、权限和物理页。
fn views(windows: &[Window<'_>; 2], sources: &[Image; 4]) -> Result<[(u16, u32); 2], &'static str> {
    let mut spaces = [(0, 0); 2];
    for (i, w) in windows.iter().enumerate() {
        let c = w.client;
        spaces[i] = proc::proc_aspace(c.pid, c.generation).ok_or("存活客户丢失地址空间")?;
        if spaces[i].0 != c.slot
            || proc::proc_is_terminated(c.pid)
            || mm::aspace_mapped_pages(c.slot) != Some(CHARGE as u32)
        {
            return Err("存活客户退出或页账变化");
        }
        sources[2 * i].verify_view(c.slot, super::PIXELS, true)?;
        sources[2 * i + 1].verify_view(c.slot, BACK, true)?;
    }
    Ok(spaces)
}

fn generation(
    job: u16,
    hj: &Grant,
    output: &Output,
    previous: Option<&Interrupted>,
) -> Result<Option<Interrupted>, &'static str> {
    let sources = [Image::new()?, Image::new()?, Image::new()?, Image::new()?];
    let mut keep = None;
    let exit_a = with_process(hj, |a| {
        a.start_mapped(hj.1, &sources[0], Attempt::Run, Some(&sources[1]))?;
        let exit_b = with_process(hj, |b| {
            b.start_mapped(hj.1, &sources[2], Attempt::Run, Some(&sources[3]))?;
            let mut windows = [
                Window {
                    client: a,
                    service: 0,
                    base: LEFT,
                    request: 0,
                    current: None,
                    epoch: 0,
                },
                Window {
                    client: b,
                    service: 0,
                    base: B,
                    request: 0,
                    current: None,
                    epoch: 0,
                },
            ];
            let spaces = views(&windows, &sources)?;
            keep = run_service(job, hj, output, &mut windows, &sources, previous)?;
            if output.stay {
                if views(&windows, &sources)? != spaces {
                    return Err("服务中断后客户地址空间改变");
                }
                let old = keep.take().ok_or("存活客户遗失中断票据")?;
                run_service(job, hj, output, &mut windows, &sources, Some(&old))?;
                if views(&windows, &sources)? != spaces {
                    return Err("服务重启后客户地址空间改变");
                }
            }
            for window in &mut windows {
                if !window.send(Op::Exit, None, 0)? {
                    return Err("双窗客户关闭被拒");
                }
            }
            Ok(())
        })?;
        if exit_b != 0 {
            return Err("双窗 B 退出码");
        }
        Ok(())
    })?;
    if exit_a != 0 || proc::job_used_pages(job) != Some(0) || proc::job_used_procs(job) != Some(0) {
        return Err("双窗服务连接残留");
    }
    output.count(if output.stay {
        5
    } else if previous.is_none() {
        1
    } else {
        4
    })?;
    Ok(keep)
}

fn replay(stay: bool) -> Check {
    let output = Output {
        before: submit::counters(),
        stay,
    };
    let used = with_limits(3, TOTAL, |job| {
        let parent = sched::current_identity().ok_or("双窗服务父任务")?;
        let gen = proc::job_gen(job).ok_or("双窗服务 Job 世代")?;
        let hj = Grant(
            handle::grant_job(parent, job, gen, RIGHT_CREATE).map_err(|_| "双窗服务 Job 句柄")?,
            parent,
        );
        let old = generation(job, &hj, &output, None)?;
        if !stay {
            let old = old.ok_or("双窗服务遗失中断票据")?;
            generation(job, &hj, &output, Some(&old))?;
        }
        Ok(())
    })?;
    crate::log_info!(
        "aui-{}: done exit=0 owner=none Job={} procs=0",
        output.tag(),
        used
    );
    Ok(())
}

pub(in super::super::super) fn exercise() -> Check {
    replay(false)?;
    replay(true)
}
