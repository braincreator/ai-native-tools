//! The shared value model of `reel` and `artboard`: the values a design file
//! writes (pixels or percents), the nine points an item can be placed by,
//! the colors and linear gradients it paints with, and the text measurer
//! that lays text out over a closed font database. No input, no output,
//! no drawing: fonts and their bytes arrive as values, and anything that
//! needs a measured text takes a [`TextMeasurer`].

pub mod color;
pub mod text;
pub mod value;

pub use color::{Color, Direction, Gradient};
pub use text::{Align, LaidLine, TextMeasurer, TextSpec, TextSystem, font_family_name, laid_size};
pub use value::{Anchor, RawValue};
