use super::{permission::ApprovalBody, *};
use fastvibe_app::presentation::{PlanDecision, PlanLine, plan_difference};
use gpui_kit::base::{Radio, RadioGroup, SelectableText};
use gpui_kit::component::FocusableExt;

pub(super) const NOTE_FIELD: &str = "plan-note";

struct PlanComparison {
    previous: SharedString,
    current: SharedString,
    lines: Vec<PlanLine>,
}

impl PlanComparison {
    fn new(previous: &str, current: &SharedString) -> Self {
        Self {
            previous: previous.to_owned().into(),
            current: current.clone(),
            lines: plan_difference(previous, current),
        }
    }
}

impl App {
    pub(super) fn selected_build_choice<'a>(
        &self,
        run: Uuid,
        request: &'a Interaction,
    ) -> Option<(ApprovalMode, &'a Choice)> {
        let selected = self
            .forms
            .get(&(run, request.id.clone()))
            .and_then(|form| form.build_mode);
        let preferred = selected
            .or_else(|| self.controller.active().map(|s| s.preferred_build_mode()))
            .unwrap_or(ApprovalMode::Ask);
        request
            .plan_build_choices()
            .find(|(mode, _)| *mode == preferred)
            .or_else(|| {
                request
                    .plan_build_choices()
                    .find(|(mode, _)| *mode == ApprovalMode::Ask)
            })
            .or_else(|| request.plan_build_choices().next())
    }

    pub(super) fn plan_build_modes(
        &self,
        run: Uuid,
        request: &Interaction,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let (selected, _) = self.selected_build_choice(run, request)?;
        let key = (run, request.id.clone());
        let form = self.forms.get(&key)?;
        let id = format!("build-mode-{run}-{}", request.id);
        let theme = cx.theme();
        let focus_color = theme.muted;
        let navigation_key = key.clone();
        let size = form.build_mode_focus.len();
        let group = RadioGroup::new(SharedString::from(id.clone()))
            .axis(Axis::Horizontal)
            .aria_label("开始构建时使用的权限")
            .flex()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(8.))
            .bg(theme.secondary)
            .children(
                request
                    .plan_build_choices()
                    .zip(&form.build_mode_focus)
                    .enumerate()
                    .map(|(index, ((mode, choice), (_, focus)))| {
                        let pressed = selected == mode;
                        let form_key = key.clone();
                        let handler = cx.listener(move |app, _: &ClickEvent, _, cx| {
                            if let Some(form) = app.forms.get_mut(&form_key) {
                                form.build_mode = Some(mode);
                                app.form_edited(&form_key, cx);
                            }
                        });
                        Radio::new(SharedString::from(format!("{id}-{}", choice.id)))
                            .accessibility_label(choice.label.clone())
                            .checked(pressed)
                            .disabled(disabled)
                            .track_focus(focus)
                            .tab_stop(pressed)
                            .set_position(index + 1, size)
                            .h(px(32.))
                            .min_w_0()
                            .flex_1()
                            .px(px(4.))
                            .rounded(px(6.))
                            .flex()
                            .justify_center()
                            .items_center()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if pressed {
                                theme.foreground
                            } else {
                                theme.muted_foreground
                            })
                            .when(pressed, |toggle| toggle.bg(theme.popover))
                            .when(!disabled, |toggle| toggle.cursor_pointer())
                            .focus_visible(move |option| option.bg(focus_color))
                            .child(div().truncate().child(choice.label.clone()))
                            .on_change(move |_, click, window, cx| handler(click, window, cx))
                    }),
            )
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                if disabled || event.keystroke.modifiers.modified() {
                    return;
                }
                let Some(form) = app.forms.get_mut(&navigation_key) else {
                    return;
                };
                let options = &form.build_mode_focus;
                let Some(current) = options
                    .iter()
                    .position(|(_, focus)| focus.is_focused(window))
                else {
                    return;
                };
                let next = match event.keystroke.key.as_str() {
                    "left" | "up" => (current + options.len() - 1) % options.len(),
                    "right" | "down" => (current + 1) % options.len(),
                    "home" => 0,
                    "end" => options.len() - 1,
                    _ => return,
                };
                let (mode, focus) = &options[next];
                form.build_mode = Some(*mode);
                window.focus(focus, cx);
                app.form_edited(&navigation_key, cx);
                window.prevent_default();
                cx.stop_propagation();
            }));
        Some(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(crate::ui::tokens::TEXT_CAPTION)
                        .text_color(theme.muted_foreground)
                        .child("开始构建，使用"),
                )
                .child(group),
        )
    }

    pub(super) fn plan_note(&self, run: Uuid, request: &str, cx: &gpui_kit::App) -> String {
        self.forms
            .get(&(run, request.to_owned()))
            .and_then(|form| form.inputs.get(NOTE_FIELD))
            .map_or_else(String::new, |input| {
                input.read(cx).value().trim().to_owned()
            })
    }

    pub(super) fn return_plan(
        &mut self,
        run: Uuid,
        request: &Interaction,
        require_note: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !request.can_revise_plan() || !self.can_answer(run, request) {
            return;
        }
        let note = self.plan_note(run, &request.id, cx);
        let response = if !note.is_empty() {
            InteractionResponse::RevisePlan { note }
        } else if require_note {
            return;
        } else {
            InteractionResponse::Choice("deny".into())
        };
        self.send_response(run, request, response, w, cx);
    }

    pub(super) fn plan_note_input(
        &self,
        key: &(Uuid, String),
        disabled: bool,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let form = self.forms.get(key)?;
        let field = form.inputs.get(NOTE_FIELD)?.clone();
        let focus = form.focus.clone();
        let input = Input::new(&field)
            .focus_ring(false)
            .w_full()
            .h(px(34.))
            .rounded(px(8.))
            .bg(cx.theme().popover)
            .disabled(disabled)
            .aria_label("计划修改意见");
        Some(
            div()
                .min_w_0()
                .child(input)
                .capture_key_down(move |e, w, cx| {
                    if e.keystroke.key == "escape"
                        && !e.keystroke.modifiers.modified()
                        && !field.update(cx, |input, cx| input.marked_text_range(w, cx).is_some())
                    {
                        w.focus(&focus, cx);
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                }),
        )
    }

    pub(super) fn plan_review(
        &self,
        id: &str,
        markdown: SharedString,
        mode: ApprovalBody<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let ApprovalBody::Pending(Some(previous)) = mode else {
            return self.plan_body(
                id,
                markdown,
                false,
                matches!(mode, ApprovalBody::Pending(_)),
                window,
                cx,
            );
        };
        let tab_key = format!("{id}-show-full-plan");
        let full = self.expanded_details.contains(&tab_key);
        let theme = cx.theme();
        let tabs = div()
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .bg(theme.secondary)
            .rounded(px(8.))
            .children([(true, "计划"), (false, "改动")].map(|(show_full, name)| {
                let key = tab_key.clone();
                Button::new(SharedString::from(format!("{key}-{name}")))
                    .focus_ring(false)
                    .small()
                    .ghost()
                    .compact()
                    .h(px(24.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .toggled(full == show_full)
                    .when(full == show_full, |b| b.bg(cx.theme().popover))
                    .label(name)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if app.expanded_details.contains(&key) != show_full {
                            app.toggle_step(&key, cx);
                        }
                    }))
            }));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .min_w_0()
            .child(div().flex().child(tabs))
            .child(if full {
                self.plan_body(id, markdown, false, true, window, cx)
            } else {
                let comparison = window.use_keyed_state(
                    (
                        ElementId::from(SharedString::from(id.to_owned())),
                        "plan-comparison",
                    ),
                    cx,
                    |_, _| PlanComparison::new(previous, &markdown),
                );
                let current = comparison.read(cx);
                if current.previous.as_ref() != previous || current.current != markdown {
                    comparison.update(cx, |data, _| {
                        *data = PlanComparison::new(previous, &markdown)
                    });
                }
                changes(id, &comparison.read(cx).lines, cx)
            })
    }

    pub(super) fn settled_plan(
        &self,
        run: Uuid,
        request: &Interaction,
        approval: &PermissionCard<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = format!("interaction-{run}-{}", request.id);
        let open = self.expanded_details.contains(&id);
        let revision = self
            .controller
            .view
            .as_ref()
            .map(|session| plan_revision(session, run, &request.id))
            .unwrap_or_default();
        let decision = PlanDecision::of(request);
        let approved = matches!(&decision, PlanDecision::Approved(_));
        let (title, icon, meta, feedback) = match decision {
            PlanDecision::Approved(mode) => (
                "计划已批准".into(),
                "icons/hugeicons/checkmark-circle.svg",
                mode.map(|mode| mode.label().to_owned()),
                None,
            ),
            PlanDecision::Continue(note) => (
                "已继续计划".into(),
                "icons/hugeicons/repeat.svg",
                Some(revision.title()),
                note,
            ),
            PlanDecision::Dismissed => {
                ("计划已取消".into(), "icons/hugeicons/close.svg", None, None)
            }
            PlanDecision::Recorded => (
                revision.title(),
                "icons/hugeicons/file-edit.svg",
                None,
                None,
            ),
        };
        let action = if open { "收起计划" } else { "显示计划" };
        let tone = if approved {
            cx.theme().success
        } else {
            cx.theme().muted_foreground
        };
        let key = id.clone();
        let request_id = request.id.clone();
        let head = div()
            .min_h(px(44.))
            .min_w_0()
            .pt(px(10.))
            .pl(px(16.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                app_icon(icon)
                    .size(px(16.))
                    .flex_shrink_0()
                    .text_color(tone),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .when_some(meta, |head, label| {
                head.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .ml(px(-4.))
                        .text_size(px(12.))
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("· {label}")),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new(SharedString::from(format!("{id}-plan-receipt")))
                    .focus_ring(false)
                    .xsmall()
                    .ghost()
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
                                    .rotate(radians(if open { std::f32::consts::PI } else { 0. })),
                            ),
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.toggle_interaction_details(&key, run, &request_id, cx);
                    })),
            );
        let theme = cx.theme();
        div()
            .min_w_0()
            .rounded(px(10.))
            .bg(theme.background.blend(theme.popover.opacity(0.575)))
            .shadow(palette::tool_shadow(cx, 1.))
            .child(head)
            .when_some(feedback, |card, note| {
                card.child(
                    div()
                        .mt(px(2.))
                        .ml(px(42.))
                        .mr(px(16.))
                        .mb(px(12.))
                        .pl(px(10.))
                        .border_l(px(2.))
                        .border_color(cx.theme().border)
                        .text_size(crate::ui::tokens::TEXT_CAPTION)
                        .line_height(px(20.))
                        .child(SelectableText::new(
                            SharedString::from(format!("{id}-note")),
                            note.to_owned(),
                        )),
                )
            })
            .when(open, |card| {
                card.child(div().pt(px(8.)).px(px(12.)).pb(px(12.)).children(
                    approval.preview.clone().map(|preview| {
                        self.permission_detail(&id, preview, ApprovalBody::History, window, cx)
                    }),
                ))
            })
            .when(!open && feedback.is_none(), |card| {
                card.child(div().h(px(10.)))
            })
    }
}

fn changes(id: &str, lines: &[PlanLine], cx: &Context<App>) -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .children(lines.iter().enumerate().map(|(index, line)| {
            let row = div().min_w_0().px(px(8.)).py(px(3.)).rounded(px(6.));
            let (text, sign, tone, removed) = match line {
                PlanLine::Unchanged(count) => {
                    return row
                        .text_size(px(12.))
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{count} 行没变"));
                }
                PlanLine::Added(text) => (text, "+", cx.theme().success, false),
                PlanLine::Removed(text) => (text, "−", cx.theme().danger, true),
            };
            row.flex()
                .items_start()
                .gap(px(8.))
                .text_size(px(13.))
                .line_height(px(20.))
                .bg(palette::tint(tone, 0.10))
                .child(
                    div()
                        .w(px(10.))
                        .flex_shrink_0()
                        .text_color(tone)
                        .font_family(cx.theme().mono_font_family.clone())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(sign),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(removed, |text| text.line_through())
                        .child(SelectableText::new(
                            SharedString::from(format!("{id}-plan-change-{index}")),
                            text.clone(),
                        )),
                )
        }))
}
