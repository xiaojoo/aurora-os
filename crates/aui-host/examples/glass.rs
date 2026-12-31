//! Run with `cargo run --release --locked --offline -p aui-host --example glass`.
//! Optional arguments: `--diff-dir <new directory>` and `--negative` (flip one pixel).
//! All timings use the host clock. Presentation copies painted rows to another
//! ARGB buffer. No device I/O, QEMU waits or reference rendering enter the samples.

#![forbid(unsafe_code)]

use aui_core::Rect;
use aui_desktop::{rect, rect_intersect, App, Desktop, TaskbarCache, Update};
use aui_host::write_ppm;
use aui_render::MemoryTarget;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

const W: u16 = 1280;
const H: u16 = 800;
const LEN: usize = W as usize * H as usize;
const SCREEN: Rect = rect(0, 0, W, H);

#[derive(Clone, Copy, Debug)]
enum Event {
    Move(u16, u16),
    Click(u16, u16),
    Drag(u16, u16),
    Scroll,
    Tick(u64),
    Point(u16, u16),
}
use Event::*;

const DRAG: &[Event] = &[
    Click(700, 230), Drag(700, 230), Drag(900, 400), Drag(1279, 799), Move(1279, 799),
];

impl Event {
    fn apply(self, d: &mut Desktop) -> Update {
        match self {
            Move(x, y) => d.on_pointer_move(x, y, false),
            Click(x, y) => d.on_click(x, y),
            Drag(x, y) => d.on_pointer_move(x, y, true),
            Scroll => d.on_wheel(1),
            Tick(us) => d.tick(Some(us)),
            Point(x, y) => Update::one(rect(x, y, 1, 1)),
        }
    }
}

#[derive(Default)]
struct Sample {
    input: u64,
    clip: u64,
    paint: u64,
    blur: u64,
    copy: u64,
    frame: u64,
    hits: u64,
    reads: u64,
    area: u64,
    bytes: u64,
}

fn ns(start: Instant) -> u64 {
    start.elapsed().as_nanos() as u64
}

// Inclusion–exclusion on at most four expanded rectangles, outside the measured stages.
fn union_area(clips: &[Rect]) -> u64 {
    let Some((&r, rest)) = clips.split_first() else { return 0 };
    let mut overlaps = [rect(0, 0, 0, 0); 4];
    let mut n = 0;
    for &other in rest {
        if let Some(common) = rect_intersect(r, other) {
            overlaps[n] = common;
            n += 1;
        }
    }
    u64::from(r.w.0) * u64::from(r.h.0) + union_area(rest) - union_area(&overlaps[..n])
}

fn present(dirty: Update, back: &[u32], front: &mut [u32]) -> u64 {
    let mut bytes = 0;
    for i in 0..dirty.len() {
        let Some(r) = dirty.get(i) else { continue };
        for y in r.origin.y.0..r.origin.y.0 + r.h.0 {
            let start = usize::from(y) * usize::from(W) + usize::from(r.origin.x.0);
            let row = start..start + usize::from(r.w.0);
            front[row.clone()].copy_from_slice(&back[row]);
            bytes += 4 * u64::from(r.w.0);
        }
    }
    bytes
}

fn sample(
    d: &mut Desktop,
    cache: &mut TaskbarCache<'_>,
    back: &mut [u32],
    front: &mut [u32],
    event: Event,
) -> Sample {
    let mut s = Sample::default();
    let mut clips = [rect(0, 0, 0, 0); 4];
    let mut painted_regions = Update::none();
    let mut n = 0;
    let start = Instant::now();
    let dirty = event.apply(d);
    s.input = ns(start);
    for i in 0..dirty.len() {
        let Some(r) = dirty.get(i) else { continue };
        let stat = cache.render(d, back, r, || ns(start));
        if let Some(clip) = stat.clip {
            // Backdrop blur can change pixels outside the triggering rectangle.
            // These clips already lie inside the screen. Coalesce repeated panels
            // for presentation, keeping the original clips for union accounting.
            painted_regions.push(clip);
            clips[n] = clip;
            n += 1;
        }
        s.clip += stat.clip_ns;
        s.blur += stat.blur_ns;
        s.hits += u64::from(stat.reused);
        s.reads += stat.blur_reads;
    }
    let painted = ns(start);
    s.paint = painted - s.input - s.clip - s.blur;
    s.bytes = present(painted_regions, back, front);
    s.frame = ns(start);
    s.copy = s.frame - painted;
    s.area = union_area(&clips[..n]);
    s
}

fn summarize(phase: &str, cached: bool, samples: &[Sample]) -> u64 {
    let total = |field: fn(&Sample) -> u64| samples.iter().map(field).sum::<u64>();
    let pct = |field: fn(&Sample) -> u64| {
        let mut ns: Vec<_> = samples.iter().map(field).collect();
        ns.sort_unstable();
        [50, 95, 99].map(|p| ns[(ns.len() * p).div_ceil(100) - 1])
    };
    let frame = pct(|s| s.frame);
    println!(
        "{phase} cached={cached} n={} hits={} bar_reads={} expanded_union_px={} copied_bytes={} ns[p50,p95,p99] input={:?} clip_layout={:?} paint={:?} bar_blur={:?} present={:?} frame={frame:?}",
        samples.len(), total(|s| s.hits), total(|s| s.reads), total(|s| s.area),
        total(|s| s.bytes), pct(|s| s.input), pct(|s| s.clip), pct(|s| s.paint),
        pct(|s| s.blur), pct(|s| s.copy)
    );
    frame[1]
}

fn compare(actual: &[u32], expected: &[u32], dir: Option<&Path>) -> io::Result<()> {
    let Some(i) = actual.iter().zip(expected).position(|(x, y)| x != y) else { return Ok(()) };
    let count = actual.iter().zip(expected).filter(|(x, y)| x != y).count();
    let msg = format!(
        "{count} different pixels, first=({},{}) actual={:08X} expected={:08X}",
        i % usize::from(W), i / usize::from(W), actual[i], expected[i]
    );
    if let Some(dir) = dir {
        // Never overwrite an existing baseline, even on an intentional mismatch.
        std::fs::create_dir(dir)?;
        let rgb = |p: &[u32]| -> Vec<u8> {
            p.iter().flat_map(|v| [(v >> 16) as u8, (v >> 8) as u8, *v as u8]).collect()
        };
        let diff: Vec<u8> = actual.iter().zip(expected)
            .flat_map(|(x, y)| if x == y { [0, 0, 0] } else { [255, 0, 128] })
            .collect();
        write_ppm(dir.join("actual.ppm"), W, H, &rgb(actual))?;
        write_ppm(dir.join("expected.ppm"), W, H, &rgb(expected))?;
        write_ppm(dir.join("diff.ppm"), W, H, &diff)?;
        std::fs::write(dir.join("first.txt"), &msg)?;
    }
    Err(io::Error::other(msg))
}

fn full(d: &Desktop, pixels: &mut [u32]) {
    d.render(&mut MemoryTarget::new(pixels, W, H, usize::from(W)), SCREEN);
}

struct Options {
    diff_dir: Option<PathBuf>,
    negative: bool,
}

fn replay(phase: &str, events: &[Event], opt: &Options) -> io::Result<()> {
    let mut baseline_p95 = 0;
    for cached in [false, true] {
        let mut d = Desktop::new(W, H);
        let mut reference = Desktop::new(W, H);
        for desk in [&mut d, &mut reference] {
            if phase == "drag" {
                desk.tick(Some(1_000_000));
                desk.on_click(524, 720);
                assert_eq!(desk.focused_app(), Some(App::Terminal));
            }
            if phase == "cold" || phase == "warm" {
                desk.on_pointer_move(640, 785, false);
            }
        }
        let mut storage = vec![0; if cached { TaskbarCache::required_pixels(&d) } else { 0 }];
        let mut cache = TaskbarCache::new(&mut storage);
        let mut back = vec![0; LEN];
        let mut expected = vec![0; LEN];
        cache.render(&d, &mut back, SCREEN, || 0);
        full(&reference, &mut expected);
        compare(&back, &expected, opt.diff_dir.as_deref())?;
        let mut front = back.clone();
        let mut samples = Vec::with_capacity(events.len());
        for (i, &event) in events.iter().enumerate() {
            if phase == "cold" {
                cache.invalidate();
            }
            let s = sample(&mut d, &mut cache, &mut back, &mut front, event);
            event.apply(&mut reference);
            full(&reference, &mut expected);
            if opt.negative && cached && phase == "warm" && i == 0 {
                front[785 * usize::from(W) + 640] ^= 1;
            }
            for (name, buf) in [("back", &back), ("front", &front)] {
                compare(buf, &expected, opt.diff_dir.as_deref()).map_err(|err| {
                    io::Error::other(format!("{phase} cached={cached} step={i} {event:?} {name}: {err}"))
                })?;
            }
            if phase == "warm" || phase == "cold" {
                let hit = cached && phase == "warm";
                assert_eq!(s.hits > 0, hit);
                assert_eq!(s.reads == 0, hit);
            }
            if phase == "settings" && matches!(event, Tick(_)) && cached {
                assert!(s.reads > 0, "theme or scale transition must invalidate the bar");
            }
            samples.push(s);
        }
        match phase {
            "pointer" => assert_eq!(d.focused_app(), Some(App::Browser)),
            "settings" => {
                assert!(!d.settings_ui().display.dark);
                assert_eq!(d.settings_ui().display.ui_scale, 2);
                assert_ne!(d.focused_app(), Some(App::Settings));
            }
            _ => {}
        }
        let p95 = summarize(phase, cached, &samples);
        if cached && phase == "warm" {
            println!("warm_p95_no_regression={}", p95 <= baseline_p95);
        }
        baseline_p95 = p95;
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let mut opt = Options { diff_dir: None, negative: false };
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--negative" {
            opt.negative = true;
        } else if arg == "--diff-dir" {
            let dir = args.next().filter(|s| !s.is_empty()).ok_or_else(|| io::Error::other("missing directory"))?;
            opt.diff_dir = Some(dir.into());
        } else {
            return Err(io::Error::other("expected --negative or --diff-dir <new directory>"));
        }
    }
    let cache_bytes = TaskbarCache::required_pixels(&Desktop::new(W, H)) * 4;
    println!("ARGB {W}x{H} host frame_buffers_bytes={} extra_cache_bytes={cache_bytes}", 3 * LEN * 4);
    let foreground: Vec<_> = (0..64).map(|i| Move(650 - 10 * (i % 2), 785)).collect();
    replay("cold", &foreground, &opt)?;
    replay("warm", &foreground, &opt)?;
    replay("clips", &[Point(0,0), Point(512,320), Point(1050,42), Point(640,720), Point(640,785)], &opt)?;
    replay("pointer", &[Move(645,400), Move(1050,42), Move(640,720), Move(640,785), Move(512,320), Click(640,720)], &opt)?;
    replay("drag", DRAG, &opt)?;
    // Settings overlaps the other windows. Change wallpaper, theme and scale, visit
    // Accessibility at 150%, then close the covering window.
    replay("settings", &[
        Click(827,720), Click(250,185), Click(692,204), Click(1068,384), Tick(1_000_000),
        Scroll, Scroll, Scroll, Scroll, Scroll, Scroll, Scroll,
        Click(1040,406), Click(1040,513), Tick(2_000_000), Click(250,626), Click(158,27),
    ], &opt)?;
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        if let Some(peak) = status.lines().find(|s| s.starts_with("VmHWM:")) {
            println!("process {peak}");
        }
    }
    println!("back_and_front_vs_full=0");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_presents_blurred_pixels_outside_input_damage() -> io::Result<()> {
        replay("drag", DRAG, &Options { diff_dir: None, negative: false })
    }

    #[test]
    fn overlapping_clips_count_once() {
        let a = rect(1, 0, 5, 2);
        let b = rect(3, 1, 4, 3);
        assert_eq!(union_area(&[a, b, a]), 19);
    }

    #[test]
    fn short_cache_falls_back() {
        let d = Desktop::new(W, H);
        let mut short = vec![0; TaskbarCache::required_pixels(&d) - 1];
        let mut cache = TaskbarCache::new(&mut short);
        let mut back = vec![0; LEN];
        let mut expected = vec![0; LEN];
        let dirty = rect(640, 785, 1, 1);
        d.render(&mut MemoryTarget::new(&mut expected, W, H, usize::from(W)), dirty);
        for _ in 0..2 {
            let s = cache.render(&d, &mut back, dirty, || 0);
            assert!(!s.reused && s.blur_reads > 0);
            assert!(back == expected);
        }
    }
}
