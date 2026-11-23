use super::*;
use gpui_kit::{
    base::{Align, POPUP_PRIORITY, Placement, Positioner},
    component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp},
};

#[derive(Clone, Copy)]
enum Key {
    Up,
    Down,
    Confirm,
    Tab,
    Close,
}

impl App {
    pub(in crate::ui::composer) fn suggestions_visible(&self) -> bool {
        let s = &self.suggestions;
        !self.approval_picker.is_open()
            && self.add_menu.is_none()
            && s.dismissed.is_none()
            && s.trigger.is_some()
            && (!s.rows.is_empty()
                || s.trigger.as_ref().is_some_and(|t| t.query.is_empty())
                || s.loading()
                || s.matching.is_some()
                || s.error.is_some())
    }

    fn suggestion_key(&mut self, key: Key, w: &mut Window, cx: &mut Context<Self>) {
        if w.modifiers() != Modifiers::default()
            || !self.suggestions_visible()
            || self.live_trigger(w, cx).as_ref() != self.suggestions.trigger.as_ref()
        {
            cx.propagate();
            return;
        }
        let len = self.suggestions.rows.len();
        match key {
            Key::Close => {
                self.suggestions.dismissed = self
                    .suggestions
                    .trigger
                    .as_ref()
                    .map(|t| (t.kind, t.range.start));
            }
            Key::Up | Key::Down if len > 0 => {
                let s = &mut self.suggestions;
                s.active = if matches!(key, Key::Up) {
                    (s.active + len - 1) % len
                } else {
                    (s.active + 1) % len
                };
                s.scroll.scroll_to_item(s.active);
            }
            Key::Confirm | Key::Tab if len > 0 => {
                let k = self.suggestions.rows[self.suggestions.active].key.clone();
                if !self.use_suggestion(&k, matches!(key, Key::Tab), w, cx) {
                    cx.propagate();
                    return;
                }
            }
            _ => {
                cx.propagate();
                return;
            }
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    pub(in crate::ui::composer) fn suggestion_controls(
        &self,
        editor: Div,
        width: Pixels,
        cx: &Context<Self>,
    ) -> Div {
        let anchor = self.composer_bounds.clone();
        div()
            .on_children_prepainted(move |bounds, w, _| {
                if let Some(&card) = bounds.first() {
                    let next = super::super::ComposerBounds {
                        card,
                        frame: w.content_mask().bounds,
                    };
                    if anchor.replace(next) != next {
                        w.request_animation_frame();
                    }
                }
            })
            .w_full()
            .capture_action(
                cx.listener(|app, _: &MoveUp, w, cx| app.suggestion_key(Key::Up, w, cx)),
            )
            .capture_action(
                cx.listener(|app, _: &MoveDown, w, cx| app.suggestion_key(Key::Down, w, cx)),
            )
            .capture_action(
                cx.listener(|app, _: &Escape, w, cx| app.suggestion_key(Key::Close, w, cx)),
            )
            .capture_action(
                cx.listener(|app, _: &Enter, w, cx| app.suggestion_key(Key::Confirm, w, cx)),
            )
            .capture_action(
                cx.listener(|app, _: &IndentInline, w, cx| app.suggestion_key(Key::Tab, w, cx)),
            )
            .child(editor)
            .child(super::super::chips::Overlays(cx.weak_entity()))
            .children(self.suggestion_panel(width, cx))
    }

    fn suggestion_panel(&self, width: Pixels, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.suggestions_visible() {
            return None;
        }
        let s = &self.suggestions;
        let t = s.trigger.as_ref()?;
        let editor = self.draft.read(cx);
        let input = editor.input_bounds();
        if input.size.width <= px(0.) {
            return None;
        }
        let mention = t.kind == Kind::Mention;
        let mut anchor = self.composer_bounds.get().card;
        if anchor.size.width <= px(0.) {
            anchor = input;
        }
        if mention && let Some(b) = editor.range_to_bounds(&(t.range.start..t.range.start)) {
            anchor.origin.x = b.origin.x;
        }

        let mut list = div()
            .id("composer-suggestion-rows")
            .max_h(px(240.))
            .overflow_y_scroll()
            .track_scroll(&s.scroll)
            .p(px(5.));
        for (i, row) in s.rows.iter().enumerate() {
            let name = row.key.clone();
            let label = if mention {
                name.clone()
            } else {
                format!("/{name}")
            };
            let icon = if !mention {
                "icons/hugeicons/command.svg"
            } else if name.ends_with('/') {
                "icons/hugeicons/folder.svg"
            } else {
                "icons/hugeicons/file-code.svg"
            };
            let current = i == s.active;
            let bg = cx.theme().accent;
            let style = HighlightStyle {
                font_weight: Some(FontWeight::SEMIBOLD),
                color: Some(cx.theme().foreground),
                ..Default::default()
            };
            let label = StyledText::new(label)
                .with_highlights(row.highlights.iter().cloned().map(|r| (r, style)));
            list = list.child(
                div()
                    .id(("composer-suggestion", i))
                    .flex()
                    .items_center()
                    .w_full()
                    .h(px(30.))
                    .px(px(8.))
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(bg))
                    .when(current, |s| s.bg(bg))
                    .on_mouse_move(cx.listener(move |app, _, _, cx| {
                        if i < app.suggestions.rows.len() && app.suggestions.active != i {
                            app.suggestions.active = i;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |app, _, w, cx| {
                        app.use_suggestion(&name, false, w, cx);
                    }))
                    .child(
                        app_icon(icon)
                            .size(crate::ui::tokens::ICON_MD)
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(div().min_w_0().truncate().text_size(px(13.)).child(label))
                    .when(!row.detail.is_empty(), |b| {
                        b.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(cx.theme().muted_foreground)
                                .child(row.detail.clone()),
                        )
                    }),
            );
        }
        let heading = if mention {
            if t.query.is_empty() && !s.rows.is_empty() {
                "最近使用的文件"
            } else {
                "项目文件"
            }
        } else {
            "斜杠命令"
        };
        let empty = if s.loading() || s.matching.is_some() {
            "正在读取…".into()
        } else if let Some(err) = &s.error {
            err.clone()
        } else if mention {
            format!(
                "输入文件名搜索 · {} 个文件",
                s.files.as_ref().map_or(0, |f| f.files.len())
            )
        } else {
            "当前没有可用命令".into()
        };
        let footer = if mention {
            "↑ ↓ 选择　↵ 引用　Tab 补全　Esc 关闭"
        } else {
            "↑ ↓ 选择　↵ 插入　Esc 关闭"
        };
        let card = div()
            .flex()
            .flex_col()
            .w(width.min(px(if mention { 340. } else { 540. })))
            .max_h(px(320.))
            .rounded(px(12.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow(palette::card_shadow(cx))
            .overflow_hidden()
            .child(
                div()
                    .px(px(12.))
                    .pt(px(8.))
                    .pb(px(3.))
                    .text_size(px(11.))
                    .text_color(cx.theme().muted_foreground)
                    .child(heading),
            )
            .when(s.rows.is_empty(), |b| {
                b.child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .text_size(px(12.))
                        .text_color(cx.theme().muted_foreground)
                        .child(empty),
                )
            })
            .when(!s.rows.is_empty(), |b| b.child(list))
            .child(
                div()
                    .px(px(12.))
                    .py(px(6.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_size(px(11.))
                    .text_color(cx.theme().muted_foreground)
                    .child(footer),
            );
        let pos = Positioner::side(anchor)
            .placement(Placement::Top)
            .align(Align::Start)
            .offset(px(6.))
            .margin(px(12.))
            .occlude()
            .child(card);
        Some(
            deferred(pos)
                .with_priority(POPUP_PRIORITY)
                .into_any_element(),
        )
    }
}
