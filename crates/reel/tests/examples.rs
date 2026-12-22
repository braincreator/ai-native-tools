//! The timelines under `examples/reel/` are the crate's public face — the
//! README links to them — so they cannot rot: on every `cargo test
//! --workspace`, every `*.toml` in that directory must validate, and one
//! quarter-size frame of every timeline must render, through the same two
//! commands a user runs (`reel validate`, then `reel frame --scale 0.25`).
//! A quarter-size frame of the largest example is a handful of milliseconds
//! even in a dev build, so the test stays fast; release is not required.

use agent_contract::conformance::check_json_output;
use std::path::{Path, PathBuf};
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

fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/reel")
}

/// Every timeline of the examples directory, sorted by name so the failure
/// of one is reported the same way on every machine.
fn timelines() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(examples_dir())
        .expect("examples/reel exists")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "toml")
        })
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "no timelines under {}; the examples are documentation, they must exist",
        examples_dir().display()
    );
    files
}

/// Counts the temporary paths of this process, so no two tests — and no two
/// runs, should the operating system reuse a process id — ever share a file.
static TEMP_FILES: AtomicU64 = AtomicU64::new(0);

/// A unique path in the temporary directory, removed when the value drops,
/// whatever the test's outcome.
struct TempPng {
    path: std::path::PathBuf,
}

impl TempPng {
    fn new(tag: &str) -> Self {
        let unique = TEMP_FILES.fetch_add(1, Ordering::Relaxed);
        Self {
            path: std::env::temp_dir().join(format!(
                "reel-examples-test-{tag}-{}-{unique}.png",
                std::process::id()
            )),
        }
    }

    fn as_str(&self) -> &str {
        self.path.to_str().unwrap()
    }
}

impl Drop for TempPng {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[test]
fn every_example_validates_and_renders_one_frame() {
    for timeline in timelines() {
        let path = timeline.to_str().expect("the path is utf-8");
        let name = timeline
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();

        // Validate first, as the agent loop does: the JSON envelope carries
        // the duration, and the frame time is the middle of the video.
        let (code, out, err) = reel(&["validate", path, "--json"]);
        assert_eq!(code, Some(0), "{name}.toml does not validate: {err}{out}");
        check_json_output(&out).unwrap_or_else(|error| panic!("{name}.toml: {error}"));
        let value: serde_json::Value =
            serde_json::from_str(out.trim()).unwrap_or_else(|error| panic!("{name}.toml: {error}"));
        let duration = value["result"]["duration"]
            .as_f64()
            .unwrap_or_else(|| panic!("{name}.toml: validate reports no duration: {out}"));
        let scenes = value["result"]["scenes"].as_array().expect("scenes").len();
        assert!(scenes > 0, "{name}.toml has no scenes");
        let width = value["result"]["width"].as_f64().unwrap();
        let height = value["result"]["height"].as_f64().unwrap();

        // One frame, quarter size: the render exercises the fonts, the
        // images and the containers the file names, not just its syntax.
        let frame = TempPng::new(name);
        let at = duration / 2.0;
        let at_text = format!("{at}");
        let (code, out, err) = reel(&[
            "frame",
            path,
            "--at",
            at_text.as_str(),
            "--scale",
            "0.25",
            "--out",
            frame.as_str(),
            "--force",
            "--json",
        ]);
        assert_eq!(code, Some(0), "{name}.toml does not frame: {err}{out}");
        check_json_output(&out).unwrap_or_else(|error| panic!("{name}.toml: {error}"));
        let value: serde_json::Value =
            serde_json::from_str(out.trim()).unwrap_or_else(|error| panic!("{name}.toml: {error}"));
        assert!(frame.path.is_file(), "{name}.toml: no PNG was written");
        assert_eq!(
            value["result"]["width"].as_f64().unwrap(),
            width * 0.25,
            "{name}.toml: the frame is not quarter width"
        );
        assert_eq!(
            value["result"]["height"].as_f64().unwrap(),
            height * 0.25,
            "{name}.toml: the frame is not quarter height"
        );
    }
}

#[test]
fn the_showcase_is_a_showcase() {
    // The file the README links in its video: 1080p at 30 fps, between 45
    // and 60 seconds, so the README's claim stays true.
    let path = examples_dir().join("showcase.toml");
    let (code, out, err) = reel(&["validate", path.to_str().unwrap(), "--json"]);
    assert_eq!(code, Some(0), "showcase.toml does not validate: {err}{out}");
    let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(value["result"]["width"], 1920);
    assert_eq!(value["result"]["height"], 1080);
    assert_eq!(value["result"]["fps"], 30);
    let duration = value["result"]["duration"].as_f64().unwrap();
    assert!(
        (45.0..=60.0).contains(&duration),
        "showcase.toml lasts {duration} s; the README says it is 45 to 60"
    );
}
