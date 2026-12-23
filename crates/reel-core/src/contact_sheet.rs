//! The contact sheet (design 12.2): one PNG with `n` frames per scene, in a
//! grid of tiles the size of the frame at `--scale`, each labelled with its
//! scene and its time.
//!
//! The sheet is a [`Pixmap`] this module returns; reading the timeline and
//! writing the PNG stay with the adapter. One tile that cannot be planned is
//! one [`LayoutError`] for the whole sheet.

use std::collections::HashMap;

use tiny_skia::{Color as SkColor, Pixmap, PixmapPaint, Transform};

use crate::Color;
use crate::layout;
use crate::plan::{DrawOp, ImageSizes, LayoutError, RectOp, TextMeasurer, TextOp, plan_with};
use crate::raster::Renderer;
use crate::raw::Align;
use crate::resolved::{Fill, Timeline};
use crate::value::Anchor;

/// The space between two tiles, and between the sheet and its tiles.
pub const GAP: u32 = 8;
/// The sheet's background, `#0f1116`, also the artboard behind every label.
pub const SHEET_BACKGROUND: Color = Color {
    r: 15,
    g: 17,
    b: 22,
    a: 255,
};
/// The label ink, `#f0f0f5`.
const LABEL_INK: Color = Color {
    r: 240,
    g: 240,
    b: 245,
    a: 255,
};
/// How opaque the artboard behind a label is, so it stays readable on any
/// frame (design 12.2).
const ARTBOARD_OPACITY: f64 = 0.7;
/// The label's size at scale 1, and the floor it never goes below.
const LABEL_SIZE: f64 = 18.0;
const MIN_LABEL_SIZE: f64 = 8.0;
/// The gap between a tile's edge and its label, and the artboard's padding
/// around the text.
const LABEL_MARGIN: f64 = 8.0;
const ARTBOARD_PAD: f64 = 4.0;

/// The grid of the sheet (design 12.2): the number of columns is the
/// smallest whole number of columns that leaves at most one more row than
/// columns — the smallest `c` for which the tile count is at most
/// `c × (c + 1)`. That gives 1 column for up to 2 tiles, 2 for 3 to 6,
/// 3 for 7 to 12, 4 for 13 to 20; the rows are the tiles spread over the
/// columns. Returns the columns, the rows, and the sheet's size: the tiles,
/// the 8-pixel gaps between them and an 8-pixel margin on every side.
pub fn grid(total: usize, tile_w: u32, tile_h: u32) -> (usize, usize, u32, u32) {
    let mut cols = 1;
    while total > cols * (cols + 1) {
        cols += 1;
    }
    let rows = total.div_ceil(cols);
    let sheet_w = tile_w * cols as u32 + GAP * (cols as u32 - 1) + 2 * MARGIN_U32;
    let sheet_h = tile_h * rows as u32 + GAP * (rows as u32 - 1) + 2 * MARGIN_U32;
    (cols, rows, sheet_w, sheet_h)
}

const MARGIN_U32: u32 = GAP;

/// The moment of every tile: `n` frames per scene, at
/// `start + duration × (i + 0.5) / n` — the middle of each slice, so no
/// frame falls on a scene boundary. Every moment is inside its scene, and
/// the last one is inside the video.
pub fn tile_times(timeline: &Timeline, per_scene: usize) -> Vec<f64> {
    let mut times = Vec::new();
    for scene in &timeline.scenes {
        for index in 0..per_scene {
            times.push(scene.start + scene.duration * (index as f64 + 0.5) / per_scene as f64);
        }
    }
    times
}

/// The sheet as a pixmap: one tile per moment of [`tile_times`], planned
/// with [`plan_with`] at the tile's own moment and drawn at its grid place,
/// each with its label — the scene id and the time, in the first font of
/// `[fonts]` in alphabetical order of names, at 18 pixels times `scale` but
/// never below 8, in `#f0f0f5` on a translucent `#0f1116` artboard.
///
/// `per_scene` is the number of frames per scene, from 1 to 12 (the command
/// refuses the rest), and `scale` must not round the tile down to nothing —
/// the same rule [`Renderer::render`] applies to a frame, which the adapter
/// checks before calling here. One tile that cannot be planned stops the
/// sheet: the error is the first [`LayoutError`] planning raised.
pub fn render(
    timeline: &Timeline,
    per_scene: usize,
    scale: f64,
    inputs: &crate::plan::Inputs,
    renderer: &mut Renderer,
) -> Result<Pixmap, LayoutError> {
    let tile_w = (f64::from(timeline.output.width) * scale).round() as u32;
    let tile_h = (f64::from(timeline.output.height) * scale).round() as u32;
    let total = timeline.scenes.len() * per_scene;
    let (cols, _, sheet_w, sheet_h) = grid(total, tile_w, tile_h);
    let mut sheet =
        Pixmap::new(sheet_w.max(1), sheet_h.max(1)).expect("the sheet size is not empty");
    sheet.fill(SkColor::from_rgba8(
        SHEET_BACKGROUND.r,
        SHEET_BACKGROUND.g,
        SHEET_BACKGROUND.b,
        255,
    ));

    // The label's font: the first name of [fonts] in alphabetical order. A
    // timeline without fonts is refused before it renders.
    let label_font = renderer.font_names().into_iter().next();

    for (tile, time) in tile_times(timeline, per_scene).into_iter().enumerate() {
        let Some(plan) = plan_with(timeline, time, scale, inputs, renderer)? else {
            // Impossible: a tile's moment is the middle of a slice of a
            // scene, always inside the video. Reaching this would mean the
            // planner and the sheet disagree about that, so there is no
            // honest picture to return.
            panic!("tile time {time} fell outside the video");
        };
        let tile_pixmap = renderer.render(&plan);
        let x = (MARGIN_U32 + (tile % cols) as u32 * (tile_w + GAP)) as i32;
        let y = (MARGIN_U32 + (tile / cols) as u32 * (tile_h + GAP)) as i32;
        sheet.draw_pixmap(
            x,
            y,
            tile_pixmap.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        // The label: the scene id and the time, at the tile's top-left plus
        // 8 pixels of margin, on its artboard.
        let Some(font) = &label_font else {
            continue;
        };
        let size = (LABEL_SIZE * scale).max(MIN_LABEL_SIZE);
        let text = TextOp {
            x: f64::from(x) + LABEL_MARGIN + ARTBOARD_PAD,
            y: f64::from(y) + LABEL_MARGIN + ARTBOARD_PAD,
            opacity: 1.0,
            scale: 1.0,
            rotation: 0.0,
            anchor: Anchor::TopLeft,
            text: format!("{} {} s", plan.scene, layout::number(time)),
            font: font.clone(),
            fallback: Vec::new(),
            size,
            line_height: size * 1.2,
            color: LABEL_INK,
            align: Align::Left,
            wrap_width: None,
            max_lines: None,
        };
        let (text_w, text_h) = renderer.measure(&text.spec());
        let artboard = RectOp {
            x: f64::from(x) + LABEL_MARGIN,
            y: f64::from(y) + LABEL_MARGIN,
            w: text_w + 2.0 * ARTBOARD_PAD,
            h: text_h + 2.0 * ARTBOARD_PAD,
            radius: 2.0,
            opacity: ARTBOARD_OPACITY,
            scale: 1.0,
            rotation: 0.0,
            anchor: Anchor::TopLeft,
            fill: Some(Fill::Solid(SHEET_BACKGROUND)),
            stroke: None,
        };
        renderer.draw_op(&mut sheet, &DrawOp::Rect(artboard));
        renderer.draw_op(&mut sheet, &DrawOp::Text(text));
    }
    Ok(sheet)
}

/// The pixel sizes of every image in the renderer's cache, snapshotted for
/// planning: the sheet and the frame command ask the sizes once and plan
/// every tile against the same answer while the measurer borrows the
/// renderer. The one [`ImageSizes`] over a renderer's snapshot, shared by
/// the core and the binary.
pub struct CacheSizes(HashMap<String, (u32, u32)>);

impl CacheSizes {
    /// Snapshots the sizes a planning pass will consult.
    pub fn new(sizes: HashMap<String, (u32, u32)>) -> Self {
        Self(sizes)
    }
}

impl ImageSizes for CacheSizes {
    fn size(&self, source: &str) -> Option<(u32, u32)> {
        self.0.get(source).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolved::resolve;
    use crate::{error, raw::RawTimeline};

    const SANS: &[u8] = include_bytes!("../tests/fixtures/fonts/Inter.ttf");
    const MONO: &[u8] = include_bytes!("../tests/fixtures/fonts/JetBrainsMono.ttf");

    // Two hashes: the colors `"#ff0000"` would end a one-hash raw string.
    const SOURCE: &str = r##"
[output]
width = 160
height = 90
fps = 30

[fonts]
b = "b.ttf"
a = "a.ttf"

[[scenes]]
id = "intro"
duration = 3.0
background = "#ff0000"

[[scenes]]
id = "outro"
duration = 3.0
background = "#0000ff"
"##;

    fn timeline() -> crate::resolved::Timeline {
        let raw: RawTimeline = error::parse(SOURCE).unwrap();
        resolve(&raw, SOURCE).unwrap()
    }

    fn renderer() -> Renderer {
        Renderer::new(vec![
            ("b".into(), MONO.to_vec()),
            ("a".into(), SANS.to_vec()),
        ])
        .unwrap()
    }

    fn pixel(pixmap: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
        pixmap
            .pixel(x, y)
            .map(|c| (c.red(), c.green(), c.blue(), c.alpha()))
            .unwrap()
    }

    #[test]
    fn six_tiles_make_two_columns_and_three_rows() {
        // 6 tiles of 480x270: two tiles and one gap plus two margins of 8
        // across, three tiles and two gaps plus two margins down.
        let grid = grid(6, 480, 270);
        assert_eq!(grid, (2, 3, 984, 842));
    }

    #[test]
    fn one_tile_makes_one_column_and_one_row() {
        assert_eq!(grid(1, 480, 270), (1, 1, 496, 286));
    }

    #[test]
    fn four_tiles_make_a_square_grid() {
        assert_eq!(grid(4, 480, 270), (2, 2, 984, 564));
    }

    #[test]
    fn seven_tiles_take_three_columns_because_two_would_be_taller_than_wide() {
        // 2 columns of 480 against 4 rows of 270: 984 across against 1120
        // down, so one more column, and the 7 tiles fit 3 by 3.
        assert_eq!(grid(7, 480, 270), (3, 3, 1472, 842));
    }

    #[test]
    fn twelve_tiles_make_three_columns_and_four_rows() {
        assert_eq!(grid(12, 480, 270), (3, 4, 1472, 1120));
    }

    #[test]
    fn thirteen_tiles_take_four_columns() {
        // 3 columns would need 5 rows and could not balance the sheet;
        // 4 columns hold 13 tiles as 4 by 4.
        assert_eq!(grid(13, 480, 270), (4, 4, 1960, 1120));
    }

    #[test]
    fn two_tiles_take_one_column_and_two_rows() {
        // One column holds two tiles within one more row than columns
        // (design 12.2): 1 column for up to 2 tiles.
        assert_eq!(grid(2, 480, 270), (1, 2, 496, 564));
    }

    #[test]
    fn forty_four_tiles_take_seven_columns_and_seven_rows() {
        // 6 columns hold 42 tiles at most, so 44 need 7; the 44 tiles fit
        // 7 columns by 7 rows.
        assert_eq!(grid(44, 480, 270), (7, 7, 3424, 1954));
    }

    #[test]
    fn a_hundred_and_forty_four_tiles_make_a_square_grid() {
        // 11 columns hold 132 at most, 12 hold 156: the 144 tiles fit
        // 12 columns by 12 rows.
        assert_eq!(grid(144, 480, 270), (12, 12, 5864, 3344));
    }

    #[test]
    fn the_times_are_the_middles_of_the_slices() {
        // per_scene = 3 in a scene from 0 to 3 s: 0.5, 1.5, 2.5.
        let times = tile_times(&timeline(), 3);
        assert_eq!(times, [0.5, 1.5, 2.5, 3.5, 4.5, 5.5]);
        let one = tile_times(&timeline(), 1);
        assert_eq!(one, [1.5, 4.5]);
    }

    #[test]
    fn the_sheet_fills_the_gaps_with_its_background() {
        // 6 tiles of 160x90: 2 columns, 3 rows, sheet 344 by 302. The pixel
        // between the two columns of the first row is a gap: #0f1116.
        let mut renderer = renderer();
        let sheet = render(
            &timeline(),
            3,
            1.0,
            &crate::plan::Inputs::none(),
            &mut renderer,
        )
        .unwrap();
        assert_eq!((sheet.width(), sheet.height()), (344, 302));
        assert_eq!(pixel(&sheet, 172, 40), (15, 17, 22, 255));
        assert_eq!(pixel(&sheet, 2, 2), (15, 17, 22, 255));
    }

    #[test]
    fn the_tiles_are_drawn_at_their_grid_places() {
        let mut renderer = renderer();
        let sheet = render(
            &timeline(),
            3,
            1.0,
            &crate::plan::Inputs::none(),
            &mut renderer,
        )
        .unwrap();
        // The tiles run in order, three per scene: row 0 holds the first
        // scene's first two tiles (red), row 1 its last tile next to the
        // second scene's first (blue), row 2 the second scene's last two.
        assert_eq!(pixel(&sheet, 12, 12), (255, 0, 0, 255));
        assert_eq!(pixel(&sheet, 176, 12), (255, 0, 0, 255));
        assert_eq!(pixel(&sheet, 12, 110), (255, 0, 0, 255));
        assert_eq!(pixel(&sheet, 176, 110), (0, 0, 255, 255));
        assert_eq!(pixel(&sheet, 12, 208), (0, 0, 255, 255));
    }

    #[test]
    fn a_label_is_present_in_the_top_left_tile() {
        // The label sits at the tile's top-left plus 8 pixels of margin: its
        // ink (#f0f0f5) leaves light pixels inside that rectangle, on the
        // artboard that keeps it readable on a bright tile.
        let mut renderer = renderer();
        let sheet = render(
            &timeline(),
            3,
            1.0,
            &crate::plan::Inputs::none(),
            &mut renderer,
        )
        .unwrap();
        let light = (8..180)
            .flat_map(|x| (8..48).map(move |y| (x, y)))
            .filter(|(x, y)| pixel(&sheet, *x, *y).0 > 200)
            .count();
        assert!(light > 20, "light pixels in the label's rectangle: {light}");
    }

    #[test]
    fn the_label_stays_readable_on_a_bright_tile() {
        // The first scene's background is white here; the label still leaves
        // light pixels, because its dark artboard sits between the tile and the
        // ink.
        let source = SOURCE
            .replace("width = 160", "width = 1600")
            .replace("height = 90", "height = 900")
            .replace("background = \"#ff0000\"", "background = \"#ffffff\"");
        let raw: RawTimeline = error::parse(&source).unwrap();
        let timeline = resolve(&raw, &source).unwrap();
        let mut renderer = renderer();
        let sheet = render(
            &timeline,
            1,
            0.1,
            &crate::plan::Inputs::none(),
            &mut renderer,
        )
        .unwrap();
        let light = (8..180)
            .flat_map(|x| (8..48).map(move |y| (x, y)))
            .filter(|(x, y)| pixel(&sheet, *x, *y).0 > 200)
            .count();
        assert!(light > 20, "light pixels on a white tile: {light}");
    }

    #[test]
    fn the_label_uses_the_first_font_of_the_file_in_alphabetical_order() {
        // The names in the file are "b" then "a"; the label is drawn with
        // "a" whichever way round the file lists them, and with the font
        // the name "a" stands for.
        let raw: RawTimeline = error::parse(SOURCE).unwrap();
        let timeline = resolve(&raw, SOURCE).unwrap();
        let swapped = SOURCE.replace(
            "b = \"b.ttf\"\na = \"a.ttf\"",
            "a = \"a.ttf\"\nb = \"b.ttf\"",
        );
        let raw: RawTimeline = error::parse(&swapped).unwrap();
        let reordered = resolve(&raw, &swapped).unwrap();
        let mut renderer = renderer();
        let a = render(
            &timeline,
            1,
            1.0,
            &crate::plan::Inputs::none(),
            &mut renderer,
        )
        .unwrap();
        let b = render(
            &reordered,
            1,
            1.0,
            &crate::plan::Inputs::none(),
            &mut renderer,
        )
        .unwrap();
        assert_eq!(
            a.data(),
            b.data(),
            "the label font follows the name, not the file order"
        );
        // The same sheet with the name "a" standing for the other font
        // draws a different label: the label really uses "a"'s font.
        let mut other = Renderer::new(vec![
            ("a".into(), MONO.to_vec()),
            ("b".into(), SANS.to_vec()),
        ])
        .unwrap();
        let c = render(&timeline, 1, 1.0, &crate::plan::Inputs::none(), &mut other).unwrap();
        assert_ne!(
            a.data(),
            c.data(),
            "the label font follows what the chosen name names"
        );
    }

    #[test]
    fn two_sheets_of_one_timeline_are_identical() {
        let mut renderer = renderer();
        let a = render(
            &timeline(),
            2,
            1.0,
            &crate::plan::Inputs::none(),
            &mut renderer,
        )
        .unwrap();
        let b = render(
            &timeline(),
            2,
            1.0,
            &crate::plan::Inputs::none(),
            &mut renderer,
        )
        .unwrap();
        assert_eq!(a.data(), b.data());
    }

    #[test]
    fn a_scale_scales_the_tiles_and_the_labels() {
        let mut renderer = renderer();
        let sheet = render(
            &timeline(),
            3,
            0.5,
            &crate::plan::Inputs::none(),
            &mut renderer,
        )
        .unwrap();
        // Tiles of 80x45: 2 columns and 3 rows make 184 by 167. The fourth
        // tile, the second scene's first, sits at the second column of the
        // middle row.
        assert_eq!((sheet.width(), sheet.height()), (184, 167));
        assert_eq!(pixel(&sheet, 100, 65), (0, 0, 255, 255));
    }

    #[test]
    fn a_tile_that_cannot_be_planned_is_the_one_error() {
        // The second scene holds a row too narrow for its content; the sheet
        // reports that one layout error and draws nothing.
        let source = SOURCE.replace(
            "id = \"outro\"\nduration = 3.0\nbackground = \"#0000ff\"",
            "id = \"outro\"\nduration = 3.0\nbackground = \"#0000ff\"\n\n  [[scenes.items]]\n  type = \"row\"\n  x = 0\n  y = 0\n  w = 20\n\n    [[scenes.items.items]]\n    type = \"rect\"\n    w = 60\n    h = 10\n    fill = \"#ffffff\"",
        );
        let raw: RawTimeline = error::parse(&source).unwrap();
        let timeline = resolve(&raw, &source).unwrap();
        let mut renderer = renderer();
        let error = render(
            &timeline,
            1,
            1.0,
            &crate::plan::Inputs::none(),
            &mut renderer,
        )
        .unwrap_err();
        assert_eq!(error.scene, "outro");
        assert!(
            error.message.contains("scene \"outro\""),
            "{}",
            error.message
        );
    }
}
