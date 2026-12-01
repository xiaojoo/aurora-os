//! 文本编辑器的纯逻辑:多标签文档、脏标记、保存状态、查找、行统计。
//! 不碰文件系统(桌面是模拟环境):"保存"只清脏标记并记录保存序号。

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doc {
    pub name: String,
    pub text: String,
    saved_text: String,
    pub save_count: u32,
    undo: Vec<String>,
    redo: Vec<String>,
}

impl Doc {
    pub fn new(name: &str, text: &str) -> Self {
        Self {
            name: name.to_string(),
            text: text.to_string(),
            saved_text: text.to_string(),
            save_count: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn dirty(&self) -> bool {
        self.text != self.saved_text
    }

    /// 行数(空文本也算 1 行;末尾换行不多算一行的"空行"之外的行)。
    pub fn line_count(&self) -> usize {
        self.text.split('\n').count().max(1)
    }

    pub fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.text.clone());
        self.text = previous;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.text.clone());
        self.text = next;
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[derive(Clone, Debug)]
pub struct Editor {
    docs: Vec<Doc>,
    active: usize,
    find: String,
    /// 当前高亮的命中序号(0 起),无命中时为 None。
    find_cursor: Option<usize>,
    untitled: u32,
    cursor_line: usize,
    cursor_column: usize,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Self {
        Self {
            docs: vec![
                Doc::new(
                    "待办.txt",
                    "// 待办.txt\n\n1. 完成 Aurora Shell 组件化拆分\n2. 对齐设计稿的玻璃质感\n3. 补全设置分页与 Dock 应用\n",
                ),
                Doc::new(
                    "runqueue.rs",
                    "//! 每 CPU 运行队列\nuse crate::sched::Task;\n\npub struct RunQueue {\n    tasks: Vec<Task>,\n    current: usize,\n}\n\nimpl RunQueue {\n    pub fn pick_next(&mut self) -> Option<&Task> {\n        if self.tasks.is_empty() {\n            return None;\n        }\n        self.current = (self.current + 1) % self.tasks.len();\n        self.tasks.get(self.current)\n    }\n}\n",
                ),
                Doc::new("笔记.md", "# 笔记\n\n- 调度器:先做单核,再做迁移\n- 记得补回归用例\n"),
            ],
            active: 0,
            find: String::new(),
            find_cursor: None,
            untitled: 0,
            cursor_line: 1,
            cursor_column: 1,
        }
    }

    pub fn docs(&self) -> &[Doc] {
        &self.docs
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active_doc(&self) -> &Doc {
        &self.docs[self.active]
    }

    pub fn select(&mut self, index: usize) {
        if index < self.docs.len() {
            self.active = index;
            self.refresh_find();
        }
    }

    pub fn set_text(&mut self, text: &str) {
        if self.docs[self.active].text != text {
            let doc = &mut self.docs[self.active];
            doc.undo.push(doc.text.clone());
            if doc.undo.len() > 100 {
                doc.undo.remove(0);
            }
            doc.redo.clear();
            doc.text = text.to_string();
            self.refresh_find();
        }
    }

    pub fn undo(&mut self) -> bool {
        let changed = self.docs[self.active].undo();
        if changed {
            self.refresh_find();
        }
        changed
    }

    pub fn redo(&mut self) -> bool {
        let changed = self.docs[self.active].redo();
        if changed {
            self.refresh_find();
        }
        changed
    }

    pub fn can_undo(&self) -> bool {
        self.docs[self.active].can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.docs[self.active].can_redo()
    }

    pub fn set_cursor(&mut self, byte_offset: i32) {
        let offset = byte_offset.max(0) as usize;
        let text = &self.docs[self.active].text;
        let before = text.get(..offset.min(text.len())).unwrap_or("");
        self.cursor_line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
        self.cursor_column = before
            .rsplit('\n')
            .next()
            .map(|line| line.chars().count() + 1)
            .unwrap_or(1);
    }

    pub fn cursor_line(&self) -> usize {
        self.cursor_line
    }

    pub fn cursor_column(&self) -> usize {
        self.cursor_column
    }

    pub fn save(&mut self) {
        let doc = &mut self.docs[self.active];
        doc.saved_text = doc.text.clone();
        doc.save_count += 1;
    }

    pub fn new_doc(&mut self) {
        self.untitled += 1;
        let name = if self.untitled == 1 {
            "未命名.txt".to_string()
        } else {
            format!("未命名 {}.txt", self.untitled)
        };
        self.docs.push(Doc::new(&name, ""));
        self.active = self.docs.len() - 1;
        self.refresh_find();
    }

    /// 关闭标签。最后一个文档被关闭时,换成一个空白文档,保证窗口始终有内容。
    pub fn close(&mut self, index: usize) {
        if index >= self.docs.len() {
            return;
        }
        if self.docs.len() == 1 {
            self.docs[0] = Doc::new("未命名.txt", "");
            self.active = 0;
        } else {
            self.docs.remove(index);
            if self.active > index || self.active >= self.docs.len() {
                self.active = self.active.saturating_sub(1).min(self.docs.len() - 1);
            }
        }
        self.refresh_find();
    }

    // ---- 查找 ----

    #[allow(dead_code)]
    pub fn find_text(&self) -> &str {
        &self.find
    }

    pub fn set_find(&mut self, query: &str) {
        self.find = query.to_string();
        self.find_cursor = None;
        self.refresh_find();
    }

    /// 命中位置(字符下标起点),大小写不敏感。
    pub fn matches(&self) -> Vec<usize> {
        if self.find.is_empty() {
            return Vec::new();
        }
        let hay: Vec<char> = self.active_doc().text.to_lowercase().chars().collect();
        let needle: Vec<char> = self.find.to_lowercase().chars().collect();
        if needle.len() > hay.len() {
            return Vec::new();
        }
        (0..=hay.len() - needle.len())
            .filter(|&i| hay[i..i + needle.len()] == needle[..])
            .collect()
    }

    fn refresh_find(&mut self) {
        let count = self.matches().len();
        self.find_cursor = match (count, self.find_cursor) {
            (0, _) => None,
            (_, Some(cursor)) if cursor < count => Some(cursor),
            _ => Some(0),
        };
    }

    pub fn match_count(&self) -> usize {
        self.matches().len()
    }

    /// 当前命中序号(1 起,界面显示用);无命中返回 0。
    pub fn current_match(&self) -> usize {
        self.find_cursor.map_or(0, |c| c + 1)
    }

    pub fn next_match(&mut self) {
        let count = self.match_count();
        if count > 0 {
            self.find_cursor = Some(self.find_cursor.map_or(0, |c| (c + 1) % count));
        }
    }

    pub fn prev_match(&mut self) {
        let count = self.match_count();
        if count > 0 {
            self.find_cursor = Some(self.find_cursor.map_or(count - 1, |c| (c + count - 1) % count));
        }
    }

    /// 当前命中所在的行号(1 起);无命中返回 0。
    #[allow(dead_code)]
    pub fn current_match_line(&self) -> usize {
        let Some(cursor) = self.find_cursor else {
            return 0;
        };
        let Some(&position) = self.matches().get(cursor) else {
            return 0;
        };
        let before: String = self.active_doc().text.chars().take(position).collect();
        before.matches('\n').count() + 1
    }

    pub fn highlighted_markdown(&self) -> String {
        let text = &self.active_doc().text;
        let chars: Vec<char> = text.chars().collect();
        let tokens = match self.language() {
            "Rust" => rust_tokens(&chars),
            "Markdown" => markdown_tokens(&chars),
            _ => vec![HighlightToken { start: 0, end: chars.len(), color: "" }],
        };
        let needle_len = self.find.chars().count();
        let matches: Vec<(usize, usize)> = self
            .matches()
            .into_iter()
            .map(|start| (start, start + needle_len))
            .collect();
        let current = self
            .find_cursor
            .and_then(|cursor| matches.get(cursor).copied());
        render_highlighted(&chars, &tokens, &matches, current)
    }

    /// 语言标签,用于状态栏。
    pub fn language(&self) -> &'static str {
        let name = &self.active_doc().name;
        if name.ends_with(".rs") {
            "Rust"
        } else if name.ends_with(".md") {
            "Markdown"
        } else {
            "纯文本"
        }
    }
}

#[derive(Clone, Copy)]
struct HighlightToken {
    start: usize,
    end: usize,
    color: &'static str,
}

fn rust_tokens(chars: &[char]) -> Vec<HighlightToken> {
    let keywords = [
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
        "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
        "trait", "true", "type", "unsafe", "use", "where", "while",
    ];
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        if chars[i] == '/' && chars.get(i + 1) == Some(&'/') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            tokens.push(HighlightToken { start, end: i, color: "#6C7A96" });
            continue;
        }
        if chars[i] == '"' {
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i = (i + 2).min(chars.len());
                } else if chars[i] == '"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            tokens.push(HighlightToken { start, end: i, color: "#CE9178" });
            continue;
        }
        if chars[i].is_whitespace() {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            tokens.push(HighlightToken { start, end: i, color: "" });
            continue;
        }
        if chars[i].is_alphabetic() || chars[i] == '_' {
            i += 1;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let color = if keywords.contains(&word.as_str()) {
                "#C792EA"
            } else if word.chars().next().is_some_and(char::is_uppercase) {
                "#7FDBCA"
            } else {
                let mut next = i;
                while next < chars.len() && chars[next].is_whitespace() {
                    next += 1;
                }
                if chars.get(next) == Some(&'(') {
                    "#82AAFF"
                } else {
                    ""
                }
            };
            tokens.push(HighlightToken { start, end: i, color });
            continue;
        }
        if chars[i].is_ascii_digit() {
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '.') {
                i += 1;
            }
            tokens.push(HighlightToken { start, end: i, color: "#F78C6C" });
            continue;
        }
        i += 1;
        tokens.push(HighlightToken { start, end: i, color: "" });
    }
    tokens
}

fn markdown_tokens(chars: &[char]) -> Vec<HighlightToken> {
    let mut tokens = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let mut end = start;
        while end < chars.len() && chars[end] != '\n' {
            end += 1;
        }
        if end < chars.len() {
            end += 1;
        }
        let line: String = chars[start..end].iter().collect();
        let color = if line.trim_start().starts_with('#') {
            "#4EC9B0"
        } else if line.trim_start().starts_with("- ") {
            "#82AAFF"
        } else {
            ""
        };
        tokens.push(HighlightToken { start, end, color });
        start = end;
    }
    tokens
}

fn render_highlighted(
    chars: &[char],
    tokens: &[HighlightToken],
    matches: &[(usize, usize)],
    current: Option<(usize, usize)>,
) -> String {
    let mut output = String::new();
    for token in tokens {
        let mut boundaries = vec![token.start, token.end];
        for &(start, end) in matches {
            if start > token.start && start < token.end {
                boundaries.push(start);
            }
            if end > token.start && end < token.end {
                boundaries.push(end);
            }
        }
        boundaries.sort_unstable();
        boundaries.dedup();
        for pair in boundaries.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            if start == end {
                continue;
            }
            let plain: String = escape_markdown(&chars[start..end]);
            let is_current = current.is_some_and(|(match_start, match_end)| {
                start >= match_start && start < match_end
            });
            let is_match = matches
                .iter()
                .any(|&(match_start, match_end)| start >= match_start && start < match_end);
            if is_current {
                output.push_str("**");
                output.push_str(&plain);
                output.push_str("**");
            } else if is_match {
                output.push_str("<font color=\"#F59E0B\">");
                output.push_str(&plain);
                output.push_str("</font>");
            } else if token.color.is_empty() {
                output.push_str(&plain);
            } else {
                output.push_str("<font color=\"");
                output.push_str(token.color);
                output.push_str("\">");
                output.push_str(&plain);
                output.push_str("</font>");
            }
        }
    }
    output
}

fn escape_markdown(chars: &[char]) -> String {
    chars
        .iter()
        .map(|character| match character {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            other => other.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Doc, Editor};

    #[test]
    fn dirty_tracks_edits_and_save() {
        let mut e = Editor::new();
        assert!(!e.active_doc().dirty());
        e.set_text("changed");
        assert!(e.active_doc().dirty());
        e.save();
        assert!(!e.active_doc().dirty());
        assert_eq!(e.active_doc().save_count, 1);
    }

    #[test]
    fn editing_back_to_saved_text_clears_dirty() {
        let mut e = Editor::new();
        let original = e.active_doc().text.clone();
        e.set_text("x");
        e.set_text(&original);
        assert!(!e.active_doc().dirty());
    }

    #[test]
    fn line_count_handles_empty_and_trailing_newline() {
        assert_eq!(Doc::new("a", "").line_count(), 1);
        assert_eq!(Doc::new("a", "one").line_count(), 1);
        assert_eq!(Doc::new("a", "one\ntwo").line_count(), 2);
        assert_eq!(Doc::new("a", "one\ntwo\n").line_count(), 3);
    }

    #[test]
    fn new_doc_names_increment_and_become_active() {
        let mut e = Editor::new();
        e.new_doc();
        assert_eq!(e.active_doc().name, "未命名.txt");
        e.new_doc();
        assert_eq!(e.active_doc().name, "未命名 2.txt");
        assert_eq!(e.active_index(), e.docs().len() - 1);
    }

    #[test]
    fn closing_keeps_active_valid_and_last_doc_becomes_blank() {
        let mut e = Editor::new();
        e.select(2);
        e.close(0);
        assert_eq!(e.active_index(), 1);
        assert_eq!(e.active_doc().name, "笔记.md");
        e.close(0);
        e.close(0);
        assert_eq!(e.docs().len(), 1);
        assert_eq!(e.active_doc().text, "");
    }

    #[test]
    fn find_is_case_insensitive_and_cycles() {
        let mut e = Editor::new();
        e.select(1);
        e.set_find("TASK");
        let count = e.match_count();
        assert!(count >= 3, "got {count}");
        assert_eq!(e.current_match(), 1);
        e.next_match();
        assert_eq!(e.current_match(), 2);
        e.prev_match();
        e.prev_match();
        assert_eq!(e.current_match(), count);
    }

    #[test]
    fn find_with_no_hits_reports_zero() {
        let mut e = Editor::new();
        e.set_find("zzzzzz");
        assert_eq!(e.match_count(), 0);
        assert_eq!(e.current_match(), 0);
        e.next_match();
        assert_eq!(e.current_match(), 0);
        assert_eq!(e.current_match_line(), 0);
    }

    #[test]
    fn current_match_line_is_one_based() {
        let mut e = Editor::new();
        e.select(2);
        e.set_find("调度器");
        assert_eq!(e.current_match_line(), 3);
    }

    #[test]
    fn undo_and_redo_follow_text_edits() {
        let mut e = Editor::new();
        let original = e.active_doc().text.clone();
        e.set_text("first");
        e.set_text("second");
        assert!(e.can_undo());
        assert!(e.undo());
        assert_eq!(e.active_doc().text, "first");
        assert!(e.can_redo());
        assert!(e.redo());
        assert_eq!(e.active_doc().text, "second");
        assert!(e.undo());
        assert!(e.undo());
        assert_eq!(e.active_doc().text, original);
        assert!(!e.undo());
    }

    #[test]
    fn cursor_position_counts_utf8_characters_per_line() {
        let mut e = Editor::new();
        e.set_text("你好\nworld");
        e.set_cursor("你好\nworld".find("world").unwrap() as i32);
        assert_eq!(e.cursor_line(), 2);
        assert_eq!(e.cursor_column(), 1);
        e.set_cursor("你好\nworld".len() as i32);
        assert_eq!(e.cursor_column(), 6);
    }

    #[test]
    fn highlighted_markdown_colors_rust_and_marks_current_match() {
        let mut e = Editor::new();
        e.select(1);
        e.set_find("TASK");
        let markdown = e.highlighted_markdown();
        assert!(markdown.contains("<font color=\"#C792EA\">use</font>"));
        assert!(markdown.contains("**Task**"));
        assert!(markdown.contains("<font color=\"#F59E0B\">task</font>"));
        e.set_text("let x = \"<tag>\";");
        let escaped = e.highlighted_markdown();
        assert!(escaped.contains("&lt;tag&gt;"));
        assert!(!escaped.contains("<tag>"));
    }

    #[test]
    fn language_follows_extension() {
        let mut e = Editor::new();
        assert_eq!(e.language(), "纯文本");
        e.select(1);
        assert_eq!(e.language(), "Rust");
        e.select(2);
        assert_eq!(e.language(), "Markdown");
    }
}
