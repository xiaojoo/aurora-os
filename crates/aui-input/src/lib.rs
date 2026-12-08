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
}
