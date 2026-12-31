use super::*;
use aui_editor::{SaveStatus, SaveTicket};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

fn volume() -> FsSnapshot {
    let mut snap = FsSnapshot::empty();
    snap.mounted = true;
    snap.read_only = false;
    let mut w = FsSnapshotDir::empty(FileDir::Usb.index(), FileDir::Root.index());
    w.writable = true;
    w.push(FileEntry::from_fs("NOTE0001.TXT", false, 3, u8::MAX));
    snap.push_dir(w);
    snap
}

fn draft(contents: &str) -> Desktop {
    let mut d = Desktop::new(1280, 800);
    d.apply_fs_snapshot(&volume());
    d.open_app(App::Editor);
    d.on_key(0x0e);
    if !contents.is_empty() {
        assert!(d.editor.insert_str(contents));
    }
    d
}

#[test]
fn save_new_file_reopens_exact_utf8_and_preserves_older_copies() {
    let base = std::env::temp_dir().canonicalize().unwrap();
    assert!(base.parent().is_some());
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = base.join(format!("aui-save-{}-{nonce}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    assert_eq!(dir.canonicalize().unwrap().parent(), Some(base.as_path()));
    let mut write_new = |req: &mut EditorSave<'_>| {
        let path = dir.join(req.name());
        let mut file = File::create_new(&path).map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => EditorSaveError::Exists,
            _ => EditorSaveError::Io,
        })?;
        file.write_all(req.bytes()).unwrap();
        file.sync_all().unwrap();
        drop(file);
        let mut reopened = File::open(path).unwrap();
        req.verify(req.bytes().len(), |buf| {
            reopened.read(&mut buf[..17]).map_err(|_| EditorSaveError::Io)
        })
    };
    File::create_new(dir.join("NOTE0001.TXT")).unwrap().write_all(b"old").unwrap();
    let initial = "中文\n".repeat(150);
    let mut d = draft(&initial);
    d.on_key(0x13);
    assert!(d.editor.is_dirty());
    assert!(d.service_editor_save(&mut write_new).is_some());
    assert!(!d.editor.is_dirty());
    assert_eq!(d.ed_file.name(), "NOTE0002.TXT");
    assert_eq!(d.editor.notice, Some("已另存到 /w"));
    assert!(d.editor_on_data_volume());
    assert!(d.service_editor_save(&mut write_new).is_none());
    d.on_key(0x13); // 同一保存点不再多占一个目录项。
    assert!(d.service_editor_save(&mut write_new).is_none());
    d.on_key(b'x');
    d.run_editor_menu_action(crate::editor_menu::EdMenuAction::Save);
    assert!(d.service_editor_save(&mut write_new).is_some());
    assert_eq!(d.ed_file.name(), "NOTE0003.TXT");
    assert!(!d.editor.is_dirty());
    d.on_key(0x0e);
    d.on_key(0x13);
    assert!(d.service_editor_save(&mut write_new).is_some());
    assert_eq!(d.ed_file.name(), "NOTE0004.TXT");
    assert_eq!(fs::read(dir.join("NOTE0001.TXT")).unwrap(), b"old");
    assert_eq!(fs::read_to_string(dir.join("NOTE0002.TXT")).unwrap(), initial);
    assert_eq!(fs::read_to_string(dir.join("NOTE0003.TXT")).unwrap(), format!("{initial}x"));
    assert_eq!(fs::read(dir.join("NOTE0004.TXT")).unwrap().len(), 0);
    for n in 1..=4 {
        fs::remove_file(dir.join(format!("NOTE000{n}.TXT"))).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}

#[test]
fn save_short_write_readback_mismatch_and_io_errors_keep_dirty() {
    let mut d = draft("note");
    for (written, mut readback) in [
        (3, "note".as_bytes()),
        (4, b"not"),
        (4, b"noXe"),
        (4, b"note!"),
    ] {
        d.on_key(0x13);
        d.service_editor_save(|req| req.verify(written, |buf| {
            readback.read(buf).map_err(|_| EditorSaveError::Io)
        })).unwrap();
        assert!(d.editor.is_dirty());
        assert_eq!(d.editor.text(), "note");
        assert_eq!(d.editor.notice, Some("保存失败：回读不一致"));
    }
    for outcome in [Err(EditorSaveError::NoSpace), Err(EditorSaveError::Io), Ok(())] {
        d.on_key(0x13);
        d.service_editor_save(|_| outcome).unwrap();
        assert!(d.editor.is_dirty(), "未校验的成功也要拒绝");
        assert_eq!(d.ed_file.name(), "未命名.txt");
    }
    d.on_key(0x13);
    d.apply_fs_snapshot(&FsSnapshot::empty());
    d.service_editor_save(|_| panic!("已经卸载")).unwrap();
    assert!(d.editor.is_dirty());
    d.on_key(0x13);
    assert!(d.service_editor_save(|_| panic!("未挂载")).is_none());
    d.apply_fs_snapshot(&volume());
    d.apply_editor_file(OpenFileRequest::EMPTY, "readonly");
    d.on_key(b'x');
    d.on_key(0x13);
    assert!(d.service_editor_save(|_| panic!("根卷只读")).is_none());
    assert!(d.editor.is_dirty());
}

#[test]
fn save_cannot_write_a_newer_queued_revision_or_another_document() {
    let mut d = draft("a");
    d.on_key(0x13);
    d.on_key(b'b');
    assert!(d.service_editor_save(|_| panic!("请求已过期")).is_none());
    assert_eq!(d.editor.text(), "ab");
    assert!(d.editor.is_dirty());
    d.on_key(0x13);
    d.on_key(0x0e);
    d.on_key(b'c');
    assert!(d.service_editor_save(|_| panic!("文档已切换")).is_none());
    assert!(d.editor.is_dirty());
}

fn reject_late_success(d: &mut Desktop, ticket: SaveTicket) {
    assert_eq!(
        d.editor.finish_save(ticket, Some(ticket.bytes())),
        SaveStatus::Stale
    );
    assert!(d.editor.is_dirty());
}

fn verify_queued_copy(d: &mut Desktop, mut expected: &[u8]) {
    d.service_editor_save(|req| {
        if req.name() == "NOTE0001.TXT" {
            return Err(EditorSaveError::Exists);
        }
        assert_eq!(req.bytes(), expected);
        req.verify(expected.len(), |buf| {
            expected.read(buf).map_err(|_| EditorSaveError::Io)
        })
    })
    .unwrap();
    assert!(!d.editor.is_dirty());
    assert_eq!(d.ed_file.name(), "NOTE0002.TXT");
    assert_eq!(d.editor.notice, Some("已另存到 /w"));
    assert!(d.service_editor_save(|_| panic!("重复写入")).is_none());
}

#[test]
fn save_menu_supersedes_shortcut_and_only_verified_copy_updates_title() {
    let mut d = draft("草稿");
    d.on_key(0x13);
    let old = d.editor_save_req.unwrap();
    d.run_editor_menu_action(crate::editor_menu::EdMenuAction::Save);
    let current = d.editor_save_req.unwrap();

    // 同一修订的快捷键回执先到，不能让菜单请求失效或提前改变标题。
    reject_late_success(&mut d, old);
    assert_eq!(d.ed_file.name(), "未命名.txt");
    assert_eq!(d.editor.save_text(current), Some("草稿"));
    verify_queued_copy(&mut d, "草稿".as_bytes());

    d.on_key(b'x');
    reject_late_success(&mut d, current);
    reject_late_success(&mut d, old);
    assert!(d.editor.undo());
    assert!(!d.editor.is_dirty());
}

#[test]
fn save_receipts_from_draft_and_failed_copy_cannot_consume_file_retry() {
    let mut d = draft("note");
    d.on_key(0x13);
    let draft_ticket = d.editor_save_req.unwrap();
    let w = FileDir::Usb.index();
    let target = d.files.activate_tree_file(w, 0).unwrap();
    d.open_target(target, w);
    assert!(d.editor_save_req.is_none());
    let req = d.take_editor_open_request().unwrap();
    d.apply_editor_file(req, "old");
    d.on_key(b'x');
    d.on_key(0x13);
    let first = d.editor_save_req.unwrap();

    // 两份文档都是首次编辑、首次请求且长度相同。
    assert_eq!(first.bytes(), draft_ticket.bytes());
    reject_late_success(&mut d, draft_ticket);
    d.service_editor_save(|_| Err(EditorSaveError::NoSpace))
        .unwrap();
    assert_eq!(d.editor.notice, Some("保存失败：空间不足"));
    d.on_key(0x13);
    reject_late_success(&mut d, first);
    assert_eq!(d.ed_file.name(), "NOTE0001.TXT");
    verify_queued_copy(&mut d, b"oldx");
}

#[test]
fn save_open_uses_source_slot_even_if_browsing_another_directory() {
    let mut d = draft("");
    let w = FileDir::Usb.index();
    d.files.open(FileDir::Root);
    let target = d.files.activate_tree_file(w, 0).unwrap();
    d.open_target(target, w);
    let req = d.take_editor_open_request().unwrap();
    assert!(d.editor_on_data_volume());
    assert_eq!(req.name(), "NOTE0001.TXT");
    d.apply_editor_file(req, "old");
    assert!(!d.ed_file.read_only);
    d.on_key(b'x');
    d.on_key(0x13);
    d.service_editor_save(|req| {
        assert_eq!(req.bytes(), b"oldx");
        Err(EditorSaveError::NoSpace)
    }).unwrap();
    assert!(d.editor.is_dirty());
    assert_eq!(d.editor.notice, Some("保存失败：空间不足"));
    d.on_key(0x0e);
    assert!(!d.editor_on_data_volume());
}
