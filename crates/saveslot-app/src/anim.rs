//! SaveSlot's pixel-art animations (ADR-057): loading, connecting, saving, saved, syncing, empty,
//! error and the splash.
//!
//! GPUI cannot play the CSS animation of the source SVGs (`packaging/icons/saveslot-anim-*.svg`),
//! so `scripts/make-animations.py` bakes each one into a sheet of its distinct frames plus a
//! timeline ([`frames`]). An element here shows one frame of a sheet, and a small per-element
//! player moves it on with a timer that wakes only when the picture changes, never every frame.
//! Reduce motion (`App::reduce_motion`, a setting) shows the still frame and starts no timer.

mod frames;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{
    App, Context, ElementId, Image, ImageFormat, IntoElement, ObjectFit, ParentElement as _,
    RenderOnce, Styled as _, StyledImage as _, Task, Window, div, img, px,
};

/// One step of a timeline: which frame of the sheet, and for how many milliseconds. A step of
/// 0 ms ends a timeline that does not loop: its frame stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Step(u16, u32);

/// The frames of one animation drawn for one theme at one display scale, in a grid of `cols`
/// columns. The PNG is drawn at twice `scale`, so it stays sharp on high-density screens.
struct Sheet {
    dark: bool,
    scale: u8,
    cols: u16,
    png: &'static [u8],
}

/// One animation: its art size (in art pixels), frames and timeline.
struct Spec {
    width: u16,
    height: u16,
    frames: u16,
    /// The picture with reduce motion on (the SVG's own `prefers-reduced-motion` rule).
    still: u16,
    /// Played once from the start.
    intro: &'static [Step],
    /// Played after the intro, forever. Empty for an animation that plays once.
    looped: &'static [Step],
    sheets: &'static [Sheet],
}

impl Spec {
    fn len(&self) -> usize {
        self.intro.len() + self.looped.len()
    }

    fn step(&self, i: usize) -> Option<Step> {
        match i.checked_sub(self.intro.len()) {
            None => self.intro.get(i).copied(),
            Some(j) => self.looped.get(j).copied(),
        }
    }

    /// The step after `i`: the next one, the start of the loop after the last, or `None` once a
    /// timeline without a loop has ended (its last frame stays).
    fn next(&self, i: usize) -> Option<usize> {
        if i + 1 < self.len() {
            Some(i + 1)
        } else if self.looped.is_empty() {
            None
        } else {
            Some(self.intro.len())
        }
    }

    fn frame(&self, step: usize) -> u16 {
        self.step(step).map_or(self.still, |s| s.0)
    }

    /// The sheet for this theme at `scale`, or the nearest scale baked for it (blurrier, but never
    /// missing).
    fn sheet(&self, dark: bool, scale: u8) -> Option<&'static Sheet> {
        self.sheets
            .iter()
            .filter(|s| s.dark == dark)
            .min_by_key(|s| (s.scale as i16 - scale as i16).abs())
    }
}

/// Which animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Art {
    /// A view or a query is being read: the cursor steps through the slots.
    Loading,
    /// Opening or restoring a connection: signal bars fill beside the slots.
    Connecting,
    /// Nothing to show: a dashed, empty slot.
    Empty,
    /// Something failed: the slots shake once and show a warning badge.
    Error,
    /// Changes are being written: a block drops into the slot.
    Saving,
    /// Changes were written: a check is drawn on the slots. Plays once.
    Saved,
    /// Data moves between two places: a block arcs from one stack to the other.
    Syncing,
    /// The logo spelling out "SAVE SLOT", then "PRESS START".
    Splash,
}

impl Art {
    fn spec(self) -> &'static Spec {
        match self {
            Art::Loading => &frames::LOADING,
            Art::Connecting => &frames::CONNECTING,
            Art::Empty => &frames::EMPTY,
            Art::Error => &frames::ERROR,
            Art::Saving => &frames::SAVING,
            Art::Saved => &frames::SAVED,
            Art::Syncing => &frames::SYNCING,
            Art::Splash => &frames::SPLASH,
        }
    }

    /// How long the intro (or the whole of a play-once animation) takes.
    pub fn intro_duration(self) -> Duration {
        let ms: u32 = self.spec().intro.iter().map(|s| s.1).sum();
        Duration::from_millis(ms.into())
    }
}

thread_local! {
    /// Decoded once per sheet: GPUI caches the image by the id it gets from its bytes, but building
    /// that id means hashing the bytes, which a frame change should not repeat.
    static IMAGES: RefCell<HashMap<usize, Arc<Image>>> = RefCell::new(HashMap::new());
}

fn sheet_image(sheet: &'static Sheet) -> Arc<Image> {
    IMAGES.with(|images| {
        images
            .borrow_mut()
            .entry(sheet.png.as_ptr() as usize)
            .or_insert_with(|| Arc::new(Image::from_bytes(ImageFormat::Png, sheet.png.to_vec())))
            .clone()
    })
}

/// Moves one element's animation on: sleeps until the picture changes, then redraws.
struct Player {
    step: usize,
    _task: Task<()>,
}

impl Player {
    fn new(spec: &'static Spec, cx: &mut Context<Self>) -> Self {
        let task = cx.spawn(async move |this, cx| {
            let mut step = 0;
            while let Some(Step(_, ms)) = spec.step(step) {
                cx.background_executor()
                    .timer(Duration::from_millis(ms.into()))
                    .await;
                let Some(next) = spec.next(step) else { break };
                step = next;
                let alive = this.update(cx, |p, cx| {
                    p.step = step;
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            step: 0,
            _task: task,
        }
    }
}

/// An animation, `scale` device-independent pixels per art pixel (1 and 2 for the small ones, 4 for
/// the splash: the sizes they are baked at, which stay sharp). `id` names the element; the same id
/// keeps playing where it is, a new one starts over (use a new id to replay a play-once animation).
#[derive(IntoElement)]
pub struct PixelArt {
    id: ElementId,
    art: Art,
    scale: u8,
}

pub fn art(id: impl Into<ElementId>, art: Art, scale: u8) -> PixelArt {
    PixelArt {
        id: id.into(),
        art,
        scale,
    }
}

impl RenderOnce for PixelArt {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let spec = self.art.spec();
        let frame = if cx.reduce_motion() {
            spec.still
        } else {
            let player = window.use_keyed_state(self.id, cx, |_, cx| Player::new(spec, cx));
            spec.frame(player.read(cx).step)
        };
        let scale = f32::from(self.scale);
        let (w, h) = (
            px(f32::from(spec.width) * scale),
            px(f32::from(spec.height) * scale),
        );
        let frame_box = div().flex_shrink_0().w(w).h(h);
        let Some(sheet) = spec.sheet(crate::theme::is_dark(cx), self.scale) else {
            return frame_box;
        };
        let cols = sheet.cols.max(1);
        let rows = spec.frames.div_ceil(cols);
        let (col, row) = (f32::from(frame % cols), f32::from(frame / cols));
        frame_box.relative().overflow_hidden().child(
            img(sheet_image(sheet))
                .object_fit(ObjectFit::Fill)
                .absolute()
                .left(-w * col)
                .top(-h * row)
                .w(w * f32::from(cols))
                .h(h * f32::from(rows)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Art; 8] = [
        Art::Loading,
        Art::Connecting,
        Art::Empty,
        Art::Error,
        Art::Saving,
        Art::Saved,
        Art::Syncing,
        Art::Splash,
    ];

    #[test]
    fn every_animation_has_frames_for_both_themes_and_valid_steps() {
        for a in ALL {
            let s = a.spec();
            assert!(s.len() > 0, "{a:?}");
            assert!(s.still < s.frames, "{a:?}");
            for i in 0..s.len() {
                let st = s.step(i).expect("every index below len is a step");
                assert!(st.0 < s.frames, "{a:?} step {i}");
            }
            for dark in [false, true] {
                let sheet = s.sheet(dark, 1).expect("a sheet per theme");
                let image = image_size(sheet.png);
                let rows = u32::from(s.frames.div_ceil(sheet.cols));
                let px = u32::from(sheet.scale) * 2;
                assert_eq!(
                    image,
                    (
                        u32::from(sheet.cols) * u32::from(s.width) * px,
                        rows * u32::from(s.height) * px
                    ),
                    "{a:?} sheet size"
                );
            }
        }
    }

    /// Width and height from a PNG's IHDR chunk.
    fn image_size(png: &[u8]) -> (u32, u32) {
        let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        (be(&png[16..20]), be(&png[20..24]))
    }

    #[test]
    fn a_looping_timeline_returns_to_the_start_of_its_loop() {
        let s = Art::Splash.spec();
        assert!(!s.intro.is_empty() && !s.looped.is_empty());
        assert_eq!(s.next(s.len() - 1), Some(s.intro.len()));
        let l = Art::Loading.spec();
        assert_eq!(l.next(l.len() - 1), Some(0));
    }

    #[test]
    fn a_play_once_timeline_ends_on_its_still_frame() {
        for a in [Art::Saved, Art::Error] {
            let s = a.spec();
            assert!(s.looped.is_empty());
            let last = s.len() - 1;
            assert_eq!(s.next(last), None);
            assert_eq!(s.frame(last), s.still);
            assert_eq!(s.step(last).map(|st| st.1), Some(0));
        }
    }

    #[test]
    fn the_nearest_baked_scale_is_used() {
        let s = Art::Empty.spec();
        assert_eq!(s.sheet(true, 1).map(|sh| sh.scale), Some(2));
        let l = Art::Loading.spec();
        assert_eq!(l.sheet(false, 1).map(|sh| sh.scale), Some(1));
        assert_eq!(l.sheet(false, 2).map(|sh| sh.scale), Some(2));
    }

    #[gpui_kit::test]
    fn the_player_moves_on_when_the_picture_changes_and_a_play_once_stops(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::AppContext as _;
        let spec = Art::Loading.spec();
        let p = cx.new(|cx| Player::new(spec, cx));
        cx.run_until_parked();
        assert_eq!(p.read_with(cx, |p, _| p.step), 0);
        let first = Duration::from_millis(
            spec.intro
                .first()
                .or(spec.looped.first())
                .map_or(0, |s| s.1)
                .into(),
        );
        cx.executor().advance_clock(first);
        cx.run_until_parked();
        assert_eq!(p.read_with(cx, |p, _| p.step), 1);

        let spec = Art::Saved.spec();
        let p = cx.new(|cx| Player::new(spec, cx));
        cx.executor()
            .advance_clock(Art::Saved.intro_duration() + Duration::from_secs(1));
        cx.run_until_parked();
        let step = p.read_with(cx, |p, _| p.step);
        assert_eq!(step, spec.len() - 1);
        assert_eq!(spec.frame(step), spec.still);
    }

    #[test]
    fn the_splash_intro_spells_out_the_name_before_it_loops() {
        assert_eq!(Art::Splash.intro_duration(), Duration::from_millis(1900));
        assert_eq!(Art::Saved.intro_duration(), Duration::from_millis(2400));
    }
}
