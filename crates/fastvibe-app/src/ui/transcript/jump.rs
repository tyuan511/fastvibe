//! The floating control carries the live turn status while the reader is above its end.
use super::{
    status::live_phase,
    turn_dots::{DotGrid, TurnDots, dot_grid},
    *,
};
use fastvibe_app::presentation::ending::{Ending, ending, reason_label};
use fastvibe_core::harness::ending::TurnEndReason;
use gpui_kit::base::motion::{Easing, Transition, transition};
use gpui_kit::component::FocusableExt;
use std::cell::Cell;

#[derive(Clone, Copy, Default)]
pub(in crate::ui) struct JumpMemory {
    run: Option<Uuid>,
    working: bool,
    unseen: bool,
}

impl JumpMemory {
    fn observe(&mut self, run: Uuid, state: RunState, away: bool) {
        let working = state.is_active();
        self.unseen = self.run == Some(run)
            && away
            && !working
            && matches!(state, RunState::Completed | RunState::Failed)
            && (self.working || self.unseen);
        self.run = Some(run);
        self.working = working;
    }
}

enum Mark {
    Idle,
    Active(TurnDots),
    Ended,
    Failed,
}

#[derive(IntoElement)]
struct JumpButton {
    session: Uuid,
    state: Entity<TranscriptScroll>,
    shown: bool,
    mark: Mark,
    label: Option<SharedString>,
}

impl RenderOnce for JumpButton {
    fn render(self, window: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let id = ElementId::from(SharedString::from(format!("jump-{}", self.session)));
        let (duration, curve) = if self.shown {
            (200, Easing::cubic_bezier(0.23, 1., 0.32, 1.))
        } else {
            (400, Easing::cubic_bezier(0.7, 0., 0.84, 0.))
        };
        let visibility = transition(
            (id.clone(), "visibility"),
            f32::from(self.shown),
            Transition::new(Duration::from_millis(duration))
                .easing(curve.expect("valid CSS curve")),
            window,
            cx,
        );
        if visibility == 0. {
            return div();
        }
        let focus = window
            .use_keyed_state((id.clone(), "focus"), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let hover = window.use_keyed_state((id.clone(), "hover"), cx, |_, _| false);
        let dots_shown = matches!(self.mark, Mark::Active(_) | Mark::Failed)
            && !*hover.read(cx)
            && !(window.last_input_was_keyboard() && focus.is_focused(window));
        let dots_opacity = transition(
            (id, "dots"),
            f32::from(dots_shown),
            Transition::new(Duration::from_millis(160)).easing(Easing::Ease),
            window,
            cx,
        );
        let arrow = app_icon("icons/hugeicons/arrow-down.svg")
            .size(px(18.))
            .text_color(if matches!(self.mark, Mark::Ended) {
                cx.theme().progress_bar
            } else {
                cx.theme().foreground
            });
        let icon = div()
            .relative()
            .size(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .when(dots_opacity > 0., |slot| {
                let indicator = match self.mark {
                    Mark::Active(dots) => dots.render_on(DotGrid::Jump, cx).into_any_element(),
                    _ => {
                        let failed = matches!(self.mark, Mark::Failed);
                        let ink = if failed {
                            cx.theme().danger
                        } else {
                            cx.theme().progress_bar
                        };
                        dot_grid(DotGrid::Jump, ink, move |cell| {
                            (if failed && cell == 4 { 1. } else { 0.22 }, 1.)
                        })
                        .into_any_element()
                    }
                };
                slot.child(div().size(px(16.)).opacity(dots_opacity).child(indicator))
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(1. - dots_opacity)
                    .child(arrow),
            );
        let (label, tip) = self.label.map_or_else(
            || ("跳到最新".into(), "跳到最新".into()),
            |s| (format!("跳到最新，{s}"), format!("{s} · 跳到最新")),
        );
        let dark = cx.theme().is_dark();
        let rim = palette::tint(cx.theme().foreground, if dark { 0.14 } else { 0.10 });
        let shade = palette::tint(cx.theme().overlay, if dark { 0.60 } else { 0.20 });
        let shadow = vec![
            BoxShadow::new(px(0.), px(0.), rim).spread_radius(px(0.5)),
            BoxShadow::new(px(0.), px(6.), shade)
                .spread_radius(px(-6.))
                .blur_radius(px(8.)),
        ];
        let button = Button::new("jump-to-latest")
            .focus_ring(false)
            .ghost()
            .compact()
            .size(px(34. * (0.95 + 0.05 * visibility)))
            .p_0()
            .rounded_full()
            .bg(cx.theme().popover)
            .shadow(shadow)
            .track_focus(&focus)
            .disabled(!self.shown)
            .tab_stop(self.shown)
            .accessibility_label(label)
            .when(self.shown, |button| button.tooltip(tip))
            .child(icon)
            .on_click(move |_, _, cx| self.state.update(cx, |s, cx| s.scroll_to_end(cx)));
        let trigger = div()
            .id("jump-to-latest-hover")
            .when(self.shown, |wrap| {
                wrap.on_hover(move |inside, _, cx| {
                    hover.update(cx, |value, cx| {
                        if *value != *inside {
                            *value = *inside;
                            cx.notify();
                        }
                    });
                })
            })
            .child(button);
        div()
            .absolute()
            .bottom(px(12. - 34. * (1. - visibility)))
            .opacity(visibility)
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(trigger)
    }
}

impl App {
    pub(in crate::ui) fn jump_to_latest(
        &self,
        memory: &Cell<JumpMemory>,
        near_end: bool,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let view = self.controller.view.as_ref()?;
        let run = view.runs.last()?;
        let state = run.view.state?;
        let away = !near_end && self.scroller.read(cx).is_scrolled_up();
        let mut last = memory.get();
        last.observe(run.run_id, state, away);
        memory.set(last);
        let (mark, label) = if !away {
            (Mark::Idle, None)
        } else if state.is_active() {
            let (dots, label) = if self
                .controller
                .running()
                .get(&run.run_id)
                .is_some_and(|r| r.stopping)
            {
                (TurnDots::Working, "正在停止".into())
            } else if state == RunState::Waiting {
                let request = self
                    .first_waiting()
                    .filter(|(_, id, _)| *id == run.run_id)
                    .map(|(_, _, r)| r);
                (
                    TurnDots::Waiting,
                    fastvibe_app::presentation::waiting_label(request).into(),
                )
            } else {
                live_phase(&self.display_rows, run)
            };
            (Mark::Active(dots), Some(label))
        } else if last.unseen {
            match ending(run) {
                Some(Ending::Done) => (Mark::Ended, Some(Ending::Done.caption(run).into())),
                Some(Ending::Reported(TurnEndReason::Cancelled)) => (Mark::Idle, None),
                Some(Ending::Failed | Ending::Reported(TurnEndReason::OutOfCredit)) => {
                    (Mark::Failed, Some("出错停止".into()))
                }
                Some(Ending::Reported(reason)) => (Mark::Ended, Some(reason_label(reason).into())),
                _ => (Mark::Idle, None),
            }
        } else {
            (Mark::Idle, None)
        };
        Some(
            JumpButton {
                session: view.cursor.session_id,
                state: self.scroller.clone(),
                shown: away,
                mark,
                label,
            }
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{JumpMemory, RunState, Uuid};
    #[test]
    fn only_an_unseen_ending_keeps_the_jump_mark_until_the_reader_returns() {
        for outcome in [
            RunState::Completed,
            RunState::Failed,
            RunState::Stopped,
            RunState::Interrupted,
        ] {
            let run = Uuid::new_v4();
            let mut memory = JumpMemory::default();
            memory.observe(run, outcome, true);
            assert!(!memory.unseen);
            memory.observe(run, RunState::Running, false);
            memory.observe(run, RunState::Waiting, true);
            memory.observe(run, outcome, true);
            let marks = matches!(outcome, RunState::Completed | RunState::Failed);
            assert_eq!(memory.unseen, marks);
            memory.observe(run, outcome, true);
            assert_eq!(memory.unseen, marks);
            memory.observe(run, outcome, false);
            memory.observe(run, outcome, true);
            assert!(!memory.unseen);
            memory.observe(run, RunState::Running, true);
            memory.observe(Uuid::new_v4(), outcome, true);
            assert!(!memory.unseen);
        }
    }
}
