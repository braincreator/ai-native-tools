# reel vs Remotion — Implementation Plan

**Goal:** Give `reel` the comparison its design's order of work names ("Benchmarks against Remotion and FFmpeg-based workflows", reel design section 10, item 8) — measured properties with a named analog in committed results files under `benches/results/reel/`, in the `agent-contract` `BenchmarkRun` shape, with a repeatable script that produces them. The portfolio's rule governs the choice of properties: a comparison that shows no difference is not a win, so every property below is chosen where a difference CAN show, and a loss is published next to a win.

**Spec:** `docs/superpowers/specs/2026-12-21-reel-design.md` — section 8 (budgets; untouched here), section 10 item 8 (this work). Parent `docs/superpowers/specs/2026-12-21-ai-native-rust-portfolio-design.md` — "Benchmarks and comparisons" (the honesty rules: same machine, same inputs, same settings; warm-up and repetition counts stated; each contender run the way its authors recommend; losses published; numbers trace to committed files) and section 9 (the video budgets this does not re-measure).

**Analog:** Remotion — the incumbent programmatic video renderer, installed at its current release into a scratch directory OUTSIDE the repository (default `/tmp/remotion-bench`), with the compositions written to match the content of `examples/reel/hello.toml` (2.5 s, one fading text line) and `examples/reel/title-sequence.toml` (7.5 s, two scenes, keyframed text and rule) as closely as Remotion allows. Exact versions of `remotion`, `@remotion/cli`, `react`, `react-dom`, `node` and the headless browser Remotion uses are recorded in the results file's `command` field.

## What is measured (the properties)

| # | Property | Why a difference can show |
|---|---|---|
| a | Full render end to end, cold and warm, of the same content in both tools; output size | reel rasterizes in-process and streams raw pixels to one FFmpeg process; Remotion bundles a webpack project, boots a headless browser, screenshots every frame and hands frames to its Rust compositor. Startup alone should separate them at 2.5 s of video. |
| b | Cold start to first frame: `reel frame --scale 0.25` vs Remotion `still`, whole process | An agent iterating on one frame pays this most. reel is a 5 ms process; Remotion must bundle and boot a browser per invocation. |
| c | Edit-then-re-render loop: change one scene's text, render again, N times | reel's segment cache re-encodes only the edited scene; Remotion has no cross-invocation cache. The gap should grow with scene count, not video length. |
| d | What an agent must produce for the same video: TOML vs TSX, characters and tokens | Declarative timeline vs component code. Counted by characters (exact) and tokens (real count if a local tokenizer is cheaply installable, else characters/4, stated as an estimate). |
| e | Determinism: render the same input twice, compare bytes | reel promises byte-identical video; Remotion documents deterministic rendering but the file must verify it, not assume it. |

## Honesty rules this plan commits to

- Same machine, same inputs, same settings per contender; each contender run the way its authors recommend — Remotion with default concurrency, default codec and default CRF, reel with its documented settings (`libx264 -preset veryfast -crf 18 -yuv420p`, per-scene segments). Encoder settings differ between the tools; both are recorded, and output size is reported as "what the tool's recommended settings produce", not as a claim about encoder quality.
- The machine is shared: `uptime` is recorded before and after every measurement family. If the 1-minute load average is above half the cores (8 of 16), every number from that family is marked untrusted in the results file, in the README and in the report — the measurement is still taken and committed, because an untrusted number with its load readings is more useful than no number.
- Warm-up and N are stated per family in the results file's `command` field. Cold is one run by definition (samples 1).
- Whatever the numbers are, they are committed. If reel loses a property, the file says so and the README table carries the loss.

## What is NOT measured (and said so)

- Encoding quality (no SSIM/VMAF study): sizes are recorded, quality is not claimed.
- Remotion's audio, video layers, React ecosystem, lottie/three.js — reel has none of these; the README states plainly what Remotion does that reel does not, rather than measuring a comparison reel cannot enter.
- Memory use; render farm / Lambda; 1080p 30 s budgets of the parent design (a separate committed benchmark, per the stage-4 plan).

## Decisions this plan makes where the design is silent

- **Four results files, not one.** `BenchmarkRun` requires every analog to carry exactly the tool's metric set, and the five families have different units and sample counts: one file per family (`render`, `still`, `edit-loop`, `tokens`; determinism rides with `render` as a `flag` metric). The newest-file budget gate in `crates/reel/tests/results_files.rs` is extended minimally: it picks, as the file it enforces, the newest file whose tool row actually carries the budget metrics — an analog-comparison file has no `raster_1080p_ms` row and must not be asked for one. This is stated in the test's comment.
- **Cold, defined.** reel: first render after the segment cache directory is emptied. Remotion: first render in a freshly installed project (webpack cache and browser cold). Neither includes `npm install` time; that is recorded as prose, not a metric, because reel's install analog is the cargo build the repository already gates on.
- **N.** Warm render: N = 5 per composition per tool, one untimed warm-up render before them, best and median both recorded. Stills: N = 5, one warm-up. Edit loop: N = 5 iterations, per-iteration median and best, total also recorded.
- **The edit loop edits one scene's text** of `title-sequence.toml` (two scenes) to a new string each iteration, so the untouched scene's segment stays valid — the exact scenario the cache is built for. Remotion gets the same edits and the same full-render command each iteration.
- **Tokens.** The Remotion side is what an agent must minimally produce: the root file that registers the compositions plus one component file per composition. If `gpt-tokenizer` (pure JS, no build step) installs into the scratch project, its counts are recorded as `*_tokens_real`; otherwise only `*_tokens_est` (characters/4) is recorded and called an estimate.
- **No CI, no cargo test network.** The script lives at `benches/reel-vs-remotion.sh`, does its own `npm install` into a temp directory at run time, and is wired into no gate. `cargo test --workspace` stays offline and reads only the committed JSON files.
- **Determinism metric.** `render_twice_byte_identical`, unit `flag`, value 1 when the two renders of one input compared equal byte for byte (`cmp`), 0 when not, samples 1 — the command field carries the hashes' verdict prose.

## Steps

1. Plan committed (this file).
2. Script `benches/reel-vs-remotion.sh`: installs Remotion into a fresh temp dir, writes the two compositions + root, clears reel's segment cache, runs the five families with load readings, prints one line per number, and writes the four `BenchmarkRun` JSON files into the directory it prints.
3. Run it; review numbers; commit the results files and the minimal test extension together.
4. README: the comparison table in the reel section, linked to the files, with the "what Remotion does that reel does not" line; budgets and existing files untouched.
5. Gates: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo deny check`, `sh scripts/wasm-check.sh`.

## Global constraints

- The scratch Remotion project is never inside the repository; nothing under `node_modules` or any rendered MP4 is committed; `REPORT.md` is not committed.
- Existing results files and the budgets are not changed; the showcase timeline is not edited in this task.
- Every number quoted in the README traces to a committed file.
