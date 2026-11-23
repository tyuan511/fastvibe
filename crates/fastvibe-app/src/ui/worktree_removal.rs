use super::*;
use fastvibe_app::controller::GitActivity;
use fastvibe_core::worktree::draft::{Removal, RemovalOutcome};
use gpui_kit::component::FocusableExt;
use std::sync::Arc;

impl App {
    pub(super) fn review_worktree_removals(
        &self,
        ids: Vec<Uuid>,
        reason: RemovalReason,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = self.panes.host() {
            window.defer(cx, move |window, cx| {
                let _ = host.update(cx, |app, cx| {
                    app.review_worktree_removals(ids, reason, window, cx)
                });
            });
            return;
        }
        cx.spawn_in(window, async move |owner, cx| {
            Self::run_worktree_removals(ids, reason, &owner, cx).await;
        })
        .detach();
    }

    pub(super) async fn run_worktree_removals(
        ids: Vec<Uuid>,
        reason: RemovalReason,
        owner: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
    ) {
        let Ok(worker) = owner.update_in(cx, |app, window, cx| {
            app.controller
                .repo
                .worker_connection()
                .map_err(|error| app.report(error, window, cx))
        }) else {
            return;
        };
        let Ok(mut worker) = worker else { return };
        let mut seen = HashSet::new();
        for id in ids {
            let (next, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = worker.review_worktree_removal(id, reason);
                    (worker, result)
                })
                .await;
            worker = next;
            let review = match result {
                Ok(Some(review)) => review,
                Ok(None) if reason != RemovalReason::Manual => continue,
                result => {
                    let text = match result {
                        Ok(_) => "工作树目录已移除".into(),
                        Err(error) => format!("无法检查工作树：{error:#}"),
                    };
                    let _ = owner.update_in(cx, |_, window, cx| {
                        window.push_notification(Notification::error(text), cx);
                    });
                    continue;
                }
            };
            if !seen.insert(review.checkout().path.clone()) {
                continue;
            }
            let mut review = Some(review);
            loop {
                let state = owner.update_in(cx, |app, window, cx| {
                    if window.has_active_dialog(cx) {
                        return (true, None);
                    }
                    let finished = app.controller.repo.session(id).ok().and_then(|session| {
                        if reason == RemovalReason::Archived && !session.archived {
                            return None;
                        }
                        Some(app.open_worktree_removal(
                            id,
                            reason,
                            session.title,
                            review.take()?,
                            window,
                            cx,
                        ))
                    });
                    (false, finished)
                });
                match state {
                    Ok((true, _)) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(150))
                            .await
                    }
                    Ok((false, finished)) => {
                        if let Some(finished) = finished {
                            let _ = finished.recv().await;
                        }
                        break;
                    }
                    Err(_) => return,
                }
            }
        }
    }

    fn open_worktree_removal(
        &self,
        id: Uuid,
        reason: RemovalReason,
        title: String,
        review: Removal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> async_channel::Receiver<()> {
        let (done, finished) = async_channel::bounded(1);
        let owner = cx.weak_entity();
        let terminals = self.worktree_terminals(id, &review.checkout().path, cx);
        let keep_focus = cx.focus_handle();
        let form = cx.new(|_| RemovalPrompt {
            owner,
            id,
            reason,
            title,
            _done: done,
            terminals,
            review: Arc::new(review),
            busy: false,
            error: None,
            keep_focus: keep_focus.clone(),
        });
        window.open_dialog(cx, move |dialog, _, cx| {
            let busy = form.read(cx).busy;
            dialog
                .title("移除工作树？")
                .width(px(528.))
                .keyboard(!busy)
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(form.clone())
        });
        window.defer(cx, move |window, cx| keep_focus.focus(window, cx));
        finished
    }
}

struct RemovalPrompt {
    owner: WeakEntity<App>,
    id: Uuid,
    reason: RemovalReason,
    title: String,
    // The waiter resumes when the dialog releases this view, including Escape and forced close.
    _done: async_channel::Sender<()>,
    review: Arc<Removal>,
    terminals: HashSet<EntityId>,
    busy: bool,
    error: Option<String>,
    keep_focus: FocusHandle,
}

impl RemovalPrompt {
    fn submit(&mut self, delete_branch: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.error.is_some() {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let path = &self.review.checkout().path;
        let app = owner.read(cx);
        let terminals = app.worktree_terminals(self.id, path, cx);
        if !terminals.is_subset(&self.terminals) {
            self.terminals = terminals;
            window.push_notification(Notification::info("工作树已打开新的终端，请确认后重试"), cx);
            cx.notify();
            return;
        }
        let work = app.controller.repo.worker_connection().and_then(|worker| {
            let lease = app
                .controller
                .begin_git_operation(path, GitActivity::RemoveWorktree)?;
            Ok((worker, lease))
        });
        let (worker, lease) = match work {
            Ok(work) => work,
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                cx.notify();
                return;
            }
        };
        owner.update(cx, |app, cx| app.close_worktree_terminals(&terminals, cx));
        self.busy = true;
        let review = self.review.clone();
        let id = self.id;
        let reason = self.reason;
        let job = cx.background_spawn(async move {
            let _lease = lease;
            worker.remove_worktree(id, reason, &review, delete_branch)
        });
        cx.spawn_in(window, async move |prompt, cx| {
            let result = job.await;
            let _ = prompt.update_in(cx, |prompt, window, cx| {
                prompt.busy = false;
                let message = match result {
                    Ok(RemovalOutcome::FolderRemoved) => {
                        Notification::success("已移除工作树，分支已保留")
                    }
                    Ok(RemovalOutcome::FolderAndBranchRemoved) => {
                        Notification::success("已移除工作树及其分支")
                    }
                    Ok(RemovalOutcome::BranchKept(error)) => {
                        Notification::info(format!("已移除目录，分支已保留。{error}"))
                    }
                    Err(error) => {
                        prompt.error = Some(format!("{error:#}"));
                        cx.notify();
                        return;
                    }
                };
                window.close_dialog(cx);
                let _ = prompt
                    .owner
                    .update(cx, |app, cx| app.worktrees_changed(window, cx));
                window.push_notification(message, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn check_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let worker = match owner.read(cx).controller.repo.worker_connection() {
            Ok(worker) => worker,
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                cx.notify();
                return;
            }
        };
        self.busy = true;
        let id = self.id;
        let reason = self.reason;
        let job = cx.background_spawn(async move { worker.review_worktree_removal(id, reason) });
        cx.spawn_in(window, async move |prompt, cx| {
            let result = job.await;
            let _ = prompt.update_in(cx, |prompt, _, cx| {
                prompt.busy = false;
                prompt.error = match result {
                    Ok(Some(review)) => {
                        prompt.terminals =
                            prompt.owner.upgrade().map_or_else(HashSet::new, |app| {
                                app.read(cx)
                                    .worktree_terminals(id, &review.checkout().path, cx)
                            });
                        prompt.review = Arc::new(review);
                        None
                    }
                    Ok(None) => Some("此工作树已不可移除。".into()),
                    Err(error) => Some(format!("{error:#}")),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for RemovalPrompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tree = self.review.checkout();
        let changes = self.review.changes();
        let unpushed = self.review.unpushed();
        let delete_branch = self.review.can_delete_branch();
        let details = match self.reason {
            RemovalReason::Manual => "移除工作树目录后，会话记录会保留。".into(),
            RemovalReason::Archived => {
                format!("「{}」已归档。可单独移除会话的工作树目录。", self.title)
            }
            RemovalReason::Deleting => format!(
                "「{}」的工作树可保留或移除。会话记录将永久删除。",
                self.title
            ),
        };
        let warning = |text: String| {
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .rounded(px(10.))
                .bg(theme.secondary)
                .px(px(12.))
                .py(px(10.))
                .text_size(crate::ui::tokens::TEXT_BODY)
                .child(
                    app_icon("icons/hugeicons/alert-circle.svg")
                        .size(px(14.))
                        .flex_shrink_0()
                        .text_color(theme.warning),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_color(theme.muted_foreground)
                        .child(text),
                )
        };
        let at_stake = changes > 0 || unpushed > 0 && !delete_branch;
        let remove_folder = || {
            Button::new("remove-worktree-folder")
                .focus_ring(false)
                .label(if at_stake {
                    "移除工作树"
                } else {
                    "移除目录并保留分支"
                })
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, window, cx| this.submit(false, window, cx)))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(12.))
                    .gap_y(px(4.))
                    .text_size(crate::ui::tokens::TEXT_CAPTION)
                    .child(worktree_location(
                        "icons/hugeicons/folder.svg",
                        tree.path
                            .file_name()
                            .unwrap_or(tree.path.as_os_str())
                            .to_string_lossy()
                            .into_owned(),
                    ))
                    .child(worktree_location(
                        "icons/hugeicons/git-branch.svg",
                        tree.branch.clone(),
                    )),
            )
            .child(
                div()
                    .text_size(crate::ui::tokens::TEXT_BODY)
                    .text_color(theme.muted_foreground)
                    .child(details),
            )
            .when(changes > 0, |body| {
                body.child(warning(format!(
                    "移除目录将丢失其中 {changes} 项未提交或被忽略的改动。"
                )))
            })
            .when(unpushed > 0 && !delete_branch, |body| {
                body.child(warning(format!(
                    "分支中有 {unpushed} 个未推送的提交。保留分支可在原位置恢复工作树。"
                )))
            })
            .when(delete_branch, |body| {
                body.child(
                    div()
                        .text_size(crate::ui::tokens::TEXT_BODY)
                        .text_color(theme.muted_foreground)
                        .child("分支的改动已合入基础分支，可以一并删除本地分支。"),
                )
            })
            .when(!self.terminals.is_empty(), |body| {
                body.child(warning(format!(
                    "移除时会关闭 {} 个相关终端。",
                    self.terminals.len()
                )))
            })
            .when_some(self.error.clone(), |body, error| {
                body.child(
                    div()
                        .text_size(crate::ui::tokens::TEXT_BODY)
                        .text_color(theme.danger)
                        .child(error),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .pt(px(4.))
                    .when(self.busy, |row| row.child(Spinner::new().small()))
                    .when(self.error.is_none() && delete_branch, |row| {
                        row.child(div().mr_auto().child(remove_folder().ghost()))
                    })
                    .child(
                        Button::new("cancel-worktree-removal")
                            .focus_ring(false)
                            .label("保留工作树")
                            .track_focus(&self.keep_focus)
                            .disabled(self.busy)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .when(self.error.is_some(), |row| {
                        row.child(
                            Button::new("review-worktree-again")
                                .focus_ring(false)
                                .label("重新检查")
                                .disabled(self.busy)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.check_again(window, cx)),
                                ),
                        )
                    })
                    .when(self.error.is_none() && !delete_branch, |row| {
                        row.child(if at_stake {
                            remove_folder().danger()
                        } else {
                            remove_folder().primary()
                        })
                    })
                    .when(self.error.is_none() && delete_branch, |row| {
                        row.child(
                            Button::new("remove-worktree-and-branch")
                                .focus_ring(false)
                                .primary()
                                .label("移除目录和分支")
                                .disabled(self.busy)
                                .on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.submit(true, window, cx)
                                    }),
                                ),
                        )
                    }),
            )
    }
}

fn worktree_location(icon: &'static str, value: String) -> impl IntoElement {
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .child(app_icon(icon).size(px(14.)).flex_shrink_0())
        .child(div().truncate().child(value))
}
