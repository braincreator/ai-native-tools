//! The always-built boundary between the vector indexes and the ONNX
//! encoder: `text_index` and `embed_index` accept any [`TextEncoder`] (a
//! plain-vector source) and therefore stay compiled without the `onnx`
//! feature. [`crate::embed::TextEmbed`] implements this trait when `onnx`
//! is enabled.

/// Anything that turns texts into fixed-dimension embedding vectors.
///
/// The minimal interface the index modules need, so they do not depend on
/// `embed` (and on ONNX): callers pass [`crate::embed::TextEmbed`] (feature
/// `onnx`) or their own deterministic vector source.
pub trait TextEncoder {
    /// Batch-encode texts: one vector per input text, in input order.
    /// Ошибка энкодера — [`crate::error::Error`] (обычно `ENV_ONNX`).
    fn encode(&self, texts: &[&str]) -> crate::error::Result<Vec<Vec<f32>>>;
    /// Dimension of every returned vector.
    fn dim(&self) -> usize;
}
