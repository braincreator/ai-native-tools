//! Charts: a small JSON spec becomes bars, a line, a ring or one big
//! number, and `reveal` keyframes on the timeline animate it in (design
//! section 13.2).
//!
//! The spec takes its shape from ztd-charts' JSON spec
//! (https://github.com/Junhan2/ztd-charts, MIT; the guide at docs/guide.md,
//! read 2026-12-23): `type`, `data` as an array of row objects,
//! `encoding` with `label` / `value` / `series` field names, and
//! `options.unit`. What reel adds — `options.stack`, `options.area`,
//! `options.decimals`, `options.max`, `options.hole`, `options.better`,
//! `options.colors` — is reel's own, so that the data stays exact: numbers
//! on screen are the given data through [`format_number`], never a rounded
//! surprise.
//!
//! Layout is a pure function: [`layout_chart`] takes the spec, the reveal
//! fraction, a box and a text measurer, and answers the geometry in the
//! box's own coordinates. No input, no output, no clock.

use layout_core::Color;

/// One problem in a chart source: the line and column inside the JSON the
/// parser names (line 1 for shape errors), the contract code, message and
/// hint. The item in the timeline locates the report either way.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartError {
    pub line: usize,
    pub column: usize,
    pub code: &'static str,
    pub message: String,
    pub hint: String,
}

/// The kinds the spec names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartKind {
    /// Bars grouped by label; `stacked` puts one bar per label with the
    /// series piled.
    Bar { stacked: bool },
    /// A polyline per series; `area` fills under it.
    Line { area: bool },
    /// One ring, one slice per value of the first series.
    Donut,
    /// One number, its label, and an optional delta and note.
    Stat,
}

/// Which delta sign is the good one (ztd-charts' `better`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Better {
    Up,
    Down,
}

/// One series after grouping: its name and its values, one per label.
/// `None` is a label the series has no row for.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub name: String,
    pub values: Vec<Option<f64>>,
}

/// The stat card's extras.
#[derive(Debug, Clone, PartialEq)]
pub struct Stat {
    pub delta: Option<String>,
    pub note: Option<String>,
}

/// A chart spec, read and validated.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartSpec {
    pub kind: ChartKind,
    /// The labels, in first-appearance order. A stat carries its label
    /// alone.
    pub labels: Vec<String>,
    pub series: Vec<Series>,
    pub unit: Option<String>,
    /// Fixed decimal places for every number on screen; `None` prints the
    /// shortest text that reads back as the number.
    pub decimals: Option<u32>,
    /// The axis maximum, when given; otherwise it follows the data.
    pub max: Option<f64>,
    /// The donut's hole as a fraction of its radius, 0 to 1.
    pub hole: f64,
    pub better: Better,
    /// The series colors in order, after the spec's or the defaults.
    pub colors: Vec<Color>,
    pub stat: Option<Stat>,
}

/// The series colors a spec without `options.colors` draws with.
pub fn default_colors() -> Vec<Color> {
    [
        "#58a6ff", "#3fb950", "#d29922", "#f778ba", "#a371f7", "#39c5cf", "#ff7b72", "#e3b341",
    ]
    .iter()
    .map(|hex| Color::hex(hex).expect("a default color is a hex color"))
    .collect()
}

/// The first default color: what a hand-built spec with no colors draws.
fn default_colors_first() -> Color {
    Color::hex("#58a6ff").expect("a default color is a hex color")
}

/// The spec as the JSON carries it, before grouping.
#[derive(serde::Deserialize)]
struct RawChart {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    data: serde_json::Value,
    #[serde(default)]
    encoding: RawEncoding,
    #[serde(default)]
    options: RawOptions,
}

#[derive(serde::Deserialize, Default)]
struct RawEncoding {
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    series: Option<String>,
}

#[derive(serde::Deserialize, Default)]
struct RawOptions {
    #[serde(default)]
    stack: Option<bool>,
    #[serde(default)]
    area: Option<bool>,
    #[serde(default)]
    decimals: Option<u32>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    hole: Option<f64>,
    #[serde(default)]
    better: Option<String>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    colors: Option<Vec<String>>,
}

/// Reads a chart spec from JSON bytes. Errors carry the parser's line and
/// column where JSON has one; shape errors sit on line 1 and name the
/// field, and the item in the timeline locates the whole report anyway.
pub fn parse(bytes: &[u8]) -> Result<ChartSpec, Vec<ChartError>> {
    let shape = |code: &'static str, message: String, hint: &str| {
        vec![ChartError {
            line: 1,
            column: 1,
            code,
            message,
            hint: hint.to_owned(),
        }]
    };
    let text = std::str::from_utf8(bytes).map_err(|_| {
        shape(
            "INPUT_CHART_UNREADABLE",
            "the chart source is not UTF-8 text".to_owned(),
            "a chart spec is UTF-8 JSON",
        )
    })?;
    let raw: RawChart = serde_json::from_str(text).map_err(|error| {
        vec![ChartError {
            line: error.line(),
            column: error.column(),
            code: "INPUT_CHART_UNREADABLE",
            message: format!("the chart source is not valid JSON: {error}"),
            hint: "a chart spec is one JSON object: type, data, encoding, options".to_owned(),
        }]
    })?;
    let kind = match raw.kind.as_str() {
        "bar" => ChartKind::Bar {
            stacked: raw.options.stack.unwrap_or(false),
        },
        "line" => ChartKind::Line {
            area: raw.options.area.unwrap_or(false),
        },
        "donut" => ChartKind::Donut,
        "stat" => ChartKind::Stat,
        other => {
            return Err(shape(
                "INPUT_CHART_FORMAT",
                format!("the chart type is \"{other}\", and reel draws bar, line, donut and stat"),
                "\"type\": \"bar\", \"line\", \"donut\" or \"stat\"",
            ));
        }
    };
    if let Some(max) = raw.options.max
        && (!max.is_finite() || max <= 0.0)
    {
        return Err(shape(
            "INPUT_ITEM_GEOMETRY",
            format!("the chart's max is {max}, but an axis maximum is a number above zero"),
            "\"max\": 100, or leave it out to follow the data",
        ));
    }
    let hole = raw.options.hole.unwrap_or(0.6);
    if !hole.is_finite() || !(0.0..=1.0).contains(&hole) {
        return Err(shape(
            "INPUT_ITEM_GEOMETRY",
            format!("the chart's hole is {hole}, but it is a fraction of the radius from 0 to 1"),
            "\"hole\": 0.6 — a negative or larger-than-one hole is not a ring",
        ));
    }
    let better = match raw.options.better.as_deref() {
        None | Some("up") => Better::Up,
        Some("down") => Better::Down,
        Some(other) => {
            return Err(shape(
                "INPUT_CHART_FORMAT",
                format!("the chart's better is \"{other}\", and it says which delta sign is good"),
                "\"better\": \"up\" or \"down\"",
            ));
        }
    };
    let mut colors = default_colors();
    if let Some(given) = &raw.options.colors
        && !given.is_empty()
    {
        let mut named = Vec::with_capacity(given.len());
        for hex in given {
            match Color::hex(hex) {
                Some(color) => named.push(color),
                None => {
                    return Err(shape(
                        "INPUT_COLOR",
                        format!("the chart's colors carry \"{hex}\", which is not a color"),
                        "colors are hex strings: \"#58a6ff\"",
                    ));
                }
            }
        }
        colors = named;
    }

    if kind == ChartKind::Stat {
        return parse_stat(raw, kind, hole, better, colors, &shape);
    }

    let Some(rows) = raw.data.as_array() else {
        return Err(shape(
            "INPUT_CHART_FORMAT",
            "the chart's data is an array of row objects".to_owned(),
            "\"data\": [ { \"day\": \"Mon\", \"uploads\": 12 }, … ]",
        ));
    };
    let Some(value_field) = raw.encoding.value.as_deref() else {
        return Err(shape(
            "INPUT_CHART_FORMAT",
            "the chart's encoding names no value field".to_owned(),
            "\"encoding\": { \"label\": \"day\", \"value\": \"uploads\" }",
        ));
    };
    let mut labels: Vec<String> = Vec::new();
    let mut series_names: Vec<String> = Vec::new();
    let mut cells: Vec<(String, String, f64)> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let Some(row) = row.as_object() else {
            return Err(shape(
                "INPUT_CHART_FORMAT",
                format!("data row {index} is not an object"),
                "every row is an object of field names to values",
            ));
        };
        let label = match raw.encoding.label.as_deref() {
            Some(field) => row
                .get(field)
                .map(text_of)
                .unwrap_or_else(|| (index + 1).to_string()),
            None => (index + 1).to_string(),
        };
        let series = match raw.encoding.series.as_deref() {
            Some(field) => row
                .get(field)
                .map(text_of)
                .unwrap_or_else(|| "value".to_owned()),
            None => "value".to_owned(),
        };
        let Some(value) = number_of(row.get(value_field)) else {
            return Err(shape(
                "INPUT_ITEM_GEOMETRY",
                format!("row {index} has no {value_field}, or its {value_field} is not a number"),
                "the field encoding.value names must hold a number in every row",
            ));
        };
        if !value.is_finite() {
            return Err(shape(
                "INPUT_ITEM_GEOMETRY",
                format!("row {index}'s {value_field} is not a finite number"),
                "use a finite number",
            ));
        }
        if !labels.contains(&label) {
            labels.push(label.clone());
        }
        if !series_names.contains(&series) {
            series_names.push(series.clone());
        }
        cells.push((label, series, value));
    }
    if series_names.is_empty() || labels.is_empty() {
        return Err(shape(
            "INPUT_ITEM_GEOMETRY",
            "the chart has no series: its data holds no rows with values".to_owned(),
            "data needs at least one row with the field encoding.value names",
        ));
    }
    let series: Vec<Series> = series_names
        .into_iter()
        .map(|name| Series {
            values: labels
                .iter()
                .map(|label| {
                    cells
                        .iter()
                        .find(|(cell_label, cell_series, _)| {
                            cell_label == label && cell_series == &name
                        })
                        .map(|(_, _, value)| *value)
                })
                .collect(),
            name,
        })
        .collect();
    Ok(ChartSpec {
        kind,
        labels,
        series,
        unit: raw.options.unit,
        decimals: raw.options.decimals,
        max: raw.options.max,
        hole,
        better,
        colors,
        stat: None,
    })
}

/// The stat's data: one object with a value, and its label, delta and note.
fn parse_stat(
    raw: RawChart,
    kind: ChartKind,
    hole: f64,
    better: Better,
    colors: Vec<Color>,
    shape: &dyn Fn(&'static str, String, &str) -> Vec<ChartError>,
) -> Result<ChartSpec, Vec<ChartError>> {
    let Some(stat) = raw.data.as_object() else {
        return Err(shape(
            "INPUT_CHART_FORMAT",
            "a stat's data is one object with label and value".to_owned(),
            "\"data\": { \"label\": \"First frame\", \"value\": 4.94 }",
        ));
    };
    let label = stat
        .get("label")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    let Some(value) = number_of(stat.get("value")) else {
        return Err(shape(
            "INPUT_ITEM_GEOMETRY",
            "the stat has no value, or its value is not a number".to_owned(),
            "\"value\": 4.94 — the number on screen is the data, exactly",
        ));
    };
    if !value.is_finite() {
        return Err(shape(
            "INPUT_ITEM_GEOMETRY",
            "the stat's value is not a finite number".to_owned(),
            "use a finite number",
        ));
    }
    Ok(ChartSpec {
        kind,
        labels: vec![label],
        series: vec![Series {
            name: "value".to_owned(),
            values: vec![Some(value)],
        }],
        unit: raw.options.unit,
        decimals: raw.options.decimals,
        max: raw.options.max,
        hole,
        better,
        colors,
        stat: Some(Stat {
            delta: stat
                .get("delta")
                .and_then(|value| value.as_str())
                .map(str::to_owned),
            note: stat
                .get("note")
                .and_then(|value| value.as_str())
                .map(str::to_owned),
        }),
    })
}

/// The number a row's field holds, as exactly as JSON gave it.
fn number_of(value: Option<&serde_json::Value>) -> Option<f64> {
    match value? {
        serde_json::Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

/// The text a label's field holds: strings as they are, numbers as their
/// shortest text.
fn text_of(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

/// The text a number shows: the shortest form that reads back as the
/// number itself, or fixed `decimals` when the spec gives some. No
/// thousands separators, no adaptive precision: what is on screen is the
/// data. A negative zero reads as `0`.
pub fn format_number(value: f64, decimals: Option<u32>) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    match decimals {
        None => format!("{value}"),
        Some(decimals) => {
            let decimals = decimals as usize;
            format!("{value:.decimals$}")
        }
    }
}

/// The value with its unit, as a tick or a legend row shows it.
pub fn format_with_unit(value: f64, decimals: Option<u32>, unit: Option<&str>) -> String {
    let mut text = format_number(value, decimals);
    if let Some(unit) = unit {
        text.push_str(unit);
    }
    text
}

/// The axis maximum a chart draws to: the spec's, or the data's maximum
/// grown to a nice boundary — a multiple of 1, 2, 2.5 or 5 in some power of
/// ten, so the ticks read roundly.
pub fn axis_max(spec_max: Option<f64>, data_max: f64) -> f64 {
    if let Some(max) = spec_max {
        return max;
    }
    let data_max = data_max.max(0.0);
    if data_max <= 0.0 {
        return 1.0;
    }
    let magnitude = 10.0_f64.powf(data_max.abs().log10().floor());
    let scaled = data_max / magnitude;
    let nice = if scaled <= 1.0 {
        1.0
    } else if scaled <= 2.0 {
        2.0
    } else if scaled <= 2.5 {
        2.5
    } else if scaled <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * magnitude
}

/// One bar of a bar chart — or one legend swatch, drawn the same way.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub color: Color,
}

/// One polyline, in local coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Poly {
    pub points: Vec<(f64, f64)>,
    pub color: Color,
    /// The stroke width in pixels.
    pub width: f64,
}

/// One ring sector of a donut: an annulus from `hole_r` to `r`, sweeping
/// from `start` by `sweep`, in radians, clockwise from 12 o'clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arc {
    pub cx: f64,
    pub cy: f64,
    pub r: f64,
    pub hole_r: f64,
    pub start: f64,
    pub sweep: f64,
    pub color: Color,
}

/// One straight line of the grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridLine {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub color: Color,
    pub width: f64,
}

/// One piece of chart text, at its final place: the planner measured the
/// text and applied its alignment, so the renderer draws left-aligned.
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub x: f64,
    pub y: f64,
    pub text: String,
    pub color: Color,
    /// The font size in pixels, already scaled.
    pub size: f64,
}

/// The geometry of one chart at its reveal fraction, in its box's own
/// coordinates (0, 0 at the box's top-left). The planner offsets it into
/// the frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartGeometry {
    pub bars: Vec<Bar>,
    pub areas: Vec<Poly>,
    pub polys: Vec<Poly>,
    pub arcs: Vec<Arc>,
    pub grid: Vec<GridLine>,
    pub labels: Vec<Label>,
}

impl ChartGeometry {
    fn empty() -> Self {
        Self {
            bars: Vec::new(),
            areas: Vec::new(),
            polys: Vec::new(),
            arcs: Vec::new(),
            grid: Vec::new(),
            labels: Vec::new(),
        }
    }
}

/// The look a chart draws with: the label size and the two inks. The
/// padding and the line height follow the size, the way a text item's do.
#[derive(Debug, Clone, Copy)]
pub struct ChartStyle {
    /// The label size in pixels, already scaled to the frame.
    pub font_size: f64,
    /// The ink the labels draw in.
    pub ink: Color,
    /// The color of the grid lines.
    pub grid: Color,
}

/// The look with its derived spacing, what the layout itself reads.
#[derive(Debug, Clone, Copy)]
struct Style {
    font_size: f64,
    ink: Color,
    grid: Color,
    pad: f64,
    line_height: f64,
}

impl From<ChartStyle> for Style {
    fn from(style: ChartStyle) -> Self {
        Self {
            font_size: style.font_size,
            ink: style.ink,
            grid: style.grid,
            pad: style.font_size * 0.6,
            line_height: style.font_size * 1.2,
        }
    }
}

/// Lays one chart out in a box of `w` by `h`, at `reveal` (a fraction, 0 to
/// 1). `measure` answers a text's width at a size, so right-aligned text
/// lands at its final place.
pub fn layout_chart(
    spec: &ChartSpec,
    reveal: f64,
    w: f64,
    h: f64,
    style: ChartStyle,
    measure: &mut dyn FnMut(&str, f64) -> f64,
) -> ChartGeometry {
    let reveal = reveal.clamp(0.0, 1.0);
    let style = Style::from(style);
    match spec.kind {
        ChartKind::Stat => stat(spec, reveal, w, h, style, measure),
        ChartKind::Donut => donut(spec, reveal, w, h, style, measure),
        ChartKind::Bar { .. } | ChartKind::Line { .. } => axes(spec, reveal, w, h, style, measure),
    }
}

/// Cuts a text to `max_w` with an ellipsis, by measured widths.
fn fit_text(
    text: &str,
    size: f64,
    max_w: f64,
    measure: &mut dyn FnMut(&str, f64) -> f64,
) -> String {
    if measure(text, size) <= max_w {
        return text.to_owned();
    }
    let mut cut: String = text.to_owned();
    while cut.chars().count() > 1 {
        cut.pop();
        let dotted = format!("{cut}…");
        if measure(&dotted, size) <= max_w {
            return dotted;
        }
    }
    "…".to_owned()
}

/// The stat card: label above, the big number counting up, delta and note
/// below. At reveal 1 the number is the data through the formatter.
fn stat(
    spec: &ChartSpec,
    reveal: f64,
    w: f64,
    _h: f64,
    style: Style,
    measure: &mut dyn FnMut(&str, f64) -> f64,
) -> ChartGeometry {
    let mut geometry = ChartGeometry::empty();
    let value = spec
        .series
        .first()
        .and_then(|series| series.values.first().copied().flatten())
        .unwrap_or(0.0);
    let shown = value * reveal.clamp(0.0, 1.0);
    let big = style.font_size * 3.0;
    let mut y = style.pad;
    if let Some(label) = spec.labels.first().filter(|label| !label.is_empty()) {
        geometry.labels.push(Label {
            x: style.pad,
            y,
            text: label.clone(),
            color: style.ink,
            size: style.font_size,
        });
        y += style.line_height * 1.4;
    }
    // The number, the delta and the note end at the box's right edge: the
    // width is measured here, so the renderer draws left-aligned.
    let number = format_with_unit(shown, spec.decimals, spec.unit.as_deref());
    let number_x = (w - style.pad - measure(&number, big)).max(style.pad);
    geometry.labels.push(Label {
        x: number_x,
        y,
        text: number,
        color: style.ink,
        size: big,
    });
    y += big * 1.3;
    let green = Color::hex("#3fb950").expect("a fixed hex color");
    let red = Color::hex("#ff7b72").expect("a fixed hex color");
    if let Some(delta) = spec.stat.as_ref().and_then(|stat| stat.delta.clone()) {
        let good = match spec.better {
            Better::Up => delta.trim_start().starts_with('+'),
            Better::Down => delta.trim_start().starts_with('-'),
        };
        let size = style.font_size * 1.2;
        let delta_x = (w - style.pad - measure(&delta, size)).max(style.pad);
        geometry.labels.push(Label {
            x: delta_x,
            y,
            text: delta,
            color: if good { green } else { red },
            size,
        });
        y += style.line_height * 1.6;
    }
    if let Some(note) = spec.stat.as_ref().and_then(|stat| stat.note.clone()) {
        let size = style.font_size * 0.85;
        let note_x = (w - style.pad - measure(&note, size)).max(style.pad);
        geometry.labels.push(Label {
            x: note_x,
            y,
            text: note,
            color: style.ink,
            size,
        });
    }
    geometry
}

/// The donut: the ring on the left, the legend on the right. The ring
/// sweeps the reveal fraction; the legend always carries the data, exactly.
fn donut(
    spec: &ChartSpec,
    reveal: f64,
    w: f64,
    h: f64,
    style: Style,
    measure: &mut dyn FnMut(&str, f64) -> f64,
) -> ChartGeometry {
    let mut geometry = ChartGeometry::empty();
    let values: Vec<f64> = spec
        .series
        .first()
        .map(|series| series.values.iter().filter_map(|value| *value).collect())
        .unwrap_or_default();
    let total: f64 = values.iter().sum();
    let legend_w = (w * 0.45).clamp(style.font_size * 9.0, w - 2.0 * style.pad);
    let ring_w = (w - legend_w - 2.0 * style.pad).max(0.0);
    let r = ((ring_w).min(h - 2.0 * style.pad) / 2.0).max(1.0);
    let cx = style.pad + ring_w / 2.0;
    let cy = style.pad + (h - 2.0 * style.pad).min(2.0 * r) / 2.0;
    let hole_r = r * spec.hole.clamp(0.0, 0.95);
    let mut angle = -std::f64::consts::FRAC_PI_2;
    for (index, value) in values.iter().enumerate() {
        let fraction = if total > 0.0 { value / total } else { 0.0 };
        let sweep = fraction * std::f64::consts::TAU * reveal;
        geometry.arcs.push(Arc {
            cx,
            cy,
            r,
            hole_r,
            start: angle,
            sweep,
            color: spec
                .colors
                .get(index)
                .copied()
                .unwrap_or_else(default_colors_first),
        });
        angle += fraction * std::f64::consts::TAU;
    }
    // The legend: one row per slice, the number exactly the data's.
    let rows = values.len();
    let row_h = style.line_height * 1.35;
    let legend_h = (row_h * rows as f64).min(h - 2.0 * style.pad);
    let start_y = style.pad + ((h - 2.0 * style.pad) - legend_h) / 2.0;
    let legend_x = style.pad + ring_w + style.pad;
    let text_x = legend_x + style.font_size * 1.2;
    let text_max_w = (w - style.pad - text_x).max(0.0);
    for (index, value) in values.iter().enumerate() {
        let y = start_y + index as f64 * row_h;
        let color = spec
            .colors
            .get(index)
            .copied()
            .unwrap_or_else(default_colors_first);
        geometry.bars.push(Bar {
            x: legend_x,
            y: y + style.font_size * 0.25,
            w: style.font_size * 0.9,
            h: style.font_size * 0.9,
            color,
        });
        let label = spec.labels.get(index).cloned().unwrap_or_default();
        let percent = if total > 0.0 {
            format_number(value / total * 100.0, spec.decimals)
        } else {
            "0".to_owned()
        };
        let whole = format!("{label} {percent}%");
        let line = if measure(&whole, style.font_size) <= text_max_w {
            whole
        } else {
            fit_text(&label, style.font_size, text_max_w, measure)
        };
        geometry.labels.push(Label {
            x: text_x,
            y,
            text: line,
            color: style.ink,
            size: style.font_size,
        });
    }
    geometry
}

/// The bar and line charts: an axis, the grid, the ticks, the x labels and
/// the series, grown by the reveal fraction.
fn axes(
    spec: &ChartSpec,
    reveal: f64,
    w: f64,
    h: f64,
    style: Style,
    measure: &mut dyn FnMut(&str, f64) -> f64,
) -> ChartGeometry {
    let stacked = matches!(spec.kind, ChartKind::Bar { stacked: true });
    let area = matches!(spec.kind, ChartKind::Line { area: true });
    let mut geometry = ChartGeometry::empty();
    let data_max = spec
        .series
        .iter()
        .flat_map(|series| series.values.iter().filter_map(|value| *value))
        .fold(0.0_f64, f64::max);
    let max = axis_max(spec.max, data_max);
    // The y axis: five ticks, right-aligned before the plot's left edge.
    let mut tick_w = 0.0_f64;
    let tick_texts: Vec<String> = (0..=4)
        .map(|tick| {
            let value = max * f64::from(tick) / 4.0;
            format_with_unit(value, spec.decimals, spec.unit.as_deref())
        })
        .collect();
    for text in &tick_texts {
        tick_w = tick_w.max(measure(text, style.font_size * 0.85));
    }
    let left = style.pad + tick_w + style.font_size * 0.5;
    let bottom = h - style.pad - style.line_height;
    let plot_w = (w - left - style.pad).max(0.0);
    let plot_h = (bottom - style.pad).max(0.0);
    for (tick, text) in tick_texts.iter().enumerate() {
        let y = bottom - plot_h * f64::from(tick as u32) / 4.0;
        geometry.grid.push(GridLine {
            x1: left,
            y1: y,
            x2: left + plot_w,
            y2: y,
            color: style.grid,
            width: 1.0,
        });
        let width = measure(text, style.font_size * 0.85);
        geometry.labels.push(Label {
            x: left - style.font_size * 0.5 - width,
            y: y - style.line_height * 0.6,
            text: text.clone(),
            color: style.ink,
            size: style.font_size * 0.85,
        });
    }
    // The x labels, one per label, centered under their group.
    let labels = spec.labels.len().max(1);
    let group_w = plot_w / f64::from(labels as u32);
    for (index, label) in spec.labels.iter().enumerate() {
        let max_label_w = group_w - style.font_size * 0.3;
        let text = fit_text(label, style.font_size * 0.85, max_label_w, measure);
        let width = measure(&text, style.font_size * 0.85);
        geometry.labels.push(Label {
            x: left + (index as f64 + 0.5) * group_w - width / 2.0,
            y: bottom + style.font_size * 0.35,
            text,
            color: style.ink,
            size: style.font_size * 0.85,
        });
    }
    let colors = |index: usize| {
        spec.colors
            .get(index)
            .copied()
            .unwrap_or_else(default_colors_first)
    };
    if let ChartKind::Bar { .. } = spec.kind {
        if stacked {
            // One bar per label, the series piled from the baseline; each
            // segment grows by the reveal fraction, so the pile rises in
            // step with the timeline.
            let bar_w = (group_w * 0.7).max(1.0);
            for (label_index, _) in spec.labels.iter().enumerate() {
                let mut cumulative = 0.0_f64;
                for (series_index, series) in spec.series.iter().enumerate() {
                    let Some(value) = series.values.get(label_index).copied().flatten() else {
                        continue;
                    };
                    let height = value / max * plot_h * reveal;
                    if height > 0.0 {
                        geometry.bars.push(Bar {
                            x: left + label_index as f64 * group_w + (group_w - bar_w) / 2.0,
                            y: bottom - cumulative / max * plot_h * reveal - height,
                            w: bar_w,
                            h: height,
                            color: colors(series_index),
                        });
                    }
                    cumulative += value;
                }
            }
        } else {
            // Grouped: one bar per series beside its neighbors in the group.
            let series_count = spec.series.len().max(1);
            let inner = group_w * 0.7;
            let bar_w = (inner / f64::from(series_count as u32) * 0.8).max(1.0);
            for (label_index, _) in spec.labels.iter().enumerate() {
                for (series_index, series) in spec.series.iter().enumerate() {
                    let Some(value) = series.values.get(label_index).copied().flatten() else {
                        continue;
                    };
                    let height = value / max * plot_h * reveal;
                    if height > 0.0 {
                        geometry.bars.push(Bar {
                            x: left
                                + label_index as f64 * group_w
                                + (group_w - inner) / 2.0
                                + series_index as f64 * inner / f64::from(series_count as u32)
                                + (inner / f64::from(series_count as u32) - bar_w) / 2.0,
                            y: bottom - height,
                            w: bar_w,
                            h: height,
                            color: colors(series_index),
                        });
                    }
                }
            }
        }
        return geometry;
    }
    // Lines: one polyline per series through the revealed fraction.
    for (series_index, series) in spec.series.iter().enumerate() {
        let points: Vec<(f64, f64)> = series
            .values
            .iter()
            .enumerate()
            .filter_map(|(index, value)| {
                value.map(|value| {
                    (
                        left + (index as f64 + 0.5) * group_w,
                        bottom - value / max * plot_h,
                    )
                })
            })
            .collect();
        let shown = drawn_points(&points, reveal);
        if area && shown.len() >= 2 {
            let mut filled = shown.clone();
            let last = *shown.last().expect("at least two points");
            let first = shown[0];
            filled.push((last.0, bottom));
            filled.push((first.0, bottom));
            geometry.areas.push(Poly {
                points: filled,
                color: colors(series_index),
                width: 0.0,
            });
        }
        if shown.len() >= 2 {
            geometry.polys.push(Poly {
                points: shown,
                color: colors(series_index),
                width: (style.font_size * 0.16).max(1.5),
            });
        }
    }
    geometry
}

/// The part of a polyline the reveal fraction has drawn: the full segments
/// up to the fraction, then the interpolated point inside the last one.
fn drawn_points(points: &[(f64, f64)], reveal: f64) -> Vec<(f64, f64)> {
    if points.len() < 2 || reveal >= 1.0 {
        return points.to_vec();
    }
    if reveal <= 0.0 {
        return points[..1].to_vec();
    }
    let segments = (points.len() - 1) as f64;
    let progress = reveal * segments;
    let whole = progress.floor() as usize;
    if whole >= points.len() - 1 {
        return points.to_vec();
    }
    let mut drawn = points[..=whole].to_vec();
    let (ax, ay) = points[whole];
    let (bx, by) = points[whole + 1];
    let fraction = progress - whole as f64;
    drawn.push((ax + (bx - ax) * fraction, ay + (by - ay) * fraction));
    drawn
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A measure that reads 8 pixels per character at 10 px, whatever the
    /// text — the tests care about placement arithmetic, not shaping.
    fn measure(text: &str, _size: f64) -> f64 {
        text.chars().count() as f64 * 8.0
    }

    fn spec(json: &str) -> ChartSpec {
        parse(json.as_bytes()).unwrap_or_else(|errors| panic!("{errors:?}"))
    }

    const BAR: &str = r#"{
        "type": "bar",
        "data": [
            { "day": "Mon", "uploads": 12 },
            { "day": "Tue", "uploads": 30 }
        ],
        "encoding": { "label": "day", "value": "uploads" }
    }"#;

    const GROUPED: &str = r#"{
        "type": "bar",
        "data": [
            { "day": "Mon", "kind": "uploads", "n": 12 },
            { "day": "Mon", "kind": "edits", "n": 8 },
            { "day": "Tue", "kind": "uploads", "n": 30 },
            { "day": "Tue", "kind": "edits", "n": 4 }
        ],
        "encoding": { "label": "day", "value": "n", "series": "kind" }
    }"#;

    // ---- the reader ----

    #[test]
    fn a_bar_spec_groups_its_rows_into_a_series() {
        let chart = spec(BAR);
        assert_eq!(chart.kind, ChartKind::Bar { stacked: false });
        assert_eq!(chart.labels, ["Mon", "Tue"]);
        assert_eq!(chart.series.len(), 1);
        assert_eq!(chart.series[0].values, [Some(12.0), Some(30.0)]);
    }

    #[test]
    fn a_series_field_splits_grouped_series_in_first_appearance_order() {
        let chart = spec(GROUPED);
        assert_eq!(chart.series.len(), 2);
        assert_eq!(chart.series[0].name, "uploads");
        assert_eq!(chart.series[1].name, "edits");
        assert_eq!(chart.series[0].values, [Some(12.0), Some(30.0)]);
        assert_eq!(chart.series[1].values, [Some(8.0), Some(4.0)]);
    }

    #[test]
    fn a_row_missing_from_one_series_is_a_gap_not_a_zero() {
        let chart = spec(
            r#"{
                "type": "line",
                "data": [
                    { "day": "Mon", "kind": "a", "n": 1 },
                    { "day": "Tue", "kind": "a", "n": 2 },
                    { "day": "Tue", "kind": "b", "n": 5 }
                ],
                "encoding": { "label": "day", "value": "n", "series": "kind" }
            }"#,
        );
        assert_eq!(chart.series[1].values, [None, Some(5.0)]);
    }

    #[test]
    fn stack_area_and_the_rest_of_the_options_read() {
        let chart = spec(
            r##"{
                "type": "bar",
                "data": [ { "d": "Mon", "n": 1 } ],
                "encoding": { "value": "n" },
                "options": { "stack": true, "unit": " ms", "decimals": 1, "max": 100, "colors": ["#112233"] }
            }"##,
        );
        assert_eq!(chart.kind, ChartKind::Bar { stacked: true });
        assert_eq!(chart.unit.as_deref(), Some(" ms"));
        assert_eq!(chart.decimals, Some(1));
        assert_eq!(chart.max, Some(100.0));
        assert_eq!(chart.colors, [Color::opaque(17, 34, 51)]);
    }

    #[test]
    fn a_stat_reads_label_value_delta_note() {
        let chart = spec(
            r#"{
                "type": "stat",
                "data": { "label": "First frame", "value": 4.94, "delta": "-6%", "note": "one core" },
                "options": { "better": "down" }
            }"#,
        );
        assert_eq!(chart.kind, ChartKind::Stat);
        assert_eq!(chart.labels, ["First frame"]);
        assert_eq!(chart.series[0].values, [Some(4.94)]);
        assert_eq!(chart.stat.as_ref().unwrap().delta.as_deref(), Some("-6%"));
        assert_eq!(chart.better, Better::Down);
    }

    #[test]
    fn the_reader_errors_name_their_shape() {
        let errors = parse(b"{ not json").unwrap_err();
        assert_eq!(errors[0].code, "INPUT_CHART_UNREADABLE");
        let errors =
            parse(br#"{"type": "pie", "data": [], "encoding": {"value": "n"}}"#).unwrap_err();
        assert_eq!(errors[0].code, "INPUT_CHART_FORMAT");
        assert!(errors[0].message.contains("pie"));
        let errors =
            parse(br#"{"type": "bar", "data": [], "encoding": {"value": "n"}}"#).unwrap_err();
        assert_eq!(errors[0].code, "INPUT_ITEM_GEOMETRY");
        assert!(errors[0].message.contains("no series"));
        let errors =
            parse(br#"{"type": "bar", "data": [{"d": "Mon"}], "encoding": {"value": "n"}}"#)
                .unwrap_err();
        assert_eq!(errors[0].code, "INPUT_ITEM_GEOMETRY");
        let errors = parse(br#"{"type": "bar", "data": [{"d": 1}], "encoding": {}}"#).unwrap_err();
        assert_eq!(errors[0].code, "INPUT_CHART_FORMAT");
        let errors =
            parse(br#"{"type": "stat", "data": {"label": "x"}, "encoding": {"value": "n"}}"#)
                .unwrap_err();
        assert_eq!(errors[0].code, "INPUT_ITEM_GEOMETRY");
        let errors = parse(
            br#"{"type": "donut", "data": [{"n": 1}], "encoding": {"value": "n"}, "options": {"hole": -0.5}}"#,
        )
        .unwrap_err();
        assert_eq!(errors[0].code, "INPUT_ITEM_GEOMETRY");
        assert!(errors[0].message.contains("hole"));
        let errors = parse(
            br#"{"type": "donut", "data": [{"n": 1}], "encoding": {"value": "n"}, "options": {"colors": ["red"]}}"#,
        )
        .unwrap_err();
        assert_eq!(errors[0].code, "INPUT_COLOR");
    }

    // ---- the formatter ----

    #[test]
    fn the_formatter_shows_the_data_exactly() {
        assert_eq!(format_number(12.0, None), "12");
        assert_eq!(format_number(0.5, None), "0.5");
        assert_eq!(format_number(140.166, None), "140.166");
        assert_eq!(format_number(-7.25, None), "-7.25");
        assert_eq!(format_number(0.0, None), "0");
        assert_eq!(format_number(-0.0, None), "0");
        assert_eq!(format_number(4.94, Some(1)), "4.9");
        assert_eq!(format_number(4.94, Some(2)), "4.94");
        assert_eq!(format_number(4.94, Some(3)), "4.940");
        assert_eq!(format_number(1e21, None), "1000000000000000000000");
        assert_eq!(format_with_unit(12.0, None, Some(" ms")), "12 ms");
    }

    #[test]
    fn every_double_round_trips_through_the_formatter() {
        // The shortest form must read back as the same number: that is the
        // whole promise "no rounding surprises".
        for value in [
            0.1,
            0.2,
            1.0 / 3.0,
            2.0 / 7.0,
            1234567.89,
            1e-7,
            9.87654321e5,
        ] {
            let back: f64 = format_number(value, None).parse().unwrap();
            assert_eq!(back, value, "{} did not read back", value);
        }
    }

    #[test]
    fn the_axis_max_grows_to_a_nice_boundary() {
        assert_eq!(axis_max(Some(100.0), 30.0), 100.0);
        assert_eq!(axis_max(None, 30.0), 50.0);
        assert_eq!(axis_max(None, 4.0), 5.0);
        assert_eq!(axis_max(None, 1.2), 2.0);
        assert_eq!(axis_max(None, 0.0), 1.0);
        assert_eq!(axis_max(None, 2600.0), 5000.0);
    }

    // ---- the layout ----

    fn style() -> ChartStyle {
        ChartStyle {
            font_size: 10.0,
            ink: Color::opaque(240, 240, 245),
            grid: Color::opaque(35, 42, 54),
        }
    }
    // What the layout derives from the style: the padding and the line
    // height, spelled out so the tests compute the same numbers the layout
    // does.
    const PAD: f64 = 6.0;
    const LINE_HEIGHT: f64 = 12.0;

    #[test]
    fn grouped_bars_side_by_side_grow_by_the_reveal() {
        let chart = spec(GROUPED);
        let geometry = layout_chart(&chart, 1.0, 400.0, 300.0, style(), &mut measure);
        // Two groups of two bars.
        assert_eq!(geometry.bars.len(), 4);
        let plot_h = 300.0 - PAD - PAD - LINE_HEIGHT;
        let max = axis_max(None, 30.0);
        // The tallest bar (uploads, Tue, 30) reaches exactly the plot top:
        // at reveal 1 the geometry is the data.
        let tallest = geometry
            .bars
            .iter()
            .cloned()
            .fold(0.0_f64, |m, bar| m.max(bar.h));
        assert!((tallest - 30.0 / max * plot_h).abs() < 1e-9);
        // Every grouped bar ends on the baseline; the two Mon bars sit
        // inside the first group's span.
        let bottom = 300.0 - PAD - LINE_HEIGHT;
        assert!(
            geometry
                .bars
                .iter()
                .all(|bar| (bar.y + bar.h - bottom).abs() < 1e-9)
        );
        let mut xs: Vec<f64> = geometry.bars.iter().map(|bar| bar.x).collect();
        xs.sort_by(f64::total_cmp);
        assert!(
            xs[1] - xs[0] < xs[2] - xs[1],
            "the first two bars group: {xs:?}"
        );
    }

    #[test]
    fn a_reveal_of_zero_draws_nothing_but_the_axes() {
        let chart = spec(GROUPED);
        let geometry = layout_chart(&chart, 0.0, 400.0, 300.0, style(), &mut measure);
        assert!(geometry.bars.is_empty());
        assert!(!geometry.grid.is_empty());
        assert!(!geometry.labels.is_empty());
        let half = layout_chart(&chart, 0.5, 400.0, 300.0, style(), &mut measure);
        let full = layout_chart(&chart, 1.0, 400.0, 300.0, style(), &mut measure);
        for (a, b) in half.bars.iter().zip(&full.bars) {
            assert!(b.h >= a.h);
        }
    }

    #[test]
    fn stacked_bars_pile_one_bar_per_label() {
        let chart = spec(
            r#"{
                "type": "bar",
                "data": [
                    { "d": "Mon", "kind": "a", "n": 10 },
                    { "d": "Mon", "kind": "b", "n": 5 }
                ],
                "encoding": { "label": "d", "value": "n", "series": "kind" },
                "options": { "stack": true }
            }"#,
        );
        let geometry = layout_chart(&chart, 1.0, 400.0, 300.0, style(), &mut measure);
        assert_eq!(geometry.bars.len(), 2);
        // The second segment sits directly on top of the first.
        assert!(
            (geometry.bars[1].y + geometry.bars[1].h - geometry.bars[0].y).abs() < 1e-9,
            "{:?} over {:?}",
            geometry.bars[1],
            geometry.bars[0]
        );
    }

    #[test]
    fn the_line_draws_through_the_revealed_fraction() {
        let chart = spec(
            r#"{
                "type": "line",
                "data": [
                    { "x": "1", "n": 10 }, { "x": "2", "n": 20 },
                    { "x": "3", "n": 30 }, { "x": "4", "n": 40 }
                ],
                "encoding": { "label": "x", "value": "n" }
            }"#,
        );
        let full = layout_chart(&chart, 1.0, 400.0, 300.0, style(), &mut measure);
        assert_eq!(full.polys.len(), 1);
        assert_eq!(full.polys[0].points.len(), 4);
        let half = layout_chart(&chart, 0.5, 400.0, 300.0, style(), &mut measure);
        // One full segment (two points) plus the interpolated midpoint.
        assert_eq!(half.polys[0].points.len(), 3);
        let progress = half.polys[0].points[2].1;
        let (a, b) = (full.polys[0].points[1].1, full.polys[0].points[2].1);
        assert!((progress - (a + b) / 2.0).abs() < 1e-9);
        // An area fills the same shape.
        let area = spec(
            r#"{
                "type": "line",
                "data": [
                    { "x": "1", "n": 10 }, { "x": "2", "n": 20 },
                    { "x": "3", "n": 30 }, { "x": "4", "n": 40 }
                ],
                "encoding": { "label": "x", "value": "n" },
                "options": { "area": true }
            }"#,
        );
        let filled = layout_chart(&area, 1.0, 400.0, 300.0, style(), &mut measure);
        assert_eq!(filled.areas.len(), 1);
        // Two more points: the baseline corners.
        assert_eq!(filled.areas[0].points.len(), full.polys[0].points.len() + 2);
    }

    #[test]
    fn the_donut_sweeps_the_revealed_fraction_with_a_legend() {
        let chart = spec(
            r#"{
                "type": "donut",
                "data": [
                    { "part": "web", "n": 60 }, { "part": "cli", "n": 40 }
                ],
                "encoding": { "label": "part", "value": "n" }
            }"#,
        );
        let full = layout_chart(&chart, 1.0, 500.0, 300.0, style(), &mut measure);
        assert_eq!(full.arcs.len(), 2);
        // The whole ring: the sweeps sum to a full turn.
        let sweeps: f64 = full.arcs.iter().map(|arc| arc.sweep).sum();
        assert!((sweeps - std::f64::consts::TAU).abs() < 1e-9);
        assert_eq!(full.arcs[0].start, -std::f64::consts::FRAC_PI_2);
        // The legend carries the data: "web 60%" and "cli 40%".
        let texts: Vec<&str> = full
            .labels
            .iter()
            .map(|label| label.text.as_str())
            .collect();
        assert!(texts.contains(&"web 60%"), "{texts:?}");
        assert!(texts.contains(&"cli 40%"), "{texts:?}");
        let half = layout_chart(&chart, 0.5, 500.0, 300.0, style(), &mut measure);
        let sweeps: f64 = half.arcs.iter().map(|arc| arc.sweep).sum();
        assert!((sweeps - std::f64::consts::TAU / 2.0).abs() < 1e-9);
    }

    #[test]
    fn the_stat_counts_up_and_lands_exactly_on_the_data() {
        let chart = spec(
            r#"{
                "type": "stat",
                "data": { "label": "First frame", "value": 4.94, "delta": "-6%", "note": "one core" },
                "options": { "unit": " ms", "better": "down" }
            }"#,
        );
        let full = layout_chart(&chart, 1.0, 400.0, 200.0, style(), &mut measure);
        let texts: Vec<&str> = full
            .labels
            .iter()
            .map(|label| label.text.as_str())
            .collect();
        assert!(texts.contains(&"4.94 ms"), "{texts:?}");
        assert!(texts.contains(&"First frame"));
        assert!(texts.contains(&"-6%"));
        assert!(texts.contains(&"one core"));
        // The delta is good under better = "down": it draws green.
        let delta = full
            .labels
            .iter()
            .find(|label| label.text == "-6%")
            .unwrap();
        assert_eq!(delta.color, Color::hex("#3fb950").unwrap());
        let half = layout_chart(&chart, 0.5, 400.0, 200.0, style(), &mut measure);
        let shown = half
            .labels
            .iter()
            .find(|label| label.text.ends_with(" ms"))
            .unwrap();
        assert_eq!(shown.text, "2.47 ms");
        let zero = layout_chart(&chart, 0.0, 400.0, 200.0, style(), &mut measure);
        let shown = zero
            .labels
            .iter()
            .find(|label| label.text.ends_with(" ms"))
            .unwrap();
        assert_eq!(shown.text, "0 ms");
    }

    #[test]
    fn the_axis_ticks_carry_round_numbers_with_the_unit() {
        let chart = spec(
            BAR.replace(
                "\"encoding\"",
                "\"options\": { \"unit\": \" ms\" }, \"encoding\"",
            )
            .as_str(),
        );
        let geometry = layout_chart(&chart, 1.0, 400.0, 300.0, style(), &mut measure);
        let texts: Vec<&str> = geometry
            .labels
            .iter()
            .map(|label| label.text.as_str())
            .collect();
        assert!(texts.contains(&"50 ms"), "{texts:?}");
        assert!(texts.contains(&"0 ms"), "{texts:?}");
    }
}
