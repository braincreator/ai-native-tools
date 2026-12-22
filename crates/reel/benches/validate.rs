//! Budget of the design (docs/superpowers/specs/2026-12-21-reel-design.md,
//! section 8): `validate` on a 30-scene timeline, against 50 ms.
//!
//! The bench writes a 30-scene timeline to one temporary file and times the
//! whole `validate` command in-process — `reel::commands::validate_timeline`,
//! the exact function the CLI runs, so the file read, the parse, the
//! substitute, the validation and the font and image checks are all inside
//! the measured call; the process start and the printing are not (the cold
//! start and the end-to-end budgets cover those). The timeline holds no
//! fonts and no images, so the command does no IO beyond the one file: 30
//! scenes, each with a background color and five rect items, two of them
//! keyframed.
//!
//! Run: `cargo bench -p reel --bench validate`. Prints one line:
//! `validate_30_scenes <median> ms`.

use std::time::Instant;

use reel::commands::validate_timeline;

/// Warm-up runs before timing.
const WARMUP: u32 = 5;
/// Timed runs; the median of these is printed.
const RUNS: u32 = 50;

/// The 30-scene timeline the budget names: generated, so every run measures
/// the same input without a committed fixture. Each scene carries a
/// background color and five rects with fills, two of them keyframed — the
/// shape of a slide deck, which is what a 30-scene timeline is.
fn timeline_30_scenes() -> String {
    let mut text = String::from("[output]\nwidth = 1920\nheight = 1080\nfps = 30\n\n");
    for scene in 0..30 {
        text.push_str(&format!(
            "[[scenes]]\nid = \"scene-{scene}\"\nduration = 3.0\nbackground = \"#0f1116\"\n\n"
        ));
        for item in 0..5 {
            let x = 80 + item * 340;
            text.push_str(&format!(
                "[[scenes.items]]\ntype = \"rect\"\nx = {x}\ny = 200\nw = 300\nh = 200\nradius = 16\nfill = \"#1a2a55\"\n\n"
            ));
            if item < 2 {
                text.push_str(
                    "[[scenes.items.keys]]\nt = 0.0\nx = 80\n\n[[scenes.items.keys]]\nt = 1.0\nx = 160\n\n",
                );
            }
        }
    }
    text
}

/// The median: with an even sample count, the lower of the two middle
/// samples.
fn median(samples: &[f64]) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[sorted.len() / 2]
}

fn main() {
    let path =
        std::env::temp_dir().join(format!("reel-bench-30-scenes-{}.toml", std::process::id()));
    std::fs::write(&path, timeline_30_scenes()).expect("the bench timeline is written");
    let path = path.to_string_lossy().into_owned();

    for _ in 0..WARMUP {
        validate_timeline(&path).expect("the bench timeline validates");
    }
    let mut samples = Vec::with_capacity(RUNS as usize);
    for _ in 0..RUNS {
        let started = Instant::now();
        let result = validate_timeline(&path);
        let elapsed = started.elapsed();
        let result = result.expect("the bench timeline validates");
        assert_eq!(result.scenes.len(), 30, "the bench timeline has 30 scenes");
        samples.push(elapsed.as_secs_f64() * 1000.0);
    }

    std::fs::remove_file(&path).ok();

    println!("validate_30_scenes {} ms", median(&samples));
}
