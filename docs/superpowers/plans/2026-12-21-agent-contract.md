# agent-contract Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build `agent-contract`, the shared Rust crate that defines how every tool in the portfolio talks to AI agents: a versioned JSON output envelope, shared exit codes, errors that carry a fix hint, JSON Schema output, a CLI runner, the shared shape of a benchmark results file, and a conformance test kit.

**Architecture:** One small library crate with no input or output of its own. Pure data types (`ContractError`, `Envelope`, `Exit`, `BenchmarkRun`), one helper that formats a result (`cli::run`) and one test kit (`conformance`). A tiny binary (`agent-contract schema`) prints the schema of the envelope and is the first consumer of the contract, so the crate proves its own rules.

**Tech Stack:** Rust edition 2024, `rust-version` 1.85, resolver 3; `serde` 1.0.230, `serde_json` 1.0.157, `schemars` 1.2.3 (default features: derive, std). No other dependencies.

**Spec:** `docs/superpowers/specs/2026-12-21-ai-native-rust-portfolio-design.md`, section 4 (agent contract), section 8 (engineering standard), section 9 (budgets).

## Global Constraints

- One monorepository, a Cargo workspace. This crate lives at `crates/agent-contract`.
- With `--json`, stdout is one JSON envelope and nothing else. Human-readable diagnostics go to stderr.
- Exit codes are shared across all tools: 0 ok, 1 wrong input, 2 tool failure, 3 environment.
- Same input gives byte-identical output. No randomness, no time or environment values inside the `result` field. (`timings` is the only field allowed to vary between runs.)
- No interactive prompts, no TTY requirement, no colors.
- Errors: stable code, message, optional location, `hint` that says how to fix it.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` are clean at the end of every task.
- License is not yet confirmed by the user: do not add a `LICENSE` file or a `license` field in any manifest in this plan.
- Do not add remotes and do not push. No public repositories exist yet.

---

### Task 1: Workspace scaffold and the error type

**Files:**
- Create: `Cargo.toml` (workspace root)
- Create: `rust-toolchain.toml`
- Create: `.gitignore`
- Create: `crates/agent-contract/Cargo.toml`
- Create: `crates/agent-contract/src/lib.rs`
- Create: `crates/agent-contract/src/error.rs`
- Test: `crates/agent-contract/src/error.rs` (unit tests in the same file)

**Interfaces:**
- Consumes: nothing.
- Produces:
  - `agent_contract::Location { file: String, line: u32, column: u32 }` (1-based line and column)
  - `agent_contract::ContractError { code: String, message: String, location: Option<Location>, hint: String }`
  - `ContractError::new(code, message, hint) -> ContractError`, `ContractError::at(self, location) -> ContractError`
  - `agent_contract::ErrorList(pub Vec<ContractError>)`, `impl From<ContractError> for ErrorList`
  - `agent_contract::ContractResult<T> = Result<T, ErrorList>`

- [ ] **Step 1: Create the workspace files**

`Cargo.toml`:

```toml
[workspace]
resolver = "3"
members = ["crates/agent-contract"]

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.85"

[workspace.dependencies]
serde = { version = "1.0.230", features = ["derive"] }
serde_json = "1.0.157"
schemars = "1.2.3"
```

`rust-toolchain.toml`:

```toml
[toolchain]
channel = "1.100.1"
components = ["rustfmt", "clippy"]
```

`.gitignore`:

```gitignore
/target
```

`crates/agent-contract/Cargo.toml`:

```toml
[package]
name = "agent-contract"
description = "Shared contract for tools that are driven by AI agents: JSON output envelope, exit codes, errors with a fix hint"
version.workspace = true
edition.workspace = true
rust-version.workspace = true

[dependencies]
serde = { workspace = true }
serde_json = { workspace = true }
schemars = { workspace = true }
```

`crates/agent-contract/src/lib.rs`:

```rust
//! Shared contract for tools that are driven by AI agents.
//!
//! Every crate in this workspace exposes a library, a CLI and an MCP server,
//! and behaves the same in all three. This crate holds the rules they share:
//! the JSON output envelope ([`Envelope`]), the exit codes ([`Exit`]), errors
//! that tell the agent how to fix the problem ([`ContractError`]), and the
//! test kit that checks a tool keeps the rules ([`conformance`]).

pub mod conformance;
pub mod envelope;
pub mod error;
pub mod exit;
pub mod schema;

pub use envelope::{Envelope, Timings, SCHEMA_VERSION};
pub use error::{ContractError, ContractResult, ErrorList, Location};
pub use exit::Exit;
```

The crate will not compile until Task 3 creates the missing modules. Create empty placeholders now and replace them in the tasks below: `crates/agent-contract/src/envelope.rs`, `exit.rs`, `schema.rs`, `conformance.rs`, each containing only a `//!` doc comment line.

- [ ] **Step 2: Write the failing tests for the error type**

Replace the contents of `crates/agent-contract/src/error.rs` with:

```rust
//! Errors that tell an agent what went wrong and how to fix it.

use std::fmt;

use serde::{Deserialize, Serialize};
use schemars::JsonSchema;

use crate::exit::Exit;

/// A position in a file. Line and column are 1-based.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Location {
    pub file: String,
    pub line: u32,
    pub column: u32,
}

/// One failure, in a form an agent can act on.
///
/// `code` is stable and machine-readable: upper-case words joined by
/// underscores, with a prefix that selects the exit code (`INPUT_`, `TOOL_`,
/// `ENV_`). `hint` is one sentence that says how to fix the problem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ContractError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    pub hint: String,
}

impl ContractError {
    pub fn new(
        code: impl Into<String>,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            location: None,
            hint: hint.into(),
        }
    }

    /// Attaches a location and returns the error.
    pub fn at(mut self, location: Location) -> Self {
        self.location = Some(location);
        self
    }

    /// The exit code that belongs to this error, derived from the code prefix.
    pub fn exit(&self) -> Exit {
        Exit::for_code(&self.code)
    }
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)?;
        if let Some(loc) = &self.location {
            write!(f, "\n  at {}:{}:{}", loc.file, loc.line, loc.column)?;
        }
        write!(f, "\n  hint: {}", self.hint)
    }
}

/// One or more failures. Tools that validate input report everything they
/// found in one pass instead of making the agent fix errors one by one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ErrorList(pub Vec<ContractError>);

impl ErrorList {
    /// Wraps a single error.
    pub fn one(error: ContractError) -> Self {
        Self(vec![error])
    }

    /// Adds an error to the list.
    pub fn push(&mut self, error: ContractError) {
        self.0.push(error);
    }
}

impl From<ContractError> for ErrorList {
    fn from(error: ContractError) -> Self {
        Self::one(error)
    }
}

impl fmt::Display for ErrorList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for error in &self.0 {
            if !first {
                writeln!(f)?;
            }
            write!(f, "{error}")?;
            first = false;
        }
        Ok(())
    }
}

/// The result type every tool uses at its boundary.
pub type ContractResult<T> = Result<T, ErrorList>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_without_location_when_there_is_none() {
        let error = ContractError::new("INPUT_PARSE", "bad timeline", "fix line 3");
        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(json["code"], "INPUT_PARSE");
        assert_eq!(json["hint"], "fix line 3");
        assert!(json.get("location").is_none());
    }

    #[test]
    fn serializes_location_when_present() {
        let error = ContractError::new("INPUT_PARSE", "bad timeline", "fix line 3").at(Location {
            file: "timeline.toml".into(),
            line: 12,
            column: 3,
        });
        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(json["location"]["line"], 12);
    }

    #[test]
    fn a_single_error_converts_into_a_list() {
        let list: ErrorList = ContractError::new("TOOL_FAIL", "x", "y").into();
        assert_eq!(list.0.len(), 1);
    }

    #[test]
    fn display_shows_code_location_and_hint() {
        let error = ContractError::new("INPUT_PARSE", "bad timeline", "fix line 3").at(Location {
            file: "timeline.toml".into(),
            line: 12,
            column: 3,
        });
        assert_eq!(
            error.to_string(),
            "INPUT_PARSE: bad timeline\n  at timeline.toml:12:3\n  hint: fix line 3"
        );
    }

    #[test]
    fn a_list_round_trips_through_serde() {
        let list = ErrorList(vec![
            ContractError::new("INPUT_A", "first", "h1"),
            ContractError::new("INPUT_B", "second", "h2"),
        ]);
        let text = serde_json::to_string(&list.0).unwrap();
        let back: Vec<ContractError> = serde_json::from_str(&text).unwrap();
        assert_eq!(back, list.0);
    }
}
```

- [ ] **Step 3: Add a minimal `exit` module so the tests can compile**

Replace `crates/agent-contract/src/exit.rs` with the version from Task 2, Step 3. Its behavior is tested in Task 2.

- [ ] **Step 4: Run the tests and verify they pass**

Run: `cargo test -p agent-contract`
Expected: 5 passed. (If `Exit::for_code` is missing, the placeholder was not replaced.)

- [ ] **Step 5: Check the standard**

Run: `cargo fmt && cargo clippy -p agent-contract --all-targets -- -D warnings`
Expected: no output from clippy, exit code 0.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml rust-toolchain.toml .gitignore crates/agent-contract
git commit -m "feat(agent-contract): error type with fix hint and location"
```

---

### Task 2: Exit codes

**Files:**
- Modify: `crates/agent-contract/src/exit.rs`

**Interfaces:**
- Consumes: nothing.
- Produces: `agent_contract::Exit` with variants `Ok = 0`, `Input = 1`, `Tool = 2`, `Environment = 3`; `Exit::code(self) -> u8`; `Exit::for_code(error_code: &str) -> Exit`; `impl From<Exit> for std::process::ExitCode`.

- [ ] **Step 1: Write the failing tests**

Replace `crates/agent-contract/src/exit.rs` with the module below, but with the body of `for_code` returning `Exit::Tool` for every input.

```rust
//! Exit codes shared by every tool, so a harness can branch without parsing.

use serde::{Deserialize, Serialize};
use schemars::JsonSchema;

/// Process exit codes. 0 means success; the other three separate "the agent
/// sent something wrong" from "the tool broke" from "the machine is not set up".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[repr(u8)]
pub enum Exit {
    Ok = 0,
    Input = 1,
    Tool = 2,
    Environment = 3,
}

impl Exit {
    /// The numeric code to pass to the process.
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// The exit code for an error code, chosen by its prefix.
    /// `INPUT_` is 1, `ENV_` is 3, everything else is 2.
    pub fn for_code(error_code: &str) -> Exit {
        if error_code.starts_with("INPUT_") {
            Exit::Input
        } else if error_code.starts_with("ENV_") {
            Exit::Environment
        } else {
            Exit::Tool
        }
    }
}

impl From<Exit> for std::process::ExitCode {
    fn from(exit: Exit) -> Self {
        std::process::ExitCode::from(exit.code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_fixed() {
        assert_eq!(Exit::Ok.code(), 0);
        assert_eq!(Exit::Input.code(), 1);
        assert_eq!(Exit::Tool.code(), 2);
        assert_eq!(Exit::Environment.code(), 3);
    }

    #[test]
    fn input_prefix_maps_to_one() {
        assert_eq!(Exit::for_code("INPUT_PARSE"), Exit::Input);
    }

    #[test]
    fn environment_prefix_maps_to_three() {
        assert_eq!(Exit::for_code("ENV_FFMPEG_MISSING"), Exit::Environment);
    }

    #[test]
    fn everything_else_maps_to_two() {
        assert_eq!(Exit::for_code("TOOL_RENDER"), Exit::Tool);
        assert_eq!(Exit::for_code("UNRELATED"), Exit::Tool);
    }

    #[test]
    fn converts_to_the_process_exit_code() {
        let code: std::process::ExitCode = Exit::Environment.into();
        assert_eq!(code, std::process::ExitCode::from(3));
    }
}
```

- [ ] **Step 2: Run the tests to verify the mapping tests fail**

Run: `cargo test -p agent-contract exit::`
Expected: 3 failed (`input_prefix_maps_to_one`, `environment_prefix_maps_to_three`, `everything_else_maps_to_two`), 2 passed.

- [ ] **Step 3: Restore the real `for_code` body**

Put back the `if` / `else if` / `else` shown above.

- [ ] **Step 4: Run the tests and verify they pass**

Run: `cargo test -p agent-contract`
Expected: 10 passed in total (5 from Task 1, 5 here).

- [ ] **Step 5: Commit**

```bash
git add crates/agent-contract/src/exit.rs
git commit -m "feat(agent-contract): shared exit codes"
```

---

### Task 3: The output envelope

**Files:**
- Modify: `crates/agent-contract/src/envelope.rs`

**Interfaces:**
- Consumes: `ContractError`, `ErrorList`, `ContractResult` (Task 1).
- Produces: `agent_contract::SCHEMA_VERSION: u32 = 1`; `Timings { total_ms: f64 }`; `Envelope<T> { schema_version, ok, result: Option<T>, errors: Vec<ContractError>, timings }`; `Envelope::success(result, total_ms)`; `Envelope::failure(errors: Vec<ContractError>, total_ms)`; `Envelope::from_result(result: ContractResult<T>, total_ms)`; `Envelope::to_json(&self) -> serde_json::Result<String>` (one compact line, no trailing newline).

- [ ] **Step 1: Write the failing tests**

Replace `crates/agent-contract/src/envelope.rs` with:

```rust
//! The one JSON shape every tool prints with `--json`.

use serde::{Deserialize, Serialize};
use schemars::JsonSchema;

use crate::error::{ContractError, ContractResult};

/// Version of the envelope shape. It changes only when a field is removed or
/// renamed; adding a field does not change it.
pub const SCHEMA_VERSION: u32 = 1;

/// Where the time went. The only part of the envelope allowed to vary
/// between two runs with the same input.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Timings {
    /// Wall-clock time of the whole command, in milliseconds.
    pub total_ms: f64,
}

/// The output envelope. On success `result` holds the payload and `errors`
/// is empty; on failure `result` is absent and `errors` lists every failure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Envelope<T> {
    pub schema_version: u32,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<T>,
    #[serde(default)]
    pub errors: Vec<ContractError>,
    pub timings: Timings,
}

impl<T> Envelope<T> {
    /// A successful envelope.
    pub fn success(result: T, total_ms: f64) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            ok: true,
            result: Some(result),
            errors: Vec::new(),
            timings: Timings { total_ms },
        }
    }

    /// A failed envelope. `errors` must not be empty; an empty list is
    /// replaced by one generic tool failure so the shape stays valid.
    pub fn failure(errors: Vec<ContractError>, total_ms: f64) -> Self {
        let errors = if errors.is_empty() {
            ErrorList::one(ContractError::new(
                "TOOL_FAILED",
                "the command failed without reporting a reason",
                "this is a bug in the tool; report it to the maintainers",
            ))
            .0
        } else {
            errors
        };
        Self {
            schema_version: SCHEMA_VERSION,
            ok: false,
            result: None,
            errors,
            timings: Timings { total_ms },
        }
    }

    /// An envelope from the result type tools return.
    pub fn from_result(result: ContractResult<T>, total_ms: f64) -> Self {
        match result {
            Ok(value) => Self::success(value, total_ms),
            Err(list) => Self::failure(list.0, total_ms),
        }
    }

    /// The envelope as one compact JSON line, without a trailing newline.
    pub fn to_json(&self) -> serde_json::Result<String>
    where
        T: Serialize,
    {
        serde_json::to_string(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorList;

    #[test]
    fn success_has_a_result_and_no_errors() {
        let env = Envelope::success(vec![1, 2], 4.5);
        let json = serde_json::to_value(&env).unwrap();
        assert_eq!(json["schema_version"], 1);
        assert_eq!(json["ok"], true);
        assert_eq!(json["result"], serde_json::json!([1, 2]));
        assert_eq!(json["errors"], serde_json::json!([]));
        assert_eq!(json["timings"]["total_ms"], 4.5);
    }

    #[test]
    fn failure_has_errors_and_no_result_field() {
        let env = Envelope::<u8>::failure(
            vec![ContractError::new("INPUT_PARSE", "bad", "fix it")],
            1.0,
        );
        let json = serde_json::to_value(&env).unwrap();
        assert_eq!(json["ok"], false);
        assert!(json.get("result").is_none());
        assert_eq!(json["errors"][0]["code"], "INPUT_PARSE");
    }

    #[test]
    fn an_empty_error_list_becomes_a_generic_tool_failure() {
        let env = Envelope::<u8>::failure(Vec::new(), 1.0);
        assert_eq!(env.errors.len(), 1);
        assert_eq!(env.errors[0].code, "TOOL_FAILED");
    }

    #[test]
    fn from_result_accepts_both_outcomes() {
        let ok = Envelope::from_result(Ok::<u8, ErrorList>(7), 1.0);
        assert!(ok.ok);
        let failed = Envelope::from_result(
            Err::<u8, ErrorList>(ContractError::new("ENV_FFMPEG_MISSING", "x", "y").into()),
            1.0,
        );
        assert!(!failed.ok);
    }

    #[test]
    fn to_json_is_one_line() {
        let text = Envelope::success("done", 0.5).to_json().unwrap();
        assert!(!text.contains('\n'));
        assert_eq!(
            text,
            r#"{"schema_version":1,"ok":true,"result":"done","errors":[],"timings":{"total_ms":0.5}}"#
        );
    }

    #[test]
    fn same_input_gives_the_same_json() {
        let a = Envelope::success("done", 0.5).to_json().unwrap();
        let b = Envelope::success("done", 0.5).to_json().unwrap();
        assert_eq!(a, b);
    }
}
```

The file uses `ErrorList` inside `failure` without importing it, so the first compile fails. That is the red state.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p agent-contract envelope::`
Expected: compile error, `cannot find type `ErrorList` in this scope`.

- [ ] **Step 3: Fix the import**

Change the use line at the top of the file (outside `mod tests`) to:

```rust
use crate::error::{ContractError, ContractResult, ErrorList};
```

and remove the `use crate::error::ErrorList;` line inside `mod tests`.

- [ ] **Step 4: Run the tests and verify they pass**

Run: `cargo test -p agent-contract`
Expected: 16 passed.

- [ ] **Step 5: Commit**

```bash
git add crates/agent-contract/src/envelope.rs
git commit -m "feat(agent-contract): versioned JSON output envelope"
```

---

### Task 4: The CLI runner

**Files:**
- Create: `crates/agent-contract/src/cli.rs`
- Modify: `crates/agent-contract/src/lib.rs` (add `pub mod cli;` and `pub use cli::run;`)

**Interfaces:**
- Consumes: `Envelope::from_result` (Task 3), `Exit` (Task 2), `ErrorList` (Task 1).
- Produces:
  - `agent_contract::cli::JSON_FLAG: &str = "--json"`
  - `agent_contract::cli::wants_json(args: &[OsString]) -> bool` — true when `--json` appears anywhere in the arguments, including after `--`
  - `agent_contract::cli::run<T, A, H>(json: bool, started: Instant, stdout: &mut dyn Write, stderr: &mut dyn Write, action: A, human: H) -> Exit` where `T: Serialize + JsonSchema`, `A: FnOnce() -> ContractResult<T>`, `H: FnOnce(&T) -> String`

- [ ] **Step 1: Write the failing tests**

Create `crates/agent-contract/src/cli.rs` with the module below, leaving `wants_json` returning `false` and `run` returning `Exit::Tool` without writing anything.

```rust
//! One way to turn a result into correct output: JSON for an agent, text
//! for a person, the same exit codes for both.

use std::ffi::OsString;
use std::io::Write;
use std::time::Instant;

use schemars::JsonSchema;
use serde::Serialize;

use crate::envelope::Envelope;
use crate::error::{ContractError, ContractResult};
use crate::exit::Exit;

/// The flag that switches a tool to JSON output.
pub const JSON_FLAG: &str = "--json";

/// Whether the arguments ask for JSON output.
pub fn wants_json(args: &[OsString]) -> bool {
    args.iter().any(|arg| arg == JSON_FLAG)
}

/// Runs `action`, then writes the outcome.
///
/// With `json`, stdout gets exactly one line: the [`Envelope`]. Without it,
/// stdout gets `human(&value)` on success and stderr gets the errors on
/// failure. Returns the exit code; the caller passes it to the process.
pub fn run<T, A, H>(
    json: bool,
    started: Instant,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    action: A,
    human: H,
) -> Exit
where
    T: Serialize + JsonSchema,
    A: FnOnce() -> ContractResult<T>,
    H: FnOnce(&T) -> String,
{
    let result = action();
    let total_ms = started.elapsed().as_secs_f64() * 1000.0;

    if json {
        let envelope = Envelope::from_result(result, total_ms);
        match envelope.to_json() {
            Ok(text) => {
                let _ = writeln!(stdout, "{text}");
            }
            Err(_) => {
                let _ = writeln!(
                    stderr,
                    "{}",
                    ContractError::new(
                        "TOOL_SERIALIZE",
                        "the result cannot be converted to JSON",
                        "this is a bug in the tool; report it to the maintainers",
                    )
                );
                return Exit::Tool;
            }
        }
        return match envelope.errors.first() {
            Some(error) => error.exit(),
            None => Exit::Ok,
        };
    }

    match result {
        Ok(value) => {
            let _ = writeln!(stdout, "{}", human(&value));
            Exit::Ok
        }
        Err(errors) => {
            let _ = writeln!(stderr, "{errors}");
            errors.0[0].exit()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Location;

    fn arg(text: &str) -> OsString {
        OsString::from(text)
    }

    #[test]
    fn json_flag_is_detected() {
        let args = [arg("render"), arg("--json"), arg("in.toml")];
        assert!(wants_json(&args));
    }

    #[test]
    fn no_flag_means_no_json() {
        let args = [arg("render"), arg("in.toml")];
        assert!(!wants_json(&args));
    }

    #[test]
    fn a_similar_flag_is_not_the_json_flag() {
        let args = [arg("--jsonl")];
        assert!(!wants_json(&args));
    }

    #[test]
    fn json_success_is_one_envelope_line_on_stdout() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let exit = run(
            true,
            Instant::now(),
            &mut out,
            &mut err,
            || Ok::<_, crate::error::ErrorList>(3),
            |_| unreachable!(),
        );
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.lines().count(), 1);
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["result"], 3);
        assert!(err.is_empty());
        assert_eq!(exit, Exit::Ok);
    }

    #[test]
    fn json_failure_uses_the_error_exit_code() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let exit = run(
            true,
            Instant::now(),
            &mut out,
            &mut err,
            || {
                Err(crate::error::ErrorList(vec![
                    ContractError::new("INPUT_PARSE", "bad", "fix it"),
                    ContractError::new("INPUT_RANGE", "too big", "make it smaller"),
                ]))
            },
            |_| unreachable!(),
        );
        let value: serde_json::Value =
            serde_json::from_str(String::from_utf8(out).unwrap().as_str()).unwrap();
        assert_eq!(value["errors"].as_array().unwrap().len(), 2);
        assert!(value.get("result").is_none());
        assert!(err.is_empty());
        assert_eq!(exit, Exit::Input);
    }

    #[test]
    fn human_success_writes_text_to_stdout() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let exit = run(
            false,
            Instant::now(),
            &mut out,
            &mut err,
            || Ok::<_, crate::error::ErrorList>(3),
            |value| format!("rendered {value} frames"),
        );
        assert_eq!(String::from_utf8(out).unwrap(), "rendered 3 frames\n");
        assert!(err.is_empty());
        assert_eq!(exit, Exit::Ok);
    }

    #[test]
    fn human_failure_writes_errors_to_stderr() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let error = ContractError::new("ENV_FFMPEG_MISSING", "ffmpeg not found", "install ffmpeg")
            .at(Location {
                file: "config.toml".into(),
                line: 1,
                column: 1,
            });
        let exit = run(
            false,
            Instant::now(),
            &mut out,
            &mut err,
            || Err(crate::error::ErrorList::one(error.clone())),
            |_| unreachable!(),
        );
        assert!(out.is_empty());
        assert_eq!(String::from_utf8(err).unwrap(), format!("{error}\n"));
        assert_eq!(exit, Exit::Environment);
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p agent-contract cli::`
Expected: 8 failed, 0 passed (the stubs return `false` and `Exit::Tool` without writing).

- [ ] **Step 3: Write the real implementations**

Replace the bodies of `wants_json` and `run` with the implementations shown in the module code in Step 1.

- [ ] **Step 4: Run the tests and verify they pass**

Run: `cargo test -p agent-contract`
Expected: 24 passed.

- [ ] **Step 5: Check the standard**

Run: `cargo fmt && cargo clippy -p agent-contract --all-targets -- -D warnings`
Expected: exit code 0, no warnings.

- [ ] **Step 6: Commit**

```bash
git add crates/agent-contract/src/cli.rs crates/agent-contract/src/lib.rs
git commit -m "feat(agent-contract): CLI runner with JSON and human output"
```

---

### Task 5: Schema output and the `agent-contract` binary

**Files:**
- Modify: `crates/agent-contract/src/schema.rs`
- Create: `crates/agent-contract/src/main.rs`

**Interfaces:**
- Consumes: `Envelope` (Task 3), `ContractError` (Task 1), `cli::run` (Task 4).
- Produces:
  - `agent_contract::schema::output_schema<T: JsonSchema>() -> serde_json::Value`
  - `agent_contract::schema::error_schema() -> serde_json::Value`
  - Binary `agent-contract` with commands: `schema` (prints an envelope whose `result` is the envelope schema for a JSON payload), `schema --errors` (the error schema), `--help`, `--version`. Anything else: usage on stderr, exit 1.

- [ ] **Step 1: Write the failing integration test**

Create `crates/agent-contract/tests/cli.rs`:

```rust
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
    assert_eq!(
        value["result"]["properties"]["hint"]["type"],
        "string"
    );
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
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test -p agent-contract --test cli`
Expected: error, "no binary unit test target named `agent-contract`" (the binary does not exist yet).

- [ ] **Step 3: Write the schema module**

Replace `crates/agent-contract/src/schema.rs` with:

```rust
//! JSON Schema of the outputs, so the schema can live outside the agent's
//! context until the agent asks for it.

use schemars::{JsonSchema, schema_for};
use serde_json::Value;

use crate::envelope::Envelope;
use crate::error::ContractError;

/// The schema of the envelope when the payload is `T`.
pub fn output_schema<T: JsonSchema>() -> Value {
    schema_for!(Envelope<T>).to_value()
}

/// The schema of one error.
pub fn error_schema() -> Value {
    schema_for!(ContractError).to_value()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_schema_names_every_field() {
        let schema = output_schema::<u8>();
        let fields = schema["properties"].as_object().unwrap();
        for name in ["schema_version", "ok", "result", "errors", "timings"] {
            assert!(fields.contains_key(name), "missing field {name}");
        }
    }

    #[test]
    fn envelope_schema_is_deterministic() {
        assert_eq!(output_schema::<u8>(), output_schema::<u8>());
    }

    #[test]
    fn error_schema_requires_code_message_and_hint() {
        let schema = error_schema();
        let required = schema["required"].as_array().unwrap();
        let names: Vec<&str> = required.iter().map(|v| v.as_str().unwrap()).collect();
        assert!(names.contains(&"code"));
        assert!(names.contains(&"message"));
        assert!(names.contains(&"hint"));
        assert!(!names.contains(&"location"));
    }
}
```

- [ ] **Step 4: Write the binary**

Create `crates/agent-contract/src/main.rs`:

```rust
//! `agent-contract schema`: prints the schema of the contract's outputs.

use std::ffi::OsString;
use std::io::{self, Write};
use std::time::Instant;

use agent_contract::cli::run;
use agent_contract::error::ContractResult;
use agent_contract::exit::Exit;
use agent_contract::schema::{error_schema, output_schema};

const USAGE: &str = "Usage: agent-contract <COMMAND>\n\nCommands:\n  schema [--errors]  Print the JSON Schema of the outputs\n  --help             Show this help\n  --version          Show the version";

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let started = Instant::now();
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();

    let exit = match args.first().and_then(|a| a.to_str()) {
        Some("schema") => {
            let only_errors = args.iter().skip(1).any(|a| a == "--errors");
            run(
                true,
                started,
                &mut stdout,
                &mut stderr,
                || schema_command(only_errors),
                serde_json::Value::to_string,
            )
        }
        Some("--help") | Some("-h") => {
            let _ = writeln!(stdout, "{USAGE}");
            Exit::Ok
        }
        Some("--version") | Some("-V") => {
            let _ = writeln!(stdout, "{}", env!("CARGO_PKG_VERSION"));
            Exit::Ok
        }
        _ => {
            let _ = writeln!(stderr, "{USAGE}");
            Exit::Input
        }
    };

    std::process::exit(exit.code().into());
}
```

The `schema_command` function it calls does not exist yet, so the build fails. That is the red state for the next step.

- [ ] **Step 5: Add the schema command handler**

Append to `crates/agent-contract/src/main.rs`:

```rust
/// The `schema` command. Its output is data, so it is always an envelope in
/// JSON: this is exactly what consumers get from every other tool with
/// `--json`. The payload is the schema itself, not a string containing it.
fn schema_command(only_errors: bool) -> ContractResult<serde_json::Value> {
    Ok(if only_errors {
        error_schema()
    } else {
        output_schema::<serde_json::Value>()
    })
}
```

The schema command always emits JSON, so in `main` call `run` with `true` as its first argument instead of `wants_json(&args)`, pass `serde_json::Value::to_string` as the last argument instead of `|text| text.clone()`, and remove the now unused `wants_json` import together with the `ErrorList` import (both would fail clippy with warnings denied).

- [ ] **Step 6: Run the tests and verify they pass**

Run: `cargo test -p agent-contract`
Expected: 27 unit tests passed and 5 tests in `cli` passed (32 total).

- [ ] **Step 7: Check the standard**

Run: `cargo fmt && cargo clippy -p agent-contract --all-targets -- -D warnings`
Expected: exit code 0.

- [ ] **Step 8: Commit**

```bash
git add crates/agent-contract/src/schema.rs crates/agent-contract/src/main.rs crates/agent-contract/tests/cli.rs
git commit -m "feat(agent-contract): schema output and agent-contract binary"
```

---

### Task 6: Conformance test kit

**Files:**
- Modify: `crates/agent-contract/src/conformance.rs`
- Modify: `crates/agent-contract/tests/cli.rs` (add conformance tests for the binary's own output)

**Interfaces:**
- Consumes: `SCHEMA_VERSION` (Task 3), `ContractError` (Task 1).
- Produces:
  - `agent_contract::conformance::check_error(error: &ContractError) -> Result<(), String>`
  - `agent_contract::conformance::check_envelope(value: &serde_json::Value) -> Result<(), String>`
  - `agent_contract::conformance::check_json_output(stdout: &str) -> Result<(), String>`

- [ ] **Step 1: Write the failing unit tests**

Replace `crates/agent-contract/src/conformance.rs` with:

```rust
//! Checks that a tool keeps the contract. Every tool runs these in its own
//! tests on real output, so the rules cannot drift between tools.

use serde_json::Value;

use crate::envelope::SCHEMA_VERSION;
use crate::error::ContractError;

const PREFIXES: [&str; 3] = ["INPUT_", "TOOL_", "ENV_"];

/// Checks one error against the rules: an upper-case code with a known
/// prefix, a message, and a hint.
pub fn check_error(error: &ContractError) -> Result<(), String> {
    let code = &error.code;
    if code.is_empty() {
        return Err("error code is empty".into());
    }
    let known = PREFIXES.iter().any(|prefix| {
        code.starts_with(prefix) && code.len() > prefix.len() && code != *prefix
    });
    if !known {
        return Err(format!("error code `{code}` must start with one of {PREFIXES:?} and continue with a name"));
    }
    let body_valid = code.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && !code.contains("__")
        && !code.ends_with('_');
    if !body_valid {
        return Err(format!("error code `{code}` must be upper-case words joined by single underscores"));
    }
    if error.message.trim().is_empty() {
        return Err(format!("error `{code}` has an empty message"));
    }
    if error.hint.trim().is_empty() {
        return Err(format!("error `{code}` has an empty hint"));
    }
    Ok(())
}

/// Checks a parsed envelope against the rules: current schema version, and
/// `result` present exactly when `ok` is true and `errors` is empty.
pub fn check_envelope(value: &Value) -> Result<(), String> {
    if value["schema_version"].as_u64() != Some(u64::from(SCHEMA_VERSION)) {
        return Err("schema_version is missing or not the current version".into());
    }
    let Some(ok) = value["ok"].as_bool() else {
        return Err("ok is missing or not a boolean".into());
    };
    let errors = value["errors"].as_array();
    let Some(errors) = errors else {
        return Err("errors is missing or not an array".into());
    };
    let has_result = value.get("result").is_some_and(|r| !r.is_null());
    if ok && (!errors.is_empty() || !has_result) {
        return Err("a successful envelope needs a result and no errors".into());
    }
    if !ok && (errors.is_empty() || has_result) {
        return Err("a failed envelope needs errors and no result".into());
    }
    for error in errors {
        let parsed: ContractError = serde_json::from_value(error.clone())
            .map_err(|_| "errors contains an entry that is not an error".to_string())?;
        check_error(&parsed)?;
    }
    let Some(total_ms) = value["timings"]["total_ms"].as_f64() else {
        return Err("timings.total_ms is missing or not a number".into());
    };
    if !(total_ms >= 0.0) || total_ms.is_nan() {
        return Err("timings.total_ms must be zero or more".into());
    }
    Ok(())
}

/// Checks the raw stdout of a tool run with `--json`: exactly one line that
/// is a valid envelope.
pub fn check_json_output(stdout: &str) -> Result<(), String> {
    let trimmed = stdout.strip_suffix('\n').unwrap_or(stdout);
    if trimmed.contains(['\r', '\n']) {
        return Err("JSON output must be exactly one line".into());
    }
    let value: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("JSON output does not parse: {e}"))?;
    check_envelope(&value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ok_envelope() -> Value {
        json!({"schema_version": 1, "ok": true, "result": {"n": 1}, "errors": [], "timings": {"total_ms": 1.5}})
    }

    fn error(code: &str, hint: &str) -> ContractError {
        ContractError::new(code, "message", hint)
    }

    #[test]
    fn accepts_a_well_formed_error() {
        assert_eq!(check_error(&error("INPUT_PARSE", "fix it")), Ok(()));
    }

    #[test]
    fn rejects_an_unknown_prefix() {
        assert!(check_error(&error("PARSE", "fix it")).is_err());
    }

    #[test]
    fn rejects_a_prefix_without_a_name() {
        assert!(check_error(&error("INPUT_", "fix it")).is_err());
    }

    #[test]
    fn rejects_a_lowercase_code() {
        assert!(check_error(&error("INPUT_parse", "fix it")).is_err());
    }

    #[test]
    fn rejects_an_empty_hint() {
        assert!(check_error(&error("INPUT_PARSE", "   ")).is_err());
    }

    #[test]
    fn accepts_a_well_formed_envelope() {
        assert_eq!(check_envelope(&ok_envelope()), Ok(()));
    }

    #[test]
    fn rejects_a_successful_envelope_with_errors() {
        let mut value = ok_envelope();
        value["errors"] = json!([{"code": "TOOL_X", "message": "m", "hint": "h"}]);
        assert!(check_envelope(&value).is_err());
    }

    #[test]
    fn rejects_a_successful_envelope_without_result() {
        let mut value = ok_envelope();
        value.as_object_mut().unwrap().remove("result");
        assert!(check_envelope(&value).is_err());
    }

    #[test]
    fn rejects_a_failed_envelope_with_a_result() {
        let mut value = ok_envelope();
        value["ok"] = json!(false);
        value["errors"] = json!([{"code": "INPUT_X", "message": "m", "hint": "h"}]);
        assert!(check_envelope(&value).is_err());
    }

    #[test]
    fn rejects_a_failed_envelope_with_an_error_that_breaks_the_rules() {
        let mut value = ok_envelope();
        value["ok"] = json!(false);
        value.as_object_mut().unwrap().remove("result");
        value["errors"] = json!([{"code": "nope", "message": "m", "hint": "h"}]);
        assert!(check_envelope(&value).is_err());
    }

    #[test]
    fn rejects_a_wrong_schema_version() {
        let mut value = ok_envelope();
        value["schema_version"] = json!(2);
        assert!(check_envelope(&value).is_err());
    }

    #[test]
    fn accepts_one_line_of_json_with_a_trailing_newline() {
        let text = format!("{}\n", ok_envelope());
        assert_eq!(check_json_output(&text), Ok(()));
    }

    #[test]
    fn rejects_two_lines_of_output() {
        let text = format!("{}\n{}\n", ok_envelope(), ok_envelope());
        assert!(check_json_output(&text).is_err());
    }
}
```

- [ ] **Step 2: Run the tests to verify the missing rule is reported**

The code above omits the one-line rule on purpose: `check_json_output` parses the text without rejecting extra lines first.

Run: `cargo test -p agent-contract conformance::`
Expected: 1 failed (`rejects_two_lines_of_output`: two concatenated objects are not valid JSON, but the failure message is about parsing rather than about the line count, so the rule is still missing) — if this test happens to pass on your machine, continue anyway; the next step makes the rule explicit. 12 passed.

- [ ] **Step 3: Implement the one-line rule**

Add this check at the start of `check_json_output`, after `trimmed` is computed and before parsing:

```rust
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return Err("JSON output must be exactly one line".into());
    }
```

- [ ] **Step 4: Run the unit tests and verify they pass**

Run: `cargo test -p agent-contract --lib`
Expected: 40 passed, 0 failed (13 in `conformance`, 27 from earlier tasks).

- [ ] **Step 5: Add conformance tests for the binary's real output**

Append to `crates/agent-contract/tests/cli.rs`:

```rust
mod binary_conforms {
    use super::agent_contract;
    use agent_contract::conformance::check_json_output;

    #[test]
    fn schema_output_is_a_valid_envelope() {
        let (_, stdout, _) = agent_contract(&["schema"]);
        assert_eq!(check_json_output(&stdout), Ok(()));
    }

    #[test]
    fn error_schema_output_is_a_valid_envelope() {
        let (_, stdout, _) = agent_contract(&["schema", "--errors"]);
        assert_eq!(check_json_output(&stdout), Ok(()));
    }
}
```

- [ ] **Step 6: Run the tests and verify they pass**

Run: `cargo test -p agent-contract`
Expected: 40 unit tests and 7 integration tests passed (47 total), 0 failed.

- [ ] **Step 7: Check the standard**

Run: `cargo fmt && cargo clippy -p agent-contract --all-targets -- -D warnings`
Expected: exit code 0.

- [ ] **Step 8: Commit**

```bash
git add crates/agent-contract/src/conformance.rs crates/agent-contract/tests/cli.rs
git commit -m "feat(agent-contract): conformance test kit"
```

---

### Task 7: CI, supply chain checks and README

**Files:**
- Create: `.github/workflows/ci.yml`
- Create: `deny.toml`
- Create: `README.md`

**Interfaces:**
- Consumes: everything built above.
- Produces: a CI run that is green on the current tree: format, clippy with warnings denied, tests, dependency advisories and licenses.

- [ ] **Step 1: Write the CI workflow**

Create `.github/workflows/ci.yml`:

```yaml
name: CI

on:
  push:
    branches: [main]
  pull_request:

env:
  CARGO_TERM_COLOR: always

jobs:
  check:
    name: Check
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: rustfmt, clippy
      - uses: Swatinem/rust-cache@v2
      - name: Format
        run: cargo fmt --all --check
      - name: Clippy
        run: cargo clippy --workspace --all-targets -- -D warnings
      - name: Test
        run: cargo test --workspace

  supply-chain:
    name: Supply chain
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: EmbarkStudios/cargo-deny-action@v2
```

- [ ] **Step 2: Write the dependency policy**

Create `deny.toml`:

```toml
# Policy for third-party dependencies. Checked in CI by cargo-deny.

[advisories]
yanked = "deny"

[licenses]
confidence-threshold = 0.8
allow = [
    "MIT",
    "Apache-2.0",
    "Unicode-3.0",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
]

[bans]
multiple-versions = "warn"
```

- [ ] **Step 3: Run the same checks locally**

Run: `cargo install cargo-deny --locked` (skip if already installed), then `cargo deny check`
Expected: `advisories ok`, `licenses ok`, `bans ok`.

If the `licenses` check names a dependency whose license is not in the list, read that license, and add it to `allow` only if it is a permissive open-source license. If it is not permissive, stop and report the crate name instead of adding it.

- [ ] **Step 4: Run the complete check locally**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: exit code 0, 47 tests passed.

- [ ] **Step 5: Write the README**

Create `README.md`:

````markdown
# agent-contract

The shared contract for tools in this workspace that are driven by AI agents.

Every tool built on it behaves the same way, whether it is used as a library, from the command line or through MCP:

- **JSON output.** With `--json`, stdout is exactly one line: a versioned envelope with the result, the errors and the timing.
- **Schema on demand.** Every tool prints the JSON Schema of its outputs, so the schema stays out of the agent's context until it is needed.
- **Errors that say how to fix the problem.** Each error has a stable code, a message, an optional location and a one-sentence `hint`.
- **Exit codes you can branch on.** `0` ok, `1` wrong input, `2` the tool failed, `3` the environment is not set up.
- **Deterministic.** The same input gives the same `result`, on every machine.
- **Headless.** No prompts, no terminal required.

## The envelope

```json
{"schema_version":1,"ok":true,"result":{...},"errors":[],"timings":{"total_ms":4.2}}
```

```json
{"schema_version":1,"ok":false,"errors":[{"code":"INPUT_PARSE","message":"expected a closing brace","location":{"file":"timeline.toml","line":12,"column":3},"hint":"close the table opened on line 9"}],"timings":{"total_ms":1.1}}
```

Error codes are upper-case words joined by underscores. The prefix selects the exit code: `INPUT_` is 1, `ENV_` is 3, everything else is 2.

## Use it in a tool

```rust
use agent_contract::cli::{run, wants_json, JSON_FLAG};
use agent_contract::error::{ContractError, ContractResult};
use agent_contract::exit::Exit;
use std::time::Instant;

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let started = Instant::now();
    let exit = run(
        wants_json(&args),
        started,
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
        greet,
        |name| format!("hello, {name}"),
    );
    std::process::exit(exit.code().into());
}

fn greet() -> ContractResult<String> {
    Err(ContractError::new(
        "INPUT_NAME_MISSING",
        "no name was given",
        "pass the name as the first argument",
    )
    .into())
}
```

Add this to the tool's tests so it keeps the contract:

```rust
let output = std::process::Command::new("my-tool")
    .arg("--json")
    .output()
    .unwrap();
agent_contract::conformance::check_json_output(
    std::str::from_utf8(&output.stdout).unwrap(),
)
.unwrap();
```

## Build and check

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo deny check
```

## Status

Early. The shape of the envelope is versioned and will change only in a compatible way; the rest of the API may still change.
````

- [ ] **Step 6: Commit**

```bash
git add .github/workflows/ci.yml deny.toml README.md
git commit -m "ci: format, clippy, tests and dependency policy"
```

---

### Task 8: Benchmark results format

**Files:**
- Create: `crates/agent-contract/src/benchmark.rs`
- Modify: `crates/agent-contract/src/lib.rs` (add the module and re-exports)
- Modify: `README.md` (add a section on the results file)

**Interfaces:**
- Consumes: `ContractError`, `ContractResult`, `ErrorList` (Task 1).
- Produces:
  - `agent_contract::Role` with variants `Tool`, `Analog` (serialized as `tool`, `analog`)
  - `agent_contract::Contender { name: String, version: String, role: Role }`
  - `agent_contract::Measurement { metric: String, unit: String, value: f64, samples: u32 }`
  - `agent_contract::ContenderResults { contender: Contender, measurements: Vec<Measurement> }`
  - `agent_contract::BenchmarkRun { tool: String, hardware: String, date: String, command: String, results: Vec<ContenderResults> }`
  - `BenchmarkRun::validate(&self) -> ContractResult<()>`, `BenchmarkRun::parse(text: &str) -> ContractResult<Self>`, `BenchmarkRun::to_json(&self) -> serde_json::Result<String>`

- [ ] **Step 1: Write the failing tests**

Create `crates/agent-contract/src/benchmark.rs` with the module below, with `validate` returning `Ok(())` and `parse` returning `Err(ErrorList::default())`.

```rust
//! The shared shape of a benchmark results file.
//!
//! Every tool writes its benchmark results in this shape, so numbers quoted
//! in a README or a release video can always be traced to a committed file
//! that says how it was produced and what it was compared with.

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{ContractError, ContractResult, ErrorList};

/// Whether a row is the measured tool or something it is compared with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Tool,
    Analog,
}

/// One program that was measured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Contender {
    pub name: String,
    pub version: String,
    pub role: Role,
}

/// One measured number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Measurement {
    /// What was measured, in lower-case words joined by underscores, for
    /// example `cold_start` or `tokens_per_edit`.
    pub metric: String,
    /// The unit, for example `ms`, `bytes` or `tokens`.
    pub unit: String,
    /// The value, averaged over `samples` runs.
    pub value: f64,
    /// How many runs were averaged. At least 1.
    pub samples: u32,
}

/// Everything measured for one contender.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ContenderResults {
    pub contender: Contender,
    pub measurements: Vec<Measurement>,
}

/// One benchmark run: the tool and its analogs, measured on one machine, on
/// one day, with one command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BenchmarkRun {
    /// Name of the measured tool.
    pub tool: String,
    /// The machine, described so someone else can compare, for example
    /// `Apple M3 Pro, 12 cores, 36 GB`.
    pub hardware: String,
    /// The day of the run, as `YYYY-MM-DD`.
    pub date: String,
    /// The command that produced this file.
    pub command: String,
    /// Exactly one entry with role `tool`, and at least one with role `analog`.
    pub results: Vec<ContenderResults>,
}

impl BenchmarkRun {
    /// Checks the run against the rules. Reports every problem found.
    pub fn validate(&self) -> ContractResult<()> {
        Ok(())
    }

    /// Reads a results file.
    pub fn parse(text: &str) -> ContractResult<Self> {
        Err(ErrorList::default())
    }

    /// The run as one JSON line.
    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measurement(metric: &str, value: f64) -> Measurement {
        Measurement {
            metric: metric.into(),
            unit: "ms".into(),
            value,
            samples: 5,
        }
    }

    fn contender(name: &str, role: Role) -> Contender {
        Contender {
            name: name.into(),
            version: "1.0.0".into(),
            role,
        }
    }

    fn valid() -> BenchmarkRun {
        BenchmarkRun {
            tool: "reel".into(),
            hardware: "Apple M3 Pro, 12 cores".into(),
            date: "2026-12-21".into(),
            command: "cargo bench --bench render".into(),
            results: vec![
                ContenderResults {
                    contender: contender("reel", Role::Tool),
                    measurements: vec![measurement("cold_start", 12.0)],
                },
                ContenderResults {
                    contender: contender("remotion", Role::Analog),
                    measurements: vec![measurement("cold_start", 900.0)],
                },
            ],
        }
    }

    #[test]
    fn accepts_a_valid_run() {
        assert_eq!(valid().validate(), Ok(()));
    }

    #[test]
    fn rejects_an_empty_command() {
        let mut run = valid();
        run.command = "  ".into();
        let errors = run.validate().unwrap_err();
        assert_eq!(errors.0.len(), 1);
        assert_eq!(errors.0[0].code, "INPUT_BENCH_EMPTY");
    }

    #[test]
    fn rejects_a_date_in_the_wrong_form() {
        let mut run = valid();
        run.date = "21.12.2026".into();
        assert_eq!(run.validate().unwrap_err().0[0].code, "INPUT_BENCH_DATE");
    }

    #[test]
    fn rejects_two_tool_rows() {
        let mut run = valid();
        run.results[1].contender.role = Role::Tool;
        assert_eq!(run.validate().unwrap_err().0[0].code, "INPUT_BENCH_TOOL_COUNT");
    }

    #[test]
    fn rejects_a_run_without_an_analog() {
        let mut run = valid();
        run.results.truncate(1);
        assert_eq!(run.validate().unwrap_err().0[0].code, "INPUT_BENCH_NO_ANALOG");
    }

    #[test]
    fn rejects_a_negative_value() {
        let mut run = valid();
        run.results[0].measurements[0].value = -1.0;
        assert_eq!(run.validate().unwrap_err().0[0].code, "INPUT_BENCH_VALUE");
    }

    #[test]
    fn rejects_zero_samples() {
        let mut run = valid();
        run.results[0].measurements[0].samples = 0;
        assert_eq!(run.validate().unwrap_err().0[0].code, "INPUT_BENCH_SAMPLES");
    }

    #[test]
    fn rejects_an_analog_measured_on_other_metrics() {
        let mut run = valid();
        run.results[1].measurements[0].metric = "warm_start".into();
        assert_eq!(run.validate().unwrap_err().0[0].code, "INPUT_BENCH_METRICS");
    }

    #[test]
    fn reports_every_problem_in_one_pass() {
        let mut run = valid();
        run.hardware = String::new();
        run.results[1].measurements[0].samples = 0;
        assert_eq!(run.validate().unwrap_err().0.len(), 2);
    }

    #[test]
    fn parse_turns_broken_json_into_an_input_error() {
        let errors = BenchmarkRun::parse("{not json").unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_BENCH_PARSE");
    }

    #[test]
    fn json_round_trips_and_is_deterministic() {
        let run = valid();
        let text = run.to_json().unwrap();
        assert_eq!(BenchmarkRun::parse(&text).unwrap(), run);
        assert_eq!(run.to_json().unwrap(), text);
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p agent-contract benchmark::`
Expected: 10 failed, 1 passed. Only `accepts_a_valid_run` passes, because the `validate` stub returns `Ok(())`. Every test that expects an error fails, and the round trip fails because the `parse` stub never returns a run.

- [ ] **Step 3: Implement validation, parsing and serialization**

Replace the three method bodies in `impl BenchmarkRun` with:

```rust
    /// Checks the run against the rules. Reports every problem found.
    pub fn validate(&self) -> ContractResult<()> {
        let mut errors = ErrorList::default();

        for (field, value) in [
            ("tool", &self.tool),
            ("hardware", &self.hardware),
            ("date", &self.date),
            ("command", &self.command),
        ] {
            if value.trim().is_empty() {
                errors.push(ContractError::new(
                    "INPUT_BENCH_EMPTY",
                    format!("`{field}` is empty"),
                    format!("fill in `{field}`; it is required so the result can be reproduced"),
                ));
            }
        }

        let date = self.date.as_bytes();
        let date_is_well_formed = date.len() == 10
            && date[4] == b'-'
            && date[7] == b'-'
            && date
                .iter()
                .enumerate()
                .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit());
        if !date_is_well_formed {
            errors.push(ContractError::new(
                "INPUT_BENCH_DATE",
                "`date` is not in YYYY-MM-DD form",
                "write the day of the run as YYYY-MM-DD",
            ));
        }

        if self.results.is_empty() {
            errors.push(ContractError::new(
                "INPUT_BENCH_NO_RESULTS",
                "`results` is empty",
                "add one entry for the tool and one for each analog",
            ));
        }

        let tool_rows = self
            .results
            .iter()
            .filter(|row| row.contender.role == Role::Tool)
            .count();
        if tool_rows != 1 {
            errors.push(ContractError::new(
                "INPUT_BENCH_TOOL_COUNT",
                format!("`results` has {tool_rows} entries with role `tool`, expected exactly 1"),
                "mark the measured tool with role `tool` and every comparison target with role `analog`",
            ));
        }

        let analog_rows = self
            .results
            .iter()
            .filter(|row| row.contender.role == Role::Analog)
            .count();
        if analog_rows == 0 {
            errors.push(ContractError::new(
                "INPUT_BENCH_NO_ANALOG",
                "`results` has no entry with role `analog`",
                "add at least one program to compare the tool with",
            ));
        }

        let tool_metrics: Option<BTreeSet<(String, String)>> = self
            .results
            .iter()
            .find(|row| row.contender.role == Role::Tool)
            .map(|row| {
                row.measurements
                    .iter()
                    .map(|m| (m.metric.clone(), m.unit.clone()))
                    .collect()
            });

        for row in &self.results {
            let name = &row.contender.name;
            if row.measurements.is_empty() {
                errors.push(ContractError::new(
                    "INPUT_BENCH_NO_MEASUREMENTS",
                    format!("`{name}` has no measurements"),
                    "add at least one measurement, or remove the entry",
                ));
            }
            for m in &row.measurements {
                if m.metric.trim().is_empty() || m.unit.trim().is_empty() {
                    errors.push(ContractError::new(
                        "INPUT_BENCH_EMPTY",
                        format!("a measurement of `{name}` has an empty metric or unit"),
                        "give every measurement a metric and a unit",
                    ));
                }
                if !m.value.is_finite() || m.value < 0.0 {
                    errors.push(ContractError::new(
                        "INPUT_BENCH_VALUE",
                        format!("value of `{}` for `{name}` must be zero or more", m.metric),
                        "check the benchmark script; a negative or non-finite average is a bug",
                    ));
                }
                if m.samples == 0 {
                    errors.push(ContractError::new(
                        "INPUT_BENCH_SAMPLES",
                        format!("`{}` for `{name}` was averaged over 0 runs", m.metric),
                        "run the benchmark at least once and record the number of runs",
                    ));
                }
            }
            if let Some(reference) = &tool_metrics {
                let metrics: BTreeSet<(String, String)> = row
                    .measurements
                    .iter()
                    .map(|m| (m.metric.clone(), m.unit.clone()))
                    .collect();
                if row.contender.role == Role::Analog && &metrics != reference {
                    errors.push(ContractError::new(
                        "INPUT_BENCH_METRICS",
                        format!("`{name}` was measured on different metrics than the tool"),
                        "measure the same metrics with the same units for every contender",
                    ));
                }
            }
        }

        if errors.0.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Reads a results file.
    pub fn parse(text: &str) -> ContractResult<Self> {
        serde_json::from_str(text).map_err(|_| {
            ErrorList::one(ContractError::new(
                "INPUT_BENCH_PARSE",
                "the results file is not a valid benchmark run",
                "regenerate the file with the benchmark script instead of editing it by hand",
            ))
        })
    }

    /// The run as one JSON line.
    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string(self)
    }
```

- [ ] **Step 4: Register the module**

Add to `crates/agent-contract/src/lib.rs`, with the other modules:

```rust
pub mod benchmark;
```

and with the other re-exports:

```rust
pub use benchmark::{BenchmarkRun, Contender, ContenderResults, Measurement, Role};
```

Add a paragraph to the module doc comment at the top of `lib.rs`, after the existing sentences:

```rust
//!
//! Benchmark results are written in one shared shape ([`BenchmarkRun`]), so a
//! number quoted in a README or a video can be traced to how it was measured.
```

- [ ] **Step 5: Run the tests and verify they pass**

Run: `cargo test -p agent-contract`
Expected: 51 unit tests and 7 integration tests passed (58 total), 0 failed.

- [ ] **Step 6: Check the standard**

Run: `cargo fmt && cargo clippy -p agent-contract --all-targets -- -D warnings`
Expected: exit code 0.

- [ ] **Step 7: Document the results file**

Insert this section in `README.md` before `## Build and check`:

````markdown
## Benchmark results

Every tool writes benchmark results in one shared shape, so a number quoted in a README or a release video can be traced to a file that says how it was measured and what it was compared with.

```json
{"tool":"reel","hardware":"Apple M3 Pro, 12 cores","date":"2026-12-21","command":"cargo bench --bench render","results":[{"contender":{"name":"reel","version":"0.1.0","role":"tool"},"measurements":[{"metric":"cold_start","unit":"ms","value":12.0,"samples":5}]},{"contender":{"name":"remotion","version":"4.0.0","role":"analog"},"measurements":[{"metric":"cold_start","unit":"ms","value":900.0,"samples":5}]}]}
```

A file is valid when:

- `tool`, `hardware`, `date` (`YYYY-MM-DD`) and `command` are filled in.
- Exactly one entry in `results` has role `tool`, and at least one has role `analog`.
- Every analog reports the same metrics with the same units as the tool.
- Every value is zero or more and was averaged over at least one run.

Check a file:

```rust
agent_contract::BenchmarkRun::parse(&text)?.validate()?;
```

````

- [ ] **Step 8: Commit**

```bash
git add crates/agent-contract/src/benchmark.rs crates/agent-contract/src/lib.rs README.md
git commit -m "feat(agent-contract): benchmark results format with validation"
```

---

## Self-review

**Spec coverage (section 4):** JSON envelope with schema version (Task 3); schema command (Task 5); errors with code, message, location, hint (Task 1); exit codes (Task 2); determinism (no randomness, `same_input_gives_the_same_json`); headless (no prompts anywhere in the plan); MCP surface — not in this crate: the contract crate has no MCP server of its own; the first real server is built with `reel` in its own plan; conformance kit (Task 6). Section 8: clippy and `cargo-deny` (Task 7); `cargo-semver-checks` needs a published crate and belongs to the `ship` plan. Section 9: budget enforcement belongs to the `ship check` stage; the benchmark results format (Task 8) is what that stage checks.

**Not in this plan, by design:** the `LICENSE` file (license unconfirmed), remotes and the first push (no repositories exist yet).
