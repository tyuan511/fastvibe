//! Render acknowledged answers with their question, in the original question order.
use super::*;
use gpui_kit::base::SelectableText;

pub(super) fn choice_label(choice: &Choice) -> &str {
    match (choice.id.as_str(), choice.label.as_str()) {
        ("approve", "Allow") => "允许一次",
        ("approve", "Allow for turn") => "本轮允许",
        ("approve_session", "Allow for session") => "本会话允许",
        ("deny", "Deny") => "拒绝",
        ("cancel", "Cancel") => "取消",
        (_, label) => label,
    }
}

pub(super) fn decision_label(request: &Interaction) -> Option<&str> {
    if request.reply.is_none()
        && matches!(&request.body, InteractionBody::Form {page: Some(page), ..} if page.completed)
    {
        return Some("页面操作已完成");
    }
    match (&request.body, request.reply.as_ref()?) {
        (
            InteractionBody::Form {
                fields, url: None, ..
            },
            InteractionReply::Submitted,
        ) if fields.is_empty() => Some("已确认"),
        (
            InteractionBody::Form { .. },
            InteractionReply::Submitted | InteractionReply::Answers(_),
        ) => Some("已提交"),
        (
            InteractionBody::Form {
                page: Some(page), ..
            },
            InteractionReply::Choice(id),
        ) if id == "open" => Some(if page.completed {
            "页面操作已完成"
        } else {
            "等待在浏览器中完成"
        }),
        (InteractionBody::Form { .. }, InteractionReply::Choice(id)) => match id.as_str() {
            "decline" => Some("已拒绝"),
            "open" => Some("已确认打开链接"),
            _ => None,
        },
        (_, InteractionReply::Cancel) => Some("已取消"),
        (InteractionBody::Permission { choices, .. }, InteractionReply::Choice(id)) => {
            let choice = choices.iter().find(|c| &c.id == id)?;
            Some(match id.as_str() {
                "approve" if choice.label == "Allow for turn" => "本轮已允许",
                "approve" => "已允许一次",
                "approve_session" => "本会话已允许",
                "deny" => "已拒绝",
                "cancel" => "已取消",
                _ => choice_label(choice),
            })
        }
        (InteractionBody::Dialog { choices }, InteractionReply::Choice(id)) => {
            choices.iter().find(|c| &c.id == id).map(choice_label)
        }
        _ => None,
    }
}

pub(super) fn answered(
    id: &str,
    questions: &[Question],
    answers: &BTreeMap<String, AnswerRecord>,
    cx: &Context<App>,
) -> Div {
    let muted = cx.theme().muted_foreground;
    let given = questions
        .iter()
        .filter(|q| answers.contains_key(&q.id))
        .count();
    let title = match (given, questions.len()) {
        (0, _) => "已跳过".to_owned(),
        (1, 1) => "已回答问题".to_owned(),
        (_, total) => format!("已回答 {given} / {total} 题"),
    };
    div()
        .min_w_0()
        .rounded(px(10.))
        .border(px(0.5))
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .child(
            div()
                .flex()
                .items_center()
                .min_h(px(44.))
                .pl(px(16.))
                .pt(px(10.))
                .gap(px(10.))
                .child(
                    app_icon(if given == 0 {
                        "icons/hugeicons/close.svg"
                    } else {
                        "icons/hugeicons/check.svg"
                    })
                    .size(px(16.))
                    .text_color(if given == 0 {
                        muted
                    } else {
                        cx.theme().success
                    }),
                )
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(13.))
                        .child(title),
                ),
        )
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.))
                .pt(px(2.))
                .pb(px(12.))
                .pl(px(42.))
                .pr(px(16.))
                .children(questions.iter().enumerate().map(|(i, question)| {
                    let field = div().min_w_0().flex().flex_col().gap(px(1.)).child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(muted)
                            .child(SelectableText::new(
                                SharedString::from(format!("{id}-question-{i}")),
                                question.text.clone(),
                            )),
                    );
                    match answers.get(&question.id) {
                        Some(AnswerRecord::Visible(values)) if !question.secret => field.child(
                            div()
                                .min_w_0()
                                .text_size(px(13.))
                                .line_height(px(20.))
                                .child(SelectableText::new(
                                    SharedString::from(format!("{id}-answer-{i}")),
                                    values.join("、"),
                                )),
                        ),
                        Some(_) => field.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(13.))
                                .text_color(muted)
                                .child(
                                    app_icon("icons/hugeicons/shield.svg")
                                        .size(crate::ui::tokens::ICON_SM),
                                )
                                .child("私密回答"),
                        ),
                        None => field.child(
                            div()
                                .text_size(px(13.))
                                .line_height(px(20.))
                                .text_color(muted)
                                .child("已跳过"),
                        ),
                    }
                })),
        )
}
