//! Reclassify service errors that older decoders rendered as assistant prose.
use super::*;
use crate::harness::{
    ClaudeDiagnostics, NoticeLevel,
    ending::TurnEndReason,
    model::{Change, NormalizedEvent, Scope, ViewState, history_text},
    projection::lifecycle,
    protocol::ProtocolEvent,
};

const VERSION: &str = "claude_service_errors_v1";

impl Repository {
    pub(super) fn restore_service_errors(&self) -> Result<()> {
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let tx = self.immediate()?;
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let runs = tx.prepare("SELECT r.id,r.session_id FROM runs r WHERE r.harness='claude-code'
            AND EXISTS(SELECT 1 FROM events WHERE run_id=r.id AND payload ->> '$.Protocol.name'='assistant'
            AND payload ->> '$.Protocol.payload.message.model'='<synthetic>'
            AND json_type(payload,'$.Protocol.payload.error')='text' AND payload ->> '$.Protocol.payload.error'!='')")?
            .query_map([], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (run, session) in runs {
            let run = run.parse()?;
            let session = session.parse()?;
            self.restore_error_rows(run, session)?;
            self.restore_error_detail(run, session)?;
        }
        self.preference(VERSION, "true")?;
        tx.commit()?;
        Ok(())
    }

    fn restore_error_rows(&self, run: Uuid, session: Uuid) -> Result<()> {
        let key = run.to_string();
        let raw: String = self.db.query_row(
            "SELECT payload FROM view_runs WHERE run_id=?",
            [&key],
            |r| r.get(0),
        )?;
        let view: ViewState = serde_json::from_str(&raw)?;
        // Notice indices count every notice, including unrelated errors with identical text.
        // Associate a derived row only with the native frame that emitted it.
        let mut q = self.db.prepare("WITH ordered AS (
            SELECT seq, max(CASE WHEN json_type(payload,'$.Protocol')='object' THEN seq END)
                OVER (ORDER BY seq) AS frame,
                count(CASE WHEN json_type(payload,'$.Notice')='object'
                    OR json_type(payload,'$.Normalized.change.Notice')='object' THEN 1 END)
                OVER (ORDER BY seq)-1 AS notice_index
            FROM events WHERE run_id=?1)
            SELECT f.payload -> '$.Protocol', e.payload, o.notice_index, f.seq
            FROM ordered o JOIN events f ON f.seq=o.frame JOIN events e ON e.seq=o.seq
            WHERE f.payload ->> '$.Protocol.name'='assistant'
              AND f.payload ->> '$.Protocol.payload.message.model'='<synthetic>'
              AND json_type(f.payload,'$.Protocol.payload.error')='text'
              AND (json_type(e.payload,'$.Normalized.change.Message')='object' OR json_type(e.payload,'$.MessageUpsert')='object'
                OR json_type(e.payload,'$.Notice')='object'
                OR json_type(e.payload,'$.Normalized.change.Notice')='object') ORDER BY e.seq")?;
        let mut rows = q.query([&key])?;
        while let Some(row) = rows.next()? {
            let wire: ProtocolEvent = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
            if !wire.is_service_error() {
                continue;
            }
            let original: AgentEvent = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
            let frame = row.get::<_, i64>(3)?;
            let root = wire.scope.agent_id.is_none()
                && wire.scope.is_root(view.remote_session_id.as_deref());
            if let AgentEvent::MessageUpsert {
                key: id,
                role: Role::Assistant,
                text,
                append: false,
                ..
            } = &original
                && root
                && !self.has_later_message(&key, frame, &wire.scope, id, root)?
            {
                self.remove_error_message(&key, id, text)?;
            }
            let Some(mut update) = lifecycle(&original) else {
                continue;
            };
            match &update.change {
                Change::Message(m) => {
                    let Some(saved) = view.messages.iter().find(|saved| {
                        saved.scope.same_owner(&wire.scope)
                            && saved.scope.agent_id == wire.scope.agent_id
                            && saved.scope.message_id == wire.scope.message_id
                            && saved.value.role == Role::Assistant
                            && saved.value.id == m.id
                            && !m.blocks.is_empty()
                            && saved.value.blocks == m.blocks
                    }) else {
                        continue;
                    };
                    if self.has_later_message(&key, frame, &wire.scope, &m.id, root)? {
                        continue;
                    }
                    if root {
                        self.remove_error_message(&key, &m.id, &history_text(&m.blocks))?;
                    }
                    let mut message = saved.value.clone();
                    message.blocks.clear();
                    update.scope = saved.scope.clone();
                    update.change = Change::Message(message);
                }
                Change::Notice {
                    text,
                    retry: None,
                    level: NoticeLevel::Error,
                } => {
                    let index = usize::try_from(row.get::<_, i64>(2)?)?;
                    if Some(text.as_str()) != wire.payload["error"].as_str()
                        || !view.notices.get(index).is_some_and(|n| {
                            n.scope == update.scope
                                && n.value.text == *text
                                && n.value.level == NoticeLevel::Error
                                && n.value.retry.is_none()
                        })
                    {
                        continue;
                    }
                    update.change = Change::NoticeText {
                        index,
                        text: String::new(),
                    };
                }
                _ => continue,
            }
            self.record_view(run, session, &update)?;
        }
        Ok(())
    }

    fn has_later_message(
        &self,
        run: &str,
        frame: i64,
        scope: &Scope,
        id: &str,
        root: bool,
    ) -> Result<bool> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE run_id=?1 AND seq>=(
            SELECT seq FROM events WHERE run_id=?1 AND seq>?2 AND json_type(payload,'$.Protocol')='object'
            ORDER BY seq LIMIT 1) AND ((?7 AND payload ->> '$.MessageUpsert.key'=?3) OR (
            coalesce(payload ->> '$.Normalized.change.Message.id',payload ->> '$.Normalized.change.TextDelta.id')=?3
            AND payload ->> '$.Normalized.scope.session_id' IS ?4 AND payload ->> '$.Normalized.scope.parent_tool_use_id' IS ?5
            AND payload ->> '$.Normalized.scope.agent_id' IS ?6)))",
            params![run,frame,id,scope.session_id,scope.parent_tool_use_id,scope.agent_id,root], |r| r.get(0))?)
    }

    fn remove_error_message(&self, run: &str, id: &str, text: &str) -> Result<()> {
        self.db.execute(
            "DELETE FROM messages WHERE run_id=?1 AND remote_key=?2
            AND payload ->> '$.role'='assistant' AND payload ->> '$.name' IS NULL
            AND payload ->> '$.content'=?3",
            params![run, id, text],
        )?;
        Ok(())
    }

    fn restore_error_detail(&self, run: Uuid, session: Uuid) -> Result<()> {
        let key = run.to_string();
        let result = self.db.query_row("SELECT f.seq, r.error, v.payload ->> '$.remote_session_id' FROM runs r
            JOIN view_runs v ON v.run_id=r.id JOIN events ack ON ack.seq=(
                SELECT seq FROM events WHERE run_id=r.id AND json_type(payload,'$.TurnCompleted')='object'
                ORDER BY seq DESC LIMIT 1)
            JOIN events f ON f.seq=(SELECT seq FROM events WHERE run_id=r.id AND seq<ack.seq
                AND json_type(payload,'$.Protocol')='object' ORDER BY seq DESC LIMIT 1)
            WHERE r.id=?1 AND r.state='failed' AND ack.payload ->> '$.TurnCompleted.state'='failed'
              AND r.error IS (ack.payload ->> '$.TurnCompleted.error') AND f.payload ->> '$.Protocol.name'='result'
              AND f.payload ->> '$.Protocol.scope.parent_tool_use_id' IS NULL AND f.payload ->> '$.Protocol.scope.agent_id' IS NULL",
            [&key], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?))).optional()?;
        let Some((end, old_error, root)) = result else {
            return Ok(());
        };
        // Replay only envelopes that can set or consume the pending diagnostic. Other
        // messages, attachments and streamed output need not be loaded for this repair.
        let mut q = self.db.prepare("SELECT seq,payload -> '$.Protocol' FROM events WHERE run_id=?1
            AND seq<=?2 AND (payload ->> '$.Protocol.name'='result' OR (payload ->> '$.Protocol.name'='assistant'
            AND (payload ->> '$.Protocol.payload.message.model'='<synthetic>' OR json_type(payload,'$.Protocol.payload.error')='text')))
            ORDER BY seq")?;
        let mut diagnostics = ClaudeDiagnostics::default();
        let mut rows = q.query(params![key, end])?;
        while let Some(row) = rows.next()? {
            let wire: ProtocolEvent = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
            if wire.scope.parent_tool_use_id.is_some()
                || wire.scope.agent_id.is_some()
                || !wire.scope.is_root(root.as_deref())
            {
                continue;
            }
            if wire.name == "assistant" {
                diagnostics.remember(&wire.payload);
                continue;
            }
            let error = diagnostics.finish(&wire.payload);
            if row.get::<_, i64>(0)? != end {
                continue;
            }
            let Some(error) = error else { break };
            if Some(&error) == old_error.as_ref() {
                break;
            }
            self.db
                .execute("UPDATE runs SET error=?2 WHERE id=?1", params![key, error])?;
            self.db.execute(
                "UPDATE messages SET payload=json_set(payload,'$.content',?2)
                WHERE run_id=?1 AND remote_key='run-error' AND payload ->> '$.name'='Error'
                  AND payload ->> '$.content' IS ?3",
                params![key, error, old_error],
            )?;
            let ack = AgentEvent::TurnCompleted {
                state: RunState::Failed,
                error: Some(error.clone()),
            };
            if let Some(AgentEvent::Normalized(e)) = TurnEndReason::event(&wire, None, &[ack]) {
                self.record_view(run, session, &e)?;
            }
            self.record_view(
                run,
                session,
                &NormalizedEvent::root(Change::Settled {
                    state: RunState::Failed,
                    error: Some(error.clone()),
                }),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{ClaudeParser, ending::TurnEndReason};
    use serde_json::{Value, json};

    // The previous parser expanded a diagnostic with the same path as any other assistant
    // message. Keep the original wire and generate precisely those old compatibility events.
    fn old_assistant(repo: &Repository, run: Uuid, frame: &Value) -> Result<()> {
        let mut ordinary = frame.clone();
        ordinary["message"]["model"] = json!("real-model");
        for mut event in ClaudeParser::default().parse(&ordinary) {
            if let AgentEvent::Protocol(wire) = &mut event {
                wire.payload = frame.clone();
            }
            repo.apply(run, &event)?;
        }
        Ok(())
    }

    #[test]
    fn legacy_diagnostics_repair_history_preview_and_open_cursors_without_changing_the_journal()
    -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        for superseded in [false, true] {
            let chat = repo.create_session(project)?;
            repo.selection(
                chat,
                HarnessId::ClaudeCode,
                "model".into(),
                ReasoningLevel::Default,
            )?;
            let run = repo.prepare(chat, "go")?.run_id;
            repo.apply(run, &AgentEvent::SessionReady("root".into()))?;
            let code = "billing_error";
            let frame = json!({"type":"assistant","error":code,"session_id":"root","message":{
                "id":"diagnostic","model":"<synthetic>","content":[{"type":"text","text":"Credit balance is too low"}]}});
            repo.apply(
                run,
                &AgentEvent::Notice {
                    level: NoticeLevel::Error,
                    text: code.into(),
                    retry: None,
                },
            )?;
            old_assistant(&repo, run, &frame)?;
            let mut child = frame.clone();
            child["agent_id"] = json!("child");
            child["message"]["content"][0]["text"] = json!("child detail");
            old_assistant(&repo, run, &child)?;
            if superseded {
                // The same provider key and words can also belong to a real later answer.
                let mut genuine = frame.clone();
                genuine.as_object_mut().unwrap().remove("error");
                genuine["message"]["model"] = json!("chosen");
                for e in ClaudeParser::default().parse(&genuine) {
                    repo.apply(run, &e)?;
                }
            }
            let result = json!({"type":"result","session_id":"root","is_error":true,"subtype":"error_during_execution","errors":[]});
            for event in ClaudeParser::default().parse(&result) {
                repo.apply(run, &event)?;
            }
            let old_error = if superseded {
                "Connection closed"
            } else {
                "本次运行未能完成，详情见活动记录。"
            };
            repo.apply(
                run,
                &AgentEvent::Finished {
                    state: RunState::Failed,
                    error: Some(old_error.into()),
                },
            )?;
            let count = || {
                repo.db.query_row(
                    "SELECT count(*) FROM events WHERE run_id=?",
                    [run.to_string()],
                    |r| r.get::<_, i64>(0),
                )
            };
            let before = count()?;
            let mut opened = repo.session_view(chat)?;
            assert!(repo.session_outputs(chat)?.reply.is_some());
            repo.db
                .execute("DELETE FROM preferences WHERE key=?", [VERSION])?;
            repo.restore_service_errors()?;
            let fixed = repo.session_view(chat)?;
            let state = &fixed.runs[0].view;
            let expected = if superseded {
                "Connection closed"
            } else {
                "Credit balance is too low"
            };
            assert_eq!(state.error.as_deref(), Some(expected));
            assert_eq!(
                state.end_reason(),
                (!superseded).then_some(TurnEndReason::OutOfCredit)
            );
            assert_eq!(
                state
                    .notices
                    .iter()
                    .filter(|n| !n.value.text.is_empty())
                    .map(|n| n.value.text.as_str())
                    .collect::<Vec<_>>(),
                [code]
            );
            assert_eq!(
                repo.session_outputs(chat)?.reply.as_deref(),
                superseded.then_some("Credit balance is too low")
            );
            let messages = repo.messages(chat)?;
            assert_eq!(
                messages
                    .iter()
                    .filter(|m| m.name.is_none() && m.role == Role::Assistant)
                    .count(),
                usize::from(superseded)
            );
            assert!(
                messages
                    .iter()
                    .any(|m| m.name.as_deref() == Some("Error") && m.content == expected)
            );
            for change in repo.session_changes(opened.cursor, 100)?.changes {
                opened.apply(&change)?;
            }
            assert_eq!(fixed, opened);
            repo.restore_service_errors()?;
            assert_eq!(fixed, repo.session_view(chat)?);
            assert_eq!(before, count()?);
        }
        Ok(())
    }
}
