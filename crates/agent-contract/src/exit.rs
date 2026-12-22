//! Exit codes shared by every tool, so a harness can branch without parsing.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
