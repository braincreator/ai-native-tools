//! Errors that tell an agent what went wrong and how to fix it.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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

    /// The stand-in failure for a command that failed without reporting a
    /// reason. The envelope and the CLI both use it, so the text matches
    /// everywhere.
    pub fn generic_failure() -> Self {
        Self::new(
            "TOOL_FAILED",
            "the command failed without reporting a reason",
            "this is a bug in the tool; report it to the maintainers",
        )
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
