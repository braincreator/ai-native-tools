//! The layout solver's tests: the anchors, the percent and pixel forms,
//! the containers, and the bound connectors — the geometry properties the
//! design (section 9) names, plus the placement facts the checker reads.

use std::collections::BTreeMap;

use artboard_core::error::parse;
use artboard_core::layout::layout;
use artboard_core::{BBox, RawDesign, TextSystem, resolve, validate};

const INTER: &[u8] = include_bytes!("fixtures/fonts/Inter.ttf");

fn text_system() -> TextSystem {
    TextSystem::new(vec![("sans".to_owned(), INTER.to_vec())]).unwrap()
}

/// Lays out a design; unwraps, because these tests feed it valid ones.
fn layout_design(text: &str) -> artboard_core::Layout {
    let raw: RawDesign = parse(text).unwrap();
    let document = resolve(&raw, text).unwrap();
    validate(&document).unwrap();
    let mut text_system = text_system();
    let sizes: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    layout(&document, &mut text_system, &sizes).unwrap()
}

/// The first node of the first frame.
fn first_node(laid: &artboard_core::Layout) -> &artboard_core::Node {
    &laid.frames[0].nodes[0]
}

/// One design of one item.
fn one_item(item: &str) -> String {
    format!(
        "[output]\nwidth = 800\nheight = 600\n\n[fonts]\nsans = \"sans.ttf\"\n\n[[frames]]\nid = \"f\"\n{item}"
    )
}

fn rect(x: &str, y: &str, w: &str, h: &str, extra: &str) -> String {
    format!(
        "[[frames.items]]\ntype = \"rect\"\nx = {x}\ny = {y}\nw = {w}\nh = {h}\nfill = \"#222222\"\n{extra}\n"
    )
}

// ---- anchors ----

/// Every anchor places the box where the formula says: the box's top-left
/// is `x - w·ax`, `y - h·ay` for the anchor's factors.
#[test]
fn every_anchor_places_the_box_where_the_formula_says() {
    let anchors = [
        ("top_left", 0.0, 0.0),
        ("top", 0.5, 0.0),
        ("top_right", 1.0, 0.0),
        ("left", 0.0, 0.5),
        ("center", 0.5, 0.5),
        ("right", 1.0, 0.5),
        ("bottom_left", 0.0, 1.0),
        ("bottom", 0.5, 1.0),
        ("bottom_right", 1.0, 1.0),
    ];
    for (name, ax, ay) in anchors {
        let text = one_item(&rect(
            "100",
            "200",
            "80",
            "40",
            &format!("anchor = \"{name}\""),
        ));
        let laid = layout_design(&text);
        let node = first_node(&laid);
        let expected = BBox {
            x: 100.0 - 80.0 * ax,
            y: 200.0 - 40.0 * ay,
            w: 80.0,
            h: 40.0,
        };
        assert_eq!(node.box_, expected, "anchor {name}");
    }
}

/// The percent and pixel forms agree for equivalent inputs.
#[test]
fn percent_and_pixel_forms_agree_for_equivalent_inputs() {
    let percent = layout_design(&one_item(&rect("\"25%\"", "\"50%\"", "80", "40", "")));
    let pixel = layout_design(&one_item(&rect("200", "300", "80", "40", "")));
    assert_eq!(first_node(&percent).box_, first_node(&pixel).box_);
}

#[test]
fn a_group_translates_its_children_and_its_box_is_the_union() {
    let text = one_item(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"group\"\nx = 100\ny = 50\n[[frames.items.items]]\ntype = \"rect\"\nx = 10\ny = 10\nw = 20\nh = 20\nfill = \"#222222\"\n[[frames.items.items]]\ntype = \"rect\"\nx = 40\ny = 30\nw = 10\nh = 10\nfill = \"#222222\"",
        ),
    );
    let laid = layout_design(&text);
    let group = first_node(&laid);
    assert_eq!(
        group.box_,
        BBox {
            x: 110.0,
            y: 60.0,
            w: 40.0,
            h: 30.0
        }
    );
    assert_eq!(
        group.children[0].box_,
        BBox {
            x: 110.0,
            y: 60.0,
            w: 20.0,
            h: 20.0
        }
    );
    assert_eq!(
        group.children[1].box_,
        BBox {
            x: 140.0,
            y: 80.0,
            w: 10.0,
            h: 10.0
        }
    );
}

// ---- containers ----

/// A row lays its children out left to right with the gap and the padding,
/// and the container is as big as its content when it names no size.
#[test]
fn a_row_places_its_children_in_a_line() {
    let text = one_item(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"row\"\nx = 50\ny = 40\ngap = 10\npadding = 5\n[[frames.items.items]]\ntype = \"rect\"\nw = 30\nh = 20\nfill = \"#222222\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 40\nh = 10\nfill = \"#222222\"",
        ),
    );
    let laid = layout_design(&text);
    let row = first_node(&laid);
    // Content: 5 + 30 + 10 + 40 + 5 = 90 wide; 5 + 20 + 5 = 30 tall.
    assert_eq!(
        row.box_,
        BBox {
            x: 50.0,
            y: 40.0,
            w: 90.0,
            h: 30.0
        }
    );
    assert_eq!(
        row.children[0].box_,
        BBox {
            x: 55.0,
            y: 45.0,
            w: 30.0,
            h: 20.0
        }
    );
    assert_eq!(
        row.children[1].box_,
        BBox {
            x: 95.0,
            y: 45.0,
            w: 40.0,
            h: 10.0
        }
    );
}

#[test]
fn a_column_places_its_children_down_a_line() {
    let text = one_item(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"column\"\nx = 50\ny = 40\ngap = 10\npadding = 5\n[[frames.items.items]]\ntype = \"rect\"\nw = 30\nh = 20\nfill = \"#222222\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 40\nh = 10\nfill = \"#222222\"",
        ),
    );
    let laid = layout_design(&text);
    let column = first_node(&laid);
    // Content: 5 + 20 + 10 + 10 + 5 = 50 tall; 5 + 40 + 5 = 50 wide.
    assert_eq!(
        column.box_,
        BBox {
            x: 50.0,
            y: 40.0,
            w: 50.0,
            h: 50.0
        }
    );
    assert_eq!(
        column.children[0].box_,
        BBox {
            x: 55.0,
            y: 45.0,
            w: 30.0,
            h: 20.0
        }
    );
    assert_eq!(
        column.children[1].box_,
        BBox {
            x: 55.0,
            y: 75.0,
            w: 40.0,
            h: 10.0
        }
    );
}

/// The align key: where the children sit across the line.
#[test]
fn the_cross_align_centers_the_children() {
    let text = one_item(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"row\"\nx = 50\ny = 40\nw = 200\nh = 100\nalign = \"center\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 30\nh = 20\nfill = \"#222222\"",
        ),
    );
    let laid = layout_design(&text);
    let row = first_node(&laid);
    // The container's box is the given size; the child sits centered.
    assert_eq!(
        row.box_,
        BBox {
            x: 50.0,
            y: 40.0,
            w: 200.0,
            h: 100.0
        }
    );
    let child = &row.children[0];
    assert_eq!(
        (child.box_.x, child.box_.y),
        (50.0, 40.0 + (100.0 - 20.0) / 2.0)
    );
}

// ---- property tests ----

use proptest::prelude::*;

// A container's children never overlap and fit the container: the
// property the design asks for (section 9), over random sizes.
proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn row_and_column_children_never_overlap_and_fit_the_container(
        sizes in prop::collection::vec((10u32..100u32, 10u32..80u32), 1..6),
        gap in 0u32..40u32,
        padding in 0u32..20u32,
        axis in 0u32..2u32,
    ) {
        let mut text = one_item(&format!(
            "[[frames.items]]\ntype = \"{}\"\nx = 20\ny = 20\ngap = {gap}\npadding = {padding}\n",
            if axis == 0 { "row" } else { "column" }
        ));
        for (w, h) in &sizes {
            text.push_str(&format!(
                "[[frames.items.items]]\ntype = \"rect\"\nw = {w}\nh = {h}\nfill = \"#222222\"\n"
            ));
        }
        let laid = layout_design(&text);
        let container = first_node(&laid);
        // The children, in order, leave at least a gap's room between them
        // and sit inside the container's box.
        let mut previous: Option<BBox> = None;
        for child in &container.children {
            let box_ = child.box_;
            prop_assert!(box_.x >= container.box_.x && box_.y >= container.box_.y);
            prop_assert!(
                box_.x + box_.w <= container.box_.x + container.box_.w + 0.01
                    && box_.y + box_.h <= container.box_.y + container.box_.h + 0.01
            );
            if let Some(previous) = previous {
                if axis == 0 {
                    prop_assert!(box_.x >= previous.x + previous.w + f64::from(gap) - 0.01);
                } else {
                    prop_assert!(box_.y >= previous.y + previous.h + f64::from(gap) - 0.01);
                }
            }
            previous = Some(box_);
        }
    }

    // A bound connector's endpoints lie on its items' edges within the
    // gap: along the centre line, each trimmed endpoint sits `gap` past
    // the edge it leaves (the stated reading of the trimming), with the
    // route straight between two boxes apart on the canvas.
    #[test]
    fn a_bound_connector_joins_the_edges_within_the_gap(        // The boxes stay apart on the x axis, so the trimming has room
        // for the gap; boxes that overlap take the edge-to-edge fallback.
        ax in 0u32..250u32,
        ay in 0u32..200u32,
        bx in 350u32..700u32,
        by in 0u32..200u32,
        gap in 0u32..20u32,
    ) {
        let text = one_item(&format!(
            "[[frames.items]]\ntype = \"rect\"\nid = \"a\"\nx = {ax}\ny = {ay}\nw = 100\nh = 50\nfill = \"#222222\"\n[[frames.items]]\ntype = \"rect\"\nid = \"b\"\nx = {bx}\ny = {by}\nw = 100\nh = 50\nfill = \"#222222\"\n[[frames.items]]\ntype = \"connector\"\nfrom = \"a\"\nto = \"b\"\ngap = {gap}\nstroke = {{ color = \"#ffffff\", width = 2 }}"
        ));
        let laid = layout_design(&text);
        let frame = &laid.frames[0];
        let connector = frame
            .nodes
            .iter()
            .find(|node| matches!(node.body, artboard_core::Body::Connector(_)))
            .unwrap();
        let artboard_core::Body::Connector(laid_connector) = &connector.body else {
            panic!("a connector");
        };
        let a_box = BBox { x: f64::from(ax), y: f64::from(ay), w: 100.0, h: 50.0 };
        let b_box = BBox { x: f64::from(bx), y: f64::from(by), w: 100.0, h: 50.0 };
        // The exit distances of the centre line through each box.
        let (a_centre, b_centre) = (a_box.centre(), b_box.centre());
        let (dx, dy) = (b_centre.0 - a_centre.0, b_centre.1 - a_centre.1);
        let length = (dx * dx + dy * dy).sqrt();
        let (unit_x, unit_y) = (dx / length, dy / length);
        let t_a = artboard_core::layout::exit_distance(a_centre, (unit_x, unit_y), &a_box);
        let t_b = artboard_core::layout::exit_distance(b_centre, (-unit_x, -unit_y), &b_box);
        // The run between the edges decides the reading: with room for
        // both gaps, each endpoint sits one gap past its edge; without
        // room, the route runs edge to edge (the stated fallback).
        let run = length - t_a - t_b;
        for (point, box_, centre, t, other) in [
            (laid_connector.route[0], &a_box, a_centre, t_a, &b_box),
            (*laid_connector.route.last().unwrap(), &b_box, b_centre, t_b, &a_box),
        ] {
            let radial = ((point.0 - centre.0).powi(2) + (point.1 - centre.1).powi(2)).sqrt();
            let other_centre = other.centre();
            let (odx, ody) = (other_centre.0 - centre.0, other_centre.1 - centre.1);
            let other_length = (odx * odx + ody * ody).sqrt();
            let t_again =
                artboard_core::layout::exit_distance(centre, (odx / other_length, ody / other_length), box_);
            prop_assert!((t - t_again).abs() <= 0.01, "the exit distance is not stable");
            if run >= 2.0 * f64::from(gap) {
                prop_assert!(
                    (radial - (t + f64::from(gap))).abs() <= 0.01,
                    "endpoint {point:?} sits {radial} from the centre, expected {t} + {gap}"
                );
            } else {
                prop_assert!(
                    (radial - t).abs() <= 0.01,
                    "endpoint {point:?} sits {radial} from the centre, expected the edge at {t}"
                );
            }
        }
    }
}

/// Text inside a column wraps at the width the container gives it.
#[test]
fn text_in_a_column_wraps_at_the_container_width() {
    let text = one_item(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"column\"\nx = 0\ny = 0\nw = 120\n[[frames.items.items]]\ntype = \"text\"\ntext = \"one two three four\"\nfont = \"sans\"\nsize = 20\nline_height = 20\ncolor = \"#ffffff\"",
        ),
    );
    let laid = layout_design(&text);
    let column = first_node(&laid);
    let artboard_core::Body::Text { lines, .. } = &column.children[0].body else {
        panic!("a text child");
    };
    // The text wraps inside the container's 120 px; unwrapped it would be
    // one line.
    assert!(*lines > 1, "{lines} lines");
}

// ---- grids ----

/// One grid item with children, for the cell tests.
fn grid(columns: u32, geometry: &str, children: &str) -> String {
    one_item(&format!(
        "[[frames.items]]\ntype = \"grid\"\nx = 50\ny = 40\ncolumns = {columns}\n{geometry}\n{children}"
    ))
}

/// One cell child: a rect of an exact size, placed by the grid.
fn cell(w: &str, h: &str) -> String {
    format!("[[frames.items.items]]\ntype = \"rect\"\nw = {w}\nh = {h}\nfill = \"#222222\"\n")
}

/// The boxes of a grid's children, in file order.
fn child_boxes(grid: &artboard_core::Node) -> Vec<BBox> {
    grid.children.iter().map(|child| child.box_).collect()
}

/// Four children land row-major in the cells of a two-column grid: the
/// column width is the inner width with the row's gap taken out, divided
/// by two; each row is as tall as its tallest child.
#[test]
fn a_grid_places_its_children_row_major_in_their_cells() {
    let text = grid(
        2,
        "w = 200\ngap = 10\npadding = 5\n",
        &format!(
            "{}{}{}{}",
            cell("30", "20"),
            cell("40", "10"),
            cell("20", "20"),
            cell("10", "10")
        ),
    );
    let laid = layout_design(&text);
    let grid_node = first_node(&laid);
    // Column width: (200 − 5 − 5 − 10) / 2 = 90. Row heights: 20 and 20.
    // Content height: 5 + 20 + 10 + 20 + 5 = 60.
    assert_eq!(
        grid_node.box_,
        BBox {
            x: 50.0,
            y: 40.0,
            w: 200.0,
            h: 60.0
        }
    );
    assert_eq!(
        child_boxes(grid_node),
        vec![
            BBox {
                x: 55.0,
                y: 45.0,
                w: 30.0,
                h: 20.0
            },
            BBox {
                x: 155.0,
                y: 45.0,
                w: 40.0,
                h: 10.0
            },
            BBox {
                x: 55.0,
                y: 75.0,
                w: 20.0,
                h: 20.0
            },
            BBox {
                x: 155.0,
                y: 75.0,
                w: 10.0,
                h: 10.0
            },
        ]
    );
}

/// A `row_h` fixes every row's height, whatever the children in it.
#[test]
fn a_grid_row_h_fixes_every_row_height() {
    let text = grid(
        2,
        "w = 200\ngap = 10\npadding = 5\nrow_h = 30\n",
        &format!(
            "{}{}{}{}",
            cell("30", "20"),
            cell("40", "10"),
            cell("20", "20"),
            cell("10", "10")
        ),
    );
    let laid = layout_design(&text);
    let grid_node = first_node(&laid);
    // Content height: 5 + 30 + 10 + 30 + 5 = 80; the second row starts at
    // 40 + 5 + 30 + 10 = 85.
    assert_eq!(grid_node.box_.h, 80.0);
    assert_eq!(child_boxes(grid_node)[2].y, 85.0);
    assert_eq!(child_boxes(grid_node)[3].y, 85.0);
}

/// The `align` places a partial last row along the grid's main axis; full
/// rows always start at the left padding.
#[test]
fn the_last_partial_row_sits_by_the_align() {
    let children = format!(
        "{}{}{}",
        cell("20", "20"),
        cell("20", "20"),
        cell("20", "20")
    );
    let laid = |align: &str| {
        let extra = match align {
            "" => String::new(),
            other => format!("align = \"{other}\"\n"),
        };
        let text = grid(2, &format!("w = 200\ngap = 0\n{extra}"), &children);
        layout_design(&text).frames[0].nodes[0].clone()
    };
    // Column width 100, inner width 200, one child in the last row: a row
    // 100 wide in a 200 room.
    let start = laid("");
    assert_eq!(
        (start.children[0].box_.x, start.children[1].box_.x),
        (50.0, 150.0)
    );
    assert_eq!(start.children[2].box_.x, 50.0, "the default align is start");
    let center = laid("center");
    assert_eq!(center.children[2].box_.x, 50.0 + 50.0);
    let end = laid("end");
    assert_eq!(end.children[2].box_.x, 50.0 + 100.0);
}

/// At a zero gap the column width is the design's formula word for word:
/// the content width divided by the columns.
#[test]
fn a_grid_with_zero_gap_divides_the_inner_width_by_the_columns() {
    let text = grid(
        2,
        "w = 200\n",
        &format!("{}{}", cell("30", "20"), cell("40", "10")),
    );
    let laid = layout_design(&text);
    let grid_node = first_node(&laid);
    // Column width: 200 / 2 = 100, no gaps to take out.
    assert_eq!(
        child_boxes(grid_node),
        vec![
            BBox {
                x: 50.0,
                y: 40.0,
                w: 30.0,
                h: 20.0
            },
            BBox {
                x: 150.0,
                y: 40.0,
                w: 40.0,
                h: 10.0
            },
        ]
    );
}

/// A grid that names no `w` sizes itself from its content, with the column
/// width taken from its widest child.
#[test]
fn a_grid_without_a_w_takes_its_column_width_from_the_widest_child() {
    let text = one_item(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"grid\"\nx = 10\ny = 20\ncolumns = 2\ngap = 10\n[[frames.items.items]]\ntype = \"rect\"\nw = 30\nh = 20\nfill = \"#222222\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 40\nh = 10\nfill = \"#222222\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 20\nh = 20\nfill = \"#222222\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 10\nh = 10\nfill = \"#222222\"",
        ),
    );
    let laid = layout_design(&text);
    let grid_node = first_node(&laid);
    // Column width: the widest child, 40. Content: 80 + 10 = 90 wide;
    // rows of 20 and 20 with a 10 gap: 50 tall, no padding.
    assert_eq!(
        grid_node.box_,
        BBox {
            x: 10.0,
            y: 20.0,
            w: 90.0,
            h: 50.0
        }
    );
    assert_eq!(
        child_boxes(grid_node),
        vec![
            BBox {
                x: 10.0,
                y: 20.0,
                w: 30.0,
                h: 20.0
            },
            BBox {
                x: 60.0,
                y: 20.0,
                w: 40.0,
                h: 10.0
            },
            BBox {
                x: 10.0,
                y: 50.0,
                w: 20.0,
                h: 20.0
            },
            BBox {
                x: 60.0,
                y: 50.0,
                w: 10.0,
                h: 10.0
            },
        ]
    );
}

/// A child larger than its cell keeps its own size and overflows the cell:
/// the grid clips nothing; where it collides with a neighbour, the
/// checker's overlap rule reports it.
#[test]
fn a_child_larger_than_its_cell_keeps_its_size_and_overflows() {
    let text = grid(
        2,
        "w = 200\n",
        &format!("{}{}", cell("30", "20"), cell("300", "10")),
    );
    let laid = layout_design(&text);
    let grid_node = first_node(&laid);
    // Column width 100; the second child is 300 wide, starting at its
    // cell's origin and running 200 px past the grid's right edge.
    assert_eq!(
        child_boxes(grid_node)[1],
        BBox {
            x: 150.0,
            y: 40.0,
            w: 300.0,
            h: 10.0
        }
    );
}

/// A percent `w` lays a grid out exactly like the pixel form.
#[test]
fn a_percent_grid_width_lays_out_like_the_pixel_one() {
    let percent = layout_design(&grid(
        2,
        "w = \"25%\"\n",
        &format!(
            "{}{}{}{}",
            cell("30", "20"),
            cell("40", "10"),
            cell("20", "20"),
            cell("10", "10")
        ),
    ));
    let pixel = layout_design(&grid(
        2,
        "w = 200\n",
        &format!(
            "{}{}{}{}",
            cell("30", "20"),
            cell("40", "10"),
            cell("20", "20"),
            cell("10", "10")
        ),
    ));
    let percent = &percent.frames[0].nodes[0];
    let pixel = &pixel.frames[0].nodes[0];
    assert_eq!(percent.box_, pixel.box_);
    assert_eq!(child_boxes(percent), child_boxes(pixel));
}

// ---- distribute ----

/// `distribute = "evenly"` on a row spreads the children with equal gaps,
/// the outer children touching the padding.
#[test]
fn distribute_evenly_spreads_a_row_and_touches_the_padding() {
    let text = one_item(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"row\"\nx = 50\ny = 40\nw = 200\npadding = 10\ndistribute = \"evenly\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 20\nh = 20\nfill = \"#222222\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 20\nh = 20\nfill = \"#222222\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 20\nh = 20\nfill = \"#222222\"",
        ),
    );
    let laid = layout_design(&text);
    let row = first_node(&laid);
    // Inner width 180, children 60 together: the two gaps are 60 each.
    // First at 50 + 10; the last ends at 50 + 200 − 10.
    assert_eq!(
        child_boxes(row),
        vec![
            BBox {
                x: 60.0,
                y: 50.0,
                w: 20.0,
                h: 20.0
            },
            BBox {
                x: 140.0,
                y: 50.0,
                w: 20.0,
                h: 20.0
            },
            BBox {
                x: 220.0,
                y: 50.0,
                w: 20.0,
                h: 20.0
            },
        ]
    );
    assert_eq!((row.box_.w, row.box_.h), (200.0, 40.0));
}

/// The same spread down a column's given height.
#[test]
fn distribute_evenly_spreads_a_column_down_its_height() {
    let text = one_item(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"column\"\nx = 50\ny = 40\nh = 200\npadding = 10\ndistribute = \"evenly\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 30\nh = 20\nfill = \"#222222\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 30\nh = 20\nfill = \"#222222\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 30\nh = 20\nfill = \"#222222\"",
        ),
    );
    let laid = layout_design(&text);
    let column = first_node(&laid);
    let boxes = child_boxes(column);
    // Gaps of 60 down the 180 inner height; the last child's bottom edge
    // is 40 + 200 − 10.
    assert_eq!(
        boxes,
        vec![
            BBox {
                x: 60.0,
                y: 50.0,
                w: 30.0,
                h: 20.0
            },
            BBox {
                x: 60.0,
                y: 130.0,
                w: 30.0,
                h: 20.0
            },
            BBox {
                x: 60.0,
                y: 210.0,
                w: 30.0,
                h: 20.0
            },
        ]
    );
}

/// Distribute replaces the written gap: one written beside it is ignored.
#[test]
fn distribute_replaces_the_written_gap() {
    let text = one_item(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"row\"\nx = 0\ny = 0\nw = 100\ngap = 1000\ndistribute = \"evenly\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 20\nh = 20\nfill = \"#222222\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 20\nh = 20\nfill = \"#222222\"",
        ),
    );
    let laid = layout_design(&text);
    let row = first_node(&laid);
    // The distributed gap is (100 − 40) / 1 = 60, not the written 1000.
    let boxes = child_boxes(row);
    assert_eq!((boxes[0].x, boxes[1].x), (0.0, 80.0));
}

/// One distributed child has no gap to share: it sits at the padding.
#[test]
fn a_distributed_row_of_one_child_touches_the_padding() {
    let text = one_item(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"row\"\nx = 0\ny = 0\nw = 100\npadding = 10\ndistribute = \"evenly\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 20\nh = 20\nfill = \"#222222\"",
        ),
    );
    let laid = layout_design(&text);
    let row = first_node(&laid);
    assert_eq!(
        child_boxes(row)[0],
        BBox {
            x: 10.0,
            y: 10.0,
            w: 20.0,
            h: 20.0
        }
    );
}

// ---- the grid property ----

// Children that fit their cells land in them: every child at its cell's
// origin, none overlapping a sibling, all inside the grid (section 9).
proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn grid_children_that_fit_their_cells_land_in_their_cells(
        count in 1usize..7usize,
        columns in 1u32..5u32,
        gap in 0u32..21u32,
        padding in 0u32..11u32,
        sizes in prop::collection::vec((5u32..31u32, 5u32..31u32), 1..7),
    ) {
        let columns = columns as usize;
        // A grid wide enough that every child fits its cell: the column
        // width is a fixed 40, the row height a fixed 40. Full rows sit at
        // the left padding, so a partial last row never shifts.
        let width = columns * 40 + (columns - 1) * gap as usize + 2 * padding as usize;
        let mut text = one_item(&format!(
            "[[frames.items]]\ntype = \"grid\"\nx = 20\ny = 20\nw = {width}\ncolumns = {columns}\ngap = {gap}\npadding = {padding}\nrow_h = 40\n"
        ));
        for (w, h) in sizes.iter().take(count) {
            text.push_str(&format!(
                "[[frames.items.items]]\ntype = \"rect\"\nw = {w}\nh = {h}\nfill = \"#222222\"\n"
            ));
        }
        let laid = layout_design(&text);
        let grid_node = first_node(&laid);
        let column_width =
            f64::from(width as u32 - 2 * padding - (columns as u32 - 1) * gap) / columns as f64;
        for (index, child) in grid_node.children.iter().enumerate() {
            let box_ = child.box_;
            // The cell origin the child lands at, row-major.
            let (column, row) = (index % columns, index / columns);
            let x = grid_node.box_.x + f64::from(padding) + column as f64 * (column_width + f64::from(gap));
            let y = grid_node.box_.y + f64::from(padding) + row as f64 * (40.0 + f64::from(gap));
            prop_assert!((box_.x - x).abs() <= 0.01, "child {index} at x {}, expected {x}", box_.x);
            prop_assert!((box_.y - y).abs() <= 0.01, "child {index} at y {}, expected {y}", box_.y);
            prop_assert!(box_.x >= grid_node.box_.x && box_.y >= grid_node.box_.y);
            prop_assert!(
                box_.x + box_.w <= grid_node.box_.x + grid_node.box_.w + 0.01
                    && box_.y + box_.h <= grid_node.box_.y + grid_node.box_.h + 0.01
            );
            // No sibling overlaps a sibling.
            for (other, other_box) in grid_node.children.iter().enumerate().take(index) {
                let overlap = box_.intersect(&other_box.box_);
                prop_assert!(
                    overlap.map(|box_| box_.w * box_.h).unwrap_or(0.0) <= 0.01,
                    "children {index} and {other} overlap"
                );
            }
        }
    }
}
