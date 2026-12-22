#!/bin/sh
# Budget of the design (docs/superpowers/specs/2026-12-22-artboard-design.md,
# section 10): `artboard png --scale 0.25` on the 200-item design, end to
# end, against 120 ms including process start.
#
# Runs the release binary `artboard png --scale 0.25` twenty times from this
# shell, each run timed as a whole process — start, design read, font
# system build, layout, raster at a quarter of 2144x952, PNG encode and
# write — and prints the median in milliseconds as the one line
# `png_scaled_e2e <median> ms`. The binary is the default-feature build
# (cargo build --release -p artboard). The design is the committed 200-item
# fixture crates/artboard/tests/fixtures/designs/cards-200.toml, and every
# run overwrites one temporary output that this script removes afterwards.
#
# Run from the repository root: sh crates/artboard/benches/png_e2e.sh
set -eu

cd "$(git rev-parse --show-toplevel)"
BIN=target/release/artboard
FIXTURE=crates/artboard/tests/fixtures/designs/cards-200.toml
if [ ! -x "$BIN" ]; then
    echo "no release binary at $BIN; run: cargo build --release -p artboard" >&2
    exit 1
fi

OUT="${TMPDIR:-/tmp}/artboard-bench-png-$$.png"
trap 'rm -f "$OUT"' EXIT INT TERM

# the timing itself is python's stdlib stopwatch (perf_counter_ns around
# subprocess.run of the local binary the shell just built)
python3 -I - "$BIN" "$FIXTURE" "$OUT" <<'EOF'
import statistics, subprocess, sys, time

binary, fixture, out = sys.argv[1], sys.argv[2], sys.argv[3]
runs = 20
samples = []
for _ in range(runs):
    t0 = time.perf_counter_ns()
    subprocess.run([binary, "png", fixture, "--scale", "0.25",
                    "--out", out, "--force"],
                   check=True, stdout=subprocess.DEVNULL)
    samples.append(time.perf_counter_ns() - t0)
print(f"png_scaled_e2e {statistics.median(samples) / 1e6:.1f} ms")
EOF
