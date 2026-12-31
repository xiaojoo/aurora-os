use super::*;
use aui_core::MAX_CHILDREN;
use aui_widgets::MAX_CMDS;

fn point(x: u16, y: u16) -> Point {
    Point { x: Px(x), y: Px(y) }
}

fn click(app: &mut App, view: &View, id: usize) -> Result<(), Failure> {
    let at = view.rect(id)?.origin;
    app.pointer(view, at, true)?;
    app.pointer(view, at, false)
}

#[test]
fn replay_all_scales() -> Result<(), Failure> {
    main()
}

#[test]
fn button_requires_matching_edges() -> Result<(), Failure> {
    let view = View::new(100)?;
    let mut app = App::new();
    let button = view.rect(BUTTON)?.origin;
    let row = view.rect(SECOND)?.origin;
    app.pointer(&view, button, false)?;
    assert_eq!(app.return_to, None);
    app.pointer(&view, Point::default(), true)?;
    app.pointer(&view, button, false)?;
    assert_eq!(app.return_to, None);
    app.pointer(&view, button, true)?;
    assert_eq!(app.input.pointer_grab(), Some(BUTTON));
    assert_eq!(app.return_to, None);
    app.pointer(&view, row, false)?;
    assert_eq!(app.return_to, None, "drag outside must cancel the button");
    assert_eq!(app.input.pointer_grab(), None);
    assert_eq!(app.selected, FIRST);
    click(&mut app, &view, BUTTON)?;
    assert_eq!(app.input.focus(), Some(OK));
    assert_eq!(app.confirmed, None);
    Ok(())
}

#[test]
fn repeated_press_cannot_retarget_a_held_pointer() -> Result<(), Failure> {
    let view = View::new(100)?;
    let mut app = App::new();
    let button = view.rect(BUTTON)?.origin;
    let row = view.rect(SECOND)?.origin;
    app.pointer(&view, button, true)?;
    app.pointer(&view, row, true)?;
    assert_eq!(app.input.hot(), Some(SECOND));
    assert_eq!(app.input.pointer_grab(), Some(BUTTON));
    app.pointer(&view, row, false)?;
    assert_eq!(app.selected, FIRST);
    assert_eq!(app.return_to, None);

    app.pointer(&view, Point::default(), true)?;
    app.pointer(&view, button, true)?;
    app.pointer(&view, button, false)?;
    assert_eq!(app.return_to, None);
    click(&mut app, &view, SECOND)?;
    assert_eq!(app.selected, SECOND);
    Ok(())
}

#[test]
fn modal_transitions_quarantine_held_pointer_until_release() -> Result<(), Failure> {
    let view = View::new(125)?;
    let row = view.rect(SECOND)?.origin;
    let ok = view.rect(OK)?.origin;
    for close in [Key::Escape, Key::Enter] {
        let mut app = App::new();
        // 列表上按住鼠标时，键盘仍由按钮接收。开窗取消旧抓取。
        app.pointer(&view, row, true)?;
        app.key(Key::Space)?;
        assert_eq!(app.input.pointer_grab(), None);
        app.pointer(&view, ok, true)?;
        app.pointer(&view, ok, false)?;
        assert_eq!(app.input.focus(), Some(OK));
        assert_eq!(app.confirmed, None);

        app.pointer(&view, ok, true)?;
        assert_eq!(app.input.pointer_grab(), Some(OK));
        app.key(close)?;
        assert_eq!(app.input.pointer_grab(), None);
        assert_eq!(app.input.focus(), Some(BUTTON));
        let confirmed = matches!(close, Key::Enter).then(|| (FIRST, String::new()));
        assert_eq!(app.confirmed, confirmed);

        // 旧抬起到达前的重复按下不能重新抓取底层，额外抬起也不能开窗。
        app.pointer(&view, row, true)?;
        app.pointer(&view, row, false)?;
        app.pointer(&view, view.rect(BUTTON)?.origin, false)?;
        assert_eq!(app.input.focus(), Some(BUTTON));
        assert_eq!(app.return_to, None);
        assert_eq!(app.selected, FIRST);
        assert_eq!(app.confirmed, confirmed);
        click(&mut app, &view, SECOND)?;
        assert_eq!(app.input.focus(), Some(SECOND));
        assert_eq!(app.selected, SECOND);
    }
    Ok(())
}

#[test]
fn list_is_one_tab_stop_and_arrows_clamp() -> Result<(), Failure> {
    let mut app = App::new();
    app.key(Key::Down)?;
    assert_eq!(app.selected, FIRST);
    app.key(Key::Tab)?;
    app.key(Key::Up)?;
    assert_eq!(app.input.focus(), Some(FIRST));
    app.key(Key::Down)?;
    app.key(Key::Down)?;
    assert_eq!(app.selected, SECOND);
    assert_eq!(app.input.focus(), Some(SECOND));
    app.key(Key::Tab)?;
    assert_eq!(app.input.focus(), Some(FIELD));
    app.key(Key::Tab)?;
    assert_eq!(app.input.focus(), Some(BUTTON));
    app.key(Key::BackTab)?;
    assert_eq!(app.input.focus(), Some(FIELD));
    app.key(Key::BackTab)?;
    assert_eq!(app.input.focus(), Some(SECOND));
    Ok(())
}

#[test]
fn commit_is_atomic_at_utf8_limit() -> Result<(), Failure> {
    let view = View::new(125)?;
    let mut app = App::new();
    app.key(Key::Commit("ignored"))?;
    assert!(app.text.is_empty());
    click(&mut app, &view, FIELD)?;
    let empty = view.paint(&app)?;
    app.key(Key::Commit("中"))?;
    let before = view.paint(&app)?;
    assert!(empty.pixels() != before.pixels());
    assert_eq!(app.key(Key::Commit("a文")), Err(Failure::TextFull));
    assert_eq!(app.text, "中");
    assert!(view.paint(&app)?.pixels() == before.pixels());
    app.key(Key::Commit("文"))?;
    assert_eq!(app.text, "中文");
    assert_eq!(app.key(Key::Commit("x")), Err(Failure::TextFull));
    app.key(Key::Backspace)?;
    app.key(Key::Commit("abc"))?;
    assert_eq!(app.text, "中abc");
    Ok(())
}

#[test]
fn field_rejection_and_empty_commit_preserve_state() -> Result<(), Failure> {
    let view = View::new(125)?;
    let mut app = App::new();
    click(&mut app, &view, SECOND)?;
    click(&mut app, &view, FIELD)?;
    app.key(Key::Commit("旧"))?;
    click(&mut app, &view, BUTTON)?;
    app.key(Key::Enter)?;
    app.key(Key::Backspace)?;

    // 指针按住另一行时，正式提交仍由已聚焦的文本框接收。
    let row = view.rect(FIRST)?.origin;
    app.pointer(&view, row, true)?;
    let check_state = |app: &App, text: &str| {
        assert_eq!(app.text, text);
        assert_eq!(app.selected, SECOND);
        assert_eq!(app.confirmed, Some((SECOND, String::from("旧"))));
        assert_eq!(app.return_to, None);
        assert_eq!(app.input.focus(), Some(FIELD));
        assert_eq!(app.input.pointer_grab(), Some(FIRST));
        assert!(app.pointer_down);
    };
    check_state(&app, "");
    // 前两个字刚好占满 6 字节。拒绝时连可容纳的前缀也不能写入。
    assert_eq!(app.key(Key::Commit("中文!")), Err(Failure::TextFull));
    check_state(&app, "");
    app.key(Key::Commit("中文"))?;
    app.key(Key::Commit(""))?;
    check_state(&app, "中文");
    assert_eq!(app.key(Key::Commit("!")), Err(Failure::TextFull));
    check_state(&app, "中文");
    app.key(Key::Backspace)?;
    app.key(Key::Commit("!"))?;
    check_state(&app, "中!");
    app.pointer(&view, row, false)?;
    assert_eq!(app.selected, FIRST);
    assert_eq!(app.input.pointer_grab(), None);
    Ok(())
}

#[test]
fn modal_blocks_background_and_restores_field() -> Result<(), Failure> {
    let view = View::new(150)?;
    let mut app = App::new();
    click(&mut app, &view, FIELD)?;
    app.key(Key::Commit("a"))?;
    click(&mut app, &view, BUTTON)?;
    assert_eq!(app.return_to, Some(FIELD));
    click(&mut app, &view, SECOND)?;
    assert_eq!(app.selected, FIRST, "modal leaked a background click");
    for key in [Key::Tab, Key::BackTab, Key::Down, Key::Commit("x")] {
        app.key(key)?;
        assert_eq!(app.input.focus(), Some(OK));
    }
    assert_eq!(app.text, "a");
    let ok = view.rect(OK)?.origin;
    app.pointer(&view, ok, true)?;
    app.key(Key::Escape)?;
    assert_eq!(app.input.pointer_grab(), None);
    app.pointer(&view, ok, false)?;
    assert_eq!(app.confirmed, None);
    assert_eq!(app.input.focus(), Some(FIELD));
    app.key(Key::Commit("b"))?;
    click(&mut app, &view, BUTTON)?;
    click(&mut app, &view, OK)?;
    assert_eq!(app.confirmed, Some((FIRST, String::from("ab"))));
    assert_eq!(app.input.focus(), Some(FIELD));
    Ok(())
}

#[test]
fn scaled_edges_match_pixels_and_hits() -> Result<(), Failure> {
    // 独立的物理坐标。不可用 View::rect 或 Theme::scaled 生成期望值。
    for (scale, width, height, left, line, ok_x, ok_y) in [
        (100, 200, 128, 9, 26, 94, 64),
        (125, 250, 160, 11, 33, 135, 88),
        (150, 300, 192, 14, 39, 178, 112),
    ] {
        let view = View::new(scale)?;
        let frame = view.paint(&App::new())?;
        assert_eq!(frame.size(), (width, height));
        let second = left + 2 * line;
        let right = width - left;
        let above = point(left, second - 1);
        let at = point(left, second);
        assert_eq!(view.hit(above, false)?, Some(FIRST), "scale={scale}");
        assert_eq!(pixel(&frame, above), ACCENT);
        assert_eq!(view.hit(at, false)?, Some(SECOND));
        assert_eq!(pixel(&frame, at), SURFACE);
        assert_eq!(view.hit(point(right - 1, second), false)?, Some(SECOND));
        assert_eq!(view.hit(point(right, second), false)?, None);
        assert_eq!(pixel(&frame, point(right, second)), BACKGROUND);
        assert_eq!(view.hit(point(left, left + 4 * line), false)?, None);
        assert_eq!(view.hit(point(ok_x, ok_y), true)?, Some(OK));
        assert_eq!(view.hit(point(ok_x + 63, ok_y + 23), true)?, Some(OK));
        assert_eq!(view.hit(point(ok_x + 64, ok_y), true)?, None);
        assert_eq!(view.hit(point(ok_x, ok_y + 24), true)?, None);
    }
    Ok(())
}

#[test]
fn widget_budgets_and_inactive_states() -> Result<(), Failure> {
    let view = View::new(100)?;
    let button = view.rect(BUTTON)?;
    let row = view.rect(FIRST)?;
    let field = view.rect(FIELD)?;
    let cases = [
        (link_button(button, true, false, ACCENT, SURFACE), 1, 1),
        (link_button(button, true, true, ACCENT, SURFACE), 1, 0),
        (file_row(row, true, false, ACCENT, INK, SURFACE), 2, 1),
        (search_box(field, SURFACE, view.icon, INK), 2, 2),
        (confirm_dialog(view.area, false, false, ACCENT, INK, BACKGROUND), 0, 0),
        (view.dialog, 3, 2),
    ];
    for (widget, rects, commands) in cases {
        assert!(!widget.overflowed());
        assert_eq!(widget.rects().len(), rects);
        assert_eq!(widget.cmds().len(), commands);
    }
    Ok(())
}

#[test]
fn layout_and_drawing_limits_fail_closed() -> Result<(), Failure> {
    let view = View::new(100)?;
    let rows = vec![Child::default(); MAX_CHILDREN + 1];
    let layout = |items: &[Child]| layout_column(view.area, Padding::default(), items, Cross::Start);
    let full = layout(&rows[..MAX_CHILDREN]).map_err(Failure::Layout)?;
    assert_eq!(full.len(), MAX_CHILDREN);
    assert_eq!(full.get(MAX_CHILDREN), None);
    assert_eq!(layout(&rows), Err(LayoutError::TooManyChildren));
    let mut batch = Rendered::empty();
    for _ in 0..MAX_CMDS {
        batch.push_rect_with_fill(view.area, ACCENT);
    }
    let mut frame = TestTarget::new(200, 128);
    draw(&mut frame, &batch)?;
    assert_eq!(pixel(&frame, Point::default()), ACCENT);
    batch.push_rect_with_fill(view.area, INK);
    assert_eq!(batch.rects().len(), MAX_CMDS);
    assert_eq!(batch.cmds().len(), MAX_CMDS);
    let mut untouched = TestTarget::new(200, 128);
    assert_eq!(draw(&mut untouched, &batch), Err(Failure::IncompleteDrawing));
    assert!(untouched.pixels().iter().all(|&value| value == 0));
    Ok(())
}
