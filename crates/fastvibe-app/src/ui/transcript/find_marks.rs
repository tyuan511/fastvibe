use super::*;
use fastvibe_app::presentation::pictures::{MarkdownPictures, PreviewLayout};
use gpui_kit::base::motion::Easing;
use gpui_kit::component::text::{RangeHighlight, RenderedText, TextViewMotion, TextViewState};
use std::collections::BTreeMap;

fn color(active: bool, cx: &gpui_kit::App) -> Hsla {
    cx.theme().warning.opacity(if active { 0.48 } else { 0.24 })
}

/// Space the new words within 200 ms even when a whole paragraph arrives at once.
/// GPUI's text renderer treats each CJK character as one reveal unit.
fn stream_motion(delta: &str) -> TextViewMotion {
    let mut words: u64 = 0;
    let mut in_word = false;
    for ch in delta.chars() {
        let cjk = matches!(ch as u32, 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff
            | 0xac00..=0xd7af | 0xf900..=0xfaff | 0x20000..=0x2fa1f);
        if !ch.is_whitespace() && (!in_word || cjk) {
            words += 1;
        }
        in_word = !ch.is_whitespace() && !cjk;
    }
    let stagger_ns = (200_000_000 / words.saturating_sub(1).max(1)).min(10_000_000);
    TextViewMotion::default()
        .with_stream_fade(Duration::from_millis(420))
        .with_stream_fade_stagger(Duration::from_nanos(stagger_ns))
        .with_stream_fade_easing(Easing::cubic_bezier(0.22, 1., 0.36, 1.).expect("valid CSS curve"))
}

#[derive(IntoElement)]
pub(super) struct Markdown {
    pub(super) entrance: Option<(outline::ProseEntrance, usize)>,
    pub(super) repository: Option<SharedString>,
    pub(super) id: SharedString,
    pub(super) text: String,
    pub(super) mark: Option<Marks>,
    pub(super) live: bool,
    pub(super) prose: Prose,
    pub(super) region: Option<passage::Region>,
    pub(super) quote: Option<passage::Span>,
    pub(super) pictures: Option<markdown::ReplyMedia>,
    pub(super) prepared_prompt: Option<prompt::Prepared>,
    pub(super) show_caret: bool,
}

#[derive(PartialEq)]
struct Applied {
    document: RenderedText,
    mark: Option<Marks>,
    quote: Option<passage::Span>,
    quote_color: Hsla,
    color: Hsla,
}

#[derive(Default)]
struct FileChecks {
    visible: BTreeMap<PathBuf, bool>,
    checking: Option<Task<()>>,
}

// A bare filename can just be an example in prose. Hide it when absent, while preserving
// the regular error and retry controls for a file we cannot inspect.
fn show_named_file(path: &Path, cwd: Option<&Path>) -> bool {
    let resolved;
    let path = if path.is_relative() {
        let Some(cwd) = cwd else { return true };
        resolved = cwd.join(path);
        resolved.as_path()
    } else {
        path
    };
    !path
        .metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

struct MediaDocument {
    original: String,
    live: bool,
    clean: SharedString,
    source: SharedString,
    pictures: Arc<MarkdownPictures>,
    layout: Arc<PreviewLayout>,
    extensions: gpui_kit::base::text::MarkdownExtensions,
    size: TextSize,
    media: markdown::ReplyMedia,
    files: prompt::Files,
    checks: FileChecks,
}

impl MediaDocument {
    fn new(
        original: &str,
        live: bool,
        size: TextSize,
        media: &markdown::ReplyMedia,
        files: prompt::Files,
        checks: FileChecks,
        cx: &Context<Self>,
    ) -> Self {
        let clean = markdown::source(original, live, true);
        let mut doc = Self {
            pictures: Arc::new(MarkdownPictures::collect(&clean)),
            original: original.to_owned(),
            media: media.clone(),
            files,
            live,
            size,
            clean,
            layout: Default::default(),
            extensions: Default::default(),
            source: Default::default(),
            checks,
        };
        doc.layout();
        doc.check_files(cx);
        doc
    }

    fn layout(&mut self) {
        let (rendered, layout) = self
            .pictures
            .preview_layout(&self.clean, |p| self.checks.visible.get(p) == Some(&true));
        self.source = match rendered {
            std::borrow::Cow::Borrowed(_) => self.clean.clone(),
            std::borrow::Cow::Owned(s) => s.into(),
        };
        self.layout = Arc::new(layout);
        self.extensions = markdown::extensions(&self.source, self.live, Prose::Reply(self.size));
        self.extensions = self.media.file_links(
            self.extensions.clone(),
            &self.source,
            &self.files,
            &self.pictures,
            self.size,
        );
        if let Some(session) = self.media.session_for_commands {
            self.extensions = markdown::reply_commands(
                self.extensions.clone(),
                self.size,
                self.live,
                session,
                self.media.place.run,
                self.media.owner.clone(),
            );
        }
        if self.pictures.has_previews() {
            self.extensions = self.media.clone().extend(
                self.extensions.clone(),
                self.pictures.clone(),
                self.layout.clone(),
            );
        }
    }

    // Only the visible Markdown views probe bare filenames. Reuse results while streaming and
    // let a finishing turn check again, as a tool may have just written the referenced file.
    fn check_files(&mut self, cx: &Context<Self>) {
        if self.checks.checking.is_some() {
            return;
        }
        let paths: Vec<_> = self
            .pictures
            .ambiguous_paths()
            .filter(|p| !self.checks.visible.contains_key(*p))
            .map(Path::to_owned)
            .collect();
        if paths.is_empty() {
            return;
        }
        let run = self.media.place.run;
        let live = self.live;
        let owner = self.media.owner.clone();
        let probe = cx.background_spawn(async move {
            let cwd = paths
                .iter()
                .any(|p| p.is_relative())
                .then(|| {
                    Repository::open_reader(data_path())
                        .ok()?
                        .run_directory(run)
                        .ok()
                        .flatten()
                })
                .flatten();
            paths
                .into_iter()
                .map(|path| {
                    let visible = show_named_file(&path, cwd.as_deref());
                    (path, visible)
                })
                .collect::<Vec<_>>()
        });
        self.checks.checking = Some(cx.spawn(async move |weak, cx| {
            let result = probe.await;
            let changed = weak.update(cx, |doc, cx| {
                if doc.media.place.run != run || doc.live != live {
                    return false;
                }
                doc.checks.checking = None;
                let mut changed = false;
                for (p, visible) in result {
                    doc.checks.visible.insert(p, visible);
                    changed |= visible;
                }
                if changed {
                    doc.layout();
                    cx.notify();
                }
                doc.check_files(cx);
                changed
            });
            if matches!(changed, Ok(true)) {
                let _ = owner.update(cx, |app, cx| app.remeasure_transcript_run(run, cx));
            }
        }));
    }
}

impl RenderOnce for Markdown {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let text = if matches!(self.prose, Prose::Prompt(_)) {
            self.text.into()
        } else {
            markdown::github::document_links(self.id.clone(), self.text, self.repository, w, cx)
        };
        let (source, extensions, links, mapping) = if let Some(media) = self.pictures {
            let size = self.prose.size();
            let files = media.project_files(&text, cx);
            let document = |checks, cx: &Context<MediaDocument>| {
                MediaDocument::new(&text, self.live, size, &media, files.clone(), checks, cx)
            };
            let cache = w.use_keyed_state(
                (ElementId::from(self.id.clone()), "picture-targets"),
                cx,
                |_, cx| document(FileChecks::default(), cx),
            );
            let doc = cache.read(cx);
            if doc.original != text.as_ref()
                || doc.live != self.live
                || doc.size != size
                || doc.files != files
                || doc.media.place != media.place
                || doc.media.owner != media.owner
                || doc.media.session_for_commands != media.session_for_commands
            {
                cache.update(cx, |state, cx| {
                    let checks =
                        if state.media.place.run == media.place.run && state.live == self.live {
                            std::mem::take(&mut state.checks)
                        } else {
                            FileChecks::default()
                        };
                    *state = document(checks, cx);
                });
            }
            let doc = cache.read(cx);
            let links = (media.place, media.owner, doc.pictures.clone());
            (
                doc.source.clone(),
                doc.extensions.clone(),
                Some(links),
                (doc.source != doc.clean).then(|| passage::SourceMap {
                    clean: doc.clean.clone(),
                    rendered: doc.source.clone(),
                    layout: doc.layout.clone(),
                }),
            )
        } else if let Some(doc) = self.prepared_prompt {
            (doc.source, doc.extensions, None, None)
        } else {
            let source = markdown::source(&text, self.live, false);
            let extensions = markdown::extensions(&source, self.live, self.prose);
            (source, extensions, None, None)
        };
        let extensions = if self.show_caret {
            extensions.with_prose_suffix(markdown::writing_caret)
        } else {
            extensions
        };
        let extensions = match self.entrance {
            Some((rise, doc)) => rise.decorate(doc, extensions),
            None => extensions,
        };
        let view = w.use_keyed_state(
            (ElementId::from(self.id.clone()), "found-document"),
            cx,
            |_, cx| TextViewState::markdown(&source, cx),
        );
        let previous = view.read(cx).rendered_text();
        let reveal = self.live && !cx.reduce_motion();
        if previous.source() != source.as_ref() {
            let motion = source
                .strip_prefix(previous.source())
                .filter(|_| reveal && !previous.source().is_empty())
                .map(stream_motion)
                .unwrap_or_default();
            view.update(cx, |v, cx| {
                v.set_motion(motion);
                v.set_text(&source, cx);
            });
        }
        if let Some(region) = self.region {
            region.register(self.id.clone(), &view, mapping.clone());
        }
        let applied = w.use_keyed_state((ElementId::from(self.id), "found-ranges"), cx, |_, _| {
            None::<Applied>
        });
        let styled = |view, cx: &gpui_kit::App| {
            let view = style_md(view, extensions, self.prose, cx)
                .when(!reveal, |view| view.motion(TextViewMotion::default()));
            if let Some((place, owner, doc)) = links {
                let previews = doc.clone();
                view.link_tooltip(move |url, w, cx| {
                    if let Some(index) = previews.linked(url) {
                        gpui_kit::component::tooltip::Tooltip::new(format!(
                            "查看 {}",
                            previews.pictures[index].name
                        ))
                        .build(w, cx)
                    } else {
                        links::target_tooltip(url, w, cx)
                    }
                })
                .on_link_click(move |url, _, w, cx| {
                    if let Some(index) = doc.linked(url) {
                        viewer::open(
                            &owner,
                            viewer::Item::Reply(
                                place.markdown(index, &doc.pictures[index]),
                                doc.pictures[index].clone(),
                            ),
                            w,
                            cx,
                        );
                    } else if let Some(url) = web_url(url) {
                        cx.open_url(&url);
                    }
                })
            } else {
                view
            }
        };
        if self.mark.is_none() && self.quote.is_none() {
            if applied.read(cx).is_some() {
                view.update(cx, |v, cx| v.clear_range_highlights(cx));
                applied.update(cx, |cache, _| *cache = None);
            }
            return styled(TextView::new(&view), cx);
        }
        let frame = Applied {
            document: view.read(cx).rendered_text(),
            color: color(self.mark.as_ref().is_some_and(|m| m.selected), cx),
            quote: self.quote,
            quote_color: cx.theme().selection,
            mark: self.mark,
        };
        if applied.read(cx).as_ref() != Some(&frame) {
            let ranges = frame
                .mark
                .as_ref()
                .map(|m| m.query.ranges(frame.document.as_str()))
                .unwrap_or_default();
            let mut highlights = ranges
                .iter()
                .cloned()
                .map(|r| RangeHighlight::new(r, frame.color))
                .collect::<Vec<_>>();
            if let Some(range) = frame
                .quote
                .as_ref()
                .and_then(|s| s.highlight(&frame.document, mapping.as_ref()))
            {
                highlights.push(RangeHighlight::new(range, frame.quote_color));
            }
            view.update(cx, |v, cx| {
                let _ = v.set_range_highlights(highlights, cx);
                if let Some(range) = ranges.first()
                    && let Some(mark) = frame.mark.as_ref().filter(|m| m.reveal_once())
                {
                    let _ = v.measure_range_line(range.clone(), mark.line.clone(), cx);
                }
            });
            applied.update(cx, |cache, _| *cache = Some(frame));
        }
        styled(TextView::new(&view), cx)
    }
}

pub(super) fn prompt(id: String, text: &str, mark: Option<Marks>, cx: &Context<App>) -> AnyElement {
    let selectable = gpui_kit::base::SelectableText::new(SharedString::from(id), text.to_owned());
    let Some(mark) = mark else {
        return selectable.into_any_element();
    };
    let ranges = mark.query.ranges(text);
    let Some(first) = ranges.first().map(|r| r.start) else {
        return selectable.into_any_element();
    };
    let style = HighlightStyle {
        background_color: Some(color(mark.selected, cx)),
        ..Default::default()
    };
    // Let the original selectable run own measurement, hit testing and copy.
    // The matching underlay uses its exact text and inherited wrapping.
    let underlay =
        StyledText::new(text.to_owned()).with_highlights(ranges.into_iter().map(|r| (r, style)));
    let layout = underlay.layout().clone();
    div()
        .relative()
        .child(
            div()
                .absolute()
                .inset_0()
                .text_color(transparent_black())
                .child(underlay),
        )
        .child(selectable)
        .on_children_prepainted(move |_, _, _| {
            if let Some(position) = layout.position_for_index(first)
                && mark.reveal_once()
            {
                let line = Bounds::new(position, size(px(2.), layout.line_height()));
                mark.line.record(line);
            }
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::show_named_file;
    use std::{fs, path::Path};

    #[test]
    fn live_word_stagger_caps_both_prose_and_cjk_bursts() {
        use std::time::Duration;
        for text in [
            "one two 三四".repeat(25),
            "新".repeat(100),
            "word ".repeat(100),
        ] {
            // The mixed sample has 100 words as well: each CJK character is its own unit.
            let motion = super::stream_motion(&text);
            assert_eq!(motion.stream_fade(), Duration::from_millis(420));
            assert_eq!(
                motion.stream_fade_stagger(),
                Duration::from_nanos(200_000_000 / 99)
            );
        }
        assert_eq!(
            super::stream_motion("hello 世界").stream_fade_stagger(),
            Duration::from_millis(10)
        );
    }

    #[test]
    fn bare_name_checks_use_the_turn_directory_and_only_silence_missing_files()
    -> std::io::Result<()> {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root)?;
        let file = root.join("present.png");
        fs::write(&file, [])?;
        assert!(show_named_file(Path::new("present.png"), Some(&root)));
        assert!(show_named_file(&file, None));
        assert!(!show_named_file(Path::new("absent.png"), Some(&root)));
        assert!(!show_named_file(&root.join("absent.png"), None));
        assert!(show_named_file(Path::new("unknown.png"), None));
        fs::remove_dir_all(root)
    }
}
