#!/bin/sh
# The ripgrep floor (design section 9): raw search speed, honestly
# labelled. The two commands do different work, and the README and the
# results file say so:
#   brain-rt — `brain-rt build <root>` (parse the code files, build the
#     graph) was run once beforehand; the timed command is
#     `brain-rt search <graph.json> <symbol>`: read and parse the graph,
#     build the trigram index, answer one query (BFS depth 2, limit 10) —
#     the whole pipeline, whole-process, cold cache every run;
#   ripgrep — `rg -c <symbol> <root> -g <code glob>` counts raw matches
#     over the same files with its own defaults; no graph, no index.
#
# The file sets are equal: rg is restricted by the extension list the
# graph builder covers (the EXTS of crates/brain-rt/src/warpbuild.rs),
# so the committed multi-megabyte JSON fixtures — which the graph does
# not include — are not scanned on either side.
#
# The graph is built from this repository's own sources (crates/). Then,
# ten runs each, the whole-process wall time is measured and both medians
# are printed, one line per property:
#   rg_source_search <median> ms
#   brainrt_source_search <median> ms
#
# Run from the repository root (the release binary must exist):
#   sh crates/brain-rt/benches/search_floor.sh [symbol] [root]
set -eu

cd "$(git rev-parse --show-toplevel)"
SYMBOL="${1:-apply_program}"
ROOT="${2:-crates}"
BIN=target/release/brain-rt
if [ ! -x "$BIN" ]; then
    echo "no release binary at $BIN; run: cargo build --release -p brain-rt" >&2
    exit 1
fi
command -v rg >/dev/null || { echo "ripgrep is not installed" >&2; exit 1; }
rg --version | head -1 >&2

# the extension list of warpbuild's EXTS, as one ripgrep glob; keep in
# sync with crates/brain-rt/src/warpbuild.rs
CODE_GLOB='*.{py,js,ts,tsx,jsx,rs,go,java,kt,c,h,cpp,hpp,cs,rb,php,sh,md}'

GRAPH=$(mktemp /tmp/brain-rt-search-floor.XXXXXX.json)
trap 'rm -f "$GRAPH"' EXIT

"$BIN" build "$ROOT" > "$GRAPH"

# whole-process wall time, median of ten runs per side (python's stdlib
# stopwatch around the two local commands this script prepared)
python3 -I - "$GRAPH" "$SYMBOL" "$ROOT" "$BIN" "$CODE_GLOB" <<'EOF'
import json, statistics, subprocess, sys, time

graph_path, symbol, root, binary, code_glob = sys.argv[1:6]
graph = json.load(open(graph_path))
print(f"graph: {len(graph.get('nodes', []))} nodes, "
      f"{len(graph.get('links', []))} links", file=sys.stderr)

runs = 10


def median(command):
    samples = []
    for _ in range(runs):
        t0 = time.perf_counter_ns()
        subprocess.run(command, check=True, stdout=subprocess.DEVNULL)
        samples.append(time.perf_counter_ns() - t0)
    return statistics.median(samples) / 1e6


rg_ms = median(["rg", "-c", symbol, root, "-g", code_glob])
print(f"rg_source_search {rg_ms:.1f} ms")
brainrt_ms = median([binary, "search", graph_path, symbol])
print(f"brainrt_source_search {brainrt_ms:.1f} ms")
EOF
