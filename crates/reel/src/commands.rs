//! The commands `reel` and `reel-mcp` both run: loading a timeline, the
//! renderer they build, the frame and contact-sheet pipelines, the output
//! rules and the error construction. The CLI parses flags into the value
//! structs below and calls the same functions the MCP tools call, so the
//! two cannot drift.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use agent_contract::Location;
use agent_contract::error::{ContractError, ContractResult, ErrorList};
use reel_core::chart::ChartSpec;
use reel_core::error::{in_file, line_column, parse};
use reel_core::plan::{DrawOp, Inputs, plan_with};
use reel_core::raster::{font_family_name, image_size};
use reel_core::raw::{
    RawBackground, RawChart, RawContainer, RawImage, RawItem, RawTerminal, RawTimeline,
};
use reel_core::resolved::{Background, Item, Timeline, resolve};
use reel_core::terminal::{SourceError, TerminalSession};
use reel_core::{
    CacheSizes, ChartSources, ContactSheetResult, FrameResult, Pixmap, RenderResult, Renderer,
    TerminalSources, ValidateResult, parse_cast, parse_chart, parse_tape, png, validate,
};

/// The arguments of `reel frame` after parsing: values only, no flags.
pub struct FrameCommand {
    /// The timeline file.
    pub path: String,
    /// The moment to render, in seconds.
    pub at: f64,
    /// The fraction of the output size, above 0 and at most 1.
    pub scale: f64,
    /// Where the PNG goes; the default is the command's own.
    pub out: Option<String>,
    /// Whether an existing file may be overwritten.
    pub force: bool,
}

/// The arguments of `reel contact-sheet` after parsing: values only.
pub struct SheetCommand {
    /// The timeline file.
    pub path: String,
    /// Frames per scene, from 1 to 12.
    pub per_scene: usize,
    /// The fraction of the output size, above 0 and at most 1.
    pub scale: f64,
    /// Where the PNG goes; the default is the command's own.
    pub out: Option<String>,
    /// Whether an existing file may be overwritten.
    pub force: bool,
}

/// Which schema `reel schema` prints. The CLI's flags are mutually exclusive
/// and each is at most once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaKind {
    Timeline,
    Validate,
    Frame,
    Sheet,
    Render,
}

// ---- the rules `--scale` and `--per-scene` apply, shared by both callers ----

/// The scale rule both callers apply: a finite fraction above 0 and at most 1.
fn scale_in_range(scale: f64) -> bool {
    scale.is_finite() && scale > 0.0 && scale <= 1.0
}

/// The `INPUT_TYPE` a scale outside its range reports: `given` is how the
/// caller wrote the value, quoted in the message so it reads like the input.
fn scale_error(given: &str, timeline_file: &str) -> ErrorList {
    ErrorList::one(
        ContractError::new(
            "INPUT_TYPE",
            format!("--scale is \"{given}\", which is not a fraction of the output size"),
            "use a fraction from greater than 0 up to 1, such as --scale 0.25",
        )
        .at(Location {
            file: timeline_file.to_owned(),
            line: 1,
            column: 1,
        }),
    )
}

/// The `--scale` of `frame` and `contact-sheet`, parsed from how the CLI
/// wrote it: a fraction from greater than 0 up to 1, defaulting to 1.
/// Anything else is `INPUT_TYPE` at the timeline file, with the rule and an
/// example.
pub fn parse_scale(given: Option<&str>, timeline_file: &str) -> Result<f64, ErrorList> {
    match given {
        None => Ok(1.0),
        Some(given) => parse_scale_written(given, timeline_file),
    }
}

/// The scale rule for a caller that hands over how the argument was written,
/// as the MCP server does for any JSON value: a fraction from greater than 0
/// up to 1; anything else is `INPUT_TYPE` quoting the value as written.
pub fn parse_scale_written(given: &str, timeline_file: &str) -> Result<f64, ErrorList> {
    match given.parse::<f64>() {
        // Non-finite numbers fail the range already; spelled out so the
        // rule reads whole.
        Ok(scale) if scale_in_range(scale) => Ok(scale),
        _ => Err(scale_error(given, timeline_file)),
    }
}

/// The same rule for a caller that hands over a parsed number, as the MCP
/// server does. `given` is the number as written for the error.
pub fn parse_scale_value(scale: f64, timeline_file: &str) -> Result<f64, ErrorList> {
    if scale_in_range(scale) {
        Ok(scale)
    } else {
        Err(scale_error(&scale.to_string(), timeline_file))
    }
}

/// The `INPUT_TYPE` a per-scene count outside 1 to 12 reports.
fn per_scene_error(given: &str, timeline_file: &str) -> ErrorList {
    ErrorList::one(
        ContractError::new(
            "INPUT_TYPE",
            format!("--per-scene is \"{given}\", which is not a number of frames per scene"),
            "use a number of frames per scene from 1 to 12, such as --per-scene 3",
        )
        .at(Location {
            file: timeline_file.to_owned(),
            line: 1,
            column: 1,
        }),
    )
}

/// The same rule for a caller that hands over a parsed count.
pub fn parse_per_scene_value(per_scene: usize, timeline_file: &str) -> Result<usize, ErrorList> {
    if (1..=12).contains(&per_scene) {
        Ok(per_scene)
    } else {
        Err(per_scene_error(&per_scene.to_string(), timeline_file))
    }
}

/// The `INPUT_TYPE` a time that is not a number of seconds reports.
fn at_error(given: &str, timeline_file: &str) -> ErrorList {
    ErrorList::one(
        ContractError::new(
            "INPUT_TYPE",
            format!("--at is \"{given}\", which is not a number of seconds"),
            "use a number of seconds, such as --at 1.5",
        )
        .at(Location {
            file: timeline_file.to_owned(),
            line: 1,
            column: 1,
        }),
    )
}

/// The same rule for a caller that hands over a parsed number.
pub fn parse_at_value(at: f64, timeline_file: &str) -> Result<f64, ErrorList> {
    if at.is_finite() {
        // A negative zero is normalized so the result never reads -0.0.
        Ok(if at == 0.0 { 0.0 } else { at })
    } else {
        Err(at_error(&at.to_string(), timeline_file))
    }
}

/// The `--at` of `frame`, parsed from how the CLI wrote it. Missing is its
/// own `INPUT_TYPE`; a value that does not parse, or parses to a moment no
/// clock names (`nan`, the infinities), is one too. A negative zero is
/// normalized so the result never reads -0.0.
pub fn parse_at_str(given: Option<&str>, timeline_file: &str) -> Result<f64, ErrorList> {
    match given {
        None => Err(ErrorList::one(
            ContractError::new(
                "INPUT_TYPE",
                "frame needs the time to render: pass --at <seconds>".to_owned(),
                "use a number of seconds, such as --at 1.5",
            )
            .at(Location {
                file: timeline_file.to_owned(),
                line: 1,
                column: 1,
            }),
        )),
        Some(given) => parse_at_written(given, timeline_file),
    }
}

/// The time rule for a caller that hands over how the argument was written,
/// as the MCP server does for any JSON value: a finite number of seconds;
/// anything else is `INPUT_TYPE` quoting the value as written. A negative
/// zero is normalized so the result never reads -0.0.
pub fn parse_at_written(given: &str, timeline_file: &str) -> Result<f64, ErrorList> {
    match given.parse::<f64>() {
        Ok(at) if at.is_finite() => Ok(if at == 0.0 { 0.0 } else { at }),
        _ => Err(at_error(given, timeline_file)),
    }
}

/// The per-scene rule for a caller that hands over how the argument was
/// written, as the MCP server does for any JSON value: a whole number from
/// 1 to 12; anything else is `INPUT_TYPE` quoting the value as written.
pub fn parse_per_scene_written(given: &str, timeline_file: &str) -> Result<usize, ErrorList> {
    match given.parse::<usize>() {
        Ok(n) if (1..=12).contains(&n) => Ok(n),
        _ => Err(per_scene_error(given, timeline_file)),
    }
}

/// The `--per-scene` of `contact-sheet`, parsed from how the CLI wrote it:
/// a whole number from 1 to 12, defaulting to 3.
pub fn parse_per_scene_str(given: Option<&str>, timeline_file: &str) -> Result<usize, ErrorList> {
    match given {
        None => Ok(3),
        Some(given) => parse_per_scene_written(given, timeline_file),
    }
}

// ---- the sources the input layers draw from ----

/// The parsed terminal sessions and chart specs a command plans against:
/// the files the timeline names by reference, read and parsed once per
/// command, the way the images are decoded once. The renderer's workers
/// share one of these read-only.
#[derive(Default)]
pub struct Sources {
    /// A cast sits under its source path; a tape under its source path and
    /// its prompt together, since the prompt is part of what the tape
    /// compiles into.
    terminals: HashMap<String, TerminalSession>,
    charts: HashMap<String, ChartSpec>,
}

impl Sources {
    /// The empty answer, for callers that plan without sources.
    pub fn new() -> Self {
        Self::default()
    }

    /// The key a terminal session sits under: the source path, plus the
    /// prompt for a tape (the unit separator never appears in a path).
    fn terminal_key(source: &str, prompt: &str) -> String {
        if is_tape(source) {
            format!("{source}\u{1f}{prompt}")
        } else {
            source.to_owned()
        }
    }
}

impl TerminalSources for Sources {
    fn session(&self, source: &str, prompt: &str) -> Option<&TerminalSession> {
        self.terminals
            .get(&Self::terminal_key(source, prompt))
            .or_else(|| self.terminals.get(source))
    }
}

impl ChartSources for Sources {
    fn chart(&self, source: &str) -> Option<&ChartSpec> {
        self.charts.get(source)
    }
}

/// Whether a source path names a VHS tape; anything else that parses is a
/// cast, and anything else at all is refused before parsing.
fn is_tape(source: &str) -> bool {
    Path::new(source)
        .extension()
        .is_some_and(|ext| ext == "tape")
}

/// Whether a source path names a format the terminal layer reads.
fn known_terminal_source(source: &str) -> bool {
    Path::new(source)
        .extension()
        .is_some_and(|ext| ext == "tape" || ext == "cast")
}

// ---- the commands ----

/// `reel validate`: parse, substitute, validate. No rendering.
pub fn validate_timeline(path: &str) -> ContractResult<ValidateResult> {
    let loaded = load(path)?;
    let timeline = loaded.timeline;
    Ok(ValidateResult {
        width: timeline.output.width,
        height: timeline.output.height,
        fps: timeline.output.fps,
        duration: timeline.duration(),
        scenes: timeline
            .scenes
            .iter()
            .map(|scene| reel_core::SceneInfo {
                id: scene.id.clone(),
                start: scene.start,
                duration: scene.duration,
            })
            .collect(),
    })
}

/// `reel frame`: renders one frame. This is the only place a font system is
/// built, and only the fonts the timeline names are loaded.
pub fn render_frame(args: &FrameCommand) -> ContractResult<FrameResult> {
    let timeline_file = args.path.clone();
    let at = parse_at_value(args.at, &timeline_file)?;
    let scale = parse_scale_value(args.scale, &timeline_file)?;

    let loaded = load(&args.path)?;
    let mut renderer = build_renderer(&loaded, &args.path)?;
    let timeline = loaded.timeline;

    // Planning needs each image's pixel size while the measurer holds the
    // renderer mutably, so the sizes are snapshotted and the two borrow the
    // renderer separately. The terminal sessions and chart specs load() has
    // parsed answer the other two questions.
    let sizes = CacheSizes::new(renderer.image_sizes());
    let inputs = Inputs {
        images: &sizes,
        terminals: &loaded.sources,
        charts: &loaded.sources,
    };
    let frame_plan =
        match plan_with(&timeline, at, scale, &inputs, &mut renderer) {
            Ok(Some(frame_plan)) => frame_plan,
            Ok(None) => {
                return Err(ErrorList::one(
                    ContractError::new(
                        "INPUT_FRAME_TIME",
                        format!(
                            "time {at} is outside the video, which lasts {} s",
                            timeline.duration()
                        ),
                        format!(
                            "use a time from 0 up to but not including {}",
                            timeline.duration()
                        ),
                    )
                    .at(Location {
                        file: timeline_file,
                        line: 1,
                        column: 1,
                    }),
                ));
            }
            // A container that cannot hold its content stops the frame: the one
            // error, at the container's line, found by the same search that
            // locates an item by its place in the scene.
            Err(layout) => {
                let message = layout.message.clone();
                return Err(ErrorList::one(
                    ContractError::new("INPUT_LAYOUT", layout.message, layout.hint)
                        .at(item_location(&loaded.text, &args.path, &message)),
                ));
            }
        };

    // A scale that rounds the output down to nothing plans a frame with no
    // pixels; nothing can be drawn in one, so report the scale instead.
    if frame_plan.width == 0 || frame_plan.height == 0 {
        return Err(ErrorList::one(
            ContractError::new(
                "INPUT_TYPE",
                format!(
                    "--scale {scale} makes a {}x{} frame {}x{} pixels",
                    timeline.output.width,
                    timeline.output.height,
                    frame_plan.width,
                    frame_plan.height
                ),
                "use a larger --scale",
            )
            .at(Location {
                file: timeline_file,
                line: 1,
                column: 1,
            }),
        ));
    }

    // An image planned with an empty box is one whose pixel size the planner
    // did not know. The binary loads every image the timeline names before
    // it plans, so only a bug here can reach this — but a library user
    // planning without the sizes source can, and drawing an empty box would
    // silently hide the cause. Children of containers are planned too.
    if let Some(image) = an_empty_planned_image(&frame_plan.ops) {
        return Err(ErrorList::one(
            ContractError::new(
                "INPUT_IMAGE_UNREADABLE",
                format!(
                    "image \"{}\" plans a 0x0 box because its pixel size is unknown",
                    image.source
                ),
                "an image draws only after its bytes are in the renderer's cache with Renderer::load_images; check that the image was loaded",
            )
            .at(Location {
                file: timeline_file,
                line: 1,
                column: 1,
            }),
        ));
    }

    let out = args.out.clone().unwrap_or_else(|| default_frame_path(at));
    ensure_output_absent(&out, args.force, &timeline_file)?;

    let pixmap = renderer.render(&frame_plan);
    write_png(&pixmap, &out, "frame", &timeline_file)?;

    Ok(FrameResult {
        path: out,
        width: frame_plan.width,
        height: frame_plan.height,
        scene: frame_plan.scene,
        scene_time: frame_plan.scene_time,
    })
}

/// `reel contact-sheet`: renders a grid of frames, n per scene, evenly
/// spaced, one PNG labelled by scene id and time (design 12.2).
pub fn render_contact_sheet(args: &SheetCommand) -> ContractResult<ContactSheetResult> {
    render_contact_sheet_full(args).map(|(sheet, _)| sheet)
}

/// The same command, plus the moment of every tile: what the MCP server
/// reports with the sheet, so a chain of looks costs one call. The CLI's
/// result is unchanged.
pub fn render_contact_sheet_full(
    args: &SheetCommand,
) -> ContractResult<(ContactSheetResult, Vec<f64>)> {
    let timeline_file = args.path.clone();
    let per_scene = parse_per_scene_value(args.per_scene, &timeline_file)?;
    let scale = parse_scale_value(args.scale, &timeline_file)?;

    let loaded = load(&args.path)?;
    let mut renderer = build_renderer(&loaded, &args.path)?;
    let timeline = loaded.timeline;

    // Every tile is labelled, and a label needs a font: a timeline without
    // [fonts] would render a sheet with no labels and no error, so it is
    // refused here instead (design 5, INPUT_LABEL_FONT).
    if renderer.font_names().is_empty() {
        return Err(ErrorList::one(
            ContractError::new(
                "INPUT_LABEL_FONT",
                "contact-sheet needs a font under [fonts] to label the tiles",
                "add at least one entry under [fonts]",
            )
            .at(Location {
                file: timeline_file,
                line: 1,
                column: 1,
            }),
        ));
    }

    // A scale that rounds a tile down to nothing draws nothing; refused
    // here, before any tile is planned, the way `frame` refuses its scale.
    let tile_w = (f64::from(timeline.output.width) * scale).round() as u32;
    let tile_h = (f64::from(timeline.output.height) * scale).round() as u32;
    if tile_w == 0 || tile_h == 0 {
        return Err(ErrorList::one(
            ContractError::new(
                "INPUT_TYPE",
                format!(
                    "--scale {scale} makes a {}x{} tile {tile_w}x{tile_h} pixels",
                    timeline.output.width, timeline.output.height
                ),
                "use a larger --scale",
            )
            .at(Location {
                file: timeline_file,
                line: 1,
                column: 1,
            }),
        ));
    }

    let out = args
        .out
        .clone()
        .unwrap_or_else(|| "reel-sheet.png".to_owned());
    ensure_output_absent(&out, args.force, &timeline_file)?;

    // One tile that cannot be planned is one error for the sheet, at the
    // container's line, and nothing is written.
    let sizes = CacheSizes::new(renderer.image_sizes());
    let inputs = Inputs {
        images: &sizes,
        terminals: &loaded.sources,
        charts: &loaded.sources,
    };
    let sheet =
        reel_core::contact_sheet::render(&timeline, per_scene, scale, &inputs, &mut renderer)
            .map_err(|layout| {
                let message = layout.message.clone();
                ErrorList::one(
                    ContractError::new("INPUT_LAYOUT", layout.message, layout.hint)
                        .at(item_location(&loaded.text, &args.path, &message)),
                )
            })?;

    write_png(&sheet, &out, "sheet", &timeline_file)?;

    let times = reel_core::contact_sheet::tile_times(&timeline, per_scene);
    Ok((
        ContactSheetResult {
            path: out,
            width: sheet.width(),
            height: sheet.height(),
            tiles: timeline.scenes.len() * per_scene,
        },
        times,
    ))
}

/// The arguments of `reel render` after parsing: values only, no flags.
pub struct RenderCommand {
    /// The timeline file.
    pub path: String,
    /// Where the MP4 goes.
    pub out: String,
    /// Whether an existing file may be overwritten.
    pub force: bool,
}

/// The `--out` of `render`, which the command needs: the video is too dear
/// to write wherever a default points. Missing is its own `INPUT_TYPE`, the
/// way missing `--at` is on `frame`.
pub fn parse_out_str(given: Option<&str>, timeline_file: &str) -> Result<String, ErrorList> {
    given.map(str::to_owned).ok_or_else(|| {
        ErrorList::one(
            ContractError::new(
                "INPUT_TYPE",
                "render needs the file to write: pass --out <file.mp4>".to_owned(),
                "choose a path for the video, such as --out video.mp4",
            )
            .at(Location {
                file: timeline_file.to_owned(),
                line: 1,
                column: 1,
            }),
        )
    })
}

/// `reel render`: every frame of every scene planned and rasterized by the
/// core, streamed as raw pixels to FFmpeg, the per-scene segments cached by
/// content hash, and the output assembled from them. The encoder adapter
/// lives in [`crate::video`]; this is the pipeline around it.
pub fn render_timeline(args: &RenderCommand) -> ContractResult<RenderResult> {
    let timeline_file = args.path.clone();

    // The environment first: a machine without ffmpeg learns it at once,
    // before any parsing.
    let ffmpeg = crate::video::find_ffmpeg()?;

    let loaded = load(&args.path)?;
    // The full validation of the assets a render needs — fonts readable,
    // images decodable — happens when the renderer is built; the workers
    // later rebuild their own renderers from the same bytes.
    let validator = build_renderer(&loaded, &args.path)?;
    drop(validator);

    let Loaded {
        raw,
        timeline,
        text,
        fonts,
        images,
        sources,
        terminals,
        charts,
    } = loaded;

    // H.264 in yuv420p needs even dimensions; a PNG frame may be odd, a
    // video may not (design section 10, stage 4).
    let (width, height, fps) = (
        timeline.output.width,
        timeline.output.height,
        timeline.output.fps,
    );
    if width % 2 == 1 || height % 2 == 1 {
        let odd = if width % 2 == 1 { width } else { height };
        let which = if width % 2 == 1 { "width" } else { "height" };
        return Err(ErrorList::one(
            ContractError::new(
                "INPUT_OUTPUT",
                format!("video is {width}x{height}; {which} {odd} is odd, and H.264 in yuv420p needs even dimensions"),
                "use even pixel sizes in [output]; a PNG frame may be odd, a video may not",
            )
            .at(output_location(&text, &timeline_file, &format!("{which} {odd}"))),
        ));
    }

    ensure_output_absent(&args.out, args.force, &timeline_file)?;

    // The schedule: one slot per frame of the whole video, each with its
    // scene. The runs are the segments: contiguous frames of one scene.
    let slots: Vec<reel_core::FrameSlot> = reel_core::Frames::new(&timeline).collect();
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    for (position, slot) in slots.iter().enumerate() {
        match runs.last_mut() {
            Some((scene, _, count)) if *scene == slot.scene => *count += 1,
            _ => runs.push((slot.scene, position, 1)),
        }
    }

    // The bytes the cache keys hash and the workers render from: every font
    // file read once, every image already in memory from `load`.
    let font_bytes: Vec<(String, Vec<u8>)> = fonts
        .iter()
        .map(|(name, path)| {
            let bytes = std::fs::read(path).map_err(|error| {
                ErrorList::one(
                    ContractError::new(
                        "INPUT_FONT_MISSING",
                        format!("font \"{name}\" cannot be read: {error}"),
                        "check that the file exists and can be read",
                    )
                    .at(font_location(&text, &timeline_file, name)),
                )
            })?;
            Ok((name.clone(), bytes))
        })
        .collect::<Result<Vec<_>, ErrorList>>()?;
    let image_bytes: Vec<(String, Vec<u8>)> = images
        .iter()
        .map(|image| (image.source.clone(), image.bytes.clone()))
        .collect();
    let fonts_by_name: std::collections::HashMap<&str, &Vec<u8>> = font_bytes
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes))
        .collect();
    let images_by_path: std::collections::HashMap<&str, &Vec<u8>> = image_bytes
        .iter()
        .map(|(path, bytes)| (path.as_str(), bytes))
        .collect();
    // The terminal and chart bytes the cache keys hash, keyed by source
    // name: the same read-once list `load` built.
    let terminal_bytes: std::collections::HashMap<&str, &Vec<u8>> = terminals
        .iter()
        .map(|source| (source.source.as_str(), &source.bytes))
        .collect();
    let chart_bytes: std::collections::HashMap<&str, &Vec<u8>> = charts
        .iter()
        .map(|source| (source.source.as_str(), &source.bytes))
        .collect();

    let settings = crate::video::EncoderSettings {
        width,
        height,
        fps,
        threads: crate::video::encoder_threads(),
    };
    let label = settings.label();
    let cache = crate::cache::SegmentCache::new();

    // One job per run, keyed by everything that affects its pixels. A key
    // already stored is a scene the render skips entirely.
    let mut jobs = Vec::with_capacity(runs.len());
    let mut cached_scenes = 0usize;
    for &(scene_index, first, count) in &runs {
        let scene = &timeline.scenes[scene_index];
        let scene_fonts = referenced_fonts(scene, &fonts_by_name);
        let scene_images = referenced_images(scene, &images_by_path);
        let scene_sources = referenced_sources(scene, &terminal_bytes, &chart_bytes);
        let key = crate::cache::SegmentKey {
            settings: &label,
            scale: 1.0,
            width,
            height,
            fps,
            first_frame: first as u64,
            frames: count as u64,
            raw: &raw,
            scene_index,
            fonts: &scene_fonts,
            images: &scene_images,
            sources: &scene_sources,
        }
        .hex();
        let cached = cache.contains(&key);
        if cached {
            cached_scenes += 1;
        }
        jobs.push(crate::video::SegmentJob {
            scene: scene_index,
            first,
            count,
            key,
            cached,
        });
    }

    // The pixel sizes the planner asks for while the measurer borrows the
    // workers' renderers: one snapshot, the way `frame` takes it.
    let sizes = reel_core::CacheSizes::new(
        image_bytes
            .iter()
            .filter_map(|(source, bytes)| image_size(bytes).map(|size| (source.clone(), size)))
            .collect(),
    );

    let context = crate::video::RenderContext {
        timeline: &timeline,
        slots: &slots,
        fonts: &font_bytes,
        images: &image_bytes,
        sizes: &sizes,
        sources: &sources,
    };
    let segments = crate::video::encode_segments(
        &ffmpeg,
        &settings,
        &context,
        &jobs,
        &cache,
        &std::env::temp_dir(),
        crate::video::render_threads(),
    )
    .map_err(|error| encode_error(error, &text, &timeline_file))?;

    crate::video::concat(
        &ffmpeg,
        &segments,
        Path::new(&args.out),
        &std::env::temp_dir(),
    )
    .map_err(|errors| {
        let mut errors = errors;
        for error in &mut errors.0 {
            error.location = Some(Location {
                file: timeline_file.clone(),
                line: 1,
                column: 1,
            });
        }
        errors
    })?;

    Ok(RenderResult {
        path: args.out.clone(),
        width,
        height,
        fps,
        duration: slots.len() as f64 / f64::from(fps),
        frames: slots.len() as u64,
        cached: cached_scenes,
        encoded: runs.len() - cached_scenes,
    })
}

/// The fonts one scene references, with their bytes, in name order: what
/// the scene's pixels depend on, for the cache key.
fn referenced_fonts(
    scene: &reel_core::Scene,
    fonts_by_name: &std::collections::HashMap<&str, &Vec<u8>>,
) -> Vec<(String, Vec<u8>)> {
    let mut names = std::collections::BTreeSet::new();
    font_names(&scene.items, &mut names);
    names
        .into_iter()
        .filter_map(|name| {
            fonts_by_name
                .get(name.as_str())
                .map(|bytes| (name, (*bytes).clone()))
        })
        .collect()
}

fn font_names(items: &[Item], into: &mut std::collections::BTreeSet<String>) {
    for item in items {
        match item {
            Item::Text(text) => {
                into.insert(text.font.clone());
                into.extend(text.fallback.iter().cloned());
            }
            Item::Container(container) => font_names(&container.items, into),
            _ => {}
        }
    }
}

/// The images one scene references, with their bytes, in path order: the
/// scene's background and its image items, the children of containers
/// included.
fn referenced_images(
    scene: &reel_core::Scene,
    images_by_path: &std::collections::HashMap<&str, &Vec<u8>>,
) -> Vec<(String, Vec<u8>)> {
    let mut paths = std::collections::BTreeSet::new();
    if let Some(Background::Image { path, .. }) = &scene.background {
        paths.insert(path.clone());
    }
    image_paths(&scene.items, &mut paths);
    paths
        .into_iter()
        .filter_map(|path| {
            images_by_path
                .get(path.as_str())
                .map(|bytes| (path, (*bytes).clone()))
        })
        .collect()
}

fn image_paths(items: &[Item], into: &mut std::collections::BTreeSet<String>) {
    for item in items {
        match item {
            Item::Image(image) => {
                into.insert(image.path.clone());
            }
            Item::Container(container) => image_paths(&container.items, into),
            _ => {}
        }
    }
}

/// The terminal and chart sources one scene references, with their bytes,
/// in source order: what the scene's pixels depend on besides its fonts
/// and images, for the cache key. Children of containers included.
fn referenced_sources(
    scene: &reel_core::Scene,
    terminal_bytes: &std::collections::HashMap<&str, &Vec<u8>>,
    chart_bytes: &std::collections::HashMap<&str, &Vec<u8>>,
) -> Vec<(String, Vec<u8>)> {
    let mut names = std::collections::BTreeSet::new();
    source_names(&scene.items, &mut names);
    names
        .into_iter()
        .filter_map(|name| {
            terminal_bytes
                .get(name.as_str())
                .or_else(|| chart_bytes.get(name.as_str()))
                .map(|bytes| (name, (*bytes).clone()))
        })
        .collect()
}

fn source_names(items: &[Item], into: &mut std::collections::BTreeSet<String>) {
    for item in items {
        match item {
            Item::Terminal(terminal) => {
                into.insert(terminal.source.clone());
            }
            Item::Chart(chart) => {
                into.insert(chart.source.clone());
            }
            Item::Container(container) => source_names(&container.items, into),
            _ => {}
        }
    }
}

/// The contract errors an encode can end in: a frame the planner could not
/// lay out is the container's `INPUT_LAYOUT`, found in the timeline the way
/// `frame` finds it; the encoder's own words are a `TOOL_ENCODE`; a render
/// thread that stopped without either is a tool failure.
fn encode_error(error: crate::video::EncodeError, text: &str, timeline_file: &str) -> ErrorList {
    let at = Location {
        file: timeline_file.to_owned(),
        line: 1,
        column: 1,
    };
    match error {
        crate::video::EncodeError::Layout(layout) => {
            let message = layout.message.clone();
            ErrorList::one(
                ContractError::new("INPUT_LAYOUT", layout.message, layout.hint).at(item_location(
                    text,
                    timeline_file,
                    &message,
                )),
            )
        }
        crate::video::EncodeError::Encoder(reason) => ErrorList::one(
            ContractError::new(
                "TOOL_ENCODE",
                reason,
                "check that ffmpeg runs and the disk has space, then render again",
            )
            .at(at),
        ),
        crate::video::EncodeError::Threads(reason) => ErrorList::one(
            ContractError::new(
                "TOOL_FAILED",
                format!("the render stopped before every frame was ready: {reason}"),
                "this is a bug in the tool; report it to the maintainers",
            )
            .at(at),
        ),
    }
}

/// `reel schema`: the JSON Schema of the timeline, or of a command's result.
pub fn schema_command(kind: SchemaKind) -> ContractResult<serde_json::Value> {
    Ok(match kind {
        SchemaKind::Timeline => reel_core::timeline_schema(),
        SchemaKind::Validate => reel_core::validate_result_schema(),
        SchemaKind::Frame => reel_core::frame_result_schema(),
        SchemaKind::Sheet => reel_core::contact_sheet_result_schema(),
        SchemaKind::Render => reel_core::render_result_schema(),
    })
}

/// The default output path of `frame`: `reel-frame-0-7s.png` for
/// `--at 0.7`, in the current directory.
pub fn default_frame_path(at: f64) -> String {
    let moment = at.to_string().replace('.', "-");
    format!("reel-frame-{moment}s.png")
}

/// Refuses to overwrite an existing output unless `--force` was given: the
/// rule `frame` and `contact-sheet` share.
fn ensure_output_absent(out: &str, force: bool, timeline_file: &str) -> Result<(), ErrorList> {
    if force || std::fs::metadata(out).is_err() {
        return Ok(());
    }
    Err(ErrorList::one(
        ContractError::new(
            "INPUT_OUT_EXISTS",
            format!("{out} already exists"),
            "pass --force to overwrite it or choose another path with --out",
        )
        .at(Location {
            file: timeline_file.to_owned(),
            line: 1,
            column: 1,
        }),
    ))
}

/// Encodes a pixmap as PNG and writes it to `out`: the one place the
/// contract's `TOOL_ENCODE` and `INPUT_OUT_WRITE` errors are built, for the
/// `frame` and the `contact-sheet` of `subject`.
fn write_png(
    pixmap: &Pixmap,
    out: &str,
    subject: &str,
    timeline_file: &str,
) -> Result<(), ErrorList> {
    let encoded = png(pixmap).map_err(|error| {
        ErrorList::one(
            ContractError::new(
                "TOOL_ENCODE",
                format!("the {subject} cannot be encoded as PNG: {error}"),
                "this is a bug in the tool; report it to the maintainers",
            )
            .at(Location {
                file: timeline_file.to_owned(),
                line: 1,
                column: 1,
            }),
        )
    })?;
    std::fs::write(out, encoded).map_err(|error| {
        ErrorList::one(
            ContractError::new(
                "INPUT_OUT_WRITE",
                format!("cannot write {out}: {error}"),
                "check that the directory exists and is writable, or choose another path with --out",
            )
            .at(Location {
                file: timeline_file.to_owned(),
                line: 1,
                column: 1,
            }),
        )
    })?;
    Ok(())
}

/// One image file the timeline names: its source name (the path as written,
/// after variable substitution), its bytes, and where the path is written,
/// so a decode failure can still be located after `load` has returned.
struct ImageFile {
    source: String,
    marker: String,
    occurrence: usize,
    bytes: Vec<u8>,
}

/// What loading yields: the timeline, the raw model it was parsed from (the
/// segment cache keys hash its tables), its text (so a planning error can be
/// located later), the font files that passed detection as `(name, path)`
/// pairs, the image files named by the scenes, and the terminal and chart
/// sources — parsed for the planner, bytes for the cache keys.
struct Loaded {
    raw: reel_core::raw::RawTimeline,
    timeline: Timeline,
    text: String,
    fonts: Vec<(String, String)>,
    images: Vec<ImageFile>,
    sources: Sources,
    terminals: Vec<SourceFile>,
    charts: Vec<SourceFile>,
}

/// One terminal or chart source the timeline names: its key (source path,
/// plus the prompt for a tape), the source name the resolved model carries,
/// and the bytes the cache keys hash. Every problem a source can have is
/// reported while `load` parses it, so nothing here locates a later error.
struct SourceFile {
    key: String,
    source: String,
    bytes: Vec<u8>,
}

/// Reads the timeline file, parses, resolves and validates it, and checks
/// that every font and image it names exists and is readable: the font
/// detection is the same the renderer applies (a font database with that one
/// file loaded yields at least one face), and an image must be a PNG or a
/// JPEG by its bytes — checked from the header, so `validate` stays cheap —
/// while `frame` full-decodes the same files on the way into the renderer.
/// No renderer is built here and nothing is drawn. Every problem found is
/// reported in one pass.
fn load(path: &str) -> Result<Loaded, ErrorList> {
    let text = std::fs::read_to_string(path).map_err(|error| {
        ErrorList::one(
            ContractError::new(
                "INPUT_TOML",
                format!("cannot read {path}: {error}"),
                "check that the path points at the timeline file",
            )
            .at(Location {
                file: path.to_owned(),
                line: 1,
                column: 1,
            }),
        )
    })?;
    let raw: RawTimeline = parse(&text).map_err(|errors| in_file(errors, path))?;

    let mut errors = ErrorList::default();
    let timeline = match resolve(&raw, &text) {
        Ok(timeline) => Some(timeline),
        Err(failed) => {
            errors = failed;
            None
        }
    };

    let directory = timeline_directory(path);
    let mut fonts = Vec::with_capacity(raw.fonts.len());
    for (name, written) in &raw.fonts {
        let resolved = directory.join(written);
        match std::fs::read(&resolved) {
            // The same detection `Renderer::new` applies: a font database
            // with only this file loaded must yield at least one face.
            Ok(bytes) if font_family_name(&bytes).is_some() => {
                fonts.push((name.clone(), resolved.to_string_lossy().into_owned()));
            }
            Ok(_) => errors.push(
                ContractError::new(
                    "INPUT_FONT_UNREADABLE",
                    format!("font \"{name}\" points at \"{written}\", which is not a file reel can read as a font"),
                    "check that the file is a font (TrueType or OpenType)",
                )
                .at(font_location(&text, path, name)),
            ),
            Err(_) => errors.push(
                ContractError::new(
                    "INPUT_FONT_MISSING",
                    format!("font \"{name}\" points at \"{written}\", which does not exist or cannot be read"),
                    format!(
                        "create the font file or fix the path in [fonts]; paths are relative to the timeline file, and reel looked for {}",
                        resolved.display()
                    ),
                )
                .at(font_location(&text, path, name)),
            ),
        }
    }

    // Every image the timeline names, scene backgrounds first in file order
    // and then the items, each read once per distinct source. The resolved
    // timeline holds the substituted paths; the raw model holds the text the
    // location search looks for. A timeline whose resolve failed is not
    // searched: its paths may name variables that never resolved.
    let mut images = Vec::new();
    let mut source_collections = SourceCollections::new();
    if let Some(timeline) = &timeline {
        for (index, scene) in timeline.scenes.iter().enumerate() {
            let raw_scene = &raw.scenes[index];
            if let Some(Background::Image { path: source, .. }) = &scene.background {
                let written = match &raw_scene.background {
                    Some(RawBackground::Image(image)) => image.image.as_str(),
                    _ => source,
                };
                collect_image(
                    &mut images,
                    &mut errors,
                    &text,
                    path,
                    source,
                    directory.join(written),
                    &format!("image = \"{written}\""),
                );
            }
            collect_item_images(
                &mut images,
                &mut errors,
                &text,
                path,
                &directory,
                &scene.items,
                &raw_scene.items,
            );
        }
        // The terminal sessions and chart specs, beside the images: the
        // same walk, the same located errors, one parse per distinct source.
        for (index, scene) in timeline.scenes.iter().enumerate() {
            collect_item_sources(
                &mut source_collections,
                &mut errors,
                &text,
                path,
                &directory,
                &scene.items,
                &raw.scenes[index].items,
            );
        }
    }

    if !errors.0.is_empty() {
        return Err(in_file(errors, path));
    }
    let timeline = timeline.expect("no errors means resolve succeeded");
    validate(&timeline).map_err(|failed| locate(failed, &text, path))?;
    Ok(Loaded {
        raw,
        timeline,
        text,
        fonts,
        images,
        sources: source_collections.sources,
        terminals: source_collections.terminals,
        charts: source_collections.charts,
    })
}

/// Reads one image file the timeline names. A missing file is
/// `INPUT_IMAGE_MISSING` and one that is not a PNG or a JPEG is
/// `INPUT_IMAGE_UNREADABLE`, both at the line of the path. A source already
/// collected is not read again: the renderer's cache keeps pixels by source
/// name, so two items naming one file share the one read.
fn collect_image(
    images: &mut Vec<ImageFile>,
    errors: &mut ErrorList,
    text: &str,
    file: &str,
    source: &str,
    resolved_path: std::path::PathBuf,
    marker: &str,
) {
    if images.iter().any(|image| image.source == source) {
        return;
    }
    let occurrence = images.iter().filter(|image| image.marker == marker).count();
    let location = image_location(text, file, marker, occurrence);
    match std::fs::read(&resolved_path) {
        Ok(bytes) if image_size(&bytes).is_some() => images.push(ImageFile {
            source: source.to_owned(),
            marker: marker.to_owned(),
            occurrence,
            bytes,
        }),
        Ok(_) => errors.push(
            ContractError::new(
                "INPUT_IMAGE_UNREADABLE",
                format!("image \"{source}\" is not a file reel can read as an image"),
                "check that the file is a PNG or a JPEG",
            )
            .at(location),
        ),
        Err(_) => errors.push(
            ContractError::new(
                "INPUT_IMAGE_MISSING",
                format!("image \"{source}\" does not exist or cannot be read"),
                format!(
                    "create the image file or fix the path; paths are relative to the timeline file, and reel looked for {}",
                    resolved_path.display()
                ),
            )
            .at(location),
        ),
    }
}

/// Collects the images of a scene's items, children of containers included:
/// the resolved and raw items walk side by side, so a child's written path
/// gives the location the same way a rooted item's does. When the raw tree
/// does not match (it cannot, after a successful resolve), the substituted
/// path stands in for the written one and the search falls back to line 1.
fn collect_item_images(
    images: &mut Vec<ImageFile>,
    errors: &mut ErrorList,
    text: &str,
    file: &str,
    directory: &Path,
    items: &[Item],
    raw_items: &[RawItem],
) {
    for (index, item) in items.iter().enumerate() {
        match item {
            Item::Image(image) => {
                let written = match raw_items.get(index) {
                    Some(RawItem::Image(RawImage { path, .. })) => path.as_str(),
                    _ => &image.path,
                };
                collect_image(
                    images,
                    errors,
                    text,
                    file,
                    &image.path,
                    directory.join(written),
                    &format!("path = \"{written}\""),
                );
            }
            Item::Container(container) => {
                let raw_children: &[RawItem] = match raw_items.get(index) {
                    Some(RawItem::Row(RawContainer { items, .. }))
                    | Some(RawItem::Column(RawContainer { items, .. })) => items,
                    _ => &[],
                };
                collect_item_images(
                    images,
                    errors,
                    text,
                    file,
                    directory,
                    &container.items,
                    raw_children,
                );
            }
            _ => {}
        }
    }
}

/// What one load collects: the parsed sources the planner consults, and
/// the bytes the cache keys hash.
struct SourceCollections {
    sources: Sources,
    terminals: Vec<SourceFile>,
    charts: Vec<SourceFile>,
}

impl SourceCollections {
    fn new() -> Self {
        Self {
            sources: Sources::new(),
            terminals: Vec::new(),
            charts: Vec::new(),
        }
    }
}

/// Collects the terminal sessions and chart specs a scene's items name,
/// children of containers included: the resolved and raw items walk side by
/// side, so the written path gives the location the same way an image's
/// does. One distinct source parses once; the parsed session or spec goes
/// into the collections and its bytes with it. A missing file, an
/// unreadable one, a bad cast header, a refused tape command or a broken
/// chart spec is reported at the item's `source` line — and the source
/// file's own line, when the format names one.
fn collect_item_sources(
    collections: &mut SourceCollections,
    errors: &mut ErrorList,
    text: &str,
    file: &str,
    directory: &Path,
    items: &[Item],
    raw_items: &[RawItem],
) {
    for (index, item) in items.iter().enumerate() {
        match item {
            Item::Terminal(terminal) => {
                let written = match raw_items.get(index) {
                    Some(RawItem::Terminal(RawTerminal { source, .. })) => source.as_str(),
                    _ => &terminal.source,
                };
                let marker = format!("source = \"{written}\"");
                let key = Sources::terminal_key(&terminal.source, &terminal.prompt);
                if collections.terminals.iter().any(|stored| stored.key == key) {
                    continue;
                }
                let location = source_location(text, file, &marker, collections.terminals.len());
                if !known_terminal_source(written) {
                    errors.push(
                        ContractError::new(
                            "INPUT_TYPE",
                            format!(
                                "the terminal's source is \"{written}\", which is neither a .cast nor a .tape"
                            ),
                            "source is a session file: \"session.cast\" (asciicast v2) or \"demo.tape\" (a VHS tape)",
                        )
                        .at(location),
                    );
                    continue;
                }
                match std::fs::read(directory.join(written)) {
                    Ok(bytes) => match parse_terminal(&bytes, written, &terminal.prompt) {
                        Ok(session) => {
                            collections
                                .sources
                                .terminals
                                .insert(key.clone(), session);
                            collections.terminals.push(SourceFile {
                                key,
                                source: terminal.source.clone(),
                                bytes,
                            });
                        }
                        Err(failures) => {
                            for failure in failures {
                                errors.push(
                                    ContractError::new(
                                        failure.code,
                                        failure.message,
                                        failure.hint,
                                    )
                                    .at(Location {
                                        file: written.to_owned(),
                                        line: failure.line as u32,
                                        column: 1,
                                    }),
                                );
                            }
                        }
                    },
                    Err(_) => errors.push(
                        ContractError::new(
                            "INPUT_TERMINAL_MISSING",
                            format!(
                                "the terminal's source \"{}\" does not exist or cannot be read",
                                terminal.source
                            ),
                            format!(
                                "create the session file or fix the path; paths are relative to the timeline file, and reel looked for {}",
                                directory.join(written).display()
                            ),
                        )
                        .at(location),
                    ),
                }
            }
            Item::Chart(chart) => {
                let written = match raw_items.get(index) {
                    Some(RawItem::Chart(RawChart { source, .. })) => source.as_str(),
                    _ => &chart.source,
                };
                let marker = format!("source = \"{written}\"");
                if collections
                    .charts
                    .iter()
                    .any(|stored| stored.key == chart.source)
                {
                    continue;
                }
                let location = source_location(text, file, &marker, collections.charts.len());
                match std::fs::read(directory.join(written)) {
                    Ok(bytes) => match parse_chart(&bytes) {
                        Ok(spec) => {
                            collections
                                .sources
                                .charts
                                .insert(chart.source.clone(), spec);
                            collections.charts.push(SourceFile {
                                key: chart.source.clone(),
                                source: chart.source.clone(),
                                bytes,
                            });
                        }
                        Err(failures) => {
                            for failure in failures {
                                errors.push(
                                    ContractError::new(
                                        failure.code,
                                        failure.message,
                                        failure.hint,
                                    )
                                    .at(Location {
                                        file: written.to_owned(),
                                        line: failure.line as u32,
                                        column: failure.column as u32,
                                    }),
                                );
                            }
                        }
                    },
                    Err(_) => errors.push(
                        ContractError::new(
                            "INPUT_CHART_MISSING",
                            format!(
                                "the chart's source \"{}\" does not exist or cannot be read",
                                chart.source
                            ),
                            format!(
                                "create the spec file or fix the path; paths are relative to the timeline file, and reel looked for {}",
                                directory.join(written).display()
                            ),
                        )
                        .at(location),
                    ),
                }
            }
            Item::Container(container) => {
                let raw_children: &[RawItem] = match raw_items.get(index) {
                    Some(RawItem::Row(RawContainer { items, .. }))
                    | Some(RawItem::Column(RawContainer { items, .. })) => items,
                    _ => &[],
                };
                collect_item_sources(
                    collections,
                    errors,
                    text,
                    file,
                    directory,
                    &container.items,
                    raw_children,
                );
            }
            _ => {}
        }
    }
}

/// Parses one terminal source by its extension: `.cast` as asciicast v2,
/// `.tape` as a VHS tape compiled against the item's prompt.
fn parse_terminal(
    bytes: &[u8],
    written: &str,
    prompt: &str,
) -> Result<TerminalSession, Vec<SourceError>> {
    if is_tape(written) {
        let text = String::from_utf8(bytes.to_vec()).map_err(|_| {
            vec![SourceError {
                line: 1,
                code: "INPUT_TERMINAL_UNREADABLE",
                message: "the tape is not UTF-8 text".to_owned(),
                hint: "a VHS tape is UTF-8 text".to_owned(),
            }]
        })?;
        parse_tape(&text, prompt)
    } else {
        parse_cast(bytes)
    }
}

/// The line a terminal or chart source is written on: the `occurrence`-th
/// `source = "…"` line, found by search the way an image path is.
fn source_location(text: &str, file: &str, marker: &str, occurrence: usize) -> Location {
    match nth_line_offset(text, marker, occurrence) {
        Some(offset) => located(text, file, offset),
        None => Location {
            file: file.to_owned(),
            line: 1,
            column: 1,
        },
    }
}

/// The directory the timeline lives in: every path it names is relative to it.
fn timeline_directory(path: &str) -> PathBuf {
    Path::new(path)
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// The line of a font's entry in `[fonts]`, found by search; the first line
/// when the entry cannot be found.
fn font_location(text: &str, path: &str, name: &str) -> Location {
    let marker = format!("{name} = \"");
    match nth_line_offset(text, &marker, 0) {
        Some(offset) => located(text, path, offset),
        None => Location {
            file: path.to_owned(),
            line: 1,
            column: 1,
        },
    }
}

/// The line an image path is written on: the `occurrence`-th line that
/// contains the marker — `path = "…"` for an item, `image = "…"` for a scene
/// background — found by search the way [`font_location`] finds a font's
/// line; the first line when it cannot be found.
fn image_location(text: &str, file: &str, marker: &str, occurrence: usize) -> Location {
    match nth_line_offset(text, marker, occurrence) {
        Some(offset) => located(text, file, offset),
        None => Location {
            file: file.to_owned(),
            line: 1,
            column: 1,
        },
    }
}

/// The byte offset of the start of the `occurrence`-th line that contains
/// `marker`, counted from the first; `None` when there are fewer.
fn nth_line_offset(text: &str, marker: &str, occurrence: usize) -> Option<usize> {
    let mut seen = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if line.contains(marker) {
            if seen == occurrence {
                return Some(offset);
            }
            seen += 1;
        }
        offset += line.len();
    }
    None
}

/// The location of a line's start, found by search.
fn located(text: &str, path: &str, offset: usize) -> Location {
    let (line, column) = line_column(text, offset);
    Location {
        file: path.to_owned(),
        line,
        column,
    }
}

/// Fills in a location for every error that has none. Validate runs in the
/// core, which never sees the file, so its errors arrive unlocated; the
/// binary has the text and searches it, the way [`font_location`] does:
///
/// - `INPUT_OUTPUT` reports at the line of the field the message names
///   (`width`, `height` or `fps`) inside the `[output]` table, else the
///   first of those lines, else the `[output]` line, else line 1;
/// - `INPUT_ITEM_GEOMETRY` reports at the item's `type` line: the message
///   names the scene and the item's index in the scene, and the index-th
///   `type = "…"` line after the scene's `id = "…"` line and before the next
///   scene is that item's — the same search resolve uses for its own
///   locations — else the scene's line, else line 1.
///
/// The search runs over plain text, so a comment that repeats a marker can
/// point the error at the wrong line; the fallback chain keeps every error
/// located inside the file either way.
fn locate(mut errors: ErrorList, text: &str, path: &str) -> ErrorList {
    for error in &mut errors.0 {
        if error.location.is_some() {
            continue;
        }
        error.location = Some(match error.code.as_str() {
            "INPUT_OUTPUT" => output_location(text, path, &error.message),
            "INPUT_ITEM_GEOMETRY" => item_location(text, path, &error.message),
            _ => continue,
        });
    }
    errors
}

/// The location of an `INPUT_OUTPUT` error: the `[output]` table's line for
/// the field the message names.
fn output_location(text: &str, path: &str, message: &str) -> Location {
    let Some((start, end)) = table_range(text, "[output]") else {
        return Location {
            file: path.to_owned(),
            line: 1,
            column: 1,
        };
    };
    if let Some(field) = message.split_whitespace().nth(1)
        && let Some(offset) = field_line_offset(text, (start, end), field)
    {
        return located(text, path, offset);
    }
    for name in ["width", "height", "fps"] {
        if let Some(offset) = field_line_offset(text, (start, end), name) {
            return located(text, path, offset);
        }
    }
    located(text, path, start)
}

/// What an item message names: text like
/// `scene "intro" item 1 (rect): property w is -10, …` holds the scene's id,
/// the item's index in the scene, and the item's type.
fn item_reference(message: &str) -> Option<(String, usize, String)> {
    let after_scene = message.strip_prefix("scene \"")?;
    let quote = after_scene.find('"')?;
    let scene = &after_scene[..quote];
    let after_item = after_scene[quote + 1..]
        .trim_start()
        .strip_prefix("item ")?
        .trim_start();
    let mut words = after_item.split_whitespace();
    let index = words.next()?.parse::<usize>().ok()?;
    let type_name = words
        .next()?
        .trim_matches(|c| c == '(' || c == ')' || c == ':')
        .to_owned();
    Some((scene.to_owned(), index, type_name))
}

/// The location of an `INPUT_ITEM_GEOMETRY` error: the named item's `type`
/// line, else the scene's line.
fn item_location(text: &str, path: &str, message: &str) -> Location {
    let fallback = Location {
        file: path.to_owned(),
        line: 1,
        column: 1,
    };
    let Some((scene, index, type_name)) = item_reference(message) else {
        return fallback;
    };
    let Some(id_offset) = nth_line_offset(text, &format!("id = \"{scene}\""), 0) else {
        return fallback;
    };
    if let Some(offset) = nth_type_line_offset(text, id_offset, index, &type_name) {
        return located(text, path, offset);
    }
    located(text, path, id_offset)
}

/// The byte offset of the start of the `index`-th line (counting from zero)
/// that holds an item's `type = "…"` marker, searched from `from` until the
/// next scene. Every item has exactly one `type` line, in file order, so the
/// index-th such line is the index-th item's; `None` when the scene has
/// fewer items, or the found line does not name the message's type (the
/// text does not match the model), so the caller falls back to the scene.
fn nth_type_line_offset(text: &str, from: usize, index: usize, type_name: &str) -> Option<usize> {
    let mut seen = 0;
    let mut offset = from;
    for line in text[from..].split_inclusive('\n') {
        if line.trim_start().starts_with("[[scenes]]") {
            break;
        }
        if line.contains("type = \"") {
            if seen == index {
                if line.contains(&format!("type = \"{type_name}\"")) {
                    return Some(offset);
                }
                return None;
            }
            seen += 1;
        }
        offset += line.len();
    }
    None
}

/// The byte offsets where the table whose header line is `header` (like
/// `[output]`) starts, and where the next table header line begins.
fn table_range(text: &str, header: &str) -> Option<(usize, usize)> {
    let mut offset = 0;
    let mut start = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        match start {
            None => {
                if trimmed.starts_with(header) {
                    start = Some(offset);
                }
            }
            Some(start) => {
                if trimmed.starts_with('[') {
                    return Some((start, offset));
                }
            }
        }
        offset += line.len();
    }
    start.map(|start| (start, text.len()))
}

/// The byte offset of the first line in `range` that names `field` at its
/// start, like `width = 0`. A longer name (`widthless`) does not match.
fn field_line_offset(text: &str, range: (usize, usize), field: &str) -> Option<usize> {
    let mut offset = range.0;
    for line in text[range.0..range.1].split_inclusive('\n') {
        let trimmed = line.trim_start();
        let rest = trimmed.strip_prefix(field).unwrap_or_default();
        if rest.starts_with(|c: char| c == '=' || c.is_whitespace()) {
            return Some(offset);
        }
        offset += line.len();
    }
    None
}

/// Builds the renderer a rendering command draws with: the font files are
/// read into bytes, the renderer is built from them alone, and every image
/// the timeline names is decoded into its cache. The construction `frame`
/// and `contact-sheet` share; every failure is reported at the line of the
/// font or image it concerns, found by the same searches `load` used.
fn build_renderer(loaded: &Loaded, path: &str) -> Result<Renderer, ErrorList> {
    let mut font_bytes = Vec::with_capacity(loaded.fonts.len());
    let mut read_failures = Vec::new();
    for (name, font_path) in &loaded.fonts {
        match std::fs::read(font_path) {
            Ok(bytes) => font_bytes.push((name.clone(), bytes)),
            Err(error) => read_failures.push((name, error.to_string())),
        }
    }
    if !read_failures.is_empty() {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut errors = ErrorList::default();
        for (name, reason) in read_failures {
            errors.push(
                ContractError::new(
                    "INPUT_FONT_MISSING",
                    format!("font \"{name}\" cannot be read: {reason}"),
                    "check that the file exists and can be read",
                )
                .at(font_location(&text, path, name)),
            );
        }
        return Err(errors);
    }

    let mut renderer = match Renderer::new(font_bytes) {
        Ok(renderer) => renderer,
        Err(failures) => {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            let mut errors = ErrorList::default();
            for (name, reason) in failures {
                errors.push(
                    ContractError::new(
                        "INPUT_FONT_UNREADABLE",
                        format!("font \"{name}\" is not a file reel can read as a font ({reason})"),
                        "check that the file is a font (TrueType or OpenType)",
                    )
                    .at(font_location(&text, path, &name)),
                );
            }
            return Err(errors);
        }
    };

    // The image bytes go into the renderer's cache, which decodes each
    // source once and keeps it for every frame. A file that passed the
    // header check but does not decode whole is reported here, at its line.
    let images = loaded
        .images
        .iter()
        .map(|image| (image.source.clone(), image.bytes.clone()))
        .collect::<Vec<_>>();
    if let Err(failures) = renderer.load_images(images) {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut errors = ErrorList::default();
        for (source, reason) in failures {
            let location = loaded
                .images
                .iter()
                .find(|image| image.source == source)
                .map(|image| image_location(&text, path, &image.marker, image.occurrence))
                .unwrap_or(Location {
                    file: path.to_owned(),
                    line: 1,
                    column: 1,
                });
            errors.push(
                ContractError::new(
                    "INPUT_IMAGE_UNREADABLE",
                    format!(
                        "image \"{source}\" is not a file reel can read as an image ({reason})"
                    ),
                    "check that the file is a PNG or a JPEG",
                )
                .at(location),
            );
        }
        return Err(errors);
    }
    Ok(renderer)
}

/// The first image of the plan that drew a 0x0 box, containers descended.
fn an_empty_planned_image(ops: &[DrawOp]) -> Option<&reel_core::plan::ImageOp> {
    for op in ops {
        match op {
            DrawOp::Image(image) if image.w == 0.0 || image.h == 0.0 => return Some(image),
            DrawOp::Container(container) => {
                if let Some(image) = an_empty_planned_image(&container.ops) {
                    return Some(image);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> &'static str {
        "timeline.toml"
    }

    #[test]
    fn the_scale_rule_accepts_its_range() {
        assert_eq!(parse_scale_value(1.0, file()).unwrap(), 1.0);
        assert_eq!(parse_scale_value(0.25, file()).unwrap(), 0.25);
        assert!(parse_scale_value(f64::MIN_POSITIVE, file()).is_ok());
        for scale in [0.0, -1.0, 1.5, f64::INFINITY, f64::NAN] {
            let error = parse_scale_value(scale, file()).unwrap_err();
            assert_eq!(error.0[0].code, "INPUT_TYPE", "{scale}");
            assert!(error.0[0].hint.contains("--scale"), "{scale}");
        }
    }

    #[test]
    fn the_string_scale_reports_the_value_as_written() {
        let error = parse_scale(Some("2"), file()).unwrap_err();
        assert_eq!(
            error.0[0].message,
            "--scale is \"2\", which is not a fraction of the output size"
        );
        // The number form reads the same way, with the number in the quotes.
        let error = parse_scale_value(2.0, file()).unwrap_err();
        assert_eq!(
            error.0[0].message,
            "--scale is \"2\", which is not a fraction of the output size"
        );
    }

    #[test]
    fn the_per_scene_rule_is_one_to_twelve() {
        assert_eq!(parse_per_scene_value(1, file()).unwrap(), 1);
        assert_eq!(parse_per_scene_value(12, file()).unwrap(), 12);
        for n in [0, 13] {
            let error = parse_per_scene_value(n, file()).unwrap_err();
            assert_eq!(error.0[0].code, "INPUT_TYPE", "{n}");
            assert!(
                error.0[0].message.contains(&n.to_string()),
                "{}",
                error.0[0].message
            );
        }
    }

    #[test]
    fn a_time_that_is_not_a_number_of_seconds_is_an_input_type() {
        let error = parse_at_value(f64::NAN, file()).unwrap_err();
        assert_eq!(error.0[0].code, "INPUT_TYPE");
        assert!(error.0[0].message.contains("--at"));
        assert_eq!(parse_at_value(0.0, file()).unwrap(), 0.0);
        assert_eq!(parse_at_value(-0.0, file()).unwrap(), 0.0);
        assert_eq!(parse_at_value(1.5, file()).unwrap(), 1.5);
    }

    #[test]
    fn the_written_forms_report_the_value_as_written() {
        // The MCP server hands over how the JSON carried the argument; the
        // contract error quotes that, whatever it was.
        let error = parse_per_scene_written("300", file()).unwrap_err();
        assert_eq!(error.0[0].code, "INPUT_TYPE");
        assert_eq!(
            error.0[0].message,
            "--per-scene is \"300\", which is not a number of frames per scene"
        );
        assert_eq!(parse_per_scene_written("3", file()).unwrap(), 3);

        let error = parse_scale_written("half", file()).unwrap_err();
        assert_eq!(error.0[0].code, "INPUT_TYPE");
        assert_eq!(
            error.0[0].message,
            "--scale is \"half\", which is not a fraction of the output size"
        );
        assert_eq!(parse_scale_written("0.25", file()).unwrap(), 0.25);

        let error = parse_at_written("soon", file()).unwrap_err();
        assert_eq!(error.0[0].code, "INPUT_TYPE");
        assert_eq!(
            error.0[0].message,
            "--at is \"soon\", which is not a number of seconds"
        );
        assert_eq!(parse_at_written("1.5", file()).unwrap(), 1.5);
        assert_eq!(parse_at_written("-0.0", file()).unwrap(), 0.0);
    }
}
