//! Draws the planned operations into a pixel buffer.
//!
//! The renderer is built once from the fonts the timeline names and never
//! looks at the system's fonts, so the same plan and the same fonts draw
//! byte-identical pixels.

use std::collections::HashMap;

use cosmic_text::{SwashContent, SwashImage};
use tiny_skia::{
    Color as SkColor, ColorU8, FillRule, LineCap, LineJoin, LinearGradient, Paint, Path,
    PathBuilder, Pixmap, Point, PremultipliedColorU8, Rect, Shader, SpreadMode, Stroke, Transform,
};

use layout_core::{TextSystem, laid_size};

use crate::plan::{
    ChartOp, ContainerOp, DrawOp, FramePlan, ImageOp, ImageSizes, RectOp, TermSpan, TerminalOp,
    TextMeasurer, TextOp, TextSpec,
};
use crate::raw::Fit;
use crate::resolved::{Background, Fill};
use crate::value::Anchor;
use crate::{Color, Gradient};

/// How far a circle bulges on a quarter turn, as a cubic curve's handle
/// length against the radius.
const KAPPA: f32 = 0.5522848;

#[cfg(test)]
thread_local! {
    /// How many decodes this test thread has run: the test that pins the
    /// decode-once guarantee counts them.
    static DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn decodes() -> usize {
    DECODES.with(|decodes| decodes.get())
}

/// The pixel size of an encoded image, read from its header: a PNG or a
/// JPEG. `None` for bytes in any other form, so the binary can reject a
/// file before it renders, and `reel validate` can reject it without
/// rendering at all.
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// The pixels of an encoded image: a PNG or a JPEG, decoded to RGBA8 and
/// stored premultiplied, the form the pixmap draws in. Decoding is
/// deterministic for the same bytes.
fn decode_image(bytes: &[u8]) -> Option<Pixmap> {
    let decoded = image::load_from_memory(bytes).ok()?;
    let mut pixmap = Pixmap::new(decoded.width(), decoded.height())?;
    let rgba = decoded.to_rgba8().into_raw();
    let pixels = pixmap.pixels_mut();
    for (index, source) in rgba.chunks_exact(4).enumerate() {
        pixels[index] =
            ColorU8::from_rgba(source[0], source[1], source[2], source[3]).premultiply();
    }
    #[cfg(test)]
    DECODES.with(|decodes| decodes.set(decodes.get() + 1));
    Some(pixmap)
}

/// Draws the planned operations into a fresh pixel buffer, in order, later
/// on top.
///
/// The fonts live in the shared [`TextSystem`] of `layout-core`, built from
/// the timeline's files alone; this struct holds the images and the drawing.
#[derive(Debug)]
pub struct Renderer {
    /// The closed font database, the shaper and the glyph cache.
    text: TextSystem,
    /// The decoded images, keyed by the source name: the path as written in
    /// the timeline, after variable substitution. Each distinct source is
    /// decoded once per process and reused for every frame.
    images: HashMap<String, Pixmap>,
}

// The family-name probe is layout-core's, shared with artboard; it stays
// reachable here, where the binary and the tests read it.
pub use layout_core::font_family_name;

/// The renderer answers the planner's size question from its cache, so the
/// dimension an image leaves unset can follow the image's aspect ratio.
impl ImageSizes for Renderer {
    fn size(&self, source: &str) -> Option<(u32, u32)> {
        self.images
            .get(source)
            .map(|pixmap| (pixmap.width(), pixmap.height()))
    }
}

impl Renderer {
    /// A renderer that knows only the given fonts, by name. Every font that
    /// is not a font is reported by its name.
    pub fn new(fonts: Vec<(String, Vec<u8>)>) -> Result<Self, Vec<(String, String)>> {
        Ok(Self {
            text: TextSystem::new(fonts)?,
            images: HashMap::new(),
        })
    }

    /// Decodes the image bytes into the cache, keyed by the source name: the
    /// path as written in the timeline, after variable substitution. Loading
    /// a source again replaces its pixels. Every source that is not a PNG or
    /// a JPEG is reported by its name; the sources that decode stay cached
    /// either way.
    pub fn load_images(
        &mut self,
        images: Vec<(String, Vec<u8>)>,
    ) -> Result<(), Vec<(String, String)>> {
        let mut failures = Vec::new();
        for (source, bytes) in images {
            match decode_image(&bytes) {
                Some(pixmap) => {
                    self.images.insert(source, pixmap);
                }
                None => failures.push((source, "not a PNG or a JPEG".to_string())),
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures)
        }
    }

    /// A snapshot of every cached image's pixel size, keyed by its source
    /// name. Planning asks the sizes through [`ImageSizes`] while the text
    /// measurer holds the renderer mutably, so the adapter snapshots them
    /// and the two borrow the renderer separately.
    pub fn image_sizes(&self) -> HashMap<String, (u32, u32)> {
        self.images
            .iter()
            .map(|(source, pixmap)| (source.clone(), (pixmap.width(), pixmap.height())))
            .collect()
    }

    /// The names the timeline gave its fonts, in alphabetical order. The
    /// contact sheet labels its tiles with the first of them (design 12.2).
    pub fn font_names(&self) -> Vec<String> {
        self.text.font_names()
    }

    /// The plan drawn into a pixmap of the plan's size, on the plan's
    /// background (black when it has none).
    ///
    /// The plan must not be empty: `width` and `height` must each be at
    /// least 1, and there is no picture of an empty frame to return. `plan`
    /// produces an empty one only when the scale rounds the output size
    /// down to zero, and the adapter must reject that before calling here —
    /// the `reel` binary reports it as an input error naming `--scale`. A
    /// debug build asserts; a release build panics on the impossible size.
    pub fn render(&mut self, plan: &FramePlan) -> Pixmap {
        debug_assert!(
            plan.width > 0 && plan.height > 0,
            "an empty plan must not be passed to render: reject the scale that rounds the frame to zero before rendering"
        );
        let mut pixmap = Pixmap::new(plan.width, plan.height).expect("frame size is not empty");
        match &plan.background {
            Some(Background::Fill(Fill::Solid(color))) => pixmap.fill(sk_color(*color, 1.0)),
            Some(Background::Fill(Fill::Gradient(gradient))) => {
                if let Some(shader) = gradient_shader(
                    gradient,
                    0.0,
                    0.0,
                    plan.width as f32,
                    plan.height as f32,
                    1.0,
                ) {
                    let paint = Paint {
                        shader,
                        anti_alias: true,
                        ..Paint::default()
                    };
                    pixmap.fill_rect(
                        Rect::from_xywh(0.0, 0.0, plan.width as f32, plan.height as f32)
                            .expect("frame size is not empty"),
                        &paint,
                        Transform::identity(),
                        None,
                    );
                }
            }
            // A background image covers the frame by its fit. A source whose
            // pixels were never loaded leaves the black frame: the same
            // answer text with no registered font gives.
            Some(Background::Image { path, fit }) => {
                pixmap.fill(SkColor::BLACK);
                if let Some(image) = self.images.get(path) {
                    draw_background_image(&mut pixmap, image, *fit);
                }
            }
            None => pixmap.fill(SkColor::BLACK),
        }
        for op in &plan.ops {
            self.draw_op(&mut pixmap, op);
        }
        pixmap
    }

    /// One operation, drawn in order — later on top. A container draws its
    /// background first and then its children, so the whole subtree lands
    /// between its neighbors. Crate-visible so the contact sheet draws its
    /// labels over the finished tiles.
    pub(crate) fn draw_op(&mut self, pixmap: &mut Pixmap, op: &DrawOp) {
        match op {
            DrawOp::Rect(rect) => draw_rect(pixmap, rect),
            DrawOp::Text(text) => self.draw_text(pixmap, text),
            DrawOp::Image(image) => self.draw_image(pixmap, image),
            DrawOp::Terminal(terminal) => self.draw_terminal(pixmap, terminal),
            DrawOp::Chart(chart) => self.draw_chart(pixmap, chart),
            DrawOp::Container(container) => self.draw_container(pixmap, container),
        }
    }

    /// One terminal window: the chrome, the dots, the title, the screen,
    /// the visible lines, the cursor — everything at its final place, the
    /// item's scale already applied by the planner. Everything shares the
    /// window's opacity.
    fn draw_terminal(&mut self, pixmap: &mut Pixmap, op: &TerminalOp) {
        if op.opacity <= 0.0 {
            return;
        }
        // The window: the chrome fills the whole box; the screen area sits
        // inside it.
        if let Some(path) = rect_path(
            op.x as f32,
            op.y as f32,
            op.w as f32,
            op.h as f32,
            op.radius as f32,
        ) {
            fill_path(
                pixmap,
                &path,
                Some(&Fill::Solid(op.chrome)),
                op.opacity,
                (op.x, op.y, op.w, op.h),
                Transform::identity(),
            );
        }
        let (sx, sy, sw, sh) = op.screen;
        if let Some(path) = rect_path(sx as f32, sy as f32, sw as f32, sh as f32, 0.0) {
            fill_path(
                pixmap,
                &path,
                Some(&Fill::Solid(op.screen_bg)),
                op.opacity,
                (sx, sy, sw, sh),
                Transform::identity(),
            );
        }
        for (index, (cx, cy, r)) in op.dots.iter().enumerate() {
            if let Some(path) = circle_path(*cx as f32, *cy as f32, *r as f32) {
                let paint = Paint {
                    anti_alias: true,
                    shader: Shader::SolidColor(sk_color(
                        op.dot_colors
                            .get(index)
                            .copied()
                            .unwrap_or(op.dot_colors[0]),
                        op.opacity,
                    )),
                    ..Paint::default()
                };
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        if let Some(title) = &op.title {
            self.draw_text(pixmap, title);
        }
        for span in &op.spans {
            let text = self.span_text(op, span);
            self.draw_text(pixmap, &text);
            if span.bold {
                // Faux bold: the same glyphs again, one step right —
                // deterministic, and visible on every face the timeline
                // names.
                let mut heavier = text.clone();
                heavier.x += (span.size * 0.05).max(0.5);
                self.draw_text(pixmap, &heavier);
            }
        }
        if let Some((cx, cy, cw, ch)) = op.cursor
            && let Some(path) = rect_path(cx as f32, cy as f32, cw as f32, ch as f32, 0.0)
        {
            fill_path(
                pixmap,
                &path,
                Some(&Fill::Solid(op.cursor_color)),
                op.opacity * 0.55,
                (cx, cy, cw, ch),
                Transform::identity(),
            );
        }
    }

    /// One span as the text op it draws as: the window's font, the span's
    /// own size, the span's color or the window's default ink.
    fn span_text(&self, op: &TerminalOp, span: &TermSpan) -> TextOp {
        TextOp {
            x: span.x,
            y: span.y,
            opacity: op.opacity,
            scale: 1.0,
            rotation: 0.0,
            anchor: Anchor::TopLeft,
            text: span.text.clone(),
            font: op.font.clone(),
            fallback: op.fallback.clone(),
            size: span.size,
            line_height: span.size * 1.2,
            color: span.color.unwrap_or(op.screen_fg),
            align: crate::raw::Align::Left,
            wrap_width: None,
            max_lines: None,
        }
    }

    /// One chart: the grid, the areas, the bars, the ring, the lines and
    /// the labels, in that order — everything under the item's opacity.
    fn draw_chart(&mut self, pixmap: &mut Pixmap, op: &ChartOp) {
        if op.opacity <= 0.0 {
            return;
        }
        for (x1, y1, x2, y2, color, width) in &op.grid {
            let mut builder = PathBuilder::new();
            builder.move_to(*x1 as f32, *y1 as f32);
            builder.line_to(*x2 as f32, *y2 as f32);
            if let Some(path) = builder.finish() {
                stroke_path(pixmap, &path, *color, *width, op.opacity, LineCap::Butt);
            }
        }
        for (points, color) in &op.areas {
            let mut builder = PathBuilder::new();
            let mut first = true;
            for (x, y) in points {
                if first {
                    builder.move_to(*x as f32, *y as f32);
                    first = false;
                } else {
                    builder.line_to(*x as f32, *y as f32);
                }
            }
            if let Some(path) = builder.finish() {
                fill_path(
                    pixmap,
                    &path,
                    Some(&Fill::Solid(*color)),
                    op.opacity,
                    (op.x, op.y, op.w, op.h),
                    Transform::identity(),
                );
            }
        }
        for bar in &op.bars {
            draw_rect(pixmap, bar);
        }
        for (cx, cy, r, hole_r, start, sweep, color) in &op.arcs {
            if let Some(path) = arc_path(
                *cx as f32,
                *cy as f32,
                *r as f32,
                *hole_r as f32,
                *start as f32,
                *sweep as f32,
            ) {
                fill_path(
                    pixmap,
                    &path,
                    Some(&Fill::Solid(*color)),
                    op.opacity,
                    (op.x, op.y, op.w, op.h),
                    Transform::identity(),
                );
            }
        }
        for (points, color, width) in &op.polys {
            let mut builder = PathBuilder::new();
            let mut first = true;
            for (x, y) in points {
                if first {
                    builder.move_to(*x as f32, *y as f32);
                    first = false;
                } else {
                    builder.line_to(*x as f32, *y as f32);
                }
            }
            if let Some(path) = builder.finish() {
                stroke_path(pixmap, &path, *color, *width, op.opacity, LineCap::Round);
            }
        }
        for label in &op.labels {
            self.draw_text(pixmap, label);
        }
    }
}

/// Where an item sits: the point of its box's top-left on the canvas, and
/// the transform that its own `scale` and `rotation` apply around the
/// anchor point. The rectangle path and the image path share this, so an
/// image's anchor, scale and rotation behave exactly as a rectangle's.
fn placement(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    scale: f64,
    rotation: f64,
    anchor: Anchor,
) -> (f64, f64, Transform) {
    let (ax, ay) = anchor.factors();
    // The anchor is the point of the item that `x` and `y` place, on the
    // canvas: the box is laid out from it, and scaling and turning pivot
    // around it.
    let (cx, cy) = (x as f32, y as f32);
    let left = x - w * ax;
    let top = y - h * ay;
    let transform = Transform::from_translate(-cx, -cy)
        .post_scale(scale as f32, scale as f32)
        .post_rotate(rotation as f32)
        .post_translate(cx, cy);
    (left, top, transform)
}

fn draw_rect(pixmap: &mut Pixmap, op: &RectOp) {
    let (left, top, transform) =
        placement(op.x, op.y, op.w, op.h, op.scale, op.rotation, op.anchor);
    let path = rect_path(
        left as f32,
        top as f32,
        op.w as f32,
        op.h as f32,
        op.radius as f32,
    );
    let Some(path) = path else {
        return;
    };
    fill_path(
        pixmap,
        &path,
        op.fill.as_ref(),
        op.opacity,
        (left, top, op.w, op.h),
        transform,
    );
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    if let Some(stroke) = &op.stroke {
        paint.shader = Shader::SolidColor(sk_color(stroke.color, op.opacity));
        let stroke = Stroke {
            width: stroke.width as f32,
            miter_limit: 4.0,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Miter,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, transform, None);
    }
}

/// Fills `path` with the item's fill under its opacity and transform: the
/// one shape both a rectangle and a container's background take.
fn fill_path(
    pixmap: &mut Pixmap,
    path: &Path,
    fill: Option<&Fill>,
    opacity: f64,
    place: (f64, f64, f64, f64),
    transform: Transform,
) {
    if let Some(shader) = fill_shader(fill, opacity, place) {
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        pixmap.fill_path(path, &paint, FillRule::Winding, transform, None);
    }
}

impl Renderer {
    /// One container: its background — fill and radius, with its own
    /// opacity, scale and anchor, exactly like a rectangle's — and then its
    /// children in order, each an ordinary op at the absolute position the
    /// planner assigned it. The container's own `scale` applies to the
    /// background only: the children are not scaled by their container.
    fn draw_container(&mut self, pixmap: &mut Pixmap, op: &ContainerOp) {
        let (left, top, transform) = placement(op.x, op.y, op.w, op.h, op.scale, 0.0, op.anchor);
        if let Some(path) = rect_path(
            left as f32,
            top as f32,
            op.w as f32,
            op.h as f32,
            op.radius as f32,
        ) {
            fill_path(
                pixmap,
                &path,
                op.fill.as_ref(),
                op.opacity,
                (left, top, op.w, op.h),
                transform,
            );
        }
        for child in &op.ops {
            self.draw_op(pixmap, child);
        }
    }
}

impl Renderer {
    /// One image over its box: the fit's rectangles, then the same transform
    /// a rectangle's fill takes.
    fn draw_image(&mut self, pixmap: &mut Pixmap, op: &ImageOp) {
        let Some(image) = self.images.get(&op.source) else {
            // The pixels were never loaded: nothing can be drawn, the same
            // way text with no registered font draws nothing.
            return;
        };
        draw_image_pixels(pixmap, image, op);
    }
}

/// A rectangle as its x, y, w and h.
type Box4 = (f64, f64, f64, f64);

/// The fit's two rectangles (design 12.1): where the image lands inside the
/// box, and which piece of the image fills it, both measured from the box's
/// top-left and the image's top-left. `stretch` maps the whole image onto
/// the whole box; `contain` scales to fit inside, centered; `cover` scales
/// to cover and crops the overflow, centered.
fn fit_rects(box_w: f64, box_h: f64, image_w: f64, image_h: f64, fit: Fit) -> (Box4, Box4) {
    match fit {
        Fit::Stretch => ((0.0, 0.0, box_w, box_h), (0.0, 0.0, image_w, image_h)),
        Fit::Contain => {
            let factor = (box_w / image_w).min(box_h / image_h);
            let (w, h) = (image_w * factor, image_h * factor);
            let dest = ((box_w - w) / 2.0, (box_h - h) / 2.0, w, h);
            let source = (0.0, 0.0, image_w, image_h);
            (dest, source)
        }
        Fit::Cover => {
            let factor = (box_w / image_w).max(box_h / image_h);
            let (w, h) = ((box_w / factor).min(image_w), (box_h / factor).min(image_h));
            let dest = (0.0, 0.0, box_w, box_h);
            let source = ((image_w - w) / 2.0, (image_h - h) / 2.0, w, h);
            (dest, source)
        }
    }
}

/// One image drawn over its box: the fit's rectangles, then the item
/// transform.
fn draw_image_pixels(pixmap: &mut Pixmap, image: &Pixmap, op: &ImageOp) {
    let image_w = f64::from(image.width());
    let image_h = f64::from(image.height());
    if image_w == 0.0 || image_h == 0.0 || op.w <= 0.0 || op.h <= 0.0 {
        return;
    }
    let (dest, source) = fit_rects(op.w, op.h, image_w, image_h, op.fit);
    let (left, top, transform) =
        placement(op.x, op.y, op.w, op.h, op.scale, op.rotation, op.anchor);
    // The fitted destination is measured from the box's top-left, which the
    // placement has put at `left`, `top` on the canvas.
    let dest = (dest.0 + left, dest.1 + top, dest.2, dest.3);
    blit(pixmap, image, source, dest, transform, op.opacity);
}

/// A background image covers the whole frame by its fit, at full opacity,
/// with no transform of its own.
fn draw_background_image(pixmap: &mut Pixmap, image: &Pixmap, fit: Fit) {
    let (dest, source) = fit_rects(
        f64::from(pixmap.width()),
        f64::from(pixmap.height()),
        f64::from(image.width()),
        f64::from(image.height()),
        fit,
    );
    blit(pixmap, image, source, dest, Transform::identity(), 1.0);
}

/// Draws `source`'s rectangle onto the destination rectangle — pre-transform
/// coordinates — under the item transform and opacity, nearest-neighbor: a
/// canvas pixel takes the source pixel its center maps back onto, through
/// the inverse of the transform, in f64 arithmetic, so the same plan and the
/// same pixels draw byte-identical output.
fn blit(
    pixmap: &mut Pixmap,
    source: &Pixmap,
    source_rect: (f64, f64, f64, f64),
    dest: (f64, f64, f64, f64),
    transform: Transform,
    opacity: f64,
) {
    let (sx, sy, sw, sh) = source_rect;
    let (dx, dy, dw, dh) = dest;
    if sw <= 0.0 || sh <= 0.0 || dw <= 0.0 || dh <= 0.0 {
        return;
    }
    let Some(inverse) = transform.invert() else {
        return;
    };
    // The canvas rectangle the transformed destination covers: only those
    // pixels can take image pixels, whatever the fit.
    let corners = [(dx, dy), (dx + dw, dy), (dx, dy + dh), (dx + dw, dy + dh)];
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (x, y) in corners {
        let mut point = Point::from_xy(x as f32, y as f32);
        transform.map_point(&mut point);
        min_x = min_x.min(point.x);
        min_y = min_y.min(point.y);
        max_x = max_x.max(point.x);
        max_y = max_y.max(point.y);
    }
    let frame_w = pixmap.width() as i32;
    let frame_h = pixmap.height() as i32;
    let left = (min_x.floor() as i32).max(0);
    let top = (min_y.floor() as i32).max(0);
    let right = (max_x.ceil() as i32).min(frame_w);
    let bottom = (max_y.ceil() as i32).min(frame_h);
    if left >= right || top >= bottom {
        return;
    }
    let source_w = f64::from(source.width());
    let source_h = f64::from(source.height());
    let source_pixels = source.pixels();
    let pixels = pixmap.pixels_mut();
    for py in top..bottom {
        for px in left..right {
            let mut back = Point::from_xy(px as f32 + 0.5, py as f32 + 0.5);
            inverse.map_point(&mut back);
            let column = ((f64::from(back.x) - dx) * sw / dw).floor();
            if column < 0.0 || column >= sw {
                continue;
            }
            let row = ((f64::from(back.y) - dy) * sh / dh).floor();
            if row < 0.0 || row >= sh {
                continue;
            }
            let (source_x, source_y) = (sx + column, sy + row);
            if source_x < 0.0 || source_y < 0.0 || source_x >= source_w || source_y >= source_h {
                continue;
            }
            let pixel = source_pixels
                [source_y as usize * source.width() as usize + source_x as usize]
                .demultiply();
            let cover = scaled_alpha(pixel.alpha(), opacity);
            let index = (py as u32 * frame_w as u32 + px as u32) as usize;
            blend_over(
                pixels,
                index,
                (pixel.red(), pixel.green(), pixel.blue()),
                cover,
            );
        }
    }
}

impl Renderer {
    /// One text: the lines come from the shared shaper (`TextSystem`),
    /// so the drawn glyphs are the shaped ones; then the anchor shift uses
    /// the laid-out size, and the item's own scale and rotation are one
    /// transform around the anchor point.
    fn draw_text(&mut self, pixmap: &mut Pixmap, op: &TextOp) {
        let Some(lines) = self.text.layout(&op.spec()) else {
            // None of the names the text gives is registered: nothing can be
            // shaped from the timeline's fonts, so nothing is drawn.
            return;
        };
        let (width, height) = laid_size(&lines, op.line_height);
        // The anchor shift uses the measured size; the item's own scale and
        // its rotation are one transform around the anchor point.
        let (origin_x, origin_y, transform) =
            placement(op.x, op.y, width, height, op.scale, op.rotation, op.anchor);
        let identity = transform.is_identity();
        let inverse = if identity { None } else { transform.invert() };
        for line in &lines {
            for glyph in &line.glyphs {
                if identity {
                    // The unturned path, with the rounding the glyph
                    // placement has always used, so text at rest draws the
                    // pixels it has always drawn.
                    let physical =
                        glyph.physical((origin_x as f32, origin_y as f32 + line.line_y), 1.0);
                    let Some(image) = self.text.glyph_image(physical.cache_key) else {
                        continue;
                    };
                    let x = physical.x + image.placement.left;
                    let y = physical.y - image.placement.top;
                    draw_glyph(pixmap, x, y, image, op);
                } else {
                    // The turned path: the glyph's unturned box, mapped
                    // through the item transform, sampled back per canvas
                    // pixel — placement points and bitmaps alike turn with
                    // the block.
                    let physical = glyph.physical((0.0, 0.0), 1.0);
                    let Some(image) = self.text.glyph_image(physical.cache_key) else {
                        continue;
                    };
                    let glyph_x =
                        origin_x + f64::from(physical.x) + f64::from(image.placement.left);
                    let glyph_y = origin_y + f64::from(line.line_y) + f64::from(physical.y)
                        - f64::from(image.placement.top);
                    draw_glyph_turned(pixmap, glyph_x, glyph_y, image, op, transform, inverse);
                }
            }
        }
    }
}

/// Answers the planner's size question from the same layout the drawing
/// uses: the widest line and the lines' total height, after `max_lines`,
/// with none of the anchor shift and none of the item's own `scale` or
/// `rotation`. A text with unknown fonts measures 0×0, the size of the
/// nothing it draws.
impl TextMeasurer for Renderer {
    fn measure(&mut self, spec: &TextSpec) -> (f64, f64) {
        match self.text.layout(spec) {
            Some(lines) => laid_size(&lines, spec.line_height),
            None => (0.0, 0.0),
        }
    }
}

/// The alpha of a color under the item's opacity: a color painted with less
/// than full opacity blends as its alpha multiplied by that opacity. The one
/// place with the rounding rule.
fn alpha_under(color: Color, opacity: f64) -> u8 {
    scaled_alpha(color.a, opacity)
}

/// One alpha channel under an opacity, rounded to the nearest byte.
fn scaled_alpha(alpha: u8, opacity: f64) -> u8 {
    (f64::from(alpha) * opacity).round().clamp(0.0, 255.0) as u8
}

/// Blends one straight-RGBA source pixel with coverage `cover` (0 to 255)
/// over a premultiplied canvas pixel, source over. The glyph path and the
/// image path share it, so an image's opacity behaves exactly as a
/// rectangle's.
fn blend_over(pixels: &mut [PremultipliedColorU8], index: usize, source: (u8, u8, u8), cover: u8) {
    let cover = u32::from(cover);
    let blend = |source: u8, dst: u8| {
        let mixed = u32::from(source) * cover + u32::from(dst) * (255 - cover) + 127;
        (mixed / 255) as u8
    };
    let dst = pixels[index].demultiply();
    pixels[index] = ColorU8::from_rgba(
        blend(source.0, dst.red()),
        blend(source.1, dst.green()),
        blend(source.2, dst.blue()),
        (cover + u32::from(dst.alpha()) * (255 - cover) / 255) as u8,
    )
    .premultiply();
}

/// The color under the item's opacity.
fn sk_color(color: Color, opacity: f64) -> SkColor {
    SkColor::from_rgba8(color.r, color.g, color.b, alpha_under(color, opacity))
}

/// The paint for a fill over a rectangle at `place`.
fn fill_shader(
    fill: Option<&Fill>,
    opacity: f64,
    place: (f64, f64, f64, f64),
) -> Option<Shader<'static>> {
    let (x, y, w, h) = place;
    match fill {
        Some(Fill::Solid(color)) => Some(Shader::SolidColor(sk_color(*color, opacity))),
        Some(Fill::Gradient(gradient)) => {
            gradient_shader(gradient, x as f32, y as f32, w as f32, h as f32, opacity)
        }
        None => None,
    }
}

/// A linear gradient over a rectangle: the direction's endpoints run across
/// the rectangle, one stop per color.
fn gradient_shader(
    gradient: &Gradient,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    opacity: f64,
) -> Option<Shader<'static>> {
    let ((start_x, start_y), (end_x, end_y)) = gradient.direction.endpoints(x, y, w, h);
    let stops = gradient
        .colors
        .iter()
        .enumerate()
        .map(|(index, color)| {
            let at = index as f32 / (gradient.colors.len() - 1) as f32;
            tiny_skia::GradientStop::new(at, sk_color(*color, opacity))
        })
        .collect();
    LinearGradient::new(
        Point::from_xy(start_x, start_y),
        Point::from_xy(end_x, end_y),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    )
    .or_else(|| {
        // A gradient over a degenerate rectangle paints its first color.
        gradient
            .colors
            .first()
            .map(|color| Shader::SolidColor(sk_color(*color, opacity)))
    })
}

/// A rectangle as a path: plain lines with no radius, or four lines and four
/// cubic curves rounding the corners. Nothing with a non-positive side.
fn rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = radius.max(0.0).min(w.min(h) / 2.0);
    let mut builder = PathBuilder::new();
    if r <= 0.0 {
        if let Some(rect) = Rect::from_xywh(x, y, w, h) {
            builder.push_rect(rect);
        }
    } else {
        let k = KAPPA * r;
        let right = x + w;
        let bottom = y + h;
        builder.move_to(x + r, y);
        builder.line_to(right - r, y);
        builder.cubic_to(right - r + k, y, right, y + r - k, right, y + r);
        builder.line_to(right, bottom - r);
        builder.cubic_to(
            right,
            bottom - r + k,
            right - r + k,
            bottom,
            right - r,
            bottom,
        );
        builder.line_to(x + r, bottom);
        builder.cubic_to(x + r - k, bottom, x, bottom - r + k, x, bottom - r);
        builder.line_to(x, y + r);
        builder.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
        builder.close();
    }
    builder.finish()
}

/// A circle as a path: four cubic curves, the bulge `KAPPA` gives.
fn circle_path(cx: f32, cy: f32, r: f32) -> Option<Path> {
    if r <= 0.0 {
        return None;
    }
    let k = KAPPA * r;
    let mut builder = PathBuilder::new();
    builder.move_to(cx + r, cy);
    builder.cubic_to(cx + r, cy + k, cx + k, cy + r, cx, cy + r);
    builder.cubic_to(cx - k, cy + r, cx - r, cy + k, cx - r, cy);
    builder.cubic_to(cx - r, cy - k, cx - k, cy - r, cx, cy - r);
    builder.cubic_to(cx + k, cy - r, cx + r, cy - k, cx + r, cy);
    builder.close();
    builder.finish()
}

/// One arc of a circle, from `from` to `to` in radians, as cubic curves —
/// at most quarter turns each, with the handle length `4/3 · tan(θ/4) · r`
/// the cubic approximation uses. A negative sweep runs the other way.
fn push_arc(builder: &mut PathBuilder, cx: f32, cy: f32, r: f32, from: f32, to: f32) {
    let total = to - from;
    if total == 0.0 || r <= 0.0 {
        return;
    }
    let steps = ((total.abs() / (std::f32::consts::FRAC_PI_2)).ceil() as usize).max(1);
    let point = |angle: f32| -> (f32, f32) { (cx + r * angle.cos(), cy + r * angle.sin()) };
    let tangent = |angle: f32| -> (f32, f32) { (-angle.sin(), angle.cos()) };
    for step in 0..steps {
        let a0 = from + total * step as f32 / steps as f32;
        let a1 = from + total * (step + 1) as f32 / steps as f32;
        let handle = (4.0 / 3.0) * r * ((a1 - a0) / 4.0).tan();
        let (x0, y0) = point(a0);
        let (x1, y1) = point(a1);
        let (tx0, ty0) = tangent(a0);
        let (tx1, ty1) = tangent(a1);
        builder.cubic_to(
            x0 + handle * tx0,
            y0 + handle * ty0,
            x1 - handle * tx1,
            y1 - handle * ty1,
            x1,
            y1,
        );
    }
}

/// A donut's sector: out along the outer arc from `start` by `sweep`, in
/// through the hole, and back — one closed path the fill covers once.
fn arc_path(cx: f32, cy: f32, r: f32, hole_r: f32, start: f32, sweep: f32) -> Option<Path> {
    if r <= 0.0 || sweep <= 0.0 {
        return None;
    }
    let mut builder = PathBuilder::new();
    let point = |angle: f32, radius: f32| -> (f32, f32) {
        (cx + radius * angle.cos(), cy + radius * angle.sin())
    };
    let (sx, sy) = point(start, r);
    builder.move_to(sx, sy);
    push_arc(&mut builder, cx, cy, r, start, start + sweep);
    let hole = hole_r.clamp(0.0, r);
    if hole > 0.0 {
        let (ix, iy) = point(start + sweep, hole);
        builder.line_to(ix, iy);
        push_arc(&mut builder, cx, cy, hole, start + sweep, start);
        builder.close();
    } else {
        builder.line_to(cx, cy);
        builder.close();
    }
    builder.finish()
}

/// One straight or poly stroke: the paint the grid lines and the chart
/// lines draw with, in their color under the opacity.
fn stroke_path(
    pixmap: &mut Pixmap,
    path: &Path,
    color: Color,
    width: f64,
    opacity: f64,
    cap: LineCap,
) {
    let paint = Paint {
        anti_alias: true,
        shader: Shader::SolidColor(sk_color(color, opacity)),
        ..Paint::default()
    };
    let stroke = Stroke {
        width: (width as f32).max(0.5),
        miter_limit: 4.0,
        line_cap: cap,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    pixmap.stroke_path(path, &paint, &stroke, Transform::identity(), None);
}

/// One glyph image blended onto the buffer, source over, in the text's own
/// color under its opacity. The frame's background is always opaque, so a
/// glyph pixel ends opaque.
fn draw_glyph(pixmap: &mut Pixmap, x: i32, y: i32, image: &SwashImage, op: &TextOp) {
    let alpha = alpha_under(op.color, op.opacity);
    let width = image.placement.width as i32;
    let height = image.placement.height as i32;
    let frame_width = pixmap.width();
    let frame_height = pixmap.height();
    // The color bytes are read as straight RGBA, which is what swash's
    // bitmap strikes decode from their embedded PNGs; the COLR-outline path
    // blends alpha-scaled channels instead
    // (swash-0.2.11/src/scale/bitmap/mod.rs, `blit`, against
    // swash-0.2.11/src/scale/bitmap/png.rs, `EmitRgba8`), and cosmic-text's
    // own renderer reads the same bytes as straight
    // (cosmic-text-0.19.0/src/swash.rs, `with_pixels`), so no font this
    // stage renders exercises the difference.
    let pixels = pixmap.pixels_mut();
    for off_y in 0..height {
        for off_x in 0..width {
            let px = x + off_x;
            let py = y + off_y;
            if px < 0 || py < 0 || px >= frame_width as i32 || py >= frame_height as i32 {
                continue;
            }
            let (source_r, source_g, source_b, coverage) = match image.content {
                SwashContent::Mask => tinted(image, op, (off_y * width + off_x) as usize),
                _ => tinted(image, op, ((off_y * width + off_x) * 4) as usize),
            };
            // Coverage and alpha are both at most 255, so their scaled
            // product is too, and the cast cannot truncate.
            let cover = (u32::from(coverage) * u32::from(alpha) / 255) as u8;
            let index = (py as u32 * frame_width + px as u32) as usize;
            blend_over(pixels, index, (source_r, source_g, source_b), cover);
        }
    }
}

/// One glyph image turned with the block: the glyph's unturned box at
/// (`glyph_x`, `glyph_y`) on the canvas, mapped through the item transform
/// and sampled back per canvas pixel through its inverse, nearest-neighbor,
/// the same arithmetic the image path uses. This is the rotation of design
/// 12.4 in full: the placement points turn and the glyph bitmaps turn with
/// them, so the block's ink turns around the anchor.
fn draw_glyph_turned(
    pixmap: &mut Pixmap,
    glyph_x: f64,
    glyph_y: f64,
    image: &SwashImage,
    op: &TextOp,
    transform: Transform,
    inverse: Option<Transform>,
) {
    let Some(inverse) = inverse else {
        return;
    };
    let width = f64::from(image.placement.width);
    let height = f64::from(image.placement.height);
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let alpha = alpha_under(op.color, op.opacity);
    // The canvas rectangle the turned box covers: only those pixels can
    // take glyph pixels.
    let corners = [
        (glyph_x, glyph_y),
        (glyph_x + width, glyph_y),
        (glyph_x, glyph_y + height),
        (glyph_x + width, glyph_y + height),
    ];
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (x, y) in corners {
        let mut point = Point::from_xy(x as f32, y as f32);
        transform.map_point(&mut point);
        min_x = min_x.min(point.x);
        min_y = min_y.min(point.y);
        max_x = max_x.max(point.x);
        max_y = max_y.max(point.y);
    }
    let frame_width = pixmap.width() as i32;
    let frame_height = pixmap.height() as i32;
    let left = (min_x.floor() as i32).max(0);
    let top = (min_y.floor() as i32).max(0);
    let right = (max_x.ceil() as i32).min(frame_width);
    let bottom = (max_y.ceil() as i32).min(frame_height);
    if left >= right || top >= bottom {
        return;
    }
    let pixels = pixmap.pixels_mut();
    for py in top..bottom {
        for px in left..right {
            let mut back = Point::from_xy(px as f32 + 0.5, py as f32 + 0.5);
            inverse.map_point(&mut back);
            let column = (f64::from(back.x) - glyph_x).floor();
            if column < 0.0 || column >= width {
                continue;
            }
            let row = (f64::from(back.y) - glyph_y).floor();
            if row < 0.0 || row >= height {
                continue;
            }
            let (source_r, source_g, source_b, coverage) = match image.content {
                SwashContent::Mask => tinted(image, op, (row * width + column) as usize),
                _ => tinted(image, op, ((row * width + column) * 4.0) as usize),
            };
            let cover = (u32::from(coverage) * u32::from(alpha) / 255) as u8;
            let index = (py as u32 * frame_width as u32 + px as u32) as usize;
            blend_over(pixels, index, (source_r, source_g, source_b), cover);
        }
    }
}

/// The channels a glyph pixel carries, at a byte index into the glyph's
/// data: an alpha mask draws in the text's own color; a color glyph (for
/// instance from an emoji font) carries its own colors. The one reading the
/// turned and the unturned path share.
fn tinted(image: &SwashImage, op: &TextOp, index: usize) -> (u8, u8, u8, u8) {
    let byte = |i: usize| image.data.get(i).copied().unwrap_or(0);
    match image.content {
        SwashContent::Mask => (op.color.r, op.color.g, op.color.b, byte(index)),
        SwashContent::Color => (
            byte(index),
            byte(index + 1),
            byte(index + 2),
            byte(index + 3),
        ),
        // Coverage from the first channel; subpixel masks do not occur
        // in the fonts this stage renders.
        SwashContent::SubpixelMask => (op.color.r, op.color.g, op.color.b, byte(index)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Stroke;
    use crate::plan::{ContainerOp, DrawOp, FramePlan, RectOp, TextOp};
    use crate::raw::Align;
    use crate::{Color, Direction, Fill, Gradient, value::Anchor};

    const SANS: &[u8] = include_bytes!("../tests/fixtures/fonts/Inter.ttf");
    const MONO: &[u8] = include_bytes!("../tests/fixtures/fonts/JetBrainsMono.ttf");

    fn renderer() -> Renderer {
        Renderer::new(vec![
            ("sans".into(), SANS.to_vec()),
            ("mono".into(), MONO.to_vec()),
        ])
        .unwrap()
    }

    fn plan_of(width: u32, height: u32, background: Option<Color>, ops: Vec<DrawOp>) -> FramePlan {
        FramePlan {
            width,
            height,
            scale: 1.0,
            scene: "s".into(),
            scene_time: 0.0,
            background: background.map(|color| Background::Fill(Fill::Solid(color))),
            ops,
        }
    }

    fn rect_op() -> RectOp {
        RectOp {
            x: 10.0,
            y: 10.0,
            w: 30.0,
            h: 20.0,
            radius: 0.0,
            opacity: 1.0,
            scale: 1.0,
            rotation: 0.0,
            anchor: Anchor::TopLeft,
            fill: Some(Fill::Solid(Color::opaque(255, 0, 0))),
            stroke: None,
        }
    }

    fn pixel(pixmap: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
        pixmap
            .pixel(x, y)
            .map(|c| (c.red(), c.green(), c.blue(), c.alpha()))
            .unwrap()
    }

    #[test]
    fn the_family_name_is_read_from_the_font() {
        assert_eq!(font_family_name(SANS).as_deref(), Some("Inter"));
        assert_eq!(font_family_name(MONO).as_deref(), Some("JetBrains Mono"));
        assert_eq!(font_family_name(b"not a font"), None);
    }

    #[test]
    fn an_unreadable_font_is_reported_by_name() {
        let errors = Renderer::new(vec![("bad".into(), b"nope".to_vec())]).unwrap_err();
        assert_eq!(errors, vec![("bad".to_string(), "not a font".to_string())]);
    }

    #[test]
    fn one_family_from_two_files_keeps_every_face() {
        // Two timeline names can resolve to one family, the way `sans` and
        // `sans_bold` both resolve to "Inter": the faces of both files stay
        // registered under the family for the coverage check.
        let mut renderer = Renderer::new(vec![
            ("sans".into(), SANS.to_vec()),
            ("sans_bold".into(), SANS.to_vec()),
        ])
        .unwrap();
        // The faces of both files stay registered under the family, which
        // the coverage check reads through the shared text system.
        assert!(renderer.text.covers("Inter", 'H'));
    }

    #[test]
    fn the_background_is_filled() {
        let mut renderer = renderer();
        let pixmap = renderer.render(&plan_of(8, 6, Some(Color::opaque(1, 2, 3)), vec![]));
        assert_eq!(pixel(&pixmap, 0, 0), (1, 2, 3, 255));
        assert_eq!(pixel(&pixmap, 7, 5), (1, 2, 3, 255));
    }

    #[test]
    fn without_a_background_the_frame_is_black() {
        let mut renderer = renderer();
        let pixmap = renderer.render(&plan_of(8, 6, None, vec![]));
        assert_eq!(pixel(&pixmap, 3, 3), (0, 0, 0, 255));
    }

    #[test]
    fn a_rect_is_filled_with_its_color() {
        let mut renderer = renderer();
        let pixmap = renderer.render(&plan_of(
            50,
            40,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Rect(rect_op())],
        ));
        assert_eq!(pixel(&pixmap, 20, 15), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 2, 2), (0, 0, 0, 255));
    }

    #[test]
    fn opacity_blends_the_fill_with_the_background() {
        let mut renderer = renderer();
        let mut op = rect_op();
        op.opacity = 0.5;
        let pixmap = renderer.render(&plan_of(
            50,
            40,
            Some(Color::opaque(0, 0, 255)),
            vec![DrawOp::Rect(op)],
        ));
        assert_eq!(pixel(&pixmap, 20, 15), (128, 0, 127, 255));
    }

    #[test]
    fn a_later_item_covers_an_earlier_one() {
        let mut renderer = renderer();
        let mut top = rect_op();
        top.fill = Some(Fill::Solid(Color::opaque(0, 255, 0)));
        let pixmap = renderer.render(&plan_of(
            50,
            40,
            None,
            vec![DrawOp::Rect(rect_op()), DrawOp::Rect(top)],
        ));
        assert_eq!(pixel(&pixmap, 20, 15), (0, 255, 0, 255));
    }

    #[test]
    fn a_rounded_corner_leaves_the_corner_empty() {
        let mut renderer = renderer();
        let mut op = rect_op();
        op.radius = 8.0;
        let pixmap = renderer.render(&plan_of(
            50,
            40,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Rect(op)],
        ));
        assert_eq!(pixel(&pixmap, 10, 10), (0, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 25, 20), (255, 0, 0, 255));
    }

    #[test]
    fn a_rect_with_negative_size_draws_nothing() {
        let mut renderer = renderer();
        let mut op = rect_op();
        op.w = -30.0;
        op.radius = 8.0;
        let pixmap = renderer.render(&plan_of(
            50,
            40,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Rect(op)],
        ));
        assert_eq!(pixel(&pixmap, 25, 20), (0, 0, 0, 255));
        assert_eq!(pixmap.pixels().iter().filter(|p| p.red() > 0).count(), 0);
    }

    #[test]
    fn a_stroke_draws_the_outline() {
        let mut renderer = renderer();
        let mut op = rect_op();
        op.fill = None;
        op.stroke = Some(Stroke {
            color: Color::opaque(255, 255, 255),
            width: 2.0,
        });
        let pixmap = renderer.render(&plan_of(
            50,
            40,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Rect(op)],
        ));
        assert_eq!(pixel(&pixmap, 10, 20), (255, 255, 255, 255));
        assert_eq!(pixel(&pixmap, 25, 20), (0, 0, 0, 255));
    }

    #[test]
    fn a_gradient_runs_between_its_colors() {
        let mut renderer = renderer();
        let mut op = rect_op();
        op.h = 100.0;
        op.fill = Some(Fill::Gradient(
            Gradient::new(
                vec![Color::opaque(0, 0, 0), Color::opaque(255, 255, 255)],
                Direction::Down,
            )
            .unwrap(),
        ));
        let pixmap = renderer.render(&plan_of(50, 120, None, vec![DrawOp::Rect(op)]));
        let top = pixel(&pixmap, 25, 11).0;
        let bottom = pixel(&pixmap, 25, 108).0;
        assert!(top < 20, "top red {top}");
        assert!(bottom > 235, "bottom red {bottom}");
    }

    #[test]
    fn a_gradient_can_run_sideways() {
        let mut renderer = renderer();
        let mut op = rect_op();
        op.w = 100.0;
        op.fill = Some(Fill::Gradient(
            Gradient::new(
                vec![Color::opaque(0, 0, 0), Color::opaque(255, 255, 255)],
                Direction::Right,
            )
            .unwrap(),
        ));
        let pixmap = renderer.render(&plan_of(120, 50, None, vec![DrawOp::Rect(op)]));
        assert!(pixel(&pixmap, 11, 20).0 < 20);
        assert!(pixel(&pixmap, 108, 20).0 > 235);
    }

    #[test]
    fn the_background_can_be_a_gradient() {
        let mut renderer = renderer();
        let plan = FramePlan {
            width: 8,
            height: 100,
            scale: 1.0,
            scene: "s".into(),
            scene_time: 0.0,
            background: Some(Background::Fill(Fill::Gradient(
                Gradient::new(
                    vec![Color::opaque(0, 0, 0), Color::opaque(255, 255, 255)],
                    Direction::Down,
                )
                .unwrap(),
            ))),
            ops: vec![],
        };
        let pixmap = renderer.render(&plan);
        let top = pixel(&pixmap, 4, 0).0;
        let bottom = pixel(&pixmap, 4, 99).0;
        assert!(top < 20, "top red {top}");
        assert!(bottom > 235, "bottom red {bottom}");
    }

    #[test]
    fn scale_grows_a_rect_around_its_anchor() {
        let mut renderer = renderer();
        let mut op = rect_op();
        op.scale = 2.0;
        let pixmap = renderer.render(&plan_of(100, 80, None, vec![DrawOp::Rect(op)]));
        assert_eq!(pixel(&pixmap, 50, 30), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 45, 5), (0, 0, 0, 255));
    }

    #[test]
    fn a_center_anchor_places_the_middle_at_x_y() {
        let mut renderer = renderer();
        let mut op = rect_op();
        op.x = 25.0;
        op.y = 20.0;
        op.anchor = Anchor::Center;
        let pixmap = renderer.render(&plan_of(100, 80, None, vec![DrawOp::Rect(op)]));
        assert_eq!(pixel(&pixmap, 25, 20), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 9, 20), (0, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 41, 20), (0, 0, 0, 255));
    }

    #[test]
    fn a_static_rects_anchor_places_it() {
        let mut renderer = renderer();
        let mut op = rect_op();
        op.x = 50.0;
        op.y = 40.0;
        op.anchor = Anchor::Center;
        let pixmap = renderer.render(&plan_of(100, 80, None, vec![DrawOp::Rect(op)]));
        assert_eq!(pixel(&pixmap, 50, 40), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 34, 40), (0, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 66, 40), (0, 0, 0, 255));
    }

    #[test]
    fn rotation_turns_a_square() {
        let mut renderer = renderer();
        let mut op = rect_op();
        op.x = 30.0;
        op.y = 30.0;
        op.w = 40.0;
        op.h = 40.0;
        op.anchor = Anchor::Center;
        op.rotation = 45.0;
        let pixmap = renderer.render(&plan_of(80, 80, None, vec![DrawOp::Rect(op)]));
        assert_eq!(pixel(&pixmap, 30, 30), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 12, 12), (0, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 30, 12), (255, 0, 0, 255));
    }

    fn text_op() -> TextOp {
        TextOp {
            x: 5.0,
            y: 5.0,
            opacity: 1.0,
            scale: 1.0,
            rotation: 0.0,
            anchor: Anchor::TopLeft,
            text: "HHHH".into(),
            font: "sans".into(),
            fallback: vec![],
            size: 40.0,
            line_height: 48.0,
            color: Color::opaque(255, 255, 255),
            align: Align::Left,
            wrap_width: None,
            max_lines: None,
        }
    }

    fn count_light(pixmap: &Pixmap) -> usize {
        pixmap.pixels().iter().filter(|p| p.red() > 128).count()
    }

    #[test]
    fn text_draws_light_pixels_on_black() {
        let mut renderer = renderer();
        let pixmap = renderer.render(&plan_of(200, 80, None, vec![DrawOp::Text(text_op())]));
        assert!(
            count_light(&pixmap) > 200,
            "light pixels: {}",
            count_light(&pixmap)
        );
    }

    #[test]
    fn two_renders_of_one_plan_are_identical() {
        let mut renderer = renderer();
        let plan = plan_of(
            200,
            80,
            None,
            vec![DrawOp::Text(text_op()), DrawOp::Rect(rect_op())],
        );
        let a = renderer.render(&plan);
        let b = renderer.render(&plan);
        assert_eq!(a.data(), b.data());
    }

    #[test]
    fn a_different_font_gives_a_different_picture() {
        let mut renderer = renderer();
        let mut mono = text_op();
        mono.font = "mono".into();
        let sans = renderer.render(&plan_of(200, 80, None, vec![DrawOp::Text(text_op())]));
        let mono = renderer.render(&plan_of(200, 80, None, vec![DrawOp::Text(mono)]));
        assert_ne!(sans.data(), mono.data());
    }

    #[test]
    fn the_text_color_is_used() {
        let mut renderer = renderer();
        let mut op = text_op();
        op.color = Color::opaque(255, 0, 0);
        let pixmap = renderer.render(&plan_of(200, 80, None, vec![DrawOp::Text(op)]));
        let lit = pixmap.pixels().iter().filter(|p| p.red() > 128).count();
        let wrong = pixmap.pixels().iter().filter(|p| p.green() > 128).count();
        assert!(lit > 200);
        assert_eq!(wrong, 0);
    }

    #[test]
    fn a_larger_size_draws_more_pixels() {
        let mut renderer = renderer();
        let mut big = text_op();
        big.size = 80.0;
        big.line_height = 96.0;
        let small = renderer.render(&plan_of(400, 160, None, vec![DrawOp::Text(text_op())]));
        let big = renderer.render(&plan_of(400, 160, None, vec![DrawOp::Text(big)]));
        assert!(count_light(&big) > count_light(&small) * 2);
    }

    #[test]
    fn scale_grows_text() {
        let mut renderer = renderer();
        let mut big = text_op();
        big.scale = 2.0;
        let small = renderer.render(&plan_of(400, 160, None, vec![DrawOp::Text(text_op())]));
        let big = renderer.render(&plan_of(400, 160, None, vec![DrawOp::Text(big)]));
        assert!(count_light(&big) > count_light(&small) * 2);
    }

    #[test]
    fn full_opacity_leaves_nothing_behind_visible() {
        let mut renderer = renderer();
        let mut op = text_op();
        op.opacity = 0.0;
        let pixmap = renderer.render(&plan_of(200, 80, None, vec![DrawOp::Text(op)]));
        assert_eq!(count_light(&pixmap), 0);
    }

    #[test]
    fn text_with_only_unknown_fonts_draws_nothing_and_does_not_panic() {
        let mut renderer = renderer();
        let mut op = text_op();
        op.font = "unknown".into();
        op.fallback = vec!["also_unknown".into()];
        let pixmap = renderer.render(&plan_of(50, 20, None, vec![DrawOp::Text(op)]));
        assert_eq!(count_light(&pixmap), 0);
    }

    #[test]
    fn wrapping_limits_the_line_width() {
        let mut renderer = renderer();
        let mut op = text_op();
        op.text = "HHHH HHHH HHHH".into();
        op.wrap_width = Some(120.0);
        let plan = plan_of(400, 200, None, vec![DrawOp::Text(op)]);
        let pixmap = renderer.render(&plan);
        let rows_with_light: Vec<usize> = (0..200)
            .step_by(4)
            .filter(|y| {
                (0..400).any(|x| {
                    pixmap
                        .pixel(x as u32, *y as u32)
                        .is_some_and(|c| c.red() > 128)
                })
            })
            .collect();
        assert!(
            rows_with_light.len() >= 3,
            "wrapped lines: {rows_with_light:?}"
        );
        assert!((130..400).all(|x| (0..200).all(|y| {
            pixmap
                .pixel(x as u32, y as u32)
                .is_none_or(|c| c.red() <= 128)
        })));
    }

    #[test]
    fn max_lines_drops_the_lines_after_the_limit() {
        let mut renderer = renderer();
        let mut op = text_op();
        op.text = "HHHH HHHH HHHH".into();
        op.wrap_width = Some(120.0);
        op.max_lines = Some(1);
        let pixmap = renderer.render(&plan_of(400, 200, None, vec![DrawOp::Text(op)]));
        let rows_with_light: Vec<usize> = (0..200)
            .step_by(4)
            .filter(|y| {
                (0..400).any(|x| {
                    pixmap
                        .pixel(x as u32, *y as u32)
                        .is_some_and(|c| c.red() > 128)
                })
            })
            .collect();
        assert!(!rows_with_light.is_empty(), "one line drew nothing");
        assert!(
            rows_with_light.iter().all(|y| *y < 60),
            "rows beyond one line: {rows_with_light:?}"
        );
    }

    #[test]
    fn center_align_moves_the_wrapped_lines_right() {
        let mut renderer = renderer();
        let mut left = text_op();
        left.text = "HHHH HHHH HHHH".into();
        left.wrap_width = Some(140.0);
        let mut center = left.clone();
        center.align = Align::Center;
        let left = renderer.render(&plan_of(400, 200, None, vec![DrawOp::Text(left)]));
        let center = renderer.render(&plan_of(400, 200, None, vec![DrawOp::Text(center)]));
        assert_ne!(left.data(), center.data());
        let leftmost = |p: &Pixmap| {
            (0..400).find(|x| {
                (0..200).any(|y| p.pixel(*x as u32, y as u32).is_some_and(|c| c.red() > 128))
            })
        };
        assert!(
            leftmost(&center) > leftmost(&left),
            "leftmost left {:?} against leftmost center {:?}",
            leftmost(&left),
            leftmost(&center)
        );
    }

    #[test]
    fn a_center_text_anchor_shifts_the_block() {
        let mut renderer = renderer();
        let mut centered = text_op();
        centered.text = "HH".into();
        centered.x = 100.0;
        centered.y = 40.0;
        centered.anchor = Anchor::Center;
        let mut top_left = centered.clone();
        top_left.anchor = Anchor::TopLeft;
        let top_left = renderer.render(&plan_of(200, 80, None, vec![DrawOp::Text(top_left)]));
        let centered = renderer.render(&plan_of(200, 80, None, vec![DrawOp::Text(centered)]));
        assert_ne!(top_left.data(), centered.data());
        let leftmost = |p: &Pixmap| {
            (0..200).find(|x| {
                (0..80).any(|y| p.pixel(*x as u32, y as u32).is_some_and(|c| c.red() > 128))
            })
        };
        let topmost = |p: &Pixmap| {
            (0..80).find(|y| {
                (0..200).any(|x| p.pixel(x as u32, *y as u32).is_some_and(|c| c.red() > 128))
            })
        };
        assert!(
            leftmost(&centered) < leftmost(&top_left),
            "leftmost top-left {:?} against leftmost center {:?}",
            leftmost(&top_left),
            leftmost(&centered)
        );
        assert!(
            topmost(&centered) < topmost(&top_left),
            "topmost top-left {:?} against topmost center {:?}",
            topmost(&top_left),
            topmost(&centered)
        );
    }

    #[test]
    fn a_missing_glyph_falls_back_to_the_next_font() {
        let mut renderer = renderer();
        let mut op = text_op();
        op.text = "\u{2500}".into();
        op.size = 20.0;
        op.line_height = 24.0;
        op.fallback = vec!["mono".into()];
        let with = renderer.render(&plan_of(100, 60, None, vec![DrawOp::Text(op.clone())]));
        // The glyph comes from the fallback font: the frame it draws is the
        // frame the same character draws when the fallback is the primary.
        let mut direct = op;
        direct.font = "mono".into();
        direct.fallback = vec![];
        let direct = renderer.render(&plan_of(100, 60, None, vec![DrawOp::Text(direct)]));
        assert_eq!(count_light(&with), count_light(&direct));
        assert!(count_light(&with) > 0, "the fallback glyph drew nothing");
        assert_eq!(with.data(), direct.data());
    }

    // The symbol font of design 12.5: Noto Emoji, monochrome — its emoji are
    // plain outlines, with no color table in the file — so a character
    // Inter lacks can be tested end to end.
    const EMOJI: &[u8] = include_bytes!("../tests/fixtures/fonts/NotoEmoji-VariableFont_wght.ttf");

    #[test]
    fn a_character_missing_from_inter_is_drawn_from_the_symbol_font() {
        // The fixture is what the README says: a font declaring the family
        // "Noto Emoji".
        assert_eq!(font_family_name(EMOJI).as_deref(), Some("Noto Emoji"));
        let mut renderer = Renderer::new(vec![
            ("sans".into(), SANS.to_vec()),
            ("emoji".into(), EMOJI.to_vec()),
        ])
        .unwrap();
        // U+1F606 has no face in Inter and an outline in Noto Emoji.
        assert!(!renderer.text.covers("Inter", '\u{1F606}'));
        assert!(renderer.text.covers("Noto Emoji", '\u{1F606}'));
        let mut op = text_op();
        op.text = "\u{1F606}".into();
        op.size = 20.0;
        op.line_height = 24.0;
        op.fallback = vec!["emoji".into()];
        let with = renderer.render(&plan_of(60, 60, None, vec![DrawOp::Text(op.clone())]));
        // The glyph comes from the symbol font: the frame it draws is the
        // frame the same character draws when the symbol font is primary.
        let mut direct = op;
        direct.font = "emoji".into();
        direct.fallback = vec![];
        let direct = renderer.render(&plan_of(60, 60, None, vec![DrawOp::Text(direct)]));
        assert_eq!(count_light(&with), count_light(&direct));
        assert!(count_light(&with) > 0, "the symbol glyph drew nothing");
        assert_eq!(with.data(), direct.data());
    }

    // The image tests. The fixtures live with the CLI's fixtures, in the
    // `reel` crate; both formats of 12.1 are read.
    const RED_BLUE: &[u8] = include_bytes!("../../reel/tests/fixtures/images/red-blue-4x2.png");
    const GRAY_JPEG: &[u8] = include_bytes!("../../reel/tests/fixtures/images/gray-2x2.jpg");

    fn image_op() -> ImageOp {
        ImageOp {
            x: 0.0,
            y: 0.0,
            w: 8.0,
            h: 4.0,
            opacity: 1.0,
            scale: 1.0,
            rotation: 0.0,
            anchor: Anchor::TopLeft,
            source: "rb".into(),
            fit: Fit::Stretch,
        }
    }

    fn image_renderer() -> Renderer {
        let mut renderer = renderer();
        renderer
            .load_images(vec![("rb".into(), RED_BLUE.to_vec())])
            .unwrap();
        renderer
    }

    #[test]
    fn image_size_reads_both_formats() {
        assert_eq!(image_size(RED_BLUE), Some((4, 2)));
        assert_eq!(image_size(GRAY_JPEG), Some((2, 2)));
        assert_eq!(image_size(b"not an image"), None);
    }

    #[test]
    fn a_jpeg_loads_into_the_cache_with_its_size() {
        let mut renderer = renderer();
        renderer
            .load_images(vec![("gray".into(), GRAY_JPEG.to_vec())])
            .unwrap();
        assert_eq!(ImageSizes::size(&renderer, "gray"), Some((2, 2)));
    }

    #[test]
    fn load_images_reports_a_source_that_is_not_an_image() {
        let mut renderer = renderer();
        let errors = renderer
            .load_images(vec![("back".into(), b"nope".to_vec())])
            .unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].0, "back");
        assert!(errors[0].1.contains("PNG"), "{}", errors[0].1);
    }

    #[test]
    fn load_images_replaces_a_source_loaded_twice() {
        let mut renderer = renderer();
        renderer
            .load_images(vec![("rb".into(), RED_BLUE.to_vec())])
            .unwrap();
        renderer
            .load_images(vec![("rb".into(), RED_BLUE.to_vec())])
            .unwrap();
        // The cache answers from the replacement, so the picture is whole.
        let pixmap = renderer.render(&plan_of(8, 4, None, vec![DrawOp::Image(image_op())]));
        assert_eq!(pixel(&pixmap, 2, 2), (255, 0, 0, 255));
    }

    #[test]
    fn stretch_draws_the_image_over_its_box() {
        let mut renderer = image_renderer();
        let pixmap = renderer.render(&plan_of(
            8,
            4,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Image(image_op())],
        ));
        assert_eq!(pixel(&pixmap, 2, 2), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 6, 2), (0, 0, 255, 255));
        assert_eq!(pixel(&pixmap, 7, 3), (0, 0, 255, 255));
    }

    #[test]
    fn contain_centers_the_image_with_the_background_around_it() {
        let mut renderer = image_renderer();
        let mut op = image_op();
        op.w = 8.0;
        op.h = 8.0;
        op.fit = Fit::Contain;
        let pixmap = renderer.render(&plan_of(
            8,
            8,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Image(op)],
        ));
        // A 4x2 image in an 8x8 box draws an 8x4 band centered in the box:
        // the background shows two rows above and two below.
        assert_eq!(pixel(&pixmap, 4, 1), (0, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 2, 4), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 6, 4), (0, 0, 255, 255));
        assert_eq!(pixel(&pixmap, 4, 7), (0, 0, 0, 255));
    }

    #[test]
    fn cover_crops_to_the_middle_of_the_image() {
        let mut renderer = image_renderer();
        let mut op = image_op();
        op.w = 2.0;
        op.h = 2.0;
        op.fit = Fit::Cover;
        let pixmap = renderer.render(&plan_of(
            2,
            2,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Image(op)],
        ));
        // The 4x2 image covers the 2x2 box by its width, so the middle two
        // columns fill it: one red, one blue, both visible.
        assert_eq!(pixel(&pixmap, 0, 0), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 1, 0), (0, 0, 255, 255));
        assert_eq!(pixel(&pixmap, 0, 1), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 1, 1), (0, 0, 255, 255));
    }

    #[test]
    fn opacity_multiplies_an_image() {
        let mut renderer = image_renderer();
        let mut op = image_op();
        op.opacity = 0.5;
        let pixmap = renderer.render(&plan_of(
            8,
            4,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Image(op)],
        ));
        // Half of full red over black, the rounding of the shared blend.
        assert_eq!(pixel(&pixmap, 2, 2), (128, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 6, 2), (0, 0, 128, 255));
    }

    #[test]
    fn the_same_image_is_decoded_once() {
        let before = decodes();
        let mut renderer = renderer();
        renderer
            .load_images(vec![("rb".into(), RED_BLUE.to_vec())])
            .unwrap();
        assert_eq!(decodes() - before, 1);
        renderer.render(&plan_of(8, 4, None, vec![DrawOp::Image(image_op())]));
        renderer.render(&plan_of(8, 4, None, vec![DrawOp::Image(image_op())]));
        // Two renders of the loaded source draw from the cache: no decode.
        assert_eq!(decodes() - before, 1);
        // Loading the source again replaces the pixels, which decodes once.
        renderer
            .load_images(vec![("rb".into(), RED_BLUE.to_vec())])
            .unwrap();
        assert_eq!(decodes() - before, 2);
    }

    #[test]
    fn a_scene_background_image_covers_the_frame() {
        let mut renderer = image_renderer();
        let plan = FramePlan {
            width: 8,
            height: 4,
            scale: 1.0,
            scene: "s".into(),
            scene_time: 0.0,
            background: Some(Background::Image {
                path: "rb".into(),
                fit: Fit::Cover,
            }),
            ops: vec![],
        };
        let pixmap = renderer.render(&plan);
        assert_eq!(pixel(&pixmap, 0, 0), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 3, 1), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 4, 2), (0, 0, 255, 255));
        assert_eq!(pixel(&pixmap, 7, 3), (0, 0, 255, 255));
    }

    #[test]
    fn an_image_scales_around_its_anchor_like_a_rect() {
        let mut renderer = image_renderer();
        let mut op = image_op();
        op.x = 10.0;
        op.y = 10.0;
        op.scale = 2.0;
        let pixmap = renderer.render(&plan_of(40, 30, None, vec![DrawOp::Image(op)]));
        // The 8x4 box at (10, 10) doubles around its top-left to cover
        // (10..26, 10..18): red on the left half, blue on the right.
        assert_eq!(pixel(&pixmap, 13, 13), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 25, 17), (0, 0, 255, 255));
        assert_eq!(pixel(&pixmap, 9, 13), (0, 0, 0, 255));
    }

    #[test]
    fn an_image_rotates_around_its_anchor_like_a_rect() {
        let mut renderer = image_renderer();
        let mut op = image_op();
        op.x = 20.0;
        op.y = 20.0;
        op.anchor = Anchor::Center;
        op.rotation = 90.0;
        let pixmap = renderer.render(&plan_of(40, 40, None, vec![DrawOp::Image(op)]));
        // A quarter turn clockwise about the center: the red left half ends
        // on top, the blue right half at the bottom, and the sides the box
        // turned away from stay empty.
        assert_eq!(pixel(&pixmap, 20, 17), (255, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 20, 22), (0, 0, 255, 255));
        assert_eq!(pixel(&pixmap, 17, 20), (0, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 23, 20), (0, 0, 0, 255));
    }

    #[test]
    fn an_image_without_loaded_pixels_draws_nothing() {
        let mut renderer = renderer();
        let pixmap = renderer.render(&plan_of(
            8,
            4,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Image(image_op())],
        ));
        assert_eq!(pixel(&pixmap, 2, 2), (0, 0, 0, 255));
    }

    #[test]
    fn an_image_of_zero_size_draws_nothing() {
        let mut renderer = image_renderer();
        let mut op = image_op();
        op.w = 0.0;
        op.h = 0.0;
        let pixmap = renderer.render(&plan_of(
            8,
            4,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Image(op)],
        ));
        assert_eq!(pixel(&pixmap, 2, 2), (0, 0, 0, 255));
    }

    #[test]
    fn a_background_image_without_loaded_pixels_leaves_the_black_frame() {
        let mut renderer = renderer();
        let plan = FramePlan {
            width: 8,
            height: 4,
            scale: 1.0,
            scene: "s".into(),
            scene_time: 0.0,
            background: Some(Background::Image {
                path: "rb".into(),
                fit: Fit::Cover,
            }),
            ops: vec![],
        };
        let pixmap = renderer.render(&plan);
        assert_eq!(pixel(&pixmap, 4, 2), (0, 0, 0, 255));
    }

    // The container tests (design 12.3): the background draws with the
    // container's own look, and the children draw after it, at the
    // absolute positions the planner gave them.

    fn container_op(fill: Option<Fill>, ops: Vec<DrawOp>) -> ContainerOp {
        ContainerOp {
            x: 10.0,
            y: 10.0,
            w: 60.0,
            h: 40.0,
            radius: 8.0,
            opacity: 1.0,
            scale: 1.0,
            anchor: Anchor::TopLeft,
            fill,
            ops,
        }
    }

    fn child_rect() -> RectOp {
        let mut op = rect_op();
        op.x = 20.0;
        op.y = 20.0;
        op.w = 20.0;
        op.h = 20.0;
        op.fill = Some(Fill::Solid(Color::opaque(0, 255, 0)));
        op
    }

    #[test]
    fn a_container_draws_its_background_then_its_children() {
        let mut renderer = renderer();
        let pixmap = renderer.render(&plan_of(
            80,
            60,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Container(container_op(
                Some(Fill::Solid(Color::opaque(0, 0, 255))),
                vec![DrawOp::Rect(child_rect())],
            ))],
        ));
        // The background fills the rounded box; the corner it rounds stays
        // empty, the way a rect's does.
        assert_eq!(pixel(&pixmap, 10, 10), (0, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 15, 30), (0, 0, 255, 255));
        // The child draws on top, at its absolute position.
        assert_eq!(pixel(&pixmap, 25, 25), (0, 255, 0, 255));
        assert_eq!(pixel(&pixmap, 55, 45), (0, 0, 255, 255));
    }

    #[test]
    fn a_container_without_a_fill_draws_only_its_children() {
        let mut renderer = renderer();
        let pixmap = renderer.render(&plan_of(
            80,
            60,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Container(container_op(
                None,
                vec![DrawOp::Rect(child_rect())],
            ))],
        ));
        assert_eq!(pixel(&pixmap, 15, 30), (0, 0, 0, 255));
        assert_eq!(pixel(&pixmap, 25, 25), (0, 255, 0, 255));
    }

    #[test]
    fn a_container_s_scale_grows_its_background_only() {
        let mut renderer = renderer();
        let mut op = container_op(
            Some(Fill::Solid(Color::opaque(0, 0, 255))),
            vec![DrawOp::Rect(child_rect())],
        );
        op.scale = 2.0;
        let pixmap = renderer.render(&plan_of(160, 120, None, vec![DrawOp::Container(op)]));
        // The background doubles around its top-left anchor: 60x40 grows to
        // cover (10..130, 10..90), away from its scaled rounded corners.
        assert_eq!(pixel(&pixmap, 70, 50), (0, 0, 255, 255));
        // The child is not scaled by its container: it stays a 20x20 rect
        // at (20, 20), so the point beside it shows background, not child.
        assert_eq!(pixel(&pixmap, 25, 25), (0, 255, 0, 255));
        assert_eq!(pixel(&pixmap, 60, 25), (0, 0, 255, 255));
    }

    #[test]
    fn a_container_s_opacity_blends_its_background_but_not_its_children() {
        let mut renderer = renderer();
        let mut op = container_op(
            Some(Fill::Solid(Color::opaque(0, 0, 255))),
            vec![DrawOp::Rect(child_rect())],
        );
        op.opacity = 0.5;
        let pixmap = renderer.render(&plan_of(
            80,
            60,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Container(op)],
        ));
        // Half blue over black in the background, full green in the child.
        assert_eq!(pixel(&pixmap, 15, 30), (0, 0, 128, 255));
        assert_eq!(pixel(&pixmap, 25, 25), (0, 255, 0, 255));
    }

    #[test]
    fn a_nested_container_draws_inside_its_parent() {
        let mut renderer = renderer();
        let nested = ContainerOp {
            x: 30.0,
            y: 20.0,
            w: 20.0,
            h: 20.0,
            radius: 0.0,
            opacity: 1.0,
            scale: 1.0,
            anchor: Anchor::TopLeft,
            fill: Some(Fill::Solid(Color::opaque(255, 255, 0))),
            ops: vec![DrawOp::Rect(child_rect())],
        };
        let pixmap = renderer.render(&plan_of(
            80,
            60,
            Some(Color::opaque(0, 0, 0)),
            vec![DrawOp::Container(container_op(
                Some(Fill::Solid(Color::opaque(0, 0, 255))),
                vec![DrawOp::Container(nested)],
            ))],
        ));
        // The parent's background, the nested background over it — in the
        // band the grandchild's rect does not cover — and the grandchild on
        // top of both.
        assert_eq!(pixel(&pixmap, 15, 15), (0, 0, 255, 255));
        assert_eq!(pixel(&pixmap, 45, 30), (255, 255, 0, 255));
        assert_eq!(pixel(&pixmap, 25, 25), (0, 255, 0, 255));
    }

    // The text rotation tests (design 12.4). The glyphs turn with the
    // block: each glyph's bitmap is rotated around the anchor, not only its
    // placement point — `a_rotated_text_turns_the_glyph_bitmaps` pins that.

    fn light_bbox(pixmap: &Pixmap) -> (i32, i32, i32, i32) {
        let mut bbox: Option<(i32, i32, i32, i32)> = None;
        for y in 0..pixmap.height() {
            for x in 0..pixmap.width() {
                if pixmap.pixel(x, y).is_some_and(|c| c.red() > 128) {
                    let (x0, y0, x1, y1) = bbox.unwrap_or((x as i32, y as i32, x as i32, y as i32));
                    bbox = Some((
                        x0.min(x as i32),
                        y0.min(y as i32),
                        x1.max(x as i32),
                        y1.max(y as i32),
                    ));
                }
            }
        }
        bbox.expect("the text drew something")
    }

    #[test]
    fn a_rotated_text_turns_the_glyph_bitmaps() {
        let mut renderer = renderer();
        let mut op = text_op();
        // A tall, narrow glyph: at rest the ink is taller than it is wide.
        op.text = "L".into();
        op.x = 100.0;
        op.y = 50.0;
        op.size = 60.0;
        op.line_height = 72.0;
        op.anchor = Anchor::Center;
        let upright = renderer.render(&plan_of(200, 100, None, vec![DrawOp::Text(op.clone())]));
        let (x0, y0, x1, y1) = light_bbox(&upright);
        assert!(y1 - y0 > x1 - x0, "upright bbox {x0}..{x1} by {y0}..{y1}");
        // A quarter turn clockwise: the block turns with the glyphs in it,
        // so the ink is wider than it is tall. An implementation that
        // rotated only the placement points would keep every glyph upright
        // and the ink taller than wide.
        op.rotation = 90.0;
        let turned = renderer.render(&plan_of(200, 100, None, vec![DrawOp::Text(op)]));
        let (x0, y0, x1, y1) = light_bbox(&turned);
        assert!(x1 - x0 > y1 - y0, "turned bbox {x0}..{x1} by {y0}..{y1}");
    }

    #[test]
    fn a_rotated_text_block_keeps_its_center_on_the_anchor() {
        let mut renderer = renderer();
        let mut op = text_op();
        op.x = 100.0;
        op.y = 50.0;
        op.anchor = Anchor::Center;
        let at_rest = renderer.render(&plan_of(200, 100, None, vec![DrawOp::Text(op.clone())]));
        op.rotation = 180.0;
        let turned_around = renderer.render(&plan_of(200, 100, None, vec![DrawOp::Text(op)]));
        let rest = light_bbox(&at_rest);
        let turned = light_bbox(&turned_around);
        // The block flips in place: its edges stay within two pixels of
        // where they were, so the center never leaves the anchor.
        for (rest_edge, turned_edge) in [
            (rest.0, turned.0),
            (rest.1, turned.1),
            (rest.2, turned.2),
            (rest.3, turned.3),
        ] {
            assert!(
                (rest_edge - turned_edge).abs() <= 2,
                "rest {rest:?} against turned {turned:?}"
            );
        }
    }

    #[test]
    fn a_rotated_text_child_of_a_container_turns_in_its_cell() {
        // A text child rotated 90 degrees around its own anchor: its cell
        // keeps the position the layout assigned, and the ink turns there.
        let mut renderer = renderer();
        let mut op = text_op();
        op.text = "L".into();
        op.x = 40.0;
        op.y = 50.0;
        op.size = 60.0;
        op.line_height = 72.0;
        op.anchor = Anchor::Center;
        op.rotation = 90.0;
        let container = ContainerOp {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 100.0,
            radius: 0.0,
            opacity: 1.0,
            scale: 1.0,
            anchor: Anchor::TopLeft,
            fill: None,
            ops: vec![DrawOp::Text(op)],
        };
        let pixmap = renderer.render(&plan_of(120, 120, None, vec![DrawOp::Container(container)]));
        let (x0, y0, x1, y1) = light_bbox(&pixmap);
        // Turned around the laid-out anchor point: wider than tall.
        assert!(x1 - x0 > y1 - y0, "bbox {x0}..{x1} by {y0}..{y1}");
        // And centered where the container placed the child.
        assert!(((x0 + x1) as f64 / 2.0 - 40.0).abs() <= 2.0);
        assert!(((y0 + y1) as f64 / 2.0 - 50.0).abs() <= 2.0);
    }

    // The measure tests: the renderer answers the planner's size question
    // from the same layout the drawing uses, so measured and drawn agree.

    #[test]
    fn the_measured_block_holds_the_drawn_ink() {
        let mut renderer = renderer();
        let op = text_op();
        let (w, h) = TextMeasurer::measure(&mut renderer, &op.spec());
        assert!(w > 0.0 && h > 0.0);
        assert_eq!(h, op.line_height);
        // The ink of the drawn text lies inside the measured block, with a
        // pixel of slack for the rounding of the glyph placement.
        let pixmap = renderer.render(&plan_of(400, 80, None, vec![DrawOp::Text(op)]));
        let (x0, y0, x1, y1) = light_bbox(&pixmap);
        assert!(x0 >= -1 && y0 >= 0, "bbox starts at {x0},{y0}");
        assert!(
            f64::from(x1) <= w + 1.0 && f64::from(y1) <= h + 1.0,
            "bbox {x0}..{x1} by {y0}..{y1} against {w}x{h}"
        );
    }

    #[test]
    fn measure_applies_max_lines_and_wrap_width() {
        let mut renderer = renderer();
        let mut op = text_op();
        op.text = "HHHH HHHH HHHH".into();
        op.wrap_width = Some(120.0);
        let (wide, tall) = TextMeasurer::measure(&mut renderer, &op.spec());
        // Three wrapped lines, none wider than the wrap width.
        assert_eq!(tall, 3.0 * op.line_height);
        assert!(wide <= 120.0, "measured width {wide}");
        op.max_lines = Some(1);
        let (wide, tall) = TextMeasurer::measure(&mut renderer, &op.spec());
        assert_eq!(tall, op.line_height);
        assert!(wide > 0.0 && wide <= 120.0, "measured width {wide}");
    }

    #[test]
    fn the_measured_size_ignores_the_item_scale() {
        let mut renderer = renderer();
        let mut op = text_op();
        let (w, h) = TextMeasurer::measure(&mut renderer, &op.spec());
        op.scale = 2.0;
        let (scaled_w, scaled_h) = TextMeasurer::measure(&mut renderer, &op.spec());
        // A text's own scale is a drawing transform: it does not change the
        // size a container lays the text against. The conversion into the
        // shared TextSpec is what keeps the scale out; were it to leak in,
        // these two measures would differ.
        assert_eq!((w, h), (scaled_w, scaled_h));
    }

    #[test]
    fn measuring_a_text_with_unknown_fonts_answers_zero() {
        let mut renderer = renderer();
        let mut op = text_op();
        op.font = "unknown".into();
        assert_eq!(TextMeasurer::measure(&mut renderer, &op.spec()), (0.0, 0.0));
    }
}
