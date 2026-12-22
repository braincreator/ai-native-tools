//! `brain-rt`: the agent contract around the library — one command reads
//! its input, calls `brain_rt`, and answers through `agent_contract::cli`:
//! one JSON envelope with `--json`, text for a person otherwise, exit code
//! by error class. Commands whose feature is compiled off still answer
//! (with `ENV_FEATURE`), so a harness can always parse the reply.

use std::ffi::OsString;
use std::io::{self, Read, Write};
#[cfg(feature = "onnx")]
use std::path::Path;
use std::time::Instant;

use agent_contract::cli::{JSON_FLAG, run, wants_json};
use agent_contract::error::{ContractError, ContractResult, ErrorList, Location};
use agent_contract::exit::Exit;

const USAGE: &str = "\
Usage: brain-rt <COMMAND> [FLAGS]

Commands:
  apply <program.json> [--json]
      Apply an edit program to the text read from stdin; the program may
      also come from --program <json>. Prints the new text
  build <root> [--json]
      Build the graph of a code base; prints the node-link JSON
  search <graph.json> <query> [--limit <n>] [--json]
      Answer a query over a built graph (BFS depth 2, default limit 10)
  scan <rules.json> <payload.json> [--json]
      Run the rule engine over a payload
  embed <weights-dir> [--json]
      Embed the non-empty lines of the text read from stdin (feature onnx)
  decide <weights-dir> <features.json> [--json]
      Choose a compute budget from a JSON array of features (feature onnx)
  serve [--host <addr>] [--port <n>]
      Start the localhost HTTP daemon (feature daemon); runs until stopped
  schema [--command <name>] [--json]
      Print the JSON Schema of one command's input and output, or the list
      of commands without --command

Flags:
  --json     Print one JSON envelope on stdout instead of text
  --agent-card  Print the agent card (a SKILL.md: when to use brain-rt
              and its three most common agent mistakes)
  --help     Show this help
  --version  Show the version";

/// `search` without `--limit` (the shared default of the CLI and the MCP
/// server).
const SEARCH_LIMIT_DEFAULT: usize = brain_rt::commands::SEARCH_LIMIT_DEFAULT;
/// The manifest entry `decide` reads its decision model from.
#[cfg(feature = "onnx")]
const DECIDE_MODEL: &str = "router";

/// The agent card (design section 9): the same committed SKILL.md a
/// progressive-disclosure harness loads, printed for an agent in a shell.
/// At most 400 tokens (1,600 characters) — the test pins the limit.
const AGENT_CARD: &str = include_str!("../agent-card.md");

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let started = Instant::now();
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();

    let exit = match args.first().and_then(|a| a.to_str()) {
        Some("apply") => match apply_args(&args[1..]) {
            Some(apply) => run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || apply_command(&apply),
                human_apply,
            ),
            None => rejected(&mut stderr),
        },
        Some("build") => match one_positional(&args[1..]) {
            Some(root) => run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || build_command(&root),
                serde_json::Value::to_string,
            ),
            None => rejected(&mut stderr),
        },
        Some("search") => match search_args(&args[1..]) {
            Some(search) => run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || search_command(&search),
                |hits: &_| human_search(hits, &search.query),
            ),
            None => rejected(&mut stderr),
        },
        Some("scan") => match two_positionals(&args[1..]) {
            Some((rules, payload)) => run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || scan_command(&rules, &payload),
                human_scan,
            ),
            None => rejected(&mut stderr),
        },
        Some("embed") => embed_entry(&args[1..], &args, started, &mut stdout, &mut stderr),
        Some("decide") => decide_entry(&args[1..], &args, started, &mut stdout, &mut stderr),
        Some("serve") => serve_entry(&args[1..], &args, started, &mut stdout, &mut stderr),
        Some("schema") => match schema_args(&args[1..]) {
            Some(command) => run(
                // The schema is data, so the output is always the JSON
                // envelope; `--json` is accepted so the usual flag does not
                // break the command.
                true,
                started,
                &mut stdout,
                &mut stderr,
                || schema_command(command),
                serde_json::Value::to_string,
            ),
            None => rejected(&mut stderr),
        },
        Some("--agent-card") => {
            let _ = write!(stdout, "{AGENT_CARD}");
            Exit::Ok
        }
        Some("--help") | Some("-h") => {
            let _ = writeln!(stdout, "{USAGE}");
            Exit::Ok
        }
        Some("--version") | Some("-V") => {
            let _ = writeln!(stdout, "{}", env!("CARGO_PKG_VERSION"));
            Exit::Ok
        }
        _ => rejected(&mut stderr),
    };

    std::process::exit(exit.code().into());
}

/// Usage on stderr, nothing on stdout, exit 1: the same answer
/// `agent-contract` gives an unknown command or flag.
fn rejected(stderr: &mut dyn Write) -> Exit {
    let _ = writeln!(stderr, "{USAGE}");
    Exit::Input
}

// ── error plumbing ───────────────────────────────────────────────────────────

/// brain_rt's error into the contract's; a graph parse error carries
/// line/column with an empty file (the library never sees the path), so the
/// CLI fills in the file it gave.
fn rt_error(error: brain_rt::error::Error, file: &str) -> ContractError {
    let mut error: ContractError = error.into();
    if let Some(location) = error.location.as_mut()
        && location.file.is_empty()
    {
        location.file = file.to_owned();
    }
    error
}

fn into_list(error: brain_rt::error::Error, file: &str) -> ErrorList {
    ErrorList::one(rt_error(error, file))
}

/// A file that cannot be read: an input-class error with the path attached.
fn cannot_read(
    code: &'static str,
    path: &str,
    error: std::io::Error,
    hint: impl Into<String>,
) -> ErrorList {
    ErrorList::one(
        ContractError::new(code, format!("cannot read {path}: {error}"), hint).at(Location {
            file: path.to_owned(),
            line: 1,
            column: 1,
        }),
    )
}

/// A file that does not parse: serde_json's line and column, the CLI's file
/// name.
fn cannot_parse(
    code: &'static str,
    path: &str,
    what: &str,
    error: serde_json::Error,
    hint: impl Into<String>,
) -> ErrorList {
    ErrorList::one(
        ContractError::new(code, format!("{what}: {error}"), hint).at(Location {
            file: path.to_owned(),
            line: (error.line() as u32).max(1),
            column: (error.column() as u32).max(1),
        }),
    )
}

/// The text from stdin: the whole pipe, UTF-8.
fn read_stdin() -> Result<String, brain_rt::error::Error> {
    let mut text = String::new();
    io::stdin()
        .read_to_string(&mut text)
        .map_err(|error| brain_rt::error::Error::program(format!("stdin: {error}")))?;
    Ok(text)
}

/// A command the binary knows but whose feature is compiled off: one
/// `ENV_FEATURE` error, exit 3, whatever the arguments say.
#[cfg(not(all(feature = "onnx", feature = "daemon")))]
fn feature_off_entry(
    command: &str,
    feature: &str,
    args: &[OsString],
    started: Instant,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Exit {
    let error = ErrorList::one(ContractError::new(
        "ENV_FEATURE",
        format!("command {command} needs the {feature} feature of brain-rt"),
        format!("rebuild brain-rt with --features {feature}"),
    ));
    run(
        wants_json(args),
        started,
        stdout,
        stderr,
        move || Err::<serde_json::Value, _>(error),
        |_: &serde_json::Value| String::new(),
    )
}

// ── argument parsers: by hand, like reel and agent-contract ─────────────────

/// The one positional argument of a command; `--json` belongs to `run`,
/// anything else is a mistake, not an option.
fn one_positional(args: &[OsString]) -> Option<String> {
    let mut positional = None;
    for arg in args {
        match arg.to_str() {
            Some(JSON_FLAG) => {}
            Some(text) if text.starts_with('-') => return None,
            Some(text) if positional.is_none() => positional = Some(text.to_owned()),
            _ => return None,
        }
    }
    positional
}

/// The two positional arguments of a command.
fn two_positionals(args: &[OsString]) -> Option<(String, String)> {
    let mut first = None;
    let mut second = None;
    for arg in args {
        match arg.to_str() {
            Some(JSON_FLAG) => {}
            Some(text) if text.starts_with('-') => return None,
            Some(text) if first.is_none() => first = Some(text.to_owned()),
            Some(text) if second.is_none() => second = Some(text.to_owned()),
            _ => return None,
        }
    }
    Some((first?, second?))
}

/// The parsed arguments of `apply`: the program from a file or from
/// `--program`, exactly once.
enum ProgramSource {
    File(String),
    Inline(String),
}

struct ApplyArgs {
    program: ProgramSource,
}

fn apply_args(args: &[OsString]) -> Option<ApplyArgs> {
    let mut source: Option<ProgramSource> = None;
    let mut index = 0;
    while index < args.len() {
        let text = args[index].to_str()?;
        index += 1;
        match text {
            JSON_FLAG => {}
            "--program" if source.is_none() => {
                let value = args.get(index)?;
                // A value that reads as a flag is a mistake, not an argument.
                if value.to_str().is_some_and(|text| text.starts_with('-')) {
                    return None;
                }
                index += 1;
                source = Some(ProgramSource::Inline(value.to_str()?.to_owned()));
            }
            "--program" => return None, // the program was already given
            text if text.starts_with('-') => return None,
            text if source.is_none() => source = Some(ProgramSource::File(text.to_owned())),
            _ => return None, // a second positional argument
        }
    }
    source.map(|program| ApplyArgs { program })
}

/// The parsed arguments of `search`: a graph file, a query, and `--limit`
/// (a positive number; the default is [`SEARCH_LIMIT_DEFAULT`]).
struct SearchArgs {
    graph: String,
    query: String,
    limit: usize,
}

fn search_args(args: &[OsString]) -> Option<SearchArgs> {
    let mut positionals: Vec<String> = Vec::new();
    let mut limit: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        let text = args[index].to_str()?;
        index += 1;
        match text {
            JSON_FLAG => {}
            "--limit" if limit.is_none() => {
                let value = args.get(index)?;
                if value.to_str().is_some_and(|text| text.starts_with('-')) {
                    return None;
                }
                index += 1;
                limit = Some(value.to_str()?.to_owned());
            }
            "--limit" => return None, // the limit was already given
            text if text.starts_with('-') => return None,
            text if positionals.len() < 2 => positionals.push(text.to_owned()),
            _ => return None, // a third positional argument
        }
    }
    let limit = match limit.as_deref() {
        None => SEARCH_LIMIT_DEFAULT,
        Some(text) => match text.parse::<usize>() {
            Ok(n) if n > 0 => n,
            _ => return None, // a limit that is not a positive number is usage
        },
    };
    let graph = positionals.first()?.clone();
    let query = positionals.get(1)?.clone();
    Some(SearchArgs {
        graph,
        query,
        limit,
    })
}

/// Which schema `schema` prints: none (the command list) or one command's.
/// An unknown command name is a usage error, like an unknown command.
fn schema_args(args: &[OsString]) -> Option<Option<String>> {
    let mut command = None;
    let mut index = 0;
    while index < args.len() {
        let text = args[index].to_str()?;
        index += 1;
        match text {
            JSON_FLAG => {}
            "--command" if command.is_none() => {
                let value = args.get(index)?;
                if value.to_str().is_some_and(|text| text.starts_with('-')) {
                    return None;
                }
                index += 1;
                let name = value.to_str()?;
                if !brain_rt::schema::commands().contains(&name) {
                    return None;
                }
                command = Some(name.to_owned());
            }
            "--command" => return None, // the command was already given
            _ => return None,
        }
    }
    Some(command)
}

// ── commands ─────────────────────────────────────────────────────────────────

/// `brain-rt apply`: the text from stdin, the program from a file or from
/// the command line.
fn apply_command(args: &ApplyArgs) -> ContractResult<brain_rt::apply::ApplyOut> {
    let (program_label, program_text) = match &args.program {
        ProgramSource::File(path) => {
            let text = std::fs::read_to_string(path).map_err(|error| {
                cannot_read(
                    "INPUT_PROGRAM",
                    path,
                    error,
                    "check that the path points at the program file",
                )
            })?;
            (path.clone(), text)
        }
        ProgramSource::Inline(json) => ("--program".to_owned(), json.clone()),
    };
    let program: serde_json::Value = serde_json::from_str(&program_text).map_err(|error| {
        cannot_parse(
            "INPUT_PROGRAM",
            &program_label,
            "program",
            error,
            "fix the program JSON and repeat",
        )
    })?;
    let text = read_stdin().map_err(|error| into_list(error, "stdin"))?;
    brain_rt::commands::apply_program_value(&text, &program)
}

/// The new text for a person: exactly what the program produced (`run` adds
/// the final newline, so one trailing newline is stripped here).
fn human_apply(out: &brain_rt::apply::ApplyOut) -> String {
    out.new_text
        .strip_suffix('\n')
        .unwrap_or(&out.new_text)
        .to_owned()
}

/// `brain-rt build`: the node-link graph of a code base as one JSON value.
fn build_command(root: &str) -> ContractResult<serde_json::Value> {
    brain_rt::commands::build_graph_value(root)
}

/// `brain-rt search`: seeds by substring, BFS over the loaded graph.
fn search_command(args: &SearchArgs) -> ContractResult<Vec<brain_rt::warpsearch::Hit>> {
    let text = std::fs::read_to_string(&args.graph).map_err(|error| {
        cannot_read(
            "INPUT_GRAPH",
            &args.graph,
            error,
            "check that the path points at the graph file",
        )
    })?;
    brain_rt::commands::query_graph(&text, &args.query, args.limit)
        .map_err(|error| into_list(error, &args.graph))
}

/// The hits for a person: one line per hit, score last. An empty answer is
/// not silent (design section 6, defect 2): the query is named, so an agent
/// in a shell sees why nothing came back. A partial match is named too
/// (design section 6, defect 1, as amended): when the query has several
/// terms and no hit carries them all, the first line says how close the
/// best hits got.
fn human_search(hits: &[brain_rt::warpsearch::Hit], query: &str) -> String {
    if hits.is_empty() {
        return format!("no hits for \"{query}\"");
    }
    let n_terms = query.split_whitespace().count() as u32;
    let best_carry = hits
        .iter()
        .map(|hit| hit.matched_terms())
        .max()
        .unwrap_or(0);
    let mut lines = Vec::new();
    if n_terms > 1 && best_carry > 0 && best_carry < n_terms {
        lines.push(format!(
            "no full match for \"{query}\"; closest ({best_carry} of {n_terms} terms):"
        ));
    }
    lines.extend(hits.iter().map(|hit| {
        format!(
            "{}\t{}\thop {}\t{:.4}",
            hit.id,
            hit.source_file(),
            hit.hop(),
            hit.score()
        )
    }));
    lines.join("\n")
}

/// `brain-rt scan`: domains and packs from the rules file, payloads from the
/// payload file.
fn scan_command(rules_path: &str, payload_path: &str) -> ContractResult<brain_rt::core::ScanOut> {
    let rules_text = std::fs::read_to_string(rules_path).map_err(|error| {
        cannot_read(
            "INPUT_RULES",
            rules_path,
            error,
            "check that the path points at the rules file",
        )
    })?;
    let rules: serde_json::Value = serde_json::from_str(&rules_text).map_err(|error| {
        cannot_parse(
            "INPUT_RULES",
            rules_path,
            "rules",
            error,
            "fix the rules JSON and repeat",
        )
    })?;
    let payload_text = std::fs::read_to_string(payload_path).map_err(|error| {
        cannot_read(
            "INPUT_PROGRAM",
            payload_path,
            error,
            "check that the path points at the payload file",
        )
    })?;
    let payload: serde_json::Value = serde_json::from_str(&payload_text).map_err(|error| {
        cannot_parse(
            "INPUT_PROGRAM",
            payload_path,
            "payload",
            error,
            "fix the payload JSON and repeat",
        )
    })?;
    brain_rt::commands::scan_value(&rules, &payload)
}

/// The scan for a person: the decision and what fed it.
fn human_scan(out: &brain_rt::core::ScanOut) -> String {
    format!(
        "decision={} severity={} labels=[{}] matched={}",
        out.decision,
        out.severity,
        out.labels.join(","),
        out.matched.len()
    )
}

/// `brain-rt schema`: one command's input and output, or the command list.
fn schema_command(command: Option<String>) -> ContractResult<serde_json::Value> {
    Ok(brain_rt::commands::schema_value(command.as_deref()))
}

// ── feature-gated commands ───────────────────────────────────────────────────

#[cfg(feature = "onnx")]
fn embed_entry(
    own_args: &[OsString],
    args: &[OsString],
    started: Instant,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Exit {
    match one_positional(own_args) {
        Some(dir) => run(
            wants_json(args),
            started,
            stdout,
            stderr,
            || embed_command(&dir),
            human_embed,
        ),
        None => rejected(stderr),
    }
}

#[cfg(not(feature = "onnx"))]
fn embed_entry(
    _own_args: &[OsString],
    args: &[OsString],
    started: Instant,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Exit {
    feature_off_entry("embed", "onnx", args, started, stdout, stderr)
}

/// `brain-rt embed` (feature onnx): every non-empty line of stdin becomes a
/// vector, in order.
#[cfg(feature = "onnx")]
fn embed_command(dir: &str) -> ContractResult<brain_rt::embed::EmbedOut> {
    use brain_rt::embed::{EmbedOut, TextEmbed};

    let text = read_stdin().map_err(|error| into_list(error, "stdin"))?;
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let embedder = TextEmbed::load(Path::new(dir)).map_err(|error| into_list(error, dir))?;
    // an empty input embeds nothing: the encoder sees no batch at all
    let vectors = if lines.is_empty() {
        Vec::new()
    } else {
        embedder
            .encode(&lines)
            .map_err(|error| into_list(error, dir))?
    };
    Ok(EmbedOut {
        dim: embedder.dim(),
        vectors,
    })
}

#[cfg(feature = "onnx")]
fn human_embed(out: &brain_rt::embed::EmbedOut) -> String {
    format!("dim={} vectors={}", out.dim, out.vectors.len())
}

#[cfg(feature = "onnx")]
fn decide_entry(
    own_args: &[OsString],
    args: &[OsString],
    started: Instant,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Exit {
    match two_positionals(own_args) {
        Some((dir, features)) => run(
            wants_json(args),
            started,
            stdout,
            stderr,
            || decide_command(&dir, &features),
            human_decide,
        ),
        None => rejected(stderr),
    }
}

#[cfg(not(feature = "onnx"))]
fn decide_entry(
    _own_args: &[OsString],
    args: &[OsString],
    started: Instant,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Exit {
    feature_off_entry("decide", "onnx", args, started, stdout, stderr)
}

/// `brain-rt decide` (feature onnx): features from a JSON array, budget from
/// the decision model ([`DECIDE_MODEL`]).
#[cfg(feature = "onnx")]
fn decide_command(
    dir: &str,
    features_path: &str,
) -> ContractResult<brain_rt::inference::DecideOut> {
    use brain_rt::inference::{DecideOut, Decider};
    use brain_rt::latent::WeightStore;

    let text = std::fs::read_to_string(features_path).map_err(|error| {
        cannot_read(
            "INPUT_PROGRAM",
            features_path,
            error,
            "check that the path points at the features file",
        )
    })?;
    let feats: Vec<f32> = serde_json::from_str(&text).map_err(|error| {
        cannot_parse(
            "INPUT_PROGRAM",
            features_path,
            "features",
            error,
            "features is a JSON array of numbers",
        )
    })?;
    let store = WeightStore::load(Path::new(dir)).map_err(|error| into_list(error, dir))?;
    let mut decider =
        Decider::from_manifest(&store, DECIDE_MODEL).map_err(|error| into_list(error, dir))?;
    let (budget, confidence) = decider
        .decide(&feats)
        .map_err(|error| into_list(error, dir))?;
    Ok(DecideOut { budget, confidence })
}

#[cfg(feature = "onnx")]
fn human_decide(out: &brain_rt::inference::DecideOut) -> String {
    format!(
        "budget={} confidence={:.3}",
        out.budget.as_str(),
        out.confidence
    )
}

#[cfg(feature = "daemon")]
fn serve_entry(
    own_args: &[OsString],
    _args: &[OsString],
    _started: Instant,
    _stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Exit {
    // `serve` prints nothing to stdout and does not end, so there is no
    // envelope to stamp and no result to format.
    match serve_args(own_args) {
        Some(serve) => serve_run(&serve, stderr),
        None => {
            let _ = writeln!(stderr, "{USAGE}");
            Exit::Input
        }
    }
}

#[cfg(not(feature = "daemon"))]
fn serve_entry(
    _own_args: &[OsString],
    args: &[OsString],
    started: Instant,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Exit {
    feature_off_entry("serve", "daemon", args, started, stdout, stderr)
}

/// The parsed arguments of `serve`.
#[cfg(feature = "daemon")]
struct ServeArgs {
    host: String,
    port: u16,
}

#[cfg(feature = "daemon")]
fn serve_args(args: &[OsString]) -> Option<ServeArgs> {
    let mut host = None;
    let mut port = None;
    let mut index = 0;
    while index < args.len() {
        let text = args[index].to_str()?;
        index += 1;
        match text {
            JSON_FLAG => {}
            "--host" if host.is_none() => {
                let value = args.get(index)?;
                if value.to_str().is_some_and(|text| text.starts_with('-')) {
                    return None;
                }
                index += 1;
                host = Some(value.to_str()?.to_owned());
            }
            "--host" => return None, // the host was already given
            "--port" if port.is_none() => {
                let value = args.get(index)?;
                if value.to_str().is_some_and(|text| text.starts_with('-')) {
                    return None;
                }
                index += 1;
                port = Some(value.to_str()?.parse::<u16>().ok()?);
            }
            "--port" => return None, // the port was already given
            _ => return None,        // serve takes no positional argument
        }
    }
    Some(ServeArgs {
        host: host.unwrap_or_else(|| "127.0.0.1".to_owned()),
        port: port.unwrap_or(brain_rt::daemon::DEFAULT_PORT),
    })
}

/// `brain-rt serve`: the one command that does not end, so it prints no
/// envelope. Bind failures are `TOOL_IO` (the class the library's `serve`
/// reports); an unparseable host is the caller's mistake.
#[cfg(feature = "daemon")]
fn serve_run(args: &ServeArgs, stderr: &mut dyn Write) -> Exit {
    let addr: std::net::SocketAddr = match format!("{}:{}", args.host, args.port).parse() {
        Ok(addr) => addr,
        Err(error) => {
            let diagnostic = ContractError::new(
                "INPUT_TYPE",
                format!("--host {} is not a bindable address: {error}", args.host),
                "use an IP address, such as 127.0.0.1",
            );
            let _ = writeln!(stderr, "{diagnostic}");
            return Exit::Input;
        }
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            let diagnostic = ContractError::new(
                "TOOL_IO",
                format!("the async runtime cannot start: {error}"),
                "check that the machine can start threads",
            );
            let _ = writeln!(stderr, "{diagnostic}");
            return Exit::Tool;
        }
    };
    let result = runtime.block_on(async move {
        let daemon = brain_rt::daemon::Daemon::new();
        let encoder = daemon.te.is_some();
        eprintln!("brain-rt serve on http://{addr} (encoder: {encoder})");
        brain_rt::daemon::serve(addr, daemon).await
    });
    match result {
        // unreachable: serve runs until the process dies
        Ok(()) => Exit::Ok,
        Err(error) => {
            let error: ContractError = error.into();
            let _ = writeln!(stderr, "{error}");
            error.exit()
        }
    }
}
