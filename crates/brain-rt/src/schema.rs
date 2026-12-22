//! JSON Schema входов и выходов команд CLI — для агента, который хочет
//! держать схему вне своего контекста и доставать её по запросу.
//!
//! [`command_schema`] возвращает объект `{"input": …, "output": …}` одной
//! команды; вход описывает и файлы-аргументы, и текст из stdin, выход —
//! payload конверта `--json` (сам конверт описан в `agent-contract`).
//! Типы, которые существуют в крейте всегда, описывает schemars
//! (`schema_for!`); вход программ правки — произвольный JSON, а типы
//! под фичами (`embed`/`decide`/`serve`) описаны руками, чтобы схема была
//! доступна и сборке без фичи: команда бинар известна всегда.
//!
//! ```no_run
//! let schema = brain_rt::schema::command_schema("scan");
//! println!("{}", serde_json::to_string(&schema).unwrap());
//! ```

use schemars::schema_for;
use serde_json::{Value, json};

/// Все команды бинар, в порядке их перечисления в `--help`. Фичевые
/// команды (`embed`, `decide`, `serve`) входят всегда: без фичи бинар
/// отвечает на них ошибкой `ENV_FEATURE`, но команду он знает.
pub fn commands() -> &'static [&'static str] {
    &[
        "apply", "build", "search", "scan", "embed", "decide", "serve", "schema",
    ]
}

/// Схема входа и выхода одной команды. Неизвестное имя — `Value::Null`
/// (CLI проверяет имя по [`commands`] до вызова: неизвестная команда
/// отвечает usage-ошибкой, а не схемой).
pub fn command_schema(name: &str) -> Value {
    match name {
        "apply" => json!({
            "input": {
                "type": "object",
                "description": "`brain-rt apply`: the text to edit is read whole from stdin; the program comes from the positional file or from --program",
                "properties": {
                    "text": {"type": "string", "description": "the text to edit, the whole stdin"},
                    "program": {
                        "type": "array",
                        "description": "the edit program: every step is {\"op\": string, \"args\": array}; a step may name an op from the line layer (add_line, remove_line, replace_block, move_block, wrap_block, swap_ids, rename_id, insert_import, dedup_lines, normalize_fmt) — argument shapes are positional and validated before any mutation",
                        "items": {
                            "type": "object",
                            "properties": {
                                "op": {"type": "string"},
                                "args": {"type": "array"}
                            },
                            "required": ["op"]
                        }
                    }
                },
                "required": ["text", "program"]
            },
            "output": schema_for!(crate::apply::ApplyOut).to_value()
        }),
        "build" => json!({
            "input": {
                "type": "object",
                "description": "`brain-rt build`: one positional argument, the root directory of the code base",
                "properties": {
                    "root": {"type": "string", "description": "the directory to walk for code files"}
                },
                "required": ["root"]
            },
            // тип графа приватный (GraphOut), а конверт несёт сам граф —
            // поэтому схема выходная ручная; держать в шаге с warpbuild
            "output": node_link_graph_schema()
        }),
        "search" => json!({
            "input": {
                "type": "object",
                "description": "`brain-rt search`: a built graph file and a query; --limit caps the answer (default 10). BFS depth is 2",
                "properties": {
                    "graph": {"type": "string", "description": "path to a node-link graph.json, as build prints"},
                    "query": {"type": "string", "description": "the needle: split on whitespace, every term must match (substring of a label, id or source file, case-insensitive); when no node carries every term, the closest nodes (most terms matched) come back, each hit naming matched_terms"},
                    "limit": {"type": "integer", "description": "budget of hits, default 10"}
                },
                "required": ["graph", "query"]
            },
            "output": schema_for!(Vec<crate::warpsearch::Hit>).to_value()
        }),
        "scan" => json!({
            "input": {
                "type": "object",
                "description": "`brain-rt scan`: a rules file (domains + packs) and a payload file; a payload file that cannot be read or does not parse is reported as INPUT_PROGRAM",
                // The complete valid example (design section 6, defect 3):
                // an agent that sees the error for a pack without `domains`
                // reads here instead of the source. The example runs — the
                // test below scans it and expects the `gate` decision.
                "examples": [{
                    "rules": {
                        "domains": {
                            "tool_call": {
                                "kind": "tool_call",
                                "patterns": {"dangerous_cmd": "(?i)rm\\s+-rf"}
                            }
                        },
                        "packs": [{
                            "name": "dangerous-commands",
                            "rules": [{
                                "name": "shell_destruction",
                                "domain": "tool_call",
                                "priority": 5,
                                "when": {"prop": "dangerous_cmd_hits", "op": "gt", "value": 0},
                                "then": {"decision": "gate", "labels": ["destruction"], "severity": "critical"}
                            }]
                        }]
                    },
                    "payload": {
                        "payloads": {
                            "tool_call": {"tool": "bash", "args": {"cmd": "rm -rf /tmp/scratch"}}
                        },
                        "state": {}
                    }
                }],
                "properties": {
                    "rules": {
                        "type": "object",
                        "description": "the rule pack file",
                        "properties": {
                            "domains": {
                                "type": "object",
                                "description": "domain name → extractor config; kind selects the extractor",
                                "additionalProperties": {
                                    "type": "object",
                                    "properties": {
                                        "kind": {"type": "string", "enum": ["tool_call", "diff", "kv", "text_patterns"]},
                                        "patterns": {"type": "object", "additionalProperties": {"type": "string"}, "description": "domain config data: regex name → source"},
                                        "path_key_substr": {"type": "array", "items": {"type": "string"}}
                                    },
                                    "required": ["kind"]
                                }
                            },
                            "packs": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "name": {"type": "string"},
                                        "rules": {
                                            "type": "array",
                                            "items": {
                                                "type": "object",
                                                "properties": {
                                                    "name": {"type": "string"},
                                                    "domain": {"type": "string"},
                                                    "priority": {"type": "integer"},
                                                    "confidence": {"type": "number"},
                                                    "tier": {"type": "integer"},
                                                    "when": {"description": "leaf {prop, op, value} or combinators {all|any: [...]} / {not: …}; ops: gt, ge, lt, le, eq, ne, in, contains, any_contains, starts_with, not_starts_with, regex, exists, between"},
                                                    "then": {
                                                        "type": "object",
                                                        "properties": {
                                                            "decision": {"type": "string", "enum": ["allow", "flag", "gate", "escalate", "abstain"]},
                                                            "labels": {"type": "array", "items": {"type": "string"}},
                                                            "severity": {"type": "string", "enum": ["info", "low", "medium", "high", "critical"]}
                                                        }
                                                    }
                                                },
                                                "required": ["name", "domain", "when", "then"]
                                            }
                                        }
                                    },
                                    "required": ["name", "rules"]
                                }
                            }
                        },
                        "required": ["domains", "packs"]
                    },
                    "payload": {
                        "type": "object",
                        "description": "the payload file",
                        "properties": {
                            "payloads": {"type": "object", "description": "domain name → payload for its extractor"},
                            "state": {"type": "object", "description": "optional runtime state; text_patterns reads last_messages"}
                        },
                        "required": ["payloads"]
                    }
                },
                "required": ["rules", "payload"]
            },
            "output": schema_for!(crate::core::ScanOut).to_value()
        }),
        // типы embed/inference существуют только под фичей `onnx`, а команда
        // известна всегда — схема выходная ручная; держать в шаге с
        // embed::EmbedOut / inference::DecideOut
        "embed" => json!({
            "input": {
                "type": "object",
                "description": "`brain-rt embed` (feature onnx): the text is read whole from stdin and every non-empty line is embedded",
                "properties": {
                    "weights_dir": {"type": "string", "description": "directory with manifest.json and the text_embed model files"},
                    "text": {"type": "string", "description": "the whole stdin; non-empty lines are embedded in order"}
                },
                "required": ["weights_dir", "text"]
            },
            "output": {
                "type": "object",
                "properties": {
                    "dim": {"type": "integer", "description": "vector dimension"},
                    "vectors": {"type": "array", "items": {"type": "array", "items": {"type": "number"}}}
                },
                "required": ["dim", "vectors"]
            }
        }),
        "decide" => json!({
            "input": {
                "type": "object",
                "description": "`brain-rt decide` (feature onnx): a weights directory and a JSON array of features; the decision model is the manifest entry \"router\"",
                "properties": {
                    "weights_dir": {"type": "string", "description": "directory with manifest.json and the router model files"},
                    "features": {"type": "array", "items": {"type": "number"}, "description": "latent feature vector; padded or truncated to the model input"}
                },
                "required": ["weights_dir", "features"]
            },
            "output": {
                "type": "object",
                "properties": {
                    "budget": {"type": "string", "enum": ["cache", "fast", "normal", "multi", "tools_sim", "deep"]},
                    "confidence": {"type": "number", "description": "softmax top-1 probability"}
                },
                "required": ["budget", "confidence"]
            }
        }),
        "serve" => json!({
            "input": {
                "type": "object",
                "description": "`brain-rt serve` (feature daemon): binds localhost and serves until stopped; nothing is printed to stdout",
                "properties": {
                    "host": {"type": "string", "description": "bind address, default 127.0.0.1"},
                    "port": {"type": "integer", "description": "bind port, default 8795"}
                }
            },
            "output": {
                "description": "the daemon runs until the process is stopped; there is no result payload. Its HTTP API is described in brain_rt::daemon"
            }
        }),
        "schema" => json!({
            "input": {
                "type": "object",
                "description": "`brain-rt schema`: with --command the schema of one command's input and output; without it, the list of commands",
                "properties": {
                    "command": {"type": "string", "enum": commands(), "description": "a command name, as commands() lists"}
                }
            },
            "output": {
                "description": "without --command: {\"commands\": [...]}; with --command: {\"input\": …, \"output\": …} of that command"
            }
        }),
        _ => Value::Null,
    }
}

/// Node-link граф (тот, что печатает `build` и ест `WarpSearch::load`).
fn node_link_graph_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "directed": {"type": "boolean"},
            "multigraph": {"type": "boolean"},
            "nodes": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "string"},
                        "label": {"type": "string"},
                        "file_type": {"type": "string"},
                        "source_file": {"type": "string"},
                        "source_location": {"type": "string"},
                        "community": {"type": "integer"},
                        "norm_label": {"type": "string"}
                    },
                    "required": ["id", "label", "source_file", "community"]
                }
            },
            "links": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "source": {"type": "string"},
                        "target": {"type": "string"}
                    },
                    "required": ["source", "target"]
                }
            }
        },
        "required": ["nodes", "links"]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_input_and_output() {
        for name in commands() {
            let schema = command_schema(name);
            assert!(schema.get("input").is_some(), "{name} has no input schema");
            assert!(
                schema.get("output").is_some(),
                "{name} has no output schema"
            );
        }
    }

    #[test]
    fn an_unknown_name_is_null_not_a_panic() {
        assert_eq!(command_schema("frobnicate"), Value::Null);
    }

    #[test]
    fn apply_output_schema_names_the_new_text() {
        let out = command_schema("apply")["output"].clone();
        let props = out["properties"].as_object().unwrap();
        for name in ["new_text", "add_lines", "remove_lines", "signature"] {
            assert!(props.contains_key(name), "missing {name}");
        }
    }

    #[test]
    fn scan_output_schema_names_the_decision() {
        let out = command_schema("scan")["output"].clone();
        let props = out["properties"].as_object().unwrap();
        for name in ["decision", "labels", "severity", "matched"] {
            assert!(props.contains_key(name), "missing {name}");
        }
    }

    /// The example pack (design section 6, defect 3) is not decoration: it
    /// carries a complete valid pack — a `domains` object included — and an
    /// example payload, and the engine accepts both and decides `gate`.
    #[test]
    fn the_scan_example_pack_is_complete_and_valid() {
        let example = &command_schema("scan")["input"]["examples"][0];
        let rules = &example["rules"];
        let payload = &example["payload"];
        assert!(rules["domains"].is_object(), "no domains object: {rules}");
        assert!(rules["packs"].is_array(), "no packs array: {rules}");
        assert!(payload["payloads"].is_object(), "no payloads: {payload}");
        let out = crate::commands::scan_value(rules, payload).expect("the example scans");
        assert_eq!(out.decision, "gate");
        assert_eq!(out.severity, "critical");
        assert!(
            out.labels.iter().any(|l| l == "destruction"),
            "{:?}",
            out.labels
        );
        // and the example is self-contained: no state key is required
        let payload = serde_json::json!({
            "payloads": {"tool_call": {"tool": "bash", "args": {"cmd": "rm -rf /tmp/scratch"}}}
        });
        let out = crate::commands::scan_value(rules, &payload).expect("scans without state");
        assert_eq!(out.decision, "gate");
    }

    #[test]
    fn feature_schemas_are_available_without_their_features() {
        // схема фичевой команды читается и сборкой без фичи
        for name in ["embed", "decide", "serve"] {
            let out = command_schema(name)["output"].clone();
            assert!(out.is_object() || out.is_string(), "{name} output schema");
        }
    }

    #[test]
    fn commands_list_is_stable() {
        assert_eq!(
            commands(),
            [
                "apply", "build", "search", "scan", "embed", "decide", "serve", "schema"
            ]
        );
    }
}
