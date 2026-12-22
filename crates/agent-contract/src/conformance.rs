//! Checks that a tool keeps the contract. Every tool runs these in its own
//! tests on real output, so the rules cannot drift between tools.

use serde_json::Value;

use crate::envelope::SCHEMA_VERSION;
use crate::error::ContractError;

const PREFIXES: [&str; 3] = ["INPUT_", "TOOL_", "ENV_"];

/// Checks one error against the rules: an upper-case code with a known
/// prefix, a message, and a hint.
pub fn check_error(error: &ContractError) -> Result<(), String> {
    let code = &error.code;
    if code.is_empty() {
        return Err("error code is empty".into());
    }
    let known = PREFIXES
        .iter()
        .any(|prefix| code.starts_with(prefix) && code.len() > prefix.len());
    if !known {
        return Err(format!(
            "error code `{code}` must start with one of {PREFIXES:?} and continue with a name"
        ));
    }
    let body_valid = code
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && !code.contains("__")
        && !code.ends_with('_');
    if !body_valid {
        return Err(format!(
            "error code `{code}` must be upper-case words joined by single underscores"
        ));
    }
    if error.message.trim().is_empty() {
        return Err(format!("error `{code}` has an empty message"));
    }
    if error.hint.trim().is_empty() {
        return Err(format!("error `{code}` has an empty hint"));
    }
    Ok(())
}

/// Checks a parsed envelope against the rules: current schema version, and
/// `result` present exactly when `ok` is true and `errors` is empty.
pub fn check_envelope(value: &Value) -> Result<(), String> {
    if value["schema_version"].as_u64() != Some(u64::from(SCHEMA_VERSION)) {
        return Err("schema_version is missing or not the current version".into());
    }
    let Some(ok) = value["ok"].as_bool() else {
        return Err("ok is missing or not a boolean".into());
    };
    let errors = value["errors"].as_array();
    let Some(errors) = errors else {
        return Err("errors is missing or not an array".into());
    };
    let has_result = value.get("result").is_some_and(|r| !r.is_null());
    if ok && (!errors.is_empty() || !has_result) {
        return Err("a successful envelope needs a result and no errors".into());
    }
    if !ok && (errors.is_empty() || has_result) {
        return Err("a failed envelope needs errors and no result".into());
    }
    for error in errors {
        let parsed: ContractError = serde_json::from_value(error.clone())
            .map_err(|_| "errors contains an entry that is not an error".to_string())?;
        check_error(&parsed)?;
    }
    let Some(total_ms) = value["timings"]["total_ms"].as_f64() else {
        return Err("timings.total_ms is missing or not a number".into());
    };
    if total_ms < 0.0 || total_ms.is_nan() {
        return Err("timings.total_ms must be zero or more".into());
    }
    Ok(())
}

/// Checks the raw stdout of a tool run with `--json`: exactly one line that
/// is a valid envelope.
pub fn check_json_output(stdout: &str) -> Result<(), String> {
    let trimmed = stdout.strip_suffix('\n').unwrap_or(stdout);
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return Err("JSON output must be exactly one line".into());
    }
    let value: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("JSON output does not parse: {e}"))?;
    check_envelope(&value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ok_envelope() -> Value {
        json!({"schema_version": 1, "ok": true, "result": {"n": 1}, "errors": [], "timings": {"total_ms": 1.5}})
    }

    fn error(code: &str, hint: &str) -> ContractError {
        ContractError::new(code, "message", hint)
    }

    #[test]
    fn accepts_a_well_formed_error() {
        assert_eq!(check_error(&error("INPUT_PARSE", "fix it")), Ok(()));
    }

    #[test]
    fn rejects_an_unknown_prefix() {
        assert!(check_error(&error("PARSE", "fix it")).is_err());
    }

    #[test]
    fn rejects_a_prefix_without_a_name() {
        assert!(check_error(&error("INPUT_", "fix it")).is_err());
    }

    #[test]
    fn rejects_a_lowercase_code() {
        assert!(check_error(&error("INPUT_parse", "fix it")).is_err());
    }

    #[test]
    fn rejects_an_empty_hint() {
        assert!(check_error(&error("INPUT_PARSE", "   ")).is_err());
    }

    #[test]
    fn accepts_a_well_formed_envelope() {
        assert_eq!(check_envelope(&ok_envelope()), Ok(()));
    }

    #[test]
    fn rejects_a_successful_envelope_with_errors() {
        let mut value = ok_envelope();
        value["errors"] = json!([{"code": "TOOL_X", "message": "m", "hint": "h"}]);
        assert!(check_envelope(&value).is_err());
    }

    #[test]
    fn rejects_a_successful_envelope_without_result() {
        let mut value = ok_envelope();
        value.as_object_mut().unwrap().remove("result");
        assert!(check_envelope(&value).is_err());
    }

    #[test]
    fn rejects_a_failed_envelope_with_a_result() {
        let mut value = ok_envelope();
        value["ok"] = json!(false);
        value["errors"] = json!([{"code": "INPUT_X", "message": "m", "hint": "h"}]);
        assert!(check_envelope(&value).is_err());
    }

    #[test]
    fn rejects_a_failed_envelope_with_an_error_that_breaks_the_rules() {
        let mut value = ok_envelope();
        value["ok"] = json!(false);
        value.as_object_mut().unwrap().remove("result");
        value["errors"] = json!([{"code": "nope", "message": "m", "hint": "h"}]);
        assert!(check_envelope(&value).is_err());
    }

    #[test]
    fn rejects_a_wrong_schema_version() {
        let mut value = ok_envelope();
        value["schema_version"] = json!(2);
        assert!(check_envelope(&value).is_err());
    }

    #[test]
    fn accepts_one_line_of_json_with_a_trailing_newline() {
        let text = format!("{}\n", ok_envelope());
        assert_eq!(check_json_output(&text), Ok(()));
    }

    #[test]
    fn rejects_two_lines_of_output() {
        let text = format!("{}\n{}\n", ok_envelope(), ok_envelope());
        assert!(check_json_output(&text).is_err());
    }

    #[test]
    fn rejects_a_blank_line_after_the_envelope() {
        let text = format!("{}\n\n", ok_envelope());
        let error = check_json_output(&text).unwrap_err();
        assert!(error.contains("exactly one line"), "{error}");
    }
}
