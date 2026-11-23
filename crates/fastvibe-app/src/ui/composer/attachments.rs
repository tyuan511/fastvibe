//! Native picker, paste, file drop, and draft attachment tiles.
use super::*;
use crate::ui::attachments::file_size;
use fastvibe_core::attachment::{Attachment, AttachmentKind, MAX_DRAFT_ATTACHMENTS};
use gpui_kit::component::FocusableExt;
use std::{rc::Rc, sync::Arc};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pick {
    Files,
    Folders,
    References,
}

impl App {
    pub(in crate::ui) fn choose_attachment_files(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.attachment_limit_reached() {
            self.dismiss_add_menu(window, cx);
            self.pick_attachments(Pick::Files, window, cx);
        }
    }

    pub(super) fn pick_attachments(
        &mut self,
        choice: Pick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.draft.clone();
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: choice != Pick::Folders,
            directories: choice != Pick::Files,
            multiple: true,
            prompt: Some(
                match choice {
                    Pick::Files => "添加文件",
                    Pick::Folders => "添加文件夹",
                    Pick::References => "引用文件或文件夹路径",
                }
                .into(),
            ),
        });
        cx.spawn_in(window, async move |weak, cx| {
            let paths = selection.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                if this.draft != draft {
                    return;
                }
                match paths {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => {
                        if choice != Pick::References {
                            this.attach_paths(paths, window, cx);
                            return;
                        }
                        let Some(id) = this.ensure_composer_session(window, cx) else {
                            return;
                        };
                        let references = paths
                            .iter()
                            .map(|path| {
                                serde_json::Value::String(path.to_string_lossy().into_owned())
                                    .to_string()
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                        this.draft.update(cx, |draft, cx| {
                            draft.insert(format!(" {references} "), window, cx);
                            draft.focus(window, cx);
                        });
                        if let Err(error) = this
                            .controller
                            .save_draft(id, this.draft.read(cx).value().to_string())
                        {
                            this.report(error, window, cx);
                        }
                        cx.notify();
                    }
                    Ok(Err(error)) => this.report(error, window, cx),
                    Err(error) => this.report(error, window, cx),
                    _ => {}
                }
            });
        })
        .detach();
    }

    pub(super) fn paste_attachments(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match attachment_paste(item) {
            Paste::Paths(paths) => self.attach_paths(paths, window, cx),
            Paste::Images(images) => {
                for image in images {
                    self.attach_clipboard_image(image.clone(), window, cx);
                }
            }
            Paste::Text(text) => self.attach_clipboard_text(text, window, cx),
            Paste::Inline => {
                return item
                    .text()
                    .is_some_and(|text| self.paste_link(&text, window, cx));
            }
        }
        true
    }

    pub(in crate::ui) fn composer_drop_target(&self, pane: Div, cx: &Context<Self>) -> Div {
        // A transparent, non-occluding hitbox lets the editor keep handling
        // normal clicks and lets GPUI reveal the target for OS file drags only.
        let accent = cx.theme().ring;
        let overlay = div()
            .absolute()
            .inset_0()
            .opacity(0.)
            .drag_over::<ExternalPaths>(|style, _, _, _| style.opacity(1.))
            .p(px(18.))
            .bg(cx.theme().background)
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .rounded(px(14.))
                    .border(px(1.5))
                    .border_dashed()
                    .border_color(accent)
                    .bg(palette::tint(accent, 0.06))
                    .text_color(accent)
                    .child(app_icon("icons/hugeicons/folder-open.svg").size(px(20.)))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(13.))
                            .child("松开以添加附件"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("每条消息最多可添加 {MAX_DRAFT_ATTACHMENTS} 个附件")),
                    ),
            )
            .on_drop(cx.listener(|app, paths: &ExternalPaths, window, cx| {
                cx.stop_propagation();
                app.attach_paths(paths.paths().to_vec(), window, cx);
            }));
        pane.relative().child(overlay)
    }

    pub(super) fn attachment_strip(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let cwd = self.working_directory();
        let tokens = self.draft.read(cx).tokens();
        let mut tiles: Vec<_> = self
            .controller
            .active()
            .into_iter()
            .flat_map(|session| &session.draft_attachments)
            .filter(|a| {
                !tokens
                    .iter()
                    .any(|s| super::super::prompt_chips::Chip::references(s.token(), cwd, a))
            })
            .map(|a| Tile::Ready(a.clone(), self.attachment_image(a.id)))
            .collect();
        tiles.extend(
            self.pending_attachments()
                .into_iter()
                .map(|(id, name)| Tile::Pending(id, name, self.pending_attachment_error(id))),
        );
        (!tiles.is_empty()).then(|| AttachmentStrip {
            app: cx.weak_entity(),
            tiles,
            max_height: (self.pane_height() * 0.25).clamp(px(48.), px(232.)),
        })
    }
}

enum Paste<'a> {
    Paths(Vec<PathBuf>),
    Images(Vec<&'a Image>),
    Text(String),
    Inline,
}

fn attachment_paste(item: &ClipboardItem) -> Paste<'_> {
    let mut paths = Vec::new();
    let mut images = Vec::new();
    for entry in item.entries() {
        match entry {
            ClipboardEntry::ExternalPaths(files) => paths.extend_from_slice(files.paths()),
            ClipboardEntry::Image(image) => images.push(image),
            ClipboardEntry::String(_) => {}
        }
    }
    if !paths.is_empty() {
        return Paste::Paths(paths);
    }
    let text = item.text().unwrap_or_default();
    if !images.is_empty() && !text.contains(['\n', '\r', '\t']) {
        return Paste::Images(images);
    }
    if text.encode_utf16().nth(10_000).is_some() {
        return Paste::Text(text);
    }
    Paste::Inline
}

enum Tile {
    Ready(Attachment, Option<Arc<Image>>),
    Pending(Uuid, String, Option<String>),
}

impl Tile {
    fn id(&self) -> Uuid {
        match self {
            Self::Ready(a, _) => a.id,
            Self::Pending(id, ..) => *id,
        }
    }
    fn name(&self) -> &str {
        match self {
            Self::Ready(a, _) => &a.name,
            Self::Pending(_, name, _) => name,
        }
    }
}

#[derive(IntoElement)]
struct AttachmentStrip {
    app: WeakEntity<App>,
    tiles: Vec<Tile>,
    max_height: Pixels,
}

impl RenderOnce for AttachmentStrip {
    fn render(self, window: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let focus: Rc<Vec<_>> = Rc::new(
            self.tiles
                .iter()
                .map(|tile| {
                    window
                        .use_keyed_state(
                            SharedString::from(format!("attachment-focus-{}", tile.id())),
                            cx,
                            |_, cx| cx.focus_handle(),
                        )
                        .read(cx)
                        .clone()
                })
                .collect(),
        );
        let mut strip = div()
            .id("draft-attachment-list")
            .w_full()
            .max_h(self.max_height)
            .overflow_y_scroll()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(8.))
            .pt(px(2.))
            .pb(px(6.))
            .px(px(4.))
            .role(accesskit::Role::Group)
            .aria_label("草稿附件");
        for (index, tile) in self.tiles.into_iter().enumerate() {
            let id = tile.id();
            let name = tile.name().to_owned();
            let group = SharedString::from(format!("draft-attachment-{id}"));
            let pending = matches!(tile, Tile::Pending(..));
            let failed = matches!(tile, Tile::Pending(_, _, Some(_)));
            let color = if failed {
                cx.theme().danger
            } else {
                cx.theme().muted_foreground
            };
            let app = self.app.clone();
            let remove = move |window: &mut Window, cx: &mut gpui_kit::App| {
                let _ = app.update(cx, |app, cx| {
                    if pending {
                        app.cancel_pending_attachment(id, cx)
                    } else {
                        app.remove_attachment(id, window, cx)
                    }
                });
            };
            let mut row = div()
                .id(group.clone())
                .group(group.clone())
                .relative()
                .track_focus(&focus[index])
                .tab_index(0)
                .role(accesskit::Role::Button)
                .aria_label(format!(
                    "{name}，{}",
                    if failed {
                        "无法添加"
                    } else if pending {
                        "正在读取"
                    } else {
                        "预览附件"
                    }
                ))
                .rounded(px(16.))
                .flex()
                .items_center()
                .min_w_0()
                .flex_shrink_0();
            let move_focus = focus.clone();
            let delete = remove.clone();
            let draft_target = self.app.clone();
            row = row.on_key_down(move |event, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let next = match event.keystroke.key.as_str() {
                    "left" => index.saturating_sub(1),
                    "right" => (index + 1).min(move_focus.len() - 1),
                    "home" => 0,
                    "end" => move_focus.len() - 1,
                    "backspace" | "delete" => {
                        if move_focus.len() > 1 {
                            move_focus[if index + 1 == move_focus.len() {
                                index - 1
                            } else {
                                index + 1
                            }]
                            .focus(window, cx);
                        } else {
                            let _ = draft_target.update(cx, |app, cx| {
                                app.draft.update(cx, |draft, cx| draft.focus(window, cx));
                            });
                        }
                        delete(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    _ => return,
                };
                move_focus[next].focus(window, cx);
                cx.stop_propagation();
            });
            let mut remove_button =
                Button::new(SharedString::from(format!("remove-attachment-{id}")))
                    .focus_ring(false)
                    .ghost()
                    .compact()
                    .small()
                    .size(px(20.))
                    .p_0()
                    .rounded(px(4.))
                    .accessibility_label(format!("移除 {name}"))
                    .tooltip(format!("移除 {name}"))
                    .child(app_icon("icons/hugeicons/close.svg").size(px(12.)))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        remove(window, cx);
                    });
            let (detail, icon) = match &tile {
                Tile::Ready(a, _) => {
                    let (kind, icon) = match a.kind {
                        AttachmentKind::Image => ("图片", "icons/hugeicons/image.svg"),
                        AttachmentKind::Directory => ("文件夹", "icons/hugeicons/folder.svg"),
                        AttachmentKind::Text => ("文本", "icons/hugeicons/file-edit.svg"),
                        AttachmentKind::File => ("文件", "icons/hugeicons/file-code.svg"),
                    };
                    (
                        a.size
                            .filter(|_| a.kind != AttachmentKind::Directory)
                            .map_or_else(|| kind.to_owned(), file_size),
                        icon,
                    )
                }
                Tile::Pending(_, _, Some(error)) => {
                    (format!("无法添加 · {error}"), "icons/hugeicons/close.svg")
                }
                Tile::Pending(_, _, None) => ("正在读取…".into(), "icons/hugeicons/file-code.svg"),
            };
            let tooltip = format!("{name} · {detail}");
            row = row.tooltip(move |_, cx| cx.new(|_| Tooltip::new(tooltip.clone())).into());
            if let Tile::Ready(a, _) = &tile {
                let target = self.app.clone();
                let attachment = a.clone();
                row = row.cursor_pointer().on_click(move |_, window, cx| {
                    let _ = target.update(cx, |app, cx| {
                        app.open_attachment(&attachment, None, window, cx)
                    });
                });
            }
            if let Tile::Ready(attachment, Some(image)) = tile {
                remove_button = remove_button
                    .size(px(18.))
                    .rounded_full()
                    .bg(cx.theme().popover);
                row = row.child(viewer::Thumbnail::new(
                    "draft-media-anchor",
                    self.app.clone(),
                    viewer::Item::Attachment(None, attachment),
                    false,
                    img(image)
                        .min_w(px(18.))
                        .min_h(px(18.))
                        .max_w(px(224.))
                        .max_h(px(112.))
                        .rounded(px(16.))
                        .object_fit(ObjectFit::Contain),
                ));
                let keyboard =
                    window.last_input_was_keyboard() && focus[index].contains_focused(window, cx);
                row = row.child(
                    div()
                        .absolute()
                        .right(px(-4.))
                        .top(px(-4.))
                        .when(!keyboard, |b| {
                            b.opacity(0.).group_hover(group, |s| s.opacity(1.))
                        })
                        .child(remove_button),
                );
            } else {
                row = row
                    .h(px(40.))
                    .max_w(px(240.))
                    .gap(px(9.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .bg(cx.theme().secondary)
                    .child(if pending && !failed {
                        Spinner::new().with_size(px(16.)).into_any_element()
                    } else {
                        app_icon(icon)
                            .size(px(16.))
                            .text_color(color)
                            .into_any_element()
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.))
                                    .line_height(px(16.))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .line_height(px(14.))
                                    .text_color(color)
                                    .child(detail),
                            ),
                    )
                    .child(remove_button);
            }
            strip = strip.child(row);
        }
        strip
    }
}

#[cfg(test)]
mod tests {
    use super::{Paste, attachment_paste};
    use gpui_kit::{
        ClipboardEntry, ClipboardItem, ClipboardString, ExternalPaths, Image, ImageFormat,
    };
    use std::path::PathBuf;

    #[test]
    fn paste_preserves_tabular_text_and_attaches_clipboard_images() {
        let image = Image::from_bytes(ImageFormat::Png, vec![1]);
        let mut item = ClipboardItem::new_image(&image);
        assert!(matches!(attachment_paste(&item), Paste::Images(images) if images.len()==1));
        item.entries
            .push(ClipboardEntry::String(ClipboardString::new("a\tb".into())));
        assert!(matches!(attachment_paste(&item), Paste::Inline));
        let path = PathBuf::from("/fixture/table.tsv");
        item.entries
            .push(ClipboardEntry::ExternalPaths(ExternalPaths(
                [path.clone()].into_iter().collect(),
            )));
        assert!(matches!(attachment_paste(&item),Paste::Paths(paths) if paths==[path]));
    }

    #[test]
    fn pastes_large_text_using_the_utf16_threshold() {
        let text = "😀".repeat(5_000);
        assert!(matches!(
            attachment_paste(&ClipboardItem::new_string(text.clone())),
            Paste::Inline
        ));
        let text = format!("{text}x");
        assert!(
            matches!(attachment_paste(&ClipboardItem::new_string(text.clone())),Paste::Text(value) if value==text)
        );
    }
}
