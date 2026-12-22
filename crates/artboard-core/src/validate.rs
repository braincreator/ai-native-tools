//! The rules that need the whole document.
//!
//! [`validate`] receives the resolved model and applies what only a whole
//! document can show: the output range and that at least one frame exists.
//! Every per-item rule runs at resolve time, where each node's line is
//! known, so the errors here are the ones that belong to `[output]` — the
//! one table resolve does not walk item by item. The document carries the
//! `[output]` table's line, so the errors are located like all the others.

use agent_contract::{ContractError, ErrorList};

use crate::resolve::Document;

/// The largest width or height a canvas may have, in pixels (design 3.2).
const MAX_SIZE: u32 = 8192;

const OUTPUT_HINT: &str =
    "width and height are pixels from 1 to 8192, and a design needs at least one frame";

/// Applies every whole-document rule, collecting all problems into one
/// [`ErrorList`]. A document that validates is safe to lay out.
pub fn validate(document: &Document) -> Result<(), ErrorList> {
    let mut errors = ErrorList::default();
    let location = || agent_contract::Location {
        file: String::new(),
        line: document.line,
        column: document.column,
    };
    let mut check = |field: &str, value: u32| {
        if value == 0 || value > MAX_SIZE {
            errors.push(
                ContractError::new(
                    "INPUT_OUTPUT",
                    format!("output {field} is {value}, but it must be from 1 to {MAX_SIZE}"),
                    OUTPUT_HINT,
                )
                .at(location()),
            );
        }
    };
    check("width", document.output.width);
    check("height", document.output.height);
    if document.frames.is_empty() {
        errors.push(
            ContractError::new("INPUT_OUTPUT", "the design has no frames", OUTPUT_HINT)
                .at(location()),
        );
    }
    if errors.0.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}
