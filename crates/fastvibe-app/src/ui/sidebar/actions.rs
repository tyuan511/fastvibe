use gpui_kit::component::FocusableExt;
mod delete;

use super::*;
use fastvibe_app::controller::ArchivePlan;
use fastvibe_core::repository::SessionEdit;
use menu_keys::{MenuKeys, Shortcut};
use std::rc::Rc;

pub(in crate::ui) fn delete_session_item(
    keys: &mut MenuKeys,
    owner: WeakEntity<App>,
    id: Uuid,
    enabled: bool,
) -> PopupMenuItem {
    keys.item(
        "删除…",
        app_icon("icons/hugeicons/delete.svg"),
        Shortcut::Delete,
        enabled,
        move |modifiers, window, cx| {
            let _ = owner.update(cx, |app, cx| {
                app.delete_sessions_from_menu(
                    vec![id],
                    modifiers.platform || modifiers.control,
                    window,
                    cx,
                )
            });
        },
    )
}

#[derive(Clone, Copy)]
struct RowState {
    running: bool,
    unread: bool,
    shown: bool,
    pinned: bool,
    can_delete: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowAction {
    Stop,
    Read(bool),
    Pin(bool),
    Archive,
    Delete,
}

fn groups(rows: &[RowState]) -> Vec<Vec<RowAction>> {
    use RowAction::*;
    if rows.is_empty() {
        return vec![];
    }
    let mut groups = Vec::new();
    if rows.iter().all(|s| s.running) {
        groups.push(vec![Stop]);
    }
    let mut flags = Vec::new();
    if rows.iter().all(|s| s.unread) {
        flags.push(Read(true));
    }
    if rows.iter().all(|s| !s.unread && !s.shown) {
        flags.push(Read(false));
    }
    if rows.iter().all(|s| s.pinned) {
        flags.push(Pin(false));
    }
    if rows.iter().all(|s| !s.pinned) {
        flags.push(Pin(true));
    }
    if !flags.is_empty() {
        groups.push(flags);
    }
    let mut last = vec![Archive];
    if rows.iter().all(|s| !s.running && s.can_delete) {
        last.push(Delete);
    }
    groups.push(last);
    groups
}

pub(super) fn group_menu(
    mut menu: PopupMenu,
    owner: &Entity<App>,
    ids: Vec<Uuid>,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    use RowAction::*;
    let app = owner.read(cx);
    let target: HashSet<_> = ids.iter().copied().collect();
    let states: Vec<_> = app
        .controller
        .snapshot
        .sessions
        .iter()
        .filter(|s| target.contains(&s.id) && !s.archived)
        .map(|s| RowState {
            running: s.state.is_active(),
            unread: s.unread,
            shown: app.controller.is_session_shown(s.id),
            pinned: s.pinned,
            can_delete: !app.controller.preparing_checkout(s.id)
                && !s.checkout_pending()
                && !app.controller.has_running_side_chat(s.id)
                && app.controller.session_closing(s.id).is_none(),
        })
        .collect();
    let count = ids.len();
    let ids: Rc<[Uuid]> = ids.into();
    menu = menu.label(format!("{count} 个会话"));
    if states.len() != count {
        return menu;
    }
    let groups = groups(&states);
    let owner = owner.downgrade();
    let mut keys = MenuKeys::default();
    for (i, group) in groups.into_iter().enumerate() {
        if i > 0 {
            menu = menu.separator();
        }
        for action in group {
            let (label, icon) = match action {
                Stop => (
                    format!("停止 {count} 个"),
                    "icons/hugeicons/stop-circle.svg",
                ),
                Read(read) => (
                    if read { "标为已读" } else { "标为未读" }.into(),
                    "icons/hugeicons/view.svg",
                ),
                Pin(true) => ("置顶".into(), "icons/hugeicons/pin.svg"),
                Pin(false) => ("取消置顶".into(), "icons/hugeicons/pin-off.svg"),
                Archive => (format!("归档 {count} 个"), "icons/hugeicons/archive.svg"),
                Delete => (format!("删除 {count} 个…"), "icons/hugeicons/delete.svg"),
            };
            let owner = owner.clone();
            let ids = ids.clone();
            let apply = move |modifiers, window: &mut Window, cx: &mut gpui_kit::App| {
                let _ = owner.update(cx, |app, cx| {
                    app.perform_row_action(action, &ids, modifiers, window, cx);
                });
            };
            let icon = app_icon(icon);
            let item = match action {
                Stop => keys.item(label, icon, Shortcut::Stop, true, apply),
                Archive => keys.item(label, icon, Shortcut::Letter("a"), true, apply),
                Delete => PopupMenuItem::element(move |_, cx| {
                    div().text_color(cx.theme().danger).child(label.clone())
                })
                .icon(icon.size(px(15.)))
                .on_click(move |event, window, cx| apply(event.modifiers(), window, cx)),
                _ => PopupMenuItem::new(label)
                    .icon(icon.size(px(15.)))
                    .on_click(move |event, window, cx| apply(event.modifiers(), window, cx)),
            };
            menu = menu.item(item);
        }
    }
    keys.install(&menu, cx);
    menu
}

impl App {
    fn perform_row_action(
        &mut self,
        action: RowAction,
        ids: &[Uuid],
        modifiers: Modifiers,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action != RowAction::Delete {
            self.sidebar_selection.clear();
            cx.notify();
        }
        let result = match action {
            RowAction::Archive => return self.archive_sessions(ids.to_vec(), w, cx),
            RowAction::Delete => {
                return self.delete_sessions_from_menu(
                    ids.to_vec(),
                    modifiers.platform || modifiers.control,
                    w,
                    cx,
                );
            }
            RowAction::Stop => self.controller.stop_sessions(ids),
            RowAction::Read(read) => self.controller.mark_sessions_unread(ids, !read),
            RowAction::Pin(pin) => self
                .controller
                .repo
                .edit_sessions(ids, SessionEdit::Pin(pin))
                .map(drop),
        };
        match result {
            Ok(()) => self.rows_changed(w, cx),
            Err(error) => self.report(error, w, cx),
        }
    }

    pub(in crate::ui) fn rows_changed(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reload_pane(w, cx);
        self.catalog_changed(w, cx);
        cx.notify();
    }

    pub(in crate::ui) fn archive_sessions(
        &mut self,
        ids: Vec<Uuid>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // All terminal events are delivered to the workspace, including turns
        // started from a split pane that has since closed.
        if let Some(host) = self.panes.host() {
            w.defer(cx, move |w, cx| {
                let _ = host.update(cx, |app, cx| app.archive_sessions(ids, w, cx));
            });
            return;
        }
        let plan = match self.controller.archive_plan(&ids) {
            Ok(plan) => Rc::new(plan),
            Err(e) => return self.report(e, w, cx),
        };
        let terminals = Rc::new(self.live_terminals(&ids, cx));
        if plan.running_count() == 0 && terminals.is_empty() {
            return self.begin_archive(&plan, &terminals, w, cx);
        }
        let owner = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, _| {
            let owner = owner.clone();
            let plan = plan.clone();
            let terminals = terminals.clone();
            let mut work = vec![];
            if plan.running_count() > 0 {
                work.push(format!("{} 个回复", plan.running_count()));
            }
            if !terminals.is_empty() {
                work.push(format!("{} 个终端", terminals.len()));
            }
            dialog
                .title(format!("归档 {} 个会话？", plan.sessions().len()))
                .child(div().text_size(crate::ui::tokens::TEXT_BODY).child(format!(
                    "归档会停止{}。撤销后可以找回会话记录。",
                    work.join("和")
                )))
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(cancel_button())
                        .child(
                            Button::new("archive-confirm")
                                .focus_ring(false)
                                .danger()
                                .label("停止并归档")
                                .on_click(move |_, w, cx| {
                                    w.close_dialog(cx);
                                    let _ = owner.update(cx, |app, cx| {
                                        app.begin_archive(&plan, &terminals, w, cx)
                                    });
                                }),
                        ),
                )
        });
    }

    fn begin_archive(
        &mut self,
        plan: &ArchivePlan,
        terminals: &HashSet<EntityId>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .live_terminals(plan.sessions(), cx)
            .is_subset(terminals)
        {
            return self.report("会话已打开新的终端，请重新选择归档", w, cx);
        }
        match self.controller.begin_archive(plan) {
            Ok(mut batch) => {
                self.animate_sidebar_exit(&batch.archived, false, w, cx);
                self.close_chat_terminals(plan.sessions(), cx);
                if batch.is_finished() {
                    self.offer_archive_undo(std::mem::take(&mut batch.archived), w, cx);
                } else {
                    self.pending_archives.push(batch);
                }
                self.rows_changed(w, cx);
            }
            Err(e) => self.report(e, w, cx),
        }
    }

    pub(in crate::ui) fn settle_archive(
        &mut self,
        run: Uuid,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_archives.is_empty() {
            return;
        }
        for mut batch in std::mem::take(&mut self.pending_archives) {
            let before = batch.archived.len();
            if let Err(error) = batch.settled(&self.controller, run) {
                self.report(error, w, cx);
            }
            self.animate_sidebar_exit(&batch.archived[before..], false, w, cx);
            if batch.is_finished() {
                self.offer_archive_undo(std::mem::take(&mut batch.archived), w, cx);
            } else {
                self.pending_archives.push(batch);
            }
        }
        self.rows_changed(w, cx);
    }

    fn offer_archive_undo(&self, ids: Vec<Uuid>, w: &mut Window, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        self.review_worktree_removals(ids.clone(), RemovalReason::Archived, w, cx);
        struct ArchiveNotice;
        let key = SharedString::from(Uuid::new_v4().to_string());
        let close_key = key.clone();
        let ids: Rc<[Uuid]> = ids.into();
        let owner = cx.weak_entity();
        w.push_notification(
            Notification::success(format!("已归档 {} 个会话", ids.len()))
                .id1::<ArchiveNotice>(key.clone())
                .action(move |_, _, _| {
                    let ids = ids.clone();
                    let owner = owner.clone();
                    let key = close_key.clone();
                    Button::new("undo-archive")
                        .focus_ring(false)
                        .ghost()
                        .small()
                        .label("撤销")
                        .on_click(move |_, w, cx| {
                            w.remove_notification1::<ArchiveNotice>(key.clone(), cx);
                            let _ = owner.update(cx, |app, cx| {
                                match app
                                    .controller
                                    .repo
                                    .edit_sessions(&ids, SessionEdit::Archive(false))
                                {
                                    Ok(restored) => {
                                        app.sidebar_motion.restore(&restored, cx.reduce_motion());
                                        app.rows_changed(w, cx);
                                    }
                                    Err(e) => app.report(e, w, cx),
                                }
                            });
                        })
                }),
            cx,
        );
        cx.spawn_in(w, async move |weak, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = weak.update_in(cx, |_, w, cx| {
                w.remove_notification1::<ArchiveNotice>(key, cx)
            });
        })
        .detach();
    }
}

fn cancel_button() -> Button {
    Button::new("cancel")
        .focus_ring(false)
        .label("取消")
        .on_click(|_, w, cx| w.close_dialog(cx))
}

#[cfg(test)]
mod tests {
    use super::{RowAction::*, RowState, groups};

    #[test]
    fn batches_offer_only_actions_shared_by_every_selected_chat() {
        let idle = RowState {
            running: false,
            unread: false,
            shown: false,
            pinned: false,
            can_delete: true,
        };
        assert!(groups(&[]).is_empty());
        assert_eq!(
            groups(&[idle, idle]),
            vec![vec![Read(false), Pin(true)], vec![Archive, Delete]]
        );
        let other = RowState {
            running: true,
            pinned: true,
            unread: true,
            ..idle
        };
        assert_eq!(groups(&[idle, other]), vec![vec![Archive]]);
        assert_eq!(
            groups(&[other, other]),
            vec![vec![Stop], vec![Read(true), Pin(false)], vec![Archive]]
        );
        let visible = RowState {
            shown: true,
            ..idle
        };
        assert_eq!(
            groups(&[idle, visible]),
            vec![vec![Pin(true)], vec![Archive, Delete]]
        );
    }
}
