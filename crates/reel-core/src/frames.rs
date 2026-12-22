//! The frames of the whole video, in order: the schedule an encoder is fed.
//!
//! [`Frames`] says which moments the video is made of and which scene each
//! moment belongs to; [`render_at`] plans and draws one of them. Both are
//! pure: the adapter rasterizes the slots — sequentially or across threads —
//! and feeds the pixels to its encoder, in order. No input or output here.

use crate::plan::{ImageSizes, LayoutError, plan_with};
use crate::raster::Renderer;
use crate::resolved::Timeline;
use tiny_skia::Pixmap;

/// One frame of the video: where it falls in the running order, the moment
/// it shows (seconds from the start of the video), and the scene that covers
/// that moment, by its place in the timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameSlot {
    pub index: u64,
    pub time: f64,
    pub scene: usize,
}

/// The scene that covers `time`, by its place in the timeline, or `None`
/// when the moment is outside the video. The one scene lookup: the planner
/// and the frame schedule both use it, so a segment's frames can never be
/// assigned to a scene the planner would not plan them with.
pub fn scene_index_at(timeline: &Timeline, time: f64) -> Option<usize> {
    timeline
        .scenes
        .iter()
        .position(|scene| time >= scene.start && time < scene.start + scene.duration)
}

/// The schedule of frames the encoder receives: one slot per frame of the
/// whole video, at the moments the timeline's duration and frame rate fix.
///
/// The count is `round(duration × fps)`, never below one — a scene shorter
/// than half a frame may own no frame, but the video always has at least
/// one. A frame's moment is `index / fps`, which always lies inside the
/// video, so planning a slot never answers nothing.
#[derive(Debug, Clone)]
pub struct Frames<'a> {
    timeline: &'a Timeline,
    fps: u32,
    count: u64,
    cursor: u64,
}

impl<'a> Frames<'a> {
    /// The schedule of `timeline`'s video.
    pub fn new(timeline: &'a Timeline) -> Self {
        let fps = timeline.output.fps;
        let duration = timeline.duration();
        let count = ((duration * f64::from(fps)).round() as u64).max(1);
        Self {
            timeline,
            fps,
            count,
            cursor: 0,
        }
    }

    /// The frame rate the schedule runs at, from the timeline's `[output]`.
    pub fn fps(&self) -> u32 {
        self.fps
    }

    /// How many frames the video holds. Unlike [`Iterator::count`], this
    /// consumes nothing.
    pub fn len(&self) -> u64 {
        self.count
    }

    /// Whether the schedule has no frames. It never has: the count is at
    /// least one, whatever the timeline's duration.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

impl Iterator for Frames<'_> {
    type Item = FrameSlot;

    fn next(&mut self) -> Option<FrameSlot> {
        if self.cursor >= self.count {
            return None;
        }
        let index = self.cursor;
        self.cursor += 1;
        let time = index as f64 / f64::from(self.fps);
        let scene = scene_index_at(self.timeline, time)
            .expect("a scheduled frame's moment always lies inside the video");
        Some(FrameSlot { index, time, scene })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = (self.count - self.cursor).min(usize::MAX as u64) as usize;
        (left, Some(left))
    }
}

/// Plans and draws the frame at `time`: [`plan_with`] and
/// [`Renderer::render`] in one call, the unit of work one render thread
/// runs. The time must be one the [`Frames`] schedule produces — a moment
/// inside the video — so the impossible `None` of [`plan_with`] panics with
/// a message, the way the contact sheet answers a tile time outside the
/// video.
pub fn render_at(
    timeline: &Timeline,
    time: f64,
    scale: f64,
    images: &dyn ImageSizes,
    renderer: &mut Renderer,
) -> Result<Pixmap, LayoutError> {
    match plan_with(timeline, time, scale, images, renderer)? {
        Some(plan) => Ok(renderer.render(&plan)),
        None => panic!(
            "the frame at {time} is outside the video, which lasts {} s: \
             render_at takes the moments the Frames schedule produces",
            timeline.duration()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use crate::error;
    use crate::plan::NoImages;
    use crate::raw::RawTimeline;
    use crate::resolved::{Timeline, resolve};

    /// Two scenes, 3 s and 2 s, at 30 fps: 150 frames on the grid, the
    /// boundary at frame 90.
    const TWO_SCENES: &str = r##"
[output]
width = 2
height = 2
fps = 30

[[scenes]]
id = "a"
duration = 3.0
background = "#ff0000"

[[scenes]]
id = "b"
duration = 2.0
background = "#00ff00"
"##;

    fn resolved(text: &str) -> Timeline {
        let raw: RawTimeline = error::parse(text).unwrap();
        resolve(&raw, text).unwrap()
    }

    #[test]
    fn the_schedule_covers_the_whole_grid() {
        let timeline = resolved(TWO_SCENES);
        let frames = Frames::new(&timeline);
        assert_eq!(frames.len(), 150);
        assert!(!frames.is_empty());
        assert_eq!(frames.fps(), 30);
        let slots: Vec<FrameSlot> = frames.collect();
        assert_eq!(slots.len(), 150);
        assert_eq!(
            slots[0],
            FrameSlot {
                index: 0,
                time: 0.0,
                scene: 0
            }
        );
        // The last moment of the grid is a frame below the video's length.
        assert_eq!(slots[149].index, 149);
        assert!((slots[149].time - 149.0 / 30.0).abs() < 1e-12);
        // The boundary is half-open: 89/30 belongs to the first scene,
        // 90/30 = 3.0 exactly to the second.
        assert_eq!(slots[89].scene, 0);
        assert_eq!(slots[90].scene, 1);
        assert!((slots[90].time - 3.0).abs() < 1e-12);
        assert_eq!(slots[149].scene, 1);
    }

    #[test]
    fn a_video_shorter_than_half_a_frame_still_has_one() {
        const SHORT: &str = r##"
[output]
width = 2
height = 2
fps = 1

[[scenes]]
id = "a"
duration = 0.4
background = "#ff0000"

[[scenes]]
id = "b"
duration = 0.1
background = "#00ff00"
"##;
        let timeline = resolved(SHORT);
        let frames = Frames::new(&timeline);
        // round(0.5) is 1, never fewer: the video shows one frame, the
        // first scene's, and the scene after it owns no frame at all.
        assert_eq!(frames.len(), 1);
        let slot = frames.into_iter().next().unwrap();
        assert_eq!(slot.time, 0.0);
        assert_eq!(slot.scene, 0);
        assert_eq!(timeline.scenes[1].id, "b");
    }

    #[test]
    fn the_schedule_and_the_planner_never_disagree() {
        let timeline = resolved(TWO_SCENES);
        for slot in Frames::new(&timeline) {
            let scene = scene_index_at(&timeline, slot.time).unwrap();
            assert_eq!(scene, slot.scene);
            let plan = crate::plan::plan(&timeline, slot.time, 1.0).unwrap();
            assert_eq!(plan.scene, timeline.scenes[slot.scene].id);
        }
    }

    #[test]
    fn a_moment_outside_the_video_has_no_scene() {
        let timeline = resolved(TWO_SCENES);
        assert_eq!(scene_index_at(&timeline, -0.1), None);
        assert_eq!(scene_index_at(&timeline, 5.0), None);
        assert_eq!(scene_index_at(&timeline, 5.1), None);
    }

    #[test]
    fn render_at_draws_the_slot() {
        let timeline = resolved(TWO_SCENES);
        let mut renderer = Renderer::new(Vec::new()).expect("no fonts, no failures");
        let pixmap = render_at(&timeline, 0.5, 1.0, &NoImages, &mut renderer).unwrap();
        assert_eq!((pixmap.width(), pixmap.height()), (2, 2));
        // The first scene's background fills the frame.
        let pixel = pixmap.pixel(0, 0).unwrap();
        let straight = pixel.demultiply();
        assert_eq!(
            (straight.red(), straight.green(), straight.blue()),
            (255, 0, 0)
        );
        // The second scene's moment draws the second background.
        let pixmap = render_at(&timeline, 4.0, 1.0, &NoImages, &mut renderer).unwrap();
        let pixel = pixmap.pixel(1, 1).unwrap().demultiply();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (0, 255, 0));
    }

    #[test]
    #[should_panic(expected = "outside the video")]
    fn render_at_refuses_a_time_no_slot_holds() {
        let timeline = resolved(TWO_SCENES);
        let mut renderer = Renderer::new(Vec::new()).expect("no fonts, no failures");
        let _ = render_at(&timeline, 99.0, 1.0, &NoImages, &mut renderer);
    }

    /// The adapter moves renderers across threads, one per render thread:
    /// the type must be `Send`.
    #[test]
    fn the_renderer_crosses_threads() {
        fn assert_send<T: Send>() {}
        assert_send::<Renderer>();
        assert_send::<FrameSlot>();
        assert_send::<crate::plan::FramePlan>();
        assert_send::<Color>();
    }
}
