//! The checker: the nine rules of `rules_version 1`, `allow` with its
//! required `reason`, and the report.
//!
//! [`lint`] is a pure function from the layout tree to the report: it
//! measures the same boxes the emitters draw, costs no pixels, and reports
//! every finding in one pass, in the stated order — by frame in file order,
//! then by the file position of the first involved item, then by rule id.
//! The rule set is fixed and versioned; a new rule or a changed threshold
//! bumps [`RULES_VERSION`].

use std::collections::BTreeMap;

use crate::color::Color;
use crate::layout::{BBox, Body, EPSILON, LaidFrame, Layout, Node};
use crate::resolve::Fill;
use crate::schema::{Finding, LintReport, Severity};

/// The version of the rule set the report carries.
pub const RULES_VERSION: u32 = 1;

/// The note the report always carries: the one gap the checker states
/// about itself (design 6.3).
const NOTES: [&str; 1] = ["text on an image is not checked by contrast"];

/// How large text must be before the 3:1 threshold applies, in pixels.
const LARGE_TEXT: f64 = 24.0;

/// How large bold text must be, in pixels (design 6.3: 18.66 px).
const LARGE_BOLD_TEXT: f64 = 18.66;

/// The WCAG contrast ratios: normal text, and large text.
const CONTRAST_NORMAL: f64 = 4.5;
const CONTRAST_LARGE: f64 = 3.0;

/// How far a connector's route keeps inside a box before the crossing
/// counts: the noise tolerance, in pixels of route length.
const CROSSING_EPSILON: f64 = EPSILON;

/// The arrowhead the design leaves open, as fixed geometry: 8 px long and
/// 6 px wide, on the route direction at the trimmed endpoint.
pub const ARROW_LENGTH: f64 = 8.0;
pub const ARROW_HALF_WIDTH: f64 = 3.0;

/// Checks the whole layout: every frame, every rule, all findings in one
/// pass.
pub fn lint(layout: &Layout) -> LintReport {
    let mut findings = Vec::new();
    let mut suppressed: BTreeMap<String, u32> = BTreeMap::new();
    // The frames are visited in file order, so concatenating each frame's
    // sorted findings keeps the report's order.
    for frame in &layout.frames {
        let mut checker = Checker::new(frame);
        checker.run();
        // The stated order: by the file position of the first involved
        // item, then by rule id. The frame order is kept by the loop.
        checker.findings.sort_by(|a, b| {
            a.order
                .cmp(&b.order)
                .then(a.finding.rule.cmp(&b.finding.rule))
        });
        findings.extend(checker.findings.into_iter().map(|found| found.finding));
        for (rule, count) in checker.suppressed {
            *suppressed.entry(rule).or_insert(0) += count;
        }
    }
    let clean = findings.is_empty();
    LintReport {
        rules_version: RULES_VERSION,
        clean,
        notes: NOTES.iter().map(|note| (*note).to_owned()).collect(),
        suppressed,
        findings,
    }
}

/// One finding, with the sort key the report orders by.
struct Annotated {
    /// The file position of the first involved item.
    order: usize,
    finding: Finding,
}

/// One frame's rules.
struct Checker<'a> {
    frame: &'a LaidFrame,
    /// The frame's drawn items and connectors, in draw order, with the ids
    /// of the items they descend from.
    flat: Vec<Flat<'a>>,
    findings: Vec<Annotated>,
    suppressed: BTreeMap<String, u32>,
}

/// One node of the draw-order list: the node, its draw-order position, and
/// the ids of the items it descends from.
struct Flat<'a> {
    node: &'a Node,
    order: usize,
    ancestors: Vec<String>,
}

impl<'a> Checker<'a> {
    fn new(frame: &'a LaidFrame) -> Self {
        let mut flat = Vec::new();
        flatten(&frame.nodes, &mut Vec::new(), &mut 0, &mut flat);
        Self {
            frame,
            flat,
            findings: Vec::new(),
            suppressed: BTreeMap::new(),
        }
    }

    fn run(&mut self) {
        self.overlap();
        self.canvas_overflow();
        self.text_overflow();
        self.missing_glyph();
        self.connector_crosses();
        self.contrast();
        self.off_grid();
        self.spacing();
        self.radius();
    }

    /// Records one finding, or counts it under `suppressed` when one of the
    /// involved items allows the rule. `order` is the file position of the
    /// first involved item, the report's sort key.
    fn push(
        &mut self,
        rule: &str,
        severity: Severity,
        items: Vec<String>,
        order: usize,
        message: String,
        hint: String,
    ) {
        if self.allowed_by_any(rule, &items) {
            *self.suppressed.entry(rule.to_owned()).or_insert(0) += 1;
            return;
        }
        self.findings.push(Annotated {
            order,
            finding: Finding {
                rule: rule.to_owned(),
                severity,
                frame: self.frame.id.clone(),
                items,
                message,
                hint,
            },
        });
    }

    /// Whether any involved item carries the rule in its `allow` list. For
    /// `overlap` the design says the pair is silenced when either item
    /// allows; the other rules follow the same reading, by the involved
    /// items' own lists.
    fn allowed_by_any(&self, rule: &str, items: &[String]) -> bool {
        items.iter().any(|label| {
            self.flat.iter().any(|flat| {
                flat.node.label() == label
                    && flat.node.allow().iter().any(|allowed| allowed == rule)
            })
        })
    }

    /// `overlap`: the boxes of two drawn items intersect by more than the
    /// noise tolerance, and neither descends from the other. Connectors
    /// never take part; a group draws nothing, so neither does its box.
    fn overlap(&mut self) {
        let drawn: Vec<usize> = (0..self.flat.len())
            .filter(|index| is_drawn(&self.flat[*index].node.body))
            .collect();
        for (position, &i) in drawn.iter().enumerate() {
            for &j in drawn.iter().skip(position + 1) {
                let (first, second) = (&self.flat[i], &self.flat[j]);
                // An item and its own descendant never overlap.
                if first.ancestors.contains(&node_key(second.node))
                    || second.ancestors.contains(&node_key(first.node))
                {
                    continue;
                }
                if let Some(area) = intersection_area(&first.node.box_, &second.node.box_)
                    && area > EPSILON
                {
                    let message = format!(
                        "items `{}` and `{}` overlap by {} px² in frame `{}`",
                        first.node.label(),
                        second.node.label(),
                        number(area),
                        self.frame.id
                    );
                    self.push(
                        "overlap",
                        Severity::Error,
                        vec![
                            first.node.label().to_owned(),
                            second.node.label().to_owned(),
                        ],
                        first.order.min(second.order),
                        message,
                        "separate the items, or silence the pair with allow = [\"overlap\"] and a reason on one of them"
                            .to_owned(),
                    );
                }
            }
        }
    }

    /// `canvas_overflow`: a drawn item's box reaches past its frame's edge
    /// by more than the noise tolerance. Connectors are exempt: their box
    /// is the bounding box of a line, which reaches past the edge whenever
    /// the line is diagonal, and the rule is about placed items.
    fn canvas_overflow(&mut self) {
        let cases: Vec<(String, usize, &'static str, f64)> = self
            .flat
            .iter()
            .filter(|flat| is_drawn(&flat.node.body))
            .filter_map(|flat| {
                let (side, over) = flat
                    .node
                    .box_
                    .overflow(self.frame.width, self.frame.height)?;
                Some((flat.node.label().to_owned(), flat.order, side, over))
            })
            .collect();
        for (label, order, side, over) in cases {
            let message = format!(
                "item `{label}` leaves the frame by {} px on the {side}",
                number(over)
            );
            self.push(
                "canvas_overflow",
                Severity::Error,
                vec![label],
                order,
                message,
                "move the item inside, or enlarge [output]".to_owned(),
            );
        }
    }

    /// `text_overflow`: a text that declares `h` needs more height than the
    /// box has, by more than the noise tolerance.
    fn text_overflow(&mut self) {
        let cases: Vec<(String, usize, f64, u32, f64)> = self
            .flat
            .iter()
            .filter_map(|flat| match &flat.node.body {
                Body::Text {
                    lines,
                    shaped_height,
                    declared_h: Some(declared),
                    ..
                } if *shaped_height > *declared + EPSILON => Some((
                    flat.node.label().to_owned(),
                    flat.order,
                    *shaped_height,
                    *lines,
                    *declared,
                )),
                _ => None,
            })
            .collect();
        for (label, order, needs, lines, box_h) in cases {
            let message = format!(
                "text `{label}` needs {} px ({lines} line{}) but its box is {} px",
                number(needs),
                if lines == 1 { "" } else { "s" },
                number(box_h)
            );
            self.push(
                "text_overflow",
                Severity::Error,
                vec![label],
                order,
                message,
                "shorten the text, lower the size, or enlarge the box".to_owned(),
            );
        }
    }

    /// `missing_glyph`: characters no font of the text's chain — the named
    /// font, then the fallbacks, in order — has a glyph for, as the layout
    /// stage recorded from the closed font database.
    fn missing_glyph(&mut self) {
        let cases: Vec<(String, usize, u32, char, String)> = self
            .flat
            .iter()
            .filter_map(|flat| match &flat.node.body {
                Body::Text {
                    paint,
                    missing: Some(missing),
                    ..
                } => Some((
                    flat.node.label().to_owned(),
                    flat.order,
                    missing.count,
                    missing.first,
                    paint.font.clone(),
                )),
                _ => None,
            })
            .collect();
        for (label, order, count, first, font) in cases {
            let message = if count == 1 {
                format!(
                    "1 character has no glyph in `{font}` in text `{label}`, first '{first}' (U+{:04X})",
                    first as u32
                )
            } else {
                format!(
                    "{count} characters have no glyph in `{font}` in text `{label}`, first '{first}' (U+{:04X})",
                    first as u32
                )
            };
            self.push(
                "missing_glyph",
                Severity::Error,
                vec![label],
                order,
                message,
                "add a font that has them under [fonts] and name it in fallback".to_owned(),
            );
        }
    }

    /// `connector_crosses`: a connector's route keeps more than the noise
    /// tolerance of its length inside a box it does not connect. The
    /// connected items and their descendants count as connected.
    fn connector_crosses(&mut self) {
        let connectors: Vec<(usize, &crate::layout::LaidConnector, String)> = self
            .flat
            .iter()
            .filter_map(|flat| match &flat.node.body {
                Body::Connector(connector) => {
                    Some((flat.order, connector, flat.node.label().to_owned()))
                }
                _ => None,
            })
            .collect();
        // The crossings are collected first, so the checker's own list is
        // not borrowed while the findings are pushed.
        let mut crossings: Vec<(usize, String, String, f64)> = Vec::new();
        for (order, connector, label) in connectors {
            let connected: Vec<&str> = [&connector.from, &connector.to]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect();
            for flat in &self.flat {
                if !is_drawn(&flat.node.body) {
                    continue;
                }
                let is_connected = flat
                    .node
                    .common
                    .id
                    .as_deref()
                    .is_some_and(|id| connected.contains(&id))
                    || flat
                        .ancestors
                        .iter()
                        .any(|key| connected.contains(&key.as_str()));
                if is_connected {
                    continue;
                }
                let mut inside = 0.0;
                for pair in connector.route.windows(2) {
                    inside +=
                        crate::layout::segment_inside_length(pair[0], pair[1], &flat.node.box_);
                }
                if inside > CROSSING_EPSILON {
                    crossings.push((order, label.clone(), flat.node.label().to_owned(), inside));
                }
            }
        }
        for (order, label, target, inside) in crossings {
            let message = format!(
                "connector `{label}` crosses item `{target}`, {} px of it inside",
                number(inside)
            );
            self.push(
                "connector_crosses",
                Severity::Error,
                vec![label, target],
                order,
                message,
                "move the items apart, or change route".to_owned(),
            );
        }
    }

    /// `contrast`: the text against the effective background behind it, in
    /// WCAG relative luminance. Skipped when the background is not fully
    /// opaque after compositing, and when an image is behind the text.
    fn contrast(&mut self) {
        let texts: Vec<(usize, &Node)> = self
            .flat
            .iter()
            .filter(|flat| matches!(flat.node.body, Body::Text { .. }))
            .map(|flat| (flat.order, flat.node))
            .collect();
        for (order, node) in texts {
            let Body::Text { paint, .. } = &node.body else {
                continue;
            };
            let point = node.box_.centre();
            let background = self.effective_background(point, order);
            let Background::Opaque(color, on) = background else {
                continue;
            };
            let large = paint.size >= LARGE_TEXT || (paint.bold && paint.size >= LARGE_BOLD_TEXT);
            let threshold = if large {
                CONTRAST_LARGE
            } else {
                CONTRAST_NORMAL
            };
            // The foreground is the text color composited over the
            // background by its own alpha.
            let alpha = f64::from(paint.color.a) / 255.0;
            let foreground = if alpha < 1.0 {
                blend_over(paint.color, alpha, color)
            } else {
                paint.color
            };
            let ratio = contrast_ratio(foreground, color);
            if ratio < threshold {
                let message = format!(
                    "text `{}` on {on} has contrast {:.1}:1, needs {}:1",
                    node.label(),
                    ratio,
                    threshold_text(threshold)
                );
                self.push(
                    "contrast",
                    Severity::Warning,
                    vec![node.label().to_owned()],
                    order,
                    message,
                    "lighten or darken one of the two colours".to_owned(),
                );
            }
        }
    }

    /// The effective background behind a point in draw order: the topmost
    /// opaque fill, with the translucent fills composited over what is
    /// beneath them, and a gradient sampled at the point.
    fn effective_background(&self, point: (f64, f64), until: usize) -> Background {
        let mut acc: Option<(f64, f64, f64, f64)> = None; // straight rgb, alpha
        let mut on: Option<String> = None;
        // The frame background is the bottom layer, drawn before everything.
        if let Some(background) = &self.frame.background {
            match background {
                crate::resolve::Background::Image { .. } => return Background::NotChecked,
                crate::resolve::Background::Fill(fill) => {
                    let layer = layer_over(fill, self.frame.width, self.frame.height, point, 1.0);
                    if layer.3 >= 1.0 {
                        on = Some(format!("`{}`", self.frame.id));
                    }
                    acc = Some(layer);
                }
            }
        }
        for flat in &self.flat {
            if flat.order >= until {
                break;
            }
            if !flat.node.box_.contains(point.0, point.1) {
                continue;
            }
            match &flat.node.body {
                Body::Image { .. } => return Background::NotChecked,
                Body::Rect {
                    fill: Some(fill), ..
                }
                | Body::Container {
                    fill: Some(fill), ..
                } => {
                    let layer = layer_over(
                        fill,
                        flat.node.box_.w,
                        flat.node.box_.h,
                        point,
                        flat.node.common.opacity,
                    );
                    if layer.3 >= 1.0 {
                        on = Some(format!("`{}`", flat.node.label()));
                    }
                    acc = Some(composite(layer, acc));
                }
                _ => {}
            }
        }
        let Some((r, g, b, a)) = acc else {
            return Background::None;
        };
        if a < 1.0 {
            // Partially transparent: there is nothing solid to measure
            // against.
            return Background::None;
        }
        Background::Opaque(
            Color::opaque(r.round() as u8, g.round() as u8, b.round() as u8),
            on.unwrap_or_else(|| format!("`{}`", self.frame.id)),
        )
    }

    /// `off_grid`: an item's pixel `x` or `y`, or a free connector's
    /// endpoints, is not a multiple of the frame's grid step. Percent
    /// values are never checked. One finding per offending coordinate.
    fn off_grid(&mut self) {
        let Some(grid) = self.frame.grid else {
            return;
        };
        let mut cases: Vec<(String, usize, &'static str, f64, f64)> = Vec::new();
        for flat in &self.flat {
            let Some(placed) = &flat.node.placed else {
                continue;
            };
            if !placed.x_percent {
                let (distance, snapped) = grid_distance(placed.x, grid);
                if distance > EPSILON {
                    cases.push((
                        flat.node.label().to_owned(),
                        flat.order,
                        "x",
                        placed.x,
                        snapped,
                    ));
                }
            }
            if !placed.y_percent {
                let (distance, snapped) = grid_distance(placed.y, grid);
                if distance > EPSILON {
                    cases.push((
                        flat.node.label().to_owned(),
                        flat.order,
                        "y",
                        placed.y,
                        snapped,
                    ));
                }
            }
        }
        // The free form of a connector: its four endpoints as written.
        for flat in &self.flat {
            let Body::Connector(connector) = &flat.node.body else {
                continue;
            };
            let Some(endpoints) = connector.free_endpoints else {
                continue;
            };
            for ((value, percent), name) in endpoints.iter().zip(["x1", "y1", "x2", "y2"]) {
                if *percent {
                    continue;
                }
                let (distance, snapped) = grid_distance(*value, grid);
                if distance > EPSILON {
                    cases.push((
                        flat.node.label().to_owned(),
                        flat.order,
                        name,
                        *value,
                        snapped,
                    ));
                }
            }
        }
        for (label, order, axis, value, snapped) in cases {
            let message = format!(
                "item `{label}` sits at {axis} = {}, off the {} px grid",
                number(value),
                number(grid)
            );
            self.push(
                "off_grid",
                Severity::Warning,
                vec![label],
                order,
                message,
                format!("snap to {}, or remove grid from the frame", number(snapped)),
            );
        }
    }

    /// `spacing` and `radius`, both over siblings: the children of the
    /// frame, of a container, or of a group.
    fn spacing(&mut self) {
        let mut roots: Vec<&'a [Node]> = vec![&self.frame.nodes];
        collect_sibling_slices(&self.frame.nodes, &mut roots);
        for slice in roots {
            self.spacing_class(slice);
        }
    }

    /// One slice of siblings: the aligned classes on both axes, each with
    /// three or more members, whose consecutive gaps differ by more than
    /// 1 px.
    fn spacing_class(&mut self, nodes: &'a [Node]) {
        // Aligned on the vertical axis: same x and same w, stacked along y.
        for class in align_classes(nodes, Axis::Vertical) {
            self.check_gaps(class, "stack", "y");
        }
        // Aligned on the horizontal axis: same y and same h, laid along x.
        for class in align_classes(nodes, Axis::Horizontal) {
            self.check_gaps(class, "line up", "x");
        }
    }

    fn check_gaps(&mut self, class: Vec<&'a Node>, verb: &str, axis: &str) {
        let mut sorted = class;
        sorted.sort_by(|a, b| match axis {
            "y" => a.box_.y.total_cmp(&b.box_.y),
            _ => a.box_.x.total_cmp(&b.box_.x),
        });
        let gaps: Vec<f64> = sorted
            .windows(2)
            .map(|pair| match axis {
                "y" => pair[1].box_.y - (pair[0].box_.y + pair[0].box_.h),
                _ => pair[1].box_.x - (pair[0].box_.x + pair[0].box_.w),
            })
            .collect();
        let max = gaps.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let min = gaps.iter().cloned().fold(f64::INFINITY, f64::min);
        if max - min <= 1.0 {
            return;
        }
        let labels: Vec<String> = sorted.iter().map(|node| node.label().to_owned()).collect();
        let gap_text = gaps
            .iter()
            .map(|gap| format!("{} px", number(*gap)))
            .collect::<Vec<_>>()
            .join(" and ");
        let message = format!("items {} {verb} with gaps {gap_text}", backticked(&labels));
        let order = sorted
            .iter()
            .map(|node| self.order_of(node))
            .min()
            .unwrap_or(0);
        self.push(
            "spacing",
            Severity::Warning,
            labels,
            order,
            message,
            "place them in a column with one gap, or even the positions out".to_owned(),
        );
    }

    /// `radius`: sibling `rect` items of one container with different
    /// corner radii, compared pairwise against the first in file order.
    fn radius(&mut self) {
        let mut roots: Vec<&'a [Node]> = vec![&self.frame.nodes];
        collect_sibling_slices(&self.frame.nodes, &mut roots);
        for slice in roots {
            let rects: Vec<&Node> = slice
                .iter()
                .filter(|node| matches!(node.body, Body::Rect { .. }))
                .collect();
            if rects.len() < 2 {
                continue;
            }
            let first = rects[0];
            let first_radius = radius_of(first);
            let Some(other) = rects
                .iter()
                .skip(1)
                .find(|node| (radius_of(node) - first_radius).abs() > EPSILON)
            else {
                continue;
            };
            let labels = vec![first.label().to_owned(), other.label().to_owned()];
            let message = format!(
                "items `{}` and `{}` use radii {} px and {} px",
                first.label(),
                other.label(),
                number(first_radius),
                number(radius_of(other))
            );
            let order = self.order_of(first).min(self.order_of(other));
            self.push(
                "radius",
                Severity::Warning,
                labels,
                order,
                message,
                "use one radius for siblings".to_owned(),
            );
        }
    }

    /// The draw-order position of a node, as the walker counted it.
    fn order_of(&self, node: &Node) -> usize {
        self.flat
            .iter()
            .find(|flat| std::ptr::eq(flat.node, node))
            .map(|flat| flat.order)
            .unwrap_or(0)
    }
}

/// What the contrast rule found behind a text.
enum Background {
    /// An image is behind: not checked, the report's note says so.
    NotChecked,
    /// Nothing opaque behind: nothing to measure against.
    None,
    /// The opaque background color, and the name it is reported on.
    Opaque(Color, String),
}

/// The drawn items, in draw order, with their ancestors' ids. A group
/// draws nothing: its box is never visited, its children are.
fn flatten<'a>(
    nodes: &'a [Node],
    ancestors: &mut Vec<String>,
    counter: &mut usize,
    out: &mut Vec<Flat<'a>>,
) {
    for node in nodes {
        let is_group = matches!(node.body, Body::Group);
        if !is_group {
            *counter += 1;
            out.push(Flat {
                node,
                order: *counter,
                ancestors: ancestors.clone(),
            });
        }
        let had_id = node.common.id.clone();
        if let Some(id) = &had_id {
            ancestors.push(id.clone());
        }
        flatten(&node.children, ancestors, counter, out);
        if had_id.is_some() {
            ancestors.pop();
        }
    }
}

/// The slices of siblings under every container and group, depth first,
/// besides the root slice the caller starts with.
fn collect_sibling_slices<'a>(nodes: &'a [Node], out: &mut Vec<&'a [Node]>) {
    for node in nodes {
        if !node.children.is_empty() {
            out.push(&node.children);
            collect_sibling_slices(&node.children, out);
        }
    }
}

/// The alignment classes of one slice of siblings: nodes whose position
/// and size along one axis agree within the noise tolerance. Vertical
/// classes align on x and w; horizontal ones on y and h.
fn align_classes<'a>(nodes: &'a [Node], axis: Axis) -> Vec<Vec<&'a Node>> {
    let mut classes: Vec<Vec<&'a Node>> = Vec::new();
    for node in nodes {
        if !is_drawn(&node.body) {
            continue;
        }
        let (position, size) = match axis {
            Axis::Vertical => (node.box_.x, node.box_.w),
            Axis::Horizontal => (node.box_.y, node.box_.h),
        };
        if let Some(class) = classes.iter_mut().find(|class| {
            let (first_position, first_size) = match axis {
                Axis::Vertical => (class[0].box_.x, class[0].box_.w),
                Axis::Horizontal => (class[0].box_.y, class[0].box_.h),
            };
            (position - first_position).abs() <= EPSILON && (size - first_size).abs() <= EPSILON
        }) {
            class.push(node);
        } else {
            classes.push(vec![node]);
        }
    }
    classes
        .into_iter()
        .filter(|class| class.len() >= 3)
        .collect()
}

/// The two axes the spacing rule aligns siblings on.
#[derive(Clone, Copy)]
enum Axis {
    Vertical,
    Horizontal,
}

/// The key an ancestor check compares: the id when the node carries one,
/// else a key no id matches.
fn node_key(node: &Node) -> String {
    node.common.id.clone().unwrap_or_default()
}

/// Whether a body draws a box the rules measure: everything but groups and
/// connectors.
fn is_drawn(body: &Body) -> bool {
    matches!(
        body,
        Body::Rect { .. } | Body::Text { .. } | Body::Image { .. } | Body::Container { .. }
    )
}

/// The intersection area of two boxes; `None` when they do not intersect.
fn intersection_area(a: &BBox, b: &BBox) -> Option<f64> {
    a.intersect(b).map(|box_| box_.w * box_.h)
}

/// A node's effective corner radius: the file's, or zero when it names
/// none.
fn radius_of(node: &Node) -> f64 {
    match &node.body {
        Body::Rect { radius, .. } => radius.unwrap_or(0.0),
        _ => 0.0,
    }
}

/// The distance from a value to the nearest multiple of the step, with the
/// nearest multiple itself.
fn grid_distance(value: f64, step: f64) -> (f64, f64) {
    let nearest = (value / step).round() * step;
    ((value - nearest).abs(), nearest)
}

/// A list of labels, backticked and comma-separated, the messages read
/// like: `` `a`, `b`, `c` ``.
fn backticked(labels: &[String]) -> String {
    labels
        .iter()
        .map(|label| format!("`{label}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A number for a message: whole when whole, one decimal otherwise.
fn number(value: f64) -> String {
    if (value - value.round()).abs() < 1e-9 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    }
}

/// The WCAG relative luminance of a color, on the 0-to-1 scale.
pub fn luminance(color: Color) -> f64 {
    fn channel(value: u8) -> f64 {
        let value = f64::from(value) / 255.0;
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

/// The WCAG contrast ratio between two colors, lighter over darker.
pub fn contrast_ratio(a: Color, b: Color) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Blends one straight color over another by an alpha from 0 to 1.
fn blend_over(source: Color, alpha: f64, destination: Color) -> Color {
    let mix = |s: u8, d: u8| (f64::from(s) * alpha + f64::from(d) * (1.0 - alpha)).round() as u8;
    Color::opaque(
        mix(source.r, destination.r),
        mix(source.g, destination.g),
        mix(source.b, destination.b),
    )
}

/// A layer's paint at the sample point: straight rgb and alpha, from a
/// solid or a gradient sampled at the point, under the item's opacity.
fn layer_over(
    fill: &Fill,
    w: f64,
    h: f64,
    point: (f64, f64),
    opacity: f64,
) -> (f64, f64, f64, f64) {
    let (color, alpha) = match fill {
        Fill::Solid(color) => (*color, f64::from(color.a) / 255.0),
        Fill::Gradient(gradient) => {
            let sampled = sample_gradient(gradient, w, h, point);
            (sampled, f64::from(sampled.a) / 255.0)
        }
    };
    let alpha = alpha * opacity.clamp(0.0, 1.0);
    (
        f64::from(color.r),
        f64::from(color.g),
        f64::from(color.b),
        alpha,
    )
}

/// Samples a linear gradient at a point inside its box: the point's place
/// along the direction's axis, clamped, between the stops.
fn sample_gradient(gradient: &crate::color::Gradient, w: f64, h: f64, point: (f64, f64)) -> Color {
    let ((sx, sy), (ex, ey)) = gradient.direction.endpoints(0.0, 0.0, w as f32, h as f32);
    let (dx, dy) = (f64::from(ex - sx), f64::from(ey - sy));
    let length = dx * dx + dy * dy;
    let t = if length == 0.0 {
        0.0
    } else {
        ((point.0 * dx + point.1 * dy) / length).clamp(0.0, 1.0)
    };
    let stops = gradient.colors.len();
    let position = t * (stops - 1) as f64;
    let index = (position.floor() as usize).min(stops.saturating_sub(2));
    let fraction = position - index as f64;
    let a = gradient.colors[index];
    let b = gradient.colors[(index + 1).min(stops - 1)];
    blend_over(b, fraction, a)
}

/// Composites one layer over what is beneath it, source over, in straight
/// alpha.
fn composite(
    layer: (f64, f64, f64, f64),
    beneath: Option<(f64, f64, f64, f64)>,
) -> (f64, f64, f64, f64) {
    let Some((br, bg, bb, ba)) = beneath else {
        return layer;
    };
    let (sr, sg, sb, sa) = layer;
    let out_a = sa + ba * (1.0 - sa);
    if out_a == 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let mix = |s: f64, d: f64| (s * sa + d * ba * (1.0 - sa)) / out_a;
    (mix(sr, br), mix(sg, bg), mix(sb, bb), out_a)
}

/// The threshold as the message reads it: `4.5` or `3`.
fn threshold_text(threshold: f64) -> String {
    if threshold == CONTRAST_NORMAL {
        "4.5".to_owned()
    } else {
        "3".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luminance_of_white_is_one_and_black_is_zero() {
        assert!((luminance(Color::opaque(255, 255, 255)) - 1.0).abs() < 1e-9);
        assert!(luminance(Color::opaque(0, 0, 0)).abs() < 1e-9);
    }

    #[test]
    fn the_white_on_dark_gray_ratio_straddles_the_threshold() {
        // The classic pair: white on #767676 is 4.54:1, above 4.5; white on
        // #777777 is 4.48:1, below it. The boundary straddles with plain
        // byte colors.
        let white = Color::opaque(255, 255, 255);
        let just_above = contrast_ratio(white, Color::opaque(0x76, 0x76, 0x76));
        let just_below = contrast_ratio(white, Color::opaque(0x77, 0x77, 0x77));
        assert!(just_above > 4.5, "{just_above}");
        assert!(just_below < 4.5, "{just_below}");
    }

    #[test]
    fn the_white_on_light_gray_ratio_straddles_the_large_text_threshold() {
        let white = Color::opaque(255, 255, 255);
        let just_above = contrast_ratio(white, Color::opaque(0x94, 0x94, 0x94));
        let just_below = contrast_ratio(white, Color::opaque(0x95, 0x95, 0x95));
        assert!(just_above > 3.0, "{just_above}");
        assert!(just_below < 3.0, "{just_below}");
    }
}
