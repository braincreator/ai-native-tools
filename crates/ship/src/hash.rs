//! Content addressing: SHA-256 of bytes and files, the input file set of a
//! stage, and the input hash that names its cache directory.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::json;
use sha2::{Digest, Sha256};

/// The SHA-256 of some bytes, as lower-case hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// The SHA-256 of a file's bytes.
pub fn file_sha256(path: &Path) -> io::Result<String> {
    let bytes = fs::read(path)?;
    Ok(sha256_hex(&bytes))
}

/// One input file of a stage: its path relative to the repository root and
/// the hash of its bytes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct InputFile {
    pub path: String,
    pub sha256: String,
}

/// What a stage reads. A directory root is walked recursively; a file root
/// is hashed directly; an optional file is hashed when it exists and skipped
/// when it does not — for configuration (`rustfmt.toml`, `clippy.toml`,
/// `.cargo/config.toml`) whose arrival later must change the input hash
/// without breaking a repository that never had it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputRoot {
    Dir(&'static str),
    File(&'static str),
    OptionalFile(&'static str),
}

/// Directories never counted as stage input, at any depth: version control,
/// ship's own state, and build output.
const SKIPPED_DIRS: [&str; 3] = [".git", ".ship", "target"];
/// Files never counted: Finder noise.
const SKIPPED_FILES: [&str; 1] = [".DS_Store"];

fn walk_dir(root: &Path, base: &str, files: &mut Vec<InputFile>) -> io::Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(root.join(base))?
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .map(|entry| entry.path())
        .collect();
    // Sorted here so the walk order does not depend on the file system.
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let rel = if base.is_empty() {
            name.clone()
        } else {
            format!("{base}/{name}")
        };
        let file_type = fs::symlink_metadata(&path)?.file_type();
        if file_type.is_symlink() {
            continue; // never follow links out of the tree
        }
        if file_type.is_dir() {
            if SKIPPED_DIRS.contains(&name.as_str()) {
                continue;
            }
            walk_dir(root, &rel, files)?;
        } else if !SKIPPED_FILES.contains(&name.as_str()) {
            files.push(InputFile {
                path: rel,
                sha256: file_sha256(&path)?,
            });
        }
    }
    Ok(())
}

/// Every input file of a stage: the union of its roots, sorted by path,
/// each with the hash of its bytes.
pub fn collect_inputs(repo_root: &Path, roots: &[InputRoot]) -> io::Result<Vec<InputFile>> {
    let mut files = Vec::new();
    for root in roots {
        match root {
            InputRoot::Dir(dir) => walk_dir(repo_root, dir, &mut files)?,
            InputRoot::File(file) => files.push(InputFile {
                path: (*file).to_string(),
                sha256: file_sha256(&repo_root.join(file))?,
            }),
            InputRoot::OptionalFile(file) => {
                let path = repo_root.join(file);
                if path.is_file() {
                    files.push(InputFile {
                        path: (*file).to_string(),
                        sha256: file_sha256(&path)?,
                    });
                }
            }
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}

/// The input hash that names a stage's cache directory: the SHA-256 of a
/// canonical description of everything the stage reads, the stage's name and
/// the selected flags included, so a change to any of them is a new run.
pub fn input_hash(stage: &str, ship_version: &str, flags_key: &str, files: &[InputFile]) -> String {
    let description = json!({
        "stage": stage,
        "ship_version": ship_version,
        "flags": flags_key,
        "files": files.iter().map(|f| json!({"path": f.path, "sha256": f.sha256})).collect::<Vec<_>>(),
    });
    sha256_hex(description.to_string().as_bytes())
}

#[cfg(test)]
pub(crate) mod support {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// A fresh directory for one unit test, outside the repository.
    pub(crate) fn temp_root(name: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("ship-unit-{}-{}-{}", name, std::process::id(), id));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp root created");
        dir
    }

    /// Writes a file (creating parent directories) into a temp root.
    pub(crate) fn write(root: &Path, rel: &str, contents: &str) -> PathBuf {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        fs::write(&path, contents).expect("file written");
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use support::{temp_root, write};

    #[test]
    fn sha256_is_the_known_digest() {
        assert_eq!(
            sha256_hex(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn collect_inputs_walks_sorted_and_skips_state_and_noise() {
        let root = temp_root("inputs");
        write(&root, "src/lib.rs", "fn main() {}");
        write(&root, "src/deep/mod.rs", "pub fn f() {}");
        write(&root, "target/debug/lib.rlib", "bytes");
        write(&root, ".git/HEAD", "ref: main");
        write(&root, ".DS_Store", "noise");
        let files = collect_inputs(&root, &[InputRoot::Dir("src")]).unwrap();
        assert_eq!(
            files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["src/deep/mod.rs", "src/lib.rs"]
        );
        let first = collect_inputs(&root, &[InputRoot::Dir("src")]).unwrap();
        assert_eq!(files, first);
    }

    #[test]
    fn a_file_root_is_counted_once_and_union_dedupes() {
        let root = temp_root("inputs-file");
        write(&root, "Cargo.toml", "[workspace]");
        let files = collect_inputs(
            &root,
            &[InputRoot::File("Cargo.toml"), InputRoot::File("Cargo.toml")],
        )
        .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].sha256, sha256_hex(b"[workspace]"));
    }

    #[test]
    fn an_optional_file_is_skipped_when_absent_and_hashed_when_present() {
        let root = temp_root("inputs-optional");
        let files = collect_inputs(
            &root,
            &[
                InputRoot::OptionalFile("rustfmt.toml"),
                InputRoot::File("keep.toml"),
            ],
        );
        // The required file is still missing here, so the collection fails —
        // the optional one must not be the reason.
        assert!(files.is_err());
        write(&root, "keep.toml", "x = 1");
        let without = collect_inputs(
            &root,
            &[
                InputRoot::OptionalFile("rustfmt.toml"),
                InputRoot::File("keep.toml"),
            ],
        )
        .unwrap();
        assert_eq!(without.len(), 1, "the absent optional file is skipped");
        write(&root, "rustfmt.toml", "hard_tabs = true");
        let with = collect_inputs(
            &root,
            &[
                InputRoot::OptionalFile("rustfmt.toml"),
                InputRoot::File("keep.toml"),
            ],
        )
        .unwrap();
        assert_eq!(with.len(), 2);
        // Sorted: keep.toml first, the optional file second.
        assert_eq!(with[1].path, "rustfmt.toml");
        // And its arrival changes the input hash.
        assert_ne!(
            input_hash("check", "0.1.0", "", &without),
            input_hash("check", "0.1.0", "", &with)
        );
    }

    #[test]
    fn a_changed_byte_changes_the_input_hash() {
        let root = temp_root("inputs-hash");
        write(&root, "src/lib.rs", "fn a() {}");
        let files = collect_inputs(&root, &[InputRoot::Dir("src")]).unwrap();
        let before = input_hash("check", "0.1.0", "steps=fmt", &files);
        write(&root, "src/lib.rs", "fn b() {}");
        let files = collect_inputs(&root, &[InputRoot::Dir("src")]).unwrap();
        let after = input_hash("check", "0.1.0", "steps=fmt", &files);
        assert_ne!(before, after);
        // The same inputs give the same hash: the cache key is deterministic.
        let again = input_hash("check", "0.1.0", "steps=fmt", &files);
        assert_eq!(after, again);
    }

    #[test]
    fn the_stage_name_and_flags_are_part_of_the_hash() {
        let root = temp_root("inputs-hash-stage");
        write(&root, "src/lib.rs", "fn a() {}");
        let files = collect_inputs(&root, &[InputRoot::Dir("src")]).unwrap();
        let check = input_hash("check", "0.1.0", "steps=fmt", &files);
        let build = input_hash("build", "0.1.0", "steps=fmt", &files);
        let with_bench = input_hash("check", "0.1.0", "steps=fmt;benchmarks=true", &files);
        assert_ne!(check, build);
        assert_ne!(check, with_bench);
    }
}
