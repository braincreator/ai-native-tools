---
name: reel
description: Render video from a declarative timeline file (TOML) — validate a timeline, preview one frame, draw a labelled contact sheet, or render an MP4.
---

# reel: timeline-as-code video

Write a timeline TOML (`[output]` size and fps; `[fonts]`, `[palette]`; `[[scenes]]` with `text`, `rect`, `image` items, `row`/`column` containers, keyframes), then run one command:

- `reel validate timeline.toml --json` — every rule at once; the envelope lists scenes with start and duration, or errors with code, line and hint.
- `reel frame timeline.toml --at 1.5 --scale 0.25` — one frame as a PNG; `--scale` is the cheap look.
- `reel contact-sheet timeline.toml --scale 0.25` — the whole video as one labelled grid.
- `reel render timeline.toml --out video.mp4` — the timeline as H.264 (needs ffmpeg); an edit re-renders only the changed scene.
- `reel schema` — JSON Schema of the timeline file (`--validate`, `--frame`, `--sheet`, `--render` for the results).

Mistakes agents make most:

1. A child of a `row` or `column` sets `x` or `y`: children are placed by the container, and only the container has a position (`INPUT_LAYOUT`).
2. A percent like `"50%"` on `opacity` or `scale` keyframes: they take a plain number; percents are for `x`, `y`, `w`, `h` (`INPUT_UNIT`).
3. `--scale 2`: it is a fraction of the output size, above 0 and at most 1 (`INPUT_TYPE`).

Paths in the file are relative to the timeline file. `--json` prints one envelope with `result` or `errors`; plain text mode prints a line for people. Every failure names a fix in its hint.
