#!/bin/sh
# Budget of the design (docs/superpowers/specs/2026-12-21-reel-design.md,
# section 8): `frame --scale 0.25` end to end, against 80 ms including
# process start.
#
# Runs the release binary `reel frame --scale 0.25` twenty times from this
# shell, each run timed as a whole process — start, timeline read, font
# system build, image decode, plan, raster at a quarter of 1080p, PNG encode
# and write — and prints the median in milliseconds as the one line
# `frame_scaled_e2e <median> ms`. The binary is the default-feature build
# (cargo build --release -p reel). The timeline is the two-scene fixture
# crates/reel/tests/fixtures/timelines/basic.toml, and every run overwrites
# one temporary output that this script removes afterwards.
#
# Run from the repository root: sh crates/reel/benches/frame_e2e.sh
set -eu

cd "$(git rev-parse --show-toplevel)"
BIN=target/release/reel
FIXTURE=crates/reel/tests/fixtures/timelines/basic.toml
if [ ! -x "$BIN" ]; then
    echo "no release binary at $BIN; run: cargo build --release -p reel" >&2
    exit 1
fi

OUT="${TMPDIR:-/tmp}/reel-bench-frame-$$.png"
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
    subprocess.run([binary, "frame", fixture, "--at", "1.0", "--scale",
                    "0.25", "--out", out, "--force"],
                   check=True, stdout=subprocess.DEVNULL)
    samples.append(time.perf_counter_ns() - t0)
print(f"frame_scaled_e2e {statistics.median(samples) / 1e6:.1f} ms")
EOF
