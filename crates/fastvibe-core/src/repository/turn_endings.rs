//! Earlier releases kept the final response in the journal without its typed ending.
use super::*;
use crate::harness::{ending::TurnEndReason, model::Change, protocol::ProtocolEvent};

const VERSION: &str = "transcript_turn_endings_v1";

impl Repository {
    pub(super) fn restore_turn_endings(&self) -> Result<()> {
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let tx = self.immediate()?;
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        // Only a result acknowledged by the transport can describe the root turn.
        // Foreign and stale frames remain in the wire journal for inspection.
        let mut results = self.db.prepare("
            SELECT r.id, r.session_id, wire.seq, json_remove(wire.payload -> '$.Protocol',
                '$.payload.params.turn.items'), ack.payload FROM runs r
            JOIN events ack ON ack.seq=(SELECT seq FROM events WHERE run_id=r.id
                AND json_type(payload,'$.TurnCompleted')='object' ORDER BY seq DESC LIMIT 1)
            JOIN events wire ON wire.seq=(SELECT seq FROM events WHERE run_id=r.id AND seq<ack.seq
                AND json_type(payload,'$.Protocol')='object' ORDER BY seq DESC LIMIT 1)
            WHERE r.harness IN ('claude-code','codex') AND r.state = ack.payload ->> '$.TurnCompleted.state'
              AND r.error IS (ack.payload ->> '$.TurnCompleted.error')
              AND wire.payload ->> '$.Protocol.name' IN ('turn/completed','result')
              AND NOT EXISTS(SELECT 1 FROM view_events WHERE run_id=r.id AND json_type(payload,'$.change.TurnEnd') IS NOT NULL)
        ")?;
        for row in results.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })? {
            let (run, session, seq, wire, ack) = row?;
            let wire: ProtocolEvent = serde_json::from_str(&wire)?;
            let previous = if wire.harness == HarnessId::ClaudeCode
                && wire.payload["stop_reason"].is_null()
                && wire.payload["subtype"] == "success"
            {
                self.previous_stop(&run, seq, &wire)?
            } else {
                None
            };
            if let Some(AgentEvent::Normalized(event)) =
                TurnEndReason::event(&wire, previous.as_deref(), &[serde_json::from_str(&ack)?])
                && matches!(event.change, Change::TurnEnd(Some(_)))
            {
                self.record_view(run.parse()?, session.parse()?, &event)?;
            }
        }
        drop(results);
        self.preference(VERSION, "true")?;
        tx.commit()?;
        Ok(())
    }

    // Stream deltas may supply the reason when the final result omits it. A new
    // message_start resets that reason, as does an assistant snapshot with a new ID.
    fn previous_stop(
        &self,
        run: &str,
        before: i64,
        wire: &ProtocolEvent,
    ) -> Result<Option<String>> {
        let mut q = self.db.prepare(
            "
            SELECT payload ->> '$.Protocol.scope.message_id',
                COALESCE(payload ->> '$.Protocol.payload.message.stop_reason',
                         payload ->> '$.Protocol.payload.event.delta.stop_reason',
                         payload ->> '$.Protocol.payload.event.message.stop_reason'),
                payload ->> '$.Protocol.payload.event.type'
            FROM events WHERE run_id=?1 AND seq<?2
              AND payload ->> '$.Protocol.scope.session_id' IS ?3
              AND payload ->> '$.Protocol.scope.parent_tool_use_id' IS NULL
              AND payload ->> '$.Protocol.scope.agent_id' IS NULL
              AND (payload ->> '$.Protocol.name'='assistant' OR
                   payload ->> '$.Protocol.payload.event.type' IN ('message_start','message_delta'))
            ORDER BY seq DESC",
        )?;
        let mut previous = q.query(params![run, before, wire.scope.session_id])?;
        let mut latest = wire.scope.message_id.clone();
        while let Some(row) = previous.next()? {
            let id: Option<String> = row.get(0)?;
            if latest.is_some() && id != latest {
                break;
            }
            latest = id;
            let reason: Option<String> = row.get(1)?;
            if reason.is_some()
                || row.get::<_, Option<String>>(2)?.as_deref() == Some("message_start")
            {
                return Ok(reason);
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{ClaudeParser, CodexParser};
    use serde_json::json;

    #[test]
    fn old_acknowledged_endings_recover_once_and_replay_through_existing_cursors() -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        for harness in [HarnessId::ClaudeCode, HarnessId::Codex] {
            let chat = repo.create_session(project)?;
            repo.selection(chat, harness, "chosen".into(), ReasoningLevel::Default)?;
            let run = repo.prepare(chat, "go")?.run_id;
            let mut claude = ClaudeParser::default();
            let mut codex = CodexParser::default();
            let (frames, state, error, expected) = if harness == HarnessId::ClaudeCode {
                (
                    vec![
                        json!({"type":"stream_event","session_id":"root","event":{"type":"message_start","message":{"id":"reply"}}}),
                        json!({"type":"stream_event","session_id":"root","event":{"type":"message_delta","delta":{"stop_reason":"refusal"}}}),
                        json!({"type":"result","session_id":"root","subtype":"success","result":"partial"}),
                    ],
                    RunState::Completed,
                    None,
                    TurnEndReason::Refusal,
                )
            } else {
                (
                    vec![
                        json!({"method":"turn/completed","params":{"threadId":"root","turn":{"status":"failed",
                    "error":{"message":"Payment declined","codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":402}}}}}}),
                    ],
                    RunState::Failed,
                    Some("Payment declined".into()),
                    TurnEndReason::OutOfCredit,
                )
            };
            repo.apply(run, &AgentEvent::SessionReady("root".into()))?;
            for frame in frames {
                let events = if harness == HarnessId::Codex {
                    codex.parse(&frame)
                } else {
                    claude.parse(&frame)
                };
                for event in events {
                    if !matches!(&event, AgentEvent::Normalized(e) if matches!(e.change, Change::TurnEnd(_)))
                    {
                        repo.apply(run, &event)?;
                    }
                }
            }
            // A late, unrelated native frame was journaled but never acknowledged.
            repo.apply(run, &AgentEvent::Protocol(ProtocolEvent::codex(&json!({"method":"turn/completed","params":{"threadId":"child","turn":{"status":"interrupted"}}}))))?;
            repo.apply(run, &AgentEvent::Finished { state, error })?;
            let mut snapshot = repo.session_view(chat)?;
            assert_eq!(snapshot.runs[0].view.end_reason(), None);
            let count = || {
                repo.db.query_row(
                    "SELECT count(*) FROM events WHERE run_id=?",
                    [run.to_string()],
                    |r| r.get::<_, i64>(0),
                )
            };
            let before = count()?;
            repo.db
                .execute("DELETE FROM preferences WHERE key=?", [VERSION])?;
            repo.restore_turn_endings()?;
            let repaired = repo.session_view(chat)?;
            assert_eq!(repaired.runs[0].view.end_reason(), Some(expected));
            assert_eq!(repaired.runs[0].requested_model, "chosen");
            for change in repo.session_changes(snapshot.cursor, 100)?.changes {
                snapshot.apply(&change)?;
            }
            assert_eq!(repaired, snapshot);
            repo.restore_turn_endings()?;
            assert_eq!(repaired, repo.session_view(chat)?);
            assert_eq!(before, count()?);
        }
        Ok(())
    }
}
