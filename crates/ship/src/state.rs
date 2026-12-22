//! Where ship's state lives: `.ship/` at the repository root, git-ignored,
//! with a per-run view under `runs/` and content-addressed stage output under
//! `cache/`. ship writes nowhere else — never a tracked file, never git's
//! index.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Walks up from `start` to the nearest directory whose `Cargo.toml`
/// declares a `[workspace]`: the root ship operates on. A crate directory
/// (a `Cargo.toml` with only `[package]`) is passed through, so running
/// ship from inside `crates/ship` still finds the repository root. Purely
/// read-only.
pub fn find_repo_root(start: &Path) -> Option<PathBuf> {
    let mut dir = Some(start);
    while let Some(current) = dir {
        let manifest = current.join("Cargo.toml");
        if manifest.is_file()
            && std::fs::read_to_string(&manifest)
                .map(|text| text.contains("[workspace]"))
                .unwrap_or(false)
        {
            return Some(current.to_path_buf());
        }
        dir = current.parent();
    }
    None
}

/// A path under the repository root, as a `/`-separated string relative to
/// it. Manifests store only relative paths, so they survive a move of the
/// repository.
pub fn relative_to_root(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) => rel
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        // A path outside the root stays as it is rather than lying.
        Err(_) => path.to_string_lossy().to_string(),
    }
}

/// The `.ship` layout of one repository.
#[derive(Debug, Clone)]
pub struct ShipDirs {
    /// The repository root everything is relative to.
    pub root: PathBuf,
}

impl ShipDirs {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    pub fn ship_dir(&self) -> PathBuf {
        self.root.join(".ship")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.ship_dir().join("cache")
    }

    /// One stage's content-addressed output directory:
    /// `.ship/cache/<stage>/<input hash>/`.
    pub fn stage_dir(&self, stage: &str, input_hash: &str) -> PathBuf {
        self.cache_dir().join(stage).join(input_hash)
    }

    /// The same directory, relative to the repository root.
    pub fn stage_dir_rel(&self, stage: &str, input_hash: &str) -> String {
        format!(".ship/cache/{stage}/{input_hash}")
    }

    /// The per-run copy of one stage's manifest.
    pub fn run_file(&self, run_id: &str, stage: &str) -> PathBuf {
        self.ship_dir()
            .join("runs")
            .join(run_id)
            .join(format!("{stage}.json"))
    }

    /// Creates the directories a run writes into. The committed
    /// `.ship/.gitignore` keeps everything here out of version control.
    pub fn ensure(&self) -> io::Result<()> {
        fs::create_dir_all(self.cache_dir())?;
        fs::create_dir_all(self.ship_dir().join("runs"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::support::{temp_root, write};

    #[test]
    fn the_root_is_found_by_walking_up() {
        let root = temp_root("state-root");
        write(&root, "Cargo.toml", "[workspace]");
        let deep = write(&root, "crates/ship/src/lib.rs", "//! x");
        let found = find_repo_root(deep.parent().unwrap()).unwrap();
        assert_eq!(found, root);
        assert_eq!(
            find_repo_root(Path::new("/private/tmp/no-such-ship-dir")),
            None
        );
    }

    #[test]
    fn a_crate_directory_is_passed_through_to_the_workspace_root() {
        let root = temp_root("state-root-crate");
        write(&root, "Cargo.toml", "[workspace]\nmembers = [\"crates/x\"]");
        write(&root, "crates/x/Cargo.toml", "[package]\nname = \"x\"");
        let found = find_repo_root(&root.join("crates/x")).unwrap();
        assert_eq!(found, root);
    }

    #[test]
    fn the_layout_names_cache_and_run_paths() {
        let dirs = ShipDirs::new(Path::new("/repo"));
        assert_eq!(
            dirs.stage_dir("check", "abc"),
            PathBuf::from("/repo/.ship/cache/check/abc")
        );
        assert_eq!(dirs.stage_dir_rel("check", "abc"), ".ship/cache/check/abc");
        assert_eq!(
            dirs.run_file("1a2b3c4", "check"),
            PathBuf::from("/repo/.ship/runs/1a2b3c4/check.json")
        );
    }

    #[test]
    fn ensure_creates_the_state_directories() {
        let root = temp_root("state-ensure");
        let dirs = ShipDirs::new(&root);
        dirs.ensure().unwrap();
        assert!(dirs.cache_dir().is_dir());
        assert!(dirs.ship_dir().join("runs").is_dir());
    }

    #[test]
    fn paths_are_relative_to_the_root() {
        assert_eq!(
            relative_to_root(Path::new("/repo"), Path::new("/repo/target/release/ship")),
            "target/release/ship"
        );
        // A path outside the root stays as it is rather than lying.
        assert_eq!(
            relative_to_root(Path::new("/repo"), Path::new("/other/x")),
            "/other/x"
        );
    }
}
