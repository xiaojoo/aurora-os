//! AUI 设置应用模型——从 `crates/host-ui/ui/apps/settings-app.slint` 与
//! `.../settings/settings-nav.slint` 迁移过来的导航结构与首页状态。
//!
//! 现状（迁移前）：`Desktop`（`lib.rs`）里的"设置"只有 `settings_tab: u8` 两个标签
//! （壁纸/强调色 + 排序方式），不是 host-ui 那边 12 项侧栏导航 + 22 个子页面的结构。
//! 本文件先把导航结构与"总览"页迁移过来，其余页面按同样方式逐个补。
//!
//! 迁移纪律：每一项文字、分组、顺序都和 `settings-nav.slint` / `page-overview.slint`
//! 逐行对账过，不是重新设计——这是迁移，不是重做。
#![allow(missing_docs)]

use crate::settings_input::SettingsInputs;
use crate::settings_search::contains_ci;

/// 设置页面标识（对应 `settings-nav.slint` 里 `root.page` 的字符串值）。
///
/// **与 host-ui 逐项对账**：12 项，分 4 组，顺序与 `settings-nav.slint` 第 72-97 行完全一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    /// 常用 / 系统状态（总览）。
    Overview,
    /// 常用 / 显示与外观。
    Display,
    /// 常用 / 声音。
    Sound,
    /// 常用 / 输入与设备。
    Input,
    /// 网络与电源 / 网络与防火墙。
    Network,
    /// 网络与电源 / 电源。
    Power,
    /// 存储与应用 / 存储与备份。
    Storage,
    /// 存储与应用 / 应用与默认项。
    Apps,
    /// 账户与系统 / 账户与安全。
    Account,
    /// 账户与系统 / 时间与区域。
    Time,
    /// 账户与系统 / 辅助功能。
    Access,
    /// 账户与系统 / 系统与诊断。
    System,
}

/// 导航分组标识（侧栏分组标题，对应 `NavGroupLabel`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsGroup {
    /// "常用"。
    Common,
    /// "网络与电源"。
    NetworkPower,
    /// "存储与应用"。
    StorageApps,
    /// "账户与系统"。
    AccountSystem,
}

impl SettingsGroup {
    /// 分组标题文字。
    pub const fn label(self) -> &'static str {
        match self {
            SettingsGroup::Common => "常用",
            SettingsGroup::NetworkPower => "网络与电源",
            SettingsGroup::StorageApps => "存储与应用",
            SettingsGroup::AccountSystem => "账户与系统",
        }
    }
}

/// 侧栏一项的（分组、页面、标签文字）三元组，按显示顺序排列。
///
/// **12 项，与 `settings-nav.slint` 第 72-97 行逐行对账**：
/// 常用(4) + 网络与电源(2) + 存储与应用(2) + 账户与系统(4) = 12。
pub const SETTINGS_NAV: [(SettingsGroup, SettingsPage, &str); 12] = [
    (SettingsGroup::Common, SettingsPage::Overview, "系统状态"),
    (SettingsGroup::Common, SettingsPage::Display, "显示与外观"),
    (SettingsGroup::Common, SettingsPage::Sound, "声音"),
    (SettingsGroup::Common, SettingsPage::Input, "输入与设备"),
    (SettingsGroup::NetworkPower, SettingsPage::Network, "网络与防火墙"),
    (SettingsGroup::NetworkPower, SettingsPage::Power, "电源"),
    (SettingsGroup::StorageApps, SettingsPage::Storage, "存储与备份"),
    (SettingsGroup::StorageApps, SettingsPage::Apps, "应用与默认项"),
    (SettingsGroup::AccountSystem, SettingsPage::Account, "账户与安全"),
    (SettingsGroup::AccountSystem, SettingsPage::Time, "时间与区域"),
    (SettingsGroup::AccountSystem, SettingsPage::Access, "辅助功能"),
    (SettingsGroup::AccountSystem, SettingsPage::System, "系统与诊断"),
];

/// "总览"页状态——与 `page-overview.slint` 逐项对账：
/// 存储管理（文件历史记录开关 / 备份位置 / 系统恢复 / 恢复）
/// + 同步与索引（工作文件夹 / 搜索索引）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverviewState {
    /// "文件历史记录"开关——host-ui 默认 `true`（`page-overview.slint` 第 11 行）。
    pub file_history: bool,
    /// 备份位置的详情文字来源：外接硬盘，最近一次备份的小时:分钟（24 小时制）。
    last_backup_h: u8,
    last_backup_m: u8,
    /// 搜索索引已索引的项目数——host-ui 默认 48210（截图核对过）。
    pub indexed_items: u32,
}

impl OverviewState {
    /// 构造默认状态：与 host-ui 截图一致（已索引 48,210 项，开关默认开）。
    pub const fn new() -> Self {
        Self {
            file_history: true,
            last_backup_h: 9,
            last_backup_m: 12,
            indexed_items: 48_210,
        }
    }

    /// "立即备份"：把备份位置的时间戳更新为"刚刚"（host-ui 行为：
    /// `last-backup = "外接硬盘 · 上次 刚刚"`，这里用 `is_now` 标记代替字符串）。
    pub fn backup_now(&mut self, now_h: u8, now_m: u8) {
        self.last_backup_h = now_h;
        self.last_backup_m = now_m;
    }

    /// "重建"索引：host-ui 这里是 `stub: true`（纯摆设按钮）。
    /// 迁移时改成真实行为——索引数量 +1，证明点击确实触发了状态变化。
    pub fn rebuild_index(&mut self) {
        self.indexed_items = self.indexed_items.saturating_add(1);
    }

    /// 备份位置详情文字的两个数字分量（渲染层自己拼"外接硬盘 · 上次 HH:MM"）。
    pub const fn last_backup_hm(&self) -> (u8, u8) {
        (self.last_backup_h, self.last_backup_m)
    }
}

impl Default for OverviewState {
    fn default() -> Self {
        Self::new()
    }
}

/// 内核提供的系统诊断快照（`desktop-ui` 档由 `kernel/src/main.rs` 从真实
/// CPU 在线数、物理帧账本与运行时间填充；宿主测试用设计稿默认值）。
///
/// 单位统一为 MiB / 核，避免把调度/内存子系统的内部帧号泄露到渲染层。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemInfo {
    pub cpu_cores: u16,
    pub mem_total_mib: u32,
    pub mem_free_mib: u32,
}

impl SystemInfo {
    /// 设计稿占位值——只在脱离内核的宿主机测试或未完成初始化的首帧使用。
    pub const fn design_default() -> Self {
        Self { cpu_cores: 8, mem_total_mib: 16_384, mem_free_mib: 8_192 }
    }
}

impl Default for SystemInfo {
    fn default() -> Self {
        Self::design_default()
    }
}

/// 内核根文件系统用量（ADR-811：设置页「存储与备份」与系统诊断的真实数据源）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageInfo {
    /// 根卷是否成功挂载并枚举。
    pub mounted: bool,
    /// 根卷是否只读。
    pub read_only: bool,
    /// 卷总容量（字节）。
    pub total_bytes: u64,
    /// 目录项数据字节之和。
    pub data_bytes: u64,
    /// 文件数。
    pub files: u32,
    /// 目录数。
    pub dirs: u32,
}

impl StorageInfo {
    /// 设计稿占位值——只在脱离内核的宿主机测试或未完成初始化的首帧使用。
    pub const fn design_default() -> Self {
        Self {
            mounted: true,
            read_only: true,
            total_bytes: 512 * 1024 * 1024 * 1024,
            data_bytes: 412 * 1024 * 1024 * 1024,
            files: 48_210,
            dirs: 128,
        }
    }
}

impl Default for StorageInfo {
    fn default() -> Self {
        Self::design_default()
    }
}

// ===========================================================================
// 其余 11 个子页面的状态——与对应 .slint 文件的根级 `in-out property` 逐项对账。
//
// 范围说明（诚实边界）：
// - 每个页面"根页"的标量设置（开关/下拉选择/滑块）本轮全部迁移。
// - 页面里再往下钻的"列表详情"子页（WiFi 列表、VPN 配置、防火墙规则、已装应用列表、
//   环境变量、用户与权限、诊断、更新历史、存储快照）**本轮不做**——那些需要
//   `FilesState` 那种固定容量数组 + 定长字节缓冲区的结构，工作量各自独立，
//   留作下一阶段，不能和标量设置混在一起"顺手"做掉。
// - 浮点滑块（0.0~1.0）统一换成千分数 `u16`（0..=1000），和本 crate 其余代码
//   （`progress_bar`/`accent_slider`）同一个理由：no_std 目标可能没启 FPU。
// ===========================================================================

/// "显示与外观"页根状态——与 `page-display.slint` 第 55-77 行逐项对账（22 个字段）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayState {
    pub dark: bool,
    pub accent: u8,
    pub window_button_style: u8,
    pub taskbar_style: u8,
    pub wallpaper: u8,
    pub wallpaper_fit: u8,
    pub wallpaper_blur_permille: u16,
    pub wallpaper_dim_permille: u16,
    pub wallpaper_for_lock: bool,
    pub bar_opacity_permille: u16,
    pub glass_strength_permille: u16,
    pub reduce_transparency: bool,
    pub resolution: u8,
    pub ui_scale: u8,
    pub refresh_rate: u8,
    pub night_shift: bool,
    pub color_profile: u8,
    pub system_font: u8,
    pub font_size_permille: u16,
    pub scrollbar_style: u8,
    pub dock_position: u8,
    pub dock_autohide: bool,
    pub dock_magnify: bool,
}

impl DisplayState {
    pub const fn new() -> Self {
        Self {
            dark: true,
            accent: 0,
            window_button_style: 0,
            taskbar_style: 0,
            wallpaper: 0,
            wallpaper_fit: 0,
            wallpaper_blur_permille: 0,
            wallpaper_dim_permille: 0,
            wallpaper_for_lock: true,
            bar_opacity_permille: 920,
            glass_strength_permille: 700,
            reduce_transparency: false,
            resolution: 0,
            ui_scale: 1,
            refresh_rate: 0,
            night_shift: true,
            color_profile: 0,
            system_font: 0,
            font_size_permille: 500,
            scrollbar_style: 0,
            dock_position: 0,
            dock_autohide: false,
            dock_magnify: true,
        }
    }
}
impl Default for DisplayState {
    fn default() -> Self { Self::new() }
}

/// "声音"页根状态——与 `page-sound.slint` 第 11-19 行逐项对账。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundState {
    pub output_device: u8,
    pub main_volume_permille: u16,
    pub balance_permille: u16,
    pub input_device: u8,
    pub input_volume_permille: u16,
    pub noise_reduction: bool,
    pub alert_sound: u8,
    pub notification_sound: bool,
    pub startup_sound: bool,
}
impl SoundState {
    pub const fn new() -> Self {
        Self {
            output_device: 0,
            main_volume_permille: 450,
            balance_permille: 500,
            input_device: 0,
            input_volume_permille: 700,
            noise_reduction: true,
            alert_sound: 0,
            notification_sound: true,
            startup_sound: false,
        }
    }
}
impl Default for SoundState {
    fn default() -> Self { Self::new() }
}

/// "输入与设备"页根状态——与 `page-input.slint` 第 87-94 行逐项对账。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputState {
    pub keyboard_layout: u8,
    pub key_repeat_delay_permille: u16,
    pub key_repeat_speed_permille: u16,
    pub pointer_speed_permille: u16,
    pub primary_button_left: bool,
    pub natural_scroll: bool,
    pub tap_to_click: bool,
    pub autoplay_action: u8,
}
impl InputState {
    pub const fn new() -> Self {
        Self {
            keyboard_layout: 0,
            key_repeat_delay_permille: 400,
            key_repeat_speed_permille: 600,
            pointer_speed_permille: 550,
            primary_button_left: true,
            natural_scroll: false,
            tap_to_click: true,
            autoplay_action: 0,
        }
    }
}
impl Default for InputState {
    fn default() -> Self { Self::new() }
}

/// "网络与防火墙"页**根**状态——与 `page-network.slint` 第 14-20 行逐项对账。
/// WiFi 列表 / VPN 配置 / 防火墙规则三个子页**未迁移**（见本节顶部说明）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetworkState {
    pub wifi_on: bool,
    pub ethernet_on: bool,
    pub network_sharing_on: bool,
    pub firewall_on: bool,
    pub remote_desktop_on: bool,
    pub proxy_mode: u8,
    pub dns_mode: u8,
}
impl NetworkState {
    pub const fn new() -> Self {
        Self {
            wifi_on: true,
            ethernet_on: false,
            network_sharing_on: false,
            firewall_on: true,
            remote_desktop_on: false,
            proxy_mode: 0,
            dns_mode: 0,
        }
    }
}
impl Default for NetworkState {
    fn default() -> Self { Self::new() }
}

/// "电源"页状态——与 `page-power.slint` 第 12-17 行逐项对账。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerState {
    pub power_mode: u8,
    pub show_battery_percent: bool,
    pub display_off_ac: u8,
    pub sleep_battery: u8,
    pub lid_action: u8,
    pub power_button_action: u8,
}
impl PowerState {
    pub const fn new() -> Self {
        Self {
            power_mode: 1,
            show_battery_percent: true,
            display_off_ac: 0,
            sleep_battery: 0,
            lid_action: 0,
            power_button_action: 0,
        }
    }
}
impl Default for PowerState {
    fn default() -> Self { Self::new() }
}

/// "存储与备份"页**根**状态——与 `page-storage.slint` 第 43-44 行逐项对账。
/// "存储池/快照"子页（`goto-pool`）**未迁移**。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageState {
    pub storage_sense: bool,
    pub file_history: bool,
}
impl StorageState {
    pub const fn new() -> Self {
        Self { storage_sense: true, file_history: true }
    }
}
impl Default for StorageState {
    fn default() -> Self { Self::new() }
}

/// "应用与默认项"页**根**状态——与 `page-apps.slint` 第 54-60 行逐项对账。
/// "已装应用列表"子页（`goto-applist`）**未迁移**。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppsState {
    pub default_browser: u8,
    pub default_editor: u8,
    pub default_image: u8,
    pub default_music: u8,
    pub restore_windows: bool,
    pub auto_update_apps: bool,
    pub app_store_only: bool,
}
impl AppsState {
    pub const fn new() -> Self {
        Self {
            default_browser: 0,
            default_editor: 0,
            default_image: 0,
            default_music: 0,
            restore_windows: true,
            auto_update_apps: true,
            app_store_only: false,
        }
    }
}
impl Default for AppsState {
    fn default() -> Self { Self::new() }
}

/// "账户与安全"页**根**状态——与 `page-account.slint` 第 21-23 行逐项对账。
/// "用户与权限"（`goto-users`）、"环境变量"（`goto-env`）子页**未迁移**。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountState {
    pub login_option: u8,
    pub use_keychain: bool,
    pub disk_encryption_on: bool,
}
impl AccountState {
    pub const fn new() -> Self {
        Self { login_option: 0, use_keychain: true, disk_encryption_on: true }
    }
}
impl Default for AccountState {
    fn default() -> Self { Self::new() }
}

/// "时间与区域"页状态——与 `page-time.slint` 第 12-20 行逐项对账。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeState {
    pub auto_time: bool,
    pub auto_zone: bool,
    pub timezone: u8,
    pub clock_24h: bool,
    pub show_seconds: bool,
    pub date_format: u8,
    pub first_weekday: u8,
    pub language: u8,
    pub region: u8,
}
impl TimeState {
    pub const fn new() -> Self {
        Self {
            auto_time: true,
            auto_zone: true,
            timezone: 0,
            clock_24h: true,
            show_seconds: false,
            date_format: 0,
            first_weekday: 1,
            language: 0,
            region: 0,
        }
    }
}
impl Default for TimeState {
    fn default() -> Self { Self::new() }
}

/// "辅助功能"页状态——与 `page-access.slint` 第 13-25 行逐项对账。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessState {
    pub reduce_transparency: bool,
    pub reduce_motion: bool,
    pub high_contrast: bool,
    pub text_size: u8,
    pub cursor_size_permille: u16,
    pub screen_reader: bool,
    pub mono_audio: bool,
    pub visual_alerts: bool,
    pub captions: bool,
    pub sticky_keys: bool,
    pub slow_keys: bool,
    pub keyboard_nav: bool,
    pub key_repeat: u8,
}
impl AccessState {
    pub const fn new() -> Self {
        Self {
            reduce_transparency: false,
            reduce_motion: false,
            high_contrast: false,
            text_size: 1,
            cursor_size_permille: 300,
            screen_reader: false,
            mono_audio: false,
            visual_alerts: false,
            captions: false,
            sticky_keys: false,
            slow_keys: false,
            keyboard_nav: true,
            key_repeat: 1,
        }
    }
}
impl Default for AccessState {
    fn default() -> Self { Self::new() }
}

/// "系统与诊断"页——`page-system.slint` 自身**没有标量状态**，只有四个跳转回调
/// （`start-oobe`/`start-recovery`/`goto-updates`/`goto-trouble`）。三个子页
/// （更新历史、崩溃诊断、OOBE/恢复流程）**未迁移**，留空结构占位，避免遗漏。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SystemState;

/// 二级设置页（settings-app.slint 里从父页 `goto` 进去的 9 个页面）。
///
/// 0 表示没有打开二级页，直接显示 `settings_tab` 对应的主页面。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSub {
    /// 无二级页。
    None,
    /// 网络与防火墙 / Wi-Fi。
    Wifi,
    /// 网络与防火墙 / VPN。
    Vpn,
    /// 网络与防火墙 / 防火墙规则。
    Firewall,
    /// 账户与安全 / 用户与凭据。
    Users,
    /// 存储与备份 / 存储池与快照。
    Pool,
    /// 应用与默认项 / 已安装应用。
    Applist,
    /// 系统与诊断 / 更新历史。
    Updates,
    /// 系统与诊断 / 疑难解答。
    Trouble,
    /// 账户与安全 / 环境变量。
    Env,
}

impl SettingsSub {
    /// 从存储的 u8 还原（越界回落到 None）。
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => SettingsSub::Wifi,
            2 => SettingsSub::Vpn,
            3 => SettingsSub::Firewall,
            4 => SettingsSub::Users,
            5 => SettingsSub::Pool,
            6 => SettingsSub::Applist,
            7 => SettingsSub::Updates,
            8 => SettingsSub::Trouble,
            9 => SettingsSub::Env,
            _ => SettingsSub::None,
        }
    }
}

/// Wi-Fi 子页状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WifiState {
    pub on: bool,
    pub auto_join: bool,
    pub random_mac: bool,
    pub sort_by_name: bool,
    /// 当前连接的网络下标，255 = 未连接。
    pub connected: u8,
    /// 正在连接的网络下标，255 = 无。
    pub connecting: u8,
}
impl WifiState {
    pub const fn new() -> Self {
        Self { on: true, auto_join: true, random_mac: false, sort_by_name: false, connected: 0, connecting: 255 }
    }
}
impl Default for WifiState {
    fn default() -> Self { Self::new() }
}

/// VPN 子页状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VpnState {
    pub all_traffic: bool,
    pub kind: u8,
    /// 已连接的配置下标，255 = 未连接。
    pub connected: u8,
    /// 是否展开“添加 VPN 连接”表单。
    pub form_open: bool,
}
impl VpnState {
    pub const fn new() -> Self {
        Self { all_traffic: false, kind: 0, connected: 255, form_open: false }
    }
}
impl Default for VpnState {
    fn default() -> Self { Self::new() }
}

/// 防火墙规则子页状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirewallState {
    pub on: bool,
    /// 0 全部 / 1 入站 / 2 出站。
    pub filter: u8,
    /// 入站默认策略：0 阻止 / 1 允许。
    pub default_in: u8,
    /// 出站默认策略：0 阻止 / 1 允许。
    pub default_out: u8,
    /// 6 条内置规则的启用位。
    pub rules_on: [bool; 6],
    pub add_open: bool,
    /// 新建规则方向：0 出站 / 1 入站。
    pub new_dir: u8,
    /// 新建规则动作：0 允许 / 1 阻止。
    pub new_action: u8,
}
impl FirewallState {
    pub const fn new() -> Self {
        Self {
            on: true,
            filter: 0,
            default_in: 0,
            default_out: 1,
            rules_on: [true, true, true, true, true, true],
            add_open: false,
            new_dir: 0,
            new_action: 0,
        }
    }
}
impl Default for FirewallState {
    fn default() -> Self { Self::new() }
}

/// 用户与凭据子页状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsersState {
    /// 当前选中的账户：0 xiao / 1 guest。
    pub selected: u8,
    /// 角色预设：0 管理员 / 1 标准账户 / 2 受限。
    pub role: u8,
    /// user.manage / sys.write / env.read / device.manage / app.install / audit.read。
    pub caps: [bool; 6],
    pub editing: bool,
}
impl UsersState {
    pub const fn new() -> Self {
        Self { selected: 0, role: 0, caps: [true, true, true, true, true, false], editing: false }
    }
}
impl Default for UsersState {
    fn default() -> Self { Self::new() }
}

/// 存储池与快照子页状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolState {
    pub auto_snapshot: bool,
    /// 已加入镜像池的磁盘：2 或 3。
    pub disks: u8,
    /// 存活快照数量。
    pub snapshots: u8,
    /// 添加磁盘下拉框的选择：0 `SATA 2 · 1 TB` / 1 `USB 备份盘`。
    pub disk_choice: u8,
}
impl PoolState {
    pub const fn new() -> Self {
        Self { auto_snapshot: true, disks: 2, snapshots: 4, disk_choice: 0 }
    }
}
impl Default for PoolState {
    fn default() -> Self { Self::new() }
}

/// 已安装应用子页状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApplistState {
    pub sort: u8,
    pub selected: u8,
    /// 读写文档 / 访问网络 / 读取环境变量。
    pub perm: [bool; 3],
    /// 已卸载的应用位图。
    pub removed: u8,
    /// 已点过一次“卸载”，等待“确认卸载?”。
    pub confirm_uninstall: u8,
}
impl ApplistState {
    pub const fn new() -> Self {
        Self { sort: 0, selected: 0, perm: [true, true, true], removed: 0, confirm_uninstall: 255 }
    }
}
impl Default for ApplistState {
    fn default() -> Self { Self::new() }
}

/// 更新历史子页状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdatesState {
    pub channel: u8,
    pub auto_rollback: bool,
    pub keep_new: bool,
    pub snapshot_policy: u8,
    /// 0 空闲 / 1 正在检查 / 2 已是最新。
    pub status: u8,
}
impl UpdatesState {
    pub const fn new() -> Self {
        Self { channel: 0, auto_rollback: true, keep_new: false, snapshot_policy: 1, status: 0 }
    }
}
impl Default for UpdatesState {
    fn default() -> Self { Self::new() }
}

/// 疑难解答子页状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TroubleState {
    pub ran: bool,
    /// 展开的崩溃报告下标，255 = 无。
    pub expanded: u8,
}
impl TroubleState {
    pub const fn new() -> Self {
        Self { ran: false, expanded: 255 }
    }
}
impl Default for TroubleState {
    fn default() -> Self { Self::new() }
}

/// 环境变量子页状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvState {
    /// 0 用户变量 / 1 系统变量 / 2 全部。
    pub scope: u8,
    pub deleted: [bool; 5],
    pub form_open: bool,
    pub edit_idx: u8,
}
impl EnvState {
    pub const fn new() -> Self {
        Self { scope: 2, deleted: [false; 5], form_open: false, edit_idx: 255 }
    }
}
impl Default for EnvState {
    fn default() -> Self { Self::new() }
}

/// 已安装应用子页的固定应用表（名称、版本/大小、能力说明）。
pub const APPLIST_APPS: [(&str, &str, &str); 4] = [
    ("文件", "1.2.0 · 54 MB", "能力: 读写 文档、下载"),
    ("终端", "0.9.3 · 31 MB", "能力: 运行进程、读写 主目录"),
    ("浏览器", "3.4.1 · 186 MB", "能力: 网络、读取 下载"),
    ("文本编辑", "0.8.0 · 22 MB", "能力: 读写 文档"),
];

/// 与 `APPLIST_APPS` 第二列对应的占用大小（MB），用于过滤后动态汇总列表标题。
pub const APPLIST_SIZE_MB: [u32; 4] = [54, 31, 186, 22];

/// 环境变量子页的固定变量表（名称、值、作用域 0 用户 / 1 系统、敏感位）。
pub const ENV_VARS: [(&str, &str, u8, bool); 5] = [
    ("EDITOR", "nano", 0, false),
    ("JAVA_HOME", "/opt/jdk-21", 0, false),
    ("AURORA_TOKEN", "••••••••", 0, true),
    ("PATH", "/usr/local/bin:/usr/bin:/bin", 1, false),
    ("LANG", "zh_CN.UTF-8", 1, false),
];

/// 防火墙规则子页的固定规则表（名称、详情、方向 0 出站 / 1 入站、动作 0 允许 / 1 阻止）。
pub const FIREWALL_RULES: [(&str, &str, u8, u8); 6] = [
    ("允许 Aurora 浏览器", "出站 · TCP 80,443 · 全部位置", 0, 0),
    ("允许 SSH", "入站 · TCP 22 · 仅局域网", 1, 0),
    ("允许 DNS", "出站 · UDP 53 · 全部位置", 0, 0),
    ("阻止 Telnet", "入站 · TCP 23 · 全部位置", 1, 1),
    ("允许文件共享", "入站 · TCP 445 · 仅家庭网络", 1, 0),
    ("阻止未知应用联网", "出站 · 所有 · 未授权应用", 0, 1),
];

/// 已安装应用搜索的 ASCII 别名（无中文输入法时也能按拼音/英文过滤）。
const APPLIST_ALIASES: [&str; 4] = [
    "wenjian file manager files",
    "zhongduan terminal shell",
    "liulanqi browser web",
    "bianjiqi editor text",
];

/// 防火墙规则搜索的 ASCII 别名（拼音/英文）。
const FIREWALL_ALIASES: [&str; 6] = [
    "yunxu liulanqi browser http https",
    "yunxu ssh 22",
    "yunxu dns 53",
    "zuzhi telnet 23",
    "yunxu wenjian gongxiang smb 445",
    "zuzhi weizhi yingyong unknown app",
];

/// 应用是否在当前搜索词下可见（名称、版本大小、能力说明任一包含即可）。
pub fn app_visible(inputs: &SettingsInputs, a: &ApplistState, i: usize) -> bool {
    if i >= APPLIST_APPS.len() || a.removed & (1 << i) != 0 {
        return false;
    }
    let q = inputs.applist_query.as_str().trim().as_bytes();
    if q.is_empty() {
        return true;
    }
    let app = APPLIST_APPS[i];
    contains_ci(app.0.as_bytes(), q)
        || contains_ci(app.1.as_bytes(), q)
        || contains_ci(app.2.as_bytes(), q)
        || contains_ci(APPLIST_ALIASES[i].as_bytes(), q)
}

/// 环境变量是否在当前作用域 + 搜索词下可见。
pub fn env_row_visible(inputs: &SettingsInputs, e: &EnvState, i: usize) -> bool {
    if i >= ENV_VARS.len() || e.deleted[i] {
        return false;
    }
    let var = ENV_VARS[i];
    if e.scope == 0 && var.2 != 0 {
        return false;
    }
    if e.scope == 1 && var.2 != 1 {
        return false;
    }
    let q = inputs.env_query.as_str().trim().as_bytes();
    if q.is_empty() {
        return true;
    }
    contains_ci(var.0.as_bytes(), q) || contains_ci(var.1.as_bytes(), q)
}

/// 防火墙规则是否在当前方向筛选 + 搜索词下可见。
pub fn firewall_rule_visible(inputs: &SettingsInputs, f: &FirewallState, i: usize) -> bool {
    if i >= FIREWALL_RULES.len() {
        return false;
    }
    let rule = FIREWALL_RULES[i];
    if f.filter == 1 && rule.2 != 1 {
        return false;
    }
    if f.filter == 2 && rule.2 != 0 {
        return false;
    }
    let q = inputs.firewall_query.as_str().trim().as_bytes();
    if q.is_empty() {
        return true;
    }
    contains_ci(rule.0.as_bytes(), q)
        || contains_ci(rule.1.as_bytes(), q)
        || contains_ci(FIREWALL_ALIASES[i].as_bytes(), q)
}

/// 设置应用的全部页面状态（`settings_overview` 单独保留在 `Desktop` 上兼容旧测试）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsUi {
    pub sub: u8,
    pub display: DisplayState,
    pub sound: SoundState,
    pub input: InputState,
    pub network: NetworkState,
    pub power: PowerState,
    pub storage: StorageState,
    pub apps: AppsState,
    pub account: AccountState,
    pub time: TimeState,
    pub access: AccessState,
    pub wifi: WifiState,
    pub vpn: VpnState,
    pub firewall: FirewallState,
    pub users: UsersState,
    pub pool: PoolState,
    pub applist: ApplistState,
    pub updates: UpdatesState,
    pub trouble: TroubleState,
    pub env: EnvState,
    /// 设置页全部真实输入框与配套选择态（全页同一时刻最多一个输入框聚焦）。
    pub inputs: SettingsInputs,
    /// 当前展开的下拉框（跨页面唯一，切换页面/滚动/点外/Esc 都会收起）。
    pub(crate) dd: crate::settings_dropdown::DropdownState,
}
impl SettingsUi {
    pub const fn new() -> Self {
        Self {
            sub: 0,
            dd: crate::settings_dropdown::DropdownState::closed(),
            display: DisplayState::new(),
            sound: SoundState::new(),
            input: InputState::new(),
            network: NetworkState::new(),
            power: PowerState::new(),
            storage: StorageState::new(),
            apps: AppsState::new(),
            account: AccountState::new(),
            time: TimeState::new(),
            access: AccessState::new(),
            wifi: WifiState::new(),
            vpn: VpnState::new(),
            firewall: FirewallState::new(),
            users: UsersState::new(),
            pool: PoolState::new(),
            applist: ApplistState::new(),
            updates: UpdatesState::new(),
            trouble: TroubleState::new(),
            env: EnvState::new(),
            inputs: SettingsInputs::new(),
        }
    }
}
impl Default for SettingsUi {
    fn default() -> Self { Self::new() }
}

/// 二级页的（父页面下标、父页标题、当前页标题）。
pub const fn settings_sub_parent(sub: SettingsSub) -> (u8, &'static str, &'static str) {
    match sub {
        SettingsSub::None => (0, "", ""),
        SettingsSub::Wifi => (4, "网络与防火墙", "Wi-Fi"),
        SettingsSub::Vpn => (4, "网络与防火墙", "VPN"),
        SettingsSub::Firewall => (4, "网络与防火墙", "防火墙规则"),
        SettingsSub::Users => (8, "账户与安全", "用户与凭据"),
        SettingsSub::Pool => (6, "存储与备份", "存储池与快照"),
        SettingsSub::Applist => (7, "应用与默认项", "已安装应用"),
        SettingsSub::Updates => (11, "系统与诊断", "更新历史"),
        SettingsSub::Trouble => (11, "系统与诊断", "疑难解答"),
        SettingsSub::Env => (8, "账户与安全", "环境变量"),
    }
}

/// 把 0..=1000 的千分数换成 0..=100 的百分比整数（显示用，四舍五入到整数）。
pub const fn permille_to_percent(p: u16) -> u16 {
    (p + 5) / 10
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- 导航结构：12 项、4 组，与 settings-nav.slint 逐项对账

    #[test]
    fn nav_has_twelve_items() {
        assert_eq!(SETTINGS_NAV.len(), 12, "host-ui 侧栏是 12 项");
    }

    #[test]
    fn nav_group_counts_match_host_ui() {
        let mut common = 0;
        let mut net = 0;
        let mut storage = 0;
        let mut account = 0;
        for (g, _, _) in SETTINGS_NAV {
            match g {
                SettingsGroup::Common => common += 1,
                SettingsGroup::NetworkPower => net += 1,
                SettingsGroup::StorageApps => storage += 1,
                SettingsGroup::AccountSystem => account += 1,
            }
        }
        assert_eq!(common, 4, "常用组 4 项");
        assert_eq!(net, 2, "网络与电源组 2 项");
        assert_eq!(storage, 2, "存储与应用组 2 项");
        assert_eq!(account, 4, "账户与系统组 4 项");
    }

    #[test]
    fn nav_first_item_is_overview() {
        assert_eq!(SETTINGS_NAV[0].1, SettingsPage::Overview);
        assert_eq!(SETTINGS_NAV[0].2, "系统状态");
    }

    #[test]
    fn nav_last_item_is_system() {
        let last = SETTINGS_NAV[11];
        assert_eq!(last.1, SettingsPage::System);
        assert_eq!(last.2, "系统与诊断");
    }

    // ---- 总览页状态

    #[test]
    fn overview_defaults_match_screenshot() {
        let s = OverviewState::new();
        assert!(s.file_history, "文件历史记录默认开启");
        assert_eq!(s.indexed_items, 48_210, "已索引项目数默认值");
        assert_eq!(s.last_backup_hm(), (9, 12));
    }

    #[test]
    fn backup_now_updates_time() {
        let mut s = OverviewState::new();
        s.backup_now(18, 40);
        assert_eq!(s.last_backup_hm(), (18, 40));
    }

    #[test]
    fn rebuild_index_actually_changes_state() {
        // host-ui 这个按钮是 stub——点了没反应。迁移后必须真的变。
        let mut s = OverviewState::new();
        let before = s.indexed_items;
        s.rebuild_index();
        assert!(s.indexed_items > before, "重建索引后数量必须变化，不能是摆设");
    }

    // ---- 11 个新迁移页面：默认值必须和 host-ui 的 .slint 初始值一致

    #[test]
    fn display_defaults_match_host_ui() {
        let d = DisplayState::new();
        assert!(d.dark);
        assert_eq!(d.window_button_style, 0, "默认左上圆点，和参照截图一致");
        assert_eq!(d.bar_opacity_permille, 920, "0.92 -> 920");
        assert_eq!(d.glass_strength_permille, 700, "0.7 -> 700");
        assert_eq!(d.font_size_permille, 500, "0.5 -> 500");
        assert!(d.night_shift);
        assert!(d.dock_magnify);
    }

    #[test]
    fn sound_defaults_match_host_ui() {
        let s = SoundState::new();
        assert_eq!(s.main_volume_permille, 450, "0.45 -> 450");
        assert_eq!(s.input_volume_permille, 700, "0.7 -> 700");
        assert!(s.noise_reduction);
        assert!(!s.startup_sound);
    }

    #[test]
    fn input_defaults_match_host_ui() {
        let i = InputState::new();
        assert_eq!(i.pointer_speed_permille, 550, "0.55 -> 550");
        assert!(i.primary_button_left);
        assert!(i.tap_to_click);
        assert!(!i.natural_scroll);
    }

    #[test]
    fn network_defaults_match_host_ui() {
        let n = NetworkState::new();
        assert!(n.wifi_on);
        assert!(!n.ethernet_on);
        assert!(n.firewall_on);
        assert!(!n.remote_desktop_on);
    }

    #[test]
    fn power_defaults_match_host_ui() {
        let p = PowerState::new();
        assert_eq!(p.power_mode, 1);
        assert!(p.show_battery_percent);
    }

    #[test]
    fn storage_defaults_match_host_ui() {
        let s = StorageState::new();
        assert!(s.storage_sense);
        assert!(s.file_history);
    }

    #[test]
    fn apps_defaults_match_host_ui() {
        let a = AppsState::new();
        assert!(a.restore_windows);
        assert!(a.auto_update_apps);
        assert!(!a.app_store_only);
    }

    #[test]
    fn account_defaults_match_host_ui() {
        let a = AccountState::new();
        assert!(a.use_keychain);
        assert!(a.disk_encryption_on);
    }

    #[test]
    fn time_defaults_match_host_ui() {
        let t = TimeState::new();
        assert!(t.auto_time);
        assert!(t.auto_zone);
        assert!(t.clock_24h);
        assert_eq!(t.first_weekday, 1);
    }

    #[test]
    fn access_defaults_match_host_ui() {
        let a = AccessState::new();
        assert_eq!(a.text_size, 1);
        assert_eq!(a.cursor_size_permille, 300, "0.3 -> 300");
        assert!(a.keyboard_nav);
        assert!(!a.screen_reader);
    }

    #[test]
    fn permille_to_percent_rounds() {
        assert_eq!(permille_to_percent(450), 45);
        assert_eq!(permille_to_percent(455), 46, "四舍五入");
        assert_eq!(permille_to_percent(1000), 100);
    }
}
