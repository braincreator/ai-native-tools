//! JSON Schema of the outputs, so the schema can live outside the agent's
//! context until the agent asks for it.

use schemars::{JsonSchema, schema_for};
use serde_json::Value;

use crate::envelope::Envelope;
use crate::error::ContractError;

/// The schema of the envelope when the payload is `T`.
pub fn output_schema<T: JsonSchema>() -> Value {
    schema_for!(Envelope<T>).to_value()
}

/// The schema of one error.
pub fn error_schema() -> Value {
    schema_for!(ContractError).to_value()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_schema_names_every_field() {
        let schema = output_schema::<u8>();
        let fields = schema["properties"].as_object().unwrap();
        for name in ["schema_version", "ok", "result", "errors", "timings"] {
            assert!(fields.contains_key(name), "missing field {name}");
        }
    }

    #[test]
    fn envelope_schema_is_deterministic() {
        assert_eq!(output_schema::<u8>(), output_schema::<u8>());
    }

    #[test]
    fn error_schema_requires_code_message_and_hint() {
        let schema = error_schema();
        let required = schema["required"].as_array().unwrap();
        let names: Vec<&str> = required.iter().map(|v| v.as_str().unwrap()).collect();
        assert!(names.contains(&"code"));
        assert!(names.contains(&"message"));
        assert!(names.contains(&"hint"));
        assert!(!names.contains(&"location"));
    }
}
