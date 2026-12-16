#![no_std]
#![no_main]

use aurora_user_runtime as rt;
use aurora_user_runtime::sync::{Counter, Event, Mutex, Sleeper};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const WORK_PROC_ROLE: u32 = 0x5359;
const THREADS: u32 = 4;
const ITERS: u32 = 1_000;
const STACK_BASE: u64 = 0x2_4000_0000;
const PAGE: u64 = 4096;

struct State {
    mutex: Mutex,
    counter: Counter,
    done: AtomicU32,
    sleeps: AtomicU64,
    degraded: AtomicU64,
    errors: AtomicU64,
}

static STATE: State = State {
    mutex: Mutex::new(),
    counter: Counter::new(),
    done: AtomicU32::new(0),
    sleeps: AtomicU64::new(0),
    degraded: AtomicU64::new(0),
    errors: AtomicU64::new(0),
};

#[inline(never)]
fn state() -> &'static State {
    let p: *const State;
    // SAFETY: lea 只计算本模块 STATE 的 RIP 相对地址，不访存。
    unsafe {
        core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym STATE,
                         options(nomem, nostack, preserves_flags));
        &*p
    }
}

#[inline(never)]
fn worker_addr() -> u64 {
    let p: u64;
    // SAFETY: lea 只计算 worker 的 RIP 相对入口地址。
    unsafe {
        core::arch::asm!("lea {}, [rip + {sym}]", out(reg) p, sym = sym worker,
                         options(nomem, nostack, preserves_flags));
        p
    }
}

#[repr(C)]
struct Slots {
    magic: u64,
    counter: u64,
    sleeps: u64,
    degraded: u64,
    errors: u64,
    wrong_handle_rejected: u64,
    event_timeout: u64,
    done: u64,
    start_rejected: u64,
    /// 父进程读完结果后写 1 放行；写完结果就退出会让子地址空间随线程释放，
    /// 父进程再按 AS 读只能看到空页（t_syncprobe 偶发读不到数据的根因）。
    release: u64,
}

#[link_section = ".slots"]
static SLOTS: Slots = Slots {
    magic: 0x5359_4E43,
    counter: 0,
    sleeps: 0,
    degraded: 0,
    errors: 0,
    wrong_handle_rejected: 0,
    event_timeout: 0,
    done: 0,
    start_rejected: 0,
    release: 0,
};

extern "C" fn worker(_proc: u64) -> ! {
    let state = state();
    let sleeper = Sleeper::none();
    let mut i = 0u32;
    while i < ITERS {
        match state.mutex.lock(sleeper, Some(100)) {
            Ok(st) => {
                state.sleeps.fetch_add(u64::from(st.slept), Ordering::Relaxed);
                state.counter.bump_non_atomic();
                let _ = state.mutex.unlock();
            }
            Err(st) => {
                state.errors.fetch_add(1, Ordering::Relaxed);
                state.sleeps.fetch_add(u64::from(st.slept), Ordering::Relaxed);
            }
        }
        i += 1;
    }
    state.done.fetch_add(1, Ordering::Release);
    rt::exit(0)
}

#[no_mangle]
pub extern "C" fn _start(si_va: u64) -> ! {
    let work_proc = match unsafe { rt::find_role(si_va, WORK_PROC_ROLE) } {
        Some(h) => h,
        None => rt::exit(10),
    };
    let self_proc = match unsafe { rt::find_role(si_va, rt::ROLE_SELF_PROC) } {
        Some(h) => h,
        None => rt::exit(11),
    };
    let self_aspace = match unsafe { rt::find_role(si_va, rt::ROLE_SELF_ASPACE) } {
        Some(h) => h,
        None => rt::exit(12),
    };
    let self_thread = match unsafe { rt::find_role(si_va, rt::ROLE_SELF_THREAD) } {
        Some(h) => h,
        None => rt::exit(13),
    };

    let state = state();
    let wrong_handle_rejected = u64::from(rt::sleep_ms(self_thread, 1).is_err());
    let event = Event::new();
    let _ = event;
    let event_timeout = u64::from(rt::sleep_ms(self_proc, 2).is_ok());
    state.sleeps.fetch_add(event_timeout, Ordering::Relaxed);

    let stack_vmo = match rt::vmo_create(THREADS as usize) {
        Ok(h) => h,
        Err(_) => rt::exit(14),
    };
    if rt::vmo_map(self_aspace, stack_vmo, STACK_BASE, true, false).is_err() {
        let _ = rt::handle_close(stack_vmo);
        rt::exit(15);
    }
    let mut threads = [0u64; THREADS as usize];
    let mut made = 0u32;
    let mut start_rejected = u64::from(rt::thread_start(0, 0).is_err());
    while made < THREADS {
        let stack_top = STACK_BASE + (u64::from(made) + 1) * PAGE;
        match rt::thread_create(work_proc, worker_addr(), stack_top, work_proc) {
            Ok(h) => {
                if rt::thread_start(h, work_proc).is_err() {
                    let _ = rt::handle_close(h);
                    state.errors.fetch_add(1, Ordering::Relaxed);
                    break;
                }
                if made == 0 && rt::thread_start(h, work_proc).is_err() {
                    start_rejected += 1;
                }
                threads[made as usize] = h;
                made += 1;
            }
            Err(_) => {
                state.errors.fetch_add(1, Ordering::Relaxed);
                break;
            }
        }
    }

    let mut spins = 0u32;
    while state.done.load(Ordering::Acquire) < made && spins < 20_000 {
        let _ = rt::sleep_ms(self_proc, 1);
        spins += 1;
    }
    if state.done.load(Ordering::Acquire) < made {
        state.errors.fetch_add(1, Ordering::Relaxed);
    }
    let _ = rt::sleep_ms(self_proc, 20);

    let counter = state.counter.get();
    let sleeps = state.sleeps.load(Ordering::Relaxed);
    let degraded = state.degraded.load(Ordering::Relaxed);
    let errors = state.errors.load(Ordering::Relaxed);
    let done = state.done.load(Ordering::Relaxed);
    // SAFETY: SLOTS 是 'static 定长结构，主线程等待所有工人退出后写这九个槽。
    unsafe {
        let p = core::ptr::addr_of!(SLOTS) as *mut u64;
        core::ptr::write_volatile(p.add(1), counter);
        core::ptr::write_volatile(p.add(2), sleeps);
        core::ptr::write_volatile(p.add(3), degraded);
        core::ptr::write_volatile(p.add(4), errors);
        core::ptr::write_volatile(p.add(5), wrong_handle_rejected);
        core::ptr::write_volatile(p.add(6), event_timeout);
        core::ptr::write_volatile(p.add(7), u64::from(done));
        core::ptr::write_volatile(p.add(8), start_rejected);
    }

    let mut i = 0usize;
    while i < threads.len() {
        if threads[i] != 0 {
            let _ = rt::handle_close(threads[i]);
        }
        i += 1;
    }
    let _ = rt::handle_close(stack_vmo);
    let ok = counter == u64::from(THREADS * ITERS) && errors == 0 && done == THREADS;
    // 等父进程读完九个结果槽再退出：线程退出会释放它名下的地址空间映射。
    let mut spins = 0u32;
    loop {
        let released = unsafe {
            core::ptr::read_volatile((core::ptr::addr_of!(SLOTS) as *const u64).add(9))
        };
        if released != 0 || spins >= 20_000 {
            break;
        }
        let _ = rt::sleep_ms(self_proc, 1);
        spins += 1;
    }
    if ok && spins < 20_000 {
        rt::exit(0);
    }
    rt::exit(1)
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    rt::exit(2)
}
