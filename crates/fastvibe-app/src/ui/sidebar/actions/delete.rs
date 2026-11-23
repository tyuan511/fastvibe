use super::*;
use fastvibe_core::{
    Session,
    repository::WorktreeSetup,
    worktree::{browser::status_files, draft::Availability, repository_root},
};
use gpui_kit::component::FocusableExt;
use std::collections::BTreeMap;

impl App {
    pub(super) fn delete_sessions_from_menu(
        &mut self,
        ids: Vec<Uuid>,
        quick: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !quick {
            return self.confirm_delete_sessions(ids, false, window, cx);
        }
        if let Some(host) = self.panes.host() {
            window.defer(cx, move |window, cx| {
                let _ = host.update(cx, |app, cx| {
                    app.delete_sessions_from_menu(ids, true, window, cx)
                });
            });
            return;
        }
        let sessions = ids
            .iter()
            .map(|&id| self.controller.repo.session(id))
            .collect::<anyhow::Result<Vec<_>>>();
        let sessions = match sessions {
            Ok(sessions) if !sessions.is_empty() => sessions,
            Ok(_) => return,
            Err(error) => return self.report(error, window, cx),
        };
        self.sidebar_motion.warm_fonts(&ids, window, cx);
        let inspection = cx.background_spawn(async move {
            let folders = inspect_delete_folders(&sessions);
            (sessions, folders)
        });
        cx.spawn_in(window, async move |owner, cx| {
            let (reviewed, folders) = inspection.await;
            let _ = owner.update_in(cx, |app, window, cx| {
                if folders.iter().all(|folder| folder.files == Some(0))
                    && !window.has_active_dialog(cx)
                    && app.live_terminals(&ids, cx).is_empty()
                    && reviewed
                        .iter()
                        .all(|session| app.delete_target_is_still_idle(session))
                {
                    app.commit_session_deletion(ids, DeleteApproval::Shortcut, window, cx);
                } else {
                    app.confirm_delete_sessions(ids, false, window, cx);
                }
            });
        })
        .detach();
    }

    fn delete_target_is_still_idle(&self, reviewed: &Session) -> bool {
        let id = reviewed.id;
        self.controller.repo.session(id).is_ok_and(|current| {
            current.updated_ms == reviewed.updated_ms
                && current.state == reviewed.state
                && current.working_directory == reviewed.working_directory
                && current.checkout == reviewed.checkout
                && !current.archived
                && !current.state.is_active()
                && !current.checkout_pending()
                && !self.controller.preparing_checkout(id)
                && self.controller.session_closing(id).is_none()
                && !self.controller.has_running_side_chat(id)
        }) && matches!(
            self.controller.repo.worktree_setup(id),
            Ok(None | Some(WorktreeSetup::Ready | WorktreeSetup::Failed(_)))
        )
    }

    pub(in crate::ui) fn confirm_delete_sessions(
        &mut self,
        ids: Vec<Uuid>,
        include_archived: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = self.panes.host() {
            window.defer(cx, move |window, cx| {
                let _ = host.update(cx, |app, cx| {
                    app.confirm_delete_sessions(ids, include_archived, window, cx)
                });
            });
            return;
        }
        let sessions = ids
            .iter()
            .map(|&id| self.controller.repo.session(id))
            .collect::<anyhow::Result<Vec<_>>>();
        let sessions = match sessions {
            Ok(sessions) if !sessions.is_empty() => sessions,
            Ok(_) => return,
            Err(error) => return self.report(error, window, cx),
        };
        let title = if let [session] = sessions.as_slice() {
            format!("删除「{}」？", session.title)
        } else {
            format!("删除 {} 个会话？", sessions.len())
        };
        let terminals = self.live_terminals(&ids, cx);
        if !include_archived {
            self.sidebar_motion.warm_fonts(&ids, window, cx);
        }
        let owner = cx.weak_entity();
        let cancel_focus = cx.focus_handle();
        let form = cx.new(|_| DeleteDialog {
            owner,
            ids,
            include_archived,
            terminals,
            folders: Vec::new(),
            cancel_focus: cancel_focus.clone(),
        });
        let folders = cx.background_spawn(async move {
            inspect_delete_folders(&sessions)
                .into_iter()
                .filter(|folder| folder.files != Some(0) || folder.branch.is_some())
                .collect()
        });
        let form_view = form.clone();
        cx.spawn(async move |_, cx| {
            let folders = folders.await;
            let _ = form_view.update(cx, |form, cx| {
                form.folders = folders;
                cx.notify();
            });
        })
        .detach();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(420.))
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(form.clone())
        });
        window.defer(cx, move |window, cx| cancel_focus.focus(window, cx));
    }

    fn commit_session_deletion(
        &mut self,
        ids: Vec<Uuid>,
        approval: DeleteApproval<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let live = self.live_terminals(&ids, cx);
        let include_archived = match approval {
            DeleteApproval::Dialog {
                include_archived,
                terminals,
            } => {
                if !live.is_subset(terminals) {
                    return self.report("会话已打开新的终端，请重新选择删除", window, cx);
                }
                include_archived
            }
            DeleteApproval::Shortcut if live.is_empty() => false,
            DeleteApproval::Shortcut => {
                return self.confirm_delete_sessions(ids, false, window, cx);
            }
        };
        let deletion = match self.controller.begin_deletion(&ids, include_archived) {
            Ok(deletion) => deletion,
            Err(error) => return self.report(error, window, cx),
        };
        self.sidebar_selection.clear();
        if matches!(approval, DeleteApproval::Dialog { .. }) {
            window.close_dialog(cx);
        }
        cx.spawn_in(window, async move |owner, cx| {
            Self::run_worktree_removals(ids.clone(), RemovalReason::Deleting, &owner, cx).await;
            let _ = owner.update_in(cx, |app, window, cx| {
                let result = deletion.finish(&app.controller);
                match result {
                    Ok(()) => {
                        app.animate_sidebar_exit(&ids, true, window, cx);
                        app.close_chat_terminals(&ids, cx);
                        app.rows_changed(window, cx);
                        if include_archived {
                            window.push_notification(Notification::success("已永久删除会话"), cx);
                        }
                    }
                    Err(error) => app.report(error, window, cx),
                }
            });
        })
        .detach();
        cx.notify();
    }
}

enum DeleteApproval<'a> {
    Dialog {
        include_archived: bool,
        terminals: &'a HashSet<EntityId>,
    },
    Shortcut,
}

struct DeleteDialog {
    owner: WeakEntity<App>,
    ids: Vec<Uuid>,
    include_archived: bool,
    terminals: HashSet<EntityId>,
    folders: Vec<DeleteFolder>,
    cancel_focus: FocusHandle,
}

impl Render for DeleteDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when(!self.folders.is_empty(), |body| {
                body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .max_h(px(300.))
                        .overflow_y_scrollbar()
                        .children(self.folders.iter().map(|folder| folder.render(cx))),
                )
            })
            .when(!self.terminals.is_empty(), |body| {
                body.child(
                    div()
                        .text_size(crate::ui::tokens::TEXT_BODY)
                        .child(format!("删除会关闭 {} 个终端。", self.terminals.len())),
                )
            })
            .child(
                div()
                    .text_size(crate::ui::tokens::TEXT_BODY)
                    .text_color(cx.theme().muted_foreground)
                    .child(if self.ids.len() == 1 {
                        "此会话及其历史记录将永久删除。"
                    } else {
                        "这些会话及其历史记录将永久删除。"
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .pt(px(4.))
                    .when(!self.include_archived, |row| {
                        row.child(
                            div().mr_auto().child(
                                Button::new("archive-instead")
                                    .focus_ring(false)
                                    .ghost()
                                    .label("改为归档")
                                    .on_click(cx.listener(|dialog, _, window, cx| {
                                        window.close_dialog(cx);
                                        let _ = dialog.owner.update(cx, |app, cx| {
                                            app.sidebar_selection.clear();
                                            app.archive_sessions(dialog.ids.clone(), window, cx);
                                        });
                                    })),
                            ),
                        )
                    })
                    .child(cancel_button().track_focus(&self.cancel_focus))
                    .child(
                        Button::new("delete-confirm")
                            .focus_ring(false)
                            .danger()
                            .label("删除")
                            .on_click(cx.listener(|dialog, _, window, cx| {
                                let _ = dialog.owner.update(cx, |app, cx| {
                                    app.commit_session_deletion(
                                        dialog.ids.clone(),
                                        DeleteApproval::Dialog {
                                            include_archived: dialog.include_archived,
                                            terminals: &dialog.terminals,
                                        },
                                        window,
                                        cx,
                                    );
                                });
                            })),
                    ),
            )
    }
}

struct DeleteFolder {
    path: PathBuf,
    branch: Option<String>,
    files: Option<usize>,
}

fn inspect_delete_folders(sessions: &[Session]) -> Vec<DeleteFolder> {
    let mut paths = BTreeMap::new();
    for session in sessions {
        if let Some(tree) = &session.checkout {
            if !matches!(tree.availability(), Ok(Availability::BranchGone)) {
                paths.insert(tree.path.as_path(), Some(tree.branch.clone()));
            }
        } else {
            paths
                .entry(session.working_directory.as_path())
                .or_insert(None);
        }
    }
    paths
        .into_iter()
        .map(|(path, branch)| DeleteFolder {
            path: path.to_owned(),
            branch,
            files: changed_file_count(path),
        })
        .collect()
}

impl DeleteFolder {
    fn render(&self, cx: &gpui_kit::App) -> Div {
        let name = self
            .path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy();
        let place = self.branch.as_ref().map_or_else(
            || format!("目录 {name}"),
            |branch| format!("工作树 {name}（分支 {branch}）"),
        );
        let text = match self.files {
            None => format!("无法检查{place}中的未提交改动。"),
            Some(0) => format!("此会话在{place}中工作。删除会话后可保留工作树。"),
            Some(files) => format!("{place}有 {files} 个未提交的文件。"),
        };
        let theme = cx.theme();
        div()
            .flex()
            .items_start()
            .gap(px(10.))
            .rounded(px(10.))
            .bg(theme.secondary)
            .px(px(12.))
            .py(px(10.))
            .text_size(crate::ui::tokens::TEXT_BODY)
            .text_color(theme.muted_foreground)
            .child(
                app_icon("icons/hugeicons/git-branch.svg")
                    .size(crate::ui::tokens::ICON_MD)
                    .flex_shrink_0(),
            )
            .child(div().min_w_0().child(text))
    }
}

fn changed_file_count(path: &Path) -> Option<usize> {
    let Some(root) = repository_root(path).ok()? else {
        return Some(0);
    };
    let files = status_files(&root).ok()?;
    Some(
        files
            .into_iter()
            .map(|file| file.path)
            .collect::<HashSet<_>>()
            .len(),
    )
}

#[cfg(test)]
mod tests {
    use super::inspect_delete_folders;
    use fastvibe_core::{SessionStore, harness::HarnessId};
    use std::{fs, process::Command};
    use uuid::Uuid;

    #[test]
    fn common_delete_inspection_reports_clean_dirty_and_missing_directories() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        fs::create_dir(&repo).unwrap();
        let git = Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            git.status.success(),
            "{}",
            String::from_utf8_lossy(&git.stderr)
        );

        let mut store = SessionStore::default();
        let project = Uuid::new_v4();
        let a = store
            .create(project, HarnessId::Codex, repo.clone())
            .clone();
        let b = store
            .create(project, HarnessId::ClaudeCode, repo.clone())
            .clone();
        let shared = [a, b];
        let checked = inspect_delete_folders(&shared);
        assert_eq!(checked.len(), 1);
        assert_eq!(checked[0].files, Some(0));
        fs::write(repo.join("uncommitted.txt"), "uncommitted work").unwrap();
        assert_eq!(inspect_delete_folders(&shared)[0].files, Some(1));

        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let mut c = store.create(project, HarnessId::Codex, outside).clone();
        assert_eq!(
            inspect_delete_folders(std::slice::from_ref(&c))[0].files,
            Some(0)
        );
        c.working_directory = temp.path().join("missing");
        assert_eq!(inspect_delete_folders(&[c])[0].files, None);
    }
}
