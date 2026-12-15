//! A3：外部 ELF 的**装载与启动**编排层（ADR-131）。
//!
//! 把一条链路收进一个函数：22/25 号读文件 → [`crate::elf`] 解析 + 逐段 VMO →
//! 14 号铺进子 AS → 栈页 / SI 页 → 11/15/16 启动 → 17 号取退出码。
//!
//! **这一层不认"命令"**：路径怎么来（argv、`PATH` 搜索、内置表）是调用方的事，
//! 本模块只回答"给一条卷上路径，能不能把它跑起来、退出码是多少"。
//! 内核侧机制一个字没动：全部用既有号（22/25/12/13/14/11/15/16/17）。
//!
//! 缓冲区全部静态（4 KiB 头块/顺序读块）；用户态单线程，没有并发窗口。

use crate::elf::{self, Image, PAGE};
use crate::{
    file_open, file_read, file_stat, handle_close, handle_dup, proc_reap, process_create,
    process_kill, process_start, process_wait, thread_create, vmo_create, vmo_map, vmo_write, Handle, RTError,
    RIGHT_READ, RIGHT_CREATE, RIGHT_DUP, RIGHT_TRANSFER, RIGHT_WRITE, ROLE_JOB, ROLE_LOG, MAX_STARTUP_HANDLES,
    WAIT_MAX_MS,
};

/// 顺序读块大小（也是头块大小）：4 KiB 够放 e_ehdr(64) + 16 条 phdr(56)。
pub const CHUNK: usize = 4096;

/// SI 页里描述表的起始偏移（ADR-075 / ADR-130 的同一组数）。
const SI_OFF_HANDLES: usize = 24;
/// 一条描述的字节数。
const SI_DESC_BYTES: usize = 16;
/// 头 24 字节（魔数/ABI 版本/nhandles）。
const SI_HDR: usize = SI_OFF_HANDLES;
/// `SI_MAGIC`（"AURO"）。
const SI_MAGIC: [u8; 4] = [0x4F, 0x52, 0x55, 0x41];
// ABI minor **取运行期**的值（`abi_info` 的高 8 位）：内核 16 号按 `minor == ABI_MINOR`
// 逐位相等校验，写死的 12 在 ABI 0.13/0.14 上会被拒成 -1（合并时实测，与 execprobe 同因）。

/// 静态读块。**为什么放在库里而不是调用方传**：调用方（shell）的栈只有一页，
/// 4 KiB 局部数组会把栈顶穿出去（execprobe 实测过 #PF `cr2=0x...4ff8 err=0x6`）；
/// 也省得每个调用方各写一份 `static mut` + `addr_of!`。单线程用户程序，无并发窗口。
static mut CHUNK_BUF: [u8; CHUNK] = [0u8; CHUNK];

/// 取静态读块。**唯一借出方**是本模块的顺序读循环。
///
/// # Safety（内部）
/// 由本模块独占：`load` 在同一时刻只可能被同一个单线程程序调用一次。
pub(crate) fn chunk() -> &'static mut [u8] {
    let p: *mut u8;
    // SAFETY: `lea` 只算地址不访存；取址走 **RIP 相对**，因为 `.bss` 在 4 GiB 之上，
    // `addr_of_mut!` 会退化成 `R_X86_64_32S` 绝对重定位（实测：shell 链接 runtime 时
    // 三处 `references section '.bss....CHUNK_BUF'` out of range）。
    // 切片本身由本模块独占（见上面 CHUNK_BUF 的注释）。
    unsafe {
        core::arch::asm!(
            "lea {}, [rip + {sym}]",
            out(reg) p,
            sym = sym CHUNK_BUF,
            options(nomem, nostack, preserves_flags)
        );
        core::slice::from_raw_parts_mut(p, CHUNK)
    }
}

/// 往 `b[off..off+4]` 写一个小端 u32（越界静默不写下标——缓冲区都是定长常量）。
fn put_u32(b: &mut [u8], off: usize, v: u32) {
    let mut i = 0usize;
    while i < 4 {
        match b.get_mut(off + i) {
            Some(s) => *s = (v >> (i * 8)) as u8,
            None => return,
        }
        i += 1;
    }
}

/// 往 `b[off..off+8]` 写一个小端 u64。
fn put_u64(b: &mut [u8], off: usize, v: u64) {
    let mut i = 0usize;
    while i < 8 {
        match b.get_mut(off + i) {
            Some(s) => *s = (v >> (i * 8)) as u8,
            None => return,
        }
        i += 1;
    }
}

/// 一份装载好的镜像：段表 + 每段的 VMO 句柄（父暂持，16 号 `adopt_asmaps` 转给子线程）。
pub struct Loaded {
    /// 已校验的 ELF 段表与入口/栈顶。
    pub img: Image,
    /// 每段一个 VMO（`img.nseg` 个有效）。
    pub segs: [Handle; elf::MAX_SEGS],
    /// 实际读到的文件字节数（判据用：与 25 号 stat 的 size 对账）。
    pub bytes: u64,
}

/// 读卷上一个 ELF 并装进 VMO（**不启动**）。
///
/// 无 24 号 seek 的构建也能用：顺序读块 + 按段过滤（[`elf::write_chunk`]）。
pub fn load(path: &[u8]) -> Result<Loaded, RTError> {
    let fh = file_open(path, 0)?;
    let r = load_inner(fh);
    // 无论成败都在这里关文件句柄：内层不再各自 `handle_close(fh)`，避免漏关或双关。
    let _ = handle_close(fh);
    r
}

/// 关掉一组段 VMO（`n` = 实际段数）。失败回滚与 `run` 的成功后清理共用；
/// 逐个关、忽略单个失败（回滚不能因为一个坏句柄漏掉其余的）。
pub fn close_segs(segs: &[Handle; elf::MAX_SEGS], n: usize) {
    let mut i = 0usize;
    while i < n && i < elf::MAX_SEGS {
        if let Some(h) = segs.get(i) {
            let _ = handle_close(*h);
        }
        i += 1;
    }
}

fn load_inner(fh: Handle) -> Result<Loaded, RTError> {
    let st = match file_stat(fh) {
        Ok(s) => s,
        Err(e) => return Err(e),
    };
    let buf = chunk();
    let n = match file_read(fh, buf) {
        Ok(n) => n,
        Err(e) => return Err(e),
    };
    // 解析（段界校验按**整文件**长度，头块只是文件的一段）。
    let img = {
        let head = match buf.get(..n) {
            Some(h) => h,
            None => {
                return Err(RTError::INVALID);
            }
        };
        match elf::parse(head, st.size() as u64) {
            Ok(i) => i,
            Err(e) => return Err(e),
        }
    };
    let (segs, _) = match elf::create_seg_vmos(&img) {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    // 头块里属于段的内容先写一遍，再顺序读剩余块。
    {
        let head = match buf.get(..n) {
            Some(h) => h,
            None => {
                close_segs(&segs, img.nseg);
                return Err(RTError::INVALID);
            }
        };
        if let Err(e) = elf::write_chunk(&img, &segs, head, 0) {
            close_segs(&segs, img.nseg);
            return Err(e);
        }
    }
    let mut off = n as u64;
    let mut total = n as u64;
    loop {
        let k = match file_read(fh, chunk()) {
            Ok(k) => k,
            Err(e) => {
                close_segs(&segs, img.nseg);
                return Err(e);
            }
        };
        if k == 0 {
            break;
        }
        let part = match chunk().get(..k) {
            Some(p) => p,
            None => {
                close_segs(&segs, img.nseg);
                return Err(RTError::INVALID);
            }
        };
        if let Err(e) = elf::write_chunk(&img, &segs, part, off) {
            close_segs(&segs, img.nseg);
            return Err(e);
        }
        off += k as u64;
        total += k as u64;
    }
    Ok(Loaded { img, segs, bytes: total })
}

/// 启动时显式传递的一条句柄描述。
#[derive(Clone, Copy)]
pub struct SpawnHandle {
    pub role: u32,
    pub handle: Handle,
    pub rights: u32,
}

/// `posix_spawn` 的最小 Aurora 形态：完整 argv 与显式句柄，不继承 ambient 权限。
pub struct SpawnAttr<'a> {
    pub argv: &'a [&'a [u8]],
    pub handles: &'a [SpawnHandle],
    pub stack_pages: usize,
}

fn close_owned(own: &[Handle]) {
    for h in own {
        if *h != 0 {
            let _ = handle_close(*h);
        }
    }
}

/// 把装好的镜像启动成一个新进程，返回 Proc 句柄。
pub fn launch(l: &Loaded, console: Handle, job: Handle, argv0: &[u8]) -> Result<Handle, RTError> {
    launch_args(l, console, job, &[argv0])
}

/// 同 [`launch`]，但传递完整 argv（含 argv[0]）。
pub fn launch_args(l: &Loaded, console: Handle, job: Handle, argv: &[&[u8]]) -> Result<Handle, RTError> {
    let handles = [SpawnHandle {
        role: ROLE_LOG,
        handle: console,
        rights: RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER,
    }];
    let proc = process_create(job)?;
    let mut own = [0u64; 4];
    let r = start_inner(l, argv, &handles, proc, 1, &mut own);
    close_owned(&own);
    if r.is_err() {
        let _ = process_kill(proc);
        let _ = wait_exit(proc, 1_000);
        let _ = proc_reap(proc);
        // 失败路径同样要关：这条路上的句柄也没人接手（与 `wait_and_reap` 同一条口径）。
        let _ = handle_close(proc);
    }
    r
}

/// 消费已装载镜像并显式传递 argv/句柄；成功后父侧段 VMO 全部关闭。
pub fn spawn(l: Loaded, job: Handle, attr: &SpawnAttr<'_>) -> Result<Handle, RTError> {
    let r = spawn_ref(&l, job, attr);
    close_segs(&l.segs, l.img.nseg);
    r
}

/// 借用已装载镜像启动子进程；段 VMO 仍由调用方持有，可在压力测试中复用。
pub fn spawn_ref(l: &Loaded, job: Handle, attr: &SpawnAttr<'_>) -> Result<Handle, RTError> {
    if attr.handles.len() > MAX_STARTUP_HANDLES {
        return Err(RTError::TOOLONG);
    }
    let proc = match process_create(job) {
        Ok(p) => p,
        Err(e) => return Err(e),
    };
    let mut own = [0u64; MAX_STARTUP_HANDLES + 3];
    let r = start_inner(l, attr.argv, attr.handles, proc, attr.stack_pages, &mut own);
    close_owned(&own);
    if r.is_err() {
        let _ = process_kill(proc);
        let _ = wait_exit(proc, 1_000);
        let _ = proc_reap(proc);
        // 失败路径同样要关：这条路上的句柄也没人接手（与 `wait_and_reap` 同一条口径）。
        let _ = handle_close(proc);
    }
    r
}

fn start_inner(
    l: &Loaded,
    argv: &[&[u8]],
    handles: &[SpawnHandle],
    proc: Handle,
    stack_pages: usize,
    own: &mut [Handle],
) -> Result<Handle, RTError> {
    if handles.len() > MAX_STARTUP_HANDLES || own.len() < handles.len() + 3 || stack_pages == 0 || stack_pages > 16 {
        return Err(RTError::TOOLONG);
    }
    elf::map_segs(proc, &l.img, &l.segs)?;
    let stack_va = (l.img.stack_top - PAGE) + 4 * PAGE;
    let stack_top = stack_va + PAGE * stack_pages as u64;
    let stack_vmo = vmo_create(stack_pages)?;
    if let Some(s) = own.get_mut(0) { *s = stack_vmo; }
    vmo_map(proc, stack_vmo, stack_va, true, false)?;
    let si = vmo_create(1)?;
    if let Some(s) = own.get_mut(1) { *s = si; }
    let mut hdr = [0u8; SI_HDR];
    put_u32(&mut hdr, 0, u32::from_le_bytes(SI_MAGIC));
    hdr[4] = 0;
    hdr[5] = 0;
    hdr[6] = ((crate::abi_info() >> 16) & 0xFF) as u8;
    hdr[7] = 0;
    put_u32(&mut hdr, 8, handles.len() as u32);
    const ARGS_OFF: u64 = 280;
    const ARGS_CAP: usize = 512 - ARGS_OFF as usize;
    if argv.is_empty() || argv.iter().any(|a| a.is_empty()) {
        return Err(RTError::INVALID);
    }
    let mut args_len = 0usize;
    for a in argv {
        match args_len.checked_add(a.len() + 1) {
            Some(n) if n <= ARGS_CAP => args_len = n,
            _ => return Err(RTError::TOOLONG),
        }
    }
    put_u32(&mut hdr, 12, ARGS_OFF as u32);
    put_u32(&mut hdr, 16, args_len as u32);
    vmo_write(si, 0, &hdr)?;
    let mut off = ARGS_OFF;
    for a in argv {
        vmo_write(si, off, a)?;
        off += a.len() as u64;
        let nul = [0u8; 1];
        vmo_write(si, off, &nul)?;
        off += 1;
    }
    let mut i = 0usize;
    while i < handles.len() {
        let h = *handles.get(i).ok_or(RTError::INVALID)?;
        let dup = handle_dup(h.handle, h.rights)?;
        if let Some(slot) = own.get_mut(2 + i) { *slot = dup; }
        let mut desc = [0u8; SI_DESC_BYTES];
        put_u32(&mut desc, 0, h.role);
        put_u64(&mut desc, 8, dup);
        vmo_write(si, (SI_OFF_HANDLES + i * SI_DESC_BYTES) as u64, &desc)?;
        i += 1;
    }
    let si_va = stack_top + PAGE;
    let mapped = vmo_map(proc, si, si_va, false, false)?;
    let th = thread_create(proc, l.img.entry, stack_top, 0)?;
    if let Some(slot) = own.get_mut(2 + handles.len()) { *slot = th; }
    process_start(proc, th, si, mapped)?;
    Ok(proc)
}

/// 等一个进程收工，返回退出码（`None` = 超时）。
pub fn wait_exit(proc: Handle, timeout_ms: u64) -> Result<Option<u32>, RTError> {
    match process_wait(proc, timeout_ms)? {
        Some(o) => Ok(Some(o.exit_code)),
        None => Ok(None),
    }
}

/// 等结局并回收；`None` 表示超时且目标仍在运行。
pub fn wait_and_reap(proc: Handle, timeout_ms: u64) -> Result<Option<u32>, RTError> {
    match wait_exit(proc, timeout_ms)? {
        Some(code) => {
            proc_reap(proc)?;
            // **收尸之后就把句柄关掉**（2026-12-15，S5 每次重启漏 1 页的根因）。
            // 回收过的 Proc 只剩"名字"：内核侧对象已经销毁，句柄留着只会让调用方
            // 各自记得关——实测没人关，于是 `Supervisor::tick` 每次重启丢一个句柄，
            // 连带它引用的 1 页 VMO（`free_before != free_after` 的 10 帧差）。
            let _ = handle_close(proc);
            Ok(Some(code))
        }
        None => Ok(None),
    }
}

/// 为子进程复制 stdin/stdout/stderr；任一失败都关闭已建副本。
pub fn dup_stdio(console: Handle) -> Result<[Handle; 3], RTError> {
    let rights = RIGHT_READ | RIGHT_WRITE | RIGHT_DUP | RIGHT_TRANSFER;
    let a = match handle_dup(console, rights) {
        Ok(h) => h,
        Err(e) => return Err(e),
    };
    let b = match handle_dup(console, rights) {
        Ok(h) => h,
        Err(e) => { let _ = handle_close(a); return Err(e); }
    };
    let c = match handle_dup(console, rights) {
        Ok(h) => h,
        Err(e) => { let _ = handle_close(a); let _ = handle_close(b); return Err(e); }
    };
    Ok([a, b, c])
}

/// 读取小文件；超缓冲拒绝而不截断。
pub fn read_small(path: &[u8], buf: &mut [u8]) -> Result<usize, RTError> {
    let fh = file_open(path, 0)?;
    let st = match file_stat(fh) {
        Ok(s) => s,
        Err(e) => { let _ = handle_close(fh); return Err(e); }
    };
    if u64::from(st.size()) > buf.len() as u64 {
        let _ = handle_close(fh);
        return Err(RTError::TOOLONG);
    }
    let mut n = 0usize;
    let r = loop {
        if n == buf.len() { break Ok(n); }
        let rest = match buf.get_mut(n..) { Some(r) => r, None => break Err(RTError::INVALID) };
        match file_read(fh, rest) {
            Ok(0) => break Ok(n),
            Ok(k) => n += k,
            Err(e) => break Err(e),
        }
    };
    let _ = handle_close(fh);
    r
}

/// 启动 init 并把父 Job 显式转移给它；普通外部命令不走这条授权路径。
pub fn run_init(path: &[u8], console: Handle, job: Handle, timeout_ms: u64) -> Result<Option<u32>, RTError> {
    let l = load(path)?;
    let rights = RIGHT_READ | RIGHT_WRITE | RIGHT_DUP | RIGHT_TRANSFER;
    let handles = [
        SpawnHandle { role: ROLE_LOG, handle: console, rights },
        SpawnHandle { role: ROLE_JOB, handle: job, rights: RIGHT_READ | RIGHT_CREATE | RIGHT_DUP | RIGHT_TRANSFER },
    ];
    let attr = SpawnAttr { argv: &[path], handles: &handles, stack_pages: 4 };
    let proc = spawn(l, job, &attr)?;
    let mut remaining = timeout_ms;
    let r = loop {
        let slice = core::cmp::min(remaining, WAIT_MAX_MS);
        match wait_exit(proc, slice) {
            Ok(Some(code)) => break Ok(Some(code)),
            Ok(None) if remaining > slice => remaining -= slice,
            Ok(None) => break Ok(None),
            Err(e) => break Err(e),
        }
    };
    match r {
        Ok(Some(_)) => { let _ = proc_reap(proc); }
        Ok(None) | Err(_) => {
            let _ = process_kill(proc);
            let _ = wait_exit(proc, 1_000);
            let _ = proc_reap(proc);
        }
    }
    // 回收完就关句柄（见 `wait_and_reap` 那条注释）。
    let _ = handle_close(proc);
    r
}

/// 一步到位：装 + 起 + 等。返回退出码（`None` = 超时仍未收工）。
///
/// 超时返回 `None`，但会先终止并回收目标：与主流子进程超时 API 一致。
pub fn run(path: &[u8], console: Handle, job: Handle, timeout_ms: u64) -> Result<Option<u32>, RTError> {
    run_args(path, console, job, timeout_ms, &[path])
}

/// 同 [`run`]，但传递完整 argv（含 argv[0]）。
pub fn run_args(path: &[u8], console: Handle, job: Handle, timeout_ms: u64, argv: &[&[u8]]) -> Result<Option<u32>, RTError> {
    let l = load(path)?;
    let proc = match launch_args(&l, console, job, argv) {
        Ok(p) => p,
        Err(e) => {
            close_segs(&l.segs, l.img.nseg);
            return Err(e);
        }
    };
    close_segs(&l.segs, l.img.nseg);
    let r = wait_exit(proc, timeout_ms);
    match r {
        Ok(Some(_)) => { let _ = proc_reap(proc); }
        Ok(None) | Err(_) => {
            let _ = process_kill(proc);
            let _ = wait_exit(proc, 1_000);
            let _ = proc_reap(proc);
        }
    }
    // 回收完就关句柄（见 `wait_and_reap` 那条注释）。
    let _ = handle_close(proc);
    r
}
