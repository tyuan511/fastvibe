//! Queue entries own their prompt and attachment links until a send is committed.
use super::*;
use crate::{
    attachment::{ImportedAttachment, MAX_DRAFT_ATTACHMENTS},
    harness::model::{Change, MessageView, NormalizedEvent},
};
use rusqlite::TransactionBehavior;

impl Repository {
    pub fn queue_draft(&self, session: Uuid, prompt: &str) -> Result<Uuid> {
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let mut s = self.session(session)?;
        ensure!(!s.archived && s.state.is_active(), "当前会话未在运行");
        ensure!(
            !prompt.trim().is_empty() || !s.draft_attachments.is_empty(),
            "请输入消息或添加附件"
        );
        let key = Uuid::new_v4();
        self.db.execute(
            "INSERT INTO queue_attachments(session_id,item_id,attachment_id)
            SELECT session_id,?2,attachment_id FROM draft_attachments WHERE session_id=?1",
            params![session.to_string(), key.to_string()],
        )?;
        self.db.execute(
            "DELETE FROM draft_attachments WHERE session_id=?1",
            [session.to_string()],
        )?;
        s.queue.push(QueuedPrompt {
            question_reply: None,
            id: key,
            prompt: prompt.to_string(),
            attachments: std::mem::take(&mut s.draft_attachments),
        });
        s.draft.clear();
        self.put_session(&s)?;
        tx.commit()?;
        Ok(key)
    }

    /// Add a message written outside the composer, retaining its draft and attachments.
    pub fn queue_text(&self, session: Uuid, prompt: &str) -> Result<Uuid> {
        ensure!(!prompt.trim().is_empty(), "请输入回复");
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let mut s = self.session(session)?;
        let project_archived: bool = tx.query_row(
            "SELECT COALESCE(json_extract(payload, '$.archived'), 0) FROM projects WHERE id=?",
            [s.project_id.to_string()],
            |row| row.get(0),
        )?;
        ensure!(!s.archived && !project_archived, "请先恢复会话和项目");
        let id = Uuid::new_v4();
        s.queue.push(QueuedPrompt {
            question_reply: None,
            id,
            prompt: prompt.to_owned(),
            attachments: Vec::new(),
        });
        self.put_session(&s)?;
        tx.commit()?;
        Ok(id)
    }

    pub(super) fn take_queued(s: &mut Session, key: Uuid) -> Result<QueuedPrompt> {
        let index = s
            .queue
            .iter()
            .position(|i| i.id == key)
            .context("此消息已离开队列")?;
        let item = s.queue.remove(index);
        if s.queue.is_empty() {
            s.queue_paused = false;
        }
        Ok(item)
    }
    pub(super) fn release_queue_links(&self, session: Uuid, key: Uuid) -> Result<()> {
        self.db.execute(
            "DELETE FROM queue_attachments WHERE session_id=?1 AND item_id=?2",
            params![session.to_string(), key.to_string()],
        )?;
        Ok(())
    }
    pub fn remove_queued(&self, session: Uuid, key: Uuid) -> Result<()> {
        self.unqueue(session, key, None)
    }
    pub fn edit_queued(&self, session: Uuid, key: Uuid, edited_draft: String) -> Result<()> {
        self.unqueue(session, key, Some(edited_draft))
    }
    fn unqueue(&self, session: Uuid, key: Uuid, draft: Option<String>) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let mut s = self.session(session)?;
        let item = Self::take_queued(&mut s, key)?;
        if let Some(text) = draft {
            for a in item.attachments {
                if !s.draft_attachments.iter().any(|d| {
                    d.id == a.id || (a.path.is_some() && d.kind == a.kind && d.path == a.path)
                }) {
                    ensure!(
                        s.draft_attachments.len() < MAX_DRAFT_ATTACHMENTS,
                        "草稿附件过多，请先移除一些附件"
                    );
                    self.db.execute(
                        "INSERT INTO draft_attachments VALUES(?1,?2)",
                        params![session.to_string(), a.id.to_string()],
                    )?;
                    s.draft_attachments.push(a);
                }
            }
            s.draft = text;
        }
        self.release_queue_links(session, key)?;
        self.put_session(&s)?;
        tx.commit()?;
        Ok(())
    }
    pub fn prioritize_queued(&self, session: Uuid, key: Uuid) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let mut s = self.session(session)?;
        let index = s
            .queue
            .iter()
            .position(|i| i.id == key)
            .context("此消息已离开队列")?;
        s.queue[..=index].rotate_right(1);
        self.put_session(&s)?;
        tx.commit()?;
        Ok(())
    }
    pub fn pause_queue(&self, session: Uuid, paused: bool) -> Result<()> {
        self.db.execute("UPDATE sessions SET payload=json_set(payload,'$.queue_paused',json(CASE WHEN json_array_length(payload,'$.queue')>0 THEN ?2 ELSE 'false' END)) WHERE id=?1",
            params![session.to_string(),if paused {"true"} else {"false"}])?;
        Ok(())
    }
    pub fn queued_input(
        &self,
        session: Uuid,
        key: Uuid,
    ) -> Result<(String, Vec<ImportedAttachment>)> {
        let chat = self.session(session)?;
        let item = chat
            .queue
            .iter()
            .find(|i| i.id == key)
            .context("此消息已离开队列")?;
        let attachments = item
            .attachments
            .iter()
            .map(|a| self.load_for_send(a))
            .collect::<Result<_>>()?;
        let text = match &item.question_reply {
            Some(reply) => reply.outgoing_text(&chat)?,
            None => &item.prompt,
        };
        Ok((text.to_string(), attachments))
    }

    pub(super) fn commit_steer(&self, session: &mut Session, run: Uuid, key: Uuid) -> Result<()> {
        // Duplicate acknowledgements are harmless.
        if !session.queue.iter().any(|i| i.id == key) {
            return Ok(());
        }
        let item = Self::take_queued(session, key)?;
        self.db.execute("INSERT OR IGNORE INTO run_attachments SELECT ?1,attachment_id FROM queue_attachments WHERE session_id=?2 AND item_id=?3",params![run.to_string(),session.id.to_string(),key.to_string()])?;
        let message = Message {
            id: key,
            session_id: session.id,
            run_id: run,
            sequence: 0,
            role: Role::User,
            kind: ContentKind::Text,
            content: item.prompt,
            name: None,
            harness: session.harness,
            model: session.model.clone(),
            state: RunState::Completed,
            attachments: item.attachments,
        };
        if let Some(reply) = item.question_reply {
            self.acknowledge_question(session.id, &reply)?;
            self.insert_message(&message, &format!("question-answer:{key}"))?;
        } else {
            self.record_user_prompt(&message, &format!("fastvibe-steer:{key}"))?;
        }
        self.release_queue_links(session.id, key)
    }

    pub(super) fn record_user_prompt(&self, m: &Message, key: &str) -> Result<()> {
        self.insert_message(m, key)?;
        self.record_prompt_view(
            m.run_id,
            m.session_id,
            &NormalizedEvent::root(Change::Message(MessageView {
                phase: None,
                id: key.into(),
                role: Role::User,
                blocks: m.blocks(),
                state: RunState::Completed,
                final_: true,
            })),
        )
    }
    pub(super) fn require_latest(&self, session: Uuid, run: Uuid, state: &str) -> Result<()> {
        let latest = self
            .db
            .query_row(
                "SELECT id,state FROM runs WHERE session_id=?1 ORDER BY rowid DESC LIMIT 1",
                [session.to_string()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        ensure!(
            latest == Some((run.to_string(), state.to_owned())),
            "该轮状态已更改"
        );
        Ok(())
    }
    pub(super) fn retry_input(&self, session: Uuid, run: Uuid) -> Result<(QueuedPrompt, usize)> {
        if let Some((json, count)) = self
            .db
            .query_row(
                "SELECT input,history_before FROM run_retries WHERE run_id=?1",
                [run.to_string()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?
        {
            return Ok((serde_json::from_str(&json)?, usize::try_from(count)?));
        }
        let messages = self.messages(session)?;
        let (index, m) = messages
            .into_iter()
            .enumerate()
            .find(|(_, m)| m.run_id == run && m.role == Role::User)
            .context("无法读取原消息")?;
        Ok((
            QueuedPrompt {
                question_reply: None,
                id: m.id,
                prompt: m.content,
                attachments: m.attachments,
            },
            index,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::SteerOutcome;

    fn chat(repo: &Repository) -> Result<Uuid> {
        let project = repo.add_project(std::env::temp_dir())?;
        repo.create_session(project)
    }

    fn finish(repo: &Repository, run: Uuid, state: RunState) -> Result<()> {
        repo.apply(run, &AgentEvent::Finished { state, error: None })
    }

    #[test]
    fn passage_reply_preserves_draft_attachments_queue_order_and_pause() -> Result<()> {
        let repo = Repository::memory()?;
        let session = chat(&repo)?;
        let run = repo.prepare(session, "start")?.run_id;
        let first = repo.queue_draft(session, "first follow-up")?;
        let note = ImportedAttachment::text("note", "unsent".into())?;
        repo.add_draft_attachments(session, std::slice::from_ref(&note))?;
        repo.draft(session, "still editing".into())?;
        repo.pause_queue(session, true)?;
        let reply = repo.queue_text(session, "> selected text\n\nquestion")?;
        let s = repo.session(session)?;
        assert_eq!(s.draft, "still editing");
        assert_eq!(s.draft_attachments, [note.attachment]);
        assert_eq!(
            s.queue.iter().map(|q| q.id).collect::<Vec<_>>(),
            [first, reply]
        );
        assert!(s.queue[1].attachments.is_empty() && s.queue_paused);
        finish(&repo, run, RunState::Completed)?;
        repo.pause_queue(session, false)?;
        let next = repo.prepare_queued(session, first)?;
        finish(&repo, next.run_id, RunState::Completed)?;
        let next = repo.prepare_queued(session, reply)?;
        assert_eq!(
            &next.request.prompt[next.request.history_prefix_len..],
            "> selected text\n\nquestion"
        );
        assert!(repo.session(session)?.queue.is_empty());
        Ok(())
    }

    #[test]
    fn idle_reply_submits_once_and_archived_targets_reject_replies() -> Result<()> {
        let repo = Repository::memory()?;
        let session = chat(&repo)?;
        let project = repo.session(session)?.project_id;
        repo.draft(session, "main draft".into())?;
        assert!(repo.queue_text(session, "  ").is_err());
        repo.archive(session, false, true)?;
        assert!(repo.queue_text(session, "archived chat").is_err());
        repo.archive(session, false, false)?;
        repo.archive(project, true, true)?;
        assert!(repo.queue_text(session, "archived project").is_err());
        repo.archive(project, true, false)?;
        assert!(repo.session(session)?.queue.is_empty());
        let text = "> selected\n\nreply";
        let item = repo.queue_text(session, text)?;
        let run = repo.prepare_queued(session, item)?;
        assert_eq!(run.request.prompt, text);
        finish(&repo, run.run_id, RunState::Completed)?;
        assert!(repo.prepare_queued(session, item).is_err());
        let messages = repo.messages(session)?;
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, text);
        assert_eq!(repo.session(session)?.draft, "main draft");
        Ok(())
    }

    #[test]
    fn queued_attachments_survive_editing_and_follow_their_own_send() -> Result<()> {
        let repo = Repository::memory()?;
        let session = chat(&repo)?;
        let run = repo.prepare(session, "start")?.run_id;
        let note = ImportedAttachment::text("note", "附件".into())?;
        repo.add_draft_attachments(session, std::slice::from_ref(&note))?;
        let item = repo.queue_draft(session, "attached")?;
        assert_eq!(repo.queued_input(session, item)?.1[0].bytes, note.bytes);
        assert!(repo.session(session)?.draft_attachments.is_empty());
        repo.edit_queued(session, item, "重新编辑".into())?;
        assert_eq!(
            repo.session(session)?.draft_attachments,
            vec![note.attachment.clone()]
        );
        let first = repo.queue_draft(session, "")?;
        let later = repo.queue_draft(session, "later")?;
        repo.prioritize_queued(session, later)?;
        assert_eq!(repo.session(session)?.queue[0].id, later);
        repo.remove_queued(session, later)?;
        repo.draft(session, "unsent".into())?;
        finish(&repo, run, RunState::Completed)?;
        let queued = repo.prepare_queued(session, first)?;
        assert_eq!(queued.request.attachments[0].attachment, note.attachment);
        assert_eq!(repo.sent_attachments(queued.run_id)?, vec![note.attachment]);
        let s = repo.session(session)?;
        assert!(s.queue.is_empty());
        assert!(!s.queue_paused);
        assert_eq!(s.draft, "unsent");
        Ok(())
    }

    #[test]
    fn steering_acknowledgements_replay_once_at_their_position_and_cannot_cross_sessions()
    -> Result<()> {
        let repo = Repository::memory()?;
        let chat_id = chat(&repo)?;
        let other = repo.create_session(repo.session(chat_id)?.project_id)?;
        let first = repo.prepare(chat_id, "initial")?.run_id;
        let other_run = repo.prepare(other, "another")?.run_id;
        let followup = repo.queue_draft(chat_id, "跟进")?;
        let input = AgentEvent::SteerResult {
            item_id: followup,
            outcome: SteerOutcome::Accepted,
        };
        repo.apply(other_run, &input)?;
        assert_eq!(repo.session(chat_id)?.queue.len(), 1);
        repo.apply(
            first,
            &AgentEvent::Content {
                key: "progress".into(),
                kind: ContentKind::Text,
                text: "progress".into(),
                append: false,
                name: None,
                state: RunState::Running,
            },
        )?;
        let mut replay = repo.session_view(chat_id)?;
        let before = now_ms();
        repo.apply(first, &input)?;
        let first_ack = repo.session_view(chat_id)?;
        let stamped = first_ack.runs[0].view.message_times[&2];
        assert!((before..=now_ms()).contains(&stamped));
        repo.apply(first, &input)?;
        assert!(repo.session(chat_id)?.queue.is_empty());
        finish(&repo, first, RunState::Completed)?;
        for change in repo.session_changes(replay.cursor, 100)?.changes {
            replay.apply(&change)?;
        }
        assert_eq!(replay, repo.session_view(chat_id)?);
        assert_eq!(replay.runs[0].view.message_times[&2], stamped);
        let expected = repo.session_view(chat_id)?.runs[0].view.messages.clone();
        assert_eq!(expected.len(), 3);
        assert_eq!(expected[2].value.role, Role::User);
        repo.db
            .execute("DELETE FROM view_runs WHERE run_id=?", [first.to_string()])?;
        repo.db.execute(
            "DELETE FROM view_events WHERE run_id=?",
            [first.to_string()],
        )?;
        repo.restore_views()?;
        assert_eq!(expected, repo.session_view(chat_id)?.runs[0].view.messages);
        Ok(())
    }

    #[test]
    fn retry_reuses_failed_input_and_attachments_without_changing_the_draft_or_repeating_the_user()
    -> Result<()> {
        let repo = Repository::memory()?;
        let session = chat(&repo)?;
        let note = ImportedAttachment::text("note", "original bytes".into())?;
        repo.add_draft_attachments(session, std::slice::from_ref(&note))?;
        let first = repo.prepare(session, "original")?.run_id;
        repo.apply(
            first,
            &AgentEvent::Content {
                key: "partial".into(),
                kind: ContentKind::Text,
                text: "failed partial".into(),
                append: false,
                name: None,
                state: RunState::Running,
            },
        )?;
        finish(&repo, first, RunState::Failed)?;
        repo.draft(session, "next prompt".into())?;
        let newer = ImportedAttachment::text("next", "different bytes".into())?;
        repo.add_draft_attachments(session, std::slice::from_ref(&newer))?;
        let mut previous = first;
        for _ in 0..2 {
            let new = repo.prepare_retry(session, previous)?;
            assert_eq!(new.request.prompt, "original");
            assert_eq!(new.request.attachments[0].attachment, note.attachment);
            assert_eq!(repo.session(session)?.draft, "next prompt");
            assert_eq!(
                repo.session(session)?.draft_attachments,
                vec![newer.attachment.clone()]
            );
            finish(&repo, new.run_id, RunState::Failed)?;
            assert!(repo.prepare_retry(session, previous).is_err());
            previous = new.run_id;
        }
        assert_eq!(
            repo.messages(session)?
                .iter()
                .filter(|m| m.role == Role::User)
                .count(),
            1
        );
        Ok(())
    }

    #[test]
    fn interrupted_queue_pauses_on_reopen_and_draft_is_independent_from_continue() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("fastvibe.sqlite3");
        let repo = Repository::open(&path)?;
        let session = chat(&repo)?;
        let first = repo.prepare(session, "start")?.run_id;
        let note = ImportedAttachment::text("note", "saved".into())?;
        repo.add_draft_attachments(session, std::slice::from_ref(&note))?;
        let pending = repo.queue_draft(session, "queued")?;
        repo.draft(session, "new draft".into())?;
        drop(repo);
        let repo = Repository::open(path)?;
        assert!(repo.session(session)?.queue_paused);
        let fork = repo.fork_session_through(session, first)?;
        assert!(repo.session(fork)?.queue.is_empty());
        assert!(!repo.session(fork)?.queue_paused);
        let continuation = repo.prepare_continue(session, first)?;
        assert!(
            continuation
                .request
                .prompt
                .ends_with("继续上次中断的任务。")
        );
        assert_eq!(repo.session(session)?.draft, "new draft");
        repo.remove_queued(session, pending)?;
        assert!(!repo.session(session)?.queue_paused);
        assert!(repo.attachment(note.attachment.id).is_err());
        Ok(())
    }
}
