use super::*;

fn pinyin() -> Desktop {
    let mut d = Desktop::new(1280, 800);
    d.open_app(App::Editor);
    d.editor.load_text("");
    d.settings_ui.input.keyboard_layout = 1;
    d
}

fn type_bytes(d: &mut Desktop, input: &[u8]) {
    for &key in input {
        assert!(!d.on_key(key).is_empty(), "key={key}");
    }
}

#[test]
fn preedit_is_not_content_and_100_confirmations_are_independent() {
    let mut d = pinyin();
    for i in 0..100 {
        type_bytes(&mut d, b"shi");
        assert_eq!(d.editor.text(), "是".repeat(i));
        assert_eq!(d.editor.is_dirty(), i != 0);
        type_bytes(&mut d, b" ");
        assert_eq!(d.editor.text(), "是".repeat(i + 1));
    }
    type_bytes(&mut d, &[0x1a]);
    assert_eq!(d.editor.text(), "是".repeat(99));
    type_bytes(&mut d, &[0x19]);
    assert_eq!(d.editor.text(), "是".repeat(100));
}

#[test]
fn clicking_a_find_candidate_reveals_the_match_and_targets_the_focused_field() {
    let mut d = pinyin();
    let text = format!("{}时", "line\n".repeat(80));
    d.editor.load_text(&text);
    d.editor.set_caret(0);
    type_bytes(&mut d, b"\x08shi"); // Ctrl+H，焦点在查询框。
    assert_eq!(d.editor.find.query(), "");
    assert_eq!(d.editor.scroll, 0);
    let field = d.editor_find_query_rect();
    let panel = paint::editor_ime_panel(&d).unwrap();
    assert_eq!(panel.origin.y.0, field.origin.y.0 + field.h.0);
    let layout = aui_ime::BoxLayout::compute(d.ed_ime.candidates()).unwrap();
    d.on_click(
        panel.origin.x.0 + layout.cell_w,
        panel.origin.y.0 + paint::PREEDIT_H,
    );
    assert_eq!(d.editor.find.query(), "时");
    assert_eq!(d.editor.selected_text(), "时");
    let first = usize::from(d.editor.scroll);
    assert!((first..first + usize::from(d.editor_visible())).contains(&d.editor.cursor_line()));

    type_bytes(&mut d, b"\tshi");
    let field = d.editor_find_replace_rect();
    let panel = paint::editor_ime_panel(&d).unwrap();
    assert_eq!(panel.origin.y.0, field.origin.y.0 + field.h.0);
    d.on_ui_key(aui_editor::UI_LEFT);
    type_bytes(&mut d, b" ");
    assert_eq!(d.editor.find.replacement(), "试");
    assert_eq!(d.editor.find.query(), "时");
    assert_eq!(d.editor.text(), text);
    assert!(!d.editor.is_dirty());
}

#[test]
fn candidate_panel_flips_above_the_last_row_and_tracks_the_visible_caret() {
    let mut d = pinyin();
    d.editor
        .load_text(&format!("{}{}", "\n".repeat(80), "x".repeat(200)));
    type_bytes(&mut d, b"shi");
    let bounds = d.editor_island_rect();
    let area = d.editor_area_rect();
    let last_y = area.origin.y.0 + ED_PAD_Y + (d.editor_visible() - 1) * ED_ROW_H;
    let panel = paint::editor_ime_panel(&d).unwrap();
    assert_eq!(panel.origin.x.0 + panel.w.0, bounds.origin.x.0 + bounds.w.0);
    assert_eq!(panel.origin.y.0 + panel.h.0, last_y);

    // 光标滚出视口后，不能把候选框吸附在另一行上接受点击。
    d.on_pointer_move(d.editor_text_x(), last_y, false);
    assert!(!d.on_wheel(1).is_empty());
    assert!(paint::editor_ime_panel(&d).is_none());
    assert_eq!(d.ed_ime.composing(), "shi");
    assert!(!d.on_wheel(-1).is_empty());
    assert_eq!(paint::editor_ime_panel(&d), Some(panel));
    d.on_click(
        panel.origin.x.0 + panel.w.0 - 1,
        panel.origin.y.0 + panel.h.0 - 1,
    );
    assert!(d.editor.text().ends_with('试'));
}

#[test]
fn cancelled_or_rejected_preedit_preserves_the_document_and_history() {
    let mut d = pinyin();
    type_bytes(&mut d, b"shi\x1b");
    assert!(paint::editor_ime_panel(&d).is_none());
    type_bytes(&mut d, b"shi");
    d.open_app(App::Files);
    d.open_app(App::Editor);
    assert!(paint::editor_ime_panel(&d).is_none());
    assert_eq!(d.editor.text(), "");
    assert!(!d.editor.undo());

    let full = "x".repeat(aui_editor::BUF_CAP);
    d.editor.load_text(&full);
    type_bytes(&mut d, b"shi2");
    assert_eq!(d.ed_ime.composing(), "shi");
    assert_eq!(d.ed_ime.sel, 1);
    assert!(paint::editor_ime_panel(&d).is_some());
    assert_eq!(d.editor.text(), full);
    assert!(!d.editor.is_dirty());
    type_bytes(&mut d, b"\x1b");
    assert!(!d.editor.undo());
}

#[test]
fn unknown_spelling_stays_in_preedit_until_enter_and_undo_removes_it_once() {
    let mut d = pinyin();
    type_bytes(&mut d, b"xyz\x7f ");
    assert_eq!(d.editor.text(), "");
    assert_eq!(d.ed_ime.composing(), "xy");
    assert_eq!(paint::editor_ime_panel(&d).unwrap().h.0, paint::PREEDIT_H);
    type_bytes(&mut d, b"\r");
    assert_eq!(d.editor.text(), "xy");
    assert!(paint::editor_ime_panel(&d).is_none());
    type_bytes(&mut d, &[0x1a]);
    assert_eq!(d.editor.text(), "");
    assert!(!d.editor.is_dirty());
}

#[test]
fn mouse_snaps_at_the_whole_cluster_midpoint_after_a_tab() {
    let mut d = pinyin();
    let prefix = "x\t";
    let x = d.editor_text_x() + text_w("x", 1) + text_w(" ", 1) * 3;
    let y = d.editor_area_rect().origin.y.0 + ED_PAD_Y;
    for cluster in ["中", "e\u{301}", "🇨🇳", "👩‍💻", "👩🏽‍💻", "क्ष"] {
        d.editor.load_text(&format!("{prefix}{cluster}!"));
        let w = text_w(cluster, 1);
        for dx in 0..w {
            let expected = prefix.len() + if dx < w / 2 { 0 } else { cluster.len() };
            assert_eq!(d.editor_pos_at(x + dx, y), Some(expected), "{cluster}@{dx}");
        }
    }
}

#[test]
fn live_settings_route_keeps_ascii_candidate_and_raw_commits_separate() {
    let mut d = Desktop::new(1280, 800);
    d.on_click(706, 719); // Dock → 编辑器。下列坐标与普通 Live 探针一致。
    assert_eq!(d.focused_app(), Some(App::Editor));
    type_bytes(&mut d, b"\x0enote");
    assert_eq!(d.editor.text(), "note");
    assert!(d.ed_ime.composing().is_empty());
    d.on_click(827, 719); // Dock → 设置 → 输入与设备 → 键盘布局 → 中文拼音。
    assert_eq!(d.focused_app(), Some(App::Settings));
    d.on_click(270, 255);
    d.on_click(1050, 194);
    assert!(d.settings_ui.dd.open);
    assert_eq!(d.settings_ui.dd.id, crate::settings_dropdown::DD_INPUT_KB);
    d.on_click(1050, 269);
    assert_eq!(d.settings_ui.input.keyboard_layout, 1);
    assert!(!d.settings_ui.dd.open);
    d.on_click(706, 719);
    assert_eq!(d.focused_app(), Some(App::Editor));
    type_bytes(&mut d, b"shi");
    assert_eq!(paint::editor_ime_panel(&d), Some(rect(410, 106, 140, 52)));
    assert_eq!(d.editor.text(), "note");
    type_bytes(&mut d, b"\x1bshi ");
    assert_eq!(d.editor.text(), "note是");
    type_bytes(&mut d, b"\x1a");
    assert_eq!(d.editor.text(), "note");
    type_bytes(&mut d, b"\x19x\ry\r");
    assert_eq!(d.editor.text(), "note是xy");
    for expected in ["note是x", "note是", "note", ""] {
        type_bytes(&mut d, b"\x1a");
        assert_eq!(d.editor.text(), expected);
    }
}

#[test]
fn preedit_limit_consumes_the_extra_key_and_clears_on_correction_or_blur() {
    let mut d = pinyin();
    let full = "a".repeat(aui_ime::Ime::MAX_BUF);
    type_bytes(&mut d, full.as_bytes());
    assert_eq!(d.editor.notice, None);
    type_bytes(&mut d, b"b");
    assert_eq!(d.ed_ime.composing(), full);
    assert_eq!(d.editor.notice, Some(PINYIN_FULL));
    type_bytes(&mut d, b"\x7fc");
    assert_eq!(d.editor.notice, None);
    assert!(d.ed_ime.composing().ends_with('c'));
    type_bytes(&mut d, b"d");
    assert_eq!(d.editor.notice, Some(PINYIN_FULL));
    d.open_app(App::Files);
    d.open_app(App::Editor);
    assert!(d.ed_ime.composing().is_empty());
    assert_eq!(d.editor.notice, None);
    assert_eq!(d.editor.text(), "");
    assert!(!d.editor.undo());
}

#[test]
fn rejected_field_commit_keeps_preedit_and_shortcuts_do_not_retarget_it() {
    let mut d = pinyin();
    type_bytes(&mut d, b"\x08");
    let prefix = "1".repeat(aui_editor::FIND_CAP - 2);
    type_bytes(&mut d, prefix.as_bytes());
    type_bytes(&mut d, b"shi2");
    assert_eq!(d.ed_ime.composing(), "shi");
    assert_eq!(d.ed_ime.sel, 1);
    assert_eq!(d.editor.find.query(), prefix);
    assert_eq!(d.editor.notice, Some("查找或替换内容过长"));
    type_bytes(&mut d, b"\x1b");
    assert!(d.editor.find.open);
    assert!(d.ed_ime.composing().is_empty());
    type_bytes(&mut d, b"\x7fshi2");
    assert_eq!(d.editor.find.query(), "1".repeat(aui_editor::FIND_CAP - 3) + "时");
    type_bytes(&mut d, b"shi\t"); // 切焦点时取消旧组合串。
    assert!(d.ed_ime.composing().is_empty());
    assert_eq!(d.editor.find.focus, 1);
    type_bytes(&mut d, b"2shi ");
    assert_eq!(d.editor.find.replacement(), "2是");
    assert_eq!(d.editor.text(), "");
    assert!(!d.editor.undo());
}

#[test]
fn rejected_raw_enter_and_cancel_leave_selection_and_redo_intact() {
    let mut d = pinyin();
    let full = "a".repeat(aui_editor::BUF_CAP);
    d.editor.load_text(&full);
    type_bytes(&mut d, b"\x7f\x1a");
    let before = d.editor.selection();
    type_bytes(&mut d, b"xy\r");
    assert_eq!(d.ed_ime.composing(), "xy");
    assert_eq!(d.editor.text(), full);
    assert_eq!(d.editor.selection(), before);
    assert!(d.editor.notice.is_some_and(|s| s.contains("上限")));
    type_bytes(&mut d, b"\x1b\x19");
    assert_eq!(d.editor.text(), &full[..full.len() - 1]);
}
