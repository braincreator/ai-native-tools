//! The rules that need the whole timeline.
//!
//! [`validate`] receives the resolved model and applies what only a whole
//! timeline can show: the output size and frame rate, that at least one
//! scene exists, and that every item's geometry is drawable. It collects
//! every problem into one [`ErrorList`] in a single pass. The scene's line
//! in the file is not known here, so these errors carry no location; the
//! message names the scene and the item instead.

use agent_contract::{ContractError, ErrorList};

use crate::raw::Output;
use crate::resolved::{
    Chart, Container, Image, Item, Motion, Rect, Scene, Stroke, Terminal, Text, Timeline,
};
use crate::track::Track;

/// The largest width or height a video may have, in pixels.
const MAX_SIZE: u32 = 8192;

/// The largest frame rate a video may have, in frames per second.
const MAX_FPS: u32 = 240;

const OUTPUT_HINT: &str = "width and height are pixels from 1 to 8192; fps is from 1 to 240; a timeline needs at least one scene";
const RECT_HINT: &str = "sizes are zero or more; a rect has a fill or a stroke";
const TEXT_HINT: &str =
    "size and line_height are greater than zero; wrap_width, when set, is greater than zero";
const IMAGE_HINT: &str =
    "give an image w or h; the missing dimension follows from the image's aspect ratio";
const CONTAINER_HINT: &str =
    "gap and padding are zero or more; w, h and radius, when set, are zero or more";
const TERMINAL_HINT: &str =
    "size and line_height are greater than zero; cursor_blink and start are zero or more seconds";
const CHART_HINT: &str = "size is greater than zero; reveal is a fraction from 0 to 1";
const FINITE_HINT: &str = "use a finite number";

/// Applies every rule to the whole timeline, collecting all problems into
/// one [`ErrorList`]. A timeline that validates is safe to plan and render.
pub fn validate(timeline: &Timeline) -> Result<(), ErrorList> {
    let mut errors = ErrorList::default();
    check_output(&timeline.output, &mut errors);
    if timeline.scenes.is_empty() {
        errors.push(ContractError::new(
            "INPUT_OUTPUT",
            "the timeline has no scenes",
            OUTPUT_HINT,
        ));
    }
    for scene in &timeline.scenes {
        // The items are numbered depth-first, children included, in file
        // order: the order the plan walks them in, and the order of the
        // `type = "…"` lines the file holds.
        let mut index = 0;
        for item in &scene.items {
            check_item(scene, item, &mut index, &mut errors);
        }
    }
    if errors.0.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Checks one item at its depth-first place in the scene, then its children
/// when it is a container.
fn check_item(scene: &Scene, item: &Item, index: &mut usize, errors: &mut ErrorList) {
    let mine = *index;
    *index += 1;
    match item {
        Item::Rect(rect) => check_rect(scene, mine, rect, errors),
        Item::Text(text) => check_text(scene, mine, text, errors),
        Item::Image(image) => check_image(scene, mine, image, errors),
        Item::Terminal(terminal) => check_terminal(scene, mine, terminal, errors),
        Item::Chart(chart) => check_chart(scene, mine, chart, errors),
        Item::Container(container) => check_container(scene, mine, container, index, errors),
    }
}

/// Checks a container: its gap and padding hold zero or more, its given
/// size and radius too at every keyframe, and its children are validated
/// as items of the scene.
fn check_container(
    scene: &Scene,
    index: usize,
    container: &Container,
    index_counter: &mut usize,
    errors: &mut ErrorList,
) {
    let prefix = item_prefix(scene, index, container.axis.name());
    check_motion(&container.motion, &prefix, errors);
    if !container.gap.is_finite() {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!("{prefix}property gap is not a finite number"),
            FINITE_HINT,
        ));
    } else if container.gap < 0.0 {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!(
                "{prefix}property gap is {}, but sizes are zero or more",
                container.gap
            ),
            CONTAINER_HINT,
        ));
    }
    let sides = [
        ("top", container.padding.top()),
        ("right", container.padding.right()),
        ("bottom", container.padding.bottom()),
        ("left", container.padding.left()),
    ];
    for (name, side) in sides {
        if !side.is_finite() {
            errors.push(ContractError::new(
                "INPUT_ITEM_GEOMETRY",
                format!("{prefix}padding {name} is not a finite number"),
                FINITE_HINT,
            ));
        } else if side < 0.0 {
            errors.push(ContractError::new(
                "INPUT_ITEM_GEOMETRY",
                format!("{prefix}padding {name} is {side}, but sizes are zero or more"),
                CONTAINER_HINT,
            ));
        }
    }
    for (name, track) in [("w", &container.w), ("h", &container.h)] {
        let Some(track) = track else { continue };
        for key in &track.keys {
            check_size_key(&prefix, name, key, CONTAINER_HINT, errors);
        }
    }
    for key in &container.radius.keys {
        check_size_key(&prefix, "radius", key, CONTAINER_HINT, errors);
    }
    for child in &container.items {
        check_item(scene, child, index_counter, errors);
    }
}

/// Checks the output size and frame rate against their allowed ranges.
fn check_output(output: &Output, errors: &mut ErrorList) {
    let ranges = [
        ("width", output.width, MAX_SIZE),
        ("height", output.height, MAX_SIZE),
        ("fps", output.fps, MAX_FPS),
    ];
    for (field, value, max) in ranges {
        if value == 0 || value > max {
            errors.push(ContractError::new(
                "INPUT_OUTPUT",
                format!("output {field} is {value}, but it must be from 1 to {max}"),
                OUTPUT_HINT,
            ));
        }
    }
}

/// The place an item's error reports: the scene's id and the item's place in
/// the scene, since the scene's line is not known at this stage.
fn item_prefix(scene: &Scene, index: usize, type_name: &str) -> String {
    format!("scene \"{}\" item {index} ({type_name}): ", scene.id)
}

/// Checks one keyframe of a size: the value is finite and zero or more.
fn check_size_key(
    prefix: &str,
    name: &str,
    key: &crate::track::Key,
    hint: &str,
    errors: &mut ErrorList,
) {
    if !key.value.is_finite() {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!("{prefix}property {name} is not a finite number"),
            FINITE_HINT,
        ));
    } else if key.value < 0.0 {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!(
                "{prefix}property {name} is {}, but sizes are zero or more",
                key.value
            ),
            hint,
        ));
    }
}

/// Checks a rectangle: it needs a fill or a stroke, its sizes hold zero or
/// more at every keyframe, and its stroke width is greater than zero.
fn check_rect(scene: &Scene, index: usize, rect: &Rect, errors: &mut ErrorList) {
    let prefix = item_prefix(scene, index, "rect");
    check_motion(&rect.motion, &prefix, errors);
    for (name, track) in [("w", &rect.w), ("h", &rect.h), ("radius", &rect.radius)] {
        for key in &track.keys {
            check_size_key(&prefix, name, key, RECT_HINT, errors);
        }
    }
    if rect.fill.is_none() && rect.stroke.is_none() {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!("{prefix}the rect has neither a fill nor a stroke"),
            RECT_HINT,
        ));
    }
    if let Some(stroke) = &rect.stroke {
        check_stroke(&prefix, stroke, errors);
    }
}

/// Checks a text: its size, line height and wrap width, when set, are
/// greater than zero.
fn check_text(scene: &Scene, index: usize, text: &Text, errors: &mut ErrorList) {
    let prefix = item_prefix(scene, index, "text");
    check_motion(&text.motion, &prefix, errors);
    // The line height defaults to 1.2 times the size at resolve time, so a
    // broken size already explains a broken default line height: the size is
    // the one problem reported, and the line height is checked only when the
    // size itself is drawable.
    if !text.size.is_finite() {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!("{prefix}property size is not a finite number"),
            FINITE_HINT,
        ));
    } else if text.size <= 0.0 {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!(
                "{prefix}property size is {}, but it must be greater than zero",
                text.size
            ),
            TEXT_HINT,
        ));
    } else if !text.line_height.is_finite() {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!("{prefix}property line_height is not a finite number"),
            FINITE_HINT,
        ));
    } else if text.line_height <= 0.0 {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!(
                "{prefix}property line_height is {}, but it must be greater than zero",
                text.line_height
            ),
            TEXT_HINT,
        ));
    }
    if let Some(wrap_width) = text.wrap_width {
        if !wrap_width.is_finite() {
            errors.push(ContractError::new(
                "INPUT_ITEM_GEOMETRY",
                format!("{prefix}property wrap_width is not a finite number"),
                FINITE_HINT,
            ));
        } else if wrap_width <= 0.0 {
            errors.push(ContractError::new(
                "INPUT_ITEM_GEOMETRY",
                format!(
                    "{prefix}property wrap_width is {}, but it must be greater than zero",
                    wrap_width
                ),
                TEXT_HINT,
            ));
        }
    }
}

/// Checks an image: it needs a size to draw from, and every size it names is
/// zero or more at every keyframe. The size the file leaves unset follows
/// from the image's pixel aspect at plan time; the image itself is loaded by
/// the binary, which reports a missing or unreadable file.
fn check_image(scene: &Scene, index: usize, image: &Image, errors: &mut ErrorList) {
    let prefix = item_prefix(scene, index, "image");
    check_motion(&image.motion, &prefix, errors);
    if image.w.is_none() && image.h.is_none() {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!("{prefix}the image has neither a w nor an h"),
            IMAGE_HINT,
        ));
    }
    for (name, track) in [("w", &image.w), ("h", &image.h)] {
        let Some(track) = track else { continue };
        for key in &track.keys {
            check_size_key(&prefix, name, key, IMAGE_HINT, errors);
        }
    }
}

/// Checks a terminal window: its font size and line height are greater
/// than zero, the blink period and the session start are zero or more, and
/// every size it names is zero or more at every keyframe. The session file
/// itself is checked by the binary, which reads it.
fn check_terminal(scene: &Scene, index: usize, terminal: &Terminal, errors: &mut ErrorList) {
    let prefix = item_prefix(scene, index, "terminal");
    check_motion(&terminal.motion, &prefix, errors);
    if !terminal.size.is_finite() {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!("{prefix}property size is not a finite number"),
            FINITE_HINT,
        ));
    } else if terminal.size <= 0.0 {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!(
                "{prefix}property size is {}, but it must be greater than zero",
                terminal.size
            ),
            TERMINAL_HINT,
        ));
    } else if !terminal.line_height.is_finite() {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!("{prefix}property line_height is not a finite number"),
            FINITE_HINT,
        ));
    } else if terminal.line_height <= 0.0 {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!(
                "{prefix}property line_height is {}, but it must be greater than zero",
                terminal.line_height
            ),
            TERMINAL_HINT,
        ));
    }
    if !terminal.cursor_blink.is_finite() || terminal.cursor_blink < 0.0 {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!(
                "{prefix}property cursor_blink is {}, but it is a period of zero or more seconds",
                terminal.cursor_blink
            ),
            TERMINAL_HINT,
        ));
    }
    if !terminal.start.is_finite() || terminal.start < 0.0 {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!(
                "{prefix}property start is {}, but it is a number of seconds from zero",
                terminal.start
            ),
            TERMINAL_HINT,
        ));
    }
    for (name, track) in [
        ("w", &terminal.w),
        ("h", &terminal.h),
        ("radius", &terminal.radius),
    ] {
        for key in &track.keys {
            check_size_key(&prefix, name, key, TERMINAL_HINT, errors);
        }
    }
}

/// Checks a chart: its label size is greater than zero, every reveal
/// keyframe is a fraction from 0 to 1, and every size it names is zero or
/// more at every keyframe. The spec file itself is checked by the binary,
/// which reads it.
fn check_chart(scene: &Scene, index: usize, chart: &Chart, errors: &mut ErrorList) {
    let prefix = item_prefix(scene, index, "chart");
    check_motion(&chart.motion, &prefix, errors);
    if !chart.size.is_finite() {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!("{prefix}property size is not a finite number"),
            FINITE_HINT,
        ));
    } else if chart.size <= 0.0 {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!(
                "{prefix}property size is {}, but it must be greater than zero",
                chart.size
            ),
            CHART_HINT,
        ));
    }
    for key in &chart.reveal.keys {
        if !key.value.is_finite() {
            errors.push(ContractError::new(
                "INPUT_ITEM_GEOMETRY",
                format!("{prefix}property reveal is not a finite number"),
                FINITE_HINT,
            ));
        } else if !(0.0..=1.0).contains(&key.value) {
            errors.push(ContractError::new(
                "INPUT_ITEM_GEOMETRY",
                format!(
                    "{prefix}property reveal is {}, but it is a fraction from 0 to 1",
                    key.value
                ),
                CHART_HINT,
            ));
        }
    }
    for (name, track) in [("w", &chart.w), ("h", &chart.h)] {
        for key in &track.keys {
            check_size_key(&prefix, name, key, CHART_HINT, errors);
        }
    }
}

/// Checks a stroke's width is a finite number greater than zero.
fn check_stroke(prefix: &str, stroke: &Stroke, errors: &mut ErrorList) {
    if !stroke.width.is_finite() {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!("{prefix}stroke width is not a finite number"),
            FINITE_HINT,
        ));
    } else if stroke.width <= 0.0 {
        errors.push(ContractError::new(
            "INPUT_ITEM_GEOMETRY",
            format!(
                "{prefix}stroke width is {}, but it must be greater than zero",
                stroke.width
            ),
            RECT_HINT,
        ));
    }
}

/// Checks every keyframe value of the motion's tracks is a finite number.
fn check_motion(motion: &Motion, prefix: &str, errors: &mut ErrorList) {
    for (name, track) in [
        ("x", &motion.x),
        ("y", &motion.y),
        ("opacity", &motion.opacity),
        ("scale", &motion.scale),
        ("rotation", &motion.rotation),
    ] {
        check_finite(name, track, prefix, errors);
    }
}

/// Checks every keyframe value of a track is a finite number.
fn check_finite(name: &str, track: &Track, prefix: &str, errors: &mut ErrorList) {
    for key in &track.keys {
        if !key.value.is_finite() {
            errors.push(ContractError::new(
                "INPUT_ITEM_GEOMETRY",
                format!("{prefix}property {name} is not a finite number"),
                FINITE_HINT,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use crate::ease::Ease;
    use crate::resolved::{Fill, resolve};
    use crate::track::{Key, Unit};
    use crate::value::Anchor;
    use crate::{error, raw::RawTimeline};

    fn timeline(text: &str) -> Timeline {
        let raw: RawTimeline = error::parse(text).unwrap();
        resolve(&raw, text).unwrap()
    }

    fn with_output(width: u32, height: u32, fps: u32) -> Timeline {
        timeline(&format!(
            "[output]\nwidth = {width}\nheight = {height}\nfps = {fps}\n[[scenes]]\nid = \"a\"\nduration = 1.0\n"
        ))
    }

    fn with_item(item: &str) -> Timeline {
        timeline(&format!(
            "[output]\nwidth = 100\nheight = 100\nfps = 30\n[fonts]\nsans = \"a.ttf\"\n[[scenes]]\nid = \"a\"\nduration = 1.0\n{item}"
        ))
    }

    /// The same, with a scene long enough for keys at any `t` up to 2.0.
    fn with_item_long(item: &str) -> Timeline {
        timeline(&format!(
            "[output]\nwidth = 100\nheight = 100\nfps = 30\n[fonts]\nsans = \"a.ttf\"\n[[scenes]]\nid = \"a\"\nduration = 2.0\n{item}"
        ))
    }

    fn codes(errors: agent_contract::ErrorList) -> Vec<String> {
        errors.0.into_iter().map(|e| e.code).collect()
    }

    /// A hand-built timeline: one rect whose `h` holds `h_value`. A model
    /// like this never comes from a file — parse and resolve would reject or
    /// repair it — so it pins what validate alone catches.
    fn built_timeline(h_value: f64) -> Timeline {
        Timeline {
            output: Output {
                width: 100,
                height: 100,
                fps: 30,
            },
            scenes: vec![Scene {
                id: "a".to_owned(),
                start: 0.0,
                duration: 1.0,
                background: None,
                items: vec![Item::Rect(Box::new(Rect {
                    motion: Motion {
                        x: Track::constant(0.0),
                        y: Track::constant(0.0),
                        opacity: Track::constant(1.0),
                        scale: Track::constant(1.0),
                        rotation: Track::constant(0.0),
                        anchor: Anchor::TopLeft,
                    },
                    w: Track::constant(10.0),
                    h: Track {
                        unit: Unit::Pixels,
                        keys: vec![Key {
                            t: 0.0,
                            value: h_value,
                            ease: Ease::Linear,
                        }],
                    },
                    radius: Track::constant(0.0),
                    fill: Some(Fill::Solid(Color::opaque(0, 0, 0))),
                    stroke: None,
                }))],
            }],
        }
    }

    #[test]
    fn a_minimal_timeline_is_valid() {
        assert_eq!(validate(&with_output(100, 100, 30)), Ok(()));
    }

    #[test]
    fn the_output_must_have_a_size_and_a_frame_rate() {
        assert_eq!(
            codes(validate(&with_output(0, 100, 30)).unwrap_err()),
            ["INPUT_OUTPUT"]
        );
        assert_eq!(
            codes(validate(&with_output(100, 0, 30)).unwrap_err()),
            ["INPUT_OUTPUT"]
        );
        assert_eq!(
            codes(validate(&with_output(9000, 100, 30)).unwrap_err()),
            ["INPUT_OUTPUT"]
        );
        assert_eq!(
            codes(validate(&with_output(100, 100, 0)).unwrap_err()),
            ["INPUT_OUTPUT"]
        );
        assert_eq!(
            codes(validate(&with_output(100, 100, 241)).unwrap_err()),
            ["INPUT_OUTPUT"]
        );
        assert!(validate(&with_output(100, 100, 240)).is_ok());
    }

    #[test]
    fn a_timeline_without_scenes_is_invalid() {
        // A file without scenes cannot reach this stage: parse refuses it, so
        // the model is built directly, the way an embedder would.
        let tl = Timeline {
            output: crate::raw::Output {
                width: 100,
                height: 100,
                fps: 30,
            },
            scenes: Vec::new(),
        };
        let errors = validate(&tl).unwrap_err();
        assert!(
            errors.0[0].message.contains("no scenes"),
            "{}",
            errors.0[0].message
        );
        assert_eq!(codes(errors), ["INPUT_OUTPUT"]);
    }

    #[test]
    fn a_rect_needs_a_fill_or_a_stroke() {
        let item = "[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\n";
        assert_eq!(
            codes(validate(&with_item(item)).unwrap_err()),
            ["INPUT_ITEM_GEOMETRY"]
        );
    }

    #[test]
    fn a_negative_size_is_invalid() {
        let item =
            "[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = -10\nh = 10\nfill = \"#fff\"\n";
        assert_eq!(
            codes(validate(&with_item(item)).unwrap_err()),
            ["INPUT_ITEM_GEOMETRY"]
        );
    }

    #[test]
    fn a_zero_stroke_width_is_invalid() {
        let item = "[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nstroke = { color = \"#fff\", width = 0 }\n";
        assert_eq!(
            codes(validate(&with_item(item)).unwrap_err()),
            ["INPUT_ITEM_GEOMETRY"]
        );
    }

    #[test]
    fn a_text_needs_a_positive_size() {
        let item = "[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 0\ncolor = \"#fff\"\nx = 0\ny = 0\n";
        assert_eq!(
            codes(validate(&with_item(item)).unwrap_err()),
            ["INPUT_ITEM_GEOMETRY"]
        );
    }

    #[test]
    fn a_percent_width_may_be_zero_until_planned() {
        let item = "[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = \"10%\"\nh = \"10%\"\nfill = \"#fff\"\n";
        assert_eq!(validate(&with_item(item)), Ok(()));
    }

    #[test]
    fn a_negative_keyframed_value_is_invalid_at_every_key() {
        // The scene lasts 2.0 s so the key at t = 1.0 lies inside it; resolve
        // rejects out-of-scene keys before validate runs.
        let item = "[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = 10\nh = 10\nfill = \"#fff\"\n[[scenes.items.keys]]\nt = 0.0\nh = 10\n[[scenes.items.keys]]\nt = 1.0\nh = -1\n";
        assert_eq!(
            codes(validate(&with_item_long(item)).unwrap_err()),
            ["INPUT_ITEM_GEOMETRY"]
        );
    }

    #[test]
    fn every_problem_is_reported() {
        let item = "[[scenes.items]]\ntype = \"rect\"\nx = 0\ny = 0\nw = -1\nh = 1\n[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = -5\ncolor = \"#fff\"\nx = 0\ny = 0\n";
        assert_eq!(codes(validate(&with_item(item)).unwrap_err()).len(), 3);
    }

    #[test]
    fn a_non_finite_wrap_width_is_invalid() {
        let item = "[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\nwrap_width = nan\n";
        let errors = validate(&with_item(item)).unwrap_err();
        assert!(
            errors.0[0].message.contains("wrap_width"),
            "{}",
            errors.0[0].message
        );
        assert_eq!(errors.0[0].hint, "use a finite number");
        assert_eq!(codes(errors), ["INPUT_ITEM_GEOMETRY"]);
    }

    #[test]
    fn a_line_height_must_be_positive() {
        for line_height in ["0", "-3"] {
            let item = format!(
                "[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\nline_height = {line_height}\ncolor = \"#fff\"\nx = 0\ny = 0\n"
            );
            let errors = validate(&with_item(&item)).unwrap_err();
            assert_eq!(codes(errors.clone()), ["INPUT_ITEM_GEOMETRY"]);
            assert!(
                errors.0[0].message.contains("line_height"),
                "{}",
                errors.0[0].message
            );
        }
    }

    #[test]
    fn a_broken_size_reports_once_even_with_a_broken_line_height() {
        // The line height defaults to 1.2 times the size at resolve time, so
        // the size is the one root cause reported; the line height is only
        // judged once the size itself is drawable.
        let item = "[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = -5\nline_height = -3\ncolor = \"#fff\"\nx = 0\ny = 0\n";
        let errors = validate(&with_item(item)).unwrap_err();
        assert_eq!(errors.0.len(), 1, "{:?}", errors.0);
        assert!(
            errors.0[0].message.contains("size"),
            "{}",
            errors.0[0].message
        );
    }

    #[test]
    fn a_zero_wrap_width_is_invalid() {
        let item = "[[scenes.items]]\ntype = \"text\"\ntext = \"a\"\nfont = \"sans\"\nsize = 10\ncolor = \"#fff\"\nx = 0\ny = 0\nwrap_width = 0\n";
        let errors = validate(&with_item(item)).unwrap_err();
        assert_eq!(codes(errors.clone()), ["INPUT_ITEM_GEOMETRY"]);
        assert!(
            errors.0[0].message.contains("wrap_width"),
            "{}",
            errors.0[0].message
        );
    }

    #[test]
    fn a_non_finite_key_value_in_a_built_timeline_is_invalid() {
        let errors = validate(&built_timeline(f64::NAN)).unwrap_err();
        assert_eq!(codes(errors), ["INPUT_ITEM_GEOMETRY"]);
    }

    #[test]
    fn an_image_with_a_size_is_valid() {
        let item =
            "[[scenes.items]]\ntype = \"image\"\npath = \"img/logo.png\"\nx = 0\ny = 0\nh = 48\n";
        assert_eq!(validate(&with_item(item)), Ok(()));
    }

    #[test]
    fn an_image_needs_a_size() {
        let item = "[[scenes.items]]\ntype = \"image\"\npath = \"img/logo.png\"\nx = 0\ny = 0\n";
        let errors = validate(&with_item(item)).unwrap_err();
        assert!(
            errors.0[0].message.contains("neither a w nor an h"),
            "{}",
            errors.0[0].message
        );
        assert_eq!(errors.0[0].hint, IMAGE_HINT);
        assert_eq!(codes(errors), ["INPUT_ITEM_GEOMETRY"]);
    }

    #[test]
    fn a_negative_image_size_is_invalid() {
        let item = "[[scenes.items]]\ntype = \"image\"\npath = \"img/logo.png\"\nx = 0\ny = 0\nw = -10\nh = 10\n";
        let errors = validate(&with_item(item)).unwrap_err();
        assert!(errors.0[0].message.contains('w'), "{}", errors.0[0].message);
        assert_eq!(codes(errors), ["INPUT_ITEM_GEOMETRY"]);
    }

    // The container tests (design 12.3): the geometry of the container
    // itself, and its children validated as items of the scene.
    fn with_row(extra: &str, children: &str) -> Timeline {
        with_item(&format!(
            "[[scenes.items]]\ntype = \"row\"\nx = 0\ny = 0\n{extra}{children}"
        ))
    }

    fn rect_child(extra: &str) -> String {
        format!("[[scenes.items.items]]\ntype = \"rect\"\nw = 10\nh = 10\nfill = \"#fff\"\n{extra}")
    }

    #[test]
    fn a_container_with_a_child_is_valid() {
        assert_eq!(validate(&with_row("", &rect_child(""))), Ok(()));
    }

    #[test]
    fn a_negative_gap_is_invalid() {
        let errors = validate(&with_row("gap = -4\n", &rect_child(""))).unwrap_err();
        assert!(
            errors.0[0].message.contains("gap"),
            "{}",
            errors.0[0].message
        );
        assert_eq!(codes(errors), ["INPUT_ITEM_GEOMETRY"]);
        // A non-finite gap is the same kind of problem.
        let errors = validate(&with_row("gap = nan\n", &rect_child(""))).unwrap_err();
        assert_eq!(codes(errors), ["INPUT_ITEM_GEOMETRY"]);
    }

    #[test]
    fn a_negative_padding_side_is_invalid() {
        // A negative horizontal side pads two sides negatively, so [1, -2]
        // reports both; the kind of every report is the same.
        for padding in ["[1, -2]", "[1, 2, 3, -4]", "nan"] {
            let errors = validate(&with_row(
                &format!("padding = {padding}\n"),
                &rect_child(""),
            ))
            .unwrap_err();
            assert!(
                errors.0.iter().all(|e| e.code == "INPUT_ITEM_GEOMETRY"),
                "{padding}: {:?}",
                errors.0
            );
            assert!(
                errors.0[0].message.contains("padding"),
                "{}",
                errors.0[0].message
            );
        }
    }

    #[test]
    fn a_negative_container_size_or_radius_is_invalid() {
        for extra in ["w = -10\n", "h = -10\n", "radius = -1\n"] {
            let errors = validate(&with_row(extra, &rect_child(""))).unwrap_err();
            assert_eq!(codes(errors), ["INPUT_ITEM_GEOMETRY"], "{extra}");
        }
    }

    #[test]
    fn the_children_of_a_container_are_validated() {
        // A rectangle child without a fill or a stroke is reported, at its
        // depth-first place in the scene: the row is item 0, the child 1.
        let children = "[[scenes.items.items]]\ntype = \"rect\"\nw = 10\nh = 10\n";
        let errors = validate(&with_row("", children)).unwrap_err();
        assert!(
            errors.0[0].message.contains("item 1"),
            "{}",
            errors.0[0].message
        );
        assert_eq!(codes(errors), ["INPUT_ITEM_GEOMETRY"]);
    }

    #[test]
    fn a_broken_child_deep_in_a_container_is_reported() {
        let children = "[[scenes.items.items]]\ntype = \"column\"\n[[scenes.items.items.items]]\ntype = \"rect\"\nw = -5\nh = 1\nfill = \"#fff\"\n";
        let errors = validate(&with_row("", children)).unwrap_err();
        assert!(
            errors.0[0].message.contains("item 2"),
            "{}",
            errors.0[0].message
        );
        assert!(
            errors.0[0].message.contains("rect"),
            "{}",
            errors.0[0].message
        );
        assert_eq!(codes(errors), ["INPUT_ITEM_GEOMETRY"]);
    }
}
