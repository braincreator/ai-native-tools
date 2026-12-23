//! The budget gate: measured numbers against committed budgets, with the
//! load rule that keeps the verdicts honest.
//!
//! Design spec section 9: a budget regression fails the run — but only on a
//! machine quiet enough to trust the measurement. The gate reads the
//! one-minute load average when it starts; when load > cores (or the load
//! cannot be read), every verdict is still computed and reported, nothing
//! fails, and the report says the numbers must be repeated on a quiet
//! machine.
//!
//! Budgets live in the committed results files under `benches/results/<tool>/`
//! (the `budget-…` contender row records them, as the brain-rt files do).
//! For every measured metric the budget and the recorded value come from the
//! newest file that states it: newest is the file's `date` field, ties broken
//! by file name descending. A metric with no committed budget is reported as
//! not enforced; it never fails the run.

use std::fs;
use std::io;
use std::path::Path;

use agent_contract::benchmark::{BenchmarkRun, Role};
use agent_contract::error::{ContractError, Location};

use crate::load;
use crate::manifest::{Artifact, BudgetReport, BudgetsReport, LoadInfo, StepReport, Verdict};
use crate::stage::{StageCtx, StepDesc, run_command};

/// The noise band: a measured value up to 15 % above the budget is noise,
/// not a regression.
pub const NOISE: f64 = 1.15;

/// One benchmark line of a tool, mapped to the metric name the results file
/// spells (`rule_engine_scan` is printed, `rule_engine_scan_median` is
/// recorded) and the unit both use.
struct LineMap {
    line: &'static str,
    metric: &'static str,
    unit: &'static str,
}

/// One command of a gate entry.
struct Command {
    name: &'static str,
    program: &'static str,
    args: &'static [&'static str],
}

/// One tool whose benchmarks the gate measures.
struct Entry {
    /// The tool's directory under `benches/results/`.
    tool: &'static str,
    commands: &'static [Command],
    lines: &'static [LineMap],
}

const REEL: Entry = Entry {
    tool: "reel",
    commands: &[Command {
        name: "bench-reel",
        program: "cargo",
        args: &["bench", "-p", "reel-core", "--bench", "frame"],
    }],
    lines: &[
        LineMap {
            line: "raster_1080p_ms",
            metric: "raster_1080p_ms",
            unit: "ms",
        },
        LineMap {
            line: "png_1080p_ms",
            metric: "png_1080p_ms",
            unit: "ms",
        },
        LineMap {
            line: "font_load_ms",
            metric: "font_load_ms",
            unit: "ms",
        },
    ],
};

const BRAIN_RT: Entry = Entry {
    tool: "brain-rt",
    // The bench binaries of the three budget benches, then the release
    // binary the cold-start script times. Sequential: cargo locks the build
    // directory.
    commands: &[
        Command {
            name: "bench-brain-rt",
            program: "cargo",
            args: &[
                "bench",
                "-p",
                "brain-rt",
                "--bench",
                "rule_engine",
                "--bench",
                "graph_query",
                "--bench",
                "edit_apply",
            ],
        },
        Command {
            name: "release-brain-rt",
            program: "cargo",
            args: &["build", "--release", "-p", "brain-rt"],
        },
        Command {
            name: "cold-start-brain-rt",
            program: "sh",
            args: &["crates/brain-rt/benches/cold_start.sh"],
        },
    ],
    lines: &[
        LineMap {
            line: "rule_engine_scan",
            metric: "rule_engine_scan_median",
            unit: "ns",
        },
        LineMap {
            line: "graph_query_10k",
            metric: "graph_query_10k_median",
            unit: "us",
        },
        LineMap {
            line: "edit_apply_10_steps_10kb",
            metric: "edit_apply_10_steps_10kb_median",
            unit: "us",
        },
        LineMap {
            line: "cold_start",
            metric: "cold_start_median",
            unit: "ms",
        },
    ],
};

/// The tools the gate measures. Adding a tool is one entry here.
const ENTRIES: &[Entry] = &[REEL, BRAIN_RT];

/// The verdict for one measured metric, against its budget and the tool's
/// own newest recorded value. Pure, so the rules are testable without a
/// machine.
pub fn verdict(measured: f64, budget: f64, recorded: Option<f64>) -> Verdict {
    if measured <= budget * NOISE {
        return Verdict::Within;
    }
    match recorded {
        Some(rec) if rec > budget => {
            if measured <= rec * NOISE {
                Verdict::AlreadyOutside
            } else {
                Verdict::WorseMiss
            }
        }
        _ => Verdict::Regression,
    }
}

/// One parsed `name value [unit]` line, the shape every bench in this
/// repository prints.
fn parse_bench_lines(text: &str) -> Vec<(String, f64, Option<String>)> {
    let mut parsed = Vec::new();
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else { continue };
        let Some(Ok(value)) = tokens.next().map(|t| t.parse::<f64>()) else {
            continue;
        };
        let unit = tokens.next().map(|t| t.to_string());
        parsed.push((name.to_string(), value, unit));
    }
    parsed
}

/// One committed results file, parsed.
struct ResultsFile {
    name: String,
    run: BenchmarkRun,
}

/// Every parseable results file of a tool, newest first: by the file's
/// `date` field, ties by file name descending. A file that does not parse is
/// reported as an error and dropped; a directory that does not exist simply
/// yields none.
fn load_results(root: &Path, tool: &str, errors: &mut Vec<ContractError>) -> Vec<ResultsFile> {
    let dir = root.join("benches").join("results").join(tool);
    let Ok(read) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        match BenchmarkRun::parse(&text) {
            Ok(run) => files.push(ResultsFile { name, run }),
            Err(list) => errors.push(
                ContractError::new(
                    "INPUT_BENCH_PARSE",
                    format!(
                        "the results file {name}.json of {tool} does not parse: {}",
                        list.0[0].message
                    ),
                    "regenerate the file with the benchmark script instead of editing it by hand",
                )
                .at(Location {
                    file: format!("benches/results/{tool}/{name}.json"),
                    line: 1,
                    column: 1,
                }),
            ),
        }
    }
    files.sort_by(|a, b| (&b.run.date, &b.name).cmp(&(&a.run.date, &a.name)));
    files
}

/// The budget for a metric: from the `budget-…` contender row of the newest
/// file that states it.
fn budget_in(files: &[ResultsFile], metric: &str) -> Option<(f64, String)> {
    files.iter().find_map(|file| {
        file.run
            .results
            .iter()
            .filter(|row| row.contender.name.starts_with("budget-"))
            .find_map(|row| {
                row.measurements
                    .iter()
                    .find(|m| m.metric == metric)
                    .map(|m| (m.value, file.name.clone()))
            })
    })
}

/// The tool's own recorded value for a metric, from the newest file that has
/// it.
fn recorded_in(files: &[ResultsFile], metric: &str) -> Option<(f64, String)> {
    files.iter().find_map(|file| {
        file.run
            .results
            .iter()
            .filter(|row| row.contender.role == Role::Tool)
            .find_map(|row| {
                row.measurements
                    .iter()
                    .find(|m| m.metric == metric)
                    .map(|m| (m.value, file.name.clone()))
            })
    })
}

/// The hint when a gate program is missing from the machine.
fn missing_hint(program: &str) -> &'static str {
    if program == "cargo" {
        "install the Rust toolchain with rustup; cargo must be on PATH"
    } else {
        "run from the repository root; the gate needs a POSIX shell for the bench scripts"
    }
}

/// What one gate entry produced.
struct EntryOutcome {
    reports: Vec<BudgetReport>,
}

fn run_entry(
    ctx: &mut StageCtx,
    out_dir: &Path,
    entry: &Entry,
    steps: &mut Vec<StepReport>,
    artifacts: &mut Vec<Artifact>,
    errors: &mut Vec<ContractError>,
    notes: &mut Vec<String>,
) -> io::Result<EntryOutcome> {
    let mut stdout = String::new();
    for command in entry.commands {
        let desc = StepDesc {
            name: command.name,
            program: command.program,
            args: command.args,
            missing_hint: missing_hint(command.program),
        };
        let ran = run_command(ctx, out_dir, &desc)?;
        steps.push(ran.report);
        artifacts.push(ran.artifact);
        if let Some(error) = ran.error {
            errors.push(error);
            // The rest of this entry cannot run; the other tools still do.
            return Ok(EntryOutcome {
                reports: Vec::new(),
            });
        }
        stdout.push_str(&String::from_utf8_lossy(&ran.stdout));
    }

    // One metric, one report: a repeated line keeps its last value, and the
    // order is the sorted metric name, so the manifest is deterministic.
    let mut measured = std::collections::BTreeMap::new();
    for (name, value, unit) in parse_bench_lines(&stdout) {
        measured.insert(name, (value, unit));
    }
    let files = load_results(&ctx.root, entry.tool, errors);
    if files.is_empty() {
        notes.push(format!(
            "no committed results file for {} under benches/results/{}/: its budgets are not enforced; add one produced by the committed benchmark",
            entry.tool, entry.tool
        ));
    }

    let mut reports = Vec::new();
    for (line_name, (value, unit_token)) in &measured {
        let value = *value;
        let Some(map) = entry.lines.iter().find(|map| map.line == line_name) else {
            continue; // a line with no budget meaning (none known today)
        };
        let mut extra = String::new();
        if let Some(token) = unit_token {
            if token != map.unit {
                extra = format!(" (the bench printed unit {token})");
            }
        }
        let (budget, budget_source) = budget_in(&files, map.metric)
            .map(|(v, f)| (Some(v), Some(f)))
            .unwrap_or((None, None));
        let (recorded, recorded_source) = recorded_in(&files, map.metric)
            .map(|(v, f)| (Some(v), Some(f)))
            .unwrap_or((None, None));
        let (verdict, note) = match (budget, recorded) {
            (None, _) => (
                Verdict::NoBudget,
                format!(
                    "no committed budget for this metric in benches/results/{}/ — not enforced",
                    entry.tool
                ),
            ),
            (Some(budget), recorded) => {
                let verdict = verdict(value, budget, recorded);
                let unknown = || "?".to_string();
                let note = match (&verdict, recorded) {
                    (Verdict::Within, _) => format!(
                        "within budget {budget} {} (budget from {}){extra}",
                        map.unit,
                        budget_source.unwrap_or_else(unknown)
                    ),
                    (Verdict::AlreadyOutside, Some(rec)) => {
                        let improved = if value < rec {
                            ", improved"
                        } else {
                            ", unchanged"
                        };
                        format!(
                            "already outside: the recorded value {rec} {} from {} was already over budget {budget}, the measurement is not worse by more than 15%{improved}",
                            map.unit,
                            recorded_source.unwrap_or_else(unknown)
                        )
                    }
                    (Verdict::WorseMiss, Some(rec)) => format!(
                        "already outside and worse: {value} {} exceeds the recorded {rec} {} from {} by more than 15%",
                        map.unit,
                        map.unit,
                        recorded_source.unwrap_or_else(unknown)
                    ),
                    (Verdict::Regression, Some(rec)) => format!(
                        "above budget {budget} {} beyond the 15% noise band; the recorded {rec} {} from {} was within it",
                        map.unit,
                        map.unit,
                        recorded_source.unwrap_or_else(unknown)
                    ),
                    (Verdict::Regression, None) => format!(
                        "above budget {budget} {} beyond the 15% noise band; no recorded value to compare with",
                        map.unit
                    ),
                    (Verdict::NoBudget, _)
                    | (Verdict::AlreadyOutside, None)
                    | (Verdict::WorseMiss, None) => {
                        unreachable!(
                            "these verdicts require a budget or a recorded value that is present"
                        )
                    }
                };
                (verdict, note)
            }
        };
        reports.push(BudgetReport {
            tool: entry.tool.into(),
            metric: map.metric.into(),
            unit: map.unit.into(),
            measured: value,
            budget,
            recorded,
            verdict,
            note,
        });
    }
    reports.sort_by(|a, b| a.metric.cmp(&b.metric));
    Ok(EntryOutcome { reports })
}

/// Everything the budget gate produced.
pub struct GateOutput {
    pub steps: Vec<StepReport>,
    pub budgets: BudgetsReport,
    pub artifacts: Vec<Artifact>,
    pub errors: Vec<ContractError>,
    pub notes: Vec<String>,
}

/// What the benches produced, before the load rule is applied.
struct CollectedGate {
    steps: Vec<StepReport>,
    artifacts: Vec<Artifact>,
    /// Step failures: a bench command that cannot run or failed.
    errors: Vec<ContractError>,
    notes: Vec<String>,
    reports: Vec<BudgetReport>,
}

/// Runs the whole gate: every tool's benches, then the comparison against
/// the committed budgets, under the load rule. The one-minute load average
/// is read before the benches and again after them; the measurement is
/// trusted only when the machine was quiet at both ends, so load that rises
/// during the run can no longer fail it. A bench command that cannot run or
/// fails is a step failure like any other; a budget verdict never fails the
/// run on an untrusted machine.
pub fn run_gate(ctx: &mut StageCtx, out_dir: &Path) -> io::Result<GateOutput> {
    let before = (ctx.load_probe)(ctx.runner, &ctx.root);
    let collected = run_entries(ctx, out_dir)?;
    let after = (ctx.load_probe)(ctx.runner, &ctx.root);
    Ok(finalize_gate(collected, before, after))
}

/// The gate with both load readings given, so the trust rules are testable
/// on a machine of any busyness. `run_gate` is this plus the two probes.
pub fn run_gate_with_load(
    ctx: &mut StageCtx,
    out_dir: &Path,
    before: Option<f64>,
    after: Option<f64>,
) -> io::Result<GateOutput> {
    let collected = run_entries(ctx, out_dir)?;
    Ok(finalize_gate(collected, before, after))
}

/// Runs every tool's benches and judges their numbers against the committed
/// budgets. No load rule here: that needs both readings.
fn run_entries(ctx: &mut StageCtx, out_dir: &Path) -> io::Result<CollectedGate> {
    let mut collected = CollectedGate {
        steps: Vec::new(),
        artifacts: Vec::new(),
        errors: Vec::new(),
        notes: Vec::new(),
        reports: Vec::new(),
    };
    for entry in ENTRIES {
        let outcome = run_entry(
            ctx,
            out_dir,
            entry,
            &mut collected.steps,
            &mut collected.artifacts,
            &mut collected.errors,
            &mut collected.notes,
        )?;
        collected.reports.extend(outcome.reports);
    }
    collected
        .reports
        .sort_by(|a, b| a.tool.cmp(&b.tool).then(a.metric.cmp(&b.metric)));
    Ok(collected)
}

/// Applies the load rule to what the benches produced: the machine must have
/// been quiet at both ends — before the benches and after them — for a
/// budget verdict to fail the run.
fn finalize_gate(
    mut collected: CollectedGate,
    before: Option<f64>,
    after: Option<f64>,
) -> GateOutput {
    let cores = load::core_count();
    let trusted = load::run_is_trusted(before, after, cores);
    let notes = &mut collected.notes;
    let reports = collected.reports;

    notes.push(format!(
        "load average {} before the benches and {} after on {} cores{}",
        load::describe_reading(before),
        load::describe_reading(after),
        load::describe_cores(cores),
        if trusted {
            "; the machine was quiet at both ends, so the measurement can be trusted"
        } else {
            "; the measurement is not trusted (a trusted one needs the machine quiet before and after the benches), so it will be repeated on the next run"
        }
    ));

    let failing: Vec<&BudgetReport> = reports
        .iter()
        .filter(|report| matches!(report.verdict, Verdict::Regression | Verdict::WorseMiss))
        .collect();
    if !failing.is_empty() {
        if trusted {
            let mut message = format!("{} budget(s) exceeded:", failing.len());
            for report in &failing {
                message.push_str(&format!(
                    "\n  {} {}: measured {} {} against budget {} {}",
                    report.tool,
                    report.metric,
                    report.measured,
                    report.unit,
                    report
                        .budget
                        .expect("failing verdicts always have a budget"),
                    report.unit
                ));
            }
            collected.errors.push(ContractError::new(
                "TOOL_BUDGET_EXCEEDED",
                message,
                format!(
                    "repeat on a quiet machine (one-minute load average no higher than the core count{}) or fix the regression; budgets come from benches/results/<tool>/",
                    cores.map(|c| format!(": {c}")).unwrap_or_default()
                ),
            ));
        } else {
            notes.push(format!(
                "{} budget(s) exceeded, but the measurement is not trusted and will be repeated on the next run — a trusted one needs the machine quiet before and after the benches; nothing fails this run",
                failing.len(),
            ));
        }
    }

    GateOutput {
        steps: collected.steps,
        budgets: BudgetsReport {
            load: LoadInfo {
                before,
                after,
                cores,
                trusted,
            },
            entries: reports,
        },
        artifacts: collected.artifacts,
        errors: collected.errors,
        notes: collected.notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::support::{temp_root, write};
    use crate::manifest::LoadInfo;
    use crate::stage::Flags;

    #[test]
    fn bench_lines_parse_with_and_without_a_unit() {
        let parsed = parse_bench_lines(
            "raster_1080p_ms 3.21\nrule_engine_scan 1234 ns\nCompiling brain-rt v0.1.0\nnoise line\n",
        );
        assert_eq!(
            parsed,
            vec![
                ("raster_1080p_ms".into(), 3.21, None),
                ("rule_engine_scan".into(), 1234.0, Some("ns".into())),
            ]
        );
    }

    #[test]
    fn the_verdict_rules_match_the_spec() {
        // Within the budget plus noise.
        assert_eq!(verdict(10.0, 10.0, None), Verdict::Within);
        assert_eq!(verdict(11.4, 10.0, None), Verdict::Within);
        // Above beyond noise, recorded was within: a regression.
        assert_eq!(verdict(11.6, 10.0, None), Verdict::Regression);
        assert_eq!(verdict(11.6, 10.0, Some(8.0)), Verdict::Regression);
        // Recorded already missed: the same measurement is "already outside".
        assert_eq!(
            verdict(1500.0, 1000.0, Some(1500.0)),
            Verdict::AlreadyOutside
        );
        assert_eq!(
            verdict(1650.0, 1000.0, Some(1500.0)),
            Verdict::AlreadyOutside
        );
        // Recorded missed and the measurement got worse by more than 15 %.
        assert_eq!(verdict(1800.0, 1000.0, Some(1500.0)), Verdict::WorseMiss);
        // A recorded value that is itself within the budget cannot absorb a miss.
        assert_eq!(verdict(50.0, 10.0, Some(9.0)), Verdict::Regression);
    }

    /// A results file in the shape the brain-rt benchmarks commit.
    fn results_file(date: &str, tool_value: f64, budget_value: f64) -> String {
        format!(
            r#"{{"tool":"t","hardware":"h","date":"{date}","command":"c","results":[
                {{"contender":{{"name":"t","version":"1","role":"tool"}},
                  "measurements":[{{"metric":"rule_engine_scan_median","unit":"ns","value":{tool_value},"samples":2}}]}},
                {{"contender":{{"name":"budget-design-section-9","version":"1","role":"analog"}},
                  "measurements":[{{"metric":"rule_engine_scan_median","unit":"ns","value":{budget_value},"samples":1}}]}}]}}"#
        )
    }

    #[test]
    fn the_newest_file_wins_for_budget_and_recorded_values() {
        let root = temp_root("budget-newest");
        write(
            &root,
            "benches/results/t/2026-01-01-a.json",
            &results_file("2026-01-01", 1200.0, 1000.0),
        );
        write(
            &root,
            "benches/results/t/2026-02-01-b.json",
            &results_file("2026-02-01", 1400.0, 1000.0),
        );
        let mut errors = Vec::new();
        let files = load_results(&root, "t", &mut errors);
        assert!(errors.is_empty());
        // Newest first: 2026-02-01-b.
        assert_eq!(files[0].name, "2026-02-01-b");
        assert_eq!(
            budget_in(&files, "rule_engine_scan_median").unwrap().0,
            1000.0
        );
        assert_eq!(
            recorded_in(&files, "rule_engine_scan_median").unwrap(),
            (1400.0, "2026-02-01-b".to_string())
        );
    }

    #[test]
    fn a_metric_found_only_in_an_older_file_is_still_found() {
        let root = temp_root("budget-older");
        write(
            &root,
            "benches/results/t/2026-01-01-a.json",
            &results_file("2026-01-01", 1200.0, 1000.0),
        );
        let mut errors = Vec::new();
        let files = load_results(&root, "t", &mut errors);
        assert_eq!(
            budget_in(&files, "rule_engine_scan_median").unwrap().0,
            1000.0
        );
    }

    #[test]
    fn a_broken_results_file_is_an_error_and_is_dropped() {
        let root = temp_root("budget-broken");
        write(&root, "benches/results/t/2026-01-01-a.json", "{not json");
        let mut errors = Vec::new();
        let files = load_results(&root, "t", &mut errors);
        assert!(files.is_empty());
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, "INPUT_BENCH_PARSE");
    }

    #[test]
    fn a_missing_results_directory_yields_no_files() {
        let root = temp_root("budget-absent");
        let mut errors = Vec::new();
        let files = load_results(&root, "no-such-tool", &mut errors);
        assert!(files.is_empty());
        assert!(errors.is_empty());
    }

    #[test]
    fn load_info_travels_through_the_report() {
        let info = LoadInfo {
            before: Some(3.0),
            after: Some(4.0),
            cores: Some(16),
            trusted: true,
        };
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["before"], 3.0);
        assert_eq!(json["after"], 4.0);
        assert_eq!(json["trusted"], true);
    }

    #[test]
    fn the_committed_brain_rt_files_make_the_known_misses_already_outside() {
        // The real committed files are the fixture: whatever the benchmarks
        // measure on a quiet machine, the two recorded misses of brain-rt
        // (rule engine, edit application) are "already outside" and never
        // fail the run unless they get worse by more than 15 %.
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut errors = Vec::new();
        let files = load_results(&repo, "brain-rt", &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(files.len(), 4);
        // Newest first: the quiet-machine file carries the newest date.
        assert_eq!(files[0].name, "2026-12-23-apple-m4-max-low-load");

        // Rule engine: budget 1000 ns, newest recorded 2750 ns.
        let (budget, budget_source) = budget_in(&files, "rule_engine_scan_median").unwrap();
        assert_eq!(budget, 1000.0);
        assert_eq!(budget_source, "2026-12-23-apple-m4-max-low-load");
        let (recorded, _) = recorded_in(&files, "rule_engine_scan_median").unwrap();
        assert_eq!(recorded, 2750.0);
        assert_eq!(
            verdict(recorded, budget, Some(recorded)),
            Verdict::AlreadyOutside
        );

        // Edit application: budget 50 us, newest recorded 140.166 us.
        let (budget, _) = budget_in(&files, "edit_apply_10_steps_10kb_median").unwrap();
        assert_eq!(budget, 50.0);
        let (recorded, _) = recorded_in(&files, "edit_apply_10_steps_10kb_median").unwrap();
        assert_eq!(recorded, 140.166);
        assert_eq!(
            verdict(recorded, budget, Some(recorded)),
            Verdict::AlreadyOutside
        );

        // Graph query and cold start are within their budgets.
        let (budget, _) = budget_in(&files, "graph_query_10k_median").unwrap();
        let (recorded, _) = recorded_in(&files, "graph_query_10k_median").unwrap();
        assert_eq!(verdict(recorded, budget, Some(recorded)), Verdict::Within);
        let (budget, _) = budget_in(&files, "cold_start_median").unwrap();
        let (recorded, _) = recorded_in(&files, "cold_start_median").unwrap();
        assert_eq!(verdict(recorded, budget, Some(recorded)), Verdict::Within);
    }

    /// A fake repository for the whole gate: a committed brain-rt results
    /// file with budgets, and a "bench" whose stdout carries one loud and
    /// three quiet lines.
    fn gate_repo() -> std::path::PathBuf {
        let root = temp_root("gate");
        write(&root, "Cargo.toml", "[workspace]");
        write(
            &root,
            "benches/results/brain-rt/2026-12-22-machine.json",
            r#"{"tool":"brain-rt","hardware":"h","date":"2026-12-22","command":"c","results":[
                {"contender":{"name":"brain-rt","version":"1","role":"tool"},
                 "measurements":[
                    {"metric":"rule_engine_scan_median","unit":"ns","value":900.0,"samples":2},
                    {"metric":"graph_query_10k_median","unit":"us","value":1.0,"samples":2},
                    {"metric":"edit_apply_10_steps_10kb_median","unit":"us","value":180.0,"samples":2},
                    {"metric":"cold_start_median","unit":"ms","value":3.2,"samples":2}]},
                {"contender":{"name":"budget-design-section-9","version":"1","role":"analog"},
                 "measurements":[
                    {"metric":"rule_engine_scan_median","unit":"ns","value":1000.0,"samples":1},
                    {"metric":"graph_query_10k_median","unit":"us","value":50.0,"samples":1},
                    {"metric":"edit_apply_10_steps_10kb_median","unit":"us","value":50.0,"samples":1},
                    {"metric":"cold_start_median","unit":"ms","value":20.0,"samples":1}]}]}"#,
        );
        root
    }

    fn gate_ctx<'a>(root: &Path, runner: &'a mut crate::stage::fake::FakeRunner) -> StageCtx<'a> {
        StageCtx {
            root: root.to_path_buf(),
            run_id: "gate1".into(),
            runner,
            flags: Flags::default(),
            load_probe: load::one_minute_load,
        }
    }

    const BENCH_STDOUT: &str = "rule_engine_scan 1400 ns\ngraph_query_10k 1.0 us\nedit_apply_10_steps_10kb 180 us\ncold_start 3.1 ms\n";

    #[test]
    fn a_regression_on_a_quiet_machine_fails_the_gate() {
        let root = gate_repo();
        let mut runner =
            crate::stage::fake::FakeRunner::new(crate::runner::Outcome::ok(BENCH_STDOUT));
        let mut ctx = gate_ctx(&root, &mut runner);
        let out = run_gate_with_load(&mut ctx, &root.join("out"), Some(1.0), Some(1.0)).unwrap();
        assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
        assert_eq!(out.errors[0].code, "TOOL_BUDGET_EXCEEDED");
        assert!(
            out.errors[0].message.contains("rule_engine_scan_median"),
            "{}",
            out.errors[0].message
        );
        assert!(out.errors[0].hint.contains("quiet machine"));
        let entries = &out.budgets.entries;
        let rule = entries
            .iter()
            .find(|entry| entry.metric == "rule_engine_scan_median")
            .unwrap();
        assert_eq!(rule.verdict, Verdict::Regression);
        assert_eq!(rule.measured, 1400.0);
        assert_eq!(rule.budget, Some(1000.0));
        assert_eq!(rule.recorded, Some(900.0));
        let edit = entries
            .iter()
            .find(|entry| entry.metric == "edit_apply_10_steps_10kb_median")
            .unwrap();
        // The recorded 180 us was already over the 50 us budget; the same
        // measurement again is "already outside", not a regression.
        assert_eq!(edit.verdict, Verdict::AlreadyOutside);
        // The step reports: three commands of the brain-rt entry, one of reel.
        assert_eq!(out.steps.len(), 4);
    }

    #[test]
    fn an_overloaded_machine_reports_but_does_not_fail() {
        let root = gate_repo();
        let mut runner =
            crate::stage::fake::FakeRunner::new(crate::runner::Outcome::ok(BENCH_STDOUT));
        let mut ctx = gate_ctx(&root, &mut runner);
        let out = run_gate_with_load(
            &mut ctx,
            &root.join("out"),
            Some(1_000_000.0),
            Some(1_000_000.0),
        )
        .unwrap();
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(!out.budgets.load.trusted);
        assert!(
            out.notes.iter().any(|note| note.contains("not trusted")),
            "{:?}",
            out.notes
        );
        assert!(
            out.notes
                .iter()
                .any(|note| note.contains("will be repeated on the next run")),
            "{:?}",
            out.notes
        );
        assert!(
            out.notes
                .iter()
                .any(|note| note.contains("nothing fails this run")),
            "{:?}",
            out.notes
        );
        // The verdict is still computed and reported, for the record.
        let rule = out
            .budgets
            .entries
            .iter()
            .find(|entry| entry.metric == "rule_engine_scan_median")
            .unwrap();
        assert_eq!(rule.verdict, Verdict::Regression);
    }

    #[test]
    fn the_load_rule_needs_quiet_before_and_after() {
        // One loud reading — before or after the benches — is enough to
        // distrust the measurement, and only quiet-then-quiet may fail.
        let cases = [
            (Some(1.0), Some(1.0), true),
            (Some(1.0), Some(1_000.0), false),
            (Some(1_000.0), Some(1.0), false),
            (Some(1_000.0), Some(1_000.0), false),
            // An unreadable reading is not proof of quiet either.
            (Some(1.0), None, false),
            (None, Some(1.0), false),
        ];
        for (before, after, trusted) in cases {
            let root = gate_repo();
            let mut runner =
                crate::stage::fake::FakeRunner::new(crate::runner::Outcome::ok(BENCH_STDOUT));
            let mut ctx = gate_ctx(&root, &mut runner);
            let out = run_gate_with_load(&mut ctx, &root.join("out"), before, after).unwrap();
            assert_eq!(
                out.budgets.load.trusted, trusted,
                "before {before:?}, after {after:?}"
            );
            assert_eq!(
                !out.errors.is_empty(),
                trusted,
                "before {before:?}, after {after:?}: the regression fails only on a trusted machine"
            );
            // The note names both readings, in order.
            let note = out
                .notes
                .iter()
                .find(|note| note.contains("before the benches and"))
                .expect("the load note names both readings");
            let expected_before = load::describe_reading(before);
            let expected_after = load::describe_reading(after);
            assert!(
                note.contains(&format!(
                    "load average {expected_before} before the benches and {expected_after} after"
                )),
                "{note}"
            );
            // An untrusted measurement says it will be measured again.
            assert_eq!(
                note.contains("will be repeated on the next run"),
                !trusted,
                "{note}"
            );
        }
    }

    #[test]
    fn a_tool_without_committed_results_is_reported_not_enforced() {
        let root = gate_repo();
        let mut runner =
            crate::stage::fake::FakeRunner::new(crate::runner::Outcome::ok(BENCH_STDOUT));
        let mut ctx = gate_ctx(&root, &mut runner);
        let out = run_gate_with_load(&mut ctx, &root.join("out"), Some(1.0), Some(1.0)).unwrap();
        assert!(
            out.notes
                .iter()
                .any(|note| note.contains("no committed results file for reel")),
            "{:?}",
            out.notes
        );
        // No bench line maps to reel's metrics in this synthetic repo, so
        // reel contributes no verdicts; brain-rt's are all present.
        assert!(
            !out.budgets.entries.iter().any(|entry| entry.tool == "reel"),
            "{:?}",
            out.budgets.entries
        );
        assert_eq!(out.budgets.entries.len(), 4);
    }
}
