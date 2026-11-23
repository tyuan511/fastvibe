mod elicitation;
mod form_history;
mod history;
mod keys;
mod permission;
mod plan;
mod questions;
use super::*;
use fastvibe_app::presentation::{
    PermissionCard, PermissionPreview, SessionStatus, plan_revision, split_recommended_tag, web_url,
};
use fastvibe_core::harness::model::*;
use fastvibe_core::harness::{ConfigValue, RunState, approval::ApprovalMode};
pub(super) use keys::CardKey;
use questions::QuestionDraft;
use std::collections::BTreeMap;
use std::rc::Rc;

pub(super) struct InteractionForm {
    inputs: HashMap<String, Entity<InputState>>,
    drafts: HashMap<String, QuestionDraft>,
    focus: FocusHandle,
    active_question: usize,
    build_mode: Option<ApprovalMode>,
    build_mode_focus: Vec<(ApprovalMode, FocusHandle)>,
    fields: elicitation::FieldDrafts,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl App {
    pub(super) fn prune_forms(&mut self) {
        self.forms.retain(|(run_id, request), _| {
            let live = self.controller.running().contains_key(run_id);
            match self
                .controller
                .view
                .as_ref()
                .and_then(|v| v.runs.iter().find(|r| r.run_id == *run_id))
            {
                Some(run) => run.view.interactions.iter().any(|i| {
                    i.value.id == *request
                        && i.value.state == InteractionState::Pending
                        && (live || i.value.followup.is_some())
                }),
                None => live,
            }
        });
    }

    fn ensure_form(
        &mut self,
        run_id: Uuid,
        request: &Interaction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (run_id, request.id.clone());
        if self.forms.contains_key(&key) {
            return;
        }
        let fields: Vec<(String, String, bool, String)> = match &request.body {
            InteractionBody::Questions(qs) => qs
                .iter()
                .filter(|q| q.allow_text)
                .map(|q| {
                    (
                        q.id.clone(),
                        if q.options.is_empty() {
                            q.text.clone()
                        } else {
                            "其他回答，按自己的想法补充…".to_string()
                        },
                        q.secret,
                        String::new(),
                    )
                })
                .collect(),
            InteractionBody::Form {
                fields,
                supported: true,
                ..
            } => fields
                .iter()
                .filter(|f| elicitation::text_control(f))
                .map(|f| {
                    (
                        f.id.clone(),
                        f.label().to_owned(),
                        f.has_private_input(),
                        f.default
                            .as_ref()
                            .filter(|v| f.validate_input(Some(v)).is_ok())
                            .map(|v| {
                                if let Some(s) = v.as_str() {
                                    s.to_string()
                                } else {
                                    v.to_string()
                                }
                            })
                            .unwrap_or_default(),
                    )
                })
                .collect(),
            _ if request.can_revise_plan() => vec![(
                plan::NOTE_FIELD.into(),
                "告诉助手要怎么修改计划…".into(),
                false,
                String::new(),
            )],
            _ => vec![],
        };
        let mut form = InteractionForm {
            inputs: HashMap::new(),
            drafts: HashMap::new(),
            focus: cx.focus_handle(),
            active_question: 0,
            build_mode: None,
            build_mode_focus: request
                .plan_build_choices()
                .map(|(mode, _)| (mode, cx.focus_handle()))
                .collect(),
            fields: Default::default(),
            error: None,
            _subscriptions: vec![],
        };
        let text_request = (matches!(request.body, InteractionBody::Questions(_))
            || request.can_revise_plan())
        .then(|| std::rc::Rc::new(request.clone()));
        for (id, label, secret, default) in fields {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(label)
                    .masked(secret)
                    .default_value(default)
            });
            let form_key = key.clone();
            let text_request = text_request.clone();
            let field = id.clone();
            form._subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |app, _, event: &InputEvent, w, cx| {
                    match event {
                        InputEvent::Change => app.form_edited(&form_key, cx),
                        InputEvent::PressEnter {
                            secondary: false,
                            shift: false,
                        } if field == plan::NOTE_FIELD => {
                            if let Some(request) = &text_request {
                                app.return_plan(run_id, request, true, w, cx);
                            }
                        }
                        InputEvent::PressEnter { shift: false, .. } => {
                            if let Some(request) = &text_request
                                && let InteractionBody::Questions(qs) = &request.body
                                && app
                                    .forms
                                    .get(&form_key)
                                    .and_then(|form| qs.get(form.active_question))
                                    .is_some_and(|q| q.id == field)
                                && app.can_answer(run_id, request)
                            {
                                app.advance_question(run_id, request, w, cx);
                            }
                        }
                        _ => {}
                    }
                },
            ));
            form.inputs.insert(id, input);
        }
        if let InteractionBody::Form {
            fields,
            supported: true,
            ..
        } = &request.body
        {
            form.prepare_fields(&key, fields, window, cx);
        }
        if let Some(reply) = self.controller.active().and_then(|s| {
            s.queue
                .iter()
                .filter_map(|q| q.question_reply.as_ref())
                .find(|r| r.run_id == run_id && r.request_id == request.id)
        }) {
            form.restore_answers(request, &reply.receipt, window, cx);
        }
        self.forms.insert(key, form);
    }

    fn queued_question(&self, run_id: Uuid, id: &str) -> bool {
        self.controller.active().is_some_and(|s| {
            s.queue
                .iter()
                .flat_map(|q| &q.question_reply)
                .any(|r| r.run_id == run_id && r.request_id == id)
        })
    }

    fn can_answer(&self, run_id: Uuid, request: &Interaction) -> bool {
        let id = &request.id;
        if let Some(target) = &request.followup {
            return self.controller.active().is_some_and(|s| {
                !s.archived
                    && s.binding.as_ref() == Some(&target.binding)
                    && s.harness == target.binding.harness
                    && (!request.is_detached_plan_review()
                        || s.config.get("plan_mode") == Some(&ConfigValue::Bool(true))
                            && !s.state.is_active()
                            && self.controller.active_run().is_none()
                            && self
                                .controller
                                .view
                                .as_ref()
                                .and_then(|v| v.runs.last())
                                .is_some_and(|r| {
                                    r.run_id == run_id && r.view.state == Some(RunState::Completed)
                                }))
            }) && !self.queued_question(run_id, id);
        }
        self.controller
            .running()
            .get(&run_id)
            .is_some_and(|run| !run.stopping && !run.submitted.contains(id))
    }

    fn remeasure_interaction(&self, run_id: Uuid, id: &str, cx: &mut Context<Self>) {
        let Some(index) = self
            .controller
            .view
            .as_ref()
            .and_then(|view| view.runs.iter().find(|r| r.run_id == run_id))
            .and_then(|run| run.view.interactions.iter().position(|i| i.value.id == id))
        else {
            return;
        };
        if let Some(row) = self
            .display_rows
            .iter()
            .position(|r| matches!(r, DisplayRow::Interaction { run_id: id, index: i, .. } if *id == run_id && *i == index))
        {
            self.scroller
                .update(cx, |s, cx| s.remeasure_items(row..row + 1, cx));
        }
    }

    fn toggle_interaction_details(
        &mut self,
        key: &str,
        run_id: Uuid,
        request_id: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.expanded_details.remove(key) {
            self.expanded_details.insert(key.to_owned());
        }
        self.remeasure_interaction(run_id, request_id, cx);
        cx.notify();
    }

    fn form_edited(&mut self, key: &(Uuid, String), cx: &mut Context<Self>) {
        if let Some(form) = self.forms.get_mut(key) {
            let had_error = form.error.take().is_some();
            if had_error || form.fields.attempted {
                self.remeasure_interaction(key.0, &key.1, cx);
            }
        }
        cx.notify();
    }

    fn send_response(
        &mut self,
        run_id: Uuid,
        request: &Interaction,
        response: InteractionResponse,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (run_id, request.id.clone());
        let from_card = self
            .forms
            .get(&key)
            .is_some_and(|f| f.focus.contains_focused(w, cx));
        let followup = request.followup.is_some();
        let keep_planning = request.can_revise_plan()
            && matches!(&response, InteractionResponse::Choice(id) if id == "deny");
        let result =
            match response {
                response if request.is_detached_plan_review() => self
                    .controller
                    .answer_plan_review(run_id, &request.id, &response),
                InteractionResponse::Answers(answers) if followup => self
                    .controller
                    .answer_followup(run_id, &request.id, answers),
                response => self
                    .controller
                    .respond(run_id, &request.id, response)
                    .map(|_| None),
            };
        if followup {
            self.reload_pane(w, cx);
            self.catalog_changed(w, cx);
        }
        match result {
            Ok(started) => {
                if let Some(form) = self.forms.get_mut(&key) {
                    form.error = None;
                }
                if from_card || keep_planning {
                    self.draft.update(cx, |d, cx| d.focus(w, cx));
                }
                if let Some((run, events)) = started {
                    self.watch_run(run, events, w, cx);
                }
            }
            Err(e) => {
                if let Some(form) = self.forms.get_mut(&key) {
                    form.error = Some(e.to_string());
                } else {
                    self.report(e, w, cx);
                }
            }
        }
        self.remeasure_interaction(run_id, &request.id, cx);
        cx.notify();
    }

    fn submit_form(
        &mut self,
        run_id: Uuid,
        request: &Interaction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.forms.get(&(run_id, request.id.clone())) else {
            return;
        };
        let response = match &request.body {
            InteractionBody::Questions(questions) => {
                let mut answers = BTreeMap::new();
                for (index, q) in questions.iter().enumerate() {
                    let values = form.answer(q, cx);
                    if !values.is_empty() {
                        answers.insert(q.id.clone(), values);
                    } else if !q.skippable {
                        let form = self.forms.get_mut(&(run_id, request.id.clone())).unwrap();
                        form.active_question = index;
                        form.error = Some("请先回答这道问题".into());
                        self.remeasure_interaction(run_id, &request.id, cx);
                        cx.notify();
                        return;
                    }
                }
                InteractionResponse::Answers(answers)
            }
            InteractionBody::Form {
                fields,
                url,
                supported,
                ..
            } => {
                if !supported {
                    return;
                }
                if let Some(url) = url {
                    if web_url(url).is_none() {
                        return;
                    }
                    InteractionResponse::Choice("open".into())
                } else {
                    let form = self.forms.get_mut(&(run_id, request.id.clone())).unwrap();
                    form.fields.attempted = true;
                    match form.values(fields, cx) {
                        Ok(data) => InteractionResponse::Form(data),
                        Err(_) => {
                            self.remeasure_interaction(run_id, &request.id, cx);
                            cx.notify();
                            return;
                        }
                    }
                }
            }
            _ => return,
        };
        self.send_response(run_id, request, response, w, cx);
    }

    pub(super) fn interaction(
        &mut self,
        run_id: Uuid,
        request: &Rc<Interaction>,
        tool: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = format!("interaction-{run_id}-{}", request.id);
        if let Some(card) = self.settled_elicitation(run_id, request, &id, window, cx) {
            return card.into_any_element();
        }
        let is_permission = matches!(
            request.body,
            InteractionBody::Permission { .. } | InteractionBody::Dialog { .. }
        );
        let title = match (&request.body, request.title.as_str()) {
            (
                InteractionBody::Permission {
                    tool: Some(tool), ..
                },
                _,
            ) if tool == "ExitPlanMode" => "审批计划",
            (InteractionBody::Questions(_), "Questions") => "需要回答",
            (InteractionBody::Permission { .. }, "Permission") => "请求审批",
            (InteractionBody::Form { .. }, "Additional information") => "补充信息",
            (InteractionBody::Service { kind }, title) if kind == title => "外部服务请求",
            (_, title) => title,
        };
        let directory = self
            .controller
            .view
            .as_ref()
            .and_then(|session| session.runs.iter().find(|r| r.run_id == run_id))
            .and_then(|run| run.directory.clone())
            .or_else(|| self.working_directory().map(Path::to_owned));
        let permission = PermissionCard::new(request, directory.as_deref());
        if request.state != InteractionState::Pending
            && let Some(approval) = &permission
        {
            if matches!(approval.preview, Some(PermissionPreview::Plan { .. })) {
                return self
                    .settled_plan(run_id, request, approval, window, cx)
                    .into_any_element();
            }
            return self
                .settled_permission(run_id, request, approval, tool, window, cx)
                .into_any_element();
        }
        if request.state == InteractionState::Resolved
            && let (InteractionBody::Questions(questions), Some(InteractionReply::Answers(answers))) =
                (&request.body, &request.reply)
        {
            return history::answered(&id, questions, answers, cx).into_any_element();
        }
        let submitted = self
            .controller
            .running()
            .get(&run_id)
            .is_some_and(|r| r.submitted.contains(&request.id));
        let async_question = request.followup.is_some() && !request.is_detached_plan_review();
        let queued = async_question && self.queued_question(run_id, &request.id);
        let disabled = !self.can_answer(run_id, request);
        let pending_label = if queued {
            "回答待送达"
        } else if submitted {
            "已发送，等待确认"
        } else if async_question {
            if disabled {
                "原会话已断开"
            } else {
                "可稍后回答"
            }
        } else if is_permission {
            "等待审批"
        } else {
            "等待回答"
        };
        let state_badge: AnyElement = match request.state {
            InteractionState::Pending => {
                let status = if async_question && !queued {
                    SessionStatus::Idle
                } else if submitted || queued {
                    SessionStatus::Running
                } else {
                    SessionStatus::WaitingForYou
                };
                palette::status_pill(status, pending_label, cx).into_any_element()
            }
            InteractionState::Resolved => {
                let text = history::decision_label(request).unwrap_or("已处理");
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded_full()
                    .bg(cx.theme().secondary)
                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                    .text_color(cx.theme().muted_foreground)
                    .child(text.to_owned())
                    .into_any_element()
            }
            InteractionState::Cancelled => div()
                .px(px(8.))
                .py(px(2.))
                .rounded_full()
                .bg(cx.theme().secondary)
                .text_size(crate::ui::tokens::TEXT_CAPTION)
                .text_color(cx.theme().muted_foreground)
                .child("已取消")
                .into_any_element(),
            InteractionState::Interrupted => div()
                .px(px(8.))
                .py(px(2.))
                .rounded_full()
                .bg(cx.theme().secondary)
                .text_size(crate::ui::tokens::TEXT_CAPTION)
                .text_color(cx.theme().muted_foreground)
                .child("已中断")
                .into_any_element(),
        };

        let muted = cx.theme().muted_foreground;
        if request.state != InteractionState::Pending {
            let open = self.expanded_details.contains(&id);
            let toggle = id.clone();
            let request_id = request.id.clone();
            let activate = move |app: &mut App, cx: &mut Context<Self>| {
                app.toggle_interaction_details(&toggle, run_id, &request_id, cx);
            };
            let keyboard_activate = activate.clone();
            let summary = match &request.body {
                InteractionBody::Questions(qs) if qs.len() == 1 && !qs[0].text.is_empty() => {
                    qs[0].text.as_str()
                }
                _ => title,
            };
            let header = div()
                .id(SharedString::from(format!("{id}-history")))
                .key_context(WORKSPACE_CONTROLS)
                .tab_index(0)
                .role(accesskit::Role::Button)
                .aria_expanded(open)
                .flex()
                .items_center()
                .cursor_pointer()
                .focus_visible(|s| s.bg(cx.theme().secondary))
                .hover(|s| s.bg(cx.theme().secondary))
                .min_h(px(44.))
                .gap(px(10.))
                .pl(px(16.))
                .pr(px(10.))
                .py(px(6.))
                .child(
                    app_icon(if is_permission {
                        "icons/hugeicons/shield.svg"
                    } else {
                        "icons/hugeicons/message-square-plus.svg"
                    })
                    .size(px(16.))
                    .text_color(muted),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(summary.to_owned()),
                )
                .child(state_badge)
                .child(
                    app_icon(if open {
                        "icons/hugeicons/arrow-down.svg"
                    } else {
                        "icons/hugeicons/arrow-right.svg"
                    })
                    .size(px(12.))
                    .text_color(muted),
                )
                .on_key_down(cx.listener(move |app, e: &KeyDownEvent, w, cx| {
                    if !e.is_held
                        && !e.keystroke.modifiers.modified()
                        && matches!(e.keystroke.key.as_str(), "enter" | "space")
                    {
                        keyboard_activate(app, cx);
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                }))
                .on_click(cx.listener(move |app, _, _, cx| activate(app, cx)));
            return div()
                .rounded(px(10.))
                .border(px(0.5))
                .border_color(cx.theme().border)
                .overflow_hidden()
                .bg(cx.theme().popover)
                .child(header)
                .when(open, |card| {
                    let mut detail = div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .p(px(12.))
                        .border_t(px(0.5))
                        .border_color(cx.theme().border)
                        .text_size(px(13.));
                    match &request.body {
                        InteractionBody::Questions(questions) => {
                            for q in questions {
                                detail = detail.child(q.text.clone());
                            }
                        }
                        InteractionBody::Dialog { choices } => {
                            if history::decision_label(request).is_none() {
                                detail = detail
                                    .children(choices.iter().map(|c| div().child(c.label.clone())));
                            } else {
                                detail = detail.child(request.title.clone());
                            }
                        }
                        InteractionBody::Form { .. } | InteractionBody::Permission { .. } => {
                            unreachable!("handled by the dedicated history card")
                        }
                        InteractionBody::Service { .. } => detail = detail.child("外部服务请求"),
                    }
                    card.child(detail)
                })
                .into_any_element();
        }

        self.ensure_form(run_id, request, window, cx);
        let key = (run_id, request.id.clone());
        let key_request = request.clone();
        let mut card = div()
            .min_w_0()
            .track_focus(&self.forms[&key].focus)
            .key_context(WORKSPACE_CONTROLS)
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, w, cx| {
                if event.is_held
                    || w.has_active_dialog(cx)
                    || w.context_stack().iter().any(|ctx| {
                        ctx.contains("Input")
                            || ctx.contains("PopupMenu")
                            || ctx.contains("DatePicker")
                    })
                {
                    return;
                }
                if let Some(key) = CardKey::from_stroke(&event.keystroke) {
                    // A focused button owns its unmodified Enter activation.
                    if key == CardKey::Enter
                        && !app
                            .forms
                            .get(&(run_id, key_request.id.clone()))
                            .is_some_and(|f| f.focus.is_focused(w))
                    {
                        return;
                    }
                    if app.press_card(run_id, &key_request, key, w, cx) {
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                }
            }))
            .border(px(0.5))
            .border_color(cx.theme().border)
            .rounded(px(10.))
            .bg(cx.theme().popover)
            .overflow_hidden()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.));

        match &request.body {
            InteractionBody::Questions(_) => {
                card = self.question_card(card, run_id, request, disabled, state_badge, cx);
            }
            InteractionBody::Permission { choices, .. } => {
                let approval = permission.as_ref().expect("permission presentation");
                let is_plan = matches!(approval.preview, Some(PermissionPreview::Plan { .. }));
                let revision = self
                    .controller
                    .view
                    .as_ref()
                    .filter(|_| is_plan)
                    .map(|session| plan_revision(session, run_id, &request.id))
                    .unwrap_or_default();
                let title = if is_plan {
                    revision.title()
                } else {
                    approval.action.clone()
                };
                let heading = div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when_some(approval.target.clone(), |header, target| {
                        header.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .child(target),
                        )
                    });
                card = card.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(28.))
                                .rounded(crate::ui::tokens::RADIUS_MD)
                                .bg(cx.theme().secondary)
                                .child(
                                    app_icon(if is_plan {
                                        "icons/hugeicons/file-edit.svg"
                                    } else {
                                        "icons/hugeicons/shield.svg"
                                    })
                                    .size(px(14.))
                                    .text_color(muted),
                                ),
                        )
                        .child(heading)
                        .child(state_badge),
                );
                card = self.approval_body(
                    card,
                    &id,
                    approval,
                    permission::ApprovalBody::Pending(revision.previous),
                    window,
                    cx,
                );
                if let Some(modes) = self.plan_build_modes(run_id, request, disabled, cx) {
                    card = card.child(modes);
                }
                if let Some(input) = self.plan_note_input(&key, disabled, cx) {
                    card = card.child(input);
                }
                card = card.child(self.choices(run_id, request, choices, disabled, cx));
            }
            InteractionBody::Dialog { choices } => {
                card = card
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        app_icon("icons/hugeicons/shield.svg")
                                            .size(crate::ui::tokens::ICON_MD)
                                            .text_color(muted),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(crate::ui::tokens::TEXT_BODY)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(title.to_owned()),
                                    ),
                            )
                            .child(state_badge),
                    )
                    .child(self.choices(run_id, request, choices, disabled, cx));
            }
            InteractionBody::Form { .. } => {
                card = self.elicitation_card(card, run_id, request, state_badge, disabled, cx);
            }
            InteractionBody::Service { .. } => {
                card = card
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(crate::ui::tokens::TEXT_BODY)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title.to_owned()),
                            )
                            .child(state_badge),
                    )
                    .child(
                        div()
                            .text_size(crate::ui::tokens::TEXT_CAPTION)
                            .text_color(muted)
                            .child("等待外部服务处理，可停止本轮。"),
                    );
            }
        }

        let form = &self.forms[&key];
        if let Some(error) = &form.error {
            card = card.child(
                div()
                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                    .text_color(cx.theme().danger)
                    .child(error.clone()),
            );
        }
        if let Some((index, tool)) = self.linked_execution(run_id, tool) {
            let status = self.approval_execution_status(run_id, index, tool, cx);
            card = card.child(self.approval_execution(
                div().flex().flex_col().min_w_0().gap(px(10.)).child(status),
                run_id,
                index,
                tool,
                cx,
            ));
        }
        card.into_any_element()
    }

    fn permission_detail(
        &self,
        id: &str,
        preview: PermissionPreview,
        mode: permission::ApprovalBody<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match preview {
            PermissionPreview::Plan {
                markdown,
                additional_input,
            } => div()
                .min_w_0()
                .child(self.plan_review(id, markdown.into(), mode, window, cx))
                .when_some(additional_input, |d, input| {
                    d.child(super::transcript::code(&format!("{id}-input"), &input, cx))
                })
                .into_any_element(),
            PermissionPreview::Diff { path, diff } => self.render_diff_card(
                &format!("{id}-diff"),
                path.as_deref().map_or(
                    super::diff::DiffHeading::Patch,
                    super::diff::DiffHeading::Path,
                ),
                &diff,
                true,
                cx,
            ),
            PermissionPreview::Command { command, cwd } => {
                self.render_command_preview(&command, cwd.as_deref(), cx)
            }
            PermissionPreview::Json(text) => {
                super::transcript::code(&format!("{id}-input"), &text, cx).into_any_element()
            }
        }
    }

    fn choices(
        &self,
        run_id: Uuid,
        request: &Rc<Interaction>,
        choices: &[Choice],
        disabled: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mut shown_esc = false;
        let mut shown_enter = false;
        let build_choice = self.selected_build_choice(run_id, request);
        let mut ordered: Vec<_> = choices
            .iter()
            .filter(|choice| {
                build_choice.is_none_or(|(_, selected)| {
                    ApprovalMode::from_build_choice(&choice.id).is_none()
                        || choice.id == selected.id
                })
            })
            .collect();
        if matches!(request.body, InteractionBody::Permission { .. }) {
            ordered.sort_by_key(|c| match choice_tone(c) {
                ChoiceTone::Neutral => 0,
                ChoiceTone::Danger => 1,
                ChoiceTone::Approve => 2,
                ChoiceTone::Always => 3,
            });
        }

        div()
            .flex()
            .items_center()
            .justify_end()
            .flex_wrap()
            .gap(px(6.))
            .mx(px(-12.))
            .mb(px(-12.))
            .border_t(px(0.5))
            .border_color(cx.theme().border)
            .pl(px(14.))
            .pr(px(10.))
            .py(px(6.))
            .children(ordered.into_iter().enumerate().map(|(i, choice)| {
                let request = request.clone();
                let request_id = request.id.clone();
                let value = choice.id.clone();
                let plan_rejection = value == "deny" && request.can_revise_plan();
                let tone = choice_tone(choice);
                let label = if plan_rejection {
                    if self.plan_note(run_id, &request.id, cx).is_empty() {
                        "继续计划"
                    } else {
                        "发送意见"
                    }
                } else if build_choice.is_some_and(|(_, selected)| selected.id == value) {
                    "开始构建"
                } else if value == "approve" && request.plan_markdown().is_some() {
                    "实施"
                } else {
                    history::choice_label(choice)
                };
                let icon_path = match tone {
                    ChoiceTone::Danger if plan_rejection => Some("icons/hugeicons/repeat.svg"),
                    ChoiceTone::Danger => Some("icons/hugeicons/close.svg"),
                    ChoiceTone::Approve => Some("icons/hugeicons/check.svg"),
                    ChoiceTone::Always => Some("icons/hugeicons/double-check.svg"),
                    ChoiceTone::Neutral => None,
                };
                let kbd_label = match tone {
                    ChoiceTone::Danger if !shown_esc => {
                        shown_esc = true;
                        Some("Esc")
                    }
                    ChoiceTone::Approve if !shown_enter => {
                        shown_enter = true;
                        Some("↵")
                    }
                    _ => None,
                };

                let color = choice_color(tone, cx);
                let base_bg = if tone == ChoiceTone::Approve {
                    cx.theme().primary
                } else {
                    cx.theme().popover
                };
                let hover_bg = if tone == ChoiceTone::Approve {
                    cx.theme().primary_hover
                } else {
                    cx.theme().secondary
                };
                let fg = match tone {
                    ChoiceTone::Approve => cx.theme().primary_foreground,
                    ChoiceTone::Danger if plan_rejection => cx.theme().foreground,
                    ChoiceTone::Neutral => cx.theme().foreground,
                    _ => color,
                };
                gpui_kit::base::Button::new(SharedString::from(format!(
                    "choice-{run_id}-{request_id}-{i}"
                )))
                .disabled(disabled)
                .accessibility_label(label.to_owned())
                .flex()
                .items_center()
                .gap(px(6.))
                .pl(px(11.))
                .pr(px(10.))
                .h(px(32.))
                .rounded(px(8.))
                .border(px(if tone == ChoiceTone::Approve { 0. } else { 1. }))
                .border_color(cx.theme().border)
                .bg(base_bg)
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .when(disabled, |btn| btn.opacity(0.5))
                .when(!disabled, |btn| {
                    btn.cursor_pointer()
                        .focus_visible(move |s| s.bg(hover_bg))
                        .hover(move |s| s.bg(hover_bg))
                })
                .on_click(cx.listener(move |app, _, w, cx| {
                    if !app.can_answer(run_id, &request) {
                        return;
                    }
                    if plan_rejection {
                        app.return_plan(run_id, &request, false, w, cx);
                    } else {
                        app.send_response(
                            run_id,
                            &request,
                            InteractionResponse::Choice(value.clone()),
                            w,
                            cx,
                        );
                    }
                }))
                .when_some(icon_path, |btn, path| {
                    btn.child(
                        app_icon(path)
                            .size(crate::ui::tokens::ICON_SM)
                            .text_color(fg),
                    )
                })
                .child(label.to_owned())
                .when_some(kbd_label, |btn, key_label| {
                    btn.child(palette::kbd_chip(key_label, cx))
                })
            }))
            .into_any_element()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChoiceTone {
    Approve,
    Always,
    Danger,
    Neutral,
}

// Shortcuts are decisions. Recognize stable normalized values first and use
// exact labels for providers which do not supply those IDs.
fn choice_tone(choice: &Choice) -> ChoiceTone {
    if ApprovalMode::from_build_choice(&choice.id).is_some() {
        return ChoiceTone::Approve;
    }
    match choice.id.as_str() {
        "approve_session" => return ChoiceTone::Always,
        "deny" | "cancel" => return ChoiceTone::Danger,
        _ => {}
    }
    match choice.label.trim().to_lowercase().as_str() {
        "allow" | "allow once" | "允许" | "允许一次" | "批准" | "同意" | "accept" | "接受"
        | "confirm" | "确认" | "yes" | "是" => ChoiceTone::Approve,
        "always allow" | "allow for session" | "总是允许" | "始终允许" | "本会话允许" => {
            ChoiceTone::Always
        }
        "deny" | "decline" | "cancel" | "no" | "don't allow" | "do not allow" | "拒绝"
        | "不允许" | "禁止" | "取消" | "否" => ChoiceTone::Danger,
        _ => ChoiceTone::Neutral,
    }
}

fn choice_color(tone: ChoiceTone, cx: &Context<App>) -> Hsla {
    match tone {
        ChoiceTone::Approve => cx.theme().info,
        ChoiceTone::Always => cx.theme().success,
        ChoiceTone::Danger => cx.theme().danger,
        ChoiceTone::Neutral => cx.theme().muted_foreground,
    }
}
