//! Host wall time for the CPU full-screen paint only, not presentation or input latency.
//! cargo run --release -p aui-host --example software_frame > frames.csv
//! Append `-- --flip-pixel` before redirection for a failing, still auditable capture.

use aui_desktop::{rect, Desktop};
use aui_render::MemoryTarget;
use std::env::{self, consts};
use std::error::Error;
use std::io::{self, Write};
use std::time::Instant;

const WIDTH: u16 = 1280;
const HEIGHT: u16 = 800;
const STRIDE: usize = WIDTH as usize;
const PIXELS: usize = STRIDE * HEIGHT as usize;
const POINTS: [(u16, u16); 2] = [(222, 168), (222, 203)]; // soak.py: Documents, Downloads
const WARMUP: usize = 20;
const SAMPLES: usize = 200;

fn rgb(pixels: &[u32], x: usize, y: usize) -> u32 {
    pixels[y * STRIDE + x] & 0x00ff_ffff // Desktop words are ARGB.
}

// Independent of the layout helpers, like soak_pixels.py: Documents stays selected;
// Downloads alone changes from card to hover. Check both the fill and the selection bar.
fn check_reference(pixels: &[u32], downloads: bool) -> Result<(), &'static str> {
    for (top, selected) in [(151, true), (186, false)] {
        for dy in 0..34 {
            let bg = if (selected || downloads) && (3..31).contains(&dy) {
                0x27_2d_38
            } else {
                0x17_1d_29
            };
            if (294..369).any(|x| rgb(pixels, x, top + dy) != bg) {
                return Err("wrong Files sidebar highlight");
            }
            let bar = if selected { 0x3d_5a_fe } else { bg };
            if (8..26).contains(&dy) && rgb(pixels, 171, top + dy) != bar {
                return Err("wrong Files sidebar selection");
            }
        }
    }
    // Pin both complete frames outside the timing loop. The same wrong pixel in
    // reference and sample otherwise passes. Cross-checked with direct 25-tap
    // sums instead of the rolling blur (G0, doc/plan.md). Hash ARGB words, not bytes.
    let expected = if downloads {
        0xb307_9c6c_b7ae_3308
    } else {
        0x6152_47d7_4e5f_e771
    };
    let fingerprint = pixels.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &pixel| {
        (h ^ u64::from(pixel)).wrapping_mul(0x100_0000_01b3)
    });
    if fingerprint != expected {
        return Err("unexpected full-screen reference; check the G0 golden frames");
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    if cfg!(debug_assertions) {
        return Err("software_frame requires --release".into());
    }
    let args: Vec<_> = env::args().skip(1).collect();
    let flip = match args.as_slice() {
        [] => false,
        [arg] if arg == "--flip-pixel" => true,
        _ => return Err("usage: software_frame [--flip-pixel]".into()),
    };
    let threads = std::thread::available_parallelism()?;
    let mut desktop = Desktop::new(WIDTH, HEIGHT);
    desktop.tick(Some(0));
    desktop.set_hardware_cursor(true); // Keep the moving sprite off the software canvas.
    let theme = &desktop.settings_ui().display;
    if !theme.dark || (theme.ui_scale, theme.accent, theme.wallpaper) != (1, 0, 0) {
        return Err("unexpected desktop theme".into());
    }
    let full = rect(0, 0, WIDTH, HEIGHT);
    let references = POINTS.map(|(x, y)| {
        desktop.on_pointer_move(x, y, false);
        let mut pixels = vec![0; PIXELS];
        let mut target = MemoryTarget::new(&mut pixels, WIDTH, HEIGHT, STRIDE);
        desktop.render(&mut target, full);
        pixels
    });
    check_reference(&references[0], false)?;
    check_reference(&references[1], true)?;

    let mut pixels = vec![0; PIXELS];
    let mut frames = Vec::with_capacity(WARMUP + SAMPLES);
    for i in 0..WARMUP + SAMPLES {
        let side = i % 2;
        let (x, y) = POINTS[side];
        desktop.on_pointer_move(x, y, false);
        let mut target = MemoryTarget::new(&mut pixels, WIDTH, HEIGHT, STRIDE);
        let start = Instant::now();
        desktop.render(&mut target, full);
        let ns = start.elapsed().as_nanos();

        if flip && i == WARMUP + SAMPLES - 1 {
            pixels[PIXELS - 1] ^= 1; // Outside both probes, before the real comparison.
        }
        let mismatches = pixels
            .iter()
            .zip(&references[side])
            .filter(|(a, b)| a != b)
            .count();
        if mismatches != 0 {
            let mut changed = pixels
                .iter()
                .zip(&references[side])
                .enumerate()
                .filter(|(_, (a, b))| a != b);
            if let Some((pos, (actual, expected))) = changed.next() {
                let end = changed.next_back().map_or(pos, |(j, _)| j);
                eprintln!(
                    "paint {}: {mismatches} mismatches, first ({},{}) {actual:08x} vs {expected:08x}, last ({},{})",
                    i + 1, pos % STRIDE, pos / STRIDE, end % STRIDE, end / STRIDE
                );
            }
        }
        let docs = rgb(&pixels, 320, 168);
        let downloads = rgb(&pixels, 320, 203);
        frames.push((x, y, ns, mismatches, docs, downloads));
    }

    let mut sorted: Vec<_> = frames[WARMUP..].iter().map(|f| f.2).collect();
    sorted.sort_unstable();
    let rank = |p: usize| sorted[(p * sorted.len()).div_ceil(100) - 1];
    let mut out = io::stdout().lock();
    writeln!(out, "os,arch,threads,profile,width,height,theme,cursor")?;
    writeln!(
        out,
        "{},{},{threads},release,{WIDTH},{HEIGHT},dark,external",
        consts::OS,
        consts::ARCH
    )?;
    writeln!(
        out,
        "phase,frame,x,y,render_ns,mismatched_pixels,documents_rgb,downloads_rgb"
    )?;
    let mut bad = false;
    for (i, (x, y, ns, mismatches, docs, downloads)) in frames.into_iter().enumerate() {
        let (phase, n) = if i < WARMUP {
            ("warmup", i + 1)
        } else {
            ("sample", i + 1 - WARMUP)
        };
        writeln!(
            out,
            "{phase},{n},{x},{y},{ns},{mismatches},{docs:06x},{downloads:06x}"
        )?;
        bad |= mismatches != 0 || ns == 0;
    }
    writeln!(
        out,
        "scope,clock,warmup,samples,method,p50_ns,p95_ns,p99_ns"
    )?;
    writeln!(
        out,
        "Desktop::render,Instant,{WARMUP},{SAMPLES},nearest-rank,{},{},{}",
        rank(50),
        rank(95),
        rank(99)
    )?;
    out.flush()?;
    if bad {
        return Err("pixel mismatch or zero render time; see frames CSV".into());
    }
    Ok(())
}
