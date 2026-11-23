//! A reply anchored to a selected passage in one assistant message.
use super::*;
use gpui_kit::component::FocusableExt;
use gpui_kit::{
    base::{Align, POPUP_PRIORITY, Placement, Positioner, TextSelection},
    component::{
        button::ButtonCustomVariant,
        input::Escape,
        text::{RenderedText, TextViewState},
    },
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ops::Range,
    rc::Rc,
};

const QUOTE_LIMIT: usize = 2000;

fn reply_message(passage: &str, answer: &str) -> Option<String> {
    let answer = answer.trim();
    let passage = passage.trim();
    if passage.is_empty() || answer.is_empty() {
        return None;
    }
    let normalized = passage.replace("\r\n", "\n").replace('\r', "\n");
    let mut compact = String::new();
    let mut breaks = 0;
    for c in normalized.chars() {
        breaks = if c == '\n' { breaks + 1 } else { 0 };
        if breaks <= 2 {
            compact.push(c);
        }
    }
    let mut units = 0;
    let cut = compact.char_indices().find_map(|(i, c)| {
        units += c.len_utf16();
        (units > QUOTE_LIMIT).then_some(i)
    });
    if let Some(i) = cut {
        compact.truncate(i);
        compact.truncate(compact.trim_end().len());
        compact.push('…');
    }
    let quote = compact
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                ">".into()
            } else {
                format!("> {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    Some(format!("{quote}\n\n{answer}"))
}

#[derive(Default)]
struct Layout {
    bounds: Cell<Bounds<Pixels>>,
    documents: RefCell<BTreeMap<SharedString, Document>>,
}

struct Document {
    view: WeakEntity<TextViewState>,
    source: Option<SourceMap>,
}

#[derive(Clone)]
pub(super) struct SourceMap {
    pub clean: SharedString,
    pub rendered: SharedString,
    pub layout: Arc<fastvibe_app::presentation::pictures::PreviewLayout>,
}

/// The view and its measured bounds can be replaced by the virtual list while writing.
#[derive(Clone)]
pub(super) struct Region {
    pub(super) key: SharedString,
    layout: Rc<Layout>,
}

impl Region {
    pub(super) fn new(key: &str, w: &mut Window, cx: &mut Context<App>) -> Self {
        let key = SharedString::from(key.to_string());
        let layout = w
            .use_keyed_state(
                (ElementId::from(key.clone()), "reply-region"),
                cx,
                |_, _| Rc::new(Layout::default()),
            )
            .read(cx)
            .clone();
        Self { key, layout }
    }

    pub(super) fn register(
        &self,
        id: SharedString,
        view: &Entity<TextViewState>,
        source: Option<SourceMap>,
    ) {
        self.layout.documents.borrow_mut().insert(
            id,
            Document {
                view: view.downgrade(),
                source,
            },
        );
    }

    fn spans(&self, cx: &gpui_kit::App) -> BTreeMap<SharedString, Span> {
        self.layout
            .documents
            .borrow()
            .iter()
            .filter_map(|(id, entry)| {
                let doc = entry.view.upgrade()?;
                let doc = doc.read(cx);
                let range = doc.selected_source_range()?;
                let rendered = doc.rendered_text();
                let visible = rendered.range_for_source(range.clone());
                let (source, range) = match &entry.source {
                    Some(map) if map.rendered.as_ref() == rendered.source() => (
                        map.clean.as_ref(),
                        map.layout.original_offset(range.start)
                            ..map.layout.original_offset(range.end),
                    ),
                    Some(_) => return None,
                    None => (rendered.source(), range),
                };
                let source = source
                    .get(range.clone())
                    .filter(|s| !s.is_empty())?
                    .to_owned();
                Some((
                    id.clone(),
                    Span {
                        range,
                        source,
                        rendered,
                        visible,
                    },
                ))
            })
            .collect()
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Span {
    range: Range<usize>,
    source: String,
    rendered: RenderedText,
    visible: Option<Range<usize>>,
}

impl Span {
    pub(super) fn highlight(
        &self,
        doc: &RenderedText,
        mapping: Option<&SourceMap>,
    ) -> Option<Range<usize>> {
        // Resolving a project link can change Markdown offsets after a quote was selected.
        // If the visible document is identical, its selected byte range is still exact.
        if self.visible.is_some()
            && self.rendered.source() != doc.source()
            && self.rendered.as_str() == doc.as_str()
        {
            return self.visible.clone();
        }
        let (source, range) = match mapping {
            Some(map) if map.rendered.as_ref() == doc.source() => (
                map.clean.as_ref(),
                map.layout.rendered_range(self.range.clone()),
            ),
            Some(_) => return None,
            None => (doc.source(), self.range.clone()),
        };
        (source.get(self.range.clone()) == Some(self.source.as_str()))
            .then(|| doc.range_for_source(range))
            .flatten()
    }
}

#[derive(Clone)]
struct Passage {
    session: Uuid,
    key: SharedString,
    text: String,
    // Endpoints are relative to the source row so the popover follows it when it scrolls.
    start: Point<Pixels>,
    end: Point<Pixels>,
    spans: BTreeMap<SharedString, Span>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Closed,
    Selected,
    Writing,
}

pub(in crate::ui) struct PassageReply {
    passage: Option<Passage>,
    mode: Mode,
    dismissed: bool,
    editor: Entity<TextareaState>,
    panel_focus: FocusHandle,
    _events: Subscription,
    gesture: Option<(SharedString, Point<Pixels>)>,
    gesture_revision: u64,
    opener: Option<WeakFocusHandle>,
    error: Option<String>,
}

impl PassageReply {
    pub(in crate::ui) fn new(w: &mut Window, cx: &mut Context<App>) -> Self {
        let editor = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, 6)
                .placeholder("写下你的回复…")
        });
        let events = cx.subscribe_in(&editor, w, |app, input, event: &InputEvent, _, cx| {
            if app.passage_reply.mode != Mode::Writing || *input != app.passage_reply.editor {
                return;
            }
            if matches!(event, InputEvent::Change) {
                app.passage_reply.error = None;
                cx.notify();
            }
        });
        Self {
            passage: None,
            mode: Mode::Closed,
            dismissed: false,
            editor,
            panel_focus: cx.focus_handle(),
            _events: events,
            gesture: None,
            gesture_revision: 0,
            opener: None,
            error: None,
        }
    }

    pub(in crate::ui) fn reset(&mut self, w: &mut Window, cx: &mut Context<App>) {
        self.mode = Mode::Closed;
        self.passage = None;
        self.dismissed = false;
        self.clear_gesture();
        self.opener = None;
        self.error = None;
        if !self.editor.read(cx).value().is_empty() {
            self.editor.update(cx, |d, cx| d.set_value("", w, cx));
        }
    }

    pub(in crate::ui) fn clear_gesture(&mut self) {
        self.gesture = None;
        self.gesture_revision = self.gesture_revision.wrapping_add(1);
    }

    pub(super) fn highlight(&self, key: &SharedString, id: &str) -> Option<Span> {
        let p = self.passage.as_ref()?;
        (self.mode == Mode::Writing && p.key == *key)
            .then(|| p.spans.get(id).cloned())
            .flatten()
    }
}

fn visible_anchor(
    bounds: Bounds<Pixels>,
    a: Point<Pixels>,
    b: Point<Pixels>,
    viewport: Bounds<Pixels>,
) -> Option<Bounds<Pixels>> {
    let a = bounds.origin + a;
    let b = bounds.origin + b;
    let top = (a.y.min(b.y) - px(9.))
        .max(bounds.top())
        .max(viewport.top());
    let bottom = (a.y.max(b.y) + px(9.))
        .min(bounds.bottom())
        .min(viewport.bottom());
    if top >= bottom {
        return None;
    }
    let multiline = (a.y - b.y).abs() > px(22.);
    let left = if multiline {
        bounds.left()
    } else {
        a.x.min(b.x)
    }
    .max(bounds.left())
    .max(viewport.left());
    let right = if multiline {
        bounds.right()
    } else {
        a.x.max(b.x) + px(1.)
    }
    .min(bounds.right())
    .min(viewport.right());
    (left < right).then(|| Bounds::new(point(left, top), size(right - left, bottom - top)))
}

impl App {
    fn editing_passage(&self, cx: &Context<Self>) -> bool {
        self.passage_reply.mode == Mode::Writing
            && !self.passage_reply.editor.read(cx).value().trim().is_empty()
    }

    fn close_passage(
        &mut self,
        keep: bool,
        restore_focus: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reply = &mut self.passage_reply;
        reply.mode = Mode::Closed;
        reply.dismissed = keep;
        reply.error = None;
        if !keep {
            reply.passage = None;
            reply.editor.update(cx, |d, cx| d.set_value("", w, cx));
        }
        if let Some(focus) = reply.opener.take()
            && restore_focus
            && (reply.panel_focus.contains_focused(w, cx) || w.focused(cx).is_none())
        {
            focus
                .upgrade()
                .unwrap_or_else(|| self.draft.read(cx).focus_handle(cx))
                .focus(w, cx);
        }
        cx.notify();
    }

    fn start_passage(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.passage_reply.mode != Mode::Selected {
            return;
        }
        self.passage_reply.mode = Mode::Writing;
        self.passage_reply.opener = Some(
            w.focused(cx)
                .filter(|_| !self.passage_reply.panel_focus.contains_focused(w, cx))
                .unwrap_or_else(|| self.draft.read(cx).focus_handle(cx))
                .downgrade(),
        );
        self.passage_reply.editor.update(cx, |d, cx| d.focus(w, cx));
        cx.notify();
    }

    pub(in crate::ui) fn send_passage(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.passage_reply.passage.as_ref() else {
            return;
        };
        let session = p.session;
        if self.passage_reply.mode != Mode::Writing
            || Some(session) != self.controller.snapshot.active_session
        {
            return;
        }
        let Some(prompt) = reply_message(&p.text, &self.passage_reply.editor.read(cx).value())
        else {
            return;
        };
        if self.switch_in_progress_here() {
            self.passage_reply.error = Some("正在切换分支，请稍后发送".into());
            cx.notify();
            return;
        }
        match self.controller.repo.queue_text(session, &prompt) {
            Ok(_) => {
                self.close_passage(false, true, w, cx);
                TextSelection::clear(w, cx);
                self.advance_queue(session, w, cx);
                self.reload_pane(w, cx);
                self.catalog_changed(w, cx);
                self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
            }
            Err(e) => {
                self.passage_reply.error = Some(e.to_string());
                cx.notify();
            }
        }
    }

    fn settle_passage(
        &mut self,
        region: Region,
        start: Point<Pixels>,
        end: Point<Pixels>,
        extended: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.passage_reply.mode == Mode::Writing || self.page.is_some() {
            return;
        }
        let Some(session) = self.controller.snapshot.active_session else {
            return;
        };
        let text = TextSelection::selected_text(w, cx);
        let text = text.trim();
        if text.is_empty() {
            self.passage_reply.mode = Mode::Closed;
            self.passage_reply.dismissed = false;
            cx.notify();
            return;
        }
        let spans = region.spans(cx);
        // Shift-click and keyboard selection can extend a previous gesture.
        // Its original endpoint must belong to this message as well.
        if extended
            && !region
                .layout
                .documents
                .borrow()
                .values()
                .filter_map(|doc| doc.view.upgrade())
                .any(|doc| doc.read(cx).selected_text().trim() == text)
        {
            return;
        }
        let same = self.passage_reply.passage.as_ref().is_some_and(|p| {
            p.session == session && p.key == region.key && p.text == text && p.spans == spans
        });
        if same && self.passage_reply.dismissed {
            return;
        }
        self.passage_reply.dismissed = false;
        if !same {
            self.passage_reply
                .editor
                .update(cx, |d, cx| d.set_value("", w, cx));
        }
        self.passage_reply.passage = Some(Passage {
            session,
            key: region.key,
            text: text.into(),
            start,
            end,
            spans,
        });
        self.passage_reply.mode = Mode::Selected;
        self.passage_reply.error = None;
        cx.notify();
    }

    pub(in crate::ui) fn passage_controls(&self, main: Div, cx: &Context<Self>) -> Div {
        let dismiss = cx.listener(|app, _: &Escape, w, cx| {
            let reply = &app.passage_reply;
            if reply.mode == Mode::Closed
                || w.has_active_dialog(cx)
                || reply
                    .editor
                    .update(cx, |d, cx| d.marked_text_range(w, cx).is_some())
            {
                cx.propagate();
                return;
            }
            app.close_passage(true, true, w, cx);
            w.prevent_default();
            cx.stop_propagation();
        });
        main.capture_action(dismiss).capture_key_down(cx.listener(
            |app, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape"
                    && !e.is_held
                    && app.passage_reply.mode != Mode::Closed
                    && !w.has_active_dialog(cx)
                    && !app
                        .passage_reply
                        .editor
                        .update(cx, |d, cx| d.marked_text_range(w, cx).is_some())
                {
                    app.close_passage(true, true, w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
            },
        ))
    }

    pub(super) fn reply_surface(
        &self,
        region: Region,
        body: impl IntoElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let layout = region.layout.clone();
        let down = region.clone();
        let up = region.clone();
        let keys = region.clone();
        let popup = self.passage_popup(&region, cx);
        let tracked = self.passage_reply.mode != Mode::Closed
            && self
                .passage_reply
                .passage
                .as_ref()
                .is_some_and(|p| p.key == region.key);
        div()
            .w_full()
            .min_w_0()
            .on_children_prepainted(move |bounds, w, _| {
                if let Some(&b) = bounds.first()
                    && layout.bounds.replace(b) != b
                    && tracked
                {
                    w.request_animation_frame();
                }
            })
            .capture_any_mouse_down(cx.listener(move |app, e: &MouseDownEvent, w, cx| {
                if e.button != MouseButton::Left || app.editing_passage(cx) {
                    return;
                }
                if TextSelection::is_selectable_at(e.position, w, cx) {
                    app.passage_reply.dismissed = false;
                    app.passage_reply.gesture = Some((
                        down.key.clone(),
                        e.position - down.layout.bounds.get().origin,
                    ));
                }
            }))
            .capture_any_mouse_up(cx.listener(move |app, e: &MouseUpEvent, w, cx| {
                if e.button != MouseButton::Left {
                    return;
                }
                let Some((key, start)) = app.passage_reply.gesture.take() else {
                    return;
                };
                if key != up.key {
                    return;
                }
                let up = up.clone();
                let end = e.position - up.layout.bounds.get().origin;
                let owner = cx.weak_entity();
                let session = app.controller.snapshot.active_session;
                let revision = app.passage_reply.gesture_revision;
                let extended = e.modifiers.shift;
                w.on_next_frame(move |w, cx| {
                    let _ = owner.update(cx, |app, cx| {
                        if app.controller.snapshot.active_session == session
                            && app.passage_reply.gesture_revision == revision
                        {
                            app.settle_passage(up, start, end, extended, w, cx);
                        }
                    });
                });
            }))
            .on_key_up(cx.listener(move |app, e: &KeyUpEvent, w, cx| {
                let key = &e.keystroke;
                let selection_key = key.modifiers.shift
                    && matches!(
                        key.key.as_str(),
                        "left" | "right" | "up" | "down" | "home" | "end"
                    )
                    || key.key == "a" && (key.modifiers.platform || key.modifiers.control);
                if !selection_key || app.passage_reply.mode == Mode::Writing {
                    return;
                }
                let b = keys.layout.bounds.get();
                let point = point(b.size.width * 0.5, px(12.));
                app.settle_passage(keys.clone(), point, point, true, w, cx);
            }))
            .child(body)
            .children(popup)
            .into_any_element()
    }

    fn passage_popup(&self, region: &Region, cx: &Context<Self>) -> Option<AnyElement> {
        let reply = &self.passage_reply;
        let p = reply.passage.as_ref()?;
        if p.key != region.key
            || reply.mode == Mode::Closed
            || Some(p.session) != self.controller.snapshot.active_session
        {
            return None;
        }
        let viewport = self.navigator.transcript_bounds()?;
        let anchor = visible_anchor(region.layout.bounds.get(), p.start, p.end, viewport)?;
        let editing = reply.mode == Mode::Writing;
        let mut panel = div()
            .id("passage-reply-popup")
            .track_focus(&reply.panel_focus)
            .tab_stop(false)
            .occlude()
            .on_mouse_down_out(cx.listener(|app, _, w, cx| {
                if !app.editing_passage(cx) {
                    app.close_passage(false, false, w, cx);
                }
            }));
        if editing {
            let disabled =
                reply.editor.read(cx).value().trim().is_empty() || self.switch_in_progress_here();
            panel = panel
                .w(px(320.).min(viewport.size.width - px(12.)).max(px(1.)))
                .min_w_0()
                .rounded(px(12.))
                .bg(cx.theme().popover)
                .border_1()
                .border_color(cx.theme().border)
                .shadow(palette::card_shadow(cx))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .border_l_2()
                        .border_color(cx.theme().border)
                        .pl(px(10.))
                        .max_h(px(36.))
                        .overflow_hidden()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(cx.theme().muted_foreground)
                        .child(p.text.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.))
                        .child(
                            self.prompt_editor(
                                &reply.editor,
                                crate::ui::prompt_keys::Prompt::Passage,
                                cx,
                            )
                            .min_w_0()
                            .flex_1()
                            .child(
                                Textarea::new(&reply.editor)
                                    .appearance(false)
                                    .bordered(false)
                                    .aria_label("引用回复")
                                    .min_h(px(32.))
                                    .px_0()
                                    .py(px(5.))
                                    .text_size(px(14.))
                                    .line_height(px(20.)),
                            ),
                        )
                        .child(
                            composer::send_button("send-passage", "发送引用回复", !disabled, cx)
                                .tooltip(format!(
                                    "发送回复 · {}",
                                    self.controller.send_key().send_shortcut()
                                ))
                                .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                                .on_click(cx.listener(|app, _, w, cx| app.send_passage(w, cx))),
                        ),
                )
                .when_some(reply.error.clone(), |v, e| {
                    v.child(
                        div()
                            .text_size(px(12.))
                            .text_color(cx.theme().danger)
                            .child(e),
                    )
                });
        } else {
            let ink = cx.theme().foreground;
            let paper = cx.theme().background;
            let quote = p.text.clone();
            panel = panel
                .flex()
                .items_center()
                .p(px(2.))
                .rounded_full()
                .bg(ink)
                .shadow(palette::card_shadow(cx))
                .child(
                    Button::new("reply-to-passage")
                        .focus_ring(false)
                        .xsmall()
                        .compact()
                        .custom(
                            ButtonCustomVariant::new(cx)
                                .foreground(paper)
                                .hover(paper.opacity(0.16))
                                .active(paper.opacity(0.24)),
                        )
                        .rounded_full()
                        .h(tokens::CONTROL_XS)
                        .px(px(10.))
                        .tab_stop(true)
                        .accessibility_label("回复所选文字")
                        .child(
                            tokens::button_label("回复", tokens::TEXT_CAPTION)
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .on_click(cx.listener(|app, _, w, cx| app.start_passage(w, cx))),
                )
                .when(self.controller.can_ask_side(), |v| {
                    v.child(
                        Button::new("side-question-passage")
                            .focus_ring(false)
                            .xsmall()
                            .compact()
                            .rounded_full()
                            .h(tokens::CONTROL_XS)
                            .px(px(10.))
                            .custom(
                                ButtonCustomVariant::new(cx)
                                    .foreground(paper)
                                    .hover(paper.opacity(0.16))
                                    .active(paper.opacity(0.24)),
                            )
                            .accessibility_label("在侧聊中提问")
                            .child(tokens::button_label("在侧聊中提问", tokens::TEXT_CAPTION))
                            .on_click(cx.listener(move |app, _, w, cx| {
                                if app.open_side(Some(quote.clone()), w, cx) {
                                    app.close_passage(false, false, w, cx);
                                    TextSelection::clear(w, cx);
                                }
                            })),
                    )
                });
        }
        Some(
            deferred(
                Positioner::side(anchor)
                    .placement(Placement::Top)
                    .align(Align::Center)
                    .offset(px(6.))
                    .margin(px(6.))
                    .occlude()
                    .child(panel),
            )
            .with_priority(POPUP_PRIORITY)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, point, px, reply_message, size, visible_anchor};

    #[test]
    fn quoted_reply_preserves_paragraphs_and_answer_markdown() {
        assert_eq!(
            reply_message("  第一行\r\n\r\n\r\n第二行\r末行  ", "  **答复**\n下一段\n"),
            Some("> 第一行\n>\n> 第二行\n> 末行\n\n**答复**\n下一段".into()),
        );
        assert_eq!(reply_message("   ", "答复"), None);
        assert_eq!(reply_message("选中文字", "\t\n"), None);
    }

    #[test]
    fn quote_limit_counts_utf16_without_splitting_a_character_or_the_answer() {
        let full = "🦊".repeat(1000);
        let answer = "答".repeat(2100);
        assert_eq!(
            reply_message(&full, &answer),
            Some(format!("> {full}\n\n{answer}"))
        );
        let almost = "a".repeat(1999);
        assert_eq!(
            reply_message(&format!("{almost}🦊"), "ok"),
            Some(format!("> {almost}…\n\nok"))
        );
        assert_eq!(
            reply_message(&format!("{almost}  b"), "ok"),
            Some(format!("> {almost}…\n\nok"))
        );
    }

    #[test]
    fn selection_anchor_follows_its_message_and_intersects_the_viewport() {
        let viewport = Bounds::new(point(px(20.), px(60.)), size(px(280.), px(150.)));
        let row = |y| Bounds::new(point(px(10.), px(y)), size(px(400.), px(160.)));
        let a = point(px(30.), px(20.));
        let b = point(px(130.), px(20.));
        let line = visible_anchor(row(80.), a, b, viewport).unwrap();
        assert_eq!(line, visible_anchor(row(80.), b, a, viewport).unwrap());
        assert_eq!(line.left(), px(40.));
        assert_eq!(line.right(), px(140.) + px(1.));
        assert_eq!(visible_anchor(row(0.), a, b, viewport), None);
        assert_eq!(visible_anchor(row(260.), a, b, viewport), None);
        let restored = visible_anchor(row(90.), a, b, viewport).unwrap();
        assert!((restored.top() - line.top() - px(10.)).abs() < px(0.01));
        let end = point(px(150.), px(140.));
        let multiline = visible_anchor(row(0.), end, a, viewport).unwrap();
        assert_eq!(multiline.top(), viewport.top());
        assert_eq!(multiline.left(), viewport.left());
        assert_eq!(multiline.right(), viewport.right());
        assert!(multiline.bottom() < viewport.bottom());
    }
}
