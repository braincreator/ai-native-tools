#!/bin/sh
# Workflow Setup step (GitVerse only — GitHub installs the toolchain with
# dtolnay/rust-toolchain instead): brings up the pinned Rust toolchain and
# adds any targets passed as arguments (e.g. wasm32-unknown-unknown for
# scripts/wasm-check.sh).
#
# Usage: sh scripts/ci-setup-rust.sh [target ...]
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
. "$here/ci-ensure-rust.sh"

# The channel and the rustfmt/clippy components are pinned by
# rust-toolchain.toml; rustup adds them on first use. Adding them here
# makes the download an explicit, attributable step.
rustup component add rustfmt clippy

for target in "$@"; do
    rustup target add "$target"
done

echo "rustc: $(rustc --version)"
echo "cargo: $(cargo --version)"
