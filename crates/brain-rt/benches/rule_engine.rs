//! Budget of design section 9, property 1: one rule of the rule engine.
//!
//! An engine with one domain (`kv`, no regex work) and one rule scans one
//! payload; the printed number is the median nanoseconds of a whole
//! `Engine::scan` call (compilation excluded, sorting included — that is
//! what a scan costs the caller). Budget: 1 microsecond.
//!
//! Run: `cargo bench --bench rule_engine`. Prints one line:
//! `rule_engine_scan <median> ns`.

use std::time::Instant;

use serde_json::json;

/// Warm-up scans before timing.
const WARMUP: u32 = 200;
/// Timed scans; the median of these is printed.
const RUNS: u32 = 501;

fn median_us(samples: &mut [u64]) -> f64 {
    samples.sort_unstable();
    let n = samples.len();
    if n % 2 == 1 {
        samples[n / 2] as f64
    } else {
        (samples[n / 2 - 1] + samples[n / 2]) as f64 / 2.0
    }
}

fn main() {
    let rules = json!({
        "name": "bench",
        "rules": [
            {
                "name": "value-too-big",
                "domain": "kv",
                "priority": 50,
                "when": {"prop": "value", "op": "gt", "value": 5},
                "then": {"decision": "flag", "labels": ["big"], "severity": "low"}
            }
        ]
    });
    let payload = json!({"kv": {"value": 10}});
    let state = json!({});

    let mut engine = brain_rt::core::Engine::new();
    engine
        .register_domain("kv", "kv", &json!({}))
        .expect("kv domain");
    engine.register_pack(&rules).expect("one rule");

    // compilation and cache warming are outside the measured call
    for _ in 0..WARMUP {
        let out = engine.scan(&payload, &state);
        assert_eq!(out.decision, "flag", "the one rule must match");
    }

    let mut samples = Vec::with_capacity(RUNS as usize);
    for _ in 0..RUNS {
        let started = Instant::now();
        let out = engine.scan(&payload, &state);
        let elapsed = started.elapsed();
        assert_eq!(out.decision, "flag");
        samples.push(elapsed.as_nanos() as u64);
    }

    println!("rule_engine_scan {} ns", median_us(&mut samples));
}
