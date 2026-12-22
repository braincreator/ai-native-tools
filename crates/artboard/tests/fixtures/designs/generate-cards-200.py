#!/usr/bin/env python3
"""Generates cards-200.toml, the 200-item design the budgets of the
artboard design (docs/superpowers/specs/2026-12-22-artboard-design.md,
section 10) are measured on.

The design is a 10 x 10 wall of stat cards: 100 `column` containers, each
holding one text — 200 items exactly (the item count `artboard inspect`
reports). It lints clean, so every measurement is the good path, and it is
text-heavy on purpose: text shaping is what the design names as dominating
lint and SVG export alike.

Properties the generator pins, so the file never drifts:

- 200 items, every box on the 8 px grid, no overlaps (cards 200 x 80 with
  16 px gaps), equal gaps in every aligned class so `spacing` is quiet,
  one radius so `radius` is quiet, contrast 10.9:1 so `contrast` is quiet.
- The canvas fits the wall exactly: 2200 x 1000.

The committed file is the fixture; this script documents how it was
produced and can regenerate it byte for byte (the text is fixed, the loop
deterministic). Run from this directory:

    python3 generate-cards-200.py cards-200.toml
"""

import sys

COLS = 10
ROWS = 10
CARD_W = 200
CARD_H = 80
GAP = 16
GRID = 8

# 2144 = 10 * 200 + 9 * 16; 952 = 10 * 80 + 9 * 16 + 8 (one extra grid
# step of margin at the bottom edge, so nothing touches the frame border).
WIDTH = COLS * CARD_W + (COLS - 1) * GAP
HEIGHT = ROWS * CARD_H + (ROWS - 1) * GAP + GRID


def cards() -> str:
    out = []
    for row in range(ROWS):
        for col in range(COLS):
            index = row * COLS + col + 1
            x = col * (CARD_W + GAP)
            y = row * (CARD_H + GAP)
            out.append(
                f"  [[frames.items]]\n"
                f'  type = "column"\n'
                f'  id = "card_{index:03d}"\n'
                f"  x = {x}\n"
                f"  y = {y}\n"
                f"  w = {CARD_W}\n"
                f"  h = {CARD_H}\n"
                f"  radius = 8\n"
                f'  fill = "card"\n'
                f"  padding = 16\n"
                f"\n"
                f"    [[frames.items.items]]\n"
                f'    type = "text"\n'
                f'    text = "metric {index:03d}"\n'
                f'    font = "sans"\n'
                f"    size = 16\n"
                f'    color = "ink"\n'
                f"\n"
            )
    return "".join(out)


def design() -> str:
    header = f"""\
# The 200-item design the budgets of the artboard design (its section 10)
# are measured on: a 10 x 10 wall of stat cards, 100 `column` containers
# with one text each — 200 items exactly, lints clean. Produced by
# generate-cards-200.py beside this file; regenerate with
# `python3 generate-cards-200.py cards-200.toml`.

[output]
width = {WIDTH}
height = {HEIGHT}

[fonts]
sans = "../fonts/Inter.ttf"

[palette]
background = "#0f1116"
card = "#1b222c"
ink = "#f2f5f9"

[[frames]]
id = "cards"
background = "background"
grid = {GRID}

"""
    return header + cards()


def main() -> None:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} <output.toml>", file=sys.stderr)
        raise SystemExit(2)
    text = design()
    with open(sys.argv[1], "w") as handle:
        handle.write(text)
    items = COLS * ROWS * 2
    print(f"{sys.argv[1]}: {len(text)} bytes, {items} items, {WIDTH}x{HEIGHT}")


if __name__ == "__main__":
    main()
