#!/bin/sh
# The supply-chain gate: cargo deny check against the policy in deny.toml.
#
# GitHub runs EmbarkStudios/cargo-deny-action@v2 here instead; this script
# is the GitVerse twin (scripts/ci-parity.sh records that one difference).
# The runner image's preinstalled tools are not documented, so a pinned
# cargo-deny is installed when it is missing — into ~/.cargo/bin, which the
# workflow cache covers.
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
. "$here/ci-ensure-rust.sh"

# Pinned: crates.io latest at the time of writing (2026-12), matching the
# version the gate is validated against locally.
CARGO_DENY_VERSION=0.22.3

if ! command -v cargo-deny >/dev/null 2>&1; then
    echo "installing cargo-deny $CARGO_DENY_VERSION (pinned)"
    cargo install --locked --version "$CARGO_DENY_VERSION" cargo-deny
fi

cargo deny check
