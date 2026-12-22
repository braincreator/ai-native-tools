#!/bin/sh
# Builds and tests brain-rt under every feature set a user may choose:
# - cargo check for all eight combinations of ast/onnx/daemon;
# - cargo check for `mcp` (the MCP server) alone and with `ast`, the set
#   that changes the graph `search_graph`'s root form builds;
# - cargo check and cargo test with the widest set the platform builds
#   (--all-features on macOS, which adds coreml and mcp on top of
#   ast,onnx,daemon; the same without coreml elsewhere);
# - cargo clippy --all-targets -D warnings for the default set and --all-features;
# - cargo test for the default set and for each single feature.
#
# Runs on a machine that has never built this crate: the first build of the
# `onnx` feature makes ort download the prebuilt ONNX Runtime library at
# build time into a user-level cache outside the repository
# (~/Library/Caches/ort.pyke.io on macOS, ~/.cache/ort.pyke.io on Linux,
# overridable with ORT_CACHE_DIR — nothing lands in the repository; see the
# crate docs in crates/brain-rt/src/lib.rs for the no-download alternatives).
#
# Prints one line per feature set and exits on the first failure.
set -eu

CRATE=brain-rt

# The widest set a platform can build. `coreml` is Apple-only (it selects the
# CoreML execution provider, for which no prebuilt ONNX Runtime exists on
# other targets), so `--all-features` is used on macOS and the same set
# without `coreml` everywhere else.
case "$(uname -s)" in
    Darwin) ALL="--all-features"; ALL_SET="ast,onnx,daemon,coreml,mcp" ;;
    *) ALL="--features ast,onnx,daemon,mcp"; ALL_SET="ast,onnx,daemon,mcp" ;;
esac

for features in "" "ast" "onnx" "daemon" "ast,onnx" "ast,daemon" "onnx,daemon" "ast,onnx,daemon" "mcp" "mcp,ast"; do
    echo "check    features '${features}'"
    cargo check -p "$CRATE" --no-default-features --features "$features"
done

echo "check    the widest set ($ALL_SET)"
cargo check -p "$CRATE" $ALL

echo "clippy   default set (no features)"
cargo clippy -p "$CRATE" --all-targets -- -D warnings

echo "clippy   the widest set ($ALL_SET)"
cargo clippy -p "$CRATE" --all-targets $ALL -- -D warnings

echo "test     default set (no features)"
cargo test -p "$CRATE" --no-default-features

for features in "ast" "onnx" "daemon" "mcp"; do
    echo "test     features '${features}'"
    cargo test -p "$CRATE" --no-default-features --features "$features"
done

echo "test     the widest set ($ALL_SET)"
cargo test -p "$CRATE" $ALL

# artboard has one feature: `mcp`, the `artboard-mcp` server (the CLI is
# the default build, already covered by cargo test --workspace). The MCP
# server's own gate lives here with brain-rt's, the repository's one
# feature-combination script.
echo "check    artboard features ''"
cargo check -p artboard

echo "check    artboard features 'mcp'"
cargo check -p artboard --features mcp

echo "clippy   artboard features 'mcp'"
cargo clippy -p artboard --all-targets --features mcp -- -D warnings

echo "test     artboard features 'mcp'"
cargo test -p artboard --features mcp
