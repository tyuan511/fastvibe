//! Git operations are bound to the pane, repository and revision the user reviewed.
use gpui_kit::component::FocusableExt;
mod pull_request;
use super::*;
use fastvibe_core::worktree::{
    actions::{self, Revision},
    sync,
};
use gpui_kit::component::checkbox::Checkbox;
use std::collections::BTreeMap;

#[derive(Clone)]
struct Target {
    pane: WeakEntity<App>,
    host: WeakEntity<App>,
    session: Option<Uuid>,
    project: Option<Uuid>,
    cwd: PathBuf,
}

impl Target {
    fn current(&self, cx: &gpui_kit::App) -> bool {
        self.pane.upgrade().is_some_and(|pane| {
            let pane = pane.read(cx);
            pane.controller.snapshot.active_session == self.session
                && pane.controller.snapshot.active_project == self.project
                && pane.working_directory() == Some(self.cwd.as_path())
                && !pane.switch_in_progress_here()
        })
    }
}

impl App {
    fn git_target(&self, cx: &Context<Self>) -> Option<Target> {
        Some(Target {
            pane: cx.weak_entity(),
            host: self.panes.host().unwrap_or_else(|| cx.weak_entity()),
            session: self.controller.snapshot.active_session,
            project: self.controller.snapshot.active_project,
            cwd: self.working_directory()?.to_owned(),
        })
    }

    pub(in crate::ui) fn open_commit_dialog(
        &mut self,
        initial_paths: Option<HashSet<PathBuf>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.git_target(cx) else {
            return;
        };
        let panel = cx.new(|cx| CommitForm::new(target, initial_paths, w, cx));
        let body = panel.clone();
        w.open_dialog(cx, move |dialog, _, cx| {
            let pane = body.read(cx);
            let branch = pane
                .status
                .as_ref()
                .map(|s| s.revision.branch().unwrap_or("HEAD"));
            let busy = pane.operation.is_some();
            dialog
                .title(branch.map_or_else(|| "提交变更".into(), |b| format!("提交到 {b}")))
                .width(px(480.))
                .keyboard(!busy)
                .overlay_closable(!busy)
                .close_button(!busy)
                .child(body.clone())
        });
        w.defer(cx, move |w, cx| {
            let input = panel.read(cx).message.clone();
            input.update(cx, |s, cx| s.focus(w, cx));
        });
    }

    fn open_discard_dialog(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.git_target(cx) else {
            return;
        };
        let Some(git) = self
            .bench
            .git
            .as_ref()
            .and_then(|v| v.as_ref().ok()?.as_ref())
        else {
            return;
        };
        let Some(change) = self.selected_git_change(git) else {
            return;
        };
        if git.files.iter().any(|f| f.status == 'U') {
            return;
        }
        let choices: Vec<_> = git
            .files
            .iter()
            .filter(|f| f.path == change.path)
            .cloned()
            .collect();
        let root = git.root.clone();
        let revision = git.revision.clone();
        let path = change.path.clone();
        let body = cx.new(|_| DiscardForm {
            target,
            root,
            revision,
            path,
            choices,
            busy: false,
            error: None,
        });
        w.open_dialog(cx, move |dialog, _, cx| {
            let form = body.read(cx);
            let label = form
                .path
                .file_name()
                .unwrap_or(form.path.as_os_str())
                .to_string_lossy();
            dialog
                .title(format!("放弃「{label}」的更改？"))
                .width(px(396.))
                .keyboard(!form.busy)
                .overlay_closable(!form.busy)
                .close_button(!form.busy)
                .child(body.clone())
        });
    }

    fn selected_git_change<'a>(&self, git: &'a Changes) -> Option<&'a Change> {
        match self.bench.document.as_ref()? {
            Document::Diff(change) | Document::GitFile(change) => {
                git.files.iter().find(|x| *x == change)
            }
            _ => None,
        }
    }

    pub(super) fn change_actions_footer(&self, cx: &Context<Self>) -> Option<Div> {
        let git = self.bench.git.as_ref()?.as_ref().ok()?.as_ref()?;
        if git.files.is_empty() {
            return None;
        }
        let paths: HashSet<_> = git.files.iter().map(|f| &f.path).collect();
        let (a, d) = git
            .line_counts
            .values()
            .fold((0u64, 0u64), |(a, d), (b, e)| {
                (a.saturating_add(*b), d.saturating_add(*e))
            });
        let selected = self.selected_git_change(git);
        let blocked = self.switch_in_progress_here() || git.files.iter().any(|f| f.status == 'U');
        let hint = if blocked {
            "当前工作树有冲突或正在切换分支".to_owned()
        } else {
            selected.map_or_else(
                || "先选择一个工作树中的变更".to_owned(),
                |c| format!("放弃 {} 的全部更改", c.path.display()),
            )
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .border_t_1()
                .border_color(cx.theme().border)
                .py(px(6.))
                .px(px(8.))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .child(format!("{} 个文件", paths.len())),
                        )
                        .when(a != 0 || d != 0, |r| r.child(line_counts(a, d, cx))),
                )
                .child(
                    Button::new("discard-current-file")
                        .focus_ring(false)
                        .small()
                        .compact()
                        .outline()
                        .h(px(26.))
                        .label("放弃更改")
                        .tooltip(hint)
                        .disabled(blocked || selected.is_none())
                        .on_click(cx.listener(|app, _, w, cx| app.open_discard_dialog(w, cx))),
                )
                .child(
                    Button::new("commit-worktree")
                        .focus_ring(false)
                        .small()
                        .compact()
                        .primary()
                        .h(px(26.))
                        .label("提交")
                        .disabled(blocked)
                        .on_click(cx.listener(|app, _, w, cx| app.open_commit_dialog(None, w, cx))),
                ),
        )
    }
}

#[derive(Default)]
struct PathSummary {
    added: u64,
    removed: u64,
}

struct CommitStatus {
    root: PathBuf,
    revision: Revision,
    files: BTreeMap<PathBuf, PathSummary>,
    push_target: Option<sync::PushTarget>,
}

impl CommitStatus {
    fn initial_selection(&self, requested: Option<&HashSet<PathBuf>>) -> HashSet<PathBuf> {
        self.files
            .keys()
            .filter(|path| requested.is_none_or(|paths| paths.contains(&self.root.join(path))))
            .cloned()
            .collect()
    }

    fn load(cwd: &Path) -> Result<Self, String> {
        let git = browser::changes(cwd)
            .map_err(|e| format!("{e:#}"))?
            .ok_or("当前目录不在 Git 工作树中")?;
        if git.files.iter().any(|f| f.status == 'U') {
            return Err("请先解决工作树中的合并冲突。".into());
        }
        let mut files: BTreeMap<PathBuf, PathSummary> = BTreeMap::new();
        for change in &git.files {
            let item = files.entry(change.path.clone()).or_default();
            if let Some((a, d)) = git.line_counts.get(&(change.source, change.path.clone())) {
                item.added = item.added.saturating_add(*a);
                item.removed = item.removed.saturating_add(*d);
            }
        }
        let push_target = sync::tracking(&git.root)
            .ok()
            .flatten()
            .filter(|t| t.pushable && Some(t.branch.as_str()) == git.revision.branch())
            .and_then(|t| t.push_target)
            .filter(|target| !target.publish);
        Ok(Self {
            root: git.root,
            revision: git.revision,
            files,
            push_target,
        })
    }
}

fn write_commit(
    root: &Path,
    revision: &Revision,
    paths: &[PathBuf],
    message: &str,
    push: Option<&sync::PushTarget>,
    committed: bool,
) -> Result<(), (bool, String)> {
    if !committed {
        actions::commit_changes(root, paths, message, revision)
            .map_err(|e| (false, format!("{e:#}")))?;
    }
    if let Some(target) = push {
        let branch = revision
            .branch()
            .ok_or_else(|| (true, "本地提交已完成，当前为分离 HEAD。".into()))?;
        sync::push_to(root, branch, target)
            .map_err(|e| (true, format!("本地提交已完成，推送失败。\n{e:#}")))?;
    }
    Ok(())
}

struct CommitForm {
    target: Target,
    message: Entity<TextareaState>,
    status: Option<CommitStatus>,
    selected: HashSet<PathBuf>,
    initial_paths: Option<HashSet<PathBuf>>,
    loading: bool,
    operation: Option<&'static str>,
    committed: bool,
    error: Option<String>,
}

impl CommitForm {
    fn new(
        target: Target,
        initial_paths: Option<HashSet<PathBuf>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder("简述这次更改…")
                .auto_grow(4, 8)
        });
        cx.subscribe(&message, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let mut form = Self {
            target,
            message,
            status: None,
            selected: HashSet::new(),
            initial_paths,
            operation: None,
            loading: false,
            committed: false,
            error: None,
        };
        form.reload(cx);
        form
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.operation.is_some() || self.committed {
            return;
        }
        self.loading = true;
        self.error = None;
        let cwd = self.target.cwd.clone();
        let job = cx.background_spawn(async move { CommitStatus::load(&cwd) });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |form, cx| {
                form.loading = false;
                match result {
                    Ok(status) => {
                        if form.status.is_some() {
                            form.selected.retain(|p| status.files.contains_key(p));
                        } else {
                            let requested = form.initial_paths.take();
                            form.selected = status.initial_selection(requested.as_ref());
                        }
                        form.status = Some(status);
                    }
                    Err(error) => form.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn enabled(&self, cx: &gpui_kit::App) -> bool {
        !self.loading
            && self.operation.is_none()
            && !self.committed
            && self.status.is_some()
            && !self.selected.is_empty()
            && !self.message.read(cx).value().trim().is_empty()
    }

    fn submit(&mut self, push: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !(self.enabled(cx) || self.committed && push && self.operation.is_none()) {
            return;
        }
        if !self.target.current(cx) {
            self.error = Some("当前会话或工作目录已改变，请从目标工作树重新打开。".into());
            cx.notify();
            return;
        }
        let Some(status) = &self.status else { return };
        let push_target = if push {
            let Some(target) = status.push_target.clone() else {
                return;
            };
            Some(target)
        } else {
            None
        };
        let root = status.root.clone();
        let revision = status.revision.clone();
        let paths = status
            .files
            .keys()
            .filter(|path| self.selected.contains(*path))
            .cloned()
            .collect::<Vec<_>>();
        let message = self.message.read(cx).value().trim().to_owned();
        let committed = self.committed;
        self.operation = Some(match (self.committed, push) {
            (true, _) => "正在推送…",
            (false, true) => "正在提交并推送…",
            (false, false) => "正在提交…",
        });
        self.error = None;
        cx.notify();
        w.refresh();
        let work = cx.background_spawn(async move {
            write_commit(
                &root,
                &revision,
                &paths,
                &message,
                push_target.as_ref(),
                committed,
            )
        });
        let host = self.target.host.clone();
        cx.spawn_in(w, async move |weak, cx| {
            let result = work.await;
            let _ = host.update_in(cx, |pane, w, cx| pane.worktrees_changed(w, cx));
            let _ = weak.update_in(cx, |form, w, cx| {
                form.operation = None;
                match result {
                    Ok(()) => {
                        w.close_dialog(cx);
                        w.push_notification(
                            Notification::success(if push {
                                "已提交并推送"
                            } else {
                                "已提交所选文件"
                            }),
                            cx,
                        );
                    }
                    Err((committed, error)) => {
                        form.committed = committed;
                        form.error = Some(error);
                    }
                }
                w.refresh();
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for CommitForm {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locked = self.operation.is_some() || self.committed;
        let mut form = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .min_w_0()
            .capture_action(cx.listener(
                |form, event: &gpui_kit::component::input::Enter, w, cx| {
                    if event.secondary
                        && !event.shift
                        && !form
                            .message
                            .update(cx, |input, cx| input.marked_text_range(w, cx).is_some())
                    {
                        cx.stop_propagation();
                        form.submit(false, w, cx);
                    } else {
                        cx.propagate();
                    }
                },
            ))
            .child(field_label("提交说明", cx))
            .child(
                Textarea::new(&self.message)
                    .disabled(locked)
                    .aria_label("提交说明")
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .min_h(px(92.))
                    .max_h(px(144.)),
            );
        if self.loading {
            form = form.child(status("正在读取变更…", cx));
        }
        if let Some(status_data) = &self.status {
            form = form.child(field_label(
                format!(
                    "已选择 {} / {} 个文件",
                    self.selected.len(),
                    status_data.files.len()
                ),
                cx,
            ));
            let mut files = div()
                .id("commit-paths")
                .max_h((w.viewport_size().height * 0.26).clamp(px(48.), px(200.)))
                .overflow_y_scroll();
            if status_data.files.is_empty() {
                files = files.child(status("工作树干净", cx));
            }
            for (index, (path, summary)) in status_data.files.iter().enumerate() {
                let path = path.clone();
                let name = path.to_string_lossy().into_owned();
                files = files.child(
                    Checkbox::new(("commit-path", index))
                        .focus_ring(false)
                        .checked(self.selected.contains(&path))
                        .disabled(locked || self.loading)
                        .h(px(30.))
                        .min_w_0()
                        .w_full()
                        .items_center()
                        .aria_label(name.clone())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(12.))
                                .child(name),
                        )
                        .when(summary.added != 0 || summary.removed != 0, |r| {
                            r.child(line_counts(summary.added, summary.removed, cx))
                        })
                        .on_click(cx.listener(move |form, checked: &bool, _, cx| {
                            if *checked {
                                form.selected.insert(path.clone());
                            } else {
                                form.selected.remove(&path);
                            }
                            cx.notify();
                        })),
                );
            }
            form = form.child(files);
        }
        if let Some(operation) = self.operation {
            form = form.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(Spinner::new().xsmall())
                    .child(operation),
            );
        }
        if let Some(error) = &self.error {
            form = form.child(error_block(error, cx));
        }
        let mut footer = div()
            .pt(px(8.))
            .flex()
            .justify_end()
            .items_center()
            .gap(px(8.))
            .child(cancel_button(
                self.operation.is_some(),
                if self.committed { "关闭" } else { "取消" },
            ))
            .when(self.error.is_some() && !self.committed, |r| {
                r.child(
                    Button::new("git-reload")
                        .focus_ring(false)
                        .small()
                        .compact()
                        .ghost()
                        .label("刷新变更")
                        .disabled(self.operation.is_some() || self.loading)
                        .on_click(cx.listener(|form, _, _, cx| form.reload(cx))),
                )
            });
        if !self.committed {
            footer = footer.child(
                Button::new("git-confirm-commit")
                    .focus_ring(false)
                    .small()
                    .compact()
                    .outline()
                    .disabled(!self.enabled(cx))
                    .label("提交")
                    .on_click(cx.listener(|form, _, w, cx| form.submit(false, w, cx))),
            );
        }
        if let Some(target) = self.status.as_ref().and_then(|s| s.push_target.as_ref()) {
            footer = footer.child(
                Button::new("git-confirm-push")
                    .focus_ring(false)
                    .tooltip(format!("推送到 {}/{}", target.remote, target.branch))
                    .small()
                    .compact()
                    .primary()
                    .disabled(self.operation.is_some() || (!self.committed && !self.enabled(cx)))
                    .label(if self.committed {
                        "重试推送"
                    } else {
                        "提交并推送"
                    })
                    .on_click(cx.listener(|form, _, w, cx| form.submit(true, w, cx))),
            );
        }
        form.child(footer)
    }
}

struct DiscardForm {
    target: Target,
    root: PathBuf,
    revision: Revision,
    path: PathBuf,
    choices: Vec<Change>,
    busy: bool,
    error: Option<String>,
}

impl DiscardForm {
    fn submit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if !self.target.current(cx) {
            self.error = Some("当前会话或工作目录已改变，请从目标工作树重新打开。".into());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        w.refresh();
        let root = self.root.clone();
        let revision = self.revision.clone();
        let path = self.path.clone();
        let job = cx.background_spawn(async move {
            actions::discard_changes(&root, &[path], &revision).map_err(|e| format!("{e:#}"))
        });
        let host = self.target.host.clone();
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = host.update_in(cx, |pane, w, cx| pane.worktrees_changed(w, cx));
            let _ = weak.update_in(cx, |form, w, cx| {
                form.busy = false;
                match result {
                    Ok(()) => {
                        w.close_dialog(cx);
                        w.push_notification(Notification::success("已放弃所选文件的更改"), cx);
                    }
                    Err(error) => form.error = Some(error),
                }
                w.refresh();
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for DiscardForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = if self
            .choices
            .iter()
            .any(|f| f.source == Source::Untracked || f.status == 'A')
        {
            "这个文件尚未提交。继续后会从工作树和暂存区移除。".to_owned()
        } else if let Some(old) = self.choices.iter().find_map(|f| f.old_path.as_deref()) {
            format!(
                "将恢复原路径「{}」，并放弃该文件的暂存和未暂存更改。",
                old.display()
            )
        } else {
            "将恢复为 HEAD 版本，并放弃该文件的暂存和未暂存更改。".to_owned()
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.))
                    .child(self.path.to_string_lossy().into_owned()),
            )
            .child(div().text_size(px(13.)).child(hint));
        if let Some(error) = &self.error {
            body = body.child(error_block(error, cx));
        }
        body.child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .pt(px(8.))
                .child(cancel_button(self.busy, "取消"))
                .child(
                    Button::new("confirm-discard")
                        .focus_ring(false)
                        .small()
                        .compact()
                        .danger()
                        .disabled(self.busy)
                        .label(if self.busy {
                            "正在放弃…"
                        } else {
                            "放弃更改"
                        })
                        .on_click(cx.listener(|form, _, w, cx| form.submit(w, cx))),
                ),
        )
    }
}

fn cancel_button(disabled: bool, label: &'static str) -> Button {
    Button::new("cancel-git-operation")
        .focus_ring(false)
        .small()
        .compact()
        .outline()
        .label(label)
        .disabled(disabled)
        .on_click(|_, w, cx| w.close_dialog(cx))
}
fn field_label(label: impl Into<SharedString>, cx: &Context<CommitForm>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
}
fn error_block(error: &str, cx: &gpui_kit::App) -> Stateful<Div> {
    div()
        .id("git-operation-error")
        .max_h(px(112.))
        .overflow_y_scroll()
        .rounded(px(8.))
        .px(px(8.))
        .py(px(6.))
        .bg(palette::tint(cx.theme().danger, 0.08))
        .text_color(cx.theme().danger)
        .text_size(px(12.))
        .child(error.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{CommitStatus, write_commit};
    use std::{
        fs,
        path::{Path, PathBuf},
        process::Command,
    };

    struct TestDir(PathBuf);
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn git(cwd: &Path, args: &[&str]) -> String {
        let result = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    }

    #[test]
    fn retry_after_push_failure_only_pushes_the_already_committed_selection() {
        let tmp = TestDir(
            std::env::temp_dir().join(format!("fastvibe-commit-form-{}", uuid::Uuid::new_v4())),
        );
        let worktree = tmp.0.join("working");
        let remote = tmp.0.join("upstream.git");
        fs::create_dir_all(&worktree).unwrap();
        let hooks = tmp.0.join("empty-hooks");
        fs::create_dir(&hooks).unwrap();
        git(&worktree, &["init", "-b", "main"]);
        git(&worktree, &["config", "user.name", "Fixture"]);
        git(
            &worktree,
            &["config", "user.email", "fixture@example.invalid"],
        );
        git(&worktree, &["config", "commit.gpgsign", "false"]);
        git(
            &worktree,
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );
        fs::write(worktree.join("tracked.txt"), "first").unwrap();
        git(&worktree, &["add", "tracked.txt"]);
        git(&worktree, &["commit", "-m", "initial"]);
        git(
            &worktree,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&worktree, &["config", "branch.main.remote", "origin"]);
        git(
            &worktree,
            &["config", "branch.main.merge", "refs/heads/main"],
        );

        fs::write(worktree.join("tracked.txt"), "staged").unwrap();
        git(&worktree, &["add", "tracked.txt"]);
        fs::write(worktree.join("tracked.txt"), "include working copy").unwrap();
        fs::write(worktree.join("keep.txt"), "leave staged").unwrap();
        git(&worktree, &["add", "keep.txt"]);
        let snapshot = CommitStatus::load(&worktree).unwrap();
        assert_eq!(
            snapshot.files.len(),
            2,
            "one checkbox per path across index and working tree"
        );
        let requested = [
            snapshot.root.join("tracked.txt"),
            snapshot.root.join("old-file-no-longer-changed"),
            tmp.0.join("another-worktree/keep.txt"),
        ]
        .into_iter()
        .collect();
        let selected = snapshot.initial_selection(Some(&requested));
        assert_eq!(snapshot.initial_selection(None).len(), 2);
        assert_eq!(
            selected,
            [PathBuf::from("tracked.txt")].into_iter().collect()
        );
        let paths: Vec<_> = selected.into_iter().collect();
        let target = snapshot.push_target.as_ref().expect("configured upstream");
        // The bare remote has not been created yet. Only the push should fail.
        let error = write_commit(
            &snapshot.root,
            &snapshot.revision,
            &paths,
            "chosen",
            Some(target),
            false,
        )
        .unwrap_err();
        assert!(error.0 && error.1.contains("推送失败"));
        let oid = git(&worktree, &["rev-parse", "HEAD"]);
        assert_eq!(
            git(&worktree, &["show", "HEAD:tracked.txt"]),
            "include working copy"
        );
        assert_eq!(
            git(&worktree, &["diff", "--cached", "--name-only"]),
            "keep.txt"
        );

        fs::create_dir(&remote).unwrap();
        git(&remote, &["init", "--bare", "-b", "main"]);
        write_commit(
            &snapshot.root,
            &snapshot.revision,
            &paths,
            "chosen",
            Some(target),
            true,
        )
        .unwrap();
        assert_eq!(git(&remote, &["rev-parse", "main"]), oid);
        assert_eq!(git(&worktree, &["rev-list", "--count", "HEAD"]), "2");
        assert_eq!(
            git(&worktree, &["diff", "--cached", "--name-only"]),
            "keep.txt"
        );
    }
}
