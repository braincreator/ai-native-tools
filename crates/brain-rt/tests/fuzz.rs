//! Fuzz tests over the parsers an agent feeds straight from its own output:
//! the edit-program parser, the graph loader and the rule engine. The only
//! assertion is that nothing panics — a panic on input a caller can supply
//! breaks the crate's guarantee (design section 4.2); a wrong `Err` is a
//! characterization question, not a crash.

use proptest::prelude::*;
use serde_json::Value;

/// A graph whose links form a cycle (a → b → c → a) and whose node ids
/// repeat: the loader must refuse it or load it, never hang or panic.
#[test]
fn a_cyclic_node_link_graph_never_panics() {
    let cyclic = serde_json::json!({
        "directed": false,
        "nodes": [
            {"id": "a", "label": "a", "source_file": "x.rs", "community": 0},
            {"id": "b", "label": "b", "source_file": "x.rs", "community": 0},
            {"id": "c", "label": "c", "source_file": "x.rs", "community": 1},
            {"id": "a", "label": "a again", "source_file": "y.rs", "community": 1}
        ],
        "links": [
            {"source": "a", "target": "b"},
            {"source": "b", "target": "c"},
            {"source": "c", "target": "a"},
            {"source": "a", "target": "a"}
        ]
    });
    let mut search = match brain_rt::warpsearch::WarpSearch::load(&cyclic.to_string()) {
        Ok(search) => search,
        Err(_) => return, // refused: as good as long as it did not crash
    };
    // a query over a loaded cyclic graph must also come back
    let hits = search.query("a", 2, 10);
    assert!(hits.len() <= 10);
}

/// A rule pack whose condition uses an operator that does not exist: the
/// compiler refuses it or accepts it (the unknown op then fails only at
/// eval time), and in either case nothing panics and a scan still answers.
#[test]
fn a_rule_pack_with_an_unknown_operator_never_panics() {
    let pack = serde_json::json!({
        "name": "unknown-op",
        "rules": [
            {
                "name": "bad-op",
                "domain": "kv",
                "when": {"prop": "value", "op": "frobnicates", "value": 1},
                "then": {"decision": "flag"}
            }
        ]
    });
    let mut engine = brain_rt::core::Engine::new();
    engine
        .register_domain("kv", "kv", &serde_json::json!({}))
        .unwrap();
    let _ = engine.register_pack(&pack);
    let out = engine.scan(
        &serde_json::json!({"kv": {"value": 1}}),
        &serde_json::json!({}),
    );
    assert!(matches!(
        out.decision.as_str(),
        "allow" | "flag" | "gate" | "escalate" | "abstain"
    ));
}

/// An arbitrary JSON value (bounded depth and size, so a case stays fast).
fn arb_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|n| Value::Number(serde_json::Number::from(n))),
        ".*".prop_map(Value::String),
    ];
    leaf.prop_recursive(4, 64, 16, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..8).prop_map(Value::Array),
            proptest::collection::hash_map(".*", inner, 0..8)
                .prop_map(|map| Value::Object(map.into_iter().collect())),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// The edit-program parser: an arbitrary program (as JSON text and as
    /// structured values) over an arbitrary text never panics.
    #[test]
    fn the_edit_program_parser_never_panics(
        text in ".*",
        program_text in ".*",
        program in proptest::collection::vec(arb_json(), 0..16),
    ) {
        // the text form: what an agent pastes
        if let Ok(Value::Array(steps)) = serde_json::from_str::<Value>(&program_text) {
            let _ = brain_rt::apply::apply_program(&text, &steps);
        }
        // the structured form: what a caller already parsed
        let _ = brain_rt::apply::apply_program(&text, &program);
    }

    /// The graph loader: arbitrary node-link text (raw and structured)
    /// never panics, whatever the nodes and links contain.
    #[test]
    fn the_graph_loader_never_panics(
        raw in ".*",
        graph in arb_json(),
    ) {
        let _ = brain_rt::warpsearch::WarpSearch::load(&raw);
        let _ = brain_rt::warpsearch::WarpSearch::load(&graph.to_string());
    }

    /// The rule engine: arbitrary packs and domains (raw and structured)
    /// compile or refuse without panicking, and a scan over arbitrary
    /// payloads answers without panicking.
    #[test]
    fn the_rule_engine_never_panics(
        raw in ".*",
        pack in arb_json(),
        domain in ".*",
        kind in ".*",
        payloads in arb_json(),
        state in arb_json(),
    ) {
        let mut engine = brain_rt::core::Engine::new();
        let _ = engine.register_domain(&domain, &kind, &pack);
        if let Ok(text) = serde_json::from_str::<Value>(&raw) {
            let _ = engine.register_pack(&text);
        }
        let _ = engine.register_pack(&pack);
        let out = engine.scan(&payloads, &state);
        prop_assert!(matches!(
            out.decision.as_str(),
            "allow" | "flag" | "gate" | "escalate" | "abstain"
        ));
    }
}
