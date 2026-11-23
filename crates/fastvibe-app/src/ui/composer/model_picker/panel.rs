use super::*;
use gpui_kit::base::POPUP_PRIORITY;
use gpui_kit::component::FocusableExt;

fn row_button(id: impl Into<ElementId>, height: f32) -> Button {
    Button::new(id)
        .focus_ring(false)
        .small()
        .compact()
        .ghost()
        .w_full()
        .h(px(height))
        .px(px(8.))
        .rounded(tokens::RADIUS_MD)
}

fn detail(text: impl Into<SharedString>, cx: &gpui_kit::App) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(px(11.))
        .line_height(px(15.))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

impl ModelPanel {
    fn model_row(
        &self,
        catalog: &Catalog,
        position: usize,
        index: usize,
        harness: HarnessId,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let m = &catalog.models[index];
        let id = m.id.clone();
        let label = name(m).to_owned();
        let marked = index == catalog.selected;
        let line = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(palette::harness_mark(harness, px(14.), cx))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(12.))
                    .when(marked, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(label.clone()),
            )
            .when(marked, |r| {
                r.child(
                    app_icon("icons/hugeicons/check.svg")
                        .size(px(12.))
                        .flex_shrink_0()
                        .text_color(cx.theme().info),
                )
            });
        let mut spoken = label.clone();
        if marked {
            spoken.push_str("，已选择");
        }
        let mut button = row_button(SharedString::from(format!("model-{id}")), 28.)
            .tab_stop(false)
            .accessibility_label(spoken);
        if self.pointing && position == self.active {
            button = button.bg(cx.theme().accent);
        }
        div()
            .id(("model-pointer", position))
            .on_hover(cx.listener(move |p, over, _, cx| {
                if *over && (!p.pointing || p.active != position) {
                    p.pointing = true;
                    p.active = position;
                    cx.notify();
                }
            }))
            .child(
                button
                    .child(line)
                    .on_click(cx.listener(move |p, _, w, cx| p.pick_id(harness, &id, w, cx))),
            )
    }

    fn pick_id(&self, harness: HarnessId, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.app.upgrade() else {
            return;
        };
        if owner.read(cx).picker_harness() != harness {
            return;
        }
        if let Some(c) = self.catalog(cx)
            && let Some(i) = c.models.iter().position(|m| m.id == id)
        {
            self.pick(i, &c, w, cx);
        }
    }

    fn search_card(
        &self,
        catalog: &Catalog,
        harness: HarnessId,
        width: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let matches = catalog.matches(&self.search.read(cx).value());
        let count = matches.len();
        let mut list = div()
            .id("older-models-list")
            .max_h(px(240.))
            .overflow_y_scroll()
            .track_scroll(&self.more_scroll);
        if matches.is_empty() {
            list = list.child(detail("没有匹配的模型", cx).px(px(8.)).py(px(12.)));
        }
        for (j, i) in matches.into_iter().enumerate() {
            let m = &catalog.models[i];
            let id = m.id.clone();
            let label = name(m).to_owned();
            let selected = catalog.selected == i;
            let button = row_button(SharedString::from(format!("older-{id}")), 26.)
                .tab_stop(false)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_w_0()
                        .w_full()
                        .child(palette::harness_mark(harness, px(14.), cx))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(px(12.))
                                .child(label.clone()),
                        )
                        .when(selected, |d| {
                            d.child(app_icon("icons/hugeicons/check.svg").size(px(12.)))
                        }),
                )
                .accessibility_label(label)
                .when(j == self.more_active, |b| b.bg(cx.theme().accent))
                .on_click(cx.listener(move |p, _, w, cx| p.pick_id(harness, &id, w, cx)));
            list = list.child(
                div()
                    .id(("older-point", j))
                    .on_hover(cx.listener(move |p, over, _, cx| {
                        if *over && p.more_active != j {
                            p.more_active = j;
                            cx.notify();
                        }
                    }))
                    .child(button),
            );
        }
        let mut card = div()
            .id("more-models-card")
            .occlude()
            .w(width)
            .p(px(4.))
            .rounded(px(10.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .shadow_md()
            .on_hover(cx.listener(|p, over, w, cx| p.hover_more(*over, w, cx)))
            .child(
                Input::new(&self.search)
                    .focus_ring(false)
                    .small()
                    .h(px(30.))
                    .aria_label("搜索模型")
                    .prefix(app_icon("icons/hugeicons/search.svg").size(px(14.))),
            )
            .child(list);
        macro_rules! move_search {
            ($action:ty, $key:literal) => {
                cx.listener(move |p, _: &$action, w, cx| {
                    if p.search
                        .update(cx, |s, cx| s.marked_text_range(w, cx).is_some())
                    {
                        cx.propagate();
                    } else {
                        p.move_row(count, $key, true, cx);
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                })
            };
        }
        card = card
            .capture_action(move_search!(MoveUp, "up"))
            .capture_action(move_search!(MoveDown, "down"))
            .capture_action(cx.listener(|p, _: &Escape, w, cx| p.escape_more(w, cx)))
            .capture_action(cx.listener(|p, _: &Cancel, w, cx| p.escape_more(w, cx)));
        card
    }

    fn escape_more(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .search
            .update(cx, |s, cx| s.marked_text_range(w, cx).is_some())
        {
            cx.propagate();
            return;
        }
        self.hide_more(true, w, cx);
        w.prevent_default();
        cx.stop_propagation();
    }

    fn settings(
        &self,
        m: &ModelSpec,
        harness: HarnessId,
        effort: ReasoningLevel,
        app: &App,
        cx: &Context<Self>,
    ) -> Div {
        let enabled = app.can_change_model();
        let mut rows = div().px(px(4.));
        let mut choices = levels(m);
        let shown = effective(m, effort);
        if !choices.is_empty() {
            if m.default_reasoning
                .as_deref()
                .and_then(reasoning)
                .is_none_or(|l| !choices.contains(&l))
            {
                choices.insert(0, ReasoningLevel::Default);
            }
            let mut track = div()
                .flex()
                .items_center()
                .p(px(2.))
                .w_full()
                .rounded(px(8.))
                .bg(cx.theme().secondary);
            for level in choices {
                let id = m.id.clone();
                let selected = shown == level;
                track = track.child(
                    Button::new(SharedString::from(format!(
                        "level-{}",
                        reasoning_label(level)
                    )))
                    .focus_ring(false)
                    .small()
                    .compact()
                    .ghost()
                    .h(px(22.))
                    .flex_1()
                    .min_w_0()
                    .px(px(4.))
                    .rounded(px(6.))
                    .when(selected, |b| b.bg(cx.theme().popover).shadow_sm())
                    .disabled(!enabled)
                    .accessibility_label(format!(
                        "思考强度 {}{}",
                        reasoning_label(level),
                        if selected { "，已选择" } else { "" }
                    ))
                    .child(div().text_size(px(11.)).child(reasoning_label(level)))
                    .on_click(cx.listener(move |p, _, w, cx| {
                        p.with_app(w, cx, |app, w, cx| {
                            if app.can_change_model()
                                && app.picker_harness() == harness
                                && app.model_value().0 == id
                            {
                                app.choose(harness, id.clone(), level, w, cx);
                            }
                        });
                    })),
                );
            }
            rows = rows.child(
                div()
                    .id("effort-track")
                    .pt(px(4.))
                    .pb(px(6.))
                    .px(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .on_hover(cx.listener(|p, over, _, cx| {
                        p.setting_hovered = *over;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(detail("思考强度", cx))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(cx.theme().foreground)
                                    .child(reasoning_label(shown)),
                            ),
                    )
                    .child(track),
            );
        }
        let mut others = false;
        for field in &m.config_options {
            if field.kind != ConfigOptionKind::Boolean {
                others = true;
                continue;
            }
            let id = field.id.clone();
            let model = m.id.clone();
            let on = matches!(
                app.controller
                    .active()
                    .and_then(|s| s.config.get(&id))
                    .or(field.default.as_ref()),
                Some(ConfigValue::Bool(true))
            );
            rows = rows.child(
                div()
                    .h(px(30.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(detail(field.label.clone(), cx))
                    .child(
                        Switch::new(SharedString::from(format!("model-option-{id}")))
                            .focus_ring(false)
                            .small()
                            .disabled(!enabled)
                            .checked(on)
                            .accessibility_label(field.label.clone())
                            .on_click(cx.listener(move |p, checked, w, cx| {
                                p.with_app(w, cx, |app, w, cx| {
                                    if !app.can_change_model()
                                        || app.picker_harness() != harness
                                        || app.model_value().0 != model
                                    {
                                        return;
                                    }
                                    if let Some(sid) = app.ensure_composer_session(w, cx) {
                                        match app.controller.set_model_toggle(sid, &id, *checked) {
                                            Ok(()) => app.catalog_changed(w, cx),
                                            Err(e) => app.report(e, w, cx),
                                        }
                                        cx.notify();
                                    }
                                });
                            })),
                    ),
            );
        }
        if others {
            rows = rows.child(
                row_button("model-options", 32.)
                    .label("模型选项…")
                    .disabled(!enabled)
                    .on_click(cx.listener(|p, _, w, cx| {
                        p.with_app(w, cx, |app, w, cx| {
                            if app.can_change_model()
                                && app.ensure_composer_session(w, cx).is_some()
                            {
                                app.model_panel = None;
                                app.model_options(w, cx);
                                cx.notify();
                            }
                        });
                    })),
            );
        }
        if !self.welcome {
            rows = rows.child(
                row_button("model-harnesses", 32.)
                    .label("切换助手")
                    .dropdown_caret(true)
                    .disabled(!enabled)
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.drivers_open = !p.drivers_open;
                        cx.notify();
                    })),
            );
            if self.drivers_open {
                for h in app.controller.registry.list() {
                    let id = h.id();
                    rows = rows.child(
                        row_button(
                            SharedString::from(format!("choose-harness-{}", id.key())),
                            32.,
                        )
                        .disabled(!enabled)
                        .child(palette::harness_mark(id, px(16.), cx))
                        .label(h.display_name())
                        .when(id == harness, |b| {
                            b.child(app_icon("icons/hugeicons/check.svg").size(px(12.)))
                        })
                        .on_click(cx.listener(move |p, _, w, cx| {
                            p.with_app(w, cx, |app, w, cx| {
                                if !app.can_change_model() {
                                    return;
                                }
                                if id != app.picker_harness() {
                                    app.choose(
                                        id,
                                        "default".into(),
                                        ReasoningLevel::Default,
                                        w,
                                        cx,
                                    );
                                }
                                app.model_panel = None;
                                cx.notify();
                            });
                        })),
                    );
                }
            }
        }
        rows
    }
}

impl Render for ModelPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.app.upgrade() else {
            return div().into_any_element();
        };
        let app = owner.read(cx);
        let harness = app.picker_harness();
        let (model, effort) = app.model_value();
        let catalog = Catalog::for_app(app, harness, model);
        self.active = self.active.min(catalog.main.len().saturating_sub(1));
        let width = px(256.).min((w.viewport_size().width - px(32.)).max(px(1.)));
        let header = div()
            .h(px(24.))
            .flex()
            .items_center()
            .justify_between()
            .px(px(10.))
            .child(
                detail("模型选择", cx)
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(
                detail(
                    app.controller
                        .registry
                        .get(harness)
                        .map(|h| h.display_name())
                        .unwrap_or_else(|| harness.label().into()),
                    cx,
                )
                .text_size(px(11.)),
            );
        let mut list = div()
            .id("model-picker-list")
            .track_focus(&self.focus)
            .key_context("ModelPickerList")
            .max_h(px(280.).min(w.viewport_size().height * 0.5))
            .overflow_y_scroll()
            .track_scroll(&self.main_scroll)
            .on_hover(cx.listener(|p, over: &bool, _, cx| {
                if !*over && p.pointing {
                    p.pointing = false;
                    cx.notify();
                }
            }));
        let count = catalog.main.len();
        macro_rules! navigate {
            ($action:ty, $key:literal) => {
                cx.listener(move |p, _: &$action, w, cx| {
                    p.pointing = true;
                    p.move_row(count, $key, false, cx);
                    w.prevent_default();
                })
            };
        }
        list = list
            .on_action(navigate!(SelectUp, "up"))
            .on_action(navigate!(SelectDown, "down"))
            .on_action(navigate!(SelectFirst, "home"))
            .on_action(navigate!(SelectLast, "end"))
            .on_action(cx.listener(|p, _: &Confirm, w, cx| p.pick_active(false, w, cx)));
        for (position, &i) in catalog.main.iter().enumerate() {
            list = list.child(self.model_row(&catalog, position, i, harness, cx));
        }
        let mut models = div().px(px(4.)).child(list);
        if !catalog.more.is_empty() {
            let anchor = self.more_anchor.clone();
            models = models.child(
                div()
                    .on_children_prepainted(move |bounds, w, _| {
                        if let Some(b) = bounds.first()
                            && anchor.replace(*b) != *b
                        {
                            w.request_animation_frame();
                        }
                    })
                    .id("more-models-trigger")
                    .on_hover(cx.listener(|p, over, w, cx| p.hover_more(*over, w, cx)))
                    .child(
                        row_button("more-models", 28.)
                            .track_focus(&self.more_focus)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .w_full()
                                    .child(div().flex_1().text_size(px(12.)).child("更多模型"))
                                    .child(detail(catalog.more.len().to_string(), cx))
                                    .child(
                                        app_icon("icons/hugeicons/arrow-right.svg").size(px(12.)),
                                    ),
                            )
                            .on_click(cx.listener(|p, _, w, cx| p.show_more(true, w, cx))),
                    ),
            );
        }
        let selected = &catalog.models[catalog.selected];
        let cache_note = app.cache_model_note();
        let locked_note = (!app.can_change_model()).then_some("本轮结束后可更改模型设置");
        let mut frame = div()
            .id("model-panel")
            .w(width)
            .rounded(px(10.))
            .text_color(cx.theme().popover_foreground)
            .on_mouse_down_out(cx.listener(|p, e: &MouseDownEvent, w, cx| {
                if !p.more_open || !p.fly_bounds.get().is_some_and(|b| b.contains(&e.position)) {
                    p.close(w, cx);
                }
            }))
            .capture_key_down(cx.listener(move |p, e: &KeyDownEvent, w, cx| {
                if e.keystroke.modifiers != Modifiers::default()
                    || p.search.read(cx).focus_handle(cx).is_focused(w)
                {
                    return;
                }
                if let Some(n) = e
                    .keystroke
                    .key
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=4).contains(n))
                    && n <= count
                {
                    p.active = n - 1;
                    p.pick_active(false, w, cx);
                    cx.stop_propagation();
                    w.prevent_default();
                }
            }))
            .child(
                div()
                    .id("model-settings-scroll")
                    .max_h((w.viewport_size().height - px(76.)).max(px(100.)))
                    .overflow_y_scroll()
                    .child(header)
                    .child(div().mx(px(6.)).my(px(2.)).h(px(1.)).bg(cx.theme().border))
                    .child(models)
                    .child(div().mx(px(6.)).my(px(4.)).h(px(1.)).bg(cx.theme().border))
                    .child(self.settings(selected, harness, effort, app, cx))
                    .when(locked_note.is_some() || cache_note.is_some(), |el| {
                        el.child(
                            div()
                                .px(px(10.))
                                .py(px(6.))
                                .border_t_1()
                                .border_color(cx.theme().border)
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .when_some(locked_note, |foot, msg| foot.child(detail(msg, cx)))
                                .when_some(cache_note, |foot, hint| foot.child(detail(hint, cx))),
                        )
                    }),
            );
        if self.more_open && !catalog.more.is_empty() {
            let fly = self.fly_bounds.clone();
            let pos = Positioner::side(self.more_anchor.get())
                .placement(Placement::Right)
                .align(Align::Start)
                .offset(px(8.))
                .margin(px(12.))
                .occlude()
                .on_position(move |p| fly.set(Some(p.bounds)))
                .child(self.search_card(&catalog, harness, px(220.).min(width), cx));
            frame = frame.child(deferred(pos).with_priority(POPUP_PRIORITY + 1));
        }
        frame.into_any_element()
    }
}
