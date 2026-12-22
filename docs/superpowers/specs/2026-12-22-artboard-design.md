# artboard: 2D and vector design kernel for AI agents

Date: 2026-12-22
Status: decided by the controller under the owner's delegation of 2026-12-22
Parent spec: `2026-12-21-ai-native-rust-portfolio-design.md`, section 10 (row `artboard`)
Siblings: `2026-12-21-reel-design.md`; MCP budget rule: `2026-12-22-mcp-servers-design.md`

## 1. What this is

`artboard` turns a declarative design file into vector graphics and checks the design before it is exported. Its user is an AI agent that writes the file, runs the checker, reads findings that carry the numbers, fixes the file and exports an SVG. The pictures are still images: a poster, a diagram, a card, a social image. No time, no animation — that is `reel`'s domain.

The landscape study of 2026-12-22 found no small headless pure-Rust 2D design kernel with a declarative language and a built-in layout checker. Agents compose such pictures today through closed platforms (Figma, Canva, Penpot), bridges to desktop editors (GIMP, Inkscape), or code plus screenshots (Playwright, satori, raw SVG with resvg), where one look at the picture costs from about 1,100 to 232,000 tokens per iteration depending on the source. The same study reports that models fail at spatial execution, not at judging it — overlaps, overflow, misaligned connectors, text leaving its box — and that the accepted cure is a deterministic geometric verifier. Three findings of that study shape this design. The properties a checker can verify without a model are overlap, containment, canvas overflow, alignment, spacing rhythm and grid, WCAG contrast, missing glyphs, text not fitting its box, and consistent corner radii. Browser rendering is not deterministic across hosts because of fonts, so `artboard` knows only the fonts the file names. Colour harmony is subjective, so it is never a rule.

The reference pattern is Sculta (3D), from the same study: a tiny binary, a declarative language with semantic selectors instead of indices, a deterministic lint that emits zero tokens when clean, a four-tool MCP server of about 900 tokens. `artboard` follows that pattern in two dimensions.

`artboard` is a sibling of `reel`. It shares with `reel` the two rendering dependencies, `tiny-skia` and `cosmic-text`, and, after a stage-one extraction, one shared crate for values, anchors, colours and text measuring (section 7.1). Its own part is the vector scene, the layout solver, the design language, the checker and the SVG emitter. A person uses `artboard` through the same file; there is no second format.

**Must beat** (parent spec, section 9): satori and screenshot pipelines, raw SVG with resvg, Typst (for poster-like output), GIMP and Inkscape bridges. The measured properties: tokens to reach a checked picture, cold start, determinism, and whether a broken design is reported without a screenshot (section 10).

## 2. Guarantees

1. **Deterministic within a build.** The same design file, the same fonts and images, and the same `artboard` build on the same platform give byte-identical SVG and byte-identical PNG. The discipline is `reel`'s (its design, section 2): golden files are committed per platform; byte equality across platforms is not promised and not tested, because rasterization and text shaping may differ in the last bit between CPUs. A missing golden directory skips the test with a notice that names the directory and the command that produces the files; it never skips silently.
2. **No system state.** Only the fonts and images the file names are used. System fonts are never loaded. A run without a browser and without host fonts is what makes the output reproducible where a screenshot pipeline is not.
3. **One file in, one answer out.** Every command follows `agent-contract`: one JSON envelope on stdout with `--json`, text otherwise, exit code by error class.
4. **All errors in one pass, all findings in one pass.** Validation reports every problem it can find; the checker reports every finding in a stated order, never only the first.
5. **The checked picture is the drawn picture.** The checker and the emitters read the same resolved layout tree. A rule measures the same boxes the SVG and the PNG are drawn from; there is no second geometry.
6. **Vector first.** The native output is SVG. The PNG is a preview produced by the same core from the same layout. PDF export is a later stage (section 11).

## 3. The design file

TOML. The same family as `reel`'s timeline: an agent that knows one reads the other. Paths are relative to the design file. Geometry is a number in pixels or a string with `%`, relative to the output size. There is no time anywhere in the file.

```toml
[output]
width = 1200
height = 1600

[vars]
product = "artboard"

[fonts]
sans = "fonts/Inter-Regular.ttf"
sans_bold = "fonts/Inter-Bold.ttf"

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
  anchor = "top_left"

  [[frames.items]]
  type = "rect"
  id = "card"
  x = 96
  y = 320
  w = 480
  h = 280
  radius = 16
  fill = "#161a22"
  stroke = { color = "muted", width = 1 }

  [[frames.items]]
  type = "column"
  id = "facts"
  x = 96
  y = 640
  w = 480
  gap = 16
  padding = 24
  radius = 16
  fill = "#161a22"

    [[frames.items.items]]
    type = "text"
    text = "Vector first"
    font = "sans_bold"
    size = 24
    color = "ink"

    [[frames.items.items]]
    type = "text"
    text = "One file, one picture, one checker."
    font = "sans"
    size = 16
    color = "muted"
    w = 400

  [[frames.items]]
  type = "connector"
  id = "link"
  from = "title"
  to = "card"
  route = "elbow"
  arrow = "end"
  stroke = { color = "accent", width = 2 }
```

The file above is the first committed fixture: `artboard lint poster.toml` must print `ok` on it (section 9).

### 3.1 What varies

| Dimension | How it is expressed |
|---|---|
| Fonts | Named entries in `[fonts]`, one TTF or OTF file each, as in `reel`; a text item names one with `font` and may list `fallback`, tried in order for characters the first font lacks |
| Text | `size` in pixels, `line_height` (default 1.2 × size), `color`, `align` (`left`, `center`, `right`), `w` (wraps at this width when given), `h` (the box height, checked by `text_overflow`) |
| Colors | `#rgb`, `#rrggbb`, `#rrggbbaa`, `[r, g, b]`, `[r, g, b, a]`, or a `[palette]` name; the parser is `reel`'s, moved to `layout-core` |
| Fill | A colour, or a linear gradient with `colors` and `direction`, as in `reel` |
| Geometry | `x`, `y`, `w`, `h` in pixels or percent; nine `anchor` positions as in `reel` (`top_left` default) |
| Items | `rect`, `text`, `image`, `group`, `row`, `column`, `grid`, `connector`; drawn in file order, later on top |
| Groups | `group` holds children that keep their own `x` and `y`, relative to the group's origin; the group's box is the union of its children; moving the group moves them all |
| Auto-layout | `row`, `column`, `grid` place their children; a child of an auto-layout item sets no `x` or `y` (section 3.3) |
| Connectors | `connector` joins two items by id, or two points; section 3.4 |
| Images | PNG or JPEG; `fit` is `stretch` (default), `contain` or `cover`; needs `w` or `h`, as in `reel` |
| Opacity | `opacity` on any item, 0 to 1, default 1 |
| Reuse | `[vars]` substitution and `[palette]` names, as in `reel` |
| Frame background | A colour, a gradient, or an image with `fit`, as in `reel`'s scene background |
| Silencing | `allow = ["<rule>"]` with `reason` on any item; section 6.4 |

### 3.2 Frames and items

- A document has one `[output]` (width and height, 1 to 8192) and one or more `[[frames]]`. A frame is one picture on that canvas: a poster and its diagram page live in one file. Each frame exports to its own SVG, named by its `id`.
- A frame's `id` is required and unique across the file. An item may carry an `id`, unique within its frame; a connector needs ids to name. A finding names an item by its id, or, when it has none, by its type and its position in file order (`text 3`).
- `background` is optional; without it the frame is transparent and the SVG has no background rect.
- `grid` is optional on a frame: a step in pixels for the `off_grid` warning (section 6.2).
- Nesting of items inside items is at most 8 deep, as in `reel`.

### 3.3 Auto-layout: `row`, `column`, `grid`

- `row` and `column` are `reel`'s containers (its design, 12.3) minus animation: children in a line with `gap`, `padding`, `align`, an optional background `fill` and `radius`. A child sets no `x` or `y`; its size is its own. Content larger than a given `w` or `h` is `INPUT_LAYOUT`, as in `reel`.
- `distribute = "evenly"` on a `row` or `column` with a given size spreads the children so the gaps between them are equal and the outer children touch the padding. It replaces `gap`.
- `grid` places its children row-major in `columns` columns (required), with `gap`, `padding`, an optional `row_h` (a fixed row height; default the tallest child of the row) and `align` for the last, partial row. Column width is the content width divided by `columns`.
- Text in an auto-layout item is measured by shaping (the shared measurer, section 7.1): its box is its widest line and its line count, wrapped at the width the container gives it.

### 3.4 Connectors

- `connector` draws a line with a `stroke` (required). Two forms. Free: `x1`, `y1`, `x2`, `y2`, in pixels or percent. Bound: `from` and `to`, the ids of two items; the endpoints are computed from the items' boxes at layout time, so a bound connector cannot dangle or point at the wrong place — the misaligned-connector failure the study reports is made impossible by construction instead of only reported.
- A bound connector joins the centres of the two boxes and is trimmed where it crosses each box's edge, keeping `gap` pixels (default 0) from that edge. `route` is `straight` (default) or `elbow`; the elbow runs along the axis of the larger delta first, so its shape is a function of the boxes alone. `arrow` is `none` (default), `end`, `start` or `both`.
- `from` or `to` naming no id is `INPUT_REF_UNKNOWN`. Connectors never take part in the `overlap` rule; a connector that passes through an item it does not connect is the `connector_crosses` rule (section 6.2).

### 3.5 Variables

`[vars]` holds strings; `${name}` is replaced in `text` and in image and background `path`s, as in `reel`. An unknown name is `INPUT_VAR_UNKNOWN` that names the variable.

## 4. Commands

| Command | Purpose | Output |
|---|---|---|
| `artboard lint <file> [--json] [--strict]` | Parse, resolve, validate, lay out, check | Text: `ok`, or one line per finding. JSON: the report of section 6.5. Exit 1 when an error finding exists; `--strict` makes warnings exit 1 too |
| `artboard inspect <file> [--frame <id>] [--json]` | The resolved geometry in numbers — the agent's look without a screenshot | Per frame, every item's id, type and box (x, y, w, h); a text's line count |
| `artboard svg <file> [--frame <id>] [--out <path>] [--force]` | The native export | With `--frame`, one SVG file; without, one SVG per frame in the `--out` directory (default: the file's directory), named `<frame-id>.svg` |
| `artboard png <file> [--frame <id>] [--scale <fraction>] [--out <png>] [--force]` | A raster preview through the same core | The PNG file; `--scale` is a fraction above 0 and at most 1, as in `reel` |
| `artboard schema [--file \| --lint \| --inspect \| --svg \| --png]` | JSON Schema of the design file or of a command's result | The schema |
| `--help`, `--version` | As in every tool of this repository | |

An existing `--out` file is never overwritten without `--force` (`INPUT_OUT_EXISTS`). A `--frame` that names no frame is `INPUT_FRAME_UNKNOWN`.

## 5. Errors

Each error carries `code`, `message`, `location` (file, line, column from the TOML span) and `hint`, as in `reel`. All codes start with `INPUT_`; a failure inside the tool uses the contract's `TOOL_` class. The generic located-error machinery is shared (section 7.1), so this table is the whole surface.

| Code | Condition | Hint says |
|---|---|---|
| `INPUT_TOML` | The file is not valid TOML | The parser message and position |
| `INPUT_TYPE` | A value has the wrong type or form | The expected form, with an example |
| `INPUT_UNKNOWN_KEY` | A key no table defines | The closest known key, when one differs by a small edit |
| `INPUT_DUPLICATE_ID` | Two frames, or two named items of one frame, share an `id` | Which lines |
| `INPUT_OUTPUT` | `width` or `height` is zero or above 8192, or there is no frame | The allowed range |
| `INPUT_FONT_MISSING` | A font file does not exist | The path as resolved |
| `INPUT_FONT_UNREADABLE` | A file is not a font | To check the file format |
| `INPUT_FONT_UNKNOWN` | `font` or `fallback` names no entry of `[fonts]` | The known names |
| `INPUT_COLOR` | A colour string or array is malformed | The accepted forms |
| `INPUT_IMAGE_MISSING` | An image file does not exist | The path as resolved |
| `INPUT_IMAGE_UNREADABLE` | A file is not a PNG or JPEG | The accepted formats |
| `INPUT_ITEM_GEOMETRY` | A size is negative, an image has neither `w` nor `h`, a connector has neither endpoints nor `from`/`to`, or a value is not finite | The rule broken |
| `INPUT_LAYOUT` | A child of `row`, `column` or `grid` sets `x` or `y`; container content exceeds a given size; nesting is deeper than 8 | What to change |
| `INPUT_REF_UNKNOWN` | A connector's `from` or `to` names no `id` of its frame | The known ids |
| `INPUT_ALLOW` | `allow` names an unknown rule id, or `reason` is missing or empty | The rule ids; to write one sentence saying why |
| `INPUT_VAR_UNKNOWN` | `${name}` names no entry of `[vars]` | The known names |
| `INPUT_FRAME_UNKNOWN` | The `--frame` of a command names no frame | The known frame ids |
| `INPUT_OUT_EXISTS` | The `--out` file already exists | To pass `--force` or choose another path |
| `INPUT_OUT_WRITE` | The `--out` file cannot be written | To check that the directory exists and is writable |

Validation stops at the first class that makes later checks meaningless: a file that does not parse yields only `INPUT_TOML`. Nothing is laid out, checked or exported from a file that has errors.

## 6. The checker

### 6.1 When it runs

`lint` is the point of the tool; it is what the alternatives do not have. It runs after `validate` and `layout`, so it measures the same absolute boxes the emitters draw (guarantee 5). A file with `INPUT_` errors never reaches the rules; its errors are reported as in section 5, exit 1. A rule reads only what the layout tree holds — boxes, colours, shaped line counts, font coverage — never rendered pixels; that is what makes it cost almost nothing where a screenshot costs thousands of tokens. The rule set is fixed and versioned: the report carries `rules_version`, and a new rule or a changed threshold bumps the version. The set is deliberately thin: it covers what the study lists as computable without a model, and nothing that needs taste. Colour harmony, named subjective by the study, is not a rule.

### 6.2 The rules (rules_version 1)

Every message names the involved items and carries the measured numbers; every rule has a hint. An error means the picture is objectively broken; a warning is a craft issue.

| Rule | Severity | Fires when | Message, with the numbers | Hint says |
|---|---|---|---|---|
| `overlap` | error | The boxes of two drawn items intersect and neither descends from the other | `items `card` and `badge` overlap by 1204 px² in frame `poster`` | separate the items, or silence the pair with `allow = ["overlap"]` and a reason on one of them |
| `canvas_overflow` | error | An item's box reaches past its frame's edge | `item `title` leaves the frame by 14.2 px on the right` | move the item inside, or enlarge `[output]` |
| `text_overflow` | error | The shaped text needs more height than the item's `h` | `text `body` needs 96 px (4 lines) but its box is 72 px` | shorten the text, lower the size, or enlarge the box |
| `missing_glyph` | error | A character has no glyph in the item's font or its `fallback` | `2 characters have no glyph in `sans` in text `note`, first '☃' (U+2603)` | add a font that has them under `[fonts]` and name it in `fallback` |
| `connector_crosses` | error | A connector's route passes through an item it does not connect | `connector `link` crosses item `facts`, 24 px of it inside` | move the items apart, or change `route` |
| `contrast` | warning | Text against its effective background is below the WCAG ratio for its size class: 4.5:1, or 3:1 for large text | `text `caption` on `card` has contrast 3.2:1, needs 4.5:1` | lighten or darken one of the two colours |
| `spacing` | warning | Siblings aligned on one axis (same `x` and `w`, or same `y` and `h`) have unequal gaps between consecutive boxes, more than 1 px apart | `items `a`, `b`, `c` stack with gaps 12 px and 20 px` | place them in a `column` with one `gap`, or even the positions out |
| `off_grid` | warning | An item's `x` or `y` is a pixel value that is not a multiple of the frame's `grid` step | `item `card` sits at x = 101, off the 8 px grid` | snap to 104, or remove `grid` from the frame |
| `radius` | warning | Sibling `rect` items of one container use different corner radii | `items `card` and `tile` use radii 16 px and 8 px` | use one radius for siblings |

Nine rules: five errors, four warnings.

### 6.3 What the rules measure

- Boxes are axis-aligned bounding boxes of resolved geometry. Rotation and effects do not exist (section 13), so the boxes are exact. Edges that touch (zero area) do not overlap; the tolerance against float noise is 0.01 px².
- `overlap` exempts an item and its descendants, and exempts connectors as subjects of any pair. A `group` draws nothing: its children are checked individually, and the group's union box is not. A badge on a card is the intended use of `allow`, not a hole in the rule.
- `contrast` uses the WCAG relative-luminance formula on the text colour against the effective background: the topmost opaque fill behind the text's box in draw order; translucent fills composite over what is beneath them; a gradient is sampled at the centre of the text's box. Text on an image is not checked; that gap is stated here and in the report's notes. Large text is size at least 24 px, or bold at least 18.66 px.
- `missing_glyph` reads the font database's coverage of each character in the named font and then the fallbacks, in order. The exact coverage query of `fontdb` is not verified; if it does not expose one, the check shapes the text and looks for the notdef glyph. Either way the rule is exact for the fonts the file names.
- `spacing` and `off_grid` read resolved boxes; `off_grid` checks pixel values only, never percents.

### 6.4 Silencing a rule: `allow` and `reason`

Any item may carry `allow = ["overlap", "off_grid"]` — a list of rule ids — and `reason`, a non-empty sentence. The reason is required; without it, `INPUT_ALLOW`. For `overlap`, the pair is silenced when either item allows the rule; for the other rules, the item allows for itself. A silenced finding does not appear as a finding; the report counts it under `suppressed`, so a silenced rule stays visible as a number. An `allow` naming an unknown rule id is `INPUT_ALLOW`.

```toml
  [[frames.items]]
  type = "rect"
  id = "badge"
  x = 504
  y = 336
  w = 64
  h = 32
  radius = 8
  fill = "accent"
  allow = ["overlap"]
  reason = "the badge sits on the card's corner on purpose"
```

### 6.5 The report

Text mode prints nothing but `ok` when clean — the zero-token answer of the Sculta pattern. Otherwise one line per finding, `SEVERITY rule: message`, then `  hint: ...`, sorted by frame in file order, then by the file position of the first involved item, then by rule id; the order is stated here so two runs sort alike. With `--json`, the envelope's result is:

```json
{
  "rules_version": 1,
  "clean": false,
  "notes": ["text on an image is not checked by contrast"],
  "suppressed": { "overlap": 1 },
  "findings": [
    {
      "rule": "canvas_overflow",
      "severity": "error",
      "frame": "poster",
      "items": ["title"],
      "message": "item `title` leaves the frame by 14.2 px on the right",
      "hint": "move the item inside, or enlarge [output]"
    }
  ]
}
```

Exit codes: 0 when clean or warnings only; 1 when an error finding exists, or, with `--strict`, when any finding exists, or when the file has `INPUT_` errors. An error finding means the file is not acceptable, which is the contract's wrong-input class.

## 7. Architecture

```
artboard.toml ─▶ parse ─▶ resolve ─▶ validate ─▶ layout ─┬─▶ lint ────▶ report
   (TOML)      (raw     (vars,    (every     (absolute  ├─▶ emit ────▶ SVG
               types)   palette,  rule,      boxes per └─▶ raster ───▶ PNG
                        fonts)   all        frame)
                                 errors)
```

- **Core does no input or output**, as in `reel`. `parse` takes a `&str` into raw types with `#[serde(deny_unknown_fields)]`; `layout` resolves percents, measures text, runs the auto-layout and the connectors, and produces the absolute boxes per frame — the one geometry everything downstream reads.
- **`lint`** is a pure function from the layout tree to the report. **`emit`** writes SVG. **`raster`** draws the same tree with tiny-skia and cosmic-text. The PNG is a preview of the same geometry, not a second implementation.
- **Crates.** `crates/artboard-core` holds parse, resolve, validate, layout, lint, emit, raster, and builds for `wasm32-unknown-unknown` as `reel-core` does. `crates/artboard` is the CLI; the MCP binary `artboard-mcp` lives there behind a crate feature `mcp`, off by default (section 8).

### 7.1 What `artboard` shares with `reel`, and what is its own

**Shared from the start:** the two rendering dependencies, `tiny-skia` 0.12.0 and `cosmic-text` 0.19.0, verified by `reel`'s probe of 2026-12-21. The two tools therefore shape and draw text the same way.

**Extracted by stage 1 of the plan: `crates/layout-core`, out of `reel-core`.** It holds the four pieces both tools need and must not duplicate: the value parser (pixels and percent), the anchor logic, the colour parser, and the text measurer — the `TextMeasurer` trait with its cosmic-text implementation and the closed font database built by `FontSystem::new_with_locale_and_db` (`reel`'s design, section 9). The generic located-error helpers of `reel-core`'s `error.rs` (`line_column`, `at`, `in_file`, the classified `parse`) move into `agent-contract` behind a `toml` feature, because both cores need them and the parent spec reserves `agent-contract` for exactly this shared kit. The extraction is the first task of the plan. Its gate: `reel`'s whole test suite passes and its golden frames stay byte-identical — a pure code move, no behaviour change, the same dependency versions, `reel`'s budgets untouched.

**`artboard`'s own:** the vector scene tree (frames, items, groups), the layout solver (auto-layout, grid, distribution, connectors), the design language and its schema, the checker and its versioned rules, and the SVG emitter. `reel` keeps its timeline, plan and raster untouched.

## 8. The MCP server

The budget rule of `2026-12-22-mcp-servers-design.md` applies unchanged: at most six tools per server, and the JSON of `tools/list` under 6,000 characters; a test asserts both. The server is `artboard-mcp`, over stdio, behind the `mcp` feature; the `artboard` crate declares `rust-version = "1.88"` for it, as the shared spec requires. Paths resolve as the CLI does; a tool that writes a file writes to a session directory unless `out` is given, and never overwrites without `overwrite`; an error is returned as `CODE: message — hint`, the same code the CLI would exit with. Each output is the JSON the CLI returns in its envelope's `result`.

| Tool | Input | Output |
|---|---|---|
| `lint_design` | `file: path` | `ok` with `rules_version`, or the findings of section 6.5 |
| `inspect_geometry` | `file`, `frame?: string` | Every item's id, type and box; text line counts |
| `export_svg` | `file`, `frame?: string`, `out?: path` | Path or paths, count, byte sizes |
| `render_png` | `file`, `frame?: string`, `scale?: number` (0 < scale ≤ 1), `out?: path` | Path, width, height |
| `artboard_schema` | `command?: "file" \| "lint" \| "inspect" \| "svg" \| "png"` | The JSON Schema |

Five tools, one below the cap. The descriptions are two to four sentences each and the input schemas are flat objects; by comparison with `reel`'s four-tool server, the `tools/list` JSON is estimated at about 4,000 characters. The test asserts the 6,000 limit; the real number is recorded once the server exists.

## 9. Testing

- **Golden SVG and PNG.** Committed reference files per platform for the fixture designs, compared byte by byte, within one build on one platform (`reel`'s rule). A missing reference directory skips with a notice that names the directory and `ARTBOARD_UPDATE_GOLDEN=1 cargo test -p artboard --test golden`; CI offers the files it renders as an artifact for committing.
- **Determinism.** Two exports of one file, identical bytes, for SVG and for PNG.
- **The checker.** One fixture per rule that fires it, asserting rule id, severity and the numbers in the message, and a clean twin beside each fixture. A test walks the rule registry and fails when a rule has no fixture. A test silences every rule with `allow` and `reason` and asserts that the finding disappears and `suppressed` grows; a reason-less `allow` is `INPUT_ALLOW`.
- **Geometry property tests** (proptest): every anchor places the box where the formula says; percent and pixel forms agree for equivalent inputs; `row` and `column` children never overlap and fit the container; `grid` children land in their cells; a bound connector's endpoints lie on its items' edges within `gap`.
- **Parser fuzzing:** no panic on arbitrary bytes.
- **Conformance:** every command's `--json` output passes `agent_contract::conformance`; the MCP budget test (under 6,000 characters, at most six tools).
- **The extraction guard** (stage 1): `reel`'s full suite and its golden frames are byte-identical after the move to `layout-core`.

## 10. Budgets

Targets, not measurements, enforced in CI once the `ship` check stage exists. The 200-item design is a committed fixture produced by a script, so every number below names the same input; measurements follow the honesty rules of the parent spec, section 9 (same machine, same inputs, warm-up and repetition counts stated, results in the `agent-contract` format).

| Property | Budget |
|---|---|
| Cold start of `artboard lint` on the small fixture | 20 ms |
| `artboard lint` on the 200-item design | 150 ms |
| `artboard svg` on the 200-item design | 150 ms |
| `artboard png --scale 0.25` on the 200-item design, end to end | 120 ms |
| `tools/list` JSON of the MCP server | under 6,000 characters |

The overlap check is quadratic in the item count in its simple form; if 150 ms does not hold at 200 items, the fix is a sort by x and a sweep, not a weaker rule. Text shaping dominates the lint and the SVG export alike, which is why both carry the same budget.

**The comparison stage** measures `artboard` against the analogues named in section 1, with exact versions recorded at measurement time:

| Analogue | Measured properties |
|---|---|
| satori (HTML and CSS to SVG) | Tokens of the input needed for the same poster; cold start of a Node process; whether anything is checked (nothing is) |
| Screenshot pipeline (code, then a browser screenshot) | Cold start including a browser launch; tokens per iteration, from about 1,100 to 232,000 per the study; determinism across hosts, which host fonts break |
| Raw SVG with resvg | Tokens of hand-written SVG for the same poster; whether anything is checked (nothing is) |
| Typst | Cold start and compile for a poster-like page; it occupies declarative-to-PDF/SVG for documents, per the study, and checks none of these rules |
| GIMP and Inkscape bridges | Launch time of a desktop editor; no schema, no structured errors, no determinism guarantee |

## 11. Implementation facts

- **Inherited from `reel`'s probe of 2026-12-21, which `artboard` does not repeat:** the closed font database (`FontSystem::new_with_locale_and_db` on a `fontdb::Database` filled by `load_font_data` — the only constructor used, because `new()` loads every system font); shaping through `Buffer::set_text` with `Shaping::Advanced` and `shape_until_scroll`, glyphs drawn from `SwashCache::get_image`; `FontSystem`, `SwashCache` and `Buffer` are `Send + Sync`; `tiny-skia` 0.12.0 has no rounded-rectangle builder, so the path is built from four lines and four cubic curves; `Pixmap` stores premultiplied RGBA, demultiplied before PNG encoding; `toml` 1.2.3 exposes `message()` and `span()`, and line and column are computed from the span. Versions pinned: `toml` 1.2.3, `tiny-skia` 0.12.0, `cosmic-text` 0.19.0, `png` 0.18.1, `serde` 1.0.230. All compile for `wasm32-unknown-unknown` with default features.
- **The SVG emitter is hand-written**, no crate: the element order and the number formatting stay ours, so the output is byte-identical within a build. Numbers print with a fixed precision; text is written as positioned `<text>` runs with the font-family name and explicit coordinates. A viewer without the named fonts draws the file differently; the pixel truth is the PNG — the same caveat class as `reel`'s cross-platform pixels.
- **Text as paths** (for viewers without the fonts) is a later stage: the outlines would come from `swash`, already in `cosmic-text`'s dependency tree; the exact API is not verified.
- **PDF export** is a later stage. Candidate crates, named now and decided then: `svg2pdf` (from the Typst project), `printpdf`, `lopdf`. Their current APIs and licences are not verified.
- **Fonts strain the tiny-binary promise** — the study names this risk. `artboard` ships no fonts; the file names them, as `reel` does. The binary stays small; the font files are the user's.
- **WCAG contrast** is computed with the exact relative-luminance formula; the thresholds are 4.5:1 and 3:1.
- **Crate names on crates.io** (`artboard`, `artboard-core`) are not verified.

## 12. Order of work

Each stage is its own plan and produces a working tool.

1. **Extract `crates/layout-core` from `reel-core`**, and the located-error helpers into `agent-contract` behind a `toml` feature. Gate: `reel`'s suite green, golden frames byte-identical, budgets unchanged. Nothing of `artboard` exists yet.
2. **Core, stage 1.** Parse, resolve, validate, layout for `rect`, `text`, `image`, `group`, `row`, `column`, and free and bound `connector`; commands `inspect`, `svg`, `png`; goldens for SVG and PNG; parser fuzzing. A working exporter.
3. **The checker.** The nine rules of section 6, `allow` with the required `reason`, the JSON report, `--strict`, one fixture per rule. A working checker; the tool's reason to exist.
4. **`grid` and `distribute = "evenly"`.**
5. **MCP server**, five tools, with the budget test.
6. **Grammar file** for constrained decoding, generated from the same schema `artboard schema` prints; the WASM check script in CI.
7. **Benchmarks and comparisons** against the analogues of section 10, results files in the `agent-contract` format, charts through a `reel` template.
8. **Later stages, each its own plan:** PDF export (the crate decided then), text as paths, fonts embedded in the SVG.

## 13. Not in scope

Time and animation — `artboard` is still images, and motion is `reel`'s whole subject. Rotation and effects (shadows, blur, blend modes): without them every checked box is axis-aligned and every rule is exact. Arbitrary path items, Bézier editing, boolean shape operations, text on a curve. Radial gradients. Auto-layout wrap (a row that continues on a second line). Components or symbols, reuse beyond `[vars]` and `[palette]`. Importing Figma or SVG files. A GUI, a server, collaboration. GPU rendering.
