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

use crate::color::Color;
use crate::layout::{self, Size};
use crate::raw::{Align, Fit};
use crate::resolved::{Background, Container, Fill, Image, Item, Rect, Stroke, Text, Timeline};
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

/// One draw operation: a rectangle, a piece of text, an image or a
/// container, later on top.
#[derive(Debug, Clone)]
pub enum DrawOp {
    Rect(RectOp),
    Text(TextOp),
    Image(ImageOp),
    Container(ContainerOp),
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
    plan_with(timeline, time, scale, &NoImages, &mut ZeroMeasure)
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
    images: &dyn ImageSizes,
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
        images,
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
    images: &'a dyn ImageSizes,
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
        let (w, h) = match self.images.size(&image.path) {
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
        plan_with(&resolved(text), time, scale, &NoImages, &mut FixedMeasurer)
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
            &Fixed,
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
        let plan = plan_with(&resolved(&text), 0.0, 1.0, &Fixed, &mut FixedMeasurer)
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
            &NoImages,
            &mut FixedMeasurer,
        )
        .unwrap()
        .unwrap();
        let DrawOp::Image(image) = &plan.ops[0] else {
            panic!("image")
        };
        assert_eq!((image.w, image.h), (0.0, 0.0));
        let unknown = IMAGE_SOURCE.replace("path = \"logo\"", "path = \"missing\"");
        let plan = plan_with(&resolved(&unknown), 0.0, 1.0, &Fixed, &mut FixedMeasurer)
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
        let plan = plan_with(&resolved(&text), 0.0, 1.0, &Fixed, &mut FixedMeasurer)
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
            &Fixed,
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
