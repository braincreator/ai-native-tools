//! The CLI's tests: every command's text and JSON, the exit codes, the
//! conformance of every `--json` output, the output rules and the schema
//! flags.

use agent_contract::conformance::check_json_output;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn artboard(args: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_artboard"))
        .args(args)
        .output()
        .expect("artboard runs");
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn design(name: &str) -> String {
    format!(
        "{}/tests/fixtures/designs/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

/// Counts the temporary paths of this process, so no two tests — and no
/// two runs, should the operating system reuse a process id — ever share
/// a file.
static TEMP_FILES: AtomicU64 = AtomicU64::new(0);

/// A unique path in the temporary directory, removed when the value drops:
/// after the test, whatever its outcome, so a failed assertion cannot leak
/// a file that a later run's `artboard` would rightly refuse to overwrite.
struct TempFile {
    path: std::path::PathBuf,
}

impl TempFile {
    fn new(tag: &str, extension: &str) -> Self {
        let unique = TEMP_FILES.fetch_add(1, Ordering::Relaxed);
        Self {
            path: std::env::temp_dir().join(format!(
                "artboard-test-{tag}-{}-{unique}.{extension}",
                std::process::id()
            )),
        }
    }

    fn as_str(&self) -> &str {
        self.path.to_str().unwrap()
    }

    /// Writes a stand-in file, for the tests that need an existing output
    /// to refuse.
    fn write_stale(&self) {
        std::fs::write(&self.path, b"stale").unwrap();
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

// ---- lint ----

#[test]
fn lint_prints_ok_on_the_design_example() {
    let (code, out, err) = artboard(&["lint", &design("poster.toml")]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out, "ok\n");
    assert!(err.is_empty());
}

#[test]
fn lint_json_carries_the_report_and_keeps_the_contract() {
    let (code, out, err) = artboard(&["lint", &design("poster.toml"), "--json"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["result"]["rules_version"], 1);
    assert_eq!(value["result"]["clean"], true);
    assert_eq!(
        value["result"]["notes"],
        serde_json::json!(["text on an image is not checked by contrast"])
    );
}

#[test]
fn lint_prints_one_line_per_finding_with_its_hint() {
    let (code, out, _) = artboard(&["lint", &design("overlapping.toml")]);
    assert_eq!(code, Some(1), "an error finding exits 1");
    assert!(
        out.starts_with("error overlap: items `a` and `b` overlap"),
        "{out}"
    );
    assert!(out.contains("  hint: "), "{out}");
}

#[test]
fn lint_json_findings_carry_the_numbers() {
    let (code, out, _) = artboard(&["lint", &design("overlapping.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["result"]["clean"], false);
    let finding = &value["result"]["findings"][0];
    assert_eq!(finding["rule"], "overlap");
    assert_eq!(finding["severity"], "error");
    assert_eq!(finding["frame"], "poster");
    assert_eq!(finding["items"], serde_json::json!(["a", "b"]));
}

#[test]
fn lint_with_only_warnings_exits_zero_and_strict_makes_it_one() {
    let (code, _, _) = artboard(&["lint", &design("off-grid.toml")]);
    assert_eq!(code, Some(0), "a warning alone does not exit 1");
    let (code, _, _) = artboard(&["lint", &design("off-grid.toml"), "--strict"]);
    assert_eq!(code, Some(1), "--strict makes a warning exit 1");
}

#[test]
fn a_silenced_finding_is_counted_under_suppressed() {
    let (_, out, err) = artboard(&["lint", &design("allowed.toml"), "--json"]);
    assert!(err.is_empty(), "{err}");
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["result"]["clean"], true);
    assert_eq!(value["result"]["suppressed"]["overlap"], 1);
    assert_eq!(value["result"]["findings"].as_array().unwrap().len(), 0);
}

#[test]
fn a_design_with_errors_reports_them_instead_of_findings() {
    let (code, out, _) = artboard(&["lint", &design("bad-color.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(value["errors"][0]["code"], "INPUT_COLOR");
    assert!(value["errors"][0]["location"]["line"].as_u64().unwrap() > 1);
    assert!(value["result"].is_null());
}

#[test]
fn a_missing_file_is_an_input_toml_at_the_path() {
    let (code, _, err) = artboard(&["lint", "no-such-design.toml"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("INPUT_TOML"), "{err}");
    assert!(err.contains("cannot read no-such-design.toml"), "{err}");
}

// ---- inspect ----

#[test]
fn inspect_reports_every_item_s_box() {
    let (code, out, err) = artboard(&["inspect", &design("poster.toml"), "--json"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let frames = value["result"]["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["id"], "poster");
    let items = frames[0]["items"].as_array().unwrap();
    // The title, the card, the column, its two texts and the connector.
    assert_eq!(items.len(), 6);
    assert_eq!(items[0]["name"], "title");
    assert_eq!(items[0]["kind"], "text");
    assert_eq!(items[0]["lines"], 1);
    // The unnamed texts are named by type and file position.
    assert_eq!(items[3]["name"], "text 4");
    assert_eq!(items[5]["kind"], "connector");
}

#[test]
fn inspect_text_mode_names_the_frame_and_the_items() {
    let (code, out, _) = artboard(&["inspect", &design("poster.toml")]);
    assert_eq!(code, Some(0));
    assert!(out.starts_with("frame poster 1200x1600, 6 items"), "{out}");
    assert!(out.contains("text title:"), "{out}");
}

#[test]
fn inspect_with_an_unknown_frame_is_input_frame_unknown() {
    let (code, _, err) = artboard(&["inspect", &design("poster.toml"), "--frame", "nope"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("INPUT_FRAME_UNKNOWN"), "{err}");
    assert!(err.contains("`poster`"), "{err}");
}

#[test]
fn inspect_with_a_known_frame_filters_to_it() {
    let (_, out, _) = artboard(&[
        "inspect",
        &design("two-frames.toml"),
        "--frame",
        "second",
        "--json",
    ]);
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let frames = value["result"]["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["id"], "second");
}

// ---- the grid dashboard ----

/// The dashboard's items in numbers: the header text, the grid, and the
/// four cards the grid places in its cells. The grid is 576 wide in two
/// 280 px columns with a 16 px gap; each row is 120 tall with a 16 px gap.
#[test]
fn inspect_reports_a_grid_and_the_boxes_of_its_cells() {
    let (code, out, err) = artboard(&["inspect", &design("dashboard.toml"), "--json"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let frames = value["result"]["frames"].as_array().unwrap();
    assert_eq!(frames[0]["id"], "dashboard");
    let items = frames[0]["items"].as_array().unwrap();
    // The header, the grid, and four cards of two texts each.
    assert_eq!(items.len(), 14);
    let f = |item: &serde_json::Value, field: &str| item[field].as_f64().unwrap();
    // The header text, where the file places it.
    assert_eq!(items[0]["name"], "header");
    assert_eq!(items[0]["kind"], "text");
    assert_eq!((f(&items[0], "x"), f(&items[0], "y")), (32.0, 32.0));
    // The grid: as wide as its `w`, as tall as its content — two rows of
    // 120 with a 16 px gap between them.
    assert_eq!(items[1]["name"], "cards");
    assert_eq!(items[1]["kind"], "grid");
    assert_eq!((f(&items[1], "x"), f(&items[1], "y")), (32.0, 96.0));
    assert_eq!((f(&items[1], "w"), f(&items[1], "h")), (576.0, 256.0));
    // The first card, in the grid's first cell.
    assert_eq!(items[2]["name"], "card_uptime");
    assert_eq!(items[2]["kind"], "column");
    assert_eq!((f(&items[2], "x"), f(&items[2], "y")), (32.0, 96.0));
    assert_eq!((f(&items[2], "w"), f(&items[2], "h")), (280.0, 120.0));
    // The card's label text, at the card's padding.
    assert_eq!((f(&items[3], "x"), f(&items[3], "y")), (48.0, 112.0));
    // The last card, in the cell at the second row, second column.
    assert_eq!(items[11]["name"], "card_p95");
    assert_eq!((f(&items[11], "x"), f(&items[11], "y")), (328.0, 232.0));
    assert_eq!(items[13]["kind"], "text");
}

/// The dashboard lints clean: the cells do not collide, the text sits in
/// contrast on its card, and every placed pixel is on the 8 px grid.
#[test]
fn lint_prints_ok_on_the_grid_dashboard() {
    let (code, out, err) = artboard(&["lint", &design("dashboard.toml")]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out, "ok\n");
}

// ---- svg ----

#[test]
fn svg_writes_one_file_per_frame_into_the_out_directory() {
    let dir = std::env::temp_dir().join(format!("artboard-svg-dir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (code, out, err) = artboard(&[
        "svg",
        &design("two-frames.toml"),
        "--out",
        dir.to_str().unwrap(),
        "--force",
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["result"]["files"].as_array().unwrap().len(), 2);
    assert!(dir.join("first.svg").exists());
    assert!(dir.join("second.svg").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn svg_with_a_frame_writes_one_file_at_the_out_path() {
    let out = TempFile::new("svg", "svg");
    let (code, _, err) = artboard(&[
        "svg",
        &design("poster.toml"),
        "--frame",
        "poster",
        "--out",
        out.as_str(),
        "--force",
    ]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.path.exists());
    let text = std::fs::read_to_string(&out.path).unwrap();
    assert!(
        text.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""),
        "{text}"
    );
}

#[test]
fn svg_refuses_to_overwrite_without_force() {
    let out = TempFile::new("svg-stale", "svg");
    out.write_stale();
    let (code, _, err) = artboard(&[
        "svg",
        &design("poster.toml"),
        "--frame",
        "poster",
        "--out",
        out.as_str(),
    ]);
    assert_eq!(code, Some(1));
    assert!(err.contains("INPUT_OUT_EXISTS"), "{err}");
    let (code, _, err) = artboard(&[
        "svg",
        &design("poster.toml"),
        "--frame",
        "poster",
        "--out",
        out.as_str(),
        "--force",
    ]);
    assert_eq!(code, Some(0), "{err}");
}

#[test]
fn svg_with_an_unknown_frame_is_input_frame_unknown() {
    let (code, _, err) = artboard(&["svg", &design("poster.toml"), "--frame", "nope"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("INPUT_FRAME_UNKNOWN"), "{err}");
}

#[test]
fn svg_without_a_frame_refuses_a_file_path_and_says_why() {
    let out = TempFile::new("svg", "svg");
    out.write_stale();
    let (code, _, err) = artboard(&["svg", &design("poster.toml"), "--out", out.as_str()]);
    assert_eq!(code, Some(1));
    assert!(err.contains("INPUT_OUT_WRITE"), "{err}");
    assert!(err.contains("is a file, not a directory"), "{err}");
    assert!(err.contains("--frame <id>"), "{err}");
    assert_eq!(
        std::fs::read(out.as_str()).unwrap(),
        b"stale",
        "the file is left as it was"
    );
}

// ---- png ----

#[test]
fn png_writes_a_preview_at_the_scale() {
    let out = TempFile::new("png", "png");
    let (code, out_text, err) = artboard(&[
        "png",
        &design("poster.toml"),
        "--scale",
        "0.25",
        "--out",
        out.as_str(),
        "--force",
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out_text), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["width"], 300);
    assert_eq!(value["result"]["height"], 400);
    // The file starts with the PNG magic.
    let bytes = std::fs::read(&out.path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
}

#[test]
fn png_without_a_scale_draws_full_size() {
    let out = TempFile::new("png-full", "png");
    let (code, _, err) = artboard(&[
        "png",
        &design("poster.toml"),
        "--out",
        out.as_str(),
        "--force",
    ]);
    assert_eq!(code, Some(0), "{err}");
    let bytes = std::fs::read(&out.path).unwrap();
    // The PNG header carries the canvas's size.
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    assert_eq!(width, 1200);
}

#[test]
fn png_rejects_a_scale_out_of_range() {
    let out = TempFile::new("png-scale", "png");
    for scale in ["0", "1.5", "-1", "big"] {
        let (code, _, err) = artboard(&[
            "png",
            &design("poster.toml"),
            "--scale",
            scale,
            "--out",
            out.as_str(),
        ]);
        assert_eq!(code, Some(1), "{scale}");
        assert!(err.contains("INPUT_TYPE"), "{scale}: {err}");
    }
}

// ---- schema ----

#[test]
fn schema_prints_the_design_schema_by_default() {
    let (code, out, err) = artboard(&["schema", "--json"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let props = value["result"]["properties"].as_object().unwrap();
    for name in ["output", "vars", "fonts", "palette", "frames"] {
        assert!(props.contains_key(name), "missing {name}");
    }
    // The grid item and its keys are in the schema the file's `--file`
    // schema prints, together with distribute's one value.
    let schema = value["result"].to_string();
    for name in ["\"grid\"", "columns", "row_h", "distribute", "evenly"] {
        assert!(schema.contains(name), "the schema misses {name}");
    }
}

#[test]
fn schema_flags_select_the_result_schema() {
    let (code, out, err) = artboard(&["schema", "--lint", "--json"]);
    assert_eq!(code, Some(0), "{err}");
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert!(value["result"]["properties"].get("findings").is_some());
    for (flag, field) in [
        ("--inspect", "frames"),
        ("--svg", "files"),
        ("--png", "width"),
    ] {
        let (code, out, err) = artboard(&["schema", flag, "--json"]);
        assert_eq!(code, Some(0), "{err}");
        let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert!(
            value["result"]["properties"].get(field).is_some(),
            "{flag} misses {field}"
        );
    }
}

#[test]
fn schema_rejects_two_flags() {
    let (code, _, err) = artboard(&["schema", "--lint", "--png"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("Usage: artboard"), "{err}");
}

// ---- the card, help and version ----

#[test]
fn the_agent_card_prints_unchanged() {
    let (code, out, _) = artboard(&["--agent-card"]);
    assert_eq!(code, Some(0));
    assert!(out.starts_with("---\nname: artboard\n"), "{out}");
}

#[test]
fn help_and_version_print_and_exit_zero() {
    let (code, out, _) = artboard(&["--help"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("Usage: artboard"), "{out}");
    let (code, out, _) = artboard(&["--version"]);
    assert_eq!(code, Some(0));
    assert_eq!(out.trim(), "0.1.0");
}

#[test]
fn an_unknown_command_prints_the_usage_and_exits_one() {
    let (code, out, err) = artboard(&["render", "design.toml"]);
    assert_eq!(code, Some(1));
    assert!(out.is_empty());
    assert!(err.contains("Usage: artboard"), "{err}");
}

#[test]
fn an_unknown_flag_prints_the_usage_and_exits_one() {
    let (code, _, err) = artboard(&["lint", &design("poster.toml"), "--stricts"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("Usage: artboard"), "{err}");
}
