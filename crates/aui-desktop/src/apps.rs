//! AUI 桌面内置应用的状态机、演示模型与桌面图标排列逻辑。
//!
//! 这一层**不碰像素**（绘制在 `paint.rs`），因此全部逻辑都能在宿主上直接测试。
//! 桌面图标表、大小档位与四种排序方式是 `crates/host-ui/src/desktop.rs` 的
//! no_std / 无堆移植：图标顺序、图标大小、排序语义与宿主原型逐项对账。

use core::cmp::Ordering;

pub mod files;
pub mod monitor;
pub mod photos;
pub mod settings;

pub use files::*;
pub use monitor::*;
pub use photos::*;
pub use settings::*;

// ---------------------------------------------------------------------------
// 桌面图标（对齐 host-ui/src/desktop.rs 的六项与 IconMeta）
// ---------------------------------------------------------------------------

/// 桌面图标个数（与 host-ui `COUNT` 一致）。
pub const ICON_COUNT: usize = 6;

/// 一个桌面图标的（模拟）属性；与 host-ui `IconMeta` 同形。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconMeta {
    /// 图标名（界面显示）。
    pub name: &'static str,
    /// 0 系统项目 / 1 文件夹 / 2 应用 / 3 文件。
    pub kind: u8,
    /// 模拟大小（KB）。
    pub size_kb: u32,
    /// 模拟修改时间序号（越大越新）。
    pub modified: u32,
}

/// 桌面六个图标：此电脑、文档、终端、回收站、项目资料、待办.txt。
pub const ICONS: [IconMeta; ICON_COUNT] = [
    IconMeta {
        name: "此电脑",
        kind: 0,
        size_kb: 0,
        modified: 100,
    },
    IconMeta {
        name: "文档",
        kind: 1,
        size_kb: 4096,
        modified: 90,
    },
    IconMeta {
        name: "终端",
        kind: 2,
        size_kb: 2048,
        modified: 60,
    },
    IconMeta {
        name: "回收站",
        kind: 0,
        size_kb: 128,
        modified: 95,
    },
    IconMeta {
        name: "项目资料",
        kind: 1,
        size_kb: 20480,
        modified: 99,
    },
    IconMeta {
        name: "待办.txt",
        kind: 3,
        size_kb: 2,
        modified: 98,
    },
];

/// 桌面图标大小档位（设置 → 桌面 → 图标大小）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IconSize {
    /// 小（默认，host-ui `IconSize::Small`）。
    #[default]
    Small,
    /// 中（host-ui `Medium`，×1.25）。
    Medium,
    /// 大（host-ui `Large`，×1.5）。
    Large,
}

impl IconSize {
    /// 按设置页顺序（小 / 中 / 大）。
    pub const ALL: [IconSize; 3] = [IconSize::Small, IconSize::Medium, IconSize::Large];

    /// 设置页档位编号：0 小 / 1 中 / 2 大。
    pub const fn index(self) -> u8 {
        match self {
            IconSize::Small => 0,
            IconSize::Medium => 1,
            IconSize::Large => 2,
        }
    }

    /// 由设置页编号还原。
    pub const fn from_index(i: u8) -> IconSize {
        match i {
            1 => IconSize::Medium,
            2 => IconSize::Large,
            _ => IconSize::Small,
        }
    }

    /// 档位名称。
    pub const fn label(self) -> &'static str {
        match self {
            IconSize::Small => "小",
            IconSize::Medium => "中",
            IconSize::Large => "大",
        }
    }

    /// 当前档位的网格单元宽（host-ui 基数 78 × 缩放，向下取整）。
    pub const fn cell_w(self) -> u16 {
        match self {
            IconSize::Small => 78,
            IconSize::Medium => 97, // 78 × 5 / 4
            IconSize::Large => 117, // 78 × 3 / 2
        }
    }

    /// 当前档位的网格单元高（host-ui 基数 92 × 缩放，向下取整）。
    pub const fn cell_h(self) -> u16 {
        match self {
            IconSize::Small => 92,
            IconSize::Medium => 115, // 92 × 5 / 4
            IconSize::Large => 138,  // 92 × 3 / 2
        }
    }

    /// 图标方框边长（host-ui `DesktopIcon`：42px × 缩放，向下取整）。
    pub const fn box_px(self) -> u16 {
        match self {
            IconSize::Small => 42,
            IconSize::Medium => 52,
            IconSize::Large => 63,
        }
    }

    /// 图标方框距格子顶部（host-ui：7px × 缩放，向下取整）。
    pub const fn box_offset_y(self) -> u16 {
        match self {
            IconSize::Small => 7,
            IconSize::Medium => 8,
            IconSize::Large => 10,
        }
    }

    /// 图标文字距格子顶部（host-ui：方框底 + 2px）。
    pub const fn label_y(self) -> u16 {
        self.box_offset_y() + self.box_px() + 2
    }
}

/// 桌面图标排序方式（对应 host-ui `SortKey`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SortKey {
    /// 名称升序。
    #[default]
    Name,
    /// 大小降序（大的在前）。
    Size,
    /// 类型升序（host-ui `kind`）。
    Kind,
    /// 修改时间降序（新的在前）。
    Modified,
}

impl SortKey {
    /// 按设置页顺序（名称 / 大小 / 类型 / 修改时间）。
    pub const ALL: [SortKey; 4] = [
        SortKey::Name,
        SortKey::Size,
        SortKey::Kind,
        SortKey::Modified,
    ];

    /// 设置页编号：0 名称 / 1 大小 / 2 类型 / 3 修改时间。
    pub const fn index(self) -> u8 {
        match self {
            SortKey::Name => 0,
            SortKey::Size => 1,
            SortKey::Kind => 2,
            SortKey::Modified => 3,
        }
    }

    /// 由设置页编号还原。
    pub const fn from_index(i: u8) -> SortKey {
        match i {
            1 => SortKey::Size,
            2 => SortKey::Kind,
            3 => SortKey::Modified,
            _ => SortKey::Name,
        }
    }

    /// 排序方式名称。
    pub const fn label(self) -> &'static str {
        match self {
            SortKey::Name => "名称",
            SortKey::Size => "大小",
            SortKey::Kind => "类型",
            SortKey::Modified => "修改时间",
        }
    }
}

/// host-ui `sort_by` 的排序键比较：名称升序、大小降序、类型升序、修改时间降序。
pub fn cmp_icons(key: SortKey, a: usize, b: usize) -> Ordering {
    let ma = &ICONS[a % ICON_COUNT];
    let mb = &ICONS[b % ICON_COUNT];
    match key {
        SortKey::Name => ma.name.cmp(mb.name),
        SortKey::Size => mb.size_kb.cmp(&ma.size_kb),
        SortKey::Kind => ma.kind.cmp(&mb.kind),
        SortKey::Modified => mb.modified.cmp(&ma.modified),
    }
}

/// 稳定插入排序：输入当前顺序，输出按 `key` 排好的新顺序。
///
/// host-ui 用 `sort_by`（稳定）；这里用稳定插入排序，n=6 足够小且不分配内存。
pub fn sort_order(key: SortKey, order: [u8; ICON_COUNT]) -> [u8; ICON_COUNT] {
    let mut o = order;
    let mut i = 1usize;
    while i < ICON_COUNT {
        let v = o[i];
        let mut j = i;
        while j > 0 && cmp_icons(key, o[j - 1] as usize, v as usize) == Ordering::Greater {
            o[j] = o[j - 1];
            j -= 1;
        }
        o[j] = v;
        i += 1;
    }
    o
}

/// 默认顺序：0..6（与 host-ui 初始 `order` 相同）。
pub const DEFAULT_ORDER: [u8; ICON_COUNT] = [0, 1, 2, 3, 4, 5];

// ---------------------------------------------------------------------------
// 终端（AUI 桌面里的无 UI CLI 控制台）
//
// 本结构只做三件事：**输出流**（内核喂字节 → 滚动区）、**输入行**（键入 /
// 历史 / 编辑键）、**请求队列**（回车后挂起一条 `TermRequest` 给内核取走）。
// 命令语义不在这里：内核桌面循环用真实文件系统 / PCI / 网络数据执行，文案与
// 无 UI 的 `user/shell` 对齐（ADR-820）。
// ---------------------------------------------------------------------------

/// 终端同时打开的 tab 上限。受 64 KiB 启动栈约束：`Desktop` 只能放下 4 份紧凑
/// `TermState`（每份约 0.8 KiB，栈预算见 ADR-821）。
pub const TERM_TABS: usize = 4;
/// 每个 tab 回滚区字节容量（满了先丢最旧的行；4×TERM_BUF 是栈预算的硬上限）。
pub const TERM_BUF: usize = 640;
/// 单条逻辑行最大字节数（超过就强制折行）。
pub const TERM_LINE_BYTES: usize = 160;
/// 输入行最大字节数（紧凑布局下的上限，保持无 UI shell 的行编辑语义）。
pub const TERM_INPUT_MAX: usize = 96;
/// 历史命令条数（所有 tab 共享一份）。
pub const TERM_HISTORY: usize = 3;
/// 单条历史命令最大字节数。
pub const TERM_HIST_BYTES: usize = 96;
/// 当前目录最大字节数（`/` 开头的绝对路径，最长 `TERM_CWD_MAX - 1` 字节）。
pub const TERM_CWD_MAX: usize = 44;
/// 提示符缓冲上限（`aurora@os:<cwd>$ `）。
pub const TERM_PROMPT_MAX: usize = 64;

/// 终端向内核发出的待执行命令。回车时入队，内核桌面循环 `take_term_request`
/// 取走后执行并把输出经 `term_output` 喂回滚动区。
#[derive(Clone, Copy)]
pub struct TermRequest {
    cmd: [u8; TERM_INPUT_MAX],
    cmd_len: u8,
    cwd: [u8; TERM_CWD_MAX],
    cwd_len: u8,
}

impl TermRequest {
    /// 空请求（`command()` 为空串，`cwd()` 为根）。
    pub const EMPTY: Self = Self {
        cmd: [0; TERM_INPUT_MAX],
        cmd_len: 0,
        cwd: [0; TERM_CWD_MAX],
        cwd_len: 0,
    };

    /// 命令行原文（键入的字节，未做任何解析）。
    pub fn command(&self) -> &str {
        core::str::from_utf8(&self.cmd[..self.cmd_len as usize]).unwrap_or("")
    }

    /// 发起命令时的当前目录（绝对路径，根为 `/`）。
    pub fn cwd(&self) -> &str {
        if self.cwd_len == 0 {
            "/"
        } else {
            core::str::from_utf8(&self.cwd[..self.cwd_len as usize]).unwrap_or("/")
        }
    }
}

/// 编辑器内嵌 CLI 的回滚区容量（比系统终端更紧凑，给 64 KiB 启动栈留余量）。
pub const ED_CLI_BUF: usize = 256;
/// 单条逻辑行最大字节数（超过就丢最旧行；面板横向裁切显示）。
pub const ED_CLI_LINE_BYTES: usize = 80;
/// 内嵌 CLI 输入行上限。
pub const ED_CLI_INPUT_MAX: usize = 48;
/// 内嵌 CLI 记住的上一条命令长度上限（同时临时存放待交准的命令）。
pub const ED_CLI_HIST_BYTES: usize = 48;

/// 编辑器自己的 CLI 会话状态：独立于系统终端 `TermTabs`，只保留紧凑的回滚区、
/// 单行输入、当前目录、上一条命令和一条待内核取走的请求。它不复用任何系统
/// 终端窗口或渲染路径（ADR-814 续作）。
pub struct EditorCli {
    buf: [u8; ED_CLI_BUF],
    buf_len: u16,
    input: [u8; ED_CLI_INPUT_MAX],
    in_len: u8,
    cwd: [u8; TERM_CWD_MAX],
    cwd_len: u8,
    hist: [u8; ED_CLI_HIST_BYTES],
    hist_len: u8,
    /// 命令已写入 hist 且尚未被内核取走。
    pending: bool,
}

impl EditorCli {
    /// 常量空会话：cwd = `/`，其余全零。
    pub const EMPTY: Self = {
        let mut cwd = [0u8; TERM_CWD_MAX];
        cwd[0] = b'/';
        Self {
            buf: [0; ED_CLI_BUF],
            buf_len: 0,
            input: [0; ED_CLI_INPUT_MAX],
            in_len: 0,
            cwd,
            cwd_len: 1,
            hist: [0; ED_CLI_HIST_BYTES],
            hist_len: 0,
            pending: false,
        }
    };

    /// 缓冲里的原始文本（测试与渲染共用；非 UTF-8 片段按空串跳过）。
    pub fn line(&self, i: usize) -> &str {
        let mut idx = 0usize;
        let mut start = 0usize;
        let end = self.buf_len as usize;
        let mut k = 0usize;
        while k < end {
            if self.buf[k] == b'\n' {
                if idx == i {
                    return core::str::from_utf8(&self.buf[start..k]).unwrap_or("");
                }
                idx += 1;
                start = k + 1;
            }
            k += 1;
        }
        if idx == i {
            core::str::from_utf8(&self.buf[start..end]).unwrap_or("")
        } else {
            ""
        }
    }

    /// 当前逻辑行数（末尾换行不算空行）。
    pub fn count(&self) -> u16 {
        let end = self.buf_len as usize;
        if end == 0 {
            return 0;
        }
        let mut n = 0u16;
        let mut k = 0usize;
        while k < end {
            if self.buf[k] == b'\n' {
                n += 1;
            }
            k += 1;
        }
        if self.buf[end - 1] != b'\n' {
            n += 1;
        }
        n
    }

    /// 当前输入行。
    pub fn input_text(&self) -> &str {
        core::str::from_utf8(&self.input[..self.in_len as usize]).unwrap_or("")
    }

    /// 把提示符写入 `out`，返回长度（`aurora@os:~$ `，根目录显示 `~`）。
    pub fn prompt(&self, out: &mut [u8; TERM_PROMPT_MAX]) -> usize {
        const P: &[u8] = b"aurora@os:";
        let mut n = 0usize;
        for &b in P {
            if n < out.len() {
                out[n] = b;
                n += 1;
            }
        }
        if self.cwd_len > 1 {
            let mut k = 0usize;
            while k < self.cwd_len as usize && n + 2 < out.len() {
                out[n] = self.cwd[k];
                n += 1;
                k += 1;
            }
        } else if n + 2 < out.len() {
            out[n] = b'~';
            n += 1;
        }
        if n + 2 <= out.len() {
            out[n] = b'$';
            out[n + 1] = b' ';
            n += 2;
        }
        n
    }

    fn push_byte(&mut self, b: u8) {
        if self.buf_len as usize >= ED_CLI_BUF {
            self.drop_oldest_line();
        }
        let at = self.buf_len as usize;
        self.buf[at] = b;
        self.buf_len = (at + 1) as u16;
    }

    fn push_line(&mut self, b: &[u8]) {
        // 单条过长的回显截断到一行上限，避免整块缓冲被一条记录占满。
        let take = b.len().min(ED_CLI_LINE_BYTES);
        for &x in &b[..take] {
            self.push_byte(x);
        }
        self.push_byte(b'\n');
    }

    fn drop_oldest_line(&mut self) {
        let len = self.buf_len as usize;
        if len == 0 {
            return;
        }
        let mut cut = None;
        let mut i = 0usize;
        while i < len {
            if self.buf[i] == b'\n' {
                cut = Some(i + 1);
                break;
            }
            i += 1;
        }
        let Some(n) = cut else {
            self.buf_len = 0;
            return;
        };
        let remain = len - n;
        self.buf.copy_within(n..len, 0);
        self.buf_len = remain as u16;
    }

    /// 内核输出喂入内嵌 CLI 回滚区：丢弃 `\r`，满了丢最旧行。
    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\r' || b == 0 {
                continue;
            }
            self.push_byte(b);
        }
    }

    /// 一条命令输出结束：补尾行换行。
    pub fn finish_output(&mut self) {
        let len = self.buf_len as usize;
        if len > 0 && self.buf[len - 1] != b'\n' {
            self.push_byte(b'\n');
        }
    }

    /// 清空回滚区（提示符与输入行保留）。
    pub fn clear(&mut self) {
        self.buf_len = 0;
    }

    /// `cd` 成功后同步工作目录；路径过长时拒绝并保持原目录。
    pub fn set_cwd(&mut self, cwd: &str) -> bool {
        let b = cwd.as_bytes();
        if b.is_empty() || b.len() >= TERM_CWD_MAX || b[0] != b'/' {
            return false;
        }
        if b.len() == self.cwd_len as usize && &self.cwd[..b.len()] == b {
            return false;
        }
        self.cwd[..b.len()].copy_from_slice(b);
        self.cwd[b.len()] = 0;
        self.cwd_len = b.len() as u8;
        true
    }

    /// 历史上一行（`UI_UP`）：只有一条上一条命令记忆，重复按不改变。
    pub fn history_up(&mut self) -> bool {
        let l = self.hist_len as usize;
        if l == 0 || (self.in_len as usize == l && self.input[..l] == self.hist[..l]) {
            return false;
        }
        self.input[..l].copy_from_slice(&self.hist[..l]);
        self.in_len = l as u8;
        true
    }

    /// 历史下一行（`UI_DOWN`）：当前输入正是历史命令时清空回空草稿。
    pub fn history_down(&mut self) -> bool {
        let l = self.hist_len as usize;
        if l == 0 || self.in_len as usize != l || self.input[..l] != self.hist[..l] {
            return false;
        }
        self.in_len = 0;
        true
    }

    fn echo_line(&mut self, suffix: Option<&[u8]>) {
        let mut pb = [0u8; TERM_PROMPT_MAX];
        let pl = self.prompt(&mut pb);
        let mut line = [0u8; TERM_PROMPT_MAX + ED_CLI_INPUT_MAX + 4];
        let mut n = pl.min(line.len());
        line[..n].copy_from_slice(&pb[..n]);
        let il = self.in_len as usize;
        let take = il.min(line.len() - n);
        line[n..n + take].copy_from_slice(&self.input[..take]);
        n += take;
        if let Some(s) = suffix {
            let take = s.len().min(line.len() - n);
            line[n..n + take].copy_from_slice(&s[..take]);
            n += take;
        }
        self.push_line(&line[..n]);
    }

    fn on_enter(&mut self) {
        self.echo_line(None);
        let n = self.in_len as usize;
        let mut has_word = false;
        for &c in &self.input[..n] {
            if c != b' ' && c != b'\t' {
                has_word = true;
                break;
            }
        }
        if has_word {
            let hl = n.min(ED_CLI_HIST_BYTES);
            self.hist[..hl].copy_from_slice(&self.input[..hl]);
            self.hist_len = hl as u8;
            self.pending = true;
        }
        self.in_len = 0;
    }

    /// 处理一个键入字节（与系统终端同语义：回车入队、退格、Ctrl+C/U/L）。
    /// 返回 `true` 表示界面状态变化需要重绘。
    pub fn key(&mut self, c: u8) -> bool {
        match c {
            b'\r' | b'\n' => {
                self.on_enter();
                true
            }
            0x03 => {
                self.echo_line(Some(b"^C"));
                self.in_len = 0;
                true
            }
            0x0C => {
                self.clear();
                true
            }
            0x15 => {
                if self.in_len == 0 {
                    false
                } else {
                    self.in_len = 0;
                    true
                }
            }
            0x08 | 0x7F => {
                if self.in_len == 0 {
                    false
                } else {
                    let mut l = self.in_len as usize;
                    l -= 1;
                    while l > 0 && (self.input[l] & 0xC0) == 0x80 {
                        l -= 1;
                    }
                    self.in_len = l as u8;
                    true
                }
            }
            0x20..=0x7E => {
                if self.in_len as usize >= ED_CLI_INPUT_MAX {
                    return false;
                }
                self.input[self.in_len as usize] = c;
                self.in_len += 1;
                true
            }
            _ => false,
        }
    }

    /// 粘贴文本到当前输入行：只接受可打印 ASCII，超过输入上限的尾部忽略。
    /// 返回 `true` 表示输入行发生变化需要重绘。
    pub fn paste(&mut self, text: &str) -> bool {
        let mut changed = false;
        for &b in text.as_bytes() {
            if (0x20..=0x7E).contains(&b) && self.key(b) {
                changed = true;
            }
        }
        changed
    }

    /// 取走等待内核执行的命令（每个回车至多一条）。
    /// 请求当临时从已记下的命令与当前目录现构造，不在编辑器状态里多储一份 TermRequest（保护启动栈预算）。
    pub fn take_request(&mut self) -> Option<TermRequest> {
        if !self.pending {
            return None;
        }
        self.pending = false;
        let mut r = TermRequest::EMPTY;
        let cl = (self.hist_len as usize).min(TERM_INPUT_MAX);
        r.cmd[..cl].copy_from_slice(&self.hist[..cl]);
        r.cmd_len = cl as u8;
        let dl = (self.cwd_len as usize).min(TERM_CWD_MAX);
        r.cwd[..dl].copy_from_slice(&self.cwd[..dl]);
        r.cwd_len = dl as u8;
        Some(r)
    }
}

impl Default for EditorCli {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// 编辑器内嵌 CLI 的标签页上限（与系统终端 `TERM_TABS` 同为 4；每份会话约 400 B，
/// 4 份仍远低于 32 页启动栈的余量）。
pub const ED_CLI_TABS: usize = 4;
/// 常量空会话模板（数组重复初始化与关闭标签后清槽复用）。
const ED_CLI_EMPTY_TAB: EditorCli = EditorCli::EMPTY;

/// 内嵌终端标签页标题：首标签 `Local`，其后 `Local 2`…`Local 4`。写入调用方缓冲，
/// 零堆、零格式化开销，几何、绘制与测试共用同一命名。
pub fn editor_cli_tab_title(i: usize, out: &mut [u8; 12]) -> &str {
    const BASE: &[u8] = b"Local";
    let n = BASE.len();
    out[..n].copy_from_slice(BASE);
    if i == 0 {
        return core::str::from_utf8(&out[..n]).unwrap_or("Local");
    }
    let d = (i + 1).min(9) as u8;
    out[n] = b' ';
    out[n + 1] = b'0' + d;
    core::str::from_utf8(&out[..n + 2]).unwrap_or("Local")
}

/// 内嵌 CLI 多标签会话（最多 4 个 tab）：每个 tab 各自持有独立的回滚区、输入行、
/// 当前目录与上一条命令；桌面其余代码通过活动 tab 的转发接口访问，与单会话时期
/// 的调用点保持同一组方法名。`take_request`/输出回写都会落到当前活动 tab。
pub struct EditorCliTabs {
    tabs: [EditorCli; ED_CLI_TABS],
    active: u8,
    count: u8,
}

impl EditorCliTabs {
    /// 常量模板：1 个活动 tab，其余槽位由空会话填充，新建时重置。
    pub const EMPTY: Self = Self {
        tabs: [ED_CLI_EMPTY_TAB; ED_CLI_TABS],
        active: 0,
        count: 1,
    };

    /// 当前活动 tab 下标（0 起）。
    pub fn active_tab(&self) -> usize {
        (self.active as usize).min(ED_CLI_TABS - 1)
    }

    /// 当前打开的 tab 数（1..=ED_CLI_TABS）。
    pub fn tab_count(&self) -> usize {
        (self.count as usize).clamp(1, ED_CLI_TABS)
    }

    fn cur(&self) -> &EditorCli {
        &self.tabs[self.active_tab()]
    }

    fn cur_mut(&mut self) -> &mut EditorCli {
        let a = self.active_tab();
        &mut self.tabs[a]
    }

    /// 新建空会话 tab 并切过去；达到 `ED_CLI_TABS` 上限时返回 `false`。
    pub fn new_tab(&mut self) -> bool {
        let n = self.tab_count();
        if n >= ED_CLI_TABS {
            return false;
        }
        self.tabs[n] = ED_CLI_EMPTY_TAB;
        self.count = (n + 1) as u8;
        self.active = n as u8;
        true
    }

    /// 切到第 `i` 个 tab。
    pub fn switch_tab(&mut self, i: usize) -> bool {
        if i >= self.tab_count() || i == self.active_tab() {
            return false;
        }
        self.active = i as u8;
        true
    }

    /// 关闭第 `i` 个 tab：左移后续槽位、清空末尾槽位，并按关闭位置修正活动下标。
    /// 只剩一个 tab 时返回 `false`（由调用方决定收起整个面板）。
    pub fn close_tab(&mut self, i: usize) -> bool {
        let n = self.tab_count();
        if i >= n || n <= 1 {
            return false;
        }
        let mut k = i;
        while k + 1 < n {
            self.tabs.swap(k, k + 1);
            k += 1;
        }
        self.tabs[n - 1] = ED_CLI_EMPTY_TAB;
        self.count = (n - 1) as u8;
        let a = self.active_tab();
        self.active = if i < a {
            (a - 1) as u8
        } else if i == a {
            i.min(n - 2) as u8
        } else {
            a as u8
        };
        true
    }

    // ---- 活动 tab 的会话转发接口 ----

    /// 活动 tab 回滚区第 `i` 条逻辑行。
    pub fn line(&self, i: usize) -> &str {
        self.cur().line(i)
    }

    /// 活动 tab 已提交的逻辑行数。
    pub fn count(&self) -> u16 {
        self.cur().count()
    }

    /// 活动 tab 当前输入行。
    pub fn input_text(&self) -> &str {
        self.cur().input_text()
    }

    /// 把活动 tab 的提示符写入 `out`，返回长度。
    pub fn prompt(&self, out: &mut [u8; TERM_PROMPT_MAX]) -> usize {
        self.cur().prompt(out)
    }

    /// 内核输出喂入活动 tab 的回滚区。
    pub fn feed(&mut self, bytes: &[u8]) {
        self.cur_mut().feed(bytes);
    }

    /// 活动 tab 一条命令输出结束，补尾行换行。
    pub fn finish_output(&mut self) {
        self.cur_mut().finish_output();
    }

    /// 清空活动 tab 的回滚区（提示符与输入行保留）。
    pub fn clear(&mut self) {
        self.cur_mut().clear();
    }

    /// `cd` 成功后同步活动 tab 的工作目录。
    pub fn set_cwd(&mut self, cwd: &str) -> bool {
        self.cur_mut().set_cwd(cwd)
    }

    /// 活动 tab 历史上一行命令。
    pub fn history_up(&mut self) -> bool {
        self.cur_mut().history_up()
    }

    /// 活动 tab 历史下一行命令。
    pub fn history_down(&mut self) -> bool {
        self.cur_mut().history_down()
    }

    /// 活动 tab 处理一个键入字节。
    pub fn key(&mut self, c: u8) -> bool {
        self.cur_mut().key(c)
    }

    /// 粘贴文本到活动 tab 的输入行。
    pub fn paste(&mut self, text: &str) -> bool {
        self.cur_mut().paste(text)
    }

    /// 取走活动 tab 等待内核执行的命令。
    pub fn take_request(&mut self) -> Option<TermRequest> {
        self.cur_mut().take_request()
    }
}

impl Default for EditorCliTabs {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// 一张逻辑行/串在等宽控制台里占的格数：ASCII 1 格、非 ASCII 宽字 2 格。
fn cells_of(s: &str) -> usize {
    let mut n = 0usize;
    for c in s.chars() {
        n += if c.is_ascii() { 1 } else { 2 };
    }
    n
}

/// 常量根 tab：cwd = `/`，其余全零。用常量模板给 `[TermState; TERM_TABS]` 初始化，
/// 避免调试构建在栈上先造 4 份临时对象（ADR-821 栈预算）。
const ROOT_TAB: TermState = {
    let mut cwd = [0u8; TERM_CWD_MAX];
    cwd[0] = b'/';
    TermState {
        buf: [0; TERM_BUF],
        buf_len: 0,
        cur_line: 0,
        u8buf: [0; 4],
        u8len: 0,
        u8need: 0,
        esc: 0,
        input: [0; TERM_INPUT_MAX],
        in_len: 0,
        overflow: false,
        scroll: 0,
        cwd,
        cwd_len: 1,
        sel_on: false,
        sel_a_line: 0,
        sel_a_off: 0,
        sel_f_line: 0,
        sel_f_off: 0,
    }
};

/// 单个终端 tab 的状态：滚动区 + 输入行 + 工作目录 + 回看偏移 + 文本选区。
pub struct TermState {
    /// 已提交的逻辑行（每行以 `\n` 结尾）；末尾可带一段尚未换行的残行
    /// （`cur_line` 字节，等 `\n` 或 `finish_output` 才提交）。
    buf: [u8; TERM_BUF],
    buf_len: u16,
    cur_line: u16,
    /// UTF-8 跨块拼字。
    u8buf: [u8; 4],
    u8len: u8,
    u8need: u8,
    /// ANSI 转义剥离：0 正常 / 1 ESC / 2 CSI / 3 OSC / 4 OSC 内 ESC。
    esc: u8,
    input: [u8; TERM_INPUT_MAX],
    in_len: u8,
    overflow: bool,
    /// 回看偏移（视觉行数，0 = 贴底）。
    pub scroll: u16,
    cwd: [u8; TERM_CWD_MAX],
    cwd_len: u8,
    /// 是否有选区（锚点 `sel_a_*` 与焦点 `sel_f_*`；两者相同表示刚按下、还没拖出内容）。
    sel_on: bool,
    /// 选区锚点：逻辑行下标 + 行内字节偏移。
    sel_a_line: u16,
    sel_a_off: u16,
    /// 选区焦点（随鼠标拖动移动）。
    sel_f_line: u16,
    sel_f_off: u16,
}

impl TermState {
    /// 新 tab：根目录、空滚动区（启动横幅由内核按真实版本号喂进来）。
    pub fn new() -> Self {
        ROOT_TAB
    }

    /// 按当前目录写提示符：根显示 `~`，其它目录显示绝对路径。
    /// 与 `user/shell` 的 `write_prompt` 同形：`aurora@os:<cwd>$ `。
    fn build_prompt(&self, out: &mut [u8; TERM_PROMPT_MAX]) -> usize {
        let head = b"aurora@os:";
        out[..head.len()].copy_from_slice(head);
        let mut n = head.len();
        if self.cwd_len == 1 && self.cwd[0] == b'/' {
            out[n] = b'~';
            n += 1;
        } else {
            let room = TERM_PROMPT_MAX - n - 2;
            let cl = (self.cwd_len as usize).min(room);
            out[n..n + cl].copy_from_slice(&self.cwd[..cl]);
            n += cl;
        }
        out[n] = b'$';
        n += 1;
        out[n] = b' ';
        n += 1;
        n
    }

    /// 当前提示符（`aurora@os:~$ ` 等），写进调用方给的小缓冲（不再常驻每个 tab）。
    pub fn prompt<'a>(&self, buf: &'a mut [u8; TERM_PROMPT_MAX]) -> &'a str {
        let n = self.build_prompt(buf);
        core::str::from_utf8(&buf[..n]).unwrap_or("aurora@os:~$ ")
    }

    /// 内核 `cd` 成功后的目录同步（必须是以 `/` 开头的绝对路径）。
    /// 返回 `false` 表示路径非法（空、过长、非绝对），状态保持不变。
    pub fn set_cwd(&mut self, cwd: &str) -> bool {
        let b = cwd.as_bytes();
        if b.is_empty() || b[0] != b'/' || b.len() > TERM_CWD_MAX - 1 {
            return false;
        }
        self.cwd[..b.len()].copy_from_slice(b);
        self.cwd_len = b.len() as u8;
        true
    }

    /// 当前目录（绝对路径，根为 `/`）。
    pub fn cwd(&self) -> &str {
        core::str::from_utf8(&self.cwd[..self.cwd_len as usize]).unwrap_or("/")
    }

    /// 输入行文本。
    pub fn input_text(&self) -> &str {
        core::str::from_utf8(&self.input[..self.in_len as usize]).unwrap_or("")
    }

    /// 滚动区已提交的逻辑行数。
    pub fn count(&self) -> u8 {
        let len = (self.buf_len as usize).min(TERM_BUF);
        let mut n = 0usize;
        let mut i = 0usize;
        while i < len {
            if self.buf[i] == b'\n' {
                n += 1;
            }
            i += 1;
        }
        n.min(u8::MAX as usize) as u8
    }

    /// 第 `i` 条逻辑行（不含换行；越界返回空串）。
    pub fn line(&self, i: usize) -> &str {
        let len = (self.buf_len as usize).min(TERM_BUF);
        let mut start = 0usize;
        let mut k = 0usize;
        while k < i {
            while start < len && self.buf[start] != b'\n' {
                start += 1;
            }
            if start >= len {
                return "";
            }
            start += 1;
            k += 1;
        }
        let mut end = start;
        while end < len && self.buf[end] != b'\n' {
            end += 1;
        }
        if end > len {
            return "";
        }
        core::str::from_utf8(&self.buf[start..end]).unwrap_or("")
    }

    // ---- 滚动区写入 ----

    /// 清空滚动区（`clear` / Ctrl+L），输入行与目录不动；选区随内容一起清掉。
    pub fn clear(&mut self) {
        self.buf_len = 0;
        self.cur_line = 0;
        self.scroll = 0;
        self.u8len = 0;
        self.u8need = 0;
        self.esc = 0;
        self.clear_selection();
    }

    /// 丢最旧的一条逻辑行（缓冲区满时）。
    fn drop_oldest(&mut self) {
        let len = self.buf_len as usize;
        if len == 0 {
            return;
        }
        let mut k = 0usize;
        while k < len && self.buf[k] != b'\n' {
            k += 1;
        }
        let drop_n = if k < len { k + 1 } else { len };
        self.buf.copy_within(drop_n..len, 0);
        self.buf_len = (len - drop_n) as u16;
    }

    /// 给即将追加的 `need` 字节腾出空间（按整行丢最旧的）。
    fn ensure_room(&mut self, need: usize) {
        let need = need.min(TERM_BUF);
        while self.buf_len as usize + need > TERM_BUF && self.buf_len > 0 {
            let before = self.buf_len;
            self.drop_oldest();
            if self.buf_len == before {
                break;
            }
        }
    }

    /// 给当前残行补 `\n`，把它提交成一条逻辑行。
    fn commit_line(&mut self) {
        self.ensure_room(1);
        let at = self.buf_len as usize;
        if at >= TERM_BUF {
            self.cur_line = 0;
            return;
        }
        self.buf[at] = b'\n';
        self.buf_len += 1;
        self.cur_line = 0;
    }

    /// 直接把一条完整逻辑行（补 `\n`）提交进滚动区；超长按 `TERM_LINE_BYTES` 折行。
    fn push_line(&mut self, s: &[u8]) {
        self.clear_selection();
        if self.cur_line > 0 {
            self.commit_line();
        }
        if s.is_empty() {
            self.commit_line();
            return;
        }
        let mut i = 0usize;
        while i < s.len() {
            let mut take = (s.len() - i).min(TERM_LINE_BYTES);
            // 不在 UTF-8 多字节序列中间下刀。
            while take > 1 && i + take < s.len() && (s[i + take] & 0xC0) == 0x80 {
                take -= 1;
            }
            self.ensure_room(take + 1);
            let at = self.buf_len as usize;
            if at + take + 1 > TERM_BUF {
                return;
            }
            self.buf[at..at + take].copy_from_slice(&s[i..i + take]);
            self.buf[at + take] = b'\n';
            self.buf_len += (take + 1) as u16;
            i += take;
        }
    }

    /// 向残行追加一个完整的 UTF-8 字符/空格；超过单行上限先折行。
    fn tail_append(&mut self, src: &[u8]) {
        if src.len() > TERM_LINE_BYTES {
            return;
        }
        if self.cur_line as usize + src.len() > TERM_LINE_BYTES {
            self.commit_line();
        }
        self.ensure_room(src.len());
        let at = self.buf_len as usize;
        if at + src.len() > TERM_BUF {
            return;
        }
        self.buf[at..at + src.len()].copy_from_slice(src);
        self.buf_len += src.len() as u16;
        self.cur_line += src.len() as u16;
    }

    fn tail_cells(&self) -> usize {
        let len = self.buf_len as usize;
        let cl = (self.cur_line as usize).min(len);
        let s = core::str::from_utf8(&self.buf[len - cl..len]).unwrap_or("");
        cells_of(s)
    }

    fn tail_pop_char(&mut self) {
        let old = self.cur_line as usize;
        if old == 0 {
            return;
        }
        let start = self.buf_len as usize - old;
        let mut l = old - 1;
        while l > 0 && (self.buf[start + l] & 0xC0) == 0x80 {
            l -= 1;
        }
        self.buf_len -= (old - l) as u16;
        self.cur_line = l as u16;
    }

    /// 内核喂入命令输出（流式字节）：处理换行、`\t` 展开、退格、ANSI 转义剥离、
    /// UTF-8 跨块拼字（非法字节替换成 `?`）、单行超长折行。
    pub fn feed(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            // 新输出可能挤掉最旧的行（行下标整体前移），选区锚点随之失效。
            self.clear_selection();
        }
        for &b in bytes {
            self.feed_byte(b);
        }
    }

    fn feed_byte(&mut self, b: u8) {
        match self.esc {
            1 => {
                if b == b'[' {
                    self.esc = 2;
                } else if b == b']' {
                    self.esc = 3;
                } else {
                    self.esc = 0;
                }
                return;
            }
            2 => {
                if (0x40..=0x7E).contains(&b) {
                    self.esc = 0;
                }
                return;
            }
            3 => {
                if b == 0x07 {
                    self.esc = 0;
                } else if b == 0x1B {
                    self.esc = 4;
                }
                return;
            }
            4 => {
                self.esc = if b == b'\\' { 0 } else { 3 };
                return;
            }
            _ => {}
        }
        if b == 0x1B {
            self.esc = 1;
            return;
        }
        if self.u8need > 0 {
            if b & 0xC0 == 0x80 {
                self.u8buf[self.u8len as usize] = b;
                self.u8len += 1;
                if self.u8len == self.u8need {
                    let n = self.u8len as usize;
                    self.u8len = 0;
                    self.u8need = 0;
                    let tmp = self.u8buf;
                    if core::str::from_utf8(&tmp[..n]).is_ok() {
                        self.tail_append(&tmp[..n]);
                    } else {
                        self.tail_append(b"?");
                    }
                }
                return;
            }
            self.u8len = 0;
            self.u8need = 0;
        }
        if b >= 0x80 {
            let need = if b & 0xE0 == 0xC0 {
                2
            } else if b & 0xF0 == 0xE0 {
                3
            } else if b & 0xF8 == 0xF0 {
                4
            } else {
                0
            };
            if need >= 2 {
                self.u8buf[0] = b;
                self.u8len = 1;
                self.u8need = need;
            } else {
                self.tail_append(b"?");
            }
            return;
        }
        match b {
            b'\n' => self.commit_line(),
            b'\r' => {}
            b'\t' => {
                let cells = self.tail_cells();
                let n = 4 - (cells % 4);
                for _ in 0..n {
                    self.tail_append(b" ");
                }
            }
            0x08 => self.tail_pop_char(),
            0x20..=0x7E => self.tail_append(&[b]),
            // 其它控制字符（BEL/BS 以外）丢弃：不把终端变成乱码屏。
            _ => {}
        }
    }

    /// 命令输出结束：冲掉没有换行结尾的尾行，丢弃半截 UTF-8/转义状态。
    pub fn finish_output(&mut self) {
        if self.cur_line > 0 {
            self.commit_line();
        }
        self.u8len = 0;
        self.u8need = 0;
        self.esc = 0;
    }

    // ---- 几何：视觉行与滚动 ----

    /// 当前滚动区在 `cols` 列宽的窗口里共占多少视觉行（自动折行后）。
    pub fn visual_rows(&self, cols: usize) -> usize {
        let cols = cols.max(8);
        let mut rows = 0usize;
        for i in 0..self.count() as usize {
            let cells = cells_of(self.line(i));
            rows += if cells == 0 { 1 } else { (cells + cols - 1) / cols };
        }
        rows.max(1)
    }

    /// 在 `cols` 列、`visible` 行可见时允许的最大回看偏移。
    pub fn max_scroll(&self, cols: usize, visible: usize) -> u16 {
        let max = self.visual_rows(cols).saturating_sub(visible.max(1));
        max.min(u16::MAX as usize) as u16
    }

    /// 滚动回看：`delta` 为正表示往更早的内容翻。
    pub fn scroll_by(&mut self, delta: i32, cols: usize, visible: usize) -> bool {
        let max = self.max_scroll(cols, visible) as i32;
        let next = (self.scroll as i32 + delta).clamp(0, max);
        let next = next as u16;
        if next == self.scroll {
            false
        } else {
            self.scroll = next;
            true
        }
    }

    /// 当前视口排版：`(start_v, end_v, prompt_row)`（视觉行下标，0 = 第一条逻辑行）。
    /// `prompt_row == usize::MAX` 表示回看态（不画输入行）。与 `paint_terminal`
    /// 同一套规则：贴底时输入行跟在最后一行输出之后，内容满屏才贴到最后一行。
    pub fn view_layout(&self, cols: usize, rows: usize) -> (usize, usize, usize) {
        let rows = rows.max(1);
        let vis = rows.saturating_sub(1).max(1);
        let total = self.visual_rows(cols);
        let scroll = (self.scroll as usize).min(total.saturating_sub(vis));
        if scroll == 0 {
            if total + 1 <= rows {
                (0, total, total)
            } else {
                (total + 1 - rows, total, rows - 1)
            }
        } else {
            let start = total.saturating_sub(vis).saturating_sub(scroll);
            (start, start + vis, usize::MAX)
        }
    }

    /// 把视觉行下标 `v`、视觉列 `col` 换算成逻辑坐标 `(行下标, 行内字节偏移)`。
    /// 超出已有内容时落在最后一条逻辑行的行尾。
    pub fn locate_cell(&self, v: usize, col: usize, cols: usize) -> (u16, u16) {
        let cols = cols.max(8);
        let count = self.count() as usize;
        let mut row = 0usize;
        let mut i = 0usize;
        while i < count {
            let line = self.line(i);
            let cells = cells_of(line);
            let h = if cells == 0 {
                1
            } else {
                (cells + cols - 1) / cols
            };
            if v < row + h {
                let target = (v - row) * cols + col;
                let mut acc = 0usize;
                let mut off = 0usize;
                for ch in line.chars() {
                    let w = if ch.is_ascii() { 1 } else { 2 };
                    if acc + w > target {
                        break;
                    }
                    acc += w;
                    off += ch.len_utf8();
                }
                return (i as u16, off as u16);
            }
            row += h;
            i += 1;
        }
        if count == 0 {
            (0, 0)
        } else {
            (count as u16 - 1, self.line(count - 1).len() as u16)
        }
    }

    // ---- 文本选区 ----

    /// 取消选区。
    pub fn clear_selection(&mut self) -> bool {
        let had = self.sel_on;
        self.sel_on = false;
        self.sel_a_line = 0;
        self.sel_a_off = 0;
        self.sel_f_line = 0;
        self.sel_f_off = 0;
        had
    }

    /// 规范化后的选区 `(起点, 终点)`（按 `(行, 偏移)` 排序并夹在现有行内）；
    /// 没有选区或起止重合时返回 `None`。
    fn sel_range(&self) -> Option<((u16, u16), (u16, u16))> {
        if !self.sel_on {
            return None;
        }
        let a = (self.sel_a_line, self.sel_a_off);
        let f = (self.sel_f_line, self.sel_f_off);
        if a == f {
            return None;
        }
        let (s, e) = if a < f { (a, f) } else { (f, a) };
        let count = self.count() as u16;
        if count == 0 {
            return None;
        }
        let clamp = |p: (u16, u16)| -> (u16, u16) {
            let l = p.0.min(count - 1);
            let len = self.line(l as usize).len() as u16;
            (l, p.1.min(len))
        };
        Some((clamp(s), clamp(e)))
    }

    /// 当前是否有可复制的选区（至少一个字符）。
    pub fn has_selection(&self) -> bool {
        self.sel_range().is_some()
    }

    /// 按下鼠标：把锚点和焦点都放在 `p`（开始一次拖动选区的起点）。
    pub fn select_start(&mut self, p: (u16, u16)) {
        self.sel_on = true;
        self.sel_a_line = p.0;
        self.sel_a_off = p.1;
        self.sel_f_line = p.0;
        self.sel_f_off = p.1;
    }

    /// 拖动：移动选区焦点；返回是否变化。
    pub fn select_to(&mut self, p: (u16, u16)) -> bool {
        if !self.sel_on {
            return false;
        }
        if self.sel_f_line == p.0 && self.sel_f_off == p.1 {
            return false;
        }
        self.sel_f_line = p.0;
        self.sel_f_off = p.1;
        true
    }

    /// 全选滚动区里已提交的所有行；没有内容时返回 `false`。
    pub fn select_all(&mut self) -> bool {
        let count = self.count() as usize;
        if count == 0 {
            return false;
        }
        let last = count - 1;
        let end = self.line(last).len() as u16;
        if last == 0 && end == 0 {
            return false;
        }
        self.sel_on = true;
        self.sel_a_line = 0;
        self.sel_a_off = 0;
        self.sel_f_line = last as u16;
        self.sel_f_off = end;
        true
    }

    /// 逻辑坐标 `p` 是否落在选区里（左闭右开 `[起点, 终点)`：点在选区末尾之后的外侧不算选中），
    /// 用于右键时决定是否保留选区。
    pub fn selection_contains(&self, p: (u16, u16)) -> bool {
        match self.sel_range() {
            Some((s, e)) => p >= s && p < e,
            None => false,
        }
    }

    /// 逻辑行 `line` 上字节区间 `[start, end)` 的字符是否被选区覆盖（绘制高亮用）。
    pub fn byte_selected(&self, line: u16, start: u16, end: u16) -> bool {
        let Some((s, e)) = self.sel_range() else {
            return false;
        };
        if line < s.0 || line > e.0 {
            return false;
        }
        if line == s.0 && start < s.1 {
            return false;
        }
        if line == e.0 && end > e.1 {
            return false;
        }
        true
    }

    /// 把选区文本抄进 `out`（相邻逻辑行之间补 `\n`，按 UTF-8 字符边界截断到容量）；
    /// 返回写入字节数，无选区返回 0。
    pub fn selected_text(&self, out: &mut [u8]) -> usize {
        let Some((s, e)) = self.sel_range() else {
            return 0;
        };
        let count = self.count() as usize;
        let mut n = 0usize;
        let mut i = s.0 as usize;
        while i <= e.0 as usize && i < count {
            if i > s.0 as usize {
                if n >= out.len() {
                    break;
                }
                out[n] = b'\n';
                n += 1;
            }
            let line = self.line(i);
            let lo = if i == s.0 as usize {
                (s.1 as usize).min(line.len())
            } else {
                0
            };
            let hi = if i == e.0 as usize {
                (e.1 as usize).min(line.len())
            } else {
                line.len()
            };
            if hi > lo {
                let mut take = (hi - lo).min(out.len() - n);
                while take > 0 && !line.is_char_boundary(lo + take) {
                    take -= 1;
                }
                out[n..n + take].copy_from_slice(&line.as_bytes()[lo..lo + take]);
                n += take;
            }
            i += 1;
        }
        n
    }

    // ---- 输入行 ----

    /// 用一条历史命令替换输入行（`UI_UP`/`UI_DOWN`）；空切片表示恢复空草稿。
    fn set_input(&mut self, cmd: &[u8]) {
        self.clear_selection();
        let l = cmd.len().min(TERM_INPUT_MAX);
        self.input[..l].copy_from_slice(&cmd[..l]);
        self.in_len = l as u8;
        self.overflow = false;
        self.scroll = 0;
    }

    /// 处理一个键入字节（与无 UI shell 同一套控制键）：
    /// - 可打印 ASCII：入输入行（`TERM_INPUT_MAX` 字节上限，超出置溢出标志）；
    /// - `\r` / `\n`：回显 `提示符+命令` 入滚动区、记入共享历史、生成一条请求；
    ///   溢出时丢弃并打印 `line too long, discarded`；
    /// - 退格（0x08 / 0x7F）：删最后一个字符（按 UTF-8 字符边界）；
    /// - Ctrl+C（0x03）：回显 `^C` 并清空输入（不发请求）；
    /// - Ctrl+L（0x0C）：清屏（无输出，对齐无 UI 终端）；
    /// - Ctrl+U（0x15）：清空输入行。
    /// 返回 `true` 表示界面状态变了（需要重画）。
    fn key(&mut self, c: u8, hist: &mut TermHistory, req: &mut Option<TermRequest>) -> bool {
        match c {
            b'\r' | b'\n' => {
                self.on_enter(hist, req);
                true
            }
            0x03 => {
                let mut echo = [0u8; TERM_PROMPT_MAX + TERM_INPUT_MAX + 4];
                let mut t = self.copy_echo_parts(&mut echo);
                echo[t] = b'^';
                t += 1;
                echo[t] = b'C';
                t += 1;
                self.push_line(&echo[..t]);
                self.in_len = 0;
                self.overflow = false;
                hist.reset_pos();
                self.scroll = 0;
                true
            }
            0x0C => {
                self.clear();
                true
            }
            0x15 => {
                if self.in_len == 0 && !self.overflow {
                    false
                } else {
                    self.in_len = 0;
                    self.overflow = false;
                    true
                }
            }
            0x08 | 0x7F => {
                if self.in_len > 0 {
                    let mut l = self.in_len as usize;
                    l -= 1;
                    while l > 0 && (self.input[l] & 0xC0) == 0x80 {
                        l -= 1;
                    }
                    self.in_len = l as u8;
                    self.scroll = 0;
                    true
                } else if self.overflow {
                    self.overflow = false;
                    true
                } else {
                    false
                }
            }
            0x20..=0x7E => {
                self.scroll = 0;
                if self.overflow {
                    return false;
                }
                if self.in_len as usize >= TERM_INPUT_MAX {
                    self.overflow = true;
                    return true;
                }
                let at = self.in_len as usize;
                self.input[at] = c;
                self.in_len += 1;
                true
            }
            _ => false,
        }
    }

    /// 把 `提示符 + 输入行` 抄进 `echo`（返回写入字节数）。
    fn copy_echo_parts(&self, echo: &mut [u8]) -> usize {
        let mut pb = [0u8; TERM_PROMPT_MAX];
        let pl = self.build_prompt(&mut pb);
        let n = self.in_len as usize;
        let mut t = pl.min(echo.len());
        echo[..t].copy_from_slice(&pb[..t]);
        let room = echo.len() - t;
        let n = n.min(room);
        echo[t..t + n].copy_from_slice(&self.input[..n]);
        t += n;
        t
    }

    fn on_enter(&mut self, hist: &mut TermHistory, req: &mut Option<TermRequest>) {
        self.scroll = 0;
        if self.overflow {
            self.overflow = false;
            self.in_len = 0;
            hist.reset_pos();
            self.push_line(b"line too long, discarded");
            return;
        }
        let mut echo = [0u8; TERM_PROMPT_MAX + TERM_INPUT_MAX + 4];
        let t = self.copy_echo_parts(&mut echo);
        self.push_line(&echo[..t]);
        let n = self.in_len as usize;
        let mut has_word = false;
        for i in 0..n {
            if self.input[i] != b' ' && self.input[i] != b'\t' {
                has_word = true;
                break;
            }
        }
        if has_word {
            hist.push(&self.input[..n]);
            let mut r = TermRequest::EMPTY;
            r.cmd[..n].copy_from_slice(&self.input[..n]);
            r.cmd_len = n as u8;
            let cl = (self.cwd_len as usize).min(TERM_CWD_MAX);
            r.cwd[..cl].copy_from_slice(&self.cwd[..cl]);
            r.cwd_len = cl as u8;
            *req = Some(r);
        }
        self.in_len = 0;
        hist.reset_pos();
    }
}

impl Default for TermState {
    fn default() -> Self {
        Self::new()
    }
}

/// 所有终端 tab 共享的一份历史命令（环形覆盖旧条目 + 上翻游标）。
struct TermHistory {
    entries: [[u8; TERM_HIST_BYTES]; TERM_HISTORY],
    lens: [u8; TERM_HISTORY],
    total: u32,
    pos: u8,
}

impl TermHistory {
    const fn empty() -> Self {
        Self {
            entries: [[0; TERM_HIST_BYTES]; TERM_HISTORY],
            lens: [0; TERM_HISTORY],
            total: 0,
            pos: 0,
        }
    }

    fn count(&self) -> usize {
        (self.total as usize).min(TERM_HISTORY)
    }

    /// 记一条命令：连续重复只记一条；记录后游标回 0。
    fn push(&mut self, cmd: &[u8]) {
        let n = self.total;
        if n > 0 {
            let prev = ((n - 1) % TERM_HISTORY as u32) as usize;
            let pl = self.lens[prev] as usize;
            if pl == cmd.len() && self.entries[prev][..pl] == *cmd {
                self.pos = 0;
                return;
            }
        }
        let idx = (n % TERM_HISTORY as u32) as usize;
        let l = cmd.len().min(TERM_HIST_BYTES);
        self.entries[idx][..l].copy_from_slice(&cmd[..l]);
        self.lens[idx] = l as u8;
        self.total = n.saturating_add(1);
        self.pos = 0;
    }

    fn reset_pos(&mut self) {
        self.pos = 0;
    }

    /// 上翻一条（`UI_UP`）；已在最旧一条时返回 `false`。
    fn up(&mut self) -> bool {
        let c = self.count() as u8;
        if c == 0 {
            return false;
        }
        let next = (self.pos + 1).min(c);
        if next == self.pos {
            return false;
        }
        self.pos = next;
        true
    }

    /// 下翻一条（`UI_DOWN`）；游标已在 0 时返回 `false`。
    fn down(&mut self) -> bool {
        if self.pos == 0 {
            return false;
        }
        self.pos -= 1;
        true
    }

    /// 游标当前指向的命令；游标为 0（空草稿）时返回空切片。
    fn current(&self) -> &[u8] {
        if self.pos == 0 || self.total == 0 {
            return &[];
        }
        let idx = ((self.total - self.pos as u32) % TERM_HISTORY as u32) as usize;
        let l = (self.lens[idx] as usize).min(TERM_HIST_BYTES);
        &self.entries[idx][..l]
    }
}

/// 终端会话：多个 tab（各自独立的滚动区/输入行/目录/回看偏移）+ 一份共享历史
/// + 一条待内核桌面循环取走的命令请求。所有会话级操作都作用于当前活动 tab。
pub struct TermTabs {
    tabs: [TermState; TERM_TABS],
    active: u8,
    count: u8,
    hist: TermHistory,
    req: Option<TermRequest>,
}

impl TermTabs {
    /// 常量模板：1 个活动 tab（槽位里其余 tab 由 `ROOT_TAB` 填充，新建时重置）。
    pub const fn empty() -> Self {
        Self {
            tabs: [ROOT_TAB; TERM_TABS],
            active: 0,
            count: 1,
            hist: TermHistory::empty(),
            req: None,
        }
    }

    /// 新终端会话：一个根目录 tab、空滚动区、空历史。
    pub fn new() -> Self {
        Self::empty()
    }

    /// 当前活动 tab 下标（0 起）。
    pub fn active_tab(&self) -> usize {
        (self.active as usize).min(TERM_TABS - 1)
    }

    /// 当前打开的 tab 数（1..=TERM_TABS）。
    pub fn tab_count(&self) -> usize {
        (self.count as usize).clamp(1, TERM_TABS)
    }

    fn cur(&self) -> &TermState {
        &self.tabs[self.active_tab()]
    }

    fn cur_mut(&mut self) -> &mut TermState {
        let a = self.active_tab();
        &mut self.tabs[a]
    }

    /// 新建一个 tab 并切过去；已到 `TERM_TABS` 上限时返回 `false`。
    pub fn new_tab(&mut self) -> bool {
        let n = self.tab_count();
        if n >= TERM_TABS {
            return false;
        }
        self.tabs[n] = ROOT_TAB;
        self.count = (n + 1) as u8;
        self.active = n as u8;
        self.hist.reset_pos();
        true
    }

    /// 切到第 `i` 个 tab。
    pub fn switch_tab(&mut self, i: usize) -> bool {
        if i >= self.tab_count() || i == self.active_tab() {
            return false;
        }
        self.active = i as u8;
        self.hist.reset_pos();
        true
    }

    /// 关闭第 `i` 个 tab；只剩一个时不动（由调用方决定是否关窗），返回是否变化。
    pub fn close_tab(&mut self, i: usize) -> bool {
        let n = self.tab_count();
        if i >= n || n <= 1 {
            return false;
        }
        let mut k = i;
        while k + 1 < n {
            self.tabs.swap(k, k + 1);
            k += 1;
        }
        self.tabs[n - 1] = ROOT_TAB;
        self.count = (n - 1) as u8;
        let a = self.active_tab();
        self.active = if i < a {
            (a - 1) as u8
        } else if i == a {
            i.min(n - 2) as u8
        } else {
            a as u8
        };
        self.hist.reset_pos();
        true
    }

    // ---- 活动 tab 的会话接口 ----

    /// 活动 tab 已提交的逻辑行数。
    pub fn count(&self) -> u8 {
        self.cur().count()
    }

    /// 活动 tab 的第 `i` 条逻辑行。
    pub fn line(&self, i: usize) -> &str {
        self.cur().line(i)
    }

    /// 活动 tab 滚动区在 `cols` 列宽下占的视觉行数。
    pub fn visual_rows(&self, cols: usize) -> usize {
        self.cur().visual_rows(cols)
    }

    /// 活动 tab 允许的最大回看偏移。
    pub fn max_scroll(&self, cols: usize, visible: usize) -> u16 {
        self.cur().max_scroll(cols, visible)
    }

    /// 活动 tab 的回看偏移（视觉行数，0 = 贴底）。
    pub fn scroll(&self) -> u16 {
        self.cur().scroll
    }

    /// 活动 tab 回看复位到贴底。
    pub fn reset_scroll(&mut self) {
        self.cur_mut().scroll = 0;
    }

    /// 活动 tab 滚动回看（正增量 = 看更早）。
    pub fn scroll_by(&mut self, delta: i32, cols: usize, visible: usize) -> bool {
        self.cur_mut().scroll_by(delta, cols, visible)
    }

    /// 活动 tab 的视口排版 `(start_v, end_v, prompt_row)`（与 `paint_terminal` 同规则）。
    pub fn view_layout(&self, cols: usize, rows: usize) -> (usize, usize, usize) {
        self.cur().view_layout(cols, rows)
    }

    /// 活动 tab：视觉行/列 → 逻辑坐标 `(行下标, 行内字节偏移)`。
    pub fn locate_cell(&self, v: usize, col: usize, cols: usize) -> (u16, u16) {
        self.cur().locate_cell(v, col, cols)
    }

    /// 活动 tab 是否有可复制的选区。
    pub fn has_selection(&self) -> bool {
        self.cur().has_selection()
    }

    /// 活动 tab 开始一次选区拖动（锚点与焦点都放在 `p`）。
    pub fn select_start(&mut self, p: (u16, u16)) {
        self.cur_mut().select_start(p);
    }

    /// 活动 tab 拖动选区焦点；返回是否变化。
    pub fn select_to(&mut self, p: (u16, u16)) -> bool {
        self.cur_mut().select_to(p)
    }

    /// 活动 tab 全选已提交的滚动区行；没有内容返回 `false`。
    pub fn select_all(&mut self) -> bool {
        self.cur_mut().select_all()
    }

    /// 取消活动 tab 的选区；之前有选区返回 `true`。
    pub fn clear_selection(&mut self) -> bool {
        self.cur_mut().clear_selection()
    }

    /// 逻辑坐标 `p` 是否落在活动 tab 的选区里（右键保留选区的判据）。
    pub fn selection_contains(&self, p: (u16, u16)) -> bool {
        self.cur().selection_contains(p)
    }

    /// 活动 tab 逻辑行 `line` 上字节区间 `[start, end)` 的字符是否被选区覆盖。
    pub fn byte_selected(&self, line: u16, start: u16, end: u16) -> bool {
        self.cur().byte_selected(line, start, end)
    }

    /// 把活动 tab 的选区文本抄进 `out`，返回写入字节数（无选区为 0）。
    pub fn selected_text(&self, out: &mut [u8]) -> usize {
        self.cur().selected_text(out)
    }

    /// 把剪贴板文本粘贴进活动 tab 的输入行：只收可打印 ASCII（`\t`→空格，换行丢弃），
    /// 清掉选区并把回看复位到贴底；返回是否改了输入行。
    pub fn paste(&mut self, text: &str) -> bool {
        let cur = self.cur_mut();
        cur.clear_selection();
        let mut changed = false;
        for &b in text.as_bytes() {
            let c = match b {
                b'\t' => b' ',
                b'\r' | b'\n' => continue,
                0x20..=0x7E => b,
                _ => continue,
            };
            if cur.overflow {
                break;
            }
            if cur.in_len as usize >= TERM_INPUT_MAX {
                cur.overflow = true;
                cur.scroll = 0;
                changed = true;
                break;
            }
            let at = cur.in_len as usize;
            cur.input[at] = c;
            cur.in_len += 1;
            cur.scroll = 0;
            changed = true;
        }
        changed
    }

    /// 内核命令输出喂进活动 tab 的滚动区。
    pub fn feed(&mut self, bytes: &[u8]) {
        self.cur_mut().feed(bytes);
    }

    /// 一次命令输出结束：冲掉未换行的尾行。
    pub fn finish_output(&mut self) {
        self.cur_mut().finish_output();
    }

    /// `clear` / Ctrl+L：清空活动 tab 的滚动区。
    pub fn clear(&mut self) {
        self.cur_mut().clear();
    }

    /// `cd` 成功后同步活动 tab 的工作目录（提示符随之变化）。
    pub fn set_cwd(&mut self, cwd: &str) -> bool {
        self.cur_mut().set_cwd(cwd)
    }

    /// 活动 tab 的当前目录。
    pub fn cwd(&self) -> &str {
        self.cur().cwd()
    }

    /// 活动 tab 的输入行文本。
    pub fn input_text(&self) -> &str {
        self.cur().input_text()
    }

    /// 活动 tab 的提示符，写进调用方给的小缓冲。
    pub fn prompt<'a>(&self, buf: &'a mut [u8; TERM_PROMPT_MAX]) -> &'a str {
        self.cur().prompt(buf)
    }

    /// 活动 tab 的键入字节（回车把命令推进共享历史并挂起请求）。
    pub fn key(&mut self, c: u8) -> bool {
        let TermTabs {
            tabs,
            active,
            hist,
            req,
            ..
        } = self;
        let a = (*active as usize).min(TERM_TABS - 1);
        // 键入任何按键都先放弃选区（与 Windows Terminal 一致：打字即取消选中）。
        tabs[a].clear_selection();
        tabs[a].key(c, hist, req)
    }

    /// 取走待执行命令（取走即清空）。
    pub fn take_request(&mut self) -> Option<TermRequest> {
        self.req.take()
    }

    /// 上翻历史（`UI_UP`），结果写进活动 tab 的输入行。
    pub fn history_up(&mut self) -> bool {
        if !self.hist.up() {
            return false;
        }
        let a = self.active_tab();
        self.tabs[a].set_input(self.hist.current());
        true
    }

    /// 下翻历史（`UI_DOWN`）；回到 0 时清空输入（草稿不留）。
    pub fn history_down(&mut self) -> bool {
        if !self.hist.down() {
            return false;
        }
        let a = self.active_tab();
        self.tabs[a].set_input(self.hist.current());
        true
    }
}

impl Default for TermTabs {
    fn default() -> Self {
        Self::new()
    }
}


/// 把秒数写成 `HH:MM:SS`（小时可超过两位），返回写入字节数。
pub fn write_hms(secs: u32, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 20];
    let h = secs / 3600;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    let mut n = 0usize;
    if h < 10 {
        tmp[n] = b'0';
        n += 1;
    }
    n += write_u32(&mut tmp[n..], h);
    tmp[n] = b':';
    n += 1;
    tmp[n] = b'0' + ((m / 10) % 10) as u8;
    tmp[n + 1] = b'0' + (m % 10) as u8;
    n += 2;
    tmp[n] = b':';
    n += 1;
    tmp[n] = b'0' + ((s / 10) % 10) as u8;
    tmp[n + 1] = b'0' + (s % 10) as u8;
    n += 2;
    let c = n.min(out.len());
    out[..c].copy_from_slice(&tmp[..c]);
    c
}

fn write_u32(out: &mut [u8], v: u32) -> usize {
    let mut digits = [0u8; 10];
    let mut i = 10usize;
    let mut x = v;
    loop {
        i -= 1;
        digits[i] = b'0' + (x % 10) as u8;
        x /= 10;
        if x == 0 {
            break;
        }
    }
    let n = (10 - i).min(out.len());
    out[..n].copy_from_slice(&digits[i..i + n]);
    n
}

// ---------------------------------------------------------------------------
// 编辑器（由独立 crate aui-editor 提供，ADR-814）
// ---------------------------------------------------------------------------

/// 编辑器内核类型（从 openidea 抽取，独立文件夹 `crates/aui-editor/`）。
pub use aui_editor::Editor as EditorState;

/// 编辑器缓冲上限（字节；来自 aui-editor 的 `BUF_CAP`）。
pub const ED_BUF: usize = aui_editor::BUF_CAP;

/// 编辑器当前文档的来源元数据（标签名 / 是否只读 / 是否来自文档目录）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorFileInfo {
    name: [u8; FILE_NAME_CAP],
    len: u8,
    /// 来自文件管理器的文档目录（`/DOCS`）。
    pub docs: bool,
    /// 根卷只读：保存不会写回盘。
    pub read_only: bool,
}

impl EditorFileInfo {
    /// 内置演示文档 `待办.txt`（可保存到内存）。
    pub const DEMO: Self = EditorFileInfo::new_const("待办.txt", false, false);

    const fn new_const(name: &str, docs: bool, read_only: bool) -> Self {
        let src = name.as_bytes();
        let mut buf = [0u8; FILE_NAME_CAP];
        let mut i = 0usize;
        while i < src.len() && i < FILE_NAME_CAP {
            buf[i] = src[i];
            i += 1;
        }
        EditorFileInfo {
            name: buf,
            len: i as u8,
            docs,
            read_only,
        }
    }

    /// 文件名（非法 UTF-8 返回空串）。
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.len as usize]).unwrap_or("")
    }

    /// 设置当前文档元数据。
    pub fn set(&mut self, name: &str, docs: bool, read_only: bool) {
        *self = Self::new_const(name, docs, read_only);
    }
}

/// 初始文档（与 host-ui 桌面上的 `待办.txt` 呼应）。
pub const TODO_INIT: &str = "待办.txt\nTODO: 给 AUI 桌面接上设置页\nTODO: 文件管理器显示演示目录\nTODO: 终端命令行可用\nTODO: 把桌面打进 live ISO\n";
