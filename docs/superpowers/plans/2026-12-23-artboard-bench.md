# artboard stage 7 Implementation Plan: budgets and comparisons

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Measure the five budgets of the design's section 10, enforce them on every `cargo test --workspace` the way `reel`'s are enforced, and measure the analog comparisons of section 10's table that this machine can run without a browser: satori, raw SVG with resvg, and Typst (each skipped with a stated reason if not installable). The screenshot pipeline and the desktop-editor bridges are quoted from the design's landscape study, not measured here.

**Conventions followed (binding precedents, in the order they bind):**

- `crates/reel/benches/` — the bench pattern: in-process `[[bench]] harness = false` for what the design budgets inside one process, shell scripts timing whole-process runs of `target/release/<tool>` for the end-to-end and cold-start budgets, each printing one line `<metric> <median> <unit>`, median over stated runs, warm-up stated. No criterion, no new dependency.
- `crates/reel/tests/results_files.rs` — the enforcement: every committed file under `benches/results/artboard/` validates against `agent_contract::BenchmarkRun`; the newest file's tool row is compared against the budgets; a miss fails unless recorded in `KNOWN_MISSES` at the exact value the file states. Never moving a budget; committing a miss as a miss.
- `benches/results/reel/2026-12-23-apple-m4-max-low-load.json` — the results-file form: the `hardware` field carries the machine, the load-average readings before and after, and the method sentence; the `command` field carries the exact commands; the budget row is a pseudo-analog (`budget-design-section-10`) because the shared shape requires every analog to carry the tool's metrics.
- The honesty rules of the parent design (its section 9): same machine, same inputs, warm-up and repetition counts stated, each contender run the way its authors recommend, results the tool loses published beside the ones it wins, every README number traced to a committed results file.
- **The load rule of this task, stronger than `ship`'s:** the committed results file is produced only when the one-minute load average is below 8 before and after the runs (`uptime`, polled with 60 s sleeps, up to 45 minutes in total). Numbers taken under load go into the report only, marked untrusted, never into a committed file. If the machine never quiets, no low-load file is committed, the gate still ships, and the report says so.

**Spec:** `docs/superpowers/specs/2026-12-22-artboard-design.md` section 10 (budgets, comparison stage), section 9 (testing, determinism); `docs/superpowers/specs/2026-12-21-ai-native-rust-portfolio-design.md` section 9 (budgets and honest numbers); `2026-12-22-mcp-servers-design.md` section 2 (the sixth budget lives in `crates/artboard/tests/mcp.rs` already — reported, not re-tested).

## The five budgets and how each is measured

| Budget (design section 10) | Metric in the results file | Measured by | In-process or whole process |
|---|---|---|---|
| Cold start of `artboard lint` on the small fixture ≤ 20 ms | `cold_start_lint_ms` | `crates/artboard/benches/cold_start.sh` — 20 runs of `target/release/artboard lint poster.toml`, median | whole process |
| `artboard lint` on the 200-item design ≤ 150 ms | `lint_200_items_ms` | `crates/artboard/benches/lint_200.rs` — `commands::lint_command`, the exact function the CLI runs, over the committed fixture; warm-up 5, 50 timed runs, median | in process |
| `artboard svg` on the 200-item design ≤ 150 ms | `svg_200_items_ms` | `crates/artboard/benches/svg_200.rs` — same, `commands::export_svg` into a temporary directory | in process |
| `artboard png --scale 0.25` on the 200-item design, end to end ≤ 120 ms | `png_scaled_e2e_ms` | `crates/artboard/benches/png_e2e.sh` — 20 whole-process runs of `target/release/artboard png --scale 0.25`, median | whole process |
| `tools/list` JSON of the MCP server < 6,000 characters | `tools_list_chars` | already asserted by `crates/artboard/tests/mcp.rs` (4,099 at five tools); the results file records the number the test measures | test, reported |

The two in-process benches use the committed fixture, not a generated file: the budget names "the 200-item design", so every run measures the same committed bytes. The lint and svg benches share one bench file's helpers pattern but stay two benches, one per budget line, like reel's.

## The 200-item fixture

`crates/artboard/tests/fixtures/designs/cards-200.toml`, produced by `crates/artboard/tests/fixtures/designs/generate-cards-200.py` (committed beside it, the way brain-rt commits `benches/gen_edit_compare_corpus.py`). The design: a 10 × 10 wall of stat cards — 100 `column` containers (fill, radius, padding) each holding one text = 200 items exactly, `inspect`-countable, lints clean, on the 8 px grid, equal gaps so `spacing` is quiet, one palette, one font. Text-heavy on purpose: the design names text shaping as what dominates lint and svg alike. The script writes the file with a fixed byte count recorded in its docstring; a test in `results_files.rs` pins the item count through `artboard inspect`'s public JSON (via the CLI, so the count stays honest without re-implementing the layout).

## The known-miss and sweep machinery

`crates/artboard/tests/results_files.rs` follows reel's file: `BUDGETS`, `KNOWN_MISSES`, newest-file-wins, `every_results_file_validates`, `the_budgets_of_the_design_hold`. The `tools/list` budget is enforced in characters by its metric `tools_list_chars` with unit `chars` against 6,000 — the one non-millisecond budget, unit-checked like the rest.

If a budget misses at low load and the fix is the design's named one — the overlap check's sort by x and sweep instead of the quadratic scan (`crates/artboard-core/src/lint.rs`, `Checker::overlap`) — the fix is implemented with its own tests proving the same findings on every existing overlap fixture plus a sweep-order case; no rule weakens, `rules_version` stays (the findings are identical, only the algorithm changes). Otherwise the miss is committed in `KNOWN_MISSES` at the measured value and described in the README and the report. The rough under-load reading (untrusted, report-only) says the budgets hold with 10× headroom, so the sweep path is unlikely; it stays specified here because the gate is built either way.

## The comparisons (design section 10's table, the rows measurable here)

All analog work happens in a scratch directory outside the repository; only the inputs needed to reproduce the comparison are committed, under `benches/analogs/artboard/`. Each contender runs the way its authors recommend. Versions recorded at measurement time. One committed results file, `benches/results/artboard/<date>-apple-m4-max-low-load.json`, carries the analog rows beside the tool row, same metrics and units — the shared shape's rule.

| Comparison | What is measured | How |
|---|---|---|
| satori vs `artboard svg` | cold start of a Node process running satori vs whole-process `artboard svg` on the same poster; input size in characters for the same poster in JSX vs TOML vs SVG; determinism (render twice, compare bytes); whether anything is checked | `npm install satori` in a scratch directory; the JSX written to match `poster.toml`'s content; cold start = a script that requires satori, builds the poster, serializes the SVG, run 20 times, median. Satori needs a font buffer and a `fetch` shim — the machine's Node 22 has global `fetch`; the poster uses the same Inter.ttf bytes `artboard`'s fixture uses. `sharp`/`resvg` are not needed: satori's own output is the SVG |
| raw SVG with resvg vs `artboard png` | whether the hand-written SVG for the same poster renders; cold start of `resvg` CLI vs `artboard png` if the CLI is installed or installable with one `cargo install` into a temporary prefix; input size in characters of the hand-written SVG; determinism; whether anything is checked (nothing is) | `which resvg` first; if absent, `cargo install resvg --root <scratch prefix>` (one command, allowed); if that fails, skip with the reason stated. The hand-written SVG is committed |
| Typst | cold start + compile for a poster-like page | `which typst` first; if absent, try the one-command install; if neither, skip with the reason stated — the design allows the skip, the report says so |
| Screenshot pipeline, GIMP/Inkscape bridges | not measured here | quoted from the design's study (tokens per iteration 1,100–232,000; launch time; no determinism); the README says "quoted, not measured" |

The broken-input property (does the tool check anything?): one concrete poster with an overlap and a low-contrast caption — `artboard lint` reports both with numbers; satori, raw SVG and (if present) Typst render it silently. The broken input and the lint output are committed under `benches/analogs/artboard/` and referenced from the README.

The input-size property: characters (bytes) for the same poster in design TOML, in satori JSX, in hand-written SVG; token estimate stated with its method (characters ÷ 4, the usual BPE approximation, stated as an estimate in the file's `command`/README, never as a measurement).

## File map

| File | Change |
|---|---|
| `crates/artboard/tests/fixtures/designs/generate-cards-200.py` | new — the generator |
| `crates/artboard/tests/fixtures/designs/cards-200.toml` | new — the generated fixture |
| `crates/artboard/benches/lint_200.rs` | new — in-process lint bench |
| `crates/artboard/benches/svg_200.rs` | new — in-process svg bench |
| `crates/artboard/benches/cold_start.sh` | new — whole-process cold start |
| `crates/artboard/benches/png_e2e.sh` | new — whole-process png end to end |
| `crates/artboard/Cargo.toml` | two `[[bench]]` entries, `harness = false` |
| `crates/artboard/src/lib.rs` | `pub mod commands` already public — check; benches use `artboard::commands` |
| `crates/artboard/tests/results_files.rs` | new — the enforcement test |
| `benches/analogs/artboard/` | new — poster.mjs (satori JSX), poster.svg (hand-written), poster.typ (if Typst), poster-broken.toml + its lint output, REPRO.md (commands, versions, method) |
| `benches/results/artboard/<date>-apple-m4-max-low-load.json` | new — the results file, only if low load was achieved |
| `README.md` | the artboard section gains the measured-budget table and the comparison table with the results-file link |
| `crates/artboard/agent-card.md` | the budget line, matching what is enforced |

## Tasks

- [ ] **Task 1:** The plan file (this file).
- [ ] **Task 2:** The generator script and the fixture; `artboard lint` prints `ok` on it and `inspect` counts 200 items. Gate: both proven by command output recorded in the commit message.
- [ ] **Task 3:** The two in-process benches and the two shell benches; `Cargo.toml` bench entries. Gate: `cargo bench -p artboard --bench lint_200 --bench svg_200` and both shell scripts print their lines (numbers untrusted under load — report only).
- [ ] **Task 4:** `crates/artboard/tests/results_files.rs` with a committed placeholder-free design: the test fails with a clear message until the results file exists (the same way reel's does). Gate: `cargo test -p artboard --test results_files` — expected to fail until Task 6 commits the file; committed together with it or reordered so `cargo test --workspace` never sees the gap.
- [ ] **Task 5:** The analog comparisons in the scratch directory; commit `benches/analogs/artboard/` with the inputs and REPRO.md.
- [ ] **Task 6:** The low-load measurement window: poll `uptime` until the 1-minute load is below 8, run the whole suite once, poll again; if both readings are below 8, write the results file and commit it with the enforcement test. If the machine does not quiet within 45 minutes of polling, commit no file and report that.
- [ ] **Task 7:** README tables; agent-card budget line; the `tools/list` number quoted from the test.
- [ ] **Task 8:** All gates: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` (plain and with `--features artboard/mcp`), `cargo test --workspace`, `cargo deny check`, `sh scripts/wasm-check.sh`, `sh scripts/features.sh`. `REPORT.md` in the worktree root, not committed.
