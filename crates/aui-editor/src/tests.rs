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
    assert!(e.handle_byte(0x13)); // Ctrl+S
    assert!(!e.is_dirty());
    press_str(&mut e, "e");
    assert!(e.is_dirty());
    assert!(e.undo());
    assert!(!e.is_dirty()); // 撤回保存点，圆点应消失
    assert!(e.redo());
    assert!(e.is_dirty());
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
fn find_typing_does_not_edit_document() {
    let mut e = ed("hello");
    e.open_find(false);
    press_str(&mut e, "ll");
    assert_eq!(e.text(), "hello");
    assert_eq!(e.find.query(), "ll");
    assert_eq!(e.selected_text(), "ll");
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
    assert!(!e.handle_byte(b'y'));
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
