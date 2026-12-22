//! The checker's tests: one design per rule that fires it, each with the
//! readings the plan states — fires, does not fire near the boundary, and
//! the boundary itself. The fixture registry at the bottom fails when a
//! rule of `rules_version 1` has no fixture.

use std::collections::BTreeMap;

use artboard_core::error::parse;
use artboard_core::layout::layout;
use artboard_core::schema::LintReport;
use artboard_core::{RawDesign, TextSystem, lint, resolve, validate};

const INTER: &[u8] = include_bytes!("fixtures/fonts/Inter.ttf");

/// The base design every fixture builds on: an 800 by 600 canvas, one
/// frame, the fonts the text fixtures name. The items come after.
fn design(items: &str, frame_extra: &str) -> String {
    format!(
        "[output]\nwidth = 800\nheight = 600\n\n[fonts]\nsans = \"inter.ttf\"\nsans_bold = \"inter.ttf\"\n\n[[frames]]\nid = \"poster\"\n{frame_extra}\n{items}"
    )
}

/// The text system the layout shapes with: the fixture font alone.
fn text_system() -> TextSystem {
    TextSystem::new(vec![
        ("sans".to_owned(), INTER.to_vec()),
        ("sans_bold".to_owned(), INTER.to_vec()),
    ])
    .unwrap()
}

/// Runs the whole pipeline over a design and returns the report.
fn check(text: &str) -> LintReport {
    let raw: RawDesign = parse(text).unwrap();
    let document = resolve(&raw, text).unwrap();
    validate(&document).unwrap();
    let mut text_system = text_system();
    let sizes: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    let laid = layout(&document, &mut text_system, &sizes).unwrap();
    lint(&laid)
}

/// The rules that fired, in the report's order.
fn rules(report: &LintReport) -> Vec<&str> {
    report
        .findings
        .iter()
        .map(|finding| finding.rule.as_str())
        .collect()
}

/// One rect item, 100 by 100, with extras.
fn rect(id: &str, x: &str, y: &str, extras: &str) -> String {
    rect_sized(id, x, y, "100", "100", extras)
}

/// One rect item of an exact size, with extras.
fn rect_sized(id: &str, x: &str, y: &str, w: &str, h: &str, extras: &str) -> String {
    format!(
        "[[frames.items]]\ntype = \"rect\"\nid = \"{id}\"\nx = {x}\ny = {y}\nw = {w}\nh = {h}\nfill = \"#222222\"\n{extras}\n"
    )
}

/// One text item, for the text rules.
fn text(id: &str, extra: &str) -> String {
    format!(
        "[[frames.items]]\ntype = \"text\"\nid = \"{id}\"\ntext = \"short\"\nfont = \"sans\"\nsize = 20\nline_height = 24\ncolor = \"#ffffff\"\nx = 0\ny = 0\n{extra}\n"
    )
}

/// One free connector, for the crossing rules.
fn connector(id: &str, x2: &str, y1: &str, y2: &str) -> String {
    format!(
        "[[frames.items]]\ntype = \"connector\"\nid = \"{id}\"\nx1 = 0\ny1 = {y1}\nx2 = {x2}\ny2 = {y2}\nstroke = {{ color = \"#ffffff\", width = 2 }}\n"
    )
}

// ---- overlap ----

/// Two boxes intersecting by 2,500 px²: far past the tolerance, with the
/// area and the labels in the message.
#[test]
fn overlap_fires_when_two_boxes_intersect() {
    let text = design(&(rect("a", "0", "0", "") + &rect("b", "50", "50", "")), "");
    let report = check(&text);
    assert_eq!(rules(&report), ["overlap"]);
    let finding = &report.findings[0];
    assert_eq!(finding.severity, artboard_core::Severity::Error);
    assert_eq!(finding.items, ["a", "b"]);
    assert!(
        finding
            .message
            .contains("overlap by 2500 px² in frame `poster`"),
        "{}",
        finding.message
    );
}

/// A sliver of about 0.008 px² — below the 0.01 px² noise tolerance — is
/// float noise, not an overlap (the stated reading: fires above 0.01).
#[test]
fn overlap_below_the_noise_tolerance_does_not_fire() {
    // 100-wide boxes overlapping 0.00008 px in x: the area is 0.008 px².
    let text = design(&rect("a", "0", "0", ""), &rect("b", "99.99992", "0", ""));
    let report = check(&text);
    assert!(!rules(&report).contains(&"overlap"), "{:?}", rules(&report));
}

/// Edges that touch — a zero-area intersection — never overlap, and an
/// area just above the tolerance does: the boundary is exclusive at the
/// tolerance and excluded at zero.
#[test]
fn overlap_touching_edges_do_not_overlap_and_just_above_the_tolerance_fires() {
    // b starts exactly at a's right edge: zero area.
    let touching = design(&rect("a", "0", "0", ""), &rect("b", "100", "0", ""));
    assert!(!rules(&check(&touching)).contains(&"overlap"));
    // b overlaps exactly 2^-8 px into a 4 px tall band: the area is
    // 2^-8 × 4 = 0.015625 px², exact in f64, above the tolerance.
    let above = design(
        &(rect_sized("a", "0", "0", "100", "4", "")
            + &rect_sized("b", "99.99609375", "0", "100", "4", "")),
        "",
    );
    assert_eq!(rules(&check(&above)), ["overlap"]);
}

// ---- canvas_overflow ----

/// A box that reaches 14 px past the frame's right edge fires, with the
/// side and the distance in the message.
#[test]
fn canvas_overflow_fires_when_a_box_leaves_the_frame() {
    let text = design(&rect_sized("wide", "700", "0", "114", "100", ""), "");
    let report = check(&text);
    assert_eq!(rules(&report), ["canvas_overflow"]);
    let finding = &report.findings[0];
    assert!(
        finding
            .message
            .contains("leaves the frame by 14 px on the right"),
        "{}",
        finding.message
    );
}

/// A box 0.005 px past the edge is float noise: the tolerance is 0.01 px
/// per side (the stated reading), so it does not fire.
#[test]
fn canvas_overflow_within_the_noise_tolerance_does_not_fire() {
    // x + w = 800.005, which is 0.005 past the right edge.
    let text = design(&rect_sized("wide", "700.005", "0", "100", "100", ""), "");
    let report = check(&text);
    assert!(
        !rules(&report).contains(&"canvas_overflow"),
        "{:?}",
        rules(&report)
    );
}

/// The boundary itself: a box that ends exactly at the edge does not fire;
/// 0.02 px past does.
#[test]
fn canvas_overflow_at_the_edge_does_not_fire_and_past_it_does() {
    let at_edge = design(&rect_sized("wide", "700", "0", "100", "100", ""), "");
    assert!(
        check(&at_edge).findings.is_empty(),
        "the box ends at the edge"
    );
    let past = design(&rect_sized("wide", "700", "0", "100.02", "100", ""), "");
    assert_eq!(rules(&check(&past)), ["canvas_overflow"]);
}

// ---- text_overflow ----

/// A wrapped text that needs more height than its declared box fires, with
/// the numbers in the message. The line count is what Inter shapes these
/// words into at this width — the fixture font is pinned by its checksum,
/// so the numbers are stable.
#[test]
fn text_overflow_fires_when_the_text_needs_more_height_than_its_box() {
    // 60 px wide, line_height 24: the words wrap onto four lines of 24 px
    // each = 96 px needed, against a declared h of 40 px.
    let text = design(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"text\"\nid = \"body\"\ntext = \"one two three four\"\nfont = \"sans\"\nsize = 24\nline_height = 24\nw = 60\nh = 40\ncolor = \"#ffffff\"\nx = 0\ny = 0",
        ),
        "",
    );
    let report = check(&text);
    assert_eq!(rules(&report), ["text_overflow"]);
    let finding = &report.findings[0];
    assert!(
        finding
            .message
            .starts_with("text `body` needs 96 px (4 lines) but its box is 40 px"),
        "{}",
        finding.message
    );
}

/// Needing exactly the box's height fits: the check is strictly above,
/// with the noise tolerance on top (the stated reading).
#[test]
fn text_overflow_needing_exactly_the_box_height_does_not_fire() {
    // One line of 24 px against a declared h of 24 px.
    let text = design(&text("body", "h = 24"), "");
    assert!(check(&text).findings.is_empty());
}

/// The boundary itself: 0.005 px over the box is noise and does not fire;
/// 0.02 px over does.
#[test]
fn text_overflow_the_boundary_is_strictly_above_the_box_beyond_the_tolerance() {
    // One line needs 24 px; a box 0.005 px short is within the tolerance,
    // one 0.02 px short is over it.
    assert!(
        check(&design(&text("body", "h = 23.995"), ""))
            .findings
            .is_empty()
    );
    assert_eq!(
        rules(&check(&design(&text("body", "h = 23.98"), ""))),
        ["text_overflow"]
    );
}

// ---- missing_glyph ----

/// A character no font of the chain has fires, with the count, the font,
/// the first character and its code point.
#[test]
fn missing_glyph_fires_for_a_character_no_font_has() {
    // U+2603 SNOWMAN is not in Inter.
    let text = design(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"text\"\nid = \"note\"\ntext = \"a ☃\"\nfont = \"sans\"\nsize = 24\ncolor = \"#ffffff\"\nx = 0\ny = 0",
        ),
        "",
    );
    let report = check(&text);
    assert_eq!(rules(&report), ["missing_glyph"]);
    let finding = &report.findings[0];
    assert!(
        finding
            .message
            .contains("1 character has no glyph in `sans` in text `note`, first '☃' (U+2603)"),
        "{}",
        finding.message
    );
}

/// A character the first font has never fires, whatever the fallback
/// names: the chain is tried in order and the first hit wins.
#[test]
fn missing_glyph_does_not_fire_when_the_first_font_covers() {
    let text = design(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"text\"\nid = \"note\"\ntext = \"plain words\"\nfont = \"sans\"\nfallback = [\"sans_bold\"]\nsize = 24\ncolor = \"#ffffff\"\nx = 0\ny = 0",
        ),
        "",
    );
    assert!(check(&text).findings.is_empty());
}

/// The boundary: every uncovered character counts, and the message names
/// the first of them.
#[test]
fn missing_glyph_counts_every_uncovered_character_and_names_the_first() {
    // Two snowmen and one umbrella, all uncovered: three characters, the
    // first being the snowman the text starts with.
    let text = design(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"text\"\nid = \"note\"\ntext = \"☃☂☃\"\nfont = \"sans\"\nsize = 24\ncolor = \"#ffffff\"\nx = 0\ny = 0",
        ),
        "",
    );
    let report = check(&text);
    assert_eq!(rules(&report), ["missing_glyph"]);
    assert!(
        report.findings[0]
            .message
            .starts_with("3 characters have no glyph in `sans` in text `note`, first '☃' (U+2603)"),
        "{}",
        report.findings[0].message
    );
}

// ---- connector_crosses ----

/// A route through the middle of an uninvolved item fires, with the
/// distance inside in the message.
#[test]
fn connector_crosses_fires_when_the_route_passes_through_an_item() {
    let items = rect("block", "300", "200", "") + &connector("link", "800", "250", "250");
    let text = design(&items, "");
    let report = check(&text);
    assert_eq!(rules(&report), ["connector_crosses"]);
    let finding = &report.findings[0];
    assert!(
        finding
            .message
            .starts_with("connector `link` crosses item `block`, 100 px of it inside"),
        "{}",
        finding.message
    );
}

/// A route that stops 0.005 px short of the box keeps nothing inside: no
/// finding (the stated reading: fires above 0.01 px of route length).
#[test]
fn connector_crosses_short_of_the_box_does_not_fire() {
    let items = rect("block", "300", "200", "") + &connector("link", "299.995", "250", "250");
    assert!(check(&design(&items, "")).findings.is_empty());
}

/// The boundary itself: a route that ends exactly on the box's edge keeps
/// zero length inside and does not fire; 0.02 px past it does.
#[test]
fn connector_crosses_at_the_edge_does_not_fire_and_past_it_does() {
    let at_edge = design(
        &(rect("block", "300", "200", "") + &connector("link", "300", "250", "250")),
        "",
    );
    assert!(check(&at_edge).findings.is_empty());
    let past = design(
        &(rect("block", "300", "200", "") + &connector("link", "300.02", "250", "250")),
        "",
    );
    assert_eq!(rules(&check(&past)), ["connector_crosses"]);
}

// ---- contrast ----

/// Text below the 4.5:1 ratio for its size fires, with the ratio and the
/// threshold in the message.
#[test]
fn contrast_fires_below_the_ratio_for_its_size_class() {
    // White background, #888888 text at 16 px: 3.5:1 against 4.5:1.
    let text = design(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"text\"\nid = \"caption\"\ntext = \"dim\"\nfont = \"sans\"\nsize = 16\ncolor = \"#888888\"\nx = 10\ny = 10",
        ),
        "background = \"#ffffff\"",
    );
    let report = check(&text);
    assert_eq!(rules(&report), ["contrast"]);
    assert_eq!(
        report.findings[0].severity,
        artboard_core::Severity::Warning
    );
    assert!(
        report.findings[0]
            .message
            .starts_with("text `caption` on `poster` has contrast 3.5:1, needs 4.5:1"),
        "{}",
        report.findings[0].message
    );
}

/// Just above the threshold: white on #767676 is 4.54:1 and passes.
#[test]
fn contrast_at_or_above_the_ratio_does_not_fire() {
    let text = design(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"text\"\nid = \"caption\"\ntext = \"dim\"\nfont = \"sans\"\nsize = 16\ncolor = \"#767676\"\nx = 10\ny = 10",
        ),
        "background = \"#ffffff\"",
    );
    assert!(check(&text).findings.is_empty());
}

/// The boundary between the size classes: the same 2.99:1 text warns at
/// 16 px and still warns at 24 px (2.99 is below 3 too), while 3.03:1
/// passes at 24 px and warns at 16 px.
#[test]
fn contrast_the_large_text_boundary_is_three_to_one() {
    let build = |color: &str, size: u32| {
        design(
            &format!(
                "[[frames.items]]\ntype = \"text\"\nid = \"caption\"\ntext = \"dim\"\nfont = \"sans\"\nsize = {size}\ncolor = \"{color}\"\nx = 10\ny = 10"
            ),
            "background = \"#ffffff\"",
        )
    };
    // #959595 on white is 2.99:1: a warning at 16 px (needs 4.5) and at
    // 24 px (needs 3, and 2.99 is still below it).
    assert_eq!(rules(&check(&build("#959595", 16))), ["contrast"]);
    assert_eq!(rules(&check(&build("#959595", 24))), ["contrast"]);
    // #949494 on white is 3.03:1: passes at 24 px, warns at 16 px.
    assert!(check(&build("#949494", 24)).findings.is_empty());
    assert_eq!(rules(&check(&build("#949494", 16))), ["contrast"]);
}

// ---- spacing ----

/// Three siblings aligned on one axis whose consecutive gaps differ fire
/// once, with the gaps in the message.
#[test]
fn spacing_fires_when_aligned_siblings_have_unequal_gaps() {
    let items = rect("a", "0", "0", "") + &rect("b", "0", "112", "") + &rect("c", "0", "232", "");
    let text = design(&items, "");
    let report = check(&text);
    assert_eq!(rules(&report), ["spacing"]);
    let finding = &report.findings[0];
    assert!(
        finding
            .message
            .contains("items `a`, `b`, `c` stack with gaps 12 px and 20 px"),
        "{}",
        finding.message
    );
}

/// Gaps exactly 1 px apart are not unequal (the design: more than 1 px
/// apart) — the boundary is inclusive at one.
#[test]
fn spacing_gaps_one_pixel_apart_do_not_fire() {
    // Gaps 12 and 13.
    let items = rect("a", "0", "0", "") + &rect("b", "0", "112", "") + &rect("c", "0", "225", "");
    assert!(check(&design(&items, "")).findings.is_empty());
}

/// The boundary itself: 1.01 px apart fires; the same siblings with equal
/// gaps do not.
#[test]
fn spacing_gaps_just_over_one_pixel_apart_fire() {
    // Gaps 12 and 13.01.
    let items =
        rect("a", "0", "0", "") + &rect("b", "0", "112", "") + &rect("c", "0", "225.01", "");
    assert_eq!(rules(&check(&design(&items, ""))), ["spacing"]);
}

// ---- off_grid ----

/// A pixel `x` off the frame's grid fires, naming the coordinate and the
/// snap target.
#[test]
fn off_grid_fires_for_a_pixel_value_off_the_step() {
    let text = design(&rect("card", "101", "104", ""), "grid = 8");
    let report = check(&text);
    assert_eq!(rules(&report), ["off_grid"]);
    let finding = &report.findings[0];
    assert!(
        finding
            .message
            .starts_with("item `card` sits at x = 101, off the 8 px grid"),
        "{}",
        finding.message
    );
    assert_eq!(finding.hint, "snap to 104, or remove grid from the frame");
}

/// A value within the noise tolerance of a grid line is on the grid (the
/// stated reading: 0.01 px), so 103.995 does not fire against a step of 8.
#[test]
fn off_grid_within_the_noise_tolerance_of_a_grid_line_does_not_fire() {
    let text = design(&rect("card", "103.995", "104", ""), "grid = 8");
    assert!(check(&text).findings.is_empty());
}

/// The boundary itself: exactly on a multiple does not fire; 0.02 px off
/// does; and a percent value is never checked, even when it resolves off
/// the grid.
#[test]
fn off_grid_on_the_step_does_not_fire_and_percent_values_are_exempt() {
    // x = 104 is a multiple of 8.
    let on = design(&rect("card", "104", "104", ""), "grid = 8");
    assert!(check(&on).findings.is_empty());
    // x = 103.98 is 0.02 off the step.
    let near = design(&rect("card", "103.98", "104", ""), "grid = 8");
    assert_eq!(rules(&check(&near)), ["off_grid"]);
    // x = "33%" resolves to 264, which is off a step of 7 — but a percent
    // is never checked (the stated reading).
    let percent = design(
        &"[[$x]]".replace(
            "[[$x]]",
            "[[frames.items]]\ntype = \"rect\"\nid = \"card\"\nx = \"33%\"\ny = 0\nw = 100\nh = 100\nfill = \"#222222\"",
        ),
        "grid = 7",
    );
    assert!(check(&percent).findings.is_empty());
}

// ---- radius ----

/// Sibling rects with different radii fire once, naming the pair and the
/// radii.
#[test]
fn radius_fires_when_sibling_rects_use_different_radii() {
    let items = rect("card", "0", "0", "radius = 16") + &rect("tile", "200", "0", "radius = 8");
    let text = design(&items, "");
    let report = check(&text);
    assert_eq!(rules(&report), ["radius"]);
    assert!(
        report.findings[0]
            .message
            .starts_with("items `card` and `tile` use radii 16 px and 8 px"),
        "{}",
        report.findings[0].message
    );
}

/// Radii within the noise tolerance count as equal (the stated reading:
/// 0.01 px), so 16 and 16.005 do not fire.
#[test]
fn radius_within_the_noise_tolerance_does_not_fire() {
    let items =
        rect("card", "0", "0", "radius = 16") + &rect("tile", "200", "0", "radius = 16.005");
    assert!(check(&design(&items, "")).findings.is_empty());
}

/// The boundary itself: equal radii never fire; 16 against 16.02 does.
#[test]
fn radius_equal_radii_do_not_fire_and_just_over_the_tolerance_does() {
    let equal = design(
        &(rect("card", "0", "0", "radius = 16") + &rect("tile", "200", "0", "radius = 16")),
        "",
    );
    assert!(check(&equal).findings.is_empty());
    let apart = design(
        &(rect("card", "0", "0", "radius = 16") + &rect("tile", "200", "0", "radius = 16.02")),
        "",
    );
    assert_eq!(rules(&check(&apart)), ["radius"]);
}

// ---- the rules on grid children ----

/// One grid item, for the fixtures whose findings come through the grid's
/// own geometry.
fn grid(geometry: &str, children: &str) -> String {
    format!(
        "[[frames.items]]\ntype = \"grid\"\nx = 0\ny = 0\nw = 200\ncolumns = 2\n{geometry}\n{children}"
    )
}

/// One cell child: a named rect of an exact size, placed by the grid.
fn cell(id: &str, w: &str, h: &str) -> String {
    format!(
        "[[frames.items.items]]\ntype = \"rect\"\nid = \"{id}\"\nw = {w}\nh = {h}\nfill = \"#222222\"\n"
    )
}

/// A child larger than its cell keeps its size and overflows the cell, so
/// the neighbour it collides with is an overlap finding like any other:
/// the grid places children, the checker judges them.
#[test]
fn overlap_fires_on_a_grid_child_larger_than_its_cell() {
    // Column width 100; the child in the first cell is 300 wide and 200
    // tall, over a row of 20: the neighbour in the second cell, 30 by 20,
    // sits inside it. The area is 600 px². The grid carries an id, so its
    // children are its descendants in the exemption the overlap rule makes.
    let children = cell("big", "300", "200") + &cell("a", "30", "20");
    let text = design(&grid("id = \"cards\"\nrow_h = 20\n", &children), "");
    let report = check(&text);
    assert_eq!(rules(&report), ["overlap"]);
    let finding = &report.findings[0];
    assert_eq!(finding.items, ["big", "a"]);
    assert!(
        finding
            .message
            .contains("items `big` and `a` overlap by 600 px² in frame `poster`"),
        "{}",
        finding.message
    );
}

/// The clean twin: the same grid, the child small enough for its cell.
#[test]
fn a_grid_of_fitting_children_is_clean() {
    let children = cell("big", "30", "20") + &cell("a", "30", "20");
    let text = design(&grid("id = \"cards\"\nrow_h = 20\n", &children), "");
    assert!(check(&text).findings.is_empty());
}

/// Contrast reads through the grid: a text inside a card cell is measured
/// against the grid's own fill, the topmost opaque fill behind it.
#[test]
fn contrast_fires_on_a_text_inside_a_grid_card() {
    let dim = "[[frames.items.items]]\ntype = \"text\"\nid = \"note\"\ntext = \"dim\"\nfont = \"sans\"\nsize = 16\ncolor = \"#888888\"\n".to_owned();
    let text = design(&grid("id = \"cards\"\nfill = \"#ffffff\"\n", &dim), "");
    let report = check(&text);
    assert_eq!(rules(&report), ["contrast"]);
    let finding = &report.findings[0];
    assert_eq!(finding.severity, artboard_core::Severity::Warning);
    assert_eq!(finding.items, ["note"]);
    assert!(
        finding
            .message
            .starts_with("text `note` on `cards` has contrast 3.5:1, needs 4.5:1"),
        "{}",
        finding.message
    );
}

/// The clean twin: the same text, dark enough against the card.
#[test]
fn a_contrasting_text_inside_a_grid_card_is_clean() {
    let dim = "[[frames.items.items]]\ntype = \"text\"\nid = \"note\"\ntext = \"dim\"\nfont = \"sans\"\nsize = 16\ncolor = \"#767676\"\n".to_owned();
    let text = design(&grid("id = \"cards\"\nfill = \"#ffffff\"\n", &dim), "");
    assert!(check(&text).findings.is_empty());
}

// ---- silencing: allow and reason ----

/// An `allow` with its `reason` removes the finding and grows
/// `suppressed`, so a silenced rule stays visible as a number.
#[test]
fn allow_with_a_reason_silences_the_finding_and_grows_suppressed() {
    let bare = design(
        &(rect("badge", "50", "50", "") + &rect("card", "0", "0", "")),
        "",
    );
    let report = check(&bare);
    assert_eq!(rules(&report), ["overlap"]);
    assert!(report.suppressed.is_empty());

    let silenced = design(
        &(rect(
            "badge",
            "50",
            "50",
            "allow = [\"overlap\"]\nreason = \"the badge sits on the card's corner on purpose\"",
        ) + &rect("card", "0", "0", "")),
        "",
    );
    let report = check(&silenced);
    assert!(report.findings.is_empty());
    assert_eq!(report.suppressed["overlap"], 1);
}

// ---- the registry ----

/// Every rule of `rules_version 1` has a fixture here that fires it, so a
/// rule without a test fails this registry walk.
#[test]
fn every_rule_has_a_fixture_that_fires_it() {
    let registry: Vec<(&str, String)> = vec![
        (
            "overlap",
            design(&rect("a", "0", "0", ""), &rect("b", "50", "50", "")),
        ),
        (
            "canvas_overflow",
            design(&rect_sized("wide", "700", "0", "114", "100", ""), ""),
        ),
        (
            "text_overflow",
            design(
                &"[[$x]]".replace(
                    "[[$x]]",
                    "[[frames.items]]\ntype = \"text\"\nid = \"body\"\ntext = \"one two three four\"\nfont = \"sans\"\nsize = 24\nline_height = 24\nw = 60\nh = 40\ncolor = \"#ffffff\"\nx = 0\ny = 0",
                ),
                "",
            ),
        ),
        (
            "missing_glyph",
            design(
                &"[[$x]]".replace(
                    "[[$x]]",
                    "[[frames.items]]\ntype = \"text\"\nid = \"note\"\ntext = \"a ☃\"\nfont = \"sans\"\nsize = 24\ncolor = \"#ffffff\"\nx = 0\ny = 0",
                ),
                "",
            ),
        ),
        (
            "connector_crosses",
            design(
                &(rect("block", "300", "200", "") + &connector("link", "800", "250", "250")),
                "",
            ),
        ),
        (
            "contrast",
            design(
                &"[[$x]]".replace(
                    "[[$x]]",
                    "[[frames.items]]\ntype = \"text\"\nid = \"caption\"\ntext = \"dim\"\nfont = \"sans\"\nsize = 16\ncolor = \"#888888\"\nx = 10\ny = 10",
                ),
                "background = \"#ffffff\"",
            ),
        ),
        (
            "spacing",
            design(
                &(rect("a", "0", "0", "")
                    + &rect("b", "0", "112", "")
                    + &rect("c", "0", "232", "")),
                "",
            ),
        ),
        ("off_grid", design(&rect("card", "101", "104", ""), "grid = 8")),
        (
            "radius",
            design(
                &(rect("card", "0", "0", "radius = 16")
                    + &rect("tile", "200", "0", "radius = 8")),
                "",
            ),
        ),
    ];
    for (rule, text) in &registry {
        let report = check(text);
        assert_eq!(
            rules(&report),
            [*rule],
            "the fixture of {rule} must fire exactly {rule}"
        );
    }
    // The registry covers the rule ids of rules_version 1, no more.
    for rule in artboard_core::resolve::RULE_IDS {
        assert!(
            registry.iter().any(|(known, _)| *known == rule),
            "{rule} has no fixture"
        );
    }
}
