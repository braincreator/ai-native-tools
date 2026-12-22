//! `agent-contract schema`: prints the schema of the contract's outputs.

use std::ffi::OsString;
use std::io::{self, Write};
use std::time::Instant;

use agent_contract::cli::run;
use agent_contract::error::ContractResult;
use agent_contract::exit::Exit;
use agent_contract::schema::{error_schema, output_schema};

const USAGE: &str = "Usage: agent-contract <COMMAND>\n\nCommands:\n  schema [--errors] [--json]  Print the JSON Schema of the outputs\n  --help                      Show this help\n  --version                   Show the version";

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let started = Instant::now();
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();

    let exit = match args.first().and_then(|a| a.to_str()) {
        Some("schema") => match schema_flags(&args[1..]) {
            Some((only_errors, _json)) => run(
                // The schema is data, so the output is always the JSON
                // envelope; `--json` is accepted so the usual flag does not
                // break the command.
                true,
                started,
                &mut stdout,
                &mut stderr,
                || schema_command(only_errors),
                serde_json::Value::to_string,
            ),
            None => {
                let _ = writeln!(stderr, "{USAGE}");
                Exit::Input
            }
        },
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

/// Reads the flags after `schema`. The only ones are `--errors` and `--json`,
/// each at most once; anything else, including a repeated flag, is a mistake
/// the caller should hear about instead of a silently different schema.
fn schema_flags(args: &[OsString]) -> Option<(bool, bool)> {
    let mut only_errors = false;
    let mut json = false;
    for arg in args {
        match arg.to_str() {
            Some("--errors") if !only_errors => only_errors = true,
            Some("--json") if !json => json = true,
            _ => return None,
        }
    }
    Some((only_errors, json))
}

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
