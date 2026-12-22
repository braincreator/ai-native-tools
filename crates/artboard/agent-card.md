---
name: artboard
description: Check and export a declarative design file (TOML): nine lint rules on real geometry, resolved boxes in numbers, then SVG and PNG.
---

# artboard: 2D design as code

Write a design TOML (`[[frames]]` of `rect`, `text`, `image`, `group`, `row`/`column`/`grid`, `connector`), then run:

- `artboard lint design.toml --json` — every rule at once: overlap, canvas_overflow, text_overflow, missing_glyph, connector_crosses, contrast, spacing, off_grid, radius. Exit 1 on an error; `--strict` counts warnings.
- `artboard inspect design.toml --json` — every item's resolved box in numbers.
- `artboard svg design.toml` — one SVG per frame; `--frame <id>` for one file.
- `artboard png design.toml --scale 0.25` — a raster preview.
- `artboard schema` — JSON Schema of the file or of a command result.

Budgets, enforced on every `cargo test --workspace`: cold start of `lint` under 20 ms; on the 200-item design, `lint` and `svg` under 150 ms, `png --scale 0.25` end to end under 120 ms; `tools/list` under 6,000 characters.

Common mistakes:

1. A child of a `row`, `column` or `grid` sets `x` or `y`: the container places it (`INPUT_LAYOUT`).
2. `allow = ["overlap"]` without `reason`: the one-sentence why is required (`INPUT_ALLOW`).
3. Percent values never sit on a frame's `grid`: write pixels there.
4. A `grid` needs `columns`; `distribute = "evenly"` needs a size on the container (`INPUT_LAYOUT`).

Paths are relative to the design file; fonts are files the file names — no system fonts. `--json` prints one envelope; every failure carries its line and a hint.
