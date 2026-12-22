//! Turns byte offsets and TOML errors into errors an agent can act on.
//!
//! Behind the `toml` feature: the two cores of the repository (`reel-core`,
//! `artboard-core`) share this machinery for their file formats instead of
//! carrying copies, and a tool with no TOML file pays nothing for it.

use std::ops::Range;

use serde::de::DeserializeOwned;

use crate::error::{ContractError, ErrorList, Location};

/// The 1-based line and column of a byte offset, counting characters.
pub fn line_column(text: &str, offset: usize) -> (u32, u32) {
    let Some(before) = text.get(..offset) else {
        return line_column(text, text.len());
    };
    let line = before.matches('\n').count() as u32 + 1;
    let column = before
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count() as u32
        + 1;
    (line, column)
}

/// One located error. The file name is not known here; the adapter sets it
/// with [`in_file`].
pub fn at(
    text: &str,
    span: Option<Range<usize>>,
    code: &str,
    message: impl Into<String>,
    hint: impl Into<String>,
) -> ContractError {
    let (line, column) = span.map_or((1, 1), |span| line_column(text, span.start));
    ContractError::new(code, message, hint).at(Location {
        file: String::new(),
        line,
        column,
    })
}

/// Sets the file name on every error.
pub fn in_file(errors: ErrorList, file: &str) -> ErrorList {
    let mut errors = errors;
    for error in &mut errors.0 {
        if error.location.as_ref().is_some_and(|l| l.file.is_empty()) {
            error.location.as_mut().expect("checked above").file = file.to_string();
        }
    }
    errors
}

/// Reads a file's text into `T`. A syntax error is `INPUT_TOML`; a key no
/// table defines is `INPUT_UNKNOWN_KEY`; any other value of the wrong shape
/// is `INPUT_TYPE`.
pub fn parse<T: DeserializeOwned>(text: &str) -> Result<T, ErrorList> {
    // The toml error type does not say whether the document was broken or the
    // value had the wrong shape, so parse the document alone first: a text
    // that is not TOML at all is a syntax problem, everything else that
    // fails is a shape problem.
    let (code, hint, error) = match toml::from_str::<toml::Value>(text) {
        Err(error) => (
            "INPUT_TOML",
            "fix the TOML syntax at this position".to_owned(),
            error,
        ),
        Ok(_) => match toml::from_str::<T>(text) {
            Ok(value) => return Ok(value),
            Err(error) => {
                let (code, hint) = classify_shape(error.message());
                (code, hint, error)
            }
        },
    };
    let message = error.message().to_string();
    Err(ErrorList::one(at(text, error.span(), code, message, hint)))
}

/// Classifies a shape error by the parser's message: an unknown field is
/// `INPUT_UNKNOWN_KEY`, everything else stays `INPUT_TYPE`.
fn classify_shape(message: &str) -> (&'static str, String) {
    const TYPE_HINT: &str =
        "check the form of this value; the message says what was found and what was expected";
    let Some(rest) = message.strip_prefix("unknown field `") else {
        return ("INPUT_TYPE", TYPE_HINT.to_owned());
    };
    let Some(key_end) = rest.find('`') else {
        return ("INPUT_TYPE", TYPE_HINT.to_owned());
    };
    let key = &rest[..key_end];
    // The parser lists the allowed fields in backticks after `expected`;
    // every other backtick-quoted piece of the rest is one of them.
    let allowed: Vec<&str> = rest[key_end + 1..]
        .split('`')
        .enumerate()
        .filter(|(index, _)| index % 2 == 1)
        .map(|(_, part)| part)
        .collect();
    // When exactly one allowed key differs from the written one by a small
    // edit, it is almost surely the intended spelling.
    let close: Vec<&str> = allowed
        .iter()
        .filter(|name| one_edit_away(key, name))
        .copied()
        .collect();
    if let [one] = close.as_slice() {
        return (
            "INPUT_UNKNOWN_KEY",
            format!("`{key}` is not defined here; did you mean `{one}`?"),
        );
    }
    let list = allowed
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    (
        "INPUT_UNKNOWN_KEY",
        format!("`{key}` is not defined here; allowed keys: {list}"),
    )
}

/// True when `a` differs from `b` by one insertion, deletion, substitution
/// or adjacent transposition.
fn one_edit_away(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    match a.len().abs_diff(b.len()) {
        0 => {
            let differing = a.iter().zip(&b).filter(|(x, y)| x != y).count();
            if differing == 1 {
                return true;
            }
            // One adjacent transposition, as in `raduis` for `radius`.
            if differing == 2 {
                return a.windows(2).enumerate().any(|(index, pair)| {
                    pair[0] == b[index + 1]
                        && pair[1] == b[index]
                        && a[..index] == b[..index]
                        && a[index + 2..] == b[index + 2..]
                });
            }
            false
        }
        1 => one_deletion_away(&a, &b) || one_deletion_away(&b, &a),
        _ => false,
    }
}

/// True when deleting one character of `longer` leaves `shorter`.
fn one_deletion_away(longer: &[char], shorter: &[char]) -> bool {
    for (index, (x, y)) in longer.iter().zip(shorter).enumerate() {
        if x != y {
            return longer[index + 1..] == shorter[index..];
        }
    }
    // The characters of `shorter` are a prefix of `longer`; the difference
    // is the one extra character at the end.
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_zero_is_the_first_character() {
        assert_eq!(line_column("abc", 0), (1, 1));
    }

    #[test]
    fn newlines_advance_the_line() {
        let text = "one\ntwo\nthree";
        assert_eq!(line_column(text, 4), (2, 1));
        assert_eq!(line_column(text, 8), (3, 1));
        assert_eq!(line_column(text, 10), (3, 3));
    }

    #[test]
    fn columns_count_characters_not_bytes() {
        assert_eq!(line_column("éàx", 3), (1, 4));
    }

    #[test]
    fn an_offset_past_the_end_is_the_end() {
        assert_eq!(line_column("ab", 99), (1, 3));
    }

    #[test]
    fn at_builds_a_located_error() {
        let error = at("x\ny", Some(2..3), "INPUT_TEST", "m", "h");
        let location = error.location.unwrap();
        assert_eq!((location.line, location.column), (2, 1));
        assert_eq!(error.hint, "h");
    }

    #[test]
    fn in_file_names_the_file() {
        let errors = in_file(
            ErrorList::one(at("x", None, "INPUT_TEST", "m", "h")),
            "a.toml",
        );
        assert_eq!(errors.0[0].location.as_ref().unwrap().file, "a.toml");
    }

    #[test]
    fn a_syntax_error_is_input_toml_with_a_location() {
        let errors = parse::<toml::Value>("a = \"unterminated\n").unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_TOML");
        assert_eq!(errors.0[0].location.as_ref().unwrap().line, 1);
    }

    #[test]
    fn a_wrong_type_is_input_type_with_a_location() {
        #[derive(serde::Deserialize, Debug)]
        #[expect(dead_code, reason = "the field is read through serde")]
        struct Doc {
            title: String,
        }
        let errors = parse::<Doc>("title = 5\n").unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_TYPE");
        assert_eq!(errors.0[0].location.as_ref().unwrap().column, 9);
    }

    #[test]
    fn an_unknown_field_is_input_unknown_key_with_a_location() {
        #[derive(serde::Deserialize, Debug)]
        #[serde(deny_unknown_fields)]
        #[expect(dead_code, reason = "the fields are read through serde")]
        struct Doc {
            title: String,
            body: String,
        }
        let errors = parse::<Doc>("title = \"a\"\nnope = 1\n").unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNKNOWN_KEY");
        assert_eq!(errors.0[0].location.as_ref().unwrap().line, 2);
    }

    #[test]
    fn a_misspelt_key_gets_a_hint_naming_the_real_key() {
        // The shape of one item table, the way a file of this repository
        // writes it: a misspelling one small edit away from a known key.
        #[derive(serde::Deserialize, Debug)]
        #[serde(deny_unknown_fields)]
        #[expect(dead_code, reason = "the fields are read through serde")]
        struct Rect {
            x: f64,
            y: f64,
            w: f64,
            h: f64,
            radius: f64,
        }
        let text = "x = 0\ny = 0\nw = 10\nh = 10\nraduis = 4\n";
        let errors = parse::<Rect>(text).unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_UNKNOWN_KEY");
        // The naming form, not the allowed-keys list: `radius` is named as
        // the likely spelling, and the list is not quoted.
        assert!(
            errors.0[0].hint.contains("did you mean `radius`"),
            "{}",
            errors.0[0].hint
        );
        assert!(!errors.0[0].hint.contains("allowed keys"));
        assert!(errors.0[0].location.is_some());
    }
}
