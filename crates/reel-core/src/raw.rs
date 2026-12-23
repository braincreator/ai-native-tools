//! The timeline exactly as the file states it, before substitution.

use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer},
};

use crate::color::Direction;
use crate::value::{Anchor, RawValue};

/// The whole timeline as written: the output size, the substitution tables,
/// and the scenes.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawTimeline {
    pub output: Output,
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    #[serde(default)]
    pub fonts: BTreeMap<String, String>,
    #[serde(default)]
    pub palette: BTreeMap<String, RawColor>,
    #[serde(default)]
    pub animations: BTreeMap<String, RawAnimation>,
    pub scenes: Vec<RawScene>,
}

/// The size and frame rate of the video.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// One scene: an id, when it runs, what is behind its items, and the items.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawScene {
    pub id: String,
    pub start: Option<f64>,
    pub duration: f64,
    pub background: Option<RawBackground>,
    #[serde(default)]
    #[schemars(schema_with = "rooted_items_schema")]
    pub items: Vec<RawItem>,
}

/// The schema of a scene's `items`: the item schema with the position keys
/// required. A rooted item is placed by x and y, and the resolver reports
/// one that carries neither (`INPUT_TYPE` at its type line), so the schema
/// asks for them and the two stages agree. The children of a container keep
/// the plain item schema — the container places them, and one that names a
/// position is the resolver's `INPUT_LAYOUT`, which says more than a schema
/// rejection would.
fn rooted_items_schema(generator: &mut schemars::generate::SchemaGenerator) -> schemars::Schema {
    let mut item = <RawItem as schemars::JsonSchema>::json_schema(generator);
    let branches = item
        .as_object_mut()
        .and_then(|object| object.get_mut("oneOf"))
        .and_then(|one_of| one_of.as_array_mut());
    for branch in branches.into_iter().flatten() {
        let Some(required) = branch
            .as_object_mut()
            .and_then(|object| object.get_mut("required"))
            .and_then(|required| required.as_array_mut())
        else {
            continue;
        };
        for key in ["x", "y"] {
            if required.iter().all(|seen| seen.as_str() != Some(key)) {
                required.push(serde_json::Value::from(key));
            }
        }
    }
    schemars::json_schema!({
        "type": "array",
        "description": "the items of the scene, in file order; later on top. Every item is placed by x and y",
        "items": item
    })
}

/// One drawable item: a rectangle, a piece of text, an image, a terminal
/// window, a chart, or a `row` or `column` container, told apart by its
/// `type`. A container carries its children; the `type` key names the axis
/// the children run along.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RawItem {
    Rect(RawRect),
    Text(RawText),
    Image(RawImage),
    Terminal(RawTerminal),
    Chart(RawChart),
    Row(RawContainer),
    Column(RawContainer),
}

/// A terminal window: a recorded session (an asciicast v2 `.cast` or a VHS
/// `.tape`) played in a styled window with a title bar, traffic-light dots
/// and a blinking cursor (design section 13.1). The file is read by the
/// binary, never by the core, the way an image is.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawTerminal {
    /// The session file, relative to the timeline file: `.cast` for
    /// asciicast v2, `.tape` for a VHS tape. `${vars}` are substituted.
    pub source: String,
    /// Where the window sits, in pixels or percents of the output. An item
    /// inside a container is placed by that container (`INPUT_LAYOUT`).
    pub x: Option<RawValue>,
    /// Where the window sits vertically.
    pub y: Option<RawValue>,
    /// The window's width, in pixels or percents of the output.
    pub w: RawValue,
    /// The window's height.
    pub h: RawValue,
    /// The window title. Without it a cast's `title`, else its `command`,
    /// else no title.
    pub title: Option<String>,
    /// The prompt the tape model writes. Default `"$ "`; empty hides it.
    pub prompt: Option<String>,
    /// The monospaced face the lines draw in.
    pub font: String,
    #[serde(default)]
    pub fallback: Vec<String>,
    /// The font size in pixels; default 20.
    pub size: Option<f64>,
    /// The line height as a factor of the size; default 1.35.
    pub line_height: Option<f64>,
    /// The cursor's blink period, in seconds; default 1. `0` holds it on.
    pub cursor_blink: Option<f64>,
    /// The screen's background; default the session's, else `#0f1116`.
    pub background: Option<RawColor>,
    /// The screen's default ink; default the session's, else `#f0f0f5`.
    pub foreground: Option<RawColor>,
    /// The title bar's color; default the background lifted toward white.
    pub chrome: Option<RawColor>,
    /// Rounded corners, in pixels or a percentage of the output width.
    pub radius: Option<RawValue>,
    /// A plain number from 0.0 (transparent) to 1.0 (opaque). The percent
    /// form is rejected: write `0.5`, not `"50%"`.
    pub opacity: Option<RawValue>,
    /// A plain zoom factor, 1.0 leaving the size unchanged. The percent
    /// form is rejected: write `2.0`, not `"200%"`.
    pub scale: Option<RawValue>,
    /// Seconds into the session the scene starts at; default 0.
    pub start: Option<f64>,
    pub anchor: Option<Anchor>,
    pub animate: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "raw_keys_schema")]
    pub keys: Vec<RawKey>,
}

/// A chart: a JSON spec beside the timeline, animated by `reveal`
/// keyframes (design section 13.2). The spec file is read by the binary,
/// never by the core, the way an image is.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawChart {
    /// The spec file, relative to the timeline file. `${vars}` are
    /// substituted.
    pub source: String,
    /// Where the chart sits, in pixels or percents of the output. An item
    /// inside a container is placed by that container (`INPUT_LAYOUT`).
    pub x: Option<RawValue>,
    /// Where the chart sits vertically.
    pub y: Option<RawValue>,
    /// The chart's width, in pixels or percents of the output.
    pub w: RawValue,
    /// The chart's height.
    pub h: RawValue,
    /// The face the labels draw in.
    pub font: String,
    #[serde(default)]
    pub fallback: Vec<String>,
    /// The base label size in pixels; the chart's other text scales from
    /// it. Default 18.
    pub size: Option<f64>,
    /// The label ink; default `#f0f0f5`.
    pub color: Option<RawColor>,
    /// The grid-line color; default `#232a36`.
    pub grid: Option<RawColor>,
    /// A plain number from 0.0 (transparent) to 1.0 (opaque). The percent
    /// form is rejected: write `0.5`, not `"50%"`.
    pub opacity: Option<RawValue>,
    /// A plain zoom factor, 1.0 leaving the size unchanged. The percent
    /// form is rejected: write `2.0`, not `"200%"`.
    pub scale: Option<RawValue>,
    pub anchor: Option<Anchor>,
    pub animate: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "raw_keys_schema")]
    pub keys: Vec<RawKey>,
}

/// A `row` or `column` container: it places its children in a line, so the
/// file need not compute coordinates by hand (design 12.3). The item's
/// `type` key selects the axis — a `row` lays its children out left to
/// right, a `column` top to bottom.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawContainer {
    /// Where the container sits, in pixels or percents of the output. A
    /// container inside another container is placed by that container: a
    /// child names no x or y (`INPUT_LAYOUT`).
    pub x: Option<RawValue>,
    /// Where the container sits vertically.
    pub y: Option<RawValue>,
    /// The width in pixels, or a percentage of the output width. Without it
    /// the container is as wide as its content.
    pub w: Option<RawValue>,
    /// The height in pixels, or a percentage of the output height. Without
    /// it the container is as tall as its content.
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
    /// An optional background: a color or a gradient.
    pub fill: Option<RawFill>,
    /// Rounded corners, in pixels or a percentage of the output width.
    pub radius: Option<RawValue>,
    /// A plain number from 0.0 (transparent) to 1.0 (opaque). The percent
    /// form is rejected: write `0.5`, not `"50%"`.
    pub opacity: Option<RawValue>,
    /// A plain zoom factor, 1.0 leaving the size unchanged. The percent
    /// form is rejected: write `2.0`, not `"200%"`.
    pub scale: Option<RawValue>,
    pub anchor: Option<Anchor>,
    pub animate: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "raw_keys_schema")]
    pub keys: Vec<RawKey>,
    /// The children, in order. A child may itself be a container, to at
    /// most eight levels of nesting.
    #[serde(default)]
    pub items: Vec<RawItem>,
}

/// The four sides of a container's padding, in the order top, right,
/// bottom, left.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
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

    /// The padding scaled by a frame scale: every side shrinks with the
    /// frame, the way the geometry and the gap do, so a frame drawn at a
    /// fraction of the size lays out identically.
    pub fn scaled(&self, scale: f64) -> Padding {
        Padding([
            self.0[0] * scale,
            self.0[1] * scale,
            self.0[2] * scale,
            self.0[3] * scale,
        ])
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CrossAlign {
    #[default]
    Start,
    Center,
    End,
}

/// How an image meets its box, as written. An item draws `stretch` when the
/// key is absent; a scene background draws `cover`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    #[default]
    Stretch,
    Contain,
    Cover,
}

/// An image layer: the file it loads, where it sits, one or both of its
/// sizes, and how it meets its box.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawImage {
    /// The path of the image file, relative to the timeline file. `${vars}`
    /// are substituted.
    pub path: String,
    /// Where the image sits, in pixels or percents of the output. An item
    /// inside a container is placed by that container: a child names no x
    /// or y (`INPUT_LAYOUT`).
    pub x: Option<RawValue>,
    /// Where the image sits vertically.
    pub y: Option<RawValue>,
    /// The width in pixels, or a percentage of the output width. When only
    /// one size is given the other follows from the image's aspect ratio.
    pub w: Option<RawValue>,
    /// The height in pixels, or a percentage of the output height.
    pub h: Option<RawValue>,
    /// How the image meets its box; `stretch` when absent.
    pub fit: Option<Fit>,
    /// A plain number from 0.0 (transparent) to 1.0 (opaque). The percent
    /// form is rejected: write `0.5`, not `"50%"`.
    pub opacity: Option<RawValue>,
    /// A plain zoom factor, 1.0 leaving the size unchanged. The percent form
    /// is rejected: write `2.0`, not `"200%"`.
    pub scale: Option<RawValue>,
    /// Degrees, clockwise, around the anchor.
    pub rotation: Option<RawValue>,
    pub anchor: Option<Anchor>,
    pub animate: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "raw_keys_schema")]
    pub keys: Vec<RawKey>,
}

/// What is behind a scene's items, as written: a color, a gradient, or an
/// image with its fit.
#[derive(Debug, Clone, Serialize)]
pub enum RawBackground {
    Fill(RawFill),
    Image(RawBackgroundImage),
}

/// An image scene background: the file it loads and how it fills the frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawBackgroundImage {
    /// The path of the image file, relative to the timeline file. `${vars}`
    /// are substituted.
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
/// visitor that uses it decides the form and rejects a table that names keys
/// of both.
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

/// A rectangle with optional rounded corners, fill and stroke.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawRect {
    /// Where the rectangle sits, in pixels or percents of the output. An
    /// item inside a container is placed by that container: a child names
    /// no x or y (`INPUT_LAYOUT`).
    pub x: Option<RawValue>,
    /// Where the rectangle sits vertically.
    pub y: Option<RawValue>,
    pub w: RawValue,
    pub h: RawValue,
    pub radius: Option<RawValue>,
    /// A plain number from 0.0 (transparent) to 1.0 (opaque). The percent
    /// form is rejected: write `0.5`, not `"50%"`.
    pub opacity: Option<RawValue>,
    /// A plain zoom factor, 1.0 leaving the size unchanged. The percent form
    /// is rejected: write `2.0`, not `"200%"`.
    pub scale: Option<RawValue>,
    pub rotation: Option<RawValue>,
    pub anchor: Option<Anchor>,
    pub fill: Option<RawFill>,
    pub stroke: Option<RawStroke>,
    pub animate: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "raw_keys_schema")]
    pub keys: Vec<RawKey>,
}

/// The outline of a rectangle.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawStroke {
    pub color: RawColor,
    pub width: f64,
}

/// A piece of text with its font, size and color.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawText {
    /// Where the text sits, in pixels or percents of the output. An item
    /// inside a container is placed by that container: a child names no x
    /// or y (`INPUT_LAYOUT`).
    pub x: Option<RawValue>,
    /// Where the text sits vertically.
    pub y: Option<RawValue>,
    /// A plain number from 0.0 (transparent) to 1.0 (opaque). The percent
    /// form is rejected: write `0.5`, not `"50%"`.
    pub opacity: Option<RawValue>,
    /// A plain zoom factor, 1.0 leaving the size unchanged. The percent
    /// form is rejected: write `2.0`, not `"200%"`.
    pub scale: Option<RawValue>,
    /// Degrees, clockwise, around the anchor.
    pub rotation: Option<RawValue>,
    pub anchor: Option<Anchor>,
    pub text: String,
    pub font: String,
    #[serde(default)]
    pub fallback: Vec<String>,
    pub size: f64,
    pub line_height: Option<f64>,
    pub color: RawColor,
    pub align: Option<Align>,
    pub wrap_width: Option<RawValue>,
    pub max_lines: Option<u32>,
    pub animate: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "raw_keys_schema")]
    pub keys: Vec<RawKey>,
}

// How the lines of a text line up: the enum is layout-core's, shared with
// artboard; it stays reachable here, where the timeline parses it.
pub use layout_core::Align;

/// A color as written: a hex string or channel numbers. A string that is not
/// hex is the name of a palette entry, looked up at resolve time.
#[derive(Debug, Clone, PartialEq, Serialize)]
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
#[derive(Debug, Clone, PartialEq, Serialize)]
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

/// A linear gradient as written: two or more colors and an optional
/// direction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawGradient {
    pub colors: Vec<RawColor>,
    pub direction: Option<Direction>,
}

/// One keyframe exactly as written: a table of names to TOML values, kept for
/// the resolve step to interpret.
pub type RawKey = BTreeMap<String, toml::Value>;

/// The schema of one keyframe. `RawKey` is a type alias for a map of TOML
/// values, so there is no type to derive on: the schema is an object whose
/// additional properties hold a number, a percent string or an easing name,
/// and the description says what `t`, `ease` and the animatable properties
/// mean. The percent form is for the geometry only: `opacity` and `scale`
/// take a plain number, which the description says too, since one shared
/// keyframe schema serves every item type and animation.
fn raw_key_schema(_gen: &mut schemars::generate::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "object",
        "description": "one keyframe: `t` is the time in seconds from the start of the item's scene; `ease` is the optional easing into this key; every other entry animates one property of the item (x, y, w, h, radius, opacity, scale, rotation, as the item has it) with a number of pixels or a percent string — except opacity and scale, which take a plain number and reject the percent form",
        "additionalProperties": {
            "anyOf": [
                { "type": "number", "description": "a property value in pixels (a plain number for opacity and scale), or the keyframe time for `t`" },
                { "type": "string", "pattern": "^-?[0-9]+(\\.[0-9]+)?%$", "description": "a percentage of the output size; not accepted for opacity or scale" },
                { "type": "string", "enum": [
                    "linear", "in_quad", "out_quad", "in_out_quad", "in_cubic", "out_cubic",
                    "in_out_cubic", "in_out_sine", "out_back", "in_out_back", "out_expo", "in_out_expo"
                ], "description": "an easing name for `ease`" }
            ]
        }
    })
}

/// The schema of a keyframe list, the form the `keys` fields hold.
fn raw_keys_schema(generator: &mut schemars::generate::SchemaGenerator) -> schemars::Schema {
    let key = raw_key_schema(generator);
    schemars::json_schema!({
        "type": "array",
        "description": "keyframes, one table per moment; the first key of a property must be at t = 0",
        "items": key
    })
}

/// A named animation: the list of keyframes an item plays.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RawAnimation {
    #[schemars(schema_with = "raw_keys_schema")]
    pub keys: Vec<RawKey>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error;

    /// The serialization the segment cache hashes: two parses of one text
    /// give the same bytes, and two values that differ anywhere give
    /// different bytes. The maps of the model are ordered (`BTreeMap`), the
    /// fields are in declaration order, and the floats carry serde_json's
    /// shortest round-trip form, so one build always hashes one value the
    /// same way.
    #[test]
    fn the_serialization_the_cache_hashes_is_stable() {
        let raw: RawTimeline = error::parse(FULL).unwrap();
        assert_eq!(
            serde_json::to_vec(&raw).unwrap(),
            serde_json::to_vec(&error::parse::<RawTimeline>(FULL).unwrap()).unwrap()
        );
        // A percent and its pixel equivalent are different values, and hash
        // differently: the cache keys on what the file wrote.
        let percent = FULL.replace("w = 640", "w = \"33.3333%\"");
        let raw: RawTimeline = error::parse(&percent).unwrap();
        assert_ne!(
            serde_json::to_vec(&raw).unwrap(),
            serde_json::to_vec(&error::parse::<RawTimeline>(FULL).unwrap()).unwrap()
        );
        // The per-scene slice the key hashes: one scene alone serializes.
        serde_json::to_vec(&raw.scenes[0]).unwrap();
    }

    const FULL: &str = r##"
[output]
width = 1920
height = 1080
fps = 30

[vars]
product = "reel"

[fonts]
sans = "fonts/a.ttf"

[palette]
ink = "#f0f0f5"
accent = [30, 144, 255]

[animations.fade_in]
keys = [{ t = 0.0, opacity = 0.0 }, { t = 0.4, opacity = 1.0, ease = "out_cubic" }]

[[scenes]]
id = "intro"
duration = 3.0
background = { colors = ["accent", "#0a2a55"], direction = "down" }

  [[scenes.items]]
  type = "text"
  text = "${product}"
  font = "sans"
  fallback = ["emoji"]
  size = 96
  color = "ink"
  x = "50%"
  y = "50%"
  anchor = "center"
  animate = "fade_in"

  [[scenes.items]]
  type = "rect"
  x = 80
  y = 80
  w = 640
  h = 260
  radius = 24
  fill = "accent"
  stroke = { color = "ink", width = 3 }

  [[scenes.items.keys]]
  t = 0.5
  x = 80

  [[scenes.items.keys]]
  t = 1.0
  x = 160
  ease = "out_quad"
"##;

    #[test]
    fn a_full_timeline_parses() {
        let raw: RawTimeline = error::parse(FULL).unwrap();
        assert_eq!(raw.output.fps, 30);
        assert_eq!(raw.vars["product"], "reel");
        assert_eq!(raw.palette.len(), 2);
        assert_eq!(raw.animations.len(), 1);
        assert_eq!(raw.scenes.len(), 1);
        assert_eq!(raw.scenes[0].items.len(), 2);
    }

    #[test]
    fn the_output_table_and_scenes_are_required() {
        assert!(error::parse::<RawTimeline>("").is_err());
        assert!(error::parse::<RawTimeline>("[output]\nwidth = 1\nheight = 1\nfps = 1\n").is_err());
    }

    #[test]
    fn a_color_is_a_hex_string_or_channels() {
        let raw: RawTimeline = error::parse(FULL).unwrap();
        assert_eq!(raw.palette["ink"], RawColor::Hex("#f0f0f5".into()));
        assert_eq!(
            raw.palette["accent"],
            RawColor::Channels(vec![30.0, 144.0, 255.0])
        );
    }

    #[test]
    fn a_fill_is_a_color_or_a_gradient() {
        let raw: RawTimeline = error::parse(FULL).unwrap();
        assert!(matches!(
            raw.scenes[0].background,
            Some(RawBackground::Fill(RawFill::Gradient(_)))
        ));
        let RawItem::Rect(rect) = &raw.scenes[0].items[1] else {
            panic!("rect")
        };
        assert!(matches!(rect.fill, Some(RawFill::Color(_))));
    }

    #[test]
    fn an_unknown_item_type_is_an_error() {
        let text = FULL.replace("type = \"rect\"", "type = \"circle\"");
        let errors = error::parse::<RawTimeline>(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_TYPE");
    }

    #[test]
    fn keys_are_kept_as_written() {
        let raw: RawTimeline = error::parse(FULL).unwrap();
        let RawItem::Rect(rect) = &raw.scenes[0].items[1] else {
            panic!("rect")
        };
        assert_eq!(rect.keys.len(), 2);
        assert_eq!(rect.keys[1]["ease"].as_str(), Some("out_quad"));
        assert_eq!(rect.keys[1]["x"].as_integer(), Some(160));
    }

    /// A timeline with one scene and no items, so item tests append their
    /// own `[[scenes.items]]`.
    const BARE_SCENE: &str = r##"
[output]
width = 100
height = 100
fps = 30

[[scenes]]
id = "intro"
duration = 1.0
"##;

    #[test]
    fn an_unknown_field_inside_an_item_is_an_error() {
        let text = format!(
            "{BARE_SCENE}\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nbogus = 1\n"
        );
        let errors = error::parse::<RawTimeline>(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNKNOWN_KEY");
        assert!(errors.0[0].location.is_some());
    }

    #[test]
    fn an_unknown_field_inside_a_gradient_is_an_error() {
        let text = format!(
            "{BARE_SCENE}\n[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nfill = {{ colors = [\"#fff\", \"#000\"], bogus = \"down\" }}\n"
        );
        let errors = error::parse::<RawTimeline>(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNKNOWN_KEY");
        assert!(errors.0[0].location.is_some());
    }

    #[test]
    fn an_image_item_parses_with_its_path_size_and_fit() {
        let text = format!(
            "{BARE_SCENE}\n[[scenes.items]]\ntype = \"image\"\npath = \"img/logo.png\"\nx = 0\ny = 0\nh = 48\nfit = \"contain\"\n"
        );
        let raw: RawTimeline = error::parse(&text).unwrap();
        let RawItem::Image(image) = &raw.scenes[0].items[0] else {
            panic!("image")
        };
        assert_eq!(image.path, "img/logo.png");
        assert_eq!(image.h, Some(RawValue::Pixels(48.0)));
        assert_eq!(image.w, None);
        assert_eq!(image.fit, Some(Fit::Contain));
    }

    #[test]
    fn an_image_scene_background_parses() {
        let text =
            format!("{BARE_SCENE}\nbackground = {{ image = \"img/back.png\", fit = \"cover\" }}\n");
        let raw: RawTimeline = error::parse(&text).unwrap();
        let Some(RawBackground::Image(background)) = &raw.scenes[0].background else {
            panic!("an image background")
        };
        assert_eq!(background.image, "img/back.png");
        assert_eq!(background.fit, Some(Fit::Cover));
    }

    #[test]
    fn a_color_scene_background_still_parses() {
        // The image form joins the color and gradient forms; all three read.
        let text = format!("{BARE_SCENE}\nbackground = \"#0f1116\"\n");
        let raw: RawTimeline = error::parse(&text).unwrap();
        assert!(matches!(
            raw.scenes[0].background,
            Some(RawBackground::Fill(RawFill::Color(_)))
        ));
    }

    #[test]
    fn an_image_fit_of_fill_is_an_error() {
        let text = format!(
            "{BARE_SCENE}\n[[scenes.items]]\ntype = \"image\"\npath = \"img/logo.png\"\nx = 0\ny = 0\nh = 48\nfit = \"fill\"\n"
        );
        let errors = error::parse::<RawTimeline>(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_TYPE");
    }

    #[test]
    fn an_unknown_field_inside_an_image_is_an_error() {
        let text = format!(
            "{BARE_SCENE}\n[[scenes.items]]\ntype = \"image\"\npath = \"img/logo.png\"\nx = 0\ny = 0\nh = 48\nbogus = 1\n"
        );
        let errors = error::parse::<RawTimeline>(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNKNOWN_KEY");
        assert!(errors.0[0].location.is_some());
    }

    #[test]
    fn an_unknown_field_inside_a_background_image_is_an_error() {
        let text =
            format!("{BARE_SCENE}\nbackground = {{ image = \"img/back.png\", bogus = 1 }}\n");
        let errors = error::parse::<RawTimeline>(&text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNKNOWN_KEY");
    }

    // The container tests (design 12.3). The example of the design, with the
    // two children: an image and a text, neither carrying a position.
    const CONTAINER: &str = r##"
[[scenes.items]]
type = "row"
x = 80
y = 600
w = "80%"
gap = 16
padding = [24, 32]
align = "center"
fill = "#111111"
radius = 16

  [[scenes.items.items]]
  type = "image"
  path = "img/logo.png"
  h = 48
  fit = "contain"

  [[scenes.items.items]]
  type = "text"
  text = "${product}"
  font = "sans_bold"
  size = 48
  color = "ink"
"##;

    #[test]
    fn the_container_of_the_design_parses_with_two_children() {
        let text = format!("{BARE_SCENE}\n[vars]\nproduct = \"reel\"\n{CONTAINER}");
        let raw: RawTimeline = error::parse(&text).unwrap();
        let RawItem::Row(row) = &raw.scenes[0].items[0] else {
            panic!("a row")
        };
        assert_eq!(row.x, Some(RawValue::Pixels(80.0)));
        assert_eq!(row.w, Some(RawValue::Percent(80.0)));
        assert_eq!(row.gap, Some(16.0));
        assert_eq!(row.align, Some(CrossAlign::Center));
        assert_eq!(row.radius, Some(RawValue::Pixels(16.0)));
        assert_eq!(row.items.len(), 2);
        assert!(matches!(row.items[0], RawItem::Image(_)));
        assert!(matches!(row.items[1], RawItem::Text(_)));
        // The children carry no position: they are placed by the container.
        let RawItem::Image(image) = &row.items[0] else {
            panic!("an image child")
        };
        assert_eq!(image.x, None);
        assert_eq!(image.y, None);
    }

    #[test]
    fn a_column_parses_into_its_own_variant() {
        let text = CONTAINER.replace("type = \"row\"", "type = \"column\"");
        let raw: RawTimeline = error::parse(&format!("{BARE_SCENE}{text}")).unwrap();
        assert!(matches!(raw.scenes[0].items[0], RawItem::Column(_)));
    }

    #[test]
    fn padding_reads_one_two_and_four_numbers() {
        let sides = |padding: &str| {
            let text = CONTAINER
                .replace("padding = [24, 32]", &format!("padding = {padding}"))
                .replace("${product}", "reel");
            let raw: RawTimeline = error::parse(&format!("{BARE_SCENE}{text}")).unwrap();
            let RawItem::Row(row) = &raw.scenes[0].items[0] else {
                panic!("a row")
            };
            row.padding.map(|padding| padding.0).unwrap()
        };
        // One number for all sides, two for vertical and horizontal, four
        // for top, right, bottom, left.
        assert_eq!(sides("16"), [16.0, 16.0, 16.0, 16.0]);
        assert_eq!(sides("[24, 32]"), [24.0, 32.0, 24.0, 32.0]);
        assert_eq!(sides("[1, 2, 3, 4]"), [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn padding_of_three_numbers_is_an_error() {
        let text = CONTAINER
            .replace("padding = [24, 32]", "padding = [1, 2, 3]")
            .replace("${product}", "reel");
        let errors = error::parse::<RawTimeline>(&format!("{BARE_SCENE}{text}")).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_TYPE");
    }

    #[test]
    fn a_child_of_a_container_may_be_a_container() {
        let text = format!(
            "{BARE_SCENE}{}",
            r##"
[[scenes.items]]
type = "row"
x = 0
y = 0

  [[scenes.items.items]]
  type = "column"
  padding = 4

    [[scenes.items.items.items]]
    type = "rect"
    w = 10
    h = 10
    fill = "#fff"
"##
        );
        let raw: RawTimeline = error::parse(&text).unwrap();
        let RawItem::Row(row) = &raw.scenes[0].items[0] else {
            panic!("a row")
        };
        let RawItem::Column(column) = &row.items[0] else {
            panic!("a column child")
        };
        assert_eq!(column.padding.map(|padding| padding.0).unwrap(), [4.0; 4]);
        assert_eq!(column.items.len(), 1);
    }
}
