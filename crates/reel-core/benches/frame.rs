//! Times the two budgets of the design (docs/superpowers/specs/2026-12-21-reel-design.md,
//! section 8) on one 1920x1080 frame: rasterization of a plan with a gradient
//! background, four rectangles (rounded, stroked, semi-transparent, rotated)
//! and two text lines in two fonts, against 10 ms; PNG encoding of the same
//! frame against 50 ms; and the cold cost of building the font system.
//! No harness: `cargo bench -p reel-core --bench frame` prints three lines.
//!
//! ```text
//! raster_1080p_ms <median of 100 renders>
//! png_1080p_ms <median of 20 encodes>
//! font_load_ms <one cold Renderer::new with two fonts>
//! ```

use std::hint::black_box;
use std::time::Instant;

use reel_core::plan::{DrawOp, FramePlan, RectOp, TextOp};
use reel_core::raster::Renderer;
use reel_core::raw::Align;
use reel_core::resolved::{Background, Fill, Stroke};
use reel_core::value::Anchor;
use reel_core::{Color, Direction, Gradient};

const SANS: &[u8] = include_bytes!("../tests/fixtures/fonts/Inter.ttf");
const MONO: &[u8] = include_bytes!("../tests/fixtures/fonts/JetBrainsMono.ttf");

/// The median: with an even sample count, the lower of the two middle
/// samples.
fn median(samples: &[f64]) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[sorted.len() / 2]
}

fn gradient(colors: [Color; 2], direction: Direction) -> Fill {
    Fill::Gradient(Gradient::new(colors.to_vec(), direction).expect("two colors"))
}

/// The plan of a synthetic but representative frame: everything the budget
/// names plus the shapes that cost the renderer the most.
fn frame_plan() -> FramePlan {
    let rect = |op: RectOp| DrawOp::Rect(op);
    let base = RectOp {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
        radius: 0.0,
        opacity: 1.0,
        scale: 1.0,
        rotation: 0.0,
        anchor: Anchor::TopLeft,
        fill: None,
        stroke: None,
    };
    let mut rounded = base.clone();
    rounded.x = 100.0;
    rounded.y = 100.0;
    rounded.w = 400.0;
    rounded.h = 200.0;
    rounded.radius = 40.0;
    rounded.fill = Some(Fill::Solid(Color::opaque(30, 144, 255)));
    let mut stroked = base.clone();
    stroked.x = 600.0;
    stroked.y = 100.0;
    stroked.w = 400.0;
    stroked.h = 200.0;
    stroked.stroke = Some(Stroke {
        color: Color::opaque(240, 240, 245),
        width: 4.0,
    });
    let mut translucent = base.clone();
    translucent.x = 1100.0;
    translucent.y = 100.0;
    translucent.w = 400.0;
    translucent.h = 200.0;
    translucent.opacity = 0.5;
    translucent.fill = Some(Fill::Solid(Color::opaque(240, 240, 245)));
    let mut rotated = base;
    rotated.x = 1600.0;
    rotated.y = 250.0;
    rotated.w = 300.0;
    rotated.h = 300.0;
    rotated.rotation = 15.0;
    rotated.anchor = Anchor::Center;
    rotated.fill = Some(gradient(
        [Color::opaque(10, 42, 85), Color::opaque(30, 144, 255)],
        Direction::Down,
    ));
    let text = |text: &str, font: &str, size: f64, y: f64| {
        DrawOp::Text(TextOp {
            x: 200.0,
            y,
            opacity: 1.0,
            scale: 1.0,
            rotation: 0.0,
            anchor: Anchor::TopLeft,
            text: text.to_string(),
            font: font.to_string(),
            fallback: vec![],
            size,
            line_height: size * 1.2,
            color: Color::opaque(240, 240, 245),
            align: Align::Left,
            wrap_width: None,
            max_lines: None,
        })
    };
    FramePlan {
        width: 1920,
        height: 1080,
        scale: 1.0,
        scene: "bench".into(),
        scene_time: 0.0,
        background: Some(Background::Fill(gradient(
            [Color::opaque(15, 17, 22), Color::opaque(10, 26, 51)],
            Direction::Down,
        ))),
        ops: vec![
            rect(rounded),
            rect(stroked),
            rect(translucent),
            rect(rotated),
            text(
                "The quick brown fox jumps over the lazy dog",
                "sans",
                64.0,
                780.0,
            ),
            text("0123456789 :: 1920 x 1080 :: reel", "mono", 48.0, 900.0),
        ],
    }
}

fn fonts() -> Vec<(String, Vec<u8>)> {
    vec![
        ("sans".to_string(), SANS.to_vec()),
        ("mono".to_string(), MONO.to_vec()),
    ]
}

fn main() {
    // The cold cost of the font system, measured once before anything warms it.
    let started = Instant::now();
    let mut renderer = Renderer::new(fonts()).expect("the two fixture fonts load");
    let font_load_ms = started.elapsed().as_secs_f64() * 1000.0;

    let plan = frame_plan();

    // Five warm-up renders so the glyph cache and the allocator are warm.
    for _ in 0..5 {
        black_box(renderer.render(&plan));
    }

    let mut raster_ms = Vec::with_capacity(100);
    let mut pixmap = None;
    for _ in 0..100 {
        let started = Instant::now();
        let frame = renderer.render(&plan);
        raster_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        pixmap = Some(black_box(frame));
    }
    let pixmap = pixmap.expect("the timed loop renders");

    let mut png_ms = Vec::with_capacity(20);
    let mut encoded_bytes = 0usize;
    for _ in 0..20 {
        let started = Instant::now();
        let encoded = reel_core::encode::png(&pixmap).expect("the frame encodes");
        png_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        encoded_bytes = encoded_bytes.wrapping_add(black_box(encoded.len()));
    }
    black_box(encoded_bytes);

    println!("raster_1080p_ms {}", median(&raster_ms));
    println!("png_1080p_ms {}", median(&png_ms));
    println!("font_load_ms {font_load_ms}");
}
