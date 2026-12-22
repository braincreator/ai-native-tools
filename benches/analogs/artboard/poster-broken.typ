// The broken input of the "does the tool check anything" comparison,
// in Typst: the Typst poster with the badge inside the card and the
// caption at 2.3:1 on the card. Typst compiles it, exit 0, and says
// nothing — the defects are the reader's problem. Derived from — as closely as Typst allows.
// Typst is a document typesetter: it checks none of the design's rules
// (no overlap, no contrast, no grid), and the places are hand-computed
// numbers, as in raw SVG. Typst has no pixel unit, so the file defines
// the conversion (1 px = 0.75 pt, the CSS reference value) and every
// poster number is written as `n * px`. Run from the repository root, so
// the fixture font resolves:
//   typst compile --font-path crates/artboard/tests/fixtures/fonts \
//       benches/analogs/artboard/poster.typ /tmp/poster-typst.svg

#let px = 0.75pt
#set page(width: 1200 * px, height: 1600 * px, margin: 0pt, fill: rgb("#0f1116"))
#set text(font: "Inter", fill: rgb("#f0f0f5"))

// The title: the TOML resolves it to the box at x = 96, y = 128; Typst
// places by baseline, so the dy is hand-computed from the ascent.
#place(top + left, dx: 96 * px, dy: 104 * px, text(size: 96 * px, weight: "bold")[artboard])

// The connector: a hand-trimmed elbow from under the title down to the
// card's top edge, with a hand-computed arrowhead — Typst has no
// connector that joins two boxes.
#place(top + left, dx: 288.7 * px, dy: 243.2 * px, line(start: (0.5 * px, 0 * px), end: (0.5 * px, 68.8 * px), stroke: 2 * px + rgb("#1e90ff")))
#place(top + left, dx: 286.7 * px, dy: 312 * px, polygon(fill: rgb("#1e90ff"), (0 * px, 0 * px), (6 * px, 0 * px), (3 * px, 8 * px)))

// The card.
#place(top + left, dx: 96 * px, dy: 320 * px, rect(width: 480 * px, height: 280 * px, radius: 16 * px, fill: rgb("#161a22"), stroke: 1 * px + rgb("#8b93a7")))
#place(top + left, dx: 504 * px, dy: 336 * px, rect(width: 64 * px, height: 32 * px, radius: 8 * px, fill: rgb("#10141c")))
#place(top + left, dx: 120 * px, dy: 549.5 * px, text(size: 16 * px, fill: rgb("#4a5364"))[barely readable])

// The facts column.
#place(top + left, dx: 96 * px, dy: 640 * px, rect(width: 480 * px, height: 112 * px, radius: 16 * px, fill: rgb("#161a22")))
#place(top + left, dx: 120 * px, dy: 651.1 * px, text(size: 24 * px, weight: "bold")[Vector first])
#place(top + left, dx: 120 * px, dy: 688.2 * px, text(size: 16 * px, fill: rgb("#8b93a7"))[One file, one picture, one checker.])
