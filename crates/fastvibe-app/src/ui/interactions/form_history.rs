use super::*;
use gpui_kit::base::SelectableText;
use gpui_kit::base::motion::{Easing, Transition, transition};
use gpui_kit::component::FocusableExt;

struct SettledForm<'a> {
    title: &'a str,
    status: String,
    accepted: bool,
    reopen: Option<String>,
    answers: Vec<(&'a FormField, &'a AnswerRecord)>,
}

impl<'a> SettledForm<'a> {
    fn from_request(request: &'a Interaction) -> Option<Self> {
        let InteractionBody::Form {
            server,
            url,
            page,
            fields,
            ..
        } = &request.body
        else {
            return None;
        };
        if request.state == InteractionState::Pending {
            return None;
        }
        let resolved = request.state == InteractionState::Resolved;
        let opened = resolved
            && url.is_some()
            && matches!(&request.reply, Some(InteractionReply::Choice(id)) if id == "open");
        let completed = resolved
            && (opened || request.reply.is_none())
            && page.as_ref().is_some_and(|p| p.completed);
        let waiting = opened && page.as_ref().is_some_and(|p| !p.completed);
        let web = url
            .as_deref()
            .and_then(fastvibe_core::harness::form_web_target);
        let site = || {
            web.as_ref()
                .and_then(elicitation::site_name)
                .unwrap_or("浏览器")
        };
        let status = match request.state {
            InteractionState::Cancelled => "已取消".into(),
            InteractionState::Interrupted => "已中断".into(),
            _ if waiting => format!("等待在 {} 中完成", site()),
            _ if completed => "页面操作已完成".into(),
            _ if opened => format!("已打开 {}", site()),
            _ => history::decision_label(request)
                .unwrap_or("已处理")
                .to_owned(),
        };
        let answers = match &request.reply {
            Some(InteractionReply::Answers(given)) if resolved && url.is_none() => fields
                .iter()
                .filter_map(|f| given.get(&f.id).map(|answer| (f, answer)))
                .collect(),
            _ => Vec::new(),
        };
        Some(Self {
            title: server.as_deref().unwrap_or(if url.is_some() {
                "外部页面"
            } else {
                "补充信息"
            }),
            status,
            accepted: opened
                || completed
                || (resolved
                    && url.is_none()
                    && matches!(
                        &request.reply,
                        Some(InteractionReply::Submitted | InteractionReply::Answers(_))
                    )),
            reopen: web.filter(|_| waiting).map(Into::into),
            answers,
        })
    }
}

impl App {
    pub(super) fn settled_elicitation(
        &self,
        run: Uuid,
        request: &Interaction,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let form = SettledForm::from_request(request)?;
        let muted = cx.theme().muted_foreground;
        let open = !form.answers.is_empty() && self.expanded_details.contains(id);
        let mut head = div()
            .flex()
            .items_center()
            .min_w_0()
            .min_h(px(44.))
            .gap(px(10.))
            .pl(px(16.))
            .pr(px(10.))
            .py(px(10.))
            .child(
                app_icon("icons/hugeicons/plug.svg")
                    .size(px(16.))
                    .flex_shrink_0()
                    .text_color(if form.accepted {
                        cx.theme().success
                    } else {
                        muted
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(form.title.to_owned()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .ml(px(-4.))
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(format!("· {}", form.status)),
            );
        if let Some(url) = form.reopen {
            head = head
                .child(Spinner::new().with_size(px(14.)).color(muted))
                .child(div().flex_1())
                .child(
                    Button::new(SharedString::from(format!("{id}-reopen")))
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .h(px(28.))
                        .rounded(px(6.))
                        .icon(app_icon("icons/hugeicons/link-square.svg").size(px(14.)))
                        .label("重新打开")
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                );
        }
        if !form.answers.is_empty() {
            let key = id.to_owned();
            let request_id = request.id.clone();
            let action = if open { "收起回答" } else { "查看回答" };
            let angle = transition(
                SharedString::from(format!("{id}-chevron")),
                f32::from(open),
                Transition::new(Duration::from_millis(160)).easing(Easing::Ease),
                window,
                cx,
            );
            head = head.child(div().flex_1()).child(
                Button::new(SharedString::from(format!("{id}-answers")))
                    .focus_ring(false)
                    .ghost()
                    .xsmall()
                    .compact()
                    .h(tokens::CONTROL_SM)
                    .pl(px(10.))
                    .pr(px(8.))
                    .rounded(tokens::RADIUS_MD)
                    .accessibility_label(action)
                    .child(
                        tokens::button_row(tokens::TEXT_CAPTION, px(4.))
                            .child(action)
                            .child(
                                app_icon("icons/hugeicons/arrow-down.svg")
                                    .size(tokens::ICON_SM)
                                    .rotate(radians(angle * std::f32::consts::PI)),
                            ),
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.toggle_interaction_details(&key, run, &request_id, cx);
                    })),
            );
        }
        let theme = cx.theme();
        Some(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .rounded(px(10.))
                .bg(theme.background.blend(theme.popover.opacity(0.575)))
                .shadow(palette::tool_shadow(cx, 1.))
                .line_height(px(20.))
                .child(head)
                .when(open, |card| {
                    card.child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .pl(px(42.))
                            .pr(px(16.))
                            .pb(px(12.))
                            .text_size(crate::ui::tokens::TEXT_CAPTION)
                            .children(form.answers.into_iter().enumerate().map(
                                |(i, (field, answer))| {
                                    let row =
                                        div().flex().min_w_0().items_start().gap(px(16.)).child(
                                            div()
                                                .w(px(132.))
                                                .flex_shrink_0()
                                                .text_color(muted)
                                                .child(field.label().to_owned()),
                                        );
                                    let value = div().min_w_0().flex_1();
                                    row.child(match answer {
                                        AnswerRecord::Visible(parts)
                                            if !field.has_private_input() =>
                                        {
                                            value.child(SelectableText::new(
                                                SharedString::from(format!("{id}-value-{i}")),
                                                parts.join(", "),
                                            ))
                                        }
                                        _ => value.text_color(muted).child("已填写"),
                                    })
                                },
                            )),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::SettledForm;
    use fastvibe_core::harness::model::{
        AnswerRecord, InteractionReply, InteractionResponse, InteractionState,
    };
    use fastvibe_core::harness::{HarnessId, HarnessRequest, RequestKind};
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn external_page_labels_keep_the_site_and_reopen_uses_the_full_address() {
        for (target, expected) in [
            (
                "https://login.eu.example.co.uk/consent?step=2",
                "example.co.uk",
            ),
            ("https://account.github.io/auth", "github.io"),
            ("http://127.0.0.1:8888/a", "127.0.0.1"),
            ("http://[::1]:8000/consent", "[::1]"),
            ("https://localhost/a", "localhost"),
        ] {
            let mut request = HarnessRequest {
                harness: HarnessId::ClaudeCode, kind: RequestKind::Elicitation,
                request_id: "go".into(), wire_id: json!("go"), method: "elicitation".into(),
                params: json!({"mcp_server_name":"calendar","mode":"url","url":target,"elicitation_id":"login"}),
            }.interaction();
            request.reply = Some(InteractionReply::Choice("open".into()));
            request.state = InteractionState::Resolved;
            let form = SettledForm::from_request(&request).unwrap();
            assert_eq!(form.status, format!("等待在 {expected} 中完成"));
            assert_eq!(form.reopen.as_deref(), Some(target));
            assert!(form.answers.is_empty());
        }
    }

    #[test]
    fn history_offers_only_acknowledged_answers_in_the_original_field_order() {
        let mut request = HarnessRequest {
            harness: HarnessId::Codex, kind: RequestKind::Elicitation,
            request_id: "form".into(), wire_id: json!(1), method: "elicitation".into(),
            params: json!({"serverName":"calendar","requestedSchema":{"type":"object","properties":{
                "zone":{"type":"string","title":"Region","enum":["ap"],"enumNames":["Asia Pacific"]},
                "skip":{"type":"string","default":"not an answer"},
                "count":{"type":"integer","title":"Retries"}
            }}}),
        }.interaction();
        let response = InteractionResponse::Form(BTreeMap::from([
            ("count".into(), json!(0)),
            ("zone".into(), json!("ap")),
        ]));
        request.reply = request.recordable_reply(&response);
        assert!(SettledForm::from_request(&request).is_none());
        request.state = InteractionState::Resolved;
        let form = SettledForm::from_request(&request).unwrap();
        assert_eq!(
            (form.title, form.status.as_str(), form.accepted),
            ("calendar", "已提交", true)
        );
        assert_eq!(
            form.answers
                .iter()
                .map(|(f, answer)| (f.label(), (*answer).clone()))
                .collect::<Vec<_>>(),
            [
                ("Region", AnswerRecord::Visible(vec!["Asia Pacific".into()])),
                ("Retries", AnswerRecord::Visible(vec!["0".into()]))
            ]
        );
        request.state = InteractionState::Interrupted;
        assert!(
            SettledForm::from_request(&request)
                .unwrap()
                .answers
                .is_empty()
        );
        request.state = InteractionState::Resolved;
        request.reply = Some(InteractionReply::Submitted);
        let legacy = SettledForm::from_request(&request).unwrap();
        assert!(legacy.answers.is_empty() && legacy.accepted);
        request.reply = Some(InteractionReply::Choice("decline".into()));
        let declined = SettledForm::from_request(&request).unwrap();
        assert_eq!(declined.status, "已拒绝");
        assert!(declined.answers.is_empty() && !declined.accepted);
    }
}
