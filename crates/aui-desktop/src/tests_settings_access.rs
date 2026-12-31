use super::*;
use crate::settings_access::{
    AccessAction, AccessActionKind, AccessGroup, AccessId, AccessNode, AccessValue, UI_TAB,
};
use aui_core::Role;
use aui_editor::{UI_DOWN, UI_LEFT, UI_RIGHT, UI_SHIFT, UI_UP};

// 顺序与字段名独立于布局实现，用它校验 Tab 顺序和实际写入的业务字段。
const ORDER: [AccessId; 13] = {
    use AccessId::*;
    [
        ReduceTransparency, ReduceMotion, HighContrast, TextSize, CursorSize,
        MonoAudio, VisualAlerts, Captions, ScreenReader, StickyKeys, SlowKeys,
        KeyboardNav, KeyRepeat,
    ]
};

fn nodes(d: &Desktop) -> Vec<AccessNode> {
    let mut result = Vec::new();
    d.access_nodes(|node| result.push(node));
    result
}

fn focused(d: &Desktop, id: AccessId) -> AccessNode {
    let all = nodes(d);
    assert_eq!(all.iter().filter(|n| n.focused).count(), 1);
    let n = all.into_iter().find(|n| n.focused).unwrap();
    assert_eq!(n.id, id);
    assert_eq!(n.revision, d.settings_revision());
    assert!(n.enabled && n.actions.contains(&AccessActionKind::Focus));
    let row = n.row_bounds.expect("焦点行必须滚入视口");
    assert_eq!(rect_intersect(d.settings_main_rect(), row), Some(row));
    let control = n.bounds.expect("焦点控件必须可见");
    assert_eq!(rect_intersect(row, control), Some(control));
    n
}

fn page(scale: u8) -> Desktop {
    let mut desktop = Desktop::new(1280, 800);
    desktop.open_app(App::Settings);
    desktop.settings_tab = 10;
    desktop.settings_ui.display.ui_scale = scale;
    desktop
}

#[test]
fn settings_access_tab_space_changes_once() {
    let mut d = page(0);
    let rev = d.settings_revision();
    assert!(!d.on_key(b'\t').is_empty());
    assert!(!d.on_key(b' ').is_empty());
    assert!(d.settings_ui().access.reduce_transparency);
    assert_eq!(d.settings_revision(), rev + 1);
}

#[test]
fn settings_access_all_scales_tab_order_and_modal_restore() {
    for scale in 0..=2 {
        let mut d = page(scale);
        let rev = d.settings_revision();
        let initial = nodes(&d);
        assert_eq!(initial.iter().map(|n| n.id).collect::<Vec<_>>(), ORDER);
        assert!(initial.iter().any(|n| n.bounds.is_none()));
        for (i, id) in ORDER.into_iter().enumerate() {
            assert!(!d.on_key(b'\t').is_empty());
            let n = focused(&d, id);
            let (group, label) = match i {
                0..=4 => (AccessGroup::Vision, "视觉"),
                5..=7 => (AccessGroup::Hearing, "听觉"),
                _ => (AccessGroup::Interaction, "交互"),
            };
            assert_eq!((n.group, n.parent.role, n.parent.label), (group, Role::Group, label));
            assert!(!n.info.label.is_empty());
            assert_eq!(n.row_bounds.unwrap().h.0, 60 + 15 * u16::from(scale));
        }
        assert!(d.settings_scroll > 0);
        d.on_ui_key(UI_DOWN);
        focused(&d, ORDER[0]);
        for id in ORDER.into_iter().rev() {
            assert!(!d.on_ui_key(UI_TAB | UI_SHIFT).is_empty());
            focused(&d, id);
        }
        d.on_ui_key(UI_UP);
        let before = focused(&d, AccessId::KeyRepeat);
        d.settings_ui.dd.open = true;
        let blocked = nodes(&d);
        assert_eq!(blocked.len(), ORDER.len());
        assert!(blocked.iter().all(|n| !n.enabled && !n.focused && n.actions.is_empty()));
        assert!(d.access_action(ORDER[0], AccessAction::Activate).is_empty());
        d.on_key(b' ');
        d.on_ui_key(UI_DOWN);
        d.on_key(0x1b);
        assert_eq!(focused(&d, AccessId::KeyRepeat), before);
        assert_eq!(d.settings_revision(), rev);
        d.settings_tab = 0;
        assert!(nodes(&d).is_empty());
        assert!(d.access_action(ORDER[0], AccessAction::Focus).is_empty());
    }
}

#[test]
fn settings_access_all_scales_hit_bounds_model_and_live_values() {
    use AccessAction::{Activate, Focus, Set};
    use AccessId::*;
    for scale in 0..=2 {
        let mut d = page(scale);
        for id in ORDER {
            d.access_action(id, Focus);
            let before = focused(&d, id);
            let r = before.bounds.unwrap();
            let (x, y) = (r.origin.x.0, r.origin.y.0);
            let (cx, cy) = (x + r.w.0 / 2, y + r.h.0 / 2);
            // 检查半开区间的四条外侧边，包含滚动后的屏幕坐标。
            for (px, py) in [(x - 1, cy), (x + r.w.0, cy), (cx, y - 1), (cx, y + r.h.0)] {
                assert!(d.access_click(px, py).is_empty());
                assert_eq!(focused(&d, id), before);
            }
            let original = d.settings_ui().access;
            let mut expected = original;
            match id {
                TextSize | KeyRepeat => {
                    assert_eq!(before.info.role, Role::Radio);
                    assert!(before.actions.contains(&AccessActionKind::Set));
                    d.access_action(id, Set(0));
                    assert_eq!(focused(&d, id).info.value, Some(if id == TextSize { "小" } else { "短" }));
                    d.on_click(cx, cy);
                    assert_eq!(focused(&d, id).info, before.info);
                    d.on_ui_key(UI_RIGHT);
                    assert_eq!(focused(&d, id).info.value, Some(if id == TextSize { "大" } else { "长" }));
                    d.on_ui_key(UI_LEFT);
                    assert_eq!(d.settings_ui().access, original);
                }
                CursorSize => {
                    assert_eq!(before.info.role, Role::Slider);
                    assert!(!before.actions.contains(&AccessActionKind::Activate));
                    d.on_click(cx, cy);
                    assert_eq!(focused(&d, id).value, AccessValue::Slider(500));
                    d.on_pointer_move(cx, cy, false);
                    d.on_ui_key(UI_RIGHT);
                    assert_eq!(d.settings_ui().access.cursor_size_permille, 550);
                    d.access_action(id, Set(original.cursor_size_permille));
                    assert_eq!(d.settings_ui().access, original);
                }
                _ => {
                    let field = match id {
                        ReduceTransparency => &mut expected.reduce_transparency,
                        ReduceMotion => &mut expected.reduce_motion,
                        HighContrast => &mut expected.high_contrast,
                        MonoAudio => &mut expected.mono_audio,
                        VisualAlerts => &mut expected.visual_alerts,
                        Captions => &mut expected.captions,
                        ScreenReader => &mut expected.screen_reader,
                        StickyKeys => &mut expected.sticky_keys,
                        SlowKeys => &mut expected.slow_keys,
                        KeyboardNav => &mut expected.keyboard_nav,
                        _ => unreachable!(),
                    };
                    *field = !*field;
                    let on = *field;
                    assert_eq!(before.info.role, Role::Checkbox);
                    assert!(before.actions.contains(&AccessActionKind::Activate));
                    d.on_click(cx, cy);
                    let changed = focused(&d, id);
                    assert_eq!(changed.revision, before.revision + 1);
                    assert_eq!(changed.value, AccessValue::Toggle(on));
                    assert_eq!(changed.info.value, Some(if on { "开" } else { "关" }));
                    assert_eq!(d.settings_ui().access, expected);
                    d.on_key(b' ');
                    assert_eq!(d.settings_ui().access, original);
                    d.access_action(id, Activate);
                    assert_eq!(d.settings_ui().access, expected);
                    assert_eq!(focused(&d, id).info, changed.info);
                }
            }
        }
    }
}

#[test]
fn settings_access_invalid_actions_leave_focus_scroll_and_model_unchanged() {
    use AccessAction::{Activate, Focus, Set};
    use AccessId::*;
    let mut d = page(2);
    d.access_action(Captions, Focus);
    let before = nodes(&d);
    let model = d.settings_ui().access;
    let scroll = d.settings_scroll;
    for (id, action) in [
        (ReduceMotion, Set(0)), (TextSize, Set(3)), (KeyRepeat, Set(u16::MAX)),
        (CursorSize, Set(1001)), (CursorSize, Activate),
    ] {
        assert!(d.access_action(id, action).is_empty());
        assert_eq!(d.settings_scroll, scroll);
        assert_eq!(d.settings_ui().access, model);
        assert_eq!(nodes(&d), before);
    }
}
