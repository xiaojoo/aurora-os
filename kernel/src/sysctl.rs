//! 内核设置配置服务（sysctl）——设置页每一项可持久配置的内核侧接口。
//!
//! ## 边界与形状
//!
//! - **零堆、零锁、零 unsafe**：每个设置项是一枚独立原子量，读/写单字段不会撕裂；
//!   不提供跨字段事务（桌面事件循环是单写者，其他内核消费者按需读取）。
//! - **内核接口不依赖 UI 类型**：`DisplaySettings` / `SoundSettings` / ... 是本模块
//!   的强类型快照；只有 `apply_ui_snapshot` 在 `desktop-ui` 特性下做 UI→内核映射。
//! - **写入先整组校验再落盘**：越界（千分比 >1000、选项下标超界、位图多余位）返回
//!   `SettingError` 且不修改已有值。
//! - **诚实边界**：`SoundSettings` 等已提供内核控制面，但 HDA 波形/混音器尚未落地
//!   （ADR-163 A-3/A-4 未做），因此「写入成功」只表示内核配置已生效，不冒充可听输出。
//!   真正接入运行期消费者的组：`input`（鼠标驱动缩放/主按键、桌面滚轮方向）与
//!   `display`（桌面渲染器直接读取 UI 状态；本模块保留同源配置供其他内核模块查询）。

use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU8, Ordering};

macro_rules! config_field {
    (bool, $name:ident, $default:expr) => {
        static $name: AtomicBool = AtomicBool::new($default);
    };
    (u8, $name:ident, $default:expr) => {
        static $name: AtomicU8 = AtomicU8::new($default);
    };
    (u16, $name:ident, $default:expr) => {
        static $name: AtomicU16 = AtomicU16::new($default);
    };
    (u32, $name:ident, $default:expr) => {
        static $name: AtomicU32 = AtomicU32::new($default);
    };
}

/// 生成一组「公开 Copy 快照 + 零锁原子存储 + 只读快照函数」。
macro_rules! config_group {
    ($module:ident, $ty:ident, $get:ident, { $( $ft:tt $field:ident = $def:expr ),* $(,)? }) => {
        /// 内核配置快照（值类型，字段单位与设置页千分比/下标一致）。
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $ty {
            $( pub $field: $ft, )*
        }
        impl Default for $ty {
            fn default() -> Self {
                Self { $( $field: $def, )* }
            }
        }
        #[allow(non_upper_case_globals)]
        mod $module {
            use super::*;
            $( config_field!($ft, $field, $def); )*
            pub(super) fn get() -> $ty {
                $ty { $( $field: $field.load(Ordering::Relaxed).into(), )* }
            }
            pub(super) fn set(v: &$ty) {
                $( $field.store(v.$field.into(), Ordering::Relaxed); )*
            }
        }
        /// 读取当前内核配置快照。
        pub fn $get() -> $ty {
            $module::get()
        }
    };
}

/// 设置写入错误：携带越界字段名，不吞错、不静默夹取。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingError(pub &'static str);

config_group!(display_atoms, DisplaySettings, display, {
    bool dark = true,
    u8 accent = 0,
    u8 window_button_style = 0,
    u8 taskbar_style = 0,
    u8 wallpaper = 0,
    u8 wallpaper_fit = 0,
    u16 wallpaper_blur_permille = 0,
    u16 wallpaper_dim_permille = 0,
    bool wallpaper_for_lock = true,
    u16 bar_opacity_permille = 920,
    u16 glass_strength_permille = 700,
    bool reduce_transparency = false,
    u8 resolution = 0,
    u8 ui_scale = 1,
    u8 refresh_rate = 0,
    bool night_shift = true,
    u8 color_profile = 0,
    u8 system_font = 0,
    u16 font_size_permille = 500,
    u8 scrollbar_style = 0,
    u8 dock_position = 0,
    bool dock_autohide = false,
    bool dock_magnify = true,
});

config_group!(sound_atoms, SoundSettings, sound, {
    u8 output_device = 0,
    u16 main_volume_permille = 450,
    u16 balance_permille = 500,
    u8 input_device = 0,
    u16 input_volume_permille = 700,
    bool noise_reduction = true,
    u8 alert_sound = 0,
    bool notification_sound = true,
    bool startup_sound = false,
});

config_group!(input_atoms, InputSettings, input, {
    u8 keyboard_layout = 0,
    u16 key_repeat_delay_permille = 400,
    u16 key_repeat_speed_permille = 600,
    u16 pointer_speed_permille = 550,
    bool primary_button_left = true,
    bool natural_scroll = false,
    bool tap_to_click = true,
    u8 autoplay_action = 0,
});

config_group!(network_atoms, NetworkSettings, network, {
    bool wifi_on = true,
    bool ethernet_on = false,
    bool network_sharing_on = false,
    bool firewall_on = true,
    bool remote_desktop_on = false,
    u8 proxy_mode = 0,
    u8 dns_mode = 0,
});

config_group!(wifi_atoms, WifiSettings, wifi, {
    bool on = true,
    bool auto_join = true,
    bool random_mac = false,
    bool sort_by_name = false,
    u8 connected = 0,
});

config_group!(vpn_atoms, VpnSettings, vpn, {
    bool all_traffic = false,
    u8 connected = 255,
});

config_group!(firewall_atoms, FirewallSettings, firewall, {
    bool on = true,
    u8 filter = 0,
    u8 default_in = 0,
    u8 default_out = 1,
    u8 rules_on = 0b0011_1111,
});

config_group!(power_atoms, PowerSettings, power, {
    u8 power_mode = 1,
    bool show_battery_percent = true,
    u8 display_off_ac = 0,
    u8 sleep_battery = 0,
    u8 lid_action = 0,
    u8 power_button_action = 0,
});

config_group!(storage_atoms, StorageSettings, storage, {
    bool storage_sense = true,
    bool file_history = true,
});

config_group!(overview_atoms, OverviewSettings, overview, {
    bool file_history = true,
    u32 indexed_items = 48_210,
    u16 last_backup_minutes = 552,
});

config_group!(apps_atoms, AppsSettings, apps, {
    u8 default_browser = 0,
    u8 default_editor = 0,
    u8 default_image = 0,
    u8 default_music = 0,
    bool restore_windows = true,
    bool auto_update_apps = true,
    bool app_store_only = false,
});

config_group!(applist_atoms, ApplistSettings, applist, {
    u8 sort = 0,
    u8 perm_bits = 0b111,
    u8 removed = 0,
});

config_group!(account_atoms, AccountSettings, account, {
    u8 login_option = 0,
    bool use_keychain = true,
    bool disk_encryption_on = true,
});

config_group!(users_atoms, UsersSettings, users, {
    u8 selected = 0,
    u8 role = 0,
    u8 caps_bits = 0b01_1111,
});

config_group!(pool_atoms, PoolSettings, pool, {
    bool auto_snapshot = true,
    u8 disks = 2,
    u8 snapshots = 4,
});

config_group!(time_atoms, TimeSettings, time, {
    bool auto_time = true,
    bool auto_zone = true,
    u8 timezone = 0,
    bool clock_24h = true,
    bool show_seconds = false,
    u8 date_format = 0,
    u8 first_weekday = 1,
    u8 language = 0,
    u8 region = 0,
});

config_group!(access_atoms, AccessSettings, access, {
    bool reduce_transparency = false,
    bool reduce_motion = false,
    bool high_contrast = false,
    u8 text_size = 1,
    u16 cursor_size_permille = 300,
    bool screen_reader = false,
    bool mono_audio = false,
    bool visual_alerts = false,
    bool captions = false,
    bool sticky_keys = false,
    bool slow_keys = false,
    bool keyboard_nav = true,
    u8 key_repeat = 1,
});

config_group!(updates_atoms, UpdatesSettings, updates, {
    u8 channel = 0,
    bool auto_rollback = true,
    bool keep_new = false,
    u8 snapshot_policy = 1,
    u8 status = 0,
});

fn range_u8(name: &'static str, v: u8, max: u8) -> Result<(), SettingError> {
    if v > max {
        Err(SettingError(name))
    } else {
        Ok(())
    }
}

fn permille(name: &'static str, v: u16) -> Result<(), SettingError> {
    if v > 1000 {
        Err(SettingError(name))
    } else {
        Ok(())
    }
}

fn validate_display(v: &DisplaySettings) -> Result<(), SettingError> {
    range_u8("display.accent", v.accent, 3)?;
    range_u8("display.window_button_style", v.window_button_style, 1)?;
    range_u8("display.taskbar_style", v.taskbar_style, 1)?;
    range_u8("display.wallpaper", v.wallpaper, 5)?;
    range_u8("display.wallpaper_fit", v.wallpaper_fit, 4)?;
    permille("display.wallpaper_blur_permille", v.wallpaper_blur_permille)?;
    permille("display.wallpaper_dim_permille", v.wallpaper_dim_permille)?;
    permille("display.bar_opacity_permille", v.bar_opacity_permille)?;
    permille("display.glass_strength_permille", v.glass_strength_permille)?;
    range_u8("display.resolution", v.resolution, 2)?;
    range_u8("display.ui_scale", v.ui_scale, 2)?;
    range_u8("display.refresh_rate", v.refresh_rate, 2)?;
    range_u8("display.color_profile", v.color_profile, 2)?;
    range_u8("display.system_font", v.system_font, 2)?;
    permille("display.font_size_permille", v.font_size_permille)?;
    range_u8("display.scrollbar_style", v.scrollbar_style, 1)?;
    range_u8("display.dock_position", v.dock_position, 2)?;
    Ok(())
}

fn validate_sound(v: &SoundSettings) -> Result<(), SettingError> {
    range_u8("sound.output_device", v.output_device, 3)?;
    permille("sound.main_volume_permille", v.main_volume_permille)?;
    permille("sound.balance_permille", v.balance_permille)?;
    range_u8("sound.input_device", v.input_device, 1)?;
    permille("sound.input_volume_permille", v.input_volume_permille)?;
    range_u8("sound.alert_sound", v.alert_sound, 2)?;
    Ok(())
}

fn validate_input(v: &InputSettings) -> Result<(), SettingError> {
    range_u8("input.keyboard_layout", v.keyboard_layout, 2)?;
    permille("input.key_repeat_delay_permille", v.key_repeat_delay_permille)?;
    permille("input.key_repeat_speed_permille", v.key_repeat_speed_permille)?;
    permille("input.pointer_speed_permille", v.pointer_speed_permille)?;
    range_u8("input.autoplay_action", v.autoplay_action, 2)?;
    Ok(())
}

fn validate_network(v: &NetworkSettings) -> Result<(), SettingError> {
    range_u8("network.proxy_mode", v.proxy_mode, 2)?;
    range_u8("network.dns_mode", v.dns_mode, 2)?;
    Ok(())
}

fn validate_wifi(v: &WifiSettings) -> Result<(), SettingError> {
    if v.connected != 255 && v.connected > 5 {
        return Err(SettingError("wifi.connected"));
    }
    Ok(())
}

fn validate_vpn(v: &VpnSettings) -> Result<(), SettingError> {
    if v.connected != 255 && v.connected > 1 {
        return Err(SettingError("vpn.connected"));
    }
    Ok(())
}

fn validate_firewall(v: &FirewallSettings) -> Result<(), SettingError> {
    range_u8("firewall.filter", v.filter, 2)?;
    range_u8("firewall.default_in", v.default_in, 1)?;
    range_u8("firewall.default_out", v.default_out, 1)?;
    if v.rules_on & !0b0011_1111 != 0 {
        return Err(SettingError("firewall.rules_on"));
    }
    Ok(())
}

fn validate_power(v: &PowerSettings) -> Result<(), SettingError> {
    range_u8("power.power_mode", v.power_mode, 2)?;
    range_u8("power.display_off_ac", v.display_off_ac, 2)?;
    range_u8("power.sleep_battery", v.sleep_battery, 2)?;
    range_u8("power.lid_action", v.lid_action, 2)?;
    range_u8("power.power_button_action", v.power_button_action, 2)?;
    Ok(())
}

fn validate_overview(v: &OverviewSettings) -> Result<(), SettingError> {
    if v.last_backup_minutes > 1439 {
        return Err(SettingError("overview.last_backup_minutes"));
    }
    Ok(())
}

fn validate_apps(v: &AppsSettings) -> Result<(), SettingError> {
    range_u8("apps.default_browser", v.default_browser, 1)?;
    range_u8("apps.default_editor", v.default_editor, 1)?;
    range_u8("apps.default_image", v.default_image, 1)?;
    range_u8("apps.default_music", v.default_music, 1)?;
    Ok(())
}

fn validate_applist(v: &ApplistSettings) -> Result<(), SettingError> {
    range_u8("applist.sort", v.sort, 2)?;
    if v.perm_bits & !0b111 != 0 {
        return Err(SettingError("applist.perm_bits"));
    }
    if v.removed & !0b1111 != 0 {
        return Err(SettingError("applist.removed"));
    }
    Ok(())
}

fn validate_account(v: &AccountSettings) -> Result<(), SettingError> {
    range_u8("account.login_option", v.login_option, 2)?;
    Ok(())
}

fn validate_users(v: &UsersSettings) -> Result<(), SettingError> {
    range_u8("users.selected", v.selected, 1)?;
    range_u8("users.role", v.role, 2)?;
    if v.caps_bits & !0b11_1111 != 0 {
        return Err(SettingError("users.caps_bits"));
    }
    Ok(())
}

fn validate_pool(v: &PoolSettings) -> Result<(), SettingError> {
    if !(2..=3).contains(&v.disks) {
        return Err(SettingError("pool.disks"));
    }
    range_u8("pool.snapshots", v.snapshots, 7)?;
    Ok(())
}

fn validate_time(v: &TimeSettings) -> Result<(), SettingError> {
    range_u8("time.timezone", v.timezone, 4)?;
    range_u8("time.date_format", v.date_format, 3)?;
    range_u8("time.first_weekday", v.first_weekday, 2)?;
    range_u8("time.language", v.language, 2)?;
    range_u8("time.region", v.region, 2)?;
    Ok(())
}

fn validate_access(v: &AccessSettings) -> Result<(), SettingError> {
    range_u8("access.text_size", v.text_size, 2)?;
    permille("access.cursor_size_permille", v.cursor_size_permille)?;
    range_u8("access.key_repeat", v.key_repeat, 2)?;
    Ok(())
}

fn validate_updates(v: &UpdatesSettings) -> Result<(), SettingError> {
    range_u8("updates.channel", v.channel, 2)?;
    range_u8("updates.snapshot_policy", v.snapshot_policy, 2)?;
    range_u8("updates.status", v.status, 2)?;
    Ok(())
}

/// 写入显示与外观配置。
pub fn set_display(v: &DisplaySettings) -> Result<(), SettingError> {
    validate_display(v)?;
    display_atoms::set(v);
    Ok(())
}

/// 写入声音配置（HDA 波形未落地时仅内核配置面生效，见模块顶部边界）。
pub fn set_sound(v: &SoundSettings) -> Result<(), SettingError> {
    validate_sound(v)?;
    sound_atoms::set(v);
    Ok(())
}

/// 写入输入与设备配置。
pub fn set_input(v: &InputSettings) -> Result<(), SettingError> {
    validate_input(v)?;
    input_atoms::set(v);
    Ok(())
}

/// 写入网络配置。
pub fn set_network(v: &NetworkSettings) -> Result<(), SettingError> {
    validate_network(v)?;
    network_atoms::set(v);
    Ok(())
}

/// 写入 Wi-Fi 状态。
pub fn set_wifi(v: &WifiSettings) -> Result<(), SettingError> {
    validate_wifi(v)?;
    wifi_atoms::set(v);
    Ok(())
}

/// 写入 VPN 状态。
pub fn set_vpn(v: &VpnSettings) -> Result<(), SettingError> {
    validate_vpn(v)?;
    vpn_atoms::set(v);
    Ok(())
}

/// 写入防火墙策略。
pub fn set_firewall(v: &FirewallSettings) -> Result<(), SettingError> {
    validate_firewall(v)?;
    firewall_atoms::set(v);
    Ok(())
}

/// 写入电源策略。
pub fn set_power(v: &PowerSettings) -> Result<(), SettingError> {
    validate_power(v)?;
    power_atoms::set(v);
    Ok(())
}

/// 写入存储与备份配置。
pub fn set_storage(v: &StorageSettings) -> Result<(), SettingError> {
    storage_atoms::set(v);
    Ok(())
}

/// 写入总览页计数/时间配置。
pub fn set_overview(v: &OverviewSettings) -> Result<(), SettingError> {
    validate_overview(v)?;
    overview_atoms::set(v);
    Ok(())
}

/// 写入应用默认项配置。
pub fn set_apps(v: &AppsSettings) -> Result<(), SettingError> {
    validate_apps(v)?;
    apps_atoms::set(v);
    Ok(())
}

/// 写入已安装应用权限配置。
pub fn set_applist(v: &ApplistSettings) -> Result<(), SettingError> {
    validate_applist(v)?;
    applist_atoms::set(v);
    Ok(())
}

/// 写入账户与安全配置。
pub fn set_account(v: &AccountSettings) -> Result<(), SettingError> {
    validate_account(v)?;
    account_atoms::set(v);
    Ok(())
}

/// 写入用户与凭据配置。
pub fn set_users(v: &UsersSettings) -> Result<(), SettingError> {
    validate_users(v)?;
    users_atoms::set(v);
    Ok(())
}

/// 写入存储池与快照配置。
pub fn set_pool(v: &PoolSettings) -> Result<(), SettingError> {
    validate_pool(v)?;
    pool_atoms::set(v);
    Ok(())
}

/// 写入时间与区域配置。
pub fn set_time(v: &TimeSettings) -> Result<(), SettingError> {
    validate_time(v)?;
    time_atoms::set(v);
    Ok(())
}

/// 写入辅助功能配置。
pub fn set_access(v: &AccessSettings) -> Result<(), SettingError> {
    validate_access(v)?;
    access_atoms::set(v);
    Ok(())
}

/// 写入系统更新配置。
pub fn set_updates(v: &UpdatesSettings) -> Result<(), SettingError> {
    validate_updates(v)?;
    updates_atoms::set(v);
    Ok(())
}

/// 桌面滚轮方向：`natural_scroll=true` 时反转原始滚轮增量。
///
/// 在桌面循环里调用（`desktop.on_wheel` 的输入处），使设置页的「自然滚动」
/// 真正改变滚轮行为，而不只是改一个界面变量。
pub fn apply_wheel_delta(raw: i32, natural_scroll: bool) -> i32 {
    if natural_scroll {
        raw.saturating_neg()
    } else {
        raw
    }
}

/// 主按键交换（纯函数，供 `input::mouse` 与内核用例共用）：
/// `primary_left=false` 时交换 bit0/bit1，中键 bit2 保留。
pub fn map_primary_buttons(btns: u8, primary_left: bool) -> u8 {
    if primary_left {
        btns
    } else {
        (btns & !0b11) | ((btns & 0b01) << 1) | ((btns & 0b10) >> 1)
    }
}

/// 单轴指针缩放（纯函数，供 `input::mouse` 与内核用例共用）。
///
/// 设置页默认 `550` 定义为 **1.0×**（与历史指针行为逐字节一致，避免默认识别
/// 漂移）；分段线性把 `0..=550` 映射到 0.5×..=1.0×、`550..=1000` 映射到
/// 1.0×..=1.5×。`rem` 保存未满 1px 的余数（欧几里得除法，负方向也连续）。
pub fn scale_pointer_axis(delta: i32, speed_permille: u16, rem: &mut i32) -> i32 {
    let s = i32::from(speed_permille.min(1000));
    let mult = if s <= 550 {
        500 + (s * 500) / 550
    } else {
        1000 + ((s - 550) * 500) / 450
    };
    let total = delta.saturating_mul(mult).saturating_add(*rem);
    let out = total.div_euclid(1000);
    *rem = total.rem_euclid(1000);
    out
}

/// 把 `aui-desktop` 的设置快照映射进内核配置服务（`desktop-ui` 档）。
///
/// 先整组校验再写入，任何字段越界都不会产生半写状态。
#[cfg(feature = "desktop-ui")]
pub fn apply_ui_snapshot(
    ui: &aui_desktop::SettingsUi,
    ov: &aui_desktop::OverviewState,
) -> Result<(), SettingError> {
    let d = DisplaySettings {
        dark: ui.display.dark,
        accent: ui.display.accent,
        window_button_style: ui.display.window_button_style,
        taskbar_style: ui.display.taskbar_style,
        wallpaper: ui.display.wallpaper,
        wallpaper_fit: ui.display.wallpaper_fit,
        wallpaper_blur_permille: ui.display.wallpaper_blur_permille,
        wallpaper_dim_permille: ui.display.wallpaper_dim_permille,
        wallpaper_for_lock: ui.display.wallpaper_for_lock,
        bar_opacity_permille: ui.display.bar_opacity_permille,
        glass_strength_permille: ui.display.glass_strength_permille,
        reduce_transparency: ui.display.reduce_transparency,
        resolution: ui.display.resolution,
        ui_scale: ui.display.ui_scale,
        refresh_rate: ui.display.refresh_rate,
        night_shift: ui.display.night_shift,
        color_profile: ui.display.color_profile,
        system_font: ui.display.system_font,
        font_size_permille: ui.display.font_size_permille,
        scrollbar_style: ui.display.scrollbar_style,
        dock_position: ui.display.dock_position,
        dock_autohide: ui.display.dock_autohide,
        dock_magnify: ui.display.dock_magnify,
    };
    let s = SoundSettings {
        output_device: ui.sound.output_device,
        main_volume_permille: ui.sound.main_volume_permille,
        balance_permille: ui.sound.balance_permille,
        input_device: ui.sound.input_device,
        input_volume_permille: ui.sound.input_volume_permille,
        noise_reduction: ui.sound.noise_reduction,
        alert_sound: ui.sound.alert_sound,
        notification_sound: ui.sound.notification_sound,
        startup_sound: ui.sound.startup_sound,
    };
    let i = InputSettings {
        keyboard_layout: ui.input.keyboard_layout,
        key_repeat_delay_permille: ui.input.key_repeat_delay_permille,
        key_repeat_speed_permille: ui.input.key_repeat_speed_permille,
        pointer_speed_permille: ui.input.pointer_speed_permille,
        primary_button_left: ui.input.primary_button_left,
        natural_scroll: ui.input.natural_scroll,
        tap_to_click: ui.input.tap_to_click,
        autoplay_action: ui.input.autoplay_action,
    };
    let n = NetworkSettings {
        wifi_on: ui.network.wifi_on,
        ethernet_on: ui.network.ethernet_on,
        network_sharing_on: ui.network.network_sharing_on,
        firewall_on: ui.network.firewall_on,
        remote_desktop_on: ui.network.remote_desktop_on,
        proxy_mode: ui.network.proxy_mode,
        dns_mode: ui.network.dns_mode,
    };
    let w = WifiSettings {
        on: ui.wifi.on,
        auto_join: ui.wifi.auto_join,
        random_mac: ui.wifi.random_mac,
        sort_by_name: ui.wifi.sort_by_name,
        connected: ui.wifi.connected,
    };
    let v = VpnSettings {
        all_traffic: ui.vpn.all_traffic,
        connected: ui.vpn.connected,
    };
    let f = FirewallSettings {
        on: ui.firewall.on,
        filter: ui.firewall.filter,
        default_in: ui.firewall.default_in,
        default_out: ui.firewall.default_out,
        rules_on: rules_bits(&ui.firewall.rules_on),
    };
    let p = PowerSettings {
        power_mode: ui.power.power_mode,
        show_battery_percent: ui.power.show_battery_percent,
        display_off_ac: ui.power.display_off_ac,
        sleep_battery: ui.power.sleep_battery,
        lid_action: ui.power.lid_action,
        power_button_action: ui.power.power_button_action,
    };
    let st = StorageSettings {
        storage_sense: ui.storage.storage_sense,
        file_history: ui.storage.file_history,
    };
    let (bh, bm) = ov.last_backup_hm();
    let o = OverviewSettings {
        file_history: ov.file_history,
        indexed_items: ov.indexed_items,
        last_backup_minutes: u16::from(bh.min(23)) * 60 + u16::from(bm.min(59)),
    };
    let ap = AppsSettings {
        default_browser: ui.apps.default_browser,
        default_editor: ui.apps.default_editor,
        default_image: ui.apps.default_image,
        default_music: ui.apps.default_music,
        restore_windows: ui.apps.restore_windows,
        auto_update_apps: ui.apps.auto_update_apps,
        app_store_only: ui.apps.app_store_only,
    };
    let al = ApplistSettings {
        sort: ui.applist.sort,
        perm_bits: bools_bits(&ui.applist.perm),
        removed: ui.applist.removed,
    };
    let ac = AccountSettings {
        login_option: ui.account.login_option,
        use_keychain: ui.account.use_keychain,
        disk_encryption_on: ui.account.disk_encryption_on,
    };
    let u = UsersSettings {
        selected: ui.users.selected,
        role: ui.users.role,
        caps_bits: bools_bits(&ui.users.caps),
    };
    let pl = PoolSettings {
        auto_snapshot: ui.pool.auto_snapshot,
        disks: ui.pool.disks,
        snapshots: ui.pool.snapshots,
    };
    let t = TimeSettings {
        auto_time: ui.time.auto_time,
        auto_zone: ui.time.auto_zone,
        timezone: ui.time.timezone,
        clock_24h: ui.time.clock_24h,
        show_seconds: ui.time.show_seconds,
        date_format: ui.time.date_format,
        first_weekday: ui.time.first_weekday,
        language: ui.time.language,
        region: ui.time.region,
    };
    let ax = AccessSettings {
        reduce_transparency: ui.access.reduce_transparency,
        reduce_motion: ui.access.reduce_motion,
        high_contrast: ui.access.high_contrast,
        text_size: ui.access.text_size,
        cursor_size_permille: ui.access.cursor_size_permille,
        screen_reader: ui.access.screen_reader,
        mono_audio: ui.access.mono_audio,
        visual_alerts: ui.access.visual_alerts,
        captions: ui.access.captions,
        sticky_keys: ui.access.sticky_keys,
        slow_keys: ui.access.slow_keys,
        keyboard_nav: ui.access.keyboard_nav,
        key_repeat: ui.access.key_repeat,
    };
    let up = UpdatesSettings {
        channel: ui.updates.channel,
        auto_rollback: ui.updates.auto_rollback,
        keep_new: ui.updates.keep_new,
        snapshot_policy: ui.updates.snapshot_policy,
        status: ui.updates.status,
    };

    // 全部校验通过后才写入，避免某一组越界时前面几组已经落盘。
    validate_display(&d)?;
    validate_sound(&s)?;
    validate_input(&i)?;
    validate_network(&n)?;
    validate_wifi(&w)?;
    validate_vpn(&v)?;
    validate_firewall(&f)?;
    validate_power(&p)?;
    validate_overview(&o)?;
    validate_apps(&ap)?;
    validate_applist(&al)?;
    validate_account(&ac)?;
    validate_users(&u)?;
    validate_pool(&pl)?;
    validate_time(&t)?;
    validate_access(&ax)?;
    validate_updates(&up)?;

    set_display(&d)?;
    set_sound(&s)?;
    set_input(&i)?;
    set_network(&n)?;
    set_wifi(&w)?;
    set_vpn(&v)?;
    set_firewall(&f)?;
    set_power(&p)?;
    set_storage(&st)?;
    set_overview(&o)?;
    set_apps(&ap)?;
    set_applist(&al)?;
    set_account(&ac)?;
    set_users(&u)?;
    set_pool(&pl)?;
    set_time(&t)?;
    set_access(&ax)?;
    set_updates(&up)?;
    Ok(())
}

#[cfg(feature = "desktop-ui")]
fn rules_bits(rules: &[bool; 6]) -> u8 {
    let mut bits = 0u8;
    let mut i = 0usize;
    while i < 6 {
        if rules[i] {
            bits |= 1 << i;
        }
        i += 1;
    }
    bits
}

#[cfg(feature = "desktop-ui")]
fn bools_bits(bits: &[bool]) -> u8 {
    let mut out = 0u8;
    let mut i = 0usize;
    while i < bits.len() && i < 8 {
        if bits[i] {
            out |= 1 << i;
        }
        i += 1;
    }
    out
}