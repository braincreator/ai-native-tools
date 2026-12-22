//! `reel`: renders a timeline file to frames and video, for people and for
//! AI agents. This binary is the adapter around `reel-core`, which does no
//! input or output of its own: here the timeline and the fonts are read, the
//! PNG is written, and every problem is reported in the `agent-contract`
//! shape — JSON with `--json`, text otherwise, exit code by error class.
//! The commands themselves live in `commands`, shared with the `reel-mcp`
//! server, so the two cannot drift.

use std::ffi::OsString;
use std::io::{self, Write};
use std::time::Instant;

use agent_contract::cli::{JSON_FLAG, run, wants_json};
use agent_contract::error::ContractResult;
use agent_contract::exit::Exit;
use reel::agent_card::AGENT_CARD;
use reel::commands::{
    self, FrameCommand, RenderCommand, SchemaKind, SheetCommand, parse_at_str, parse_out_str,
    parse_per_scene_str, parse_scale,
};

const USAGE: &str = "\
Usage: reel <COMMAND> [FLAGS]

Commands:
  validate <timeline>
      Parse, substitute and validate the timeline; no rendering
  frame <timeline> --at <seconds> [--out <png>] [--scale <fraction>] [--force]
      Render one frame to a PNG file; the default output is
      reel-frame-<time>s.png in the current directory
  contact-sheet <timeline> [--per-scene <n>] [--out <png>] [--scale <fraction>] [--force]
      Render a grid of frames, n per scene, evenly spaced, each labelled
      with its scene and time; n is from 1 to 12, the default 3, and the
      default output is reel-sheet.png in the current directory
  render <timeline> --out <file.mp4> [--force]
      Render the whole timeline to an H.264 MP4; needs ffmpeg on the PATH.
      The frames go to the encoder in parallel and in order, and every
      scene's segment is cached under its content hash, so an edit to one
      scene re-renders only that scene
  schema [--validate | --frame | --sheet | --render]
      Print the JSON Schema of the timeline, or of the result of
      validate, frame, contact-sheet or render
  --agent-card
      Print the agent card: when to use reel, the commands that cover
      most cases, the mistakes to avoid, and how to get a schema

Flags:
  --json     Print one JSON envelope on stdout instead of text
  --help     Show this help
  --version  Show the version";

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let started = Instant::now();
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();

    let exit = match args.first().and_then(|a| a.to_str()) {
        Some("validate") => match validate_arg(&args[1..]) {
            Some(path) => run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || commands::validate_timeline(&path),
                human_validate,
            ),
            None => rejected(&mut stderr),
        },
        Some("frame") => match frame_args(&args[1..]) {
            Some(frame) => run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || frame_command(&frame),
                |result: &reel_core::FrameResult| result.path.clone(),
            ),
            None => rejected(&mut stderr),
        },
        Some("contact-sheet") => match sheet_args(&args[1..]) {
            Some(sheet) => run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || sheet_command(&sheet),
                |result: &reel_core::ContactSheetResult| result.path.clone(),
            ),
            None => rejected(&mut stderr),
        },
        Some("render") => match render_args(&args[1..]) {
            Some(render) => run(
                wants_json(&args),
                started,
                &mut stdout,
                &mut stderr,
                || render_command(&render),
                |result: &reel_core::RenderResult| {
                    format!(
                        "rendered {} frames of {} s at {} fps to {} ({} scenes cached, {} encoded)",
                        result.frames,
                        result.duration,
                        result.fps,
                        result.path,
                        result.cached,
                        result.encoded
                    )
                },
            ),
            None => rejected(&mut stderr),
        },
        Some("schema") => match schema_kind(&args[1..]) {
            Some(kind) => run(
                // The schema is data, so the output is always the JSON
                // envelope; `--json` is accepted so the usual flag does not
                // break the command.
                true,
                started,
                &mut stdout,
                &mut stderr,
                || commands::schema_command(kind.into()),
                serde_json::Value::to_string,
            ),
            None => rejected(&mut stderr),
        },
        Some("--agent-card") => {
            // The card is printed unchanged, exactly as the file holds it.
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

/// The one positional argument of `validate`: the timeline path. `--json`
/// belongs to `run`; anything else is a mistake, not an option.
fn validate_arg(args: &[OsString]) -> Option<String> {
    let mut path = None;
    for arg in args {
        match arg.to_str() {
            Some(JSON_FLAG) => {}
            Some(text) if text.starts_with('-') => return None,
            Some(text) if path.is_none() => path = Some(text.to_owned()),
            _ => return None,
        }
    }
    path
}

/// The parsed arguments of `frame`. Every flag is at most once; `--at` takes
/// a value, and so do `--out` and `--scale`.
struct FrameArgs {
    path: String,
    at: Option<String>,
    out: Option<String>,
    scale: Option<String>,
    force: bool,
}

fn frame_args(args: &[OsString]) -> Option<FrameArgs> {
    let mut frame = FrameArgs {
        path: String::new(),
        at: None,
        out: None,
        scale: None,
        force: false,
    };
    let mut index = 0;
    while index < args.len() {
        let text = args[index].to_str()?;
        index += 1;
        match text {
            JSON_FLAG => {}
            "--force" if !frame.force => frame.force = true,
            "--at" | "--out" | "--scale" => {
                let value = args.get(index)?;
                // A value that reads as a flag is a mistake, not an argument;
                // otherwise `--out --json` would silently swallow the flag.
                if value.to_str().is_some_and(|text| text.starts_with("--")) {
                    return None;
                }
                let value = value.to_str()?.to_owned();
                index += 1;
                match text {
                    "--at" if frame.at.is_none() => frame.at = Some(value),
                    "--out" if frame.out.is_none() => frame.out = Some(value),
                    "--scale" if frame.scale.is_none() => frame.scale = Some(value),
                    _ => return None, // the flag was already given
                }
            }
            text if text.starts_with('-') => return None,
            text if frame.path.is_empty() => frame.path = text.to_owned(),
            _ => return None, // a second positional argument
        }
    }
    if frame.path.is_empty() {
        None
    } else {
        Some(frame)
    }
}

/// The parsed arguments of `render`. Every flag is at most once; `--out`
/// takes a value, and the command needs one.
struct RenderArgs {
    path: String,
    out: Option<String>,
    force: bool,
}

fn render_args(args: &[OsString]) -> Option<RenderArgs> {
    let mut render = RenderArgs {
        path: String::new(),
        out: None,
        force: false,
    };
    let mut index = 0;
    while index < args.len() {
        let text = args[index].to_str()?;
        index += 1;
        match text {
            JSON_FLAG => {}
            "--force" if !render.force => render.force = true,
            "--out" => {
                let value = args.get(index)?;
                // A value that reads as a flag is a mistake, not an
                // argument; otherwise `--out --json` would silently swallow
                // the flag.
                if value.to_str().is_some_and(|text| text.starts_with("--")) {
                    return None;
                }
                let value = value.to_str()?.to_owned();
                index += 1;
                if render.out.is_none() {
                    render.out = Some(value);
                } else {
                    return None; // the flag was already given
                }
            }
            text if text.starts_with('-') => return None,
            text if render.path.is_empty() => render.path = text.to_owned(),
            _ => return None, // a second positional argument
        }
    }
    if render.path.is_empty() {
        None
    } else {
        Some(render)
    }
}

/// Which schema `reel schema` prints. The flags are mutually exclusive and
/// each is at most once.
enum SchemaFlag {
    Timeline,
    Validate,
    Frame,
    Sheet,
    Render,
}

/// The parsed arguments of `contact-sheet`. Every flag is at most once;
/// `--per-scene`, `--out` and `--scale` take values.
struct SheetArgs {
    path: String,
    per_scene: Option<String>,
    out: Option<String>,
    scale: Option<String>,
    force: bool,
}

fn sheet_args(args: &[OsString]) -> Option<SheetArgs> {
    let mut sheet = SheetArgs {
        path: String::new(),
        per_scene: None,
        out: None,
        scale: None,
        force: false,
    };
    let mut index = 0;
    while index < args.len() {
        let text = args[index].to_str()?;
        index += 1;
        match text {
            JSON_FLAG => {}
            "--force" if !sheet.force => sheet.force = true,
            "--per-scene" | "--out" | "--scale" => {
                let value = args.get(index)?;
                // A value that reads as a flag is a mistake, not an
                // argument; otherwise `--out --json` would silently swallow
                // the flag.
                if value.to_str().is_some_and(|text| text.starts_with("--")) {
                    return None;
                }
                let value = value.to_str()?.to_owned();
                index += 1;
                match text {
                    "--per-scene" if sheet.per_scene.is_none() => sheet.per_scene = Some(value),
                    "--out" if sheet.out.is_none() => sheet.out = Some(value),
                    "--scale" if sheet.scale.is_none() => sheet.scale = Some(value),
                    _ => return None, // the flag was already given
                }
            }
            text if text.starts_with('-') => return None,
            text if sheet.path.is_empty() => sheet.path = text.to_owned(),
            _ => return None, // a second positional argument
        }
    }
    if sheet.path.is_empty() {
        None
    } else {
        Some(sheet)
    }
}

fn schema_kind(args: &[OsString]) -> Option<SchemaFlag> {
    let mut kind = SchemaFlag::Timeline;
    let mut chosen = false;
    for arg in args {
        match arg.to_str() {
            Some(JSON_FLAG) => {}
            Some("--validate") if !chosen => {
                kind = SchemaFlag::Validate;
                chosen = true;
            }
            Some("--frame") if !chosen => {
                kind = SchemaFlag::Frame;
                chosen = true;
            }
            Some("--sheet") if !chosen => {
                kind = SchemaFlag::Sheet;
                chosen = true;
            }
            Some("--render") if !chosen => {
                kind = SchemaFlag::Render;
                chosen = true;
            }
            _ => return None,
        }
    }
    Some(kind)
}

/// `reel frame` from the flags as written: the times and scales arrive as
/// text and are checked here, then the shared command does the work.
fn frame_command(args: &FrameArgs) -> ContractResult<reel_core::FrameResult> {
    let at = parse_at_str(args.at.as_deref(), &args.path)?;
    let scale = parse_scale(args.scale.as_deref(), &args.path)?;
    commands::render_frame(&FrameCommand {
        path: args.path.clone(),
        at,
        scale,
        out: args.out.clone(),
        force: args.force,
    })
}

/// `reel contact-sheet` from the flags as written.
fn sheet_command(args: &SheetArgs) -> ContractResult<reel_core::ContactSheetResult> {
    let per_scene = parse_per_scene_str(args.per_scene.as_deref(), &args.path)?;
    let scale = parse_scale(args.scale.as_deref(), &args.path)?;
    commands::render_contact_sheet(&SheetCommand {
        path: args.path.clone(),
        per_scene,
        scale,
        out: args.out.clone(),
        force: args.force,
    })
}

/// `reel render` from the flags as written: the output path arrives as text
/// and is checked here, then the shared command does the work.
fn render_command(args: &RenderArgs) -> ContractResult<reel_core::RenderResult> {
    let out = parse_out_str(args.out.as_deref(), &args.path)?;
    commands::render_timeline(&RenderCommand {
        path: args.path.clone(),
        out,
        force: args.force,
    })
}

/// The text for a person: one line that says what the timeline holds.
fn human_validate(result: &reel_core::ValidateResult) -> String {
    format!(
        "ok: {} scenes, {}x{} at {} fps, {} s",
        result.scenes.len(),
        result.width,
        result.height,
        result.fps,
        result.duration
    )
}

impl From<SchemaFlag> for SchemaKind {
    fn from(flag: SchemaFlag) -> Self {
        match flag {
            SchemaFlag::Timeline => SchemaKind::Timeline,
            SchemaFlag::Validate => SchemaKind::Validate,
            SchemaFlag::Frame => SchemaKind::Frame,
            SchemaFlag::Sheet => SchemaKind::Sheet,
            SchemaFlag::Render => SchemaKind::Render,
        }
    }
}
