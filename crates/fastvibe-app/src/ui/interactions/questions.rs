//! Question cards share one draft and dispatch path across pointer and keyboard input.
use super::*;
use gpui_kit::component::FocusableExt;

#[derive(Default)]
pub(super) struct QuestionDraft {
    selected: Vec<String>,
    own: bool,
}

impl QuestionDraft {
    fn choose(&mut self, q: &Question, value: &str) {
        if !q.multiple {
            self.own = false;
            self.selected.clear();
        }
        if self.selected.iter().any(|v| v == value) {
            self.selected.retain(|v| v != value);
        } else {
            self.selected.push(value.to_owned());
        }
    }

    fn choose_own(&mut self, q: &Question) {
        if !q.multiple {
            self.selected.clear();
        }
        self.own = !q.multiple || q.options.is_empty() || !self.own;
    }

    fn values(&self, q: &Question, text: &str) -> Vec<String> {
        let mut values: Vec<_> = q
            .options
            .iter()
            .filter(|choice| self.selected.contains(&choice.id))
            .map(|choice| choice.id.clone())
            .collect();
        let text = text.trim();
        if q.allow_text && (self.own || q.options.is_empty()) && !text.is_empty() {
            if !q.multiple {
                values.clear();
            }
            values.push(text.to_owned());
        }
        values
    }
}

impl InteractionForm {
    pub(super) fn restore_answers(
        &mut self,
        request: &Interaction,
        receipt: &InteractionReply,
        w: &mut Window,
        cx: &mut Context<App>,
    ) {
        let (InteractionBody::Questions(qs), InteractionReply::Answers(records)) =
            (&request.body, receipt)
        else {
            return;
        };
        for q in qs {
            let Some(AnswerRecord::Visible(values)) = records.get(&q.id) else {
                continue;
            };
            let draft = self.drafts.entry(q.id.clone()).or_default();
            for value in values {
                if let Some(option) = q.options.iter().find(|o| &o.label == value) {
                    draft.choose(q, &option.id);
                } else if let Some(input) = self.inputs.get(&q.id) {
                    draft.choose_own(q);
                    input.update(cx, |s, cx| s.set_value(value.clone(), w, cx));
                }
            }
        }
    }

    pub(super) fn answer(&self, q: &Question, cx: &Context<App>) -> Vec<String> {
        let text = self
            .inputs
            .get(&q.id)
            .map(|i| i.read(cx).value())
            .unwrap_or_default();
        self.drafts
            .get(&q.id)
            .unwrap_or(&QuestionDraft::default())
            .values(q, &text)
    }
}

impl App {
    pub(in crate::ui) fn edit_question_answer(
        &mut self,
        session: Uuid,
        item: Uuid,
        reply: &fastvibe_core::session::QueuedQuestionReply,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let run = reply.run_id;
        let Some((index, request)) = self
            .controller
            .view
            .as_ref()
            .and_then(|v| v.runs.iter().find(|r| r.run_id == run))
            .and_then(|r| {
                r.view.interactions.iter().enumerate().find(|(_, i)| {
                    i.value.id == reply.request_id && i.value.state == InteractionState::Pending
                })
            })
            .map(|(i, r)| (i, r.value.clone()))
        else {
            return;
        };
        if let Err(e) = self.controller.repo.remove_queued(session, item) {
            self.report(e, w, cx);
            return;
        }
        self.reload_pane(w, cx);
        self.forms.remove(&(run, request.id.clone()));
        self.ensure_form(run, &request, w, cx);
        if let Some(form) = self.forms.get_mut(&(run, request.id.clone())) {
            form.restore_answers(&request, &reply.receipt, w, cx);
            let focus = form.focus.clone();
            w.defer(cx, move |w, cx| focus.focus(w, cx));
        }
        if let Some(row) = self
            .display_rows
            .iter()
            .position(|r| matches!(r, DisplayRow::Interaction { run_id, index: i, .. } if *run_id == run && *i == index))
        {
            self.scroller.update(cx, |s, cx| {
                s.remeasure_items(row..row + 1, cx);
                s.scroll_to_item(row, cx)
            });
        }
        self.catalog_changed(w, cx);
    }

    pub(super) fn advance_question(
        &mut self,
        run_id: Uuid,
        request: &Interaction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let InteractionBody::Questions(qs) = &request.body else {
            return;
        };
        let key = (run_id, request.id.clone());
        let Some(form) = self.forms.get(&key) else {
            return;
        };
        if let Some(q) = qs.get(form.active_question)
            && !advance_ready(q, &form.answer(q, cx), form.active_question, qs.len())
        {
            return;
        }
        let next = form.active_question + 1;
        if next < qs.len() {
            self.show_question(&key, next, w, cx);
        } else {
            self.submit_form(run_id, request, w, cx);
        }
    }

    fn show_question(
        &mut self,
        key: &(Uuid, String),
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self.forms.get_mut(key) {
            if form.active_question == index {
                return;
            }
            form.active_question = index;
            form.error = None;
            if form.focus.contains_focused(w, cx) {
                form.focus.focus(w, cx);
            }
            self.remeasure_interaction(key.0, &key.1, cx);
            cx.notify();
        }
    }

    pub(super) fn toggle_question_option(
        &mut self,
        key: &(Uuid, String),
        q: &Question,
        value: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.forms.get_mut(key) else {
            return;
        };
        let draft = form.drafts.entry(q.id.clone()).or_default();
        let was_open = draft.own;
        draft.choose(q, value);
        if !q.multiple
            && let Some(input) = form.inputs.get(&q.id)
        {
            input.update(cx, |i, cx| i.set_value("", w, cx));
        }
        form.error = None;
        if was_open != draft.own {
            self.remeasure_interaction(key.0, &key.1, cx);
        }
        cx.notify();
    }

    pub(super) fn choose_own_answer(
        &mut self,
        key: &(Uuid, String),
        q: &Question,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.forms.get_mut(key) else {
            return;
        };
        let Some(input) = form.inputs.get(&q.id).cloned() else {
            return;
        };
        let draft = form.drafts.entry(q.id.clone()).or_default();
        draft.choose_own(q);
        if draft.own {
            w.defer(cx, move |w, cx| input.update(cx, |i, cx| i.focus(w, cx)));
        } else {
            input.update(cx, |i, cx| i.set_value("", w, cx));
        }
        form.error = None;
        self.remeasure_interaction(key.0, &key.1, cx);
        cx.notify();
    }

    fn skip_question(
        &mut self,
        run_id: Uuid,
        request: &Interaction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (run_id, request.id.clone());
        let InteractionBody::Questions(qs) = &request.body else {
            return;
        };
        let Some(form) = self.forms.get_mut(&key) else {
            return;
        };
        let Some(q) = qs.get(form.active_question).filter(|q| q.skippable) else {
            return;
        };
        form.drafts.remove(&q.id);
        if let Some(input) = form.inputs.get(&q.id) {
            input.update(cx, |i, cx| i.set_value("", w, cx));
        }
        let next = form.active_question + 1;
        if next < qs.len() {
            self.show_question(&key, next, w, cx);
        } else {
            self.submit_form(run_id, request, w, cx);
        }
    }

    pub(super) fn question_card(
        &self,
        mut card: Div,
        run_id: Uuid,
        request: &Interaction,
        disabled: bool,
        badge: AnyElement,
        cx: &Context<Self>,
    ) -> Div {
        let InteractionBody::Questions(qs) = &request.body else {
            return card;
        };
        let key = (run_id, request.id.clone());
        let form = &self.forms[&key];
        let index = form.active_question;
        let total = qs.len();
        let id = format!("interaction-{run_id}-{}", request.id);
        let muted = cx.theme().muted_foreground;
        let q = qs.get(index);
        let title = q
            .map(|q| q.text.as_str())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(&request.title);
        card = card.child(
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .child(
                    app_icon("icons/hugeicons/message-square-plus.svg")
                        .size(px(16.))
                        .mt(px(2.))
                        .text_color(muted),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title.to_owned()),
                        )
                        .child(div().flex().items_center().gap(px(8.)).child(badge).when(
                            total > 1,
                            |row| {
                                row.child(
                                    div()
                                        .text_size(crate::ui::tokens::TEXT_CAPTION)
                                        .text_color(muted)
                                        .child(format!("第 {} / {total} 题", index + 1)),
                                )
                            },
                        )),
                ),
        );

        if total > 1 {
            card = card.child(div().flex().flex_wrap().gap(px(4.)).children(
                qs.iter().enumerate().map(|(i, question)| {
                    let key = key.clone();
                    let label = question
                        .title
                        .clone()
                        .filter(|t| !t.trim().is_empty())
                        .unwrap_or_else(|| format!("问题 {}", i + 1));
                    let active = i == index;
                    let answered = !form.answer(question, cx).is_empty();
                    div()
                        .id(SharedString::from(format!("{id}-tab-{i}")))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .text_size(px(12.))
                        .text_color(muted)
                        .when(active, |tab| {
                            tab.bg(cx.theme().secondary)
                                .text_color(cx.theme().foreground)
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .when(!disabled, |tab| {
                            tab.tab_index(0)
                                .cursor_pointer()
                                .focus_visible(|s| s.bg(cx.theme().secondary))
                                .hover(|s| s.bg(cx.theme().secondary))
                                .on_click(cx.listener(move |app, _, w, cx| {
                                    app.show_question(&key, i, w, cx)
                                }))
                        })
                        .when(answered, |tab| {
                            tab.child(
                                app_icon("icons/hugeicons/check.svg")
                                    .size(px(12.))
                                    .text_color(cx.theme().success),
                            )
                        })
                        .child(label)
                }),
            ));
        }
        if let Some(q) = q {
            let draft = form.drafts.get(&q.id);
            let mut options = div().flex().flex_col().gap(px(6.));
            for (i, option) in q.options.iter().enumerate() {
                let form_key = key.clone();
                let question = q.clone();
                let value = option.id.clone();
                let selected = draft.is_some_and(|draft| draft.selected.contains(&value));
                let (label, recommended) = split_recommended_tag(&option.label);
                let row = answer_row(format!("{id}-q{index}-o{i}"), selected, disabled, cx)
                    .child(answer_number(i + 1, selected, q.multiple, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_baseline()
                                    .gap(px(6.))
                                    .text_size(px(13.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label.to_owned())
                                    .when_some(recommended, |row, tag| {
                                        row.child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(muted)
                                                .child(format!("({tag})")),
                                        )
                                    }),
                            )
                            .when_some(option.description.clone(), |row, desc| {
                                row.child(
                                    div()
                                        .text_size(px(12.))
                                        .line_height(px(16.))
                                        .text_color(muted)
                                        .child(desc),
                                )
                            }),
                    )
                    .when(!disabled, |row| {
                        row.on_click(cx.listener(move |app, _, w, cx| {
                            app.toggle_question_option(&form_key, &question, &value, w, cx)
                        }))
                    });
                options = options.child(row);
            }
            if let Some(input) = form.inputs.get(&q.id) {
                let own = q.options.is_empty() || draft.is_some_and(|draft| draft.own);
                if !q.options.is_empty() {
                    let form_key = key.clone();
                    let question = q.clone();
                    options = options.child(
                        answer_row(format!("{id}-q{index}-other"), own, disabled, cx)
                            .child(answer_number(q.options.len() + 1, own, q.multiple, cx))
                            .child(div().text_size(px(13.)).child("其他回答"))
                            .when(!disabled, |row| {
                                row.on_click(cx.listener(move |app, _, w, cx| {
                                    app.choose_own_answer(&form_key, &question, w, cx)
                                }))
                            }),
                    );
                }
                if own {
                    options = options.child(
                        Input::new(input)
                            .focus_ring(false)
                            .small()
                            .disabled(disabled),
                    );
                }
            }
            card = card.child(options);
        }

        let current = q.map(|q| form.answer(q, cx)).unwrap_or_default();
        let answered = !current.is_empty();
        let has_next = index + 1 < total;
        let skip = q.is_some_and(|q| q.skippable) && (total == 1 || has_next || answered);
        let ready = q.is_none_or(|q| advance_ready(q, &current, index, total));
        let main = if has_next {
            "下一题"
        } else if total != 1
            && qs
                .iter()
                .all(|q| q.skippable && form.answer(q, cx).is_empty())
        {
            "全部跳过"
        } else {
            "提交回答"
        };
        let skip_request = request.clone();
        let advance = request.clone();
        let guide = match q.map(|q| (q.options.is_empty(), q.multiple, q.allow_text)) {
            Some((true, _, true)) => "输入你的回答",
            Some((_, true, true)) => "可选择多项，也可补充回答",
            Some((_, true, false)) => "可选择多项",
            Some((_, false, true)) => "选择一项，或输入自己的回答",
            Some(_) => "选择一项",
            None => "",
        };
        card.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(6.))
                .min_h(px(44.))
                .mx(px(-12.))
                .mb(px(-12.))
                .px(px(12.))
                .border_t(px(0.5))
                .border_color(cx.theme().border)
                .child(div().text_size(px(12.)).text_color(muted).child(guide))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(skip, |row| {
                            row.child(
                                Button::new(SharedString::from(format!("{id}-skip")))
                                    .focus_ring(false)
                                    .ghost()
                                    .small()
                                    .label("跳过")
                                    .disabled(disabled)
                                    .on_click(cx.listener(move |app, _, w, cx| {
                                        app.skip_question(run_id, &skip_request, w, cx)
                                    })),
                            )
                        })
                        .child(
                            Button::new(SharedString::from(format!("{id}-advance")))
                                .focus_ring(false)
                                .primary()
                                .small()
                                .h(px(28.))
                                .rounded(px(6.))
                                .label(main)
                                .disabled(disabled || !ready)
                                .on_click(cx.listener(move |app, _, w, cx| {
                                    app.advance_question(run_id, &advance, w, cx)
                                })),
                        ),
                ),
        )
    }
}

fn advance_ready(q: &Question, answer: &[String], index: usize, total: usize) -> bool {
    !answer.is_empty() || (q.skippable && total > 1 && index + 1 == total)
}

fn answer_row(id: String, selected: bool, disabled: bool, cx: &Context<App>) -> Stateful<Div> {
    let accent = cx.theme().info;
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .gap(px(10.))
        .min_h(px(40.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(8.))
        .border(px(1.))
        .border_color(if selected { accent } else { cx.theme().border })
        .when(selected, |row| row.bg(palette::tint(accent, 0.06)))
        .when(disabled, |row| row.opacity(0.5))
        .when(!disabled, |row| {
            row.tab_index(0)
                .cursor_pointer()
                .hover(move |s| s.bg(palette::tint(accent, 0.08)))
        })
}

fn answer_number(n: usize, selected: bool, multiple: bool, cx: &Context<App>) -> Div {
    div()
        .size(px(20.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .when(multiple, |n| n.rounded(crate::ui::tokens::RADIUS_SM))
        .when(!multiple, |n| n.rounded_full())
        .border_1()
        .border_color(if selected {
            cx.theme().info
        } else {
            cx.theme().input
        })
        .text_size(px(11.))
        .text_color(cx.theme().muted_foreground)
        .when(selected, |n| {
            n.bg(cx.theme().info).text_color(cx.theme().info_foreground)
        })
        .child(n.to_string())
}

#[cfg(test)]
mod tests {
    use super::{QuestionDraft, advance_ready};
    use fastvibe_core::harness::model::{Choice, Question};

    fn question(multiple: bool) -> Question {
        Question {
            id: "checks".into(),
            title: None,
            text: "Which checks?".into(),
            options: ["lint", "test", "build"]
                .map(|id| Choice {
                    id: id.into(),
                    label: id.into(),
                    description: None,
                })
                .into(),
            multiple,
            allow_text: true,
            skippable: true,
            secret: false,
        }
    }

    #[test]
    fn single_choice_and_own_answer_replace_each_other_before_submission() {
        let q = question(false);
        let mut draft = QuestionDraft::default();
        draft.choose(&q, "test");
        draft.choose(&q, "test");
        assert_eq!(draft.values(&q, ""), ["test"]);
        draft.choose_own(&q);
        assert!(draft.values(&q, "  ").is_empty());
        assert_eq!(draft.values(&q, "  my answer\n"), ["my answer"]);
        draft.choose(&q, "lint");
        assert_eq!(draft.values(&q, "previous input"), ["lint"]);
    }

    #[test]
    fn multiple_answers_follow_option_order_then_optional_text() {
        let q = question(true);
        let mut draft = QuestionDraft::default();
        draft.choose(&q, "build");
        draft.choose_own(&q);
        draft.choose(&q, "lint");
        assert_eq!(draft.values(&q, "  custom  "), ["lint", "build", "custom"]);
        draft.choose_own(&q);
        assert_eq!(draft.values(&q, "custom"), ["lint", "build"]);
        draft.choose(&q, "build");
        assert_eq!(draft.values(&q, ""), ["lint"]);
    }

    #[test]
    fn only_the_last_optional_step_in_a_batch_has_an_unanswered_submit_action() {
        let mut q = question(false);
        assert!(!advance_ready(&q, &[], 0, 1));
        assert!(!advance_ready(&q, &[], 0, 2));
        assert!(advance_ready(&q, &[], 1, 2));
        q.skippable = false;
        assert!(!advance_ready(&q, &[], 1, 2));
        assert!(advance_ready(&q, &["test".into()], 0, 2));
    }
}
