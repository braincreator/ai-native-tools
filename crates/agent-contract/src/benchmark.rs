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
    /// What was measured, for example `cold_start` or `tokens_per_edit`.
    /// Lower-case words joined by underscores is a convention tools follow,
    /// not a rule the validator enforces; it only checks the metric is
    /// not blank.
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
    fn rejects_an_empty_tool_name() {
        let mut run = valid();
        run.tool = String::new();
        assert_eq!(run.validate().unwrap_err().0[0].code, "INPUT_BENCH_EMPTY");
    }

    #[test]
    fn rejects_a_date_in_the_wrong_form() {
        let mut run = valid();
        run.date = "21.12.2026".into();
        assert_eq!(run.validate().unwrap_err().0[0].code, "INPUT_BENCH_DATE");
    }

    #[test]
    fn rejects_a_run_without_results() {
        let mut run = valid();
        run.results = Vec::new();
        assert_eq!(
            run.validate().unwrap_err().0[0].code,
            "INPUT_BENCH_NO_RESULTS"
        );
    }

    #[test]
    fn rejects_two_tool_rows() {
        let mut run = valid();
        run.results[1].contender.role = Role::Tool;
        assert_eq!(
            run.validate().unwrap_err().0[0].code,
            "INPUT_BENCH_TOOL_COUNT"
        );
    }

    #[test]
    fn rejects_a_run_without_an_analog() {
        let mut run = valid();
        run.results.truncate(1);
        assert_eq!(
            run.validate().unwrap_err().0[0].code,
            "INPUT_BENCH_NO_ANALOG"
        );
    }

    #[test]
    fn rejects_a_contender_without_measurements() {
        let mut run = valid();
        run.results[1].measurements = Vec::new();
        assert_eq!(
            run.validate().unwrap_err().0[0].code,
            "INPUT_BENCH_NO_MEASUREMENTS"
        );
    }

    #[test]
    fn rejects_a_measurement_with_an_empty_metric() {
        let mut run = valid();
        run.results[1].measurements[0].metric = " ".into();
        assert_eq!(run.validate().unwrap_err().0[0].code, "INPUT_BENCH_EMPTY");
    }

    #[test]
    fn rejects_a_measurement_with_an_empty_unit() {
        let mut run = valid();
        run.results[1].measurements[0].unit = String::new();
        assert_eq!(run.validate().unwrap_err().0[0].code, "INPUT_BENCH_EMPTY");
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
