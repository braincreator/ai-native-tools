//! The binary is the first consumer of the contract it defines.

use std::process::Command;

fn agent_contract(args: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_agent-contract"))
        .args(args)
        .output()
        .expect("binary runs");
    (
        output.status.code(),
        String::from_utf8(output.stdout).expect("stdout is utf-8"),
        String::from_utf8(output.stderr).expect("stderr is utf-8"),
    )
}

#[test]
fn schema_is_a_single_json_line_that_is_an_envelope() {
    let (code, stdout, stderr) = agent_contract(&["schema"]);
    assert_eq!(code, Some(0));
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(stdout.lines().count(), 1);
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["ok"], true);
    assert_eq!(value["result"]["type"], "object");
    assert_eq!(value["errors"], serde_json::json!([]));
}

#[test]
fn schema_of_the_envelope_lists_its_fields() {
    let (_, stdout, _) = agent_contract(&["schema"]);
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    let fields = value["result"]["properties"].as_object().unwrap();
    for name in ["schema_version", "ok", "result", "errors", "timings"] {
        assert!(fields.contains_key(name), "missing field {name}");
    }
}

#[test]
fn errors_schema_can_be_requested() {
    let (code, stdout, _) = agent_contract(&["schema", "--errors"]);
    assert_eq!(code, Some(0));
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(value["result"]["properties"]["hint"]["type"], "string");
}

#[test]
fn schema_rejects_a_typo_flag() {
    let (code, stdout, stderr) = agent_contract(&["schema", "--erros"]);
    assert_eq!(code, Some(1));
    assert!(stdout.is_empty());
    assert!(stderr.contains("Usage: agent-contract"), "{stderr}");
}

#[test]
fn schema_rejects_an_unknown_extra_argument() {
    let (code, stdout, stderr) = agent_contract(&["schema", "extra"]);
    assert_eq!(code, Some(1));
    assert!(stdout.is_empty());
    assert!(stderr.contains("Usage: agent-contract"), "{stderr}");
}

#[test]
fn schema_rejects_a_repeated_flag() {
    let (code, stdout, stderr) = agent_contract(&["schema", "--errors", "--errors"]);
    assert_eq!(code, Some(1));
    assert!(stdout.is_empty());
    assert!(stderr.contains("Usage: agent-contract"), "{stderr}");
}

#[test]
fn schema_accepts_errors_and_json_in_both_orders() {
    let cases: [&[&str]; 2] = [
        &["schema", "--errors", "--json"],
        &["schema", "--json", "--errors"],
    ];
    for args in cases {
        let (code, stdout, stderr) = agent_contract(args);
        assert_eq!(code, Some(0), "args: {args:?}");
        assert!(stderr.is_empty(), "args: {args:?}");
        let value: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
        assert_eq!(
            value["result"]["properties"]["hint"]["type"], "string",
            "args: {args:?}"
        );
    }
}

#[test]
fn unknown_command_exits_with_the_input_code() {
    let (code, stdout, stderr) = agent_contract(&["nope"]);
    assert_eq!(code, Some(1));
    assert!(stdout.is_empty());
    assert!(stderr.contains("Usage: agent-contract"));
}

#[test]
fn help_exits_with_zero() {
    let (code, _, _) = agent_contract(&["--help"]);
    assert_eq!(code, Some(0));
}

#[test]
fn version_flag_prints_the_workspace_version() {
    let (code, stdout, stderr) = agent_contract(&["--version"]);
    assert_eq!(code, Some(0));
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(stdout.lines().count(), 1);
    let manifest =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml"))
            .expect("workspace manifest exists");
    let version = manifest
        .split("[workspace.package]")
        .nth(1)
        .and_then(|section| {
            section
                .lines()
                .take_while(|line| !line.starts_with('['))
                .find(|line| line.starts_with("version"))
        })
        .and_then(|line| line.split('"').nth(1))
        .expect("version in [workspace.package]");
    assert!(!version.is_empty());
    assert_eq!(stdout.trim(), version);
}

#[test]
fn short_version_flag_prints_the_version() {
    let (code, stdout, stderr) = agent_contract(&["-V"]);
    assert_eq!(code, Some(0));
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(stdout.lines().count(), 1);
    assert!(!stdout.trim().is_empty());
    let (_, long_output, _) = agent_contract(&["--version"]);
    assert_eq!(stdout, long_output);
}

mod binary_conforms {
    use super::agent_contract;
    use agent_contract::conformance::check_json_output;

    #[test]
    fn schema_output_is_a_valid_envelope() {
        let (code, stdout, _) = agent_contract(&["schema"]);
        assert_eq!(code, Some(0));
        assert_eq!(check_json_output(&stdout), Ok(()));
    }

    #[test]
    fn error_schema_output_is_a_valid_envelope() {
        let (code, stdout, _) = agent_contract(&["schema", "--errors"]);
        assert_eq!(code, Some(0));
        assert_eq!(check_json_output(&stdout), Ok(()));
    }
}
