//! ADR-279：有界内核 Pipe。状态原子量供等待谓词读取，缓冲与游标由 RANK_PIPE 保护。

use crate::sync::{IrqSpinLock, LockRank, RANK_HANDLE};
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};

pub const MAX_PIPES: usize = 16;
pub const PIPE_CAPACITY: usize = 4096;
pub const O_NONBLOCK: u32 = 0x800;
pub const RANK_PIPE: LockRank = LockRank(19);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PipeId {
    pub slot: u8,
    pub gen: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipeError {
    NoSuch,
    Exhausted,
    Invalid,
    WrongEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    Data(usize),
    Eof,
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteOutcome {
    Written(usize),
    Broken,
    Full,
}

struct PipeState {
    used: AtomicBool,
    gen: AtomicU32,
    readers: AtomicU16,
    writers: AtomicU16,
    read_ready: AtomicBool,
    write_ready: AtomicBool,
    nonblock: AtomicBool,
}

impl PipeState {
    const fn new() -> Self {
        Self {
            used: AtomicBool::new(false),
            gen: AtomicU32::new(0),
            readers: AtomicU16::new(0),
            writers: AtomicU16::new(0),
            read_ready: AtomicBool::new(false),
            write_ready: AtomicBool::new(false),
            nonblock: AtomicBool::new(false),
        }
    }

    fn matches(&self, id: PipeId) -> bool {
        self.used.load(Ordering::Acquire) && self.gen.load(Ordering::Acquire) == id.gen
    }
}

struct PipeInner {
    buf: [u8; PIPE_CAPACITY],
    head: usize,
    len: usize,
}

impl PipeInner {
    const fn new() -> Self {
        Self { buf: [0; PIPE_CAPACITY], head: 0, len: 0 }
    }
}

static STATE: [PipeState; MAX_PIPES] = [const { PipeState::new() }; MAX_PIPES];
static INNER: IrqSpinLock<[PipeInner; MAX_PIPES]> = IrqSpinLock::new(
    RANK_PIPE,
    [const { PipeInner::new() }; MAX_PIPES],
);
static READS: AtomicU64 = AtomicU64::new(0);
static WRITES: AtomicU64 = AtomicU64::new(0);
static READ_WAKES: AtomicU64 = AtomicU64::new(0);
static WRITE_WAKES: AtomicU64 = AtomicU64::new(0);

fn state(id: PipeId) -> Option<&'static PipeState> {
    STATE.get(id.slot as usize).filter(|s| s.matches(id))
}

pub fn create(nonblock: bool) -> Result<PipeId, PipeError> {
    let mut g = INNER.lock();
    let slot = (0..MAX_PIPES).find(|&i| !STATE[i].used.load(Ordering::Acquire))
        .ok_or(PipeError::Exhausted)?;
    let prev = STATE[slot].gen.load(Ordering::Relaxed);
    let gen = if prev == u32::MAX { 1 } else { prev + 1 };
    g.get()[slot] = PipeInner::new();
    let s = &STATE[slot];
    s.gen.store(gen, Ordering::Release);
    s.readers.store(1, Ordering::Release);
    s.writers.store(1, Ordering::Release);
    s.read_ready.store(false, Ordering::Release);
    s.write_ready.store(true, Ordering::Release);
    s.nonblock.store(nonblock, Ordering::Release);
    s.used.store(true, Ordering::Release);
    Ok(PipeId { slot: slot as u8, gen })
}

pub fn abort(id: PipeId) {
    let mut g = INNER.lock();
    if let Some(s) = STATE.get(id.slot as usize).filter(|s| s.matches(id)) {
        s.readers.store(0, Ordering::Release);
        s.writers.store(0, Ordering::Release);
        s.read_ready.store(false, Ordering::Release);
        s.write_ready.store(false, Ordering::Release);
        s.used.store(false, Ordering::Release);
    }
    drop(g);
    wake_readers();
    wake_writers();
}

pub fn live(id: PipeId, end: End) -> bool {
    let Some(s) = state(id) else { return false };
    match end {
        End::Read => s.readers.load(Ordering::Acquire) != 0,
        End::Write => s.writers.load(Ordering::Acquire) != 0,
    }
}

pub fn retain(id: PipeId, end: End) -> bool {
    let mut g = INNER.lock();
    let Some(s) = STATE.get(id.slot as usize).filter(|s| s.matches(id)) else { return false };
    let n = match end {
        End::Read => s.readers.load(Ordering::Relaxed),
        End::Write => s.writers.load(Ordering::Relaxed),
    };
    if n == u16::MAX { return false; }
    match end {
        End::Read => s.readers.store(n + 1, Ordering::Release),
        End::Write => s.writers.store(n + 1, Ordering::Release),
    }
    let _ = g;
    true
}

pub fn release(id: PipeId, end: End) -> bool {
    let mut g = INNER.lock();
    let Some(s) = STATE.get(id.slot as usize).filter(|s| s.matches(id)) else { return false };
    let (n, last) = match end {
        End::Read => {
            let n = s.readers.load(Ordering::Relaxed);
            if n == 0 { return false; }
            s.readers.store(n - 1, Ordering::Release);
            if n == 1 { s.write_ready.store(true, Ordering::Release); }
            (n, n == 1)
        }
        End::Write => {
            let n = s.writers.load(Ordering::Relaxed);
            if n == 0 { return false; }
            s.writers.store(n - 1, Ordering::Release);
            if n == 1 { s.read_ready.store(true, Ordering::Release); }
            (n, n == 1)
        }
    };
    let _ = n;
    let free = last && s.readers.load(Ordering::Relaxed) == 0 && s.writers.load(Ordering::Relaxed) == 0;
    if free { s.used.store(false, Ordering::Release); }
    drop(g);
    match end {
        End::Read => wake_writers(),
        End::Write => wake_readers(),
    }
    if free { wake_readers(); wake_writers(); true } else { last }
}

pub fn read_ready(id: PipeId) -> bool {
    state(id).is_some_and(|s| s.read_ready.load(Ordering::Acquire) || s.writers.load(Ordering::Acquire) == 0)
}

pub fn write_ready(id: PipeId) -> bool {
    state(id).is_some_and(|s| s.write_ready.load(Ordering::Acquire) || s.readers.load(Ordering::Acquire) == 0)
}

pub fn is_nonblock(id: PipeId) -> Result<bool, PipeError> {
    let mut g = INNER.lock();
    let s = STATE.get(id.slot as usize).filter(|s| s.matches(id)).ok_or(PipeError::NoSuch)?;
    let value = s.nonblock.load(Ordering::Acquire);
    let _ = g;
    Ok(value)
}

pub fn set_nonblock(id: PipeId, on: bool) -> Result<(), PipeError> {
    let mut g = INNER.lock();
    let s = STATE.get(id.slot as usize).filter(|s| s.matches(id)).ok_or(PipeError::NoSuch)?;
    s.nonblock.store(on, Ordering::Release);
    let _ = g;
    Ok(())
}

pub fn read(id: PipeId, end: End, dst: &mut [u8]) -> Result<ReadOutcome, PipeError> {
    if end != End::Read { return Err(PipeError::WrongEnd); }
    let mut g = INNER.lock();
    let Some(s) = STATE.get(id.slot as usize).filter(|s| s.matches(id)) else { return Err(PipeError::NoSuch) };
    let inner = &mut g.get()[id.slot as usize];
    if inner.len == 0 {
        return if s.writers.load(Ordering::Acquire) == 0 { Ok(ReadOutcome::Eof) } else { Ok(ReadOutcome::Empty) };
    }
    let n = dst.len().min(inner.len);
    let mut i = 0usize;
    while i < n {
        let at = (inner.head + i) % PIPE_CAPACITY;
        if let (Some(d), Some(src)) = (dst.get_mut(i), inner.buf.get(at)) { *d = *src; }
        i += 1;
    }
    inner.head = (inner.head + n) % PIPE_CAPACITY;
    inner.len -= n;
    s.read_ready.store(inner.len != 0, Ordering::Release);
    s.write_ready.store(true, Ordering::Release);
    drop(g);
    READS.fetch_add(1, Ordering::Relaxed);
    WRITE_WAKES.fetch_add(1, Ordering::Relaxed);
    wake_writers();
    Ok(ReadOutcome::Data(n))
}

pub fn write(id: PipeId, end: End, src: &[u8]) -> Result<WriteOutcome, PipeError> {
    if end != End::Write { return Err(PipeError::WrongEnd); }
    if src.len() > PIPE_CAPACITY { return Err(PipeError::Invalid); }
    let mut g = INNER.lock();
    let Some(s) = STATE.get(id.slot as usize).filter(|s| s.matches(id)) else { return Err(PipeError::NoSuch) };
    if s.readers.load(Ordering::Acquire) == 0 { return Ok(WriteOutcome::Broken); }
    let inner = &mut g.get()[id.slot as usize];
    let free = PIPE_CAPACITY - inner.len;
    if src.len() > free { return Ok(WriteOutcome::Full); }
    let tail = (inner.head + inner.len) % PIPE_CAPACITY;
    let mut i = 0usize;
    while i < src.len() {
        let at = (tail + i) % PIPE_CAPACITY;
        if let (Some(d), Some(v)) = (inner.buf.get_mut(at), src.get(i)) { *d = *v; }
        i += 1;
    }
    inner.len += src.len();
    s.write_ready.store(inner.len != PIPE_CAPACITY, Ordering::Release);
    s.read_ready.store(true, Ordering::Release);
    drop(g);
    WRITES.fetch_add(1, Ordering::Relaxed);
    READ_WAKES.fetch_add(1, Ordering::Relaxed);
    wake_readers();
    Ok(WriteOutcome::Written(src.len()))
}

pub fn wake_readers() {
    if let Some(q) = crate::sync::wait_queue(8) { q.wake_all(); }
}

pub fn wake_writers() {
    if let Some(q) = crate::sync::wait_queue(9) { q.wake_all(); }
}

pub fn stats() -> (u64, u64, u64, u64, usize) {
    let live = STATE.iter().filter(|s| s.used.load(Ordering::Acquire)).count();
    (
        READS.load(Ordering::Relaxed),
        WRITES.load(Ordering::Relaxed),
        READ_WAKES.load(Ordering::Relaxed),
        WRITE_WAKES.load(Ordering::Relaxed),
        live,
    )
}

pub fn reset_all() {
    let mut g = INNER.lock();
    for s in &STATE {
        s.readers.store(0, Ordering::Release);
        s.writers.store(0, Ordering::Release);
        s.read_ready.store(false, Ordering::Release);
        s.write_ready.store(false, Ordering::Release);
        s.used.store(false, Ordering::Release);
    }
    let _ = g;
}

pub const _LOCK_ORDER_GUARD: () = assert!(RANK_PIPE.0 < RANK_HANDLE.0);
