use super::*;
use gpui_kit::component::FocusableExt;

impl App {
    pub(super) fn inbox(
        &self,
        rows: &[OverviewSession<'_>],
        width: Pixels,
        cx: &Context<Self>,
    ) -> Div {
        let picked = rows
            .iter()
            .find(|r| Some(r.session.id) == self.workspace.inbox_selection)
            .unwrap_or(&rows[0]);
        let mut list = div().min_w_0().flex().flex_col().gap(px(4.));
        if !rows.iter().any(|r| r.status.counts_for_you()) {
            list = list.child(subtle("现在没有需要你处理的。", cx));
        }
        for status in STATES {
            let group = rows.iter().filter(|r| r.status == status);
            let count = group.clone().count();
            if count == 0 {
                continue;
            }
            let open = status.counts_for_you() || self.workspace.inbox_expanded.contains(&status);
            let heading = status_heading(status, count, false, cx);
            if status.counts_for_you() {
                list = list.child(heading);
            } else {
                list = list.child(
                    Button::new(("inbox-fold", status as usize))
                        .focus_ring(false)
                        .small()
                        .ghost()
                        .w_full()
                        .h(px(34.))
                        .rounded(crate::ui::tokens::RADIUS_LG)
                        .bg(cx.theme().secondary)
                        .accessibility_label(format!(
                            "{} {} {count}",
                            if open { "收起" } else { "展开" },
                            status.label()
                        ))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(heading)
                                .child(
                                    app_icon(if open {
                                        "icons/hugeicons/arrow-down.svg"
                                    } else {
                                        "icons/hugeicons/arrow-right.svg"
                                    })
                                    .size(px(12.)),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.workspace.inbox_expanded.remove(&status) {
                                this.workspace.inbox_expanded.insert(status);
                            }
                            cx.notify();
                        })),
                );
            }
            if !open {
                continue;
            }
            for row in group {
                let id = row.session.id;
                let text = row.plan().map_or_else(
                    || row.current(),
                    |p| {
                        let done = p
                            .entries
                            .iter()
                            .filter(|e| {
                                PlanStepStatus::from_wire(&e.status) == PlanStepStatus::Done
                            })
                            .count();
                        let active = p
                            .entries
                            .iter()
                            .find(|e| {
                                PlanStepStatus::from_wire(&e.status) == PlanStepStatus::Active
                            })
                            .or_else(|| {
                                p.entries.iter().find(|e| {
                                    PlanStepStatus::from_wire(&e.status) == PlanStepStatus::Pending
                                })
                            });
                        format!(
                            "{}/{} · {}",
                            done,
                            p.entries.len(),
                            active.map(|e| e.content.as_str()).unwrap_or("全部完成")
                        )
                    },
                );
                list = list.child(
                    Button::new(SharedString::from(format!("inbox-{id}")))
                        .focus_ring(false)
                        .ghost()
                        .w_full()
                        .h(px(46.))
                        .px(px(10.))
                        .rounded(crate::ui::tokens::RADIUS_LG)
                        .selected(id == picked.session.id)
                        .accessibility_label(row.session.title.clone())
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(palette::harness_mark(row.session.harness, px(20.), cx))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(div().truncate().child(row.session.title.clone()))
                                        .child(subtle(text, cx).truncate()),
                                )
                                .child(subtle(row.time(), cx)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace.inbox_selection = Some(id);
                            cx.notify();
                        })),
                );
            }
        }
        let id = picked.session.id;
        let has_files = picked
            .facts
            .is_some_and(|f| !f.files.is_empty() || f.outputs.references.iter().any(|r| r.pull));
        let details = div()
            .flex_1()
            .min_w_0()
            .px(px(24.))
            .pt(px(20.))
            .pb(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(picked.status.color(cx))
                    .text_size(px(12.))
                    .child(picked.status.dot(cx))
                    .child(picked.status.label()),
            )
            .child(
                div()
                    .mt(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(palette::harness_mark(picked.session.harness, px(18.), cx))
                    .child(picked.session.title.clone()),
            )
            .child(subtle(
                format!("{} · {}", picked.project, picked.session.harness.label()),
                cx,
            ))
            .child(div().my(px(14.)).child(picked.current()))
            .when(has_files, |el| {
                el.child(subtle("可以收的", cx))
                    .child(flow::output_chips(picked, true, cx))
            })
            .when_some(picked.plan(), |el, plan| {
                el.child(header::plan::checklist(
                    plan,
                    Some(picked.session.state),
                    cx,
                ))
            });
        let detail = table(cx)
            .mt(px(16.))
            .min_h(px(420.))
            .flex()
            .flex_col()
            .child(details)
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_end()
                    .px(px(20.))
                    .pt(px(14.))
                    .pb(px(18.))
                    .child(
                        Button::new("inbox-open")
                            .focus_ring(false)
                            .label("打开会话")
                            .on_click(
                                cx.listener(move |this, _, w, cx| this.select_session(id, w, cx)),
                            ),
                    ),
            );
        let layout = div().mt(px(8.)).flex().items_start().gap(px(20.));
        if width <= px(900.) {
            layout
                .flex_col()
                .child(list.w_full())
                .child(detail.w_full())
        } else {
            layout
                .child(list.flex_basis(px(0.)).flex_grow(0.8).min_w(px(280.)))
                .child(detail.min_w_0().flex_basis(px(0.)).flex_grow(1.2))
        }
    }
}
