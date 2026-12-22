# Test fonts

The three fonts here are used only as test fixtures for the `reel` command's
integration tests. They are not part of any shipped product.

- `Inter.ttf` — Inter, a variable font, © The Inter Project Authors
- `JetBrainsMono.ttf` — JetBrains Mono, a variable font, © The JetBrains Mono Project Authors
- `NotoEmoji-VariableFont_wght.ttf` — Noto Emoji, a variable font,
  © Google LLC. Monochrome by design: its sfnt table directory carries no
  `COLR`, `CPAL`, `sbix`, `SVG` or `CBDT`/`CBLC` table, so its emoji are
  plain outlines, which is what the fallback test needs (the colored fonts
  are not reliably rendered; see the design, section 12.5). Taken from the
  Google Fonts repository, `ofl/notoemoji/`.

All three fonts are licensed under the SIL Open Font License, Version 1.1.
The complete license texts are next to the files: `OFL-Inter.txt`,
`OFL-JetBrainsMono.txt` and `OFL-NotoEmoji.txt`.

`SHA256SUMS` pins the exact font files the tests were written against.
