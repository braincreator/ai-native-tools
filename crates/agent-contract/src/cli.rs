//! One way to turn a result into correct output: JSON for an agent, text
//! for a person, the same exit codes for both.

use std::ffi::OsString;
use std::io::{ErrorKind, Write};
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
///
/// A failed write never turns into a success. A closed pipe means the
/// consumer stopped reading on purpose, so the planned exit code still
/// stands and nothing more is written. Any other write failure is a tool
/// failure; when stdout was the stream that failed, one `TOOL_WRITE`
/// diagnostic is attempted on stderr.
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
        // The exit code the command would return, decided before any write.
        let planned = match envelope.errors.first() {
            Some(error) => error.exit(),
            None => Exit::Ok,
        };
        let line = match envelope.to_json() {
            Ok(line) => line,
            Err(_) => {
                // Serialization is a bug in the tool. Its diagnostic is the
                // last write attempted, whatever happens to it.
                let diagnostic = ContractError::new(
                    "TOOL_SERIALIZE",
                    "the result cannot be converted to JSON",
                    "this is a bug in the tool; report it to the maintainers",
                );
                let planned = diagnostic.exit();
                let _ = writeln!(stderr, "{diagnostic}");
                return planned;
            }
        };
        return match writeln!(stdout, "{line}") {
            Ok(()) => planned,
            Err(error) => failed_write(true, error, stderr, planned),
        };
    }

    match result {
        Ok(value) => {
            let text = human(&value);
            match writeln!(stdout, "{text}") {
                Ok(()) => Exit::Ok,
                Err(error) => failed_write(true, error, stderr, Exit::Ok),
            }
        }
        Err(errors) => {
            let (text, planned) = match errors.0.first() {
                Some(first) => (errors.to_string(), first.exit()),
                None => {
                    let generic = ContractError::generic_failure();
                    (generic.to_string(), generic.exit())
                }
            };
            match writeln!(stderr, "{text}") {
                Ok(()) => planned,
                Err(error) => failed_write(false, error, stderr, planned),
            }
        }
    }
}

/// Reacts to a failed write. A closed pipe means the consumer left on
/// purpose: the planned exit code still stands and nothing more is
/// written. Any other write error is a tool failure; when the failed
/// stream was stdout, one diagnostic is attempted on stderr. A failed
/// stderr write gets no diagnostic, so stderr stays honest about itself.
fn failed_write(
    from_stdout: bool,
    error: std::io::Error,
    stderr: &mut dyn Write,
    planned: Exit,
) -> Exit {
    if error.kind() == ErrorKind::BrokenPipe {
        return planned;
    }
    if from_stdout {
        let _ = writeln!(
            stderr,
            "{}",
            ContractError::new(
                "TOOL_WRITE",
                format!("output could not be written: {error}"),
                "check that the destination is writable and has free space",
            )
        );
    }
    Exit::Tool
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Location;
    use std::io::ErrorKind;

    fn arg(text: &str) -> OsString {
        OsString::from(text)
    }

    /// A writer that fails every write with a chosen error kind, so tests
    /// can act as a closed pipe or a broken destination.
    struct FailingWriter {
        kind: ErrorKind,
    }

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(self.kind, "the write failed"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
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
            |_: &i32| unreachable!(),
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
            |_: &i32| unreachable!(),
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
            |_: &i32| unreachable!(),
        );
        assert!(out.is_empty());
        assert_eq!(String::from_utf8(err).unwrap(), format!("{error}\n"));
        assert_eq!(exit, Exit::Environment);
    }

    #[test]
    fn a_closed_stdout_pipe_in_json_mode_returns_the_planned_exit_code() {
        let mut err = Vec::new();
        let mut out = FailingWriter {
            kind: ErrorKind::BrokenPipe,
        };
        let exit = run(
            true,
            Instant::now(),
            &mut out,
            &mut err,
            || Ok::<_, crate::error::ErrorList>(3),
            |_: &i32| unreachable!(),
        );
        assert_eq!(exit, Exit::Ok);
        assert!(err.is_empty());
    }

    #[test]
    fn a_failed_stdout_write_in_json_mode_is_a_tool_failure() {
        let mut err = Vec::new();
        let mut out = FailingWriter {
            kind: ErrorKind::Other,
        };
        let exit = run(
            true,
            Instant::now(),
            &mut out,
            &mut err,
            || Ok::<_, crate::error::ErrorList>(3),
            |_: &i32| unreachable!(),
        );
        let text = String::from_utf8(err).unwrap();
        assert!(text.contains("TOOL_WRITE"), "stderr was: {text}");
        assert_eq!(exit, Exit::Tool);
    }

    #[test]
    fn a_failed_stdout_write_in_human_mode_is_a_tool_failure() {
        let mut err = Vec::new();
        let mut out = FailingWriter {
            kind: ErrorKind::Other,
        };
        let exit = run(
            false,
            Instant::now(),
            &mut out,
            &mut err,
            || Ok::<_, crate::error::ErrorList>(3),
            |value| format!("rendered {value} frames"),
        );
        let text = String::from_utf8(err).unwrap();
        assert!(text.contains("TOOL_WRITE"), "stderr was: {text}");
        assert_eq!(exit, Exit::Tool);
    }

    #[test]
    fn a_failed_stderr_write_in_human_mode_reports_the_planned_exit_code() {
        let error = ContractError::new("ENV_FFMPEG_MISSING", "ffmpeg not found", "install ffmpeg");
        let cases = [
            (ErrorKind::Other, Exit::Tool),
            (ErrorKind::BrokenPipe, Exit::Environment),
        ];
        for (kind, expected) in cases {
            let mut out = Vec::new();
            let mut err = FailingWriter { kind };
            let exit = run(
                false,
                Instant::now(),
                &mut out,
                &mut err,
                || Err(crate::error::ErrorList::one(error.clone())),
                |_: &i32| unreachable!(),
            );
            assert_eq!(exit, expected, "unexpected exit for {kind:?}");
            assert!(out.is_empty(), "stdout was not empty for {kind:?}");
        }
    }

    #[test]
    fn an_empty_error_list_in_human_mode_prints_the_generic_failure() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let exit = run(
            false,
            Instant::now(),
            &mut out,
            &mut err,
            || Err(crate::error::ErrorList(vec![])),
            |_: &i32| unreachable!(),
        );
        assert!(out.is_empty());
        assert_eq!(
            String::from_utf8(err).unwrap(),
            // Same text as the envelope's generic failure.
            "TOOL_FAILED: the command failed without reporting a reason\n  \
             hint: this is a bug in the tool; report it to the maintainers\n"
        );
        assert_eq!(exit, Exit::Tool);
    }

    #[test]
    fn a_result_that_cannot_be_serialized_reports_tool_serialize() {
        // A map keyed by tuples is a map with non-string keys, and serde_json
        // cannot turn such keys into JSON.
        let mut result = std::collections::HashMap::new();
        result.insert((1, 2), 3);
        let mut out = Vec::new();
        let mut err = Vec::new();
        let exit = run(
            true,
            Instant::now(),
            &mut out,
            &mut err,
            || Ok::<_, crate::error::ErrorList>(result),
            |_: &std::collections::HashMap<(u32, u32), u32>| unreachable!(),
        );
        assert!(out.is_empty());
        let text = String::from_utf8(err).unwrap();
        assert!(text.contains("TOOL_SERIALIZE"), "stderr was: {text}");
        assert_eq!(exit, Exit::Tool);
    }
}
