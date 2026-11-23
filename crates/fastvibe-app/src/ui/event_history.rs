//! A paginated activity inspector. Reading old events never moves the open
//! page when more events arrive. The latest page follows the live stream.
use super::*;
use fastvibe_app::presentation::{event_label, event_summary};
use fastvibe_core::{AgentEvent, repository::RecordedEvent};
use gpui_kit::component::FocusableExt;

const PAGE: usize = 24;

#[derive(Default)]
pub(super) struct EventHistory {
    session: Option<Uuid>,
    pages: Vec<i64>,
    records: Vec<RecordedEvent>,
    dirty: bool,
    older: bool,
    error: Option<String>,
    expanded: Option<i64>,
    show_record: bool,
}

impl EventHistory {
    pub(super) fn changed(&mut self) {
        if self.pages.is_empty() {
            self.dirty = true;
        }
    }
    fn reset_page(&mut self) {
        self.records.clear();
        self.older = false;
        self.expanded = None;
        self.show_record = false;
        self.dirty = true;
    }
    pub(super) fn load(&mut self, repo: &Repository, session: Uuid) {
        if self.session != Some(session) {
            *self = Self {
                session: Some(session),
                dirty: true,
                ..Default::default()
            };
        }
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let after = self.records.first().map_or(0, |r| r.sequence);
        let before = self.pages.last().copied().unwrap_or(i64::MAX);
        match repo.recorded_events(session, after, before, PAGE + 1) {
            Ok(mut new) => {
                self.error = None;
                new.append(&mut self.records);
                self.older |= new.len() > PAGE;
                new.truncate(PAGE);
                self.records = new;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }
}

impl App {
    pub(super) fn event_history_panel(&self, cx: &Context<Self>) -> Div {
        let history = &self.event_history;
        let mut panel = div().flex().flex_col().gap_1();
        if let Some(error) = &history.error {
            return panel
                .child(
                    div()
                        .text_size(crate::ui::tokens::TEXT_CAPTION)
                        .text_color(cx.theme().danger)
                        .child(error.clone()),
                )
                .child(
                    Button::new("retry-event-history")
                        .focus_ring(false)
                        .small()
                        .label("重试")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.event_history.dirty = true;
                            cx.notify();
                        })),
                );
        }
        if history.records.is_empty() {
            return panel.child(
                div()
                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                    .text_color(cx.theme().muted_foreground)
                    .child("此会话暂无运行事件"),
            );
        }
        for record in &history.records {
            let seq = record.sequence;
            let open = history.expanded == Some(seq);
            let title = event_label(&record.event);
            panel = panel.child(
                Button::new(("session-event", seq as u64))
                    .focus_ring(false)
                    .ghost()
                    .small()
                    .w_full()
                    .accessibility_label(title)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(
                                app_icon(if open {
                                    "icons/hugeicons/arrow-down.svg"
                                } else {
                                    "icons/hugeicons/arrow-right.svg"
                                })
                                .size(px(12.)),
                            )
                            .child(title),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.event_history.expanded = if open { None } else { Some(seq) };
                        this.event_history.show_record = false;
                        cx.notify();
                    })),
            );
            if open {
                if let AgentEvent::Normalized(event) = &record.event
                    && let fastvibe_core::harness::model::Change::Plan(plan) = &event.change
                    && !plan.entries.is_empty()
                {
                    panel = panel.child(header::plan::checklist(plan, None, cx));
                } else if let Some(summary) = event_summary(&record.event) {
                    panel = panel.child(
                        div()
                            .px(px(12.))
                            .py(px(4.))
                            .text_size(px(12.))
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    );
                }
                panel = panel.child(
                    Button::new(("event-source", seq as u64))
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .label(if history.show_record {
                            "收起原始记录"
                        } else {
                            "查看原始记录"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.event_history.show_record = !this.event_history.show_record;
                            cx.notify();
                        })),
                );
                if !history.show_record {
                    continue;
                }
                // Protocol envelopes can contain opaque signatures and inline media.
                // Only expand explicitly and keep even very large records scrollable.
                let payload = match &record.event {
                    AgentEvent::Protocol(w) => serde_json::to_string_pretty(&w.payload),
                    AgentEvent::Normalized(e) => serde_json::to_string_pretty(&e.change),
                    event => serde_json::to_string_pretty(event),
                }
                .unwrap_or_default();
                panel = panel.child(
                    div()
                        .max_h(px(240.))
                        .overflow_y_scrollbar()
                        .child(transcript::code(&format!("event-data-{seq}"), &payload, cx)),
                );
            }
        }
        let before = history.records.last().unwrap().sequence;
        panel.child(
            div()
                .flex()
                .justify_between()
                .child(
                    Button::new("newer-events")
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .label("较新事件")
                        .disabled(history.pages.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.event_history.pages.pop();
                            this.event_history.reset_page();
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("older-events")
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .label("较早事件")
                        .disabled(!history.older)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.event_history.pages.push(before);
                            this.event_history.reset_page();
                            cx.notify();
                        })),
                ),
        )
    }
}
