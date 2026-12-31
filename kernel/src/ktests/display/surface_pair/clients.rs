//! Ring 3 绘图客户与窗口服务共用的启动和清退路径。父任务预铺表面，保留销毁权。
//! 较早的双窗回放另用上层预建的只读服务页表。

use super::{Check, Image, LEFT, PAGE, PAGES, RIGHT};
use crate::arch::x86_64::apic;
use crate::capability::handle::{self, Handle, ObjRef, RIGHT_CREATE, RIGHT_MAP, RIGHT_READ, RIGHT_WRITE};
use crate::ktests::common::{call, drain_reap_for, frame0};
use crate::{mm, proc, sched, user, vmo};

mod release;
#[cfg(feature = "aui-pair-input")]
pub(crate) use release::interactive;
pub(super) use release::reconnect;
#[cfg(feature = "aui-pair")]
mod service;
#[cfg(feature = "aui-pair")]
pub(super) use service::exercise as restart_service;
#[cfg(feature = "aui-pair")]
pub(super) use release::duo::exercise as restart_duo;

// 固定镜像区按 AS 独立记账（ADR-075/131）。两客户故意用相同 VA。
const CODE: u64 = mm::USER_VA_BASE + 0x8_0000;
const STACK: u64 = CODE + PAGE;
const INFO: u64 = STACK + PAGE;
const PIXELS: u64 = INFO + PAGE;
const CHARGE: u64 = 3 + PAGES as u64;
const _: () = assert!(PIXELS + PAGES as u64 * PAGE <= mm::USER_MMAP_BASE);

// 16 号传入 rdi=StartupInfo。用栈页底部两个 u32 做请求和完成回执。
// 同一时刻只有一个请求，颜色非零且每次不同，填完全部像素才确认。0 表示退出。
// 与 proc_sys_worker 一样直接装入一页 VMO，无外部 ELF 或用户态运行库依赖。
const PAINTER: &[u8] = &[
    0x48, 0x8d, 0xb7, 0, 0xf0, 0xff, 0xff, // lea rsi,[rdi-4096]  控制字
    0x48, 0x8d, 0x97, 0, 0x10, 0, 0,       // lea rdx,[rdi+4096]  表面
    0xf3, 0x90,                             // poll: pause
    0x8b, 0x06,                             // mov eax,[rsi]
    0x3b, 0x46, 4, 0x74, 0xf7,             // cmp eax,[rsi+4] / je poll
    0x85, 0xc0, 0x74, 15,                  // test eax,eax / jz exit
    0x48, 0x89, 0xd7,                      // mov rdi,rdx
    0xb9, 0, 0x2c, 1, 0,                   // mov ecx,76800 (240 × 320)
    0xf3, 0xab,                             // rep stosd
    0x89, 0x46, 4, 0xeb, 0xe4,             // mov [rsi+4],eax / jmp poll
    0x31, 0xff,                             // exit: xor edi,edi
    0xb8, user::SYS_EXIT as u8, 0, 0, 0,    // mov eax,SYS_EXIT
    0xcd, 0x80,                             // int 0x80
];

type Owner = (usize, u32);

// 只管理父任务的临时句柄。Proc 句柄由成功的 83 号消费。
struct Grant(Handle, Owner);

impl Drop for Grant {
    fn drop(&mut self) {
        if handle::close(self.0, self.1).is_err() {
            crate::log_fatal!("surface-map: 双客户临时句柄关闭失败");
        }
    }
}

fn page(owner: Owner, bytes: &[u8]) -> Result<Grant, &'static str> {
    let id = vmo::vmo_create(1).map_err(|_| "创建客户页")?;
    let result = if vmo::vmo_write(id, 0, bytes) == Ok(bytes.len()) {
        handle::grant_vmo(owner, id, RIGHT_READ | RIGHT_WRITE | RIGHT_MAP)
            .map(|h| Grant(h, owner)).map_err(|_| "客户页句柄")
    } else {
        Err("写入客户页")
    };
    vmo::vmo_unref(id);
    result
}

struct Client {
    process: Handle,
    pid: u16,
    generation: u32,
    slot: u16,
    task: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attempt {
    Run,
    Conflict,
    InvalidInfo,
}

enum Launch<'a> {
    Painter(Attempt, Option<&'a Image>),
    #[cfg(feature = "aui-pair")]
    Service { target: &'a Image, output: Handle, extra: &'a [&'a Image] },
}

impl Client {
    fn start(&mut self, owner: Owner, image: &Image, attempt: Attempt) -> Check {
        self.start_mapped(owner, image, attempt, None)
    }

    fn start_mapped(&mut self, owner: Owner, image: &Image, attempt: Attempt, back: Option<&Image>) -> Check {
        self.launch(owner, image, Launch::Painter(attempt, back))
    }

    fn launch(&mut self, owner: Owner, image: &Image, launch: Launch<'_>) -> Check {
        let mut header = [0u8; user::SI_OFF_HANDLES + user::SI_DESC_BYTES];
        header[..4].copy_from_slice(&user::SI_MAGIC.to_le_bytes());
        header[4..6].copy_from_slice(&(user::ABI_MAJOR as u16).to_le_bytes());
        header[6..8].copy_from_slice(&(user::ABI_MINOR as u16).to_le_bytes());
        let mut control = [0u8; 60];
        let (attempt, back, program, writable, extra): (_, _, _, _, &[&Image]) = match launch {
            Launch::Painter(attempt, back) => {
                control[32..40].copy_from_slice(&self.connection().to_le_bytes());
                (attempt, back, if back.is_some() { release::PAINTER } else { PAINTER }, true, &[])
            }
            #[cfg(feature = "aui-pair")]
            Launch::Service { target, output, extra } => {
                service::prepare(&mut header, &mut control, output);
                let program = match extra.len() {
                    0 => service::PROGRAM,
                    3 => release::duo::prepare(&mut control),
                    _ => return Err("窗口服务源数量"),
                };
                (Attempt::Run, Some(target), program, false, extra)
            }
        };
        let info = page(owner, &header)?;
        let pixels = Grant(handle::grant_surface(owner, image.0, image.1, RIGHT_MAP)
            .map_err(|_| "绘图表面句柄")?, owner);
        let code = page(owner, program)?;
        let stack = page(owner, &control)?;
        let before = sched::owned_of(owner.0);
        let mut f = frame0();
        // 冲突时借启动信息页占住表面第 65 页。前三个 VMO 都已入账。
        let info_va = if attempt == Attempt::Conflict { PIXELS + 64 * PAGE } else { INFO };
        for (h, flags, va) in [
            (code.0, 2, CODE),
            (stack.0, 1, STACK),
            (info.0, 0, info_va),
        ] {
            f.r10 = va;
            if call(&mut f, user::SYS_ASPACE_MAP, h.0, flags, self.process.0) != va {
                return Err("预铺客户映射");
            }
        }
        // 双窗读视图放在固定镜像区以外，按 14 号的全局 VA 保留规则逐张入账。
        let first = if extra.is_empty() { PIXELS } else { LEFT };
        f.r10 = first;
        let start = mm::counters();
        let rc = call(&mut f, user::SYS_ASPACE_MAP, pixels.0.0, u64::from(writable), self.process.0);
        if attempt == Attempt::Conflict {
            let end = mm::counters();
            let added = end.mapped_pages - start.mapped_pages;
            let removed = end.unmapped_pages - start.unmapped_pages;
            crate::log_info!("surface-map: A 第五块 rc={} 铺/撤={}/{}", rc as i64, added, removed);
            if rc != user::E_EXHAUSTED || (added, removed) != (64, 64)
                || mm::aspace_leaf_slot(self.slot, mm::VirtAddr(info_va)).is_none() {
                return Err("客户 A 表面冲突");
            }
            return Ok(());
        }
        if rc != first {
            return Err("预铺客户表面");
        }
        image.verify_view(self.slot, first, writable)?;
        for (i, source) in extra.iter().enumerate() {
            let h = Grant(handle::grant_surface(owner, source.0, source.1, RIGHT_MAP)
                .map_err(|_| "双窗源句柄")?, owner);
            let va = first + (i as u64 + 1) * PAGES as u64 * PAGE;
            f.r10 = va;
            if call(&mut f, user::SYS_ASPACE_MAP, h.0.0, 0, self.process.0) != va {
                return Err("预铺双窗只读源");
            }
            source.verify_view(self.slot, va, false)?;
        }
        if let Some(back) = back {
            let h = Grant(handle::grant_surface(owner, back.0, back.1, RIGHT_MAP)
                .map_err(|_| "第二表面句柄")?, owner);
            f.r10 = release::BACK;
            if call(&mut f, user::SYS_ASPACE_MAP, h.0.0, 1, self.process.0) != release::BACK {
                return Err("预铺第二表面");
            }
            back.verify_view(self.slot, release::BACK, true)?;
        }
        let buffers = 1 + extra.len() + usize::from(back.is_some());
        let items = 3 + buffers * super::BLOCKS;
        if mm::aspace_mapped_pages(self.slot) != Some((3 + buffers * PAGES) as u32)
            || sched::owned_of(owner.0) != before + items {
            return Err("启动前页账");
        }
        f.r10 = 0;
        let thread = Handle(call(&mut f, user::SYS_THREAD_CREATE, self.process.0, CODE, INFO - 16));
        let Ok((ObjRef::Thread { gidx, .. }, _)) = handle::resolve(thread, owner, 0) else {
            return Err("创建绘图线程");
        };
        let thread = Grant(thread, owner);
        self.task = Some(gidx);
        let initial = sched::owned_of(gidx); // 线程自带内核栈
        // 可写的栈页不能当只读 StartupInfo。16 号必须在移交、唤醒之前拒绝。
        f.r10 = if attempt == Attempt::InvalidInfo { STACK } else { INFO };
        let rc = call(&mut f, user::SYS_PROCESS_START, self.process.0, thread.0.0, info.0.0);
        if attempt == Attempt::InvalidInfo {
            let parked = matches!(sched::state_of(gidx), sched::TaskState::Blocked(_))
                && sched::runs_of(gidx) == 0;
            crate::log_info!("surface-map: A 移交前 rc={} 线程停驻={}", rc as i64, parked);
            if rc != user::E_INVALID || !parked || sched::owned_of(gidx) != initial {
                return Err("客户 A 移交前拒绝");
            }
            return Ok(());
        }
        if rc != 0 || sched::owned_of(owner.0) != before || sched::owned_of(gidx) != initial + items {
            return Err("启动或映射移交");
        }
        Ok(())
    }

    fn request(&self, color: u32) -> Check {
        if user::copy_to_user_in(self.slot, STACK, &color.to_le_bytes()).ok() != Some(4) {
            return Err("发送绘图请求");
        }
        let start = crate::tsc::now();
        let budget = crate::clock::window_cycles(200);
        while crate::tsc::now().wrapping_sub(start) < budget {
            // 等待期间只让调度器运行，关窗后再取 VMM 查私有页表。
            apic::with_interrupts(|| sched::yield_now());
            if proc::proc_is_terminated(self.pid) {
                return if color == 0 { Ok(()) } else { Err("绘图中途终止") };
            }
            let mut ack = [0; 4];
            if color != 0 && user::copy_from_user_in(self.slot, STACK + 4, &mut ack).ok() == Some(4)
                && u32::from_le_bytes(ack) == color {
                return Ok(());
            }
        }
        Err("等待绘图客户超时")
    }
}

fn create_process(job_handle: &Grant) -> Result<Client, &'static str> {
    let owner = job_handle.1;
    let mut f = frame0();
    let hp = Handle(call(&mut f, user::SYS_PROCESS_CREATE, job_handle.0.0, 0, 0));
    let Ok((ObjRef::Proc { slot: pid, gen }, _)) = handle::resolve(hp, owner, 0) else {
        return Err("创建绘图进程");
    };
    let Some((slot, _)) = proc::proc_aspace(pid, gen) else {
        reap_process(hp, pid, gen, None)?;
        return Err("绘图进程地址空间");
    };
    Ok(Client { process: hp, pid, generation: gen, slot, task: None })
}

fn reap_process(hp: Handle, pid: u16, gen: u32, task: Option<usize>) -> Result<u64, &'static str> {
    let mut f = frame0();
    // 超时、启动半途失败也走 18 号清理，线程回收后才由 83 号销毁地址空间。
    if !proc::proc_is_terminated(pid) {
        call(&mut f, user::SYS_PROCESS_KILL, hp.0, 0, 0);
    }
    let drained = task.is_none_or(drain_reap_for);
    let code = call(&mut f, user::SYS_PROC_REAP, hp.0, 0, 0);
    if !drained || code > u64::from(u32::MAX) || proc::proc_live(pid, gen) {
        return Err("绘图进程回收");
    }
    Ok(code)
}

impl Client {
    fn reap(self) -> Result<u64, &'static str> {
        reap_process(self.process, self.pid, self.generation, self.task)
    }
}

fn with_process(job_handle: &Grant, run: impl FnOnce(&mut Client) -> Check) -> Result<u64, &'static str> {
    let mut client = create_process(job_handle)?;
    let result = run(&mut client);
    let code = client.reap()?;
    result?;
    Ok(code)
}

// 只让 A 失败。B 的 78 页能同时检出漏退和饱和减掩盖的多退。
fn reject(job: u16, hj: &Grant, image: &Image, attempt: Attempt) -> Check {
    let (items, pages, threads, exit) = match attempt {
        Attempt::Conflict => (3, 3, 0, 1),
        Attempt::InvalidInfo => (8, CHARGE, 1, 137),
        Attempt::Run => return Err("预期拒绝点"),
    };
    let owned = || sched::owned_of(hj.1.0);
    let used = || proc::job_used_pages(job);
    let before = owned();
    if used() != Some(CHARGE) || proc::job_used_procs(job) != Some(1) {
        return Err("客户 B 基线");
    }
    let mut after_kill = None;
    let signals = sched::signal::default_terminated();
    let kills = user::kills();
    let code = with_process(hj, |client| {
        client.start(hj.1, image, attempt)?;
        let counts = || (owned(), mm::aspace_mapped_pages(client.slot), used());
        let rejected = counts();
        let killed = call(&mut frame0(), user::SYS_PROCESS_KILL, client.process.0, 0, 0);
        let cleared = counts();
        after_kill = cleared.2;
        crate::log_info!("surface-map: A {:?} (父袋,A页,Job) 拒绝{:?} 18后{:?} 杀={}",
            attempt, rejected, cleared, killed);
        if rejected != (before + items, Some(pages as u32), Some(CHARGE + pages))
            || killed != threads || !proc::proc_is_terminated(client.pid)
            || cleared.0 != before || cleared.1 != Some(0) {
            return Err("客户 A 启动失败清理");
        }
        Ok(())
    })?;
    let terminated = sched::signal::default_terminated() - signals;
    crate::log_info!("surface-map: A {:?} 83后 Job={:?} 退出={} 默认终止={}", attempt, used(), code, terminated);
    if code != exit || terminated != threads || user::kills() != kills + threads {
        return Err("客户 A 拒绝后终止路径");
    }
    if after_kill != Some(CHARGE) || used() != Some(CHARGE)
        || proc::job_used_procs(job) != Some(1) {
        return Err("客户 A 拒绝后页账");
    }
    Ok(())
}

fn check_frame(service: u16, base: u64, color: u32) -> Check {
    // 每页首尾都验，包含第 65 页分段边界及最后一个像素。
    for page in 0..PAGES as u64 {
        for offset in [0, PAGE - 4] {
            let mut rgb = [0; 4];
            let va = base + page * PAGE + offset;
            if user::copy_from_user_in(service, va, &mut rgb).ok() != Some(4)
                || u32::from_le_bytes(rgb) != color {
                return Err("服务只读像素");
            }
        }
    }
    Ok(())
}

fn run(job: u16, a: &Image, b: &Image, service: u16) -> Check {
    let owner = sched::current_identity().ok_or("父任务")?;
    let gen = proc::job_gen(job).ok_or("绘图 Job 世代")?;
    let hj = Grant(handle::grant_job(owner, job, gen, RIGHT_CREATE).map_err(|_| "绘图 Job 句柄")?, owner);
    let b_exit = with_process(&hj, |second| {
        second.start(owner, b, Attempt::Run)?;
        second.request(0x123456)?;
        check_frame(service, RIGHT, 0x123456)?;
        for (attempt, color) in [(Attempt::Conflict, 0x234567), (Attempt::InvalidInfo, 0x345678)] {
            reject(job, &hj, a, attempt)?;
            if mm::aspace_mapped_pages(second.slot) != Some(CHARGE as u32)
                || mm::aspace_mapped_pages(service) != Some(150) {
                return Err("拒绝后客户 B 或服务映射");
            }
            second.request(color)?;
            check_frame(service, RIGHT, color)?;
        }
        let a_exit = with_process(&hj, |first| {
            first.start(owner, a, Attempt::Run)?;
            if first.slot == second.slot || first.pid == second.pid
                || proc::job_used_pages(job) != Some(2 * CHARGE) {
                return Err("双进程独立地址空间或额度");
            }
            first.request(0x1256ab)?;
            second.request(0xed910c)?;
            check_frame(service, LEFT, 0x1256ab)?;
            check_frame(service, RIGHT, 0xed910c)?;
            crate::log_info!("surface-map: A 同址重试 {:#x} Job={:?} 双客户读回通过", PIXELS, proc::job_used_pages(job));
            second.request(0x789abc)?;
            check_frame(service, LEFT, 0x1256ab)?;
            check_frame(service, RIGHT, 0x789abc)?;
            if call(&mut frame0(), user::SYS_PROCESS_KILL, first.process.0, 0, 0) != 1
                || proc::proc_exit_code(first.pid) != 137 {
                return Err("异常关闭客户 A");
            }
            Ok(())
        })?;
        if a_exit != 137 || proc::job_used_pages(job) != Some(CHARGE)
            || mm::aspace_mapped_pages(service) != Some(150) {
            return Err("客户 A 清退页账");
        }
        second.request(0x45bc67)?;
        check_frame(service, LEFT, 0x1256ab)?;
        check_frame(service, RIGHT, 0x45bc67)?;
        second.request(0)?;
        if proc::proc_exit_code(second.pid) != 0 {
            return Err("客户 B 正常退出");
        }
        Ok(())
    })?;
    if b_exit != 0 {
        return Err("客户 B 回收退出码");
    }
    Ok(())
}

fn with_job(pages: u64, test: impl FnOnce(u16) -> Check) -> Result<u64, &'static str> {
    with_limits(2, pages, test)
}

fn with_limits(procs: u32, pages: u64, test: impl FnOnce(u16) -> Check) -> Result<u64, &'static str> {
    let running = apic::timer_running();
    if !running {
        apic::timer_start().map_err(|_| "开启客户计时器")?;
    }
    let result = (|| {
        let job = proc::job_create(None, procs, pages).map_err(|_| "创建绘图 Job")?;
        let result = test(job);
        let used = proc::job_used_pages(job);
        let procs = proc::job_used_procs(job);
        proc::job_destroy(job).map_err(|_| "销毁绘图 Job")?;
        result?;
        let used = used.ok_or("缺少客户退出后页账")?;
        if used != 0 || procs != Some(0) {
            return Err("客户退出后页额度");
        }
        Ok(used)
    })();
    if !running {
        apic::timer_stop().map_err(|_| "恢复客户计时器")?;
    }
    result
}

pub(super) fn exercise(a: &Image, b: &Image, service: &mm::AspaceHandle) -> Check {
    let used = with_job(2 * CHARGE, |job| run(job, a, b, service.slot()))?;
    crate::log_info!("surface-map: Ring 3 双客户 各{}页 B六帧 A退出137 B退出0 剩余额度用量={:?}", CHARGE, Some(used));
    Ok(())
}
