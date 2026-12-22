//! One error type for the whole crate, with the codes of the agent contract.
//!
//! Every public fallible function returns `Result<T, Error>`: the machine
//! needs a stable `code` to branch on, and an agent needs a `message`, an
//! optional `location` and a one-sentence `hint`. The codes follow
//! `agent-contract`'s prefixes: `INPUT_` for what the caller sent,
//! `ENV_` for the machine, `TOOL_` for failures inside the crate.
//! [`From<Error> for agent_contract::ContractError`] carries all four
//! fields across, so a CLI or a daemon can print the same failure in the
//! shared JSON envelope without re-classifying it.

use agent_contract::{ContractError, Location};

/// How to fix `INPUT_PROGRAM`: the program or the request body did not
/// parse.
pub const HINT_PROGRAM: &str = "fix the format of the input (steps of {\"op\", \"args\"}, the fields of the JSON body) and repeat";
/// How to fix `INPUT_APPLY`: a step did not apply to the text or markup.
pub const HINT_APPLY: &str =
    "fix the step that did not apply (indices, ranges, anchor, path) and repeat";
/// How to fix `INPUT_GRAPH`: the graph did not build or did not parse.
pub const HINT_GRAPH: &str =
    "check the input (a graph.json in node-link format or a project directory) and repeat";
/// How to fix `INPUT_RULES`: the rule or rule pack did not compile.
pub const HINT_RULES: &str = "fix the rule or the rule pack (name, domain, when, then) and repeat";
/// How to fix `INPUT_WEIGHTS_MISSING`: weights are absent or incomplete.
pub const HINT_WEIGHTS_MISSING: &str =
    "point at a weights directory that holds manifest.json and every file it lists";
/// How to fix `INPUT_WEIGHTS_HASH`: a weights file did not match the
/// manifest's sha256.
pub const HINT_WEIGHTS_HASH: &str = "the weights file is corrupted or swapped — use weights whose sha256 was taken for the manifest";
/// How to fix `ENV_ONNX`: the ONNX runtime or model did not come up.
pub const HINT_ENV_ONNX: &str = "check that ONNX Runtime is available (see the `onnx` feature documentation) and that the model file is intact";
/// How to fix `TOOL_FAILED`: a failure inside the crate.
pub const HINT_TOOL: &str = "this is a failure inside the crate; report it to the maintainers";
/// How to fix `TOOL_IO`: a local write or read failed.
pub const HINT_TOOL_IO: &str = "check permissions and the path; a local file failed";
/// How to fix `TOOL_CACHE`: the index or graph cache is corrupted or foreign.
pub const HINT_TOOL_CACHE: &str =
    "delete the cache directory and rebuild — the cache is recomputed on its own";

/// One error of the crate: a stable code + message + (where one exists) a
/// location + a hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
    /// The place of the error, when there really is one. Convention:
    /// `file == ""` means "only the caller knows the line/column" — the
    /// caller fills in the path (the CLI does this for the `INPUT_GRAPH`
    /// of [`crate::warpsearch::WarpSearch::load`]). Errors with no place at
    /// all leave `location` empty.
    pub location: Option<Location>,
    pub hint: &'static str,
}

/// The result of any fallible function of the crate.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(code: &'static str, message: impl Into<String>, hint: &'static str) -> Self {
        Self {
            code,
            message: message.into(),
            location: None,
            hint,
        }
    }

    /// Attach the place of the error (file/line/column, 1-based).
    pub fn at(mut self, location: Location) -> Self {
        self.location = Some(location);
        self
    }

    /// `INPUT_PROGRAM`: the edit program or the request body did not parse
    /// (a step that is not an object, no `op`, argument arity or types, an
    /// unknown primitive, an unknown body field).
    pub fn program(message: impl Into<String>) -> Self {
        Self::new("INPUT_PROGRAM", message, HINT_PROGRAM)
    }

    /// `INPUT_APPLY`: a step of the program did not apply (an index outside
    /// the text, a wrong range, an anchor not found, markup that does not
    /// parse after the step).
    pub fn apply(message: impl Into<String>) -> Self {
        Self::new("INPUT_APPLY", message, HINT_APPLY)
    }

    /// `INPUT_GRAPH`: the graph did not parse (not node-link JSON) or the
    /// project directory given for the graph build does not qualify.
    pub fn graph(message: impl Into<String>) -> Self {
        Self::new("INPUT_GRAPH", message, HINT_GRAPH)
    }

    /// `INPUT_RULES`: a rule, a pack or a domain of rules did not compile.
    pub fn rules(message: impl Into<String>) -> Self {
        Self::new("INPUT_RULES", message, HINT_RULES)
    }

    /// `INPUT_WEIGHTS_MISSING`: the manifest or a weights file cannot be
    /// read, is incomplete, follows a foreign schema, or a model named in
    /// the manifest is not in place.
    pub fn weights_missing(message: impl Into<String>) -> Self {
        Self::new("INPUT_WEIGHTS_MISSING", message, HINT_WEIGHTS_MISSING)
    }

    /// `INPUT_WEIGHTS_HASH`: the sha256 of a weights file did not match the
    /// manifest.
    pub fn weights_hash(message: impl Into<String>) -> Self {
        Self::new("INPUT_WEIGHTS_HASH", message, HINT_WEIGHTS_HASH)
    }

    /// `ENV_ONNX`: the ONNX runtime did not start, the session did not
    /// build, a run or the output extraction failed.
    pub fn env_onnx(message: impl Into<String>) -> Self {
        Self::new("ENV_ONNX", message, HINT_ENV_ONNX)
    }

    /// `TOOL_FAILED`: a failure inside the crate (a broken invariant, a
    /// poisoned lock and the like).
    pub fn tool(message: impl Into<String>) -> Self {
        Self::new("TOOL_FAILED", message, HINT_TOOL)
    }

    /// `TOOL_IO`: a local file or directory neither wrote nor reads back.
    pub fn io(message: impl Into<String>) -> Self {
        Self::new("TOOL_IO", message, HINT_TOOL_IO)
    }

    /// `TOOL_CACHE`: the graph or index cache is corrupted or of another
    /// format.
    pub fn cache(message: impl Into<String>) -> Self {
        Self::new("TOOL_CACHE", message, HINT_TOOL_CACHE)
    }
}

impl From<Error> for ContractError {
    fn from(e: Error) -> Self {
        ContractError {
            code: e.code.to_string(),
            message: e.message,
            location: e.location,
            hint: e.hint.to_string(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)?;
        if let Some(loc) = &self.location {
            write!(f, "\n  at {}:{}:{}", loc.file, loc.line, loc.column)?;
        }
        write!(f, "\n  hint: {}", self.hint)
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructors_carry_codes_and_hints() {
        let e = Error::program("a step without op");
        assert_eq!(e.code, "INPUT_PROGRAM");
        assert_eq!(e.hint, HINT_PROGRAM);
        assert!(e.location.is_none());
        // one code — one constructor; the prefix selects the exit class
        assert_eq!(Error::apply("x").code, "INPUT_APPLY");
        assert_eq!(Error::graph("x").code, "INPUT_GRAPH");
        assert_eq!(Error::rules("x").code, "INPUT_RULES");
        assert_eq!(Error::weights_missing("x").code, "INPUT_WEIGHTS_MISSING");
        assert_eq!(Error::weights_hash("x").code, "INPUT_WEIGHTS_HASH");
        assert_eq!(Error::env_onnx("x").code, "ENV_ONNX");
        assert_eq!(Error::tool("x").code, "TOOL_FAILED");
        assert_eq!(Error::io("x").code, "TOOL_IO");
        assert_eq!(Error::cache("x").code, "TOOL_CACHE");
    }

    #[test]
    fn display_shows_code_message_and_hint() {
        let e = Error::graph("json: expected an object");
        assert_eq!(
            e.to_string(),
            format!("INPUT_GRAPH: json: expected an object\n  hint: {HINT_GRAPH}")
        );
    }

    #[test]
    fn converts_into_contract_error() {
        let e = Error::weights_hash("weight router: sha256 did not match").at(Location {
            file: "manifest.json".into(),
            line: 3,
            column: 1,
        });
        let c: ContractError = e.into();
        assert_eq!(c.code, "INPUT_WEIGHTS_HASH");
        assert_eq!(c.location.as_ref().unwrap().line, 3);
        assert_eq!(c.exit(), agent_contract::Exit::Input);
    }

    #[test]
    fn display_includes_location_when_set() {
        let e = Error::program("a bad step").at(Location {
            file: "program.json".into(),
            line: 2,
            column: 5,
        });
        assert!(e.to_string().contains("at program.json:2:5"));
    }
}
