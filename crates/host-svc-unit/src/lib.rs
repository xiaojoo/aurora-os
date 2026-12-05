//! 服务单元文件的解析层：`key=value` 词法、`Unit` 结构与重启退避表（ADR-269 §2.3 / ADR-347）。
//!
//! ## 为什么从 `host-svc` 里拆出来
//!
//! 不是"为了分层好看"。**实测**：把 `needs`/`mem_mib`/`cpu_pct` 三组键加进 `host-svc` 之后，
//! `user/init`（静态链接、`. = 0x100000000` 即 4 GiB 之上）链接期报
//!
//! ~~~text
//! relocation R_X86_64_32S out of range: 4294987952 ... references .rodata._RN...parse_unit
//! ~~~
//!
//! 把 `parse_unit` 的函数体包进 `#[inline(never)] parse_unit_worker` 只是把报错里的函数名换掉，
//! **地址一个字没动**（还是 4294987952）——说明膨胀的是 `parse_unit` 自己那段 `.rodata`，
//! 而不是"某个调用点"。拆成独立 crate 后，这段 `.rodata` 落在**另一个 crate 的代码段**里，
//! 不再被 `init` 那侧的 32 位绝对重定位引用。
//!
//! ## 边界
//! * 只放**无副作用**的解析与取值：不读时钟、不做 syscall、无堆、无 `unsafe`、任何输入不 panic。
//! * `Breaker` / `on_exit` / `Exit` / `Action` **留在 `host-svc`**：它们是有状态的监督逻辑，
//!   与"读一份单元文件"不是一回事。`host-svc` 重新导出本 crate 的符号，所以既有调用方不用改。
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

/// 单元名最大长度（字节）。
pub const NAME_MAX: usize = 16;
/// 可执行路径最大长度（字节）。与 runtime `PATH_MAX` 同数 256 太大，服务路径只到根目录 8.3，64 足够。
pub const EXEC_MAX: usize = 64;
/// 退避表最多项数。
pub const BACKOFF_MAX: usize = 8;
/// 依赖项最多项数（`needs` 键）。服务数个位数，8 项足够。
pub const NEEDS_MAX: usize = 8;
/// 单个依赖名的最大长度（字节）。依赖指向的也是**单元名**，所以与 [`NAME_MAX`] 同界。
pub const NEED_MAX: usize = NAME_MAX;
/// `cpu_pct` 的上界（百分比整数）。
pub const CPU_PCT_MAX: u32 = 100;
/// 熔断环容量：`max_per_minute` 的上限。
pub const RING_MAX: usize = 16;
/// 熔断统计窗口（毫秒）。
pub const WINDOW_MS: u64 = 60_000;

/// 重启策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// 退出后不重启。
    Never,
    /// 仅失败（退出码非 0 或被杀）时重启。
    OnFailure,
    /// 无论如何都重启。
    Always,
}

/// 解析错误。每个变体对应一类拒绝，判据能区分是哪一格拒的。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseErr {
    /// 不是合法 UTF-8 / 含 NUL。
    BadBytes,
    /// 行里没有 `=`。
    NoEquals,
    /// 未知键。
    UnknownKey,
    /// 同一键出现两次。
    DupKey,
    /// 值为空，或超长。
    BadValue,
    /// 数字解析失败/溢出。
    BadNumber,
    /// 缺必填键（`name`、`exec`）。
    Missing,
    /// `max_per_minute` 超过环容量。
    TooManyPerMinute,
    /// 退避表项数超限或为空。
    BadBackoff,
    /// `needs` 的某一项为空（`a,,b` / `a,` / `,a`）。
    EmptyNeedItem,
    /// `needs` 项数超限（> [`NEEDS_MAX`]）。
    BadNeeds,
    /// 依赖名超长（> [`NEED_MAX`]）。
    BadNeedName,
    /// `mem_mib` 不是正整数（0 或溢出）。
    BadMemMib,
    /// `cpu_pct` 不是正整数（0 或溢出）。
    BadCpuPct,
    /// `cpu_pct` 超过 [`CPU_PCT_MAX`]。
    CpuPctTooHigh,
}

/// 一个服务单元（定长，无堆）。
#[derive(Clone, Copy, Debug)]
pub struct Unit {
    /// 单元名（零填充）。
    pub name: [u8; NAME_MAX],
    /// 单元名实长。
    pub name_len: usize,
    /// 可执行路径（零填充）。
    pub exec: [u8; EXEC_MAX],
    /// 可执行路径实长。
    pub exec_len: usize,
    /// 重启策略（缺省 `OnFailure`）。
    pub restart: Restart,
    /// 退避表（毫秒，零填充）。**pub** 是因为 `host-svc` 的测试要直接构造它；
    /// 写的时候请走 `backoff()` 读，别假定长度。
    pub backoff: [u32; BACKOFF_MAX],
    /// 退避表实长。
    pub backoff_len: usize,
    /// 每分钟最多重启次数；0 表示禁用熔断（与 systemd 的关闭启动限流口径一致）。
    pub max_per_minute: u32,
    /// 依赖的单元名（`needs` 键），定长二维数组 + 表长 + 每项字节长；空表表示无依赖。
    needs: [[u8; NEED_MAX]; NEEDS_MAX],
    needs_len: usize,
    /// 每项的实长（`u8` 足够：上限是 [`NEED_MAX`]=16）。
    needs_item_len: [u8; NEEDS_MAX],
    /// 内存预算（MiB）；**0 表示未声明**。
    mem_mib: u32,
    /// CPU 预算（百分比 1..=[`CPU_PCT_MAX`]）；**0 表示未声明**。
    cpu_pct: u32,
}

impl Unit {
    /// 空单元（缺省值）。
    pub const fn blank() -> Self {
        Unit {
            name: [0; NAME_MAX],
            name_len: 0,
            exec: [0; EXEC_MAX],
            exec_len: 0,
            restart: Restart::OnFailure,
            backoff: [0; BACKOFF_MAX],
            backoff_len: 0,
            max_per_minute: 5,
            needs: [[0; NEED_MAX]; NEEDS_MAX],
            needs_len: 0,
            needs_item_len: [0; NEEDS_MAX],
            mem_mib: 0,
            cpu_pct: 0,
        }
    }
    /// 单元名。
    pub fn name(&self) -> &[u8] {
        self.name.get(..self.name_len).unwrap_or(&[])
    }
    /// 可执行路径。
    pub fn exec(&self) -> &[u8] {
        self.exec.get(..self.exec_len).unwrap_or(&[])
    }
    /// 退避表（毫秒）。
    pub fn backoff(&self) -> &[u32] {
        self.backoff.get(..self.backoff_len).unwrap_or(&[])
    }
    /// 依赖表（每项已按实长裁掉零填充）；空表表示无依赖。
    ///
    /// 返回的是**槽位**的切片视图，每一项用 [`Unit::need_at`] 取（槽是定长，带零填充）。
    pub fn needs(&self) -> &[[u8; NEED_MAX]] {
        self.needs.get(..self.needs_len).unwrap_or(&[])
    }
    /// 第 `i` 个依赖名；越界返回空切片（不 panic）。
    pub fn need_at(&self, i: usize) -> &[u8] {
        if i >= self.needs_len {
            return &[];
        }
        let n = self.needs_item_len.get(i).copied().unwrap_or(0) as usize;
        self.needs.get(i).and_then(|slot| slot.get(..n)).unwrap_or(&[])
    }
    /// 内存预算（MiB）；0 表示未声明。
    pub const fn mem_mib(&self) -> u32 {
        self.mem_mib
    }
    /// CPU 预算（百分比）；0 表示未声明。
    pub const fn cpu_pct(&self) -> u32 {
        self.cpu_pct
    }
}

fn parse_u32(v: &[u8]) -> Result<u32, ParseErr> {
    if v.is_empty() {
        return Err(ParseErr::BadNumber);
    }
    let mut acc: u32 = 0;
    for &b in v {
        if !b.is_ascii_digit() {
            return Err(ParseErr::BadNumber);
        }
        acc = acc
            .checked_mul(10)
            .and_then(|x| x.checked_add(u32::from(b - b'0')))
            .ok_or(ParseErr::BadNumber)?;
    }
    Ok(acc)
}

fn trim(mut b: &[u8]) -> &[u8] {
    while let Some((&c, rest)) = b.split_first() {
        if c == b' ' || c == b'\t' || c == b'\r' {
            b = rest;
        } else {
            break;
        }
    }
    while let Some((&c, rest)) = b.split_last() {
        if c == b' ' || c == b'\t' || c == b'\r' {
            b = rest;
        } else {
            break;
        }
    }
    b
}

fn copy_into(dst: &mut [u8], src: &[u8]) -> Result<usize, ParseErr> {
    if src.is_empty() || src.len() > dst.len() {
        return Err(ParseErr::BadValue);
    }
    for (d, s) in dst.iter_mut().zip(src.iter()) {
        *d = *s;
    }
    Ok(src.len())
}

/// 解析一份单元文件（`key=value`，`#` 开头为注释，空行忽略）。
///
/// 键：`name`、`exec`、`restart`（`never|on-failure|always`）、`backoff_ms`（逗号分隔 1..=8 个 u32）、`max_per_minute`。
/// 拒绝而不是容忍：未知键、重复键、非 UTF-8、含 NUL、超长值、`max_per_minute > RING_MAX`。
pub fn parse_unit(bytes: &[u8]) -> Result<Unit, ParseErr> {
    if bytes.contains(&0) || core::str::from_utf8(bytes).is_err() {
        return Err(ParseErr::BadBytes);
    }
    let mut u = Unit::blank();
    let (mut s_name, mut s_exec, mut s_rst, mut s_bo, mut s_max) = (false, false, false, false, false);
    let (mut s_needs, mut s_mem, mut s_cpu) = (false, false, false);
    for raw in bytes.split(|&b| b == b'\n') {
        let line = trim(raw);
        if line.is_empty() || line.first() == Some(&b'#') {
            continue;
        }
        let eq = line.iter().position(|&b| b == b'=').ok_or(ParseErr::NoEquals)?;
        let key = trim(line.get(..eq).unwrap_or(&[]));
        let val = trim(line.get(eq + 1..).unwrap_or(&[]));
        let dup = |seen: &mut bool| -> Result<(), ParseErr> {
            if *seen && !cfg!(feature = "fault-svc-parse-accept-dup") {
                return Err(ParseErr::DupKey);
            }
            *seen = true;
            Ok(())
        };
        if key == b"name" {
                dup(&mut s_name)?;
                u.name_len = copy_into(&mut u.name, val)?;
        } else if key == b"exec" {
                dup(&mut s_exec)?;
                u.exec_len = copy_into(&mut u.exec, val)?;
        } else if key == b"restart" {
                dup(&mut s_rst)?;
                u.restart = match val {
                    b"never" => Restart::Never,
                    b"on-failure" => Restart::OnFailure,
                    b"always" => Restart::Always,
                    _ => return Err(ParseErr::BadValue),
                };
        } else if key == b"backoff_ms" {
                dup(&mut s_bo)?;
                let mut n = 0usize;
                for part in val.split(|&b| b == b',') {
                    let v = parse_u32(trim(part))?;
                    let slot = u.backoff.get_mut(n).ok_or(ParseErr::BadBackoff)?;
                    *slot = v;
                    n += 1;
                }
                if n == 0 {
                    return Err(ParseErr::BadBackoff);
                }
                u.backoff_len = n;
        } else if key == b"max_per_minute" {
                dup(&mut s_max)?;
                let v = parse_u32(val)?;
                if v as usize > RING_MAX {
                    return Err(ParseErr::TooManyPerMinute);
                }
                u.max_per_minute = v;
        } else if key == b"needs" {
                dup(&mut s_needs)?;
                let mut n = 0usize;
                for part in val.split(|&b| b == b',') {
                    let name = trim(part);
                    if name.is_empty() {
                        if cfg!(feature = "fault-svc-needs-allow-empty") {
                            continue;
                        }
                        return Err(ParseErr::EmptyNeedItem);
                    }
                    if name.len() > NEED_MAX {
                        return Err(ParseErr::BadNeedName);
                    }
                    let slot = u.needs.get_mut(n).ok_or(ParseErr::BadNeeds)?;
                    let len = copy_into(slot, name)?;
                    let len_u8 = u8::try_from(len).map_err(|_| ParseErr::BadNeedName)?;
                    if let Some(l) = u.needs_item_len.get_mut(n) {
                        *l = len_u8;
                    }
                    n += 1;
                }
                if n == 0 {
                    return Err(ParseErr::EmptyNeedItem);
                }
                u.needs_len = n;
        } else if key == b"mem_mib" {
                dup(&mut s_mem)?;
                let v = parse_u32(val)?;
                if v == 0 {
                    return Err(ParseErr::BadMemMib);
                }
                u.mem_mib = v;
        } else if key == b"cpu_pct" {
                dup(&mut s_cpu)?;
                let v = parse_u32(val)?;
                if v == 0 {
                    return Err(ParseErr::BadCpuPct);
                }
                if !cfg!(feature = "fault-svc-cpu-pct-no-upper") && v > CPU_PCT_MAX {
                    return Err(ParseErr::CpuPctTooHigh);
                }
                u.cpu_pct = v;
        } else {
            return Err(ParseErr::UnknownKey);
        }
    }
    if u.name_len == 0 || u.exec_len == 0 {
        return Err(ParseErr::Missing);
    }
    if u.backoff_len == 0 {
        // 缺省退避：200 ms、1 s、5 s（手册案例 16 的数）。
        u.backoff = [200, 1000, 5000, 0, 0, 0, 0, 0];
        u.backoff_len = 3;
    }
    Ok(u)
}

/// 第 `tries` 次重启前要等的毫秒数：取表中对应项，超出则取**末项**；空表返回 `None`。
pub fn next_delay(tries: u32, table: &[u32]) -> Option<u32> {
    if cfg!(feature = "fault-svc-backoff-no-clamp") {
        return table.get(tries as usize).copied();
    }
    table.get(tries as usize).copied().or_else(|| table.last().copied())
}

#[cfg(test)]
mod tests {
    //! 解析层自己的用例。**只测解析**：`Breaker`/`on_exit` 在 `host-svc` 里，那些用例也跟着留在那边
    //! （它们需要 `Unit` 的可变字段构造，搬过来会把"搬家"变成"改测试"——ADR-347 不做这件事）。
    use super::*;


    const BASE: &[u8] = b"name=httpd\nexec=/HTTPD.ELF\n";

    fn with(extra: &str) -> Result<Unit, ParseErr> {
        let mut v = BASE.to_vec();
        v.extend_from_slice(extra.as_bytes());
        parse_unit(&v)
    }

    #[test]
    fn needs_parses_two_items() {
        let u = with("needs=net,log\n").unwrap();
        assert_eq!(u.needs().len(), 2);
        assert_eq!(u.need_at(0), b"net");
        assert_eq!(u.need_at(1), b"log");
        assert_eq!(u.need_at(2), b"", "越界必须是空切片，不是 panic");
    }

    #[test]
    fn needs_empty_item_is_rejected() {
        // 负样本：删掉 `if name.is_empty()` 那段（或开 fault-svc-needs-allow-empty），
        // `a,,b` 会静默变成 2 项 —— 依赖表就成了一张说谎的表。
        assert!(matches!(with("needs=a,,b\n"), Err(ParseErr::EmptyNeedItem)));
        assert!(matches!(with("needs=a,\n"), Err(ParseErr::EmptyNeedItem)));
    }

    #[test]
    fn needs_duplicate_key_rejected() {
        assert!(matches!(with("needs=a\nneeds=b\n"), Err(ParseErr::DupKey)));
    }

    #[test]
    fn mem_mib_and_cpu_pct_parse() {
        let u = with("mem_mib=128\ncpu_pct=50\n").unwrap();
        assert_eq!(u.mem_mib(), 128);
        assert_eq!(u.cpu_pct(), 50);
    }

    #[test]
    fn mem_mib_zero_is_rejected() {
        // 0 与"未声明"必须分得开：缺省键已经表达"未声明"，所以 0 只能是错。
        assert!(matches!(with("mem_mib=0\n"), Err(ParseErr::BadMemMib)));
    }

    #[test]
    fn cpu_pct_boundaries() {
        assert!(matches!(with("cpu_pct=0\n"), Err(ParseErr::BadCpuPct)));
        assert!(matches!(with("cpu_pct=101\n"), Err(ParseErr::CpuPctTooHigh)));
    }

    #[test]
    fn old_five_key_unit_is_unchanged() {
        // 向后兼容：只含原来 5 个键的单元文件行为完全不变（新增键都是可选的）。
        let u = parse_unit(b"name=httpd\nexec=/HTTPD.ELF\nrestart=always\nbackoff_ms=200,1000\nmax_per_minute=5\n").unwrap();
        assert_eq!(u.name(), b"httpd");
        assert_eq!(u.exec(), b"/HTTPD.ELF");
        assert_eq!(u.backoff(), &[200u32, 1000]);
        assert_eq!(u.max_per_minute, 5);
        assert_eq!(u.needs().len(), 0);
        assert_eq!(u.mem_mib(), 0);
        assert_eq!(u.cpu_pct(), 0);
    }

    #[test]
    fn bracket_section_header_still_rejected() {
        // 服务器版文档写 `[budget]` 段头；本格式是扁平 key=value，段头没有 `=` ⇒ NoEquals。
        // 这条把"我们**没有**支持段头"钉成事实，免得下次有人以为它 work。
        assert!(matches!(with("[budget]\nmem_mib=128\n"), Err(ParseErr::NoEquals)));
    }
}
