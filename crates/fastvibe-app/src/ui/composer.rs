//! Composer, model controls and new-session home.
use super::*;
use gpui_kit::component::FocusableExt;
use std::{cell::RefCell, rc::Rc};

mod add_menu;
pub(super) use add_menu::AddMenu;
mod approval;
pub(super) use approval::ApprovalPicker;
mod menu_bounds;
mod menu_motion;
pub(super) use menu_bounds::ComposerBounds;
mod attachments;
mod chips;
mod credit;
pub(super) use chips::DraftChips;
mod history;
pub(super) use history::InputHistory;
mod model_picker;
mod queue;
mod suggestions;
pub(super) use model_picker::ModelPanel;
pub(crate) fn bind_keys(cx: &mut gpui_kit::App) {
    menu_bounds::bind_keys(cx);
    model_picker::bind_keys(cx);
    super::prompt_keys::bind_keys(cx);
}
pub(super) use suggestions::Suggestions;

/// Clicking the space around the editor or between the toolbar groups focuses
/// the draft. Controls, attachments and the editable text handle their own input.
fn writing_surface(draft: &Entity<TextareaState>) -> Div {
    let children = Rc::new(RefCell::new(Vec::<Bounds<Pixels>>::new()));
    let measured = children.clone();
    let draft = draft.clone();
    div()
        .cursor(CursorStyle::IBeam)
        .on_children_prepainted(move |bounds, _, _| *measured.borrow_mut() = bounds)
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            if !window.default_prevented()
                && !children
                    .borrow()
                    .iter()
                    .any(|b| b.contains(&event.position))
            {
                draft.update(cx, |input, cx| input.focus(window, cx));
                window.prevent_default();
            }
        })
}

pub(super) fn send_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    cx: &gpui_kit::App,
) -> Button {
    use gpui_kit::component::button::ButtonCustomVariant;
    let theme = cx.theme();
    let dark = theme.is_dark();
    let tint = theme.info;
    let color = tint.blend(theme.foreground.opacity(if dark { 0.46 } else { 0.10 }));
    let hover = tint.opacity(if dark { 0.23 } else { 0.14 });
    Button::new(id)
        .focus_ring(false)
        .small()
        .compact()
        .size(px(28.))
        .p_0()
        .rounded_full()
        .border_0()
        .custom(
            ButtonCustomVariant::new(cx)
                .color(tint.opacity(if dark { 0.16 } else { 0.09 }))
                .foreground(color)
                .hover(hover)
                .active(hover),
        )
        .disabled(!enabled)
        .when(!enabled, |b| {
            b.bg(theme.foreground.opacity(if dark { 0.09 } else { 0.06 }))
                .text_color(theme.foreground.opacity(0.42))
        })
        .accessibility_label(label)
        .child(app_icon("icons/hugeicons/send.svg").size(px(16.)))
}

impl App {
    pub(super) fn ensure_composer_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Uuid> {
        if let Some(id) = self.controller.snapshot.active_session {
            return Some(id);
        }
        match self.controller.new_session() {
            Ok(id) => {
                self.remember_selection();
                if self
                    .controller
                    .active()
                    .is_some_and(|s| s.scratch_directory.is_some())
                {
                    self.refresh_worktree(window, cx);
                }
                self.catalog_changed(window, cx);
                self.event_history.changed();
                self.sync_rows(cx);
                Some(id)
            }
            Err(error) => {
                self.report(error, window, cx);
                None
            }
        }
    }

    pub(super) fn composer(
        &self,
        width: Pixels,
        welcome: bool,
        can_send: bool,
        running: Option<(Uuid, bool, u64)>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let size = self.controller.text_size();
        let unpaid = self.credit_run().filter(|_| !welcome && running.is_none());
        let add = self.attachment_menu(cx);
        let paste_target = cx.weak_entity();
        let has_input = !self.draft.read(cx).value().trim().is_empty()
            || self.has_draft_attachments()
            || self.imports_pending();
        let action = if let Some((id, stopping, _)) = running {
            if has_input {
                queue::BusySend {
                    app: cx.weak_entity(),
                    run: id,
                    editor: self.draft.entity_id(),
                    can_queue: can_send,
                    can_steer: self.can_steer(),
                    keys: self.controller.send_key(),
                }
                .into_any_element()
            } else {
                self.stop_button(id, stopping, cx).into_any_element()
            }
        } else {
            send_button("composer-send", "发送消息", can_send, cx)
                .tooltip(format!(
                    "发送消息 · {}",
                    self.controller.send_key().send_shortcut()
                ))
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                .into_any_element()
        };
        let theme = cx.theme();
        let rim = BoxShadow::new(px(0.), px(0.), theme.sidebar_border).spread_radius(px(0.5));
        let shadow = |alpha, blur| {
            BoxShadow::new(px(0.), px(1.), palette::tint(theme.overlay, alpha))
                .blur_radius(px(blur))
        };
        let mut tray_shadow = vec![if theme.is_dark() {
            BoxShadow::new(px(0.), px(0.), palette::tint(theme.sidebar_border, 0.10))
                .spread_radius(px(0.5))
        } else {
            rim.clone()
        }];
        if !theme.is_dark() {
            tray_shadow.push(shadow(0.1, 0.5).spread_radius(px(-1.)));
        }
        tray_shadow.push(shadow(if theme.is_dark() { 0.4 } else { 0.05 }, 1.));
        let card = writing_surface(&self.draft)
            .capture_key_down(cx.listener(Self::keep_link_shortcut))
            .capture_key_down(cx.listener(Self::cycle_composer_effort))
            .capture_action(cx.listener(Self::cycle_composer_mode))
            .w_full()
            .rounded(px(12.))
            .bg(theme.background.blend(theme.popover.opacity(0.575)))
            .shadow(vec![rim, shadow(0.04, 1.)])
            .pt(px(8.))
            .px(px(10.))
            .pb(px(6.))
            .children(self.history_header(cx))
            .when_some(unpaid, |card, run| card.child(self.credit_strip(run, cx)))
            .children(self.attachment_strip(cx))
            .child(
                self.prompt_editor(&self.draft, super::prompt_keys::Prompt::Main, cx)
                    .child(
                        self.chip_editor(cx)
                            .on_paste(move |item, window, cx| {
                                paste_target
                                    .update(cx, |app, cx| app.paste_attachments(item, window, cx))
                                    .unwrap_or(false)
                            })
                            .aria_label("消息输入框")
                            .appearance(false)
                            .bordered(false)
                            .px(px(4.))
                            .py_0()
                            .text_size(px(size.composer()))
                            .line_height(px(size.composer() + 4.))
                            .min_h(px(size.composer() + 4.)),
                    ),
            )
            .child(
                writing_surface(&self.draft)
                    .key_context(WORKSPACE_CONTROLS)
                    .mt(px(4.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .min_w_0()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .flex_shrink_0()
                            .child(add)
                            .children(self.approval_mode_button(width <= px(400.), cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .min_w_0()
                            .child(self.model_picker(welcome, unpaid.is_some(), cx))
                            .child(action),
                    ),
            );
        let card = self.history_controls(card, cx);
        let editor = div()
            .w_full()
            .min_w_0()
            .rounded(px(12.))
            .bg(if theme.is_dark() {
                theme.background.blend(theme.popover.opacity(0.15))
            } else {
                theme.secondary
            })
            .shadow(tray_shadow)
            .child(card)
            .child(self.environment_bar(width, welcome, cx));
        let editor = self.handle_composer_escape(editor, running, cx);
        let editor = self.suggestion_controls(editor, width, cx);
        div()
            .w_full()
            .min_w_0()
            .relative()
            .children(self.queue_tray(cx))
            .child(editor)
            .child(menu_motion::ComposerMenus(cx.weak_entity()))
            .when(
                !welcome && has_input && running.is_none() && unpaid.is_none(),
                |column| column.children(self.cache_notice(width, cx)),
            )
    }

    pub(super) fn recent_sessions_footer(&self, cx: &Context<Self>) -> impl IntoElement {
        let snapshot = &self.controller.snapshot;
        let mut sessions = snapshot
            .sessions
            .iter()
            .filter(|s| !s.archived && Some(s.id) != snapshot.active_session)
            .filter(|s| {
                s.updated_ms != 0
                    || !s.draft.trim().is_empty()
                    || !s.draft_attachments.is_empty()
                    || s.title != "New session"
            })
            .filter_map(|session| {
                snapshot
                    .projects
                    .iter()
                    .find(|project| project.id == session.project_id && !project.archived)
                    .map(|project| (session, project))
            })
            .collect::<Vec<_>>();
        sessions.sort_by_key(|(s, _)| std::cmp::Reverse(s.updated_ms));
        let mut list = div().w_full().max_w(px(640.));
        let count = sessions.len().min(3);
        if count == 0 {
            return list;
        }
        if !self.draft.read(cx).value().is_empty()
            || self
                .controller
                .active()
                .is_some_and(|session| !session.draft_attachments.is_empty())
            || self.imports_pending()
        {
            return list.h(px(28. + 22. + 36. * count as f32));
        }
        list = list.mt(px(28.)).child(
            div()
                .px(px(10.))
                .pb(px(6.))
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child("最近会话"),
        );
        for (session, project) in sessions.into_iter().take(3) {
            let id = session.id;
            let status = self.session_row_status(session);
            let title = if session.title == "New session" {
                "新对话"
            } else {
                &session.title
            };
            list = list.child(
                Button::new(SharedString::from(format!("recent-session-{id}")))
                    .focus_ring(false)
                    .ghost()
                    .compact()
                    .w_full()
                    .h(tokens::CONTROL_LG)
                    .px(px(10.))
                    .rounded(tokens::RADIUS_LG)
                    .accessibility_label(format!("打开会话 {title}"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .flex_1()
                            .min_w_0()
                            .child(palette::harness_mark(session.harness, px(16.), cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::NORMAL)
                                    .child(title.to_owned()),
                            )
                            .when(status == SessionStatus::Idle, |row| {
                                row.child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(cx.theme().muted_foreground)
                                        .child(relative_time(session.updated_ms)),
                                )
                            })
                            .when(status != SessionStatus::Idle, |row| {
                                row.child(palette::status_dot_sized(status, px(6.), cx))
                            })
                            .child(
                                div()
                                    .w(px(96.))
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(project.name.clone()),
                            ),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.select_session(id, window, cx)),
                    ),
            );
        }
        list
    }
}

pub(super) fn harness_items(
    mut menu: gpui_kit::component::menu::PopupMenu,
    drivers: &[std::sync::Arc<dyn fastvibe_core::harness::Harness>],
    target: &WeakEntity<App>,
    current: HarnessId,
) -> gpui_kit::component::menu::PopupMenu {
    for driver in drivers {
        let target = target.clone();
        let id = driver.id();
        menu = menu.item(
            PopupMenuItem::new(driver.display_name())
                .checked(id == current)
                .on_click(move |_, window, cx| {
                    if id != current {
                        let _ = target.update(cx, |app, cx| {
                            app.choose(id, "default".into(), ReasoningLevel::Default, window, cx)
                        });
                    }
                }),
        );
    }
    menu
}
