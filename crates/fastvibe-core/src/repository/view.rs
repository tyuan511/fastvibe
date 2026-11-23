//! Transactional, provider-neutral UI snapshots and cursor-based changes.
use super::*;
const MESSAGE_PHASE_VERSION: &str = "transcript-reply-phases-v1";
const TASK_ASSIGNMENT_VERSION: &str = "retain_task_details_v1";
const TOOL_EXECUTION_VERSION: &str = "retain_tool_execution_v1";
use crate::harness::{ClaudeParser, CodexParser, model::*, projection};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewCursor {
    pub session_id: Uuid,
    pub sequence: i64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunView {
    /// The selection at send time, including the automatic "default" option.
    #[serde(default)]
    pub requested_model: String,
    #[serde(default)]
    pub directory: Option<PathBuf>,
    #[serde(default)]
    pub started_ms: Option<u64>,
    #[serde(default)]
    pub assistant_ms: Option<u64>,
    #[serde(default)]
    pub finished_ms: Option<u64>,
    pub run_id: Uuid,
    pub harness: HarnessId,
    pub view: ViewState,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionView {
    pub cursor: ViewCursor,
    pub runs: Vec<RunView>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordedChange {
    #[serde(default)]
    pub requested_model: String,
    #[serde(default)]
    pub directory: Option<PathBuf>,
    #[serde(default)]
    pub started_ms: Option<u64>,
    #[serde(default)]
    pub assistant_ms: Option<u64>,
    #[serde(default)]
    pub finished_ms: Option<u64>,
    pub sequence: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_ms: Option<u64>,
    pub session_id: Uuid,
    pub run_id: Uuid,
    pub harness: HarnessId,
    pub event: NormalizedEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangePage {
    pub changes: Vec<RecordedChange>,
    pub next: ViewCursor,
    pub has_more: bool,
}
impl SessionView {
    /// The native binding changes when a chat is forked or moved. A local command
    /// on the same binding leaves the time of the last model request intact.
    pub fn cache_expiry(&self, session: &Session) -> Option<crate::harness::cache::CacheExpiry> {
        if self.cursor.session_id != session.id {
            return None;
        }
        let mut receipt = None;
        for run in &self.runs {
            crate::session::CacheReceipt::apply(
                &mut receipt,
                run.harness,
                &run.requested_model,
                &run.view,
            );
        }
        receipt?.for_session(session)?.expiry()
    }

    /// Apply changes after a snapshot. Re-delivery is harmless; a cursor from a
    /// different session is rejected rather than corrupting the visible state.
    pub fn apply(&mut self, change: &RecordedChange) -> Result<bool> {
        ensure!(
            change.session_id == self.cursor.session_id,
            "Change belongs to another session"
        );
        if change.sequence <= self.cursor.sequence {
            return Ok(false);
        }
        let index = if let Some(i) = self.runs.iter().position(|r| r.run_id == change.run_id) {
            i
        } else {
            self.runs.push(RunView {
                requested_model: change.requested_model.clone(),
                directory: change.directory.clone(),
                started_ms: change.started_ms,
                assistant_ms: change.assistant_ms,
                finished_ms: change.finished_ms,
                run_id: change.run_id,
                harness: change.harness,
                view: ViewState::default(),
            });
            self.runs.len() - 1
        };
        self.runs[index].assistant_ms = change.assistant_ms.or(self.runs[index].assistant_ms);
        self.runs[index].finished_ms = change.finished_ms.or(self.runs[index].finished_ms);
        self.runs[index]
            .view
            .apply_recorded(&change.event, change.message_ms);
        self.cursor.sequence = change.sequence;
        Ok(true)
    }
}
impl Repository {
    pub fn latest_run_id(&self, session: Uuid) -> Result<Option<Uuid>> {
        let id: Option<String> = self
            .db
            .query_row(
                "SELECT id FROM runs WHERE session_id=? ORDER BY rowid DESC LIMIT 1",
                [session.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        id.map(|id| id.parse().map_err(Into::into)).transpose()
    }

    /// The original working directory is retained when a turn is forked.
    pub fn run_directory(&self, run: Uuid) -> Result<Option<PathBuf>> {
        let directory: Option<String> = self
            .db
            .query_row(
                "SELECT directory FROM run_origins WHERE run_id=?",
                [run.to_string()],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(directory.map(PathBuf::from))
    }

    pub fn session_view(&self, session: Uuid) -> Result<SessionView> {
        self.session(session)?;
        let tx = self.db.unchecked_transaction()?;
        let cursor = ViewCursor {
            session_id: session,
            sequence: self.db.query_row(
                "SELECT COALESCE(MAX(seq),0) FROM view_events WHERE session_id=?",
                [session.to_string()],
                |r| r.get(0),
            )?,
        };
        let runs = self.read_run_views(session, None)?;
        tx.commit()?;
        Ok(SessionView { cursor, runs })
    }

    pub(super) fn read_run_views(&self, session: Uuid, run: Option<Uuid>) -> Result<Vec<RunView>> {
        let mut ids = vec![session.to_string()];
        let limit = if let Some(id) = run {
            ids.push(id.to_string());
            "AND r.id=?2"
        } else {
            ""
        };
        let sql = format!("SELECT r.id,r.harness,v.payload,o.started_ms,o.assistant_ms,o.finished_ms,r.model,o.directory
            FROM runs r JOIN view_runs v ON v.run_id=r.id LEFT JOIN run_origins o ON o.run_id=r.id
            WHERE r.session_id=?1 {limit} ORDER BY r.rowid");
        let mut q = self.db.prepare(&sql)?;
        let rows = q.query_map(rusqlite::params_from_iter(ids), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?.and_then(|v| v.try_into().ok()),
                r.get::<_, Option<i64>>(4)?.and_then(|v| v.try_into().ok()),
                r.get::<_, Option<i64>>(5)?.and_then(|v| v.try_into().ok()),
                r.get::<_, String>(6)?,
                r.get::<_, Option<String>>(7)?.map(PathBuf::from),
            ))
        })?;
        rows.map(|r| {
            let (id, h, p, started_ms, assistant_ms, finished_ms, requested_model, directory) = r?;
            Ok(RunView {
                requested_model,
                directory,
                started_ms,
                assistant_ms,
                finished_ms,
                run_id: id.parse()?,
                harness: HarnessId::new(&h)?,
                view: serde_json::from_str(&p)?,
            })
        })
        .collect()
    }
    pub fn session_changes(&self, cursor: ViewCursor, limit: usize) -> Result<ChangePage> {
        ensure!(cursor.sequence >= 0, "Invalid cursor");
        ensure!(
            (1..=1000).contains(&limit),
            "Page size must be between 1 and 1000"
        );
        self.session(cursor.session_id)?;
        let mut q=self.db.prepare("SELECT v.seq,v.run_id,r.harness,v.payload,o.started_ms,o.assistant_ms,o.finished_ms,r.model,o.directory,v.message_ms FROM view_events v JOIN runs r ON r.id=v.run_id LEFT JOIN run_origins o ON o.run_id=r.id WHERE v.session_id=? AND v.seq>? ORDER BY v.seq LIMIT ?")?;
        let mut changes = q
            .query_map(
                params![
                    cursor.session_id.to_string(),
                    cursor.sequence,
                    (limit + 1) as i64
                ],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<i64>>(4)?.and_then(|v| v.try_into().ok()),
                        r.get::<_, Option<i64>>(5)?.and_then(|v| v.try_into().ok()),
                        r.get::<_, Option<i64>>(6)?.and_then(|v| v.try_into().ok()),
                        r.get::<_, String>(7)?,
                        r.get::<_, Option<String>>(8)?.map(PathBuf::from),
                        r.get::<_, Option<i64>>(9)?.and_then(|v| v.try_into().ok()),
                    ))
                },
            )?
            .map(|r| {
                let (
                    seq,
                    run,
                    h,
                    p,
                    started_ms,
                    assistant_ms,
                    finished_ms,
                    requested_model,
                    directory,
                    message_ms,
                ) = r?;
                Ok(RecordedChange {
                    requested_model,
                    directory,
                    started_ms,
                    assistant_ms,
                    finished_ms,
                    sequence: seq,
                    message_ms,
                    session_id: cursor.session_id,
                    run_id: run.parse()?,
                    harness: HarnessId::new(&h)?,
                    event: serde_json::from_str(&p)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let has_more = changes.len() > limit;
        changes.truncate(limit);
        let next = ViewCursor {
            sequence: changes.last().map_or(cursor.sequence, |c| c.sequence),
            ..cursor
        };
        Ok(ChangePage {
            changes,
            next,
            has_more,
        })
    }
    pub(super) fn record_live_view(
        &self,
        run: Uuid,
        session: Uuid,
        event: &NormalizedEvent,
    ) -> Result<()> {
        self.persist_view(run, session, event, true, None)
    }

    pub(super) fn record_view(
        &self,
        run: Uuid,
        session: Uuid,
        event: &NormalizedEvent,
    ) -> Result<()> {
        self.persist_view(run, session, event, false, None)
    }

    pub(super) fn record_prompt_view(
        &self,
        run: Uuid,
        session: Uuid,
        event: &NormalizedEvent,
    ) -> Result<()> {
        self.persist_view(run, session, event, false, Some(now_ms()))
    }

    fn persist_view(
        &self,
        run: Uuid,
        session: Uuid,
        event: &NormalizedEvent,
        live: bool,
        mut message_ms: Option<u64>,
    ) -> Result<()> {
        let previous: Option<String> = self
            .db
            .query_row(
                "SELECT payload FROM view_runs WHERE run_id=?",
                [run.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        let mut state = previous
            .map(|p| serde_json::from_str::<ViewState>(&p))
            .transpose()?
            .unwrap_or_default();
        if live {
            let visible = |m: &MessageView| {
                m.role == Role::Assistant
                    && m.blocks.iter().any(|block| match block {
                        ContentBlock::Text { text, .. } => !text.trim().is_empty(),
                        ContentBlock::Thinking { .. } | ContentBlock::RedactedThinking { .. } => {
                            false
                        }
                        _ => true,
                    })
            };
            let id = match &event.change {
                Change::Message(m) if visible(m) => Some(&m.id),
                Change::TextDelta {
                    id,
                    role: Role::Assistant,
                    kind: ContentKind::Text,
                    text,
                } if !text.trim().is_empty() => Some(id),
                _ => None,
            };
            if id.is_some_and(|id| {
                !state.messages.iter().any(|m| {
                    m.scope.same_owner(&event.scope) && m.value.id == *id && visible(&m.value)
                })
            }) {
                let at = now_ms();
                message_ms = Some(at);
                self.db.execute(
                    "UPDATE run_origins SET assistant_ms=?2 WHERE run_id=?1",
                    params![run.to_string(), at as i64],
                )?;
            }
        }
        let timed;
        let event = if live
            && let Change::Plan(next) = &event.change
            && next.is_checklist(&event.scope)
            && let Some(previous) = state.plans.iter().find(|p| {
                p.scope.same_owner(&event.scope)
                    && p.value.id == next.id
                    && p.value.is_checklist(&p.scope)
            }) {
            let mut next = next.clone();
            next.observe_steps(&previous.value, now_ms());
            timed = NormalizedEvent {
                scope: event.scope.clone(),
                change: Change::Plan(next),
            };
            &timed
        } else {
            event
        };
        state.apply_recorded(event, message_ms);
        self.db.execute(
            "INSERT INTO view_events(run_id,session_id,payload,message_ms) VALUES(?,?,?,?)",
            params![
                run.to_string(),
                session.to_string(),
                serde_json::to_string(event)?,
                message_ms.map(i64::try_from).transpose()?
            ],
        )?;
        self.db.execute("INSERT INTO view_runs(run_id,payload) VALUES(?,?) ON CONFLICT(run_id) DO UPDATE SET payload=excluded.payload",params![run.to_string(),serde_json::to_string(&state)?])?;
        Ok(())
    }
    /// Rebuild derived views for adapters whose standalone events older builds
    /// only journaled. Native streams already have scoped projections.
    pub(super) fn restore_views(&self) -> Result<()> {
        const STANDALONE_VIEW_VERSION: &str = "standalone-transcript-projection-v1";
        if !self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM preferences WHERE key=?1)",
            [STANDALONE_VIEW_VERSION],
            |r| r.get::<_, bool>(0),
        )? {
            let tx = self.db.unchecked_transaction()?;
            self.db.execute_batch("
                CREATE TEMP TABLE rebuild_views AS
                SELECT r.id FROM runs r WHERE EXISTS
                    (SELECT 1 FROM events e, json_each(e.payload) j WHERE e.run_id=r.id
                     AND j.key IN ('Content','MessageUpsert','ToolCallUpsert','PlanText','PlanUpsert',
                                   'Compaction','Usage','QuestionRequest','PermissionRequest'))
                AND NOT EXISTS (SELECT 1 FROM events e WHERE e.run_id=r.id AND json_type(e.payload,'$.Protocol') IS NOT NULL);
                DELETE FROM view_events WHERE run_id IN (SELECT id FROM rebuild_views);
                DELETE FROM view_runs WHERE run_id IN (SELECT id FROM rebuild_views);
                DROP TABLE rebuild_views;
            ")?;
            self.preference(STANDALONE_VIEW_VERSION, "true")?;
            tx.commit()?;
        }
        let mut q=self.db.prepare("SELECT id,session_id,state,error FROM runs WHERE id NOT IN (SELECT run_id FROM view_runs) ORDER BY rowid")?;
        let rows = q
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(q);
        for (run, session, state, error) in rows {
            let run: Uuid = run.parse()?;
            let session: Uuid = session.parse()?;
            let tx = self.db.unchecked_transaction()?;
            let mut q = self
                .db
                .prepare("SELECT payload FROM events WHERE run_id=? ORDER BY seq")?;
            let events = q
                .query_map([run.to_string()], |r| r.get::<_, String>(0))?
                .map(|r| Ok(serde_json::from_str::<AgentEvent>(&r?)?))
                .collect::<Result<Vec<_>>>()?;
            drop(q);
            let native = events.iter().any(|e| matches!(e, AgentEvent::Protocol(_)));
            let normalized = events.iter().any(|e| {
                matches!(e, AgentEvent::Normalized(event)
                if !matches!(event.change, Change::InteractionReply { .. }))
            });
            let mut stored = self
                .db
                .prepare("SELECT remote_key,payload FROM messages WHERE run_id=? ORDER BY seq")?;
            let entries = stored.query_map([run.to_string()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            let mut followups = std::collections::HashMap::new();
            for entry in entries {
                let (key, raw) = entry?;
                let m: Message = serde_json::from_str(&raw)?;
                if key == "question-answer"
                    || key == "plan-implementation"
                    || key.starts_with("question-answer:")
                    || (!events.is_empty() && m.role != Role::User)
                {
                    continue;
                }
                let is_followup = key.starts_with("fastvibe-steer:");
                let id = if !events.is_empty() {
                    key.clone()
                } else {
                    m.id.to_string()
                };
                let update = NormalizedEvent::root(Change::Message(MessageView {
                    phase: None,
                    id,
                    role: m.role,
                    blocks: m.blocks(),
                    state: m.state,
                    final_: true,
                }));
                if is_followup {
                    followups.insert(key, update);
                } else {
                    self.record_view(run, session, &update)?;
                }
            }
            let mut codex = CodexParser::default();
            let mut claude = ClaudeParser::default();
            let mut legacy = projection::Projector::default();
            for e in events {
                if let AgentEvent::SteerResult {
                    item_id,
                    outcome: crate::harness::SteerOutcome::Accepted,
                } = &e
                    && let Some(update) = followups.remove(&format!("fastvibe-steer:{item_id}"))
                {
                    self.record_view(run, session, &update)?;
                }
                if let Some(e) = projection::lifecycle(&e) {
                    self.record_view(run, session, &e)?;
                }
                let projected = match &e {
                    AgentEvent::Protocol(w) if !normalized => match w.harness {
                        HarnessId::Codex => codex.parse(&w.payload),
                        HarnessId::ClaudeCode => claude.parse(&w.payload),
                        _ => vec![],
                    },
                    _ if !native => legacy.standalone(&e),
                    _ => vec![],
                };
                for e in projected {
                    if let AgentEvent::Normalized(e) = e {
                        self.record_view(run, session, &e)?;
                    }
                }
            }
            let state: RunState = serde_json::from_value(serde_json::Value::String(state))?;
            self.record_view(
                run,
                session,
                &NormalizedEvent::root(if state.is_terminal() {
                    Change::Settled { state, error }
                } else {
                    Change::State {
                        state,
                        reason: error,
                    }
                }),
            )?;
            tx.commit()?;
        }
        self.restore_message_phases()?;
        self.restore_reply_snapshots()?;
        self.restore_codex_thoughts()?;
        self.restore_task_assignments()?;
        self.restore_tool_execution()?;
        self.restore_tool_summaries()?;
        self.restore_approval_previews()?;
        self.restore_form_requests()?;
        self.restore_retry_notices()?;
        self.restore_claude_blocks()?;
        self.restore_read_results()?;
        self.restore_turn_endings()?;
        self.restore_service_errors()?;
        self.restore_limit_pools()
    }

    /// Repair the materialized end of older sparse snapshots using the same reducer as cursor
    /// replay. A settled tool can carry a cancellation supplied by the run, so keep its status.
    fn restore_tool_execution(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if self.get_preference(TOOL_EXECUTION_VERSION)?.is_some() {
            return Ok(());
        }
        // Keep only the ids in memory and finish the scan before updating the same table.
        let runs = tx
            .prepare("SELECT run_id FROM view_runs WHERE json_array_length(payload,'$.tools') > 0")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut events = tx.prepare(
            "SELECT payload FROM view_events WHERE run_id=? AND
             json_type(payload,'$.change.Tool') IS NOT NULL ORDER BY seq",
        )?;
        for run in runs {
            let mut history = ViewState::default();
            for event in events.query_map([&run], |r| r.get::<_, String>(0))? {
                history.apply(&serde_json::from_str(&event?)?);
            }
            let saved: String = tx.query_row(
                "SELECT payload -> '$.tools' FROM view_runs WHERE run_id=?",
                [&run],
                |r| r.get(0),
            )?;
            let mut tools: Vec<Scoped<ToolView>> = serde_json::from_str(&saved)?;
            let mut changed = false;
            for saved in &mut tools {
                if let Some(earlier) = history
                    .tools
                    .iter()
                    .find(|t| t.value.id == saved.value.id && t.scope.same_owner(&saved.scope))
                    && saved.value != earlier.value
                {
                    let before = saved.value.clone();
                    saved.value.retain_execution(&earlier.value);
                    changed |= saved.value != before;
                }
            }
            if changed {
                tx.execute("UPDATE view_runs SET payload=json_set(payload, '$.tools', json(?)) WHERE run_id=?",
                    params![serde_json::to_string(&tools)?, run])?;
            }
        }
        drop(events);
        self.preference(TOOL_EXECUTION_VERSION, "true")?;
        tx.commit()?;
        Ok(())
    }

    /// Bring cached tasks up to date with cursor replay after an older status snapshot
    /// discarded the assignment. Preserve event sequence numbers and all other view data.
    fn restore_task_assignments(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if self.get_preference(TASK_ASSIGNMENT_VERSION)?.is_some() {
            return Ok(());
        }
        let runs = tx
            .prepare(
                "SELECT run_id FROM view_runs
             WHERE EXISTS (SELECT 1 FROM json_each(payload, '$.tasks') t
                           WHERE t.value ->> '$.value.agent_id' IS NOT NULL)",
            )?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for run in runs {
            let mut events = tx.prepare(
                "SELECT payload FROM view_events WHERE run_id = ? AND
                 payload ->> '$.change.Task.agent_id' IS NOT NULL ORDER BY seq",
            )?;
            let mut history = ViewState::default();
            for event in events.query_map([&run], |r| r.get::<_, String>(0))? {
                history.apply(&serde_json::from_str(&event?)?);
            }
            let saved: String = tx.query_row(
                "SELECT payload -> '$.tasks' FROM view_runs WHERE run_id=?",
                [&run],
                |r| r.get(0),
            )?;
            let mut tasks: Vec<Scoped<TaskView>> = serde_json::from_str(&saved)?;
            let original = tasks.clone();
            for task in &mut tasks {
                if let Some(prior) = history
                    .tasks
                    .iter()
                    .find(|t| t.scope.same_owner(&task.scope) && t.value.id == task.value.id)
                {
                    task.value.retain_assignment(&prior.value);
                }
            }
            if tasks != original {
                tx.execute("UPDATE view_runs SET payload=json_set(payload, '$.tasks', json(?)) WHERE run_id=?",
                    params![serde_json::to_string(&tasks)?, run])?;
            }
        }
        self.preference(TASK_ASSIGNMENT_VERSION, "true")?;
        tx.commit()?;
        Ok(())
    }

    /// Older builds journaled explicit reply phases but omitted them from
    /// both the snapshot and cursor replay. Preserve every event's sequence.
    fn restore_message_phases(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if !self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM preferences WHERE key=?)",
            [MESSAGE_PHASE_VERSION],
            |r| r.get::<_, bool>(0),
        )? {
            self.db.execute_batch(include_str!("message_phases.sql"))?;
            self.restore_result_phases()?;
            self.db
                .execute_batch(include_str!("apply_message_phases.sql"))?;
            self.preference(MESSAGE_PHASE_VERSION, "true")?;
        }
        tx.commit()?;
        Ok(())
    }

    fn restore_result_phases(&self) -> Result<()> {
        let mut records = self.db.prepare(
            "SELECT v.run_id, v.payload, e.payload -> '$.Protocol.scope',
                    e.payload ->> '$.Protocol.payload.result'
             FROM events e JOIN view_runs v ON v.run_id=e.run_id
             WHERE e.payload ->> '$.Protocol.name'='result'
               AND e.payload ->> '$.Protocol.payload.subtype'='success'
               AND coalesce(e.payload ->> '$.Protocol.payload.is_error', 0)=0
               AND json_type(e.payload,'$.Protocol.payload.result')='text'
             ORDER BY e.seq",
        )?;
        let mut insert = self
            .db
            .prepare("INSERT OR REPLACE INTO saved_phases VALUES (?,?,?,?,?,'final_answer')")?;
        let mut rows = records.query([])?;
        while let Some(row) = rows.next()? {
            let run: String = row.get(0)?;
            let state = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
            let scope = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
            let text = row.get_ref(3)?.as_str()?.trim();
            if text.is_empty() {
                continue;
            }
            let mut updates = vec![];
            projection::Projector::from_state(state).result_text(&scope, text, &mut updates);
            for update in updates {
                if let AgentEvent::Normalized(event) = update
                    && let Change::Message(message) = event.change
                {
                    insert.execute(params![
                        run,
                        event.scope.session_id.as_deref().unwrap_or(""),
                        event.scope.distinct_agent().unwrap_or(""),
                        event.scope.parent_tool_use_id.as_deref().unwrap_or(""),
                        message.id
                    ])?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_tool_history_and_cached_snapshot_retain_the_same_invocation() -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        let session = repo.create_session(project)?;
        let run = repo.prepare(session, "read")?.run_id;
        let mut replay = repo.session_view(session)?;
        let mut sparse = vec![];
        for owner in ["main", "child"] {
            let mut tool = ToolView::new("same".into());
            tool.kind = ToolKind::Read;
            tool.status = crate::harness::ToolStatus::Running;
            tool.command = Some(format!("cat {owner}"));
            tool.input = Some(serde_json::json!({"file_path":owner}));
            tool.started_at_ms = Some(100);
            let scope = Scope {
                session_id: Some(owner.into()),
                ..Default::default()
            };
            let save = |t: &ToolView| {
                repo.record_view(
                    run,
                    session,
                    &NormalizedEvent {
                        scope: scope.clone(),
                        change: Change::Tool(Box::new(t.clone())),
                    },
                )
            };
            save(&tool)?;
            tool.kind = ToolKind::Command;
            tool.status = crate::harness::ToolStatus::Completed;
            tool.completed_at_ms = Some(175);
            tool.command = None;
            tool.started_at_ms = None;
            tool.input = Some(serde_json::json!({"command":null,"cwd":null}));
            save(&tool)?;
            sparse.push(Scoped { scope, value: tool });
        }
        for c in repo.session_changes(replay.cursor, 20)?.changes {
            replay.apply(&c)?;
        }
        for tool in &replay.runs[0].view.tools {
            assert_eq!(tool.value.kind, ToolKind::Read);
            assert_eq!(tool.value.reported_duration(), Some(75));
            assert_eq!(
                tool.value.input.as_ref().unwrap()["file_path"].as_str(),
                tool.scope.session_id.as_deref()
            );
        }
        repo.db.execute(
            "UPDATE view_runs SET payload=json_set(payload,'$.tools',json(?)) WHERE run_id=?",
            params![serde_json::to_string(&sparse)?, run.to_string()],
        )?;
        repo.db.execute(
            "DELETE FROM preferences WHERE key=?",
            [TOOL_EXECUTION_VERSION],
        )?;
        for _ in 0..2 {
            repo.restore_tool_execution()?;
            assert_eq!(repo.session_view(session)?, replay);
        }
        Ok(())
    }

    #[test]
    fn partial_task_updates_retain_the_owning_assignment_in_old_snapshots_and_cursor_replay()
    -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        let session = repo.create_session(project)?;
        let run = repo.prepare(session, "review")?.run_id;
        let mut replay = repo.session_view(session)?;
        for (owner, assignment) in [("a", "Check icons"), ("b", "Check spacing")] {
            let mut task = TaskView::new("same-id".into());
            task.agent_id = Some(task.id.clone());
            task.description = Some(assignment.into());
            let scope = Scope {
                session_id: Some(owner.into()),
                ..Default::default()
            };
            let save = |task: &TaskView| {
                repo.record_view(
                    run,
                    session,
                    &NormalizedEvent {
                        scope: scope.clone(),
                        change: Change::Task(Box::new(task.clone())),
                    },
                )
            };
            save(&task)?;
            task.description = None;
            task.state = TaskState::Completed;
            task.summary = Some("Done".into());
            save(&task)?;
        }
        let page = repo.session_changes(replay.cursor, 20)?;
        assert_eq!(page.changes.len(), 4);
        for c in &page.changes {
            replay.apply(c)?;
        }
        let expected = &replay.runs[0].view.tasks;
        assert_eq!(
            expected
                .iter()
                .map(|t| t.value.description.as_deref())
                .collect::<Vec<_>>(),
            [Some("Check icons"), Some("Check spacing")]
        );
        assert!(
            expected
                .iter()
                .all(|t| t.value.summary.as_deref() == Some("Done")
                    && t.value.state == TaskState::Completed)
        );
        repo.db.execute("UPDATE view_runs SET payload=json_remove(payload, '$.tasks[0].value.description', '$.tasks[1].value.description') WHERE run_id=?", [run.to_string()])?;
        repo.db.execute(
            "DELETE FROM preferences WHERE key=?",
            [TASK_ASSIGNMENT_VERSION],
        )?;
        for _ in 0..2 {
            repo.restore_task_assignments()?;
            assert_eq!(repo.session_view(session)?, replay);
        }
        Ok(())
    }

    #[test]
    fn saved_result_marks_only_the_owning_conversations_final_text() -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        let session = repo.create_session(project)?;
        let run = repo.prepare(session, "check")?.run_id;
        let payload = serde_json::json!({"type":"result","subtype":"success","session_id":"session","result":"answer"});
        let wire = crate::harness::protocol::ProtocolEvent::claude(&payload);
        for parent in [Some("task"), None] {
            let scope = Scope {
                parent_tool_use_id: parent.map(str::to_owned),
                ..wire.scope.clone()
            };
            repo.apply(
                run,
                &AgentEvent::Normalized(Box::new(NormalizedEvent {
                    scope,
                    change: Change::Message(MessageView {
                        phase: None,
                        id: "overlap".into(),
                        role: Role::Assistant,
                        blocks: vec![ContentBlock::text("answer")],
                        state: RunState::Completed,
                        final_: true,
                    }),
                })),
            )?;
        }
        repo.apply(run, &AgentEvent::Protocol(wire))?;
        repo.db.execute(
            "DELETE FROM preferences WHERE key=?",
            [MESSAGE_PHASE_VERSION],
        )?;
        repo.restore_views()?;
        let state = repo.session_view(session)?;
        let messages = &state.runs[0].view.messages;
        assert_eq!(messages[1].value.phase, None);
        assert_eq!(messages[2].value.phase, Some(MessagePhase::FinalAnswer));
        Ok(())
    }
    #[test]
    fn saved_native_phases_repair_snapshot_and_cursor_without_changing_event_order() -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        let session = repo.create_session(project)?;
        let run = repo.prepare(session, "hello")?.run_id;
        let base = repo.session_view(session)?;
        for (thread, phase) in [("main", "final_answer"), ("child", "commentary")] {
            let frame = serde_json::json!({"method":"turn/completed","params":{
                "threadId":thread,"turn":{"items":[{"type":"agentMessage","id":"reply","phase":phase,"text":thread}]}
            }});
            let wire = crate::harness::protocol::ProtocolEvent::codex(&frame);
            let scope = wire.scope.clone();
            repo.apply(run, &AgentEvent::Protocol(wire))?;
            repo.apply(
                run,
                &AgentEvent::Normalized(Box::new(NormalizedEvent {
                    scope,
                    change: Change::Message(MessageView {
                        phase: None,
                        id: "reply".into(),
                        role: Role::Assistant,
                        blocks: vec![ContentBlock::text(thread)],
                        state: RunState::Completed,
                        final_: true,
                    }),
                })),
            )?;
        }
        let before = repo.session_view(session)?;
        repo.db.execute(
            "DELETE FROM preferences WHERE key=?",
            [MESSAGE_PHASE_VERSION],
        )?;
        repo.restore_views()?;
        let after = repo.session_view(session)?;
        assert_eq!(before.cursor, after.cursor);
        let phases: Vec<_> = after.runs[0]
            .view
            .messages
            .iter()
            .map(|m| m.value.phase)
            .collect();
        assert_eq!(
            phases,
            [
                None,
                Some(MessagePhase::FinalAnswer),
                Some(MessagePhase::Commentary)
            ]
        );
        let mut replay = base;
        for change in repo.session_changes(replay.cursor, 100)?.changes {
            replay.apply(&change)?;
        }
        assert_eq!(replay, after);
        Ok(())
    }
    #[test]
    fn reply_time_tracks_new_visible_messages_and_survives_replay_without_fabricated_dates()
    -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        let chat = repo.create_session(project)?;
        let run = repo.prepare(chat, "go")?.run_id;
        let mut current = repo.session_view(chat)?;
        let emit = |id: &str, kind: ContentKind, text: &str| {
            repo.apply(
                run,
                &AgentEvent::Normalized(Box::new(NormalizedEvent::root(Change::TextDelta {
                    id: id.into(),
                    role: Role::Assistant,
                    kind,
                    text: text.into(),
                }))),
            )
        };
        emit("thought", ContentKind::Thinking, "thinking")?;
        assert_eq!(repo.session_view(chat)?.runs[0].assistant_ms, None);
        assert!(
            !repo.session_view(chat)?.runs[0]
                .view
                .message_times
                .contains_key(&1)
        );
        emit("answer", ContentKind::Text, "first")?;
        let first = repo.session_view(chat)?.runs.remove(0);
        assert_eq!(
            first.assistant_ms,
            first.view.message_times.get(&2).copied()
        );
        assert!(first.assistant_ms.is_some());
        repo.db.execute(
            "UPDATE run_origins SET assistant_ms=5 WHERE run_id=?",
            [run.to_string()],
        )?;
        emit("answer", ContentKind::Text, " continues")?;
        let continued = repo.session_view(chat)?.runs.remove(0);
        assert_eq!(continued.assistant_ms, Some(5));
        assert_eq!(first.view.message_times, continued.view.message_times);
        emit("after-work", ContentKind::Text, "final answer")?;
        repo.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        for change in repo.session_changes(current.cursor, 100)?.changes {
            current.apply(&change)?;
        }
        assert!(current.runs[0].assistant_ms.unwrap() > 5);
        assert!(current.runs[0].finished_ms.is_some());
        assert_eq!(current, repo.session_view(chat)?);
        repo.db.execute(
            "UPDATE run_origins SET assistant_ms=NULL WHERE run_id=?",
            [run.to_string()],
        )?;
        repo.db
            .execute("DELETE FROM view_runs WHERE run_id=?", [run.to_string()])?;
        repo.restore_views()?;
        assert_eq!(repo.session_view(chat)?.runs[0].assistant_ms, None);
        Ok(())
    }

    #[test]
    fn message_clocks_migrate_and_survive_reopen_and_fork() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let database = dir.path().join("state.db");
        let repo = Repository::open(&database)?;
        let project = repo.add_project(dir.path().to_path_buf())?;
        let chat = repo.create_session(project)?;
        let finish = |repo: &Repository, run| {
            repo.apply(
                run,
                &AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            )
        };
        let legacy = repo.prepare(chat, "legacy prompt")?.run_id;
        finish(&repo, legacy)?;
        repo.db.execute_batch(
            "ALTER TABLE view_events DROP COLUMN message_ms;
             UPDATE view_runs SET payload=json_remove(payload,'$.message_times');",
        )?;
        drop(repo);

        let repo = Repository::open(&database)?;
        let previous = repo.session_view(chat)?;
        assert!(previous.runs[0].view.message_times.is_empty());
        let run = repo.prepare(chat, "new prompt")?.run_id;
        finish(&repo, run)?;
        let view = repo.session_view(chat)?;
        let times = &view.runs[1].view.message_times;
        assert_eq!(times.len(), 1);
        assert!(times[&0] > 0);
        let fork = repo.fork_session_through(chat, run)?;
        drop(repo);

        let repo = Repository::open(&database)?;
        let fork_view = repo.session_view(fork)?;
        assert_eq!(repo.session_view(chat)?, view);
        assert_eq!(&fork_view.runs[1].view.message_times, times);
        let mut replay = SessionView {
            cursor: ViewCursor {
                session_id: fork,
                sequence: 0,
            },
            runs: vec![],
        };
        for change in repo.session_changes(replay.cursor, 100)?.changes {
            replay.apply(&change)?;
        }
        assert_eq!(replay, fork_view);
        Ok(())
    }

    #[test]
    fn older_logs_rebuild_typed_views_once_without_touching_source_events() {
        let repo = Repository::memory().unwrap();
        let p = repo.add_project(std::env::temp_dir()).unwrap();
        let session = repo.create_session(p).unwrap();
        let run = repo.prepare(session, "hello").unwrap();
        let frame = serde_json::json!({"method":"item/completed","params":{"threadId":"t","item":{"type":"agentMessage","id":"m","text":"answer"}}});
        // Emulate the previous release's event log with no normalized records.
        for e in crate::harness::parse_codex(&frame)
            .into_iter()
            .filter(|e| !matches!(e, AgentEvent::Normalized(_)))
        {
            repo.apply(run.run_id, &e).unwrap();
        }
        repo.apply(
            run.run_id,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )
        .unwrap();
        let before: i64 = repo
            .db
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
            .unwrap();
        repo.db.execute("DELETE FROM view_events", []).unwrap();
        repo.db.execute("DELETE FROM view_runs", []).unwrap();
        repo.restore_views().unwrap();
        let view = repo.session_view(session).unwrap();
        assert_eq!(view.runs[0].view.messages.len(), 2);
        assert_eq!(
            view.runs[0].view.messages[1].value.blocks,
            vec![ContentBlock::text("answer")]
        );
        assert_eq!(view.runs[0].view.state, Some(RunState::Completed));
        repo.restore_views().unwrap();
        assert_eq!(repo.session_view(session).unwrap(), view);
        let after: i64 = repo
            .db
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn cached_legacy_runs_recover_events_once_without_changing_the_journal() {
        let repo = Repository::memory().unwrap();
        let project = repo.add_project(std::env::temp_dir()).unwrap();
        let session = repo.create_session(project).unwrap();
        let run = repo.prepare(session, "question").unwrap().run_id;
        let event = AgentEvent::Content {
            key: "answer".into(),
            kind: ContentKind::Text,
            text: "restored answer".into(),
            append: false,
            name: None,
            state: RunState::Completed,
        };
        // The old SDK path journaled this event but didn't update the existing view.
        repo.db
            .execute(
                "INSERT INTO events(run_id,payload) VALUES(?,?)",
                params![run.to_string(), serde_json::to_string(&event).unwrap()],
            )
            .unwrap();
        repo.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )
        .unwrap();
        assert_eq!(
            repo.session_view(session).unwrap().runs[0]
                .view
                .messages
                .len(),
            1
        );
        repo.restore_views().unwrap();
        let snapshot = repo.session_view(session).unwrap();
        assert_eq!(snapshot.runs[0].view.messages.len(), 2);
        assert_eq!(
            snapshot.runs[0].view.messages[1].value.blocks,
            [ContentBlock::text("restored answer")]
        );
        repo.restore_views().unwrap();
        assert_eq!(repo.session_view(session).unwrap(), snapshot);
        assert_eq!(
            repo.recorded_events(session, 0, i64::MAX, 8).unwrap().len(),
            2
        );
    }
}
