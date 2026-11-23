//! Branch a local transcript at a settled turn and continue it independently.
use super::*;
use crate::worktree::{
    actions::begin_write,
    draft::{self, Checkout, Choice, Removal},
};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForkLocation {
    Same,
    NewWorktree,
}

impl Repository {
    pub fn fork_session_through(&self, session: Uuid, through: Uuid) -> Result<Uuid> {
        self.save_fork(&self.session(session)?, through, Uuid::new_v4(), None, true)
    }

    /// Return the last settled turn so a running source can be forked just before its live reply.
    pub fn latest_forkable_run_id(&self, session: Uuid) -> Result<Option<Uuid>> {
        let id: Option<String> = self.db.query_row(
            "SELECT id FROM runs WHERE session_id=? AND state IN ('completed','stopped','interrupted','failed')
             ORDER BY rowid DESC LIMIT 1",
            [session.to_string()], |row| row.get(0),
        ).optional()?;
        id.map(|id| id.parse().map_err(Into::into)).transpose()
    }

    /// Create a fork from a captured route. The UI opens it in the originating pane
    /// after the worker returns, so the worker does not change workspace selection.
    pub fn create_session_fork(
        &self,
        source: &Session,
        through: Uuid,
        location: ForkLocation,
    ) -> Result<Uuid> {
        let id = Uuid::new_v4();
        if location == ForkLocation::Same {
            return self.save_fork(source, through, id, None, false);
        }
        let original = self.fork_source(source)?;
        let parent = original
            .checkout
            .as_ref()
            .context("此会话没有可分叉的工作树")?;
        self.fork_runs(source.id, through)?;
        let project = self.chat_project(Some(original.project_id))?;
        let fallback = self.checkout_fallback(project.id)?;
        let write = begin_write(&parent.source)?;
        if parent.path.try_exists()? {
            parent.verify_existing(None)?;
        }
        let tree = draft::plan(
            &parent.source,
            &fallback,
            &Choice {
                enabled: true,
                base: Some(format!("refs/heads/{}", parent.branch)),
            },
            &project.worktree_settings,
            "",
            fork_base(&original.title),
            id,
        )?;
        let result = tree
            .materialize(false)
            .and_then(|_| tree.verify_existing(Some(&tree.branch)))
            .and_then(|_| self.save_fork(source, through, id, Some((&tree, &project)), false));
        drop(write);
        match result {
            Ok(id) => {
                self.start_fork_setup(&tree, &project);
                Ok(id)
            }
            Err(error) => {
                if tree.path.try_exists().unwrap_or(false)
                    && let Err(cleanup) = Removal::discard_created(&tree, || {
                        ensure!(
                            !self.snapshot()?.sessions.iter().any(|session| {
                                session.working_directory.starts_with(&tree.path)
                                    || session
                                        .checkout
                                        .as_ref()
                                        .is_some_and(|other| other.path == tree.path)
                            }),
                            "新工作树已被其他会话使用"
                        );
                        Ok(())
                    })
                {
                    return Err(error.context(format!(
                        "分叉失败，无法清理工作树 {}。{cleanup:#}",
                        tree.path.display()
                    )));
                }
                Err(error)
            }
        }
    }

    fn fork_source(&self, expected: &Session) -> Result<Session> {
        let fork = self.session(expected.id)?;
        ensure!(!fork.archived, "请先恢复此会话");
        ensure!(
            fork.project_id == expected.project_id
                && fork.checkout == expected.checkout
                && fork.working_directory == expected.working_directory
                && !fork.checkout_pending(),
            "会话工作位置已更改或仍在准备，请重新选择分叉"
        );
        Ok(fork)
    }

    fn fork_runs(&self, session: Uuid, through: Uuid) -> Result<Vec<String>> {
        let mut history = self.db.prepare(
            "SELECT id,state FROM runs WHERE session_id=?1 AND rowid <=
             (SELECT rowid FROM runs WHERE session_id=?1 AND id=?2) ORDER BY rowid",
        )?;
        let runs = history
            .query_map(params![session.to_string(), through.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(!runs.is_empty(), "此回复已不可用");
        ensure!(
            runs.iter().all(|(_, state)| matches!(
                state.as_str(),
                "completed" | "stopped" | "interrupted" | "failed"
            )),
            "请等待此轮结束"
        );
        Ok(runs.into_iter().map(|(id, _)| id).collect())
    }

    fn save_fork(
        &self,
        expected: &Session,
        through: Uuid,
        id: Uuid,
        destination: Option<(&Checkout, &Project)>,
        select: bool,
    ) -> Result<Uuid> {
        let tx = self.immediate()?;
        let mut fork = self.fork_source(expected)?;
        let project = self.chat_project(Some(fork.project_id))?;
        let runs = self.fork_runs(fork.id, through)?;
        if let Some((tree, before)) = destination {
            ensure!(
                project.path == before.path
                    && project.worktree_settings == before.worktree_settings,
                "项目的工作树设置已更改，请重新选择分叉"
            );
            self.schedule_setup(project.id, tree, false)?;
            fork.working_directory.clone_from(&tree.path);
            fork.checkout = Some(tree.clone());
            fork.checkout_slug.clear();
            fork.slash_commands.clear();
        }
        fork.id = id;
        fork.title = self.fork_name(project.id, &fork.title)?;
        fork.binding = None;
        fork.cache_receipt = None;
        fork.routine_id = None;
        fork.pinned = false;
        fork.draft.clear();
        fork.queue.clear();
        fork.queue_paused = false;
        fork.draft_attachments.clear();
        fork.state = RunState::Completed;
        fork.updated_ms = now_ms();
        self.put_session(&fork)?;

        let target = fork.id.to_string();
        for source in runs {
            let run = Uuid::new_v4();
            let run_key = run.to_string();
            self.db.execute(
                "INSERT INTO runs(id,session_id,harness,model,state,error)
                 SELECT ?1,?2,harness,model,state,error FROM runs WHERE id=?3",
                params![run_key, target, source],
            )?;
            self.db.execute(
                "INSERT INTO run_origins(run_id,source_run_id,started_ms,finished_ms,directory,assistant_ms)
                 SELECT ?1,COALESCE(o.source_run_id,r.id),o.started_ms,o.finished_ms,o.directory,o.assistant_ms
                 FROM runs r LEFT JOIN run_origins o ON o.run_id=r.id WHERE r.id=?2",
                params![run_key, source],
            )?;
            self.db.execute(
                "INSERT INTO run_attachments(run_id,attachment_id)
                 SELECT ?1,attachment_id FROM run_attachments WHERE run_id=?2 ORDER BY rowid",
                params![run_key, source],
            )?;
            self.db.execute("INSERT INTO run_retries(run_id,input,history_before) SELECT ?1,input,history_before FROM run_retries WHERE run_id=?2", params![run_key,source])?;
            // The journal and normalized snapshots contain provider-owned IDs
            // scoped within a run. The new run and session are their namespace.
            self.db.execute(
                "INSERT INTO events(run_id,payload) SELECT ?1,payload FROM events
                 WHERE run_id=?2 ORDER BY seq",
                params![run_key, source],
            )?;
            self.db.execute(
                "INSERT INTO view_events(run_id,session_id,payload,message_ms) SELECT ?1,?2,payload,message_ms FROM view_events
                 WHERE run_id=?3 ORDER BY seq", params![run_key, target, source],
            )?;
            self.db.execute(
                "INSERT INTO view_runs(run_id,payload) SELECT ?1,payload FROM view_runs WHERE run_id=?2",
                params![run_key, source],
            )?;
            let mut messages = self
                .db
                .prepare("SELECT remote_key,payload FROM messages WHERE run_id=? ORDER BY seq")?;
            let rows = messages.query_map([source], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (key, payload) = row?;
                let mut message: Message = serde_json::from_str(&payload)?;
                message.id = Uuid::new_v4();
                message.session_id = fork.id;
                message.run_id = run;
                self.insert_message(&message, &key)?;
            }
        }
        if select {
            self.open_project_selection(fork.project_id, Some(fork.id))?;
        }
        tx.commit()?;
        Ok(fork.id)
    }

    fn fork_name(&self, project: Uuid, title: &str) -> Result<String> {
        let mut names = self
            .db
            .prepare("SELECT payload ->> '$.title' FROM sessions WHERE project_id=?")?;
        let taken = names
            .query_map([project.to_string()], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        let base = fork_base(title);
        let first = format!("{base}（分叉）");
        if !taken.contains(&first) {
            return Ok(first);
        }
        (1..=taken.len())
            .map(|n| format!("{base}（分叉 {n}）"))
            .find(|name| !taken.contains(name))
            .context("无法确定分叉会话的名称")
    }
}

fn fork_base(title: &str) -> &str {
    for (marker, end) in [("（分叉", '）'), (" (fork", ')')] {
        if let Some((base, suffix)) = title
            .strip_suffix(end)
            .and_then(|stem| stem.rsplit_once(marker))
            && !base.is_empty()
            && (suffix.is_empty()
                || suffix
                    .strip_prefix(' ')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
        {
            return base;
        }
    }
    title
        .strip_suffix(" · 分支")
        .filter(|base| !base.is_empty())
        .unwrap_or(title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{AgentEvent, model::*};

    #[test]
    fn fork_copies_only_the_selected_history_and_starts_a_fresh_continuation() {
        let repo = Repository::memory().unwrap();
        let project = repo.add_project(std::env::temp_dir()).unwrap();
        let original = repo.create_session(project).unwrap();
        let first = repo.prepare(original, "first turn").unwrap().run_id;
        repo.apply(
            first,
            &AgentEvent::SessionReady("original-native-session".into()),
        )
        .unwrap();
        repo.apply(
            first,
            &AgentEvent::Normalized(Box::new(NormalizedEvent::root(Change::Message(
                MessageView {
                    phase: None,
                    id: "m".into(),
                    role: Role::Assistant,
                    blocks: vec![ContentBlock::text("first answer")],
                    state: RunState::Completed,
                    final_: true,
                },
            )))),
        )
        .unwrap();
        repo.apply(
            first,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )
        .unwrap();
        let second = repo.prepare(original, "later turn").unwrap().run_id;
        repo.apply(
            second,
            &AgentEvent::QuestionRequest {
                request_id: "later".into(),
                question: "Answer me".into(),
            },
        )
        .unwrap();
        assert!(repo.fork_session_through(original, second).is_err());
        let fork = repo.fork_session_through(original, first).unwrap();
        assert_eq!(repo.snapshot().unwrap().active_session, Some(fork));
        let view = repo.session_view(fork).unwrap();
        assert_eq!(view.runs.len(), 1);
        assert_ne!(view.runs[0].run_id, first);
        assert_eq!(
            view.runs[0].view,
            repo.session_view(original).unwrap().runs[0].view
        );
        assert!(view.runs[0].view.interactions.is_empty());
        let original_time = repo.session_view(original).unwrap().runs[0].started_ms;
        assert!(original_time.is_some());
        assert_eq!(original_time, view.runs[0].started_ms);
        let origin_directory = repo.run_directory(first).unwrap();
        assert_eq!(
            origin_directory.as_ref(),
            Some(&repo.session(original).unwrap().working_directory)
        );
        assert_eq!(
            repo.run_directory(view.runs[0].run_id).unwrap(),
            origin_directory
        );
        let origin: String = repo
            .db
            .query_row(
                "SELECT source_run_id FROM run_origins WHERE run_id=?",
                [view.runs[0].run_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(origin, first.to_string());
        let copied = repo.messages(fork).unwrap();
        assert_eq!(copied.len(), 2);
        assert!(
            copied
                .iter()
                .all(|m| m.session_id == fork && m.run_id == view.runs[0].run_id)
        );
        assert_eq!(
            repo.recorded_events(fork, 0, i64::MAX, 10).unwrap().len(),
            3
        );
        let next = repo.prepare(fork, "continue separately").unwrap();
        assert!(next.request.session_id.is_none());
        assert!(next.request.prompt.contains("first answer"));
        assert!(!next.request.prompt.contains("later turn"));
        assert_eq!(repo.session(original).unwrap().state, RunState::Waiting);
    }
}
