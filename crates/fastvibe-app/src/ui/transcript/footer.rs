use super::*;
use crate::ui::header::ForkFeedback;
use gpui_kit::base::motion::{Easing, Transition, transition};
use gpui_kit::component::FocusableExt;

struct MessageTime {
    label: String,
    next: Option<u64>,
}

fn relative_time(stamp: u64, now: u64) -> Option<MessageTime> {
    const MINUTE_MS: u64 = 60_000;
    let age = now.saturating_sub(stamp) / MINUTE_MS;
    let (label, unit) = match age {
        0 => ("刚刚".into(), 1),
        1..60 => (format!("{age} 分钟前"), 1),
        60..1440 => (format!("{} 小时前", age / 60), 60),
        1440..2880 => ("昨天".into(), 1440),
        2880..10080 => (format!("{} 天前", age / 1440), 1440),
        _ => {
            use chrono::Datelike;
            let date = chrono::DateTime::from_timestamp_millis(stamp.try_into().ok()?)?
                .with_timezone(&chrono::Local);
            return Some(MessageTime {
                label: format!("{}月{}日", date.month(), date.day()),
                next: None,
            });
        }
    };
    Some(MessageTime {
        label,
        next: stamp.checked_add((age / unit + 1) * unit * MINUTE_MS),
    })
}

struct FooterState {
    focus: FocusHandle,
    _focus_events: [Subscription; 2],
    wake_at: Option<u64>,
    _clock: Option<Task<()>>,
}

impl FooterState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let focus_in = cx.on_focus_in(&focus, window, |_, _, cx| cx.notify());
        let focus_out = cx.on_focus_out(&focus, window, |_, _, _, cx| cx.notify());
        Self {
            focus,
            _focus_events: [focus_in, focus_out],
            wake_at: None,
            _clock: None,
        }
    }

    fn watch_time(&mut self, at: Option<u64>, cx: &mut Context<Self>) {
        self.wake_at = at;
        self._clock = at.map(|at| {
            cx.spawn(async move |footer, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(at.saturating_sub(now_ms())))
                    .await;
                let _ = footer.update(cx, |state, cx| {
                    state.wake_at = None;
                    cx.notify();
                });
            })
        });
    }
}

pub(super) fn user_copy_text(blocks: &[ContentBlock]) -> String {
    if let Some(report) = fastvibe_app::presentation::TerminalReport::from_blocks(blocks) {
        return report.command;
    }
    blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text, .. } if !text.is_empty() => Some(text.as_str()),
            ContentBlock::File(Resource {
                source: ResourceSource::Url(url),
                ..
            }) => Some(url.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) enum CopySource {
    Prompt(String),
    Reply(Uuid),
}

impl CopySource {
    fn text(&self, app: &App) -> Option<String> {
        match self {
            Self::Prompt(text) => Some(text.clone()),
            Self::Reply(id) => {
                let run = app
                    .controller
                    .view
                    .as_ref()?
                    .runs
                    .iter()
                    .find(|r| r.run_id == *id)?;
                Some(fastvibe_app::presentation::reply_text(
                    &app.display_rows,
                    *id,
                    &run.view,
                ))
            }
        }
    }
}

pub(super) struct Footer {
    pub key: String,
    pub copy: CopySource,
    pub time: Option<u64>,
    pub steered: bool,
    pub shown: bool,
    pub fork: Option<ForkAction>,
}

#[derive(Clone, Copy)]
pub(super) struct ForkAction {
    pub session: Uuid,
    pub run: Uuid,
    pub location: ForkLocation,
    pub disabled: bool,
}

impl App {
    pub(super) fn message_footer(
        &self,
        footer: Footer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Footer {
            key,
            copy,
            time,
            steered,
            shown,
            fork,
        } = footer;
        let user = matches!(copy, CopySource::Prompt(_));
        let forking = fork.and_then(|action| self.controller.forking_run(action.session));
        let working = fork.is_some_and(|action| forking == Some(action.run));
        let state = window.use_keyed_state(
            SharedString::from(format!("{key}-footer-state")),
            cx,
            FooterState::new,
        );
        let focus = state.read(cx).focus.clone();
        let visible = shown || working || focus.contains_focused(window, cx);
        let time = time.and_then(|stamp| relative_time(stamp, now_ms()));
        let wake_at = time.as_ref().and_then(|t| t.next).filter(|_| visible);
        if state.read(cx).wake_at != wake_at {
            state.update(cx, |state, cx| state.watch_time(wake_at, cx));
        }
        let error = fork.and_then(|action| self.reply_fork_errors.get(&action.run).cloned());
        let copied =
            window.use_keyed_state(SharedString::from(format!("{key}-copied")), cx, |_, _| {
                Option::<std::time::Instant>::None
            });
        let done = copied
            .read(cx)
            .is_some_and(|when| when.elapsed() < std::time::Duration::from_millis(1600));
        let id = ElementId::from(SharedString::from(key.clone()));
        let opacity = transition(
            (id.clone(), "actions-visible"),
            f32::from(visible),
            Transition::new(Duration::from_millis(140)).easing(Easing::Ease),
            window,
            cx,
        );
        let check = transition(
            (id, "copy-confirmation"),
            f32::from(done),
            Transition::new(Duration::from_millis(200)).easing(Easing::Ease),
            window,
            cx,
        );
        let copy_action = Button::new(SharedString::from(format!("copy-{key}")))
            .focus_ring(false)
            .ghost()
            .small()
            .size(px(28.))
            .rounded(px(6.))
            .p_0()
            .flex_shrink_0()
            .accessibility_label(if done {
                "已复制"
            } else if user {
                "复制消息"
            } else {
                "复制回复"
            })
            .tooltip(if done { "已复制" } else { "复制" })
            .child(
                div()
                    .relative()
                    .size(px(16.))
                    .flex_shrink_0()
                    .when(check < 1., |icon| {
                        icon.child(
                            app_icon("icons/hugeicons/copy.svg")
                                .absolute()
                                .inset_0()
                                .size_full()
                                .opacity(1. - check)
                                .text_color(cx.theme().muted_foreground),
                        )
                    })
                    .when(check > 0., |icon| {
                        icon.child(
                            app_icon("icons/hugeicons/checkmark-circle.svg")
                                .absolute()
                                .inset_0()
                                .size_full()
                                .opacity(check)
                                .text_color(cx.theme().success),
                        )
                    }),
            )
            .on_click(cx.listener(move |app, _, window, cx| {
                // Resolve against the originating turn at click time. A stale row has nothing to copy.
                let Some(text) = copy.text(app).filter(|text| !text.is_empty()) else {
                    return;
                };
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                copied.update(cx, |stamp, _| *stamp = Some(std::time::Instant::now()));
                cx.notify();
                cx.spawn_in(window, async |weak, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1600))
                        .await;
                    let _ = weak.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }));
        let label = time.map(|t| t.label);
        div()
            .id(SharedString::from(format!("foot-{key}")))
            .track_focus(&focus)
            .role(accesskit::Role::Group)
            .aria_label(if user { "消息操作" } else { "回复操作" })
            .flex()
            .items_center()
            .min_w_0()
            .min_h(px(28.))
            .font_features(tabular_numbers())
            .text_size(px(12.))
            .text_color(cx.theme().muted_foreground)
            .opacity(opacity)
            .when(user, |bar| bar.justify_end().gap(px(6.)))
            .when(!user, |bar| bar.ml(px(-6.)).gap(px(2.)))
            .when(steered, |bar| {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(app_icon("icons/hugeicons/steer.svg").size(px(12.)))
                        .child("已插入当前对话"),
                )
            })
            .when(user, |bar| bar.children(label.clone()))
            .child(copy_action)
            .when_some(fork, |bar, fork| {
                let hint = if working {
                    "正在分叉"
                } else if forking.is_some() {
                    "此会话正在分叉"
                } else if fork.disabled {
                    "会话就绪后才能分叉"
                } else if fork.location == ForkLocation::NewWorktree {
                    "在新工作树中从此回复分叉"
                } else {
                    "从这里分叉"
                };
                bar.child(
                    Button::new(SharedString::from(format!("fork-{key}")))
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .size(px(28.))
                        .rounded(px(6.))
                        .p_0()
                        .flex_shrink_0()
                        .disabled(fork.disabled || forking.is_some())
                        .accessibility_label(hint)
                        .tooltip(hint)
                        .child(if working {
                            Spinner::new().with_size(px(14.)).into_any_element()
                        } else {
                            app_icon("icons/hugeicons/git-fork.svg")
                                .size(px(16.))
                                .text_color(cx.theme().muted_foreground)
                                .into_any_element()
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.fork_chat_through(
                                fork.session,
                                fork.run,
                                fork.location,
                                ForkFeedback::Reply,
                                window,
                                cx,
                            );
                        })),
                )
            })
            .when(!user, |bar| {
                bar.when_some(label, |bar, time| {
                    bar.child(
                        div()
                            .ml(px(6.))
                            .line_height(px(16.))
                            .flex_shrink_0()
                            .child(time),
                    )
                })
            })
            .when_some(error, |bar, error| {
                bar.child(
                    div()
                        .id(SharedString::from(format!("{key}-fork-result")))
                        .ml(px(8.))
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().danger)
                        .tooltip({
                            let error = error.clone();
                            move |_, cx| cx.new(|_| Tooltip::new(error.clone())).into()
                        })
                        .child(error),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{ContentBlock, Resource, ResourceSource, relative_time, user_copy_text};
    #[test]
    fn copy_keeps_prompt_text_and_link_refs_in_order() {
        let blocks = [
            ContentBlock::text("one"),
            ContentBlock::Image(Resource {
                source: ResourceSource::Id("private".into()),
                name: None,
                media_type: None,
                inline_text: None,
            }),
            ContentBlock::File(Resource {
                source: ResourceSource::Url("https://example.com".into()),
                name: None,
                media_type: None,
                inline_text: None,
            }),
            ContentBlock::text("two"),
        ];
        assert_eq!(user_copy_text(&blocks), "one\nhttps://example.com\ntwo");
    }
    #[test]
    fn relative_times_use_the_message_clock() {
        let stamp = 12_345;
        for (minutes, label, next) in [
            (0, "刚刚", 1),
            (1, "1 分钟前", 2),
            (59, "59 分钟前", 60),
            (60, "1 小时前", 120),
            (1439, "23 小时前", 1440),
            (1440, "昨天", 2880),
            (2880, "2 天前", 4320),
            (10079, "6 天前", 10080),
        ] {
            let time = relative_time(stamp, stamp + minutes * 60_000 + 59_999).unwrap();
            assert_eq!(time.label, label);
            assert_eq!(time.next, Some(stamp + next * 60_000));
        }
        let date = relative_time(stamp, stamp + 7 * 86_400_000).unwrap();
        assert!(date.label.ends_with('日'));
        assert_eq!(date.next, None);
    }
}
