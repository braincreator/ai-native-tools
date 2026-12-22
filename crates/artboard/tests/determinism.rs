//! Two exports of one design are byte-identical: the determinism the
//! design promises within a build, for the SVG and for the PNG.

use std::process::Command;

fn artboard(args: &[&str]) {
    let status = Command::new(env!("CARGO_BIN_EXE_artboard"))
        .args(args)
        .status()
        .expect("artboard runs");
    assert!(status.success(), "artboard {args:?} failed");
}

/// A unique path in the temporary directory, removed when the value drops.
struct TempFile {
    path: std::path::PathBuf,
}

impl TempFile {
    fn new(tag: &str, extension: &str) -> Self {
        Self {
            path: std::env::temp_dir().join(format!(
                "artboard-determinism-{tag}-{}.{extension}",
                std::process::id()
            )),
        }
    }

    fn as_str(&self) -> &str {
        self.path.to_str().unwrap()
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn design() -> String {
    format!(
        "{}/tests/fixtures/designs/poster.toml",
        env!("CARGO_MANIFEST_DIR")
    )
}

#[test]
fn two_svg_exports_are_byte_identical() {
    let first = TempFile::new("svg-1", "svg");
    let second = TempFile::new("svg-2", "svg");
    artboard(&[
        "svg",
        &design(),
        "--frame",
        "poster",
        "--out",
        first.as_str(),
        "--force",
    ]);
    artboard(&[
        "svg",
        &design(),
        "--frame",
        "poster",
        "--out",
        second.as_str(),
        "--force",
    ]);
    assert_eq!(
        std::fs::read(&first.path).unwrap(),
        std::fs::read(&second.path).unwrap()
    );
}

#[test]
fn two_png_exports_are_byte_identical() {
    let first = TempFile::new("png-1", "png");
    let second = TempFile::new("png-2", "png");
    artboard(&[
        "png",
        &design(),
        "--scale",
        "0.5",
        "--out",
        first.as_str(),
        "--force",
    ]);
    artboard(&[
        "png",
        &design(),
        "--scale",
        "0.5",
        "--out",
        second.as_str(),
        "--force",
    ]);
    assert_eq!(
        std::fs::read(&first.path).unwrap(),
        std::fs::read(&second.path).unwrap()
    );
}
