use agent_contract::conformance::check_json_output;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn reel(args: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_reel"))
        .args(args)
        .output()
        .expect("reel runs");
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn fixture(name: &str) -> String {
    format!(
        "{}/tests/fixtures/timelines/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

/// Counts the temporary paths of this process, so no two tests — and no two
/// runs, should the operating system reuse a process id — ever share a file.
static TEMP_FILES: AtomicU64 = AtomicU64::new(0);

/// A unique path in the temporary directory, removed when the value drops:
/// after the test, whatever its outcome, so a failed assertion cannot leak a
/// file that a later run's `reel` would rightly refuse to overwrite.
struct TempPng {
    path: std::path::PathBuf,
}

impl TempPng {
    fn new(tag: &str) -> Self {
        let unique = TEMP_FILES.fetch_add(1, Ordering::Relaxed);
        Self {
            path: std::env::temp_dir().join(format!(
                "reel-test-{tag}-{}-{unique}.png",
                std::process::id()
            )),
        }
    }

    /// The path as the CLI takes it.
    fn as_str(&self) -> &str {
        self.path.to_str().unwrap()
    }

    /// Writes a stand-in file, for the tests that need an existing output to
    /// refuse.
    fn write_stale(&self) {
        std::fs::write(&self.path, b"stale").unwrap();
    }
}

impl Drop for TempPng {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[test]
fn validate_reports_the_scenes() {
    let (code, out, err) = reel(&["validate", &fixture("basic.toml"), "--json"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["result"]["scenes"][0]["id"], "intro");
    assert_eq!(value["result"]["scenes"][1]["start"], 3.0);
    assert_eq!(value["result"]["duration"], 5.0);
}

#[test]
fn frame_writes_a_png() {
    let out = TempPng::new("frame");
    let (code, out_text, err) = reel(&[
        "frame",
        &fixture("basic.toml"),
        "--at",
        "1.0",
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out_text), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["scene"], "intro");
    let bytes = std::fs::read(&out.path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
}

#[test]
fn frame_at_a_scaled_size() {
    let out = TempPng::new("frame-small");
    let (code, out_text, err) = reel(&[
        "frame",
        &fixture("basic.toml"),
        "--at",
        "1.0",
        "--out",
        out.as_str(),
        "--scale",
        "0.25",
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}");
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["width"], 480);
    assert_eq!(value["result"]["height"], 270);
}

#[test]
fn a_scale_that_rounds_the_frame_to_zero_is_an_input_error() {
    let out = TempPng::new("zero");
    let (code, out_text, err) = reel(&[
        "frame",
        &fixture("tiny.toml"),
        "--at",
        "0.5",
        "--scale",
        "0.24",
        "--out",
        out.as_str(),
        "--json",
    ]);
    // Before the guard this panicked with exit code 101 and no envelope.
    assert_eq!(code, Some(1), "expected an input error, got: {err}");
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_TYPE");
    assert_eq!(
        value["errors"][0]["message"],
        "--scale 0.24 makes a 2x2 frame 0x0 pixels"
    );
    assert_eq!(value["errors"][0]["hint"], "use a larger --scale");
    assert!(
        std::fs::metadata(&out.path).is_err(),
        "no PNG is written when the scale is refused"
    );
}

#[test]
fn frame_outside_the_video_is_an_input_error() {
    let (code, out, err) = reel(&[
        "frame",
        &fixture("basic.toml"),
        "--at",
        "99",
        "--out",
        "x.png",
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_FRAME_TIME");
    // The end instant itself is rejected, so the hint must not offer it.
    assert_eq!(
        value["errors"][0]["hint"],
        "use a time from 0 up to but not including 5"
    );
    let _ = err;
}

#[test]
fn the_same_frame_twice_is_byte_identical() {
    let a = TempPng::new("identical-a");
    let b = TempPng::new("identical-b");
    for path in [&a, &b] {
        let (code, _, err) = reel(&[
            "frame",
            &fixture("basic.toml"),
            "--at",
            "0.7",
            "--out",
            path.as_str(),
        ]);
        assert_eq!(code, Some(0), "{err}");
    }
    assert_eq!(
        std::fs::read(&a.path).unwrap(),
        std::fs::read(&b.path).unwrap()
    );
}

#[test]
fn a_syntax_error_is_located() {
    let (code, out, _) = reel(&["validate", &fixture("broken-syntax.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_TOML");
    assert!(value["errors"][0]["location"]["line"].is_u64());
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("broken-syntax.toml")
    );
}

#[test]
fn every_error_is_reported_once() {
    let (code, out, _) = reel(&["validate", &fixture("many-errors.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let codes: Vec<&str> = value["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["code"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes.iter().filter(|c| **c == "INPUT_VAR_UNKNOWN").count(),
        2
    );
    assert!(codes.contains(&"INPUT_FONT_UNKNOWN"));
    assert!(codes.contains(&"INPUT_SCENE_TIME"));
}

#[test]
fn a_missing_font_file_is_reported_with_its_path() {
    let (code, out, _) = reel(&["validate", &fixture("missing-font.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_FONT_MISSING");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("nope.ttf")
    );
}

#[test]
fn validate_reports_a_font_that_is_not_a_font() {
    // The file exists, so validate must read it and say it is not a font;
    // validate still performs no rendering.
    let (code, out, _) = reel(&["validate", &fixture("bad-font.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_FONT_UNREADABLE");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("sans")
    );
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("font")
    );
}

#[test]
fn a_missing_timeline_is_an_input_error() {
    let (code, _, _) = reel(&["validate", "/nonexistent/reel-x.toml", "--json"]);
    assert_eq!(code, Some(1));
}

#[test]
fn unknown_flags_are_rejected() {
    let (code, out, err) = reel(&["validate", &fixture("basic.toml"), "--jsn"]);
    assert_eq!(code, Some(1));
    assert!(out.is_empty());
    assert!(err.contains("Usage: reel"));
}

#[test]
fn frame_without_at_is_rejected() {
    let (code, _, err) = reel(&["frame", &fixture("basic.toml")]);
    assert_eq!(code, Some(1));
    assert!(err.contains("--at"));
}

#[test]
fn frame_refuses_to_overwrite_unless_forced() {
    let out = TempPng::new("overwrite");
    out.write_stale();
    let (code, out_text, _) = reel(&[
        "frame",
        &fixture("basic.toml"),
        "--at",
        "1.0",
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_OUT_EXISTS");
    assert_eq!(
        value["errors"][0]["hint"],
        "pass --force to overwrite it or choose another path with --out"
    );
    let (code, _, err) = reel(&[
        "frame",
        &fixture("basic.toml"),
        "--at",
        "1.0",
        "--out",
        out.as_str(),
        "--force",
    ]);
    assert_eq!(code, Some(0), "{err}");
}

#[test]
fn a_bad_time_or_scale_is_an_input_type_error() {
    let (code, out, _) = reel(&["frame", &fixture("basic.toml"), "--at", "later", "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_TYPE");
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("--at")
    );
    let (code, out, _) = reel(&[
        "frame",
        &fixture("basic.toml"),
        "--at",
        "1",
        "--scale",
        "2",
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_TYPE");
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("--scale")
    );
}

#[test]
fn an_unreadable_font_is_reported_by_name() {
    let out = TempPng::new("badfont");
    let (code, out_text, _) = reel(&[
        "frame",
        &fixture("bad-font.toml"),
        "--at",
        "1.0",
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_FONT_UNREADABLE");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("sans")
    );
    assert!(!out.path.exists(), "no PNG is written when a font fails");
}

#[test]
fn help_and_version() {
    let (help_code, help_out, help_err) = reel(&["--help"]);
    assert_eq!(help_code, Some(0), "{help_err}");
    assert!(help_out.contains("Usage: reel"), "{help_out}");
    let (code, out, _) = reel(&["--version"]);
    assert_eq!(code, Some(0));
    assert_eq!(out.trim(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn the_agent_card_is_printed_under_its_token_budget() {
    // The card is the cheapest mode (design section 9): at most 400 tokens,
    // measured as 1,600 characters, printed unchanged from the file.
    let (code, out, err) = reel(&["--agent-card"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(
        out,
        reel::agent_card::AGENT_CARD,
        "the card prints unchanged"
    );
    let count = out.chars().count();
    assert!(
        count <= reel::agent_card::MAX_CHARS,
        "the card is {count} characters, over the budget of {}",
        reel::agent_card::MAX_CHARS
    );
}

#[test]
fn schema_outputs_are_envelopes() {
    for args in [
        &["schema"][..],
        &["schema", "--validate"][..],
        &["schema", "--frame"][..],
        &["schema", "--sheet"][..],
    ] {
        let (code, out, _) = reel(args);
        assert_eq!(code, Some(0), "{args:?}");
        assert_eq!(check_json_output(&out), Ok(()));
    }
}

#[test]
fn the_sheet_schema_names_the_result_fields() {
    // The result of contact-sheet is the output path, the sheet's size in
    // pixels and the number of tiles the grid holds.
    let (code, out, _) = reel(&["schema", "--sheet"]);
    assert_eq!(code, Some(0));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let properties = value["result"]["properties"]
        .as_object()
        .expect("the schema of one result object");
    for name in ["path", "width", "height", "tiles"] {
        assert!(properties.contains_key(name), "missing {name}");
    }
}

#[test]
fn an_unwritable_output_path_is_an_input_error() {
    let (code, out, _) = reel(&[
        "frame",
        &fixture("basic.toml"),
        "--at",
        "1.0",
        "--out",
        "/nonexistent-dir/reel-x.png",
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_OUT_WRITE");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("cannot write")
    );
    assert_eq!(value["errors"][0]["location"]["line"], 1);
    assert_eq!(value["errors"][0]["location"]["column"], 1);
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("basic.toml")
    );
}

#[test]
fn an_output_outside_its_range_is_located() {
    let (code, out, _) = reel(&["validate", &fixture("bad-output.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_OUTPUT");
    assert_eq!(value["errors"][0]["location"]["line"], 2, "{}", out);
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("bad-output.toml")
    );
}

#[test]
fn a_broken_rect_is_located_at_its_type_line() {
    let (code, out, _) = reel(&["validate", &fixture("bad-rect.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_ITEM_GEOMETRY");
    assert_eq!(value["errors"][0]["location"]["line"], 11, "{}", out);
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("bad-rect.toml")
    );
}

#[test]
fn a_non_finite_time_or_scale_is_an_input_type_error() {
    for given in ["nan", "inf", "-inf"] {
        let (code, out, _) = reel(&["frame", &fixture("basic.toml"), "--at", given, "--json"]);
        assert_eq!(code, Some(1));
        let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(value["errors"][0]["code"], "INPUT_TYPE", "--at {given}");
    }
    let (code, out, _) = reel(&[
        "frame",
        &fixture("basic.toml"),
        "--at",
        "1",
        "--scale",
        "nan",
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_TYPE");
}

#[test]
fn a_flag_value_may_not_be_a_flag() {
    let (code, out, err) = reel(&[
        "frame",
        &fixture("basic.toml"),
        "--at",
        "1",
        "--out",
        "--json",
    ]);
    // Before the fix the child mistook `--json` for the output path; remove
    // the file it may have written, whatever the outcome.
    let _ = std::fs::remove_file("--json");
    assert_eq!(code, Some(1));
    assert!(out.is_empty());
    assert!(err.contains("Usage: reel"));
}

#[test]
fn a_timeline_with_images_validates() {
    let (code, out, err) = reel(&["validate", &fixture("image.toml"), "--json"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["result"]["scenes"][0]["id"], "pic");
}

#[test]
fn a_missing_image_is_reported_at_its_line() {
    let (code, out, _) = reel(&["validate", &fixture("missing-image.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_IMAGE_MISSING");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("no-such-image.png")
    );
    // The hint names the path as reel resolved it, relative to the timeline.
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("no-such-image.png")
    );
    assert_eq!(value["errors"][0]["location"]["line"], 14, "{}", out);
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("missing-image.toml")
    );
}

#[test]
fn an_image_that_is_not_an_image_is_reported_at_its_line() {
    let (code, out, _) = reel(&["validate", &fixture("bad-image.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_IMAGE_UNREADABLE");
    assert!(value["errors"][0]["hint"].as_str().unwrap().contains("PNG"));
    assert_eq!(value["errors"][0]["location"]["line"], 14, "{}", out);
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("bad-image.toml")
    );
}

#[test]
fn a_background_image_that_is_not_an_image_is_reported_at_its_line() {
    let (code, out, _) = reel(&["validate", &fixture("bad-background.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_IMAGE_UNREADABLE");
    assert_eq!(value["errors"][0]["location"]["line"], 9, "{}", out);
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("bad-background.toml")
    );
}

#[test]
fn a_frame_with_an_image_renders() {
    let out = TempPng::new("image");
    let (code, out_text, err) = reel(&[
        "frame",
        &fixture("image.toml"),
        "--at",
        "0.5",
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out_text), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["scene"], "pic");
    assert_eq!(value["result"]["width"], 64);
    let bytes = std::fs::read(&out.path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
}

#[test]
fn a_frame_with_a_row_of_an_image_and_a_text_renders() {
    let out = TempPng::new("row");
    let (code, out_text, err) = reel(&[
        "frame",
        &fixture("container.toml"),
        "--at",
        "0.5",
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}");
    // The conformance kit: the envelope of `frame` is a valid answer.
    assert_eq!(check_json_output(&out_text), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["scene"], "row");
    assert_eq!(value["result"]["width"], 200);
    let bytes = std::fs::read(&out.path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
}

#[test]
fn a_container_frame_at_a_fractional_scale_renders() {
    // The row of w = 100 holds a 60-wide rect with 20 px of side padding:
    // it fills the row exactly at scale 1. At half scale everything is
    // half size and it still fits — the gap and the padding shrink with
    // the frame like any pixel value (design 4, `--scale`).
    let out = TempPng::new("row-scaled");
    let (code, out_text, err) = reel(&[
        "frame",
        &fixture("container-scaled.toml"),
        "--at",
        "0.5",
        "--scale",
        "0.5",
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}\n{out_text}");
    assert_eq!(check_json_output(&out_text), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["scene"], "fit");
    assert_eq!(value["result"]["width"], 100);
    let bytes = std::fs::read(&out.path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
}

#[test]
fn an_overflowing_container_is_an_input_layout_at_its_line() {
    // Overflow is a planning-time check, so validate passes and the frame
    // command reports it: the row's content of 60 px against its w of 50.
    let (code, out_text, _) = reel(&["validate", &fixture("container-overflow.toml"), "--json"]);
    assert_eq!(code, Some(0), "{out_text}");
    let out = TempPng::new("overflow");
    let (code, out_text, err) = reel(&[
        "frame",
        &fixture("container-overflow.toml"),
        "--at",
        "0.5",
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(1), "{err}");
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_LAYOUT");
    let message = value["errors"][0]["message"].as_str().unwrap();
    assert!(message.contains("60"), "{message}");
    assert!(message.contains("50"), "{message}");
    assert!(message.contains("t = 0.5"), "{message}");
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("enlarge the container")
    );
    assert_eq!(value["errors"][0]["location"]["line"], 11, "{out_text}");
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("container-overflow.toml")
    );
}

#[test]
fn an_overflow_message_names_the_files_numbers_at_a_fractional_scale() {
    // The overflow check runs at the frame's scale, but the message reports
    // the numbers as the file writes them: with --scale 0.5 the row of
    // w = 50 holding a 60-wide rect still reads 60 against 50, the numbers
    // an agent can edit, not 30 against 25.
    let out = TempPng::new("overflow-05");
    let (code, out_text, _) = reel(&[
        "frame",
        &fixture("container-overflow.toml"),
        "--at",
        "0.5",
        "--scale",
        "0.5",
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_LAYOUT");
    let message = value["errors"][0]["message"].as_str().unwrap();
    assert!(message.contains("60 px"), "{message}");
    assert!(message.contains("50 px"), "{message}");
    assert!(!message.contains("30 px"), "{message}");
    assert!(!message.contains("25 px"), "{message}");
}

#[test]
fn a_child_with_a_position_is_an_input_layout_from_validate() {
    let (code, out, _) = reel(&["validate", &fixture("container-child-pos.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_LAYOUT");
    let message = value["errors"][0]["message"].as_str().unwrap();
    assert!(message.contains("child 0"), "{message}");
    assert!(message.contains('x'), "{message}");
    assert_eq!(value["errors"][0]["location"]["line"], 16, "{out}");
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("container-child-pos.toml")
    );
}

#[test]
fn contact_sheet_writes_a_png_and_reports_it() {
    let out = TempPng::new("sheet");
    let (code, out_text, err) = reel(&[
        "contact-sheet",
        &fixture("basic.toml"),
        "--per-scene",
        "2",
        "--scale",
        "0.25",
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out_text), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["path"], out.as_str());
    // Two scenes, 2 tiles each of 480x270: a 2 by 2 grid with the gaps and
    // the margins of 8 makes 984 by 564.
    assert_eq!(value["result"]["width"], 984);
    assert_eq!(value["result"]["height"], 564);
    let bytes = std::fs::read(&out.path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
}

#[test]
fn a_per_scene_outside_the_range_is_an_input_type() {
    for given in ["0", "13"] {
        let out = TempPng::new("sheet-bad");
        let (code, out_text, _) = reel(&[
            "contact-sheet",
            &fixture("basic.toml"),
            "--per-scene",
            given,
            "--out",
            out.as_str(),
            "--json",
        ]);
        assert_eq!(code, Some(1), "--per-scene {given}");
        let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
        assert_eq!(value["errors"][0]["code"], "INPUT_TYPE");
        let hint = value["errors"][0]["hint"].as_str().unwrap();
        assert!(hint.contains("1"), "{hint}");
        assert!(hint.contains("12"), "{hint}");
        assert!(
            !out.path.exists(),
            "no PNG is written when --per-scene is refused"
        );
    }
}

#[test]
fn an_existing_sheet_is_refused_without_force() {
    let out = TempPng::new("sheet-over");
    out.write_stale();
    let (code, out_text, _) = reel(&[
        "contact-sheet",
        &fixture("basic.toml"),
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_OUT_EXISTS");
    assert_eq!(
        value["errors"][0]["hint"],
        "pass --force to overwrite it or choose another path with --out"
    );
    let (code, _, err) = reel(&[
        "contact-sheet",
        &fixture("basic.toml"),
        "--out",
        out.as_str(),
        "--force",
    ]);
    assert_eq!(code, Some(0), "{err}");
}

#[test]
fn a_sheet_without_a_font_is_refused_with_input_label_font() {
    // Labels need a font: a timeline with no [fonts] would render a sheet
    // with no labels and no error, so the command refuses it instead.
    let out = TempPng::new("sheet-nofont");
    let (code, out_text, _) = reel(&[
        "contact-sheet",
        &fixture("no-fonts.toml"),
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_LABEL_FONT");
    assert_eq!(
        value["errors"][0]["message"],
        "contact-sheet needs a font under [fonts] to label the tiles"
    );
    assert_eq!(
        value["errors"][0]["hint"],
        "add at least one entry under [fonts]"
    );
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("no-fonts.toml"),
        "the error is located in the timeline: {out_text}"
    );
    assert!(
        !out.path.exists(),
        "no PNG is written when there is no font to label with"
    );
    // The other commands still take the same timeline: a scene with no text
    // needs no font, so only the sheet refuses it.
    let (code, out_text, _) = reel(&["validate", &fixture("no-fonts.toml"), "--json"]);
    assert_eq!(code, Some(0), "{out_text}");
}

#[test]
fn a_sheet_of_an_overflowing_timeline_writes_nothing() {
    // One tile that cannot be planned is one INPUT_LAYOUT for the sheet,
    // and no PNG is written.
    let out = TempPng::new("sheet-overflow");
    let (code, out_text, _) = reel(&[
        "contact-sheet",
        &fixture("container-overflow.toml"),
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_LAYOUT");
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("container-overflow.toml")
    );
    assert!(
        !out.path.exists(),
        "no PNG is written when a tile cannot be planned"
    );
}
