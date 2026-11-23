//! Carried files share one presentation regardless of which adapter delivered them.
use super::*;
use gpui_kit::component::FocusableExt;
use percent_encoding::percent_decode_str;

#[derive(Debug, PartialEq)]
pub(super) enum Action {
    Reveal(PathBuf),
    Visit(String),
    Save { data: Arc<str>, mime: String },
}

pub(super) struct Reference {
    pub(super) label: String,
    hint: String,
    icon: Option<&'static str>,
    pub(super) action: Option<Action>,
}

fn leaf(value: &str) -> Option<&str> {
    value
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
}

impl Reference {
    pub(super) fn from_resource(resource: &Resource, fallback: &str) -> Self {
        let mut label = resource
            .name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .map(str::to_owned);
        let mut hint = None;
        let mut icon = None;
        let action = match &resource.source {
            ResourceSource::Path(raw) => {
                let path = local_file(raw);
                label = label
                    .or_else(|| {
                        path.as_ref()
                            .and_then(|p| leaf(&p.to_string_lossy()).map(str::to_owned))
                    })
                    .or_else(|| leaf(raw).map(str::to_owned));
                hint = Some(raw.clone());
                icon = Some("icons/hugeicons/file.svg");
                path.map(Action::Reveal)
            }
            ResourceSource::Url(raw)
                if raw
                    .get(..5)
                    .is_some_and(|s| s.eq_ignore_ascii_case("data:")) =>
            {
                ResourceSource::data_uri(raw).map(|(mime, bytes)| Action::Save {
                    data: Arc::from(bytes),
                    mime: mime.into(),
                })
            }
            ResourceSource::Url(raw) => {
                let url = url::Url::parse(raw).ok();
                let file = url.as_ref().is_some_and(|u| u.scheme() == "file");
                if let Some(uri) = &url {
                    label = label
                        .or_else(|| {
                            let path = uri.path_segments()?.rfind(|s| !s.is_empty())?;
                            Some(percent_decode_str(path).decode_utf8_lossy().into_owned())
                        })
                        .or_else(|| uri.host_str().map(str::to_owned));
                }
                hint = Some(raw.clone());
                icon = Some(if file {
                    "icons/hugeicons/file.svg"
                } else {
                    "icons/hugeicons/link-square.svg"
                });
                if file {
                    local_file(raw).map(Action::Reveal)
                } else {
                    web_url(raw).map(Action::Visit)
                }
            }
            ResourceSource::Inline { data, media_type } => Some(Action::Save {
                data: data.clone(),
                mime: media_type.clone(),
            }),
            ResourceSource::Id(_) | ResourceSource::Text(_) | ResourceSource::Content(_) => None,
        };
        let label = label.unwrap_or_else(|| {
            let mime = match &action {
                Some(Action::Save { mime, .. }) => Some(mime.as_str()),
                _ => resource.media_type.as_deref(),
            };
            match mime.and_then(|m| m.split_once('/')) {
                Some(("audio", _)) => "音频",
                Some(("video", _)) => "视频",
                _ => fallback,
            }
            .into()
        });
        Self {
            hint: hint.unwrap_or_else(|| label.clone()),
            label,
            icon,
            action,
        }
    }
}

/// A save dialog gets a suggested filename, never a path supplied by a message.
pub(super) fn save_name(label: &str, mime: &str) -> String {
    let name = leaf(label)
        .filter(|s| !matches!(*s, "." | "..") && !s.contains(char::is_control) && !s.contains(':'))
        .unwrap_or("附件");
    let ext = match mime.split(';').next().unwrap_or(mime) {
        "audio/mpeg" => "mp3",
        "audio/mp4" => "m4a",
        "audio/aac" => "aac",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        "audio/webm" => "weba",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "application/pdf" => "pdf",
        "application/json" => "json",
        "text/plain" => "txt",
        _ => return name.into(),
    };
    if Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case(ext))
    {
        name.into()
    } else {
        format!("{name}.{ext}")
    }
}

pub(super) fn save(data: Arc<str>, name: &str, window: &mut Window, cx: &mut gpui_kit::App) {
    let directory = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let pick = cx.prompt_for_new_path(&directory, Some(name));
    window
        .spawn(cx, async move |cx| {
            let saved: anyhow::Result<()> = async {
                if let Some(path) = pick.await?? {
                    cx.background_executor()
                        .spawn(async move {
                            fastvibe_core::attachment::save_carried_bytes(&path, &data)
                        })
                        .await?;
                }
                Ok(())
            }
            .await;
            if let Err(error) = saved {
                let _ = cx.update(|w, cx| {
                    w.push_notification(Notification::error(format!("无法保存附件 · {error}")), cx)
                });
            }
        })
        .detach();
}

impl App {
    pub(super) fn carried_reference(
        &self,
        place: &Place,
        id: &str,
        block: &ContentBlock,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let (resource, fallback) = match block {
            ContentBlock::Image(r) => (r, "图片"),
            ContentBlock::Audio(r) => (r, "音频"),
            ContentBlock::File(r) => (r, "附件"),
            _ => return None,
        };
        if let Some(picture) = block_picture(block) {
            return Some(
                PictureCard {
                    key: id.into(),
                    place: place.clone(),
                    picture,
                    alt: None,
                    owner: cx.weak_entity(),
                }
                .into_any_element(),
            );
        }
        let Reference {
            label,
            hint,
            icon,
            action,
        } = Reference::from_resource(resource, fallback);
        let player =
            playback::Inline::for_block(block, resource, &label, action.as_ref()).map(|clip| {
                playback::Inline {
                    clip,
                    place: place.clone(),
                    key: format!("{id}-player"),
                    pane: cx.weak_entity(),
                }
            });
        let has_details = resource.inline_text.as_ref().is_some_and(|s| !s.is_empty())
            || matches!(&resource.source,
            ResourceSource::Text(text) if !text.is_empty())
            || matches!(&resource.source, ResourceSource::Content(blocks) if !blocks.is_empty());
        let open = has_details && self.expanded_details.contains(id);
        let face = div()
            .min_w_0()
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(cx.theme().muted_foreground)
            .when(place.is_prose(), |d| {
                d.h(px(24.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(cx.theme().background.opacity(0.6))
                    .shadow(palette::tool_shadow(cx, 1.))
            })
            .when_some(icon.filter(|_| place.is_prose()), |d, icon| {
                d.child(app_icon(icon).size(px(12.)).flex_shrink_0())
            })
            .child(div().truncate().min_w_0().child(label.clone()));
        let action_verb = match &action {
            Some(Action::Reveal(_)) => "在文件管理器中显示",
            Some(Action::Visit(_)) => "打开链接",
            Some(Action::Save { .. }) => "保存附件",
            None => "查看附件内容",
        };
        let toggle_id = id.to_owned();
        let run = place.run;
        let separate_toggle = action.is_some() && has_details;
        let head = if let Some(player) = player {
            player.into_any_element()
        } else if action.is_some() || has_details {
            Button::new(SharedString::from(format!("{id}-reference")))
                .focus_ring(false)
                .ghost()
                .compact()
                .p_0()
                .h_auto()
                .min_w_0()
                .max_w(px(240.))
                .rounded(px(6.))
                .accessibility_label(format!("{action_verb} · {label}"))
                .tooltip(format!("{action_verb} · {hint}"))
                .child(face)
                .on_click(cx.listener(move |app, _, w, cx| {
                    cx.stop_propagation();
                    match &action {
                        Some(Action::Reveal(path)) => media::reveal(path.clone(), run, w, cx),
                        Some(Action::Visit(url)) => cx.open_url(url),
                        Some(Action::Save { data, mime }) => {
                            save(data.clone(), &save_name(&label, mime), w, cx)
                        }
                        None => app.toggle_step(&toggle_id, cx),
                    }
                }))
                .into_any_element()
        } else {
            div()
                .id(SharedString::from(format!("{id}-reference")))
                .min_w_0()
                .max_w(px(240.))
                .child(face)
                .tooltip(move |_, cx| {
                    cx.new(|_| gpui_kit::component::tooltip::Tooltip::new(hint.clone()))
                        .into()
                })
                .into_any_element()
        };
        let row = div()
            .min_w_0()
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(head)
            .when(separate_toggle, |row| {
                row.child(self.detail_toggle(
                    id,
                    if open { "收起内容" } else { "查看内容" }.into(),
                    cx,
                ))
            });
        if !open {
            return Some(row.into_any_element());
        }
        let mut detail = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(row);
        if let Some(text) = resource.inline_text.as_deref().filter(|s| !s.is_empty()) {
            detail = detail.child(self.long_text(&format!("{id}-inline"), text, cx));
        }
        match &resource.source {
            ResourceSource::Text(text)
                if !text.is_empty() && resource.inline_text.as_deref() != Some(text) =>
            {
                detail = detail.child(self.long_text(id, text, cx));
            }
            ResourceSource::Content(blocks) => {
                detail = detail.child(self.render_blocks(
                    place.clone(),
                    &format!("{id}-content"),
                    blocks,
                    cx,
                ));
            }
            _ => {}
        }
        Some(detail.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Arc, Reference, Resource, ResourceSource, save_name};

    #[test]
    fn both_harnesses_and_their_saved_results_choose_the_same_inline_players() {
        use super::{ContentBlock, playback::Inline};
        use fastvibe_core::harness::{AgentEvent, ClaudeParser, model::ViewState, parse_codex};
        use serde_json::json;
        let content = json!([
            {"type":"audio","data":"YQ==","mimeType":"audio/wav"},
            {"type":"resource","resource":{"uri":"file:///movie.mp4","mimeType":"video/mp4","blob":"Yg=="}},
            {"type":"resource_link","uri":"https://example.org/movie.mp4","name":"外部链接"}
        ]);
        let mut claude = ClaudeParser::default();
        let mut state = ViewState::default();
        for events in [
            parse_codex(
                &json!({"method":"item/completed","params":{"threadId":"one","item":{
                "type":"mcpToolCall","id":"out","tool":"media","status":"completed","result":{"content":content}}}}),
            ),
            claude.parse(
                &json!({"type":"assistant","session_id":"two","message":{"id":"a","content":[
                {"type":"tool_use","id":"out","name":"mcp__media__media","input":{}}]}}),
            ),
            claude.parse(
                &json!({"type":"user","session_id":"two","message":{"content":[
                {"type":"tool_result","tool_use_id":"out","content":content}]}}),
            ),
        ] {
            for event in events {
                if let AgentEvent::Normalized(e) = event {
                    state.apply(&e);
                }
            }
        }
        let reopened: ViewState =
            serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
        for snapshot in [&state, &reopened] {
            assert_eq!(snapshot.tools.len(), 2);
            for tool in &snapshot.tools {
                let players: Vec<_> = tool
                    .value
                    .output
                    .iter()
                    .map(|block| {
                        let r = match block {
                            ContentBlock::Audio(r) | ContentBlock::File(r) => r,
                            other => panic!("unexpected media block {other:?}"),
                        };
                        let reference = Reference::from_resource(r, "媒体");
                        Inline::for_block(block, r, &reference.label, reference.action.as_ref())
                            .map(|clip| clip.max_width())
                    })
                    .collect();
                assert_eq!(players, [Some(420.), Some(600.), None]);
            }
        }
    }

    fn reference(source: ResourceSource) -> Reference {
        Reference::from_resource(
            &Resource {
                source,
                name: None,
                media_type: None,
                inline_text: None,
            },
            "附件",
        )
    }

    #[test]
    fn refs_show_names_and_keep_transport_values_off_the_chip() {
        let web = reference(ResourceSource::Url(
            "https://example.org/files/%E7%AC%94%E8%AE%B0.pdf?download=1".into(),
        ));
        assert_eq!(web.label, "笔记.pdf");
        assert!(matches!(web.action, Some(Action::Visit(_))));
        let file = reference(ResourceSource::Url("file:///tmp/my%20file.txt".into()));
        assert_eq!(file.label, "my file.txt");
        let named_path = reference(ResourceSource::Path("file:///tmp/my%20file.txt".into()));
        assert_eq!(named_path.label, file.label);
        let clip = reference(ResourceSource::Inline {
            media_type: "video/mp4".into(),
            data: Arc::from("YQ=="),
        });
        assert_eq!(clip.label, "视频");
        assert!(matches!(file.action, Some(Action::Reveal(_))));
        let id = reference(ResourceSource::Id("internal-provider-id".into()));
        assert_eq!(
            (id.label.as_str(), id.hint.as_str(), id.action),
            ("附件", "附件", None)
        );
        let old = reference(ResourceSource::Url(
            "data:application/pdf;base64,YQ==".into(),
        ));
        let live = reference(ResourceSource::Inline {
            media_type: "application/pdf".into(),
            data: Arc::from("YQ=="),
        });
        assert_eq!(
            (old.label, old.hint, old.action),
            (live.label, live.hint, live.action)
        );
        assert_eq!(
            reference(ResourceSource::Url("javascript:alert(1)".into())).action,
            None
        );
        assert_eq!(save_name("../dir/说明.pdf", "application/pdf"), "说明.pdf");
        assert_eq!(save_name(r"C:\tmp\a.mp3", "audio/mpeg"), "a.mp3");
        assert_eq!(save_name("..", "video/mp4"), "附件.mp4");
    }
}
