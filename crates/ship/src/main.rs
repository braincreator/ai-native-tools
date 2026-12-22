//! The `ship` command line: `check` and `build` run their stages; the later
//! stages of the pipeline answer `TOOL_NOT_IMPLEMENTED`. With `--json`,
//! stdout is exactly one envelope, checked against the contract by the
//! conformance kit in the tests.

use std::ffi::OsString;
use std::io::{self, Write};
use std::time::Instant;

use agent_contract::cli::{run, wants_json};
use agent_contract::error::{ContractError, ErrorList};
use agent_contract::exit::Exit;

use ship::load;
use ship::manifest::{BudgetReport, LoadInfo, RunResult, Verdict};
use ship::stage::Flags;
use ship::{PIPELINE_STAGES, run_command_named};

const USAGE: &str = "Usage: ship <COMMAND> [FLAGS]\n\nCommands:\n  check [--only <step>] [--with-benchmarks]\n      fmt, clippy, tests, the WASM check, cargo-deny; with --with-benchmarks\n      the budget gate over the committed results files\n  build\n      the release binaries of the workspace tools, content-addressed\n  release | demo | video | posts | gate | publish\n      designed, not implemented in this stage of ship\n  --help                       Show this help\n  --version                    Show the version\n\nFlags:\n  --json                       One JSON envelope on stdout";

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let started = Instant::now();
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();

    let exit = match parse(&args) {
        Ok(Invocation::Help) => {
            let _ = writeln!(stdout, "{USAGE}");
            Exit::Ok
        }
        Ok(Invocation::Version) => {
            let _ = writeln!(stdout, "{}", env!("CARGO_PKG_VERSION"));
            Exit::Ok
        }
        Ok(Invocation::Stage(stage, flags)) => run(
            wants_json(&args),
            started,
            &mut stdout,
            &mut stderr,
            || run_command_named(stage, flags),
            human,
        ),
        Err(errors) => {
            // A wrong invocation answers like any other failure: through the
            // same output path, so --json still prints one envelope.
            run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || Err::<RunResult, ErrorList>(errors),
                |_| unreachable!(),
            )
        }
    };

    std::process::exit(exit.code().into());
}

/// What the arguments ask for.
#[derive(Debug)]
enum Invocation {
    Help,
    Version,
    /// One of the pipeline stages and the flags for it.
    Stage(&'static str, Flags),
}

fn parse(args: &[OsString]) -> Result<Invocation, ErrorList> {
    let json_flag = OsString::from("--json");
    let mut rest: Vec<&OsString> = args.iter().filter(|arg| *arg != &json_flag).collect();
    let Some(command_arg) = rest.first() else {
        return Err(usage_error("no command given", "run `ship --help`"));
    };
    // Same words for a non-UTF-8 argument wherever it stands: in command
    // position or after a flag.
    let Some(command) = command_arg.to_str() else {
        return Err(usage_error(
            "an argument is not valid UTF-8",
            "pass flags as UTF-8 text",
        ));
    };
    rest.remove(0);
    if command == "--help" || command == "-h" {
        return Ok(Invocation::Help);
    }
    if command == "--version" || command == "-V" {
        return Ok(Invocation::Version);
    }
    // The stage name is the static one from the table, so it lives as long
    // as the invocation.
    let Some(stage_name) = PIPELINE_STAGES
        .iter()
        .copied()
        .find(|name| *name == command)
    else {
        return Err(usage_error(
            &format!("`{command}` is not a command of ship"),
            &format!("choose one of: {}", PIPELINE_STAGES.join(", ")),
        ));
    };
    match stage_name {
        "check" => Ok(Invocation::Stage("check", check_flags(&rest)?)),
        "build" => {
            if let Some(arg) = rest.first() {
                return Err(usage_error(
                    &format!(
                        "`{}` is not an argument of ship build",
                        arg.to_string_lossy()
                    ),
                    "ship build takes no arguments",
                ));
            }
            Ok(Invocation::Stage("build", Flags::default()))
        }
        stub => Ok(Invocation::Stage(stub, Flags::default())),
    }
}

/// The flags of `ship check`: `--only <step>` at most once, `--with-benchmarks`.
fn check_flags(args: &[&OsString]) -> Result<Flags, ErrorList> {
    let mut flags = Flags::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].to_str() {
            Some("--only") => {
                if flags.only.is_some() {
                    return Err(usage_error(
                        "--only is given twice",
                        "give --only at most once",
                    ));
                }
                let Some(value) = args.get(index + 1).and_then(|v| v.to_str()) else {
                    return Err(usage_error(
                        "--only needs a step name",
                        "for example: ship check --only fmt",
                    ));
                };
                flags.only = Some(value.to_string());
                index += 2;
            }
            Some("--with-benchmarks") => {
                flags.with_benchmarks = true;
                index += 1;
            }
            Some(other) => {
                return Err(usage_error(
                    &format!("`{other}` is not a flag of ship check"),
                    "the flags are --only <step> and --with-benchmarks",
                ));
            }
            None => {
                return Err(usage_error(
                    "an argument is not valid UTF-8",
                    "pass flags as UTF-8 text",
                ));
            }
        }
    }
    Ok(flags)
}

fn usage_error(message: &str, hint: &str) -> ErrorList {
    ErrorList::one(ContractError::new("INPUT_USAGE", message, hint))
}

/// The human output: one line per stage, one per budget verdict, one per
/// artifact. No colors, no table: plain text a log file keeps forever.
fn human(result: &RunResult) -> String {
    let mut lines = vec![format!("run {}", result.run_id)];
    for stage in &result.stages {
        let state = if stage.cached {
            "cached"
        } else if stage.ok {
            "ok"
        } else {
            "failed"
        };
        lines.push(format!(
            "{}  {}  {} ms  {}",
            stage.stage, state, stage.duration_ms, stage.dir
        ));
        if let Some(budgets) = &stage.budgets {
            lines.push(load_line(&budgets.load));
            for entry in &budgets.entries {
                lines.push(format!("  {}", budget_line(entry)));
            }
        }
        for note in &stage.notes {
            lines.push(format!("note: {note}"));
        }
    }
    for artifact in &result.artifacts {
        lines.push(format!(
            "{}  {} bytes  sha256:{}",
            artifact.path, artifact.size, artifact.sha256
        ));
    }
    lines.join("\n")
}

/// The load line: both readings, named, with the verdict they allow.
fn load_line(info: &LoadInfo) -> String {
    if info.trusted {
        format!(
            "load {} before and {} after on {} cores — quiet at both ends; the measurement can be trusted",
            load::describe_reading(info.before),
            load::describe_reading(info.after),
            load::describe_cores(info.cores)
        )
    } else {
        format!(
            "load {} before and {} after on {} cores — not trusted (it needs the machine quiet before and after the benches); the measurement is repeated on the next run",
            load::describe_reading(info.before),
            load::describe_reading(info.after),
            load::describe_cores(info.cores)
        )
    }
}

fn budget_line(entry: &BudgetReport) -> String {
    let verdict = match entry.verdict {
        Verdict::Within => "within".to_string(),
        Verdict::Regression => "REGRESSION".to_string(),
        Verdict::AlreadyOutside => "already outside".to_string(),
        Verdict::WorseMiss => "REGRESSION (worse than the recorded miss)".to_string(),
        Verdict::NoBudget => "not enforced".to_string(),
    };
    let budget = entry
        .budget
        .map(|b| format!(" budget {b} {}", entry.unit))
        .unwrap_or_default();
    format!(
        "{} {}: {} {}{} — {verdict}",
        entry.tool, entry.metric, entry.measured, entry.unit, budget
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arg(text: &str) -> OsString {
        OsString::from(text)
    }

    #[test]
    fn a_full_invocation_parses() {
        let invocation = parse(&[arg("check")]).unwrap();
        match invocation {
            Invocation::Stage("check", flags) => {
                assert_eq!(flags, Flags::default());
            }
            _ => panic!("expected the check stage"),
        }
    }

    #[test]
    fn the_json_flag_is_accepted_anywhere() {
        let invocation = parse(&[arg("--json"), arg("check"), arg("--only"), arg("fmt")]).unwrap();
        match invocation {
            Invocation::Stage("check", flags) => {
                assert_eq!(flags.only.as_deref(), Some("fmt"));
            }
            _ => panic!("expected the check stage"),
        }
        assert!(wants_json(&[arg("--json"), arg("check")]));
    }

    #[test]
    fn with_benchmarks_and_only_parse() {
        let invocation = parse(&[
            arg("check"),
            arg("--with-benchmarks"),
            arg("--only"),
            arg("budgets"),
        ])
        .unwrap();
        match invocation {
            Invocation::Stage("check", flags) => {
                assert!(flags.with_benchmarks);
                assert_eq!(flags.only.as_deref(), Some("budgets"));
            }
            _ => panic!("expected the check stage"),
        }
    }

    #[test]
    fn a_doubled_only_is_a_usage_error() {
        let errors = parse(&[
            arg("check"),
            arg("--only"),
            arg("fmt"),
            arg("--only"),
            arg("test"),
        ])
        .unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_USAGE");
        assert_eq!(errors.0[0].exit(), Exit::Input);
    }

    #[test]
    fn an_unknown_command_is_a_usage_error_naming_the_stages() {
        let errors = parse(&[arg("fly")]).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_USAGE");
        assert!(errors.0[0].hint.contains("check, build, release"));
    }

    #[test]
    fn a_stub_stage_parses_and_is_dispatched() {
        let invocation = parse(&[arg("video")]).unwrap();
        match invocation {
            Invocation::Stage("video", _) => {}
            _ => panic!("expected the video stub"),
        }
    }

    #[test]
    fn build_rejects_arguments() {
        let errors = parse(&[arg("build"), arg("extra")]).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_USAGE");
    }

    #[test]
    fn help_and_version_parse() {
        assert!(matches!(parse(&[arg("--help")]), Ok(Invocation::Help)));
        assert!(matches!(
            parse(&[arg("--version")]),
            Ok(Invocation::Version)
        ));
    }

    #[test]
    #[cfg(unix)]
    fn a_non_utf8_argument_says_so_in_command_position() {
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(vec![0xff, b'o', b'o']);
        let errors = parse(&[bad]).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_USAGE");
        // The same words the flag path uses, so an agent fixes one way.
        assert_eq!(errors.0[0].message, "an argument is not valid UTF-8");
        assert_eq!(errors.0[0].hint, "pass flags as UTF-8 text");
    }

    #[test]
    fn the_human_output_names_stages_verdicts_and_artifacts() {
        let result = RunResult {
            run_id: "1a2b3c4".into(),
            stages: vec![ship::manifest::StageRun {
                stage: "check".into(),
                ok: true,
                cached: false,
                duration_ms: 12.5,
                dir: ".ship/cache/check/abc".into(),
                budgets: None,
                notes: Vec::new(),
            }],
            artifacts: vec![ship::manifest::Artifact {
                name: "brain-rt".into(),
                path: "target/release/brain-rt".into(),
                sha256: "beef".into(),
                size: 8,
            }],
        };
        let text = human(&result);
        assert!(text.contains("run 1a2b3c4"));
        assert!(text.contains("check  ok  12.5 ms  .ship/cache/check/abc"));
        assert!(text.contains("target/release/brain-rt  8 bytes  sha256:beef"));
    }

    #[test]
    fn the_human_budget_line_speaks_plainly() {
        let entry = BudgetReport {
            tool: "brain-rt".into(),
            metric: "rule_engine_scan_median".into(),
            unit: "ns".into(),
            measured: 1500.0,
            budget: Some(1000.0),
            recorded: Some(1500.0),
            verdict: Verdict::AlreadyOutside,
            note: String::new(),
        };
        let line = budget_line(&entry);
        assert_eq!(
            line,
            "brain-rt rule_engine_scan_median: 1500 ns budget 1000 ns — already outside"
        );
        let load = load_line(&LoadInfo {
            before: Some(39.72),
            after: Some(45.0),
            cores: Some(16),
            trusted: false,
        });
        assert!(load.contains("39.72"));
        assert!(load.contains("45.00"));
        assert!(load.contains("not trusted"));
        assert!(load.contains("repeated on the next run"));
        let quiet = load_line(&LoadInfo {
            before: Some(2.0),
            after: Some(3.5),
            cores: Some(16),
            trusted: true,
        });
        assert!(quiet.contains("quiet at both ends"), "{quiet}");
        let unreadable = load_line(&LoadInfo {
            before: None,
            after: None,
            cores: None,
            trusted: false,
        });
        assert!(unreadable.contains("unreadable"), "{unreadable}");
    }
}
