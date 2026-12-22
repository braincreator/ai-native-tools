//! The MCP server of `artboard`: five tools over stdio, each a thin adapter
//! over the functions the CLI runs (`commands`), so a harness that speaks
//! MCP reaches artboard without a shell. The outputs are the JSON the CLI
//! puts in its envelope's `result`, compact; the failures are tool errors
//! whose text is `CODE: message — hint`, the same `ContractError` the CLI
//! would report (design section 8). Files written land in a session
//! directory of the system temporary directory unless the caller names
//! `out`, and an existing file is never overwritten unless `overwrite` is
//! true. A lint with error findings is the answer, not a tool error: the
//! findings travel in the report, exactly as they travel in the CLI's
//! envelope's `result`; only a file the pipeline refuses is an error.

use agent_contract::Location;
use agent_contract::error::{ContractError, ContractResult, ErrorList};
use rmcp::{
    ErrorData, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};

use crate::commands::{self, InspectArgs, LintArgs, PngArgs, SchemaKind, SvgArgs};

/// A JSON number the tool validates itself: the field never fails to
/// deserialize, so an argument of the wrong kind — `"half"` where a scale
/// fraction is expected — reaches the tool's own rule and comes back as the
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
/// arguments (the binding rules, section 3).
#[derive(Clone)]
pub struct ArtboardServer {
    tool_router: ToolRouter<Self>,
}

impl ArtboardServer {
    pub fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
        }
    }

    /// The output directory of a tool without `out`: the session directory
    /// in the system temporary directory.
    fn session_directory() -> std::path::PathBuf {
        std::env::temp_dir()
            .join("artboard-mcp")
            .join(std::process::id().to_string())
    }

    /// The session directory, created; the one write outside the caller's
    /// own paths the server ever makes.
    fn session_directory_created() -> Result<std::path::PathBuf, ErrorList> {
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
        Ok(directory)
    }

    /// The session directory as a path string.
    fn session_created() -> Result<String, ErrorList> {
        Self::session_directory_created().map(|d| d.to_string_lossy().into_owned())
    }

    /// A named output inside the session directory.
    fn session_output(name: String) -> Result<String, ErrorList> {
        Self::session_directory_created()
            .map(|directory| directory.join(name).to_string_lossy().into_owned())
    }
}

/// The location of an error the server itself raised: not in any design,
/// so the server's own name stands in for the file.
fn at_server() -> Location {
    Location {
        file: "artboard-mcp".to_owned(),
        line: 1,
        column: 1,
    }
}

/// The five tools of design section 8. Each one parses its arguments,
/// hands them to the command the CLI runs, and turns the answer into one
/// compact JSON text block, or a tool error with the code and the hint.
#[tool_router]
impl ArtboardServer {
    #[tool(
        description = "Check a design file without exporting: parse, resolve, validate, layout, then all nine rules in one pass. Returns the versioned report — clean true, or every finding with its rule, severity, message and hint, plus the allow-silenced counts; a broken file returns one error per problem with code, line and a fix hint. Run it before any export.",
        annotations(read_only_hint = true)
    )]
    fn lint_design(
        &self,
        Parameters(args): Parameters<LintDesignArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(answer(commands::lint_command(&LintArgs {
            path: args.file,
            strict: false,
        })))
    }

    #[tool(
        description = "Return the resolved geometry of a design in numbers: per frame, every item's id, type and box (x, y, w, h), and a text's line count. The cheap look at the picture without rendering it. frame narrows the answer to one frame; unknown frame ids are refused with the list of known ones.",
        annotations(read_only_hint = true)
    )]
    fn inspect_geometry(
        &self,
        Parameters(args): Parameters<InspectGeometryArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(answer(commands::inspect_command(&InspectArgs {
            path: args.file,
            frame: args.frame,
        })))
    }

    #[tool(
        description = "Export a design to SVG, the native format. Returns the files with frame, path and byte size each, no SVG data. Without frame it writes one SVG per frame into out (a directory), or into the session directory in the system temporary directory (<temp>/artboard-mcp/<pid>/) when out is absent; with frame, out is the file path. An existing file is never overwritten unless overwrite is true."
    )]
    fn export_svg(
        &self,
        Parameters(args): Parameters<ExportSvgArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        // Without out the export goes under the session directory: the
        // whole directory is the command's `out` when no frame is named
        // (one SVG per frame, named by the frame's id), one file when it is.
        let out = match args.out {
            Some(out) => Some(out),
            None => match &args.frame {
                Some(frame) => match Self::session_output(format!("{frame}.svg")) {
                    Ok(out) => Some(out),
                    Err(errors) => return Ok(reported(&errors)),
                },
                None => match Self::session_created() {
                    Ok(directory) => Some(directory),
                    Err(errors) => return Ok(reported(&errors)),
                },
            },
        };
        Ok(answer(commands::export_svg(&SvgArgs {
            path: args.file,
            frame: args.frame,
            out,
            force: args.overwrite.unwrap_or(false),
        })))
    }

    #[tool(
        description = "Render one frame of a design to a PNG preview and return its path, width and height. The cheap look at the drawn picture: pass a small scale, such as 0.25. Without out the PNG goes under the session directory in the system temporary directory (<temp>/artboard-mcp/<pid>/); an existing file is never overwritten unless overwrite is true. frame names the frame; without it the first frame is drawn."
    )]
    fn render_png(
        &self,
        Parameters(args): Parameters<RenderPngArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        // The number arrives as JSON carries it; a value of the wrong kind
        // is refused by the command's own rule, in the contract's words.
        let scale = args.scale.as_ref().map(|scale| scale.written());
        let out = match args.out {
            Some(out) => Some(out),
            // The frame is named for the file; without one the command
            // draws the first frame, whose id only the design knows.
            None => match Self::session_output(match &args.frame {
                Some(frame) => format!("{frame}.png"),
                None => "artboard.png".to_owned(),
            }) {
                Ok(out) => Some(out),
                Err(errors) => return Ok(reported(&errors)),
            },
        };
        Ok(answer(commands::export_png(&PngArgs {
            path: args.file,
            frame: args.frame,
            scale,
            out,
            force: args.overwrite.unwrap_or(false),
        })))
    }

    #[tool(
        description = "Return the JSON Schema of the design file, or of a tool's result. Load it once, only when input or output fields are unclear. No argument returns the design-file schema; command is \"lint\", \"inspect\", \"svg\" or \"png\" for that tool's result schema.",
        annotations(read_only_hint = true)
    )]
    fn artboard_schema(
        &self,
        Parameters(args): Parameters<ArtboardSchemaArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let kind = match args.command.as_deref() {
            None | Some("file") => SchemaKind::File,
            Some("lint") => SchemaKind::Lint,
            Some("inspect") => SchemaKind::Inspect,
            Some("svg") => SchemaKind::Svg,
            Some("png") => SchemaKind::Png,
            Some(other) => {
                return Ok(reported(&ErrorList::one(
                    ContractError::new(
                        "INPUT_TYPE",
                        format!("command is \"{other}\", which names no schema artboard holds"),
                        "pass \"file\", \"lint\", \"inspect\", \"svg\" or \"png\", or nothing for the design-file schema",
                    )
                    .at(at_server()),
                )));
            }
        };
        Ok(answer(commands::schema_command(kind)))
    }
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct LintDesignArgs {
    /// Path of the design file, relative to the working directory.
    pub file: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct InspectGeometryArgs {
    /// Path of the design file, relative to the working directory.
    pub file: String,
    /// One frame's id. Default: every frame.
    #[serde(default)]
    pub frame: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ExportSvgArgs {
    /// Path of the design file, relative to the working directory.
    pub file: String,
    /// One frame's id: one SVG file. Default: one SVG per frame.
    #[serde(default)]
    pub frame: Option<String>,
    /// File path with frame, directory without. Default: the session directory in the temp dir.
    #[serde(default)]
    pub out: Option<String>,
    /// Overwrite an existing file. Default false.
    #[serde(default)]
    pub overwrite: Option<bool>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct RenderPngArgs {
    /// Path of the design file, relative to the working directory.
    pub file: String,
    /// One frame's id. Default: the first frame.
    #[serde(default)]
    pub frame: Option<String>,
    /// Fraction of the frame size, above 0 and at most 1. Default 1.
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
pub struct ArtboardSchemaArgs {
    /// "file", "lint", "inspect", "svg" or "png". Default "file".
    #[serde(default)]
    pub command: Option<String>,
}

impl Default for ArtboardServer {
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
impl ServerHandler for ArtboardServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("artboard", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "artboard checks a declarative design file and exports it: lint the design, look at its resolved geometry, then export the SVG or a small PNG preview. Every failure carries a code and a fix hint.",
            )
    }
}
