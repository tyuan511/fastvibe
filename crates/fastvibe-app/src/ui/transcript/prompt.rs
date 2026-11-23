//! A measured disclosure for long prompts, with the same Markdown support as replies.
use super::*;
use fastvibe_core::harness::commands::SlashCommand;
use gpui_kit::base::motion::{Easing, Transition, transition};
use gpui_kit::base::text::MarkdownExtensions;
use gpui_kit::component::FocusableExt;
mod chip_view;
mod chips;
mod files;
pub(super) use files::Files;
pub(in crate::ui) use files::ProjectIndex;

pub(super) struct Sent<'a> {
    pub place: Place,
    pub key: &'a str,
    pub blocks: &'a [ContentBlock],
    pub attachments: &'a [Attachment],
    pub mark: Option<Marks>,
}

#[derive(PartialEq)]
struct Inputs {
    text: String,
    files: files::Files,
    attachments: Vec<Attachment>,
    commands: Vec<SlashCommand>,
    size: TextSize,
}

#[derive(Clone)]
pub(super) struct Prepared {
    pub source: SharedString,
    pub extensions: MarkdownExtensions,
    named: Arc<chips::ChipLayout>,
}

impl Inputs {
    fn prepare(&self, place: Place, owner: WeakEntity<App>, session: Uuid) -> Option<Prepared> {
        let source = markdown::source(&self.text, false, false);
        let resolver = crate::ui::prompt_chips::Resolver {
            root: self.files.root.as_deref(),
            paths: self.files.paths.as_deref(),
            commands: &self.commands,
            attachments: &self.attachments,
        };
        let (source, layout) = chips::ChipLayout::prepare(&source, &resolver)?;
        let named = Arc::new(layout);
        let extensions = markdown::extensions(&source, false, Prose::Prompt(self.size)).plugin(
            chip_view::Chips {
                place,
                owner,
                session,
                layout: named.clone(),
            },
        );
        Some(Prepared {
            source,
            extensions,
            named,
        })
    }
}

const FOLDED_HEIGHT: f32 = 300.;
const HEIGHT_SLACK: f32 = 24.;

fn overflowing_height(height: Pixels) -> Option<Pixels> {
    (height > px(FOLDED_HEIGHT + HEIGHT_SLACK)).then_some(height)
}

// The plain single-line case can shrink to its intrinsic width ("hello" or a short question).
// Formatted content needs the full document renderer, even a single line of inline code.
fn plain_line(text: &str) -> bool {
    if text.is_empty() || text.contains(['\r', '\n']) || text.starts_with(char::is_whitespace) {
        return false;
    }
    use pulldown_cmark::{Event, Options, Parser, Tag};
    let mut events = Parser::new_ext(text, Options::all());
    matches!(events.next(), Some(Event::Start(Tag::Paragraph)))
        && matches!(events.next(), Some(Event::Text(s)) if s.as_ref() == text)
        && matches!(events.next(), Some(Event::End(_)))
        && events.next().is_none()
        && !text.contains("://")
}

impl App {
    pub(super) fn sent_prompt(
        &self,
        sent: Sent<'_>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, HashSet<Uuid>) {
        let Sent {
            place,
            key,
            blocks,
            attachments,
            mark,
        } = sent;
        if attachments.is_empty()
            && let Some(report) = fastvibe_app::presentation::TerminalReport::from_blocks(blocks)
            && let Some(session) = self.controller.snapshot.active_session
        {
            let alive = self.has_reply_terminal(session, report.terminal, cx);
            let terminal = report.terminal;
            let more = report.extra_lines();
            let label = report.first_line().to_owned();
            let chip = Button::new(SharedString::from(format!("{key}-terminal-report")))
                .focus_ring(false)
                .ghost()
                .xsmall()
                .compact()
                .h(tokens::CONTROL_XS)
                .px_0()
                .max_w_full()
                .accessibility_label(format!("运行了 {label}，{}", report.status))
                .tooltip(if alive {
                    "打开此次运行的终端"
                } else {
                    "此次运行的终端已关闭"
                })
                .disabled(!alive)
                .child(
                    tokens::button_row(tokens::TEXT_CAPTION, tokens::BAR_GAP)
                        .child(
                            app_icon("icons/hugeicons/play.svg")
                                .size(tokens::ICON_XS)
                                .text_color(cx.theme().success),
                        )
                        .child("运行了")
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(cx.theme().mono_font_family.clone())
                                .child(label),
                        ),
                )
                .when(more > 0, |b| {
                    b.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("+{more} 行")),
                    )
                })
                .on_click(cx.listener(move |app, _, w, cx| {
                    app.open_reply_terminal(session, terminal, w, cx)
                }));
            return (chip.into_any_element(), HashSet::new());
        }
        let mut named = HashSet::new();
        let text = blocks
            .iter()
            .filter_map(|b| {
                if let ContentBlock::Text { text, .. } = b {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut body = div().flex().flex_col().gap(px(8.)).min_w_0();
        if !text.is_empty() {
            let reveal = mark.as_ref().is_some_and(|m| m.selected);
            let id = format!("{key}-prompt");
            let prose = Prose::Prompt(self.controller.text_size());
            let prepared =
                if (text.starts_with('/') || text.contains(['@', '＠']) || text.contains("://"))
                    && let Some(session) = self.controller.snapshot.active_session
                {
                    let owner = cx.weak_entity();
                    let files = if text.contains(['@', '＠']) {
                        self.prompt_files.update(cx, |files, cx| {
                            files.files(place.run, self, owner.clone(), cx)
                        })
                    } else {
                        Default::default()
                    };
                    let inputs = Inputs {
                        text: text.clone(),
                        files,
                        attachments: attachments.to_vec(),
                        commands: if text.starts_with('/') {
                            self.known_commands()
                        } else {
                            vec![]
                        },
                        size: prose.size(),
                    };
                    let cache = w.use_keyed_state(
                        SharedString::from(format!("{key}-sent-chips")),
                        cx,
                        |_, _| None::<(Inputs, Option<Prepared>)>,
                    );
                    if cache
                        .read(cx)
                        .as_ref()
                        .is_none_or(|(old, _)| old != &inputs)
                    {
                        let doc = inputs.prepare(place.clone(), owner, session);
                        cache.update(cx, |s, _| *s = Some((inputs, doc)));
                    }
                    cache.read(cx).as_ref().and_then(|(_, doc)| doc.clone())
                } else {
                    None
                };
            let content = if let Some(doc) = prepared {
                named = doc.named.named.clone();
                find_marks::Markdown {
                    entrance: None,
                    repository: None,
                    id: id.into(),
                    text,
                    mark,
                    prose,
                    live: false,
                    show_caret: false,
                    region: None,
                    quote: None,
                    pictures: None,
                    prepared_prompt: Some(doc),
                }
                .into_any_element()
            } else if plain_line(&text) {
                find_marks::prompt(id, &text, mark, cx)
            } else if let Some(mark) = mark {
                find_marks::Markdown {
                    entrance: None,
                    repository: None,
                    id: id.into(),
                    text,
                    mark: Some(mark),
                    prose,
                    live: false,
                    show_caret: false,
                    region: None,
                    quote: None,
                    pictures: None,
                    prepared_prompt: None,
                }
                .into_any_element()
            } else {
                self.message_markdown(id.into(), &text, false, prose, cx)
                    .into_any_element()
            };
            body = body.child(self.clamp_prompt(key, content, reveal, w, cx));
        }
        let mut references = blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| !matches!(b, ContentBlock::Text { .. }))
            .peekable();
        if references.peek().is_some() {
            body = body.child(self.render_blocks_marked(
                place,
                key,
                references,
                PassageStyle::default(),
                cx,
            ));
        }
        (body.into_any_element(), named)
    }

    fn clamp_prompt(
        &self,
        key: &str,
        content: AnyElement,
        reveal: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = format!("{key}-full");
        let measured =
            w.use_keyed_state(SharedString::from(format!("{key}-height")), cx, |_, _| {
                None::<Pixels>
            });
        let full_height = *measured.read(cx);
        let expanded = reveal || self.expanded_details.contains(&key);
        let progress = transition(
            (ElementId::from(SharedString::from(key.clone())), "expand"),
            f32::from(expanded),
            Transition::new(Duration::from_millis(180))
                .easing(Easing::cubic_bezier(0.16, 1., 0.3, 1.).expect("valid CSS curve")),
            w,
            cx,
        );
        let scroller = self.scroller.clone();
        let surface = cx.theme().background.blend(cx.theme().accent);
        let crop = div()
            .relative()
            .min_w_0()
            .overflow_hidden()
            .when_some(
                full_height.filter(|_| !reveal && progress < 1.),
                |r, full| r.max_h(px(FOLDED_HEIGHT) + (full - px(FOLDED_HEIGHT)) * progress),
            )
            .child(div().min_w_0().flex_shrink_0().child(content))
            .on_children_prepainted(move |bounds, w, cx| {
                let Some(first) = bounds.first() else {
                    return;
                };
                let height = overflowing_height(first.size.height);
                if *measured.read(cx) != height {
                    let measured = measured.clone();
                    let scroller = scroller.clone();
                    w.defer(cx, move |_, cx| {
                        if *measured.read(cx) != height {
                            measured.update(cx, |value, cx| {
                                *value = height;
                                cx.notify();
                            });
                            scroller.update(cx, |s, cx| s.remeasure(cx));
                        }
                    });
                }
            })
            .when(full_height.is_some() && !expanded, |r| {
                r.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(56.))
                        .bg(linear_gradient(
                            0.,
                            linear_color_stop(surface, 0.),
                            linear_color_stop(surface.alpha(0.), 1.),
                        )),
                )
            });
        div()
            .flex()
            .flex_col()
            .items_start()
            .min_w_0()
            .child(crop)
            .when(full_height.is_some() && !reveal, |r| {
                r.child(
                    Button::new(SharedString::from(format!("{key}-toggle")))
                        .focus_ring(false)
                        .ghost()
                        .xsmall()
                        .mt(px(4.))
                        .mx(px(-6.))
                        .mb(px(-2.))
                        .h(tokens::CONTROL_XS)
                        .px(px(8.))
                        .accessibility_label(if expanded {
                            "收起消息正文"
                        } else {
                            "展开消息全文"
                        })
                        .text_color(cx.theme().muted_foreground)
                        .child(tokens::button_label(
                            if expanded { "收起" } else { "显示更多" },
                            tokens::TEXT_CAPTION,
                        ))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if !app.expanded_details.remove(&key) {
                                app.expanded_details.insert(key.clone());
                            }
                            app.scroller.update(cx, |s, cx| s.remeasure(cx));
                            cx.notify();
                        })),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{overflowing_height, plain_line, px};

    #[test]
    fn a_wrapped_prompt_only_folds_when_it_exceeds_the_slack_at_current_zoom() {
        assert_eq!(overflowing_height(px(300.)), None);
        assert_eq!(overflowing_height(px(324.)), None);
        assert_eq!(overflowing_height(px(325.)), Some(px(325.)));
    }
    #[test]
    fn plain_prompts_keep_intrinsic_width_and_formatted_prompts_use_markdown() {
        for simple in [
            "hello",
            "中文，能帮我吗？",
            "file_name.rs",
            "what happened?",
        ] {
            assert!(plain_line(simple), "{simple}");
        }
        for rich in [
            "**bold**",
            "`cargo test`",
            "- one",
            "# heading",
            "a\nb",
            "    command",
            "[link](https://example.org)",
            "$x^2$",
        ] {
            assert!(!plain_line(rich), "{rich}");
        }
    }
}
