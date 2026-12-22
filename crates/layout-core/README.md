# layout-core

The shared value model of `reel` and `artboard`: the values a design file
writes (pixels or percents), the nine points an item can be placed by, the
colors and linear gradients it paints with, and the text measurer that
shapes and measures text over a closed font database. No input, no output,
no drawing: fonts arrive as bytes, and anything that needs a measured text
takes a `TextMeasurer`.

Extracted from reel's core crate in stage 1 of the artboard plan
(`docs/superpowers/plans/2026-12-22-artboard-stage-1.md`); that crate
re-exports what it used to own, so its public paths are unchanged.

## The extraction was proven byte-identical

The extraction gate is reel's rule (its design, section 2): the same
timeline, the same fonts and the same build give byte-identical PNGs — so
a pure code move must not change a single pixel. Measured on
macos-aarch64: release builds of the `reel` CLI at the commit before the
extraction (`a412b10`) and at the extraction commit (`1f1a8a5`) rendered
every fixture timeline under `crates/reel/tests/fixtures/timelines/`
(plus the golden times of `basic.toml` and one contact sheet); all 11 PNGs
compared with `cmp` were byte-identical, and the fixtures that must fail
(fatal parse, validation and layout errors) failed with identical exit
codes and identical stderr.

To repeat it, with the two commits in two trees and the recipe script of
the branch head (`scripts/render-fixtures.sh`; the fixture files are
identical in both commits, and each render runs from its own tree's root):

```sh
git archive a412b10 | tar -x -C /tmp/artboard-stage-1/before-tree
cp scripts/render-fixtures.sh /tmp/artboard-stage-1/
(cd /tmp/artboard-stage-1/before-tree && cargo build -p reel --release)
cargo build -p reel --release
sh /tmp/artboard-stage-1/render-fixtures.sh /tmp/artboard-stage-1/before \
    /tmp/artboard-stage-1/before-tree/target/release/reel
sh /tmp/artboard-stage-1/render-fixtures.sh /tmp/artboard-stage-1/after \
    "$PWD/target/release/reel"
for f in /tmp/artboard-stage-1/before/*.png; do
    cmp "$f" "/tmp/artboard-stage-1/after/$(basename "$f")" || echo "DIFFERS: $f"
done
for f in /tmp/artboard-stage-1/before/*.exit; do
    test "$(cat "$f")" = "$(cat "/tmp/artboard-stage-1/after/$(basename "$f")")" \
        || echo "EXIT DIFFERS: $f"
done
```

The `<name>.stdout` files name each command's own `--out` path, so they
differ between the two directories by construction; the comparison runs on
the PNG bytes, the exit codes and the stderr. Golden-frame equality is
asserted continuously by `cargo test -p reel --test golden`, which compares
byte for byte against the committed reference images of the running
platform and skips with a printed notice where none are committed.
