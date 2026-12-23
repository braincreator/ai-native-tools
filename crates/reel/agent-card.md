---
name: reel
description: Render video from a declarative timeline file (TOML) — validate a timeline, preview one frame, draw a labelled contact sheet, or render an MP4.
---

# reel: timeline-as-code video

Write a timeline TOML (`[output]`; `[fonts]`, `[palette]`; `[[scenes]]` with `text`, `rect`, `image`, `terminal`, `chart` items, `row`/`column` containers, keyframes), then run:

- `reel validate timeline.toml --json` — every rule at once; scenes with start and duration, or errors with code, line, hint.
- `reel frame timeline.toml --at 1.5 --scale 0.25` — one frame as a PNG; `--scale` is the cheap look.
- `reel contact-sheet timeline.toml --scale 0.25` — the whole video as one labelled grid.
- `reel render timeline.toml --out video.mp4` — H.264 (needs ffmpeg); an edit re-renders only the changed scene.
- `reel schema` — JSON Schema of the timeline (`--validate`, `--frame`, `--sheet` for results).

Mistakes agents make most:

1. A child of a `row`/`column` sets `x`/`y`: the container places it (`INPUT_LAYOUT`).
2. A percent like `"50%"` on `opacity`/`scale`/`reveal` keys: plain numbers (`INPUT_UNIT`).
3. `terminal` source is a `.cast` (asciicast v2; v3 refused) or a `.tape`; a tape needing a real shell (`Output`, `Require`, arrows) is refused naming the line (`INPUT_TERMINAL_UNSUPPORTED`).
4. `chart` source JSON needs `data` rows and `encoding.value`; `reveal` keys are fractions 0–1, first at t = 0.

Paths are relative to the timeline; every failure names a fix. MCP: validate/frame/sheet/schema — the layers are timeline content, so no extra tool.
