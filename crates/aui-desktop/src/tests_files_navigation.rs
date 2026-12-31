//! 从桌面键盘入口验证文件列表，避免绕过焦点、弹层和文本输入分派。

use crate::{rect, App, Desktop, FileDir, FileEntry, FsSnapshot, FsSnapshotDir, FS_SORT_NAME};
use aui_editor::{
    UI_CTRL, UI_DELETE, UI_DOWN, UI_END, UI_HOME, UI_LEFT, UI_PAGE_DOWN, UI_PAGE_UP, UI_RIGHT,
    UI_SHIFT, UI_UP,
};
use aui_render::MemoryTarget;

const MOVES: [u8; 6] = [UI_UP, UI_DOWN, UI_HOME, UI_END, UI_PAGE_UP, UI_PAGE_DOWN];

fn selected(d: &Desktop, row: usize, stored: i16) {
    assert_eq!(d.files.selected_count(), 1);
    assert_eq!(d.files.sel, stored);
    assert!(d.files.row_is_selected(row));
    let top = d.files.scroll as usize;
    assert!((top..top + d.files_max_rows()).contains(&row));
}

#[test]
fn files_nav_mouse_then_keyboard_pages_zoom_and_edges() {
    let mut d = Desktop::new(1280, 800);
    d.files.zoom = 100;
    assert_eq!((d.files_max_rows(), d.files.visible_len()), (5, 6));
    let r = d.files_row_rect(1);
    d.on_click(r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2);
    selected(&d, 1, 1);
    d.on_ui_key(UI_UP);
    selected(&d, 0, 0);
    assert!(d.on_ui_key(UI_UP).is_empty());
    assert_eq!(d.files.dir, FileDir::Documents);
    d.on_ui_key(UI_PAGE_DOWN);
    selected(&d, 5, 5);
    assert_eq!(d.files.scroll, 1);
    assert!(d.on_ui_key(UI_DOWN).is_empty());
    assert!(d.on_ui_key(UI_PAGE_DOWN).is_empty());
    d.on_ui_key(UI_PAGE_UP);
    selected(&d, 0, 0);
    assert_eq!(d.files.scroll, 0);
    d.on_ui_key(UI_END);
    assert!(d.files.set_zoom_from_x(0, 0, 100));
    assert!(d.files_max_rows() >= d.files.visible_len());
    selected(&d, 5, 5);
    assert!(d.files.set_zoom_from_x(100, 0, 100));
    assert_eq!(d.files.scroll, 0);
    assert!(d.on_key(b'\r').is_empty(), "缩放后已不在视口内");
    assert!(!d.on_ui_key(UI_END).is_empty());
    selected(&d, 5, 5);
    assert!(d.take_editor_open_request().is_none());
}

#[test]
fn files_nav_snapshot_directory_filter_sort_and_single_open_request() {
    let mut d = Desktop::new(1280, 800);
    let mut snap = FsSnapshot::empty();
    snap.mounted = true;
    snap.read_only = true;
    let root = FileDir::Root.index();
    let docs = FileDir::Documents.index();
    let mut base = FsSnapshotDir::empty(root, root);
    assert!(base.push(FileEntry::from_fs("DOCS", true, 0, docs)));
    let mut dir = FsSnapshotDir::empty(docs, root);
    for name in [".hidden.txt", "a.txt", "spare.bin", "z.txt", "m.txt"] {
        assert!(dir.push(FileEntry::from_fs(name, false, 32, u8::MAX)));
    }
    snap.push_dir(base);
    snap.push_dir(dir);
    d.apply_fs_snapshot(&snap);
    d.files.open(FileDir::Root);
    assert!(d.on_key(b'\r').is_empty());
    d.on_ui_key(UI_DOWN);
    selected(&d, 0, 0);
    assert!(!d.on_key(b'\r').is_empty());
    assert_eq!(d.files.dir, FileDir::Documents);
    assert_eq!(d.files.selected_count(), 0);
    assert!(d.take_editor_open_request().is_none());

    d.files.show_hidden = true;
    d.on_ui_key(UI_HOME);
    selected(&d, 0, 0);
    d.files.show_hidden = false;
    assert!(d.on_key(b'\r').is_empty(), "隐藏的存储槽不能按第 0 行打开");
    d.on_ui_key(UI_DOWN);
    selected(&d, 0, 1);
    d.files.search_focus();
    for c in b"txt\r" {
        d.on_key(*c);
    }
    assert_eq!(d.files.visible_len(), 3);
    d.on_ui_key(UI_DOWN);
    d.on_ui_key(UI_DOWN);
    selected(&d, 1, 3);
    d.files.set_sort(FS_SORT_NAME); // 降序：z、[spare]、m、a、[.hidden]。
    assert!(d.on_key(b'\r').is_empty(), "排序清除选择后不得打开旧项");
    d.on_ui_key(UI_END);
    selected(&d, 2, 3);
    d.on_ui_key(UI_UP);
    selected(&d, 1, 2);
    assert!(!d.on_key(b'\r').is_empty());
    assert_eq!(d.focused_app(), Some(App::Editor));
    let req = d.take_editor_open_request().expect("文件只交给编辑器一次");
    assert_eq!((req.name(), req.docs), ("m.txt", true));
    assert!(d.take_editor_open_request().is_none());
    assert!(d.files.take_opened_request().is_none());
}

#[test]
fn files_nav_modifiers_other_keys_and_popups_do_not_pass_through() {
    let mut d = Desktop::new(1280, 800);
    d.on_ui_key(UI_HOME);
    d.on_ui_key(UI_DOWN);
    for key in MOVES {
        for modifier in [UI_SHIFT, UI_CTRL, UI_CTRL | UI_SHIFT] {
            assert!(d.on_ui_key(key | modifier).is_empty());
        }
    }
    for key in [UI_LEFT, UI_RIGHT, UI_DELETE] {
        assert!(d.on_ui_key(key).is_empty());
    }
    selected(&d, 1, 1);
    fn blocked(d: &mut Desktop) {
        assert!(d.on_ui_key(UI_DOWN).is_empty());
        assert!(d.on_key(b'\r').is_empty());
        assert_eq!(d.files.dir, FileDir::Documents);
        selected(d, 1, 1);
    }
    d.files.menu_open = true;
    blocked(&mut d);
    d.files.menu_open = false;
    d.files.more_open = true;
    blocked(&mut d);
    d.files.more_open = false;
    d.ctx.open = true;
    blocked(&mut d);
    d.ctx.open = false;
    d.launcher_open = true;
    blocked(&mut d);
    d.launcher_open = false;
    d.control_open = true;
    blocked(&mut d);
    d.control_open = false;
    d.ed_menu_open = 0;
    blocked(&mut d);
    d.ed_menu_open = -1;
    d.ed_help_open = true;
    blocked(&mut d);
    d.ed_help_open = false;
    d.wins[App::Files.index()].minimized = true;
    blocked(&mut d);
    d.wins[App::Files.index()].minimized = false;
    d.open_app(App::Terminal);
    d.on_ui_key(UI_END);
    d.on_key(b'\r');
    selected(&d, 1, 1);
    assert_eq!(d.files.dir, FileDir::Documents);
}

#[test]
fn files_nav_text_focus_owns_enter_and_blocks_movement() {
    let mut d = Desktop::new(1280, 800);
    d.on_ui_key(UI_HOME);
    d.files.search_focus();
    assert!(d.on_ui_key(UI_DOWN).is_empty());
    assert!(!d.on_key(b'\r').is_empty());
    assert!(!d.files.search_focus);
    selected(&d, 0, 0);
    assert!(d.files.rename_begin());
    assert!(d.on_ui_key(UI_END).is_empty());
    d.on_key(b'X');
    assert!(!d.on_key(b'\r').is_empty());
    assert!(!d.files.renaming);
    assert_eq!(d.files.notice_str(), "已重命名");
    d.on_ui_key(UI_HOME);
    d.files.path_edit_begin();
    assert!(d.on_ui_key(UI_PAGE_DOWN).is_empty());
    assert!(!d.on_key(b'\r').is_empty());
    assert!(!d.files.path_edit);
    assert_eq!(d.files.dir, FileDir::Documents);
    assert!(d.take_editor_open_request().is_none());
}

#[test]
fn files_nav_multiselect_trash_zero_height_and_empty_list() {
    let mut d = Desktop::new(1280, 800);
    d.on_ui_key(UI_HOME);
    assert!(d.files.toggle_row(1));
    assert_eq!(d.files.selected_count(), 2);
    assert!(d.on_key(b'\r').is_empty());
    assert_eq!(d.files.dir, FileDir::Documents);
    d.on_ui_key(UI_DOWN);
    selected(&d, 2, 2);
    d.files.sel = 0; // 主槽与唯一选中位不一致，不能误入目录。
    assert!(d.on_key(b'\r').is_empty());
    d.on_ui_key(UI_HOME);
    selected(&d, 0, 0);
    let old_h = d.wins[App::Files.index()].h;
    d.wins[App::Files.index()].h = 0;
    assert_eq!(d.files_max_rows(), 0);
    for key in MOVES {
        assert!(d.on_ui_key(key).is_empty());
    }
    assert!(d.on_key(b'\r').is_empty());
    d.wins[App::Files.index()].h = old_h;
    selected(&d, 0, 0);
    d.files.open(FileDir::Trash);
    let count = d.files.trash_len;
    d.on_ui_key(UI_DOWN);
    selected(&d, 0, 0);
    assert!(d.on_key(b'\r').is_empty());
    assert!(d.files.is_trash());
    assert_eq!(d.files.trash_len, count);
    assert!(d.take_files_action().is_none());
    d.apply_fs_snapshot(&FsSnapshot::empty());
    assert_eq!(d.files.visible_len(), 0);
    for key in MOVES {
        assert!(d.on_ui_key(key).is_empty());
    }
    assert!(d.on_key(b'\r').is_empty());
    assert_eq!((d.files.sel, d.files.scroll), (-1, 0));
    assert!(d.take_editor_open_request().is_none());
}

#[test]
fn files_nav_damage_matches_full_render_after_scroll_and_selection() {
    let mut d = Desktop::new(1280, 800);
    d.tick(Some(5_000_000));
    d.set_hardware_cursor(true);
    d.files.zoom = 100;
    let (w, h) = d.screen();
    let full = rect(0, 0, w, h);
    let mut frame = vec![0; w as usize * h as usize];
    d.render(&mut MemoryTarget::new(&mut frame, w, h, w as usize), full);
    for key in [UI_END, UI_UP, UI_HOME, UI_DOWN, UI_PAGE_DOWN, UI_PAGE_UP] {
        let update = d.on_ui_key(key);
        assert_eq!(update.len(), 1);
        let dirty = update.get(0).unwrap();
        assert_eq!(dirty, d.content_rect(App::Files));
        assert_ne!(dirty, full);
        let mut expected = vec![0; frame.len()];
        d.render(
            &mut MemoryTarget::new(&mut expected, w, h, w as usize),
            full,
        );
        assert!(frame != expected, "选择变化必须可见");
        d.render(&mut MemoryTarget::new(&mut frame, w, h, w as usize), dirty);
        assert!(frame == expected, "按键 {key:#x} 后局部重绘与全屏不符");
    }
}
