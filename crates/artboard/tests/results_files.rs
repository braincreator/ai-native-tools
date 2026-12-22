//! The committed results files of artboard (`benches/results/artboard/`),
//! kept to the shared shape and judged against the budgets of the design
//! (docs/superpowers/specs/2026-12-22-artboard-design.md, section 10) —
//! the same gate the reel crate keeps in `crates/reel/tests/results_files.rs`
//! and brain-rt keeps in its own, run on every `cargo test --workspace`.
//!
//! Three rules, all failing the run:
//!
//! - Every committed file parses and validates against the
//!   `agent_contract::BenchmarkRun` shape, as the reel and brain-rt files
//!   do. The directory holds two kinds of files: the budgets file (the
//!   tool row carries the five budget metrics) and the comparison files
//!   (artboard against one analog each — satori, resvg, Typst — on the
//!   metrics that comparison shares).
//! - Every budget the design states holds in the newest budgets file —
//!   unless the miss is recorded below as a known miss, at the exact value
//!   the file states, the way brain-rt keeps its edit-apply miss and reel
//!   would keep one: the budget stands, the honest number stays
//!   committed, and the miss is named here and in the README instead of
//!   the gate passing silently. A new miss fails with its numbers; a
//!   worse miss fails; and a miss that a re-measurement fixed fails too,
//!   until this list, the file and the README's table are updated
//!   together. The design names the one structural fix, for the overlap
//!   check: a sort by x and a sweep instead of the quadratic scan —
//!   never a weaker rule, never a moved budget.
//! - The 200-item design the budgets name is what it says: the committed
//!   fixture carries exactly 200 items and lints clean, checked here
//!   through the CLI binary itself, so the number every measurement names
//!   cannot drift.

use std::path::{Path, PathBuf};

use agent_contract::{BenchmarkRun, Measurement, Role};

/// The budgets of design section 10, as `(metric, unit, budget)` — the
/// metric name the results file spells, the unit it must spell it in, and
/// the number the design states. A metric a results file reports but the
/// design never budgeted is not a budget: it stays out of this table and
/// out of enforcement.
const BUDGETS: &[(&str, &str, f64)] = &[
    // "Cold start of `artboard lint` on the small fixture": 20 ms.
    ("cold_start_lint_ms", "ms", 20.0),
    // "`artboard lint` on the 200-item design": 150 ms.
    ("lint_200_items_ms", "ms", 150.0),
    // "`artboard svg` on the 200-item design": 150 ms.
    ("svg_200_items_ms", "ms", 150.0),
    // "`artboard png --scale 0.25` on the 200-item design, end to end":
    // 120 ms.
    ("png_scaled_e2e_ms", "ms", 120.0),
    // "`tools/list` JSON of the MCP server": under 6,000 characters.
    ("tools_list_chars", "chars", 6000.0),
];

/// Misses already accepted: `(metric, recorded value)` — the value the
/// newest committed budgets file states for the tool. While a metric is
/// listed here it must measure above its budget at exactly this value;
/// anything else — fixed, worse, or moved — fails this test, and the fix
/// is to re-measure at low load, commit the new file and update this list
/// and the README's table with it, never to move the budget.
const KNOWN_MISSES: &[(&str, f64)] = &[];

fn results_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benches/results/artboard")
}

/// Every committed results file, parsed, newest first: by the file's
/// `date` field, ties by file name descending. The newest one states the
/// current numbers; an older file stays committed as the record of the
/// day it measured.
fn files_newest_first() -> Vec<(String, BenchmarkRun)> {
    let dir = results_dir();
    let mut files: Vec<(String, BenchmarkRun)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(|path| {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_owned();
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
            let run = BenchmarkRun::parse(&text)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            (name, run)
        })
        .collect();
    assert!(
        !files.is_empty(),
        "no results files under {}; the budgets are numbers, and numbers must be committed",
        dir.display()
    );
    files.sort_by(|(a, a_run), (b, b_run)| (&b_run.date, b).cmp(&(&a_run.date, a)));
    files
}

/// The measurements of a file's one tool row.
fn tool_measurements(run: &BenchmarkRun) -> &[Measurement] {
    let rows: Vec<&agent_contract::ContenderResults> = run
        .results
        .iter()
        .filter(|row| row.contender.role == Role::Tool)
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "a results file has exactly one tool row; BenchmarkRun::validate keeps that rule"
    );
    rows[0].measurements.as_slice()
}

/// The newest committed file whose tool row carries every budget metric —
/// the budgets file, as distinct from the comparison files, which share
/// the directory and their own metrics.
fn newest_budgets_file() -> (String, BenchmarkRun) {
    let files = files_newest_first();
    let budget_metrics: Vec<&str> = BUDGETS.iter().map(|(metric, _, _)| *metric).collect();
    files
        .into_iter()
        .find(|(_, run)| {
            let metrics: Vec<&str> = tool_measurements(run)
                .iter()
                .map(|m| m.metric.as_str())
                .collect();
            budget_metrics.iter().all(|metric| metrics.contains(metric))
        })
        .expect(
            "no results file under benches/results/artboard/ carries the five budget metrics \
             of design section 10; run the benches at low load and commit the budgets file",
        )
}

#[test]
fn every_results_file_validates() {
    for (name, run) in files_newest_first() {
        run.validate()
            .unwrap_or_else(|error| panic!("{name}.json: {error}"));
    }
}

#[test]
fn the_budgets_of_the_design_hold() {
    let (newest, run) = newest_budgets_file();
    let measurements = tool_measurements(&run);
    for (metric, unit, budget) in BUDGETS {
        let measured = measurements
            .iter()
            .find(|m| m.metric == *metric)
            .unwrap_or_else(|| panic!("the budget {metric} has no committed measurement in {newest}.json; run the benches and commit the file"));
        assert_eq!(
            measured.unit, *unit,
            "the budget {metric} is stated in {unit}; {newest}.json measures it in {}",
            measured.unit
        );
        if measured.value <= *budget {
            assert!(
                !KNOWN_MISSES.iter().any(|(m, _)| m == metric),
                "{metric} now measures {} {}, inside its budget of {budget}: update KNOWN_MISSES in this test and the README's table, then keep the budget as it is",
                measured.value,
                unit
            );
        } else {
            let recorded = KNOWN_MISSES.iter().find(|(m, _)| m == metric)
                .unwrap_or_else(|| panic!(
                    "{metric} measures {} {} in {newest}.json, over its budget of {budget}: either fix the code — for lint, the design names a sort by x and a sweep in the overlap check — or record the miss in KNOWN_MISSES in this test and in the README's table; do not move the budget and do not let the gate pass silently",
                    measured.value, unit
                ));
            assert_eq!(
                recorded.1, measured.value,
                "the recorded miss of {metric} is {}, but {newest}.json measures {}: re-measure at low load, commit the file, and update KNOWN_MISSES and the README's table",
                recorded.1, measured.value
            );
        }
    }
}

#[test]
fn the_comparison_files_compare_against_this_tool() {
    // Every non-budget file in the directory is a comparison: its analog
    // rows must carry the same metrics the tool row carries (the shared
    // shape enforces that), and each must name its version — a comparison
    // against an unnamed build is not a comparison. The design's table
    // also names the analogs; a new file for a new analog is welcome, an
    // analog without a stated version is not.
    let budget_metrics: Vec<&str> = BUDGETS.iter().map(|(metric, _, _)| *metric).collect();
    for (name, run) in files_newest_first() {
        let metrics: Vec<&str> = tool_measurements(&run)
            .iter()
            .map(|m| m.metric.as_str())
            .collect();
        if budget_metrics.iter().all(|metric| metrics.contains(metric)) {
            continue;
        }
        for row in &run.results {
            assert!(
                !row.contender.version.trim().is_empty(),
                "{name}.json: contender {} states no version",
                row.contender.name
            );
        }
    }
}

#[test]
fn the_200_item_fixture_is_what_the_budgets_name() {
    // The budget rows all measure `cards-200.toml`; this keeps the name
    // honest — exactly 200 items, and clean, through the CLI binary the
    // benches drive (`inspect --json` counts the items, `lint` says ok).
    let bin = env!("CARGO_BIN_EXE_artboard");
    let fixture = format!(
        "{}/tests/fixtures/designs/cards-200.toml",
        env!("CARGO_MANIFEST_DIR")
    );

    let inspect = std::process::Command::new(bin)
        .args(["inspect", &fixture, "--json"])
        .output()
        .expect("the CLI runs");
    assert!(inspect.status.success(), "inspect fails: {fixture}");
    let envelope: serde_json::Value =
        serde_json::from_slice(&inspect.stdout).expect("inspect prints one envelope");
    let items: usize = envelope["result"]["frames"]
        .as_array()
        .expect("inspect reports frames")
        .iter()
        .map(|frame| frame["items"].as_array().map_or(0, Vec::len))
        .sum();
    assert_eq!(
        items, 200,
        "cards-200.toml is not a 200-item design; the budgets name 200 items and the fixture must be that design"
    );

    let lint = std::process::Command::new(bin)
        .args(["lint", &fixture])
        .output()
        .expect("the CLI runs");
    assert!(
        lint.status.success(),
        "cards-200.toml does not lint clean: {}",
        String::from_utf8_lossy(&lint.stdout)
    );
}
