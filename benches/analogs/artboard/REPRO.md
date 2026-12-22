# The artboard comparisons: what was measured and how to repeat it

The comparison stage of the artboard design (its section 10): `artboard`
against the analogues that are measurable on a plain machine without a
browser — **satori** (HTML/CSS to SVG, npm), **raw SVG with resvg**, and
**Typst**. Every number quoted in the README's comparison table traces to a
committed results file under `benches/results/artboard/`, produced by the
commands below.

## Versions, at measurement time (2026-12-23)

| Contender | Version | Installed by |
|---|---|---|
| artboard | 0.1.0 (this repository, workspace version) | `cargo build --release -p artboard` |
| satori | 0.67.1 | `npm install satori` in a scratch directory outside the repository |
| resvg | 0.51.0 | `cargo install resvg --root <scratch prefix>` |
| typst | 0.15.1 | `brew install typst` |
| node | v22.22.3 | the machine's Node |

## The inputs — the same poster in every form

`crates/artboard/tests/fixtures/designs/poster.toml` is the design's own
example: a 1200 x 1600 poster with a title, a stroked card, a facts column
of two texts, and an elbow connector with an arrowhead. Each file here
expresses the same poster as closely as the tool allows:

| File | Characters | Notes |
|---|---|---|
| `poster.toml` (in the artboard fixtures) | 1,608 | the input as the design defines it: positions may be percents, the connector names two ids, the checker runs on it |
| `poster.cjs` — satori | 3,666 | satori has no line or path primitive, so the connector is absent; positions are hand-computed absolute pixels; the file includes the font-loading boilerplate every satori script carries |
| `poster.svg` — resvg | 1,241 | written by hand: every box a hand-computed number, the connector a hand-trimmed elbow path with a hand-computed arrowhead |
| `poster.typ` — Typst | 2,057 | Typst has no connector, no pixel unit (the file defines `px = 0.75pt`), and no percent geometry; every place is a hand-computed number |

Token estimates in the results files are characters / 4 — the usual
rule of thumb for English text and code. It is an estimate, stated as
one; no tokenizer was run.

## The measurements

Same machine, same inputs, one pass, 20 timed runs per contender, median,
warm-up stated. The commands (from the repository root; the scratch paths
are where the analogs were installed — see the versions table):

```sh
# the five budgets of design section 10
cargo bench -p artboard --bench lint_200
cargo bench -p artboard --bench svg_200
sh crates/artboard/benches/cold_start.sh
sh crates/artboard/benches/png_e2e.sh
# (tools/list characters: asserted by crates/artboard/tests/mcp.rs, which
#  the results file quotes)

# the poster, end to end, per contender, plus the determinism check.
# `artboard` produces the SVG (against satori and Typst, which also
# produce SVG); `artboard-png` produces the canvas-size PNG (against
# resvg, which renders the hand-written SVG to PNG).
sh benches/analogs/artboard/poster-e2e.sh artboard
sh benches/analogs/artboard/poster-e2e.sh artboard-png
SATORI_NODE_MODULES=<scratch>/node_modules \
  sh benches/analogs/artboard/poster-e2e.sh satori
RESVG=<prefix>/bin/resvg sh benches/analogs/artboard/poster-e2e.sh resvg
sh benches/analogs/artboard/poster-e2e.sh typst
```

Each contender runs the way its authors recommend: artboard as the release
CLI binary; satori as a fresh `node` process with the package installed by
npm and imported the documented way (CommonJS `require`, because the
script lives in this repository while the npm project is a scratch
directory, and `require` honors `NODE_PATH`); resvg and typst as their
CLIs, typst pointed at the fixture fonts with `--font-path`.

## Does the tool check anything?

No. Neither satori, nor raw SVG, nor Typst runs a design rule — the
property the design's study names. The concrete demonstration is committed
here: `poster-broken.toml` (and `.svg`, `.typ`, `.cjs`) carries the same
poster with two deliberate defects — a badge rect inside the card as a
sibling (overlap), and a caption at 2.3:1 on the card (contrast, needs
4.5:1). `artboard lint` reports both defects (and the two other findings
they imply — see `poster-broken.lint.txt`) and exits 1. The analogs render
their broken forms silently, exit 0:

```sh
target/release/artboard lint benches/analogs/artboard/poster-broken.toml   # 4 findings, exit 1
NODE_PATH=<scratch>/node_modules node benches/analogs/artboard/poster-broken.cjs /tmp/b.svg   # exit 0
<prefix>/bin/resvg benches/analogs/artboard/poster-broken.svg /tmp/b.png                      # exit 0
typst compile --font-path crates/artboard/tests/fixtures/fonts \
    benches/analogs/artboard/poster-broken.typ /tmp/b.svg                                     # exit 0
```

## Determinism

Two runs per contender, byte-compared by `poster-e2e.sh` (`deterministic
yes` means the two outputs are identical). All four agree on this machine
in one pass. The standing caveats, quoted from the design rather than
re-measured here: artboard promises byte-identical output within one build
on one platform only, because rasterization and text shaping may differ in
the last bit between CPUs; resvg resolves `font-family` against **system
fonts** (this machine happens to have a font for the hand SVG's family —
a host without it renders different pixels, which is exactly the failure
mode the design names for viewer-side rendering); satori and typst embed
the glyph outlines, so their SVGs carry no font dependency but weigh more
(the poster: 28,295 bytes from satori and 35,503 from typst, against
artboard's 941, whose `<text>` elements need the named font at view
time — artboard's PNG is the pixel truth, as its design says).

## Not measured here, quoted from the study

The screenshot pipeline (code, then a browser screenshot) and the GIMP and
Inkscape bridges are named analogues of the design's section 10 but are
not run on this machine: a browser launch and two desktop editors are
outside what this comparison can install and run honestly. The study's
numbers stand quoted: 1,100 to 232,000 tokens per iteration for a look at
a picture through a screenshot pipeline; a desktop editor's launch time
where artboard's whole pipeline is single-digit milliseconds; no schema,
no structured errors, no determinism guarantee for either bridge.
