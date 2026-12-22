//! Frames rendered from the fixture design, compared byte for byte with
//! committed reference files. Set ARTBOARD_UPDATE_GOLDEN=1 to rewrite them. A
//! platform whose references are not committed skips the comparison with a
//! printed notice — it never fails there, and never skips silently.

use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/golden")
}

/// The platform the frames are compared for: the running platform, unless
/// `ARTBOARD_GOLDEN_PLATFORM` overrides it — used only to simulate a platform
/// whose references are not committed (the skip path) on a machine whose
/// own references exist, never to test different bytes.
fn platform() -> String {
    if let Some(given) = std::env::var_os("ARTBOARD_GOLDEN_PLATFORM") {
        return given.to_string_lossy().into_owned();
    }
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// The notice a platform without reference files gets: which directory is
/// missing, and how to produce the files it should hold.
fn missing_notice(platform: &str) -> String {
    let directory = golden_dir().join(platform);
    format!(
        "golden frame test skipped: no reference files for this platform — {directory} does not exist. \
To produce them, run ARTBOARD_UPDATE_GOLDEN=1 cargo test -p artboard --test golden on this platform and commit the files it writes there.",
        directory = directory.display()
    )
}

/// The fixtures the goldens hold: the design file, the frame it names, and
/// the two reference names — the SVG and the half-size PNG preview.
const FIXTURES: [(&str, &str, &str, &str); 2] = [
    ("poster.toml", "poster", "poster.svg", "poster-scaled.png"),
    (
        "dashboard.toml",
        "dashboard",
        "dashboard.svg",
        "dashboard-scaled.png",
    ),
];

/// Renders every fixture design's SVG and its half-size PNG preview, and
/// compares each with its reference file, or rewrites the references when
/// ARTBOARD_UPDATE_GOLDEN is set. A platform whose reference directory does
/// not exist is skipped with [`missing_notice`], on stderr so `cargo test`
/// does not swallow it into a passing capture.
fn compare_or_update(platform: &str) {
    let updating = std::env::var_os("ARTBOARD_UPDATE_GOLDEN").is_some();
    let reference_dir = golden_dir().join(platform);
    if !updating && !reference_dir.is_dir() {
        let _ = writeln!(std::io::stderr(), "{}", missing_notice(platform));
        return;
    }
    for (design_file, frame, svg_name, png_name) in FIXTURES {
        let design = format!(
            "{}/tests/fixtures/designs/{design_file}",
            env!("CARGO_MANIFEST_DIR")
        );
        // Both outputs render into temporary files first: a compare run
        // must not touch the committed references, and the update run
        // copies them over once the render succeeded.
        let unique = format!("artboard-golden-{}-{}", std::process::id(), platform);
        let svg_temp = std::env::temp_dir().join(format!("{unique}-{svg_name}"));
        let png_temp = std::env::temp_dir().join(format!("{unique}-scaled-{png_name}"));
        let _ = std::fs::remove_file(&svg_temp);
        let _ = std::fs::remove_file(&png_temp);
        let svg_status = Command::new(env!("CARGO_BIN_EXE_artboard"))
            .args([
                "svg",
                &design,
                "--frame",
                frame,
                "--out",
                svg_temp.to_str().unwrap(),
                "--force",
            ])
            .status()
            .unwrap();
        assert!(svg_status.success(), "svg export failed for {design_file}");
        let png_status = Command::new(env!("CARGO_BIN_EXE_artboard"))
            .args([
                "png",
                &design,
                "--scale",
                "0.5",
                "--out",
                png_temp.to_str().unwrap(),
                "--force",
            ])
            .status()
            .unwrap();
        assert!(png_status.success(), "png export failed for {design_file}");

        let svg_reference = reference_dir.join(svg_name);
        let png_reference = reference_dir.join(png_name);
        if updating {
            std::fs::create_dir_all(&reference_dir).unwrap();
            std::fs::copy(&svg_temp, &svg_reference).unwrap();
            std::fs::copy(&png_temp, &png_reference).unwrap();
            continue;
        }
        // Reached only past the directory gate above, so a platform
        // without a committed reference directory never sees these panics;
        // a directory that exists but is missing one file is a broken
        // commit, and the test must say so.
        let expected = std::fs::read(&svg_reference).unwrap_or_else(|e| {
            panic!(
                "missing golden file {}: {e}; run with ARTBOARD_UPDATE_GOLDEN=1",
                svg_reference.display()
            )
        });
        assert_eq!(
            std::fs::read(&svg_temp).unwrap(),
            expected,
            "the SVG differs from the golden file"
        );
        let expected = std::fs::read(&png_reference).unwrap_or_else(|e| {
            panic!(
                "missing golden file {}: {e}; run with ARTBOARD_UPDATE_GOLDEN=1",
                png_reference.display()
            )
        });
        assert_eq!(
            std::fs::read(&png_temp).unwrap(),
            expected,
            "the PNG differs from the golden file"
        );
        let _ = std::fs::remove_file(&svg_temp);
        let _ = std::fs::remove_file(&png_temp);
    }
}

#[test]
fn frames_match_the_golden_files() {
    compare_or_update(&platform());
}

/// The skip path, pinned without touching the committed references: a
/// platform name committed nowhere has no reference directory, so the
/// comparison is skipped with the notice — not a panic. During an update
/// run the skip test stands aside, so it never writes a fake platform's
/// files into the fixtures.
#[test]
fn a_platform_without_references_is_skipped_with_a_notice() {
    if std::env::var_os("ARTBOARD_UPDATE_GOLDEN").is_some() {
        return;
    }
    let notice = missing_notice("artboard-golden-none");
    assert!(
        notice.contains("artboard-golden-none"),
        "the notice names the missing directory: {notice}"
    );
    assert!(
        notice.contains("ARTBOARD_UPDATE_GOLDEN=1 cargo test -p artboard --test golden"),
        "the notice says how to produce the files: {notice}"
    );
    // The skip itself: renders nothing, compares nothing, passes. This is
    // the call that panicked before the skip existed. Nothing here may
    // assume the running platform has committed references — on CI's Linux
    // runners none are committed, and the ruling is that the test passes
    // there just the same.
    compare_or_update("artboard-golden-none");
}
