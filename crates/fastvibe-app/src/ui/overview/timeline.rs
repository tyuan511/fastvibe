use super::*;
use gpui_kit::component::FocusableExt;

const MINUTE: u64 = 60_000;
const SPAN: u64 = 120 * MINUTE;
const TICK: u64 = 30 * MINUTE;

struct Axis {
    start: u64,
    end: u64,
}

impl Axis {
    fn new(now: u64) -> Self {
        Self {
            start: now.saturating_sub(SPAN),
            end: now,
        }
    }
    fn offset(&self, value: u64) -> f32 {
        value.saturating_sub(self.start) as f32 / (self.end - self.start).max(1) as f32
    }
    fn ticks(&self) -> impl Iterator<Item = (u64, f32)> + '_ {
        (self.start.div_ceil(TICK) * TICK..self.end)
            .step_by(TICK as usize)
            .map(|at| (at, self.offset(at)))
    }
    fn bar(&self, from: u64, to: u64) -> Option<(f32, f32)> {
        if to <= self.start || from > self.end || to < from {
            return None;
        }
        let left = self.offset(from);
        Some((left, self.offset(to.min(self.end)) - left))
    }
}

impl OverviewSession<'_> {
    fn interval(&self, now: u64) -> Option<(u64, u64)> {
        let output = self.facts.map(|f| &f.outputs);
        let updated = (self.session.updated_ms != 0).then_some(self.session.updated_ms);
        let start = output.and_then(|o| o.latest_started_ms);
        if matches!(
            self.status,
            OverviewStatus::Running | OverviewStatus::Waiting
        ) {
            Some((self.live_start.or(start).or(updated)?, now))
        } else {
            let end = output.and_then(|o| o.latest_finished_ms).or(updated)?;
            Some((start.unwrap_or(end), end))
        }
    }
}

impl App {
    pub(super) fn run_timeline(
        &self,
        rows: &[OverviewSession<'_>],
        width: Pixels,
        cx: &Context<Self>,
    ) -> Div {
        let now = now_ms();
        let axis = Axis::new(now);
        let grid = || {
            div()
                .w_full()
                .px(px(16.))
                .flex()
                .items_center()
                .gap(px(10.))
        };
        let name = || {
            div()
                .w(px(if width < px(620.) { 130. } else { 220. }))
                .min_w_0()
                .flex_shrink_0()
        };
        let end = || div().w(px(64.)).flex_shrink_0().text_right();
        let track = || div().flex_1().relative().min_w_0().overflow_hidden();
        let muted = cx.theme().muted_foreground;
        let mut ticks = track()
            .h(px(26.))
            .text_size(crate::ui::tokens::TEXT_CAPTION)
            .text_color(muted);
        for (at, left) in axis.ticks() {
            if let Some(time) = chrono::DateTime::from_timestamp_millis(at as i64) {
                ticks = ticks.child(
                    div().absolute().left(relative(left)).top(px(4.)).child(
                        time.with_timezone(&chrono::Local)
                            .format("%H:%M")
                            .to_string(),
                    ),
                );
            }
        }
        ticks = ticks.child(
            div()
                .absolute()
                .right_0()
                .top(px(4.))
                .pl(px(4.))
                .bg(cx.theme().background)
                .child("现在"),
        );
        let mut body = table(cx).child(
            grid()
                .h(px(34.))
                .child(div().w(px(20.)))
                .child(name().child(subtle("会话", cx)))
                .child(ticks)
                .child(end()),
        );
        for status in STATES {
            let group = rows.iter().filter(|r| r.status == status);
            let count = group.clone().count();
            if count == 0 {
                continue;
            }
            body = body.child(status_heading(status, count, true, cx).bg(cx.theme().secondary));
            for row in group {
                let id = row.session.id;
                let mut strip = track().h(px(32.));
                for (_, left) in axis.ticks() {
                    strip = strip.child(
                        div()
                            .absolute()
                            .left(relative(left))
                            .top_0()
                            .bottom_0()
                            .w(px(1.))
                            .bg(cx.theme().border.opacity(0.7)),
                    );
                }
                let interval = row.interval(now);
                if let Some((left, width)) = interval.and_then(|(from, to)| axis.bar(from, to)) {
                    let color = status.color(cx);
                    let bar = div()
                        .absolute()
                        .top(px(5.))
                        .h(px(22.))
                        .w(relative(width))
                        .min_w(px(3.))
                        .when(left < 1., |el| el.left(relative(left)))
                        .when(left >= 1., |el| el.right_0())
                        .rounded(px(6.))
                        .bg(color.opacity(0.18))
                        .overflow_hidden()
                        .child(
                            div()
                                .pl(px(6.))
                                .text_size(crate::ui::tokens::TEXT_CAPTION)
                                .line_height(px(22.))
                                .whitespace_nowrap()
                                .text_color(color)
                                .child(row.current()),
                        );
                    strip = strip.child(bar);
                } else if interval.is_some_and(|(_, to)| to <= axis.start) {
                    strip = strip.child(
                        div()
                            .absolute()
                            .left(px(6.))
                            .top(px(6.))
                            .child(subtle("早于这段时间", cx)),
                    );
                }
                body = body.child(
                    Button::new(SharedString::from(format!("timeline-{id}")))
                        .focus_ring(false)
                        .ghost()
                        .px_0()
                        .w_full()
                        .h(px(52.))
                        .rounded_none()
                        .border_t_1()
                        .border_color(cx.theme().border.opacity(0.5))
                        .accessibility_label(row.session.title.clone())
                        .child(
                            grid()
                                .child(div().w(px(20.)).child(palette::harness_mark(
                                    row.session.harness,
                                    px(16.),
                                    cx,
                                )))
                                .child(
                                    name()
                                        .child(div().truncate().child(row.session.title.clone()))
                                        .child(
                                            subtle(
                                                format!(
                                                    "{} · {}",
                                                    row.project,
                                                    row.session.harness.label()
                                                ),
                                                cx,
                                            )
                                            .truncate(),
                                        ),
                                )
                                .child(strip)
                                .child(end().child(subtle(row.time(), cx))),
                        )
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.select_session(id, w, cx)),
                        ),
                );
            }
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn timeline_shows_the_last_two_hours_and_clips_both_ends() {
        let axis = Axis::new(250 * MINUTE);
        assert_eq!(
            axis.ticks().map(|(t, _)| t / MINUTE).collect::<Vec<_>>(),
            [150, 180, 210, 240]
        );
        assert_eq!(axis.bar(120 * MINUTE, 130 * MINUTE), None);
        assert_eq!(axis.bar(110 * MINUTE, 160 * MINUTE), Some((0., 0.25)));
        assert_eq!(axis.bar(190 * MINUTE, 320 * MINUTE), Some((0.5, 0.5)));
        assert_eq!(axis.bar(200 * MINUTE, 195 * MINUTE), None);
        assert_eq!(axis.bar(250 * MINUTE, 250 * MINUTE), Some((1., 0.)));
    }
}
