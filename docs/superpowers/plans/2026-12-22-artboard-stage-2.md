# artboard stage 2 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build `artboard`, the 2D/vector design kernel: the design file (TOML) and its parsing with located errors, the resolved model, the layout solver (absolute boxes, anchors, `row`/`column` auto-layout, groups, free and bound connectors, text shaping through `layout-core`), the checker with all nine rules of `rules_version 1`, the SVG emitter and the PNG raster, and the CLI commands `lint`, `inspect`, `svg`, `png`, `schema` and `--agent-card`. The design's example file is the first committed fixture and `artboard lint` prints `ok` on it.

**Where this stage sits in the design's order of work (section 12), and the two deliberate differences.** The design splits this work into its stages 2 and 3: stage 2 is "Parse, resolve, validate, layout … commands `inspect`, `svg`, `png`; goldens for SVG and PNG; parser fuzzing. A working exporter", stage 3 is "The checker". This stage does both. Two differences from the task list are resolved in the design's favor, as the delegation requires:

1. **`svg` and `png` export are in this stage.** The task list defers them "unless the design puts them here"; the design's section 12, stage 2 puts them here explicitly ("commands `inspect`, `svg`, `png`; goldens for SVG and PNG"). They are built.
2. **Two crates, not one.** The design's section 7 fixes the split: "`crates/artboard-core` holds parse, resolve, validate, layout, lint, emit, raster, and builds for `wasm32-unknown-unknown` as `reel-core` does. `crates/artboard` is the CLI". The task list names one crate; the architecture section wins. `crates/artboard-core` does no input or output and builds for the browser; `crates/artboard` holds the CLI, `commands.rs` (the shared command layer, MCP-ready), the agent card, and every file read or write.

What stays out, exactly as the design's section 12 orders it: `grid` and `distribute = "evenly"` (stage 4), the MCP server (stage 5), the grammar file (stage 6), benchmarks (stage 7). A file that writes `type = "grid"` today gets the honest `INPUT_TYPE` of an unknown item type.

**Architecture:** The pipeline of design section 7 runs in one process: `artboard.toml ─▶ parse ─▶ resolve ─▶ validate ─▶ layout ─┬─▶ lint ─▶ report`, with `emit` and `raster` reading the same layout tree. `artboard-core` has no I/O: `parse` takes `&str` (the located-error helpers are `agent-contract`'s, behind its `toml` feature, as stage 1 put them there for exactly this); `resolve` substitutes `[vars]`, looks up `[palette]` names and records each item's source line so every later error is located without a second search; `validate` applies the whole-document rules; `layout` takes a `&mut TextSystem` (fonts arrive as bytes, closed database, `layout-core`) and an `ImageSizes` lookup (sizes arrive as values) and produces the absolute boxes per frame — the one geometry the checker and both emitters read. The CLI reads the design file, the fonts and the images, and writes nothing but what a command returns. Errors follow `agent-contract`: one JSON envelope with `--json`, text otherwise, exit code by class, every error carrying `code`, `message`, `location`, `hint`.

**Tech Stack:** Nothing new. `serde` 1.0.230, `schemars` 1.2.3, `toml` 1.2.3, `cosmic-text` 0.19.0 (through `layout-core`), `tiny-skia` 0.12.0, `png` 0.18.1, `image` 0.25.9 (headers and decode, as `reel-core`), `proptest` 1.12.0 — all in the workspace dependency table and `Cargo.lock` already. The SVG emitter is hand-written, no crate, per section 11.

**Spec:** `docs/superpowers/specs/2026-12-22-artboard-design.md`, sections 3 (the file), 4 (commands), 5 (errors), 6 (the checker), 7 (architecture), 9 (testing), 10 (budgets), 12 (stages 2 and 3). Conventions: `crates/reel` (CLI through `agent-contract`'s `cli::run`, envelope, `commands.rs`), `crates/reel-core` (stage split, located errors, raster).

## Global Constraints

- `artboard-core` performs no file, network, environment or process input or output. Text, font bytes and image sizes arrive as values; the binary and `commands.rs` read and write.
- One file in, one answer out; all errors in one pass; all findings in one pass, in the stated order. Nothing is laid out, checked or exported from a file that has `INPUT_` errors.
- The checked picture is the drawn picture: the rules and both emitters read the one layout tree.
- Determinism within a build: golden SVG and PNG committed per platform, compared byte by byte; a missing directory skips with a notice that names the directory and the command.
- Public items carry short English doc comments. `license.workspace = true`, no `publish = false`, `rust-version` at the workspace 1.85 (nothing in this stage needs more; the design's 1.88 arrives with the MCP server in stage 5, as `reel` did).
- Budgets of section 10 are declared in the crate docs and the agent card before anything is measured; no results file is written here (a separate task measures on a quiet machine).
- Gates at the end: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo deny check`, `sh scripts/wasm-check.sh`, and `artboard lint` on the design's example fixture prints `ok`.
- No new git remotes, no push, no results files.

## The readings (where the design admits two)

Each rule boundary below is one stated reading, named in the rule's tests and listed in the stage report.

1. **`overlap`** fires when two drawn boxes' intersection area is **greater than 0.01 px²**; areas at or below the tolerance are float noise, and edges that touch (zero area) never overlap. The boundary is pinned with exact dyadic boxes (0.0078125 px² does not fire; 0.015625 px² fires) so no test rests on unrepresentable decimals.
2. **`canvas_overflow`** fires when a box exceeds the frame edge on a side by **more than 0.01 px** — the same noise tolerance the design fixes for overlap, applied per axis; a box that ends exactly at the edge does not fire.
3. **`text_overflow`** checks only a text that declares `h`; it fires when the shaped height exceeds `h` **by more than 0.01 px**; needing exactly `h` fits.
4. **`contrast`** treats text as large at **size ≥ 24 px**, or when the text's primary font face declares **weight ≥ 700** (CSS bold) at size ≥ 18.66 px; it fires when the ratio is **strictly below** the threshold (exactly at it passes); the foreground is the text colour composited over the effective background by its own alpha; a background that is not fully opaque after compositing, or an image behind the text, is not checked — the report's notes carry the image gap.
5. **`spacing`** reads siblings = the children of one parent (the frame root, a `row`/`column`, or a `group`); "aligned" means both `x` and `w` (or both `y` and `h`) equal within 0.01 px; it fires when two consecutive gaps differ by **more than 1.0 px**; exactly 1 px apart does not fire; two siblings (one gap) have nothing to compare.
6. **`off_grid`** checks the resolved absolute `x` and `y` of items that declare them as **pixel values** (percent-written values are exempt even after resolving), plus a free connector's `x1`/`y1`/`x2`/`y2`; a value within 0.01 px of a multiple of the step is on the grid.
7. **`radius`** compares **sibling `rect` items** only (a `row`/`column`'s own `radius` is not part of the comparison); radii within 0.01 px count as equal.
8. **`connector_crosses`** fires when the route keeps **more than 0.01 px** of its length inside a box it does not connect; the two connected items and their descendants are exempt; touching an edge or a corner (zero length inside) does not fire.
9. **A text's box** is `w` wide when it declares `w` (the wrap width), else its shaped width; `h` tall when it declares `h`, else its shaped height. This is the box every rule and both emitters see.
10. **The elbow route** runs along the axis of the larger delta first; when the deltas are equal in magnitude it runs horizontally first.
11. **The arrowhead** is fixed geometry the design leaves open: 8 px long, 6 px wide, on the route direction at the trimmed endpoint.
12. **Item labels** name an item by its `id`, or, without one, by its type and its depth-first position in file order within the frame (1-based, `text 3`), the numbering `reel` uses.
13. **Bound connector trimming** walks the route polyline: the drawn part starts where it leaves the `from` box (+ `gap`) and ends where it enters the `to` box (+ `gap`), each measured along the arc, so an elbow whose second leg turns inside the target box trims on the first. When the run between the two edges is shorter than twice the gap, no arc keeps both gaps, and the route falls back to edge to edge — a function of the boxes alone, which the connector property test pins.

## File map (additions and changes)

| File | Responsibility |
|---|---|
| `crates/artboard-core/` (new crate) | The whole core: no input or output, wasm32-clean |
| `crates/artboard-core/src/raw.rs` | The design file exactly as written (`deny_unknown_fields`, `JsonSchema`) |
| `crates/artboard-core/src/resolve.rs` | Vars, palette, colors, font names, ids, `allow`; every item's source line recorded |
| `crates/artboard-core/src/validate.rs` | The whole-document rules (`INPUT_OUTPUT`, geometry, refs, layout shapes) |
| `crates/artboard-core/src/layout.rs` | Absolute boxes per frame: anchors, auto-layout, groups, connectors, shaped text |
| `crates/artboard-core/src/lint.rs` | The nine rules, `allow`/`reason`, the report of section 6.5 |
| `crates/artboard-core/src/svg.rs` | The hand-written SVG emitter, fixed precision |
| `crates/artboard-core/src/raster.rs` | The PNG preview through tiny-skia and the shared `TextSystem` |
| `crates/artboard-core/src/schema.rs` | Schemas of the file and of every command's result |
| `crates/artboard-core/src/error.rs` | Re-exports `agent-contract`'s located-error helpers |
| `crates/artboard/tests/fixtures/fonts/` (new) | This crate's own fixture fonts, licences and `SHA256SUMS` |
| `crates/artboard/tests/fixtures/designs/poster.toml` | The design's example file, the first committed fixture |
| `crates/artboard/tests/fixtures/designs/*.toml` | One fixture per rule that fires it, each with its clean twin |
| `crates/artboard/tests/fixtures/images/` (new) | The image fixtures the design fixtures name |
| `crates/artboard/tests/{rules,parser,cli,conformance,golden,determinism}.rs` | The test gates of section 9 |
| `crates/artboard/src/{main,commands,agent_card}.rs`, `agent-card.md` | The CLI, the shared command layer, the card |
| `crates/layout-core/src/text.rs` | Two accessors `artboard`'s checker needs: `family_name`, `face_weight` |
| `crates/artboard-core/tests/fuzz.rs` | Parser fuzzing: arbitrary bytes never panic |
| `scripts/wasm-check.sh` | `artboard-core` beside `reel-core` and `layout-core` |
| `README.md`, `.github/workflows/ci.yml`, root `Cargo.toml` | The crate wired where the others are listed |

---

### Task 1: The plan, and the two accessors `layout-core` still owed

**Interfaces (additive, `layout-core`):** `TextSystem::family_name(&self, name: &str) -> Option<&str>` — the family name the font file registered under `name` declares, the form `covers` reads; `TextSystem::face_weight(&self, name: &str) -> Option<u16>` — the greatest face weight of the file registered under `name`, for the checker's bold branch. Neither changes existing behavior; `reel`'s suite stays green.

- [ ] **Step 1:** The two accessors with unit tests, keyed by the registered name, not the family name.
- [ ] **Step 2:** Verify and commit; `cargo test -p layout-core -p reel-core` and `cargo test -p reel --test golden` stay green.

```bash
git add crates/layout-core
git commit -m "feat(layout-core): register-name accessors for coverage and weight, for artboard's checker"
```

---

### Task 2: `crates/artboard-core` — the file, its parsing, resolve and validate

**Interfaces (public API of `artboard-core` after this task):**
- `artboard_core::raw::RawDesign` — the whole file: `[output]` (`width`, `height`), `[vars]`, `[fonts]`, `[palette]`, `[[frames]]` (`id`, `background`, `grid`, `items`). Items: `rect`, `text`, `image`, `group`, `row`, `column`, `connector`, told apart by `type`, `deny_unknown_fields` throughout.
- `artboard_core::error::{parse, at, in_file, line_column}` — re-exports of `agent-contract`'s helpers.
- `artboard_core::resolve::resolve(&RawDesign, &str) -> Result<Document, ErrorList>` — substitution and lookup: `INPUT_VAR_UNKNOWN`, `INPUT_COLOR`, `INPUT_FONT_UNKNOWN`, `INPUT_DUPLICATE_ID`, `INPUT_ALLOW`, `INPUT_REF_UNKNOWN`, `INPUT_ITEM_GEOMETRY`, `INPUT_LAYOUT` (a child with `x`/`y`, depth beyond 8), each located at the item's `type` line, which resolve records on every node.
- `artboard_core::validate::validate(&Document) -> Result<(), ErrorList>` — `INPUT_OUTPUT` (1 to 8192, at least one frame) and the geometry rules that need the whole document.
- `artboard_core::{Document, Frame, Item, Fill, Stroke, Background, Arrow, Route}` — the resolved model, no spans lost.
- The schemas: `artboard_core::design_schema()`.

- [ ] **Step 1:** The crate skeleton: `Cargo.toml` (workspace fields, `license.workspace = true`, `rust-version.workspace = true`, dependencies `agent-contract` (feature `toml`), `layout-core`, `serde`, `serde_json`, `schemars`, `toml`, `tiny-skia`, `png`, `image`; dev-dependency `proptest`), root `Cargo.toml` members.
- [ ] **Step 2:** `raw.rs` — the file model and its `JsonSchema`, with the value, anchor, colour and gradient forms read through `layout-core`'s parsers where they exist.
- [ ] **Step 3:** `resolve.rs` — the walk that substitutes, looks up, numbers items depth-first and records each node's line and column. Errors located, every problem collected in one pass.
- [ ] **Step 4:** `validate.rs` — the whole-document rules.
- [ ] **Step 5:** Parser tests (`INPUT_TOML`, `INPUT_TYPE`, `INPUT_UNKNOWN_KEY`, duplicates, unknown vars, unknown colours, unknown fonts, unknown refs, `allow` without `reason`, geometry), verify and commit.

```bash
git add Cargo.toml Cargo.lock crates/artboard-core
git commit -m "feat(artboard-core): the design file, its parsing, resolve and validate with located errors"
```

---

### Task 3: Layout — the one geometry

**Interfaces:**
- `artboard_core::layout::{layout, Layout, LaidFrame, Node, LaidConnector, ImageSizes}` — `layout(&Document, &mut TextSystem, &impl ImageSizes) -> Result<Layout, ErrorList>`. Boxes absolute; text shaped through the shared `TextSystem`; `row`/`column` place their children; a `group` translates its children; connectors compute, trim and route; `INPUT_LAYOUT` when content exceeds a given size, `INPUT_IMAGE_MISSING` when an aspect needs a size the lookup does not hold.
- `Node` carries box, paint (fill, stroke, radius, opacity, colour, font, size), the written pixel-or-percent forms of `x`/`y`, the item's line, its depth-first index, its label, `allow`/`reason`, and its children.

- [ ] **Step 1:** `layout.rs` with the placement, auto-layout and connector math; property tests: every anchor places the box where the formula says; percent and pixel forms agree for equivalent inputs; `row` and `column` children never overlap and fit the container; a bound connector's endpoints lie on its items' edges within `gap`.
- [ ] **Step 2:** Verify and commit.

```bash
git add crates/artboard-core
git commit -m "feat(artboard-core): the layout solver — absolute boxes, auto-layout, groups, connectors"
```

---

### Task 4: The checker — the nine rules, `allow`, the report

**Interfaces:**
- `artboard_core::lint::{lint, LintReport, Finding, Severity, RULES_VERSION}` — `lint(&Layout) -> LintReport`. `RULES_VERSION` is 1. Findings sorted by frame in file order, then the file position of the first involved item, then rule id. `allow` silences with a required `reason`; the report counts suppressions per rule.
- The message forms of section 6.2, with the measured numbers.

- [ ] **Step 1:** `lint.rs`, one function per rule over the laid tree.
- [ ] **Step 2:** The three tests per rule — fires, does not fire near the boundary, the boundary itself under the stated reading — named for the reading (`overlap_touching_edges_do_not_overlap`, `…_below_the_noise_tolerance_does_not_fire`, `…_above_it_fires`, and so on for all nine).
- [ ] **Step 3:** The registry test that fails when a rule has no fixture; the silencing test (`allow` + `reason` removes the finding and grows `suppressed`); the reason-less `allow` is `INPUT_ALLOW`.
- [ ] **Step 4:** Verify and commit.

```bash
git add crates/artboard-core
git commit -m "feat(artboard-core): the checker — nine rules of rules_version 1, allow with reason, the report"
```

---

### Task 5: The emitters — SVG first, PNG through the same tree

**Interfaces:**
- `artboard_core::svg::emit(&LaidFrame) -> String` — hand-written, fixed two-decimal numbers, elements in draw order, text as positioned `<text>` runs, images as data URIs, connectors as stroked polylines with the fixed arrowhead. A frame without `background` emits no background rect.
- `artboard_core::raster::{Renderer, render}` — the same tree through tiny-skia: rounded rectangles from the four-lines-four-curves path, gradient fills, images by fit, glyphs from `TextSystem::glyph_image`. `Renderer::new(Vec<(String, Vec<u8>)>)` over fonts alone.
- `artboard_core::encode::png(&Pixmap) -> Result<Vec<u8>, …>` — as `reel-core`'s.

- [ ] **Step 1:** `svg.rs` with unit tests on the emitted text (order, escaping, numbers).
- [ ] **Step 2:** `raster.rs`, adapted from the proven drawing path of `reel-core` minus rotation and scale; unit tests on pixels.
- [ ] **Step 3:** Verify and commit.

```bash
git add crates/artboard-core
git commit -m "feat(artboard-core): the SVG emitter and the PNG raster over the one layout tree"
```

---

### Task 6: `crates/artboard` — the CLI, the commands, the card

**Interfaces (public API of the `artboard` library crate):**
- `artboard::commands::{lint, inspect, export_svg, export_png, schema_command, LintArgs, InspectArgs, SvgArgs, PngArgs, SchemaKind}` — the functions the CLI runs and a later MCP server binds to: load the file, check fonts and images, run the pipeline, apply the output rules (`INPUT_FRAME_UNKNOWN`, `INPUT_OUT_EXISTS`, `INPUT_OUT_WRITE`).
- `artboard::agent_card::AGENT_CARD` — the SKILL.md-shaped card, at most 1,600 characters, embedded at compile time.
- `artboard::cli_help::USAGE` — the usage text the binary prints.

- [ ] **Step 1:** `commands.rs`: `load` (read, parse, resolve, validate), the font and image file checks (`INPUT_FONT_MISSING`, `INPUT_FONT_UNREADABLE`, `INPUT_IMAGE_MISSING`, `INPUT_IMAGE_UNREADABLE`, each located), the four commands, the schema kinds.
- [ ] **Step 2:** `main.rs`: the argument grammar of section 4 (`lint` with `--strict`, `inspect` with `--frame`, `svg` and `png` with `--frame`/`--out`/`--force`/`--scale`, `schema` with the five mutually exclusive flags, `--agent-card`, `--help`, `--version`); the lint exit verdict of section 6.5 applied after `run` returns (findings are not envelope errors).
- [ ] **Step 3:** The agent card (≤ 1,600 characters, header with `name` and `description`, the commands, the mistakes, the budgets, the schema pointer) with its budget test.
- [ ] **Step 4:** CLI tests: text and JSON of every command, exit codes, `--strict`, `--frame` unknown, output-exists rule, conformance on every `--json` output.
- [ ] **Step 5:** Verify and commit.

```bash
git add crates/artboard
git commit -m "feat(artboard): the CLI — lint, inspect, svg, png, schema and the agent card"
```

---

### Task 7: Goldens, determinism, fuzzing, the fixture poster

- [ ] **Step 1:** The design's example file committed as `crates/artboard/tests/fixtures/designs/poster.toml` (fonts renamed to this crate's fixture files, nothing else changed); the fonts copied into `crates/artboard/tests/fixtures/fonts/` with licences and `SHA256SUMS`; the image fixtures it needs. `artboard lint` on it prints `ok` — asserted by a test.
- [ ] **Step 2:** `tests/golden.rs`: golden SVG (and PNG) per platform under `tests/fixtures/golden/<platform>/`, byte comparison, `ARTBOARD_UPDATE_GOLDEN=1` rewrites, a missing directory skips with the notice that names the directory and the command. Committed references for macos-aarch64.
- [ ] **Step 3:** `tests/determinism.rs`: two exports of one file, identical bytes, SVG and PNG.
- [ ] **Step 4:** `artboard-core/tests/fuzz.rs`: arbitrary bytes into the parser never panic (proptest, 256 cases, the design document among the sources).
- [ ] **Step 5:** Verify and commit.

```bash
git add crates/artboard/tests crates/artboard-core/tests
git commit -m "test(artboard): the fixture poster, goldens, determinism and parser fuzzing"
```

---

### Task 8: Wiring and the full gates

- [ ] **Step 1:** `scripts/wasm-check.sh`: `artboard-core` beside `layout-core` and `reel-core`, no features and `--all-features`.
- [ ] **Step 2:** `README.md`: one section for `artboard`, the same shape as the others; one sentence in Status.
- [ ] **Step 3:** `.github/workflows/ci.yml`: `artboard` where the other crates are listed (golden-frames artifact, wasm job unchanged in shape).
- [ ] **Step 4:** All gates: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace`; `cargo deny check`; `sh scripts/wasm-check.sh`.
- [ ] **Step 5:** Commit.

```bash
git add scripts/wasm-check.sh README.md .github/workflows/ci.yml
git commit -m "docs(artboard): artboard in the wasm check, the README and CI"
```

---

## Self-review

**Spec coverage:** the file format and its nineteen `INPUT_` codes (sections 3 and 5) — Task 2; the layout solver with anchors, auto-layout, groups and connectors (3.2–3.4) — Task 3; the nine rules of `rules_version 1` with `allow`/`reason`, the report and `--strict` (6) — Task 4; the emitters (7, 11) — Task 5; the five commands, the schema flags and the agent card (4) — Task 6; the testing rules (9): one fixture per rule with clean twins, the registry walk, silencing, goldens with the skip notice, determinism, fuzzing, conformance — Tasks 4–7; the budgets (10) declared, not measured — the crate docs and the card. Stage 4's `grid`/`distribute`, stage 5's MCP, stage 6's grammar and stage 7's benchmarks stay out.

**Known limits, stated rather than hidden:** `layout-core` gains two additive accessors (`family_name`, `face_weight`) — the coverage query of section 6.3 needs the family name a registered file declares, and the contrast rule's bold branch needs the face weight; neither changes existing behavior. `artboard` on crates.io is taken (a Vulkan helper library, newest 0.5.0), reported, not renamed — the workspace-internal names stay as the design writes them. The bold branch of `contrast` reads the weight the font file declares, which is the only boldness the file format can express; a variable font's weight axis is not interpolated here. Text on an image is not checked by contrast, and the report's notes say so.
