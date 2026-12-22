//! The JSON schemas of the design file and of every command's result, and
//! the result types themselves.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Serialize;

/// The JSON Schema of the whole design file, exactly as `artboard schema
/// --file` prints it. Deterministic: the same build prints the same schema
/// every time.
pub fn design_schema() -> serde_json::Value {
    schemars::schema_for!(crate::raw::RawDesign).to_value()
}

/// How severe one finding is: an error means the picture is objectively
/// broken, a warning is a craft issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
}

/// One finding of the checker: the rule, how severe it is, the frame, the
/// items involved, what was measured, and how to fix it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    pub frame: String,
    /// The items involved, named by id or, without one, by type and file
    /// position, like `text 3`.
    pub items: Vec<String>,
    pub message: String,
    pub hint: String,
}

/// What `artboard lint` reports: the rule set's version, whether the design is
/// clean, the checker's stated gaps, how many findings each rule
/// suppressed, and every finding in the stated order.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct LintReport {
    pub rules_version: u32,
    pub clean: bool,
    pub notes: Vec<String>,
    /// The findings `allow` silenced, counted per rule, so a silenced rule
    /// stays visible as a number.
    pub suppressed: BTreeMap<String, u32>,
    pub findings: Vec<Finding>,
}

/// One item's resolved geometry, as `artboard inspect` reports it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct InspectItem {
    /// The item's name: its `id`, or, without one, its type and file
    /// position, like `text 3`.
    pub name: String,
    /// The item's type, as the file writes it.
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// The lines the text shapes into, for a text.
    pub lines: Option<u32>,
}

/// One frame's resolved geometry, as `artboard inspect` reports it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct InspectFrame {
    pub id: String,
    pub width: f64,
    pub height: f64,
    pub items: Vec<InspectItem>,
}

/// What `artboard inspect` reports: per frame, every item's box.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct InspectResult {
    pub frames: Vec<InspectFrame>,
}

/// One SVG file an export wrote.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SvgFile {
    /// The frame the SVG was written for.
    pub frame: String,
    /// Where the file went.
    pub path: String,
    /// The file's size, in bytes.
    pub bytes: u64,
}

/// What `artboard svg` reports: the files it wrote.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SvgResult {
    pub files: Vec<SvgFile>,
}

/// What `artboard png` reports: where the PNG went and how big it is.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PngResult {
    pub path: String,
    pub width: u32,
    pub height: u32,
}

/// The JSON Schema of the result of `artboard lint`.
pub fn lint_report_schema() -> serde_json::Value {
    schemars::schema_for!(LintReport).to_value()
}

/// The JSON Schema of the result of `artboard inspect`.
pub fn inspect_result_schema() -> serde_json::Value {
    schemars::schema_for!(InspectResult).to_value()
}

/// The JSON Schema of the result of `artboard svg`.
pub fn svg_result_schema() -> serde_json::Value {
    schemars::schema_for!(SvgResult).to_value()
}

/// The JSON Schema of the result of `artboard png`.
pub fn png_result_schema() -> serde_json::Value {
    schemars::schema_for!(PngResult).to_value()
}
