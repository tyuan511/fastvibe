use super::*;
use fastvibe_app::presentation::PlanSummary;
use fastvibe_core::harness::{
    RunState,
    model::{PlanStepStatus, PlanView},
};
use gpui_kit::component::FocusableExt;
use gpui_kit::component::hover_card::HoverCard;

fn ring(plan: &PlanView, cx: &gpui_kit::App) -> impl IntoElement + use<> {
    let colors: Vec<_> = plan
        .entries
        .iter()
        .map(|entry| match PlanStepStatus::from_wire(&entry.status) {
            PlanStepStatus::Done => cx.theme().success,
            PlanStepStatus::Active => cx.theme().progress_bar,
            PlanStepStatus::Pending => cx.theme().border,
        })
        .collect();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let center = bounds.center();
            let radius = bounds.size.width * (6. / 16.);
            let stroke = bounds.size.width * (2.4 / 16.);
            let at = |angle: f32| center + point(radius * angle.sin(), -radius * angle.cos());
            let count = colors.len();
            let gap = if (2..=12).contains(&count) { 0.18 } else { 0. };
            for (index, &ink) in colors.iter().enumerate() {
                let span = std::f32::consts::TAU / count as f32;
                let start = at(index as f32 * span + gap);
                let end = at((index + 1) as f32 * span - gap);
                let mut path = PathBuilder::stroke(stroke);
                path.move_to(start);
                if count == 1 {
                    path.arc_to(
                        point(radius, radius),
                        px(0.),
                        false,
                        true,
                        at(std::f32::consts::PI),
                    );
                }
                path.arc_to(point(radius, radius), px(0.), false, true, end);
                if let Ok(path) = path.build() {
                    window.paint_path(path, ink);
                }
                if gap > 0. {
                    for p in [start, end] {
                        let cap =
                            Bounds::new(p - point(stroke / 2., stroke / 2.), size(stroke, stroke));
                        window.paint_quad(fill(cap, ink).corner_radii(stroke / 2.));
                    }
                }
            }
        },
    )
    .size(px(14.))
    .flex_shrink_0()
}

pub(in crate::ui) fn checklist(plan: &PlanView, turn: Option<RunState>, cx: &gpui_kit::App) -> Div {
    let muted = cx.theme().muted_foreground;
    let now = now_ms();
    let mut panel = div()
        .min_w_0()
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .px(px(4.))
                .pb(px(4.))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child("计划"),
        );
    for (index, entry) in plan.entries.iter().enumerate() {
        let status = PlanStepStatus::from_wire(&entry.status);
        let mark = match status {
            PlanStepStatus::Done => app_icon("icons/hugeicons/check.svg")
                .size(px(14.))
                .text_color(cx.theme().success)
                .into_any_element(),
            PlanStepStatus::Active => div()
                .size(px(8.))
                .rounded_full()
                .bg(cx.theme().progress_bar)
                .into_any_element(),
            PlanStepStatus::Pending => div()
                .size(px(9.))
                .rounded_full()
                .border_1()
                .border_color(cx.theme().input)
                .into_any_element(),
        };
        let time = plan.timings.get(&index).and_then(|time| {
            let end = time.finished_ms.or_else(|| {
                (status == PlanStepStatus::Active && turn == Some(RunState::Running)).then_some(now)
            })?;
            Some(palette::elapsed_label(time.started_ms, end))
        });
        panel = panel.child(
            div()
                .min_w_0()
                .min_h(px(26.))
                .px(px(4.))
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(16.))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(mark),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .when(status == PlanStepStatus::Done, |v| v.text_color(muted))
                        .child(entry.content.clone()),
                )
                .when_some(time, |row, time| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .min_w(px(42.))
                            .text_right()
                            .font_features(tabular_numbers())
                            .text_color(muted)
                            .text_size(px(12.))
                            .line_height(px(20.))
                            .child(time),
                    )
                }),
        );
    }
    panel.when_some(
        plan.explanation.as_ref().filter(|s| !s.trim().is_empty()),
        |panel, reason| {
            panel.child(
                div()
                    .mt(px(4.))
                    .px(px(4.))
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(reason.clone()),
            )
        },
    )
}

impl App {
    pub(super) fn plan_chip(
        &self,
        width: Pixels,
        summary: PlanSummary<'_>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = format!("{}/{}", summary.step, summary.total);
        let label = match summary.active_step {
            Some(text) => format!(
                "计划，第 {} 步，共 {} 步，{text}",
                summary.step, summary.total
            ),
            None => format!("计划，{} 步都已完成", summary.total),
        };
        let trigger = Button::new("header-plan")
            .focus_ring(false)
            .ghost()
            .xsmall()
            .compact()
            .h(tokens::CONTROL_XS)
            .px(px(8.))
            .rounded(tokens::RADIUS_MD)
            .min_w_0()
            .bg(cx.theme().secondary)
            .accessibility_label(label)
            .child(
                tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                    .child(ring(summary.plan, cx))
                    .when_some(
                        summary.active_step.filter(|_| width > px(768.)),
                        |b, text| {
                            b.child(
                                div()
                                    .min_w_0()
                                    .max_w(px(160.))
                                    .truncate()
                                    .child(text.to_owned()),
                            )
                        },
                    )
                    .when(width > px(640.), |b| {
                        b.child(
                            div()
                                .flex_shrink_0()
                                .font_features(tabular_numbers())
                                .text_color(cx.theme().muted_foreground)
                                .child(count),
                        )
                    }),
            )
            .on_click(
                cx.listener(|app, _, _, cx| app.show_header_panel(InspectorTab::Details, cx)),
            );
        let owner = cx.weak_entity();
        HoverCard::new("plan-steps")
            .anchor(Anchor::TopLeft)
            .trigger_style(StyleRefinement::default().min_w_0())
            .top(px(8.))
            .p_0()
            .open_delay(Duration::from_millis(200))
            .close_delay(Duration::from_millis(200))
            .trigger(trigger)
            .content(move |_, window, cx| {
                let size = window.viewport_size();
                let mut body = div()
                    .id("plan-steps-scroll")
                    .min_w(px(224.))
                    .max_w(px(380.).min(size.width - px(32.)))
                    .max_h((size.height - px(80.)).min(px(520.)))
                    .overflow_y_scroll();
                if let Some(owner) = owner.upgrade()
                    && let Some(summary) = owner
                        .read(cx)
                        .controller
                        .view
                        .as_ref()
                        .and_then(active_plan_summary)
                {
                    body = body.child(checklist(summary.plan, summary.own_turn, cx));
                }
                body
            })
    }
}
