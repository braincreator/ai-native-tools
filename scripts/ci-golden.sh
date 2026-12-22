#!/bin/sh
# Renders this platform's golden frames for one crate and runs its golden
# test in update mode, so a platform whose references are not committed
# produces them as an artifact for committing (see the comments in
# .github/workflows/ci.yml). Without REEL/ARTBOARD_UPDATE_GOLDEN the golden
# tests only compare, which is what a local run usually wants.
#
# Usage: sh scripts/ci-golden.sh reel|artboard
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
. "$here/ci-ensure-rust.sh"

case "${1:-}" in
    reel)
        export REEL_UPDATE_GOLDEN=1
        cargo test -p reel --test golden
        ;;
    artboard)
        export ARTBOARD_UPDATE_GOLDEN=1
        cargo test -p artboard --test golden
        ;;
    *)
        echo "usage: sh scripts/ci-golden.sh reel|artboard" >&2
        exit 2
        ;;
esac
