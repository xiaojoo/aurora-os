#[cfg(feature = "pipe")]
use crate::capability::pipe::{self, End, ReadOutcome, WriteOutcome};
use crate::handle::{FdTable, Handle};

#[cfg(feature = "pipe")]
pub fn t_pipe() -> bool {
    let mut a = [0u8; pipe::PIPE_CAPACITY];
    let mut b = [0u8; 4096];
    let mut i = 0usize;
    while i < a.len() {
        if let Some(x) = a.get_mut(i) { *x = (i % 251) as u8; }
        i += 1;
    }
    let id = match pipe::create(false) { Ok(v) => v, Err(_) => return false };
    let w1 = pipe::write(id, End::Write, &a) == Ok(WriteOutcome::Written(a.len()));
    let full = pipe::write(id, End::Write, &[1]) == Ok(WriteOutcome::Full);
    let r1 = pipe::read(id, End::Read, &mut b[..3000]) == Ok(ReadOutcome::Data(3000));
    let p1 = b[..3000].iter().enumerate().all(|(i, &v)| v == (i % 251) as u8);
    b.fill(b'Z');
    let w2 = pipe::write(id, End::Write, &b[..1000]) == Ok(WriteOutcome::Written(1000));
    let r2 = pipe::read(id, End::Read, &mut b) == Ok(ReadOutcome::Data(2096));
    let p2 = b[..1096].iter().enumerate().all(|(i, &v)| v == ((3000 + i) % 251) as u8);
    let p3 = b[1096..].iter().all(|&v| v == b'Z');
    let eof = pipe::release(id, End::Write);
    let r3 = pipe::read(id, End::Read, &mut b[..1]) == Ok(ReadOutcome::Eof);
    let refs = pipe::release(id, End::Read);

    let id2 = match pipe::create(false) { Ok(v) => v, Err(_) => return false };
    let epipe = pipe::release(id2, End::Read);
    let broken = pipe::write(id2, End::Write, &[1]) == Ok(WriteOutcome::Broken);
    let refs2 = pipe::release(id2, End::Write);

    let id3 = match pipe::create(false) { Ok(v) => v, Err(_) => return false };
    let retain = pipe::retain(id3, End::Read);
    let _release1 = pipe::release(id3, End::Read);
    let live1 = pipe::live(id3, End::Read);
    let _release2 = pipe::release(id3, End::Read);
    let dead = !pipe::live(id3, End::Read);
    let release3 = pipe::release(id3, End::Write);
    let id4 = match pipe::create(false) { Ok(v) => v, Err(_) => return false };
    let gen = id4.slot == id3.slot && id4.gen != id3.gen;
    let stale_read = pipe::read(id3, End::Read, &mut b[..1]) == Err(pipe::PipeError::NoSuch);
    let stale_write = pipe::write(id3, End::Write, &[1]) == Err(pipe::PipeError::NoSuch);
    let stale_flag = pipe::is_nonblock(id3).is_err();
    let release4 = pipe::release(id4, End::Read);
    let release5 = pipe::release(id4, End::Write);
    let (_, _, _, _, live) = pipe::stats();
    let mut fd = FdTable::new();
    let _ = fd.install(Handle(11));
    let _ = fd.install(Handle(12));
    let stdio_preserve = fd.preset_std(Handle(13), Handle(13), Handle(13)).is_ok()
        && fd.lookup(0) == Some(Handle(11)) && fd.lookup(1) == Some(Handle(12))
        && fd.lookup(2) == Some(Handle(13));
    let ok = w1 && full && r1 && p1 && w2 && r2 && p2 && p3 && eof && r3 && refs
        && epipe && broken && refs2 && retain && live1 && dead
        && release3 && gen && stale_read && stale_write && stale_flag && release4 && release5 && live == 0 && stdio_preserve;
    crate::log_info!("pipe: 写={} 满={} 读={} 样={} 回写={} 回读={} 尾={} 零={} EOF={} EPIPE={} 引用={} 世代={} 旧世代拒={} stdio保留={} 末live={} ⇒ {}",
        w1, full, r1, p1 && p2 && p3, w2, r2, r3, dead, eof && r3, broken,
        retain && live1 && dead && refs && refs2 && release3, gen, stale_read && stale_write && stale_flag,
        stdio_preserve, live, ok);
    ok
}

#[cfg(feature = "pipe")]
crate::ktest!(KT_PIPE, t_pipe);

#[cfg(feature = "pipe")]
pub fn t_pipe_pin() -> bool {
    crate::sched::init_boot_task();
    let Some(owner) = crate::sched::current_identity() else { return false };
    let id = match pipe::create(false) { Ok(v) => v, Err(_) => return false };
    let source = match crate::handle::grant_pipe(owner, id, End::Read, crate::handle::RIGHT_READ) {
        Ok(v) => v,
        Err(_) => { let _ = pipe::release(id, End::Read); let _ = pipe::release(id, End::Write); return false; }
    };
    let pinned = match crate::handle::pin_pipe(source, owner, crate::handle::RIGHT_READ) {
        Ok(v) => v,
        Err(_) => { let _ = crate::handle::close(source, owner); let _ = pipe::release(id, End::Read); let _ = pipe::release(id, End::Write); return false; }
    };
    let source_closed = crate::handle::close(source, owner).is_ok();
    let retained = pipe::live(id, End::Read);
    let pin_closed = crate::handle::close(pinned, owner).is_ok();
    let dead = !pipe::live(id, End::Read);
    let writer_released = pipe::release(id, End::Write);
    let ok = source_closed && retained && pin_closed && dead && writer_released;
    crate::log_info!("pipe-pin: 原名关={} 暂持活={} 暂持关={} 末读端死={} ⇒ {}", source_closed, retained, pin_closed, dead, ok);
    ok
}

#[cfg(feature = "pipe")]
crate::ktest!(KT_PIPE_PIN, t_pipe_pin);

#[cfg(feature = "pipe")]
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

#[cfg(feature = "pipe")]
static WAKE_SLOT: AtomicU8 = AtomicU8::new(0);
#[cfg(feature = "pipe")]
static WAKE_GEN: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "pipe")]
static WAKE_DONE: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "pipe")]
static WAKE_ARMED: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "pipe")]
static WAKE_CODE: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "pipe")]
fn pipe_wake_worker() -> ! {
    let id = pipe::PipeId { slot: WAKE_SLOT.load(Ordering::Acquire), gen: WAKE_GEN.load(Ordering::Acquire) };
    WAKE_ARMED.store(true, Ordering::Release);
    // 修复㉒：worker 的时限缩到 500（外层 1000），保证它先于外层收场；同时把等待结局记下来，
    // 万一再红能分辨是槽满/未安装/超时，而不是只看一个 false。
    let condition = match crate::sync::wait_queue(8) {
        None => { WAKE_CODE.store(2, Ordering::Release); false }
        Some(q) => {
            let r = q.wait_while_until(8, || pipe::read_ready(id),
                crate::tsc::now().wrapping_add(crate::clock::window_cycles(500)));
            WAKE_CODE.store(match r {
                Ok(crate::sync::WaitOutcome::Condition) => 1,
                Ok(crate::sync::WaitOutcome::TimedOut) => 3,
                Ok(crate::sync::WaitOutcome::Interrupted) => 6,
                Err(crate::sync::WaitError::NoCapacity) => 4,
                Err(crate::sync::WaitError::NotInstalled) => 5,
                Err(crate::sync::WaitError::Interrupted) => 7,
            }, Ordering::Release);
            r == Ok(crate::sync::WaitOutcome::Condition)
        }
    };
    WAKE_DONE.store(condition, Ordering::Release);
    crate::sched::finish_current();
    crate::sched::yield_now();
    loop { crate::tsc::spin(1_000); }
}

#[cfg(feature = "pipe")]
pub fn t_pipe_wake() -> bool {
    use crate::arch::x86_64::apic;
    crate::sched::init_boot_task();
    let id = match pipe::create(false) { Ok(v) => v, Err(_) => return false };
    let was_running = apic::timer_running();
    if !was_running {
        if crate::clock::current().is_none() { crate::calibrate_clock_once(); }
        apic::timer_start().ok();
    }
    WAKE_SLOT.store(id.slot, Ordering::Release);
    WAKE_GEN.store(id.gen, Ordering::Release);
    WAKE_DONE.store(false, Ordering::Release);
    WAKE_ARMED.store(false, Ordering::Release);
    WAKE_CODE.store(0, Ordering::Release);
    let worker = match crate::sched::spawn(pipe_wake_worker) {
        Ok(v) => v,
        Err(_) => {
            if !was_running { apic::timer_stop().ok(); }
            let _ = pipe::release(id, End::Read);
            let _ = pipe::release(id, End::Write);
            return false;
        }
    };
    let mut spins = 0u32;
    while !WAKE_ARMED.load(Ordering::Acquire) && spins < 1_000_000 {
        crate::sched::yield_now();
        spins += 1;
    }
    let wrote = pipe::write(id, End::Write, &[0x5a]) == Ok(WriteOutcome::Written(1));
    // 修复㉒（2026-12-18，run 50266528389）：旧写法在启动上下文中裸调 wait_for_task（不开
    // 中断窗口）且与 worker 自身 1000 周期上限同刻度；负载宿主上两者同时到点，外层先
    // terminate 掉还没写 WAKE_DONE 的 worker ⇒ 条件唤醒=false，且把阻塞任务留在队里。
    // 改为开中断轮询 WAKE_DONE / worker 收工（tick 让 worker 跑完条件等待），worker 自身
    // 时限缩到 500，保证它先于外层 1000 收场；不再阻塞启动任务。
    let t0 = crate::tsc::now();
    while !WAKE_DONE.load(Ordering::Acquire)
        && !matches!(crate::sched::state_of(worker),
            crate::sched::TaskState::Done | crate::sched::TaskState::Free)
        && crate::tsc::now().wrapping_sub(t0) < crate::clock::window_cycles(1_000)
    {
        apic::with_interrupts(|| crate::tsc::spin(20_000));
    }
    if !matches!(crate::sched::state_of(worker),
        crate::sched::TaskState::Done | crate::sched::TaskState::Free)
    {
        let _ = crate::sched::terminate_task(worker);
    }
    let _ = crate::ktests::common::drain_reap_for(worker);
    if !was_running { apic::timer_stop().ok(); }
    let done = WAKE_DONE.load(Ordering::Acquire);
    if !done {
        crate::log_warn!("pipe-wake-diag: code={} state={:?} spins={}",
            WAKE_CODE.load(Ordering::Acquire), crate::sched::state_of(worker), spins);
    }
    let mut b = [0u8; 1];
    let read = pipe::read(id, End::Read, &mut b) == Ok(ReadOutcome::Data(1)) && b[0] == 0x5a;
    let _ = pipe::release(id, End::Read);
    let _ = pipe::release(id, End::Write);
    let ok = wrote && done && read;
    crate::log_info!("pipe-wake: 写={} 条件唤醒={} 读回={} ⇒ {}", wrote, done, read, ok);
    ok
}

#[cfg(feature = "pipe")]
crate::ktest!(KT_PIPE_WAKE, t_pipe_wake);
