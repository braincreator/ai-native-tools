//! The stage abstraction and the driver that runs one stage with resume.
//!
//! A stage is a pure function from an artifact manifest to an artifact
//! manifest: same inputs, same output directory with the same logs and the
//! same manifest. The driver hashes the stage's inputs into a cache
//! directory name, reuses a complete manifest from a previous run, and
//! otherwise executes the stage and writes its manifest into the cache and
//! the per-run view under `.ship/runs/`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use agent_contract::envelope::Envelope;
use agent_contract::error::{ContractError, ErrorList};

use crate::hash::{InputRoot, collect_inputs, file_sha256, input_hash};
use crate::load::{self, LoadProbe};
use crate::manifest::{
    Artifact, RunResult, StageManifest, StageResult, StageRun, StepReport, read_complete,
    write_stage_manifest,
};
use crate::runner::Runner;
use crate::state::{ShipDirs, relative_to_root};

/// The flags that select what a stage runs. They are part of a stage's input
/// hash: `--only fmt` caches separately from a full check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flags {
    /// Run one step only.
    pub only: Option<String>,
    /// Run the budget gate after the check steps.
    pub with_benchmarks: bool,
}

impl Flags {
    /// The flags as part of the cache key: stable, sorted, readable.
    pub fn cache_key(&self, step_names: &[&str]) -> String {
        let mut names = step_names.to_vec();
        names.sort();
        format!(
            "steps={};benchmarks={}",
            names.join(","),
            self.with_benchmarks
        )
    }
}

/// One command a stage can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepDesc {
    pub name: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
    /// The hint when the program itself is missing from the machine.
    pub missing_hint: &'static str,
}

impl StepDesc {
    /// The command as one readable line, for reports and error hints.
    pub fn command_line(&self) -> String {
        let mut line = String::from(self.program);
        for arg in self.args {
            line.push(' ');
            line.push_str(arg);
        }
        line
    }
}

/// Everything a stage needs: the repository, the run, the runner, the flags.
pub struct StageCtx<'a> {
    /// The repository root; stage commands run here.
    pub root: PathBuf,
    /// The short commit hash this run is named after.
    pub run_id: String,
    pub runner: &'a mut dyn Runner,
    pub flags: Flags,
    /// How the budget gate reads the load. The real probe for a run;
    /// a fixed answer in tests, so the machine's true load never decides
    /// a test.
    pub load_probe: LoadProbe,
}

impl StageCtx<'_> {
    pub fn ship_version() -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
}

/// A stage of the pipeline: check, build, then later release, demo, video,
/// posts, gate and publish.
pub trait Stage {
    /// The stage's name, used as its cache directory.
    fn name(&self) -> &'static str;
    /// What the stage reads, for the input hash.
    fn input_roots(&self) -> &'static [InputRoot];
    /// Every step the stage can run, including virtual ones such as the
    /// budget gate; `--only` chooses among these names.
    fn declared_steps(&self) -> Vec<StepDesc>;
    /// The steps this invocation selects, in execution order.
    fn selected_steps(&self, flags: &Flags) -> Result<Vec<StepDesc>, ContractError>;
    /// Runs the selected steps, writing logs into `out_dir`. Returns the
    /// stage result and, when something failed, the errors to report. All
    /// selected steps run even after a failure, so one pass reports
    /// everything.
    fn execute(
        &self,
        ctx: &mut StageCtx,
        out_dir: &Path,
        steps: &[StepDesc],
    ) -> io::Result<(StageResult, Vec<ContractError>)>;
}

/// What one stage produced in this invocation.
#[derive(Debug)]
pub struct StageOutcome {
    /// The manifest as written to the cache (and to the run directory on
    /// success).
    pub manifest: StageManifest,
    /// The CLI's view of the stage.
    pub run: StageRun,
    /// Non-empty when the stage failed.
    pub errors: Vec<ContractError>,
}

/// Runs one stage: hash the inputs, resume from a complete manifest when one
/// exists, otherwise execute and write the manifest into the cache and the
/// run directory. A failing stage still writes its manifest; its errors come
/// back in [`StageOutcome::errors`]. `Err` is for infrastructure failures
/// only (state directory, unreadable inputs, a bad `--only` value).
pub fn run_stage(stage: &dyn Stage, ctx: &mut StageCtx) -> Result<StageOutcome, ErrorList> {
    let started = Instant::now();
    let dirs = ShipDirs::new(&ctx.root);
    dirs.ensure().map_err(|error| {
        ErrorList::one(ContractError::new(
            "TOOL_STATE",
            format!("the .ship state directory cannot be created: {error}"),
            "check that the repository root is writable",
        ))
    })?;

    let steps = stage.selected_steps(&ctx.flags).map_err(ErrorList::one)?;

    let input_files = collect_inputs(&ctx.root, stage.input_roots()).map_err(|error| {
        ErrorList::one(ContractError::new(
            "TOOL_INPUTS",
            format!("the stage inputs cannot be read: {error}"),
            "run ship from the repository root; a listed input file may be missing",
        ))
    })?;
    let names: Vec<&str> = steps.iter().map(|step| step.name).collect();
    let hash = input_hash(
        stage.name(),
        StageCtx::ship_version(),
        &ctx.flags.cache_key(&names),
        &input_files,
    );
    let out_dir = dirs.stage_dir(stage.name(), &hash);

    // Resume: a complete manifest stands in for the whole stage — except a
    // manifest whose budget measurement was not trusted. The load rule makes
    // such a measurement advisory (it exits 0 and reports everything), so
    // without this guard it would be cached as a success and replayed
    // forever. A measurement that was not trusted is never a completed
    // stage: it is stored only as the record of a run, never resumed, and
    // the next run measures again.
    let mut remeasure_note: Option<String> = None;
    if let Some(manifest) = read_complete(&out_dir.join("manifest.json")) {
        let result = manifest
            .result
            .clone()
            .expect("complete manifests hold a result");
        if result
            .budgets
            .as_ref()
            .is_some_and(|budgets| !budgets.load.trusted)
        {
            let cached_load = &result.budgets.as_ref().expect("checked above").load;
            remeasure_note = Some(format!(
                "the cached budget measurement was not trusted (its load average was {} before and {} after the benches on {} cores), so the benches are measured again now; a trusted measurement needs the machine quiet before and after",
                load::describe_reading(cached_load.before),
                load::describe_reading(cached_load.after),
                load::describe_cores(cached_load.cores)
            ));
        } else {
            copy_to_run_dir(&dirs, ctx, stage.name(), &manifest);
            let mut notes = result.notes;
            // The cached budget numbers were measured in the cached run, not
            // now; say so, with the load that run saw, so a resumed report is
            // never mistaken for a fresh measurement.
            if let Some(budgets) = &result.budgets {
                notes.push(format!(
                    "the budget numbers above come from the cached run in this directory; its load average was {} before and {} after the benches on {} cores and was trusted at the time",
                    load::describe_reading(budgets.load.before),
                    load::describe_reading(budgets.load.after),
                    load::describe_cores(budgets.load.cores)
                ));
            }
            return Ok(StageOutcome {
                manifest,
                run: StageRun {
                    stage: stage.name().into(),
                    ok: true,
                    cached: true,
                    duration_ms: started.elapsed().as_secs_f64() * 1000.0,
                    dir: dirs.stage_dir_rel(stage.name(), &hash),
                    budgets: result.budgets,
                    notes,
                },
                errors: Vec::new(),
            });
        }
    }

    let (mut result, errors) = match stage.execute(ctx, &out_dir, &steps) {
        Ok(pair) => pair,
        Err(error) => {
            return Err(ErrorList::one(ContractError::new(
                "TOOL_IO",
                format!("a file of the stage cannot be read or written: {error}"),
                "check that the repository root is writable and its files are in place",
            )));
        }
    };
    // The manifest is deterministic: same inputs, same bytes, artifacts in a
    // stable order, and the input hash that names this directory.
    result.input_hash = hash.clone();
    if let Some(note) = remeasure_note {
        result.notes.insert(0, note);
    }
    result
        .artifacts
        .sort_by(|a, b| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
    result.artifacts.dedup();
    let total_ms = started.elapsed().as_secs_f64() * 1000.0;
    let manifest = if errors.is_empty() {
        Envelope::success(result.clone(), total_ms)
    } else {
        Envelope::failure(errors.clone(), total_ms)
    };

    // The cache manifest is written even for a failed stage: a failed
    // envelope carries no result, so it records only the errors, and the
    // logs stay in `logs/` next to it (each failure's hint names its log).
    // Only a complete (ok) manifest may be resumed.
    let run_file = dirs.run_file(&ctx.run_id, stage.name());
    let written = write_stage_manifest(&out_dir.join("manifest.json"), &manifest).and_then(|()| {
        fs::create_dir_all(run_file.parent().expect("run dir has a parent"))?;
        fs::write(&run_file, manifest_line(&manifest)?)
    });
    if let Err(error) = written {
        return Err(ErrorList::one(ContractError::new(
            "TOOL_STATE",
            format!("the stage manifest cannot be written: {error}"),
            "check that the repository root is writable",
        )));
    }

    Ok(StageOutcome {
        manifest,
        run: StageRun {
            stage: stage.name().into(),
            ok: errors.is_empty(),
            cached: false,
            duration_ms: total_ms,
            dir: dirs.stage_dir_rel(stage.name(), &hash),
            budgets: result.budgets,
            notes: result.notes,
        },
        errors,
    })
}

/// Copies a stage manifest into the run directory, so every run — also one
/// that resumed everything — has its own view under `.ship/runs/`.
fn copy_to_run_dir(dirs: &ShipDirs, ctx: &StageCtx, stage_name: &str, manifest: &StageManifest) {
    let run_file = dirs.run_file(&ctx.run_id, stage_name);
    let written = fs::create_dir_all(run_file.parent().expect("run dir has a parent"))
        .and_then(|()| manifest_line(manifest))
        .and_then(|line| fs::write(&run_file, line));
    if written.is_err() {
        // The authoritative manifest is the one in the cache; a run view
        // that cannot be written loses nothing but the convenience copy.
    }
}

/// The manifest as one line of JSON, with the serialization error as an
/// io error.
fn manifest_line(manifest: &StageManifest) -> io::Result<String> {
    manifest.to_json().map_err(io::Error::from)
}

/// What one command produced: its report, its log artifact, the error when
/// it failed, and its stdout (the budget gate parses the bench lines from
/// it).
pub struct CommandRan {
    pub report: StepReport,
    pub artifact: Artifact,
    pub error: Option<ContractError>,
    pub stdout: Vec<u8>,
}

/// Runs one command of a stage: capture stdout and stderr into
/// `logs/<name>.log`, hash the log as an artifact, and decide success by the
/// exit code.
pub fn run_command(ctx: &mut StageCtx, out_dir: &Path, step: &StepDesc) -> io::Result<CommandRan> {
    let started = Instant::now();
    let outcome = ctx.runner.run(step.program, step.args, &ctx.root);

    let logs_dir = out_dir.join("logs");
    fs::create_dir_all(&logs_dir)?;
    let log_path = logs_dir.join(format!("{}.log", step.name));
    let mut log_bytes = outcome.stdout.clone();
    if !outcome.stderr.is_empty() {
        log_bytes.extend_from_slice(b"\n--- stderr ---\n");
        log_bytes.extend_from_slice(&outcome.stderr);
    }
    fs::write(&log_path, &log_bytes)?;
    let log_rel = format!("logs/{}.log", step.name);
    let artifact = Artifact {
        name: log_rel.clone(),
        path: format!("{}/{}", relative_to_root(&ctx.root, out_dir), log_rel),
        sha256: file_sha256(&log_path)?,
        size: log_bytes.len() as u64,
    };

    let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
    let report = StepReport {
        name: step.name.into(),
        command: step.command_line(),
        ok: outcome.success(),
        exit: outcome.exit,
        log: Some(log_rel),
        duration_ms,
    };

    if let Some(spawn_error) = outcome.spawn_error {
        let error = ContractError::new(
            "ENV_TOOL_MISSING",
            format!(
                "step `{}` cannot run: `{}` is not available: {spawn_error}",
                step.name, step.program
            ),
            step.missing_hint,
        );
        return Ok(CommandRan {
            report,
            artifact,
            error: Some(error),
            stdout: outcome.stdout,
        });
    }
    if !outcome.success() {
        let exit = outcome
            .exit
            .map(|code| code.to_string())
            .unwrap_or_else(|| "a signal".into());
        let text = String::from_utf8_lossy(&log_bytes);
        let tail = last_lines(&text, 40);
        let error = ContractError::new(
            "TOOL_STEP_FAILED",
            format!(
                "step `{}` ({}) failed with exit status {exit}; the last lines of its log:\n{tail}",
                step.name,
                step.command_line()
            ),
            format!(
                "run `{}` in the repository root for the full output; the full log is at {}",
                step.command_line(),
                artifact.path
            ),
        );
        return Ok(CommandRan {
            report,
            artifact,
            error: Some(error),
            stdout: outcome.stdout,
        });
    }
    Ok(CommandRan {
        report,
        artifact,
        error: None,
        stdout: outcome.stdout,
    })
}

/// The last `count` lines of a log, for a failure message that stays short.
pub fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(count);
    lines[start..].join("\n")
}

/// Collects the artifacts of a whole run: sorted by name and path,
/// deduplicated.
pub fn merge_artifacts(all: Vec<Vec<Artifact>>) -> Vec<Artifact> {
    let mut merged: Vec<Artifact> = all.into_iter().flatten().collect();
    merged.sort_by(|a, b| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
    merged.dedup();
    merged
}

/// Builds the CLI result for the stages that ran.
pub fn run_result(run_id: &str, runs: Vec<StageRun>, artifacts: Vec<Artifact>) -> RunResult {
    RunResult {
        run_id: run_id.into(),
        stages: runs,
        artifacts,
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use crate::runner::Outcome;

    /// A runner with a fixed answer per program. Tests assert on the calls
    /// that were made. `once` queues a one-shot answer that is consumed at
    /// its program's first call; `answer` holds for every call of that
    /// program.
    pub struct FakeRunner {
        pub answers: Vec<(&'static str, Outcome)>,
        pub once: Vec<(&'static str, Outcome)>,
        pub calls: Vec<(String, Vec<String>)>,
        pub fallback: Outcome,
    }

    impl FakeRunner {
        pub fn new(fallback: Outcome) -> Self {
            Self {
                answers: Vec::new(),
                once: Vec::new(),
                calls: Vec::new(),
                fallback,
            }
        }

        pub fn answer(mut self, program: &'static str, outcome: Outcome) -> Self {
            self.answers.push((program, outcome));
            self
        }

        pub fn once(mut self, program: &'static str, outcome: Outcome) -> Self {
            self.once.push((program, outcome));
            self
        }
    }

    impl Runner for FakeRunner {
        fn run(&mut self, program: &str, args: &[&str], _cwd: &Path) -> Outcome {
            self.calls
                .push((program.into(), args.iter().map(|a| a.to_string()).collect()));
            if let Some(index) = self
                .once
                .iter()
                .position(|(candidate, _)| *candidate == program)
            {
                return self.once.remove(index).1;
            }
            self.answers
                .iter()
                .find(|(candidate, _)| *candidate == program)
                .map(|(_, outcome)| outcome.clone())
                .unwrap_or_else(|| self.fallback.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeRunner;
    use super::*;
    use crate::runner::Outcome;

    #[test]
    fn a_command_line_is_readable() {
        let step = StepDesc {
            name: "clippy",
            program: "cargo",
            args: &["clippy", "--workspace", "--", "-D", "warnings"],
            missing_hint: "install Rust",
        };
        assert_eq!(
            step.command_line(),
            "cargo clippy --workspace -- -D warnings"
        );
    }

    #[test]
    fn last_lines_takes_the_tail() {
        let text = "1\n2\n3\n4\n5";
        assert_eq!(last_lines(text, 2), "4\n5");
        assert_eq!(last_lines(text, 10), text);
        assert_eq!(last_lines("", 3), "");
    }

    #[test]
    fn the_fake_runner_answers_by_program_and_records_calls() {
        let mut runner =
            FakeRunner::new(Outcome::fail(1, "", "")).answer("cargo", Outcome::ok("compiled"));
        let outcome = runner.run("cargo", &["fmt", "--check"], Path::new("/"));
        assert!(outcome.success());
        let outcome = runner.run("cargo-deny", &["check"], Path::new("/"));
        assert!(!outcome.success());
        assert_eq!(
            runner.calls,
            vec![
                (
                    "cargo".to_string(),
                    vec!["fmt".to_string(), "--check".to_string()]
                ),
                ("cargo-deny".to_string(), vec!["check".to_string()]),
            ]
        );
    }

    #[test]
    fn the_flags_cache_key_is_stable_regardless_of_step_order() {
        let flags = Flags::default();
        assert_eq!(
            flags.cache_key(&["fmt", "clippy", "test", "wasm", "deny"]),
            flags.cache_key(&["deny", "test", "wasm", "clippy", "fmt"])
        );
        let with_only = Flags {
            only: Some("fmt".into()),
            with_benchmarks: false,
        };
        // The same selected steps give the same key: what a stage runs, not
        // how it was asked, decides the cache directory.
        assert_eq!(flags.cache_key(&["fmt"]), with_only.cache_key(&["fmt"]));
        // A different step set gives a different key.
        assert_ne!(
            flags.cache_key(&["fmt", "clippy"]),
            with_only.cache_key(&["fmt"])
        );
    }

    #[test]
    fn merge_artifacts_sorts_and_dedupes() {
        let artifact = |name: &str| Artifact {
            name: name.into(),
            path: "x".into(),
            sha256: "h".into(),
            size: 1,
        };
        let merged = merge_artifacts(vec![
            vec![artifact("b"), artifact("a")],
            vec![artifact("a")],
        ]);
        assert_eq!(
            merged.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
    }
}
