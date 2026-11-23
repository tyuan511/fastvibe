use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEdit {
    Pin(bool),
    Unread(bool),
    Archive(bool),
    Delete { include_archived: bool },
}

impl Repository {
    /// Apply a row-menu operation to its original targets in one transaction.
    /// The returned IDs are the rows actually changed, for the archive undo toast.
    pub fn edit_sessions(&self, ids: &[Uuid], edit: SessionEdit) -> Result<Vec<Uuid>> {
        let tx = self.immediate()?;
        let archived_ms = (edit == SessionEdit::Archive(true)).then(now_ms);
        let mut changed = Vec::new();
        for &id in ids {
            // Another pane may already have deleted a session offered by Undo.
            if edit == SessionEdit::Archive(false)
                && !self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?)",
                    [id.to_string()],
                    |row| row.get::<_, bool>(0),
                )?
            {
                continue;
            }
            let mut chat = self.session(id)?;
            match edit {
                SessionEdit::Pin(pinned) => {
                    ensure!(!chat.archived, "请先恢复会话");
                    if chat.pinned == pinned {
                        continue;
                    }
                    chat.pinned = pinned;
                    self.put_session(&chat)?;
                }
                SessionEdit::Unread(unread) => {
                    ensure!(!chat.archived, "请先恢复会话");
                    if chat.unread == unread {
                        continue;
                    }
                    self.set_unread(id, unread)?;
                }
                SessionEdit::Archive(archived) => {
                    if chat.archived == archived {
                        continue;
                    }
                    ensure!(
                        !chat.state.is_active() && !chat.checkout_pending(),
                        "会话正在运行或准备工作树"
                    );
                    chat.archived = archived;
                    chat.archived_ms = archived_ms;
                    if archived {
                        chat.pinned = false;
                        self.forget_open_chat(id)?;
                    }
                    self.put_session(&chat)?;
                }
                SessionEdit::Delete { include_archived } => {
                    ensure!(include_archived || !chat.archived, "会话已归档");
                    ensure!(
                        !chat.state.is_active() && !chat.checkout_pending(),
                        "会话正在运行或准备工作树"
                    );
                    self.db
                        .execute("DELETE FROM sessions WHERE id=?", [id.to_string()])?;
                    self.forget_open_chat(id)?;
                }
            }
            changed.push(id);
        }
        tx.commit()?;
        Ok(changed)
    }

    fn forget_open_chat(&self, id: Uuid) -> Result<()> {
        self.db.execute("UPDATE preferences SET value='' WHERE value=? AND (key='active_session' OR key GLOB 'pane.*.active_session')", [id.to_string()])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_time_survives_reopen_and_preserves_activity_order() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("state.db");
        let db = Repository::open(&path)?;
        let project = db.add_project(dir.path().to_path_buf())?;
        let recent = db.create_session(project)?;
        let legacy = db.create_session(project)?;
        let updated_ms = db.session(recent)?.updated_ms;
        let before = now_ms();
        db.edit_sessions(&[recent, legacy], SessionEdit::Archive(true))?;
        let stamp = db.session(recent)?.archived_ms.unwrap();
        assert!((before..=now_ms()).contains(&stamp));
        assert_eq!(db.session(legacy)?.archived_ms, Some(stamp));
        db.db.execute(
            "UPDATE sessions SET payload=json_remove(payload,'$.archived_ms') WHERE id=?",
            [legacy.to_string()],
        )?;
        drop(db);

        let db = Repository::open(&path)?;
        assert_eq!(db.session(recent)?.archived_ms, Some(stamp));
        let old = db.session(legacy)?;
        assert!(old.archived);
        assert_eq!(old.archived_ms, None);
        assert!(
            db.edit_sessions(&[recent, legacy], SessionEdit::Archive(true))?
                .is_empty()
        );
        assert_eq!(db.session(recent)?.archived_ms, Some(stamp));
        assert_eq!(db.session(legacy)?.archived_ms, None);
        db.edit_sessions(&[recent, legacy], SessionEdit::Archive(false))?;
        let restored = db.session(recent)?;
        assert!(!restored.archived);
        assert_eq!(restored.archived_ms, None);
        assert_eq!(restored.updated_ms, updated_ms);
        assert!(!db.session(legacy)?.archived);
        Ok(())
    }

    #[test]
    fn batch_rollback_preserves_open_panes_and_undo_only_restores_archived_rows() -> Result<()> {
        let db = Repository::memory()?;
        let project = db.add_project(std::env::current_dir()?)?;
        let a = db.create_session(project)?;
        let peer = db.for_pane(Uuid::new_v4())?;
        let b = peer.create_session(project)?;
        db.edit_sessions(&[a, b], SessionEdit::Pin(true))?;
        let run = db.prepare(b, "second chat")?.run_id;
        for edit in [
            SessionEdit::Archive(true),
            SessionEdit::Delete {
                include_archived: false,
            },
        ] {
            assert!(db.edit_sessions(&[a, b], edit).is_err());
            assert_eq!(db.snapshot()?.active_session, Some(a));
            assert_eq!(peer.snapshot()?.active_session, Some(b));
            assert!(db.session(a)?.pinned);
            assert!(!db.session(a)?.archived);
        }
        db.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Stopped,
                error: None,
            },
        )?;
        let archived = db.edit_sessions(&[b, a, a], SessionEdit::Archive(true))?;
        assert_eq!(archived, [b, a]);
        assert!(!db.session(b)?.pinned);
        assert_eq!(db.snapshot()?.active_session, None);
        assert_eq!(peer.snapshot()?.active_session, None);
        assert!(
            db.edit_sessions(&[b, a], SessionEdit::Archive(true))?
                .is_empty()
        );
        // A second pane can delete one of the original rows or restore it first.
        assert!(
            peer.edit_sessions(
                &[a],
                SessionEdit::Delete {
                    include_archived: false
                }
            )
            .is_err()
        );
        peer.delete(a, false)?;
        assert_eq!(
            db.edit_sessions(&archived, SessionEdit::Archive(false))?,
            [b]
        );
        assert!(
            db.edit_sessions(&archived, SessionEdit::Archive(false))?
                .is_empty()
        );
        assert_eq!(peer.snapshot()?.active_session, None);
        assert_eq!(db.messages(b)?[0].content, "second chat");
        Ok(())
    }
}
