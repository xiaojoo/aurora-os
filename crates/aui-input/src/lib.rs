//! **ADR-473**：AuroraUI 输入路由 —— **按窗口的焦点与指针抓取**（AUI §10.1 G5）。
//!
//! ## 为什么这一层在用户态而不在内核
//!
//! 实测：`SYS_INPUT_GRAB`（58）是**全局键盘捕获**（`kbd::set_ui_capture(true)`），
//! **不区分窗口**。而 G5 要的是：
//!
//! | G5 判据 | 需要什么 |
//! |---|---|
//! | 点 A 只让 A 收到 | 按坐标命中到窗口 |
//! | 拖动期间锁定 A | 按窗口的指针抓取 |
//! | 点空白 ⇒ 无窗口收到 | 命中失败时不投递 |
//!
//! 三条都是**合成器/客户端层**的职责。
//!
//! ## **三个状态必须分开**
//!
//! | 状态 | 含义 | 为什么不能合并 |
//! |---|---|---|
//! | `focus` | 键盘去哪 | 与指针无关 |
//! | `pointer_grab` | 拖动锁定 | **抬起前不能变** |
//! | `hot` | 指针在哪 | 每次移动都变 |
//!
//! **把它们合并成一个 `current` 是最容易犯的错** —— 那会让「拖到窗口外」断开。

#![cfg_attr(not(test), no_std)]

/// 一次路由的结果：事件应去哪个窗口。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// 去这个窗口。
    To(usize),
    /// **无人接收**（点在空白处）。
    Nowhere,
}

impl Route {
    /// 是否有人接收。
    pub const fn is_some(&self) -> bool {
        matches!(self, Route::To(_))
    }

    /// 取窗口号。
    pub const fn id(&self) -> Option<usize> {
        match self {
            Route::To(i) => Some(*i),
            Route::Nowhere => None,
        }
    }
}

// ---------------------------------------------------------------------------
// **ADR-553：修饰键状态机**（AUI §5 键盘焦点遍历）
//
// ## 为什么要有它
//
// Alt-Tab 需要知道「Alt 是不是按着」。而键盘事件只给出「哪个键按下/抬起」，
// **不给「现在哪些修饰键按着」** —— 那是一个需要累积的状态。
//
// ## 为什么放在 `aui-input` 而不是内核
//
// 内核的 `kbd.rs` 负责「扫描码 → ASCII」。而「Alt 按着时 Tab 是切换」
// 是**UI 语义**，不是硬件语义。放在内核里会让内核知道窗口管理的事。

// ---------------------------------------------------------------------------
// **ADR-558：悬停延迟**（AUI §7.9：手势里的「悬停（带延迟）」）
//
// ## 为什么要延迟
//
// 没延迟时，鼠标从 A 划到 B 的路上会依次穿过 C、D、E，
// **于是 C/D/E 的悬停效果全都闪一下** —— 那不是用户想看的。
//
// ## 一个关键区分
//
// **「刚进入」与「已停留超过阈值」是两件下事。**
//
// | 时刻 | 发生什么 |
// |---|---|
// | 鼠标进入项 i | **计时从 0 开始**，不发悬停事件 |
// | 停留超过阈值 | **发一次**，之后不重发 |
// | 离开项 i | **清计时**，且发「离开」 |
//
// **「不重发」很重要**：否则停留 10 秒会发 600 次悬停事件。

/// **ADR-558**：悬停状态机的一次输出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoverEvent {
    /// 什么都不发。
    None,
    /// **停留超过阈值**：进入第 `i` 项的悬停态。
    Enter(usize),
    /// **离开了原来的悬停项**。
    Leave(usize),
}

/// **ADR-558**：悬停延迟状态机。
///
/// ## 时间由调用方提供
///
/// **本包不读时钟** —— `no_std` 下获取时间的方式每个宿主都不同。
/// 调用方每帧把「现在是第几毫秒」传进来，**这样它可以被完全确定地测**。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoverDelay {
    /// 当前鼠标在哪个项上（`None` = 不在任何项上）。
    hot: Option<usize>,
    /// 进入当前项的时刻（毫秒）。
    since_ms: u64,
    /// **已经发过「进入」了吗** —— 防止重发。
    fired: bool,
    /// 阈值（毫秒）。
    delay_ms: u64,
}

impl HoverDelay {
    /// 新状态。
    ///
    /// `delay_ms` 是「停留多久才算悬停」。**文档 §615 要求它走 Theme**，
    /// 但 `Theme` 本包尚未实现 —— 所以本片先由调用方传入，将来接 Theme 时换一个来源即可。
    pub const fn new(delay_ms: u64) -> Self {
        Self { hot: None, since_ms: 0, fired: false, delay_ms }
    }

    /// 当前已经算悬停的项（`None` = 还没到时间 / 不在任何项上）。
    pub const fn hovering(&self) -> Option<usize> {
        if self.fired { self.hot } else { None }
    }

    /// **每帧调一次**：告诉它「现在鼠标在哪、现在几点」。
    pub fn update(&mut self, now_ms: u64, hot: Option<usize>) -> HoverEvent {
        // **换了项**（含从有到无、从无到有）
        if hot != self.hot {
            let old = self.hot;
            self.hot = hot;
            self.since_ms = now_ms;
            self.fired = false;
            // 离开旧项优先于进入新项 —— 否则调用方会看到「先进后出」
            return match old {
                Some(o) => HoverEvent::Leave(o),
                None => HoverEvent::None,
            };
        }
        // **同一项**：看是否到时间
        if !self.fired {
            if let Some(i) = self.hot {
                // 用饱和减：时钟回拨也不会下溢
                if now_ms.saturating_sub(self.since_ms) >= self.delay_ms {
                    self.fired = true;
                    return HoverEvent::Enter(i);
                }
            }
        }
        HoverEvent::None
    }

    /// 强制重置（例如窗口失去焦点时）。
    pub fn reset(&mut self) {
        self.hot = None;
        self.since_ms = 0;
        self.fired = false;
    }
}

// ---------------------------------------------------------------------------
// **ADR-573：手势识别**（AUI §7.9：七种手势）
//
// 文档 622 行：「手势：点击、**双击**、**右键**、拖动（带阈值）、
// 悬停（带延迟）、**滚轮**、键盘焦点遍历」。
//
// ## 已有与本片
//
// | 手势 | 状态 |
// |---|---|
// | 点击 | ✅ `Router::on_button` |
// | 悬停（带延迟）| ✅ `HoverDelay`（ADR-558）|
// | 键盘焦点遍历 | ✅ `Router::on_key` / `Modifiers` |
// | **双击** | ❌ 本片 |
// | **右键** | ❌ 本片 |
// | **滚轮** | ❌ 本片 |
// | 拖动（带阈值）| ❌ **未做** —— 本片不做 |
//
// ## 为什么单独一个结构体
//
// `Router` 管的是「去哪个窗口」；**手势识别管的是「这是什么动作」**。
// 两件事分开，才能各自测。

/// **ADR-573**：一个按键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// 左键。
    Left,
    /// 右键。
    Right,
    /// 中键（滚轮按下）。
    Middle,
}

/// **ADR-573**：识别出的手势。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// 不是一个完整手势（还在等第二次按下 / 抬起）。
    None,
    /// 单击。
    Click,
    /// **双击**（两次左键在阈值内）。
    DoubleClick,
    /// **右键单击**。
    RightClick,
    /// **滚轮**（`up = true` 向上）。
    Wheel { up: bool },
    /// **ADR-574：拖动**（移动超过阈值后发一次）。
    Drag,
}

/// **ADR-573**：手势识别器。
///
/// ## 它只记一件事
///
/// 「**上一次左键点击是什么时候、在哪里**」—— 双击靠它判定。
///
/// ## 双击的三个条件
///
/// | 条件 | 为什么 |
/// |---|---|
/// | 两次都是左键 | 右键不参与双击 |
/// | 间隔 ≤ 阈值 | 否则是两次单击 |
/// | **位置相近** | 否则是两个不同地方的点击 |
///
/// **第三条容易被忽略** —— 没它的话，在 A 点一下、马上在 B 点一下
/// 会被当成双击。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gestures {
    /// 上一次左键点击的时刻（`u64::MAX` = 没有）。
    last_ms: u64,
    /// 上一次左键点击的位置。
    last_pos: (i32, i32),
    /// 双击间隔阈值（毫秒）。
    dbl_ms: u64,
    /// 双击位置容差（像素）。
    dbl_slop: i32,
    /// **ADR-574**：拖动阈值（像素）。移动超过它才算拖动。
    drag_slop: i32,
    /// **ADR-574**：按下时的位置（`None` = 没按下）。
    press_pos: Option<(i32, i32)>,
    /// **ADR-574**：已经算拖动了吗。
    dragging: bool,
}

impl Gestures {
    /// 新识别器。默认阈值：**500 ms / 4 px**。
    ///
    /// **为什么是 500ms**：主流桌面都在 400–500 区间。
    /// **为什么是 4px**：手持点击的抖动常在 1–3 px。
    pub const fn new() -> Self {
        Self {
            last_ms: u64::MAX,
            last_pos: (0, 0),
            dbl_ms: 500,
            dbl_slop: 4,
            drag_slop: 5,
            press_pos: None,
            dragging: false,
        }
    }

    /// 自定义阈值。
    pub const fn with(dbl_ms: u64, dbl_slop: i32) -> Self {
        Self {
            last_ms: u64::MAX,
            last_pos: (0, 0),
            dbl_ms,
            dbl_slop,
            drag_slop: 5,
            press_pos: None,
            dragging: false,
        }
    }

    /// **按下**：返回识别出的手势。
    pub fn press(&mut self, now_ms: u64, pos: (i32, i32), b: Button) -> Gesture {
        match b {
            Button::Right => Gesture::RightClick,
            Button::Middle => Gesture::None,
            Button::Left => {
                // **先看是不是双击**
                let near = (pos.0 - self.last_pos.0).abs() <= self.dbl_slop
                    && (pos.1 - self.last_pos.1).abs() <= self.dbl_slop;
                let quick = self.last_ms != u64::MAX
                    && now_ms >= self.last_ms
                    && now_ms - self.last_ms <= self.dbl_ms;
                if near && quick {
                    // **消耗掉** —— 否则三次快点会算两次双击
                    self.last_ms = u64::MAX;
                    Gesture::DoubleClick
                } else {
                    self.last_ms = now_ms;
                    self.last_pos = pos;
                    Gesture::Click
                }
            }
        }
    }

    /// **ADR-574：按下**（记住位置，供拖动判定用）。
    ///
    /// **它不返回手势** —— 按下本身不是一个手势，抬起时才知道是单击还是拖动。
    pub fn begin(&mut self, pos: (i32, i32)) {
        self.press_pos = Some(pos);
        self.dragging = false;
    }

    /// **ADR-574：按下后的移动**。
    ///
    /// ## 三个回答
    ///
    /// | 情形 | 返回 |
    /// |---|---|
    /// | 没按下 | `Gesture::None` |
    /// | 移动 ≤ 阈值 | `Gesture::None`（**还是点击**）|
    /// | 移动 > 阈值 | `Gesture::Drag`（**第一次超阈值时只发一次**）|
    ///
    /// ## 为什么只发一次
    ///
    /// **拖动是一个持续状态，不是一串事件。**
    /// 每次移动都发 `Drag` 会让调用方分不清「开始拖」与「拖中」。
    pub fn moved(&mut self, pos: (i32, i32)) -> Gesture {
        let start = match self.press_pos {
            Some(p) => p,
            None => return Gesture::None,
        };
        // 已经在拖了 → 不重发
        if self.dragging {
            return Gesture::None;
        }
        let dx = (pos.0 - start.0).abs();
        let dy = (pos.1 - start.1).abs();
        // **用欧几得距离的平方比较**：避开开方，也避开溢出
        let slop = self.drag_slop as i64;
        if (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64) > slop * slop {
            self.dragging = true;
            return Gesture::Drag;
        }
        Gesture::None
    }

    /// **ADR-574：抬起**（结束拖动或确认点击）。
    ///
    /// **返回 `Click` 只当下位置仍在阈值内** ——
    /// 否则一次拖动的抬起会被当成单击。
    pub fn end(&mut self, pos: (i32, i32)) -> Gesture {
        let start = match self.press_pos {
            Some(p) => p,
            None => return Gesture::None,
        };
        let was_dragging = self.dragging;
        self.press_pos = None;
        self.dragging = false;
        if was_dragging {
            return Gesture::None;
        }
        let dx = (pos.0 - start.0).abs();
        let dy = (pos.1 - start.1).abs();
        let slop = self.drag_slop as i64;
        if (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64) > slop * slop {
            // 没超阈值时不发 Drag，但抬起时已超 → 也不算点击
            return Gesture::None;
        }
        Gesture::Click
    }

    /// 当前是否处于拖动态（**供 611 行的「拖动中禁用动画」用**）。
    pub const fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// **滚轮**：`delta` 负数向上、正数向下。
    ///
    /// **为什么接 `i32` 而不是一个布尔**：高分辨滚轮一次可以报 120 个单位，
    /// **它本身就是一个量**。把它压成布尔会丢掉快慢。
    pub fn wheel(&mut self, delta: i32) -> Gesture {
        if delta == 0 {
            return Gesture::None;
        }
        Gesture::Wheel { up: delta < 0 }
    }

    /// 清掉双击记忆（例如焦点切走时）。
    pub fn reset(&mut self) {
        self.last_ms = u64::MAX;
    }
}

impl Default for Gestures {
    fn default() -> Self {
        Self::new()
    }
}

/// **ADR-553**：一个键的物理标识。
///
/// **不用 ASCII** —— Alt 根本没有 ASCII 码。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// 左或右 Alt。
    Alt,
    /// Tab。
    Tab,
    /// Esc。
    Esc,
    /// 其它键（本片不关心）。
    Other,
}

/// **ADR-553**：一次键盘动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// 按下。
    Down,
    /// 抬起。
    Up,
}

/// **ADR-553**：Alt-Tab 要做的事。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabCmd {
    /// 本次按键与 Alt-Tab 无关。
    None,
    /// **Alt 按下** → 打开切换器。
    Open,
    /// **Alt 按着时 Tab 按下** → 往后移一个。
    Advance,
    /// **Alt 抬起** → 结束并提层。
    Close,
}

/// **ADR-553**：修饰键状态机。
///
/// ## 它只记一件事
///
/// 「**Alt 现在是不是按着**」。
///
/// ## 三个容易写错的地方
///
/// | 容易错 | 后果 |
/// |---|---|
/// | 不记 Alt 的抬起 | 下次按 Tab 会被当成切换 |
/// | 把 Tab 的抬起也算 Advance | 一次按 Tab 跳两个 |
/// | 忽略 Esc | 无法取消切换 |
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modifiers {
    alt_down: bool,
}

impl Modifiers {
    /// 新状态（无任何修饰键）。
    pub const fn new() -> Self {
        Self { alt_down: false }
    }

    /// Alt 是否按着。
    pub const fn alt_down(&self) -> bool {
        self.alt_down
    }

    /// **吃一个键盘动作，返 Alt-Tab 要做的事。**
    ///
    /// **它同时更新自己的状态** —— 调用方不用再管 `alt_down`。
    pub fn feed(&mut self, k: Key, a: KeyAction) -> TabCmd {
        match (k, a) {
            // **Alt 按下 → 打开**。重复按不重开（状态机那边已经幂等）。
            (Key::Alt, KeyAction::Down) => {
                let was = self.alt_down;
                self.alt_down = true;
                if was { TabCmd::None } else { TabCmd::Open }
            }
            // **Alt 抬起 → 结束**。没按过就不结束。
            (Key::Alt, KeyAction::Up) => {
                let was = self.alt_down;
                self.alt_down = false;
                if was { TabCmd::Close } else { TabCmd::None }
            }
            // **Tab 按下且 Alt 按着 → 往后移**。
            //
            // **Tab 抬起不算** —— 否则一次按键跳两个。
            (Key::Tab, KeyAction::Down) => {
                if self.alt_down { TabCmd::Advance } else { TabCmd::None }
            }
            (Key::Tab, KeyAction::Up) => TabCmd::None,
            // **Esc → 取消**（返 `None`，调用方自己取消）。
            (Key::Esc, KeyAction::Down) => TabCmd::None,
            _ => TabCmd::None,
        }
    }

    /// 强制复位（例如窗口失去焦点时，Alt 抬起消息可能永远不来）。
    pub fn reset(&mut self) {
        self.alt_down = false;
    }
}

impl Default for Modifiers {
    fn default() -> Self {
        Self::new()
    }
}

/// 输入路由器。
///
/// ## 状态机
///
/// ```text
/// 指针移动:
///   有 grab → 去 grab（不看 hit）
///   无 grab → 去 hit（并更新 hot）
///
/// 按键:
///   按下 → 去 hit；若 hit 存在 则 grab = hit、last_button = hit
///   抬起 → 去 grab（如果有）否则 hit；**然后 grab = None**
///
/// 键盘:
///   去 focus（与指针无关）
/// ```
pub struct Router {
    focus: Option<usize>,
    pointer_grab: Option<usize>,
    hot: Option<usize>,
    last_button: Option<usize>,
    /// **ADR-537**：按下时命中的是空白。
    ///
    /// 实测：它与 `pointer_grab == None` 不是同一件事 ——
    /// 「没按下」与「按在空白上」都是 `None`，但抬起行为完全不同。
    pressed_on_empty: bool,
}

impl Router {
    /// 新路由器（无焦点、无抓取）。
    pub const fn new() -> Router {
        Router { focus: None, pointer_grab: None, hot: None, last_button: None, pressed_on_empty: false }
    }

    /// 当前键盘焦点。
    pub const fn focus(&self) -> Option<usize> {
        self.focus
    }

    /// 当前指针抓取者。
    pub const fn pointer_grab(&self) -> Option<usize> {
        self.pointer_grab
    }

    /// 当前指针所在窗口。
    pub const fn hot(&self) -> Option<usize> {
        self.hot
    }

    /// 最后按下的窗口。
    pub const fn last_button(&self) -> Option<usize> {
        self.last_button
    }

    /// 显式设焦点（例如新窗口弹出）。
    pub fn set_focus(&mut self, id: Option<usize>) {
        self.focus = id;
    }

    /// **指针移动**。
    ///
    /// `hit` 是合成器算出的命中结果（`Compositor::hit_test`）。
    ///
    /// **有抓取时不看 `hit`** —— 那就是「拖动期间锁定」。
    pub fn on_pointer_move(&mut self, hit: Option<usize>) -> Route {
        self.hot = hit;
        match self.pointer_grab {
            Some(g) => Route::To(g),
            None => match hit {
                Some(h) => Route::To(h),
                None => Route::Nowhere,
            },
        }
    }

    /// **按键**。
    ///
    /// **按下**：去命中窗口，并把它设为抓取者。
    /// **抬起**：去抓取者（如果有），**然后释放抓取**。
    pub fn on_button(&mut self, hit: Option<usize>, pressed: bool) -> Route {
        if pressed {
            self.last_button = hit;
            // **ADR-537：记下「按在空白上」** —— 它与「没按下」不同。
            self.pressed_on_empty = hit.is_none();
            if let Some(h) = hit {
                self.pointer_grab = Some(h);
            }
            match hit {
                Some(h) => Route::To(h),
                None => Route::Nowhere,
            }
        } else {
            // **抬起去抓取者** —— 哪怕指针已经移到别处
            //
            // **ADR-537**：旧写法 `pointer_grab.or(hit)` 在「按在空白上、拖到窗口、
            // 抬起」时会把 `hit`（那时已是拖到的窗口）当成目标 ——
            // 于是抬起被算成那个窗口的点击。**按在空白上不是点击。**
            let target = if self.pressed_on_empty { None } else { self.pointer_grab.or(hit) };
            // **抬起后必须释放**，否则下一次拖动会被误锁
            self.pointer_grab = None;
            self.last_button = None;
            self.pressed_on_empty = false;
            match target {
                Some(t) => Route::To(t),
                None => Route::Nowhere,
            }
        }
    }

    /// **键盘事件**：去焦点，与指针无关。
    pub fn on_key(&self) -> Route {
        match self.focus {
            Some(f) => Route::To(f),
            None => Route::Nowhere,
        }
    }

    /// **强制释放抓取**（例如窗口被关掉）。
    pub fn release_grab(&mut self) -> Option<usize> {
        let g = self.pointer_grab.take();
        self.last_button = None;
        g
    }
}

impl Default for Router {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- F1（承重）：点 A 只让 A 收到

    #[test]
    fn f1_click_goes_only_to_hit_window() {
        let mut r = Router::new();
        let route = r.on_button(Some(1), true);
        assert_eq!(route, Route::To(1), "**F1：只能给命中的那个**");
        assert_eq!(r.pointer_grab(), Some(1), "按下即抓取");
    }

    #[test]
    fn f1b_click_on_other_window_goes_there() {
        let mut r = Router::new();
        assert_eq!(r.on_button(Some(0), true), Route::To(0));
        assert_eq!(r.on_button(Some(0), false), Route::To(0));
        // 再点另一个
        assert_eq!(r.on_button(Some(2), true), Route::To(2));
        assert_eq!(r.pointer_grab(), Some(2), "抓取已换人");
    }

    // ---- F2（承重）：点空白 ⇒ 无窗口收到

    #[test]
    fn f2_click_on_empty_goes_nowhere() {
        let mut r = Router::new();
        let route = r.on_button(None, true);
        assert_eq!(route, Route::Nowhere, "**F2：点空白不能有人收到**");
        assert!(!route.is_some());
        assert_eq!(r.pointer_grab(), None, "空白不建抓取");
    }

    #[test]
    fn f2b_move_on_empty_goes_nowhere() {
        let mut r = Router::new();
        assert_eq!(r.on_pointer_move(None), Route::Nowhere);
    }

    // ---- **ADR-537：一个真实缺陷**（按空白后抬起）----

    /// **F2c：按在空白上、拖到窗口、抬起 ⇒ 仍不能回窗口。**
    ///
    /// 实测（ADR-537）：旧 `on_button(None, true)` 不建抓取，
    /// 而抬起时走的是 `pointer_grab.or(hit)` —— **`hit` 那时已经是拖到的窗口了**，
    /// 于是抬起被算成那个窗口的点击。
    ///
    /// **不是用户做的事。**
    #[test]
    fn f2c_press_on_empty_then_release_on_window_stays_nowhere() {
        let mut r = Router::new();
        // 按在空白上
        assert_eq!(r.on_button(None, true), Route::Nowhere);
        // 拖到窗口 A（id=1）上
        let _ = r.on_pointer_move(Some(1));
        // 抬起在 A 上——**仍然不能回 A**
        assert_eq!(
            r.on_button(Some(1), false),
            Route::Nowhere,
            "**按在空白上时，抬起不能变成窗口点击**"
        );
    }

    // ---- F3（承重）：拖动中移出 A → 抬起仍回 A

    #[test]
    fn f3_drag_outside_still_returns_to_origin() {
        let mut r = Router::new();
        // 在 A（id=1）上按下
        assert_eq!(r.on_button(Some(1), true), Route::To(1));
        // 拖到 A 外面（命中空白）
        assert_eq!(r.on_pointer_move(None), Route::To(1), "**F3：拖出后仍去 A**");
        // 拖到另一个窗口 B（id=2）上
        assert_eq!(r.on_pointer_move(Some(2)), Route::To(1), "**F3：拖到 B 上也仍去 A**");
        // 抬起 —— 仍回 A
        assert_eq!(r.on_button(Some(2), false), Route::To(1), "**F3：抬起必须回 A**");
    }

    // ---- F4：抬起后抓取释放

    #[test]
    fn f4_release_after_button_up() {
        let mut r = Router::new();
        r.on_button(Some(1), true);
        assert_eq!(r.pointer_grab(), Some(1));
        r.on_button(Some(1), false);
        assert_eq!(r.pointer_grab(), None, "**F4：抬起后必须释放**");
    }

    #[test]
    fn f4b_after_release_move_follows_hit_again() {
        let mut r = Router::new();
        r.on_button(Some(1), true);
        r.on_button(Some(1), false);
        // 释放后移动应跟命中
        assert_eq!(r.on_pointer_move(Some(2)), Route::To(2), "F4b：释放后恢复跟随");
    }

    #[test]
    fn f4c_button_up_without_press_does_not_lock() {
        let mut r = Router::new();
        // 没按过就抬起：去命中，不建抓取
        assert_eq!(r.on_button(Some(3), false), Route::To(3));
        assert_eq!(r.pointer_grab(), None);
    }

    // ---- F5：键盘只去焦点

    #[test]
    fn f5_key_goes_only_to_focus() {
        let mut r = Router::new();
        r.set_focus(Some(2));
        // 指针在别处也不影响
        r.on_pointer_move(Some(0));
        assert_eq!(r.on_key(), Route::To(2), "**F5：键盘只去焦点**");
    }

    #[test]
    fn f5b_key_without_focus_goes_nowhere() {
        let r = Router::new();
        assert_eq!(r.on_key(), Route::Nowhere, "F5b：无焦点时无人接收");
    }

    #[test]
    fn f5c_focus_independent_of_pointer() {
        let mut r = Router::new();
        r.set_focus(Some(1));
        r.on_button(Some(3), true);
        // 点了 3，但焦点仍在 1
        assert_eq!(r.focus(), Some(1), "F5c：点击不改键盘焦点");
    }

    // ---- 其余

    #[test]
    fn hot_tracks_pointer_even_while_grabbed() {
        let mut r = Router::new();
        r.on_button(Some(1), true);
        r.on_pointer_move(Some(5));
        assert_eq!(r.hot(), Some(5), "指针位置照常跟踪");
        assert_eq!(r.pointer_grab(), Some(1), "但抓取不变");
    }

    #[test]
    fn release_grab_forcibly_unlocks() {
        let mut r = Router::new();
        r.on_button(Some(1), true);
        assert_eq!(r.release_grab(), Some(1));
        assert_eq!(r.pointer_grab(), None);
        assert_eq!(r.on_pointer_move(Some(2)), Route::To(2), "强制释放后跟命中");
    }

    #[test]
    fn last_button_tracks_press() {
        let mut r = Router::new();
        r.on_button(Some(4), true);
        assert_eq!(r.last_button(), Some(4));
        r.on_button(Some(4), false);
        assert_eq!(r.last_button(), None, "抬起后清空");
    }

    #[test]
    fn route_helpers() {
        assert!(Route::To(0).is_some());
        assert!(!Route::Nowhere.is_some());
        assert_eq!(Route::To(7).id(), Some(7));
        assert_eq!(Route::Nowhere.id(), None);
    }

    // ---- **ADR-553：修饰键状态机** ----

    /// **完整的 Alt-Tab 序列**：Alt↓ Tab↓ Tab↓ Alt↑。
    #[test]
    fn alt_tab_sequence() {
        let mut m = Modifiers::new();
        assert_eq!(m.feed(Key::Alt, KeyAction::Down), TabCmd::Open);
        assert_eq!(m.feed(Key::Tab, KeyAction::Down), TabCmd::Advance);
        // **Tab 抬起不算** —— 否则一次按键跳两个
        assert_eq!(m.feed(Key::Tab, KeyAction::Up), TabCmd::None);
        assert_eq!(m.feed(Key::Tab, KeyAction::Down), TabCmd::Advance);
        assert_eq!(m.feed(Key::Alt, KeyAction::Up), TabCmd::Close);
    }

    /// **单独按 Tab 不算切换**。
    #[test]
    fn tab_without_alt_is_nothing() {
        let mut m = Modifiers::new();
        assert_eq!(m.feed(Key::Tab, KeyAction::Down), TabCmd::None);
        assert_eq!(m.feed(Key::Tab, KeyAction::Up), TabCmd::None);
        assert!(!m.alt_down());
    }

    /// **Alt 抬起后再按 Tab 不能再切换**（否则 Alt —— 漏抬起就会卡住）。
    #[test]
    fn tab_after_alt_up_is_nothing() {
        let mut m = Modifiers::new();
        m.feed(Key::Alt, KeyAction::Down);
        m.feed(Key::Alt, KeyAction::Up);
        assert!(!m.alt_down());
        assert_eq!(m.feed(Key::Tab, KeyAction::Down), TabCmd::None, "Alt 抬起后 Tab 不能再切换");
    }

    /// **重复 Alt 按下不重开**（长按会产生多次按下消息）。
    #[test]
    fn repeated_alt_down_does_not_reopen() {
        let mut m = Modifiers::new();
        assert_eq!(m.feed(Key::Alt, KeyAction::Down), TabCmd::Open);
        assert_eq!(m.feed(Key::Alt, KeyAction::Down), TabCmd::None, "重复 Alt 不能重开");
    }

    /// **没按过 Alt 就抬起不结束**。
    #[test]
    fn alt_up_without_down_is_nothing() {
        let mut m = Modifiers::new();
        assert_eq!(m.feed(Key::Alt, KeyAction::Up), TabCmd::None);
    }

    /// **`reset` 能把卡住的 Alt 清掉**（焦点丢失时抬起消息不来）。
    #[test]
    fn reset_clears_stuck_alt() {
        let mut m = Modifiers::new();
        m.feed(Key::Alt, KeyAction::Down);
        assert!(m.alt_down());
        m.reset();
        assert!(!m.alt_down(), "reset 应清掉 Alt");
        assert_eq!(m.feed(Key::Tab, KeyAction::Down), TabCmd::None);
    }


    // ---- **ADR-558：悬停延迟** ----

    /// **到时间才发一次**。
    #[test]
    fn hover_fires_once_after_delay() {
        let mut h = HoverDelay::new(500);
        // 进入项 0
        assert_eq!(h.update(1000, Some(0)), HoverEvent::None);
        assert_eq!(h.hovering(), None, "刚进入不能算悬停");
        // 过了 499ms —— 还不够
        assert_eq!(h.update(1499, Some(0)), HoverEvent::None);
        // 过了 500ms —— 发
        assert_eq!(h.update(1500, Some(0)), HoverEvent::Enter(0));
        assert_eq!(h.hovering(), Some(0));
        // **不重发**
        assert_eq!(h.update(2000, Some(0)), HoverEvent::None);
        assert_eq!(h.update(9999, Some(0)), HoverEvent::None);
    }

    /// **离开时发 Leave，且清计时**。
    #[test]
    fn hover_leaves_and_resets() {
        let mut h = HoverDelay::new(100);
        h.update(0, Some(2));
        assert_eq!(h.update(100, Some(2)), HoverEvent::Enter(2));
        // 离开
        assert_eq!(h.update(200, None), HoverEvent::Leave(2));
        assert_eq!(h.hovering(), None);
    }

    /// **从 A 划到 B：只发 Leave(A)，不发 Enter(A)**。
    ///
    /// 这一条验的就是「划过去的项不该闪一下」。
    #[test]
    fn hover_does_not_fire_for_passed_items() {
        let mut h = HoverDelay::new(500);
        // 进 A
        assert_eq!(h.update(0, Some(0)), HoverEvent::None);
        // 100ms 后到 B（没停够 500ms）
        assert_eq!(h.update(100, Some(1)), HoverEvent::Leave(0), "应先报离开 A");
        assert_eq!(h.hovering(), None, "A 从未算悬停");
        // B 停够了
        assert_eq!(h.update(600, Some(1)), HoverEvent::Enter(1));
    }

    /// **时钟回拨不下溢**（用饱和减）。
    #[test]
    fn hover_clock_backwards_does_not_underflow() {
        let mut h = HoverDelay::new(100);
        h.update(5000, Some(0));
        // 时钟回拨到 1000
        assert_eq!(h.update(1000, Some(0)), HoverEvent::None, "不能下溢成巨大值");
    }

    /// **不在任何项上时不发任何事件**。
    #[test]
    fn hover_none_stays_silent() {
        let mut h = HoverDelay::new(100);
        assert_eq!(h.update(0, None), HoverEvent::None);
        assert_eq!(h.update(10000, None), HoverEvent::None);
        assert_eq!(h.hovering(), None);
    }

    /// **`reset` 能清掉卡住的悬停态**。
    #[test]
    fn hover_reset_clears() {
        let mut h = HoverDelay::new(10);
        h.update(0, Some(3));
        h.update(10, Some(3));
        assert_eq!(h.hovering(), Some(3));
        h.reset();
        assert_eq!(h.hovering(), None);
        // 重新进入要重新计时
        assert_eq!(h.update(100, Some(3)), HoverEvent::None);
    }


    // ---- **ADR-573：手势识别** ----

    /// **两次快点同一位置 ⇒ 双击**。
    #[test]
    fn double_click_same_spot() {
        let mut g = Gestures::new();
        assert_eq!(g.press(1000, (50, 50), Button::Left), Gesture::Click);
        assert_eq!(g.press(1200, (50, 50), Button::Left), Gesture::DoubleClick);
    }

    /// **间隔超过阈值 ⇒ 两次单击**。
    #[test]
    fn slow_clicks_are_two_singles() {
        let mut g = Gestures::new();
        assert_eq!(g.press(1000, (50, 50), Button::Left), Gesture::Click);
        // 501ms > 500ms 阈值
        assert_eq!(g.press(1501, (50, 50), Button::Left), Gesture::Click, "超时应是单击");
    }

    /// **位置相远 ⇒ 不是双击**（这一条最容易被忽略）。
    #[test]
    fn far_clicks_are_not_double() {
        let mut g = Gestures::new();
        assert_eq!(g.press(1000, (50, 50), Button::Left), Gesture::Click);
        // 快但距离 100px
        assert_eq!(g.press(1050, (150, 150), Button::Left), Gesture::Click, "位置相远不能算双击");
    }

    /// **容差内的小抖动仍算双击**。
    #[test]
    fn small_jitter_still_double() {
        let mut g = Gestures::new();
        assert_eq!(g.press(1000, (50, 50), Button::Left), Gesture::Click);
        // 偏 3px，在 4px 容差内
        assert_eq!(g.press(1100, (53, 52), Button::Left), Gesture::DoubleClick);
    }

    /// **右键不参与双击**。
    #[test]
    fn right_click_is_never_double() {
        let mut g = Gestures::new();
        assert_eq!(g.press(1000, (50, 50), Button::Right), Gesture::RightClick);
        assert_eq!(g.press(1050, (50, 50), Button::Right), Gesture::RightClick, "右键不能变双击");
    }

    /// **双击后消耗记忆 —— 三次快点不能算两次双击**。
    #[test]
    fn double_click_consumes_memory() {
        let mut g = Gestures::new();
        g.press(1000, (50, 50), Button::Left);
        assert_eq!(g.press(1050, (50, 50), Button::Left), Gesture::DoubleClick);
        // 第三次应重新开始
        assert_eq!(g.press(1100, (50, 50), Button::Left), Gesture::Click, "第三次应是新的单击");
    }

    /// **滚轮方向**。
    #[test]
    fn wheel_direction() {
        let mut g = Gestures::new();
        assert_eq!(g.wheel(-120), Gesture::Wheel { up: true }, "负数向上");
        assert_eq!(g.wheel(120), Gesture::Wheel { up: false }, "正数向下");
        assert_eq!(g.wheel(0), Gesture::None, "零不是滚动");
    }

    /// **时钟回拨时不能误判双击**。
    #[test]
    fn clock_backwards_not_double() {
        let mut g = Gestures::new();
        g.press(5000, (50, 50), Button::Left);
        // 时钟回拨到 1000
        assert_eq!(g.press(1000, (50, 50), Button::Left), Gesture::Click, "回拨不能算双击");
    }

    /// **`reset` 能清掉双击记忆**。
    #[test]
    fn reset_clears_double_click_memory() {
        let mut g = Gestures::new();
        g.press(1000, (50, 50), Button::Left);
        g.reset();
        assert_eq!(g.press(1050, (50, 50), Button::Left), Gesture::Click, "reset 后不能算双击");
    }


    // ---- **ADR-574：拖动阈值** ----

    /// **小移动不算拖动 —— 抬起仍是点击**。
    #[test]
    fn small_move_is_still_click() {
        let mut g = Gestures::new();
        g.begin((50, 50));
        // 移 3px（在 5px 阈值内）
        assert_eq!(g.moved((53, 50)), Gesture::None, "小移动不能算拖动");
        assert!(!g.is_dragging());
        assert_eq!(g.end((53, 50)), Gesture::Click, "抬起应仍是点击");
    }

    /// **超阈值只发一次 Drag**。
    #[test]
    fn drag_fires_once() {
        let mut g = Gestures::new();
        g.begin((50, 50));
        assert_eq!(g.moved((100, 50)), Gesture::Drag, "超阈值应发 Drag");
        assert!(g.is_dragging());
        // **再移动不重发**
        assert_eq!(g.moved((150, 50)), Gesture::None, "拖中不重发");
        assert_eq!(g.moved((200, 200)), Gesture::None);
    }

    /// **拖动后的抬起不是点击**。
    #[test]
    fn drag_end_is_not_click() {
        let mut g = Gestures::new();
        g.begin((50, 50));
        assert_eq!(g.moved((100, 50)), Gesture::Drag);
        assert_eq!(g.end((100, 50)), Gesture::None, "拖动后抬起不能算点击");
        assert!(!g.is_dragging(), "抬起后应退出拖动态");
    }

    /// **没按下时移动/抬起都是 None**。
    #[test]
    fn move_without_press_is_none() {
        let mut g = Gestures::new();
        assert_eq!(g.moved((100, 100)), Gesture::None);
        assert_eq!(g.end((100, 100)), Gesture::None);
        assert!(!g.is_dragging());
    }

    /// **对角线上的超阈值也要算**（用平方比较的意义）。
    #[test]
    fn diagonal_drag_counts() {
        let mut g = Gestures::new();
        g.begin((0, 0));
        // (4,4) 的距离是 5.66 > 5，应算拖动
        assert_eq!(g.moved((4, 4)), Gesture::Drag, "(4,4) 距离 5.66 应超阈值");
    }

    /// **刚好在阈值上不算拖动**（严格大于才算）。
    #[test]
    fn exactly_at_slop_is_not_drag() {
        let mut g = Gestures::new();
        g.begin((0, 0));
        // (5,0) 距离恰好 5，不 > 5
        assert_eq!(g.moved((5, 0)), Gesture::None, "恰好在阈值上不算拖动");
        assert_eq!(g.end((5, 0)), Gesture::Click);
    }

    /// **抬起时才超阈值 → 也不算点击**（否则一次拖动会被当成单击）。
    #[test]
    fn end_far_away_is_not_click() {
        let mut g = Gestures::new();
        g.begin((50, 50));
        // 中间没有 moved，直接在远处抬起
        assert_eq!(g.end((200, 200)), Gesture::None, "远处抬起不能算点击");
    }

}
