//! `artboard`: checks a design file and exports it, for people and for AI
//! agents. This binary is the adapter around `artboard-core`, which does no
//! input or output of its own: here the design, the fonts and the images
//! are read, the SVG and the PNG are written, and every problem is
//! reported in the `agent-contract` shape — JSON with `--json`, text
//! otherwise, exit code by error class. The commands themselves live in
//! `commands`, so a later MCP server binds to the same functions.

use std::ffi::OsString;
use std::io::{self, Write};
use std::time::Instant;

use agent_contract::cli::{JSON_FLAG, run, wants_json};
use agent_contract::exit::Exit;
use artboard::agent_card::AGENT_CARD;
use artboard::commands::{self, InspectArgs, LintArgs, PngArgs, SchemaKind, SvgArgs};

const USAGE: &str = "\
Usage: artboard <COMMAND> [FLAGS]

Commands:
  lint <design> [--strict]
      Parse, resolve, validate, lay out and check the design; `ok`, or one
      line per finding. Exit 1 when an error finding exists; --strict makes
      warnings exit 1 too
  inspect <design> [--frame <id>]
      The resolved geometry in numbers: every item's id, type and box
  svg <design> [--frame <id>] [--out <path>] [--force]
      The native export: one SVG file with --frame, or one SVG per frame
      named <frame-id>.svg in the --out directory (default: beside the
      design)
  png <design> [--frame <id>] [--scale <fraction>] [--out <png>] [--force]
      A raster preview through the same core; --scale is a fraction above 0
      and at most 1
  schema [--file | --lint | --inspect | --svg | --png]
      The JSON Schema of the design file, or of a command's result
  --agent-card
      Print the agent card: when to use artboard, the commands that cover most
      cases, the mistakes to avoid, and how to get a schema

Flags:
  --json     Print one JSON envelope on stdout instead of text
  --help     Show this help
  --version  Show the version";

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let started = Instant::now();
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();

    let exit = match args.first().and_then(|a| a.to_str()) {
        Some("lint") => match design_arg(&args[1..], &["--strict"]) {
            Some((path, strict)) => {
                // The findings are the result, not envelope errors; the
                // exit verdict of the report is applied after the run,
                // which alone decides the envelope's own error exit.
                let mut verdict = Exit::Ok;
                let exit = run(
                    wants_json(&args),
                    started,
                    &mut stdout,
                    &mut stderr,
                    || {
                        commands::lint_command(&LintArgs {
                            path: path.clone(),
                            strict,
                        })
                        .inspect(|report| {
                            if commands::lint_fails(report, strict) {
                                verdict = Exit::Input;
                            }
                        })
                    },
                    human_lint,
                );
                promote(exit, verdict)
            }
            None => rejected(&mut stderr),
        },
        Some("inspect") => match inspect_args(&args[1..]) {
            Some(parsed) => run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || commands::inspect_command(&parsed),
                human_inspect,
            ),
            None => rejected(&mut stderr),
        },
        Some("svg") => match svg_args(&args[1..]) {
            Some(parsed) => run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || commands::export_svg(&parsed),
                |result: &artboard_core::SvgResult| {
                    result
                        .files
                        .iter()
                        .map(|file| file.path.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                },
            ),
            None => rejected(&mut stderr),
        },
        Some("png") => match png_args(&args[1..]) {
            Some(parsed) => run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || commands::export_png(&parsed),
                |result: &artboard_core::PngResult| {
                    format!("{} ({}x{})", result.path, result.width, result.height)
                },
            ),
            None => rejected(&mut stderr),
        },
        Some("schema") => match schema_kind(&args[1..]) {
            Some(kind) => run(
                // The schema is data, so the output is always the JSON
                // envelope; `--json` is accepted so the usual flag does not
                // break the command.
                true,
                started,
                &mut stdout,
                &mut stderr,
                || commands::schema_command(kind),
                serde_json::Value::to_string,
            ),
            None => rejected(&mut stderr),
        },
        Some("--agent-card") => {
            // The card is printed unchanged, exactly as the file holds it.
            let _ = write!(stdout, "{AGENT_CARD}");
            Exit::Ok
        }
        Some("--help") | Some("-h") => {
            let _ = writeln!(stdout, "{USAGE}");
            Exit::Ok
        }
        Some("--version") | Some("-V") => {
            let _ = writeln!(stdout, "{}", env!("CARGO_PKG_VERSION"));
            Exit::Ok
        }
        _ => rejected(&mut stderr),
    };

    std::process::exit(exit.code().into());
}

/// A command's verdict, promoted over the run's own exit when the run
/// succeeded: a clean envelope with error findings still exits 1.
fn promote(run_exit: Exit, verdict: Exit) -> Exit {
    match run_exit {
        Exit::Ok => verdict,
        other => other,
    }
}

/// Usage on stderr, nothing on stdout, exit 1: the same answer
/// `agent-contract` gives an unknown command or flag.
fn rejected(stderr: &mut dyn Write) -> Exit {
    let _ = writeln!(stderr, "{USAGE}");
    Exit::Input
}

/// The text for a person: `ok` when clean, one line per finding otherwise,
/// then the hint, the order the report states.
fn human_lint(report: &artboard_core::LintReport) -> String {
    if report.findings.is_empty() {
        return "ok".to_owned();
    }
    let mut out = String::new();
    for finding in &report.findings {
        out.push_str(&format!(
            "{} {}: {}\n  hint: {}\n",
            severity(finding.severity),
            finding.rule,
            finding.message,
            finding.hint
        ));
    }
    out.trim_end().to_owned()
}

fn severity(severity: artboard_core::Severity) -> &'static str {
    match severity {
        artboard_core::Severity::Error => "error",
        artboard_core::Severity::Warning => "warning",
    }
}

/// The text for a person: one line that says what the design resolves to.
fn human_inspect(result: &artboard_core::InspectResult) -> String {
    let mut out = String::new();
    for frame in &result.frames {
        out.push_str(&format!(
            "frame {} {}x{}, {} items\n",
            frame.id,
            frame.width,
            frame.height,
            frame.items.len()
        ));
        for item in &frame.items {
            out.push_str(&format!(
                "  {} {}: x {} y {} w {} h {}\n",
                item.kind, item.name, item.x, item.y, item.w, item.h
            ));
            if let Some(lines) = item.lines {
                out.push_str(&format!("    {lines} lines\n"));
            }
        }
    }
    out.trim_end().to_owned()
}

/// The one positional argument of a command that takes only the design
/// path and boolean flags: the path. `--json` belongs to `run`; anything
/// else is a mistake, not an option.
fn design_arg(args: &[OsString], flags: &[&str]) -> Option<(String, bool)> {
    let mut path = None;
    let mut set: Vec<&str> = Vec::new();
    for arg in args {
        match arg.to_str() {
            Some(JSON_FLAG) => {}
            Some(text) if flags.contains(&text) => {
                if set.contains(&text) {
                    return None;
                }
                set.push(text);
            }
            Some(text) if text.starts_with('-') => return None,
            Some(text) if path.is_none() => path = Some(text.to_owned()),
            _ => return None,
        }
    }
    let path = path?;
    let strict = set.contains(&"--strict");
    Some((path, strict))
}

/// The parsed arguments of `inspect`, `svg` and `png`: every flag is at
/// most once; `--frame` and `--out` and `--scale` take values.
struct CommandArgs {
    path: String,
    frame: Option<String>,
    out: Option<String>,
    scale: Option<String>,
    force: bool,
}

fn command_args(
    args: &[OsString],
    value_flags: &[&str],
    bool_flags: &[&str],
) -> Option<CommandArgs> {
    let mut parsed = CommandArgs {
        path: String::new(),
        frame: None,
        out: None,
        scale: None,
        force: false,
    };
    let mut index = 0;
    while index < args.len() {
        let text = args[index].to_str()?;
        index += 1;
        match text {
            JSON_FLAG => {}
            "--force" if bool_flags.contains(&"--force") && !parsed.force => parsed.force = true,
            flag if value_flags.contains(&flag) => {
                let value = args.get(index)?;
                // A value that reads as a flag is a mistake, not an
                // argument; otherwise `--out --json` would silently swallow
                // the flag.
                if value.to_str().is_some_and(|text| text.starts_with("--")) {
                    return None;
                }
                let value = value.to_str()?.to_owned();
                index += 1;
                match flag {
                    "--frame" if parsed.frame.is_none() => parsed.frame = Some(value),
                    "--out" if parsed.out.is_none() => parsed.out = Some(value),
                    "--scale" if parsed.scale.is_none() => parsed.scale = Some(value),
                    _ => return None, // the flag was already given
                }
            }
            text if text.starts_with('-') => return None,
            text if parsed.path.is_empty() => parsed.path = text.to_owned(),
            _ => return None, // a second positional argument
        }
    }
    if parsed.path.is_empty() {
        None
    } else {
        Some(parsed)
    }
}

fn inspect_args(args: &[OsString]) -> Option<InspectArgs> {
    let parsed = command_args(args, &["--frame"], &[])?;
    Some(InspectArgs {
        path: parsed.path,
        frame: parsed.frame,
    })
}

fn svg_args(args: &[OsString]) -> Option<SvgArgs> {
    let parsed = command_args(args, &["--frame", "--out"], &["--force"])?;
    Some(SvgArgs {
        path: parsed.path,
        frame: parsed.frame,
        out: parsed.out,
        force: parsed.force,
    })
}

fn png_args(args: &[OsString]) -> Option<PngArgs> {
    let parsed = command_args(args, &["--frame", "--out", "--scale"], &["--force"])?;
    Some(PngArgs {
        path: parsed.path,
        frame: parsed.frame,
        // The scale arrives as text and is checked in the command, where
        // the design file's name locates the error.
        scale: parsed.scale,
        out: parsed.out,
        force: parsed.force,
    })
}

/// Which schema `artboard schema` prints. The flags are mutually exclusive
/// and each is at most once.
fn schema_kind(args: &[OsString]) -> Option<SchemaKind> {
    let mut kind = SchemaKind::File;
    let mut chosen = false;
    for arg in args {
        match arg.to_str() {
            Some(JSON_FLAG) => {}
            Some("--file") if !chosen => {
                kind = SchemaKind::File;
                chosen = true;
            }
            Some("--lint") if !chosen => {
                kind = SchemaKind::Lint;
                chosen = true;
            }
            Some("--inspect") if !chosen => {
                kind = SchemaKind::Inspect;
                chosen = true;
            }
            Some("--svg") if !chosen => {
                kind = SchemaKind::Svg;
                chosen = true;
            }
            Some("--png") if !chosen => {
                kind = SchemaKind::Png;
                chosen = true;
            }
            _ => return None,
        }
    }
    Some(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lint_verdict_depends_on_severity_and_strictness() {
        fn report(severities: &[artboard_core::Severity]) -> artboard_core::LintReport {
            artboard_core::LintReport {
                rules_version: 1,
                clean: severities.is_empty(),
                notes: Vec::new(),
                suppressed: Default::default(),
                findings: severities
                    .iter()
                    .map(|severity| artboard_core::Finding {
                        rule: "overlap".to_owned(),
                        severity: *severity,
                        frame: "poster".to_owned(),
                        items: vec!["a".to_owned()],
                        message: "m".to_owned(),
                        hint: "h".to_owned(),
                    })
                    .collect(),
            }
        }
        assert!(!commands::lint_fails(&report(&[]), false));
        assert!(!commands::lint_fails(
            &report(&[artboard_core::Severity::Warning]),
            false
        ));
        assert!(commands::lint_fails(
            &report(&[artboard_core::Severity::Error]),
            false
        ));
        assert!(commands::lint_fails(
            &report(&[artboard_core::Severity::Warning]),
            true
        ));
        assert!(!commands::lint_fails(&report(&[]), true));
    }
}
