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

fn design(name: &str) -> String {
    format!(
        "{}/tests/fixtures/designs/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn cli(args: &[&str]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_artboard"))
        .args(args)
        .output()
        .expect("artboard runs");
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

/// The envelope the CLI prints for a command that may exit non-zero while
/// still answering: `artboard lint` on a design with error findings puts
/// the report in `result` and exits 1 (the verdict, not an envelope error).
fn cli_envelope(args: &[&str]) -> (Option<i32>, serde_json::Value) {
    let (code, out) = cli(args);
    let envelope: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    (code, envelope["result"].clone())
}

/// The server and the SDK's own client, over one in-memory transport. The
/// server task is left running; the runtime drops it with the test.
async fn client() -> RunningService<RoleClient, ()> {
    let (client_transport, server_transport) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let server = artboard::mcp::ArtboardServer::new()
            .serve(server_transport)
            .await
            .expect("the artboard server initializes");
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

/// A unique path in the temporary directory, so no two tests — and no two
/// runs, should the operating system reuse a process id — ever share one.
fn temp_path(tag: &str, extension: &str) -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!(
            "artboard-mcp-{tag}-{}-{unique}.{extension}",
            std::process::id()
        ))
        .to_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn the_five_tools_are_listed() {
    let client = client().await;
    let ListToolsResult { tools, .. } = client.list_tools(None).await.unwrap();
    let mut names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "artboard_schema",
            "export_svg",
            "inspect_geometry",
            "lint_design",
            "render_png"
        ]
    );
}

#[tokio::test]
async fn the_tools_list_stays_under_the_token_budget() {
    let client = client().await;
    let list = client.list_tools(None).await.unwrap();
    // The MCP budget rule: at most six tools per server, `tools/list` JSON
    // under 6,000 characters. Measured, not claimed; at this stage's five
    // tools the real number is 4,099 characters.
    let json = serde_json::to_string(&list).unwrap();
    let size = json.chars().count();
    assert!(
        size < 6000,
        "tools/list is {size} characters, over the budget: {json}"
    );
    assert!(
        list.tools.len() <= 6,
        "{} tools is over the budget",
        list.tools.len()
    );
}

#[tokio::test]
async fn lint_design_returns_what_the_cli_returns() {
    let client = client().await;

    // The clean fixture: `ok`, an empty findings list.
    let poster = design("poster.toml");
    let answer = call(
        &client,
        "lint_design",
        serde_json::json!({ "file": poster }),
    )
    .await;
    assert_eq!(payload(&answer), cli_result(&["lint", &poster, "--json"]));

    // The overlap fixture: the CLI answers with the report and exits 1;
    // the tool answers with the same report, not a tool error — the
    // findings are the payload, exactly as they are the envelope's result.
    let overlapping = design("overlapping.toml");
    let answer = call(
        &client,
        "lint_design",
        serde_json::json!({ "file": overlapping }),
    )
    .await;
    let report = payload(&answer);
    let (code, from_cli) = cli_envelope(&["lint", &overlapping, "--json"]);
    assert_eq!(code, Some(1), "the CLI exits 1 on an error finding");
    assert_eq!(report, from_cli);
    assert_eq!(report["clean"], false);
    assert_eq!(report["findings"][0]["rule"], "overlap");
}

#[tokio::test]
async fn inspect_geometry_returns_what_the_cli_returns() {
    let client = client().await;
    let design = design("two-frames.toml");

    let answer = call(
        &client,
        "inspect_geometry",
        serde_json::json!({ "file": design }),
    )
    .await;
    assert_eq!(
        payload(&answer),
        cli_result(&["inspect", &design, "--json"])
    );

    let answer = call(
        &client,
        "inspect_geometry",
        serde_json::json!({ "file": design, "frame": "second" }),
    )
    .await;
    let result = payload(&answer);
    assert_eq!(
        result,
        cli_result(&["inspect", &design, "--frame", "second", "--json"])
    );
    assert_eq!(result["frames"].as_array().unwrap().len(), 1);
    assert_eq!(result["frames"][0]["id"], "second");
}

#[tokio::test]
async fn export_svg_with_a_frame_returns_what_the_cli_returns() {
    let client = client().await;
    let design = design("poster.toml");
    let out = temp_path("svg-frame", "svg");

    // The server writes first; the CLI is forced over the same file, so
    // the two answers carry the same path and byte size.
    let answer = call(
        &client,
        "export_svg",
        serde_json::json!({ "file": design, "frame": "poster", "out": out, "overwrite": true }),
    )
    .await;
    let from_server = payload(&answer);
    let from_cli = cli_result(&[
        "svg", &design, "--frame", "poster", "--out", &out, "--force", "--json",
    ]);
    assert_eq!(
        from_server, from_cli,
        "the MCP svg and the CLI svg disagree"
    );
    assert_eq!(from_server["files"][0]["frame"], "poster");
    let _ = std::fs::remove_file(&out);
}

#[tokio::test]
async fn export_svg_without_a_frame_returns_what_the_cli_returns() {
    let client = client().await;
    let design = design("two-frames.toml");
    let dir = std::env::temp_dir().join(format!("artboard-mcp-svg-dir-{}", std::process::id()));
    // The command writes into the directory, it does not create it — the
    // server keeps the CLI's rule exactly.
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.to_str().unwrap().to_owned();

    // Without frame, `out` is a directory: one SVG per frame, named by the
    // frame's id — the command's own rule, unchanged.
    let answer = call(
        &client,
        "export_svg",
        serde_json::json!({ "file": design, "out": dir, "overwrite": true }),
    )
    .await;
    let from_server = payload(&answer);
    let from_cli = cli_result(&["svg", &design, "--out", &dir, "--force", "--json"]);
    assert_eq!(
        from_server, from_cli,
        "the MCP svg and the CLI svg disagree"
    );
    let files = from_server["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "one file per frame");
    assert_eq!(files[0]["frame"], "first");
    assert_eq!(files[1]["frame"], "second");
}

#[tokio::test]
async fn export_svg_without_a_frame_or_out_writes_one_file_per_frame_into_the_session_directory() {
    let client = client().await;
    let design = design("two-frames.toml");

    let answer = call(&client, "export_svg", serde_json::json!({ "file": design })).await;
    let result = payload(&answer);
    let session = std::env::temp_dir()
        .join("artboard-mcp")
        .join(std::process::id().to_string());
    let files = result["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "one file per frame");
    for file in files {
        let path = file["path"].as_str().unwrap();
        assert!(
            path.starts_with(session.to_str().unwrap()),
            "the SVG goes under <temp>/artboard-mcp/<pid>/: {path}"
        );
        assert!(path.ends_with(".svg"), "{path}");
        let bytes = std::fs::read(path).unwrap();
        assert!(bytes.starts_with(b"<svg"), "the file is the SVG: {path}");
        assert_eq!(
            file["bytes"].as_u64().unwrap(),
            bytes.len() as u64,
            "the reported size is the file's"
        );
        let _ = std::fs::remove_file(path);
    }
}

#[tokio::test]
async fn render_png_returns_what_the_cli_returns() {
    let client = client().await;
    let design = design("two-frames.toml");
    let out = temp_path("png", "png");

    // The server writes first; the CLI is forced over the same file, so
    // the two answers carry the same path, width and height.
    let answer = call(
        &client,
        "render_png",
        serde_json::json!({
            "file": design, "frame": "second", "scale": 0.5, "out": out, "overwrite": true
        }),
    )
    .await;
    let from_server = payload(&answer);
    let from_cli = cli_result(&[
        "png", &design, "--frame", "second", "--scale", "0.5", "--out", &out, "--force", "--json",
    ]);
    assert_eq!(
        from_server, from_cli,
        "the MCP png and the CLI png disagree"
    );
    assert_eq!(from_server["width"], 100);
    assert_eq!(from_server["height"], 100);
    let bytes = std::fs::read(&out).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
    let _ = std::fs::remove_file(&out);
}

#[tokio::test]
async fn render_png_without_out_writes_under_the_session_directory() {
    let client = client().await;
    let design = design("two-frames.toml");

    let answer = call(
        &client,
        "render_png",
        serde_json::json!({ "file": design, "scale": 0.25 }),
    )
    .await;
    let result = payload(&answer);
    let session = std::env::temp_dir()
        .join("artboard-mcp")
        .join(std::process::id().to_string());
    let path = result["path"].as_str().unwrap();
    assert!(
        path.starts_with(session.to_str().unwrap()),
        "the PNG goes under <temp>/artboard-mcp/<pid>/: {path}"
    );
    // The first frame is drawn when no frame is named, as the CLI does.
    assert!(path.ends_with("artboard.png"), "{path}");
    assert_eq!(result["width"], 50);
    assert_eq!(result["height"], 50);
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn artboard_schema_returns_what_the_cli_returns() {
    let client = client().await;
    for (command, cli_args) in [
        (None, vec!["schema"]),
        (Some("file"), vec!["schema", "--file"]),
        (Some("lint"), vec!["schema", "--lint"]),
        (Some("inspect"), vec!["schema", "--inspect"]),
        (Some("svg"), vec!["schema", "--svg"]),
        (Some("png"), vec!["schema", "--png"]),
    ] {
        let mut arguments = serde_json::json!({});
        if let Some(command) = command {
            arguments["command"] = serde_json::json!(command);
        }
        let answer = call(&client, "artboard_schema", arguments).await;
        assert_eq!(
            payload(&answer),
            cli_result(&cli_args),
            "the schema for {command:?} disagrees with the CLI"
        );
    }
}

#[tokio::test]
async fn a_broken_design_is_a_tool_error_with_the_input_code_and_the_hint() {
    let client = client().await;

    // A file that parses badly: the color is malformed.
    let answer = call(
        &client,
        "lint_design",
        serde_json::json!({ "file": design("bad-color.toml") }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true), "a broken file is an error");
    let report = text(&answer);
    assert!(
        report.starts_with("INPUT_COLOR:"),
        "the report names the code first: {report}"
    );
    assert!(
        report.contains("— "),
        "the report separates the hint with an em dash: {report}"
    );

    // A file that does not exist at all, where the hint is fixed text.
    let answer = call(
        &client,
        "lint_design",
        serde_json::json!({ "file": "/nonexistent/artboard-mcp-nope.toml" }),
    )
    .await;
    let report = text(&answer);
    assert!(report.starts_with("INPUT_TOML:"), "{report}");
    assert!(
        report.contains("check that the path points at the design file"),
        "the report carries the hint: {report}"
    );
}

#[tokio::test]
async fn export_svg_refuses_an_existing_file_without_overwrite() {
    let client = client().await;
    let design = design("poster.toml");
    let out = temp_path("svg-overwrite", "svg");
    std::fs::write(&out, b"stale").unwrap();

    let answer = call(
        &client,
        "export_svg",
        serde_json::json!({ "file": design, "frame": "poster", "out": out }),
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
        "export_svg",
        serde_json::json!({ "file": design, "frame": "poster", "out": out, "overwrite": true }),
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
async fn a_scale_outside_its_range_reports_the_cli_input_type() {
    let client = client().await;
    let design = design("two-frames.toml");
    let out = temp_path("png-scale", "png");

    let answer = call(
        &client,
        "render_png",
        serde_json::json!({ "file": design, "scale": 2.0, "out": out }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true));
    let report = text(&answer);
    assert!(report.starts_with("INPUT_TYPE:"), "{report}");
    assert!(
        report.contains("which is not a fraction of the output size"),
        "{report}"
    );
    assert!(
        std::fs::metadata(&out).is_err(),
        "no PNG is written when the arguments are refused"
    );
}

#[tokio::test]
async fn a_scale_of_the_wrong_kind_reports_the_contract_text() {
    let client = client().await;
    let design = design("two-frames.toml");

    // A string where a fraction is expected: the value is quoted as
    // written, the CLI's own words.
    let answer = call(
        &client,
        "render_png",
        serde_json::json!({ "file": design, "scale": "half" }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true));
    let report = text(&answer);
    assert!(report.starts_with("INPUT_TYPE:"), "{report}");
    assert!(report.contains("--scale is \"half\""), "{report}");
    assert!(report.contains("fraction"), "{report}");
}

#[tokio::test]
async fn an_unknown_frame_reports_input_frame_unknown() {
    let client = client().await;
    let design = design("two-frames.toml");

    let answer = call(
        &client,
        "inspect_geometry",
        serde_json::json!({ "file": design, "frame": "nope" }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true));
    let report = text(&answer);
    assert!(report.starts_with("INPUT_FRAME_UNKNOWN:"), "{report}");
    assert!(report.contains("`first`, `second`"), "{report}");
}

#[tokio::test]
async fn an_unknown_schema_command_reports_the_input_type() {
    let client = client().await;
    let answer = call(
        &client,
        "artboard_schema",
        serde_json::json!({ "command": "poster" }),
    )
    .await;
    assert_eq!(answer.is_error, Some(true));
    let report = text(&answer);
    assert!(report.starts_with("INPUT_TYPE:"), "{report}");
    assert!(report.contains("\"lint\""), "{report}");
}
