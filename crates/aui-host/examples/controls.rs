//! 宿主回放一个两行列表、文本框和模态确认按钮。见 docs/ui/application.md。

#![forbid(unsafe_code)]

use aui_core::{layout_column, Child, Cross, LayoutError, Padding, Placement, Point, Px, Rect, Theme};
use aui_host::TestTarget;
use aui_input::Router;
use aui_widgets::theme::color;
use aui_widgets::{confirm_dialog, file_row, link_button, search_box, Rendered};

// 本窗口内部的路由编号。列表的两个命中区共用一个 Tab 停靠点。
const BUTTON: usize = 0;
const FIRST: usize = 1;
const SECOND: usize = 2;
const FIELD: usize = 3;
const OK: usize = 4;
const FIELD_BYTES: usize = 6;

const ACCENT: u32 = (color::HI << 8) | 255;
const SURFACE: u32 = (color::CARD << 8) | 255;
const BACKGROUND: u32 = (color::BG0 << 8) | 255;
const INK: u32 = (color::TX << 8) | 255;

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Layout(LayoutError),
    MissingRect,
    IncompleteDrawing,
    TextFull,
}

struct View {
    area: Rect,
    rows: Placement,
    icon: Px,
    dialog: Rendered,
}

impl View {
    fn new(scale_pct: u16) -> Result<Self, Failure> {
        let theme = Theme {
            scale_pct,
            ..Theme::DEFAULT
        };
        let area = Rect {
            origin: Point::default(),
            w: Px(theme.scaled(200)),
            h: Px(theme.scaled(128)),
        };
        let row = Child {
            min: Px(theme.scaled(26)),
            ..Child::default()
        };
        let padding = Padding::all(Px(theme.scaled(9)));
        let rows = layout_column(area, padding, &[row; 4], Cross::Start).map_err(Failure::Layout)?;
        let dialog = confirm_dialog(area, true, false, ACCENT, INK, BACKGROUND);
        Ok(Self {
            area,
            rows,
            icon: Px(theme.scaled(12)),
            dialog,
        })
    }

    fn rect(&self, id: usize) -> Result<Rect, Failure> {
        if id == OK {
            // 遮罩、面板、确认键。面板只占一个矩形，命令下标与矩形下标不同。
            self.dialog
                .rects()
                .get(2)
                .copied()
                .ok_or(Failure::MissingRect)
        } else {
            self.rows.get(id).ok_or(Failure::MissingRect)
        }
    }

    fn hit(&self, point: Point, modal: bool) -> Result<Option<usize>, Failure> {
        let visible = if modal { OK..=OK } else { BUTTON..=FIELD };
        for id in visible {
            let rect = self.rect(id)?;
            let Point { x, y } = rect.origin;
            if (x..x.add(rect.w)).contains(&point.x) && (y..y.add(rect.h)).contains(&point.y) {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    fn paint(&self, app: &App) -> Result<TestTarget, Failure> {
        let mut frame = TestTarget::filled(self.area.w.0, self.area.h.0, BACKGROUND);
        let button = link_button(self.rect(BUTTON)?, true, false, ACCENT, SURFACE);
        draw(&mut frame, &button)?;
        for id in [FIRST, SECOND] {
            let row = file_row(
                self.rect(id)?,
                id == app.selected,
                false,
                ACCENT,
                INK,
                SURFACE,
            );
            draw(&mut frame, &row)?;
        }
        let icon = if app.text.is_empty() { INK } else { ACCENT };
        let field = search_box(self.rect(FIELD)?, SURFACE, self.icon, icon);
        draw(&mut frame, &field)?;
        if app.return_to.is_some() {
            draw(&mut frame, &self.dialog)?;
        }
        Ok(frame)
    }
}

fn draw(frame: &mut TestTarget, widget: &Rendered) -> Result<(), Failure> {
    if widget.overflowed() {
        return Err(Failure::IncompleteDrawing);
    }
    frame.draw(widget.cmds());
    Ok(())
}

// 宿主已把按键转换成逻辑按下边沿，文字单独送入正式提交入口。
#[derive(Clone, Copy)]
enum Key<'a> {
    Tab,
    BackTab,
    Up,
    Down,
    Enter,
    Space,
    Escape,
    Commit(&'a str),
    Backspace,
}

struct App {
    input: Router,
    // 单个物理按键的状态。按在空白处或切换弹层时，按键可仍按住但抓取为空。
    pointer_down: bool,
    selected: usize,
    text: String,
    return_to: Option<usize>,
    confirmed: Option<(usize, String)>,
}

impl App {
    fn new() -> Self {
        let mut input = Router::new();
        input.set_focus(Some(BUTTON));
        Self {
            input,
            pointer_down: false,
            selected: FIRST,
            text: String::new(),
            return_to: None,
            confirmed: None,
        }
    }

    fn pointer(&mut self, view: &View, point: Point, pressed: bool) -> Result<(), Failure> {
        let hit = view.hit(point, self.return_to.is_some())?;
        self.input.on_pointer_move(hit);
        // 重复采样只更新悬停。开关弹层释放抓取后，等旧抬起到达再接受新按下。
        if pressed == self.pointer_down {
            return Ok(());
        }
        self.pointer_down = pressed;
        let grab = self.input.pointer_grab();
        let target = self.input.on_button(hit, pressed).id();
        // 抬起可能路由到抓取者，也可能单独命中。只接受同一控件的一对边沿。
        if let Some(id) = target {
            if !pressed && grab == Some(id) && hit == Some(id) {
                self.activate(id);
            }
        }
        Ok(())
    }

    fn activate(&mut self, id: usize) {
        match id {
            BUTTON => {
                self.input.release_grab();
                self.return_to = self.input.focus();
                self.input.set_focus(Some(OK));
            }
            FIRST | SECOND => {
                self.selected = id;
                self.input.set_focus(Some(id));
            }
            FIELD => self.input.set_focus(Some(FIELD)),
            OK => {
                self.confirmed = Some((self.selected, self.text.clone()));
                self.close();
            }
            _ => {}
        }
    }

    fn close(&mut self) {
        self.input.release_grab();
        self.input.set_focus(self.return_to.take());
    }

    fn key(&mut self, key: Key<'_>) -> Result<(), Failure> {
        let Some(id) = self.input.on_key().id() else {
            return Ok(());
        };
        if self.return_to.is_some() {
            match key {
                Key::Escape => self.close(),
                Key::Enter => self.activate(OK),
                _ => {}
            }
            return Ok(());
        }
        match (id, key) {
            (_, Key::Tab | Key::BackTab) => {
                let next = match (id, key) {
                    (BUTTON, Key::Tab) | (FIELD, Key::BackTab) => self.selected,
                    (FIELD, Key::Tab) | (FIRST | SECOND, Key::BackTab) => BUTTON,
                    _ => FIELD,
                };
                self.input.set_focus(Some(next));
            }
            (BUTTON, Key::Space | Key::Enter) => self.activate(BUTTON),
            (FIRST | SECOND, Key::Up) => self.activate(FIRST),
            (FIRST | SECOND, Key::Down) => self.activate(SECOND),
            (FIELD, Key::Commit(chunk)) => {
                if chunk.len() > FIELD_BYTES - self.text.len() {
                    return Err(Failure::TextFull);
                }
                self.text.push_str(chunk);
            }
            (FIELD, Key::Backspace) => {
                self.text.pop();
            }
            _ => {}
        }
        Ok(())
    }
}

fn pixel(frame: &TestTarget, point: Point) -> u32 {
    let (width, height) = frame.size();
    assert!(point.x.0 < width && point.y.0 < height);
    frame.pixels()[usize::from(point.y.0) * usize::from(width) + usize::from(point.x.0)]
}

fn replay(scale: u16) -> Result<(), Failure> {
    let view = View::new(scale)?;
    let mut app = App::new();
    let row = view.rect(SECOND)?.origin;
    let ok = view.rect(OK)?.origin;
    assert_eq!(pixel(&view.paint(&app)?, row), SURFACE);
    app.pointer(&view, row, true)?;
    assert_eq!(app.selected, FIRST);
    assert_eq!(app.input.pointer_grab(), Some(SECOND));
    app.pointer(&view, row, false)?;
    assert_eq!(app.selected, SECOND);
    assert_eq!(pixel(&view.paint(&app)?, row), ACCENT);
    app.key(Key::Up)?;
    assert_eq!(app.selected, FIRST);
    app.key(Key::Down)?;
    app.key(Key::Tab)?;
    app.key(Key::Commit("A中"))?;
    let before = app.text.clone();
    let attempted = "B文";
    assert_eq!(app.key(Key::Commit(attempted)), Err(Failure::TextFull));
    let after = app.text.clone();
    assert_eq!(before, "A中");
    assert_eq!(after, before);
    app.key(Key::Backspace)?;
    app.key(Key::Commit("文12"))?;
    assert_eq!(app.text.len(), FIELD_BYTES);
    app.key(Key::BackTab)?;
    assert_eq!(app.input.focus(), Some(SECOND));
    app.key(Key::BackTab)?;
    app.key(Key::Space)?;
    assert_eq!(app.input.focus(), Some(OK));
    assert_eq!(pixel(&view.paint(&app)?, row), BACKGROUND);
    app.key(Key::Escape)?;
    assert_eq!(app.input.focus(), Some(BUTTON));
    assert_eq!(app.confirmed, None);
    let button = view.rect(BUTTON)?.origin;
    app.pointer(&view, button, true)?;
    app.pointer(&view, button, false)?;
    assert_eq!(pixel(&view.paint(&app)?, ok), ACCENT);
    app.key(Key::Enter)?;
    assert_eq!(app.confirmed, Some((SECOND, String::from("A文12"))));
    assert_eq!(app.input.focus(), Some(BUTTON));
    let frame = view.paint(&app)?;
    assert_eq!(pixel(&frame, row), ACCENT);
    println!(
        "scale={scale} size={}x{} row={},{} ok={},{} selected={} text={} bytes={} \
         before={before} attempted={attempted} after={after}",
        frame.size().0,
        frame.size().1,
        row.x.0,
        row.y.0,
        ok.x.0,
        ok.y.0,
        app.selected,
        app.text,
        app.text.len()
    );
    Ok(())
}

fn main() -> Result<(), Failure> {
    for scale in [100, 125, 150] {
        replay(scale)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "controls/tests.rs"]
mod tests;
