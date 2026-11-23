use super::*;
use gpui_kit::base::{
    MotionReveal,
    motion::{Easing, Transition, transition},
};
use std::time::Instant;

/// The step body keeps its natural height while the containing row opens and closes.
pub(super) struct Fold {
    id: ElementId,
    height: f32,
    opacity: f32,
}

impl Fold {
    pub fn sample(
        key: &str,
        open: bool,
        animate: bool,
        w: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> Self {
        let id = ElementId::from(SharedString::from(key.to_owned()));
        let target = f32::from(open);
        let height = transition(
            (id.clone(), "fold-height"),
            target,
            if animate {
                Transition::new(Duration::from_millis(if open { 320 } else { 260 }))
                    .delay(Duration::from_millis(if open { 0 } else { 40 }))
                    .easing(Easing::cubic_bezier(0.22, 1., 0.36, 1.).expect("valid CSS curve"))
            } else {
                Transition::new(Duration::ZERO)
            },
            w,
            cx,
        );
        let opacity = transition(
            (id.clone(), "fold-ink"),
            target,
            Transition::new(Duration::from_millis(if animate && !open {
                120
            } else {
                0
            }))
            .easing(Easing::Ease),
            w,
            cx,
        );
        Self {
            id,
            height,
            opacity,
        }
    }

    pub fn visible(&self) -> bool {
        self.height > 0.
    }

    pub fn card(&self, rail: bool, cx: &gpui_kit::App) -> Div {
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .ml(-tools::SECTION_LEFT * if rail { 1. } else { 1. - self.height })
            .when(self.visible(), |card| {
                card.mb(px(6.) * self.height)
                    .rounded(px(10.))
                    .bg(cx.theme().popover.opacity(self.height))
                    .shadow(palette::tool_shadow(cx, self.height))
            })
    }

    pub fn body(self, content: impl IntoElement) -> impl IntoElement {
        MotionReveal::new(
            (self.id, "fold-contents"),
            self.height,
            div()
                .w_full()
                .opacity(self.opacity)
                .child(content)
                .into_any_element(),
        )
    }
}

#[derive(IntoElement)]
pub(super) struct StepCard {
    pub key: String,
    pub rail: bool,
    pub open: bool,
    pub header: AnyElement,
    pub contents: AnyElement,
    pub pictures: Option<PictureStrip>,
}

impl RenderOnce for StepCard {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let fold = Fold::sample(&self.key, self.open, true, w, cx);
        fold.card(self.rail, cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap(px(4.))
                    .child(div().flex_1().min_w_0().child(self.header))
                    .when(!self.open, |row| row.children(self.pictures)),
            )
            .when(self.open || fold.visible(), |card| {
                card.child(
                    fold.body(
                        div()
                            .min_w_0()
                            .pl(tools::SECTION_LEFT)
                            .pr(tools::SECTION_RIGHT)
                            .pt(px(10.))
                            .pb(px(14.))
                            .border_t(px(0.5))
                            .border_color(cx.theme().border)
                            .child(self.contents),
                    ),
                )
            })
    }
}

/// A first manual open builds the rows that fit in the window. The rest
/// follow next frame, already at rest. Search can open the entire run at once.
#[derive(Default)]
pub(super) struct GroupOpening {
    requested: Option<bool>,
    first_screen: Option<usize>,
    pending: Option<Instant>,
    started: Option<Instant>,
}

impl GroupOpening {
    pub fn toggle(&mut self, open: bool, viewport: Pixels, now: Instant) {
        self.requested = Some(open);
        self.started = open.then_some(now);
        self.pending = None;
        if open && self.first_screen.is_none() {
            self.first_screen = Some((viewport / px(30.)).ceil().max(1.) as usize);
            self.pending = Some(now);
        }
    }

    pub fn manual(&self, open: bool) -> bool {
        self.requested == Some(open)
    }

    pub fn visible_rows(&self, count: usize) -> usize {
        if self.pending.is_some() {
            count.min(self.first_screen.unwrap_or(count))
        } else {
            count
        }
    }

    pub fn finish_first_frame(&mut self, stamp: Instant) -> bool {
        if self.pending != Some(stamp) {
            return false;
        }
        self.pending = None;
        true
    }

    pub fn pending(&self) -> Option<Instant> {
        self.pending
    }

    pub fn progress(&self, index: usize, now: Instant) -> f32 {
        let Some(started) = self.started else {
            return 1.;
        };
        if index >= self.first_screen.unwrap_or(0) {
            return 1.;
        }
        let delay = Duration::from_millis(index.min(8) as u64 * 20);
        let t = now.saturating_duration_since(started + delay).as_secs_f32() / 0.32;
        if t >= 1. {
            return 1.;
        }
        Easing::cubic_bezier(0.22, 1., 0.36, 1.)
            .expect("valid CSS curve")
            .sample(t)
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, GroupOpening, Instant, px};

    #[test]
    fn first_open_builds_a_window_of_steps_then_finishes_without_replaying_offscreen_rows() {
        let now = Instant::now();
        let mut opening = GroupOpening::default();
        assert!(!opening.manual(true));
        assert_eq!(opening.visible_rows(120), 120);
        opening.toggle(true, px(301.), now);
        assert!(opening.manual(true));
        assert_eq!(opening.visible_rows(120), 11);
        assert_eq!(opening.progress(1, now + Duration::from_millis(19)), 0.);
        assert!(opening.progress(0, now + Duration::from_millis(19)) > 0.);
        assert_eq!(opening.progress(8, now + Duration::from_millis(159)), 0.);
        assert_eq!(opening.progress(8, now + Duration::from_millis(480)), 1.);
        assert_eq!(opening.progress(11, now), 1.);
        assert!(opening.finish_first_frame(now));
        assert_eq!(opening.visible_rows(120), 120);
        opening.toggle(false, px(301.), now);
        assert!(!opening.manual(true));
        let later = now + Duration::from_secs(1);
        opening.toggle(true, px(301.), later);
        assert_eq!(opening.visible_rows(120), 120);
        assert_eq!(opening.progress(0, later), 0.);
        assert!(!opening.finish_first_frame(now));
    }
}
