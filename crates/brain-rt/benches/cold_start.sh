#!/bin/sh
# Budget of design section 9, property 4: the cold start of the binary.
#
# Runs the release binary `brain-rt --version` twenty times from this
# shell, each run timed as a whole process, and prints the median in
# milliseconds as the one line `cold_start <median> ms`. The binary is
# the default-feature build (cargo build --release -p brain-rt) — the
# binary a user who only applies edits gets.
#
# Run from the repository root: sh crates/brain-rt/benches/cold_start.sh
set -eu

cd "$(git rev-parse --show-toplevel)"
BIN=target/release/brain-rt
if [ ! -x "$BIN" ]; then
    echo "no release binary at $BIN; run: cargo build --release -p brain-rt" >&2
    exit 1
fi

# the timing itself is python's stdlib stopwatch (perf_counter_ns around
# subprocess.run of the local binary the shell just built)
python3 -I - "$BIN" <<'EOF'
import statistics, subprocess, sys, time

binary = sys.argv[1]
runs = 20
samples = []
for _ in range(runs):
    t0 = time.perf_counter_ns()
    subprocess.run([binary, "--version"], check=True,
                   stdout=subprocess.DEVNULL)
    samples.append(time.perf_counter_ns() - t0)
print(f"cold_start {statistics.median(samples) / 1e6:.1f} ms")
EOF
