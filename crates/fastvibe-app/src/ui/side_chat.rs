//! An independent question editor and answer rail, scoped to the selected conversation.
use super::*;
use fastvibe_core::{
    harness::{AgentEvent, RunState},
    repository::side_chat::{SideContext, SideDraft, SideEntry, SideHistory},
};
use gpui_kit::component::FocusableExt;

pub(super) struct SideChat {
    session: Uuid,
    editor: Entity<TextareaState>,
    _subscription: Subscription,
    quote: String,
    saved: SideDraft,
    history: SideHistory,
    scroll: ScrollHandle,
}

fn rail_geometry(width: Pixels) -> (Pixels, bool) {
    let docked = (width * 0.3).clamp(px(280.), px(380.));
    if width - docked >= px(480.) {
        (docked, false)
    } else {
        (px(340.).min(width * 0.86), true)
    }
}

fn btw(text: &str) -> Option<&str> {
    let rest = text.trim().strip_prefix("/btw")?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
}

fn tool(id: impl Into<ElementId>, icon: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .focus_ring(false)
        .ghost()
        .compact()
        .small()
        .size(tokens::CONTROL_SM)
        .p_0()
        .rounded(tokens::RADIUS_MD)
        .child(app_icon(icon).size(tokens::ICON_SM))
        .tooltip(label)
        .accessibility_label(label)
}

fn action(id: String, icon: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .focus_ring(false)
        .ghost()
        .compact()
        .xsmall()
        .h(tokens::CONTROL_XS)
        .px(px(6.))
        .accessibility_label(label)
        .child(
            tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                .child(app_icon(icon).size(tokens::ICON_SM))
                .child(label),
        )
}

impl App {
    pub(super) fn toggle_side(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .side_chat
            .as_ref()
            .is_some_and(|s| s.editor.read(cx).focus_handle(cx).is_focused(w))
        {
            self.close_side(w, cx)
        } else {
            self.open_side(None, w, cx);
        }
    }

    pub(super) fn close_side(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.side_chat = None;
        self.draft.update(cx, |d, cx| d.focus(w, cx));
        cx.notify();
    }

    pub(super) fn open_side(
        &mut self,
        quote: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self.ensure_composer_session(w, cx) else {
            return false;
        };
        if !self.controller.can_ask_side() {
            self.report("当前会话无法开启侧聊", w, cx);
            return false;
        }
        if self.side_chat.as_ref().is_none_or(|p| p.session != session) {
            let result = self.controller.repo.side_draft(session).and_then(|draft| {
                self.controller
                    .repo
                    .side_history(session)
                    .map(|history| (draft, history))
            });
            let (draft, history) = match result {
                Ok(data) => data,
                Err(e) => {
                    self.report(e, w, cx);
                    return false;
                }
            };
            let editor = cx.new(|cx| {
                let mut editor = TextareaState::new(w, cx)
                    .placeholder("在侧聊中提问…")
                    .auto_grow(1, 6);
                editor.set_value(draft.text.clone(), w, cx);
                editor
            });
            let subscription = cx.subscribe_in(&editor, w, |app, input, e: &InputEvent, w, cx| {
                if app.side_chat.as_ref().is_none_or(|p| p.editor != *input) {
                    return;
                }
                if matches!(e, InputEvent::Change) {
                    app.save_side_editor(w, cx);
                    cx.notify();
                }
            });
            let scroll = ScrollHandle::new();
            scroll.scroll_to_bottom();
            self.side_chat = Some(SideChat {
                session,
                history,
                quote: draft.quote.clone(),
                saved: draft,
                editor,
                _subscription: subscription,
                scroll,
            });
        }
        self.inspector_open = false;
        if let Some(panel) = self.side_chat.as_mut() {
            if let Some(quote) = quote {
                panel.quote = quote;
            }
            panel.editor.update(cx, |d, cx| d.focus(w, cx));
        }
        self.save_side_editor(w, cx);
        cx.notify();
        true
    }

    fn save_side_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.side_chat else {
            return;
        };
        let draft = SideDraft {
            text: panel.editor.read(cx).value().to_string(),
            quote: panel.quote.clone(),
        };
        if draft == panel.saved {
            return;
        }
        let session = panel.session;
        match self.controller.repo.save_side_draft(session, &draft) {
            Ok(()) => panel.saved = draft,
            Err(e) => {
                self.report(e, w, cx);
                return;
            }
        }
        if let Some(host) = self.panes.host() {
            w.defer(cx, move |w, cx| {
                let _ = host.update(cx, |app, cx| app.sync_side_drafts(session, w, cx));
            });
        } else {
            self.sync_side_drafts(session, w, cx);
        }
    }

    fn sync_side_drafts(&mut self, session: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let draft = match self.controller.repo.side_draft(session) {
            Ok(draft) => draft,
            Err(e) => {
                self.report(e, w, cx);
                return;
            }
        };
        let update = |app: &mut App, w: &mut Window, cx: &mut Context<App>| {
            if let Some(p) = app
                .side_chat
                .as_mut()
                .filter(|p| p.session == session && p.saved != draft)
                && p.editor.read(cx).value().as_ref() == p.saved.text
                && p.quote == p.saved.quote
            {
                if p.saved.text != draft.text {
                    p.editor
                        .update(cx, |d, cx| d.set_value(draft.text.clone(), w, cx));
                }
                p.quote = draft.quote.clone();
                p.saved = draft.clone();
                cx.notify();
            }
        };
        update(self, w, cx);
        for peer in self.panes.peers() {
            peer.update(cx, |app, cx| update(app, w, cx));
        }
    }

    pub(super) fn submit_btw(
        &mut self,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(question) = btw(text) else {
            return false;
        };
        if self.has_draft_attachments() || self.imports_pending() {
            self.report("请先移除附件，再使用 /btw 发送侧聊问题", w, cx);
            return true;
        }
        if !self.open_side(None, w, cx) {
            return true;
        }
        if (question.is_empty() || self.ask_side(question, "", w, cx))
            && let Some(id) = self.controller.snapshot.active_session
        {
            match self.controller.save_draft(id, String::new()) {
                Ok(()) => self.draft.update(cx, |d, cx| d.set_value("", w, cx)),
                Err(e) => self.report(e, w, cx),
            }
        }
        true
    }

    pub(super) fn submit_side_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &self.side_chat else {
            return;
        };
        let question = panel.editor.read(cx).value().to_string();
        let quote = panel.quote.clone();
        if question.trim().is_empty() {
            return;
        }
        if self.ask_side(&question, &quote, w, cx)
            && let Some(panel) = self.side_chat.as_mut()
        {
            panel.quote.clear();
            panel.editor.update(cx, |d, cx| d.set_value("", w, cx));
            self.save_side_editor(w, cx);
        }
    }

    fn ask_side(
        &mut self,
        question: &str,
        quote: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self.controller.snapshot.active_session else {
            return false;
        };
        match self.controller.ask_side(session, question, quote) {
            Ok((id, rx)) => {
                self.reload_side(session, w, cx);
                self.watch_side(session, id, rx, w, cx);
                true
            }
            Err(e) => {
                self.reload_side(session, w, cx);
                self.report(e, w, cx);
                false
            }
        }
    }

    fn watch_side(
        &mut self,
        session: Uuid,
        id: Uuid,
        rx: async_channel::Receiver<AgentEvent>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = self.panes.host() {
            w.defer(cx, move |w, cx| {
                let _ = host.update(cx, |app, cx| app.watch_side(session, id, rx, w, cx));
            });
            return;
        }
        cx.spawn_in(w, async move |weak, cx| {
            loop {
                let first = rx.recv().await.unwrap_or_else(|_| AgentEvent::Finished {
                    state: RunState::Interrupted,
                    error: Some("侧聊连接已关闭".into()),
                });
                if !matches!(first, AgentEvent::Finished { .. }) {
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                }
                let mut events = Vec::new();
                let mut snapshot = None;
                let mut terminal = None;
                for e in std::iter::once(first)
                    .chain(std::iter::from_fn(|| rx.try_recv().ok()).take(255))
                {
                    match e {
                        AgentEvent::MessageUpsert { .. } => snapshot = Some(e),
                        AgentEvent::Finished { .. } => terminal = Some(e),
                        AgentEvent::Notice { .. } | AgentEvent::Usage { .. } => events.push(e),
                        _ => {}
                    }
                }
                let done = terminal.is_some();
                events.extend(snapshot.into_iter().chain(terminal));
                if !events.is_empty()
                    && weak
                        .update_in(cx, |app, w, cx| {
                            if let Err(e) = app.controller.receive_side(id, &events) {
                                let _ = app.controller.stop_side(id);
                                app.report(e, w, cx);
                            }
                            if done {
                                app.settle_archive(id, w, cx);
                            }
                            app.refresh_side_views(session, w, cx);
                        })
                        .is_err()
                {
                    break;
                }
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    fn reload_side(&mut self, session: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.side_chat.as_mut().filter(|p| p.session == session) {
            match self.controller.repo.side_history(session) {
                Ok(history) => {
                    let follow = history.entries.last().map(|e| e.id)
                        != p.history.entries.last().map(|e| e.id)
                        || p.scroll.max_offset().y + p.scroll.offset().y <= px(32.);
                    p.history = history;
                    if follow {
                        p.scroll.scroll_to_bottom();
                    }
                    cx.notify();
                }
                Err(e) => self.report(e, w, cx),
            }
        }
    }
    fn refresh_side_views(&mut self, session: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        self.reload_side(session, w, cx);
        if let Some(host) = self.panes.host() {
            w.defer(cx, move |w, cx| {
                let _ = host.update(cx, |app, cx| app.refresh_side_views(session, w, cx));
            });
        } else {
            for peer in self.panes.peers() {
                peer.update(cx, |app, cx| app.reload_side(session, w, cx));
            }
        }
    }
    fn clear_side(&mut self, undo: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &self.side_chat else { return };
        let session = panel.session;
        let result = if undo {
            self.controller.repo.undo_clear_side_history(session)
        } else {
            self.controller.clear_side(session)
        };
        if let Err(e) = result {
            self.report(e, w, cx);
        }
        self.refresh_side_views(session, w, cx);
    }

    pub(super) fn side_layout(&self, width: Pixels) -> Option<(Pixels, bool)> {
        self.side_chat
            .as_ref()
            .filter(|p| {
                !self.inspector_open && Some(p.session) == self.controller.snapshot.active_session
            })
            .map(|_| rail_geometry(width))
    }

    pub(super) fn side_rail(&self, width: Pixels, overlay: bool, cx: &Context<Self>) -> Div {
        let panel = self.side_chat.as_ref().expect("open side chat");
        let active = panel.history.entries.iter().any(|e| e.state.is_active());
        let muted = cx.theme().muted_foreground;
        let tools_note = if self.picker_harness() == HarnessId::Codex {
            "只读访问"
        } else {
            "仅使用对话内容"
        };
        let header = div()
            .h(px(44.))
            .px(px(8.))
            .pl(px(16.))
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.))
            .child(app_icon("icons/hugeicons/message-square-plus.svg").size(px(16.)))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("侧聊"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(tools_note),
            )
            .when(!panel.history.entries.is_empty(), |row| {
                row.child(
                    tool("side-clear", "icons/hugeicons/archive.svg", "清空侧聊")
                        .on_click(cx.listener(|a, _, w, cx| a.clear_side(false, w, cx))),
                )
            })
            .when(panel.history.can_undo, |row| {
                row.child(
                    Button::new("side-undo")
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .label("撤销清空")
                        .on_click(cx.listener(|a, _, w, cx| a.clear_side(true, w, cx))),
                )
            })
            .child(
                tool("side-close", "icons/hugeicons/close.svg", "关闭侧聊")
                    .on_click(cx.listener(|a, _, w, cx| a.close_side(w, cx))),
            );
        let mut history = div()
            .id("side-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&panel.scroll)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px(px(16.))
                    .pt(px(4.))
                    .pb(px(16.))
                    .gap(px(20.))
                    .children(
                        panel
                            .history
                            .entries
                            .iter()
                            .map(|e| self.side_entry(e, active, overlay, cx)),
                    ),
            );
        if panel.history.entries.is_empty() {
            let intro = div()
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(muted);
            history = history.child(
                div()
                    .px(px(16.))
                    .pt(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("想顺便问点什么？"),
                    )
                    .child(
                        intro.child("可以就当前对话提问，或选中一段回复来追问。主任务会继续运行。"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child("侧聊单独保存，使用当前模型的额度。"),
                    ),
            );
        }
        let can_send = !active && !panel.editor.read(cx).value().trim().is_empty();
        let composer = div()
            .mx(px(12.))
            .mb(px(6.))
            .p(px(8.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .rounded(px(14.))
            .when(!panel.quote.is_empty(), |v| {
                v.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(panel.quote.clone()),
                        )
                        .child(
                            tool("side-unquote", "icons/hugeicons/close.svg", "移除引用").on_click(
                                cx.listener(|a, _, w, cx| {
                                    if let Some(p) = a.side_chat.as_mut() {
                                        p.quote.clear();
                                    }
                                    a.save_side_editor(w, cx);
                                    cx.notify();
                                }),
                            ),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(6.))
                    .child(
                        self.prompt_editor(&panel.editor, super::prompt_keys::Prompt::Side, cx)
                            .flex_1()
                            .min_w_0()
                            .child(
                                Textarea::new(&panel.editor)
                                    .appearance(false)
                                    .bordered(false)
                                    .aria_label("侧聊问题")
                                    .text_size(px(13.))
                                    .line_height(px(20.))
                                    .px(px(4.))
                                    .py(px(4.)),
                            ),
                    )
                    .child(
                        composer::send_button("side-send", "发送侧聊问题", can_send, cx)
                            .on_click(cx.listener(|a, _, w, cx| a.submit_side_editor(w, cx))),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .h_full()
            .w(width)
            .flex_shrink_0()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().background)
            .border_l_1()
            .border_color(cx.theme().border)
            .when(overlay, |v| {
                v.absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .shadow(palette::card_shadow(cx))
            })
            .occlude()
            .capture_key_down(cx.listener(move |app, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape"
                    && let Some(p) = app.side_chat.as_mut()
                    && p.editor
                        .update(cx, |d, cx| d.marked_text_range(w, cx).is_none())
                {
                    if overlay {
                        app.close_side(w, cx);
                    } else {
                        app.draft.update(cx, |d, cx| d.focus(w, cx));
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .child(header)
            .child(history)
            .child(composer)
            .child(
                div()
                    .px(px(16.))
                    .pb(px(10.))
                    .text_size(px(11.))
                    .text_color(muted)
                    .child(format!(
                        "{} 发送　{}J 切换侧聊",
                        self.controller.send_key().send_shortcut(),
                        if cfg!(target_os = "macos") {
                            "⌘"
                        } else {
                            "Ctrl+"
                        }
                    )),
            )
    }

    fn side_entry(&self, e: &SideEntry, active: bool, overlay: bool, cx: &Context<Self>) -> Div {
        let id = e.id;
        let mut entry = div().flex().flex_col().gap(px(8.)).min_w_0().child(
            div()
                .ml_auto()
                .max_w(relative(0.88))
                .bg(cx.theme().secondary)
                .rounded(px(12.))
                .px(px(12.))
                .py(px(7.))
                .text_size(px(13.))
                .line_height(px(19.))
                .when(!e.quote.is_empty(), |v| {
                    v.child(
                        div()
                            .border_l_2()
                            .border_color(cx.theme().border)
                            .pl(px(6.))
                            .mb(px(4.))
                            .text_color(cx.theme().muted_foreground)
                            .child(e.quote.clone()),
                    )
                })
                .child(e.question.clone()),
        );
        let context = match e.context {
            SideContext::Native => "可见提问时的对话",
            SideContext::Excerpt => "已带入最近的主对话内容",
            SideContext::Empty => "从当前问题开始",
        };
        entry = entry.child(
            div()
                .text_size(px(12.))
                .text_color(cx.theme().muted_foreground)
                .child(context),
        );
        if !e.steps.is_empty() {
            entry = entry.child(
                div()
                    .text_size(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(e.steps.join(" · ")),
            );
        }
        if !e.answer.is_empty() {
            entry = entry.child(self.message_markdown(
                format!("side-answer-{id}").into(),
                &e.answer,
                e.state.is_active(),
                transcript::Prose::Side,
                cx,
            ));
        }
        let status = match e.state {
            RunState::Running | RunState::Starting | RunState::Waiting if e.answer.is_empty() => {
                Some("正在回答…")
            }
            RunState::Stopped => Some("已停止"),
            RunState::Interrupted => Some("回答已中断"),
            RunState::Failed => Some(e.error.as_deref().unwrap_or("回答失败")),
            _ => None,
        };
        let mut actions = div().flex().items_center().gap(px(3.));
        if e.state.is_active() {
            actions = actions.child(
                action(
                    format!("side-stop-{id}"),
                    "icons/hugeicons/square.svg",
                    "停止",
                )
                .on_click(cx.listener(move |a, _, w, cx| {
                    if let Err(e) = a.controller.stop_side(id) {
                        a.report(e, w, cx);
                    }
                    if let Some(s) = a.controller.snapshot.active_session {
                        a.refresh_side_views(s, w, cx);
                    }
                })),
            );
        } else if e.state != RunState::Completed && !active {
            let (q, quote) = (e.question.clone(), e.quote.clone());
            actions = actions.child(
                action(
                    format!("side-retry-{id}"),
                    "icons/hugeicons/refresh.svg",
                    "重试",
                )
                .on_click(cx.listener(move |a, _, w, cx| {
                    a.ask_side(&q, &quote, w, cx);
                })),
            );
        }
        if e.state == RunState::Completed && !e.answer.is_empty() {
            let text = e.answer.clone();
            let session = self.controller.snapshot.active_session;
            actions = actions
                .child(
                    action(
                        format!("side-quote-{id}"),
                        "icons/hugeicons/message-square-plus.svg",
                        "引用到输入框",
                    )
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if app.controller.snapshot.active_session != session {
                            return;
                        }
                        let Some(entry) = app
                            .side_chat
                            .as_ref()
                            .and_then(|p| p.history.entries.iter().find(|e| e.id == id))
                        else {
                            return;
                        };
                        let quote = entry
                            .answer
                            .lines()
                            .map(|s| format!("> {s}"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        if overlay {
                            app.close_side(w, cx);
                        }
                        app.draft.update(cx, |d, cx| {
                            let at = d.selected_range().end;
                            let leading = if at > 0 && !d.value()[..at].ends_with('\n') {
                                "\n\n"
                            } else {
                                ""
                            };
                            d.set_selected_range(at..at, cx);
                            d.replace(format!("{leading}{quote}\n\n"), w, cx);
                            d.focus(w, cx);
                        });
                    })),
                )
                .child(
                    action(
                        format!("side-copy-{id}"),
                        "icons/hugeicons/copy.svg",
                        "复制",
                    )
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                    }),
                );
        }
        if let Some(ms) = e.elapsed_ms.filter(|_| e.state == RunState::Completed) {
            actions = actions.child(
                div()
                    .ml_auto()
                    .text_size(px(11.))
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{:.1} 秒{}",
                        (ms as f64 / 1000.).max(0.1),
                        e.tokens
                            .map(|t| format!(" · {t} tokens"))
                            .unwrap_or_default()
                    )),
            );
        }
        entry
            .when_some(status, |v, s| {
                v.child(
                    div()
                        .text_size(px(12.))
                        .text_color(cx.theme().muted_foreground)
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(e.state.is_active() && e.answer.is_empty(), |v| {
                            v.child(transcript::thinking_dots(cx))
                        })
                        .child(s.to_owned()),
                )
            })
            .child(actions)
    }
}
#[cfg(test)]
mod tests {
    use super::{btw, px, rail_geometry};
    #[test]
    fn dock_requires_room_for_the_thread() {
        assert_eq!(rail_geometry(px(759.)), (px(340.), true));
        assert_eq!(rail_geometry(px(760.)), (px(280.), false));
        assert_eq!(rail_geometry(px(1600.)), (px(380.), false));
        assert_eq!(rail_geometry(px(300.)), (px(300.) * 0.86, true));
    }
    #[test]
    fn btw_is_a_whole_leading_command() {
        assert_eq!(btw("/btw"), Some(""));
        assert_eq!(btw(" /btw\n 一个问题 "), Some("一个问题"));
        assert_eq!(btw("/btwisted"), None);
        assert_eq!(btw("引用 /btw"), None);
    }
}
