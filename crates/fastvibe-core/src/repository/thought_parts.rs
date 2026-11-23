//! Reconcile derived reasoning rows of older Codex runs. Source events keep their original order.
use super::*;
use crate::harness::{
    model::{Change, ContentBlock, NormalizedEvent, ViewState},
    projection::CodexThoughts,
};

const VERSION: &str = "codex_thought_parts_v1";

impl Repository {
    pub(super) fn restore_codex_thoughts(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let runs = tx.prepare(
            "SELECT v.run_id FROM view_runs v JOIN runs r ON r.id=v.run_id WHERE r.harness='codex'
             AND EXISTS (SELECT 1 FROM json_each(v.payload,'$.messages') m
             WHERE m.value ->> '$.scope.item_id' IS NOT NULL AND
             json_type(m.value,'$.value.blocks[0].Thinking')='object')"
        )?.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for run in runs {
            self.restore_run_thoughts(&run)?;
        }
        self.preference(VERSION, "true")?;
        tx.commit()?;
        Ok(())
    }

    fn restore_run_thoughts(&self, run: &str) -> Result<()> {
        let mut parts = CodexThoughts::default();
        let mut frames = self.db.prepare(
            "SELECT seq,payload FROM view_events WHERE run_id=? AND
             (payload ->> '$.change.TextDelta.kind'='thinking'
              OR json_type(payload,'$.change.Message.blocks[0].Thinking')='object') ORDER BY seq",
        )?;
        let mut events = Vec::new();
        let mut rows = frames.query([run])?;
        while let Some(row) = rows.next()? {
            let seq: i64 = row.get(0)?;
            events.push((
                seq,
                serde_json::from_str::<NormalizedEvent>(row.get_ref(1)?.as_str()?)?,
            ));
        }
        drop(rows);
        drop(frames);

        let mut changed = false;
        let mut remaining = events.as_mut_slice();
        while let Some((_, first)) = remaining.first() {
            let mut n = 1;
            if let Some((mut last, nonempty)) = snapshot_part(first) {
                let mut count = usize::from(nonempty);
                for (_, next) in &remaining[1..] {
                    let Some((index, nonempty)) = snapshot_part(next) else {
                        break;
                    };
                    if index <= last
                        || next.scope.item_id != first.scope.item_id
                        || !next.scope.same_owner(&first.scope)
                    {
                        break;
                    }
                    n += 1;
                    count += usize::from(nonempty);
                    last = index;
                }
                parts.begin_snapshot(&first.scope, count);
            }
            let (frame, rest) = remaining.split_at_mut(n);
            for (seq, event) in frame {
                let original = event.clone();
                if !parts.normalize(event) {
                    self.db
                        .execute("DELETE FROM view_events WHERE seq=?", [*seq])?;
                    changed = true;
                } else if *event != original {
                    self.db.execute(
                        "UPDATE view_events SET payload=? WHERE seq=?",
                        params![serde_json::to_string(event)?, *seq],
                    )?;
                    changed = true;
                }
            }
            remaining = rest;
        }
        if !changed {
            return Ok(());
        }
        let mut history = ViewState::default();
        let mut messages = self.db.prepare(
            "SELECT payload FROM view_events WHERE run_id=? AND
             (json_type(payload,'$.change.Message')='object' OR json_type(payload,'$.change.TextDelta')='object'
             OR json_type(payload,'$.change.Settled')='object') ORDER BY seq"
        )?;
        let mut rows = messages.query([run])?;
        while let Some(row) = rows.next()? {
            history.apply(&serde_json::from_str(row.get_ref(0)?.as_str()?)?);
        }
        self.db.execute(
            "UPDATE view_runs SET payload=json_set(payload,'$.messages',json(?)) WHERE run_id=?",
            params![serde_json::to_string(&history.messages)?, run],
        )?;
        Ok(())
    }
}

fn snapshot_part(event: &NormalizedEvent) -> Option<(u64, bool)> {
    let Change::Message(m) = &event.change else {
        return None;
    };
    let [ContentBlock::Thinking { text, .. }] = m.blocks.as_slice() else {
        return None;
    };
    let index =
        m.id.strip_prefix(event.scope.item_id.as_deref()?)?
            .strip_prefix("-summary-")?
            .parse()
            .ok()?;
    m.final_.then_some((index, !text.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::model::{MessageView, Scope};

    #[test]
    fn previously_overwritten_parts_replay_from_an_old_database_without_touching_the_journal()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("history.db");
        let repo = Repository::open(&path)?;
        let session = repo.create_chat(None)?;
        let run = repo.prepare(session, "think")?.run_id;
        let scope = Scope {
            session_id: Some("thread".into()),
            item_id: Some("thought".into()),
            ..Default::default()
        };
        let mut replay = repo.session_view(session)?;
        for text in ["One", "Two"] {
            for change in [
                Change::Message(MessageView {
                    id: "thought-summary-0".into(),
                    role: Role::Assistant,
                    blocks: vec![ContentBlock::Thinking {
                        text: String::new(),
                        signature: None,
                    }],
                    phase: None,
                    state: RunState::Running,
                    final_: false,
                }),
                Change::TextDelta {
                    id: "thought-summary-0".into(),
                    role: Role::Assistant,
                    kind: ContentKind::Thinking,
                    text: text.into(),
                },
            ] {
                repo.apply(
                    run,
                    &AgentEvent::Normalized(Box::new(NormalizedEvent {
                        scope: scope.clone(),
                        change,
                    })),
                )?;
            }
        }
        repo.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let journal = |db: &Repository| -> Result<Vec<_>> {
            Ok(db
                .recorded_events(session, 0, i64::MAX, 100)?
                .into_iter()
                .map(|r| (r.sequence, r.event))
                .collect())
        };
        let before = journal(&repo)?;
        repo.db
            .execute("DELETE FROM preferences WHERE key=?", [VERSION])?;
        drop(repo);
        let repo = Repository::open(&path)?;
        let snapshot = repo.session_view(session)?;
        let thoughts: Vec<_> = snapshot.runs[0]
            .view
            .messages
            .iter()
            .filter_map(|m| match m.value.blocks.as_slice() {
                [ContentBlock::Thinking { text, .. }] => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(thoughts, ["One", "Two"]);
        assert_eq!(before, journal(&repo)?);
        for step in repo.session_changes(replay.cursor, 100)?.changes {
            replay.apply(&step)?;
        }
        assert_eq!(replay, snapshot);
        repo.restore_codex_thoughts()?;
        assert_eq!(snapshot, repo.session_view(session)?);
        Ok(())
    }
}
