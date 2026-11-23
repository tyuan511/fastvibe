use super::*;
use crate::ui::terminal::{
    TerminalPane,
    reply::{Command, RunRef},
};
use gpui_kit::component::FocusableExt;

#[derive(Clone)]
pub(in crate::ui::transcript::markdown) struct Origin {
    pub session: Uuid,
    pub run: Uuid,
    pub owner: WeakEntity<App>,
}

#[derive(Clone)]
struct Action {
    origin: Origin,
    command: Command,
}

impl Action {
    fn start(&self, notify: bool, w: &mut Window, cx: &mut gpui_kit::App) {
        let _ = self.origin.owner.update(cx, |app, cx| {
            app.run_reply_command(
                self.origin.session,
                self.origin.run,
                &self.command,
                notify,
                w,
                cx,
            )
        });
    }
    fn stage(&self, w: &mut Window, cx: &mut gpui_kit::App) {
        let _ = self.origin.owner.update(cx, |app, cx| {
            if self.command.runnable() && app.can_run_reply(self.origin.session, self.origin.run) {
                app.new_terminal(Some(self.command.text.clone()), w, cx);
            }
        });
    }
    fn open(&self, id: Uuid, w: &mut Window, cx: &mut gpui_kit::App) {
        let _ = self.origin.owner.update(cx, |app, cx| {
            app.open_reply_terminal(self.origin.session, id, w, cx)
        });
    }
}

pub(super) fn bar(
    key: &str,
    fence: &Fence,
    command: &Command,
    origin: &Origin,
    size: TextSize,
    w: &mut Window,
    cx: &mut gpui_kit::App,
) -> AnyElement {
    let action = Action {
        origin: origin.clone(),
        command: command.clone(),
    };
    let owner = origin.owner.upgrade();
    let app = owner.as_ref().map(|o| o.read(cx));
    let can_run = fence.complete
        && command.runnable()
        && app.is_some_and(|a| a.can_run_reply(origin.session, origin.run));
    let current = app.and_then(|a| a.reply_terminal(origin.session, command));
    let mut actions = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(2.))
        .child(copy_action(
            key,
            "复制命令",
            command.text.clone(),
            26.,
            w,
            cx,
        ));
    if can_run && current.is_none() {
        let start = action.clone();
        let menu = action.clone();
        actions = actions.child(
            div()
                .flex()
                .items_center()
                .rounded(px(8.))
                .border(px(0.5))
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .shadow(palette::card_shadow(cx))
                .child(
                    Button::new(SharedString::from(format!("{key}-run")))
                        .focus_ring(false)
                        .ghost()
                        .xsmall()
                        .compact()
                        .h(px(26.))
                        .px(px(8.))
                        .accessibility_label("运行并将结果发送给助手")
                        .tooltip("运行并将结果发送给助手")
                        .child(
                            tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                                .child(
                                    app_icon("icons/hugeicons/play.svg")
                                        .size(tokens::ICON_XS)
                                        .text_color(cx.theme().success),
                                )
                                .child("运行"),
                        )
                        .on_click(move |_, w, cx| {
                            cx.stop_propagation();
                            start.start(true, w, cx);
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("{key}-options")))
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .compact()
                        .w(px(22.))
                        .h(px(26.))
                        .p_0()
                        .accessibility_label("命令运行选项")
                        .tooltip("命令运行选项")
                        .child(app_icon("icons/hugeicons/arrow-down.svg").size(px(12.)))
                        .dropdown_menu(move |m, _, _| {
                            let notify = menu.clone();
                            let run = menu.clone();
                            let stage = menu.clone();
                            m.min_w(px(256.))
                                .item(
                                    PopupMenuItem::new("运行并将结果发送给助手")
                                        .icon(app_icon("icons/hugeicons/play.svg"))
                                        .on_click(move |_, w, cx| notify.start(true, w, cx)),
                                )
                                .item(
                                    PopupMenuItem::new("仅运行")
                                        .icon(app_icon("icons/hugeicons/computer-terminal.svg"))
                                        .on_click(move |_, w, cx| run.start(false, w, cx)),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("放入终端编辑")
                                        .icon(app_icon("icons/hugeicons/keyboard.svg"))
                                        .on_click(move |_, w, cx| stage.stage(w, cx)),
                                )
                        }),
                ),
        );
    }
    let body = code_body(
        key,
        fence,
        &fence.full,
        Gutter::Command {
            transcript: command.transcript,
        },
        size,
        w,
        cx,
    );
    let mut frame = div()
        .min_w_0()
        .w_full()
        .overflow_hidden()
        .rounded(px(10.))
        .border(px(0.5))
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .shadow(palette::card_shadow(cx))
        .child(
            div()
                .min_w_0()
                .flex()
                .items_start()
                .gap(px(6.))
                .pr(px(7.))
                .py(px(7.))
                .child(div().flex_1().min_w_0().child(body))
                .child(actions),
        );
    if fence.complete
        && let Some((reference, pane)) = current
    {
        let id = reference.id;
        let area = w.use_keyed_state(
            SharedString::from(format!("{key}-status-{id}")),
            cx,
            |_, cx| RunArea::new(action.clone(), reference.clone(), pane.as_ref(), cx),
        );
        frame = frame.child(area);
    }
    frame.into_any_element()
}

struct RunArea {
    action: Action,
    reference: RunRef,
    pane: Option<WeakEntity<TerminalPane>>,
    tail_rows: usize,
    _observer: Option<Subscription>,
    _timer: Task<()>,
}

impl RunArea {
    fn new(
        action: Action,
        reference: RunRef,
        pane: Option<&Entity<TerminalPane>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let observer = pane.map(|p| cx.observe(p, |_, _, cx| cx.notify()));
        let timer = cx.spawn(async move |area, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let active = area.update(cx, |area, cx| {
                    cx.notify();
                    area.pane
                        .as_ref()
                        .and_then(|p| p.upgrade())
                        .is_some_and(|p| !p.read(cx).reply_ended())
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        });
        Self {
            action,
            reference,
            pane: pane.map(Entity::downgrade),
            tail_rows: 0,
            _observer: observer,
            _timer: timer,
        }
    }
}

impl Render for RunArea {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let origin = &self.action.origin;
        let app = origin.owner.upgrade();
        let selected = app
            .as_ref()
            .filter(|a| a.read(cx).controller.snapshot.active_session == Some(origin.session));
        // A closed pane can still have GPUI references for one paint.
        let pane = selected
            .and_then(|a| {
                a.read(cx)
                    .reply_terminal(origin.session, &self.action.command)
            })
            .filter(|(r, _)| r.id == self.reference.id)
            .and_then(|(_, p)| p);
        let state = pane.as_ref().and_then(|p| p.read(cx).reply_status());
        let tail_rows = state.as_ref().map_or(0, |s| s.tail.lines().count());
        if tail_rows != self.tail_rows {
            self.tail_rows = tail_rows;
            let origin = origin.clone();
            cx.defer(move |cx| {
                let _ = origin
                    .owner
                    .update(cx, |app, cx| app.remeasure_transcript_run(origin.run, cx));
            });
        }
        let running = state.as_ref().is_some_and(|s| !s.ended);
        let password = state.as_ref().is_some_and(|s| s.password);
        let compact = selected.is_some_and(|app| {
            let app = app.read(cx);
            app.navigator.transcript_bounds().is_some_and(|b| {
                ChatColumn::conversation(app.controller.text_size()).content_width(b.size.width)
                    < px(480.)
            })
        });
        let muted = cx.theme().muted_foreground;
        let color = if password {
            cx.theme().warning
        } else if state.as_ref().is_some_and(|s| s.failed) {
            cx.theme().danger
        } else {
            muted
        };
        let mut head = div()
            .h(px(34.))
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(14.))
            .pr(px(7.))
            .text_size(px(12.))
            .text_color(muted)
            .map(|head| {
                if running && !password {
                    head.child(
                        div()
                            .flex_shrink_0()
                            .size(px(7.))
                            .mx(px(2.))
                            .rounded_full()
                            .bg(cx.theme().success),
                    )
                } else {
                    let icon = if password {
                        "icons/hugeicons/lock-password.svg"
                    } else {
                        "icons/hugeicons/computer-terminal.svg"
                    };
                    head.child(app_icon(icon).size(crate::ui::tokens::ICON_SM).text_color(
                        if state.as_ref().is_some_and(|s| s.ended && !s.failed) {
                            cx.theme().success
                        } else {
                            color
                        },
                    ))
                }
            })
            .child(
                div().text_color(color).child(
                    state
                        .as_ref()
                        .map_or("终端已关闭", |s| s.label.as_str())
                        .to_owned(),
                ),
            )
            .when_some(state.as_ref().filter(|s| !s.password), |d, s| {
                d.child(format!(
                    "{}:{:02}",
                    s.elapsed.as_secs() / 60,
                    s.elapsed.as_secs() % 60
                ))
            })
            .when(running, |d| {
                d.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(format!("· 终端 {}", self.reference.number)),
                )
            })
            .child(div().flex_1());
        if pane.is_some() {
            let open = self.action.clone();
            let id = self.reference.id;
            let label = if password {
                "输入密码"
            } else {
                "打开终端"
            };
            head = head.child(
                run_action(
                    "open-command-terminal",
                    label,
                    if password {
                        "icons/hugeicons/keyboard.svg"
                    } else {
                        "icons/hugeicons/link-square.svg"
                    },
                    compact,
                )
                .when(password, |b| b.text_color(cx.theme().warning))
                .on_click(move |_, w, cx| open.open(id, w, cx)),
            );
        }
        if running && let Some(pane) = pane {
            head = head.child(
                run_action(
                    "stop-reply-command",
                    "停止",
                    "icons/hugeicons/stop-circle.svg",
                    compact,
                )
                .bg(cx.theme().danger.opacity(0.09))
                .text_color(cx.theme().danger)
                .on_click(move |_, _, cx| pane.update(cx, |p, cx| p.interrupt_reply(cx))),
            );
        } else if selected.is_some_and(|app| app.read(cx).can_run_reply(origin.session, origin.run))
        {
            let again = self.action.clone();
            let notify = self.reference.notify;
            head = head.child(
                run_action(
                    "repeat-reply-command",
                    "再次运行",
                    "icons/hugeicons/repeat.svg",
                    compact,
                )
                .on_click(move |_, w, cx| again.start(notify, w, cx)),
            );
        }
        let mut area = div()
            .w_full()
            .min_w_0()
            .border_t(px(0.5))
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(head);
        if let Some(status) = state
            && running
            && !status.tail.is_empty()
        {
            area = area.child(
                div()
                    .px(px(14.))
                    .pb(px(8.))
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                    .line_height(px(19.))
                    .text_color(color)
                    .children(
                        status
                            .tail
                            .lines()
                            .map(|line| div().min_w_0().truncate().child(line.to_owned())),
                    ),
            );
        }
        area
    }
}

fn run_action(id: &'static str, label: &'static str, icon: &'static str, compact: bool) -> Button {
    Button::new(id)
        .focus_ring(false)
        .ghost()
        .xsmall()
        .compact()
        .h(tokens::CONTROL_XS)
        .rounded(tokens::RADIUS_MD)
        .accessibility_label(label)
        .tooltip(label)
        .when(compact, |b| {
            b.w(px(26.))
                .p_0()
                .child(app_icon(icon).size(tokens::ICON_SM))
        })
        .when(!compact, |b| {
            b.px(px(8.)).child(
                tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                    .child(app_icon(icon).size(tokens::ICON_SM))
                    .child(label),
            )
        })
}
