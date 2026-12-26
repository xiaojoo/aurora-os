//! ADR-810：内核设置配置服务（sysctl）与设置消费面的判据。
//!
//! 判据（每条都配一个负样本形状）：
//! | # | 判据 | 负样本 |
//! |---|---|---|
//! | S1 | 默认快照与设置页默认值一致；写后读取回同一组值 | 写后读回默认值 ⇒ 红 |
//! | S2 | 越界写入（音量 1001 / 防火墙多余位 / 备份分钟 1440）返回 `SettingError` 且不污染旧值 | 静默夹取或写半截 ⇒ 红 |
//! | S3 | 指针缩放 550=1.0×、0=0.5×（带余数守恒）、1000=1.5×、负方向欧几里得连续 | 丢余数或负数截断 ⇒ 红 |
//! | S4 | 主按键交换只交换 bit0/bit1，bit2 保留 | 整字节取反 ⇒ 红 |
//! | S5 | 自然滚动只反转滚轮增量，`i32::MIN` 不溢出 | 直接 `-raw` 溢出 ⇒ panic/回绕 |

use crate::ktest;

fn t_sysctl_settings() -> bool {
    use crate::sysctl::{
        access, account, applist, apps, apply_wheel_delta, display, firewall, input, network,
        overview, pool, power, set_access, set_account, set_applist, set_apps, set_display,
        set_firewall, set_input, set_network, set_overview, set_pool, set_power, set_sound,
        set_storage, set_time, set_updates, set_users, set_wifi, storage, time, updates, users, wifi, AccessSettings, AccountSettings, ApplistSettings, AppsSettings,
        DisplaySettings, FirewallSettings, InputSettings, NetworkSettings, OverviewSettings,
        PoolSettings, PowerSettings, StorageSettings, TimeSettings, UpdatesSettings, UsersSettings,
        WifiSettings,
    };
    use crate::sysctl::{map_primary_buttons, scale_pointer_axis};

    // ---- S1：默认快照 + 写入后读回
    let d0 = display();
    let s1_default = d0.dark && d0.accent == 0 && d0.bar_opacity_permille == 920
        && d0.glass_strength_permille == 700 && d0.dock_position == 0;
    let i0 = input();
    let s1_input_default = i0.pointer_speed_permille == 550
        && i0.primary_button_left
        && !i0.natural_scroll
        && i0.keyboard_layout == 0;
    let f0 = firewall();
    let s1_fw_default = f0.on && f0.default_out == 1 && f0.rules_on == 0b0011_1111;
    let up0 = updates();
    let s1_up_default = up0.channel == 0 && up0.auto_rollback && !up0.keep_new;
    let mut d1 = d0;
    d1.accent = 2;
    d1.dock_position = 2;
    d1.dock_autohide = true;
    let mut i1 = i0;
    i1.pointer_speed_permille = 250;
    i1.primary_button_left = false;
    i1.natural_scroll = true;
    let mut f1 = f0;
    f1.on = false;
    f1.default_out = 0;
    f1.rules_on = 0b0000_0101;
    let s1_write = set_display(&d1).is_ok()
        && set_input(&i1).is_ok()
        && set_firewall(&f1).is_ok()
        && display() == d1
        && input() == i1
        && firewall() == f1;

    // ---- S2：越界拒绝且不污染旧值
    let mut bad_d = d1;
    bad_d.accent = 4; // 只允许 0..=3
    let mut bad_i = i1;
    bad_i.pointer_speed_permille = 1001;
    let mut bad_f = f1;
    bad_f.rules_on = 0b0100_0000; // 第 7 位不在 6 条规则里
    let mut bad_o = overview();
    bad_o.last_backup_minutes = 1440;
    let s2_reject = set_display(&bad_d).is_err()
        && set_input(&bad_i).is_err()
        && set_firewall(&bad_f).is_err()
        && set_overview(&bad_o).is_err();
    let s2_no_pollute = display() == d1 && input() == i1 && firewall() == f1;

    // ---- S3：指针缩放（含跨包余数守恒与负方向）
    let mut rem = 0i32;
    let mut half_total = 0i32;
    let mut n = 0usize;
    while n < 4 {
        half_total += scale_pointer_axis(1, 0, &mut rem); // 0.5×：1,1,1,1 → 0,1,0,1 共 2
        n += 1;
    }
    let mut rem550 = 0i32;
    let ident = scale_pointer_axis(7, 550, &mut rem550) == 7 && rem550 == 0;
    let mut rem_fast = 0i32;
    let fast_pos = scale_pointer_axis(2, 1000, &mut rem_fast) == 3 && rem_fast == 0;
    let mut rem_neg = 0i32;
    let neg_ok = scale_pointer_axis(-2, 1000, &mut rem_neg) == -3 && rem_neg == 0;
    let s3 = half_total == 2 && rem == 0 && ident && fast_pos && neg_ok;

    // ---- S4：主按键交换
    let swap_ok = map_primary_buttons(0b001, true) == 0b001
        && map_primary_buttons(0b010, true) == 0b010
        && map_primary_buttons(0b001, false) == 0b010
        && map_primary_buttons(0b010, false) == 0b001
        && map_primary_buttons(0b110, false) == 0b101;
    let s4 = swap_ok;

    // ---- S5：自然滚动反转且不溢出
    let s5 = apply_wheel_delta(3, false) == 3
        && apply_wheel_delta(3, true) == -3
        && apply_wheel_delta(i32::MIN, true) == i32::MAX;

    // ---- 把测试写过的组恢复默认值（用例自足，不留污染）
    let restored = set_display(&DisplaySettings::default()).is_ok()
        && set_sound(&crate::sysctl::SoundSettings::default()).is_ok()
        && set_input(&InputSettings::default()).is_ok()
        && set_network(&NetworkSettings::default()).is_ok()
        && set_wifi(&WifiSettings::default()).is_ok()
        && set_firewall(&FirewallSettings::default()).is_ok()
        && set_power(&PowerSettings::default()).is_ok()
        && set_storage(&StorageSettings::default()).is_ok()
        && set_overview(&OverviewSettings::default()).is_ok()
        && set_apps(&AppsSettings::default()).is_ok()
        && set_applist(&ApplistSettings::default()).is_ok()
        && set_account(&AccountSettings::default()).is_ok()
        && set_users(&UsersSettings::default()).is_ok()
        && set_pool(&PoolSettings::default()).is_ok()
        && set_time(&TimeSettings::default()).is_ok()
        && set_access(&AccessSettings::default()).is_ok()
        && set_updates(&UpdatesSettings::default()).is_ok();

    // 未改动的组保持默认：sound / network / wifi / power / storage / apps /
    // applist / account / users / pool / time / access / overview。
    let s1_other_defaults = crate::sysctl::sound() == crate::sysctl::SoundSettings::default()
        && network() == NetworkSettings::default()
        && wifi() == WifiSettings::default()
        && power() == PowerSettings::default()
        && storage() == StorageSettings::default()
        && apps() == AppsSettings::default()
        && applist() == ApplistSettings::default()
        && account() == AccountSettings::default()
        && users() == UsersSettings::default()
        && pool() == PoolSettings::default()
        && time() == TimeSettings::default()
        && access() == AccessSettings::default()
        && overview() == OverviewSettings::default()
        && storage().storage_sense;

    let ok = s1_default
        && s1_input_default
        && s1_fw_default
        && s1_up_default
        && s1_other_defaults
        && s1_write
        && s2_reject
        && s2_no_pollute
        && s3
        && s4
        && s5
        && restored;
    crate::log_info!(
        "sysctl: S1默认={} {} {} {} 写入={} 其他默认={} S2拒绝={} 不污染={} S3缩放={} S4主按键={} S5滚轮={} 恢复={} ⇒ {}",
        s1_default,
        s1_input_default,
        s1_fw_default,
        s1_up_default,
        s1_write,
        s1_other_defaults,
        s2_reject,
        s2_no_pollute,
        s3,
        s4,
        s5,
        restored,
        ok
    );
    if !ok {
        crate::log_fatal!("sysctl: 判据不成立（S1–S5 之一失败）");
    }
    ok
}
ktest!(KT_SYSCTL_SETTINGS, t_sysctl_settings);