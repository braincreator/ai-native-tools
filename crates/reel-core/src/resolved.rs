//! The timeline after substitution and lookup, ready to validate.
//!
//! [`resolve`] applies the rules that need the tables the file defines: a
//! scene's place in the running order, variables, palette names, fonts,
//! keyframe times and named animations. It collects every problem it finds
//! into one [`ErrorList`]; the raw model carries no spans, so the errors are
//! located by searching the timeline text for the scene's `id` line or the
//! item's `type` line.

use std::collections::BTreeMap;

use agent_contract::{ContractError, ErrorList};
use serde::Deserialize;

use crate::color::{Color, Direction, Gradient};
use crate::ease::Ease;
use crate::error::at;
use crate::raw::{
    Align, CrossAlign, Fit, Output, Padding, RawAnimation, RawBackground, RawBackgroundImage,
    RawChart, RawColor, RawContainer, RawFill, RawImage, RawItem, RawKey, RawRect, RawStroke,
    RawTerminal, RawText, RawTimeline,
};
use crate::track::{Key, Track, Unit};
use crate::value::{Anchor, RawValue};

/// The whole timeline after substitution and lookup: every color is known,
/// every font is named in `[fonts]`, and every animatable property is a
/// track.
#[derive(Debug, Clone)]
pub struct Timeline {
    pub output: Output,
    pub scenes: Vec<Scene>,
}

impl Timeline {
    /// The length of the video: the end of the last scene.
    pub fn duration(&self) -> f64 {
        self.scenes
            .last()
            .map_or(0.0, |scene| scene.start + scene.duration)
    }
}

/// One scene with its resolved background and items.
#[derive(Debug, Clone)]
pub struct Scene {
    pub id: String,
    pub start: f64,
    pub duration: f64,
    pub background: Option<Background>,
    pub items: Vec<Item>,
}

/// What is behind a scene's items: a fill, or an image that covers the
/// frame.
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

/// One drawable item.
#[derive(Debug, Clone)]
pub enum Item {
    Rect(Box<Rect>),
    Text(Box<Text>),
    Image(Box<Image>),
    Terminal(Box<Terminal>),
    Chart(Box<Chart>),
    Container(Box<Container>),
}

/// The line a container lays its children along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Left to right.
    Row,
    /// Top to bottom.
    Column,
}

impl Axis {
    /// The name the file writes in the item's `type` key.
    pub fn name(self) -> &'static str {
        match self {
            Axis::Row => "row",
            Axis::Column => "column",
        }
    }
}

/// The motion an item can play: position, opacity, scale and rotation, and
/// the point of the item that the position places.
#[derive(Debug, Clone)]
pub struct Motion {
    pub x: Track,
    pub y: Track,
    pub opacity: Track,
    pub scale: Track,
    pub rotation: Track,
    pub anchor: Anchor,
}

/// A rectangle with its geometry, fill and stroke.
#[derive(Debug, Clone)]
pub struct Rect {
    pub motion: Motion,
    pub w: Track,
    pub h: Track,
    pub radius: Track,
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
}

/// The outline of a rectangle.
#[derive(Debug, Clone)]
pub struct Stroke {
    pub color: Color,
    pub width: f64,
}

/// A piece of text with its font names, size and color.
#[derive(Debug, Clone)]
pub struct Text {
    pub motion: Motion,
    pub text: String,
    pub font: String,
    pub fallback: Vec<String>,
    pub size: f64,
    pub line_height: f64,
    pub color: Color,
    pub align: Align,
    pub wrap_width: Option<f64>,
    pub max_lines: Option<u32>,
}

/// An image layer: the path it loads from, its optional sizes and its fit.
/// The size left unset follows from the image's pixel aspect at plan time.
#[derive(Debug, Clone)]
pub struct Image {
    pub motion: Motion,
    pub w: Option<Track>,
    pub h: Option<Track>,
    pub fit: Fit,
    pub path: String,
}

/// A `row` or `column` container: it places its children in a line with a
/// gap and padding (design 12.3). The children carry no position of their
/// own; the container's own `scale` applies to its background only, never
/// to the children.
#[derive(Debug, Clone)]
pub struct Container {
    pub motion: Motion,
    /// The size the file gives; without it the container is as wide or as
    /// tall as its content.
    pub w: Option<Track>,
    pub h: Option<Track>,
    pub gap: f64,
    pub padding: Padding,
    pub align: CrossAlign,
    pub fill: Option<Fill>,
    pub radius: Track,
    pub items: Vec<Item>,
    pub axis: Axis,
}

/// A terminal window: the source it plays (the file the binary reads), the
/// window's look, and the session time the scene starts at. The content is
/// not here — the planner asks the sources for the session by name.
#[derive(Debug, Clone)]
pub struct Terminal {
    pub motion: Motion,
    pub source: String,
    pub title: Option<String>,
    pub prompt: String,
    pub font: String,
    pub fallback: Vec<String>,
    pub size: f64,
    pub line_height: f64,
    pub cursor_blink: f64,
    pub background: Option<Color>,
    pub foreground: Option<Color>,
    pub chrome: Option<Color>,
    pub radius: Track,
    pub start: f64,
    pub w: Track,
    pub h: Track,
}

/// A chart: the spec file it draws from (the file the binary reads), the
/// text it labels with, and the reveal track that animates it in. The data
/// is not here — the planner asks the sources for the spec by name.
#[derive(Debug, Clone)]
pub struct Chart {
    pub motion: Motion,
    pub source: String,
    pub font: String,
    pub fallback: Vec<String>,
    pub size: f64,
    pub color: Option<Color>,
    pub grid: Option<Color>,
    /// The reveal fraction over time: 0 hides the chart, 1 shows the data
    /// whole. The one property only a chart animates.
    pub reveal: Track,
    pub w: Track,
    pub h: Track,
}

/// Substitutes variables, looks up palette names and fonts, and turns the
/// keyframes into tracks. `text` is the timeline the raw model was parsed
/// from; resolve raises errors without spans, so their positions are found
/// in it.
pub fn resolve(raw: &RawTimeline, text: &str) -> Result<Timeline, ErrorList> {
    let mut errors = ErrorList::default();
    let mut scenes = Vec::with_capacity(raw.scenes.len());
    // How often each scene id has appeared, so a repeated id is reported at
    // the line of the repetition.
    let mut id_seen: BTreeMap<&str, usize> = BTreeMap::new();
    let mut previous_end = 0.0;
    for (index, scene) in raw.scenes.iter().enumerate() {
        let id = scene.id.as_str();
        let duration = scene.duration;
        if !duration.is_finite() || duration <= 0.0 {
            errors.push(at_offset(
                text,
                scene_offset(text, id, 0),
                "INPUT_SCENE_TIME",
                format!("scene \"{id}\" has a duration of {duration}"),
                "duration must be a number of seconds greater than zero",
            ));
        }
        let start = match scene.start {
            Some(given) => {
                if (given - previous_end).abs() > 1e-9 {
                    let message = if index == 0 {
                        format!(
                            "scene \"{id}\" starts at {given} but the first scene must start at 0"
                        )
                    } else {
                        format!(
                            "scene \"{id}\" starts at {given} but the previous scene ends at {previous_end}"
                        )
                    };
                    errors.push(at_offset(
                        text,
                        scene_offset(text, id, 0),
                        "INPUT_SCENE_TIME",
                        message,
                        "remove start to place the scene right after the previous one, or make it match",
                    ));
                }
                given
            }
            None => previous_end,
        };
        let seen = id_seen.entry(id).or_insert(0);
        if *seen > 0 {
            errors.push(at_offset(
                text,
                scene_offset(text, id, *seen),
                "INPUT_DUPLICATE_ID",
                format!("scene id \"{id}\" is used more than once"),
                "give every scene its own id; the id is the key of the render cache",
            ));
        }
        *seen += 1;

        let mut ctx = Ctx {
            text,
            scene_id: id,
            duration,
            output_width: f64::from(raw.output.width),
            vars: &raw.vars,
            palette: &raw.palette,
            fonts: &raw.fonts,
            animations: &raw.animations,
            errors: &mut errors,
            seen: BTreeMap::new(),
        };
        let background = scene.background.as_ref().map(|background| {
            let offset = scene_offset(text, id, 0);
            resolve_background(background, &mut ctx, offset)
        });
        // The items resolve in file order, children included, so the
        // occurrence counters behind the `type`-line search stay in step
        // with the text no matter how deep the containers nest.
        let mut items = Vec::with_capacity(scene.items.len());
        for item in &scene.items {
            items.push(resolve_item(item, &mut ctx, Place::Rooted, 0));
        }

        // A scene with a broken duration still takes its place in the
        // running order, so the next scene's start is checked against it.
        previous_end = start + duration;
        scenes.push(Scene {
            id: id.to_owned(),
            start,
            duration,
            background,
            items,
        });
    }
    if errors.0.is_empty() {
        Ok(Timeline {
            output: raw.output.clone(),
            scenes,
        })
    } else {
        Err(errors)
    }
}

/// An error reported at the start of a found line: column 1.
fn at_offset(
    text: &str,
    offset: usize,
    code: &str,
    message: impl Into<String>,
    hint: impl Into<String>,
) -> ContractError {
    at(text, Some(offset..offset), code, message, hint)
}

/// The byte offset of the start of the `occurrence`-th line that contains
/// `marker`, counted from the first; `None` when there are fewer.
fn nth_line_offset(text: &str, marker: &str, occurrence: usize) -> Option<usize> {
    let mut seen = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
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

/// The line the scene's `id = "<id>"` starts on, as a byte offset. Resolve
/// errors have no span, so the scene's id line is where they are reported;
/// a repeated id reports at its own occurrence. When the text holds no such
/// line the search falls back to offset 0, the first line.
fn scene_offset(text: &str, id: &str, occurrence: usize) -> usize {
    nth_line_offset(text, &format!("id = \"{id}\""), occurrence).unwrap_or(0)
}

/// The line an item's `type = "<name>"` starts on, as a byte offset: the
/// `occurrence`-th of its type after the scene's id line and before the
/// next `[[scenes]]` table. This is a search over plain text, so a comment
/// that repeats the marker can point the error at the wrong line; when the
/// item cannot be found the scene's id line is used instead.
fn item_offset(text: &str, scene_id: &str, type_name: &str, occurrence: usize) -> usize {
    let id_marker = format!("id = \"{scene_id}\"");
    let type_marker = format!("type = \"{type_name}\"");
    let mut in_scene = false;
    let mut seen = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if in_scene {
            if line.trim_start().starts_with("[[scenes]]") {
                break;
            }
            if line.contains(&type_marker) {
                if seen == occurrence {
                    return offset;
                }
                seen += 1;
            }
        } else if line.contains(&id_marker) {
            in_scene = true;
        }
        offset += line.len();
    }
    scene_offset(text, scene_id, 0)
}

/// The tables an item resolves against, the scene it belongs to, and where
/// its errors are collected.
struct Ctx<'a> {
    text: &'a str,
    scene_id: &'a str,
    duration: f64,
    output_width: f64,
    vars: &'a BTreeMap<String, String>,
    palette: &'a BTreeMap<String, RawColor>,
    fonts: &'a BTreeMap<String, String>,
    animations: &'a BTreeMap<String, RawAnimation>,
    errors: &'a mut ErrorList,
    /// How often each item type has appeared in this scene, so an item's
    /// errors are reported at its own `type` line. Children count too: the
    /// resolve walk visits items in file order.
    seen: BTreeMap<String, usize>,
}

impl Ctx<'_> {
    fn push(
        &mut self,
        offset: usize,
        code: &str,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) {
        self.errors
            .push(at_offset(self.text, offset, code, message, hint));
    }

    /// The byte offset of the next item of `type_name` in the scene: the
    /// `occurrence`-th line holding its `type = "…"` marker.
    fn next_item_offset(&mut self, type_name: &str) -> usize {
        let seen = self.seen.entry(type_name.to_owned()).or_insert(0);
        let occurrence = *seen;
        *seen += 1;
        item_offset(self.text, self.scene_id, type_name, occurrence)
    }
}

/// Where an item sits: rooted in the scene, or a child of a container,
/// which the container places and which may carry no position of its own.
#[derive(Clone, Copy)]
enum Place {
    Rooted,
    Child { axis: Axis, index: usize },
}

/// The largest container nesting the file may write: the outermost
/// container is at level 1.
const MAX_CONTAINER_DEPTH: usize = 8;

/// The hint for a child that carries its own position.
const CHILD_POSITION_HINT: &str = "remove the position from the child; the container places it";

/// Resolves one item and, when it is a container, its children in file
/// order. `level` is the container nesting the item lives in: 0 for the
/// scene's own items.
fn resolve_item(raw: &RawItem, ctx: &mut Ctx, place: Place, level: usize) -> Item {
    match raw {
        RawItem::Rect(rect) => {
            let offset = ctx.next_item_offset("rect");
            Item::Rect(Box::new(resolve_rect(rect, ctx, offset, place)))
        }
        RawItem::Text(text) => {
            let offset = ctx.next_item_offset("text");
            Item::Text(Box::new(resolve_text_item(text, ctx, offset, place)))
        }
        RawItem::Image(image) => {
            let offset = ctx.next_item_offset("image");
            Item::Image(Box::new(resolve_image(image, ctx, offset, place)))
        }
        RawItem::Terminal(terminal) => {
            let offset = ctx.next_item_offset("terminal");
            Item::Terminal(Box::new(resolve_terminal(terminal, ctx, offset, place)))
        }
        RawItem::Chart(chart) => {
            let offset = ctx.next_item_offset("chart");
            Item::Chart(Box::new(resolve_chart(chart, ctx, offset, place)))
        }
        RawItem::Row(container) => {
            let offset = ctx.next_item_offset("row");
            Item::Container(Box::new(resolve_container(
                container,
                ctx,
                offset,
                place,
                Axis::Row,
                level + 1,
            )))
        }
        RawItem::Column(container) => {
            let offset = ctx.next_item_offset("column");
            Item::Container(Box::new(resolve_container(
                container,
                ctx,
                offset,
                place,
                Axis::Column,
                level + 1,
            )))
        }
    }
}

/// The position tracks of an item at its place: a rooted item must carry x
/// and y (`INPUT_TYPE` when it carries neither); a child may carry neither,
/// and one that does is `INPUT_LAYOUT`, named by its index and type. The
/// tracks of a child hold zero: the container places it. The written
/// constants of x and y come from the item's own property list.
fn position_tracks(
    place: Place,
    properties: &[Property],
    entries: &[Entry],
    type_name: &str,
    ctx: &mut Ctx,
    offset: usize,
) -> (Track, Track) {
    let keyed = |name: &str| entries.iter().any(|entry| entry.property == name);
    let given = |name: &str| {
        properties
            .iter()
            .find(|property| property.name == name)
            .and_then(|property| property.constant)
    };
    match place {
        Place::Rooted => {
            for name in ["x", "y"] {
                if given(name).is_none() && !keyed(name) {
                    ctx.push(
                        offset,
                        "INPUT_TYPE",
                        format!("the {type_name} has no {name}, but an item outside a container is placed by x and y"),
                        "add the position, such as x = 0",
                    );
                }
            }
            (
                track_of(properties, entries, "x", ctx, offset),
                track_of(properties, entries, "y", ctx, offset),
            )
        }
        Place::Child { axis, index } => {
            for name in ["x", "y"] {
                if given(name).is_some() || keyed(name) {
                    ctx.push(
                        offset,
                        "INPUT_LAYOUT",
                        format!(
                            "child {index} of the {} ({type_name}) sets {name}, but children of a container have no position of their own",
                            axis.name()
                        ),
                        CHILD_POSITION_HINT,
                    );
                }
            }
            (Track::constant(0.0), Track::constant(0.0))
        }
    }
}

/// A container resolved: its own motion, its layout keys, and its children
/// resolved as children of it. `level` is the container's own nesting, the
/// outermost being 1; deeper than eight is `INPUT_LAYOUT`, and the children
/// resolve anyway, so every other problem is reported too.
fn resolve_container(
    raw: &RawContainer,
    ctx: &mut Ctx,
    offset: usize,
    place: Place,
    axis: Axis,
    level: usize,
) -> Container {
    if level > MAX_CONTAINER_DEPTH {
        ctx.push(
            offset,
            "INPUT_LAYOUT",
            format!(
                "the {} is nested {level} levels deep, but containers nest at most {MAX_CONTAINER_DEPTH} levels",
                axis.name()
            ),
            "flatten the containers, to at most eight levels",
        );
    }
    let properties = container_properties(raw);
    // The given size is a constant: the design's animation list for a
    // container is x, y, opacity, scale and radius, so keying w or h is a
    // keyframe the container cannot set.
    let allowed: Vec<&str> = properties
        .iter()
        .map(|property| property.name)
        .filter(|name| !matches!(*name, "w" | "h"))
        .collect();
    let entries = collect_keys(
        raw.animate.as_deref(),
        &raw.keys,
        &allowed,
        axis.name(),
        ctx,
        offset,
    );
    let (x, y) = position_tracks(place, &properties, &entries, axis.name(), ctx, offset);
    let motion = Motion {
        x,
        y,
        opacity: track_of(&properties, &entries, "opacity", ctx, offset),
        scale: track_of(&properties, &entries, "scale", ctx, offset),
        // A container does not turn: rotation is not one of its properties.
        rotation: Track::constant(0.0),
        anchor: raw.anchor.unwrap_or_default(),
    };
    let mut items = Vec::with_capacity(raw.items.len());
    for (index, child) in raw.items.iter().enumerate() {
        items.push(resolve_item(
            child,
            ctx,
            Place::Child { axis, index },
            level,
        ));
    }
    Container {
        motion,
        w: optional_track(&properties, &entries, "w", raw.w.is_some(), ctx, offset),
        h: optional_track(&properties, &entries, "h", raw.h.is_some(), ctx, offset),
        gap: raw.gap.unwrap_or(0.0),
        padding: raw.padding.unwrap_or_default(),
        align: raw.align.unwrap_or_default(),
        fill: raw
            .fill
            .as_ref()
            .map(|fill| resolve_fill(fill, ctx, offset)),
        radius: track_of(&properties, &entries, "radius", ctx, offset),
        items,
        axis,
    }
}

/// A rectangle with resolved colors and tracks.
fn resolve_rect(raw: &RawRect, ctx: &mut Ctx, offset: usize, place: Place) -> Rect {
    let properties = rect_properties(raw);
    let allowed: Vec<&str> = properties.iter().map(|property| property.name).collect();
    let entries = collect_keys(
        raw.animate.as_deref(),
        &raw.keys,
        &allowed,
        "rect",
        ctx,
        offset,
    );
    let (x, y) = position_tracks(place, &properties, &entries, "rect", ctx, offset);
    let motion = Motion {
        x,
        y,
        opacity: track_of(&properties, &entries, "opacity", ctx, offset),
        scale: track_of(&properties, &entries, "scale", ctx, offset),
        rotation: track_of(&properties, &entries, "rotation", ctx, offset),
        anchor: raw.anchor.unwrap_or_default(),
    };
    Rect {
        motion,
        w: track_of(&properties, &entries, "w", ctx, offset),
        h: track_of(&properties, &entries, "h", ctx, offset),
        radius: track_of(&properties, &entries, "radius", ctx, offset),
        fill: raw
            .fill
            .as_ref()
            .map(|fill| resolve_fill(fill, ctx, offset)),
        stroke: raw
            .stroke
            .as_ref()
            .map(|stroke| resolve_stroke(stroke, ctx, offset)),
    }
}

/// A text with its variables substituted, fonts checked and tracks built.
fn resolve_text_item(raw: &RawText, ctx: &mut Ctx, offset: usize, place: Place) -> Text {
    let properties = text_properties(raw);
    let allowed: Vec<&str> = properties.iter().map(|property| property.name).collect();
    let entries = collect_keys(
        raw.animate.as_deref(),
        &raw.keys,
        &allowed,
        "text",
        ctx,
        offset,
    );
    let (x, y) = position_tracks(place, &properties, &entries, "text", ctx, offset);
    let motion = Motion {
        x,
        y,
        opacity: track_of(&properties, &entries, "opacity", ctx, offset),
        scale: track_of(&properties, &entries, "scale", ctx, offset),
        rotation: track_of(&properties, &entries, "rotation", ctx, offset),
        anchor: raw.anchor.unwrap_or_default(),
    };
    let (text, unknown) = substitute(&raw.text, ctx.vars);
    for name in &unknown {
        ctx.push(
            offset,
            "INPUT_VAR_UNKNOWN",
            format!("unknown variable \"{name}\""),
            vars_hint(ctx.vars),
        );
    }
    if !ctx.fonts.contains_key(raw.font.as_str()) {
        ctx.push(
            offset,
            "INPUT_FONT_UNKNOWN",
            format!("unknown font \"{}\"", raw.font),
            fonts_hint(ctx.fonts),
        );
    }
    let mut fallback = Vec::with_capacity(raw.fallback.len());
    for name in &raw.fallback {
        if ctx.fonts.contains_key(name.as_str()) {
            fallback.push(name.clone());
        } else {
            ctx.push(
                offset,
                "INPUT_FONT_UNKNOWN",
                format!("unknown font \"{name}\""),
                fonts_hint(ctx.fonts),
            );
        }
    }
    if !raw.size.is_finite() {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            "property size is not a finite number",
            FINITE_NUMBER_HINT,
        );
    }
    if raw
        .line_height
        .is_some_and(|line_height| !line_height.is_finite())
    {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            "property line_height is not a finite number",
            FINITE_NUMBER_HINT,
        );
    }
    Text {
        motion,
        text,
        font: raw.font.clone(),
        fallback,
        size: raw.size,
        line_height: raw.line_height.unwrap_or(1.2 * raw.size),
        color: color_of(&raw.color, ctx, offset),
        align: raw.align.unwrap_or_default(),
        // A percent wrap width measures against the output width, the same
        // whole a percent `x` measures against at plan time.
        wrap_width: raw.wrap_width.map(|value| value.resolve(ctx.output_width)),
        max_lines: raw.max_lines,
    }
}

/// A scene background: a fill as any item takes one, or an image the binary
/// loads, filling the frame by its fit — `cover` when the file names none,
/// since a background is expected to fill the frame.
fn resolve_background(raw: &RawBackground, ctx: &mut Ctx, offset: usize) -> Background {
    match raw {
        RawBackground::Fill(fill) => Background::Fill(resolve_fill(fill, ctx, offset)),
        RawBackground::Image(RawBackgroundImage { image, fit }) => {
            let (path, unknown) = substitute(image, ctx.vars);
            for name in &unknown {
                ctx.push(
                    offset,
                    "INPUT_VAR_UNKNOWN",
                    format!("unknown variable \"{name}\""),
                    vars_hint(ctx.vars),
                );
            }
            Background::Image {
                path,
                fit: fit.unwrap_or(Fit::Cover),
            }
        }
    }
}

/// An image with its variables substituted and tracks built. The path is the
/// image's source name: the renderer's cache and the plan both key on it.
fn resolve_image(raw: &RawImage, ctx: &mut Ctx, offset: usize, place: Place) -> Image {
    let properties = image_properties(raw);
    let allowed: Vec<&str> = properties.iter().map(|property| property.name).collect();
    let entries = collect_keys(
        raw.animate.as_deref(),
        &raw.keys,
        &allowed,
        "image",
        ctx,
        offset,
    );
    let (x, y) = position_tracks(place, &properties, &entries, "image", ctx, offset);
    let motion = Motion {
        x,
        y,
        opacity: track_of(&properties, &entries, "opacity", ctx, offset),
        scale: track_of(&properties, &entries, "scale", ctx, offset),
        rotation: track_of(&properties, &entries, "rotation", ctx, offset),
        anchor: raw.anchor.unwrap_or_default(),
    };
    let (path, unknown) = substitute(&raw.path, ctx.vars);
    for name in &unknown {
        ctx.push(
            offset,
            "INPUT_VAR_UNKNOWN",
            format!("unknown variable \"{name}\""),
            vars_hint(ctx.vars),
        );
    }
    Image {
        motion,
        w: optional_track(&properties, &entries, "w", raw.w.is_some(), ctx, offset),
        h: optional_track(&properties, &entries, "h", raw.h.is_some(), ctx, offset),
        fit: raw.fit.unwrap_or(Fit::Stretch),
        path,
    }
}

/// A terminal window with its session named, look resolved and tracks
/// built. The session file itself is read by the binary; the model here
/// carries the name the planner asks the sources for.
fn resolve_terminal(raw: &RawTerminal, ctx: &mut Ctx, offset: usize, place: Place) -> Terminal {
    let properties = terminal_properties(raw);
    let allowed: Vec<&str> = properties.iter().map(|property| property.name).collect();
    let entries = collect_keys(
        raw.animate.as_deref(),
        &raw.keys,
        &allowed,
        "terminal",
        ctx,
        offset,
    );
    let (x, y) = position_tracks(place, &properties, &entries, "terminal", ctx, offset);
    let motion = Motion {
        x,
        y,
        opacity: track_of(&properties, &entries, "opacity", ctx, offset),
        scale: track_of(&properties, &entries, "scale", ctx, offset),
        // A window does not turn: rotation is not one of its properties.
        rotation: Track::constant(0.0),
        anchor: raw.anchor.unwrap_or_default(),
    };
    let (source, unknown) = substitute(&raw.source, ctx.vars);
    for name in &unknown {
        ctx.push(
            offset,
            "INPUT_VAR_UNKNOWN",
            format!("unknown variable \"{name}\""),
            vars_hint(ctx.vars),
        );
    }
    let title = raw.title.as_ref().map(|title| {
        let (title, unknown) = substitute(title, ctx.vars);
        for name in &unknown {
            ctx.push(
                offset,
                "INPUT_VAR_UNKNOWN",
                format!("unknown variable \"{name}\""),
                vars_hint(ctx.vars),
            );
        }
        title
    });
    let (prompt, unknown) = substitute(raw.prompt.as_deref().unwrap_or("$ "), ctx.vars);
    for name in &unknown {
        ctx.push(
            offset,
            "INPUT_VAR_UNKNOWN",
            format!("unknown variable \"{name}\""),
            vars_hint(ctx.vars),
        );
    }
    let mut fallback = Vec::with_capacity(raw.fallback.len());
    for name in &raw.fallback {
        if ctx.fonts.contains_key(name.as_str()) {
            fallback.push(name.clone());
        } else {
            ctx.push(
                offset,
                "INPUT_FONT_UNKNOWN",
                format!("unknown font \"{name}\""),
                fonts_hint(ctx.fonts),
            );
        }
    }
    if !ctx.fonts.contains_key(raw.font.as_str()) {
        ctx.push(
            offset,
            "INPUT_FONT_UNKNOWN",
            format!("unknown font \"{}\"", raw.font),
            fonts_hint(ctx.fonts),
        );
    }
    let size = raw.size.unwrap_or(20.0);
    if !size.is_finite() {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            "property size is not a finite number",
            FINITE_NUMBER_HINT,
        );
    }
    if raw
        .line_height
        .is_some_and(|line_height| !line_height.is_finite())
    {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            "property line_height is not a finite number",
            FINITE_NUMBER_HINT,
        );
    }
    let cursor_blink = raw.cursor_blink.unwrap_or(1.0);
    if !cursor_blink.is_finite() || cursor_blink < 0.0 {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            format!("property cursor_blink is {cursor_blink}, but a blink period is zero or more seconds"),
            "cursor_blink is a number of seconds; 0 holds the cursor always visible",
        );
    }
    let start = raw.start.unwrap_or(0.0);
    if !start.is_finite() || start < 0.0 {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            format!("property start is {start}, but it is a number of seconds from zero"),
            "start is how many seconds into the session the scene begins at",
        );
    }
    Terminal {
        motion,
        source,
        title,
        prompt,
        font: raw.font.clone(),
        fallback,
        size,
        line_height: raw.line_height.unwrap_or(1.35),
        cursor_blink,
        background: raw
            .background
            .as_ref()
            .map(|color| color_of(color, ctx, offset)),
        foreground: raw
            .foreground
            .as_ref()
            .map(|color| color_of(color, ctx, offset)),
        chrome: raw
            .chrome
            .as_ref()
            .map(|color| color_of(color, ctx, offset)),
        radius: track_of(&properties, &entries, "radius", ctx, offset),
        start,
        w: track_of(&properties, &entries, "w", ctx, offset),
        h: track_of(&properties, &entries, "h", ctx, offset),
    }
}

/// A chart with its spec named, text resolved and the reveal track built.
fn resolve_chart(raw: &RawChart, ctx: &mut Ctx, offset: usize, place: Place) -> Chart {
    let properties = chart_properties(raw);
    let allowed: Vec<&str> = properties.iter().map(|property| property.name).collect();
    let entries = collect_keys(
        raw.animate.as_deref(),
        &raw.keys,
        &allowed,
        "chart",
        ctx,
        offset,
    );
    let (x, y) = position_tracks(place, &properties, &entries, "chart", ctx, offset);
    let motion = Motion {
        x,
        y,
        opacity: track_of(&properties, &entries, "opacity", ctx, offset),
        scale: track_of(&properties, &entries, "scale", ctx, offset),
        // A chart does not turn: rotation is not one of its properties.
        rotation: Track::constant(0.0),
        anchor: raw.anchor.unwrap_or_default(),
    };
    let (source, unknown) = substitute(&raw.source, ctx.vars);
    for name in &unknown {
        ctx.push(
            offset,
            "INPUT_VAR_UNKNOWN",
            format!("unknown variable \"{name}\""),
            vars_hint(ctx.vars),
        );
    }
    let mut fallback = Vec::with_capacity(raw.fallback.len());
    for name in &raw.fallback {
        if ctx.fonts.contains_key(name.as_str()) {
            fallback.push(name.clone());
        } else {
            ctx.push(
                offset,
                "INPUT_FONT_UNKNOWN",
                format!("unknown font \"{name}\""),
                fonts_hint(ctx.fonts),
            );
        }
    }
    if !ctx.fonts.contains_key(raw.font.as_str()) {
        ctx.push(
            offset,
            "INPUT_FONT_UNKNOWN",
            format!("unknown font \"{}\"", raw.font),
            fonts_hint(ctx.fonts),
        );
    }
    let size = raw.size.unwrap_or(18.0);
    if !size.is_finite() {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            "property size is not a finite number",
            FINITE_NUMBER_HINT,
        );
    }
    Chart {
        motion,
        source,
        font: raw.font.clone(),
        fallback,
        size,
        color: raw.color.as_ref().map(|color| color_of(color, ctx, offset)),
        grid: raw.grid.as_ref().map(|color| color_of(color, ctx, offset)),
        reveal: track_of(&properties, &entries, "reveal", ctx, offset),
        w: track_of(&properties, &entries, "w", ctx, offset),
        h: track_of(&properties, &entries, "h", ctx, offset),
    }
}

/// The track of an optional property: `None` when the item neither names it
/// nor animates it. An image without `w` draws from its aspect ratio, so
/// unlike a rectangle's the width may be unset.
fn optional_track(
    properties: &[Property],
    entries: &[Entry],
    name: &str,
    given: bool,
    ctx: &mut Ctx,
    offset: usize,
) -> Option<Track> {
    let keyed = entries.iter().any(|entry| entry.property == name);
    if !given && !keyed {
        return None;
    }
    Some(track_of(properties, entries, name, ctx, offset))
}

fn resolve_stroke(raw: &RawStroke, ctx: &mut Ctx, offset: usize) -> Stroke {
    if !raw.width.is_finite() {
        ctx.push(
            offset,
            "INPUT_ITEM_GEOMETRY",
            "property width is not a finite number",
            FINITE_NUMBER_HINT,
        );
    }
    Stroke {
        color: color_of(&raw.color, ctx, offset),
        width: raw.width,
    }
}

fn resolve_fill(raw: &RawFill, ctx: &mut Ctx, offset: usize) -> Fill {
    match raw {
        RawFill::Color(color) => Fill::Solid(color_of(color, ctx, offset)),
        RawFill::Gradient(gradient) => {
            let colors: Vec<Color> = gradient
                .colors
                .iter()
                .map(|color| color_of(color, ctx, offset))
                .collect();
            let direction = gradient.direction.unwrap_or(Direction::Down);
            match Gradient::new(colors, direction) {
                Some(gradient) => Fill::Gradient(gradient),
                None => {
                    ctx.push(
                        offset,
                        "INPUT_COLOR",
                        "a gradient needs at least two colors",
                        COLOR_FORMS,
                    );
                    // Resolve fails as a whole, so the placeholder never
                    // reaches a render; bad input must not panic.
                    Fill::Solid(Color::opaque(0, 0, 0))
                }
            }
        }
    }
}

/// A color problem raised before the position it is reported at is known.
struct ColorProblem {
    message: String,
    hint: String,
}

const COLOR_FORMS: &str = "use #rgb, #rrggbb, #rrggbbaa, [r, g, b] or [r, g, b, a]";
const COLOR_FORMS_WITH_NAMES: &str =
    "use #rgb, #rrggbb, #rrggbbaa, [r, g, b], [r, g, b, a] or a palette name";

/// How far a palette name may lead to another palette name before the chain
/// is called cyclic.
const PALETTE_DEPTH: usize = 8;

/// The color a written color stands for. A name that is neither hex nor a
/// palette entry, and a hex string or channel array of the wrong form, are
/// problems; a palette entry may name another entry, within the depth limit.
fn resolve_color(
    raw: &RawColor,
    palette: &BTreeMap<String, RawColor>,
    depth: usize,
) -> Result<Color, ColorProblem> {
    match raw {
        RawColor::Channels(channels) => Color::channels(channels).ok_or_else(|| ColorProblem {
            message: "a color array must hold three or four numbers".to_owned(),
            hint: COLOR_FORMS.to_owned(),
        }),
        RawColor::Hex(name) => {
            if let Some(color) = Color::hex(name) {
                return Ok(color);
            }
            if name.starts_with('#') {
                return Err(ColorProblem {
                    message: format!("color \"{name}\" is not a color the file accepts"),
                    hint: COLOR_FORMS.to_owned(),
                });
            }
            let Some(entry) = palette.get(name) else {
                let hint = if palette.is_empty() {
                    "there are no palette entries; add one under [palette]".to_owned()
                } else {
                    format!(
                        "{COLOR_FORMS_WITH_NAMES}; known names: {}",
                        names_of(palette)
                    )
                };
                return Err(ColorProblem {
                    message: format!("no palette entry named \"{name}\""),
                    hint,
                });
            };
            if depth >= PALETTE_DEPTH {
                return Err(ColorProblem {
                    message: format!("palette entry \"{name}\" does not lead to a color"),
                    hint: "make the palette entry a color, not another palette name".to_owned(),
                });
            }
            resolve_color(entry, palette, depth + 1)
        }
    }
}

/// The color, or a placeholder when it is a problem: the error is reported
/// and the overall resolve fails anyway.
fn color_of(raw: &RawColor, ctx: &mut Ctx, offset: usize) -> Color {
    match resolve_color(raw, ctx.palette, 0) {
        Ok(color) => color,
        Err(problem) => {
            ctx.push(offset, "INPUT_COLOR", problem.message, problem.hint);
            Color::opaque(0, 0, 0)
        }
    }
}

/// One animatable property of an item: its name, the constant from the
/// item's field, and the constant used when the field is absent.
struct Property {
    name: &'static str,
    constant: Option<RawValue>,
    default: RawValue,
}

/// The animatable properties of a rect, in the order the file lists them.
fn rect_properties(raw: &RawRect) -> Vec<Property> {
    vec![
        Property {
            name: "x",
            constant: raw.x,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "y",
            constant: raw.y,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "w",
            constant: Some(raw.w),
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "h",
            constant: Some(raw.h),
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "radius",
            constant: raw.radius,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "opacity",
            constant: raw.opacity,
            default: RawValue::Pixels(1.0),
        },
        Property {
            name: "scale",
            constant: raw.scale,
            default: RawValue::Pixels(1.0),
        },
        Property {
            name: "rotation",
            constant: raw.rotation,
            default: RawValue::Pixels(0.0),
        },
    ]
}

/// The properties of a container: the design's animation list is x, y,
/// opacity, scale and radius (12.3). `w` and `h` are in the list so their
/// constants build tracks; keying them is rejected, so the caller filters
/// them out of the keyframe-allowed list.
fn container_properties(raw: &RawContainer) -> Vec<Property> {
    vec![
        Property {
            name: "x",
            constant: raw.x,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "y",
            constant: raw.y,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "w",
            constant: raw.w,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "h",
            constant: raw.h,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "radius",
            constant: raw.radius,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "opacity",
            constant: raw.opacity,
            default: RawValue::Pixels(1.0),
        },
        Property {
            name: "scale",
            constant: raw.scale,
            default: RawValue::Pixels(1.0),
        },
    ]
}

/// The animatable properties of a text: everything but the geometry, with
/// rotation since stage 2 (design 12.4).
fn text_properties(raw: &RawText) -> Vec<Property> {
    vec![
        Property {
            name: "x",
            constant: raw.x,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "y",
            constant: raw.y,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "opacity",
            constant: raw.opacity,
            default: RawValue::Pixels(1.0),
        },
        Property {
            name: "scale",
            constant: raw.scale,
            default: RawValue::Pixels(1.0),
        },
        Property {
            name: "rotation",
            constant: raw.rotation,
            default: RawValue::Pixels(0.0),
        },
    ]
}

/// The animatable properties of an image. The sizes are optional: an image
/// without `w` or `h` draws from the image's own aspect ratio, so both
/// keep their written absence here.
fn image_properties(raw: &RawImage) -> Vec<Property> {
    vec![
        Property {
            name: "x",
            constant: raw.x,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "y",
            constant: raw.y,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "w",
            constant: raw.w,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "h",
            constant: raw.h,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "opacity",
            constant: raw.opacity,
            default: RawValue::Pixels(1.0),
        },
        Property {
            name: "scale",
            constant: raw.scale,
            default: RawValue::Pixels(1.0),
        },
        Property {
            name: "rotation",
            constant: raw.rotation,
            default: RawValue::Pixels(0.0),
        },
    ]
}

/// The animatable properties of a terminal window: position, size, radius
/// and the plain factors. No rotation: a window does not turn.
fn terminal_properties(raw: &RawTerminal) -> Vec<Property> {
    vec![
        Property {
            name: "x",
            constant: raw.x,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "y",
            constant: raw.y,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "w",
            constant: Some(raw.w),
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "h",
            constant: Some(raw.h),
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "radius",
            constant: raw.radius,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "opacity",
            constant: raw.opacity,
            default: RawValue::Pixels(1.0),
        },
        Property {
            name: "scale",
            constant: raw.scale,
            default: RawValue::Pixels(1.0),
        },
    ]
}

/// The animatable properties of a chart: position, size, the plain factors,
/// and `reveal` — the one property only a chart carries.
fn chart_properties(raw: &RawChart) -> Vec<Property> {
    vec![
        Property {
            name: "x",
            constant: raw.x,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "y",
            constant: raw.y,
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "w",
            constant: Some(raw.w),
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "h",
            constant: Some(raw.h),
            default: RawValue::Pixels(0.0),
        },
        Property {
            name: "opacity",
            constant: raw.opacity,
            default: RawValue::Pixels(1.0),
        },
        Property {
            name: "scale",
            constant: raw.scale,
            default: RawValue::Pixels(1.0),
        },
        Property {
            name: "reveal",
            constant: None,
            default: RawValue::Pixels(1.0),
        },
    ]
}

/// One keyframe entry: at time `t` the property holds `value`, reached with
/// `ease` from the previous key.
#[derive(Clone)]
struct Entry {
    property: String,
    t: f64,
    value: RawValue,
    ease: Ease,
}

/// The keyframe entries an item plays: the named animation's keys, or the
/// inline `keys`, never both. Reports `INPUT_ANIMATION_UNKNOWN` and
/// `INPUT_ANIMATION_CONFLICT`; the entries themselves are read by
/// [`read_keys`], which validates them against the item type as if inline.
fn collect_keys(
    animate: Option<&str>,
    inline: &[RawKey],
    allowed: &[&str],
    type_name: &str,
    ctx: &mut Ctx,
    offset: usize,
) -> Vec<Entry> {
    let Some(name) = animate else {
        return read_keys(inline, allowed, type_name, ctx, offset);
    };
    if !ctx.animations.contains_key(name) {
        let hint = if ctx.animations.is_empty() {
            "there are no animations; add one under [animations]".to_owned()
        } else {
            format!("known animations: {}", names_of(ctx.animations))
        };
        ctx.push(
            offset,
            "INPUT_ANIMATION_UNKNOWN",
            format!("no animation named \"{name}\""),
            hint,
        );
    }
    if !inline.is_empty() {
        ctx.push(
            offset,
            "INPUT_ANIMATION_CONFLICT",
            format!("the item animates to \"{name}\" and also has inline keys"),
            "use either animate or inline keyframes, not both",
        );
        // Neither source applies: the item falls back to its constants.
        return Vec::new();
    }
    match ctx.animations.get(name) {
        Some(animation) => read_keys(&animation.keys, allowed, type_name, ctx, offset),
        None => Vec::new(),
    }
}

/// The hint for a keyframe whose `t` or `ease` is malformed.
const TIME_AND_EASE_HINT: &str = "t is a number of seconds; ease is one of the easing names";

/// Reads the property entries out of the key tables. A key without a usable
/// `t` is skipped whole; so is an entry that is no animatable property of
/// the item type (`INPUT_KEY_UNKNOWN`) or whose value is of the wrong form
/// (`INPUT_TYPE`).
fn read_keys(
    keys: &[RawKey],
    allowed: &[&str],
    type_name: &str,
    ctx: &mut Ctx,
    offset: usize,
) -> Vec<Entry> {
    let mut entries = Vec::new();
    for key in keys {
        let t = match key.get("t").map(number_of) {
            Some(Some(t)) if t.is_finite() => t,
            _ => {
                ctx.push(
                    offset,
                    "INPUT_TYPE",
                    "keyframe time must be a number of seconds",
                    TIME_AND_EASE_HINT,
                );
                continue;
            }
        };
        let ease = match key.get("ease") {
            None => Ease::Linear,
            Some(value) => match Ease::deserialize(value.clone()) {
                Ok(ease) => ease,
                Err(_) => {
                    ctx.push(
                        offset,
                        "INPUT_TYPE",
                        format!("ease must be one of the easing names, not {value}"),
                        TIME_AND_EASE_HINT,
                    );
                    continue;
                }
            },
        };
        for (name, value) in key {
            if name == "t" || name == "ease" {
                continue;
            }
            if !allowed.contains(&name.as_str()) {
                ctx.push(
                    offset,
                    "INPUT_KEY_UNKNOWN",
                    format!("keyframes of a {type_name} item cannot set \"{name}\""),
                    format!("animatable here: {}", allowed.join(", ")),
                );
                continue;
            }
            let Ok(value) = RawValue::deserialize(value.clone()) else {
                ctx.push(
                    offset,
                    "INPUT_TYPE",
                    format!("property {name} must be a number of pixels or a percent string"),
                    "use a number of pixels or a string ending in %, such as \"50%\"",
                );
                continue;
            };
            entries.push(Entry {
                property: name.clone(),
                t,
                value,
                ease,
            });
        }
    }
    entries
}

/// The track of one property: keyed when the keyframes set it, the item's
/// constant otherwise. A constant that also has keyframes is ignored.
fn track_of(
    properties: &[Property],
    entries: &[Entry],
    name: &str,
    ctx: &mut Ctx,
    offset: usize,
) -> Track {
    let Some(property) = properties.iter().find(|property| property.name == name) else {
        unreachable!("{name} is one of the item's own properties");
    };
    let mine: Vec<Entry> = entries
        .iter()
        .filter(|entry| entry.property == name)
        .cloned()
        .collect();
    build_track(property, &mine, ctx, offset)
}

/// The hint for a value that is not a finite number. One wording across the
/// resolve and validate stages, which report the same condition.
const FINITE_HINT: &str = "use a finite number";

/// The hint for a plain number field, which takes no percent form, that is
/// not finite.
const FINITE_NUMBER_HINT: &str = "use a finite number";

/// The hint for opacity or scale written as a percent: the percent form
/// belongs to the geometry, and these two properties are plain numbers.
const PLAIN_NUMBER_HINT: &str =
    "opacity is a number from 0 to 1 and scale is a plain factor; remove the %";

/// Whether the property takes the percent form: the geometry does; opacity
/// and scale are plain numbers, and a percent there would render as the raw
/// number (fully opaque, or zoomed in fifty-fold).
fn percent_allowed(name: &str) -> bool {
    !matches!(name, "opacity" | "scale" | "reveal")
}

/// Builds the track from its entries, applying the keyframe rules: every
/// value finite, one unit throughout, a first key at `t = 0`, and every key
/// inside the scene. A percent opacity or scale — constant or keyed — is
/// rejected with `INPUT_UNIT` and the property falls back to its default.
/// Broken entries are reported and the track is still built from what there
/// is; resolve fails as a whole either way.
fn build_track(property: &Property, entries: &[Entry], ctx: &mut Ctx, offset: usize) -> Track {
    let name = property.name;
    let Some(first) = entries.first() else {
        let value = property.constant.unwrap_or(property.default);
        if unit_of(value) == Unit::Percent && !percent_allowed(name) {
            ctx.push(
                offset,
                "INPUT_UNIT",
                format!("property {name} must be a plain number, not a percent"),
                PLAIN_NUMBER_HINT,
            );
            return constant_track(property.default);
        }
        if !number(value).is_finite() {
            ctx.push(
                offset,
                "INPUT_ITEM_GEOMETRY",
                format!("property {name} is not a finite number"),
                FINITE_HINT,
            );
        }
        return constant_track(value);
    };
    // The same rule inside keyframes, checked before the unit-mixing rule so
    // the error names the real problem once.
    if !percent_allowed(name)
        && entries
            .iter()
            .any(|entry| unit_of(entry.value) == Unit::Percent)
    {
        ctx.push(
            offset,
            "INPUT_UNIT",
            format!("property {name} must be a plain number, not a percent"),
            PLAIN_NUMBER_HINT,
        );
        return constant_track(property.default);
    }
    for entry in entries {
        if !number(entry.value).is_finite() {
            ctx.push(
                offset,
                "INPUT_ITEM_GEOMETRY",
                format!("property {name} has a keyframe value that is not a finite number"),
                FINITE_HINT,
            );
        }
    }
    let unit = unit_of(first.value);
    if entries.iter().any(|entry| unit_of(entry.value) != unit) {
        ctx.push(
            offset,
            "INPUT_UNIT",
            format!("property {name} mixes percent and pixel values"),
            "use one unit for every keyframe of a property",
        );
    }
    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| a.t.total_cmp(&b.t));
    if sorted[0].t.abs() > 1e-9 {
        ctx.push(
            offset,
            "INPUT_KEY_TIME",
            format!("property {name} has no keyframe at t = 0"),
            "add a keyframe at t = 0 with the starting value",
        );
    }
    // A scene whose duration is broken is reported as a scene time problem;
    // its keyframes are not also called out of range.
    if ctx.duration.is_finite() && ctx.duration > 0.0 {
        for entry in &sorted {
            if entry.t < 0.0 || entry.t >= ctx.duration {
                ctx.push(
                    offset,
                    "INPUT_KEY_TIME",
                    format!(
                        "keyframe of property {name} at t = {} is outside the scene, which lasts {} s",
                        entry.t, ctx.duration
                    ),
                    "move the keyframe inside the scene",
                );
            }
        }
    }
    Track::new(
        unit,
        sorted
            .iter()
            .map(|entry| Key {
                t: entry.t,
                value: number(entry.value),
                ease: entry.ease,
            })
            .collect(),
    )
    .expect("a keyed track has at least one key")
}

/// A track that holds one written value forever, in the unit it was written
/// in; percent values stay percent until planning.
fn constant_track(value: RawValue) -> Track {
    Track::new(
        unit_of(value),
        vec![Key {
            t: 0.0,
            value: number(value),
            ease: Ease::Linear,
        }],
    )
    .expect("a constant track holds one key")
}

fn unit_of(value: RawValue) -> Unit {
    match value {
        RawValue::Pixels(_) => Unit::Pixels,
        RawValue::Percent(_) => Unit::Percent,
    }
}

fn number(value: RawValue) -> f64 {
    match value {
        RawValue::Pixels(number) | RawValue::Percent(number) => number,
    }
}

/// The number of a TOML value: an integer or a float, nothing else.
fn number_of(value: &toml::Value) -> Option<f64> {
    match value {
        toml::Value::Integer(i) => Some(*i as f64),
        toml::Value::Float(f) => Some(*f),
        _ => None,
    }
}

/// Replaces every `${name}` with the variable's value. A `${` without a
/// closing `}` is kept as written; names that are not in `vars` are left in
/// place and returned once each.
fn substitute(value: &str, vars: &BTreeMap<String, String>) -> (String, Vec<String>) {
    let mut out = String::with_capacity(value.len());
    let mut unknown: Vec<String> = Vec::new();
    let mut rest = value;
    while let Some(open) = rest.find("${") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let Some(close) = after.find('}') else {
            out.push_str("${");
            rest = after;
            continue;
        };
        let name = &after[..close];
        match vars.get(name) {
            Some(replacement) => out.push_str(replacement),
            None => {
                if !unknown.iter().any(|seen| seen == name) {
                    unknown.push(name.to_owned());
                }
                out.push_str("${");
                out.push_str(name);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    (out, unknown)
}

/// The keys of a name-keyed table, comma-separated, in order.
fn names_of<T>(table: &BTreeMap<String, T>) -> String {
    table
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn vars_hint(vars: &BTreeMap<String, String>) -> String {
    if vars.is_empty() {
        "there are no variables; add one under [vars]".to_owned()
    } else {
        format!("known variables: {}", names_of(vars))
    }
}

fn fonts_hint(fonts: &BTreeMap<String, String>) -> String {
    if fonts.is_empty() {
        "there are no fonts; add one under [fonts]".to_owned()
    } else {
        format!("known fonts: {}", names_of(fonts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::RawTimeline;
    use crate::{Anchor, Color, error, track::Unit};

    fn resolve_text(text: &str) -> Result<Timeline, agent_contract::ErrorList> {
        let raw: RawTimeline = error::parse(text)?;
        resolve(&raw, text)
    }

    fn item_of(timeline: &Timeline, scene: usize, item: usize) -> &Item {
        &timeline.scenes[scene].items[item]
    }

    fn base() -> String {
        // A raw string with two hashes: the palette color `"#f0f0f5"` would
        // end a one-hash raw string early.
        r##"
[output]
width = 1000
height = 500
fps = 30

[fonts]
sans = "fonts/a.ttf"
mono = "fonts/b.ttf"

[palette]
ink = "#f0f0f5"

[vars]
name = "reel"

[animations.fade]
keys = [{ t = 0.0, opacity = 0.0 }, { t = 1.0, opacity = 1.0 }]
"##
        .to_string()
    }

    fn scene(body: &str) -> String {
        format!("{}[[scenes]]\nid = \"s\"\nduration = 2.0\n{body}", base())
    }

    #[test]
    fn a_single_scene_starts_at_zero() {
        let timeline = resolve_text(&scene("")).unwrap();
        assert_eq!(timeline.scenes[0].start, 0.0);
        assert_eq!(timeline.duration(), 2.0);
    }

    #[test]
    fn scenes_run_in_order_when_start_is_not_given() {
        let text = format!(
            "{}[[scenes]]\nid = \"a\"\nduration = 1.5\n[[scenes]]\nid = \"b\"\nduration = 2.0\n",
            base()
        );
        let timeline = resolve_text(&text).unwrap();
        assert_eq!(timeline.scenes[1].start, 1.5);
        assert_eq!(timeline.duration(), 3.5);
    }

    #[test]
    fn a_given_start_may_match_the_previous_end() {
        let text = format!(
            "{}[[scenes]]\nid = \"a\"\nduration = 1.0\n[[scenes]]\nid = \"b\"\nstart = 1.0\nduration = 1.0\n",
            base()
        );
        assert!(resolve_text(&text).is_ok());
    }

    #[test]
    fn overlapping_scenes_are_an_error() {
        let text = format!(
            "{}[[scenes]]\nid = \"a\"\nduration = 2.0\n[[scenes]]\nid = \"b\"\nstart = 1.0\nduration = 1.0\n",
            base()
        );
        let errors = resolve_text(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_SCENE_TIME");
        assert!(errors.0[0].message.contains("b"));
    }

    #[test]
    fn a_gap_between_scenes_is_an_error() {
        let text = format!(
            "{}[[scenes]]\nid = \"a\"\nduration = 1.0\n[[scenes]]\nid = \"b\"\nstart = 1.5\nduration = 1.0\n",
            base()
        );
        let errors = resolve_text(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_SCENE_TIME");
    }

    #[test]
    fn a_first_scene_that_does_not_start_at_zero_is_an_error() {
        let text = format!(
            "{}[[scenes]]\nid = \"a\"\nstart = 0.5\nduration = 1.0\n",
            base()
        );
        assert_eq!(
            resolve_text(&text).unwrap_err().0[0].code,
            "INPUT_SCENE_TIME"
        );
    }

    #[test]
    fn a_non_positive_duration_is_an_error() {
        let text = format!("{}[[scenes]]\nid = \"a\"\nduration = 0\n", base());
        assert_eq!(
            resolve_text(&text).unwrap_err().0[0].code,
            "INPUT_SCENE_TIME"
        );
    }

    #[test]
    fn duplicate_scene_ids_are_an_error() {
        let text = format!(
            "{}[[scenes]]\nid = \"a\"\nduration = 1.0\n[[scenes]]\nid = \"a\"\nduration = 1.0\n",
            base()
        );
        let errors = resolve_text(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_DUPLICATE_ID");
        assert_eq!(errors.0.len(), 1);
    }

    #[test]
    fn variables_are_substituted_in_text() {
        let timeline = resolve_text(&scene("\n[[scenes.items]]\ntype = \"text\"\ntext = \"hi ${name}!\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\n")).unwrap();
        let Item::Text(text) = item_of(&timeline, 0, 0) else {
            panic!("text")
        };
        assert_eq!(text.text, "hi reel!");
    }

    #[test]
    fn an_unknown_variable_is_an_error_at_its_use() {
        let errors = resolve_text(&scene("\n[[scenes.items]]\ntype = \"text\"\ntext = \"hi ${nope}\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\n")).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_VAR_UNKNOWN");
        assert!(errors.0[0].hint.contains("name"));
        assert!(errors.0[0].location.is_some());
    }

    #[test]
    fn palette_names_resolve_to_colors() {
        let timeline = resolve_text(&scene("\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"ink\"\nx = 0\ny = 0\n")).unwrap();
        let Item::Text(text) = item_of(&timeline, 0, 0) else {
            panic!("text")
        };
        assert_eq!(text.color, Color::opaque(240, 240, 245));
    }

    #[test]
    fn an_unknown_palette_name_is_an_error() {
        let errors = resolve_text(&scene("\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"nope\"\nx = 0\ny = 0\n")).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_COLOR");
        assert!(errors.0[0].hint.contains("ink"));
    }

    #[test]
    fn a_malformed_color_is_an_error() {
        let errors = resolve_text(&scene("\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#12\"\nx = 0\ny = 0\n")).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_COLOR");
    }

    #[test]
    fn a_one_color_gradient_fill_is_an_error_not_a_crash() {
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nfill = { colors = [\"#fff\"] }\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0.len(), 1, "{:?}", errors.0);
        assert_eq!(errors.0[0].code, "INPUT_COLOR");
    }

    #[test]
    fn an_empty_gradient_background_is_an_error_not_a_crash() {
        let text = format!(
            "{}[[scenes]]\nid = \"s\"\nduration = 2.0\nbackground = {{ colors = [] }}\n",
            base()
        );
        let errors = resolve_text(&text).unwrap_err();
        assert_eq!(errors.0.len(), 1, "{:?}", errors.0);
        assert_eq!(errors.0[0].code, "INPUT_COLOR");
    }

    #[test]
    fn an_unknown_font_is_an_error_that_lists_the_known_ones() {
        let errors = resolve_text(&scene("\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"serif\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\n")).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_FONT_UNKNOWN");
        assert!(errors.0[0].hint.contains("sans") && errors.0[0].hint.contains("mono"));
    }

    #[test]
    fn an_unknown_fallback_font_is_an_error() {
        let errors = resolve_text(&scene("\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nfallback = [\"serif\"]\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\n")).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_FONT_UNKNOWN");
    }

    #[test]
    fn percent_values_keep_their_unit_until_planning() {
        let timeline = resolve_text(&scene("\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = \"50%\"\ny = 10\n")).unwrap();
        let Item::Text(text) = item_of(&timeline, 0, 0) else {
            panic!("text")
        };
        assert_eq!(text.motion.x.unit, Unit::Percent);
        assert_eq!(text.motion.x.at(0.0), 50.0);
        assert_eq!(text.motion.y.unit, Unit::Pixels);
    }

    #[test]
    fn omitted_motion_defaults() {
        let timeline = resolve_text(&scene("\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\n")).unwrap();
        let Item::Text(text) = item_of(&timeline, 0, 0) else {
            panic!("text")
        };
        assert_eq!(text.motion.opacity.at(1.0), 1.0);
        assert_eq!(text.motion.scale.at(1.0), 1.0);
        assert_eq!(text.motion.rotation.at(1.0), 0.0);
        assert_eq!(text.motion.anchor, Anchor::TopLeft);
        assert!((text.line_height - 12.0).abs() < 1e-9);
    }

    #[test]
    fn inline_keys_become_tracks() {
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\n[[scenes.items.keys]]\nt = 0.0\nx = 0\n[[scenes.items.keys]]\nt = 1.0\nx = 100\nease = \"out_quad\"\n";
        let timeline = resolve_text(&scene(body)).unwrap();
        let Item::Rect(rect) = item_of(&timeline, 0, 0) else {
            panic!("rect")
        };
        assert_eq!(rect.motion.x.at(0.5), 75.0);
        assert_eq!(rect.w.at(0.0), 10.0);
    }

    #[test]
    fn a_constant_overridden_by_keys_takes_the_keys() {
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nx = 50\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\n[[scenes.items.keys]]\nt = 0.0\nx = 0\n[[scenes.items.keys]]\nt = 1.0\nx = 100\n";
        let timeline = resolve_text(&scene(body)).unwrap();
        let Item::Rect(rect) = item_of(&timeline, 0, 0) else {
            panic!("rect")
        };
        assert_eq!(rect.motion.x.at(0.0), 0.0);
    }

    #[test]
    fn mixing_percent_and_pixels_in_one_property_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nx = \"10%\"\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\n[[scenes.items.keys]]\nt = 0.0\nx = \"0%\"\n[[scenes.items.keys]]\nt = 1.0\nx = 100\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNIT");
        assert!(errors.0[0].message.contains('x'));
    }

    #[test]
    fn a_keyframe_after_the_scene_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\n[[scenes.items.keys]]\nt = 0.0\nx = 0\n[[scenes.items.keys]]\nt = 2.0\nx = 10\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_KEY_TIME");
    }

    #[test]
    fn a_property_whose_first_key_is_not_at_zero_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\n[[scenes.items.keys]]\nt = 0.0\nx = 0\n[[scenes.items.keys]]\nt = 0.5\ny = 10\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_KEY_TIME");
        assert!(errors.0[0].message.contains('y'));
    }

    #[test]
    fn a_keyframe_property_the_item_lacks_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\n[[scenes.items.keys]]\nt = 0.0\nradius = 4\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_KEY_UNKNOWN");
        assert!(errors.0[0].hint.contains("x"));
    }

    #[test]
    fn an_unknown_animation_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\nanimate = \"spin\"\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_ANIMATION_UNKNOWN");
        assert!(errors.0[0].hint.contains("fade"));
    }

    #[test]
    fn animate_together_with_inline_keys_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\nanimate = \"fade\"\n[[scenes.items.keys]]\nt = 0.0\ny = 0\n";
        assert_eq!(
            resolve_text(&scene(body)).unwrap_err().0[0].code,
            "INPUT_ANIMATION_CONFLICT"
        );
    }

    #[test]
    fn a_named_animation_applies_to_the_item() {
        let body = "\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\nanimate = \"fade\"\n";
        let timeline = resolve_text(&scene(body)).unwrap();
        let Item::Text(text) = item_of(&timeline, 0, 0) else {
            panic!("text")
        };
        assert_eq!(text.motion.opacity.at(0.5), 0.5);
    }

    // The percent form belongs to the geometry; opacity and scale are plain
    // numbers. The message names the property, the hint says both rules.
    const PLAIN_NUMBER_ASSERT: &str =
        "opacity is a number from 0 to 1 and scale is a plain factor; remove the %";

    #[test]
    fn a_percent_opacity_constant_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\nopacity = \"50%\"\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNIT");
        assert_eq!(
            errors.0[0].message,
            "property opacity must be a plain number, not a percent"
        );
        assert_eq!(errors.0[0].hint, PLAIN_NUMBER_ASSERT);
    }

    #[test]
    fn a_percent_scale_constant_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\nscale = \"50%\"\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNIT");
        assert_eq!(
            errors.0[0].message,
            "property scale must be a plain number, not a percent"
        );
    }

    #[test]
    fn a_percent_keyframed_opacity_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\n[[scenes.items.keys]]\nt = 0.0\nopacity = \"0%\"\n[[scenes.items.keys]]\nt = 1.0\nopacity = \"100%\"\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0.len(), 1, "{:?}", errors.0);
        assert_eq!(errors.0[0].code, "INPUT_UNIT");
        assert_eq!(
            errors.0[0].message,
            "property opacity must be a plain number, not a percent"
        );
        assert!(errors.0[0].location.is_some());
    }

    #[test]
    fn a_malformed_keyframe_time_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\n[[scenes.items.keys]]\nt = \"one\"\nx = 0\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_TYPE");
    }

    #[test]
    fn a_non_finite_constant_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nx = \"nan%\"\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0.len(), 1, "{:?}", errors.0);
        assert_eq!(errors.0[0].code, "INPUT_ITEM_GEOMETRY");
        assert!(errors.0[0].message.contains('x'), "{}", errors.0[0].message);
        // The same wording the validate stage uses for the same condition.
        assert_eq!(errors.0[0].hint, "use a finite number");
    }

    #[test]
    fn a_non_finite_keyframe_value_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\n[[scenes.items.keys]]\nt = 0.0\nx = nan\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0.len(), 1, "{:?}", errors.0);
        assert_eq!(errors.0[0].code, "INPUT_ITEM_GEOMETRY");
        assert!(errors.0[0].message.contains('x'), "{}", errors.0[0].message);
    }

    #[test]
    fn a_non_finite_text_size_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = nan\ncolor = \"#fff\"\nx = 0\ny = 0\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0.len(), 1, "{:?}", errors.0);
        assert_eq!(errors.0[0].code, "INPUT_ITEM_GEOMETRY");
        assert!(
            errors.0[0].message.contains("size"),
            "{}",
            errors.0[0].message
        );
    }

    #[test]
    fn every_problem_is_reported_in_one_pass() {
        let body = "\n[[scenes.items]]\ntype = \"text\"\ntext = \"${nope}\"\nfont = \"serif\"\nsize = 10\ncolor = \"also-nope\"\nx = 0\ny = 0\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\nanimate = \"spin\"\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        let codes: Vec<&str> = errors.0.iter().map(|e| e.code.as_str()).collect();
        assert!(codes.contains(&"INPUT_VAR_UNKNOWN"), "{codes:?}");
        assert!(codes.contains(&"INPUT_FONT_UNKNOWN"), "{codes:?}");
        assert!(codes.contains(&"INPUT_COLOR"), "{codes:?}");
        assert!(codes.contains(&"INPUT_ANIMATION_UNKNOWN"), "{codes:?}");
        assert_eq!(codes.len(), 4);
    }

    // The image tests: `[vars] name = "reel"` is in `base()`, so paths can
    // carry `${name}`.
    fn image_item(extra: &str) -> String {
        scene(&format!(
            "\n[[scenes.items]]\ntype = \"image\"\npath = \"img/${{name}}.png\"\nx = 0\ny = 0\nh = 48\n{extra}"
        ))
    }

    #[test]
    fn an_image_with_both_sizes_keeps_both() {
        let timeline = resolve_text(&image_item("w = 96\n")).unwrap();
        let Item::Image(image) = item_of(&timeline, 0, 0) else {
            panic!("image")
        };
        assert_eq!(image.w.as_ref().map(|w| w.at(0.0)), Some(96.0));
        assert_eq!(image.h.as_ref().map(|h| h.at(0.0)), Some(48.0));
    }

    #[test]
    fn an_image_with_one_size_leaves_the_other_unset() {
        let timeline = resolve_text(&image_item("")).unwrap();
        let Item::Image(image) = item_of(&timeline, 0, 0) else {
            panic!("image")
        };
        assert!(image.w.is_none(), "the width follows the aspect ratio");
        assert_eq!(image.h.as_ref().map(|h| h.at(0.0)), Some(48.0));
    }

    #[test]
    fn an_image_defaults_to_the_stretch_fit() {
        let timeline = resolve_text(&image_item("")).unwrap();
        let Item::Image(image) = item_of(&timeline, 0, 0) else {
            panic!("image")
        };
        assert_eq!(image.fit, crate::raw::Fit::Stretch);
    }

    #[test]
    fn variables_are_substituted_in_an_image_path() {
        let timeline = resolve_text(&image_item("")).unwrap();
        let Item::Image(image) = item_of(&timeline, 0, 0) else {
            panic!("image")
        };
        assert_eq!(image.path, "img/reel.png");
    }

    #[test]
    fn an_unknown_variable_in_an_image_path_is_an_error() {
        let body = "\n[[scenes.items]]\ntype = \"image\"\npath = \"img/${nope}.png\"\nx = 0\ny = 0\nh = 48\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_VAR_UNKNOWN");
        assert!(errors.0[0].location.is_some());
    }

    #[test]
    fn an_image_scene_background_resolves_with_a_substituted_path() {
        let text = format!(
            "{}[[scenes]]\nid = \"s\"\nduration = 2.0\nbackground = {{ image = \"img/${{name}}.png\", fit = \"cover\" }}\n",
            base()
        );
        let timeline = resolve_text(&text).unwrap();
        match &timeline.scenes[0].background {
            Some(Background::Image { path, fit }) => {
                assert_eq!(path, "img/reel.png");
                assert_eq!(*fit, crate::raw::Fit::Cover);
            }
            other => panic!("an image background, got {other:?}"),
        }
    }

    #[test]
    fn a_background_without_a_fit_defaults_to_cover() {
        let text = format!(
            "{}[[scenes]]\nid = \"s\"\nduration = 2.0\nbackground = {{ image = \"img/back.png\" }}\n",
            base()
        );
        let timeline = resolve_text(&text).unwrap();
        match &timeline.scenes[0].background {
            Some(Background::Image { fit, .. }) => {
                assert_eq!(*fit, crate::raw::Fit::Cover);
            }
            other => panic!("an image background, got {other:?}"),
        }
    }

    #[test]
    fn a_color_scene_background_still_resolves_to_a_fill() {
        let text = format!(
            "{}[[scenes]]\nid = \"s\"\nduration = 2.0\nbackground = \"#0f1116\"\n",
            base()
        );
        let timeline = resolve_text(&text).unwrap();
        assert!(matches!(
            timeline.scenes[0].background,
            Some(Background::Fill(Fill::Solid(_)))
        ));
    }

    // The container tests (design 12.3). A row with one child: `extra` goes
    // between the container's header and its children.
    fn row(extra: &str, children: &str) -> String {
        scene(&format!(
            "\n[[scenes.items]]\ntype = \"row\"\nx = 0\ny = 0\n{extra}{children}"
        ))
    }

    fn rect_child(extra: &str) -> String {
        format!(
            "\n[[scenes.items.items]]\ntype = \"rect\"\nw = 10\nh = 10\nfill = \"#fff\"\n{extra}"
        )
    }

    fn container_of(timeline: &Timeline) -> &Container {
        let Item::Container(container) = item_of(timeline, 0, 0) else {
            panic!("a container")
        };
        container
    }

    #[test]
    fn a_container_resolves_with_its_children() {
        let timeline = resolve_text(&row("", &rect_child(""))).unwrap();
        let container = container_of(&timeline);
        assert_eq!(container.axis, Axis::Row);
        assert_eq!(container.items.len(), 1);
        assert!(matches!(container.items[0], Item::Rect(_)));
    }

    #[test]
    fn a_child_with_a_position_is_an_error_naming_the_child() {
        let children =
            "\n[[scenes.items.items]]\ntype = \"rect\"\nx = 5\nw = 10\nh = 10\nfill = \"#fff\"\n";
        let errors = resolve_text(&row("", children)).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_LAYOUT");
        assert!(
            errors.0[0].message.contains("child 0"),
            "{}",
            errors.0[0].message
        );
        assert!(
            errors.0[0].message.contains("row"),
            "{}",
            errors.0[0].message
        );
        assert!(errors.0[0].location.is_some());
        // The same for y.
        let children = &children.replace("x = 5", "y = 5");
        assert_eq!(
            resolve_text(&row("", children)).unwrap_err().0[0].code,
            "INPUT_LAYOUT"
        );
    }

    #[test]
    fn a_child_keyframing_a_position_is_an_error() {
        let children = "  [[scenes.items.items.keys]]\n  t = 0.0\n  x = 0\n";
        let errors = resolve_text(&row("", &rect_child(children))).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_LAYOUT");
        assert!(
            errors.0[0].message.contains("child 0"),
            "{}",
            errors.0[0].message
        );
    }

    #[test]
    fn a_nested_container_with_a_position_is_an_error() {
        let children = "\n[[scenes.items.items]]\ntype = \"column\"\nx = 1\n[[scenes.items.items.items]]\ntype = \"rect\"\nw = 1\nh = 1\nfill = \"#fff\"\n";
        let errors = resolve_text(&row("", children)).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_LAYOUT");
    }

    /// A chain of nested rows, the outermost carrying a position and the
    /// innermost holding a rectangle child. Children have no position, so
    /// only the first container carries x and y.
    fn nested_rows(levels: usize) -> String {
        let mut text = base() + "[[scenes]]\nid = \"deep\"\nduration = 2.0\n";
        let mut path = String::from("scenes.items");
        for level in 0..levels {
            let position = if level == 0 { "\n  x = 0\n  y = 0" } else { "" };
            text.push_str(&format!("  [[{path}]]\n  type = \"row\"{position}\n"));
            path.push_str(".items");
        }
        text.push_str(&format!(
            "  [[{path}]]\n  type = \"rect\"\n  w = 1\n  h = 1\n  fill = \"#fff\"\n"
        ));
        text
    }

    #[test]
    fn eight_levels_of_nesting_are_allowed() {
        assert!(resolve_text(&nested_rows(8)).is_ok());
    }

    #[test]
    fn nine_levels_of_nesting_are_an_error() {
        let errors = resolve_text(&nested_rows(9)).unwrap_err();
        assert_eq!(errors.0.len(), 1, "{:?}", errors.0);
        assert_eq!(errors.0[0].code, "INPUT_LAYOUT");
        assert!(errors.0[0].message.contains("9"), "{}", errors.0[0].message);
    }

    #[test]
    fn a_container_animates_its_own_properties() {
        let extra = "[[scenes.items.keys]]\nt = 0.0\nx = 0\ny = 0\nopacity = 0\nscale = 1\nradius = 0\n[[scenes.items.keys]]\nt = 1.0\nx = 10\ny = 20\nopacity = 1\nscale = 2\nradius = 8\n";
        let timeline = resolve_text(&row(extra, &rect_child(""))).unwrap();
        let container = container_of(&timeline);
        assert_eq!(container.motion.x.at(0.5), 5.0);
        assert_eq!(container.motion.y.at(0.5), 10.0);
        assert_eq!(container.motion.opacity.at(0.5), 0.5);
        assert_eq!(container.motion.scale.at(0.5), 1.5);
        assert_eq!(container.radius.at(0.5), 4.0);
    }

    #[test]
    fn a_container_cannot_animate_rotation() {
        let extra = "[[scenes.items.keys]]\nt = 0.0\nrotation = 0\n";
        let errors = resolve_text(&row(extra, &rect_child(""))).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_KEY_UNKNOWN");
        assert!(
            errors.0[0].message.contains("rotation"),
            "{}",
            errors.0[0].message
        );
    }

    #[test]
    fn a_container_cannot_key_its_size() {
        let extra = "[[scenes.items.keys]]\nt = 0.0\nw = 10\n";
        let errors = resolve_text(&row(extra, &rect_child(""))).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_KEY_UNKNOWN");
    }

    #[test]
    fn container_defaults_are_gap_zero_padding_zero_align_start() {
        let timeline = resolve_text(&row("", &rect_child(""))).unwrap();
        let container = container_of(&timeline);
        assert_eq!(container.gap, 0.0);
        assert_eq!(container.padding, Padding([0.0; 4]));
        assert_eq!(container.align, CrossAlign::Start);
        assert!(container.w.is_none());
        assert!(container.h.is_none());
        assert_eq!(container.fill, None);
        assert_eq!(container.radius.at(0.0), 0.0);
        assert_eq!(container.motion.anchor, Anchor::TopLeft);
    }

    #[test]
    fn a_container_keeps_a_given_size_and_fill() {
        let timeline = resolve_text(&row(
            "w = \"80%\"\nh = 100\npadding = [1, 2, 3, 4]\ngap = 6\nalign = \"end\"\nfill = \"ink\"\nradius = 16\n",
            &rect_child(""),
        ))
        .unwrap();
        let container = container_of(&timeline);
        assert_eq!(container.w.as_ref().map(|w| w.at(0.0)), Some(80.0));
        assert_eq!(container.h.as_ref().map(|h| h.at(0.0)), Some(100.0));
        assert_eq!(container.padding, Padding([1.0, 2.0, 3.0, 4.0]));
        assert_eq!(container.gap, 6.0);
        assert_eq!(container.align, CrossAlign::End);
        assert_eq!(
            container.fill,
            Some(Fill::Solid(Color::opaque(240, 240, 245)))
        );
        assert_eq!(container.radius.at(0.0), 16.0);
    }

    #[test]
    fn a_column_resolves_as_a_column() {
        let text = row("", &rect_child("")).replace("type = \"row\"", "type = \"column\"");
        let timeline = resolve_text(&text).unwrap();
        assert_eq!(container_of(&timeline).axis, Axis::Column);
    }

    #[test]
    fn a_text_can_animate_rotation() {
        let body = "\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\n[[scenes.items.keys]]\nt = 0.0\nrotation = 0\n[[scenes.items.keys]]\nt = 1.0\nrotation = 90\n";
        let timeline = resolve_text(&scene(body)).unwrap();
        let Item::Text(text) = item_of(&timeline, 0, 0) else {
            panic!("text")
        };
        assert_eq!(text.motion.rotation.at(0.5), 45.0);
        assert_eq!(text.motion.rotation.at(2.0), 90.0);
    }

    #[test]
    fn a_text_rotation_constant_resolves() {
        let body = "\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\nrotation = 30\n";
        let timeline = resolve_text(&scene(body)).unwrap();
        let Item::Text(text) = item_of(&timeline, 0, 0) else {
            panic!("text")
        };
        assert_eq!(text.motion.rotation.at(0.0), 30.0);
    }

    #[test]
    fn a_named_animation_can_rotate_text() {
        let mut text = base();
        text.push_str(
            "[animations.spin]\nkeys = [{ t = 0.0, rotation = 0 }, { t = 1.0, rotation = 90 }]\n",
        );
        text.push_str("[[scenes]]\nid = \"s\"\nduration = 2.0\n");
        text.push_str("\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\nanimate = \"spin\"\n");
        let timeline = resolve_text(&text).unwrap();
        let Item::Text(text) = item_of(&timeline, 0, 0) else {
            panic!("text")
        };
        assert_eq!(text.motion.rotation.at(0.5), 45.0);
    }

    #[test]
    fn an_item_outside_a_container_needs_a_position() {
        // The x and y of a rooted item stopped being required by the parser
        // when children could omit them; resolve reports the absence, at the
        // item's type line, in one pass with the item's other problems.
        let body = "\n[[scenes.items]]\ntype = \"rect\"\nw = 10\nh = 10\nfill = \"#fff\"\n";
        let errors = resolve_text(&scene(body)).unwrap_err();
        assert_eq!(errors.0.len(), 2, "{:?}", errors.0);
        assert_eq!(errors.0[0].code, "INPUT_TYPE");
        assert!(errors.0[0].message.contains('x'), "{}", errors.0[0].message);
        assert_eq!(errors.0[1].code, "INPUT_TYPE");
        assert!(errors.0[1].message.contains('y'), "{}", errors.0[1].message);
    }
}
