use crate::doc::{Document, BUF_CAP};
use crate::editor::{
    Editor, UI_CTRL, UI_DELETE, UI_DOWN, UI_END, UI_HOME, UI_LEFT, UI_PAGE_DOWN, UI_PAGE_UP,
    UI_RIGHT, UI_SHIFT, UI_UP,
};
use crate::find::{count_matches, find_backward, find_forward, line_matches, FindOptions};
use crate::highlight::{
    tokenize_line, HighlightState, Lang, Token, TOK_COMMENT, TOK_DOC, TOK_FUNCTION, TOK_KEYWORD,
    TOK_NUMBER, TOK_PROPERTY, TOK_STRING, TOK_TYPE,
};
use crate::SaveStatus;

fn ed(s: &str) -> Editor {
    Editor::from_text(s)
}

fn press_str(e: &mut Editor, s: &str) {
    for ch in s.chars() {
        assert!(e.handle_byte(ch as u8));
    }
}

#[test]
fn doc_lines_and_utf8_columns() {
    let d = Document::from_text("你好\nabc\n\tz");
    assert_eq!(d.line_count(), 3);
    assert_eq!(d.line(0), "你好");
    assert_eq!(d.line(1), "abc");
    assert_eq!(d.line(2), "\tz");
    assert_eq!(d.line_bounds(0), (0, 6));
    assert_eq!(d.line_bounds(1), (7, 10));
    assert_eq!(d.line_of(0), 0);
    assert_eq!(d.line_of(6), 0);
    assert_eq!(d.line_of(7), 1);
    assert_eq!(d.col_of(3), 1);
    assert_eq!(d.col_of(7 + 2), 2);
    assert_eq!(d.byte_at_col(0, 1), 3);
    assert_eq!(d.byte_at_col(0, 2), 6);
    // Tab 按 4 列展开：视觉列 4 对应 Tab 之后。
    assert_eq!(d.visual_col(11), 0);
    assert_eq!(d.visual_col(12), 4);
    assert_eq!(d.byte_at_col(2, 0), 11);
    assert_eq!(d.byte_at_col(2, 4), 12);
    assert_eq!(d.prev_boundary(6), 3);
    assert_eq!(d.next_boundary(3), 6);
    assert!(d.is_boundary(3));
    assert!(!d.is_boundary(4));
}

#[test]
fn doc_splice_respects_capacity_and_boundaries() {
    let mut d = Document::from_text("abc");
    assert!(d.splice(1, 1, b"XY"));
    assert_eq!(d.text(), "aXYc");
    assert!(!d.splice(1, 0, b"\xff")); // 非法 UTF-8 边界不检查字节，但容量与边界检查
    let big = Document::from_text(&"x".repeat(BUF_CAP));
    let mut big = big;
    assert!(!big.splice(BUF_CAP, 0, b"y"));
    assert_eq!(big.len(), BUF_CAP);
}

#[test]
fn typing_coalesces_into_one_undo_step() {
    let mut e = ed("ab");
    assert_eq!(e.cursor(), 2);
    press_str(&mut e, "cd");
    assert_eq!(e.text(), "abcd");
    assert!(e.undo());
    assert_eq!(e.text(), "ab");
    assert!(e.redo());
    assert_eq!(e.text(), "abcd");
    assert!(!e.redo());
}

#[test]
fn typing_after_enter_starts_new_undo_group() {
    let mut e = ed("");
    press_str(&mut e, "abc");
    e.handle_byte(0x0D);
    press_str(&mut e, "de");
    assert_eq!(e.text(), "abc\nde");
    e.handle_byte(0x1A);
    assert_eq!(e.text(), "abc\n");
    e.handle_byte(0x1A);
    assert_eq!(e.text(), "abc");
    e.handle_byte(0x1A);
    assert_eq!(e.text(), "");
    assert!(!e.undo());
}

#[test]
fn arrows_and_shift_selection() {
    let mut e = ed("abc\ndef");
    e.set_caret(0);
    assert!(e.handle_ui_key(UI_RIGHT));
    assert_eq!(e.cursor(), 1);
    assert!(e.handle_ui_key(UI_RIGHT | UI_SHIFT));
    assert_eq!(e.selected_text(), "b");
    // 选中状态下没有 Shift 的 ← 折叠到选区起点。
    assert!(e.handle_ui_key(UI_LEFT));
    assert_eq!(e.cursor(), 1);
    assert_eq!(e.selection_len(), 0);
    // Shift+End 选到行尾。
    assert!(e.handle_ui_key(UI_END | UI_SHIFT));
    assert_eq!(e.selected_text(), "bc");
    press_str(&mut e, "X");
    assert_eq!(e.text(), "aX\ndef");
    assert_eq!(e.cursor(), 2);
}

#[test]
fn vertical_motion_preserves_goal_column() {
    let mut e = ed("abcdef\n12\nxyzuvw");
    e.set_caret(4); // 第 0 行第 4 列
    assert!(e.handle_ui_key(UI_DOWN));
    assert_eq!(e.cursor(), 9); // 第 1 行被夹到行尾
    assert!(e.handle_ui_key(UI_DOWN));
    assert_eq!(e.cursor(), 14); // 第 2 行恢复目标列 4
    assert!(e.handle_ui_key(UI_UP));
    assert_eq!(e.cursor(), 9);
    assert!(e.handle_ui_key(UI_UP));
    assert_eq!(e.cursor(), 4);
}

#[test]
fn home_is_smart_and_toggles() {
    let mut e = ed("    abc");
    e.set_caret(7);
    assert!(e.handle_ui_key(UI_HOME));
    assert_eq!(e.cursor(), 4);
    assert!(e.handle_ui_key(UI_HOME));
    assert_eq!(e.cursor(), 0);
    assert!(e.handle_ui_key(UI_END));
    assert_eq!(e.cursor(), 7);
    // Ctrl+Home / Ctrl+End
    assert!(e.handle_ui_key(UI_HOME | UI_CTRL));
    assert_eq!(e.cursor(), 0);
    assert!(e.handle_ui_key(UI_END | UI_CTRL));
    assert_eq!(e.cursor(), 7);
}

#[test]
fn word_motion_handles_word_and_punctuation_groups() {
    let mut e = ed("foo bar.baz");
    e.set_caret(0);
    assert!(e.handle_ui_key(UI_RIGHT | UI_CTRL));
    assert_eq!(e.cursor(), 4);
    assert!(e.handle_ui_key(UI_RIGHT | UI_CTRL));
    assert_eq!(e.cursor(), 7);
    assert!(e.handle_ui_key(UI_RIGHT | UI_CTRL));
    assert_eq!(e.cursor(), 8);
    assert!(e.handle_ui_key(UI_LEFT | UI_CTRL));
    assert_eq!(e.cursor(), 7);
    assert!(e.handle_ui_key(UI_LEFT | UI_CTRL));
    assert_eq!(e.cursor(), 4);
    assert!(e.handle_ui_key(UI_LEFT | UI_CTRL));
    assert_eq!(e.cursor(), 0);
    // Shift+Ctrl+→ 扩选单词
    assert!(e.handle_ui_key(UI_RIGHT | UI_CTRL | UI_SHIFT));
    assert_eq!(e.selected_text(), "foo ");
}

#[test]
fn enter_auto_indents_and_truncates_inside_indent() {
    let mut e = ed("    foo");
    e.set_caret(7);
    assert!(e.handle_byte(0x0D));
    assert_eq!(e.text(), "    foo\n    ");
    assert_eq!(e.cursor(), 12);
    // 光标在缩进中间（第 2 列）回车：只复制到光标。
    let mut e = ed("    foo");
    e.set_caret(2);
    assert!(e.handle_byte(0x0D));
    assert_eq!(e.text(), "  \n    foo");
    assert_eq!(e.cursor(), 5);
}

#[test]
fn backspace_and_delete_are_utf8_safe() {
    let mut e = ed("你好a");
    e.set_caret(3);
    assert!(e.backspace());
    assert_eq!(e.text(), "好a");
    assert_eq!(e.cursor(), 0);
    assert!(!e.backspace()); // 文首无操作
    assert!(e.delete_forward());
    assert_eq!(e.text(), "a");
    e.set_caret(1);
    assert!(e.backspace());
    assert_eq!(e.text(), "");
}

#[test]
fn backspace_deletes_selection() {
    let mut e = ed("hello world");
    e.set_selection(2, 7);
    assert!(e.handle_byte(0x7F));
    assert_eq!(e.text(), "heorld"); // 删除 "llo w"
    assert_eq!(e.cursor(), 2);
}

#[test]
fn tab_inserts_to_next_tab_stop() {
    let mut e = ed("ab");
    e.set_caret(1);
    assert!(e.tab());
    assert_eq!(e.text(), "a   b");
    assert_eq!(e.cursor(), 4);
    let mut e = ed("a");
    e.set_caret(0);
    assert!(e.tab());
    assert_eq!(e.text(), "    a");
}

#[test]
fn multiline_tab_indents_and_outdents_as_one_group() {
    let mut e = ed("a\nb");
    e.select_all();
    assert!(e.tab());
    assert_eq!(e.text(), "    a\n    b");
    assert!(e.undo());
    assert_eq!(e.text(), "a\nb");
    assert!(e.redo());
    assert_eq!(e.text(), "    a\n    b");
    e.select_all();
    assert!(e.outdent());
    assert_eq!(e.text(), "a\nb");
    assert!(e.undo());
    assert_eq!(e.text(), "    a\n    b");
}

#[test]
fn duplicate_line_and_delete_line() {
    let mut e = ed("one\ntwo");
    e.set_caret(0);
    assert!(e.duplicate_line());
    assert_eq!(e.text(), "one\none\ntwo");
    assert_eq!(e.cursor(), 4);
    assert!(e.delete_line());
    assert_eq!(e.text(), "one\ntwo");
    // 最后一行（无结尾换行）向下复制：补一个换行再复制。
    e.set_caret(6);
    assert!(e.duplicate_line());
    assert_eq!(e.text(), "one\ntwo\ntwo");
    // 删除最后一行：连同前导换行一起删。
    assert!(e.delete_line());
    assert_eq!(e.text(), "one\ntwo");
}

#[test]
fn move_line_up_down_preserves_text_and_handles_last_line() {
    let mut e = ed("A\nB\nC");
    e.set_caret(2); // B
    assert!(e.move_line_up());
    assert_eq!(e.text(), "B\nA\nC");
    assert_eq!(e.cursor(), 0);
    assert!(e.move_line_down());
    assert_eq!(e.text(), "A\nB\nC");
    assert_eq!(e.cursor(), 2);
    // 最后一行（无换行）上移：交换内容而不是错位换行。
    let mut e = ed("A\nB");
    e.set_caret(2);
    assert!(e.move_line_up());
    assert_eq!(e.text(), "B\nA");
    // 光标跟着被移动的行到了第 0 行：再上移已到顶，再下移可回到原位。
    assert!(!e.move_line_up());
    assert!(e.move_line_down());
    assert_eq!(e.text(), "A\nB");
    assert_eq!(e.cursor(), 2);
    // Ctrl+↑ 经过键位分派也能工作。
    let mut e = ed("X\nY\nZ");
    e.set_caret(2);
    assert!(e.handle_ui_key(UI_UP | UI_CTRL));
    assert_eq!(e.text(), "Y\nX\nZ");
    assert!(e.handle_ui_key(UI_DOWN | UI_CTRL));
    assert_eq!(e.text(), "X\nY\nZ");
}

#[test]
fn copy_cut_paste_with_internal_clipboard() {
    let mut e = ed("hello world");
    e.set_selection(0, 5);
    assert!(e.copy());
    assert_eq!(e.clip.text(), "hello");
    e.set_caret(11);
    assert!(e.paste());
    assert_eq!(e.text(), "hello worldhello");
    // 剪切选区并粘贴替换。
    let mut e = ed("abc def");
    e.set_selection(4, 7);
    assert!(e.cut());
    assert_eq!(e.text(), "abc ");
    e.set_caret(0);
    assert!(e.paste());
    assert_eq!(e.text(), "defabc ");
    // 空剪贴板粘贴无效。
    let mut e = ed("x");
    assert!(!e.paste());
}

#[test]
fn save_point_and_dirty_flag() {
    let mut e = ed("abc");
    assert!(!e.is_dirty());
    press_str(&mut e, "d");
    assert!(e.is_dirty());
    e.mark_saved(); // 宿主确认当前内容已持久化
    assert!(!e.is_dirty());
    press_str(&mut e, "e");
    assert!(e.is_dirty());
    assert!(e.undo());
    assert!(!e.is_dirty()); // 撤回保存点，圆点应消失
    assert!(e.redo());
    assert!(e.is_dirty());
}

#[test]
fn scratch_save_needs_host_confirmation() {
    let mut e = ed("");
    assert!(e.insert_str("note"));
    for find in [false, true] {
        if find {
            e.open_find(false);
        }
        assert!(e.handle_byte(0x13));
        assert!(e.is_dirty());
        assert_eq!(e.notice, Some("草稿暂不能保存"));
        assert_eq!(e.text(), "note");
    }
    e.mark_saved();
    assert!(!e.is_dirty());
}

#[test]
fn a_new_branch_cannot_reuse_a_saved_revision() {
    let mut e = ed("");
    assert!(e.insert_str("A"));
    e.mark_saved();
    assert!(e.undo());
    assert!(e.redo());
    assert!(!e.is_dirty());
    assert!(e.undo());
    assert!(e.insert_str("B"));
    assert!(e.is_dirty());
    assert!(!e.can_redo());
    assert!(e.insert_str("C"));
    assert!(e.undo());
    assert_eq!(e.text(), "");
    assert!(e.redo());
    assert_eq!(e.text(), "BC");
    assert!(e.is_dirty());
}

#[test]
fn save_only_accepts_the_latest_request_once_for_the_same_revision() {
    let mut e = ed("");
    assert!(e.insert_str("文字"));
    let old = e.begin_save().unwrap();
    let delayed = e.begin_save().unwrap();
    let current = e.begin_save().unwrap();
    assert_eq!(e.save_text(old), None);
    assert_eq!(e.finish_save(old, Some(old.bytes())), SaveStatus::Stale);
    assert!(e.is_dirty());
    assert_eq!(e.save_text(current), Some("文字"));
    assert_eq!(e.finish_save(current, Some(current.bytes())), SaveStatus::Saved);
    assert!(!e.is_dirty());
    assert_eq!(e.save_text(current), None);
    assert_eq!(e.finish_save(current, Some(current.bytes())), SaveStatus::Stale);
    assert!(!e.is_dirty());
    assert!(e.insert_str("稿"));
    assert_eq!(e.finish_save(delayed, Some(delayed.bytes())), SaveStatus::Stale);
    assert!(e.is_dirty());
}

#[test]
fn save_rejects_a_late_receipt_on_an_equal_length_undo_branch() {
    let mut e = ed("");
    assert!(e.insert_str("甲"));
    let old = e.begin_save().unwrap();
    assert!(e.undo());
    assert!(e.insert_str("乙"));
    assert_eq!(e.text().len(), old.bytes());
    assert_eq!(e.save_text(old), None);
    assert_eq!(e.finish_save(old, Some(old.bytes())), SaveStatus::Stale);
    assert_eq!(e.text(), "乙");
    assert!(e.is_dirty());
    assert!(e.undo());
    assert!(!e.is_dirty());
}

#[test]
fn save_distinguishes_documents_and_editors_at_the_same_revision_and_length() {
    let mut e = ed("");
    assert!(e.insert_str("甲"));
    let previous = e.begin_save().unwrap();
    e.load_text("");
    assert!(e.insert_str("乙"));
    let current = e.begin_save().unwrap();
    let mut other = ed("");
    assert!(other.insert_str("丙"));
    let foreign = other.begin_save().unwrap();

    // 三者都是文档首次编辑、首次保存，只有文档身份可以区分。
    for ticket in [previous, foreign] {
        assert_eq!(e.save_text(ticket), None);
        assert_eq!(e.finish_save(ticket, Some(ticket.bytes())), SaveStatus::Stale);
        assert!(e.is_dirty());
        assert_eq!(e.save_text(current), Some("乙"));
    }
    assert_eq!(e.finish_save(current, Some(current.bytes())), SaveStatus::Saved);
    assert!(!e.is_dirty());
    assert!(other.is_dirty());
    assert_eq!(other.save_text(foreign), Some("丙"));
}

#[test]
fn save_rejects_inexact_byte_counts_and_consumes_failed_requests() {
    let mut e = ed("");
    assert!(e.insert_str("中"));
    for count in [None, Some(0), Some(2), Some(4)] {
        let ticket = e.begin_save().unwrap();
        assert_eq!(ticket.bytes(), 3);
        assert_eq!(e.finish_save(ticket, count), SaveStatus::Failed);
        assert_eq!(e.finish_save(ticket, Some(3)), SaveStatus::Stale);
        assert!(e.is_dirty());
        assert_eq!(e.text(), "中");
    }
    assert!(e.undo());
    assert!(!e.is_dirty());
}

#[test]
fn save_empty_document_requires_explicit_zero_byte_confirmation() {
    let mut e = ed("x");
    assert!(e.backspace());
    let failed = e.begin_save().unwrap();
    assert_eq!(e.finish_save(failed, None), SaveStatus::Failed);
    assert!(e.is_dirty());
    let retry = e.begin_save().unwrap();
    assert_eq!(e.save_text(retry), Some(""));
    assert_eq!(retry.bytes(), 0);
    assert_eq!(e.finish_save(retry, Some(0)), SaveStatus::Saved);
    assert!(!e.is_dirty());
    assert!(e.undo());
    assert_eq!(e.text(), "x");
    assert!(e.is_dirty());
}

// 除了错误提示，拒绝操作不能改动可观察状态，尤其不能提前丢弃重做分支。
fn assert_rejected(e: &mut Editor, op: impl FnOnce(&mut Editor) -> bool, notice: &str) {
    let text = e.text().to_owned();
    let selection = e.selection();
    let clip = e.clip.text().to_owned();
    let history = (e.hist.rev, e.hist.saved_rev, e.hist.cursor, e.hist.len, e.hist.arena_used);
    assert!(!op(e));
    assert_eq!(e.text(), text);
    assert_eq!(e.selection(), selection);
    assert_eq!(e.clip.text(), clip);
    assert_eq!(history, (e.hist.rev, e.hist.saved_rev, e.hist.cursor, e.hist.len, e.hist.arena_used));
    assert!(e.notice.is_some_and(|msg| msg.contains(notice)), "{:?}", e.notice);
}

#[test]
fn clipboard_limits_preserve_whole_selection_and_previous_clip() {
    for text in ["x".repeat(511), "x".repeat(512), "x".repeat(509) + "中"] {
        let mut e = ed(&text);
        e.select_all();
        assert!(e.cut());
        assert_eq!(e.clip.text(), text);
        assert_eq!(e.text(), "");
        assert!(e.undo());
        assert_eq!(e.text(), text);
        assert!(e.redo());
        assert!(e.paste());
        assert_eq!(e.text(), text);
    }
    for text in ["x".repeat(513), "x".repeat(511) + "中", "x".repeat(2048), "x".repeat(2049)] {
        let mut e = ed(&text);
        e.clip.set("旧");
        e.set_selection(text.len(), 0);
        assert_rejected(&mut e, Editor::copy, "剪贴板");
        assert_rejected(&mut e, Editor::cut, "剪贴板");
        assert!(e.handle_byte(0x18)); // Ctrl+X 已处理，内容未修改
        assert_eq!(e.text(), text);
        assert_eq!(e.clip.text(), "旧");
        assert_eq!(e.selected_text(), text);
        assert!(!e.is_dirty());
    }
}

#[test]
fn history_limits_never_undo_an_old_edit_on_new_text() {
    for bytes in [2048, 2049] {
        let original = "x".repeat(bytes - 1) + "Z";
        let mut e = ed(&original);
        e.set_caret(0);
        assert!(e.insert_str("A"));
        let before = e.text().to_owned();
        e.set_selection(0, bytes);
        if bytes == 2048 {
            assert!(e.delete_forward());
            assert_eq!(e.text(), "Z");
            assert!(e.undo());
            assert_eq!(e.text(), before);
            assert!(e.is_dirty());
            assert!(e.redo());
            assert_eq!(e.text(), "Z");
        } else {
            assert_rejected(&mut e, Editor::delete_forward, "撤销");
            assert_rejected(&mut e, Editor::backspace, "撤销");
            assert_rejected(&mut e, Editor::delete_line, "撤销");
            assert_rejected(&mut e, Editor::cut, "剪贴板");
            assert!(e.handle_ui_key(UI_DELETE));
            assert_eq!(e.text(), before);
            assert!(e.undo());
            assert_eq!(e.text(), original);
            assert!(!e.is_dirty());
            assert!(e.redo());
            assert_eq!(e.text(), before);
        }
    }
}

#[test]
fn replacement_budgets_both_sides_before_discarding_redo() {
    let text = "a".repeat(2046);
    let mut e = ed(&text);
    assert!(e.insert_char('Z'));
    e.mark_saved();
    assert!(e.undo());
    e.select_all();
    e.clip.set("中");
    assert_rejected(&mut e, Editor::paste, "撤销");
    assert_rejected(&mut e, |e| e.insert_str("中"), "撤销");
    assert!(e.redo());
    assert_eq!(e.text(), format!("{text}Z"));
    assert!(!e.is_dirty());
    e.set_selection(0, 2045);
    assert!(e.paste());
    assert_eq!(e.text(), "中aZ");
    assert!(e.undo());
    assert_eq!(e.text(), format!("{text}Z"));
    assert!(!e.is_dirty());

    let mut e = ed("");
    assert_rejected(&mut e, |e| e.insert_str(&"x".repeat(2049)), "撤销");
    assert!(e.insert_str(&"x".repeat(2048)));
    assert!(e.undo());
    assert_eq!(e.text(), "");
}

fn replace_setup(text: &str, query: &str, replacement: &str) -> Editor {
    let mut e = ed(text);
    e.open_find(true);
    press_str(&mut e, query);
    assert!(e.handle_byte(0x09));
    press_str(&mut e, replacement);
    e
}

#[test]
fn replace_all_rejects_whole_group_on_each_capacity_limit() {
    let mut e = replace_setup(&"x".repeat(97), "x", "y");
    assert_rejected(&mut e, Editor::replace_all, "撤销");
    let mut e = replace_setup(&"x".repeat(33), "x", &"z".repeat(62));
    assert_rejected(&mut e, Editor::replace_all, "撤销");
    let mut e = replace_setup(&("a".repeat(BUF_CAP - 3) + "xx"), "x", "xx");
    assert_rejected(&mut e, Editor::replace_all, "上限");
}

#[test]
fn group_undo_is_complete_across_history_compaction() {
    let mut e = ed(&"x".repeat(96));
    assert!(e.insert_str(&"a".repeat(1900)));
    let before = e.text().to_owned();
    e.mark_saved();
    e.open_find(true);
    press_str(&mut e, "x");
    assert!(e.handle_byte(0x09));
    press_str(&mut e, "YZ");
    assert!(e.replace_all());
    let after = "YZ".repeat(96) + &"a".repeat(1900);
    assert_eq!(e.text(), after);
    assert!(e.undo());
    assert_eq!(e.text(), before);
    assert!(!e.is_dirty());
    assert!(e.redo());
    assert_eq!(e.text(), after);
    // 第 97 条挤掉旧组时，不能留下只有后半组可撤销的状态。
    assert!(e.insert_char('!'));
    assert!(e.undo());
    assert_eq!(e.text(), after);
    assert!(!e.can_undo());
}

#[test]
fn multiline_commands_either_fit_as_a_group_or_leave_all_lines_alone() {
    let mut e = ed(&("a".repeat(BUF_CAP - 6) + "\nb"));
    e.select_all();
    assert_rejected(&mut e, Editor::tab, "上限");
    let mut e = ed(&" a\n".repeat(97));
    e.select_all();
    assert_rejected(&mut e, Editor::tab, "撤销");
    assert_rejected(&mut e, Editor::outdent, "撤销");
}

#[test]
fn only_changed_lines_consume_undo_slots_and_adjacent_groups_stay_separate() {
    let original = "中\n".repeat(100) + "\tfirst\n   last";
    let mut e = ed(&original);
    e.set_selection(original.len(), 0);
    let before = e.selection();
    assert!(e.outdent());
    let stripped = "中\n".repeat(100) + "first\nlast";
    assert_eq!(e.text(), stripped);
    assert_eq!(e.hist.len, 2);
    e.mark_saved();
    e.set_selection(stripped.len(), "中\n".len() * 100);
    let selected = e.selection();
    assert!(e.tab());
    let indented = e.text().to_owned();
    assert!(e.undo());
    assert_eq!(e.text(), stripped);
    assert_eq!(e.selection(), selected);
    assert!(!e.is_dirty());
    assert!(e.undo());
    assert_eq!(e.text(), original);
    assert_eq!(e.selection(), before);
    assert!(e.redo() && e.redo());
    assert_eq!(e.text(), indented);
}

#[test]
fn replace_all_uses_original_word_boundaries_and_exact_arena_budget() {
    let mut e = replace_setup("... 中 ..", ".", "x");
    e.toggle_find_word();
    assert_eq!(e.find.total, 5);
    assert!(e.replace_all());
    assert_eq!(e.text(), "xxx 中 xx");
    assert!(e.undo());
    assert_eq!(e.text(), "... 中 ..");
    assert!(e.redo());
    assert_eq!(e.text(), "xxx 中 xx");

    let text = "X".repeat(32);
    let mut e = replace_setup(&text, "x", &"y".repeat(63));
    assert!(e.replace_all());
    assert_eq!(e.hist.arena_used as usize, crate::HIST_ARENA);
    assert!(e.undo());
    assert_eq!(e.text(), text);
    assert!(e.redo());
    assert_eq!(e.text(), "y".repeat(32 * 63));
}

#[test]
fn rejected_group_and_empty_paste_preserve_redo_and_notice() {
    let original = "x".repeat(97);
    let mut e = ed(&original);
    assert!(e.insert_char('!'));
    e.mark_saved();
    assert!(e.undo());
    e.open_find(true);
    press_str(&mut e, "x\ty");
    assert_rejected(&mut e, Editor::replace_all, "撤销");
    e.close_find();
    e.notice = Some("撤销历史容量不足");
    assert!(!e.handle_byte(0x16));
    assert_eq!(e.notice, Some("撤销历史容量不足"));
    assert!(e.redo());
    assert_eq!(e.text(), original + "!");
    assert!(!e.is_dirty());
}

#[test]
fn select_word_and_line_for_mouse_clicks() {
    let mut e = ed("foo bar_baz\nsecond");
    assert!(e.select_word_at(5));
    assert_eq!(e.selected_text(), "bar_baz");
    assert!(e.select_word_at(0));
    assert_eq!(e.selected_text(), "foo");
    assert!(e.select_line_at(3));
    assert_eq!(e.selected_text(), "foo bar_baz");
    assert!(e.select_line_at(12));
    assert_eq!(e.selected_text(), "second");
}

#[test]
fn find_next_prev_wraps_and_counts() {
    let mut e = ed("ab ab ab");
    e.set_caret(0);
    assert!(e.handle_byte(0x06)); // Ctrl+F
    assert!(e.find.open);
    press_str(&mut e, "ab");
    assert_eq!(e.find.total, 3);
    assert_eq!(e.find.index, 1);
    assert_eq!(e.selected_text(), "ab");
    assert_eq!(e.sel.ordered(), (0, 2));
    assert!(e.handle_byte(0x0D));
    assert_eq!(e.sel.ordered(), (3, 5));
    assert_eq!(e.find.index, 2);
    assert!(e.find_next());
    assert_eq!(e.sel.ordered(), (6, 8));
    assert_eq!(e.find.index, 3);
    assert!(e.find_next());
    assert_eq!(e.sel.ordered(), (0, 2)); // 回绕
    assert!(e.find_prev());
    assert_eq!(e.sel.ordered(), (6, 8));
    assert!(e.handle_byte(0x1B)); // Esc 关闭
    assert!(!e.find.open);
}

#[test]
fn find_prefills_selection_and_reports_no_match() {
    let mut e = ed("alpha beta alpha");
    e.select_word_at(0);
    e.open_find(false);
    assert_eq!(e.find.query(), "alpha");
    assert!(!e.find.open || e.sel.ordered() == (11, 16) || e.sel.ordered() == (0, 5));
    // 查询不存在的串
    let mut e = ed("abc");
    e.open_find(false);
    press_str(&mut e, "zz");
    assert_eq!(e.find.total, 0);
    assert!(e.find.current.is_none());
    assert_eq!(e.notice, Some("未找到匹配"));
}

#[test]
fn text_input_keeps_typing_groups_and_individual_confirmations() {
    let mut e = ed("");
    press_str(&mut e, "ab");
    assert!(e.commit_text("x"));
    assert!(e.commit_text("y"));
    press_str(&mut e, "cd");
    assert_eq!(e.text(), "abxycd");
    for expected in ["abxy", "abx", "ab", ""] {
        assert!(e.undo());
        assert_eq!(e.text(), expected);
    }
    assert!(!e.undo());
    assert!(e.redo());
    e.select_all();
    assert!(e.commit_text("中e\u{301}"));
    assert_eq!(e.text(), "中e\u{301}");
    assert!(!e.redo());
    assert!(e.undo());
    assert_eq!(e.selected_text(), "ab");
}

#[test]
fn text_input_checks_field_capacity_in_utf8_bytes_before_accepting() {
    let mut e = ed("base");
    e.open_find(true);
    for replace in [false, true] {
        if replace {
            assert!(e.handle_byte(b'\t'));
        }
        press_str(&mut e, &"a".repeat(crate::FIND_CAP - 2));
        let before = (e.find.query().to_owned(), e.find.replacement().to_owned());
        assert_rejected(&mut e, |e| e.commit_text("时"), "过长");
        assert_eq!((e.find.query(), e.find.replacement()), (before.0.as_str(), before.1.as_str()));
        assert!(e.handle_byte(0x7f));
        assert!(e.commit_text("时"));
        let full = "a".repeat(crate::FIND_CAP - 3) + "时";
        assert!(e.handle_byte(b'!')); // 拒绝写入，但仍要重绘错误提示。
        assert_eq!(e.notice, Some("查找或替换内容过长"));
        assert_eq!(e.find.query(), full);
        if replace {
            assert_eq!(e.find.replacement(), full);
        } else {
            assert_eq!(e.find.replacement(), "");
        }
    }
    assert_eq!(e.text(), "base");
    assert!(!e.undo());
}

#[test]
fn text_input_rejection_preserves_the_redo_branch_and_read_only_page() {
    let mut e = ed(&"a".repeat(crate::HIST_ARENA - 2));
    assert!(e.handle_byte(b'!'));
    assert!(e.undo());
    e.select_all();
    assert!(!e.commit_text(""));
    assert_rejected(&mut e, |e| e.commit_text("是"), "撤销历史容量不足");
    assert!(e.redo());
    assert!(e.text().ends_with('!'));
    e.load_paged_window("abc", 0, 0, true, 3, true);
    assert_rejected(&mut e, |e| e.commit_text("是"), "只读");
    assert!(!e.handle_byte(b'!'));
    assert_eq!(e.text(), "abc");
}

#[test]
fn find_typing_does_not_edit_document() {
    let mut e = ed("hello");
    e.open_find(false);
    press_str(&mut e, "ll");
    assert_eq!(e.text(), "hello");
    assert_eq!(e.find.query(), "ll");
    assert_eq!(e.selected_text(), "ll");
}

#[test]
fn replace_current_rechecks_the_match_after_undo() {
    let mut e = ed("A");
    assert!(e.select_all());
    assert!(e.insert_str("B"));
    e.open_find(true);
    press_str(&mut e, "B\tC");
    assert_eq!(e.selected_text(), "B");
    assert!(e.undo());
    assert_eq!(e.selected_text(), "A");
    // 撤销恢复了相同位置的选区，但这里已经不是原来的匹配。
    assert_rejected(&mut e, Editor::replace_current, "未找到匹配");
    assert_eq!(e.find.current, None);
    assert!(e.redo());
    assert_eq!(e.text(), "B");
}

#[test]
fn replace_current_and_replace_all_with_undo() {
    let mut e = ed("ab ab ab");
    e.set_caret(0);
    e.open_find(true);
    assert!(e.find.replace_mode);
    press_str(&mut e, "ab");
    assert!(e.handle_byte(0x09)); // Tab 切到替换字段
    assert_eq!(e.find.focus, 1);
    press_str(&mut e, "X");
    assert_eq!(e.find.replacement(), "X");
    assert_eq!(e.text(), "ab ab ab"); // 替换字段输入不改文档
    assert!(e.handle_byte(0x0D)); // 替换当前
    assert_eq!(e.text(), "X ab ab");
    assert!(e.handle_byte(0x0D));
    assert_eq!(e.text(), "X X ab");
    assert!(e.handle_byte(0x0D));
    assert_eq!(e.text(), "X X X");

    let mut e = ed("ab ab ab");
    e.open_find(true);
    press_str(&mut e, "ab");
    e.handle_byte(0x09);
    press_str(&mut e, "12");
    assert!(e.replace_all());
    assert_eq!(e.text(), "12 12 12");
    assert!(e.undo());
    assert_eq!(e.text(), "ab ab ab");
    assert!(e.redo());
    assert_eq!(e.text(), "12 12 12");
}

#[test]
fn find_helpers_on_slices() {
    let t = "one two one";
    assert_eq!(find_forward(t, "one", 0, t.len()), Some(0));
    assert_eq!(find_forward(t, "one", 1, t.len()), Some(8));
    assert_eq!(find_forward(t, "one", 9, t.len()), None);
    assert_eq!(find_backward(t, "one", 0, 8), Some(0));
    assert_eq!(find_backward(t, "one", 0, t.len()), Some(8));
    assert_eq!(count_matches(t, "one"), 2);
    assert_eq!(count_matches(t, ""), 0);
    let mut out = [(0u16, 0u16); 4];
    assert_eq!(line_matches("xabxab", "ab", &mut out), 2);
    assert_eq!(out[0], (1, 3));
    assert_eq!(out[1], (4, 6));
}

#[test]
fn page_keys_move_by_page_rows() {
    let mut e = ed("0\n1\n2\n3\n4\n5\n6\n7\n8\n9");
    e.page_rows = 4;
    e.set_caret(0);
    assert!(e.handle_ui_key(UI_PAGE_DOWN));
    assert_eq!(e.cursor_line(), 4);
    assert!(e.handle_ui_key(UI_PAGE_DOWN));
    assert_eq!(e.cursor_line(), 8);
    assert!(e.handle_ui_key(UI_PAGE_UP));
    assert_eq!(e.cursor_line(), 4);
    // Delete 键
    e.set_caret(e.line_start(4));
    assert!(e.handle_ui_key(UI_DELETE));
    assert_eq!(e.line(4), "");
}

#[test]
fn scroll_and_cursor_visibility() {
    let text = (0..30)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let mut e = ed(&text);
    e.set_caret(0);
    e.ensure_cursor_visible(10);
    assert_eq!(e.scroll, 0);
    e.set_caret(e.byte_len());
    e.ensure_cursor_visible(10);
    assert_eq!(e.scroll as usize, e.line_count() - 10);
    assert!(e.scroll_by(3, 10));
    assert_eq!(e.scroll as usize, e.line_count() - 13);
    assert!(e.scroll_by(1000, 10));
    assert_eq!(e.scroll, 0);
}

#[test]
fn capacity_limit_is_reported_not_silently_dropped() {
    let mut e = ed(&"x".repeat(BUF_CAP));
    assert_eq!(e.cursor() as usize, BUF_CAP);
    assert!(!e.insert_char('y'));
    assert!(e.handle_byte(b'y')); // 宿主需要刷新错误提示
    assert_eq!(e.byte_len(), BUF_CAP);
    assert!(e.notice.unwrap_or("").contains("上限"));
}

#[test]
fn set_caret_snaps_to_utf8_boundary() {
    let mut e = ed("你好");
    e.set_caret(4); // “好”的中间
    assert_eq!(e.cursor(), 3);
    e.set_caret(99);
    assert_eq!(e.cursor(), 6);
    e.extend_to(2); // 吸附到 0
    assert_eq!(e.selection().head, 0);
    assert_eq!(e.selection().anchor, 6);
}

#[test]
fn select_all_and_insert_replaces() {
    let mut e = ed("hello");
    e.select_all();
    assert_eq!(e.selected_text(), "hello");
    assert!(e.handle_byte(b'x'));
    assert_eq!(e.text(), "x");
    assert!(e.undo());
    assert_eq!(e.text(), "hello");
    assert_eq!(e.selected_text(), "hello");
}

#[test]
fn ui_keys_ignored_while_find_panel_open() {
    let mut e = ed("ab\ncd");
    e.open_find(false);
    assert!(!e.handle_ui_key(UI_DOWN));
    assert!(!e.handle_ui_key(UI_RIGHT));
    assert!(e.sel.is_empty());
}

#[test]
fn find_options_toggle_case_and_whole_word() {
    let mut e = ed("Foo foo food foo_bar");
    e.open_find(false);
    press_str(&mut e, "foo");
    assert_eq!(e.find.total, 4); // 默认忽略大小写
    assert_eq!(e.sel.ordered(), (0, 3));
    assert!(e.toggle_find_word());
    assert_eq!(e.find.total, 2); // 整词：Foo / foo
    assert!(e.toggle_find_case());
    assert_eq!(e.find.total, 1); // 再区分大小写：只剩 foo
    assert_eq!(e.sel.ordered(), (4, 7));
    assert!(e.toggle_find_word());
    assert_eq!(e.find.total, 3); // 取消整词、保持区分大小写：foo / food / foo_bar
    let opts = FindOptions {
        case_sensitive: false,
        whole_word: true,
    };
    assert_eq!(crate::find::count_matches_opts("Foo foo food", "foo", opts), 2);
    let mut out = [(0u16, 0u16); 8];
    assert_eq!(
        crate::find::line_matches_opts("Foo foo food", "foo", opts, &mut out),
        2
    );
}

fn kinds_of<'a>(line: &'a str, lang: Lang, state: &mut HighlightState, toks: &mut [Token]) -> Vec<(u8, &'a str)> {
    let n = tokenize_line(line, lang, state, toks);
    toks[..n].iter().map(|t| (t.kind, &line[t.start as usize..t.end as usize])).collect()
}

#[test]
fn highlight_rust_line_tokens() {
    let mut st = HighlightState::new();
    let mut toks = [Token::EMPTY; 32];
    let line = "pub fn add(x: i32) -> i32 { \"ok\" } // note";
    let got = kinds_of(line, Lang::Rust, &mut st, &mut toks);
    assert!(got.contains(&(TOK_KEYWORD, "pub")));
    assert!(got.contains(&(TOK_KEYWORD, "fn")));
    assert!(got.contains(&(TOK_FUNCTION, "add")));
    assert!(got.contains(&(TOK_TYPE, "i32")));
    assert!(got.contains(&(TOK_STRING, "\"ok\"")));
    assert!(got.contains(&(TOK_COMMENT, "// note")));
    // 文档注释单独着色；属性整体着色。
    let got = kinds_of("/// docs", Lang::Rust, &mut st, &mut toks);
    assert_eq!(got, vec![(TOK_DOC, "/// docs")]);
    let got = kinds_of("#[derive(Clone)]", Lang::Rust, &mut st, &mut toks);
    assert_eq!(got[0].1, "#[derive(Clone)]");
}

#[test]
fn highlight_multiline_state_python_and_rust() {
    let mut st = HighlightState::new();
    let mut toks = [Token::EMPTY; 16];
    let got = kinds_of("\"\"\"doc start", Lang::Python, &mut st, &mut toks);
    assert_eq!(got[0].0, TOK_STRING);
    assert_eq!(st.triple_quote, b'"');
    let got = kinds_of("still doc\"\"\" x = 42", Lang::Python, &mut st, &mut toks);
    assert_eq!(got[0].0, TOK_STRING);
    assert!(got.contains(&(TOK_NUMBER, "42")));
    assert_eq!(st.triple_quote, 0);

    let mut st = HighlightState::new();
    let got = kinds_of("/* start", Lang::Rust, &mut st, &mut toks);
    assert_eq!(got[0].0, TOK_COMMENT);
    assert!(st.block_comment);
    let got = kinds_of("end */ let x = 1;", Lang::Rust, &mut st, &mut toks);
    assert!(got.contains(&(TOK_COMMENT, "end */")));
    assert!(got.contains(&(TOK_KEYWORD, "let")));
    assert!(!st.block_comment);
}

#[test]
fn highlight_json_toml_and_filename_detection() {
    let mut st = HighlightState::new();
    let mut toks = [Token::EMPTY; 32];
    let got = kinds_of("{\"name\": \"aurora\", \"n\": 7, \"ok\": true}", Lang::Json, &mut st, &mut toks);
    assert!(got.contains(&(TOK_PROPERTY, "\"name\"")));
    assert!(got.contains(&(TOK_STRING, "\"aurora\"")));
    assert!(got.contains(&(TOK_NUMBER, "7")));
    assert!(got.contains(&(TOK_KEYWORD, "true")));
    let got = kinds_of("name = \"demo\" # note", Lang::Toml, &mut st, &mut toks);
    assert!(got.contains(&(TOK_PROPERTY, "name")));
    assert!(got.contains(&(TOK_COMMENT, "# note")));
    assert_eq!(Lang::from_filename("kernel/src/main.rs"), Lang::Rust);
    assert_eq!(Lang::from_filename("README.md"), Lang::Markdown);
    assert_eq!(Lang::from_filename("app.ts"), Lang::JavaScript);
    assert_eq!(Lang::from_filename("Cargo.toml"), Lang::Toml);
    assert_eq!(Lang::from_filename("notes.txt"), Lang::Plain);
    assert_eq!(Lang::from_filename("README"), Lang::Plain);
}

#[test]
fn paged_window_navigation_requests_next_and_previous_pages() {
    let mut ed = Editor::new();
    ed.page_rows = 2;
    ed.load_paged_window("a\nb\nc\n", 0, 0, true, 100, false);
    assert!(ed.is_paged());
    assert_eq!(ed.line_count(), 4);
    assert_eq!(ed.paged_line_base(), Some(0));
    assert_eq!(ed.paged_base(), 0);
    // 向下翻页留在当前 8 KiB 窗口内。
    assert!(ed.handle_ui_key(UI_PAGE_DOWN));
    assert_eq!(ed.scroll, 2);
    assert!(ed.take_paged_request().is_none());
    // 越过窗口尾：请求从当前窗口末尾开始的下一页，行号连续推进。
    assert!(ed.handle_ui_key(UI_PAGE_DOWN));
    let req_opt = ed.take_paged_request();
    assert!(req_opt.is_some(), "next page request");
    let Some(req) = req_opt else { return; };
    assert_eq!(req.offset, 6);
    assert_eq!(req.line_base, 4);
    assert!(req.lines_known && !req.back && !req.align_start && !req.scroll_to_end);
    // 新页加载后滚到页首。
    ed.apply_paged_window("d\ne", 6, 4, true, 100, true, false, false);
    assert_eq!(ed.line_count(), 2);
    assert_eq!(ed.scroll, 0);
    assert_eq!(ed.paged_line_base(), Some(4));
    // PageUp 回到上一页：用压入的页起点回退，加载后滚到页尾保持连续。
    ed.handle_ui_key(UI_PAGE_UP);
    let back_opt = ed.take_paged_request();
    assert!(back_opt.is_some(), "back request");
    let Some(back) = back_opt else { return; };
    assert_eq!(back.offset, 0);
    assert_eq!(back.line_base, 0);
    assert!(back.back);
    ed.apply_paged_window("a\nb\nc\n", 0, 0, true, 100, true, true, false);
    assert_eq!(ed.scroll, 2);
}

#[test]
fn paged_mode_blocks_editing_find_and_supports_home_end() {
    let mut ed = Editor::new();
    ed.page_rows = 2;
    ed.load_paged_window("x\ny\nz\n", 20, 7, true, 10000, false);
    assert!(!ed.insert_str("A"));
    assert_eq!(ed.notice, Some("大文件只读浏览：不能编辑"));
    assert!(!ed.undo() && !ed.paste() && !ed.select_all());
    ed.open_find(false);
    assert!(!ed.find.open);
    assert_eq!(ed.notice, Some("大文件只读浏览：查找已禁用"));
    // Ctrl+End：从文件尾回读一页，起始字节向换行对齐且加载后滚到底。
    assert!(ed.handle_ui_key(UI_END | UI_CTRL));
    let end_opt = ed.take_paged_request();
    assert!(end_opt.is_some(), "end request");
    let Some(end) = end_opt else { return; };
    assert_eq!(end.offset, 10000 - BUF_CAP as u32);
    assert!(end.align_start && end.scroll_to_end && !end.lines_known);
    ed.apply_paged_window("tail\nend", 9000, 0, false, 10000, true, false, true);
    assert_eq!(ed.paged_line_base(), None);
    assert_eq!(ed.scroll, 0);
    // Ctrl+Home：直接请求文件首页。
    assert!(ed.handle_ui_key(UI_HOME | UI_CTRL));
    let home_opt = ed.take_paged_request();
    assert!(home_opt.is_some(), "home request");
    let Some(home) = home_opt else { return; };
    assert_eq!(home.offset, 0);
    assert!(home.lines_known && !home.back);
    // 小文件 load_text 会退出分页模式。
    ed.load_text("small");
    assert!(!ed.is_paged());
    assert_eq!(ed.text(), "small");
}
#[test]
fn grapheme_editing_and_hit_testing_are_atomic() {
    for cluster in ["中", "e\u{301}", "🇨🇳", "👩‍💻", "👩🏽‍💻", "क्ष", "\r\n"] {
        let mut ed = Editor::from_text(cluster);
        assert!(ed.backspace(), "{cluster:?}");
        assert_eq!(ed.text(), "", "{cluster:?}");
        assert!(ed.undo());
        assert!(ed.move_char(false, true));
        assert_eq!(ed.selected_text(), cluster);
        ed.set_caret(cluster.len() - 1);
        assert_eq!(ed.cursor(), 0);
        assert!(ed.move_char(true, false));
        assert_eq!(ed.cursor() as usize, cluster.len());
        ed.set_caret(0);
        assert!(ed.delete_forward());
        assert_eq!(ed.text(), "");
    }
    let mut ed = Editor::from_text("e\u{301}👩‍💻\n🇨🇳a");
    assert_eq!(ed.pos_at_col(0, 1), "e\u{301}".len());
    ed.set_caret(1);
    assert_eq!(ed.cursor(), 0);
    ed.extend_to(7);
    assert_eq!(ed.selected_text(), "e\u{301}");
    ed.set_caret(3);
    assert!(ed.move_vertical(1, false));
    assert_eq!(ed.cursor_col(), 1);
    assert_eq!(ed.cursor() as usize, ed.text().len() - 1);
}

#[test]
fn joins_created_by_edits_keep_caret_valid_even_after_redo() {
    let mut ed = Editor::from_text("\u{301}!");
    ed.set_caret(0);
    assert!(ed.insert_char('e'));
    assert_eq!(ed.cursor(), 3);
    assert!(ed.undo());
    assert_eq!(ed.text(), "\u{301}!");
    assert!(ed.redo());
    assert_eq!(ed.cursor(), 3);
    assert!(ed.backspace());
    assert_eq!(ed.text(), "!");
    let mut ed = Editor::from_text("🇨x🇳");
    ed.set_caret(4);
    assert!(ed.delete_forward());
    assert_eq!(ed.cursor(), 8);
    assert!(ed.undo());
    assert_eq!(ed.text(), "🇨x🇳");
}

#[test]
fn find_never_selects_or_replaces_half_a_grapheme() {
    let mut ed = Editor::from_text("e\u{301}e");
    ed.open_find(true);
    ed.find.set_query("e");
    assert!(ed.find_next());
    assert_eq!(ed.find.current, Some((3, 4)));
    assert_eq!(ed.find.total, 1);
    assert!(ed.replace_all());
    assert_eq!(ed.text(), "e\u{301}");
    ed.find.set_query("e\u{301}");
    assert!(ed.find.pop_char());
    assert_eq!(ed.find.query(), "");
}
