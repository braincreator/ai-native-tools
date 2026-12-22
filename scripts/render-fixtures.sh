#!/bin/sh
# The byte-identity recipe of the layout-core extraction: render every
# fixture timeline of crates/reel with ONE reel binary into ONE directory,
# so two builds (the commit before a change and the commit after) can be
# compared file for file. Run from a checkout's root; usage:
#
#   sh scripts/render-fixtures.sh <out-dir> <path-to-reel-binary>
#
# For every crates/reel/tests/fixtures/timelines/*.toml it renders
# `frame --at 0.5`; the basic timeline is rendered again at the golden
# times 0.5, 1.5 and 4.0 and at the README's 1.0, and once as a contact
# sheet at a quarter scale. Beside each PNG the command's exit code, stdout
# and stderr are written. The full recipe, including the comparison and the
# two commits it compares, is in crates/layout-core/README.md.
set -eu

OUT="$1"
REEL="$2"

mkdir -p "$OUT"

frame() {
    out="$1"
    shift
    set +e
    "$REEL" "$@" >"$out.stdout" 2>"$out.stderr"
    echo $? >"$out.exit"
    set -e
}

for timeline in crates/reel/tests/fixtures/timelines/*.toml; do
    name="$(basename "$timeline" .toml)"
    frame "$OUT/$name" frame "$timeline" --at 0.5 --out "$OUT/$name.png"
done

BASIC=crates/reel/tests/fixtures/timelines/basic.toml
for t in 0.5 1.5 4.0 1.0; do
    frame "$OUT/basic-at-$t" frame "$BASIC" --at "$t" --out "$OUT/basic-at-$t.png"
done

frame "$OUT/basic-sheet" contact-sheet "$BASIC" --per-scene 2 --scale 0.25 \
    --force --out "$OUT/basic-sheet.png"

echo "renders, exit codes and stderr are in $OUT"
