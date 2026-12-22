//! Budget of design section 9, property 2: one query over a graph of
//! 10,000 nodes.
//!
//! The graph is synthetic and deterministic: ten modules of a thousand
//! symbols each, chained inside every module and linked between neighbor
//! modules. `WarpSearch::load` happens once at setup; the printed number
//! is the median microseconds of one `WarpSearch::query` (a substring
//! needle, BFS depth 2, budget 10 — the `search` command's defaults).
//! Budget: 50 microseconds.
//!
//! Run: `cargo bench --bench graph_query`. Prints one line:
//! `graph_query_10k <median> us`.

use std::time::Instant;

use serde_json::json;

/// The graph size of the budget.
const NODES: usize = 10_000;
/// Warm-up queries before timing.
const WARMUP: u32 = 50;
/// Timed queries; the median of these is printed.
const RUNS: u32 = 501;

fn median(samples: &mut [u64]) -> f64 {
    samples.sort_unstable();
    let n = samples.len();
    if n % 2 == 1 {
        samples[n / 2] as f64
    } else {
        (samples[n / 2 - 1] + samples[n / 2]) as f64 / 2.0
    }
}

/// A deterministic node-link graph of `NODES` symbols in fifty modules.
fn graph_json() -> String {
    let mut nodes = Vec::with_capacity(NODES);
    let mut links = Vec::with_capacity(NODES);
    for i in 0..NODES {
        let module = i / 200;
        nodes.push(json!({
            "id": format!("sym_{i}"),
            "label": format!("symbol_{i} fn_{i} mod_{module}"),
            "source_file": format!("src/mod_{module}.rs"),
            "community": module,
        }));
        // a chain over all nodes: every node links to its predecessor
        if i > 0 {
            links.push(json!({"source": format!("sym_{}", i - 1), "target": format!("sym_{i}")}));
        }
    }
    json!({
        "directed": false,
        "multigraph": false,
        "nodes": nodes,
        "links": links,
    })
    .to_string()
}

fn main() {
    let json = graph_json();
    let mut search = brain_rt::warpsearch::WarpSearch::load(&json).expect("synthetic graph loads");
    let (nodes, _) = search.stats();
    assert_eq!(nodes, NODES, "the graph has the budget's node count");

    let needle = "symbol_5000";
    // the needle must hit before timing: an empty answer measures nothing
    assert!(
        !search.query(needle, 2, 10).is_empty(),
        "{needle} must match the synthetic graph"
    );

    for _ in 0..WARMUP {
        let _ = search.query(needle, 2, 10);
    }
    let mut samples = Vec::with_capacity(RUNS as usize);
    for _ in 0..RUNS {
        let started = Instant::now();
        let hits = search.query(needle, 2, 10);
        let elapsed = started.elapsed();
        assert!(!hits.is_empty());
        samples.push(elapsed.as_nanos() as u64);
    }

    println!("graph_query_10k {} us", median(&mut samples) / 1000.0);
}
