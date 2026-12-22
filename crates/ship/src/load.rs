//! The machine's load, so a budget measurement is only trusted when the
//! machine is quiet enough to produce one.
//!
//! macOS has no `/proc`; the one command that answers is `sysctl -n
//! vm.loadavg`, run through the runner like every other command. On Linux,
//! `/proc/loadavg` is read directly. Any other platform, or a failed probe,
//! counts as unknown — and unknown load never fails a run, because we cannot
//! prove the machine was quiet.

use std::path::Path;

use crate::runner::Runner;

/// How the gate reads the load: a function of the runner and the working
/// directory. The real probe is [`one_minute_load`]; tests inject a fixed
/// answer, because the machine's true load must not decide a test.
pub type LoadProbe = fn(&mut dyn Runner, &Path) -> Option<f64>;

/// The one-minute load average, when it can be read.
pub fn one_minute_load(runner: &mut dyn Runner, cwd: &Path) -> Option<f64> {
    #[cfg(target_os = "macos")]
    {
        let outcome = runner.run("sysctl", &["-n", "vm.loadavg"], cwd);
        if !outcome.success() {
            return None;
        }
        parse_sysctl_loadavg(&String::from_utf8_lossy(&outcome.stdout))
    }
    #[cfg(target_os = "linux")]
    {
        // `/proc/loadavg` is read directly: no command to run, no directory.
        let _ = (runner, cwd);
        let text = std::fs::read_to_string("/proc/loadavg").ok()?;
        parse_proc_loadavg(&text)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (runner, cwd);
        None
    }
}

/// The number of cores work can run on.
pub fn core_count() -> Option<u64> {
    std::thread::available_parallelism()
        .ok()
        .map(|cores| cores.get() as u64)
}

/// `"3.10 26.90 18.15"` — the first field of `/proc/loadavg`.
pub fn parse_proc_loadavg(text: &str) -> Option<f64> {
    text.split_whitespace().next()?.parse().ok()
}

/// `"{ 39.72 26.90 18.15 }"` — what `sysctl -n vm.loadavg` prints.
pub fn parse_sysctl_loadavg(text: &str) -> Option<f64> {
    let inner = text.trim().trim_start_matches('{').trim_end_matches('}');
    inner.split_whitespace().next()?.parse().ok()
}

/// The load rule: a measurement is trustworthy only when the machine has
/// room — the one-minute load average no higher than the core count. An
/// unreadable load is not proof of quiet, so it is untrusted too.
pub fn load_is_trusted(one_minute: Option<f64>, cores: Option<u64>) -> bool {
    match (one_minute, cores) {
        (Some(load), Some(cores)) => load <= cores as f64,
        _ => false,
    }
}

/// The load rule for a whole benchmark run: the machine must have been quiet
/// at both ends — before the benches and after them. One loud reading is
/// enough to distrust the numbers, and so is one unreadable reading.
pub fn run_is_trusted(before: Option<f64>, after: Option<f64>, cores: Option<u64>) -> bool {
    load_is_trusted(before, cores) && load_is_trusted(after, cores)
}

/// One load reading for a report: two decimals, or the word for a probe
/// that could not read it.
pub fn describe_reading(value: Option<f64>) -> String {
    value
        .map(|load| format!("{load:.2}"))
        .unwrap_or_else(|| "unreadable".into())
}

/// The core count for a report.
pub fn describe_cores(cores: Option<u64>) -> String {
    cores
        .map(|cores| cores.to_string())
        .unwrap_or_else(|| "?".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::{Outcome, Runner};

    #[test]
    fn sysctl_output_parses() {
        assert_eq!(parse_sysctl_loadavg("{ 39.72 26.90 18.15 }\n"), Some(39.72));
        assert_eq!(parse_sysctl_loadavg("{ 0.00 0.00 0.00 }"), Some(0.0));
        assert_eq!(parse_sysctl_loadavg("no braces here"), None);
        assert_eq!(parse_sysctl_loadavg(""), None);
    }

    #[test]
    fn proc_loadavg_parses() {
        assert_eq!(
            parse_proc_loadavg("0.52 0.34 0.30 1/233 42069\n"),
            Some(0.52)
        );
        assert_eq!(parse_proc_loadavg(""), None);
    }

    #[test]
    fn the_load_rule_compares_load_with_cores() {
        assert!(load_is_trusted(Some(16.0), Some(16)));
        assert!(load_is_trusted(Some(3.2), Some(16)));
        assert!(!load_is_trusted(Some(39.72), Some(16)));
        // No load, or no core count, is not proof of quiet.
        assert!(!load_is_trusted(None, Some(16)));
        assert!(!load_is_trusted(Some(1.0), None));
    }

    #[test]
    fn a_run_is_trusted_only_when_quiet_before_and_after() {
        let cores = Some(16);
        assert!(run_is_trusted(Some(1.0), Some(1.0), cores));
        assert!(!run_is_trusted(Some(1.0), Some(39.0), cores));
        assert!(!run_is_trusted(Some(39.0), Some(1.0), cores));
        assert!(!run_is_trusted(Some(39.0), Some(39.0), cores));
        // One unreadable reading is not proof of quiet either.
        assert!(!run_is_trusted(Some(1.0), None, cores));
        assert!(!run_is_trusted(None, Some(1.0), cores));
    }

    #[test]
    fn readings_and_cores_have_a_spoken_form() {
        assert_eq!(describe_reading(Some(34.71)), "34.71");
        assert_eq!(describe_reading(None), "unreadable");
        assert_eq!(describe_cores(Some(16)), "16");
        assert_eq!(describe_cores(None), "?");
    }

    // Built only by the macOS test below; on other systems the probe reads
    // `/proc/loadavg` or answers None without a command.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    struct Scripted(Outcome);

    impl Runner for Scripted {
        fn run(&mut self, program: &str, args: &[&str], _cwd: &Path) -> Outcome {
            if cfg!(target_os = "macos") {
                assert_eq!(program, "sysctl");
                assert_eq!(args, ["-n", "vm.loadavg"]);
            }
            self.0.clone()
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn the_probe_asks_sysctl_through_the_runner() {
        let mut runner = Scripted(Outcome::ok("{ 39.72 26.90 18.15 }"));
        assert_eq!(one_minute_load(&mut runner, Path::new("/")), Some(39.72));
        let mut runner = Scripted(Outcome::fail(1, "", ""));
        assert_eq!(one_minute_load(&mut runner, Path::new("/")), None);
    }
}
