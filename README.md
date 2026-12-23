# ai-native-tools

[![CI](https://gitverse.ru/api/repos/BrainCreator/ai-native-tools/actions/workflows/ci.yml/badge.svg?branch=main)](https://gitverse.ru/BrainCreator/ai-native-tools/cicd?workflow=ci.yml&workflowName=CI)

AI-native tools for agents, in Rust: headless, small, fast, with one JSON contract and the same abilities from a library, the command line and MCP. The sections below describe each tool.

# agent-contract

The shared contract for tools in this workspace that are driven by AI agents.

Every tool built on it behaves the same way, whether it is used as a library, from the command line or through MCP:

- **JSON output.** With `--json`, stdout is exactly one line: a versioned envelope with the result, the errors and the timing.
- **Schema on demand.** Every tool prints the JSON Schema of its outputs, so the schema stays out of the agent's context until it is needed.
- **Errors that say how to fix the problem.** Each error has a stable code, a message, an optional location and a one-sentence `hint`.
- **Exit codes you can branch on.** `0` ok, `1` wrong input, `2` the tool failed, `3` the environment is not set up.
- **Deterministic.** The same input gives the same `result`, on every machine.
- **Headless.** No prompts, no terminal required.

## Showcase

One timeline, `examples/reel/showcase.toml`, introduces every tool in this
repository in a 55-second video, and every number it puts on screen is a
number from the committed results files under `benches/results/`, with the
measurement's conditions on the same card:

![The reel scene of the showcase: reel's measured numbers against their budgets](examples/reel/stills/reel.png)

The video ([examples/reel/showcase.mp4](examples/reel/showcase.mp4), 1.45 MB)
and a labelled contact sheet
([examples/reel/showcase-sheet.png](examples/reel/showcase-sheet.png)) are
committed; so are full-size stills under `examples/reel/stills/`, and
[examples/reel/README.md](examples/reel/README.md) records the render times
with the machine's load readings. Build `reel` and run it yourself:

```sh
cargo build --release -p reel
reel validate examples/reel/showcase.toml --json
reel render examples/reel/showcase.toml --out showcase.mp4   # needs ffmpeg on the PATH
```

Four smaller timelines beside it — `hello.toml`, `data-cards.toml`,
`title-sequence.toml`, and `terminal.toml`, the terminal-recordings-and-charts
example — read as documentation by example, and a test in
`crates/reel/tests/examples.rs` validates every timeline in the directory and
renders one frame of each on every `cargo test`.

## The envelope

```json
{"schema_version":1,"ok":true,"result":{...},"errors":[],"timings":{"total_ms":4.2}}
```

```json
{"schema_version":1,"ok":false,"errors":[{"code":"INPUT_PARSE","message":"expected a closing brace","location":{"file":"timeline.toml","line":12,"column":3},"hint":"close the table opened on line 9"}],"timings":{"total_ms":1.1}}
```

Error codes are upper-case words joined by underscores. The prefix selects the exit code: `INPUT_` is 1, `ENV_` is 3, everything else is 2.

## Use it in a tool

```rust
use agent_contract::cli::{run, wants_json};
use agent_contract::error::{ContractError, ContractResult};
use agent_contract::exit::Exit;
use std::time::Instant;

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let started = Instant::now();
    let exit = run(
        wants_json(&args),
        started,
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
        greet,
        |name| format!("hello, {name}"),
    );
    std::process::exit(exit.code().into());
}

fn greet() -> ContractResult<String> {
    Err(ContractError::new(
        "INPUT_NAME_MISSING",
        "no name was given",
        "pass the name as the first argument",
    )
    .into())
}
```

Add this to the tool's tests so it keeps the contract; inside the tool's own integration tests, `env!("CARGO_BIN_EXE_my-tool")` is the path to the binary `cargo test` just built, so the snippet runs as written:

```rust
let output = std::process::Command::new(env!("CARGO_BIN_EXE_my-tool"))
    .arg("--json")
    .output()
    .unwrap();
agent_contract::conformance::check_json_output(
    std::str::from_utf8(&output.stdout).unwrap(),
)
.unwrap();
```

## CLI

The crate ships one binary, `agent-contract`:

- `agent-contract schema` prints the JSON Schema of the output envelope, as one JSON envelope.
- `agent-contract schema --errors` prints the JSON Schema of one error instead.
- `agent-contract --help` prints the usage; `agent-contract --version` prints the version.

No other argument is accepted on `schema`: a typo such as `--erros`, or a repeated flag, prints the usage to stderr and exits with code `1`.

```sh
$ agent-contract schema --errors
{"schema_version":1,"ok":true,"result":{"$defs":{"Location":{...}},"$schema":"https://json-schema.org/draft/2020-12/schema","description":"One failure, in a form an agent can act on. ...","properties":{...},"required":["code","message","hint"],"title":"ContractError","type":"object"},"errors":[],"timings":{"total_ms":0.275959}}
```

The example line is shortened with `...`; the real line carries the whole schema, and `timings` is the only part that varies between two runs.

## reel

`reel` renders a video from a declarative timeline file. The file names scenes, rectangles, text, images, terminal windows playing recorded sessions, charts animated by `reveal` keyframes, and the `row` and `column` containers that place their children in a line; `reel` turns it into frames, one moment at a time. The same file always gives the same pixels: the engine loads no system state, only the fonts and images the file names. It is built for agents as well as people — one file in, one answer out, structured errors that name the line and say how to fix the problem — through the same `agent-contract` behavior as every other tool here.

A timeline file, `crates/reel/tests/fixtures/timelines/basic.toml` — the logo image and the title inside a `row` container, and an image scene background on `outro`:

```toml
[output]
width = 1920
height = 1080
fps = 30

[vars]
product = "reel"
version = "0.1.0"

[fonts]
sans = "../fonts/Inter.ttf"
sans_bold = "../fonts/Inter.ttf"
mono = "../fonts/JetBrainsMono.ttf"

[palette]
background = "#0f1116"
ink = "#f0f0f5"
accent = [30, 144, 255]

[animations.fade_in]
keys = [{ t = 0.0, opacity = 0.0 }, { t = 0.4, opacity = 1.0, ease = "out_cubic" }]

[animations.slide_up]
keys = [{ t = 0.0, y = "60%" }, { t = 0.5, y = "50%" }]

[[scenes]]
id = "intro"
duration = 3.0
background = "background"

  [[scenes.items]]
  type = "row"
  x = "50%"
  y = "50%"
  anchor = "center"
  gap = 24
  animate = "fade_in"

  [[scenes.items.items]]
  type = "image"
  path = "../images/logo.png"
  h = 96
  fit = "contain"

  [[scenes.items.items]]
  type = "text"
  text = "${product} ${version}"
  font = "sans_bold"
  fallback = ["mono"]
  size = 96
  color = "ink"

  [[scenes.items]]
  type = "rect"
  x = 80
  y = 80
  w = 640
  h = 260
  radius = 24
  fill = { colors = ["accent", "#0a2a55"], direction = "down" }
  stroke = { color = "ink", width = 3 }

  [[scenes.items.keys]]
  t = 0.0
  x = 80

  [[scenes.items.keys]]
  t = 1.0
  x = 160
  ease = "out_quad"

[[scenes]]
id = "outro"
duration = 2.0
background = { image = "../images/gray-2x2.jpg", fit = "cover" }

  [[scenes.items]]
  type = "text"
  text = "Outro"
  font = "mono"
  size = 64
  color = "ink"
  x = "50%"
  y = "50%"
  anchor = "center"
```

The five commands of this stage, with one real line of output each:

```sh
$ reel validate crates/reel/tests/fixtures/timelines/basic.toml --json
{"schema_version":1,"ok":true,"result":{"width":1920,"height":1080,"fps":30,"duration":5.0,"scenes":[{"id":"intro","start":0.0,"duration":3.0},{"id":"outro","start":3.0,"duration":2.0}]},"errors":[],"timings":{"total_ms":2.558125}}

$ reel frame crates/reel/tests/fixtures/timelines/basic.toml --at 1.0 --out frame.png
frame.png

$ reel contact-sheet crates/reel/tests/fixtures/timelines/basic.toml --scale 0.25
reel-sheet.png

$ reel schema
{"schema_version":1,"ok":true,"result":{"$defs":{"Align":{"description":"How the lines of a text line up.","enum":["left","center","right"],"type":"string"},...},"required":["output","scenes"],"title":"RawTimeline","type":"object"},"errors":[],"timings":{"total_ms":0.427958}}

$ reel render crates/reel/tests/fixtures/timelines/video.toml --out video.mp4
rendered 25 frames of 2.5 s at 10 fps to video.mp4 (2 scenes cached, 0 encoded)

$ reel schema --sheet
{"schema_version":1,"ok":true,"result":{"$schema":"https://json-schema.org/draft/2020-12/schema","description":"What `reel contact-sheet` reports: where the PNG went, its size, and how\nmany frames the grid holds.","properties":{"height":{"format":"uint32","minimum":0,"type":"integer"},"path":{"type":"string"},"tiles":{"format":"uint","minimum":0,"type":"integer"},"width":{"format":"uint32","minimum":0,"type":"integer"}},"required":["path","width","height","tiles"],"title":"ContactSheetResult","type":"object"},"errors":[],"timings":{"total_ms":0.447333}}
```

The `schema` line is shortened with `...`; the real line carries the whole JSON Schema of the timeline, about 37 KB. `reel schema --sheet` prints the schema of the result of `contact-sheet` — the output path, the sheet's width and height in pixels, and the number of tiles the grid holds — and `--validate`, `--frame` and `--render` do the same for those commands. The other lines are complete, and `timings` is the only part that varies between two runs. The `render` line above ran a second time, after the first render had stored both of the fixture's scenes in the segment cache.

The image layer draws a PNG or a JPEG: an item with `path` and one of `w` and `h` — the other follows the image's aspect ratio — and a `fit` of `stretch`, `contain` or `cover`; or a scene background with the same fit rules. A container places its children in a line (design 12.3): the `row` above puts the logo next to the title with a `gap`, without the file computing coordinates; a child names no position of its own, and content that does not fit the container's given size is a planning-time `INPUT_LAYOUT` error naming the scene, the container and the time. `contact-sheet` renders `n` frames per scene (1 to 12, the default 3), evenly spaced, into one grid labelled with each tile's scene id and time; with `--scale` a tile is the output size times the fraction.

Two layers feed a timeline from files beside it, the way an image is named and read:

A **`terminal`** item plays a recorded session in a styled window — title bar, traffic-light dots, a cursor that blinks on a declared period — without screen recording and without a terminal emulator. `source` is either an [asciicast v2](https://docs.asciinema.org/manual/asciicast/v2/) `.cast` file (v3, with its relative intervals and `term.cols/rows` header, is refused with a hint naming the difference) or a [VHS](https://github.com/charmbracelet/vhs) `.tape` script, which reel executes against a line-based prompt model: `Type`, `Enter`, `Space`, `Backspace`, `Sleep`, `Ctrl+C`, `Ctrl+L`, `Hide`/`Show`, repeat counts, and the `Set` settings that shape the model (font size, window size, a JSON theme, typing speed, cursor blink). A tape that needs a real shell — `Output`, `Require`, `Wait`, `Source`, `Screenshot`, `Copy`, `Paste`, `Env`, `Set Shell`, or any cursor or modifier key — is refused with `INPUT_TERMINAL_UNSUPPORTED` naming the command and the tape line.

```toml
  [[scenes.items]]
  type = "terminal"
  source = "sessions/harness-session.cast"   # or "sessions/setup.tape"
  x = 100
  y = 150
  w = "52%"
  h = "72%"
  title = "growo · harness"
  font = "mono"
  size = 24
  line_height = 1.4       # a factor of the size
  cursor_blink = 1.0      # seconds per blink; 0 holds the cursor on
  start = 30.0            # seconds into the session at the scene's start
  prompt = "$ "           # tape model only; empty hides it
  radius = 16
```

A **`chart`** item draws bars (grouped or stacked), a line with an optional area, a donut, or a stat — one big number with its label and delta — from a small JSON spec beside the timeline. The spec takes `type`, `data` as row objects, `encoding.label` / `encoding.value` / `encoding.series` and `options.unit` from [ztd-charts'](https://github.com/Junhan2/ztd-charts) JSON spec, and adds `options.stack`, `options.area`, `options.decimals`, `options.max`, `options.hole`, `options.better` and `options.colors`. `reveal` is the chart's own animatable property: bars grow, the line draws, the donut sweeps, the stat counts up — at reveal 1 the screen carries the data, and the formatter shows the shortest text that reads back as each number, so nothing on screen is a rounded surprise.

```toml
  [[scenes.items]]
  type = "chart"
  source = "charts/sprint.json"
  x = 360
  y = 220
  w = "60%"
  h = "66%"
  font = "sans"
  size = 26
  keys = [{ t = 0.0, reveal = 0.0 }, { t = 2.2, reveal = 1.0, ease = "out_cubic" }]
```

Both layers flow through every command: `validate` reports a bad cast header on its line in the cast, a refused tape command on its line in the tape, a series-less chart or a negative `hole` at the item; `frame`, `contact-sheet` and `render` draw them; `reel schema` carries them; the golden frames pin one terminal frame and one chart frame per platform, byte-identically. The MCP server gains no tool: the layers are timeline content, so `validate_timeline` and `render_frame` already load and report them, and the `tools/list` budget stays as it is.

`render` turns the whole timeline into an H.264 MP4 (`reel render timeline.toml --out video.mp4`). It needs `ffmpeg` on the PATH — without one the command is `ENV_FFMPEG_MISSING` (exit 3) with the install command in the hint. The frames are rasterized in parallel across cores and streamed, raw pixels in order, through a pipe to one FFmpeg process per scene: H.264, yuv420p, faststart, and even dimensions required (`INPUT_OUTPUT` on an odd width or height). Every scene's segment is stored under a content-addressed key — a SHA-256 of everything that affects that scene's pixels: the `[output]`, `[vars]`, `[palette]` and `[animations]` tables, the scene's own entry, the bytes of every font, image, terminal session and chart spec it references, its frame range, and the encoder settings — under `<system temp>/reel-cache/segments/`, and the output is the stream copy of the segments in running order. An edit to one scene changes one key: only that scene is re-encoded, the rest is reused across renders, and the cache never evicts (a scheme tag in the key retires stale entries). The cache is an optimization that is allowed to fail: a segment that cannot be stored is skipped and the render is correct without it. The MCP server does not expose rendering in this stage — the `tools/list` token budget is tight; it is the first follow-up.

Budgets, stated by the design before any measurement: a 30 s video renders in 10 s, and an incremental re-render after a one-scene edit costs proportional to that scene (parent design, section 9). No results file measures them yet — the enforcement comes with the committed benchmark, on a quiet machine, as the other budgets were.

One limit of this stage: fonts with color glyphs (color emoji) are not reliably rendered — the tests pin a monochrome symbol font, Noto Emoji, whose characters `reel` draws as plain outlines through `fallback`.

Determinism: the same timeline, the same fonts, and the same `reel` build on the same platform give byte-identical output — one PNG frame and one whole video alike; the render tests render one timeline twice and compare the MP4s byte for byte. Byte equality across platforms is not promised, so the golden frames of the test suite are committed per platform, under `crates/reel/tests/fixtures/golden/`.

The design — the full file rules, every error code, the budgets — is [docs/superpowers/specs/2026-12-21-reel-design.md](docs/superpowers/specs/2026-12-21-reel-design.md).

Measured in release against the budgets of design section 8, on a quiet machine (load average 4.97 on 16 cores when the runs started and 4.89 after they finished, both below half the cores; the worse of two rounds recorded, traced to [benches/results/reel/2026-12-23-apple-m4-max-low-load.json](benches/results/reel/2026-12-23-apple-m4-max-low-load.json)):

| Property | Measured | Budget |
|---|---|---|
| `validate` on a 30-scene timeline | 2.27 ms | 50 ms |
| Raster of one 1080p frame (background, 5 layers, 2 text lines) | 5.24 ms | 10 ms |
| PNG encode of one 1080p frame | 13.92 ms | 50 ms |
| `frame --scale 0.25` end to end, including process start | 4.9 ms | 80 ms |
| Cold start of `reel validate` | 4.3 ms | 20 ms |
| Building the font system (one cold `Renderer::new` with two fonts) | 0.15 ms | measured only — the design states no budget |

The budgets are enforced, not just recorded: `crates/reel/tests/results_files.rs` runs on every `cargo test --workspace` (the same CI step that runs brain-rt's results-file test), validates every committed file under `benches/results/reel/` against the shared shape, and compares the newest file's numbers against the five budgets of design section 8 — a miss fails the run unless it is recorded as a known miss in that test at the exact value the file states, the way brain-rt keeps its edit-apply miss: the budget stands, the honest number stays committed, and the miss is named in the test and in this table instead of the gate passing silently. Every budget holds in the committed measurement; there are no known misses.

The three budgets the terminal and chart layers declared (design section 8, the last three rows) are **declared, measured once, and not yet enforced**. The one measurement ran on the shared machine with the one-minute load at 13.73 to 15.19 of 16 cores — over the 8 the rule reads — so by the rule the run is untrusted and no results file commits; the gate enforces the three rows when a quiet re-measurement lands. The untrusted numbers, recorded the way the loaded Remotion runs were: the raster of a 1080p frame that is one full-screen terminal window measured **3.90 ms** against its 10 ms budget; the parse of a 10 000-event cast **1.64 ms** against 20 ms; the layout of a 12-series chart **0.0021 ms** against 2 ms — all three inside their budgets even under load (`cargo bench -p reel-core --bench inputs`, release, one pass, medians).

### Against Remotion

The comparison of the design's order of work (section 10, item 8), produced by [benches/reel-vs-remotion.sh](benches/reel-vs-remotion.sh): the same content — `examples/reel/hello.toml` (2.5 s) and `examples/reel/title-sequence.toml` (7.5 s, two scenes, keyframes) — rendered by reel and by Remotion's compositions written to match it. Versions: reel 0.1.0; remotion 4.0.551, @remotion/cli 4.0.551, react 19.3.1, node v22.22.3, ffmpeg 9.1; each tool run the way its authors recommend (Remotion's defaults — h264, crf 18, its browser — and reel's documented settings — libx264, veryfast, crf 18). All four committed files ([render](benches/results/reel/2026-12-23-apple-m4-max-reel-vs-remotion-render.json), [still](benches/results/reel/2026-12-23-apple-m4-max-reel-vs-remotion-still.json), [edit loop](benches/results/reel/2026-12-23-apple-m4-max-reel-vs-remotion-edit-loop.json), [tokens](benches/results/reel/2026-12-23-apple-m4-max-reel-vs-remotion-tokens.json)) carry the method, the repetition counts and the load readings.

**Two of the four families carry a quiet-machine re-measurement; two keep the loaded first run.** The comparison was first committed from a machine whose one-minute load sat between 21 and 60 on 16 cores (threshold for trust: 8), so that run's wall times are **untrusted** — inflated by unrelated work, recorded as measured. The quiet re-measurement of 2026-12-23 re-ran all four families twice with the machine otherwise quiet (4.9 to 6.2 at each family's start). The **still** family is replaced by the trusted quiet numbers below: on a quiet machine the first-frame ratio drops from 668x to 372x, and that is the honest number. The token row is byte counts, which load cannot touch, and re-measured to the same values. The **render** and **edit-loop** families could not be re-measured honestly: Remotion's own render, run the way its authors recommend (frames rendered in parallel through the local Chrome), adds about four points of load on sixteen cores, and both re-runs crossed the gate — the render family read 8.35 and then 9.87 at the family's end, the edit loop read 8.35 at its start and 6.03 after on the first re-run, 9.87 and 8.25 on the second. The rule the benchmarks keep holds here too: a family whose reading reaches 8 is not committed, so those two families stand on the first run's numbers and the fresh runs stay out of the repository.

| Property, same content in both tools (Apple M4 Max, 16 cores) | reel 0.1.0 | Remotion 4.0.551 | ratio |
|---|---|---|---|
| First frame at quarter size, whole process (median of 5) — quiet machine, trusted | 4.94 ms | 1,839.85 ms | 372x |
| Full render, warm, 2.5 s timeline (median of 5) — loaded machine, untrusted | 29.56 ms | 10,360.8 ms | 350x |
| Full render, warm, 7.5 s timeline (median of 5) — loaded machine, untrusted | 35.13 ms | 24,198.28 ms | 689x |
| Full render, cold, 2.5 s (first render, caches emptied) — loaded machine, untrusted | 133.83 ms | 22,248.28 ms | 166x |
| Change one scene's text, re-render the 7.5 s video (median of 5) — loaded machine, untrusted | 106.94 ms | 29,366.14 ms | 275x |
| Input an agent writes for the same video, tokens (gpt-tokenizer, o200k) | 359 (hello) / 1,193 (titles) | 658 / 2,045 | 1.8x / 1.7x |
| Output size, 2.5 s / 7.5 s | 8,169 / 64,829 bytes | 17,040 / 156,071 bytes | 2.1x / 2.4x smaller |
| Same input rendered twice, byte-identical | yes | yes | — |

Where reel loses, plainly: Remotion renders video and audio layers, real footage, the React ecosystem, CSS, web fonts, canvas and effects through a real browser engine; reel draws rectangles, text and images from a fixed layer set and cannot represent most of what Remotion projects use. Remotion also ships Studio (a visual editor), parameterized inputs and Lambda-scale rendering, none of which reel has or measures here. And the one download this comparison could not avoid: Remotion's own headless-browser download was blocked on this machine's network, so Remotion ran on the locally installed Chrome 159.0.8154.113 through its documented `--browser-executable` fallback, and Remotion's TSX carried explanatory comments whose bytes are counted in the token rows — both recorded in the files.

### MCP

An agent that runs inside a harness reaches reel without a shell: the crate ships an MCP server, `reel-mcp`, over stdio, behind the crate feature `mcp` — off by default, so users of the CLI alone never compile the SDK. One process per session, started by the harness; no ports, no daemon, no state that matters.

```sh
$ cargo build -p reel --features mcp
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.14s
```

The four tools. Every output is the JSON the CLI puts in its envelope's `result`, compact, with paths for anything large; every failure the tools themselves reject — a broken timeline, a scale out of range, an argument of the wrong kind, such as a string where a number is expected or a count the input schema's bounds cannot express — comes back as a tool error whose text is `CODE: message — hint`, the same error the CLI would report, with `isError` set. What the SDK answers before reel's code runs — a missing required argument, or a value where only a path or a name fits (`timeline` given as a number) — comes back as the SDK's own parameter error; a line on the transport that is valid JSON but no JSON-RPC message gets the SDK's "Invalid request" error, and a line that is not JSON at all gets no answer at all: the server leaves it unread and answers the later calls. Paths are resolved relative to the server's working directory. A render without `out` writes under a session directory in the system temporary directory (`<temp>/reel-mcp/<pid>/`), and an existing file is never overwritten unless `overwrite` is true.

| Tool | Input | Output |
|---|---|---|
| `validate_timeline` | `timeline` | size, fps, length, scenes (id, start, duration) |
| `render_frame` | `timeline`, `at`, `scale?` (0 < s ≤ 1), `out?`, `overwrite?` | PNG path, width, height, scene id, scene time |
| `render_contact_sheet` | `timeline`, `per_scene?` (1–12), `scale?`, `out?`, `overwrite?` | path, width, height, tiles, tile times — no image data |
| `reel_schema` | `command?`: `"validate"`, `"frame"`, `"sheet"`, `"timeline"` | the JSON Schema of the timeline or of a tool's result |

A call over the wire, and the answer:

```
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"validate_timeline","arguments":{"timeline":"crates/reel/tests/fixtures/timelines/basic.toml"}}}
{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"{\"width\":1920,\"height\":1080,\"fps\":30,\"duration\":5.0,\"scenes\":[{\"id\":\"intro\",\"start\":0.0,\"duration\":3.0},{\"id\":\"outro\",\"start\":3.0,\"duration\":2.0}]}"}],"isError":false}}
```

One harness configuration that launches the server (the path is wherever `cargo build -p reel --features mcp` left the binary):

```json
{
  "mcpServers": {
    "reel": {
      "command": "/absolute/path/to/target/debug/reel-mcp"
    }
  }
}
```

Token cost is designed down, in four modes (design section 9 of the MCP design). Direct MCP: the `tools/list` result measures 3,424 characters as the budget test serializes it (the full answer line over the wire, with its JSON-RPC envelope, is 3,458) — the budget is 6,000, asserted by a test. Code execution: the outputs are compact JSON and every render returns a path, never image data, so a chain of calls can run inside one sandboxed script; the contact sheet replaces up to a dozen frame calls. Deferred loading is a harness feature and rmcp 3.17.0 exposes no deferred field for a tool, so the server cannot mark its tools deferred. And an agent with a shell needs no MCP at all: `reel --agent-card` prints the agent card — the same file as [crates/reel/agent-card.md](crates/reel/agent-card.md), a `SKILL.md` a harness that loads skills can use unchanged — with when to use reel, the commands that cover most cases, the three mistakes agents make most, and how to get a schema, in under 1,600 characters.

The server is meant to work under code execution as well as direct calling: same tools, same compact answers, files on disk and returned as paths.

Not in this stage: the browser demo. This stage renders `rect`, `text`, `image` and the `row` and `column` containers, and writes PNG and — through `render` — H.264 video; the MCP server cannot render yet (the first follow-up).

## artboard

`artboard` checks a 2D/vector design file before it is exported, and exports it. The file is TOML — one `[output]` canvas, `[vars]`, `[fonts]`, `[palette]`, and one or more `[[frames]]` of `rect`, `text`, `image`, `group`, `row`/`column`/`grid` and `connector` items — and the checker measures the same resolved boxes the SVG and the PNG draw: overlap, canvas overflow, text that does not fit its box, missing glyphs, connectors crossing uninvolved items, WCAG contrast, spacing rhythm, the frame grid, and sibling corner radii. Its user is an AI agent that writes the file, runs the checker, reads findings that carry the numbers, and fixes the file; the same file always gives the same bytes, and no system font is ever loaded.

Besides the `row` and `column` containers, a `grid` places its children row-major in `columns` columns, with `gap`, `padding`, an optional fixed `row_h`, and `align` for the last, partial row — and `distribute = "evenly"` on a `row` or `column` with a size spreads the children with equal gaps, the outer children on the padding. The committed dashboard fixture, `crates/artboard/tests/fixtures/designs/dashboard.toml`, is a header over a 2×2 grid of cards and lints clean; the checker's rules measure grid children like any other boxes.

A design file, `crates/artboard/tests/fixtures/designs/poster.toml` — the design's example (its spec, section 3), the first committed fixture, which `artboard lint` prints `ok` on:

```toml
[output]
width = 1200
height = 1600

[vars]
product = "artboard"

[fonts]
sans = "../fonts/Inter.ttf"
sans_bold = "../fonts/Inter.ttf"

[palette]
background = "#0f1116"
ink = "#f0f0f5"
muted = "#8b93a7"
accent = [30, 144, 255]

[[frames]]
id = "poster"
background = "background"
grid = 8

  [[frames.items]]
  type = "text"
  id = "title"
  text = "${product}"
  font = "sans_bold"
  size = 96
  color = "ink"
  x = "8%"
  y = 128

  [[frames.items]]
  type = "rect"
  id = "card"
  x = 96
  y = 320
  w = 480
  h = 280
  radius = 16
  fill = "#161a22"

  [[frames.items]]
  type = "connector"
  id = "link"
  from = "title"
  to = "card"
  route = "elbow"
  arrow = "end"
  stroke = { color = "accent", width = 2 }
```

The commands, through the same `agent-contract` behavior as every other tool here:

- `artboard lint design.toml` — `ok`, or one line per finding with its hint; `--json` carries the versioned report (`rules_version` 1, the findings, the `allow`-silenced count per rule). Exit 1 on an error finding; `--strict` makes warnings exit 1 too.
- `artboard inspect design.toml [--frame <id>]` — every item's resolved box in numbers, a text's line count: the look without a screenshot.
- `artboard svg design.toml [--frame <id>]` — the native export, one SVG per frame, named by the frame's id.
- `artboard png design.toml [--scale <fraction>]` — a raster preview through the same core.
- `artboard schema [--file | --lint | --inspect | --svg | --png]` — the JSON Schema of the file or of a result.
- `artboard --agent-card` — the card, the same file as [crates/artboard/agent-card.md](crates/artboard/agent-card.md), in under 1,600 characters.

The nine rules are versioned (`rules_version` 1) and deliberately thin: they cover what a geometric checker can verify without a model, and nothing that needs taste. Any item may silence a rule for itself with `allow = ["<rule>"]` and a required `reason`; the report keeps silenced rules visible as a count. Not checked: text on an image (the report's notes say so), colour harmony (subjective by the study, never a rule).

A harness reaches the same abilities without a shell through `artboard-mcp`, the MCP server behind the crate feature `mcp` (off by default, so a user of the CLI compiles none of the SDK): stdio, one process per session, five tools — `lint_design`, `inspect_geometry`, `export_svg`, `render_png` and `artboard_schema` — each calling the same functions the CLI calls, so every answer is the JSON the CLI puts in its envelope's `result`, and a failure is an error result whose text is `CODE: message — hint`, the same code the CLI would exit with. A tool that writes a file writes under a session directory in the system temporary directory (`<temp>/artboard-mcp/<pid>/`) unless `out` names a path, and never overwrites an existing file unless `overwrite` is true. The `tools/list` JSON stays under the 6,000-character budget of the MCP design — 4,099 characters at the five tools, asserted by a test; `cargo test -p artboard --features mcp` runs the server's suite, wired into `scripts/features.sh`.

Measured in release against the budgets of design section 10, on a quiet machine (load average 4.56 on 16 cores when the runs started and 4.28 after they finished, both below the 8 the measurement gates on; traced to [benches/results/artboard/2026-12-23-apple-m4-max-low-load.json](benches/results/artboard/2026-12-23-apple-m4-max-low-load.json)):

| Property | Measured | Budget |
|---|---|---|
| Cold start of `artboard lint` on the poster fixture | 4.1 ms | 20 ms |
| `artboard lint` on the 200-item design | 5.24 ms | 150 ms |
| `artboard svg` on the 200-item design | 5.32 ms | 150 ms |
| `artboard png --scale 0.25` end to end, including process start | 10.6 ms | 120 ms |
| MCP `tools/list` JSON | 4,099 characters | under 6,000 |

The budgets are enforced, not just recorded: `crates/artboard/tests/results_files.rs` runs on every `cargo test --workspace` (the same CI step that runs reel's and brain-rt's results-file tests), validates every committed file under `benches/results/artboard/` against the shared shape, and compares the newest budgets file against the five budgets of design section 10 — a miss fails the run unless it is recorded as a known miss in that test at the exact value the file states, the way brain-rt keeps its edit-apply miss: the budget stands, the honest number stays committed, and the miss is named in the test and in this table instead of the gate passing silently. If the design's named fix applies (the overlap check: a sort by x and a sweep instead of the quadratic scan), the fix goes in with its tests proving the same findings; the budget never moves. Every budget holds in the committed measurement; there are no known misses. The same test pins the input the budgets name: the committed 200-item fixture counts exactly 200 items through `artboard inspect` and lints clean.

Against the analogues, measured on the same machine with the same poster, each contender run the way its authors recommend (versions, inputs, commands and the quoted-not-measured rows in [benches/analogs/artboard/REPRO.md](benches/analogs/artboard/REPRO.md); one committed results file per comparison, every analog row on the same metrics as the tool row — [satori](benches/results/artboard/2026-12-23-apple-m4-max-satori.json), [resvg](benches/results/artboard/2026-12-23-apple-m4-max-resvg.json), [Typst](benches/results/artboard/2026-12-23-apple-m4-max-typst.json)):

| Contender | Version | Poster, end to end | Input for the same poster | Checks the design? | Deterministic |
|---|---|---|---|---|---|
| `artboard svg` | 0.1.0 | 3.4 ms | 1,608 chars of design TOML (est. 402 tokens) | yes — the nine rules; reports the overlap and the 2.3:1 caption of the committed broken input with their numbers, exit 1 | yes |
| satori | 0.67.1 | 189.9 ms | 3,666 chars of JSX (est. 917 tokens); satori has no line or path primitive, so the connector is absent | no — renders the same two defects silently, exit 0 | yes |
| raw SVG with resvg | 0.51.0 | 18.9 ms (PNG) | 1,241 chars of hand-written SVG (est. 310 tokens), every place and the trimmed elbow computed by hand | no — renders silently | yes |
| Typst | 0.15.1 | 46.9 ms | 2,057 chars of Typst (est. 514 tokens); no pixel unit, no connector, no percent geometry | no — compiles silently | yes |

The token estimates are characters ÷ 4, the rule of thumb, stated as an estimate — no tokenizer was run. Determinism is two runs byte-compared per contender, one pass; resvg resolves `font-family` against system fonts, so its byte equality holds on this machine only — the same caveat class the design names for viewer-side rendering. The screenshot pipeline and the GIMP/Inkscape bridges are quoted from the design's landscape study, not measured here: about 1,100 to 232,000 tokens per look through a screenshot, an editor launch where this whole pipeline is single-digit milliseconds, and no schema, no structured errors, no determinism guarantee for either bridge.

Not in this stage: PDF export and text as paths (later stages), and the grammar file. The core builds for `wasm32-unknown-unknown` (checked in `scripts/wasm-check.sh`).

## brain-rt

`brain-rt` holds the fast, local, model-light parts of an agent: it applies edit programs to text and markup, builds a graph of a code base (symbols, imports, communities) and answers queries over it with a trigram index, and runs a declarative rule engine over payloads — returning a structured result or a structured error on every call, with no network and no service required. Its user is an agent that needs an answer in microseconds, not another model call.

The crate builds with no features; optional features add the heavy parts:

- `ast` — splitting source code by its syntax tree (tree-sitter and nine language grammars). The graph `build` produces depends on it: with `ast`, symbols come from tree-sitter chunk names; without it, from a line-based keyword heuristic that can produce a false symbol from a line inside a string literal or doc comment.
- `onnx` — local text embeddings (`embed`), weight manifests with hash checks (`latent`), and the compute-budget classifier (`decide`). **ort downloads the prebuilt ONNX Runtime library at build time by default**, into a user-level cache outside the repository (`~/Library/Caches/ort.pyke.io` on macOS, `~/.cache/ort.pyke.io` on Linux, `ORT_CACHE_DIR` to move it). To avoid the download, build ort with `load-dynamic` and point `ORT_DYLIB_PATH` at a locally installed `libonnxruntime`, or set `ORT_LIB_PATH` to a local build — details in `crates/brain-rt/src/lib.rs`.
- `daemon` — a localhost HTTP daemon (`serve`) and its file watcher; implies `onnx` and `ast`.
- `coreml` — Apple CoreML execution provider (`ort/coreml`), meaningful on Apple silicon only.
- `mcp` — the `brain-rt-mcp` binary, the five-tool MCP server over stdio (below). Off by default, so CLI users never compile the SDK; the SDK (`rmcp` 3.17.0, Apache-2.0) needs Rust 1.88, which is why this crate declares `rust-version = "1.88"` while the workspace keeps 1.85.

The five commands of the default build, with one real line of output each:

```sh
$ brain-rt apply prog.json < demo.txt
alpha
beta, rewritten
gamma
delta

$ brain-rt build crates/brain-rt/tests/fixtures/build-root
{"directed":true,"links":[{"source":"file_pkg_alpha_mod_py_b2af0c93","target":"file_pkg_beta_mod_py_22ce5081"},...],"multigraph":false,"nodes":[...]}

$ brain-rt search graph.json alpha_fn
file_pkg_alpha_mod_py_b2af0c93::alpha_fn	pkg/alpha_mod.py	hop 0	5.1733
file_pkg_alpha_mod_py_b2af0c93	pkg/alpha_mod.py	hop 1	1.7747
file_pkg_alpha_mod_py_b2af0c93::betacls	pkg/alpha_mod.py	hop 1	1.6733
file_pkg_beta_mod_py_22ce5081	pkg/beta_mod.py	hop 2	1.1733

$ brain-rt scan rules.json payload.json
decision=escalate severity=high labels=[destructive] matched=1

$ brain-rt schema
{"schema_version":1,"ok":true,"result":{"commands":["apply","build","search","scan","embed","decide","serve","schema"]},"errors":[],"timings":{"total_ms":0.018541000000000002}}
```

The `build` line is shortened with `...`; the real line is the whole node-link graph JSON (with `--json` it is carried in the envelope, and `search` takes it back as a file argument). The `schema` line is complete; `timings` is the only part that varies between two runs. The demo inputs, described here so the examples can be replayed: the edit program `[{"op": "replace_block", "args": [1, 2, ["beta, rewritten\n"]}, {"op": "add_line", "args": [3, "delta\n"]}]` over the text `alpha\nbeta\ngamma\n` piped to `apply`; a `build` over the two-file fixture `crates/brain-rt/tests/fixtures/build-root`, its output saved as `graph.json` for `search`; and a rule pack whose `tool_call` domain extracts `rm -rf` hits from a payload `{"payloads": {"tool_call": {"tool": "shell", "args": {"cmd": "rm -rf /tmp/old"}}}}` given to `scan`.

Errors: every fallible path returns the crate's one error type, with a stable code (`INPUT_PROGRAM`, `INPUT_GRAPH`, `INPUT_RULES`, `INPUT_WEIGHTS_MISSING`, `INPUT_WEIGHTS_HASH`, `ENV_ONNX`, `ENV_FEATURE`, `TOOL_*`), a message, a location where one exists, and a hint; the CLI answers through `agent-contract`, so the envelope, exit codes and `--json` behave like every other tool here. A command whose feature was compiled out still answers, with `ENV_FEATURE` and exit 3, so a harness can always parse the reply.

### MCP

The binary `brain-rt-mcp` (build it with `cargo build -p brain-rt --features mcp`) serves the same abilities over stdio, one process per session: every tool calls the functions the CLI calls, every answer is the same JSON the CLI's `--json` envelope carries in its `result`, and every failure is an `is_error` answer whose text is `CODE: message — hint`, the code the CLI would exit with.

| Tool | Input | Output |
|---|---|---|
| `apply_edit` | `program: JSON`, `text: string` | the new text, added and removed line counts, the signature |
| `build_graph` | `root: path`, `include_graph?: bool` | by default counts, milliseconds and the path of the graph written under the session's temporary directory; with `include_graph`, the whole node-link graph |
| `search_graph` | `graph?: JSON` or `root?: path`, `query: string`, `limit?: integer` | ranked hits (id, label, source file, community, hop, score, matched_terms); with `root` the graph is built in memory — "build then search" is one call and the graph never enters the context |
| `scan_rules` | `rules: JSON`, `payload: JSON` | the decision, labels, severity, matches |
| `brain_rt_schema` | `command?: string` | the JSON Schema of one command's input and output |

Build the binary once and point the harness at it, so the first start does not compile:

```sh
cargo build --release -p brain-rt --features mcp --bin brain-rt-mcp
```

```json
{
  "mcpServers": {
    "brain-rt": {
      "command": "/absolute/path/to/target/release/brain-rt-mcp"
    }
  }
}
```

One real call and its real answer (`apply_edit` with the program `[{"op": "remove_line", "args": [0]}, {"op": "add_line", "args": [1, "inserted\n"]}]` over `alpha\nbeta\ngamma\n`):

```json
{"content":[{"type":"text","text":"{\"add_lines\":1,\"new_text\":\"beta\\ninserted\\ngamma\\n\",\"remove_lines\":1,\"signature\":\"remove_line:i|add_line:i,s\"}"}],"isError":false}
```

The `tools/list` answer is 4,653 characters for the five tools — the budget the committed test keeps under 6,000. A search query is split on whitespace and a match should carry every term, ranked by the sum of the term scores; when no node carries every term, the closest nodes come back (ranked by matched terms, then by score), each hit naming `matched_terms`, and text mode says the match is partial — so an agent can ask `search_graph` in plain phrases and one word still behaves as before. The cheapest mode needs no MCP at all: `brain-rt --agent-card` prints a SKILL.md of at most 400 tokens — when to use the tool, the four commands that cover most cases, the three mistakes agents make most — and `brain-rt schema --command scan` carries a complete valid rule pack to learn the format from.

No weights are published with the crate: the ONNX and tokenizer test fixtures are tiny synthetic artifacts generated by the scripts next to them (`crates/brain-rt/fixtures/NOTICE.md` records the provenance of every file). Real weights are expected from the operator at run time, as a weights directory with a `manifest.json` whose hashes the loader checks, passed to `embed`/`decide`/`serve` by path.

The design — the module table, the feature decisions, the error codes, the budgets — is [docs/superpowers/specs/2026-12-22-brain-rt-design.md](docs/superpowers/specs/2026-12-22-brain-rt-design.md).

Measured in release against the budgets of design section 9; re-measured on a quiet machine (load average 5.46 on 16 cores when the runs started and 5.18 after they finished, both below half the cores; the worse of two rounds recorded, traced to [benches/results/brain-rt/2026-12-23-apple-m4-max-low-load.json](benches/results/brain-rt/2026-12-23-apple-m4-max-low-load.json); the first measurement, taken under a load of ~260 on the same machine, stays in [benches/results/brain-rt/2026-12-22-apple-m4-max.json](benches/results/brain-rt/2026-12-22-apple-m4-max.json), and the file it replaces — dated 2026-12-22, measured at a load of about 18, above the honesty gate — stays in the git history):

| Property | Measured | Budget |
|---|---|---|
| One rule of the rule engine | 2750 ns | 1 us — **outside** |
| One query over a graph of 10,000 nodes | 1.125 us | 50 us |
| One edit program of ten steps on a 10 KB text | 140.166 us | 50 us — **outside** |
| Cold start of `brain-rt --version` | 2.6 ms | 20 ms |

The edit-program miss has a plain reason: four of the ten steps pass over the whole file. The rule-engine miss moved with the re-measurement — 1500 ns on the loaded machine, 2750 ns quiet — a nanosecond-scale median that a round's scheduler noise moves either way; the budget stands and the honest quiet number is the recorded one.

Against the analogues: on a corpus of fifty real edits from this repository's history, both brain-rt's anchored `replace_block` programs and aider's search-and-replace blocks applied 25/25 clean and 25/25 with drifted context — the drift as defined (unrelated lines inserted above the target block) cannot separate formats that anchor on content, because both see the same context and apply, so equal scores there show no difference. A second corpus variant discriminates: with the identical target block present twice at different distances from the hinted position, brain-rt's program, whose step carries the line index of the real occurrence, replaced the right one 50/50, while aider's block, which carries no position, patched its first match (the copy) in all but 2 of the 50 cases ([results file](benches/results/brain-rt/2026-12-22-apple-m4-max-edit-formats.json)). A model could also disambiguate by extending the search block with more surrounding lines until it is unique; the corpus does not attempt that, because both instructions are pinned to the hunk's pre-image — the variant shows that a non-unique emitted block is silently patched at the wrong occurrence by a first-match applier, where a position hint resolves it. On the search floor, the two commands do different work over the same file set — the code files the graph covers (the extension list of `warpbuild`), so the committed multi-megabyte JSON fixtures are not counted on either side: ripgrep 15.2.0 counting raw matches takes 17.5 ms whole-process, `brain-rt search` over a prebuilt graph — reading the graph, building the trigram index, answering one query — takes 11.5 ms ([results file](benches/results/brain-rt/2026-12-22-apple-m4-max-search-floor.json)). Morph and Relace were not run: no key is available, and their documentation publishes throughput and per-token prices, not a latency or price per edit.

## ship

`ship` is the pipeline that turns one state of the repository into a release. It runs the work as a graph of stages — check, build, release, demo, video, posts, gate, publish — where each stage is a pure function from an artifact manifest to an artifact manifest and every artifact is content-addressed (the SHA-256 of its bytes). `check` and `build` are implemented; the later stages answer `TOOL_NOT_IMPLEMENTED` and are designed in [the plan](docs/superpowers/plans/2026-12-22-ship.md). Like every tool here, `ship --json` prints exactly one envelope and the exit code tells the agent whether the invocation, the tool or the machine is to blame.

- `ship check` runs the five gates of [Build and check](#build-and-check) in order — format, clippy with warnings denied, tests, the WASM check, cargo-deny — one after another, because cargo locks the build directory. Each command's output is captured to a log that is itself an artifact; a failing step reports the last 40 lines of its log and a hint naming the command. `--only <step>` runs one step (`fmt`, `clippy`, `test`, `wasm`, `deny`, `budgets`). `cargo-deny` missing is an environment error (exit 3) with the install command in the hint; ship never installs anything.
- `ship check --with-benchmarks` adds the budget gate: it runs the reel and brain-rt benchmarks in release and compares every measured line against the budgets committed under `benches/results/<tool>/`. A value above its budget by more than 15 % fails the run — unless the newest committed results file of that tool already records the miss, which is reported as "already outside" and does not fail unless it got worse by more than 15 % (the two known brain-rt misses are recorded, so they never fail a check). The gate reads the machine's one-minute load average before the benches and again after them, reports both readings with the numbers, and refuses to fail when either reading is above the core count — an untrusted measurement is never cached as a result, so the next run measures again, and a trusted one needs the machine quiet before and after the benches (the "before" reading follows the check steps' own compiles, so on a cold cache the first `--with-benchmarks` run is usually untrusted and the second run is the one that measures).
- `ship build` builds `agent-contract`, `reel` and `brain-rt` in release and records every declared binary that exists in `target/release/` with its SHA-256 and size; when `wasm32-unknown-unknown` is installed, reel-core is also built for the browser and the library recorded (the `.wasm` demo comes with the later `demo` stage).

State lives in `.ship/` at the repository root, git-ignored by a committed `.ship/.gitignore`; ship writes nothing else — no tracked file, nothing in git's index. A stage's output directory is `.ship/cache/<stage>/<input hash>/`, where the hash covers the stage's input files, the selected steps and ship's own version, so a stage with unchanged inputs is resumed from its complete manifest and nothing is computed twice; each run also keeps its manifests under `.ship/runs/<short commit>/`. A real run of this repository, cold cache, 116 s (48 s when the cargo caches are warm):

```sh
$ ship check
run 31d56fd
check  ok  48493.537292 ms  .ship/cache/check/64220f8d238050c84dbae0670a62a0abc912f80ce1b6256025c16d461707299f
.ship/cache/check/64220f8d238050c84dbae0670a62a0abc912f80ce1b6256025c16d461707299f/logs/clippy.log  221 bytes  sha256:c8a856ea8d30fe55fce191f26bd2ca922d99821a309e1acd94916ca5337c7182
...
```

The first line names the run (the short commit hash), the second is the stage with its wall time and content-addressed directory, and the rest are the artifacts with their sizes and hashes; the line is shortened with `...` — a real run lists one artifact per step, five in all, and `--json` carries the same information in the envelope. A rerun with unchanged inputs answers `check  cached` in under a second. The stage manifests themselves — steps, budgets, artifacts, notes — are one JSON line each, in the same envelope shape, at `.ship/cache/<stage>/<input hash>/manifest.json`.

With `--with-benchmarks`, the same human output carries the gate's verdicts. The gate reads the one-minute load average before the benches and again after them, and a measurement is trusted only when the machine was quiet at both ends. Real lines from a run on this machine while it was busy (59.30 before, 55.12 after, on 16 cores, so nothing fails):

```sh
$ ship check --with-benchmarks
load 59.30 before and 55.12 after on 16 cores — not trusted (it needs the machine quiet before and after the benches); the measurement is repeated on the next run
  brain-rt cold_start_median: 2.6 ms budget 20 ms — within
  brain-rt edit_apply_10_steps_10kb_median: 144.584 us budget 50 us — already outside
...
note: no committed results file for reel under benches/results/reel/: its budgets are not enforced; add one produced by the committed benchmark
note: load average 59.30 before the benches and 55.12 after on 16 cores; the measurement is not trusted (a trusted one needs the machine quiet before and after the benches), so it will be repeated on the next run
```

The excerpt is shortened with `...` — a real run lists one verdict per measured metric, seven here. On a quiet machine the same verdicts bite: `regression` and `worse_miss` end the run with `TOOL_BUDGET_EXCEEDED` and exit 2. A cached (trusted) measurement is replayed with a note saying its numbers come from the cache; an untrusted one is never replayed.

## Benchmark results

Every tool writes benchmark results in one shared shape, so a number quoted in a README or a release video can be traced to a file that says how it was measured and what it was compared with.

```json
{"tool":"reel","hardware":"Apple M3 Pro, 12 cores","date":"2026-12-21","command":"cargo bench --bench render","results":[{"contender":{"name":"reel","version":"0.1.0","role":"tool"},"measurements":[{"metric":"cold_start","unit":"ms","value":12.0,"samples":5}]},{"contender":{"name":"remotion","version":"4.0.0","role":"analog"},"measurements":[{"metric":"cold_start","unit":"ms","value":900.0,"samples":5}]}]}
```

A file is valid when:

- `tool`, `hardware`, `date` (`YYYY-MM-DD`) and `command` are filled in.
- Exactly one entry in `results` has role `tool`, and at least one has role `analog`.
- Every entry in `results` lists at least one measurement.
- Every measurement has a metric and a unit.
- Every analog reports the same metrics with the same units as the tool.
- Every value is zero or more and was averaged over at least one run.

`brain-rt` keeps its committed files under `benches/results/brain-rt/`, and a test in the crate validates every one of them on each `cargo test`. `reel` keeps its committed files under `benches/results/reel/`; its test validates every one of them and additionally enforces the budgets of design section 8 against the newest file on each `cargo test`, with any miss recorded as a known miss rather than passing silently.

Check a file:

```rust
agent_contract::BenchmarkRun::parse(&text)?.validate()?;
```

## Build and check

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo deny check
```

`ship check` runs these gates, plus the WASM check, in one command and records the logs; see [ship](#ship).

CI runs the same gates on GitHub Actions (`.github/workflows/ci.yml`) and on GitVerse's hosted runner (`.gitverse/workflows/ci.yml`), with `scripts/ci-parity.sh` holding the two step lists to one source.

## Status

Early. The shape of the envelope is versioned and will change only in a compatible way; the rest of the API may still change.

`agent-contract` is used by `reel` and `brain-rt`, and its envelope is stable. `reel` stage 1 is complete: a timeline file parses, resolves, validates, plans, rasterizes and encodes to PNG; the commands `validate`, `frame` and `schema` work; golden frames , a benchmark per budget and a committed results file with the budgets enforced by the test suite and a frame benchmark are in place. Stage 2 added the image layer, the scene background image, the `row` and `column` containers, text rotation and the `contact-sheet` command, and the MCP server (`reel-mcp`, behind the `mcp` feature, with `validate_timeline`, `render_frame`, `render_contact_sheet` and `reel_schema`) ships with it; stage 4 added the `render` command — frames streamed to FFmpeg, the per-scene segment cache keyed by scene id and content hash, byte-identical video on re-render — and the browser demo is not built yet; the `reel-core` API may still change. `layout-core` is the shared value model `reel-core` is built on and the future `artboard` will build on: the pixel-or-percent values, the nine anchors, the colors, and the text measurer over a closed font database — extracted from `reel-core`, which re-exports what it used to own. The extraction gate — reel's golden frames byte-identical after the move — was proven by measured renders: release builds of the `reel` CLI before (`a412b10`) and after the extraction, each rendering every fixture timeline (`sh scripts/render-fixtures.sh`), all 11 PNGs byte-identical by `cmp`, the error fixtures failing identically. How to repeat it: [crates/layout-core/README.md](crates/layout-core/README.md).

`artboard` stages 2, 4 and 5 are complete: the design file parses, resolves, validates, lays out and checks — the nine rules of `rules_version 1`, `allow` with its required `reason`, the JSON report — and `lint`, `inspect`, `svg`, `png` and `schema` work, with golden SVG and PNG references committed for macos-aarch64; `grid` items and `distribute = "evenly"` are in, through every layer, with a dashboard fixture beside the poster. The core (`artboard-core`) does no input or output and builds for `wasm32`; the CLI (`artboard`) reads and writes; the MCP server (`artboard-mcp`, the `mcp` feature) serves the five tools to harnesses. The section-10 budgets are measured and enforced by the test suite, and the comparisons against satori, raw SVG with resvg and Typst are committed (see the artboard section above). Not built yet: PDF export, text as paths, and the grammar file — each the design's own later stage. The crates.io name `artboard` is taken by an unrelated Vulkan library; the workspace name stays as the design writes it. `brain-rt` is imported from its private origin and cleaned: one error type with the codes of design section 7, the commands `apply`, `build`, `search`, `scan` and `schema` work in the default build, and `embed`, `decide` and `serve` answer under their features (`ast`, `onnx`, `daemon`, `coreml`); the crate builds under every feature combination in CI. The characterization tests of the imported snapshot pass unchanged, and the benchmarks with their first results files are committed. The MCP server (`brain-rt-mcp`, the `mcp` feature) serves the same commands to harnesses; a harness that runs commands directly can load `brain-rt --agent-card` instead.

`ship` runs the check and build stages with resume and the budget gate; the release, demo, video, posts, gate and publish stages are designed in the plan and answer `TOOL_NOT_IMPLEMENTED`.

## License

Apache-2.0. The full text is in [LICENSE](LICENSE).
