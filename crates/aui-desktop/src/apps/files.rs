//! AUI 文件管理器模型（进程内固定容量演示文件树，未接 VFS）。
//!
//! 参考 Arke 的路径/排序/回收站/操作模型与 WinRust Explorer 的多选/详情/视图开关，
//! 全部使用固定容量数组与栈内缓冲区，保持 `no_std`、零堆、零 `unsafe`。

use core::cmp::Ordering;

/// 文件名最大 UTF-8 字节数（中文按 3 字节计）。
pub const FILE_NAME_CAP: usize = 32;
pub const SEARCH_CAP: usize = 24;
/// 路径编辑缓冲区最大字节数。
pub const PATH_CAP: usize = 56;
pub const NOTICE_CAP: usize = 56;

/// 每个目录最多存放 8 项（`selected` 位图恰好 8 位）。
pub const DIR_ENTRY_CAP: usize = 8;
/// 目录槽总数：13 个基础目录 + 5 个动态目录槽（Linux 根目录树与 /w 快照）。
pub const DIR_POOL: usize = 18;
pub const BASE_DIRS: usize = 13;
pub const TRASH_CAP: usize = 6;
pub const CLIP_CAP: usize = 4;
pub const HIST_CAP: usize = 12;

/// 基础目录数量（兼容旧导出名）。
pub const FILE_DIRS: usize = BASE_DIRS;

/// 文件类型：文件夹。
pub const FK_DIR: u8 = 0;
/// 文件类型：文档。
pub const FK_DOC: u8 = 1;
/// 文件类型：图片。
pub const FK_IMAGE: u8 = 2;
/// 文件类型：源代码。
pub const FK_CODE: u8 = 3;
/// 文件类型：纯文本。
pub const FK_TEXT: u8 = 4;
/// 文件类型：程序或归档。
pub const FK_BIN: u8 = 5;
/// 文件类型：音频。
pub const FK_AUDIO: u8 = 6;

/// 排序键：名称（按不区分大小写的字典序）。
pub const FS_SORT_NAME: u8 = 0;
/// 排序键：大小。
pub const FS_SORT_SIZE: u8 = 1;
/// 排序键：修改日期。
pub const FS_SORT_DATE: u8 = 2;

/// 日期显示档（越小越新，排序时按此值升序 = 最新在前）。
pub const DATE_LABELS: [&str; 10] = [
    "刚刚",
    "今天 14:20",
    "今天 09:12",
    "昨天 18:40",
    "11-24 10:20",
    "11-22 09:30",
    "11-20 16:05",
    "11-18 12:00",
    "3 天前",
    "上周",
];

/// 文件右键菜单宽度（像素）。
pub const FS_MENU_W: u16 = 188;
/// 普通目录右键菜单高度（10 项）。
pub const FS_MENU_NORMAL_H: u16 = 319;
/// 回收站右键菜单高度（4 项）。
pub const FS_MENU_TRASH_H: u16 = 133;
/// “更多”菜单宽度（像素）。
pub const FS_MORE_W: u16 = 210;
/// “更多”菜单高度（4 个开关）。
pub const FS_MORE_H: u16 = 140;

/// 当前目录右键菜单项（普通目录视图）。
pub const FS_MENU_NORMAL_LABELS: [&str; 10] = [
    "刷新",
    "打开",
    "打开方式",
    "新建文件夹",
    "新建文本文档",
    "重命名",
    "复制",
    "剪切",
    "粘贴",
    "删除",
];

/// 回收站右键菜单项。
pub const FS_MENU_TRASH_LABELS: [&str; 4] = ["刷新", "还原", "永久删除", "清空回收站"];

/// “更多”视图选项（对齐 host-ui FilesApp 的四个开关）。
pub const FS_MORE_LABELS: [&str; 4] = [
    "显示复选框",
    "显示文件扩展名",
    "显示隐藏项目",
    "显示行分隔线",
];

/// 打开文件后建议切换到的内置应用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenTarget {
    /// 用文本编辑器打开。
    Editor,
    /// 用图片查看器打开。
    Photos,
    /// 用浏览器打开。
    Browser,
    /// 用终端打开。
    Terminal,
}

/// 文件管理器交给编辑器的真实文件请求（固定容量，零堆）。
///
/// 内核桌面循环拿它去只读 FAT32 根卷/文档目录读取内容；`docs=true` 表示
/// 文件位于根卷的文档目录（文件管理器里的 `Documents` 槽）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenFileRequest {
    /// 文件名 UTF-8 字节。
    pub name: [u8; FILE_NAME_CAP],
    /// 有效长度。
    pub len: u8,
    /// 是否位于文档目录。
    pub docs: bool,
}

impl OpenFileRequest {
    /// 空请求。
    pub const EMPTY: Self = OpenFileRequest {
        name: [0u8; FILE_NAME_CAP],
        len: 0,
        docs: false,
    };

    /// 文件名（非法 UTF-8 返回空串）。
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.len as usize]).unwrap_or("")
    }
}

/// 大文件只读分页浏览的下一页读取请求（桌面 → 内核）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorPageRequest {
    /// 来源文件。
    pub file: OpenFileRequest,
    /// 文件内起始字节偏移。
    pub offset: u32,
    /// 窗口首行绝对行号（0 基；`lines_known=false` 时无效）。
    pub line_base: u32,
    /// 行号是否可信。
    pub lines_known: bool,
    /// 回退到上一页（加载后滚到页尾）。
    pub back: bool,
    /// 从 `offset` 起寻找下一个换行再开始窗口（跳到 EOF 用）。
    pub align_start: bool,
    /// 加载后滚到窗口底部。
    pub scroll_to_end: bool,
}

/// 文件目录标识（基础目录为枚举，复制出的动态目录带槽号）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileDir {
    /// 根目录 `/`。
    Root,
    /// 用户主目录 `/home/aurora`。
    Home,
    /// 隐藏配置目录 `/home/aurora/.aurora`。
    Aurora,
    /// 桌面目录。
    Desktop,
    /// 文档目录。
    Documents,
    /// 下载目录。
    Downloads,
    /// 图片目录。
    Pictures,
    /// 音乐目录。
    Music,
    /// 项目资料目录。
    Projects,
    /// 内核文档目录。
    KernelDocs,
    /// 设计稿目录。
    Design,
    /// 外接 U 盘目录。
    Usb,
    /// 回收站。
    Trash,
    /// 运行时克隆或新建的目录槽（槽号）。
    Dynamic(u8),
}

impl FileDir {
    /// 返回基础目录对应的固定槽号。
    pub const fn index(self) -> u8 {
        match self {
            FileDir::Root => 0,
            FileDir::Home => 1,
            FileDir::Aurora => 2,
            FileDir::Desktop => 3,
            FileDir::Documents => 4,
            FileDir::Downloads => 5,
            FileDir::Pictures => 6,
            FileDir::Music => 7,
            FileDir::Projects => 8,
            FileDir::KernelDocs => 9,
            FileDir::Design => 10,
            FileDir::Usb => 11,
            FileDir::Trash => 12,
            FileDir::Dynamic(slot) => slot,
        }
    }

    /// 从槽号还原目录标识。
    pub const fn from_slot(slot: u8) -> Self {
        match slot {
            0 => FileDir::Root,
            1 => FileDir::Home,
            2 => FileDir::Aurora,
            3 => FileDir::Desktop,
            4 => FileDir::Documents,
            5 => FileDir::Downloads,
            6 => FileDir::Pictures,
            7 => FileDir::Music,
            8 => FileDir::Projects,
            9 => FileDir::KernelDocs,
            10 => FileDir::Design,
            11 => FileDir::Usb,
            12 => FileDir::Trash,
            other => FileDir::Dynamic(other),
        }
    }

    /// 返回侧栏与面包屑使用的显示名。
    pub const fn title(self) -> &'static str {
        match self {
            FileDir::Root => "系统盘",
            FileDir::Home => "主目录",
            FileDir::Aurora => "aurora",
            FileDir::Desktop => "桌面",
            FileDir::Documents => "文档",
            FileDir::Downloads => "下载",
            FileDir::Pictures => "图片",
            FileDir::Music => "音乐",
            FileDir::Projects => "项目资料",
            FileDir::KernelDocs => "内核文档",
            FileDir::Design => "设计稿",
            FileDir::Usb => "数据盘 /w",
            FileDir::Trash => "回收站",
            FileDir::Dynamic(_) => "文件夹",
        }
    }
}

/// 单个文件/目录条目（固定 44 字节：name 32 + 4 元数据 + size 4 + 精确字节 4）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileEntry {
    name: [u8; FILE_NAME_CAP],
    name_len: u8,
    kind: u8,
    date: u8,
    child: u8,
    size_kb: u32,
    /// 真实文件系统回填的精确字节数；0 表示沿用 `size_kb` 的设计稿口径。
    bytes: u32,
}

impl FileEntry {
    const EMPTY: Self = Self {
        name: [0u8; FILE_NAME_CAP],
        name_len: 0,
        kind: 0,
        date: 0,
        child: 0,
        size_kb: 0,
        bytes: 0,
    };

    /// 构造一条文件/文件夹项（设计稿演示数据，按 KB 计）。
    pub fn new(name: &str, kind: u8, size_kb: u32, date: u8, child: u8) -> Self {
        let mut e = Self {
            name: [0u8; FILE_NAME_CAP],
            name_len: 0,
            kind,
            date,
            child,
            size_kb,
            bytes: 0,
        };
        e.set_name(name);
        e
    }

    /// 由真实文件系统目录项构造（ADR-812）：按扩展名推断图标类型，保留精确字节数。
    pub fn from_fs(name: &str, is_dir: bool, bytes: u32, child: u8) -> Self {
        let kind = if is_dir { FK_DIR } else { kind_from_name(name) };
        let size_kb = if bytes == 0 { 0 } else { (bytes + 1023) / 1024 };
        let mut e = Self {
            name: [0u8; FILE_NAME_CAP],
            name_len: 0,
            kind,
            date: 0,
            child,
            size_kb,
            bytes,
        };
        e.set_name(name);
        e
    }

    /// 替换条目名称；超长或为空时返回 false。
    pub fn set_name(&mut self, name: &str) -> bool {
        let mut n = 0usize;
        for ch in name.chars() {
            let len = ch.len_utf8();
            if n + len > FILE_NAME_CAP {
                break;
            }
            let mut b = [0u8; 4];
            ch.encode_utf8(&mut b);
            self.name[n..n + len].copy_from_slice(&b[..len]);
            n += len;
        }
        if n == 0 {
            return false;
        }
        self.name_len = n as u8;
        self.name[n..].fill(0);
        true
    }

    /// 返回条目名称。
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("")
    }

    /// 返回 `FK_*` 文件类型。
    pub const fn kind(&self) -> u8 {
        self.kind
    }

    /// 是否为文件夹。
    pub const fn is_dir(&self) -> bool {
        self.kind == FK_DIR
    }

    /// 返回占用大小（KB；文件夹为 0）。
    pub const fn size_kb(&self) -> u32 {
        self.size_kb
    }

    /// 返回精确字节数（真实文件系统条目）；设计稿条目由 KB 口径折算。
    pub const fn size_bytes(&self) -> u32 {
        if self.bytes != 0 {
            self.bytes
        } else {
            self.size_kb.saturating_mul(1024)
        }
    }

    /// 返回修改日期档位（越小越新）。
    pub const fn date(&self) -> u8 {
        self.date
    }

    /// 返回修改日期的显示文案。
    pub fn date_label(&self) -> &'static str {
        DATE_LABELS
            .get(self.date as usize)
            .copied()
            .unwrap_or("未知")
    }

    /// 返回文件夹对应的子目录槽号（非文件夹为 0）。
    pub const fn child(&self) -> u8 {
        self.child
    }

    /// 是否位于回收站来源位置（当前目录或回收站）。
    pub fn name_without_ext(&self) -> &str {
        let n = self.name();
        if self.is_dir() {
            return n;
        }
        if let Some(dot) = n.rfind('.') {
            if dot > 0 {
                return &n[..dot];
            }
        }
        n
    }
}

fn kind_from_name(name: &str) -> u8 {
    let b = name.as_bytes();
    let mut dot = None;
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'.' {
            dot = Some(i);
        }
        i += 1;
    }
    let Some(d) = dot else { return FK_BIN };
    let ext = &b[d + 1..];
    let eq = |want: &[u8]| {
        ext.len() == want.len()
            && ext
                .iter()
                .zip(want.iter())
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
    };
    if eq(b"doc") || eq(b"docx") || eq(b"pdf") || eq(b"odt") {
        FK_DOC
    } else if eq(b"png") || eq(b"jpg") || eq(b"jpeg") || eq(b"gif") || eq(b"bmp") {
        FK_IMAGE
    } else if eq(b"rs")
        || eq(b"c")
        || eq(b"h")
        || eq(b"cpp")
        || eq(b"hpp")
        || eq(b"py")
        || eq(b"js")
        || eq(b"jsx")
        || eq(b"ts")
        || eq(b"tsx")
        || eq(b"vue")
        || eq(b"java")
        || eq(b"kt")
        || eq(b"go")
        || eq(b"sh")
        || eq(b"sql")
        || eq(b"toml")
        || eq(b"json")
        || eq(b"xml")
        || eq(b"gradle")
        || eq(b"html")
        || eq(b"css")
        || eq(b"scss")
        || eq(b"yaml")
        || eq(b"yml")
    {
        FK_CODE
    } else if eq(b"txt") || eq(b"md") || eq(b"log") || eq(b"cfg") || eq(b"ini") {
        FK_TEXT
    } else if eq(b"mp3") || eq(b"wav") || eq(b"flac") || eq(b"ogg") {
        FK_AUDIO
    } else {
        FK_BIN
    }
}

/// 真实文件系统目录快照槽位数（Linux 根目录树 + 文档/用户目录 + `/w` 可写卷）。
pub const FS_SNAPSHOT_DIRS: usize = 18;

/// 可写卷动作文件名缓冲（FAT 8.3 上限 `XXXXXXXX.XXX` = 12 字节）。
pub const FS_ACTION_NAME_CAP: usize = 12;

/// 文件管理器发往内核的可写卷动作（ADR-838；零堆定长）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesAction {
    /// 在 `/w` 根目录新建空文件；`name` 必须是合法 8.3 名（ASCII）。
    CreateFile {
        /// 8.3 文件名原始字节（不足部分补 0）。
        name: [u8; FS_ACTION_NAME_CAP],
        /// 文件名有效长度。
        name_len: u8,
    },
    /// 删除 `/w` 根目录中的文件。
    Delete {
        /// 8.3 文件名原始字节（不足部分补 0）。
        name: [u8; FS_ACTION_NAME_CAP],
        /// 文件名有效长度。
        name_len: u8,
    },
}

impl FilesAction {
    /// 动作目标的 8.3 文件名切片。
    pub fn name_bytes(&self) -> &[u8] {
        match self {
            FilesAction::CreateFile { name, name_len } | FilesAction::Delete { name, name_len } => {
                &name[..(*name_len as usize).min(FS_ACTION_NAME_CAP)]
            }
        }
    }
}

/// 一个目录的真实条目快照（固定容量，零堆）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FsSnapshotDir {
    /// 目录槽号。
    pub slot: u8,
    /// 父目录槽号。
    pub parent: u8,
    /// 该目录是否允许写操作（ADR-838：`/w` 可写卷槽为 true，根/DOCS 为 false）。
    pub writable: bool,
    /// 有效条目数。
    pub len: u8,
    /// 固定容量条目数组。
    pub entries: [FileEntry; DIR_ENTRY_CAP],
}

impl FsSnapshotDir {
    const EMPTY: Self = Self {
        slot: 0,
        parent: 0,
        writable: false,
        len: 0,
        entries: [FileEntry::EMPTY; DIR_ENTRY_CAP],
    };

    /// 新建一个空目录快照。
    pub const fn empty(slot: u8, parent: u8) -> Self {
        let mut d = Self::EMPTY;
        d.slot = slot;
        d.parent = parent;
        d
    }

    /// 追加条目；超出固定容量时返回 false。
    pub fn push(&mut self, e: FileEntry) -> bool {
        if self.len as usize >= DIR_ENTRY_CAP {
            return false;
        }
        self.entries[self.len as usize] = e;
        self.len += 1;
        true
    }

    /// 当前条目数。
    pub const fn len(&self) -> usize {
        self.len as usize
    }
}

/// 内核回填的文件系统真实目录快照（ADR-812）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FsSnapshot {
    /// 根卷是否成功挂载；未挂载时文件管理器显示空列表并提示。
    pub mounted: bool,
    /// 根卷是否只读；只读时写操作会给出提示而不改内存树。
    pub read_only: bool,
    /// 有效目录快照数。
    pub len: u8,
    /// 固定容量目录快照数组。
    pub dirs: [FsSnapshotDir; FS_SNAPSHOT_DIRS],
}

impl FsSnapshot {
    /// 新建未挂载的空快照。
    pub const fn empty() -> Self {
        Self {
            mounted: false,
            read_only: true,
            len: 0,
            dirs: [FsSnapshotDir::EMPTY; FS_SNAPSHOT_DIRS],
        }
    }

    /// 追加目录快照；超出固定槽位时忽略。
    pub fn push_dir(&mut self, d: FsSnapshotDir) {
        if self.len as usize >= FS_SNAPSHOT_DIRS {
            return;
        }
        self.dirs[self.len as usize] = d;
        self.len += 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DirData {
    entries: [FileEntry; DIR_ENTRY_CAP],
    len: u8,
    parent: u8,
}

impl DirData {
    const EMPTY: Self = Self {
        entries: [FileEntry::EMPTY; DIR_ENTRY_CAP],
        len: 0,
        parent: 0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TrashData {
    entry: FileEntry,
    origin: u8,
}

impl TrashData {
    const EMPTY: Self = Self {
        entry: FileEntry::EMPTY,
        origin: 0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Clipboard {
    entries: [FileEntry; CLIP_CAP],
    len: u8,
    source: u8,
    cut: bool,
    active: bool,
}

/// AUI 文件管理器状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilesState {
    // 切目录、换快照或重排后，即使同槽同名也不能复用旧语义节点。
    pub(crate) list_generation: u64,
    dirs: [DirData; DIR_POOL],
    dir_len: u8,
    trash: [TrashData; TRASH_CAP],
    /// 回收站当前条目数。
    pub trash_len: u8,
    clip: Clipboard,
    /// 当前打开的目录。
    pub dir: FileDir,
    history: [u8; HIST_CAP],
    hist_len: u8,
    hist_pos: u8,
    /// 当前主选中项的存储下标（回收站视图中为回收站下标）。
    pub sel: i16,
    selected: u8,
    /// 当前排序键（`FS_SORT_*`）。
    pub sort_key: u8,
    /// 排序是否升序；日期档升序表示最新在前。
    pub sort_asc: bool,
    search: [u8; SEARCH_CAP],
    /// 搜索输入缓冲区当前长度。
    pub search_len: u8,
    /// 搜索框是否聚焦。
    pub search_focus: bool,
    path_buf: [u8; PATH_CAP],
    /// 路径编辑缓冲区当前长度。
    pub path_len: u8,
    /// 路径栏是否处于编辑态。
    pub path_edit: bool,
    /// 路径栏最近一次提交是否失败（显示红框）。
    pub path_error: bool,
    /// 重命名输入缓冲区。
    pub rename: [u8; FILE_NAME_CAP],
    /// 重命名输入缓冲区当前长度。
    pub rename_len: u8,
    /// 是否处于重命名编辑态。
    pub renaming: bool,
    rename_idx: i16,
    /// 是否显示多选复选框列。
    pub show_checkboxes: bool,
    /// 是否显示文件扩展名。
    pub show_extensions: bool,
    /// 是否显示隐藏项目。
    pub show_hidden: bool,
    /// 是否显示行分隔线。
    pub show_borders: bool,
    /// “更多”菜单是否展开。
    pub more_open: bool,
    /// 右键菜单是否展开。
    pub menu_open: bool,
    /// 右键菜单左上角 X 坐标。
    pub menu_x: u16,
    /// 右键菜单左上角 Y 坐标。
    pub menu_y: u16,
    /// 右键菜单作用的行号（-1 表示空白处）。
    pub menu_row: i16,
    /// 图标缩放百分比（0–100）。
    pub zoom: u8,
    /// 列表滚动首行偏移。
    pub scroll: u8,
    /// 底部状态栏通知文本缓冲区。
    pub notice: [u8; NOTICE_CAP],
    /// 通知文本长度。
    pub notice_len: u8,
    /// 当前文件树读自真实快照（ADR-812/838）；此时写操作按目录槽位的 `writable` 位放行。
    pub read_only: bool,
    /// ADR-838：可写目录位图（bit slot；仅快照模式有效）。
    writable_mask: u16,
    /// 当前是否已回填真实快照（演示模式仍走内存写模型）。
    snapshot_mode: bool,
    /// 快照是否挂载（根卷读取成功）。
    mounted: bool,
    /// 等待内核执行的可写卷动作（长度 1；AUI 不直接写盘）。
    pending_action: Option<FilesAction>,
    opened_name: [u8; FILE_NAME_CAP],
    opened_len: u8,
    opened_docs: bool,
}

impl FilesState {
    /// 零初始化基线（编译期常量）：`Desktop` 初始化时直接内联到字段，
    /// 避免 debug 构建在启动栈上再复制一份 6 KiB 的 `FilesState` 临时值。
    pub const EMPTY: Self = Self {
        list_generation: 0,
        dirs: [DirData::EMPTY; DIR_POOL],
        dir_len: BASE_DIRS as u8,
        trash: [TrashData::EMPTY; TRASH_CAP],
        trash_len: 0,
        clip: Clipboard {
            entries: [FileEntry::EMPTY; CLIP_CAP],
            len: 0,
            source: 0,
            cut: false,
            active: false,
        },
        dir: FileDir::Documents,
        history: [0u8; HIST_CAP],
        hist_len: 0,
        hist_pos: 0,
        sel: -1,
        selected: 0,
        sort_key: FS_SORT_NAME,
        sort_asc: true,
        search: [0u8; SEARCH_CAP],
        search_len: 0,
        search_focus: false,
        path_buf: [0u8; PATH_CAP],
        path_len: 0,
        path_edit: false,
        path_error: false,
        rename: [0u8; FILE_NAME_CAP],
        rename_len: 0,
        renaming: false,
        rename_idx: -1,
        show_checkboxes: true,
        show_extensions: true,
        show_hidden: false,
        show_borders: true,
        more_open: false,
        menu_open: false,
        menu_x: 0,
        menu_y: 0,
        menu_row: -1,
        zoom: 38,
        scroll: 0,
        notice: [0u8; NOTICE_CAP],
        notice_len: 0,
        read_only: false,
        writable_mask: 0xFFFF,
        snapshot_mode: false,
        mounted: true,
        pending_action: None,
        opened_name: [0u8; FILE_NAME_CAP],
        opened_len: 0,
        opened_docs: false,
    };

    /// 原地恢复默认文件树并打开文档目录（不产生大结构体返回值）。
    pub fn reset_defaults(&mut self) {
        let generation = self.list_generation;
        *self = Self::EMPTY;
        self.list_generation = generation;
        self.invalidate_nodes();
        self.build_initial_tree();
        self.history[0] = FileDir::Documents.index();
        self.hist_len = 1;
        self.hist_pos = 0;
    }

    /// 构造默认文件树并打开文档目录。
    pub fn new() -> Self {
        let mut s = Self::EMPTY;
        s.reset_defaults();
        s
    }

    fn build_initial_tree(&mut self) {
        let d = u8::MAX;
        self.set_base(
            FileDir::Root.index(),
            FileDir::Root.index(),
            &[
                FileEntry::new("home", FK_DIR, 0, 0, FileDir::Home.index()),
                FileEntry::new("media", FK_DIR, 0, 1, FileDir::Usb.index()),
                FileEntry::new("README.txt", FK_TEXT, 2, 3, d),
            ],
        );
        self.set_base(
            FileDir::Home.index(),
            FileDir::Root.index(),
            &[FileEntry::new(
                "aurora",
                FK_DIR,
                0,
                0,
                FileDir::Aurora.index(),
            )],
        );
        self.set_base(
            FileDir::Aurora.index(),
            FileDir::Home.index(),
            &[
                FileEntry::new("Desktop", FK_DIR, 0, 0, FileDir::Desktop.index()),
                FileEntry::new("Documents", FK_DIR, 0, 0, FileDir::Documents.index()),
                FileEntry::new("Downloads", FK_DIR, 0, 1, FileDir::Downloads.index()),
                FileEntry::new("Pictures", FK_DIR, 0, 1, FileDir::Pictures.index()),
                FileEntry::new("Music", FK_DIR, 0, 2, FileDir::Music.index()),
                FileEntry::new(".aurora", FK_TEXT, 4, 6, d),
            ],
        );
        self.set_base(
            FileDir::Desktop.index(),
            FileDir::Aurora.index(),
            &[
                FileEntry::new("项目资料", FK_DIR, 0, 3, FileDir::Projects.index()),
                FileEntry::new("待办.txt", FK_TEXT, 1, 1, d),
            ],
        );
        self.set_base(
            FileDir::Documents.index(),
            FileDir::Aurora.index(),
            &[
                FileEntry::new("内核文档", FK_DIR, 0, 3, FileDir::KernelDocs.index()),
                FileEntry::new("设计稿", FK_DIR, 0, 0, FileDir::Design.index()),
                FileEntry::new("开发文档.docx", FK_DOC, 2150, 0, d),
                FileEntry::new("桌面截图.png", FK_IMAGE, 860, 4, d),
                FileEntry::new("main.rs", FK_CODE, 18, 0, d),
                FileEntry::new("README.md", FK_TEXT, 4, 6, d),
            ],
        );
        self.set_base(
            FileDir::KernelDocs.index(),
            FileDir::Documents.index(),
            &[
                FileEntry::new("ADR-0253.md", FK_TEXT, 12, 4, d),
                FileEntry::new("内存模型.md", FK_TEXT, 28, 5, d),
                FileEntry::new("lib.rs", FK_CODE, 9, 6, d),
            ],
        );
        self.set_base(
            FileDir::Design.index(),
            FileDir::Documents.index(),
            &[
                FileEntry::new("桌面设计稿.png", FK_IMAGE, 1228, 0, d),
                FileEntry::new("配色.md", FK_TEXT, 3, 3, d),
            ],
        );
        self.set_base(
            FileDir::Downloads.index(),
            FileDir::Aurora.index(),
            &[
                FileEntry::new("aurora-0.9.3.iso", FK_BIN, 812_000, 1, d),
                FileEntry::new("报销单.pdf", FK_DOC, 340, 3, d),
            ],
        );
        self.set_base(
            FileDir::Pictures.index(),
            FileDir::Aurora.index(),
            &[
                FileEntry::new("桌面截图.png", FK_IMAGE, 860, 4, d),
                FileEntry::new("壁纸.png", FK_IMAGE, 2457, 7, d),
            ],
        );
        self.set_base(
            FileDir::Music.index(),
            FileDir::Aurora.index(),
            &[FileEntry::new("Aurora.flac", FK_AUDIO, 38_400, 6, d)],
        );
        self.set_base(
            FileDir::Projects.index(),
            FileDir::Desktop.index(),
            &[FileEntry::new("需求说明.md", FK_TEXT, 6, 3, d)],
        );
        self.set_base(
            FileDir::Usb.index(),
            FileDir::Root.index(),
            &[
                FileEntry::new("README.txt", FK_TEXT, 1, 5, d),
                FileEntry::new("备份.tar", FK_BIN, 131_072, 6, d),
                FileEntry::new("照片.jpg", FK_IMAGE, 3276, 7, d),
            ],
        );
        // 回收站槽的基础数据留空；内容放在 trash 表。
        self.dirs[FileDir::Trash.index() as usize] = DirData {
            entries: [FileEntry::new("", FK_TEXT, 0, 0, d); DIR_ENTRY_CAP],
            len: 0,
            parent: FileDir::Aurora.index(),
        };
        // 回收站初始 5 项（与 host-ui 原型同口径，含一项文件夹快照）。
        let items = [
            (
                "旧文档.txt",
                FK_TEXT,
                8,
                6,
                u8::MAX,
                FileDir::Documents.index(),
            ),
            (
                "截图 2026-11-27.png",
                FK_IMAGE,
                1843,
                4,
                u8::MAX,
                FileDir::Pictures.index(),
            ),
            (
                "临时素材",
                FK_DIR,
                0,
                8,
                u8::MAX,
                FileDir::Documents.index(),
            ),
            (
                "会议记录.md",
                FK_TEXT,
                24,
                8,
                u8::MAX,
                FileDir::Documents.index(),
            ),
            (
                "旧版本.zip",
                FK_BIN,
                47_104,
                9,
                u8::MAX,
                FileDir::Downloads.index(),
            ),
        ];
        for (i, (name, kind, size, date, child, origin)) in items.into_iter().enumerate() {
            self.trash[i] = TrashData {
                entry: FileEntry::new(name, kind, size, date, child),
                origin,
            };
        }
        self.trash_len = 5;
    }

    fn dir_writable(&self, slot: u8) -> bool {
        self.mounted && (slot as usize) < 16 && (self.writable_mask & (1u16 << slot)) != 0
    }

    pub(crate) fn current_writable(&self) -> bool {
        self.dir_writable(self.dir.index())
    }

    /// 真实快照的可写卷走 8.3 写路径：工具栏「新建」应新建文本文档。
    pub(crate) fn writable_text_only(&self) -> bool {
        self.snapshot_mode && self.current_writable()
    }

    fn sync_read_only(&mut self) {
        self.read_only = !self.current_writable();
    }

    fn deny_if_readonly(&mut self) -> bool {
        if self.current_writable() {
            return false;
        }
        if !self.mounted {
            self.set_notice("根文件系统未挂载");
        } else if self.dir == FileDir::Usb {
            self.set_notice("数据盘 /w 未挂载");
        } else {
            self.set_notice("只读根卷：写操作未接入内核");
        }
        true
    }

    /// 可写卷在真实快照模式下只开放基础动作；其余写操作给明确通知。
    fn writable_limited(&mut self) -> bool {
        if self.snapshot_mode && self.current_writable() {
            self.set_notice("可写卷仅支持新建文本文档/删除（8.3）");
            true
        } else {
            false
        }
    }

    /// 取走待内核执行的可写卷动作（ADR-838）。
    pub(crate) fn take_action(&mut self) -> Option<FilesAction> {
        self.pending_action.take()
    }

    /// 内核执行结果回执：写通知。
    pub(crate) fn note_action(&mut self, ok: bool, msg: &str) {
        if ok {
            self.set_notice(msg);
        } else if msg.is_empty() {
            self.set_notice("写操作失败");
        } else {
            self.set_notice(msg);
        }
    }

    /// 用内核回填的真实目录快照替换演示文件树（ADR-812）。
    pub fn apply_snapshot(&mut self, snap: &FsSnapshot) {
        for d in self.dirs.iter_mut() {
            *d = DirData::EMPTY;
        }
        self.dir_len = BASE_DIRS as u8;
        let n = (snap.len as usize).min(FS_SNAPSHOT_DIRS);
        let mut k = 0usize;
        let mut mask = 0u16;
        while k < n {
            let src = &snap.dirs[k];
            let slot = src.slot as usize;
            if slot < DIR_POOL {
                let mut d = DirData::EMPTY;
                let len = (src.len as usize).min(DIR_ENTRY_CAP);
                d.entries = src.entries;
                d.len = len as u8;
                d.parent = src.parent.min((DIR_POOL - 1) as u8);
                self.dirs[slot] = d;
                if src.writable && slot < 16 {
                    mask |= 1u16 << slot;
                }
                if slot + 1 > self.dir_len as usize {
                    self.dir_len = (slot + 1) as u8;
                }
            }
            k += 1;
        }
        self.trash = [TrashData::EMPTY; TRASH_CAP];
        self.trash_len = 0;
        self.clip.len = 0;
        self.clip.active = false;
        self.clip.cut = false;
        self.sort_key = FS_SORT_NAME;
        self.sort_asc = true;
        self.writable_mask = mask;
        self.snapshot_mode = true;
        self.mounted = snap.mounted;
        self.pending_action = None;
        if !snap.mounted {
            self.dir = FileDir::Root;
        } else if self.dir.index() as usize >= self.dir_len as usize
            || (self.dir == FileDir::Usb && (mask & (1u16 << FileDir::Usb.index())) == 0)
        {
            self.dir = FileDir::Root;
        }
        self.sync_read_only();
        self.reset_view_state();
        if !snap.mounted {
            self.set_notice("根文件系统未挂载");
        }
        self.history[0] = self.dir.index();
        self.hist_len = 1;
        self.hist_pos = 0;
    }

    fn set_base(&mut self, slot: u8, parent: u8, entries: &[FileEntry]) {
        let mut d = DirData {
            entries: [FileEntry::new("", FK_TEXT, 0, 0, u8::MAX); DIR_ENTRY_CAP],
            len: 0,
            parent,
        };
        let n = entries.len().min(DIR_ENTRY_CAP);
        d.entries[..n].copy_from_slice(&entries[..n]);
        d.len = n as u8;
        self.dirs[slot as usize] = d;
    }

    // ------------------------------------------------------------------
    // 目录与导航
    // ------------------------------------------------------------------

    /// 返回当前目录的存储槽号。
    pub fn cur_slot(&self) -> u8 {
        self.dir.index()
    }

    /// 当前是否位于回收站。
    pub fn is_trash(&self) -> bool {
        self.dir == FileDir::Trash
    }

    fn invalidate_nodes(&mut self) {
        self.list_generation = self.list_generation.wrapping_add(1);
    }

    fn reset_view_state(&mut self) {
        self.invalidate_nodes();
        self.sel = -1;
        self.selected = 0;
        self.scroll = 0;
        self.renaming = false;
        self.menu_open = false;
        self.more_open = false;
        self.search_focus = false;
        self.path_edit = false;
        self.path_error = false;
        self.clear_notice();
    }

    /// 打开基础目录或动态目录并写入导航历史。
    pub fn open(&mut self, dir: FileDir) {
        let slot = dir.index();
        self.go_slot(slot, true);
    }

    fn go_slot(&mut self, slot: u8, record: bool) {
        if slot as usize >= self.dir_len as usize || slot as usize >= DIR_POOL {
            return;
        }
        let next = FileDir::from_slot(slot);
        if next == self.dir {
            self.reset_view_state();
            self.clear_search();
            return;
        }
        if record {
            let pos = (self.hist_pos as usize + 1).min(HIST_CAP - 1);
            self.history[pos] = slot;
            self.hist_pos = pos as u8;
            self.hist_len = (pos + 1) as u8;
        }
        self.dir = next;
        self.sync_read_only();
        self.reset_view_state();
        self.clear_search();
    }

    /// 历史记录中是否有可返回的上一目录。
    pub fn can_back(&self) -> bool {
        self.hist_pos > 0
    }

    /// 历史记录中是否有可前进的目录。
    pub fn can_forward(&self) -> bool {
        (self.hist_pos as usize + 1) < self.hist_len as usize
    }

    /// 返回上一个访问过的目录。
    pub fn back(&mut self) -> bool {
        if !self.can_back() {
            return false;
        }
        self.hist_pos -= 1;
        let slot = self.history[self.hist_pos as usize];
        self.go_slot(slot, false);
        true
    }

    /// 前进到下一个访问过的目录。
    pub fn forward(&mut self) -> bool {
        if !self.can_forward() {
            return false;
        }
        self.hist_pos += 1;
        let slot = self.history[self.hist_pos as usize];
        self.go_slot(slot, false);
        true
    }

    /// 返回当前目录的父目录。
    pub fn parent_dir(&self) -> Option<FileDir> {
        let slot = self.cur_slot();
        if slot == FileDir::Root.index() {
            return None;
        }
        if slot == FileDir::Trash.index() {
            return Some(FileDir::Aurora);
        }
        let p = self.dirs[slot as usize].parent;
        Some(FileDir::from_slot(p))
    }

    /// 是否存在可进入的父目录。
    pub fn can_up(&self) -> bool {
        self.parent_dir().is_some()
    }

    /// 进入父目录。
    pub fn up(&mut self) -> bool {
        if let Some(p) = self.parent_dir() {
            let slot = p.index();
            self.go_slot(slot, true);
            true
        } else {
            false
        }
    }

    /// 写当前目录绝对路径到 `out`，返回写入字节数。
    pub fn current_path(&self, out: &mut [u8]) -> usize {
        self.dir_path(self.cur_slot(), out)
    }

    fn dir_path(&self, slot: u8, out: &mut [u8]) -> usize {
        if slot == FileDir::Trash.index() {
            return copy_bytes(out, "/home/aurora/.Trash");
        }
        if slot == FileDir::Root.index() {
            return copy_bytes(out, "/");
        }
        let mut chain = [0u8; 10];
        let mut n = 0usize;
        let mut cur = slot;
        while cur != FileDir::Root.index() && n < chain.len() {
            chain[n] = cur;
            n += 1;
            cur = self.dirs[cur as usize].parent;
        }
        let mut len = 0usize;
        while n > 0 {
            n -= 1;
            let s = chain[n];
            let p = self.dirs[s as usize].parent;
            if let Some(name) = self.child_name(p, s) {
                len += copy_bytes(&mut out[len..], "/");
                len += copy_bytes(&mut out[len..], name);
            }
        }
        if len == 0 {
            return copy_bytes(out, "/");
        }
        len
    }

    fn child_name(&self, parent: u8, child: u8) -> Option<&str> {
        let d = &self.dirs[parent as usize];
        let mut i = 0usize;
        while i < d.len as usize {
            if d.entries[i].is_dir() && d.entries[i].child() == child {
                return Some(d.entries[i].name());
            }
            i += 1;
        }
        None
    }

    /// 当前目录显示名（动态目录从父目录条目读取）。
    pub fn place_name(&self, out: &mut [u8]) -> usize {
        let slot = self.cur_slot();
        if slot < BASE_DIRS as u8 && !self.snapshot_mode {
            return copy_bytes(out, self.dir.title());
        }
        let p = self.dirs.get(slot as usize).map_or(0, |d| d.parent);
        if let Some(n) = self.child_name(p, slot) {
            copy_bytes(out, n)
        } else if slot < BASE_DIRS as u8 {
            copy_bytes(out, self.dir.title())
        } else {
            copy_bytes(out, "文件夹")
        }
    }

    /// 当前目录是否为 `dir` 或其子目录。
    fn is_descendant(&self, slot: u8, maybe_ancestor: u8) -> bool {
        let mut cur = slot;
        let mut guard = 0usize;
        while guard < DIR_POOL {
            if cur == maybe_ancestor {
                return true;
            }
            if cur == FileDir::Root.index() {
                return false;
            }
            cur = self.dirs[cur as usize].parent;
            guard += 1;
        }
        false
    }

    /// 解析绝对路径并导航；失败时返回 false。
    pub fn open_path(&mut self, path: &str) -> bool {
        if path == "/home/aurora/.Trash" || path == "/home/aurora/.Trash/" {
            self.go_slot(FileDir::Trash.index(), true);
            return true;
        }
        if !path.starts_with('/') {
            return false;
        }
        let mut slot = FileDir::Root.index();
        for seg in path.split('/') {
            if seg.is_empty() || seg == "." {
                continue;
            }
            if seg == ".." {
                if slot == FileDir::Root.index() {
                    return false;
                }
                slot = self.dirs[slot as usize].parent;
                continue;
            }
            let mut found = None;
            let d = &self.dirs[slot as usize];
            let mut i = 0usize;
            while i < d.len as usize {
                if d.entries[i].is_dir() && d.entries[i].name() == seg {
                    found = Some(d.entries[i].child());
                    break;
                }
                i += 1;
            }
            let Some(child) = found else {
                return false;
            };
            if child as usize >= self.dir_len as usize {
                return false;
            }
            slot = child;
        }
        self.go_slot(slot, true);
        true
    }

    /// 进入路径编辑态并填入当前路径。
    pub fn path_edit_begin(&mut self) {
        let mut buf = [0u8; PATH_CAP];
        let n = self.current_path(&mut buf);
        self.path_buf = buf;
        self.path_len = n as u8;
        self.path_edit = true;
        self.path_error = false;
        self.search_focus = false;
        self.renaming = false;
    }

    /// 取消路径编辑并恢复显示当前路径。
    pub fn path_edit_cancel(&mut self) {
        self.path_edit = false;
        self.path_len = 0;
        self.path_error = false;
    }

    /// 提交路径输入，成功则导航到目标目录。
    pub fn path_edit_commit(&mut self) -> bool {
        let n = self.path_len as usize;
        let mut tmp = [0u8; PATH_CAP];
        tmp[..n].copy_from_slice(&self.path_buf[..n]);
        let Ok(path) = core::str::from_utf8(&tmp[..n]) else {
            self.path_error = true;
            return false;
        };
        let ok = self.open_path(path);
        if ok {
            self.path_edit = false;
            self.path_len = 0;
            self.path_error = false;
        } else {
            self.path_error = true;
            self.set_notice("路径不存在");
        }
        ok
    }

    // ------------------------------------------------------------------
    // 可见行 / 选择 / 排序
    // ------------------------------------------------------------------

    fn matches_search(&self, name: &str) -> bool {
        if self.search_len == 0 {
            return true;
        }
        let needle = &self.search[..self.search_len as usize];
        let hay = name.as_bytes();
        if needle.len() > hay.len() {
            return false;
        }
        let mut i = 0usize;
        while i + needle.len() <= hay.len() {
            let mut k = 0usize;
            while k < needle.len() && hay[i + k].eq_ignore_ascii_case(&needle[k]) {
                k += 1;
            }
            if k == needle.len() {
                return true;
            }
            i += 1;
        }
        false
    }

    /// 把当前目录可见条目的存储下标写入 `out`，返回行数。
    pub fn visible_indices(&self, out: &mut [u8; DIR_ENTRY_CAP]) -> usize {
        let mut n = 0usize;
        if self.is_trash() {
            let mut i = 0usize;
            while i < self.trash_len as usize && n < DIR_ENTRY_CAP {
                let e = &self.trash[i].entry;
                if (self.show_hidden || !e.name().starts_with('.')) && self.matches_search(e.name())
                {
                    out[n] = i as u8;
                    n += 1;
                }
                i += 1;
            }
            return n;
        }
        let d = &self.dirs[self.cur_slot() as usize];
        let mut i = 0usize;
        while i < d.len as usize && n < DIR_ENTRY_CAP {
            let e = &d.entries[i];
            if (self.show_hidden || !e.name().starts_with('.')) && self.matches_search(e.name()) {
                out[n] = i as u8;
                n += 1;
            }
            i += 1;
        }
        n
    }

    /// 当前过滤与排序后可见的条目数。
    pub fn visible_len(&self) -> usize {
        let mut idx = [0u8; DIR_ENTRY_CAP];
        self.visible_indices(&mut idx)
    }

    fn stored_index(&self, row: usize) -> Option<usize> {
        let mut idx = [0u8; DIR_ENTRY_CAP];
        let n = self.visible_indices(&mut idx);
        if row < n {
            Some(idx[row] as usize)
        } else {
            None
        }
    }

    /// 按可见行号取得条目引用。
    pub fn row_entry(&self, row: usize) -> Option<&FileEntry> {
        let i = self.stored_index(row)?;
        if self.is_trash() {
            self.trash.get(i).map(|t| &t.entry)
        } else {
            self.dirs[self.cur_slot() as usize].entries.get(i)
        }
    }

    /// 文件管理器树视图用：取指定目录槽的原始条目切片（不经过搜索/排序过滤）。
    pub fn tree_entries(&self, slot: u8) -> &[FileEntry] {
        let s = slot as usize;
        if s >= self.dir_len as usize || s >= DIR_POOL {
            return &[];
        }
        let d = &self.dirs[s];
        let n = (d.len as usize).min(DIR_ENTRY_CAP);
        &d.entries[..n]
    }

    /// 目录槽的父槽号（槽无效时返回 None；用于校验树边确实存在）。
    pub fn tree_parent(&self, slot: u8) -> Option<u8> {
        let s = slot as usize;
        if s >= self.dir_len as usize || s >= DIR_POOL {
            return None;
        }
        Some(self.dirs[s].parent)
    }

    /// 把树视图里的文件交给编辑器：记录打开请求（`docs` 由目录槽决定）。
    pub fn activate_tree_file(&mut self, slot: u8, idx: usize) -> Option<OpenTarget> {
        let s = slot as usize;
        if s >= self.dir_len as usize || s >= DIR_POOL {
            return None;
        }
        let e = *self.dirs[s].entries.get(idx)?;
        if e.is_dir() {
            return None;
        }
        self.clear_notice();
        self.opened_name = e.name;
        self.opened_len = e.name_len;
        self.opened_docs = slot == FileDir::Documents.index();
        Some(match e.kind() {
            FK_IMAGE => OpenTarget::Photos,
            FK_DOC => OpenTarget::Browser,
            FK_CODE | FK_TEXT => OpenTarget::Editor,
            _ => OpenTarget::Terminal,
        })
    }

    /// 在文件管理器中切到根目录/文档目录（供编辑器标签菜单“在文件管理器中显示”）。
    pub fn show_tree_dir(&mut self, slot: u8) {
        if slot == FileDir::Root.index() || slot == FileDir::Documents.index() {
            self.open(FileDir::from_slot(slot));
        }
    }

    /// 回收站条目对应的原始目录槽号。
    pub fn row_origin(&self, row: usize) -> Option<u8> {
        if !self.is_trash() {
            return None;
        }
        let i = self.stored_index(row)?;
        self.trash.get(i).map(|t| t.origin)
    }

    /// 可见行是否被选中。
    pub fn row_is_selected(&self, row: usize) -> bool {
        let Some(i) = self.stored_index(row) else {
            return false;
        };
        (self.selected & (1u8 << i)) != 0
    }

    /// 可见行是否处于剪切待移动状态。
    pub fn row_is_cut(&self, row: usize) -> bool {
        if !self.clip.active
            || !self.clip.cut
            || self.is_trash()
            || self.clip.source != self.cur_slot()
        {
            return false;
        }
        let Some(e) = self.row_entry(row) else {
            return false;
        };
        let mut i = 0usize;
        while i < self.clip.len as usize {
            if self.clip.entries[i].name() == e.name() && self.clip.entries[i].kind() == e.kind() {
                return true;
            }
            i += 1;
        }
        false
    }

    /// 当前选中的条目数。
    pub fn selected_count(&self) -> u8 {
        self.selected.count_ones() as u8
    }

    /// 指定存储下标是否被选中。
    pub fn is_selected_stored(&self, stored: usize) -> bool {
        (self.selected & (1u8 << stored)) != 0
    }

    /// 选中文件的总大小（KB）。
    pub fn selected_kb(&self) -> u32 {
        let mut sum = 0u32;
        if self.is_trash() {
            let mut i = 0usize;
            while i < self.trash_len as usize {
                if self.is_selected_stored(i) {
                    sum = sum.saturating_add(self.trash[i].entry.size_kb());
                }
                i += 1;
            }
            return sum;
        }
        let d = &self.dirs[self.cur_slot() as usize];
        let mut i = 0usize;
        while i < d.len as usize {
            if self.is_selected_stored(i) && !d.entries[i].is_dir() {
                sum = sum.saturating_add(d.entries[i].size_kb());
            }
            i += 1;
        }
        sum
    }

    /// 当前目录可见文件的总大小（KB）。
    pub fn visible_kb(&self) -> u32 {
        let mut sum = 0u32;
        let mut idx = [0u8; DIR_ENTRY_CAP];
        let n = self.visible_indices(&mut idx);
        let mut r = 0usize;
        while r < n {
            if let Some(e) = self.row_entry(r) {
                if !e.is_dir() {
                    sum = sum.saturating_add(e.size_kb());
                }
            }
            r += 1;
        }
        sum
    }

    /// 当前目录可见文件的总大小（精确字节，真实目录条目用）。
    pub fn visible_bytes(&self) -> u32 {
        let mut sum = 0u32;
        let mut idx = [0u8; DIR_ENTRY_CAP];
        let n = self.visible_indices(&mut idx);
        let mut r = 0usize;
        while r < n {
            if let Some(e) = self.row_entry(r) {
                if !e.is_dir() {
                    sum = sum.saturating_add(e.size_bytes());
                }
            }
            r += 1;
        }
        sum
    }

    /// 选中文件的总大小（精确字节）。
    pub fn selected_bytes(&self) -> u32 {
        let mut sum = 0u32;
        if self.is_trash() {
            let mut i = 0usize;
            while i < self.trash_len as usize {
                if self.is_selected_stored(i) {
                    sum = sum.saturating_add(self.trash[i].entry.size_bytes());
                }
                i += 1;
            }
            return sum;
        }
        let d = &self.dirs[self.cur_slot() as usize];
        let mut i = 0usize;
        while i < d.len as usize {
            if self.is_selected_stored(i) && !d.entries[i].is_dir() {
                sum = sum.saturating_add(d.entries[i].size_bytes());
            }
            i += 1;
        }
        sum
    }

    /// 单击行：首次选中，再次单击目录进入；回收站只选择。
    pub fn click_row(&mut self, row: usize) -> bool {
        let Some(i) = self.stored_index(row) else {
            return false;
        };
        self.clear_notice();
        if self.is_trash() {
            self.selected = 1u8 << i;
            self.sel = i as i16;
            return true;
        }
        if self.selected == (1u8 << i) && self.sel == i as i16 {
            if let Some(e) = self.row_entry(row).copied() {
                if e.is_dir() && e.child() != u8::MAX {
                    self.go_slot(e.child(), true);
                    return true;
                }
            }
        }
        self.selected = 1u8 << i;
        self.sel = i as i16;
        true
    }

    /// 选中某行但不触发打开（右键/普通点击共用）。
    pub fn select_row(&mut self, row: usize) -> bool {
        let Some(i) = self.stored_index(row) else {
            return false;
        };
        self.clear_notice();
        self.selected = 1u8 << i;
        self.sel = i as i16;
        true
    }

    /// 点击行并尝试激活：未选中则只选中；已单选再次点击时目录进入、文件返回打开目标。
    pub fn activate_row(&mut self, row: usize) -> Option<OpenTarget> {
        let i = self.stored_index(row)?;
        if self.selected == (1u8 << i) && self.sel == i as i16 {
            return self.activate_selected();
        }
        self.select_row(row);
        None
    }

    /// 清空选择与选中行。
    pub fn clear_selection(&mut self) {
        self.selected = 0;
        self.sel = -1;
    }

    /// 让搜索、路径、重命名输入全部失焦。
    pub fn blur_inputs(&mut self) {
        self.search_focus = false;
        self.path_edit = false;
        self.path_error = false;
        if self.renaming {
            self.rename_cancel();
        }
        self.menu_open = false;
        self.more_open = false;
    }

    /// 将 `scroll` 夹紧到可见行上界。
    pub fn clamp_scroll(&mut self, max_rows: usize) {
        let visible = self.visible_len();
        let max_scroll = visible.saturating_sub(max_rows);
        let s = self.scroll as usize;
        if s > max_scroll {
            self.scroll = max_scroll as u8;
        }
    }

    /// 点击复选框：切换多选而不触发打开。
    pub fn toggle_row(&mut self, row: usize) -> bool {
        let Some(i) = self.stored_index(row) else {
            return false;
        };
        self.clear_notice();
        self.selected ^= 1u8 << i;
        if (self.selected & (1u8 << i)) != 0 {
            self.sel = i as i16;
        } else if self.sel == i as i16 {
            self.sel = -1;
            let mut k = 0usize;
            while k < DIR_ENTRY_CAP {
                if (self.selected & (1u8 << k)) != 0 {
                    self.sel = k as i16;
                    break;
                }
                k += 1;
            }
        }
        true
    }

    /// 全选或取消全选可见条目。
    pub fn toggle_select_all(&mut self) {
        let mut idx = [0u8; DIR_ENTRY_CAP];
        let n = self.visible_indices(&mut idx);
        let mut mask = 0u8;
        let mut i = 0usize;
        while i < n {
            mask |= 1u8 << idx[i];
            i += 1;
        }
        if self.selected == mask && mask != 0 {
            self.selected = 0;
            self.sel = -1;
        } else {
            self.selected = mask;
            self.sel = if n > 0 { idx[0] as i16 } else { -1 };
        }
    }

    /// 打开当前选中项：目录导航返回 None；文件返回对应内置应用。
    pub fn activate_selected(&mut self) -> Option<OpenTarget> {
        if self.is_trash() || self.selected_count() != 1 || self.sel < 0 {
            return None;
        }
        let i = self.sel as usize;
        let e = *self.dirs[self.cur_slot() as usize].entries.get(i)?;
        if e.is_dir() {
            if e.child() != u8::MAX {
                self.go_slot(e.child(), true);
            }
            return None;
        }
        self.clear_notice();
        // 记录本次激活的真实文件，供桌面在切到编辑器后向内核取内容。
        self.opened_name = e.name;
        self.opened_len = e.name_len;
        self.opened_docs = self.dir == FileDir::Documents;
        Some(match e.kind() {
            FK_IMAGE => OpenTarget::Photos,
            FK_DOC => OpenTarget::Browser,
            FK_CODE | FK_TEXT => OpenTarget::Editor,
            _ => OpenTarget::Terminal,
        })
    }

    /// 取出最近一次激活的文件请求（取走即清空，避免重复打开）。
    pub fn take_opened_request(&mut self) -> Option<OpenFileRequest> {
        if self.opened_len == 0 {
            return None;
        }
        let req = OpenFileRequest {
            name: self.opened_name,
            len: self.opened_len,
            docs: self.opened_docs,
        };
        self.opened_len = 0;
        Some(req)
    }

    /// 打开指定可见行的文件夹或返回打开目标。
    pub fn open_row(&mut self, row: usize) -> Option<OpenTarget> {
        if self.is_trash() {
            self.click_row(row);
            return None;
        }
        self.click_row(row);
        self.activate_selected()
    }

    /// 切换排序键；同键再次调用会翻转方向。
    pub fn set_sort(&mut self, key: u8) -> bool {
        let key = key.min(FS_SORT_DATE);
        if self.sort_key == key {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_key = key;
            // 日期档越小越新，升序即最新在前；名称与大小也默认升序。
            self.sort_asc = true;
        }
        self.sort_current();
        self.sel = -1;
        self.selected = 0;
        self.scroll = 0;
        self.clear_notice();
        true
    }

    fn sort_current(&mut self) {
        self.invalidate_nodes();
        if self.is_trash() {
            return;
        }
        let slot = self.cur_slot() as usize;
        let len = self.dirs[slot].len as usize;
        let key = self.sort_key;
        // 插入排序（≤8 项）。
        let mut i = 1usize;
        while i < len {
            let mut j = i;
            while j > 0 {
                let a = self.dirs[slot].entries[j - 1];
                let b = self.dirs[slot].entries[j];
                if self.cmp_entry(&a, &b, key) != Ordering::Greater {
                    break;
                }
                self.dirs[slot].entries.swap(j - 1, j);
                j -= 1;
            }
            i += 1;
        }
    }

    fn cmp_entry(&self, a: &FileEntry, b: &FileEntry, key: u8) -> Ordering {
        // 目录始终在前，不受升降序影响。
        let ag = if a.is_dir() { 0u8 } else { 1u8 };
        let bg = if b.is_dir() { 0u8 } else { 1u8 };
        if ag != bg {
            return ag.cmp(&bg);
        }
        let mut ord = match key {
            FS_SORT_SIZE => a.size_kb().cmp(&b.size_kb()),
            FS_SORT_DATE => a.date().cmp(&b.date()),
            _ => cmp_name_ci(a.name(), b.name()),
        };
        if !self.sort_asc {
            ord = ord.reverse();
        }
        ord
    }

    // ------------------------------------------------------------------
    // 搜索 / 视图切换 / 缩放
    // ------------------------------------------------------------------

    /// 清空搜索文本与错误状态。
    pub fn clear_search(&mut self) {
        self.search_len = 0;
        self.search = [0u8; SEARCH_CAP];
        self.search_focus = false;
        self.scroll = 0;
        self.sel = -1;
        self.selected = 0;
    }

    /// 清空搜索文本并重置选择与滚动。
    pub fn search_clear(&mut self) {
        self.search_len = 0;
        self.search = [0u8; SEARCH_CAP];
        self.sel = -1;
        self.selected = 0;
        self.scroll = 0;
    }

    /// 让搜索框获得输入焦点。
    pub fn search_focus(&mut self) {
        self.search_focus = true;
        self.path_edit = false;
        self.renaming = false;
        self.more_open = false;
        self.menu_open = false;
    }

    /// 切换指定“更多”视图开关，返回新的开关值。
    pub fn toggle_view(&mut self, which: usize) -> bool {
        match which {
            0 => self.show_checkboxes = !self.show_checkboxes,
            1 => self.show_extensions = !self.show_extensions,
            2 => self.show_hidden = !self.show_hidden,
            3 => self.show_borders = !self.show_borders,
            _ => return false,
        }
        self.sel = -1;
        self.selected = 0;
        self.scroll = 0;
        self.more_open = false;
        true
    }

    /// 当前缩放下文件图标边长（像素）。
    pub fn icon_px(&self) -> u16 {
        16 + self.zoom as u16 * 32 / 100
    }

    /// 当前缩放下列表行高（像素）。
    pub fn row_height(&self) -> u16 {
        self.icon_px() + 24
    }

    /// 根据滑块轨道上的 X 坐标更新缩放百分比。
    pub fn set_zoom_from_x(&mut self, x: u16, track_x0: u16, track_w: u16) -> bool {
        let rel = x.saturating_sub(track_x0).min(track_w);
        let next = ((rel as u32 * 100) / track_w.max(1) as u32) as u8;
        if next != self.zoom {
            self.zoom = next;
            self.scroll = 0;
            return true;
        }
        false
    }

    /// 设置底部状态栏通知。
    pub fn set_notice(&mut self, s: &str) {
        let n = copy_bytes(&mut self.notice, s).min(NOTICE_CAP);
        self.notice_len = n as u8;
    }

    /// 清空底部状态栏通知。
    pub fn clear_notice(&mut self) {
        self.notice_len = 0;
    }

    /// 返回通知文本。
    pub fn notice_str(&self) -> &str {
        core::str::from_utf8(&self.notice[..self.notice_len as usize]).unwrap_or("")
    }

    // ------------------------------------------------------------------
    // 新建 / 重命名 / 复制粘贴 / 删除 / 回收站
    // ------------------------------------------------------------------

    fn entry_exists_in(&self, slot: usize, name: &str, skip: i16) -> bool {
        let d = &self.dirs[slot];
        let mut i = 0usize;
        while i < d.len as usize {
            if i as i16 != skip && d.entries[i].name() == name {
                return true;
            }
            i += 1;
        }
        false
    }

    fn unique_name(&self, slot: usize, base: &str, is_dir: bool) -> ([u8; FILE_NAME_CAP], usize) {
        let mut out = [0u8; FILE_NAME_CAP];
        if !self.entry_exists_in(slot, base, -1) {
            let mut n = copy_name(&mut out, base);
            if n == 0 {
                n = copy_name(&mut out, "未命名");
            }
            return (out, n);
        }
        let (stem, ext) = if is_dir {
            (base, "")
        } else if let Some(dot) = base.rfind('.') {
            if dot > 0 {
                (&base[..dot], &base[dot..])
            } else {
                (base, "")
            }
        } else {
            (base, "")
        };
        let mut k = 2u32;
        loop {
            let mut tmp = [0u8; FILE_NAME_CAP];
            let mut n = copy_name(&mut tmp, stem);
            n += copy_bytes(&mut tmp[n..], " (");
            let mut num = [0u8; 12];
            let ns = fmt_dec(k, &mut num);
            n += copy_bytes(&mut tmp[n..], ns);
            n += copy_bytes(&mut tmp[n..], ")");
            n += copy_bytes(&mut tmp[n..], ext);
            if let Ok(name) = core::str::from_utf8(&tmp[..n]) {
                if !self.entry_exists_in(slot, name, -1) {
                    out[..n].copy_from_slice(&tmp[..n]);
                    return (out, n);
                }
            }
            k += 1;
            if k > 999 {
                let n0 = copy_name(&mut out, base);
                return (out, n0);
            }
        }
    }

    fn alloc_slot(&mut self, parent: u8) -> Option<u8> {
        let slot = self.dir_len as usize;
        if slot >= DIR_POOL {
            return None;
        }
        self.dirs[slot] = DirData {
            entries: [FileEntry::new("", FK_TEXT, 0, 0, u8::MAX); DIR_ENTRY_CAP],
            len: 0,
            parent,
        };
        self.dir_len = (slot + 1) as u8;
        Some(slot as u8)
    }

    fn push_entry(&mut self, slot: usize, entry: FileEntry) -> bool {
        if slot >= DIR_POOL || self.dirs[slot].len as usize >= DIR_ENTRY_CAP {
            return false;
        }
        let i = self.dirs[slot].len as usize;
        self.dirs[slot].entries[i] = entry;
        self.dirs[slot].len = (i + 1) as u8;
        true
    }

    fn insert_named(
        &mut self,
        slot: u8,
        mut entry: FileEntry,
        is_dir: bool,
    ) -> Option<(usize, [u8; FILE_NAME_CAP], usize)> {
        if slot as usize >= DIR_POOL || self.dirs[slot as usize].len as usize >= DIR_ENTRY_CAP {
            return None;
        }
        let mut base_buf = [0u8; FILE_NAME_CAP];
        let base_len = copy_name(&mut base_buf, entry.name());
        let base = core::str::from_utf8(&base_buf[..base_len]).unwrap_or("未命名");
        let (name, n) = self.unique_name(slot as usize, base, is_dir);
        let nm = core::str::from_utf8(&name[..n]).unwrap_or("未命名");
        entry.set_name(nm);
        let idx = self.dirs[slot as usize].len as usize;
        if !self.push_entry(slot as usize, entry) {
            return None;
        }
        Some((idx, name, n))
    }

    /// 在当前目录新建文件夹并自动命名。
    pub fn new_folder(&mut self) -> bool {
        if self.deny_if_readonly() {
            return false;
        }
        if self.is_trash() {
            self.set_notice("回收站不能新建文件夹");
            return false;
        }
        if self.writable_limited() {
            return false;
        }
        let slot = self.cur_slot();
        if self.dirs[slot as usize].len as usize >= DIR_ENTRY_CAP {
            self.set_notice("当前目录已满");
            return false;
        }
        let parent_slot = slot;
        let Some(new_slot) = self.alloc_slot(parent_slot) else {
            self.set_notice("目录槽已满");
            return false;
        };
        let entry = FileEntry::new("新建文件夹", FK_DIR, 0, 0, new_slot);
        let Some((_idx, _, _)) = self.insert_named(parent_slot, entry, true) else {
            self.set_notice("新建失败");
            return false;
        };
        let Some(idx) = self.find_stored_by_child(parent_slot, new_slot) else {
            self.set_notice("新建失败");
            return false;
        };
        self.sort_current();
        self.sel = self
            .find_stored_by_child(parent_slot, new_slot)
            .map(|i| i as i16)
            .unwrap_or(idx as i16);
        if self.sel >= 0 {
            self.selected = 1u8 << self.sel as u8;
        }
        self.scroll = 0;
        self.set_notice("已新建文件夹");
        true
    }

    fn find_stored_by_child(&self, slot: u8, child: u8) -> Option<usize> {
        let d = &self.dirs[slot as usize];
        let mut i = 0usize;
        while i < d.len as usize {
            if d.entries[i].is_dir() && d.entries[i].child() == child {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// 生成可写卷可用的下一个 8.3 文件名：`NEW.TXT`、`NEW1.TXT`…（ADR-838）。
    fn next_new_83_name(&self) -> Option<([u8; FS_ACTION_NAME_CAP], usize)> {
        let slot = self.cur_slot() as usize;
        let mut idx = 0u32;
        while idx < 1000 {
            let mut buf = [0u8; FS_ACTION_NAME_CAP];
            let mut n = 0usize;
            buf[n] = b'N';
            n += 1;
            buf[n] = b'E';
            n += 1;
            buf[n] = b'W';
            n += 1;
            if idx > 0 {
                let mut tmp = [0u8; 4];
                let mut k = 4usize;
                let mut v = idx;
                loop {
                    k -= 1;
                    tmp[k] = b'0' + (v % 10) as u8;
                    v /= 10;
                    if v == 0 {
                        break;
                    }
                }
                let dlen = 4 - k;
                if n + dlen + 4 > FS_ACTION_NAME_CAP {
                    return None;
                }
                buf[n..n + dlen].copy_from_slice(&tmp[k..]);
                n += dlen;
            }
            buf[n] = b'.';
            n += 1;
            buf[n] = b'T';
            n += 1;
            buf[n] = b'X';
            n += 1;
            buf[n] = b'T';
            n += 1;
            let Ok(s) = core::str::from_utf8(&buf[..n]) else { return None };
            let mut exists = false;
            let mut i = 0usize;
            while i < self.dirs[slot].len as usize {
                if self.dirs[slot].entries[i].name() == s {
                    exists = true;
                    break;
                }
                i += 1;
            }
            if !exists {
                return Some((buf, n));
            }
            idx += 1;
        }
        None
    }

    /// 在当前目录新建文本文档并自动命名。
    pub fn new_text(&mut self) -> bool {
        if self.deny_if_readonly() {
            return false;
        }
        if self.is_trash() {
            self.set_notice("回收站不能新建文件");
            return false;
        }
        // ADR-838：真实快照的可写卷只通过内核动作队列新建 8.3 空文件，不在内存里伪造。
        if self.snapshot_mode {
            if self.dir != FileDir::Usb {
                self.set_notice("可写卷仅支持 /w 根目录");
                return false;
            }
            if self.pending_action.is_some() {
                self.set_notice("上一写操作尚未完成");
                return false;
            }
            let Some((name, len)) = self.next_new_83_name() else {
                self.set_notice("可写卷新文件名已用尽");
                return false;
            };
            self.pending_action = Some(FilesAction::CreateFile {
                name,
                name_len: len as u8,
            });
            self.set_notice("正在新建文本文档…");
            return true;
        }
        let slot = self.cur_slot();
        if self.dirs[slot as usize].len as usize >= DIR_ENTRY_CAP {
            self.set_notice("当前目录已满");
            return false;
        }
        let entry = FileEntry::new("新建文本文档.txt", FK_TEXT, 0, 0, u8::MAX);
        let Some((_, name, n)) = self.insert_named(slot, entry, false) else {
            self.set_notice("新建失败");
            return false;
        };
        let name_str = core::str::from_utf8(&name[..n]).unwrap_or("新建文本文档.txt");
        self.sort_current();
        let mut i = 0usize;
        let mut found = -1i16;
        while i < self.dirs[slot as usize].len as usize {
            if self.dirs[slot as usize].entries[i].name() == name_str {
                found = i as i16;
                break;
            }
            i += 1;
        }
        self.sel = found;
        self.selected = if found >= 0 { 1u8 << found as u8 } else { 0 };
        self.scroll = 0;
        self.set_notice("已新建文本文档");
        true
    }

    /// 对唯一选中项开始重命名。
    pub fn rename_begin(&mut self) -> bool {
        if self.deny_if_readonly() {
            return false;
        }
        if self.writable_limited() {
            return false;
        }
        if self.is_trash() || self.selected_count() != 1 || self.sel < 0 {
            self.set_notice("请选择一个文件或文件夹");
            return false;
        }
        let idx = self.sel as usize;
        let Some(e) = self.dirs[self.cur_slot() as usize].entries.get(idx) else {
            return false;
        };
        let name = e.name();
        let n = copy_name(&mut self.rename, name);
        self.rename_len = n as u8;
        self.rename_idx = idx as i16;
        self.renaming = true;
        self.menu_open = false;
        self.search_focus = false;
        self.path_edit = false;
        self.clear_notice();
        true
    }

    /// 取消重命名编辑。
    pub fn rename_cancel(&mut self) {
        self.renaming = false;
        self.rename_idx = -1;
        self.rename_len = 0;
    }

    /// 校验并提交重命名；失败时保留编辑态并给出通知。
    pub fn rename_commit(&mut self) -> bool {
        if !self.renaming {
            return false;
        }
        let slot = self.cur_slot() as usize;
        let idx = self.rename_idx;
        let Ok(raw) = core::str::from_utf8(&self.rename[..self.rename_len as usize]) else {
            self.set_notice("名称不是有效文本");
            return false;
        };
        let mut tmp_name = [0u8; FILE_NAME_CAP];
        let tmp_len = copy_name(&mut tmp_name, raw.trim());
        if tmp_len == 0 {
            self.set_notice("名称无效");
            return false;
        }
        let trimmed = core::str::from_utf8(&tmp_name[..tmp_len]).unwrap_or("");
        if trimmed.contains('/') {
            self.set_notice("名称无效");
            return false;
        }
        if idx < 0 || idx as usize >= self.dirs[slot].len as usize {
            self.rename_cancel();
            return false;
        }
        if trimmed == self.dirs[slot].entries[idx as usize].name() {
            self.rename_cancel();
            return true;
        }
        if self.entry_exists_in(slot, trimmed, idx) {
            self.set_notice("同名项目已存在");
            return false;
        }
        let mut e = self.dirs[slot].entries[idx as usize];
        if !e.set_name(trimmed) {
            self.set_notice("名称过长");
            return false;
        }
        self.dirs[slot].entries[idx as usize] = e;
        self.rename_cancel();
        self.renaming = false;
        self.selected = 1u8 << idx as u8;
        self.sel = idx;
        self.clear_notice();
        self.sort_current();
        self.sel = -1;
        self.selected = 0;
        self.set_notice("已重命名");
        true
    }

    /// 向重命名缓冲区追加一个 ASCII 字节。
    pub fn rename_push(&mut self, c: u8) -> bool {
        if !self.renaming || self.rename_len as usize >= FILE_NAME_CAP {
            return false;
        }
        if !(0x20..=0x7E).contains(&c) {
            return false;
        }
        // 光标恒在行尾：直接追加 ASCII 字节，已有 UTF-8 前缀保持完整。
        self.rename[self.rename_len as usize] = c;
        self.rename_len += 1;
        true
    }

    fn pop_utf8(buf: &mut [u8], len: &mut u8) {
        let mut n = *len as usize;
        if n == 0 {
            return;
        }
        n -= 1;
        while n > 0 && (buf[n] & 0xC0) == 0x80 {
            n -= 1;
        }
        *len = n as u8;
    }

    fn clipboard_collect(&mut self, cut: bool) -> usize {
        if self.is_trash() || self.selected_count() == 0 {
            self.set_notice("请选择要操作的项目");
            return 0;
        }
        let slot = self.cur_slot() as usize;
        let mut n = 0usize;
        let mut i = 0usize;
        while i < self.dirs[slot].len as usize && n < CLIP_CAP {
            if self.is_selected_stored(i) {
                self.clip.entries[n] = self.dirs[slot].entries[i];
                n += 1;
            }
            i += 1;
        }
        self.clip.len = n as u8;
        self.clip.source = self.cur_slot();
        self.clip.cut = cut;
        self.clip.active = n > 0;
        n
    }

    /// 复制选中项到内部剪贴板，返回复制数量。
    pub fn copy_selected(&mut self) -> usize {
        let n = self.clipboard_collect(false);
        if n > 0 {
            self.set_notice("已复制");
        }
        n
    }

    /// 剪切选中项到内部剪贴板，返回剪切数量。
    pub fn cut_selected(&mut self) -> usize {
        let n = self.clipboard_collect(true);
        if n > 0 {
            self.set_notice("已剪切");
        }
        n
    }

    /// 返回剪贴板状态文案（复制/剪切）。
    pub fn clipboard_label(&self) -> &'static str {
        if !self.clip.active {
            "剪贴板为空"
        } else if self.clip.cut {
            "已剪切"
        } else {
            "已复制"
        }
    }

    /// 返回剪贴板中的条目数。
    pub fn clipboard_count(&self) -> u8 {
        if self.clip.active {
            self.clip.len
        } else {
            0
        }
    }

    /// 当前目录是否可执行粘贴。
    pub fn can_paste(&self) -> bool {
        self.clip.active && !self.is_trash()
    }

    fn count_clone_nodes(&self, entry: &FileEntry) -> usize {
        if !entry.is_dir() {
            return 0;
        }
        let mut n = 1usize;
        let Some(d) = self.dirs.get(entry.child() as usize) else {
            return n;
        };
        let mut i = 0usize;
        while i < d.len as usize {
            n += self.count_clone_nodes(&d.entries[i]);
            i += 1;
        }
        n
    }

    /// 把剪贴板条目复制或移动到当前目录。
    pub fn paste(&mut self) -> bool {
        if self.deny_if_readonly() {
            return false;
        }
        if self.writable_limited() {
            return false;
        }
        if !self.clip.active {
            self.set_notice("剪贴板为空");
            return false;
        }
        if self.is_trash() {
            self.set_notice("不能粘贴到回收站");
            return false;
        }
        let dst = self.cur_slot();
        if self.clip.cut && self.clip.source == dst {
            self.clip.active = false;
            self.clip.len = 0;
            self.set_notice("剪切已取消");
            return false;
        }
        // 禁止把目录剪切/复制进自身子树，并预检容量，避免半移动。
        let mut src_entries = [FileEntry::new("", FK_TEXT, 0, 0, u8::MAX); CLIP_CAP];
        let clen = self.clip.len as usize;
        src_entries[..clen].copy_from_slice(&self.clip.entries[..clen]);
        if self.clip.cut {
            if self.clip_source_inside_dst(dst, &src_entries[..clen]) {
                self.set_notice("不能移动目录到自身");
                return false;
            }
            if self.dirs[dst as usize].len as usize + clen > DIR_ENTRY_CAP {
                self.set_notice("目标目录已满");
                return false;
            }
            let mut extra_slots = 0usize;
            for entry in src_entries.iter().take(clen) {
                if entry.is_dir() && entry.child() < BASE_DIRS as u8 {
                    extra_slots += self.count_clone_nodes(entry);
                }
            }
            if self.dir_len as usize + extra_slots > DIR_POOL {
                self.set_notice("目录槽已满");
                return false;
            }
        }
        if self.clip.cut {
            // 从源目录移除剪贴板里的项，再插入目标目录。
            let src = self.clip.source as usize;
            let mut keep = [FileEntry::new("", FK_TEXT, 0, 0, u8::MAX); DIR_ENTRY_CAP];
            let mut keep_len = 0usize;
            let mut i = 0usize;
            while i < self.dirs[src].len as usize {
                let e = self.dirs[src].entries[i];
                if !clip_contains(&src_entries[..clen], &e) {
                    keep[keep_len] = e;
                    keep_len += 1;
                }
                i += 1;
            }
            self.dirs[src].entries = keep;
            self.dirs[src].len = keep_len as u8;
            let mut added = 0usize;
            let mut ok = true;
            for entry in src_entries.iter().take(clen) {
                let mut e = *entry;
                if e.is_dir() {
                    if e.child() >= BASE_DIRS as u8 {
                        self.dirs[e.child() as usize].parent = dst;
                    } else {
                        // 基础目录不能真正移动（否则路径树断裂），改为复制克隆。
                        let needed = self.count_clone_nodes(&e);
                        if self.dir_len as usize + needed > DIR_POOL {
                            ok = false;
                            break;
                        }
                        let Some(new_slot) = self.alloc_slot(dst) else {
                            ok = false;
                            break;
                        };
                        if !self.clone_children(e.child(), new_slot) {
                            ok = false;
                            break;
                        }
                        e = FileEntry::new(e.name(), FK_DIR, 0, e.date(), new_slot);
                    }
                }
                if self.insert_named(dst, e, e.is_dir()).is_none() {
                    ok = false;
                    break;
                }
                added += 1;
            }
            self.clip.active = false;
            self.clip.len = 0;
            self.selected = 0;
            self.sel = -1;
            self.sort_current();
            self.scroll = 0;
            if ok {
                self.set_notice("已移动到此处");
                return added > 0;
            }
            self.set_notice("目标目录已满");
            return false;
        }
        // 复制：先统计目录槽需求，不足则整体失败。
        let mut needed = 0usize;
        for e in src_entries.iter().take(clen) {
            needed += self.count_clone_nodes(e);
        }
        if self.dir_len as usize + needed > DIR_POOL
            || self.dirs[dst as usize].len as usize + clen > DIR_ENTRY_CAP
        {
            self.set_notice("空间不足，无法粘贴");
            return false;
        }
        for entry in src_entries.iter().take(clen) {
            let mut e = *entry;
            if e.is_dir() {
                let Some(new_slot) = self.alloc_slot(dst) else {
                    self.set_notice("目录槽已满");
                    return false;
                };
                if !self.clone_children(e.child(), new_slot) {
                    self.set_notice("复制目录失败");
                    return false;
                }
                e = FileEntry::new(e.name(), FK_DIR, 0, e.date(), new_slot);
            }
            if self.insert_named(dst, e, e.is_dir()).is_none() {
                self.set_notice("目标目录已满");
                return false;
            }
        }
        self.selected = 0;
        self.sel = -1;
        self.sort_current();
        self.scroll = 0;
        self.set_notice("已粘贴副本");
        true
    }

    fn clip_source_inside_dst(&self, dst: u8, entries: &[FileEntry]) -> bool {
        for e in entries {
            if e.is_dir() && e.child() != u8::MAX && self.is_descendant(dst, e.child()) {
                return true;
            }
        }
        false
    }

    fn clone_children(&mut self, src: u8, dst: u8) -> bool {
        if src as usize >= DIR_POOL {
            return false;
        }
        let src_data = self.dirs[src as usize];
        let len = src_data.len as usize;
        let mut i = 0usize;
        while i < len {
            let mut e = src_data.entries[i];
            if e.is_dir() {
                let Some(child_slot) = self.alloc_slot(dst) else {
                    return false;
                };
                if !self.clone_children(e.child(), child_slot) {
                    return false;
                }
                e = FileEntry::new(e.name(), FK_DIR, 0, e.date(), child_slot);
            }
            if !self.push_entry(dst as usize, e) {
                return false;
            }
            i += 1;
        }
        true
    }

    /// 把选中项移入回收站。
    pub fn delete_selected(&mut self) -> bool {
        if self.deny_if_readonly() {
            return false;
        }
        if self.snapshot_mode && self.current_writable() {
            if self.dir != FileDir::Usb {
                self.set_notice("可写卷仅支持 /w 根目录");
                return false;
            }
            if self.pending_action.is_some() {
                self.set_notice("上一写操作尚未完成");
                return false;
            }
            if self.selected_count() != 1 || self.sel < 0 {
                self.set_notice("可写卷仅支持删除单个文件");
                return false;
            }
            let slot = self.cur_slot() as usize;
            let idx = self.sel as usize;
            let Some(e) = self.dirs[slot].entries.get(idx) else {
                return false;
            };
            if e.is_dir() {
                self.set_notice("可写卷暂不支持删除目录（8.3 写路径）");
                return false;
            }
            let name_s = e.name();
            if name_s.is_empty() || name_s.len() > FS_ACTION_NAME_CAP {
                self.set_notice("文件名超过 FAT 8.3 限制");
                return false;
            }
            let mut name = [0u8; FS_ACTION_NAME_CAP];
            name[..name_s.len()].copy_from_slice(name_s.as_bytes());
            self.pending_action = Some(FilesAction::Delete {
                name,
                name_len: name_s.len() as u8,
            });
            self.set_notice("正在删除…");
            return true;
        }
        if self.is_trash() {
            return self.trash_purge_selected();
        }
        let n = self.selected_count() as usize;
        if n == 0 {
            self.set_notice("请选择要删除的项目");
            return false;
        }
        if self.trash_len as usize + n > TRASH_CAP {
            self.set_notice("回收站已满");
            return false;
        }
        let slot = self.cur_slot() as usize;
        let mut moved = [TrashData::EMPTY; DIR_ENTRY_CAP];
        let mut moved_len = 0usize;
        let mut keep = [FileEntry::new("", FK_TEXT, 0, 0, u8::MAX); DIR_ENTRY_CAP];
        let mut keep_len = 0usize;
        let mut i = 0usize;
        while i < self.dirs[slot].len as usize {
            let e = self.dirs[slot].entries[i];
            if self.is_selected_stored(i) {
                moved[moved_len] = TrashData {
                    entry: e,
                    origin: slot as u8,
                };
                moved_len += 1;
            } else {
                keep[keep_len] = e;
                keep_len += 1;
            }
            i += 1;
        }
        self.invalidate_nodes();
        self.dirs[slot].entries = keep;
        self.dirs[slot].len = keep_len as u8;
        let mut m = 0usize;
        while m < moved_len {
            if self.trash_len as usize >= TRASH_CAP {
                break;
            }
            self.trash[self.trash_len as usize] = moved[m];
            self.trash_len += 1;
            m += 1;
        }
        self.selected = 0;
        self.sel = -1;
        self.scroll = 0;
        self.set_notice("已移至回收站");
        true
    }

    /// 把回收站选中项还原到原目录。
    pub fn trash_restore_selected(&mut self) -> bool {
        if self.deny_if_readonly() {
            return false;
        }
        if !self.is_trash() {
            return false;
        }
        if self.selected == 0 {
            self.set_notice("请选择要还原的项目");
            return false;
        }
        self.invalidate_nodes();
        let old = self.trash;
        let old_len = self.trash_len as usize;
        let selected = self.selected;
        self.trash_len = 0;
        let mut restored = 0usize;
        let mut i = 0usize;
        while i < old_len {
            let item = old[i];
            if (selected & (1u8 << i)) != 0 {
                let origin = item.origin;
                let mut e = item.entry;
                let origin_ok = (origin as usize) < DIR_POOL
                    && origin != FileDir::Trash.index()
                    && (self.dirs[origin as usize].len as usize) < DIR_ENTRY_CAP;
                let mut ok = origin_ok;
                if ok && e.is_dir() {
                    let child = e.child();
                    if child == u8::MAX {
                        if let Some(ns) = self.alloc_slot(origin) {
                            e = FileEntry::new(e.name(), FK_DIR, 0, e.date(), ns);
                        } else {
                            ok = false;
                        }
                    } else if (child as usize) < DIR_POOL {
                        self.dirs[child as usize].parent = origin;
                    } else {
                        ok = false;
                    }
                }
                if ok && self.insert_named(origin, e, e.is_dir()).is_some() {
                    restored += 1;
                } else if (self.trash_len as usize) < TRASH_CAP {
                    self.trash[self.trash_len as usize] = item;
                    self.trash_len += 1;
                }
            } else if (self.trash_len as usize) < TRASH_CAP {
                self.trash[self.trash_len as usize] = item;
                self.trash_len += 1;
            }
            i += 1;
        }
        self.selected = 0;
        self.sel = -1;
        if restored > 0 {
            self.set_notice("已还原到原位置");
            true
        } else {
            self.set_notice("无法还原");
            false
        }
    }

    /// 永久删除回收站选中项。
    pub fn trash_purge_selected(&mut self) -> bool {
        if self.deny_if_readonly() {
            return false;
        }
        if !self.is_trash() || self.selected == 0 {
            return false;
        }
        self.invalidate_nodes();
        let old = self.trash;
        let old_len = self.trash_len as usize;
        self.trash_len = 0;
        let mut removed = 0usize;
        let mut i = 0usize;
        while i < old_len {
            if self.is_selected_stored(i) {
                removed += 1;
            } else if (self.trash_len as usize) < TRASH_CAP {
                self.trash[self.trash_len as usize] = old[i];
                self.trash_len += 1;
            }
            i += 1;
        }
        self.selected = 0;
        self.sel = -1;
        if removed > 0 {
            self.set_notice("已永久删除");
            true
        } else {
            false
        }
    }

    /// 清空回收站。
    pub fn trash_empty(&mut self) -> bool {
        if !self.is_trash() || self.trash_len == 0 {
            self.set_notice("回收站已空");
            return false;
        }
        self.trash_len = 0;
        self.selected = 0;
        self.sel = -1;
        self.set_notice("回收站已清空");
        true
    }

    // ------------------------------------------------------------------
    // 文本输入（搜索、路径、重命名共用）
    // ------------------------------------------------------------------

    /// 是否有搜索、路径或重命名输入处于聚焦状态。
    pub fn any_input_focus(&self) -> bool {
        self.renaming || self.path_edit || self.search_focus
    }

    /// 处理文件应用内的按键（输入、确认、取消与退格）。
    pub fn key(&mut self, c: u8) -> bool {
        if self.renaming {
            match c {
                0x1B => {
                    self.rename_cancel();
                    return true;
                }
                b'\r' | b'\n' => {
                    self.rename_commit();
                    return true;
                }
                0x08 | 0x7F => {
                    let mut l = self.rename_len;
                    Self::pop_utf8(&mut self.rename, &mut l);
                    self.rename_len = l;
                    return true;
                }
                _ => {
                    if self.rename_push(c) {
                        return true;
                    }
                    return false;
                }
            }
        }
        if self.path_edit {
            match c {
                0x1B => {
                    self.path_edit_cancel();
                    return true;
                }
                b'\r' | b'\n' => {
                    self.path_edit_commit();
                    return true;
                }
                0x08 | 0x7F => {
                    let mut l = self.path_len;
                    Self::pop_utf8(&mut self.path_buf, &mut l);
                    self.path_len = l;
                    self.path_error = false;
                    return true;
                }
                _ => {
                    if (0x20..=0x7E).contains(&c) && (self.path_len as usize) < PATH_CAP {
                        self.path_buf[self.path_len as usize] = c;
                        self.path_len += 1;
                        self.path_error = false;
                        return true;
                    }
                    return false;
                }
            }
        }
        if self.search_focus {
            match c {
                0x1B => {
                    if self.search_len == 0 {
                        self.search_focus = false;
                    } else {
                        self.search_clear();
                    }
                    return true;
                }
                b'\r' | b'\n' => {
                    self.search_focus = false;
                    return true;
                }
                0x08 | 0x7F => {
                    let mut l = self.search_len;
                    Self::pop_utf8(&mut self.search, &mut l);
                    self.search_len = l;
                    self.sel = -1;
                    self.selected = 0;
                    self.scroll = 0;
                    return true;
                }
                _ => {
                    if (0x20..=0x7E).contains(&c) && (self.search_len as usize) < SEARCH_CAP {
                        self.search[self.search_len as usize] = c;
                        self.search_len += 1;
                        self.sel = -1;
                        self.selected = 0;
                        self.scroll = 0;
                        return true;
                    }
                    return false;
                }
            }
        }
        if c == 0x1B && (self.menu_open || self.more_open) {
            self.menu_open = false;
            self.more_open = false;
            return true;
        }
        false
    }

    /// 返回搜索框当前文本。
    pub fn search_str(&self) -> &str {
        core::str::from_utf8(&self.search[..self.search_len as usize]).unwrap_or("")
    }

    /// 返回路径编辑框当前文本。
    pub fn path_edit_str(&self) -> &str {
        core::str::from_utf8(&self.path_buf[..self.path_len as usize]).unwrap_or("")
    }

    /// 返回重命名输入框当前文本。
    pub fn rename_str(&self) -> &str {
        core::str::from_utf8(&self.rename[..self.rename_len as usize]).unwrap_or("")
    }
}

impl Default for FilesState {
    fn default() -> Self {
        Self::new()
    }
}

fn clip_contains(entries: &[FileEntry], e: &FileEntry) -> bool {
    for c in entries {
        if c.name() == e.name() && c.kind() == e.kind() {
            return true;
        }
    }
    false
}

fn cmp_name_ci(a: &str, b: &str) -> Ordering {
    let mut i = 0usize;
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    while i < ab.len() && i < bb.len() {
        let x = ab[i].to_ascii_lowercase();
        let y = bb[i].to_ascii_lowercase();
        if x != y {
            return x.cmp(&y);
        }
        i += 1;
    }
    ab.len().cmp(&bb.len())
}

fn copy_bytes(out: &mut [u8], s: &str) -> usize {
    let b = s.as_bytes();
    let n = b.len().min(out.len());
    out[..n].copy_from_slice(&b[..n]);
    n
}

fn copy_name(out: &mut [u8; FILE_NAME_CAP], s: &str) -> usize {
    let mut n = 0usize;
    for ch in s.chars() {
        let l = ch.len_utf8();
        if n + l > FILE_NAME_CAP {
            break;
        }
        let mut b = [0u8; 4];
        ch.encode_utf8(&mut b);
        out[n..n + l].copy_from_slice(&b[..l]);
        n += l;
    }
    n
}

fn fmt_dec(mut v: u32, out: &mut [u8; 12]) -> &str {
    let mut i = 12usize;
    loop {
        i -= 1;
        out[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 || i == 0 {
            break;
        }
    }
    core::str::from_utf8(&out[i..]).unwrap_or("")
}
