//! The size and position solver for containers (design 12.3).
//!
//! Pure geometry: given a container and the sizes of its children at the
//! planned moment, it computes the container's own size and the position of
//! every child, relative to the container's top-left corner. No input, no
//! output, no drawing — `plan` calls it and turns the result into draw
//! operations.

use crate::raw::{CrossAlign, Padding};
use crate::resolved::Axis;
use crate::track::Track;

/// How far two sizes may differ before one is called larger than the other.
/// A container's given size comes out of a track's interpolation, so the
/// content may miss it by a rounding step without being over.
const EPSILON: f64 = 1e-9;

/// The hint the binary reports with an overflow.
pub const OVERFLOW_HINT: &str =
    "enlarge the container, or shrink its content, its gap or its padding";

/// The width and height of one child, already scaled to the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

/// A position relative to the container's top-left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// The layout of one container: its own size, and where each child goes.
#[derive(Debug, Clone, PartialEq)]
pub struct Solved {
    pub size: Size,
    /// One position per child, in the order the children were given.
    pub positions: Vec<Point>,
}

/// Why a container cannot hold its content, with both numbers named as the
/// timeline file writes them, unscaled whatever `--scale` rendered at.
#[derive(Debug, Clone, PartialEq)]
pub struct Overflow {
    pub message: String,
}

/// The keys of a container that layout reads: the axis its children run
/// along, the space between and around them, where they sit across the
/// line, and the size the file gives. The given `w` and `h` must reach
/// [`solve`] as pixel tracks — a percent needs the output whole, which only
/// the caller knows.
#[derive(Debug, Clone)]
pub struct Keys {
    pub axis: Axis,
    pub gap: f64,
    pub padding: Padding,
    pub align: CrossAlign,
    pub w: Option<Track>,
    pub h: Option<Track>,
}

/// The number a message names, rounded to three decimals: a track's
/// interpolation may leave a `40.00000000000001` where the file wrote 40,
/// and the message an agent reads should not carry the noise.
pub(crate) fn number(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    // A negative zero stays negative through rounding, and format! prints
    // it as "-0"; no file writes a -0, so it is normalized to plain zero.
    let rounded = if rounded == 0.0 { 0.0 } else { rounded };
    format!("{rounded}")
}

/// Lays a container out along its axis. `children` holds each child's size
/// at `time`, already scaled to the frame. Everything the container brings
/// is scaled by `scale` here, in one place: the given `w` and `h` read from
/// their tracks at `time`, and the gap and every side of the padding
/// multiply by the frame — so a frame drawn at a fraction of the size lays
/// out identically, and a percent has to reach this call resolved against
/// the output size, which only the caller knows. Along the line the
/// children run from the leading padding edge, each after the previous one
/// plus the gap; across the line `align` places them within the solved
/// size. The positions are relative to the container's top-left corner.
pub fn solve(
    container: &Keys,
    time: f64,
    children: &[Size],
    scale: f64,
) -> Result<Solved, Overflow> {
    let row = container.axis == Axis::Row;
    // Everything that shrinks with the frame, scaled in this one place.
    let gap = container.gap * scale;
    let padding = container.padding.scaled(scale);
    // The given sizes, in pixels at the frame's scale.
    let given_main = if row {
        container.w.as_ref()
    } else {
        container.h.as_ref()
    }
    .map(|track| track.at(time) * scale);
    let given_cross = if row {
        container.h.as_ref()
    } else {
        container.w.as_ref()
    }
    .map(|track| track.at(time) * scale);
    let (name_main, name_cross) = if row { ("w", "h") } else { ("h", "w") };
    let (pad_main_start, pad_main_end, pad_cross_start, pad_cross_end) = if row {
        (
            padding.left(),
            padding.right(),
            padding.top(),
            padding.bottom(),
        )
    } else {
        (
            padding.top(),
            padding.bottom(),
            padding.left(),
            padding.right(),
        )
    };
    let main = |size: Size| if row { size.w } else { size.h };
    let cross = |size: Size| if row { size.h } else { size.w };
    let word = container.axis.name();

    // The content: the children summed along the line, the widest across it,
    // each closed by its padding.
    let content_main: f64 = children.iter().map(|child| main(*child)).sum::<f64>()
        + gap * children.len().saturating_sub(1) as f64;
    let content_cross = children
        .iter()
        .map(|child| cross(*child))
        .fold(0.0_f64, f64::max);
    let need_main = content_main + pad_main_start + pad_main_end;
    let need_cross = content_cross + pad_cross_start + pad_cross_end;

    // Overflow is an error, not a surprise: the message names both numbers,
    // unscaled — the comparison runs on the values scaled to the frame and
    // stays exact, but the numbers an agent edits are the ones the file
    // wrote, so the message divides back by the frame's scale.
    let overflow = |given: f64, need: f64, name: &str, across: &str| Overflow {
        message: format!(
            "the {word}'s content is {} px {across} but its {name} is {} px",
            number(need / scale),
            number(given / scale)
        ),
    };
    if let Some(given) = given_main {
        if need_main > given + EPSILON {
            return Err(overflow(
                given,
                need_main,
                name_main,
                if row { "wide" } else { "tall" },
            ));
        }
    }
    if let Some(given) = given_cross {
        if need_cross > given + EPSILON {
            return Err(overflow(
                given,
                need_cross,
                name_cross,
                if row { "tall" } else { "wide" },
            ));
        }
    }

    let size_main = given_main.unwrap_or(need_main);
    let size_cross = given_cross.unwrap_or(need_cross);
    let inner_cross = size_cross - pad_cross_start - pad_cross_end;

    let mut positions = Vec::with_capacity(children.len());
    let mut cursor = pad_main_start;
    for child in children {
        let free = (inner_cross - cross(*child)).max(0.0);
        let across = pad_cross_start
            + match container.align {
                CrossAlign::Start => 0.0,
                CrossAlign::Center => free / 2.0,
                CrossAlign::End => free,
            };
        positions.push(if row {
            Point {
                x: cursor,
                y: across,
            }
        } else {
            Point {
                x: across,
                y: cursor,
            }
        });
        cursor += main(*child) + gap;
    }
    Ok(Solved {
        size: Size {
            w: if row { size_main } else { size_cross },
            h: if row { size_cross } else { size_main },
        },
        positions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::Padding;
    use crate::track::Track;

    // `CrossAlign` re-exported for the tests through the `use super::*`.

    /// The keys layout reads: axis, given size, gap, padding and align. The
    /// tracks hold pixel constants, the form solve is documented to read.
    fn container(
        axis: Axis,
        w: Option<f64>,
        h: Option<f64>,
        gap: f64,
        padding: Padding,
        align: CrossAlign,
    ) -> Keys {
        Keys {
            axis,
            gap,
            padding,
            align,
            w: w.map(Track::constant),
            h: h.map(Track::constant),
        }
    }

    fn size(w: f64, h: f64) -> Size {
        Size { w, h }
    }

    /// The two children of the brief: 30×20 and 10×50, ten apart.
    fn brief_children() -> Vec<Size> {
        vec![size(30.0, 20.0), size(10.0, 50.0)]
    }

    #[test]
    fn a_row_places_its_children_in_a_line() {
        let row = container(
            Axis::Row,
            None,
            None,
            10.0,
            Padding::default(),
            CrossAlign::Start,
        );
        let solved = solve(&row, 0.0, &brief_children(), 1.0).unwrap();
        // 30 + gap 10 + 10 wide, and as tall as the tallest child.
        assert_eq!(solved.size, size(50.0, 50.0));
        assert_eq!(
            solved.positions,
            vec![Point { x: 0.0, y: 0.0 }, Point { x: 40.0, y: 0.0 }]
        );
    }

    #[test]
    fn align_places_the_children_across_the_line() {
        let base = |align| container(Axis::Row, None, None, 10.0, Padding::default(), align);
        // The row is 50 tall: the 20-tall first child sits at 0, at 15 or
        // at 30 for start, center and end.
        let start = solve(&base(CrossAlign::Start), 0.0, &brief_children(), 1.0).unwrap();
        assert_eq!(start.positions[0], Point { x: 0.0, y: 0.0 });
        let center = solve(&base(CrossAlign::Center), 0.0, &brief_children(), 1.0).unwrap();
        assert_eq!(center.positions[0], Point { x: 0.0, y: 15.0 });
        let end = solve(&base(CrossAlign::End), 0.0, &brief_children(), 1.0).unwrap();
        assert_eq!(end.positions[0], Point { x: 0.0, y: 30.0 });
        // The 50-tall second child fills the line in all three.
        for align in [CrossAlign::Start, CrossAlign::Center, CrossAlign::End] {
            let solved = solve(&base(align), 0.0, &brief_children(), 1.0).unwrap();
            assert_eq!(solved.positions[1], Point { x: 40.0, y: 0.0 });
        }
    }

    #[test]
    fn a_column_exchanges_the_axes() {
        let column = container(
            Axis::Column,
            None,
            None,
            10.0,
            Padding::default(),
            CrossAlign::Start,
        );
        let solved = solve(&column, 0.0, &brief_children(), 1.0).unwrap();
        // 20 + gap 10 + 50 tall, and as wide as the widest child.
        assert_eq!(solved.size, size(30.0, 80.0));
        assert_eq!(
            solved.positions,
            vec![Point { x: 0.0, y: 0.0 }, Point { x: 0.0, y: 30.0 }]
        );
    }

    #[test]
    fn padding_widens_the_box_and_shifts_the_children() {
        // [1, 2, 3, 4] reads top 1, right 2, bottom 3, left 4: the width
        // grows by 6 and the height by 4, and the first child moves to the
        // content box's corner at (4, 1).
        let row = container(
            Axis::Row,
            None,
            None,
            10.0,
            Padding([1.0, 2.0, 3.0, 4.0]),
            CrossAlign::Start,
        );
        let solved = solve(&row, 0.0, &brief_children(), 1.0).unwrap();
        assert_eq!(solved.size, size(56.0, 54.0));
        assert_eq!(solved.positions[0], Point { x: 4.0, y: 1.0 });
        assert_eq!(solved.positions[1], Point { x: 44.0, y: 1.0 });
    }

    #[test]
    fn a_given_width_holds_with_the_children_at_the_left() {
        let row = container(
            Axis::Row,
            Some(100.0),
            None,
            10.0,
            Padding::default(),
            CrossAlign::Start,
        );
        let solved = solve(&row, 0.0, &brief_children(), 1.0).unwrap();
        assert_eq!(solved.size, size(100.0, 50.0));
        // No justification along the line: the children start at the left.
        assert_eq!(solved.positions[0], Point { x: 0.0, y: 0.0 });
        assert_eq!(solved.positions[1], Point { x: 40.0, y: 0.0 });
    }

    #[test]
    fn wider_content_than_the_container_is_an_overflow() {
        let row = container(
            Axis::Row,
            Some(50.0),
            None,
            0.0,
            Padding::default(),
            CrossAlign::Start,
        );
        let overflow = solve(&row, 0.0, &[size(60.0, 20.0)], 1.0).unwrap_err();
        assert!(overflow.message.contains("60"), "{}", overflow.message);
        assert!(overflow.message.contains("50"), "{}", overflow.message);
    }

    #[test]
    fn taller_content_than_the_container_is_an_overflow() {
        let column = container(
            Axis::Column,
            None,
            Some(50.0),
            0.0,
            Padding::default(),
            CrossAlign::Start,
        );
        let overflow = solve(&column, 0.0, &[size(20.0, 20.0), size(20.0, 40.0)], 1.0).unwrap_err();
        assert!(overflow.message.contains("60"), "{}", overflow.message);
        assert!(overflow.message.contains("50"), "{}", overflow.message);
    }

    #[test]
    fn padding_counts_against_a_given_size() {
        // The content fits the width but not with the padding.
        let row = container(
            Axis::Row,
            Some(50.0),
            None,
            0.0,
            Padding([0.0, 0.0, 0.0, 10.0]),
            CrossAlign::Start,
        );
        assert!(solve(&row, 0.0, &[size(45.0, 20.0)], 1.0).is_err());
    }

    #[test]
    fn a_rounding_step_over_the_given_size_is_no_overflow() {
        let row = container(
            Axis::Row,
            Some(50.0),
            None,
            0.0,
            Padding::default(),
            CrossAlign::Start,
        );
        // The size comes out of an interpolation: 50 + 1e-10 is equal.
        assert!(solve(&row, 0.0, &[size(50.0 + 1e-10, 20.0)], 1.0).is_ok());
    }

    #[test]
    fn a_nested_rows_size_is_its_parents_first_childs_size() {
        let inner = container(
            Axis::Row,
            None,
            None,
            10.0,
            Padding::default(),
            CrossAlign::Start,
        );
        let inner = solve(&inner, 0.0, &brief_children(), 1.0).unwrap();
        let outer = container(
            Axis::Row,
            None,
            None,
            0.0,
            Padding::default(),
            CrossAlign::Start,
        );
        let outer = solve(&outer, 0.0, &[inner.size], 1.0).unwrap();
        // The outer row wraps the inner one exactly.
        assert_eq!(outer.size, inner.size);
        assert_eq!(outer.positions, vec![Point { x: 0.0, y: 0.0 }]);
    }

    #[test]
    fn a_text_child_sits_one_gap_below_its_predecessor() {
        // A column of a 30×12 child and a 40×12 measured text, four apart:
        // the text lands 16 below the child's top.
        let column = container(
            Axis::Column,
            None,
            None,
            4.0,
            Padding::default(),
            CrossAlign::Start,
        );
        let solved = solve(&column, 0.0, &[size(30.0, 12.0), size(40.0, 12.0)], 1.0).unwrap();
        assert_eq!(solved.positions[1], Point { x: 0.0, y: 16.0 });
    }

    #[test]
    fn an_empty_container_is_its_padding() {
        let row = container(
            Axis::Row,
            None,
            None,
            0.0,
            Padding([1.0, 2.0, 3.0, 4.0]),
            CrossAlign::Start,
        );
        let solved = solve(&row, 0.0, &[], 1.0).unwrap();
        assert_eq!(solved.size, size(6.0, 4.0));
        assert!(solved.positions.is_empty());
    }

    #[test]
    fn the_given_size_multiplies_by_the_frame_scale() {
        let row = container(
            Axis::Row,
            Some(100.0),
            None,
            10.0,
            Padding::default(),
            CrossAlign::Start,
        );
        // The children arrive already scaled; the given w does not.
        let solved = solve(&row, 0.0, &[size(15.0, 10.0), size(5.0, 25.0)], 0.5).unwrap();
        assert_eq!(solved.size, size(50.0, 25.0));
    }

    #[test]
    fn the_gap_and_the_padding_shrink_with_the_frame_scale() {
        // The row of the brief at half scale: children 15 and 5 wide, a gap
        // of 5, a padding of [1, 2, 1, 2] and a given w of 50 — it all fits
        // and lays out at half size.
        let row = container(
            Axis::Row,
            Some(100.0),
            None,
            10.0,
            Padding([2.0, 4.0, 2.0, 4.0]),
            CrossAlign::Start,
        );
        let solved = solve(&row, 0.0, &[size(15.0, 10.0), size(5.0, 25.0)], 0.5).unwrap();
        // The content is 15 + gap 5 + 5 = 25 wide, 25 tall, each closed by
        // the halved padding: 29 × 27 against the given 50.
        assert_eq!(solved.size, size(50.0, 27.0));
        // The first child starts at the halved left padding of 2, and the
        // second 5 (child) + 5 (gap) further.
        assert_eq!(solved.positions[0], Point { x: 2.0, y: 1.0 });
        assert_eq!(solved.positions[1], Point { x: 22.0, y: 1.0 });
    }

    #[test]
    fn the_overflow_message_prints_rounded_numbers() {
        // 60 * 0.1 is 6.000000000000001 in floats and 6 / 0.1 carries its
        // own noise; the message an agent reads names 60 against 5, the
        // numbers as the file writes them, without the noise.
        let row = container(
            Axis::Row,
            Some(5.0),
            None,
            0.0,
            Padding::default(),
            CrossAlign::Start,
        );
        let overflow = solve(&row, 0.0, &[size(60.0 * 0.1, 2.0)], 0.1).unwrap_err();
        assert!(
            overflow.message.contains("content is 60 px"),
            "{}",
            overflow.message
        );
        assert!(
            overflow.message.contains("its w is 5 px"),
            "{}",
            overflow.message
        );
        assert!(!overflow.message.contains("00000"), "{}", overflow.message);
    }

    #[test]
    fn the_overflow_message_reports_the_numbers_as_the_file_writes_them() {
        // The comparison runs at the frame's scale and stays exact, but the
        // message is unscaled: a container of w = 50 holding 60 px of
        // content overflows the same at --scale 0.5, and the agent that
        // edits the file reads 60 against 50, not 30 against 25.
        let row = container(
            Axis::Row,
            Some(50.0),
            None,
            0.0,
            Padding::default(),
            CrossAlign::Start,
        );
        let overflow = solve(&row, 0.0, &[size(30.0, 10.0)], 0.5).unwrap_err();
        assert!(
            overflow.message.contains("content is 60 px"),
            "{}",
            overflow.message
        );
        assert!(
            overflow.message.contains("its w is 50 px"),
            "{}",
            overflow.message
        );
        assert!(!overflow.message.contains("30 px"), "{}", overflow.message);
        assert!(!overflow.message.contains("25 px"), "{}", overflow.message);
        // A container without a given size never overflows, so the message
        // only ever names unscaled numbers when it exists at all.
    }

    #[test]
    fn the_numbers_of_a_message_round_to_three_decimals() {
        assert_eq!(number(40.0), "40");
        assert_eq!(number(40.00000000000001), "40");
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(12.3456), "12.346");
        assert_eq!(number(-1.5), "-1.5");
    }

    #[test]
    fn a_negative_zero_prints_as_zero() {
        // An interpolation can land on -0.0, and the file never wrote a -0.
        assert_eq!(number(-0.0), "0");
    }
}
