#!/bin/sh
# The check gate, one script so the GitHub and GitVerse workflows call the
# same commands from the same place (scripts/ci-parity.sh, which runs as
# part of this gate, holds the two workflow files to it).
#
# Runs: the workflow parity check, cargo fmt --all --check, cargo clippy
# --workspace --all-targets -- -D warnings, cargo test --workspace.
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
. "$here/ci-ensure-rust.sh"

echo "parity  the two CI workflow files stay in sync"
sh "$here/ci-parity.sh"

echo "fmt     cargo fmt --all --check"
cargo fmt --all --check

echo "clippy  cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

echo "test    cargo test --workspace"
cargo test --workspace
