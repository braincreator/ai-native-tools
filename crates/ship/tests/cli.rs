//! Real runs of the `ship` binary that take seconds, not minutes: the
//! surface an agent touches first. The full check lives in `e2e.rs`, ignored.

use std::process::Command;

use agent_contract::conformance::check_envelope;
use serde_json::Value;

fn ship(args: &[&str]) -> (String, String, i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_ship"))
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("the ship binary runs");
    (
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
        output.status.code().expect("the binary exits with a code"),
    )
}

#[test]
fn help_prints_the_commands() {
    let (stdout, stderr, code) = ship(&["--help"]);
    assert_eq!(code, 0);
    assert!(stderr.is_empty());
    assert!(stdout.contains("Usage: ship <COMMAND>"));
    assert!(stdout.contains("check"));
    assert!(stdout.contains("build"));
    assert!(stdout.contains("--with-benchmarks"));
}

#[test]
fn version_prints_the_version() {
    let (stdout, stderr, code) = ship(&["--version"]);
    assert_eq!(code, 0);
    assert!(stderr.is_empty());
    assert_eq!(stdout.trim(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn an_unknown_command_is_a_wrong_input() {
    let (stdout, stderr, code) = ship(&["fly"]);
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
    assert!(stderr.contains("INPUT_USAGE"), "{stderr}");
    assert!(stderr.contains("choose one of"));
}

#[test]
fn a_stub_stage_answers_not_implemented_with_exit_two() {
    let (stdout, stderr, code) = ship(&["video"]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert!(stderr.contains("TOOL_NOT_IMPLEMENTED"), "{stderr}");
    assert!(stderr.contains("not implemented in this stage"));
}

#[test]
fn a_stub_stage_with_json_prints_one_envelope() {
    let (stdout, _stderr, code) = ship(&["--json", "publish"]);
    assert_eq!(code, 2);
    let envelope: Value =
        serde_json::from_str(stdout.trim()).expect("stdout is exactly one JSON envelope");
    check_envelope(&envelope).expect("the envelope keeps the contract");
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["errors"][0]["code"], "TOOL_NOT_IMPLEMENTED");
}

#[test]
fn check_only_fmt_formats_and_prints_a_human_report() {
    // Runs cargo fmt --check over this repository: fast, and it passes —
    // the repository is formatted. A rerun resumes from the cache, so the
    // stage line says ok or cached, never failed.
    let (stdout, stderr, code) = ship(&["check", "--only", "fmt"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("run "), "{stdout}");
    assert!(
        stdout.contains("check  ok") || stdout.contains("check  cached"),
        "{stdout}"
    );
    assert!(!stdout.contains("failed"), "{stdout}");
    assert!(stdout.contains("logs/fmt.log"), "{stdout}");
}

#[test]
fn check_only_fmt_with_json_prints_a_contract_envelope() {
    let (stdout, stderr, code) = ship(&["--json", "check", "--only", "fmt"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let envelope: Value =
        serde_json::from_str(stdout.trim()).expect("stdout is exactly one JSON envelope");
    check_envelope(&envelope).expect("the envelope keeps the contract");
    assert_eq!(envelope["ok"], true);
    let result = &envelope["result"];
    assert_eq!(result["run_id"].as_str().map(str::len), Some(7));
    assert_eq!(result["stages"][0]["stage"], "check");
    assert_eq!(result["stages"][0]["ok"], true);
    assert!(
        result["artifacts"]
            .as_array()
            .is_some_and(|artifacts| !artifacts.is_empty()),
        "the fmt log is an artifact"
    );
}

#[test]
fn an_unknown_only_value_is_a_wrong_input() {
    let (_, stderr, code) = ship(&["check", "--only", "lint"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("INPUT_ONLY_STEP"), "{stderr}");
    assert!(stderr.contains("fmt, clippy, test, wasm, deny, budgets"));
}

#[test]
fn the_json_envelope_is_one_line_in_success_and_failure() {
    let (stdout, _, _) = ship(&["--json", "check", "--only", "fmt"]);
    assert_eq!(stdout.lines().count(), 1);
    let (stdout, _, _) = ship(&["--json", "fly"]);
    assert_eq!(stdout.lines().count(), 1);
    let envelope: Value = serde_json::from_str(stdout.trim()).unwrap();
    check_envelope(&envelope).expect("the envelope keeps the contract");
}
