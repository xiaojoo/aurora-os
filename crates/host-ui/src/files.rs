use std::collections::BTreeMap;

pub const KIND_DIR: i32 = 0;
pub const KIND_DOC: i32 = 1;
pub const KIND_IMAGE: i32 = 2;
pub const KIND_CODE: i32 = 3;
pub const KIND_TEXT: i32 = 4;
pub const KIND_BIN: i32 = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryData {
    pub name: String,
    pub kind: i32,
    pub size: String,
    pub date: String,
    /// Linux 风格的权限串,如 `drwxr-xr-x`、`-rw-r--r--`。
    pub perm: String,
}

/// 文件的默认权限串:二进制可执行,其余普通文件 rw-r--r--。
fn default_perm(kind: i32) -> &'static str {
    if kind == KIND_BIN {
        "-rwxr-xr-x"
    } else {
        "-rw-r--r--"
    }
}

impl EntryData {
    fn dir(name: &str, date: &str) -> Self {
        Self {
            name: name.to_string(),
            kind: KIND_DIR,
            size: "—".to_string(),
            date: date.to_string(),
            perm: "drwxr-xr-x".to_string(),
        }
    }

    fn file(name: &str, kind: i32, size: &str, date: &str) -> Self {
        Self {
            name: name.to_string(),
            kind,
            size: size.to_string(),
            date: date.to_string(),
            perm: default_perm(kind).to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenTarget {
    Directory(String),
    Editor,
    Photos,
    Browser,
    Music,
}

#[derive(Clone, Debug)]
pub struct TrashData {
    pub id: i32,
    pub entry: EntryData,
    pub origin: String,
    pub subtree: BTreeMap<String, Vec<EntryData>>,
}

#[derive(Clone, Debug)]
struct Clipboard {
    entries: Vec<EntryData>,
    source: String,
    cut: bool,
    tree: BTreeMap<String, Vec<EntryData>>,
}

#[derive(Debug)]
pub struct FileModel {
    tree: BTreeMap<String, Vec<EntryData>>,
    history: Vec<String>,
    index: usize,
    sort_key: i32,
    sort_ascending: bool,
    selected: Vec<String>,
    anchor: Option<usize>,
    trash: Vec<TrashData>,
    next_trash_id: i32,
    clipboard: Option<Clipboard>,
}

impl FileModel {
    pub fn new() -> Self {
        let mut tree = BTreeMap::new();
        tree.insert(
            "/".to_string(),
            vec![
                EntryData::dir("home", "今天"),
                EntryData::dir("dev", "今天"),
                EntryData::dir("boot", "11-21"),
                EntryData::dir("media", "今天"),
            ],
        );
        tree.insert("/home".to_string(), vec![EntryData::dir("aurora", "今天")]);
        tree.insert(
            "/home/aurora".to_string(),
            vec![
                EntryData::dir("Desktop", "今天"),
                EntryData::dir("Documents", "今天"),
                EntryData::dir("Downloads", "昨天"),
                EntryData::dir("Pictures", "11-24"),
                EntryData::dir("Music", "11-20"),
                EntryData::dir(".Trash", "今天"),
            ],
        );
        tree.insert(
            "/home/aurora/Desktop".to_string(),
            vec![
                EntryData::dir("项目资料", "昨天"),
                EntryData::file("待办.txt", KIND_TEXT, "1 KB", "今天"),
            ],
        );
        tree.insert(
            "/home/aurora/Desktop/项目资料".to_string(),
            vec![EntryData::file("需求说明.md", KIND_TEXT, "6 KB", "昨天")],
        );
        tree.insert(
            "/home/aurora/Documents".to_string(),
            vec![
                EntryData::dir("内核文档", "昨天"),
                EntryData::dir("设计稿", "今天"),
                EntryData::file("开发文档.docx", KIND_DOC, "2.1 MB", "今天"),
                EntryData::file("桌面截图.png", KIND_IMAGE, "860 KB", "11-24"),
                EntryData::file("main.rs", KIND_CODE, "18 KB", "今天"),
                EntryData::file("README.md", KIND_TEXT, "4 KB", "11-20"),
            ],
        );
        tree.insert(
            "/home/aurora/Documents/设计稿".to_string(),
            vec![
                EntryData::file("桌面设计稿.png", KIND_IMAGE, "1.2 MB", "今天"),
                EntryData::file("配色.md", KIND_TEXT, "3 KB", "昨天"),
            ],
        );
        tree.insert(
            "/home/aurora/Documents/内核文档".to_string(),
            vec![
                EntryData::file("ADR-0253.md", KIND_TEXT, "12 KB", "11-24"),
                EntryData::file("内存模型.md", KIND_TEXT, "28 KB", "11-22"),
                EntryData::file("lib.rs", KIND_CODE, "9 KB", "11-20"),
            ],
        );
        tree.insert(
            "/home/aurora/Downloads".to_string(),
            vec![
                EntryData::file("aurora-0.9.3.iso", KIND_BIN, "812 MB", "今天"),
                EntryData::file("报销单.pdf", KIND_DOC, "340 KB", "昨天"),
            ],
        );
        tree.insert(
            "/home/aurora/Pictures".to_string(),
            vec![
                EntryData::file("桌面截图.png", KIND_IMAGE, "860 KB", "11-24"),
                EntryData::file("壁纸.png", KIND_IMAGE, "2.4 MB", "11-18"),
            ],
        );
        tree.insert(
            "/home/aurora/Music".to_string(),
            vec![EntryData::file("Aurora.flac", KIND_BIN, "38 MB", "11-20")],
        );
        tree.insert(
            "/media/USB-DISK".to_string(),
            vec![
                EntryData::dir("资料", "今天"),
                EntryData::file("README.txt", KIND_TEXT, "2 KB", "今天"),
            ],
        );
        tree.insert("/home/aurora/.Trash".to_string(), Vec::new());

        Self {
            tree,
            history: vec!["/home/aurora/Documents".to_string()],
            index: 0,
            sort_key: 0,
            sort_ascending: true,
            selected: Vec::new(),
            anchor: None,
            trash: vec![
                TrashData {
                    id: 1,
                    entry: EntryData::file("旧文档.txt", KIND_TEXT, "8 KB", "昨天"),
                    origin: "/home/aurora/Documents".to_string(),
                    subtree: BTreeMap::new(),
                },
                TrashData {
                    id: 2,
                    entry: EntryData::file("截图 2026-11-27.png", KIND_IMAGE, "1.8 MB", "昨天"),
                    origin: "/home/aurora/Pictures".to_string(),
                    subtree: BTreeMap::new(),
                },
                TrashData {
                    id: 3,
                    entry: EntryData::dir("临时素材", "3 天前"),
                    origin: "/home/aurora/Documents".to_string(),
                    subtree: BTreeMap::new(),
                },
                TrashData {
                    id: 4,
                    entry: EntryData::file("会议记录.md", KIND_TEXT, "24 KB", "上周"),
                    origin: "/home/aurora/Documents".to_string(),
                    subtree: BTreeMap::new(),
                },
                TrashData {
                    id: 5,
                    entry: EntryData::file("旧版本.zip", KIND_BIN, "46 MB", "上周"),
                    origin: "/home/aurora/Downloads".to_string(),
                    subtree: BTreeMap::new(),
                },
            ],
            next_trash_id: 6,
            clipboard: None,
        }
    }

    pub fn current(&self) -> &str {
        &self.history[self.index]
    }

    pub fn entries(&self) -> Vec<EntryData> {
        let mut entries = self.tree.get(self.current()).cloned().unwrap_or_default();
        entries.sort_by(|a, b| {
            let dir_order = (b.kind == KIND_DIR).cmp(&(a.kind == KIND_DIR));
            if dir_order != std::cmp::Ordering::Equal {
                return dir_order;
            }
            let order = match self.sort_key {
                1 => size_rank(&a.size).cmp(&size_rank(&b.size)),
                2 => b.date.cmp(&a.date),
                _ => natural_cmp(&a.name, &b.name),
            };
            if self.sort_ascending {
                order
            } else {
                order.reverse()
            }
        });
        entries
    }

    pub fn selection(&self) -> Vec<bool> {
        self.entries()
            .iter()
            .map(|entry| self.selected.contains(&entry.name))
            .collect()
    }

    pub fn can_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_forward(&self) -> bool {
        self.index + 1 < self.history.len()
    }

    pub fn parent(&self) -> Option<String> {
        parent_path(self.current())
    }

    pub fn navigate(&mut self, path: &str) -> bool {
        let path = normalize_path(path);
        if !self.tree.contains_key(&path) {
            return false;
        }
        if path != self.current() {
            self.history.truncate(self.index + 1);
            self.history.push(path);
            self.index += 1;
        }
        self.clear_selection();
        true
    }

    pub fn back(&mut self) -> bool {
        if self.index == 0 {
            return false;
        }
        self.index -= 1;
        self.clear_selection();
        true
    }

    pub fn forward(&mut self) -> bool {
        if self.index + 1 >= self.history.len() {
            return false;
        }
        self.index += 1;
        self.clear_selection();
        true
    }

    pub fn select(&mut self, index: usize, ctrl: bool, shift: bool) {
        let entries = self.entries();
        let Some(entry) = entries.get(index) else {
            return;
        };
        if shift {
            if let Some(anchor) = self.anchor {
                let (start, end) = if anchor <= index {
                    (anchor, index)
                } else {
                    (index, anchor)
                };
                if !ctrl {
                    self.selected.clear();
                }
                for item in &entries[start..=end] {
                    if !self.selected.contains(&item.name) {
                        self.selected.push(item.name.clone());
                    }
                }
                return;
            }
        }
        if ctrl {
            if let Some(position) = self.selected.iter().position(|name| name == &entry.name) {
                self.selected.remove(position);
            } else {
                self.selected.push(entry.name.clone());
            }
        } else {
            self.selected.clear();
            self.selected.push(entry.name.clone());
        }
        self.anchor = Some(index);
    }

    pub fn activate(&mut self, index: usize) -> Option<OpenTarget> {
        let entries = self.entries();
        let entry = entries.get(index)?;
        if entry.kind == KIND_DIR {
            let path = join_path(self.current(), &entry.name);
            return if self.navigate(&path) {
                Some(OpenTarget::Directory(path))
            } else {
                None
            };
        }
        Some(match entry.kind {
            KIND_IMAGE => OpenTarget::Photos,
            KIND_DOC => OpenTarget::Browser,
            KIND_CODE | KIND_TEXT => OpenTarget::Editor,
            KIND_BIN
                if entry.name.ends_with(".mp3")
                    || entry.name.ends_with(".flac")
                    || entry.name.ends_with(".wav")
                    || entry.name.ends_with(".ogg") =>
            {
                OpenTarget::Music
            }
            _ => OpenTarget::Browser,
        })
    }

    pub fn selected_name(&self) -> Option<String> {
        if self.selected.len() == 1 {
            self.selected.first().cloned()
        } else {
            None
        }
    }

    pub fn selected_count(&self) -> usize {
        self.selected.len()
    }

    pub fn new_folder(&mut self) -> bool {
        self.create_entry(KIND_DIR, "新建文件夹", "")
    }

    pub fn new_text(&mut self) -> bool {
        self.create_entry(KIND_TEXT, "新建文本文档", ".txt")
    }

    pub fn delete_selected(&mut self) -> bool {
        if self.selected.is_empty() {
            return false;
        }
        let current = self.current().to_string();
        let removed: Vec<EntryData> = self
            .tree
            .get(&current)
            .map(|entries| {
                entries
                    .iter()
                    .filter(|entry| self.selected.contains(&entry.name))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if removed.is_empty() {
            return false;
        }

        let mut removed_paths = Vec::new();
        for entry in removed {
            let old_path = join_path(&current, &entry.name);
            let subtree = self
                .tree
                .iter()
                .filter(|(path, _)| {
                    path.as_str() == old_path
                        || path.strip_prefix(&format!("{old_path}/")).is_some()
                })
                .map(|(path, entries)| (path.clone(), entries.clone()))
                .collect();
            self.trash.push(TrashData {
                id: self.next_trash_id,
                entry,
                origin: current.clone(),
                subtree,
            });
            self.next_trash_id += 1;
            removed_paths.push(old_path);
        }

        if let Some(entries) = self.tree.get_mut(&current) {
            entries.retain(|entry| !self.selected.contains(&entry.name));
        }
        for path in removed_paths {
            self.tree.remove(&path);
            let prefix = format!("{path}/");
            self.tree.retain(|key, _| !key.starts_with(&prefix));
        }
        self.clear_selection();
        true
    }

    pub fn trash_entries(&self) -> Vec<TrashData> {
        self.trash.clone()
    }

    pub fn trash_count(&self) -> usize {
        self.trash.len()
    }

    pub fn restore_trash(&mut self, id: i32) -> bool {
        let Some(position) = self.trash.iter().position(|item| item.id == id) else {
            return false;
        };
        let item = self.trash[position].clone();
        let Some(destination) = self.tree.get_mut(&item.origin) else {
            return false;
        };
        let new_name = unique_restore_name(destination, &item.entry.name);
        let mut entry = item.entry.clone();
        entry.name = new_name;
        destination.push(entry.clone());

        let old_root = join_path(&item.origin, &item.entry.name);
        let new_root = join_path(&item.origin, &entry.name);
        for (path, entries) in item.subtree {
            let restored_path = if path == old_root {
                new_root.clone()
            } else if let Some(suffix) = path.strip_prefix(&old_root) {
                format!("{new_root}{suffix}")
            } else {
                continue;
            };
            self.tree.insert(restored_path, entries);
        }
        self.trash.remove(position);
        true
    }

    pub fn purge_trash(&mut self, id: i32) -> bool {
        let Some(position) = self.trash.iter().position(|item| item.id == id) else {
            return false;
        };
        self.trash.remove(position);
        true
    }

    pub fn empty_trash(&mut self) -> bool {
        if self.trash.is_empty() {
            return false;
        }
        self.trash.clear();
        true
    }

    pub fn copy_selected(&mut self, cut: bool) -> bool {
        if self.selected.is_empty() {
            return false;
        }
        let source = self.current().to_string();
        let entries: Vec<EntryData> = self
            .tree
            .get(&source)
            .map(|entries| {
                entries
                    .iter()
                    .filter(|entry| self.selected.contains(&entry.name))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if entries.is_empty() {
            return false;
        }
        self.clipboard = Some(Clipboard {
            entries,
            source,
            cut,
            tree: self.tree.clone(),
        });
        true
    }

    pub fn can_paste(&self) -> bool {
        self.clipboard.is_some()
    }

    pub fn clipboard_is_cut(&self) -> bool {
        self.clipboard
            .as_ref()
            .is_some_and(|clipboard| clipboard.cut)
    }

    pub fn paste(&mut self) -> bool {
        let Some(clipboard) = self.clipboard.clone() else {
            return false;
        };
        let destination = self.current().to_string();
        if clipboard.cut && clipboard.source == destination {
            self.clipboard = None;
            return true;
        }

        let Some(destination_entries) = self.tree.get_mut(&destination) else {
            return false;
        };
        let mut pasted = Vec::new();
        let mut renames = Vec::new();
        for entry in clipboard.entries {
            let new_name = unique_restore_name(destination_entries, &entry.name);
            let mut cloned = entry.clone();
            cloned.name = new_name;
            renames.push((entry.name, cloned.name.clone(), entry.kind));
            destination_entries.push(cloned.clone());
            pasted.push(cloned.name);
        }

        for (old_name, new_name, kind) in &renames {
            if *kind != KIND_DIR {
                continue;
            }
            let old_root = join_path(&clipboard.source, old_name);
            let new_root = join_path(&destination, new_name);
            for (path, entries) in &clipboard.tree {
                let restored_path = if path == &old_root {
                    new_root.clone()
                } else if let Some(suffix) = path.strip_prefix(&old_root) {
                    format!("{new_root}{suffix}")
                } else {
                    continue;
                };
                self.tree.insert(restored_path, entries.clone());
            }
        }

        if clipboard.cut {
            if let Some(source_entries) = self.tree.get_mut(&clipboard.source) {
                for (old_name, _, _) in &renames {
                    source_entries.retain(|entry| entry.name != *old_name);
                }
            }
            for (old_name, _, kind) in renames {
                if kind == KIND_DIR {
                    let old_root = join_path(&clipboard.source, &old_name);
                    self.tree.remove(&old_root);
                    let prefix = format!("{old_root}/");
                    self.tree.retain(|key, _| !key.starts_with(&prefix));
                }
            }
        }

        self.clipboard = None;
        self.selected = pasted;
        self.anchor = None;
        true
    }

    pub fn rename_selected(&mut self, new_name: &str) -> bool {
        let Some(old_name) = self.selected_name() else {
            return false;
        };
        let new_name = new_name.trim();
        if new_name.is_empty() || new_name == old_name {
            return false;
        }
        let current = self.current().to_string();
        let Some(entries) = self.tree.get_mut(&current) else {
            return false;
        };
        if entries.iter().any(|entry| entry.name == new_name) {
            return false;
        }
        let Some(entry) = entries.iter_mut().find(|entry| entry.name == old_name) else {
            return false;
        };
        let kind = entry.kind;
        entry.name = new_name.to_string();
        if kind == KIND_DIR {
            let old_root = join_path(&current, &old_name);
            let new_root = join_path(&current, new_name);
            let prefix = format!("{old_root}/");
            let moved: Vec<(String, Vec<EntryData>)> = self
                .tree
                .iter()
                .filter(|(path, _)| path.as_str() == old_root || path.starts_with(&prefix))
                .map(|(path, entries)| {
                    let restored = if path == &old_root {
                        new_root.clone()
                    } else {
                        format!("{new_root}{}", &path[old_root.len()..])
                    };
                    (restored, entries.clone())
                })
                .collect();
            self.tree.remove(&old_root);
            self.tree.retain(|key, _| !key.starts_with(&prefix));
            for (path, entries) in moved {
                self.tree.insert(path, entries);
            }
        }
        self.selected.clear();
        self.selected.push(new_name.to_string());
        true
    }

    fn create_entry(&mut self, kind: i32, base: &str, extension: &str) -> bool {
        let current = self.current().to_string();
        let Some(entries) = self.tree.get_mut(&current) else {
            return false;
        };
        let name = unique_name(entries, base, extension);
        entries.push(EntryData {
            name,
            kind,
            size: if kind == KIND_DIR {
                "—".to_string()
            } else {
                "0 KB".to_string()
            },
            date: "今天".to_string(),
            perm: if kind == KIND_DIR {
                "drwxr-xr-x".to_string()
            } else {
                default_perm(kind).to_string()
            },
        });
        self.clear_selection();
        true
    }

    pub fn sort(&mut self, key: i32) {
        if self.sort_key == key {
            self.sort_ascending = !self.sort_ascending;
        } else {
            self.sort_key = key;
            self.sort_ascending = true;
        }
        self.selected.clear();
        self.anchor = None;
    }

    pub fn sort_key(&self) -> i32 {
        self.sort_key
    }

    pub fn sort_ascending(&self) -> bool {
        self.sort_ascending
    }

    fn clear_selection(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }
}

pub fn normalize_path(path: &str) -> String {
    let mut parts = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

pub fn parent_path(path: &str) -> Option<String> {
    let path = normalize_path(path);
    if path == "/" {
        return None;
    }
    let position = path.rfind('/')?;
    Some(if position == 0 {
        "/".to_string()
    } else {
        path[..position].to_string()
    })
}

pub fn join_path(parent: &str, name: &str) -> String {
    let parent = normalize_path(parent);
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let a = a.to_lowercase();
    let b = b.to_lowercase();
    a.cmp(&b)
}

fn unique_name(entries: &[EntryData], base: &str, extension: &str) -> String {
    let candidate = format!("{base}{extension}");
    if !entries.iter().any(|entry| entry.name == candidate) {
        return candidate;
    }
    for index in 2.. {
        let candidate = format!("{base} ({index}){extension}");
        if !entries.iter().any(|entry| entry.name == candidate) {
            return candidate;
        }
    }
    unreachable!()
}

fn unique_restore_name(entries: &[EntryData], name: &str) -> String {
    if !entries.iter().any(|entry| entry.name == name) {
        return name.to_string();
    }
    let (base, extension) = name
        .rfind('.')
        .filter(|position| *position > 0)
        .map(|position| (&name[..position], &name[position..]))
        .unwrap_or((name, ""));
    for index in 2.. {
        let candidate = format!("{base} ({index}){extension}");
        if !entries.iter().any(|entry| entry.name == candidate) {
            return candidate;
        }
    }
    unreachable!()
}

fn size_rank(size: &str) -> i64 {
    let number: i64 = size
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap_or(0);
    let multiplier = if size.contains("MB") {
        1024
    } else if size.contains("GB") {
        1024 * 1024
    } else {
        1
    };
    number * multiplier
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_starts_with_five_distinct_items() {
        let model = FileModel::new();
        let entries = model.trash_entries();
        assert_eq!(entries.len(), 5);
        assert_eq!(model.trash_count(), 5);
        assert!(entries.iter().all(|entry| entry.id >= 1 && entry.id <= 5));
    }

    #[test]
    fn normalize_and_parent_paths() {
        assert_eq!(
            normalize_path("/home/aurora/../aurora/./Documents"),
            "/home/aurora/Documents"
        );
        assert_eq!(normalize_path("Documents"), "/Documents");
        assert_eq!(
            parent_path("/home/aurora/Documents"),
            Some("/home/aurora".to_string())
        );
        assert_eq!(parent_path("/"), None);
        assert_eq!(join_path("/home/aurora", "Desktop"), "/home/aurora/Desktop");
    }

    #[test]
    fn navigation_keeps_history_and_rejects_missing_paths() {
        let mut model = FileModel::new();
        assert!(!model.can_back());
        assert!(model.navigate("/home/aurora/Desktop"));
        assert!(model.navigate("/home/aurora/Desktop/项目资料"));
        assert!(model.back());
        assert_eq!(model.current(), "/home/aurora/Desktop");
        assert!(model.forward());
        assert_eq!(model.current(), "/home/aurora/Desktop/项目资料");
        assert!(!model.navigate("/missing"));
        assert_eq!(model.current(), "/home/aurora/Desktop/项目资料");
    }

    #[test]
    fn entries_put_directories_first_and_open_targets() {
        let mut model = FileModel::new();
        let entries = model.entries();
        assert_eq!(entries[0].name, "内核文档");
        assert_eq!(entries[0].kind, KIND_DIR);
        assert_eq!(
            model.activate(0),
            Some(OpenTarget::Directory(
                "/home/aurora/Documents/内核文档".to_string()
            ))
        );
        assert!(model.back());
        let entries = model.entries();
        let doc = entries
            .iter()
            .position(|entry| entry.name == "开发文档.docx")
            .unwrap();
        let image = entries
            .iter()
            .position(|entry| entry.name == "桌面截图.png")
            .unwrap();
        assert_eq!(model.activate(doc), Some(OpenTarget::Browser));
        assert_eq!(model.activate(image), Some(OpenTarget::Photos));
        assert!(model.navigate("/home/aurora/Music"));
        assert_eq!(model.activate(0), Some(OpenTarget::Music));
    }

    #[test]
    fn selection_supports_ctrl_and_shift_ranges() {
        let mut model = FileModel::new();
        model.select(0, false, false);
        model.select(2, true, false);
        assert_eq!(
            model
                .selection()
                .iter()
                .filter(|selected| **selected)
                .count(),
            2
        );
        model.select(4, false, true);
        assert_eq!(
            model
                .selection()
                .iter()
                .filter(|selected| **selected)
                .count(),
            3
        );
        model.select(0, false, false);
        model.select(4, false, true);
        assert_eq!(
            model
                .selection()
                .iter()
                .filter(|selected| **selected)
                .count(),
            5
        );
    }

    #[test]
    fn create_rename_and_delete_update_current_directory() {
        let mut model = FileModel::new();
        assert!(model.new_folder());
        assert!(model.new_folder());
        assert!(model.new_text());
        let entries = model.entries();
        assert!(entries.iter().any(|entry| entry.name == "新建文件夹"));
        assert!(entries.iter().any(|entry| entry.name == "新建文件夹 (2)"));
        assert!(entries.iter().any(|entry| entry.name == "新建文本文档.txt"));

        let folder = entries
            .iter()
            .position(|entry| entry.name == "新建文件夹")
            .unwrap();
        model.select(folder, false, false);
        assert!(model.rename_selected("需求归档"));
        assert_eq!(model.selected_name().as_deref(), Some("需求归档"));
        assert!(!model.rename_selected("设计稿"));
        assert!(model.delete_selected());
        assert!(!model.entries().iter().any(|entry| entry.name == "需求归档"));
    }

    #[test]
    fn trash_restores_files_and_directory_subtrees() {
        let mut model = FileModel::new();
        let initial_trash = model.trash_count();
        let folder = model
            .entries()
            .iter()
            .position(|entry| entry.name == "设计稿")
            .unwrap();
        model.select(folder, false, false);
        assert!(model.delete_selected());
        assert_eq!(model.trash_count(), initial_trash + 1);
        assert!(!model.navigate("/home/aurora/Documents/设计稿"));
        let id = model.trash_entries().last().unwrap().id;
        assert!(model.restore_trash(id));
        assert_eq!(model.trash_count(), initial_trash);
        assert!(model.navigate("/home/aurora/Documents/设计稿"));
        assert_eq!(model.entries().len(), 2);
        assert!(model.empty_trash());
        assert_eq!(model.trash_count(), 0);
    }

    #[test]
    fn clipboard_copies_and_moves_directory_subtrees() {
        let mut model = FileModel::new();
        let folder = model
            .entries()
            .iter()
            .position(|entry| entry.name == "设计稿")
            .unwrap();
        model.select(folder, false, false);
        assert!(model.copy_selected(false));
        assert!(model.navigate("/home/aurora/Downloads"));
        assert!(model.paste());
        assert!(model.entries().iter().any(|entry| entry.name == "设计稿"));
        assert!(model.navigate("/home/aurora/Downloads/设计稿"));
        assert_eq!(model.entries().len(), 2);

        assert!(model.navigate("/home/aurora/Documents"));
        let file = model
            .entries()
            .iter()
            .position(|entry| entry.name == "main.rs")
            .unwrap();
        model.select(file, false, false);
        assert!(model.copy_selected(true));
        assert!(model.navigate("/home/aurora/Downloads"));
        assert!(model.paste());
        assert!(model.entries().iter().any(|entry| entry.name == "main.rs"));
        assert!(model.navigate("/home/aurora/Documents"));
        assert!(!model.entries().iter().any(|entry| entry.name == "main.rs"));
    }

    #[test]
    fn renaming_directory_remaps_its_subtree() {
        let mut model = FileModel::new();
        let folder = model
            .entries()
            .iter()
            .position(|entry| entry.name == "设计稿")
            .unwrap();
        model.select(folder, false, false);
        assert!(model.rename_selected("新设计稿"));
        assert!(!model.navigate("/home/aurora/Documents/设计稿"));
        assert!(model.navigate("/home/aurora/Documents/新设计稿"));
        assert_eq!(model.entries().len(), 2);
    }

    #[test]
    fn sorting_toggles_and_keeps_directories_first() {
        let mut model = FileModel::new();
        model.sort(1);
        assert_eq!(model.sort_key(), 1);
        assert!(model.sort_ascending());
        model.sort(1);
        assert!(!model.sort_ascending());
        assert_eq!(model.entries()[0].kind, KIND_DIR);
    }
}
