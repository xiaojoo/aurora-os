//! AUI 桌面内置应用的状态机、演示模型与桌面图标排列逻辑。
//!
//! 这一层**不碰像素**（绘制在 `paint.rs`），因此全部逻辑都能在宿主上直接测试。
//! 桌面图标表、大小档位与四种排序方式是 `crates/host-ui/src/desktop.rs` 的
//! no_std / 无堆移植：图标顺序、图标大小、排序语义与宿主原型逐项对账。

use core::cmp::Ordering;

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
// 终端（进程内演示 auish）
// ---------------------------------------------------------------------------

/// 终端滚动区保留的行数。
pub const TERM_LINES: usize = 20;
/// 单行最大字节数。
pub const TERM_LINE_BYTES: usize = 56;
/// 输入行最大字节数。
pub const TERM_INPUT_MAX: usize = 40;

/// 终端状态：滚动区 + 当前输入行 + 向上回看的偏移（0 = 贴底）。
pub struct TermState {
    lines: [[u8; TERM_LINE_BYTES]; TERM_LINES],
    lens: [u8; TERM_LINES],
    count: u8,
    input: [u8; TERM_INPUT_MAX],
    in_len: u8,
    /// 从底部向上回看的行数（0 = 显示最新）。
    pub scroll: u8,
}

impl TermState {
    /// 新建终端：两行欢迎语 + 空输入。
    pub fn new() -> Self {
        let mut t = TermState {
            lines: [[0u8; TERM_LINE_BYTES]; TERM_LINES],
            lens: [0u8; TERM_LINES],
            count: 0,
            input: [0u8; TERM_INPUT_MAX],
            in_len: 0,
            scroll: 0,
        };
        t.push_line("AuroraUI 终端 — 输入 help 查看命令");
        t.push_line("进程内演示终端，未连接 shell 进程");
        t
    }

    /// 追加一行（超长截断；满 20 行时整体上移丢最旧一行）。
    pub fn push_bytes(&mut self, src: &[u8]) {
        let n = if src.len() > TERM_LINE_BYTES {
            TERM_LINE_BYTES
        } else {
            src.len()
        };
        let mut idx = self.count as usize;
        if idx >= TERM_LINES {
            self.lines.copy_within(1..TERM_LINES, 0);
            self.lens.copy_within(1..TERM_LINES, 0);
            idx = TERM_LINES - 1;
        } else {
            self.count += 1;
        }
        self.lines[idx][..n].copy_from_slice(&src[..n]);
        self.lens[idx] = n as u8;
    }

    /// 追加一行 `&str`。
    pub fn push_line(&mut self, s: &str) {
        self.push_bytes(s.as_bytes());
    }

    /// 第 `i` 行文本。
    pub fn line(&self, i: usize) -> &str {
        if i >= self.count as usize {
            return "";
        }
        core::str::from_utf8(&self.lines[i][..self.lens[i] as usize]).unwrap_or("")
    }

    /// 滚动区已有行数。
    pub const fn count(&self) -> u8 {
        self.count
    }

    /// 当前输入行文本。
    pub fn input_text(&self) -> &str {
        core::str::from_utf8(&self.input[..self.in_len as usize]).unwrap_or("")
    }

    /// 最大回看偏移（不给负数）。
    pub fn max_scroll(&self, visible: usize) -> u8 {
        self.count.saturating_sub(visible.min(TERM_LINES) as u8)
    }

    /// 滚轮/方向调整回看偏移；返回是否变化。
    pub fn scroll_by(&mut self, delta: i32, visible: usize) -> bool {
        let max = self.max_scroll(visible) as i32;
        let next = (self.scroll as i32 + delta).clamp(0, max) as u8;
        let changed = next != self.scroll;
        self.scroll = next;
        changed
    }

    /// 键入一个字节（可打印 ASCII / 退格 / 回车）。返回是否改变状态。
    pub fn key(&mut self, c: u8, uptime_s: Option<u32>) -> bool {
        match c {
            0x08 | 0x7F => {
                if self.in_len == 0 {
                    return false;
                }
                self.in_len -= 1;
                true
            }
            0x0D | 0x0A => {
                let mut cmd = [0u8; TERM_INPUT_MAX];
                let n = self.in_len as usize;
                cmd[..n].copy_from_slice(&self.input[..n]);
                let word = core::str::from_utf8(&cmd[..n]).unwrap_or("").trim();
                let mut echo = [0u8; TERM_LINE_BYTES];
                let prefix = b"aurora> ";
                let pn = prefix.len();
                let cn = n.min(TERM_LINE_BYTES - pn);
                echo[..pn].copy_from_slice(prefix);
                echo[pn..pn + cn].copy_from_slice(&cmd[..cn]);
                self.push_bytes(&echo[..pn + cn]);
                self.in_len = 0;
                self.scroll = 0;
                if !word.is_empty() {
                    self.run(word, uptime_s);
                }
                true
            }
            0x20..=0x7E => {
                if self.in_len as usize >= TERM_INPUT_MAX {
                    return false;
                }
                self.input[self.in_len as usize] = c;
                self.in_len += 1;
                true
            }
            _ => false,
        }
    }

    fn run(&mut self, cmd: &str, uptime_s: Option<u32>) {
        let mut it = cmd.splitn(2, ' ');
        let word = it.next().unwrap_or("");
        let rest = it.next().unwrap_or("").trim();
        match word {
            "help" => {
                self.push_line("可用命令: help ls uname about date echo clear");
                self.push_line("说明: 这是 aui-desktop 的进程内演示终端。");
            }
            "ls" => self.push_line("DOCS/  PROJECT/  HELLO.ELF  LOG.TXT  NOTES.TXT"),
            "uname" => self.push_line("Aurora OS 0.1 x86_64 (AUI Desktop)"),
            "about" => self.push_line("AuroraUI Desktop — 自研 AUI 图形框架"),
            "date" => {
                let mut out = [0u8; 32];
                let mut n = 0usize;
                for b in "运行时间 ".as_bytes() {
                    out[n] = *b;
                    n += 1;
                }
                match uptime_s {
                    Some(s) => n += write_hms(s, &mut out[n..n + 8]),
                    None => {
                        for b in b"--:--:--" {
                            out[n] = *b;
                            n += 1;
                        }
                    }
                }
                self.push_bytes(&out[..n]);
            }
            "echo" => self.push_line(rest),
            "clear" => {
                self.count = 0;
                self.scroll = 0;
            }
            _ => {
                let mut out = [0u8; TERM_LINE_BYTES];
                let head = "auish: 未找到命令: ".as_bytes();
                let mut n = 0usize;
                for b in head {
                    out[n] = *b;
                    n += 1;
                }
                for b in word.as_bytes() {
                    if n >= TERM_LINE_BYTES {
                        break;
                    }
                    out[n] = *b;
                    n += 1;
                }
                self.push_bytes(&out[..n]);
            }
        }
    }
}

impl Default for TermState {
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
// 文件（进程内静态目录模型；明确未接 VFS）
// ---------------------------------------------------------------------------

/// 文件管理器里的四个位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FileDir {
    /// 此电脑（卷根演示）。
    #[default]
    Root,
    /// 文档。
    Docs,
    /// 项目资料。
    Project,
    /// 回收站（空）。
    Trash,
}

/// 侧栏四个位置（与设置页/绘制顺序一致）。
pub const FILE_DIRS: [FileDir; 4] = [
    FileDir::Root,
    FileDir::Docs,
    FileDir::Project,
    FileDir::Trash,
];

/// 一个演示目录项。
#[derive(Clone, Copy, Debug)]
pub struct FileEntry {
    /// 名称。
    pub name: &'static str,
    /// 是否目录。
    pub is_dir: bool,
    /// 显示用大小文本。
    pub size: &'static str,
    /// 显示用类型文本。
    pub kind: &'static str,
}

const ROOT_ENTRIES: [FileEntry; 5] = [
    FileEntry {
        name: "DOCS",
        is_dir: true,
        size: "—",
        kind: "目录",
    },
    FileEntry {
        name: "PROJECT",
        is_dir: true,
        size: "—",
        kind: "目录",
    },
    FileEntry {
        name: "HELLO.ELF",
        is_dir: false,
        size: "17 KB",
        kind: "程序",
    },
    FileEntry {
        name: "LOG.TXT",
        is_dir: false,
        size: "4 KB",
        kind: "文本",
    },
    FileEntry {
        name: "NOTES.TXT",
        is_dir: false,
        size: "1 KB",
        kind: "文本",
    },
];
const DOCS_ENTRIES: [FileEntry; 2] = [
    FileEntry {
        name: "NESTED.TXT",
        is_dir: false,
        size: "1 KB",
        kind: "文本",
    },
    FileEntry {
        name: "README.TXT",
        is_dir: false,
        size: "2 KB",
        kind: "文本",
    },
];
const PROJECT_ENTRIES: [FileEntry; 3] = [
    FileEntry {
        name: "DOCS",
        is_dir: true,
        size: "—",
        kind: "目录",
    },
    FileEntry {
        name: "HELLO.ELF",
        is_dir: false,
        size: "17 KB",
        kind: "程序",
    },
    FileEntry {
        name: "LOG.TXT",
        is_dir: false,
        size: "4 KB",
        kind: "文本",
    },
];
const TRASH_ENTRIES: [FileEntry; 0] = [];

impl FileDir {
    /// 侧栏编号 0..3。
    pub const fn index(self) -> u8 {
        match self {
            FileDir::Root => 0,
            FileDir::Docs => 1,
            FileDir::Project => 2,
            FileDir::Trash => 3,
        }
    }

    /// 由侧栏编号还原。
    pub const fn from_index(i: u8) -> FileDir {
        match i {
            1 => FileDir::Docs,
            2 => FileDir::Project,
            3 => FileDir::Trash,
            _ => FileDir::Root,
        }
    }

    /// 侧栏/标题名称。
    pub const fn title(self) -> &'static str {
        match self {
            FileDir::Root => "此电脑",
            FileDir::Docs => "文档",
            FileDir::Project => "项目资料",
            FileDir::Trash => "回收站",
        }
    }

    /// 面包屑文本（含根）。
    pub const fn breadcrumb(self) -> &'static str {
        match self {
            FileDir::Root => "此电脑",
            FileDir::Docs => "此电脑 / 文档",
            FileDir::Project => "此电脑 / 项目资料",
            FileDir::Trash => "此电脑 / 回收站",
        }
    }

    /// 目录项列表。
    pub fn entries(self) -> &'static [FileEntry] {
        match self {
            FileDir::Root => &ROOT_ENTRIES,
            FileDir::Docs => &DOCS_ENTRIES,
            FileDir::Project => &PROJECT_ENTRIES,
            FileDir::Trash => &TRASH_ENTRIES,
        }
    }

    /// 进入子目录（只认 DOCS / PROJECT 两个名字）。
    pub fn child(self, name: &str) -> Option<FileDir> {
        match name {
            "DOCS" => Some(FileDir::Docs),
            "PROJECT" => Some(FileDir::Project),
            _ => None,
        }
    }
}

/// 文件管理器状态：当前目录 + 选中行（-1 = 无）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilesState {
    /// 当前目录。
    pub dir: FileDir,
    /// 选中行；`sel` 超出 `entries().len()` 时按无选中处理。
    pub sel: i16,
}

impl FilesState {
    /// 新状态：此电脑根，无选中。
    pub const fn new() -> Self {
        FilesState {
            dir: FileDir::Root,
            sel: -1,
        }
    }

    /// 打开某个目录（清掉选中）。
    pub fn open(&mut self, dir: FileDir) {
        self.dir = dir;
        self.sel = -1;
    }

    /// 点击第 `row` 行：第一次选中，已选中目录再点一次进入。返回是否变化。
    pub fn click_row(&mut self, row: usize) -> bool {
        let entries = self.dir.entries();
        let Some(e) = entries.get(row) else {
            return false;
        };
        if self.sel == row as i16 {
            if e.is_dir {
                if let Some(d) = self.dir.child(e.name) {
                    self.open(d);
                    return true;
                }
            }
            return false;
        }
        self.sel = row as i16;
        true
    }
}

impl Default for FilesState {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// 编辑器（固定 384 字节缓冲的纯文本编辑）
// ---------------------------------------------------------------------------

/// 编辑器缓冲上限（字节）。
pub const ED_BUF: usize = 384;

/// 初始文档（与 host-ui 桌面上的 `待办.txt` 呼应）。
pub const TODO_INIT: &str = "待办.txt\n- 给 AUI 桌面接上设置页\n- 文件管理器显示演示目录\n- 终端命令行可用\n- 把桌面打进 live ISO\n";

/// 编辑器状态：UTF-8 字节缓冲 + 已修改标记 + 首行可见行号。
pub struct EditorState {
    buf: [u8; ED_BUF],
    len: u16,
    /// 首行可见行号（滚轮/输入时夹紧）。
    pub scroll: u16,
    /// 是否改过（初始内容不算修改）。
    pub dirty: bool,
}

impl EditorState {
    /// 新建编辑器，装入初始 `待办.txt` 内容。
    pub fn new() -> Self {
        let mut buf = [0u8; ED_BUF];
        let init = TODO_INIT.as_bytes();
        let n = init.len().min(ED_BUF);
        buf[..n].copy_from_slice(&init[..n]);
        EditorState {
            buf,
            len: n as u16,
            scroll: 0,
            dirty: false,
        }
    }

    /// 全文。
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }

    /// 字节长度。
    pub const fn byte_len(&self) -> u16 {
        self.len
    }

    /// 字符数（UTF-8 标量个数）。
    pub fn chars(&self) -> u32 {
        self.text().chars().count() as u32
    }

    /// 逻辑行数（至少 1）。
    pub fn line_count(&self) -> u16 {
        let mut n = 1u16;
        for &b in &self.buf[..self.len as usize] {
            if b == b'\n' {
                n += 1;
            }
        }
        n
    }

    /// 光标所在行（最后一行，0 基）。
    pub fn cursor_line(&self) -> u16 {
        self.line_count().saturating_sub(1)
    }

    /// 第 `idx` 行文本（不含换行符；越界返回空串）。
    pub fn line(&self, idx: u16) -> &str {
        let bytes = &self.buf[..self.len as usize];
        let mut line = 0u16;
        let mut start = 0usize;
        let mut i = 0usize;
        while i <= bytes.len() {
            let at_end = i == bytes.len();
            if at_end || bytes[i] == b'\n' {
                if line == idx {
                    return core::str::from_utf8(&bytes[start..i]).unwrap_or("");
                }
                line += 1;
                start = i + 1;
            }
            i += 1;
        }
        ""
    }

    /// 键入一个字节：可打印 ASCII / 回车；返回是否改变。
    pub fn key(&mut self, c: u8) -> bool {
        if c == 0x0D || c == 0x0A {
            return self.push_byte(b'\n');
        }
        if (0x20..=0x7E).contains(&c) {
            return self.push_byte(c);
        }
        false
    }

    fn push_byte(&mut self, b: u8) -> bool {
        if self.len as usize >= ED_BUF {
            return false;
        }
        self.buf[self.len as usize] = b;
        self.len += 1;
        self.dirty = true;
        true
    }

    /// UTF-8 安全退格：删掉最后一个完整字符（continuation 字节一并删）。返回是否改变。
    pub fn backspace(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        let mut i = self.len as usize - 1;
        while i > 0 && (self.buf[i] & 0xC0) == 0x80 {
            i -= 1;
        }
        self.len = i as u16;
        self.dirty = true;
        true
    }

    /// 按可见行数夹紧滚动并把光标行带入视口。
    pub fn ensure_cursor_visible(&mut self, visible: u16) {
        let vis = visible.max(1);
        let cur = self.cursor_line();
        if cur < self.scroll {
            self.scroll = cur;
        }
        if cur >= self.scroll.saturating_add(vis) {
            self.scroll = cur.saturating_add(1).saturating_sub(vis);
        }
        self.clamp_scroll(vis);
    }

    /// 滚轮滚动（正 = 向上回看，首行行号减小）。
    pub fn scroll_by(&mut self, delta: i32, visible: u16) -> bool {
        let max = self.line_count().saturating_sub(visible.max(1)) as i32;
        let next = (self.scroll as i32 - delta).clamp(0, max) as u16;
        let changed = next != self.scroll;
        self.scroll = next;
        changed
    }

    /// 把 `scroll` 夹在 `[0, max(0, 行数 - 可见行数)]`。
    pub fn clamp_scroll(&mut self, visible: u16) {
        let max = self.line_count().saturating_sub(visible.max(1));
        if self.scroll > max {
            self.scroll = max;
        }
    }
}

impl Default for EditorState {
    fn default() -> Self {
        Self::new()
    }
}
