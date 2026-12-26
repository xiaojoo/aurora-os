//! 大文件只读分页状态（openidea `READ_ONLY_THRESHOLD` / `MAX_OPEN_SIZE` 的 AUI 版）。
//!
//! AUI 编辑器的小文件模型是固定 `BUF_CAP` 的完整文档；数十上百 MiB 的文本无法装进
//! 内核里那块 8 KiB 缓冲。这里把同一块缓冲改作一个行对齐的窗口缓存：宿主只按需读取
//! 当前窗口，方向键/翻页/滚轮在窗口内移动，越界时由宿主再读下一页或上一页。
//! 窗口模型只读，不做编辑、撤销、剪贴板与查找。

/// 与 openidea `MAX_OPEN_SIZE` 对齐的硬上限：超过 512 MiB 直接拒绝打开。
pub const MAX_OPEN_BYTES: u32 = 512 * 1024 * 1024;
/// 可回退的页起点历史条数（每页 8 KiB，足够覆盖一轮翻页回看）。
pub const PAGE_HISTORY: usize = 16;

/// 页请求：宿主据此从只读卷读取 `offset` 起的一页。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageRequest {
    /// 文件内起始字节偏移。
    pub offset: u32,
    /// 窗口首行的绝对行号（0 基；`lines_known=false` 时无效）。
    pub line_base: u32,
    /// 行号是否可从文件起点连续推出。
    pub lines_known: bool,
    /// 是否是回退到上一页（加载后滚到页尾，保持阅读位置连续）。
    pub back: bool,
    /// 是否从 `offset` 起寻找下一个换行再作为窗口起点（Ctrl+End 跳到 EOF 用）。
    pub align_start: bool,
    /// 加载后是否滚到窗口底部（Ctrl+End）。
    pub scroll_to_end: bool,
}

impl PageRequest {
    /// 首页请求（文件开头）。
    pub const FIRST: Self = PageRequest {
        offset: 0,
        line_base: 0,
        lines_known: true,
        back: false,
        align_start: false,
        scroll_to_end: false,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PageMark {
    base: u32,
    line_base: u32,
    lines_known: bool,
}

/// 只读分页窗口状态；`active=false` 时编辑器走普通小文件模型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PagedState {
    /// 是否处于大文件只读分页模式。
    pub active: bool,
    /// 文件总字节数。
    pub size: u32,
    /// 当前窗口在文件内的起始字节偏移。
    pub base: u32,
    /// 当前窗口首行的绝对行号（0 基）。
    pub line_base: u32,
    /// 绝对行号是否可信。
    pub lines_known: bool,
    /// 当前窗口是否已到文件末尾。
    pub at_eof: bool,
    history: [PageMark; PAGE_HISTORY],
    hist_len: u8,
    pending: Option<PageRequest>,
}

impl PagedState {
    /// 非分页模式。
    pub const INACTIVE: Self = PagedState {
        active: false,
        size: 0,
        base: 0,
        line_base: 0,
        lines_known: true,
        at_eof: true,
        history: [PageMark {
            base: 0,
            line_base: 0,
            lines_known: true,
        }; PAGE_HISTORY],
        hist_len: 0,
        pending: None,
    };

    /// 清空历史与挂起请求，准备接收新文件。
    pub fn reset(&mut self, size: u32, base: u32, line_base: u32, lines_known: bool, at_eof: bool) {
        self.active = true;
        self.size = size;
        self.base = base;
        self.line_base = line_base;
        self.lines_known = lines_known;
        self.at_eof = at_eof;
        self.hist_len = 0;
        self.pending = None;
    }

    /// 切换窗口位置但保留页历史（翻页返回上一页用）。
    pub fn set_window(&mut self, size: u32, base: u32, line_base: u32, lines_known: bool, at_eof: bool) {
        self.active = true;
        self.size = size;
        self.base = base;
        self.line_base = line_base;
        self.lines_known = lines_known;
        self.at_eof = at_eof;
        self.pending = None;
    }

    /// 挂起一个页请求（同一时刻只保留最新一个）。
    pub fn request(&mut self, req: PageRequest) {
        self.pending = Some(req);
    }

    /// 取走挂起的页请求（取走即清空）。
    pub fn take_request(&mut self) -> Option<PageRequest> {
        self.pending.take()
    }

    /// 压入当前页起点，供 PageUp / 滚轮回退使用。
    pub fn push_mark(&mut self, base: u32, line_base: u32, lines_known: bool) {
        if self.hist_len as usize >= PAGE_HISTORY {
            let mut i = 1usize;
            while i < PAGE_HISTORY {
                self.history[i - 1] = self.history[i];
                i += 1;
            }
            self.hist_len = (PAGE_HISTORY - 1) as u8;
        }
        self.history[self.hist_len as usize] = PageMark {
            base,
            line_base,
            lines_known,
        };
        self.hist_len += 1;
    }

    /// 弹出最近压入的上一页起点。
    pub fn pop_mark(&mut self) -> Option<(u32, u32, bool)> {
        if self.hist_len == 0 {
            return None;
        }
        self.hist_len -= 1;
        let m = self.history[self.hist_len as usize];
        Some((m.base, m.line_base, m.lines_known))
    }

    /// 是否有可回退的页历史。
    pub fn has_history(&self) -> bool {
        self.hist_len != 0
    }
}