use super::{
    stack::{Layer, Motion, TAB, TUCK},
    *,
};
use gpui_kit::component::FocusableExt;
use std::time::Instant;

#[derive(IntoElement)]
pub(super) struct QueueTray {
    pub(super) app: WeakEntity<App>,
    pub(super) session: Uuid,
}

struct TrayState {
    focus: FocusHandle,
    hovered: bool,
    hovered_item: Option<Uuid>,
    focused_item: Option<(Uuid, usize)>,
    focus_next: Option<Uuid>,
    dismiss: Option<Task<()>>,
    motion: Motion,
}

struct Entry {
    index: usize,
    id: Uuid,
    text: String,
    attachments: usize,
    pending: bool,
}

/// CSS collapses whitespace in a single-line queue preview; keep the underlying prompt intact.
fn summary(prompt: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    let mut count = 0;
    for c in prompt.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
        } else {
            if count + usize::from(space) >= 180 {
                out.push('…');
                break;
            }
            if space {
                out.push(' ');
                count += 1;
            }
            out.push(c);
            space = false;
            count += 1;
        }
    }
    out
}

impl RenderOnce for QueueTray {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let Some(owner) = self.app.upgrade() else {
            return Empty.into_any_element();
        };
        let session = self.session;
        let state = w.use_keyed_state(
            SharedString::from(format!("queue-{session}")),
            cx,
            |w, cx| {
                let focus = cx.focus_handle();
                cx.on_focus_in(&focus, w, |_, _, cx| cx.notify()).detach();
                cx.on_focus_out(&focus, w, |s: &mut TrayState, _, _, cx| {
                    s.focused_item = None;
                    s.focus_next = None;
                    cx.notify();
                })
                .detach();
                TrayState {
                    focus,
                    hovered: false,
                    hovered_item: None,
                    focused_item: None,
                    focus_next: None,
                    dismiss: None,
                    motion: Motion::default(),
                }
            },
        );
        let app = owner.read(cx);
        let Some(chat) = app.controller.active().filter(|s| s.id == session) else {
            return Empty.into_any_element();
        };
        let count = chat.queue.len();
        let focused = state.read(cx).focus.contains_focused(w, cx);
        if count == 0 {
            if focused {
                app.draft.read(cx).focus_handle(cx).focus(w, cx);
            }
            state.update(cx, |s, _| {
                s.motion = Motion::default();
                s.hovered = false;
                s.hovered_item = None;
                s.focused_item = None;
                s.dismiss = None;
                s.focus_next = None;
            });
            return Empty.into_any_element();
        }
        let open = count > 1 && (focused || state.read(cx).hovered);
        let replacement = state.read(cx).focused_item.and_then(|(id, index)| {
            (focused
                && chat.queue.get(index).is_none_or(|i| i.id != id)
                && !chat.queue.iter().any(|i| i.id == id))
            .then(|| {
                let index = index.min(count - 1);
                (index, chat.queue[index].id)
            })
        });
        let reduced = cx.reduce_motion();
        let animate = state.update(cx, |s, cx| {
            let animate = s.motion.advance(Instant::now(), open, count, reduced);
            if let Some((index, id)) = replacement {
                s.focus.focus(w, cx);
                s.focused_item = None;
                s.focus_next = Some(id);
                s.motion.reveal(index);
            }
            animate
        });
        if animate {
            w.request_animation_frame();
        }
        let s = state.read(cx);
        let motion = &s.motion;
        let app = owner.read(cx);
        let chat = app.controller.active().unwrap();
        let paused = chat.queue_paused;
        let running = app.controller.active_run().map(|(id, r)| Turn {
            id,
            stopping: r.stopping,
            steering: app.can_steer(),
        });
        let mut height = motion.hit_height();
        let mut cards = Vec::new();
        for index in motion.visible().into_iter().rev() {
            let p = Layer::at(index, motion.offset, motion.fan);
            height = height.max(TAB - TUCK - p.y);
            let item = &chat.queue[index];
            cards.push((
                p,
                Entry {
                    index,
                    id: item.id,
                    text: fastvibe_app::presentation::TerminalReport::parse(&item.prompt)
                        .map_or_else(|| summary(&item.prompt), |r| summary(&r.label())),
                    attachments: item.attachments.len(),
                    pending: app.steer_pending(item.id),
                },
            ));
        }
        let focus = s.focus.clone();
        let hover = state.clone();
        let wheel = state.clone();
        let keys = state.clone();
        let target = self.app.clone();
        let mut stack = div()
            .id("queued-stack")
            .absolute()
            .bottom(px(TUCK))
            .left_0()
            .right_0()
            .h(px(height))
            .overflow_hidden()
            .occlude()
            .on_hover(move |over, w, cx| {
                hover.update(cx, |s, cx| {
                    s.dismiss = None;
                    if *over {
                        s.hovered = true;
                        cx.notify();
                    } else {
                        s.dismiss = Some(cx.spawn_in(w, async move |weak, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(160))
                                .await;
                            let _ = weak.update(cx, |s, cx| {
                                s.hovered = false;
                                s.hovered_item = None;
                                cx.notify();
                            });
                        }));
                    }
                });
            })
            .on_scroll(move |e, w, cx| {
                if !open || count <= 3 {
                    return;
                }
                let delta = match e.delta {
                    ScrollDelta::Pixels(d) => logical_width(d.y),
                    ScrollDelta::Lines(d) => d.y,
                };
                if delta == 0. {
                    return;
                }
                wheel.update(cx, |s, cx| {
                    if s.focus.contains_focused(w, cx) && !s.focus.is_focused(w) {
                        s.focus.focus(w, cx);
                        s.focused_item = None;
                    }
                    s.motion.wheel(delta, e.delta.precise(), Instant::now());
                    cx.notify();
                });
                w.prevent_default();
                cx.stop_propagation();
            });
        for (p, entry) in cards {
            let row = self.card(
                entry,
                p,
                &state,
                QueueStatus {
                    count,
                    open,
                    paused,
                    running,
                },
                w,
                cx,
            );
            stack = stack.child(row.top(px(height - (TAB - TUCK) + p.y)));
        }
        div()
            .id("follow-up-queue")
            .role(accesskit::Role::Group)
            .aria_label(format!("消息队列，共 {count} 条"))
            .mx(px(14.))
            .h(px(TAB))
            .mb(px(-TUCK))
            .relative()
            .min_w_0()
            .track_focus(&focus)
            .tab_group()
            .tab_index(0)
            .on_key_down(move |e, w, cx| {
                if e.keystroke.modifiers != Modifiers::default() {
                    return;
                }
                let _ = target.update(cx, |app, cx| {
                    let Some(chat) = app.controller.active().filter(|s| s.id == session) else {
                        return;
                    };
                    let key = e.keystroke.key.as_str();
                    if key == "escape" {
                        keys.update(cx, |s, cx| {
                            s.hovered = false;
                            s.dismiss = None;
                            cx.notify();
                        });
                        app.draft.read(cx).focus_handle(cx).focus(w, cx);
                    } else {
                        let s = keys.read(cx);
                        let selected = s.focus_next.or(s.focused_item.map(|(id, _)| id));
                        let current =
                            selected.and_then(|id| chat.queue.iter().position(|i| i.id == id));
                        let front = s.motion.offset.round().max(0.) as usize;
                        let Some(index) = navigate(key, current, front, chat.queue.len()) else {
                            return;
                        };
                        let id = chat.queue[index].id;
                        keys.update(cx, |s, cx| {
                            s.focus.focus(w, cx);
                            s.motion.reveal(index);
                            s.focus_next = Some(id);
                            cx.notify();
                        });
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                });
            })
            .child(stack)
            .into_any_element()
    }
}

fn navigate(key: &str, current: Option<usize>, front: usize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let at = current.unwrap_or(front).min(last);
    // The next delivery sits at the bottom of the stack.
    Some(match key {
        "up" => current.map_or(at, |_| (at + 1).min(last)),
        "down" => current.map_or(at, |_| at.saturating_sub(1)),
        "pageup" => (at + 3).min(last),
        "pagedown" => at.saturating_sub(3),
        "home" => 0,
        "end" => last,
        _ => return None,
    })
}

#[derive(Clone, Copy)]
struct Turn {
    id: Uuid,
    stopping: bool,
    steering: bool,
}

#[derive(Clone, Copy)]
struct QueueStatus {
    count: usize,
    open: bool,
    paused: bool,
    running: Option<Turn>,
}

impl QueueTray {
    fn card(
        &self,
        entry: Entry,
        p: Layer,
        state: &Entity<TrayState>,
        status: QueueStatus,
        w: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> Div {
        let Entry {
            index,
            id,
            text,
            attachments,
            pending,
        } = entry;
        let muted = cx.theme().muted_foreground;
        let base = if cx.theme().is_dark() {
            cx.theme()
                .background
                .blend(cx.theme().secondary.opacity(0.12))
        } else {
            cx.theme().secondary
        };
        let background = base.blend(cx.theme().background.opacity(p.tint()));
        let card = div()
            .absolute()
            .left(px(p.inset))
            .right(px(p.inset))
            .h(px(p.height))
            .rounded_t(px(14. - 2. * p.shape))
            .rounded_b(px(12. * p.shape))
            .overflow_hidden()
            .border(px(0.5))
            .border_color(cx.theme().border)
            .bg(background)
            .opacity(p.alpha);
        if p.content <= 0. {
            return card;
        }
        let row_id = SharedString::from(format!("queued-item-{id}"));
        let focus = Self::row_focus(row_id.clone(), id, index, state, w, cx);
        let hovered = state.read(cx).hovered_item == Some(id);
        let highlighted = status.open
            && !state.read(cx).motion.scrolling()
            && (hovered || focus.contains_focused(w, cx));
        let actions = status.count == 1 || highlighted && p.content > 0.3;
        let hover = state.clone();
        let attachment_label = attachment_label(&text, attachments);
        let mut row = div()
            .id(row_id)
            .track_focus(&focus)
            .tab_group()
            .tab_index(index as isize)
            .tab_stop(p.content > 0.3)
            .role(accesskit::Role::Group)
            .aria_label(format!("第 {} 条，{text}{attachment_label}", index + 1))
            .on_hover(move |over, _, cx| {
                hover.update(cx, |s, cx| {
                    if *over {
                        s.hovered_item = Some(id);
                    } else if s.hovered_item == Some(id) {
                        s.hovered_item = None;
                    }
                    cx.notify();
                });
            })
            .h(px(p.height - p.padding))
            .pl(px(12.))
            .pr(px(10.))
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .opacity(if highlighted { 1. } else { p.content })
            .child(
                div()
                    .flex_none()
                    .min_w(px(18.))
                    .h(px(18.))
                    .px(px(5.))
                    .rounded(px(6.))
                    .bg(cx.theme().popover)
                    .border(px(0.5))
                    .border_color(cx.theme().border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.))
                    .text_color(muted)
                    .font_weight(FontWeight::MEDIUM)
                    .child((index + 1).to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .when(!text.is_empty(), |line| {
                        line.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.))
                                .text_color(if highlighted {
                                    cx.theme().foreground
                                } else {
                                    muted
                                })
                                .child(text),
                        )
                    })
                    .when(!attachment_label.is_empty(), |line| {
                        line.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.))
                                .text_color(muted)
                                .child(attachment_label),
                        )
                    }),
            );
        if index == 0 && status.paused {
            row = row.child(self.resume(cx));
        }
        if actions {
            row = row.child(self.actions(id, pending, status.running, cx));
        } else if p.front > 0.5 {
            row = row.child(
                div()
                    .flex_none()
                    .max_w(px(100. * p.front))
                    .pr(px(4. * p.front))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .opacity(2. * p.front - 1.)
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(format!("{} 条排队中", status.count))
                    .child(
                        app_icon(if status.open {
                            "icons/hugeicons/caret-down.svg"
                        } else {
                            "icons/hugeicons/caret-up.svg"
                        })
                        .size(px(12.)),
                    ),
            );
        }
        card.child(row)
    }
    fn row_focus(
        row_id: SharedString,
        id: Uuid,
        index: usize,
        state: &Entity<TrayState>,
        w: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> FocusHandle {
        let navigation = state.downgrade();
        let focus = w
            .use_keyed_state(row_id, cx, |w, cx| {
                let handle = cx.focus_handle();
                cx.on_focus_in(&handle, w, move |_, _, cx| {
                    let _ = navigation.update(cx, |s, cx| {
                        s.focused_item = Some((id, index));
                        cx.notify();
                    });
                })
                .detach();
                cx.on_focus_out(&handle, w, |_, _, _, cx| cx.notify())
                    .detach();
                handle
            })
            .read(cx)
            .clone();
        if state.read(cx).focus_next == Some(id) {
            let next = focus.clone();
            let pending = state.downgrade();
            w.on_next_frame(move |w, cx| {
                let _ = pending.update(cx, |s, cx| {
                    if s.focus_next == Some(id) {
                        s.focus_next = None;
                        if s.focus.contains_focused(w, cx) {
                            next.focus(w, cx);
                        }
                    }
                });
            });
        }
        focus
    }

    fn resume(&self, cx: &gpui_kit::App) -> Div {
        let session = self.session;
        let muted = cx.theme().muted_foreground;
        let target = self.app.clone();
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(muted)
            .child("已暂停")
            .child(
                Button::new("resume-message-queue")
                    .focus_ring(false)
                    .ghost()
                    .compact()
                    .p_0()
                    .h(px(24.))
                    .accessibility_label("恢复消息队列")
                    .child(
                        div()
                            .underline()
                            .font_weight(FontWeight::MEDIUM)
                            .child("继续"),
                    )
                    .on_click(move |_, w, cx| {
                        let _ = target.update(cx, |app, cx| {
                            if app.controller.snapshot.active_session == Some(session) {
                                app.resume_queue(w, cx);
                            }
                        });
                    }),
            )
    }

    fn actions(&self, id: Uuid, pending: bool, running: Option<Turn>, cx: &gpui_kit::App) -> Div {
        let session = self.session;
        let muted = cx.theme().muted_foreground;
        let mut buttons = div().flex_none().flex().items_center().gap(px(2.));
        for action in [ItemAction::Now, ItemAction::Edit, ItemAction::Remove] {
            let (label, icon) = match action {
                ItemAction::Now => match running {
                    None => continue,
                    Some(turn) if turn.steering => ("立即跟进", "icons/hugeicons/return.svg"),
                    Some(_) => ("停止当前回复并发送", "icons/hugeicons/return.svg"),
                },
                ItemAction::Edit => ("编辑排队消息", "icons/hugeicons/pencil-edit.svg"),
                ItemAction::Remove => ("移除排队消息", "icons/hugeicons/close.svg"),
            };
            let target = self.app.clone();
            buttons = buttons.child(
                Button::new(SharedString::from(format!("queue-{id}-{label}")))
                    .focus_ring(false)
                    .ghost()
                    .compact()
                    .small()
                    .p_0()
                    .size(px(26.))
                    .rounded(crate::ui::tokens::RADIUS_MD)
                    .disabled(
                        pending
                            || matches!(action, ItemAction::Now)
                                && running.is_some_and(|r| r.stopping),
                    )
                    .accessibility_label(label)
                    .tooltip(label)
                    .child(app_icon(icon).size(px(14.)).text_color(muted))
                    .on_click(move |_, w, cx| {
                        let _ = target.update(cx, |app, cx| {
                            if app.controller.snapshot.active_session != Some(session)
                                || app.steer_pending(id)
                            {
                                return;
                            }
                            match action {
                                ItemAction::Now
                                    if app.controller.active_run().map(|(run, _)| run)
                                        == running.map(|r| r.id) =>
                                {
                                    app.send_queued_now(id, w, cx)
                                }
                                ItemAction::Now => {}
                                ItemAction::Edit => app.edit_queued(id, w, cx),
                                ItemAction::Remove => app.remove_queued(id, w, cx),
                            }
                        });
                    }),
            );
        }
        buttons
    }
}

#[derive(Clone, Copy)]
enum ItemAction {
    Now,
    Edit,
    Remove,
}

fn attachment_label(text: &str, attachments: usize) -> String {
    match (text.is_empty(), attachments) {
        (true, 0) => "消息".to_owned(),
        (false, 0) => String::new(),
        (true, n) => format!("{n} 个附件"),
        (false, n) => format!(" · {n} 个附件"),
    }
}

#[cfg(test)]
mod tests {
    use super::{attachment_label, navigate, summary};

    #[test]
    fn queue_previews_collapse_whitespace_without_losing_attachments() {
        assert_eq!(summary(" \n第一行\t \n第二行  "), "第一行 第二行");
        assert_eq!(summary("\t\n"), "");
        assert_eq!(attachment_label("", 2), "2 个附件");
        assert_eq!(attachment_label("任务", 1), " · 1 个附件");
        assert_eq!(attachment_label("任务", 0), "");
        let long = "问".repeat(180);
        assert_eq!(summary(&long), long);
        assert_eq!(summary(&(long.clone() + "题")), long + "…");
    }

    #[test]
    fn keys_follow_stack_order_from_the_current_scroll_position() {
        assert_eq!(navigate("up", None, 7, 14), Some(7));
        assert_eq!(navigate("up", Some(7), 5, 14), Some(8));
        assert_eq!(navigate("end", None, 5, 14), Some(13));
        assert_eq!(navigate("up", Some(13), 11, 14), Some(13));
        assert_eq!(navigate("down", Some(0), 0, 14), Some(0));
        assert_eq!(navigate("pageup", Some(2), 0, 14), Some(5));
        assert_eq!(navigate("pagedown", Some(2), 0, 14), Some(0));
        assert_eq!(navigate("home", Some(12), 11, 14), Some(0));
        assert_eq!(navigate("tab", Some(12), 11, 14), None);
        assert_eq!(navigate("up", None, 0, 0), None);
    }
}
