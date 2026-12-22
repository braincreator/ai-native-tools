//! How ship runs the commands of a stage: one trait, one real implementation.
//!
//! Stages never spawn processes themselves; they ask a [`Runner`]. Tests drive
//! a fake runner with canned outcomes, so every stage is a unit that runs
//! without a compiler or a network.

use std::path::Path;
use std::process::Command;

/// What one spawned command did.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The exit code, or `None` when the program could not be spawned at all.
    pub exit: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Why the program could not be spawned, when it could not, as the
    /// error's text (an `io::Error` is not `Clone`, and outcomes are replayed
    /// in tests).
    pub spawn_error: Option<String>,
}

impl Outcome {
    /// A successful run with the given stdout.
    pub fn ok(stdout: &str) -> Self {
        Self {
            exit: Some(0),
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
            spawn_error: None,
        }
    }

    /// A run that finished with a non-zero code.
    pub fn fail(exit: i32, stdout: &str, stderr: &str) -> Self {
        Self {
            exit: Some(exit),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
            spawn_error: None,
        }
    }

    /// The program is not installed (or is not executable).
    pub fn missing(program: &str) -> Self {
        Self {
            exit: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            spawn_error: Some(format!("no such file or directory: {program}")),
        }
    }

    /// True when the program ran and exited zero.
    pub fn success(&self) -> bool {
        self.exit == Some(0)
    }
}

/// One command of a stage. The real implementation spawns processes; the
/// tests' fake records the calls and answers from a script.
pub trait Runner {
    fn run(&mut self, program: &str, args: &[&str], cwd: &Path) -> Outcome;
}

/// The real runner: both streams piped, so captured logs are plain text.
/// Colors are forced off for cargo even when the caller's environment asks
/// for them, so a log's bytes depend only on what the command printed.
pub struct RealRunner;

impl Runner for RealRunner {
    fn run(&mut self, program: &str, args: &[&str], cwd: &Path) -> Outcome {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(cwd)
            .env("CARGO_TERM_COLOR", "never");
        match command.output() {
            Ok(output) => Outcome {
                exit: output.status.code(),
                stdout: output.stdout,
                stderr: output.stderr,
                spawn_error: None,
            },
            Err(spawn_error) => Outcome {
                exit: None,
                stdout: Vec::new(),
                stderr: Vec::new(),
                spawn_error: Some(spawn_error.to_string()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ok_outcome_is_a_success() {
        let outcome = Outcome::ok("fine");
        assert!(outcome.success());
        assert_eq!(outcome.exit, Some(0));
    }

    #[test]
    fn a_non_zero_exit_is_not_a_success() {
        assert!(!Outcome::fail(101, "", "boom").success());
    }

    #[test]
    fn a_missing_program_is_not_a_success() {
        let outcome = Outcome::missing("cargo-deny");
        assert!(!outcome.success());
        assert!(outcome.exit.is_none());
        assert!(
            outcome
                .spawn_error
                .as_deref()
                .is_some_and(|text| text.contains("cargo-deny")),
            "{:?}",
            outcome.spawn_error
        );
    }

    #[test]
    fn the_real_runner_spawns_and_captures() {
        let mut runner = RealRunner;
        let cwd = std::env::temp_dir();
        let outcome = runner.run("echo", &["ship"], &cwd);
        assert!(outcome.success());
        assert_eq!(outcome.stdout, b"ship\n");
    }

    #[test]
    fn the_real_runner_reports_a_missing_program() {
        let mut runner = RealRunner;
        let cwd = std::env::temp_dir();
        let outcome = runner.run("ship-no-such-program", &[], &cwd);
        assert!(outcome.spawn_error.is_some());
    }
}
