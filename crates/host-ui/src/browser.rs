//! 浏览器状态机:多标签 + 每标签独立历史栈 + 地址解析。纯逻辑,可单元测试。
//! 不联网:所有页面都是本地模拟,地址只做规范化与站点匹配。

pub const START_URL: &str = "aurora://start";

/// 内置站点:(host, 标题, 说明)。
pub const SITES: [(&str, &str, &str); 6] = [
    ("docs.aurora.dev", "文档", "Aurora OS 内核与系统接口文档"),
    ("git.aurora.dev", "代码仓库", "Aurora OS 源码、提交与发行版"),
    ("pkg.aurora.dev", "软件中心", "官方软件包索引与镜像"),
    ("forum.aurora.dev", "社区", "讨论、问答与发布公告"),
    ("status.aurora.dev", "状态页", "服务可用性与事故记录"),
    ("get.aurora.dev", "下载", "Aurora OS 安装镜像与工具"),
];

#[derive(Clone, Debug)]
pub struct Tab {
    history: Vec<String>,
    /// 当前位置(指向 history 的下标)。
    cursor: usize,
}

impl Tab {
    fn new(url: &str) -> Self {
        Self {
            history: vec![url.to_string()],
            cursor: 0,
        }
    }

    pub fn url(&self) -> &str {
        &self.history[self.cursor]
    }

    pub fn can_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_forward(&self) -> bool {
        self.cursor + 1 < self.history.len()
    }

    fn visit(&mut self, url: &str) {
        if self.url() == url {
            return;
        }
        // 在历史中间导航会丢弃"前进"分支,与真实浏览器一致。
        self.history.truncate(self.cursor + 1);
        self.history.push(url.to_string());
        self.cursor += 1;
    }

    /// 标签标题:起始页 / 站点标题 / 搜索 / 未找到。
    pub fn title(&self) -> String {
        title_for(self.url())
    }
}

/// 把用户输入规范成 URL。
/// - 空白 → 起始页
/// - 已含 `://` → 原样(去空白)
/// - 看起来像域名(含 `.` 且无空格)→ 补 `https://`
/// - 其它 → 站内搜索 `aurora://search?q=...`
pub fn normalize(input: &str) -> String {
    let text = input.trim();
    if text.is_empty() {
        return START_URL.to_string();
    }
    if text.contains("://") {
        return text.to_string();
    }
    if !text.contains(' ') && text.contains('.') {
        return format!("https://{text}");
    }
    format!("aurora://search?q={text}")
}

fn host_of(url: &str) -> &str {
    let rest = url.split("://").nth(1).unwrap_or(url);
    rest.split(['/', '?']).next().unwrap_or(rest)
}

pub fn title_for(url: &str) -> String {
    if url == START_URL {
        return "起始页".to_string();
    }
    if let Some(query) = url.strip_prefix("aurora://search?q=") {
        return format!("搜索:{query}");
    }
    let host = host_of(url);
    for (site, title, _) in SITES {
        if host == site {
            return title.to_string();
        }
    }
    format!("找不到 {host}")
}

/// 页面类别,供界面选择渲染:0 起始页 / 1 站点页 / 2 搜索 / 3 未找到。
pub fn page_kind(url: &str) -> i32 {
    if url == START_URL {
        0
    } else if url.starts_with("aurora://search?q=") {
        2
    } else if SITES.iter().any(|(site, _, _)| host_of(url) == *site) {
        1
    } else {
        3
    }
}

pub fn page_body(url: &str) -> String {
    let host = host_of(url);
    for (site, _, body) in SITES {
        if host == site {
            return body.to_string();
        }
    }
    if let Some(query) = url.strip_prefix("aurora://search?q=") {
        let hits = SITES
            .iter()
            .filter(|(site, title, body)| {
                let q = query.to_lowercase();
                site.contains(&q) || title.to_lowercase().contains(&q) || body.to_lowercase().contains(&q)
            })
            .map(|(site, title, _)| format!("{title} — {site}"))
            .collect::<Vec<_>>();
        return if hits.is_empty() {
            "没有找到匹配的站点".to_string()
        } else {
            hits.join("\n")
        };
    }
    "无法连接到该地址。请检查拼写,或从起始页选择站点。".to_string()
}

#[derive(Clone, Debug)]
pub struct Browser {
    tabs: Vec<Tab>,
    active: usize,
    /// 本次会话已拦截的跟踪器数量(隐私统计的演示数据)。
    blocked: u32,
}

impl Default for Browser {
    fn default() -> Self {
        Self::new()
    }
}

impl Browser {
    pub fn new() -> Self {
        Self {
            tabs: vec![Tab::new(START_URL)],
            active: 0,
            blocked: 0,
        }
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active_tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn blocked(&self) -> u32 {
        self.blocked
    }

    pub fn go(&mut self, input: &str) {
        let url = normalize(input);
        let changed = self.tabs[self.active].url() != url;
        self.tabs[self.active].visit(&url);
        if changed && url != START_URL {
            // 每次真实导航记 3 个被拦截的跟踪器(固定值,保证可测试)。
            self.blocked += 3;
        }
    }

    pub fn back(&mut self) -> bool {
        let tab = &mut self.tabs[self.active];
        if tab.can_back() {
            tab.cursor -= 1;
            true
        } else {
            false
        }
    }

    pub fn forward(&mut self) -> bool {
        let tab = &mut self.tabs[self.active];
        if tab.can_forward() {
            tab.cursor += 1;
            true
        } else {
            false
        }
    }

    /// 刷新:不改历史,只累计一次请求。
    pub fn reload(&mut self) {
        if self.active_tab().url() != START_URL {
            self.blocked += 1;
        }
    }

    pub fn home(&mut self) {
        self.go(START_URL);
    }

    pub fn new_tab(&mut self) {
        self.tabs.push(Tab::new(START_URL));
        self.active = self.tabs.len() - 1;
    }

    pub fn select_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    /// 关闭标签。至少保留一个:关闭最后一个会重置为起始页。
    pub fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            self.tabs[0] = Tab::new(START_URL);
            self.active = 0;
            return;
        }
        self.tabs.remove(index);
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1).min(self.tabs.len() - 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{normalize, page_kind, Browser, START_URL};

    #[test]
    fn normalize_handles_blank_domain_and_search() {
        assert_eq!(normalize("   "), START_URL);
        assert_eq!(normalize("docs.aurora.dev"), "https://docs.aurora.dev");
        assert_eq!(normalize("https://pkg.aurora.dev/x"), "https://pkg.aurora.dev/x");
        assert_eq!(normalize("内核 调度"), "aurora://search?q=内核 调度");
        assert_eq!(normalize("kernel"), "aurora://search?q=kernel");
    }

    #[test]
    fn back_forward_follow_history() {
        let mut b = Browser::new();
        b.go("docs.aurora.dev");
        b.go("pkg.aurora.dev");
        assert!(b.active_tab().can_back());
        assert!(b.back());
        assert_eq!(b.active_tab().url(), "https://docs.aurora.dev");
        assert!(b.forward());
        assert_eq!(b.active_tab().url(), "https://pkg.aurora.dev");
        assert!(!b.forward());
    }

    #[test]
    fn navigating_from_middle_drops_forward_branch() {
        let mut b = Browser::new();
        b.go("docs.aurora.dev");
        b.go("pkg.aurora.dev");
        b.back();
        b.go("forum.aurora.dev");
        assert!(!b.active_tab().can_forward());
        assert_eq!(b.active_tab().url(), "https://forum.aurora.dev");
    }

    #[test]
    fn tabs_are_independent_and_last_tab_resets() {
        let mut b = Browser::new();
        b.go("docs.aurora.dev");
        b.new_tab();
        assert_eq!(b.tabs().len(), 2);
        assert_eq!(b.active_tab().url(), START_URL);
        b.select_tab(0);
        assert_eq!(b.active_tab().url(), "https://docs.aurora.dev");
        b.close_tab(1);
        b.close_tab(0);
        assert_eq!(b.tabs().len(), 1);
        assert_eq!(b.active_tab().url(), START_URL);
    }

    #[test]
    fn closing_earlier_tab_keeps_active_selection_valid() {
        let mut b = Browser::new();
        b.new_tab();
        b.new_tab();
        assert_eq!(b.active_index(), 2);
        b.close_tab(0);
        assert_eq!(b.active_index(), 1);
        assert_eq!(b.tabs().len(), 2);
    }

    #[test]
    fn page_kinds_and_titles() {
        assert_eq!(page_kind(START_URL), 0);
        assert_eq!(page_kind("https://docs.aurora.dev"), 1);
        assert_eq!(page_kind("aurora://search?q=x"), 2);
        assert_eq!(page_kind("https://nowhere.example"), 3);
        let mut b = Browser::new();
        b.go("pkg.aurora.dev");
        assert_eq!(b.active_tab().title(), "软件中心");
    }

    #[test]
    fn privacy_counter_only_counts_real_navigation() {
        let mut b = Browser::new();
        b.go("docs.aurora.dev");
        assert_eq!(b.blocked(), 3);
        b.go("docs.aurora.dev");
        assert_eq!(b.blocked(), 3);
        b.reload();
        assert_eq!(b.blocked(), 4);
    }
}
