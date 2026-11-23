use super::*;
use gpui_kit::component::FocusableExt;

impl App {
    pub(super) fn compaction_marker(
        &self,
        key: &str,
        event: &CompactionView,
        turn: Option<RunState>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let running = event.state == TaskState::Running && !turn.is_some_and(RunState::is_terminal);
        let label = match event.state {
            TaskState::Running if running => "正在压缩上下文",
            TaskState::Running if turn == Some(RunState::Completed) => "上下文压缩",
            TaskState::Running | TaskState::Interrupted | TaskState::Stopped => "上下文压缩已中断",
            TaskState::Failed => "上下文压缩失败",
            TaskState::Completed => "上下文已压缩",
            _ => "上下文压缩",
        };
        let expandable = !running
            && (event.summary.is_some()
                || event.error.is_some()
                || event.before_tokens.is_some()
                || event.after_tokens.is_some()
                || event.trigger.is_some()
                || event.duration_ms.is_some());
        let open = expandable && self.expanded_details.contains(key);
        let muted = cx.theme().muted_foreground;
        let words = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(muted)
            .child(if running {
                Spinner::new()
                    .xsmall()
                    .color(cx.theme().info)
                    .into_any_element()
            } else {
                app_icon("icons/hugeicons/layers.svg")
                    .size(px(14.))
                    .into_any_element()
            })
            .child(label)
            .when(expandable, |row| {
                row.child(
                    app_icon(if open {
                        "icons/hugeicons/arrow-down.svg"
                    } else {
                        "icons/hugeicons/arrow-right.svg"
                    })
                    .size(px(12.)),
                )
            });
        let marker = if expandable {
            let key = key.to_owned();
            Button::new(SharedString::from(format!("{key}-toggle")))
                .focus_ring(false)
                .ghost()
                .compact()
                .rounded_full()
                .h(px(28.))
                .px(px(10.))
                .accessibility_label(if open {
                    "收起压缩详情"
                } else {
                    "展开压缩详情"
                })
                .child(words)
                .on_click(cx.listener(move |app, _, _, cx| {
                    if !app.expanded_details.remove(&key) {
                        app.expanded_details.insert(key.clone());
                    }
                    app.scroller.update(cx, |s, cx| s.remeasure(cx));
                    cx.notify();
                }))
                .into_any_element()
        } else {
            div()
                .px(px(10.))
                .h(px(28.))
                .flex()
                .items_center()
                .child(words)
                .into_any_element()
        };
        let line = || div().flex_1().h(px(0.5)).bg(cx.theme().border);
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(line())
                    .child(marker)
                    .child(line()),
            )
            .when(open, |row| {
                let mut detail = div()
                    .mt(px(6.))
                    .mx(px(1.))
                    .mb(px(1.))
                    .rounded(px(12.))
                    .py(px(10.))
                    .px(px(14.))
                    .bg(cx.theme().popover)
                    .shadow(palette::card_shadow(cx))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(muted)
                            .child("压缩详情"),
                    );
                if let Some(summary) = &event.summary {
                    detail = detail.child(self.md(format!("{key}-summary"), summary.clone(), cx));
                }
                if let Some(error) = &event.error {
                    detail = detail.child(note(error.clone(), cx));
                }
                let mut meta = Vec::new();
                if let Some(trigger) = &event.trigger {
                    meta.push(
                        match trigger.as_str() {
                            "auto" => "自动压缩",
                            "manual" => "手动压缩",
                            _ => trigger,
                        }
                        .to_owned(),
                    );
                }
                if let Some(n) = event.before_tokens {
                    meta.push(format!("压缩前 {n} tokens"));
                }
                if let Some(n) = event.after_tokens {
                    meta.push(format!("压缩后 {n} tokens"));
                }
                if let Some(ms) = event.duration_ms {
                    meta.push(format!("用时 {}", palette::elapsed_label(0, ms)));
                }
                row.child(detail.when(!meta.is_empty(), |d| d.child(note(meta.join(" · "), cx))))
            })
            .into_any_element()
    }
}
