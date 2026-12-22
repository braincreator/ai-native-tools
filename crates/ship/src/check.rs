//! The check stage: format, clippy, tests, the WASM check, cargo-deny, and —
//! on request — the budget gate.
//!
//! The five commands run one after another, never in parallel: cargo locks
//! the build directory, and the later steps reuse the earlier steps' builds,
//! so parallel execution would only serialize on the lock while making the
//! logs interleave. One failing step does not stop the others: one pass
//! reports everything that is wrong.

use std::io;
use std::path::Path;

use agent_contract::error::ContractError;

use crate::budget;
use crate::hash::InputRoot;
use crate::manifest::{Artifact, BudgetsReport, StageResult, StepReport};
use crate::stage::{Flags, Stage, StageCtx, StepDesc, run_command};

const FMT: StepDesc = StepDesc {
    name: "fmt",
    program: "cargo",
    args: &["fmt", "--all", "--check"],
    missing_hint: "install the Rust toolchain with rustup; cargo must be on PATH",
};

const CLIPPY: StepDesc = StepDesc {
    name: "clippy",
    program: "cargo",
    args: &[
        "clippy",
        "--workspace",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ],
    missing_hint: "install the Rust toolchain with rustup; cargo must be on PATH",
};

const TEST: StepDesc = StepDesc {
    name: "test",
    program: "cargo",
    args: &["test", "--workspace"],
    missing_hint: "install the Rust toolchain with rustup; cargo must be on PATH",
};

const WASM: StepDesc = StepDesc {
    name: "wasm",
    program: "sh",
    args: &["scripts/wasm-check.sh"],
    missing_hint: "run from the repository root; the script needs a POSIX shell",
};

const DENY: StepDesc = StepDesc {
    name: "deny",
    program: "cargo",
    args: &["deny", "check"],
    missing_hint: "install it with: cargo install cargo-deny --locked",
};

/// The budget gate as a selectable step. It is virtual: it runs several
/// commands and judges their numbers rather than one command.
const BUDGETS: StepDesc = StepDesc {
    name: "budgets",
    program: "",
    args: &[],
    missing_hint: "",
};

/// The five commands of a full check, in execution order.
const COMMANDS: [StepDesc; 5] = [FMT, CLIPPY, TEST, WASM, DENY];

pub struct CheckStage;

impl Stage for CheckStage {
    fn name(&self) -> &'static str {
        "check"
    }

    fn input_roots(&self) -> &'static [InputRoot] {
        &[
            InputRoot::Dir("crates"),
            InputRoot::Dir("benches"),
            InputRoot::Dir("scripts"),
            InputRoot::File("Cargo.toml"),
            InputRoot::File("Cargo.lock"),
            InputRoot::File("deny.toml"),
            InputRoot::File("rust-toolchain.toml"),
            // Tool configuration that shapes the checks. These may not exist
            // yet; when one is added later, the input hash changes and the
            // stage reruns instead of serving a stale cache.
            InputRoot::OptionalFile("rustfmt.toml"),
            InputRoot::OptionalFile("clippy.toml"),
            InputRoot::OptionalFile(".cargo/config.toml"),
        ]
    }

    fn declared_steps(&self) -> Vec<StepDesc> {
        let mut steps = COMMANDS.to_vec();
        steps.push(BUDGETS);
        steps
    }

    fn selected_steps(&self, flags: &Flags) -> Result<Vec<StepDesc>, ContractError> {
        match &flags.only {
            Some(name) => self
                .declared_steps()
                .into_iter()
                .find(|step| step.name == name)
                .map(|step| vec![step])
                .ok_or_else(|| unknown_step(name)),
            None => {
                let mut steps = COMMANDS.to_vec();
                if flags.with_benchmarks {
                    steps.push(BUDGETS);
                }
                Ok(steps)
            }
        }
    }

    fn execute(
        &self,
        ctx: &mut StageCtx,
        out_dir: &Path,
        steps: &[StepDesc],
    ) -> io::Result<(StageResult, Vec<ContractError>)> {
        let mut reports: Vec<StepReport> = Vec::new();
        let mut artifacts: Vec<Artifact> = Vec::new();
        let mut errors: Vec<ContractError> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut budgets: Option<BudgetsReport> = None;

        for step in steps {
            if step.name == BUDGETS.name {
                let output = budget::run_gate(ctx, out_dir)?;
                reports.extend(output.steps);
                artifacts.extend(output.artifacts);
                errors.extend(output.errors);
                notes.extend(output.notes);
                budgets = Some(output.budgets);
                continue;
            }
            if step.name == DENY.name
                && let Some((report, error)) = deny_missing(ctx)
            {
                // cargo-deny is never installed by ship; a missing tool is
                // reported, not fetched.
                reports.push(report);
                errors.push(error);
                continue;
            }
            let ran = run_command(ctx, out_dir, step)?;
            reports.push(ran.report);
            artifacts.push(ran.artifact);
            if let Some(error) = ran.error {
                errors.push(error);
            }
        }

        let result = StageResult {
            stage: self.name().into(),
            input_hash: String::new(), // the driver fills it in
            steps: reports,
            budgets,
            notes,
            artifacts,
        };
        Ok((result, errors))
    }
}

/// Probes for cargo-deny before running the deny step: `cargo deny` on a
/// machine without the tool exits with "no such command", which is an
/// environment problem, not a check failure. Returns the step report and the
/// error when the tool (or cargo itself) is missing.
fn deny_missing(ctx: &mut StageCtx) -> Option<(StepReport, ContractError)> {
    let probe = ctx.runner.run("cargo", &["deny", "--version"], &ctx.root);
    let without_log = |exit: Option<i32>| StepReport {
        name: DENY.name.into(),
        command: DENY.command_line(),
        ok: false,
        exit,
        log: None,
        duration_ms: 0.0,
    };
    if let Some(spawn_error) = probe.spawn_error {
        let error = ContractError::new(
            "ENV_TOOL_MISSING",
            format!("cargo is not available: {spawn_error}"),
            "install the Rust toolchain with rustup; cargo must be on PATH",
        );
        return Some((without_log(probe.exit), error));
    }
    if !probe.success() {
        let error = ContractError::new(
            "ENV_TOOL_MISSING",
            format!(
                "cargo-deny is not installed: `cargo deny --version` failed with exit status {}",
                probe
                    .exit
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "?".into())
            ),
            DENY.missing_hint,
        );
        return Some((without_log(probe.exit), error));
    }
    None
}

fn unknown_step(name: &str) -> ContractError {
    let names: Vec<&str> = CheckStage
        .declared_steps()
        .iter()
        .map(|step| step.name)
        .collect();
    ContractError::new(
        "INPUT_ONLY_STEP",
        format!("`{name}` is not a step of ship check"),
        format!("choose one of: {}", names.join(", ")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::support::{temp_root, write};
    use crate::manifest::read_complete;
    use crate::runner::Outcome;
    use crate::stage::fake::FakeRunner;

    fn ctx_flags<'a>(root: &Path, runner: &'a mut FakeRunner, flags: Flags) -> StageCtx<'a> {
        ctx_with_probe(root, runner, flags, crate::load::one_minute_load)
    }

    /// A context whose load probe answers a fixed reading, so a test does
    /// not depend on how busy the machine really is.
    fn ctx_with_probe<'a>(
        root: &Path,
        runner: &'a mut FakeRunner,
        flags: Flags,
        probe: crate::load::LoadProbe,
    ) -> StageCtx<'a> {
        StageCtx {
            root: root.to_path_buf(),
            run_id: "test1".into(),
            runner,
            flags,
            load_probe: probe,
        }
    }

    fn quiet_repo() -> std::path::PathBuf {
        let root = temp_root("check-stage");
        write(&root, "Cargo.toml", "[workspace]");
        write(&root, "crates/x/src/lib.rs", "pub fn f() {}");
        write(&root, "scripts/wasm-check.sh", "#!/bin/sh\n");
        write(&root, "Cargo.lock", "version = 4");
        write(&root, "deny.toml", "[advisories]");
        write(&root, "rust-toolchain.toml", "[toolchain]");
        write(&root, "benches/results/reel/keep.txt", "not a results file");
        root
    }

    #[test]
    fn a_full_check_runs_five_commands_in_order_and_succeeds() {
        let root = quiet_repo();
        let mut runner = FakeRunner::new(Outcome::ok(""));
        let mut ctx = ctx_flags(&root, &mut runner, Flags::default());
        let outcome = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert!(outcome.errors.is_empty());
        assert!(outcome.run.ok);
        assert!(!outcome.run.cached);
        let names: Vec<String> = runner.calls.iter().map(|(p, _)| p.clone()).collect();
        assert_eq!(
            names,
            ["cargo", "cargo", "cargo", "sh", "cargo", "cargo"],
            "fmt, clippy, test, wasm, then the deny probe and deny — in this order"
        );
        let args: Vec<String> = runner.calls.iter().map(|(_, a)| a.join(" ")).collect();
        assert_eq!(args[0], "fmt --all --check");
        assert_eq!(args[1], "clippy --workspace --all-targets -- -D warnings");
        assert_eq!(args[2], "test --workspace");
        assert_eq!(args[3], "scripts/wasm-check.sh");
        assert_eq!(
            args[4], "deny --version",
            "cargo-deny is probed, not assumed"
        );
        assert_eq!(args[5], "deny check");
        let result = outcome.manifest.result.unwrap();
        assert_eq!(result.steps.len(), 5);
        assert_eq!(result.artifacts.len(), 5, "one log per step");
        assert!(result.budgets.is_none());
    }

    #[test]
    fn a_failing_step_is_reported_with_its_log_tail_and_hint() {
        let root = quiet_repo();
        let mut runner = FakeRunner::new(Outcome::ok("")).once(
            "cargo",
            Outcome::fail(
                1,
                "",
                "Diff in crates/x/src/lib.rs:1\nvery long output\nline after",
            ),
        );
        let mut ctx = ctx_flags(&root, &mut runner, Flags::default());
        let outcome = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        // All five steps still ran; the fmt failure is the only error.
        assert_eq!(
            runner.calls.len(),
            6,
            "five steps plus the cargo-deny probe"
        );
        assert_eq!(outcome.errors.len(), 1);
        let error = &outcome.errors[0];
        assert_eq!(error.code, "TOOL_STEP_FAILED");
        assert!(error.message.contains("step `fmt`"), "{}", error.message);
        assert!(error.message.contains("Diff in crates/x/src/lib.rs:1"));
        assert!(error.message.contains("line after"));
        assert!(
            error.hint.contains("cargo fmt --all --check"),
            "the hint names the command: {}",
            error.hint
        );
        // The hint points at the full log, so no one searches the cache by hand.
        assert!(error.hint.contains("the full log is at"), "{}", error.hint);
        assert!(error.hint.contains("logs/fmt.log"), "{}", error.hint);
        // The failed manifest is written, and is not resumable.
        let manifest = read_complete(&root.join(outcome.run.dir).join("manifest.json"));
        assert!(manifest.is_none(), "a failed manifest is never reused");
    }

    #[test]
    fn only_fmt_runs_one_step() {
        let root = quiet_repo();
        let mut runner = FakeRunner::new(Outcome::ok(""));
        let flags = Flags {
            only: Some("fmt".into()),
            with_benchmarks: false,
        };
        let mut ctx = ctx_flags(&root, &mut runner, flags);
        let outcome = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert_eq!(runner.calls.len(), 1);
        assert_eq!(runner.calls[0].1, vec!["fmt", "--all", "--check"]);
        let result = outcome.manifest.result.unwrap();
        assert_eq!(result.steps.len(), 1);
        assert_eq!(result.steps[0].name, "fmt");
    }

    #[test]
    fn an_unknown_only_value_is_an_input_error() {
        let root = quiet_repo();
        let mut runner = FakeRunner::new(Outcome::ok(""));
        let flags = Flags {
            only: Some("lint".into()),
            with_benchmarks: false,
        };
        let mut ctx = ctx_flags(&root, &mut runner, flags);
        let error = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap_err();
        assert_eq!(error.0[0].code, "INPUT_ONLY_STEP");
        assert!(
            error.0[0]
                .hint
                .contains("fmt, clippy, test, wasm, deny, budgets")
        );
        assert!(runner.calls.is_empty());
    }

    #[test]
    fn a_missing_cargo_deny_is_an_environment_error_with_the_install_hint() {
        let root = quiet_repo();
        let mut runner = FakeRunner::new(Outcome::ok("")).once(
            "cargo",
            Outcome::fail(101, "", "error: no such command: `deny`"),
        );
        let flags = Flags {
            only: Some("deny".into()),
            with_benchmarks: false,
        };
        let mut ctx = ctx_flags(&root, &mut runner, flags);
        let outcome = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert_eq!(outcome.errors.len(), 1);
        assert_eq!(outcome.errors[0].code, "ENV_TOOL_MISSING");
        assert!(
            outcome.errors[0]
                .hint
                .contains("cargo install cargo-deny --locked"),
            "the hint carries the install command: {}",
            outcome.errors[0].hint
        );
        // Only the probe ran; the check itself was not attempted.
        assert_eq!(runner.calls.len(), 1);
        assert_eq!(runner.calls[0].1, vec!["deny", "--version"]);
        assert!(!outcome.run.ok);
        // A failed manifest carries no result: the contract keeps errors and
        // results apart. The probe's exit is on the error's message.
        assert!(outcome.manifest.result.is_none());
        assert!(outcome.errors[0].message.contains("101"));
    }

    #[test]
    fn a_missing_cargo_is_an_environment_error_with_a_rustup_hint() {
        let root = quiet_repo();
        let mut runner = FakeRunner::new(Outcome::ok("")).once("cargo", Outcome::missing("cargo"));
        let flags = Flags {
            only: Some("deny".into()),
            with_benchmarks: false,
        };
        let mut ctx = ctx_flags(&root, &mut runner, flags);
        let outcome = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert_eq!(outcome.errors.len(), 1);
        assert_eq!(outcome.errors[0].code, "ENV_TOOL_MISSING");
        assert!(outcome.errors[0].hint.contains("rustup"));
    }

    #[test]
    fn a_successful_stage_manifest_is_resumed_from_the_cache() {
        let root = quiet_repo();
        let flags = Flags {
            only: Some("fmt".into()),
            with_benchmarks: false,
        };
        let mut runner = FakeRunner::new(Outcome::ok("formatted"));
        let mut ctx = ctx_flags(&root, &mut runner, flags.clone());
        let first = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert!(!first.run.cached);
        let dir = root.join(&first.run.dir);
        assert!(dir.join("manifest.json").is_file());
        assert!(dir.join("logs/fmt.log").is_file());

        let mut runner = FakeRunner::new(Outcome::ok(""));
        let mut ctx = ctx_flags(&root, &mut runner, flags);
        let second = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert!(second.run.cached);
        assert!(runner.calls.is_empty(), "nothing is computed twice");
        // The resumed manifest is the stored one, timings excepted (the
        // contract lets only timings vary).
        let stored =
            crate::manifest::read_complete(&root.join(&second.run.dir).join("manifest.json"))
                .unwrap();
        assert_eq!(second.manifest, stored);
        // The manifest names its own cache directory.
        let hash = second.run.dir.rsplit('/').next().unwrap().to_string();
        assert_eq!(stored.result.as_ref().unwrap().input_hash, hash);
        assert_eq!(second.manifest.ok, first.manifest.ok);
        assert_eq!(second.manifest.errors, first.manifest.errors);
        assert_eq!(
            second.manifest.result.as_ref().map(|r| r
                .steps
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()),
            first.manifest.result.as_ref().map(|r| r
                .steps
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>())
        );
        assert_eq!(
            second.manifest.result.as_ref().map(|r| &r.artifacts),
            first.manifest.result.as_ref().map(|r| &r.artifacts)
        );
        // The run view was refreshed even for a cached stage.
        assert!(root.join(".ship/runs/test1/check.json").is_file());
    }

    #[test]
    fn adding_rustfmt_toml_later_reruns_the_stage() {
        let root = quiet_repo();
        let flags = Flags {
            only: Some("fmt".into()),
            with_benchmarks: false,
        };
        let mut runner = FakeRunner::new(Outcome::ok(""));
        let mut ctx = ctx_flags(&root, &mut runner, flags.clone());
        assert!(
            !crate::stage::run_stage(&CheckStage, &mut ctx)
                .unwrap()
                .run
                .cached
        );
        let mut runner = FakeRunner::new(Outcome::ok(""));
        let mut ctx = ctx_flags(&root, &mut runner, flags.clone());
        assert!(
            crate::stage::run_stage(&CheckStage, &mut ctx)
                .unwrap()
                .run
                .cached
        );
        // A tool configuration appears: the next check must not serve the
        // stale cache, because fmt and clippy would behave differently.
        write(&root, "rustfmt.toml", "hard_tabs = true");
        let mut runner = FakeRunner::new(Outcome::ok(""));
        let mut ctx = ctx_flags(&root, &mut runner, flags);
        let third = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert!(!third.run.cached, "a new rustfmt.toml must rerun the stage");
        assert!(runner.calls.len() == 1, "the fmt step ran again");
    }

    #[test]
    fn a_resumed_benchmarks_run_says_its_numbers_are_cached() {
        let root = quiet_repo();
        let flags = Flags {
            only: None,
            with_benchmarks: true,
        };
        // A quiet machine at both probes: the measurement is trusted, so it
        // is a completed stage and resumes.
        let quiet = |_runner: &mut dyn crate::runner::Runner, _cwd: &std::path::Path| Some(1.0);
        let mut runner = FakeRunner::new(Outcome::ok(""));
        let mut ctx = ctx_with_probe(&root, &mut runner, flags.clone(), quiet);
        let first = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert!(first.run.ok, "{:?}", first.errors);
        assert!(first.run.budgets.is_some());
        assert!(
            first
                .run
                .notes
                .iter()
                .all(|note| !note.contains("cached run")),
            "a fresh run does not call its own numbers cached: {:?}",
            first.run.notes
        );

        let mut runner = FakeRunner::new(Outcome::ok(""));
        let mut ctx = ctx_with_probe(&root, &mut runner, flags, quiet);
        let second = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert!(second.run.cached);
        assert!(runner.calls.is_empty(), "nothing is computed twice");
        let note = second
            .run
            .notes
            .iter()
            .find(|note| note.contains("cached run"))
            .expect("the resume note names the numbers as cached");
        assert!(
            note.contains("before and") && note.contains("after the benches"),
            "the note carries the cached run's load readings: {note}"
        );
        assert!(note.contains("trusted at the time"), "{note}");
    }

    #[test]
    fn an_untrusted_benchmarks_run_is_never_cached_as_a_result() {
        let root = quiet_repo();
        let flags = Flags {
            only: None,
            with_benchmarks: true,
        };
        let loud = |_runner: &mut dyn crate::runner::Runner, _cwd: &std::path::Path| Some(1_000.0);
        let quiet = |_runner: &mut dyn crate::runner::Runner, _cwd: &std::path::Path| Some(1.0);

        // Run 1: loud at both probes. The stage answers ok (the load rule),
        // the notes say the measurement is not trusted and will be repeated,
        // and the stored manifest records trusted: false.
        let mut runner = FakeRunner::new(Outcome::ok(""));
        let mut ctx = ctx_with_probe(&root, &mut runner, flags.clone(), loud);
        let first = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert!(first.run.ok, "the load rule still does not fail the run");
        assert!(!first.run.cached);
        assert!(!first.run.budgets.as_ref().expect("budgets").load.trusted);
        assert!(
            first
                .run
                .notes
                .iter()
                .any(|note| note.contains("will be repeated on the next run")),
            "{:?}",
            first.run.notes
        );

        // Run 2: still loud. The untrusted manifest is not resumed: the
        // benches run again.
        let mut runner = FakeRunner::new(Outcome::ok(""));
        let mut ctx = ctx_with_probe(&root, &mut runner, flags.clone(), loud);
        let second = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert!(!second.run.cached, "an untrusted run is never resumed");
        assert!(second.run.ok, "the load rule still does not fail the rerun");
        assert!(!runner.calls.is_empty(), "the stage ran its commands again");
        assert!(
            second
                .run
                .notes
                .iter()
                .any(|note| note.contains("the benches are measured again now")),
            "the re-measured run explains why: {:?}",
            second.run.notes
        );

        // Run 3: the machine is quiet now — the on-disk manifest still says
        // trusted: false, so it is measured again rather than resumed.
        let mut runner = FakeRunner::new(Outcome::ok(""));
        let mut ctx = ctx_with_probe(&root, &mut runner, flags.clone(), quiet);
        let third = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert!(!third.run.cached);
        assert!(third.run.budgets.as_ref().expect("budgets").load.trusted);
        assert!(!runner.calls.is_empty());

        // Run 4: the trusted manifest is a completed stage and resumes.
        let mut runner = FakeRunner::new(Outcome::ok(""));
        let mut ctx = ctx_with_probe(&root, &mut runner, flags, quiet);
        let fourth = crate::stage::run_stage(&CheckStage, &mut ctx).unwrap();
        assert!(fourth.run.cached);
        assert!(runner.calls.is_empty(), "nothing is computed twice");
        assert!(fourth.run.budgets.as_ref().expect("budgets").load.trusted);
    }
}
