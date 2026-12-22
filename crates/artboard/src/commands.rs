//! The commands `artboard` runs: loading a design, the text system and the
//! images its pipeline needs, the four commands, the output rules and the
//! error construction. The CLI parses flags into the value structs below
//! and calls these functions, which a later MCP server calls too.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use agent_contract::Location;
use agent_contract::error::{ContractError, ContractResult, ErrorList};
use artboard_core::TextSystem;
use artboard_core::error::{in_file, line_column, parse};
use artboard_core::layout::ImageSizes;
use artboard_core::{
    Document, InspectFrame, InspectItem, InspectResult, LintReport, PngResult, RawDesign, Renderer,
    SvgFile, SvgResult, validate,
};
use artboard_core::{design_schema, inspect_result_schema, lint_report_schema};
use artboard_core::{
    layout, lint, png as encode_png, png_result_schema, resolve, svg_result_schema,
};

/// The arguments of `artboard lint` after parsing: values only, no flags.
pub struct LintArgs {
    /// The design file.
    pub path: String,
    /// Whether warnings also exit 1.
    pub strict: bool,
}

/// The arguments of `artboard inspect` after parsing.
pub struct InspectArgs {
    /// The design file.
    pub path: String,
    /// One frame's id, when the command names one.
    pub frame: Option<String>,
}

/// The arguments of `artboard svg` after parsing.
pub struct SvgArgs {
    /// The design file.
    pub path: String,
    /// One frame's id, when the command names one.
    pub frame: Option<String>,
    /// Where the SVG goes: a file path with `--frame`, a directory without.
    pub out: Option<String>,
    /// Whether existing files may be overwritten.
    pub force: bool,
}

/// The arguments of `artboard png` after parsing.
pub struct PngArgs {
    /// The design file.
    pub path: String,
    /// One frame's id, when the command names one.
    pub frame: Option<String>,
    /// The scale as the CLI wrote it; a fraction above 0 and at most 1.
    pub scale: Option<String>,
    /// Where the PNG goes; the default is beside the design file.
    pub out: Option<String>,
    /// Whether an existing file may be overwritten.
    pub force: bool,
}

/// Which schema `artboard schema` prints. The CLI's flags are mutually
/// exclusive and each is at most once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaKind {
    File,
    Lint,
    Inspect,
    Svg,
    Png,
}

/// `artboard lint`: parse, resolve, validate, lay out, check.
pub fn lint_command(args: &LintArgs) -> ContractResult<LintReport> {
    let pipeline = pipeline(&args.path)?;
    let mut text_system = pipeline.text_system()?;
    let sizes = pipeline.sizes();
    let laid =
        layout(&pipeline.document, &mut text_system, &sizes).map_err(|e| in_file(e, &args.path))?;
    Ok(lint(&laid))
}

/// Whether a lint report ends the command with exit 1: an error finding
/// always does; with `--strict`, any finding does.
pub fn lint_fails(report: &LintReport, strict: bool) -> bool {
    if strict {
        !report.findings.is_empty()
    } else {
        report
            .findings
            .iter()
            .any(|finding| finding.severity == artboard_core::Severity::Error)
    }
}

/// `artboard inspect`: the resolved geometry in numbers — the agent's look
/// without a screenshot.
pub fn inspect_command(args: &InspectArgs) -> ContractResult<InspectResult> {
    let pipeline = pipeline(&args.path)?;
    let mut text_system = pipeline.text_system()?;
    let sizes = pipeline.sizes();
    let laid =
        layout(&pipeline.document, &mut text_system, &sizes).map_err(|e| in_file(e, &args.path))?;
    if let Some(wanted) = &args.frame {
        unknown_frame(&frame_ids(&laid), wanted, &args.path)?;
    }
    let frames = laid
        .frames
        .iter()
        .filter(|frame| args.frame.as_deref().is_none_or(|id| id == frame.id))
        .map(|frame| InspectFrame {
            id: frame.id.clone(),
            width: frame.width,
            height: frame.height,
            items: items_of(frame),
        })
        .collect();
    Ok(InspectResult { frames })
}

/// Every drawn item of a frame, in file order, with its box.
fn items_of(frame: &artboard_core::LaidFrame) -> Vec<InspectItem> {
    fn walk(node: &artboard_core::Node, out: &mut Vec<InspectItem>) {
        // A connector's box is the bounding box of its route; it is an item
        // like any other, and inspect reports it.
        if !matches!(node.body, artboard_core::Body::Group) {
            out.push(InspectItem {
                name: node.label().to_owned(),
                kind: kind_of(node),
                x: node.box_.x,
                y: node.box_.y,
                w: node.box_.w,
                h: node.box_.h,
                lines: match &node.body {
                    artboard_core::Body::Text { lines, .. } => Some(*lines),
                    _ => None,
                },
            });
        }
        for child in &node.children {
            walk(child, out);
        }
    }
    let mut items = Vec::new();
    for node in &frame.nodes {
        walk(node, &mut items);
    }
    items
}

/// The type an item draws as, as the file writes it.
fn kind_of(node: &artboard_core::Node) -> String {
    match &node.body {
        artboard_core::Body::Rect { .. } => "rect".to_owned(),
        artboard_core::Body::Text { .. } => "text".to_owned(),
        artboard_core::Body::Image { .. } => "image".to_owned(),
        artboard_core::Body::Container { axis, .. } => axis.name().to_owned(),
        artboard_core::Body::Connector(_) => "connector".to_owned(),
        artboard_core::Body::Group => "group".to_owned(),
    }
}

/// `artboard svg`: the native export. With `--frame`, one SVG file; without,
/// one SVG per frame, named by the frame's id, in the `--out` directory.
pub fn export_svg(args: &SvgArgs) -> ContractResult<SvgResult> {
    let pipeline = pipeline(&args.path)?;
    let mut text_system = pipeline.text_system()?;
    let sizes = pipeline.sizes();
    let laid =
        layout(&pipeline.document, &mut text_system, &sizes).map_err(|e| in_file(e, &args.path))?;
    if let Some(wanted) = &args.frame {
        unknown_frame(&frame_ids(&laid), wanted, &args.path)?;
    }
    let frames: Vec<&artboard_core::LaidFrame> = laid
        .frames
        .iter()
        .filter(|frame| args.frame.as_deref().is_none_or(|id| id == frame.id))
        .collect();

    let images = pipeline.images.clone();
    // Without `--frame` the export is a directory of files; a path that is
    // already a file would fail below with a message about a path inside it.
    if let (Some(out), false) = (&args.out, args.frame.is_some())
        && Path::new(out).is_file()
    {
        return Err(ErrorList::one(
            ContractError::new(
                "INPUT_OUT_WRITE",
                format!("{out} is a file, not a directory"),
                "without --frame the export writes one SVG per frame into the --out directory; pass a directory, or --frame <id> to write one file",
            )
            .at(Location {
                file: args.path.to_owned(),
                line: 1,
                column: 1,
            }),
        ));
    }
    let mut files = Vec::with_capacity(frames.len());
    for frame in frames {
        let text = artboard_core::emit(frame, &mut text_system, &ImageBytes(&images));
        let out_path = match (&args.out, args.frame.is_some()) {
            (Some(out), true) => PathBuf::from(out),
            (Some(out), false) => Path::new(out).join(format!("{}.svg", frame.id)),
            (None, _) => design_directory(&args.path).join(format!("{}.svg", frame.id)),
        };
        let out = out_path.to_string_lossy().into_owned();
        ensure_output_absent(&out, args.force, &args.path)?;
        write_output(&out, text.as_bytes(), &args.path)?;
        files.push(SvgFile {
            frame: frame.id.clone(),
            path: out,
            bytes: text.len() as u64,
        });
    }
    Ok(SvgResult { files })
}

/// `artboard png`: a raster preview through the same core.
pub fn export_png(args: &PngArgs) -> ContractResult<PngResult> {
    let design_file = args.path.clone();
    let scale = parse_scale_written(args.scale.as_deref(), &design_file)?;
    let pipeline = pipeline(&args.path)?;
    let mut text_system = pipeline.text_system()?;
    let sizes = pipeline.sizes();
    let mut laid =
        layout(&pipeline.document, &mut text_system, &sizes).map_err(|e| in_file(e, &args.path))?;
    if let Some(wanted) = &args.frame {
        unknown_frame(&frame_ids(&laid), wanted, &args.path)?;
    }
    let frame_id = args.frame.clone().unwrap_or_else(|| {
        laid.frames
            .first()
            .expect("validated: at least one frame")
            .id
            .clone()
    });
    let Some(frame) = laid.frames.iter_mut().find(|frame| frame.id == frame_id) else {
        // Validate refuses a design with no frames, so this cannot happen.
        return Err(ErrorList::one(
            ContractError::new(
                "INPUT_OUTPUT",
                "the design has no frames",
                "a design needs at least one frame",
            )
            .at(Location {
                file: String::new(),
                line: 1,
                column: 1,
            }),
        ));
    };
    let width = ((frame.width * scale).round() as u32).max(1);
    let height = ((frame.height * scale).round() as u32).max(1);
    // The preview draws at the scale: the frame's geometry is rescaled,
    // text sizes included, so the preview is the same picture, smaller.
    let mut scaled = frame.clone();
    scale_frame(&mut scaled, scale);
    let mut renderer = pipeline.renderer()?;
    let pixmap = renderer.render(&scaled);
    let out = args.out.clone().unwrap_or_else(|| {
        design_directory(&args.path)
            .join(format!("{frame_id}.png"))
            .to_string_lossy()
            .into_owned()
    });
    ensure_output_absent(&out, args.force, &args.path)?;
    let bytes = encode_png(&pixmap).map_err(|error| {
        ErrorList::one(
            ContractError::new(
                "TOOL_ENCODE",
                format!("the frame cannot be encoded as PNG: {error}"),
                "this is a bug in the tool; report it to the maintainers",
            )
            .at(Location {
                file: args.path.clone(),
                line: 1,
                column: 1,
            }),
        )
    })?;
    write_output(&out, &bytes, &args.path)?;
    Ok(PngResult {
        path: out,
        width,
        height,
    })
}

/// The frame ids of a laid design, in file order.
fn frame_ids(laid: &artboard_core::Layout) -> Vec<String> {
    laid.frames.iter().map(|frame| frame.id.clone()).collect()
}

/// Scales a laid frame and everything in it by a fraction: the boxes, the
/// placed points, the routes, and the text sizes the drawing shapes with.
fn scale_frame(frame: &mut artboard_core::LaidFrame, scale: f64) {
    frame.width *= scale;
    frame.height *= scale;
    for node in &mut frame.nodes {
        scale_node(node, scale);
    }
}

fn scale_node(node: &mut artboard_core::Node, scale: f64) {
    node.box_.x *= scale;
    node.box_.y *= scale;
    node.box_.w *= scale;
    node.box_.h *= scale;
    if let Some(placed) = &mut node.placed {
        placed.x *= scale;
        placed.y *= scale;
    }
    match &mut node.body {
        artboard_core::Body::Text {
            paint, wrap_width, ..
        } => {
            paint.size *= scale;
            paint.line_height *= scale;
            *wrap_width = wrap_width.map(|width| width * scale);
        }
        artboard_core::Body::Connector(connector) => {
            for point in &mut connector.route {
                point.0 *= scale;
                point.1 *= scale;
            }
        }
        _ => {}
    }
    for child in &mut node.children {
        scale_node(child, scale);
    }
}

/// `artboard schema`: the JSON Schema of the design file or of a command's
/// result.
pub fn schema_command(kind: SchemaKind) -> ContractResult<serde_json::Value> {
    Ok(match kind {
        SchemaKind::File => design_schema(),
        SchemaKind::Lint => lint_report_schema(),
        SchemaKind::Inspect => inspect_result_schema(),
        SchemaKind::Svg => svg_result_schema(),
        SchemaKind::Png => png_result_schema(),
    })
}

/// The scale rule: a fraction from greater than 0 up to 1, defaulting to
/// 1. Anything else is `INPUT_TYPE` at the design file, with the rule and
///    an example, like reel's own `--scale`.
pub fn parse_scale_written(given: Option<&str>, design_file: &str) -> Result<f64, ErrorList> {
    match given {
        None => Ok(1.0),
        Some(given) => match given.parse::<f64>() {
            Ok(scale) if scale.is_finite() && scale > 0.0 && scale <= 1.0 => Ok(scale),
            _ => Err(ErrorList::one(
                ContractError::new(
                    "INPUT_TYPE",
                    format!("--scale is \"{given}\", which is not a fraction of the output size"),
                    "use a fraction from greater than 0 up to 1, such as --scale 0.25",
                )
                .at(Location {
                    file: design_file.to_owned(),
                    line: 1,
                    column: 1,
                }),
            )),
        },
    }
}

/// The `--frame` a command names, checked against the frames the design
/// has: one that names no frame is `INPUT_FRAME_UNKNOWN`.
fn unknown_frame(known: &[String], wanted: &str, design_file: &str) -> Result<(), ErrorList> {
    if known.iter().any(|id| id == wanted) {
        return Ok(());
    }
    Err(ErrorList::one(
        ContractError::new(
            "INPUT_FRAME_UNKNOWN",
            format!("--frame is \"{wanted}\", which names no frame of the design"),
            format!(
                "name one of the frames the design has: {}",
                if known.is_empty() {
                    "none".to_owned()
                } else {
                    known
                        .iter()
                        .map(|id| format!("`{id}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ),
        )
        .at(Location {
            file: design_file.to_owned(),
            line: 1,
            column: 1,
        }),
    ))
}

/// Refuses to overwrite an existing output unless `--force` was given.
fn ensure_output_absent(out: &str, force: bool, design_file: &str) -> Result<(), ErrorList> {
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
            file: design_file.to_owned(),
            line: 1,
            column: 1,
        }),
    ))
}

/// Writes bytes to an output path.
fn write_output(out: &str, bytes: &[u8], design_file: &str) -> Result<(), ErrorList> {
    std::fs::write(out, bytes).map_err(|error| {
        ErrorList::one(
            ContractError::new(
                "INPUT_OUT_WRITE",
                format!("cannot write {out}: {error}"),
                "check that the directory exists and is writable, or choose another path with --out",
            )
            .at(Location {
                file: design_file.to_owned(),
                line: 1,
                column: 1,
            }),
        )
    })
}

/// The directory the design lives in: the default for every output it
/// writes.
fn design_directory(path: &str) -> PathBuf {
    Path::new(path)
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// The images an SVG embeds, from the pipeline's cache.
struct ImageBytes<'a>(&'a [(String, Vec<u8>)]);

impl artboard_core::ImageSource for ImageBytes<'_> {
    fn data(&self, source: &str) -> Option<(&'static str, &[u8])> {
        self.0
            .iter()
            .find(|(name, _)| name == source)
            .map(|(name, bytes)| {
                let mime: &'static str = if name.to_ascii_lowercase().ends_with(".png") {
                    "image/png"
                } else {
                    "image/jpeg"
                };
                (mime, bytes.as_slice())
            })
    }
}

/// What loading yields, before the pipeline runs. Every command builds
/// from it what its work needs; the fonts and images are already read.
struct Pipeline {
    document: Document,
    fonts: Vec<(String, Vec<u8>)>,
    images: Vec<(String, Vec<u8>)>,
    sizes: BTreeMap<String, (u32, u32)>,
}

impl Pipeline {
    /// A text system over the fonts the design names.
    fn text_system(&self) -> ContractResult<TextSystem> {
        build_text_system(&self.fonts)
    }

    /// The image sizes the layout reads.
    fn sizes(&self) -> SizeMap {
        SizeMap(self.sizes.clone())
    }

    /// A renderer over the same fonts and images.
    fn renderer(&self) -> ContractResult<Renderer> {
        build_renderer(self)
    }
}

/// The image sizes the layout reads, as the trait the core asks.
struct SizeMap(BTreeMap<String, (u32, u32)>);

impl ImageSizes for SizeMap {
    fn size(&self, source: &str) -> Option<(u32, u32)> {
        self.0.get(source).copied()
    }
}

/// Reads the design file, parses, resolves and validates it, and reads
/// every font and image it names: one pass, every problem reported. No
/// renderer is built here and nothing is drawn.
fn pipeline(path: &str) -> ContractResult<Pipeline> {
    let text = std::fs::read_to_string(path).map_err(|error| {
        ErrorList::one(
            ContractError::new(
                "INPUT_TOML",
                format!("cannot read {path}: {error}"),
                "check that the path points at the design file",
            )
            .at(Location {
                file: path.to_owned(),
                line: 1,
                column: 1,
            }),
        )
    })?;
    let raw: RawDesign = parse(&text).map_err(|errors| in_file(errors, path))?;
    let document = resolve(&raw, &text).map_err(|errors| in_file(errors, path))?;
    validate(&document).map_err(|errors| in_file(errors, path))?;

    let directory = design_directory(path);
    let mut errors = ErrorList::default();

    // The fonts: read and detected as the renderer detects them.
    let mut fonts = Vec::with_capacity(raw.fonts.len());
    for (name, written) in &raw.fonts {
        let resolved = directory.join(written);
        match std::fs::read(&resolved) {
            Ok(bytes) => fonts.push((name.clone(), bytes)),
            Err(_) => errors.push(
                ContractError::new(
                    "INPUT_FONT_MISSING",
                    format!("font \"{name}\" points at \"{written}\", which does not exist or cannot be read"),
                    format!(
                        "create the font file or fix the path in [fonts]; paths are relative to the design file, and artboard looked for {}",
                        resolved.display()
                    ),
                )
                .at(font_location(&text, path, name)),
            ),
        }
    }

    // The images: every image item and frame background, in file order,
    // each read once per distinct source.
    let mut images: Vec<(String, Vec<u8>)> = Vec::new();
    for frame in &document.frames {
        if let Some(artboard_core::Background::Image { path: source, .. }) = &frame.background
            && !images.iter().any(|(name, _)| name == source)
        {
            read_image(
                &mut images,
                &mut errors,
                &directory,
                source,
                Location {
                    file: String::new(),
                    line: frame.line,
                    column: frame.column,
                },
            );
        }
        collect_item_images(&frame.items, &mut images, &mut errors, &directory);
    }

    if !errors.0.is_empty() {
        return Err(in_file(errors, path));
    }

    // The image sizes, from the headers of the bytes already read.
    let mut sizes = BTreeMap::new();
    for (source, bytes) in &images {
        if let Some(size) = artboard_core::image_size(bytes) {
            sizes.insert(source.clone(), size);
        }
    }

    Ok(Pipeline {
        document,
        fonts,
        images,
        sizes,
    })
}

/// Reads one image file the design names. A missing file is
/// `INPUT_IMAGE_MISSING` and one that is not a PNG or a JPEG is
/// `INPUT_IMAGE_UNREADABLE`, both at the item's line.
fn read_image(
    images: &mut Vec<(String, Vec<u8>)>,
    errors: &mut ErrorList,
    directory: &Path,
    source: &str,
    location: Location,
) {
    let resolved = directory.join(source);
    match std::fs::read(&resolved) {
        Ok(bytes) if artboard_core::image_size(&bytes).is_some() => {
            images.push((source.to_owned(), bytes));
        }
        Ok(_) => errors.push(
            ContractError::new(
                "INPUT_IMAGE_UNREADABLE",
                format!("image \"{source}\" is not a file artboard can read as an image"),
                "check that the file is a PNG or a JPEG",
            )
            .at(location),
        ),
        Err(_) => errors.push(
            ContractError::new(
                "INPUT_IMAGE_MISSING",
                format!("image \"{source}\" does not exist or cannot be read"),
                format!(
                    "create the image file or fix the path; paths are relative to the design file, and artboard looked for {}",
                    resolved.display()
                ),
            )
            .at(location),
        ),
    }
}

/// Collects the images of a frame's items, children included.
fn collect_item_images(
    items: &[artboard_core::Item],
    images: &mut Vec<(String, Vec<u8>)>,
    errors: &mut ErrorList,
    directory: &Path,
) {
    for item in items {
        let common = item.common();
        if let artboard_core::Item::Image(image) = item
            && !images.iter().any(|(name, _)| name == &image.path)
        {
            read_image(
                images,
                errors,
                directory,
                &image.path,
                Location {
                    file: String::new(),
                    line: common.line,
                    column: common.column,
                },
            );
        }
        match item {
            artboard_core::Item::Group(group) => {
                collect_item_images(&group.items, images, errors, directory);
            }
            artboard_core::Item::Container(container) => {
                collect_item_images(&container.items, images, errors, directory);
            }
            _ => {}
        }
    }
}

/// The line of a font's entry in `[fonts]`, found by search; the first
/// line when the entry cannot be found.
fn font_location(text: &str, path: &str, name: &str) -> Location {
    let marker = format!("{name} = \"");
    let offset = nth_line_offset(text, &marker, 0).unwrap_or(0);
    let (line, column) = line_column(text, offset);
    Location {
        file: path.to_owned(),
        line,
        column,
    }
}

/// The byte offset of the start of the `occurrence`-th line that contains
/// `marker`, counted from the first; the start when there are fewer.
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

/// Builds the text system the pipeline shapes with, from the fonts the
/// design names alone. A file that is not a font is reported by its name.
fn build_text_system(fonts: &[(String, Vec<u8>)]) -> ContractResult<TextSystem> {
    TextSystem::new(fonts.to_vec()).map_err(|failures| {
        let mut errors = ErrorList::default();
        for (name, reason) in failures {
            errors.push(
                ContractError::new(
                    "INPUT_FONT_UNREADABLE",
                    format!("font \"{name}\" is not a file artboard can read as a font ({reason})"),
                    "check that the file is a font (TrueType or OpenType)",
                )
                .at(Location {
                    file: String::new(),
                    line: 1,
                    column: 1,
                }),
            );
        }
        errors
    })
}

/// Builds the renderer a PNG draws with: the fonts are already read, and
/// every image the design names is decoded into its cache.
fn build_renderer(pipeline: &Pipeline) -> ContractResult<Renderer> {
    let mut renderer = Renderer::new(pipeline.fonts.clone()).map_err(|failures| {
        let mut errors = ErrorList::default();
        for (name, reason) in failures {
            errors.push(ContractError::new(
                "INPUT_FONT_UNREADABLE",
                format!("font \"{name}\" is not a file artboard can read as a font ({reason})"),
                "check that the file is a font (TrueType or OpenType)",
            ));
        }
        errors
    })?;
    renderer
        .load_images(pipeline.images.clone())
        .map_err(|failures| {
            let mut errors = ErrorList::default();
            for (source, reason) in failures {
                errors.push(ContractError::new(
                    "INPUT_IMAGE_UNREADABLE",
                    format!(
                        "image \"{source}\" is not a file artboard can read as an image ({reason})"
                    ),
                    "check that the file is a PNG or a JPEG",
                ));
            }
            errors
        })?;
    Ok(renderer)
}
