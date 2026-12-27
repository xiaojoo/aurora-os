//! ADR-881：参考 ClamAV 组件架构重做的 Aurora OS 安全中心（独立可插拔 crate `aui-security`）。
//!
//! 整个应用只依赖 `aui-core`，保持 `no_std`、固定容量与零堆分配、零 `unsafe`：
//! - 本文件：总览 / 扫描 / 隔离区 / 更新 / 日志 / 设置六个页面的状态机；
//! - `ui.rs`：布局、命中与绘制（通过 [`SecurityDraw`] 交给桌面像素适配器执行）。
//!
//! 参考 ClamAV 的组件边界（`clamscan` 按需扫描、`clamd` 守护进程、`freshclam`
//! 特征库更新、`clamonacc` 实时防护、`clamdtop` 监控、`sigtool` 签名工具），
//! 但本 crate 是**本地签名引擎原型**：不集成 libclamav、不联网更新、不扫真实磁盘字节，
//! 只用内置测试样本（含无害 EICAR 测试特征）演示检出、隔离、恢复、删除与更新流程。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![allow(missing_docs)]

use aui_core::Rect;

mod ui;

pub use ui::{
    paint, Hit, Palette, SecurityDraw, SecurityIcon, TextAlign, LOG_FILTERS, SIDEBAR_W,
};

#[cfg(test)]
mod tests;

/// 内置扫描目标数量。
pub const TARGET_COUNT: usize = 12;
/// 单次扫描最多保留的检出条目。
pub const FINDING_CAP: usize = 8;
/// 隔离区容量。
pub const QUARANTINE_CAP: usize = 8;
/// 日志环形固定容量。
pub const LOG_CAP: usize = 32;
/// 日志文本固定容量（字节）。ADR-881 实测：内核 `desktop_ui_loop` 整值栈放 `Desktop`，
/// 32×128 字节日志会把启动栈压穿 guard page；64 字节足够显示日志主体且留出栈余量。
pub const LOG_TEXT_CAP: usize = 64;
/// `freshclam` 参考组件数量。
pub const COMPONENT_COUNT: usize = 6;

/// 检出结果处置状态。
pub const FINDING_PENDING: u8 = 0;
pub const FINDING_QUARANTINED: u8 = 1;
pub const FINDING_IGNORED: u8 = 2;
pub const FINDING_DELETED: u8 = 3;

/// 每处理一个扫描目标的模拟耗时（毫秒）。
pub const SCAN_STEP_MS: u32 = 180;
/// 一次特征库更新检查的模拟耗时（毫秒）。
pub const UPDATE_STEP_MS: u32 = 1280;

/// 侧栏导航页。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Page {
    Dashboard = 0,
    Scan = 1,
    Quarantine = 2,
    Updates = 3,
    Logs = 4,
    Settings = 5,
}

impl Page {
    pub const COUNT: usize = 6;
    pub const ALL: [Page; Self::COUNT] = [
        Page::Dashboard,
        Page::Scan,
        Page::Quarantine,
        Page::Updates,
        Page::Logs,
        Page::Settings,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn title(self) -> &'static str {
        match self {
            Page::Dashboard => "安全总览",
            Page::Scan => "病毒扫描",
            Page::Quarantine => "隔离区",
            Page::Updates => "特征库更新",
            Page::Logs => "防护日志",
            Page::Settings => "安全设置",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Page::Dashboard => "本机防护状态与 ClamAV 组件概览",
            Page::Scan => "按需扫描文件并处置检出威胁",
            Page::Quarantine => "隔离文件处置与恢复",
            Page::Updates => "特征库版本与 freshclam 更新",
            Page::Logs => "扫描、威胁、更新与系统事件",
            Page::Settings => "防护、扫描与引擎选项",
        }
    }

    pub const fn nav_label(self) -> &'static str {
        match self {
            Page::Dashboard => "总览",
            Page::Scan => "扫描",
            Page::Quarantine => "隔离区",
            Page::Updates => "更新",
            Page::Logs => "日志",
            Page::Settings => "设置",
        }
    }
}

/// 扫描方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ScanKind {
    Quick = 0,
    Full = 1,
    Custom = 2,
}

impl ScanKind {
    pub const ALL: [ScanKind; 3] = [ScanKind::Quick, ScanKind::Full, ScanKind::Custom];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn title(self) -> &'static str {
        match self {
            ScanKind::Quick => "快速扫描",
            ScanKind::Full => "全盘扫描",
            ScanKind::Custom => "自定义扫描",
        }
    }

    pub const fn detail(self) -> &'static str {
        match self {
            ScanKind::Quick => "常用位置 · 5 项",
            ScanKind::Full => "全部内置目标 · 12 项",
            ScanKind::Custom => "/w 用户卷 · 3 项",
        }
    }

    pub const fn hint(self) -> &'static str {
        match self {
            ScanKind::Quick => "/tmp · /etc · /bin · /var/lib/clamav",
            ScanKind::Full => "系统目录、用户卷与文档全量检查",
            ScanKind::Custom => "/w/下载 · /w/Documents · /w/Pictures",
        }
    }

    pub const fn log_name(self) -> &'static str {
        match self {
            ScanKind::Quick => "快速扫描",
            ScanKind::Full => "全盘扫描",
            ScanKind::Custom => "自定义扫描",
        }
    }
}

/// 扫描阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanState {
    Idle,
    Scanning,
    Done,
    Stopped,
}

/// 特征库更新阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
}

/// 内置样本的判定结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Clean,
    EicarTest,
    TestPacked,
}

impl Verdict {
    pub const fn is_threat(self) -> bool {
        !matches!(self, Verdict::Clean)
    }

    pub const fn threat_name(self) -> &'static str {
        match self {
            Verdict::Clean => "",
            Verdict::EicarTest => "Eicar-Test-Signature",
            Verdict::TestPacked => "Test.Trojan.Packed-1",
        }
    }
}

/// 内置扫描目标（固定静态表，零堆）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanTarget {
    pub path: &'static str,
    pub size: u32,
    pub verdict: Verdict,
    pub quick: bool,
    pub full: bool,
    pub custom: bool,
}

impl ScanTarget {
    pub const fn selected_by(&self, kind: ScanKind) -> bool {
        match kind {
            ScanKind::Quick => self.quick,
            ScanKind::Full => self.full,
            ScanKind::Custom => self.custom,
        }
    }
}

/// 内置扫描目标表。快速 5 项、全盘 12 项、自定义（`/w` 用户卷）3 项；
/// 其中 `/tmp/eicar.com` 是 ClamAV 常用的无害 EICAR 测试特征，
/// `/w/下载/setup_patch.bin` 是合成的打包样本名（不包含真实恶意代码）。
pub const TARGETS: [ScanTarget; TARGET_COUNT] = [
    ScanTarget {
        path: "/tmp/eicar.com",
        size: 68,
        verdict: Verdict::EicarTest,
        quick: true,
        full: true,
        custom: false,
    },
    ScanTarget {
        path: "/w/下载/setup_patch.bin",
        size: 2_416_640,
        verdict: Verdict::TestPacked,
        quick: false,
        full: true,
        custom: true,
    },
    ScanTarget {
        path: "/bin/aurora-shell",
        size: 1_204_224,
        verdict: Verdict::Clean,
        quick: true,
        full: true,
        custom: false,
    },
    ScanTarget {
        path: "/etc/clamd.conf",
        size: 2_184,
        verdict: Verdict::Clean,
        quick: true,
        full: true,
        custom: false,
    },
    ScanTarget {
        path: "/var/lib/clamav/daily.cvd",
        size: 62_914_560,
        verdict: Verdict::Clean,
        quick: true,
        full: true,
        custom: false,
    },
    ScanTarget {
        path: "/home/notes/readme.txt",
        size: 1_284,
        verdict: Verdict::Clean,
        quick: false,
        full: true,
        custom: false,
    },
    ScanTarget {
        path: "/w/Documents/todo.txt",
        size: 420,
        verdict: Verdict::Clean,
        quick: false,
        full: true,
        custom: true,
    },
    ScanTarget {
        path: "/w/Pictures/wallpaper.ppm",
        size: 1_920_054,
        verdict: Verdict::Clean,
        quick: false,
        full: true,
        custom: true,
    },
    ScanTarget {
        path: "/DOCS/aurora-manual.md",
        size: 14_820,
        verdict: Verdict::Clean,
        quick: false,
        full: true,
        custom: false,
    },
    ScanTarget {
        path: "/usr/lib/libaui.so",
        size: 812_032,
        verdict: Verdict::Clean,
        quick: false,
        full: true,
        custom: false,
    },
    ScanTarget {
        path: "/tmp/session.log",
        size: 8_412,
        verdict: Verdict::Clean,
        quick: true,
        full: true,
        custom: false,
    },
    ScanTarget {
        path: "/home/bin/notes.sh",
        size: 2_016,
        verdict: Verdict::Clean,
        quick: false,
        full: true,
        custom: false,
    },
];

/// 参考 ClamAV 的六个工具/守护进程组件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Component {
    pub name: &'static str,
    pub role: &'static str,
    pub detail: &'static str,
}

pub const COMPONENTS: [Component; COMPONENT_COUNT] = [
    Component {
        name: "clamscan",
        role: "按需扫描",
        detail: "快速 / 全盘 / 自定义扫描入口",
    },
    Component {
        name: "clamd",
        role: "守护进程",
        detail: "维护本地扫描服务与引擎状态",
    },
    Component {
        name: "freshclam",
        role: "特征更新",
        detail: "同步 daily / main / bytecode 特征库",
    },
    Component {
        name: "clamonacc",
        role: "实时防护",
        detail: "监控文件访问并联动隔离",
    },
    Component {
        name: "clamdtop",
        role: "状态监控",
        detail: "查看扫描队列与守护进程状态",
    },
    Component {
        name: "sigtool",
        role: "签名工具",
        detail: "特征库版本与签名拆分参考",
    },
];

/// 一条扫描检出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Finding {
    pub target: u8,
    /// 0 待处理 / 1 已隔离 / 2 已忽略 / 3 已删除。
    pub resolved: u8,
}

impl Finding {
    pub fn path(&self) -> &'static str {
        TARGETS[self.target as usize % TARGET_COUNT].path
    }

    pub fn threat(&self) -> &'static str {
        TARGETS[self.target as usize % TARGET_COUNT].verdict.threat_name()
    }
}

/// 隔离区条目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuarantineEntry {
    pub target: u8,
    pub seq: u16,
}

impl QuarantineEntry {
    pub fn path(&self) -> &'static str {
        TARGETS[self.target as usize % TARGET_COUNT].path
    }

    pub fn threat(&self) -> &'static str {
        TARGETS[self.target as usize % TARGET_COUNT].verdict.threat_name()
    }

    pub fn size(&self) -> u32 {
        TARGETS[self.target as usize % TARGET_COUNT].size
    }
}

/// 日志类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind {
    Scan,
    Threat,
    Update,
    System,
}

impl LogKind {
    pub const fn label(self) -> &'static str {
        match self {
            LogKind::Scan => "扫描",
            LogKind::Threat => "威胁",
            LogKind::Update => "更新",
            LogKind::System => "系统",
        }
    }

    /// 与 `LOG_FILTERS` 对齐：1=威胁，2=扫描，3=更新，4=系统。
    pub const fn filter_id(self) -> u8 {
        match self {
            LogKind::Threat => 1,
            LogKind::Scan => 2,
            LogKind::Update => 3,
            LogKind::System => 4,
        }
    }
}

/// 固定容量日志文本。
#[derive(Clone, Copy)]
pub struct LogText {
    buf: [u8; LOG_TEXT_CAP],
    len: u8,
}

impl LogText {
    pub fn new() -> Self {
        Self {
            buf: [0; LOG_TEXT_CAP],
            len: 0,
        }
    }

    pub fn push_str(mut self, s: &str) -> Self {
        for ch in s.chars() {
            let mut tmp = [0u8; 4];
            let bytes = ch.encode_utf8(&mut tmp).as_bytes();
            if self.len as usize + bytes.len() > LOG_TEXT_CAP {
                break;
            }
            let mut k = 0usize;
            while k < bytes.len() {
                self.buf[self.len as usize] = bytes[k];
                self.len += 1;
                k += 1;
            }
        }
        self
    }

    pub fn push_u32(mut self, mut n: u32) -> Self {
        let mut tmp = [0u8; 10];
        let mut k = 0usize;
        if n == 0 {
            tmp[0] = b'0';
            k = 1;
        } else {
            while n > 0 && k < tmp.len() {
                tmp[k] = b'0' + (n % 10) as u8;
                n /= 10;
                k += 1;
            }
        }
        while k > 0 {
            k -= 1;
            if (self.len as usize) < LOG_TEXT_CAP {
                self.buf[self.len as usize] = tmp[k];
                self.len += 1;
            }
        }
        self
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }
}

impl Default for LogText {
    fn default() -> Self {
        Self::new()
    }
}

/// 一条固定容量日志（最新在前）。
#[derive(Clone, Copy)]
pub struct LogEntry {
    kind: LogKind,
    text: LogText,
    secs: u16,
}

impl LogEntry {
    pub fn kind(&self) -> LogKind {
        self.kind
    }

    pub fn text(&self) -> &str {
        self.text.as_str()
    }

    pub fn secs(&self) -> u16 {
        self.secs
    }
}

/// 将秒数写成 `MM:SS`（分钟可超过 99，最多写 7 字节）。
pub fn fmt_secs(secs: u16, out: &mut [u8; 8]) -> usize {
    let m = secs / 60;
    let s = secs % 60;
    let mut n = 0usize;
    if m >= 10 {
        out[n] = b'0' + ((m / 10) % 10) as u8;
        n += 1;
    }
    out[n] = b'0' + (m % 10) as u8;
    n += 1;
    out[n] = b':';
    n += 1;
    out[n] = b'0' + (s / 10) as u8;
    n += 1;
    out[n] = b'0' + (s % 10) as u8;
    n += 1;
    n
}

/// 安全中心状态机（固定容量、零堆）。
#[derive(Clone)]
pub struct Security {
    page: Page,
    scan_kind: ScanKind,
    scan_state: ScanState,
    scan_list: [u8; TARGET_COUNT],
    scan_len: u8,
    scan_pos: u8,
    scan_acc_ms: u16,
    scan_found: u8,
    findings: [Finding; FINDING_CAP],
    finding_len: u8,
    quarantine: [QuarantineEntry; QUARANTINE_CAP],
    q_len: u8,
    q_seq: u16,
    ignored_mask: u16,
    last_scan_kind: Option<ScanKind>,
    last_scan_completed: bool,
    last_scan_files: u8,
    last_scan_found: u8,
    files_scanned: u32,
    threats_found_total: u32,
    update_state: UpdateState,
    update_acc_ms: u32,
    just_updated: bool,
    daily_version: u32,
    main_version: u32,
    bytecode_version: u32,
    logs: [LogEntry; LOG_CAP],
    log_len: u8,
    log_filter: u8,
    log_scroll: u16,
    q_scroll: u16,
    session_ms: u64,
    realtime_on: bool,
    archive_on: bool,
    notify_on: bool,
    auto_update: bool,
    backup_on: bool,
    daemon_on: bool,
    heuristic: u8,
}

impl Default for Security {
    fn default() -> Self {
        Self::new()
    }
}

impl Security {
    /// 新建安全中心：默认总览页、实时防护/守护进程开启、特征库 27560。
    pub fn new() -> Self {
        let mut s = Self {
            page: Page::Dashboard,
            scan_kind: ScanKind::Quick,
            scan_state: ScanState::Idle,
            scan_list: [0; TARGET_COUNT],
            scan_len: 0,
            scan_pos: 0,
            scan_acc_ms: 0,
            scan_found: 0,
            findings: [Finding {
                target: 0,
                resolved: FINDING_PENDING,
            }; FINDING_CAP],
            finding_len: 0,
            quarantine: [QuarantineEntry { target: 0, seq: 0 }; QUARANTINE_CAP],
            q_len: 0,
            q_seq: 0,
            ignored_mask: 0,
            last_scan_kind: None,
            last_scan_completed: false,
            last_scan_files: 0,
            last_scan_found: 0,
            files_scanned: 0,
            threats_found_total: 0,
            update_state: UpdateState::Idle,
            update_acc_ms: 0,
            just_updated: false,
            daily_version: 27_560,
            main_version: 62,
            bytecode_version: 341,
            logs: [LogEntry {
                kind: LogKind::System,
                text: LogText::new(),
                secs: 0,
            }; LOG_CAP],
            log_len: 0,
            log_filter: 0,
            log_scroll: 0,
            q_scroll: 0,
            session_ms: 0,
            realtime_on: true,
            archive_on: true,
            notify_on: true,
            auto_update: true,
            backup_on: true,
            daemon_on: true,
            heuristic: 1,
        };
        s.push_log(
            LogKind::Update,
            LogText::new()
                .push_str("daily.cvd ")
                .push_u32(s.daily_version)
                .push_str(" 已加载 · 本地特征库就绪"),
        );
        s.push_log(
            LogKind::System,
            LogText::new().push_str("clamd 守护进程已启动 · 本地扫描服务就绪"),
        );
        s.push_log(
            LogKind::System,
            LogText::new().push_str("实时防护已开启 · clamonacc 监控文件访问"),
        );
        s
    }

    // ------------------------------------------------------------------
    // 只读访问器
    // ------------------------------------------------------------------

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn scan_kind(&self) -> ScanKind {
        self.scan_kind
    }

    pub fn scan_state(&self) -> ScanState {
        self.scan_state
    }

    pub fn scan_len(&self) -> usize {
        self.scan_len as usize
    }

    pub fn scan_pos(&self) -> usize {
        self.scan_pos as usize
    }

    /// 扫描进度千分比 0..=1000。
    pub fn scan_progress(&self) -> u16 {
        let len = self.scan_len as u32;
        if len == 0 {
            return 0;
        }
        match self.scan_state {
            ScanState::Idle => 0,
            ScanState::Done => 1000,
            ScanState::Stopped => ((self.scan_pos as u32) * 1000 / len).min(1000) as u16,
            ScanState::Scanning => {
                let part = ((self.scan_acc_ms as u32) * 1000 / SCAN_STEP_MS).min(999);
                (((self.scan_pos as u32) * 1000 + part) / len).min(1000) as u16
            }
        }
    }

    /// 当前正在扫描的位置（仅扫描中且未到末尾时返回）。
    pub fn scan_current_path(&self) -> Option<&'static str> {
        if self.scan_state != ScanState::Scanning {
            return None;
        }
        let pos = self.scan_pos as usize;
        if pos < self.scan_len as usize && pos < TARGET_COUNT {
            let id = self.scan_list[pos] as usize;
            TARGETS.get(id).map(|t| t.path)
        } else {
            None
        }
    }

    pub fn finding_len(&self) -> usize {
        self.finding_len as usize
    }

    pub fn finding(&self, i: usize) -> Option<Finding> {
        if i < self.finding_len as usize {
            Some(self.findings[i])
        } else {
            None
        }
    }

    pub fn pending_findings(&self) -> usize {
        let mut n = 0usize;
        let mut i = 0usize;
        while i < self.finding_len as usize {
            if self.findings[i].resolved == FINDING_PENDING {
                n += 1;
            }
            i += 1;
        }
        n
    }

    pub fn quarantine_len(&self) -> usize {
        self.q_len as usize
    }

    pub fn quarantine_entry(&self, i: usize) -> Option<QuarantineEntry> {
        if i < self.q_len as usize {
            Some(self.quarantine[i])
        } else {
            None
        }
    }

    pub fn log_len(&self) -> usize {
        self.log_len as usize
    }

    pub fn log(&self, i: usize) -> Option<LogEntry> {
        if i < self.log_len as usize {
            Some(self.logs[i])
        } else {
            None
        }
    }

    pub fn log_filter(&self) -> u8 {
        self.log_filter
    }

    pub fn log_scroll(&self) -> u16 {
        self.log_scroll
    }

    pub fn q_scroll(&self) -> u16 {
        self.q_scroll
    }

    /// 当前筛选下的日志条数。
    pub fn filtered_log_len(&self) -> usize {
        let mut n = 0usize;
        let mut i = 0usize;
        while i < self.log_len as usize {
            if self.log_matches(i) {
                n += 1;
            }
            i += 1;
        }
        n
    }

    /// 当前筛选下第 `slot` 条日志（0 = 最新）。
    pub fn filtered_log(&self, slot: usize) -> Option<LogEntry> {
        let mut seen = 0usize;
        let mut i = 0usize;
        while i < self.log_len as usize {
            if self.log_matches(i) {
                if seen == slot {
                    return Some(self.logs[i]);
                }
                seen += 1;
            }
            i += 1;
        }
        None
    }

    fn log_matches(&self, i: usize) -> bool {
        if self.log_filter == 0 {
            return true;
        }
        self.logs[i].kind.filter_id() == self.log_filter
    }

    pub fn files_scanned(&self) -> u32 {
        self.files_scanned
    }

    pub fn threats_found_total(&self) -> u32 {
        self.threats_found_total
    }

    pub fn last_scan_kind(&self) -> Option<ScanKind> {
        self.last_scan_kind
    }

    pub fn last_scan_completed(&self) -> bool {
        self.last_scan_completed
    }

    pub fn last_scan_files(&self) -> u8 {
        self.last_scan_files
    }

    pub fn last_scan_found(&self) -> u8 {
        self.last_scan_found
    }

    pub fn update_state(&self) -> UpdateState {
        self.update_state
    }

    /// 更新进度千分比 0..=1000。
    pub fn update_progress(&self) -> u16 {
        ((self.update_acc_ms.min(UPDATE_STEP_MS) * 1000) / UPDATE_STEP_MS) as u16
    }

    pub fn just_updated(&self) -> bool {
        self.just_updated
    }

    pub fn daily_version(&self) -> u32 {
        self.daily_version
    }

    pub fn main_version(&self) -> u32 {
        self.main_version
    }

    pub fn bytecode_version(&self) -> u32 {
        self.bytecode_version
    }

    pub fn realtime_on(&self) -> bool {
        self.realtime_on
    }

    pub fn archive_on(&self) -> bool {
        self.archive_on
    }

    pub fn notify_on(&self) -> bool {
        self.notify_on
    }

    pub fn auto_update(&self) -> bool {
        self.auto_update
    }

    pub fn backup_on(&self) -> bool {
        self.backup_on
    }

    pub fn daemon_on(&self) -> bool {
        self.daemon_on
    }

    pub fn heuristic(&self) -> u8 {
        self.heuristic
    }

    pub fn heuristic_label(&self) -> &'static str {
        match self.heuristic {
            0 => "低",
            2 => "高",
            _ => "平衡",
        }
    }

    pub fn ignored_mask(&self) -> u16 {
        self.ignored_mask
    }

    // ------------------------------------------------------------------
    // 日志
    // ------------------------------------------------------------------

    fn push_log(&mut self, kind: LogKind, text: LogText) {
        let len = self.log_len as usize;
        let keep = len.min(LOG_CAP - 1);
        let mut i = keep;
        while i > 0 {
            self.logs[i] = self.logs[i - 1];
            i -= 1;
        }
        self.logs[0] = LogEntry {
            kind,
            text,
            secs: (self.session_ms / 1000).min(u16::MAX as u64) as u16,
        };
        if len < LOG_CAP {
            self.log_len = (len + 1) as u8;
        }
    }

    // ------------------------------------------------------------------
    // 页面 / 滚动
    // ------------------------------------------------------------------

    pub fn set_page(&mut self, page: Page) -> bool {
        if self.page == page {
            return false;
        }
        self.page = page;
        true
    }

    pub fn set_log_filter(&mut self, filter: u8) -> bool {
        let f = filter.min(4);
        if self.log_filter == f {
            return false;
        }
        self.log_filter = f;
        self.log_scroll = 0;
        true
    }

    pub fn set_log_scroll(&mut self, scroll: u16) -> bool {
        if self.log_scroll == scroll {
            return false;
        }
        self.log_scroll = scroll;
        true
    }

    pub fn set_q_scroll(&mut self, scroll: u16) -> bool {
        if self.q_scroll == scroll {
            return false;
        }
        self.q_scroll = scroll;
        true
    }

    // ------------------------------------------------------------------
    // 扫描
    // ------------------------------------------------------------------

    pub fn select_scan_kind(&mut self, kind: ScanKind) -> bool {
        if self.scan_state == ScanState::Scanning || self.scan_kind == kind {
            return false;
        }
        self.scan_kind = kind;
        true
    }

    /// 启动一次扫描；扫描进行中重复调用返回 false。
    pub fn start_scan(&mut self, kind: ScanKind) -> bool {
        if self.scan_state == ScanState::Scanning {
            return false;
        }
        self.scan_kind = kind;
        self.scan_list = [0; TARGET_COUNT];
        let mut len = 0usize;
        let mut i = 0usize;
        while i < TARGET_COUNT {
            if TARGETS[i].selected_by(kind) {
                self.scan_list[len] = i as u8;
                len += 1;
            }
            i += 1;
        }
        self.scan_len = len as u8;
        self.scan_pos = 0;
        self.scan_acc_ms = 0;
        self.scan_found = 0;
        self.finding_len = 0;
        self.scan_state = ScanState::Scanning;
        self.push_log(
            LogKind::Scan,
            LogText::new()
                .push_str("开始")
                .push_str(kind.log_name())
                .push_str(" · 目标 ")
                .push_u32(len as u32)
                .push_str(" 项"),
        );
        true
    }

    /// 停止正在进行的扫描，保留已检出结果。
    pub fn stop_scan(&mut self) -> bool {
        if self.scan_state != ScanState::Scanning {
            return false;
        }
        self.scan_state = ScanState::Stopped;
        self.scan_acc_ms = 0;
        self.last_scan_kind = Some(self.scan_kind);
        self.last_scan_completed = false;
        self.last_scan_files = self.scan_pos;
        self.last_scan_found = self.scan_found;
        let pos = self.scan_pos as u32;
        let len = self.scan_len as u32;
        self.push_log(
            LogKind::Scan,
            LogText::new()
                .push_str("扫描已停止 · 已检查 ")
                .push_u32(pos)
                .push_str("/")
                .push_u32(len)
                .push_str(" 项"),
        );
        true
    }

    fn is_quarantined(&self, target: u8) -> bool {
        let mut i = 0usize;
        while i < self.q_len as usize {
            if self.quarantine[i].target == target {
                return true;
            }
            i += 1;
        }
        false
    }

    fn is_ignored(&self, target: u8) -> bool {
        target < 16 && (self.ignored_mask & (1u16 << target)) != 0
    }

    fn process_next_target(&mut self) {
        let pos = self.scan_pos as usize;
        if pos >= self.scan_len as usize || pos >= TARGET_COUNT {
            self.finish_scan();
            return;
        }
        let id = self.scan_list[pos];
        self.scan_pos = (pos + 1) as u8;
        self.files_scanned = self.files_scanned.saturating_add(1);
        let target = &TARGETS[id as usize];
        if target.verdict.is_threat() && !self.is_quarantined(id) && !self.is_ignored(id) {
            if (self.finding_len as usize) < FINDING_CAP {
                self.findings[self.finding_len as usize] = Finding {
                    target: id,
                    resolved: FINDING_PENDING,
                };
                self.finding_len += 1;
            }
            self.scan_found = self.scan_found.saturating_add(1);
            self.threats_found_total = self.threats_found_total.saturating_add(1);
            self.push_log(
                LogKind::Threat,
                LogText::new()
                    .push_str("检出 ")
                    .push_str(target.verdict.threat_name())
                    .push_str(" · ")
                    .push_str(target.path),
            );
        }
        if self.scan_pos as usize >= self.scan_len as usize {
            self.finish_scan();
        }
    }

    fn finish_scan(&mut self) {
        self.scan_state = ScanState::Done;
        self.scan_acc_ms = 0;
        self.last_scan_kind = Some(self.scan_kind);
        self.last_scan_completed = true;
        self.last_scan_files = self.scan_len;
        self.last_scan_found = self.scan_found;
        let len = self.scan_len as u32;
        let found = self.scan_found as u32;
        self.push_log(
            LogKind::Scan,
            LogText::new()
                .push_str(self.scan_kind.log_name())
                .push_str("完成 · 检查 ")
                .push_u32(len)
                .push_str(" 项 · 发现 ")
                .push_u32(found)
                .push_str(" 项"),
        );
    }

    /// 把第 `i` 条待处理检出移入隔离区。
    pub fn quarantine_finding(&mut self, i: usize) -> bool {
        if i >= self.finding_len as usize || i >= FINDING_CAP {
            return false;
        }
        if self.findings[i].resolved != FINDING_PENDING || (self.q_len as usize) >= QUARANTINE_CAP {
            return false;
        }
        self.findings[i].resolved = FINDING_QUARANTINED;
        let target = self.findings[i].target;
        self.q_seq = self.q_seq.saturating_add(1);
        let slot = self.q_len as usize;
        self.quarantine[slot] = QuarantineEntry {
            target,
            seq: self.q_seq,
        };
        self.q_len += 1;
        let path = TARGETS[target as usize % TARGET_COUNT].path;
        let threat = TARGETS[target as usize % TARGET_COUNT].verdict.threat_name();
        self.push_log(
            LogKind::Threat,
            LogText::new()
                .push_str("已隔离 ")
                .push_str(threat)
                .push_str(" · ")
                .push_str(path),
        );
        true
    }

    /// 忽略第 `i` 条检出，并加入本次会话的信任掩码（后续扫描不再检出）。
    pub fn ignore_finding(&mut self, i: usize) -> bool {
        if i >= self.finding_len as usize || i >= FINDING_CAP {
            return false;
        }
        if self.findings[i].resolved != FINDING_PENDING {
            return false;
        }
        self.findings[i].resolved = FINDING_IGNORED;
        let target = self.findings[i].target;
        if target < 16 {
            self.ignored_mask |= 1u16 << target;
        }
        let path = TARGETS[target as usize % TARGET_COUNT].path;
        self.push_log(
            LogKind::System,
            LogText::new()
                .push_str("已忽略并信任 · ")
                .push_str(path),
        );
        true
    }

    // ------------------------------------------------------------------
    // 隔离区
    // ------------------------------------------------------------------

    fn remove_quarantine_at(&mut self, i: usize) -> Option<QuarantineEntry> {
        if i >= self.q_len as usize {
            return None;
        }
        let entry = self.quarantine[i];
        let mut k = i;
        while k + 1 < self.q_len as usize {
            self.quarantine[k] = self.quarantine[k + 1];
            k += 1;
        }
        self.q_len -= 1;
        if (self.q_scroll as usize) >= self.q_len as usize && self.q_scroll > 0 {
            self.q_scroll = (self.q_len.saturating_sub(1)) as u16;
        }
        Some(entry)
    }

    fn mark_finding_after_quarantine(&mut self, target: u8, resolved: u8) {
        let mut i = 0usize;
        while i < self.finding_len as usize {
            if self.findings[i].target == target
                && self.findings[i].resolved == FINDING_QUARANTINED
            {
                self.findings[i].resolved = resolved;
            }
            i += 1;
        }
    }

    /// 从隔离区恢复文件并加入信任（后续扫描不再检出）。
    pub fn restore_quarantine(&mut self, i: usize) -> bool {
        let Some(entry) = self.remove_quarantine_at(i) else {
            return false;
        };
        if entry.target < 16 {
            self.ignored_mask |= 1u16 << entry.target;
        }
        self.mark_finding_after_quarantine(entry.target, FINDING_IGNORED);
        let path = TARGETS[entry.target as usize % TARGET_COUNT].path;
        self.push_log(
            LogKind::System,
            LogText::new()
                .push_str("已恢复并加入信任 · ")
                .push_str(path),
        );
        true
    }

    /// 彻底删除隔离区中的第 `i` 个文件。
    pub fn delete_quarantine(&mut self, i: usize) -> bool {
        let Some(entry) = self.remove_quarantine_at(i) else {
            return false;
        };
        self.mark_finding_after_quarantine(entry.target, FINDING_DELETED);
        let path = TARGETS[entry.target as usize % TARGET_COUNT].path;
        self.push_log(
            LogKind::Threat,
            LogText::new()
                .push_str("已彻底删除隔离文件 · ")
                .push_str(path),
        );
        true
    }

    /// 彻底删除隔离区全部文件。
    pub fn clear_quarantine(&mut self) -> bool {
        let n = self.q_len as usize;
        if n == 0 {
            return false;
        }
        let mut i = 0usize;
        while i < n {
            let target = self.quarantine[i].target;
            self.mark_finding_after_quarantine(target, FINDING_DELETED);
            i += 1;
        }
        self.q_len = 0;
        self.q_scroll = 0;
        self.push_log(
            LogKind::Threat,
            LogText::new()
                .push_str("已彻底删除隔离区全部 ")
                .push_u32(n as u32)
                .push_str(" 个文件"),
        );
        true
    }

    // ------------------------------------------------------------------
    // 特征库更新
    // ------------------------------------------------------------------

    /// 开始检查特征库更新（freshclam）。
    pub fn start_update(&mut self) -> bool {
        if self.update_state == UpdateState::Checking {
            return false;
        }
        self.update_state = UpdateState::Checking;
        self.update_acc_ms = 0;
        self.just_updated = false;
        self.push_log(
            LogKind::Update,
            LogText::new().push_str("正在检查特征库更新 · freshclam"),
        );
        true
    }

    // ------------------------------------------------------------------
    // 设置切换
    // ------------------------------------------------------------------

    pub fn toggle_setting(&mut self, id: u8) -> bool {
        let (on, name, kind) = match id {
            0 => {
                self.realtime_on = !self.realtime_on;
                (self.realtime_on, "实时防护", LogKind::System)
            }
            1 => {
                self.archive_on = !self.archive_on;
                (self.archive_on, "压缩包扫描", LogKind::System)
            }
            2 => {
                self.notify_on = !self.notify_on;
                (self.notify_on, "系统通知", LogKind::System)
            }
            3 => {
                self.auto_update = !self.auto_update;
                (self.auto_update, "自动更新特征库", LogKind::Update)
            }
            4 => {
                self.backup_on = !self.backup_on;
                (self.backup_on, "隔离前备份", LogKind::System)
            }
            5 => {
                self.daemon_on = !self.daemon_on;
                (self.daemon_on, "clamd 守护进程", LogKind::System)
            }
            _ => return false,
        };
        self.push_log(
            kind,
            LogText::new()
                .push_str(name)
                .push_str(if on { "已开启" } else { "已关闭" }),
        );
        true
    }

    pub fn set_heuristic(&mut self, level: u8) -> bool {
        let l = level.min(2);
        if self.heuristic == l {
            return false;
        }
        self.heuristic = l;
        let label = match l {
            0 => "低",
            2 => "高",
            _ => "平衡",
        };
        self.push_log(
            LogKind::System,
            LogText::new()
                .push_str("启发式等级已切换为 ")
                .push_str(label),
        );
        true
    }

    // ------------------------------------------------------------------
    // 时间推进 / 键盘 / 滚轮
    // ------------------------------------------------------------------

    /// 推进扫描与更新状态（桌面约每 80ms 调用一次）；返回是否产生状态变化。
    pub fn tick(&mut self, dt_ms: u32) -> bool {
        if dt_ms == 0 {
            return false;
        }
        self.session_ms = self.session_ms.saturating_add(dt_ms as u64);
        let mut changed = false;
        if self.scan_state == ScanState::Scanning {
            changed = true;
            let mut budget = self.scan_acc_ms as u32 + dt_ms.min(600);
            while budget >= SCAN_STEP_MS && self.scan_state == ScanState::Scanning {
                budget -= SCAN_STEP_MS;
                self.scan_acc_ms = 0;
                self.process_next_target();
            }
            if self.scan_state == ScanState::Scanning {
                self.scan_acc_ms = budget.min(SCAN_STEP_MS - 1) as u16;
            }
        }
        if self.update_state == UpdateState::Checking {
            changed = true;
            self.update_acc_ms = self.update_acc_ms.saturating_add(dt_ms.min(600));
            if self.update_acc_ms >= UPDATE_STEP_MS {
                self.update_acc_ms = 0;
                self.update_state = UpdateState::Idle;
                self.just_updated = true;
                self.daily_version = self.daily_version.saturating_add(1);
                self.main_version = self.main_version.saturating_add(1);
                self.bytecode_version = self.bytecode_version.saturating_add(1);
                let v = self.daily_version;
                self.push_log(
                    LogKind::Update,
                    LogText::new()
                        .push_str("特征库已更新至 daily.cvd ")
                        .push_u32(v),
                );
            }
        }
        changed
    }

    /// Esc：扫描中则停止扫描；其它情况不消费。
    pub fn key(&mut self, key: u8) -> bool {
        if key == 0x1B && self.scan_state == ScanState::Scanning {
            return self.stop_scan();
        }
        false
    }
}

/// `Security::control_rect` 的实现入口（布局与命中在 `ui.rs` 共享几何）。
impl Security {
    pub fn control_rect(&self, content: Rect, hit: Hit) -> Option<Rect> {
        ui::control_rect(self, content, hit)
    }
}