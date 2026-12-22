//! The MCP server of brain-rt (`brain-rt-mcp`, feature `mcp`): five tools
//! over stdio, each a thin adapter over [`crate::commands`] — the same
//! functions the CLI calls, so the two cannot drift.
//!
//! Design section 5 fixes the surface; section 9 the token cost:
//! - `search_graph` is composite: it takes a built graph (`graph`) or a
//!   root directory (`root`), so "build then search" is one call and the
//!   graph never passes through the agent's context unless asked for.
//! - `build_graph` returns the node-link graph only with
//!   `include_graph: true`; by default it returns counts, the milliseconds
//!   and the path of the graph written under the session's temporary
//!   directory (design section 3), so a code-execution agent keeps the
//!   graph on disk and never in its context.
//! - A failing tool returns a tool error (an `is_error` result, the MCP
//!   shape for "the tool ran and the input was wrong") whose text is
//!   `CODE: message — hint` — the same code the CLI would exit with.
//!
//! Deferred tools (design section 9): the SDK has no such mark —
//! `ToolAnnotations` (rmcp `model/tool.rs`) carries only the
//! read_only/destructive/idempotent/open_world hints, and `Tool` has no
//! `defer_loading` field — so nothing is invented here; a harness marks
//! the server's tools deferred on its side.

use std::path::PathBuf;
use std::time::Instant;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::commands::{
    SEARCH_LIMIT_DEFAULT, apply_program_value, build_graph_value, contract_error_text, error_text,
    query_graph, scan_value, schema_value,
};

/// The limit of a graph search without an explicit one.
const SEARCH_LIMIT_DEFAULT_U64: u64 = SEARCH_LIMIT_DEFAULT as u64;

/// The arguments of `apply_edit`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ApplyEditArgs {
    /// The edit program: a JSON array of steps {"op", "args"}; any invalid
    /// step fails the whole call without changing the text.
    pub program: serde_json::Value,
    /// The whole text to edit.
    pub text: String,
}

/// The arguments of `build_graph`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BuildGraphArgs {
    /// The root directory of the code base to walk.
    pub root: String,
    /// Return the whole node-link graph (what the CLI's build prints).
    /// Default false: counts, milliseconds and the path of the graph file
    /// written under the session's temporary directory.
    #[serde(default)]
    pub include_graph: bool,
}

/// The arguments of `search_graph` (composite, design section 9).
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchGraphArgs {
    /// A built node-link graph (what build_graph returns with
    /// include_graph, or the CLI's build prints). Give this or `root`.
    #[serde(default)]
    pub graph: Option<serde_json::Value>,
    /// A directory to build the graph from, in memory: build and search in
    /// one call, the graph never entering the context. Give this or `graph`.
    #[serde(default)]
    pub root: Option<String>,
    /// The query: split on whitespace, a match should carry every term;
    /// when none does, the nodes that carry the most come back, each hit
    /// naming `matched_terms`.
    pub query: String,
    /// Budget of hits (default 10). Deserialized as a plain number and
    /// validated here — a zero, a negative or a non-integer value is
    /// refused in the contract's text (INPUT_TYPE), not with an SDK
    /// deserialization message.
    #[serde(default)]
    pub limit: Option<f64>,
}

/// The arguments of `scan_rules`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScanRulesArgs {
    /// The rules: {"domains": {...}, "packs": [...]}; the `scan` schema
    /// (brain_rt_schema) carries a complete valid example pack.
    pub rules: serde_json::Value,
    /// The payload: {"payloads": {...}, "state": {...}}.
    pub payload: serde_json::Value,
}

/// The arguments of `brain_rt_schema`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BrainRtSchemaArgs {
    /// A command name ("apply", "build", "search", "scan", "embed",
    /// "decide", "serve", "schema"); omitted, the list of commands.
    #[serde(default)]
    pub command: Option<String>,
}

/// One successful tool answer: the same JSON the CLI's `--json` envelope
/// carries in its `result`, as the single text content.
fn answer(value: serde_json::Value) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(value.to_string())])
}

/// One refused tool call built from the crate's error: an `is_error`
/// result whose text is `CODE: message — hint` — the same code the CLI
/// would exit with.
fn refuse(error: crate::error::Error) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(error_text(&error))])
}

/// One refused tool call built from a contract error (the errors the
/// commands build themselves).
fn refuse_contract(error: agent_contract::ContractError) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(contract_error_text(&error))])
}

/// Every error of a command's result, as the tool's refusal: one line per
/// error, `CODE: message — hint` — nothing is cut off (review minor), so
/// an agent fixing its input sees every failure in one pass.
fn all_errors(list: agent_contract::ErrorList) -> CallToolResult {
    if list.0.is_empty() {
        return refuse_contract(agent_contract::ContractError::generic_failure());
    }
    let text = list
        .0
        .iter()
        .map(contract_error_text)
        .collect::<Vec<_>>()
        .join("\n");
    CallToolResult::error(vec![ContentBlock::text(text)])
}

/// The MCP server: stateless but for the session directory the graph files
/// are written under. Every call carries its own arguments; a restart
/// answers the same.
#[derive(Debug, Clone)]
pub struct BrainRtServer {
    tool_router: ToolRouter<Self>,
    session_dir: PathBuf,
}

impl BrainRtServer {
    /// The server with its session directory under the system's temporary
    /// directory (`brain-rt-mcp/<pid>-<nanos>`), as design section 3
    /// prescribes for files a tool writes.
    pub fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Self {
            tool_router: Self::tool_router(),
            session_dir: std::env::temp_dir()
                .join("brain-rt-mcp")
                .join(format!("{}-{nanos}", std::process::id())),
        }
    }

    /// The session directory (the graph files live here).
    pub fn session_dir(&self) -> &std::path::Path {
        &self.session_dir
    }
}

impl Default for BrainRtServer {
    fn default() -> Self {
        Self::new()
    }
}

/// A graph file under the session directory: one write, parents created.
/// A failure is `TOOL_IO`, the class the library reports for a local write
/// that does not read back.
fn write_graph_file(
    path: &std::path::Path,
    graph: &serde_json::Value,
) -> Result<(), crate::error::Error> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| crate::error::Error::io(format!("the session directory: {error}")))?;
    }
    let body = serde_json::to_string(graph).map_err(|error| {
        crate::error::Error::tool(format!("the graph does not serialize: {error}"))
    })?;
    std::fs::write(path, body)
        .map_err(|error| crate::error::Error::io(format!("{}: {error}", path.display())))
}

#[tool_router]
impl BrainRtServer {
    /// Applies an edit program to a text and returns the new text with the
    /// added and removed line counts and the signature. Any invalid step
    /// fails the whole call without changing the text.
    #[tool(
        description = "Applies an edit program (a JSON array of steps {\"op\", \"args\"}) to a text and returns the new text, the added and removed line counts and the signature. Any invalid step fails the whole call without changing the text. The op names and argument shapes are in the apply schema (brain_rt_schema, command \"apply\"); replace_block takes a start and an end line."
    )]
    fn apply_edit(&self, Parameters(args): Parameters<ApplyEditArgs>) -> CallToolResult {
        match apply_program_value(&args.text, &args.program) {
            Ok(out) => answer(serde_json::to_value(out).unwrap_or(serde_json::json!({}))),
            Err(list) => all_errors(list),
        }
    }

    /// Builds the node-link graph of a code base. By default it returns
    /// counts and the path of the graph written under the session's
    /// temporary directory; with include_graph=true the whole graph — the
    /// same JSON the CLI's build prints.
    #[tool(
        description = "Builds the node-link graph of a code base rooted at `root` (the same walk the CLI's build does). Default output: node and link counts, the milliseconds and the path of the graph file written under the session's temporary directory; pass include_graph=true to get the whole node-link graph instead. To search the graph, give search_graph the same `root` — one call, no graph in the context."
    )]
    fn build_graph(&self, Parameters(args): Parameters<BuildGraphArgs>) -> CallToolResult {
        let started = Instant::now();
        let graph = match build_graph_value(&args.root) {
            Ok(graph) => graph,
            Err(list) => return all_errors(list),
        };
        let milliseconds = started.elapsed().as_secs_f64() * 1e3;
        let nodes = graph["nodes"].as_array().map(Vec::len).unwrap_or(0);
        let links = graph["links"].as_array().map(Vec::len).unwrap_or(0);
        if args.include_graph {
            return answer(graph);
        }
        // The graph on disk, under the session directory (design section 3):
        // a code-execution agent reads it with code, not with context. The
        // file is named by the root — the first 8 hex of the SHA-256 of the
        // resolved path — so a second root in one session never silently
        // overwrites the first one's graph (review minor).
        let resolved = std::fs::canonicalize(&args.root)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|_| args.root.clone());
        let digest = crate::sha256_hex(resolved.as_bytes());
        let path = self
            .session_dir
            .join(format!("graph-{}.json", &digest[..8]));
        match write_graph_file(&path, &graph) {
            Ok(()) => answer(serde_json::json!({
                "nodes": nodes,
                "links": links,
                "milliseconds": milliseconds,
                "path": path.to_string_lossy(),
            })),
            Err(error) => refuse(error),
        }
    }

    /// Answers a query over a code-base graph: give a built graph or a root
    /// directory (build and search in one call). The query is split on
    /// whitespace and every term must match; hits are ranked.
    #[tool(
        description = "Answers a query over a code-base graph. Give a built node-link graph (`graph`) or a directory to build one from (`root`): with `root` the graph is built in memory and never passes through the context. The query is split on whitespace and a match should carry every term; when none does, the closest nodes come back (ranked by matched terms, then by score), each hit naming matched_terms — the same JSON the CLI's search returns."
    )]
    fn search_graph(&self, Parameters(args): Parameters<SearchGraphArgs>) -> CallToolResult {
        // `limit` deserializes widely (any JSON number) and is validated
        // here, so an out-of-range value comes back as the contract's text
        // — INPUT_TYPE, the class the design gives a value of the wrong
        // type — and never as the SDK's deserialization message (review
        // minor 5).
        let limit = match args.limit {
            None => SEARCH_LIMIT_DEFAULT_U64 as usize,
            Some(value)
                if value.is_finite()
                    && value.fract() == 0.0
                    && (1.0..=usize::MAX as f64).contains(&value) =>
            {
                value as usize
            }
            Some(value) => {
                return refuse(crate::error::Error::new(
                    "INPUT_TYPE",
                    format!("limit {value} is not a positive whole number"),
                    "give a whole number from 1 up, as the CLI's --limit takes",
                ));
            }
        };
        let graph_text = match (&args.graph, &args.root) {
            (Some(graph), None) => graph.to_string(),
            (None, Some(root)) => match crate::warpbuild::build_graph(std::path::Path::new(root)) {
                Ok((graph, _meta)) => graph,
                Err(error) => return refuse(error),
            },
            (Some(_), Some(_)) => {
                return refuse(crate::error::Error::graph(
                    "give the built graph or the root directory, not both",
                ));
            }
            (None, None) => {
                return refuse(crate::error::Error::graph(
                    "give the built graph (graph) or the root directory of a code base (root)",
                ));
            }
        };
        match query_graph(&graph_text, &args.query, limit) {
            Ok(hits) => answer(serde_json::to_value(hits).unwrap_or(serde_json::json!([]))),
            Err(error) => refuse(error),
        }
    }

    /// Runs the rule engine over a payload and returns the decision, the
    /// labels, the severity and the matches. A pack without a `domains`
    /// object is refused; the `scan` schema carries a complete example.
    #[tool(
        description = "Runs the rule engine: `rules` is a pack ({\"domains\": {\"<domain>\": {\"kind\": …}}, \"packs\": […]}), `payload` the event ({\"payloads\": {…}, \"state\": {…}}); the answer is the decision, labels, severity and matches — the same JSON the CLI's scan returns. A pack that does not compile is refused with INPUT_RULES; brain_rt_schema with command \"scan\" carries a complete valid example pack and payload."
    )]
    fn scan_rules(&self, Parameters(args): Parameters<ScanRulesArgs>) -> CallToolResult {
        match scan_value(&args.rules, &args.payload) {
            Ok(out) => answer(serde_json::to_value(out).unwrap_or(serde_json::json!({}))),
            Err(list) => all_errors(list),
        }
    }

    /// Returns the JSON Schema of one command's input and output, or the
    /// list of commands when `command` is omitted. Load a schema on demand,
    /// not on faith: the scan schema includes a complete valid example.
    #[tool(
        description = "Returns the JSON Schema of one command's input and output — command: \"apply\", \"build\", \"search\", \"scan\", \"embed\", \"decide\", \"serve\" or \"schema\" — or the list of commands when omitted. Load a schema only when the exact field shapes are needed; the scan schema carries a complete valid example pack and payload."
    )]
    fn brain_rt_schema(&self, Parameters(args): Parameters<BrainRtSchemaArgs>) -> CallToolResult {
        answer(schema_value(args.command.as_deref()))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for BrainRtServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(
                Implementation::new("brain-rt-mcp", env!("CARGO_PKG_VERSION"))
                    .with_title("brain-rt")
                    .with_description(
                        "A fast, local runtime for AI agents: text edited by programs, a code-base graph, a rule engine.",
                    ),
            )
            .with_instructions(
                "brain-rt answers fast, local questions about code and text. Each tool returns the same JSON the CLI puts in its --json envelope's result; a failure is an is_error result whose text is CODE: message — hint. Build once per directory with search_graph's `root`; the scan schema carries a valid example pack.",
            )
    }
}
