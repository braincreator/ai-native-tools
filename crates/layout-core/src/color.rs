//! Colors in the six forms the file accepts, and linear gradients.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Down,
    Up,
    Left,
    Right,
    DownRight,
    DownLeft,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gradient {
    pub colors: Vec<Color>,
    pub direction: Direction,
}

impl Color {
    /// A fully opaque color from its red, green and blue channels.
    pub fn opaque(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 255 }
    }

    /// Reads a color from `#rgb`, `#rrggbb` or `#rrggbbaa`. The digits are
    /// case-insensitive; a three-digit color repeats each digit.
    pub fn hex(text: &str) -> Option<Color> {
        let digits = text.strip_prefix('#')?;
        if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let pair = |pair: &str| -> Option<u8> {
            let high = pair.chars().next()?.to_digit(16)? as u8;
            let low = pair.chars().nth(1)?.to_digit(16)? as u8;
            Some(high * 16 + low)
        };
        let repeated = |digit: &str| -> Option<u8> {
            let digit = digit.chars().next()?.to_digit(16)? as u8;
            Some(digit * 16 + digit)
        };
        match digits.len() {
            3 => Some(Color {
                r: repeated(&digits[0..1])?,
                g: repeated(&digits[1..2])?,
                b: repeated(&digits[2..3])?,
                a: 255,
            }),
            6 => Some(Color {
                r: pair(&digits[0..2])?,
                g: pair(&digits[2..4])?,
                b: pair(&digits[4..6])?,
                a: 255,
            }),
            8 => Some(Color {
                r: pair(&digits[0..2])?,
                g: pair(&digits[2..4])?,
                b: pair(&digits[4..6])?,
                a: pair(&digits[6..8])?,
            }),
            _ => None,
        }
    }

    /// Reads a color from the three or four numbers the file accepts. Each
    /// number is clamped to `0..=255` and rounded to the nearest byte; the
    /// optional fourth number is an alpha from `0.0` to `1.0`. A non-finite
    /// number rejects the color.
    pub fn channels(values: &[f64]) -> Option<Color> {
        let [r, g, b, a] = match values {
            [r, g, b] => [*r, *g, *b, 255.0],
            [r, g, b, a] => [*r, *g, *b, *a * 255.0],
            _ => return None,
        };
        let byte = |value: f64| -> Option<u8> {
            if value.is_finite() {
                Some(value.clamp(0.0, 255.0).round() as u8)
            } else {
                None
            }
        };
        Some(Color {
            r: byte(r)?,
            g: byte(g)?,
            b: byte(b)?,
            a: byte(a)?,
        })
    }
}

impl Direction {
    /// The start and end points of a gradient across the rectangle. The
    /// direction runs from the first color to the last.
    pub fn endpoints(self, x: f32, y: f32, w: f32, h: f32) -> ((f32, f32), (f32, f32)) {
        match self {
            Direction::Down => ((x, y), (x, y + h)),
            Direction::Up => ((x, y + h), (x, y)),
            Direction::Left => ((x + w, y), (x, y)),
            Direction::Right => ((x, y), (x + w, y)),
            Direction::DownRight => ((x, y), (x + w, y + h)),
            Direction::DownLeft => ((x + w, y), (x, y + h)),
        }
    }
}

impl Gradient {
    /// A gradient over `colors` in `direction`. Needs at least two colors.
    pub fn new(colors: Vec<Color>, direction: Direction) -> Option<Gradient> {
        if colors.len() < 2 {
            return None;
        }
        Some(Gradient { colors, direction })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_digit_hex_is_white() {
        assert_eq!(Color::hex("#fff"), Some(Color::opaque(255, 255, 255)));
    }

    #[test]
    fn six_digit_hex() {
        assert_eq!(Color::hex("#0f1116"), Some(Color::opaque(15, 17, 22)));
    }

    #[test]
    fn eight_digit_hex_carries_alpha() {
        let color = Color::hex("#11223344").unwrap();
        assert_eq!(
            (color.r, color.g, color.b, color.a),
            (0x11, 0x22, 0x33, 0x44)
        );
    }

    #[test]
    fn malformed_hex_is_none() {
        assert_eq!(Color::hex("fff"), None);
        assert_eq!(Color::hex("#12"), None);
        assert_eq!(Color::hex("#12345"), None);
        assert_eq!(Color::hex("#1234567"), None);
        assert_eq!(Color::hex("#zzzzzz"), None);
    }

    #[test]
    fn three_channels_are_opaque() {
        assert_eq!(
            Color::channels(&[30.0, 144.0, 255.0]),
            Some(Color::opaque(30, 144, 255))
        );
    }

    #[test]
    fn the_fourth_channel_is_alpha_from_zero_to_one() {
        assert_eq!(Color::channels(&[0.0, 0.0, 0.0, 0.5]).unwrap().a, 128);
        assert_eq!(Color::channels(&[10.0, 20.0, 30.0, 1.0]).unwrap().a, 255);
    }

    #[test]
    fn channels_clamp_and_wrong_lengths_are_none() {
        assert_eq!(
            Color::channels(&[300.0, -5.0, 0.0]),
            Some(Color::opaque(255, 0, 0))
        );
        assert_eq!(Color::channels(&[1.0, 2.0]), None);
        assert_eq!(Color::channels(&[1.0, 2.0, 3.0, 0.5, 9.0]), None);
    }

    #[test]
    fn channels_must_be_finite() {
        assert_eq!(Color::channels(&[f64::NAN, 0.0, 0.0]), None);
    }

    #[test]
    fn directions_give_their_end_points() {
        let down = Direction::Down.endpoints(10.0, 20.0, 100.0, 50.0);
        assert_eq!(down, ((10.0, 20.0), (10.0, 70.0)));
        let right = Direction::Right.endpoints(10.0, 20.0, 100.0, 50.0);
        assert_eq!(right, ((10.0, 20.0), (110.0, 20.0)));
        let up = Direction::Up.endpoints(10.0, 20.0, 100.0, 50.0);
        assert_eq!(up, ((10.0, 70.0), (10.0, 20.0)));
        let down_right = Direction::DownRight.endpoints(10.0, 20.0, 100.0, 50.0);
        assert_eq!(down_right, ((10.0, 20.0), (110.0, 70.0)));
    }

    #[test]
    fn a_gradient_needs_two_colors() {
        let red = Color::opaque(255, 0, 0);
        assert!(Gradient::new(vec![red], Direction::Down).is_none());
        assert!(Gradient::new(vec![red, red], Direction::Down).is_some());
    }

    #[test]
    fn directions_read_from_the_file() {
        // A bare value is not a TOML document, so the direction is read
        // through a one-field table, the way it appears in a timeline file.
        #[derive(serde::Deserialize)]
        struct WithDirection {
            direction: Direction,
        }
        let direction = |text: &str| toml::from_str::<WithDirection>(text).unwrap().direction;
        assert_eq!(direction("direction = \"down_left\""), Direction::DownLeft);
        assert!(toml::from_str::<WithDirection>("direction = \"sideways\"").is_err());
    }
}
