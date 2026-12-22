//! A3：内置命令注册表——名字 → 处理器的唯一映射点。
//!
//! **为什么不是"函数指针静态表"**：镜像基址在 4 GiB 之上，`relocation-model=static`
//! 加小代码模型之下，凡是"把一个地址当作值"的形状——函数指针存进表、运行期变址
//! 读表、枚举 `match` 降成的跳转表——都会退化成 `R_X86_64_32S` 绝对重定位，
//! 链接期就炸。`main.rs` 的 MSGS 注释、`ctrl_c` 的 `#[inline(never)]` 注释、
//! hello 的 `OFF_SELF_VA` 注释记的都是同一类事故，都不是理论推演。
//! 链接期被证明安全的形状只有三种：const 字节数组折成的 immediate 比较、
//! `call rel32` 的直接调用、RIP 相对 lea。
//!
//! 所以这张"表"落成：**const 名字字节数组 + 编译期展开的匹配链 + 直接调用处理器**。
//! 名字到处理器的映射仍然只有 `dispatch` 这一处；加命令的配方见 `dispatch` 尾注。
//!
//! 处理器统一签名 `fn(ConsoleHandle, &Parsed) -> bool`：返回是否继续主循环，
//! `exit` 回 `false`。签名带整个 [`Parsed`] 而不是只有 `args`：echo 需要
//! `rest`（原始剩余）才能保住逐字节回归线，见 `cmd_echo`。

use crate::env;
use crate::parser::{self, Parsed};
use aurora_user_runtime as rt;

use crate::{con_write, msg, msg2, put_u64, trim_ascii, ShellState};
use crate::{M2_ABI, M2_BYTES, M2_COLON_SP, M2_DASH, M2_DEVCTL_HDR, M2_DEVCTL_TOTAL, M2_ERR_DENIED, M2_ERR_EIO, M2_ERR_NOPE, M2_ERR_NOTDIR, M2_FILE_BINARY, M2_FILE_ELF, M2_FILE_EMPTY, M2_FILE_TEXT, M2_FREE_HDR, M2_FREE_MEM, M2_HELP, M2_ID_CAPS, M2_ID_GID, M2_ID_UID, M2_IF_BCAST, M2_IF_DNS, M2_IF_ETHER, M2_IF_FLAGS_DOWN, M2_IF_FLAGS_UP, M2_IF_GW, M2_IF_INET, M2_IF_NETMASK, M2_IP_BRD, M2_IP_DNS, M2_IP_DOWN, M2_IP_ETHER, M2_IP_GW, M2_IP_IF, M2_IP_IF_MID, M2_IP_INET, M2_IP_NEIGH_DEV, M2_IP_ROUTE_DEF, M2_IP_ROUTE_DEV, M2_IP_ROUTE_NET, M2_IP_SCOPE, M2_IP_STATE, M2_IP_UP, M2_KB, M2_KILL_ERR, M2_KILL_MID, M2_KILL_NOPROC, M2_KILL_PERM, M2_KILL_PFX, M2_LEASE_AGE, M2_LEASE_DNS, M2_LEASE_GW, M2_LEASE_IP, M2_LEASE_K_DHCP, M2_LEASE_K_NONE, M2_LEASE_K_STATIC, M2_LEASE_LEASE, M2_LEASE_LEFT, M2_LEASE_S, M2_LEASE_SERVER, M2_LEASE_TYPE, M2_LEASE_UNKNOWN, M2_LSDEV_HDR, M2_MEM_FREE, M2_MEM_PAGE, M2_MEM_TOTAL, M2_MEM_USED, M2_MOUNT_ROOT, M2_MOUNT_W, M2_MOUNT_W_ERR, M2_NS_ADDR, M2_NS_ADDR2, M2_NS_ANS, M2_NS_ANSWER, M2_NS_NAME, M2_NS_PORT, M2_NS_RC, M2_NS_SERVER, M2_PART_COLS, M2_PART_HEAD, M2_PART_USABLE, M2_PART_USED, M2_PING_FROM, M2_PING_HDR, M2_PING_HDR2, M2_PING_LP, M2_PING_MS, M2_PING_Q, M2_PING_SEQ, M2_PING_TIME, M2_PING_TIMEOUT, M2_PING_TTL, M2_PS_HDR, M2_SP2, M2_STAT_FILE, M2_STAT_FNV, M2_STAT_SIZE, M2_STAT_TYPE, M2_TOP_FRAME, M2_T_DIR, M2_T_REG, M2_T_ROOT, M2_T_UNKNOWN, M2_UNAME_PFX, M2_UP_PFX, M2_UP_SUF, M2_WRITE_ERR_MID, M2_WRITE_ERR_PFX, M2_WRITE_OK_MID, M2_WRITE_OK_PFX, M2_WRITE_RO, M_CLASS_BLK, M_CLASS_BRIDGE, M_CLASS_DISPLAY, M_CLASS_NET, M_CLASS_OTHER};
use crate::{
    M_ARCH_OUT, M_ARCH_USAGE, M_BYE, M_CAT, M_CAT_USAGE, M_CD, M_CD_USAGE, M_CLEAR_DONE,
    M_CLEAR_NOFB, M_CRED_NONE, M_DENIED, M_DEVCTL_USAGE, M_DMESG_ERR, M_DMESG_USAGE,
    M_EXPORT_BADNAME, M_EXPORT_FULL, M_EXPORT_NAME_LONG, M_EXPORT_USAGE, M_EXPORT_VAL_LONG,
    M_FILE_USAGE, M_GREP_NOIN, M_GREP_USAGE, M_HEAD_USAGE, M_IF_USAGE, M_IP_USAGE, M_KILL_USAGE,
    M_LEASE_DHCP_IP, M_LEASE_NONE_IP, M_LEASE_STATIC_IP, M_LS, M_LSDEV_USAGE, M_LSPCI_USAGE,
    M_MEM_USAGE, M_MINUS, M_MOUNTS_NONE, M_MOUNTS_USAGE, M_NL, M_NS_BADNAME, M_NS_NOANS,
    M_NS_NOROUTE, M_NS_USAGE, M_PART_NODISK, M_PING_DOT, M_PING_USAGE, M_PS_ERR, M_PS_NOJOB,
    M_PWD, M_RUN_ERR, M_RUN_EXIT, M_RUN_PREFIX, M_RUN_TIMEOUT, M_RUN_USAGE, M_SLEEP_USAGE, M_SP,
    M_STAT_USAGE, M_TAIL_USAGE, M_TOP_USAGE, M_TRYHELP, M_UNAME_USAGE, M_UNKNOWN, M_UNSET_USAGE,
    M_UPTIME_USAGE, M_WHOAMI_USAGE, M_WR_USAGE,
};

/// 控制台句柄（内核按角色 `ROLE_LOG` 转移给 shell 的那个 u64）。
pub type ConsoleHandle = u64;

/// 一次分派的上下文。`si_va` 是 StartupInfo 那一页在**本进程 AS** 里的地址：
/// `run` 要按角色号从描述表里取 Job 句柄（`ROLE_JOB`），与 console 同一个来源。
pub struct Ctx<'a> {
    /// 控制台句柄。
    pub h: ConsoleHandle,
    /// StartupInfo 页 VA（内核 `process_start` 的首参）。
    pub si_va: u64,
    /// 已解析的一行。
    pub p: &'a Parsed<'a>,
    /// shell 自己的当前目录（内核只认绝对路径）。
    pub st: &'a mut ShellState,
}

// ---------------------------------------------------------------- ADR-155 管道输入
//
// 管道右段从这里取输入。**不建真管道对象**：shell 单线程、两段顺序执行，
// 一个"当前输入切片"就够。`set_stdin` 由 `main.rs` 的管道驱动在每段执行前设置，
// 执行完复位成空。
static mut STDIN: &[u8] = &[];

/// 设置当前段的"标准输入"（管道上一段的输出）。
pub fn set_stdin(s: &'static [u8]) {
    // SAFETY: 单线程 shell；只在本函数与 `read_stdin` 里读写，都在同一个调用栈上。
    unsafe { STDIN = s };
}

/// 读当前段的"标准输入"。
pub fn read_stdin() -> &'static [u8] {
    // SAFETY: 同 `set_stdin`。
    unsafe { STDIN }
}

// ---- 命令词：const 字节数组折成 immediates，不取地址（沿用旧 dispatch 的纪律）----
const CMD_HELP: [u8; 4] = [b'h', b'e', b'l', b'p'];
const CMD_ECHO: [u8; 4] = [b'e', b'c', b'h', b'o'];
const CMD_PING: [u8; 4] = [b'p', b'i', b'n', b'g'];
const CMD_LSDEV: [u8; 5] = [b'l', b's', b'd', b'e', b'v'];
const CMD_DEVCTL: [u8; 6] = [b'd', b'e', b'v', b'c', b't', b'l'];
const CMD_WHOAMI: [u8; 6] = [b'w', b'h', b'o', b'a', b'm', b'i'];
const CMD_ID: [u8; 2] = [b'i', b'd'];
const CMD_PART: [u8; 4] = [b'p', b'a', b'r', b't'];
const CMD_CLEAR: [u8; 5] = [b'c', b'l', b'e', b'a', b'r'];
const CMD_GREP: [u8; 4] = [b'g', b'r', b'e', b'p'];
const CMD_STAT: [u8; 4] = [b's', b't', b'a', b't'];
const CMD_HEAD: [u8; 4] = [b'h', b'e', b'a', b'd'];
const CMD_TAIL: [u8; 4] = [b't', b'a', b'i', b'l'];
const CMD_FILE: [u8; 4] = [b'f', b'i', b'l', b'e'];
const CMD_UNAME: [u8; 5] = [b'u', b'n', b'a', b'm', b'e'];
const CMD_ARCH: [u8; 4] = [b'a', b'r', b'c', b'h'];
const CMD_MEMINFO: [u8; 7] = [b'm', b'e', b'm', b'i', b'n', b'f', b'o'];
const CMD_NSLOOKUP: [u8; 8] = [b'n', b's', b'l', b'o', b'o', b'k', b'u', b'p'];
const CMD_WRITE: [u8; 5] = [b'w', b'r', b'i', b't', b'e'];
const CMD_IP: [u8; 2] = [b'i', b'p'];
const CMD_IFCONFIG: [u8; 8] = [b'i', b'f', b'c', b'o', b'n', b'f', b'i', b'g'];
const CMD_IPCONFIG: [u8; 8] = [b'i', b'p', b'c', b'o', b'n', b'f', b'i', b'g'];
const CMD_ABI: [u8; 3] = [b'a', b'b', b'i'];
const CMD_EXIT: [u8; 4] = [b'e', b'x', b'i', b't'];
const CMD_RUN: [u8; 3] = [b'r', b'u', b'n'];
const CMD_PS: [u8; 2] = [b'p', b's'];
const CMD_FREE: [u8; 4] = [b'f', b'r', b'e', b'e'];
const CMD_TOP: [u8; 3] = [b't', b'o', b'p'];
const CMD_LS: [u8; 2] = [b'l', b's'];
const CMD_LL: [u8; 2] = [b'l', b'l'];
const CMD_CAT: [u8; 3] = [b'c', b'a', b't'];
const CMD_CD: [u8; 2] = [b'c', b'd'];
const CMD_PWD: [u8; 3] = [b'p', b'w', b'd'];
const CMD_KILL: [u8; 4] = [b'k', b'i', b'l', b'l'];
const CMD_DMESG: [u8; 5] = [b'd', b'm', b'e', b's', b'g'];
const CMD_LSPCI: [u8; 5] = [b'l', b's', b'p', b'c', b'i'];
const CMD_UPTIME: [u8; 6] = [b'u', b'p', b't', b'i', b'm', b'e'];
const CMD_SLEEP: [u8; 5] = [b's', b'l', b'e', b'e', b'p'];
// S-B 环境变量：两个都是 **6 字节**，必须走 cmd_is（见下面 cmd_is 的注释：
// 5 字节以上的数组被 LLVM 降成 memcmp + 对 .rodata 的 32 位绝对取址 ⇒ 链接期 32S 炸）。
const CMD_EXPORT: [u8; 6] = [b'e', b'x', b'p', b'o', b'r', b't'];
const CMD_UNSET: [u8; 5] = [b'u', b'n', b's', b'e', b't'];
const CMD_MOUNTS: [u8; 6] = [b'm', b'o', b'u', b'n', b't', b's'];

/// 命令词比较。走 `&[u8] == &[u8]`，LLVM 折成 immediate 比较（旧 dispatch 同款）。
fn streq(a: &[u8], b: &[u8]) -> bool {
    a == b
}

/// **按字节手写的命令名比较**（ADR-137 实测的 32S 事故的修法）。
///
/// `streq` 对**短数组**（≤4 字节）会被 LLVM 折叠成 immediate 比较，
/// 不取址——dispatch 的老分支都走这条。但 **≥5 字节的数组折叠不动**：
/// LLVM 降级成 `memcmp` 并对 `.rodata` 里的数组**32 位绝对取址**
/// ⇒ 镜像基址在 4 GiB 之上，链接期 `R_X86_64_32S out of range`
/// （与 MSGS/`put_u64` 那族同根：const 提升出来的对象一取址就炸）。
/// 实测顺序：加 `dmesg`(5)/`lspci`(5) 时侥幸没炸，加 `uptime`(6)
/// 之后 dispatch 的分支数改变折叠决策，三个数组全走 memcmp ⇒ 炸。
///
/// 这里用**首字节 switch + 长度 + 逐字节 immediate 比较**：比较数以
/// immediate 出现在指令流里，`.rodata` 里不需要落数组，免疫 32S。
/// `black_box` 那条路试过（挡住了 memcmp 但循环展开后仍取址），不行。
fn cmd_is(cmd: &[u8], name: &[u8]) -> bool {
    if cmd.len() != name.len() {
        return false;
    }
    let mut i = 0usize;
    let mut eq = true;
    while i < name.len() {
        // 用 match 把字节读成 immediate 比较（get 会引入边界检查路径，
        // 在这个档里展开出的形状不稳定；直接 match on Option<&u8> 同样免疫）。
        let (x, y) = (cmd.get(i), name.get(i));
        if x != y {
            eq = false;
        }
        i += 1;
    }
    eq
}


/// ADR-795：写一个字节（栈上单字节数组，避免 .rodata 32 位绝对取址）。
fn put_byte(h: ConsoleHandle, ch: u8) {
    let one = [ch];
    con_write(h, &one);
}

/// ADR-795：右对齐补零（`put_u64_width` 补空格；这里给小数位用）。
fn put_u64_zeropad(h: ConsoleHandle, v: u64, width: usize) {
    let mut digits = 1usize;
    let mut t = v;
    while t >= 10 {
        t /= 10;
        digits += 1;
    }
    let mut pad = width;
    while pad > digits {
        put_byte(h, b'0');
        pad -= 1;
    }
    put_u64(h, v);
}

/// ADR-795：16 位十六进制（4 位、小写、补零）。
fn put_hex16(h: ConsoleHandle, v: u16) {
    put_hex8(h, (v >> 8) as u8);
    put_hex8(h, (v & 0xFF) as u8);
}

/// ADR-795：六字节 MAC（`xx:xx:xx:xx:xx:xx` 小写）。
fn put_mac(h: ConsoleHandle, mac: &[u8]) {
    let mut k = 0usize;
    while k < 6 {
        put_hex8(h, mac.get(k).copied().unwrap_or(0));
        if k + 1 < 6 { put_byte(h, b':'); }
        k += 1;
    }
}

/// ADR-795：空格补齐到 `width` 列。
fn put_pad(h: ConsoleHandle, len: usize, width: usize) {
    let mut k = len;
    while k < width {
        put_byte(h, b' ');
        k += 1;
    }
}

/// ADR-795：从 net_info 记录取 16 位小端字段。
fn info_u16(info: &[u8], off: usize) -> u32 {
    u32::from(info.get(off).copied().unwrap_or(0))
        + u32::from(info.get(off + 1).copied().unwrap_or(0)) * 256
}

/// ADR-795：掩码 -> 前缀长度（255.255.255.0 -> 24）。
fn mask_prefix(info: &[u8]) -> u32 {
    let mut prefix = 0u32;
    let mut m = 0usize;
    while m < 4 {
        let byte = info.get(24 + m).copied().unwrap_or(0);
        let mut bit = 7usize;
        let mut done = false;
        while !done {
            if (byte & (1u8 << bit)) != 0 {
                prefix += 1;
            } else {
                done = true;
            }
            if bit == 0 { break; }
            bit -= 1;
        }
        m += 1;
    }
    prefix
}

/// ADR-795：广播地址 = ip | !mask。
fn bcast_addr(info: &[u8]) -> [u8; 4] {
    let mut b = [0u8; 4];
    let mut k = 0usize;
    while k < 4 {
        let ip = info.get(6 + k).copied().unwrap_or(0);
        let mk = info.get(24 + k).copied().unwrap_or(0);
        b[k] = ip | (!mk);
        k += 1;
    }
    b
}

/// ADR-795：Linux 风格错误后缀（`<cmd>: <path>: ...`）。
fn err_text(e: rt::RTError) -> (usize, usize) {
    if e.0 == rt::RTError::NOTFOUND.0 {
        M2_ERR_NOPE
    } else if e.0 == rt::RTError::DENIED.0 {
        M2_ERR_DENIED
    } else if e.0 == rt::RTError::NOTDIR.0 {
        M2_ERR_NOTDIR
    } else {
        M2_ERR_EIO
    }
}

/// ADR-795：`<pfx><path><错误>`，并置失败状态。
#[inline(never)]
fn write_err2(c: &Ctx, pfx: &[u8], path: &[u8], e: rt::RTError) {
    con_write(c.h, pfx);
    con_write(c.h, path);
    con_write(c.h, msg2(err_text(e)));
    c.st.set_status(1);
}

/// ADR-795：`ps` / `top` 共用五列表行（右对齐数值 + R/Z 状态）。
#[inline(never)]
fn put_proc_row(h: ConsoleHandle, pid: u64, gen: u64, threads: u64, terminated: bool, pages: u64) {
    put_u64_width(h, pid, 5);
    con_write(h, msg2(M2_SP2));
    put_u64_width(h, gen, 3);
    con_write(h, msg2(M2_SP2));
    put_u64_width(h, threads, 3);
    con_write(h, msg2(M2_SP2));
    put_byte(h, b' ');
    put_byte(h, b' ');
    put_byte(h, b' ');
    put_byte(h, if terminated { b'Z' } else { b'R' });
    con_write(h, msg2(M2_SP2));
    put_u64_width(h, pages, 5);
    con_write(h, msg(M_NL));
}

/// ADR-795：从 sysinfo 记录读 64 位字段。
fn sys_rd(rec: &[u8; rt::SYSINFO_LEN], off: usize) -> u64 {
    let mut v = 0u64;
    let mut k = 0usize;
    while k < 8 {
        let b = u64::from(rec.get(off + k).copied().unwrap_or(0));
        v |= b << (8 * k);
        k += 1;
    }
    v
}

// ---- 五个处理器：统一签名，返回 false = 退出 shell ----

fn cmd_help(c: &Ctx) -> bool {
    con_write(c.h, msg2(M2_HELP));
    true
}

/// **为什么用 `p.rest` 而不是 `p.args`**：旧实现 echo 打印的是"第一个空格之后的
/// 原始剩余"——多空格、Tab、引号都原样回显。`args` 是切分去引号后的词，
/// 用它会在 `echo a  b`、`echo "x"` 这类输入上改字节，撞逐字节回归线。
/// 引号切分的收益留给将来真正带参的命令（先查 `p.err` 再用 `args`）。
/// **`#[inline(never)]` 是栈预算要求**：本函数现在带着展开器的 32 B 值暂存，
/// 内联进 `dispatch` 会把它的帧撑大——而 `dispatch` 已经在 shell 唯一那页
/// 用户栈的最深处（实测 4000/4080，余量 80 B）。本片实测：不标这一行时
/// `dispatch` 的帧从 2200 涨到 2248。
#[inline(never)]
fn cmd_echo(c: &Ctx) -> bool {
    // **S-B：$? 与 $NAME 走同一个扫描器**（`env::expand_with`）。之前这里有一份
    // 手写的 `$?` 扫描，环境变量再加一份就是两套扫描——两套扫描意味着两套引号/边界
    // 判断，迟早分家。现在本函数只负责"把展开出来的段写控制台 + 收尾换行"。
    //
    // 为什么流式（逐段 emit）而不是先展开进缓冲：`rest` 是原始剩余、要求逐字节兼容
    // （`echo a  b` 的双空格必须留着），而**流式天然满足**——没命中 `$` 的字节
    // 整段原样写出，不重排、不裁空格。同时它不占栈：shell 只有一页用户栈，
    // 最深路径已吃到 4000/4080（见 env.rs 模块头），展开结果缓冲在这里放不下。
    let h = c.h;
    let status = c.st.status();
    let mut emit = |chunk: &[u8]| con_write(h, chunk);
    env::expand_with(c.p.rest, status, env_lookup, &mut emit);
    con_write(c.h, msg(M_NL));
    // `echo` 自己永远成功：它已经打印完了。
    c.st.set_status(0);
    true
}

/// 展开器用的查表闭包：`$NAME` ⇒ 产品表 `env::ENV`。未定义回 `None`（⇒ 空串）。
///
/// 单独抽成 fn 而不是内联闭包：`expand_with` 是泛型，闭包写在调用点上会让
/// 每个调用点各实例化一份（本片只 echo 一处，但下一个调用方就是第二份）。
fn env_lookup(name: &[u8], out: &mut [u8]) -> Option<usize> {
    env::get(name, out)
}

#[inline(never)]
fn cmd_ping(c: &Ctx) -> bool {
    // ADR-143：`ping <ip>` —— 用户态 ICMP 往返（帧构造在 runtime，收发走 33/34 号）。
    // 旧的 1 号服务计数语义并入 `abi`（同一读数，A2 时代的形状不再独占一个命令名）。
    let arg = match (c.p.err.is_none(), c.p.args.get(0)) {
        (true, Some(a)) => a,
        _ => {
            con_write(c.h, msg(M_PING_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    // 点分十进制：四段，每段 1..3 位数字、0..=255（越界/缺段 ⇒ usage）。
    let mut ip = [0u8; 4];
    let mut seg = 0usize;
    let mut val: u32 = 0;
    let mut digits = 0usize;
    let mut ok_parse = true;
    let mut k = 0usize;
    while k < arg.len() {
        let ch = match arg.get(k) {
            Some(v) => *v,
            None => break,
        };
        if ch >= b'0' && ch <= b'9' {
            val = val * 10 + u32::from(ch - b'0');
            digits += 1;
            if digits > 3 || val > 255 { ok_parse = false; break; }
        } else if ch == b'.' {
            if digits == 0 || seg >= 3 { ok_parse = false; break; }
            match ip.get_mut(seg) { Some(s) => *s = val as u8, None => {} }
            seg += 1; val = 0; digits = 0;
        } else {
            ok_parse = false; break;
        }
        k += 1;
    }
    if !ok_parse || digits == 0 || seg != 3 {
        con_write(c.h, msg(M_PING_USAGE));
        c.st.set_status(1);
        return true;
    }
    match ip.get_mut(3) { Some(s) => *s = val as u8, None => {} }
    let info = match rt::net_info() {
        Ok(v) => v,
        Err(e) => {
            put_i64(c.h, e.0);
            con_write(c.h, msg(M_NL));
            return true;
        }
    };
    let mut our_mac = [0u8; 6];
    for (d, s) in our_mac.iter_mut().zip(info.get(0..6).unwrap_or(&[]).iter()) { *d = *s; }
    let mut our_ip = [0u8; 4];
    for (d, s) in our_ip.iter_mut().zip(info.get(6..10).unwrap_or(&[]).iter()) { *d = *s; }
    // **路由（ADR-147）**：先算下一跳——
    // 同子网解目标自己，外部解网关。
    // 之前无条件解目标，所以 `ping 192.168.1.1` 会去问它的 MAC——那是错的。
    // ADR-148：掩码从 35 号读数包的 24..28 读，
    // 不再在 shell 里硬编一份。
    let mut mask = [0u8; 4];
    for (d, s) in mask.iter_mut().zip(info.get(24..28).unwrap_or(&[]).iter()) { *d = *s; }
    let mut gateway = [0u8; 4];
    for (d, s) in gateway.iter_mut().zip(info.get(10..14).unwrap_or(&[]).iter()) { *d = *s; }
    let hop = rt::next_hop(&our_ip, &mask, &ip, &gateway);
    con_write(c.h, msg2(M2_PING_HDR));
    put_dotted(c.h, Some(&ip));
    con_write(c.h, msg2(M2_PING_LP));
    put_dotted(c.h, Some(&ip));
    con_write(c.h, msg2(M2_PING_HDR2));
    // ARP request（42 字节，构造在 runtime）。**RX 队列不保证干净**（ADR-141
    // 教训）：循环等到 opcode=2 的 ARP reply，最多 4 包。
    let arp = rt::net_build_arp(&our_mac, &our_ip, &hop);
    if rt::net_send(&arp).is_err() {
        con_write(c.h, msg(M_PING_USAGE));
        c.st.set_status(1);
        return true;
    }
    let mut rbuf = [0u8; 512];
    let mut arp_ok = false;
    let mut tries = 0usize;
    while tries < 4 {
        tries += 1;
        match rt::net_recv(&mut rbuf, 1500) {
            Ok(n) if n > 20 => {
                let op = match (rbuf.get(20), rbuf.get(21)) { (Some(a), Some(c)) => u16::from(*a) * 256 + u16::from(*c), _ => 0 };
                if op == 2 {
                    arp_ok = true;
                    break;
                }
            }
            _ => break,
        }
    }
    if !arp_ok {
        con_write(c.h, msg2(M2_PING_TIMEOUT));
        c.st.set_status(1);
        return true;
    }
    let mut gw_mac = [0u8; 6];
    for (d, s) in gw_mac.iter_mut().zip(rbuf.get(22..28).unwrap_or(&[]).iter()) { *d = *s; }
    let t0 = rt::uptime_us().ok();
    let f = rt::net_build_icmp(&gw_mac, &our_mac, &our_ip, &ip, 1);
    if rt::net_send(&f).is_err() {
        con_write(c.h, msg(M_PING_USAGE));
        c.st.set_status(1);
        return true;
    }
    let mut icmp_ok = false;
    let mut tries2 = 0usize;
    while tries2 < 4 {
        tries2 += 1;
        match rt::net_recv(&mut rbuf, 1500) {
            Ok(n) if n > 40 => {
                let t34 = rbuf.get(34).copied().unwrap_or(0xFF);
                if t34 == 0 {
                    icmp_ok = true;
                    break;
                }
            }
            _ => break,
        }
    }
    let t1 = rt::uptime_us().ok();
    if !icmp_ok {
        con_write(c.h, msg2(M2_PING_TIMEOUT));
        c.st.set_status(1);
        return true;
    }
    // reply：IP 头 14..34（src 26..30），ICMP 段 34..（type 34、id 38..40、seq 40..42）。
    let reply_type = rbuf.get(34).copied().unwrap_or(0xFF);
    let reply_id = match (rbuf.get(38), rbuf.get(39)) { (Some(a), Some(c)) => u16::from(*a) * 256 + u16::from(*c), _ => 0 };
    let reply_seq = match (rbuf.get(40), rbuf.get(41)) { (Some(a), Some(c)) => u16::from(*a) * 256 + u16::from(*c), _ => 0 };
    let _ = reply_id;
    let ttl = rbuf.get(22).copied().unwrap_or(0);
    con_write(c.h, msg2(M2_PING_FROM));
    put_dotted(c.h, Some(&ip));
    con_write(c.h, msg2(M2_PING_SEQ));
    put_u64(c.h, u64::from(reply_seq));
    con_write(c.h, msg2(M2_PING_TTL));
    put_u64(c.h, u64::from(ttl));
    con_write(c.h, msg2(M2_PING_TIME));
    match (t0, t1) {
        (Some(a), Some(b)) if b >= a => {
            let us = b - a;
            put_u64(c.h, us / 1000);
            put_byte(c.h, b'.');
            put_u64(c.h, (us % 1000) / 100);
        }
        _ => con_write(c.h, msg2(M2_PING_Q)),
    }
    con_write(c.h, msg2(M2_PING_MS));
    let _ = reply_type;
    true
}

fn cmd_abi(c: &Ctx) -> bool {
    // A2 接线：7 号调用迁到 `rt::abi_info()`。
    let v = rt::abi_info();
    con_write(c.h, msg2(M2_ABI));
    put_u64(c.h, v);
    con_write(c.h, msg(M_NL));
    true
}

fn cmd_exit(c: &Ctx) -> bool {
    con_write(c.h, msg(M_BYE));
    false
}

#[inline(never)]
fn is_stress_path(path: &[u8]) -> bool {
    path.len() == 11
        && path.get(0) == Some(&b'/')
        && path.get(1) == Some(&b'S')
        && path.get(2) == Some(&b'T')
        && path.get(3) == Some(&b'R')
        && path.get(4) == Some(&b'E')
        && path.get(5) == Some(&b'S')
        && path.get(6) == Some(&b'S')
        && path.get(7) == Some(&b'.')
        && path.get(8) == Some(&b'E')
        && path.get(9) == Some(&b'L')
        && path.get(10) == Some(&b'F')
}

fn cmd_external(c: &Ctx) -> bool {
    if c.p.err.is_some() {
        con_write(c.h, msg(M_RUN_USAGE));
        c.st.set_status(1);
        return true;
    }
    // SAFETY: si_va 是内核校验并映射的 StartupInfo 页。
    let Some(job) = (unsafe { rt::handle_of_role(c.si_va, rt::ROLE_JOB) }) else {
        con_write(c.h, msg(M_RUN_ERR));
        c.st.set_status(1);
        put_i64(c.h, -4);
        con_write(c.h, msg(M_NL));
        return true;
    };
    let mut argv = [&[] as &[u8]; parser::ARG_MAX + 1];
    let busybox = c.p.cmd == b"/BBOX.ELF";
    if busybox {
        let Some(applet) = c.p.args.get(0) else {
            con_write(c.h, msg(M_RUN_USAGE));
            c.st.set_status(1);
            return true;
        };
        if let Some(slot) = argv.get_mut(0) { *slot = applet; }
        let mut a = 1usize;
        while a < c.p.args.count() {
            if let (Some(slot), Some(arg)) = (argv.get_mut(a), c.p.args.get(a)) { *slot = arg; }
            a += 1;
        }
    } else {
        if let Some(slot) = argv.get_mut(0) { *slot = c.p.cmd; }
        let mut i = 0usize;
        while i < c.p.args.count() {
            if let (Some(slot), Some(arg)) = (argv.get_mut(i + 1), c.p.args.get(i)) { *slot = arg; }
            i += 1;
        }
    }
    let argc = if busybox { c.p.args.count() } else { c.p.args.count() + 1 };
    let rights = rt::RIGHT_READ | rt::RIGHT_WRITE | rt::RIGHT_DUP | rt::RIGHT_TRANSFER;
    let handles = [
        rt::exec::SpawnHandle { role: rt::ROLE_STDIN, handle: c.h, rights },
        rt::exec::SpawnHandle { role: rt::ROLE_STDOUT, handle: c.h, rights },
        rt::exec::SpawnHandle { role: rt::ROLE_STDERR, handle: c.h, rights },
    ];
    let attr = rt::exec::SpawnAttr {
        argv: match argv.get(..argc) { Some(v) => v, None => &[] },
        handles: &handles,
        stack_pages: 4,
    };
    let loaded = match rt::exec::load(c.p.cmd) {
        Ok(v) => v,
        Err(e) => { con_write(c.h, msg(M_RUN_ERR)); put_i64(c.h, e.0); con_write(c.h, msg(M_NL)); c.st.set_status(1); return true; }
    };
    let proc = match rt::exec::spawn(loaded, job, &attr) {
        Ok(v) => v,
        Err(e) => { con_write(c.h, msg(M_RUN_ERR)); put_i64(c.h, e.0); con_write(c.h, msg(M_NL)); c.st.set_status(1); return true; }
    };
    match rt::exec::wait_and_reap(proc, 5_000) {
        Ok(Some(code)) => {
            if code != 0 {
                con_write(c.h, msg(M_RUN_EXIT));
                put_u64(c.h, code as u64);
            }
            true
        }
        Ok(None) => {
            let _ = rt::process_kill(proc);
            let _ = rt::exec::wait_and_reap(proc, 1_000);
            con_write(c.h, msg(M_RUN_TIMEOUT));
            true
        }
        Err(e) => {
            let _ = rt::process_kill(proc);
            let _ = rt::exec::wait_and_reap(proc, 1_000);
            con_write(c.h, msg(M_RUN_ERR));
            c.st.set_status(1);
            put_i64(c.h, e.0);
            con_write(c.h, msg(M_NL));
            true
        }
    }
}

/// A3：跑一个外部 ELF——`run <path>`。
///
/// 装载/启动/等待全在 `rt::exec`（22/25 → 12/13/14 → 11/15/16/17 的编排）；
/// 本函数只做三件 shell 自己的事：取参数、补绝对路径、把结果打成人能读的一行。
///
/// **路径补 `/` 而不是要求用户打绝对路径**：`vfs_ro::lookup` 只收绝对路径
/// （实测 `NotAbsolute`），而在 shell 里打 `run HELLO.ELF` 是自然写法。
/// 补前缀是显示层的事，内核不需要知道。
///
/// 超时（`Ok(None)`）**不杀**目标：18 号是杀进程的独立决定，这里只如实说"还在跑"。
fn cmd_run(c: &Ctx) -> bool {
    // 词法超限（参数太多/太长/引号没闭合）先拒：`args` 此时只含出错前的完整词。
    let arg = match (c.p.err.is_none(), c.p.args.get(0)) {
        (true, Some(a)) => a,
        _ => {
            con_write(c.h, msg(M_RUN_USAGE));
            return true;
        }
    };
    // 拼绝对路径（静态缓冲，超长就拒而不是截断）。
    let mut buf = [0u8; 80];
    let mut end = 0usize;
    // ADR-276：含 `/` 的名字按显式路径解析；裸命令按 PATH=/w:/bin:/ 逐段探测。
    // 仍沿用 32S 的两条老规矩：所有索引走 get/get_mut，不用 copy_from_slice。
    let explicit = matches!(arg.first(), Some(b'/')) || arg.iter().any(|b| *b == b'/');
    if explicit {
        if arg.len() > buf.len() {
            con_write(c.h, msg(M_RUN_USAGE));
            return true;
        }
        let mut i = 0usize;
        while i < arg.len() {
            match (buf.get_mut(i), arg.get(i)) {
                (Some(dst), Some(src)) => *dst = *src,
                _ => {
                    con_write(c.h, msg(M_RUN_USAGE));
                    return true;
                }
            }
            i += 1;
        }
        end = arg.len();
    } else {
        let dirs = [[b'/', b'w', b'/', 0, 0], [b'/', b'b', b'i', b'n', b'/'], [b'/', 0, 0, 0, 0]];
        let lens = [3usize, 5, 1];
        let mut d = 0usize;
        while d < dirs.len() {
            let dl = match lens.get(d) { Some(v) => *v, None => 0 };
            let total = match dl.checked_add(arg.len()) {
                Some(v) if v <= buf.len() => v,
                _ => { d += 1; continue; }
            };
            let mut ok = true;
            let mut i = 0usize;
            while i < total {
                let src = if i < dl {
                    match dirs.get(d).and_then(|row| row.get(i)) { Some(v) => *v, None => { ok = false; 0 } }
                } else {
                    match arg.get(i - dl) { Some(v) => *v, None => { ok = false; 0 } }
                };
                match buf.get_mut(i) {
                    Some(dst) => *dst = src,
                    None => ok = false,
                }
                i += 1;
            }
            if ok {
                let hit = buf.get(..total).and_then(|p| rt::file_open(p, 0).ok());
                if let Some(h) = hit {
                    let _ = rt::handle_close(h);
                    end = total;
                    break;
                }
            }
            d += 1;
        }
        if end == 0 {
            con_write(c.h, msg(M_RUN_ERR));
            put_i64(c.h, rt::RTError::NOTFOUND.0);
            con_write(c.h, msg(M_NL));
            return true;
        }
    }
    let path = match buf.get(..end) {
        Some(p) => p,
        None => {
            con_write(c.h, msg(M_RUN_USAGE));
            return true;
        }
    };
    // Job 句柄按角色号取（init-user 给 shell 的那份带 CREATE|TRANSFER）。
    // SAFETY: si_va 契约同 find_console（内核校验过、只读、存活期不解映射）。
    let job = match unsafe { rt::handle_of_role(c.si_va, rt::ROLE_JOB) } {
        Some(h) => h,
        None => {
            // 没有 Job 句柄就开不了进程：如实说，不假装"命令不存在"。
            con_write(c.h, msg(M_RUN_ERR));
            put_i64(c.h, -4);
            con_write(c.h, msg(M_NL));
            return true;
        }
    };
    con_write(c.h, msg(M_RUN_PREFIX));
    con_write(c.h, path);
    // ADR-276：argv[0] = 解析后的路径，其余参数逐字（NUL 分隔由 runtime 写入）。
    let mut argv_bufs = [[0u8; 80]; 9];
    let mut argv_lens = [0usize; 9];
    let mut argc = 1usize;
    let mut k = 0usize;
    while k < path.len() {
        match (argv_bufs.first_mut().and_then(|row| row.get_mut(k)), path.get(k)) {
            (Some(dst), Some(src)) => *dst = *src,
            _ => break,
        }
        k += 1;
    }
    if let Some(slot) = argv_lens.get_mut(0) { *slot = k; }
    let mut i = 1usize;
    while i < c.p.args.count() && argc < argv_bufs.len() {
        match c.p.args.get(i) {
            Some(a) => {
                let mut n = 0usize;
                while n < a.len() {
                    match (argv_bufs.get_mut(argc).and_then(|row| row.get_mut(n)), a.get(n)) {
                        (Some(dst), Some(src)) => *dst = *src,
                        _ => break,
                    }
                    n += 1;
                }
                if let Some(slot) = argv_lens.get_mut(argc) { *slot = n; }
                argc += 1;
            }
            None => break,
        }
        i += 1;
    }
    let argv: [&[u8]; 9] = core::array::from_fn(|i| {
        argv_bufs.get(i).and_then(|row| row.get(..argv_lens.get(i).copied().unwrap_or(0))).unwrap_or(&[])
    });
    let result = if path == b"/INIT.ELF" || is_stress_path(path) {
        // 修复⑰（2026-12-18，run-127）：长压力在负载 CI 上 900 s 只跑到
        // 8068/10000 spawn（宿主机约慢 17%），shell 先打印 (timeout) 把
        // 行判成 CONTENT-MISMATCH。把压力档等待上界抬到 1800 s；产物仍由
        // stress: spawns=10000 kills=1000 那行硬对账，不靠超时放水分。
        rt::exec::run_init(path, c.h, job, if is_stress_path(path) { 1_800_000 } else { 60_000 })
    } else {
        rt::exec::run_args(path, c.h, job, 5_000, argv.get(..argc).unwrap_or(&[]))
    };
    match result {
        Ok(Some(code)) => {
            con_write(c.h, msg(M_RUN_EXIT));
            put_u64(c.h, code as u64);
            // 子进程退出码直接当 `$?`：**截断到 u8 是刻意的**——shell 的 `$?` 是
            // 0..=255，超范围在 POSIX 里本来就被 & 0xFF 截断（`exit(-1)` 读 255）。
            // 这里用 saturating 而不是 wrapping，因为"退出码 300"更像"异常"而不是
            // "成功"；两种口径都说得通，选一个并写死在这里，别留给下一个人猜。
            c.st.set_status(code.min(255) as u8);
        }
        Ok(None) => {
            con_write(c.h, msg(M_RUN_TIMEOUT));
            c.st.set_status(1);
        }
        Err(e) => {
            con_write(c.h, msg(M_RUN_ERR));
            put_i64(c.h, e.0);
            c.st.set_status(1);
        }
    }
    con_write(c.h, msg(M_NL));
    true
}

/// 按角色取 Job 句柄（`ps`/`free` 共用）。没有就打印一句并返回 None。
fn job_of(c: &Ctx) -> Option<rt::Handle> {
    // SAFETY: si_va 契约同 `find_console`（内核校验并映射、user+只读、存活期不解映射）。
    match unsafe { rt::handle_of_role(c.si_va, rt::ROLE_JOB) } {
        Some(h) => Some(h),
        None => {
            con_write(c.h, msg(M_PS_NOJOB));
            None
        }
    }
}

/// ADR-132：`ps` —— 枚举自己 Job 名下的进程（27 号）。
///
/// **看得见的范围就是自己 Job**：内核按句柄里的 Job 过滤，所以这里不需要（也不该）
/// 扫全表。列宽不做对齐（无堆、无格式化库）：`PID GEN THR ST PAGES` 五列以单空格分隔。
fn cmd_ps(c: &Ctx) -> bool {
    con_write(c.h, msg2(M2_PS_HDR));
    let Some(job) = job_of(c) else { return true };
    let mut buf = [0u8; rt::PROC_RECORD_LEN * 4];
    let mut cursor = 0u32;
    loop {
        match rt::proc_enum(job, cursor, &mut buf) {
            Ok((next, n)) => {
                let mut i = 0usize;
                while i < n as usize {
                    if let Some(e) = rt::proc_enum_at(&buf, i) {
                        put_proc_row(c.h, u64::from(e.pid), u64::from(e.gen),
                                     u64::from(e.threads), e.terminated, u64::from(e.pages));
                    }
                    i += 1;
                }
                if next == 0 {
                    break;
                }
                cursor = next;
            }
            Err(e) => {
                con_write(c.h, msg(M_PS_ERR));
                c.st.set_status(1);
                put_i64(c.h, e.0);
                con_write(c.h, msg(M_NL));
                break;
            }
        }
    }
    true
}

/// ADR-132：`free` —— 自己 Job 的**用量读数**（27 号的聚合）。
///
/// **口径**：`pages` 是"名下 AS 当前映射着的页数"，不是物理常驻页（后者没有量具）；
/// 全机空闲帧数在内核里，用户态今天读不到——`free` 不假装知道它。
fn cmd_free(c: &Ctx) -> bool {
    let rec = match rt::sysinfo() {
        Ok(v) => v,
        Err(e) => {
            put_i64(c.h, e.0);
            con_write(c.h, msg(M_NL));
            c.st.set_status(1);
            return true;
        }
    };
    let total = sys_rd(&rec, 16);
    let free = sys_rd(&rec, 24);
    let page = sys_rd(&rec, 32);
    let used = sys_rd(&rec, 40);
    let to_kb = |pages: u64| -> u64 {
        if page == 0 { 0 } else { pages.saturating_mul(page) / 1024 }
    };
    con_write(c.h, msg2(M2_FREE_HDR));
    con_write(c.h, msg2(M2_FREE_MEM));
    put_u64_width(c.h, to_kb(total), 15);
    put_u64_width(c.h, to_kb(used), 12);
    put_u64_width(c.h, to_kb(free), 12);
    con_write(c.h, msg(M_NL));
    true
}

/// 有符号十进制（负数先打 `-`，再打绝对值）。`put_u64` 只处理非负。
pub(crate) fn put_i64(h: ConsoleHandle, v: i64) {
    if v < 0 {
        con_write(h, msg(M_MINUS));
        put_u64(h, v.unsigned_abs());
    } else {
        put_u64(h, v as u64);
    }
}

// ---------------------------------------------------------------------------
// `top`（ADR-133）：定期刷新的进程表，纯用户态
// ---------------------------------------------------------------------------

/// `top` 的快照行数。单 Job 的形状由 `t_proc_info`/`q2` 的判据约束着（`make_job_proc`
/// 每次 2 条、q2 至多 4 条），4 条就是枚举能给出的全部；行数组放**栈上**而不是
/// static——static 的地址在 4 GiB+ 链接基址下同样会被取成 32 位绝对重定位
/// （`R_X86_32S out of range`，本轮实测；与 MSGS 注释是同一族事故）。
/// 320 字节（8 行）曾把 shell 的一页栈顶穿出去（`#PF cr2=栈底下一页 err=0x6`，
/// rip=0x10000397e，本轮实测），4 行 160 字节是留有余量的形状。
const TOP_ROWS_MAX: usize = 4;

/// 一帧快照的原始行（`ps` 同款五列，按 [`top_cmp`] 排好序后逐条打印）。
#[derive(Clone, Copy)]
struct TopRow {
    pid: u64,
    gen: u64,
    threads: u64,
    terminated: bool,
    pages: u64,
}

/// 排序口径（ADR-132 §未做 1 在本片定案）：**pages 降序**（资源视角，与 `free`
/// 的聚合口径同源），并列时 pid 升序（同页数下按诞生先后读）。
/// 返回 true = `a` 应排在 `b` 之前。
fn top_cmp(a: &TopRow, b: &TopRow) -> bool {
    if a.pages != b.pages {
        return a.pages > b.pages;
    }
    a.pid < b.pid
}

/// 扫一帧快照进 `rows`，返回实际条数。枚举语义与 `cmd_ps` 同款（游标推进到 0）。
/// 错误（含 `ps: no job handle` 的前置）由调用方处置，这里只攒数据。
fn top_scan(job: rt::Handle, rows: &mut [TopRow; TOP_ROWS_MAX]) -> usize {
    let mut buf = [0u8; rt::PROC_RECORD_LEN * 4];
    let mut cursor = 0u32;
    let mut n = 0usize;
    loop {
        match rt::proc_enum(job, cursor, &mut buf) {
            Ok((next, count)) => {
                let mut i = 0usize;
                while i < count as usize {
                    if let Some(e) = rt::proc_enum_at(&buf, i) {
                        if let Some(slot) = rows.get_mut(n) {
                            *slot = TopRow {
                                pid: u64::from(e.pid),
                                gen: u64::from(e.gen),
                                threads: u64::from(e.threads),
                                terminated: e.terminated,
                                pages: u64::from(e.pages),
                            };
                            n += 1;
                        }
                    }
                    i += 1;
                }
                if next == 0 {
                    break;
                }
                cursor = next;
            }
            Err(_) => break,
        }
    }
    n
}

/// 选择排序（原位，`top_cmp` 升序谓词）。n ≤ TOP_ROWS_MAX，交换开销可忽略。
fn top_sort(rows: &mut [TopRow; TOP_ROWS_MAX], n: usize) {
    let mut i = 0usize;
    while i < n {
        let mut best = i;
        let mut j = i + 1;
        while j < n {
            // rows.get 两侧都拿不到时保持 best 不动：n 由调用方约束 ≤ 数组长度，
            // 这个分支不可达，写成不 panic 的形状（本仓库 32S 纪律）。
            let take = match (rows.get(j), rows.get(best)) {
                (Some(rj), Some(rb)) => top_cmp(rj, rb),
                _ => false,
            };
            if take {
                best = j;
            }
            j += 1;
        }
        if best != i {
            // 不用 `rows.swap(i, best)`：那是切片方法，带越界检查，会生成一条
            // panic Location 常量（.rodata 匿名 8 字节），4 GiB+ 基址下取址就是
            // `R_X86_32S out of range`（本轮实测）。两个 get_mut 一次拿会撞借用检查，
            // 所以按"读出两值→写回"分三步走；`None` 分支不可达（best/j 都 < n ≤ 上限），
            // 缺格的当轮跳过，仍写成不 panic 形状。
            let (vi, vb) = match (rows.get(i), rows.get(best)) {
                (Some(a), Some(b)) => (*a, *b),
                _ => {
                    i += 1;
                    continue;
                }
            };
            match rows.get_mut(i) {
                Some(a) => *a = vb,
                None => {}
            }
            match rows.get_mut(best) {
                Some(b) => *b = vi,
                None => {}
            }
        }
        i += 1;
    }
}

/// 打一帧：`frame N` 前缀行 + 表头 + 排好序的表行。`#[inline(never)]`：帧打印是
/// `cmd_top` 里唯一的输出体，关进独立函数让它对 `.text` 只贡献一份代码
/// （shell 链接脚本给 `.text` 留 16 KiB，第一版把打印循环内联两份直接撞
/// `section .text virtual address range overlaps with .rodata`——本轮实测）。
#[inline(never)]
fn top_print_frame(h: ConsoleHandle, frame: u64, rows: &[TopRow; TOP_ROWS_MAX], n: usize) {
    con_write(h, msg2(M2_TOP_FRAME));
    put_u64(h, frame);
    con_write(h, msg(M_NL));
    con_write(h, msg2(M2_PS_HDR));
    let mut i = 0usize;
    while i < n {
        let Some(r) = rows.get(i) else { break };
        put_proc_row(h, r.pid, r.gen, r.threads, r.terminated, r.pages);
        i += 1;
    }
}

/// `top <秒数>`：按 pages 降序刷新进程表。
///
/// **帧数由参数给**（`top` 无参 = 默认 3 帧；`top 0`/负数/超上限 = usage）——
/// 判定语义"至少两帧"不靠次数硬凑：串口里每帧带 `frame N` 前缀行，宿主机对账按
/// 前缀行数与表行数核。帧间隔 1000 ms 走 [`rt::sleep_ms`]（19 号带时限等待，
/// 任务真阻塞不让 CPU 空转，见该函数注释）。
///
/// 每帧之间 pid/gen 集合**不做**快照间一致性断言（那是内核判据的事，`t_proc_info`
/// 已有"隔离"格）；显示层的职责只是把每一帧如实打出来。
fn cmd_top(c: &Ctx) -> bool {
    // 参数：无参 = 3 帧；有参必须是能读的十进制且 ≤ 5（秒）。解析失败 = usage。
    let frames: u64 = if c.p.args.count() == 0 {
        3
    } else {
        let arg = match c.p.args.get(0) {
            Some(a) => a,
            None => {
                con_write(c.h, msg(M_TOP_USAGE));
                c.st.set_status(1);
                return true;
            }
        };
        match parse_u64(arg) {
            Some(v) if v >= 2 && v <= 5 => v,
            _ => {
                con_write(c.h, msg(M_TOP_USAGE));
                c.st.set_status(1);
                return true;
            }
        }
    };
    let Some(job) = job_of(c) else { return true };
    // 睡眠句柄：ROLE_SELF_PROC（19 号只支持 Proc 对象；SELF_THREAD 会被拒成 -4）。
    // 等自己的 Proc terminate 永不发生 ⇒ 正好睡满 1 s，真阻塞不忙转。
    // 拿不到就没有可睡的对象——如实降级（不假装刷新）。
    // SAFETY: si_va 契约同 job_of（内核校验并映射、只读、存活期不解映射）。
    let sleep_h = match unsafe { rt::handle_of_role(c.si_va, rt::ROLE_SELF_PROC) } {
        Some(h) => h,
        None => {
            con_write(c.h, msg(M_TOP_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    // 行数组在栈上（见 TOP_ROWS_MAX 的注释：static 的地址在 4 GiB+ 基址下会被
    // 取成 32S 绝对重定位，栈才是这个程序里唯一免费的缓冲位）。
    let mut rows: [TopRow; TOP_ROWS_MAX] = [TopRow { pid: 0, gen: 0, threads: 0, terminated: false, pages: 0 }; TOP_ROWS_MAX];
    // 显式把所有格写成已知值（零值），保证 `0..TOP_ROWS_MAX` 全部可读——
    // 不依赖上一次 `top` 残留的任何内容。
    let mut k = 0usize;
    while k < TOP_ROWS_MAX {
        if let Some(slot) = rows.get_mut(k) {
            slot.pid = 0;
            slot.gen = 0;
            slot.threads = 0;
            slot.terminated = false;
            slot.pages = 0;
        }
        k += 1;
    }
    let mut sleeping = true;
    let mut frame = 0u64;
    while frame < frames {
        let n = top_scan(job, &mut rows);
        top_sort(&mut rows, n);
        top_print_frame(c.h, frame, &rows, n);
        frame += 1;
        // 帧间睡 1 s（总时长 = (frames-1) × 1s）；最后一帧之后不再睡。
        // 睡不成的档位（SELF_THREAD 句柄不在/内核等待表没起）：降级成"不睡连打"，
        // 剩下的帧一次打完——显示层如实降级而不是死循环。
        if frame < frames && sleeping {
            if rt::sleep_ms(sleep_h, 1000).is_err() {
                sleeping = false;
            }
        }
    }
    true
}

/// 十进制解析（无堆、不 panic）。空串/非数字/溢出都回 None。
fn parse_u64(b: &[u8]) -> Option<u64> {
    if b.is_empty() {
        return None;
    }
    let mut v: u64 = 0;
    for &c in b {
        if !(c >= b'0' && c <= b'9') {
            return None;
        }
        let d = u64::from(c - b'0');
        v = v.checked_mul(10)?.checked_add(d)?;
    }
    Some(v)
}

/// ADR-134：`kill <pid>` —— 按 pid 杀进程（29 号）。
///
/// pid 只是寻址，授权由内核按"调用者名下的 RIGHT_WRITE Proc 句柄"判
/// （内核反查、走与 18 号同一条杀路径）。shell 这层只解析参数、打结果。
/// `kill` 无参 / 非十进制 / pid 超 u16 ⇒ usage；不静默吞错。
fn cmd_kill(c: &Ctx) -> bool {
    if !allow(c, rt::CAP_KILL) { return true; }
    let arg = match (c.p.err.is_none(), c.p.args.get(0)) {
        (true, Some(a)) => a,
        _ => {
            con_write(c.h, msg(M_KILL_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    let pid = match parse_u64(arg) {
        Some(v) if v <= u64::from(u16::MAX) => v as u16,
        _ => {
            con_write(c.h, msg(M_KILL_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    match rt::process_kill_pid(pid) {
        Ok(_) => {
            c.st.set_status(0);
        }
        Err(e) => {
            c.st.set_status(1);
            con_write(c.h, msg2(M2_KILL_PFX));
            put_u64(c.h, u64::from(pid));
            con_write(c.h, msg2(M2_KILL_MID));
            if e.0 == rt::RTError::BADHANDLE.0 {
                con_write(c.h, msg2(M2_KILL_NOPROC));
            } else if e.0 == rt::RTError::DENIED.0 {
                con_write(c.h, msg2(M2_KILL_PERM));
            } else {
                con_write(c.h, msg2(M2_KILL_ERR));
                put_i64(c.h, e.0);
                con_write(c.h, msg(M_NL));
            }
        }
    }
    true
}

/// ADR-135：`dmesg` —— 把内核串口日志环的最近整行打出来（30 号）。
///
/// 缓冲放**栈上**（`COPY_MAX` 512 字节一页够用；ADR-133 记过：static 在 4 GiB+
/// 用户镜像里会被取成 32S 绝对重定位）。内核只给整行，所以这里直接写出去，
/// 不需要再拼换行——多拼一个会在用户侧造出一条空行，破坏与串口原文的逐行对账。
///
/// 返回 0 行是**成功**（环里还没有完整行），此时什么都不打。
/// ADR-135：`dmesg` —— 内核串口日志环的最近整行（30 号）。
///
/// **⚠ 本命令目前不进判定行，且已知缺陷未归因**：实测 `rt::log_read` 返回之后，
/// 同一任务后续的 `con_write` 全部静默失败（连表头都打不出来），而把 `log_read`
/// 换成任何别的调用则正常。内核侧 30 号有自己的判据 `t_log_read`（十格全绿 +
/// 变异证红），所以问题在"30 号返回后的用户态上下文"这一侧，**根因未归因**
/// （候选：trap 帧/被调用者保存寄存器、串口行锁状态）。记在 BACKLOG，留作独立一片。
/// 命令本身保留：内核面已验，等根因定位后接进 argv 判据即可。
fn cmd_dmesg(c: &Ctx) -> bool {
    if !allow(c, rt::CAP_LOG) { return true; }
    // 只接受无参形式：过滤/翻页属后续片，带参一律 usage（不静默忽略）。
    if c.p.err.is_some() || c.p.args.count() != 0 {
        con_write(c.h, msg(M_DMESG_USAGE));
        c.st.set_status(1);
        return true;
    }
    let mut buf = [0u8; 256];
    match rt::log_read(&mut buf) {
        Ok((_lines, bytes)) => {
            // 内核回的是"环里最近整行的字节数"，可能大于本次请求长度
            // （30 号按环容量算）⇒ 必须夹到缓冲长度。
            let n = (bytes as usize).min(buf.len());
            if n > 0 {
                if let Some(s) = buf.get(..n) {
                    con_write(c.h, s);
                }
            }
        }
        Err(e) => {
            con_write(c.h, msg(M_DMESG_ERR));
            c.st.set_status(1);
            put_i64(c.h, e.0);
            con_write(c.h, msg(M_NL));
        }
    }
    true
}

/// ADR-136：`lspci` —— 把 PCI 设备清单按行打出来（31 号）。
///
/// 每台一行：`bus dev func vendor device class`，全部**十进制**（shell 只有
/// 十进制打印，十六进制属后续片；判据比对的是数字本身，不是格式）。
/// 缓冲 256 字节 = 8 条/次（栈预算，与 `dmesg` 同一条纪律），配合 31 号的
/// 游标语义分页取完。
fn cmd_lspci(c: &Ctx) -> bool {
    if !allow(c, rt::CAP_DEV) { return true; }
    if c.p.err.is_some() || c.p.args.count() != 0 {
        con_write(c.h, msg(M_LSPCI_USAGE));
        c.st.set_status(1);
        return true;
    }
    const REC: usize = rt::PCI_ENUM_REC; // 32
    let mut buf = [0u8; 8 * REC];
    let mut cursor = 0u64;
    loop {
        match rt::pci_enum(&mut buf, cursor) {
            Ok((next, n)) => {
                let mut i = 0usize;
                while i < n as usize {
                    let off = i * REC;
                    if let Some(r) = buf.get(off..off + REC) {
                        let bdf = u32::from_le_bytes([r[8], r[9], r[10], r[11]]);
                        let vd = u32::from_le_bytes([r[12], r[13], r[14], r[15]]);
                        let c08 = u32::from_le_bytes([r[16], r[17], r[18], r[19]]);
                        let class = (c08 >> 8) & 0xFFFFFF;
                        put_hex8(c.h, ((bdf >> 16) & 0xFF) as u8);
                        put_byte(c.h, b':');
                        put_hex8(c.h, ((bdf >> 11) & 0x1F) as u8);
                        put_byte(c.h, b'.');
                        put_hex1(c.h, ((bdf >> 8) & 0x7) as u8);
                        con_write(c.h, msg2(M2_COLON_SP));
                        put_hex8(c.h, ((class >> 16) & 0xFF) as u8);
                        put_hex8(c.h, ((class >> 8) & 0xFF) as u8);
                        put_byte(c.h, b':');
                        put_byte(c.h, b' ');
                        let vid = (vd & 0xFFFF) as u16;
                        let did = ((vd >> 16) & 0xFFFF) as u16;
                        put_hex16(c.h, vid);
                        put_byte(c.h, b':');
                        put_hex16(c.h, did);
                        con_write(c.h, msg(M_NL));
                    }
                    i += 1;
                }
                if next == 0 {
                    break;
                }
                cursor = u64::from(next);
            }
            Err(_e) => {
                con_write(c.h, msg(M_LSPCI_USAGE));
                c.st.set_status(1);
                break;
            }
        }
    }
    true
}

/// ADR-137：`uptime` —— 启动以来的微秒数（32 号）。
///
/// 无参：打 `put_u64(微秒)` + 换行。带参一律 usage（不静默忽略）。
/// 内核没锚点/没标定时回 `-1`，原样打出来——**不把错误读成 0**
/// （0 会被读成"刚开机"，那是骗人的另一种形状）。
fn cmd_uptime(c: &Ctx) -> bool {
    if c.p.err.is_some() || c.p.args.count() != 0 {
        con_write(c.h, msg(M_UPTIME_USAGE));
        c.st.set_status(1);
        return true;
    }
    match rt::uptime_us() {
        Ok(us) => {
            con_write(c.h, msg2(M2_UP_PFX));
            put_u64(c.h, us / 1_000_000);
            put_byte(c.h, b'.');
            put_u64_zeropad(c.h, us % 1_000_000, 6);
            con_write(c.h, msg2(M2_UP_SUF));
        }
        Err(e) => {
            put_i64(c.h, e.0);
            con_write(c.h, msg(M_NL));
        }
    }
    true
}

/// ADR-137 续：`sleep <ms>` —— 睡指定毫秒（19 号带时限等待的薄壳）。
///
/// **为什么这就是内核原语**：`signals = 0` 的 19 号等一个永不置位的信号图，
/// 唯一出路是超时 ⇒ 真阻塞、不让 CPU 空转（`rt::sleep_ms` 的注释已记）。
/// 句柄用 `ROLE_SELF_PROC`（19 号只支持 Proc 对象；等自己的 Proc terminate 永不发生 ⇒ 睡满超时）。
/// 范围 1..=`rt::WAIT_MAX_MS`（60000）：0 毫秒没有语义（usage），超过上限
/// 内核回 `-1`（WAIT_MAX_MS 双侧同数）。
/// 成功**无输出**（Unix 惯例）；错误打码（-1/-4）。
fn cmd_sleep(c: &Ctx) -> bool {
    let ms = match (c.p.err.is_none(), c.p.args.get(0)) {
        (true, Some(a)) => match parse_u64(a) {
            Some(v) if v >= 1 && v <= rt::WAIT_MAX_MS => v,
            _ => {
                con_write(c.h, msg(M_SLEEP_USAGE));
                c.st.set_status(1);
                return true;
            }
        },
        _ => {
            con_write(c.h, msg(M_SLEEP_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    // **ROLE_SELF_PROC 而不是 SELF_THREAD**：19 号今天只支持 Proc 对象
    // （user.rs 的 wait_on_proc：非 Proc 一律 -4），Thread 句柄直接被拒——
    // 实测 SELF_THREAD 会打出 -4。等**自己的 Proc** terminate 永不发生 ⇒ 正好睡满超时，
    // 语义等价且真阻塞。（`cmd_top` 的同款欠账已在 §401 修复，见其 694–698 行。）
    let h = match unsafe { rt::handle_of_role(c.si_va, rt::ROLE_SELF_PROC) } {
        Some(h) => h,
        None => {
            con_write(c.h, msg(M_SLEEP_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    if let Err(e) = rt::sleep_ms(h, ms) {
        put_i64(c.h, e.0);
        con_write(c.h, msg(M_NL));
    }
    true
}

/// ADR-144：`ip link` / `ip addr` —— 35 号读数的显示层。
///
/// 两个子命令各打一行（无堆、无格式库）：
/// `link` → MAC + mtu + state；`addr` → 本机 IP + 网关 + DNS。
/// 读数包的 mtu/link 是**设备的原始读数**，不猜默认值。
#[inline(never)]
fn cmd_ip(c: &Ctx) -> bool {
    let bare = c.p.err.is_none() && c.p.args.count() == 0;
    let sub = match (c.p.err.is_none(), c.p.args.get(0)) {
        (true, Some(a)) => a,
        (true, None) if bare => &b"addr"[..],
        _ => {
            con_write(c.h, msg(M_IP_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    let is_link = sub.len() == 4 && matches!(sub.first(), Some(b'l'));
    let is_addr = sub.len() == 4 && matches!(sub.first(), Some(b'a'));
    let is_neigh = sub.len() == 5 && matches!(sub.first(), Some(b'n'));
    let is_route = sub.len() == 5 && matches!(sub.first(), Some(b'r'));
    let is_lease = sub == b"lease";
    if is_neigh {
        return cmd_ip_neigh(c);
    }
    if is_lease {
        return cmd_ip_lease(c);
    }
    if !is_link && !is_addr && !is_route {
        con_write(c.h, msg(M_IP_USAGE));
        c.st.set_status(1);
        return true;
    }
    let info = match rt::net_info() {
        Ok(v) => v,
        Err(e) => {
            put_i64(c.h, e.0);
            con_write(c.h, msg(M_NL));
            return true;
        }
    };
    if is_route {
        con_write(c.h, msg2(M2_IP_ROUTE_DEF));
        put_dotted(c.h, info.get(10..14));
        con_write(c.h, msg2(M2_IP_ROUTE_DEV));
        let mut net = [0u8; 4];
        let mut k = 0usize;
        while k < 4 {
            let ipb = info.get(6 + k).copied().unwrap_or(0);
            let mkb = info.get(24 + k).copied().unwrap_or(0);
            net[k] = ipb & mkb;
            k += 1;
        }
        put_dotted(c.h, Some(&net));
        put_byte(c.h, b'/');
        put_u64(c.h, u64::from(mask_prefix(&info)));
        con_write(c.h, msg2(M2_IP_ROUTE_NET));
        put_dotted(c.h, info.get(6..10));
        con_write(c.h, msg(M_NL));
        c.st.set_status(0);
        return true;
    }
    if bare || is_addr {
        ip_show_addr(c, &info);
        return true;
    }
    ip_show_link(c, &info);
    true
}

/// `ip link` 展示层（`ifconfig`/`ipconfig` 复用，inline(never) 控栈）。
#[inline(never)]
fn ip_show_link(c: &Ctx, info: &[u8]) {
    let up = info_u16(info, 20) != 0;
    con_write(c.h, msg2(M2_IP_IF));
    con_write(c.h, if up { msg2(M2_IP_UP) } else { msg2(M2_IP_DOWN) });
    con_write(c.h, msg2(M2_IP_IF_MID));
    put_u64(c.h, u64::from(info_u16(info, 18)));
    con_write(c.h, msg2(M2_IP_STATE));
    con_write(c.h, if up { msg2(M2_IP_UP) } else { msg2(M2_IP_DOWN) });
    con_write(c.h, msg(M_NL));
    con_write(c.h, msg2(M2_IP_ETHER));
    put_mac(c.h, info.get(0..6).unwrap_or(&[]));
    con_write(c.h, msg(M_NL));
}

#[inline(never)]
fn ip_show_addr(c: &Ctx, info: &[u8]) {
    ip_show_link(c, info);
    con_write(c.h, msg2(M2_IP_INET));
    put_dotted(c.h, info.get(6..10));
    put_byte(c.h, b'/');
    put_u64(c.h, u64::from(mask_prefix(info)));
    con_write(c.h, msg2(M2_IP_BRD));
    let brd = bcast_addr(info);
    put_dotted(c.h, Some(&brd));
    con_write(c.h, msg2(M2_IP_SCOPE));
    con_write(c.h, msg2(M2_IP_GW));
    put_dotted(c.h, info.get(10..14));
    con_write(c.h, msg(M_NL));
    con_write(c.h, msg2(M2_IP_DNS));
    put_dotted(c.h, info.get(14..18));
    con_write(c.h, msg(M_NL));
}

/// `ifconfig` / `ipconfig`：常见网络配置习惯命令别名，输出 link + addr 两行。
#[inline(never)]
fn cmd_ifconfig(c: &Ctx) -> bool {
    if c.p.err.is_some() || !trim_ascii(c.p.rest).is_empty() {
        con_write(c.h, msg(M_IF_USAGE));
        c.st.set_status(1);
        return true;
    }
    let info = match rt::net_info() {
        Ok(v) => v,
        Err(e) => {
            put_i64(c.h, e.0);
            con_write(c.h, msg(M_NL));
            return true;
        }
    };
    let up = info_u16(&info, 20) != 0;
    con_write(c.h, if up { msg2(M2_IF_FLAGS_UP) } else { msg2(M2_IF_FLAGS_DOWN) });
    put_u64(c.h, u64::from(info_u16(&info, 18)));
    con_write(c.h, msg(M_NL));
    con_write(c.h, msg2(M2_IF_INET));
    put_dotted(c.h, info.get(6..10));
    con_write(c.h, msg2(M2_IF_NETMASK));
    put_dotted(c.h, info.get(24..28));
    con_write(c.h, msg2(M2_IF_BCAST));
    let brd = bcast_addr(&info);
    put_dotted(c.h, Some(&brd));
    con_write(c.h, msg(M_NL));
    con_write(c.h, msg2(M2_IF_ETHER));
    put_mac(c.h, info.get(0..6).unwrap_or(&[]));
    con_write(c.h, msg(M_NL));
    con_write(c.h, msg2(M2_IF_GW));
    put_dotted(c.h, info.get(10..14));
    con_write(c.h, msg2(M2_IF_DNS));
    put_dotted(c.h, info.get(14..18));
    con_write(c.h, msg(M_NL));
    true
}

/// ADR-791：`ip lease` —— 从 35 号读数块读出的只读租约诊断。
///
/// 三种来源分开打：`dhcp` 带服务器/租约/已用/剩余；`static` 明示非 DHCP；
/// `none` 表示没有地址。字段缺失时显示 `lease=unknown`，不把 0 当已知租约。
#[inline(never)]
fn cmd_ip_lease(c: &Ctx) -> bool {
    let info = match rt::net_info() {
        Ok(v) => v,
        Err(e) => {
            put_i64(c.h, e.0);
            con_write(c.h, msg(M_NL));
            return true;
        }
    };
    let Some(v) = aurora_shell_core::decode_net_lease(&info) else {
        con_write(c.h, msg(M_IP_USAGE));
        c.st.set_status(1);
        return true;
    };
    con_write(c.h, msg2(M2_LEASE_TYPE));
    match v.kind {
        aurora_shell_core::NetLeaseKind::Dhcp => con_write(c.h, msg2(M2_LEASE_K_DHCP)),
        aurora_shell_core::NetLeaseKind::Static => con_write(c.h, msg2(M2_LEASE_K_STATIC)),
        aurora_shell_core::NetLeaseKind::None => con_write(c.h, msg2(M2_LEASE_K_NONE)),
    }
    con_write(c.h, msg(M_NL));
    con_write(c.h, msg2(M2_LEASE_IP));
    put_dotted(c.h, Some(&v.ip));
    con_write(c.h, msg(M_NL));
    con_write(c.h, msg2(M2_LEASE_GW));
    put_dotted(c.h, Some(&v.gateway));
    con_write(c.h, msg(M_NL));
    con_write(c.h, msg2(M2_LEASE_DNS));
    put_dotted(c.h, Some(&v.dns));
    con_write(c.h, msg(M_NL));
    if v.kind == aurora_shell_core::NetLeaseKind::Dhcp {
        con_write(c.h, msg2(M2_LEASE_SERVER));
        put_dotted(c.h, Some(&v.server));
        con_write(c.h, msg(M_NL));
        if v.lease_secs == 0 {
            con_write(c.h, msg2(M2_LEASE_LEASE));
            con_write(c.h, msg2(M2_LEASE_UNKNOWN));
            con_write(c.h, msg2(M2_LEASE_AGE));
            put_u64(c.h, u64::from(v.age_secs));
            con_write(c.h, msg2(M2_LEASE_S));
            con_write(c.h, msg(M_NL));
        } else {
            con_write(c.h, msg2(M2_LEASE_LEASE));
            put_u64(c.h, u64::from(v.lease_secs));
            con_write(c.h, msg2(M2_LEASE_S));
            con_write(c.h, msg2(M2_LEASE_AGE));
            put_u64(c.h, u64::from(v.age_secs));
            con_write(c.h, msg2(M2_LEASE_S));
            con_write(c.h, msg2(M2_LEASE_LEFT));
            put_u64(c.h, u64::from(v.left_secs));
            con_write(c.h, msg2(M2_LEASE_S));
            con_write(c.h, msg(M_NL));
        }
    }
    true
}

/// ADR-145：`ip neigh` —— 内核 ARP 表的只读展示。
///
/// 分页形状与 31 号 lspci / 27 号 ps 同族：`cursor` 从 0 开始，
/// 每次读回 `(next, n)`，`n == 0` 即到尾。每条打一行 `IP  MAC`（MAC 固定两位十六进制小写）。
#[inline(never)]
fn cmd_ip_neigh(c: &Ctx) -> bool {
    let mut buf = [0u8; 80];   // 8 条 × 10 字节
    let mut cursor = 0u32;
    loop {
        match rt::arp_enum(cursor, &mut buf) {
            Ok((next, n)) => {
                if n == 0 { break; }
                let mut k = 0usize;
                while k < n as usize {
                    let at = k * rt::ARP_RECORD_LEN;
                    put_dotted(c.h, buf.get(at..at + 4));
                    con_write(c.h, msg2(M2_IP_NEIGH_DEV));
                    put_mac(c.h, buf.get(at + 4..at + 10).unwrap_or(&[]));
                    con_write(c.h, msg(M_NL));
                    k += 1;
                }
                cursor = next;
            }
            Err(e) => {
                put_i64(c.h, e.0);
                con_write(c.h, msg(M_NL));
                return true;
            }
        }
    }
    true
}

/// 打 `a.b.c.d`（省掉每段重复的点号）。
fn put_dotted(h: rt::Handle, src: Option<&[u8]>) {
    let mut k = 0usize;
    while k < 4 {
        let b = src.and_then(|s| s.get(k)).copied().unwrap_or(0);
        put_u64(h, u64::from(b));
        if k + 1 < 4 { con_write(h, msg(M_PING_DOT)); }
        k += 1;
    }
}

/// 一字节十六进制，**固定两位**（MAC 的显示形状）。
fn put_hex8(h: rt::Handle, v: u8) {
    let hi = (v >> 4) & 0x0F;
    let lo = v & 0x0F;
    put_hex1(h, hi);
    put_hex1(h, lo);
}

fn put_hex1(h: rt::Handle, d: u8) {
    let ch = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
    con_write(h, core::slice::from_ref(&ch));
}

/// 把 `arg` 解析成**绝对路径**（写进 `out`，返回长度）：
/// - 以 `/` 开头按原样，否则接在当前目录后面；
/// - `.` 跳过、`..` 回退一级、连续 `/` 折叠、根上的 `..` 仍是根；
/// - 越界（> out.len()-1）给 `None`，**不截断**。
///
/// **全程 `get`/`get_mut`，不做会失败的切片索引**：`out[len] = …`、`copy_from_slice`
/// 这类写法在 `relocation-model=static` 下会把 panic Location 提升成 `.rodata` 常量，
/// 取址即 32 位绝对重定位（本仓已在 `put_u64` 与 `dispatch+0xce9` 上各撞过；本轮第一次
/// 是 cmd_cd 里的 `cwd[..n].copy_from_slice`）。
/// S3 补完：供 `main.rs` 的重定向执行解析目标路径（与 cat/write 同一归一规则）。
pub fn resolve_redir_path(st: &ShellState, target: &[u8], out: &mut [u8; 160]) -> Option<usize> {
    resolve_path(st, Some(target), out)
}

/// 输出重定向统一走 `/w` 挂载点；输入重定向仍用只读根解析。
pub fn resolve_write_path(st: &ShellState, target: &[u8], out: &mut [u8; 160]) -> Option<usize> {
    let n = resolve_path(st, Some(target), out)?;
    if out.get(0) == Some(&b'/') && out.get(1) == Some(&b'w')
        && (n == 2 || out.get(2) == Some(&b'/'))
    {
        return Some(n);
    }
    if n + 2 > out.len() { return None; }
    let mut i = n;
    while i > 0 {
        *out.get_mut(i + 1)? = *out.get(i - 1)?;
        i -= 1;
    }
    *out.get_mut(0)? = b'/';
    *out.get_mut(1)? = b'w';
    Some(n + 2)
}

#[inline(never)]
fn resolve_path(st: &ShellState, arg: Option<&[u8]>, out: &mut [u8; 160]) -> Option<usize> {
    let arg: &[u8] = match arg {
        Some(a) => a,
        None => st.cwd.get(..0)?,
    };
    // 先拼出"原始路径"：绝对参数直接用；相对参数接在 cwd 后面。
    let mut j = [0u8; 160];
    let mut jl = 0usize;
    let absolute = !arg.is_empty() && arg.first() == Some(&b'/');
    if !absolute {
        let mut k = 0usize;
        while k < st.cwd_len {
            *j.get_mut(jl)? = *st.cwd.get(k)?;
            jl += 1;
            k += 1;
        }
        // cwd 与参数之间补一个 `/`（cwd 恒以非 `/` 结尾，根 "/" 除外）。
        if jl > 0 && j.get(jl - 1) != Some(&b'/') {
            *j.get_mut(jl)? = b'/';
            jl += 1;
        }
    }
    let mut i = 0usize;
    while i < arg.len() {
        *j.get_mut(jl)? = *arg.get(i)?;
        jl += 1;
        i += 1;
    }
    // 归一：逐组件写回 out。
    let mut len = 1usize;
    *out.get_mut(0)? = b'/';
    let mut ci = 0usize;
    while ci <= jl {
        while ci < jl && j.get(ci) == Some(&b'/') {
            ci += 1;
        }
        let cs = ci;
        while ci < jl && j.get(ci) != Some(&b'/') {
            ci += 1;
        }
        let ce = ci;
        if ce == cs {
            break;
        }
        let n = ce - cs;
        if n == 1 && j.get(cs) == Some(&b'.') {
            continue;
        }
        if n == 2 && j.get(cs) == Some(&b'.') && j.get(cs + 1) == Some(&b'.') {
            while len > 1 {
                len -= 1;
                if out.get(len) == Some(&b'/') {
                    break;
                }
            }
            continue;
        }
        if len > 1 {
            if len >= out.len() - 1 {
                return None;
            }
            *out.get_mut(len)? = b'/';
            len += 1;
        }
        if len + n > out.len() - 1 {
            return None;
        }
        let mut k = 0usize;
        while k < n {
            *out.get_mut(len + k)? = *j.get(cs + k)?;
            k += 1;
        }
        len += n;
    }
    Some(len)
}

/// 目标是不是目录：打开拿句柄 → 25 号 stat → 看 kind 字节 → 关。
fn path_is_dir(path: &[u8]) -> Result<bool, rt::RTError> {
    let h = rt::file_open(path, 0)?;
    // 根目录的 kind 是 3（`STAT_KIND_ROOT`），子目录是 2 —— 两个都算目录。
    let r = rt::file_stat(h)
        .map(|s| s.bytes[7] == rt::STAT_KIND_DIR || s.bytes[7] == rt::STAT_KIND_ROOT);
    let _ = rt::handle_close(h);
    r
}

/// `pwd`：打当前目录。
fn cmd_pwd(c: &Ctx) -> bool {
    // ADR-795：Linux `pwd` 只打路径，不带 `pwd: ` 前缀。
    // `cwd[..len]` 的越界检查会生成 panic Location（static 模型下 .rodata 32 位重定位）。
    let cur = c.st.cwd.get(..c.st.cwd_len).unwrap_or(c.st.cwd.as_slice());
    con_write(c.h, cur);
    con_write(c.h, msg(M_NL));
    true
}

/// `cd [path]`：默认回根。先解析成绝对路径、再核目标真是目录，才替换。
fn cmd_cd(c: &mut Ctx) -> bool {
    // 空切片也走局部数组：`&[]` 会被提升成 .rodata 常量，取址就是 32 位绝对重定位。
    let arg = match c.p.args.get(0) {
        Some(a) if c.p.err.is_none() && !a.is_empty() => Some(a),
        _ => None,
    };
    let mut buf = [0u8; 160];
    let Some(n) = resolve_path(c.st, arg, &mut buf) else {
        con_write(c.h, msg(M_CD_USAGE));
        con_write(c.h, msg(M_NL));
        c.st.set_status(1);
        return true;
    };
    // `&buf[..n]` 的越界检查也会生成 panic Location（本轮实测在 .rodata 里抓到）；
    // 换成 `get(..n)`，失败按 usage 拒。
    let Some(img) = buf.get(..n) else {
        con_write(c.h, msg(M_CD_USAGE));
        con_write(c.h, msg(M_NL));
        c.st.set_status(1);
        return true;
    };
    match path_is_dir(img) {
        Ok(true) => {
            // 手写逐字节写回（get/get_mut），不生成 panic 位置；超长按 usage 拒。
            let mut k = 0usize;
            let mut ok = true;
            while k < n {
                match (c.st.cwd.get_mut(k), buf.get(k)) {
                    (Some(d), Some(s)) => *d = *s,
                    _ => {
                        ok = false;
                        break;
                    }
                }
                k += 1;
            }
            if ok {
                c.st.cwd_len = n;
                c.st.set_status(0);
            } else {
                con_write(c.h, msg(M_CD_USAGE));
                con_write(c.h, msg(M_NL));
                c.st.set_status(1);
            }
        }
        Ok(false) => {
            con_write(c.h, msg(M_CD));
            con_write(c.h, img);
            con_write(c.h, msg2(M2_ERR_NOTDIR));
            c.st.set_status(1);
        }
        Err(e) => {
            write_err2(c, msg(M_CD), img, e);
        }
    }
    true
}

/// `ls [path]`：默认列根。每条一行：`d <短名>` 或 `f <短名> <字节数>`，末尾 `ls: <条数> entries`。
/// ADR-794：`ls -l` 改走 Linux 风格长格式（`ll` 同款）；默认形态保持机器可对账旧格式。
fn cmd_ls(c: &Ctx) -> bool {
    if c.p.err.is_none() {
        if let Some(flag) = c.p.args.get(0) {
            if flag.len() == 2
                && flag.first().copied() == Some(b'-')
                && flag.get(1).copied() == Some(b'l')
            {
                return ll_run(c, 1);
            }
        }
    }
    let raw = match c.p.args.get(0) {
        Some(a) if c.p.err.is_none() && !a.is_empty() => Some(a),
        _ => None,
    };
    let mut abuf = [0u8; 160];
    let Some(al) = resolve_path(c.st, raw, &mut abuf) else {
        con_write(c.h, msg(M_LS));
        con_write(c.h, msg(M_RUN_ERR));
        con_write(c.h, msg(M_NL));
        c.st.set_status(1);
        return true;
    };
    let Some(path) = abuf.get(..al) else {
        con_write(c.h, msg(M_LS));
        con_write(c.h, msg(M_RUN_ERR));
        con_write(c.h, msg(M_NL));
        c.st.set_status(1);
        return true;
    };
    let r = rt::dir_list(path, |e| {
        con_write(c.h, if e.long.is_empty() { e.name } else { e.long });
        con_write(c.h, msg(M_NL));
    });
    match r {
        Ok(_) => {
            c.st.set_status(0);
        }
        Err(e) => {
            write_err2(c, msg(M_LS), path, e);
        }
    }
    true
}

/// ADR-794：`ll [path]` / `ls -l [path]` —— Linux `ls -l` 风格长格式。
///
/// 每行只打印**真实存在**的字段：属性投影出的 10 字符模式串（FAT 只有只读位，
/// 映射规则见 `aurora_shell_core::ls_mode`）、右对齐大小（8 列）、FAT 写回时间
/// `YYYY-MM-DD HH:MM`（缺失显示 `-`，不编时间）、名字（长名优先）。
/// 没有属主/属组/硬链接数：FAT 不提供这些字段，不用占位符编造。
/// 不打印目录表头与条数尾巴，保持 Linux `ls -l` 的输出形状。
#[inline(never)]
fn cmd_ll(c: &Ctx) -> bool {
    ll_run(c, 0)
}

/// 右对齐十进制（左侧补空格到 `width` 列）。
fn put_u64_width(h: ConsoleHandle, v: u64, width: usize) {
    let mut digits = 1usize;
    let mut t = v;
    while t >= 10 {
        t /= 10;
        digits += 1;
    }
    let mut pad = width;
    while pad > digits {
        con_write(h, msg(M_SP));
        pad -= 1;
    }
    put_u64(h, v);
}

/// `ll` / `ls -l` 的共体：`argi` 是路径参数的下标（`ll` 为 0，`ls -l` 为 1）。
#[inline(never)]
fn ll_run(c: &Ctx, argi: usize) -> bool {
    let raw = match (c.p.err.is_none(), c.p.args.get(argi)) {
        (true, Some(a)) if !a.is_empty() => Some(a),
        _ => None,
    };
    let mut abuf = [0u8; 160];
    let Some(al) = resolve_path(c.st, raw, &mut abuf) else {
        con_write(c.h, msg(M_LS));
        con_write(c.h, msg(M_RUN_ERR));
        con_write(c.h, msg(M_NL));
        c.st.set_status(1);
        return true;
    };
    let Some(path) = abuf.get(..al) else {
        con_write(c.h, msg(M_LS));
        con_write(c.h, msg(M_RUN_ERR));
        con_write(c.h, msg(M_NL));
        c.st.set_status(1);
        return true;
    };
    let r = rt::dir_list(path, |e| {
        let mut mode = [0u8; 10];
        let ml = aurora_shell_core::ls_mode(e.kind, e.attr, &mut mode);
        con_write(c.h, mode.get(..ml).unwrap_or(&[]));
        con_write(c.h, msg(M_SP));
        con_write(c.h, msg(M_SP));
        put_u64_width(c.h, u64::from(e.size), 8);
        con_write(c.h, msg(M_SP));
        con_write(c.h, msg(M_SP));
        let mut dt = [0u8; 16];
        let dl = aurora_shell_core::fat_datetime(e.write_date, e.write_time, &mut dt);
        con_write(c.h, dt.get(..dl).unwrap_or(&[]));
        con_write(c.h, msg(M_SP));
        con_write(c.h, msg(M_SP));
        con_write(c.h, if e.long.is_empty() { e.name } else { e.long });
        con_write(c.h, msg(M_NL));
    });
    match r {
        Ok(_) => {
            c.st.set_status(0);
        }
        Err(e) => {
            write_err2(c, msg(M_LS), path, e);
        }
    }
    true
}

/// `cat <path>`：原样打印文件字节，随后一行 `cat: <字节数> bytes= fnv=<FNV-1a 64>`。
/// 那条尾巴是**第二台仪器**：宿主机用自己解析 FAT 的同一份字节算同一个数（行里对得上）。
fn cmd_cat(c: &Ctx) -> bool {
    if !allow(c, rt::CAP_READ) {
        c.st.set_status(1);
        return true;
    }
    let path = match (c.p.err.is_none(), c.p.args.get(0)) {
        (true, Some(a)) if !a.is_empty() => a,
        _ => {
            con_write(c.h, msg(M_CAT_USAGE));
            con_write(c.h, msg(M_NL));
            c.st.set_status(1);
            return true;
        }
    };
    let mut abuf = [0u8; 160];
    let Some(al) = resolve_path(c.st, Some(path), &mut abuf) else {
        con_write(c.h, msg(M_CAT));
        con_write(c.h, msg(M_RUN_ERR));
        con_write(c.h, msg(M_NL));
        c.st.set_status(1);
        return true;
    };
    let Some(path) = abuf.get(..al) else {
        con_write(c.h, msg(M_CAT));
        con_write(c.h, msg(M_RUN_ERR));
        con_write(c.h, msg(M_NL));
        c.st.set_status(1);
        return true;
    };
    let r = rt::cat_each(path, |b| {
        con_write(c.h, b);
    });
    match r {
        Ok(_) => {
            c.st.set_status(0);
        }
        Err(e) => {
            write_err2(c, msg(M_CAT), path, e);
        }
    }
    true
}

/// ADR-149：`lsdev` —— 设备类只读视图（31 号记录的分组统计）。
///
/// **不创建空的 Device/Driver trait**（AGENTS 硬约束）：今天唯一真实的设备
/// 枚举出口就是 31 号 `pci_enum`，它的 32 字节记录里已经有 class code。
/// 按 class 高字节分五类（01 存储 / 02 网络 / 03 显示 / 06 桥 / 其余），
/// 每类打一行 `class 0x<高字节> count=<数>`——纯显示层、零新号。
#[inline(never)]
fn cmd_lsdev(c: &Ctx) -> bool {
    if c.p.err.is_some() || c.p.args.count() != 0 {
        con_write(c.h, msg(M_LSDEV_USAGE));
        c.st.set_status(1);
        return true;
    }
    let mut classes = [0u32; 16];
    let mut counts = [0u32; 16];
    let mut kinds = 0usize;
    const REC: usize = rt::PCI_ENUM_REC;
    let mut buf = [0u8; 8 * REC];
    let mut cursor = 0u64;
    loop {
        match rt::pci_enum(&mut buf, cursor) {
            Ok((next, n)) => {
                let mut i = 0usize;
                while i < n as usize {
                    let off = i * REC;
                    let ch = match buf.get(off + 16..off + 20) {
                        Some(s) => {
                            let c08 = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                            (c08 >> 16) & 0xFF
                        }
                        None => 0xFF,
                    };
                    let mut k = 0usize;
                    let mut slot = kinds;
                    while k < kinds {
                        if classes.get(k).copied().unwrap_or(0) == ch { slot = k; break; }
                        k += 1;
                    }
                    if slot == kinds && kinds < 16 {
                        classes[kinds] = ch;
                        kinds += 1;
                    }
                    if let Some(v) = counts.get_mut(slot) { *v += 1; }
                    i += 1;
                }
                if next == 0 { break; }
                cursor = u64::from(next);
            }
            Err(_) => break,
        }
    }
    con_write(c.h, msg2(M2_LSDEV_HDR));
    let mut k = 0usize;
    while k < kinds {
        let code = classes.get(k).copied().unwrap_or(0);
        let (nm, nm_len) = if code == 0x01 {
            (msg(M_CLASS_BLK), 3usize)
        } else if code == 0x02 {
            (msg(M_CLASS_NET), 3usize)
        } else if code == 0x03 {
            (msg(M_CLASS_DISPLAY), 7usize)
        } else if code == 0x06 {
            (msg(M_CLASS_BRIDGE), 6usize)
        } else {
            (msg(M_CLASS_OTHER), 5usize)
        };
        put_byte(c.h, b'0');
        put_byte(c.h, b'x');
        put_hex8(c.h, code as u8);
        con_write(c.h, msg2(M2_SP2));
        con_write(c.h, nm);
        put_pad(c.h, nm_len, 10);
        put_u64(c.h, u64::from(counts.get(k).copied().unwrap_or(0)));
        con_write(c.h, msg(M_NL));
        k += 1;
    }
    true
}

/// ADR-149：`devctl status` —— 驱动认领概览。
///
/// 每类打一行 `class 0x<k> count=<n>`，末行 `devctl status count=<总数>`。
/// **不做名字映射**：任何"选一个字符串"的形状都会让 LLVM 生成
/// `.Lswitch.table`（R_X86_64_32S，4 GiB+ 基址下链接期就炸）。
#[inline(never)]
fn cmd_devctl_status(c: &Ctx) -> bool {
    const REC: usize = rt::PCI_ENUM_REC;
    let mut buf = [0u8; 8 * REC];
    let mut cursor = 0u64;
    let mut counts = [0u32; 16];
    let mut total = 0u32;
    loop {
        match rt::pci_enum(&mut buf, cursor) {
            Ok((next, n)) => {
                let mut i = 0usize;
                while i < n as usize {
                    let off = i * REC;
                    let ch = match buf.get(off + 16..off + 20) {
                        Some(s) => (u32::from_le_bytes([s[0], s[1], s[2], s[3]]) >> 16) & 0xFF,
                        None => 0xFF,
                    };
                    let k = (ch & 0x0F) as usize;
                    if let Some(v) = counts.get_mut(k) { *v += 1; }
                    total += 1;
                    i += 1;
                }
                if next == 0 { break; }
                cursor = u64::from(next);
            }
            Err(_) => break,
        }
    }
    con_write(c.h, msg2(M2_DEVCTL_HDR));
    let mut k = 0usize;
    while k < 16 {
        if counts.get(k).copied().unwrap_or(0) != 0 {
            put_byte(c.h, b'0');
            put_byte(c.h, b'x');
            put_hex8(c.h, k as u8);
            con_write(c.h, msg2(M2_SP2));
            put_u64(c.h, u64::from(counts.get(k).copied().unwrap_or(0)));
            con_write(c.h, msg(M_NL));
        }
        k += 1;
    }
    con_write(c.h, msg2(M2_DEVCTL_TOTAL));
    put_u64(c.h, u64::from(total));
    con_write(c.h, msg(M_NL));
    true
}

/// `devctl` 薄壳：只做子命令解析，实际输出在 `cmd_devctl_status`。
/// 拆开是为了不让解析分支的常量与输出常量被 LLVM 合并提升成一个 48 字节
/// .rodata 数组（那会在 4 GiB+ 基址下产生 R_X86_64_32S）。
#[inline(never)]
fn cmd_devctl(c: &Ctx) -> bool {
    let sub = match (c.p.err.is_none(), c.p.args.get(0)) {
        (true, Some(a)) => a,
        _ => { con_write(c.h, msg(M_DEVCTL_USAGE)); c.st.set_status(1); return true; }
    };
    if sub.len() != 6 || !matches!(sub.first(), Some(b's')) {
        con_write(c.h, msg(M_DEVCTL_USAGE));
        c.st.set_status(1);
        return true;
    }
    cmd_devctl_status(c)
}

/// ADR-150：`whoami` —— 当前凭据的登录名。
///
/// **没有凭据就说没有**（`no cred`），不编一个 `root`：
/// 身份来自 38 号读回的凭据对象，不是 shell 自己猜的。
#[inline(never)]
fn cmd_whoami(c: &Ctx) -> bool {
    if c.p.err.is_some() || c.p.args.count() != 0 {
        con_write(c.h, msg(M_WHOAMI_USAGE));
        c.st.set_status(1);
        return true;
    }
    let rec = match rt::cred_self() {
        Ok(v) => v,
        Err(_) => {
            con_write(c.h, msg(M_CRED_NONE));
            con_write(c.h, msg(M_NL));
            return true;
        }
    };
    let n = rec.get(17).copied().unwrap_or(0) as usize;
    let mut k = 0usize;
    while k < n && k < rt::CRED_NAME_MAX {
        put_byte(c.h, rec.get(18 + k).copied().unwrap_or(0));
        k += 1;
    }
    con_write(c.h, msg(M_NL));
    true
}

/// ADR-150：`id` —— uid/gid/caps 与凭据槽位。
///
/// 形状：`id: uid=<n> gid=<n> caps=0x<十进制>`。caps 打**十进制**是仓库纪律
/// （shell 只有十进制打印），十六进制由前缀 `0x` 标明它是位图。
#[inline(never)]
fn cmd_id(c: &Ctx) -> bool {
    if c.p.err.is_some() || c.p.args.count() != 0 {
        con_write(c.h, msg(M_WHOAMI_USAGE));
        c.st.set_status(1);
        return true;
    }
    let rec = match rt::cred_self() {
        Ok(v) => v,
        Err(_) => {
            con_write(c.h, msg(M_CRED_NONE));
            con_write(c.h, msg(M_NL));
            return true;
        }
    };
    let u32at = |off: usize| -> u32 {
        u32::from_le_bytes([
            rec.get(off).copied().unwrap_or(0),
            rec.get(off + 1).copied().unwrap_or(0),
            rec.get(off + 2).copied().unwrap_or(0),
            rec.get(off + 3).copied().unwrap_or(0),
        ])
    };
    let write_name = |h: ConsoleHandle| {
        let n = rec.get(17).copied().unwrap_or(0) as usize;
        let mut k = 0usize;
        while k < n && k < rt::CRED_NAME_MAX {
            put_byte(h, rec.get(18 + k).copied().unwrap_or(0));
            k += 1;
        }
    };
    con_write(c.h, msg2(M2_ID_UID));
    put_u64(c.h, u64::from(u32at(5)));
    put_byte(c.h, b'(');
    write_name(c.h);
    put_byte(c.h, b')');
    con_write(c.h, msg2(M2_ID_GID));
    put_u64(c.h, u64::from(u32at(9)));
    put_byte(c.h, b'(');
    write_name(c.h);
    put_byte(c.h, b')');
    con_write(c.h, msg2(M2_ID_CAPS));
    put_u64(c.h, u64::from(u32at(13)));
    con_write(c.h, msg(M_NL));
    true
}

/// ADR-151：命令入口的授权闸门。
///
/// 返回 `true` = **放行**；`false` = 已打 `denied: <cap>` 并应直接 return true。
/// **没有凭据 ⇒ 放行**（内核任务 / 判定路径没有凭据，不能因为"没身份"就
/// 把既有命令全锁死——那是把新机制变成回归）。有凭据才查能力位。
#[inline(never)]
fn allow(c: &Ctx, cap: u32) -> bool {
    match rt::cred_allows(cap) {
        Ok(true) => true,
        Ok(false) => {
            con_write(c.h, msg(M_DENIED));
            c.st.set_status(1);
            put_u64(c.h, u64::from(cap));
            con_write(c.h, msg(M_NL));
            // 授权拒绝 = 命令失败。放在闸门里统一写，20 多条命令不必各抄一遍。
            c.st.set_status(1);
            false
        }
        // 没有凭据（E_BAD_HANDLE）⇒ 不拦；其它错误也放行，闸门不替内核判故障
        Err(_) => true,
    }
}

/// ADR-152：`part` —— 分区表只读查询（C3）。
///
/// 打一行表头 `part: entries=<n> used=<n> usable=<a>-<b>`，再每条分区一行
/// ` lba=<first>-<last> type=0x<前两字节十进制>`。
///
/// **不做任何写操作**（使用者裁决 ③A）：创建/删除分区需要备份与保护机制先落地。
#[inline(never)]
fn cmd_part(c: &Ctx) -> bool {
    if c.p.err.is_some() || c.p.args.count() > 1 {
        con_write(c.h, msg(M_PART_NODISK));
        c.st.set_status(1);
        return true;
    }
    // `part <port>`：**端口必给**。不给就用根卷那块盘（0xFF），而根卷所在口
    // 在某些档里是坏盘——那会让命令卡在重试里。显式给端口是本片的形状。
    let mut port = 0xFFu8;
    if let Some(a) = c.p.args.get(0) {
        let mut v = 0u32;
        let mut k = 0usize;
        while k < a.len() {
            let ch = a.get(k).copied().unwrap_or(b'x');
            if ch < b'0' || ch > b'9' {
                con_write(c.h, msg(M_PART_NODISK));
                c.st.set_status(1);
                return true;
            }
            v = v * 10 + u32::from(ch - b'0');
            if v > 31 {
                con_write(c.h, msg(M_PART_NODISK));
                c.st.set_status(1);
                return true;
            }
            k += 1;
        }
        port = v as u8;
    }
    let info = match rt::part_info(port) {
        Ok(v) => v,
        Err(_) => {
            con_write(c.h, msg(M_PART_NODISK));
            c.st.set_status(1);
            return true;
        }
    };
    let u32at = |off: usize| -> u32 {
        u32::from_le_bytes([
            info.get(off).copied().unwrap_or(0),
            info.get(off + 1).copied().unwrap_or(0),
            info.get(off + 2).copied().unwrap_or(0),
            info.get(off + 3).copied().unwrap_or(0),
        ])
    };
    let u64at = |off: usize| -> u64 {
        u64::from_le_bytes([
            info.get(off).copied().unwrap_or(0),
            info.get(off + 1).copied().unwrap_or(0),
            info.get(off + 2).copied().unwrap_or(0),
            info.get(off + 3).copied().unwrap_or(0),
            info.get(off + 4).copied().unwrap_or(0),
            info.get(off + 5).copied().unwrap_or(0),
            info.get(off + 6).copied().unwrap_or(0),
            info.get(off + 7).copied().unwrap_or(0),
        ])
    };
    con_write(c.h, msg2(M2_PART_HEAD));
    put_u64(c.h, u64::from(u32at(0)));
    con_write(c.h, msg2(M2_PART_USED));
    put_u64(c.h, u64::from(u32at(4)));
    con_write(c.h, msg2(M2_PART_USABLE));
    put_u64(c.h, u64at(8));
    put_byte(c.h, b'-');
    put_u64(c.h, u64at(16));
    con_write(c.h, msg(M_NL));
    con_write(c.h, msg2(M2_PART_COLS));
    // 逐条分区
    let mut buf = [0u8; rt::PART_RECORD_LEN * 4];
    let mut cursor = 0u32;
    loop {
        match rt::part_enum(port, cursor, &mut buf) {
            Ok((next, n)) => {
                if n == 0 { break; }
                let mut k = 0usize;
                while k < n as usize {
                    let at = k * rt::PART_RECORD_LEN;
                    let first = u64::from_le_bytes([
                        buf.get(at + 4).copied().unwrap_or(0),
                        buf.get(at + 5).copied().unwrap_or(0),
                        buf.get(at + 6).copied().unwrap_or(0),
                        buf.get(at + 7).copied().unwrap_or(0),
                        buf.get(at + 8).copied().unwrap_or(0),
                        buf.get(at + 9).copied().unwrap_or(0),
                        buf.get(at + 10).copied().unwrap_or(0),
                        buf.get(at + 11).copied().unwrap_or(0),
                    ]);
                    let last = u64::from_le_bytes([
                        buf.get(at + 12).copied().unwrap_or(0),
                        buf.get(at + 13).copied().unwrap_or(0),
                        buf.get(at + 14).copied().unwrap_or(0),
                        buf.get(at + 15).copied().unwrap_or(0),
                        buf.get(at + 16).copied().unwrap_or(0),
                        buf.get(at + 17).copied().unwrap_or(0),
                        buf.get(at + 18).copied().unwrap_or(0),
                        buf.get(at + 19).copied().unwrap_or(0),
                    ]);
                    con_write(c.h, msg2(M2_SP2));
                    put_u64_width(c.h, first, 8);
                    put_u64_width(c.h, last, 11);
                    con_write(c.h, msg2(M2_SP2));
                    put_byte(c.h, b'0');
                    put_byte(c.h, b'x');
                    put_hex8(c.h, buf.get(at + 28).copied().unwrap_or(0));
                    con_write(c.h, msg(M_NL));
                    k += 1;
                }
                cursor = next;
            }
            Err(_) => break,
        }
    }
    true
}

/// ADR-153（D3）：`clear` —— 清屏。
///
/// 走 45 号 `SYS_FB_CLEAR`；没有帧缓冲（无 `framebuffer` 特性的档）就明确说
/// `clear: no fb`，**不假装清过了**（总设计 §12.2「不允许把未支持操作伪装成成功」）。
#[inline(never)]
fn cmd_clear(c: &Ctx) -> bool {
    if c.p.err.is_some() || c.p.args.count() != 0 {
        con_write(c.h, msg(M_CLEAR_NOFB));
        c.st.set_status(1);
        return true;
    }
    if rt::fb_clear() {
        con_write(c.h, msg(M_CLEAR_DONE));
    } else {
        con_write(c.h, msg(M_CLEAR_NOFB));
        c.st.set_status(1);
    }
    true
}

/// ADR-155：`grep <pattern>` —— 从**管道输入**里筛出含该子串的行。
///
/// **只做子串匹配，不做正则**：正则引擎是独立的一刀（词法、回溯、
/// 复杂度上界），塞进管道这一片会让两件事都做不干净。
///
/// 输入来源：`read_stdin()`（管道上一段的输出）。没有输入就明确说
/// `grep: no input`——**不假装成功**（那是把"没接管道"伪装成"没匹配"）。
#[inline(never)]
fn cmd_grep(c: &Ctx) -> bool {
    if !allow(c, rt::CAP_READ) { return true; }
    let pat = match (c.p.err.is_none(), c.p.args.get(0)) {
        (true, Some(a)) if !a.is_empty() => a,
        _ => {
            con_write(c.h, msg(M_GREP_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    let input = read_stdin();
    if input.is_empty() {
        con_write(c.h, msg(M_GREP_NOIN));
        c.st.set_status(1);
        return true;
    }
    // 逐行扫：找到行边界就判一次"这一行含不含 pattern"。
    let mut start = 0usize;
    let mut i = 0usize;
    while i <= input.len() {
        let at_end = i == input.len();
        let is_nl = input.get(i).copied() == Some(b'\n');
        if at_end || is_nl {
            if let Some(line) = input.get(start..i) {
                if contains(line, pat) {
                    con_write(c.h, line);
                    con_write(c.h, msg(M_NL));
                }
            }
            start = i + 1;
        }
        i += 1;
    }
    true
}

/// 子串判定（**不用 `str::contains`**：输入是 `&[u8]`，可能是非 UTF-8；
/// 转 str 会在非法字节上失败，而"含不含这串字节"对任意字节都有定义）。
fn contains(hay: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > hay.len() {
        return false;
    }
    let last = hay.len() - needle.len();
    let mut i = 0usize;
    while i <= last {
        let mut k = 0usize;
        let mut hit = true;
        while k < needle.len() {
            if hay.get(i + k).copied() != needle.get(k).copied() {
                hit = false;
                break;
            }
            k += 1;
        }
        if hit {
            return true;
        }
        i += 1;
    }
    false
}

/// ADR-156：`stat <path>` —— 文件元数据（22 号 open + 25 号 stat）。
#[inline(never)]
fn cmd_stat(c: &Ctx) -> bool {
    if !allow(c, rt::CAP_READ) { return true; }
    let path = match (c.p.err.is_none(), c.p.args.get(0)) {
        (true, Some(a)) if !a.is_empty() => a,
        _ => { con_write(c.h, msg(M_STAT_USAGE)); c.st.set_status(1); return true; }
    };
    let mut abuf = [0u8; 160];
    let Some(al) = resolve_path(c.st, Some(path), &mut abuf) else {
        con_write(c.h, msg(M_STAT_USAGE));
        c.st.set_status(1);
        return true;
    };
    let Some(ap) = abuf.get(..al) else {
        con_write(c.h, msg(M_STAT_USAGE));
        c.st.set_status(1);
        return true;
    };
    let h = match rt::file_open(ap, 0) {
        Ok(v) => v,
        Err(e) => { write_err2(c, msg(M_STAT_USAGE).get(..6).unwrap_or(&[]), ap, e); return true; }
    };
    let st = rt::file_stat(h);
    let _ = rt::handle_close(h);
    let rec = match st {
        Ok(v) => v,
        Err(e) => { write_err2(c, msg(M_STAT_USAGE).get(..6).unwrap_or(&[]), ap, e); return true; }
    };
    let kind = rec.kind();
    con_write(c.h, msg2(M2_STAT_FILE));
    con_write(c.h, ap);
    con_write(c.h, msg(M_NL));
    con_write(c.h, msg2(M2_STAT_SIZE));
    put_u64(c.h, u64::from(rec.size()));
    con_write(c.h, msg(M_NL));
    con_write(c.h, msg2(M2_STAT_TYPE));
    if kind == rt::STAT_KIND_FILE {
        con_write(c.h, msg2(M2_T_REG));
    } else if kind == rt::STAT_KIND_DIR {
        con_write(c.h, msg2(M2_T_DIR));
    } else if kind == rt::STAT_KIND_ROOT {
        con_write(c.h, msg2(M2_T_ROOT));
    } else {
        con_write(c.h, msg2(M2_T_UNKNOWN));
    }
    con_write(c.h, msg(M_NL));
    if kind == rt::STAT_KIND_FILE {
        let mut hsh = 0xcbf2_9ce4_8422_2325u64;
        let ok = rt::cat_each(ap, |b| {
            let mut i = 0usize;
            while i < b.len() {
                hsh ^= u64::from(b[i]);
                hsh = hsh.wrapping_mul(0x100_0000_01b3);
                i += 1;
            }
        }).is_ok();
        con_write(c.h, msg2(M2_STAT_FNV));
        if ok {
            put_u64(c.h, hsh);
        } else {
            con_write(c.h, msg2(M2_DASH));
        }
        con_write(c.h, msg(M_NL));
    }
    c.st.set_status(0);
    true
}

/// ADR-156：`head [-n N] <path>` —— 前 N 行（默认 10）。
/// 边读边打，数到第 N 个换行就停：不把大文件整个搬进栈。
#[inline(never)]
fn cmd_head(c: &Ctx) -> bool {
    head_tail_impl(c, true)
}

/// ADR-156：`tail [-n N] <path>` —— 后 N 行（默认 10）。
/// 走两遍：第一遍数总行数，第二遍从 total-want+1 行开始打。栈占用恒定。
#[inline(never)]
fn cmd_tail(c: &Ctx) -> bool {
    head_tail_impl(c, false)
}

/// `head`/`tail` 的共同实现。`first=true` 取前 N 行。
/// 参数：`-n N <path>` 或 `<path>`（默认 10）。只认 `-n`。
#[inline(never)]
fn head_tail_impl(c: &Ctx, first: bool) -> bool {
    if !allow(c, rt::CAP_READ) { return true; }
    let usage = if first { M_HEAD_USAGE } else { M_TAIL_USAGE };
    let mut want: u64 = 10;
    let mut pathi: usize = 0;
    if let Some(a0) = c.p.args.get(0) {
        if a0.len() == 2 && a0.first().copied() == Some(b'-') {
            if a0.get(1).copied() == Some(b'n') {
                let Some(nv) = c.p.args.get(1) else {
                    con_write(c.h, msg(usage));
                    return true;
                };
                let mut v = 0u64;
                let mut k = 0usize;
                while k < nv.len() {
                    let ch = nv.get(k).copied().unwrap_or(b'x');
                    if ch < b'0' || ch > b'9' {
                        con_write(c.h, msg(usage));
                        return true;
                    }
                    v = v * 10 + u64::from(ch - b'0');
                    if v > 10000 { v = 10000; }
                    k += 1;
                }
                want = v;
                pathi = 2;
            }
        }
    }
    let Some(path) = c.p.args.get(pathi) else {
        con_write(c.h, msg(usage));
        return true;
    };
    if path.is_empty() {
        con_write(c.h, msg(usage));
        return true;
    }
    let mut abuf = [0u8; 160];
    let Some(al) = resolve_path(c.st, Some(path), &mut abuf) else {
        con_write(c.h, msg(usage));
        return true;
    };
    let Some(ap) = abuf.get(..al) else {
        con_write(c.h, msg(usage));
        return true;
    };
    if first {
        head_first(c, ap, want);
    } else {
        tail_last(c, ap, want);
    }
    true
}

/// `head`：边读边打，数到第 `want` 个换行就停。
#[inline(never)]
fn head_first(c: &Ctx, path: &[u8], want: u64) {
    let mut nl = 0u64;
    let mut stop = false;
    let _ = rt::cat_each(path, |b| {
        if stop { return; }
        let mut i = 0usize;
        while i < b.len() {
            let ch = b.get(i).copied().unwrap_or(0);
            let one = [ch];
            con_write(c.h, &one);
            if ch == b'\n' {
                nl += 1;
                if nl >= want { stop = true; return; }
            }
            i += 1;
        }
    });
}

/// `tail`：两遍。第一遍数总行数，第二遍从 `total-want` 行开始打。
#[inline(never)]
fn tail_last(c: &Ctx, path: &[u8], want: u64) {
    let mut total = 0u64;
    let _ = rt::cat_each(path, |b| {
        let mut i = 0usize;
        while i < b.len() {
            if b.get(i).copied() == Some(b'\n') { total += 1; }
            i += 1;
        }
    });
    if total == 0 { return; }
    let skip = total.saturating_sub(want);
    let mut seen = 0u64;
    let _ = rt::cat_each(path, |b| {
        let mut i = 0usize;
        while i < b.len() {
            let ch = b.get(i).copied().unwrap_or(0);
            if seen >= skip {
                let one = [ch];
                con_write(c.h, &one);
            }
            if ch == b'\n' { seen += 1; }
            i += 1;
        }
    });
}

/// ADR-156：`file <path>` —— 按魔数判类型（ELF/empty/text/binary）。
/// 不猜 MIME：那是另一套表，今天没有。
#[inline(never)]
fn cmd_file(c: &Ctx) -> bool {
    if !allow(c, rt::CAP_READ) { return true; }
    let path = match (c.p.err.is_none(), c.p.args.get(0)) {
        (true, Some(a)) if !a.is_empty() => a,
        _ => { con_write(c.h, msg(M_FILE_USAGE)); c.st.set_status(1); return true; }
    };
    let mut abuf = [0u8; 160];
    let Some(al) = resolve_path(c.st, Some(path), &mut abuf) else {
        con_write(c.h, msg(M_FILE_USAGE));
        c.st.set_status(1);
        return true;
    };
    let Some(ap) = abuf.get(..al) else {
        con_write(c.h, msg(M_FILE_USAGE));
        c.st.set_status(1);
        return true;
    };
    file_classify(c, ap);
    true
}

/// `file` 的分类本体。**与 `cmd_file` 分开**：常量与闭包挤在一个函数里会
/// 生成函数专属 `.rodata` 常量池并取址 ⇒ `R_X86_64_32S`（本仓多次实测）。
#[inline(never)]
fn file_classify(c: &Ctx, path: &[u8]) {
    let mut first = [0u8; 4];
    let mut fn_ = 0usize;
    let mut total = 0u64;
    let mut printable = true;
    let r = rt::cat_each(path, |b| {
        let mut i = 0usize;
        while i < b.len() {
            let ch = b.get(i).copied().unwrap_or(0);
            if fn_ < 4 {
                if let Some(s) = first.get_mut(fn_) { *s = ch; }
                fn_ += 1;
            }
            let ws = ch == b'\t' || ch == b'\n' || ch == b'\r';
            if !ws && (ch < 0x20 || ch > 0x7e) { printable = false; }
            total += 1;
            i += 1;
        }
    });
    if let Err(e) = r {
        write_err2(c, msg(M_FILE_USAGE).get(..6).unwrap_or(&[]), path, e);
        return;
    }
    con_write(c.h, path);
    if total == 0 {
        con_write(c.h, msg2(M2_FILE_EMPTY));
    } else if fn_ >= 4
        && first.first().copied() == Some(0x7f)
        && first.get(1).copied() == Some(b'E')
        && first.get(2).copied() == Some(b'L')
        && first.get(3).copied() == Some(b'F')
    {
        con_write(c.h, msg2(M2_FILE_ELF));
    } else if printable {
        con_write(c.h, msg2(M2_FILE_TEXT));
    } else {
        con_write(c.h, msg2(M2_FILE_BINARY));
    }
}

/// ADR-157：`uname` —— 内核身份（46 号 `SYS_SYSINFO`）。
///
/// **版本串从内核读，不在用户态硬编码**：46 号记录第 48..64 字节是
/// 内核自己写的版本串。这条命令的存在意义就是"用户态不编造内核身份"。
#[inline(never)]
fn cmd_uname(c: &Ctx) -> bool {
    if c.p.err.is_some() || c.p.args.count() != 0 {
        con_write(c.h, msg(M_UNAME_USAGE));
        c.st.set_status(1);
        return true;
    }
    let rec = match rt::sysinfo() {
        Ok(v) => v,
        Err(_) => { con_write(c.h, msg(M_UNAME_USAGE)); c.st.set_status(1); return true; }
    };
    // 魔数校验：不是 sysinfo 记录就不打印（不猜）
    let magic = u32::from(rec.get(0).copied().unwrap_or(0))
        | (u32::from(rec.get(1).copied().unwrap_or(0)) << 8)
        | (u32::from(rec.get(2).copied().unwrap_or(0)) << 16)
        | (u32::from(rec.get(3).copied().unwrap_or(0)) << 24);
    if magic != rt::SYSINFO_MAGIC {
        con_write(c.h, msg(M_UNAME_USAGE));
        c.st.set_status(1);
        return true;
    }
    con_write(c.h, msg2(M2_UNAME_PFX));
    // 版本串：第 48..64 字节，0 结尾
    let mut k = 0usize;
    while k < 16 {
        let ch = rec.get(48 + k).copied().unwrap_or(0);
        if ch == 0 { break; }
        let one = [ch];
        con_write(c.h, &one);
        k += 1;
    }
    con_write(c.h, msg(M_NL));
    true
}

/// ADR-157：`arch` —— 架构名（46 号记录第 8..12 字节的架构号）。
///
/// 架构号是**数字**（1 = x86-64），名字由用户态映射：数字不让内核占 `.rodata`。
#[inline(never)]
fn cmd_arch(c: &Ctx) -> bool {
    if c.p.err.is_some() || c.p.args.count() != 0 {
        con_write(c.h, msg(M_ARCH_USAGE));
        c.st.set_status(1);
        return true;
    }
    let rec = match rt::sysinfo() {
        Ok(v) => v,
        Err(_) => { con_write(c.h, msg(M_ARCH_USAGE)); c.st.set_status(1); return true; }
    };
    let a = u32::from(rec.get(8).copied().unwrap_or(0))
        | (u32::from(rec.get(9).copied().unwrap_or(0)) << 8)
        | (u32::from(rec.get(10).copied().unwrap_or(0)) << 16)
        | (u32::from(rec.get(11).copied().unwrap_or(0)) << 24);
    if a == rt::ARCH_X86_64 {
        con_write(c.h, msg(M_ARCH_OUT));
        con_write(c.h, msg(M_NL));
    } else {
        // 认不出的架构号：打数字，不猜名字
        put_u64(c.h, u64::from(a));
        con_write(c.h, msg(M_NL));
    }
    true
}

/// ADR-157：`meminfo` —— 物理页统计（46 号记录第 16..48 字节）。
///
/// 四个数：total / free / used / page。**`used` 是内核算的**（总-空闲），
/// 不让用户态自己减——减法做在两边就有两个答案。
#[inline(never)]
fn cmd_meminfo(c: &Ctx) -> bool {
    if c.p.err.is_some() || c.p.args.count() != 0 {
        con_write(c.h, msg(M_MEM_USAGE));
        c.st.set_status(1);
        return true;
    }
    let rec = match rt::sysinfo() {
        Ok(v) => v,
        Err(_) => { con_write(c.h, msg(M_MEM_USAGE)); c.st.set_status(1); return true; }
    };
    mem_print(c, &rec);
    true
}

/// `meminfo` 的输出。**单独成函数**（函数专属 `.rodata` 常量池的纪律）。
#[inline(never)]
fn mem_print(c: &Ctx, rec: &[u8; rt::SYSINFO_LEN]) {
    let total_pages = sys_rd(rec, 16);
    let free_pages = sys_rd(rec, 24);
    let page = sys_rd(rec, 32);
    let used_pages = sys_rd(rec, 40);
    let to_kb = |pages: u64| -> u64 {
        if page == 0 { 0 } else { pages.saturating_mul(page) / 1024 }
    };
    con_write(c.h, msg2(M2_MEM_TOTAL));
    put_u64_width(c.h, to_kb(total_pages), 12);
    con_write(c.h, msg2(M2_KB));
    con_write(c.h, msg2(M2_MEM_FREE));
    put_u64_width(c.h, to_kb(free_pages), 12);
    con_write(c.h, msg2(M2_KB));
    con_write(c.h, msg2(M2_MEM_USED));
    put_u64_width(c.h, to_kb(used_pages), 12);
    con_write(c.h, msg2(M2_KB));
    con_write(c.h, msg2(M2_MEM_PAGE));
    put_u64_width(c.h, page, 12);
    con_write(c.h, msg2(M2_BYTES));
}

/// ADR-158：`nslookup <name>` —— DNS 解析（47 号）。
///
/// 全链在核内（构造→发送→等应答→取 A 记录）。用户态只给名字、收 4 字节地址。
/// 输出四个读数：`name=` / `ip=` / `ancount=` / `rcode=`——
/// **`rcode != 0` 是服务器拒绝，`ancount == 0` 是没有这条记录**，两者分开报。
#[inline(never)]
fn cmd_nslookup(c: &Ctx) -> bool {
    // ADR-791：域名直接借用整行剩余（与 echo 同口径），不吃 `parser::ARG_LEN=32`
    // 的单参数上限——DNS 合法名可到 128 字节。仍有界：单参数、无空白、≤128。
    let mut name = trim_ascii(c.p.rest);
    if name.len() >= 2 && name.first() == Some(&b'"') && name.last() == Some(&b'"') {
        name = name.get(1..name.len() - 1).unwrap_or(&[]);
    }
    if name.is_empty() || name.len() > 128 || name.contains(&b' ') || name.contains(&b'\t') {
        con_write(c.h, msg(M_NS_USAGE));
        c.st.set_status(1);
        return true;
    }
    ns_run(c, name);
    true
}

/// `nslookup` 的本体。**与 `cmd_nslookup` 分开**（函数专属 `.rodata` 常量池的纪律）。
#[inline(never)]
fn ns_run(c: &Ctx, name: &[u8]) {
    match rt::dns_resolve(name, 800) {
        Ok((rcode, ancount, ip)) => {
            if let Ok(info) = rt::net_info() {
                let dns = info.get(14..18).unwrap_or(&[]);
                let mut nz = false;
                let mut k = 0usize;
                while k < dns.len() {
                    if dns.get(k).copied().unwrap_or(0) != 0 { nz = true; }
                    k += 1;
                }
                if nz {
                    con_write(c.h, msg2(M2_NS_SERVER));
                    put_dotted(c.h, Some(dns));
                    con_write(c.h, msg(M_NL));
                    con_write(c.h, msg2(M2_NS_ADDR));
                    put_dotted(c.h, Some(dns));
                    con_write(c.h, msg2(M2_NS_PORT));
                }
            }
            if ancount > 0 {
                con_write(c.h, msg2(M2_NS_ANSWER));
            }
            con_write(c.h, msg2(M2_NS_NAME));
            con_write(c.h, name);
            con_write(c.h, msg(M_NL));
            con_write(c.h, msg2(M2_NS_ADDR2));
            put_dotted(c.h, Some(&ip));
            con_write(c.h, msg(M_NL));
            con_write(c.h, msg2(M2_NS_ANS));
            put_u64(c.h, u64::from(ancount));
            con_write(c.h, msg(M_NL));
            con_write(c.h, msg2(M2_NS_RC));
            put_u64(c.h, u64::from(rcode));
            con_write(c.h, msg(M_NL));
            c.st.set_status(0);
        }
        Err(e) if e.0 == rt::RTError::INVALID.0 => {
            con_write(c.h, msg(M_NS_BADNAME));
            c.st.set_status(1);
        }
        Err(e) if e.0 == rt::RTError::IO.0 => {
            con_write(c.h, msg(M_NS_NOROUTE));
            c.st.set_status(1);
        }
        Err(_) => {
            con_write(c.h, msg(M_NS_NOANS));
            c.st.set_status(1);
        }
    }
}

/// 打一个点（IPv4 地址的分隔符）。
#[inline(never)]
fn dot(c: &Ctx) {
    let one = [b'.'];
    con_write(c.h, &one);
}

/// ADR-160：`write <path> <text>` —— 覆盖写已有文件的**前 N 字节**（23 号）。
///
/// **只覆盖已有区间**：23 号的 `write_at` 越 EOF 时整次拒绝（ADR-111 决策 1）。
/// 所以这条命令**不能创建文件、不能扩展**——那要簇分配与目录项写入，是另一刀。
/// 这正是本片要如实标出的边界：**写能力通了，创建能力还没通**。
///
/// 读权限闸：`CAP_WRITE`（不是 `CAP_READ`——写比读更高）。
#[inline(never)]
fn cmd_write(c: &Ctx) -> bool {
    if !allow(c, rt::CAP_WRITE) { return true; }
    let path = match (c.p.err.is_none(), c.p.args.get(0)) {
        (true, Some(a)) if !a.is_empty() => a,
        _ => { con_write(c.h, msg(M_WR_USAGE)); c.st.set_status(1); return true; }
    };
    let text = match c.p.args.get(1) {
        Some(t) if !t.is_empty() => t,
        _ => { con_write(c.h, msg(M_WR_USAGE)); c.st.set_status(1); return true; }
    };
    let mut abuf = [0u8; 160];
    let Some(al) = resolve_path(c.st, Some(path), &mut abuf) else {
        con_write(c.h, msg(M_WR_USAGE));
        c.st.set_status(1);
        return true;
    };
    let Some(ap) = abuf.get(..al) else {
        con_write(c.h, msg(M_WR_USAGE));
        c.st.set_status(1);
        return true;
    };
    write_run(c, ap, text);
    true
}

/// S-B：export NAME=VALUE —— 写一条环境变量。
///
/// ## 语法（本片只有这一种，多一种都要有判据）
///
/// * export NAME=VALUE —— 定义/覆盖。
/// * export NAME= —— **空值**：允许，语义是"已定义但为空"。展开出来是空串，
///   与未定义**看起来一样**，但它在表里**占一个槽**、unset NAME 能删掉它。
///   本片把这条写进判据：export E=; unset E 必须**成功**（而 unset NOPE 失败）。
/// * export / export NAME / export A=B C=D —— 一律 M_EXPORT_USAGE 失败。
///   **不做 bash 那种"无参列全部"**：列全部需要 env 命令与一套输出格式，
///   那是另一片；今天没有它就没有它，不假装有。
///
/// ## 为什么自己切 '=' 而不用 parser::args 的词边界
///
/// args 已经在词法层去过引号、并按空格切好，但 NAME=VALUE 里的 '=' 是
/// **词内字节**，parser 不认识它（它只认空格与双引号）。所以这里拿 args.get(0)
/// 的原词，自己按**第一个** '=' 切成两半：A=B=C ⇒ 名字 A、值 B=C
/// （与 bash 一致，'=' 不是特殊字符，只是赋值那一个位置的分隔）。
///
/// 容量与失败原因全部来自 `env::set`（`EnvError` 四个变体各一条输出）——
/// 本函数**不自己判长度**，否则"谁负责判超限"就有两份实现。
/// `#[inline(never)]` 不是性能考虑：本函数若被内联进 `dispatch`，它的局部缓冲会算进
/// dispatch 的帧——而 `dispatch` 已经在 shell 唯一那页用户栈的最深处
/// （实测 `dispatch(2200) → cmd_part(424) → put_u64(40)`，总 4000/4080）。
/// 加两个命令分支就已经让余量从 80 B 掉到 32 B（本片实测），再内联就是打穿。
#[inline(never)]
fn cmd_export(c: &Ctx) -> bool {
    // 词法超限（参数太多/太长/引号没闭合）先拒：此时 args 只含出错前的完整词。
    if c.p.err.is_some() || c.p.args.count() != 1 {
        con_write(c.h, msg(M_EXPORT_USAGE));
        c.st.set_status(1);
        return true;
    }
    let word = match c.p.args.get(0) {
        Some(w) if !w.is_empty() => w,
        _ => {
            con_write(c.h, msg(M_EXPORT_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    let eq = match word.iter().position(|&b| b == b'=') {
        Some(i) => i,
        None => {
            // 没有 '='：export NAME（把已有变量导出）本片不支持，如实报 usage。
            con_write(c.h, msg(M_EXPORT_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    let name = match word.get(..eq) {
        Some(n) => n,
        None => {
            con_write(c.h, msg(M_EXPORT_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    let value = word.get(eq + 1..).unwrap_or(&[]);
    // **为什么这里用 if 链而不是 match 五个变体**：五臂 match 会被 LLVM 降成
    // 跳转表，表落 .rodata 后被 32 位绝对取址引用 ⇒ 链接期 `R_X86_64_32S out of range`
    // （本轮实测：`cmd_export` 第一版就是五臂 match，报 `references section
    // '.rodata.…cmd_export'`）。这与 dispatch 的"不写 match lookup()"是同一条纪律。
    let err = match env::set(name, value) {
        Ok(()) => None,
        Err(e) => Some(e),
    };
    if err.is_none() {
        // 成功**无输出**（Unix 惯例，与 sleep/cd 同口径）：判据按 $? 与
        // 随后的 echo $NAME 对账，不按这一行有没有字。
        c.st.set_status(0);
        return true;
    }
    c.st.set_status(1);
    if err == Some(env::EnvError::BadName) {
        con_write(c.h, msg(M_EXPORT_BADNAME));
    } else if err == Some(env::EnvError::NameTooLong) {
        con_write(c.h, msg(M_EXPORT_NAME_LONG));
    } else if err == Some(env::EnvError::ValueTooLong) {
        con_write(c.h, msg(M_EXPORT_VAL_LONG));
    } else {
        con_write(c.h, msg(M_EXPORT_FULL));
    }
    true
}

/// S-B：unset NAME —— 删一条环境变量。删不掉（本来就没有）⇒ 失败，不假装成功。
///
/// **为什么"没这条变量"要算失败**：它是唯一能把"空值已定义"与"未定义"区分开的
/// 可观察行为（见 env.rs 的槽位语义）。若这里静默成功，export E= 与 unset E
/// 就都"成功"且都没输出，判据再也分不出表里到底有没有 E。
/// `#[inline(never)]` 的理由同 `cmd_export`（别把帧算进 dispatch）。
#[inline(never)]
fn cmd_unset(c: &Ctx) -> bool {
    if c.p.err.is_some() || c.p.args.count() != 1 {
        con_write(c.h, msg(M_UNSET_USAGE));
        c.st.set_status(1);
        return true;
    }
    let name = match c.p.args.get(0) {
        Some(n) if !n.is_empty() => n,
        _ => {
            con_write(c.h, msg(M_UNSET_USAGE));
            c.st.set_status(1);
            return true;
        }
    };
    if env::unset(name) {
        c.st.set_status(0);
    } else {
        con_write(c.h, msg(M_UNSET_USAGE));
        c.st.set_status(1);
    }
    true
}

/// 环境变量两条命令的分派口。**只由 `dispatch` 在名字已经命中后调用**（见那里的预分流）。
///
/// **为什么是一个助手而不是 dispatch 里两个 `if`**：见 dispatch 里的调用点注释——
/// 直接在 dispatch 展开会把它的栈帧撑大，而 dispatch 已在 4080 B 用户栈的最深处。
///
/// **为什么用 `cmd_is` 而不是 `streq`**：export 是 6 字节、unset 是 5 字节，
/// 都在"`streq` 会被 LLVM 折成 `memcmp` + 对 `.rodata` 的 32 位绝对取址"的那一侧
/// （见 `cmd_is` 的注释：那是 ADR-137 实测的 32S 事故的修法）。
#[inline(never)]
fn env_cmd(h: ConsoleHandle, si_va: u64, p: &Parsed, st: &mut ShellState) -> bool {
    let c = Ctx { h, si_va, p, st };
    if cmd_is(p.cmd, &CMD_EXPORT) {
        return cmd_export(&c);
    }
    cmd_unset(&c)
}

/// `write` 的本体。**与 `cmd_write` 分开**（函数专属 `.rodata` 常量池的纪律）。
#[inline(never)]
fn write_run(c: &Ctx, path: &[u8], text: &[u8]) {
    let h = match rt::file_open(path, rt::OPEN_WRITE) {
        Ok(v) => v,
        Err(_) => {
            con_write(c.h, msg2(M2_WRITE_ERR_PFX));
            con_write(c.h, path);
            con_write(c.h, msg2(M2_WRITE_RO));
            c.st.set_status(1);
            return;
        }
    };
    let r = rt::file_write(h, text);
    let _ = rt::handle_close(h);
    match r {
        Ok(n) => {
            con_write(c.h, msg2(M2_WRITE_OK_PFX));
            put_u64(c.h, n);
            con_write(c.h, msg2(M2_WRITE_OK_MID));
            con_write(c.h, path);
            con_write(c.h, msg(M_NL));
            c.st.set_status(0);
        }
        Err(e) => {
            con_write(c.h, msg2(M2_WRITE_ERR_PFX));
            con_write(c.h, path);
            con_write(c.h, msg2(M2_WRITE_ERR_MID));
            put_i64(c.h, e.0);
            con_write(c.h, msg(M_NL));
            c.st.set_status(1);
        }
    }
}

/// ADR-790：`mounts` —— 控制台存储挂载概览。
///
/// 只读根 `/` 由 fs-open 提供；`/w` 是否存在看 ABI 特性位，是否真的有数据盘
/// 则用只读打开探测（编译期声明与运行期可用必须分开报）。不新建 syscall。
#[inline(never)]
fn cmd_mounts(c: &Ctx) -> bool {
    if c.p.err.is_some() || c.p.args.count() != 0 {
        con_write(c.h, msg(M_MOUNTS_USAGE));
        c.st.set_status(1);
        return true;
    }
    let word = rt::abi_info();
    if !aurora_shell_core::abi_has_fs_root(word) {
        con_write(c.h, msg(M_MOUNTS_NONE));
        c.st.set_status(0);
        return true;
    }
    con_write(c.h, msg2(M2_MOUNT_ROOT));
    if aurora_shell_core::abi_has_fs_write_root(word) {
        let ready = match rt::file_open(b"/w", 0) {
            Ok(h) => {
                let _ = rt::handle_close(h);
                true
            }
            Err(_) => false,
        };
        if ready {
            con_write(c.h, msg2(M2_MOUNT_W));
        } else {
            con_write(c.h, msg2(M2_MOUNT_W_ERR));
            c.st.set_status(1);
        }
    }
    true
}

/// 分派一条已解析的命令。返回 false = 退出 shell。
///
/// 每个分支都是"名字 immediate 比较 → 直接调用处理器"，不写 `match lookup()`：
/// 多分支枚举 match 有被 LLVM 降成跳转表的前科（`ctrl_c` 注释记过）。
///
/// **加命令的配方**：一个 const 名字数组 + 一个处理器 + 链上加一节；
/// 带参命令在处理器里先查 `p.err` 再用 `p.args`。
pub fn dispatch(h: ConsoleHandle, si_va: u64, p: &Parsed, st: &mut ShellState) -> bool {
    let mut c = Ctx { h, si_va, p, st };
    // 入口：把上一条的状态挪进 prev_status（$? 读它），再把本条清 0。
    // **必须挪而不是直接清**：`echo $?` 自己也要走 dispatch，直接清就等于
    // 把上一条的退出码擦掉再读它——实测 `cat /NOPE; echo s2=$?` 打出 s2=0 就是这个原因。
    c.st.begin_command();
    if p.cmd.is_empty() {
        // 空行：旧实现静默回到提示符，不产出任何输出。
        return true;
    }
    if matches!(p.cmd.first(), Some(b'/')) {
        return cmd_external(&c);
    }
    if streq(p.cmd, &CMD_HELP) {
        return cmd_help(&c);
    }
    if streq(p.cmd, &CMD_ECHO) {
        return cmd_echo(&c);
    }
    if streq(p.cmd, &CMD_PING) {
        return cmd_ping(&c);
    }
    if streq(p.cmd, &CMD_IP) {
        return cmd_ip(&c);
    }
    if cmd_is(p.cmd, &CMD_IFCONFIG) || cmd_is(p.cmd, &CMD_IPCONFIG) {
        return cmd_ifconfig(&c);
    }
    if cmd_is(p.cmd, &CMD_LSDEV) {
        return cmd_lsdev(&c);
    }
    if cmd_is(p.cmd, &CMD_DEVCTL) {
        return cmd_devctl(&c);
    }
    if cmd_is(p.cmd, &CMD_WHOAMI) {
        return cmd_whoami(&c);
    }
    if streq(p.cmd, &CMD_ID) {
        return cmd_id(&c);
    }
    if streq(p.cmd, &CMD_PART) {
        return cmd_part(&c);
    }
    if cmd_is(p.cmd, &CMD_MOUNTS) {
        return cmd_mounts(&c);
    }
    if cmd_is(p.cmd, &CMD_CLEAR) {
        return cmd_clear(&c);
    }
    if cmd_is(p.cmd, &CMD_GREP) {
        return cmd_grep(&c);
    }
    if streq(p.cmd, &CMD_STAT) {
        return cmd_stat(&c);
    }
    if streq(p.cmd, &CMD_HEAD) {
        return cmd_head(&c);
    }
    if streq(p.cmd, &CMD_TAIL) {
        return cmd_tail(&c);
    }
    if streq(p.cmd, &CMD_FILE) {
        return cmd_file(&c);
    }
    if cmd_is(p.cmd, &CMD_UNAME) {
        return cmd_uname(&c);
    }
    if streq(p.cmd, &CMD_ARCH) {
        return cmd_arch(&c);
    }
    if cmd_is(p.cmd, &CMD_MEMINFO) {
        return cmd_meminfo(&c);
    }
    if cmd_is(p.cmd, &CMD_NSLOOKUP) {
        return cmd_nslookup(&c);
    }
    if cmd_is(p.cmd, &CMD_WRITE) {
        return cmd_write(&c);
    }
    if streq(p.cmd, &CMD_ABI) {
        return cmd_abi(&c);
    }
    if streq(p.cmd, &CMD_EXIT) {
        return cmd_exit(&c);
    }
    if streq(p.cmd, &CMD_RUN) {
        return cmd_run(&c);
    }
    if streq(p.cmd, &CMD_PS) {
        return cmd_ps(&c);
    }
    if streq(p.cmd, &CMD_FREE) {
        return cmd_free(&c);
    }
    if streq(p.cmd, &CMD_TOP) {
        return cmd_top(&c);
    }
    if streq(p.cmd, &CMD_KILL) {
        return cmd_kill(&c);
    }
    if cmd_is(p.cmd, &CMD_DMESG) {
        return cmd_dmesg(&c);
    }
    if cmd_is(p.cmd, &CMD_LSPCI) {
        return cmd_lspci(&c);
    }
    if cmd_is(p.cmd, &CMD_UPTIME) {
        return cmd_uptime(&c);
    }
    if cmd_is(p.cmd, &CMD_SLEEP) {
        return cmd_sleep(&c);
    }
    // S-B 环境变量。**收在一个 #[inline(never)] 的助手后面**，不是为了好看：
    // 直接在 dispatch 里展开这两个分支，实测把 dispatch 的帧从 2200 涨到 2248，
    // 而 dispatch 已经在 shell 唯一那页用户栈的最深处（4000/4080）——余量从 80 B
    // 掉到 32 B。收进助手后 dispatch 只多一次 call，帧不再涨。
    // 先用纯名字比较分流，再进助手：助手回 `Option<bool>` 时 dispatch 要多留一个
    // 判别式槽位（实测帧 +48 B）。这里两个 `cmd_is` 都是 immediate 比较、不产生槽位。
    if cmd_is(p.cmd, &CMD_EXPORT) || cmd_is(p.cmd, &CMD_UNSET) {
        return env_cmd(h, si_va, p, st);
    }
    if streq(p.cmd, &CMD_LL) {
        return cmd_ll(&c);
    }
    if streq(p.cmd, &CMD_LS) {
        return cmd_ls(&c);
    }
    if streq(p.cmd, &CMD_CAT) {
        return cmd_cat(&c);
    }
    if streq(p.cmd, &CMD_CD) {
        return cmd_cd(&mut c);
    }
    if streq(p.cmd, &CMD_PWD) {
        return cmd_pwd(&c);
    }
    // unknown：三段输出与旧实现逐字节一致——词原样回显（借用不拷贝，全长不截断）。
    // 退出码是新增的：**未知命令算失败**（1）。输出字节一个没动，只多写一个状态。
    con_write(c.h, msg(M_UNKNOWN));
    con_write(c.h, c.p.cmd);
    con_write(c.h, msg(M_TRYHELP));
    c.st.set_status(1);
    true
}
