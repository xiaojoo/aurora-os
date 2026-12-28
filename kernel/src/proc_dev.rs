//! ADR-890（S2.1 首片）：`/proc` 与 `/dev` 合成命名空间的内容层。
//!
//! ## 模块形状（为什么是顶层环外叶）
//!
//! 照 `taskmon`（ADR-829）先例：只读聚合既有内核快照，零堆、零锁、零 unsafe、
//! 不新增 syscall 号。出边只到 `memory`（mm/sysinfo）、`time`（clock）、
//! `diagnostics`（serial）；入边只来自 `capability`（handle 读/写票）与
//! `sched`（user 22 号的 grant 解析）。**storage 不引用本模块**：`fs_open` 只
//! 携带挂载表项与路径变体，节点解析在 capability/sched 层——否则
//! `storage -> proc_dev -> diagnostics/memory` 会把本模块并入环 A（登记表实测
//! `storage -> sched`、`sched -> capability` 都是既有边；ADR-044 基线只许环变瘦）。
//! `/proc/processes` 需要 `sched::proc`，会成 `sched -> capability -> proc_dev -> sched`
//! 三元环，延后到 S2.1b 另立 hook 设计。
//!
//! ## 内容语义
//!
//! - `/proc/version`：`AuroraOS <VERSION> x86_64\n`，VERSION 唯一来源
//!   `sysinfo::VERSION`（ADR-157），架构串与 `cmd_arch` 同一份字面量。
//! - `/proc/uptime`：`<sec>.<6位小数>\n`；未标定输出 `-1\n`（与 `cmd_uptime`
//!   同一条「不编数」约定）。
//! - `/proc/meminfo`：MemTotal/MemFree/MemUsed（kB）+ PageSize（B）四行，
//!   格式与 `cmd_meminfo` 逐字同形（数字右对齐宽 12 空格填充）。
//! - `/dev/null`：读 EOF；写全消费。
//! - `/dev/zero`：读填零；写全消费。
//! - `/dev/console`：写走串口会话 0（`serial::write_bytes_sid`）；读回 EOF
//!   （本片不偷 21 号的控制台输入，偏差记在 ADR-890 §一.4）。
//!
//! 文本全部按需生成进固定栈缓冲（≤128 B），读路径按 pos 窗口切片；stat size
//! 恒 0（Linux procfs/devfs 约定，调用方读到 EOF 为止）。

/// 命名空间号。**两份声明纪律**：`fs_open` 的 synth 分支用字面量 0/1 从挂载
/// 前缀推导 ns（storage 不引用本模块），这里是内容层的一份；两份必须一致，
/// `t_proc_dev_ns` 经真实 syscall 读回对账。
pub const NS_PROC: u8 = 0;
/// 见 [`NS_PROC`]。
pub const NS_DEV: u8 = 1;

/// `/proc` 目录节点。
pub const NODE_PROC_DIR: u8 = 0;
/// `/proc/version`。
pub const NODE_PROC_VERSION: u8 = 1;
/// `/proc/uptime`。
pub const NODE_PROC_UPTIME: u8 = 2;
/// `/proc/meminfo`。
pub const NODE_PROC_MEMINFO: u8 = 3;
/// `/dev` 目录节点。
pub const NODE_DEV_DIR: u8 = 4;
/// `/dev/null`。
pub const NODE_DEV_NULL: u8 = 5;
/// `/dev/zero`。
pub const NODE_DEV_ZERO: u8 = 6;
/// `/dev/console`。
pub const NODE_DEV_CONSOLE: u8 = 7;
/// `/proc/processes`（ADR-891）。
pub const NODE_PROC_PROCESSES: u8 = 8;

/// 写拒绝成因。读路径没有失败分支（生成恒有值）；写只有「节点只读」一种拒绝。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SynthError {
    /// 节点不接受写（/proc 文件与目录；/dev 的可写性由 [`writable`] 单独判）。
    ReadOnly,
}

// ---------------------------------------------------------------- ABI 记录编码
//
// 布局常量与 `fs_open::STAT_*`/`DIRENT_*` 同源（ADR-108 冻结 ABI），这里是内容层的
// **独立一份**（两份声明纪律，同 ns 字面量）；ktest 与宿主 check_proc_dev_ns 各用
// 第三份独立核对。编码放在本模块而不是 handle，是为了不增长 capability->storage
// 的环内站点（ADR-044 棘轮；ADR-890 §二）。

const STAT_MAGIC: u32 = 0x5346_5541; // "AUFS"
const STAT_RECORD_LEN: u16 = 48;
const STAT_VERSION: u8 = 1;
const STAT_KIND_FILE: u8 = 1;
const STAT_KIND_ROOT: u8 = 3;
const DIRENT_MAGIC: u32 = 0x4446_5541; // "AUFD"
const DIRENT_RECORD_LEN: u16 = 512;
const DIRENT_VERSION: u8 = 1;
const DIRENT_KIND_FILE: u8 = 1;
/// 合成后端标志（Aurora 是 0x80，合成用 0x40，置 b[12] 与 b[43]）。
pub const SYNTH_BACKEND_FLAG: u8 = 0x40;

fn put_u16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

/// 合成节点 StatV1：size 恒 0（Linux procfs/devfs 约定）；目录 kind=ROOT、文件 kind=FILE。
pub fn synth_stat_record(node: u8) -> [u8; 48] {
    let mut b = [0u8; 48];
    put_u32(&mut b, 0, STAT_MAGIC);
    put_u16(&mut b, 4, STAT_RECORD_LEN);
    b[6] = STAT_VERSION;
    let dir = is_dir(node);
    b[7] = if dir { STAT_KIND_ROOT } else { STAT_KIND_FILE };
    b[12] = SYNTH_BACKEND_FLAG | if dir { 0x10 } else { 0 };
    b[13] = name(node).len() as u8;
    b[43] = SYNTH_BACKEND_FLAG;
    b
}

/// 合成目录孩子 DirentV1：孩子全是文件；短名即全名（全 ≤12 字节），长名区空
/// （同 Aurora basename 填法）；size 恒 0。
pub fn synth_dirent_record(node: u8) -> [u8; 512] {
    let mut b = [0u8; 512];
    put_u32(&mut b, 0, DIRENT_MAGIC);
    put_u16(&mut b, 4, DIRENT_RECORD_LEN);
    b[6] = DIRENT_VERSION;
    b[7] = DIRENT_KIND_FILE;
    let nm = name(node).as_bytes();
    b[8] = nm.len() as u8;
    b[12] = SYNTH_BACKEND_FLAG;
    b[13] = SYNTH_BACKEND_FLAG;
    b[48..48 + nm.len()].copy_from_slice(nm);
    b
}

/// 精确路径解析。`sub` 是去掉挂载前缀后的路径（`/` = 目录自身）。
/// 未知路径返回 `None`（22 号据此回 `E_NOT_FOUND`）。
#[must_use]
pub fn lookup(ns: u8, sub: &str) -> Option<u8> {
    match (ns, sub) {
        (NS_PROC, "/") => Some(NODE_PROC_DIR),
        (NS_PROC, "/version") => Some(NODE_PROC_VERSION),
        (NS_PROC, "/uptime") => Some(NODE_PROC_UPTIME),
        (NS_PROC, "/meminfo") => Some(NODE_PROC_MEMINFO),
        (NS_PROC, "/processes") => Some(NODE_PROC_PROCESSES),
        (NS_DEV, "/") => Some(NODE_DEV_DIR),
        (NS_DEV, "/null") => Some(NODE_DEV_NULL),
        (NS_DEV, "/zero") => Some(NODE_DEV_ZERO),
        (NS_DEV, "/console") => Some(NODE_DEV_CONSOLE),
        _ => None,
    }
}

/// 目录节点判定（stat kind 与目录写拒绝用）。
#[must_use]
pub fn is_dir(node: u8) -> bool {
    matches!(node, NODE_PROC_DIR | NODE_DEV_DIR)
}

/// 节点名（stat b[13] 名长与 dirent 短名用）。目录用挂载基名。
#[must_use]
pub fn name(node: u8) -> &'static str {
    match node {
        NODE_PROC_DIR => "proc",
        NODE_PROC_VERSION => "version",
        NODE_PROC_UPTIME => "uptime",
        NODE_PROC_MEMINFO => "meminfo",
        NODE_PROC_PROCESSES => "processes",
        NODE_DEV_DIR => "dev",
        NODE_DEV_NULL => "null",
        NODE_DEV_ZERO => "zero",
        NODE_DEV_CONSOLE => "console",
        _ => "",
    }
}

/// 节点是否接受写（只有三个 /dev 字符设备）。目录与 /proc 文件恒 false。
#[must_use]
pub fn writable(node: u8) -> bool {
    matches!(node, NODE_DEV_NULL | NODE_DEV_ZERO | NODE_DEV_CONSOLE)
}

/// 目录推进：按固定顺序返回第 `skipped` 个孩子；越界返回 `None`（EOF）。
/// 顺序固定是判据的一部分（readdir 名单逐格对账）。
#[must_use]
pub fn dir_next(node: u8, skipped: u16) -> Option<u8> {
    const PROC_KIDS: [u8; 4] = [NODE_PROC_VERSION, NODE_PROC_UPTIME, NODE_PROC_MEMINFO, NODE_PROC_PROCESSES];
    const DEV_KIDS: [u8; 3] = [NODE_DEV_NULL, NODE_DEV_ZERO, NODE_DEV_CONSOLE];
    let kids: &[u8] = match node {
        NODE_PROC_DIR => &PROC_KIDS,
        NODE_DEV_DIR => &DEV_KIDS,
        _ => return None,
    };
    kids.get(skipped as usize).copied()
}

/// 读：把节点内容在 `[pos, pos+dst.len())` 的窗口填进 `dst`，返回实际字节数
/// （0 = EOF）。`disk` 参数不存在——合成后端不发块 IO。
pub fn read(node: u8, pos: u64, dst: &mut [u8]) -> usize {
    match node {
        NODE_DEV_NULL | NODE_DEV_CONSOLE => 0,
        NODE_DEV_ZERO => {
            for b in dst.iter_mut() {
                *b = 0;
            }
            dst.len()
        }
        NODE_PROC_VERSION => {
            let (b, n) = version_text();
            window(&b[..n], pos, dst)
        }
        NODE_PROC_UPTIME => {
            let (b, n) = uptime_text();
            window(&b[..n], pos, dst)
        }
        NODE_PROC_MEMINFO => {
            let (b, n) = meminfo_text();
            window(&b[..n], pos, dst)
        }
        NODE_PROC_PROCESSES => processes_read(pos, dst),
        _ => 0,
    }
}

/// 写：null/zero 全消费；console 走串口会话 0；其余节点拒绝。
pub fn write(node: u8, src: &[u8]) -> Result<usize, SynthError> {
    match node {
        NODE_DEV_NULL | NODE_DEV_ZERO => Ok(src.len()),
        NODE_DEV_CONSOLE => Ok(crate::serial::write_bytes_sid(0, src)),
        _ => Err(SynthError::ReadOnly),
    }
}

// ---------------------------------------------------------------- ADR-891：/proc/processes
//
// **为什么是注入而不是直接依赖 sched**：登记表实测 `sched -> capability` 是既有
// 环内边，若 `proc_dev -> sched` 则成 `sched -> capability -> proc_dev -> sched`
// 三元环（ADR-044 基线只许环变瘦）。Once 槽把编译期边降为 `proc_dev -> once`
// （环外叶，ADR-760 先例）；provider 由 integration 在启动早期写一次。

/// 进程观测行（内容层定义，sched 适配器填充）。字段语义同 `sched::proc::ProcInfo`
/// 的整数观测子集；名字不在内（taskmon 的名字是合成的，不搬）。
#[derive(Debug, Clone, Copy)]
pub struct ProcRow {
    /// 进程槽号。
    pub pid: u16,
    /// 世代（ABA 防护）。
    pub gen: u32,
    /// 线程数。
    pub threads: u16,
    /// 所属 Job 槽。
    pub job: u16,
    /// 已终止待收（zombie）。
    pub terminated: bool,
    /// 退出码（terminated 时有意义）。
    pub exit_code: u32,
    /// 父进程槽（NO_PROC = 0xFFFF）。
    pub parent: u16,
}

/// 逐槽查进程：`fn(slot) -> Option<ProcRow>`，None = 空槽。
pub type ProcProvider = fn(usize) -> Option<ProcRow>;

/// 启动期写一次、之后只读（写发生在任何读者出现之前：`stage_root_arg_mount`，
/// 单核启动期、AP 未释放）——符合 Once 不变量（ADR-760）。
static PROC_SOURCE: crate::once::Once<(usize, ProcProvider)> = crate::once::Once::new();

/// 安装 provider（槽数 + 逐槽查函数）。重复安装回 false（Once `init` 语义，不静默覆盖）。
pub fn install_proc_provider(slots: usize, f: ProcProvider) -> bool {
    PROC_SOURCE.init((slots, f)).is_ok()
}

/// 表头（Aurora 自有观测文件，Linux 无此路径，不承诺兼容）。
const PROC_HEADER: &[u8] = b"PID GEN THREADS JOB STATE EXIT PARENT\n";

/// `/proc/processes`：表头 + 每个活进程一行。每次读整表重生成（Linux seq_file
/// 同形，成本与 27 号枚举同量级）；provider 未安装 → EOF（proc-dev 档 boot 必安装，
/// ktest 以非空为判据）。
fn processes_read(pos: u64, dst: &mut [u8]) -> usize {
    let Some(&(slots, provider)) = PROC_SOURCE.get() else { return 0 };
    let mut cursor: u64 = 0;
    let mut produced = 0usize;
    stream_emit(PROC_HEADER, &mut cursor, pos, dst, &mut produced);
    let mut idx = 0usize;
    while idx < slots && produced < dst.len() {
        if let Some(r) = provider(idx) {
            let (line, n) = proc_line(&r);
            stream_emit(&line[..n], &mut cursor, pos, dst, &mut produced);
        }
        idx += 1;
    }
    produced
}

/// 单行：`<pid> <gen> <threads> <job> live|zombie <exit> <parent>\n`。
/// 上界 5+1+10+1+5+1+5+1+6+1+10+1+5+1 = 54 ≤ 96。
fn proc_line(r: &ProcRow) -> ([u8; 96], usize) {
    let mut b = [0u8; 96];
    let mut o = put_dec(&mut b, 0, u64::from(r.pid), 0);
    o = put_str(&mut b, o, b" ");
    o = put_dec(&mut b, o, u64::from(r.gen), 0);
    o = put_str(&mut b, o, b" ");
    o = put_dec(&mut b, o, u64::from(r.threads), 0);
    o = put_str(&mut b, o, b" ");
    o = put_dec(&mut b, o, u64::from(r.job), 0);
    o = put_str(&mut b, o, b" ");
    let state: &[u8] = if r.terminated { b"zombie" } else { b"live" };
    o = put_str(&mut b, o, state);
    o = put_str(&mut b, o, b" ");
    o = put_dec(&mut b, o, u64::from(r.exit_code), 0);
    o = put_str(&mut b, o, b" ");
    o = put_dec(&mut b, o, u64::from(r.parent), 0);
    o = put_str(&mut b, o, b"\n");
    (b, o)
}

/// 流式窗口：text 占全局字节 `[cursor, cursor+len)`，与读窗 `[pos, pos+dst.len())`
/// 取交集写进 dst；cursor 推进到 text 末尾。
fn stream_emit(text: &[u8], cursor: &mut u64, pos: u64, dst: &mut [u8], produced: &mut usize) {
    let start = *cursor;
    let end = start + text.len() as u64;
    *cursor = end;
    let want_lo = pos + *produced as u64;
    let want_hi = pos + dst.len() as u64;
    let lo = start.max(want_lo);
    let hi = end.min(want_hi);
    if hi > lo {
        let n = (hi - lo) as usize;
        let src_off = (lo - start) as usize;
        // dst 下标是绝对的：lo - pos（= produced + 窗内偏移）。写 want_lo 会把后续行叠在表头上。
        let dst_off = (lo - pos) as usize;
        dst[dst_off..dst_off + n].copy_from_slice(&text[src_off..src_off + n]);
        *produced += n;
    }
}

// ---------------------------------------------------------------- 文本生成（固定栈缓冲）

fn put_str(buf: &mut [u8], off: usize, s: &[u8]) -> usize {
    let mut o = off;
    for &c in s {
        if let Some(d) = buf.get_mut(o) {
            *d = c;
        }
        o += 1;
    }
    o
}

/// 右对齐到 `width` 列、左侧补空格（与 `Em::uw` 同形）。返回写入末端偏移。
fn put_dec(buf: &mut [u8], off: usize, v: u64, width: usize) -> usize {
    let mut tmp = [0u8; 20];
    let mut n = 0usize;
    let mut x = v;
    if x == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        while x > 0 && n < 20 {
            tmp[n] = b'0' + (x % 10) as u8;
            x /= 10;
            n += 1;
        }
    }
    let mut o = off;
    let mut pad = width.saturating_sub(n);
    while pad > 0 {
        if let Some(d) = buf.get_mut(o) {
            *d = b' ';
        }
        o += 1;
        pad -= 1;
    }
    while n > 0 {
        n -= 1;
        if let Some(d) = buf.get_mut(o) {
            *d = tmp[n];
        }
        o += 1;
    }
    o
}

/// 零填充到 `width` 列（与 `Em::u0` 同形，uptime 小数部分用）。
fn put_dec0(buf: &mut [u8], off: usize, v: u64, width: usize) -> usize {
    let mut tmp = [0u8; 20];
    let mut n = 0usize;
    let mut x = v;
    loop {
        tmp[n] = b'0' + (x % 10) as u8;
        x /= 10;
        n += 1;
        if x == 0 || n == 20 {
            break;
        }
    }
    let mut o = off;
    let mut pad = width.saturating_sub(n);
    while pad > 0 {
        if let Some(d) = buf.get_mut(o) {
            *d = b'0';
        }
        o += 1;
        pad -= 1;
    }
    while n > 0 {
        n -= 1;
        if let Some(d) = buf.get_mut(o) {
            *d = tmp[n];
        }
        o += 1;
    }
    o
}

/// `AuroraOS <VERSION> x86_64\n`。上界 9+15+8=32 ≤ 64。
fn version_text() -> ([u8; 64], usize) {
    let mut b = [0u8; 64];
    let mut o = put_str(&mut b, 0, b"AuroraOS ");
    o = put_str(&mut b, o, crate::sysinfo::VERSION);
    o = put_str(&mut b, o, b" x86_64\n");
    (b, o)
}

/// `<sec>.<6位小数>\n`；未标定 `-1\n`（不编数）。上界 20+1+6+1=28 ≤ 32。
fn uptime_text() -> ([u8; 32], usize) {
    let mut b = [0u8; 32];
    match crate::clock::uptime_micros() {
        Some(us) => {
            let mut o = put_dec(&mut b, 0, us / 1_000_000, 0);
            o = put_str(&mut b, o, b".");
            o = put_dec0(&mut b, o, us % 1_000_000, 6);
            o = put_str(&mut b, o, b"\n");
            (b, o)
        }
        None => {
            let o = put_str(&mut b, 0, b"-1\n");
            (b, o)
        }
    }
}

/// 四行 meminfo，格式与 `cmd_meminfo` 逐字同形。上界 25+24+24+24=97 ≤ 128。
fn meminfo_text() -> ([u8; 128], usize) {
    let mut b = [0u8; 128];
    let total = crate::mm::total_frames() as u64;
    let free = crate::mm::free_frames() as u64;
    let used = total.saturating_sub(free);
    let page = crate::mm::PAGE as u64;
    let kb = |p: u64| p.saturating_mul(page) / 1024;
    let mut o = put_str(&mut b, 0, b"MemTotal:");
    o = put_dec(&mut b, o, kb(total), 12);
    o = put_str(&mut b, o, b" kB\n");
    o = put_str(&mut b, o, b"MemFree:");
    o = put_dec(&mut b, o, kb(free), 12);
    o = put_str(&mut b, o, b" kB\n");
    o = put_str(&mut b, o, b"MemUsed:");
    o = put_dec(&mut b, o, kb(used), 12);
    o = put_str(&mut b, o, b" kB\n");
    o = put_str(&mut b, o, b"PageSize:");
    o = put_dec(&mut b, o, page, 12);
    o = put_str(&mut b, o, b" B\n");
    (b, o)
}

/// 取 `text` 在 `[pos, pos+dst.len())` 的窗口。pos 越 EOF 回 0。
fn window(text: &[u8], pos: u64, dst: &mut [u8]) -> usize {
    let start = (pos.min(text.len() as u64)) as usize;
    let n = dst.len().min(text.len() - start);
    dst[..n].copy_from_slice(&text[start..start + n]);
    n
}