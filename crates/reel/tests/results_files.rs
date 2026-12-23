//! The committed results files of reel (`benches/results/reel/`), kept to
//! the shared shape and judged against the budgets of the design
//! (docs/superpowers/specs/2026-12-21-reel-design.md, section 8) — the same
//! place the brain-rt crate keeps its gate, `cargo test --workspace`.
//!
//! Two rules, both failing the run:
//!
//! - Every committed file parses and validates against the
//!   `agent_contract::BenchmarkRun` shape, as the brain-rt files do.
//! - Every budget the design states holds in the newest committed file —
//!   unless the miss is recorded below as a known miss, at the exact value
//!   the file records, the way brain-rt keeps its edit-apply miss: the
//!   budget stands, the honest number stays committed, and the miss is
//!   named here and in the README instead of the gate passing silently.
//!   A new miss fails with its numbers; a worse miss fails; and a miss that
//!   a re-measurement fixed fails too, until this list, the file and the
//!   README's table are updated together.

use std::path::{Path, PathBuf};

use agent_contract::{BenchmarkRun, Measurement, Role};

/// The budgets of design section 8, as `(metric, budget)` — the metric name
/// the results file spells and the milliseconds the design states. A metric
/// a bench reports but the design never budgeted is not a budget: it stays
/// out of this table and out of enforcement (see
/// [`a_measured_metric_without_a_budget_stays_unenforced`]).
const BUDGETS: &[(&str, f64)] = &[
    // "Raster of one 1080p frame (background, 5 layers, 2 text lines)": 10 ms.
    ("raster_1080p_ms", 10.0),
    // "PNG encode of one 1080p frame": 50 ms.
    ("png_1080p_ms", 50.0),
    // "`validate` on a 30-scene timeline": 50 ms.
    ("validate_30_scenes_ms", 50.0),
    // "`frame --scale 0.25` end to end, including process start": 80 ms.
    ("frame_scaled_e2e_ms", 80.0),
    // "Cold start of `reel validate`": 20 ms.
    ("cold_start_validate_ms", 20.0),
];

/// Misses already accepted: `(metric, recorded value)` — the value the
/// newest committed results file states for the tool. While a metric is
/// listed here it must measure above its budget at exactly this value;
/// anything else — fixed, worse, or moved — fails this test, and the fix is
/// to re-measure at low load, commit the new file and update this list and
/// the README's table with it, never to move the budget.
const KNOWN_MISSES: &[(&str, f64)] = &[];

fn results_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benches/results/reel")
}

/// Every committed results file, parsed, newest first: by the file's `date`
/// field, ties by file name descending. The newest one states the current
/// numbers; an older file stays committed as the record of the day it
/// measured.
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

/// The newest file whose tool row carries every metric in `metrics`.
///
/// The analog-comparison files (2026-12-23-*-reel-vs-remotion-*.json, the
/// measurement of design section 10 item 8) record reel against Remotion;
/// their tool row has none of the budget benches' metrics, and the budget
/// gate must not ask them for numbers they never measured. Enforcement
/// stays against the newest file that actually reports the budget benches.
fn newest_file_with(metrics: &[&str]) -> Option<(String, BenchmarkRun)> {
    files_newest_first().into_iter().find(|(_, run)| {
        metrics
            .iter()
            .all(|needed| tool_measurements(run).iter().any(|m| &m.metric == needed))
    })
}

/// The measurements of the file's one tool row.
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

#[test]
fn every_results_file_validates() {
    for (name, run) in files_newest_first() {
        run.validate()
            .unwrap_or_else(|error| panic!("{name}.json: {error}"));
    }
}

#[test]
fn the_budgets_of_the_design_hold() {
    let metric_names: Vec<&str> = BUDGETS.iter().map(|(metric, _)| *metric).collect();
    let (newest, run) = newest_file_with(&metric_names)
        .expect("no committed results file carries the budget metrics; run the budget benches and commit the file");
    let measurements = tool_measurements(&run);
    for (metric, budget) in BUDGETS {
        let measured = measurements
            .iter()
            .find(|m| m.metric == *metric)
            .unwrap_or_else(|| panic!("the budget {metric} has no committed measurement in {newest}.json; run the benches and commit the file"));
        assert_eq!(
            measured.unit, "ms",
            "the budget {metric} is stated in milliseconds; {newest}.json measures it in {}",
            measured.unit
        );
        if measured.value <= *budget {
            assert!(
                !KNOWN_MISSES.iter().any(|(m, _)| m == metric),
                "{metric} now measures {} ms, inside its budget of {budget} ms: update KNOWN_MISSES in this test and the README's table, then keep the budget as it is",
                measured.value
            );
        } else {
            let recorded = KNOWN_MISSES.iter().find(|(m, _)| m == metric)
                .unwrap_or_else(|| panic!(
                    "{metric} measures {} ms in {newest}.json, over its budget of {budget} ms: either fix the code or record the miss in KNOWN_MISSES in this test and in the README's table — do not move the budget and do not let the gate pass silently",
                    measured.value
                ));
            assert_eq!(
                recorded.1, measured.value,
                "the recorded miss of {metric} is {} ms, but {newest}.json measures {} ms: re-measure at low load, commit the file, and update KNOWN_MISSES and the README's table",
                recorded.1, measured.value
            );
        }
    }
}

#[test]
fn a_measured_metric_without_a_budget_stays_unenforced() {
    // The frame bench also reports the cold cost of building the font
    // system. The design states no budget for it, so none is enforced —
    // this test pins that claim against the day someone adds a number to
    // BUDGETS without a design section saying so. Like the budget test it
    // reads the newest file that carries the metrics it is about, not the
    // newest file of any kind (an analog-comparison file has no
    // font_load_ms row and must not be asked for one).
    let (_, run) = newest_file_with(&["font_load_ms"]).expect(
        "no committed results file measures font_load_ms; run the frame bench and commit the file",
    );
    let measurements = tool_measurements(&run);
    let font_load = measurements
        .iter()
        .find(|m| m.metric == "font_load_ms")
        .expect("the frame bench measures font_load_ms; the results file must record it");
    assert_eq!(font_load.unit, "ms");
    assert!(
        !BUDGETS.iter().any(|(metric, _)| *metric == "font_load_ms"),
        "font_load_ms is in BUDGETS, but the design states no budget for it; name the section that states one or take it out"
    );
}

#[test]
fn the_budget_gate_never_picks_an_analog_comparison_file() {
    // The analog-comparison files of the Remotion measurement (the plan
    // docs/superpowers/plans/2026-12-23-reel-vs-remotion.md) sit beside the
    // budget files in the same directory and may sort newer by name. The
    // gate must skip them and enforce against the newest file that reports
    // the budget benches — this test fails if the selection above ever
    // lands on a comparison file or on a file missing a budget metric.
    let metric_names: Vec<&str> = BUDGETS.iter().map(|(metric, _)| *metric).collect();
    let (newest, run) = newest_file_with(&metric_names).expect(
        "no committed results file carries the budget metrics; run the budget benches and commit the file",
    );
    assert!(
        !newest.contains("reel-vs-remotion"),
        "the budget gate picked {newest}.json, an analog-comparison file: enforcement belongs to the budget benches' file, not to a comparison"
    );
    let measurements = tool_measurements(&run);
    for (metric, _) in BUDGETS {
        assert!(
            measurements.iter().any(|m| &m.metric == metric),
            "the gate's file {newest}.json does not measure {metric}"
        );
    }
}
