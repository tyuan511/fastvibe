use gpui_kit::component::FocusableExt;
pub(super) mod changes;
mod citations;
use citations::with_citations;
pub(super) mod clamp;
mod compaction;
mod diagram_engine;
mod disclosure;
mod find_marks;
mod footer;
mod git;
pub(super) mod jump;
mod links;
mod markdown;
mod media;
use super::viewer::{Entry as PictureEntry, Place};
use fastvibe_app::presentation::pictures::{
    Picture, ToolPictures, block_picture, carried_positions, local_file,
};
pub(in crate::ui) use markdown::source as picture_markdown_source;
use media::{PictureCard, PictureStrip};
pub(in crate::ui) use media::{display_image, read_picture, reveal as reveal_picture};
mod passage;
mod plan;
pub(super) mod playback;
mod prompt;
mod resource;
pub(in crate::ui) use passage::PassageReply;
pub(in crate::ui) use prompt::ProjectIndex;
mod status;
mod tools;
mod turn_dots;
mod typography;
use typography::markdown_style;
pub(super) fn thinking_dots(cx: &gpui_kit::App) -> impl IntoElement + use<> {
    turn_dots::TurnDots::Thinking.render(cx)
}
pub(super) fn working_dots(cx: &gpui_kit::App) -> impl IntoElement + use<> {
    turn_dots::TurnDots::Working.render(cx)
}
use super::outline::Marks;
use super::*;
use fastvibe_app::presentation::outline::OutlineId;
use fastvibe_app::presentation::{
    DisplayRow, ProposalSource, StepIcon, StepItem, effective_tool_kind, safe_markdown,
    synthesize_edit_diff, task_display_name, tool_input_preview, web_url,
};
use fastvibe_core::attachment::{Attachment, AttachmentKind};
use fastvibe_core::harness::model::Resource;
use fastvibe_core::{
    Role as MessageRole,
    harness::{NoticeLevel, RunState, ToolStatus, model::*},
};
use gpui_kit::base::TextView;
use gpui_kit::component::spinner::Spinner;
pub(in crate::ui) use media::file_thumbnail;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Default)]
struct PassageStyle<'a> {
    entrance: Option<outline::ProseEntrance>,
    marks: Option<&'a Marks>,
    live: bool,
    writing_end: Option<usize>,
    region: Option<&'a passage::Region>,
}

/// Attachments sent with the reply follow its writing label. Keep any media
/// between two text blocks in place and retain the block indices used by the viewer.
fn reply_body_len(blocks: &[ContentBlock]) -> usize {
    blocks
        .iter()
        .rposition(|b| {
            !matches!(
                b,
                ContentBlock::Image(_) | ContentBlock::Audio(_) | ContentBlock::File(_)
            )
        })
        .map_or(0, |i| i + 1)
}

fn writing_text_block(blocks: &[ContentBlock], writing: bool) -> Option<usize> {
    if !writing {
        return None;
    }
    blocks
        .iter()
        .rposition(|b| matches!(b, ContentBlock::Text { text, .. } if !text.trim().is_empty()))
}

struct StepHeading<'a> {
    title: &'a str,
    icon: &'static str,
    running: bool,
    rail: bool,
}

fn task_label(state: &TaskState) -> &'static str {
    match state {
        TaskState::Pending => "待处理",
        TaskState::Running => "进行中",
        TaskState::Paused => "已暂停",
        TaskState::Blocked => "被阻塞",
        TaskState::Completed => "已完成",
        TaskState::Failed => "失败",
        TaskState::Stopped => "已停止",
        TaskState::Interrupted => "已中断",
        TaskState::Deleted => "已删除",
        TaskState::Unknown => "未知",
    }
}

#[derive(Clone, Copy)]
pub(super) enum Prose {
    Reply(TextSize),
    Document(TextSize),
    Thought(TextSize),
    Prompt(TextSize),
    ToolResult,
    Side,
}

impl Prose {
    fn size(self) -> TextSize {
        match self {
            Self::Reply(size) | Self::Document(size) | Self::Prompt(size) | Self::Thought(size) => {
                size
            }
            Self::Side | Self::ToolResult => TextSize::Small,
        }
    }
    fn font_size(self) -> f32 {
        self.size().prose()
            * if matches!(self, Self::Thought(_)) {
                0.88
            } else {
                1.
            }
    }
    fn leading(self) -> Pixels {
        px(self.font_size()
            * match self {
                Self::Reply(_) | Self::Document(_) => 1.65,
                Self::Prompt(_) | Self::ToolResult | Self::Thought(_) => 1.55,
                Self::Side => 1.6,
            })
    }
}

impl App {
    fn md(&self, id: impl Into<SharedString>, text: String, cx: &Context<App>) -> TextView {
        self.message_markdown(
            id.into(),
            &text,
            false,
            Prose::Document(self.controller.text_size()),
            cx,
        )
    }

    pub(super) fn message_markdown(
        &self,
        id: SharedString,
        text: &str,
        live: bool,
        prose: Prose,
        cx: &Context<App>,
    ) -> TextView {
        let linked = if matches!(prose, Prose::Prompt(_)) {
            std::borrow::Cow::Borrowed(text)
        } else {
            markdown::github::link(text, self.project_github_repository().as_deref())
        };
        let source = markdown::source(&linked, live, false);
        style_md(
            TextView::markdown(id, source.clone()),
            markdown::extensions(&source, live, prose),
            prose,
            cx,
        )
    }
}

fn style_md(
    view: TextView,
    extensions: gpui_kit::base::text::MarkdownExtensions,
    prose: Prose,
    cx: &gpui_kit::App,
) -> TextView {
    let base = prose.font_size();
    view.style(markdown_style(prose, cx.theme()))
        .markdown_extensions(extensions)
        .table_actions(markdown::table_footer)
        .selectable(true)
        .when(matches!(prose, Prose::Thought(_)), |view| {
            view.italic().text_color(cx.theme().muted_foreground)
        })
        .text_size(px(base))
        .line_height(prose.leading())
        .image_source(|_| Arc::new(Image::empty()).into())
        .link_tooltip(links::target_tooltip)
        .on_link_click(|url, _, _, cx| {
            if let Some(url) = web_url(url) {
                cx.open_url(&url);
            }
        })
}

pub(super) fn fenced_code(text: &str) -> String {
    fastvibe_app::presentation::tool_output::fenced_source(text, "")
}

pub(super) fn code(id: &str, text: &str, cx: &Context<App>) -> impl IntoElement {
    code_style(
        TextView::markdown(SharedString::from(id.to_owned()), fenced_code(text)),
        cx,
    )
}

pub(super) fn code_style(view: TextView, cx: &gpui_kit::App) -> TextView {
    view.style(markdown_style(
        Prose::Reply(TextSize::default()),
        cx.theme(),
    ))
    .selectable(true)
    .text_size(px(12.))
    .line_height(px(20.))
}

fn note(text: impl Into<String>, cx: &Context<App>) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

pub(super) fn tokens(t: &TokenUsage) -> String {
    [
        ("输入", t.input),
        ("输出", t.output),
        ("思考", t.reasoning),
        ("缓存读取", t.cache_read),
        ("缓存写入", t.cache_write),
        ("合计", t.total),
    ]
    .into_iter()
    .filter_map(|(label, n)| n.map(|n| format!("{label} {n}")))
    .collect::<Vec<_>>()
    .join(" · ")
}

fn progress(p: &Progress) -> String {
    let mut parts = vec![];
    if let Some(m) = &p.message {
        parts.push(m.clone());
    }
    if let Some(n) = p.current {
        parts.push(format!(
            "{n}{}",
            p.total.map(|t| format!(" / {t}")).unwrap_or_default()
        ));
    } else if let Some(total) = p.total {
        parts.push(format!("共 {total}"));
    }
    if let Some(n) = p.elapsed_ms {
        parts.push(format!("{:.1}s", n as f64 / 1000.));
    }
    parts.join(" · ")
}

pub(super) fn step_item_key(item: &StepItem) -> String {
    match item {
        StepItem::ForwardedPrompt { run_id, part } => {
            format!("{run_id}-prose-{}-{}", part.message, part.block)
        }
        StepItem::Thinking {
            run_id,
            message_index,
            block_index,
        } => format!("{run_id}-think-{message_index}-{block_index}"),
        StepItem::ToolOutput { run_id, index } => format!("{run_id}-output-{index}"),
        StepItem::Tool { run_id, index } => format!("{run_id}-tool-{index}"),
        StepItem::Task { run_id, index } => format!("{run_id}-task-{index}"),
        StepItem::Activity { run_id, index } => format!("{run_id}-act-{index}"),
    }
}

fn step_status(view: &ViewState, item: &StepItem) -> TaskState {
    let message_status = |m: &MessageView| match m.state {
        RunState::Failed => TaskState::Failed,
        RunState::Stopped => TaskState::Stopped,
        RunState::Interrupted => TaskState::Interrupted,
        _ if !m.final_ && m.state.is_active() => TaskState::Running,
        _ => TaskState::Completed,
    };
    match *item {
        StepItem::Thinking { message_index, .. } => {
            message_status(&view.messages[message_index].value)
        }
        StepItem::ForwardedPrompt { part, .. } => {
            message_status(&view.messages[part.message].value)
        }
        StepItem::ToolOutput { index, .. } => message_status(&view.messages[index].value),
        StepItem::Tool { index, .. } => match view.tools[index].value.display_status() {
            ToolStatus::Pending => TaskState::Pending,
            ToolStatus::Running => TaskState::Running,
            ToolStatus::Completed => TaskState::Completed,
            ToolStatus::Failed => TaskState::Failed,
            ToolStatus::Stopped => TaskState::Stopped,
            ToolStatus::Interrupted => TaskState::Interrupted,
        },
        StepItem::Task { index, .. } => view.tasks[index].value.state.clone(),
        StepItem::Activity { index, .. } => view.activities[index].value.state.clone(),
    }
}

impl App {
    pub(super) fn render_row(
        &mut self,
        index: usize,
        entrance: Option<outline::ProseEntrance>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.display_rows.get(index).cloned() else {
            return div().into_any_element();
        };
        let size = self.controller.text_size();
        let row_run_id = row.run_id();
        if matches!(
            row,
            DisplayRow::FileChanges { .. } | DisplayRow::StepGroup { .. }
        ) {
            self.prepare_turn_changes(row_run_id, cx);
        }
        let Some(run) = self
            .controller
            .view
            .as_ref()
            .and_then(|v| v.runs.iter().find(|r| r.run_id == row_run_id))
        else {
            return div().into_any_element();
        };
        let view = &run.view;
        let is_prompt = |entry: &DisplayRow| {
            entry
                .message(view)
                .is_some_and(|m| m.role == MessageRole::User)
        };
        let is_work_row = |entry: &DisplayRow| match entry {
            DisplayRow::StepGroup { .. } | DisplayRow::Git { .. } => true,
            DisplayRow::Notice { index, .. } => view.notices[*index].value.retry.is_some(),
            DisplayRow::Interaction { index, .. } => {
                let request = &view.interactions[*index].value;
                request.state == InteractionState::Resolved
                    && matches!(request.body, InteractionBody::Permission { .. })
            }
            _ => false,
        };
        let user_end = is_prompt(&row);
        let hover_run = (!row.is_turn_prompt(view)
            && view.state.is_some_and(RunState::is_terminal))
        .then_some((row_run_id, index));
        let previous = index.checked_sub(1).and_then(|i| self.display_rows.get(i));
        let last = self
            .display_rows
            .get(index + 1)
            .is_none_or(|next| next.run_id() != row_run_id);
        let changes_card = matches!(row, DisplayRow::FileChanges { .. });
        let turn = || {
            let start = self.display_rows[..index]
                .iter()
                .rposition(|r| r.run_id() != row_run_id)
                .map_or(0, |i| i + 1);
            &self.display_rows[start..=index]
        };
        let assistant = (last || changes_card)
            && view.state.is_some_and(RunState::is_terminal)
            && turn().iter().any(|row| {
                row.message(view)
                    .is_some_and(|m| m.role == MessageRole::Assistant)
            });
        use fastvibe_app::presentation::ending::{Ending, ending};
        let kind = ending(run);
        let stop_tag =
            matches!(row, DisplayRow::Stopped { .. }) && kind.is_some_and(Ending::is_stop_tag);
        // In the reference the card, end tag and buttons share one reply footer.
        // The card itself provides its 6px bottom margin.
        let top = match previous {
            None => 32.,
            Some(previous) if previous.run_id() != row_run_id => 22.,
            Some(_) if assistant && changes_card => 6. + 14.,
            Some(DisplayRow::FileChanges { .. }) if assistant && stop_tag => 0.,
            Some(_) if assistant && stop_tag => 6.,
            Some(previous) if user_end || is_prompt(previous) => 22.,
            Some(_) if matches!(row, DisplayRow::LiveTurn { .. }) => 16.,
            Some(DisplayRow::Git { .. }) if matches!(row, DisplayRow::Git { .. }) => 0.,
            Some(DisplayRow::StepGroup { .. }) if matches!(row, DisplayRow::Git { .. }) => 6.,
            Some(previous)
                if matches!(&row, DisplayRow::Message { .. }) && is_work_row(previous)
                    || matches!(previous, DisplayRow::Message { .. }) && is_work_row(&row) =>
            {
                6.
            }
            Some(_) => 14.,
        };
        let reply_footer = if last && assistant {
            let fork = self
                .controller
                .active()
                .filter(|session| session.routine_id.is_none() && !session.archived)
                .map(|s| footer::ForkAction {
                    session: s.id,
                    run: row_run_id,
                    location: if s.checkout.is_some() {
                        ForkLocation::NewWorktree
                    } else {
                        ForkLocation::Same
                    },
                    disabled: matches!(s.state, RunState::Starting | RunState::Failed)
                        || self.controller.running().contains_key(&row_run_id)
                        || s.checkout_pending()
                        || self.controller.preparing_checkout(s.id)
                        || self.controller.session_closing(s.id).is_some(),
                });
            let footer = footer::Footer {
                key: format!("reply-{row_run_id}"),
                copy: footer::CopySource::Reply(row_run_id),
                time: fastvibe_app::presentation::reply_time(turn(), row_run_id, view)
                    .or(run.assistant_ms),
                steered: false,
                shown: self.hovered_reply.is_some_and(|(id, _)| id == row_run_id),
                fork,
            };
            Some(self.message_footer(footer, window, cx).into_any_element())
        } else {
            None
        };
        let mut footer_ending = kind
            .filter(|kind| {
                last && !assistant && (*kind == Ending::Done || user_end && kind.is_stop_tag())
            })
            .map(|kind| self.end_notice(run, kind, cx));
        let (row_id, body): (String, AnyElement) = match row {
            DisplayRow::Message { run_id, parts } => {
                let first = parts[0];
                let m = &view.messages[first.message].value;
                let key = format!("{run_id}-msg-{}-{}", first.message, first.block);
                let element = match m.role {
                    MessageRole::User => {
                        let hovered = window.use_keyed_state(
                            SharedString::from(format!("msg-{key}-hover")),
                            cx,
                            |_, _| false,
                        );
                        let mut visible_blocks =
                            fastvibe_app::presentation::display_message_blocks(view, &parts);
                        let attachments = if (first.message == 0
                            || m.id.starts_with("fastvibe-steer:"))
                            && visible_blocks.iter().any(|b| attachment_id(b).is_some())
                            && let Ok(sent) = self.controller.repo.sent_attachments(run_id)
                        {
                            take_sent_attachments(&mut visible_blocks, &sent)
                        } else {
                            Vec::new()
                        };
                        let has_body = !visible_blocks.is_empty();

                        let mark = self
                            .navigator
                            .has_hits()
                            .then(|| OutlineId::of(run_id, &view.messages[first.message]))
                            .and_then(|id| self.navigator.highlight(&id, &parts));
                        let (content, named) = self.sent_prompt(
                            prompt::Sent {
                                place: Place::new(run_id, PictureEntry::Prompt(first)),
                                key: &key,
                                blocks: &visible_blocks,
                                attachments: &attachments,
                                mark,
                            },
                            window,
                            cx,
                        );
                        let attachments: Vec<_> = attachments
                            .into_iter()
                            .filter(|a| a.kind == AttachmentKind::Image || !named.contains(&a.id))
                            .collect();
                        let footer = self.message_footer(
                            footer::Footer {
                                key: key.clone(),
                                copy: footer::CopySource::Prompt(footer::user_copy_text(
                                    &visible_blocks,
                                )),
                                time: view.message_times.get(&first.message).copied().or_else(
                                    || {
                                        (first.message == 0 && first.block == 0)
                                            .then_some(run.started_ms)
                                            .flatten()
                                    },
                                ),
                                steered: m.id.starts_with("fastvibe-steer:"),
                                shown: *hovered.read(cx),
                                fork: None,
                            },
                            window,
                            cx,
                        );
                        div()
                            .id(SharedString::from(format!("msg-{key}")))
                            .on_hover(cx.listener(move |_, inside, _, cx| {
                                if *hovered.read(cx) != *inside {
                                    hovered.update(cx, |state, _| *state = *inside);
                                    cx.notify();
                                }
                            }))
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap(px(4.))
                            .when(!attachments.is_empty(), |col| {
                                col.child(div().w_full().flex().justify_end().pb(px(4.)).child(
                                    self.sent_attachment_strip(
                                        Place::new(run_id, PictureEntry::Prompt(first)),
                                        attachments,
                                        cx,
                                    ),
                                ))
                            })
                            .when(has_body, |col| {
                                col.child(
                                    div()
                                        .max_w(relative(0.8))
                                        .min_w_0()
                                        .rounded(px(12.))
                                        .bg(cx.theme().accent)
                                        .px(px(14.))
                                        .py(px(8.))
                                        .text_size(px(size.prose()))
                                        .line_height(Prose::Prompt(size).leading())
                                        .child(content),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .max_w_full()
                                    .mt(px(-4.))
                                    .when(footer_ending.is_none(), |bar| bar.mr(px(-6.)))
                                    .gap(px(8.))
                                    .child(footer)
                                    .children(footer_ending.take()),
                            )
                            .into_any_element()
                    }
                    MessageRole::Assistant => {
                        let id = format!("{run_id}-passage-{}-{}", first.message, first.block);
                        let region = passage::Region::new(&id, window, cx);
                        let mark = self.navigator.highlight(
                            &OutlineId::of(run_id, &view.messages[first.message]),
                            &parts,
                        );
                        let blocks =
                            fastvibe_app::presentation::display_message_blocks(view, &parts);
                        let writing = fastvibe_app::presentation::writing_row(
                            &self.display_rows,
                            run_id,
                            view,
                        ) == Some(index);
                        let place = Place::new(run_id, PictureEntry::Message(first));
                        let body_len = reply_body_len(&blocks);
                        let doc = self.render_blocks_marked(
                            place.clone(),
                            &id,
                            blocks[..body_len].iter().enumerate(),
                            PassageStyle {
                                entrance,
                                marks: mark.as_ref(),
                                live: view.state.is_some_and(RunState::is_active)
                                    && !view.messages[parts.last().unwrap().message].value.final_,
                                writing_end: writing_text_block(&blocks[..body_len], writing),
                                region: Some(&region),
                            },
                            cx,
                        );
                        div()
                            .w_full()
                            .min_w_0()
                            .text_size(px(size.prose()))
                            .line_height(Prose::Reply(size).leading())
                            .child(self.reply_surface(region, doc, cx))
                            .child(status::writing_label(&id, writing, window, cx))
                            .when(body_len < blocks.len(), |body| {
                                body.child(div().mt(px(8.)).child(self.render_blocks_marked(
                                    place,
                                    &id,
                                    blocks.iter().enumerate().skip(body_len),
                                    PassageStyle::default(),
                                    cx,
                                )))
                            })
                            .into_any_element()
                    }
                    MessageRole::Tool => {
                        unreachable!("tool messages are projected as execution steps")
                    }
                };
                (key, element)
            }
            DisplayRow::StepGroup { run_id, items } => {
                let first_key = items
                    .first()
                    .map(step_item_key)
                    .unwrap_or_else(|| format!("{run_id}-steps"));
                let next_row = self.display_rows.get(index + 1);
                let latest = matches!(next_row, Some(DisplayRow::LiveTurn { run_id: live }) if *live == run_id);
                let element = if items.len() > 1 {
                    self.render_step_group(&first_key, view, &items, latest, window, cx)
                } else {
                    self.step_list(view, &items, None, window, cx)
                };
                (format!("group-{first_key}"), element)
            }
            DisplayRow::Plan { run_id, source } => {
                let (key, streaming) = match source {
                    ProposalSource::Plan(index) => (
                        format!("{run_id}-plan-{index}"),
                        !view.plans[index].value.final_,
                    ),
                    ProposalSource::Tool(index) => (format!("{run_id}-tool-plan-{index}"), false),
                };
                let live = streaming && view.state.is_some_and(RunState::is_active);
                let body = self.proposed_plan(&key, source, view, live, window, cx);
                (key, body.into_any_element())
            }
            DisplayRow::Interaction {
                run_id,
                index,
                tool,
            } => {
                let request = Rc::new(view.interactions[index].value.clone());
                let key = format!("{run_id}-interaction-{index}");
                let card = self.interaction(run_id, &request, tool, window, cx);
                let body = if let Some(intro) = request
                    .followup
                    .as_ref()
                    .and_then(|q| q.introduction.as_deref())
                {
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(self.md(format!("{key}-intro"), intro.to_owned(), cx))
                        .child(card)
                        .into_any_element()
                } else {
                    card
                };
                (key, body)
            }
            DisplayRow::FileChanges { run_id } => {
                let key = format!("{run_id}-changed-files");
                let card = self.turn_files_card(run_id, cx);
                (key, card)
            }
            DisplayRow::Git { run_id, index } => {
                let key = format!("{run_id}-git-{index}");
                let body = git::event(&key, &view.git_events[index].value, window, cx);
                (key, body.into_any_element())
            }
            DisplayRow::Notice { run_id, index } => {
                let item = &view.notices[index].value;
                let key = format!("{run_id}-notice-{index}");
                let card = if let Some(attempts) = item.retry {
                    self.retry_row(
                        &key,
                        attempts,
                        &item.text,
                        view.pending_retry == Some(index),
                        cx,
                    )
                } else {
                    let text = item.text.trim();
                    let (title, detail) = text.split_once('\n').unwrap_or((text, ""));
                    status::notice_card(&key, item.level, title, detail, None, cx)
                        .into_any_element()
                };
                (key, card)
            }
            DisplayRow::Compaction { run_id, index } => {
                let key = format!("{run_id}-compaction-{index}");
                let body =
                    self.compaction_marker(&key, &view.compactions[index].value, view.state, cx);
                (key, body)
            }
            DisplayRow::RateLimitWarning { run_id, index } => {
                let limit = &view.rate_limits[index].value;
                let status = if fastvibe_app::presentation::rate_limit_reached(limit) {
                    "已达上限"
                } else {
                    "额度提醒"
                };
                let percent = limit
                    .used_percent
                    .map(|n| format!(" · 已用 {:.0}%", n.round()))
                    .unwrap_or_default();
                (
                    format!("{run_id}-ratelimit-{index}"),
                    note(
                        format!(
                            "{} · {status}{percent}",
                            fastvibe_app::presentation::rate_limit_label(limit)
                        ),
                        cx,
                    )
                    .into_any_element(),
                )
            }
            DisplayRow::Error { run_id } => (
                format!("{run_id}-error"),
                self.failure_notice(run, window, cx),
            ),
            DisplayRow::Stopped { run_id } => (
                format!("{run_id}-stopped"),
                self.end_notice(run, kind.unwrap_or(Ending::Interrupted), cx),
            ),
            DisplayRow::LiveTurn { run_id } => (
                format!("{run_id}-live"),
                self.live_status(run, index, cx).into_any_element(),
            ),
        };

        let body = if let Some(footer) = reply_footer {
            div()
                .flex()
                .flex_col()
                .when(!stop_tag && !changes_card, |col| col.gap(px(6.)))
                .child(body)
                .child(footer)
                .into_any_element()
        } else if let Some(tag) = footer_ending {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(body)
                .child(tag)
                .into_any_element()
        } else {
            body
        };
        let item = div()
            .id(SharedString::from(row_id))
            .on_hover(cx.listener(move |this, inside, _, cx| {
                if *inside {
                    if this.hovered_reply != hover_run {
                        this.hovered_reply = hover_run;
                        cx.notify();
                    }
                } else if hover_run.is_some() && this.hovered_reply == hover_run {
                    this.hovered_reply = None;
                    cx.notify();
                }
            }))
            .w_full()
            .pt(px(top))
            .child(body);
        ChatColumn::conversation(size)
            .wrap()
            .text_size(px(size.prose()))
            .when(index + 1 == self.display_rows.len(), |col| col.pb(px(16.)))
            .child(item)
            .into_any_element()
    }

    fn sent_attachment_strip(
        &self,
        place: Place,
        attachments: Vec<Attachment>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let mut strip = div()
            .max_w(relative(0.85))
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(px(6.));
        for attachment in attachments {
            let id = attachment.id;
            let is_image = attachment.kind == AttachmentKind::Image;
            if is_image {
                self.load_attachment_image(id, cx);
            }
            let name = attachment.name.clone();
            let tile = Button::new(SharedString::from(format!("sent-attachment-{id}")))
                .focus_ring(false)
                .ghost()
                .small()
                .compact()
                .p_0()
                .rounded(px(8.))
                .accessibility_label(format!("查看附件 {name}"))
                .tooltip(name.clone());
            let tile = if is_image {
                let content = self.attachment_image(id).map_or_else(
                    || {
                        app_icon("icons/hugeicons/image.svg")
                            .size(px(18.))
                            .into_any_element()
                    },
                    |image| {
                        img(image)
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .into_any_element()
                    },
                );
                tile.w(px(92.))
                    .h(px(64.))
                    .bg(cx.theme().secondary)
                    .overflow_hidden()
                    .child(content)
            } else {
                let (detail, icon) = match attachment.kind {
                    AttachmentKind::Image => ("图片", "icons/hugeicons/image.svg"),
                    AttachmentKind::Directory => ("文件夹", "icons/hugeicons/folder.svg"),
                    AttachmentKind::File => ("文件", "icons/hugeicons/file-code.svg"),
                    AttachmentKind::Text => ("文本", "icons/hugeicons/file-edit.svg"),
                };
                let detail = attachment.size.map_or_else(
                    || detail.to_owned(),
                    |size| format!("{detail} · {}", super::attachments::file_size(size)),
                );
                tile.h(px(40.))
                    .max_w(px(240.))
                    .px(px(10.))
                    .bg(cx.theme().secondary)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .child(
                                app_icon(icon)
                                    .size(px(16.))
                                    .text_color(cx.theme().muted_foreground),
                            )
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
                                            .text_size(px(11.))
                                            .line_height(px(14.))
                                            .text_color(cx.theme().muted_foreground)
                                            .child(detail),
                                    ),
                            ),
                    )
            };
            let place = place.clone();
            let page = (attachment.kind == AttachmentKind::Image)
                .then(|| viewer::Item::Attachment(Some(place.clone()), attachment.clone()));
            let key = format!("sent-image-anchor-{}", attachment.id);
            let tile = tile.on_click(cx.listener(move |app, _, w, cx| {
                app.open_attachment(&attachment, Some(place.clone()), w, cx)
            }));
            strip = if let Some(page) = page {
                strip.child(viewer::Thumbnail::new(
                    key,
                    cx.weak_entity(),
                    page,
                    true,
                    tile,
                ))
            } else {
                strip.child(tile)
            };
        }
        strip
    }

    fn render_step_group(
        &self,
        first_key: &str,
        view: &ViewState,
        items: &[StepItem],
        latest_in_live_turn: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group_key = format!("stepgroup-{first_key}");
        let open = self.expanded_details.contains(&group_key);
        let opening = window.use_keyed_state(
            (
                ElementId::from(SharedString::from(group_key.clone())),
                "first-open",
            ),
            cx,
            |_, _| disclosure::GroupOpening::default(),
        );
        let fold =
            disclosure::Fold::sample(&group_key, open, opening.read(cx).manual(open), window, cx);
        let run = items[0].run_id();
        let now = std::time::Instant::now();
        let summary = fastvibe_app::presentation::StepSummary::with_times(
            view,
            items,
            latest_in_live_turn,
            |tool, file| self.edit_line_counts(run, tool, file),
            |index| self.controller.tool_elapsed(run, index, now),
        );
        let elapsed = summary.duration_ms.and_then(|ms| {
            if summary.running {
                if !items
                    .iter()
                    .all(|item| matches!(item, StepItem::Tool { .. }))
                {
                    return None;
                }
                self.controller.live_tool_group_elapsed(
                    run,
                    items.iter().filter_map(|item| match item {
                        StepItem::Tool { index, .. } => Some(*index),
                        _ => None,
                    }),
                    now,
                )
            } else {
                Some(ms)
            }
        });
        let title = summary.label;
        let muted = cx.theme().muted_foreground;
        let label = div()
            .min_w_0()
            .max_w(px(36. * 13.))
            .truncate()
            .font_weight(FontWeight::MEDIUM)
            .child(step_label(
                &group_key,
                "summary",
                &title,
                summary.running,
                cx,
            ));
        let accessible = format!(
            "执行过程，{}{}",
            if summary.running { "进行中，" } else { "" },
            title
        );
        let header = self
            .step_disclosure(
                div().id(SharedString::from(format!("toggle-{group_key}"))),
                &group_key,
                &accessible,
                open,
                Some(tools::ToggleState::Group(opening.clone())),
                cx,
            )
            .flex()
            .items_center()
            .max_w_full()
            .h(px(32.))
            .pl(px(6.))
            .pr(px(10.))
            .rounded(px(8.))
            .tooltip(move |_, cx| {
                cx.new(|_| gpui_kit::component::tooltip::Tooltip::new(title.clone()))
                    .into()
            })
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(muted)
                    .child(
                        app_icon(if open {
                            "icons/hugeicons/arrow-down.svg"
                        } else {
                            "icons/hugeicons/arrow-right.svg"
                        })
                        .size(px(16.))
                        .flex_shrink_0()
                        .text_color(muted),
                    )
                    .when(!summary.latest_icons.is_empty(), |r| {
                        r.child(
                            div()
                                .flex()
                                .items_center()
                                .flex_shrink_0()
                                .p(px(0.5))
                                .children(summary.latest_icons.iter().enumerate().map(
                                    |(i, icon)| {
                                        step_icon(palette::step_icon_path(icon), 14., cx)
                                            .size(px(22.))
                                            .rounded(px(6.))
                                            .when(i > 0, |tile| tile.ml(px(-4.)))
                                    },
                                )),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(label)
                            .when(!summary.running && summary.failed > 0, |row| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_color(cx.theme().danger)
                                        .child(format!("· {} 项失败", summary.failed)),
                                )
                            })
                            .when_some(elapsed, |row, ms| {
                                row.child(tools::time_label(
                                    &group_key,
                                    ms,
                                    now,
                                    summary.running,
                                    true,
                                ))
                            }),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .ml(px(-6.))
                    .gap(px(4.))
                    .child(header)
                    .when(!open, |row| {
                        let pictures = items
                            .iter()
                            .flat_map(|item| viewer::step_pictures(view, item))
                            .collect();
                        row.children(self.picture_strip(&group_key, pictures, cx))
                    }),
            )
            .when(open || fold.visible(), |col| {
                col.child(fold.body(self.step_list(view, items, Some(&opening), window, cx)))
            })
            .into_any_element()
    }

    fn step_list(
        &self,
        view: &ViewState,
        items: &[StepItem],
        opening: Option<&Entity<disclosure::GroupOpening>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let grouped = opening.is_some();
        let count = opening.map_or(items.len(), |state| {
            state.read(cx).visible_rows(items.len())
        });
        if let Some(state) = opening
            && let Some(stamp) = state.read(cx).pending()
        {
            let state = state.clone();
            window.on_next_frame(move |_, cx| {
                state.update(cx, |o, cx| {
                    if o.finish_first_frame(stamp) {
                        cx.notify();
                    }
                })
            });
        }
        let now = std::time::Instant::now();
        let mut list = div()
            .flex()
            .flex_col()
            .when(grouped, |list| list.pt(px(2.)));
        for (index, item) in items.iter().take(count).enumerate() {
            let step = self.render_step_item(view, item, grouped, window, cx);
            if !grouped {
                list = list.child(step);
                continue;
            }
            let theme = cx.theme();
            let rail = theme.background.blend(palette::tint(
                theme.info,
                if theme.is_dark() { 0.7 } else { 0.5 },
            ));
            let status = step_status(view, item);
            let active = matches!(status, TaskState::Running | TaskState::Pending);
            let dot = match status {
                TaskState::Failed => theme.danger,
                TaskState::Blocked => theme.warning,
                TaskState::Running | TaskState::Pending => theme.info,
                TaskState::Completed => rail,
                TaskState::Paused
                | TaskState::Stopped
                | TaskState::Interrupted
                | TaskState::Deleted
                | TaskState::Unknown => theme.muted_foreground,
            };
            let size = if active { 10. } else { 8. };
            let row = div()
                .relative()
                .pl(px(26.))
                .child(step)
                .when(index + 1 < items.len(), |row| {
                    row.child(
                        div()
                            .absolute()
                            .left(px(7.25))
                            .top(px(15.))
                            .bottom(px(-15.))
                            .w(px(1.5))
                            .bg(rail),
                    )
                })
                .when(active && !cx.reduce_motion(), |row| {
                    row.child(
                        div().absolute().rounded_full().bg(dot).with_animation(
                            SharedString::from(format!("pulse-{}", step_item_key(item))),
                            Animation::new(Duration::from_millis(1600))
                                .repeat()
                                .with_max_fps(30.),
                            |el, t| {
                                let progress = 1. - (1. - t).powi(5);
                                let side = 10. + 8. * progress;
                                el.size(px(side))
                                    .left(px(8. - side / 2.))
                                    .top(px(15. - side / 2.))
                                    .opacity(0.4 * (1. - progress))
                            },
                        ),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .top(px(15. - size / 2. - 2.))
                        .left(px(8. - size / 2. - 2.))
                        .size(px(size + 4.))
                        .border(px(2.))
                        .border_color(theme.background)
                        .rounded_full()
                        .bg(dot),
                );
            let rise = opening
                .filter(|_| !cx.reduce_motion())
                .map_or(1., |state| state.read(cx).progress(index, now));
            if rise < 1. {
                window.request_animation_frame();
            }
            list =
                list.child(row.when(rise < 1., |row| row.top(px(4. * (1. - rise))).opacity(rise)));
        }
        if count < items.len() {
            list = list.child(div().h(px(30.) * (items.len() - count) as f32));
        }
        list.into_any_element()
    }

    fn render_step_item(
        &self,
        view: &ViewState,
        item: &StepItem,
        rail: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = step_item_key(item);
        match item {
            StepItem::ForwardedPrompt { run_id, part } => {
                let message = &view.messages[part.message];
                let mark = self
                    .navigator
                    .has_hits()
                    .then(|| OutlineId::of(*run_id, message))
                    .and_then(|id| self.navigator.highlight(&id, std::slice::from_ref(part)));
                let contents = self.render_blocks_marked(
                    Place::new(*run_id, PictureEntry::Message(*part)),
                    &key,
                    std::iter::once((0, &message.value.blocks[part.block])),
                    PassageStyle {
                        entrance: None,
                        marks: mark.as_ref(),
                        live: false,
                        writing_end: None,
                        region: None,
                    },
                    cx,
                );
                self.details_with_icon(
                    &key,
                    StepHeading {
                        title: "任务说明",
                        icon: "icons/hugeicons/task.svg",
                        running: false,
                        rail,
                    },
                    contents,
                    cx,
                )
                .into_any_element()
            }
            StepItem::Thinking {
                message_index,
                block_index,
                ..
            } => {
                let msg = &view.messages[*message_index].value;
                match &msg.blocks[*block_index] {
                    ContentBlock::Thinking { text, .. } => {
                        let title = fastvibe_app::presentation::thought_title(text)
                            .map(|heading| format!("思考 · {heading}"))
                            .unwrap_or_else(|| "思考".to_owned());
                        self.details_with_icon(
                            &key,
                            StepHeading {
                                title: &title,
                                icon: "icons/hugeicons/thinking.svg",
                                running: msg.state.is_active() && !msg.final_,
                                rail,
                            },
                            self.detail_preview(
                                &format!("{key}-thought-content"),
                                clamp::PreviewKind::Thought,
                                find_marks::Markdown {
                                    entrance: None,
                                    repository: self.project_github_repository(),
                                    prepared_prompt: None,
                                    show_caret: false,
                                    id: format!("{key}-md").into(),
                                    text: text.clone(),
                                    mark: None,
                                    live: view.state.is_some_and(RunState::is_active)
                                        && !msg.final_,
                                    prose: Prose::Thought(self.controller.text_size()),
                                    region: None,
                                    quote: None,
                                    pictures: markdown::may_name_files(text).then(|| {
                                        markdown::ReplyMedia {
                                            session_for_commands: None,
                                            place: Place::new(
                                                item.run_id(),
                                                PictureEntry::Thought(
                                                    fastvibe_app::presentation::MessagePart {
                                                        message: *message_index,
                                                        block: *block_index,
                                                    },
                                                ),
                                            ),
                                            owner: cx.weak_entity(),
                                        }
                                    }),
                                },
                                cx,
                            )
                            .into_any_element(),
                            cx,
                        )
                        .into_any_element()
                    }
                    ContentBlock::RedactedThinking { .. } => {
                        note("思考内容已折叠（受保护）", cx).into_any_element()
                    }
                    _ => div().into_any_element(),
                }
            }
            StepItem::ToolOutput { run_id, index } => {
                let message = &view.messages[*index].value;
                let place = Place::new(*run_id, PictureEntry::Output(*index));
                let mut card = self.details_with_icon(
                    &key,
                    StepHeading {
                        title: "工具输出",
                        icon: "icons/hugeicons/command.svg",
                        running: message.state.is_active() && !message.final_,
                        rail,
                    },
                    tools::OutputBody {
                        owner: cx.weak_entity(),
                        run: *run_id,
                        index: *index,
                        key: key.clone(),
                    }
                    .into_any_element(),
                    cx,
                );
                if !card.open {
                    card.pictures = self.picture_strip(
                        &key,
                        place.positions(carried_positions(&message.blocks)),
                        cx,
                    );
                }
                card.into_any_element()
            }
            StepItem::Tool { run_id, index } => {
                let tool = &view.tools[*index].value;
                self.tool_card(*run_id, *index, tool, rail, window, cx)
            }
            StepItem::Task { index, .. } => {
                let task = &view.tasks[*index];
                let t = &task.value;
                let mut detail = div().flex().flex_col().gap_2();
                for (label, value) in [
                    ("说明", fastvibe_app::presentation::task_description(t)),
                    ("结果", t.summary.as_deref()),
                    ("输出文件", t.output_file.as_deref()),
                    ("错误", t.error.as_deref()),
                ] {
                    if let Some(value) = value {
                        detail = detail.child(note(label, cx)).child(self.md(
                            format!("{key}-{label}"),
                            value.to_owned(),
                            cx,
                        ));
                    }
                }
                for (label, ids) in [("依赖", &t.blocked_by), ("阻塞", &t.blocks)] {
                    if !ids.is_empty() {
                        let names: Vec<_> = ids
                            .iter()
                            .filter_map(|id| {
                                let related = &view
                                    .tasks
                                    .iter()
                                    .find(|other| {
                                        other.scope.same_owner(&task.scope) && &other.value.id == id
                                    })?
                                    .value;
                                task_display_name(related)
                            })
                            .collect();
                        let summary = if names.len() == ids.len() {
                            names.join("、")
                        } else {
                            format!("{} 项任务", ids.len())
                        };
                        detail = detail.child(note(format!("{label}：{summary}"), cx));
                    }
                }
                if let Some(p) = fastvibe_app::presentation::task_progress(t) {
                    detail = detail.child(note(progress(&p), cx));
                }
                if let Some(u) = &t.usage {
                    detail = detail.child(note(tokens(u), cx));
                }
                if let Some(ms) = t.duration_ms {
                    detail = detail.child(note(format!("{:.1}s", ms as f64 / 1000.), cx));
                }
                let label = if t.background == Some(true) {
                    "后台任务"
                } else {
                    "任务"
                };
                let title = if let Some(name) = task_display_name(t) {
                    format!("{label} · {name} · {}", task_label(&t.state))
                } else {
                    format!("{label} · {}", task_label(&t.state))
                };
                self.details_with_icon(
                    &key,
                    StepHeading {
                        title: &title,
                        icon: "icons/hugeicons/task.svg",
                        running: t.state == TaskState::Running,
                        rail,
                    },
                    detail.into_any_element(),
                    cx,
                )
                .into_any_element()
            }
            StepItem::Activity { index, .. } => {
                let a = &view.activities[*index].value;
                let mut detail = div().flex().flex_col().gap_1();
                if let Some(d) = &a.detail {
                    detail = detail.child(self.md(key.clone(), d.clone(), cx));
                }
                if let Some(p) = &a.progress {
                    detail = detail.child(note(progress(p), cx));
                }
                let name = fastvibe_app::presentation::activity_name(a);
                let title = format!("{name} · {}", task_label(&a.state));
                self.details_with_icon(
                    &key,
                    StepHeading {
                        title: &title,
                        icon: palette::step_icon_path(
                            &fastvibe_app::presentation::StepIcon::for_activity(a),
                        ),
                        running: a.state == TaskState::Running,
                        rail,
                    },
                    detail.into_any_element(),
                    cx,
                )
                .into_any_element()
            }
        }
    }

    fn details_with_icon(
        &self,
        key: &str,
        heading: StepHeading<'_>,
        body: AnyElement,
        cx: &Context<Self>,
    ) -> disclosure::StepCard {
        let open = self.expanded_details.contains(key);
        let StepHeading {
            title,
            icon,
            running,
            rail,
        } = heading;
        let muted = cx.theme().muted_foreground;
        let group = SharedString::from(format!("{key}-head"));
        let chevron = || {
            app_icon(if open {
                "icons/hugeicons/arrow-down.svg"
            } else {
                "icons/hugeicons/arrow-right.svg"
            })
            .size(px(if rail { 12. } else { 16. }))
            .flex_shrink_0()
        };

        let header = self
            .step_disclosure(
                div().id(SharedString::from(format!("toggle-{key}"))),
                key,
                title,
                open,
                None,
                cx,
            )
            .group(group.clone())
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(30.))
            .px(px(10.))
            .rounded(px(10.))
            .text_size(px(13.))
            .text_color(muted)
            .when(!rail, |row| row.child(chevron()))
            .child(step_icon(icon, 12., cx))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(step_label(key, "title", title, running, cx)),
            )
            .when(rail, |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .opacity(if open { 1. } else { 0. })
                        .group_hover(group, |s| s.opacity(1.))
                        .child(chevron()),
                )
            });
        disclosure::StepCard {
            key: key.to_owned(),
            rail,
            open,
            header: header.into_any_element(),
            contents: body,
            pictures: None,
        }
    }

    fn long_text(&self, key: &str, text: &str, cx: &Context<Self>) -> AnyElement {
        if text.chars().count() <= 16000 {
            return code(key, text, cx).into_any_element();
        }
        let summary: String = text.chars().take(4000).collect();
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(code(
                &format!("{key}-preview"),
                &format!("{summary}\n…"),
                cx,
            ))
            .child(self.details_with_icon(
                key,
                StepHeading {
                    title: "完整输出",
                    icon: "icons/hugeicons/file-code.svg",
                    running: false,
                    rail: false,
                },
                code(&format!("{key}-full"), text, cx).into_any_element(),
                cx,
            ))
            .child(copy_button(format!("copy-{key}"), text.to_owned(), cx))
            .into_any_element()
    }

    pub(super) fn file_change(
        &self,
        key: &str,
        file: &FileChange,
        layout: diff::FileChangeLayout<'_>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let root = match layout {
            diff::FileChangeLayout::ToolSection { directory } => directory,
            _ => self.working_directory(),
        };
        let shown = |path: &str| {
            root.and_then(|root| Path::new(path).strip_prefix(root).ok())
                .and_then(Path::to_str)
                .unwrap_or(path)
                .to_owned()
        };
        let label = match &file.old_path {
            Some(old) => format!("{} ← {}", shown(&file.path), shown(old)),
            None => shown(&file.path),
        };
        let heading =
            if !matches!(layout, diff::FileChangeLayout::UnderFile) || file.old_path.is_some() {
                diff::DiffHeading::Path(&label)
            } else {
                diff::DiffHeading::InFile
            };
        let patch_body = |patch: &str| {
            let embedded = matches!(layout, diff::FileChangeLayout::ToolSection { .. });
            let card = self.render_diff_card(key, heading, patch, embedded, cx);
            if embedded {
                div()
                    .ml(-tools::SECTION_LEFT)
                    .mr(-tools::SECTION_RIGHT)
                    .child(card)
                    .into_any_element()
            } else {
                card
            }
        };
        if let Some(patch) = file.diff.as_deref().filter(|s| !s.is_empty()) {
            return patch_body(patch);
        }
        let versions = match (&file.before, &file.after) {
            (Some(before), Some(after)) => Some((before.as_str(), after.as_str())),
            (None, Some(after)) if file.kind == FileChangeKind::Add => Some(("", after.as_str())),
            (Some(before), None) if file.kind == FileChangeKind::Delete => {
                Some((before.as_str(), ""))
            }
            _ => None,
        };
        if let Some((before, after)) = versions
            && before != after
        {
            return patch_body(&synthesize_edit_diff(before, after));
        }
        match (&file.before, &file.after) {
            (Some(_), Some(_)) => note(format!("{label} · 内容相同"), cx).into_any_element(),
            (Some(text), None) | (None, Some(text)) if !text.is_empty() => div()
                .child(note(
                    format!(
                        "{label} · {}",
                        if file.after.is_some() {
                            "变更后内容"
                        } else {
                            "变更前内容"
                        }
                    ),
                    cx,
                ))
                .child(self.long_text(key, text, cx))
                .into_any_element(),
            _ => div()
                .flex()
                .flex_col()
                .gap_1()
                .child(note(
                    format!(
                        "{} · {label}",
                        match file.kind {
                            FileChangeKind::Add => "新增",
                            FileChangeKind::Update => "修改",
                            FileChangeKind::Delete => "删除",
                            FileChangeKind::Move => "移动",
                            FileChangeKind::Unknown => "文件变更",
                        }
                    ),
                    cx,
                ))
                .into_any_element(),
        }
    }

    fn picture_strip(
        &self,
        key: &str,
        pictures: Vec<(Place, Picture)>,
        cx: &Context<Self>,
    ) -> Option<PictureStrip> {
        (!pictures.is_empty()).then(|| PictureStrip {
            key: key.to_owned(),
            pictures,
            owner: cx.weak_entity(),
        })
    }

    fn render_blocks(
        &self,
        place: Place,
        key: &str,
        blocks: &[ContentBlock],
        cx: &Context<Self>,
    ) -> AnyElement {
        self.render_blocks_marked(
            place,
            key,
            blocks.iter().enumerate(),
            PassageStyle::default(),
            cx,
        )
    }

    fn render_blocks_marked<'a>(
        &self,
        parent: Place,
        key: &str,
        blocks: impl Iterator<Item = (usize, &'a ContentBlock)>,
        style: PassageStyle<'_>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let PassageStyle {
            entrance,
            marks,
            live,
            writing_end,
            region,
        } = style;
        let mut body = div().flex().flex_col().gap(px(8.)).min_w_0();
        let mut revealed = false;
        let mut blocks = blocks
            .map(|(i, block)| {
                let id = format!("{key}-block-{i}");
                let place = parent.child(i);
                let carried = self.carried_reference(&place, &id, block, cx);
                (i, block, id, place, carried)
            })
            .peekable();
        while let Some((i, block, id, place, carried)) = blocks.next() {
            if let Some(element) = carried {
                if parent.is_prose() {
                    let mut strip = div()
                        .min_w_0()
                        .flex()
                        .items_start()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(element);
                    while let Some((_, _, _, _, Some(next))) =
                        blocks.next_if(|(_, _, _, _, item)| item.is_some())
                    {
                        strip = strip.child(next);
                    }
                    body = body.child(strip);
                } else {
                    body = body.child(element);
                }
                continue;
            }
            body = body.child(match block {
                ContentBlock::Text { text, citations } => {
                    let size = self.controller.text_size();
                    let prose = if region.is_some() {
                        Prose::Reply(size)
                    } else {
                        Prose::Document(size)
                    };
                    let command_context =
                        region.is_some() && (text.contains("```") || text.contains("~~~"));
                    let pictures = (command_context
                        || place.is_prose() && markdown::may_name_files(text))
                    .then(|| markdown::ReplyMedia {
                        session_for_commands: self
                            .controller
                            .snapshot
                            .active_session
                            .filter(|_| command_context),
                        place,
                        owner: cx.weak_entity(),
                    });
                    let v = if region.is_some() || marks.is_some() || pictures.is_some() {
                        let mark = marks.cloned().map(|mut mark| {
                            if revealed {
                                mark.reveal = None;
                            }
                            if mark.reveal.is_some() && !mark.query.ranges(text).is_empty() {
                                revealed = true;
                            }
                            mark
                        });
                        div().child(find_marks::Markdown {
                            entrance: entrance.clone().map(|rise| (rise, i)),
                            repository: self.project_github_repository(),
                            prepared_prompt: None,
                            show_caret: writing_end == Some(i),
                            id: id.clone().into(),
                            prose,
                            text: text.clone(),
                            mark,
                            live,
                            region: region.cloned(),
                            quote: region.and_then(|r| self.passage_reply.highlight(&r.key, &id)),
                            pictures,
                        })
                    } else {
                        div().child(self.message_markdown(id.clone().into(), text, live, prose, cx))
                    };
                    with_citations(v, parent.run, &id, citations, cx).into_any_element()
                }
                ContentBlock::Thinking { text, .. } => self
                    .details_with_icon(
                        &id,
                        StepHeading {
                            title: "思考过程",
                            icon: "icons/hugeicons/thinking.svg",
                            running: false,
                            rail: false,
                        },
                        self.message_markdown(
                            format!("{id}-thinking").into(),
                            text,
                            live,
                            Prose::Thought(self.controller.text_size()),
                            cx,
                        )
                        .into_any_element(),
                        cx,
                    )
                    .into_any_element(),
                ContentBlock::RedactedThinking { .. } => {
                    note("思考内容不可见", cx).into_any_element()
                }
                ContentBlock::Image(_) | ContentBlock::Audio(_) | ContentBlock::File(_) => {
                    unreachable!("carried references are rendered above")
                }
                ContentBlock::Structured(v) => self.long_text(&id, &pretty(v), cx),
                ContentBlock::Unsupported { .. } => {
                    Button::new(SharedString::from(format!("{id}-events")))
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .label("在活动记录中查看这类内容")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.inspector_open = true;
                            this.inspector_tab = InspectorTab::Activity;
                            this.event_history.changed();
                            cx.notify();
                        }))
                        .into_any_element()
                }
            });
        }
        body.into_any_element()
    }
}

fn step_label(key: &str, part: &str, text: &str, running: bool, cx: &Context<App>) -> AnyElement {
    if running {
        gpui_kit::component::shimmer::ShimmerText::new(text.to_owned())
            .id(SharedString::from(format!("{key}-{part}")))
            .duration(Duration::from_millis(1400))
            .highlight_color(cx.theme().foreground)
            .truncate()
            .into_any_element()
    } else {
        SharedString::from(text.to_owned()).into_any_element()
    }
}

fn step_icon(path: &'static str, glyph: f32, cx: &Context<App>) -> Div {
    div()
        .size(px(18.))
        .rounded(crate::ui::tokens::RADIUS_SM)
        .flex_shrink_0()
        .bg(cx.theme().popover)
        .shadow(palette::tool_shadow(cx, 1.))
        .flex()
        .items_center()
        .justify_center()
        .child(
            app_icon(path)
                .size(px(glyph))
                .text_color(cx.theme().muted_foreground),
        )
}

fn pretty(value: &serde_json::Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn copy_button(id: String, text: String, cx: &Context<App>) -> impl IntoElement {
    Button::new(SharedString::from(id))
        .focus_ring(false)
        .ghost()
        .small()
        .size(px(24.))
        .p_0()
        .child(
            app_icon("icons/hugeicons/copy.svg")
                .size(px(14.))
                .text_color(cx.theme().muted_foreground),
        )
        .accessibility_label("复制消息")
        .tooltip("复制消息")
        .on_click(move |_, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            window.push_notification(Notification::info("已复制到剪贴板"), cx);
        })
}

pub(in crate::ui) fn attachment_id(block: &ContentBlock) -> Option<Uuid> {
    match block {
        ContentBlock::Image(Resource {
            source: ResourceSource::Id(id),
            ..
        })
        | ContentBlock::File(Resource {
            source: ResourceSource::Id(id),
            ..
        }) => Attachment::parse_resource_id(id),
        _ => None,
    }
}

pub(in crate::ui) fn take_sent_attachments(
    blocks: &mut Vec<ContentBlock>,
    sent: &[Attachment],
) -> Vec<Attachment> {
    let mut tiles = Vec::new();
    blocks.retain(|block| {
        if let Some(id) = attachment_id(block)
            && let Some(attachment) = sent.iter().find(|a| a.id == id)
        {
            tiles.push(attachment.clone());
            false
        } else {
            true
        }
    });
    tiles
}

#[cfg(test)]
mod tests {
    use super::{
        Attachment, AttachmentKind, ContentBlock, Resource, ResourceSource, Uuid,
        take_sent_attachments,
    };
    #[test]
    fn a_denied_review_keeps_its_blocked_state_on_the_step_rail() {
        use super::{Activity, Scoped, StepItem, TaskState, ViewState, step_status};
        let view = ViewState {
            activities: vec![Scoped {
                scope: Default::default(),
                value: Activity {
                    id: "review".into(),
                    kind: "permission_review".into(),
                    title: "审批".into(),
                    state: TaskState::Blocked,
                    detail: None,
                    progress: None,
                },
            }],
            ..Default::default()
        };
        let item = StepItem::Activity {
            run_id: Uuid::nil(),
            index: 0,
        };
        assert_eq!(step_status(&view, &item), TaskState::Blocked);
    }
    #[test]
    fn reply_status_follows_the_text_and_precedes_its_trailing_attachments() {
        let file = Resource {
            source: ResourceSource::Id("attachment".into()),
            name: None,
            media_type: None,
            inline_text: None,
        };
        let blocks = [
            ContentBlock::text("Beginning"),
            ContentBlock::Image(file.clone()),
            ContentBlock::text("Answer"),
            ContentBlock::Audio(file.clone()),
            ContentBlock::File(file),
        ];
        let count = super::reply_body_len(&blocks);
        assert_eq!(count, 3);
        assert_eq!(super::reply_body_len(&blocks[count..]), 0);
        assert_eq!(super::writing_text_block(&blocks[..count], true), Some(2));
        assert_eq!(super::writing_text_block(&blocks, false), None);
        assert_eq!(super::writing_text_block(&blocks[count..], true), None);
    }

    #[test]
    fn attachment_only_prompts_have_no_bubble_and_foreign_resources_stay_in_the_message() {
        let attachment = Attachment {
            id: Uuid::new_v4(),
            name: "notes".into(),
            kind: AttachmentKind::Text,
            path: None,
            source_path: None,
            mime_type: Some("text/plain".into()),
            size: Some(4),
        };
        let block = |id| {
            ContentBlock::File(Resource {
                source: ResourceSource::Id(id),
                name: None,
                media_type: None,
                inline_text: None,
            })
        };
        let sent = std::slice::from_ref(&attachment);
        let local = block(attachment.resource_id());
        let foreign = block(format!("fastvibe-attachment:{}", Uuid::new_v4()));
        let mut blocks = vec![local.clone()];
        assert_eq!(take_sent_attachments(&mut blocks, sent), sent);
        assert!(blocks.is_empty());
        let mut mixed = vec![local, ContentBlock::text("my prompt"), foreign.clone()];
        assert_eq!(take_sent_attachments(&mut mixed, sent), sent);
        assert_eq!(mixed, [ContentBlock::text("my prompt"), foreign]);
    }
}
