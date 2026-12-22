//! The PNG preview: the same layout tree drawn with tiny-skia and the
//! shared text shaper. The preview is a preview of the same geometry the
//! checker measured and the SVG wrote — not a second implementation.

use std::collections::HashMap;

use cosmic_text::SwashContent;
use tiny_skia::{
    Color as SkColor, ColorU8, FillRule, LinearGradient, Paint, Path, PathBuilder, Pixmap, Point,
    PremultipliedColorU8, Rect, Shader, SpreadMode, Stroke, Transform,
};

use layout_core::TextSystem;

use crate::color::Color;
use crate::layout::{BBox, Body, LaidFrame, Node};
use crate::raw::Fit;
use crate::resolve::{Arrow, Fill};

/// How far a circle bulges on a quarter turn, as a cubic curve's handle
/// length against the radius.
const KAPPA: f32 = 0.5522848;

/// The pixel size of an encoded image, read from its header: a PNG or a
/// JPEG. `None` for bytes in any other form, so the adapter can reject a
/// file before it renders.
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
    Some(pixmap)
}

/// Draws the laid frames into pixel buffers, in order, later on top.
///
/// The fonts live in the shared [`TextSystem`] of `layout-core`, built from
/// the design's files alone; this struct holds the images and the drawing.
#[derive(Debug)]
pub struct Renderer {
    /// The closed font database, the shaper and the glyph cache.
    text: TextSystem,
    /// The decoded images, keyed by the source name: the path as written in
    /// the design, after variable substitution.
    images: HashMap<String, Pixmap>,
}

/// The renderer answers the size question for the layout, so the dimension
/// an image leaves unset can follow the image's aspect ratio.
impl crate::layout::ImageSizes for Renderer {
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

    /// Decodes the image bytes into the cache, keyed by the source name.
    /// Every source that is not a PNG or a JPEG is reported by its name;
    /// the sources that decode stay cached either way.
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

    /// The names the fonts were registered under, in alphabetical order.
    pub fn font_names(&self) -> Vec<String> {
        self.text.font_names()
    }

    /// One frame, drawn into a fresh pixel buffer, in draw order, later on
    /// top.
    pub fn render(&mut self, frame: &LaidFrame) -> Pixmap {
        let width = frame.width.round() as u32;
        let height = frame.height.round() as u32;
        let mut pixmap = Pixmap::new(width.max(1), height.max(1)).expect("the frame has a size");
        if width == 0 || height == 0 {
            return pixmap;
        }
        match &frame.background {
            Some(crate::resolve::Background::Fill(fill)) => {
                if let Some(shader) = shader_of(Some(fill), 1.0, &full_box(frame)) {
                    let paint = Paint {
                        shader,
                        anti_alias: true,
                        ..Paint::default()
                    };
                    pixmap.fill_rect(
                        Rect::from_xywh(0.0, 0.0, width as f32, height as f32)
                            .expect("the frame has a size"),
                        &paint,
                        Transform::identity(),
                        None,
                    );
                }
            }
            // A background image fills the frame by its fit. A source whose
            // pixels were never loaded leaves the transparent frame.
            Some(crate::resolve::Background::Image { path, fit }) => {
                if let Some(image) = self.images.get(path) {
                    let (dest, source) = fit_rects(
                        f64::from(pixmap.width()),
                        f64::from(pixmap.height()),
                        f64::from(image.width()),
                        f64::from(image.height()),
                        *fit,
                    );
                    blit(
                        &mut pixmap,
                        image,
                        source,
                        (dest.x, dest.y, dest.w, dest.h),
                        1.0,
                    );
                }
            }
            None => {}
        }
        let mut state = Draw {
            text: &mut self.text,
            images: &self.images,
        };
        for node in &frame.nodes {
            state.draw_node(&mut pixmap, node);
        }
        pixmap
    }
}

/// The frame's full box, for a gradient that spans it.
fn full_box(frame: &LaidFrame) -> BBox {
    BBox {
        x: 0.0,
        y: 0.0,
        w: frame.width,
        h: frame.height,
    }
}

/// The drawing state: what a node's paint needs.
struct Draw<'a> {
    text: &'a mut TextSystem,
    images: &'a HashMap<String, Pixmap>,
}

impl Draw<'_> {
    fn draw_node(&mut self, pixmap: &mut Pixmap, node: &Node) {
        match &node.body {
            Body::Group => {}
            Body::Rect {
                radius,
                fill,
                stroke,
            } => {
                draw_rounded(
                    pixmap,
                    &node.box_,
                    radius.unwrap_or(0.0),
                    fill.as_ref(),
                    stroke.as_ref(),
                    node.common.opacity,
                );
            }
            Body::Container { radius, fill, .. } => {
                draw_rounded(
                    pixmap,
                    &node.box_,
                    radius.unwrap_or(0.0),
                    fill.as_ref(),
                    None,
                    node.common.opacity,
                );
            }
            Body::Image { path, fit } => {
                if let Some(image) = self.images.get(path) {
                    let (dest, source) = fit_rects(
                        node.box_.w,
                        node.box_.h,
                        f64::from(image.width()),
                        f64::from(image.height()),
                        *fit,
                    );
                    blit(
                        pixmap,
                        image,
                        source,
                        (node.box_.x + dest.x, node.box_.y + dest.y, dest.w, dest.h),
                        node.common.opacity,
                    );
                }
            }
            Body::Text {
                paint, wrap_width, ..
            } => {
                self.draw_text(pixmap, node.box_, paint, *wrap_width);
            }
            Body::Connector(connector) => {
                self.draw_connector(pixmap, connector);
            }
        }
        for child in &node.children {
            self.draw_node(pixmap, child);
        }
    }

    /// One text: the lines come from the shared shaper, so the drawn glyphs
    /// are the shaped ones, each shifted by the box's top-left corner.
    fn draw_text(
        &mut self,
        pixmap: &mut Pixmap,
        box_: BBox,
        paint: &crate::layout::TextPaint,
        wrap_width: Option<f64>,
    ) {
        let Some(lines) = self.text.layout(&paint.spec(wrap_width)) else {
            return;
        };
        for line in &lines {
            // The line starts where its alignment puts it inside the box,
            // the same shift the SVG emitter writes.
            let offset = match paint.align {
                layout_core::Align::Left => 0.0,
                layout_core::Align::Center => (box_.w - f64::from(line.width)) / 2.0,
                layout_core::Align::Right => box_.w - f64::from(line.width),
            };
            for glyph in &line.glyphs {
                let physical = glyph.physical(
                    (
                        (box_.x + offset) as f32,
                        (box_.y + f64::from(line.line_y)) as f32,
                    ),
                    1.0,
                );
                let Some(image) = self.text.glyph_image(physical.cache_key) else {
                    continue;
                };
                let x = physical.x + image.placement.left;
                let y = physical.y - image.placement.top;
                draw_glyph(pixmap, x, y, image, paint, 1.0);
            }
        }
    }

    /// One connector: its route as a stroked path, and its arrowheads as
    /// filled triangles at the trimmed endpoints.
    fn draw_connector(&mut self, pixmap: &mut Pixmap, connector: &crate::layout::LaidConnector) {
        if connector.route.len() < 2 || connector.stroke.width <= 0.0 {
            return;
        }
        let mut builder = PathBuilder::new();
        for (index, point) in connector.route.iter().enumerate() {
            if index == 0 {
                builder.move_to(point.0 as f32, point.1 as f32);
            } else {
                builder.line_to(point.0 as f32, point.1 as f32);
            }
        }
        if let Some(path) = builder.finish() {
            let paint = Paint {
                shader: Shader::SolidColor(sk_color(connector.stroke.color, connector.opacity)),
                anti_alias: true,
                ..Paint::default()
            };
            let stroke = Stroke {
                width: connector.stroke.width as f32,
                miter_limit: 4.0,
                line_cap: tiny_skia::LineCap::Butt,
                line_join: tiny_skia::LineJoin::Miter,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
        for (at_start,) in [
            (connector.arrow == Arrow::End || connector.arrow == Arrow::Both,),
            (connector.arrow == Arrow::Start || connector.arrow == Arrow::Both,),
        ] {
            if !at_start {
                continue;
            }
            if let Some((tip, direction)) = arrow_direction(&connector.route, at_start) {
                let (dx, dy) = if at_start {
                    (-direction.0, -direction.1)
                } else {
                    direction
                };
                let base = (
                    tip.0 - dx * crate::lint::ARROW_LENGTH,
                    tip.1 - dy * crate::lint::ARROW_LENGTH,
                );
                let perp = (-dy, dx);
                let mut builder = PathBuilder::new();
                builder.move_to(tip.0 as f32, tip.1 as f32);
                builder.line_to(
                    (base.0 + perp.0 * crate::lint::ARROW_HALF_WIDTH) as f32,
                    (base.1 + perp.1 * crate::lint::ARROW_HALF_WIDTH) as f32,
                );
                builder.line_to(
                    (base.0 - perp.0 * crate::lint::ARROW_HALF_WIDTH) as f32,
                    (base.1 - perp.1 * crate::lint::ARROW_HALF_WIDTH) as f32,
                );
                builder.close();
                if let Some(path) = builder.finish() {
                    let paint = Paint {
                        shader: Shader::SolidColor(sk_color(
                            connector.stroke.color,
                            connector.opacity,
                        )),
                        anti_alias: true,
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
        }
    }
}

/// The endpoint of a route and the route's direction there: the start when
/// `at_start`, else the end.
fn arrow_direction(route: &[(f64, f64)], at_start: bool) -> Option<((f64, f64), (f64, f64))> {
    if route.len() < 2 {
        return None;
    }
    let (a, b) = if at_start {
        (route[0], route[1])
    } else {
        (route[route.len() - 2], route[route.len() - 1])
    };
    let length = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let direction = if length == 0.0 {
        (1.0, 0.0)
    } else {
        ((b.0 - a.0) / length, (b.1 - a.1) / length)
    };
    Some((if at_start { a } else { b }, direction))
}

/// One rectangle or container background, with its rounded corners, fill
/// and stroke.
fn draw_rounded(
    pixmap: &mut Pixmap,
    box_: &BBox,
    radius: f64,
    fill: Option<&Fill>,
    stroke: Option<&crate::resolve::Stroke>,
    opacity: f64,
) {
    let path = rect_path(
        box_.x as f32,
        box_.y as f32,
        box_.w as f32,
        box_.h as f32,
        radius as f32,
    );
    let Some(path) = path else {
        return;
    };
    if let Some(shader) = shader_of(fill, opacity, box_) {
        let paint = Paint {
            shader,
            anti_alias: true,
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
    if let Some(stroke) = stroke {
        let paint = Paint {
            shader: Shader::SolidColor(sk_color(stroke.color, opacity)),
            anti_alias: true,
            ..Paint::default()
        };
        let stroke = Stroke {
            width: stroke.width as f32,
            miter_limit: 4.0,
            line_cap: tiny_skia::LineCap::Butt,
            line_join: tiny_skia::LineJoin::Miter,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

/// A rectangle as a path: plain lines with no radius, or four lines and
/// four cubic curves rounding the corners. Nothing with a non-positive
/// side.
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

/// The fit's two rectangles: where the image lands inside the box, and
/// which piece of the image fills it. `stretch` maps the whole image onto
/// the whole box; `contain` scales to fit inside, centered; `cover` scales
/// to cover and crops the overflow, centered.
fn fit_rects(box_w: f64, box_h: f64, image_w: f64, image_h: f64, fit: Fit) -> (BBox, BBox) {
    match fit {
        Fit::Stretch => (
            BBox {
                x: 0.0,
                y: 0.0,
                w: box_w,
                h: box_h,
            },
            BBox {
                x: 0.0,
                y: 0.0,
                w: image_w,
                h: image_h,
            },
        ),
        Fit::Contain => {
            let factor = (box_w / image_w).min(box_h / image_h);
            let (w, h) = (image_w * factor, image_h * factor);
            (
                BBox {
                    x: (box_w - w) / 2.0,
                    y: (box_h - h) / 2.0,
                    w,
                    h,
                },
                BBox {
                    x: 0.0,
                    y: 0.0,
                    w: image_w,
                    h: image_h,
                },
            )
        }
        Fit::Cover => {
            let factor = (box_w / image_w).max(box_h / image_h);
            let (w, h) = ((box_w / factor).min(image_w), (box_h / factor).min(image_h));
            (
                BBox {
                    x: 0.0,
                    y: 0.0,
                    w: box_w,
                    h: box_h,
                },
                BBox {
                    x: (image_w - w) / 2.0,
                    y: (image_h - h) / 2.0,
                    w,
                    h,
                },
            )
        }
    }
}

/// Draws `source`'s rectangle onto the destination rectangle, nearest
/// neighbor: a canvas pixel takes the source pixel its center maps onto, in
/// f64 arithmetic, so the same layout and the same pixels draw
/// byte-identical output.
fn blit(
    pixmap: &mut Pixmap,
    source: &Pixmap,
    source_rect: BBox,
    dest: (f64, f64, f64, f64),
    opacity: f64,
) {
    let (sx, sy, sw, sh) = (source_rect.x, source_rect.y, source_rect.w, source_rect.h);
    let (dx, dy, dw, dh) = dest;
    if sw <= 0.0 || sh <= 0.0 || dw <= 0.0 || dh <= 0.0 {
        return;
    }
    let frame_w = pixmap.width() as i32;
    let frame_h = pixmap.height() as i32;
    let left = (dx.floor() as i32).max(0);
    let top = (dy.floor() as i32).max(0);
    let right = ((dx + dw).ceil() as i32).min(frame_w);
    let bottom = ((dy + dh).ceil() as i32).min(frame_h);
    if left >= right || top >= bottom {
        return;
    }
    let source_w = f64::from(source.width());
    let source_h = f64::from(source.height());
    let frame_width = pixmap.width();
    let source_pixels = source.pixels();
    let pixels = pixmap.pixels_mut();
    for py in top..bottom {
        for px in left..right {
            let column = ((px as f64 + 0.5 - dx) * sw / dw).floor();
            if column < 0.0 || column >= sw {
                continue;
            }
            let row = ((py as f64 + 0.5 - dy) * sh / dh).floor();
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
            let index = (py as u32 * frame_width + px as u32) as usize;
            blend_over(
                pixels,
                index,
                (pixel.red(), pixel.green(), pixel.blue()),
                cover,
            );
        }
    }
}

/// One glyph image blended onto the buffer, source over, in the text's own
/// color.
fn draw_glyph(
    pixmap: &mut Pixmap,
    x: i32,
    y: i32,
    image: &cosmic_text::SwashImage,
    paint: &crate::layout::TextPaint,
    opacity: f64,
) {
    let alpha = scaled_alpha(paint.color.a, opacity);
    let width = image.placement.width as i32;
    let height = image.placement.height as i32;
    let frame_width = pixmap.width();
    let frame_height = pixmap.height();
    let pixels = pixmap.pixels_mut();
    for off_y in 0..height {
        for off_x in 0..width {
            let px = x + off_x;
            let py = y + off_y;
            if px < 0 || py < 0 || px >= frame_width as i32 || py >= frame_height as i32 {
                continue;
            }
            let index_in = (off_y * width + off_x) as usize;
            let pixel_index = (py as u32 * frame_width + px as u32) as usize;
            let (source_r, source_g, source_b, coverage) = match image.content {
                SwashContent::Color => {
                    let at = index_in * 4;
                    (
                        image.data.get(at).copied().unwrap_or(0),
                        image.data.get(at + 1).copied().unwrap_or(0),
                        image.data.get(at + 2).copied().unwrap_or(0),
                        image.data.get(at + 3).copied().unwrap_or(0),
                    )
                }
                // An alpha mask draws in the text's own color.
                _ => (
                    paint.color.r,
                    paint.color.g,
                    paint.color.b,
                    image.data.get(index_in).copied().unwrap_or(0),
                ),
            };
            let cover = (u32::from(coverage) * u32::from(alpha) / 255) as u8;
            blend_over(pixels, pixel_index, (source_r, source_g, source_b), cover);
        }
    }
}

/// One alpha channel under an opacity, rounded to the nearest byte.
fn scaled_alpha(alpha: u8, opacity: f64) -> u8 {
    (f64::from(alpha) * opacity).round().clamp(0.0, 255.0) as u8
}

/// Blends one straight-RGBA source pixel with coverage `cover` (0 to 255)
/// over a premultiplied canvas pixel, source over.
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
    SkColor::from_rgba8(color.r, color.g, color.b, scaled_alpha(color.a, opacity))
}

/// The paint for a fill over a box.
fn shader_of(fill: Option<&Fill>, opacity: f64, box_: &BBox) -> Option<Shader<'static>> {
    match fill {
        Some(Fill::Solid(color)) => Some(Shader::SolidColor(sk_color(*color, opacity))),
        Some(Fill::Gradient(gradient)) => {
            let ((start_x, start_y), (end_x, end_y)) = gradient.direction.endpoints(
                box_.x as f32,
                box_.y as f32,
                box_.w as f32,
                box_.h as f32,
            );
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
                // A gradient over a degenerate box paints its first color.
                gradient
                    .colors
                    .first()
                    .map(|color| Shader::SolidColor(sk_color(*color, opacity)))
            })
        }
        None => None,
    }
}
