# reel inputs: terminal recordings and charts

Date: 2026-12-23
Branch: `reel-inputs` (rebased on `main` at `527f4b1` — clean, no conflicts)
Spec: `docs/superpowers/specs/2026-12-21-reel-design.md` (sections 3.1, 5, 8, 12; this plan adds section 13)
Study: `/Users/braincoder/Leads/2026-12-23-tools-for-growo-video.md` (rows 6, 7, 15 of the take-table)

## 1. What this track adds

Two new layer kinds in the timeline, both fed by files named beside it:

- **`terminal`** — a styled terminal window whose content is a recorded session:
  an asciicast v2 file (`.cast`) or a VHS tape (`.tape`) interpreted by a tiny
  line-based prompt model. No screen recording, no terminal emulator.
- **`chart`** — bar (grouped/stacked), line (optional area), donut and stat
  layers driven by a small JSON spec inspired by ztd-charts, animated by
  `reveal` keyframes on the timeline.

Both flow through every existing command: `validate`, `frame`,
`contact-sheet`, `render`, `schema`, the examples test, the golden mechanism.
The MCP server gains no tool: the layers are timeline content, so
`validate_timeline` and `render_frame` already cover them (the `tools/list`
budget stays untouched — this is stated in the README and the design).

## 2. Sources read today (2026-12-23), with the exact citations

- **VHS tape grammar** — v2.0.1, MIT. README:
  https://github.com/charmbracelet/vhs#readme ; the command list is
  `CommandTypes` in https://github.com/charmbracelet/vhs/blob/main/parser/parser.go
  (Backspace, Delete, Insert, Ctrl, Alt, Down, Enter, Escape, Left, PageUp,
  PageDown, ScrollUp, ScrollDown, Right, Set, Output, Sleep, Space, Hide,
  Require, Show, Tab, Type, Up, Wait, Source, Screenshot, Copy, Paste, Env);
  the settings and the keyword spelling (including `Home`, `End`) come from
  the `Keywords` map and `IsSetting`/`IsCommand` in
  https://github.com/charmbracelet/vhs/blob/main/token/token.go. Repeat is a
  count argument (`Enter 2`, `Backspace 18`), not a command; per-command
  timing is `@<time>` (`Type@500ms`, `Sleep 100ms`, `Sleep 2s`); comments are
  `#`; quotes inside `Type` strings are escaped with backticks. The default
  typing speed is 50 ms per key (`defaultTypingSpeed = 50 * time.Millisecond`,
  https://github.com/charmbracelet/vhs/blob/main/vhs.go).
- **asciicast v2** — https://docs.asciinema.org/manual/asciicast/v2/ :
  newline-delimited JSON; first line the header
  `{ "version": 2, "width": n, "height": n, "timestamp"?, "duration"?,
  "idle_time_limit"?, "command"?, "title"?, "env"?, "theme"? }`; every later
  line `[time, code, data]` with `time` a float of seconds since the session
  began (header marks time 0) and codes `"o"` (output, string), `"i"` (input,
  not captured by default), `"m"` (marker), `"r"` (resize, `"{COLS}x{ROWS}"`).
- **asciicast v3** — https://docs.asciinema.org/manual/asciicast/v3/ : the
  differences are **not small** — relative intervals instead of absolute
  times, `term: { cols, rows }` instead of `width`/`height`, no `duration`,
  an extra `"x"` (exit) event. Per the task, v3 is refused with a located
  error and a hint (reel reads v2).
- **ztd-charts** — MIT, v0.14.0 per the study. README:
  https://github.com/Junhan2/ztd-charts ; guide:
  https://github.com/Junhan2/ztd-charts/blob/main/docs/guide.md. Fields taken:
  `type` (chart kind), `data` (an array of row objects), `encoding` with
  `label` / `value` / `series` field names, and `options` (`unit`, and the
  guide's animation-props idea behind our `reveal`). The `card` block and the
  CSV/URL data forms are not taken (reel's data lives beside the timeline,
  following the design's existing by-reference rule for images and fonts).

Nothing links or copies GPL code: asciinema contributes a file-format reader
we wrote from the spec; VHS and ztd-charts contribute grammar and field
inspiration, no code.

## 3. Decisions

1. **asciicast v2 only.** The header must say `"version": 2`; `version: 3` is
   `INPUT_TERMINAL_FORMAT` with a hint that names the two differences and how
   to get a v2 file. Events `[t, code, data]` must be 3-element arrays with a
   finite time; `"o"` data is appended to the line model; `"i"` (input) is
   parsed and ignored (a tty's echo of input arrives as `"o"`); `"m"` and
   `"r"` are parsed and ignored (the window's columns and rows come from the
   item's box and font, not from the header); unknown codes are ignored, as
   the spec tells players to do.
2. **No terminal emulator.** The model is lines of colored text. From output
   bytes: printable characters append at the cursor; `\n` ends the line; a
   lone `\r` returns the cursor to column 0 of the current line (so `\r`
   progress lines overwrite); `\b` moves back one column; ANSI escapes are
   consumed, with SGR (`…m`) honored for bold (1/22), default fg/bg (39/49),
   3-bit fg/bg (30–37, 40–47, 90–97, 100–107), 256-color and 24-bit color
   (`38;5;n`, `48;5;n`, `38;2;r;g;b`, `48;2;…`), and reset (0). Every other
   CSI/OSC/escape sequence is consumed and ignored — no cursor addressing, no
   alternate screen, no scroll regions. Lines beyond the window's height
   scroll off the top (the window shows the last `rows` lines).
3. **Tape subset.** The `.tape` is lexed line by line and executed against the
   same line model, with a fixed prompt. Supported:
   `Type "…"` (echoes; `\n` in the string commits lines — that is the output a
   tape "types itself"), `Enter`, `Sleep <time>` (`0.5`, `100ms`, `2s`,
   `1m`), `Space`, `Backspace [n]`, `Ctrl+C` (shows `^C`, new prompt line),
   `Ctrl+L` (clears the screen, prompt returns), `Hide` / `Show`
   (commands between them run at zero visible time — the visible timeline
   jumps, as VHS's captured video does), and `Set` for `FontSize`, `Width`,
   `Height`, `Theme` (JSON `{ "fg", "bg", "palette" }` form), `TypingSpeed`,
   `LineHeight`, `Padding`, `CursorBlink`. The prompt string is not a tape
   setting (VHS's grammar has none): the timeline item's `prompt` field
   carries it, and `Set Prompt` in a tape is refused as an unknown word.
   Repeat counts are honored (`Enter 2`). Comment lines and blank
   lines are skipped. Each typed character, Enter, Space, Backspace step and
   Ctrl costs the typing speed (VHS's default, 50 ms per key;
   `Set TypingSpeed` and `@<time>` override), `Sleep` adds its own duration.
   **Refused** with `INPUT_TERMINAL_UNSUPPORTED` naming the command and the
   tape line: `Output`, `Require`, `Wait`, `Source`, `Screenshot`, `Copy`,
   `Paste`, `Env`, `Shell` as a *command position* (never legal), `Set Shell`,
   and every key the model cannot play: `Delete`, `Insert`, `Tab`, `Escape`,
   `Home`, `End`, `PageUp`, `PageDown`, `ScrollUp`, `ScrollDown`, `Up`,
   `Down`, `Left`, `Right`, `Alt+…`, `Shift+…`, and `Ctrl+` anything but
   C and L. A named (non-JSON) `Set Theme` is refused the same way — reel's
   model carries no theme table. An unknown word is
   `INPUT_TERMINAL_UNSUPPORTED` ("unknown command") with the line; the hint
   names the supported set and says `Ctrl+L` is the model's clear.
4. **Window, not emulator state.** The item's box, font, size and colors draw
   the window: rounded rectangle, title bar with three traffic-light dots,
   optional title text (the item's `title`, else the cast header's `title`
   or `command`), screen area with padding, monospaced lines from the model,
   a block cursor at the model's cursor position that blinks on a declared
   period (item `cursor_blink`, seconds; `0` = steady). The cast header's
   `theme.palette`, when present, seeds the ANSI palette; otherwise the
   standard 16-color xterm palette. The item's `background`, `foreground` and
   `chrome` colors win over the header for the window itself.
5. **Chart spec.** JSON beside the timeline, referenced like an image. Fields
   taken from ztd-charts (cited above): `type`, `data` as an array of row
   objects, `encoding.label` / `encoding.value` / `encoding.series`, and
   `options.unit`. Added by this design: `options.stack`, `options.area`,
   `options.decimals`, `options.max`, `options.hole` (donut hole, a fraction
   of the radius, 0 to 1), `options.better` (`"up"` or `"down"`, which delta
   sign is the good one), `options.colors` (hex list). Kinds: `bar` (grouped;
   `options.stack` stacks), `line` (`options.area` fills under), `donut`,
   `stat` (`data`: one object with `label`, `value`, and optional `delta`
   and `note`). A missing or empty series set, a value that is not a number,
   a negative `hole`, or a stat without a value is a located
   `INPUT_ITEM_GEOMETRY` at the item's line (message names the source file).
   Unreadable JSON is `INPUT_CHART_UNREADABLE`; a parsed file with the wrong
   shape is `INPUT_CHART_FORMAT`. A missing file is `INPUT_CHART_MISSING`.
6. **Reveal.** `reveal` is an animatable property of `chart` items only: a
   track of fractions 0 to 1, first key at t = 0, the existing easing and
   named-animation machinery. Bars grow (`height × reveal`), the line draws
   (partial polyline through the revealed fraction), the donut sweeps
   (`sweep × reveal`), the stat counts up (`value × reveal`, shown through
   the formatter — at reveal = 1 the given data appears exactly). Percent
   and pixel do not apply; `reveal` takes plain numbers, and a value outside
   0 to 1 is `INPUT_ITEM_GEOMETRY`.
7. **Numbers exactly.** The formatter prints the shortest text that reads
   back as the given number (Rust's float Display, which is the shortest
   round-trip form: `12` → `"12"`, `0.5` → `"0.5"`, `140.166` →
   `"140.166"`), or fixed `options.decimals` when given. No thousands
   separators, no adaptive precision: what is on screen is the data.
8. **Core stays IO-free.** `reel-core` parses bytes it is given
   (`terminal::parse_cast(&[u8])`, `terminal::parse_tape(&str)`,
   `chart::parse(&[u8])`) and never touches a path. The CLI reads the files
   (relative to the timeline file, like images and fonts), locates errors at
   the `source = "…"` line, and hands parsed sessions and charts to the
   planner through two small traits, the way `ImageSizes` works today.
   Errors from the sources carry the line inside the source file; the CLI
   fills in the file name.
9. **Cache keys stay complete.** A scene's segment key gains the bytes of
   every terminal and chart source the scene names, so an edited `.cast`
   re-encodes exactly like an edited font or image.
10. **Budgets, declared before measuring** (design section 8):
    - raster of one 1080p terminal frame ≤ 10 ms per core (the existing
      raster budget);
    - parse of a 10 000-event cast ≤ 20 ms;
    - layout of a 12-series chart ≤ 2 ms.
    Measured once at the end (`cargo bench -p reel-core --bench inputs`),
    load read with `uptime` before and after; a results file commits only if
    both readings are below 8 of 16 cores. If not trusted, the numbers stay
    out of the repository and the README says so; the budgets stand.

## 4. TOML shapes

```toml
[[scenes.items]]
type = "terminal"
source = "sessions/demo.cast"     # or "sessions/demo.tape"
x = 120
y = 140
w = "46%"
h = "64%"
title = "growo · harness"         # default: the cast's title/command
font = "mono"                     # the monospaced face the lines draw in
size = 22                         # font size in pixels
line_height = 1.35                # × size
cursor_blink = 1.0                # seconds per blink; 0 = steady
background = "#0f1116"            # screen background
foreground = "#f0f0f5"            # screen default ink
chrome = "#1a2030"                # title-bar color; default: background lifted
prompt = "$ "                     # tape model only; "" hides the prompt
start = 45.0                      # session time at the scene's start; default 0
radius = 12
opacity = 1.0
animate = "fade_in"

[[scenes.items]]
type = "chart"
source = "charts/weekly.json"
x = 1020
y = 140
w = "40%"
h = "64%"
font = "sans"
size = 18                         # base label size; chart text scales from it
color = "ink"                     # label ink
grid = "#232a36"                  # grid-line color
reveal = [{ t = 0.0, reveal = 0.0 }, { t = 1.4, reveal = 1.0, ease = "out_cubic" }]
opacity = 1.0
```

## 5. Work breakdown (each its own commit)

1. `docs(reel)` — this plan.
2. `docs(reel)` — design section 13 (the grammar, the spec shape, the
   refused set, the MCP note) and the three budget rows in section 8,
   declared before any measurement.
3. `feat(reel-core)` — `terminal.rs`: cast v2 parser (header, events, located
   `SourceError`s), the ANSI-consuming line model, `screen_at(t)`, and the
   tape lexer + interpreter over the same model. Unit tests for both.
4. `feat(reel-core)` — `chart.rs`: spec parse, validation, the pure layout
   (bar/line/donut/stat geometry at a reveal fraction), and the number
   formatter with its tests.
5. `feat(reel-core)` — the layers through the pipeline: `raw`, `resolve`,
   `validate`, `plan` (`TerminalOp`, `ChartOp`, the two source traits),
   `raster` (window and chart drawing), schema and exports; `plan_with` gains
   the sources; callers updated.
6. `feat(reel)` — the CLI: sources read relative to the timeline, parsed in
   `load` (so `validate` reports a bad header without rendering), located
   errors, `frame`/`contact-sheet`/`render` wiring, segment-key bytes.
7. `test(reel)` — fixture timelines and sources (`terminal-fixture.cast`,
   `terminal-fixture.tape`, `chart-fixture.json`, `bad-*.toml` error cases),
   CLI tests for the new codes, a render test through FFmpeg, golden frames
   for one terminal and one chart frame on `macos-aarch64` (byte-identity
   mechanism, extended `golden.rs`).
8. `docs(examples)` — `examples/reel/terminal.toml` (30–40 s: title, terminal
   beside a chart), the hand-written two-minute `.cast` (fake `ls`,
   `git log --oneline`, colored test run), the `.tape` (typing, sleeps,
   a hidden-then-shown block), the chart JSONs, the examples README section
   and the render-times table entry with load readings.
9. `docs(reel)` — README reel section (the two layers, the sample shapes,
   the MCP statement), agent-card lines (the card stays ≤ 1 600 chars).
10. `bench(reel)` — the `inputs` bench (`terminal_frame_raster_ms`,
    `cast_parse_10k_ms`, `chart_layout_12_series_ms`), one measurement with
    load readings; results file committed only if trusted; the budget gate
    (`results_files.rs`) extended only then.
11. `chore(scripts)` — `render-fixtures.sh` covers the new fixture timelines
    by its existing glob (verify, change only if needed).

## 6. Gates

`cargo fmt --all --check`; `cargo clippy --workspace --all-targets -- -D
warnings` and the same with `--features reel/mcp`; `cargo test --workspace`;
`cargo deny check` (no new dependencies — serde_json, schemars and tiny-skia
cover everything); `sh scripts/wasm-check.sh` (the new modules pull no IO);
`sh scripts/features.sh`. The machine is shared: a gate that fails for an
unrelated reason is reported with its output, not hidden.
