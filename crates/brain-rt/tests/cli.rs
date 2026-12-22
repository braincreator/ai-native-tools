//! CLI integration tests: one test per command and per rule of the agent
//! contract, on the model of `crates/reel/tests/cli.rs`. The binary is the
//! adapter around the library; every `--json` answer must pass the
//! shared conformance kit.

use agent_contract::conformance::check_json_output;
use std::io::Write;
use std::process::{Command, Stdio};

/// One run of the binary: (exit code, stdout, stderr).
fn brain_rt(args: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_brain-rt"))
        .args(args)
        .output()
        .expect("brain-rt runs");
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// One run with text on stdin: (exit code, stdout, stderr).
fn brain_rt_stdin(args: &[&str], input: &str) -> (Option<i32>, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_brain-rt"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("brain-rt runs");
    {
        let mut stdin = child.stdin.take().unwrap();
        // A program that fails early exits before reading all of its
        // input; the writer then sees a broken pipe, which is the child's
        // answer to report below, not this helper's failure.
        if let Err(error) = stdin.write_all(input.as_bytes()) {
            assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe, "{error}");
        }
    } // dropped: EOF for the reader
    let output = child.wait_with_output().unwrap();
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// The parsed `--json` envelope of a run.
fn envelope(out: &str) -> serde_json::Value {
    serde_json::from_str(out.trim()).expect("one JSON envelope on stdout")
}

/// A temp file with `content`, unique per call (tests of one process run
/// in parallel: a per-test name is not unique enough).
fn temp_file(name: &str, content: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "brain-rt-cli-{}-{}-{}",
        name,
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, content).unwrap();
    path.to_string_lossy().into_owned()
}

fn fixture_root() -> String {
    format!("{}/tests/fixtures/build-root", env!("CARGO_MANIFEST_DIR"))
}

fn apply_program_json() -> &'static str {
    r#"[{"op": "remove_line", "args": [0]}, {"op": "add_line", "args": [1, "inserted\n"]}]"#
}

// ── apply ────────────────────────────────────────────────────────────────────

#[test]
fn apply_changes_the_text_as_the_program_says() {
    let program = temp_file("apply-prog", apply_program_json());
    let (code, out, err) = brain_rt_stdin(&["apply", &program], "a\nb\nc\n");
    assert_eq!(code, Some(0), "{err}");
    // text mode prints the new text (run's one newline restored)
    assert_eq!(out, "b\ninserted\nc\n");
}

#[test]
fn apply_json_envelope_passes_conformance_and_reports_counters() {
    let program = temp_file("apply-prog", apply_program_json());
    let (code, out, err) = brain_rt_stdin(&["apply", &program, "--json"], "a\nb\nc\n");
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value = envelope(&out);
    assert_eq!(value["result"]["new_text"], "b\ninserted\nc\n");
    assert_eq!(value["result"]["add_lines"], 1);
    assert_eq!(value["result"]["remove_lines"], 1);
}

#[test]
fn apply_takes_the_program_from_the_flag() {
    let (code, out, err) = brain_rt_stdin(
        &["apply", "--program", apply_program_json(), "--json"],
        "a\nb\nc\n",
    );
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(envelope(&out)["result"]["new_text"], "b\ninserted\nc\n");
}

#[test]
fn a_program_that_does_not_parse_gives_input_program() {
    let program = temp_file("apply-bad", "{not json");
    let (code, out, err) = brain_rt_stdin(&["apply", &program, "--json"], "a\n");
    assert_eq!(code, Some(1), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value = envelope(&out);
    assert_eq!(value["errors"][0]["code"], "INPUT_PROGRAM");
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with(&program),
        "the program file is named: {}",
        value["errors"][0]["location"]
    );
    let (code, _, err) = brain_rt_stdin(&["apply", &program], "a\n");
    assert_eq!(code, Some(1));
    assert!(err.contains("INPUT_PROGRAM"), "{err}");
}

#[test]
fn a_program_that_is_not_an_array_gives_input_program() {
    let program = temp_file("apply-not-array", r#"{"op": "add_line"}"#);
    let (code, out, _) = brain_rt_stdin(&["apply", &program, "--json"], "a\n");
    assert_eq!(code, Some(1));
    assert_eq!(envelope(&out)["errors"][0]["code"], "INPUT_PROGRAM");
}

#[test]
fn a_step_that_cannot_apply_gives_input_apply_and_leaves_no_text() {
    let program = temp_file("apply-unapply", r#"[{"op": "remove_line", "args": [99]}]"#);
    let (code, out, err) = brain_rt_stdin(&["apply", &program, "--json"], "a\nb\nc\n");
    assert_eq!(code, Some(1), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value = envelope(&out);
    assert_eq!(value["errors"][0]["code"], "INPUT_APPLY");
    // the failing step is named, and no partial text was produced
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("step 0"),
        "{}",
        value["errors"][0]["message"]
    );
    assert!(value.get("result").is_none(), "no result on failure");
}

#[test]
fn a_step_of_a_longer_program_carries_its_index() {
    let program = temp_file(
        "apply-step-idx",
        r#"[{"op": "dedup_lines"}, {"op": "remove_line", "args": [42]}]"#,
    );
    let (code, out, _) = brain_rt_stdin(&["apply", &program, "--json"], "a\na\n");
    assert_eq!(code, Some(1));
    let message = envelope(&out)["errors"][0]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(message.contains("step 1"), "{message}");
}

// ── build ────────────────────────────────────────────────────────────────────

#[test]
fn build_gives_the_expected_graph() {
    let (code, out, err) = brain_rt(&["build", &fixture_root(), "--json"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value = envelope(&out);
    // the envelope holds the node-link graph itself
    let nodes = value["result"]["nodes"].as_array().unwrap();
    // 2 file nodes + alpha_fn/BetaCls/gamma_fn (heuristic and ast agree)
    assert!(nodes.len() >= 5, "{} nodes", nodes.len());
    let ids: Vec<&str> = nodes.iter().filter_map(|n| n["id"].as_str()).collect();
    assert!(ids.iter().any(|i| i.ends_with("alpha_fn")));
    let files: Vec<&str> = nodes
        .iter()
        .filter_map(|n| n["source_file"].as_str())
        .collect();
    assert!(files.iter().any(|f| f.contains("alpha_mod.py")));
    assert!(files.iter().any(|f| f.contains("beta_mod.py")));
}

#[test]
fn build_prints_the_node_link_json_without_the_flag() {
    let (code, out, err) = brain_rt(&["build", &fixture_root()]);
    assert_eq!(code, Some(0), "{err}");
    let graph: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert!(graph["nodes"].as_array().unwrap().len() >= 5);
    assert!(graph["links"].is_array());
}

#[test]
fn build_on_a_missing_root_is_input_graph() {
    let (code, out, _) = brain_rt(&["build", "/nonexistent/brain-rt-root", "--json"]);
    assert_eq!(code, Some(1));
    let value = envelope(&out);
    assert_eq!(value["errors"][0]["code"], "INPUT_GRAPH");
}

// ── search ───────────────────────────────────────────────────────────────────

/// A built graph of the fixture, saved as a file for `search`.
fn built_graph_file() -> String {
    let (_, out, _) = brain_rt(&["build", &fixture_root(), "--json"]);
    let graph = envelope(&out)["result"].clone();
    temp_file("graph", &graph.to_string())
}

/// The whole output of `build --json`, saved the way an agent saves it.
fn saved_build_output() -> String {
    let (_, out, _) = brain_rt(&["build", &fixture_root(), "--json"]);
    temp_file("build-output", &out)
}

#[test]
fn search_accepts_the_saved_output_of_build_json() {
    let (bare, saved) = (built_graph_file(), saved_build_output());
    let (code, out, err) = brain_rt(&["search", &saved, "alpha_fn", "--limit", "5", "--json"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(!envelope(&out)["result"].as_array().unwrap().is_empty());
    let (_, expected, _) = brain_rt(&["search", &bare, "alpha_fn", "--limit", "5", "--json"]);
    assert_eq!(envelope(&out)["result"], envelope(&expected)["result"]);
}

#[test]
fn search_of_a_failed_build_output_is_an_input_error() {
    let (_, out, _) = brain_rt(&["build", "/nonexistent-directory-for-the-test", "--json"]);
    let saved = temp_file("failed-build", &out);
    let (code, _, err) = brain_rt(&["search", &saved, "alpha_fn"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("INPUT_GRAPH"), "{err}");
}

#[test]
fn search_finds_a_symbol_by_substring() {
    let graph = built_graph_file();
    let (code, out, err) = brain_rt(&["search", &graph, "alpha_fn", "--json"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value = envelope(&out);
    let hits = value["result"].as_array().unwrap();
    assert!(!hits.is_empty(), "no hits for alpha_fn");
    assert!(
        hits[0]["id"].as_str().unwrap().contains("alpha_fn"),
        "{}",
        hits[0]
    );
    assert!(
        hits[0]["source_file"]
            .as_str()
            .unwrap()
            .contains("alpha_mod.py"),
        "{}",
        hits[0]
    );
}

#[test]
fn search_limit_caps_the_answer() {
    let graph = built_graph_file();
    for limit in ["1", "2"] {
        let (code, out, err) = brain_rt(&["search", &graph, "mod", "--limit", limit, "--json"]);
        assert_eq!(code, Some(0), "{err}");
        let value = envelope(&out);
        let hits = value["result"].as_array().unwrap();
        assert!(
            hits.len() <= limit.parse::<usize>().unwrap(),
            "{} hits",
            hits.len()
        );
    }
}

/// The multi-word rule (design section 6, defect 1): a query of several
/// words matches the nodes that carry EVERY term; one term behaves as
/// before. The words match anywhere in a node's `label \x01 id \x01
/// source_file` haystack, case-insensitively. The BFS walk from the
/// matches still returns their neighbours — exactly as for one term.
#[test]
fn search_splits_a_multi_word_query_and_matches_every_term() {
    let graph = built_graph_file();
    // two terms: every direct match (hop 0) carries both, wherever they sit
    let (code, out, err) = brain_rt(&["search", &graph, "alpha mod", "--json"]);
    assert_eq!(code, Some(0), "{err}");
    let value = envelope(&out);
    let hits = value["result"].as_array().unwrap();
    let direct = hits.iter().filter(|h| h["hop"] == 0).count();
    assert!(
        direct > 0,
        "the two-word query has no direct matches: {hits:?}"
    );
    for hit in hits.iter().filter(|h| h["hop"] == 0) {
        let hay = format!(
            "{} {} {}",
            hit["id"].as_str().unwrap_or(""),
            hit["label"].as_str().unwrap_or(""),
            hit["source_file"].as_str().unwrap_or("")
        )
        .to_lowercase();
        assert!(
            hay.contains("alpha") && hay.contains("mod"),
            "direct match {hit} does not match every term"
        );
        // a full match exists, so every direct match names its full carry
        assert_eq!(hit["matched_terms"], 2, "direct match {hit}");
    }
    // the word order and the extra blanks change nothing
    let (_, reordered, _) = brain_rt(&["search", &graph, "mod   alpha", "--json"]);
    assert_eq!(envelope(&reordered)["result"], envelope(&out)["result"]);
    // one term is the superset: single-term behaviour is unchanged
    let (_, single, _) = brain_rt(&["search", &graph, "alpha", "--json"]);
    let single_value = envelope(&single);
    let single_hits = single_value["result"].as_array().unwrap();
    let single_direct = single_hits.iter().filter(|h| h["hop"] == 0).count();
    assert!(
        single_direct >= direct,
        "one term matches at least as many nodes: {single_direct} < {direct}"
    );
}

/// The partial fallback (design section 6, item 1, amendment): when no
/// node carries every term, the nodes that carry the most come back,
/// ranked by the matched count, then by the sum of the term scores — this
/// is the query the old single-substring search answered with nothing.
#[test]
fn a_query_with_a_missing_term_returns_the_closest_nodes() {
    let graph = built_graph_file();
    let (code, out, err) = brain_rt(&["search", &graph, "alpha zzz", "--json"]);
    assert_eq!(code, Some(0), "{err}");
    let value = envelope(&out);
    let hits = value["result"].as_array().unwrap();
    assert!(
        !hits.is_empty(),
        "a missing term must not silence the whole answer"
    );
    // "zzz" matches nothing, so every hit carries exactly 1 of the 2 terms
    for hit in hits {
        assert_eq!(hit["matched_terms"], 1, "{hit}");
        assert_eq!(hit["hop"], 0, "the fallback returns matches, not a walk");
    }
    // and the single-term behaviour is intact: "alpha" alone finds at
    // least the same nodes (a full match exists there, so it may find more)
    let (_, single, _) = brain_rt(&["search", &graph, "alpha", "--json"]);
    let single_value = envelope(&single);
    let single_hits = single_value["result"].as_array().unwrap();
    assert!(
        single_hits.len() >= hits.len(),
        "one term finds at least as much"
    );
}

/// The text output names a partial match (design section 6, item 1,
/// amendment): `no full match for "<query>"; closest (<n> of <m> terms):`
/// before the usual hit lines.
#[test]
fn a_partial_match_says_so_in_text_mode() {
    let graph = built_graph_file();
    let (code, out, err) = brain_rt(&["search", &graph, "alpha zzz"]);
    assert_eq!(code, Some(0), "{err}");
    let first = out.lines().next().unwrap();
    assert_eq!(
        first, "no full match for \"alpha zzz\"; closest (1 of 2 terms):",
        "{out}"
    );
    // the hit lines follow in the usual shape
    assert!(out.lines().count() > 1, "{out}");
    assert!(out.contains("hop 0"), "{out}");
    // a full match prints the plain lines, no header
    let (code, full, _) = brain_rt(&["search", &graph, "alpha_fn"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        !full.contains("no full match"),
        "a full match is not announced as partial: {full}"
    );
}

/// The empty result is not silent (design section 6, defect 2): text mode
/// says so; JSON mode keeps the plain empty list.
#[test]
fn a_search_without_hits_says_so_in_text_mode() {
    let graph = built_graph_file();
    let (code, out, err) = brain_rt(&["search", &graph, "zzz_nothing"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out, "no hits for \"zzz_nothing\"\n");
    // a multi-word query reports the whole phrase it searched for
    let (code, out, _) = brain_rt(&["search", &graph, "zzz nothing"]);
    assert_eq!(code, Some(0));
    assert_eq!(out, "no hits for \"zzz nothing\"\n");
    // JSON mode: the empty list, nothing added
    let (code, out, _) = brain_rt(&["search", &graph, "zzz_nothing", "--json"]);
    assert_eq!(code, Some(0));
    assert_eq!(check_json_output(&out), Ok(()));
    assert!(envelope(&out)["result"].as_array().unwrap().is_empty());
}

#[test]
fn a_graph_that_does_not_parse_gives_input_graph_located() {
    let graph = temp_file("graph-bad", "not json at all");
    let (code, out, _) = brain_rt(&["search", &graph, "alpha", "--json"]);
    assert_eq!(code, Some(1));
    let value = envelope(&out);
    assert_eq!(value["errors"][0]["code"], "INPUT_GRAPH");
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with(&graph),
        "the graph file is named: {}",
        value["errors"][0]["location"]
    );
    assert!(value["errors"][0]["location"]["line"].as_u64().unwrap() >= 1);
}

#[test]
fn a_missing_graph_file_is_an_input_error() {
    let (code, out, _) = brain_rt(&["search", "/nonexistent/graph.json", "alpha", "--json"]);
    assert_eq!(code, Some(1));
    assert_eq!(envelope(&out)["errors"][0]["code"], "INPUT_GRAPH");
}

// ── scan ─────────────────────────────────────────────────────────────────────

const SCAN_RULES: &str = r#"{
  "domains": {
    "tool_call": {
      "kind": "tool_call",
      "patterns": {"dangerous_cmd": "(?i)rm\\s+-rf"}
    }
  },
  "packs": [
    {"name": "t", "rules": [
      {"name": "dangerous", "domain": "tool_call", "priority": 5,
       "when": {"prop": "dangerous_cmd_hits", "op": "gt", "value": 0},
       "then": {"labels": ["destruction"], "severity": "critical", "decision": "gate"}}
    ]}
  ]
}"#;

#[test]
fn scan_returns_the_decision_the_rules_say() {
    let rules = temp_file("rules", SCAN_RULES);
    let payload = temp_file(
        "payload",
        r#"{"payloads": {"tool_call": {"tool": "bash", "args": {"cmd": "rm -rf /"}}}}"#,
    );
    let (code, out, err) = brain_rt(&["scan", &rules, &payload, "--json"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value = envelope(&out);
    assert_eq!(value["result"]["decision"], "gate");
    assert_eq!(value["result"]["severity"], "critical");
    let labels: Vec<&str> = value["result"]["labels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap())
        .collect();
    assert!(labels.contains(&"destruction"));
}

#[test]
fn scan_allows_a_clean_payload() {
    let rules = temp_file("rules", SCAN_RULES);
    let payload = temp_file(
        "payload",
        r#"{"payloads": {"tool_call": {"tool": "read_file", "args": {"path": "a.txt"}}}}"#,
    );
    let (code, out, _) = brain_rt(&["scan", &rules, &payload, "--json"]);
    assert_eq!(code, Some(0));
    assert_eq!(envelope(&out)["result"]["decision"], "allow");
}

#[test]
fn rules_that_do_not_compile_give_input_rules_with_the_rule_index() {
    let rules = temp_file(
        "rules-bad",
        r#"{"domains": {"kv": {"kind": "kv"}}, "packs": [{"name": "b", "rules": [{"name": "x", "domain": "kv", "then": {}}]}]}"#,
    );
    let payload = temp_file("payload", r#"{"payloads": {"kv": {}}}"#);
    let (code, out, _) = brain_rt(&["scan", &rules, &payload, "--json"]);
    assert_eq!(code, Some(1));
    let value = envelope(&out);
    assert_eq!(value["errors"][0]["code"], "INPUT_RULES");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("rule 0"),
        "{}",
        value["errors"][0]["message"]
    );
}

/// The rule format is discoverable (design section 6, defect 3): a pack
/// without a `domains` object is refused, and the hint names the command
/// that prints a complete valid example.
#[test]
fn rules_without_domains_hint_at_the_schema_example() {
    let rules = temp_file("rules-nodomains", r#"{"packs": []}"#);
    let payload = temp_file("payload", r#"{"payloads": {}}"#);
    let (code, out, err) = brain_rt(&["scan", &rules, &payload, "--json"]);
    assert_eq!(code, Some(1), "{err}");
    let value = envelope(&out);
    assert_eq!(value["errors"][0]["code"], "INPUT_RULES");
    let hint = value["errors"][0]["hint"].as_str().unwrap();
    assert!(
        hint.contains("brain-rt schema --command scan"),
        "the hint does not point at the schema: {hint}"
    );
}

/// `schema --command scan` carries a complete valid example: an example
/// pack (with its `domains` object) and an example payload that scan
/// decides on (design section 6, defect 3).
#[test]
fn the_scan_schema_example_pack_runs_and_decides() {
    let (code, out, err) = brain_rt(&["schema", "--command", "scan", "--json"]);
    assert_eq!(code, Some(0), "{err}");
    let example = envelope(&out)["result"]["input"]["examples"][0].clone();
    assert!(
        example["rules"]["domains"].is_object(),
        "the example pack has no domains object: {example}"
    );
    assert!(
        example["payload"]["payloads"].is_object(),
        "the example payload is missing: {example}"
    );
    // the example is not decoration: the engine accepts it and decides
    let scan = brain_rt::commands::scan_value(&example["rules"], &example["payload"])
        .expect("the schema's example pack and payload scan");
    assert_eq!(scan.decision, "gate");
    assert!(
        scan.labels.iter().any(|l| l == "destruction"),
        "{}",
        scan.labels.join(",")
    );
}

#[test]
fn a_payload_without_payloads_is_an_input_error() {
    let rules = temp_file("rules", SCAN_RULES);
    let payload = temp_file("payload", r#"{"tool_call": {"tool": "bash"}}"#);
    let (code, out, _) = brain_rt(&["scan", &rules, &payload, "--json"]);
    assert_eq!(code, Some(1));
    assert_eq!(envelope(&out)["errors"][0]["code"], "INPUT_PROGRAM");
}

// ── agent card ───────────────────────────────────────────────────────────────

/// The agent card (design section 9): the same committed SKILL.md a
/// harness loads, at most 400 tokens (1,600 characters), on stdout.
#[test]
fn the_agent_card_is_small_and_the_same_file() {
    let card = include_str!("../agent-card.md");
    assert!(
        card.chars().count() <= 1600,
        "the agent card is {} characters, over the 1,600 limit",
        card.chars().count()
    );
    assert!(card.starts_with("---\nname: brain-rt"), "SKILL.md header");
    assert!(card.contains("description:"), "SKILL.md description");
    for mistake in [
        "replace_block",
        "whitespace",
        "domains",
        "brain-rt schema --command scan",
    ] {
        assert!(
            card.contains(mistake),
            "the card does not mention {mistake}"
        );
    }
    let (code, out, err) = brain_rt(&["--agent-card"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out, card, "--agent-card prints the committed file");
    // and the help names it, so an agent in a shell can find it
    let (_, help, _) = brain_rt(&["--help"]);
    assert!(help.contains("--agent-card"), "help does not name the card");
}

// ── schema ───────────────────────────────────────────────────────────────────

#[test]
fn schema_passes_conformance_for_every_command() {
    let (code, out, err) = brain_rt(&["schema"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    for name in brain_rt::schema::commands() {
        let (code, out, err) = brain_rt(&["schema", "--command", name]);
        assert_eq!(code, Some(0), "schema {name}: {err}");
        assert_eq!(check_json_output(&out), Ok(()), "schema {name}");
        let value = envelope(&out);
        assert!(
            value["result"]["input"].is_object(),
            "schema {name} has no input"
        );
        assert!(
            value["result"]["output"].is_object(),
            "schema {name} has no output"
        );
    }
}

#[test]
fn bare_schema_lists_the_commands() {
    let (code, out, _) = brain_rt(&["schema"]);
    assert_eq!(code, Some(0));
    let value = envelope(&out);
    let listed: Vec<&str> = value["result"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    assert_eq!(listed, brain_rt::schema::commands().to_vec());
}

#[test]
fn an_unknown_schema_command_is_a_usage_error() {
    let (code, out, err) = brain_rt(&["schema", "--command", "frobnicate"]);
    assert_eq!(code, Some(1));
    assert!(out.is_empty());
    assert!(err.contains("Usage: brain-rt"), "{err}");
}

// ── usage, help, version ─────────────────────────────────────────────────────

#[test]
fn an_unknown_command_gives_usage_on_stderr_with_exit_1() {
    let (code, out, err) = brain_rt(&["frobnicate"]);
    assert_eq!(code, Some(1));
    assert!(out.is_empty());
    assert!(err.contains("Usage: brain-rt"), "{err}");
}

#[test]
fn an_unknown_flag_gives_usage_on_stderr_with_exit_1() {
    let (code, out, err) = brain_rt(&["build", &fixture_root(), "--wat"]);
    assert_eq!(code, Some(1));
    assert!(out.is_empty());
    assert!(err.contains("Usage: brain-rt"), "{err}");
}

#[test]
fn help_and_version() {
    let (help_code, help_out, help_err) = brain_rt(&["--help"]);
    assert_eq!(help_code, Some(0), "{help_err}");
    assert!(help_out.contains("Usage: brain-rt"), "{help_out}");
    for name in brain_rt::schema::commands() {
        assert!(help_out.contains(name), "help does not mention {name}");
    }
    let (code, out, _) = brain_rt(&["--version"]);
    assert_eq!(code, Some(0));
    assert_eq!(out.trim(), env!("CARGO_PKG_VERSION"));
}

// ── feature-gated commands ───────────────────────────────────────────────────

/// Without the feature the binary still knows the command and answers
/// `ENV_FEATURE` with exit 3.
#[cfg(not(feature = "onnx"))]
#[test]
fn embed_and_decide_without_the_feature_answer_env_feature() {
    for command in ["embed", "decide"] {
        let (code, out, err) = brain_rt(&[command, "/tmp/weights", "--json"]);
        assert_eq!(code, Some(3), "{command}: {err}");
        assert_eq!(check_json_output(&out), Ok(()));
        let value = envelope(&out);
        assert_eq!(value["errors"][0]["code"], "ENV_FEATURE");
        assert_eq!(
            value["errors"][0]["message"],
            format!("command {command} needs the onnx feature of brain-rt")
        );
        assert_eq!(
            value["errors"][0]["hint"],
            "rebuild brain-rt with --features onnx"
        );
    }
}

#[cfg(not(feature = "daemon"))]
#[test]
fn serve_without_the_feature_answers_env_feature() {
    let (code, out, err) = brain_rt(&["serve", "--json"]);
    assert_eq!(code, Some(3), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value = envelope(&out);
    assert_eq!(value["errors"][0]["code"], "ENV_FEATURE");
    assert_eq!(
        value["errors"][0]["message"],
        "command serve needs the daemon feature of brain-rt"
    );
}

#[cfg(feature = "onnx")]
mod with_onnx {
    use super::*;

    fn text_weights_dir() -> String {
        brain_rt::embed::fixture_weights_dir(true)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn embed_embeds_the_lines_of_stdin() {
        let dir = text_weights_dir();
        let (code, out, err) = brain_rt_stdin(&["embed", &dir, "--json"], "alpha\n\nbeta\n");
        assert_eq!(code, Some(0), "{err}");
        assert_eq!(check_json_output(&out), Ok(()));
        let value = envelope(&out);
        assert_eq!(value["result"]["dim"].as_u64().unwrap(), 32);
        let vectors = value["result"]["vectors"].as_array().unwrap();
        // the empty line is skipped; the two real lines are embedded
        assert_eq!(vectors.len(), 2);
        assert_eq!(vectors[0].as_array().unwrap().len(), 32);
        assert_ne!(vectors[0], vectors[1], "different lines, different vectors");
    }

    /// A weights directory for the `router` decision model.
    fn router_weights_dir() -> String {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/router_tiny.onnx");
        let dir = std::env::temp_dir().join(format!(
            "brain-rt-cli-router-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(&src, dir.join("router.onnx")).unwrap();
        let sha = brain_rt::sha256_hex(&std::fs::read(&src).unwrap());
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"schema":"brain-rt/1","version":1,
                "models":{{"router":{{"kind":"onnx","file":"router.onnx","sha256":"{sha}"}}}}}}"#
            ),
        )
        .unwrap();
        dir.to_string_lossy().into_owned()
    }

    #[test]
    fn decide_chooses_a_budget() {
        let dir = router_weights_dir();
        let features = temp_file("features", "[1, 0, 0, 0]");
        let (code, out, err) = brain_rt(&["decide", &dir, &features, "--json"]);
        assert_eq!(code, Some(0), "{err}");
        assert_eq!(check_json_output(&out), Ok(()));
        let value = envelope(&out);
        assert_eq!(value["result"]["budget"], "normal");
        assert!(value["result"]["confidence"].as_f64().unwrap() > 0.9);
    }
}

#[cfg(feature = "daemon")]
mod with_daemon {
    use super::*;
    use std::net::TcpListener;
    use std::time::Duration;

    /// A free localhost port (bound once, then released: the daemon binds
    /// it again moments later).
    fn free_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    #[test]
    fn serve_answers_health_on_localhost() {
        let port = free_port();
        let mut child = Command::new(env!("CARGO_BIN_EXE_brain-rt"))
            .args(["serve", "--port", &port.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("brain-rt serve runs");
        // poll until the daemon accepts connections (or fail the test)
        let mut connected = false;
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                connected = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(connected, "the daemon never started listening");
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut raw = Vec::new();
        std::io::Read::read_to_end(&mut stream, &mut raw).unwrap();
        let text = String::from_utf8_lossy(&raw).into_owned();
        assert!(text.starts_with("HTTP/1.1 200 OK"), "{text}");
        assert!(text.contains("\"ok\""), "health is JSON: {text}");
        let _ = child.kill();
        let _ = child.wait();
    }
}
