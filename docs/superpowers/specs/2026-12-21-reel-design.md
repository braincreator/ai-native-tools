# reel: timeline-as-code video engine for AI agents

Date: 2026-12-21
Status: draft, awaiting user review
Parent spec: `2026-12-21-ai-native-rust-portfolio-design.md`, section 5

## 1. What this is

`reel` renders a video from a declarative timeline file. Its user is an AI agent that writes the file, asks for a cheap look at one frame, reads structured errors, fixes the file and tries again. Everything in this design serves that loop: the file is small and regular, the same file always renders the same pixels, every mistake names the line and says how to fix it.

A person uses `reel` through the same file. There is no second format.

## 2. Guarantees

1. **Deterministic within a build.** The same timeline, the same fonts and images, and the same `reel` build on the same platform give byte-identical output. Verified by a probe: three separate process runs produced the same SHA-256 for one 1080p frame. Byte equality across different CPUs is not promised and not tested; floating-point rasterization may differ in the last bit between platforms. Golden tests therefore commit one reference image per platform that CI runs on. The references are committed per platform; on a platform without committed references the golden test is skipped with a notice that names the missing directory and how to produce the images, and CI renders the frames anyway and offers them as an artifact for committing.
2. **No system state.** Only the fonts and images the file names are used. System fonts are never loaded (see section 9).
3. **One file in, one answer out.** Every command follows `agent-contract`: one JSON envelope on stdout with `--json`, text otherwise, exit code by error class.
4. **All errors in one pass.** Validation reports every problem it can find, not the first.

## 3. The timeline file

TOML. Paths are relative to the timeline file. Time is in seconds, as a decimal number, everywhere; the agent never converts frames.

```toml
[output]
width = 1920
height = 1080
fps = 30

[vars]
product = "reel"
version = "0.1.0"

[fonts]
sans = "fonts/Inter-Regular.ttf"
sans_bold = "fonts/Inter-Bold.ttf"
mono = "fonts/JetBrainsMono-Regular.ttf"
emoji = "fonts/NotoColorEmoji.ttf"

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
  type = "text"
  text = "${product} ${version}"
  font = "sans_bold"
  fallback = ["emoji"]
  size = 96
  color = "ink"
  x = "50%"
  y = "50%"
  anchor = "center"
  animate = "fade_in"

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
  t = 0.5
  x = 80

  [[scenes.items.keys]]
  t = 1.0
  x = 160
  ease = "out_quad"

[[scenes]]
id = "outro"
duration = 2.0
background = { image = "img/backdrop.png", fit = "cover" }

  [[scenes.items]]
  type = "image"
  path = "img/logo.png"
  w = "20%"
  fit = "contain"
  x = "50%"
  y = "50%"
  anchor = "center"
```

### 3.1 What varies

| Dimension | How it is expressed |
|---|---|
| Fonts | Any number of named entries in `[fonts]`, one file each. A text item names one with `font` and may list more with `fallback`, tried in order for characters the first font lacks |
| Text | `size` in pixels, `line_height` (default 1.2 × size), `color`, `align` (`left`, `center`, `right`), `wrap_width` (wraps when set), `max_lines` (default no limit; lines beyond the limit are not drawn) |
| Colors | `#rgb`, `#rrggbb`, `#rrggbbaa`, `[r, g, b]`, `[r, g, b, a]`, or a name from `[palette]` |
| Fill | A color, or a linear gradient: `colors` (two or more) and `direction` (`down`, `up`, `left`, `right`, `down_right`, `down_left`) |
| Geometry | `x`, `y`, `w`, `h` as a number in pixels or a string with `%`, relative to the output size |
| Anchor | Which point of the item `x`, `y` places: `top_left` (default), `top`, `top_right`, `left`, `center`, `right`, `bottom_left`, `bottom`, `bottom_right` |
| Layers | `rect`, `text`, `image`, `terminal`, `chart`, and the `row`/`column` containers; drawn in file order, later on top |
| Rectangles | `radius` (default 0), optional `stroke` with `color` and `width` |
| Images | PNG or JPEG; `fit` is `stretch` (default), `contain` or `cover`; needs `w` or `h`, the other follows from the image's aspect ratio |
| Animation | Any animatable property on keyframes; see 3.3 |
| Reuse | `[vars]` substitution; `[palette]` names; `[animations.<name>]` sets that items use with `animate` |
| Scene background | A color, a gradient, or an image with `fit` |

### 3.2 Scenes

- `id` is required and unique. It is the key of the render cache: changing one scene never re-renders another.
- `duration` is required and greater than zero. `start` is optional; when given, scenes must not overlap and must leave no gap before the previous scene ends. When omitted, a scene starts where the previous one ends. The first scene starts at 0.
- The length of the video is the end of the last scene.

### 3.3 Animation

- Animatable properties: `x`, `y`, `w`, `h`, `opacity`, `scale`, `radius` on any item that has that property, and `rotation` (degrees, clockwise, around the anchor) on `rect` and, since stage 2, on `text` (12.4).
- A property without keyframes is constant. With keyframes, the value at time `t` is interpolated between the two surrounding keys, with the easing of the later key. Before the first key the first value holds; after the last key the last value holds.
- Keyframe time `t` is relative to the start of the item's scene and must lie in `[0, duration)`.
- A property's first keyframe must be at `t = 0`; otherwise the value before it would be undefined.
- Percent and pixel values do not mix within one property's keyframes.
- Easing names: `linear`, `in_quad`, `out_quad`, `in_out_quad`, `in_cubic`, `out_cubic`, `in_out_cubic`, `in_out_sine`, `out_back`, `in_out_back`, `out_expo`, `in_out_expo`.
- An item can have inline keys (as above) or `animate = "<name>"`, not both.

### 3.4 Variables

`[vars]` holds strings. `${name}` is replaced in `text`, image `path` and scene background `path`. An unknown name is an error that names the variable. Substitution happens before validation, so a value that makes a path invalid is reported at the place it is used.

## 4. Commands

| Command | Purpose | Output |
|---|---|---|
| `reel validate <timeline>` | Parse, substitute, validate. No rendering | In JSON: list of scenes with start and duration, the output size, fps, length |
| `reel frame <timeline> --at <seconds> [--out <png>] [--scale <fraction>]` | Render one frame; `--scale` is a fraction above 0 and at most 1 | The PNG file; in JSON its path, dimensions and the scene id |
| `reel contact-sheet <timeline> [--per-scene <n>]` | A grid of frames, `n` per scene, evenly spaced | One PNG with the frames labelled by scene id |
| `reel schema [--validate \| --frame \| --sheet]` | JSON Schema of the timeline, or of the result of `validate`, `frame` or `contact-sheet` | The schema |

`--scale` renders at a fraction of the output size. It is the agent's cheap look: `--scale 0.25` draws a quarter-size frame with identical layout.

## 5. Errors

Each error carries `code`, `message`, `location` (file, line, column from the TOML span) and `hint`. All codes start with `INPUT_`. A failure inside the tool itself uses the contract's `TOOL_` class, exit code 2, with the same location and hint.

| Code | Condition | Hint says |
|---|---|---|
| `INPUT_TOML` | The file is not valid TOML | The parser message and position |
| `INPUT_TYPE` | A value has the wrong type or form | The expected form, with an example |
| `INPUT_UNKNOWN_KEY` | A key no table defines | The closest known key, when one differs by a small edit |
| `INPUT_DUPLICATE_ID` | Two scenes share an `id` | Which lines |
| `INPUT_SCENE_TIME` | Overlap, gap, or `duration` not positive | The conflicting scene and its range |
| `INPUT_FONT_MISSING` | A font file does not exist | The path as resolved |
| `INPUT_FONT_UNREADABLE` | A file is not a font | To check the file format |
| `INPUT_FONT_UNKNOWN` | `font` or a `fallback` names no entry of `[fonts]` | The known names |
| `INPUT_COLOR` | A color string or array is malformed | The accepted forms |
| `INPUT_UNIT` | A percent and a pixel value are mixed in one property's keyframes | To use one unit |
| `INPUT_KEY_TIME` | A keyframe is outside its scene, or a property's first keyframe is not at `t = 0` | The allowed range |
| `INPUT_KEY_UNKNOWN` | A keyframe sets a property that is not animatable, or not valid for that item type | The animatable properties |
| `INPUT_ANIMATION_UNKNOWN` | `animate` names no entry of `[animations]` | The known names |
| `INPUT_ANIMATION_CONFLICT` | An item has both `animate` and inline keys | To keep one |
| `INPUT_IMAGE_MISSING` | An image file does not exist | The path as resolved |
| `INPUT_IMAGE_UNREADABLE` | A file is not a PNG or JPEG | The accepted formats |
| `INPUT_ITEM_GEOMETRY` | A size is negative, an image has neither `w` nor `h`, or a value is not a number | The rule broken |
| `INPUT_LAYOUT` | A child of a container sets or animates `x` or `y`; a container's content is wider or taller than the container at a planned time; nesting is deeper than 8 | What to change: remove the position from the child, enlarge the container or shrink the content |
| `INPUT_OUTPUT` | `width` or `height` is zero or above 8192, `fps` is outside 1 to 240, or there is no scene | The allowed range |
| `INPUT_VAR_UNKNOWN` | `${name}` names no entry of `[vars]` | The known names |
| `INPUT_FRAME_TIME` | The `--at` of `reel frame` is outside the video | Use a time from 0 to the video's length |
| `INPUT_LABEL_FONT` | The timeline of `reel contact-sheet` has no entry under `[fonts]`, so there is no font to label the tiles with | To add at least one entry under `[fonts]` |
| `INPUT_OUT_EXISTS` | The `--out` file of `reel frame` already exists | To pass `--force` or choose another path with `--out` |
| `INPUT_OUT_WRITE` | The `--out` file of `reel frame` cannot be written | To check that the directory exists and is writable, or choose another path with `--out` |
| `INPUT_TERMINAL_MISSING` | A `terminal` item's source file does not exist | The path as resolved |
| `INPUT_TERMINAL_UNREADABLE` | A `.cast` or `.tape` source is not parseable at all | What was wrong on the first bad line |
| `INPUT_TERMINAL_FORMAT` | A cast header is not asciicast v2, or a source line is malformed | The line in the source, and the expected form |
| `INPUT_TERMINAL_UNSUPPORTED` | A tape names a command or setting the line-based model cannot play (a real shell's `Output`, `Require`, `Wait`, arrow or function keys, a named `Set Theme`) | The supported set, and the command and line refused |
| `INPUT_CHART_MISSING` | A `chart` item's source file does not exist | The path as resolved |
| `INPUT_CHART_UNREADABLE` | A chart source is not valid JSON | The parser's message and position |
| `INPUT_CHART_FORMAT` | A chart source parses but has the wrong shape | The field expected, with an example |

Validation stops at the first class that makes later checks meaningless: a file that does not parse yields only `INPUT_TOML`.

## 6. Architecture

```
timeline.toml ─▶ parse ─▶ resolve ─▶ validate ─▶ plan ─▶ raster ─▶ encode
   (TOML)       (raw    (vars,      (every     (frame   (tiny-skia,  (PNG)
                 types)  palette,    rule,     plan at   cosmic-text)
                         fonts)      all errors) a time)
```

- **Core does no input or output.** `parse` takes a `&str`, every later stage takes values. File reading, PNG encoding and the CLI are adapters around the core.
- **`raw`** mirrors the file one to one, with `Option` for everything optional, and `#[serde(deny_unknown_fields)]` so an unknown key is a located error.
- **`resolve`** substitutes variables, looks up palette names and fonts, and turns units into one internal form.
- **`validate`** collects into an `ErrorList`; nothing is rendered from a file that has errors.
- **`plan`** is a pure function of time: it returns the list of draw operations with their final geometry, opacity and transform. This is where keyframes and easing are evaluated.
- **`raster`** draws a plan into a pixel buffer. It owns the font system and the glyph cache, built once per process from the fonts the file names.
- **`encode`** writes PNG.

The core is one crate, `reel-core`, so the same code builds for WASM. The CLI is `reel`.

## 7. Testing

- Golden frames: one reference PNG per scene type per platform, compared by decoded pixels with a zero tolerance. On a platform whose reference directory is not committed, the golden test is skipped with a printed notice that names the missing directory and the command that produces the images (`REEL_UPDATE_GOLDEN=1 cargo test -p reel --test golden`); it never fails there and never skips silently, and CI offers the frames it renders as an artifact for committing.
- Determinism: two renders, identical bytes.
- Validator: one test per error code, each asserting code, line and hint; plus a file with many errors asserting that all are reported.
- Keyframes: property tests (proptest) that the value at a keyframe time equals the keyframe's value, that values stay between neighbouring keys for monotonic easing, and that time outside the keys holds the end values.
- Units: percent and pixel forms give the same geometry for equivalent inputs.
- Fuzzing of the parser.
- Conformance: every command's `--json` output passes `agent_contract::conformance::check_json_output`.

## 8. Budgets

Targets, enforced in CI once the `ship` check stage exists. Measurements from the probe were taken on a debug build with `opt-level = 2` on Apple silicon; release numbers will be lower.

| Property | Budget |
|---|---|
| `validate` on a 30-scene timeline | 50 ms |
| Raster of one 1080p frame (background, 5 layers, 2 text lines) | 10 ms per core |
| PNG encode of one 1080p frame | 50 ms |
| `frame --scale 0.25` end to end | 80 ms, including process start |
| Cold start of `reel validate` | 20 ms |
| Raster of one 1080p frame that is one full-screen terminal window | 10 ms per core |
| Parse of one cast of 10 000 events | 20 ms |
| Layout of one chart of 12 series | 2 ms |

The last three were declared with the terminal and chart layers (section 13), before their first measurement; the numbers commit under `benches/results/reel/` only from a run whose one-minute load average stayed below half the cores before and after, the same rule the budget gate applies.

PNG encoding is a separate budget because it costs about fifty times the rasterization (18–20 ms against 0.4 ms in the probe). Video frames will go to the encoder as raw pixels, never as PNG.

## 9. Implementation facts, verified by a probe on 2026-12-21

Versions: `toml` 1.2.3, `tiny-skia` 0.12.0, `cosmic-text` 0.19.0, `png` 0.18.1, `serde` 1.0.230. All compile for `wasm32-unknown-unknown` with default features.

- `cosmic_text::FontSystem::new()` and `new_with_fonts()` always load every system font. A font system that knows only the file's fonts is built with `FontSystem::new_with_locale_and_db(locale, db)` on a `fontdb::Database` filled by `load_font_data`. This is the only constructor `reel` uses.
- Text is shaped with `Buffer::new`, `set_text(text, &attrs, Shaping::Advanced, None)`, `shape_until_scroll`; glyphs are drawn from `SwashCache::get_image` onto the pixmap by hand. `Buffer::draw` calls back once per pixel and is not used.
- `FontSystem`, `SwashCache` and `Buffer` are `Send + Sync`.
- `tiny-skia` 0.12.0 has no rounded-rectangle builder; the path is built from four lines and four cubic curves.
- `Pixmap` stores premultiplied RGBA; pixels are demultiplied before PNG encoding.
- `toml::de::Error` exposes `message()` and `span()` (byte offsets) only; line and column are computed from the span.
- `arrayref` (via `tiny-skia`) is BSD-2-Clause and is added to the license policy.

## 10. Order of work

Each stage is its own plan and produces a working tool.

1. **Core, stage 1.** Parse, resolve, validate, plan, raster, encode; layers `rect` and `text`; fonts and fallback; colors and gradients; units and anchors; keyframes and named animations; variables. Commands `validate`, `frame`, `schema`. Golden, validator and keyframe tests.
2. **Images, contact sheet and auto-layout.** Layer `image`, scene background images, `contact-sheet`. Containers `row` and `column` that place their children with a gap and padding.
3. **MCP server** with six to eight tools.
4. **Video.** FFmpeg adapter: frames streamed to the encoder; the segment cache keyed by scene id and content hash; `reel render`.
5. **WASM demo** in the browser.
6. **Grammar file** for constrained decoding, written from the same schema that `reel schema` prints.
7. **Data layers** for release videos: chart from a `BenchmarkRun` results file, caption track.
8. **Benchmarks** against Remotion and FFmpeg-based workflows, with results files in the `agent-contract` format.

## 11. Not in scope

GPU rendering; 3D; transitions other than hard cuts between scenes; editing existing footage; audio; includes of other timeline files.

## 12. Stage 2 details: images, contact sheet, containers

Added on 2026-12-22, when stage 1 was finished and merged. Sections 1 to 11 still hold; this section makes the three stage 2 features precise.

### 12.1 Images

- **Formats.** PNG and JPEG only in this stage. The core decodes image bytes it is given; it never reads a path.
- **Sizing.** An image item gives `w` or `h` or both. With one of them the other follows from the image's aspect ratio. With neither, `INPUT_ITEM_GEOMETRY`.
- **Fit.** `stretch` (default) maps the image onto the box. `contain` scales the image to fit inside the box, centered, with empty space around it. `cover` scales the image to cover the box and crops the overflow, centered.
- **Scene background.** `background = { image = "path", fit = "cover" }` fills the frame by the same fit rules.
- **Memory.** Each distinct image file is decoded once per process and reused for every frame.
- **Errors.** A file that does not exist is `INPUT_IMAGE_MISSING`; one that is not a PNG or a JPEG is `INPUT_IMAGE_UNREADABLE`. Both are raised by the binary when it loads the files the timeline names, located at the line of the path.

### 12.2 Contact sheet

`reel contact-sheet <timeline> [--per-scene <n>] [--scale <fraction>] [--out <png>]`.

- `n` frames per scene, at times `start + duration × (i + 0.5) / n`: the middle of each slice, so no frame falls on a scene boundary. `n` is from 1 to 12; the default is 3.
- The tiles form a grid with a gap of 8 pixels, a margin of 8 pixels on every side and the sheet's background `#0f1116`. A tile is the output size times `--scale`. The number of columns is the smallest whole number of columns that leaves at most one more row than columns: the smallest `c` for which the tile count is at most `c × (c + 1)`. That gives 1 column for up to 2 tiles, 2 for 3 to 6, 3 for 7 to 12, 4 for 13 to 20.
- Each tile carries a label in its top-left corner, the scene id and the time, for example `intro 0.5 s`. The label uses the first font of `[fonts]` in alphabetical order of names, at 18 pixels times `--scale` but never below 8 pixels, in `#f0f0f5` on a translucent `#0f1116` artboard, so that it stays readable on any frame.
- The default output name is `reel-sheet.png` in the current directory; `--out` overrides it. Overwrite rules are those of `reel frame`.

### 12.3 Containers: `row` and `column`

A container places its children in a line, so that an agent does not compute coordinates by hand for the common case of a label next to an icon or a column of captions.

```toml
[[scenes.items]]
type = "row"                 # or "column"
x = 80
y = 600
w = "80%"                    # optional: without it the row is as wide as its content
gap = 16                     # space between children, default 0
padding = [24, 32]           # one number for all sides, two for vertical and horizontal, four for top, right, bottom, left; default 0
align = "center"             # placement across the line: start, center, end; default start
fill = "#111111"             # optional background, a color or a gradient
radius = 16                  # optional

  [[scenes.items.items]]     # the children, in order
  type = "image"
  path = "img/logo.png"
  h = 48
  fit = "contain"

  [[scenes.items.items]]
  type = "text"
  text = "${product}"
  font = "sans_bold"
  size = 48
  color = "ink"
```

Rules:

- **Children** may be any item of this stage, including other containers, to a depth of at most 8.
- **Children have no position of their own.** A child may not set `x` or `y`, nor animate them: `INPUT_LAYOUT`. A child's size is its own: a rectangle's `w` and `h`, an image's given size, a text's measured size (its widest line and its number of lines, with `wrap_width` when set).
- **Layout of a `row`.** Children are placed from the left edge of the content box, each after the previous one plus `gap`. Across the line they are placed by `align`: at the top, centered or at the bottom of the row's height. A `column` is the same with the axes exchanged.
- **Size of a container.** Along the line: `w` when given, otherwise the sum of the children plus the gaps plus the padding. Across the line: `h` when given, otherwise the largest child plus the padding.
- **Overflow is an error, not a surprise.** When the content is larger than a given `w` or `h`, the frame command reports `INPUT_LAYOUT` with both numbers. This is checked when the frame is planned, because a child's size can change with animation; the message names the scene, the container and the time.
- **Animation of a container:** `x`, `y`, `opacity`, `scale`, `radius`. A child may animate `opacity`, `scale` and its own size; a child's `scale` scales it in place around its center and does not move its neighbors.
- **Drawing.** The container's own background and radius first, then its children in order. The container's own `scale` applies to its background only: the children are not scaled by their container.
- **Measuring text.** Sizes of text come from shaping, which lives in the raster module. The core defines a trait `TextMeasurer` with one method, `measure(&TextOp) -> (f64, f64)`, the width and the height of the laid-out text. `plan` takes a measurer; the renderer implements it. Planning a timeline without containers does not need one.

### 12.4 Text rotation

`rotation` becomes animatable on text, around the anchor, as it already is on rectangles.

### 12.5 Colored glyphs

Fonts with color glyphs are not reliably rendered in this stage: the shaping library returns color glyph data in two forms and the renderer handles one of them. A monochrome symbol font is tested instead, and the limit is stated in the README.

### 12.6 Build for the browser

The core must still compile for `wasm32-unknown-unknown`; from this stage on a script checks it and CI runs the script.

## 13. Stage 3 details: terminal recordings and charts

Added on 2026-12-23. Sections 1 to 12 still hold; this section makes the two input layers precise. The plan that worked them out, with the sources read and cited that day, is `docs/superpowers/plans/2026-12-23-reel-inputs.md`.

### 13.1 Terminal scenes without screen recording

A `terminal` item draws a styled terminal window whose content is a recorded session. The window is geometry the timeline owns: a rounded rectangle with a title bar, three traffic-light dots, an optional title text, a padded screen area, and a block cursor that blinks on a declared period (`cursor_blink`, seconds; `0` = steady). The content comes from a file named like an image is, read by the binary, never by the core.

- **Sources.** `source = "session.cast"` — asciicast v2 — or `source = "demo.tape"` — a VHS tape.
- **asciicast v2 only.** The header line must be a JSON object with `"version"` = 2, `width` and `height`; `version` = 3 is refused (`INPUT_TERMINAL_FORMAT`) because v3 is not a small difference: relative intervals instead of absolute event times, `term: { cols, rows }` instead of `width`/`height`, no `duration`, and an exit event. The event lines are `[time, code, data]`; `"o"` (output) feeds the model, `"i"` (input) is ignored (the tty's own echo arrives as `"o"`), `"m"` (marker) and `"r"` (resize) are ignored, and unknown codes are ignored, as the format tells players to do. The window's columns and rows come from the item's box and font, never from the header.
- **The model is lines, not an emulator.** Printable characters append at the cursor; `\n` ends the line; a lone `\r` returns the cursor to the line's first column, so `\r`-driven progress lines overwrite; `\b` steps back. ANSI escapes are consumed; SGR (`…m`) is honored for bold, default, 3-bit, 16-color, 256-color and 24-bit foregrounds and backgrounds, and reset. Every other escape sequence — cursor addressing, alternate screen, scroll regions, window titles — is consumed and ignored. The window shows the last lines that fit its height.
- **The tape subset.** A `.tape` runs against a line-based prompt model, not a shell: `Type "…"` echoes (with `\n` committing lines — the output the tape itself types), `Enter`, `Space`, `Backspace [n]`, `Sleep <time>` (`0.5`, `100ms`, `2s`, `1m`), `Ctrl+C` (`^C`, new prompt), `Ctrl+L` (clears the screen), `Hide`/`Show` (the commands between run at zero visible time, the way VHS's captured video jumps), repeat counts (`Enter 2`), per-command `@<time>`, and `Set` for `FontSize`, `Width`, `Height`, `Theme` (JSON `{ "fg", "bg", "palette" }` only — a named theme is refused), `TypingSpeed`, `LineHeight`, `Padding`, `CursorBlink`. Each key costs the typing speed, VHS's default of 50 ms. A tape that needs a real shell is refused with `INPUT_TERMINAL_UNSUPPORTED` naming the command and the tape line: `Output`, `Require`, `Wait`, `Source`, `Screenshot`, `Copy`, `Paste`, `Env`, `Set Shell`, every arrow, `Tab`, `Escape`, `Delete`, `Insert`, `Home`, `End`, `PageUp`, `PageDown`, `ScrollUp`, `ScrollDown`, `Alt`/`Shift` chords, and any `Ctrl` but C and L. The prompt string is the timeline item's `prompt` field (empty hides it), not a tape setting.
- **Colors.** The cast header's `theme.palette`, when present, seeds the ANSI palette; otherwise the standard 16-color xterm palette. The item's `background`, `foreground` and `chrome` colors win for the window itself. The title text is the item's `title`, else the cast header's `title`, else its `command`.
- **Session time.** The session plays from the item's scene start; `start = <seconds>` begins that many seconds into the session (default 0). A session longer than the scene is cut off; a scene longer than the session holds its last screen.

### 13.2 Chart blocks

A `chart` item draws a chart from a JSON file named like an image, following the same by-reference rule as fonts and images. The spec takes `type`, `data` (array of row objects), `encoding.label` / `encoding.value` / `encoding.series`, and `options.unit` from ztd-charts' JSON spec, and adds `options.stack`, `options.area`, `options.decimals`, `options.max`, `options.hole` (donut hole as a fraction of the radius, 0 to 1), `options.better` (`"up"` or `"down"`, which delta sign is good), and `options.colors` (hex list). Kinds: `bar` (grouped; stacked with `options.stack`), `line` (with an optional area fill), `donut`, `stat` (one `data` object: `label`, `value`, optional `delta` and `note`).

- **Reveal.** `reveal` is an animatable property of `chart` items only: a track of fractions 0 to 1, first key at t = 0, the existing easing and named animations. Bars grow, the line draws through the revealed fraction, the donut sweeps, the stat counts up through the formatter. A value outside 0 to 1 is `INPUT_ITEM_GEOMETRY`.
- **Numbers exactly.** The formatter prints the shortest text that reads back as the given number, or fixed `options.decimals` when given. No thousands separators, no adaptive precision; at reveal = 1 the screen carries the data.
- **Chart text.** The item's `font` and base `size` draw the labels; `color` is the label ink, `grid` the grid-line color.
- **Errors.** No series (or none with numbers), a value that is not a number, a negative `hole`, a stat without a value: `INPUT_ITEM_GEOMETRY`, located at the item. Unreadable JSON: `INPUT_CHART_UNREADABLE`. Parsed but the wrong shape: `INPUT_CHART_FORMAT`. Missing file: `INPUT_CHART_MISSING`.

### 13.3 The MCP server

No new tool. The layers are timeline content: `validate_timeline` and `render_frame` already load and report them, and the `tools/list` budget stays as it is.

### 13.4 Testing

Golden frames as in section 7: one terminal frame and one chart frame per platform, byte-identical. The formatter, the ANSI model, the tape interpreter and the chart layout carry unit tests; the new error codes carry validator tests in the `bad-*.toml` fixture style. The benches report the three budgets of section 8 (`cargo bench -p reel-core --bench inputs`).
