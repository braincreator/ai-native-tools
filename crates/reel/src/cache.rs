//! The segment cache: one encoded MP4 per scene, stored under a
//! content-addressed name, so that a render re-encodes only the scenes that
//! changed and reuses the rest across renders (design section 3.2: the
//! scene's `id` is the key of the render cache; the parent design, section
//! 5: segments are cached by content hash).
//!
//! The cache lives under the system temporary directory, the convention the
//! MCP servers' session directories follow — but with no process id, since
//! it is reused by every render of every process on the machine. It is an
//! optimization, and it is allowed to fail: a segment that cannot be stored
//! is skipped, and the render is correct without it, only slower. It never
//! evicts; the scheme tag in every key retires stale entries when the key
//! scheme or the encoder settings change.

use std::fs;
use std::path::{Path, PathBuf};

use crate::sha256::Key;
use reel_core::raw::RawTimeline;

/// The tag of the key scheme. Raising it retires every stored segment at
/// once: the shape of what a segment must hold changed, or the way the key
/// is computed did. The terminal and chart sources joined the key when the
/// input layers arrived.
const SCHEME: &str = "reel-segment-2";

/// The store of encoded segments.
pub struct SegmentCache {
    segments: PathBuf,
}

impl SegmentCache {
    /// The cache under the system temporary directory:
    /// `<temp>/reel-cache/segments/`.
    pub fn new() -> Self {
        Self::at(std::env::temp_dir().join("reel-cache").join("segments"))
    }

    /// The cache under an explicit directory, for tests.
    pub(crate) fn at(segments: PathBuf) -> Self {
        Self { segments }
    }

    /// The directory the segments live in.
    pub fn dir(&self) -> &Path {
        &self.segments
    }

    /// The file one segment is stored as.
    pub fn path(&self, key: &str) -> PathBuf {
        self.segments.join(format!("{key}.mp4"))
    }

    /// Whether a segment with this key is already stored.
    pub fn contains(&self, key: &str) -> bool {
        self.path(key).is_file()
    }

    /// Moves a finished segment file into the cache under `key`. A failure
    /// — no directory, no permission, no space — is swallowed: the render
    /// that made the file is done and correct either way.
    pub fn store(&self, key: &str, from: &Path) {
        let _ = fs::create_dir_all(&self.segments);
        if fs::rename(from, self.path(key)).is_err() {
            // The file stays where it is; a stale temp file is the worst a
            // failed store can leave behind.
        }
    }
}

impl Default for SegmentCache {
    fn default() -> Self {
        Self::new()
    }
}

/// The key of one scene's segment: a hash of everything that affects the
/// scene's pixels, and nothing else.
///
/// Hashed, in order: the scheme tag; the encoder settings' label; the frame
/// scale by its bits; the output size and frame rate; the scene's place in
/// the frame schedule (its first global frame index and its frame count —
/// the running order fixes both, and an edit to another scene shifts them
/// when it must); the `[output]`, `[vars]`, `[palette]` and `[animations]`
/// tables and the scene's own entry, serialized from the parsed model with
/// ordered maps, so reformatting the file changes no key; and the bytes of
/// every font and image the scene references, by name. The other scenes'
/// entries are not hashed — that is what makes an edit to one scene leave
/// every other scene's segment cached.
pub struct SegmentKey<'a> {
    /// The encoder settings' label, as [`crate::video::EncoderSettings`]
    /// writes it.
    pub settings: &'a str,
    /// The frame scale the frames draw at.
    pub scale: f64,
    /// The output size and frame rate.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The scene's place in the frame schedule: its first global frame
    /// index and its frame count.
    pub first_frame: u64,
    pub frames: u64,
    /// The parsed timeline, for the global tables and the scene's entry.
    pub raw: &'a RawTimeline,
    pub scene_index: usize,
    /// The fonts the scene references: name and bytes, in name order.
    pub fonts: &'a [(String, Vec<u8>)],
    /// The images the scene references: path and bytes, in path order.
    pub images: &'a [(String, Vec<u8>)],
    /// The terminal sessions and chart specs the scene references: source
    /// name and bytes, in name order.
    pub sources: &'a [(String, Vec<u8>)],
}

impl SegmentKey<'_> {
    /// The key as 64 lowercase hex characters.
    pub fn hex(&self) -> String {
        let mut key = Key::new();
        key.str(SCHEME).str(self.settings);
        key.f64(self.scale);
        key.bytes(&self.width.to_le_bytes())
            .bytes(&self.height.to_le_bytes())
            .bytes(&self.fps.to_le_bytes());
        key.u64(self.first_frame).u64(self.frames);
        for table in [
            serde_json::to_vec(&self.raw.output),
            serde_json::to_vec(&self.raw.vars),
            serde_json::to_vec(&self.raw.palette),
            serde_json::to_vec(&self.raw.animations),
            serde_json::to_vec(&self.raw.scenes[self.scene_index]),
        ] {
            // Every value of the raw model serializes; a failure here would
            // be a bug, and the key cannot name a scene without it.
            key.bytes(&table.expect("the raw model always serializes"));
        }
        for (name, bytes) in self.fonts {
            key.str(name).bytes(bytes);
        }
        for (path, bytes) in self.images {
            key.str(path).bytes(bytes);
        }
        for (source, bytes) in self.sources {
            key.str(source).bytes(bytes);
        }
        key.hex()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A two-scene timeline the key tests mutate.
    const TWO_SCENES: &str = r##"
[output]
width = 320
height = 240
fps = 10

[vars]
product = "reel"

[[scenes]]
id = "a"
duration = 1.0

  [[scenes.items]]
  type = "rect"
  x = 0
  y = 0
  w = 10
  h = 10
  fill = "#ff0000"

[[scenes]]
id = "b"
duration = 1.0

  [[scenes.items]]
  type = "rect"
  x = 0
  y = 0
  w = 10
  h = 10
  fill = "#00ff00"
"##;

    fn raw(text: &str) -> RawTimeline {
        reel_core::error::parse(text).unwrap()
    }

    /// The settings label the tests hash, matching the encoder's.
    const SETTINGS: &str = "preset=veryfast crf=18";

    fn key_for(text: &str, scene: usize) -> String {
        key_of(
            text,
            scene,
            SETTINGS,
            1.0,
            0,
            10,
            &[("sans".to_owned(), b"font".to_vec())],
            &[("img/logo.png".to_owned(), b"image".to_vec())],
            &[],
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn key_of(
        text: &str,
        scene: usize,
        settings: &str,
        scale: f64,
        first_frame: u64,
        frames: u64,
        fonts: &[(String, Vec<u8>)],
        images: &[(String, Vec<u8>)],
        sources: &[(String, Vec<u8>)],
    ) -> String {
        SegmentKey {
            settings,
            scale,
            width: 320,
            height: 240,
            fps: 10,
            first_frame,
            frames,
            raw: &raw(text),
            scene_index: scene,
            fonts,
            images,
            sources,
        }
        .hex()
    }

    /// One segment, stored and found again, in a directory of its own.
    #[test]
    fn a_stored_segment_is_found_by_its_key() {
        let dir = std::env::temp_dir().join(format!("reel-cache-test-{}", std::process::id()));
        let cache = SegmentCache::at(dir.join("segments"));
        let key = key_for(TWO_SCENES, 0);
        assert!(!cache.contains(&key), "an empty cache holds nothing");
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("fresh.mp4");
        std::fs::write(&source, b"segment-bytes").unwrap();
        cache.store(&key, &source);
        assert!(cache.contains(&key));
        assert_eq!(std::fs::read(cache.path(&key)).unwrap(), b"segment-bytes");
        assert!(!source.exists(), "the store moved the file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_key_covers_everything_that_affects_the_pixels() {
        let base = key_for(TWO_SCENES, 0);
        assert_eq!(base.len(), 64);
        // The same inputs give the same key.
        assert_eq!(key_for(TWO_SCENES, 0), base);
        // Each table that shapes the scene changes the key.
        for (name, text) in [
            (
                "vars",
                TWO_SCENES.replace("product = \"reel\"", "product = \"other\""),
            ),
            ("scene", TWO_SCENES.replace("w = 10", "w = 12")),
            (
                "palette-less output",
                TWO_SCENES.replace("width = 320", "width = 322"),
            ),
            ("fps", TWO_SCENES.replace("fps = 10", "fps = 12")),
            (
                "duration",
                TWO_SCENES.replace("duration = 1.0", "duration = 1.5"),
            ),
        ] {
            assert_ne!(key_for(&text, 0), base, "{name} did not change the key");
        }
        // A different scene of the same timeline is a different key.
        assert_ne!(key_for(TWO_SCENES, 1), base);
    }

    #[test]
    fn the_key_ignores_another_scene() {
        // An edit to scene b leaves scene a's key standing: this is what
        // makes a one-scene edit re-render only that scene.
        let edited = TWO_SCENES.replace("fill = \"#00ff00\"", "fill = \"#0000ff\"");
        assert_eq!(key_for(&edited, 0), key_for(TWO_SCENES, 0));
    }

    #[test]
    fn the_key_covers_the_assets_and_the_encoder() {
        let base = key_for(TWO_SCENES, 0);
        let fonts = |bytes: &[u8]| vec![("sans".to_owned(), bytes.to_vec())];
        let images = |bytes: &[u8]| vec![("img/logo.png".to_owned(), bytes.to_vec())];
        let changed_font = key_of(
            TWO_SCENES,
            0,
            SETTINGS,
            1.0,
            0,
            10,
            &fonts(b"other-font"),
            &images(b"image"),
            &[],
        );
        assert_ne!(changed_font, base, "a font's bytes did not change the key");
        let changed_image = key_of(
            TWO_SCENES,
            0,
            SETTINGS,
            1.0,
            0,
            10,
            &fonts(b"font"),
            &images(b"other-image"),
            &[],
        );
        assert_ne!(
            changed_image, base,
            "an image's bytes did not change the key"
        );
        let different_settings = key_of(
            TWO_SCENES,
            0,
            "preset=veryfast crf=20",
            1.0,
            0,
            10,
            &fonts(b"font"),
            &images(b"image"),
            &[],
        );
        assert_ne!(
            different_settings, base,
            "the settings did not change the key"
        );
        // The frame range: the same scene content at another slice of the
        // schedule is another segment.
        let shifted = key_of(
            TWO_SCENES,
            0,
            SETTINGS,
            1.0,
            10,
            10,
            &fonts(b"font"),
            &images(b"image"),
            &[],
        );
        assert_ne!(shifted, base, "the frame range did not change the key");
        // The scale.
        let scaled = key_of(
            TWO_SCENES,
            0,
            SETTINGS,
            0.5,
            0,
            10,
            &fonts(b"font"),
            &images(b"image"),
            &[],
        );
        assert_ne!(scaled, base, "the scale did not change the key");
        // A terminal session's bytes the scene names: another key.
        let changed_source = key_of(
            TWO_SCENES,
            0,
            SETTINGS,
            1.0,
            0,
            10,
            &fonts(b"font"),
            &images(b"image"),
            &[("session.cast".to_owned(), b"other-cast".to_vec())],
        );
        assert_ne!(
            changed_source, base,
            "a source's bytes did not change the key"
        );
        assert_eq!(
            key_of(
                TWO_SCENES,
                0,
                SETTINGS,
                1.0,
                0,
                10,
                &fonts(b"font"),
                &images(b"image"),
                &[("session.cast".to_owned(), b"cast".to_vec())],
            ),
            key_of(
                TWO_SCENES,
                0,
                SETTINGS,
                1.0,
                0,
                10,
                &fonts(b"font"),
                &images(b"image"),
                &[("session.cast".to_owned(), b"cast".to_vec())],
            ),
            "the same sources give the same key"
        );
    }
}
