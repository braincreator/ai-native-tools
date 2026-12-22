# artboard stage 5 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The MCP server `artboard-mcp` (the design's stage 5, its section 8): five tools over stdio behind the crate feature `mcp` (off by default), each a thin adapter over the same `commands.rs` functions the CLI calls, so every tool's output is the JSON the CLI puts in its envelope's `result`. The MCP budget rule applies: `tools/list` JSON under 6,000 characters, at most six tools — asserted by a test.

**What stays out, exactly as the design's section 12 orders it:** the grammar file (stage 6), benchmarks and comparisons (stage 7), PDF export and text as paths (stage 8). No change to layout, raw, lint or emitter code; `commands.rs` keeps every existing signature, so this branch and the concurrent grid/distribute branch merge cleanly. No new dependency beyond what the workspace already holds for `reel-mcp` (`rmcp` 3.17.0 and `tokio`, both already in the workspace dependency table and `Cargo.lock`).

**Conventions followed (binding rules `2026-12-22-mcp-servers-design.md`, and the two existing servers):**

- `crates/reel/src/mcp.rs` — the shape of the server: a `ToolRouter`, `Parameters<T>` argument structs with `schemars::JsonSchema`, compact JSON in one text block, failures as `is_error` results whose text is `CODE: message — hint` (the `ContractError` the CLI would exit with), `LenientNumber` for numbers so a wrong-kind value reaches the tool's own rule as `INPUT_TYPE`, not the SDK's raw parameter error.
- `crates/reel/src/bin/reel-mcp.rs` — the binary: `#[tokio::main]`, `serve(stdio())`, `waiting()`.
- `crates/reel/Cargo.toml` — `rust-version = "1.88"` (the SDK's floor; the workspace stays at 1.85), `rmcp` and `tokio` optional, feature `mcp = ["dep:rmcp", "dep:tokio"]`, the second `[[bin]]` with `required-features = ["mcp"]`.
- `crates/reel/tests/mcp.rs` — the tests: the SDK's own client over an in-memory duplex transport, `tools/list` compared with the CLI, the token-budget test, the session-directory and overwrite rules, the wrong-kind and out-of-range argument refusals.

**Spec:** `docs/superpowers/specs/2026-12-22-artboard-design.md` section 8 (the five tools), section 9 (testing), section 12 (stage 5); `docs/superpowers/specs/2026-12-22-mcp-servers-design.md` sections 2 (budget), 3 (transport, paths, errors), 7 (testing), 8 (rust-version).

## The five tools (design section 8)

| Tool | Binds to | Input fields | Output |
|---|---|---|---|
| `lint_design` | `commands::lint_command` | `file: path` | the lint report of section 6.5 (`rules_version`, `clean`, findings, suppressed) |
| `inspect_geometry` | `commands::inspect_command` | `file`, `frame?` | every item's id, type and box; a text's line count |
| `export_svg` | `commands::export_svg` | `file`, `frame?`, `out?`, `overwrite?` | the files: frame, path, byte size each |
| `render_png` | `commands::export_png` | `file`, `frame?`, `scale?`, `out?`, `overwrite?` | path, width, height |
| `artboard_schema` | `commands::schema_command` | `command?: "file" \| "lint" \| "inspect" \| "svg" \| "png"` | the JSON Schema |

Readings this stage states:

1. **A lint with error findings is not a tool error.** The CLI exits 1 on an error finding, but the findings travel in the envelope's `result`, not as errors (`main.rs` applies the verdict after the run). The tool returns the report as the answer — `clean: false` and the findings are the payload; an agent reads the numbers from JSON, which is the tool's purpose. Only a broken file (an `INPUT_` failure of the pipeline) is an `is_error` result.
2. **The session directory** is `<temp>/artboard-mcp/<pid>/` (reel's form), created on first write. A tool without `out` writes there: `export_svg` without `frame` passes the session directory as `--out` (the command's directory form — one SVG per frame named `<frame-id>.svg`); `export_svg` with `frame` passes `<session>/<frame-id>.svg`; `render_png` passes `<session>/artboard.png` when no `frame` is named (the command defaults the frame to the first, which the tool does not know without a second parse) and `<session>/<frame-id>.png` when it is. With `out`, the argument passes through and the command's own rules apply (`out` is a file with `frame`, a directory without).
3. **`overwrite` maps to the command's `force`**, and an existing file is never overwritten without it (`INPUT_OUT_EXISTS`) — the command already enforces it; the server adds no rule of its own.
4. **`scale` is a `LenientNumber`** validated by the command's `parse_scale_written`, so `0`/`2`/`"half"` all come back as the CLI's `INPUT_TYPE` text, quoting the value as written.
5. **`lint_design` runs non-strict** — strictness is a CLI verdict policy (`--strict` changes exit codes, not the report), and MCP has no exit code; the report speaks for itself.

## File map

| File | Change |
|---|---|
| `crates/artboard/Cargo.toml` | `rust-version = "1.88"`, optional `rmcp` + `tokio`, feature `mcp`, `[[bin]] artboard-mcp` with `required-features`, `tokio` dev-dependency |
| `crates/artboard/src/lib.rs` | `#[cfg(feature = "mcp")] pub mod mcp;` |
| `crates/artboard/src/mcp.rs` | The server: five tools, the session directory, `answer`/`reported` |
| `crates/artboard/src/bin/artboard-mcp.rs` | The stdio binary |
| `crates/artboard/tests/mcp.rs` | The in-process client tests, CLI parity, the budget test |
| `scripts/features.sh` | An `artboard` section beside brain-rt's: `cargo test -p artboard --features mcp` (features.sh is the repository's feature-combination script; reel's mcp tests run nowhere else) |
| `README.md` | One paragraph in the artboard section |

`scripts/wasm-check.sh` needs no change: the `mcp` feature lives on the CLI crate, and the script checks the cores (`artboard-core` has no features); `rmcp` is not in the core's tree.

## Tasks

- [x] **Task 1:** The plan file (this file).
- [x] **Task 2:** `Cargo.toml` feature wiring; `lib.rs` module gate. Gate: `cargo check -p artboard --features mcp` builds the server skeleton; `cargo check -p artboard` stays 1.85-clean.
- [x] **Task 3:** `src/mcp.rs` with the five tools and `src/bin/artboard-mcp.rs`.
- [x] **Task 4:** `tests/mcp.rs`: the tool list, the budget, CLI parity for all five tools, the session-directory default, the overwrite refusal, the broken-file `is_error` text, the wrong-kind and out-of-range scale, the unknown frame, the unknown schema command. Gate: `cargo test -p artboard --features mcp`.
- [x] **Task 5:** `scripts/features.sh` artboard section; README paragraph.
- [x] **Task 6:** All gates: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` (plain and with `--features artboard/mcp`), `cargo test --workspace`, `cargo test -p artboard --features mcp`, `cargo deny check`, `sh scripts/wasm-check.sh`, `sh scripts/features.sh`. Record the measured `tools/list` size.
