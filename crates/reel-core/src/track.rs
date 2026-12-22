//! Tracks: named sequences of values over time.

use crate::ease::Ease;

/// The unit a track's values are written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Pixels,
    Percent,
}

/// One keyframe: at time `t` the track holds `value`, and `ease` shapes the
/// approach to this key from the previous one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub t: f64,
    pub value: f64,
    pub ease: Ease,
}

/// A sequence of keys over time. The keys are sorted by `t` and the list is
/// never empty: build a track with [`Track::new`], which rejects an empty
/// list. The field stays public so the crate's builders and the property
/// tests can construct tracks literally; every other path goes through the
/// constructor, and `at` asserts the invariant in debug builds.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub unit: Unit,
    pub keys: Vec<Key>,
}

impl Track {
    /// A track over the given keys. The list must hold at least one key: an
    /// empty one has no value to hold at any time, so `None` is returned.
    pub fn new(unit: Unit, keys: Vec<Key>) -> Option<Track> {
        if keys.is_empty() {
            return None;
        }
        Some(Track { unit, keys })
    }

    /// A track that holds `value` forever.
    pub fn constant(value: f64) -> Track {
        Track::new(
            Unit::Pixels,
            vec![Key {
                t: 0.0,
                value,
                ease: Ease::Linear,
            }],
        )
        .expect("a constant track holds one key")
    }

    /// The value at time `t`. At or before the first key it is the first
    /// value, at or after the last key it is the last value; between two keys
    /// it interpolates with the easing of the later key. A one-key track
    /// holds that key's value at every time.
    ///
    /// The keys are never empty (see [`Track`]); the ends are read with
    /// `first` and `last`, never by index, so a hand-built empty track
    /// returns 0.0 here in a release build, and the debug build asserts.
    pub fn at(&self, t: f64) -> f64 {
        debug_assert!(
            !self.keys.is_empty(),
            "a track has at least one key: build it with Track::new"
        );
        let (Some(first), Some(last)) = (self.keys.first(), self.keys.last()) else {
            return 0.0;
        };
        if t <= first.t {
            return first.value;
        }
        if t >= last.t {
            return last.value;
        }
        for pair in self.keys.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if t < b.t {
                let progress = if a.t < b.t {
                    (t - a.t) / (b.t - a.t)
                } else {
                    // A zero-length segment is already over.
                    1.0
                };
                // At a key time the value is the key value, exactly: the
                // eased product can miss it by one rounding step.
                if progress <= 0.0 {
                    return a.value;
                }
                if progress >= 1.0 {
                    return b.value;
                }
                return a.value + (b.value - a.value) * b.ease.apply(progress);
            }
        }
        last.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(t: f64, value: f64) -> Key {
        Key {
            t,
            value,
            ease: Ease::Linear,
        }
    }

    #[test]
    fn a_constant_track_has_one_value() {
        let track = Track::constant(1.0);
        assert_eq!(track.unit, Unit::Pixels);
        assert_eq!(track.at(0.0), 1.0);
        assert_eq!(track.at(9.5), 1.0);
    }

    #[test]
    fn the_constructor_rejects_an_empty_key_list() {
        assert!(Track::new(Unit::Pixels, Vec::new()).is_none());
        assert!(Track::new(Unit::Pixels, vec![key(0.0, 1.0)]).is_some());
    }

    #[test]
    fn a_one_key_track_holds_its_value_everywhere() {
        // `at` reads the ends with `first` and `last`, never by index, so a
        // one-key track answers with that key's value at every time.
        let track = Track::new(Unit::Pixels, vec![key(2.0, 7.5)]).expect("one key");
        assert_eq!(track.at(-1.0), 7.5);
        assert_eq!(track.at(2.0), 7.5);
        assert_eq!(track.at(9.0), 7.5);
    }

    #[test]
    fn a_track_interpolates_between_keys() {
        let track = Track {
            unit: Unit::Pixels,
            keys: vec![key(0.0, 0.0), key(1.0, 10.0)],
        };
        assert_eq!(track.at(0.5), 5.0);
        assert_eq!(track.at(0.25), 2.5);
    }

    #[test]
    fn time_outside_the_keys_holds_the_end_values() {
        let track = Track {
            unit: Unit::Pixels,
            keys: vec![key(1.0, 4.0), key(2.0, 8.0)],
        };
        assert_eq!(track.at(0.0), 4.0);
        assert_eq!(track.at(5.0), 8.0);
    }

    #[test]
    fn the_later_key_decides_the_easing() {
        let track = Track {
            unit: Unit::Pixels,
            keys: vec![
                key(0.0, 0.0),
                Key {
                    t: 1.0,
                    value: 10.0,
                    ease: Ease::OutQuad,
                },
            ],
        };
        assert!((track.at(0.5) - 7.5).abs() < 1e-9);
    }

    #[test]
    fn the_track_crosses_several_segments() {
        let track = Track {
            unit: Unit::Pixels,
            keys: vec![key(0.0, 0.0), key(1.0, 10.0), key(2.0, 10.0), key(3.0, 0.0)],
        };
        assert_eq!(track.at(1.5), 10.0);
        assert_eq!(track.at(2.5), 5.0);
    }

    #[test]
    fn at_a_key_time_the_value_is_the_key_value() {
        let track = Track {
            unit: Unit::Pixels,
            keys: vec![
                Key {
                    t: 0.0,
                    value: 3.0,
                    ease: Ease::OutBack,
                },
                Key {
                    t: 0.4,
                    value: 9.0,
                    ease: Ease::OutBack,
                },
                Key {
                    t: 1.0,
                    value: 2.0,
                    ease: Ease::Linear,
                },
            ],
        };
        assert_eq!(track.at(0.0), 3.0);
        assert_eq!(track.at(0.4), 9.0);
        assert_eq!(track.at(1.0), 2.0);
    }

    #[test]
    fn easing_never_leaves_the_segment_bounds_unless_it_overshoots() {
        for ease in [
            Ease::Linear,
            Ease::InQuad,
            Ease::OutQuad,
            Ease::InOutCubic,
            Ease::OutExpo,
        ] {
            let track = Track {
                unit: Unit::Pixels,
                keys: vec![
                    Key {
                        t: 0.0,
                        value: 0.0,
                        ease: Ease::Linear,
                    },
                    Key {
                        t: 1.0,
                        value: 10.0,
                        ease,
                    },
                ],
            };
            for i in 0..=20 {
                let value = track.at(f64::from(i) / 20.0);
                assert!((0.0..=10.0).contains(&value), "{ease:?} at {i}: {value}");
            }
        }
    }
}
