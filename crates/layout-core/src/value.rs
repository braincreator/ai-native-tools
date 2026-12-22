//! Values that may be written in pixels or as a percentage, and the nine
//! points an item can be placed by.

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, Visitor},
};
use std::fmt;

/// A number in pixels, or a percentage of the whole (the output width for `x`
/// and `w`, the output height for `y` and `h`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub enum RawValue {
    Pixels(f64),
    Percent(f64),
}

impl RawValue {
    /// The value in pixels for a whole of `whole` pixels.
    pub fn resolve(self, whole: f64) -> f64 {
        match self {
            RawValue::Pixels(p) => p,
            RawValue::Percent(p) => p / 100.0 * whole,
        }
    }
}

impl<'de> Deserialize<'de> for RawValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ValueVisitor;

        impl Visitor<'_> for ValueVisitor {
            type Value = RawValue;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a number in pixels, or a string ending with % such as \"50%\"")
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<RawValue, E> {
                Ok(RawValue::Pixels(v))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<RawValue, E> {
                Ok(RawValue::Pixels(v as f64))
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<RawValue, E> {
                Ok(RawValue::Pixels(v as f64))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<RawValue, E> {
                match v
                    .strip_suffix('%')
                    .and_then(|n| n.trim().parse::<f64>().ok())
                {
                    Some(percent) => Ok(RawValue::Percent(percent)),
                    None => Err(E::invalid_value(
                        de::Unexpected::Str(v),
                        &"a string ending with %",
                    )),
                }
            }
        }

        deserializer.deserialize_any(ValueVisitor)
    }
}

/// The custom visitor cannot be described by `schemars`' derive, so the
/// schema is written by hand: a number of pixels, or a percent string.
impl schemars::JsonSchema for RawValue {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Value".into()
    }

    fn json_schema(_gen: &mut schemars::generate::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "a number of pixels, or a percentage of the output size written as a string",
            "anyOf": [
                { "type": "number", "description": "pixels" },
                { "type": "string", "pattern": "^-?[0-9]+(\\.[0-9]+)?%$", "description": "a percentage of the output size" }
            ]
        })
    }
}

/// The point of an item that `x` and `y` place.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    #[default]
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    /// How far along the item's width and height the anchor lies, from 0 to 1.
    pub fn factors(self) -> (f64, f64) {
        let x = match self {
            Anchor::TopLeft | Anchor::Left | Anchor::BottomLeft => 0.0,
            Anchor::Top | Anchor::Center | Anchor::Bottom => 0.5,
            Anchor::TopRight | Anchor::Right | Anchor::BottomRight => 1.0,
        };
        let y = match self {
            Anchor::TopLeft | Anchor::Top | Anchor::TopRight => 0.0,
            Anchor::Left | Anchor::Center | Anchor::Right => 0.5,
            Anchor::BottomLeft | Anchor::Bottom | Anchor::BottomRight => 1.0,
        };
        (x, y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    // A bare value is not a TOML document, so the value is read through a
    // one-field table, the way it appears in a timeline file.
    #[derive(Deserialize)]
    struct Field {
        v: RawValue,
    }

    fn value(text: &str) -> RawValue {
        toml::from_str::<Field>(text).unwrap().v
    }

    #[test]
    fn a_number_is_pixels() {
        assert_eq!(value("v = 80"), RawValue::Pixels(80.0));
        assert_eq!(value("v = -1.5"), RawValue::Pixels(-1.5));
    }

    #[test]
    fn a_string_with_percent_is_a_percentage() {
        assert_eq!(value("v = \"50%\""), RawValue::Percent(50.0));
        assert_eq!(value("v = \"12.5%\""), RawValue::Percent(12.5));
    }

    #[test]
    fn other_strings_are_rejected() {
        assert!(toml::from_str::<Field>("v = \"50\"").is_err());
        assert!(toml::from_str::<Field>("v = \"half\"").is_err());
    }

    #[test]
    fn arrays_are_rejected() {
        assert!(toml::from_str::<Field>("v = [50]").is_err());
    }

    #[test]
    fn percent_resolves_against_the_whole() {
        assert_eq!(RawValue::Percent(50.0).resolve(1080.0), 540.0);
        assert_eq!(RawValue::Pixels(12.0).resolve(1080.0), 12.0);
    }

    #[test]
    fn anchors_name_their_factors() {
        assert_eq!(Anchor::default(), Anchor::TopLeft);
        assert_eq!(Anchor::Center.factors(), (0.5, 0.5));
        assert_eq!(Anchor::BottomRight.factors(), (1.0, 1.0));
        assert_eq!(Anchor::Top.factors(), (0.5, 0.0));
    }

    #[test]
    fn anchors_read_from_the_file() {
        #[derive(Deserialize)]
        struct WithAnchor {
            anchor: Anchor,
        }
        let anchor = |text: &str| toml::from_str::<WithAnchor>(text).unwrap().anchor;
        assert_eq!(anchor("anchor = \"center\""), Anchor::Center);
        assert_eq!(anchor("anchor = \"bottom_left\""), Anchor::BottomLeft);
        assert!(toml::from_str::<WithAnchor>("anchor = \"middle\"").is_err());
    }
}
