//! brain-rt — a fast, local runtime for AI agents: text edited by
//! programs, a graph of a code base, hybrid text search, a rule engine,
//! local embeddings.
//!
// The schema's example pack is one deeply nested `json!` literal.
#![recursion_limit = "512"]
//!
//! # Features
//!
//! The default build has no features and covers the model-light core:
//! `apply` (edit programs over plain text and markup), `core` (rule
//! engine), `warpbuild`/`warpsearch` (code-base graph), `text_index`,
//! `embed_index` (via the always-built [`crate::encoder::TextEncoder`]
//! boundary), `content` and `golden`.
//!
//! - `ast` — [`crate::astchunks`]: splits source code by its syntax tree
//!   (tree-sitter and nine language grammars). The graph
//!   [`crate::warpbuild`] produces depends on this feature: with `ast`,
//!   graph symbols come from tree-sitter chunk names; without it, from the
//!   line-based keyword heuristic, which can produce a false symbol from a
//!   line inside a string literal or a doc comment — the same input yields
//!   a different graph. A user who needs exact symbols enables `ast`.
//! - `onnx` — [`crate::embed`], [`crate::latent`], [`crate::inference`]:
//!   local text embeddings, weight manifests with hash checks and the
//!   compute-budget classifier (`ort`, `tokenizers`).
//!   **ort downloads the prebuilt ONNX Runtime library at build time by
//!   default** (ort-sys `download-binaries`; the library is cached in a
//!   user-level cache outside the repository — `~/Library/Caches/ort.pyke.io`
//!   on macOS, `~/.cache/ort.pyke.io` on Linux, overridable with
//!   `ORT_CACHE_DIR` — never inside this repository). To build without that
//!   download: enable ort's `load-dynamic` feature instead (in the
//!   dependency: `ort = { version = "=2.0.0-rc.15", default-features =
//!   false, features = ["load-dynamic", "ndarray"] }`) and point the
//!   `ORT_DYLIB_PATH` environment variable at a locally installed
//!   `libonnxruntime` — the library is then loaded at run time and ort
//!   panics at first use if it is missing. Alternatively, keep ort's
//!   default features but link a locally built runtime at compile time by
//!   setting `ORT_LIB_PATH` or `ORT_LIB_LOCATION` (checked by ort-sys's
//!   build script before any download; ort's `pkg-config` feature is
//!   another way to find a system library).
//! - `daemon` — [`crate::daemon`] and [`crate::watch`]: the localhost HTTP
//!   daemon and its file watcher (`tokio`, `notify`); implies `onnx`
//!   because the daemon's engine holds a `TextEmbed`, and `ast` because
//!   its text-corpus builders call [`crate::astchunks`] unconditionally.
//! - `coreml` — Apple CoreML execution provider (`ort/coreml`); implies
//!   `onnx`, meaningful on Apple silicon only.

pub mod apply;
#[cfg(feature = "ast")]
pub mod astchunks;
pub mod commands;
pub mod content;
pub mod core;
#[cfg(feature = "daemon")]
pub mod daemon;
#[cfg(feature = "onnx")]
pub mod embed;
pub mod embed_index;
pub mod encoder;
pub mod error;
pub mod golden;
#[cfg(feature = "onnx")]
pub mod inference;
#[cfg(feature = "onnx")]
pub mod latent;
/// The MCP server behind the `mcp` feature: the five-tool stdio adapter
/// over [`crate::commands`] (`brain-rt-mcp`).
#[cfg(feature = "mcp")]
pub mod mcp_server;
/// The JSON Schema of the CLI commands' inputs and outputs (`schema`).
pub mod schema;
pub mod text_index;
pub mod warpbuild;
pub mod warpsearch;
#[cfg(feature = "daemon")]
pub mod watch;

/// A sha256 hex string (weight integrity: the same function computes the manifest hashes).
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
