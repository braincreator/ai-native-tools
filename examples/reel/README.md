# reel examples

Five timelines that double as documentation for [reel](../../README.md#reel):
the first is the repository's showcase video; the other four are small files
that each demonstrate one slice of the format. Every number any timeline puts
on screen is a number from the committed results files under
[benches/results/](../../benches/results/), quoted exactly, with the
measurement's conditions in the small print of the card that shows it. No
timeline shows a comparison against a tool that was not measured. The demo
run counts in `terminal.toml`'s charts are the fictional session's own story,
not measurements, and its one measured number — reel's first frame — carries
the same source and conditions as the showcase's cards.

## The timelines

### `terminal.toml` — terminal recordings and charts

38 s at 1920x1080, 30 fps, five scenes: a title; the recorded session — a
hand-written [asciicast v2](sessions/harness-session.cast) file played in a
styled terminal window (`start = 30` cuts into the recording, the cast's own
timestamps decide what is on screen); the [VHS tape](sessions/harness-setup.tape)
the prompt model itself types (typing, sleeps, a hidden-then-shown block, an
embedded output line); a grouped bar chart growing in on `reveal` keyframes;
and a stat counting up to reel's committed first-frame number beside a donut
of the session's cache split. The chart specs are small JSON files under
[charts/](charts/), named by reference the way images and fonts are.

### `showcase.toml` — the showcase video

55 s, 1920x1080, 30 fps, seven scenes: a title; one scene per tool — reel,
brain-rt, artboard, agent-contract + layout-core, ship — each with a short
claim, its measured numbers against their budgets, and the source and load
conditions in small print; and a closing card with the install and run hints
from the README. The file uses the format the way a real project would:
`[palette]` and `[vars]`, named animations (`fade_in`, `rise`, `card_in`) and
inline keyframes with a hold-then-fade, `row` and `column` containers (the
data cards, the stage chips, the dashboard row), a gradient background per
scene, and an `image` layer carrying a real picture — the committed dashboard
fixture rendered by `artboard png` (see `assets/`).

Two of brain-rt's four budgets are misses (2.75 µs against 1 µs; 140.166 µs
against 50 µs). The video shows them as misses, in amber, because that is
what the committed file records.

### `hello.toml` — the smallest useful timeline

2.5 s at 960x540: one scene, one text, one named `fade_in`. The file to copy
when starting: `[output]`, one `[vars]` entry, one font, a `[palette]`, one
animation, one scene.

### `data-cards.toml` — containers as a dashboard slide

6 s at 960x540: a `column` of two `row`s, each `row` two card `column`s of
given size — so text that did not fit would be an `INPUT_LAYOUT` error, not a
surprise. The cards carry reel's four committed measurements; the small print
carries their source and load.

### `title-sequence.toml` — what keyframes can say

7.5 s, two scenes with a hard cut: rise-hold-fade-out on text (all `y` keys in
percents), a rule that wipes out and back (all `w` keys in pixels, center
anchor), a staggered hold-then-fade on the subtitle, and `animate` versus
inline `keys`. The first keyframe of every property sits at `t = 0`.

## Commands

From the repository root (the paths in the files are relative to the files,
so the directory works from anywhere):

```sh
cargo build --release -p reel      # the `reel` binary; ffmpeg on the PATH for render

reel validate examples/reel/showcase.toml --json
reel frame examples/reel/showcase.toml --at 9 --scale 0.25 --out /tmp/look.png
reel contact-sheet examples/reel/showcase.toml --scale 0.25 --out showcase-sheet.png
reel render examples/reel/showcase.toml --out showcase.mp4
```

`cargo test --workspace` runs `crates/reel/tests/examples.rs`, which validates
every `examples/reel/*.toml` and renders one quarter-size frame of each, so
the examples cannot rot.

## Rendered artifacts, committed

`showcase.mp4` (1.45 MB), `showcase-sheet.png` (288 KB, 21 tiles at quarter
size) and `stills/` (six full-size PNG frames: the title, one per tool scene)
are committed so the README can link them. The same `reel` build on this
platform renders this timeline byte-identically; across platforms the last
bit of the rasterization may differ, so treat them as this machine's output.

## How long the renders took, and the load on the record

Rendered on the same machine as the committed results files (Apple M4 Max,
16 cores), on 2026-12-23, with the release build. The one-minute load average
read 39 to 55 through the whole session — over half the cores and over the
core count — so **every wall time below is untrusted** by the same rule the
benchmark gate applies; they are recorded anyway, with the readings, because
an honest number under load still says the shape of the cost. The committed
measurement of `reel` itself is the trusted one, in
[benches/results/reel/2026-12-23-apple-m4-max-low-load.json](../../benches/results/reel/2026-12-23-apple-m4-max-low-load.json).

| Command | Wall time | Load (1 min, of 16 cores) |
|---|---|---|
| `reel render showcase.toml --out showcase.mp4` (1650 frames, 7 scenes encoded) | 8.746 s | 48.85 before, 46.94 after — untrusted |
| `reel render showcase.toml` again, everything cached (`7 scenes cached, 0 encoded`) | 0.01 s | 39.12 — untrusted |
| `reel contact-sheet showcase.toml --scale 0.25` (21 tiles) | 0.095 s | 44.05 both readings — untrusted |
| `reel frame showcase.toml --at 9` (one full-size still) | 0.04 s | 39.12 — untrusted |
| `reel render hello.toml` (75 frames) | 0.14 s | 39.83 before, 51.57 after — untrusted |
| `reel render data-cards.toml` (180 frames) | 0.29 s | 39.83 before, 51.57 after — untrusted |
| `reel render title-sequence.toml` (225 frames) | 0.35 s | 39.83 before, 51.57 after — untrusted |
| `reel render terminal.toml` (1140 frames, 5 scenes encoded, the input layers) | 5.42 s | 14.94 both readings — untrusted |
| `reel contact-sheet terminal.toml --scale 0.25` (15 tiles, the input layers) | 0.069 s | 14.94 — untrusted |
| `reel frame terminal.toml --at 10` (one full-size still, the terminal layer) | 0.048 s | 14.94 — untrusted |

The quiet-machine re-measurement moved the numbers on the reel, brain-rt and
artboard cards, so the three changed stills, `showcase.mp4` and
`showcase-sheet.png` were re-rendered the same evening, with the one-minute
load reading 6.66 to 7.73 through the re-render — under the 8 the gate reads,
so these walls are the trusted ones:

| Command | Wall time | Load (1 min, of 16 cores) |
|---|---|---|
| `reel frame showcase.toml --at 9` (the changed reel still) | 0.035 s | 6.66 both readings |
| `reel frame showcase.toml --at 18` (the changed brain-rt still, twice — its source line names the new results file) | 0.034 s | 7.10 both readings |
| `reel frame showcase.toml --at 27` (the changed artboard still) | 0.036 s | 6.66 both readings |
| `reel render showcase.toml --out showcase.mp4` (first pass: 3 scenes re-encoded, 4 cached; second: 1) | 3.055 s, then 3.003 s | 6.66 before, 7.73 after; then 7.10 both readings |
| `reel contact-sheet showcase.toml --scale 0.25` (21 tiles, re-rendered) | 0.072 s, then 0.074 s | 7.73 both; then 7.10 both readings |

The `assets/artboard-dashboard.png` the showcase's artboard scene draws was
produced by `artboard png crates/artboard/tests/fixtures/designs/dashboard.toml
--scale 1 --out examples/reel/assets/artboard-dashboard.png` (0.42 s at load
58.27 — untrusted the same way). That design file is the committed fixture and
`artboard lint` prints `ok` on it; nothing else in this directory is an
artboard design file, and nothing here carries artboard lint findings.

## The fonts

`fonts/` holds Inter and JetBrains Mono with their OFL license texts and a
`SHA256SUMS`, copied from `crates/reel/tests/fixtures/fonts/` — see
[fonts/README.md](fonts/README.md). `reel` loads only the fonts a timeline
names, never a system font.
