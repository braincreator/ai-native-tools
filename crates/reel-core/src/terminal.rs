//! Terminal sessions: a recorded session replayed over lines of text —
//! no screen recording and no terminal emulator (design section 13.1).
//!
//! A session comes from one of two sources, and both compile into the same
//! event stream:
//!
//! - an **asciicast v2** file (https://docs.asciinema.org/manual/asciicast/v2/):
//!   newline-delimited JSON, a header line, then `[time, code, data]` events
//!   whose `time` is seconds since the session began. The asciinema recorder
//!   itself is GPL-licensed; only the file format is read here, from its
//!   specification.
//! - a **VHS `.tape`** (https://github.com/charmbracelet/vhs, MIT), executed
//!   against a line-based prompt model: the supported subset of the command
//!   list in https://github.com/charmbracelet/vhs/blob/main/parser/parser.go
//!   (the grammar read and cited on 2026-12-23). A tape that needs a real
//!   shell is refused, naming the command and the line.
//!
//! The model is lines of styled text: printable characters write at the
//! cursor, `\n` commits a line, a lone `\r` returns the cursor to the
//! line's first column (progress lines overwrite), `\b` steps back, tabs
//! advance to the next multiple-of-eight stop, and ANSI escape sequences are
//! consumed — SGR (`…m`) colors and bold are honored, every other sequence
//! (cursor addressing, alternate screen, window titles) is ignored. What a
//! window shows at a moment is [`TerminalSession::screen_at`].

use std::collections::BTreeMap;

use layout_core::Color;
use serde::Deserialize;

/// One problem in a source file: the line inside the source it sits on, the
/// contract code, and the message and hint. The binary fills in the file
/// name when it turns these into located contract errors.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceError {
    pub line: usize,
    pub code: &'static str,
    pub message: String,
    pub hint: String,
}

/// One event of a session's stream: output written to the terminal, the
/// model's own clear (the tape's `Ctrl+L`), or the cursor stepping back
/// (the tape's `Backspace`).
#[derive(Debug, Clone, PartialEq)]
pub enum TermEvent {
    Output(String),
    Clear,
    Backspace(usize),
}

/// One run of characters that share a color and a weight, as the model
/// holds a line.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub text: String,
    /// `None` is the default ink — the window's foreground.
    pub color: Option<Color>,
    pub bold: bool,
}

/// One committed line of the model: its spans in order.
#[derive(Debug, Clone, PartialEq)]
pub struct TermLine {
    pub spans: Vec<Span>,
}

/// What a window shows at a moment: the lines (committed and working), and
/// where the cursor sits — the working line's index, and the column in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub lines: Vec<TermLine>,
    pub cursor_row: usize,
    pub cursor_col: usize,
}

/// A session: the event stream, the title the recording names (the cast
/// header's `title`, else its `command`), and the theme the recording
/// carries (the cast header's, or the tape's `Set Theme`). The window the
/// timeline draws may override every part of the theme.
#[derive(Debug, Clone, PartialEq)]
pub struct TerminalSession {
    pub title: Option<String>,
    /// The 16-color palette the SGR codes 0-15 resolve against, when the
    /// recording names one; `None` is the standard xterm palette.
    pub palette: Option<[Color; 16]>,
    pub background: Option<Color>,
    pub foreground: Option<Color>,
    /// A tape's `Set CursorBlink false`: the cursor never blinks.
    pub cursor_steady: bool,
    pub events: Vec<(f64, TermEvent)>,
}

impl TerminalSession {
    /// The time of the session's last event.
    pub fn duration(&self) -> f64 {
        self.events.last().map_or(0.0, |(t, _)| *t)
    }

    /// What the screen holds at `time`: every event at or before it applied,
    /// in stream order, to the line model.
    pub fn screen_at(&self, time: f64) -> Screen {
        let mut buffer = Buffer::default();
        for (t, event) in &self.events {
            if *t > time {
                break;
            }
            match event {
                TermEvent::Output(text) => buffer.feed(text, &self.palette()),
                TermEvent::Clear => buffer.clear(),
                TermEvent::Backspace(count) => {
                    for _ in 0..*count {
                        buffer.backspace();
                    }
                }
            }
        }
        buffer.screen()
    }

    /// The palette the SGR codes resolve against: the recording's, else the
    /// standard xterm one.
    pub fn palette(&self) -> [Color; 16] {
        self.palette.unwrap_or_else(xterm_palette)
    }
}

/// The standard xterm VGA 16-color palette: the colors the 3-bit SGR codes
/// name when a recording carries no theme.
pub fn xterm_palette() -> [Color; 16] {
    let rgb = |r: u8, g: u8, b: u8| Color::opaque(r, g, b);
    [
        rgb(0, 0, 0),
        rgb(205, 0, 0),
        rgb(0, 205, 0),
        rgb(205, 205, 0),
        rgb(0, 0, 238),
        rgb(205, 0, 205),
        rgb(0, 205, 205),
        rgb(229, 229, 229),
        rgb(127, 127, 127),
        rgb(255, 0, 0),
        rgb(0, 255, 0),
        rgb(255, 255, 0),
        rgb(92, 92, 255),
        rgb(255, 0, 255),
        rgb(0, 255, 255),
        rgb(255, 255, 255),
    ]
}

// ---- the line model ---------------------------------------------------------

/// One cell of the working line: a character and the style it was written
/// with. Committed lines freeze into spans; the working line stays cells so
/// that `\r` overwrite and `\b` rewrite cells in place.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cell {
    ch: char,
    color: Option<Color>,
    bold: bool,
}

/// Merges a run of cells into spans: neighbors that share a style join,
/// and trailing default-styled blanks drop.
fn merge_cells(cells: &[Cell]) -> Vec<Span> {
    let mut cells = cells.to_vec();
    while cells
        .last()
        .is_some_and(|cell| cell.ch == ' ' && cell.color.is_none() && !cell.bold)
    {
        cells.pop();
    }
    let mut spans: Vec<Span> = Vec::new();
    for cell in cells {
        match spans.last_mut() {
            Some(span) if span.color == cell.color && span.bold == cell.bold => {
                span.text.push(cell.ch);
            }
            _ => spans.push(Span {
                text: cell.ch.to_string(),
                color: cell.color,
                bold: cell.bold,
            }),
        }
    }
    spans
}

/// The line model's state: committed lines, the working line's cells, the
/// cursor column in it, and the style the next characters take.
#[derive(Default)]
struct Buffer {
    committed: Vec<TermLine>,
    cells: Vec<Cell>,
    col: usize,
    color: Option<Color>,
    bold: bool,
}

impl Buffer {
    /// Writes one character at the cursor, overwriting what is there.
    fn put(&mut self, ch: char) {
        let cell = Cell {
            ch,
            color: self.color,
            bold: self.bold,
        };
        if self.col < self.cells.len() {
            self.cells[self.col] = cell;
        } else {
            self.cells.push(cell);
        }
        self.col += 1;
    }

    /// Commits the working line.
    fn commit(&mut self) {
        let spans = merge_cells(&self.cells);
        self.committed.push(TermLine { spans });
        self.cells.clear();
        self.col = 0;
    }

    /// `\r`: the cursor returns to the line's first column; the next
    /// characters overwrite.
    fn carriage_return(&mut self) {
        self.col = 0;
    }

    /// `\b`: one column back.
    fn backspace(&mut self) {
        self.col = self.col.saturating_sub(1);
    }

    /// `\t`: to the next multiple-of-eight stop, spacing with blanks.
    fn tab(&mut self) {
        let stop = (self.col / 8 + 1) * 8;
        while self.col < stop {
            self.put(' ');
        }
    }

    /// The model's clear: the tape's `Ctrl+L`. The working line and the
    /// committed lines all go.
    fn clear(&mut self) {
        self.committed.clear();
        self.cells.clear();
        self.col = 0;
    }

    /// Feeds one event's text: characters write, `\n` commits, the escape
    /// sequences are consumed with SGR applied.
    fn feed(&mut self, text: &str, palette: &[Color; 16]) {
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '\n' => self.commit(),
                '\r' => self.carriage_return(),
                '\u{8}' => self.backspace(),
                '\t' => self.tab(),
                '\u{7}' => {}
                '\u{1b}' => feed_escape(&mut chars, palette, &mut self.color, &mut self.bold),
                other => self.put(other),
            }
        }
    }

    /// The screen at the end of the fold: the committed lines plus the
    /// working one, and the cursor's place.
    fn screen(&self) -> Screen {
        let mut lines = self.committed.clone();
        // The working line freezes into spans the same way, so a line's
        // look does not depend on whether it has been committed yet.
        if !self.cells.is_empty() {
            lines.push(TermLine {
                spans: merge_cells(&self.cells),
            });
        }
        Screen {
            lines,
            cursor_row: self.committed.len(),
            cursor_col: self.col,
        }
    }
}

/// Consumes one escape sequence from `chars`, applying SGR when it is one.
/// Every other sequence — cursor addressing, alternate screen, OSC window
/// titles, charset selection — is consumed and ignored: the model is lines,
/// not an emulator.
fn feed_escape(
    chars: &mut std::iter::Peekable<std::str::Chars>,
    palette: &[Color; 16],
    color: &mut Option<Color>,
    bold: &mut bool,
) {
    let Some(next) = chars.next() else { return };
    match next {
        '[' => {
            // CSI: parameter bytes, optional intermediates, one final byte.
            let mut params = String::new();
            let mut final_byte = '\0';
            for ch in chars.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&ch) {
                    final_byte = ch;
                    break;
                }
                params.push(ch);
            }
            if final_byte == 'm' {
                apply_sgr(&params, palette, color, bold);
            }
        }
        ']' => {
            // OSC: terminated by BEL or by ESC \.
            loop {
                match chars.next() {
                    None | Some('\u{7}') => break,
                    Some('\u{1b}') => {
                        let _ = chars.next();
                        break;
                    }
                    _ => {}
                }
            }
        }
        'P' | 'X' | '^' | '_' => {
            // DCS, SOS, PM, APC: terminated by ESC \.
            loop {
                match chars.next() {
                    None => break,
                    Some('\u{1b}') => {
                        let _ = chars.next();
                        break;
                    }
                    _ => {}
                }
            }
        }
        '(' | ')' | '#' | '%' => {
            // Charset and line-size selectors take one more byte.
            let _ = chars.next();
        }
        _ => {}
    }
}

/// Applies one SGR sequence's parameters to the current style. Honored:
/// reset (0), bold on/off (1, 22), default ink (39), the 3-bit and 16-color
/// foregrounds (30-37, 90-97), and the extended foregrounds 38;5;n and
/// 38;2;r;g;b. Backgrounds and attributes the lines cannot carry are
/// ignored.
fn apply_sgr(params: &str, palette: &[Color; 16], color: &mut Option<Color>, bold: &mut bool) {
    let codes: Vec<u16> = params
        .split(';')
        .map(|code| code.parse::<u16>().unwrap_or(0))
        .collect();
    let mut index = 0;
    while index < codes.len() {
        let code = codes[index];
        match code {
            0 => {
                *color = None;
                *bold = false;
            }
            1 => *bold = true,
            22 => *bold = false,
            39 => *color = None,
            30..=37 => *color = Some(palette[(code - 30) as usize]),
            90..=97 => *color = Some(palette[(code - 90 + 8) as usize]),
            38 => {
                // Extended foreground: 38;5;n (indexed) or 38;2;r;g;b. A
                // malformed run is ignored whole, never half-applied.
                match codes.get(index + 1) {
                    Some(5) => match codes.get(index + 2) {
                        Some(n) => {
                            *color = Some(color_256(*n, palette));
                            index += 2;
                        }
                        None => break,
                    },
                    Some(2) => match (
                        codes.get(index + 2),
                        codes.get(index + 3),
                        codes.get(index + 4),
                    ) {
                        (Some(r), Some(g), Some(b)) => {
                            *color = Some(Color::opaque(*r as u8, *g as u8, *b as u8));
                            index += 4;
                        }
                        _ => break,
                    },
                    _ => break,
                }
            }
            _ => {}
        }
        index += 1;
    }
}

/// The 256-color indexed code: 0-15 the standard palette, 16-231 the 6x6x6
/// cube, 232-255 a grayscale ramp from 8 up.
fn color_256(code: u16, palette: &[Color; 16]) -> Color {
    match code {
        0..=15 => palette[code as usize],
        16..=231 => {
            let n = code - 16;
            let levels = [0u8, 95, 135, 175, 215, 255];
            let r = levels[(n / 36) as usize];
            let g = levels[((n % 36) / 6) as usize];
            let b = levels[(n % 6) as usize];
            Color::opaque(r, g, b)
        }
        _ => {
            let gray = 8 + (code.saturating_sub(232)) * 10;
            let gray = gray.min(255);
            Color::opaque(gray as u8, gray as u8, gray as u8)
        }
    }
}

// ---- the asciicast v2 reader ------------------------------------------------

/// One line of a cast: `[time, code, data]`.
#[derive(serde::Deserialize)]
struct CastEventLine(
    #[serde(deserialize_with = "finite_time")] f64,
    String,
    String,
);

fn finite_time<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    let value = f64::deserialize(deserializer)?;
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(serde::de::Error::custom(
            "the event time is not a number of seconds",
        ))
    }
}

/// The header line's fields, by the names the v2 specification spells.
/// The fields the model does not play — the recording's wall-clock start,
/// its stated duration and idle cap, the captured environment — are read
/// and kept so that a header is never rejected for spelling them.
#[derive(serde::Deserialize)]
#[allow(dead_code)]
struct CastHeader {
    version: i64,
    #[serde(default)]
    width: Option<i64>,
    #[serde(default)]
    height: Option<i64>,
    #[serde(default)]
    timestamp: Option<i64>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    idle_time_limit: Option<f64>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    theme: Option<CastTheme>,
}

/// The theme a header may carry: colors in `#rrggbb`, the palette as 8 or
/// 16 colon-separated colors.
#[derive(serde::Deserialize)]
struct CastTheme {
    #[serde(default)]
    fg: Option<String>,
    #[serde(default)]
    bg: Option<String>,
    #[serde(default)]
    palette: Option<String>,
}

/// Reads an asciicast v2 file from its bytes. The header must say
/// `"version": 2` — v3 changes the shape of time itself (relative
/// intervals, a `term` object, no duration), so it is refused with a hint,
/// not misread. The events keep the stream's order.
pub fn parse_cast(bytes: &[u8]) -> Result<TerminalSession, Vec<SourceError>> {
    let text = std::str::from_utf8(bytes).map_err(|_| {
        vec![SourceError {
            line: 1,
            code: "INPUT_TERMINAL_UNREADABLE",
            message: "the cast is not UTF-8 text".to_owned(),
            hint: "an asciicast v2 file is UTF-8 JSON lines; re-record or export it as UTF-8"
                .to_owned(),
        }]
    })?;
    let mut lines = text.lines();
    let Some(header_line) = lines.next() else {
        return Err(vec![SourceError {
            line: 1,
            code: "INPUT_TERMINAL_FORMAT",
            message: "the cast is empty: its first line must be the header".to_owned(),
            hint: "an asciicast v2 file starts with a JSON header: { \"version\": 2, \"width\": …, \"height\": … }".to_owned(),
        }]);
    };
    let header: CastHeader = serde_json::from_str(header_line).map_err(|error| {
        vec![SourceError {
            line: 1,
            code: "INPUT_TERMINAL_FORMAT",
            message: format!("the cast header is not valid JSON: {error}"),
            hint: "the first line of an asciicast v2 file is a JSON object with version = 2, width and height".to_owned(),
        }]
    })?;
    if header.version != 2 {
        return Err(vec![SourceError {
            line: 1,
            code: "INPUT_TERMINAL_FORMAT",
            message: format!(
                "the cast header says \"version\": {}, and reel reads asciicast v2",
                header.version
            ),
            hint: if header.version == 3 {
                "v3 is a different shape of time: its events are relative intervals and its header carries term.cols/rows instead of width/height. Re-record in v2 or convert the file, then point source at the v2 file"
            } else {
                "record with an asciinema that writes v2, or convert the file to v2: the header must say \"version\": 2"
            }
            .to_owned(),
        }]);
    }
    match (header.width, header.height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => {}
        (width, height) => {
            return Err(vec![SourceError {
                line: 1,
                code: "INPUT_TERMINAL_FORMAT",
                message: format!(
                    "the cast header's size {width:?}x{height:?} is not a grid of columns and rows"
                ),
                hint: "width and height are whole numbers of columns and rows, at least 1"
                    .to_owned(),
            }]);
        }
    }

    let mut errors = Vec::new();
    let mut events = Vec::new();
    for (offset, line) in lines.enumerate() {
        let number = offset + 2;
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<CastEventLine>(line) {
            Ok(event) => {
                // "o" output feeds the model; "i" input is ignored (a tty's
                // echo arrives as output); "m" markers and "r" resizes do
                // not change lines; unknown codes are ignored, as the
                // format tells players to do.
                if event.1 == "o" {
                    events.push((event.0, TermEvent::Output(event.2)));
                }
            }
            Err(error) => errors.push(SourceError {
                line: number,
                code: "INPUT_TERMINAL_FORMAT",
                message: format!("the event line is not [time, code, data]: {error}"),
                hint: "every line after the header is a JSON array of a number of seconds, a one-letter code, and the text".to_owned(),
            }),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let theme = header.theme.as_ref();
    let palette = theme
        .and_then(|theme| theme.palette.as_deref())
        .and_then(read_palette);
    Ok(TerminalSession {
        title: header.title.clone().or(header.command.clone()),
        palette,
        background: theme
            .and_then(|theme| theme.bg.as_deref())
            .and_then(Color::hex),
        foreground: theme
            .and_then(|theme| theme.fg.as_deref())
            .and_then(Color::hex),
        cursor_steady: false,
        events,
    })
}

/// A header theme's palette: 8 or 16 colon-separated `#rrggbb` colors. With
/// 8, the bright half derives as each color a quarter of the way to white —
/// the derivation the standard palettes approximate.
fn read_palette(text: &str) -> Option<[Color; 16]> {
    let colors: Vec<Option<Color>> = text.split(':').map(Color::hex).collect();
    let count = colors.len();
    if count != 8 && count != 16 {
        return None;
    }
    let mut named = xterm_palette();
    for (index, color) in colors.into_iter().flatten().enumerate() {
        named[index] = color;
    }
    if count == 8 {
        for index in 0..8 {
            let base = named[index];
            let lift = |channel: u8| -> u8 { channel + (255 - channel) / 4 };
            named[index + 8] = Color::opaque(lift(base.r), lift(base.g), lift(base.b));
        }
    }
    Some(named)
}

// ---- the VHS tape subset ----------------------------------------------------

/// The timing one tape compiles with: VHS's defaults
/// (https://github.com/charmbracelet/vhs/blob/main/vhs.go,
/// `defaultTypingSpeed = 50 * time.Millisecond`), overridden by `Set`.
#[derive(Debug, Clone)]
struct TapeConfig {
    typing_speed: f64,
    cursor_steady: bool,
}

impl Default for TapeConfig {
    fn default() -> Self {
        Self {
            typing_speed: 0.05,
            cursor_steady: false,
        }
    }
}

/// Reads a VHS tape and compiles its supported subset against the prompt
/// model. `prompt` is the prompt string the model writes (the timeline
/// item's `prompt` field; empty hides it). A command the model cannot play
/// — everything that needs a real shell, and every key outside the subset —
/// is refused with `INPUT_TERMINAL_UNSUPPORTED` naming the command and the
/// tape line.
pub fn parse_tape(text: &str, prompt: &str) -> Result<TerminalSession, Vec<SourceError>> {
    let mut config = TapeConfig::default();
    let mut palette: Option<[Color; 16]> = None;
    let mut background: Option<Color> = None;
    let mut foreground: Option<Color> = None;
    let mut events: Vec<(f64, TermEvent)> = Vec::new();
    let mut errors: Vec<SourceError> = Vec::new();

    let mut time = 0.0_f64;
    let mut hidden = false;

    // The prompt opens the session, once, at time zero. An empty prompt is
    // the item's way to hide it.
    if !prompt.is_empty() {
        events.push((0.0, TermEvent::Output(prompt.to_owned())));
    }

    let unsupported = |line: usize, command: &str, why: &str| {
        SourceError {
        line,
        code: "INPUT_TERMINAL_UNSUPPORTED",
        message: format!("the tape's `{command}` needs what the prompt model cannot play: {why}"),
        hint: "reel plays a tape's typing and timing: Type, Enter, Space, Backspace, Sleep, Ctrl+C, Ctrl+L, Hide/Show, and Set FontSize/Width/Height/Theme (JSON)/TypingSpeed/LineHeight/Padding/CursorBlink. Everything that runs a real command — Output, Require, Wait, Source, Screenshot, Copy, Paste, Env, Set Shell — and every other key is refused".to_owned(),
    }
    };

    for (offset, raw_line) in text.lines().enumerate() {
        let number = offset + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let head = line.split_whitespace().next().unwrap_or_default();
        let rest = &line[head.len().min(line.len())..];
        // A per-command timing override rides on the command word
        // (`Type@500ms`, `Sleep@1s`).
        let (command, override_at) = match head.split_once('@') {
            Some((word, at)) => match parse_duration(at) {
                Some(duration) => (word, Some(duration)),
                None => {
                    errors.push(SourceError {
                        line: number,
                        code: "INPUT_TERMINAL_FORMAT",
                        message: format!("the tape's `@{at}` is not a duration"),
                        hint: "a per-command timing is a number with an optional unit: 2, 500ms, 2s, 1m".to_owned(),
                    });
                    continue;
                }
            },
            None => (head, None),
        };
        let speed = override_at.unwrap_or(config.typing_speed);
        // The rest of the line's words, with a peek, so a repeat count can
        // be read without consuming the argument of `Sleep`.
        let mut words = rest.split_whitespace().peekable();
        // How many times the command repeats (`Enter 2`, `Backspace 18`).
        let count = words
            .peek()
            .and_then(|word| word.parse::<usize>().ok())
            .filter(|_| command != "Sleep" && command != "Type" && command != "Set");

        // One visible keystroke: the event lands at the current time, and
        // (unless the tape is hiding) the clock costs one typing speed.
        let key = |events: &mut Vec<(f64, TermEvent)>,
                   time: &mut f64,
                   hidden: bool,
                   speed: f64,
                   event: TermEvent| {
            events.push((*time, event));
            if !hidden {
                *time += speed;
            }
        };

        match command {
            "Set" => {
                let (setting, value) = match rest.trim().split_once(' ') {
                    Some((name, value)) => (name, value.trim()),
                    None => (rest.trim(), ""),
                };
                match setting {
                    "" => errors.push(SourceError {
                        line: number,
                        code: "INPUT_TERMINAL_FORMAT",
                        message: "the tape's `Set` names no setting".to_owned(),
                        hint: "Set <Name> <value>, such as Set FontSize 22".to_owned(),
                    }),
                    setting => match setting {
                        "TypingSpeed" => match parse_duration(value.trim()) {
                            Some(duration) => config.typing_speed = duration,
                            None => errors.push(SourceError {
                                line: number,
                                code: "INPUT_TERMINAL_FORMAT",
                                message: format!("`Set TypingSpeed {value}` is not a duration"),
                                hint: "a duration is a number with an optional unit: 2, 500ms, 2s, 1m".to_owned(),
                            }),
                        },
                        "CursorBlink" => match value.trim() {
                            "false" => config.cursor_steady = true,
                            "true" => config.cursor_steady = false,
                            other => errors.push(SourceError {
                                line: number,
                                code: "INPUT_TERMINAL_FORMAT",
                                message: format!("`Set CursorBlink {other}` is not true or false"),
                                hint: "Set CursorBlink false keeps the cursor always visible".to_owned(),
                            }),
                        },
                        // The window the timeline draws carries its own box
                        // and font; the tape's numbers are read and not
                        // applied, so a tape written for VHS still compiles.
                        "FontSize" | "Width" | "Height" | "LineHeight" | "Padding" => {}
                        "Theme" => match read_theme(value.trim()) {
                            Ok(theme) => {
                                palette = theme.palette.or(palette);
                                background = theme.background.or(background);
                                foreground = theme.foreground.or(foreground);
                            }
                            Err(message) => errors.push(SourceError {
                                line: number,
                                code: "INPUT_TERMINAL_UNSUPPORTED",
                                message: format!(
                                    "the tape's `Set Theme` cannot be played: {message}"
                                ),
                                hint: "reel's model carries no theme table: pass a JSON theme { \"fg\": …, \"bg\": …, \"palette\": \"…:…\" }".to_owned(),
                            }),
                        },
                        _ => errors.push(unsupported(
                            number,
                            &format!("Set {setting}"),
                            "the setting belongs to VHS's recorder, not to the prompt model",
                        )),
                    },
                }
            }
            "Type" => {
                let Some(argument) = quoted(rest) else {
                    errors.push(SourceError {
                        line: number,
                        code: "INPUT_TERMINAL_FORMAT",
                        message: "the tape's `Type` carries no quoted string".to_owned(),
                        hint: "Type \"the characters to type\"; escape a quote with a backtick"
                            .to_owned(),
                    });
                    continue;
                };
                // The characters land one by one at typing speed; `\n` in
                // the string commits lines — the output the tape itself
                // types.
                for ch in argument.replace("\\n", "\n").chars() {
                    key(
                        &mut events,
                        &mut time,
                        hidden,
                        speed,
                        TermEvent::Output(ch.to_string()),
                    );
                }
            }
            "Enter" => {
                for _ in 0..count.unwrap_or(1) {
                    key(
                        &mut events,
                        &mut time,
                        hidden,
                        speed,
                        TermEvent::Output("\n".to_owned()),
                    );
                    if !prompt.is_empty() {
                        key(
                            &mut events,
                            &mut time,
                            hidden,
                            speed,
                            TermEvent::Output(prompt.to_owned()),
                        );
                    }
                }
            }
            "Space" => {
                for _ in 0..count.unwrap_or(1) {
                    key(
                        &mut events,
                        &mut time,
                        hidden,
                        speed,
                        TermEvent::Output(" ".to_owned()),
                    );
                }
            }
            "Backspace" => {
                for _ in 0..count.unwrap_or(1) {
                    key(
                        &mut events,
                        &mut time,
                        hidden,
                        speed,
                        TermEvent::Backspace(1),
                    );
                }
            }
            "Ctrl+C" => {
                // `^C` on the working line, then a new prompt line.
                key(
                    &mut events,
                    &mut time,
                    hidden,
                    speed,
                    TermEvent::Output("^C\n".to_owned()),
                );
                if !prompt.is_empty() {
                    key(
                        &mut events,
                        &mut time,
                        hidden,
                        speed,
                        TermEvent::Output(prompt.to_owned()),
                    );
                }
            }
            "Ctrl+L" => {
                key(&mut events, &mut time, hidden, speed, TermEvent::Clear);
                if !prompt.is_empty() {
                    key(
                        &mut events,
                        &mut time,
                        hidden,
                        speed,
                        TermEvent::Output(prompt.to_owned()),
                    );
                }
            }
            "Sleep" => {
                let Some(argument) = words.next() else {
                    errors.push(SourceError {
                        line: number,
                        code: "INPUT_TERMINAL_FORMAT",
                        message: "the tape's `Sleep` carries no duration".to_owned(),
                        hint: "Sleep 0.5, Sleep 100ms, Sleep 2s, Sleep 1m".to_owned(),
                    });
                    continue;
                };
                match parse_duration(argument) {
                    Some(duration) => {
                        // A sleep while hidden is invisible: nothing is
                        // captured, so the visible clock does not move.
                        if !hidden {
                            time += duration;
                        }
                    }
                    None => errors.push(SourceError {
                        line: number,
                        code: "INPUT_TERMINAL_FORMAT",
                        message: format!("`Sleep {argument}` is not a duration"),
                        hint: "a duration is a number with an optional unit: 2, 500ms, 2s, 1m"
                            .to_owned(),
                    }),
                }
            }
            "Hide" => hidden = true,
            "Show" => hidden = false,
            "Output" | "Require" | "Wait" | "Source" | "Screenshot" | "Copy" | "Paste" | "Env" => {
                errors.push(unsupported(
                    number,
                    command,
                    "it runs against a real shell or recorder",
                ));
            }
            "Delete" | "Insert" | "Tab" | "Escape" | "Home" | "End" | "PageUp" | "PageDown"
            | "ScrollUp" | "ScrollDown" | "Up" | "Down" | "Left" | "Right" | "Alt" | "Shift" => {
                errors.push(unsupported(
                    number,
                    command,
                    "the prompt model is line-based and plays no cursor or modifier keys",
                ));
            }
            "Ctrl" => {
                let target = words.next().unwrap_or("");
                errors.push(unsupported(
                    number,
                    &format!("Ctrl+{target}"),
                    "the model plays only Ctrl+C and Ctrl+L",
                ));
            }
            other => {
                errors.push(unsupported(
                    number,
                    other,
                    "it is not one of the commands the prompt model plays",
                ));
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(TerminalSession {
        title: None,
        palette,
        background,
        foreground,
        cursor_steady: config.cursor_steady,
        events,
    })
}

/// A duration as the tapes write it: a number, an optional unit (`ms`, `s`,
/// `m`); no unit is seconds. Fractional seconds read.
fn parse_duration(text: &str) -> Option<f64> {
    let cut = text
        .find(|ch: char| ch.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(cut);
    let value = number.parse::<f64>().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    Some(match unit {
        "" | "s" => value,
        "ms" => value / 1000.0,
        "m" => value * 60.0,
        _ => return None,
    })
}

/// The quoted string of a `Type` command, from the rest of the line after
/// the command word. A backtick escapes the next character (VHS's rule for
/// quotes), and a literal `\n` becomes a line break — the output the tape
/// itself types.
fn quoted(rest: &str) -> Option<String> {
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut escaped = false;
    for ch in rest.chars() {
        match (escaped, ch) {
            (true, _) => {
                out.push(ch);
                escaped = false;
            }
            (false, '`') => escaped = true,
            (false, '"') => return Some(out),
            (false, _) => out.push(ch),
        }
    }
    None
}

/// The theme a `Set Theme` names: JSON `{ "fg", "bg", "palette" }`, the
/// form VHS itself accepts. A named theme is not playable: reel's model
/// carries no theme table.
fn read_theme(value: &str) -> Result<ThemeColors, String> {
    if !value.starts_with('{') {
        return Err(format!(
            "`Set Theme {value}` names a theme, and the model carries no theme table"
        ));
    }
    #[derive(serde::Deserialize)]
    struct JsonTheme {
        #[serde(default)]
        fg: Option<String>,
        #[serde(default)]
        bg: Option<String>,
        #[serde(default)]
        palette: Option<String>,
    }
    let theme: JsonTheme = serde_json::from_str(value)
        .map_err(|error| format!("the theme is not valid JSON: {error}"))?;
    let palette = theme.palette.as_ref().map(|palette| {
        let mut named = xterm_palette();
        for (index, color) in palette.split(':').enumerate().take(16) {
            if let Some(color) = Color::hex(color) {
                named[index] = color;
            }
        }
        named
    });
    Ok(ThemeColors {
        palette,
        background: theme.bg.as_deref().and_then(Color::hex),
        foreground: theme.fg.as_deref().and_then(Color::hex),
    })
}

/// What a theme carries after reading.
struct ThemeColors {
    palette: Option<[Color; 16]>,
    background: Option<Color>,
    foreground: Option<Color>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One line's text, for the tests that only ask what a screen says.
    fn text_of(screen: &Screen) -> Vec<String> {
        screen
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.text.as_str())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect()
    }

    fn session(events: Vec<(&str, TermEvent)>) -> TerminalSession {
        TerminalSession {
            title: None,
            palette: None,
            background: None,
            foreground: None,
            cursor_steady: false,
            events: events
                .into_iter()
                .map(|(t, event)| (t.parse::<f64>().expect("a test time"), event))
                .collect(),
        }
    }

    // ---- the line model ----

    #[test]
    fn characters_write_and_newlines_commit() {
        let screen =
            session(vec![("0", TermEvent::Output("ls -la\nhello".to_owned()))]).screen_at(1.0);
        assert_eq!(text_of(&screen), ["ls -la", "hello"]);
        assert_eq!((screen.cursor_row, screen.cursor_col), (1, 5));
    }

    #[test]
    fn a_carriage_return_overwrites_from_the_line_start() {
        let screen = session(vec![
            ("0", TermEvent::Output("downloading  0%\r".to_owned())),
            ("1", TermEvent::Output("downloading 64%".to_owned())),
        ])
        .screen_at(2.0);
        assert_eq!(text_of(&screen), ["downloading 64%"]);
    }

    #[test]
    fn backspace_steps_back_and_rewrites() {
        let screen = session(vec![
            ("0", TermEvent::Output("helloo".to_owned())),
            ("1", TermEvent::Backspace(1)),
            ("2", TermEvent::Output("!".to_owned())),
        ])
        .screen_at(3.0);
        assert_eq!(text_of(&screen), ["hello!"]);
    }

    #[test]
    fn a_tab_advances_to_the_next_eight_column_stop() {
        let screen = session(vec![("0", TermEvent::Output("a\tb".to_owned()))]).screen_at(1.0);
        assert_eq!(text_of(&screen), ["a       b"]);
    }

    #[test]
    fn a_clear_empties_the_lines_but_keeps_the_cursor_row() {
        let screen = session(vec![
            ("0", TermEvent::Output("gone\n".to_owned())),
            ("1", TermEvent::Clear),
            ("2", TermEvent::Output("$ ".to_owned())),
        ])
        .screen_at(3.0);
        // Trailing blanks drop; the cursor column carries where the prompt
        // ended.
        assert_eq!(text_of(&screen), ["$"]);
        assert_eq!((screen.cursor_row, screen.cursor_col), (0, 2));
    }

    // ---- ANSI ----

    #[test]
    fn an_sgr_color_colors_the_span_after_it() {
        let green = xterm_palette()[2];
        let screen = session(vec![(
            "0",
            TermEvent::Output("\u{1b}[32mok\u{1b}[0m plain".to_owned()),
        )])
        .screen_at(1.0);
        let spans = &screen.lines[0].spans;
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].text, "ok");
        assert_eq!(spans[0].color, Some(green));
        assert_eq!(spans[1].text, " plain");
        assert_eq!(spans[1].color, None);
    }

    #[test]
    fn bold_and_truecolor_and_256_read() {
        let screen = session(vec![(
            "0",
            TermEvent::Output(
                "\u{1b}[1mbold\u{1b}[22m\u{1b}[38;2;10;20;30mtrue\u{1b}[0m\u{1b}[38;5;196mred"
                    .to_owned(),
            ),
        )])
        .screen_at(1.0);
        let spans = &screen.lines[0].spans;
        assert_eq!(spans[0].text, "bold");
        assert!(spans[0].bold);
        assert_eq!(spans[1].text, "true");
        assert_eq!(spans[1].color, Some(Color::opaque(10, 20, 30)));
        assert_eq!(spans[2].text, "red");
        assert_eq!(spans[2].color, Some(Color::opaque(255, 0, 0)));
    }

    #[test]
    fn other_escape_sequences_are_consumed_ignored() {
        let screen = session(vec![(
            "0",
            TermEvent::Output("\u{1b}]0;title\u{7}\u{1b}[2J\u{1b}[H\u{1b}(Bvisible".to_owned()),
        )])
        .screen_at(1.0);
        assert_eq!(text_of(&screen), ["visible"]);
    }

    #[test]
    fn a_cursor_addressing_sequence_moves_nothing_here() {
        let screen = session(vec![(
            "0",
            TermEvent::Output("\u{1b}[5;10Hwherever".to_owned()),
        )])
        .screen_at(1.0);
        assert_eq!(text_of(&screen), ["wherever"]);
        assert_eq!(screen.cursor_col, 8);
    }

    // ---- the asciicast reader ----

    fn cast(lines: &[&str]) -> Result<TerminalSession, Vec<SourceError>> {
        parse_cast(lines.join("\n").as_bytes())
    }

    #[test]
    fn a_v2_cast_parses_with_its_header() {
        let session = cast(&[
            r#"{"version": 2, "width": 80, "height": 24, "title": "demo", "env": {"SHELL": "/bin/zsh"}}"#,
            "[0.5, \"o\", \"hello\\n\"]",
            "[1.25, \"o\", \"world\"]",
        ])
        .unwrap();
        assert_eq!(session.title.as_deref(), Some("demo"));
        assert_eq!(session.duration(), 1.25);
        assert_eq!(text_of(&session.screen_at(2.0)), ["hello", "world"]);
        // Before the event, nothing: the model has no lines at all.
        assert_eq!(text_of(&session.screen_at(0.4)), Vec::<String>::new());
    }

    #[test]
    fn a_v3_cast_is_refused_with_the_differences_in_the_hint() {
        let errors = cast(&[
            r#"{"version": 3, "term": {"cols": 80, "rows": 24}}"#,
            "[0.5, \"o\", \"hello\"]",
        ])
        .unwrap_err();
        assert_eq!(errors[0].code, "INPUT_TERMINAL_FORMAT");
        assert_eq!(errors[0].line, 1);
        assert!(errors[0].hint.contains("v3"), "{}", errors[0].hint);
        assert!(errors[0].hint.contains("relative intervals"));
    }

    #[test]
    fn a_broken_event_line_reports_its_line() {
        let errors = cast(&[
            r#"{"version": 2, "width": 80, "height": 24}"#,
            "[0.5, \"o\", \"ok\"]",
            "not json",
        ])
        .unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].line, 3);
    }

    #[test]
    fn input_marker_and_resize_events_are_ignored() {
        let session = cast(&[
            r#"{"version": 2, "width": 80, "height": 24}"#,
            "[0.2, \"i\", \"ls\\r\"]",
            "[0.5, \"o\", \"out\\n\"]",
            "[0.7, \"m\", \"chapter\"]",
            "[0.9, \"r\", \"100x50\"]",
            "[1.1, \"q\", \"whatever\"]",
        ])
        .unwrap();
        assert_eq!(text_of(&session.screen_at(2.0)), ["out"]);
    }

    #[test]
    fn a_non_utf8_cast_is_unreadable() {
        let errors = parse_cast(&[0xff, 0xfe]).unwrap_err();
        assert_eq!(errors[0].code, "INPUT_TERMINAL_UNREADABLE");
    }

    #[test]
    fn a_header_theme_carries_its_colors() {
        let session = cast(&[
            r##"{"version": 2, "width": 80, "height": 24, "theme": {"fg": "#eeeeee", "bg": "#101014", "palette": "#000000:#cd0000:#00cd00:#cdcd00:#0000ee:#cd00cd:#00cdcd:#e5e5e5"}}"##,
            "[0.0, \"o\", \"\\u001b[31mred\"]",
        ])
        .unwrap();
        assert_eq!(session.background, Some(Color::opaque(16, 16, 20)));
        // The 8-color palette derives its bright half toward white.
        let palette = session.palette().map(|color| color);
        assert_eq!(palette[1], Color::opaque(205, 0, 0));
        assert!(palette[9].r > palette[1].r, "bright red lifts");
        let spans = &session.screen_at(1.0).lines[0].spans;
        assert_eq!(spans[0].color, Some(palette[1]));
    }

    // ---- the tape interpreter ----

    #[test]
    fn a_tape_types_at_the_default_speed_and_commits_on_enter() {
        let session = parse_tape("Type \"ls\"\nEnter\n", "$ ").unwrap();
        // The prompt opens at 0; each of the two typed keys costs 50 ms.
        assert_eq!(text_of(&session.screen_at(0.024)), ["$ l"]);
        assert_eq!(text_of(&session.screen_at(0.11)), ["$ ls"]);
        assert_eq!(text_of(&session.screen_at(0.16)), ["$ ls", "$"]);
        assert_eq!(text_of(&session.screen_at(0.2)), ["$ ls", "$"]);
        assert!((session.duration() - 0.15).abs() < 1e-9);
    }

    #[test]
    fn set_typing_speed_and_sleep_shape_the_clock() {
        let session = parse_tape(
            "Set TypingSpeed 10ms\nType \"ab\"\nSleep 1s\nType \"c\"\n",
            "$ ",
        )
        .unwrap();
        assert_eq!(text_of(&session.screen_at(0.005)), ["$ a"]);
        assert_eq!(text_of(&session.screen_at(0.019)), ["$ ab"]);
        // The sleep runs after the second key's 10 ms.
        assert_eq!(text_of(&session.screen_at(1.0)), ["$ ab"]);
        assert_eq!(text_of(&session.screen_at(1.02)), ["$ abc"]);
        assert!((session.duration() - 1.02).abs() < 1e-9);
    }

    #[test]
    fn a_per_command_override_speeds_one_type() {
        let session = parse_tape("Type@100ms \"ab\"\nType \"cd\"\n", "$ ").unwrap();
        // a at 0 and b at 100 ms on the override; then c and d at the
        // default 50 ms, from 200 ms on.
        assert_eq!(text_of(&session.screen_at(0.09)), ["$ a"]);
        assert_eq!(text_of(&session.screen_at(0.11)), ["$ ab"]);
        assert_eq!(text_of(&session.screen_at(0.21)), ["$ abc"]);
        assert_eq!(text_of(&session.screen_at(0.26)), ["$ abcd"]);
    }

    #[test]
    fn backspace_counts_and_ctrl_c_and_ctrl_l_behave() {
        let session = parse_tape("Type \"abc\"\nBackspace 2\nCtrl+C\nCtrl+L\n", "$ ").unwrap();
        // After the first backspace the cursor has stepped one back.
        let mid = session.screen_at(0.19);
        assert_eq!(text_of(&mid), ["$ abc"]);
        assert_eq!(mid.cursor_col, 4);
        // `^C` overwrites from the cursor, then a fresh prompt line.
        let after_c = session.screen_at(0.3);
        assert_eq!(text_of(&after_c), ["$ a^C", "$"]);
        // `Ctrl+L` clears and the prompt returns.
        let after_l = session.screen_at(0.45);
        assert_eq!(text_of(&after_l), ["$"]);
        assert!(!session.cursor_steady);
    }

    #[test]
    fn hide_compresses_the_hidden_time_and_show_resumes() {
        let tape = "Type \"a\"\nHide\nType \"b\"\nSleep 5s\nShow\nType \"c\"\n";
        let session = parse_tape(tape, "$ ").unwrap();
        // b appeared with no visible time passing; the sleep cost nothing.
        assert_eq!(text_of(&session.screen_at(0.11)), ["$ abc"]);
        assert!((session.duration() - 0.05).abs() < 1e-9);
    }

    #[test]
    fn embedded_newlines_type_the_output_the_tape_itself_types() {
        let session = parse_tape("Type \"building...\\ndone\"\n", "").unwrap();
        let screen = session.screen_at(1.0);
        assert_eq!(text_of(&screen), ["building...", "done"]);
    }

    #[test]
    fn an_empty_prompt_types_no_prompt() {
        let session = parse_tape("Type \"ls\"\n", "").unwrap();
        assert_eq!(text_of(&session.screen_at(1.0)), ["ls"]);
    }

    #[test]
    fn comments_blank_lines_and_repeat_counts_read() {
        let session = parse_tape("# a demo\n\nEnter 2\n", "$ ").unwrap();
        assert_eq!(text_of(&session.screen_at(1.0)), ["$", "$", "$"]);
    }

    #[test]
    fn a_json_theme_colors_the_session() {
        let session = parse_tape(
            "Set Theme {\"fg\": \"#f0f0f5\", \"bg\": \"#0f1116\"}\nType \"x\"\n",
            "$ ",
        )
        .unwrap();
        assert_eq!(session.background, Some(Color::opaque(15, 17, 22)));
        assert_eq!(session.foreground, Some(Color::opaque(240, 240, 245)));
    }

    #[test]
    fn cursor_blink_false_steadies_the_cursor() {
        let session = parse_tape("Set CursorBlink false\n", "$ ").unwrap();
        assert!(session.cursor_steady);
    }

    #[test]
    fn every_refused_command_names_its_line() {
        let tape = "Require git\nType \"ls\"\nOutput demo.gif\nLeft\nTab\nCtrl+R\nSet Shell /bin/zsh\nSet Theme \"Dracula\"\n";
        let errors = parse_tape(tape, "$ ").unwrap_err();
        let lines: Vec<(usize, String)> = errors
            .iter()
            .map(|error| (error.line, error.code.to_owned()))
            .collect();
        assert_eq!(
            lines,
            [
                (1, "INPUT_TERMINAL_UNSUPPORTED".to_owned()),
                (3, "INPUT_TERMINAL_UNSUPPORTED".to_owned()),
                (4, "INPUT_TERMINAL_UNSUPPORTED".to_owned()),
                (5, "INPUT_TERMINAL_UNSUPPORTED".to_owned()),
                (6, "INPUT_TERMINAL_UNSUPPORTED".to_owned()),
                (7, "INPUT_TERMINAL_UNSUPPORTED".to_owned()),
                (8, "INPUT_TERMINAL_UNSUPPORTED".to_owned()),
            ]
        );
        assert!(
            errors[0].message.contains("Require"),
            "{}",
            errors[0].message
        );
        assert!(
            errors[4].message.contains("Ctrl+R"),
            "{}",
            errors[4].message
        );
    }

    #[test]
    fn an_unknown_word_is_refused_as_unsupported() {
        let errors = parse_tape("Nonsense\n", "$ ").unwrap_err();
        assert_eq!(errors[0].line, 1);
        assert!(errors[0].message.contains("Nonsense"));
    }

    #[test]
    fn a_broken_duration_or_string_is_a_format_error_on_its_line() {
        let errors = parse_tape("Sleep 3x\n", "$ ").unwrap_err();
        assert_eq!(errors[0].code, "INPUT_TERMINAL_FORMAT");
        assert_eq!(errors[0].line, 1);
        let errors = parse_tape("Type noquotes\n", "$ ").unwrap_err();
        assert_eq!(errors[0].line, 1);
        assert_eq!(errors[0].code, "INPUT_TERMINAL_FORMAT");
    }
}
