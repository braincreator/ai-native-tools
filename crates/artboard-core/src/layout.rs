//! The layout solver: the one geometry everything downstream reads.
//!
//! [`layout`] resolves the document into absolute boxes per frame. A frame's
//! items are placed by their `x` and `y` through their anchor; the children
//! of a `row` or `column` are placed by the container; a group translates
//! its children; a bound connector is computed from the boxes it joins and
//! trimmed where it crosses their edges. Text is shaped through the shared
//! [`TextSystem`], so the measured size and the drawn glyphs come from one
//! computation. No input, no output: fonts and image sizes arrive as
//! values, and every error is located at the line resolve recorded.

use std::collections::BTreeMap;
use std::collections::HashMap;

use agent_contract::{ContractError, ErrorList, Location};
use layout_core::{Align, TextSpec, TextSystem, laid_size};

use crate::color::Color;
use crate::resolve::{
    Arrow, Axis, Background, Common, ConnectorShape, CrossAlign, Document, Fill, Item, Route,
    Stroke,
};

/// How far a value may drift before two numbers count as different: the
/// noise tolerance the design fixes for the overlap area, in pixels here.
pub const EPSILON: f64 = 0.01;

/// The pixel sizes of the images the design names, by the path as written
/// after variable substitution. The adapter fills it from the files; the
/// core only reads it.
pub trait ImageSizes {
    /// The pixel size of one image, or `None` when the layout does not know
    /// it.
    fn size(&self, source: &str) -> Option<(u32, u32)>;
}

impl ImageSizes for BTreeMap<String, (u32, u32)> {
    fn size(&self, source: &str) -> Option<(u32, u32)> {
        self.get(source).copied()
    }
}

impl ImageSizes for HashMap<String, (u32, u32)> {
    fn size(&self, source: &str) -> Option<(u32, u32)> {
        self.get(source).copied()
    }
}

/// An error located at a node's recorded line: the file name is the
/// adapter's to set, with `in_file`.
pub fn at_node(
    line: u32,
    column: u32,
    code: &str,
    message: impl Into<String>,
    hint: impl Into<String>,
) -> ContractError {
    ContractError::new(code, message, hint).at(Location {
        file: String::new(),
        line,
        column,
    })
}

/// An axis-aligned bounding box, in absolute pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl BBox {
    /// The box's centre.
    pub fn centre(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// The intersection of two boxes, as a box; `None` when they do not
    /// intersect. Edges that touch leave no intersection.
    pub fn intersect(&self, other: &BBox) -> Option<BBox> {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = (self.x + self.w).min(other.x + other.w);
        let bottom = (self.y + self.h).min(other.y + other.h);
        if right > left && bottom > top {
            Some(BBox {
                x: left,
                y: top,
                w: right - left,
                h: bottom - top,
            })
        } else {
            None
        }
    }

    /// Whether the point lies inside the box, edges included.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }

    /// The side and the distance the box reaches past a frame of `width` by
    /// `height`, when it reaches past by more than the noise tolerance.
    pub fn overflow(&self, width: f64, height: f64) -> Option<(&'static str, f64)> {
        let sides = [
            ("left", -self.x),
            ("top", -self.y),
            ("right", self.x + self.w - width),
            ("bottom", self.y + self.h - height),
        ];
        sides
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, over)| *over > EPSILON)
    }
}

/// The point an item's `x` and `y` place, absolute, with whether the file
/// wrote each as a percent.
#[derive(Debug, Clone, Copy)]
pub struct Placed {
    pub x: f64,
    pub y: f64,
    pub x_percent: bool,
    pub y_percent: bool,
}

/// The paint of a text: what shaping and drawing need, and what the
/// contrast rule reads. `bold` is the weight the primary font file
/// declares, at the CSS scale where 700 is bold — the only boldness the
/// file format can express, since fonts are files and the format has no
/// weight key.
#[derive(Debug, Clone)]
pub struct TextPaint {
    pub text: String,
    pub font: String,
    pub fallback: Vec<String>,
    pub size: f64,
    pub line_height: f64,
    pub color: Color,
    pub align: Align,
    pub bold: bool,
}

impl TextPaint {
    /// The measurement request the shared measurer answers.
    pub fn spec(&self, wrap_width: Option<f64>) -> TextSpec {
        TextSpec {
            text: self.text.clone(),
            font: self.font.clone(),
            fallback: self.fallback.clone(),
            size: self.size,
            line_height: self.line_height,
            align: self.align,
            wrap_width,
            max_lines: None,
        }
    }
}

/// The characters a text carries that no font of its chain has a glyph
/// for: how many, and the first, for the `missing_glyph` message.
#[derive(Debug, Clone, Copy)]
pub struct MissingGlyphs {
    pub count: u32,
    pub first: char,
}

/// What a node draws, as the checker and the emitters read it.
#[derive(Debug, Clone)]
pub enum Body {
    Rect {
        radius: Option<f64>,
        fill: Option<Fill>,
        stroke: Option<Stroke>,
    },
    Text {
        paint: TextPaint,
        /// The lines the shaping produced.
        lines: u32,
        /// The width the shaping produced.
        shaped_width: f64,
        /// The height the shaping needs, before the declared `h` applies.
        shaped_height: f64,
        /// The wrap width the text was shaped at, when it had one.
        wrap_width: Option<f64>,
        /// The box height the file declares, when it does.
        declared_h: Option<f64>,
        /// The characters no font of the chain has a glyph for, when there
        /// are any.
        missing: Option<MissingGlyphs>,
    },
    Image {
        path: String,
        fit: crate::raw::Fit,
    },
    Container {
        axis: Axis,
        radius: Option<f64>,
        fill: Option<Fill>,
    },
    /// A group draws nothing; its children are the picture.
    Group,
    Connector(LaidConnector),
}

/// One laid-out connector: its trimmed route, its paint, and the ids it
/// joins, which the `connector_crosses` rule exempts with their
/// descendants. The shape and the gap stay, so a caller that lays out
/// again (the bound form does, once the boxes exist) can recompute.
#[derive(Debug, Clone)]
pub struct LaidConnector {
    pub route: Vec<(f64, f64)>,
    pub route_mode: Route,
    pub gap: f64,
    pub stroke: Stroke,
    pub opacity: f64,
    pub arrow: Arrow,
    /// The `from` and `to` ids of the bound form; `None` for the free form.
    pub from: Option<String>,
    pub to: Option<String>,
    /// The four endpoints as written, with whether each was a percent; the
    /// free form only. The `off_grid` rule reads them.
    pub free_endpoints: Option<[(f64, bool); 4]>,
}

/// One laid-out item: its absolute box, the point its `x` and `y` placed,
/// its body, and its children in draw order.
#[derive(Debug, Clone)]
pub struct Node {
    pub common: Common,
    pub box_: BBox,
    /// The point `x` and `y` placed, with the written forms. `None` for a
    /// container's children, which the container places.
    pub placed: Option<Placed>,
    pub body: Body,
    pub children: Vec<Node>,
}

impl Node {
    /// The name findings use: the `id`, or, without one, the type and the
    /// depth-first position in file order, like `text 3`.
    pub fn label(&self) -> &str {
        &self.common.label
    }

    /// The rule ids the item may break.
    pub fn allow(&self) -> &[String] {
        &self.common.allow
    }
}

/// One laid-out frame: the absolute boxes of everything it draws.
#[derive(Debug, Clone)]
pub struct LaidFrame {
    pub id: String,
    pub line: u32,
    pub column: u32,
    pub width: f64,
    pub height: f64,
    pub grid: Option<f64>,
    pub background: Option<Background>,
    pub nodes: Vec<Node>,
}

/// The absolute boxes of a whole document, frame by frame.
#[derive(Debug, Clone)]
pub struct Layout {
    pub frames: Vec<LaidFrame>,
}

/// Resolves the document into absolute boxes per frame. `text_system`
/// shapes the text; `sizes` answers the images' pixel sizes, so a size the
/// file leaves unset can follow the aspect ratio.
pub fn layout(
    document: &Document,
    text_system: &mut TextSystem,
    sizes: &impl ImageSizes,
) -> Result<Layout, ErrorList> {
    let mut errors = ErrorList::default();
    let mut frames = Vec::with_capacity(document.frames.len());
    for frame in &document.frames {
        frames.push(layout_frame(
            frame,
            document,
            text_system,
            sizes,
            &mut errors,
        ));
    }
    if errors.0.is_empty() {
        Ok(Layout { frames })
    } else {
        Err(errors)
    }
}

/// Lays out one frame: the items, then the bound connectors, which need the
/// finished boxes to compute their routes.
fn layout_frame(
    frame: &crate::resolve::Frame,
    document: &Document,
    text_system: &mut TextSystem,
    sizes: &impl ImageSizes,
    errors: &mut ErrorList,
) -> LaidFrame {
    let mut laid = LaidFrame {
        id: frame.id.clone(),
        line: frame.line,
        column: frame.column,
        width: f64::from(document.output.width),
        height: f64::from(document.output.height),
        grid: frame.grid,
        background: frame.background.clone(),
        nodes: Vec::with_capacity(frame.items.len()),
    };
    for item in &frame.items {
        // Every problem is recorded in `errors`; the frame still completes,
        // so one broken item does not hide the others.
        let (node, _) = layout_item(item, (0.0, 0.0), None, text_system, sizes, errors);
        laid.nodes.push(node);
    }
    // The bound connectors: computed from the finished boxes. The registry
    // holds every id-carrying node's box; the walk finds the connectors in
    // draw order.
    let registry = collect_boxes(&laid.nodes);
    relayout_connectors(&mut laid.nodes, &registry);
    laid
}

/// The box of every id-carrying node, by id.
fn collect_boxes(nodes: &[Node]) -> HashMap<String, BBox> {
    let mut registry = HashMap::new();
    for node in nodes {
        collect_boxes_into(node, &mut registry);
    }
    registry
}

fn collect_boxes_into(node: &Node, registry: &mut HashMap<String, BBox>) {
    if let Some(id) = &node.common.id {
        registry.insert(id.clone(), node.box_);
    }
    for child in &node.children {
        collect_boxes_into(child, registry);
    }
}

/// Recomputes every bound connector's route from the finished boxes.
fn relayout_connectors(nodes: &mut [Node], registry: &HashMap<String, BBox>) {
    for node in nodes {
        if let Body::Connector(connector) = &mut node.body {
            if let (Some(from), Some(to)) = (connector.from.clone(), connector.to.clone())
                && let (Some(from_box), Some(to_box)) =
                    (registry.get(&from).copied(), registry.get(&to).copied())
            {
                connector.route =
                    bound_route(&from_box, &to_box, connector.gap, connector.route_mode);
                node.box_ = route_box(&connector.route);
            }
        }
        relayout_connectors(&mut node.children, registry);
    }
}

/// Lays out one item at `origin` — the absolute point its parent's `x` and
/// `y`, or the group's origin, or the container's cursor, places it by —
/// and returns the node with its absolute box, plus its box's size.
/// `wrap` is the width a container gives its text children.
fn layout_item(
    item: &Item,
    origin: (f64, f64),
    wrap: Option<f64>,
    text_system: &mut TextSystem,
    sizes: &impl ImageSizes,
    errors: &mut ErrorList,
) -> (Node, (f64, f64)) {
    let common = item.common().clone();
    let placed_x = common.x.map(|x| origin.0 + x);
    let placed_y = common.y.map(|y| origin.1 + y);
    let placed = placed_x.zip(placed_y).map(|(x, y)| Placed {
        x,
        y,
        x_percent: common.x_percent,
        y_percent: common.y_percent,
    });
    // Where the item's box is laid from: the anchor point the file places,
    // or, for a container's child, the point the container assigns — the
    // child's own anchor has no `x` or `y` to place.
    let (point, anchor) = match (placed_x, placed_y) {
        (Some(x), Some(y)) => {
            let anchor = item_anchor(item);
            ((x, y), anchor)
        }
        _ => ((0.0, 0.0), layout_core::Anchor::TopLeft),
    };
    match item {
        Item::Rect(rect) => {
            let box_ = box_at(point, rect.w, rect.h, anchor);
            (
                Node {
                    common,
                    box_,
                    placed,
                    body: Body::Rect {
                        radius: rect.radius,
                        fill: rect.fill.clone(),
                        stroke: rect.stroke.clone(),
                    },
                    children: Vec::new(),
                },
                (box_.w, box_.h),
            )
        }
        Item::Text(text) => {
            let paint = TextPaint {
                text: text.text.clone(),
                font: text.font.clone(),
                fallback: text.fallback.clone(),
                size: text.size,
                line_height: text.line_height,
                color: text.color,
                align: text.align,
                bold: text_system
                    .face_weight(&text.font)
                    .is_some_and(|weight| weight >= 700),
            };
            // The text wraps at its own `w` when it names one, else at the
            // width the container gives it.
            let wrap_width = text.w.or(wrap);
            let (shaped_width, shaped_height, lines) = shape_text(&paint, wrap_width, text_system);
            let missing = missing_glyphs(&paint, text_system);
            let w = text.w.unwrap_or(shaped_width);
            let h = text.h.unwrap_or(shaped_height);
            let box_ = box_at(point, w, h, anchor);
            (
                Node {
                    common,
                    box_,
                    placed,
                    body: Body::Text {
                        paint,
                        lines,
                        shaped_width,
                        shaped_height,
                        wrap_width,
                        declared_h: text.h,
                        missing,
                    },
                    children: Vec::new(),
                },
                (box_.w, box_.h),
            )
        }
        Item::Image(image) => {
            let (w, h) = image_box(image, sizes, errors);
            let box_ = box_at(point, w, h, anchor);
            (
                Node {
                    common,
                    box_,
                    placed,
                    body: Body::Image {
                        path: image.path.clone(),
                        fit: image.fit,
                    },
                    children: Vec::new(),
                },
                (box_.w, box_.h),
            )
        }
        Item::Group(group) => {
            // The group's origin is the point its `x` and `y` place; the
            // children keep their own positions relative to it. A group has
            // no anchor: it has no size of its own to place by.
            let group_origin = (placed_x.unwrap_or(origin.0), placed_y.unwrap_or(origin.1));
            let mut children = Vec::with_capacity(group.items.len());
            let mut union: Option<BBox> = None;
            for child in &group.items {
                let (node, _) = layout_item(child, group_origin, None, text_system, sizes, errors);
                union = Some(match union {
                    Some(so_far) => union_box(so_far, node.box_),
                    None => node.box_,
                });
                children.push(node);
            }
            let box_ = union.unwrap_or(BBox {
                x: group_origin.0,
                y: group_origin.1,
                w: 0.0,
                h: 0.0,
            });
            (
                Node {
                    common,
                    box_,
                    placed,
                    body: Body::Group,
                    children,
                },
                (box_.w, box_.h),
            )
        }
        Item::Container(container) => match container.axis {
            Axis::Grid => layout_grid(container, common, placed, text_system, sizes, errors),
            _ => layout_container(container, common, placed, wrap, text_system, sizes, errors),
        },
        Item::Connector(connector) => {
            let (route, from, to, free_endpoints) = match &connector.shape {
                ConnectorShape::Free(points) => (
                    shaped_route(
                        (points[0].0, points[1].0),
                        (points[2].0, points[3].0),
                        connector.route,
                    ),
                    None,
                    None,
                    Some(*points),
                ),
                // The bound form is computed once every box is known; the
                // placeholder joins two equal points until then.
                ConnectorShape::Bound { from, to } => (
                    vec![(0.0, 0.0), (0.0, 0.0)],
                    Some(from.clone()),
                    Some(to.clone()),
                    None,
                ),
            };
            let box_ = route_box(&route);
            let laid = LaidConnector {
                route,
                route_mode: connector.route,
                gap: connector.gap,
                stroke: connector.stroke.clone(),
                opacity: common.opacity,
                arrow: connector.arrow,
                from,
                to,
                free_endpoints,
            };
            (
                Node {
                    common,
                    box_,
                    placed,
                    body: Body::Connector(laid),
                    children: Vec::new(),
                },
                (box_.w, box_.h),
            )
        }
    }
}

/// The anchor an item carries, for the point its `x` and `y` place.
fn item_anchor(item: &Item) -> layout_core::Anchor {
    match item {
        Item::Rect(rect) => rect.anchor,
        Item::Text(text) => text.anchor,
        Item::Image(image) => image.anchor,
        Item::Container(container) => container.anchor,
        // A group has no anchor: it has no size of its own to place by.
        Item::Group(_) | Item::Connector(_) => layout_core::Anchor::TopLeft,
    }
}

/// A `row` or `column`: it is placed like any item, then it places its
/// children in a line. The children are laid out first around the origin,
/// so their sizes are known, and translated once the container's box is.
/// With `distribute = "evenly"` the written `gap` is replaced by the gap
/// that spreads the children with their outer edges on the padding.
fn layout_container(
    container: &crate::resolve::Container,
    common: Common,
    placed: Option<Placed>,
    _wrap: Option<f64>,
    text_system: &mut TextSystem,
    sizes: &impl ImageSizes,
    errors: &mut ErrorList,
) -> (Node, (f64, f64)) {
    let axis = container.axis;
    let is_row = axis == Axis::Row;
    // The point the container's own `x` and `y` place: absolute, since the
    // container is a placed item when it carries a position and a
    // container-placed child laid around the origin when it does not.
    let point = (
        placed.map(|p| p.x).unwrap_or(0.0),
        placed.map(|p| p.y).unwrap_or(0.0),
    );
    let anchor = if common.x.is_some() {
        container.anchor
    } else {
        layout_core::Anchor::TopLeft
    };
    // The width text children wrap at: the container's inner width, when
    // the container's own width is given.
    let child_wrap = container
        .w
        .map(|w| (w - container.padding.left() - container.padding.right()).max(0.0));
    let mut children = Vec::with_capacity(container.items.len());
    for child in &container.items {
        let (node, _) = layout_item(child, (0.0, 0.0), child_wrap, text_system, sizes, errors);
        children.push(node);
    }
    // The content size: the children, the gaps between them, and the
    // padding, along the container's axis and across it. A distributed
    // container's gaps are elastic, so the content is the children and the
    // padding alone.
    let gaps = if container.distribute {
        0.0
    } else {
        container.gap * children.len().saturating_sub(1) as f64
    };
    let (content_w, content_h) = if is_row {
        let main: f64 = children.iter().map(|node| node.box_.w).sum();
        let cross = children
            .iter()
            .map(|node| node.box_.h)
            .fold(0.0_f64, f64::max);
        (
            container.padding.left() + main + gaps + container.padding.right(),
            container.padding.top() + cross + container.padding.bottom(),
        )
    } else {
        let main: f64 = children.iter().map(|node| node.box_.h).sum();
        let cross = children
            .iter()
            .map(|node| node.box_.w)
            .fold(0.0_f64, f64::max);
        (
            container.padding.left() + cross + container.padding.right(),
            container.padding.top() + main + gaps + container.padding.bottom(),
        )
    };
    let given_w = container.w;
    let given_h = container.h;
    if let Some(w) = given_w
        && content_w > w + EPSILON
    {
        errors.push(at_node(
            common.line,
            common.column,
            "INPUT_LAYOUT",
            format!(
                "the {} `{}` needs {} px of width but its box is {} px",
                axis.name(),
                common.label,
                number(content_w),
                number(w)
            ),
            "give the container more room, or make the content smaller",
        ));
    }
    if let Some(h) = given_h
        && content_h > h + EPSILON
    {
        errors.push(at_node(
            common.line,
            common.column,
            "INPUT_LAYOUT",
            format!(
                "the {} `{}` needs {} px of height but its box is {} px",
                axis.name(),
                common.label,
                number(content_h),
                number(h)
            ),
            "give the container more room, or make the content smaller",
        ));
    }
    let w = given_w.unwrap_or(content_w);
    let h = given_h.unwrap_or(content_h);
    let box_ = box_at(point, w, h, anchor);
    // The children: along the axis from the left padding, across it by the
    // container's align. Distributed, the gap between two children is the
    // free main-axis room shared out equally, so the outer children touch
    // the padding; one child leaves no gap to share.
    let step_gap = if container.distribute {
        let inner_main = if is_row {
            box_.w - container.padding.left() - container.padding.right()
        } else {
            box_.h - container.padding.top() - container.padding.bottom()
        };
        let sizes: f64 = children
            .iter()
            .map(|node| if is_row { node.box_.w } else { node.box_.h })
            .sum();
        let count = children.len();
        if count > 1 {
            (inner_main - sizes) / (count - 1) as f64
        } else {
            0.0
        }
    } else {
        container.gap
    };
    let inner_main = if is_row {
        box_.h - container.padding.top() - container.padding.bottom()
    } else {
        box_.w - container.padding.left() - container.padding.right()
    };
    let mut cursor = if is_row {
        box_.x + container.padding.left()
    } else {
        box_.y + container.padding.top()
    };
    for node in &mut children {
        let (x, y) = if is_row {
            let x = cursor;
            cursor += node.box_.w + step_gap;
            let y = box_.y
                + container.padding.top()
                + cross_offset(inner_main, node.box_.h, container.align);
            (x, y)
        } else {
            let y = cursor;
            cursor += node.box_.h + step_gap;
            let x = box_.x
                + container.padding.left()
                + cross_offset(inner_main, node.box_.w, container.align);
            (x, y)
        };
        // The child was laid around the origin; the container's assignment
        // is the translation.
        translate_node(node, x, y);
    }
    let size = (box_.w, box_.h);
    (
        Node {
            common,
            box_,
            placed,
            body: Body::Container {
                axis,
                radius: container.radius,
                fill: container.fill.clone(),
            },
            children,
        },
        size,
    )
}

/// A `grid`: it is placed like any item, then it places its children
/// row-major in the cells of `columns` columns. The column width is the
/// inner width with the gaps between the columns taken out, divided by the
/// columns; without a given `w`, the widest child decides. Each row is
/// `row_h` tall when given, else as tall as its tallest child. A child
/// keeps its own size: one larger than its cell overflows the cell, for
/// the checker to report. The `align` places a partial last row along the
/// grid's main axis; full rows start at the left padding.
fn layout_grid(
    container: &crate::resolve::Container,
    common: Common,
    placed: Option<Placed>,
    text_system: &mut TextSystem,
    sizes: &impl ImageSizes,
    errors: &mut ErrorList,
) -> (Node, (f64, f64)) {
    let point = (
        placed.map(|p| p.x).unwrap_or(0.0),
        placed.map(|p| p.y).unwrap_or(0.0),
    );
    let anchor = if common.x.is_some() {
        container.anchor
    } else {
        layout_core::Anchor::TopLeft
    };
    let columns = container
        .columns
        .map_or(1, |columns| columns.max(1) as usize);
    let gap = container.gap;
    // The column width when `w` is given, before the children exist: text
    // children wrap at the width their cell gives them.
    let given_column_width = container.w.map(|w| {
        ((w - container.padding.left() - container.padding.right() - gap * (columns - 1) as f64)
            .max(0.0))
            / columns as f64
    });
    let child_wrap = given_column_width.filter(|width| *width > 0.0);
    let mut children = Vec::with_capacity(container.items.len());
    for child in &container.items {
        let (node, _) = layout_item(child, (0.0, 0.0), child_wrap, text_system, sizes, errors);
        children.push(node);
    }
    let column_width = given_column_width.unwrap_or_else(|| {
        children
            .iter()
            .map(|node| node.box_.w)
            .fold(0.0_f64, f64::max)
    });
    // The rows: `row_h` tall each when the file fixes one, else as tall as
    // the row's tallest child.
    let row_count = children.len().div_ceil(columns);
    let row_heights: Vec<f64> = (0..row_count)
        .map(|row| {
            container.row_h.unwrap_or_else(|| {
                children[row * columns..((row + 1) * columns).min(children.len())]
                    .iter()
                    .map(|node| node.box_.h)
                    .fold(0.0_f64, f64::max)
            })
        })
        .collect();
    let content_h = container.padding.top()
        + row_heights.iter().sum::<f64>()
        + gap * row_count.saturating_sub(1) as f64
        + container.padding.bottom();
    let content_w = container.padding.left()
        + column_width * columns as f64
        + gap * (columns - 1) as f64
        + container.padding.right();
    if let Some(h) = container.h
        && content_h > h + EPSILON
    {
        errors.push(at_node(
            common.line,
            common.column,
            "INPUT_LAYOUT",
            format!(
                "the grid `{}` needs {} px of height but its box is {} px",
                common.label,
                number(content_h),
                number(h)
            ),
            "give the grid more room, or make the content smaller",
        ));
    }
    let w = container.w.unwrap_or(content_w);
    let h = container.h.unwrap_or(content_h);
    let box_ = box_at(point, w, h, anchor);
    // The children: each at its cell's origin. A partial last row sits by
    // the `align`; full rows start at the left padding.
    let inner = w - container.padding.left() - container.padding.right();
    let mut row_top = box_.y + container.padding.top();
    for (row, slice) in children.chunks_mut(columns).enumerate() {
        let row_width =
            column_width * slice.len() as f64 + gap * slice.len().saturating_sub(1) as f64;
        let offset = if slice.len() == columns {
            0.0
        } else {
            let free = (inner - row_width).max(0.0);
            match container.align {
                CrossAlign::Start => 0.0,
                CrossAlign::Center => free / 2.0,
                CrossAlign::End => free,
            }
        };
        for (column, node) in slice.iter_mut().enumerate() {
            let x =
                box_.x + container.padding.left() + offset + column as f64 * (column_width + gap);
            translate_node(node, x, row_top);
        }
        row_top += row_heights[row] + gap;
    }
    let size = (box_.w, box_.h);
    (
        Node {
            common,
            box_,
            placed,
            body: Body::Container {
                axis: Axis::Grid,
                radius: container.radius,
                fill: container.fill.clone(),
            },
            children,
        },
        size,
    )
}

/// How far along the inner cross size a child of `size` sits, by the
/// container's align.
fn cross_offset(available: f64, size: f64, align: CrossAlign) -> f64 {
    match align {
        CrossAlign::Start => 0.0,
        CrossAlign::Center => (available - size) / 2.0,
        CrossAlign::End => available - size,
    }
}

/// Moves a laid subtree by a delta: the boxes, the placed points and the
/// connector routes, down through the children.
fn translate_node(node: &mut Node, dx: f64, dy: f64) {
    node.box_.x += dx;
    node.box_.y += dy;
    if let Some(placed) = &mut node.placed {
        placed.x += dx;
        placed.y += dy;
    }
    if let Body::Connector(connector) = &mut node.body {
        for point in &mut connector.route {
            point.0 += dx;
            point.1 += dy;
        }
    }
    for child in &mut node.children {
        translate_node(child, dx, dy);
    }
}

/// The box an item of `w` by `h` takes when its `point` places its anchor.
fn box_at(point: (f64, f64), w: f64, h: f64, anchor: layout_core::Anchor) -> BBox {
    let (ax, ay) = anchor.factors();
    BBox {
        x: point.0 - w * ax,
        y: point.1 - h * ay,
        w,
        h,
    }
}

/// The union of two boxes: the smallest box holding both.
fn union_box(a: BBox, b: BBox) -> BBox {
    let left = a.x.min(b.x);
    let top = a.y.min(b.y);
    let right = (a.x + a.w).max(b.x + b.w);
    let bottom = (a.y + a.h).max(b.y + b.h);
    BBox {
        x: left,
        y: top,
        w: right - left,
        h: bottom - top,
    }
}

/// Shapes one text: the shaped width, the shaped height, and the line
/// count, from the shared measurer. A text whose fonts the system does not
/// know shapes to nothing, the size of the nothing it draws.
fn shape_text(
    paint: &TextPaint,
    wrap_width: Option<f64>,
    text_system: &mut TextSystem,
) -> (f64, f64, u32) {
    match text_system.layout(&paint.spec(wrap_width)) {
        Some(lines) => {
            let (width, height) = laid_size(&lines, paint.line_height);
            (width, height, lines.len() as u32)
        }
        None => (0.0, 0.0, 0),
    }
}

/// The characters the text carries that no font of its chain — the named
/// font, then the fallbacks, in order — has a glyph for. Control characters
/// are line structure, not glyphs, and are never missing.
fn missing_glyphs(paint: &TextPaint, text_system: &mut TextSystem) -> Option<MissingGlyphs> {
    let chain: Vec<String> = text_system
        .family_name(&paint.font)
        .map(str::to_owned)
        .into_iter()
        .chain(
            paint
                .fallback
                .iter()
                .filter_map(|name| text_system.family_name(name).map(str::to_owned)),
        )
        .collect();
    let mut count = 0u32;
    let mut first: Option<char> = None;
    for c in paint.text.chars() {
        if c.is_control() {
            continue;
        }
        let covered = chain.iter().any(|family| text_system.covers(family, c));
        if !covered {
            count += 1;
            first = first.or(Some(c));
        }
    }
    first.map(|first| MissingGlyphs { count, first })
}

/// The box of an image: the sizes the file gives, the missing one from the
/// image's pixel aspect.
fn image_box(
    image: &crate::resolve::Image,
    sizes: &impl ImageSizes,
    errors: &mut ErrorList,
) -> (f64, f64) {
    match (image.w, image.h) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, aspect_height(image, w, sizes, errors)),
        (None, Some(h)) => (aspect_width(image, h, sizes, errors), h),
        // Resolve refuses an image with neither size; this arm exists so a
        // caller that ignores the errors still gets a box.
        (None, None) => (0.0, 0.0),
    }
}

fn aspect_height(
    image: &crate::resolve::Image,
    w: f64,
    sizes: &impl ImageSizes,
    errors: &mut ErrorList,
) -> f64 {
    match sizes.size(&image.path) {
        Some((pixel_w, pixel_h)) if pixel_w > 0 => w * f64::from(pixel_h) / f64::from(pixel_w),
        _ => {
            unknown_image(image, errors);
            0.0
        }
    }
}

fn aspect_width(
    image: &crate::resolve::Image,
    h: f64,
    sizes: &impl ImageSizes,
    errors: &mut ErrorList,
) -> f64 {
    match sizes.size(&image.path) {
        Some((pixel_w, pixel_h)) if pixel_h > 0 => h * f64::from(pixel_w) / f64::from(pixel_h),
        _ => {
            unknown_image(image, errors);
            0.0
        }
    }
}

fn unknown_image(image: &crate::resolve::Image, errors: &mut ErrorList) {
    errors.push(at_node(
        image.common.line,
        image.common.column,
        "INPUT_IMAGE_MISSING",
        format!(
            "the image `{}` points at \"{}\", whose pixel size the layout does not know",
            image.common.label, image.path
        ),
        "an image draws only after its file is read into the sizes map; check that the image exists",
    ));
}

/// A number for an error message: whole when whole, one decimal otherwise.
fn number(value: f64) -> String {
    if (value - value.round()).abs() < f64::EPSILON {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    }
}

// ---- connector routes ----

/// The untrimmed route from `a` to `b`: a straight line, or an elbow that
/// runs along the axis of the larger delta first — horizontally first when
/// the deltas are equal (a stated reading).
fn shaped_route(a: (f64, f64), b: (f64, f64), mode: Route) -> Vec<(f64, f64)> {
    match mode {
        Route::Straight => vec![a, b],
        Route::Elbow => {
            let dx = (b.0 - a.0).abs();
            let dy = (b.1 - a.1).abs();
            if dx >= dy {
                vec![a, (b.0, a.1), b]
            } else {
                vec![a, (a.0, b.1), b]
            }
        }
    }
}

/// The box a route's points cover.
fn route_box(route: &[(f64, f64)]) -> BBox {
    let Some(first) = route.first() else {
        return BBox {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
    };
    let (mut min_x, mut min_y) = (first.0, first.1);
    let (mut max_x, mut max_y) = (first.0, first.1);
    for (x, y) in route.iter().skip(1) {
        min_x = min_x.min(*x);
        min_y = min_y.min(*y);
        max_x = max_x.max(*x);
        max_y = max_y.max(*y);
    }
    BBox {
        x: min_x,
        y: min_y,
        w: max_x - min_x,
        h: max_y - min_y,
    }
}

/// The bound route: centre to centre through the boxes, trimmed where it
/// crosses each box's edge, keeping `gap` pixels from that edge. When the
/// boxes leave no room for the gaps, the route runs edge to edge.
fn bound_route(from_box: &BBox, to_box: &BBox, gap: f64, mode: Route) -> Vec<(f64, f64)> {
    let a = from_box.centre();
    let b = to_box.centre();
    let base = shaped_route(a, b, mode);
    let total = route_length(&base);
    let start_exit = exit_arc(&base, from_box);
    let end_enter = total - exit_arc(&reversed(&base), to_box);
    // The drawn part runs from just outside the `from` box to just inside
    // the `to` box, each kept `gap` from the edge.
    let start_arc = start_exit + gap;
    let end_arc = end_enter - gap;
    if end_arc - start_arc < EPSILON {
        // No room: run edge to edge.
        let (start, _) = point_at_arc(&base, start_exit);
        let (end, _) = point_at_arc(&base, end_enter);
        return vec![start, end];
    }
    trimmed_route(&base, start_arc, end_arc)
}

/// The total length of a polyline.
fn route_length(route: &[(f64, f64)]) -> f64 {
    route
        .windows(2)
        .map(|pair| segment_length(pair[0], pair[1]))
        .sum()
}

fn segment_length(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()
}

fn reversed(route: &[(f64, f64)]) -> Vec<(f64, f64)> {
    route.iter().rev().copied().collect()
}

/// The arc length, from the start, at which the polyline first leaves a
/// box it begins inside. The whole length when it never leaves.
fn exit_arc(route: &[(f64, f64)], box_: &BBox) -> f64 {
    let mut arc = 0.0;
    for pair in route.windows(2) {
        let (p, q) = (pair[0], pair[1]);
        let length = segment_length(p, q);
        if box_.contains(q.0, q.1) {
            arc += length;
            continue;
        }
        let t = exit_parameter(p, q, box_);
        return arc + t * length;
    }
    arc
}

/// The point and direction at an arc length along a polyline.
fn point_at_arc(route: &[(f64, f64)], arc: f64) -> ((f64, f64), (f64, f64)) {
    if route.len() < 2 {
        let point = route.first().copied().unwrap_or((0.0, 0.0));
        return (point, (1.0, 0.0));
    }
    let mut remaining = arc.max(0.0);
    for pair in route.windows(2) {
        let (p, q) = (pair[0], pair[1]);
        let length = segment_length(p, q);
        if remaining <= length || length == 0.0 {
            let t = if length == 0.0 {
                0.0
            } else {
                remaining / length
            };
            let direction = ((q.0 - p.0) / length, (q.1 - p.1) / length);
            return ((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t), direction);
        }
        remaining -= length;
    }
    let last = *route.last().expect("checked above");
    let before = route[route.len() - 2];
    let length = segment_length(before, last);
    let direction = if length == 0.0 {
        (1.0, 0.0)
    } else {
        ((last.0 - before.0) / length, (last.1 - before.1) / length)
    };
    (last, direction)
}

/// The part of a polyline between two arc lengths, with the direction kept
/// across the cut points.
fn trimmed_route(route: &[(f64, f64)], start_arc: f64, end_arc: f64) -> Vec<(f64, f64)> {
    let (start, _) = point_at_arc(route, start_arc);
    let (end, _) = point_at_arc(route, end_arc);
    // The corner points between the two cuts, exclusive.
    let mut points = vec![start];
    let mut arc = 0.0;
    for pair in route.windows(2) {
        let length = segment_length(pair[0], pair[1]);
        let corner = arc + length;
        if corner > start_arc && corner < end_arc {
            points.push(pair[1]);
        }
        arc = corner;
    }
    points.push(end);
    points
}

/// The distance from a point along a unit direction to where the ray
/// leaves a box it starts inside. The bound connector's trimming and the
/// property tests that pin it read the same math.
pub fn exit_distance(point: (f64, f64), direction: (f64, f64), box_: &BBox) -> f64 {
    let tx = if direction.0 > 0.0 {
        (box_.x + box_.w - point.0) / direction.0
    } else if direction.0 < 0.0 {
        (box_.x - point.0) / direction.0
    } else {
        f64::INFINITY
    };
    let ty = if direction.1 > 0.0 {
        (box_.y + box_.h - point.1) / direction.1
    } else if direction.1 < 0.0 {
        (box_.y - point.1) / direction.1
    } else {
        f64::INFINITY
    };
    tx.min(ty).max(0.0)
}

/// The parameter `t` in `p + t·(q - p)` where the segment, starting inside
/// the box, crosses the box's boundary; 1.0 when it never crosses.
fn exit_parameter(p: (f64, f64), q: (f64, f64), box_: &BBox) -> f64 {
    let d = (q.0 - p.0, q.1 - p.1);
    let tx = if d.0 > 0.0 {
        (box_.x + box_.w - p.0) / d.0
    } else if d.0 < 0.0 {
        (box_.x - p.0) / d.0
    } else {
        f64::INFINITY
    };
    let ty = if d.1 > 0.0 {
        (box_.y + box_.h - p.1) / d.1
    } else if d.1 < 0.0 {
        (box_.y - p.1) / d.1
    } else {
        f64::INFINITY
    };
    let t = tx.min(ty);
    if t.is_finite() && (0.0..=1.0).contains(&t) {
        t
    } else {
        1.0
    }
}

/// How much of a segment's length lies inside a box.
pub fn segment_inside_length(p: (f64, f64), q: (f64, f64), box_: &BBox) -> f64 {
    let d = (q.0 - p.0, q.1 - p.1);
    let length = segment_length(p, q);
    if length == 0.0 {
        return 0.0;
    }
    let (tmin, tmax) = slab_range(p, d, box_);
    let tmin = tmin.max(0.0);
    let tmax = tmax.min(1.0);
    if tmax > tmin {
        (tmax - tmin) * length
    } else {
        0.0
    }
}

/// The slab range of a ray against a box: the parameters where it enters
/// and leaves the box's slabs, unclamped.
fn slab_range(p: (f64, f64), d: (f64, f64), box_: &BBox) -> (f64, f64) {
    let axis_range = |p: f64, d: f64, lo: f64, hi: f64| -> (f64, f64) {
        if d > 0.0 {
            ((lo - p) / d, (hi - p) / d)
        } else if d < 0.0 {
            ((hi - p) / d, (lo - p) / d)
        } else if p >= lo && p <= hi {
            (f64::NEG_INFINITY, f64::INFINITY)
        } else {
            (f64::INFINITY, f64::NEG_INFINITY)
        }
    };
    let (tx0, tx1) = axis_range(p.0, d.0, box_.x, box_.x + box_.w);
    let (ty0, ty1) = axis_range(p.1, d.1, box_.y, box_.y + box_.h);
    (tx0.max(ty0), tx1.min(ty1))
}
