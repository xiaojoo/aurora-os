//! Shell 的历史游标逻辑（ADR-369）。
//!
//! ## 为什么单独一个 crate
//!
//! `user/shell` 是 `no_std` 二进制，**永远不进宿主测试**（`cargo test -p aurora-user-shell`
//! 会因 `duplicate lang item panic_impl` 失败，那是设计如此）。
//! 所以历史的判据如果写在 shell 里，就只能靠「起 QEMU 读串口」——成本高、负样本做不细。
//!
//! 本 crate 只装**纯逻辑**：环形缓冲 + 游标。没有 I/O、没有分配、没有全局状态。
//! 于是 8 条判据在宿主上毫秒级跑完，负样本可以随便做。
//!
//! ## 不装什么
//!
//! - **不装**「读串口字节」「判断上箭头还是下箭头」——那是 I/O，要真键盘，属产品档；
//! - **不装**「重绘屏幕」——那要帧缓冲；
//! - **不装**持久化——那要文件系统（服务器线 WP-5）。
//!
//! 这条线划在这里，是因为判据要证的是「游标与内容一致」，那是纯函数的事。

#![no_std]
#![forbid(unsafe_code)]

/// 历史最多记几条。
///
/// 理由：Shell 的历史是**会话内**的，不是持久化的。32 条覆盖一次典型交互，
/// 且 `32 × 128 B = 4 KiB` 在用户态栈上可接受。
pub const HISTORY_CAP: usize = 32;

/// 单行最多几个字节。
///
/// 超过**截断而不是丢弃** —— 「按上箭头看到被截断的行」比「按上箭头什么都没有」
/// 更容易发现问题。
pub const HISTORY_LINE: usize = 128;

/// 一条历史记录：定长字节缓冲 + 实际长度。
#[derive(Clone, Copy)]
struct Entry {
    buf: [u8; HISTORY_LINE],
    len: u8,
}

impl Entry {
    const EMPTY: Self = Self { buf: [0u8; HISTORY_LINE], len: 0 };

    fn set(&mut self, s: &str) {
        let bytes = s.as_bytes();
        let n = if bytes.len() > HISTORY_LINE { HISTORY_LINE } else { bytes.len() };
        let mut i = 0usize;
        while i < n {
            if let (Some(dst), Some(&src)) = (self.buf.get_mut(i), bytes.get(i)) {
                *dst = src;
            }
            i += 1;
        }
        self.len = n as u8;
    }

    /// 把这条记录拷进调用方的缓冲，返回拷了几个字节。
    ///
    /// **为什么不返回 `&str`**：整个镜像在 4 GiB 之上（`USER_VA_BASE = 0x100000000`），
    /// 而 `R_X86_64_32S` 只能寻址 ±2 GiB。任何「取某个静态/匿名常量的绝对地址」
    /// 都会变成 32S 重定位直接撑爆（ADR-357 教训②③，本轮实测了三次）。
    ///
    /// 拷贝到调用方缓冲就**不需要任何绝对地址** —— 这是 `no_std` 里避开这类问题的
    /// 通用做法，也让本 crate 不依赖链接布局。
    fn copy_to(&self, out: &mut [u8]) -> usize {
        let n = if (self.len as usize) < out.len() { self.len as usize } else { out.len() };
        let mut i = 0usize;
        while i < n {
            if let (Some(dst), Some(&src)) = (out.get_mut(i), self.buf.get(i)) {
                *dst = src;
            }
            i += 1;
        }
        n
    }
}

/// 历史环形缓冲 + 游标。
///
/// ## 游标语义
///
/// - `0` = **编辑态**（用户正在敲的那一行，不是历史里的任何一条）；
/// - `1..=len` = 倒数第几条（`1` 是最新一条）。
///
/// 这个编号与「上箭头按几次」一致：按一次 `1`，再按一次 `2`。
pub struct History {
    entries: [Entry; HISTORY_CAP],
    /// 已有条数（`<= HISTORY_CAP`）。
    len: usize,
    /// 写指针（下一条写到哪）。
    head: usize,
    /// 游标，见类型文档。
    cursor: usize,
}

impl History {
    /// 建一个空历史。
    pub const fn new() -> Self {
        Self { entries: [Entry::EMPTY; HISTORY_CAP], len: 0, head: 0, cursor: 0 }
    }

    /// 已有条数。
    pub fn len(&self) -> usize {
        self.len
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 当前游标（`0` = 编辑态）。
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// 记一条命令。**空行不入、与上一条相同不入、游标归零。**
    ///
    /// 返回 `true` 表示真的记进去了。
    pub fn push(&mut self, line: &str) -> bool {
        // 提交任何一行（哪怕空行）都把游标归零：用户已经不在翻历史了。
        self.cursor = 0;
        if line.is_empty() {
            return false;
        }
        // 去重：与最新一条相同就不记。
        if self.len > 0 {
            // 去重要比内容：把最新一条拷出来再比（不能拿 `&str`，见 `copy_to` 的注释）。
            let mut buf = [0u8; HISTORY_LINE];
            if let Some(n) = self.at_from_newest(1, &mut buf) {
                if let (Some(latest), Ok(text)) = (buf.get(..n), core::str::from_utf8(&buf[..n])) {
                    let _ = latest;
                    if text == line {
                        return false;
                    }
                }
            }
        }
        if let Some(slot) = self.entries.get_mut(self.head) {
            slot.set(line);
        }
        self.head = (self.head + 1) % HISTORY_CAP;
        if self.len < HISTORY_CAP {
            self.len += 1;
        }
        true
    }

    /// 上箭头：游标向旧的方向走一格，返回该位置的文本。到头**不动**。
    pub fn up(&mut self, out: &mut [u8]) -> Option<usize> {
        if self.len == 0 {
            return None;
        }
        // 到头就停：`cursor == len` 时再按不动（返回最旧那条）。
        if self.cursor < self.len {
            self.cursor += 1;
        }
        self.current(out)
    }

    /// 下箭头：游标向新的方向走一格，返回该位置的文本。
    ///
    /// 走到 `0` 时返回 `None`（**编辑态没有文本**，调用方应该显示空行）。
    pub fn down(&mut self, out: &mut [u8]) -> Option<usize> {
        if self.cursor > 0 {
            self.cursor -= 1;
        }
        self.current(out)
    }

    /// 当前游标位置的文本。`0` 时返回 `None`。
    pub fn current(&self, out: &mut [u8]) -> Option<usize> {
        if self.cursor == 0 {
            return None;
        }
        self.at_from_newest(self.cursor, out)
    }

    /// 游标归零（回到编辑态）。
    pub fn reset(&mut self) {
        self.cursor = 0;
    }

    /// 从最新往旧数第 `n` 条（`n` 从 1 开始）。
    fn at_from_newest(&self, n: usize, out: &mut [u8]) -> Option<usize> {
        if n == 0 || n > self.len {
            return None;
        }
        // `head` 指向"下一条要写的格子"，所以最新一条在 `head - 1`。
        let idx = (self.head + HISTORY_CAP - n) % HISTORY_CAP;
        // **不用 `.map(...)`**：闭包会被降成匿名 `.rodata` 里的函数指针表，
        // 那条路又是 32S（本轮实测）。用 if。
        if let Some(e) = self.entries.get(idx) {
            return Some(e.copy_to(out));
        }
        None
    }
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

/// 转义序列解析器的状态。
///
/// 上/下箭头在终端里是 **三字节** 序列：`ESC [ A`（上）与 `ESC [ B`（下）。
/// 逐字节读的输入循环必须跨调用记住"我现在在序列的第几个字节"。
///
/// ## 为什么单独做成类型
///
/// 它是纯状态机 —— 没有 I/O。放进 shell-core 就能在宿主上把每条分支都测到，
/// 包括「收到半个序列就断了」这种在真键盘上很难复现的情形。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscState {
    /// 普通状态，下一个字节按字面处理。
    Idle,
    /// 刚收到 `ESC`，等 `[`。
    SawEsc,
    /// 收到 `ESC [`，等方向字节。
    SawBracket,
}

/// 一个字节喂进解析器之后的结论。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscEvent {
    /// 不是转义序列的一部分 —— 调用方按字面处理这个字节。
    Literal,
    /// 上箭头。
    Up,
    /// 下箭头。
    Down,
    /// 是序列的一部分但还没收完，调用方**什么都不做**。
    Pending,
    /// 序列不完整或不是我们认识的方向键（比如 `ESC [ C` 右箭头）。
    /// 调用方**丢掉整段**，不把 `[` 或 `C` 当字面字符打进命令行。
    Discard,
}

/// 转义序列状态机。
#[derive(Clone, Copy, Debug)]
pub struct EscParser {
    state: EscState,
}

impl EscParser {
    /// 新建。
    pub const fn new() -> Self {
        Self { state: EscState::Idle }
    }

    /// 当前状态（判据用）。
    pub fn state(&self) -> EscState {
        self.state
    }

    /// 喂一个字节。
    ///
    /// **关键约定**：返回 `Discard` 之后状态一定回到 `Idle` —— 一个坏序列只丢一次，
    /// 不会把后面的正常输入也吞掉。
    pub fn feed(&mut self, b: u8) -> EscEvent {
        match self.state {
            EscState::Idle => {
                if b == 0x1b {
                    self.state = EscState::SawEsc;
                    EscEvent::Pending
                } else {
                    EscEvent::Literal
                }
            }
            EscState::SawEsc => {
                if b == b'[' {
                    self.state = EscState::SawBracket;
                    EscEvent::Pending
                } else {
                    // `ESC` 后面不是 `[`：不是我们认识的序列，整段丢掉。
                    self.state = EscState::Idle;
                    EscEvent::Discard
                }
            }
            EscState::SawBracket => {
                self.state = EscState::Idle;
                match b {
                    b'A' => EscEvent::Up,
                    b'B' => EscEvent::Down,
                    // 右箭头、Delete 等：认识是序列，但不处理 ⇒ Discard。
                    _ => EscEvent::Discard,
                }
            }
        }
    }
}

impl Default for EscParser {
    fn default() -> Self {
        Self::new()
    }
}

/// ADR-789：Ctrl+L（form feed，`0x0C`）是交互 shell 的清屏键。
///
/// 纯判定放在这里，shell 读行循环与宿主用例共用同一个函数；
/// 变异把 `0x0C` 改成别的字节，宿主用例当场红。
pub fn is_ctrl_l(b: u8) -> bool {
    b == 0x0C
}

/// ADR-790：ABI 特性位里的只读根挂载（与内核 `F_FS_OPEN` 同位）。
pub const ABI_F_FS_OPEN: u64 = 512;
/// ADR-790：ABI 特性位里的可写 `/w` 挂载（与内核 `F_FS_WRITE_ROOT` 同位）。
pub const ABI_F_FS_WRITE_ROOT: u64 = 2048;

/// ADR-790：这份构建是否编进了只读文件 API / 根挂载。
///
/// 只看低 16 位特性位；高位的 ABI 主次版本号不参与判断。
pub fn abi_has_fs_root(abi_word: u64) -> bool {
    (abi_word & 0xffff) & ABI_F_FS_OPEN != 0
}

/// ADR-790：这份构建是否声明了可写 `/w` 挂载。
///
/// `/w` 声明存在只证编译期有 fs-rw；数据盘在不在由调用方实际 open 探测，
/// 两者不能混成一个结论。
pub fn abi_has_fs_write_root(abi_word: u64) -> bool {
    (abi_word & 0xffff) & ABI_F_FS_WRITE_ROOT != 0
}

/// ADR-791：35 号 `SYS_NET_INFO` 读数块长度。
pub const NET_INFO_BYTES: usize = 44;

/// ADR-791：`ip lease` 的租约来源分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetLeaseKind {
    /// 没有可用地址（全 0）。
    None,
    /// 非 DHCP 的固定配置（例如 virtio-net 路径的编译期配置）。
    Static,
    /// DHCP 租约（至少服务器或租约时长之一非 0）。
    Dhcp,
}

/// ADR-791：从 35 号读数块解出的只读租约视图。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetLeaseView {
    pub kind: NetLeaseKind,
    pub ip: [u8; 4],
    pub gateway: [u8; 4],
    pub dns: [u8; 4],
    pub server: [u8; 4],
    pub lease_secs: u32,
    pub age_secs: u32,
    pub left_secs: u32,
}

/// ADR-791：解析 44 字节 `SYS_NET_INFO` 块的尾部租约字段。
///
/// 块短于 44 字节或字段不自洽时返回 `None`，不拿零值冒充。
pub fn decode_net_lease(blk: &[u8]) -> Option<NetLeaseView> {
    let b = blk.get(..NET_INFO_BYTES)?;
    let mut ip = [0u8; 4];
    let mut gateway = [0u8; 4];
    let mut dns = [0u8; 4];
    let mut server = [0u8; 4];
    ip.copy_from_slice(&b[6..10]);
    gateway.copy_from_slice(&b[10..14]);
    dns.copy_from_slice(&b[14..18]);
    server.copy_from_slice(&b[36..40]);
    let lease_secs = u32::from_le_bytes([b[28], b[29], b[30], b[31]]);
    let age_secs = u32::from_le_bytes([b[32], b[33], b[34], b[35]]);
    let kind = if ip == [0; 4] {
        NetLeaseKind::None
    } else if server == [0; 4] && lease_secs == 0 {
        NetLeaseKind::Static
    } else {
        NetLeaseKind::Dhcp
    };
    Some(NetLeaseView {
        kind,
        ip,
        gateway,
        dns,
        server,
        lease_secs,
        age_secs,
        left_secs: lease_secs.saturating_sub(age_secs),
    })
}

/// ADR-794：把目录项类型与 FAT 属性位映射成 Linux `ls -l` 风格的 10 字符模式串。
///
/// 这是**展示映射**，不是 POSIX ACL：FAT 目录项只有只读属性位（attr bit0），
/// 没有属主/属组/执行位。映射规则固定为：
/// - 目录：`d`，可写 `rwx` / 只读 `r-x`，组与其他 `r-x`（x 表示可进入）；
/// - 文件：`-`，可写 `rw-` / 只读 `r--`，组与其他 `r--`（FAT 无执行位语义，恒 `-`）。
///
/// 不读写文件系统、不判断真实权限；只把已读到的 `kind`/`attr` 如实投影给显示层。
pub fn ls_mode(kind: u8, attr: u8, out: &mut [u8; 10]) -> usize {
    let is_dir = kind == 2;
    let read_only = attr & 0x01 != 0;
    out[0] = if is_dir { b'd' } else { b'-' };
    out[1] = b'r';
    out[2] = if read_only { b'-' } else { b'w' };
    out[3] = if is_dir { b'x' } else { b'-' };
    out[4] = b'r';
    out[5] = b'-';
    out[6] = if is_dir { b'x' } else { b'-' };
    out[7] = b'r';
    out[8] = b'-';
    out[9] = if is_dir { b'x' } else { b'-' };
    10
}

/// ADR-794：把 FAT 目录项的 `write_date`/`write_time` 原样格式化成
/// `YYYY-MM-DD HH:MM`（16 字节，返回长度）。
///
/// 两个字段都为 0 表示目录项没有携带时间（或非 FAT 后端），返回 1 写入 `-`，
/// 不编一个纪元时间。这里只做字段解包与补零排版，不做时区换算（FAT 时间本来
/// 就是本地时间语义，内核 VFS 注释与 ADR-107 已写明）。
pub fn fat_datetime(date: u16, time: u16, out: &mut [u8; 16]) -> usize {
    if date == 0 && time == 0 {
        out[0] = b'-';
        return 1;
    }
    let year = 1980u32 + u32::from((date >> 9) & 0x7f);
    let mon = u32::from((date >> 5) & 0x0f);
    let day = u32::from(date & 0x1f);
    let hh = u32::from((time >> 11) & 0x1f);
    let mm = u32::from((time >> 5) & 0x3f);
    put_dec(out, 0, year, 4);
    out[4] = b'-';
    put_dec(out, 5, mon, 2);
    out[7] = b'-';
    put_dec(out, 8, day, 2);
    out[10] = b' ';
    put_dec(out, 11, hh, 2);
    out[13] = b':';
    put_dec(out, 14, mm, 2);
    16
}

fn put_dec(out: &mut [u8; 16], at: usize, value: u32, width: usize) {
    let mut v = value;
    let mut i = width;
    while i > 0 {
        i -= 1;
        if let Some(slot) = out.get_mut(at + i) {
            *slot = b'0' + (v % 10) as u8;
        }
        v /= 10;
    }
}

// ---------------------------------------------------------------- S-D 别名（ADR-390）

/// 最多几个别名。
///
/// 会话内别名不会多；16 × (32 + 96) ≈ 2 KiB，用户态栈可接受。
pub const ALIAS_CAP: usize = 16;

/// 别名名字最长几个字节。
///
/// **超过的拒绝而不是截断**：两个不同的长名字截断后可能相同，那时 `unalias` 会删错。
pub const ALIAS_NAME: usize = 32;

/// 别名展开文本最长几个字节。
pub const ALIAS_VALUE: usize = 96;

/// 别名操作的失败原因。每种各一个名字 —— 「加不上」必须能归因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AliasError {
    /// 名字为空或超长。
    BadName,
    /// 展开文本为空或超长。
    BadValue,
    /// **表满**（不静默丢弃）。
    Full,
    /// `unalias` 时找不到。
    NotFound,
    /// 输出缓冲不够。
    NoSpace,
}

/// 一条别名：定长名字 + 定长展开文本。
#[derive(Clone, Copy)]
struct Alias {
    name: [u8; ALIAS_NAME],
    name_len: u8,
    value: [u8; ALIAS_VALUE],
    value_len: u8,
}

impl Alias {
    const EMPTY: Self = Self {
        name: [0u8; ALIAS_NAME],
        name_len: 0,
        value: [0u8; ALIAS_VALUE],
        value_len: 0,
    };

    fn name(&self) -> &[u8] {
        &self.name[..usize::from(self.name_len)]
    }

    fn value(&self) -> &[u8] {
        &self.value[..usize::from(self.value_len)]
    }
}

/// 别名表。
pub struct Aliases {
    items: [Alias; ALIAS_CAP],
    n: usize,
}

impl Aliases {
    pub const fn new() -> Self {
        Self { items: [Alias::EMPTY; ALIAS_CAP], n: 0 }
    }

    /// 当前有几个别名（判据用）。
    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// 定义一个别名。**同名覆盖**（不是存两条 —— 判据 L7）。
    pub fn define(&mut self, name: &[u8], value: &[u8]) -> Result<(), AliasError> {
        if name.is_empty() || name.len() > ALIAS_NAME {
            return Err(AliasError::BadName);
        }
        if value.is_empty() || value.len() > ALIAS_VALUE {
            return Err(AliasError::BadValue);
        }
        let mut a = Alias::EMPTY;
        a.name[..name.len()].copy_from_slice(name);
        a.name_len = name.len() as u8;
        a.value[..value.len()].copy_from_slice(value);
        a.value_len = value.len() as u8;
        // 同名覆盖。
        if let Some(slot) = self.find(name) {
            self.items[slot] = a;
            return Ok(());
        }
        if self.n == ALIAS_CAP {
            // **表满必须拒绝**，不静默丢（判据 L8）。
            return Err(AliasError::Full);
        }
        self.items[self.n] = a;
        self.n += 1;
        Ok(())
    }

    fn find(&self, name: &[u8]) -> Option<usize> {
        let mut i = 0usize;
        while i < self.n {
            if self.items[i].name() == name {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// 删除一个别名。
    pub fn remove(&mut self, name: &[u8]) -> Result<(), AliasError> {
        let slot = self.find(name).ok_or(AliasError::NotFound)?;
        self.items[slot] = self.items[self.n - 1];
        self.n -= 1;
        Ok(())
    }

    /// **展开一行**（判据 L1/L2/L3/L5 的核心）。
    ///
    /// ## 只展开**行首**
    ///
    /// POSIX 的别名只在**命令位置**展开。全文替换会让 `echo ll` 输出 `ls -l` ——
    /// 那是一个可观察的 bug（判据 L2 咬的就是它）。
    pub fn expand(&self, line: &[u8], out: &mut [u8]) -> Result<usize, AliasError> {
        let head_end = line.iter().position(|&b| b == b' ').unwrap_or(line.len());
        let head = &line[..head_end];
        let rest = &line[head_end..];
        let value = match self.find(head) {
            Some(i) => self.items[i].value(),
            None => {
                if out.len() < line.len() {
                    return Err(AliasError::NoSpace);
                }
                out[..line.len()].copy_from_slice(line);
                return Ok(line.len());
            }
        };
        let need = value.len() + rest.len();
        if out.len() < need {
            return Err(AliasError::NoSpace);
        }
        out[..value.len()].copy_from_slice(value);
        out[value.len()..need].copy_from_slice(rest);
        Ok(need)
    }

    /// 把第 `i` 条写成 `name=value`（供 `alias` 无参列表用）。
    pub fn entry(&self, i: usize, out: &mut [u8]) -> Result<usize, AliasError> {
        if i >= self.n {
            return Err(AliasError::NotFound);
        }
        let a = &self.items[i];
        let need = a.name().len() + 1 + a.value().len();
        if out.len() < need {
            return Err(AliasError::NoSpace);
        }
        out[..a.name().len()].copy_from_slice(a.name());
        out[a.name().len()] = b'=';
        out[a.name().len() + 1..need].copy_from_slice(a.value());
        Ok(need)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 取一条历史，返回长度与内容。
    fn got(h: &mut History, up: bool) -> (usize, [u8; HISTORY_LINE]) {
        let mut buf = [0u8; HISTORY_LINE];
        let n = if up { h.up(&mut buf) } else { h.down(&mut buf) }.unwrap_or(0);
        (n, buf)
    }

    /// 取一条，与期望串比较。
    fn eq(h: &mut History, up: bool, want: &str) -> bool {
        let (n, buf) = got(h, up);
        match buf.get(..n) {
            Some(s) => s == want.as_bytes(),
            None => false,
        }
    }

    /// 取一条，返回长度（用于"应该拿到多少字节"的判据）。
    fn len_of(h: &mut History, up: bool) -> usize {
        got(h, up).0
    }

    /// H1：`push` 三条后 `up()` 依次拿到第 3、2、1 条。
    #[test]
    fn h1_up_walks_backwards() {
        let mut h = History::new();
        h.push("one");
        h.push("two");
        h.push("three");
        assert!(eq(&mut h, true, "three"));
        assert!(eq(&mut h, true, "two"));
        assert!(eq(&mut h, true, "one"));
    }

    /// H2：到头后再 `up()` 停在最旧一条（不越界回绕）。
    #[test]
    fn h2_up_stops_at_oldest() {
        let mut h = History::new();
        h.push("a");
        h.push("b");
        assert!(eq(&mut h, true, "b"));
        assert!(eq(&mut h, true, "a"));
        assert!(eq(&mut h, true, "a"));
        assert!(eq(&mut h, true, "a"));
    }

    /// H3：`down()` 回到 `0` 时拿到 None（编辑态没有文本）。
    #[test]
    fn h3_down_returns_to_edit() {
        let mut h = History::new();
        h.push("x");
        assert!(eq(&mut h, true, "x"));
        let mut buf = [0u8; HISTORY_LINE];
        assert_eq!(h.down(&mut buf), None);
        assert_eq!(h.cursor(), 0);
    }

    /// H4：空行不入历史。
    #[test]
    fn h4_empty_not_pushed() {
        let mut h = History::new();
        assert!(!h.push(""));
        assert!(h.is_empty());
        let mut buf = [0u8; HISTORY_LINE];
        assert_eq!(h.up(&mut buf), None);
    }

    /// H5：与上一条相同不入（去重）。
    #[test]
    fn h5_dedup_consecutive() {
        let mut h = History::new();
        assert!(h.push("ls"));
        assert!(!h.push("ls"));
        assert_eq!(h.len(), 1);
        assert!(h.push("cd"));
        assert!(h.push("ls"));
        assert_eq!(h.len(), 3);
    }

    /// H6：满 `HISTORY_CAP` 后第 `CAP+1` 条覆盖最旧。
    #[test]
    fn h6_wraps_and_overwrites_oldest() {
        let mut h = History::new();
        let mut i = 0usize;
        while i < HISTORY_CAP {
            let mut buf = [0u8; 2];
            buf[0] = b'a' + (i % 26) as u8;
            buf[1] = b'0' + (i / 26) as u8;
            let s = core::str::from_utf8(&buf).unwrap_or("?");
            assert!(h.push(s), "第 {} 条应该记进去", i);
            i += 1;
        }
        assert_eq!(h.len(), HISTORY_CAP);
        assert!(h.push("zzz"));
        assert_eq!(h.len(), HISTORY_CAP);
        assert!(eq(&mut h, true, "zzz"));
        let mut last = "";
        let mut n = 0usize;
        while n < HISTORY_CAP {
            last = if eq(&mut h, true, "a0") { "a0" } else { "" };
            n += 1;
        }
        assert_ne!(last, "a0", "最旧那条应该被覆盖");
    }

    /// H7：超 `HISTORY_LINE` 字节的行被**截断**而不是丢弃。
    #[test]
    fn h7_long_line_truncated_not_dropped() {
        let mut h = History::new();
        let buf = [b'x'; 200];
        let long = core::str::from_utf8(&buf).unwrap_or("");
        assert!(h.push(long), "长行必须被记进去（截断，不是丢弃）");
        let (n, out) = got(&mut h, true);
        assert_eq!(n, HISTORY_LINE, "应该正好截到 HISTORY_LINE 字节");
        assert!(out[..n].iter().all(|&c| c == b'x'));
    }

    /// H8：`reset()` 后 `up()` 拿到最新一条。
    #[test]
    fn h8_reset_returns_to_newest() {
        let mut h = History::new();
        h.push("first");
        h.push("second");
        assert!(eq(&mut h, true, "second"));
        assert!(eq(&mut h, true, "first"));
        h.reset();
        assert!(eq(&mut h, true, "second"));
    }

    /// 补：`push` 会把游标归零。
    #[test]
    fn push_always_resets_cursor() {
        let mut h = History::new();
        h.push("a");
        h.push("b");
        let mut buf = [0u8; HISTORY_LINE];
        let _ = h.up(&mut buf);
        assert_eq!(h.cursor(), 1);
        h.push("c");
        assert_eq!(h.cursor(), 0);
    }

    /// 补：非 ASCII 截断在字符边界中间时不 panic。
    #[test]
    fn multibyte_truncation_is_safe() {
        let mut h = History::new();
        let mut s = [0u8; 132];
        let mut i = 0usize;
        while i < 44 {
            let b = "中".as_bytes();
            s[i * 3] = b[0];
            s[i * 3 + 1] = b[1];
            s[i * 3 + 2] = b[2];
            i += 1;
        }
        let long = core::str::from_utf8(&s).unwrap_or("");
        assert!(h.push(long));
        let (n, out) = got(&mut h, true);
        assert!(n <= HISTORY_LINE);
        // 不应该 panic；拷出来的字节数不超过容量。
        let _ = out;
    }

    /// E1：`ESC [ A` 识别成 Up。
    #[test]
    fn e1_up_sequence() {
        let mut p = EscParser::new();
        assert_eq!(p.feed(0x1b), EscEvent::Pending);
        assert_eq!(p.feed(b'['), EscEvent::Pending);
        assert_eq!(p.feed(b'A'), EscEvent::Up);
        assert_eq!(p.state(), EscState::Idle);
    }

    /// E2：`ESC [ B` 识别成 Down。
    #[test]
    fn e2_down_sequence() {
        let mut p = EscParser::new();
        assert_eq!(p.feed(0x1b), EscEvent::Pending);
        assert_eq!(p.feed(b'['), EscEvent::Pending);
        assert_eq!(p.feed(b'B'), EscEvent::Down);
        assert_eq!(p.state(), EscState::Idle);
    }

    /// E3：普通字节是 Literal。
    #[test]
    fn e3_plain_byte_is_literal() {
        let mut p = EscParser::new();
        assert_eq!(p.feed(b'a'), EscEvent::Literal);
        assert_eq!(p.state(), EscState::Idle);
    }

    /// E4：`ESC` 后不是 `[` ⇒ 整段丢掉且回 Idle。
    #[test]
    fn e4_bad_esc_discards_and_resets() {
        let mut p = EscParser::new();
        assert_eq!(p.feed(0x1b), EscEvent::Pending);
        assert_eq!(p.feed(b'x'), EscEvent::Discard);
        assert_eq!(p.state(), EscState::Idle);
        assert_eq!(p.feed(b'a'), EscEvent::Literal);
    }

    /// E5：右箭头是 Discard。
    #[test]
    fn e5_right_arrow_discards() {
        let mut p = EscParser::new();
        assert_eq!(p.feed(0x1b), EscEvent::Pending);
        assert_eq!(p.feed(b'['), EscEvent::Pending);
        assert_eq!(p.feed(b'C'), EscEvent::Discard);
        assert_eq!(p.state(), EscState::Idle);
    }

    /// E6：半个序列后来普通字节 ⇒ Discard 且回 Idle。
    #[test]
    fn e6_half_sequence_then_literal() {
        let mut p = EscParser::new();
        assert_eq!(p.feed(0x1b), EscEvent::Pending);
        assert_eq!(p.feed(b'['), EscEvent::Pending);
        assert_eq!(p.feed(b'z'), EscEvent::Discard);
        assert_eq!(p.state(), EscState::Idle);
    }

    // ---------------------------------------------------------------- S-D 别名（ADR-390）

    /// L1：定义后行首展开。
    #[test]
    fn l1_head_expands() {
        let mut a = Aliases::new();
        a.define(b"ll", b"ls -l").expect("define");
        let mut out = [0u8; 128];
        let n = a.expand(b"ll", &mut out).expect("expand");
        assert_eq!(&out[..n], b"ls -l");
    }

    /// **L2：只展开行首** —— `echo ll` 不许展开（最容易错的一条）。
    #[test]
    fn l2_only_head_expands() {
        let mut a = Aliases::new();
        a.define(b"ll", b"ls -l").expect("define");
        let mut out = [0u8; 128];
        let n = a.expand(b"echo ll", &mut out).expect("expand");
        assert_eq!(&out[..n], b"echo ll", "行中间的 ll 不许展开");
    }

    /// L3：带参数。
    #[test]
    fn l3_with_args() {
        let mut a = Aliases::new();
        a.define(b"ll", b"ls -l").expect("define");
        let mut out = [0u8; 128];
        let n = a.expand(b"ll /tmp", &mut out).expect("expand");
        assert_eq!(&out[..n], b"ls -l /tmp");
    }

    /// L4：unalias 后不再展开。
    #[test]
    fn l4_remove_stops_expansion() {
        let mut a = Aliases::new();
        a.define(b"ll", b"ls -l").expect("define");
        a.remove(b"ll").expect("remove");
        let mut out = [0u8; 128];
        let n = a.expand(b"ll", &mut out).expect("expand");
        assert_eq!(&out[..n], b"ll", "删了之后必须原样");
    }

    /// L5：未定义的别名原样返回。
    #[test]
    fn l5_unknown_passthrough() {
        let a = Aliases::new();
        let mut out = [0u8; 128];
        let n = a.expand(b"ls -l", &mut out).expect("expand");
        assert_eq!(&out[..n], b"ls -l");
    }

    /// L6：名字/文本超长拒绝（不截断）。
    #[test]
    fn l6_long_rejected() {
        let mut a = Aliases::new();
        let long_name = [b'x'; ALIAS_NAME + 1];
        assert_eq!(a.define(&long_name, b"x"), Err(AliasError::BadName));
        // 边界：正好 ALIAS_NAME 字节可以
        let exact_name = [b'y'; ALIAS_NAME];
        assert_eq!(a.define(&exact_name, b"x"), Ok(()));
        // 展开文本超长拒绝
        let long_val = [b'z'; ALIAS_VALUE + 1];
        assert_eq!(a.define(b"yy", &long_val), Err(AliasError::BadValue));
    }

    /// L7：同名覆盖（不是存两条）。
    #[test]
    fn l7_same_name_overwrites() {
        let mut a = Aliases::new();
        a.define(b"ll", b"ls -l").expect("1");
        a.define(b"ll", b"ls -la").expect("2");
        assert_eq!(a.len(), 1, "同名必须覆盖，不是两条");
        let mut out = [0u8; 128];
        let n = a.expand(b"ll", &mut out).expect("expand");
        assert_eq!(&out[..n], b"ls -la", "取最后一次定义");
    }

    /// L8：容量满拒绝（不静默丢弃）；但覆盖已有名字不受影响。
    #[test]
    fn l8_full_rejected() {
        let mut a = Aliases::new();
        let mut i = 0usize;
        while i < ALIAS_CAP {
            // 造 ALIAS_CAP 个两字节名字：a0, a1, ...
            let name = [b'a' + (i as u8 % 26), b'0' + (i as u8 / 26)];
            a.define(&name, b"x").expect("define");
            i += 1;
        }
        assert_eq!(a.len(), ALIAS_CAP);
        assert_eq!(a.define(b"zzz", b"y"), Err(AliasError::Full), "满表必须拒绝");
        // 覆盖不占新槽，所以不该被表满挡住
        assert_eq!(a.define(b"a0", b"new"), Ok(()), "覆盖不该被表满挡住");
    }

    /// 额外：`entry` 列出 `name=value`。
    #[test]
    fn extra_entry_format() {
        let mut a = Aliases::new();
        a.define(b"ll", b"ls -l").expect("define");
        let mut out = [0u8; 128];
        let n = a.entry(0, &mut out).expect("entry");
        assert_eq!(&out[..n], b"ll=ls -l");
    }

    /// ADR-789：Ctrl+L 只认 form feed（0x0C），不把普通字母/回车/控制码当清屏。
    #[test]
    fn ctrl_l_is_form_feed_only() {
        assert!(is_ctrl_l(0x0C));
        assert!(!is_ctrl_l(b'l'));
        assert!(!is_ctrl_l(b'\r'));
        assert!(!is_ctrl_l(0x03));
        assert!(!is_ctrl_l(0x0D));
    }

    /// ADR-790：只读根与可写 /w 必须按低 16 位特性位分开判，主次版本号不参与。
    #[test]
    fn mount_capability_bits_are_independent() {
        assert!(abi_has_fs_root(ABI_F_FS_OPEN));
        assert!(!abi_has_fs_root(0));
        assert!(!abi_has_fs_write_root(ABI_F_FS_OPEN));
        assert!(abi_has_fs_write_root(ABI_F_FS_WRITE_ROOT));
        assert!(!abi_has_fs_root(ABI_F_FS_WRITE_ROOT));
        // 高位版本号（0x0001_0000 / 0x0002_0000）不能被误读成特性位。
        assert!(!abi_has_fs_root(0x0001_0000_0000_0000));
        assert!(abi_has_fs_root(0x0002_0000_0000_0200));
        assert!(!abi_has_fs_write_root(0x0002_0000_0000_0200));
        assert!(abi_has_fs_root(0x0003_0000_0000_0a00));
        assert!(abi_has_fs_write_root(0x0003_0000_0000_0a00));
    }

    #[test]
    fn net_lease_decode_classifies_and_clamps_left() {
        let mut b = [0u8; NET_INFO_BYTES];
        b[6..10].copy_from_slice(&[10, 0, 2, 15]);
        b[10..14].copy_from_slice(&[10, 0, 2, 2]);
        b[14..18].copy_from_slice(&[10, 0, 2, 3]);
        b[28..32].copy_from_slice(&3600u32.to_le_bytes());
        b[32..36].copy_from_slice(&12u32.to_le_bytes());
        b[36..40].copy_from_slice(&[10, 0, 2, 2]);
        let v = decode_net_lease(&b).unwrap();
        assert_eq!(v.kind, NetLeaseKind::Dhcp);
        assert_eq!(v.lease_secs, 3600);
        assert_eq!(v.age_secs, 12);
        assert_eq!(v.left_secs, 3588);
        assert_eq!(v.server, [10, 0, 2, 2]);
        // 短块拒绝；age > lease 时 left 饱和到 0，不借位成大数
        assert!(decode_net_lease(&b[..43]).is_none());
        b[32..36].copy_from_slice(&4000u32.to_le_bytes());
        assert_eq!(decode_net_lease(&b).unwrap().left_secs, 0);
        // 服务器/租约都为 0 ⇒ static；地址全 0 ⇒ none
        b[28..32].copy_from_slice(&0u32.to_le_bytes());
        b[36..40].copy_from_slice(&[0; 4]);
        assert_eq!(decode_net_lease(&b).unwrap().kind, NetLeaseKind::Static);
        b[6..10].copy_from_slice(&[0; 4]);
        assert_eq!(decode_net_lease(&b).unwrap().kind, NetLeaseKind::None);
    }

    /// ADR-794：模式串展示映射（只投影类型与 FAT 只读位，不冒充 POSIX ACL）。
    #[test]
    fn ls_mode_projects_fat_attr() {
        let mut m = [0u8; 10];
        assert_eq!(ls_mode(2, 0x10, &mut m), 10);
        assert_eq!(&m, b"drwxr-xr-x");
        assert_eq!(ls_mode(2, 0x11, &mut m), 10);
        assert_eq!(&m, b"dr-xr-xr-x");
        assert_eq!(ls_mode(1, 0x20, &mut m), 10);
        assert_eq!(&m, b"-rw-r--r--");
        assert_eq!(ls_mode(1, 0x21, &mut m), 10);
        assert_eq!(&m, b"-r--r--r--");
    }

    /// ADR-794：FAT 写回时间按位解包成 `YYYY-MM-DD HH:MM`；零字段只显示 `-`。
    #[test]
    fn fat_datetime_unpacks_fields() {
        let mut out = [0u8; 16];
        // 2026-12-22 09:30
        let date = (46u16 << 9) | (12u16 << 5) | 22;
        let time = (9u16 << 11) | (30u16 << 5);
        assert_eq!(fat_datetime(date, time, &mut out), 16);
        assert_eq!(&out, b"2026-12-22 09:30");
        assert_eq!(fat_datetime(0, 0, &mut out), 1);
        assert_eq!(&out[..1], b"-");
        // 1980-01-01 00:00 是 FAT 的合法零点组合，不能当成“缺失”
        assert_eq!(fat_datetime(1 << 5 | 1, 0, &mut out), 16);
        assert_eq!(&out, b"1980-01-01 00:00");
    }

}
