//! Frames rendered from the fixture timeline, compared pixel for pixel with
//! committed reference images. Set REEL_UPDATE_GOLDEN=1 to rewrite them. A
//! platform whose references are not committed skips the comparison with a
//! printed notice — it never fails there, and never skips silently.

use std::path::PathBuf;
use std::process::Command;

const TIMES: [(&str, &str); 5] = [
    ("intro-fade", "0.5"),
    ("intro-mid", "1.5"),
    ("outro", "4.0"),
    // The input layers: a terminal frame from the session cast, a chart
    // frame at the end of its reveal. The cursor's blink keeps both
    // moments exact: the terminal's period is 1 s and 2.0 is an on-half.
    ("terminal", "2.0"),
    ("chart", "2.5"),
];

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/golden")
}

/// The platform the frames are compared for: the running platform, unless
/// `REEL_GOLDEN_PLATFORM` overrides it — used only to simulate a platform
/// whose references are not committed (the skip path) on a machine whose
/// own references exist, never to test different pixels.
fn platform() -> String {
    if let Some(given) = std::env::var_os("REEL_GOLDEN_PLATFORM") {
        return given.to_string_lossy().into_owned();
    }
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// The notice a platform without reference images gets: which directory is
/// missing, and how to produce the images it should hold.
fn missing_notice(platform: &str) -> String {
    let directory = golden_dir().join(platform);
    format!(
        "golden frame test skipped: no reference images for this platform — {} does not exist. \
To produce them, run REEL_UPDATE_GOLDEN=1 cargo test -p reel --test golden on this platform and commit the images it writes there.",
        directory.display()
    )
}

/// Renders the three frames and compares each with its reference image, or
/// rewrites the references when REEL_UPDATE_GOLDEN is set. A platform whose
/// reference directory does not exist is skipped with [`missing_notice`],
/// on stderr so `cargo test` does not swallow it into a passing capture.
fn compare_or_update(platform: &str) {
    let updating = std::env::var_os("REEL_UPDATE_GOLDEN").is_some();
    let reference_dir = golden_dir().join(platform);
    if !updating && !reference_dir.is_dir() {
        let _ = writeln!(std::io::stderr(), "{}", missing_notice(platform));
        return;
    }
    let timeline = format!(
        "{}/tests/fixtures/timelines/basic.toml",
        env!("CARGO_MANIFEST_DIR")
    );
    // The golden frames come from three timelines: the basic one at its
    // three moments, and the terminal and chart fixtures at one each.
    let timelines: Vec<(&str, &str)> = TIMES
        .iter()
        .map(|(name, at)| match *name {
            "terminal" => ("timelines/terminal.toml", *at),
            "chart" => ("timelines/chart.toml", *at),
            _ => ("timelines/basic.toml", *at),
        })
        .collect();
    for ((name, at), (timeline_name, _)) in TIMES.iter().zip(&timelines) {
        let timeline = format!(
            "{}/tests/fixtures/{}",
            env!("CARGO_MANIFEST_DIR"),
            timeline_name
        );
        // The process id keeps two test runs (two worktrees) from rendering
        // into each other's file; the CLI refuses to overwrite.
        let actual =
            std::env::temp_dir().join(format!("reel-golden-{}-{name}.png", std::process::id()));
        let actual_str = actual.to_str().unwrap();
        // The update run leaves its own copy behind; the command refuses to
        // overwrite, so clear the way first.
        let _ = std::fs::remove_file(&actual);
        let status = Command::new(env!("CARGO_BIN_EXE_reel"))
            .args(["frame", &timeline, "--at", at, "--out", actual_str])
            .status()
            .unwrap();
        assert!(status.success(), "frame {name} at {at} failed");
        let reference = reference_dir.join(format!("{name}.png"));
        if updating {
            std::fs::create_dir_all(&reference_dir).unwrap();
            std::fs::copy(&actual, &reference).unwrap();
            continue;
        }
        // Reached only past the directory gate above, so a platform without
        // a committed reference directory never sees this panic; a directory
        // that exists but is missing one image is a broken commit, and the
        // test must say so.
        let expected = std::fs::read(&reference).unwrap_or_else(|e| {
            panic!(
                "missing golden image {}: {e}; run with REEL_UPDATE_GOLDEN=1",
                reference.display()
            )
        });
        assert_eq!(
            std::fs::read(&actual).unwrap(),
            expected,
            "frame {name} differs from the golden image"
        );
        let _ = std::fs::remove_file(&actual);
    }
}

use std::io::Write;

#[test]
fn frames_match_the_golden_images() {
    compare_or_update(&platform());
}

/// The skip path, pinned without touching the committed references: a
/// platform name committed nowhere has no reference directory, so the
/// comparison is skipped with the notice — not a panic. During an update
/// run the skip test stands aside, so it never writes a fake platform's
/// images into the fixtures.
#[test]
fn a_platform_without_references_is_skipped_with_a_notice() {
    if std::env::var_os("REEL_UPDATE_GOLDEN").is_some() {
        return;
    }
    let notice = missing_notice("reel-golden-none");
    assert!(
        notice.contains("reel-golden-none"),
        "the notice names the missing directory: {notice}"
    );
    assert!(
        notice.contains("REEL_UPDATE_GOLDEN=1 cargo test -p reel --test golden"),
        "the notice says how to produce the images: {notice}"
    );
    // The skip itself: renders nothing, compares nothing, passes. This is
    // the call that panicked before the skip existed. Nothing here may
    // assume the running platform has committed references — on CI's Linux
    // runners none are committed, and the ruling is that the test passes
    // there just the same.
    compare_or_update("reel-golden-none");
}
