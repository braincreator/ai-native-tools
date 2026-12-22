//! The bodies of the commands, shared by the CLI ([`crate`]'s binary) and
//! the MCP server (`brain-rt-mcp`): one implementation, so the two adapters
//! cannot drift. Each function takes parsed values — files and stdin are
//! read by the caller, because only it knows the paths to name in the
//! errors — and returns the same JSON the `--json` envelope carries in its
//! `result`.

use std::path::Path;

use agent_contract::error::{ContractError, ContractResult, ErrorList};
use serde_json::Value;

use crate::apply::ApplyOut;
use crate::core::ScanOut;
use crate::error::Error;
use crate::warpsearch::Hit;

/// How deep a graph search walks from its seeds (the CLI's `search` and the
/// MCP `search_graph`).
pub const SEARCH_DEPTH: u32 = 2;
/// A graph search without an explicit limit.
pub const SEARCH_LIMIT_DEFAULT: usize = 10;

/// How to fix a rules file that has no `domains` object (design section 6,
/// defect 3): the schema prints a complete valid example pack, so an agent
/// never has to read the source to learn the format.
pub const HINT_RULES_EXAMPLE: &str =
    "run brain-rt schema --command scan for a complete valid example pack and payload";

/// One failure of the crate as one line for a tool result:
/// `CODE: message — hint`. The code is the same code the CLI would exit
/// with; the hint is the same sentence.
pub fn error_text(error: &Error) -> String {
    format!("{}: {} — {}", error.code, error.message, error.hint)
}

/// One contract failure as one line (the same shape, for the errors the
/// adapters build themselves).
pub fn contract_error_text(error: &ContractError) -> String {
    format!("{}: {} — {}", error.code, error.message, error.hint)
}

/// Every error of a list as lines — `CODE: message — hint` each, nothing
/// cut off, so an agent fixing its input sees every failure in one pass.
pub fn error_list_text(errors: &ErrorList) -> String {
    if errors.0.is_empty() {
        return contract_error_text(&ContractError::generic_failure());
    }
    errors
        .0
        .iter()
        .map(contract_error_text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// `apply` over parsed values: the program must be a JSON array of steps
/// `{\"op\", \"args\"}`; any invalid step fails the whole call.
pub fn apply_program_value(text: &str, program: &Value) -> ContractResult<ApplyOut> {
    let serde_json::Value::Array(steps) = program else {
        return Err(ErrorList::one(ContractError::new(
            "INPUT_PROGRAM",
            "the program is a JSON array of steps {\"op\", \"args\"}",
            "wrap the steps into an array and repeat",
        )));
    };
    crate::apply::apply_program(text, steps).map_err(|error| ErrorList::one(error.into()))
}

/// `build` over a parsed root: the node-link graph of the code base as one
/// JSON value.
pub fn build_graph_value(root: &str) -> ContractResult<Value> {
    let (graph, _meta) = crate::warpbuild::build_graph(Path::new(root))
        .map_err(|error| ErrorList::one(error.into()))?;
    serde_json::from_str(&graph).map_err(|error| {
        ErrorList::one(ContractError::new(
            "TOOL_FAILED",
            format!("the built graph does not parse: {error}"),
            "this is a bug in the tool; report it to the maintainers",
        ))
    })
}

/// `search` over an already-read graph: seeds by substring, BFS over the
/// loaded graph. The load error's location carries an empty file (the
/// library never sees the path); a caller that knows the path fills it in.
pub fn query_graph(graph_text: &str, query: &str, limit: usize) -> Result<Vec<Hit>, Error> {
    let mut search = crate::warpsearch::WarpSearch::load(graph_text)?;
    Ok(search.query(query, SEARCH_DEPTH, limit))
}

/// `scan` over parsed values: domains and packs from the rules, payloads
/// and optional state from the payload.
pub fn scan_value(rules: &Value, payload: &Value) -> ContractResult<ScanOut> {
    let mut engine = crate::core::Engine::new();
    let Some(domains) = rules.get("domains").and_then(Value::as_object) else {
        return Err(ErrorList::one(ContractError::new(
            "INPUT_RULES",
            "rules need a \"domains\" object {\"<domain>\": {\"kind\": …, …config}}",
            HINT_RULES_EXAMPLE,
        )));
    };
    for (name, config) in domains {
        let Some(kind) = config.get("kind").and_then(Value::as_str) else {
            return Err(ErrorList::one(ContractError::new(
                "INPUT_RULES",
                format!("domain {name:?} has no \"kind\" (tool_call, diff, kv or text_patterns)"),
                "give the extractor kind of the domain",
            )));
        };
        engine
            .register_domain(name, kind, config)
            .map_err(|error| ErrorList::one(error.into()))?;
    }
    let Some(packs) = rules.get("packs").and_then(Value::as_array) else {
        return Err(ErrorList::one(ContractError::new(
            "INPUT_RULES",
            "rules need a \"packs\" array [{\"name\": …, \"rules\": […]}]",
            "wrap the rules into packs and repeat",
        )));
    };
    for pack in packs {
        engine
            .register_pack(pack)
            .map_err(|error| ErrorList::one(error.into()))?;
    }

    let payloads = payload.get("payloads").cloned().ok_or_else(|| {
        ErrorList::one(ContractError::new(
            "INPUT_PROGRAM",
            "payload needs a \"payloads\" object {\"<domain>\": payload}",
            "wrap the payloads by domain and repeat",
        ))
    })?;
    let state = payload
        .get("state")
        .cloned()
        .unwrap_or(serde_json::json!({}));
    Ok(engine.scan(&payloads, &state))
}

/// `schema` over a parsed command name: one command's input and output, or
/// the command list.
pub fn schema_value(command: Option<&str>) -> Value {
    match command {
        Some(name) => crate::schema::command_schema(name),
        None => serde_json::json!({"commands": crate::schema::commands()}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The multi-word rule does not belong to the adapters alone: the
    /// shared query is the one both the CLI and the MCP server run.
    #[test]
    fn a_multi_word_query_finds_hits_through_the_shared_path() {
        let graph = json!({
            "nodes": [
                {"id": "overflow_container", "label": "overflow_container",
                 "source_file": "layout.rs", "community": 1}
            ],
            "links": []
        })
        .to_string();
        let hits = query_graph(&graph, "overflow container", SEARCH_LIMIT_DEFAULT)
            .expect("the graph loads");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "overflow_container");
    }

    /// The error text an MCP tool returns, pinned: code, message, hint.
    #[test]
    fn the_error_text_is_code_message_hint() {
        let text = error_text(&Error::graph("json: expected an object"));
        assert!(
            text.starts_with("INPUT_GRAPH: json: expected an object — "),
            "{text}"
        );
    }

    /// Rules without `domains` are refused with the hint that names the
    /// schema command with the complete example (design section 6, defect 3).
    #[test]
    fn rules_without_domains_hint_at_the_schema_example() {
        let error = scan_value(&json!({"packs": []}), &json!({"payloads": {}}))
            .expect_err("no domains object");
        assert_eq!(error.0[0].code, "INPUT_RULES");
        assert!(
            error.0[0].hint.contains("brain-rt schema --command scan"),
            "{}",
            error.0[0].hint
        );
    }

    /// Every error of a list reaches the text, one line each (review
    /// minor: a list cut to its first error hides the rest).
    #[test]
    fn the_error_list_text_joins_every_error_with_its_code() {
        let mut list = ErrorList::one(ContractError::new(
            "INPUT_RULES",
            "first failure",
            "hint one",
        ));
        list.push(ContractError::new(
            "INPUT_APPLY",
            "second failure",
            "hint two",
        ));
        let text = error_list_text(&list);
        assert!(
            text.contains("INPUT_RULES: first failure — hint one"),
            "{text}"
        );
        assert!(
            text.contains("INPUT_APPLY: second failure — hint two"),
            "{text}"
        );
        assert_eq!(text.lines().count(), 2);
        // an empty list answers with the generic failure, as the envelope does
        assert!(
            error_list_text(&ErrorList::default()).starts_with("TOOL_FAILED"),
            "{}",
            error_list_text(&ErrorList::default())
        );
    }
}
