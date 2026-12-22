//! Budget of design section 9, property 3: one edit program of ten steps
//! on a 10 KB text.
//!
//! The text is deterministic Rust-like filler of at least 10,240 bytes
//! (256 lines); the program is ten steps that all apply — anchored and
//! unanchored `replace_block`, `add_line`, `remove_line`, `rename_id`,
//! `swap_ids`, `insert_import`, `dedup_lines`, `normalize_fmt`. The
//! printed number is the median microseconds of one `apply_program` call
//! over the whole ten-step program. Budget: 50 microseconds.
//!
//! Run: `cargo bench --bench edit_apply`. Prints one line:
//! `edit_apply_10_steps_10kb <median> us`.

use std::time::Instant;

use serde_json::json;

/// Warm-up applications before timing.
const WARMUP: u32 = 100;
/// Timed applications; the median of these is printed.
const RUNS: u32 = 501;
/// The 10 KB of the budget (bytes, not lines).
const TEXT_BYTES: usize = 10 * 1024;

fn median(samples: &mut [u64]) -> f64 {
    samples.sort_unstable();
    let n = samples.len();
    if n % 2 == 1 {
        samples[n / 2] as f64
    } else {
        (samples[n / 2 - 1] + samples[n / 2]) as f64 / 2.0
    }
}

/// Deterministic Rust-like text of at least `TEXT_BYTES` bytes.
fn text() -> String {
    let mut out = String::with_capacity(TEXT_BYTES + 256);
    let mut line = 0;
    while out.len() < TEXT_BYTES {
        match line % 8 {
            0 => out.push_str(&format!("fn handler_{line}(value: u64) -> u64 {{\n")),
            1 => out.push_str(&format!(
                "    let offset_{line} = value.wrapping_add({line});\n"
            )),
            2 => out.push_str("    // a comment the program can anchor on\n"),
            3 => out.push_str(&format!("    let scaled = offset_{line} * 3 + {line};\n")),
            4 => out.push_str("    if scaled == 0 {\n        return 0;\n    }\n"),
            5 => out.push_str(&format!("    stage(scaled, {line})\n")),
            6 => out.push_str("}\n"),
            _ => out.push_str(&format!(
                "// padding line {line} to reach the budget size\n"
            )),
        }
        line += 1;
    }
    out
}

/// The ten steps; every step must apply to [`text`].
fn program() -> Vec<serde_json::Value> {
    vec![
        // a plain index replacement over the first comment
        json!({"op": "replace_block", "args": [2, 3, ["    // a rewritten comment\n"]]}),
        // the anchored form: old lines carried, position may float
        json!({"op": "replace_block", "args": [8, 9,
            ["    if scaled == 0 {\n", "        return 1;\n", "    }\n"],
            ["    if scaled == 0 {\n", "        return 0;\n", "    }\n"]]}),
        json!({"op": "add_line", "args": [0, "// inserted at the top\n"]}),
        json!({"op": "remove_line", "args": [1]}),
        json!({"op": "rename_id", "args": ["handler_", "process_"]}),
        json!({"op": "swap_ids", "args": ["offset", "scaled"]}),
        json!({"op": "insert_import", "args": ["use std::collections::HashMap;\n"]}),
        json!({"op": "wrap_block", "args": [12, 13, "fn wrapped() {\n", "}\n"]}),
        json!({"op": "dedup_lines"}),
        json!({"op": "normalize_fmt"}),
    ]
}

fn main() {
    let text = text();
    assert!(
        text.len() >= TEXT_BYTES,
        "the text reaches the 10 KB budget"
    );
    let program = program();
    assert_eq!(program.len(), 10, "the budget is one ten-step program");

    // the whole program must apply before anything is timed; name the
    // step that does not, so the fixture stays fixable
    let mut current = text.clone();
    for (index, step) in program.iter().enumerate() {
        let out = brain_rt::apply::apply_program(&current, std::slice::from_ref(step))
            .unwrap_or_else(|error| panic!("step {index} ({step}) does not apply: {error}"));
        current = out.new_text;
    }
    assert!(current != text);

    for _ in 0..WARMUP {
        let _ = brain_rt::apply::apply_program(&text, &program).expect("ten steps apply");
    }
    let mut samples = Vec::with_capacity(RUNS as usize);
    for _ in 0..RUNS {
        let started = Instant::now();
        let out = brain_rt::apply::apply_program(&text, &program);
        let elapsed = started.elapsed();
        assert!(out.is_ok());
        samples.push(elapsed.as_nanos() as u64);
    }

    println!(
        "edit_apply_10_steps_10kb {} us",
        median(&mut samples) / 1000.0
    );
}
