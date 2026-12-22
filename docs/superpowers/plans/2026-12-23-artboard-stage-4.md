# artboard stage 4 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add `type = "grid"` containers — children placed row-major in `columns` columns, with `gap`, `padding`, an optional fixed `row_h`, and `align` for the last, partial row — and `distribute = "evenly"` on a `row` or `column` with a given size, through every layer: raw → resolve → validate → layout → svg → raster → inspect → lint → schema. The `INPUT_TYPE` refusal a `type = "grid"` file gets today goes away; so does the `INPUT_UNKNOWN_KEY` a `distribute` key gets today. A committed grid fixture (a small dashboard: header, 2×2 cards) gets its own SVG and PNG goldens.

**Where this stage sits in the design's order of work (section 12).** This is stage 4, "`grid` and `distribute = "evenly"`", exactly as written. What stays out, as the design orders it: the MCP server (stage 5), the grammar file (stage 6), benchmarks and comparisons (stage 7), PDF export and text as paths (later stages). The MCP server is being built concurrently in another tree: no `mcp` code is touched here, and `crates/artboard/src/commands.rs` keeps every signature it has, so both branches merge cleanly.

**Architecture:** The grid is a container: it enters the resolved model as `Container` with a third `Axis::Grid`, and the layout tree keeps one `Body::Container` node kind. That is what makes most layers free: the SVG emitter, the PNG raster, `inspect`, and every geometric rule of the checker already read `Body::Container` nodes with children, so a grid's background rect, its box, and its children's boxes flow through unchanged — "the rules that need geometry apply to grid children automatically", as the design intends. Only two layers get new logic: `resolve` (the shape rules: `columns` at least one, `row_h` zero or more, `distribute` needs a main-axis size, a grid child names no position) and `layout` (the cell math: column width, row heights, partial-row alignment; the distributed gap on a row or column). Core stays free of input and output; nothing downstream of the layout tree changes shape.

**Tech Stack:** Nothing new. `serde` 1.0.230, `schemars` 1.2.3, `toml` 1.2.3, `cosmic-text` 0.19.0 (through `layout-core`), `tiny-skia` 0.12.0, `png` 0.18.1, `image` 0.25.9, `proptest` 1.12.0 — all already in the workspace table and `Cargo.lock`. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-22-artboard-design.md`, sections 3.1 and 3.3 (the grid and distribute), 5 (`INPUT_LAYOUT`, `INPUT_ITEM_GEOMETRY`, `INPUT_TYPE`), 6.2 (the rules fire on grid children), 9 (property tests: "grid children land in their cells"; a rule fixture on a grid child), 12 (stage 4). Style and discipline: the stage-1 and stage-2 plans.

## Global Constraints

- `artboard-core` performs no file, network, environment or process input or output. The grid adds no IO surface; fonts and image sizes keep arriving as values.
- One file in, one answer out; all errors in one pass; all findings in one pass. A file whose grid breaks a resolve or layout rule is never laid out, checked or exported.
- The checked picture is the drawn picture: the grid's cells and its children's boxes come from the one layout tree the rules and both emitters read.
- Determinism within a build: the poster's golden SVG and PNG must stay byte-identical (nothing in its path changes); the new dashboard fixture gets committed `macos-aarch64` goldens through the same `ARTBOARD_UPDATE_GOLDEN=1` recipe.
- Public items carry short English doc comments. `license.workspace = true`, no `publish = false`, `rust-version` stays at the workspace 1.85.
- Gates at the end: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo deny check`, `sh scripts/wasm-check.sh`.
- No new git remotes, no push, no results files. `commands.rs` signatures unchanged. `REPORT.md` is written but not committed.

## The readings (where the design admits two)

The design's section 3.3 gives the grid in three sentences; the boundaries below are the readings this stage pins, each named in the tests that hold it and in the stage report.

1. **Column width with a positive gap.** "Column width is the content width divided by `columns`" is read with the gaps taken out first: `column_width = (w − padding.left − padding.right − (columns−1)·gap) / columns`. At `gap = 0` this is the design's formula word for word; with a positive gap the literal division would make neighbouring cells overlap or the grid exceed its own `w`, which contradicts "grid children land in their cells".
2. **A grid without `w`.** The division needs a content width, and the design names only `columns` as required. A grid that names no `w` sizes itself like any container from its content, with the column width taken from its widest child; a grid that names `w` uses the reading above. (The dashboard fixture names `w`, the normal case.)
3. **`row_h` is a plain pixel number**, like `gap` and `padding` before it: finite, zero or more; a negative or non-finite one is `INPUT_ITEM_GEOMETRY`.
4. **`columns` is required by the parser** (missing: `INPUT_TYPE`, like every missing field), and **zero is `INPUT_ITEM_GEOMETRY`** — it is a count, not a size, so the sizes rule does not fit; the hint says "columns is a count of at least one".
5. **A child larger than its cell keeps its own size and overflows the cell.** The grid clips nothing and errors nothing: cells place children, they do not resize them (a child of an auto-layout item sets no `x` or `y`, but nothing says a child's size yields to the cell). Where the overflow collides with a neighbour, the `overlap` rule reports it — the checker working, not a second geometry. The grid's total content height past a given `h` stays `INPUT_LAYOUT`, exactly as for `row` and `column`.
6. **`align` on a grid places a partial last row along the main axis:** `start` at the left padding, `center` centred in the inner width, `end` at the right padding. Full rows always start at the left padding. The cross-axis meaning `align` has on a `row` or `column` does not exist inside a grid cell: children sit at the top-left of their cell.
7. **`distribute = "evenly"` needs the main-axis size:** a `w` on a `row`, an `h` on a `column`. Without it there is nothing to distribute within, and the file is `INPUT_LAYOUT` ("give the container a size to distribute within"). The design conditions distribute on "with a given size"; refusing is the honest reading of a condition out of contract.
8. **`gap` written beside `distribute` is ignored**, not an error — the design: "It replaces `gap`".
9. **The one `gap` serves both grid axes:** the same number between columns and between rows, as a `row`'s or `column`'s single `gap` serves its one axis.
10. **A text child of a grid wraps at the column width** — the width the cell gives it — as a text child of a `row`/`column` wraps at the container's inner width.
11. **The distributed gap** is `(main_axis_size − paddings − Σ children) / (children − 1)`; the outer children touch the padding by construction; with one child there is no gap and the child sits at the left/top padding. Content that exceeds the given size stays `INPUT_LAYOUT` (the check runs with the elastic gaps at zero).

## File map (additions and changes)

| File | Responsibility |
|---|---|
| `crates/artboard-core/src/raw.rs` | `RawItem::Grid(RawGrid)`; `RawGrid` (`columns` required, `row_h`, `align`, `gap`, `padding`, `fill`, `radius`, sizes); `RawContainer` gains `distribute`; `Distribute` enum (`evenly`) |
| `crates/artboard-core/src/resolve.rs` | `Axis::Grid`; `Container` gains `columns`, `row_h`, `distribute`; the grid shape rules; the distribute-needs-a-size rule; `INPUT_LAYOUT` wording covers "row, column or grid" |
| `crates/artboard-core/src/layout.rs` | `layout_grid`: column width, row heights, partial-row `align`, overflow checks; the distributed gap in `layout_container` |
| `crates/artboard-core/src/{svg,raster,lint}.rs` | No code change: one `Body::Container` node kind serves all three containers (stated here as a design fact, verified by tests) |
| `crates/artboard-core/src/schema.rs` | No code change: `design_schema()` derives `RawGrid` automatically; the result schemas gain nothing |
| `crates/artboard/src/commands.rs` | No code change: `kind_of` prints `axis.name()`, which becomes `grid` |
| `crates/artboard-core/tests/parser.rs` | Parsing, resolve and shape tests: grid parses; `columns` required; zero columns; grid child with a position; distribute without a size; negative `row_h`; percent and pixel forms |
| `crates/artboard-core/tests/layout.rs` | Cell math tests with hand-computed numbers; the grid property test; distribute tests; zero gap; no-`w` grid |
| `crates/artboard-core/tests/rules.rs` | `overlap` firing on a grid child larger than its cell; `contrast` firing on a text inside a grid card; the clean twin of each |
| `crates/artboard/tests/cli.rs` | `inspect` and `lint` on the dashboard fixture, boxes asserted in numbers; the schema test names the grid keys |
| `crates/artboard/tests/fixtures/designs/dashboard.toml` (new) | The grid dashboard: header, 2×2 cards; lints clean |
| `crates/artboard/tests/golden.rs` | Renders the dashboard beside the poster; committed `macos-aarch64` goldens for both |
| `crates/artboard/tests/fixtures/golden/macos-aarch64/{dashboard.svg,dashboard-scaled.png}` (new) | The dashboard's references |
| `README.md`, `crates/artboard/agent-card.md` | One line each for the grid and distribute |

---

### Task 1: The plan

- [ ] **Step 1:** This file, committed before any code.

```bash
git add docs/superpowers/plans/2026-12-23-artboard-stage-4.md
git commit -m "docs(artboard): stage 4 plan — grid and distribute"
```

---

### Task 2: raw + resolve — the grid parses, resolves and validates

**Interfaces (public API added):**
- `artboard_core::raw::RawGrid` — the grid as written: `columns: u32` (required), `x`, `y`, `w`, `h`, `gap`, `padding`, `row_h`, `align`, `fill`, `radius`, `opacity`, `anchor`, `id`, `allow`, `reason`, `items`; `deny_unknown_fields` (a `row` that names `columns`, or a `grid` that names `distribute`, is `INPUT_UNKNOWN_KEY`).
- `artboard_core::raw::Distribute` — `enum { Evenly }`, the value of `distribute = "evenly"`.
- `artboard_core::resolve::Axis::Grid` — `Axis::name()` returns `"grid"`.
- `artboard_core::resolve::Container` gains `columns: Option<u32>` (`Some` only for a grid), `row_h: Option<f64>`, `distribute: bool`.
- New `INPUT_LAYOUT` conditions: a grid child that sets `x` or `y` (the existing rule, wording widened); `distribute = "evenly"` on a `row` without `w` or a `column` without `h`. New `INPUT_ITEM_GEOMETRY` conditions: `columns = 0`; a negative or non-finite `row_h`.

- [ ] **Step 1:** `raw.rs`: `RawGrid`, `Distribute`, `RawContainer::distribute`, the `RawItem::Grid` arm. The JsonSchema of the design file grows with the derive.
- [ ] **Step 2:** `resolve.rs`: the `Axis::Grid` arm, `resolve_grid` beside `resolve_container`, the shape rules, the widened child-position wording.
- [ ] **Step 3:** Parser tests (the codes above; `type = "grid"` now parses; a percent grid `w` resolves like the pixel form).
- [ ] **Step 4:** Verify: `cargo test -p artboard-core`, `cargo clippy -p artboard-core --all-targets -- -D warnings`. Commit.

```bash
git add crates/artboard-core
git commit -m "feat(artboard-core): the grid item and distribute = evenly parse, resolve and validate"
```

---

### Task 3: layout — the cells, and the distributed gap

**Interfaces (public API added):** none — `layout` keeps its signature, and the tree keeps `Body::Container`. Internal: `layout_grid` beside `layout_container`; the distributed gap replaces the written gap in the line placement when `container.distribute`.

- [ ] **Step 1:** `layout_grid`: lay the children first (wrap at the column width when `w` is given), compute the column width, chunk into rows, take the row heights (`row_h`, else the tallest child of the row), check a given `h` against the content height, place each child at its cell origin (partial last row by `align`), translate.
- [ ] **Step 2:** `layout_container`: the distributed gap (reading 11), content sized with the elastic gaps at zero.
- [ ] **Step 3:** Layout tests with hand-computed numbers (row-major placement, `row_h`, `align` center and end, zero gap, no-`w` grid, child larger than its cell, percent versus pixel `w`, distribute on a row and a column, one child, the written gap ignored); the property test: children that fit their cells never overlap and land at cell origins.
- [ ] **Step 4:** Verify: `cargo test -p artboard-core`, `cargo clippy -p artboard-core --all-targets -- -D warnings`. Commit.

```bash
git add crates/artboard-core
git commit -m "feat(artboard-core): grid cells and distribute evenly in the layout solver"
```

---

### Task 4: the checker on grid children — the rule fixtures

- [ ] **Step 1:** Two fixtures in `rules.rs`: `overlap` firing on a grid child larger than its cell (the collision the reading predicts), `contrast` firing on a text inside a grid card; each asserting rule id, severity and the numbers in the message, each with a clean twin.
- [ ] **Step 2:** Verify: `cargo test -p artboard-core --test rules`. Commit.

```bash
git add crates/artboard-core/tests/rules.rs
git commit -m "test(artboard-core): the checker's rules fire on grid children"
```

---

### Task 5: the dashboard fixture, its goldens, and the CLI tests

- [ ] **Step 1:** `crates/artboard/tests/fixtures/designs/dashboard.toml`: 640×400, a header text, and a 2-column grid of four 280×120 cards, each a `column` with a label and a value text. `artboard lint` on it prints `ok`.
- [ ] **Step 2:** `golden.rs` renders both designs; `ARTBOARD_UPDATE_GOLDEN=1 cargo test -p artboard --test golden` commits `dashboard.svg` and `dashboard-scaled.png` for `macos-aarch64`. The poster's references must come out byte-identical.
- [ ] **Step 3:** CLI tests: `inspect` boxes on the dashboard in hand-computed numbers, `kind = "grid"`; `lint` clean; the schema test names `grid`, `columns`, `row_h`, `distribute`, `evenly`.
- [ ] **Step 4:** Verify: `cargo test -p artboard`. Commit.

```bash
git add crates/artboard/tests
git commit -m "test(artboard): the grid dashboard fixture, its goldens, and the CLI assertions"
```

---

### Task 6: README, agent card, and the full gates

- [ ] **Step 1:** README `artboard` section: the item list names `grid`; one sentence for the grid and one for distribute; the "not in this stage" line drops them. Agent card: the item list names `grid`; one mistake line for the grid/distribute shape rules; the 1,600-character budget test stays green.
- [ ] **Step 2:** All gates: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace`; `cargo deny check`; `sh scripts/wasm-check.sh`.
- [ ] **Step 3:** Commit.

```bash
git add README.md crates/artboard/agent-card.md
git commit -m "docs(artboard): grid and distribute in the README and the agent card"
```

---

## Self-review

**Spec coverage:** the grid of 3.3 (columns, gap, padding, row_h, partial-row align, column width from the content width) — Tasks 2 and 3; distribute on a row or column with a given size, replacing gap — Tasks 2 and 3; the errors of section 5 kept to their existing codes (`INPUT_LAYOUT`, `INPUT_ITEM_GEOMETRY`, `INPUT_TYPE`) — Task 2; "the rules that need geometry apply to grid children automatically" (6.1) — Task 4 shows two rules firing through grid geometry with no lint code change; the property test of section 9 ("grid children land in their cells") — Task 3; a rule fixture on a grid child — Task 4; goldens per platform with the update recipe — Task 5; the schema — derived in Task 2, asserted in Task 5; the README and the card — Task 6. The MCP server, the grammar file, benchmarks, PDF and text-as-paths stay out, as the design's stages 5–8 order.

**Known limits, stated rather than hidden:** a grid child larger than its cell draws over its neighbours by design (reading 5) — the `overlap` rule is the report, not a clip. A grid without `w` takes its column width from its widest child (reading 2); the dashboard and the design's formula both assume a given `w`, which is the documented normal case. `distribute` exists only where the design allows it — on a `row` or `column`, never on a `grid` (`deny_unknown_fields` refuses the key there). `commands.rs` signatures and every MCP-facing shape are untouched.
