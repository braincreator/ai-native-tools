#!/bin/sh
# The end-to-end time of producing the same poster, per contender, and the
# determinism check (two runs, byte-compared) — the measurement behind the
# comparison files under benches/results/artboard/.
#
# One contender per call, each run the way its authors recommend:
#   poster-e2e.sh artboard  target/release/artboard svg  on the design TOML,
#                           one SVG file out
#   poster-e2e.sh satori    node (NODE_PATH at the scratch project's
#                           node_modules) running poster.cjs — a fresh
#                           process each run, so the time is the cold cost
#                           of a Node process doing the whole job
#   poster-e2e.sh resvg     the resvg CLI rendering the hand-written SVG
#                           to PNG (the output path is positional)
#   poster-e2e.sh typst     the typst CLI compiling the Typst poster to SVG
#
# Prints two lines: `<contender>_poster_e2e <median> ms` and
# `deterministic <yes|no>`. Twenty runs, median; the two determinism runs
# come first and are not part of the median. Outputs go to a temporary
# directory and are removed; nothing in the repository is written.
#
# Run from the repository root, the release binary built:
#   sh benches/analogs/artboard/poster-e2e.sh artboard
#   SATORI_NODE_MODULES=/tmp/artboard-analogs/satori/node_modules \
#     sh benches/analogs/artboard/poster-e2e.sh satori
#   RESVG=/tmp/artboard-analogs/resvg-prefix/bin/resvg \
#     sh benches/analogs/artboard/poster-e2e.sh resvg
#   sh benches/analogs/artboard/poster-e2e.sh typst
set -eu

cd "$(git rev-parse --show-toplevel)"
CONTENDER="$1"
RUNS=20

DIR="$(mktemp -d "${TMPDIR:-/tmp}/artboard-analog-e2e.XXXXXX")"
trap 'rm -rf "$DIR"' EXIT INT TERM

# The command for one run: "$@" the command, its last argument the output
# path. The output is rebuilt each run, overwriting the previous one, so
# every run is the same work. EXT is what the contender's output must be
# named: typst infers the format from the extension; the others do not
# care, so they get one too.
case "$CONTENDER" in
    artboard)
        [ -x target/release/artboard ] || {
            echo "no release binary at target/release/artboard; run: cargo build --release -p artboard" >&2
            exit 1
        }
        EXT=svg
        set -- target/release/artboard svg \
            crates/artboard/tests/fixtures/designs/poster.toml \
            --frame poster --force --out
        ;;
    artboard-png)
        # The resvg comparison's tool side: the same poster as a PNG at the
        # canvas size, which is what resvg produces from the hand SVG.
        [ -x target/release/artboard ] || {
            echo "no release binary at target/release/artboard; run: cargo build --release -p artboard" >&2
            exit 1
        }
        EXT=png
        set -- target/release/artboard png \
            crates/artboard/tests/fixtures/designs/poster.toml --force --out
        ;;
    satori)
        NODE_MODULES="${SATORI_NODE_MODULES:?set SATORI_NODE_MODULES to the scratch node_modules directory of the npm install satori project}"
        EXT=svg
        set -- env NODE_PATH="$NODE_MODULES" node \
            benches/analogs/artboard/poster.cjs
        ;;
    resvg)
        RESVG_BIN="${RESVG:?set RESVG to the resvg binary, built by cargo install resvg --root <prefix>}"
        EXT=png
        set -- "$RESVG_BIN" --quiet benches/analogs/artboard/poster.svg
        ;;
    typst)
        EXT=svg
        set -- typst compile \
            --font-path crates/artboard/tests/fixtures/fonts \
            benches/analogs/artboard/poster.typ
        ;;
    *)
        echo "usage: $0 artboard|artboard-png|satori|resvg|typst" >&2
        exit 2
        ;;
esac

# Determinism: two runs, byte-compared, quiet.
"$@" "$DIR/det-a.$EXT" >/dev/null 2>&1
"$@" "$DIR/det-b.$EXT" >/dev/null 2>&1
if cmp -s "$DIR/det-a.$EXT" "$DIR/det-b.$EXT"; then
    DETERMINISTIC=yes
else
    DETERMINISTIC=no
fi

# The timed runs. python's stdlib stopwatch, as in every bench here.
python3 -I - "$RUNS" "$DIR/timed.$EXT" "$CONTENDER" "$@" <<'EOF'
import statistics, subprocess, sys, time

runs, out, contender = int(sys.argv[1]), sys.argv[2], sys.argv[3]
command = sys.argv[4:]
samples = []
for _ in range(runs):
    t0 = time.perf_counter_ns()
    subprocess.run([*command, out], check=True, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL)
    samples.append(time.perf_counter_ns() - t0)
print(f"{contender}_poster_e2e {statistics.median(samples) / 1e6:.1f} ms")
EOF

echo "deterministic $DETERMINISTIC"
