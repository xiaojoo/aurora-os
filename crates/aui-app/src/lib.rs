//! **ADR-467**：AuroraUI 应用框架 —— **事件循环与窗口协议客户端**。
//!
//! ## 本 crate 不做什么
//!
//! 不渲染、不合成、不传输消息。它只把「一帧里该做什么、什么顺序」
//! 变成一个**可测的函数**。
//!
//! ## 为什么循环的形状比功能列表重要
//!
//! AUI §3.2 明写这是「本方案最容易踩坑的地方」。这个仓库已经因为
//! 「在 UI 主循环里做同步长等待」裁过**三次**：
//!
//! | 事故 | 根因 | 读数 |
//! |---|---|---|
//! | §305 S9h | 主循环里同步 spawn | 响应 16 s → 0.03 s |
//! | §312 S9o | 每 tick 整帧搬 4 MB | 点击卡顿 |
//! | S6u | 每次扫完 8 KiB 环 | 鼠标移动卡顿 |
//!
//! 所以 [`Loop::tick`] 把四条硬约束做成了**代码形状**：单线程不阻塞、
//! **输入优先**、**脏区驱动**、不依赖立刻唤醒。

#![cfg_attr(not(test), no_std)]

use aui_core::{Px, Rect};

// --------------------------------------------------------------------------- 窗口协议（§3.3）

/// 窗口状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WinState {
    /// 正常。
    #[default]
    Normal,
    /// 最大化。
    Maximized,
    /// 最小化。
    Minimized,
    /// 全屏。
    Fullscreen,
}

/// 客户端发给合成器的消息（AUI §3.3 的子集）。
///
/// **本片只定义形状，不实现传输** —— 传输需要共享内存与句柄，
/// 那是 `SYS_*` 层的事。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientMsg {
    /// 创建窗口。
    CreateWindow {
        /// 宽。
        w: Px,
        /// 高。
        h: Px,
    },
    /// 指定下一帧用哪块表面句柄。
    Attach {
        /// 表面句柄值。
        surface: u32,
    },
    /// 声明脏矩形（可多条）。
    Damage {
        /// 脏矩形。
        r: Rect,
    },
    /// **原子提交**：attach + damage 生效。
    Commit,
    /// 改窗口状态。
    SetState(WinState),
}

/// 输入事件（§3.7）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// 指针移动（相对于窗口）。
    PointerMotion {
        /// x。
        x: Px,
        /// y。
        y: Px,
    },
    /// 按键。
    Button {
        /// 按键编号。
        code: u8,
        /// 是否按下。
        pressed: bool,
    },
    /// 键盘。
    Key {
        /// 键码。
        code: u32,
        /// 是否按下。
        pressed: bool,
    },
    /// 滚轮。
    Axis {
        /// 滚轮量（有符号）。
        delta: i32,
    },
    /// 窗口关闭请求。
    CloseRequest,
}

/// 服务器（合成器）发给客户端的消息。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerMsg {
    /// 要求改尺寸/状态（客户端须重画后 commit）。
    Configure {
        /// 宽。
        w: Px,
        /// 高。
        h: Px,
        /// 新状态。
        state: WinState,
    },
    /// **上一帧已被使用，可画下一帧**（节流）。
    FrameDone {
        /// 时间戳。
        time: u64,
    },
    /// 输入事件。
    Input(InputEvent),
    /// 获得焦点。
    FocusIn,
    /// 失去焦点。
    FocusOut,
}

// --------------------------------------------------------------------------- 事件循环（§3.2）

/// 输入源。
///
/// **为什么是 trait**：循环不应该知道输入从哪来（`SYS_INPUT_POLL`、
/// 或测试里的固定序列）。这样判据可以直接喂事件。
pub trait InputSource {
    /// 取一批事件（**不得阻塞**）。
    fn poll(&mut self, out: &mut [InputEvent]) -> usize;
}

/// 一次 `tick` 的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TickResult {
    /// 本 tick 取到的输入件数。
    pub inputs: usize,
    /// 本 tick 是否成功提交。带回执的后端拒绝提交时为 `false`。
    pub presented: bool,
    /// 本 tick 是否因输入优先而**推迟**了合成。
    pub deferred: bool,
    /// 残留的脏区（`presented` 后为 `false`）。
    pub dirty: bool,
}

/// ADR-467 的一帧预算。仅用于有单调时钟的 [`Loop::tick_at`]。
pub const FRAME_BUDGET_MS: u64 = 16;

#[derive(Clone, Copy, Debug)]
enum Frame {
    Clean,
    Dirty,
    DeferredSince(u64),
    Retry,
}

/// 事件循环状态。
///
/// ## 四条硬约束的落地
///
/// | 约束 | 实现 |
/// |---|---|
/// | 单线程 + 不阻塞 | `tick()` 不做任何等待 |
/// | **输入优先** | **先**取输入；`tick` 遇输入就推迟，`tick_at` 最多推迟一帧预算 |
/// | **脏区驱动** | `dirty == false` ⇒ **不调 `present`** |
/// | 不依赖立刻唤醒 | `tick()` 由调用方驱动 |
#[derive(Clone, Copy, Debug)]
pub struct Loop {
    frame: Frame,
    presented_once: bool,
}

impl Loop {
    /// 新循环（初始为脏，因为第一帧必须画）。
    pub const fn new() -> Loop {
        Loop { frame: Frame::Dirty, presented_once: false }
    }

    /// 标记有脏区。持续变化不能重置已开始的等待或取消重试。
    pub fn mark_dirty(&mut self) {
        if !self.is_dirty() {
            self.frame = Frame::Dirty;
        }
    }

    /// 当前是否脏。
    pub const fn is_dirty(&self) -> bool {
        !matches!(self.frame, Frame::Clean)
    }

    /// 是否至少合成过一次。
    pub const fn has_presented(&self) -> bool {
        self.presented_once
    }

    /// 无时钟的兼容入口。持续输入的应用应使用 [`Self::tick_at`]。
    ///
    /// ## 顺序（这就是§3.2 的第 2 条）
    ///
    /// 1. **先取输入**（不阻塞）；
    /// 2. 有输入 ⇒ **本 tick 不合成**（返回 `deferred = true`）。
    ///    理由：先合成会「点在旧画面上」。
    /// 3. 无输入 且脏 ⇒ 合成一次，清脏区；
    /// 4. 无输入 且不脏 ⇒ **一个字都不写**（不调 `present`）。
    pub fn tick<F>(&mut self, input: &mut dyn InputSource, buf: &mut [InputEvent], present: F) -> TickResult
    where
        F: FnOnce(),
    {
        self.step(None, input, buf, || {
            present();
            true
        })
    }

    /// 用调用方的单调毫秒时钟驱动一帧。每次先取一批输入，首次因输入推迟时开始计时。
    /// 空闲即可提交，持续输入则在满 [`FRAME_BUDGET_MS`] 后的首次调用尝试提交。
    /// `present` 仅在完整提交成功时返回 `true`。拒绝后保留脏区，下次调用立即重试。
    /// 调用方处理 `buf[..result.inputs]` 后如有画面变化，应再次调用 [`Self::mark_dirty`]。
    pub fn tick_at<F>(
        &mut self,
        now_ms: u64,
        input: &mut dyn InputSource,
        buf: &mut [InputEvent],
        present: F,
    ) -> TickResult
    where
        F: FnOnce() -> bool,
    {
        self.step(Some(now_ms), input, buf, present)
    }

    fn step<F>(
        &mut self,
        now_ms: Option<u64>,
        input: &mut dyn InputSource,
        buf: &mut [InputEvent],
        present: F,
    ) -> TickResult
    where
        F: FnOnce() -> bool,
    {
        let inputs = input.poll(buf);
        let deferred = inputs != 0 && match (now_ms, self.frame) {
            (Some(now), Frame::Dirty) => {
                self.frame = Frame::DeferredSince(now);
                true
            }
            (Some(now), Frame::DeferredSince(start)) => now.saturating_sub(start) < FRAME_BUDGET_MS,
            (Some(_), Frame::Retry) => false,
            _ => true,
        };
        let mut presented = false;
        if self.is_dirty() && !deferred {
            presented = present();
            self.presented_once |= presented;
            self.frame = if presented { Frame::Clean } else { Frame::Retry };
        }
        TickResult { inputs, presented, deferred, dirty: self.is_dirty() }
    }
}

impl Default for Loop {
    fn default() -> Self {
        Self::new()
    }
}

// --------------------------------------------------------------------------- 空输入源

/// 永远无事件的输入源。
///
/// **为什么需要**：测试里「无输入」是一个真实状态，
/// 而用 `Option<&mut dyn InputSource>` 会让 `tick` 的每个调用点都要多一层判断。
pub struct NoInput;

impl InputSource for NoInput {
    fn poll(&mut self, _out: &mut [InputEvent]) -> usize {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个可控的输入源：每次 `poll` 取一批预置事件，取完就空。
    struct ScriptedInput {
        events: &'static [InputEvent],
        pos: usize,
    }

    impl InputSource for ScriptedInput {
        fn poll(&mut self, out: &mut [InputEvent]) -> usize {
            let mut n = 0;
            while self.pos < self.events.len() && n < out.len() {
                out[n] = self.events[self.pos];
                self.pos += 1;
                n += 1;
            }
            n
        }
    }

    // ---- E1（承重）：无脏区 ⇒ present 一次都不调

    #[test]
    fn e1_no_dirty_never_presents() {
        let mut lp = Loop::new();
        let mut input = NoInput;
        let mut buf = [InputEvent::CloseRequest; 4];

        // 第一次：初始是脏的，应合成一次
        let mut calls = 0;
        let r1 = lp.tick(&mut input, &mut buf, || calls += 1);
        assert!(r1.presented, "E1：首帧必须合成");
        assert_eq!(calls, 1);
        assert!(!lp.is_dirty(), "合成后应清脏");

        // 之后应永远不再调 present
        let mut i = 0;
        while i < 10 {
            let r = lp.tick(&mut input, &mut buf, || calls += 1);
            assert!(!r.presented, "E1：无脏区时必须不合成");
            i += 1;
        }
        assert_eq!(calls, 1, "E1：**present 总共只能调 1 次**");
    }

    #[test]
    fn e1b_mark_dirty_allows_one_more_present() {
        let mut lp = Loop::new();
        let mut input = NoInput;
        let mut buf = [InputEvent::CloseRequest; 4];
        let mut calls = 0;
        lp.tick(&mut input, &mut buf, || calls += 1);
        lp.mark_dirty();
        let r = lp.tick(&mut input, &mut buf, || calls += 1);
        assert!(r.presented, "标脏后应再合成一次");
        assert_eq!(calls, 2);
    }

    // ---- E2（承重）：有输入 ⇒ 本 tick 不合成

    #[test]
    fn e2_input_defers_presentation() {
        static EV: [InputEvent; 1] = [InputEvent::Button { code: 1, pressed: true }];
        let mut lp = Loop::new();
        let mut input = ScriptedInput { events: &EV, pos: 0 };
        let mut buf = [InputEvent::CloseRequest; 4];
        let mut calls = 0;

        let r = lp.tick(&mut input, &mut buf, || calls += 1);
        assert_eq!(r.inputs, 1, "E2：取到一个输入");
        assert!(r.deferred, "**E2：有输入必须推迟合成**");
        assert!(!r.presented, "E2：本 tick 不能合成");
        assert_eq!(calls, 0, "E2：present 一次都不能调");
        assert!(lp.is_dirty(), "E2：脏区保留到下一 tick");
    }

    #[test]
    fn e2b_after_input_consumed_next_tick_presents() {
        static EV: [InputEvent; 1] = [InputEvent::Axis { delta: -1 }];
        let mut lp = Loop::new();
        let mut input = ScriptedInput { events: &EV, pos: 0 };
        let mut buf = [InputEvent::CloseRequest; 4];
        let mut calls = 0;

        // 第一 tick：输入优先，推迟
        lp.tick(&mut input, &mut buf, || calls += 1);
        assert_eq!(calls, 0);

        // 第二 tick：输入已读完，应合成
        let r = lp.tick(&mut input, &mut buf, || calls += 1);
        assert_eq!(r.inputs, 0);
        assert!(r.presented, "E2b：输入读完后应合成");
        assert_eq!(calls, 1);
    }

    #[test]
    fn continuous_input_makes_progress_at_each_deadline() {
        static EV: [InputEvent; 1000] = [InputEvent::PointerMotion { x: Px(1), y: Px(2) }; 1000];
        let mut input = ScriptedInput { events: &EV, pos: 0 };
        let mut buf = [InputEvent::CloseRequest];
        let mut lp = Loop::new();
        let mut calls = 0;
        for now_ms in 0..1000 {
            lp.mark_dirty();
            let result = lp.tick_at(now_ms, &mut input, &mut buf, || {
                calls += 1;
                true
            });
            assert_eq!(result.inputs, 1);
            assert_eq!(result.presented, now_ms % 17 == 16, "t={now_ms} ms");
            assert_eq!(result.deferred, !result.presented);
            assert_eq!(result.dirty, !result.presented);
        }
        assert_eq!(calls, 1000 / 17);
    }

    #[test]
    fn rejected_frame_retries_without_another_input_delay() {
        static EV: [InputEvent; 6] = [InputEvent::Axis { delta: -1 }; 6];
        let mut input = ScriptedInput { events: &EV, pos: 0 };
        let mut buf = [InputEvent::CloseRequest];
        let mut lp = Loop::new();
        for now in [100, 100, 115] {
            let r = lp.tick_at(now, &mut input, &mut buf, || panic!("未到截止时间"));
            assert!(r.dirty && r.deferred && !r.presented);
        }
        let failed = lp.tick_at(116, &mut input, &mut buf, || false);
        assert!(failed.dirty && !failed.deferred && !failed.presented);
        assert!(!lp.has_presented());
        lp.mark_dirty();
        let retry = lp.tick_at(117, &mut input, &mut buf, || true);
        assert!(retry.presented && !retry.dirty && !retry.deferred);
        assert!(lp.has_presented());
        let clean = lp.tick_at(999, &mut input, &mut buf, || panic!("无脏区"));
        assert_eq!(clean.inputs, 1);
        assert!(!clean.presented && !clean.dirty);
    }

    #[test]
    fn idle_tick_commits_early_and_resets_deadline() {
        static EV: [InputEvent; 2] = [InputEvent::CloseRequest; 2];
        let mut input = ScriptedInput { events: &EV, pos: 0 };
        let mut buf = [InputEvent::CloseRequest];
        let mut lp = Loop::new();
        assert!(lp.tick_at(1, &mut input, &mut buf, || panic!()).deferred);
        assert!(lp.tick_at(2, &mut NoInput, &mut buf, || true).presented);
        lp.mark_dirty();
        assert!(lp.tick_at(20, &mut input, &mut buf, || panic!()).deferred);
    }

    // ---- E3：脏区 + 无输入 ⇒ present 一次

    #[test]
    fn e3_dirty_without_input_presents_once() {
        let mut lp = Loop::new();
        let mut input = NoInput;
        let mut buf = [InputEvent::CloseRequest; 4];
        let mut calls = 0;
        let r = lp.tick(&mut input, &mut buf, || calls += 1);
        assert!(r.presented);
        assert_eq!(calls, 1, "E3：只合成一次");
    }

    // ---- E4：present 后脏区被清

    #[test]
    fn e4_dirty_cleared_after_present() {
        let mut lp = Loop::new();
        assert!(lp.is_dirty(), "初始必须脏");
        let mut input = NoInput;
        let mut buf = [InputEvent::CloseRequest; 4];
        lp.tick(&mut input, &mut buf, || {});
        assert!(!lp.is_dirty(), "E4：合成后必须清脏");
        assert!(lp.has_presented());
    }

    // ---- 协议消息形状

    #[test]
    fn protocol_messages_are_copy_and_comparable() {
        let a = ClientMsg::Damage { r: Rect { origin: aui_core::Point { x: Px(1), y: Px(2) }, w: Px(3), h: Px(4) } };
        let b = a;
        assert_eq!(a, b, "消息必须 Copy 且可比");
        assert_eq!(ClientMsg::Commit, ClientMsg::Commit);
    }

    #[test]
    fn win_state_default_is_normal() {
        assert_eq!(WinState::default(), WinState::Normal);
    }

    #[test]
    fn server_msg_configure_carries_state() {
        let m = ServerMsg::Configure { w: Px(100), h: Px(50), state: WinState::Maximized };
        match m {
            ServerMsg::Configure { w, h, state } => {
                assert_eq!(w, Px(100));
                assert_eq!(h, Px(50));
                assert_eq!(state, WinState::Maximized);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn no_input_source_returns_zero() {
        let mut s = NoInput;
        let mut buf = [InputEvent::CloseRequest; 4];
        assert_eq!(s.poll(&mut buf), 0);
    }

    #[test]
    fn tick_passes_through_multiple_inputs_in_one_poll() {
        static EV: [InputEvent; 3] = [
            InputEvent::PointerMotion { x: Px(1), y: Px(2) },
            InputEvent::Button { code: 1, pressed: true },
            InputEvent::Key { code: 65, pressed: true },
        ];
        let mut lp = Loop::new();
        let mut input = ScriptedInput { events: &EV, pos: 0 };
        let mut buf = [InputEvent::CloseRequest; 8];
        let r = lp.tick(&mut input, &mut buf, || panic!("不应合成"));
        assert_eq!(r.inputs, 3, "一次 poll 取完三个");
        assert!(r.deferred);
    }
}
