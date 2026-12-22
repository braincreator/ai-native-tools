#!/bin/sh
# Budget of the design (docs/superpowers/specs/2026-12-22-artboard-design.md,
# section 10): the cold start of `artboard lint` on the small fixture,
# against 20 ms.
#
# Runs the release binary `artboard lint` twenty times from this shell, each
# run timed as a whole process, and prints the median in milliseconds as the
# one line `cold_start_lint <median> ms`. The binary is the default-feature
# build (cargo build --release -p artboard) — the binary a CLI user gets.
# The design is the small fixture
# crates/artboard/tests/fixtures/designs/poster.toml, so the number includes
# reading it and loading the font it names.
#
# Run from the repository root: sh crates/artboard/benches/cold_start.sh
set -eu

cd "$(git rev-parse --show-toplevel)"
BIN=target/release/artboard
FIXTURE=crates/artboard/tests/fixtures/designs/poster.toml
if [ ! -x "$BIN" ]; then
    echo "no release binary at $BIN; run: cargo build --release -p artboard" >&2
    exit 1
fi

# the timing itself is python's stdlib stopwatch (perf_counter_ns around
# subprocess.run of the local binary the shell just built)
python3 -I - "$BIN" "$FIXTURE" <<'EOF'
import statistics, subprocess, sys, time

binary, fixture = sys.argv[1], sys.argv[2]
runs = 20
samples = []
for _ in range(runs):
    t0 = time.perf_counter_ns()
    subprocess.run([binary, "lint", fixture], check=True,
                   stdout=subprocess.DEVNULL)
    samples.append(time.perf_counter_ns() - t0)
print(f"cold_start_lint {statistics.median(samples) / 1e6:.1f} ms")
EOF
