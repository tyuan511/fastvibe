use super::*;
use crate::ui::transcript::diagram_engine as engine;
use engine::{Colors, Kind};
use gpui_kit::component::FocusableExt;

struct Preview {
    image: Arc<Image>,
    title: Option<String>,
    width: f32,
    height: f32,
}

#[derive(Default)]
struct DiagramState {
    request: Option<(SharedString, Colors)>,
    result: Option<Result<Arc<Preview>, SharedString>>,
    source_view: bool,
}

impl DiagramState {
    fn release_image(&mut self, cx: &mut gpui_kit::App) {
        if let Some(Ok(image)) = self.result.take() {
            image.image.clone().remove_asset(cx);
        }
    }
}

fn colors(kind: Kind, cx: &gpui_kit::App) -> Colors {
    if kind == Kind::Svg {
        return Colors::default();
    }
    let t = cx.theme();
    let rgb = |c: Hsla| u32::from(c.to_rgb()) >> 8;
    Colors {
        surface: rgb(t.popover),
        subtle: rgb(t.secondary),
        border: rgb(t.border),
        foreground: rgb(t.foreground),
        line: rgb(t.muted_foreground),
    }
}

fn svg_name(title: Option<&str>) -> String {
    let base = title
        .unwrap_or("image")
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("image")
        .trim();
    let base = base.replace(char::is_control, "");
    if base.to_ascii_lowercase().ends_with(".svg") && base.len() > 4 {
        return base;
    }
    let mut name = String::new();
    for c in base.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            name.push(c);
        } else if !name.ends_with('-') {
            name.push('-');
        }
    }
    if name.trim_matches(['.', ' ', '-']).is_empty() {
        name = "image".into();
    }
    format!("{name}.svg")
}

fn download(key: &str, name: String, original: SharedString) -> Button {
    action(format!("{key}-svg-download").into(), "下载 SVG", 26.)
        .child(app_icon("icons/hugeicons/download.svg").size(crate::ui::tokens::ICON_SM))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let dir = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
            let pick = cx.prompt_for_new_path(&dir, Some(&name));
            let original = original.clone();
            window
                .spawn(cx, async move |cx| {
                    let result: anyhow::Result<()> = async {
                        if let Some(path) = pick.await?? {
                            cx.background_executor()
                                .spawn(async move { std::fs::write(path, original.as_bytes()) })
                                .await?;
                        }
                        Ok(())
                    }
                    .await;
                    if let Err(error) = result {
                        let _ = cx.update(|w, cx| {
                            w.push_notification(
                                Notification::error(format!("保存 SVG 失败：{error}")),
                                cx,
                            )
                        });
                    }
                })
                .detach();
        })
}

fn byte_size(bytes: usize) -> String {
    let (unit, scale) = match bytes {
        0..1000 => return format!("{bytes} B"),
        1000..1_000_000 => ("KB", 1000.),
        _ => ("MB", 1_000_000.),
    };
    let number = format!("{:.1}", bytes as f64 / scale);
    format!("{} {unit}", number.trim_end_matches(".0"))
}

pub(super) fn frame(
    key: &str,
    fence: &Fence,
    size: TextSize,
    placement: Placement<'_>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Option<AnyElement> {
    let kind = Kind::detect(&fence.language)?;
    let colors = colors(kind, cx);
    let state =
        window.use_keyed_state(SharedString::from(format!("{key}-diagram")), cx, |_, cx| {
            cx.on_release(|state: &mut DiagramState, cx| state.release_image(cx))
                .detach();
            DiagramState::default()
        });
    let request = (fence.source.clone(), colors);
    if state.read(cx).request.as_ref() != Some(&request) {
        state.update(cx, |s, cx| {
            s.request = Some(request.clone());
            s.release_image(cx);
        });
        let weak = state.downgrade();
        let source = fence.source.clone();
        window
            .spawn(cx, async move |cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        engine::preview(kind, &source, colors)
                            .map(|r| {
                                Arc::new(Preview {
                                    image: Arc::new(Image::from_bytes(ImageFormat::Png, r.png)),
                                    title: r.title,
                                    width: r.width,
                                    height: r.height,
                                })
                            })
                            .map_err(|e| SharedString::from(format!("{e:#}")))
                    })
                    .await;
                let _ = weak.update(cx, |s, cx| {
                    if s.request.as_ref() == Some(&request) {
                        s.result = Some(result);
                        cx.notify();
                    }
                });
            })
            .detach();
    }
    let result = state.read(cx).result.clone()?;
    let source_view = !placement.in_tool() && state.read(cx).source_view;
    let svg_title = fence
        .file
        .as_deref()
        .or_else(|| result.as_ref().ok()?.title.as_deref());
    let mut frame = frame_surface(placement, cx).when(!placement.in_tool(), |frame| {
        let title = match kind {
            Kind::Svg => {
                let bytes = byte_size(fence.source.len());
                svg_title.map_or(bytes.clone(), |t| format!("{t} · {bytes}"))
            }
            Kind::Mermaid => "图表".to_owned(),
        };
        let t = cx.theme();
        let (border, muted) = (t.border, t.muted_foreground);
        let mut header = div()
            .w_full()
            .h(px(34.))
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(12.))
            .pr(px(6.))
            .border_b_1()
            .border_color(border)
            .text_color(muted)
            .child(
                div()
                    .font_family(t.mono_font_family.clone())
                    .text_size(code_size(size))
                    .child(fence.language.clone()),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.foreground)
                    .child(title),
            );
        if result.is_ok() {
            let mut switches = div()
                .flex()
                .items_center()
                .rounded(crate::ui::tokens::RADIUS_SM)
                .bg(t.secondary);
            for (value, label) in [(false, "预览"), (true, "源码")] {
                let state = state.clone();
                switches = switches.child(
                    Button::new(SharedString::from(format!("{key}-diagram-view-{value}")))
                        .focus_ring(false)
                        .xsmall()
                        .ghost()
                        .h(px(22.))
                        .px(px(8.))
                        .rounded(tokens::RADIUS_SM)
                        .selected(source_view == value)
                        .accessibility_label(label)
                        .child(tokens::button_label(label, tokens::TEXT_CAPTION))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            state.update(cx, |s, cx| {
                                s.source_view = value;
                                cx.notify();
                            });
                        }),
                );
            }
            header = header.child(switches);
        }
        // SVG files can still be copied in source view, as can all other code fences.
        if kind == Kind::Mermaid || source_view || result.is_err() {
            header = header.child(copy_action(
                key,
                "复制源码",
                fence.source.clone(),
                26.,
                window,
                cx,
            ));
        }
        if kind == Kind::Svg && result.is_ok() {
            header = header.child(download(key, svg_name(svg_title), fence.source.clone()));
        }
        frame.child(header)
    });
    let t = cx.theme();
    let (surface, border, danger) = (t.popover, t.border, t.danger);
    match result {
        Ok(p) if !source_view => {
            let height_scale = (1536. / p.height).min(1.);
            let preview = img(p.image.clone())
                .w(px(p.width * height_scale))
                .max_w_full()
                .aspect_ratio(p.width / p.height)
                .object_fit(ObjectFit::Contain);
            let mut body = div()
                .w_full()
                .min_w_0()
                .relative()
                .flex()
                .justify_center()
                .bg(surface);
            if kind == Kind::Svg {
                body = body.px(px(16.)).py(px(12.)).child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(checkerboard(cx.theme().secondary, f32::from(px(6.)))),
                );
            } else {
                body = body.px(px(14.)).pt(px(16.)).pb(px(10.));
            }
            frame = frame.child(body.child(preview));
        }
        result => {
            frame = frame.child(code_body(
                key,
                fence,
                &fence.full,
                Gutter::numbered(placement, false),
                size,
                window,
                cx,
            ));
            if let Err(reason) = result {
                frame = frame.child(
                    div()
                        .w_full()
                        .border_t_1()
                        .border_color(border)
                        .px(px(14.))
                        .pt(px(8.))
                        .pb(px(10.))
                        .text_size(px(12.))
                        .text_color(danger)
                        .child(format!("无法预览图表：{reason}")),
                );
            }
        }
    }
    Some(frame.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::{byte_size, svg_name};

    #[test]
    fn svg_size_uses_decimal_units_and_omits_trailing_zeroes() {
        assert_eq!(byte_size(999), "999 B");
        assert_eq!(byte_size(1000), "1 KB");
        assert_eq!(byte_size(1234), "1.2 KB");
        assert_eq!(byte_size(3_200_000), "3.2 MB");
    }

    #[test]
    fn svg_save_names_only_suggest_a_leaf_filename() {
        assert_eq!(svg_name(Some("../../design/图.svg")), "图.svg");
        assert_eq!(svg_name(Some("C:\\work\\diagram one")), "diagram-one.svg");
        assert_eq!(svg_name(None), "image.svg");
        assert_eq!(svg_name(Some("../..")), "image.svg");
    }
}
