//! Native execution rows. Details are built only for the steps the reader opens.
use super::*;
use fastvibe_app::presentation::tool_output::{
    self, Printed, ResultFormat, ResultPart, ResultText, ShellResult, Tone,
};
use gpui_kit::base::SelectableText;
use gpui_kit::component::FocusableExt;
use gpui_kit::component::menu::PopupMenu;
use std::{ops::Range, time::Instant};

struct ToolContent<'a> {
    tool: &'a ToolView,
    place: Place,
    key: String,
    kind: ToolKind,
    task_prompt: Option<&'a str>,
    command: Option<&'a str>,
    input_visible: bool,
    previews: Vec<fastvibe_app::presentation::pictures::NamedPreview>,
    pictures: Vec<(Place, Picture)>,
}

impl<'a> ToolContent<'a> {
    fn new(run_id: Uuid, index: usize, tool: &'a ToolView) -> Self {
        let place = Place::new(run_id, PictureEntry::Tool(index));
        let key = step_item_key(&StepItem::Tool { run_id, index });
        let kind = effective_tool_kind(tool);
        let task_prompt = tool
            .input
            .as_ref()
            .and_then(|v| v["prompt"].as_str().or(v["description"].as_str()))
            .map(str::trim)
            .filter(|p| !p.is_empty());
        let command = tool_output::command(tool);
        let input_visible = match (&kind, &tool.input) {
            (ToolKind::Agent, _) => task_prompt.is_some(),
            (ToolKind::Command, Some(v)) if command.is_some() => {
                v.as_object().is_some_and(|args| {
                    args.keys()
                        .any(|k| !matches!(k.as_str(), "command" | "cmd" | "cwd" | "description"))
                })
            }
            (ToolKind::Read | ToolKind::ListFiles, Some(v))
                if tool_output::read_path(tool).is_some() =>
            {
                v.as_object().is_none_or(|args| {
                    args.keys()
                        .any(|k| !matches!(k.as_str(), "path" | "file_path"))
                })
            }
            (ToolKind::FileChange, Some(input)) if !tool.files.is_empty() && input.is_array() => {
                false
            }
            (_, Some(v)) => !v.is_null() && !v.as_object().is_some_and(|args| args.is_empty()),
            (_, None) => tool
                .input_text
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
        };
        let media = ToolPictures::positions(tool);
        let previews = media.previews;
        let pictures = place.positions(media.pictures);
        Self {
            tool,
            place,
            key,
            kind,
            task_prompt,
            command,
            input_visible,
            previews,
            pictures,
        }
    }

    fn has_details(&self) -> bool {
        let Self {
            tool,
            kind,
            command,
            input_visible,
            previews,
            ..
        } = self;
        !previews.is_empty()
            || *input_visible
            || command
                .is_some_and(|cmd| *kind != ToolKind::Command || tool_output::long_command(cmd))
            || !tool.files.is_empty()
            || tool_output::result_blocks(tool).next().is_some()
            || [
                &tool.combined_output,
                &tool.stdout,
                &tool.stderr,
                &tool.error,
            ]
            .into_iter()
            .any(|v| v.as_ref().is_some_and(|s| !s.is_empty()))
            || tool.progress.is_some()
            || tool.server.is_some()
            || *kind == ToolKind::Command && tool.display_status() == ToolStatus::Failed
    }
}

pub(super) struct ToolDisclosure {
    failed: bool,
    automatic: bool,
}

#[derive(Clone)]
pub(super) enum ToggleState {
    Tool(Entity<ToolDisclosure>),
    Group(Entity<disclosure::GroupOpening>),
}

impl ToolDisclosure {
    fn observe(&mut self, failed: bool, manually_open: bool) {
        if failed != self.failed {
            self.automatic = failed && !manually_open;
            self.failed = failed;
        }
    }
}

struct LiveTime {
    ms: u64,
    at: Instant,
    prefix: bool,
    _tick: Task<()>,
}

fn clock_text(ms: u64, live: bool, prefix: bool) -> String {
    let label = fastvibe_app::presentation::step_time(ms, live);
    if prefix { format!("· {label}") } else { label }
}

impl Render for LiveTime {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(clock_text(
            self.ms.saturating_add(self.at.elapsed().as_millis() as u64),
            true,
            self.prefix,
        ))
    }
}

#[derive(IntoElement)]
struct RunningTime {
    key: SharedString,
    ms: u64,
    at: Instant,
    prefix: bool,
}

impl RenderOnce for RunningTime {
    fn render(self, window: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        // Keep the ticking view separate from the row's keyed state so a tenth of a
        // second only invalidates the text, including when many tools run together.
        let clock = window
            .use_keyed_state(self.key, cx, |_, cx| {
                cx.new(|cx| {
                    let tick = cx.spawn(async move |clock, cx| {
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(100))
                                .await;
                            if clock.update(cx, |_, cx| cx.notify()).is_err() {
                                break;
                            }
                        }
                    });
                    LiveTime {
                        ms: self.ms,
                        at: self.at,
                        prefix: self.prefix,
                        _tick: tick,
                    }
                })
            })
            .read(cx)
            .clone();
        clock.update(cx, |clock, _| {
            clock.ms = self.ms;
            clock.at = self.at;
            clock.prefix = self.prefix;
        });
        clock
    }
}

pub(super) fn time_label(key: &str, ms: u64, at: Instant, live: bool, prefix: bool) -> Div {
    let element = if live {
        RunningTime {
            key: format!("{key}-clock").into(),
            ms,
            at,
            prefix,
        }
        .into_any_element()
    } else {
        clock_text(ms, false, prefix).into_any_element()
    };
    div()
        .flex_shrink_0()
        .font_features(tabular_numbers())
        .child(element)
}

#[derive(Clone)]
struct TerminalAction {
    owner: WeakEntity<App>,
    session: Uuid,
    command: SharedString,
}
impl TerminalAction {
    fn open(&self, w: &mut Window, cx: &mut gpui_kit::App) {
        let _ = self.owner.update(cx, |app, cx| {
            if app.controller.snapshot.active_session == Some(self.session) {
                app.new_terminal(Some(self.command.clone()), w, cx);
            }
        });
    }

    fn menu(&self, menu: PopupMenu) -> PopupMenu {
        let action = self.clone();
        let command = self.command.clone();
        menu.item(
            PopupMenuItem::new("在终端中打开命令").on_click(move |_, w, cx| action.open(w, cx)),
        )
        .item(PopupMenuItem::new("复制命令").on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(command.to_string()))
        }))
    }
}

#[derive(IntoElement)]
struct Section {
    key: String,
    title: &'static str,
    copy: Option<SharedString>,
    terminal: Option<TerminalAction>,
    error: Option<String>,
    body: AnyElement,
}
pub(super) const SECTION_LEFT: Pixels = px(10.);
pub(super) const SECTION_RIGHT: Pixels = px(14.);

/// Resolve the recorded result only when its disclosure needs a body. Closing
/// can keep the same content selectable until the measured fold finishes.
#[derive(IntoElement)]
pub(super) struct OutputBody {
    pub owner: WeakEntity<App>,
    pub run: Uuid,
    pub index: usize,
    pub key: String,
}

impl RenderOnce for OutputBody {
    fn render(self, _: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        self.owner
            .update(cx, |app, cx| {
                let message = app
                    .controller
                    .view
                    .as_ref()?
                    .runs
                    .iter()
                    .find(|r| r.run_id == self.run)?
                    .view
                    .messages
                    .get(self.index)?;
                Some(
                    app.result_sections(
                        Place::new(self.run, PictureEntry::Output(self.index)),
                        &self.key,
                        ResultFormat::Markdown,
                        message
                            .value
                            .blocks
                            .iter()
                            .enumerate()
                            .map(|(i, b)| ResultPart::Block(i, b)),
                        cx,
                    ),
                )
            })
            .ok()
            .flatten()
            .unwrap_or_else(div)
    }
}
impl RenderOnce for Section {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .min_h(px(24.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(10.))
                    .line_height(px(16.))
                    .text_color(muted)
                    .child(self.title)
                    .when_some(self.error, |r, s| {
                        r.child(
                            div()
                                .text_size(px(11.))
                                .text_color(cx.theme().danger)
                                .child(s),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .when_some(self.terminal, |r, a| {
                                r.child(
                                    Button::new(SharedString::from(format!(
                                        "{}-terminal",
                                        self.key
                                    )))
                                    .focus_ring(false)
                                    .small()
                                    .compact()
                                    .ghost()
                                    .size(px(24.))
                                    .p_0()
                                    .rounded(px(6.))
                                    .bg(cx.theme().popover)
                                    .shadow(palette::tool_shadow(cx, 1.))
                                    .accessibility_label("在终端中打开命令")
                                    .tooltip("在终端中打开命令")
                                    .child(
                                        app_icon("icons/hugeicons/computer-terminal.svg")
                                            .size(crate::ui::tokens::ICON_SM),
                                    )
                                    .on_click(move |_, w, cx| a.open(w, cx)),
                                )
                            })
                            .when_some(self.copy, |r, text| {
                                r.child(
                                    markdown::copy_action(
                                        &self.key,
                                        "复制完整内容",
                                        text,
                                        24.,
                                        w,
                                        cx,
                                    )
                                    .rounded(px(6.))
                                    .bg(cx.theme().popover)
                                    .shadow(palette::tool_shadow(cx, 1.)),
                                )
                            }),
                    ),
            )
            .child(self.body)
    }
}
pub(super) fn literal(key: &str, value: SharedString, cx: &gpui_kit::App) -> Div {
    div()
        .min_w_0()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(12.))
        .line_height(px(20.))
        .child(SelectableText::new(
            SharedString::from(key.to_owned()),
            value,
        ))
}

fn styled_output(key: &str, printed: &Printed, range: Range<usize>, cx: &Context<App>) -> Div {
    let text: SharedString = printed.text[range.clone()].to_owned().into();
    let styles = printed.styles.iter().filter_map(|(r, tone)| {
        let start = r.start.max(range.start);
        let end = r.end.min(range.end);
        (start < end).then(|| {
            let mut style = HighlightStyle::default();
            match tone {
                Tone::Red => style.color = Some(cx.theme().danger),
                Tone::Green => style.color = Some(cx.theme().success),
                Tone::Dim => style.color = Some(cx.theme().muted_foreground),
                Tone::Bold => style.font_weight = Some(FontWeight::BOLD),
            }
            (start - range.start..end - range.start, style)
        })
    });
    // The styled run paints the colors; the unwrapped native text above it owns selection.
    div().min_w_0().w_full().child(
        div()
            .id(SharedString::from(format!("{key}-scroll")))
            .overflow_x_scroll()
            .flex()
            .child(
                div()
                    .flex_shrink_0()
                    .relative()
                    .whitespace_nowrap()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .child(StyledText::new(text.clone()).with_highlights(styles))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .text_color(transparent_black())
                            .child(SelectableText::new(
                                SharedString::from(key.to_owned()),
                                text,
                            )),
                    ),
            ),
    )
}

/// Keep the leaf visible when a long path has to give up room to the tool's
/// status and elapsed time. A history entry can have either platform's separators.
fn path_parts(path: &str) -> (&str, &str) {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let split = trimmed.rfind(['/', '\\']).map_or(0, |i| i + 1);
    path.split_at(split)
}

impl App {
    pub(in crate::ui) fn detail_toggle(
        &self,
        key: &str,
        label: String,
        cx: &Context<Self>,
    ) -> Button {
        let key = key.to_owned();
        Button::new(SharedString::from(format!("{key}-toggle")))
            .focus_ring(false)
            .ghost()
            .xsmall()
            .compact()
            .h(px(22.))
            .px(px(4.))
            .text_color(cx.theme().muted_foreground)
            .accessibility_label(label.clone())
            .child(tokens::button_label(label, tokens::TEXT_CAPTION))
            .on_click(cx.listener(move |app, _, _, cx| app.toggle_step(&key, cx)))
    }
    pub(in crate::ui) fn toggle_step(&mut self, key: &str, cx: &mut Context<Self>) {
        self.set_step_open(key, !self.expanded_details.contains(key), cx);
    }
    fn set_step_open(&mut self, key: &str, open: bool, cx: &mut Context<Self>) {
        if open {
            self.expanded_details.insert(key.to_owned());
        } else {
            self.expanded_details.remove(key);
        }
        self.scroller
            .update(cx, |s, cx| s.remeasure_items(0..s.item_count(), cx));
        cx.notify();
    }
    pub(super) fn step_disclosure(
        &self,
        head: Stateful<Div>,
        key: &str,
        title: &str,
        open: bool,
        state: Option<ToggleState>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let key = key.to_owned();
        let toggle = move |app: &mut App, window: &Window, cx: &mut Context<App>| {
            match &state {
                Some(ToggleState::Tool(tool)) => {
                    tool.update(cx, |state, _| state.automatic = false)
                }
                Some(ToggleState::Group(group)) => group.update(cx, |state, _| {
                    state.toggle(!open, window.viewport_size().height, Instant::now())
                }),
                None => {}
            }
            app.set_step_open(&key, !open, cx);
        };
        let keyboard_toggle = toggle.clone();
        head.key_context(WORKSPACE_CONTROLS)
            .tab_index(0)
            .role(accesskit::Role::Button)
            .aria_expanded(open)
            .aria_label(format!("{}，{}", if open { "收起" } else { "展开" }, title))
            .focus_visible(|s| s.bg(cx.theme().secondary))
            .cursor_pointer()
            .when(!open, |r| r.hover(|s| s.bg(cx.theme().secondary)))
            .on_key_down(cx.listener(move |app, e: &KeyDownEvent, w, cx| {
                if !e.keystroke.modifiers.modified()
                    && matches!(e.keystroke.key.as_str(), "enter" | "space")
                {
                    keyboard_toggle(app, w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_click(cx.listener(move |app, _, w, cx| toggle(app, w, cx)))
    }
    pub(super) fn tool_card(
        &self,
        run_id: Uuid,
        index: usize,
        tool: &ToolView,
        rail: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = ToolContent::new(run_id, index, tool);
        let key = content.key.as_str();
        let kind = &content.kind;
        let counts = (0..tool.files.len()).try_fold((0, 0), |(a, d), i| {
            self.edit_line_counts(run_id, index, i)
                .map(|(x, y)| (a + x, d + y))
        });
        let status = tool.display_status();
        let terminal = self.tool_terminal(content.command, cx);
        let has_body = content.has_details();
        let failed = status == ToolStatus::Failed;
        let working = matches!(status, ToolStatus::Running | ToolStatus::Pending);
        let manually_open = self.expanded_details.contains(key);
        let disclosure =
            window.use_keyed_state(SharedString::from(format!("{key}-failure")), cx, |_, _| {
                ToolDisclosure {
                    failed,
                    automatic: false,
                }
            });
        disclosure.update(cx, |d, _| d.observe(failed, manually_open));
        let open = has_body && (manually_open || disclosure.read(cx).automatic);
        let root = self
            .prompt_files
            .update(cx, |index, _| index.origin(run_id, self));
        let (name, target) = fastvibe_app::presentation::tool_heading(tool, root.as_deref());
        let title = target
            .as_deref()
            .map_or_else(|| name.clone(), |target| format!("{name} {target}"));
        let first = title.lines().next().unwrap_or(&title).to_owned();
        let muted = cx.theme().muted_foreground;
        let now = Instant::now();
        let elapsed = self.controller.tool_elapsed(run_id, index, now);
        let elapsed = if working {
            elapsed
        } else {
            tool.reported_duration().or(elapsed)
        };
        let focus = window
            .use_keyed_state(
                SharedString::from(format!("{key}-disclosure-focus")),
                cx,
                |_, cx| cx.focus_handle(),
            )
            .read(cx)
            .clone();
        let focused = focus.is_focused(window);
        let group = SharedString::from(format!("{key}-head"));
        let chevron = || {
            let side = px(if rail { 12. } else { 16. });
            div().size(side).flex_shrink_0().text_color(muted).child(
                app_icon(if open {
                    "icons/hugeicons/arrow-down.svg"
                } else {
                    "icons/hugeicons/arrow-right.svg"
                })
                .size(side),
            )
        };
        let head = div()
            .id(SharedString::from(format!("{key}-row")))
            .key_context(WORKSPACE_CONTROLS)
            .group(group.clone())
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(30.))
            .px(px(10.))
            .rounded(px(10.))
            .when(has_body, |r| {
                self.step_disclosure(
                    r.track_focus(&focus),
                    key,
                    &first,
                    open,
                    Some(ToggleState::Tool(disclosure)),
                    cx,
                )
            })
            .when(!rail, |r| {
                r.child(chevron().mr(px(2.)).when(!has_body, |c| c.opacity(0.)))
            })
            .child(step_icon(
                palette::step_icon_path(&StepIcon::for_tool(tool)),
                12.,
                cx,
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .child(step_label(
                        key,
                        "name",
                        name.lines().next().unwrap_or(&name),
                        working,
                        cx,
                    )),
            )
            .when_some(target.as_deref().and_then(|s| s.lines().next()), |r, s| {
                let path = matches!(
                    kind,
                    ToolKind::Read | ToolKind::ListFiles | ToolKind::FileChange
                );
                let label = div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(px(12.))
                    .when(path || *kind == ToolKind::Command, |d| {
                        d.font_family(cx.theme().mono_font_family.clone())
                    })
                    .text_color(if working {
                        cx.theme().foreground
                    } else {
                        muted
                    });
                if path {
                    let (folder, leaf) = path_parts(s);
                    r.child(
                        label
                            .flex()
                            .items_center()
                            .when(!folder.is_empty(), |d| {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .child(step_label(key, "folder", folder, working, cx)),
                                )
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .max_w_full()
                                    .truncate()
                                    .child(step_label(key, "target", leaf, working, cx)),
                            ),
                    )
                } else {
                    r.child(
                        label
                            .truncate()
                            .child(step_label(key, "target", s, working, cx)),
                    )
                }
            })
            .when_some(counts.filter(|c| *c != (0, 0)), |r, c| {
                r.child(super::changes::line_counts(c, cx))
            })
            .when(rail, |r| r.child(div().flex_1()))
            .when(failed, |r| {
                r.child(
                    div()
                        .flex_shrink_0()
                        .rounded(crate::ui::tokens::RADIUS_SM)
                        .h(px(18.))
                        .px(px(6.))
                        .text_size(px(11.))
                        .line_height(px(18.))
                        .bg(palette::tint(cx.theme().danger, 0.10))
                        .text_color(cx.theme().danger)
                        .child("失败"),
                )
            })
            .when(
                matches!(status, ToolStatus::Stopped | ToolStatus::Interrupted),
                |r| {
                    r.child(
                        div()
                            .text_size(crate::ui::tokens::TEXT_CAPTION)
                            .text_color(muted)
                            .child(if status == ToolStatus::Interrupted {
                                "已中断"
                            } else {
                                "已停止"
                            }),
                    )
                },
            )
            .when_some(
                elapsed.filter(|_| working || status == ToolStatus::Completed),
                |r, ms| {
                    r.child(
                        time_label(key, ms, now, working, !rail)
                            .text_size(crate::ui::tokens::TEXT_CAPTION)
                            .text_color(muted),
                    )
                },
            )
            .when(rail && has_body, |r| {
                r.child(
                    chevron()
                        .opacity(if open || focused { 1. } else { 0. })
                        .group_hover(group, |s| s.opacity(1.)),
                )
            })
            .tooltip(move |_, cx| {
                cx.new(|_| gpui_kit::component::tooltip::Tooltip::new(title.clone()))
                    .into()
            });
        let header = if let Some(action) = terminal {
            head.context_menu(move |menu, _, _| action.menu(menu))
                .into_any_element()
        } else {
            head.into_any_element()
        };
        let fold = disclosure::Fold::sample(key, open, true, window, cx);
        let mut card = fold.card(rail, cx).child(
            div()
                .flex()
                .items_center()
                .min_w_0()
                .gap(px(4.))
                .child(div().min_w_0().flex_1().child(header))
                .when(!open, |row| {
                    row.children(self.picture_strip(key, content.pictures.clone(), cx))
                }),
        );
        if open || fold.visible() {
            let body = div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(12.))
                .pl(SECTION_LEFT)
                .pr(SECTION_RIGHT)
                .pt(px(10.))
                .pb(px(14.))
                .border_t(px(0.5))
                .border_color(cx.theme().border);
            card = card.child(fold.body(self.tool_details(body, content, root.as_deref(), cx)));
        }
        card.into_any_element()
    }

    fn tool_terminal(&self, command: Option<&str>, cx: &Context<Self>) -> Option<TerminalAction> {
        command
            .zip(self.controller.snapshot.active_session)
            .map(|(text, session)| TerminalAction {
                owner: cx.weak_entity(),
                session,
                command: text.to_owned().into(),
            })
    }

    pub(in crate::ui) fn approval_execution(
        &self,
        body: Div,
        run: Uuid,
        index: usize,
        tool: &ToolView,
        cx: &mut Context<Self>,
    ) -> Div {
        let root = self
            .prompt_files
            .update(cx, |index, _| index.origin(run, self));
        let content = ToolContent::new(run, index, tool);
        let (verb, target) = fastvibe_app::presentation::tool_heading(tool, root.as_deref());
        let heading = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .pt(px(8.))
            .border_t(px(0.5))
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(verb),
            )
            .when_some(target, |row, target| {
                row.child(
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(12.))
                        .child(SelectableText::new(
                            SharedString::from(format!("{}-approved-target", content.key)),
                            target,
                        )),
                )
            });
        let body = if let Some(action) = self.tool_terminal(content.command, cx) {
            body.child(
                heading
                    .id(SharedString::from(format!("{}-execution", content.key)))
                    .context_menu(move |menu, _, _| action.menu(menu)),
            )
        } else {
            body.child(heading)
        };
        self.tool_details(body, content, root.as_deref(), cx)
    }

    pub(in crate::ui) fn approval_execution_status(
        &self,
        run: Uuid,
        index: usize,
        tool: &ToolView,
        cx: &Context<Self>,
    ) -> Div {
        let status = tool.display_status();
        let color = match status {
            ToolStatus::Failed => cx.theme().danger,
            ToolStatus::Completed => cx.theme().success,
            _ => cx.theme().muted_foreground,
        };
        let label = match status {
            ToolStatus::Pending => "等待执行",
            ToolStatus::Running => "执行中",
            ToolStatus::Completed => "执行完成",
            ToolStatus::Failed => "执行失败",
            ToolStatus::Stopped => "已停止",
            ToolStatus::Interrupted => "已中断",
        };
        let now = Instant::now();
        let running = status == ToolStatus::Running;
        let tracked = self.controller.tool_elapsed(run, index, now);
        let elapsed = if running {
            tracked
        } else {
            tool.reported_duration().or(tracked)
        };
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(4.))
            .text_size(px(12.))
            .text_color(color)
            .child(label)
            .when_some(
                elapsed.filter(|_| status != ToolStatus::Pending),
                |d, ms| {
                    let key = format!("{run}-approval-execution-{index}");
                    d.child(
                        time_label(&key, ms, now, running, true)
                            .text_color(cx.theme().muted_foreground),
                    )
                },
            )
    }

    fn tool_details(
        &self,
        mut body: Div,
        content: ToolContent<'_>,
        root: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> Div {
        let ToolContent {
            tool,
            place,
            key,
            kind,
            task_prompt,
            command,
            input_visible,
            previews,
            pictures,
        } = content;
        let key = key.as_str();
        let terminal = self.tool_terminal(command, cx);
        if kind == ToolKind::Command {
            body = body.children(self.shell_sections(place.clone(), key, tool, terminal, cx));
        } else {
            let parts = tool_output::result_parts(tool);
            if !parts.is_empty() {
                body = body.child(self.result_sections(
                    place.clone(),
                    key,
                    ResultFormat::for_tool(&kind, tool),
                    parts,
                    cx,
                ));
            }
            if let Some(cmd) = command {
                body = body.child(Section {
                    key: format!("{key}-command"),
                    title: "命令",
                    copy: Some(cmd.to_owned().into()),
                    terminal,
                    error: tool
                        .exit_code
                        .filter(|n| *n != 0)
                        .map(|n| format!("退出码 {n}")),
                    body: self.render_command_preview(cmd, tool.cwd.as_deref(), cx),
                });
            }
        }
        if kind == ToolKind::Agent {
            if let Some(prompt) = task_prompt {
                body = body.child(self.md(format!("{key}-prompt"), prompt.to_owned(), cx));
            }
        } else if input_visible && let Some(input) = tool_input_preview(tool) {
            body = body.child(Section {
                key: format!("{key}-input"),
                title: "输入",
                copy: Some(input.clone().into()),
                terminal: None,
                error: None,
                body: code(&format!("{key}-args"), &input, cx).into_any_element(),
            });
        }
        for (i, file) in tool.files.iter().enumerate() {
            let key = format!("{key}-file-{i}");
            body = body.child(Section {
                body: self.file_change(
                    &key,
                    file,
                    diff::FileChangeLayout::ToolSection { directory: root },
                    cx,
                ),
                key,
                title: "文件变更",
                copy: None,
                terminal: None,
                error: None,
            });
        }
        for (i, preview) in previews.into_iter().enumerate() {
            use fastvibe_app::presentation::pictures::NamedPreview;
            match preview {
                NamedPreview::Picture(index) => {
                    let (place, picture) = pictures[index].clone();
                    body = body.child(PictureCard {
                        key: format!("{key}-file-image-{i}"),
                        place,
                        picture,
                        alt: None,
                        owner: cx.weak_entity(),
                    });
                }
                NamedPreview::Playable(path, kind) => {
                    body = body.child(media::named_player(
                        format!("{key}-file-media-{i}"),
                        path,
                        kind,
                        place.clone(),
                        cx.weak_entity(),
                    ));
                }
            }
        }
        if let Some(server) = &tool.server {
            body = body.child(note(format!("工具服务 · {server}"), cx));
        }
        if let Some(p) = &tool.progress {
            body = body.child(note(progress(p), cx));
        }
        if kind != ToolKind::Mcp
            && let Some(error) = &tool.error
            && !tool.output_represents(error)
            && tool.combined_output.as_ref() != Some(error)
            && tool.stderr.as_ref() != Some(error)
            && tool.stdout.as_ref() != Some(error)
            && (kind != ToolKind::Command
                || [&tool.combined_output, &tool.stderr, &tool.stdout]
                    .into_iter()
                    .flatten()
                    .any(|s| !s.is_empty())
                || tool
                    .output
                    .iter()
                    .any(|b| matches!(b,ContentBlock::Text{text,..} if !text.is_empty())))
        {
            body = body.child(
                div()
                    .text_size(px(12.))
                    .text_color(cx.theme().danger)
                    .child(error.clone()),
            );
        }
        body
    }

    fn shell_sections(
        &self,
        place: Place,
        key: &str,
        t: &ToolView,
        terminal: Option<TerminalAction>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let mut shell = Vec::new();
        if let Some(command) = tool_output::command(t).filter(|s| tool_output::long_command(s)) {
            let command_key = format!("{key}-command");
            let full: SharedString = command.to_owned().into();
            let text = full.clone();
            let text_key = format!("{key}-command-text");
            let body = self.detail_preview_rows(
                &command_key,
                clamp::PreviewKind::Command,
                command.lines().count(),
                move |prefix, cx| {
                    let visible = prefix.map_or(text.clone(), |rows| {
                        let end = text
                            .match_indices('\n')
                            .nth(rows - 1)
                            .map_or(text.len(), |(i, _)| i);
                        text[..end].to_owned().into()
                    });
                    literal(&text_key, visible, cx).into_any_element()
                },
                cx,
            );
            shell.push(
                Section {
                    key: command_key,
                    title: "命令",
                    copy: Some(full),
                    terminal: None,
                    error: None,
                    body: body.into_any_element(),
                }
                .into_any_element(),
            );
        }
        let result = ShellResult::from_tool(t);
        if !result.body.is_empty() || result.failed {
            let output_key = format!("{key}-output");
            let (start, earlier) = result.printed.tail(result.body.start, result.body.end);
            let all = self.expanded_details.contains(&output_key);
            let mut output = div().min_w_0().flex().flex_col().items_start();
            if earlier > 0 {
                output = output.child(self.detail_toggle(
                    &output_key,
                    if all {
                        "收起早先的输出".into()
                    } else {
                        format!("查看前 {earlier} 行")
                    },
                    cx,
                ));
            }
            output = if result.body.is_empty() {
                output.child(note("没有输出", cx))
            } else {
                output.child(styled_output(
                    &format!("{key}-stdout"),
                    &result.printed,
                    if all {
                        result.body.clone()
                    } else {
                        start..result.body.end
                    },
                    cx,
                ))
            };
            shell.push(
                Section {
                    key: output_key,
                    title: "输出",
                    terminal,
                    error: result.failed.then(|| {
                        result
                            .exit
                            .filter(|n| *n != 0)
                            .map_or_else(|| "失败".into(), |n| format!("退出码 {n}"))
                    }),
                    copy: (!result.body.is_empty())
                        .then(|| result.printed.text[result.body.clone()].to_owned().into()),
                    body: output.into_any_element(),
                }
                .into_any_element(),
            );
        }
        if !result.extras.is_empty() {
            shell.push(
                self.result_sections(place, key, ResultFormat::Markdown, result.extras, cx)
                    .into_any_element(),
            );
        }
        shell
    }

    pub(super) fn result_sections<'a>(
        &self,
        place: Place,
        key: &str,
        format: ResultFormat<'_>,
        parts: impl IntoIterator<Item = ResultPart<'a>>,
        cx: &Context<Self>,
    ) -> Div {
        let read = matches!(format, ResultFormat::File(_));
        let mut result = div().min_w_0().flex().flex_col().gap(px(12.));
        for part in parts {
            let element = match part {
                ResultPart::Block(i, ContentBlock::Text { text, citations }) => {
                    if text.is_empty() && citations.is_empty() {
                        continue;
                    }
                    self.result_section(
                        place.run,
                        format!("{key}-result-{i}"),
                        if read { "文件内容" } else { "结果" },
                        format.present(text),
                        citations,
                        cx,
                    )
                }
                ResultPart::Failure(message) => self.result_section(
                    place.run,
                    format!("{key}-failure-result"),
                    "结果",
                    ResultFormat::Markdown.present(&message),
                    &[],
                    cx,
                ),
                ResultPart::Block(i, ContentBlock::Structured(value)) => self.result_section(
                    place.run,
                    format!("{key}-result-{i}"),
                    "结果",
                    ResultFormat::Json.present(&pretty(value)),
                    &[],
                    cx,
                ),
                ResultPart::Block(i, block) => self.render_blocks_marked(
                    place.clone(),
                    &format!("{key}-media"),
                    std::iter::once((i, block)),
                    PassageStyle::default(),
                    cx,
                ),
                ResultPart::Stdout(text) | ResultPart::Combined(text) => {
                    let format = if read { format } else { ResultFormat::Literal };
                    let name = if matches!(part, ResultPart::Combined(_)) {
                        "combined"
                    } else {
                        "stdout"
                    };
                    self.result_section(
                        place.run,
                        format!("{key}-{name}"),
                        if read { "文件内容" } else { "输出" },
                        format.present(text),
                        &[],
                        cx,
                    )
                }
                ResultPart::Stderr(text) => self.result_section(
                    place.run,
                    format!("{key}-stderr"),
                    "标准错误",
                    ResultFormat::Literal.present(text),
                    &[],
                    cx,
                ),
            };
            result = result.child(element);
        }
        result
    }

    fn result_section(
        &self,
        run: Uuid,
        key: String,
        label: &'static str,
        content: ResultText<'_>,
        citations: &[Citation],
        cx: &Context<Self>,
    ) -> AnyElement {
        let text = self.message_markdown(
            format!("{key}-document").into(),
            &content.markdown,
            false,
            Prose::ToolResult,
            cx,
        );
        let body = with_citations(
            div()
                .min_w_0()
                .font_family(cx.theme().font_family.clone())
                .child(text),
            run,
            &key,
            citations,
            cx,
        );
        let body = self.detail_preview(&key, clamp::PreviewKind::Result, body, cx);
        Section {
            key,
            title: label,
            copy: (!content.copy.is_empty()).then(|| content.copy.into_owned().into()),
            terminal: None,
            error: None,
            body: body.into_any_element(),
        }
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::ToolDisclosure;

    #[test]
    fn narrowing_a_tool_row_preserves_the_filename_and_trailing_slash() {
        for (path, folder, leaf) in [
            ("src/deep/实现.rs", "src/deep/", "实现.rs"),
            (r"C:\src\docs\", r"C:\src\", r"docs\"),
            ("src/", "", "src/"),
            ("/", "", "/"),
            ("a.rs", "", "a.rs"),
        ] {
            assert_eq!(super::path_parts(path), (folder, leaf));
        }
    }

    #[test]
    fn only_a_visible_failure_transition_opens_the_card() {
        let mut card = ToolDisclosure {
            failed: true,
            automatic: false,
        };
        card.observe(true, false);
        assert!(!card.automatic);
        card.observe(false, false);
        card.observe(true, false);
        assert!(card.automatic);
        card.observe(false, false);
        assert!(!card.automatic);
        card.observe(true, false);
        card.automatic = false; // The reader collapses the failed card.
        card.observe(true, false);
        assert!(!card.automatic);
        card.observe(false, true);
        card.observe(true, true);
        assert!(!card.automatic);
    }
}
