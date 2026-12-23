//! Times the three budgets the terminal and chart layers declared with the
//! design (docs/superpowers/specs/2026-12-21-reel-design.md, section 8, the
//! three rows of section 13): the raster of one 1080p frame that is one
//! full-screen terminal window, against 10 ms per core — the same budget
//! the plain frame bench carries; the parse of one cast of 10 000 events,
//! against 20 ms; and the layout of one chart of 12 series, against 2 ms.
//! No harness: `cargo bench -p reel-core --bench inputs` prints three
//! lines.
//!
//! ```text
//! terminal_frame_raster_ms <median of 60 renders>
//! cast_parse_10k_ms <median of 40 parses>
//! chart_layout_12_series_ms <median of 200 layouts>
//! ```

use std::hint::black_box;
use std::time::Instant;

use reel_core::Color;
use reel_core::chart::{ChartStyle, layout_chart, parse as parse_chart};
use reel_core::plan::{FramePlan, TermSpan, TerminalOp};
use reel_core::raster::Renderer;
use reel_core::terminal::parse_cast;

const MONO: &[u8] = include_bytes!("../tests/fixtures/fonts/JetBrainsMono.ttf");
const SANS: &[u8] = include_bytes!("../tests/fixtures/fonts/Inter.ttf");

/// The median: with an even sample count, the lower of the two middle
/// samples.
fn median(samples: &[f64]) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[sorted.len() / 2]
}

/// One full-screen 1920x1080 terminal window: the chrome, the dots, the
/// title, the session's lines, and the cursor on.
fn terminal_plan() -> FramePlan {
    let size = 22.0;
    let line_height = size * 1.4;
    let pad = size * 0.9;
    let chrome_h = size * 1.9;
    let (x, y, w, h) = (0.0, 0.0, 1920.0, 1080.0);
    let screen = (x + pad, y + chrome_h, w - 2.0 * pad, h - chrome_h - pad);
    let green = Color::opaque(63, 185, 80);
    let amber = Color::opaque(210, 153, 34);
    let mut spans = Vec::new();
    for index in 0..30 {
        spans.push(TermSpan {
            x: screen.0,
            y: screen.1 + index as f64 * line_height,
            text: format!(
                "ok harness::plan_{index} — 41 checks in 2.{index:02} s, one full line of terminal output at 1080p width"
            ),
            color: if index % 3 == 0 {
                Some(green)
            } else if index % 7 == 0 {
                Some(amber)
            } else {
                None
            },
            bold: index % 4 == 0,
            size,
        });
    }
    FramePlan {
        width: 1920,
        height: 1080,
        scale: 1.0,
        scene: "bench".into(),
        scene_time: 0.5,
        background: Some(reel_core::resolved::Background::Fill(
            reel_core::resolved::Fill::Solid(Color::opaque(11, 14, 20)),
        )),
        ops: vec![reel_core::plan::DrawOp::Terminal(TerminalOp {
            x,
            y,
            w,
            h,
            radius: 16.0,
            opacity: 1.0,
            chrome: Color::opaque(26, 32, 43),
            screen_bg: Color::opaque(15, 17, 22),
            screen_fg: Color::opaque(240, 240, 245),
            dot_colors: [
                Color::opaque(255, 95, 87),
                Color::opaque(254, 188, 46),
                Color::opaque(40, 200, 64),
            ],
            dots: [
                (pad + 6.0, chrome_h / 2.0, 6.0),
                (pad + 20.0, chrome_h / 2.0, 6.0),
                (pad + 34.0, chrome_h / 2.0, 6.0),
            ],
            chrome_h,
            screen,
            title: Some(reel_core::plan::TextOp {
                x: w / 2.0 - 60.0,
                y: (chrome_h - size) / 2.0,
                opacity: 1.0,
                scale: 1.0,
                rotation: 0.0,
                anchor: reel_core::value::Anchor::TopLeft,
                text: "growo · bench".to_owned(),
                font: "mono".to_owned(),
                fallback: Vec::new(),
                size: size * 0.95,
                line_height: size * 1.15,
                color: Color::opaque(240, 240, 245),
                align: reel_core::raw::Align::Left,
                wrap_width: None,
                max_lines: None,
            }),
            font: "mono".to_owned(),
            fallback: Vec::new(),
            line_height,
            spans,
            cursor: Some((screen.0, screen.1 + 30.0 * line_height, 13.0, line_height)),
            cursor_color: Color::opaque(240, 240, 245),
        })],
    }
}

/// A cast of 10 000 events, in memory: the parse budget's input.
fn cast_10k() -> String {
    let mut lines = vec![r#"{"version": 2, "width": 80, "height": 24}"#.to_owned()];
    for index in 0..10_000 {
        lines.push(format!(
            "[{:.3}, \"o\", \"line {} of the ten-thousand-event cast\\r\\n\"]",
            index as f64 / 100.0,
            index
        ));
    }
    lines.join("\n")
}

/// A bar chart of 12 series over 12 labels: the layout budget's input.
fn chart_12_series() -> reel_core::chart::ChartSpec {
    let mut rows = String::new();
    for label in 0..12 {
        for series in 0..12 {
            if label > 0 || series > 0 {
                rows.push_str(", ");
            }
            rows.push_str(&format!(
                "{{ \"day\": \"d{label}\", \"kind\": \"s{series}\", \"n\": {} }}",
                (label * 7 + series * 3) % 40 + 1
            ));
        }
    }
    let json = format!(
        r#"{{ "type": "bar", "data": [{rows}],
             "encoding": {{ "label": "day", "value": "n", "series": "kind" }} }}"#
    );
    parse_chart(json.as_bytes()).expect("the bench chart parses")
}

fn main() {
    // The raster: a fresh renderer once, the same plan drawn again and
    // again — the steady cost one frame costs per core.
    let mut renderer = Renderer::new(vec![
        ("mono".to_owned(), MONO.to_vec()),
        ("sans".to_owned(), SANS.to_vec()),
    ])
    .expect("the bench fonts load");
    let plan = terminal_plan();
    let mut raster_ms = Vec::with_capacity(60);
    let mut drawn = None;
    for _ in 0..60 {
        let started = Instant::now();
        let frame = renderer.render(&plan);
        raster_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        drawn = Some(black_box(frame));
    }
    let _ = drawn.expect("the timed loop renders");

    // The parse: one 10 000-event cast, parsed again and again.
    let cast = cast_10k();
    let bytes = cast.as_bytes();
    let mut parse_ms = Vec::with_capacity(40);
    let mut events = 0usize;
    for _ in 0..40 {
        let started = Instant::now();
        let parsed = parse_cast(bytes).expect("the bench cast parses");
        events = events.wrapping_add(black_box(parsed.events.len()));
        parse_ms.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    black_box(events);

    // The layout: one 12-series chart, laid out again and again.
    let spec = chart_12_series();
    let style = ChartStyle {
        font_size: 26.0,
        ink: Color::opaque(240, 240, 245),
        grid: Color::opaque(35, 42, 54),
    };
    let mut layout_ms = Vec::with_capacity(200);
    let mut bars = 0usize;
    for _ in 0..200 {
        let started = Instant::now();
        let geometry = layout_chart(&spec, 1.0, 1152.0, 712.0, style, &mut |text, _size| {
            text.chars().count() as f64 * 12.0
        });
        bars = bars.wrapping_add(black_box(geometry.bars.len()));
        layout_ms.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    black_box(bars);

    println!("terminal_frame_raster_ms {}", median(&raster_ms));
    println!("cast_parse_10k_ms {}", median(&parse_ms));
    println!("chart_layout_12_series_ms {}", median(&layout_ms));
}
