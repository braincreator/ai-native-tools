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
        &["schema", "--render"][..],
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
fn the_render_schema_names_the_result_fields() {
    // The result of render is the output path, the frame grid the video was
    // written on, and how the scenes were served from the segment cache.
    let (code, out, _) = reel(&["schema", "--render"]);
    assert_eq!(code, Some(0));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let properties = value["result"]["properties"]
        .as_object()
        .expect("the schema of one result object");
    for name in [
        "path", "width", "height", "fps", "duration", "frames", "cached", "encoded",
    ] {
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

// ---- render ----

/// A unique MP4 path in the temporary directory, removed when the value
/// drops: the same rule the PNG paths run under.
struct TempMp4 {
    path: std::path::PathBuf,
}

impl TempMp4 {
    fn new(tag: &str) -> Self {
        let unique = TEMP_FILES.fetch_add(1, Ordering::Relaxed);
        Self {
            path: std::env::temp_dir().join(format!(
                "reel-test-{tag}-{}-{unique}.mp4",
                std::process::id()
            )),
        }
    }

    fn as_str(&self) -> &str {
        self.path.to_str().unwrap()
    }
}

impl Drop for TempMp4 {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Whether the encoder tests can run: `reel render` needs ffmpeg on the
/// PATH, and a machine without it skips them with a printed notice — never
/// silently.
fn needs_ffmpeg() -> bool {
    let available = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false);
    if !available {
        eprintln!(
            "render test skipped: ffmpeg is not on the PATH — install it (brew install ffmpeg, apt install ffmpeg) and run the tests again"
        );
    }
    available
}

/// A timeline in a directory of its own, with an absolute font path, so a
/// test can edit the content without touching the fixtures.
fn video_timeline_in(tag: &str, edit: &dyn Fn(&mut String)) -> std::path::PathBuf {
    let text = std::fs::read_to_string(fixture("video.toml")).unwrap();
    let font =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fonts/Inter.ttf");
    let mut text = text.replace("../fonts/Inter.ttf", &font.to_string_lossy());
    edit(&mut text);
    let dir = std::env::temp_dir().join(format!("reel-render-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{tag}.toml"));
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn render_writes_an_mp4_and_reports_the_grid() {
    if !needs_ffmpeg() {
        return;
    }
    let out = TempMp4::new("render");
    let (code, out_text, err) = reel(&[
        "render",
        &fixture("video.toml"),
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(check_json_output(&out_text), Ok(()));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["path"], out.as_str());
    assert_eq!(value["result"]["width"], 320);
    assert_eq!(value["result"]["height"], 180);
    assert_eq!(value["result"]["fps"], 10);
    assert_eq!(value["result"]["frames"], 25);
    assert_eq!(value["result"]["duration"], 2.5);
    // The two scenes' segments account for every scene, from the cache or
    // encoded by this render (the shared cache may be warm from another
    // run: the keys are content-addressed, so which it is does not matter).
    let cached = value["result"]["cached"].as_u64().unwrap();
    let encoded = value["result"]["encoded"].as_u64().unwrap();
    assert_eq!(cached + encoded, 2);
    let video = std::fs::read(&out.path).unwrap();
    // An MP4: the file type box first, the moov atom before its data, so
    // the video starts playing before it is fully read.
    assert_eq!(&video[4..8], b"ftyp");
    let moov = video
        .windows(4)
        .position(|at| at == b"moov")
        .expect("a moov atom");
    let mdat = video
        .windows(4)
        .position(|at| at == b"mdat")
        .expect("an mdat atom");
    assert!(moov < mdat, "faststart puts the moov atom first");
}

#[test]
fn render_is_deterministic() {
    if !needs_ffmpeg() {
        return;
    }
    let first = TempMp4::new("render-det-1");
    let second = TempMp4::new("render-det-2");
    let (code, out_text, _) = reel(&[
        "render",
        &fixture("video.toml"),
        "--out",
        first.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{out_text}");
    let (code, out_text, _) = reel(&[
        "render",
        &fixture("video.toml"),
        "--out",
        second.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{out_text}");
    let a = std::fs::read(&first.path).unwrap();
    let b = std::fs::read(&second.path).unwrap();
    assert_eq!(a, b, "two renders of one timeline are byte-identical");
}

#[test]
fn a_second_render_serves_every_scene_from_the_cache() {
    if !needs_ffmpeg() {
        return;
    }
    let first = TempMp4::new("render-cache-1");
    let second = TempMp4::new("render-cache-2");
    let (code, out_text, _) = reel(&[
        "render",
        &fixture("video.toml"),
        "--out",
        first.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{out_text}");
    let (code, out_text, _) = reel(&[
        "render",
        &fixture("video.toml"),
        "--out",
        second.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{out_text}");
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["cached"], 2);
    assert_eq!(value["result"]["encoded"], 0);
    // The bytes are the same whatever the segments' provenance.
    assert_eq!(
        std::fs::read(&first.path).unwrap(),
        std::fs::read(&second.path).unwrap()
    );
}

#[test]
fn an_edit_to_one_scene_leaves_the_other_cached() {
    if !needs_ffmpeg() {
        return;
    }
    // A timeline that differs from every other timeline this test binary
    // has produced — the unique text sits in the intro, so the intro's key
    // is this test's own. The test seeds the cache itself (the base render)
    // and depends on no other test's timing: the render after the edit to
    // the outro re-encodes only the outro while the intro's segment comes
    // from the cache, and the third render serves both scenes from the
    // cache and gives the same bytes as the second.
    let unique = format!(
        "render {}-{}",
        std::process::id(),
        TEMP_FILES.fetch_add(1, Ordering::Relaxed)
    );
    let base = video_timeline_in("edit-base", &|text| {
        *text = text.replace("text = \"reel render\"", &format!("text = \"{unique}\""));
    });
    let edited = video_timeline_in("edit-changed", &|text| {
        *text = text
            .replace("text = \"reel render\"", &format!("text = \"{unique}\""))
            .replace("background = \"#141821\"", "background = \"#1a1f2a\"")
            .replace("text = \"done\"", &format!("text = \"done {unique}\""));
    });
    let base = base.to_str().unwrap();
    let seed = TempMp4::new("render-edit-seed");
    let (code, out_text, _) = reel(&["render", base, "--out", seed.as_str(), "--json"]);
    assert_eq!(code, Some(0), "{out_text}");
    // The outro's segment may already sit in the cache from another test;
    // what matters is that this test's own intro is cached from here on.
    let edited = edited.to_str().unwrap();
    let first = TempMp4::new("render-edit-1");
    let second = TempMp4::new("render-edit-2");
    let (code, out_text, _) = reel(&["render", edited, "--out", first.as_str(), "--json"]);
    assert_eq!(code, Some(0), "{out_text}");
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["cached"], 1, "{out_text}");
    assert_eq!(value["result"]["encoded"], 1, "{out_text}");
    let (code, out_text, _) = reel(&["render", edited, "--out", second.as_str(), "--json"]);
    assert_eq!(code, Some(0), "{out_text}");
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["cached"], 2, "{out_text}");
    assert_eq!(value["result"]["encoded"], 0, "{out_text}");
    assert_eq!(
        std::fs::read(&first.path).unwrap(),
        std::fs::read(&second.path).unwrap(),
        "the fresh segment and the cached one assemble to the same video"
    );
    let _ = std::fs::remove_dir_all(std::path::Path::new(edited).parent().unwrap());
}

#[test]
fn render_refuses_an_existing_output_without_force() {
    if !needs_ffmpeg() {
        return;
    }
    let out = TempMp4::new("render-exists");
    std::fs::write(&out.path, b"stale").unwrap();
    let (code, out_text, _) = reel(&[
        "render",
        &fixture("video.toml"),
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_OUT_EXISTS");
    // And with --force it renders over the file.
    let (code, out_text, _) = reel(&[
        "render",
        &fixture("video.toml"),
        "--out",
        out.as_str(),
        "--force",
        "--json",
    ]);
    assert_eq!(code, Some(0), "{out_text}");
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["ok"], true);
}

#[test]
fn render_refuses_odd_dimensions() {
    if !needs_ffmpeg() {
        return;
    }
    let out = TempMp4::new("render-odd");
    let (code, out_text, _) = reel(&[
        "render",
        &fixture("odd-video.toml"),
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_OUTPUT");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("needs even dimensions"),
        "{}",
        value["errors"][0]["message"]
    );
    assert!(
        !out.path.exists(),
        "no video is written when the dimensions are odd"
    );
}

#[test]
fn render_needs_an_out() {
    let (code, out_text, err) = reel(&["render", &fixture("video.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_TYPE");
    assert_eq!(
        value["errors"][0]["message"],
        "render needs the file to write: pass --out <file.mp4>"
    );
    assert!(err.is_empty(), "the errors go in the envelope, not stderr");
}

#[test]
fn render_reports_a_layout_error_mid_video() {
    if !needs_ffmpeg() {
        return;
    }
    let out = TempMp4::new("render-layout");
    let (code, out_text, _) = reel(&[
        "render",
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
        "no video is written when a frame cannot be planned"
    );
}

#[test]
fn render_needs_ffmpeg_on_the_path() {
    // A PATH with no ffmpeg is ENV_FFMPEG_MISSING, exit 3, whatever the
    // timeline says.
    let empty = std::env::temp_dir().join(format!("reel-no-ffmpeg-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let out = TempMp4::new("render-env");
    let output = Command::new(env!("CARGO_BIN_EXE_reel"))
        .args([
            "render",
            &fixture("video.toml"),
            "--out",
            out.as_str(),
            "--json",
        ])
        .env("PATH", &empty)
        .output()
        .expect("reel runs");
    assert_eq!(output.status.code(), Some(3));
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("one envelope on stdout");
    assert_eq!(value["errors"][0]["code"], "ENV_FFMPEG_MISSING");
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("install ffmpeg"),
        "{}",
        value["errors"][0]["hint"]
    );
    let _ = std::fs::remove_dir_all(&empty);
}

#[test]
fn render_refuses_a_broken_timeline_before_rendering() {
    if !needs_ffmpeg() {
        return;
    }
    let out = TempMp4::new("render-broken");
    let (code, out_text, _) = reel(&[
        "render",
        &fixture("broken-syntax.toml"),
        "--out",
        out.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_TOML");
    assert!(!out.path.exists());
}

// ---- the input layers: terminal recordings and charts ----

#[test]
fn a_v3_cast_is_refused_at_its_first_line() {
    let (code, out, _) = reel(&["validate", &fixture("bad-terminal-cast.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_TERMINAL_FORMAT");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("version\": 3"),
        "{}",
        out
    );
    // The report sits in the cast file, on its header line.
    assert_eq!(value["errors"][0]["location"]["line"], 1, "{}", out);
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("bad-cast-v3.cast")
    );
    // The hint names the differences, so an agent can fix the file.
    assert!(
        value["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("relative intervals"),
        "{}",
        out
    );
}

#[test]
fn a_tape_that_needs_a_shell_names_the_command_and_the_line() {
    let (code, out, _) = reel(&["validate", &fixture("bad-terminal-tape.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_TERMINAL_UNSUPPORTED");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("Output"),
        "{}",
        out
    );
    // `Output` sits on the tape's third line, and the report says so.
    assert_eq!(value["errors"][0]["location"]["line"], 3, "{}", out);
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("bad-tape-shell.tape")
    );
}

#[test]
fn a_chart_with_no_series_is_reported() {
    let (code, out, _) = reel(&["validate", &fixture("bad-chart-series.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_ITEM_GEOMETRY");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("no series"),
        "{}",
        out
    );
    assert!(
        value["errors"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("bad-chart-series.json"),
        "{}",
        out
    );
}

#[test]
fn a_negative_hole_is_a_geometry_error() {
    let (code, out, _) = reel(&["validate", &fixture("bad-chart-hole.toml"), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_ITEM_GEOMETRY");
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("hole"),
        "{}",
        out
    );
}

#[test]
fn a_missing_session_file_is_input_terminal_missing() {
    let dir = std::env::temp_dir().join(format!("reel-inputs-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let timeline = dir.join("missing-cast.toml");
    // The font is absolute, so the one reported problem is the session.
    let font = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fonts/JetBrainsMono.ttf");
    std::fs::write(
        &timeline,
        format!(
            r##"[output]
width = 320
height = 180
fps = 30

[fonts]
mono = "{}"

[[scenes]]
id = "a"
duration = 1.0

  [[scenes.items]]
  type = "terminal"
  source = "no-such-session.cast"
  x = 0
  y = 0
  w = 320
  h = 180
  font = "mono"
"##,
            font.display()
        ),
    )
    .unwrap();
    let (code, out, _) = reel(&["validate", timeline.to_str().unwrap(), "--json"]);
    assert_eq!(code, Some(1));
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["errors"][0]["code"], "INPUT_TERMINAL_MISSING");
    assert_eq!(value["errors"][0]["location"]["line"], 15, "{}", out);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_terminal_frame_renders_and_renders_identically() {
    let first = TempPng::new("terminal");
    let second = TempPng::new("terminal-2");
    for out in [&first, &second] {
        let (code, out_text, err) = reel(&[
            "frame",
            &fixture("terminal.toml"),
            "--at",
            "2.0",
            "--out",
            out.as_str(),
            "--force",
            "--json",
        ]);
        assert_eq!(code, Some(0), "{err}{out_text}");
        let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
        assert_eq!(value["result"]["scene"], "session");
    }
    let a = std::fs::read(&first.path).unwrap();
    let b = std::fs::read(&second.path).unwrap();
    assert_eq!(
        a, b,
        "two terminal frames of one timeline are byte-identical"
    );
    assert_eq!(&a[1..4], b"PNG");
}

#[test]
fn a_tape_frame_renders() {
    let frame = TempPng::new("tape");
    let (code, _, err) = reel(&[
        "frame",
        &fixture("terminal-tape.toml"),
        "--at",
        "1.0",
        "--out",
        frame.as_str(),
        "--force",
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}");
    assert!(frame.path.is_file());
}

#[test]
fn a_chart_frame_renders_and_renders_identically() {
    let first = TempPng::new("chart");
    let second = TempPng::new("chart-2");
    for out in [&first, &second] {
        let (code, _, err) = reel(&[
            "frame",
            &fixture("chart.toml"),
            "--at",
            "1.5",
            "--out",
            out.as_str(),
            "--force",
        ]);
        assert_eq!(code, Some(0), "{err}");
    }
    let a = std::fs::read(&first.path).unwrap();
    let b = std::fs::read(&second.path).unwrap();
    assert_eq!(a, b, "two chart frames of one timeline are byte-identical");
}

#[test]
fn a_terminal_and_a_chart_make_a_contact_sheet() {
    let sheet = TempPng::new("inputs-sheet");
    let (code, out_text, err) = reel(&[
        "contact-sheet",
        &fixture("video-inputs.toml"),
        "--scale",
        "0.25",
        "--out",
        sheet.as_str(),
        "--force",
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}{out_text}");
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["tiles"], 6);
    assert!(sheet.path.is_file());
}

#[test]
fn terminal_and_chart_render_to_video_deterministically() {
    if !needs_ffmpeg() {
        return;
    }
    let first = TempMp4::new("inputs-render-1");
    let second = TempMp4::new("inputs-render-2");
    for out in [&first, &second] {
        let (code, out_text, err) = reel(&[
            "render",
            &fixture("video-inputs.toml"),
            "--out",
            out.as_str(),
            "--json",
        ]);
        assert_eq!(code, Some(0), "{err}{out_text}");
        let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
        assert_eq!(value["result"]["frames"], 90);
    }
    let a = std::fs::read(&first.path).unwrap();
    let b = std::fs::read(&second.path).unwrap();
    assert_eq!(
        a, b,
        "two renders of one terminal-and-chart timeline are byte-identical"
    );
}

#[test]
fn editing_a_session_re_encodes_only_its_scene() {
    if !needs_ffmpeg() {
        return;
    }
    // The same trick the one-scene-edit test runs on fonts: a second render
    // with the session file changed must encode exactly one scene, the one
    // that names it — the key carries the session's bytes.
    let dir = std::env::temp_dir().join(format!("reel-inputs-edit-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("fonts")).unwrap();
    let font_from = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fonts/JetBrainsMono.ttf");
    std::fs::copy(&font_from, dir.join("fonts/JetBrainsMono.ttf")).unwrap();
    let cast = dir.join("session.cast");
    // A unique token per run, so the cache keys are this run's own and the
    // edit is an edit no earlier run ever stored.
    let unique = format!(
        "first-{}-{}",
        std::process::id(),
        TEMP_FILES.fetch_add(1, Ordering::Relaxed)
    );
    std::fs::write(
        &cast,
        format!(
            "{{\"version\": 2, \"width\": 40, \"height\": 10}}\n[0.2, \"o\", \"{unique}\\n\"]\n"
        ),
    )
    .unwrap();
    let timeline = dir.join("session.toml");
    std::fs::write(
        &timeline,
        r##"[output]
width = 320
height = 180
fps = 10

[fonts]
mono = "fonts/JetBrainsMono.ttf"

[[scenes]]
id = "a"
duration = 1.0
background = "#000000"

  [[scenes.items]]
  type = "terminal"
  source = "session.cast"
  x = 8
  y = 8
  w = 304
  h = 164
  font = "mono"

[[scenes]]
id = "b"
duration = 1.0
background = "#111111"
"##,
    )
    .unwrap();
    let first = TempMp4::new("inputs-edit-1");
    let (code, out_text, err) = reel(&[
        "render",
        timeline.to_str().unwrap(),
        "--out",
        first.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}{out_text}");
    // The session changes; the scene that names it must re-encode alone.
    std::fs::write(
        &cast,
        format!(
            "{{\"version\": 2, \"width\": 40, \"height\": 10}}\n[0.2, \"o\", \"edited-{}\\n\"]\n",
            unique.trim_start_matches("first-")
        ),
    )
    .unwrap();
    let second = TempMp4::new("inputs-edit-2");
    let (code, out_text, err) = reel(&[
        "render",
        timeline.to_str().unwrap(),
        "--out",
        second.as_str(),
        "--json",
    ]);
    assert_eq!(code, Some(0), "{err}{out_text}");
    let value: serde_json::Value = serde_json::from_str(out_text.trim()).unwrap();
    assert_eq!(value["result"]["encoded"], 1, "{}", out_text);
    assert_eq!(value["result"]["cached"], 1, "{}", out_text);
    // And the two videos differ: the edit changed the pixels.
    let a = std::fs::read(&first.path).unwrap();
    let b = std::fs::read(&second.path).unwrap();
    assert_ne!(a, b, "an edited session must change the video");
    let _ = std::fs::remove_dir_all(&dir);
}
