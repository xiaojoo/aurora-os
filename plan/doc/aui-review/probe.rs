//! Standalone host observations for the AUI review. No kernel, device or user files.
use aui_app::{InputEvent, InputSource, Loop, NoInput};
use aui_compositor::{Compositor, DirtyRect, PresentError, Presenter, Surface};
use aui_core::{CountingTarget, Image, PixelTarget};
use aui_desktop::{rect, App, ClipTarget, Desktop, Update};
use aui_editor::Editor;
use aui_ime::Ime;
use aui_render::{blend_over, MemoryTarget, Rgba8888};
use aui_text::{ui_glyph, FontWeight};

fn editor() {
    let mut scratch = Editor::new();
    assert!(scratch.insert_str("note"));
    let dirty = scratch.is_dirty();
    let handled = scratch.handle_byte(0x13);
    #[cfg(feature = "verify")]
    assert!(handled && dirty && scratch.is_dirty() && scratch.notice.is_some());
    println!(
        "scratch save handled={handled} dirty={dirty}->{} notice={:?}",
        scratch.is_dirty(),
        scratch.notice
    );
    for s in [
        "x".repeat(512),
        "x".repeat(513),
        "x".repeat(511) + "中",
        "x".repeat(2048),
        "x".repeat(2049),
    ] {
        let mut e = Editor::from_text(&s);
        e.select_all();
        let ok = e.handle_byte(0x18); // Ctrl+X
        let (remaining, copied, notice) = (e.byte_len(), e.clip.text().len(), e.notice.is_some());
        #[cfg(feature = "verify")]
        if s.len() > 512 {
            assert!(ok && notice && !e.can_undo());
            assert_eq!((e.text(), e.selected_text(), copied), (s.as_str(), s.as_str(), 0));
        } else {
            assert!(ok && !notice && remaining == 0 && e.clip.text() == s);
        }
        let restored = e.handle_byte(0x1a) && e.text() == s;
        let mut e = Editor::from_text(&s);
        e.select_all();
        e.handle_byte(0x18);
        let round_trip = e.handle_byte(0x16) && e.text() == s;
        #[cfg(feature = "verify")]
        if s.len() <= 512 {
            assert!(restored && round_trip);
        }
        println!("cut bytes={} ok={ok} left={remaining} clip={copied} notice={notice} undo_exact={restored} paste_exact={round_trip}", s.len());
    }
    for text in ["中", "e\u{301}", "🇨🇳", "👩‍💻"] {
        let mut e = Editor::from_text(text);
        e.set_caret(text.len());
        e.backspace();
        #[cfg(feature = "verify")]
        {
            assert_eq!(e.text(), "", "backspace {text:?}");
            assert!(e.undo());
            assert_eq!(e.text(), text);
            assert!(e.move_char(false, false));
            assert_eq!(e.cursor(), 0);
            assert!(e.move_char(true, true));
            assert_eq!(e.selected_text(), text);
            e.set_caret(0);
            assert!(e.delete_forward());
            assert_eq!(e.text(), "", "delete {text:?}");
        }
        println!(
            "backspace {text} remaining_scalars={}",
            e.text().chars().count()
        );
    }
}

// A saved revision and a different branch of the same depth must stay distinct.
// Also check whether undo can cross an edit too large for one history entry.
fn history_boundaries() {
    let mut branch = Editor::new();
    assert!(branch.insert_str("A"));
    branch.mark_saved();
    assert!(branch.undo());
    assert!(branch.insert_str("B"));
    #[cfg(feature = "verify")]
    assert!(branch.is_dirty() && branch.text() == "B");
    println!(
        "history saved=A undo_then_insert={} dirty={}",
        branch.text(),
        branch.is_dirty()
    );

    for (bytes, action) in [
        (2048_usize, "cut"),
        (2049, "cut"),
        (2048, "delete"),
        (2049, "delete"),
    ] {
        let initial = "x".repeat(bytes - 1) + "Z";
        let mut e = Editor::from_text(&initial);
        e.set_caret(0);
        assert!(e.insert_str("A"));
        let before = e.text().to_owned();
        e.set_selection(0, bytes);
        let applied = if action == "cut" { e.cut() } else { e.delete_forward() };
        let remaining = e.byte_len();
        #[cfg(feature = "verify")]
        {
            assert_eq!(applied, action == "delete" && bytes == 2048);
            assert_eq!(e.text(), if applied { "Z" } else { before.as_str() });
        }
        let undo = e.undo();
        #[cfg(feature = "verify")]
        {
            assert!(undo);
            assert_eq!(e.text(), if applied { &before } else { &initial });
            assert_eq!(e.is_dirty(), applied);
        }
        println!(
            "history selected={bytes} {action}={applied} left={remaining} undo={undo} restored={} final_bytes={} ends_Z={} dirty={}",
            e.text() == before,
            e.byte_len(),
            e.text().ends_with('Z'),
            e.is_dirty()
        );
    }
}

fn text_input() {
    for weight in [FontWeight::Regular, FontWeight::SemiBold] {
        #[cfg(feature = "verify")]
        {
            assert_eq!(App::ALL.len(), 13);
            for app in App::ALL {
                let title = app.title();
                for (pos, ch) in title.char_indices().filter(|(_, c)| !c.is_whitespace()) {
                    let visible = ui_glyph(ch, weight).is_some_and(|g| {
                        g.advance() > 0 && (0..g.height() as usize)
                            .any(|y| (0..g.width()).any(|x| g.alpha(y, x) != 0))
                    });
                    assert!(visible, "{title:?} byte={pos} {ch} U+{:04X} {weight:?}", ch as u32);
                }
            }
        }
        let missing: String = App::ALL
            .iter()
            .flat_map(|app| app.title().chars())
            .filter(|&ch| ui_glyph(ch, weight).is_none())
            .collect();
        println!(
            "app titles={} weight={weight:?} missing={missing:?}",
            App::ALL.len()
        );
    }
    println!(
        "IME keys={} roles={}/{}",
        aui_ime::lexicon_keys(),
        aui_widgets::ALL_WIDGETS
            .iter()
            .filter(|name| aui_widgets::a11y_of(name).is_some())
            .count(),
        aui_widgets::ALL_WIDGETS.len()
    );
    for c in "浏览器渲染".chars() {
        let glyph = |w| ui_glyph(c, w).map(|g| g.advance());
        println!(
            "glyph {c} U+{:04X} regular={:?} semibold={:?}",
            c as u32,
            glyph(FontWeight::Regular),
            glyph(FontWeight::SemiBold)
        );
    }
    let mut ime = Ime::new();
    let mut count = 0;
    for _ in 0..22 {
        for &c in b"shi" {
            assert!(ime.push_letter(c));
        }
        if !ime.commit() {
            break;
        }
        count += 1;
    }
    println!(
        "IME shi commits={count}/22 bytes={} pending={}",
        ime.committed().len(),
        ime.composing()
    );
    #[cfg(feature = "verify")]
    {
        // A separate session transfers each candidate directly to the editor.
        let mut ime = Ime::new();
        let mut doc = Editor::new();
        for n in 1..=100 {
            for &ch in b"shi" {
                assert!(ime.push_letter(ch));
            }
            assert!(ime.commit_with(|s| doc.commit_text(s)));
            assert_eq!(doc.text(), "是".repeat(n));
            assert!(ime.composing().is_empty() && ime.committed().is_empty());
            assert!(!ime.commit_with(|_| panic!("duplicate confirmation at {n}")));
        }
        assert!(doc.undo());
        assert_eq!(doc.text(), "是".repeat(99));
        for &ch in b"shi" {
            assert!(ime.push_letter(ch));
        }
        assert!(!ime.commit_with(|_| false));
        assert_eq!(ime.composing(), "shi");
        assert!(ime.cancel());
        assert!(!ime.commit_with(|s| doc.commit_text(s)));
        assert_eq!(doc.text(), "是".repeat(99));
        println!("IME confirmed=100 undo_remaining=99 cancelled_unchanged=true");
    }
}

fn pixels() {
    let mut a = [0xff0000ff; 2];
    let mut b = a;
    let src = Image {
        width: 1,
        height: 1,
        stride: 1,
        pixels: &[0x00ff00ff],
    };
    let draw = |t: &mut dyn PixelTarget| {
        t.blend_span(0, 0, 1, 0x80ff0000);
        t.blit_span(0, 1, 2, &src, 0);
    };
    draw(&mut MemoryTarget::new(&mut a, 2, 1, 2));
    let mut target = MemoryTarget::new(&mut b, 2, 1, 2);
    let mut counted = CountingTarget::new(&mut target);
    draw(&mut counted);
    let n = counted.pixels();
    counted.fill_span(1, 0, 2, 0xffffffff);
    let oob = counted.pixels() - n;
    println!("blend direct={:08x} counted={:08x} blit direct={:08x} counted={:08x} counted_pixels={n} extra_oob_count={oob}", a[0], b[0], a[1], b[1]);
    let mut clipped = [0xff0000ff; 2];
    let mut inner = MemoryTarget::new(&mut clipped, 2, 1, 2);
    draw(&mut ClipTarget::new(&mut inner, rect(0, 0, 2, 1)));
    println!(
        "clip covering both pixels blend={:08x} blit={:08x}",
        clipped[0], clipped[1]
    );
    #[cfg(feature = "verify")]
    {
        assert_eq!(a, [0xff80_007f, 0x00ff_00ff]);
        assert_eq!(b, a);
        assert_eq!(clipped, a);
        assert_eq!((n, oob), (2, 0));
        // Left clipping advances the source column. The final row is short.
        let draw = |t: &mut dyn PixelTarget| {
            let image = Image {
                width: 4, height: 2, stride: 5,
                pixels: &[1, 2, 3, 4, 99, 10, 20, 30],
            };
            t.blit_span(0, 0, 5, &image, 1);
            t.blend_span(0, 3, 5, 0x80ff_0000);
            assert_eq!(t.read_pixel(0, 0), None);
            // PixelTarget readback is opaque ARGB even for a raw blit.
            assert_eq!(t.read_pixel(2, 0), Some(0xff00_001e));
        };
        let clip = rect(1, 0, 3, 1);
        let mut inside = [0xff00_00ff; 5];
        let mut outside = inside;
        let mut mem = MemoryTarget::new(&mut inside, 5, 1, 5);
        let mut ct = CountingTarget::new(&mut mem);
        draw(&mut ClipTarget::new(&mut ct, clip));
        assert_eq!(ct.pixels(), 3);
        let mut mem = MemoryTarget::new(&mut outside, 5, 1, 5);
        let mut view = ClipTarget::new(&mut mem, clip);
        let mut ct = CountingTarget::new(&mut view);
        draw(&mut ct);
        assert_eq!((ct.requested_pixels(), ct.pixels()), (7, 3));
        assert_eq!(inside, [0xff00_00ff, 20, 30, 0xff80_007f, 0xff00_00ff]);
        assert_eq!(outside, inside);
        println!("nested clip/count orders=2 requested=7 writable=3");
    }
}

struct Sink(usize);

impl Presenter for Sink {
    fn present(&mut self, batch: &[DirtyRect]) -> Result<usize, PresentError> {
        self.0 += 1;
        Ok(batch.len())
    }
}

struct Response(usize, Result<usize, PresentError>);

impl Presenter for Response {
    fn present(&mut self, batch: &[DirtyRect]) -> Result<usize, PresentError> {
        assert_eq!(batch.len(), self.0);
        self.1
    }
}

fn layers() {
    let mut widget = aui_widgets::Rendered::empty();
    for x in 0..17 {
        widget.push_rect_with_fill(rect(x, 0, 1, 1), 0xffffffff);
        #[cfg(feature = "verify")]
        assert_eq!(widget.overflowed(), x == 16);
    }
    #[cfg(feature = "verify")]
    {
        assert_eq!((widget.cmds().len(), widget.rects().len()), (16, 16));
        for (i, r) in widget.rects().iter().enumerate() {
            assert_eq!(*r, rect(i as u16, 0, 1, 1));
        }
        println!("widget overflowed={}", widget.overflowed());
    }
    println!(
        "widget pushes=17 cmds={} rects={}",
        widget.cmds().len(),
        widget.rects().len()
    );
    let blue = Rgba8888::new(0, 0, 255, 255);
    let red = Rgba8888::new(255, 0, 0, 128).premultiply();
    let expected = blend_over(blue, red).to_u32();
    let mut c = Compositor::new(blue.to_u32());
    let r = rect(0, 0, 1, 1);
    let id = c.add_window(r).unwrap();
    const PX: [u32; 1] = [Rgba8888::new(255, 0, 0, 128).premultiplied_u32()];
    assert!(c.commit(
        id,
        Surface {
            pixels: &PX,
            stride: 1,
            opaque: false
        }
    ));
    c.clear_damage();
    c.add_damage(r);
    let mut out = [0];
    let mut sink = Sink(0);
    let stats = c.composite(&mut MemoryTarget::new(&mut out, 1, 1, 1));
    let first = c.present(&mut sink);
    println!(
        "RGBA src={:08x} dst={:08x} blend_over={expected:08x} composite={:08x}",
        PX[0],
        blue.to_u32(),
        out[0]
    );
    c.add_damage(r);
    let second = c.present(&mut sink);
    println!(
        "consumed={} present_after_composite={} present_after_redamage={} calls={}",
        stats.damage_consumed, first.called, second.called, sink.0
    );
    c.add_damage(r);
    let failed = c.present(&mut Response(1, Err(PresentError::Io)));
    let left = c.damage().len();
    let short = c.present(&mut Response(1, Ok(0)));
    println!(
        "present Err ok={} pending={left}; Ok(0) ok={} pending={}",
        failed.ok,
        short.ok,
        c.damage().len()
    );
    #[cfg(feature = "verify")]
    {
        assert_eq!((out[0], expected), (0x8000_7fff, 0x8000_7fff));
        assert_eq!((stats.damage_consumed, sink.0), (1, 2));
        assert!(first.ok && second.ok && !failed.ok && !short.ok);
        assert_eq!(c.pending_present(), &[r]);
        assert!(c.present(&mut sink).ok);
        assert!(c.pending_present().is_empty());
        verify_composed_batch();
    }
}

#[cfg(feature = "verify")]
fn verify_composed_batch() {
    use aui_compositor::BytePresenter;
    use aui_render::PixelFormat;

    // Straight ARGB foreground, opaque RGBA background. Reference values
    // round source and destination terms separately before adding them.
    static SRC: [u32; 6] = [
        0x00d3_8b25, 0x01d3_8b25, 0x7fd3_8b25, 0x80d3_8b25, 0xfed3_8b25, 0xffd3_8b25,
    ];
    let expected = [0x1428_3cff, 0x1529_3cff, 0x7359_30ff, 0x745a_31ff, 0xd28a_25ff, 0xd38b_25ff];
    let mut c = Compositor::new(0x1428_3cff);
    let id = c.add_window(rect(0, 0, 6, 1)).unwrap();
    let surface = Surface { pixels: &SRC, stride: 6, opaque: false };
    assert!(c.commit_with_format(id, surface, PixelFormat::StraightArgb8888));
    c.clear_damage();
    let batch = [rect(0, 0, 2, 1), rect(2, 0, 4, 1)];
    for r in batch {
        c.add_damage(r);
    }
    let mut frame = [0; 6];
    c.composite(&mut MemoryTarget::new(&mut frame, 6, 1, 6));
    assert_eq!(frame, expected);
    assert!(c.damage().is_empty());
    assert_eq!(c.pending_present(), &batch);
    assert!(!c.present(&mut Response(2, Err(PresentError::Io))).ok);
    let next = rect(3, 0, 1, 1);
    c.add_damage(next);
    for n in [0, 1, 3] {
        assert!(!c.present(&mut Response(2, Ok(n))).ok);
        let stats = c.composite(&mut MemoryTarget::new(&mut frame, 6, 1, 6));
        assert_eq!(stats.damage_consumed, 0);
        assert_eq!(frame, expected);
        assert_eq!(c.pending_present(), &batch);
        assert_eq!(c.damage(), &[next]);
    }
    assert!(!c.present(&mut BytePresenter(|_: &[DirtyRect]| Ok(23))).ok);
    assert!(c.present(&mut BytePresenter(|_: &[DirtyRect]| Ok(24))).ok);
    assert!(c.pending_present().is_empty());
    assert_eq!(c.damage(), &[next]);
    c.composite(&mut MemoryTarget::new(&mut frame, 6, 1, 6));
    assert_eq!(c.pending_present(), &[next]);
    assert!(c.present(&mut Response(1, Ok(1))).ok);
    assert!(!c.present(&mut Sink(0)).called);
    println!("alpha=0,1,127,128,254,255 batch=2 retry=Io,0,1,3,23B ack=24B next=1");
}

struct Motion;
impl InputSource for Motion {
    fn poll(&mut self, events: &mut [InputEvent]) -> usize {
        events[0] = InputEvent::PointerMotion {
            x: aui_core::Px(1),
            y: aui_core::Px(1),
        };
        1
    }
}

fn scheduling() {
    let mut app = Loop::new();
    let mut events = [InputEvent::CloseRequest];
    let mut shown = 0;
    for _ in 0..1000 {
        app.tick(&mut Motion, &mut events, || shown += 1);
    }
    println!("busy ticks=1000 presents={shown} dirty={}", app.is_dirty());
    app.tick(&mut NoInput, &mut events, || shown += 1);
    println!("after one idle tick presents={shown}");
    #[cfg(feature = "verify")]
    {
        let mut app = Loop::new();
        let mut calls = 0;
        for now in 0..1000 {
            app.mark_dirty();
            let tick = app.tick_at(now, &mut Motion, &mut events, || {
                calls += 1;
                true
            });
            assert_eq!(tick.inputs, 1);
            assert_eq!(tick.presented, now % 17 == 16, "tick at {now} ms");
            assert_eq!(tick.dirty, !tick.presented);
        }
        assert_eq!(calls, 58);
        let failed = app.tick_at(1002, &mut Motion, &mut events, || false);
        assert!(failed.dirty && !failed.deferred && !failed.presented);
        let retry = app.tick_at(1003, &mut Motion, &mut events, || true);
        assert!(retry.presented && !retry.dirty);
        println!("timed ticks=1000 step_ms=1 presents={calls} rejected_frame_retried=true");
    }
}

const W: u16 = 1280;
const H: u16 = 800;

fn save_ppm(path: impl AsRef<std::path::Path>, frame: &[u32]) {
    let mut ppm = format!("P6\n{W} {H}\n255\n").into_bytes();
    for p in frame {
        ppm.extend_from_slice(&p.to_be_bytes()[1..]);
    }
    std::fs::write(path, ppm).unwrap();
}

fn save_sample(name: &str, frame: &[u32]) {
    if let Some(dir) = std::env::var_os("AUI_REVIEW_SAMPLES") {
        save_ppm(std::path::Path::new(&dir).join(name), frame);
    }
}

fn render(d: &Desktop, buf: &mut [u32], clip: aui_core::Rect) {
    d.render(&mut MemoryTarget::new(buf, W, H, W as usize), clip);
}

// Compare complete renders after invoking the public Desktop keyboard entry.
// The control types 512 x's. The treatment adds a distinctive final 'Z'.
fn desktop_cut(tail: bool, round_trip: bool) -> Vec<u32> {
    let mut d = Desktop::new(W, H);
    d.on_click(698, 720);
    assert_eq!(d.focused_app(), Some(App::Editor));
    d.on_key(0x0e); // new scratch document
    for _ in 0..512 {
        d.on_key(b'x');
    }
    if tail {
        d.on_key(b'Z');
    }
    if round_trip {
        for key in [0x01, 0x18, 0x16] {
            d.on_key(key);
        }
    }
    let mut frame = vec![0; W as usize * H as usize];
    render(&d, &mut frame, rect(0, 0, W, H));
    frame
}

fn desktop_editor() {
    let control = desktop_cut(false, false);
    let original = desktop_cut(true, false);
    let pasted = desktop_cut(true, true);
    save_sample("original.ppm", &original);
    save_sample("pasted.ppm", &pasted);
    let diff = |a: &[u32], b: &[u32]| a.iter().zip(b).filter(|(a, b)| a != b).count();
    println!(
        "desktop editor diff 512_vs_513={} 512_round_trip={} 513_round_trip={} pasted513_vs_512={}",
        diff(&control, &original),
        diff(&control, &desktop_cut(false, true)),
        diff(&original, &pasted),
        diff(&pasted, &control)
    );
}

// Compare accumulated partial frames against a separate Desktop driven by
// the same inputs. Do not let hover metadata from a full draw affect the run.
fn drag() {
    let mut partial = Desktop::new(W, H);
    let mut reference = Desktop::new(W, H);
    let screen = rect(0, 0, W, H);
    let mut frame = vec![0; W as usize * H as usize];
    let mut full = frame.clone();
    for d in [&mut partial, &mut reference] {
        d.tick(Some(1_000_000));
        d.on_click(524, 720);
        assert_eq!(d.focused_app(), Some(App::Terminal));
    }
    render(&partial, &mut frame, screen);
    render(&reference, &mut full, screen);
    assert_eq!(frame, full);
    let inputs: &[(&str, fn(&mut Desktop) -> Update)] = &[
        ("start", |d| d.on_click(700, 230)),
        ("hold", |d| d.on_pointer_move(700, 230, true)),
        ("move", |d| d.on_pointer_move(900, 400, true)),
        ("edge", |d| d.on_pointer_move(1279, 799, true)),
        ("release", |d| d.on_pointer_move(1279, 799, false)),
    ];
    for (name, step) in inputs {
        let u = step(&mut partial);
        step(&mut reference);
        let mut area = 0;
        for i in 0..u.len() {
            let r = u.get(i).unwrap();
            area += u32::from(r.w.0) * u32::from(r.h.0);
            render(&partial, &mut frame, r);
        }
        let changed = full.clone();
        render(&reference, &mut full, screen);
        let n = full.iter().zip(&changed).filter(|(a, b)| a != b).count();
        let diff = full.iter().zip(&frame).filter(|(a, b)| a != b).count();
        println!(
            "drag {name} rects={} sum_area={area} changed={n} different_from_full={diff}",
            u.len()
        );
        #[cfg(feature = "verify")]
        assert_eq!(diff, 0, "partial drag {name}");
    }
}

fn desktop() {
    let mut d = Desktop::new(W, H);
    let screen = rect(0, 0, W, H);
    let mut frame = vec![0; W as usize * H as usize];
    render(&d, &mut frame, screen);
    save_sample("initial.ppm", &frame);
    assert!(frame.iter().all(|p| *p != 0));
    let mut reference = Desktop::new(W, H);
    let mut full = vec![0; frame.len()];
    render(&reference, &mut full, screen);
    assert_eq!(frame, full);
    for (x, y) in [(0, 0), (512, 320), (1050, 42), (640, 720), (640, 785)] {
        let mut tmp = vec![0; frame.len()];
        render(&Desktop::new(W, H), &mut tmp, rect(x, y, 1, 1));
        save_sample(&format!("clip-{x}-{y}.ppm"), &tmp);
        let area = tmp.iter().filter(|&&p| p != 0).count();
        let mismatch = tmp
            .iter()
            .zip(&frame)
            .filter(|(a, b)| **a != 0 && a != b)
            .count();
        println!("clip 1x1 at ({x},{y}) nonzero={area} different_from_full={mismatch}");
        #[cfg(feature = "verify")]
        {
            let at = y as usize * W as usize + x as usize;
            assert_eq!(tmp[at], frame[at], "missing requested pixel ({x},{y})");
            assert_eq!(mismatch, 0, "single-pixel request ({x},{y})");
        }
    }
    for (x, y) in [(645, 400), (1050, 42), (640, 720), (640, 785), (512, 320)] {
        let u = d.on_pointer_move(x, y, false);
        let mut area = 0;
        for i in 0..u.len() {
            let r = u.get(i).unwrap();
            area += u32::from(r.w.0) * u32::from(r.h.0);
            render(&d, &mut frame, r);
        }
        reference.on_pointer_move(x, y, false);
        render(&reference, &mut full, screen);
        let diff = full.iter().zip(&frame).filter(|(a, b)| a != b).count();
        println!(
            "move ({x},{y}) rects={} sum_area={area} different_from_full={diff}",
            u.len()
        );
        #[cfg(feature = "verify")]
        assert_eq!(diff, 0, "partial pointer move ({x},{y})");
    }
    // Stock 1280x800 geometry. The default Dock's fifth button opens Browser.
    let update = d.on_click(640, 720);
    assert_eq!(d.focused_app(), Some(App::Browser));
    for i in 0..update.len() {
        render(&d, &mut frame, update.get(i).unwrap());
    }
    reference.on_click(640, 720);
    render(&reference, &mut full, screen);
    let diff = full.iter().zip(&frame).filter(|(a, b)| a != b).count();
    println!("open browser rects={} different_from_full={diff}", update.len());
    #[cfg(feature = "verify")]
    assert_eq!(diff, 0, "partial browser open");
    let frame = full;
    let title = "自研浏览器 · 演示起始页";
    let width = |s: &str| -> usize {
        s.chars()
            .map(|ch| {
                let glyph = ui_glyph(ch, FontWeight::Regular).or_else(|| {
                    if ch == '·' {
                        ui_glyph('.', FontWeight::Regular)
                    } else {
                        None
                    }
                });
                glyph.map_or(if ch as u32 >= 0x1100 { 14 } else { 8 }, |g| {
                    g.advance() as usize
                })
            })
            .sum()
    };
    let at = 530 - width(title) / 2 + width("自研");
    let unique = |x: usize| {
        let mut colors = std::collections::BTreeSet::<u32>::new();
        for y in 210..226 {
            colors.extend(&frame[y * W as usize + x..y * W as usize + x + 14]);
        }
        colors.len()
    };
    println!(
        "browser label x={at} y=210 colors per cell 研/浏/览={}/{}/{}",
        unique(at - 14),
        unique(at),
        unique(at + 14)
    );
    #[cfg(feature = "verify")]
    assert!(unique(at) > 1, "blank 浏 in browser title");
    if let Some(path) = std::env::var_os("AUI_REVIEW_PPM") {
        save_ppm(path, &frame);
    }
}

fn main() {
    editor();
    history_boundaries();
    text_input();
    pixels();
    layers();
    scheduling();
    desktop_editor();
    drag();
    desktop();
    #[cfg(feature = "verify")]
    println!("AUI verification passed");
}
