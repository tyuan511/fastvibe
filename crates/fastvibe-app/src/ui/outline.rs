use gpui_kit::component::FocusableExt;
mod entrance;
pub(super) use entrance::ProseEntrance;
mod rail;
mod reading;
mod scroll;
use super::transcript::jump::JumpMemory;
pub(super) use reading::ReadingHistory;
pub(in crate::ui) use scroll::TranscriptScroll;

use super::*;
use fastvibe_app::presentation::outline::{
    self as data, OutlineEntry, OutlineId, OutlineIndex, OutlineQuery, OutlineSearch,
};
use fastvibe_core::repository::{SessionView, ViewCursor};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

type RowPositions = Rc<RefCell<Vec<(usize, Bounds<Pixels>)>>>;

pub(super) struct Navigator {
    entries: Vec<OutlineEntry>,
    revision: Option<ViewCursor>,
    viewport: Option<Bounds<Pixels>>,
    near_end: bool,
    pending_offscreen: bool,
    jump: Cell<JumpMemory>,
    reading: usize,
    selection_here: bool,
    rail: rail::Rail,
    input: Entity<InputState>,
    _input_events: Subscription,
    open: bool,
    return_focus: Option<WeakFocusHandle>,
    query: OutlineQuery,
    index: Option<(ViewCursor, Arc<OutlineIndex>)>,
    results: OutlineSearch,
    hits: HashMap<OutlineId, usize>,
    current: Option<usize>,
    pending_match: Option<OutlineId>,
    search: Option<Task<()>>,
    ready: bool,
    reveal: u64,
    last_reveal: Rc<Cell<Option<u64>>>,
    line: gpui_kit::base::text::MeasuredLine,
}

impl Navigator {
    pub(in crate::ui) fn transcript_bounds(&self) -> Option<Bounds<Pixels>> {
        self.viewport
    }
    pub(super) fn new(
        view: Option<&SessionView>,
        rows: &[DisplayRow],
        window: &mut Window,
        cx: &mut Context<App>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("在会话中查找"));
        let events = cx.subscribe_in(&input, window, |app, _, event: &InputEvent, _, cx| {
            if !app.navigator.open {
                return;
            }
            match event {
                InputEvent::Change => app.query_changed(cx),
                InputEvent::PressEnter { shift, .. } => app.step_find(*shift, cx),
                _ => {}
            }
        });
        Self {
            entries: view.map(|v| data::entries(v, rows)).unwrap_or_default(),
            revision: view.map(|v| v.cursor),
            viewport: None,
            near_end: false,
            pending_offscreen: false,
            jump: Cell::default(),
            reading: 0,
            selection_here: false,
            rail: rail::Rail::new(cx),
            input,
            _input_events: events,
            open: false,
            return_focus: None,
            query: Default::default(),
            index: None,
            results: Default::default(),
            hits: Default::default(),
            current: None,
            pending_match: None,
            search: None,
            ready: false,
            reveal: 0,
            last_reveal: Default::default(),
            line: Default::default(),
        }
    }

    pub(super) fn prompts(&self) -> &[OutlineEntry] {
        &self.entries
    }

    fn clear_results(&mut self) {
        self.search = None;
        self.results = Default::default();
        self.hits.clear();
        self.current = None;
        self.pending_match = None;
        self.ready = false;
        self.line = Default::default();
    }

    pub(super) fn highlight(
        &self,
        id: &OutlineId,
        parts: &[fastvibe_app::presentation::MessagePart],
    ) -> Option<Marks> {
        let &i = self.hits.get(id)?;
        let selected = self.current == Some(i);
        let hit = &self.results.matches[i];
        let reveal = (selected
            && parts
                .iter()
                .any(|p| (p.message, p.block) == (hit.message_index, hit.block_index)))
        .then_some(self.reveal);
        Some(Marks {
            query: self.query.clone(),
            selected,
            reveal,
            last_reveal: self.last_reveal.clone(),
            line: self.line.clone(),
        })
    }

    pub(super) fn has_hits(&self) -> bool {
        !self.hits.is_empty()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Marks {
    pub query: OutlineQuery,
    pub selected: bool,
    pub reveal: Option<u64>,
    last_reveal: Rc<Cell<Option<u64>>>,
    pub(super) line: gpui_kit::base::text::MeasuredLine,
}

impl Marks {
    // Virtual rows can unmount as the reader scrolls. A navigation command only
    // reveals its line once, even after the row remounts with the same marks.
    pub(super) fn reveal_once(&self) -> bool {
        self.reveal.is_some() && self.last_reveal.replace(self.reveal) != self.reveal
    }
}

impl App {
    pub(super) fn reset_navigator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hovered_reply = None;
        self.approval_picker.close();
        self.add_menu = None;
        self.leave_attachment_draft();
        self.side_chat = None;
        self.passage_reply.reset(window, cx);
        let nav = &mut self.navigator;
        nav.open = false;
        nav.return_focus = None;
        nav.index = None;
        nav.revision = None;
        nav.viewport = None;
        nav.pending_offscreen = false;
        nav.jump.take();
        nav.entries.clear();
        nav.reading = 0;
        nav.selection_here = false;
        nav.rail.close();
        nav.query = OutlineQuery::default();
        nav.clear_results();
        nav.input.update(cx, |i, cx| i.set_value("", window, cx));
    }

    pub(super) fn sync_outline(&mut self, keep: usize, cx: &mut Context<Self>) {
        let revision = self.controller.view.as_ref().map(|v| v.cursor);
        if revision == self.navigator.revision {
            return;
        }
        let same_chat = self
            .navigator
            .revision
            .zip(revision)
            .is_some_and(|(a, b)| a.session_id == b.session_id);
        self.navigator.revision = revision;
        if let Some(view) = &self.controller.view {
            let sent = data::update_entries(
                &mut self.navigator.entries,
                view,
                &self.display_rows,
                if same_chat { keep } else { 0 },
            );
            if same_chat && sent && self.page.is_none() {
                self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
            }
        } else {
            self.navigator.entries.clear();
        }
        self.navigator.reading = self
            .navigator
            .reading
            .min(self.navigator.entries.len().saturating_sub(1));
        if self.navigator.open
            && self.navigator.query.is_searchable()
            && self.navigator.search.is_none()
        {
            self.schedule_find(600, cx);
        }
    }

    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.page.is_some() || self.display_rows.is_empty() {
            return false;
        }
        if !self.navigator.open {
            self.navigator.return_focus = window.focused(cx).map(|f| f.downgrade());
            self.navigator.open = true;
        }
        if self.navigator.selection_here {
            let selected = gpui_kit::base::TextSelection::selected_text(window, cx);
            let line = selected.trim();
            if !line.is_empty()
                && !line.contains(['\r', '\n'])
                && line.encode_utf16().count() <= 100
            {
                self.navigator
                    .input
                    .update(cx, |i, cx| i.set_value(line.to_owned(), window, cx));
            }
        }
        self.query_changed(cx);
        cx.defer_in(window, |app, w, cx| {
            if app.navigator.open {
                app.navigator.input.update(cx, |input, cx| {
                    input.focus(w, cx);
                    input.select_all(w, cx);
                });
            }
        });
        cx.notify();
        true
    }

    pub(super) fn reveal_search_result(
        &mut self,
        session: Uuid,
        query: SharedString,
        hit: OutlineId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.controller.snapshot.active_session != Some(session) || self.display_rows.is_empty()
        {
            return;
        }
        if !self.navigator.open {
            self.navigator.return_focus = window.focused(cx).map(|focus| focus.downgrade());
        }
        self.navigator.open = true;
        self.navigator
            .input
            .update(cx, |input, cx| input.set_value(query, window, cx));
        self.query_changed(cx);
        if self.navigator.ready {
            if let Some(index) = self
                .navigator
                .results
                .matches
                .iter()
                .position(|result| result.id == hit)
            {
                self.go_to_match(index, cx);
            }
        } else {
            self.navigator.pending_match = Some(hit);
        }
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigator.open = false;
        self.navigator.clear_results();
        self.navigator.index = None;
        self.navigator
            .return_focus
            .take()
            .and_then(|f| f.upgrade())
            .unwrap_or_else(|| self.pane_focus.clone())
            .focus(window, cx);
        cx.notify();
    }

    fn query_changed(&mut self, cx: &mut Context<Self>) {
        let query = OutlineQuery::new(&self.navigator.input.read(cx).value());
        if query == self.navigator.query
            && (self.navigator.ready || self.navigator.search.is_some())
        {
            return;
        }
        self.navigator.query = query;
        self.navigator.clear_results();
        if self.navigator.query.is_searchable() {
            self.schedule_find(120, cx);
        }
        cx.notify();
    }

    fn schedule_find(&mut self, delay: u64, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(Duration::from_millis(delay));
        self.navigator.search = Some(cx.spawn(async move |weak, cx| {
            timer.await;
            let Ok(Some((revision, task))) = weak.update(cx, |app, cx| {
                let view = app.controller.view.as_ref()?;
                let revision = view.cursor;
                let query = app.navigator.query.clone();
                let cached = app
                    .navigator
                    .index
                    .as_ref()
                    .filter(|(rev, _)| *rev == revision)
                    .map(|(_, idx)| idx.clone());
                let find = move |index: Arc<OutlineIndex>| {
                    let result = index.find(&query);
                    (index, result)
                };
                let job = if let Some(index) = cached {
                    cx.background_spawn(async move { find(index) })
                } else {
                    let docs = data::OutlineDocuments::collect(view, &app.display_rows);
                    cx.background_spawn(async move { find(Arc::new(docs.index())) })
                };
                Some((revision, job))
            }) else {
                return;
            };
            let (index, result) = task.await;
            let _ = weak.update(cx, |app, cx| {
                let nav = &mut app.navigator;
                let old = nav.current.and_then(|i| nav.results.matches.get(i));
                let kept =
                    old.and_then(|old| result.matches.iter().position(|new| new.id == old.id));
                let requested = nav
                    .pending_match
                    .take()
                    .and_then(|id| result.matches.iter().position(|hit| hit.id == id));
                nav.search = None;
                let refresh = nav.revision != Some(revision);
                nav.index = Some((revision, index));
                nav.ready = true;
                nav.hits = result
                    .matches
                    .iter()
                    .enumerate()
                    .map(|(i, m)| (m.id.clone(), i))
                    .collect();
                nav.results = result;
                nav.current = kept;
                if let Some(index) = requested {
                    app.go_to_match(index, cx);
                } else if kept.is_none()
                    && let Some(last) = nav.results.matches.len().checked_sub(1)
                {
                    app.go_to_match(last, cx);
                }
                if refresh {
                    app.schedule_find(600, cx);
                }
                cx.notify();
            });
        }));
    }

    fn step_find(&mut self, previous: bool, cx: &mut Context<Self>) {
        let n = self.navigator.results.matches.len();
        if n > 0 {
            let i = self.navigator.current.unwrap_or(n - 1);
            self.go_to_match(
                if previous {
                    (i + n - 1) % n
                } else {
                    (i + 1) % n
                },
                cx,
            );
        }
    }

    fn go_to_match(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.navigator.results.matches.get(index) else {
            return;
        };
        let belongs = |row: &DisplayRow| {
            row.run_id() == hit.id.run_id
                && match row {
                    DisplayRow::Message { parts, .. } => parts
                        .iter()
                        .any(|p| (p.message, p.block) == (hit.message_index, hit.block_index)),
                    DisplayRow::StepGroup { items, .. } => items.iter().any(|step| {
                        matches!(step,fastvibe_app::presentation::StepItem::ForwardedPrompt{part,..}
                    if (part.message, part.block)==(hit.message_index,hit.block_index))
                    }),
                    _ => false,
                }
        };
        let Some(row) = self
            .display_rows
            .get(hit.row)
            .filter(|r| belongs(r))
            .map(|_| hit.row)
            .or_else(|| self.display_rows.iter().position(belongs))
        else {
            return;
        };
        self.navigator.current = Some(index);
        self.navigator.line = Default::default();
        self.navigator.reveal = self.navigator.reveal.wrapping_add(1);
        if hit.in_steps
            && let Some(DisplayRow::StepGroup { items, .. }) = self.display_rows.get(row)
            && let Some(item) = items.first()
        {
            self.expanded_details
                .insert(format!("stepgroup-{}", transcript::step_item_key(item)));
            if let Some(step) = items.iter().find(|step| {
                matches!(step, fastvibe_app::presentation::StepItem::ForwardedPrompt { part, .. }
                    if (part.message, part.block) == (hit.message_index, hit.block_index))
            }) {
                self.expanded_details
                    .insert(transcript::step_item_key(step));
            }
        }
        self.scroller.update(cx, |s, cx| {
            let visible = s
                .list
                .bounds_for_item(row)
                .zip(self.navigator.viewport)
                .is_some_and(|(bounds, viewport)| bounds.intersects(&viewport));
            s.remeasure_items(row..row + 1, cx);
            if !visible {
                s.scroll_to_item(row, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn transcript_surface(&self, cx: &Context<Self>) -> Div {
        let owner = cx.weak_entity();
        let pending = self.pending_count();
        let first_pending = if pending > 0 {
            self.first_waiting().map(|(row, _, _)| row)
        } else {
            None
        };
        let positions = RowPositions::default();
        let list = entrance::ConversationList {
            owner,
            scroller: self.scroller.clone(),
            positions: positions.clone(),
        };
        let list_id = self.scroller.entity_id();
        let row_count = self.display_rows.len();
        let owner = cx.weak_entity();
        let mut surface = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .on_children_prepainted(move |bounds, window, cx| {
                let Some(&viewport) = bounds.first() else {
                    return;
                };
                let line = viewport.top() + viewport.size.height / 3.;
                let mut positions = positions.borrow_mut();
                let row = positions
                    .iter()
                    .filter(|(_, bounds)| bounds.top() <= line)
                    .map(|(i, _)| *i)
                    .max()
                    .or_else(|| positions.iter().map(|(i, _)| *i).min());
                let pending_offscreen = first_pending.is_some_and(|pending| {
                    !positions
                        .iter()
                        .any(|(index, bounds)| *index == pending && bounds.intersects(&viewport))
                });
                let near_end = positions.iter().any(|(index, bounds)| {
                    index + 1 == row_count && bounds.bottom() <= viewport.bottom() + px(40.)
                });
                positions.clear();
                let Some(entity) = owner.upgrade() else {
                    return;
                };
                let nav = &entity.read(cx).navigator;
                // Read the final glyph position after the virtual list has finished
                // laying out. Its tail anchor is free to move during row prepaint.
                let find_scroll = nav
                    .line
                    .take()
                    .and_then(|hit| scroll::find_scroll_distance(hit, viewport));
                let reveal = nav.reveal;
                let reading = row.map_or(nav.reading, |idx| {
                    nav.entries
                        .partition_point(|e| e.row <= idx)
                        .saturating_sub(1)
                });
                if nav.viewport != Some(viewport)
                    || reading != nav.reading
                    || near_end != nav.near_end
                    || pending_offscreen != nav.pending_offscreen
                    || find_scroll.is_some()
                {
                    window.defer(cx, move |_, cx| {
                        entity.update(cx, |app, cx| {
                            if app.scroller.entity_id() != list_id
                                || app.page.is_some()
                                || app.display_rows.len() != row_count
                            {
                                return;
                            }
                            app.navigator.viewport = Some(viewport);
                            app.navigator.reading = reading;
                            app.navigator.near_end = near_end;
                            app.navigator.pending_offscreen = pending_offscreen;
                            if app.navigator.open
                                && app.navigator.reveal == reveal
                                && let Some(distance) = find_scroll
                            {
                                app.scroller.read(cx).list.scroll_by(distance);
                            }
                            cx.notify();
                        })
                    });
                }
            })
            .child(
                div()
                    .id("transcript-selection")
                    .size_full()
                    .capture_key_down(cx.listener(|app, e: &KeyDownEvent, _, _| {
                        let key = &e.keystroke;
                        if key.modifiers.shift
                            && matches!(
                                key.key.as_str(),
                                "left" | "right" | "up" | "down" | "home" | "end"
                            )
                            || key.key == "a" && (key.modifiers.platform || key.modifiers.control)
                        {
                            app.navigator.selection_here = true;
                        }
                    }))
                    .capture_any_mouse_down(cx.listener(|app, e: &MouseDownEvent, w, cx| {
                        if e.button == MouseButton::Left {
                            app.passage_reply.clear_gesture();
                            app.navigator.selection_here =
                                gpui_kit::base::TextSelection::is_selectable_at(e.position, w, cx);
                        }
                    }))
                    .on_mouse_down_out(cx.listener(|app, e: &MouseDownEvent, _, _| {
                        if e.button == MouseButton::Left {
                            app.passage_reply.clear_gesture();
                            app.navigator.selection_here = false;
                        }
                    }))
                    .child(list),
            );
        if let Some(button) = self.jump_to_latest(&self.navigator.jump, self.navigator.near_end, cx)
        {
            surface = surface.child(button);
        }
        if let Some(rail) = self.outline_rail(cx) {
            surface = surface.child(rail);
        }
        if first_pending.is_some() && self.navigator.pending_offscreen {
            surface = surface.child(
                div().absolute().bottom(px(12.)).left(px(16.)).child(
                    Button::new("status-jump")
                        .focus_ring(false)
                        .small()
                        .rounded_full()
                        .child(palette::status_dot(SessionStatus::WaitingForYou, cx))
                        .label(format!("查看 {pending} 个待处理请求"))
                        .on_click(cx.listener(|this, _, _, cx| this.scroll_to_first_pending(cx))),
                ),
            );
        }
        if self.navigator.open {
            surface = surface.child(self.find_bar(cx));
        }
        surface
    }

    fn find_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let nav = &self.navigator;
        let total = nav.results.matches.len();
        let label = if !nav.ready {
            String::new()
        } else if total == 0 {
            "无结果".into()
        } else {
            format!(
                "{} / {}{}",
                nav.current.unwrap_or(0) + 1,
                total,
                if nav.results.capped { "+" } else { "" }
            )
        };
        let narrow = nav.viewport.is_some_and(|v| v.size.width < px(420.));
        let inset = if narrow { px(8.) } else { px(24.) };
        let width = nav.viewport.map_or(px(378.), |v| {
            (v.size.width - inset * 2.).min(px(378.)).max(px(1.))
        });
        let mut bar = div()
            .id("find-bar")
            .occlude()
            .flex()
            .items_center()
            .h(px(36.))
            .w_full()
            .pl(px(11.))
            .pr(px(6.))
            .gap(px(2.))
            .rounded(px(12.))
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .shadow_md()
            .child(
                div().mr(px(6.)).flex().child(
                    app_icon("icons/hugeicons/search.svg")
                        .size(px(14.))
                        .text_color(cx.theme().muted_foreground),
                ),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&nav.input)
                        .focus_ring(false)
                        .small()
                        .appearance(false)
                        .bordered(false)
                        .w_full(),
                ),
            )
            .child(
                div()
                    .min_w(px(if narrow { 32. } else { 56. }))
                    .text_right()
                    .pr(px(4.))
                    .text_size(px(11.))
                    .text_color(if nav.ready && total == 0 {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(label),
            );
        for (id, path, label, previous) in [
            (
                "find-prev",
                "icons/hugeicons/arrow-up.svg",
                "上一条匹配",
                true,
            ),
            (
                "find-next",
                "icons/hugeicons/arrow-down.svg",
                "下一条匹配",
                false,
            ),
        ] {
            bar = bar.child(
                Button::new(id)
                    .focus_ring(false)
                    .ghost()
                    .small()
                    .size(px(24.))
                    .p_0()
                    .rounded(crate::ui::tokens::RADIUS_SM)
                    .disabled(total == 0)
                    .accessibility_label(label)
                    .tooltip(label)
                    .icon(app_icon(path).size(px(14.)))
                    .on_click(cx.listener(move |app, _, _, cx| app.step_find(previous, cx))),
            );
        }
        bar = bar.child(
            Button::new("find-close")
                .focus_ring(false)
                .ghost()
                .small()
                .size(px(24.))
                .p_0()
                .rounded(crate::ui::tokens::RADIUS_SM)
                .accessibility_label("关闭查找")
                .tooltip("关闭查找")
                .icon(app_icon("icons/hugeicons/close.svg").size(px(14.)))
                .on_click(cx.listener(|app, _, w, cx| app.close_find(w, cx))),
        );
        div()
            .absolute()
            .top(px(12.))
            .right(inset)
            .w(width)
            .flex()
            .flex_col()
            .items_end()
            .gap(px(6.))
            .capture_key_down(cx.listener(|app, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape"
                    && !app
                        .navigator
                        .input
                        .update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
                {
                    app.close_find(w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .child(bar)
            .when(
                !nav.input.read(cx).value().trim().is_empty() && !nav.query.is_searchable(),
                |el| {
                    el.child(
                        div()
                            .px(px(4.))
                            .text_right()
                            .text_size(px(11.))
                            .text_color(cx.theme().muted_foreground)
                            .child("至少输入两个字符"),
                    )
                },
            )
    }
}
