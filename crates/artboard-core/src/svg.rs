//! The hand-written SVG emitter: the element order and the number
//! formatting stay ours, so the same layout emits the same bytes every
//! time. Text is written as positioned `<text>` runs with the font-family
//! name and explicit coordinates; images are embedded as data URIs when
//! their bytes are known, and referenced by their written path when they
//! are not.

use layout_core::{Align, TextSystem};

use crate::color::{Color, Gradient};
use crate::layout::{BBox, Body, LaidFrame, Node};
use crate::lint::{ARROW_HALF_WIDTH, ARROW_LENGTH};

/// The images an emitter embeds: the mime type and the bytes of one image,
/// by its path as written after variable substitution.
pub trait ImageSource {
    /// The mime type and bytes of one image, or `None` when the emitter
    /// does not know them.
    fn data(&self, source: &str) -> Option<(&'static str, &[u8])>;
}

/// An emitter that knows no images: every image is referenced by its
/// written path instead of embedded.
pub struct NoImages;

impl ImageSource for NoImages {
    fn data(&self, _source: &str) -> Option<(&'static str, &[u8])> {
        None
    }
}

/// Emits one frame as an SVG document, with a trailing newline.
pub fn emit(frame: &LaidFrame, text_system: &mut TextSystem, images: &impl ImageSource) -> String {
    let mut out = String::new();
    let mut gradients = Gradients::default();
    out.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\">\n",
        whole(frame.width),
        whole(frame.height),
        whole(frame.width),
        whole(frame.height)
    ));
    let full = BBox {
        x: 0.0,
        y: 0.0,
        w: frame.width,
        h: frame.height,
    };
    match &frame.background {
        Some(crate::resolve::Background::Fill(fill)) => {
            let paint = gradients.paint(Some(fill), 1.0);
            out.push_str(&format!(
                "  <rect x=\"0.00\" y=\"0.00\" width=\"{}\" height=\"{}\" {}></rect>\n",
                num(frame.width),
                num(frame.height),
                paint
            ));
        }
        Some(crate::resolve::Background::Image { path, fit }) => {
            out.push_str(&image_element(path, *fit, &full, images));
        }
        // Without a background the frame is transparent and the SVG has no
        // background rect.
        None => {}
    }
    for node in &frame.nodes {
        emit_node(node, text_system, images, &mut gradients, &mut out);
    }
    for (id, gradient) in &gradients.assigned {
        out.push_str(&gradient_element(id, gradient.clone()));
    }
    out.push_str("</svg>\n");
    out
}

/// Emits one node and its children, in draw order — a container's
/// background first, then its children; a group draws nothing.
fn emit_node(
    node: &Node,
    text_system: &mut TextSystem,
    images: &impl ImageSource,
    gradients: &mut Gradients,
    out: &mut String,
) {
    match &node.body {
        Body::Group => {}
        Body::Rect {
            radius,
            fill,
            stroke,
        } => {
            out.push_str(&rect_element(
                &node.box_,
                *radius,
                fill.as_ref(),
                stroke.as_ref(),
                node.common.opacity,
                gradients,
            ));
        }
        Body::Container { radius, fill, .. } => {
            out.push_str(&rect_element(
                &node.box_,
                *radius,
                fill.as_ref(),
                None,
                node.common.opacity,
                gradients,
            ));
        }
        Body::Image { path, fit } => {
            out.push_str(&image_element(path, *fit, &node.box_, images));
        }
        Body::Text {
            paint, wrap_width, ..
        } => {
            out.push_str(&text_element(
                node.box_,
                paint.clone(),
                *wrap_width,
                text_system,
            ));
        }
        Body::Connector(connector) => {
            out.push_str(&connector_element(connector));
        }
    }
    for child in &node.children {
        emit_node(child, text_system, images, gradients, out);
    }
}

/// The gradient ids a document has assigned, in order; the definitions are
/// written at the end, so the elements come before the defs like the
/// number formatting, one order for the whole file.
#[derive(Default)]
struct Gradients {
    assigned: Vec<(String, Gradient)>,
}

impl Gradients {
    /// The paint attribute of a fill: a color, a gradient reference, or
    /// nothing to draw.
    fn paint(&mut self, fill: Option<&crate::resolve::Fill>, opacity: f64) -> String {
        let Some(fill) = fill else {
            return "fill=\"none\"".to_owned();
        };
        match fill {
            crate::resolve::Fill::Solid(color) => {
                format!("fill=\"{}\"", color_of(*color, opacity))
            }
            crate::resolve::Fill::Gradient(gradient) => {
                let id = self.assign((*gradient).clone());
                format!("fill=\"url(#{id})\"")
            }
        }
    }

    /// The id of a gradient, assigned in first-seen order.
    fn assign(&mut self, gradient: Gradient) -> String {
        let id = format!("gradient-{}", self.assigned.len());
        self.assigned.push((id.clone(), gradient));
        id
    }
}

/// One rectangle, with its radius, fill and stroke. Nothing with a
/// non-positive side.
fn rect_element(
    box_: &BBox,
    radius: Option<f64>,
    fill: Option<&crate::resolve::Fill>,
    stroke: Option<&crate::resolve::Stroke>,
    opacity: f64,
    gradients: &mut Gradients,
) -> String {
    if box_.w <= 0.0 || box_.h <= 0.0 {
        return String::new();
    }
    let fill_paint = gradients.paint(fill, opacity);
    let radius_attr = radius
        .filter(|radius| *radius > 0.0)
        .map(|radius| format!(" rx=\"{}\" ry=\"{}\"", num(radius), num(radius)))
        .unwrap_or_default();
    let stroke_attr = stroke
        .map(|stroke| {
            format!(
                " stroke=\"{}\" stroke-width=\"{}\"",
                color_of(stroke.color, opacity),
                num(stroke.width)
            )
        })
        .unwrap_or_default();
    format!(
        "  <rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"{} {}{}></rect>\n",
        num(box_.x),
        num(box_.y),
        num(box_.w),
        num(box_.h),
        radius_attr,
        fill_paint,
        stroke_attr
    )
}

/// One image over its box, embedded as a data URI when the bytes are
/// known, referenced by its written path when they are not.
fn image_element(
    path: &str,
    fit: crate::raw::Fit,
    box_: &BBox,
    images: &impl ImageSource,
) -> String {
    if box_.w <= 0.0 || box_.h <= 0.0 {
        return String::new();
    }
    let href = match images.data(path) {
        Some((mime, bytes)) => format!("data:{mime};base64,{}", base64(bytes)),
        None => escape(path),
    };
    // The fit is the viewer's job: `none` stretches, `meet` contains,
    // `slice` covers, each keeping the center.
    let preserve = match fit {
        crate::raw::Fit::Stretch => "none",
        crate::raw::Fit::Contain => "xMidYMid meet",
        crate::raw::Fit::Cover => "xMidYMid slice",
    };
    format!(
        "  <image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"{}\" href=\"{}\"></image>\n",
        num(box_.x),
        num(box_.y),
        num(box_.w),
        num(box_.h),
        preserve,
        href
    )
}

/// One text: positioned runs, one per shaped line, each with the font
/// family's name, the size, and the baseline's coordinate. The lines come
/// from the shared shaper, so the runs are the shaped ones.
fn text_element(
    box_: BBox,
    paint: crate::layout::TextPaint,
    wrap_width: Option<f64>,
    text_system: &mut TextSystem,
) -> String {
    let Some(lines) = text_system.layout(&paint.spec(wrap_width)) else {
        return String::new();
    };
    let family = text_system
        .family_name(&paint.font)
        .unwrap_or(&paint.font)
        .to_owned();
    let fill = color_of(paint.color, 1.0);
    let mut out = String::new();
    for line in &lines {
        // The line starts where its alignment puts it inside the box.
        let offset = match paint.align {
            Align::Left => 0.0,
            Align::Center => (box_.w - f64::from(line.width)) / 2.0,
            Align::Right => box_.w - f64::from(line.width),
        };
        let x = box_.x + offset;
        let y = box_.y + f64::from(line.line_y);
        out.push_str(&format!(
            "  <text x=\"{}\" y=\"{}\" font-family=\"{}\" font-size=\"{}\" fill=\"{}\">{}</text>\n",
            num(x),
            num(y),
            escape(&family),
            num(paint.size),
            fill,
            escape(&line.text)
        ));
    }
    out
}

/// One connector: its route as a stroked path, and its arrowheads as
/// filled triangles at the trimmed endpoints, in the stroke's color.
fn connector_element(connector: &crate::layout::LaidConnector) -> String {
    if connector.route.len() < 2 {
        return String::new();
    }
    let color = color_of(connector.stroke.color, connector.opacity);
    let mut d = String::new();
    for (index, point) in connector.route.iter().enumerate() {
        let command = if index == 0 { "M" } else { "L" };
        d.push_str(&format!("{} {} {} ", command, num(point.0), num(point.1)));
    }
    let mut out = format!(
        "  <path d=\"{}\" stroke=\"{}\" stroke-width=\"{}\" fill=\"none\"></path>\n",
        d.trim_end(),
        color,
        num(connector.stroke.width)
    );
    // The arrowheads: at the end, at the start, or both, each pointing
    // along the route's direction at that endpoint.
    let directions = [
        (
            connector.arrow == crate::resolve::Arrow::End
                || connector.arrow == crate::resolve::Arrow::Both,
            false,
        ),
        (
            connector.arrow == crate::resolve::Arrow::Start
                || connector.arrow == crate::resolve::Arrow::Both,
            true,
        ),
    ];
    for (drawn, at_start) in directions {
        if !drawn {
            continue;
        }
        if let Some((tip, direction)) = endpoint_direction(&connector.route, at_start) {
            let (dx, dy) = if at_start {
                (-direction.0, -direction.1)
            } else {
                direction
            };
            let base = (tip.0 - dx * ARROW_LENGTH, tip.1 - dy * ARROW_LENGTH);
            let perp = (-dy, dx);
            let wing1 = (
                base.0 + perp.0 * ARROW_HALF_WIDTH,
                base.1 + perp.1 * ARROW_HALF_WIDTH,
            );
            let wing2 = (
                base.0 - perp.0 * ARROW_HALF_WIDTH,
                base.1 - perp.1 * ARROW_HALF_WIDTH,
            );
            out.push_str(&format!(
                "  <path d=\"M {} {} L {} {} L {} {} Z\" fill=\"{}\"></path>\n",
                num(tip.0),
                num(tip.1),
                num(wing1.0),
                num(wing1.1),
                num(wing2.0),
                num(wing2.1),
                color
            ));
        }
    }
    out
}

/// The endpoint of a route and the route's direction there: the start when
/// `at_start`, else the end.
fn endpoint_direction(route: &[(f64, f64)], at_start: bool) -> Option<((f64, f64), (f64, f64))> {
    if route.len() < 2 {
        return None;
    }
    if at_start {
        let (a, b) = (route[0], route[1]);
        let length = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let direction = if length == 0.0 {
            (1.0, 0.0)
        } else {
            ((b.0 - a.0) / length, (b.1 - a.1) / length)
        };
        Some((a, direction))
    } else {
        let a = route[route.len() - 2];
        let b = route[route.len() - 1];
        let length = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let direction = if length == 0.0 {
            (1.0, 0.0)
        } else {
            ((b.0 - a.0) / length, (b.1 - a.1) / length)
        };
        Some((b, direction))
    }
}

/// One gradient's definition, written into the document's defs.
fn gradient_element(id: &str, gradient: Gradient) -> String {
    let ((sx, sy), (ex, ey)) = gradient.direction.endpoints(0.0, 0.0, 1.0, 1.0);
    // The gradient is defined in object bounding-box units, so one
    // definition serves the box it paints: the direction's endpoints run
    // across the unit square.
    let _ = (sx, sy, ex, ey);
    let (x1, y1, x2, y2) = match gradient.direction {
        crate::color::Direction::Down => ("0", "0", "0", "1"),
        crate::color::Direction::Up => ("0", "1", "0", "0"),
        crate::color::Direction::Left => ("1", "0", "0", "0"),
        crate::color::Direction::Right => ("0", "0", "1", "0"),
        crate::color::Direction::DownRight => ("0", "0", "1", "1"),
        crate::color::Direction::DownLeft => ("1", "0", "0", "1"),
    };
    let stops = gradient
        .colors
        .iter()
        .enumerate()
        .map(|(index, color)| {
            let at = index as f64 / (gradient.colors.len() - 1) as f64;
            format!(
                "      <stop offset=\"{}\" stop-color=\"{}\"></stop>\n",
                num(at),
                color_of(*color, 1.0)
            )
        })
        .collect::<String>();
    format!(
        "    <linearGradient id=\"{}\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">\n{}    </linearGradient>\n",
        id, x1, y1, x2, y2, stops
    )
}

/// A color as the SVG writes it: hex, with the alpha when it is not fully
/// opaque, under the item's opacity.
fn color_of(color: Color, opacity: f64) -> String {
    let alpha = (f64::from(color.a) / 255.0 * opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    if alpha == 255 {
        format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b)
    } else {
        format!(
            "#{:02x}{:02x}{:02x}{:02x}",
            color.r, color.g, color.b, alpha
        )
    }
}

/// A number at the emitter's fixed precision: two decimals.
fn num(value: f64) -> String {
    format!("{value:.2}")
}

/// A whole number: the canvas size, as the output table wrote it.
fn whole(value: f64) -> String {
    format!("{}", value.round() as i64)
}

/// The five characters XML takes exception to, escaped.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// The standard base64 alphabet, no padding omitted: the one encoding the
/// data URIs use.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).map_or(0, |b| u32::from(*b));
        let b2 = chunk.get(2).map_or(0, |b| u32::from(*b));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(triple >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[triple as usize & 63] as char
        } else {
            '='
        });
    }
    out
}
