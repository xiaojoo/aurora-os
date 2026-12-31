//! Check the painted pixels, independently of the layout helpers.
extern crate std;

use super::*;
use aui_render::MemoryTarget;
use core::ops::Range;
use std::vec;

const W: usize = 1280;

fn hovered(d: &mut Desktop, row: Rect) -> std::vec::Vec<u32> {
    d.set_hardware_cursor(true);
    d.on_pointer_move(row.origin.x.0, row.origin.y.0, false);
    assert!(d.hover_is(row));
    render(d)
}

fn render(d: &Desktop) -> std::vec::Vec<u32> {
    let mut pixels = vec![0; W * 800];
    d.render(
        &mut MemoryTarget::new(&mut pixels, W as u16, 800, W),
        rect(0, 0, W as u16, 800),
    );
    pixels
}

fn span(mut points: impl DoubleEndedIterator<Item = u16>) -> Range<u16> {
    let first = points.next().expect("missing visible pixels");
    first..points.next_back().unwrap_or(first) + 1
}

fn index(r: Rect, x: u16, y: u16) -> usize {
    usize::from(r.origin.y.0 + y) * W + usize::from(r.origin.x.0 + x)
}

fn check_search(d: &Desktop, r: Rect) {
    let pixels = render(d);
    for x in [8..29, 32..150] {
        let ink = span((2..r.h.0 - 2).filter(|&y| {
            let base = pixels[index(r, 6, y)];
            x.clone().any(|dx| pixels[index(r, dx, y)] != base)
        }));
        assert!((ink.start + ink.end).abs_diff(r.h.0) <= 1, "{r:?} {x:?}: {ink:?}");
    }
}

fn check_row(d: &mut Desktop, r: Rect, sample: u16, parts: &[Range<u16>], pad: u16) {
    let pixels = hovered(d, r);
    let fill = pixels[index(r, sample, r.h.0 / 2)];
    assert_ne!(fill, C_CARD, "missing highlight at {r:?}");
    let bg = span((0..r.h.0).filter(|&y| pixels[index(r, sample, y)] == fill));
    assert_eq!(bg, pad..r.h.0 - pad, "{r:?} highlight");
    // Compare to the same scan line to include even faint antialiasing. Exclude dividers.
    for x in parts {
        let ink = span((1..r.h.0 - 1).filter(|&y| {
            let base = pixels[index(r, sample, y)];
            x.clone().any(|dx| pixels[index(r, dx, y)] != base)
        }));
        // Twice the center, in pixel-edge coordinates. Allow half a pixel for odd heights.
        assert!(
            (ink.start + ink.end).abs_diff(bg.start + bg.end) <= 1,
            "{r:?} {x:?} content={ink:?} hover={bg:?}"
        );
    }
}

#[test]
fn files_hover_centers_icons_labels_and_background() {
    let mut d = Desktop::new(1280, 800);
    for i in 0..8 {
        let r = d.files_sidebar_rect(i);
        check_row(&mut d, r, 9, &[13..35, 42..128], 3);
    }
    for i in 0..3 {
        let action = d.files_action_rect(i);
        check_row(&mut d, action, 7, &[8..28, 31..66], 0);
    }
    let up = d.files_tool_rect(2);
    assert!(d.files.can_up());
    check_row(&mut d, up, 7, &[9..27], 0);
    let row = d.files_row_rect(1);
    check_row(&mut d, row, 7, &[8..42, 48..228], 3);
    d.files.more_open = true;
    let more = d.files_more_item_rect(0);
    check_row(&mut d, more, 7, &[169..191, 9..128], 0);
    d.files.more_open = false;
    let downloads = d.files_sidebar_rect(2);
    d.on_click(downloads.origin.x.0, downloads.origin.y.0 + 33);
    assert!(d.files_sidebar_selected(2));
    check_search(&d, d.files_search_rect());
}

#[test]
fn settings_highlight_and_text_share_a_center() {
    let mut d = Desktop::new(1280, 800);
    d.open_app(App::Settings);
    for i in 0..SETTINGS_NAV.len() {
        let r = d.settings_tab_rect(i);
        check_row(&mut d, r, 9, &[11..31, 41..140], 3);
    }
    let display = d.settings_tab_rect(1);
    d.on_click(display.origin.x.0, display.origin.y.0 + 33);
    assert_eq!(d.settings_tab, 1);
    check_search(&d, d.settings_search_rect());
}

#[test]
fn launcher_hover_contains_the_entire_icon_and_label() {
    let mut d = Desktop::new(1280, 800);
    d.launcher_open = true;
    let search = d.launcher_search_rect();
    let mut panel = vec![0; W * 800];
    paint_launcher(&d, &mut MemoryTarget::new(&mut panel, W as u16, 800, W));
    // Ignore the dark acrylic grain and the 2px accent line below the prompt.
    for x in [9..29, 34..210] {
        let ink = span((2..search.h.0 - 2).filter(|&y| {
            x.clone().any(|dx| panel[index(search, dx, y)] & 0xff > 100)
        }));
        assert!((ink.start + ink.end).abs_diff(search.h.0) <= 1, "{x:?}: {ink:?}");
    }
    // Draw on black so even faint antialiasing is detectable without the acrylic noise.
    let render_tile = |d: &Desktop, i| {
        let mut pixels = vec![0; W * 800];
        paint_launcher_tile(d, &mut MemoryTarget::new(&mut pixels, W as u16, 800, W), i);
        pixels
    };
    for i in 0..LAUNCHER_TILES {
        let r = d.launcher_tile_rect(i);
        d.on_pointer_move(0, 0, false);
        let plain = render_tile(&d, i);
        d.on_pointer_move(r.origin.x.0, r.origin.y.0, false);
        assert!(d.hover_is(r));
        let hot = render_tile(&d, i);
        let changed = |x, y| plain[index(r, x, y)] != hot[index(r, x, y)];
        let ink = |x, y| plain[index(r, x, y)] & 0x00ff_ffff != 0;
        let rows = |visible: &dyn Fn(u16, u16) -> bool| {
            span((0..r.h.0).filter(|&y| (0..r.w.0).any(|x| visible(x, y))))
        };
        let bg = rows(&changed);
        let group = rows(&ink);
        assert_eq!(bg, 3..65, "tile {i} hover");
        assert_eq!(group, 8..60, "tile {i} icon and label");
        for y in group {
            let width = span((0..r.w.0).filter(|&x| changed(x, y)));
            assert!(
                (0..r.w.0).all(|x| !ink(x, y) || width.contains(&x)),
                "tile {i} y={y}"
            );
        }
    }
    let settings = d.launcher_tile_rect(3);
    d.on_click(settings.origin.x.0, settings.origin.y.0 + 67);
    assert_eq!(d.focused_app(), Some(App::Settings));
}
