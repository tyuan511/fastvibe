//! Repair assistant snapshots saved before Codex item and turn completions were reconciled.
use super::*;
use crate::harness::{
    CodexParser,
    model::{Change, ContentBlock, NormalizedEvent, ViewState},
};

const VERSION: &str = "codex_reply_snapshots_v1";

impl Repository {
    pub(super) fn restore_reply_snapshots(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }

        // Limit replay to Codex runs with an empty saved reply or richer text in the
        // terminal frame. A copied run has its own journal, independent of the original.
        let mut candidates = tx.prepare(
            "SELECT v.run_id,CAST(m.key AS INTEGER) FROM view_runs v JOIN runs r ON r.id=v.run_id
             CROSS JOIN json_each(v.payload,'$.messages') m
             WHERE r.harness='codex' AND m.value ->> '$.value.role'='assistant'
               AND m.value ->> '$.value.blocks[0].Text.text'=''
             UNION
             SELECT e.run_id,CAST(m.key AS INTEGER) FROM events e JOIN view_runs v ON v.run_id=e.run_id
             CROSS JOIN json_each(e.payload,'$.Protocol.payload.params.turn.items') i
             CROSS JOIN json_each(v.payload,'$.messages') m
             WHERE e.payload ->> '$.Protocol.name'='turn/completed'
               AND e.payload ->> '$.Protocol.harness'='codex' AND i.value ->> '$.type'='agentMessage'
               AND i.value ->> '$.id'=m.value ->> '$.value.id'
               AND coalesce(e.payload ->> '$.Protocol.scope.session_id','')=coalesce(m.value ->> '$.scope.session_id','')
               AND (coalesce(i.value ->> '$.text','') NOT IN ('',m.value ->> '$.value.blocks[0].Text.text')
                    OR (i.value ->> '$.phase' IN ('commentary','partial_answer','final_answer')
                        AND i.value ->> '$.phase' IS NOT m.value ->> '$.value.phase')
                    OR json_type(i.value,'$.memoryCitation.entries')='array')"
        )?;
        let mut runs = std::collections::BTreeMap::<String, Vec<usize>>::new();
        for row in
            candidates.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        {
            let (run, index) = row?;
            runs.entry(run).or_default().push(usize::try_from(index)?);
        }
        drop(candidates);
        for (run, indices) in runs {
            self.restore_run_replies(&run, &indices)?;
        }
        self.preference(VERSION, "true")?;
        tx.commit()?;
        Ok(())
    }

    fn restore_run_replies(&self, run: &str, indices: &[usize]) -> Result<()> {
        let mut frames = self.db.prepare(
            "SELECT payload -> '$.Protocol.payload' FROM events WHERE run_id=?1
             AND payload ->> '$.Protocol.harness'='codex' AND
             (payload ->> '$.Protocol.name' IN ('item/agentMessage/delta','turn/completed')
              OR (payload ->> '$.Protocol.name' IN ('item/started','item/completed')
                  AND payload ->> '$.Protocol.payload.params.item.type'='agentMessage'))
             ORDER BY seq",
        )?;
        let mut parser = CodexParser::default();
        let mut recovered = ViewState::default();
        for raw in frames.query_map([run], |r| r.get::<_, String>(0))? {
            let mut frame: serde_json::Value = serde_json::from_str(&raw?)?;
            if let Some(items) = frame
                .pointer_mut("/params/turn/items")
                .and_then(|v| v.as_array_mut())
            {
                items.retain(|item| item["type"] == "agentMessage");
            }
            for event in parser.parse(&frame) {
                if let AgentEvent::Normalized(e) = event
                    && matches!(e.change, Change::TextDelta { .. } | Change::Message(_))
                {
                    recovered.apply(&e);
                }
            }
        }
        if recovered.messages.is_empty() {
            return Ok(());
        }
        let (session,raw): (String,String) = self.db.query_row(
            "SELECT r.session_id,v.payload FROM runs r JOIN view_runs v ON v.run_id=r.id WHERE r.id=?",
            [run], |r| Ok((r.get(0)?,r.get(1)?)))?;
        let saved: ViewState = serde_json::from_str(&raw)?;
        for &index in indices {
            let Some(old) = saved.messages.get(index) else {
                continue;
            };
            let Some(item) = recovered
                .messages
                .iter()
                .find(|m| m.scope.same_owner(&old.scope) && m.value.id == old.value.id)
            else {
                continue;
            };
            let ([ContentBlock::Text { .. }], [ContentBlock::Text { text, .. }]) =
                (old.value.blocks.as_slice(), item.value.blocks.as_slice())
            else {
                continue;
            };
            if old.value.role != Role::Assistant || text.is_empty() {
                continue;
            }
            let mut next = old.value.clone();
            next.blocks.clone_from(&item.value.blocks);
            next.phase = item.value.phase.or(next.phase);
            if old.value == next {
                continue;
            }
            // Keep message keys, original event cursors and read receipts intact. A corrective
            // upsert gives readers following a cursor the same reply as a fresh snapshot.
            if item.scope.is_root(saved.remote_session_id.as_deref()) {
                self.db.execute(
                    "UPDATE messages SET payload=json_set(payload,'$.content',?3)
                    WHERE run_id=?1 AND remote_key=?2 AND payload ->> '$.role'='assistant'",
                    params![run, next.id, text],
                )?;
            }
            self.record_view(
                run.parse()?,
                session.parse()?,
                &NormalizedEvent {
                    scope: old.scope.clone(),
                    change: Change::Message(next),
                },
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{
        model::{MessagePhase, MessageView, Scope},
        protocol::ProtocolEvent,
    };
    use serde_json::json;

    #[test]
    fn repairs_old_blank_and_incomplete_replies_in_place_and_once() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("state.db");
        let db = Repository::open(&path)?;
        let project = db.add_project(dir.path().to_owned())?;
        let id = db.create_session(project)?;
        let run = db.prepare(id, "hello")?.run_id;
        db.apply(run, &AgentEvent::SessionReady("thread".into()))?;
        let scope = |item: &str| Scope {
            session_id: Some("thread".into()),
            item_id: Some(item.into()),
            ..Default::default()
        };
        let record = |name: &str, params| {
            db.apply(
                run,
                &AgentEvent::Protocol(ProtocolEvent::codex(
                    &json!({"method":name,"params":params}),
                )),
            )
        };
        for (item, delta, stale) in [("blank", "Hi!", ""), ("short", "Here", "Here")] {
            record(
                "item/agentMessage/delta",
                json!({"threadId":"thread","itemId":item,"delta":delta}),
            )?;
            db.apply(
                run,
                &AgentEvent::Normalized(Box::new(NormalizedEvent {
                    scope: scope(item),
                    change: Change::TextDelta {
                        id: item.into(),
                        role: Role::Assistant,
                        kind: ContentKind::Text,
                        text: delta.into(),
                    },
                })),
            )?;
            record(
                "item/completed",
                json!({"threadId":"thread","item":{"id":item,"type":"agentMessage","text":stale}}),
            )?;
            db.apply(
                run,
                &AgentEvent::Normalized(Box::new(NormalizedEvent {
                    scope: scope(item),
                    change: Change::Message(MessageView {
                        phase: None,
                        id: item.into(),
                        role: Role::Assistant,
                        blocks: vec![ContentBlock::text(stale)],
                        state: RunState::Completed,
                        final_: true,
                    }),
                })),
            )?;
        }
        record(
            "turn/completed",
            json!({"threadId":"thread","turn":{"id":"t","items":[
                {"id":"short","type":"agentMessage","text":"Here is the answer.","phase":"final_answer"}
            ]}}),
        )?;
        db.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let fork = db.fork_session_through(id, run)?;
        let before = db.recorded_events(id, 0, i64::MAX, 100)?.len();
        let mut old = db.session_view(id)?;
        let updated = db.session(id)?.updated_ms;
        assert!(db.session(id)?.unread);
        db.db
            .execute("DELETE FROM preferences WHERE key=?", [VERSION])?;
        drop(db);

        let db = Repository::open(&path)?;
        for chat in [id, fork] {
            let rows = db.session_view(chat)?;
            let messages = &rows.runs[0].view.messages;
            assert_eq!(messages.len(), 3);
            assert_eq!(messages[1].value.blocks, vec![ContentBlock::text("Hi!")]);
            assert_eq!(
                messages[2].value.blocks,
                vec![ContentBlock::text("Here is the answer.")]
            );
            assert_eq!(messages[2].value.phase, Some(MessagePhase::FinalAnswer));
            let text: Vec<_> = db.messages(chat)?.into_iter().map(|m| m.content).collect();
            assert_eq!(text, ["hello", "Hi!", "Here is the answer."]);
        }
        for change in db.session_changes(old.cursor, 100)?.changes {
            old.apply(&change)?;
        }
        assert_eq!(old, db.session_view(id)?);
        assert_eq!(db.recorded_events(id, 0, i64::MAX, 100)?.len(), before);
        assert_eq!(db.session(id)?.updated_ms, updated);
        assert!(db.session(id)?.unread);
        assert!(!db.session(fork)?.unread);
        drop(db);
        assert_eq!(Repository::open(path)?.session_view(id)?, old);
        Ok(())
    }
}
