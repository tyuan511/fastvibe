//! Native model and reasoning controls shared by the welcome and conversation composers.
use super::*;
use fastvibe_core::{ConfigOptionKind, ConfigValue, ModelSpec};
use gpui_kit::component::FocusableExt;
use gpui_kit::{
    base::{
        Align, Placement, Positioner,
        actions::{Cancel, Confirm, SelectDown, SelectFirst, SelectLast, SelectUp},
    },
    component::{
        input::{Escape, MoveDown, MoveUp},
        popover::Popover,
        switch::Switch,
    },
};
use std::{cell::Cell, rc::Rc};

mod catalog;
use catalog::{Catalog, compatible, effective, levels, name, next_effort};
mod panel;

pub(in crate::ui) struct ModelPanel {
    app: WeakEntity<App>,
    welcome: bool,
    focus: FocusHandle,
    more_focus: FocusHandle,
    pointing: bool,
    search: Entity<InputState>,
    active: usize,
    more_active: usize,
    more_open: bool,
    drivers_open: bool,
    setting_hovered: bool,
    main_scroll: ScrollHandle,
    more_scroll: ScrollHandle,
    more_anchor: Rc<Cell<Bounds<Pixels>>>,
    fly_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    hover_timer: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

pub(crate) fn bind_keys(cx: &mut gpui_kit::App) {
    let list = Some("ModelPickerList");
    cx.bind_keys([
        KeyBinding::new("up", SelectUp, list),
        KeyBinding::new("down", SelectDown, list),
        KeyBinding::new("home", SelectFirst, list),
        KeyBinding::new("end", SelectLast, list),
        KeyBinding::new("space", Confirm { secondary: false }, list),
        KeyBinding::new("enter", Confirm { secondary: false }, list),
    ]);
}

impl App {
    pub(in crate::ui) fn picker_harness(&self) -> HarnessId {
        self.controller
            .active()
            .map(|s| s.harness)
            .or_else(|| self.controller.draft_defaults().map(|d| d.harness))
            .or_else(|| {
                self.controller
                    .registry
                    .get(HarnessId::Codex)
                    .map(|h| h.id())
            })
            .or_else(|| self.controller.registry.list().first().map(|h| h.id()))
            .unwrap_or(HarnessId::Codex)
    }

    fn model_value(&self) -> (&str, ReasoningLevel) {
        self.controller
            .active()
            .map(|s| (s.model.as_str(), s.reasoning))
            .or_else(|| {
                self.controller
                    .draft_defaults()
                    .map(|d| (d.model.as_str(), d.reasoning))
            })
            .unwrap_or(("default", ReasoningLevel::Default))
    }

    pub(super) fn can_change_model(&self) -> bool {
        !self
            .controller
            .active()
            .is_some_and(|s| s.archived || s.state.is_active())
    }

    pub(super) fn model_picker(
        &self,
        welcome: bool,
        unpaid: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let harness = self.picker_harness();
        let (id, effort) = self.model_value();
        let catalogs = self.controller.catalogs();
        let selected = catalogs
            .get(&harness)
            .and_then(|ms| ms.iter().find(|m| m.id == id));
        let last = (id == "default")
            .then(|| {
                self.controller
                    .view
                    .as_ref()?
                    .runs
                    .iter()
                    .rev()
                    .find(|r| r.harness == harness)?
                    .view
                    .model
                    .as_deref()
            })
            .flatten()
            .filter(|id| *id != "default");
        let title = selected.map(name).unwrap_or(if id == "default" {
            "默认模型"
        } else {
            id.rsplit('/').next().unwrap_or(id)
        });
        let tooltip = match last {
            Some(previous) => format!("{} · {title} · 上次回复使用 {previous}", harness.label()),
            None => format!("{} · {title}", harness.label()),
        };
        let shown = selected.map_or(effort, |m| effective(m, effort));
        let button = Button::new("model-picker")
            .focus_ring(false)
            .small()
            .ghost()
            .compact()
            .h(tokens::CONTROL_SM)
            .rounded_full()
            .pl(px(8.))
            .pr(px(10.))
            .min_w_0()
            .max_w_full()
            .flex_shrink(1.)
            .accessibility_label(if unpaid {
                format!("选择模型，{title} 余额不足")
            } else {
                format!("选择模型和思考强度，当前为 {title}")
            })
            .tooltip(tooltip)
            .child(
                tokens::button_row(tokens::TEXT_BODY, tokens::BAR_GAP)
                    .max_w_full()
                    .when(unpaid, |row| {
                        row.child(
                            div()
                                .size(px(6.))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(cx.theme().danger),
                        )
                    })
                    .child(palette::harness_mark(harness, tokens::ICON_SM, cx))
                    .child(div().min_w_0().truncate().child(title.to_owned()))
                    .when(
                        shown != ReasoningLevel::Default
                            || selected.is_some_and(|m| !levels(m).is_empty()),
                        |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .ml(px(-2.))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(reasoning_label(shown)),
                            )
                        },
                    )
                    .child(
                        app_icon("icons/hugeicons/caret-down.svg")
                            .size(px(14.))
                            .ml(px(-2.))
                            .flex_shrink_0()
                            .text_color(cx.theme().muted_foreground),
                    ),
            );
        let panel = self.model_panel.clone();
        let owner = cx.weak_entity();
        let key_owner = owner.clone();
        div()
            .min_w_0()
            .max_w_full()
            .on_key_down(move |e: &KeyDownEvent, w, cx| {
                if e.keystroke.modifiers == Modifiers::default()
                    && matches!(e.keystroke.key.as_str(), "up" | "down")
                {
                    let opened = key_owner
                        .update(cx, |app, cx| {
                            if app.model_panel.is_some() {
                                return false;
                            }
                            app.open_models(welcome, w, cx);
                            true
                        })
                        .unwrap_or(false);
                    if opened {
                        cx.stop_propagation();
                        w.prevent_default();
                    }
                }
            })
            .child(
                Popover::new("composer-models")
                    .trigger_style(StyleRefinement::default().min_w_0().max_w_full())
                    .anchor(Anchor::BottomRight)
                    .offset(px(6.))
                    .p_0()
                    .rounded(px(10.))
                    .open(panel.is_some())
                    .track_focus(&self.model_list_focus)
                    .overlay_closable(false)
                    .trigger(button)
                    .on_open_change(move |open, w, cx| {
                        let _ = owner.update(cx, |app, cx| {
                            if *open {
                                app.open_models(welcome, w, cx);
                            } else {
                                app.model_panel = None;
                                cx.notify();
                            }
                        });
                    })
                    .content(move |_, _, _| div().children(panel.clone())),
            )
            .into_any_element()
    }

    pub(super) fn open_models(&mut self, welcome: bool, w: &mut Window, cx: &mut Context<Self>) {
        let owner = cx.entity();
        let catalog = Catalog::for_app(self, self.picker_harness(), self.model_value().0);
        let active = catalog
            .main
            .iter()
            .position(|i| *i == catalog.selected)
            .unwrap_or(0);
        let list_focus = self.model_list_focus.clone();
        self.model_panel =
            Some(cx.new(|cx| ModelPanel::new(&owner, list_focus, welcome, active, w, cx)));
        cx.notify();
    }

    pub(super) fn settings_shortcut_available(
        &self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.can_change_model()
            && self.draft.read(cx).focus_handle(cx).is_focused(w)
            && self
                .draft
                .update(cx, |i, cx| i.marked_text_range(w, cx).is_none())
    }

    pub(super) fn cycle_composer_effort(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &e.keystroke;
        if e.prefer_character_input
            || e.is_held
            || key.modifiers
                != (Modifiers {
                    alt: true,
                    ..Default::default()
                })
            || !key.key.eq_ignore_ascii_case("e")
            || key
                .key_char
                .as_deref()
                .is_some_and(|ch| !ch.is_empty() && !ch.eq_ignore_ascii_case("e"))
            || !self.settings_shortcut_available(w, cx)
        {
            return;
        }
        let harness = self.picker_harness();
        let (id, effort) = self.model_value();
        let catalog = Catalog::for_app(self, harness, id);
        if let Some(next) = next_effort(&catalog.models[catalog.selected], effort) {
            self.choose(harness, id.to_owned(), next, w, cx);
            w.prevent_default();
            cx.stop_propagation();
        }
    }
}

impl ModelPanel {
    fn new(
        app: &Entity<App>,
        focus: FocusHandle,
        welcome: bool,
        active: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(w, cx).placeholder("搜索模型"));
        let events = cx.subscribe_in(&search, w, |p, _, event, w, cx| match event {
            InputEvent::Change => {
                p.more_active = 0;
                p.more_scroll.scroll_to_item(0);
                cx.notify();
            }
            InputEvent::PressEnter { shift: false, .. } if p.more_open => {
                p.pick_active(true, w, cx)
            }
            _ => {}
        });
        let owner_changes = cx.observe(app, |_, _, cx| cx.notify());
        Self {
            app: app.downgrade(),
            welcome,
            focus,
            pointing: false,
            more_focus: cx.focus_handle(),
            search,
            active,
            more_active: 0,
            more_open: false,
            drivers_open: false,
            setting_hovered: false,
            main_scroll: ScrollHandle::new(),
            more_scroll: ScrollHandle::new(),
            more_anchor: Default::default(),
            fly_bounds: Default::default(),
            hover_timer: None,
            _subscriptions: vec![events, owner_changes],
        }
    }

    fn catalog(&self, cx: &gpui_kit::App) -> Option<Catalog> {
        let owner = self.app.upgrade()?;
        let app = owner.read(cx);
        Some(Catalog::for_app(
            app,
            app.picker_harness(),
            app.model_value().0,
        ))
    }

    fn with_app(
        &self,
        w: &mut Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut App, &mut Window, &mut Context<App>),
    ) {
        let panel = cx.entity_id();
        let _ = self.app.update(cx, |app, cx| {
            if app
                .model_panel
                .as_ref()
                .is_some_and(|p| p.entity_id() == panel)
            {
                act(app, w, cx);
            }
        });
    }

    fn close(&self, w: &mut Window, cx: &mut Context<Self>) {
        self.with_app(w, cx, |app, _, cx| {
            app.model_panel = None;
            cx.notify();
        });
    }

    fn pick(&self, index: usize, catalog: &Catalog, w: &mut Window, cx: &mut Context<Self>) {
        let model = &catalog.models[index];
        self.with_app(w, cx, |app, w, cx| {
            if !app.can_change_model() {
                return;
            }
            let (id, effort) = app.model_value();
            if id != model.id {
                app.choose(
                    app.picker_harness(),
                    model.id.clone(),
                    compatible(model, effort),
                    w,
                    cx,
                );
            }
            app.model_panel = None;
            cx.notify();
        });
    }

    fn pick_active(&self, more: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.catalog(cx) else { return };
        let index = if more {
            c.matches(&self.search.read(cx).value())
                .get(self.more_active)
                .copied()
        } else {
            c.main.get(self.active).copied()
        };
        if let Some(i) = index {
            self.pick(i, &c, w, cx);
        }
    }

    fn move_row(&mut self, count: usize, key: &str, more: bool, cx: &mut Context<Self>) {
        if count == 0 {
            return;
        }
        let (index, scroll) = if more {
            (&mut self.more_active, &self.more_scroll)
        } else {
            (&mut self.active, &self.main_scroll)
        };
        *index = match key {
            "up" => (*index + count - 1) % count,
            "down" => (*index + 1) % count,
            "home" => 0,
            _ => count - 1,
        };
        scroll.scroll_to_item(*index);
        cx.notify();
    }

    fn show_more(&mut self, focus: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.hover_timer = None;
        if !self.more_open {
            self.more_active = 0;
            self.more_open = true;
        }
        if focus {
            self.search.update(cx, |s, cx| s.focus(w, cx));
        }
        cx.notify();
    }

    fn hide_more(&mut self, focus: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.more_open = false;
        self.hover_timer = None;
        self.fly_bounds.set(None);
        self.search.update(cx, |s, cx| s.set_value("", w, cx));
        if focus {
            self.more_focus.focus(w, cx);
        }
        cx.notify();
    }

    fn hover_more(&mut self, over: bool, w: &Window, cx: &mut Context<Self>) {
        self.hover_timer = None;
        if over == self.more_open || (!over && self.search.read(cx).focus_handle(cx).is_focused(w))
        {
            return;
        }
        self.hover_timer = Some(cx.spawn_in(w, async move |p, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(if over { 90 } else { 220 }))
                .await;
            let _ = p.update_in(cx, |p, w, cx| {
                if over {
                    p.show_more(false, w, cx);
                } else if !p.search.read(cx).focus_handle(cx).is_focused(w) {
                    p.hide_more(false, w, cx);
                }
            });
        }));
    }
}
