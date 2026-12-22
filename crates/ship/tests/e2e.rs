//! The end-to-end run: a full `ship check` on this very repository. It takes
//! minutes (a whole clippy and test pass), so it is `#[ignore]` by default;
//! run it by hand:
//!
//! ```sh
//! cargo test -p ship --test e2e -- --ignored
//! ```

use std::path::{Path, PathBuf};
use std::process::Command;

use agent_contract::conformance::check_envelope;
use serde_json::Value;

/// The manifest paths are relative to the repository root; this test runs
/// from `crates/ship`, two levels below it.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
#[ignore = "a full check compiles and tests the whole workspace: minutes"]
fn a_full_check_passes_on_this_repository() {
    let output = Command::new(env!("CARGO_BIN_EXE_ship"))
        .args(["--json", "check"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("the ship binary runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout was: {stdout}");
    let envelope: Value = serde_json::from_str(stdout.trim()).expect("one envelope");
    check_envelope(&envelope).expect("the envelope keeps the contract");
    assert_eq!(envelope["ok"], true);
    let result = &envelope["result"];
    let stages = result["stages"].as_array().expect("stages");
    assert_eq!(stages.len(), 1);
    assert_eq!(stages[0]["stage"], "check");
    assert_eq!(stages[0]["ok"], true);
    // The five steps of a full check ran; their logs sit in the stage's
    // content-addressed output directory (a rerun resumes and still finds
    // them there).
    let dir = stages[0]["dir"].as_str().expect("stage dir");
    for step in ["fmt", "clippy", "test", "wasm", "deny"] {
        assert!(
            repo_root()
                .join(dir)
                .join("logs")
                .join(format!("{step}.log"))
                .is_file(),
            "the {step} log is in the stage's output directory"
        );
    }
    // The stage manifest is a complete envelope next to the logs.
    let manifest = std::fs::read_to_string(repo_root().join(dir).join("manifest.json"))
        .expect("the stage manifest exists");
    let manifest: Value = serde_json::from_str(manifest.trim()).expect("one line of JSON");
    check_envelope(&manifest).expect("the stage manifest keeps the contract");
    assert_eq!(manifest["result"]["stage"], "check");
}

#[test]
#[ignore = "a release build of the three tools takes minutes"]
fn a_build_records_the_release_binaries() {
    let output = Command::new(env!("CARGO_BIN_EXE_ship"))
        .args(["--json", "build"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("the ship binary runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout was: {stdout}");
    let envelope: Value = serde_json::from_str(stdout.trim()).expect("one envelope");
    check_envelope(&envelope).expect("the envelope keeps the contract");
    let artifacts = envelope["result"]["artifacts"]
        .as_array()
        .expect("artifacts")
        .iter()
        .filter(|a| {
            a["path"]
                .as_str()
                .unwrap_or("")
                .starts_with("target/release/")
        })
        .cloned()
        .collect::<Vec<_>>();
    let names: Vec<&str> = artifacts
        .iter()
        .map(|a| a["name"].as_str().expect("artifact name"))
        .collect();
    assert!(names.contains(&"agent-contract"));
    assert!(names.contains(&"reel"));
    assert!(names.contains(&"brain-rt"));
    for artifact in &artifacts {
        let sha = artifact["sha256"].as_str().expect("sha256");
        assert_eq!(sha.len(), 64, "the sha256 is a full digest");
        assert!(artifact["size"].as_u64().unwrap() > 0);
    }
}
