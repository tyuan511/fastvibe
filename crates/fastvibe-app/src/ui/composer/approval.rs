//! The approval picker, including the editor shortcut and the permission sent on the next turn.
use super::menu_bounds::{TabBack, TabForward};
use super::menu_motion::{Face, Frame, Placement};
use super::*;
use fastvibe_core::harness::approval::ApprovalMode;
use gpui_kit::base::{DeferredPopover, GlobalState};
use gpui_kit::component::FocusableExt;
use std::cell::Cell;

pub(in crate::ui) struct ApprovalPicker {
    trigger: FocusHandle,
    anchor: Rc<Cell<Bounds<Pixels>>>,
    menu: Option<Menu>,
}

struct Menu {
    focus: FocusHandle,
    active: ApprovalMode,
    highlight: bool,
    scroll: ScrollHandle,
    _blur: Subscription,
    _registration: DeferredPopover,
}

impl ApprovalPicker {
    pub(in crate::ui) fn new(cx: &gpui_kit::App) -> Self {
        Self {
            trigger: cx.focus_handle(),
            anchor: Default::default(),
            menu: None,
        }
    }
    pub(super) fn is_open(&self) -> bool {
        self.menu.is_some()
    }
    pub(in crate::ui) fn close(&mut self) {
        self.menu = None;
    }
}

fn icon(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::ReadOnly | ApprovalMode::Ask => "icons/hugeicons/shield.svg",
        ApprovalMode::WorkspaceWrite | ApprovalMode::AcceptEdits => {
            "icons/hugeicons/pencil-edit-01.svg"
        }
        ApprovalMode::Plan => "icons/hugeicons/view.svg",
        ApprovalMode::AutoReview | ApprovalMode::ClaudeAuto => "icons/hugeicons/security-check.svg",
        ApprovalMode::FullAccess => "icons/hugeicons/alert.svg",
    }
}

fn menu_height(choices: &[ApprovalMode]) -> Pixels {
    // 4px outside each end, a 22px header and 38px per two-line choice.
    let divider = if choices.contains(&ApprovalMode::FullAccess) {
        8.
    } else {
        0.
    };
    px(8. + 22. + choices.len() as f32 * 38. + divider)
}

fn row_top(choices: &[ApprovalMode], active: ApprovalMode) -> Pixels {
    let i = choices.iter().position(|&mode| mode == active).unwrap_or(0);
    let divider = if choices
        .iter()
        .take(i + 1)
        .any(|&mode| mode == ApprovalMode::FullAccess)
    {
        8.
    } else {
        0.
    };
    px(4. + 22. + i as f32 * 38. + divider)
}

#[derive(Debug, PartialEq)]
enum Key {
    Move(usize),
    Pick(ApprovalMode),
    Dismiss,
}

fn menu_key(key: &Keystroke, choices: &[ApprovalMode], active: ApprovalMode) -> Option<Key> {
    if key.modifiers.platform || key.modifiers.alt || key.modifiers.control || key.modifiers.shift {
        return None;
    }
    let index = choices.iter().position(|&m| m == active).unwrap_or(0);
    let last = choices.len().checked_sub(1)?;
    Some(match key.key.as_str() {
        "up" => Key::Move(index.saturating_sub(1)),
        "down" => Key::Move((index + 1).min(last)),
        "home" => Key::Move(0),
        "end" => Key::Move(last),
        "enter" | "space" => Key::Pick(choices[index]),
        "escape" => Key::Dismiss,
        s => {
            let [n @ b'1'..=b'9'] = s.as_bytes() else {
                return None;
            };
            Key::Pick(*choices.get((n - b'1') as usize)?)
        }
    })
}

impl App {
    fn approval_choices(&self) -> &'static [ApprovalMode] {
        self.controller
            .registry
            .get(self.picker_harness())
            .map_or(&[], |driver| driver.approval_modes())
    }

    fn current_approval(&self) -> ApprovalMode {
        ApprovalMode::selected(
            self.picker_harness(),
            self.approval_choices(),
            self.controller
                .active()
                .and_then(|s| s.config.get("approval_mode"))
                .or_else(|| {
                    self.controller
                        .draft_defaults()
                        .and_then(|d| d.config.get("approval_mode"))
                }),
        )
    }

    fn set_composer_approval(
        &mut self,
        mode: ApprovalMode,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_change_model() || !self.approval_choices().contains(&mode) {
            return;
        }
        if let Some(id) = self.ensure_composer_session(w, cx) {
            match self.controller.set_approval_mode(id, mode.key()) {
                Ok(()) => self.catalog_changed(w, cx),
                Err(error) => self.report(error, w, cx),
            }
            cx.notify();
        }
    }

    pub(super) fn cycle_composer_mode(
        &mut self,
        _: &gpui_kit::component::input::OutdentInline,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if w.modifiers()
            != (Modifiers {
                shift: true,
                ..Default::default()
            })
            || !self.settings_shortcut_available(w, cx)
        {
            cx.propagate();
            return;
        }
        let Some(mode) = self.current_approval().next(self.approval_choices()) else {
            cx.propagate();
            return;
        };
        self.set_composer_approval(mode, w, cx);
        w.prevent_default();
        cx.stop_propagation();
    }

    fn open_approval(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let choices = self.approval_choices();
        if choices.is_empty()
            || !self.can_change_model()
            || self.approval_picker.menu.is_some()
            || self
                .composer_bounds
                .get()
                .approval(self.approval_picker.anchor.get(), menu_height(choices))
                .is_none()
        {
            return;
        }
        self.add_menu = None;
        let focus = cx.focus_handle();
        let blur = cx.on_focus_out(&focus, w, |app, _, _, cx| {
            app.approval_picker.close();
            cx.notify();
        });
        focus.focus(w, cx);
        let selected = self.current_approval();
        let active = if choices.contains(&selected) {
            selected
        } else {
            choices[0]
        };
        let scroll = ScrollHandle::new();
        if let Some(index) = choices.iter().position(|&mode| mode == active) {
            scroll.scroll_to_item(index + 1);
        }
        self.approval_picker.menu = Some(Menu {
            focus,
            active,
            highlight: w.last_input_was_keyboard(),
            scroll,
            _blur: blur,
            _registration: GlobalState::register_deferred_popover(cx),
        });
        cx.notify();
    }

    fn dismiss_approval(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.approval_picker.close();
        self.approval_picker.trigger.focus(w, cx);
        cx.notify();
    }

    fn pick_approval(&mut self, mode: ApprovalMode, w: &mut Window, cx: &mut Context<Self>) {
        if self.approval_picker.menu.is_some() {
            self.dismiss_approval(w, cx);
            self.set_composer_approval(mode, w, cx);
        }
    }

    pub(super) fn approval_mode_button(
        &self,
        compact: bool,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement> {
        if self.approval_choices().is_empty() {
            return None;
        }
        let mode = self.current_approval();
        let name = mode.label();
        let open = self.approval_picker.menu.is_some();
        let danger = mode == ApprovalMode::FullAccess;
        let anchor = self.approval_picker.anchor.clone();
        let color = if danger {
            cx.theme().danger
        } else {
            cx.theme().muted_foreground
        };
        let wash = if danger {
            color.opacity(0.09)
        } else {
            cx.theme().accent
        };
        Some(
            div()
                .on_children_prepainted(move |bounds, w, _| {
                    if let Some(&button) = bounds.first()
                        && anchor.replace(button) != button
                        && open
                    {
                        w.request_animation_frame();
                    }
                })
                .on_key_down(cx.listener(|app, e: &KeyDownEvent, w, cx| {
                    if e.keystroke.modifiers == Modifiers::default()
                        && matches!(e.keystroke.key.as_str(), "up" | "down")
                    {
                        app.open_approval(w, cx);
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                }))
                .child(
                    Button::new("approval-mode-picker")
                        .focus_ring(false)
                        .track_focus(&self.approval_picker.trigger)
                        .small()
                        .compact()
                        .ghost()
                        .rounded_full()
                        .h(tokens::CONTROL_SM)
                        .when(compact, |b| b.w(tokens::CONTROL_SM).p_0())
                        .when(!compact, |b| b.pl(px(8.)).pr(px(10.)))
                        .when(open, |b| b.bg(wash))
                        .text_color(color)
                        .child(
                            tokens::button_row(tokens::TEXT_BODY, tokens::BAR_GAP)
                                .child(app_icon(icon(mode)).size(tokens::ICON_SM).text_color(color))
                                .when(!compact, |row| {
                                    row.child(div().min_w_0().truncate().child(name))
                                }),
                        )
                        .accessibility_label(format!("权限模式 · {name}"))
                        .tooltip(format!("{name} · Shift+Tab 切换模式"))
                        .disabled(!self.can_change_model())
                        .when(open, |b| {
                            b.on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                        })
                        .on_click(cx.listener(|app, _, w, cx| {
                            if app.approval_picker.menu.is_some() {
                                app.dismiss_approval(w, cx);
                            } else {
                                app.open_approval(w, cx);
                            }
                        })),
                ),
        )
    }

    pub(super) fn approval_popup(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.approval_picker.menu.as_ref();
        let choices = self.approval_choices();
        let anchor = self.approval_picker.anchor.clone();
        let face = menu.and_then(|menu| {
            let trigger = anchor.get();
            let panel = self
                .composer_bounds
                .get()
                .approval(trigger, menu_height(choices))?;
            Some(Face {
                placement: Placement {
                    panel,
                    trigger,
                    above: panel.bottom() <= trigger.top(),
                    wide: false,
                },
                active: (row_top(choices, menu.active), px(38.)),
                highlighted: menu.highlight,
                scroll: menu.scroll.clone(),
            })
        });
        if menu.is_some() && face.is_none() {
            self.dismiss_approval(w, cx);
            return None;
        }
        let frame = Frame::sample(
            ("composer-approval-motion", self.draft.entity_id()).into(),
            face,
            w,
            cx,
        )?;
        let selected = self.current_approval();
        let theme = cx.theme();
        let mut rows =
            frame.list("approval-choices").child(
                div()
                    .flex()
                    .gap(px(12.))
                    .items_center()
                    .justify_between()
                    .px(px(8.))
                    .h(px(22.))
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child("权限模式")
                    .child(div().truncate().text_size(px(11.)).child(
                        if cfg!(target_os = "macos") {
                            "⇧ Tab 切换模式"
                        } else {
                            "Shift Tab 切换模式"
                        },
                    )),
            );
        for (i, &mode) in choices.iter().enumerate() {
            let checked = mode == selected;
            let alert = mode == ApprovalMode::FullAccess;
            let color = if alert {
                theme.danger
            } else {
                theme.foreground
            };
            let row = div()
                .id(("approval-option", i))
                .relative()
                .top(frame.row_offset())
                .when_some(menu, |d, menu| {
                    d.role(accesskit::Role::ListBoxOption)
                        .aria_selected(checked)
                        .aria_label(format!("{}，{}", mode.label(), mode.description()))
                        .when(menu.active == mode, |d| d.aria_active_descendant())
                        .cursor_pointer()
                })
                .flex()
                .items_start()
                .w_full()
                .h(px(38.))
                .rounded(px(6.))
                .py(px(4.))
                .px(px(8.))
                .gap(px(8.))
                .when(checked, |d| d.bg(theme.accent))
                .child(
                    app_icon(icon(mode))
                        .size(px(14.))
                        .mt(px(2.))
                        .flex_shrink_0()
                        .text_color(if alert {
                            theme.danger
                        } else {
                            theme.muted_foreground
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_color(color)
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .when(checked, |d| d.font_weight(FontWeight::MEDIUM))
                                .child(mode.label()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .line_height(px(14.))
                                .text_color(theme.muted_foreground)
                                .child(mode.description()),
                        ),
                )
                .when(checked, |d| {
                    d.child(
                        app_icon("icons/hugeicons/check.svg")
                            .size(px(14.))
                            .mt(px(2.))
                            .flex_shrink_0(),
                    )
                })
                .when(!checked, |d| {
                    d.child(
                        div()
                            .min_w(px(16.))
                            .mt(px(2.))
                            .text_center()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(theme.muted_foreground)
                            .child((i + 1).to_string()),
                    )
                })
                .when(menu.is_some(), |d| {
                    d.on_hover(cx.listener(move |app, over: &bool, _, cx| {
                        if *over
                            && let Some(menu) = &mut app.approval_picker.menu
                            && (menu.active != mode || !menu.highlight)
                        {
                            menu.active = mode;
                            menu.highlight = true;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(move |app, _, w, cx| app.pick_approval(mode, w, cx)))
                });
            rows = rows.child(
                div()
                    .when(alert, |d| {
                        d.mt(px(4.))
                            .border_t(px(0.5))
                            .border_color(theme.sidebar_border)
                            .pt(px(3.5))
                    })
                    .child(row),
            );
        }
        let panel = div()
            .id("composer-approval-panel")
            .when_some(menu, |panel, menu| {
                panel
                    .role(accesskit::Role::ListBox)
                    .aria_label("权限模式")
                    .key_context("ComposerApprovalMenu")
                    .track_focus(&menu.focus)
                    .capture_key_down(cx.listener(|app, e: &KeyDownEvent, w, cx| {
                        let choices = app.approval_choices();
                        let Some(menu) = &mut app.approval_picker.menu else {
                            return;
                        };
                        match menu_key(&e.keystroke, choices, menu.active) {
                            Some(Key::Move(i)) => {
                                menu.active = choices[i];
                                menu.highlight = true;
                                menu.scroll.scroll_to_item(i + 1); // The title is the first scroll child.
                            }
                            Some(Key::Pick(mode)) => app.pick_approval(mode, w, cx),
                            Some(Key::Dismiss) => app.dismiss_approval(w, cx),
                            None => return,
                        }
                        cx.notify();
                        cx.stop_propagation();
                        w.prevent_default();
                    }))
                    .on_action(cx.listener(|app, _: &TabForward, w, cx| {
                        app.dismiss_approval(w, cx);
                        w.focus_next(cx);
                        cx.stop_propagation();
                    }))
                    .on_action(cx.listener(|app, _: &TabBack, w, cx| {
                        app.dismiss_approval(w, cx);
                        w.focus_prev(cx);
                        cx.stop_propagation();
                    }))
                    .on_mouse_down_out(cx.listener(move |app, e: &MouseDownEvent, _, cx| {
                        if !anchor.get().contains(&e.position) {
                            app.approval_picker.close();
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|app, over: &bool, _, cx| {
                        if !over
                            && let Some(menu) = &mut app.approval_picker.menu
                            && menu.highlight
                        {
                            menu.highlight = false;
                            cx.notify();
                        }
                    }))
            })
            .w_full()
            .child(rows);
        Some(frame.popup(panel, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{ApprovalMode, Key, Keystroke, menu_height, menu_key};
    use crate::layout::ui_px as px;
    use crate::ui::composer::ComposerBounds;
    use gpui_kit::{Bounds, point, size};

    #[test]
    fn numeric_and_navigation_keys_use_the_visible_driver_order() {
        use ApprovalMode::*;
        let modes = [ReadOnly, WorkspaceWrite, AutoReview, FullAccess];
        let key = |name| Keystroke::parse(name).unwrap();
        let press = |name, at| menu_key(&key(name), &modes, at);
        assert_eq!(press("1", AutoReview), Some(Key::Pick(ReadOnly)));
        assert_eq!(press("4", AutoReview), Some(Key::Pick(FullAccess)));
        assert_eq!(press("5", AutoReview), None);
        assert_eq!(press("cmd-4", ReadOnly), None);
        assert_eq!(press("up", ReadOnly), Some(Key::Move(0)));
        assert_eq!(press("end", ReadOnly), Some(Key::Move(3)));
        assert_eq!(press("home", FullAccess), Some(Key::Move(0)));
        assert_eq!(press("down", FullAccess), Some(Key::Move(3)));
        assert_eq!(
            press("space", WorkspaceWrite),
            Some(Key::Pick(WorkspaceWrite))
        );
        assert_eq!(press("enter", AutoReview), Some(Key::Pick(AutoReview)));
        assert_eq!(press("escape", FullAccess), Some(Key::Dismiss));
    }

    #[test]
    fn highlight_positions_include_the_title_and_the_full_access_separator() {
        use ApprovalMode::*;
        let modes = [ReadOnly, WorkspaceWrite, FullAccess];
        assert_eq!(super::row_top(&modes, ReadOnly), px(26.));
        assert_eq!(super::row_top(&modes, WorkspaceWrite), px(64.));
        assert_eq!(super::row_top(&modes, FullAccess), px(110.));
        assert!(
            (super::row_top(&modes, FullAccess) + px(42.) - menu_height(&modes)).abs() < px(0.001)
        );
    }

    #[test]
    fn approval_menu_anchors_at_the_button_and_uses_only_its_own_pane() {
        use ApprovalMode::*;
        let rect = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let height = menu_height(&[ReadOnly, WorkspaceWrite, AutoReview, FullAccess]);
        assert_eq!(height, px(190.));
        let layout = ComposerBounds {
            frame: rect(400., 10., 460., 680.),
            card: rect(422., 410., 410., 152.),
        };
        let up = layout
            .approval(rect(454., 486., 100., 28.), height)
            .unwrap();
        assert!((up.bottom() - px(486.)).abs() < px(0.001));
        assert_eq!(up.left(), px(454.));
        assert_eq!(up.size.width, px(392.));
        // The title and all modes can fit below. The same 172px above would be preferred by the wide add menu.
        let down = layout
            .approval(rect(454., 190., 100., 28.), height)
            .unwrap();
        assert!((down.top() - px(226.)).abs() < px(0.001));
        let narrow = ComposerBounds {
            frame: rect(550., 210., 256., 270.),
            card: rect(570., 260., 220., 130.),
        };
        let clipped = narrow.approval(rect(605., 370., 80., 28.), height).unwrap();
        assert!((clipped.left() - px(558.)).abs() < px(0.001));
        assert!((clipped.size.width - px(240.)).abs() < px(0.001));
        assert!((clipped.size.height - px(152.)).abs() < px(0.001));
        assert!(narrow.approval(rect(10., 10., 80., 28.), height).is_none());
    }
}
