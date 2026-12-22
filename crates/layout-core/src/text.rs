//! Measuring text: the request a measurement asks, the trait that answers
//! it, and the cosmic-text system that answers it by shaping over a closed
//! font database — only the fonts it is given, never the system's. The same
//! layout answers both the measurer and the glyph images a renderer draws
//! with, so the measured size and the drawn size cannot drift.

use std::collections::HashMap;

use cosmic_text::{
    Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, SwashCache, SwashImage, fontdb,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How the lines of a text line up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// The text a measurement asks about: the words, the fonts to shape them
/// with, the size and the wrapping. No position, no paint, no drawing
/// transform — those are the caller's, and none of them changes the size.
#[derive(Debug, Clone, PartialEq)]
pub struct TextSpec {
    /// The words, as written.
    pub text: String,
    /// The font the text names, by its registered name.
    pub font: String,
    /// The fonts tried in order for characters `font` has no glyph for.
    pub fallback: Vec<String>,
    /// The size in pixels.
    pub size: f64,
    /// The distance from one line's top to the next's, in pixels.
    pub line_height: f64,
    /// How the lines line up.
    pub align: Align,
    /// The width the text wraps at, when it wraps.
    pub wrap_width: Option<f64>,
    /// The most lines kept; the rest are cut.
    pub max_lines: Option<u32>,
}

/// One laid-out line of text: its baseline inside the block, its width, its
/// glyphs as shaped, and the words the line carries — what an emitter that
/// writes positioned text runs needs.
#[derive(Debug, Clone)]
pub struct LaidLine {
    /// The baseline's distance from the block's top, in pixels.
    pub line_y: f32,
    /// The line's own width, in pixels.
    pub width: f32,
    /// The glyphs of the line, positioned relative to the block.
    pub glyphs: Vec<cosmic_text::LayoutGlyph>,
    /// The words of the line, in the order the text holds them.
    pub text: String,
}

/// The laid-out size of a set of lines: the widest line and the lines'
/// total height, which is what the anchor shift needs.
pub fn laid_size(lines: &[LaidLine], line_height: f64) -> (f64, f64) {
    let width = lines.iter().map(|line| line.width).fold(0.0_f32, f32::max);
    (f64::from(width), line_height * lines.len() as f64)
}

/// Answers the size question for a text: the laid-out width and height,
/// after `max_lines`, with none of the anchor shift and none of the item's
/// own scale or rotation. The renderer of a tool implements it from the
/// same layout it draws with, so a container lays a text out against the
/// size the text draws.
pub trait TextMeasurer {
    fn measure(&mut self, spec: &TextSpec) -> (f64, f64);
}

/// Shapes text and measures it, over a closed font database: only the fonts
/// it is built from are known, so the same text and the same fonts lay out
/// identically on every run. It never draws; a renderer implements
/// [`TextMeasurer`] from the layout this system answers, and reads the glyph
/// images of those lines through [`TextSystem::glyph_image`], so the shaped
/// glyphs are rasterized once however many frames draw them.
#[derive(Debug)]
pub struct TextSystem {
    font_system: FontSystem,
    cache: SwashCache,
    families: HashMap<String, String>,
    faces: HashMap<String, Vec<fontdb::ID>>,
    /// The greatest face weight of each registered file, by its registered
    /// name: what a checker needs to call a text's font bold.
    weights: HashMap<String, u16>,
}

impl TextSystem {
    /// A system that knows only the given fonts, by name. Every font that
    /// is not a font is reported by its name.
    pub fn new(fonts: Vec<(String, Vec<u8>)>) -> Result<Self, Vec<(String, String)>> {
        let mut db = fontdb::Database::new();
        let mut families = HashMap::new();
        let mut faces: HashMap<String, Vec<fontdb::ID>> = HashMap::new();
        let mut weights: HashMap<String, u16> = HashMap::new();
        let mut failures = Vec::new();
        for (name, bytes) in fonts {
            let ids = db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(bytes)));
            let family = ids.iter().find_map(|id| {
                db.face(*id)
                    .and_then(|face| face.families.first().map(|(n, _)| n.clone()))
            });
            match family {
                Some(family) => {
                    families.insert(name.clone(), family.clone());
                    // Two names can resolve to one family; every face they
                    // bring stays registered under it.
                    faces.entry(family).or_default().extend(ids.iter().copied());
                    // The file's boldest face, under the name it was
                    // registered by: a file collection may hold several
                    // faces, and boldness is the greatest of them.
                    let weight = ids
                        .iter()
                        .filter_map(|id| db.face(*id))
                        .map(|face| face.weight.0)
                        .max();
                    if let Some(weight) = weight {
                        weights.insert(name, weight);
                    }
                }
                None => failures.push((name, "not a font".to_string())),
            }
        }
        if !failures.is_empty() {
            return Err(failures);
        }
        // The only constructor that does not scan the system's fonts.
        let font_system = FontSystem::new_with_locale_and_db("en".to_string(), db);
        Ok(Self {
            font_system,
            cache: SwashCache::new(),
            families,
            faces,
            weights,
        })
    }

    /// The names the files were registered under, in alphabetical order.
    pub fn font_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.families.keys().cloned().collect();
        names.sort();
        names
    }

    /// The family name the file registered under `name` declares — the form
    /// [`TextSystem::covers`] reads. `None` when no file was registered
    /// under that name.
    pub fn family_name(&self, name: &str) -> Option<&str> {
        self.families.get(name).map(|family| family.as_str())
    }

    /// The greatest face weight of the file registered under `name`, on the
    /// CSS scale where 400 is regular and 700 is bold. `None` when no file
    /// was registered under that name.
    pub fn face_weight(&self, name: &str) -> Option<u16> {
        self.weights.get(name).copied()
    }

    /// Lays `spec`'s text out: one [`LaidLine`] per drawn line, with the
    /// glyphs' positions relative to the block's top-left corner. No anchor
    /// shift, none of the item's own `scale` or `rotation` — those are the
    /// draw step's, so the measured size and the drawn size come from this
    /// one computation. `None` when none of the fonts the text names is
    /// registered: nothing can be shaped from the file's fonts.
    pub fn layout(&mut self, spec: &TextSpec) -> Option<Vec<LaidLine>> {
        // The family chain in fallback order: the primary family first, then
        // the names the text lists, each replaced by the family name its
        // font file declares.
        let chain: Vec<String> = self
            .families
            .get(&spec.font)
            .cloned()
            .into_iter()
            .chain(
                spec.fallback
                    .iter()
                    .filter_map(|name| self.families.get(name).cloned()),
            )
            .collect();
        if chain.is_empty() {
            return None;
        }
        let mut attrs = Attrs::new();
        if let Some(primary) = chain.first() {
            attrs = attrs.family(Family::Name(primary));
        }
        let mut buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(spec.size as f32, spec.line_height as f32),
        );
        buffer.set_size(spec.wrap_width.map(|width| width as f32), None);
        let align = match spec.align {
            Align::Left => cosmic_text::Align::Left,
            Align::Center => cosmic_text::Align::Center,
            Align::Right => cosmic_text::Align::Right,
        };
        if spec.fallback.is_empty() {
            buffer.set_text(&spec.text, &attrs, Shaping::Advanced, Some(align));
        } else {
            // Each character goes to the first family in the chain that has
            // a glyph for it; a run of characters sharing one family shapes
            // together as one span.
            let mut spans: Vec<(&str, cosmic_text::Attrs)> = Vec::new();
            let text = spec.text.as_str();
            if let Some(first) = text.chars().next() {
                let mut start = 0;
                let mut current = self.picks(&chain, first);
                for (i, c) in text.char_indices() {
                    let picked = self.picks(&chain, c);
                    if picked != current {
                        spans.push((
                            &text[start..i],
                            cosmic_text::Attrs::new().family(Family::Name(&chain[current])),
                        ));
                        start = i;
                        current = picked;
                    }
                }
                spans.push((
                    &text[start..],
                    cosmic_text::Attrs::new().family(Family::Name(&chain[current])),
                ));
            }
            buffer.set_rich_text(spans, &attrs, Shaping::Advanced, Some(align));
        }
        buffer.shape_until_scroll(&mut self.font_system, true);
        let mut lines: Vec<LaidLine> = buffer
            .layout_runs()
            .map(|run| {
                // The words the line carries: the glyphs' cluster ranges
                // slice the original line, from the first cluster's start
                // to the last one's end, in the order the text holds them.
                let (start, end) = run
                    .glyphs
                    .iter()
                    .fold((usize::MAX, 0), |(start, end), glyph| {
                        (start.min(glyph.start), end.max(glyph.end))
                    });
                let text = if start <= end && end <= run.text.len() {
                    run.text[start..end].to_string()
                } else {
                    String::new()
                };
                LaidLine {
                    line_y: run.line_y,
                    width: run.line_w,
                    glyphs: run.glyphs.to_vec(),
                    text,
                }
            })
            .collect();
        if let Some(max_lines) = spec.max_lines {
            lines.truncate(max_lines as usize);
        }
        Some(lines)
    }

    /// The rasterized image of the glyph with this cache key, from the
    /// cache the layout filled. The draw step of a renderer reads it, so a
    /// glyph is rasterized once however many frames draw it.
    pub fn glyph_image(&mut self, cache_key: CacheKey) -> Option<&SwashImage> {
        self.cache
            .get_image(&mut self.font_system, cache_key)
            .as_ref()
    }

    /// Whether any face of the family `name` (the name a font file
    /// declares, as `layout`'s chain holds) carries a glyph for `c`.
    pub fn covers(&mut self, name: &str, c: char) -> bool {
        let Some(ids) = self.faces.get(name) else {
            return false;
        };
        ids.iter().any(|id| {
            self.font_system
                .get_font(*id, fontdb::Weight::NORMAL)
                .is_some_and(|font| font.as_swash().charmap().map(c) != 0)
        })
    }

    /// The index into the family chain of the first family that covers `c`;
    /// the primary family when none does.
    fn picks(&mut self, chain: &[String], c: char) -> usize {
        chain
            .iter()
            .position(|name| self.covers(name, c))
            .unwrap_or(0)
    }
}

impl TextMeasurer for TextSystem {
    fn measure(&mut self, spec: &TextSpec) -> (f64, f64) {
        match self.layout(spec) {
            Some(lines) => laid_size(&lines, spec.line_height),
            None => (0.0, 0.0),
        }
    }
}

/// The family name a font file declares, if it is a font.
pub fn font_family_name(bytes: &[u8]) -> Option<String> {
    let mut db = fontdb::Database::new();
    let ids = db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(bytes.to_vec())));
    let face = db.face(*ids.first()?)?;
    face.families.first().map(|(name, _)| name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    // This crate's own fixture fonts (see tests/fixtures/fonts/README.md
    // for what they are and their licences). The lower crate depends on no
    // other crate's fixtures.
    const SANS: &[u8] = include_bytes!("../tests/fixtures/fonts/Inter.ttf");
    const MONO: &[u8] = include_bytes!("../tests/fixtures/fonts/JetBrainsMono.ttf");
    const EMOJI: &[u8] = include_bytes!("../tests/fixtures/fonts/NotoEmoji-VariableFont_wght.ttf");

    fn system() -> TextSystem {
        TextSystem::new(vec![
            ("sans".to_string(), SANS.to_vec()),
            ("mono".to_string(), MONO.to_vec()),
        ])
        .unwrap()
    }

    /// A spec of one line of `text` at `size`, in `font`, at the default
    /// line height of 1.2 times the size.
    fn spec(text: &str, font: &str, size: f64) -> TextSpec {
        TextSpec {
            text: text.to_string(),
            font: font.to_string(),
            fallback: Vec::new(),
            size,
            line_height: size * 1.2,
            align: Align::Left,
            wrap_width: None,
            max_lines: None,
        }
    }

    #[test]
    fn a_font_file_names_its_family() {
        assert_eq!(font_family_name(SANS).as_deref(), Some("Inter"));
        assert_eq!(font_family_name(MONO).as_deref(), Some("JetBrains Mono"));
        assert_eq!(font_family_name(EMOJI).as_deref(), Some("Noto Emoji"));
        assert_eq!(font_family_name(b"not a font"), None);
    }

    #[test]
    fn the_names_are_the_ones_registered_sorted() {
        let system = system();
        assert_eq!(system.font_names(), vec!["mono", "sans"]);
        let empty = TextSystem::new(Vec::new()).unwrap();
        assert!(empty.font_names().is_empty());
    }

    #[test]
    fn the_family_and_weight_are_read_by_the_registered_name() {
        let system = system();
        // The accessors take the registered name, not the family name the
        // file declares: `covers` needs the family, and a checker needs the
        // weight, both reachable from the name a file writes under [fonts].
        assert_eq!(system.family_name("sans"), Some("Inter"));
        assert_eq!(system.family_name("nope"), None);
        assert_eq!(system.face_weight("mono"), Some(400));
        assert_eq!(system.face_weight("nope"), None);
    }

    #[test]
    fn a_system_rejects_a_file_that_is_not_a_font() {
        let failures = TextSystem::new(vec![("bad".to_string(), b"no".to_vec())]).unwrap_err();
        assert_eq!(
            failures,
            vec![("bad".to_string(), "not a font".to_string())]
        );
    }

    #[test]
    fn a_text_measures_one_line_height_tall() {
        let mut system = system();
        let (width, height) = system.measure(&spec("hi", "sans", 40.0));
        assert!(width > 0.0);
        assert_eq!(height, 48.0);
    }

    #[test]
    fn measure_applies_wrap_width_and_max_lines() {
        let mut system = system();
        let mut wrapped = spec("HHHH HHHH HHHH", "sans", 40.0);
        wrapped.wrap_width = Some(120.0);
        let (wide, tall) = system.measure(&wrapped);
        // Three wrapped lines, none wider than the wrap width.
        assert_eq!(tall, 3.0 * wrapped.line_height);
        assert!(wide <= 120.0, "measured width {wide}");
        wrapped.max_lines = Some(1);
        let (wide, tall) = system.measure(&wrapped);
        assert_eq!(tall, wrapped.line_height);
        assert!(wide > 0.0 && wide <= 120.0, "measured width {wide}");
    }

    #[test]
    fn a_text_with_an_unknown_font_measures_zero() {
        let mut system = system();
        assert_eq!(system.measure(&spec("hi", "unknown", 40.0)), (0.0, 0.0));
        assert!(system.layout(&spec("hi", "unknown", 40.0)).is_none());
    }

    #[test]
    fn coverage_follows_the_registered_fonts() {
        // `covers` reads families by the names the font files declare.
        let mut system = system();
        assert!(system.covers("Inter", 'h'));
        assert!(!system.covers("JetBrains Mono", '\u{2603}'));
        assert!(!system.covers("Unknown Family", 'h'));
    }

    #[test]
    fn two_names_of_one_family_stay_registered_for_coverage() {
        // Two timeline names can resolve to one family, the way `sans` and
        // `sans_bold` both resolve to "Inter": the faces of both files stay
        // registered under the family for the coverage check.
        let mut system = TextSystem::new(vec![
            ("sans".to_string(), SANS.to_vec()),
            ("sans_bold".to_string(), SANS.to_vec()),
        ])
        .unwrap();
        assert!(system.covers("Inter", 'H'));
    }

    #[test]
    fn the_family_chain_picks_the_first_font_that_has_the_glyph() {
        let mut system = system();
        // U+2500 BOX DRAWINGS LIGHT HORIZONTAL is in JetBrains Mono and not
        // in Inter.
        assert!(!system.covers("Inter", '\u{2500}'));
        assert!(system.covers("JetBrains Mono", '\u{2500}'));
        let chain = vec!["Inter".to_string(), "JetBrains Mono".to_string()];
        assert_eq!(system.picks(&chain, 'H'), 0);
        assert_eq!(system.picks(&chain, '\u{2500}'), 1);
    }

    #[test]
    fn laid_size_takes_the_widest_line_and_the_total_height() {
        let lines = vec![
            LaidLine {
                line_y: 20.0,
                width: 30.0,
                glyphs: Vec::new(),
                text: String::new(),
            },
            LaidLine {
                line_y: 44.0,
                width: 18.0,
                glyphs: Vec::new(),
                text: String::new(),
            },
        ];
        assert_eq!(laid_size(&lines, 24.0), (30.0, 48.0));
        assert_eq!(laid_size(&[], 24.0), (0.0, 0.0));
    }

    #[test]
    fn a_laid_line_carries_its_own_words() {
        let mut system = system();
        let lines = system
            .layout(&spec("one two", "sans", 40.0))
            .expect("the font is registered");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "one two");
    }

    #[test]
    fn fallback_spans_split_by_coverage() {
        // A fallback chain shapes: the emoji character has no glyph in the
        // first family, and the text still lays out whole.
        let mut system = TextSystem::new(vec![
            ("sans".to_string(), SANS.to_vec()),
            ("emoji".to_string(), EMOJI.to_vec()),
        ])
        .unwrap();
        let mut with_fallback = spec("hi \u{26c4}", "sans", 40.0);
        with_fallback.fallback = vec!["emoji".to_string()];
        let (width, height) = system.measure(&with_fallback);
        assert!(width > 0.0);
        assert_eq!(height, with_fallback.line_height);
    }
}
