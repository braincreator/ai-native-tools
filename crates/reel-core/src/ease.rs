//! The twelve easing functions. Every one maps `[0, 1]` to a curve from 0 to 1.

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ease {
    Linear,
    InQuad,
    OutQuad,
    InOutQuad,
    InCubic,
    OutCubic,
    InOutCubic,
    InOutSine,
    OutBack,
    InOutBack,
    OutExpo,
    InOutExpo,
}

impl Ease {
    /// The eased progress at linear progress `t`. Values outside `[0, 1]` are
    /// clamped before easing.
    pub fn apply(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::InQuad => t * t,
            Ease::OutQuad => 1.0 - (1.0 - t).powi(2),
            Ease::InOutQuad => {
                if t < 0.5 {
                    2.0 * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
                }
            }
            Ease::InCubic => t * t * t,
            Ease::OutCubic => 1.0 - (1.0 - t).powi(3),
            Ease::InOutCubic => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
            Ease::InOutSine => -(std::f64::consts::PI * t).cos() / 2.0 + 0.5,
            Ease::OutBack => {
                const C1: f64 = 1.701_58;
                const C3: f64 = C1 + 1.0;
                1.0 + C3 * (t - 1.0).powi(3) + C1 * (t - 1.0).powi(2)
            }
            Ease::InOutBack => {
                const C2: f64 = 1.701_58 * 1.525;
                if t < 0.5 {
                    (2.0 * t).powi(2) * ((C2 + 1.0) * 2.0 * t - C2) / 2.0
                } else {
                    ((2.0 * t - 2.0).powi(2) * ((C2 + 1.0) * (2.0 * t - 2.0) + C2) + 2.0) / 2.0
                }
            }
            Ease::OutExpo => {
                if t == 1.0 {
                    1.0
                } else {
                    1.0 - 2.0f64.powf(-10.0 * t)
                }
            }
            Ease::InOutExpo => {
                if t == 0.0 || t == 1.0 {
                    t
                } else if t < 0.5 {
                    2.0f64.powf(20.0 * t - 10.0) / 2.0
                } else {
                    (2.0 - 2.0f64.powf(-20.0 * t + 10.0)) / 2.0
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Ease; 12] = [
        Ease::Linear,
        Ease::InQuad,
        Ease::OutQuad,
        Ease::InOutQuad,
        Ease::InCubic,
        Ease::OutCubic,
        Ease::InOutCubic,
        Ease::InOutSine,
        Ease::OutBack,
        Ease::InOutBack,
        Ease::OutExpo,
        Ease::InOutExpo,
    ];

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn every_ease_starts_at_zero_and_ends_at_one() {
        for ease in ALL {
            assert!(close(ease.apply(0.0), 0.0), "{ease:?} at 0");
            assert!(close(ease.apply(1.0), 1.0), "{ease:?} at 1");
        }
    }

    #[test]
    fn values_outside_the_range_are_clamped() {
        for ease in ALL {
            assert!(close(ease.apply(-3.0), 0.0), "{ease:?} below");
            assert!(close(ease.apply(2.5), 1.0), "{ease:?} above");
        }
    }

    #[test]
    fn linear_is_identity() {
        assert!(close(Ease::Linear.apply(0.37), 0.37));
    }

    #[test]
    fn quadratic_eases_have_their_values() {
        assert!(close(Ease::InQuad.apply(0.5), 0.25));
        assert!(close(Ease::OutQuad.apply(0.5), 0.75));
        assert!(close(Ease::InOutQuad.apply(0.5), 0.5));
        assert!(close(Ease::InOutQuad.apply(0.25), 0.125));
    }

    #[test]
    fn cubic_eases_have_their_values() {
        assert!(close(Ease::InCubic.apply(0.5), 0.125));
        assert!(close(Ease::OutCubic.apply(0.5), 0.875));
        assert!(close(Ease::InOutCubic.apply(0.5), 0.5));
    }

    #[test]
    fn in_out_eases_are_symmetric() {
        for ease in [
            Ease::InOutQuad,
            Ease::InOutCubic,
            Ease::InOutSine,
            Ease::InOutExpo,
        ] {
            for i in 0..=10 {
                let t = f64::from(i) / 10.0;
                assert!(
                    close(ease.apply(t), 1.0 - ease.apply(1.0 - t)),
                    "{ease:?} at {t}"
                );
            }
        }
    }

    #[test]
    fn monotonic_eases_never_go_backwards() {
        let monotonic = ALL
            .iter()
            .copied()
            .filter(|ease| !matches!(ease, Ease::OutBack | Ease::InOutBack));
        for ease in monotonic {
            let mut previous = 0.0;
            for i in 1..=100 {
                let value = ease.apply(f64::from(i) / 100.0);
                assert!(value >= previous - 1e-12, "{ease:?} went backwards at {i}");
                previous = value;
            }
        }
    }

    #[test]
    fn back_eases_overshoot() {
        assert!(Ease::OutBack.apply(0.8) > 1.0);
        assert!(Ease::InOutBack.apply(0.25) < 0.0);
    }

    #[test]
    fn names_match_the_file() {
        // A bare value is not a TOML document, so the enum is read through a
        // one-field table, the way it appears in a timeline file.
        #[derive(serde::Deserialize)]
        struct WithEase {
            ease: Ease,
        }
        let ease = |text: &str| toml::from_str::<WithEase>(text).unwrap().ease;
        assert_eq!(ease("ease = \"out_cubic\""), Ease::OutCubic);
        assert_eq!(ease("ease = \"in_out_expo\""), Ease::InOutExpo);
        assert!(toml::from_str::<WithEase>("ease = \"ease_out\"").is_err());
    }
}
