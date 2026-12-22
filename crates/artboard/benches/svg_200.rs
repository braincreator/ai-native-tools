//! Budget of the design (docs/superpowers/specs/2026-12-22-artboard-design.md,
//! section 10): `artboard svg` on the 200-item design, against 150 ms —
//! the same budget as lint because text shaping dominates both.
//!
//! The bench times the whole export command in-process —
//! `artboard::commands::export_svg`, the exact function the CLI runs, so
//! the file read, the pipeline through layout, the text shaping and the SVG
//! writing are all inside the measured call; the process start is not. The
//! input is the committed fixture the budget names —
//! `tests/fixtures/designs/cards-200.toml`, 200 items — and the output
//! goes to one temporary file each run overwrites with `force`, removed
//! when the bench ends.
//!
//! Run: `cargo bench -p artboard --bench svg_200`. Prints one line:
//! `svg_200_items <median> ms`.

use std::time::Instant;

use artboard::commands::{SvgArgs, export_svg};

/// Warm-up runs before timing.
const WARMUP: u32 = 5;
/// Timed runs; the median of these is printed.
const RUNS: u32 = 50;

fn median(samples: &[f64]) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[sorted.len() / 2]
}

fn main() {
    let path = format!(
        "{}/tests/fixtures/designs/cards-200.toml",
        env!("CARGO_MANIFEST_DIR")
    );
    let out = std::env::temp_dir().join(format!("artboard-bench-svg-{}.svg", std::process::id()));
    let args = SvgArgs {
        path,
        frame: Some("cards".to_owned()),
        out: Some(out.to_string_lossy().into_owned()),
        force: true,
    };

    for _ in 0..WARMUP {
        let result = export_svg(&args).expect("the bench fixture exports");
        assert_eq!(result.files.len(), 1, "one frame, one SVG");
    }
    let mut samples = Vec::with_capacity(RUNS as usize);
    for _ in 0..RUNS {
        let started = Instant::now();
        let result = export_svg(&args);
        let elapsed = started.elapsed();
        let result = result.expect("the bench fixture exports");
        assert_eq!(result.files.len(), 1, "one frame, one SVG");
        assert!(result.files[0].bytes > 0, "the SVG is written");
        samples.push(elapsed.as_secs_f64() * 1000.0);
    }

    std::fs::remove_file(&out).ok();

    println!("svg_200_items {} ms", median(&samples));
}
