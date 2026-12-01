//! 软件中心状态机:分区(推荐/全部/已安装/更新)、分类筛选、搜索、
//! 安装/更新/卸载与进度推进。纯逻辑,可单元测试。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    NotInstalled,
    Installing,
    Installed,
    UpdateAvailable,
    Updating,
}

impl State {
    pub fn code(self) -> i32 {
        match self {
            State::NotInstalled => 0,
            State::Installing => 1,
            State::Installed => 2,
            State::UpdateAvailable => 3,
            State::Updating => 4,
        }
    }

    pub fn busy(self) -> bool {
        matches!(self, State::Installing | State::Updating)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Featured,
    All,
    Installed,
    Updates,
}

impl Section {
    pub fn from_code(code: i32) -> Section {
        match code {
            1 => Section::All,
            2 => Section::Installed,
            3 => Section::Updates,
            _ => Section::Featured,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Section::Featured => "推荐",
            Section::All => "全部应用",
            Section::Installed => "已安装",
            Section::Updates => "更新",
        }
    }
}

/// 分类:0 = 全部;1 系统 / 2 工具 / 3 媒体 / 4 开发。
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub name: &'static str,
    pub detail: &'static str,
    /// 图标资源名(不含 .svg),界面按名取图。
    pub icon: &'static str,
    pub category: i32,
    pub state: State,
    pub progress: f32,
    pub system: bool,
}

fn app(name: &'static str, detail: &'static str, icon: &'static str, category: i32, state: State, system: bool) -> App {
    App { name, detail, icon, category, state, progress: 0.0, system }
}

#[derive(Clone, Debug)]
pub struct Store {
    apps: Vec<App>,
    section: Section,
    category: i32,
    query: String,
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl Store {
    pub fn new() -> Self {
        Self {
            apps: vec![
                app("终端", "系统内置 · 1.0.3", "terminal", 1, State::Installed, true),
                app("浏览器", "系统内置 · 0.9.3", "globe", 1, State::UpdateAvailable, true),
                app("文本编辑", "系统内置 · 0.9.3", "edit", 1, State::Installed, true),
                app("音乐", "社区软件 · 2.1.0", "album", 3, State::NotInstalled, false),
                app("相机", "系统内置 · 0.9.3", "camera", 1, State::Installed, true),
                app("安全中心", "系统内置 · 0.9.3", "shield", 1, State::UpdateAvailable, true),
                app("图片", "社区软件 · 1.4.2", "image", 3, State::NotInstalled, false),
                app("磁盘工具", "系统内置 · 0.9.3", "hdd", 2, State::Installed, true),
                app("代码编辑器", "开发工具 · 3.2.0", "edit", 4, State::NotInstalled, false),
                app("调试器", "开发工具 · 1.8.1", "activity", 4, State::NotInstalled, false),
            ],
            section: Section::Featured,
            category: 0,
            query: String::new(),
        }
    }

    pub fn section(&self) -> Section {
        self.section
    }

    pub fn set_section(&mut self, section: Section) {
        self.section = section;
    }

    pub fn category(&self) -> i32 {
        self.category
    }

    pub fn set_category(&mut self, category: i32) {
        self.category = category.clamp(0, 4);
    }

    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_string();
    }

    fn in_section(&self, app: &App) -> bool {
        match self.section {
            Section::Featured => matches!(app.state, State::NotInstalled | State::Installing),
            Section::All => true,
            Section::Installed => matches!(
                app.state,
                State::Installed | State::UpdateAvailable | State::Updating
            ),
            Section::Updates => matches!(app.state, State::UpdateAvailable | State::Updating),
        }
    }

    fn matches(&self, app: &App) -> bool {
        if !self.in_section(app) {
            return false;
        }
        if self.category != 0 && app.category != self.category {
            return false;
        }
        let query = self.query.trim().to_lowercase();
        query.is_empty()
            || app.name.to_lowercase().contains(&query)
            || app.detail.to_lowercase().contains(&query)
    }

    /// 当前筛选下可见的应用(带在 `apps` 里的下标,便于回调)。
    pub fn visible(&self) -> Vec<(usize, &App)> {
        self.apps.iter().enumerate().filter(|(_, a)| self.matches(a)).collect()
    }

    pub fn update_count(&self) -> usize {
        self.apps
            .iter()
            .filter(|a| matches!(a.state, State::UpdateAvailable | State::Updating))
            .count()
    }

    pub fn busy(&self) -> bool {
        self.apps.iter().any(|a| a.state.busy())
    }

    /// 点击应用按钮:安装 / 更新 / 卸载(系统内置不可卸载;进行中不可操作)。
    pub fn act(&mut self, index: usize) {
        let Some(app) = self.apps.get_mut(index) else {
            return;
        };
        match app.state {
            State::NotInstalled => {
                app.state = State::Installing;
                app.progress = 0.0;
            }
            State::UpdateAvailable => {
                app.state = State::Updating;
                app.progress = 0.0;
            }
            State::Installed if !app.system => {
                app.state = State::NotInstalled;
                app.progress = 0.0;
            }
            _ => {}
        }
    }

    pub fn update_all(&mut self) {
        let targets: Vec<usize> = self
            .apps
            .iter()
            .enumerate()
            .filter(|(_, a)| a.state == State::UpdateAvailable)
            .map(|(i, _)| i)
            .collect();
        for i in targets {
            self.act(i);
        }
    }

    /// 推进一步:所有进行中的安装/更新各自前进(速度因条目略有差异),满则完成。
    pub fn tick(&mut self) {
        for (i, app) in self.apps.iter_mut().enumerate() {
            if app.state.busy() {
                app.progress += 0.03 + (i % 10) as f32 * 0.002;
                if app.progress >= 1.0 {
                    app.progress = 0.0;
                    app.state = State::Installed;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Section, State, Store};

    fn names(store: &Store) -> Vec<&'static str> {
        store.visible().into_iter().map(|(_, a)| a.name).collect()
    }

    #[test]
    fn featured_lists_only_not_installed() {
        let s = Store::new();
        assert_eq!(names(&s), vec!["音乐", "图片", "代码编辑器", "调试器"]);
    }

    #[test]
    fn installed_and_updates_sections() {
        let mut s = Store::new();
        s.set_section(Section::Installed);
        assert_eq!(s.visible().len(), 6);
        s.set_section(Section::Updates);
        assert_eq!(names(&s), vec!["浏览器", "安全中心"]);
        assert_eq!(s.update_count(), 2);
    }

    #[test]
    fn category_and_query_narrow_results() {
        let mut s = Store::new();
        s.set_section(Section::All);
        s.set_category(4);
        assert_eq!(names(&s), vec!["代码编辑器", "调试器"]);
        s.set_query("调试");
        assert_eq!(names(&s), vec!["调试器"]);
        s.set_query("不存在");
        assert!(s.visible().is_empty());
    }

    #[test]
    fn install_runs_to_completion_then_can_uninstall() {
        let mut s = Store::new();
        s.act(3); // 音乐
        assert!(s.busy());
        for _ in 0..60 {
            s.tick();
        }
        assert!(!s.busy());
        s.set_section(Section::Installed);
        assert!(names(&s).contains(&"音乐"));
        s.act(3);
        assert_eq!(s.visible().iter().filter(|(_, a)| a.name == "音乐").count(), 0);
    }

    #[test]
    fn system_apps_cannot_be_uninstalled() {
        let mut s = Store::new();
        s.act(0); // 终端:系统内置、已安装
        s.set_section(Section::Installed);
        assert!(names(&s).contains(&"终端"));
    }

    #[test]
    fn update_all_starts_only_pending_updates() {
        let mut s = Store::new();
        s.update_all();
        assert!(s.busy());
        for _ in 0..60 {
            s.tick();
        }
        assert_eq!(s.update_count(), 0);
    }

    #[test]
    fn busy_apps_ignore_clicks() {
        let mut s = Store::new();
        s.act(3);
        s.tick();
        let progress = s.visible().into_iter().find(|(i, _)| *i == 3).map(|(_, a)| a.progress);
        s.act(3);
        let again = s.visible().into_iter().find(|(i, _)| *i == 3).map(|(_, a)| a.progress);
        assert_eq!(progress, again);
        assert_eq!(State::Installing.code(), 1);
    }
}
