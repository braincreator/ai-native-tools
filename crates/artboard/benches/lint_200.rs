//! Budget of the design (docs/superpowers/specs/2026-12-22-artboard-design.md,
//! section 10): `artboard lint` on the 200-item design, against 150 ms.
//!
//! The bench times the whole `lint` command in-process —
//! `artboard::commands::lint_command`, the exact function the CLI runs, so
//! the file read, the parse, the resolve, the validation, the font load,
//! the layout (text shaping included) and the nine rules are all inside the
//! measured call; the process start and the printing are not (the cold
//! start budget covers those). The input is the committed fixture the
//! budget names — `tests/fixtures/designs/cards-200.toml`, 200 items, clean
//! — so every run measures the same committed bytes.
//!
//! Run: `cargo bench -p artboard --bench lint_200`. Prints one line:
//! `lint_200_items <median> ms`.

use std::time::Instant;

use artboard::commands::{LintArgs, lint_command};

/// Warm-up runs before timing.
const WARMUP: u32 = 5;
/// Timed runs; the median of these is printed.
const RUNS: u32 = 50;

/// The committed fixture the budget names.
fn fixture() -> String {
    format!(
        "{}/tests/fixtures/designs/cards-200.toml",
        env!("CARGO_MANIFEST_DIR")
    )
}

/// The median: with an even sample count, the lower of the two middle
/// samples.
fn median(samples: &[f64]) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[sorted.len() / 2]
}

fn main() {
    let args = LintArgs {
        path: fixture(),
        strict: false,
    };

    for _ in 0..WARMUP {
        let report = lint_command(&args).expect("the bench fixture lints");
        assert!(report.clean, "the bench fixture lints clean");
    }
    let mut samples = Vec::with_capacity(RUNS as usize);
    for _ in 0..RUNS {
        let started = Instant::now();
        let report = lint_command(&args);
        let elapsed = started.elapsed();
        let report = report.expect("the bench fixture lints");
        assert!(report.clean, "the bench fixture lints clean");
        samples.push(elapsed.as_secs_f64() * 1000.0);
    }

    println!("lint_200_items {} ms", median(&samples));
}
