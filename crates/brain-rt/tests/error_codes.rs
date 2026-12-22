//! One test per error code of the design's table (section 7) plus
//! `ENV_FEATURE`, each through a public call site — the CLI where the
//! code is reachable from it, the library where only a direct call can
//! produce the code. Weights and ONNX codes exist only under their
//! feature, so those tests are feature-gated.

use agent_contract::exit::Exit;

/// A temp path unique per call (tests of one process run in parallel).
fn temp_path(name: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    std::env::temp_dir()
        .join(format!(
            "brain-rt-codes-{}-{}-{}",
            name,
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ))
        .to_string_lossy()
        .into_owned()
}

fn brain_rt(args: &[&str]) -> (Option<i32>, String) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_brain-rt"))
        .args(args)
        .output()
        .expect("brain-rt runs");
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

fn error_code(out: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(out.trim()).expect("one envelope");
    value["errors"][0]["code"].as_str().unwrap().to_owned()
}

// ── INPUT_PROGRAM ────────────────────────────────────────────────────────────

#[test]
fn input_program_a_program_that_does_not_parse() {
    let program = temp_path("prog");
    std::fs::write(&program, "{not json").unwrap();
    let (code, out) = brain_rt(&["apply", &program, "--json"]);
    assert_eq!(code, Some(1));
    assert_eq!(error_code(&out), "INPUT_PROGRAM");
}

// ── INPUT_APPLY ──────────────────────────────────────────────────────────────

#[test]
fn input_apply_a_step_that_cannot_apply() {
    let program = temp_path("prog");
    std::fs::write(&program, r#"[{"op": "remove_line", "args": [99]}]"#).unwrap();
    let (code, out) = brain_rt(&["apply", &program, "--json"]);
    assert_eq!(code, Some(1));
    assert_eq!(error_code(&out), "INPUT_APPLY");
}

// ── INPUT_GRAPH ──────────────────────────────────────────────────────────────

#[test]
fn input_graph_a_graph_that_does_not_parse() {
    let graph = temp_path("graph");
    std::fs::write(&graph, "neither nodes nor links").unwrap();
    let (code, out) = brain_rt(&["search", &graph, "x", "--json"]);
    assert_eq!(code, Some(1));
    assert_eq!(error_code(&out), "INPUT_GRAPH");
}

// ── INPUT_RULES ──────────────────────────────────────────────────────────────

#[test]
fn input_rules_rules_that_do_not_compile() {
    let rules = temp_path("rules");
    std::fs::write(
        &rules,
        r#"{"domains": {"kv": {"kind": "kv"}}, "packs": [{"name": "b", "rules": [{}]}]}"#,
    )
    .unwrap();
    let payload = temp_path("payload");
    std::fs::write(&payload, r#"{"payloads": {"kv": {}}}"#).unwrap();
    let (code, out) = brain_rt(&["scan", &rules, &payload, "--json"]);
    assert_eq!(code, Some(1));
    assert_eq!(error_code(&out), "INPUT_RULES");
}

// ── ENV_FEATURE ──────────────────────────────────────────────────────────────

/// The machine's build lacks the feature; the binary still knows the
/// command. Only compiled when the feature is off — under the feature the
/// command works (see tests/cli.rs), so the code cannot be produced.
#[cfg(not(feature = "onnx"))]
#[test]
fn env_feature_a_command_without_its_feature() {
    let (code, out) = brain_rt(&["embed", "/tmp/weights", "--json"]);
    assert_eq!(code, Some(Exit::Environment.code().into()));
    assert_eq!(error_code(&out), "ENV_FEATURE");
}

// ── INPUT_WEIGHTS_* and ENV_ONNX (feature onnx) ─────────────────────────────

#[cfg(feature = "onnx")]
mod with_onnx {
    use super::*;

    /// A weights directory whose manifest names a model file that does not
    /// exist (`INPUT_WEIGHTS_MISSING`).
    #[test]
    fn input_weights_missing_the_model_file_is_not_there() {
        let dir = temp_path("weights");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            std::path::Path::new(&dir).join("manifest.json"),
            r#"{"schema":"brain-rt/1","version":1,
                "models":{"router":{"kind":"onnx","file":"router.onnx","sha256":"deadbeef"}}}"#,
        )
        .unwrap();
        let features = temp_path("features");
        std::fs::write(&features, "[1, 0, 0, 0]").unwrap();
        let (code, out) = brain_rt(&["decide", &dir, &features, "--json"]);
        assert_eq!(code, Some(1));
        assert_eq!(error_code(&out), "INPUT_WEIGHTS_MISSING");
    }

    /// `INPUT_WEIGHTS_HASH`: the model file exists, its sha256 does not
    /// match the manifest.
    #[test]
    fn input_weights_hash_a_tampered_model_file() {
        let dir = temp_path("weights");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            std::path::Path::new(&dir).join("router.onnx"),
            b"not really onnx",
        )
        .unwrap();
        std::fs::write(
            std::path::Path::new(&dir).join("manifest.json"),
            r#"{"schema":"brain-rt/1","version":1,
                "models":{"router":{"kind":"onnx","file":"router.onnx","sha256":"deadbeef"}}}"#,
        )
        .unwrap();
        let features = temp_path("features");
        std::fs::write(&features, "[1, 0, 0, 0]").unwrap();
        let (code, out) = brain_rt(&["decide", &dir, &features, "--json"]);
        assert_eq!(code, Some(1));
        assert_eq!(error_code(&out), "INPUT_WEIGHTS_HASH");
    }

    /// `ENV_ONNX`: a manifest with a matching hash names a file that is not
    /// a model, so the ONNX runtime cannot build a session from it.
    #[test]
    fn env_onnx_a_session_that_cannot_build() {
        let dir = temp_path("weights");
        std::fs::create_dir_all(&dir).unwrap();
        let bytes = b"definitely not an onnx model";
        let sha = brain_rt::sha256_hex(bytes);
        std::fs::write(std::path::Path::new(&dir).join("router.onnx"), bytes).unwrap();
        std::fs::write(
            std::path::Path::new(&dir).join("manifest.json"),
            format!(
                r#"{{"schema":"brain-rt/1","version":1,
                "models":{{"router":{{"kind":"onnx","file":"router.onnx","sha256":"{sha}"}}}}}}"#
            ),
        )
        .unwrap();
        let features = temp_path("features");
        std::fs::write(&features, "[1, 0, 0, 0]").unwrap();
        let (code, out) = brain_rt(&["decide", &dir, &features, "--json"]);
        assert_eq!(code, Some(3));
        assert_eq!(error_code(&out), "ENV_ONNX");
    }
}

// ── TOOL_* ───────────────────────────────────────────────────────────────────

/// `TOOL_IO` from a public library call: the per-file graph cache writes
/// into a directory that cannot be created (its parent is a regular file).
#[test]
fn tool_io_a_cache_directory_that_cannot_be_created() {
    let root = temp_path("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        std::path::Path::new(&root).join("m.py"),
        "def fn():\n    pass\n",
    )
    .unwrap();
    // the cache path's parent is a file, not a directory
    let cache = std::path::Path::new(&root)
        .join("blocker.txt")
        .join("cache.json");
    std::fs::write(std::path::Path::new(&root).join("blocker.txt"), b"x").unwrap();
    let error =
        brain_rt::warpbuild::build_graph_with_cache(std::path::Path::new(&root), Some(&cache))
            .expect_err("the cache directory cannot be created");
    assert_eq!(error.code, "TOOL_IO", "{error}");
    assert_eq!(Exit::for_code(error.code), Exit::Tool);
}

/// `TOOL_CACHE` from a public library call: the index cache file of a key
/// that was never saved does not exist, so the read fails.
#[test]
fn tool_cache_a_cache_file_that_does_not_exist() {
    let dir = temp_path("cache");
    std::fs::create_dir_all(&dir).unwrap();
    let error = match brain_rt::text_index::SemanticTextIndex::load(
        std::path::Path::new(&dir),
        "no-such-key",
    ) {
        Err(error) => error,
        Ok(_) => panic!("no cache was saved under this key"),
    };
    assert_eq!(error.code, "TOOL_CACHE", "{error}");
}

/// `TOOL_FAILED` names a bug inside the crate: no input reaches it through
/// a public function (that is the point of the code). The test pins the
/// constructor's contract — the code, its exit class and the conversion
/// into the contract's error — so the class cannot drift.
#[test]
fn tool_failed_the_code_of_an_internal_bug() {
    let error = brain_rt::error::Error::tool("invariant broken");
    assert_eq!(error.code, "TOOL_FAILED");
    assert_eq!(Exit::for_code(error.code), Exit::Tool);
    let contract: agent_contract::ContractError = error.into();
    assert_eq!(contract.code, "TOOL_FAILED");
}

// ── INPUT_TYPE through the CLI (feature daemon: serve with a bad --host) ────

#[cfg(feature = "daemon")]
mod with_daemon {
    use std::io::Read;

    /// `INPUT_TYPE`: `serve --host` with a value that is not a bindable
    /// address. The daemon feature is required because `serve` parses the
    /// address only under it; without the feature the command answers
    /// `ENV_FEATURE` (see the test above).
    #[test]
    fn input_type_serve_with_an_unbindable_host() {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_brain-rt"))
            .args(["serve", "--host", "not-an-address", "--port", "9"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .output()
            .expect("brain-rt serve runs");
        let raw = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            output.status.code(),
            Some(agent_contract::exit::Exit::Input.code().into())
        );
        assert!(raw.contains("INPUT_TYPE"), "{raw}");
        assert!(raw.contains("not-an-address"), "{raw}");
    }

    #[test]
    fn tool_io_serve_on_an_occupied_port() {
        // occupy a port first: the daemon's bind must fail with TOOL_IO
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_brain-rt"))
            .args(["serve", "--port", &port.to_string()])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("brain-rt serve runs");
        let mut raw = String::new();
        // read_to_end blocks until the process exits; serve exits on bind
        // failure — hold the port long enough that the failure is the
        // occupied address and not a race with our own drop
        std::thread::sleep(std::time::Duration::from_millis(500));
        if let Ok(status) = child.wait() {
            let _ = child.stderr.take().unwrap().read_to_string(&mut raw);
            assert_eq!(status.code(), Some(2), "{raw}");
            assert!(raw.contains("TOOL_IO"), "{raw}");
        } else {
            let _ = child.kill();
        }
        drop(listener);
    }
}
