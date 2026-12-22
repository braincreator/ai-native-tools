//! The one JSON shape every tool prints with `--json`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{ContractError, ContractResult};

/// Version of the envelope shape. It changes only when a field is removed or
/// renamed; adding a field does not change it.
pub const SCHEMA_VERSION: u32 = 1;

/// Where the time went. The only part of the envelope allowed to vary
/// between two runs with the same input.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Timings {
    /// Wall-clock time of the whole command, in milliseconds.
    pub total_ms: f64,
}

/// The output envelope. On success `result` holds the payload and `errors`
/// is empty; on failure `result` is absent and `errors` lists every failure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Envelope<T> {
    pub schema_version: u32,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<T>,
    #[serde(default)]
    pub errors: Vec<ContractError>,
    pub timings: Timings,
}

impl<T> Envelope<T> {
    /// A successful envelope.
    pub fn success(result: T, total_ms: f64) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            ok: true,
            result: Some(result),
            errors: Vec::new(),
            timings: Timings { total_ms },
        }
    }

    /// A failed envelope. `errors` must not be empty; an empty list is
    /// replaced by one generic tool failure so the shape stays valid.
    pub fn failure(errors: Vec<ContractError>, total_ms: f64) -> Self {
        let errors = if errors.is_empty() {
            vec![ContractError::generic_failure()]
        } else {
            errors
        };
        Self {
            schema_version: SCHEMA_VERSION,
            ok: false,
            result: None,
            errors,
            timings: Timings { total_ms },
        }
    }

    /// An envelope from the result type tools return.
    pub fn from_result(result: ContractResult<T>, total_ms: f64) -> Self {
        match result {
            Ok(value) => Self::success(value, total_ms),
            Err(list) => Self::failure(list.0, total_ms),
        }
    }

    /// The envelope as one compact JSON line, without a trailing newline.
    pub fn to_json(&self) -> serde_json::Result<String>
    where
        T: Serialize,
    {
        serde_json::to_string(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorList;

    #[test]
    fn success_has_a_result_and_no_errors() {
        let env = Envelope::success(vec![1, 2], 4.5);
        let json = serde_json::to_value(&env).unwrap();
        assert_eq!(json["schema_version"], 1);
        assert_eq!(json["ok"], true);
        assert_eq!(json["result"], serde_json::json!([1, 2]));
        assert_eq!(json["errors"], serde_json::json!([]));
        assert_eq!(json["timings"]["total_ms"], 4.5);
    }

    #[test]
    fn failure_has_errors_and_no_result_field() {
        let env = Envelope::<u8>::failure(
            vec![ContractError::new("INPUT_PARSE", "bad", "fix it")],
            1.0,
        );
        let json = serde_json::to_value(&env).unwrap();
        assert_eq!(json["ok"], false);
        assert!(json.get("result").is_none());
        assert_eq!(json["errors"][0]["code"], "INPUT_PARSE");
    }

    #[test]
    fn an_empty_error_list_becomes_a_generic_tool_failure() {
        let env = Envelope::<u8>::failure(Vec::new(), 1.0);
        assert_eq!(env.errors.len(), 1);
        assert_eq!(env.errors[0].code, "TOOL_FAILED");
    }

    #[test]
    fn from_result_accepts_both_outcomes() {
        let ok = Envelope::from_result(Ok::<u8, ErrorList>(7), 1.0);
        assert!(ok.ok);
        let failed = Envelope::from_result(
            Err::<u8, ErrorList>(ContractError::new("ENV_FFMPEG_MISSING", "x", "y").into()),
            1.0,
        );
        assert!(!failed.ok);
    }

    #[test]
    fn to_json_is_one_line() {
        let text = Envelope::success("done", 0.5).to_json().unwrap();
        assert!(!text.contains('\n'));
        assert_eq!(
            text,
            r#"{"schema_version":1,"ok":true,"result":"done","errors":[],"timings":{"total_ms":0.5}}"#
        );
    }

    #[test]
    fn same_input_gives_the_same_json() {
        let a = Envelope::success("done", 0.5).to_json().unwrap();
        let b = Envelope::success("done", 0.5).to_json().unwrap();
        assert_eq!(a, b);
    }
}
