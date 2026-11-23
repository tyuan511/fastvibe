//! Follow-up controls shown while a turn is in progress.
use super::*;
use gpui_kit::component::FocusableExt;
mod stack;
mod tray;
use gpui_kit::component::{input::Escape, menu::PopupMenu, popover::Popover};
use std::{cell::Cell, rc::Rc};

impl App {
    pub(super) fn stop_button(&self, id: Uuid, stopping: bool, cx: &Context<Self>) -> Button {
        Button::new("composer-stop")
            .focus_ring(false)
            .small()
            .compact()
            .primary()
            .rounded_full()
            .size(px(28.))
            .p_0()
            .child(
                div()
                    .size(px(8.))
                    .rounded(px(1.6))
                    .bg(cx.theme().primary_foreground),
            )
            .disabled(stopping)
            .accessibility_label("停止生成")
            .tooltip("停止生成 · Esc")
            .on_click(cx.listener(move |app, _, window, cx| app.stop_composer_run(id, window, cx)))
    }

    fn stop_composer_run(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.controller.stop(id) {
            self.report(error, window, cx);
        }
        cx.notify();
    }

    pub(super) fn handle_composer_escape(
        &self,
        editor: Div,
        running: Option<(Uuid, bool, u64)>,
        cx: &Context<Self>,
    ) -> Div {
        let Some((id, false, _)) = running else {
            return editor;
        };
        // Give the input the first opportunity to close completion menus,
        // and leave Escape used to cancel native IME composition to the editor.
        let composing = Rc::new(Cell::new(false));
        let captured = composing.clone();
        let draft = self.draft.clone();
        editor
            .capture_action(move |_: &Escape, w, cx| {
                captured.set(draft.update(cx, |d, cx| d.marked_text_range(w, cx).is_some()));
                cx.propagate();
            })
            .on_action(cx.listener(move |app, _: &Escape, window, cx| {
                if composing.get() {
                    return;
                }
                if app.first_waiting().is_some() {
                    if !app.composer_has_input(cx) {
                        app.press_waiting(crate::ui::interactions::CardKey::Escape, window, cx);
                    }
                } else {
                    app.stop_composer_run(id, window, cx);
                }
            }))
    }

    pub(in crate::ui) fn queue_tray(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let session = self.controller.active()?;
        Some(tray::QueueTray {
            app: cx.weak_entity(),
            session: session.id,
        })
    }
}

#[derive(IntoElement)]
pub(super) struct BusySend {
    pub(super) keys: SendKey,
    pub(super) app: WeakEntity<App>,
    pub(super) run: Uuid,
    pub(super) editor: EntityId,
    pub(super) can_queue: bool,
    pub(super) can_steer: bool,
}
#[derive(Default)]
struct Hold {
    timer: Option<Task<()>>,
    menu: Option<Entity<PopupMenu>>,
    consumed: bool,
}

#[derive(Clone)]
struct SendTarget {
    app: WeakEntity<App>,
    run: Uuid,
    editor: EntityId,
}

impl SendTarget {
    fn matches(&self, app: &App) -> bool {
        app.draft.entity_id() == self.editor
            && app
                .controller
                .active_run()
                .is_some_and(|(id, _)| id == self.run)
    }

    fn send(&self, now: bool, w: &mut Window, cx: &mut gpui_kit::App) {
        let _ = self.app.update(cx, |app, cx| {
            if self.matches(app) {
                if now {
                    app.steer_draft(w, cx);
                } else {
                    app.submit(w, cx);
                }
            }
        });
    }
}

impl Hold {
    fn open(
        &mut self,
        target: SendTarget,
        keys: SendKey,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.menu.is_some()
            || !target.app.upgrade().is_some_and(|owner| {
                let app = owner.read(cx);
                target.matches(app) && app.can_steer()
            })
        {
            return false;
        }
        let width = px(312.).min(w.viewport_size().width - px(16.));
        let menu = PopupMenu::build(w, cx, |mut menu, _, _| {
            for (now, label, detail, icon, shortcut) in [
                (
                    false,
                    "加入队列",
                    "在当前回复结束后发送",
                    "icons/hugeicons/clock.svg",
                    keys.send_shortcut(),
                ),
                (
                    true,
                    "立即跟进",
                    "将消息交给正在运行的助手",
                    "icons/hugeicons/arrow-up.svg",
                    keys.steer_shortcut(),
                ),
            ] {
                let target = target.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, cx| {
                        let muted = cx.theme().muted_foreground;
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .py(px(6.))
                            .child(
                                div()
                                    .flex_none()
                                    .mt(px(2.))
                                    .child(app_icon(icon).size(px(16.)).text_color(muted)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div().text_size(px(13.)).line_height(px(18.)).child(label),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .line_height(px(16.))
                                            .text_color(muted)
                                            .child(detail),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(muted)
                                    .child(shortcut),
                            )
                    })
                    .on_click(move |_, w, cx| target.send(now, w, cx)),
                );
            }
            menu.min_w(width).max_w(width)
        });
        cx.subscribe_in(&menu, w, move |state, closed, _: &DismissEvent, w, cx| {
            if state.menu.as_ref() == Some(closed) {
                state.menu = None;
                if closed.focus_handle(cx).contains_focused(w, cx)
                    && let Some(owner) = target.app.upgrade()
                    && target.matches(owner.read(cx))
                {
                    owner.read(cx).draft.read(cx).focus_handle(cx).focus(w, cx);
                }
                cx.notify();
            }
        })
        .detach();
        menu.focus_handle(cx).focus(w, cx);
        self.menu = Some(menu);
        cx.notify();
        true
    }
}

impl RenderOnce for BusySend {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let can_steer = self.can_steer && self.can_queue;
        let keys = self.keys;
        let target = SendTarget {
            app: self.app,
            run: self.run,
            editor: self.editor,
        };
        let scope = SharedString::from(format!("queue-send-{}-{:?}", self.run, self.editor));
        let hold = w.use_keyed_state(scope.clone(), cx, |_, _| Hold::default());
        let click = hold.clone();
        let queue = target.clone();
        let button = send_button("composer-queue", "加入消息队列", self.can_queue, cx)
            .tooltip(format!(
                "加入队列 · {}{}",
                self.keys.send_shortcut(),
                if can_steer {
                    "，长按可立即跟进"
                } else {
                    ""
                }
            ))
            .on_click(move |_, w, cx| {
                let consumed = click.update(cx, |state, _| std::mem::take(&mut state.consumed));
                if !consumed {
                    queue.send(false, w, cx);
                }
            });
        if !can_steer {
            return button.into_any_element();
        }
        let down = hold.clone();
        let up = hold.clone();
        let leave = hold.clone();
        let held_target = target.clone();
        let button = button
            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                down.update(cx, |state, cx| {
                    state.consumed = false;
                    let target = held_target.clone();
                    state.timer = Some(cx.spawn_in(w, async move |weak, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(450))
                            .await;
                        let _ = weak.update_in(cx, |s, w, cx| {
                            s.consumed = s.open(target, keys, w, cx);
                        });
                    }));
                });
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                up.update(cx, |s, _| s.timer = None);
            });
        let changed = hold.clone();
        let menu = hold.read(cx).menu.clone();
        let popover = Popover::new(scope)
            .appearance(false)
            .overlay_closable(false)
            .anchor(Anchor::BottomRight)
            .offset(px(8.))
            .mouse_button(MouseButton::Right)
            .open(menu.is_some())
            .trigger(button)
            .on_open_change(move |open, w, cx| {
                changed.update(cx, |s, cx| {
                    if *open {
                        s.open(target.clone(), keys, w, cx);
                    } else {
                        s.menu = None;
                        cx.notify();
                    }
                })
            })
            .content(move |_, _, _| div().children(menu.clone()))
            .into_any_element();
        div()
            .id("composer-queue-hover")
            .on_hover(move |over, _, cx| {
                if !over {
                    leave.update(cx, |s, _| s.timer = None);
                }
            })
            .child(popover)
            .into_any_element()
    }
}
