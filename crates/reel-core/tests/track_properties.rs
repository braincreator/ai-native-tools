//! Properties that must hold for any keys.

use proptest::prelude::*;
use reel_core::ease::Ease;
use reel_core::track::{Key, Track, Unit};

/// One to six times: the first at zero, every step after it positive and at
/// most half a second.
fn non_decreasing_times() -> impl Strategy<Value = Vec<f64>> {
    prop::collection::vec(1e-6f64..=0.5f64, 0..=5).prop_map(|steps| {
        let mut times = vec![0.0];
        let mut now = 0.0;
        for step in steps {
            now += step;
            times.push(now);
        }
        times
    })
}

prop_compose! {
    fn track()(
        times in non_decreasing_times(),
        values in prop::collection::vec(-1000f64..=1000f64, 1..=6),
        ease in prop_oneof![Just(Ease::Linear), Just(Ease::OutQuad), Just(Ease::OutBack), Just(Ease::InOutCubic)],
    ) -> Track {
        let keys: Vec<Key> = times.into_iter().zip(values).enumerate()
            .map(|(i, (t, value))| Key { t, value, ease: if i == 0 { Ease::Linear } else { ease } })
            .collect();
        Track { unit: Unit::Pixels, keys }
    }
}

proptest! {
    #[test]
    fn every_key_time_gives_exactly_the_key_value(track in track()) {
        for key in &track.keys {
            prop_assert_eq!(track.at(key.t), key.value);
        }
    }

    #[test]
    fn the_value_is_finite_everywhere(track in track(), t in -5f64..=10f64) {
        prop_assert!(track.at(t).is_finite());
    }

    #[test]
    fn with_monotonic_easing_the_value_stays_between_the_neighbouring_keys(track in track(), t in -5f64..=10f64) {
        let monotonic = track.keys.iter().skip(1).all(|k| !matches!(k.ease, Ease::OutBack | Ease::InOutBack));
        if monotonic {
            let value = track.at(t);
            let (low, high) = track.keys.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), k| (lo.min(k.value), hi.max(k.value)));
            prop_assert!(value >= low - 1e-9 && value <= high + 1e-9, "value {value} outside {low}..{high}");
        }
    }
}
