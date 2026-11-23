//! Geometry shared by opening a gallery item, stepping through it and returning it to the thread.
use super::*;

pub(super) const FLIGHT: Duration = Duration::from_millis(300);
pub(super) const FADE: Duration = Duration::from_millis(120);
pub(super) const CHROME: Duration = Duration::from_millis(200);

#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn from_bounds(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: logical_width(bounds.origin.x),
            y: logical_width(bounds.origin.y),
            w: logical_width(bounds.size.width),
            h: logical_width(bounds.size.height),
        }
    }
    pub fn contains(self, p: Point<Pixels>) -> bool {
        let (x, y) = (logical_width(p.x), logical_width(p.y));
        (self.x..=self.x + self.w).contains(&x) && (self.y..=self.y + self.h).contains(&y)
    }
    pub fn half_visible(self, mask: Rect) -> bool {
        let width = ((self.x + self.w).min(mask.x + mask.w) - self.x.max(mask.x)).max(0.);
        let height = ((self.y + self.h).min(mask.y + mask.h) - self.y.max(mask.y)).max(0.);
        self.w > 0. && self.h > 0. && width * height >= self.w * self.h * 0.5
    }
    pub fn centered(w: f32, h: f32, cx: f32, cy: f32) -> Self {
        Self {
            x: cx - w / 2.,
            y: cy - h / 2.,
            w,
            h,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Origin {
    pub rect: Rect,
    pub covers: bool,
    pub visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pose {
    pub rect: Rect,
    // Centered clip as fractions of the picture. Interpolate in item space before scaling.
    clip_x: f32,
    clip_y: f32,
    pub alpha: f32,
}

impl Pose {
    pub fn full(rect: Rect) -> Self {
        Self {
            rect,
            clip_x: 1.,
            clip_y: 1.,
            alpha: 1.,
        }
    }
    pub fn faded(self, alpha: f32) -> Self {
        Self { alpha, ..self }
    }
    pub fn shifted(mut self, dx: f32) -> Self {
        self.rect.x += dx;
        self
    }
    pub fn thumbnail(self, origin: Origin, stage_top: f32) -> Self {
        let b = origin.rect;
        let width_scale = b.w / self.rect.w;
        let scale = if origin.covers {
            width_scale.max(b.h / self.rect.h)
        } else {
            width_scale
        };
        let (w, h) = (self.rect.w * scale, self.rect.h * scale);
        Self {
            rect: Rect::centered(w, h, b.x + b.w / 2., b.y + b.h / 2. - stage_top),
            clip_x: if origin.covers { (b.w / w).min(1.) } else { 1. },
            clip_y: if origin.covers { (b.h / h).min(1.) } else { 1. },
            alpha: 1.,
        }
    }
    pub fn clip(self) -> Rect {
        let b = self.rect;
        Rect::centered(
            b.w * self.clip_x,
            b.h * self.clip_y,
            b.x + b.w / 2.,
            b.y + b.h / 2.,
        )
    }
    pub fn between(self, other: Self, t: f32) -> Self {
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        let (a, b) = (self.rect, other.rect);
        Self {
            rect: Rect {
                x: lerp(a.x, b.x),
                y: lerp(a.y, b.y),
                w: lerp(a.w, b.w),
                h: lerp(a.h, b.h),
            },
            clip_x: lerp(self.clip_x, other.clip_x),
            clip_y: lerp(self.clip_y, other.clip_y),
            alpha: lerp(self.alpha, other.alpha),
        }
    }
}

pub(super) fn progress(start: Instant, duration: Duration, now: Instant) -> f32 {
    (now.saturating_duration_since(start).as_secs_f32() / duration.as_secs_f32()).min(1.)
}

pub(super) fn ease(t: f32) -> f32 {
    if t <= 0. || t >= 1. {
        return t.clamp(0., 1.);
    }
    gpui_kit::base::animation::cubic_bezier(0.165, 0.84, 0.44, 1.)(t)
}

/// The outgoing and incoming layers share one clock, even if their decoders finish apart.
pub(super) struct Step {
    distance: f32,
    amount: f32,
}
impl Step {
    pub fn new(t: f32, direction: f32, reduced: bool) -> Self {
        Self {
            distance: if reduced { 0. } else { 24. * direction },
            amount: ease(t),
        }
    }
    pub fn enter(&self, full: Pose, reveal: f32) -> Pose {
        full.shifted(self.distance * (1. - self.amount))
            .faded(self.amount * reveal)
    }
    pub fn leave(&self, previous: Pose) -> Pose {
        previous
            .shifted(-self.distance * self.amount)
            .faded(previous.alpha * (1. - self.amount))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Waiting,
    Opening {
        at: Instant,
        origin: Option<Origin>,
        duration: Duration,
    },
    Stepping {
        at: Instant,
        direction: f32,
    },
    Open,
    Closing {
        at: Instant,
        from: Option<Pose>,
        to: Option<Pose>,
        duration: Duration,
        chrome: f32,
    },
}

/// A drag may cross the backdrop and return to its start. Once it exceeds four logical
/// pixels the release belongs to that drag, even if both endpoints are the same.
#[derive(Default)]
pub(super) struct BackdropPress(Option<Point<Pixels>>);
impl BackdropPress {
    pub fn start(&mut self, at: Point<Pixels>) {
        self.0 = Some(at);
    }
    pub fn moved(&mut self, at: Point<Pixels>) {
        if self
            .0
            .is_some_and(|p| (at - p).magnitude() > f64::from(f32::from(px(4.))))
        {
            self.0 = None;
        }
    }
    pub fn click(&mut self, at: Point<Pixels>) -> bool {
        self.moved(at);
        self.0.take().is_some()
    }
}
#[cfg(test)]
mod tests {
    use super::{CHROME, FADE, FLIGHT, Origin, Pose, Rect, Step, point, progress, px};
    use std::time::{Duration, Instant};
    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn cover_flight_recreates_the_crop_and_stays_centered_as_the_stage_expands() {
        let full = Pose::full(rect(100., 80., 400., 200.));
        let from = full.thumbnail(
            Origin {
                rect: rect(420., 192., 100., 100.),
                visible: true,
                covers: true,
            },
            52.,
        );
        assert_eq!(from.rect, rect(370., 140., 200., 100.));
        assert_eq!(from.clip(), rect(420., 140., 100., 100.));
        assert_eq!(full.clip(), full.rect);
        let mid = from.between(full, 0.5);
        assert_eq!(mid.rect, rect(235., 110., 300., 150.));
        assert_eq!(mid.clip(), rect(272.5, 110., 225., 150.));
        // Escape halfway through the opening flight starts from the displayed crop.
        assert_eq!(mid.between(from, 0.), mid);
        assert_eq!(mid.between(from, 1.), from);
        let ordinary = full.thumbnail(
            Origin {
                rect: rect(20., 112., 100., 50.),
                visible: true,
                covers: false,
            },
            52.,
        );
        assert_eq!(ordinary.rect, rect(20., 60., 100., 50.));
        assert_eq!(ordinary.clip(), ordinary.rect);
    }

    #[test]
    fn a_backdrop_drag_returning_to_its_start_keeps_the_viewer_open() {
        let mut press = super::BackdropPress::default();
        let origin = point(px(13.), px(28.));
        press.start(origin);
        press.moved(origin + point(px(3.), px(4.)));
        assert!(!press.click(origin));
        press.start(origin);
        assert!(press.click(origin + point(px(0.), px(3.9))));
        assert!(!press.click(origin));
    }
    #[test]
    fn a_landing_needs_half_the_tile_inside_its_pane_scroller() {
        let tile = rect(30., 20., 100., 80.);
        assert!(tile.half_visible(rect(0., 0., 80., 120.)));
        assert!(!tile.half_visible(rect(0., 0., 79.9, 120.)));
        assert!(!tile.half_visible(rect(40., 40., 30., 30.)));
        assert!(!rect(30., 20., 0., 80.).half_visible(tile));
        assert!(tile.contains(point(px(90.), px(45.))));
        assert!(!tile.contains(point(px(20.), px(45.))));
    }

    #[test]
    fn page_steps_crossfade_in_both_directions_and_reduced_motion_preserves_position() {
        let full = Pose::full(rect(200., 60., 400., 200.));
        let start = Instant::now();
        let end = start + Duration::from_millis(300);
        for (dir, reduced, delta) in [(1., false, 24.), (-1., false, -24.), (1., true, 0.)] {
            let first = Step::new(progress(start, FLIGHT, start), dir, reduced);
            assert_eq!(first.enter(full, 1.), full.shifted(delta).faded(0.));
            assert_eq!(first.leave(full), full);
            let last = Step::new(progress(start, FLIGHT, end), dir, reduced);
            assert_eq!(last.enter(full, 1.), full);
            assert_eq!(last.leave(full), full.shifted(-delta).faded(0.));
            let mid = Step::new(0.5, dir, reduced);
            assert!((mid.enter(full, 1.).alpha + mid.leave(full).alpha - 1.).abs() < 1e-5);
            assert_eq!(mid.enter(full, 0.).alpha, 0.); // The next image is only just decoded.
        }
        assert_eq!(
            progress(start, FADE, start + Duration::from_millis(120)),
            1.
        );
        assert_eq!(
            progress(start, CHROME, start + Duration::from_millis(100)),
            0.5
        );
    }
}
