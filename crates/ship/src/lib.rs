//! `ship` runs the release pipeline as a graph of stages: check, build,
//! release, demo, video, posts, gate, publish. Each stage is a pure function
//! from an artifact manifest to an artifact manifest; artifacts are
//! content-addressed (SHA-256 of their bytes), so a run resumes from any
//! stage and nothing is computed twice.
//!
//! This track implements **check** and **build**. The later stages answer
//! `TOOL_NOT_IMPLEMENTED` and are designed in
//! docs/superpowers/plans/2026-12-22-ship.md.
//!
//! ship follows `agent-contract` like every tool in this workspace: with
//! `--json`, stdout is exactly one envelope; exit codes are 0 ok, 1 wrong
//! input, 2 tool failure, 3 environment. Its state lives in `.ship/` at the
//! repository root — git-ignored, never a tracked file, never git's index.

pub mod budget;
pub mod build;
pub mod check;
pub mod hash;
pub mod load;
pub mod manifest;
pub mod runner;
pub mod stage;
pub mod state;

use std::path::Path;

use agent_contract::error::{ContractError, ContractResult, ErrorList};

use crate::manifest::RunResult;
use crate::runner::{RealRunner, Runner};
use crate::stage::{Flags, Stage, StageCtx, merge_artifacts, run_result};

/// The stages of the whole design. This track implements the first two.
pub const PIPELINE_STAGES: [&str; 8] = [
    "check", "build", "release", "demo", "video", "posts", "gate", "publish",
];

/// The stages a command can run today.
pub const IMPLEMENTED: [&str; 2] = ["check", "build"];

/// Whether a command name names a stage of the pipeline.
pub fn is_pipeline_stage(name: &str) -> bool {
    PIPELINE_STAGES.contains(&name)
}

/// The error a not-yet-implemented stage answers with.
pub fn not_implemented(stage: &str) -> ErrorList {
    ErrorList::one(ContractError::new(
        "TOOL_NOT_IMPLEMENTED",
        format!("stage `{stage}` is not implemented in this stage of ship"),
        "this track implements `check` and `build`; the design of the later stages is in docs/superpowers/plans/2026-12-22-ship.md",
    ))
}

/// The run id: the short commit hash of the repository a run happens in,
/// learned read-only from git. Outside a repository, a run is still `nogit`.
fn short_commit(runner: &mut dyn Runner, root: &Path) -> String {
    let outcome = runner.run("git", &["rev-parse", "--short", "HEAD"], root);
    if outcome.success() {
        String::from_utf8_lossy(&outcome.stdout).trim().to_string()
    } else {
        "nogit".to_string()
    }
}

/// Runs one stage as a command: discovers the repository, names the run,
/// executes the stage with resume, and returns what the CLI envelope
/// carries. `Err` carries the stage's errors, already reduced to a list.
pub fn run_stage_command(
    stage: &dyn Stage,
    root: &Path,
    flags: Flags,
    runner: &mut dyn Runner,
) -> ContractResult<RunResult> {
    let run_id = short_commit(runner, root);
    let mut ctx = StageCtx {
        root: root.to_path_buf(),
        run_id: run_id.clone(),
        runner,
        flags,
        load_probe: load::one_minute_load,
    };
    let outcome = stage::run_stage(stage, &mut ctx)?;
    if !outcome.errors.is_empty() {
        return Err(ErrorList(outcome.errors));
    }
    let artifacts = outcome
        .manifest
        .result
        .map(|result| result.artifacts)
        .unwrap_or_default();
    Ok(run_result(
        &run_id,
        vec![outcome.run],
        merge_artifacts(vec![artifacts]),
    ))
}

/// The command the library exposes to the binary: one of the implemented
/// stages, or a stub that answers `TOOL_NOT_IMPLEMENTED`. A stub answers the
/// same way from any directory; a real stage needs the repository.
pub fn run_command_named(name: &str, flags: Flags) -> ContractResult<RunResult> {
    if !is_pipeline_stage(name) {
        return Err(ErrorList::one(unknown_command(name)));
    }
    if !IMPLEMENTED.contains(&name) {
        return Err(not_implemented(name));
    }
    let Some(root) = state::find_repo_root(&std::env::current_dir().unwrap_or_default()) else {
        return Err(ErrorList::one(ContractError::new(
            "ENV_NO_WORKSPACE",
            "no Cargo workspace above the current directory",
            "run ship from a directory inside the repository",
        )));
    };
    let mut runner = RealRunner;
    match name {
        "check" => run_stage_command(&check::CheckStage, &root, flags, &mut runner),
        "build" => run_stage_command(&build::BuildStage, &root, Flags::default(), &mut runner),
        other => Err(not_implemented(other)),
    }
}

fn unknown_command(name: &str) -> ContractError {
    ContractError::new(
        "INPUT_USAGE",
        format!("`{name}` is not a command of ship"),
        format!("choose one of: {}", PIPELINE_STAGES.join(", ")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::support::temp_root;
    use crate::runner::Outcome;
    use crate::stage::fake::FakeRunner;

    #[test]
    fn the_run_id_is_the_short_commit_or_nogit() {
        let root = temp_root("run-id");
        let mut runner =
            FakeRunner::new(Outcome::fail(128, "", "")).answer("git", Outcome::ok("1a2b3c4\n"));
        assert_eq!(short_commit(&mut runner, &root), "1a2b3c4");
        let mut runner = FakeRunner::new(Outcome::fail(128, "", "fatal: not a git repository"));
        assert_eq!(short_commit(&mut runner, &root), "nogit");
    }

    #[test]
    fn stub_stages_answer_not_implemented() {
        let errors = not_implemented("video");
        assert_eq!(errors.0[0].code, "TOOL_NOT_IMPLEMENTED");
        assert!(errors.0[0].message.contains("video"));
        assert!(errors.0[0].exit().code() == 2);
        assert!(is_pipeline_stage("video"));
        assert!(!is_pipeline_stage("fly"));
    }
}
