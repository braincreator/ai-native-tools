#![cfg(feature = "mcp")]
//! The MCP server's tests (design section 7): an in-process client — the
//! SDK's own client over a duplex transport — lists the tools, checks the
//! token budget, and calls each tool against the same inputs the CLI
//! answers, expecting the same JSON the CLI's envelope carries in its
//! `result`.

use rmcp::ClientHandler;
use rmcp::RoleClient;
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, ClientConfig};
use rmcp::service::RunningService;

use brain_rt::mcp_server::BrainRtServer;

/// A bare client: it only asks, it answers nothing the server needs.
struct TestClient;

impl ClientHandler for TestClient {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::default()
    }
}

/// One in-process session: the server on one side of a duplex pipe, the
/// client on the other. The server's task is detached; the client is
/// cancelled by the callers (or dropped at the end of the test).
async fn session() -> RunningService<RoleClient, TestClient> {
    let (server_transport, client_transport) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let server = BrainRtServer::new();
        // the service lives until the client hangs up: dropping it right
        // after `serve` would close the pipe under the client
        if let Ok(service) = server.serve(server_transport).await {
            let _ = service.waiting().await;
        }
    });
    TestClient
        .serve(client_transport)
        .await
        .expect("the in-process client connects")
}

/// One tool call: (is_error, the single text content).
async fn call(
    client: &RunningService<RoleClient, TestClient>,
    tool: &'static str,
    arguments: serde_json::Value,
) -> (bool, String) {
    let params = CallToolRequestParams::new(tool).with_arguments(
        arguments
            .as_object()
            .cloned()
            .expect("tool arguments are an object"),
    );
    let result = client.call_tool(params).await.expect("the tool answers");
    let text = result
        .content
        .first()
        .and_then(|content| content.as_text())
        .map(|text| text.text.clone())
        .expect("one text content");
    (result.is_error.unwrap_or(false), text)
}

async fn call_ok(
    client: &RunningService<RoleClient, TestClient>,
    tool: &'static str,
    arguments: serde_json::Value,
) -> serde_json::Value {
    let (is_error, text) = call(client, tool, arguments).await;
    assert!(!is_error, "the call failed: {text}");
    serde_json::from_str(&text).expect("the answer is one JSON value")
}

/// One run of the CLI: (exit code, stdout, stderr).
fn brain_rt(args: &[&str]) -> (Option<i32>, String, String) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_brain-rt"))
        .args(args)
        .output()
        .expect("brain-rt runs");
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// One run of the CLI with text on stdin: (exit code, stdout, stderr).
fn brain_rt_stdin(args: &[&str], input: &str) -> (Option<i32>, String, String) {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_brain-rt"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("brain-rt runs");
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
    } // dropped: EOF for the reader
    let output = child.wait_with_output().unwrap();
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// The parsed `--json` envelope of a CLI run.
fn envelope(out: &str) -> serde_json::Value {
    serde_json::from_str(out.trim()).expect("one JSON envelope on stdout")
}

fn fixture_root() -> String {
    format!("{}/tests/fixtures/build-root", env!("CARGO_MANIFEST_DIR"))
}

/// The CLI's graph of the fixture, as the envelope carries it.
fn cli_graph() -> serde_json::Value {
    let (_, out, _) = brain_rt(&["build", &fixture_root(), "--json"]);
    envelope(&out)["result"].clone()
}

const APPLY_PROGRAM: &str =
    r#"[{"op": "remove_line", "args": [0]}, {"op": "add_line", "args": [1, "inserted\n"]}]"#;

const SCAN_RULES: &str = r#"{
  "domains": {"tool_call": {"kind": "tool_call", "patterns": {"dangerous_cmd": "(?i)rm\\s+-rf"}}},
  "packs": [
    {"name": "t", "rules": [
      {"name": "dangerous", "domain": "tool_call", "priority": 5,
       "when": {"prop": "dangerous_cmd_hits", "op": "gt", "value": 0},
       "then": {"labels": ["destruction"], "severity": "critical", "decision": "gate"}}
    ]}
  ]
}"#;

// ── the tools/list budget (design section 2) ─────────────────────────────────

/// The JSON of `tools/list` stays under 6,000 characters and the server
/// exposes at most six tools — the budget a harness pays on every turn.
#[tokio::test]
async fn the_tools_list_stays_under_the_budget() {
    let client = session().await;
    let listing = client.list_tools(None).await.expect("tools are listed");
    assert!(
        listing.tools.len() <= 6,
        "{} tools, over the limit of six",
        listing.tools.len()
    );
    let json = serde_json::to_string(&listing).expect("the listing serializes");
    let size = json.chars().count();
    assert!(
        size < 6000,
        "tools/list is {size} characters, over the budget of 6,000: {json}"
    );
    let mut names: Vec<&str> = listing
        .tools
        .iter()
        .map(|tool| tool.name.as_ref())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "apply_edit",
            "brain_rt_schema",
            "build_graph",
            "scan_rules",
            "search_graph",
        ],
        "the five tools of design section 5, exactly"
    );
    // every description says what the tool does in a few sentences — a
    // description of none is a name without a contract
    for tool in &listing.tools {
        assert!(
            tool.description
                .as_ref()
                .is_some_and(|d| d.chars().count() > 40),
            "{} has no real description",
            tool.name
        );
    }
    client.cancel().await.expect("the session ends");
}

// ── apply_edit ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn apply_edit_returns_what_the_cli_returns() {
    let program: serde_json::Value = serde_json::from_str(APPLY_PROGRAM).unwrap();
    let (_, out, _) = brain_rt_stdin(
        &["apply", "--program", APPLY_PROGRAM, "--json"],
        "a\nb\nc\n",
    );
    let expected = envelope(&out)["result"].clone();

    let client = session().await;
    let answer = call_ok(
        &client,
        "apply_edit",
        serde_json::json!({"program": program, "text": "a\nb\nc\n"}),
    )
    .await;
    assert_eq!(answer, expected, "the tool and the CLI agree");
    assert_eq!(answer["new_text"], "b\ninserted\nc\n");
    assert_eq!(answer["add_lines"], 1);
    assert_eq!(answer["remove_lines"], 1);
    assert!(answer["signature"].is_string(), "the signature is there");
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn an_unappliable_program_is_a_tool_error_naming_input_apply() {
    let client = session().await;
    let (is_error, text) = call(
        &client,
        "apply_edit",
        serde_json::json!({
            "program": serde_json::json!([{"op": "remove_line", "args": [99]}]),
            "text": "a\nb\nc\n"
        }),
    )
    .await;
    assert!(is_error, "the refusal is an is_error result: {text}");
    assert!(
        text.starts_with("INPUT_APPLY"),
        "the text names the code: {text}"
    );
    assert!(text.contains(" — "), "the text carries a hint: {text}");
    client.cancel().await.unwrap();
}

// ── build_graph ───────────────────────────────────────────────────────────────

#[tokio::test]
async fn build_graph_with_include_graph_returns_what_the_cli_returns() {
    let client = session().await;
    let answer = call_ok(
        &client,
        "build_graph",
        serde_json::json!({"root": fixture_root(), "include_graph": true}),
    )
    .await;
    assert_eq!(answer, cli_graph(), "the tool and the CLI agree");
    client.cancel().await.unwrap();
}

/// The default output keeps the graph out of the context (design section
/// 9): counts and milliseconds, and the graph on disk under the session's
/// temporary directory — the file the CLI's build would have printed.
#[tokio::test]
async fn build_graph_by_default_returns_counts_and_a_path() {
    let client = session().await;
    let answer = call_ok(
        &client,
        "build_graph",
        serde_json::json!({"root": fixture_root()}),
    )
    .await;
    let expected = cli_graph();
    let expected_nodes = expected["nodes"].as_array().unwrap().len();
    let expected_links = expected["links"].as_array().unwrap().len();
    assert_eq!(answer["nodes"], expected_nodes, "the node count");
    assert_eq!(answer["links"], expected_links, "the link count");
    assert!(
        answer["milliseconds"].as_f64().unwrap() >= 0.0,
        "the milliseconds are there: {answer}"
    );
    let path = answer["path"].as_str().expect("the path of the graph file");
    let written = std::fs::read_to_string(path).expect("the graph file exists");
    let on_disk: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(on_disk, expected, "the file holds the same graph");
    assert!(
        path.contains(std::env::temp_dir().to_str().unwrap().trim_end_matches('/')),
        "the file is under the system's temporary directory: {path}"
    );
    // the file is named by the root (a hash of it), so a second root in one
    // session never silently overwrites the first one's graph
    let name = std::path::Path::new(path)
        .file_name()
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        name.starts_with("graph-") && name.ends_with(".json") && name != "graph.json",
        "the file name carries the root: {name}"
    );
    let second_root = format!("{}/src", env!("CARGO_MANIFEST_DIR"));
    let answer2 = call_ok(
        &client,
        "build_graph",
        serde_json::json!({"root": second_root}),
    )
    .await;
    let path2 = answer2["path"].as_str().expect("the second path");
    assert_ne!(path, path2, "a different root, a different file");
    assert!(
        std::path::Path::new(path).exists() && std::path::Path::new(path2).exists(),
        "both graph files exist"
    );
    client.cancel().await.unwrap();
}

/// A numeric argument outside what the CLI accepts comes back as the
/// contract's text (INPUT_TYPE), not the SDK's deserialization message
/// (review minor): `limit` is validated leniently after a wide
/// deserialization.
#[tokio::test]
async fn an_out_of_range_limit_is_refused_in_the_contract_s_text() {
    let client = session().await;
    for limit in [0.0, -5.0, 1.5] {
        let (is_error, text) = call(
            &client,
            "search_graph",
            serde_json::json!({
                "root": fixture_root(),
                "query": "alpha",
                "limit": limit,
            }),
        )
        .await;
        assert!(is_error, "limit {limit}: the call should be refused");
        assert!(
            text.starts_with("INPUT_TYPE"),
            "limit {limit}: the text names the contract code: {text}"
        );
    }
    // a value inside the range goes through, whatever its size
    let answer = call_ok(
        &client,
        "search_graph",
        serde_json::json!({
            "root": fixture_root(),
            "query": "alpha",
            "limit": 300,
        }),
    )
    .await;
    assert!(
        answer.as_array().unwrap().len() <= 300,
        "a large but valid limit works"
    );
    client.cancel().await.unwrap();
}

// ── search_graph ──────────────────────────────────────────────────────────────

/// The graph passed as JSON: the same hits as the CLI's search.
#[tokio::test]
async fn search_graph_over_a_json_graph_returns_the_cli_hits() {
    let graph = cli_graph();
    let graph_file = std::env::temp_dir().join(format!(
        "brain-rt-mcp-test-graph-{}.json",
        std::process::id()
    ));
    std::fs::write(&graph_file, graph.to_string()).unwrap();
    let (_, out, _) = brain_rt(&[
        "search",
        graph_file.to_str().unwrap(),
        "alpha mod",
        "--json",
    ]);
    let expected = envelope(&out)["result"].clone();
    assert!(!expected.as_array().unwrap().is_empty());

    let client = session().await;
    let answer = call_ok(
        &client,
        "search_graph",
        serde_json::json!({"graph": graph, "query": "alpha mod"}),
    )
    .await;
    assert_eq!(answer, expected, "the tool and the CLI agree");
    client.cancel().await.unwrap();
}

/// The composite form (design section 9): a root directory, built in
/// memory — one call where the CLI needs two, the graph never leaving the
/// server; the hits are the CLI's.
#[tokio::test]
async fn search_graph_from_a_root_builds_and_searches_in_one_call() {
    let graph_file = std::env::temp_dir().join(format!(
        "brain-rt-mcp-test-graph-{}.json",
        std::process::id()
    ));
    let (_, out, _) = brain_rt(&["build", &fixture_root(), "--json"]);
    std::fs::write(&graph_file, envelope(&out)["result"].to_string()).unwrap();
    let (_, out, _) = brain_rt(&["search", graph_file.to_str().unwrap(), "gamma", "--json"]);
    let expected = envelope(&out)["result"].clone();
    assert!(!expected.as_array().unwrap().is_empty());

    let client = session().await;
    let answer = call_ok(
        &client,
        "search_graph",
        serde_json::json!({"root": fixture_root(), "query": "gamma"}),
    )
    .await;
    assert_eq!(answer, expected, "build then search, one call, same hits");
    // both arguments together are refused
    let (is_error, text) = call(
        &client,
        "search_graph",
        serde_json::json!({
            "root": fixture_root(),
            "graph": serde_json::json!({"nodes": [], "links": []}),
            "query": "x"
        }),
    )
    .await;
    assert!(is_error);
    assert!(text.starts_with("INPUT_GRAPH"), "{text}");
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn search_graph_without_graph_or_root_is_refused() {
    let client = session().await;
    let (is_error, text) = call(&client, "search_graph", serde_json::json!({"query": "x"})).await;
    assert!(is_error);
    assert!(text.starts_with("INPUT_GRAPH"), "{text}");
    client.cancel().await.unwrap();
}

// ── scan_rules ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn scan_rules_returns_what_the_cli_returns() {
    let rules_file = std::env::temp_dir().join(format!(
        "brain-rt-mcp-test-rules-{}.json",
        std::process::id()
    ));
    let payload_file = std::env::temp_dir().join(format!(
        "brain-rt-mcp-test-payload-{}.json",
        std::process::id()
    ));
    std::fs::write(&rules_file, SCAN_RULES).unwrap();
    std::fs::write(
        &payload_file,
        r#"{"payloads": {"tool_call": {"tool": "bash", "args": {"cmd": "rm -rf /"}}}}"#,
    )
    .unwrap();
    let (_, out, _) = brain_rt(&[
        "scan",
        rules_file.to_str().unwrap(),
        payload_file.to_str().unwrap(),
        "--json",
    ]);
    let expected = envelope(&out)["result"].clone();
    assert_eq!(expected["decision"], "gate");

    let client = session().await;
    let answer = call_ok(
        &client,
        "scan_rules",
        serde_json::json!({
            "rules": serde_json::from_str::<serde_json::Value>(SCAN_RULES).unwrap(),
            "payload": serde_json::json!({
                "payloads": {"tool_call": {"tool": "bash", "args": {"cmd": "rm -rf /"}}}
            }),
        }),
    )
    .await;
    // the cost_us field times each run, so everything but it must agree
    let strip_cost = |mut v: serde_json::Value| {
        v["cost_us"] = serde_json::json!(0.0);
        v
    };
    assert_eq!(
        strip_cost(answer),
        strip_cost(expected),
        "the tool and the CLI agree on decision, labels, severity, matches"
    );
    client.cancel().await.unwrap();
}

/// A pack that does not parse — no `domains` object — is refused with
/// INPUT_RULES and the hint that names the schema example.
#[tokio::test]
async fn a_pack_that_does_not_parse_is_a_tool_error_naming_input_rules() {
    let client = session().await;
    let (is_error, text) = call(
        &client,
        "scan_rules",
        serde_json::json!({
            "rules": {"packs": []},
            "payload": {"payloads": {}},
        }),
    )
    .await;
    assert!(is_error, "the refusal is an is_error result: {text}");
    assert!(text.starts_with("INPUT_RULES"), "{text}");
    assert!(
        text.contains("brain-rt schema --command scan"),
        "the hint points at the example: {text}"
    );
    client.cancel().await.unwrap();
}

// ── brain_rt_schema ───────────────────────────────────────────────────────────

#[tokio::test]
async fn brain_rt_schema_returns_what_the_cli_returns() {
    let client = session().await;
    for command in brain_rt::schema::commands() {
        let (_, out, _) = brain_rt(&["schema", "--command", command, "--json"]);
        let expected = envelope(&out)["result"].clone();
        let answer = call_ok(
            &client,
            "brain_rt_schema",
            serde_json::json!({"command": command}),
        )
        .await;
        assert_eq!(answer, expected, "schema {command}");
    }
    let (_, out, _) = brain_rt(&["schema", "--json"]);
    let expected = envelope(&out)["result"].clone();
    let answer = call_ok(&client, "brain_rt_schema", serde_json::json!({})).await;
    assert_eq!(answer, expected, "the command list");
    client.cancel().await.unwrap();
}
