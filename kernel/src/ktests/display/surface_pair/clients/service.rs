//! ADR-355 D8：单窗服务在自己的 Ring 3 地址空间取得显示权、复制并提交。
//! 父任务只负责启动、屏障、核验与回收。不把可销毁表面的句柄交给任一子进程。

use super::{
    release::BACK, with_job, with_process, Attempt, Check, Client, Grant, Image, Launch, Owner,
    CHARGE, INFO, PAGE, PAGES, PIXELS, STACK,
};
use crate::arch::x86_64::apic;
use crate::capability::handle::{self, Handle, ObjRef, RIGHT_CREATE, RIGHT_READ, RIGHT_TRANSFER};
use crate::display::{frame::Frame, submit, surface};
use crate::ktests::common::{call, frame0};
use crate::{mm, proc, sched, user, vmo};

const BYTES: u64 = PAGES as u64 * PAGE;
const TOTAL: u64 = 2 * CHARGE + PAGES as u64;
const RED: u32 = 0xce343a;
const BLUE: u32 = 0x113fd7;
const GOLD: u32 = 0xeebe42;
const GREEN: u32 = 0x11954a;
const _: () = assert!(user::SI_OFF_HANDLES + user::SI_DESC_HANDLE == 32 && BYTES == 76800 * 4);

// rdi=StartupInfo。rbx 指向栈底控制区，+0 请求，+1 完成，+2 比较不符，+8 调用返回，
// +16/+24 源和目标地址，+32 单个 DirtyRect，+48 前缀像素数。r12 为移交后的句柄。
// 两代都用 copy → barrier(1) → present → barrier(2) 验证封存后改写。
// 首代每次走 6 → 7 → 8 → 3，第二次停在 3（蓝帧已复制，未提交）被杀。
// 第二代从 2 进入 4 归还显示权。barrier 用当次请求作为应答，不改 rsi/rdi。
#[rustfmt::skip]
pub(super) const PROGRAM: &[u8] = &[
    0x48, 0x8d, 0x9f, 0, 0xf0, 0xff, 0xff, // lea rbx,[rdi-4096]
    0x4c, 0x8b, 0x67, 32,                   // mov r12,[rdi+32]
    0xb8, user::SYS_DISPLAY_ACQUIRE as u8, 0, 0, 0, 0xcd, 0x80,
    0x48, 0x89, 0x43, 8,                    // mov [rbx+8],rax
    0xe8, 0x6e, 0, 0, 0,                    // call copy
    0xe8, 0xad, 0, 0, 0,                    // call barrier (1)
    0xe8, 0x8a, 0, 0, 0,                    // call present
    0xe8, 0xa3, 0, 0, 0,                    // call barrier (2)
    0x80, 0x3b, 4, 0x74, 0x3f,              // cmp byte [rbx],4 / je release
    0xe8, 0x72, 0, 0, 0,                    // split: call pointers
    0x31, 0xc0, 0x48, 0x89, 0x43, 8,        // xor eax,eax / mov [rbx+8],rax
    0x8b, 0x4b, 48, 0xf3, 0xa5,             // mov ecx,[rbx+48] / rep movsd
    0xe8, 0x89, 0, 0, 0,                    // call barrier (6, 等待客户改写)
    0xb9, 0, 0x2c, 1, 0,                    // mov ecx,76800
    0x2b, 0x4b, 48, 0xf3, 0xa5,             // sub ecx,[rbx+48] / rep movsd
    0xe8, 0x7a, 0, 0, 0,                    // call barrier (7, 核对拼接目标)
    0xe8, 0x3d, 0, 0, 0,                    // call compare
    0xe8, 0x52, 0, 0, 0,                    // call present
    0xe8, 0x6b, 0, 0, 0,                    // call barrier (8, 检查提交和显存)
    0xe8, 0x22, 0, 0, 0,                    // call copy
    0xe8, 0x61, 0, 0, 0, 0xeb, 0xc1,        // call barrier (3) / jmp split
    // release
    0xb8, user::SYS_DISPLAY_RELEASE as u8, 0, 0, 0, 0xcd, 0x80,
    0x48, 0x89, 0x43, 8,
    0xe8, 0x4f, 0, 0, 0,                    // call barrier (4)
    0x31, 0xff, 0xb8, user::SYS_EXIT as u8, 0, 0, 0, 0xcd, 0x80, 0x0f, 0x0b,
    0xe8, 0x18, 0, 0, 0,                    // copy: call pointers
    0xb9, 0, 0x2c, 1, 0, 0xf3, 0xa5,        // mov ecx,76800 / rep movsd
    0xe8, 0x0c, 0, 0, 0,                    // compare: call pointers
    0xb9, 0, 0x2c, 1, 0, 0xf3, 0xa7,        // mov ecx,76800 / repe cmpsd
    0x0f, 0x95, 0x43, 2, 0xc3,              // setne byte [rbx+2] / ret
    0x48, 0x8b, 0x73, 16,                   // pointers: mov rsi,[rbx+16]
    0x48, 0x8b, 0x7b, 24, 0xc3,             // mov rdi,[rbx+24] / ret
    0x80, 0x7b, 2, 0, 0x75, 0x17,           // present: cmp byte [rbx+2],0 / jne skip
    0x4c, 0x89, 0xe7,                       // mov rdi,r12
    0x48, 0x8d, 0x73, 32,                   // lea rsi,[rbx+32]
    0xba, 1, 0, 0, 0,                       // mov edx,1
    0xb8, user::SYS_DISPLAY_PRESENT as u8, 0, 0, 0, 0xcd, 0x80,
    0x48, 0x89, 0x43, 8, 0xc3,              // mov [rbx+8],rax / skip: ret
    0x8a, 3, 0x88, 0x43, 1,                 // barrier: mov al,[rbx] / mov [rbx+1],al
    0xf3, 0x90, 0x3a, 3, 0x74, 0xfa, 0xc3,  // wait: pause / cmp al,[rbx] / je wait / ret
];

pub(super) fn prepare(header: &mut [u8], control: &mut [u8], output: Handle) {
    // 试验内的角色号，不占用公共 ABI。kind 和新句柄由 16 号填写。
    header[user::SI_OFF_NHANDLES] = 1;
    let desc = &mut header[user::SI_OFF_HANDLES..];
    desc[..4].copy_from_slice(b"XRGB");
    desc[user::SI_DESC_HANDLE..].copy_from_slice(&output.0.to_le_bytes());
    control[0] = 1;
    control[8..16].fill(0xff);
    control[16..24].copy_from_slice(&PIXELS.to_le_bytes());
    control[24..32].copy_from_slice(&BACK.to_le_bytes());
    control[32..36].copy_from_slice(&240u32.to_le_bytes());
    control[36..40].copy_from_slice(&320u32.to_le_bytes());
}

pub(super) fn launch(
    service: &mut Client,
    parent: Owner,
    source: &Image,
    target: &Image,
    extra: &[&Image],
) -> Result<Owner, &'static str> {
    let h = handle::grant_surface(parent, target.0, target.1, RIGHT_READ | RIGHT_TRANSFER)
        .map_err(|_| "窗口服务输出句柄")?;
    let started = service.launch(
        parent,
        source,
        Launch::Service {
            target,
            output: h,
            extra,
        },
    );
    // 16 号转交成功后原名失效。若在转交前返回，父任务仍负责关闭原名。
    if handle::resolve(h, parent, 0).is_ok() {
        handle::close(h, parent).map_err(|_| "窗口服务撤句柄")?;
        started?;
        return Err("窗口服务转交未撤原名");
    }
    started?;
    let owner = service
        .task
        .and_then(sched::identity_of)
        .ok_or("窗口服务身份")?;
    let mut desc = [0; user::SI_DESC_BYTES];
    let va = INFO + user::SI_OFF_HANDLES as u64;
    if user::copy_from_user_in(service.slot, va, &mut desc).ok() != Some(desc.len())
        || desc[..4] != *b"XRGB"
        || desc[4..8] != user::KIND_SURFACE.to_le_bytes()
    {
        return Err("窗口服务启动表");
    }
    let name = Handle(u64::from_le_bytes(
        desc[8..].try_into().map_err(|_| "输出句柄长度")?,
    ));
    if !matches!(handle::resolve(name, owner, RIGHT_READ),
        Ok((ObjRef::Surface { slot, gen }, r))
            if (slot, gen) == (target.0, target.1) && r == (RIGHT_READ | RIGHT_TRANSFER))
    {
        return Err("窗口服务输出授权");
    }
    Ok(owner)
}

// 只在指定屏障后读数据。退出必须实际收到 3 号的终止，不能靠 with_process 的兜底。
pub(super) fn step(service: &Client, phase: u8, expected: u64) -> Check {
    if phase != 1 && user::copy_to_user_in(service.slot, STACK, &[phase]).ok() != Some(1) {
        return Err("窗口服务请求");
    }
    let start = crate::tsc::now();
    let budget = crate::clock::window_cycles(500);
    while crate::tsc::now().wrapping_sub(start) < budget {
        apic::with_interrupts(|| sched::yield_now());
        if proc::proc_is_terminated(service.pid) {
            return if phase == 5 {
                Ok(())
            } else {
                Err("窗口服务提前终止")
            };
        }
        let mut state = [0; 16];
        if user::copy_from_user_in(service.slot, STACK, &mut state).ok() != Some(state.len()) {
            return Err("窗口服务应答读取");
        }
        if state[1] == phase {
            return if phase != 5 && state[8..] == expected.to_le_bytes() {
                Ok(())
            } else {
                Err("窗口服务调用返回值")
            };
        }
    }
    Err("窗口服务等待超时")
}

// 前缀和后缀都逐像素核对，切口可在页内。零长前缀表示整张单色帧。
fn pattern(slot: u16, base: u64, prefix: usize, first: u32, rest: u32, why: &'static str) -> Check {
    let mut page = [0; mm::PAGE];
    for i in 0..PAGES {
        if user::copy_from_user_in(slot, base + i as u64 * PAGE, &mut page) != Ok(page.len()) {
            return Err("窗口服务像素读取");
        }
        for (j, pixel) in page.chunks_exact(4).enumerate() {
            let rgb = if i * (mm::PAGE / 4) + j < prefix {
                first
            } else {
                rest
            };
            if pixel != rgb.to_le_bytes() {
                return Err(why);
            }
        }
    }
    Ok(())
}

fn pixels(slot: u16, base: u64, rgb: u32) -> Check {
    let why = if base == BACK {
        "窗口服务快照被改写"
    } else {
        "窗口服务共享源不符"
    };
    pattern(slot, base, 0, rgb, rgb, why)
}

fn displayed(rgb: u32, base: (u8, u64), n: u8) -> Result<(u8, u64), &'static str> {
    let (count, bytes) = submit::counters();
    let count = count.wrapping_sub(base.0);
    let bytes = bytes.wrapping_sub(base.1);
    if (count, bytes) != (n, u64::from(n) * BYTES) {
        return Err("窗口服务提交次数或字节");
    }
    let f = Frame::output().map_err(|_| "窗口服务显示输出")?;
    let packed = f.packed(rgb);
    for y in 0..320 {
        for x in 0..240 {
            if f.read_vram(x, y).ok() != Some(packed) {
                return Err("窗口服务显存像素");
            }
        }
    }
    Ok((count, bytes))
}

fn frame(stage: &str, rgb: u32, source: u32, base: (u8, u64), n: u8) -> Check {
    let (count, bytes) = displayed(rgb, base, n)?;
    crate::log_info!(
        "aui-service: frame={} rgb={:06x} source={:06x} presents={} bytes={}",
        stage,
        rgb,
        source,
        count,
        bytes
    );
    capture_window()
}

fn capture_window() -> Check {
    // 同双窗回放的 QMP 取证窗口。
    let budget = crate::clock::hz().ok_or("窗口服务时钟")? * 2 / 5;
    let start = crate::tsc::now();
    while crate::tsc::now().wrapping_sub(start) < budget {
        core::hint::spin_loop();
    }
    Ok(())
}

fn client_only(job: u16, client: &Client) -> Check {
    if proc::job_used_pages(job) != Some(CHARGE)
        || proc::job_used_procs(job) != Some(1)
        || mm::aspace_mapped_pages(client.slot) != Some(CHARGE as u32)
        || submit::gfx_owns_display()
    {
        return Err("窗口服务未退回单客户基线");
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Identity {
    pid: u16,
    generation: u32,
    owner: Owner,
}

struct Trial<'a> {
    job: u16,
    hj: &'a Grant,
    client: &'a Client,
    source: &'a Image,
    base: (u8, u64),
}

impl Trial<'_> {
    // 只覆盖屏障之间的一次整帧改写。比较时源已稳定，不能推导任意写者下的原子快照。
    fn split(&self, service: &Client, owner: Owner) -> Check {
        let (mut source, mut previous) = (BLUE, RED); // sealed 时的共享源和已封存目标
        for (stage, prefix, old, new) in [
            ("split64", 64 * mm::PAGE / 4, BLUE, GOLD),
            ("split1", 1, GREEN, BLUE),
        ] {
            if source != old {
                self.client.request(old)?;
            }
            pixels(service.slot, PIXELS, old)?;
            if user::copy_to_user_in(service.slot, STACK + 48, &(prefix as u32).to_le_bytes())
                != Ok(4)
            {
                return Err("窗口服务复制切口");
            }
            step(service, 6, 0)?;
            pattern(
                service.slot,
                BACK,
                prefix,
                old,
                previous,
                "窗口服务未停在指定像素",
            )?;
            self.client.request(new)?;
            pixels(service.slot, PIXELS, new)?;
            step(service, 7, 0)?;
            pattern(service.slot, BACK, prefix, old, new, "窗口服务未形成拼接帧")?;

            // 两次拼接与正常帧进入同一条 Ring 3 提交路径。父任务不代选是否提交。
            let before = submit::counters();
            let attempt = step(service, 8, 0);
            if submit::counters() != before {
                return Err("窗口服务误提交拼接帧");
            }
            attempt?;
            let (count, bytes) = displayed(RED, self.base, 1)?;
            let mut rejected = [0];
            if !submit::owns_display(owner)
                || user::copy_from_user_in(service.slot, STACK + 2, &mut rejected) != Ok(1)
                || rejected[0] != 1
            {
                return Err("窗口服务未主动拒绝拼接帧");
            }
            crate::log_info!(
                "aui-split: frame={} prefix={} old={:06x} new={:06x} rejected={} rgb={:06x} presents={} bytes={}",
                stage, prefix, old, new, rejected[0], RED, count, bytes
            );
            capture_window()?;
            // 在源稳定时整帧重拷，拒绝标志必须复位。第二次的蓝帧留给 pending。
            step(service, 3, 0)?;
            pixels(service.slot, BACK, new)?;
            if user::copy_from_user_in(service.slot, STACK + 2, &mut rejected) != Ok(1)
                || rejected[0] != 0
            {
                return Err("窗口服务拒绝稳定副本");
            }
            source = new;
            previous = new;
        }
        Ok(())
    }

    fn run(&self, previous: Option<Identity>) -> Result<Identity, &'static str> {
        let (label, rgb, rewrite) = if previous.is_none() {
            ("start", RED, BLUE)
        } else {
            ("restart", GOLD, GREEN)
        };
        self.client.request(rgb)?;
        // 每代一个新目标，先回收进程和全部映射，再由父任务销毁表面本体。
        let target = Image::new()?;
        let mut current = None;
        let exit = with_process(self.hj, |service| {
            let owner = launch(service, self.hj.1, self.source, &target, &[])?;
            current = Some(Identity {
                pid: service.pid,
                generation: service.generation,
                owner,
            });
            if service.pid == self.client.pid
                || service.slot == self.client.slot
                || proc::job_used_pages(self.job) != Some(TOTAL)
                || proc::job_used_procs(self.job) != Some(2)
                || mm::aspace_mapped_pages(service.slot) != Some((TOTAL - CHARGE) as u32)
                || mm::aspace_mapped_pages(self.client.slot) != Some(CHARGE as u32)
                || (0..PAGES as u64).any(|i| {
                    mm::aspace_leaf_slot(self.client.slot, mm::VirtAddr(BACK + i * PAGE)).is_some()
                })
            {
                return Err("窗口服务页账或目标隔离");
            }
            step(service, 1, 0)?;
            if !submit::owns_display(owner) {
                return Err("窗口服务未持有显示权");
            }
            if let Some(old) = previous {
                if old.pid != service.pid
                    || old.generation == service.generation
                    || old.owner.0 != owner.0
                    || old.owner.1 == owner.1
                {
                    return Err("窗口服务未同槽换代");
                }
                // 延迟到新服务取得显示权后，再重放旧任务的清理。
                submit::force_release_for(old.owner.0, old.owner.1);
                if !submit::owns_display(owner) || submit::owns_display(old.owner) {
                    return Err("旧任务清退误伤新服务");
                }
            }
            let mut f = frame0();
            if call(&mut f, user::SYS_DISPLAY_ACQUIRE, 0, 0, 0) != user::E_DENIED
                || call(&mut f, user::SYS_DISPLAY_RELEASE, 0, 0, 0) != user::E_DENIED
                || !submit::owns_display(owner)
            {
                return Err("窗口服务独占失效");
            }
            crate::log_info!(
                "aui-service: {} pid={} slot={} id={} Job={} source={} target={}",
                label,
                service.pid,
                owner.0,
                owner.1,
                TOTAL,
                PAGES,
                PAGES
            );
            pixels(service.slot, BACK, rgb)?;
            // 同一个 Ring 3 客户故意无视释放协议，抢在服务上屏前覆盖全部 75 页。
            self.client.request(rewrite)?;
            pixels(service.slot, PIXELS, rewrite)?;
            pixels(service.slot, BACK, rgb)?;
            step(service, 2, BYTES)?;
            if previous.is_none() {
                frame("sealed", rgb, rewrite, self.base, 1)?;
                self.split(service, owner)?;
                frame("pending", rgb, rewrite, self.base, 1)?;
                if !submit::owns_display(owner)
                    || call(
                        &mut frame0(),
                        user::SYS_PROCESS_KILL,
                        service.process.0,
                        0,
                        0,
                    ) != 1
                    || !proc::proc_is_terminated(service.pid)
                    || proc::proc_exit_code(service.pid) != 137
                {
                    return Err("窗口服务未在待提交时终止");
                }
                if submit::gfx_owns_display() {
                    return Err("窗口服务异常退出未归还显示权");
                }
                if mm::aspace_mapped_pages(service.slot) != Some(0)
                    || proc::job_used_pages(self.job) != Some(CHARGE)
                {
                    return Err("窗口服务终止未撤映射");
                }
            } else {
                frame("restarted", rgb, rewrite, self.base, 2)?;
                step(service, 4, 0)?;
                if submit::gfx_owns_display() {
                    return Err("窗口服务主动归还失败");
                }
                step(service, 5, 0)?;
            }
            Ok(())
        });
        // 在判定之后仅替失败样本归还本代遗留的显示权，避免污染下一用例。
        if let (Err(_), Some(id)) = (&exit, current) {
            if submit::owns_display(id.owner) {
                submit::release(id.owner.0, id.owner.1).map_err(|_| "窗口服务失败清理")?;
            }
        }
        let expected_exit = if previous.is_some() { 0 } else { 137 };
        if exit? != expected_exit {
            return Err("窗口服务退出码");
        }
        let n = if previous.is_some() { 2 } else { 1 };
        if submit::counters()
            != (
                self.base.0.wrapping_add(n),
                self.base.1 + u64::from(n) * BYTES,
            )
        {
            return Err("窗口服务清退时误提交");
        }
        client_only(self.job, self.client)?;
        current.ok_or("窗口服务未启动")
    }
}

pub(in super::super) fn exercise() -> Check {
    let source = Image::new()?;
    let used = with_job(TOTAL, |job| {
        let owner = sched::current_identity().ok_or("窗口服务父任务")?;
        let gen = proc::job_gen(job).ok_or("窗口服务 Job 世代")?;
        let hj = Grant(
            handle::grant_job(owner, job, gen, RIGHT_CREATE).map_err(|_| "窗口服务 Job 句柄")?,
            owner,
        );
        let exit = with_process(&hj, |client| {
            client.start(owner, &source, Attempt::Run)?;
            client_only(job, client)?;
            let trial = Trial {
                job,
                hj: &hj,
                client,
                source: &source,
                base: submit::counters(),
            };
            let resources = || {
                (
                    surface::surface_count(),
                    mm::aspace_count(),
                    mm::counters().as_pt_live,
                    mm::reservation_count(),
                    handle::live(),
                    sched::owned_of(owner.0),
                    vmo::vmo_count(),
                )
            };
            let baseline = resources();
            let first = trial.run(None)?;
            if resources() != baseline {
                return Err("窗口服务异常退出资源残留");
            }
            crate::log_info!(
                "aui-service: killed exit=137 owner=none Job={} procs=1",
                CHARGE
            );
            trial.run(Some(first))?;
            if resources() != baseline {
                return Err("窗口服务重启后资源残留");
            }
            client.request(0)
        })?;
        if exit != 0 || submit::gfx_owns_display() {
            return Err("窗口服务客户清退");
        }
        Ok(())
    })?;
    drop(source);
    crate::log_info!("aui-service: done exit=0 owner=none Job={} procs=0", used);
    Ok(())
}
