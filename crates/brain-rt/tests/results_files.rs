//! Every committed benchmark results file must validate against the
//! shared `agent_contract::BenchmarkRun` shape: one `tool` row, at least
//! one `analog` row, every analog on the same metrics with the same
//! units as the tool. This keeps the guarantee that a number quoted in a
//! README or a release video traces to a committed file that passes the
//! check (design section 9, and the README's "Benchmark results").

use std::path::{Path, PathBuf};

fn results_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benches/results/brain-rt")
}

#[test]
fn every_results_file_validates() {
    let dir = results_dir();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "no results files under {}; the numbers must be committed",
        dir.display()
    );
    for file in files {
        let text = std::fs::read_to_string(&file)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", file.display()));
        let run = agent_contract::BenchmarkRun::parse(&text)
            .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
        run.validate()
            .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
    }
}
