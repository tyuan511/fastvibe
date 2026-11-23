//! A chat's hover card stays attached to its row without selecting the chat or taking focus.
mod requests;
mod worktree;

use super::*;
use fastvibe_app::presentation::pictures::image_file;
use fastvibe_core::{harness::RunState, repository::SessionOutputs};
use gpui_kit::base::{Align, POPUP_PRIORITY, Placement, Positioner};
use gpui_kit::component::menu::ContextMenu;
use std::{cell::Cell, rc::Rc, sync::Arc};

#[derive(IntoElement)]
pub(super) struct PreviewRow {
    pub row: ContextMenu<Stateful<Div>>,
    pub worktree: Option<environment::worktree_tag::Label>,
    pub requests: Vec<pull_requests::Item>,
    pub tail: [AnyElement; 2],
    pub session: Uuid,
    pub owner: WeakEntity<App>,
    pub focus: FocusHandle,
}

#[derive(Default)]
struct CardState {
    anchor: Rc<Cell<Bounds<Pixels>>>,
    open: bool,
    timer: Option<Task<()>>,
    load: Option<Task<()>>,
    key: Option<(PathBuf, u64)>,
    content: Option<Content>,
    cached: Option<(u64, Arc<SessionOutputs>)>,
    requests: requests::Cards,
    worktree: worktree::Hint,
}

struct Content {
    branch: Option<String>,
    outputs: Option<Arc<SessionOutputs>>,
    artifacts: Vec<PathBuf>,
    images: HashMap<PathBuf, Arc<Image>>,
}

impl Content {
    fn load(session: Uuid, directory: &Path, cached: Option<Arc<SessionOutputs>>) -> Self {
        let branch = fastvibe_core::worktree::current_branch(directory)
            .ok()
            .flatten();
        let outputs = cached.or_else(|| {
            Repository::open_reader(data_path())
                .and_then(|db| db.session_outputs(session))
                .ok()
                .map(Arc::new)
        });
        let artifacts: Vec<_> = outputs
            .iter()
            .flat_map(|o| o.live_artifacts())
            .take(2)
            .cloned()
            .collect();
        let images = artifacts
            .iter()
            .filter(|path| image_file(path))
            .filter_map(|path| Some((path.clone(), transcript::file_thumbnail(path, 320).ok()?)))
            .collect();
        Self {
            branch,
            outputs,
            artifacts,
            images,
        }
    }
}

impl CardState {
    fn release(&mut self, cx: &mut gpui_kit::App) {
        if let Some(content) = self.content.take() {
            for image in content.images.into_values() {
                image.remove_asset(cx);
            }
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        self.load = None;
        self.key = None;
        self.release(cx);
        if self.open {
            self.open = false;
            cx.notify();
        }
    }

    fn enter(&mut self, focus: Option<FocusHandle>, window: &mut Window, cx: &mut Context<Self>) {
        let wait = cx.background_executor().timer(Duration::from_millis(600));
        self.timer = Some(cx.spawn_in(window, async move |weak, cx| {
            wait.await;
            let _ = weak.update_in(cx, |state, window, cx| {
                let still_here = match focus {
                    Some(handle) => {
                        window.last_input_was_keyboard() && handle.contains_focused(window, cx)
                    }
                    None => state.anchor.get().contains(&window.mouse_position()),
                };
                if still_here
                    && !state.requests.badge_over
                    && !state.requests.open
                    && !state.worktree.over
                    && can_show(window, cx)
                {
                    state.open = true;
                    cx.notify();
                }
            });
        }));
    }

    fn refresh(&mut self, id: Uuid, key: (PathBuf, u64), cx: &mut Context<Self>) {
        let directory = key.0.clone();
        let revision = key.1;
        let cached = self
            .cached
            .as_ref()
            .filter(|(at, _)| *at == revision)
            .map(|(_, o)| o.clone());
        self.key = Some(key);
        // Coalesce incoming token bursts. On a new hover, read immediately and recheck
        // the branch and artifact files even if the transcript timestamp has not changed.
        let delay = self
            .content
            .as_ref()
            .map(|_| cx.background_executor().timer(Duration::from_millis(700)));
        self.load = Some(cx.spawn(async move |weak, cx| {
            if let Some(delay) = delay {
                delay.await;
            }
            let loaded = cx
                .background_spawn(async move { Content::load(id, &directory, cached) })
                .await;
            let _ = weak.update(cx, |state, cx| {
                state.release(cx);
                state.cached = loaded.outputs.clone().map(|o| (revision, o));
                state.content = Some(loaded);
                state.load = None;
                cx.notify();
            });
        }));
    }
}

fn can_show(window: &Window, cx: &gpui_kit::App) -> bool {
    !cx.has_active_drag()
        && !window
            .context_stack()
            .iter()
            .any(|c| c.contains("PopupMenu"))
}

impl RenderOnce for PreviewRow {
    fn render(self, w: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let id = self.session;
        let state = w.use_keyed_state(
            SharedString::from(format!("session-preview-{id}")),
            cx,
            |w, cx| {
                let focus = self.focus.clone();
                cx.on_focus_in(&self.focus, w, move |s: &mut CardState, w, cx| {
                    if w.last_input_was_keyboard() && can_show(w, cx) {
                        s.enter(Some(focus.clone()), w, cx);
                    }
                })
                .detach();
                cx.on_focus_out(&self.focus, w, |s: &mut CardState, _, _, cx| s.close(cx))
                    .detach();
                cx.on_release(|s: &mut CardState, cx| s.release(cx))
                    .detach();
                CardState::default()
            },
        );
        if self.requests.is_empty()
            && (state.read(cx).requests.badge_over || state.read(cx).requests.open)
        {
            state.update(cx, |state, cx| {
                state.requests.badge_over = false;
                state.close_pr(cx);
            });
        }
        if self.worktree.is_none() && state.read(cx).worktree.over {
            state.update(cx, |state, cx| {
                state.worktree.over = false;
                state.close_worktree(cx);
            });
        }
        let anchor = state.read(cx).anchor.clone();
        let measured = anchor.clone();
        let open = state.read(cx).open;
        let pr_open = state.read(cx).requests.open;
        let hover = state.clone();
        let down = state.clone();
        let escape = state.clone();
        let owner = self.owner.clone();
        let row = self
            .row
            .when_some(self.worktree.as_ref(), |row, label| {
                row.child(worktree::mark(label, &state, cx))
            })
            .when(!self.requests.is_empty(), |row| {
                row.child(requests::badge(&self.requests, &state, cx))
            })
            .children(self.tail);
        let mut row = div()
            .w_full()
            .flex_shrink_0()
            .child(row)
            .on_children_prepainted(move |bounds, w, _| {
                if let Some(b) = bounds.first()
                    && measured.replace(*b) != *b
                    && (open || pr_open)
                {
                    w.request_animation_frame();
                }
            })
            .id(SharedString::from(format!("preview-trigger-{id}")))
            .on_hover(move |over, w, cx| {
                hover.update(cx, |s, cx| {
                    if *over
                        && !s.requests.badge_over
                        && !s.requests.open
                        && !s.worktree.over
                        && can_show(w, cx)
                    {
                        s.enter(None, w, cx);
                    } else {
                        s.close(cx);
                    }
                });
            })
            .on_key_down(move |event, w, cx| {
                if event.keystroke.key == "escape" && escape.read(cx).open {
                    escape.update(cx, |s, cx| s.close(cx));
                    let _ = owner.update(cx, |app, cx| {
                        if app.sidebar_selection.clear() {
                            cx.notify();
                        }
                    });
                    w.prevent_default();
                    cx.stop_propagation();
                }
            })
            .capture_any_mouse_down(move |event, _, cx| {
                down.update(cx, |s, cx| {
                    s.close(cx);
                    s.close_worktree(cx);
                    if !s.requests.contains(event.position) {
                        s.close_pr(cx);
                    }
                })
            });
        if let Some(label) = &self.worktree
            && let Some(hint) = worktree::popup(label, &state, w, cx)
        {
            return row.child(hint);
        }
        if pr_open {
            if !can_show(w, cx) || w.has_active_dialog(cx) {
                state.update(cx, |s, cx| s.close_pr(cx));
                return row;
            }
            if let Some(owner) = self.owner.upgrade() {
                let store = owner.read(cx).panes.pull_requests.clone();
                return row.children(requests::render(
                    &self.requests,
                    &state,
                    &store,
                    anchor.get(),
                    w,
                    cx,
                ));
            }
        }
        if !open {
            return row;
        }
        if !can_show(w, cx) {
            state.update(cx, |s, cx| s.close(cx));
            return row;
        }
        let Some(owner) = self.owner.upgrade() else {
            return row;
        };
        let app = owner.read(cx);
        let Some(chat) = app.controller.snapshot.sessions.iter().find(|s| s.id == id) else {
            return row;
        };
        let status = app.session_row_status(chat);
        let cache = RowCache::for_session(chat, status);
        let now = now_ms();
        let model = app
            .controller
            .catalogs()
            .get(&chat.harness)
            .and_then(|models| models.iter().find(|m| m.id == chat.model))
            .map(|m| m.label.as_str())
            .unwrap_or(&chat.model)
            .to_owned();
        let card = SessionCard {
            title: chat.title.clone(),
            harness: chat.harness,
            model,
            state: chat.state,
            status,
            cache,
            updated: chat.updated_ms,
        };
        let key = (chat.working_directory.clone(), chat.updated_ms);
        if state.read(cx).key.as_ref() != Some(&key) && state.read(cx).load.is_none() {
            let session = chat.id;
            state.update(cx, |s, cx| s.refresh(session, key, cx));
        }
        cache::CacheWake::arm(
            SharedString::from(format!("preview-cache-{id}")),
            cache.next_change(now, true),
            w,
            cx,
        );
        let s = state.read(cx);
        let mut anchor = s.anchor.get();
        anchor.origin.y -= px(4.);
        let content = card
            .render(s.content.as_ref(), w.scale_factor(), now, cx)
            .with_animation(
                "session-preview-in",
                Animation::new(Duration::from_millis(150)).with_easing(|t| 1. - (1. - t).powi(3)),
                |el, t| el.relative().left(px(-8.) * (1. - t)).opacity(t),
            );
        let card = Positioner::side(anchor)
            .placement(Placement::Right)
            .align(Align::Start)
            .offset(px(10.))
            .margin(px(8.))
            .child(content);
        row = row.child(deferred(card).with_priority(POPUP_PRIORITY - 1));
        row
    }
}

struct SessionCard {
    title: String,
    harness: HarnessId,
    model: String,
    state: RunState,
    status: SessionStatus,
    cache: RowCache,
    updated: u64,
}

impl SessionCard {
    fn render(self, content: Option<&Content>, scale: f32, now: u64, cx: &gpui_kit::App) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let outputs = content.and_then(|c| c.outputs.as_deref());
        let branch = content.and_then(|c| c.branch.as_ref());
        let label = match self.model.as_str() {
            "" => self.harness.label().to_owned(),
            "default" => format!("{} · 默认模型", self.harness.label()),
            model => format!("{} · {model}", self.harness.label()),
        };
        let starting = self.state == RunState::Starting;
        let mut text = match self.status {
            SessionStatus::WaitingForYou => match outputs.map(|o| o.waiting) {
                Some(n) if n > 0 => format!("{n} 项待处理"),
                _ => "等待处理".into(),
            },
            SessionStatus::Running if starting => "正在启动".into(),
            SessionStatus::Running => "运行中".into(),
            SessionStatus::Failed => format!("失败 {}", relative_time(self.updated)),
            SessionStatus::Idle if outputs.is_some_and(|o| !o.has_run) => "新会话".into(),
            SessionStatus::Idle if outputs.is_none() => relative_time(self.updated),
            SessionStatus::Idle => format!(
                "{} {}",
                workspace::run_state_text(self.state),
                relative_time(self.updated)
            ),
        };
        if self.status == SessionStatus::Idle
            && let Some(ms) = outputs.and_then(|o| o.turn_ms)
        {
            text.push_str(&format!(" · 用时 {}", palette::elapsed_label(0, ms)));
        }
        let mark = if self.status == SessionStatus::Idle
            && outputs.is_some_and(|o| o.has_run)
            && self.state == RunState::Completed
        {
            div().child(
                app_icon("icons/hugeicons/checkmark-circle.svg")
                    .size(crate::ui::tokens::ICON_SM)
                    .text_color(theme.success),
            )
        } else if self.status == SessionStatus::Idle {
            div()
        } else {
            div().child(status_mark(self.status, starting, cx))
        };
        let details = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(muted)
            .child(palette::harness_mark(self.harness, px(14.), cx))
            .child(div().min_w_0().truncate().child(label))
            .when_some(branch, |row, b| {
                row.child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            app_icon("icons/hugeicons/git-branch.svg")
                                .size(px(12.))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(theme.mono_font_family.clone())
                                .child(b.clone()),
                        ),
                )
            });
        let mut card = div()
            .w(px(340.))
            .rounded(crate::ui::tokens::RADIUS_LG)
            .bg(theme.popover)
            .border(px(if scale >= 2. { 0.5 } else { 1. }))
            .border_color(theme.border)
            .shadow(palette::card_shadow(cx))
            .text_color(theme.popover_foreground)
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(14.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.title),
                    )
                    .child(details),
            );
        if let (Some(content), Some(outputs)) = (content, outputs) {
            card = card.children(output_body(outputs, content, cx));
        } else if content.is_none() {
            card = card.child(
                div()
                    .px(px(14.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children([1., 2. / 3.].map(|width| {
                        div()
                            .w(relative(width))
                            .h(px(12.))
                            .rounded(px(4.))
                            .bg(theme.muted)
                    })),
            );
        }
        card.child(
            div()
                .border_t_1()
                .border_color(theme.border)
                .px(px(14.))
                .py(px(8.))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x(px(12.))
                .gap_y(px(4.))
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(muted)
                .font_features(tabular_numbers())
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .child(mark)
                        .child(div().min_w_0().truncate().child(text)),
                )
                .children(self.cache.footer(now, cx)),
        )
    }
}

fn output_body(outputs: &SessionOutputs, content: &Content, cx: &gpui_kit::App) -> Option<Div> {
    let theme = cx.theme();
    let mut body = div()
        .px(px(14.))
        .pb(px(12.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .text_size(px(12.))
        .line_height(px(17.4));
    if content.artifacts.is_empty() && outputs.references.is_empty() {
        return outputs.reply.as_ref().map(|reply| {
            body.child(
                div().line_clamp(3).child(
                    fastvibe_app::presentation::file_refs::citation_labels(reply).into_owned(),
                ),
            )
        });
    }
    if !content.artifacts.is_empty() {
        let mut tiles = div().flex().gap(px(8.));
        for path in &content.artifacts {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let icon = if image_file(path) {
                "icons/hugeicons/image.svg"
            } else {
                "icons/hugeicons/file.svg"
            };
            let panel = div()
                .w_full()
                .aspect_ratio(1.6)
                .p(px(7.))
                .rounded(px(10.))
                .bg(theme.secondary)
                .child(
                    div()
                        .size_full()
                        .rounded(px(4.))
                        .overflow_hidden()
                        .bg(theme.background)
                        .flex()
                        .items_center()
                        .justify_center()
                        .map(|page| match content.images.get(path) {
                            Some(image) => page.child(
                                img(image.clone())
                                    .size_full()
                                    .object_fit(ObjectFit::Contain),
                            ),
                            None => page.child(
                                app_icon(icon)
                                    .size(px(26.))
                                    .text_color(theme.muted_foreground),
                            ),
                        }),
                );
            tiles = tiles.child(
                div()
                    .w(px(151.))
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(panel)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(app_icon(icon).size(px(12.)).flex_shrink_0())
                            .child(div().truncate().child(name)),
                    ),
            );
        }
        body = body.child(tiles);
    }
    if !outputs.references.is_empty() {
        let mut refs = div().flex().flex_col();
        for r in outputs.references.iter().take(3) {
            refs = refs.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(22.))
                    .child(
                        app_icon(if r.pull {
                            "icons/hugeicons/pull-request.svg"
                        } else {
                            "icons/hugeicons/radio-button.svg"
                        })
                        .size(px(14.))
                        .text_color(theme.muted_foreground),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .child(format!("{}#{}", r.repo, r.number)),
                    ),
            );
        }
        if outputs.references.len() > 3 {
            refs = refs.child(
                div()
                    .pl(px(22.))
                    .h(px(22.))
                    .text_color(theme.muted_foreground)
                    .child(format!("还有 {} 个引用", outputs.references.len() - 3)),
            );
        }
        body = body.child(refs);
    }
    Some(body)
}
