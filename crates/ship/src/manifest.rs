//! The artifact manifest: one JSON file per stage, in `agent-contract`'s
//! envelope shape, plus what the CLI envelope carries for a whole run.

use std::fs;
use std::io;
use std::path::Path;

use agent_contract::envelope::Envelope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One content-addressed artifact. `name` is the artifact's name inside its
/// stage (for example `logs/fmt.log`); `path` is its location relative to the
/// repository root; `sha256` and `size` identify its bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Artifact {
    pub name: String,
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

/// One command a stage ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StepReport {
    pub name: String,
    /// The program and its arguments, joined with spaces.
    pub command: String,
    pub ok: bool,
    /// The exit code, `None` when the program could not be spawned.
    pub exit: Option<i32>,
    /// The captured log, relative to the stage's output directory.
    pub log: Option<String>,
    pub duration_ms: f64,
}

/// What the budget gate concluded about one measured metric.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Measured within the budget plus the 15 % noise band.
    Within,
    /// Above the budget beyond noise, and the recorded value was within it:
    /// a new regression.
    Regression,
    /// The newest results file already recorded a value above the budget, and
    /// the measurement did not get worse by more than 15 %.
    AlreadyOutside,
    /// The newest results file already recorded a miss, and the measurement
    /// got worse by more than 15 %.
    WorseMiss,
    /// No committed results file states a budget for the metric.
    NoBudget,
}

/// One measured benchmark line, judged against the committed budgets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BudgetReport {
    pub tool: String,
    /// The metric name as the results file spells it.
    pub metric: String,
    pub unit: String,
    pub measured: f64,
    /// The budget from the newest committed results file, when one states it.
    pub budget: Option<f64>,
    /// The tool's own recorded value from the newest results file that has it.
    pub recorded: Option<f64>,
    pub verdict: Verdict,
    /// One short sentence with what the numbers mean here.
    pub note: String,
}

/// The machine's load, reported with every budget measurement. The average
/// is read before the benches and again after them, because load that rises
/// during a run distorts the numbers just as much as load that was there
/// before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LoadInfo {
    /// The one-minute load average before the benches, when it could be read.
    pub before: Option<f64>,
    /// The one-minute load average after the benches, when it could be read.
    pub after: Option<f64>,
    /// The number of cores work can run on.
    pub cores: Option<u64>,
    /// False when either reading is above the core count (or could not be
    /// read): the measurements are not trustworthy, nothing may fail, and
    /// the run must be repeated on a quiet machine.
    pub trusted: bool,
}

/// The budget gate's whole report for one run of the check stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BudgetsReport {
    pub load: LoadInfo,
    /// Sorted by tool, then metric.
    pub entries: Vec<BudgetReport>,
}

impl BudgetsReport {
    /// The metrics whose verdict fails the run on a trusted machine.
    pub fn failing(&self) -> Vec<&BudgetReport> {
        self.entries
            .iter()
            .filter(|e| matches!(e.verdict, Verdict::Regression | Verdict::WorseMiss))
            .collect()
    }
}

/// The result payload of one stage manifest.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StageResult {
    pub stage: String,
    /// The hash that names this stage's cache directory.
    pub input_hash: String,
    pub steps: Vec<StepReport>,
    /// Present only when the budget gate ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budgets: Option<BudgetsReport>,
    /// Warnings that do not fail the stage: a skipped WASM build, a declared
    /// binary the default build does not produce, an untrusted load.
    #[serde(default)]
    pub notes: Vec<String>,
    pub artifacts: Vec<Artifact>,
}

/// The stage manifest: one file under `.ship/cache/<stage>/<input hash>/`.
pub type StageManifest = Envelope<StageResult>;

/// True when a manifest on disk can stand in for a run of the stage: it
/// parses and reports success. A failed manifest is never reused.
pub fn read_complete(path: &Path) -> Option<StageManifest> {
    let text = fs::read_to_string(path).ok()?;
    let manifest: StageManifest = serde_json::from_str(&text).ok()?;
    (manifest.ok && manifest.result.is_some()).then_some(manifest)
}

/// Writes a stage manifest as one line of JSON.
pub fn write_stage_manifest(path: &Path, manifest: &StageManifest) -> io::Result<()> {
    fs::create_dir_all(path.parent().expect("manifest path has a parent"))?;
    fs::write(path, manifest.to_json()?)
}

/// One stage of a run, as the CLI envelope reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StageRun {
    pub stage: String,
    pub ok: bool,
    /// True when the stage was resumed from its cache and not recomputed.
    pub cached: bool,
    pub duration_ms: f64,
    /// The stage's cache directory, relative to the repository root.
    pub dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budgets: Option<BudgetsReport>,
    /// The stage's warnings (an untrusted load, a skipped WASM build, a tool
    /// with no committed budgets), so the CLI can say what the manifest says.
    #[serde(default)]
    pub notes: Vec<String>,
}

/// The payload of the CLI envelope for `ship check` and `ship build`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RunResult {
    /// The short commit hash the run is named after.
    pub run_id: String,
    /// In the order the stages ran.
    pub stages: Vec<StageRun>,
    /// Every artifact of every stage, sorted by name.
    pub artifacts: Vec<Artifact>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::support::temp_root;
    use agent_contract::envelope::SCHEMA_VERSION;

    fn sample() -> StageManifest {
        Envelope::success(
            StageResult {
                stage: "check".into(),
                input_hash: "abc".into(),
                steps: vec![StepReport {
                    name: "fmt".into(),
                    command: "cargo fmt --all --check".into(),
                    ok: true,
                    exit: Some(0),
                    log: Some("logs/fmt.log".into()),
                    duration_ms: 900.0,
                }],
                budgets: None,
                notes: Vec::new(),
                artifacts: vec![Artifact {
                    name: "logs/fmt.log".into(),
                    path: ".ship/cache/check/abc/logs/fmt.log".into(),
                    sha256: "def".into(),
                    size: 3,
                }],
            },
            900.5,
        )
    }

    #[test]
    fn a_manifest_is_one_envelope_line() {
        let json = sample().to_json().unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["schema_version"], SCHEMA_VERSION);
        assert_eq!(value["result"]["stage"], "check");
        assert_eq!(value["result"]["steps"][0]["name"], "fmt");
        assert_eq!(value["result"]["artifacts"][0]["sha256"], "def");
        assert!(!json.contains('\n'));
    }

    #[test]
    fn a_complete_manifest_round_trips_through_disk() {
        let dir = temp_root("manifest-round");
        let path = dir.join("nested").join("manifest.json");
        let manifest = sample();
        write_stage_manifest(&path, &manifest).unwrap();
        assert_eq!(read_complete(&path), Some(manifest));
    }

    #[test]
    fn a_failed_manifest_is_not_complete() {
        let dir = temp_root("manifest-failed");
        let path = dir.join("manifest.json");
        let failed = Envelope::<StageResult>::failure(
            vec![agent_contract::ContractError::new(
                "TOOL_STEP_FAILED",
                "x",
                "y",
            )],
            1.0,
        );
        write_stage_manifest(&path, &failed).unwrap();
        assert_eq!(read_complete(&path), None);
    }

    #[test]
    fn a_missing_or_broken_manifest_is_not_complete() {
        let dir = temp_root("manifest-broken");
        assert_eq!(read_complete(&dir.join("absent.json")), None);
        let path = dir.join("broken.json");
        fs::write(&path, "{not json").unwrap();
        assert_eq!(read_complete(&path), None);
    }

    #[test]
    fn budgets_report_lists_its_failures() {
        let report = BudgetsReport {
            load: LoadInfo {
                before: Some(2.0),
                after: Some(2.5),
                cores: Some(16),
                trusted: true,
            },
            entries: vec![
                BudgetReport {
                    tool: "reel".into(),
                    metric: "raster_1080p_ms".into(),
                    unit: "ms".into(),
                    measured: 40.0,
                    budget: Some(10.0),
                    recorded: None,
                    verdict: Verdict::Regression,
                    note: String::new(),
                },
                BudgetReport {
                    tool: "brain-rt".into(),
                    metric: "rule_engine_scan_median".into(),
                    unit: "ns".into(),
                    measured: 1500.0,
                    budget: Some(1000.0),
                    recorded: Some(1500.0),
                    verdict: Verdict::AlreadyOutside,
                    note: String::new(),
                },
            ],
        };
        let failing = report.failing();
        assert_eq!(failing.len(), 1);
        assert_eq!(failing[0].metric, "raster_1080p_ms");
    }
}
