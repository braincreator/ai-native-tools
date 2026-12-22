//! Core of artboard: a design file becomes checked vector graphics, with no
//! input or output here.
//!
//! The stages run in order: `error::parse` reads TOML into the raw model,
//! `resolve::resolve` substitutes and looks things up, `validate::validate`
//! applies the rules that need the whole document, `layout::layout`
//! produces the absolute boxes per frame — the one geometry everything
//! downstream reads — and `lint::lint` checks it. `svg::emit` writes the
//! vector output and `raster::render` draws the preview; both read the
//! same layout.
//!
//! ## Budgets (design, section 10)
//!
//! Declared before anything is measured; the measurements themselves belong
//! to a later, dedicated stage on a quiet machine:
//!
//! | Property | Budget |
//! |---|---|
//! | Cold start of `artboard lint` on the small fixture | 20 ms |
//! | `artboard lint` on the 200-item design | 150 ms |
//! | `artboard svg` on the 200-item design | 150 ms |
//! | `artboard png --scale 0.25` on the 200-item design, end to end | 120 ms |

pub mod color {
    //! Colors and gradients, shared with `reel` through `layout-core`.
    pub use layout_core::{Color, Direction, Gradient};
}
pub mod value {
    //! Pixel-or-percent values and the nine anchors, shared with `reel`
    //! through `layout-core`.
    pub use layout_core::{Anchor, RawValue};
}

pub mod encode;
pub mod error;
pub mod layout;
pub mod lint;
pub mod raster;
pub mod raw;
pub mod resolve;
pub mod schema;
pub mod svg;
pub mod validate;

pub use color::{Color, Direction, Gradient};
pub use layout_core::{Align, TextSystem};
pub use raw::{Distribute, Padding, RawDesign};
pub use resolve::{
    Axis, Background, Connector, ConnectorShape, Container, CrossAlign, Document, Fill, Frame,
    Group, Image, Item, Output, Rect, Route, Stroke, Text, resolve,
};
pub use schema::{
    Finding, InspectFrame, InspectItem, InspectResult, LintReport, PngResult, Severity, SvgFile,
    SvgResult, design_schema, inspect_result_schema, lint_report_schema, png_result_schema,
    svg_result_schema,
};
pub use svg::{ImageSource, NoImages, emit};
pub use validate::validate;

pub use layout::{
    BBox, Body, EPSILON, ImageSizes, LaidConnector, LaidFrame, Layout, MissingGlyphs, Node, Placed,
    TextPaint, at_node, layout,
};
pub use lint::{RULES_VERSION, lint};
pub use raster::{Renderer, image_size};

/// Pixels to PNG bytes.
pub use encode::png;
