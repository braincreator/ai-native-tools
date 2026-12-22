# artboard stage 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Extract `crates/layout-core` out of `reel-core` — the value parser (pixels and percent), the anchor logic, the colour parser, and the text measurer (trait, cosmic-text implementation, closed font database) — and move the generic located-error helpers of `reel-core`'s `error.rs` into `agent-contract` behind a `toml` feature, so the future `artboard` crates need neither duplicate nor fork them. Nothing of `artboard` exists yet.

**Architecture:** A pure code move. `reel-core` depends on `layout-core` and re-exports what it used to own, so `reel`'s public surface and every user-visible behavior stay as they are. The text measurer becomes one shared trait over a shared request type (`TextSpec`), which `reel-core`'s planner converts its `TextOp` to at the measure call sites; `Renderer` delegates shaping to the shared `TextSystem`. `layout-core` performs no input or output: fonts arrive as bytes, and anything that measures takes a `&mut dyn TextMeasurer` as `plan_with` does.

**Tech Stack:** Unchanged: `serde` 1.0.230, `schemars` 1.2.3, `cosmic-text` 0.19.0, `toml` 1.2.3. No new third-party dependency; `layout-core` needs only the first three, all already in the workspace table and in `Cargo.lock`.

**Spec:** `docs/superpowers/specs/2026-12-22-artboard-design.md`, section 7.1 (what `artboard` shares with `reel`) and section 12, stage 1; the discipline is `reel`'s (`2026-12-21-reel-design.md`, sections 2 and 9).

## Global Constraints

- Pure code move, no behavior change: same parsing, same errors, same shaped text, same pixels. The same dependency versions.
- The gate: `reel`'s whole test suite passes and its golden frames stay byte-identical — `cargo test -p reel --test golden` compares byte for byte against the committed `macos-aarch64` references on this machine, before and after, unchanged.
- `layout-core` performs no file or network input and output. Font bytes reach it as `Vec<u8>`; every layout call that needs a measured text takes `&mut dyn TextMeasurer`.
- Public items carry short English doc comments. `license.workspace = true`, `rust-version` stays at the workspace 1.85 (nothing in the moved set needs more).
- No `publish = false`; no new git remotes; no push.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo deny check`, `scripts/features.sh`, `scripts/wasm-check.sh` pass at the end.
- Every rendered frame of `crates/reel`'s fixtures, produced by the release CLI with the same commands before and after, is byte-identical (`cmp`); the count compared is reported.

## File map (additions and changes)

| File | Responsibility |
|---|---|
| `crates/layout-core/` (new crate) | `value` (RawValue, Anchor), `color` (Color, Direction, Gradient), `text` (Align, TextSpec, TextMeasurer, TextSystem, LaidLine, laid_size, font_family_name) |
| `crates/reel-core/src/value.rs`, `src/color.rs` | Deleted: the modules become re-exports of `layout-core` |
| `crates/reel-core/src/raw.rs` | `Align` re-exported from `layout-core` (the path `reel_core::raw::Align` stays) |
| `crates/reel-core/src/plan.rs` | `TextMeasurer` re-exported from `layout-core`; the planner measures through a `TextSpec` built from its `TextOp`; `TextOp::spec()` |
| `crates/reel-core/src/raster.rs` | `Renderer` holds the shared `TextSystem`; `layout_text`, `LaidLine`, `laid_size`, `font_family_name`, `font_family_name`'s database move out; the draw path reads the shared layout |
| `crates/reel-core/src/contact_sheet.rs` | The label measures through `TextOp::spec()` |
| `crates/reel-core/src/error.rs` | Re-exports `at`, `in_file`, `line_column`, `parse` from `agent-contract` |
| `crates/agent-contract/src/toml_error.rs` (new, feature `toml`) | The located-error helpers of `reel-core`'s `error.rs`, moved |
| `crates/agent-contract/src/lib.rs`, `Cargo.toml` | `#[cfg(feature = "toml")] pub mod toml_error;`; `toml` as an optional dependency |
| `crates/reel-core/Cargo.toml` | `agent-contract` with feature `toml`; new dependency `layout-core` |
| `Cargo.toml`, `Cargo.lock` | `layout-core` in the workspace members and dependency table |
| `scripts/wasm-check.sh` | One check for `layout-core`, no features and `--all-features`, beside `reel-core`'s |
| `scripts/render-fixtures.sh` (new) | The byte-identity recipe: render every fixture timeline with one reel binary into one directory, for the before/after `cmp` |
| `crates/layout-core/README.md` (new) | What the crate holds, and how the extraction's byte-identity was proven and how to repeat it |
| `crates/layout-core/tests/fixtures/fonts/` (new) | The fonts the text-system tests shape with, their OFL texts and `SHA256SUMS`, this crate's own — no other crate's fixtures |
| `README.md` | One sentence in Status: `layout-core` is the shared values/anchors/colours/text-measuring crate extracted from `reel-core`, with the proof and a pointer to the repeat recipe |
| `docs/superpowers/plans/2026-12-22-artboard-stage-1.md` | This plan |

---

### Task 1: The crate, and the pure value model (value, anchor, colour)

**Interfaces (public API of `layout-core` after this task):**
- `layout_core::value::RawValue` — `enum { Pixels(f64), Percent(f64) }` with `fn resolve(self, whole: f64) -> f64`, the `Deserialize` impl (number or `"50%"` string) and the hand-written `JsonSchema`, moved verbatim from `reel-core`.
- `layout_core::value::Anchor`, `layout_core::Anchor` — the nine points, `factors(self) -> (f64, f64)`, moved verbatim.
- `layout_core::color::Color`, `layout_core::Color` — `opaque(r, g, b)`, `hex(&str) -> Option<Color>`, `channels(&[f64]) -> Option<Color>`, moved verbatim.
- `layout_core::color::Direction`, `layout_core::Direction` — `endpoints(self, x, y, w, h) -> ((f32, f32), (f32, f32))`, moved verbatim.
- `layout_core::color::Gradient`, `layout_core::Gradient` — `new(colors, direction) -> Option<Gradient>`, moved verbatim.

- [ ] **Step 1: The crate skeleton.** `crates/layout-core/Cargo.toml`: name `layout-core`, description, `version.workspace = true`, `edition.workspace = true`, `rust-version.workspace = true`, `license.workspace = true`; dependencies `serde`, `schemars`, `cosmic-text` (workspace). Root `Cargo.toml`: add to `members` and to `[workspace.dependencies]` as a path entry usable by future crates.
- [ ] **Step 2: Move `value.rs` and `color.rs`** from `reel-core` byte for byte (module docs and unit tests included; module paths inside tests adjusted). In `reel-core/src/lib.rs`, replace the two file modules with re-export modules so every existing path (`reel_core::value::Anchor`, `reel_core::Color`, the internal `crate::color::Color` uses in `resolved.rs`, `plan.rs`, `validate.rs`, the bench) keeps resolving:

```rust
pub mod color {
    //! Colors and gradients, shared with artboard through `layout-core`.
    pub use layout_core::{Color, Direction, Gradient};
}
pub mod value {
    //! Pixel-or-percent values and anchors, shared through `layout-core`.
    pub use layout_core::{Anchor, RawValue};
}
```

- [ ] **Step 3: Verify and commit.** `cargo test -p layout-core` (the moved unit tests) and `cargo test --workspace` green.

```bash
git add Cargo.toml Cargo.lock crates/layout-core crates/reel-core
git commit -m "feat(layout-core): crate with the pixel-or-percent values, anchors and colors moved from reel-core"
```

---

### Task 2: The text measurer (trait, cosmic-text implementation, closed font database)

**Interfaces:**
- `layout_core::text::Align`, `layout_core::Align` — moved out of `reel-core`'s `raw.rs` verbatim (serde snake_case, `JsonSchema`, default `Left`); `reel-core`'s `raw.rs` re-exports it so `reel_core::raw::Align` stays.
- `layout_core::TextSpec` — what a measurement asks: `text: String`, `font: String`, `fallback: Vec<String>`, `size: f64`, `line_height: f64`, `align: Align`, `wrap_width: Option<f64>`, `max_lines: Option<u32>`. No position, no paint, no drawing transforms.
- `layout_core::LaidLine` — one shaped line: `line_y: f32`, `width: f32`, `glyphs: Vec<cosmic_text::LayoutGlyph>`.
- `layout_core::laid_size(lines: &[LaidLine], line_height: f64) -> (f64, f64)` — the widest line and the lines' total height.
- `layout_core::TextMeasurer` — the trait: `fn measure(&mut self, spec: &TextSpec) -> (f64, f64)`.
- `layout_core::TextSystem` — the cosmic-text implementation over the closed font database built by `FontSystem::new_with_locale_and_db` (reel's design, section 9), moved from `reel-core`'s `raster.rs` (`Renderer::new`'s database half, `layout_text`, `covers`, `picks`, the `SwashCache`):
  - `new(fonts: Vec<(String, Vec<u8>)>) -> Result<Self, Vec<(String, String)>>` — every font that is not a font is reported by its name; no system font is ever loaded.
  - `layout(&mut self, spec: &TextSpec) -> Option<Vec<LaidLine>>` — the shaping, exactly the code `Renderer::layout_text` ran.
  - `measure` through `impl TextMeasurer for TextSystem`.
  - `glyph_image(&mut self, cache_key: u32) -> Option<cosmic_text::SwashImage>` — the glyph cache the draw path reads.
  - `font_names(&self) -> Vec<String>` — the registered names, alphabetical.
  - `covers(&mut self, name: &str, c: char) -> bool` — glyph coverage in the named font.
- `layout_core::font_family_name(bytes: &[u8]) -> Option<String>` — moved verbatim.

- [ ] **Step 1: Move.** The shaping tests of `raster.rs` that exercise `layout_text` through measurement (wrap width, `max_lines`, unknown fonts) move with the code, written against `TextSpec`; `reel-core`'s measure tests stay, calling through the conversion below.
- [ ] **Step 2: Verify and commit.** `cargo test -p layout-core` green; `reel-core` not yet repointed.

```bash
git add crates/layout-core
git commit -m "feat(layout-core): TextMeasurer trait, TextSystem shaping over the closed font database"
```

---

### Task 3: `reel-core` repointed — the measurer shared, no duplicate left

**Interfaces (reel-core public paths that stay):** `reel_core::plan::{TextMeasurer, TextOp, plan, plan_with, ...}`, `reel_core::raster::{Renderer, font_family_name, image_size}`, `reel_core::{Color, Direction, Gradient, Anchor, RawValue via value}`, `reel_core::raw::Align`. `plan_with`'s signature is unchanged; the measurer it takes is now the shared trait, whose `measure` reads a `&TextSpec`.

- [ ] **Step 1: `plan.rs`.** `TextOp` gains `pub(crate) fn spec(&self) -> TextSpec` (the measurement fields only — no `x`, `y`, `opacity`, `scale`, `rotation`, `anchor`, `color`). The planner calls `self.measurer.measure(&op.spec())`; `ZeroMeasure` implements the shared trait; `pub use layout_core::TextMeasurer;` keeps `reel_core::plan::TextMeasurer` and the crate-root re-export resolving.
- [ ] **Step 2: `raster.rs`.** `Renderer { text: TextSystem, images: ... }` — `font_system`, `cache`, `families`, `faces` are gone from the struct. `Renderer::new` builds the `TextSystem`; `font_names` delegates; `draw_text` lays out through `self.text.layout(&op.spec())` and draws the lines it returns, fetching glyph images through `self.text.glyph_image`; `impl TextMeasurer for Renderer` measures through the same `layout`. `pub use layout_core::font_family_name;` keeps `reel_core::raster::font_family_name`. Delete the moved bodies: no shaping or database code remains in `reel-core`.
- [ ] **Step 3: `contact_sheet.rs`.** The tile label measures through `renderer.measure(&text.spec())`.
- [ ] **Step 4: Verify.** `cargo test --workspace` green; `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo fmt --all --check` clean.
- [ ] **Step 5: The proof.** `cargo test -p reel --test golden` passes unchanged against the committed `macos-aarch64` frames. Then rebuild the release CLI and re-render every fixture timeline with the same commands into `/tmp/artboard-stage-1/after`; `cmp` each PNG against `/tmp/artboard-stage-1/before`; all byte-identical. The count compared is reported. The committed recipe, so the claim never rests on an uncommitted measurement: build the release CLI in a tree of the commit before the change (`git archive a412b10 | tar -x -C /tmp/artboard-stage-1/before-tree`, `cargo build -p reel --release` there) and in the branch head, render each side with `sh scripts/render-fixtures.sh <out-dir> <reel-binary>` (run from each tree's root), and compare: `for f in before/*.png; do cmp "$f" "after/$(basename "$f")"; done` plus the `.exit` files. The full commands and the caveats are in `crates/layout-core/README.md`.

```bash
git add crates/reel-core
git commit -m "refactor(reel-core): the text measurer and the font database are layout-core's, re-exported"
```

---

### Task 4: The located-error helpers into `agent-contract`, behind the `toml` feature

**Interfaces:** `agent_contract::toml_error::{line_column(text, offset) -> (u32, u32), at(text, span, code, message, hint) -> ContractError, in_file(errors, file) -> ErrorList, parse::<T>(text) -> Result<T, ErrorList>}` — `reel-core`'s `error.rs` bodies moved verbatim, `parse`'s classification (`classify_shape`, `one_edit_away`, `one_deletion_away`) with them. `reel-core/src/error.rs` re-exports all four, so `reel_core::error::parse` (used by `crates/reel`) and the internal `crate::error::` uses keep resolving.

- [ ] **Step 1: The feature.** `agent-contract/Cargo.toml`: `toml = { workspace = true, optional = true }`, `features = { toml = ["dep:toml"] }`; `lib.rs`: `#[cfg(feature = "toml")] pub mod toml_error;`. `reel-core/Cargo.toml`: `agent-contract` with `features = ["toml"]`. The misspelt-key regression test moves with `parse`, against a local `deny_unknown_fields` struct, so `agent-contract` stays self-contained.
- [ ] **Step 2: Verify and commit.** `cargo test --workspace` and `cargo deny check` green (no new licenses: `toml` is already in the tree).

```bash
git add crates/agent-contract crates/reel-core
git commit -m "refactor(agent-contract): the located TOML-error helpers move here behind the toml feature"
```

---

### Task 5: WASM check, README, full gates

- [ ] **Step 1: `scripts/wasm-check.sh`.** The same two checks (`--no-default-features`, `--all-features`) for `layout-core` beside `reel-core`'s — `artboard-core` will build for the browser against it.
- [ ] **Step 2: README.** One sentence in Status naming `layout-core` and what it holds; nothing else moves.
- [ ] **Step 3: All gates.** `cargo fmt --all --check`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace`; `cargo deny check`; `scripts/features.sh`; `scripts/wasm-check.sh`.
- [ ] **Step 4: Verify and commit.**

```bash
git add scripts/wasm-check.sh README.md
git commit -m "docs(artboard): layout-core in the wasm check and the README status"
```

---

## Self-review

**Spec coverage:** the four shared pieces of 7.1 (value parser, anchor logic, colour parser, text measurer with its cosmic-text implementation and the closed font database) — Tasks 1 and 2; the located-error helpers behind a `toml` feature — Task 4; the extraction gate (reel's suite green, golden frames byte-identical, budgets untouched: no dependency version changes) — Task 3 Step 5; the wasm discipline of reel's 12.6 — Task 5. Nothing of `artboard` (scene tree, checker, SVG, schema, MCP) is built here.

**Known limits, stated rather than hidden:** reel-core's `TextMeasurer` bound now names the shared trait whose `measure` takes `&TextSpec` — source-compatible for every in-repo user, a breaking change only for an out-of-tree implementor of the old trait, which no published release carries. `reel`'s budgets are untouched by construction (same code, same versions); no benchmark is re-measured in this stage.
