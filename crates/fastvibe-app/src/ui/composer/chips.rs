//! Native inline references share their appearance and destinations with sent prompts.
use super::*;
use crate::ui::prompt_chips::{Chip, Target};
use fastvibe_core::{attachment::AttachmentKind, worktree::browser};
use gpui_kit::component::FocusableExt;
use gpui_kit::{
    base::{Align, POPUP_PRIORITY, Placement, Positioner},
    component::input::{
        InlineToken, InlineTokenClickEvent, InlineTokenHoverEvent, InlineTokenSpan,
    },
};
use std::{ops::Range, sync::Arc};

#[cfg(test)]
mod tests;
mod typing;

#[derive(Default)]
pub(in crate::ui) struct DraftChips {
    typed: typing::Typed,
    hover: Option<Hover>,
    pasted: Option<Pasted>,
}

struct Hover {
    token: InlineToken,
    range: Range<usize>,
    chip: Chip,
    ready: bool,
    preview: Option<Excerpt>,
    _task: Task<()>,
}

struct Pasted {
    range: Range<usize>,
    token: InlineToken,
    text: SharedString,
    _timer: Task<()>,
}

fn link_at<'a>(
    range: &Range<usize>,
    token: &InlineToken,
    text: &'a str,
    spans: &[InlineTokenSpan],
) -> Option<&'a str> {
    let raw = text.get(range.clone())?;
    (raw == token.text().as_ref()
        && spans
            .iter()
            .any(|s| s.range() == *range && s.token() == token))
    .then_some(raw)
}

impl DraftChips {
    pub(in crate::ui) fn edited(&mut self, text: &str) {
        self.hover = None;
        if self
            .pasted
            .as_ref()
            .is_some_and(|p| p.text.as_ref() != text)
        {
            self.pasted = None;
        }
    }
}

impl App {
    fn editor_chip(&self, token: &InlineToken) -> Option<Chip> {
        Chip::from_editor(
            token,
            self.working_directory(),
            self.controller
                .active()
                .map_or(&[], |s| s.draft_attachments.as_slice()),
        )
    }

    fn chip_image(&self, chip: &Chip) -> Option<Arc<Image>> {
        match &chip.target {
            Target::Attachment(a) if a.kind == AttachmentKind::Image => self.attachment_image(a.id),
            _ => None,
        }
    }

    pub(super) fn chip_editor(&self, cx: &Context<Self>) -> Textarea {
        let owner = cx.weak_entity();
        let current = self.draft.entity_id();
        Textarea::new(&self.draft)
            .token(move |token, _, cx| {
                if let Some(app) = owner.upgrade() {
                    let app = app.read(cx);
                    if let Some(chip) = app.editor_chip(token.token()) {
                        let pasted =
                            app.draft_chips.pasted.as_ref().is_some_and(|p| {
                                p.range == token.range() && &p.token == token.token()
                            });
                        return chip.face(
                            false,
                            token.is_selected() || pasted,
                            token.available_width(),
                            app.chip_image(&chip),
                            cx,
                        );
                    }
                }
                div().child(token.token().text().clone())
            })
            .on_token_click(cx.listener(move |app, e: &InlineTokenClickEvent, w, cx| {
                if current != app.draft.entity_id()
                    || !app
                        .draft
                        .read(cx)
                        .tokens()
                        .iter()
                        .any(|span| span.range() == e.range() && span.token() == e.token())
                {
                    return;
                }
                if let Some(chip) = app.editor_chip(e.token()) {
                    app.draft_chips.hover = None;
                    match chip.target {
                        Target::Command(_) => app.draft.update(cx, |d, cx| {
                            d.set_selected_range(e.range(), cx);
                            d.replace(chip.raw, w, cx);
                            d.focus(w, cx);
                        }),
                        Target::Attachment(a) => {
                            app.open_attachment_at(&a, None, chip.lines, w, cx)
                        }
                        Target::Project {
                            root,
                            path,
                            folder: false,
                        } => app.show_mentioned_file(&root, Path::new(&path), chip.lines, cx),
                        Target::Url { href, .. } => cx.open_url(&href),
                        _ => {}
                    }
                    cx.notify();
                }
            }))
            .on_token_hover(cx.listener(move |app, event, w, cx| {
                if current == app.draft.entity_id() {
                    app.hover_chip(event, w, cx);
                }
            }))
    }

    fn hover_chip(&mut self, event: &InlineTokenHoverEvent, w: &Window, cx: &mut Context<Self>) {
        let token = event.token();
        let range = event.range();
        if !event.is_hovered() {
            if self
                .draft_chips
                .hover
                .as_ref()
                .is_some_and(|h| h.token == *token && h.range == range)
            {
                self.draft_chips.hover = None;
                cx.notify();
            }
            return;
        }
        let immediate = self.draft_chips.hover.take().is_some_and(|h| h.ready);
        let Some(chip) = self.editor_chip(token) else {
            return;
        };
        if matches!(chip.target, Target::Command(_)) {
            cx.notify();
            return;
        }
        let file = match &chip.target {
            Target::Project {
                root,
                path,
                folder: false,
            } => Some((root.clone(), PathBuf::from(path))),
            Target::Attachment(a) if a.kind == AttachmentKind::File => self
                .working_directory()
                .and_then(|r| Some((r.to_owned(), a.relative_path(r)?.to_owned()))),
            _ => None,
        };
        let lines = chip.lines;
        let anchor = self
            .draft
            .read(cx)
            .range_to_bounds(&range)
            .unwrap_or(self.composer_bounds.get().card);
        let room = anchor.top().max(w.viewport_size().height - anchor.bottom());
        let visible_rows = (logical_width(room - px(90.)) / 18.).max(1.) as usize;
        let (expected_token, expected_range) = (token.clone(), range.clone());
        let task = cx.spawn(async move |weak, cx| {
            let current = |h: &&mut Hover| h.token == expected_token && h.range == expected_range;
            if !immediate {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
            }
            let _ = weak.update(cx, |app, cx| {
                if let Some(h) = app.draft_chips.hover.as_mut().filter(current) {
                    h.ready = true;
                    cx.notify();
                }
            });
            if let Some((root, path)) = file {
                let preview = cx
                    .background_executor()
                    .spawn(async move {
                        let browser::Preview::Text { value, .. } =
                            browser::file(&root, &path).ok()?
                        else {
                            return None;
                        };
                        Some(preview_lines(&value, lines, visible_rows))
                    })
                    .await;
                let _ = weak.update(cx, |app, cx| {
                    if let Some(h) = app.draft_chips.hover.as_mut().filter(current) {
                        h.preview = preview;
                        cx.notify();
                    }
                });
            }
        });
        self.draft_chips.hover = Some(Hover {
            token: token.clone(),
            range,
            chip,
            ready: immediate,
            preview: None,
            _task: task,
        });
        cx.notify();
    }

    pub(super) fn paste_link(&mut self, raw: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(chip) = Chip::pasted_url(raw) else {
            self.draft_chips
                .expect_paste(self.draft.read(cx).selected_range().start, raw);
            return false;
        };
        let token = chip.editor_token(None);
        let result = self.draft.update(cx, |d, cx| {
            let start = d.selected_range().start;
            d.replace_with_token(token.clone(), w, cx).ok()?;
            Some((start..start + raw.len(), d.value()))
        });
        let Some((range, text)) = result else {
            return false;
        };
        let timer = cx.spawn(async |weak, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = weak.update(cx, |app, cx| {
                app.draft_chips.pasted = None;
                cx.notify();
            });
        });
        self.draft_chips.hover = None;
        self.draft_chips.pasted = Some(Pasted {
            text,
            range,
            token,
            _timer: timer,
        });
        cx.notify();
        true
    }

    fn keep_link(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(pasted) = self.draft_chips.pasted.take() else {
            return false;
        };
        let kept = self.draft.update(cx, |d, cx| {
            let text = d.value();
            let Some(raw) = link_at(&pasted.range, &pasted.token, &text, d.tokens())
                .filter(|_| text == pasted.text)
            else {
                return false;
            };
            let selection = d.selected_range();
            let reversed = d.is_selection_reversed();
            d.set_selected_range(pasted.range.clone(), cx);
            d.replace(raw.to_owned(), w, cx);
            d.set_selected_range_with_direction(selection, reversed, cx);
            d.focus(w, cx);
            true
        });
        if kept {
            self.draft_chips
                .typed
                .keep_plain(pasted.range.start, pasted.token);
        }
        kept
    }

    pub(super) fn keep_link_shortcut(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = e.keystroke.modifiers;
        let primary = if cx.platform_info().is_mac() {
            m.platform && !m.control
        } else {
            m.control && !m.platform
        };
        if primary
            && m.shift
            && !m.alt
            && e.keystroke.key.eq_ignore_ascii_case("v")
            && self.draft.read(cx).focus_handle(cx).is_focused(w)
            && self.keep_link(w, cx)
        {
            w.prevent_default();
            cx.stop_propagation();
            cx.notify();
        }
    }
}

struct Excerpt {
    lines: Vec<(usize, String)>,
    more: bool,
}

fn preview_lines(text: &str, lines: Option<(usize, usize)>, visible: usize) -> Excerpt {
    let first = lines.map_or(1, |(n, _)| n.saturating_sub(1).max(1));
    let count = lines.map_or(6, |(_, last)| last.saturating_sub(first).saturating_add(1));
    let mut source = text.split('\n').enumerate().skip(first - 1).take(count);
    let lines = source
        .by_ref()
        .take(visible)
        .map(|(i, line)| {
            (
                i + 1,
                line.trim_end_matches('\r').chars().take(240).collect(),
            )
        })
        .collect();
    Excerpt {
        lines,
        more: source.next().is_some(),
    }
}

#[derive(IntoElement)]
pub(super) struct Overlays(pub WeakEntity<App>);

impl RenderOnce for Overlays {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let Some(entity) = self.0.upgrade() else {
            return Empty.into_any_element();
        };
        let app = entity.read(cx);
        let editor = app.draft.read(cx);
        let composer = app.composer_bounds.get().card;
        if composer.size.width <= px(0.) || app.suggestions_visible() {
            return Empty.into_any_element();
        }
        let focused = editor.focus_handle(cx).is_focused(w);
        let (anchor, gap, body, interactive) = if let Some(p) = &app.draft_chips.pasted
            && editor.value() == p.text
            && link_at(&p.range, &p.token, &p.text, editor.tokens()).is_some()
        {
            let owner = self.0.clone();
            let shortcut = if cx.platform_info().is_mac() {
                "⌘⇧V"
            } else {
                "Ctrl+Shift+V"
            };
            let body = div()
                .flex()
                .items_center()
                .gap(px(10.))
                .pl(px(10.))
                .pr(px(6.))
                .py(px(6.))
                .rounded(px(6.))
                .bg(cx.theme().foreground)
                .text_color(cx.theme().background)
                .text_size(px(12.))
                .child("已粘贴为链接")
                .child(
                    Button::new("keep-pasted-url")
                        .focus_ring(false)
                        .ghost()
                        .compact()
                        .h(px(22.))
                        .px(px(7.))
                        .rounded(px(6.))
                        .bg(cx.theme().background.opacity(0.12))
                        .text_color(cx.theme().background)
                        .label(format!("保留为文本  {shortcut}"))
                        .on_click(move |_, w, cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.keep_link(w, cx);
                                cx.notify();
                            });
                        }),
                );
            (
                editor.range_to_bounds(&p.range).unwrap_or(composer),
                4.,
                body,
                true,
            )
        } else if let Some(h) = &app.draft_chips.hover
            && h.ready
            && editor
                .tokens()
                .iter()
                .any(|t| t.range() == h.range && t.token() == &h.token)
        {
            let Some(anchor) = editor.range_to_bounds(&h.range) else {
                return Empty.into_any_element();
            };
            (
                anchor,
                8.,
                hover_preview(app, h, composer.size.width, cx),
                false,
            )
        } else if focused
            && !app.approval_picker.is_open()
            && app.add_menu.is_none()
            && app.model_panel.is_none()
            && app.branch_panel.is_none()
            && editor.text().chars().next() == Some('/')
        {
            let text = editor.value();
            let cmds = app.known_commands();
            let Some(command) = crate::ui::prompt_chips::leading_command(&text, &cmds) else {
                return Empty.into_any_element();
            };
            let name = &command.name;
            let agent = app.picker_harness().label().to_owned();
            let hint = if command.hint.is_empty() {
                agent
            } else {
                format!("{agent} · {}", command.hint)
            };
            let body = surface(cx)
                .w(composer.size.width)
                .px(px(10.))
                .py(px(7.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().info)
                        .child(format!("/{name}")),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(command.description.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(hint),
                );
            (composer, 4., body, false)
        } else {
            return Empty.into_any_element();
        };
        let pos = Positioner::side(anchor)
            .placement(Placement::Top)
            .align(Align::Start)
            .offset(px(gap))
            .margin(px(8.))
            .when(interactive, |p| p.occlude())
            .child(body);
        deferred(pos)
            .with_priority(POPUP_PRIORITY)
            .into_any_element()
    }
}

fn surface(cx: &gpui_kit::App) -> Div {
    div()
        .rounded(px(8.))
        .bg(cx.theme().popover)
        .border(px(0.5))
        .border_color(cx.theme().border)
        .shadow(palette::card_shadow(cx))
        .text_color(cx.theme().foreground)
}

fn hover_preview(app: &App, h: &Hover, width: Pixels, cx: &gpui_kit::App) -> Div {
    let muted = cx.theme().muted_foreground;
    let mut box_ = surface(cx)
        .max_w(width)
        .flex()
        .flex_col()
        .gap(px(7.))
        .p(px(10.))
        .text_size(px(12.));
    let caption = |s: String| {
        div()
            .min_w_0()
            .truncate()
            .text_size(px(11.))
            .text_color(muted)
            .child(s)
    };
    let (path, folder) = match &h.chip.target {
        Target::Attachment(a) if a.kind == AttachmentKind::Image => {
            let size = a
                .size
                .map(crate::ui::attachments::file_size)
                .unwrap_or_default();
            return box_
                .p(px(8.))
                .w(px(280.))
                .child(
                    div()
                        .w_full()
                        .h(px(150.))
                        .rounded(px(6.))
                        .overflow_hidden()
                        .bg(cx.theme().secondary)
                        .when_some(app.chip_image(&h.chip), |b, image| {
                            b.child(img(image).size_full().object_fit(ObjectFit::Cover))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.))
                        .child(caption(a.name.clone()))
                        .child(caption(size)),
                );
        }
        Target::Attachment(a) => (
            app.working_directory()
                .and_then(|r| a.relative_path(r))
                .unwrap_or_else(|| Path::new(&a.name))
                .display()
                .to_string(),
            a.kind == AttachmentKind::Directory,
        ),
        Target::Project { path, folder, .. } => (path.clone(), *folder),
        Target::Url { host, tail, .. } => {
            return box_
                .w(px(300.))
                .p(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(
                            app_icon("icons/hugeicons/globe.svg")
                                .size(px(14.))
                                .text_color(muted),
                        )
                        .child(div().truncate().child(format!("{host}{tail}"))),
                )
                .child(h.chip.raw.clone())
                .child(caption("在系统浏览器中打开 · 作为链接发送".into()));
        }
        Target::Command(_) => return box_,
    };
    box_ = box_.w(px(if folder { 300. } else { 340. })).child(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                app_icon(if folder {
                    "icons/hugeicons/folder.svg"
                } else {
                    "icons/hugeicons/file.svg"
                })
                .size(px(14.))
                .text_color(muted),
            )
            .child(
                caption(path)
                    .flex_1()
                    .font_family(cx.theme().mono_font_family.clone()),
            )
            .when_some(h.chip.lines, |d, (a, b)| {
                d.child(caption(if a == b {
                    format!("第 {a} 行")
                } else {
                    format!("第 {a}–{b} 行")
                }))
            }),
    );
    if let Some(excerpt) = &h.preview
        && !excerpt.lines.is_empty()
    {
        let mut code = div()
            .flex()
            .flex_col()
            .rounded(px(5.))
            .overflow_hidden()
            .bg(cx.theme().secondary)
            .py(px(8.))
            .text_size(px(11.))
            .line_height(px(18.))
            .font_family(cx.theme().mono_font_family.clone());
        for (n, line) in &excerpt.lines {
            code = code.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .when(
                        h.chip.lines.is_some_and(|(a, b)| (a..=b).contains(n)),
                        |r| r.bg(cx.theme().info.opacity(0.1)),
                    )
                    .child(
                        div()
                            .min_w(px(16.))
                            .flex_shrink_0()
                            .text_right()
                            .text_color(muted)
                            .child(n.to_string()),
                    )
                    .child(div().truncate().child(line.clone())),
            );
        }
        box_ = box_.child(code);
    }
    box_.child(caption(if h.preview.as_ref().is_some_and(|p| p.more) {
        "点击打开，查看完整行范围".into()
    } else if folder {
        "作为目录路径发送".into()
    } else {
        "点击打开 · 退格移除".into()
    }))
}
