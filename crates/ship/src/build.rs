//! The build stage: release binaries of the workspace tools, content-addressed.
//!
//! One cargo command builds the three tools, then ship reads the crate
//! manifests for their declared binaries and records every one that exists
//! in `target/release/` with its SHA-256 and size. When the WASM target is
//! installed, reel-core is also built for the browser; the `.wasm` cdylib
//! and the hosted demo belong to the later `demo` stage, so the artifact
//! recorded here is the library the demo will be built from.

use std::fs;
use std::io;
use std::path::Path;

use agent_contract::error::ContractError;

use crate::hash::{InputRoot, file_sha256};
use crate::manifest::{Artifact, StageResult};
use crate::stage::{Flags, Stage, StageCtx, StepDesc, run_command};

/// The packages `ship build` produces.
const PACKAGES: [&str; 3] = ["agent-contract", "reel", "brain-rt"];

const RELEASE: StepDesc = StepDesc {
    name: "release",
    program: "cargo",
    args: &[
        "build",
        "--release",
        "-p",
        "agent-contract",
        "-p",
        "reel",
        "-p",
        "brain-rt",
    ],
    missing_hint: "install the Rust toolchain with rustup; cargo must be on PATH",
};

const WASM: StepDesc = StepDesc {
    name: "wasm",
    program: "cargo",
    args: &[
        "build",
        "--release",
        "-p",
        "reel-core",
        "--target",
        "wasm32-unknown-unknown",
    ],
    missing_hint: "install the Rust toolchain with rustup; cargo must be on PATH",
};

/// The target the browser demo needs.
const WASM_TARGET: &str = "wasm32-unknown-unknown";

/// The library the WASM build produces for reel-core (an rlib; the cdylib
/// `.wasm` arrives with the demo stage).
const WASM_ARTIFACT: &str = "target/wasm32-unknown-unknown/release/libreel_core.rlib";

pub struct BuildStage;

impl Stage for BuildStage {
    fn name(&self) -> &'static str {
        "build"
    }

    fn input_roots(&self) -> &'static [InputRoot] {
        &[
            InputRoot::Dir("crates"),
            InputRoot::File("Cargo.toml"),
            InputRoot::File("Cargo.lock"),
            InputRoot::File("rust-toolchain.toml"),
            // Cargo's configuration shapes the build (target flags, env, the
            // target dir). It may not exist yet; when it appears later, the
            // input hash changes and the stage reruns.
            InputRoot::OptionalFile(".cargo/config.toml"),
        ]
    }

    fn declared_steps(&self) -> Vec<StepDesc> {
        vec![RELEASE, WASM]
    }

    fn selected_steps(&self, _flags: &Flags) -> Result<Vec<StepDesc>, ContractError> {
        // The WASM step is conditional, not flag-driven; execute decides.
        Ok(vec![RELEASE, WASM])
    }

    fn execute(
        &self,
        ctx: &mut StageCtx,
        out_dir: &Path,
        steps: &[StepDesc],
    ) -> io::Result<(StageResult, Vec<ContractError>)> {
        let mut reports = Vec::new();
        let mut artifacts = Vec::new();
        let mut errors = Vec::new();
        let mut notes = Vec::new();

        for step in steps {
            if step.name == WASM.name && !wasm_target_installed(ctx, &mut notes)? {
                notes.push(format!(
                    "{WASM_TARGET} is not installed: the WASM build is skipped; add the target with `rustup target add {WASM_TARGET}`"
                ));
                continue;
            }
            let ran = run_command(ctx, out_dir, step)?;
            reports.push(ran.report);
            artifacts.push(ran.artifact);
            if let Some(error) = ran.error {
                errors.push(error);
            }
        }

        if reports
            .iter()
            .any(|report| report.name == RELEASE.name && report.ok)
        {
            for package in PACKAGES {
                for bin in declared_bins(&ctx.root.join("crates").join(package), package) {
                    let path = ctx.root.join("target/release").join(&bin);
                    if path.is_file() {
                        let bytes = fs::read(&path)?;
                        artifacts.push(Artifact {
                            name: bin.clone(),
                            path: format!("target/release/{bin}"),
                            sha256: file_sha256(&path)?,
                            size: bytes.len() as u64,
                        });
                    } else {
                        notes.push(format!(
                            "`{bin}` is declared by `{package}` but is not in target/release/: the default build does not produce it (its required features are not enabled)"
                        ));
                    }
                }
            }
        }

        let wasm_rlib = ctx.root.join(WASM_ARTIFACT);
        if wasm_rlib.is_file() {
            let bytes = fs::read(&wasm_rlib)?;
            artifacts.push(Artifact {
                name: "reel-core-wasm".into(),
                path: WASM_ARTIFACT.into(),
                sha256: file_sha256(&wasm_rlib)?,
                size: bytes.len() as u64,
            });
        }

        let result = StageResult {
            stage: self.name().into(),
            input_hash: String::new(), // the driver fills it in
            steps: reports,
            budgets: None,
            notes,
            artifacts,
        };
        Ok((result, errors))
    }
}

/// Whether the WASM target is installed, learned from `rustup target list
/// --installed`. An unreadable answer is a note, not an error: the build
/// itself stays honest about what it produced.
fn wasm_target_installed(ctx: &mut StageCtx, notes: &mut Vec<String>) -> io::Result<bool> {
    let probe = ctx
        .runner
        .run("rustup", &["target", "list", "--installed"], &ctx.root);
    if let Some(spawn_error) = probe.spawn_error {
        notes.push(format!(
            "rustup cannot be run ({spawn_error}): cannot tell whether {WASM_TARGET} is installed, so the WASM build is skipped"
        ));
        return Ok(false);
    }
    if !probe.success() {
        notes.push(format!(
            "`rustup target list --installed` failed: cannot tell whether {WASM_TARGET} is installed, so the WASM build is skipped"
        ));
        return Ok(false);
    }
    let installed = String::from_utf8_lossy(&probe.stdout);
    Ok(installed.lines().any(|line| line.trim() == WASM_TARGET))
}

/// The binaries a crate declares: `[[bin]]` names, plus `src/main.rs` (the
/// package's own binary) and the stems of `src/bin/*.rs`. Sorted, deduped.
fn declared_bins(crate_dir: &Path, package: &str) -> Vec<String> {
    let mut bins: Vec<String> = Vec::new();
    if let Ok(text) = fs::read_to_string(crate_dir.join("Cargo.toml")) {
        if let Ok(table) = text.parse::<toml::Table>() {
            if let Some(list) = table.get("bin").and_then(|bin| bin.as_array()) {
                for entry in list {
                    if let Some(name) = entry.get("name").and_then(|name| name.as_str()) {
                        bins.push(name.to_string());
                    }
                }
            }
        }
    }
    if bins.is_empty() && crate_dir.join("src/main.rs").is_file() {
        bins.push(package.to_string());
    }
    if let Ok(entries) = fs::read_dir(crate_dir.join("src/bin")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    bins.push(stem.to_string());
                }
            }
        }
    }
    bins.sort();
    bins.dedup();
    bins
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::support::{temp_root, write};
    use crate::runner::Outcome;
    use crate::stage::fake::FakeRunner;

    fn ctx_flags<'a>(root: &Path, runner: &'a mut FakeRunner) -> StageCtx<'a> {
        StageCtx {
            root: root.to_path_buf(),
            run_id: "test1".into(),
            runner,
            flags: Flags::default(),
            load_probe: crate::load::one_minute_load,
        }
    }

    /// A fake repository with the three crates and fake "binaries" that the
    /// runner pretends the release build produced.
    fn build_repo() -> std::path::PathBuf {
        let root = temp_root("build-stage");
        write(&root, "Cargo.toml", "[workspace]");
        write(&root, "Cargo.lock", "version = 4");
        write(&root, "rust-toolchain.toml", "[toolchain]");
        write(&root, "crates/agent-contract/src/main.rs", "fn main() {}");
        write(&root, "crates/reel/src/main.rs", "fn main() {}");
        // brain-rt declares two bins and one of them needs a feature.
        write(
            &root,
            "crates/brain-rt/Cargo.toml",
            "[[bin]]\nname = \"brain-rt\"\n\n[[bin]]\nname = \"brain-rt-serve\"\nrequired-features = [\"daemon\"]\n",
        );
        write(&root, "crates/brain-rt/src/main.rs", "fn main() {}");
        write(&root, "crates/reel-core/src/lib.rs", "//! core");
        // What a release build leaves behind: two of the three bins, no
        // brain-rt-serve (its feature is off).
        write(&root, "target/release/agent-contract", "AC-BYTES");
        write(&root, "target/release/reel", "REEL-BYTES");
        write(&root, "target/release/brain-rt", "BR-BYTES");
        root
    }

    #[test]
    fn the_build_records_every_produced_binary_with_its_hash() {
        let root = build_repo();
        let mut runner = FakeRunner::new(Outcome::ok(""))
            .answer("rustup", Outcome::ok("aarch64-apple-darwin\n"));
        let mut ctx = ctx_flags(&root, &mut runner);
        let outcome = crate::stage::run_stage(&BuildStage, &mut ctx).unwrap();
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        let result = outcome.manifest.result.unwrap();
        let binaries: Vec<(&str, u64)> = result
            .artifacts
            .iter()
            .filter(|artifact| artifact.path.starts_with("target/release/"))
            .map(|artifact| (artifact.name.as_str(), artifact.size))
            .collect();
        assert_eq!(
            binaries,
            [("agent-contract", 8), ("brain-rt", 8), ("reel", 10),]
        );
        let brain = result
            .artifacts
            .iter()
            .find(|artifact| artifact.name == "brain-rt")
            .unwrap();
        assert_eq!(brain.sha256, crate::hash::sha256_hex(b"BR-BYTES"));
        // brain-rt-serve is declared but not built: a note, not an error.
        assert!(
            result
                .notes
                .iter()
                .any(|note| note.contains("brain-rt-serve")),
            "{:?}",
            result.notes
        );
    }

    #[test]
    fn the_wasm_build_runs_when_the_target_is_installed() {
        let root = build_repo();
        write(
            &root,
            "target/wasm32-unknown-unknown/release/libreel_core.rlib",
            "WASM-BYTES",
        );
        let mut runner = FakeRunner::new(Outcome::ok("")).answer(
            "rustup",
            Outcome::ok("aarch64-apple-darwin\nwasm32-unknown-unknown\n"),
        );
        let mut ctx = ctx_flags(&root, &mut runner);
        let outcome = crate::stage::run_stage(&BuildStage, &mut ctx).unwrap();
        assert!(outcome.errors.is_empty());
        let result = outcome.manifest.result.unwrap();
        assert!(
            result
                .artifacts
                .iter()
                .any(|artifact| artifact.name == "reel-core-wasm"),
            "{:?}",
            result.artifacts
        );
        // The cargo invocations: release build, then the wasm build.
        let args: Vec<String> = runner
            .calls
            .iter()
            .filter(|(program, _)| program == "cargo")
            .map(|(_, a)| a.join(" "))
            .collect();
        assert_eq!(
            args[0],
            "build --release -p agent-contract -p reel -p brain-rt"
        );
        assert_eq!(
            args[1],
            "build --release -p reel-core --target wasm32-unknown-unknown"
        );
    }

    #[test]
    fn the_wasm_build_is_skipped_with_a_note_when_the_target_is_missing() {
        let root = build_repo();
        let mut runner = FakeRunner::new(Outcome::ok(""))
            .answer("rustup", Outcome::ok("aarch64-apple-darwin\n"));
        let mut ctx = ctx_flags(&root, &mut runner);
        let outcome = crate::stage::run_stage(&BuildStage, &mut ctx).unwrap();
        assert!(outcome.errors.is_empty());
        let result = outcome.manifest.result.unwrap();
        assert!(
            result
                .notes
                .iter()
                .any(|note| note.contains("wasm32-unknown-unknown is not installed")),
            "{:?}",
            result.notes
        );
        let args: Vec<String> = runner
            .calls
            .iter()
            .filter(|(program, _)| program == "cargo")
            .map(|(_, a)| a.join(" "))
            .collect();
        assert_eq!(args.len(), 1, "only the release build ran");
    }

    #[test]
    fn a_failed_build_is_a_step_failure_and_records_no_binaries() {
        let root = build_repo();
        let mut runner = FakeRunner::new(Outcome::ok(""))
            .once(
                "cargo",
                Outcome::fail(101, "", "error: could not compile `reel`"),
            )
            .answer("rustup", Outcome::ok(""));
        let mut ctx = ctx_flags(&root, &mut runner);
        let outcome = crate::stage::run_stage(&BuildStage, &mut ctx).unwrap();
        assert_eq!(outcome.errors.len(), 1);
        assert_eq!(outcome.errors[0].code, "TOOL_STEP_FAILED");
        assert!(
            outcome.errors[0]
                .message
                .contains("could not compile `reel`")
        );
        assert!(!outcome.run.ok);
        // A failed manifest carries no result, so no binaries are recorded.
        assert!(outcome.manifest.result.is_none());
    }

    #[test]
    fn adding_cargo_config_toml_later_reruns_the_build() {
        let root = build_repo();
        let mut runner = FakeRunner::new(Outcome::ok(""))
            .answer("rustup", Outcome::ok("aarch64-apple-darwin\n"));
        let mut ctx = ctx_flags(&root, &mut runner);
        assert!(
            !crate::stage::run_stage(&BuildStage, &mut ctx)
                .unwrap()
                .run
                .cached
        );
        let mut runner = FakeRunner::new(Outcome::ok(""))
            .answer("rustup", Outcome::ok("aarch64-apple-darwin\n"));
        let mut ctx = ctx_flags(&root, &mut runner);
        assert!(
            crate::stage::run_stage(&BuildStage, &mut ctx)
                .unwrap()
                .run
                .cached
        );
        // Cargo's configuration appears: the next build must not serve the
        // stale cache.
        write(&root, ".cargo/config.toml", "[build]\ntarget = \"x\"\n");
        let mut runner = FakeRunner::new(Outcome::ok(""))
            .answer("rustup", Outcome::ok("aarch64-apple-darwin\n"));
        let mut ctx = ctx_flags(&root, &mut runner);
        let third = crate::stage::run_stage(&BuildStage, &mut ctx).unwrap();
        assert!(
            !third.run.cached,
            "a new .cargo/config.toml must rerun the build"
        );
        assert!(!runner.calls.is_empty());
    }

    #[test]
    fn declared_bins_cover_bin_tables_main_and_bin_dir() {
        let root = temp_root("build-bins");
        write(
            &root,
            "crates/a/Cargo.toml",
            "[[bin]]\nname = \"one\"\n\n[[bin]]\nname = \"two\"\n",
        );
        write(&root, "crates/a/src/bin/extra.rs", "fn main() {}");
        write(&root, "crates/b/Cargo.toml", "[package]\nname = \"b\"");
        write(&root, "crates/b/src/main.rs", "fn main() {}");
        assert_eq!(
            declared_bins(&root.join("crates/a"), "a"),
            ["extra", "one", "two"]
        );
        assert_eq!(declared_bins(&root.join("crates/b"), "b"), ["b"]);
    }
}
