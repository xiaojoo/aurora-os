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

// ---------------------------------------------------------------------------
// 依赖拓扑序（ADR-347 未决 2 的另一半）
// ---------------------------------------------------------------------------

/// 一次拓扑排序最多接受的单元数。
///
/// 与 [`NEEDS_MAX`] 是**两个**数，别合并：`NEEDS_MAX` 是"一个单元最多依赖几个"，
/// 这个是"一次启动计划最多排几个单元"。名字里的两个 `MAX` 都是刻意的——
/// 容量基线门禁（第 19 道）扫的是 `kernel/src` 下的 `MAX_*`，本 crate 不在扫描范围，
/// 但仍按同一纪律写清楚：这是个**容量**，不是格式宽度。
pub const NEEDS_MAX_MAX: usize = 16;

/// 拓扑排序的错误。每个变体对应一类拒绝，判据能指名道姓说是哪一格拒的。
///
/// **为什么未知依赖、重名、环都是错误而不是跳过**：这三种输入下"排出来的顺序"不是
/// "不完美但能用"，而是**没有意义**——跳过未知依赖会把"B 依赖 A，但 A 没交给我"变成
/// "B 先启"，启动顺序与服务真正的前提正好相反。ADR-347 未决 2 要的正是"执行"，
/// 执行一个错的顺序比不执行更坏。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderError {
    /// 输入单元数超过 [`NEEDS_MAX_MAX`]。
    TooManyUnits,
    /// 两个单元同名。`a` 是被撞上的那一个的下标，`b` 是后来的那一个。
    ///
    /// 两个下标都要给出：只说"重名了"的话，调用方没法知道该删哪一个。
    DuplicateName {
        /// 先出现的那个单元在输入里的下标。
        a: usize,
        /// 后出现的那个单元在输入里的下标。
        b: usize,
    },
    /// 某个单元依赖的名字不在输入里。`unit` 是**依赖方**的下标，`need` 是它点名的依赖。
    UnknownNeed {
        /// 依赖方在输入里的下标。
        unit: usize,
        /// 它点名却不在输入里的依赖名（零填充槽位，用 [`need_slot`] 取实长）。
        need: [u8; NEED_MAX],
    },
    /// 依赖成环。`unit` 是环上**下标最小**的那个单元——环本身不唯一，下标最小才是确定的。
    CycleDetected {
        /// 环上下标最小的那个单元。
        unit: usize,
    },
}

/// 取 [`OrderError::UnknownNeed`] 里那个依赖名的实长切片。
///
/// 错误变体里给的是定长槽位（`OrderError` 要保持 `Copy`，不能装 `&[u8]`），
/// 所以这里按"到第一个 0 为止"裁。**`Unit` 里的依赖名本身不含 NUL**（`parse_unit` 先拒 NUL），
/// 所以这个裁法对来自解析器的名字是精确的。
pub fn need_slot(slot: &[u8; NEED_MAX]) -> &[u8] {
    let n = slot.iter().position(|&b| b == 0).unwrap_or(NEED_MAX);
    slot.get(..n).unwrap_or(&[])
}

/// 两个单元名是否相等（按实长比较，不比零填充）。
fn same_name(a: &Unit, b: &Unit) -> bool {
    let (x, y) = (a.name(), b.name());
    !x.is_empty() && x == y
}

/// 名字 `need` 是否等于单元 `u` 的名字。
fn name_eq(u: &Unit, need: &[u8]) -> bool {
    let n = u.name();
    !n.is_empty() && n == need
}

/// 按 `needs` 给出**先启谁后启谁**的顺序：依赖一定排在依赖方之前。
///
/// 返回的是 `(顺序, 长度)`：`order[i]` 是输入 `units` 里的下标，`i` 从 `0` 到 `len-1`。
/// 用"下标数组 + 长度"而不是 `[Option<usize>; N]`，是因为长度是**结果的一部分**：
/// 空输入要返回**空顺序**（不是错误，也不是 16 个 `None`），调用方不该去数 `None`。
///
/// ## 语义
/// * **稳定**：同一层（互不依赖）的单元按输入顺序出现。同样的输入永远给同样的输出。
/// * **依赖在前**：`A` 的 `needs` 里有 `B` ⇒ `B` 在结果里排在 `A` 之前。
/// * **未知依赖是错误**（[`OrderError::UnknownNeed`]），不是"忽略这一条"。
/// * **环是错误**（[`OrderError::CycleDetected`]），不是死循环、也不是"把环上剩下的按输入序接上"。
/// * **重名是错误**（[`OrderError::DuplicateName`]）：重名之后"B 依赖 A"到底指哪个 A 无法回答。
/// * 空输入 ⇒ 空顺序，`Ok`。
///
/// ## 为什么是 O(n²) 的反复扫描而不是 Kahn 队列
/// `n <= NEEDS_MAX_MAX = 16`，16² 是 256 次名字比较——为这点规模引一个队列不值得，
/// 而且"每轮扫一遍、挑出所有依赖已满足的"这段代码**没有下标算术**，不会越界。
/// 循环上界写成 `units.len() + 1`：只要有一轮一个都没排出去，就一定是环（或自环），
/// 于是**不可能**死循环——这条不变量是环检测的全部，负样本就是删掉它。
pub fn dependency_order(units: &[Unit]) -> Result<([usize; NEEDS_MAX_MAX], usize), OrderError> {
    let n = units.len();
    if n > NEEDS_MAX_MAX {
        return Err(OrderError::TooManyUnits);
    }
    // 重名先查：它在"按名字找依赖"之前，否则下面每个查找都得先决定"同名取哪个"。
    let mut a = 0usize;
    while a < n {
        let mut b = a + 1;
        while b < n {
            if let (Some(ua), Some(ub)) = (units.get(a), units.get(b)) {
                if same_name(ua, ub) {
                    return Err(OrderError::DuplicateName { a, b });
                }
            }
            b += 1;
        }
        a += 1;
    }
    // 未知依赖也先查：它不属于"排序"这件事，先拒掉能让主循环只处理"名字都认识"的图。
    let mut u = 0usize;
    while u < n {
        if let Some(unit) = units.get(u) {
            let mut k = 0usize;
            while k < unit.needs().len() {
                let need = unit.need_at(k);
                if !name_eq_any(units, need) {
                    let mut slot = [0u8; NEED_MAX];
                    for (d, s) in slot.iter_mut().zip(need.iter()) {
                        *d = *s;
                    }
                    return Err(OrderError::UnknownNeed { unit: u, need: slot });
                }
                k += 1;
            }
        }
        u += 1;
    }
    let mut order = [0usize; NEEDS_MAX_MAX];
    let mut done = [false; NEEDS_MAX_MAX];
    let mut len = 0usize;
    // 上界 n+1：每一轮至少要排出去一个，否则就是环。
    let mut round = 0usize;
    while round <= n {
        if len == n {
            return Ok((order, len));
        }
        let mut progressed = false;
        let mut i = 0usize;
        while i < n {
            let already = done.get(i).copied().unwrap_or(true);
            if !already {
                if let Some(unit) = units.get(i) {
                    let mut ready = true;
                    let mut k = 0usize;
                    while k < unit.needs().len() {
                        let need = unit.need_at(k);
                        // 未知依赖上面已拒，这里每个名字都找得到。
                        if !all_done(units, &done, need) {
                            ready = false;
                            break;
                        }
                        k += 1;
                    }
                    if ready {
                        if let Some(slot) = order.get_mut(len) {
                            *slot = i;
                        }
                        if let Some(d) = done.get_mut(i) {
                            *d = true;
                        }
                        len += 1;
                        progressed = true;
                    }
                }
            }
            i += 1;
        }
        if !progressed {
            // 这一轮一个都没排出去，而还有没排的 ⇒ 剩下的全在环里（含自环）。
            // 跳出，由循环后**唯一那一处**统一报环。
            break;
        }
        round += 1;
    }
    if len == n {
        return Ok((order, len));
    }
    // **环检测只有这一处**。别在循环里再补一个同样的 return——那样"删掉环检测"
    // 这个负样本会因为另一处兜底而照样绿，判据就成了摆设（实测踩过：第一版两处都返回
    // CycleDetected，把第一处删掉后环用例仍 ok）。
    //
    // 报环上下标最小的那个：环不唯一，最小下标才是确定的。
    // **不返回半个顺序**——半个顺序会被调用方当成完整计划去执行。
    Err(OrderError::CycleDetected { unit: first_pending(&done, n) })
}

/// `units` 里有没有名字等于 `need` 的单元。
fn name_eq_any(units: &[Unit], need: &[u8]) -> bool {
    let mut j = 0usize;
    while j < units.len() {
        if let Some(other) = units.get(j) {
            if name_eq(other, need) {
                return true;
            }
        }
        j += 1;
    }
    false
}

/// `need` 指向的那些单元（可能有多个同名？不可能——重名已拒）是否都已排进顺序。
fn all_done(units: &[Unit], done: &[bool; NEEDS_MAX_MAX], need: &[u8]) -> bool {
    let mut j = 0usize;
    while j < units.len() {
        if let Some(other) = units.get(j) {
            if name_eq(other, need) && !done.get(j).copied().unwrap_or(true) {
                return false;
            }
        }
        j += 1;
    }
    true
}

/// 第一个还没排进顺序的下标；全排完了返回 0（调用方只在"还有没排的"时用）。
fn first_pending(done: &[bool; NEEDS_MAX_MAX], n: usize) -> usize {
    let mut i = 0usize;
    while i < n {
        if !done.get(i).copied().unwrap_or(true) {
            return i;
        }
        i += 1;
    }
    0
}


// ---------------------------------------------------------------- ADR-391：预算闸

/// 一个服务的预算（从 [`Unit`] 取）。
///
/// **0 表示未声明** —— 与 `parse_unit` 的语义一致（`mem_mib=0` 在解析期就被拒，
/// 所以「0」只可能是「没写这个键」）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    /// 内存上限（MiB）；0 = 未声明。
    pub mem_mib: u32,
    /// CPU 上限（百分比）；0 = 未声明。
    pub cpu_pct: u32,
}

impl Budget {
    /// 从单元取预算。
    pub const fn of(u: &Unit) -> Self {
        Self { mem_mib: u.mem_mib(), cpu_pct: u.cpu_pct() }
    }

    /// 两项都没声明。
    pub const fn is_unlimited(&self) -> bool {
        self.mem_mib == 0 && self.cpu_pct == 0
    }
}

/// 当前用量（由调用方传入**实测值**，本模块不猜）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    /// 已用内存（MiB）。
    pub mem_mib: u32,
    /// 已用 CPU（百分比）。
    pub cpu_pct: u32,
}

/// 拒绝原因。**必须能区分是哪一项超了** —— 只说「超预算」会让排错变成猜。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverBudget {
    /// 内存超限。
    Mem,
    /// CPU 超限。
    Cpu,
}

/// **ADR-391**：判断「再加上这个服务的预算会不会超」。
///
/// ## 六条语义（对应判据 B1–B6）
///
/// | 情况 | 结果 |
/// |---|---|
/// | 预算两项都是 0（未声明） | **放行**（无限制就是无限制 —— 判据 B1） |
/// | 只声明内存 | 只查内存（判据 B6） |
/// | 内存超 | `Err(Mem)` |
/// | CPU 超 | `Err(Cpu)` |
/// | 两项都超 | **`Err(Mem)`**（顺序固定，判据 B4） |
/// | 正好等于上限 | **放行**（`<=` 不是 `<` —— 判据 B5） |
///
/// **为什么「正好等于」放行**：预算语义是「不许超过」而不是「必须小于」。
/// 写成 `<` 会让 `mem_mib=128` 的服务在用量 128 时起不来 —— 那是差一格的 bug。
pub fn admit(budget: &Budget, used: &Usage) -> Result<(), OverBudget> {
    // **未声明 = 不限制**（判据 B1）。0 不是「零预算」，是「没写这个键」。
    if budget.is_unlimited() {
        return Ok(());
    }
    // 内存先判（判据 B4：两项都超时报内存）。
    if budget.mem_mib != 0 && used.mem_mib > budget.mem_mib {
        return Err(OverBudget::Mem);
    }
    if budget.cpu_pct != 0 && used.cpu_pct > budget.cpu_pct {
        return Err(OverBudget::Cpu);
    }
    Ok(())
}

/// 拒绝原因的可读名（日志用）。
impl OverBudget {
    pub const fn tag(self) -> &'static str {
        match self {
            OverBudget::Mem => "内存",
            OverBudget::Cpu => "CPU",
        }
    }
}


// ---------------------------------------------------------------- ADR-400：定时任务

/// `every` 的最大秒数。
///
/// 超过一天的间隔用 `daily` 表达更清楚；再大就拒绝（**拒绝而不是夹断**：
/// 一个超过一天的 `every` 几乎肯定是写错了）。
pub const MAX_EVERY_SECS: u32 = 86_400;

/// 一天的毫秒数。
const DAY_MS: u64 = 86_400_000;

/// 一个定时触发规则。**只有两种形式**（文档 §10.2 明确「不实现完整 cron 语法」）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Schedule {
    /// 每 `secs` 秒一次（`secs >= 1`）。
    Every { secs: u32 },
    /// 每日固定时刻（自午夜起的分与秒）。
    Daily { hour: u8, minute: u8 },
}

/// `schedule = ...` 的解析错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchedErr {
    /// 既不是 `every` 也不是 `daily`。
    BadKind,
    /// `every` 的秒数非法（0 或 > [`MAX_EVERY_SECS`]）。
    BadEvery,
    /// `daily` 的时刻非法（hour > 23 或 minute > 59）。
    BadDaily,
    /// 数字字段不是十进制。
    NotNumber,
}

/// 若 `s` 以 `pre` 开头，返回剩下的部分。
fn strip_prefix<'a>(s: &'a [u8], pre: &[u8]) -> Option<&'a [u8]> {
    if s.len() >= pre.len() && &s[..pre.len()] == pre {
        Some(&s[pre.len()..])
    } else {
        None
    }
}

/// 解析 `every 30s` 或 `daily 03:15`。
///
/// ## 为什么不在解析期夹断越界值
///
/// `daily 24:00` **拒绝**而不是夹成 23:59：夹断会静默改掉用户写的东西，
/// 而「24:00 是午夜」这件事本来就该由写的人用 `daily 00:00` 表达。
/// 同理 `every 0s` 拒绝 —— 0 间隔会让调用方忙等。
pub fn parse_schedule(bytes: &[u8]) -> Result<Schedule, SchedErr> {
    let s = trim(bytes);
    if s.is_empty() {
        return Err(SchedErr::BadKind);
    }
    // `every <n>[s]`
    if let Some(rest) = strip_prefix(s, b"every") {
        let arg = trim(rest);
        if arg.is_empty() {
            return Err(SchedErr::BadEvery);
        }
        // 允许尾部一个 `s`
        let digits = if arg.last() == Some(&b's') { &arg[..arg.len() - 1] } else { arg };
        let n = parse_u32(digits).map_err(|_| SchedErr::NotNumber)?;
        if n == 0 || n > MAX_EVERY_SECS {
            return Err(SchedErr::BadEvery);
        }
        return Ok(Schedule::Every { secs: n });
    }
    // `daily HH:MM`
    if let Some(rest) = strip_prefix(s, b"daily") {
        let arg = trim(rest);
        let colon = arg.iter().position(|&b| b == b':').ok_or(SchedErr::BadDaily)?;
        let (h, m) = (&arg[..colon], &arg[colon + 1..]);
        let hour = parse_u32(h).map_err(|_| SchedErr::NotNumber)?;
        let minute = parse_u32(m).map_err(|_| SchedErr::NotNumber)?;
        if hour > 23 || minute > 59 {
            return Err(SchedErr::BadDaily);
        }
        return Ok(Schedule::Daily { hour: hour as u8, minute: minute as u8 });
    }
    Err(SchedErr::BadKind)
}

/// 给定「现在」（**自当日午夜的毫秒数**），算出**距离下次触发还有多少毫秒**。
///
/// ## 两条容易写反的语义
///
/// 1. **`Every` 不取整**：返回 `secs * 1000`，不是「对齐到整分」。
///    用户写「每 30 秒」要的是「从现在起每 30 秒」，取整只会让第一次等更久。
/// 2. **`Daily` 恰好等于触发时刻时返回「明天」**（一整天），不是 0。
///    返回 0 会让调用方立刻触发一次 —— 而「现在就是 03:15」的那一刻，
///    该触发的是**已经到点的这一次**，不该由本函数再报一次。
///
/// `now_ms` 超过一天时按取模处理（调用方可以传绝对时间）。
pub fn next_fire(s: Schedule, now_ms: u64) -> u64 {
    match s {
        Schedule::Every { secs } => (secs as u64) * 1000,
        Schedule::Daily { hour, minute } => {
            let target = (hour as u64) * 3_600_000 + (minute as u64) * 60_000;
            let today = now_ms % DAY_MS;
            // 用 `<` 而不是 `<=`：**恰好等于时算明天**（判据 T4）。
            if today < target {
                target - today
            } else {
                DAY_MS - today + target
            }
        }
    }
}


// ---------------------------------------------------------------- ADR-404：结构化日志

/// 日志级别。**只有四个值**（判据 J6：其它值不可构造）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// 调试。
    Debug,
    /// 常规。
    Info,
    /// 警告。
    Warn,
    /// 错误。
    Error,
}

impl Level {
    /// JSON 里用的字面。
    pub const fn tag(self) -> &'static str {
        match self {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }
}

/// 一条结构化日志记录。
///
/// **可选字段用 `Option`**：`None` 时**省略该键**而不是输出 `null`（判据 J5）。
/// 理由：`null` 与「字段不存在」在 JSON 里是两件事，下游按「有没有这个键」分流时，
/// `null` 会被当成「有值但是空」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record<'a> {
    /// 时间戳（由调用方给；本层不读时钟）。
    pub ts: &'a str,
    /// 来源（如 `"sshd"`）。
    pub source: &'a str,
    /// 级别。
    pub level: Level,
    /// 事件名（如 `"login_success"`）。
    pub event: &'a str,
    /// 可选：用户。
    pub user: Option<&'a str>,
    /// 可选：远端指纹。
    pub remote_fingerprint: Option<&'a str>,
}

/// 编码失败原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogErr {
    /// 缓冲装不下（**不截断** —— 判据 J4）。
    NoSpace,
    /// 字段里有本层不接受的字符（目前只有「裸换行」与「不可打印控制字符」）。
    BadField,
}

/// 把一段字符串以 JSON 字面量形式写进 `out`（含两侧引号），返回写入字节数。
///
/// ## 转义规则（判据 J2/J3）
///
/// - `"` → `\"`
/// - `\\` → `\\\\`
/// - `\n` → `\\n`、`\r` → `\\r`、`\t` → `\\t`
/// - 其它 `< 0x20` 的控制字符 → `\\u00XX`
/// - 其余字节原样（UTF-8 多字节按字节透传，不破坏编码）
///
/// **裸换行必须转义**：一条记录就是一行（判据 J3）。
fn write_quoted(s: &[u8], out: &mut [u8], at: &mut usize) -> Result<(), LogErr> {
    let put = |out: &mut [u8], at: &mut usize, b: u8| -> Result<(), LogErr> {
        if *at >= out.len() {
            return Err(LogErr::NoSpace);
        }
        out[*at] = b;
        *at += 1;
        Ok(())
    };
    put(out, at, b'"')?;
    for &b in s {
        match b {
            b'"' => {
                put(out, at, b'\\')?;
                put(out, at, b'"')?;
            }
            b'\\' => {
                put(out, at, b'\\')?;
                put(out, at, b'\\')?;
            }
            b'\n' => {
                put(out, at, b'\\')?;
                put(out, at, b'n')?;
            }
            b'\r' => {
                put(out, at, b'\\')?;
                put(out, at, b'r')?;
            }
            b'\t' => {
                put(out, at, b'\\')?;
                put(out, at, b't')?;
            }
            0x00..=0x1f => {
                // 其它控制字符：`\u00XX`
                const HEX: &[u8; 16] = b"0123456789abcdef";
                put(out, at, b'\\')?;
                put(out, at, b'u')?;
                put(out, at, b'0')?;
                put(out, at, b'0')?;
                put(out, at, HEX[(b >> 4) as usize])?;
                put(out, at, HEX[(b & 0xf) as usize])?;
            }
            _ => put(out, at, b)?,
        }
    }
    put(out, at, b'"')
}

fn put_str(s: &[u8], out: &mut [u8], at: &mut usize) -> Result<(), LogErr> {
    if *at + s.len() > out.len() {
        return Err(LogErr::NoSpace);
    }
    out[*at..*at + s.len()].copy_from_slice(s);
    *at += s.len();
    Ok(())
}

/// 把一条记录编码成**单行** JSON Lines（含结尾 `\n`），返回写入字节数。
///
/// ## 为什么不截断
///
/// 缓冲不够时返回 `NoSpace`（判据 J4）。截断会产出一行**不完整但看起来正常**的 JSON，
/// 外部工具读到一半才失败 —— 那比直接报错坏得多。
///
/// ## 字段顺序固定
///
/// `ts` → `source` → `level` → `event` → `user?` → `remote_fingerprint?`。
/// 顺序固定让判据能逐字节比对，也让下游 diff 稳定。
pub fn encode_json_line(r: &Record<'_>, out: &mut [u8]) -> Result<usize, LogErr> {
    let mut at = 0usize;
    put_str(b"{\"ts\":", out, &mut at)?;
    write_quoted(r.ts.as_bytes(), out, &mut at)?;
    put_str(b",\"source\":", out, &mut at)?;
    write_quoted(r.source.as_bytes(), out, &mut at)?;
    put_str(b",\"level\":", out, &mut at)?;
    write_quoted(r.level.tag().as_bytes(), out, &mut at)?;
    put_str(b",\"event\":", out, &mut at)?;
    write_quoted(r.event.as_bytes(), out, &mut at)?;
    if let Some(u) = r.user {
        put_str(b",\"user\":", out, &mut at)?;
        write_quoted(u.as_bytes(), out, &mut at)?;
    }
    if let Some(f) = r.remote_fingerprint {
        put_str(b",\"remote_fingerprint\":", out, &mut at)?;
        write_quoted(f.as_bytes(), out, &mut at)?;
    }
    put_str(b"}\n", out, &mut at)?;
    Ok(at)
}


// ---------------------------------------------------------------- ADR-405：套接字激活

/// 一个服务的**启动方式**（ADR-405，§10.2 套接字激活）。
///
/// **默认是 `Always`**：文档明写「不强行推广到所有服务」，所以未声明时必须保持原行为。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activation {
    /// 常驻：监督者起来就启动（**默认**，与 `start_all` 今天的行为一致）。
    Always,
    /// 按需：等有连接才启动（只用于远程管理面这类天然适合的服务）。
    OnConnect,
}

/// 解析 `activation = always` 或 `activation = on-connect`。
///
/// ## 为什么非法值要拒绝而不是退回默认
///
/// 退回默认会让「写错了字」变成「这个服务常驻」—— 攻击面不减反增，
/// 而写的人以为自己已经按需了。**拒绝才是诚实的**。
///
/// 注意与「没写这个键」区分：没写 ⇒ `Always`（判据 A1），写错 ⇒ `Err`（判据 A5）。
pub fn parse_activation(bytes: &[u8]) -> Result<Activation, SchedErr> {
    let s = trim(bytes);
    if s == b"always" {
        return Ok(Activation::Always);
    }
    if s == b"on-connect" {
        return Ok(Activation::OnConnect);
    }
    Err(SchedErr::BadKind)
}

/// 给定激活方式与「现在有没有待处理连接」，判断**现在要不要启动**。
///
/// ## 五条语义（对应判据 A1–A4）
///
/// | 激活方式 | 有连接 | 结果 |
/// |---|---|---|
/// | `Always` | 无所谓 | **启动**（判据 A2）|
/// | `OnConnect` | 有 | **启动**（判据 A4）|
/// | `OnConnect` | 无 | **不启动**（判据 A3）|
///
/// **`Always` 不看连接数**：那是最容易被写成「`pending > 0 || always`」的地方 ——
/// 那样 `Always` 在无连接时不启动，而它本该是常驻的（判据 A2 咬的就是它）。
pub const fn should_start(act: Activation, pending: usize) -> bool {
    match act {
        Activation::Always => true,
        Activation::OnConnect => pending > 0,
    }
}


// ---------------------------------------------------------------- ADR-409：只读文件 mmap 的映射计划

/// 一次只读文件 mmap 的**映射计划**（ADR-409，§5.4）。
///
/// 它回答三件事：要占几个页、首页要跳过多少字节、覆盖文件多少字节。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MmapPlan {
    /// 要占的页数（按 4096 算）。
    pub page_count: u64,
    /// 首页内要跳过的字节数（`offset % PAGE_BYTES`）。
    ///
    /// **少了它，读回来的第一页会多出 `offset` 个字节的错位** ——
    /// 而那看起来像「数据是对的但整体偏了」。
    pub head_skip: u64,
    /// 覆盖文件多少字节（= 调用方要的 `len`）。
    pub file_bytes: u64,
}

/// 页大小。与内核 `mm::PAGE` 一致；这里独立声明，靠判据对账。
pub const PAGE_BYTES: u64 = 4096;

/// 映射计划失败原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MmapErr {
    /// `len == 0`（**不**当成「映射到文件尾」）。
    Zero,
    /// 加法或乘法溢出（**不**饱和）。
    Overflow,
    /// 区间越过文件尾（**不**静默截断）。
    BeyondEof,
}

/// 算一次只读文件 mmap 的映射计划。
///
/// ## 四条语义（对应判据 P1–P6）
///
/// | 输入 | 结果 |
/// |---|---|
/// | `len == 0` | `Err(Zero)` —— **不是**「到文件尾」|
/// | `offset + len > file_len` | `Err(BeyondEof)` —— **不截断** |
/// | `offset + len == file_len` | **合法**（P6）|
/// | 任意溢出 | `Err(Overflow)` —— **不饱和** |
///
/// ## 为什么 `len == 0` 要拒
///
/// 「长度为 0 就映射到文件尾」是一个**很方便的默认**，但它让
/// 「调用方算错了长度」和「调用方故意要全部」变成同一件事。
/// 前者应当报错，后者应当显式写 `file_len - offset`。
pub fn plan_ro_mmap(file_len: u64, offset: u64, len: u64) -> Result<MmapPlan, MmapErr> {
    if len == 0 {
        return Err(MmapErr::Zero);
    }
    // **不 saturating**：饱和会把一个荒谬的长度变成一个正常长度。
    let end = offset.checked_add(len).ok_or(MmapErr::Overflow)?;
    if end > file_len {
        return Err(MmapErr::BeyondEof);
    }
    let head_skip = offset % PAGE_BYTES;
    // 要覆盖的字节 = head_skip + len；向上取整到页。
    let span = head_skip.checked_add(len).ok_or(MmapErr::Overflow)?;
    let page_count = span
        .checked_add(PAGE_BYTES - 1)
        .ok_or(MmapErr::Overflow)?
        / PAGE_BYTES;
    Ok(MmapPlan {
        page_count,
        head_skip,
        file_bytes: len,
    })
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

    // ---------------------------------------------------------------- 依赖拓扑序

    /// 造一个单元：名字 `name`、依赖 `needs`。走 `parse_unit` 而不是直接写私有字段，
    /// 这样用例同时钉住"解析出来的 `needs` 正好能被排序层消费"。
    fn unit(name: &str, needs: &[&str]) -> Unit {
        let mut s = std::format!("name={name}\nexec=/{name}\n");
        if !needs.is_empty() {
            s.push_str("needs=");
            s.push_str(&needs.join(","));
            s.push('\n');
        }
        match parse_unit(s.as_bytes()) {
            Ok(u) => u,
            Err(e) => panic!("夹具自己坏了：{name} => {e:?}"),
        }
    }

    /// 把 `(order, len)` 翻成名字序列，好让判据读起来就是"先启谁后启谁"。
    fn names(units: &[Unit], got: Result<([usize; NEEDS_MAX_MAX], usize), OrderError>) -> std::vec::Vec<std::string::String> {
        let (order, len) = match got {
            Ok(v) => v,
            Err(e) => panic!("期望 Ok，实得 {e:?}"),
        };
        let mut out = std::vec::Vec::new();
        let mut i = 0usize;
        while i < len {
            let j = order.get(i).copied().unwrap_or(usize::MAX);
            let u = units.get(j).unwrap_or_else(|| panic!("顺序里第 {i} 项下标 {j} 越界"));
            out.push(std::string::String::from_utf8_lossy(u.name()).into_owned());
            i += 1;
        }
        out
    }

    #[test]
    fn order_puts_dependencies_first() {
        // 判据：A(needs=B), B(needs=C), C(无) ⇒ C,B,A。
        // 负样本：把主循环里 `ready` 的判定从"依赖都已排"改成"恒 true"，
        // 会得到输入序 A,B,C —— 这条立刻红。
        let units = [unit("A", &["B"]), unit("B", &["C"]), unit("C", &[])];
        assert_eq!(names(&units, dependency_order(&units)), ["C", "B", "A"]);
    }

    #[test]
    fn order_unknown_need_is_error() {
        // 判据：needs 点名了但输入里没有 ⇒ UnknownNeed，**不是**静默忽略。
        // 负样本：把未知依赖查表那段删掉，会得到 Ok([A]) —— A 先启，而它的前提根本不在。
        let units = [unit("A", &["ghost"])];
        let got = dependency_order(&units);
        match got {
            Err(OrderError::UnknownNeed { unit, need }) => {
                assert_eq!(unit, 0);
                assert_eq!(need_slot(&need), b"ghost");
            }
            other => panic!("期望 UnknownNeed{{unit:0,need:\"ghost\"}}，实得 {other:?}"),
        }
    }

    #[test]
    fn order_cycle_is_error() {
        // 判据：A->B->A ⇒ CycleDetected{unit:0}，**不是**死循环、**不是**静默截断。
        // 负样本：把 `if !progressed` 那段与末尾兜底都改成 `return Ok((order, len))`，
        // 这条会拿到 Ok([], 0) —— 红。
        let units = [unit("A", &["B"]), unit("B", &["A"])];
        assert_eq!(dependency_order(&units), Err(OrderError::CycleDetected { unit: 0 }));
    }

    #[test]
    fn order_self_cycle_is_error() {
        // 自环也要咬：`A` 依赖 `A`。它在"未知依赖"查表里是找得到的，只能靠环检测抓。
        let units = [unit("A", &["A"])];
        assert_eq!(dependency_order(&units), Err(OrderError::CycleDetected { unit: 0 }));
    }

    #[test]
    fn order_duplicate_name_is_error() {
        // 判据：同名 ⇒ DuplicateName{a,b}。重名之后"B 依赖 A"指的是哪个 A 无法回答。
        let units = [unit("A", &[]), unit("A", &[])];
        assert_eq!(dependency_order(&units), Err(OrderError::DuplicateName { a: 0, b: 1 }));
    }

    #[test]
    fn order_empty_input_is_empty_order() {
        // 判据：空输入 ⇒ 空顺序，**不是**错误。调用方不该去数 16 个 None。
        match dependency_order(&[]) {
            Ok((_, len)) => assert_eq!(len, 0),
            Err(e) => panic!("空输入不该报错，实得 {e:?}"),
        }
    }

    #[test]
    fn order_is_stable_within_a_layer() {
        // 同一层（互不依赖）按输入序出现：同样的输入永远给同样的输出。
        let units = [unit("x", &[]), unit("y", &[]), unit("z", &[])];
        assert_eq!(names(&units, dependency_order(&units)), ["x", "y", "z"]);
        // 依赖把某个单元往前拽，但同层内部仍按输入序。
        let units = [unit("x", &["z"]), unit("y", &[]), unit("z", &[])];
        assert_eq!(names(&units, dependency_order(&units)), ["y", "z", "x"]);
    }

    #[test]
    fn order_too_many_units_is_error() {
        // 容量是显式的：超过 NEEDS_MAX_MAX 就拒，不截断（截断会静默丢掉单元）。
        let mut units = std::vec::Vec::new();
        let mut i = 0usize;
        while i <= NEEDS_MAX_MAX {
            units.push(unit(&std::format!("u{i}"), &[]));
            i += 1;
        }
        assert_eq!(units.len(), NEEDS_MAX_MAX + 1);
        assert_eq!(dependency_order(&units), Err(OrderError::TooManyUnits));
    }

    #[test]
    fn order_diamond_orders_both_sides_before_root() {
        // 菱形：top 依赖 l/r，l 与 r 都依赖 base ⇒ base 最先，top 最后。
        let units = [unit("top", &["l", "r"]), unit("l", &["base"]), unit("r", &["base"]), unit("base", &[])];
        assert_eq!(names(&units, dependency_order(&units)), ["base", "l", "r", "top"]);
    }

    #[test]
    fn bracket_section_header_still_rejected() {
        // 服务器版文档写 `[budget]` 段头；本格式是扁平 key=value，段头没有 `=` ⇒ NoEquals。
        // 这条把"我们**没有**支持段头"钉成事实，免得下次有人以为它 work。
        assert!(matches!(with("[budget]\nmem_mib=128\n"), Err(ParseErr::NoEquals)));
    }

    // ---------------------------------------------------------------- ADR-391：预算闸

    use crate::{admit, Budget, OverBudget, Usage};

    /// **B1：未声明预算 ⇒ 永不放行拒绝。**
    ///
    /// 0 是「没写这个键」，不是「零预算」。把 0 当零预算会让**所有**没写预算的服务
    /// 都起不来 —— 那是灾难级的语义反转。
    #[test]
    fn b1_unlimited_always_admits() {
        let none = Budget { mem_mib: 0, cpu_pct: 0 };
        assert!(none.is_unlimited());
        // 无论用量多大都放行
        assert_eq!(admit(&none, &Usage { mem_mib: 0, cpu_pct: 0 }), Ok(()));
        assert_eq!(admit(&none, &Usage { mem_mib: 99999, cpu_pct: 100 }), Ok(()));
    }

    /// **B2：内存超限 ⇒ `Mem`。**
    #[test]
    fn b2_mem_over() {
        let b = Budget { mem_mib: 128, cpu_pct: 0 };
        assert_eq!(admit(&b, &Usage { mem_mib: 129, cpu_pct: 0 }), Err(OverBudget::Mem));
    }

    /// **B3：CPU 超限 ⇒ `Cpu`。**
    #[test]
    fn b3_cpu_over() {
        let b = Budget { mem_mib: 0, cpu_pct: 50 };
        assert_eq!(admit(&b, &Usage { mem_mib: 0, cpu_pct: 51 }), Err(OverBudget::Cpu));
    }

    /// **B4：两项都超 ⇒ 报内存（顺序固定）。**
    #[test]
    fn b4_both_over_reports_mem() {
        let b = Budget { mem_mib: 128, cpu_pct: 50 };
        assert_eq!(
            admit(&b, &Usage { mem_mib: 200, cpu_pct: 90 }),
            Err(OverBudget::Mem),
            "两项都超时必须报内存（顺序固定，便于排错）"
        );
    }

    /// **B5：正好等于上限 ⇒ 放行（`<=` 不是 `<`）。**
    #[test]
    fn b5_exact_limit_admits() {
        let b = Budget { mem_mib: 128, cpu_pct: 50 };
        assert_eq!(admit(&b, &Usage { mem_mib: 128, cpu_pct: 50 }), Ok(()), "正好等于必须放行");
        // 差一 MiB 也放行
        assert_eq!(admit(&b, &Usage { mem_mib: 127, cpu_pct: 49 }), Ok(()));
        // 超一 MiB 拒绝
        assert_eq!(admit(&b, &Usage { mem_mib: 129, cpu_pct: 50 }), Err(OverBudget::Mem));
    }

    /// **B6：只声明内存 ⇒ 只管内存，CPU 不受限。**
    #[test]
    fn b6_only_mem_declared() {
        let b = Budget { mem_mib: 128, cpu_pct: 0 };
        // CPU 用到 100% 也不该被拦（没声明就不管）
        assert_eq!(admit(&b, &Usage { mem_mib: 100, cpu_pct: 100 }), Ok(()));
        // 但内存超了要拦
        assert_eq!(admit(&b, &Usage { mem_mib: 129, cpu_pct: 0 }), Err(OverBudget::Mem));
    }

    /// 额外：`Budget::of` 从 Unit 取值；`OverBudget::tag` 可读。
    #[test]
    fn extra_budget_of_and_tag() {
        let u = with("mem_mib=256\ncpu_pct=25\n").unwrap();
        let b = Budget::of(&u);
        assert_eq!(b.mem_mib, 256);
        assert_eq!(b.cpu_pct, 25);
        assert!(!b.is_unlimited());
        assert_eq!(OverBudget::Mem.tag(), "内存");
        assert_eq!(OverBudget::Cpu.tag(), "CPU");
    }


    // ---------------------------------------------------------------- ADR-400：定时任务

    use crate::{next_fire, parse_schedule, Schedule, SchedErr, MAX_EVERY_SECS};

    /// **T1：`every 30s` ⇒ 30000，不取整。**
    #[test]
    fn t1_every_is_not_rounded() {
        let s = parse_schedule(b"every 30s").expect("parse");
        assert_eq!(s, Schedule::Every { secs: 30 });
        // 现在 = 01:00:17.500（不是整分），延迟仍是 30000 —— 不取整
        let now = 3_600_000 + 17_500;
        assert_eq!(next_fire(s, now), 30_000, "every 不许对齐到整分");
    }

    /// **T2：`daily 03:15` 在 01:00 ⇒ 当天 03:15。**
    #[test]
    fn t2_daily_today() {
        let s = parse_schedule(b"daily 03:15").expect("parse");
        let now = 3_600_000; // 01:00:00
        let target = 3 * 3_600_000 + 15 * 60_000;
        assert_eq!(next_fire(s, now), target - now);
    }

    /// **T3：`daily 03:15` 在 04:00 ⇒ 次日 03:15。**
    #[test]
    fn t3_daily_tomorrow() {
        let s = parse_schedule(b"daily 03:15").expect("parse");
        let now = 4 * 3_600_000; // 04:00:00
        let target = 3 * 3_600_000 + 15 * 60_000;
        let day = 86_400_000u64;
        assert_eq!(next_fire(s, now), day - now + target);
    }

    /// **T4：恰好等于触发时刻 ⇒ 次日（不是 0）。**
    ///
    /// 返回 0 会让调用方**立刻**触发一次，而那一刻该触发的是已经到点的这次，
    /// 不该由 `next_fire` 再报一次。
    #[test]
    fn t4_exact_moment_is_tomorrow() {
        let s = parse_schedule(b"daily 03:15").expect("parse");
        let now = 3 * 3_600_000 + 15 * 60_000; // 恰好 03:15:00
        assert_eq!(next_fire(s, now), 86_400_000, "恰好等于时必须算明天，不是 0");
    }

    /// **T5：`daily 23:59` 在 23:59 ⇒ 次日 23:59（跨日不溢出）。**
    #[test]
    fn t5_daily_day_wrap() {
        let s = parse_schedule(b"daily 23:59").expect("parse");
        let target = 23 * 3_600_000 + 59 * 60_000;
        let now = target; // 恰好 23:59
        assert_eq!(next_fire(s, now), 86_400_000, "跨日必须是一整天，不是 0 或负数");
    }

    /// **T6：`every 0s` 拒绝**（0 间隔会忙等）。
    #[test]
    fn t6_every_zero_rejected() {
        assert_eq!(parse_schedule(b"every 0s"), Err(SchedErr::BadEvery));
        assert_eq!(parse_schedule(b"every 0"), Err(SchedErr::BadEvery));
        // 超过一天的也拒绝（不是夹断）
        let over = format!("every {}s", MAX_EVERY_SECS + 1);
        assert_eq!(parse_schedule(over.as_bytes()), Err(SchedErr::BadEvery));
        // 边界：正好一天可以
        let exact = format!("every {}s", MAX_EVERY_SECS);
        assert!(parse_schedule(exact.as_bytes()).is_ok(), "正好一天必须允许");
    }

    /// **T7：`daily 24:00` / `daily 3:60` 拒绝**（不是夹到边界）。
    #[test]
    fn t7_daily_out_of_range_rejected() {
        assert_eq!(parse_schedule(b"daily 24:00"), Err(SchedErr::BadDaily));
        assert_eq!(parse_schedule(b"daily 3:60"), Err(SchedErr::BadDaily));
        // 边界：23:59 与 00:00 都可以
        assert!(parse_schedule(b"daily 23:59").is_ok());
        assert!(parse_schedule(b"daily 00:00").is_ok());
        // 缺冒号
        assert_eq!(parse_schedule(b"daily 0315"), Err(SchedErr::BadDaily));
    }

    /// 额外：非两种形式一律拒绝（不给第三种语法留口子）。
    #[test]
    fn extra_unknown_kind_rejected() {
        assert_eq!(parse_schedule(b"cron * * * *"), Err(SchedErr::BadKind));
        assert_eq!(parse_schedule(b""), Err(SchedErr::BadKind));
        assert_eq!(parse_schedule(b"hourly"), Err(SchedErr::BadKind));
    }


    // ---------------------------------------------------------------- ADR-404：结构化日志

    use crate::{encode_json_line, Level, LogErr, Record};

    fn rec() -> Record<'static> {
        Record {
            ts: "2026-12-05T12:00:00Z",
            source: "sshd",
            level: Level::Info,
            event: "login_success",
            user: None,
            remote_fingerprint: None,
        }
    }

    /// **J1：基本记录编码成合法 JSON（含 5 个字段、`\n` 结尾）。**
    #[test]
    fn j1_basic_shape() {
        let mut buf = [0u8; 512];
        let n = encode_json_line(&rec(), &mut buf).expect("encode");
        let s = core::str::from_utf8(&buf[..n]).expect("utf8");
        assert_eq!(
            s,
            "{\"ts\":\"2026-12-05T12:00:00Z\",\"source\":\"sshd\",\"level\":\"info\",\"event\":\"login_success\"}\n"
        );
        assert!(s.ends_with('\n'), "必须换行结尾");
        // 恰好一个换行（J3 的一半）
        assert_eq!(s.matches('\n').count(), 1, "一条记录只能有一个换行");
    }

    /// **J2：字符串转义。**
    #[test]
    fn j2_escaping() {
        let r = Record {
            ts: "t",
            source: "a\"b",
            level: Level::Warn,
            event: "back\\slash",
            user: None,
            remote_fingerprint: None,
        };
        let mut buf = [0u8; 512];
        let n = encode_json_line(&r, &mut buf).expect("encode");
        let s = core::str::from_utf8(&buf[..n]).expect("utf8");
        assert!(s.contains("\"a\\\"b\""), "引号必须转义: {}", s);
        assert!(s.contains("\"back\\\\slash\""), "反斜杠必须转义: {}", s);
    }

    /// **J3：不许输出裸换行**（一条记录必须是一行）。
    #[test]
    fn j3_no_raw_newline() {
        let r = Record {
            ts: "t",
            source: "line1\nline2",
            level: Level::Error,
            event: "tab\there",
            user: None,
            remote_fingerprint: None,
        };
        let mut buf = [0u8; 512];
        let n = encode_json_line(&r, &mut buf).expect("encode");
        let s = core::str::from_utf8(&buf[..n]).expect("utf8");
        assert_eq!(s.matches('\n').count(), 1, "内嵌换行必须转义成 \\n");
        assert!(s.contains("line1\\nline2"), "换行必须转义: {}", s);
        assert!(s.contains("tab\\there"), "制表符必须转义: {}", s);
    }

    /// **J4：缓冲不够 ⇒ `NoSpace`，不截断。**
    #[test]
    fn j4_nospace_not_truncate() {
        let mut small = [0u8; 10];
        assert_eq!(encode_json_line(&rec(), &mut small), Err(LogErr::NoSpace));
        // 边界：正好够的长度可以
        let mut exact = [0u8; 512];
        let n = encode_json_line(&rec(), &mut exact).expect("encode");
        let mut tight = [0u8; 512];
        let m = encode_json_line(&rec(), &mut tight[..n]).expect("exact fit");
        assert_eq!(n, m, "正好够时必须成功");
    }

    /// **J5：可选字段 `None` ⇒ 省略该键（不是 `null`）。**
    #[test]
    fn j5_optional_omitted() {
        let mut with = rec();
        with.user = Some("admin");
        with.remote_fingerprint = Some("SHA256:abc");
        let mut buf = [0u8; 512];
        let n = encode_json_line(&with, &mut buf).expect("encode");
        let s = core::str::from_utf8(&buf[..n]).expect("utf8");
        assert!(s.contains("\"user\":\"admin\""), "有值时必须有键: {}", s);
        assert!(s.contains("\"remote_fingerprint\":\"SHA256:abc\""), "{}", s);
        assert!(!s.contains("null"), "不许出现 null: {}", s);

        // None 时键不存在
        let mut buf2 = [0u8; 512];
        let n2 = encode_json_line(&rec(), &mut buf2).expect("encode");
        let s2 = core::str::from_utf8(&buf2[..n2]).expect("utf8");
        assert!(!s2.contains("user"), "None 时不许有 user 键: {}", s2);
        assert!(!s2.contains("remote_fingerprint"), "None 时不许有该键: {}", s2);
    }

    /// **J6：`level` 只有 4 个合法值。**
    #[test]
    fn j6_level_vocabulary() {
        assert_eq!(Level::Debug.tag(), "debug");
        assert_eq!(Level::Info.tag(), "info");
        assert_eq!(Level::Warn.tag(), "warn");
        assert_eq!(Level::Error.tag(), "error");
        // 四个互不相同
        let all = [Level::Debug.tag(), Level::Info.tag(), Level::Warn.tag(), Level::Error.tag()];
        for i in 0..all.len() {
            for j in 0..all.len() {
                if i != j {
                    assert_ne!(all[i], all[j], "级别字面不许重复");
                }
            }
        }
    }


    // ---------------------------------------------------------------- ADR-405：套接字激活

    use crate::{parse_activation, should_start, Activation};

    /// **A1：未声明 ⇒ `Always`（默认行为不变）。**
    ///
    /// 这条防的是「默认值悄悄变成按需」—— 那会让所有现有服务突然都要等连接，
    /// **整机服务全停**。
    #[test]
    fn a1_default_is_always() {
        // 「没写这个键」在调用方那里是 `unwrap_or(Always)`；本层证的是那个默认值本身
        let dflt = Activation::Always;
        assert_eq!(dflt, Activation::Always);
        // 默认值下，无连接也必须启动
        assert!(should_start(dflt, 0), "默认必须常驻，不许静默变成按需");
    }

    /// **A2：`Always` 无论有没有连接都启动。**
    ///
    /// 最容易被写成 `pending > 0 || always` —— 那样 `Always` 在无连接时不启动。
    #[test]
    fn a2_always_ignores_pending() {
        assert!(should_start(Activation::Always, 0), "无连接也必须启动");
        assert!(should_start(Activation::Always, 1));
        assert!(should_start(Activation::Always, 100));
    }

    /// **A3：`OnConnect` 无连接 ⇒ 不启动。**
    #[test]
    fn a3_on_connect_idle() {
        assert!(!should_start(Activation::OnConnect, 0), "无连接不许启动");
    }

    /// **A4：`OnConnect` 有连接 ⇒ 启动。**
    #[test]
    fn a4_on_connect_pending() {
        assert!(should_start(Activation::OnConnect, 1), "有连接必须启动");
        assert!(should_start(Activation::OnConnect, 42));
    }

    /// **A5：非法值 ⇒ 拒绝（不是退回默认）。**
    ///
    /// 退回默认会让「写错了字」变成「这个服务常驻」—— 攻击面不减反增，
    /// 而写的人以为自己已经按需了。
    #[test]
    fn a5_bad_value_rejected() {
        assert_eq!(parse_activation(b"always"), Ok(Activation::Always));
        assert_eq!(parse_activation(b"on-connect"), Ok(Activation::OnConnect));
        // 拼错、大小写、空值都必须拒绝
        assert!(parse_activation(b"onconnect").is_err(), "缺连字符必须拒绝");
        assert!(parse_activation(b"Always").is_err(), "大小写敏感");
        assert!(parse_activation(b"").is_err(), "空值必须拒绝");
        assert!(parse_activation(b"auto").is_err(), "未知值必须拒绝");
    }


    // ---------------------------------------------------------------- ADR-409：只读文件 mmap 计划

    use crate::{plan_ro_mmap, MmapErr, MmapPlan, PAGE_BYTES};

    /// **P1：对齐的区间 ⇒ 1 页、`head_skip=0`。**
    #[test]
    fn p1_aligned_single_page() {
        let p = plan_ro_mmap(4096, 0, 4096).expect("plan");
        assert_eq!(p.page_count, 1, "一页就够");
        assert_eq!(p.head_skip, 0, "对齐时首页不跳");
        assert_eq!(p.file_bytes, 4096);
    }

    /// **P2：不对齐的 offset ⇒ `head_skip` 必须是 `offset % PAGE`，且页数算上错位。**
    ///
    /// 少了 `head_skip`，读回来的第一页会多出 `offset` 个字节的错位。
    #[test]
    fn p2_unaligned_offset_records_head_skip() {
        let p = plan_ro_mmap(100_000, 100, 100).expect("plan");
        assert_eq!(p.head_skip, 100, "首页要跳过 100 字节");
        // 100 跳过 + 100 要读 = 200 字节 ⇒ 1 页
        assert_eq!(p.page_count, 1, "200 字节仍在 1 页内");

        // 跨页的不对齐：offset=4000, len=200 ⇒ 4000+200=4200 > 4096 ⇒ 2 页
        let q = plan_ro_mmap(100_000, 4000, 200).expect("plan");
        assert_eq!(q.head_skip, 4000);
        assert_eq!(q.page_count, 2, "4000 跳过 + 200 要读 = 4200 ⇒ 2 页");
    }

    /// **P3：`len == 0` ⇒ `Zero`（不许当成「映射到文件尾」）。**
    #[test]
    fn p3_zero_len_rejected() {
        assert_eq!(plan_ro_mmap(4096, 0, 0), Err(MmapErr::Zero));
        assert_eq!(plan_ro_mmap(0, 0, 0), Err(MmapErr::Zero));
    }

    /// **P4：越过文件尾 ⇒ `BeyondEof`（不许静默截断）。**
    #[test]
    fn p4_beyond_eof_rejected() {
        assert_eq!(plan_ro_mmap(1000, 0, 1001), Err(MmapErr::BeyondEof));
        assert_eq!(plan_ro_mmap(1000, 500, 501), Err(MmapErr::BeyondEof));
        assert_eq!(plan_ro_mmap(1000, 1000, 1), Err(MmapErr::BeyondEof));
    }

    /// **P5：溢出 ⇒ `Overflow`（不许 `saturating`）。**
    #[test]
    fn p5_overflow_rejected() {
        assert_eq!(plan_ro_mmap(u64::MAX, u64::MAX, 2), Err(MmapErr::Overflow));
        assert_eq!(plan_ro_mmap(u64::MAX, 1, u64::MAX), Err(MmapErr::Overflow));
    }

    /// **P6：正好到文件尾 ⇒ 合法。**
    ///
    /// **P4 与 P6 是一对**：差一个字节，两条判据同时失效。
    #[test]
    fn p6_exact_eof_ok() {
        let p = plan_ro_mmap(4096, 0, 4096).expect("正好到尾部必须合法");
        assert_eq!(p.page_count, 1);
        let q = plan_ro_mmap(1000, 0, 1000).expect("正好到尾部必须合法");
        assert_eq!(q.page_count, 1);
        let r = plan_ro_mmap(1000, 999, 1).expect("最后一字节必须合法");
        assert_eq!(r.head_skip, 999);
        assert_eq!(r.page_count, 1);
    }

}
