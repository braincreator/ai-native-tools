---
name: artboard
description: Check and export a declarative design file (TOML) — nine lint rules on real geometry, resolved boxes in numbers, then SVG and PNG.
---

# artboard: 2D and vector design as code

Write a design TOML (`[output]` size; `[vars]`, `[fonts]`, `[palette]`; `[[frames]]` of `rect`, `text`, `image`, `group`, `row`/`column`/`grid`, `connector` items), then run:

- `artboard lint design.toml --json` — every rule at once: overlap, canvas_overflow, text_overflow, missing_glyph, connector_crosses, contrast, spacing, off_grid, radius. Exit 1 on an error finding; `--strict` counts warnings too.
- `artboard inspect design.toml --json` — every item's resolved box in numbers; the look without a screenshot.
- `artboard svg design.toml` — one SVG per frame; `--frame <id>` for one file.
- `artboard png design.toml --scale 0.25` — a raster preview.
- `artboard schema --lint` — JSON Schema of the file (`--file`) or of a result (`--lint`, `--inspect`, `--svg`, `--png`).

Common mistakes:

1. A child of a `row`, `column` or `grid` sets `x` or `y`: the container places it (`INPUT_LAYOUT`).
2. `allow = ["overlap"]` without `reason`: the one-sentence why is required (`INPUT_ALLOW`).
3. Percent values never sit on a frame's `grid`: write pixels there.
4. A `grid` needs `columns`; `distribute = "evenly"` needs a size — a `w` on the row, an `h` on the column (`INPUT_LAYOUT`).

Paths are relative to the design file; fonts are files the file names — no system fonts. `--json` prints one envelope with `result` or `errors`, and every failure carries its line and a hint.
