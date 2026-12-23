//! Core of reel: a timeline file becomes pixels, with no input or output here.
//!
//! The stages run in order: `error::parse` reads TOML into the raw model,
//! `resolved::resolve` substitutes and looks things up, `validate::validate`
//! applies the rules that need the whole timeline, `plan::plan` produces the
//! draw operations for one moment, `raster::Renderer` draws them, and
//! `encode::png` writes the bytes.

pub mod color {
    //! Colors and gradients, shared with `artboard` through `layout-core`.
    pub use layout_core::{Color, Direction, Gradient};
}
pub mod value {
    //! Pixel-or-percent values and the nine anchors, shared with `artboard`
    //! through `layout-core`.
    pub use layout_core::{Anchor, RawValue};
}
pub mod chart;
pub mod contact_sheet;
pub mod ease;
pub mod encode;
pub mod error;
pub mod frames;
pub mod layout;
pub mod plan;
pub mod raster;
pub mod raw;
pub mod resolved;
pub mod schema;
pub mod terminal;
pub mod track;
pub mod validate;

pub use chart::{
    Arc as ChartArc, Bar as ChartBar, Better, ChartError, ChartGeometry, ChartKind, ChartSpec,
    ChartStyle, GridLine, Label as ChartLabel, Poly, Series, Stat, axis_max, default_colors,
    format_number, format_with_unit, layout_chart, parse as parse_chart,
};
pub use color::{Color, Direction, Gradient};
pub use contact_sheet::{CacheSizes, grid, render, tile_times};
pub use ease::Ease;
pub use encode::{png, rgb24};
pub use frames::{FrameSlot, Frames, render_at, scene_index_at};
pub use plan::{
    AreaPoly, ChartOp, ChartSources, ContainerOp, DrawOp, FramePlan, GridStroke, ImageOp,
    ImageSizes, Inputs, LayoutError, LinePoly, NoCharts, NoImages, NoTerminals, RectOp, Sector,
    TermSpan, TerminalOp, TerminalSources, TextMeasurer, TextOp, plan, plan_with,
};
pub use raster::{Renderer, image_size};
pub use raw::{RawChart, RawTerminal, RawTimeline};
pub use resolved::{
    Axis, Background, Chart, Container, Fill, Item, Motion, Rect, Scene, Stroke, Terminal, Text,
    Timeline,
};
pub use schema::{
    ContactSheetResult, FrameResult, RenderResult, SceneInfo, ValidateResult,
    contact_sheet_result_schema, frame_result_schema, render_result_schema, timeline_schema,
    validate_result_schema,
};
pub use terminal::{
    Screen, SourceError, TermEvent, TermLine, TerminalSession, parse_cast, parse_tape,
    xterm_palette,
};
// The pixmap type the render and encode stages pass around, nameable by the
// adapters without a tiny-skia dependency of their own.
pub use tiny_skia::Pixmap;
pub use track::{Key, Track};
pub use validate::validate;
pub use value::Anchor;
