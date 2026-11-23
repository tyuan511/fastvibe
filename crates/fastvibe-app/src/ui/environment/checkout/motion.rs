use super::Page;
use gpui_kit::{
    App, Pixels, Window,
    base::motion::{Easing, Transition, TransitionState},
};
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(200);
const DISTANCE: f32 = 28.;
const EASE: Easing = Easing::CubicBezier {
    x1: 0.165,
    y1: 0.84,
    x2: 0.44,
    y2: 1.,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pose {
    pub x: f32,
    pub opacity: f32,
}

impl Pose {
    const CENTER: Self = Self { x: 0., opacity: 1. };

    fn hidden(x: f32) -> Self {
        Self { x, opacity: 0. }
    }

    fn tween(self, to: Self, progress: f32) -> Self {
        Self {
            x: self.x + (to.x - self.x) * progress,
            opacity: self.opacity + (to.opacity - self.opacity) * progress,
        }
    }
}

struct Slide {
    started_at: Instant,
    entering: Pose,
    leaving: (Page, Pose),
    exit_x: f32,
}

impl Slide {
    fn new(previous: Option<&Self>, from: Page, to: Page, now: Instant) -> Self {
        let distance = if to == Page::Home {
            -DISTANCE
        } else {
            DISTANCE
        };
        let (mut leaving, mut entering) = (Pose::CENTER, Pose::hidden(distance));
        if let Some((incoming, (old_page, outgoing))) = previous.and_then(|slide| slide.at(now)) {
            leaving = incoming;
            if old_page == to {
                entering = outgoing;
            }
        }
        Self {
            started_at: now,
            entering,
            leaving: (from, leaving),
            exit_x: -distance,
        }
    }

    fn at(&self, now: Instant) -> Option<(Pose, (Page, Pose))> {
        let elapsed = now.saturating_duration_since(self.started_at);
        if elapsed >= DURATION {
            return None;
        }
        let progress = EASE.sample(elapsed.as_secs_f32() / DURATION.as_secs_f32());
        Some((
            self.entering.tween(Pose::CENTER, progress),
            (
                self.leaving.0,
                self.leaving.1.tween(Pose::hidden(self.exit_x), progress),
            ),
        ))
    }
}

#[derive(Default)]
pub(super) struct PageMotion {
    slide: Option<Slide>,
    height: TransitionState<Pixels>,
}

pub(super) struct Frame {
    pub incoming: Pose,
    pub outgoing: Option<(Page, Pose)>,
    pub height: Option<Pixels>,
}

impl PageMotion {
    pub fn navigate(&mut self, from: Page, to: Page, cx: &App) {
        self.slide = (!cx.reduce_motion()).then(|| {
            Slide::new(
                self.slide.as_ref(),
                from,
                to,
                cx.background_executor().now(),
            )
        });
    }

    pub fn frame(&mut self, height: Option<Pixels>, w: &mut Window, cx: &mut App) -> Frame {
        let reduce = cx.reduce_motion();
        let now = cx.background_executor().now();
        let (incoming, outgoing) = match self
            .slide
            .as_ref()
            .filter(|_| !reduce)
            .and_then(|s| s.at(now))
        {
            Some((incoming, outgoing)) => {
                w.request_animation_frame();
                (incoming, Some(outgoing))
            }
            None => {
                self.slide = None;
                (Pose::CENTER, None)
            }
        };
        let height = height.map(|height| {
            self.height
                .sample(height, Transition::new(DURATION).easing(EASE), w, cx)
                .value
        });
        Frame {
            incoming,
            outgoing,
            height: height.filter(|_| !reduce),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_slide_and_fade_in_the_direction_of_navigation() {
        let start = Instant::now();
        let enter = Slide::new(None, Page::Home, Page::Name, start);
        let exit = Slide::new(None, Page::Name, Page::Home, start);
        assert_eq!(
            enter.at(start),
            Some((Pose::hidden(28.), (Page::Home, Pose::CENTER)))
        );
        assert_eq!(
            exit.at(start),
            Some((Pose::hidden(-28.), (Page::Name, Pose::CENTER)))
        );

        let middle = start + DURATION / 2;
        let (incoming, (_, outgoing)) = enter.at(middle).unwrap();
        assert!(0. < incoming.x && incoming.x < DISTANCE / 2.);
        assert!(outgoing.x < -DISTANCE / 2. && outgoing.x > -DISTANCE);
        assert!(incoming.opacity > 0.5 && outgoing.opacity < 0.5);
        assert!(enter.at(start + DURATION).is_none());
    }

    #[test]
    fn returning_during_the_slide_resumes_from_both_visible_poses() {
        let start = Instant::now();
        let forward = Slide::new(None, Page::Home, Page::Base, start);
        let later = start + DURATION / 3;
        let (shown_base, (_, shown_home)) = forward.at(later).unwrap();

        let back = Slide::new(Some(&forward), Page::Base, Page::Home, later);
        assert_eq!(back.at(later), Some((shown_home, (Page::Base, shown_base))));
        assert!(back.at(later + DURATION).is_none());
    }
}
