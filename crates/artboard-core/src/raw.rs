//! The design file exactly as the file states it, before substitution.

use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer},
};

use crate::value::{Anchor, RawValue};

// The nine anchors, the pixel-or-percent values and the text alignment are
// layout-core's, shared with reel; they stay reachable here, where the
// design file parses them.
pub use layout_core::Align;

/// The whole design as written: the output size, the substitution tables,
/// and the frames.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawDesign {
    pub output: RawOutput,
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    #[serde(default)]
    pub fonts: BTreeMap<String, String>,
    #[serde(default)]
    pub palette: BTreeMap<String, RawColor>,
    pub frames: Vec<RawFrame>,
}

/// The size of the canvas every frame draws on.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawOutput {
    pub width: u32,
    pub height: u32,
}

/// One frame: a picture on the canvas, with its own id, background, grid
/// and items. Each frame exports to its own SVG, named by its id.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawFrame {
    pub id: String,
    /// What is behind the items: a color, a gradient, or an image with its
    /// fit. Without it the frame is transparent and the SVG has no
    /// background rect.
    pub background: Option<RawBackground>,
    /// The step, in pixels, the `off_grid` warning measures against.
    pub grid: Option<f64>,
    /// The items, in file order; later on top.
    #[serde(default)]
    pub items: Vec<RawItem>,
}

/// One drawable item: a rectangle, a piece of text, an image, a group, a
/// `row` or `column` container, a `grid` container, or a connector, told
/// apart by its `type`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RawItem {
    Rect(RawRect),
    Text(RawText),
    Image(RawImage),
    Group(RawGroup),
    Row(RawContainer),
    Column(RawContainer),
    Grid(RawGrid),
    Connector(RawConnector),
}

/// The keys every item may carry, in the form the item tables write them.
/// Each concrete item type repeats the ones it owns.
///
/// `allow` and `reason` silence rules on the item (design 6.4): the rule
/// ids are checked at resolve time, and `reason` must be a non-empty
/// sentence.
pub fn allow_schema(_gen: &mut schemars::generate::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "array",
        "items": { "type": "string" },
        "description": "the rule ids this item may break: overlap, canvas_overflow, text_overflow, missing_glyph, connector_crosses, contrast, spacing, off_grid, radius; a reason is required beside them"
    })
}

/// A rectangle with optional rounded corners, fill and stroke.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawRect {
    /// Where the rectangle sits, in pixels or percents of the output. An
    /// item inside a `row` or `column` is placed by that container: a child
    /// names no x or y (`INPUT_LAYOUT`).
    pub x: Option<RawValue>,
    /// Where the rectangle sits vertically.
    pub y: Option<RawValue>,
    pub w: RawValue,
    pub h: RawValue,
    /// Rounded corners, in pixels or a percentage of the output width.
    pub radius: Option<RawValue>,
    /// A color or a gradient.
    pub fill: Option<RawFill>,
    /// The outline: a color and a width.
    pub stroke: Option<RawStroke>,
    /// A plain number from 0.0 (transparent) to 1.0 (opaque); default 1.
    pub opacity: Option<f64>,
    /// The point of the item that `x` and `y` place; `top_left` when absent.
    pub anchor: Option<Anchor>,
    pub id: Option<String>,
    #[schemars(schema_with = "allow_schema")]
    pub allow: Option<Vec<String>>,
    /// One sentence saying why the rules in `allow` may be broken.
    pub reason: Option<String>,
}

/// A piece of text with its font, size and color.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawText {
    /// Where the text sits, in pixels or percents of the output.
    pub x: Option<RawValue>,
    /// Where the text sits vertically.
    pub y: Option<RawValue>,
    /// The words, with `${vars}` substituted.
    pub text: String,
    /// The font to shape with, by its name under `[fonts]`.
    pub font: String,
    /// Fonts tried in order for characters the first font has no glyph for.
    #[serde(default)]
    pub fallback: Vec<String>,
    /// The size in pixels.
    pub size: f64,
    /// The distance from one line's top to the next's; default 1.2 × size.
    pub line_height: Option<f64>,
    pub color: RawColor,
    /// How the lines line up: `left` when absent.
    pub align: Option<Align>,
    /// The width the text wraps at, in pixels or percents of the output
    /// width.
    pub w: Option<RawValue>,
    /// The box height, in pixels or percents of the output height; the
    /// `text_overflow` rule checks the shaped text against it.
    pub h: Option<RawValue>,
    pub opacity: Option<f64>,
    pub anchor: Option<Anchor>,
    pub id: Option<String>,
    #[schemars(schema_with = "allow_schema")]
    pub allow: Option<Vec<String>>,
    pub reason: Option<String>,
}

/// An image layer: the file it loads, where it sits, one or both of its
/// sizes, and how it meets its box.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawImage {
    /// The path of the image file, relative to the design file, with
    /// `${vars}` substituted. PNG or JPEG.
    pub path: String,
    pub x: Option<RawValue>,
    pub y: Option<RawValue>,
    /// The width in pixels or percents of the output width. When only one
    /// size is given the other follows from the image's aspect ratio.
    pub w: Option<RawValue>,
    pub h: Option<RawValue>,
    /// How the image meets its box; `stretch` when absent.
    pub fit: Option<Fit>,
    pub opacity: Option<f64>,
    pub anchor: Option<Anchor>,
    pub id: Option<String>,
    #[schemars(schema_with = "allow_schema")]
    pub allow: Option<Vec<String>>,
    pub reason: Option<String>,
}

/// A group: it holds children that keep their own `x` and `y`, relative to
/// the group's origin; moving the group moves them all. The group draws
/// nothing and has no size of its own: its box is the union of its
/// children's, and it has no anchor.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawGroup {
    /// Where the group's origin sits, in pixels or percents of the output.
    /// A group inside a `row` or `column` is placed by that container.
    pub x: Option<RawValue>,
    pub y: Option<RawValue>,
    pub id: Option<String>,
    #[schemars(schema_with = "allow_schema")]
    pub allow: Option<Vec<String>>,
    pub reason: Option<String>,
    /// The children, in order, each placed by its own `x` and `y`.
    #[serde(default)]
    pub items: Vec<RawItem>,
}

/// A `row` or `column` container: it places its children in a line, so the
/// file need not compute coordinates by hand. The item's `type` key selects
/// the axis — a `row` lays its children out left to right, a `column` top
/// to bottom.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawContainer {
    /// Where the container sits, in pixels or percents of the output.
    pub x: Option<RawValue>,
    pub y: Option<RawValue>,
    /// The width in pixels or percents of the output width. Without it the
    /// container is as wide as its content.
    pub w: Option<RawValue>,
    /// The height in pixels or percents of the output height. Without it
    /// the container is as tall as its content.
    pub h: Option<RawValue>,
    /// The space between two children, in pixels; default 0.
    pub gap: Option<f64>,
    /// The space between the container and its content: one number for all
    /// sides, two for vertical and horizontal, four for top, right, bottom
    /// and left; default 0.
    pub padding: Option<Padding>,
    /// Where the children sit across the line: start, center or end;
    /// default start.
    pub align: Option<CrossAlign>,
    /// `distribute = "evenly"` on a container with a main-axis size (a `w`
    /// on a row, an `h` on a column) spreads the children so the gaps
    /// between them are equal and the outer children touch the padding. It
    /// replaces `gap`: a gap written beside it is ignored. Without the
    /// main-axis size the file is an error.
    pub distribute: Option<Distribute>,
    /// An optional background: a color or a gradient.
    pub fill: Option<RawFill>,
    /// Rounded corners, in pixels or a percentage of the output width.
    pub radius: Option<RawValue>,
    pub opacity: Option<f64>,
    pub anchor: Option<Anchor>,
    pub id: Option<String>,
    #[schemars(schema_with = "allow_schema")]
    pub allow: Option<Vec<String>>,
    pub reason: Option<String>,
    /// The children, in order. A child may itself be a container or a
    /// group, to at most eight levels of nesting.
    #[serde(default)]
    pub items: Vec<RawItem>,
}

/// How a container with a main-axis size spreads its children. `evenly` is
/// the one value the file writes: the gaps between the children become
/// equal and the outer children touch the padding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Distribute {
    Evenly,
}

/// A `grid` container: it places its children row-major in `columns`
/// columns (required), with a `gap` between cells, `padding`, an optional
/// fixed `row_h` (default: the tallest child of the row), and an `align`
/// for the last, partial row. The column width is the content width
/// divided by `columns`. A child names no `x` or `y` and keeps its own
/// size: a child larger than its cell overflows the cell.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawGrid {
    /// Where the grid sits, in pixels or percents of the output.
    pub x: Option<RawValue>,
    pub y: Option<RawValue>,
    /// The width in pixels or percents of the output width, divided by
    /// `columns` into the column widths. Without it the column width is the
    /// widest child's.
    pub w: Option<RawValue>,
    /// The height in pixels or percents of the output height. Content
    /// taller than it is an error.
    pub h: Option<RawValue>,
    /// How many columns the children are laid into, row-major; at least
    /// one.
    pub columns: u32,
    /// The space between two cells, in pixels, horizontally and vertically
    /// alike; default 0.
    pub gap: Option<f64>,
    /// The space between the grid and its content: one number for all
    /// sides, two for vertical and horizontal, four for top, right, bottom
    /// and left; default 0.
    pub padding: Option<Padding>,
    /// A fixed row height, in pixels; default the tallest child of the row.
    pub row_h: Option<f64>,
    /// Where a partial last row sits: start, center or end; default start.
    pub align: Option<CrossAlign>,
    /// An optional background: a color or a gradient.
    pub fill: Option<RawFill>,
    /// Rounded corners, in pixels or a percentage of the output width.
    pub radius: Option<RawValue>,
    pub opacity: Option<f64>,
    pub anchor: Option<Anchor>,
    pub id: Option<String>,
    #[schemars(schema_with = "allow_schema")]
    pub allow: Option<Vec<String>>,
    pub reason: Option<String>,
    /// The children, in row-major order. A child may itself be a container
    /// or a group, to at most eight levels of nesting.
    #[serde(default)]
    pub items: Vec<RawItem>,
}

/// The four sides of a container's padding, in the order top, right,
/// bottom, left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Padding(pub [f64; 4]);

impl Default for Padding {
    fn default() -> Self {
        Padding([0.0; 4])
    }
}

impl Padding {
    /// The top side.
    pub fn top(&self) -> f64 {
        self.0[0]
    }

    /// The right side.
    pub fn right(&self) -> f64 {
        self.0[1]
    }

    /// The bottom side.
    pub fn bottom(&self) -> f64 {
        self.0[2]
    }

    /// The left side.
    pub fn left(&self) -> f64 {
        self.0[3]
    }
}

impl<'de> Deserialize<'de> for Padding {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PaddingVisitor;

        impl<'de> Visitor<'de> for PaddingVisitor {
            type Value = Padding;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(
                    "a number padding all four sides, two numbers for vertical and horizontal, or four numbers for top, right, bottom and left",
                )
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Padding, E> {
                Ok(Padding([v; 4]))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Padding, E> {
                self.visit_f64(v as f64)
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Padding, E> {
                self.visit_f64(v as f64)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Padding, A::Error> {
                // Two numbers: vertical and horizontal. Four: top, right,
                // bottom and left. Any other length is a form the file does
                // not write.
                let mut numbers = Vec::with_capacity(4);
                loop {
                    let Some(number) = seq.next_element::<f64>()? else {
                        break;
                    };
                    if numbers.len() == 4 {
                        return Err(de::Error::invalid_length(4, &"two or four numbers"));
                    }
                    numbers.push(number);
                }
                match numbers.as_slice() {
                    [vertical, horizontal] => {
                        Ok(Padding([*vertical, *horizontal, *vertical, *horizontal]))
                    }
                    [top, right, bottom, left] => Ok(Padding([*top, *right, *bottom, *left])),
                    got => Err(de::Error::invalid_length(got.len(), &"two or four numbers")),
                }
            }
        }

        deserializer.deserialize_any(PaddingVisitor)
    }
}

/// The custom visitor cannot be described by `schemars`' derive, so the
/// schema is written by hand: one number, a vertical and horizontal pair,
/// or the four sides.
impl JsonSchema for Padding {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Padding".into()
    }

    fn json_schema(_gen: &mut schemars::generate::SchemaGenerator) -> schemars::Schema {
        let number = schemars::json_schema!({
            "type": "number",
            "description": "one number pads all four sides",
        });
        let pair = schemars::json_schema!({
            "type": "array",
            "items": { "type": "number" },
            "minItems": 2,
            "maxItems": 2,
            "description": "[vertical, horizontal]",
        });
        let four = schemars::json_schema!({
            "type": "array",
            "items": { "type": "number" },
            "minItems": 4,
            "maxItems": 4,
            "description": "[top, right, bottom, left]",
        });
        schemars::json_schema!({
            "description": "the padding of a container's four sides",
            "anyOf": [number, pair, four]
        })
    }
}

/// Where the children of a container sit across the line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CrossAlign {
    #[default]
    Start,
    Center,
    End,
}

/// How an image meets its box, as written. An item draws `stretch` when the
/// key is absent; a frame background image draws `cover` when absent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    #[default]
    Stretch,
    Contain,
    Cover,
}

/// The outline of a rectangle or a connector.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawStroke {
    pub color: RawColor,
    pub width: f64,
}

/// A connector: a line between two points or two items, with a stroke
/// (required), an optional route shape and arrowheads.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawConnector {
    /// The free form: the start point, in pixels or percents of the output.
    pub x1: Option<RawValue>,
    pub y1: Option<RawValue>,
    /// The free form: the end point.
    pub x2: Option<RawValue>,
    pub y2: Option<RawValue>,
    /// The bound form: the id of the item the line starts from.
    pub from: Option<String>,
    /// The bound form: the id of the item the line ends at.
    pub to: Option<String>,
    /// The distance the bound form keeps from each item's edge, in pixels;
    /// default 0.
    pub gap: Option<f64>,
    /// `straight` when absent; `elbow` runs along the axis of the larger
    /// delta first.
    pub route: Option<Route>,
    /// `none` when absent.
    pub arrow: Option<Arrow>,
    /// The line's paint: a color and a width.
    pub stroke: RawStroke,
    pub opacity: Option<f64>,
    pub id: Option<String>,
    #[schemars(schema_with = "allow_schema")]
    pub allow: Option<Vec<String>>,
    pub reason: Option<String>,
}

/// The shape of a connector's route.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    #[default]
    Straight,
    Elbow,
}

/// Where a connector draws arrowheads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Arrow {
    #[default]
    None,
    End,
    Start,
    Both,
}

/// A color as written: a hex string or channel numbers. A string that is
/// not hex is the name of a palette entry, looked up at resolve time.
#[derive(Debug, Clone, PartialEq)]
pub enum RawColor {
    Hex(String),
    Channels(Vec<f64>),
}

impl<'de> Deserialize<'de> for RawColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ColorVisitor;

        impl<'de> Visitor<'de> for ColorVisitor {
            type Value = RawColor;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(
                    "a color: #rgb, #rrggbb, #rrggbbaa, [r, g, b], [r, g, b, a], or a palette name",
                )
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<RawColor, E> {
                Ok(RawColor::Hex(v.to_owned()))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<RawColor, A::Error> {
                let mut channels = Vec::new();
                while let Some(channel) = seq.next_element::<f64>()? {
                    channels.push(channel);
                }
                Ok(RawColor::Channels(channels))
            }
        }

        deserializer.deserialize_any(ColorVisitor)
    }
}

/// The custom visitor cannot be described by `schemars`' derive, so the
/// schema is written by hand: a color string, or channel numbers.
impl JsonSchema for RawColor {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Color".into()
    }

    fn json_schema(_gen: &mut schemars::generate::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "anyOf": [
                { "type": "string", "description": "a color: #rgb, #rrggbb, #rrggbbaa, or the name of an entry of [palette]" },
                { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 4, "description": "channels as [r, g, b], or [r, g, b, a] with alpha from 0.0 to 1.0" }
            ]
        })
    }
}

/// A fill: one color, or a linear gradient.
#[derive(Debug, Clone, PartialEq)]
pub enum RawFill {
    Color(RawColor),
    Gradient(Box<RawGradient>),
}

impl<'de> Deserialize<'de> for RawFill {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FillVisitor;

        impl<'de> Visitor<'de> for FillVisitor {
            type Value = RawFill;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a color or a gradient table with colors and direction")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<RawFill, E> {
                Ok(RawFill::Color(RawColor::Hex(v.to_owned())))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<RawFill, A::Error> {
                let mut channels = Vec::new();
                while let Some(channel) = seq.next_element::<f64>()? {
                    channels.push(channel);
                }
                Ok(RawFill::Color(RawColor::Channels(channels)))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<RawFill, A::Error> {
                RawGradient::deserialize(MapAccessDeserializer::new(map))
                    .map(|gradient| RawFill::Gradient(Box::new(gradient)))
            }
        }

        deserializer.deserialize_any(FillVisitor)
    }
}

/// The custom visitor cannot be described by `schemars`' derive, so the
/// schema is written by hand: a color, or a gradient table.
impl JsonSchema for RawFill {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Fill".into()
    }

    fn json_schema(generator: &mut schemars::generate::SchemaGenerator) -> schemars::Schema {
        let color = <RawColor as JsonSchema>::json_schema(generator);
        schemars::json_schema!({
            "anyOf": [color, gradient_schema(generator)]
        })
    }
}

/// The schema of a gradient table, shared by the fill and the background.
fn gradient_schema(generator: &mut schemars::generate::SchemaGenerator) -> schemars::Schema {
    let color = <RawColor as JsonSchema>::json_schema(generator);
    schemars::json_schema!({
        "type": "object",
        "description": "a linear gradient: colors, and the optional direction it runs in",
        "required": ["colors"],
        "properties": {
            "colors": { "type": "array", "items": color, "minItems": 2, "description": "two or more colors" },
            "direction": { "type": "string", "enum": ["down", "up", "left", "right", "down_right", "down_left"], "description": "the direction the gradient runs, from the first color to the last" }
        },
        "additionalProperties": false
    })
}

/// A linear gradient as written: two or more colors and an optional
/// direction.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawGradient {
    pub colors: Vec<RawColor>,
    pub direction: Option<Direction>,
}

// The direction enum is layout-core's, shared with reel; it stays reachable
// here, where the design file parses it.
pub use layout_core::Direction;

/// What is behind a frame's items, as written: a color, a gradient, or an
/// image with its fit.
#[derive(Debug, Clone)]
pub enum RawBackground {
    Fill(RawFill),
    Image(RawBackgroundImage),
}

/// An image frame background: the file it loads and how it fills the frame.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawBackgroundImage {
    /// The path of the image file, relative to the design file, with
    /// `${vars}` substituted.
    pub image: String,
    /// How the image fills the frame; `cover` when absent.
    pub fit: Option<Fit>,
}

impl<'de> Deserialize<'de> for RawBackground {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BackgroundVisitor;

        impl<'de> Visitor<'de> for BackgroundVisitor {
            type Value = RawBackground;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(
                    "a color, a gradient table with colors and direction, or an image table with image and fit",
                )
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<RawBackground, E> {
                Ok(RawBackground::Fill(RawFill::Color(RawColor::Hex(
                    v.to_owned(),
                ))))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<RawBackground, A::Error> {
                let mut channels = Vec::new();
                while let Some(channel) = seq.next_element::<f64>()? {
                    channels.push(channel);
                }
                Ok(RawBackground::Fill(RawFill::Color(RawColor::Channels(
                    channels,
                ))))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<RawBackground, A::Error> {
                // Both table forms read through one probe, so the form is
                // decided by the keys the table names: a gradient has
                // `colors`, an image has `image`.
                let table = RawBackgroundTable::deserialize(MapAccessDeserializer::new(map))?;
                if table.image.is_some() && (table.colors.is_some() || table.direction.is_some()) {
                    return Err(de::Error::custom(
                        "a background is a gradient or an image, not both",
                    ));
                }
                match table.image {
                    Some(image) => Ok(RawBackground::Image(RawBackgroundImage {
                        image,
                        fit: table.fit,
                    })),
                    None => match table.colors {
                        Some(colors) => Ok(RawBackground::Fill(RawFill::Gradient(Box::new(
                            RawGradient {
                                colors,
                                direction: table.direction,
                            },
                        )))),
                        None => Err(de::Error::missing_field("colors")),
                    },
                }
            }
        }

        deserializer.deserialize_any(BackgroundVisitor)
    }
}

/// The keys either form of a background table may name, read together. The
/// visitor that uses it decides the form and rejects a table that names
/// keys of both.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBackgroundTable {
    colors: Option<Vec<RawColor>>,
    direction: Option<Direction>,
    image: Option<String>,
    fit: Option<Fit>,
}

/// The custom visitor cannot be described by `schemars`' derive, so the
/// schema is written by hand: a color, a gradient table, or an image table.
impl JsonSchema for RawBackground {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Background".into()
    }

    fn json_schema(generator: &mut schemars::generate::SchemaGenerator) -> schemars::Schema {
        let color = <RawColor as JsonSchema>::json_schema(generator);
        let image = <RawBackgroundImage as JsonSchema>::json_schema(generator);
        schemars::json_schema!({
            "anyOf": [color, gradient_schema(generator), image]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error;

    /// The design's example file (section 3), the shape every item test
    /// builds on. The fonts point at names the CLI resolves; resolve alone
    /// only checks they are declared.
    const EXAMPLE: &str = r##"
[output]
width = 1200
height = 1600

[vars]
product = "artboard"

[fonts]
sans = "fonts/Inter-Regular.ttf"
sans_bold = "fonts/Inter-Bold.ttf"

[palette]
background = "#0f1116"
ink = "#f0f0f5"
muted = "#8b93a7"
accent = [30, 144, 255]

[[frames]]
id = "poster"
background = "background"
grid = 8

  [[frames.items]]
  type = "text"
  id = "title"
  text = "${product}"
  font = "sans_bold"
  size = 96
  color = "ink"
  x = "8%"
  y = 128
  anchor = "top_left"

  [[frames.items]]
  type = "rect"
  id = "card"
  x = 96
  y = 320
  w = 480
  h = 280
  radius = 16
  fill = "#161a22"
  stroke = { color = "muted", width = 1 }

  [[frames.items]]
  type = "column"
  id = "facts"
  x = 96
  y = 640
  w = 480
  gap = 16
  padding = 24
  radius = 16
  fill = "#161a22"

    [[frames.items.items]]
    type = "text"
    text = "Vector first"
    font = "sans_bold"
    size = 24
    color = "ink"

    [[frames.items.items]]
    type = "text"
    text = "One file, one picture, one checker."
    font = "sans"
    size = 16
    color = "muted"
    w = 400

  [[frames.items]]
  type = "connector"
  id = "link"
  from = "title"
  to = "card"
  route = "elbow"
  arrow = "end"
  stroke = { color = "accent", width = 2 }
"##;

    #[test]
    fn the_design_example_parses() {
        let raw: RawDesign = error::parse(EXAMPLE).unwrap();
        assert_eq!(raw.output.width, 1200);
        assert_eq!(raw.vars["product"], "artboard");
        assert_eq!(raw.fonts.len(), 2);
        assert_eq!(raw.palette.len(), 4);
        assert_eq!(raw.frames.len(), 1);
        let frame = &raw.frames[0];
        assert_eq!(frame.id, "poster");
        assert_eq!(frame.grid, Some(8.0));
        assert_eq!(frame.items.len(), 4);
    }

    #[test]
    fn the_output_table_and_frames_are_required() {
        assert!(error::parse::<RawDesign>("").is_err());
        assert!(
            error::parse::<RawDesign>("[output]\nwidth = 1\nheight = 1\n").is_err(),
            "no frames"
        );
    }

    #[test]
    fn an_unknown_item_type_is_an_error() {
        let text = EXAMPLE.replace("type = \"rect\"", "type = \"circle\"");
        let errors = error::parse::<RawDesign>(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_TYPE");
    }

    #[test]
    fn an_unknown_field_inside_an_item_is_an_error() {
        let text = EXAMPLE.replace(
            "radius = 16\n  fill = \"#161a22\"",
            "bogus = 1\n  fill = \"#161a22\"",
        );
        let errors = error::parse::<RawDesign>(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNKNOWN_KEY");
        assert!(errors.0[0].location.is_some());
    }

    #[test]
    fn a_connector_with_both_forms_is_rejected_at_parse_time_never() {
        // Both forms parse; resolve decides the shape rules, so the parse
        // stage never rejects a connector that carries fields of both.
        let text = EXAMPLE.replace(
            "route = \"elbow\"",
            "route = \"elbow\"\n  x1 = 0\n  y1 = 0\n  x2 = 10\n  y2 = 10",
        );
        assert!(error::parse::<RawDesign>(&text).is_ok());
    }

    #[test]
    fn padding_reads_one_two_and_four_numbers() {
        let sides = |padding: &str| {
            let text = EXAMPLE
                .replace("padding = 24", &format!("padding = {padding}"))
                .replace("${product}", "artboard");
            let raw: RawDesign = error::parse(&text).unwrap();
            let crate::raw::RawItem::Column(column) = &raw.frames[0].items[2] else {
                panic!("a column")
            };
            column.padding.map(|padding| padding.0).unwrap()
        };
        assert_eq!(sides("16"), [16.0, 16.0, 16.0, 16.0]);
        assert_eq!(sides("[24, 32]"), [24.0, 32.0, 24.0, 32.0]);
        assert_eq!(sides("[1, 2, 3, 4]"), [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn a_percent_geometry_parses_next_to_a_pixel_one() {
        let raw: RawDesign = error::parse(EXAMPLE).unwrap();
        let crate::raw::RawItem::Text(title) = &raw.frames[0].items[0] else {
            panic!("a text")
        };
        assert_eq!(title.x, Some(crate::value::RawValue::Percent(8.0)));
        assert_eq!(title.y, Some(crate::value::RawValue::Pixels(128.0)));
    }

    #[test]
    fn a_background_reads_color_gradient_and_image_forms() {
        let raw: RawDesign = error::parse(EXAMPLE).unwrap();
        assert!(matches!(
            raw.frames[0].background,
            Some(RawBackground::Fill(RawFill::Color(_)))
        ));
        let text = EXAMPLE.replace(
            "background = \"background\"",
            "background = { colors = [\"#000\", \"#fff\"], direction = \"down\" }",
        );
        let raw: RawDesign = error::parse(&text).unwrap();
        assert!(matches!(
            raw.frames[0].background,
            Some(RawBackground::Fill(RawFill::Gradient(_)))
        ));
        let text = EXAMPLE.replace(
            "background = \"background\"",
            "background = { image = \"img/back.png\", fit = \"cover\" }",
        );
        let raw: RawDesign = error::parse(&text).unwrap();
        let Some(RawBackground::Image(image)) = &raw.frames[0].background else {
            panic!("an image background")
        };
        assert_eq!(image.image, "img/back.png");
        assert_eq!(image.fit, Some(Fit::Cover));
    }

    #[test]
    fn an_unknown_field_inside_a_background_is_an_error() {
        let text = EXAMPLE.replace(
            "background = \"background\"",
            "background = { image = \"img/back.png\", bogus = 1 }",
        );
        let errors = error::parse::<RawDesign>(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNKNOWN_KEY");
    }
}
