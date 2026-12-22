#!/bin/sh
# ci-parity.sh — holds the two CI workflow files to one step list:
# .github/workflows/ci.yml (GitHub Actions) and .gitverse/workflows/ci.yml
# (GitVerse). The platforms differ only in their Setup steps (toolchain,
# cache, FFmpeg), so every non-Setup step must carry the same `run:`/`uses:`
# value in both files, job for job, in the same order — except the
# supply-chain job, whose two implementations are declared below.
#
# Runs as part of scripts/ci-check.sh, so the check itself is enforced on
# both platforms. Needs nothing but sh, awk and diff.
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$here/.." && pwd)

GITHUB_FILE="$root/.github/workflows/ci.yml"
GITVERSE_FILE="$root/.gitverse/workflows/ci.yml"

# The one declared difference: GitHub uses the EmbarkStudios action; the
# GitVerse runner installs a pinned cargo-deny and checks the same policy
# (scripts/ci-deny.sh). The expectations cover the whole supply-chain job,
# checkout included.
EXPECTED_GITHUB_SUPPLY_CHAIN='uses actions/checkout@v4
uses EmbarkStudios/cargo-deny-action@v2'
EXPECTED_GITVERSE_SUPPLY_CHAIN='uses actions/checkout@v4
run sh scripts/ci-deny.sh'

for file in "$GITHUB_FILE" "$GITVERSE_FILE"; do
    if [ ! -f "$file" ]; then
        echo "ci-parity: missing workflow file: $file" >&2
        exit 1
    fi
done

# Extracts, from one workflow file, the job ids in order and each job's
# non-Setup steps as `run <command>` / `uses <action>` lines. Setup steps
# (name starting with "Setup") are platform-specific by design and skipped.
# The supply-chain job body is emitted after a marker so the shell side can
# check it against the declared values. A multi-line `run:` in a non-Setup
# step is recorded as `run <multiline>` — the shared commands are meant to
# be single-line script calls, and a mismatch here is exactly the drift
# this check exists to catch.
extract() {
    # extract [full|skip]: "skip" omits the supply-chain job, whose body is
    # compared against the declared expectations instead of the diff.
    awk -v scmode="${1:-full}" '
        /^jobs:$/ { inj = 1; job = ""; skip = 0; next }
        inj && /^  [A-Za-z0-9_-]+:$/ {
            id = $0; sub(/^ +/, "", id); sub(/:$/, "", id)
            job = id
            joborder[++njobs] = id
            order = order " " id
            if (id == "supply-chain") sc[id] = ""
            else body[id] = ""
            skip = 0
            next
        }
        inj && /^      - / {
            rest = $0; sub(/^      - ?/, "", rest)
            skip = 0
            if (rest ~ /^name: *Setup/) skip = 1
            if (!skip && rest ~ /^uses: */) {
                v = rest; sub(/^uses: */, "", v); gsub(/"/, "", v)
                if (job == "supply-chain") sc[job] = sc[job] "uses " v "\n"
                else if (job != "") body[job] = body[job] "uses " v "\n"
            }
            if (!skip && rest ~ /^run: */) {
                v = rest; sub(/^run: */, "", v)
                if (v == "") v = "<multiline>"
                if (job == "supply-chain") sc[job] = sc[job] "run " v "\n"
                else if (job != "") body[job] = body[job] "run " v "\n"
            }
            next
        }
        inj && /^        [A-Za-z_-]+:/ {
            field = $0; sub(/^        /, "", field); sub(/:.*/, "", field)
            if (field != "uses" && field != "run") next
            val = $0; sub(/^        [A-Za-z_-]+: */, "", val)
            if (skip) next
            if (field == "uses") {
                gsub(/"/, "", val)
                if (job == "supply-chain") sc[job] = sc[job] "uses " val "\n"
                else if (job != "") body[job] = body[job] "uses " val "\n"
            } else {
                if (val == "|" || val == "") val = "<multiline>"
                if (job == "supply-chain") sc[job] = sc[job] "run " val "\n"
                else if (job != "") body[job] = body[job] "run " val "\n"
            }
            next
        }
        END {
            print "jobs:" order
            for (k = 1; k <= njobs; k++) {
                id = joborder[k]
                if (id == "supply-chain" && scmode == "skip") continue
                print "job " id
                if (id == "supply-chain") printf "%s", sc[id]
                else printf "%s", body[id]
            }
        }
    ' "${2:?extract <full|skip> <file>}"
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

extract skip "$GITHUB_FILE" >"$tmp/github.txt"
extract skip "$GITVERSE_FILE" >"$tmp/gitverse.txt"
extract full "$GITHUB_FILE" >"$tmp/github-full.txt"
extract full "$GITVERSE_FILE" >"$tmp/gitverse-full.txt"

if ! diff -u "$tmp/github.txt" "$tmp/gitverse.txt" >"$tmp/diff.txt"; then
    echo "ci-parity: the workflow files drifted apart (non-Setup steps must match):" >&2
    cat "$tmp/diff.txt" >&2
    exit 1
fi

github_sc=$(awk '/^job supply-chain$/{f=1;next} /^job /{f=0} f' "$tmp/github-full.txt")
gitverse_sc=$(awk '/^job supply-chain$/{f=1;next} /^job /{f=0} f' "$tmp/gitverse-full.txt")

if [ "$github_sc" != "$EXPECTED_GITHUB_SUPPLY_CHAIN" ]; then
    echo "ci-parity: unexpected GitHub supply-chain step: '$github_sc'" >&2
    exit 1
fi
if [ "$gitverse_sc" != "$EXPECTED_GITVERSE_SUPPLY_CHAIN" ]; then
    echo "ci-parity: unexpected GitVerse supply-chain step: '$gitverse_sc'" >&2
    exit 1
fi

# Every script a workflow calls must exist and be executable.
for rel in $(grep -h -o 'scripts/[A-Za-z0-9._/-]*\.sh' "$tmp/github-full.txt" "$tmp/gitverse-full.txt" | sort -u); do
    if [ ! -x "$root/$rel" ]; then
        echo "ci-parity: workflow references a missing or non-executable script: $root/$rel" >&2
        exit 1
    fi
done

echo "ci-parity: GitHub and GitVerse workflows are in sync ($(grep -c '^job ' "$tmp/gitverse-full.txt") jobs)"
