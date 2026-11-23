//! The same approval and receipt render for live requests and journal history.
use super::*;
use gpui_kit::component::FocusableExt;

#[derive(Clone, Copy)]
pub(super) enum ApprovalBody<'a> {
    Pending(Option<&'a str>),
    History,
}

impl App {
    pub(super) fn linked_execution(
        &self,
        run: Uuid,
        index: Option<usize>,
    ) -> Option<(usize, &ToolView)> {
        let index = index?;
        let view = self
            .controller
            .view
            .as_ref()?
            .runs
            .iter()
            .find(|r| r.run_id == run)?;
        Some((index, &view.view.tools.get(index)?.value))
    }

    pub(super) fn settled_permission(
        &self,
        run: Uuid,
        request: &Interaction,
        approval: &PermissionCard<'_>,
        tool: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = format!("interaction-{run}-{}", request.id);
        let execution = self.linked_execution(run, tool);
        let has_details = execution.is_some()
            || approval.reason.is_some()
            || !approval.paths.is_empty()
            || !approval.access.is_empty()
            || approval.has_details();
        let open = has_details && self.expanded_details.contains(&id);
        let muted = cx.theme().muted_foreground;
        let (label, icon, tone) = match (&request.state, &request.reply) {
            (InteractionState::Cancelled, _) => ("已取消", "icons/hugeicons/close.svg", muted),
            (InteractionState::Interrupted, _) => ("已中断", "icons/hugeicons/close.svg", muted),
            (_, Some(InteractionReply::Choice(id)))
                if matches!(id.as_str(), "approve" | "approve_session") =>
            {
                (
                    history::decision_label(request).unwrap_or("已允许"),
                    "icons/hugeicons/check.svg",
                    cx.theme().success,
                )
            }
            (_, Some(InteractionReply::Choice(id))) if id == "deny" => {
                ("已拒绝", "icons/hugeicons/close.svg", cx.theme().danger)
            }
            _ => (
                history::decision_label(request).unwrap_or("已处理"),
                "icons/hugeicons/shield.svg",
                muted,
            ),
        };
        let request_id = request.id.clone();
        let toggle_id = id.clone();
        let mut head = div()
            .min_w_0()
            .min_h(px(44.))
            .px(px(10.))
            .pl(px(14.))
            .py(px(6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.))
            .gap_y(px(4.))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex_basis(px(138.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        app_icon(icon)
                            .size(px(16.))
                            .flex_shrink_0()
                            .text_color(tone),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(label.to_owned()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child(approval.summary()),
                    ),
            );
        if let Some((index, tool)) = execution {
            head = head.child(self.approval_execution_status(run, index, tool, cx));
        }
        if has_details {
            head = head.child(
                Button::new(SharedString::from(format!("{id}-preview")))
                    .focus_ring(false)
                    .xsmall()
                    .ghost()
                    .compact()
                    .h(tokens::CONTROL_SM)
                    .px(px(8.))
                    .rounded(tokens::RADIUS_MD)
                    .toggled(open)
                    .accessibility_label(if open { "收起详情" } else { "查看详情" })
                    .child(
                        tokens::button_row(tokens::TEXT_CAPTION, px(4.))
                            .child(if open { "收起详情" } else { "查看详情" })
                            .child(
                                app_icon("icons/hugeicons/arrow-down.svg")
                                    .size(tokens::ICON_SM)
                                    .rotate(radians(if open { std::f32::consts::PI } else { 0. })),
                            ),
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.toggle_interaction_details(&toggle_id, run, &request_id, cx)
                    })),
            );
        }
        let theme = cx.theme();
        div()
            .min_w_0()
            .rounded(px(10.))
            .bg(theme.background.blend(theme.popover.opacity(0.575)))
            .shadow(palette::tool_shadow(cx, 1.))
            .child(head)
            .when(open, |card| {
                let body = div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .px(px(14.))
                    .pt(px(6.))
                    .pb(px(12.))
                    .border_t(px(0.5))
                    .border_color(cx.theme().border);
                let body =
                    self.approval_body(body, &id, approval, ApprovalBody::History, window, cx);
                let body = if let Some((index, tool)) = execution {
                    self.approval_execution(body, run, index, tool, cx)
                } else {
                    body
                };
                card.child(body)
            })
    }

    pub(super) fn approval_body(
        &self,
        card: Div,
        id: &str,
        approval: &PermissionCard<'_>,
        mode: ApprovalBody<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let history = matches!(mode, ApprovalBody::History);
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let mut card = card.when_some(approval.reason, |d, text| {
            d.child(
                div()
                    .when(!history, |p| p.ml(px(38.)))
                    .text_color(muted)
                    .text_size(px(13.))
                    .line_height(px(19.))
                    .child(text.to_owned()),
            )
        });
        if !approval.paths.is_empty() {
            card = card.child(
                div()
                    .min_w_0()
                    .px(px(8.))
                    .pt(px(8.))
                    .pb(px(6.))
                    .rounded(px(8.))
                    .bg(cx.theme().secondary)
                    .child(
                        div()
                            .text_size(crate::ui::tokens::TEXT_CAPTION)
                            .text_color(muted)
                            .child("涉及文件"),
                    )
                    .child(div().flex().flex_wrap().gap_x(px(8.)).children(
                        approval.paths.iter().map(|path| {
                            div()
                                .min_w_0()
                                .flex_basis(px(240.))
                                .max_w_full()
                                .flex_grow(1.)
                                .min_h(px(26.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .font_family(mono.clone())
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .child(
                                    app_icon(
                                        if approval.files.is_empty()
                                            && !matches!(
                                                approval.preview,
                                                Some(PermissionPreview::Diff { .. })
                                            )
                                        {
                                            "icons/hugeicons/file-code.svg"
                                        } else {
                                            "icons/hugeicons/file-edit.svg"
                                        },
                                    )
                                    .size(px(14.))
                                    .flex_shrink_0()
                                    .text_color(muted),
                                )
                                .child(div().min_w_0().truncate().child(path.label.clone()))
                                .when_some(path.counts, |d, (a, r)| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(cx.theme().success)
                                            .child(format!("+{a}")),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(cx.theme().danger)
                                            .child(format!("−{r}")),
                                    )
                                })
                        }),
                    )),
            );
        }
        for scope in &approval.access {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .child(scope.clone()),
            );
        }
        if !approval.has_details() {
            return card;
        }
        let key = format!("{id}-details");
        let inline = history || matches!(approval.preview, Some(PermissionPreview::Plan { .. }));
        let open = inline || self.expanded_details.contains(&key);
        if !inline {
            card = card.child(div().flex().child(self.detail_toggle(
                &key,
                if open { "收起详情" } else { "查看详情" }.into(),
                cx,
            )));
        }
        if open {
            for (i, file) in approval.files.iter().enumerate() {
                card = card.child(self.file_change(
                    &format!("{key}-{i}"),
                    file,
                    diff::FileChangeLayout::Named,
                    cx,
                ));
            }
            if let Some(preview) = approval.preview.clone() {
                card = card.child(self.permission_detail(id, preview, mode, window, cx));
            }
            if let Some(extra) = &approval.extra {
                card = card.child(super::super::transcript::code(
                    &format!("{key}-extra"),
                    extra,
                    cx,
                ));
            }
        }
        card
    }
}
