//! Measures `apply` on real edits: replays the diffbench corpus (fifty
//! old/new file pairs from this repository's history) clean, shifted and
//! CRLF, with plain and anchored programs; prints applied/exact rates and
//! ms per program. Needs no feature — `apply` is always built.
//! Run: cargo run --release -p brain-rt --example edit-bench [-- corpus.json]

use brain_rt::apply::apply_program;
use serde_json::Value;
use std::time::Instant;

fn crlf(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for line in s.split_inclusive('\n') {
        let bare = line.strip_suffix('\n').unwrap_or(line);
        let bare = bare.strip_suffix('\r').unwrap_or(bare);
        out.push_str(bare);
        out.push_str("\r\n");
    }
    out
}

fn prepended(s: &str, n: usize) -> String {
    let mut out = String::new();
    for k in 0..n {
        out.push_str(&format!("// сдвиг {k}\n"));
    }
    out.push_str(s);
    out
}

struct Sc {
    name: &'static str,
    applied: u32,
    bit_exact: u32,
    total: u32,
    ms: f64,
}

impl Sc {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            applied: 0,
            bit_exact: 0,
            total: 0,
            ms: 0.0,
        }
    }
    fn run(&mut self, text: &str, program: &[Value], expected: &str, n_ops: usize) {
        self.total += 1;
        let t0 = Instant::now();
        let res = apply_program(text, program);
        self.ms += t0.elapsed().as_secs_f64() * 1000.0;
        let _ = n_ops;
        if let Ok(out) = res {
            self.applied += 1;
            if out.new_text == expected {
                self.bit_exact += 1;
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "fixtures/diffbench/corpus.json".into());
    let raw = std::fs::read_to_string(&path)?;
    let doc: Value = serde_json::from_str(&raw)?;
    let cases = doc["cases"].as_array().ok_or("cases: ожидается массив")?;

    let mut scs = [
        Sc::new("clean_plain"),
        Sc::new("clean_anchored"),
        Sc::new("shifted_plain"),
        Sc::new("shifted_anchored"),
        Sc::new("crlf_plain"),
        Sc::new("crlf_anchored"),
    ];
    let mut total_ops = 0usize;
    let mut total_chars = 0usize;

    let mut double_apply_refused = 0u32;
    let mut empty_anchor_ok = 0u32;

    for c in cases {
        let old = c["old"].as_str().ok_or("case.old не строка")?;
        let new = c["new"].as_str().ok_or("case.new не строка")?;
        let plain: Vec<Value> = c["plain"].as_array().ok_or("case.plain не массив")?.clone();
        let anchored: Vec<Value> = c["anchored"]
            .as_array()
            .ok_or("case.anchored не массив")?
            .clone();
        total_ops += plain.len();
        total_chars += old.len();

        scs[0].run(old, &plain, new, plain.len());
        scs[1].run(old, &anchored, new, anchored.len());

        let shifted_old = prepended(old, 7);
        let shifted_new = prepended(new, 7);
        scs[2].run(&shifted_old, &plain, &shifted_new, plain.len());
        scs[3].run(&shifted_old, &anchored, &shifted_new, anchored.len());

        let (old_crlf, new_crlf) = (crlf(old), crlf(new));
        scs[4].run(&old_crlf, &plain, &new_crlf, plain.len());
        scs[5].run(&old_crlf, &anchored, &new_crlf, anchored.len());

        // КРАЙ: повторное применение той же anchored-программы обязано
        // отказаться (якоря уже нет в файле) — защита от двойного патча
        if let Ok(first) = apply_program(old, &anchored)
            && apply_program(&first.new_text, &anchored).is_err()
        {
            double_apply_refused += 1;
        }

        // КРАЙ: пустой якорь — обычная вставка по индексу
        let ins = serde_json::json!({"op": "replace_block",
            "args": [0, 0, ["// вставка\n"], []]});
        if apply_program(old, &[ins]).is_ok() {
            empty_anchor_ok += 1;
        }
    }

    let mut out = serde_json::json!({
        "front": "fastapply real-diff bench",
        "date": "2026-12-02",
        "cases": cases.len(),
        "programs_total_ops": total_ops,
        "corpus_chars": total_chars,
        "scenarios": {},
    });
    for s in &scs {
        let ms_per_op = if s.applied > 0 {
            s.ms / s.total as f64
        } else {
            0.0
        };
        out["scenarios"][s.name] = serde_json::json!({
            "applied": s.applied, "of": s.total,
            "bit_exact": s.bit_exact,
            "accuracy": format!("{:.3}", s.bit_exact as f64 / s.total as f64),
            "ms_per_case": format!("{:.3}", ms_per_op),
        });
    }
    out["edge_cases"] = serde_json::json!({
        "double_apply_anchored_refused": double_apply_refused,
        "of": cases.len(),
        "empty_anchor_plain_insert_ok": empty_anchor_ok,
    });
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}
