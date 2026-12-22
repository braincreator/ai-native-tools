//! The design after substitution and lookup, ready to validate.
//!
//! [`resolve`] applies the rules that need the tables the file defines:
//! variables, palette names, fonts, ids, `allow` lists, and the geometry
//! rules that can be judged per item. It collects every problem it finds
//! into one [`ErrorList`], each located at the item's `type` line — the raw
//! model carries no spans, so the locations are found by searching the
//! design text, the way `reel-core` locates its resolve errors, and the
//! found line is recorded on every node so the later stages locate their
//! errors without searching again. Those later errors carry no file name;
//! the adapter sets it with [`in_file`](crate::error::in_file).

use std::collections::BTreeMap;

use agent_contract::ErrorList;
use layout_core::Align;

use crate::color::{Color, Gradient};
use crate::error::{at, line_column};
use crate::raw::{Fit, Padding, RawBackground, RawColor, RawFill, RawFrame, RawItem, RawStroke};
use crate::value::{Anchor, RawValue};

/// The largest nesting of items inside items: the frame's own items are at
/// depth 0 (design 3.2, "at most 8 deep").
pub const MAX_ITEM_DEPTH: usize = 8;

/// The whole design after substitution and lookup: every color is known,
/// every font is named in `[fonts]`, every percent is a number.
#[derive(Debug, Clone)]
pub struct Document {
    pub output: Output,
    /// The line of the `[output]` table, where the whole-document errors
    /// of the validate stage report.
    pub line: u32,
    pub column: u32,
    pub frames: Vec<Frame>,
}

/// The size of the canvas every frame draws on.
#[derive(Debug, Clone, Copy)]
pub struct Output {
    pub width: u32,
    pub height: u32,
}

/// One frame: a picture on the canvas.
#[derive(Debug, Clone)]
pub struct Frame {
    pub id: String,
    /// The frame's own line, for the errors the layout stage raises.
    pub line: u32,
    pub column: u32,
    pub background: Option<Background>,
    /// The step the `off_grid` warning measures against, when the frame
    /// names one.
    pub grid: Option<f64>,
    pub items: Vec<Item>,
}

/// What is behind a frame's items: a fill, or an image that fills the frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Background {
    Fill(Fill),
    Image { path: String, fit: Fit },
}

/// A fill that is either one known color or a gradient over known colors.
#[derive(Debug, Clone, PartialEq)]
pub enum Fill {
    Solid(Color),
    Gradient(Gradient),
}

/// The outline of a rectangle or a connector.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub color: Color,
    pub width: f64,
}

/// The keys every item carries: its name, its place in the file, its
/// resolved position relative to its parent's origin, and its rule
/// silencers.
#[derive(Debug, Clone)]
pub struct Common {
    pub id: Option<String>,
    /// The name findings use: the `id`, or, without one, the type and the
    /// depth-first position in file order, like `text 3`.
    pub label: String,
    /// The item's depth-first position in file order within its frame,
    /// counted from 1.
    pub index: usize,
    pub line: u32,
    pub column: u32,
    /// Where the item sits relative to its parent's origin, after the
    /// percent form is resolved against the output size. `None` for the
    /// children of a container, which the container places.
    pub x: Option<f64>,
    pub y: Option<f64>,
    /// Whether the file wrote `x` and `y` as percents: the `off_grid` rule
    /// checks pixel values only, never percents.
    pub x_percent: bool,
    pub y_percent: bool,
    /// Clamped into the file's 0-to-1 range.
    pub opacity: f64,
    /// The rule ids the item may break, with the sentence that says why.
    pub allow: Vec<String>,
    pub reason: Option<String>,
}

/// A rectangle with its geometry, fill and stroke.
#[derive(Debug, Clone)]
pub struct Rect {
    pub common: Common,
    pub w: f64,
    pub h: f64,
    pub radius: Option<f64>,
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
    pub anchor: Anchor,
}

/// A piece of text with its font names, size and color.
#[derive(Debug, Clone)]
pub struct Text {
    pub common: Common,
    pub text: String,
    pub font: String,
    pub fallback: Vec<String>,
    pub size: f64,
    pub line_height: f64,
    pub color: Color,
    pub align: Align,
    /// The width the text wraps at, when the file gives one.
    pub w: Option<f64>,
    /// The box height, when the file gives one; the `text_overflow` rule
    /// checks the shaped text against it.
    pub h: Option<f64>,
    pub anchor: Anchor,
}

/// An image layer: the path it loads from, its optional sizes and its fit.
/// The size left unset follows from the image's pixel aspect at layout time.
#[derive(Debug, Clone)]
pub struct Image {
    pub common: Common,
    pub path: String,
    pub fit: Fit,
    pub w: Option<f64>,
    pub h: Option<f64>,
    pub anchor: Anchor,
}

/// A group: it translates its children; it draws nothing and has no size
/// of its own, so it has no anchor.
#[derive(Debug, Clone)]
pub struct Group {
    pub common: Common,
    pub items: Vec<Item>,
}

/// The way a container places its children: along a line, or in the cells
/// of a grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Left to right.
    Row,
    /// Top to bottom.
    Column,
    /// Row-major in `columns` columns.
    Grid,
}

impl Axis {
    /// The name the file writes in the item's `type` key.
    pub fn name(self) -> &'static str {
        match self {
            Axis::Row => "row",
            Axis::Column => "column",
            Axis::Grid => "grid",
        }
    }
}

/// Where the children of a container sit across the line. On a `grid` the
/// same key places a partial last row along the main axis instead.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CrossAlign {
    #[default]
    Start,
    Center,
    End,
}

/// A `row`, `column` or `grid` container: it places its children, so the
/// file need not compute coordinates by hand (design 3.3).
#[derive(Debug, Clone)]
pub struct Container {
    pub common: Common,
    pub axis: Axis,
    /// The size the file gives; without it the container is as wide or as
    /// tall as its content. A grid's `w` divides into the column widths.
    pub w: Option<f64>,
    pub h: Option<f64>,
    /// How many columns a grid lays its children into; `None` for a `row`
    /// or `column`, which lays one line.
    pub columns: Option<u32>,
    pub gap: f64,
    pub padding: Padding,
    /// Where the children sit across the line; on a grid, where a partial
    /// last row sits along it.
    pub align: CrossAlign,
    /// Whether the file wrote `distribute = "evenly"`: the children spread
    /// with equal gaps, touching the padding. A `row` needs its `w`, a
    /// `column` its `h`, for this.
    pub distribute: bool,
    /// A grid's fixed row height, in pixels; `None` sizes each row to its
    /// tallest child.
    pub row_h: Option<f64>,
    pub fill: Option<Fill>,
    pub radius: Option<f64>,
    pub anchor: Anchor,
    pub items: Vec<Item>,
}

/// The two forms of a connector's ends (design 3.4): four coordinates, or
/// the ids of two items of the frame.
#[derive(Debug, Clone)]
pub enum ConnectorShape {
    /// `x1, y1, x2, y2`, each with whether the file wrote it as a percent.
    Free([(f64, bool); 4]),
    /// The ids of two items of the frame, checked at resolve time.
    Bound { from: String, to: String },
}

/// The shape of a connector's route.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    Straight,
    Elbow,
}

/// Where a connector draws arrowheads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Arrow {
    #[default]
    None,
    End,
    Start,
    Both,
}

/// A connector: a line with a stroke, an optional route shape and
/// arrowheads.
#[derive(Debug, Clone)]
pub struct Connector {
    pub common: Common,
    pub shape: ConnectorShape,
    /// The distance the bound form keeps from each item's edge.
    pub gap: f64,
    pub route: Route,
    pub arrow: Arrow,
    pub stroke: Stroke,
}

/// One drawable item.
#[derive(Debug, Clone)]
pub enum Item {
    Rect(Box<Rect>),
    Text(Box<Text>),
    Image(Box<Image>),
    Group(Box<Group>),
    Container(Box<Container>),
    Connector(Box<Connector>),
}

impl Item {
    /// The keys every item carries.
    pub fn common(&self) -> &Common {
        match self {
            Item::Rect(item) => &item.common,
            Item::Text(item) => &item.common,
            Item::Image(item) => &item.common,
            Item::Group(item) => &item.common,
            Item::Container(item) => &item.common,
            Item::Connector(item) => &item.common,
        }
    }

    /// The name the file writes in the item's `type` key.
    pub fn kind(&self) -> &'static str {
        match self {
            Item::Rect(_) => "rect",
            Item::Text(_) => "text",
            Item::Image(_) => "image",
            Item::Group(_) => "group",
            Item::Container(item) => item.axis.name(),
            Item::Connector(_) => "connector",
        }
    }

    /// The name findings use: the `id`, or, without one, the type and the
    /// depth-first position in file order, like `text 3`.
    pub fn label(&self) -> &str {
        &self.common().label
    }

    /// The rule ids the item may break.
    pub fn allow(&self) -> &[String] {
        &self.common().allow
    }

    /// Walks the item and its children in file order, depth first.
    pub fn walk<'a>(&'a self, visit: &mut dyn FnMut(&'a Item)) {
        visit(self);
        match self {
            Item::Group(group) => {
                for child in &group.items {
                    child.walk(visit);
                }
            }
            Item::Container(container) => {
                for child in &container.items {
                    child.walk(visit);
                }
            }
            _ => {}
        }
    }
}

/// Substitutes variables, looks up palette names, checks the ids and the
/// geometry, and records every node's line in the file. `text` is the
/// design the raw model was parsed from; the found lines are where the
/// errors of this and the later stages are reported.
pub fn resolve(raw: &crate::raw::RawDesign, text: &str) -> Result<Document, ErrorList> {
    let mut errors = ErrorList::default();
    let mut ctx = Ctx {
        text,
        output_width: f64::from(raw.output.width),
        output_height: f64::from(raw.output.height),
        vars: &raw.vars,
        palette: &raw.palette,
        fonts: &raw.fonts,
        errors: &mut errors,
    };
    let mut frames = Vec::with_capacity(raw.frames.len());
    let mut frame_ids: BTreeMap<String, ()> = BTreeMap::new();
    for (k, frame) in raw.frames.iter().enumerate() {
        frames.push(resolve_frame(frame, k, &mut ctx, &mut frame_ids));
    }
    if errors.0.is_empty() {
        let (line, column) = line_column(
            text,
            nth_line_offset_in(text, 0..text.len(), "[output]", 0).unwrap_or(0),
        );
        Ok(Document {
            output: Output {
                width: raw.output.width,
                height: raw.output.height,
            },
            line,
            column,
            frames,
        })
    } else {
        Err(errors)
    }
}

/// The tables a frame resolves against, and where its errors are collected.
struct Ctx<'a> {
    text: &'a str,
    output_width: f64,
    output_height: f64,
    vars: &'a BTreeMap<String, String>,
    palette: &'a BTreeMap<String, RawColor>,
    fonts: &'a BTreeMap<String, String>,
    errors: &'a mut ErrorList,
}

impl Ctx<'_> {
    /// One located error, at a found line's start.
    fn push(
        &mut self,
        offset: usize,
        code: &str,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) {
        self.errors
            .push(at(self.text, Some(offset..offset), code, message, hint));
    }
}

/// The per-frame search state: where the frame's text runs, how often each
/// item type has appeared in it, and the ids its items carry.
struct FrameCtx {
    /// The frame's own line, as a byte offset.
    offset: usize,
    /// The byte offset where the frame's text ends: the next `[[frames]]`
    /// line, or the end of the file.
    end: usize,
    /// How often each item type has appeared in this frame, so an item's
    /// errors are reported at its own `type` line. Children count too: the
    /// walk visits items in file order, the order the `type = "…"` lines
    /// hold.
    seen: BTreeMap<String, usize>,
    /// The ids the frame's items carry, collected as the walk visits them,
    /// so a connector may name an id written after it.
    ids: BTreeMap<String, ()>,
    /// How often each id has appeared, so a repeated id reports at its own
    /// line.
    id_occurrences: BTreeMap<String, usize>,
}

impl FrameCtx {
    /// The byte offset of the start of the `occurrence`-th line (from zero)
    /// that holds `marker`, searched within this frame's text.
    fn offset_of(&self, text: &str, marker: &str, occurrence: usize) -> Option<usize> {
        nth_line_offset_in(text, self.offset..self.end, marker, occurrence)
    }

    /// The byte offset of the next line that holds this type's
    /// `type = "…"` marker.
    fn next_type_offset(&mut self, text: &str, type_name: &str) -> usize {
        let marker = format!("type = \"{type_name}\"");
        let seen = self.seen.entry(type_name.to_owned()).or_insert(0);
        let occurrence = *seen;
        *seen += 1;
        self.offset_of(text, &marker, occurrence)
            .unwrap_or(self.offset)
    }

    /// The byte offset of the next line that carries an id, for the
    /// duplicate-id reports.
    fn next_id_offset(&mut self, text: &str, id: &str) -> usize {
        let marker = format!("id = \"{id}\"");
        let seen = self.id_occurrences.entry(id.to_owned()).or_insert(0);
        let occurrence = *seen;
        *seen += 1;
        self.offset_of(text, &marker, occurrence)
            .unwrap_or(self.offset)
    }
}

/// Resolves one frame: its id, background, grid and items, then the bound
/// forms of its connectors, which may name ids written after them.
fn resolve_frame(
    frame: &RawFrame,
    k: usize,
    ctx: &mut Ctx<'_>,
    frame_ids: &mut BTreeMap<String, ()>,
) -> Frame {
    let (offset, end) = frame_range(ctx.text, k);
    let (frame_line, frame_column) = line_column(ctx.text, offset);

    if frame_ids.insert(frame.id.clone(), ()).is_some() {
        let first = nth_line_offset_in(
            ctx.text,
            0..ctx.text.len(),
            &format!("id = \"{}\"", frame.id),
            0,
        );
        let where_line = first
            .map(|offset| line_column(ctx.text, offset).0)
            .map_or_else(String::new, |line| format!(" (first use on line {line})"));
        ctx.push(
            offset,
            "INPUT_DUPLICATE_ID",
            format!(
                "frame id \"{}\" is used more than once{}",
                frame.id, where_line
            ),
            "give every frame its own id; each frame exports to a file named by its id",
        );
    }
    let mut fc = FrameCtx {
        offset,
        end,
        seen: BTreeMap::new(),
        ids: BTreeMap::new(),
        id_occurrences: BTreeMap::new(),
    };

    let background = frame
        .background
        .as_ref()
        .map(|background| resolve_background(background, ctx, offset));

    if let Some(grid) = frame.grid
        && (!grid.is_finite() || grid <= 0.0)
    {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            format!("frame \"{}\" has a grid step of {grid}", frame.id),
            "grid is a step in pixels, a finite number greater than zero",
        );
    }

    let mut counter = 0;
    let mut items = Vec::with_capacity(frame.items.len());
    for item in &frame.items {
        items.push(resolve_item(
            item,
            Place::Rooted,
            0,
            &mut fc,
            ctx,
            &mut counter,
        ));
    }
    resolve_connector_bounds(&mut items, &fc, ctx);

    Frame {
        id: frame.id.clone(),
        line: frame_line,
        column: frame_column,
        background,
        grid: frame.grid.filter(|grid| grid.is_finite() && *grid > 0.0),
        items,
    }
}

/// Where an item sits: rooted in the frame or in a group, which it is
/// placed relative to, or a child of a container, which places it.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Rooted,
    GroupChild,
    ContainerChild,
}

/// Resolves one item and, when it holds children, its children in file
/// order. `depth` is how many item ancestors the item has; `counter` is the
/// frame's depth-first item counter, shared by the whole walk.
fn resolve_item(
    item: &RawItem,
    place: Place,
    depth: usize,
    fc: &mut FrameCtx,
    ctx: &mut Ctx<'_>,
    counter: &mut usize,
) -> Item {
    let type_name = raw_type_name(item);
    let offset = fc.next_type_offset(ctx.text, type_name);
    if depth > MAX_ITEM_DEPTH {
        ctx.push(
            offset,
            "INPUT_LAYOUT",
            "the items nest deeper than 8",
            "flatten the items: at most eight levels of items inside items",
        );
        // The subtree still resolves, so the walk and the file stay in step;
        // a broken depth alone does not hide the other errors.
    }
    let (line, column) = line_column(ctx.text, offset);
    *counter += 1;
    let index = *counter;

    let id = raw_id(item).cloned();
    let label = match &id {
        Some(id) => id.clone(),
        None => format!("{type_name} {index}"),
    };
    if let Some(id) = &id
        && fc.ids.insert(id.clone(), ()).is_some()
    {
        let id_offset = fc.next_id_offset(ctx.text, id);
        ctx.push(
            id_offset,
            "INPUT_DUPLICATE_ID",
            format!("item id \"{id}\" is used more than once in this frame"),
            "give every named item of a frame its own id; connectors name items by id",
        );
    }

    // The position rules: a child of a container is placed by it and names
    // no position; everything else is placed by x and y.
    let (x, y, x_percent, y_percent) = match raw_position(item) {
        (Some(x), Some(y)) => {
            if place == Place::ContainerChild {
                ctx.push(
                    offset,
                    "INPUT_LAYOUT",
                    format!(
                        "the {type_name} `{label}` is a child of a row, column or grid, which places it"
                    ),
                    "remove the position from the child; the container places it",
                );
            }
            resolve_position(x, y, ctx, offset)
        }
        (None, None) => {
            // A connector is placed by its endpoints or the items it joins,
            // never by x and y.
            if place != Place::ContainerChild && !matches!(item, RawItem::Connector(_)) {
                ctx.push(
                    offset,
                    "INPUT_TYPE",
                    format!("the {type_name} `{label}` carries no x or y"),
                    "place the item with x and y, in pixels or percents of the output size",
                );
            }
            (None, None, false, false)
        }
        _ => {
            ctx.push(
                offset,
                "INPUT_TYPE",
                format!("the {type_name} `{label}` carries only one of x and y"),
                "place the item with both x and y, or give neither and let a container place it",
            );
            (None, None, false, false)
        }
    };

    let opacity = raw_opacity(item).unwrap_or(1.0);
    let opacity = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            format!("the {type_name} `{label}` has an opacity that is not a finite number"),
            "use a finite number from 0.0 to 1.0",
        );
        1.0
    };
    let (allow, reason) = resolve_allow(item, ctx, offset, &label, type_name);

    let common = Common {
        id,
        label,
        index,
        line,
        column,
        x,
        y,
        x_percent,
        y_percent,
        opacity,
        allow,
        reason,
    };

    match item {
        RawItem::Rect(rect) => {
            let (w, h) = size_pair(rect.w, rect.h, "rect", &common, ctx, offset);
            let radius = rect
                .radius
                .map(|value| size_value(value, "radius", &common, "rect", ctx, offset))
                .unwrap_or(None);
            Item::Rect(Box::new(Rect {
                common,
                w,
                h,
                radius,
                fill: rect
                    .fill
                    .as_ref()
                    .map(|fill| resolve_fill(fill, ctx, offset)),
                stroke: rect
                    .stroke
                    .as_ref()
                    .map(|stroke| resolve_stroke(stroke, ctx, offset)),
                anchor: rect.anchor.unwrap_or_default(),
            }))
        }
        RawItem::Text(text_item) => {
            let w = text_item
                .w
                .map(|value| size_value(value, "w", &common, "text", ctx, offset))
                .unwrap_or(None);
            if let Some(w) = w
                && w <= 0.0
            {
                ctx.push(
                    offset,
                    "INPUT_ITEM_GEOMETRY",
                    format!("the text `{}` wraps at a w of {w}", common.label),
                    "the wrap width w is a number of pixels greater than zero",
                );
            }
            let h = text_item
                .h
                .map(|value| size_value(value, "h", &common, "text", ctx, offset))
                .unwrap_or(None);
            let size = text_item.size;
            if !size.is_finite() || size <= 0.0 {
                ctx.push(
                    offset,
                    "INPUT_ITEM_GEOMETRY",
                    format!("the text `{}` has a size of {size}", common.label),
                    "size is a number of pixels greater than zero",
                );
            }
            let line_height = text_item.line_height.unwrap_or(1.2 * size);
            if (!line_height.is_finite() || line_height <= 0.0) && size.is_finite() && size > 0.0 {
                ctx.push(
                    offset,
                    "INPUT_ITEM_GEOMETRY",
                    format!(
                        "the text `{}` has a line_height of {line_height}",
                        common.label
                    ),
                    "line_height is a number of pixels greater than zero",
                );
            }
            for name in std::iter::once(&text_item.font).chain(text_item.fallback.iter()) {
                if !ctx.fonts.contains_key(name) {
                    ctx.push(
                        offset,
                        "INPUT_FONT_UNKNOWN",
                        format!("font \"{name}\" names no entry of [fonts]"),
                        format!(
                            "name a font under [fonts] first; the known names: {}",
                            known_names(ctx.fonts.keys())
                        ),
                    );
                }
            }
            let color = resolve_color(&text_item.color, ctx, offset);
            Item::Text(Box::new(Text {
                common,
                text: substitute(&text_item.text, ctx, offset),
                font: text_item.font.clone(),
                fallback: text_item.fallback.clone(),
                // The repair values below never reach the layout: a file
                // with any error is never laid out. They keep the model
                // honest for a caller that ignores the errors.
                size: if size.is_finite() && size > 0.0 {
                    size
                } else {
                    1.0
                },
                line_height: if line_height.is_finite() && line_height > 0.0 {
                    line_height
                } else {
                    1.2
                },
                color,
                align: text_item.align.unwrap_or_default(),
                w: w.filter(|value| value.is_finite() && *value > 0.0),
                h: h.filter(|value| value.is_finite() && *value >= 0.0),
                anchor: text_item.anchor.unwrap_or_default(),
            }))
        }
        RawItem::Image(image) => {
            if image.w.is_none() && image.h.is_none() {
                ctx.push(
                    offset,
                    "INPUT_ITEM_GEOMETRY",
                    format!("the image `{}` has neither a w nor an h", common.label),
                    "give an image w or h; the missing dimension follows from the image's aspect ratio",
                );
            }
            let w = image
                .w
                .map(|value| size_value(value, "w", &common, "image", ctx, offset))
                .unwrap_or(None);
            let h = image
                .h
                .map(|value| size_value(value, "h", &common, "image", ctx, offset))
                .unwrap_or(None);
            Item::Image(Box::new(Image {
                common,
                path: substitute(&image.path, ctx, offset),
                fit: image.fit.unwrap_or_default(),
                w: w.filter(|value| value.is_finite() && *value >= 0.0),
                h: h.filter(|value| value.is_finite() && *value >= 0.0),
                anchor: image.anchor.unwrap_or_default(),
            }))
        }
        RawItem::Group(group) => {
            let items = resolve_children(&group.items, Place::GroupChild, depth, fc, ctx, counter);
            Item::Group(Box::new(Group { common, items }))
        }
        RawItem::Row(container) => {
            let items = resolve_children(
                &container.items,
                Place::ContainerChild,
                depth,
                fc,
                ctx,
                counter,
            );
            Item::Container(Box::new(resolve_container(
                container,
                Axis::Row,
                common,
                items,
                ctx,
                offset,
            )))
        }
        RawItem::Column(container) => {
            let items = resolve_children(
                &container.items,
                Place::ContainerChild,
                depth,
                fc,
                ctx,
                counter,
            );
            Item::Container(Box::new(resolve_container(
                container,
                Axis::Column,
                common,
                items,
                ctx,
                offset,
            )))
        }
        RawItem::Grid(grid) => {
            let items =
                resolve_children(&grid.items, Place::ContainerChild, depth, fc, ctx, counter);
            Item::Container(Box::new(resolve_grid(grid, common, items, ctx, offset)))
        }
        RawItem::Connector(connector) => resolve_connector(connector, common, ctx, offset),
    }
}

/// The children of the item that holds them: a group's children keep their
/// own position relative to the group; a container's children are placed by
/// it. The walk goes one item deeper.
fn resolve_children(
    items: &[RawItem],
    place: Place,
    depth: usize,
    fc: &mut FrameCtx,
    ctx: &mut Ctx<'_>,
    counter: &mut usize,
) -> Vec<Item> {
    items
        .iter()
        .map(|child| resolve_item(child, place, depth + 1, fc, ctx, counter))
        .collect()
}

/// The spacing fields both container kinds write: the sizes, the gap, the
/// padding and the radius, read through one set of rules.
struct RawSpacing {
    w: Option<RawValue>,
    h: Option<RawValue>,
    gap: Option<f64>,
    padding: Option<Padding>,
    radius: Option<RawValue>,
}

/// The geometry rules every container's sizes hold: finite and zero or
/// more, for `w`, `h`, `gap`, `padding` and `radius` alike. Collects the
/// fields both container kinds share, ready for the `Container`.
fn container_sizes(
    axis: Axis,
    common: &Common,
    spacing: RawSpacing,
    ctx: &mut Ctx<'_>,
    offset: usize,
) -> (Option<f64>, Option<f64>, f64, Padding, Option<f64>) {
    let RawSpacing {
        w,
        h,
        gap,
        padding,
        radius,
    } = spacing;
    let w = w
        .map(|value| size_value(value, "w", common, axis.name(), ctx, offset))
        .unwrap_or(None);
    let h = h
        .map(|value| size_value(value, "h", common, axis.name(), ctx, offset))
        .unwrap_or(None);
    let gap = gap.unwrap_or(0.0);
    if !gap.is_finite() || gap < 0.0 {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            format!("the {} `{}` has a gap of {gap}", axis.name(), common.label),
            "gap is a number of pixels, zero or more",
        );
    }
    let padding = padding.unwrap_or_default();
    for (name, side) in [
        ("top", padding.top()),
        ("right", padding.right()),
        ("bottom", padding.bottom()),
        ("left", padding.left()),
    ] {
        if !side.is_finite() || side < 0.0 {
            ctx.push(
                offset,
                "INPUT_ITEM_GEOMETRY",
                format!(
                    "the {} `{}` pads {name} by {side}",
                    axis.name(),
                    common.label
                ),
                "padding is a number of pixels, zero or more",
            );
        }
    }
    let radius = radius
        .map(|value| size_value(value, "radius", common, axis.name(), ctx, offset))
        .unwrap_or(None);
    (
        w.filter(|value| value.is_finite() && *value >= 0.0),
        h.filter(|value| value.is_finite() && *value >= 0.0),
        if gap.is_finite() && gap >= 0.0 {
            gap
        } else {
            0.0
        },
        padding,
        radius,
    )
}

/// Resolves a `row` or `column`: its own geometry, then the children the
/// walk has already resolved as container children. `distribute =
/// "evenly"` needs the main-axis size to spread within.
fn resolve_container(
    container: &crate::raw::RawContainer,
    axis: Axis,
    common: Common,
    items: Vec<Item>,
    ctx: &mut Ctx<'_>,
    offset: usize,
) -> Container {
    let (w, h, gap, padding, radius) = container_sizes(
        axis,
        &common,
        RawSpacing {
            w: container.w,
            h: container.h,
            gap: container.gap,
            padding: container.padding,
            radius: container.radius,
        },
        ctx,
        offset,
    );
    let distribute = container.distribute.is_some();
    if distribute {
        let sized = match axis {
            Axis::Row => w.is_some(),
            Axis::Column => h.is_some(),
            Axis::Grid => true,
        };
        if !sized {
            let (need, axis_word) = match axis {
                Axis::Row => ("w", "row"),
                _ => ("h", "column"),
            };
            ctx.push(
                offset,
                "INPUT_LAYOUT",
                format!(
                    "the {axis_word} `{}` distributes evenly but names no {need}",
                    common.label
                ),
                "give the container a size to distribute within: a w for a row, an h for a column",
            );
        }
    }
    Container {
        common,
        axis,
        w,
        h,
        columns: None,
        gap,
        padding,
        align: match container.align.unwrap_or_default() {
            crate::raw::CrossAlign::Start => CrossAlign::Start,
            crate::raw::CrossAlign::Center => CrossAlign::Center,
            crate::raw::CrossAlign::End => CrossAlign::End,
        },
        distribute,
        row_h: None,
        fill: container
            .fill
            .as_ref()
            .map(|fill| resolve_fill(fill, ctx, offset)),
        radius,
        anchor: container.anchor.unwrap_or_default(),
        items,
    }
}

/// Resolves a `grid`: its own geometry, the children the walk has already
/// resolved as container children, and the grid's own shape rules —
/// `columns` at least one, `row_h` zero or more.
fn resolve_grid(
    grid: &crate::raw::RawGrid,
    common: Common,
    items: Vec<Item>,
    ctx: &mut Ctx<'_>,
    offset: usize,
) -> Container {
    let axis = Axis::Grid;
    let (w, h, gap, padding, radius) = container_sizes(
        axis,
        &common,
        RawSpacing {
            w: grid.w,
            h: grid.h,
            gap: grid.gap,
            padding: grid.padding,
            radius: grid.radius,
        },
        ctx,
        offset,
    );
    if grid.columns == 0 {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            format!("the grid `{}` has columns of 0", common.label),
            "columns is a count of at least one",
        );
    }
    let row_h = grid.row_h;
    if let Some(row_h) = row_h
        && (!row_h.is_finite() || row_h < 0.0)
    {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            format!("the grid `{}` has a row_h of {row_h}", common.label),
            "row_h is a number of pixels, zero or more",
        );
    }
    Container {
        common,
        axis,
        w,
        h,
        columns: Some(grid.columns),
        gap,
        padding,
        align: match grid.align.unwrap_or_default() {
            crate::raw::CrossAlign::Start => CrossAlign::Start,
            crate::raw::CrossAlign::Center => CrossAlign::Center,
            crate::raw::CrossAlign::End => CrossAlign::End,
        },
        distribute: false,
        row_h: row_h.filter(|value| value.is_finite() && *value >= 0.0),
        fill: grid
            .fill
            .as_ref()
            .map(|fill| resolve_fill(fill, ctx, offset)),
        radius,
        anchor: grid.anchor.unwrap_or_default(),
        items,
    }
}

/// Resolves a connector: its two forms are checked here, and the bound
/// form's ids are checked against the frame's ids once the whole frame has
/// been walked.
fn resolve_connector(
    connector: &crate::raw::RawConnector,
    common: Common,
    ctx: &mut Ctx<'_>,
    offset: usize,
) -> Item {
    let raw_points = [
        ("x1", connector.x1, ctx.output_width),
        ("y1", connector.y1, ctx.output_height),
        ("x2", connector.x2, ctx.output_width),
        ("y2", connector.y2, ctx.output_height),
    ];
    let given = raw_points
        .iter()
        .filter(|(_, point, _)| point.is_some())
        .count();
    let shape = match (&connector.from, &connector.to) {
        (Some(from), Some(to)) => {
            if given > 0 {
                ctx.push(
                    offset,
                    "INPUT_ITEM_GEOMETRY",
                    format!(
                        "the connector `{}` has both endpoints and from/to",
                        common.label
                    ),
                    "a connector is free or bound, not both: give x1, y1, x2 and y2, or from and to",
                );
            }
            ConnectorShape::Bound {
                from: from.clone(),
                to: to.clone(),
            }
        }
        (Some(_), None) | (None, Some(_)) => {
            ctx.push(
                offset,
                "INPUT_ITEM_GEOMETRY",
                format!(
                    "the connector `{}` names only one of from and to",
                    common.label
                ),
                "a bound connector names both from and to",
            );
            ConnectorShape::Free([(0.0, false); 4])
        }
        (None, None) if given == 4 => {
            ConnectorShape::Free(raw_points.map(|(name, point, whole)| {
                let Some(value) = point else {
                    return (0.0, false);
                };
                let _ = name;
                let resolved = value.resolve(whole);
                if !resolved.is_finite() {
                    ctx.push(
                        offset,
                        "INPUT_ITEM_GEOMETRY",
                        format!(
                            "the connector `{}` has an endpoint that is not a finite number",
                            common.label
                        ),
                        "use a finite number of pixels or a finite percent",
                    );
                    return (0.0, false);
                }
                (resolved, matches!(value, RawValue::Percent(_)))
            }))
        }
        (None, None) => {
            ctx.push(
                offset,
                "INPUT_ITEM_GEOMETRY",
                format!(
                    "the connector `{}` has neither endpoints nor from/to",
                    common.label
                ),
                "give a free connector x1, y1, x2 and y2, or a bound connector from and to",
            );
            ConnectorShape::Free([(0.0, false); 4])
        }
    };
    let gap = connector.gap.unwrap_or(0.0);
    if !gap.is_finite() || gap < 0.0 {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            format!("the connector `{}` keeps a gap of {gap}", common.label),
            "gap is a number of pixels, zero or more",
        );
    }
    let stroke = resolve_stroke(&connector.stroke, ctx, offset);
    if !stroke.width.is_finite() || stroke.width < 0.0 {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            format!(
                "the connector `{}` has a stroke width of {}",
                common.label, stroke.width
            ),
            "stroke width is a number of pixels, zero or more",
        );
    }
    Item::Connector(Box::new(Connector {
        common,
        shape,
        gap: if gap.is_finite() && gap >= 0.0 {
            gap
        } else {
            0.0
        },
        route: match connector.route.unwrap_or_default() {
            crate::raw::Route::Straight => Route::Straight,
            crate::raw::Route::Elbow => Route::Elbow,
        },
        arrow: match connector.arrow.unwrap_or_default() {
            crate::raw::Arrow::None => Arrow::None,
            crate::raw::Arrow::End => Arrow::End,
            crate::raw::Arrow::Start => Arrow::Start,
            crate::raw::Arrow::Both => Arrow::Both,
        },
        stroke: Stroke {
            color: stroke.color,
            width: if stroke.width.is_finite() && stroke.width >= 0.0 {
                stroke.width
            } else {
                0.0
            },
        },
    }))
}

/// Checks every bound connector's `from` and `to` against the ids the
/// frame's items carry, once the whole frame has been walked.
fn resolve_connector_bounds(items: &mut [Item], fc: &FrameCtx, ctx: &mut Ctx<'_>) {
    for item in items {
        if let Item::Connector(connector) = item
            && let ConnectorShape::Bound { from, to } = &connector.shape
        {
            for (end, target) in [("from", from), ("to", to)] {
                if !fc.ids.contains_key(target) {
                    let known: Vec<&str> = fc.ids.keys().map(String::as_str).collect();
                    ctx.push(
                        fc.offset,
                        "INPUT_REF_UNKNOWN",
                        format!(
                            "the connector `{}` names {end} \"{target}\", which is no id of its frame",
                            connector.common.label
                        ),
                        format!(
                            "name an id the frame's items carry; the known ids: {}",
                            if known.is_empty() {
                                "none".to_owned()
                            } else {
                                known
                                    .iter()
                                    .map(|id| format!("`{id}`"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            }
                        ),
                    );
                }
            }
        }
        match item {
            Item::Group(group) => resolve_connector_bounds(&mut group.items, fc, ctx),
            Item::Container(container) => resolve_connector_bounds(&mut container.items, fc, ctx),
            _ => {}
        }
    }
}

/// The byte offset of the start of the `occurrence`-th line (from zero)
/// that holds `marker`, searched within `range`.
fn nth_line_offset_in(
    text: &str,
    range: std::ops::Range<usize>,
    marker: &str,
    occurrence: usize,
) -> Option<usize> {
    let mut seen = 0;
    let mut offset = range.start;
    for line in text[range.start..range.end].split_inclusive('\n') {
        if line.contains(marker) {
            if seen == occurrence {
                return Some(offset);
            }
            seen += 1;
        }
        offset += line.len();
    }
    None
}

/// The text range of the `k`-th frame: from its `[[frames]]` line to the
/// next one, or the end of the file.
fn frame_range(text: &str, k: usize) -> (usize, usize) {
    let start = nth_line_offset_in(text, 0..text.len(), "[[frames]]", k).unwrap_or(0);
    let end = nth_line_offset_in(text, start..text.len(), "[[frames]]", 1).unwrap_or(text.len());
    (start, end)
}

fn raw_type_name(item: &RawItem) -> &'static str {
    match item {
        RawItem::Rect(_) => "rect",
        RawItem::Text(_) => "text",
        RawItem::Image(_) => "image",
        RawItem::Group(_) => "group",
        RawItem::Row(_) => "row",
        RawItem::Column(_) => "column",
        RawItem::Grid(_) => "grid",
        RawItem::Connector(_) => "connector",
    }
}

fn raw_id(item: &RawItem) -> Option<&String> {
    match item {
        RawItem::Rect(rect) => rect.id.as_ref(),
        RawItem::Text(text) => text.id.as_ref(),
        RawItem::Image(image) => image.id.as_ref(),
        RawItem::Group(group) => group.id.as_ref(),
        RawItem::Row(container) | RawItem::Column(container) => container.id.as_ref(),
        RawItem::Grid(grid) => grid.id.as_ref(),
        RawItem::Connector(connector) => connector.id.as_ref(),
    }
}

fn raw_position(item: &RawItem) -> (Option<RawValue>, Option<RawValue>) {
    match item {
        RawItem::Rect(rect) => (rect.x, rect.y),
        RawItem::Text(text) => (text.x, text.y),
        RawItem::Image(image) => (image.x, image.y),
        RawItem::Group(group) => (group.x, group.y),
        RawItem::Row(container) | RawItem::Column(container) => (container.x, container.y),
        RawItem::Grid(grid) => (grid.x, grid.y),
        RawItem::Connector(_) => (None, None),
    }
}

fn raw_opacity(item: &RawItem) -> Option<f64> {
    match item {
        RawItem::Rect(rect) => rect.opacity,
        RawItem::Text(text) => text.opacity,
        RawItem::Image(image) => image.opacity,
        RawItem::Group(_) => None,
        RawItem::Row(container) | RawItem::Column(container) => container.opacity,
        RawItem::Grid(grid) => grid.opacity,
        RawItem::Connector(connector) => connector.opacity,
    }
}

fn raw_allow(item: &RawItem) -> Option<&Vec<String>> {
    match item {
        RawItem::Rect(rect) => rect.allow.as_ref(),
        RawItem::Text(text) => text.allow.as_ref(),
        RawItem::Image(image) => image.allow.as_ref(),
        RawItem::Group(group) => group.allow.as_ref(),
        RawItem::Row(container) | RawItem::Column(container) => container.allow.as_ref(),
        RawItem::Grid(grid) => grid.allow.as_ref(),
        RawItem::Connector(connector) => connector.allow.as_ref(),
    }
}

fn raw_reason(item: &RawItem) -> Option<&String> {
    match item {
        RawItem::Rect(rect) => rect.reason.as_ref(),
        RawItem::Text(text) => text.reason.as_ref(),
        RawItem::Image(image) => image.reason.as_ref(),
        RawItem::Group(group) => group.reason.as_ref(),
        RawItem::Row(container) | RawItem::Column(container) => container.reason.as_ref(),
        RawItem::Grid(grid) => grid.reason.as_ref(),
        RawItem::Connector(connector) => connector.reason.as_ref(),
    }
}

/// The rule ids of `rules_version 1`, in the order the design lists them.
pub const RULE_IDS: [&str; 9] = [
    "overlap",
    "canvas_overflow",
    "text_overflow",
    "missing_glyph",
    "connector_crosses",
    "contrast",
    "spacing",
    "off_grid",
    "radius",
];

/// Checks the item's `allow` list and its `reason`: the ids must name rules
/// of `rules_version 1`, and a non-empty `allow` needs its sentence.
fn resolve_allow(
    item: &RawItem,
    ctx: &mut Ctx<'_>,
    offset: usize,
    label: &str,
    type_name: &str,
) -> (Vec<String>, Option<String>) {
    let allow = raw_allow(item).cloned().unwrap_or_default();
    let reason = raw_reason(item).cloned();
    for rule in &allow {
        if !RULE_IDS.contains(&rule.as_str()) {
            ctx.push(
                offset,
                "INPUT_ALLOW",
                format!("allow names \"{rule}\", which is no rule of rules_version 1"),
                format!("the rule ids: {}", RULE_IDS.join(", ")),
            );
        }
    }
    if !allow.is_empty()
        && reason
            .as_ref()
            .is_none_or(|reason| reason.trim().is_empty())
    {
        ctx.push(
            offset,
            "INPUT_ALLOW",
            format!("the {type_name} `{label}` allows rules without a reason"),
            "write one sentence saying why: reason = \"…\"",
        );
    }
    (allow, reason)
}

/// Resolves x and y: percent against the output size, pixels as they are,
/// with the written forms kept for the `off_grid` rule.
fn resolve_position(
    x: RawValue,
    y: RawValue,
    ctx: &mut Ctx<'_>,
    offset: usize,
) -> (Option<f64>, Option<f64>, bool, bool) {
    let x_value = x.resolve(ctx.output_width);
    let y_value = y.resolve(ctx.output_height);
    if !x_value.is_finite() || !y_value.is_finite() {
        // Reachable only through a non-finite percent, which a percent
        // string such as "inf%" produces.
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            "an item's position is not a finite number",
            "use a finite number of pixels or a finite percent",
        );
        return (
            x_value.is_finite().then_some(x_value),
            y_value.is_finite().then_some(y_value),
            matches!(x, RawValue::Percent(_)),
            matches!(y, RawValue::Percent(_)),
        );
    }
    (
        Some(x_value),
        Some(y_value),
        matches!(x, RawValue::Percent(_)),
        matches!(y, RawValue::Percent(_)),
    )
}

/// Resolves one size in pixels or percents, checking the rules every size
/// holds: finite, and zero or more.
fn size_value(
    value: RawValue,
    name: &str,
    common: &Common,
    type_name: &str,
    ctx: &mut Ctx<'_>,
    offset: usize,
) -> Option<f64> {
    let resolved = value.resolve(ctx.output_width);
    if !resolved.is_finite() {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            format!(
                "the {type_name} `{}` has a {name} that is not a finite number",
                common.label
            ),
            "use a finite number",
        );
        return None;
    }
    if resolved < 0.0 {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            format!(
                "the {type_name} `{}` has a {name} of {resolved}, but sizes are zero or more",
                common.label
            ),
            "use zero or more pixels, or a percent of the output size",
        );
        return None;
    }
    Some(resolved)
}

/// Two required sizes, as a rectangle's `w` and `h`.
fn size_pair(
    w: RawValue,
    h: RawValue,
    type_name: &str,
    common: &Common,
    ctx: &mut Ctx<'_>,
    offset: usize,
) -> (f64, f64) {
    let w = size_value(w, "w", common, type_name, ctx, offset).unwrap_or(0.0);
    let h = size_value(h, "h", common, type_name, ctx, offset).unwrap_or(0.0);
    (w, h)
}

/// Substitutes `${name}` with the entry of `[vars]`. An unknown name is one
/// error per occurrence, at the line of the item that carries the string.
fn substitute(text: &str, ctx: &mut Ctx<'_>, offset: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match ctx.vars.get(name) {
                    Some(value) => out.push_str(value),
                    None => {
                        ctx.push(
                            offset,
                            "INPUT_VAR_UNKNOWN",
                            format!("${{{name}}} names no entry of [vars]"),
                            format!(
                                "define the variable under [vars]; the known names: {}",
                                known_names(ctx.vars.keys())
                            ),
                        );
                        out.push_str("${");
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                // An unclosed `${` is text as written, not an error.
                out.push_str("${");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The known names of a table, for the hints, in file order.
fn known_names<'a>(names: impl Iterator<Item = &'a String>) -> String {
    let names: Vec<&str> = names.map(String::as_str).collect();
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

/// Resolves one color: a hex form, channel numbers, or a palette name.
fn resolve_color(color: &RawColor, ctx: &mut Ctx<'_>, offset: usize) -> Color {
    const HINT: &str = "a color is #rgb, #rrggbb, #rrggbbaa, [r, g, b], [r, g, b, a], or a name defined under [palette]";
    match color {
        RawColor::Hex(text) => {
            if let Some(color) = Color::hex(text) {
                color
            } else if let Some(entry) = ctx.palette.get(text) {
                resolve_color(entry, ctx, offset)
            } else {
                ctx.push(
                    offset,
                    "INPUT_COLOR",
                    format!("color \"{text}\" is neither a hex color nor a name under [palette]"),
                    HINT,
                );
                Color::opaque(0, 0, 0)
            }
        }
        RawColor::Channels(values) => match Color::channels(values) {
            Some(color) => color,
            None => {
                ctx.push(
                    offset,
                    "INPUT_COLOR",
                    "a color's channels are three numbers, or four with the alpha last",
                    HINT,
                );
                Color::opaque(0, 0, 0)
            }
        },
    }
}

/// Resolves one fill: a color or a gradient over known colors.
fn resolve_fill(fill: &RawFill, ctx: &mut Ctx<'_>, offset: usize) -> Fill {
    match fill {
        RawFill::Color(color) => Fill::Solid(resolve_color(color, ctx, offset)),
        RawFill::Gradient(gradient) => {
            let colors: Vec<Color> = gradient
                .colors
                .iter()
                .map(|color| resolve_color(color, ctx, offset))
                .collect();
            match Gradient::new(
                colors,
                gradient.direction.unwrap_or(crate::color::Direction::Down),
            ) {
                Some(gradient) => Fill::Gradient(gradient),
                None => {
                    ctx.push(
                        offset,
                        "INPUT_COLOR",
                        "a gradient needs at least two colors",
                        "list two or more colors under colors",
                    );
                    Fill::Solid(Color::opaque(0, 0, 0))
                }
            }
        }
    }
}

fn resolve_stroke(stroke: &RawStroke, ctx: &mut Ctx<'_>, offset: usize) -> Stroke {
    Stroke {
        color: resolve_color(&stroke.color, ctx, offset),
        width: stroke.width,
    }
}

/// Resolves what is behind a frame's items.
fn resolve_background(background: &RawBackground, ctx: &mut Ctx<'_>, offset: usize) -> Background {
    match background {
        RawBackground::Fill(fill) => Background::Fill(resolve_fill(fill, ctx, offset)),
        RawBackground::Image(image) => Background::Image {
            path: substitute(&image.image, ctx, offset),
            fit: image.fit.unwrap_or(Fit::Cover),
        },
    }
}
