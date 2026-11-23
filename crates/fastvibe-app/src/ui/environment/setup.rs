use super::*;
use fastvibe_core::repository::{SetupAction, WorktreeSetup};
use gpui_kit::component::FocusableExt;

#[derive(Default)]
pub(in crate::ui) struct SetupWatch {
    key: Option<(Uuid, bool, Option<PathBuf>)>,
    state: Option<WorktreeSetup>,
    action: Option<Uuid>,
    detail: String,
    poll: Option<Task<()>>,
}
impl SetupWatch {
    pub(super) fn invalidate(&mut self) {
        self.key = None;
    }
}

impl App {
    pub(in crate::ui) fn sync_setup_watch(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let next = self.controller.active().and_then(|s| {
            let preparing =
                self.controller.preparing_checkout(s.id) || self.setup.action == Some(s.id);
            (preparing || s.checkout.is_some())
                .then(|| (s.id, preparing, s.checkout.as_ref().map(|c| c.path.clone())))
        });
        if next == self.setup.key && next.is_some() {
            return;
        }
        if next.is_none() {
            self.setup = Default::default();
            return;
        }
        self.setup.poll = None;
        self.setup.key = next;
        if !self.read_setup_status() {
            return;
        }
        self.setup.poll = Some(cx.spawn_in(w, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                if !weak
                    .update(cx, |app, cx| {
                        let old = (app.setup.state.clone(), app.setup.detail.clone());
                        let live = app.read_setup_status();
                        if old != (app.setup.state.clone(), app.setup.detail.clone()) {
                            cx.notify();
                        }
                        live
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
    }

    fn read_setup_status(&mut self) -> bool {
        let Some((id, _, _)) = self.setup.key else {
            return false;
        };
        let state = self.controller.repo.worktree_setup(id);
        self.setup.state = match state {
            Ok(state) => state,
            Err(e) => Some(WorktreeSetup::Failed(e.to_string())),
        };
        if matches!(
            self.setup.state,
            Some(WorktreeSetup::Failed(_) | WorktreeSetup::Running)
        ) {
            if let Ok(log) = self.controller.repo.worktree_setup_tail(id) {
                let mut lines: Vec<_> = log.trim_end().lines().rev().take(6).collect();
                lines.reverse();
                self.setup.detail = lines.join("\n");
            }
        } else {
            self.setup.detail.clear();
        }
        self.controller.preparing_checkout(id)
            || self.setup.action == Some(id)
            || matches!(
                self.setup.state,
                Some(WorktreeSetup::Running | WorktreeSetup::Stopping)
            )
    }

    pub(in crate::ui) fn setup_line(&self, cx: &Context<Self>) -> Option<Div> {
        let (id, working, _) = self.setup.key.as_ref()?;
        let id = *id;
        let output = Button::new("worktree-setup-output")
            .focus_ring(false)
            .ghost()
            .small()
            .h(px(28.))
            .label("查看输出")
            .on_click(cx.listener(move |app, _, w, cx| app.setup_output_dialog(id, w, cx)));
        match &self.setup.state {
            Some(WorktreeSetup::Failed(message)) => {
                let waits = self
                    .controller
                    .snapshot
                    .projects
                    .iter()
                    .find(|p| Some(p.id) == self.controller.snapshot.active_project)
                    .is_some_and(|p| p.worktree_settings.wait);
                let retry = Button::new("worktree-setup-retry")
                    .focus_ring(false)
                    .primary()
                    .small()
                    .h(px(30.))
                    .disabled(*working)
                    .label("重试")
                    .on_click(cx.listener(move |app, _, w, cx| {
                        app.resolve_setup(id, SetupAction::Retry, w, cx)
                    }));
                let skip = Button::new("worktree-setup-skip")
                    .focus_ring(false)
                    .outline()
                    .small()
                    .h(px(30.))
                    .disabled(*working)
                    .label("跳过并继续")
                    .on_click(cx.listener(move |app, _, w, cx| {
                        app.resolve_setup(id, SetupAction::Skip, w, cx)
                    }));
                Some(
                    div()
                        .mb(px(8.))
                        .w_full()
                        .px(px(14.))
                        .py(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded(px(12.))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .items_start()
                                .child(
                                    app_icon("icons/hugeicons/alert-circle.svg")
                                        .size(px(16.))
                                        .text_color(cx.theme().danger),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_size(px(13.))
                                                .child("Worktree 没能准备好"),
                                        )
                                        .child(
                                            div()
                                                .text_color(cx.theme().muted_foreground)
                                                .text_size(px(13.))
                                                .child(message.clone()),
                                        )
                                        .when(waits, |v| {
                                            v.child(
                                                div()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .text_size(px(12.))
                                                    .child("首条消息正在等待工作树准备。"),
                                            )
                                        }),
                                ),
                        )
                        .when(!self.setup.detail.is_empty(), |v| {
                            v.child(
                                div()
                                    .ml(px(24.))
                                    .max_h(px(160.))
                                    .overflow_y_scrollbar()
                                    .bg(cx.theme().secondary)
                                    .px(px(10.))
                                    .py(px(8.))
                                    .rounded(px(8.))
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(12.))
                                    .child(self.setup.detail.clone()),
                            )
                        })
                        .child(
                            div()
                                .ml(px(24.))
                                .flex()
                                .flex_wrap()
                                .gap(px(6.))
                                .child(retry)
                                .child(skip)
                                .child(output),
                        ),
                )
            }
            Some(WorktreeSetup::Running | WorktreeSetup::Pending | WorktreeSetup::Stopping)
            | None
                if *working
                    || matches!(
                        self.setup.state,
                        Some(
                            WorktreeSetup::Running
                                | WorktreeSetup::Pending
                                | WorktreeSetup::Stopping
                        )
                    ) =>
            {
                let running = matches!(self.setup.state, Some(WorktreeSetup::Running));
                let text = if self.setup.state == Some(WorktreeSetup::Stopping) {
                    "正在跳过准备…"
                } else if running {
                    "正在准备工作树…"
                } else if *working {
                    "正在创建工作树…"
                } else {
                    "发送时准备工作树"
                };
                Some(
                    div()
                        .min_h(px(28.))
                        .min_w_0()
                        .px(px(12.))
                        .mb(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(cx.theme().muted_foreground)
                        .child(if *working || running {
                            Spinner::new().small().into_any_element()
                        } else {
                            app_icon("icons/hugeicons/git-fork.svg")
                                .size(px(14.))
                                .into_any_element()
                        })
                        .child(text)
                        .when(running, |v| {
                            v.child(
                                div().flex_1().min_w_0().truncate().child(
                                    self.setup.detail.lines().last().unwrap_or("").to_owned(),
                                ),
                            )
                            .child(
                                Button::new("worktree-skip-running")
                                    .focus_ring(false)
                                    .small()
                                    .ghost()
                                    .label("跳过并继续")
                                    .on_click(cx.listener(move |app, _, w, cx| {
                                        match app
                                            .controller
                                            .repo
                                            .resolve_worktree_setup(id, SetupAction::Skip)
                                        {
                                            Ok(()) => {
                                                app.setup.state = Some(WorktreeSetup::Stopping);
                                                cx.notify();
                                            }
                                            Err(e) => app.report(e, w, cx),
                                        }
                                    })),
                            )
                            .child(output)
                        }),
                )
            }
            _ => None,
        }
    }
    fn resolve_setup(
        &mut self,
        id: Uuid,
        action: SetupAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.controller.snapshot.active_session != Some(id)
            || self.controller.preparing_checkout(id)
            || self.setup.action == Some(id)
        {
            return;
        }
        let draft = self.draft.read(cx).value().to_string();
        let waiting = self
            .controller
            .snapshot
            .projects
            .iter()
            .find(|p| Some(p.id) == self.controller.snapshot.active_project)
            .is_some_and(|p| p.worktree_settings.wait);
        if waiting
            && self
                .controller
                .view
                .as_ref()
                .is_some_and(|v| v.runs.is_empty())
            && (!draft.trim().is_empty() || self.has_draft_attachments())
        {
            self.submit_checkout_after(id, draft, Some(action), w, cx);
            return;
        }
        let worker = match self.controller.repo.worker_connection() {
            Ok(r) => r,
            Err(e) => {
                self.report(e, w, cx);
                return;
            }
        };
        let job = cx.background_spawn(async move { worker.resolve_worktree_setup(id, action) });
        self.setup.state = Some(WorktreeSetup::Running);
        self.setup.action = Some(id);
        self.setup.key = None;
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |app, w, cx| {
                if app.setup.action == Some(id) {
                    app.setup.action = None;
                }
                if let Err(e) = result {
                    app.report(e, w, cx);
                }
                app.worktrees_changed(w, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn setup_output_dialog(&self, id: Uuid, w: &mut Window, cx: &mut Context<Self>) {
        let repo = match self.controller.repo.worker_connection() {
            Ok(r) => r,
            Err(e) => {
                w.push_notification(Notification::error(e.to_string()), cx);
                return;
            }
        };
        let log = cx.new(|cx: &mut Context<SetupLog>| {
            let mut log = SetupLog {
                repo,
                session: id,
                output: String::new(),
                error: None,
            };
            if log.refresh() {
                cx.spawn(async move |weak, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        if !weak
                            .update(cx, |p, cx| {
                                let live = p.refresh();
                                cx.notify();
                                live
                            })
                            .unwrap_or(false)
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
            log
        });
        w.open_dialog(cx, move |dialog, w, _| {
            dialog
                .title("工作树准备的输出")
                .width(px(672.).min(w.viewport_size().width * 0.9))
                .child(log.clone())
        });
    }
}
struct SetupLog {
    repo: Repository,
    session: Uuid,
    output: String,
    error: Option<String>,
}
impl SetupLog {
    fn refresh(&mut self) -> bool {
        let repo = &self.repo;
        match repo.worktree_setup_output(self.session) {
            Ok(log) => {
                self.output = log;
                self.error = None;
            }
            Err(e) => {
                self.error = Some(e.to_string());
                return false;
            }
        }
        matches!(
            repo.worktree_setup(self.session),
            Ok(Some(
                WorktreeSetup::Running | WorktreeSetup::Pending | WorktreeSetup::Stopping
            ))
        )
    }
}
impl Render for SetupLog {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("setup-log")
            .max_h(w.viewport_size().height * 0.6)
            .overflow_y_scroll()
            .p(px(10.))
            .rounded(px(8.))
            .bg(cx.theme().secondary)
            .child(if let Some(e) = &self.error {
                div()
                    .text_color(cx.theme().danger)
                    .child(e.clone())
                    .into_any_element()
            } else if self.output.is_empty() {
                div()
                    .text_size(px(12.))
                    .child("还没有输出。")
                    .into_any_element()
            } else {
                use gpui_kit::component::text::TextView;
                TextView::markdown("setup-output-text", transcript::fenced_code(&self.output))
                    .selectable(true)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.))
                    .into_any_element()
            })
    }
}
