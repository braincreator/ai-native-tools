#!/bin/sh
# Checks that the cores still build for the browser (reel's design, section
# 12.6): reel-core, layout-core — the shared value model reel-core and
# artboard build on — and artboard-core, whose design (section 7) puts it in the
# browser beside reel-core. Each gets one check with no features and one
# with every feature the crate has. The crates have no features today, so
# the two checks agree; `--all-features` stays right on its own when
# features appear.
#
# Prints one line per check and exits on the first failure.
set -eu

TARGET=wasm32-unknown-unknown

for CRATE in layout-core reel-core artboard-core; do
    echo "check    $CRATE for $TARGET (no features)"
    cargo check -p "$CRATE" --target "$TARGET" --no-default-features

    echo "check    $CRATE for $TARGET (--all-features)"
    cargo check -p "$CRATE" --target "$TARGET" --all-features
done
