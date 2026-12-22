//! Fuzzing of the parser and the font loader, promised by the design
//! (docs/superpowers/specs/2026-12-21-reel-design.md, section 7): arbitrary
//! input must come back as an answer — a value or an error — never as a
//! panic. The case counts stay modest so the suite stays fast.

use proptest::prelude::*;

use reel_core::error::parse;
use reel_core::raster::Renderer;
use reel_core::raw::RawTimeline;

/// The design document: its example timeline, its tables and its prose are
/// realistic fragments for the fuzzer to cut into.
const DESIGN: &str = include_str!("../../../docs/superpowers/specs/2026-12-21-reel-design.md");

/// Any text: whole unicode strings, random bytes read as lossy UTF-8, and
/// random slices of the design document.
fn arbitrary_text() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        prop::collection::vec(prop::num::u8::ANY, 0..512)
            .prop_map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
        (0usize..DESIGN.len(), 1usize..256usize).prop_map(|(start, len)| {
            // Cut on character boundaries: a slice between them is none, and
            // the edges walk back to the nearest one.
            let mut start = start;
            let mut end = (start + len).min(DESIGN.len());
            while start > 0 && !DESIGN.is_char_boundary(start) {
                start -= 1;
            }
            while end < DESIGN.len() && !DESIGN.is_char_boundary(end) {
                end += 1;
            }
            DESIGN[start..end].to_owned()
        }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn parsing_any_text_answers_without_panicking(text in arbitrary_text()) {
        let _ = parse::<RawTimeline>(&text);
    }

    #[test]
    fn building_a_renderer_from_any_bytes_answers_ok_or_err(
        bytes in prop::collection::vec(prop::num::u8::ANY, 0..4096),
    ) {
        let answer = Renderer::new(vec![("fuzz".to_owned(), bytes)]);
        prop_assert!(answer.is_ok() || answer.is_err());
    }
}
