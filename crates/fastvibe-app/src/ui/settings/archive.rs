use super::*;
use crate::ui::workspace::empty;
use fastvibe_core::{Project, Session, repository::SessionEdit};
use gpui_kit::component::FocusableExt;

impl App {
    pub(in crate::ui) fn open_archived_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_settings(SettingsSection::Archived, window, cx);
    }

    pub(super) fn archived_chats(&self) -> Vec<&Session> {
        let mut archived: Vec<_> = self
            .controller
            .snapshot
            .sessions
            .iter()
            .filter(|chat| chat.archived)
            .collect();
        archived.sort_by_key(|chat| std::cmp::Reverse((chat.archived_ms, chat.updated_ms)));
        archived
    }

    pub(super) fn archived_settings(&self, cx: &Context<Self>) -> Div {
        let snapshot = &self.controller.snapshot;
        let projects: HashMap<_, _> = snapshot.projects.iter().map(|p| (p.id, p)).collect();
        let archived = self.archived_chats();
        let mut page = div()
            .child(settings_title(SettingsSection::Archived.label()))
            .child(crate::ui::workspace::subtitle(
                "从侧边栏移走但仍保留。恢复后回到原来的位置。",
                cx,
            ));
        let list = if archived.is_empty() {
            settings_card(cx).child(empty(
                "没有已归档的会话",
                "可以在侧边栏中从会话的菜单里归档。",
                cx,
            ))
        } else {
            let mut list = settings_card(cx);
            for (index, chat) in archived.iter().enumerate() {
                let id = chat.id;
                let project = archive_project_name(projects.get(&chat.project_id).copied());
                let description = match chat.archived_ms {
                    Some(stamp) => format!("{project} · {}归档", relative_time(stamp)),
                    None => project.to_owned(),
                };
                let row = archive_row(index, cx)
                    .child(archive_mark(palette::harness_mark(
                        chat.harness,
                        px(24.),
                        cx,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(chat.title.clone()),
                            )
                            .child(subtle(description, cx).truncate()),
                    )
                    .child(self.restore_button(id, false, cx))
                    .child(
                        Button::new(SharedString::from(format!("delete-archived-{id}")))
                            .focus_ring(false)
                            .ghost()
                            .small()
                            .compact()
                            .w(px(28.))
                            .h(px(28.))
                            .disabled(self.controller.session_closing(id).is_some())
                            .text_color(cx.theme().danger)
                            .child(
                                app_icon("icons/hugeicons/delete.svg")
                                    .size(crate::ui::tokens::ICON_MD),
                            )
                            .accessibility_label("永久删除会话")
                            .tooltip("删除…")
                            .on_click(cx.listener(move |app, _, w, cx| {
                                app.confirm_delete_sessions(vec![id], true, w, cx);
                            })),
                    );
                list = list
                    .child(self.setting_anchor(Target::ArchivedChat(id), row, cx))
                    .children(self.archive_error(id, cx));
            }
            div()
                .child(settings_group_title("已归档", archived.len(), cx))
                .child(list)
        };
        page = page.child(div().mt(px(28.)).child(list));

        let archived_projects: Vec<_> = snapshot.projects.iter().filter(|p| p.archived).collect();
        if !archived_projects.is_empty() {
            let mut list = settings_card(cx);
            for (index, project) in archived_projects.iter().enumerate() {
                let id = project.id;
                list = list
                    .child(
                        self.setting_anchor(
                            Target::ArchivedProject(id),
                            archive_row(index, cx)
                                .child(archive_mark(
                                    app_icon("icons/hugeicons/folder.svg").size(px(20.)),
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(project.name.clone()),
                                )
                                .child(self.restore_button(id, true, cx)),
                            cx,
                        ),
                    )
                    .children(self.archive_error(id, cx));
            }
            page = page.child(
                div()
                    .mt(px(28.))
                    .child(settings_group_title(
                        "已归档项目",
                        archived_projects.len(),
                        cx,
                    ))
                    .child(list),
            );
        }
        page
    }

    fn restore_button(&self, id: Uuid, project: bool, cx: &Context<Self>) -> Button {
        Button::new(SharedString::from(format!("restore-archived-{id}")))
            .focus_ring(false)
            .small()
            .ghost()
            .h(px(28.))
            .disabled(!project && self.controller.session_closing(id).is_some())
            .label("恢复")
            .on_click(cx.listener(move |app, _, w, cx| app.restore_archived(id, project, w, cx)))
    }

    fn archive_error(&self, id: Uuid, cx: &Context<Self>) -> Option<Div> {
        self.workspace
            .archive_error
            .as_ref()
            .filter(|(row, _)| *row == id)
            .map(|(_, message)| {
                subtle(message.clone(), cx)
                    .px(px(14.))
                    .pb_2()
                    .text_color(cx.theme().danger)
            })
    }

    fn restore_archived(
        &mut self,
        id: Uuid,
        project: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !project && let Some(message) = self.controller.session_closing(id) {
            self.workspace.archive_error = Some((id, message.to_owned()));
            cx.notify();
            return;
        }
        let repo = &self.controller.repo;
        let restored = if project {
            repo.archive(id, true, false).map(|()| true)
        } else {
            repo.edit_sessions(&[id], SessionEdit::Archive(false))
                .map(|ids| !ids.is_empty())
        };
        match restored {
            Ok(changed) => {
                self.workspace.archive_error = None;
                if changed {
                    let message = self.archive_restore_message(id, project);
                    window.push_notification(Notification::success(message), cx);
                }
                self.rows_changed(window, cx);
            }
            Err(error) => {
                self.workspace.archive_error = Some((id, error.to_string()));
                cx.notify();
            }
        }
    }

    fn archive_restore_message(&self, id: Uuid, restoring_project: bool) -> String {
        let snapshot = &self.controller.snapshot;
        let project_id = if restoring_project {
            Some(id)
        } else {
            snapshot
                .sessions
                .iter()
                .find(|chat| chat.id == id)
                .map(|chat| chat.project_id)
        };
        let project = snapshot
            .projects
            .iter()
            .find(|project| Some(project.id) == project_id);
        let name = archive_project_name(project);
        if restoring_project {
            format!("已恢复项目 {name}")
        } else if project.is_some_and(|p| p.archived) {
            "已恢复会话，恢复项目后可在侧栏查看".into()
        } else {
            format!("已恢复到 {name}")
        }
    }
}

pub(super) fn archive_project_name(project: Option<&Project>) -> &str {
    project
        .filter(|project| !project.scratch)
        .map_or("无项目", |project| project.name.as_str())
}

fn archive_row(index: usize, cx: &Context<App>) -> Div {
    div()
        .min_h(px(60.))
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(14.))
        .py_2()
        .when(index > 0, |row| {
            row.border_t_1().border_color(cx.theme().border)
        })
}

fn archive_mark(mark: impl IntoElement) -> Div {
    div()
        .size(px(32.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
}
