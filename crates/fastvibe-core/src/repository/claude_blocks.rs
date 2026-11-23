//! Rekey assistant snapshots that older Claude decoders always assigned to block zero.
//! Native input and the recorded position of other transcript entries stay authoritative.
use super::*;
use crate::harness::{
    ClaudeParser,
    model::{Change, NormalizedEvent, Scope, ViewState},
};
use std::collections::VecDeque;

const VERSION: &str = "claude_block_positions_v1";

#[derive(Default)]
struct Batch {
    name: String,
    old: Vec<(i64, NormalizedEvent)>,
    fresh: Vec<NormalizedEvent>,
}

fn assistant(event: &AgentEvent) -> Option<&NormalizedEvent> {
    match event {
        AgentEvent::Normalized(e) if matches!(&e.change, Change::Message(m) if m.role == Role::Assistant) => {
            Some(e)
        }
        _ => None,
    }
}

impl Repository {
    pub(super) fn restore_claude_blocks(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let runs = tx.prepare(
            "SELECT DISTINCT run_id FROM (
                SELECT run_id FROM events WHERE payload ->> '$.Protocol.name' IN ('assistant','stream_event')
                GROUP BY run_id, payload ->> '$.Protocol.scope.session_id', payload ->> '$.Protocol.scope.agent_id',
                    payload ->> '$.Protocol.scope.parent_tool_use_id',payload ->> '$.Protocol.scope.message_id'
                HAVING max(json_array_length(payload,'$.Protocol.payload.message.content')=1
                    AND payload ->> '$.Protocol.payload.message.content[0].id' IS NULL)
                AND (count(DISTINCT CASE WHEN payload ->> '$.Protocol.name'='assistant' THEN payload ->> '$.Protocol.scope.event_id' END)>1
                    OR max(payload ->> '$.Protocol.payload.event.index')>0))"
        )?.query_map([],|r| r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for run in runs {
            self.repair_claude_run(&run)?;
        }
        self.preference(VERSION, "true")?;
        tx.commit()?;
        Ok(())
    }

    fn repair_claude_run(&self, run: &str) -> Result<()> {
        let mut saved = self.db.prepare(
            "SELECT seq,payload FROM view_events WHERE run_id=? AND
            payload ->> '$.change.Message.role'='assistant' ORDER BY seq",
        )?;
        let mut positions = saved
            .query_map([run], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .map(|r| {
                let (seq, raw) = r?;
                Ok((seq, serde_json::from_str::<NormalizedEvent>(&raw)?))
            })
            .collect::<Result<VecDeque<_>>>()?;
        let mut frames = self.db.prepare("SELECT payload FROM events WHERE run_id=? AND
            (json_type(payload,'$.Protocol') IS NOT NULL OR payload ->> '$.Normalized.change.Message.role'='assistant') ORDER BY seq")?;
        let mut parser = ClaudeParser::default();
        let mut batch = Batch::default();
        let mut edits = Vec::new();
        let mut final_updates = Vec::new();
        let mut corrected_scopes = Vec::new();
        let mut rows = frames.query([run])?;
        while let Some(row) = rows.next()? {
            let event: AgentEvent = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
            if let AgentEvent::Protocol(w) = event {
                batch.collect(&mut corrected_scopes, &mut edits, &mut final_updates);
                batch = Batch {
                    name: w.name,
                    fresh: parser
                        .parse(&w.payload)
                        .iter()
                        .filter_map(assistant)
                        .cloned()
                        .collect(),
                    old: Vec::new(),
                };
            } else if let Some(old) = assistant(&event) {
                // Earlier migrations could add a final phase, but the frame and original
                // block id still identify this occurrence in cursor order.
                let Some((seq, stored)) = positions.pop_front() else {
                    return Ok(());
                };
                if !same_occurrence(&stored, old) {
                    return Ok(());
                }
                batch.old.push((seq, stored));
            }
        }
        batch.collect(&mut corrected_scopes, &mut edits, &mut final_updates);
        if edits.is_empty() {
            return Ok(());
        }
        for (seq, event) in edits {
            if let Some(event) = event {
                self.db.execute(
                    "UPDATE view_events SET payload=?2 WHERE seq=?1",
                    params![seq, serde_json::to_string(&event)?],
                )?;
            } else {
                self.db
                    .execute("DELETE FROM view_events WHERE seq=?1", [seq])?;
            }
        }
        let mut replay = ViewState::default();
        let mut events = self.db.prepare("SELECT payload,message_ms FROM view_events WHERE run_id=? AND
            (json_type(payload,'$.change.Message') IS NOT NULL OR json_type(payload,'$.change.TextDelta') IS NOT NULL
            OR json_type(payload,'$.change.Settled') IS NOT NULL) ORDER BY seq")?;
        for event in events.query_map([run], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
        })? {
            let (payload, stamp) = event?;
            replay.apply_recorded(
                &serde_json::from_str(&payload)?,
                stamp.and_then(|v| v.try_into().ok()),
            );
        }
        self.db.execute(
            "UPDATE view_runs SET payload=json_set(payload,'$.messages',json(?2),'$.message_times',json(?3)) WHERE run_id=?1",
            params![run, serde_json::to_string(&replay.messages)?, serde_json::to_string(&replay.message_times)?],
        )?;
        let session: String =
            self.db
                .query_row("SELECT session_id FROM runs WHERE id=?", [run], |r| {
                    r.get(0)
                })?;
        for event in final_updates {
            // A single old result slot can now confirm several existing text blocks.
            // Append only missing final phases; their first-seen positions stay intact.
            let Change::Message(m) = &event.change else {
                continue;
            };
            if replay.messages.iter().any(|old| {
                old.scope.same_owner(&event.scope)
                    && old.value.id == m.id
                    && old.value.blocks == m.blocks
                    && old.value.phase != m.phase
            }) {
                self.record_view(run.parse()?, session.parse()?, &event)?;
                replay.apply(&event);
            }
        }
        Ok(())
    }
}

fn same_occurrence(stored: &NormalizedEvent, logged: &NormalizedEvent) -> bool {
    stored.scope == logged.scope
        && matches!((&stored.change,&logged.change),
        (Change::Message(a),Change::Message(b)) if a.id==b.id && a.blocks==b.blocks)
}

impl Batch {
    fn collect(
        &mut self,
        corrected: &mut Vec<Scope>,
        edits: &mut Vec<(i64, Option<NormalizedEvent>)>,
        finals: &mut Vec<NormalizedEvent>,
    ) {
        if self.name == "assistant" {
            let ([(seq, old)], [new]) = (self.old.as_slice(), self.fresh.as_slice()) else {
                return;
            };
            let (Change::Message(a), Change::Message(b)) = (&old.change, &new.change) else {
                return;
            };
            if old.scope == new.scope
                && a.id != b.id
                && old
                    .scope
                    .message_id
                    .as_ref()
                    .is_some_and(|id| a.id == format!("{id}-0"))
            {
                if !corrected.iter().any(|s| s.same_owner(&old.scope)) {
                    corrected.push(old.scope.clone());
                }
                edits.push((*seq, Some(new.clone())));
            }
        } else if self.name == "result"
            && self
                .old
                .iter()
                .map(|(_, e)| e)
                .chain(&self.fresh)
                .any(|e| corrected.iter().any(|s| s.same_owner(&e.scope)))
        {
            let mut fresh = self.fresh.drain(..);
            for (seq, old) in self.old.drain(..) {
                let new = fresh.next();
                if new.as_ref() != Some(&old) {
                    edits.push((seq, new));
                }
            }
            finals.extend(fresh);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::model::{ContentBlock, MessagePhase};
    use serde_json::json;

    #[test]
    fn old_single_block_snapshots_and_result_echo_recover_from_native_frames() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("blocks.db");
        let repo = Repository::open(&path)?;
        let project = repo.add_project(dir.path().into())?;
        let session = repo.create_session(project)?;
        repo.selection(
            session,
            HarnessId::ClaudeCode,
            "default".into(),
            ReasoningLevel::Default,
        )?;
        let run = repo.prepare(session, "hello")?.run_id;
        let mut replay = repo.session_view(session)?;
        let frames = [
            json!({"type":"assistant","session_id":"root","uuid":"thought","message":{"id":"m","content":[{"type":"thinking","thinking":"Look"}]}}),
            json!({"type":"assistant","session_id":"root","uuid":"first","message":{"id":"m","content":[{"type":"text","text":"First"}]}}),
            json!({"type":"assistant","session_id":"root","uuid":"second","message":{"id":"m","content":[{"type":"text","text":"Second"}]}}),
            json!({"type":"result","session_id":"root","uuid":"end","subtype":"success","result":"First\nSecond"}),
        ];
        for frame in frames {
            // The older adapter numbered each of these snapshots from zero and
            // emitted a separate result entry because only the last block remained.
            for event in ClaudeParser::default().parse(&frame) {
                repo.apply(run, &event)?;
            }
        }
        repo.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        assert!(
            repo.session_view(session)?.runs[0]
                .view
                .messages
                .iter()
                .any(|m| m.value.id == "result-text")
        );
        repo.db
            .execute("DELETE FROM preferences WHERE key=?", [VERSION])?;
        drop(repo);
        let repo = Repository::open(&path)?;
        let snapshot = repo.session_view(session)?;
        let visible: Vec<_> = snapshot.runs[0]
            .view
            .messages
            .iter()
            .filter(|m| m.value.role == Role::Assistant)
            .map(|m| &m.value)
            .collect();
        assert_eq!(
            visible.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["m-0", "m-1", "m-2"]
        );
        assert!(
            matches!(visible[0].blocks.as_slice(),[ContentBlock::Thinking{text,..}] if text=="Look")
        );
        for (m, text) in visible[1..].iter().zip(["First", "Second"]) {
            assert_eq!(m.blocks, [ContentBlock::text(text)]);
            assert_eq!(m.phase, Some(MessagePhase::FinalAnswer));
        }
        for change in repo.session_changes(replay.cursor, 100)?.changes {
            replay.apply(&change)?;
        }
        assert_eq!(replay, snapshot);
        repo.restore_claude_blocks()?;
        assert_eq!(repo.session_view(session)?, snapshot);
        Ok(())
    }
}
