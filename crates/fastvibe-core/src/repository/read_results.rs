//! Restore file excerpts from their original tool-result frames without changing
//! the position of a step, a journal record, or an existing change cursor.
use super::*;
use crate::harness::{
    ToolStatus,
    model::{Change, NormalizedEvent, Scope, Scoped, ToolView},
    projection::ReadResult,
};
use std::collections::{HashMap, HashSet};

const VERSION: &str = "read_result_excerpts_v1";

impl Repository {
    pub(super) fn restore_read_results(&self) -> Result<()> {
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let tx = self.immediate()?;
        // Another connection may have completed the migration while we waited.
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let mut runs = self.db.prepare(
            "SELECT DISTINCT run_id FROM events WHERE payload ->> '$.Protocol.name' = 'user'
             AND payload ->> '$.Protocol.payload.tool_use_result.type' = 'text'
             AND json_type(payload,'$.Protocol.payload.tool_use_result.file.content') = 'text'",
        )?;
        for run in runs.query_map([], |row| row.get::<_, String>(0))? {
            self.repair_read_results(&run?)?;
        }
        self.preference(VERSION, "true")?;
        tx.commit()?;
        Ok(())
    }

    fn repair_read_results(&self, run: &str) -> Result<()> {
        let mut reads = HashMap::<String, Vec<(Scope, ReadResult)>>::new();
        let mut frames = self.db.prepare(
            "SELECT payload FROM events WHERE run_id=? AND payload ->> '$.Protocol.name'='user'
             AND payload ->> '$.Protocol.payload.tool_use_result.type'='text'",
        )?;
        for row in frames.query_map([run], |row| row.get::<_, String>(0))? {
            if let AgentEvent::Protocol(frame) = serde_json::from_str(&row?)?
                && frame.harness == HarnessId::ClaudeCode
                && let Some(read) = ReadResult::from_frame(&frame.payload)
            {
                reads
                    .entry(read.id.clone())
                    .or_default()
                    .push((frame.scope, read));
            }
        }
        if reads.is_empty() {
            return Ok(());
        }
        let Some(raw) = self
            .db
            .query_row(
                "SELECT payload -> '$.tools' FROM view_runs WHERE run_id=?",
                [run],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(());
        };
        let mut tools: Vec<Scoped<ToolView>> = serde_json::from_str(&raw)?;
        let mut seen = HashSet::new();
        let mut changed = false;
        let mut events = self.db.prepare(
            "SELECT seq,payload FROM view_events WHERE run_id=? AND json_type(payload,'$.change.Tool') IS NOT NULL ORDER BY seq DESC"
        )?;
        for row in events.query_map([run], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
            let (seq, raw) = row?;
            let mut e: NormalizedEvent = serde_json::from_str(&raw)?;
            let Change::Tool(tool) = &mut e.change else {
                continue;
            };
            let Some(frames) = reads.get(&tool.id) else {
                continue;
            };
            let Some(index) = tools
                .iter()
                .position(|t| t.value.id == tool.id && t.scope.same_owner(&e.scope))
            else {
                continue;
            };
            let latest = seen.insert(index);
            if tool.status != ToolStatus::Completed {
                continue;
            }
            let mut matches = frames
                .iter()
                .filter(|(s, r)| s == &e.scope && r.matches(tool))
                .map(|(_, r)| r);
            let Some(read) = matches.next() else {
                continue;
            };
            // Some historical frames lack an event id. Change only an unambiguous excerpt.
            if matches.any(|other| other != read) || !read.apply(tool) {
                continue;
            }
            self.db.execute(
                "UPDATE view_events SET payload=?2 WHERE seq=?1",
                params![seq, serde_json::to_string(&e)?],
            )?;
            if latest {
                changed |= read.apply(&mut tools[index].value);
            }
        }
        if changed {
            self.db.execute(
                "UPDATE view_runs SET payload=json_set(payload,'$.tools',json(?2)) WHERE run_id=?1",
                params![run, serde_json::to_string(&tools)?],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{
        model::{ContentBlock, ToolKind},
        protocol::ProtocolEvent,
    };
    use serde_json::json;

    #[test]
    fn historical_read_repairs_preserve_the_journal_cursors_and_unrelated_scopes() -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        let session = repo.create_session(project)?;
        let run = repo.prepare(session, "inspect")?.run_id;
        let mut replay = repo.session_view(session)?;
        let fallback = " 41→let x = 1;\n\n<system-reminder>old helper</system-reminder>";
        for (owner, has_excerpt) in [("root", true), ("other", false)] {
            let mut wire = json!({"type":"user","session_id":owner,"uuid":owner,
                "message":{"content":[{"type":"tool_result","tool_use_id":"same","content":fallback}]}});
            if has_excerpt {
                wire["tool_use_result"] =
                    json!({"type":"text","file":{"startLine":41,"content":"let x = 1;\n"}});
            }
            let frame = ProtocolEvent::claude(&wire);
            let scope = frame.scope.clone();
            repo.apply(run, &AgentEvent::Protocol(frame))?;
            let mut tool = ToolView::new("same".into());
            tool.kind = ToolKind::Read;
            tool.status = ToolStatus::Completed;
            tool.output = vec![ContentBlock::text(fallback)];
            tool.combined_output = Some(fallback.into());
            repo.apply(
                run,
                &AgentEvent::Normalized(Box::new(NormalizedEvent {
                    scope,
                    change: Change::Tool(Box::new(tool)),
                })),
            )?;
        }
        repo.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let old = repo.session_view(session)?;
        let events = || -> Result<Vec<_>> {
            Ok(repo
                .recorded_events(session, 0, i64::MAX, 100)?
                .into_iter()
                .map(|r| (r.sequence, r.event))
                .collect())
        };
        let original = events()?;
        repo.restore_read_results()?;
        let repaired = repo.session_view(session)?;
        assert_eq!(old.cursor, repaired.cursor);
        let tools = &repaired.runs[0].view.tools;
        assert_eq!(
            tools[0].value.output,
            [ContentBlock::text("41\tlet x = 1;")]
        );
        assert!(tools[0].value.combined_output.is_none());
        assert_eq!(tools[1], old.runs[0].view.tools[1]);
        for change in repo.session_changes(replay.cursor, 100)?.changes {
            replay.apply(&change)?;
        }
        assert_eq!(replay, repaired);
        repo.restore_read_results()?;
        assert_eq!(repo.session_view(session)?, repaired);
        assert_eq!(events()?, original);
        Ok(())
    }
}
