#![cfg(feature = "mcp")]
//! The MCP server under test: the SDK's own client runs against the server
//! over an in-memory transport, lists the tools and calls each one against
//! the fixtures. Every answer is compared with what the CLI prints for the
//! same input, so the MCP surface and the CLI cannot drift.

use std::process::Command;

use rmcp::{
    RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult, JsonObject, ListToolsResult},
    service::RunningService,
};

fn fixture(name: &str) -> String {
    format!(
        "{}/tests/fixtures/timelines/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn cli(args: &[&str]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_reel"))
        .args(args)
        .output()
        .expect("reel runs");
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

/// The `result` the CLI puts in its envelope for a command that exits 0.
fn cli_result(args: &[&str]) -> serde_json::Value {
    let (code, out) = cli(args);
    assert_eq!(code, Some(0), "the CLI failed: {out}");
    let envelope: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    envelope["result"].clone()
}

/// The server and the SDK's own client, over one in-memory transport. The
/// server task is left running; the runtime drops it with the test.
async fn client() -> RunningService<RoleClient, ()> {
    let (client_transport, server_transport) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let server = reel::mcp::ReelServer::new()
            .serve(server_transport)
            .await
            .expect("the reel server initializes");
        // The service lives until the client walks away.
        let _ = server.waiting().await;
    });
    ().serve(client_transport)
        .await
        .expect("the client initializes")
}

/// One `tools/call`: the tool by name with a JSON object of arguments.
async fn call(
    client: &RunningService<RoleClient, ()>,
    tool: &str,
    arguments: serde_json::Value,
) -> CallToolResult {
    let serde_json::Value::Object(arguments) = arguments else {
        panic!("the arguments of a tool call are an object");
    };
    let arguments: JsonObject = arguments;
    client
        .call_tool(CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments))
        .await
        .expect("the call is answered, not a protocol error")
}

/// The one text block of an answer, success or error.
fn text(result: &CallToolResult) -> &str {
    let Some(content) = result.content.first() else {
        panic!("the answer carries one text block: {result:?}");
    };
    let Some(text) = content.as_text() else {
        panic!("the answer's block is text: {content:?}");
    };
    text.text.as_str()
}

/// The compact JSON payload of a successful answer.
fn payload(result: &CallToolResult) -> serde_json::Value {
    assert_ne!(result.is_error, Some(true), "the call failed: {result:?}");
    serde_json::from_str(text(result)).expect("the payload is JSON")
}

#[tokio::test]
async fn the_four_tools_are_listed() {
    let client = client().await;
    let ListToolsResult { tools, .. } = client.list_tools(None).await.unwrap();
    let mut names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "reel_schema",
            "render_contact_sheet",
            "render_frame",
            "validate_timeline"
        ]
    );
}

#[tokio::test]
async fn the_tools_list_stays_under_the_token_budget() {
    let client = client().await;
    let list = client.list_tools(None).await.unwrap();
    // Design section 2: at most six tools, `tools/list` under 6,000
    // characters. Measured, not claimed.
    let json = serde_json::to_string(&list).unwrap();
    assert!(
        json.chars().count() < 6000,
        "tools/list is {} characters: {json}",
        json.chars().count()
    );
    assert!(
        list.tools.len() <= 6,
        "{} tools is over the budget",
        list.tools.len()
    );
}

#[tokio::test]
async fn validate_timeline_returns_what_the_cli_returns() {
    let client = client().await;
    let timeline = fixture("basic.toml");
    let answer = call(
        &client,
        "validate_timeline",
        serde_json::json!({ "timeline": timeline }),
    )
    .await;
    assert_eq!(
        payload(&answer),
        cli_result(&["validate", &timeline, "--json"])
    );
}

#[tokio::test]
async fn render_frame_returns_what_the_cli_returns() {
    let client = client().await;
    let timeline = fixture("basic.toml");
    let out = std::env::temp_dir().join(format!("reel-mcp-frame-{}.png", std::process::id()));
    let out = out.to_str().unwrap().to_owned();

    // The server writes first; the CLI is forced over the same file, so the
    // two answers carry the same path.
    let answer = call(
        &client,
        "render_frame",
        serde_json::json!({ "timeline": timeline, "at": 1.0, "scale": 0.25, "out": out }),
    )
    .await;
    let from_server = payload(&answer);
    let from_cli = cli_result(&[
        "frame", &timeline, "--at", "1.0", "--scale", "0.25", "--out", &out, "--force", "--json",
    ]);
    assert_eq!(
        from_server, from_cli,
        "the MCP frame and the CLI frame disagree"
    );
    assert_eq!(from_server["width"], 480);
    let _ = std::fs::remove_file(&out);
}

#[tokio::test]
async fn render_contact_sheet_returns_what_the_cli_returns_plus_the_tile_times() {
    let client = client().await;
    let timeline = fixture("basic.toml");
    let out = std::env::temp_dir().join(format!("reel-mcp-sheet-{}.png", std::process::id()));
    let out = out.to_str().unwrap().to_owned();

    let answer = call(
        &client,
        "render_contact_sheet",
        serde_json::json!({ "timeline": timeline, "per_scene": 2, "scale": 0.25, "out": out }),
    )
    .await;
    let from_server = payload(&answer);
    let from_cli = cli_result(&[
        "contact-sheet",
        &timeline,
        "--per-scene",
        "2",
        "--scale",
        "0.25",
        "--out",
        &out,
        "--force",
        "--json",
    ]);

    // Everything the CLI reports, the server reports the same.
    let mut server_without_times = from_server.clone();
    let tile_times = server_without_times
        .as_object_mut()
        .unwrap()
        .remove("tile_times")
        .expect("the sheet reports its tile times");
    assert_eq!(server_without_times, from_cli);
    assert_eq!(from_server["tiles"], 4);

    // The tile times are the middle of each slice: two per scene, none on a
    // boundary.
    assert_eq!(
        tile_times,
        serde_json::json!([0.75, 2.25, 3.5, 4.5]),
        "the tile times are start + duration x (i + 0.5) / n"
    );
    // No image data travels back, only the path.
    let report = serde_json::to_string(&from_server).unwrap();
    assert!(
        report.len() < 600,
        "the sheet report carries no image data: {report}"
    );
    let _ = std::fs::remove_file(&out);
}

#[tokio::test]
async fn reel_schema_returns_what_the_cli_returns() {
    let client = client().await;
    for (command, cli_args) in [
        (None, vec!["schema"]),
        (Some("timeline"), vec!["schema"]),
        (Some("validate"), vec!["schema", "--validate"]),
        (Some("frame"), vec!["schema", "--frame"]),
        (Some("sheet"), vec!["schema", "--sheet"]),
    ] {
        let mut arguments = serde_json::json!({});
        if let Some(command) = command {
            arguments["command"] = serde_json::json!(command);
        }
        let answer = call(&client, "reel_schema", arguments).await;
        assert_eq!(
            payload(&answer),
            cli_result(&cli_args),
            "the schema for {command:?} disagrees with the CLI"
        );
    }
}

#[tokio::test]
async fn a_broken_timeline_is_a_tool_error_with_the_input_code_and_the_hint() {
    let client = client().await;
    // A file that does not parse.
    let answer = call(
        &client,
        "validate_timeline",
        serde_json::json!({ "timeline": fixture("broken-syntax.toml") }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true), "a broken file is an error");
    let report = text(&answer);
    assert!(
        report.starts_with("INPUT_TOML:"),
        "the report names the code first: {report}"
    );
    assert!(
        report.contains("— "),
        "the report separates the hint with an em dash: {report}"
    );

    // A file that does not exist at all, where the hint is fixed text.
    let answer = call(
        &client,
        "validate_timeline",
        serde_json::json!({ "timeline": "/nonexistent/reel-mcp-nope.toml" }),
    )
    .await;
    let report = text(&answer);
    assert!(report.starts_with("INPUT_TOML:"), "{report}");
    assert!(
        report.contains("check that the path points at the timeline file"),
        "the report carries the hint: {report}"
    );
}

#[tokio::test]
async fn render_frame_without_out_writes_under_the_session_directory() {
    let client = client().await;
    let answer = call(
        &client,
        "render_frame",
        serde_json::json!({ "timeline": fixture("basic.toml"), "at": 1.0 }),
    )
    .await;
    let result = payload(&answer);
    let session = std::env::temp_dir()
        .join("reel-mcp")
        .join(std::process::id().to_string());
    let path = result["path"].as_str().unwrap();
    assert!(
        path.starts_with(session.to_str().unwrap()),
        "the frame goes under <temp>/reel-mcp/<pid>/: {path}"
    );
    assert!(path.ends_with("reel-frame-1s.png"), "{path}");
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn render_frame_refuses_an_existing_file_without_overwrite() {
    let client = client().await;
    let out = std::env::temp_dir().join(format!("reel-mcp-overwrite-{}.png", std::process::id()));
    let out = out.to_str().unwrap().to_owned();
    std::fs::write(&out, b"stale").unwrap();

    let answer = call(
        &client,
        "render_frame",
        serde_json::json!({ "timeline": fixture("basic.toml"), "at": 1.0, "out": out }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true));
    let report = text(&answer);
    assert!(
        report.starts_with("INPUT_OUT_EXISTS:"),
        "an existing file is refused: {report}"
    );
    assert!(
        report.contains("choose another path with --out"),
        "{report}"
    );
    assert_eq!(
        std::fs::read(&out).unwrap(),
        b"stale",
        "nothing was overwritten"
    );

    let answer = call(
        &client,
        "render_frame",
        serde_json::json!({ "timeline": fixture("basic.toml"), "at": 1.0, "out": out, "overwrite": true }),
    )
    .await;
    assert_ne!(
        answer.is_error,
        Some(true),
        "overwrite writes anyway: {answer:?}"
    );
    let _ = std::fs::remove_file(&out);
}

#[tokio::test]
async fn a_scale_or_per_scene_outside_its_range_reports_the_cli_input_type() {
    let client = client().await;
    let timeline = fixture("basic.toml");
    let out = std::env::temp_dir().join(format!("reel-mcp-scale-{}.png", std::process::id()));
    let out = out.to_str().unwrap().to_owned();

    let answer = call(
        &client,
        "render_frame",
        serde_json::json!({ "timeline": timeline, "at": 1.0, "scale": 2.0, "out": out }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true));
    let report = text(&answer);
    assert!(report.starts_with("INPUT_TYPE:"), "{report}");
    assert!(
        report.contains("which is not a fraction of the output size"),
        "{report}"
    );

    for per_scene in [0, 13] {
        let answer = call(
            &client,
            "render_contact_sheet",
            serde_json::json!({ "timeline": timeline, "per_scene": per_scene, "out": out }),
        )
        .await;
        assert_eq!(answer.is_error, Some(true), "per_scene {per_scene}");
        let report = text(&answer);
        assert!(report.starts_with("INPUT_TYPE:"), "{report}");
        assert!(
            report.contains("from 1 to 12"),
            "the hint names the range: {report}"
        );
        assert!(
            std::fs::metadata(&out).is_err(),
            "no PNG is written when the arguments are refused"
        );
    }
    let _ = std::fs::remove_file(&out);
}

#[tokio::test]
async fn an_unknown_schema_command_reports_the_input_type() {
    let client = client().await;
    let answer = call(
        &client,
        "reel_schema",
        serde_json::json!({ "command": "video" }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true));
    let report = text(&answer);
    assert!(report.starts_with("INPUT_TYPE:"), "{report}");
    assert!(report.contains("\"validate\""), "{report}");
}

#[tokio::test]
async fn a_per_scene_wider_than_any_fixed_width_count_reports_the_contract_text() {
    // 300 does not fit u8: it must reach the tool's own rule, not the SDK's
    // parameter deserializer, and come back as the contract's INPUT_TYPE
    // with the value quoted as written and the range in the hint.
    let client = client().await;
    let timeline = fixture("basic.toml");
    let out = std::env::temp_dir().join(format!("reel-mcp-perscene-{}.png", std::process::id()));
    let out = out.to_str().unwrap().to_owned();
    let answer = call(
        &client,
        "render_contact_sheet",
        serde_json::json!({ "timeline": timeline, "per_scene": 300, "out": out }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true));
    let report = text(&answer);
    assert!(report.starts_with("INPUT_TYPE:"), "{report}");
    assert!(
        report.contains("--per-scene is \"300\", which is not a number of frames per scene"),
        "{report}"
    );
    assert!(report.contains("from 1 to 12"), "{report}");
    assert!(
        std::fs::metadata(&out).is_err(),
        "no PNG is written when the argument is refused"
    );
}

#[tokio::test]
async fn a_time_or_scale_of_the_wrong_kind_reports_the_contract_text() {
    let client = client().await;
    let timeline = fixture("basic.toml");

    // A string where a number of seconds is expected.
    let answer = call(
        &client,
        "render_frame",
        serde_json::json!({ "timeline": timeline, "at": "soon" }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true));
    let report = text(&answer);
    assert!(report.starts_with("INPUT_TYPE:"), "{report}");
    assert!(report.contains("--at is \"soon\""), "{report}");
    assert!(report.contains("a number of seconds"), "{report}");

    // The same for a scale, and for a per-scene count of the wrong kind.
    let answer = call(
        &client,
        "render_frame",
        serde_json::json!({ "timeline": timeline, "at": 1.0, "scale": "half" }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true));
    let report = text(&answer);
    assert!(report.starts_with("INPUT_TYPE:"), "{report}");
    assert!(report.contains("--scale is \"half\""), "{report}");
    assert!(report.contains("fraction"), "{report}");

    let out = std::env::temp_dir().join(format!("reel-mcp-kind-{}.png", std::process::id()));
    let out = out.to_str().unwrap().to_owned();
    let answer = call(
        &client,
        "render_contact_sheet",
        serde_json::json!({ "timeline": timeline, "per_scene": true, "out": out }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true));
    let report = text(&answer);
    assert!(report.starts_with("INPUT_TYPE:"), "{report}");
    assert!(report.contains("--per-scene is \"true\""), "{report}");
    assert!(
        std::fs::metadata(&out).is_err(),
        "no PNG is written when the argument is refused"
    );
}
