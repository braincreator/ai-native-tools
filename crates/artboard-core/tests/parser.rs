//! The parser, resolver and validator tests: every error code of section 5
//! fires where the design says, located and with its hint, and every
//! problem is reported in one pass.

use agent_contract::ErrorList;
use artboard_core::error::parse;
use artboard_core::validate::validate;
use artboard_core::{Document, RawDesign, resolve};

/// Parses and resolves a design, returning the first error's code.
fn first_error(text: &str) -> String {
    let codes = all_errors(text);
    codes.first().expect("the design must fail").clone()
}

/// Every error a design raises, in order.
fn all_errors(text: &str) -> Vec<String> {
    match parse::<RawDesign>(text) {
        Err(errors) => codes(errors),
        Ok(raw) => match resolve(&raw, text) {
            Err(errors) => codes(errors),
            Ok(document) => match validate(&document) {
                Err(errors) => codes(errors),
                Ok(()) => Vec::new(),
            },
        },
    }
}

fn codes(errors: ErrorList) -> Vec<String> {
    errors.0.iter().map(|error| error.code.clone()).collect()
}

/// A parse that succeeds, for the tests that only need the model.
fn parse_ok(text: &str) -> Document {
    let raw: RawDesign = parse(text).unwrap();
    resolve(&raw, text).unwrap()
}

const BASE: &str = "[output]\nwidth = 800\nheight = 600\n\n[fonts]\nsans = \"sans.ttf\"\n\n[[frames]]\nid = \"poster\"\n";

fn with_item(item: &str) -> String {
    format!("{BASE}{item}")
}

#[test]
fn a_syntax_error_is_input_toml_located() {
    let errors = parse::<RawDesign>("a = \"unterminated\n").unwrap_err();
    assert_eq!(errors.0[0].code, "INPUT_TOML");
    assert_eq!(errors.0[0].location.as_ref().unwrap().line, 1);
}

#[test]
fn an_unknown_key_gets_the_closest_known_key_its_hint() {
    let text = format!("{BASE}grids = 8\n");
    let errors = parse::<RawDesign>(&text).unwrap_err();
    assert_eq!(errors.0[0].code, "INPUT_UNKNOWN_KEY");
    assert!(
        errors.0[0].hint.contains("did you mean `grid`"),
        "{}",
        errors.0[0].hint
    );
}

#[test]
fn a_wrong_shape_is_input_type_with_a_location() {
    let text = format!("{BASE}grid = \"eight\"\n");
    let errors = parse::<RawDesign>(&text).unwrap_err();
    assert_eq!(errors.0[0].code, "INPUT_TYPE");
    assert!(errors.0[0].location.is_some());
}

#[test]
fn a_frame_without_an_id_is_refused() {
    let text = "[output]\nwidth = 1\nheight = 1\n\n[[frames]]\ngrid = 8\n";
    let errors = parse::<RawDesign>(text).unwrap_err();
    assert_eq!(errors.0[0].code, "INPUT_TYPE");
}

#[test]
fn two_frames_sharing_an_id_is_input_duplicate_id() {
    let text = format!("{BASE}[[frames]]\nid = \"poster\"\n");
    assert_eq!(all_errors(&text), ["INPUT_DUPLICATE_ID"]);
}

#[test]
fn two_items_of_one_frame_sharing_an_id_is_input_duplicate_id() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nid = \"a\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\n[[frames.items]]\ntype = \"rect\"\nid = \"a\"\nx = 2\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_DUPLICATE_ID"]);
}

#[test]
fn the_output_range_is_input_output() {
    for (width, height) in [(0, 600), (800, 0), (8193, 600), (800, 8193)] {
        let text = format!(
            "[output]\nwidth = {width}\nheight = {height}\n\n[[frames]]\nid = \"poster\"\n"
        );
        assert_eq!(all_errors(&text), ["INPUT_OUTPUT"], "{width}x{height}");
    }
    // The range's own boundary: 8192 is allowed, 8193 is not.
    let edge = "[output]\nwidth = 8192\nheight = 8192\n\n[[frames]]\nid = \"poster\"\n";
    assert!(all_errors(edge).is_empty());
}

#[test]
fn a_design_without_frames_is_input_output() {
    let text = "frames = []\n[output]\nwidth = 100\nheight = 100\n";
    assert_eq!(all_errors(text), ["INPUT_OUTPUT"]);
}

#[test]
fn an_unknown_variable_is_input_var_unknown_naming_it() {
    let text = with_item(
        "[[frames.items]]\ntype = \"text\"\ntext = \"${greeting}\"\nfont = \"sans\"\nsize = 24\ncolor = \"#fff\"\nx = 0\ny = 0\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_VAR_UNKNOWN"]);
}

#[test]
fn a_known_variable_is_substituted() {
    let text = "[output]\nwidth = 10\nheight = 10\n\n[vars]\nproduct = \"artboard\"\n\n[fonts]\nsans = \"sans.ttf\"\n\n[[frames]]\nid = \"f\"\n[[frames.items]]\ntype = \"text\"\ntext = \"${product}!\"\nfont = \"sans\"\nsize = 8\ncolor = \"#fff\"\nx = 0\ny = 0\n";
    let document = parse_ok(text);
    let artboard_core::Item::Text(text_item) = &document.frames[0].items[0] else {
        panic!("a text")
    };
    assert_eq!(text_item.text, "artboard!");
}

#[test]
fn a_malformed_color_is_input_color() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#12\"\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_COLOR"]);
}

#[test]
fn an_unknown_palette_name_is_input_color() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"nope\"\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_COLOR"]);
}

#[test]
fn a_palette_name_resolves_and_channels_read() {
    let text = "[output]\nwidth = 10\nheight = 10\n\n[palette]\nink = \"#f0f0f5\"\naccent = [30, 144, 255]\n\n[[frames]]\nid = \"f\"\n[[frames.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"accent\"\n";
    let document = parse_ok(text);
    let artboard_core::Item::Rect(rect) = &document.frames[0].items[0] else {
        panic!("a rect")
    };
    assert_eq!(
        rect.fill,
        Some(artboard_core::Fill::Solid(artboard_core::Color::opaque(
            30, 144, 255
        )))
    );
}

#[test]
fn an_unknown_font_is_input_font_unknown_with_the_known_names() {
    let text = with_item(
        "[[frames.items]]\ntype = \"text\"\ntext = \"hi\"\nfont = \"display\"\nsize = 8\ncolor = \"#fff\"\nx = 0\ny = 0\n",
    );
    let text_code = first_error(&text);
    assert_eq!(text_code, "INPUT_FONT_UNKNOWN");
    // The hint names the fonts the file declares.
    let raw: RawDesign = parse(&text).unwrap();
    let _ = raw;
    let errors = match parse::<RawDesign>(&text) {
        Err(errors) => errors,
        Ok(raw) => resolve(&raw, &text).unwrap_err(),
    };
    assert!(errors.0[0].hint.contains("sans"), "{}", errors.0[0].hint);
}

#[test]
fn a_negative_size_is_input_item_geometry() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = -10\nh = 1\nfill = \"#fff\"\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_ITEM_GEOMETRY"]);
}

#[test]
fn an_image_without_a_size_is_input_item_geometry() {
    let text =
        with_item("[[frames.items]]\ntype = \"image\"\npath = \"img/logo.png\"\nx = 0\ny = 0\n");
    assert_eq!(all_errors(&text), ["INPUT_ITEM_GEOMETRY"]);
}

#[test]
fn a_connector_with_neither_form_is_input_item_geometry() {
    let text = with_item(
        "[[frames.items]]\ntype = \"connector\"\nstroke = { color = \"#fff\", width = 1 }\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_ITEM_GEOMETRY"]);
}

#[test]
fn a_connector_with_both_forms_is_input_item_geometry() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nid = \"a\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\n[[frames.items]]\ntype = \"connector\"\nfrom = \"a\"\nto = \"a\"\nx1 = 0\ny1 = 0\nx2 = 1\ny2 = 1\nstroke = { color = \"#fff\", width = 1 }\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_ITEM_GEOMETRY"]);
}

#[test]
fn a_connector_with_half_the_free_form_is_input_item_geometry() {
    let text = with_item(
        "[[frames.items]]\ntype = \"connector\"\nx1 = 0\ny1 = 0\nstroke = { color = \"#fff\", width = 1 }\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_ITEM_GEOMETRY"]);
}

#[test]
fn a_connector_naming_one_end_is_input_item_geometry() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nid = \"a\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\n[[frames.items]]\ntype = \"connector\"\nfrom = \"a\"\nstroke = { color = \"#fff\", width = 1 }\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_ITEM_GEOMETRY"]);
}

#[test]
fn a_connector_naming_no_id_is_input_ref_unknown() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nid = \"a\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\n[[frames.items]]\ntype = \"connector\"\nfrom = \"a\"\nto = \"ghost\"\nstroke = { color = \"#fff\", width = 1 }\n",
    );
    let text_code = first_error(&text);
    assert_eq!(text_code, "INPUT_REF_UNKNOWN");
    // The hint names the ids the frame's items carry.
    let errors = resolve(&parse::<RawDesign>(&text).unwrap(), &text).unwrap_err();
    assert!(errors.0[0].hint.contains("`a`"), "{}", errors.0[0].hint);
}

#[test]
fn a_connector_may_name_an_id_written_after_it() {
    let text = with_item(
        "[[frames.items]]\ntype = \"connector\"\nfrom = \"late\"\nto = \"late\"\nstroke = { color = \"#fff\", width = 1 }\n[[frames.items]]\ntype = \"rect\"\nid = \"late\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\n",
    );
    assert!(all_errors(&text).is_empty());
}

#[test]
fn a_child_of_a_container_with_a_position_is_input_layout() {
    let text = with_item(
        "[[frames.items]]\ntype = \"row\"\nx = 0\ny = 0\n[[frames.items.items]]\ntype = \"rect\"\nx = 1\ny = 1\nw = 1\nh = 1\nfill = \"#fff\"\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_LAYOUT"]);
}

#[test]
fn a_rooted_item_without_a_position_is_input_type() {
    let text = with_item("[[frames.items]]\ntype = \"rect\"\nw = 1\nh = 1\nfill = \"#fff\"\n");
    assert_eq!(all_errors(&text), ["INPUT_TYPE"]);
}

#[test]
fn a_rooted_item_with_only_one_of_x_and_y_is_input_type() {
    let text =
        with_item("[[frames.items]]\ntype = \"rect\"\nx = 1\nw = 1\nh = 1\nfill = \"#fff\"\n");
    assert_eq!(all_errors(&text), ["INPUT_TYPE"]);
}

#[test]
fn nesting_deeper_than_eight_is_input_layout() {
    // Nine nested rows: the rect child of the ninth is at depth 9.
    let nested = |rows: usize| {
        let mut text = String::from(BASE);
        for level in 1..=rows {
            let header = format!("[[frames{}]]", ".items".repeat(level));
            text.push_str(&header);
            text.push('\n');
            // Only the outermost row carries a position: a nested row is
            // placed by the row that holds it.
            let position = if level == 1 { "x = 0\ny = 0\n" } else { "" };
            text.push_str(&format!("type = \"row\"\n{position}"));
        }
        let leaf = format!("[[frames{}]]", ".items".repeat(rows + 1));
        text.push_str(&leaf);
        text.push_str("\ntype = \"rect\"\nw = 1\nh = 1\nfill = \"#fff\"\n");
        text
    };
    assert_eq!(
        all_errors(&nested(9)),
        ["INPUT_LAYOUT"],
        "the ninth level reports"
    );
    // Eight levels are allowed: the rect child of the eighth is at depth 8.
    assert!(all_errors(&nested(8)).is_empty(), "the eighth level passes");
}

#[test]
fn an_allow_without_a_reason_is_input_allow() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nid = \"badge\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\nallow = [\"overlap\"]\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_ALLOW"]);
}

#[test]
fn an_empty_reason_is_input_allow() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nid = \"badge\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\nallow = [\"overlap\"]\nreason = \"   \"\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_ALLOW"]);
}

#[test]
fn an_allow_naming_an_unknown_rule_is_input_allow() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nid = \"badge\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\nallow = [\"harmony\"]\nreason = \"because\"\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_ALLOW"]);
}

#[test]
fn an_allow_naming_a_real_rule_passes() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nid = \"badge\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\nallow = [\"overlap\", \"off_grid\"]\nreason = \"on purpose\"\n",
    );
    assert!(all_errors(&text).is_empty());
}

#[test]
fn every_problem_is_reported_in_one_pass() {
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = -1\nh = 1\nfill = \"#12\"\n[[frames.items]]\ntype = \"text\"\ntext = \"${missing}\"\nfont = \"ghost\"\nsize = 0\ncolor = \"#fff\"\nx = 0\ny = 0\n",
    );
    let codes = all_errors(&text);
    assert_eq!(codes.len(), 5, "{codes:?}");
    assert!(codes.contains(&"INPUT_ITEM_GEOMETRY".to_owned()));
    assert!(codes.contains(&"INPUT_COLOR".to_owned()));
    assert!(codes.contains(&"INPUT_VAR_UNKNOWN".to_owned()));
    assert!(codes.contains(&"INPUT_FONT_UNKNOWN".to_owned()));
}

#[test]
fn a_text_needs_a_positive_size_and_line_height() {
    let text = with_item(
        "[[frames.items]]\ntype = \"text\"\ntext = \"hi\"\nfont = \"sans\"\nsize = 0\ncolor = \"#fff\"\nx = 0\ny = 0\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_ITEM_GEOMETRY"]);
    let text = with_item(
        "[[frames.items]]\ntype = \"text\"\ntext = \"hi\"\nfont = \"sans\"\nsize = 10\nline_height = -1\ncolor = \"#fff\"\nx = 0\ny = 0\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_ITEM_GEOMETRY"]);
}

#[test]
fn a_design_of_one_frame_parses_to_the_item_labels() {
    // The labels: an item's id when it has one, else its type and its
    // depth-first position in file order, counted from 1.
    let text = with_item(
        "[[frames.items]]\ntype = \"rect\"\nid = \"named\"\nx = 0\ny = 0\nw = 1\nh = 1\nfill = \"#fff\"\n[[frames.items]]\ntype = \"text\"\ntext = \"x\"\nfont = \"sans\"\nsize = 8\ncolor = \"#fff\"\nx = 0\ny = 0\n",
    );
    let document = parse_ok(&text);
    assert_eq!(document.frames[0].items[0].label(), "named");
    assert_eq!(document.frames[0].items[1].label(), "text 2");
}

// ---- grid and distribute ----

/// A grid parses and resolves into a container with its own keys: the
/// columns count, the row height, the align for the partial row.
#[test]
fn a_grid_parses_and_resolves_with_its_own_keys() {
    let text = with_item(
        "[[frames.items]]\ntype = \"grid\"\nid = \"cards\"\nx = 10\ny = 20\nw = 400\nh = 200\ncolumns = 2\ngap = 8\npadding = [4, 6]\nrow_h = 90\nalign = \"center\"\nradius = 12\nfill = \"#161a22\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 10\nh = 10\nfill = \"#fff\"\n",
    );
    let document = parse_ok(&text);
    let artboard_core::Item::Container(grid) = &document.frames[0].items[0] else {
        panic!("a grid")
    };
    assert_eq!(grid.axis, artboard_core::Axis::Grid);
    assert_eq!(grid.axis.name(), "grid");
    assert_eq!(grid.columns, Some(2));
    assert_eq!(grid.row_h, Some(90.0));
    assert_eq!(grid.align, artboard_core::CrossAlign::Center);
    assert_eq!(grid.gap, 8.0);
    assert_eq!(grid.padding.0, [4.0, 6.0, 4.0, 6.0]);
    assert_eq!(grid.w, Some(400.0));
    assert_eq!(grid.h, Some(200.0));
    assert!(!grid.distribute);
    assert_eq!(grid.items.len(), 1);
}

/// `type = "grid"` parses: the stage's `INPUT_TYPE` refusal of an unknown
/// item type is gone.
#[test]
fn a_grid_is_no_longer_an_unknown_item_type() {
    let text = with_item("[[frames.items]]\ntype = \"grid\"\nx = 0\ny = 0\nw = 100\ncolumns = 2\n");
    assert!(all_errors(&text).is_empty(), "{:?}", all_errors(&text));
}

/// `distribute = "evenly"` parses on a row or a column and resolves to the
/// distribute flag.
#[test]
fn a_line_container_accepts_distribute_evenly() {
    for kind in ["row", "column"] {
        let size = if kind == "row" { "w = 200" } else { "h = 200" };
        let text = with_item(&format!(
            "[[frames.items]]\ntype = \"{kind}\"\nx = 0\ny = 0\n{size}\ndistribute = \"evenly\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 10\nh = 10\nfill = \"#fff\"\n"
        ));
        assert!(
            all_errors(&text).is_empty(),
            "{kind}: {:?}",
            all_errors(&text)
        );
        let document = parse_ok(&text);
        let artboard_core::Item::Container(container) = &document.frames[0].items[0] else {
            panic!("a container")
        };
        assert!(container.distribute, "{kind}");
        assert_eq!(container.columns, None, "{kind} names no columns");
    }
}

/// A container keeps its own keys to itself: a `row` names no `columns`,
/// and a `grid` names no `distribute`.
#[test]
fn a_container_names_only_the_keys_of_its_type() {
    let row = with_item(
        "[[frames.items]]\ntype = \"row\"\nx = 0\ny = 0\ncolumns = 2\n[[frames.items.items]]\ntype = \"rect\"\nw = 1\nh = 1\nfill = \"#fff\"\n",
    );
    assert_eq!(all_errors(&row), ["INPUT_UNKNOWN_KEY"]);
    let grid = with_item(
        "[[frames.items]]\ntype = \"grid\"\nx = 0\ny = 0\nw = 100\ncolumns = 2\ndistribute = \"evenly\"\n",
    );
    assert_eq!(all_errors(&grid), ["INPUT_UNKNOWN_KEY"]);
}

/// `columns` is required: a grid without it is refused at parse time, like
/// every missing field.
#[test]
fn a_grid_without_columns_is_refused() {
    let text = with_item("[[frames.items]]\ntype = \"grid\"\nx = 0\ny = 0\nw = 100\n");
    assert_eq!(all_errors(&text), ["INPUT_TYPE"]);
}

/// Zero columns divide nothing: the count must be at least one.
#[test]
fn a_grid_with_zero_columns_is_input_item_geometry() {
    let text = with_item("[[frames.items]]\ntype = \"grid\"\nx = 0\ny = 0\nw = 100\ncolumns = 0\n");
    assert_eq!(all_errors(&text), ["INPUT_ITEM_GEOMETRY"]);
}

/// A child of a grid is placed by the grid, like a child of a row or a
/// column: it names no position.
#[test]
fn a_child_of_a_grid_with_a_position_is_input_layout() {
    let text = with_item(
        "[[frames.items]]\ntype = \"grid\"\nx = 0\ny = 0\nw = 100\ncolumns = 2\n[[frames.items.items]]\ntype = \"rect\"\nx = 1\ny = 1\nw = 1\nh = 1\nfill = \"#fff\"\n",
    );
    assert_eq!(all_errors(&text), ["INPUT_LAYOUT"]);
    let errors = resolve(&parse::<RawDesign>(&text).unwrap(), &text).unwrap_err();
    assert!(
        errors.0[0].message.contains("row, column or grid"),
        "{}",
        errors.0[0].message
    );
}

/// Distributing needs a main-axis size to spread within: a row without a
/// `w`, a column without an `h`, is a layout shape the file cannot answer.
#[test]
fn distribute_without_a_main_axis_size_is_input_layout() {
    let row = with_item(
        "[[frames.items]]\ntype = \"row\"\nx = 0\ny = 0\ndistribute = \"evenly\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 1\nh = 1\nfill = \"#fff\"\n",
    );
    assert_eq!(all_errors(&row), ["INPUT_LAYOUT"]);
    let column = with_item(
        "[[frames.items]]\ntype = \"column\"\nx = 0\ny = 0\ndistribute = \"evenly\"\n[[frames.items.items]]\ntype = \"rect\"\nw = 1\nh = 1\nfill = \"#fff\"\n",
    );
    assert_eq!(all_errors(&column), ["INPUT_LAYOUT"]);
    // With the size, both are fine.
    let row = row.replace("distribute", "w = 100\ndistribute");
    assert!(all_errors(&row).is_empty());
    let column = column.replace("distribute", "h = 100\ndistribute");
    assert!(all_errors(&column).is_empty());
}

/// A negative or non-finite row height is a broken size.
#[test]
fn a_broken_row_h_is_input_item_geometry() {
    let negative = with_item(
        "[[frames.items]]\ntype = \"grid\"\nx = 0\ny = 0\nw = 100\ncolumns = 2\nrow_h = -8\n",
    );
    assert_eq!(all_errors(&negative), ["INPUT_ITEM_GEOMETRY"]);
    let infinite = with_item(
        "[[frames.items]]\ntype = \"grid\"\nx = 0\ny = 0\nw = 100\ncolumns = 2\nrow_h = inf\n",
    );
    assert_eq!(all_errors(&infinite), ["INPUT_ITEM_GEOMETRY"]);
}

/// A grid's `w` reads percents like any size: the percent form against the
/// output width resolves to the pixel form.
#[test]
fn a_grid_width_reads_percent_and_pixel_forms_alike() {
    let percent =
        with_item("[[frames.items]]\ntype = \"grid\"\nx = 0\ny = 0\nw = \"50%\"\ncolumns = 2\n");
    let pixel =
        with_item("[[frames.items]]\ntype = \"grid\"\nx = 0\ny = 0\nw = 400\ncolumns = 2\n");
    let percent = parse_ok(&percent);
    let pixel = parse_ok(&pixel);
    let artboard_core::Item::Container(percent) = &percent.frames[0].items[0] else {
        panic!("a grid")
    };
    let artboard_core::Item::Container(pixel) = &pixel.frames[0].items[0] else {
        panic!("a grid")
    };
    assert_eq!(percent.w, pixel.w);
    assert_eq!(percent.w, Some(400.0));
}
