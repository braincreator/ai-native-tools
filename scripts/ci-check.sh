#!/bin/sh
# The check gate, one script so the CI workflows call the same commands from
# the same place.
#
# Runs: cargo fmt --all --check, cargo clippy --workspace --all-targets --
# -D warnings, cargo test --workspace.
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
. "$here/ci-ensure-rust.sh"

echo "fmt     cargo fmt --all --check"
cargo fmt --all --check

echo "clippy  cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

echo "test    cargo test --workspace"
cargo test --workspace
