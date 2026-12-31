//! 文件列表的语义查询、真实输入入口与旧节点拒绝。

use crate::{
    rect_contains,
    settings_access::UI_TAB,
    App, Desktop, FileDir, FileEntry, FileNode,
    FileNodeAction::{Activate, Focus},
    FsSnapshot, FsSnapshotDir, FS_SORT_NAME,
};
use aui_core::Role;
use aui_editor::{UI_CTRL, UI_SHIFT};

fn nodes(d: &Desktop) -> Vec<FileNode> {
    let mut out = Vec::new();
    d.files_nodes(|n| out.push(n));
    out
}

fn focused(d: &Desktop) -> FileNode {
    let mut all = nodes(d).into_iter().filter(|n| n.focused);
    let node = all.next().expect("应有可见主选项");
    assert!(node.enabled && node.selected && all.next().is_none());
    node
}

fn snapshot() -> FsSnapshot {
    let mut snap = FsSnapshot::empty();
    snap.mounted = true;
    snap.read_only = true;
    let mut docs = FsSnapshotDir::empty(FileDir::Documents.index(), FileDir::Root.index());
    for name in [".hidden.txt", "a.txt", "b.txt", "z.txt"] {
        assert!(docs.push(FileEntry::from_fs(name, false, 32, u8::MAX)));
    }
    snap.push_dir(docs);
    snap
}

#[test]
fn files_nodes_match_row_hits_and_scroll_clipping() {
    let mut d = Desktop::new(1280, 800);
    d.files.zoom = 100;
    let page = nodes(&d);
    assert_eq!(page.len(), 5);
    let n = page[0];
    assert_eq!(n.parent.role, Role::List);
    assert_eq!(n.info.label, "文件夹");
    assert_eq!(n.name(), "内核文档");
    assert_eq!(n.actions, &[Focus]);
    assert!(!n.focused && !n.selected);
    let row = d.files_row_rect(0);
    let x = row.origin.x.0 + 34;
    let y = row.origin.y.0 + row.h.0 / 2;
    let rail = d.files_scroll_rail().origin.x.0;
    assert!(!rect_contains(n.bounds, x - 1, y));
    assert!(rect_contains(n.bounds, x, y));
    assert!(rect_contains(n.bounds, rail - 1, y));
    assert!(!rect_contains(n.bounds, rail, y));
    assert!(!rect_contains(n.bounds, x, row.origin.y.0 + row.h.0));
    d.on_click(x, y);
    assert_eq!(focused(&d).id, n.id);
    d.on_click(x - 1, y); // 复选框取消选择，不进入目录。
    assert_eq!(d.files.selected_count(), 0);
    assert_eq!(d.files.dir, FileDir::Documents);
    d.files_action(n.id, Focus);
    d.files.scroll = 1;
    assert_eq!(nodes(&d)[0].id, page[1].id);
    assert!(d.files_action(n.id, Focus).is_empty());
    assert!(d.files_action(n.id, Activate).is_empty());
    assert_eq!(d.files.scroll, 1);
    d.files.show_checkboxes = false;
    d.files.zoom = 0;
    d.files.scroll = 0;
    assert_eq!(nodes(&d)[0].bounds, d.files_row_rect(0));
    d.wins[App::Files.index()].h = 0;
    assert!(nodes(&d).is_empty());
}

#[test]
fn files_tab_wraps_and_restores_without_passing_through() {
    let mut d = Desktop::new(1280, 800);
    d.files.zoom = 100;
    assert!(!d.on_key(b'\t').is_empty());
    let first = focused(&d);
    assert_eq!(first, nodes(&d)[0]);
    assert!(!d.on_ui_key(UI_TAB | UI_SHIFT).is_empty());
    assert_eq!(focused(&d).name(), "README.md");
    assert_eq!(d.files.scroll, 1);
    d.on_ui_key(UI_TAB);
    assert_eq!(d.files.scroll, 0);
    assert_eq!(focused(&d), first);
    assert!(d.on_ui_key(UI_TAB | UI_CTRL).is_empty());
    assert_eq!(focused(&d), first);

    fn blocked(d: &mut Desktop, first: FileNode) {
        let list = nodes(d);
        assert!(list[0].selected);
        assert!(list
            .iter()
            .all(|n| !n.enabled && !n.focused && n.actions.is_empty()));
        assert!(d.files_action(list[1].id, Focus).is_empty());
        assert!(d.files_action(first.id, Activate).is_empty());
        assert_eq!(d.files.dir, FileDir::Documents);
        assert_eq!(d.files.sel, 0);
    }
    for layer in 0..6 {
        match layer {
            0 => d.files.more_open = true,
            1 => d.files.menu_open = true,
            2 => d.launcher_open = true,
            3 => d.files.search_focus(),
            4 => d.files.path_edit_begin(),
            _ => assert!(d.files.rename_begin()),
        }
        blocked(&mut d, first);
        assert!(d.on_key(b'\t').is_empty());
        assert!(d.on_ui_key(UI_TAB | UI_SHIFT).is_empty());
        d.on_key(0x1b);
        assert_eq!(focused(&d), first);
    }
    d.open_app(App::Terminal);
    blocked(&mut d, first);
    d.open_app(App::Files);
    assert_eq!(focused(&d), first);
    d.wins[App::Files.index()].minimized = true;
    assert!(nodes(&d).is_empty());
    assert!(d.files_action(first.id, Activate).is_empty());
    d.open_app(App::Files);
    assert_eq!(focused(&d), first);
    d.close_app(App::Files);
    assert!(nodes(&d).is_empty());
}

#[test]
fn files_semantics_mouse_and_enter_open_same_filtered_file_once() {
    for route in 0..3 {
        let mut d = Desktop::new(1280, 800);
        d.apply_fs_snapshot(&snapshot());
        let list = nodes(&d);
        assert_eq!(
            list.iter().map(FileNode::name).collect::<Vec<_>>(),
            ["a.txt", "b.txt", "z.txt"]
        );
        let b = list[1];
        assert!(d.files_action(b.id, Activate).is_empty());
        let x = b.bounds.origin.x.0 + b.bounds.w.0 / 2;
        let y = b.bounds.origin.y.0 + b.bounds.h.0 / 2;
        match route {
            0 => {
                assert!(!d.files_action(b.id, Focus).is_empty());
                d.files_action(b.id, Focus);
            }
            1 => {
                d.on_key(b'\t');
                d.on_ui_key(UI_TAB);
            }
            _ => {
                d.on_click(x, y);
            }
        }
        assert_eq!(focused(&d).id, b.id);
        assert_eq!(focused(&d).actions, &[Focus, Activate]);
        assert_eq!(d.files.sel, 2);
        assert!(d.take_editor_open_request().is_none());
        let update = match route {
            0 => d.files_action(b.id, Activate),
            1 => d.on_key(b'\r'),
            _ => d.on_click(x, y),
        };
        assert!(!update.is_empty());
        assert_eq!(d.focused_app(), Some(App::Editor));
        assert!(d.files_action(b.id, Activate).is_empty());
        let req = d.take_editor_open_request().unwrap();
        assert_eq!((req.name(), req.docs), ("b.txt", true));
        assert!(d.take_editor_open_request().is_none());
        assert!(d.files.take_opened_request().is_none());
        assert!(d.take_files_action().is_none());
    }
}

#[test]
fn files_stale_ids_reject_snapshot_reuse_sort_and_filter() {
    let mut d = Desktop::new(1280, 800);
    let snap = snapshot();
    d.apply_fs_snapshot(&snap);
    let old = nodes(&d)[0];
    d.apply_fs_snapshot(&snap); // 名称、槽和其他元数据完全相同，仍是另一代。
    let fresh = nodes(&d)[0];
    assert_ne!(old.id, fresh.id);
    d.files_action(fresh.id, Focus);
    assert!(d.files_action(old.id, Activate).is_empty());
    d.files.set_sort(FS_SORT_NAME);
    let z = nodes(&d)[0];
    assert_eq!(z.name(), "z.txt");
    d.files_action(z.id, Focus);
    assert!(d.files_action(fresh.id, Focus).is_empty());
    assert!(d.files_action(fresh.id, Activate).is_empty());
    assert_eq!(focused(&d).id, z.id);
    d.files.search_focus();
    d.on_key(b'a');
    d.on_key(b'\r');
    assert_eq!(nodes(&d).len(), 1);
    d.on_ui_key(UI_TAB | UI_SHIFT);
    assert_eq!(focused(&d).name(), "a.txt");
    assert!(d.files_action(z.id, Focus).is_empty());
    assert!(d.files_action(z.id, Activate).is_empty());
    assert!(d.take_editor_open_request().is_none());
}

#[test]
fn files_activate_requires_single_selection_and_skips_trash() {
    let mut d = Desktop::new(1280, 800);
    let first = nodes(&d)[0];
    d.files_action(first.id, Focus);
    assert!(d.files.toggle_row(1));
    assert_eq!(nodes(&d).iter().filter(|n| n.selected).count(), 2);
    let second = focused(&d);
    assert_eq!(second.actions, &[Focus]);
    assert!(d.files_action(second.id, Activate).is_empty());
    d.files_action(first.id, Focus);
    assert_eq!(d.files.selected_count(), 1);
    assert!(!d.files_action(first.id, Activate).is_empty());
    assert_ne!(d.files.dir, FileDir::Documents);
    assert!(d.files_action(first.id, Focus).is_empty());
    d.files.open(FileDir::Trash);
    d.on_key(b'\t');
    let trash = focused(&d);
    assert_eq!(trash.actions, &[Focus]);
    assert!(d.files_action(trash.id, Activate).is_empty());
    assert!(d.files.is_trash());
    assert!(d.take_files_action().is_none());
    assert!(d.take_editor_open_request().is_none());
}
