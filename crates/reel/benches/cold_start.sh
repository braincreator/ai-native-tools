#!/bin/sh
# Budget of the design (docs/superpowers/specs/2026-12-21-reel-design.md,
# section 8): the cold start of `reel validate`, against 20 ms.
#
# Runs the release binary `reel validate` twenty times from this shell, each
# run timed as a whole process, and prints the median in milliseconds as the
# one line `cold_start_validate <median> ms`. The binary is the
# default-feature build (cargo build --release -p reel) — the binary a CLI
# user gets. The timeline is the two-scene fixture
# crates/reel/tests/fixtures/timelines/basic.toml, so the number includes
# reading it and checking the fonts and images it names.
#
# Run from the repository root: sh crates/reel/benches/cold_start.sh
set -eu

cd "$(git rev-parse --show-toplevel)"
BIN=target/release/reel
FIXTURE=crates/reel/tests/fixtures/timelines/basic.toml
if [ ! -x "$BIN" ]; then
    echo "no release binary at $BIN; run: cargo build --release -p reel" >&2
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
    subprocess.run([binary, "validate", fixture], check=True,
                   stdout=subprocess.DEVNULL)
    samples.append(time.perf_counter_ns() - t0)
print(f"cold_start_validate {statistics.median(samples) / 1e6:.1f} ms")
EOF
