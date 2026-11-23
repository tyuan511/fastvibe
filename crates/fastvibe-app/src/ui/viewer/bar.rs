use super::*;
use gpui_kit::component::FocusableExt;

pub(super) fn control(
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
    cx: &gpui_kit::App,
) -> Button {
    Button::new(id)
        .focus_ring(false)
        .ghost()
        .compact()
        .size(px(28.))
        .p_0()
        .rounded(px(6.))
        .text_color(foreground(cx))
        .accessibility_label(label)
        .tooltip(label)
        .child(app_icon(glyph).size(px(16.)))
}

impl PictureViewer {
    pub(super) fn bar(&self, w: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let picture = matches!(self.loaded, Some(Ok(_)));
        let video = self.player.as_ref().and_then(|p| p.read(cx).facts());
        let ready = picture || video.is_some();
        let fg = foreground(cx);
        let mut row = div()
            .size_full()
            .flex()
            .items_center()
            .gap(px(4.))
            .pr(px(10.))
            .pl(if cfg!(target_os = "macos") {
                corner_tools_x()
            } else {
                px(20.)
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.item.name().to_owned()),
            );
        let facts = self
            .loaded
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map(|p| {
                (
                    p.dimensions.width as u32,
                    p.dimensions.height as u32,
                    p.length as u64,
                )
            })
            .or(video);
        if let Some((width, height, bytes)) = facts {
            row = row.child(
                div()
                    .text_size(px(11.))
                    .text_color(fg.opacity(0.68))
                    .child(format!(
                        "{} × {} · {}",
                        width,
                        height,
                        attachments::file_size(bytes)
                    )),
            );
        }
        row = row
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(fg.opacity(0.68))
                    .font_features(tabular_numbers())
                    .child(format!("{} / {}", self.index + 1, self.items.len())),
            )
            .child(div().flex_1());
        if let Some((_, error)) = &self.failed_index {
            row = row
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(fg)
                        .text_size(px(11.))
                        .child(error.clone()),
                )
                .child(
                    control(
                        "viewer-retry-list",
                        "重新载入会话媒体",
                        "icons/hugeicons/refresh.svg",
                        cx,
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.failed_index = None;
                        s.refresh_from_pane(cx);
                        cx.notify();
                    })),
                );
        }
        if let Some(stage) = self.stage(w) {
            let z = self.camera.scale(stage);
            for (id, text, label, target, enabled) in [
                (
                    "viewer-minus",
                    "−".into(),
                    "缩小",
                    z / 1.25,
                    z > stage.fit(),
                ),
                (
                    "viewer-scale",
                    format!("{}%", (z * 100.).round()),
                    if z > stage.fit() {
                        "适应窗口"
                    } else {
                        "原始尺寸"
                    },
                    if z > stage.fit() { stage.fit() } else { 1. },
                    true,
                ),
                ("viewer-plus", "+".into(), "放大", z * 1.25, z < 8.),
            ] {
                row = row.child(
                    Button::new(id)
                        .focus_ring(false)
                        .compact()
                        .ghost()
                        .h(px(28.))
                        .min_w(px(if id == "viewer-scale" { 48. } else { 28. }))
                        .px(px(4.))
                        .text_color(fg)
                        .tooltip(label)
                        .accessibility_label(label)
                        .disabled(!enabled)
                        .label(text)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.camera.zoom_to(target, point(0., 0.), stage);
                            cx.notify();
                        })),
                );
            }
        }
        row = row
            .when(picture, |row| {
                row.child(
                    control(
                        "viewer-copy",
                        if self.copied.is_some() {
                            "已复制"
                        } else {
                            "复制图片"
                        },
                        if self.copied.is_some() {
                            "icons/hugeicons/check.svg"
                        } else {
                            "icons/hugeicons/copy.svg"
                        },
                        cx,
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.copy(cx))),
                )
            })
            .child(
                control("viewer-save", "另存为", "icons/hugeicons/download.svg", cx)
                    .disabled(!ready)
                    .on_click(cx.listener(|s, _, w, cx| s.save(w, cx))),
            );
        if let Some((path, run)) = self.item.file() {
            let path = path.to_owned();
            row = row.child(
                control(
                    "viewer-reveal",
                    "在文件管理器中显示",
                    "icons/hugeicons/folder.svg",
                    cx,
                )
                .on_click(move |_, w, cx| {
                    if let Some(run) = run {
                        transcript::reveal_picture(path.clone(), run, w, cx);
                    } else {
                        cx.reveal_path(&path);
                    }
                }),
            );
        }
        let row = row.child(
            control(
                "viewer-close",
                "关闭查看器",
                "icons/hugeicons/close.svg",
                cx,
            )
            .on_click(cx.listener(|s, _, _, cx| s.close(cx))),
        );
        if cfg!(target_os = "macos") {
            TitleBar::new()
                .h(MAIN_HEADER_HEIGHT)
                .p_0()
                .border_0()
                .bg(transparent_black())
                .child(row)
                .into_any_element()
        } else {
            div()
                .h(MAIN_HEADER_HEIGHT)
                .flex_shrink_0()
                .child(row)
                .into_any_element()
        }
    }
}
