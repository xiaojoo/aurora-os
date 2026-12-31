//! Deterministic RGB8 snapshots. See docs/ui/golden/README.md for the replay contract.

use aui_compositor::{Compositor, DirtyRect};
use aui_core::{DrawCmd, Px, Rect};
use aui_desktop::settings_access::{AccessAction, AccessId, AccessValue};
use aui_desktop::{rect, rect_contains, App, Desktop, ACCENTS};
use aui_host::{write_ppm, RecordingPresenter, TestTarget};
use aui_render::MemoryTarget;
use aui_widgets::{progress_bar, toggle, toggle_pill_geom};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const BG: u32 = 0x121722FF;
const TRACK: u32 = 0x3A3A3AFF;
const ACCENT: u32 = (ACCENTS[0] << 8) | 255;
const WHITE: u32 = 0xFFFFFFFF;

struct Frame {
    name: &'static str,
    region: Rect,
    rgb: Vec<u8>,
    // Screen-space rows from the same semantic snapshot as the page.
    rows: Vec<(Rect, AccessId)>,
}

impl Frame {
    fn widget(name: &'static str, mut target: TestTarget) -> Self {
        let (w, h) = target.size();
        Self {
            name,
            region: rect(0, 0, w, h),
            rgb: target.render_rgb8(),
            rows: Vec::new(),
        }
    }

    fn write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        write_ppm(path, self.region.w.0, self.region.h.0, data)
    }

    fn verify_present(&self) {
        let mut compositor = Compositor::new(0);
        let mut recorder = RecordingPresenter::new();
        let r = self.region;
        compositor.add_damage(r);
        assert!(compositor.present(&mut recorder).ok);
        assert_eq!(recorder.calls, 1);
        assert_eq!(
            recorder.rects,
            [DirtyRect {
                x: r.origin.x.0.into(),
                y: r.origin.y.0.into(),
                w: r.w.0.into(),
                h: r.h.0.into(),
            }]
        );
    }

    fn compare(&self, baseline: &Path, out: &Path) -> io::Result<()> {
        let (w, h) = (self.region.w.0, self.region.h.0);
        let bytes = fs::read(baseline)?;
        // Accept exactly the P6 variant written by aui_host::write_ppm.
        let header = format!("P6\n{w} {h}\n255\n");
        let Some(expected) = bytes
            .strip_prefix(header.as_bytes())
            .filter(|pixels| pixels.len() == self.rgb.len())
        else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: invalid {w}x{h} P6 baseline", baseline.display()),
            ));
        };
        let Some(first) = expected.iter().zip(&self.rgb).position(|(a, b)| a != b) else {
            return Ok(());
        };
        let mut diff = vec![0; expected.len()];
        let mut count = 0;
        for ((a, b), d) in expected
            .chunks_exact(3)
            .zip(self.rgb.chunks_exact(3))
            .zip(diff.chunks_exact_mut(3))
        {
            if a != b {
                d.copy_from_slice(&[255, 0, 128]);
                count += 1;
            }
        }
        let dir = out.join(self.name);
        fs::create_dir_all(&dir)?;
        self.write(&dir.join("expected.ppm"), expected)?;
        self.write(&dir.join("actual.ppm"), &self.rgb)?;
        self.write(&dir.join("diff.ppm"), &diff)?;
        let index = first / 3;
        let x = (index % usize::from(w)) as u16;
        let y = (index / usize::from(w)) as u16;
        let (sx, sy) = (x + self.region.origin.x.0, y + self.region.origin.y.0);
        let node = self
            .rows
            .iter()
            .find(|(r, _)| rect_contains(*r, sx, sy))
            .map(|(_, id)| format!("{id:?}"))
            .unwrap_or_else(|| self.name.into());
        let offset = index * 3;
        let message = format!(
            "{}: {count} changed pixels, first=({x},{y}) screen=({sx},{sy}) node={node} expected={:?} actual={:?}",
            self.name, &expected[offset..offset+3], &self.rgb[offset..offset+3],
        );
        fs::write(dir.join("first.txt"), &message)?;
        Err(io::Error::other(format!("{message} in {}", dir.display())))
    }
}

fn toggles(shift: u16) -> Frame {
    let mut target = TestTarget::filled(120, 72, BG);
    for (x, checked) in [(8, false), (68, true)] {
        let track = rect(x, 8, 44, 24);
        let g = toggle_pill_geom(track, checked, ACCENT, TRACK, WHITE, 0xAEB9CCFF, 3);
        let r = g.knob_r;
        // Only the checked pill's indicator moves in the negative control.
        let dx = if checked { shift } else { 0 };
        let knob = rect(g.knob_cx - r + dx, g.knob_cy - r, 2 * r, 2 * r);
        target.draw(&[
            DrawCmd::RoundRect {
                rect: track,
                radius: Px(12),
                rgba: g.track_rgba,
            },
            DrawCmd::RoundRect {
                rect: knob,
                radius: Px(r),
                rgba: g.knob_rgba,
            },
        ]);
        target.draw(toggle(rect(x, 40, 44, 24), checked, ACCENT, TRACK, WHITE).cmds());
    }
    Frame::widget("toggle", target)
}

fn progress() -> Frame {
    let mut target = TestTarget::filled(217, 56, BG);
    for (y, value) in [(8, 0), (24, 500), (40, 1000)] {
        target.draw(progress_bar(rect(8, y, 201, 8), value, TRACK, ACCENT).cmds());
    }
    Frame::widget("progress-bar", target)
}

fn settings() -> Frame {
    let (w, h) = (1280, 800);
    let mut d = Desktop::new(w, h);
    d.tick(Some(0));
    d.on_click(827, 720); // Dock → Settings
    assert_eq!(d.focused_app(), Some(App::Settings));
    d.on_click(250, 626); // sidebar → Accessibility
    let theme = &d.settings_ui().display;
    assert!(theme.dark);
    assert_eq!((theme.ui_scale, theme.accent, theme.wallpaper), (1, 0, 0));
    assert!(!d
        .access_action(AccessId::ReduceMotion, AccessAction::Activate)
        .is_empty());
    let mut rows = Vec::new();
    let mut focused = Vec::new();
    let mut nodes = 0;
    d.access_nodes(|n| {
        nodes += 1;
        if let Some(row) = n.row_bounds {
            rows.push((row, n.id));
        }
        if n.focused {
            focused.push((n.id, n.value));
        }
    });
    assert_eq!(nodes, 13);
    assert_eq!(
        focused,
        [(AccessId::ReduceMotion, AccessValue::Toggle(true))]
    );
    assert!(d.settings_ui().access.reduce_motion);
    let mut buf = vec![0; w as usize * h as usize];
    d.render(
        &mut MemoryTarget::new(&mut buf, w, h, w as usize),
        rect(0, 0, w, h),
    );
    // Crop the main pane after a full draw. Desktop words are ARGB, unlike TestTarget RGBA.
    let region = rect(408, 46, 749, 646);
    let mut rgb = Vec::with_capacity(region.w.0 as usize * region.h.0 as usize * 3);
    for y in region.origin.y.0..region.origin.y.0 + region.h.0 {
        let i = usize::from(y) * usize::from(w) + usize::from(region.origin.x.0);
        for p in &buf[i..i + usize::from(region.w.0)] {
            rgb.extend_from_slice(&p.to_be_bytes()[1..]);
        }
    }
    Frame {
        name: "settings-access",
        region,
        rgb,
        rows,
    }
}

fn run(update: bool, shift: bool) -> io::Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = root.join("build/aui-golden");
    for frame in [toggles(u16::from(shift)), progress(), settings()] {
        frame.verify_present();
        let path = root
            .join("docs/ui/golden")
            .join(format!("{}.ppm", frame.name));
        if update {
            frame.write(&path, &frame.rgb)?;
        } else {
            frame.compare(&path, &out)?;
        }
        println!(
            "{} {}x{} {}",
            frame.name,
            frame.region.w.0,
            frame.region.h.0,
            if update { "updated" } else { "ok" }
        );
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => run(false, false),
        [arg] if arg == "--update" => run(true, false),
        [arg] if arg == "--shift-knob" => run(false, true),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "golden [--update | --shift-knob]",
        )),
    }
}

#[test]
fn visual_baselines() -> io::Result<()> {
    run(false, false)
}
