use super::*;
use fastvibe_app::presentation::outline::OutlineQuery;
use gpui_kit::component::FocusableExt;
use gpui_kit::component::{Selectable, dialog::DialogEntrance, window_paddings};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

mod model;
mod records;
use model::{Action, Destination, Entry, Mark, Row, Scope};

struct ConversationRead {
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for ConversationRead {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct SearchPalette {
    owner: WeakEntity<App>,
    input: Entity<InputState>,
    _input_changes: Subscription,
    entries: Vec<Entry>,
    catalog: Option<Result<Vec<Entry>, String>>,
    _catalog_task: Task<()>,
    conversations: Result<Vec<Entry>, String>,
    read: Option<ConversationRead>,
    index_progress: Option<(usize, usize)>,
    query: OutlineQuery,
    scope: Scope,
    selected: Option<SharedString>,
    scroll: ScrollHandle,
}

impl SearchPalette {
    fn new(
        owner: WeakEntity<App>,
        entries: Vec<Entry>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("搜索会话、对话、作品、例程等"));
        let changes =
            cx.subscribe_in(
                &input,
                w,
                |palette, input, event: &InputEvent, w, cx| match event {
                    InputEvent::Change => palette.query_changed(&input.read(cx).value(), cx),
                    InputEvent::PressEnter { .. } => palette.confirm(w, cx),
                    _ => {}
                },
            );
        let catalog = cx.background_spawn(async move {
            records::catalog(&data_path()).map_err(|err| err.to_string())
        });
        let task = cx.spawn(async move |owner, cx| {
            let result = catalog.await;
            let _ = owner.update(cx, |palette, cx| {
                palette.catalog = Some(result);
                cx.notify();
            });
        });
        Self {
            owner,
            input,
            _input_changes: changes,
            entries,
            catalog: None,
            _catalog_task: task,
            conversations: Ok(vec![]),
            read: None,
            index_progress: None,
            query: OutlineQuery::default(),
            scope: Scope::All,
            selected: None,
            scroll: ScrollHandle::new(),
        }
    }

    fn results(&self) -> model::Results<'_> {
        let catalog = self
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.as_ref().ok());
        let conversations = self.conversations.as_ref().ok();
        model::results(
            self.entries
                .iter()
                .chain(catalog.into_iter().flatten())
                .chain(conversations.into_iter().flatten()),
            &self.query,
            self.scope,
        )
    }

    fn reset_list(&mut self) {
        self.selected = None;
        self.scroll.set_offset(Point::default());
    }

    fn query_changed(&mut self, text: &str, cx: &mut Context<Self>) {
        let query = OutlineQuery::new(text);
        if self.query == query {
            return;
        }
        self.query = query;
        self.reset_list();
        self.search_conversations(cx);
        cx.notify();
    }

    fn search_conversations(&mut self, cx: &mut Context<Self>) {
        self.read = None;
        self.index_progress = None;
        self.conversations = Ok(vec![]);
        if !self.query.is_searchable() {
            return;
        }
        let query = self.query.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let guard = cancel.clone();
        let task = cx.spawn(async move |owner, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            let read = query.clone();
            let worker_cancel = guard.clone();
            let (progress, updates) = async_channel::bounded(1);
            let worker = cx.background_executor().spawn(async move {
                records::conversations(&data_path(), &read, &worker_cancel, |done, total| {
                    let _ = progress.try_send((done, total));
                })
                .map_err(|err| err.to_string())
            });
            while let Ok(progress) = updates.recv().await {
                let _ = owner.update(cx, |palette, cx| {
                    if !guard.load(Ordering::Relaxed) && palette.query == query {
                        palette.index_progress = Some(progress);
                        cx.notify();
                    }
                });
            }
            let result = worker.await;
            let _ = owner.update(cx, |palette, cx| {
                if !guard.load(Ordering::Relaxed) && palette.query == query {
                    palette.conversations = result;
                    palette.read = None;
                    palette.index_progress = None;
                    cx.notify();
                }
            });
        });
        self.read = Some(ConversationRead {
            cancel,
            _task: task,
        });
    }

    fn change_scope(&mut self, scope: Scope, w: &mut Window, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.reset_list();
            cx.notify();
        }
        self.input.update(cx, |input, cx| input.focus(w, cx));
    }

    fn selection(&self, rows: &[Row<'_>]) -> Option<usize> {
        if rows.is_empty() {
            return None;
        }
        Some(
            self.selected
                .as_ref()
                .and_then(|key| rows.iter().position(|row| row.entry.as_ref().key == *key))
                .unwrap_or(0),
        )
    }

    fn move_selection(&mut self, backwards: bool, cx: &mut Context<Self>) {
        let results = self.results();
        let Some(current) = self.selection(&results.rows) else {
            return;
        };
        let length = results.rows.len();
        let next = (current + if backwards { length - 1 } else { 1 }) % length;
        self.selected = Some(results.rows[next].entry.as_ref().key.clone());
        self.scroll.scroll_to_item(next);
        cx.notify();
    }

    fn confirm(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let results = self.results();
        if let Some(index) = self.selection(&results.rows) {
            let destination = results.rows[index].entry.as_ref().destination.clone();
            self.open(destination, w, cx);
        }
    }

    fn open(&mut self, destination: Destination, w: &mut Window, cx: &mut Context<Self>) {
        if let Destination::Scope(scope) = destination {
            self.change_scope(scope, w, cx);
            return;
        }
        let query = self.input.read(cx).value();
        self.read = None;
        w.close_dialog(cx);
        let _ = self.owner.update(cx, |app, cx| {
            app.open_workspace_search_result(destination, query, w, cx)
        });
    }

    fn key_down(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.alt
            || key.modifiers.control
            || key.modifiers.platform
            || (key.modifiers.shift && key.key != "tab")
        {
            return;
        }
        if !matches!(key.key.as_str(), "up" | "down" | "tab" | "escape") {
            return;
        }
        if self
            .input
            .update(cx, |input, cx| input.marked_text_range(w, cx).is_some())
        {
            return;
        }
        match key.key.as_str() {
            "tab" => self.change_scope(self.scope.step(key.modifiers.shift), w, cx),
            "up" => self.move_selection(true, cx),
            "down" => self.move_selection(false, cx),
            _ if self.input.read(cx).value().is_empty() => w.close_dialog(cx),
            _ => {
                self.input
                    .update(cx, |input, cx| input.set_value("", w, cx));
                self.query_changed("", cx);
            }
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    fn empty(&self, text: &str, cx: &Context<Self>) -> Div {
        let model_error = self
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.as_ref().err());
        let includes_conversations = matches!(self.scope, Scope::All | Scope::Conversations);
        if includes_conversations && let Err(error) = &self.conversations {
            return div()
                .py(px(16.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(error.clone()),
                )
                .child(
                    Button::new("search-retry")
                        .focus_ring(false)
                        .small()
                        .outline()
                        .label("重试")
                        .on_click(cx.listener(|palette, _, _, cx| {
                            palette.search_conversations(cx);
                            cx.notify();
                        })),
                );
        }
        let note = match self.scope {
            _ if includes_conversations && self.read.is_some() => self
                .indexing_note()
                .unwrap_or_else(|| "正在搜索对话…".into()),
            Scope::Conversations if text.is_empty() => "搜索会话里说过的话。".into(),
            Scope::Conversations if !self.query.is_searchable() => {
                "至少输入两个字符才搜索对话。".into()
            }
            Scope::Artifacts | Scope::Routines if self.catalog.is_none() => "正在加载…".into(),
            Scope::Artifacts | Scope::Routines if model_error.is_some() => {
                model_error.unwrap().to_owned()
            }
            _ if !text.is_empty() => format!("没有结果匹配“{text}”"),
            _ => format!("还没有{}。", self.scope.label()),
        };
        div()
            .py(px(22.))
            .px(px(12.))
            .text_color(cx.theme().muted_foreground)
            .text_center()
            .child(note)
    }
}

impl SearchPalette {
    fn indexing_note(&self) -> Option<String> {
        let (done, total) = self.index_progress?;
        Some(format!("正在索引对话 · {}%", (done * 100 / total).min(99)))
    }
}

impl Render for SearchPalette {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self.results();
        let selected = self.selection(&results.rows);
        let text = self.input.read(cx).value();
        let maximum = (w.viewport_size().height - px(240.)).clamp(px(80.), px(420.));
        let mut list = div()
            .id("workspace-search-results")
            .max_h(maximum)
            .min_h_0()
            .px(px(4.))
            .pb(px(4.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        if results.rows.is_empty() {
            list = list.child(self.empty(text.trim(), cx));
        }
        for (index, row) in results.rows.iter().enumerate() {
            list = list.child(self.row(row, selected == Some(index), cx));
        }
        let mut scopes = div()
            .id("workspace-search-scopes")
            .aria_label("搜索范围")
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(8.))
            .overflow_x_scroll()
            .border_b(px(0.5))
            .border_color(cx.theme().border);
        for scope in Scope::ALL {
            let count = results.counts[scope as usize];
            scopes = scopes.child(
                Button::new(("workspace-search-scope", scope as usize))
                    .focus_ring(false)
                    .small()
                    .ghost()
                    .compact()
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(crate::ui::tokens::RADIUS_MD)
                    .selected(scope == self.scope)
                    .tab_stop(false)
                    .flex_shrink_0()
                    .accessibility_label(if scope == Scope::All {
                        scope.label().to_owned()
                    } else {
                        format!("{}，{count} 个结果", scope.label())
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(scope.label())
                            .when(scope != Scope::All, |label| {
                                label.child(
                                    div()
                                        .text_size(crate::ui::tokens::TEXT_CAPTION)
                                        .text_color(cx.theme().muted_foreground)
                                        .child(count.to_string()),
                                )
                            }),
                    )
                    .on_click(
                        cx.listener(move |palette, _, w, cx| palette.change_scope(scope, w, cx)),
                    ),
            );
        }
        div()
            .id("workspace-search")
            .key_context("WorkspaceSearch")
            .w_full()
            .flex()
            .flex_col()
            .min_h_0()
            .text_size(px(13.))
            .capture_key_down(cx.listener(Self::key_down))
            .child(
                div()
                    .flex()
                    .h(px(48.))
                    .px(px(14.))
                    .items_center()
                    .gap(px(12.))
                    .border_b(px(0.5))
                    .border_color(cx.theme().border)
                    .child(
                        app_icon("icons/hugeicons/search.svg")
                            .size(px(16.))
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        Input::new(&self.input)
                            .focus_ring(false)
                            .appearance(false)
                            .bordered(false)
                            .small()
                            .p_0()
                            .flex_1()
                            .aria_label("全局搜索"),
                    ),
            )
            .child(scopes)
            .child(list.vertical_scrollbar(&self.scroll))
            .child(
                div()
                    .h(px(34.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .px(px(12.))
                    .border_t(px(0.5))
                    .border_color(cx.theme().border)
                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                    .text_color(cx.theme().muted_foreground)
                    .children([("↑ ↓", "选择"), ("↵", "打开"), ("⇥", "切换范围")].map(
                        |(key, title)| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(palette::kbd_chip(key, cx))
                                .child(title)
                        },
                    ))
                    .when(
                        !results.rows.is_empty()
                            && matches!(self.scope, Scope::All | Scope::Conversations),
                        |footer| {
                            footer.children(
                                self.indexing_note()
                                    .map(|note| div().ml_auto().truncate().child(note)),
                            )
                        },
                    ),
            )
    }
}

impl SearchPalette {
    fn row(&self, row: &Row<'_>, selected: bool, cx: &Context<Self>) -> Div {
        let entry = row.entry.as_ref();
        let destination = entry.destination.clone();
        let key = entry.key.clone();
        let snippet = match &entry.destination {
            Destination::Conversation { snippet, .. } => Some(snippet),
            _ => None,
        };
        let mark = match entry.mark {
            Mark::Icon(icon) => app_icon(icon)
                .size(px(16.))
                .text_color(cx.theme().muted_foreground)
                .into_any_element(),
            Mark::Harness(harness) => palette::harness_mark(harness, px(16.), cx),
        };
        let title = div()
            .min_w_0()
            .max_w(relative(0.7))
            .truncate()
            .child(marked(&entry.title, &self.query, cx));
        let content = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(title)
                    .when(!entry.meta.is_empty(), |line| {
                        line.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(cx.theme().muted_foreground)
                                .child(marked(&entry.meta, &self.query, cx)),
                        )
                    }),
            )
            .when_some(snippet, |line, snippet| {
                line.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(cx.theme().muted_foreground)
                        .child(marked(snippet, &self.query, cx)),
                )
            });
        div()
            .when_some(row.heading.clone(), |group, title| {
                group.child(
                    div()
                        .pt(px(10.))
                        .pb(px(4.))
                        .px(px(8.))
                        .line_height(px(16.))
                        .text_size(px(10.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().muted_foreground)
                        .child(title),
                )
            })
            .child(
                Button::new(key.clone())
                    .focus_ring(false)
                    .small()
                    .ghost()
                    .compact()
                    .tab_stop(false)
                    .selected(selected)
                    .w_full()
                    .h(px(if snippet.is_some() { 52. } else { 36. }))
                    .rounded(px(6.))
                    .px(px(8.))
                    .accessibility_label(entry.title.clone())
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .size(px(20.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(mark),
                            )
                            .child(content)
                            .when(!entry.trail.is_empty(), |body| {
                                body.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(12.))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(entry.trail.clone()),
                                )
                            }),
                    )
                    .on_hover(cx.listener(move |palette, entered: &bool, _, cx| {
                        if *entered && palette.selected.as_ref() != Some(&key) {
                            palette.selected = Some(key.clone());
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |palette, _, w, cx| {
                        palette.open(destination.clone(), w, cx)
                    })),
            )
    }
}

fn marked(text: &str, query: &OutlineQuery, cx: &gpui_kit::App) -> StyledText {
    let style = HighlightStyle {
        background_color: Some(cx.theme().warning.opacity(0.24)),
        ..Default::default()
    };
    StyledText::new(text.to_owned())
        .with_highlights(query.ranges(text).into_iter().map(|r| (r, style)))
}

impl App {
    pub(super) fn warm_conversation_search(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |owner, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            if owner.upgrade().is_some() {
                let _ = cx
                    .background_executor()
                    .spawn(async {
                        let repo = Repository::open_worker(data_path())?;
                        records::index_conversations(&repo, &AtomicBool::new(false), |_, _| {})
                    })
                    .await;
            }
        })
        .detach();
    }

    pub(super) fn open_workspace_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let entries = records::entries(&self.controller.snapshot);
        let owner = cx.weak_entity();
        let palette = cx.new(|cx| SearchPalette::new(owner, entries, w, cx));
        let focus = palette.read(cx).input.clone();
        w.open_dialog(cx, move |dialog, w, _| {
            let edges = window_paddings(w);
            let viewport = w.viewport_size();
            let width =
                (viewport.width - edges.left - edges.right - px(32.)).clamp(px(1.), px(600.));
            let palette = palette.clone();
            dialog
                .width(width)
                .margin_top((viewport.height * 0.12).min(px(96.)))
                .rounded(px(12.))
                .p_0()
                .overflow_hidden()
                .close_button(false)
                .entrance(DialogEntrance::FadeSlide)
                .on_ok(|_, _, _| false)
                .content(move |body, _, _| body.min_h_0().overflow_hidden().child(palette.clone()))
        });
        w.defer(cx, move |w, cx| {
            focus.update(cx, |input, cx| input.focus(w, cx))
        });
    }

    fn open_workspace_search_result(
        &mut self,
        destination: Destination,
        query: SharedString,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match destination {
            Destination::Session(id) => self.select_session(id, w, cx),
            Destination::Conversation {
                session: id,
                anchor,
                ..
            } => {
                self.select_session(id, w, cx);
                if let Some(peer) = self.focused_peer() {
                    peer.update(cx, |pane, cx| {
                        pane.reveal_search_result(id, query, anchor, w, cx)
                    });
                } else {
                    self.reveal_search_result(id, query, anchor, w, cx);
                }
            }
            Destination::Project(id) => self.select_project(id, w, cx),
            Destination::Artifact(path) => self.open_artifact_file(&path, w, cx),
            Destination::Routine(id) => self.open_routine_from_search(id, w, cx),
            Destination::Section(section) => self.show_settings(section, w, cx),
            Destination::Action(action) => match action {
                Action::Page(page) => self.open_page(page, w, cx),
                Action::NewSession => self.new_chat(w, cx),
                Action::AddProject => self.add_project(w, cx),
                Action::Settings => self.open_settings(w, cx),
                Action::Shortcuts => self.open_shortcuts(w, cx),
                Action::Sidebar => self.set_sidebar_collapsed(
                    !self.sidebar_has_corner() || self.sidebar_drawer.open,
                    w,
                    cx,
                ),
            },
            Destination::Scope(_) => {}
        }
    }
}
