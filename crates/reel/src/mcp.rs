//! The MCP server of `reel`: four tools over stdio, each a thin adapter
//! over the functions the CLI runs (`commands`), so a harness that speaks
//! MCP reaches reel without a shell. The outputs are the JSON the CLI puts
//! in its envelope's `result`, compact; the failures are tool errors whose
//! text is `CODE: message — hint`, the same `ContractError` the CLI would
//! report (design section 4). Files written land in a session directory of
//! the system temporary directory unless the caller names `out`, and an
//! existing file is never overwritten unless `overwrite` is true.

use agent_contract::Location;
use agent_contract::error::{ContractError, ContractResult, ErrorList};
use rmcp::{
    ErrorData, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};

use crate::commands::{
    self, FrameCommand, SchemaKind, SheetCommand, parse_at_written, parse_per_scene_written,
    parse_scale_written,
};

/// A JSON number the tool validates itself: the field never fails to
/// deserialize, so an argument of the wrong kind — `"soon"` where a number
/// of seconds is expected, `300` where 1 to 12 is, or an integer wider than
/// any fixed-width count — reaches the tool's own rule and comes back as the
/// contract's `INPUT_TYPE`, not the SDK's raw parameter error.
#[derive(Debug, Clone)]
pub struct LenientNumber {
    /// The argument as the JSON carried it.
    value: serde_json::Value,
}

impl<'de> serde::Deserialize<'de> for LenientNumber {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        serde_json::Value::deserialize(deserializer).map(|value| Self { value })
    }
}

impl LenientNumber {
    /// The argument as written: a JSON string without its quotes, anything
    /// else as JSON spells it — what the contract error quotes.
    fn written(&self) -> String {
        match &self.value {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        }
    }
}

/// The whole server: no state that matters, every call carries its own
/// arguments (design section 3).
#[derive(Clone)]
pub struct ReelServer {
    tool_router: ToolRouter<Self>,
}

impl ReelServer {
    pub fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
        }
    }

    /// The output path of a render tool without `out`: the session
    /// directory in the system temporary directory.
    fn session_directory() -> std::path::PathBuf {
        std::env::temp_dir()
            .join("reel-mcp")
            .join(std::process::id().to_string())
    }

    /// The session directory, created; the one write outside the caller's
    /// own paths the server ever makes.
    fn session_output(name: String) -> Result<String, ErrorList> {
        let directory = Self::session_directory();
        std::fs::create_dir_all(&directory).map_err(|error| {
            ErrorList::one(
                ContractError::new(
                    "INPUT_OUT_WRITE",
                    format!(
                        "cannot create the session directory {}: {error}",
                        directory.display()
                    ),
                    "check that the temporary directory exists and is writable, or pass out",
                )
                .at(at_server()),
            )
        })?;
        Ok(directory.join(name).to_string_lossy().into_owned())
    }
}

/// The location of an error the server itself raised: not in any timeline,
/// so the server's own name stands in for the file.
fn at_server() -> Location {
    Location {
        file: "reel-mcp".to_owned(),
        line: 1,
        column: 1,
    }
}

/// The four tools of design section 4. Each one parses its arguments, hands
/// them to the command the CLI runs, and turns the answer into one compact
/// JSON text block, or a tool error with the code and the hint.
#[tool_router]
impl ReelServer {
    #[tool(
        description = "Validate a timeline TOML file without rendering. Run it before any render: every rule is checked in one pass. Returns output size, fps, length and the scenes with start and duration; a broken file returns one error per problem, each with code, line and a fix hint.",
        annotations(read_only_hint = true)
    )]
    fn validate_timeline(
        &self,
        Parameters(args): Parameters<ValidateTimelineArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(answer(commands::validate_timeline(&args.timeline)))
    }

    #[tool(
        description = "Render one frame of a timeline to a PNG and return its path, width, height, scene id and scene time. The cheap look at one moment: pass a small scale, such as 0.25. Without out the PNG goes under the session directory in the system temporary directory (<temp>/reel-mcp/<pid>/); an existing file is never overwritten unless overwrite is true."
    )]
    fn render_frame(
        &self,
        Parameters(args): Parameters<RenderFrameArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        // The numbers arrive as JSON carries them; a value of the wrong kind
        // is refused here, in the contract's words.
        let at = match parse_at_written(&args.at.written(), &args.timeline) {
            Ok(at) => at,
            Err(errors) => return Ok(reported(&errors)),
        };
        let scale = match args.scale.as_ref() {
            None => 1.0,
            Some(scale) => match parse_scale_written(&scale.written(), &args.timeline) {
                Ok(scale) => scale,
                Err(errors) => return Ok(reported(&errors)),
            },
        };
        let out = match args.out {
            Some(out) => out,
            None => match Self::session_output(commands::default_frame_path(at)) {
                Ok(out) => out,
                Err(errors) => return Ok(reported(&errors)),
            },
        };
        let result = commands::render_frame(&FrameCommand {
            path: args.timeline,
            at,
            scale,
            out: Some(out),
            force: args.overwrite.unwrap_or(false),
        });
        Ok(answer(result))
    }

    #[tool(
        description = "Render one labelled grid PNG with n frames per scene of a timeline; one call replaces up to a dozen frame calls. Returns the path, sheet width and height, the number of tiles and the tile times, no image data. Without out the sheet goes under the session directory in the system temporary directory (<temp>/reel-mcp/<pid>/); an existing file is never overwritten unless overwrite is true."
    )]
    fn render_contact_sheet(
        &self,
        Parameters(args): Parameters<RenderContactSheetArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let per_scene = match args.per_scene.as_ref() {
            None => 3,
            Some(per_scene) => {
                match parse_per_scene_written(&per_scene.written(), &args.timeline) {
                    Ok(per_scene) => per_scene,
                    Err(errors) => return Ok(reported(&errors)),
                }
            }
        };
        let scale = match args.scale.as_ref() {
            None => 1.0,
            Some(scale) => match parse_scale_written(&scale.written(), &args.timeline) {
                Ok(scale) => scale,
                Err(errors) => return Ok(reported(&errors)),
            },
        };
        let out = match args.out {
            Some(out) => out,
            None => match Self::session_output("reel-sheet.png".to_owned()) {
                Ok(out) => out,
                Err(errors) => return Ok(reported(&errors)),
            },
        };
        // The tile times go with the sheet: the moment of every tile, so a
        // chain of looks costs one call (design section 9). No image data
        // travels back, only the path.
        let sheet = commands::render_contact_sheet_full(&SheetCommand {
            path: args.timeline,
            per_scene,
            scale,
            out: Some(out),
            force: args.overwrite.unwrap_or(false),
        });
        let sheet = sheet.map(|(sheet, tile_times)| SheetOutput {
            path: sheet.path,
            width: sheet.width,
            height: sheet.height,
            tiles: sheet.tiles,
            tile_times,
        });
        Ok(answer(sheet))
    }

    #[tool(
        description = "Return the JSON Schema of the timeline file, or of a tool's result. Load it once, only when input or output fields are unclear. No argument returns the timeline schema; command is \"validate\", \"frame\" or \"sheet\" for that tool's result schema.",
        annotations(read_only_hint = true)
    )]
    fn reel_schema(
        &self,
        Parameters(args): Parameters<ReelSchemaArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let kind = match args.command.as_deref() {
            None | Some("timeline") => SchemaKind::Timeline,
            Some("validate") => SchemaKind::Validate,
            Some("frame") => SchemaKind::Frame,
            Some("sheet") => SchemaKind::Sheet,
            Some(other) => {
                return Ok(reported(&ErrorList::one(
                    ContractError::new(
                        "INPUT_TYPE",
                        format!("command is \"{other}\", which names no schema reel holds"),
                        "pass \"validate\", \"frame\", \"sheet\" or \"timeline\", or nothing for the timeline schema",
                    )
                    .at(at_server()),
                )));
            }
        };
        Ok(answer(commands::schema_command(kind)))
    }
}

/// The report of `render_contact_sheet`: the CLI's result plus the moment
/// of every tile, and no image data.
#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
pub struct SheetOutput {
    /// Where the PNG went.
    pub path: String,
    /// Width of the sheet in pixels.
    pub width: u32,
    /// Height of the sheet in pixels.
    pub height: u32,
    /// How many frames the grid holds.
    pub tiles: usize,
    /// The moment of every tile, in seconds from the start.
    pub tile_times: Vec<f64>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ValidateTimelineArgs {
    /// Path of the timeline file, relative to the working directory.
    pub timeline: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct RenderFrameArgs {
    /// Path of the timeline file, relative to the working directory.
    pub timeline: String,
    /// Seconds from the start of the video; inside it.
    #[schemars(with = "f64")]
    pub at: LenientNumber,
    /// Fraction of the output size, above 0 and at most 1. Default 1.
    #[serde(default)]
    #[schemars(with = "f64")]
    pub scale: Option<LenientNumber>,
    /// PNG path to write. Default: the session directory in the temp dir.
    #[serde(default)]
    pub out: Option<String>,
    /// Overwrite an existing file. Default false.
    #[serde(default)]
    pub overwrite: Option<bool>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct RenderContactSheetArgs {
    /// Path of the timeline file, relative to the working directory.
    pub timeline: String,
    /// Frames per scene, 1 to 12. Default 3.
    #[serde(default)]
    #[schemars(with = "u64", range(min = 1, max = 12))]
    pub per_scene: Option<LenientNumber>,
    /// Fraction of the output size, above 0 and at most 1. Default 1.
    #[serde(default)]
    #[schemars(with = "f64")]
    pub scale: Option<LenientNumber>,
    /// PNG path to write. Default: the session directory in the temp dir.
    #[serde(default)]
    pub out: Option<String>,
    /// Overwrite an existing file. Default false.
    #[serde(default)]
    pub overwrite: Option<bool>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ReelSchemaArgs {
    /// "validate", "frame", "sheet" or "timeline". Default "timeline".
    #[serde(default)]
    pub command: Option<String>,
}

impl Default for ReelServer {
    fn default() -> Self {
        Self::new()
    }
}

/// One answer to one call: the payload as compact JSON in one text block,
/// or a tool error whose text is `CODE: message — hint` per failure.
fn answer<T>(result: ContractResult<T>) -> CallToolResult
where
    T: serde::Serialize,
{
    match result {
        Ok(value) => match serde_json::to_string(&value) {
            Ok(json) => CallToolResult::success(vec![ContentBlock::text(json)]),
            Err(error) => reported(&ErrorList::one(ContractError::new(
                "TOOL_SERIALIZE",
                format!("the result cannot be converted to JSON: {error}"),
                "this is a bug in the tool; report it to the maintainers",
            ))),
        },
        Err(errors) => reported(&errors),
    }
}

/// The text of a failure: `CODE: message — hint` for every error in the
/// list, one per line, the same contract errors the CLI reports.
fn reported(errors: &ErrorList) -> CallToolResult {
    let errors = if errors.0.is_empty() {
        ErrorList::one(ContractError::generic_failure())
    } else {
        errors.clone()
    };
    let text = errors
        .0
        .iter()
        .map(|error| format!("{}: {} — {}", error.code, error.message, error.hint))
        .collect::<Vec<_>>()
        .join("\n");
    CallToolResult::error(vec![ContentBlock::text(text)])
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for ReelServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("reel", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "reel renders video from a declarative timeline file: validate the file, look at one frame at a small scale, or render one labelled contact sheet. Every failure carries a code and a fix hint.",
            )
    }
}
