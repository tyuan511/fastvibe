use super::turn_dots::TurnDots;
use super::*;
use fastvibe_app::presentation::ending::{Ending, ending};
use fastvibe_core::{harness::ending::TurnEndReason, repository::RunView};
use gpui_kit::component::FocusableExt;

pub(super) fn notice_card(
    key: &str,
    level: NoticeLevel,
    title: &str,
    detail: &str,
    action: Option<Button>,
    cx: &gpui_kit::App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let icon = match level {
        NoticeLevel::Info => "icons/hugeicons/information-circle.svg",
        NoticeLevel::Warning => "icons/hugeicons/alert.svg",
        NoticeLevel::Error => "icons/hugeicons/alert-circle.svg",
    };
    alert_frame(key, icon, level, cx).child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(links::notice_text(format!("{key}-title"), title, true)),
            )
            .when(!detail.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.4))
                        .text_color(theme.muted_foreground)
                        .child(links::notice_text(format!("{key}-detail"), detail, false)),
                )
            })
            .when_some(action, |d, action| {
                d.child(div().mt(px(6.)).flex().child(action))
            }),
    )
}

fn alert_frame(
    key: &str,
    icon: &'static str,
    level: NoticeLevel,
    cx: &gpui_kit::App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let color = match level {
        NoticeLevel::Info => theme.foreground,
        NoticeLevel::Warning => theme.warning,
        NoticeLevel::Error => theme.danger,
    };
    div()
        .id(SharedString::from(format!("{key}-card")))
        .role(accesskit::Role::Alert)
        .w_full()
        .min_w_0()
        .flex()
        .items_start()
        .text_size(px(13.))
        .line_height(px(20.))
        .gap(px(10.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(10.))
        .border(px(0.5))
        .text_color(theme.foreground)
        .when(level == NoticeLevel::Error, |d| {
            d.bg(palette::tint(color, 0.08))
                .border_color(palette::tint(color, 0.24))
        })
        .when(level != NoticeLevel::Error, |d| {
            d.bg(theme.popover)
                .border_color(theme.border)
                .shadow(palette::card_shadow(cx))
        })
        .child(
            app_icon(icon)
                .size(px(16.))
                .flex_shrink_0()
                .self_start()
                .mt(px(2.))
                .text_color(color),
        )
}

pub(super) fn writing_label(
    key: &str,
    writing: bool,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Div {
    use gpui_kit::base::motion::{Easing, Transition, transition};
    let id = ElementId::from(SharedString::from(key.to_owned()));
    let shown = f32::from(writing);
    let room = transition(
        (id.clone(), "writing-space"),
        shown,
        Transition::new(Duration::from_millis(300))
            .delay(Duration::from_millis(120))
            .easing(Easing::cubic_bezier(0.22, 1., 0.36, 1.).expect("valid CSS curve")),
        window,
        cx,
    );
    let opacity = transition(
        (id, "writing-label"),
        shown,
        Transition::new(Duration::from_millis(150)).easing(Easing::Ease),
        window,
        cx,
    );
    let slot = div().relative().h(px(30. * room)).flex_shrink_0();
    if opacity <= 0. {
        return slot;
    }
    let label = div()
        .absolute()
        .bottom_0()
        .left_0()
        .opacity(opacity)
        .h(px(20.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(crate::ui::tokens::TEXT_CAPTION)
        .text_color(cx.theme().muted_foreground)
        .child(TurnDots::Writing.render(cx))
        .child("正在回复");
    slot.child(label)
}

impl App {
    pub(super) fn retry_row(
        &self,
        key: &str,
        attempts: fastvibe_core::harness::RetryAttempts,
        detail: &str,
        running: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let label = if running {
            "正在重试"
        } else {
            "自动重试"
        };
        let muted = cx.theme().muted_foreground;
        let expandable = !detail.trim().is_empty();
        let open = expandable && self.expanded_details.contains(key);
        let head = div().id(SharedString::from(format!("{key}-head")));
        let head = if expandable {
            self.step_disclosure(head, key, "重试详情", open, None, cx)
        } else {
            head
        };
        let icon = if running {
            Spinner::new().xsmall().color(muted).into_any_element()
        } else {
            app_icon("icons/hugeicons/refresh.svg")
                .size(px(12.))
                .into_any_element()
        };
        div()
            .min_w_0()
            .w_full()
            .child(
                head.min_h(px(30.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .text_size(px(13.))
                    .text_color(muted)
                    .child(
                        div()
                            .size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon),
                    )
                    .child(label)
                    .when_some(attempts.attempt, |head, n| {
                        let count = attempts
                            .max_attempts
                            .map_or_else(|| n.to_string(), |max| format!("{n}/{max}"));
                        head.child(div().font_features(tabular_numbers()).child(count))
                    })
                    .when(expandable, |head| {
                        head.child(
                            app_icon(if open {
                                "icons/hugeicons/arrow-down.svg"
                            } else {
                                "icons/hugeicons/arrow-right.svg"
                            })
                            .size(px(12.)),
                        )
                    }),
            )
            .when(open, |row| {
                let detail = match serde_json::from_str::<serde_json::Value>(detail) {
                    Ok(value) if value.is_object() || value.is_array() => pretty(&value),
                    _ => detail.to_owned(),
                };
                row.child(
                    div()
                        .min_w_0()
                        .pl(px(26.))
                        .pb(px(6.))
                        .text_color(muted)
                        .child(tools::literal(&format!("{key}-detail"), detail.into(), cx)),
                )
            })
            .into_any_element()
    }

    fn latest_settled(&self, run: Uuid) -> bool {
        self.controller
            .view
            .as_ref()
            .and_then(|v| v.runs.last())
            .is_some_and(|r| r.run_id == run)
            && self
                .controller
                .active()
                .is_some_and(|s| !s.state.is_active() && !s.archived && s.routine_id.is_none())
    }

    pub(super) fn failure_notice(
        &self,
        run: &RunView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = run.run_id;
        if ending(run) == Some(Ending::Reported(TurnEndReason::OutOfCredit)) {
            return self.credit_notice(run, window, cx).into_any_element();
        }
        let title = "本轮对话失败";
        let error = run
            .view
            .error
            .as_deref()
            .filter(|s| s.trim() != title)
            .unwrap_or_default();
        let retry = self.latest_settled(id).then(|| {
            Button::new(SharedString::from(format!("retry-{id}")))
                .focus_ring(false)
                .xsmall()
                .child(app_icon("icons/hugeicons/refresh.svg").size(px(12.)))
                .label("重试")
                .accessibility_label("重新发送本轮消息")
                .on_click(cx.listener(move |this, _, w, cx| this.retry_failed_turn(id, w, cx)))
        });
        notice_card(
            &format!("error-{id}"),
            NoticeLevel::Error,
            title,
            error,
            retry,
            cx,
        )
        .into_any_element()
    }

    fn credit_notice(
        &self,
        run: &RunView,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = format!("credit-{}", run.run_id);
        let title = self.credit_model_name(run).map_or_else(
            || "模型服务商余额不足".into(),
            |name| format!("{name} 余额不足"),
        );
        let detail = run.view.error.as_deref().filter(|s| !s.trim().is_empty());
        let open = detail.is_some() && self.expanded_details.contains(&key);
        let theme = cx.theme();
        let title_row = div()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .when(detail.is_some(), |row| {
                row.child(
                    self.step_disclosure(
                        div().id(SharedString::from(format!("{key}-details"))),
                        &key,
                        "原始信息",
                        open,
                        None,
                        cx,
                    )
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child("详情")
                    .child(
                        app_icon(if open {
                            "icons/hugeicons/arrow-down.svg"
                        } else {
                            "icons/hugeicons/arrow-right.svg"
                        })
                        .size(px(12.)),
                    ),
                )
            });
        let mut body = div().flex_1().min_w_0().child(title_row);
        if let Some(detail) = detail.filter(|_| open) {
            body = body.child(
                div()
                    .relative()
                    .mt(px(6.))
                    .rounded(px(6.))
                    .bg(theme.secondary)
                    .py(px(8.))
                    .pl(px(10.))
                    .pr(px(36.))
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child(links::notice_text(format!("{key}-message"), detail, false))
                    .child(div().absolute().top(px(4.)).right(px(4.)).child(
                        markdown::copy_action(
                            &key,
                            "复制原始信息",
                            detail.to_owned().into(),
                            26.,
                            w,
                            cx,
                        ),
                    )),
            );
        }
        alert_frame(&key, "icons/hugeicons/wallet.svg", NoticeLevel::Warning, cx)
            .py(px(8.))
            .child(body)
    }

    pub(super) fn end_notice(&self, run: &RunView, kind: Ending, cx: &Context<Self>) -> AnyElement {
        let id = run.run_id;
        if kind == Ending::Interrupted {
            return alert_frame(
                &format!("interrupted-{id}"),
                "icons/hugeicons/alert-circle.svg",
                NoticeLevel::Error,
                cx,
            )
            .py(px(8.))
            .items_center()
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child("运行已中断"),
            )
            .when(self.latest_settled(id), |row| {
                row.child(
                    Button::new(SharedString::from(format!("resume-{id}")))
                        .focus_ring(false)
                        .xsmall()
                        .label("继续")
                        .accessibility_label("继续上次中断的任务")
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.resume_interrupted_turn(id, w, cx)
                        })),
                )
            })
            .into_any_element();
        }
        div()
            .min_w_0()
            .min_h(px(24.))
            .flex()
            .items_center()
            .gap(px(6.))
            .font_features(tabular_numbers())
            .text_size(px(12.))
            .text_color(cx.theme().muted_foreground)
            .when(kind != Ending::Done, |row| {
                row.child(
                    app_icon(if kind == Ending::Reported(TurnEndReason::Cancelled) {
                        "icons/hugeicons/stop-circle.svg"
                    } else {
                        "icons/hugeicons/information-circle.svg"
                    })
                    .size(px(14.))
                    .flex_shrink_0(),
                )
            })
            .child(div().min_w_0().truncate().child(kind.caption(run)))
            .into_any_element()
    }

    pub(super) fn live_status(
        &self,
        run: &RunView,
        index: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let runs = self.controller.running();
        let handle = runs.get(&run.run_id);
        let (indicator, phase) = if handle.is_some_and(|r| r.stopping) {
            (
                TurnDots::Working.render(cx).into_any_element(),
                "正在停止".into(),
            )
        } else if run.view.state == Some(RunState::Waiting) {
            let request = self
                .first_waiting()
                .filter(|(_, id, _)| *id == run.run_id)
                .map(|(_, _, request)| request);
            let color = palette::status_color(SessionStatus::WaitingForYou, cx);
            let halo = color.opacity(if cx.theme().is_dark() { 0.24 } else { 0.18 });
            let dot = palette::status_dot(SessionStatus::WaitingForYou, cx)
                .m(px(2.))
                .shadow(vec![
                    BoxShadow::new(px(0.), px(0.), halo).spread_radius(px(3.)),
                ]);
            (
                dot.into_any_element(),
                fastvibe_app::presentation::waiting_label(request).into(),
            )
        } else {
            let (dots, phase) = live_phase(&self.display_rows[..index], run);
            (dots.render(cx).into_any_element(), phase)
        };
        let elapsed = run
            .started_ms
            .or_else(|| handle.map(|r| r.started_ms))
            .map(|start| turn_duration(now_ms().saturating_sub(start) / 1000));
        let tokens = self
            .controller
            .view
            .as_ref()
            .and_then(|v| fastvibe_app::presentation::turn_token_count(v, run.run_id));
        div()
            .id(SharedString::from(format!("turn-status-{}", run.run_id)))
            .role(accesskit::Role::Status)
            .aria_label(phase.clone())
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(20.))
            .min_w_0()
            .whitespace_nowrap()
            .font_features(tabular_numbers())
            .text_size(crate::ui::tokens::TEXT_CAPTION)
            .text_color(cx.theme().muted_foreground)
            .child(indicator)
            .when_some(elapsed, |row, time| row.child(time).child("·"))
            .when_some(tokens, |row, count| {
                row.child(format!("{} token", compact_tokens(count)))
                    .child("·")
            })
            .child(div().min_w_0().truncate().child(phase))
    }
}

fn turn_duration(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} 秒"),
        60..3600 => format!("{} 分 {} 秒", seconds / 60, seconds % 60),
        _ => format!("{} 小时 {} 分", seconds / 3600, seconds / 60 % 60),
    }
}

fn compact_tokens(count: u64) -> String {
    if count < 10_000 {
        return count.to_string();
    }
    // Rounding the smaller unit can carry 9999.95 万 into 1 亿.
    let (unit, suffix): (u64, _) = match count {
        999_995_000_000.. => (1_000_000_000_000, "万亿"),
        99_999_500.. => (100_000_000, "亿"),
        _ => (10_000, "万"),
    };
    let tenths = ((u128::from(count) * 10 + u128::from(unit / 2)) / u128::from(unit)) as u64;
    let integer = tenths / 10;
    let whole = if integer < 10_000 {
        integer.to_string()
    } else {
        crate::ui::workspace::number(integer)
    };
    match tenths % 10 {
        0 => format!("{whole}{suffix}"),
        digit => format!("{whole}.{digit}{suffix}"),
    }
}

pub(super) fn live_phase(rows: &[DisplayRow], run: &RunView) -> (TurnDots, SharedString) {
    let state = &run.view;
    let mut entries = rows
        .iter()
        .rev()
        .take_while(|r| r.run_id() == run.run_id)
        .filter(|r| !matches!(r, DisplayRow::Notice { .. } | DisplayRow::LiveTurn { .. }));
    match entries.next() {
        Some(DisplayRow::Message { parts, .. })
            if parts
                .last()
                .and_then(|part| state.messages.get(part.message))
                .is_some_and(|m| {
                    m.value.role == MessageRole::Assistant
                        && !m.value.final_
                        && m.value.state.is_active()
                }) =>
        {
            (TurnDots::Writing, "正在回复".into())
        }
        Some(DisplayRow::StepGroup { items, .. }) => match items.last() {
            Some(StepItem::Thinking { message_index, .. })
                if state
                    .messages
                    .get(*message_index)
                    .is_some_and(|m| !m.value.final_) =>
            {
                (TurnDots::Thinking, "正在思考".into())
            }
            Some(StepItem::Tool { .. } | StepItem::ToolOutput { .. }) => {
                let prior = entries
                    .map_while(|r| match r {
                        DisplayRow::StepGroup { items, .. } => Some(items.iter().rev()),
                        _ => None,
                    })
                    .flatten();
                tool_phase(state, items.iter().rev().chain(prior))
            }
            _ => (TurnDots::Working, "处理中".into()),
        },
        Some(DisplayRow::Compaction { index, .. })
            if state
                .compactions
                .get(*index)
                .is_some_and(|c| c.value.state == TaskState::Running) =>
        {
            (TurnDots::Compacting, "正在压缩上下文".into())
        }
        _ => match state.state {
            Some(RunState::Starting) => (TurnDots::Working, "正在启动".into()),
            _ => (TurnDots::Working, "处理中".into()),
        },
    }
}

// Tools can finish out of order. Follow the newest call still in flight in
// this group, stopping at prose, thinking or another distinct step.
fn tool_phase<'a>(
    state: &ViewState,
    newest_first: impl Iterator<Item = &'a StepItem>,
) -> (TurnDots, SharedString) {
    let mut active = newest_first
        .take(64)
        .take_while(|s| matches!(s, StepItem::Tool { .. } | StepItem::ToolOutput { .. }))
        .filter_map(|s| match s {
            StepItem::Tool { index, .. } => state.tools.get(*index),
            _ => None,
        })
        .filter(|t| {
            matches!(
                t.value.display_status(),
                ToolStatus::Pending | ToolStatus::Running
            )
        })
        .map(|t| effective_tool_kind(&t.value));
    let Some(kind) = active.next() else {
        return (TurnDots::Working, "处理中".into());
    };
    let count = 1 + active.filter(|other| *other == kind).count();
    match kind {
        ToolKind::Command => (TurnDots::Working, format!("正在运行 {count} 条命令").into()),
        ToolKind::FileChange => (TurnDots::Editing, format!("正在编辑 {count} 个文件").into()),
        ToolKind::Read => (TurnDots::Reading, format!("正在读取 {count} 个文件").into()),
        ToolKind::ListFiles => (TurnDots::Reading, format!("正在查看 {count} 个目录").into()),
        ToolKind::Search => (TurnDots::Searching, "正在搜索".into()),
        ToolKind::Fetch => (
            TurnDots::Fetching,
            format!("正在获取 {count} 个网页").into(),
        ),
        ToolKind::Image => (TurnDots::Working, "正在处理图像".into()),
        _ => (TurnDots::Working, "正在使用工具".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::live_phase;
    use fastvibe_app::presentation::{DisplayRow, MessagePart, StepItem};
    use fastvibe_core::{
        HarnessId, Role,
        harness::{
            ContentKind, RunState, ToolStatus,
            model::{Change, NormalizedEvent, Scope, Scoped, ToolKind, ToolView, ViewState},
        },
        repository::RunView,
    };
    use uuid::Uuid;

    #[test]
    fn status_line_and_jump_show_the_same_streaming_reply_phase() {
        for harness in [HarnessId::ClaudeCode, HarnessId::Codex] {
            let run_id = Uuid::new_v4();
            let mut run = RunView {
                directory: None,
                requested_model: "default".into(),
                run_id,
                harness,
                started_ms: None,
                assistant_ms: None,
                finished_ms: None,
                view: ViewState::default(),
            };
            run.view.apply(&NormalizedEvent::root(Change::TextDelta {
                id: "reply".into(),
                role: Role::Assistant,
                kind: ContentKind::Text,
                text: "Hello".into(),
            }));
            let rows = [
                DisplayRow::Message {
                    run_id,
                    parts: vec![MessagePart {
                        message: 0,
                        block: 0,
                    }],
                },
                DisplayRow::LiveTurn { run_id },
            ];
            assert_eq!(live_phase(&rows[..1], &run).1.as_ref(), "正在回复");
            assert_eq!(live_phase(&rows, &run).1.as_ref(), "正在回复");
            run.view.messages[0].value.final_ = true;
            run.view.messages[0].value.state = RunState::Completed;
            assert_eq!(live_phase(&rows, &run).1.as_ref(), "处理中");
        }
    }

    #[test]
    fn parallel_calls_keep_the_latest_active_phase_until_the_group_finishes() {
        let run_id = Uuid::new_v4();
        let tools = [
            ToolKind::Fetch,
            ToolKind::Read,
            ToolKind::Fetch,
            ToolKind::Command,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, kind)| Scoped {
            scope: Scope::default(),
            value: ToolView {
                kind,
                status: ToolStatus::Running,
                ..ToolView::new(i.to_string())
            },
        })
        .collect();
        let mut run = RunView {
            directory: None,
            requested_model: "default".into(),
            run_id,
            harness: HarnessId::Codex,
            started_ms: None,
            assistant_ms: None,
            finished_ms: None,
            view: ViewState {
                tools,
                ..Default::default()
            },
        };
        let group = |range: std::ops::Range<usize>| DisplayRow::StepGroup {
            run_id,
            items: range
                .map(|index| StepItem::Tool { run_id, index })
                .collect(),
        };
        let mut rows = [
            group(0..2),
            DisplayRow::Notice { run_id, index: 0 },
            group(2..4),
        ];
        assert_eq!(live_phase(&rows, &run).1.as_ref(), "正在运行 1 条命令");
        run.view.tools[3].value.status = ToolStatus::Completed;
        assert_eq!(live_phase(&rows, &run).1.as_ref(), "正在获取 2 个网页");
        rows[1] = DisplayRow::Message {
            run_id,
            parts: vec![],
        };
        assert_eq!(live_phase(&rows, &run).1.as_ref(), "正在获取 1 个网页");
        run.view.tools[2].value.status = ToolStatus::Failed;
        assert_eq!(live_phase(&rows, &run).1.as_ref(), "处理中");
    }
    #[test]
    fn running_status_uses_localized_whole_seconds_and_compact_counts() {
        assert_eq!(super::turn_duration(59), "59 秒");
        assert_eq!(super::turn_duration(60), "1 分 0 秒");
        assert_eq!(super::turn_duration(3659), "1 小时 0 分");
        for (n, label) in [
            (9999, "9999"),
            (10000, "1万"),
            (41500, "4.2万"),
            (99_999_499, "9999.9万"),
            (99_999_500, "1亿"),
            (2_150_000_000_000, "2.2万亿"),
        ] {
            assert_eq!(super::compact_tokens(n), label);
        }
    }
}
