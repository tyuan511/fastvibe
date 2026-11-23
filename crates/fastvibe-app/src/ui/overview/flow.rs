use super::*;
use gpui_kit::component::FocusableExt;

impl App {
    pub(super) fn session_table(
        &self,
        rows: &[OverviewSession<'_>],
        width: Pixels,
        cx: &Context<Self>,
    ) -> Div {
        let output_column = width > px(900.);
        let header = flow_grid()
            .h(px(34.))
            .text_color(cx.theme().muted_foreground)
            .text_size(crate::ui::tokens::TEXT_CAPTION)
            .child(div().w(px(20.)))
            .child(cell(1.3).child("会话"))
            .child(cell(2.).child("步骤"))
            .child(cell(1.).child("现状"))
            .when(output_column, |el| el.child(cell(0.9).child("产出")))
            .child(div().w(px(56.)));
        let mut body = table(cx).child(header);
        let by_project = self.workspace.overview.group_by_project;
        if by_project {
            let mut positions = HashMap::new();
            let mut groups: Vec<Vec<&OverviewSession>> = Vec::new();
            for row in rows {
                let i = *positions.entry(row.session.project_id).or_insert_with(|| {
                    groups.push(Vec::new());
                    groups.len() - 1
                });
                groups[i].push(row);
            }
            for group in groups {
                let mut heading = div()
                    .h(px(34.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .bg(cx.theme().secondary)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(group[0].project.to_owned()),
                    );
                for status in STATES {
                    let count = group.iter().filter(|r| r.status == status).count();
                    if count > 0 {
                        heading = heading
                            .child(status.dot(cx))
                            .child(subtle(format!("{count} {}", status.label()), cx));
                    }
                }
                body = body.child(heading);
                for row in group {
                    body = body.child(self.flow_row(row, width, cx));
                }
            }
        } else {
            for status in STATES {
                let group = rows.iter().filter(|r| r.status == status);
                let count = group.clone().count();
                if count == 0 {
                    continue;
                }
                body = body.child(status_heading(status, count, true, cx).bg(cx.theme().secondary));
                for row in group {
                    body = body.child(self.flow_row(row, width, cx));
                }
            }
        }
        body
    }

    fn flow_row(
        &self,
        row: &OverviewSession<'_>,
        width: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = row.session.id;
        let mut steps = div().flex().items_center().gap(px(4.)).overflow_hidden();
        if let Some(plan) = row.plan() {
            for entry in &plan.entries {
                let status = PlanStepStatus::from_wire(&entry.status);
                let compact = width <= px(1180.) && status == PlanStepStatus::Done;
                let color = match status {
                    PlanStepStatus::Done => cx.theme().success,
                    PlanStepStatus::Active => row.status.color(cx),
                    PlanStepStatus::Pending => cx.theme().muted_foreground,
                };
                steps = steps.child(
                    div()
                        .flex()
                        .items_center()
                        .min_w_0()
                        .gap(px(3.))
                        .px(px(if compact { 2. } else { 5. }))
                        .rounded(crate::ui::tokens::RADIUS_SM)
                        .text_size(crate::ui::tokens::TEXT_CAPTION)
                        .text_color(color)
                        .when(status == PlanStepStatus::Active, |el| {
                            el.bg(color.opacity(0.13))
                        })
                        .child(
                            app_icon(if status == PlanStepStatus::Done {
                                "icons/hugeicons/check.svg"
                            } else {
                                "icons/hugeicons/radio-button.svg"
                            })
                            .size(px(10.))
                            .text_color(color),
                        )
                        .when(!compact, |el| {
                            el.child(div().min_w_0().truncate().child(entry.content.clone()))
                        }),
                );
            }
        } else if row.facts.is_some() {
            steps = steps.child(subtle("没有 Plan", cx));
        }
        let by = if self.workspace.overview.group_by_project {
            row.session.harness.label().to_string()
        } else {
            format!("{} · {}", row.project, row.session.harness.label())
        };
        let content = flow_grid()
            .h_full()
            .child(
                div()
                    .w(px(20.))
                    .child(palette::harness_mark(row.session.harness, px(16.), cx)),
            )
            .child(
                cell(1.3)
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(row.session.title.clone()),
                    )
                    .child(subtle(by, cx).truncate()),
            )
            .child(cell(2.).child(steps))
            .child(cell(1.).truncate().text_size(px(12.)).child(row.current()))
            .when(width > px(900.), |el| {
                el.child(cell(0.9).child(output_chips(row, false, cx)))
            })
            .child(div().w(px(56.)).text_right().child(subtle(row.time(), cx)));
        Button::new(SharedString::from(format!("flow-{id}")))
            .focus_ring(false)
            .ghost()
            .w_full()
            .h(px(52.))
            .px_0()
            .rounded_none()
            .border_t_1()
            .border_color(cx.theme().border.opacity(0.5))
            .accessibility_label(row.session.title.clone())
            .child(content)
            .on_click(cx.listener(move |this, _, w, cx| this.select_session(id, w, cx)))
    }
}

fn flow_grid() -> Div {
    div()
        .w_full()
        .px(px(14.))
        .flex()
        .items_center()
        .gap(px(10.))
}

fn cell(weight: f32) -> Div {
    div()
        .min_w_0()
        .flex_basis(px(0.))
        .flex_grow(weight)
        .overflow_hidden()
}

pub(super) fn output_chips(row: &OverviewSession<'_>, detail: bool, cx: &Context<App>) -> Div {
    let mut strip = div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(4.))
        .overflow_hidden()
        .when(detail, |el| el.flex_wrap());
    let Some(facts) = row.facts else {
        return strip;
    };
    let prs = facts.outputs.references.iter().filter(|r| r.pull);
    let count = prs.clone().count() + facts.files.len();
    if count == 0 {
        return strip.when(!detail, |el| el.child(subtle("还没有", cx)));
    }
    let limit = if detail { count } else { count.min(2) };
    let chip = |index: usize, icon: &'static str, label: String| {
        Button::new(SharedString::from(format!(
            "output-{}-{detail}-{index}",
            row.session.id
        )))
        .focus_ring(false)
        .small()
        .ghost()
        .h(px(22.))
        .max_w_full()
        .min_w_0()
        .px(px(5.))
        .rounded(crate::ui::tokens::RADIUS_SM)
        .border_1()
        .border_color(cx.theme().border)
        .accessibility_label(label.clone())
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(app_icon(icon).size(px(12.)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::ui::tokens::TEXT_CAPTION)
                        .child(label),
                ),
        )
    };
    let n_prs = prs.clone().count().min(limit);
    for (i, r) in prs.take(limit).enumerate() {
        let url = format!(
            "https://github.com/{}/{}/pull/{}",
            r.owner, r.repo, r.number
        );
        strip = strip.child(
            chip(
                i,
                "icons/hugeicons/pull-request.svg",
                format!("#{}", r.number),
            )
            .tooltip(url.clone())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.open_url(&url);
            }),
        );
    }
    for (i, file) in facts.files.iter().take(limit - n_prs).enumerate() {
        let path = file.clone();
        let label = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        strip = strip.child(
            chip(n_prs + i, "icons/hugeicons/file.svg", label)
                .tooltip(path.display().to_string())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_with_system(&path);
                }),
        );
    }
    if count > limit {
        strip = strip.child(subtle(format!("+{}", count - limit), cx));
    }
    strip
}
