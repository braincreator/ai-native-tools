# Test fonts

The font here is used only as a test fixture for `artboard-core`'s tests,
which shape and measure text through the shared measurer over a closed
font set. It is not part of any shipped product, and this crate's own
fixtures are not another crate's: the file was copied from
`crates/layout-core`'s fixture set, whose provenance and licence text it
carries.

- `Inter.ttf` — Inter, a variable font, © The Inter Project Authors

Licensed under the SIL Open Font License, Version 1.1; the complete
license text is next to the file: `OFL-Inter.txt`.

`SHA256SUMS` pins the exact font files the tests were written against.
