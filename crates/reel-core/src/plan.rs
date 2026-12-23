//! Produces the draw operations for one moment of the timeline.
//!
//! [`plan_with`] is a pure function of time: it finds the scene that covers
//! the moment, evaluates every track at the scene's own time, and turns
//! percent values into pixels against the output size. `scale` multiplies
//! every pixel value and the output size, so a plan drawn at a fraction of
//! the size lays out identically. Containers are laid out here, from the
//! sizes of their children at the moment — a text's size coming from a
//! [`TextMeasurer`], which the renderer implements by shaping exactly as it
//! draws. An item's own animated `scale` is passed through, not applied:
//! the raster applies it when it draws, so it never changes a layout size.

use crate::chart::{ChartSpec, ChartStyle, layout_chart};
use crate::color::Color;
use crate::layout::{self, Size};
use crate::raw::{Align, Fit};
use crate::resolved::{
    Background, Chart, Container, Fill, Image, Item, Rect, Stroke, Terminal, Text, Timeline,
};
use crate::terminal::TerminalSession;
use crate::track::{Track, Unit};
use crate::value::Anchor;

// The measurer and its request type are layout-core's, shared with artboard;
// both names stay reachable here, where the planner takes them. A renderer
// implements the trait from the same layout it draws with, so the size a
// container lays a text out against is the size the text draws.
pub use layout_core::{TextMeasurer, TextSpec};

/// The pixel size of each image source, keyed by the path as written in the
/// timeline. The planner needs it to follow an image's aspect ratio; the
/// renderer's image cache answers it, and [`NoImages`] is the empty answer
/// used where no image needs a computed dimension.
pub trait ImageSizes {
    fn size(&self, source: &str) -> Option<(u32, u32)>;
}

/// Answers no image: every size is unknown, so an image plans an empty box.
pub struct NoImages;

impl ImageSizes for NoImages {
    fn size(&self, _source: &str) -> Option<(u32, u32)> {
        None
    }
}

/// The terminal sessions a plan draws, answered by source name. A tape
/// compiles per prompt, so the question carries the prompt too; a cast's
/// answer ignores it. `None` plans an empty window, the way an unknown
/// image plans an empty box — the binary loads every session before it
/// plans, so only a library user planning without the sources sees one.
pub trait TerminalSources {
    fn session(&self, source: &str, prompt: &str) -> Option<&TerminalSession>;
}

/// Answers no session: every terminal plans an empty window.
pub struct NoTerminals;

impl TerminalSources for NoTerminals {
    fn session(&self, _source: &str, _prompt: &str) -> Option<&TerminalSession> {
        None
    }
}

/// The chart specs a plan draws, answered by source name. `None` plans an
/// empty chart, for the same reason.
pub trait ChartSources {
    fn chart(&self, source: &str) -> Option<&ChartSpec>;
}

/// Answers no spec: every chart plans empty.
pub struct NoCharts;

impl ChartSources for NoCharts {
    fn chart(&self, _source: &str) -> Option<&ChartSpec> {
        None
    }
}

/// Everything a planning pass consults besides the timeline: the pixel
/// size of each image, the terminal sessions, and the chart specs. The
/// adapters build one per command; [`NoImages`], [`NoTerminals`] and
/// [`NoCharts`] fill in what a caller has none of.
pub struct Inputs<'a> {
    pub images: &'a dyn ImageSizes,
    pub terminals: &'a dyn TerminalSources,
    pub charts: &'a dyn ChartSources,
}

impl Inputs<'_> {
    /// Inputs that answer nothing: exact for a timeline without images,
    /// terminals or charts, and the answer a library user gets until the
    /// sources are handed over.
    pub fn none() -> Inputs<'static> {
        Inputs {
            images: &NoImages,
            terminals: &NoTerminals,
            charts: &NoCharts,
        }
    }
}

/// The one problem that can stop a frame from being planned: a container
/// whose content does not fit it at the moment (`INPUT_LAYOUT` in the
/// binary, at the container's line). `container` is the container's place
/// in its scene, counting children depth-first; the message names the
/// scene, the container, the time and both numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutError {
    pub scene: String,
    pub time: f64,
    pub container: usize,
    pub message: String,
    pub hint: &'static str,
}

/// The draw operations for one moment: a frame of `width` by `height`
/// pixels, drawn from the background first and the operations in order.
#[derive(Debug, Clone)]
pub struct FramePlan {
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    /// The id of the scene that covers the planned moment.
    pub scene: String,
    /// The moment's time within that scene: the time minus the scene's start.
    pub scene_time: f64,
    pub background: Option<Background>,
    pub ops: Vec<DrawOp>,
}

/// One draw operation: a rectangle, a piece of text, an image, a terminal
/// window, a chart, or a container, later on top. The window and the chart
/// carry their whole geometry, which makes them the largest variants by
/// far; they stay unboxed because every frame passes them by reference.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum DrawOp {
    Rect(RectOp),
    Text(TextOp),
    Image(ImageOp),
    Terminal(TerminalOp),
    Chart(ChartOp),
    Container(ContainerOp),
}

/// One run of terminal text at its final place, with the style the session
/// gave it. `None` color is the window's default ink.
#[derive(Debug, Clone)]
pub struct TermSpan {
    pub x: f64,
    pub y: f64,
    pub text: String,
    pub color: Option<Color>,
    pub bold: bool,
    /// The font size in pixels, already scaled.
    pub size: f64,
}

/// A terminal window with everything it draws at its final place: the
/// chrome, the traffic-light dots, the optional title, the screen's
/// visible lines, and the cursor (when it sits inside the window and its
/// blink has it on). The item's own `scale` is already applied — a
/// terminal scales whole, content included, so the window never separates
/// from its text.
#[derive(Debug, Clone)]
pub struct TerminalOp {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub radius: f64,
    pub opacity: f64,
    pub chrome: Color,
    pub screen_bg: Color,
    /// The ink the session's `None`-colored spans draw in.
    pub screen_fg: Color,
    pub dot_colors: [Color; 3],
    /// The dots' centers and radius.
    pub dots: [(f64, f64, f64); 3],
    /// The title bar's height.
    pub chrome_h: f64,
    /// The screen area: its top-left and size, inside the window.
    pub screen: (f64, f64, f64, f64),
    pub title: Option<TextOp>,
    pub font: String,
    pub fallback: Vec<String>,
    pub line_height: f64,
    pub spans: Vec<TermSpan>,
    /// The cursor's rectangle, when the model's cursor sits inside the
    /// window and its blink has it on.
    pub cursor: Option<(f64, f64, f64, f64)>,
    pub cursor_color: Color,
}

/// One filled polygon and its color: the area under a chart line.
pub type AreaPoly = (Vec<(f64, f64)>, Color);

/// One stroked polyline: its points, color and width.
pub type LinePoly = (Vec<(f64, f64)>, Color, f64);

/// One grid line: its two ends, color and width.
pub type GridStroke = (f64, f64, f64, f64, Color, f64);

/// One ring sector: center, outer radius, hole radius, start, sweep, color.
pub type Sector = (f64, f64, f64, f64, f64, f64, Color);

/// A chart with its geometry at its reveal fraction, offset into the frame
/// and scaled by the item. The labels are full text ops, the shapes are in
/// final pixels.
#[derive(Debug, Clone)]
pub struct ChartOp {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub opacity: f64,
    pub bars: Vec<RectOp>,
    /// Filled polygons under the lines, in their series' colors.
    pub areas: Vec<AreaPoly>,
    /// Stroked polylines with their widths.
    pub polys: Vec<LinePoly>,
    /// Ring sectors: center, radii, start and sweep in radians, color.
    pub arcs: Vec<Sector>,
    pub grid: Vec<GridStroke>,
    pub labels: Vec<TextOp>,
}

/// A rectangle with its final geometry, paint and transform.
#[derive(Debug, Clone)]
pub struct RectOp {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub radius: f64,
    pub opacity: f64,
    pub scale: f64,
    pub rotation: f64,
    pub anchor: Anchor,
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
}

/// A piece of text with its final place, size and look.
#[derive(Debug, Clone)]
pub struct TextOp {
    pub x: f64,
    pub y: f64,
    pub opacity: f64,
    pub scale: f64,
    /// Degrees, clockwise, around the anchor.
    pub rotation: f64,
    pub anchor: Anchor,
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

impl TextOp {
    /// The measurement request the shared measurer answers: the words, the
    /// fonts, the size and the wrapping — every field of the item that can
    /// change its laid-out size, and none of the place, the paint or the
    /// drawing transform, which cannot.
    pub(crate) fn spec(&self) -> TextSpec {
        TextSpec {
            text: self.text.clone(),
            font: self.font.clone(),
            fallback: self.fallback.clone(),
            size: self.size,
            line_height: self.line_height,
            align: self.align,
            wrap_width: self.wrap_width,
            max_lines: self.max_lines,
        }
    }
}

impl TerminalOp {
    /// The anchor offset of the op's own top-left: zero, because a
    /// terminal's `x` and `y` already place its final top-left corner.
    pub(crate) fn anchor_factors(&self) -> (f64, f64) {
        (0.0, 0.0)
    }

    /// Moves the whole window and everything inside it.
    pub(crate) fn shift(&mut self, dx: f64, dy: f64) {
        self.x += dx;
        self.y += dy;
        let (sx, sy, sw, sh) = self.screen;
        self.screen = (sx + dx, sy + dy, sw, sh);
        for (cx, cy, r) in &mut self.dots {
            *cx += dx;
            *cy += dy;
            let _ = r;
        }
        for span in &mut self.spans {
            span.x += dx;
            span.y += dy;
        }
        if let Some(title) = &mut self.title {
            title.x += dx;
            title.y += dy;
        }
        if let Some((cx, cy, cw, ch)) = &mut self.cursor {
            *cx += dx;
            *cy += dy;
            let _ = (cw, ch);
        }
    }
}

impl ChartOp {
    /// The anchor offset of the op's own top-left: zero, because a chart's
    /// `x` and `y` already place its final top-left corner.
    pub(crate) fn anchor_factors(&self) -> (f64, f64) {
        (0.0, 0.0)
    }

    /// Moves the whole chart and everything inside it.
    pub(crate) fn shift(&mut self, dx: f64, dy: f64) {
        self.x += dx;
        self.y += dy;
        for bar in &mut self.bars {
            bar.x += dx;
            bar.y += dy;
        }
        for (points, _) in &mut self.areas {
            for point in points {
                point.0 += dx;
                point.1 += dy;
            }
        }
        for (points, _, _) in &mut self.polys {
            for point in points {
                point.0 += dx;
                point.1 += dy;
            }
        }
        for arc in &mut self.arcs {
            arc.0 += dx;
            arc.1 += dy;
        }
        for line in &mut self.grid {
            line.0 += dx;
            line.1 += dy;
            line.2 += dx;
            line.3 += dy;
        }
        for label in &mut self.labels {
            label.x += dx;
            label.y += dy;
        }
    }
}

/// Lifts a color toward white by `fraction` of the distance — the title
/// bar a window draws when the file names no chrome color.
fn lift(color: Color, fraction: f64) -> Color {
    let channel = |value: u8| -> u8 {
        (f64::from(value) + (255.0 - f64::from(value)) * fraction)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color::opaque(channel(color.r), channel(color.g), channel(color.b))
}

/// A container with its solved size, its background, and its children as
/// planned ops with absolute positions, in file order. The container's own
/// `scale` applies to its background only: the children are not scaled by
/// their container, and each carries the position its layout assigned it.
#[derive(Debug, Clone)]
pub struct ContainerOp {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub radius: f64,
    pub opacity: f64,
    pub scale: f64,
    pub anchor: Anchor,
    pub fill: Option<Fill>,
    pub ops: Vec<DrawOp>,
}

/// An image with its final box, look and fit. The pixel values are after the
/// frame's scale; the image's own `scale` and `rotation` pass through
/// unapplied, the way a rectangle's do. `source` is the path as written, the
/// key of the renderer's image cache. A 0x0 box means the image's size was
/// unknown: the adapter refuses it before rendering.
#[derive(Debug, Clone)]
pub struct ImageOp {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub opacity: f64,
    pub scale: f64,
    pub rotation: f64,
    pub anchor: Anchor,
    pub source: String,
    pub fit: Fit,
}

/// The draw operations at `time`: `None` when the time is outside the video,
/// otherwise the covering scene's background and one operation per item, in
/// file order. Tracks are evaluated at `time - scene.start`; percent values
/// become pixels, with `x` and `w` against the width and `y` and `h` against
/// the height (a percent radius against the width, the side it rounds).
/// `scale` multiplies every pixel value and the output size. An item's own
/// animated `scale` is passed through, not applied: the raster applies it
/// when it draws.
///
/// This entry point plans without a source of image sizes and with a
/// measurer that measures every text as 0×0, which is exact for a timeline
/// without containers: nothing there needs a measured size. It panics only
/// on a timeline with a container — a container's layout can overflow, and
/// a measured text of zero size would lay its container out wrong — so the
/// adapter plans container timelines through [`plan_with`], which reports
/// the problem instead.
pub fn plan(timeline: &Timeline, time: f64, scale: f64) -> Option<FramePlan> {
    struct ZeroMeasure;
    impl TextMeasurer for ZeroMeasure {
        fn measure(&mut self, _spec: &TextSpec) -> (f64, f64) {
            (0.0, 0.0)
        }
    }
    // A container needs the measurer and can overflow: refuse it here, so
    // the empty measurer never quietly plans one wrong.
    if timeline.scenes.iter().any(|scene| {
        scene
            .items
            .iter()
            .any(|item| matches!(item, Item::Container(_)))
    }) {
        panic!("plan() cannot lay out a container: call plan_with, which reports the layout error");
    }
    plan_with(timeline, time, scale, &Inputs::none(), &mut ZeroMeasure)
        .expect("a timeline without containers cannot fail to lay out")
}

/// [`plan`] with the pixel size of each image at hand — so the dimension
/// the file leaves unset can follow the image's aspect ratio — and a
/// measurer for the laid-out size of every text, which containers need.
/// `Ok(None)` when the time is outside the video; `Err` with the one
/// [`LayoutError`] that stopped the frame, reported at the first container
/// that cannot hold its content.
pub fn plan_with(
    timeline: &Timeline,
    time: f64,
    scale: f64,
    inputs: &Inputs,
    measurer: &mut dyn TextMeasurer,
) -> Result<Option<FramePlan>, LayoutError> {
    if !(0.0..timeline.duration()).contains(&time) {
        return Ok(None);
    }
    // The same scene lookup the frame schedule uses, so a segment's frames
    // are always planned with the scene the schedule assigned them to.
    let Some(scene_index) = crate::frames::scene_index_at(timeline, time) else {
        return Ok(None);
    };
    let scene = &timeline.scenes[scene_index];
    let t = time - scene.start;
    let width = f64::from(timeline.output.width);
    let height = f64::from(timeline.output.height);
    // The items are planned depth-first, children included, so an error can
    // name the container by its place in the scene.
    let mut planning = Planning {
        t,
        width,
        height,
        scale,
        inputs,
        measurer,
        scene: &scene.id,
        time,
        index: 0,
    };
    let mut ops = Vec::with_capacity(scene.items.len());
    for item in &scene.items {
        ops.push(planning.item(item)?);
    }
    Ok(Some(FramePlan {
        width: (width * scale).round() as u32,
        height: (height * scale).round() as u32,
        scale,
        scene: scene.id.clone(),
        scene_time: t,
        background: scene.background.clone(),
        ops,
    }))
}

/// The track's value at scene time `t`, as pixels for a whole of `whole`.
fn pixels(track: &Track, t: f64, whole: f64) -> f64 {
    let value = track.at(t);
    match track.unit {
        Unit::Pixels => value,
        Unit::Percent => value / 100.0 * whole,
    }
}

/// Everything one planning pass needs besides the item itself.
struct Planning<'a> {
    /// The moment's time within its scene: what the tracks evaluate at.
    t: f64,
    /// The output size in pixels, what the percents measure against.
    width: f64,
    height: f64,
    /// The frame scale, multiplying every pixel value.
    scale: f64,
    inputs: &'a Inputs<'a>,
    measurer: &'a mut dyn TextMeasurer,
    /// The scene's id, which a layout error names.
    scene: &'a str,
    /// The moment in the video, which a layout error names.
    time: f64,
    /// The depth-first place of the next item, children included.
    index: usize,
}

impl Planning<'_> {
    /// One item as a draw operation, its place in the scene counted.
    fn item(&mut self, item: &Item) -> Result<DrawOp, LayoutError> {
        match item {
            Item::Rect(rect) => {
                self.index += 1;
                Ok(DrawOp::Rect(self.rect(rect)))
            }
            Item::Text(text) => {
                self.index += 1;
                Ok(DrawOp::Text(self.text(text)))
            }
            Item::Image(image) => {
                self.index += 1;
                Ok(DrawOp::Image(self.image(image)))
            }
            Item::Terminal(terminal) => {
                self.index += 1;
                Ok(DrawOp::Terminal(self.terminal(terminal)))
            }
            Item::Chart(chart) => {
                self.index += 1;
                Ok(DrawOp::Chart(self.chart(chart)))
            }
            Item::Container(container) => {
                let layout = self.layout_container(container)?;
                let mut op = layout.op;
                // The container's own position places its anchor, as any
                // item's does; its children hang off the box's top-left,
                // which the solved size decides with the anchor.
                let x = pixels(&container.motion.x, self.t, self.width) * self.scale;
                let y = pixels(&container.motion.y, self.t, self.height) * self.scale;
                let (ax, ay) = container.motion.anchor.factors();
                let (dx, dy) = (x - op.w * ax, y - op.h * ay);
                shift_ops(&mut op.ops, dx, dy);
                op.x = x;
                op.y = y;
                Ok(DrawOp::Container(op))
            }
        }
    }

    fn rect(&self, rect: &Rect) -> RectOp {
        RectOp {
            x: pixels(&rect.motion.x, self.t, self.width) * self.scale,
            y: pixels(&rect.motion.y, self.t, self.height) * self.scale,
            w: pixels(&rect.w, self.t, self.width) * self.scale,
            h: pixels(&rect.h, self.t, self.height) * self.scale,
            radius: pixels(&rect.radius, self.t, self.width) * self.scale,
            opacity: rect.motion.opacity.at(self.t),
            scale: rect.motion.scale.at(self.t),
            rotation: rect.motion.rotation.at(self.t),
            anchor: rect.motion.anchor,
            fill: rect.fill.clone(),
            stroke: rect.stroke.as_ref().map(|stroke| Stroke {
                color: stroke.color,
                width: stroke.width * self.scale,
            }),
        }
    }

    fn text(&self, text: &Text) -> TextOp {
        TextOp {
            x: pixels(&text.motion.x, self.t, self.width) * self.scale,
            y: pixels(&text.motion.y, self.t, self.height) * self.scale,
            opacity: text.motion.opacity.at(self.t),
            scale: text.motion.scale.at(self.t),
            rotation: text.motion.rotation.at(self.t),
            anchor: text.motion.anchor,
            text: text.text.clone(),
            font: text.font.clone(),
            fallback: text.fallback.clone(),
            size: text.size * self.scale,
            line_height: text.line_height * self.scale,
            color: text.color,
            align: text.align,
            wrap_width: text.wrap_width.map(|wrap_width| wrap_width * self.scale),
            max_lines: text.max_lines,
        }
    }

    fn image(&self, image: &Image) -> ImageOp {
        // The size the file gives holds; the other follows the image's own
        // aspect. An image of unknown size plans an empty box either way.
        let (w, h) = match self.inputs.images.size(&image.path) {
            None => (0.0, 0.0),
            Some((source_w, source_h)) if source_w > 0 && source_h > 0 => {
                let given_w = image
                    .w
                    .as_ref()
                    .map(|track| pixels(track, self.t, self.width) * self.scale);
                let given_h = image
                    .h
                    .as_ref()
                    .map(|track| pixels(track, self.t, self.height) * self.scale);
                match (given_w, given_h) {
                    (Some(w), Some(h)) => (w, h),
                    (Some(w), None) => (w, w * f64::from(source_h) / f64::from(source_w)),
                    (None, Some(h)) => (h * f64::from(source_w) / f64::from(source_h), h),
                    (None, None) => (0.0, 0.0),
                }
            }
            Some(_) => (0.0, 0.0),
        };
        ImageOp {
            x: pixels(&image.motion.x, self.t, self.width) * self.scale,
            y: pixels(&image.motion.y, self.t, self.height) * self.scale,
            w,
            h,
            opacity: image.motion.opacity.at(self.t),
            scale: image.motion.scale.at(self.t),
            rotation: image.motion.rotation.at(self.t),
            anchor: image.motion.anchor,
            source: image.path.clone(),
            fit: image.fit,
        }
    }

    /// A terminal window: the session's screen at the moment, laid out in
    /// the item's box, the chrome around it, and the cursor if its blink
    /// has it on. The item's own `scale` applies to the whole window,
    /// content included, so the box and its text never separate. A session
    /// the sources do not carry plans an empty window — the binary loads
    /// every session before it plans, so only a library user sees one.
    fn terminal(&mut self, terminal: &Terminal) -> TerminalOp {
        let item_scale = terminal.motion.scale.at(self.t);
        let opacity = terminal.motion.opacity.at(self.t);
        let box_w = pixels(&terminal.w, self.t, self.width) * self.scale;
        let box_h = pixels(&terminal.h, self.t, self.height) * self.scale;
        let x = pixels(&terminal.motion.x, self.t, self.width) * self.scale;
        let y = pixels(&terminal.motion.y, self.t, self.height) * self.scale;
        let (ax, ay) = terminal.motion.anchor.factors();
        // The anchor point stays; the box grows around it by the item's
        // scale. `left`/`top` are the box's final top-left, and every other
        // coordinate below is final too.
        let left = x - box_w * item_scale * ax;
        let top = y - box_h * item_scale * ay;
        let final_w = box_w * item_scale;
        let final_h = box_h * item_scale;
        let radius = pixels(&terminal.radius, self.t, self.width) * self.scale * item_scale;
        let size = terminal.size * self.scale * item_scale;
        let line_height = terminal.line_height * size;
        let pad = size * 0.9;
        let chrome_h = size * 1.9;

        let session = self
            .inputs
            .terminals
            .session(&terminal.source, &terminal.prompt);
        let screen_bg = terminal
            .background
            .or(session.and_then(|session| session.background))
            .unwrap_or(Color::opaque(15, 17, 22));
        let screen_fg = terminal
            .foreground
            .or(session.and_then(|session| session.foreground))
            .unwrap_or(Color::opaque(240, 240, 245));
        let chrome = terminal.chrome.unwrap_or_else(|| lift(screen_bg, 0.12));
        let screen = (
            left + pad,
            top + chrome_h,
            (final_w - 2.0 * pad).max(0.0),
            (final_h - chrome_h - pad).max(0.0),
        );
        let dots = {
            let dot_r = size * 0.28;
            let first = left + pad + dot_r;
            let step = dot_r * 2.2;
            let cy = top + chrome_h / 2.0;
            [
                (first, cy, dot_r),
                (first + step, cy, dot_r),
                (first + 2.0 * step, cy, dot_r),
            ]
        };
        // The window title: the item's, else the recording's.
        let title = terminal
            .title
            .clone()
            .or_else(|| session.and_then(|session| session.title.clone()))
            .map(|text| {
                let spec = TextSpec {
                    text: text.clone(),
                    font: terminal.font.clone(),
                    fallback: terminal.fallback.clone(),
                    size: size * 0.95,
                    line_height: size * 1.15,
                    align: crate::raw::Align::Left,
                    wrap_width: None,
                    max_lines: None,
                };
                let (width, height) = self.measurer.measure(&spec);
                TextOp {
                    x: left + (final_w - width) / 2.0,
                    y: top + (chrome_h - height) / 2.0,
                    opacity,
                    scale: 1.0,
                    rotation: 0.0,
                    anchor: Anchor::TopLeft,
                    text,
                    font: terminal.font.clone(),
                    fallback: terminal.fallback.clone(),
                    size: size * 0.95,
                    line_height: size * 1.15,
                    color: screen_fg,
                    align: crate::raw::Align::Left,
                    wrap_width: None,
                    max_lines: None,
                }
            });

        // The monospaced advance width, from the measurer that draws.
        let unit = TextSpec {
            text: "0".repeat(32),
            font: terminal.font.clone(),
            fallback: terminal.fallback.clone(),
            size,
            line_height,
            align: crate::raw::Align::Left,
            wrap_width: None,
            max_lines: None,
        };
        let (unit_w, _) = self.measurer.measure(&unit);
        let char_w = unit_w / 32.0;
        let (sx, sy, sw, sh) = screen;
        let cols = if char_w > 0.0 {
            (sw / char_w).floor().max(0.0) as usize
        } else {
            0
        };
        let rows = if line_height > 0.0 {
            (sh / line_height).floor().max(0.0) as usize
        } else {
            0
        };

        let mut spans = Vec::new();
        let mut cursor = None;
        if let Some(session) = session {
            let at = session.screen_at(terminal.start + self.t);
            // The window shows the last lines that fit; the content starts
            // at the screen's top while the session is shorter than that.
            let first_visible = at.lines.len().saturating_sub(rows);
            for (index, line) in at.lines[first_visible..].iter().enumerate() {
                let mut col = 0usize;
                for span in &line.spans {
                    if col >= cols {
                        break;
                    }
                    let taken: String = span.text.chars().take(cols - col).collect();
                    spans.push(TermSpan {
                        x: sx + col as f64 * char_w,
                        y: sy + index as f64 * line_height,
                        text: taken,
                        color: span.color,
                        bold: span.bold,
                        size,
                    });
                    col += span.text.chars().count();
                }
            }
            // The cursor: on when the recording steadies it, when the item
            // holds it on (`cursor_blink = 0`), or on the even half of the
            // blink period.
            let steady = session.cursor_steady || terminal.cursor_blink == 0.0;
            let on = steady
                || terminal.cursor_blink > 0.0
                    && ((self.t / terminal.cursor_blink).floor() as u64) % 2 == 0;
            let row = at.cursor_row as isize - first_visible as isize;
            if on && cols > 0 && row >= 0 && (row as usize) < rows {
                cursor = Some((
                    sx + (at.cursor_col.min(cols)) as f64 * char_w,
                    sy + row as f64 * line_height,
                    char_w,
                    (line_height * 1.05).min(line_height),
                ));
            }
        }

        TerminalOp {
            x: left,
            y: top,
            w: final_w,
            h: final_h,
            radius,
            opacity,
            chrome,
            screen_bg,
            screen_fg,
            dot_colors: [
                Color::opaque(255, 95, 87),
                Color::opaque(254, 188, 46),
                Color::opaque(40, 200, 64),
            ],
            dots,
            chrome_h,
            screen,
            title,
            font: terminal.font.clone(),
            fallback: terminal.fallback.clone(),
            line_height,
            spans,
            cursor,
            cursor_color: screen_fg,
        }
    }

    /// A chart: the spec's geometry at the reveal fraction, laid out in the
    /// item's final box and offset into the frame. The item's own `scale`
    /// applies to the whole chart, labels included. A spec the sources do
    /// not carry plans an empty chart — the binary loads every spec before
    /// it plans, so only a library user sees one.
    fn chart(&mut self, chart: &Chart) -> ChartOp {
        let item_scale = chart.motion.scale.at(self.t);
        let opacity = chart.motion.opacity.at(self.t);
        let reveal = chart.reveal.at(self.t).clamp(0.0, 1.0);
        let box_w = pixels(&chart.w, self.t, self.width) * self.scale;
        let box_h = pixels(&chart.h, self.t, self.height) * self.scale;
        let x = pixels(&chart.motion.x, self.t, self.width) * self.scale;
        let y = pixels(&chart.motion.y, self.t, self.height) * self.scale;
        let (ax, ay) = chart.motion.anchor.factors();
        let left = x - box_w * item_scale * ax;
        let top = y - box_h * item_scale * ay;
        let final_w = box_w * item_scale;
        let final_h = box_h * item_scale;
        let empty = ChartOp {
            x: left,
            y: top,
            w: final_w,
            h: final_h,
            opacity,
            bars: Vec::new(),
            areas: Vec::new(),
            polys: Vec::new(),
            arcs: Vec::new(),
            grid: Vec::new(),
            labels: Vec::new(),
        };
        let Some(spec) = self.inputs.charts.chart(&chart.source) else {
            return empty;
        };
        let size = chart.size * self.scale * item_scale;
        let ink = chart.color.unwrap_or(Color::opaque(240, 240, 245));
        let grid = chart.grid.unwrap_or(Color::opaque(35, 42, 54));
        let font = chart.font.clone();
        let fallback = chart.fallback.clone();
        let measurer = &mut *self.measurer;
        let geometry = layout_chart(
            spec,
            reveal,
            final_w,
            final_h,
            ChartStyle {
                font_size: size,
                ink,
                grid,
            },
            &mut |text, size| {
                measurer
                    .measure(&TextSpec {
                        text: text.to_owned(),
                        font: font.clone(),
                        fallback: fallback.clone(),
                        size,
                        line_height: size * 1.2,
                        align: crate::raw::Align::Left,
                        wrap_width: None,
                        max_lines: None,
                    })
                    .0
            },
        );
        let offset = |points: Vec<(f64, f64)>| -> Vec<(f64, f64)> {
            points
                .into_iter()
                .map(|(px, py)| (px + left, py + top))
                .collect()
        };
        let bars = geometry
            .bars
            .into_iter()
            .map(|bar| RectOp {
                x: bar.x + left,
                y: bar.y + top,
                w: bar.w,
                h: bar.h,
                radius: 0.0,
                opacity,
                scale: 1.0,
                rotation: 0.0,
                anchor: Anchor::TopLeft,
                fill: Some(Fill::Solid(bar.color)),
                stroke: None,
            })
            .collect();
        let areas = geometry
            .areas
            .into_iter()
            .map(|poly| {
                // One translucent fill of the series' own color.
                let fill = Color {
                    a: 38,
                    ..poly.color
                };
                (offset(poly.points), fill)
            })
            .collect();
        let polys = geometry
            .polys
            .into_iter()
            .map(|poly| (offset(poly.points), poly.color, poly.width))
            .collect();
        let arcs = geometry
            .arcs
            .into_iter()
            .map(|arc| {
                (
                    arc.cx + left,
                    arc.cy + top,
                    arc.r,
                    arc.hole_r,
                    arc.start,
                    arc.sweep,
                    arc.color,
                )
            })
            .collect();
        let grid = geometry
            .grid
            .into_iter()
            .map(|line| {
                (
                    line.x1 + left,
                    line.y1 + top,
                    line.x2 + left,
                    line.y2 + top,
                    line.color,
                    line.width,
                )
            })
            .collect();
        let labels = geometry
            .labels
            .into_iter()
            .map(|label| TextOp {
                x: label.x + left,
                y: label.y + top,
                opacity,
                scale: 1.0,
                rotation: 0.0,
                anchor: Anchor::TopLeft,
                text: label.text,
                font: font.clone(),
                fallback: fallback.clone(),
                size: label.size,
                line_height: label.size * 1.2,
                color: label.color,
                align: crate::raw::Align::Left,
                wrap_width: None,
                max_lines: None,
            })
            .collect();
        ChartOp {
            x: left,
            y: top,
            w: final_w,
            h: final_h,
            opacity,
            bars,
            areas,
            polys,
            arcs,
            grid,
            labels,
        }
    }

    /// Lays one container out: the solved size of it, and an op whose x and
    /// y are zero and whose children sit relative to the container's
    /// top-left corner — the caller, which knows the container's position
    /// and anchor, shifts them into place. The first container that cannot
    /// hold its content stops the frame with its [`LayoutError`].
    fn layout_container(&mut self, container: &Container) -> Result<ContainerLayout, LayoutError> {
        let mine = self.index;
        self.index += 1;
        // Each child's size at this moment, and its op with a position the
        // solve is still to fill in.
        let mut sizes = Vec::with_capacity(container.items.len());
        let mut ops = Vec::with_capacity(container.items.len());
        for child in &container.items {
            match child {
                Item::Container(inner) => {
                    let layout = self.layout_container(inner)?;
                    sizes.push(layout.size);
                    ops.push(DrawOp::Container(layout.op));
                }
                Item::Rect(rect) => {
                    let op = self.rect(rect);
                    sizes.push(Size { w: op.w, h: op.h });
                    ops.push(DrawOp::Rect(op));
                }
                Item::Text(text) => {
                    let op = self.text(text);
                    let (w, h) = self.measurer.measure(&op.spec());
                    sizes.push(Size { w, h });
                    ops.push(DrawOp::Text(op));
                }
                Item::Image(image) => {
                    let op = self.image(image);
                    sizes.push(Size { w: op.w, h: op.h });
                    ops.push(DrawOp::Image(op));
                }
                Item::Terminal(terminal) => {
                    let op = self.terminal(terminal);
                    sizes.push(Size { w: op.w, h: op.h });
                    ops.push(DrawOp::Terminal(op));
                }
                Item::Chart(chart) => {
                    let op = self.chart(chart);
                    sizes.push(Size { w: op.w, h: op.h });
                    ops.push(DrawOp::Chart(op));
                }
            }
        }
        // The given w and h must reach solve as pixels: a percent needs the
        // output whole, which solve does not know.
        let keys = layout::Keys {
            axis: container.axis,
            gap: container.gap,
            padding: container.padding,
            align: container.align,
            w: container
                .w
                .as_ref()
                .map(|track| Track::constant(pixels(track, self.t, self.width))),
            h: container
                .h
                .as_ref()
                .map(|track| Track::constant(pixels(track, self.t, self.height))),
        };
        let solved =
            layout::solve(&keys, self.t, &sizes, self.scale).map_err(|overflow| LayoutError {
                scene: self.scene.to_owned(),
                time: self.time,
                container: mine,
                message: format!(
                    "scene \"{}\" item {} ({}): {} at t = {}",
                    self.scene,
                    mine,
                    container.axis.name(),
                    overflow.message,
                    layout::number(self.time)
                ),
                hint: layout::OVERFLOW_HINT,
            })?;
        // The solve answered one position per child; the loop below indexes
        // the three lists in parallel.
        debug_assert_eq!(solved.positions.len(), container.items.len());
        debug_assert_eq!(solved.positions.len(), sizes.len());
        debug_assert_eq!(solved.positions.len(), ops.len());
        // The children land in their cells. A child's own anchor keeps its
        // box on the cell and chooses what its scale and rotation pivot
        // around; a nested container's children shift with it.
        for (index, position) in solved.positions.iter().enumerate() {
            let size = sizes[index];
            match &mut ops[index] {
                DrawOp::Container(op) => {
                    let (ax, ay) = op.anchor.factors();
                    op.x = position.x + op.w * ax;
                    op.y = position.y + op.h * ay;
                    shift_ops(&mut op.ops, position.x, position.y);
                }
                DrawOp::Rect(op) => {
                    let (ax, ay) = op.anchor.factors();
                    op.x = position.x + size.w * ax;
                    op.y = position.y + size.h * ay;
                }
                DrawOp::Text(op) => {
                    let (ax, ay) = op.anchor.factors();
                    op.x = position.x + size.w * ax;
                    op.y = position.y + size.h * ay;
                }
                DrawOp::Image(op) => {
                    let (ax, ay) = op.anchor.factors();
                    op.x = position.x + size.w * ax;
                    op.y = position.y + size.h * ay;
                }
                DrawOp::Terminal(op) => {
                    // A terminal scales whole: its content is planned
                    // inside its final box already, so the container only
                    // moves the whole window.
                    let (ax, ay) = op.anchor_factors();
                    op.shift(position.x + size.w * ax, position.y + size.h * ay);
                }
                DrawOp::Chart(op) => {
                    let (ax, ay) = op.anchor_factors();
                    op.shift(position.x + size.w * ax, position.y + size.h * ay);
                }
            }
        }
        let op = ContainerOp {
            x: 0.0,
            y: 0.0,
            w: solved.size.w,
            h: solved.size.h,
            radius: pixels(&container.radius, self.t, self.width) * self.scale,
            opacity: container.motion.opacity.at(self.t),
            scale: container.motion.scale.at(self.t),
            anchor: container.motion.anchor,
            fill: container.fill.clone(),
            ops,
        };
        Ok(ContainerLayout {
            size: solved.size,
            op,
        })
    }
}

/// What laying one container out produced: its solved size, for the parent
/// that places it, and its op with the children still relative.
struct ContainerLayout {
    size: Size,
    op: ContainerOp,
}

/// Moves a subtree of planned ops by (dx, dy): the children of a container
/// are planned with absolute positions, so a container that moves moves
/// them whole.
fn shift_ops(ops: &mut [DrawOp], dx: f64, dy: f64) {
    for op in ops {
        match op {
            DrawOp::Rect(op) => {
                op.x += dx;
                op.y += dy;
            }
            DrawOp::Text(op) => {
                op.x += dx;
                op.y += dy;
            }
            DrawOp::Image(op) => {
                op.x += dx;
                op.y += dy;
            }
            DrawOp::Terminal(op) => op.shift(dx, dy),
            DrawOp::Chart(op) => op.shift(dx, dy),
            DrawOp::Container(op) => {
                op.x += dx;
                op.y += dy;
                shift_ops(&mut op.ops, dx, dy);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolved::resolve;
    use crate::{error, raw::RawTimeline, value::Anchor};

    // Two hashes: the colors `"#ff0000"` would end a one-hash raw string.
    const SOURCE: &str = r##"
[output]
width = 1000
height = 500
fps = 30

[fonts]
sans = "a.ttf"

[[scenes]]
id = "a"
duration = 1.0
background = "#000000"

[[scenes.items]]
type = "rect"
x = "10%"
y = 20
w = 100
h = 50
radius = 8
fill = "#ff0000"

[[scenes.items]]
type = "text"
text = "hi"
font = "sans"
size = 40
color = "#ffffff"
x = "50%"
y = "50%"
anchor = "center"

[[scenes]]
id = "b"
duration = 1.0

[[scenes.items]]
type = "rect"
x = 0
y = 0
w = 10
h = 10
fill = "#00ff00"
"##;

    fn timeline() -> Timeline {
        resolved(SOURCE)
    }

    fn resolved(text: &str) -> Timeline {
        let raw: RawTimeline = error::parse(text).unwrap();
        resolve(&raw, text).unwrap()
    }

    #[test]
    fn percent_values_resolve_against_the_output() {
        let plan = plan(&timeline(), 0.0, 1.0).unwrap();
        let DrawOp::Rect(rect) = &plan.ops[0] else {
            panic!("rect")
        };
        assert_eq!(rect.x, 100.0);
        assert_eq!(rect.y, 20.0);
    }

    #[test]
    fn the_percent_and_pixel_forms_of_one_rect_plan_alike() {
        // The same rect, written once in pixels and once in percents of the
        // 1000-wide output: the plans must be identical, geometry included.
        const PIXELS: &str = r##"
[output]
width = 1000
height = 500
fps = 30

[[scenes]]
id = "s"
duration = 1.0

[[scenes.items]]
type = "rect"
x = 100
y = 50
w = 200
h = 100
fill = "#ff0000"
"##;
        const PERCENTS: &str = r##"
[output]
width = 1000
height = 500
fps = 30

[[scenes]]
id = "s"
duration = 1.0

[[scenes.items]]
type = "rect"
x = "10%"
y = "10%"
w = "20%"
h = "20%"
fill = "#ff0000"
"##;
        let pixels = plan(&resolved(PIXELS), 0.5, 1.0).unwrap();
        let percents = plan(&resolved(PERCENTS), 0.5, 1.0).unwrap();
        let DrawOp::Rect(a) = &pixels.ops[0] else {
            panic!("rect")
        };
        let DrawOp::Rect(b) = &percents.ops[0] else {
            panic!("rect")
        };
        assert_eq!((a.x, a.w), (b.x, b.w));
        assert_eq!((a.y, a.h), (b.y, b.h));
        assert_eq!(a.fill, b.fill);
    }

    #[test]
    fn layers_keep_their_order() {
        let plan = plan(&timeline(), 0.0, 1.0).unwrap();
        assert!(matches!(plan.ops[0], DrawOp::Rect(_)));
        assert!(matches!(plan.ops[1], DrawOp::Text(_)));
    }

    #[test]
    fn a_plan_names_its_scene_and_scene_time() {
        let plan = plan(&timeline(), 0.0, 1.0).unwrap();
        assert_eq!(plan.scene, "a");
        assert_eq!(plan.scene_time, 0.0);
        let later = super::plan(&timeline(), 1.5, 1.0).unwrap();
        assert_eq!(later.scene, "b");
        assert_eq!(later.scene_time, 0.5);
    }

    #[test]
    fn the_plan_carries_the_scene_background() {
        let plan = plan(&timeline(), 0.0, 1.0).unwrap();
        assert!(matches!(
            plan.background,
            Some(Background::Fill(Fill::Solid(_)))
        ));
        let later = super::plan(&timeline(), 1.5, 1.0).unwrap();
        assert!(later.background.is_none());
    }

    #[test]
    fn time_selects_the_scene() {
        let plan = plan(&timeline(), 1.5, 1.0).unwrap();
        assert_eq!(plan.ops.len(), 1);
    }

    #[test]
    fn time_outside_the_video_gives_none() {
        assert!(plan(&timeline(), -0.1, 1.0).is_none());
        assert!(plan(&timeline(), 2.0, 1.0).is_none());
    }

    #[test]
    fn scale_multiplies_everything() {
        let plan = plan(&timeline(), 0.0, 0.25).unwrap();
        assert_eq!((plan.width, plan.height), (250, 125));
        let DrawOp::Text(text) = &plan.ops[1] else {
            panic!("text")
        };
        assert_eq!(text.x, 125.0);
        assert_eq!(text.size, 10.0);
    }

    #[test]
    fn text_passes_everything_through() {
        let plan = plan(&timeline(), 0.0, 1.0).unwrap();
        let DrawOp::Text(text) = &plan.ops[1] else {
            panic!("text")
        };
        assert_eq!(text.anchor, Anchor::Center);
        assert_eq!(text.color, Color::opaque(255, 255, 255));
        assert_eq!(text.x, 500.0);
        assert_eq!(text.y, 250.0);
    }

    // Two hashes: the colors `"#ff0000"` would end a one-hash raw string.
    const SCALED: &str = r##"
[output]
width = 200
height = 100
fps = 30

[fonts]
sans = "a.ttf"

[[scenes]]
id = "s"
duration = 1.0

[[scenes.items]]
type = "rect"
x = 0
y = 0
w = 100
h = 50
radius = "50%"
stroke = { color = "#ffffff", width = 4 }
scale = 2.0
fill = "#ff0000"

[[scenes.items]]
type = "text"
text = "a"
font = "sans"
size = 20
color = "#ffffff"
x = 0
y = 0
wrap_width = 40
"##;

    #[test]
    fn scale_multiplies_pixel_values_but_not_the_item_scale() {
        let plan = plan(&resolved(SCALED), 0.0, 0.5).unwrap();
        let DrawOp::Rect(rect) = &plan.ops[0] else {
            panic!("rect")
        };
        // A percent radius measures against the output width: 50% of 200 is
        // 100, times the frame scale 0.5.
        assert_eq!(rect.radius, 50.0);
        // The stroke width is a pixel value and scales with the frame.
        assert_eq!(rect.stroke.as_ref().unwrap().width, 2.0);
        // The item's own animated scale passes through unapplied.
        assert_eq!(rect.scale, 2.0);
        // So the geometry is not doubled: 100 pixels at frame scale 0.5.
        assert_eq!(rect.w, 50.0);
        let DrawOp::Text(text) = &plan.ops[1] else {
            panic!("text")
        };
        // The wrap width is a pixel value and scales with the frame.
        assert_eq!(text.wrap_width, Some(20.0));
    }

    // Two hashes: the colors `"#ff0000"` would end a one-hash raw string.
    const TINY: &str = r##"
[output]
width = 2
height = 2
fps = 30

[[scenes]]
id = "dot"
duration = 1.0
"##;

    #[test]
    fn a_scale_that_rounds_the_output_to_zero_gives_an_empty_plan() {
        // 2 * 0.24 rounds to 0: the planner is pure, so it reports the size
        // it was asked for, and the adapter must reject it before rendering.
        // `Renderer::render` asserts the plan is not empty.
        let empty = plan(&resolved(TINY), 0.5, 0.24).unwrap();
        assert!(empty.width == 0 || empty.height == 0);
        let safe = plan(&resolved(TINY), 0.5, 0.5).unwrap();
        assert_eq!((safe.width, safe.height), (1, 1));
    }

    #[test]
    fn the_scene_boundary_is_half_open() {
        // At exactly 1.0 s the first scene (two items) is over and the second
        // (one item, no background) has begun.
        let plan = plan(&timeline(), 1.0, 1.0).unwrap();
        assert_eq!(plan.ops.len(), 1);
        assert!(plan.background.is_none());
    }

    // The image tests. `Fixed` answers the pixel size of one source, the way
    // the renderer's cache would; `NoImages` answers none.
    struct Fixed;

    impl ImageSizes for Fixed {
        fn size(&self, source: &str) -> Option<(u32, u32)> {
            match source {
                "logo" => Some((4, 2)),
                _ => None,
            }
        }
    }

    /// Measures every text as 40×12: the size a container lays the text
    /// against, whatever the text says.
    struct FixedMeasurer;

    impl TextMeasurer for FixedMeasurer {
        fn measure(&mut self, _spec: &TextSpec) -> (f64, f64) {
            (40.0, 12.0)
        }
    }

    fn measured(text: &str, time: f64, scale: f64) -> Result<Option<FramePlan>, LayoutError> {
        plan_with(
            &resolved(text),
            time,
            scale,
            &Inputs::none(),
            &mut FixedMeasurer,
        )
    }

    /// Inputs whose images answer from `Fixed`, the sizes table the image
    /// tests plan against.
    fn fixed_inputs() -> Inputs<'static> {
        Inputs {
            images: &Fixed,
            terminals: &NoTerminals,
            charts: &NoCharts,
        }
    }

    // Two hashes: the colors `"#0f1116"` would end a one-hash raw string.
    const IMAGE_SOURCE: &str = r##"
[output]
width = 1000
height = 500
fps = 30

[[scenes]]
id = "s"
duration = 1.0

[[scenes.items]]
type = "image"
path = "logo"
x = 10
y = 20
h = 48
"##;

    #[test]
    fn an_image_plans_the_missing_dimension_from_the_source() {
        let plan = plan_with(
            &resolved(IMAGE_SOURCE),
            0.0,
            1.0,
            &fixed_inputs(),
            &mut FixedMeasurer,
        )
        .unwrap()
        .unwrap();
        let DrawOp::Image(image) = &plan.ops[0] else {
            panic!("image")
        };
        // A 4x2 source is twice as wide as it is tall: h = 48 gives w = 96.
        assert_eq!((image.w, image.h), (96.0, 48.0));
        assert_eq!((image.x, image.y), (10.0, 20.0));
        assert_eq!(image.source, "logo");
        assert_eq!(image.fit, Fit::Stretch);
    }

    #[test]
    fn a_percent_image_width_resolves_against_the_output_width() {
        let text = IMAGE_SOURCE.replace("h = 48", "w = \"20%\"");
        let plan = plan_with(
            &resolved(&text),
            0.0,
            1.0,
            &fixed_inputs(),
            &mut FixedMeasurer,
        )
        .unwrap()
        .unwrap();
        let DrawOp::Image(image) = &plan.ops[0] else {
            panic!("image")
        };
        // 20% of the 1000-wide output is 200; the height follows the aspect.
        assert_eq!((image.w, image.h), (200.0, 100.0));
    }

    #[test]
    fn an_image_of_unknown_size_plans_an_empty_box() {
        // No sizes source at hand, or a source the table does not know: the
        // box is 0x0 either way, so the adapter can refuse before rendering.
        let plan = plan_with(
            &resolved(IMAGE_SOURCE),
            0.0,
            1.0,
            &Inputs::none(),
            &mut FixedMeasurer,
        )
        .unwrap()
        .unwrap();
        let DrawOp::Image(image) = &plan.ops[0] else {
            panic!("image")
        };
        assert_eq!((image.w, image.h), (0.0, 0.0));
        let unknown = IMAGE_SOURCE.replace("path = \"logo\"", "path = \"missing\"");
        let plan = plan_with(
            &resolved(&unknown),
            0.0,
            1.0,
            &fixed_inputs(),
            &mut FixedMeasurer,
        )
        .unwrap()
        .unwrap();
        let DrawOp::Image(image) = &plan.ops[0] else {
            panic!("image")
        };
        assert_eq!((image.w, image.h), (0.0, 0.0));
    }

    #[test]
    fn a_background_image_is_carried_into_the_plan() {
        let text = IMAGE_SOURCE.replace(
            "id = \"s\"\nduration = 1.0",
            "id = \"s\"\nduration = 1.0\nbackground = { image = \"logo\", fit = \"cover\" }",
        );
        let plan = plan_with(
            &resolved(&text),
            0.0,
            1.0,
            &fixed_inputs(),
            &mut FixedMeasurer,
        )
        .unwrap()
        .unwrap();
        match &plan.background {
            Some(Background::Image { path, fit }) => {
                assert_eq!(path, "logo");
                assert_eq!(*fit, Fit::Cover);
            }
            other => panic!("an image background, got {other:?}"),
        }
    }

    #[test]
    fn a_frame_scale_multiplies_an_image_box() {
        let plan = plan_with(
            &resolved(IMAGE_SOURCE),
            0.0,
            0.5,
            &fixed_inputs(),
            &mut FixedMeasurer,
        )
        .unwrap()
        .unwrap();
        let DrawOp::Image(image) = &plan.ops[0] else {
            panic!("image")
        };
        // h = 48 at frame scale 0.5 is 24; the width follows the aspect.
        assert_eq!((image.w, image.h), (48.0, 24.0));
        assert_eq!((image.x, image.y), (5.0, 10.0));
    }

    // The container tests (design 12.3). A row of two rectangles at
    // (100, 200), the whole form the briefs plan against.
    const ROW_SOURCE: &str = r##"
[output]
width = 1000
height = 500
fps = 30

[fonts]
sans = "a.ttf"

[[scenes]]
id = "s"
duration = 2.0

[[scenes.items]]
type = "row"
x = 100
y = 200

  [[scenes.items.items]]
  type = "rect"
  w = 30
  h = 20
  fill = "#ff0000"

  [[scenes.items.items]]
  type = "rect"
  w = 10
  h = 50
  fill = "#00ff00"
"##;

    fn container_op(plan: &FramePlan) -> &ContainerOp {
        let DrawOp::Container(op) = &plan.ops[0] else {
            panic!("container")
        };
        op
    }

    fn child_op(op: &ContainerOp, index: usize) -> (f64, f64) {
        match &op.ops[index] {
            DrawOp::Rect(rect) => (rect.x, rect.y),
            DrawOp::Text(text) => (text.x, text.y),
            DrawOp::Image(image) => (image.x, image.y),
            // A terminal or a chart carries its final top-left on its own.
            DrawOp::Terminal(window) => (window.x, window.y),
            DrawOp::Chart(chart) => (chart.x, chart.y),
            DrawOp::Container(nested) => (nested.x, nested.y),
        }
    }

    #[test]
    fn a_container_plans_children_at_absolute_positions() {
        let plan = measured(ROW_SOURCE, 0.0, 1.0).unwrap().unwrap();
        let op = container_op(&plan);
        // 30 wide + 10 wide, as tall as the taller child.
        assert_eq!((op.x, op.y), (100.0, 200.0));
        assert_eq!((op.w, op.h), (40.0, 50.0));
        assert_eq!(op.anchor, Anchor::TopLeft);
        // The children carry the positions the layout assigned, relative to
        // the container: (0, 0) and (30, 0), shifted by (100, 200).
        assert_eq!(child_op(op, 0), (100.0, 200.0));
        assert_eq!(child_op(op, 1), (130.0, 200.0));
    }

    #[test]
    fn a_container_s_anchor_uses_the_solved_size() {
        let text = ROW_SOURCE.replace("y = 200", "y = 200\nanchor = \"center\"");
        let plan = measured(&text, 0.0, 1.0).unwrap().unwrap();
        let op = container_op(&plan);
        // The 40×50 box hangs centered on (100, 200): its top-left is 20
        // and 25 up and to the left, and the children start there.
        assert_eq!((op.x, op.y), (100.0, 200.0));
        assert_eq!(op.anchor, Anchor::Center);
        assert_eq!(child_op(op, 0), (80.0, 175.0));
        assert_eq!(child_op(op, 1), (110.0, 175.0));
    }

    #[test]
    fn a_child_s_animated_size_moves_its_neighbor() {
        // The first child grows from 10 to 30 between t = 0 and t = 1; the
        // keyframes sit behind the item's own keys, whole.
        let text = ROW_SOURCE.replace(
            "  w = 30\n  h = 20\n  fill = \"#ff0000\"",
            "  w = 30\n  h = 20\n  fill = \"#ff0000\"\n  [[scenes.items.items.keys]]\n  t = 0.0\n  w = 10\n  [[scenes.items.items.keys]]\n  t = 1.0\n  w = 30",
        );
        let early = measured(&text, 0.0, 1.0).unwrap().unwrap();
        let late = measured(&text, 1.0, 1.0).unwrap().unwrap();
        // The first child is 10 wide at t = 0 and 30 wide at t = 1; the
        // second child follows it.
        assert_eq!(child_op(container_op(&early), 1), (110.0, 200.0));
        assert_eq!(child_op(container_op(&late), 1), (130.0, 200.0));
    }

    #[test]
    fn a_child_s_scale_does_not_move_its_neighbor() {
        // A child's scale is a drawing transform: it doubles around the
        // child's anchor when drawn, but the layout sees the child at its
        // track size, and the neighbor stays where the layout put it.
        let text = ROW_SOURCE.replace(
            "  w = 30\n  h = 20\n  fill = \"#ff0000\"",
            "  w = 30\n  h = 20\n  scale = 2.0\n  fill = \"#ff0000\"",
        );
        let plan = measured(&text, 0.0, 1.0).unwrap().unwrap();
        let op = container_op(&plan);
        assert_eq!((op.w, op.h), (40.0, 50.0));
        assert_eq!(child_op(op, 1), (130.0, 200.0));
        let DrawOp::Rect(child) = &op.ops[0] else {
            panic!("rect child")
        };
        assert_eq!(child.scale, 2.0);
    }

    #[test]
    fn a_text_child_is_placed_at_its_measured_size() {
        let text = ROW_SOURCE.replace(
            "  [[scenes.items.items]]\n  type = \"rect\"\n  w = 10\n  h = 50\n  fill = \"#00ff00\"",
            "  [[scenes.items.items]]\n  type = \"text\"\n  text = \"hi\"\n  font = \"sans\"\n  size = 10\n  color = \"#ffffff\"",
        );
        let plan = measured(&text, 0.0, 1.0).unwrap().unwrap();
        let op = container_op(&plan);
        // The measurer says 40×12: the row is 30 + 40 wide and 20 tall, and
        // the text lands right after the rectangle, aligned to the start.
        assert_eq!((op.w, op.h), (70.0, 20.0));
        assert_eq!(child_op(op, 1), (130.0, 200.0));
        let DrawOp::Text(child) = &op.ops[1] else {
            panic!("text child")
        };
        assert_eq!(child.text, "hi");
    }

    #[test]
    fn a_nested_container_nests_the_ops() {
        let text = ROW_SOURCE.replace(
            "  [[scenes.items.items]]\n  type = \"rect\"\n  w = 10\n  h = 50\n  fill = \"#00ff00\"",
            "  [[scenes.items.items]]\n  type = \"column\"\n  [[scenes.items.items.items]]\n  type = \"rect\"\n  w = 10\n  h = 50\n  fill = \"#00ff00\"",
        );
        let plan = measured(&text, 0.0, 1.0).unwrap().unwrap();
        let op = container_op(&plan);
        let DrawOp::Container(nested) = &op.ops[1] else {
            panic!("nested container")
        };
        // The inner column is 10×50 at (130, 200), and its own child hangs
        // at its top-left.
        assert_eq!((nested.x, nested.y), (130.0, 200.0));
        assert_eq!((nested.w, nested.h), (10.0, 50.0));
        assert_eq!(child_op(nested, 0), (130.0, 200.0));
    }

    #[test]
    fn a_frame_scale_scales_a_container_and_its_children() {
        let plan = measured(ROW_SOURCE, 0.0, 0.5).unwrap().unwrap();
        let op = container_op(&plan);
        // The frame scale halves every pixel value, the container's size
        // included.
        assert_eq!((op.x, op.y), (50.0, 100.0));
        assert_eq!((op.w, op.h), (20.0, 25.0));
        assert_eq!(child_op(op, 0), (50.0, 100.0));
        assert_eq!(child_op(op, 1), (65.0, 100.0));
    }

    #[test]
    fn a_percent_container_width_measures_against_the_output() {
        // w = "80%" of the 1000-wide output is 800; the frame scale halves
        // it like any pixel value, and the halved children fit inside it.
        let text = ROW_SOURCE
            .replace("y = 200", "y = 200\nw = \"80%\"")
            .replace(
                "  type = \"rect\"\n  w = 10\n  h = 50\n  fill = \"#00ff00\"",
                "  type = \"rect\"\n  w = 600\n  h = 50\n  fill = \"#00ff00\"",
            );
        let plan = measured(&text, 0.0, 0.5).unwrap().unwrap();
        let op = container_op(&plan);
        assert_eq!(op.w, 400.0);
        assert_eq!(op.h, 25.0);
        // The children, halved to 15 and 300 wide, start at the container's
        // scaled corner (50, 100) and run left to right.
        assert_eq!(child_op(op, 0), (50.0, 100.0));
        assert_eq!(child_op(op, 1), (65.0, 100.0));
    }

    #[test]
    fn a_fractional_scale_shrinks_the_gap_and_the_padding_too() {
        // A row at (100, 100) with a gap of 10 and a padding of 16 around
        // the two rectangles: at a quarter scale the children are 7.5 and
        // 2.5 wide, the gap is 2.5 and the padding 4 — the first child sits
        // at 100·0.25 + 16·0.25, the second 10·0.25 further, and the whole
        // container is 0.25 of its size at scale 1 (design 4, `--scale`).
        let text = ROW_SOURCE.replace(
            "x = 100\ny = 200",
            "x = 100\ny = 100\ngap = 10\npadding = 16",
        );
        let whole = measured(&text, 0.0, 1.0).unwrap().unwrap();
        let op = container_op(&whole);
        assert_eq!((op.x, op.y), (100.0, 100.0));
        assert_eq!((op.w, op.h), (82.0, 82.0));
        assert_eq!(child_op(op, 0), (116.0, 116.0));
        assert_eq!(child_op(op, 1), (156.0, 116.0));
        let quarter = measured(&text, 0.0, 0.25).unwrap().unwrap();
        let op = container_op(&quarter);
        assert_eq!((op.x, op.y), (25.0, 25.0));
        assert_eq!((op.w, op.h), (20.5, 20.5));
        assert_eq!(child_op(op, 0), (29.0, 29.0));
        assert_eq!(child_op(op, 1), (39.0, 29.0));
    }

    #[test]
    fn the_layout_error_prints_the_time_rounded() {
        // 0.1 + 0.2 is 0.30000000000000004 in floats; a message must not
        // carry that into the world an agent reads.
        let text = ROW_SOURCE.replace("x = 100\ny = 200", "x = 100\ny = 200\nw = 20");
        let error = measured(&text, 0.1 + 0.2, 1.0).unwrap_err();
        assert!(error.message.contains("at t = 0.3"), "{}", error.message);
        assert!(!error.message.contains("0000000004"), "{}", error.message);
    }

    #[test]
    fn content_that_does_not_fit_is_one_layout_error() {
        let text = ROW_SOURCE.replace("x = 100\ny = 200", "x = 100\ny = 200\nw = 20");
        let error = measured(&text, 1.5, 1.0).unwrap_err();
        assert_eq!(error.scene, "s");
        assert_eq!(error.time, 1.5);
        assert_eq!(error.container, 0);
        assert_eq!(error.hint, layout::OVERFLOW_HINT);
        // The message names the scene, the container, the time and both
        // numbers: the content of 40 px against the given 20 px.
        assert!(
            error.message.contains("scene \"s\" item 0 (row)"),
            "{}",
            error.message
        );
        assert!(error.message.contains("40"), "{}", error.message);
        assert!(error.message.contains("20"), "{}", error.message);
        assert!(error.message.contains("t = 1.5"), "{}", error.message);
    }

    #[test]
    fn an_overflow_in_a_nested_container_names_the_nested_one() {
        // The row is fine; the column inside it is given 10 px and holds 20.
        let text = ROW_SOURCE.replace(
            "  type = \"rect\"\n  w = 10\n  h = 50\n  fill = \"#00ff00\"",
            "  type = \"column\"\n  h = 10\n  [[scenes.items.items.items]]\n  type = \"rect\"\n  w = 10\n  h = 20\n  fill = \"#00ff00\"",
        );
        let error = measured(&text, 0.0, 1.0).unwrap_err();
        // Depth-first the column is the second item of the scene.
        assert_eq!(error.container, 1, "{}", error.message);
        assert!(
            error.message.contains("item 1 (column)"),
            "{}",
            error.message
        );
    }

    #[test]
    fn a_time_outside_the_video_is_ok_none() {
        assert!(measured(ROW_SOURCE, 2.0, 1.0).unwrap().is_none());
        assert!(measured(ROW_SOURCE, -0.1, 1.0).unwrap().is_none());
    }

    #[test]
    #[should_panic = "plan() cannot lay out a container"]
    fn plan_panics_on_a_timeline_with_a_container() {
        let _ = plan(&resolved(ROW_SOURCE), 0.0, 1.0);
    }

    #[test]
    fn plan_still_plans_a_timeline_without_containers() {
        let plan = plan(&timeline(), 0.0, 1.0).unwrap();
        assert!(matches!(plan.ops[0], DrawOp::Rect(_)));
        assert!(matches!(plan.ops[1], DrawOp::Text(_)));
    }
}
