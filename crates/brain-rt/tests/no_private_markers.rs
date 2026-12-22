//! The private-marker scan: no file of this crate may carry a reference to
//! its private origin. The crate began as a verbatim snapshot of a runtime
//! written for a private product; publishing it means the product's name,
//! the internal ticket numbers, the private paths, the private repository's
//! directory name, the internal process labels and the internal codename
//! are gone from every published file. This test reads every file under the
//! crate at test time (anything that is valid UTF-8 is text and is scanned;
//! binaries are skipped) and asserts the absence of each marker, so a later
//! commit cannot quietly reintroduce one.
//!
//! This file holds every marker it looks for only as fragments (pieces
//! joined by `concat!`, none of which is the marker), so the scan includes
//! its own file: an assembled marker can then appear nowhere in the crate,
//! here included.
//!
//! Two narrow allowances:
//! - the weight-manifest loader accepts the legacy schema prefix of
//!   existing weight directories, so that one string may appear — but only
//!   on a line that also says `legacy`;
//! - the internal codename and the process-label shapes are matched in
//!   Rust comments AND in Rust string literals (a label that slipped from
//!   a comment into printed output is exactly the leak this scan exists
//!   for), not in identifiers: there the letter sequences occur for
//!   ordinary reasons; in data files (no comments) they are matched
//!   anywhere.

use std::path::{Path, PathBuf};

/// The private product's name, lower-case — assembled from fragments so no
/// assembled form ships from this file.
const PRODUCT: &str = concat!("gr", "owo");

/// The legacy manifest schema prefix the loader still accepts. The only
/// occurrences the scan forgives are lines that mention `legacy` beside it.
const LEGACY_PREFIX: &str = concat!("gr", "owo", "/brain/");

/// The private repository's directory name, in fragments for the same
/// reason.
const REPO_DIR: &str = concat!("fm-", "core");

/// The private home directory under `~`: a tilde, a dot or a capital, then
/// the product's name.
const HOME_LOWER: &str = concat!("~/.", "gr", "owo");
const HOME_UPPER: &str = concat!("~/Gr", "owo");

/// The private ticket prefix in its three case spellings; a ticket is the
/// prefix followed by digits.
const TICKET_PREFIXES: [&str; 3] = [
    concat!("МЕ", "М-"),
    concat!("Ме", "м-"),
    concat!("ме", "м-"),
];

struct Hit {
    file: String,
    line: usize,
    category: &'static str,
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// Byte offsets of one construct: (start, end).
type Spans = Vec<(usize, usize)>;

/// Byte offsets where Rust comments start and end (line `// …` and block
/// `/* … */`), and where string literals start and end (`"…"`, raw
/// strings), skipping char literals so a quote inside a literal is not
/// mistaken for a comment and a quote inside a comment is not mistaken
/// for a literal.
fn spans(src: &str) -> (Spans, Spans) {
    let b = src.as_bytes();
    let n = b.len();
    let mut comments = Vec::new();
    let mut strings = Vec::new();
    let ident_tail = |i: usize| i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
    let mut i = 0usize;
    while i < n {
        match b[i] {
            b'/' if i + 1 < n && b[i + 1] == b'/' => {
                let end = src[i..].find('\n').map_or(n, |p| i + p);
                comments.push((i, end));
                i = end;
            }
            b'/' if i + 1 < n && b[i + 1] == b'*' => {
                let end = src[i + 2..].find("*/").map_or(n, |p| i + 2 + p + 2);
                comments.push((i, end));
                i = end;
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < n {
                    if b[i] == b'\\' {
                        i += 2;
                    } else if b[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                strings.push((start, i));
            }
            b'\'' if i + 2 < n && (b[i + 1] == b'\\' || b[i + 2] == b'\'') => {
                // char literal, not a lifetime
                i += 1;
                while i < n {
                    if b[i] == b'\\' {
                        i += 2;
                    } else if b[i] == b'\'' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
            }
            b'r' if !ident_tail(i) && i + 1 < n && (b[i + 1] == b'"' || b[i + 1] == b'#') => {
                let start = i;
                let mut j = i + 1;
                let mut hashes = 0usize;
                while j < n && b[j] == b'#' {
                    hashes += 1;
                    j += 1;
                }
                if j < n && b[j] == b'"' {
                    let close = format!("\"{}", "#".repeat(hashes));
                    i = src[j + 1..]
                        .find(&close)
                        .map_or(n, |p| j + 1 + p + close.len());
                    strings.push((start, i));
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    (comments, strings)
}

/// 1-based line number of a byte offset.
fn line_of(line_starts: &[usize], pos: usize) -> usize {
    match line_starts.binary_search(&pos) {
        Ok(i) => i + 1,
        Err(i) => i,
    }
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut out = vec![0usize];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            out.push(i + 1);
        }
    }
    out
}

#[test]
fn no_private_markers_anywhere_in_the_crate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect(root, &mut files);
    files.sort();
    let mut hits: Vec<Hit> = Vec::new();
    let mut scanned = 0usize;
    let mut skipped_binary = 0usize;

    for f in &files {
        let rel = f
            .strip_prefix(root)
            .unwrap_or(f)
            .to_string_lossy()
            .to_string();
        // a file is text if it is valid UTF-8; binaries are not scanned
        let Ok(bytes) = std::fs::read(f) else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            skipped_binary += 1;
            continue;
        };
        scanned += 1;
        let is_rs = f.extension().and_then(|e| e.to_str()) == Some("rs");
        let starts = line_starts(&text);

        for (idx, line) in text.lines().enumerate() {
            let lower = line.to_lowercase();
            if lower.contains(PRODUCT) {
                // the legacy prefix stays where a line documents the legacy
                // acceptance; every other product mention is a violation
                let legacy_doc = line.contains(LEGACY_PREFIX) && lower.contains("legacy");
                if !legacy_doc {
                    hits.push(Hit {
                        file: rel.clone(),
                        line: idx + 1,
                        category: "the private product's name (any case)",
                    });
                }
            }
            for (category, pat) in [
                (
                    "the private ticket prefix followed by digits",
                    regex_lite::mem_ticket(line),
                ),
                ("a private three-digit review number", regex_lite::rfc(line)),
                (
                    "the private repository's directory name",
                    lower.contains(REPO_DIR),
                ),
                (
                    "a private absolute home path",
                    line.contains(concat!("/Us", "ers/")),
                ),
                (
                    "the private home directory under ~ (lower-case product name)",
                    line.contains(HOME_LOWER),
                ),
                (
                    "the private home directory under ~ (capitalised product name)",
                    line.contains(HOME_UPPER),
                ),
                // data files have no comments: the label shapes are matched
                // anywhere in them, the dash-and-UP shape, both FA shapes
                // and the environment-variable names of the family
                (
                    "internal process label (…-UPn / FAn / FA-word / FA-env)",
                    !is_rs
                        && (regex_lite::wave_label(line)
                            || regex_lite::fa_digit(line)
                            || regex_lite::fa_word(line)
                            || regex_lite::fa_env(line)),
                ),
            ] {
                if pat {
                    hits.push(Hit {
                        file: rel.clone(),
                        line: idx + 1,
                        category,
                    });
                }
            }
        }

        // Comment and string checks in Rust files: the internal codename
        // (whole word, two case spellings) and the process-label shapes in
        // comments AND in string literals — a label that slipped from a
        // comment into printed output is exactly the leak this scan exists
        // for. Elsewhere the letter sequences occur for ordinary reasons
        // (identifiers); in data files the line loop above already covers
        // the label shapes, and the codename is matched below.
        let (comments, string_lits) = if is_rs {
            spans(&text)
        } else {
            (vec![(0, text.len())], Vec::new())
        };
        let mut seen: Vec<usize> = Vec::new();
        // comments (data files: the whole text) +, for .rs files, the
        // string literals — the label shapes are scanned in both
        let ranges: Vec<(usize, usize)> = comments
            .iter()
            .cloned()
            .chain(string_lits.iter().cloned())
            .collect();
        for (s, e) in &ranges {
            let span = &text[*s..*e];
            for p in regex_lite::whole_word_codename(span) {
                let line = line_of(&starts, s + p);
                if !seen.contains(&line) {
                    seen.push(line);
                    hits.push(Hit {
                        file: rel.clone(),
                        line,
                        category: "the internal codename as a whole word",
                    });
                }
            }
            if is_rs {
                for (p, category) in regex_lite::label_sites(span) {
                    let line = line_of(&starts, s + p);
                    if !seen.contains(&(line * 1000)) {
                        seen.push(line * 1000);
                        hits.push(Hit {
                            file: rel.clone(),
                            line,
                            category,
                        });
                    }
                }
            }
        }
    }

    assert!(
        hits.is_empty(),
        "private markers found in {scanned} scanned files \
         ({skipped_binary} binaries skipped, {} hits):\n{}",
        hits.len(),
        hits.iter()
            .map(|h| format!("  {}:{}  {}", h.file, h.line, h.category))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// Tiny literal-pattern helpers: the scan needs a handful of fixed
/// patterns and must not add a regex dependency to do it.
mod regex_lite {
    use super::TICKET_PREFIXES;

    /// The private ticket prefix (any case — a ticket is private whatever
    /// case it was typed in) immediately followed by digits.
    pub fn mem_ticket(s: &str) -> bool {
        TICKET_PREFIXES.iter().any(|p| find_digits_after(s, p))
    }

    /// A private three-digit review number (the public standards body's
    /// abbreviation, a dash, exactly three digits, any case; the public
    /// four-digit citations do not match).
    pub fn rfc(s: &str) -> bool {
        rfc_at(&s.to_lowercase())
    }

    fn rfc_at(lower: &str) -> bool {
        for (i, _) in lower.match_indices(concat!("rf", "c-")) {
            let tail = &lower[i + 4..];
            let digits = tail.chars().take_while(char::is_ascii_digit).count();
            if digits == 3 && !tail[3..].chars().next().is_some_and(|c| c.is_ascii_digit()) {
                return true;
            }
        }
        false
    }

    /// Byte positions of whole-word occurrences of the internal codename
    /// (two case spellings; the letter sequence inside longer words does
    /// not match).
    pub fn whole_word_codename(s: &str) -> Vec<usize> {
        let mut out = Vec::new();
        for needle in [concat!("PW", "A"), concat!("pw", "a")] {
            let b = s.as_bytes();
            for (i, _) in s.match_indices(needle) {
                let before_ok = i == 0 || !is_word_byte(b[i - 1]);
                let after = i + 3;
                let after_ok = after >= b.len() || !is_word_byte(b[after]);
                if before_ok && after_ok {
                    out.push(i);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Internal process labels: an optional section sign, two to five
    /// upper-case Latin or Cyrillic letters, a dash, the letters `UP`, one
    /// digit, word-bounded.
    pub fn wave_label(s: &str) -> bool {
        label_sites(s).iter().any(|(_, c)| *c == WAVE_LABEL)
    }

    /// The upper-case letters `FA` followed by one digit, word-bounded.
    pub fn fa_digit(s: &str) -> bool {
        label_sites(s).iter().any(|(_, c)| *c == FA_DIGIT)
    }

    /// The upper-case letters `FA`, a dash, one or more upper-case Latin
    /// letters, word-bounded.
    pub fn fa_word(s: &str) -> bool {
        label_sites(s).iter().any(|(_, c)| *c == FA_WORD)
    }

    /// The environment-variable names of the label family: the `FA`
    /// letters, then an underscore or a digit and more name characters.
    pub fn fa_env(s: &str) -> bool {
        label_sites(s).iter().any(|(_, c)| *c == FA_ENV)
    }

    pub const WAVE_LABEL: &str = "internal process label (…-UPn)";
    pub const FA_DIGIT: &str = "internal process label (FAn)";
    pub const FA_WORD: &str = "internal process label (FA-…)";
    pub const FA_ENV: &str = "environment variable of the label family (FA…)";

    /// Byte positions and categories of every label-shape occurrence:
    /// the dash-and-`UP` shape, the `FA`-plus-digit shape, the `FA`-dash-
    /// upper-case-letters shape, and the environment-variable names of the
    /// same family (the `FA` letters, then an underscore or a digit and
    /// more name characters).
    pub fn label_sites(s: &str) -> Vec<(usize, &'static str)> {
        let chars: Vec<(usize, char)> = s.char_indices().collect();
        let n = chars.len();
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let mut out = Vec::new();
        // …-UPn: a dash, the letters UP, one digit; 2..=5 upper-case
        // letters before the dash (word-bounded), word boundary after the
        // digit
        for k in 0..n {
            if chars[k].1 != '-' || k + 3 >= n {
                continue;
            }
            if chars[k + 1].1 != 'U' || chars[k + 2].1 != 'P' {
                continue;
            }
            if !chars[k + 3].1.is_ascii_digit() {
                continue;
            }
            if k + 4 < n && is_word(chars[k + 4].1) {
                continue;
            }
            let mut j = k;
            while j > 0 && chars[j - 1].1.is_uppercase() {
                j -= 1;
            }
            let letters = k - j;
            if !(2..=5).contains(&letters) {
                continue;
            }
            if j > 0 && is_word(chars[j - 1].1) {
                continue;
            }
            out.push((chars[j].0, WAVE_LABEL));
        }
        // FA plus one digit, word-bounded both sides
        for i in 0..n {
            if chars[i].1 != 'F' || i + 2 >= n {
                continue;
            }
            if chars[i + 1].1 != 'A' || !chars[i + 2].1.is_ascii_digit() {
                continue;
            }
            if i + 3 < n && is_word(chars[i + 3].1) {
                continue;
            }
            if i > 0 && is_word(chars[i - 1].1) {
                continue;
            }
            out.push((chars[i].0, FA_DIGIT));
        }
        // FA, a dash, one or more upper-case Latin letters, word-bounded
        // both ends
        for i in 0..n {
            if chars[i].1 != 'F' || i + 2 >= n {
                continue;
            }
            if chars[i + 1].1 != 'A' || chars[i + 2].1 != '-' {
                continue;
            }
            let mut j = i + 3;
            while j < n && chars[j].1.is_ascii_uppercase() {
                j += 1;
            }
            if j == i + 3 {
                continue;
            }
            if j < n && is_word(chars[j].1) {
                continue;
            }
            if i > 0 && is_word(chars[i - 1].1) {
                continue;
            }
            out.push((chars[i].0, FA_WORD));
        }
        // environment-variable names of the family: the FA letters, then
        // an underscore or a digit and more name characters, word-bounded,
        // with an upper-case letter in the tail
        for i in 0..n {
            if chars[i].1 != 'F' || i + 2 >= n {
                continue;
            }
            if chars[i + 1].1 != 'A' {
                continue;
            }
            let sep = chars[i + 2].1;
            if sep != '_' && !sep.is_ascii_digit() {
                continue;
            }
            let mut j = i + 3;
            let mut upper = false;
            while j < n && is_word(chars[j].1) {
                if chars[j].1.is_ascii_uppercase() {
                    upper = true;
                }
                j += 1;
            }
            if j == i + 3 || !upper {
                continue;
            }
            if i > 0 && is_word(chars[i - 1].1) {
                continue;
            }
            out.push((chars[i].0, FA_ENV));
        }
        out.sort_by_key(|(p, _)| *p);
        out
    }

    fn is_word_byte(b: u8) -> bool {
        b.is_ascii_alphanumeric() || b == b'_'
    }

    fn find_digits_after(s: &str, prefix: &str) -> bool {
        for (i, _) in s.match_indices(prefix) {
            let tail = &s[i + prefix.len()..];
            if tail.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                return true;
            }
        }
        false
    }
}
