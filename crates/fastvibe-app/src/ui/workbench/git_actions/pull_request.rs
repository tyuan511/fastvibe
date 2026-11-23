use super::*;
use fastvibe_app::controller::GitActivity;
use fastvibe_core::worktree::github::{BranchComparison, PullRequestDraft, PullRequestPlan};
use gpui_kit::component::FocusableExt;

impl App {
    pub(in crate::ui) fn open_pull_request_dialog(
        &mut self,
        plan: PullRequestPlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.git_target(cx) else {
            return;
        };
        let form = cx.new(|cx| PullRequestForm::new(target, plan, window, cx));
        let body = form.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            let busy = body.read(cx).submitting;
            dialog
                .title("创建拉取请求")
                .width(px(480.))
                .keyboard(!busy)
                .overlay_closable(!busy)
                .close_button(!busy)
                .child(body.clone())
        });
        window.defer(cx, move |window, cx| {
            let title = form.read(cx).title.clone();
            title.update(cx, |input, cx| input.focus(window, cx));
        });
    }
}

struct PullRequestForm {
    target: Target,
    plan: PullRequestPlan,
    base: Entity<InputState>,
    bases: Vec<String>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    draft: bool,
    comparison: Option<BranchComparison>,
    comparison_task: Option<Task<()>>,
    submitting: bool,
    pushed: bool,
    error: Option<String>,
}

impl PullRequestForm {
    fn new(
        target: Target,
        plan: PullRequestPlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let base = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("目标分支")
                .default_value(plan.base.clone().unwrap_or_default())
        });
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("简述这次更改")
                .default_value(plan.title.clone())
        });
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("说明更改内容")
                .auto_grow(7, 12)
                .default_value(plan.body.clone())
        });
        cx.subscribe(&base, |form, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                form.compare(cx);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(
            &title,
            window,
            |form, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter {
                    shift: false,
                    secondary: false,
                } => form.submit(window, cx),
                _ => (),
            },
        )
        .detach();
        cx.subscribe(&body, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        let source = plan.clone();
        let bases = cx.background_spawn(async move { source.bases() });
        cx.spawn(async move |form, cx| {
            let bases = bases.await;
            let _ = form.update(cx, |form, cx| {
                form.bases = bases;
                cx.notify();
            });
        })
        .detach();
        let mut state = Self {
            target,
            plan,
            base,
            bases: Vec::new(),
            title,
            body,
            draft: false,
            comparison: None,
            comparison_task: None,
            submitting: false,
            pushed: false,
            error: None,
        };
        state.compare(cx);
        state
    }

    fn values(&self, cx: &gpui_kit::App) -> PullRequestDraft {
        PullRequestDraft {
            base: self.base.read(cx).value().trim().to_owned(),
            title: self.title.read(cx).value().trim().to_owned(),
            body: self.body.read(cx).value().to_string(),
            draft: self.draft,
        }
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        self.comparison = None;
        self.comparison_task = None;
        let base = self.base.read(cx).value().trim().to_owned();
        if !self.plan.can_use_base(&base) {
            return;
        }
        let plan = self.plan.clone();
        self.comparison_task = Some(cx.spawn(async move |form, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(160))
                .await;
            let compared = cx
                .background_executor()
                .spawn({
                    let base = base.clone();
                    async move { plan.comparison(&base) }
                })
                .await;
            let _ = form.update(cx, |form, cx| {
                if form.base.read(cx).value().trim() == base {
                    form.comparison = compared;
                    cx.notify();
                }
            });
        }));
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.values(cx);
        if self.submitting || !self.plan.accepts(&draft) {
            return;
        }
        if !self.target.current(cx) {
            self.error = Some("当前会话或工作目录已变化，请从目标分支重新打开。".into());
            cx.notify();
            return;
        }
        let Some(pane) = self.target.pane.upgrade() else {
            return;
        };
        let lease = pane
            .read(cx)
            .controller
            .begin_git_operation(&self.plan.root, GitActivity::CreatePullRequest);
        let lease = match lease {
            Ok(lease) => lease,
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        self.submitting = true;
        self.error = None;
        pane.update(cx, |app, cx| app.notify_branch_activity(cx));
        cx.notify();
        let plan = self.plan.clone();
        let root = plan.root.clone();
        let work = cx.background_spawn(async move {
            let _lease = lease;
            plan.create(&draft)
        });
        let host = self.target.host.clone();
        let session = self.target.session;
        cx.spawn_in(window, async move |form, cx| {
            let result = work.await;
            let _ = host.update_in(cx, |app, window, cx| {
                if result.is_ok() {
                    app.panes
                        .pull_requests
                        .update(cx, |store, cx| store.refresh_directory(&root, cx));
                }
                if let (Ok(created), Some(session)) = (&result, session) {
                    match app
                        .controller
                        .repo
                        .record_session_pull_request(session, &created.url)
                    {
                        Ok(()) => app.sidebar_pull_requests.invalidate(session),
                        Err(error) => app.report(
                            format!("拉取请求已创建，但无法关联到会话。{error:#}"),
                            window,
                            cx,
                        ),
                    }
                }
                app.worktrees_changed(window, cx);
            });
            let _ = form.update_in(cx, |form, window, cx| {
                form.submitting = false;
                match result {
                    Ok(created) => {
                        window.close_dialog(cx);
                        let url = created.url;
                        window.push_notification(
                            Notification::success(format!("已创建拉取请求 #{}", created.number))
                                .action(move |_, _, _| {
                                    let url = url.clone();
                                    Button::new("open-created-pr")
                                        .focus_ring(false)
                                        .ghost()
                                        .small()
                                        .label("在 GitHub 查看")
                                        .on_click(move |_, _, cx| cx.open_url(&url))
                                }),
                            cx,
                        );
                        if form.target.current(cx) {
                            let _ = form
                                .target
                                .pane
                                .update(cx, |app, cx| app.open_branch_panel(false, window, cx));
                        }
                    }
                    Err(error) => {
                        form.pushed |= error.pushed;
                        form.error = Some(error.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for PullRequestForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.submitting;
        let selected = self.base.read(cx).value().trim().to_owned();
        let counts = self
            .comparison
            .as_ref()
            .map(|facts| format!("{} 个提交 · {} 个文件", facts.commits, facts.files))
            .or_else(|| {
                (self.plan.base.as_deref() == Some(selected.as_str()))
                    .then(|| format!("{} 个提交", self.plan.commits))
            });
        let choices = self.bases.clone();
        let owner = cx.weak_entity();
        let base = if choices.is_empty() {
            Input::new(&self.base)
                .focus_ring(false)
                .small()
                .w(px(145.))
                .disabled(busy)
                .aria_label("目标分支")
                .into_any_element()
        } else {
            let caption = if selected.is_empty() {
                "选择目标分支".into()
            } else {
                selected.clone()
            };
            Button::new("pr-base-options")
                .focus_ring(false)
                .small()
                .ghost()
                .compact()
                .h(px(26.))
                .px(px(10.))
                .rounded(px(12.))
                .max_w(px(145.))
                .bg(cx.theme().secondary)
                .accessibility_label(format!("目标分支 {caption}"))
                .disabled(busy)
                .child(
                    app_icon("icons/hugeicons/git-branch.svg")
                        .size(crate::ui::tokens::ICON_SM)
                        .flex_shrink_0(),
                )
                .child(div().min_w_0().truncate().child(caption))
                .dropdown_menu(move |mut menu, _, _| {
                    menu = menu.scrollable(true).max_h(px(260.));
                    for branch in &choices {
                        let owner = owner.clone();
                        let name = branch.clone();
                        menu = menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(selected == name)
                                .on_click(move |_, window, cx| {
                                    let _ = owner.update(cx, |form, cx| {
                                        form.base.update(cx, |input, cx| {
                                            input.set_value(name.clone(), window, cx);
                                        });
                                        form.compare(cx);
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    menu
                })
                .into_any_element()
        };
        let fields = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(base)
                    .child(
                        app_icon("icons/hugeicons/arrow-left.svg")
                            .size(px(14.))
                            .text_color(cx.theme().muted_foreground)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(12.))
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(self.plan.head.clone()),
                    )
                    .when_some(counts, |row, counts| {
                        row.child(
                            caption(counts, cx)
                                .flex_shrink_0()
                                .font_features(tabular_numbers()),
                        )
                    }),
            )
            .child(caption("标题", cx))
            .child(
                Input::new(&self.title)
                    .focus_ring(false)
                    .disabled(busy)
                    .aria_label("标题"),
            )
            .child(caption("说明", cx))
            .child(Textarea::new(&self.body).disabled(busy).aria_label("说明"))
            .child(
                Checkbox::new("pr-draft")
                    .focus_ring(false)
                    .checked(self.draft)
                    .disabled(busy)
                    .label("创建为草稿")
                    .on_click(cx.listener(|form, checked: &bool, _, cx| {
                        form.draft = *checked;
                        cx.notify();
                    })),
            )
            .when_some(self.error.as_deref(), |form, error| {
                form.child(error_block(error, cx))
            });
        let submit = Button::new("submit-pr")
            .focus_ring(false)
            .primary()
            .small()
            .compact()
            .label(if busy {
                "正在创建…"
            } else {
                "创建拉取请求"
            })
            .disabled(busy || !self.plan.accepts(&self.values(cx)))
            .when(busy, |button| button.child(Spinner::new().xsmall()))
            .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx)));
        fields.child(
            div()
                .pt(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .when(self.pushed, |line| line.child(caption("分支已推送", cx)))
                        .when(self.plan.needs_push && !self.pushed, |line| {
                            line.child(caption("创建前会先推送分支", cx))
                        }),
                )
                .child(cancel_button(busy, "取消"))
                .child(submit),
        )
    }
}

fn caption(text: impl Into<SharedString>, cx: &gpui_kit::App) -> Div {
    div()
        .text_size(px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
