//! Reported sources share one presentation in assistant prose and tool results.
use super::*;
use fastvibe_app::presentation::file_refs::FileRef;
use gpui_kit::component::FocusableExt;

fn location(cite: &Citation) -> Option<String> {
    let (unit, zero_based) = match cite.location.as_deref()? {
        "page_location" => ("页", false),
        "char_location" => ("个字符", true),
        "content_block_location" | "search_result_location" => ("段", true),
        _ => return None,
    };
    let start = cite.start?.saturating_add(u64::from(zero_based));
    if start == 0 {
        return None;
    }
    let last = cite
        .end
        .map(|end| end.saturating_sub(u64::from(!zero_based)))
        .filter(|end| *end > start);
    Some(last.map_or_else(
        || format!("第 {start} {unit}"),
        |end| format!("第 {start}–{end} {unit}"),
    ))
}

#[derive(IntoElement)]
struct Source {
    key: String,
    number: usize,
    citation: Citation,
    run: Uuid,
    owner: WeakEntity<App>,
}
impl RenderOnce for Source {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let c = self.citation;
        let where_in_source = location(&c);
        let title = c.title.as_deref().filter(|s| !s.trim().is_empty());
        let quote = c
            .text
            .filter(|s| !s.trim().is_empty() && Some(s.as_str()) != title);
        let url = c.url.as_deref().and_then(web_url);
        let target = c
            .url
            .as_deref()
            .or_else(|| title.filter(|_| c.location.is_none() && c.file_id.is_none()));
        let files = target.filter(|_| url.is_none()).and_then(|target| {
            let files = prompt::Files::for_run(&self.owner, self.run, cx);
            Some((
                FileRef::known(
                    target,
                    files.root.as_deref()?,
                    files.paths.as_deref()?,
                    true,
                )?,
                files.root?,
            ))
        });
        let label = title
            .map(str::to_owned)
            .or_else(|| {
                url.as_deref()
                    .and_then(|url| url::Url::parse(url).ok()?.host_str().map(str::to_owned))
            })
            .unwrap_or_else(|| {
                c.document_index.map_or_else(
                    || "引用来源".into(),
                    |n| format!("文档 {}", n.saturating_add(1)),
                )
            });
        let muted = cx.theme().muted_foreground;
        let mut row = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(muted)
            .child(
                div()
                    .flex_shrink_0()
                    .font_features(tabular_numbers())
                    .child(format!("[{}]", self.number)),
            );
        if let Some((file, root)) = files {
            row = row.child(markdown::file_button(
                format!("{}-file", self.key),
                &file,
                &root,
                self.run,
                self.owner,
                12.,
                cx,
            ));
        } else if let Some(url) = url {
            row = row.child(
                Button::new(SharedString::from(format!("{}-link", self.key)))
                    .focus_ring(false)
                    .ghost()
                    .xsmall()
                    .compact()
                    .h(px(22.))
                    .min_w_0()
                    .p_0()
                    .accessibility_label(format!("打开来源 {label}"))
                    .tooltip(url.clone())
                    .child(
                        tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                            .child(
                                app_icon("icons/hugeicons/link-square.svg")
                                    .size(tokens::ICON_SM)
                                    .flex_shrink_0(),
                            )
                            .child(div().min_w_0().truncate().child(label)),
                    )
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        } else {
            row = row.child(div().min_w_0().child(label));
        }
        if let Some(range) = where_in_source {
            row = row.child(range);
        }
        let mut body = div().min_w_0().flex().flex_col();
        if let Some(quote) = quote {
            let open = w.use_keyed_state(
                SharedString::from(format!("{}-open", self.key)),
                cx,
                |_, _| false,
            );
            let shown = *open.read(cx);
            let label = if shown {
                "收起引文"
            } else {
                "查看引文"
            };
            row = row.child(
                Button::new(SharedString::from(format!("{}-quote", self.key)))
                    .focus_ring(false)
                    .ghost()
                    .compact()
                    .size(px(22.))
                    .p_0()
                    .accessibility_label(label)
                    .tooltip(label)
                    .child(
                        app_icon(if shown {
                            "icons/hugeicons/arrow-down.svg"
                        } else {
                            "icons/hugeicons/arrow-right.svg"
                        })
                        .size(px(12.)),
                    )
                    .on_click(move |_, _, cx| {
                        open.update(cx, |state, cx| {
                            *state = !*state;
                            cx.notify();
                        })
                    }),
            );
            body = body.child(row);
            if shown {
                body = body.child(
                    div()
                        .ml(px(20.))
                        .pl(px(8.))
                        .my(px(3.))
                        .border_l_2()
                        .border_color(cx.theme().border)
                        .text_color(muted)
                        .text_size(px(12.))
                        .child(gpui_kit::base::SelectableText::new(
                            SharedString::from(self.key),
                            quote,
                        )),
                );
            }
        } else {
            body = body.child(row);
        }
        body
    }
}

pub(super) fn with_citations(
    mut body: Div,
    run: Uuid,
    id: &str,
    citations: &[Citation],
    cx: &Context<App>,
) -> Div {
    for (i, citation) in citations.iter().enumerate() {
        body = body.child(Source {
            key: format!("{id}-citation-{i}"),
            run,
            owner: cx.weak_entity(),
            number: i + 1,
            citation: citation.clone(),
        });
    }
    body
}

#[cfg(test)]
mod tests {
    use super::{Citation, location};
    #[test]
    fn reported_ranges_use_readable_units_and_exclusive_ends() {
        for (kind, start, end, label) in [
            ("page_location", 4, 5, Some("第 4 页")),
            ("page_location", 2, 7, Some("第 2–6 页")),
            ("char_location", 0, 5, Some("第 1–5 个字符")),
            ("content_block_location", 4, 5, Some("第 5 段")),
            ("unknown_location", 1, 2, None),
        ] {
            assert_eq!(
                location(&Citation {
                    location: Some(kind.into()),
                    start: Some(start),
                    end: Some(end),
                    ..Default::default()
                })
                .as_deref(),
                label
            );
        }
    }
}
