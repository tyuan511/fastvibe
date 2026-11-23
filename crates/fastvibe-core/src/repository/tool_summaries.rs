//! Recover work labels from Claude's journaled summaries in older conversations.
use super::*;
use crate::harness::{model::ViewState, projection::Projector};

const VERSION: &str = "tool_group_summaries_v1";

impl Repository {
    pub(super) fn restore_tool_summaries(&self) -> Result<()> {
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let tx = self.immediate()?;
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let runs = tx
            .prepare(
                "SELECT v.run_id, r.session_id FROM view_runs v JOIN runs r ON r.id=v.run_id
                 WHERE v.run_id IN (SELECT run_id FROM events
                     WHERE payload ->> '$.Protocol.name'='tool_use_summary')
                 AND NOT EXISTS (SELECT 1 FROM view_events c WHERE c.run_id=v.run_id
                     AND json_type(c.payload,'$.change.ToolSummary') IS NOT NULL)",
            )?
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut frames = tx.prepare(
            "SELECT payload FROM events WHERE run_id=? AND
             payload ->> '$.Protocol.name'='tool_use_summary' ORDER BY seq",
        )?;
        for (run, session) in runs {
            let raw: String = tx.query_row(
                "SELECT payload FROM view_runs WHERE run_id=?",
                [&run],
                |r| r.get(0),
            )?;
            let mut projector = Projector::from_state(serde_json::from_str::<ViewState>(&raw)?);
            let mut updates = Vec::new();
            for frame in frames.query_map([&run], |r| r.get::<_, String>(0))? {
                if let AgentEvent::Protocol(frame) = serde_json::from_str(&frame?)?
                    && frame.harness == HarnessId::ClaudeCode
                {
                    projector.claude_tool_summary(&frame, &mut updates);
                }
            }
            let run = run.parse()?;
            let session = session.parse()?;
            for update in updates {
                if let AgentEvent::Normalized(event) = update {
                    self.record_view(run, session, &event)?;
                }
            }
        }
        self.preference(VERSION, "true")?;
        drop(frames);
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{ClaudeParser, ToolStatus, model::Change};
    use serde_json::json;

    #[test]
    fn tool_summaries_follow_known_calls_and_recover_from_old_history() -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        let session = repo.create_session(project)?;
        let run = repo.prepare(session, "inspect")?.run_id;
        let mut parser = ClaudeParser::default();
        let mut send = |frame| -> Result<()> {
            for event in parser.parse(&frame) {
                repo.apply(run, &event)?;
            }
            Ok(())
        };
        send(json!({"type":"system","subtype":"init","session_id":"root"}))?;
        for (owner, parent, id) in [
            ("root", None, "read"),
            ("root", Some("delegate"), "nested"),
            ("another", None, "read"),
        ] {
            send(
                json!({"type":"assistant","session_id":owner,"parent_tool_use_id":parent,
                "message":{"id":id,"content":[{"type":"tool_use","id":id,"name":"Read",
                "input":{"file_path":"/repo/file.rs"}}]}}),
            )?;
        }

        let summary = json!({"type":"tool_use_summary","session_id":"root",
            "summary":"  Checked the source  ",
            "preceding_tool_use_ids":["read","unknown","nested","read"]});
        let before = repo.session_view(session)?;
        let mut live = before.runs[0].view.clone();
        let mut count = 0;
        for event in parser.parse(&summary) {
            match event {
                AgentEvent::Protocol(_) => repo.apply(run, &event)?,
                AgentEvent::Normalized(event) => {
                    assert!(matches!(event.change, Change::ToolSummary { .. }));
                    live.apply(&event);
                    count += 1;
                }
                _ => unreachable!(),
            }
        }
        assert_eq!(count, 2);

        // Report a completion snapshot without a summary field after the label.
        let mut completed = before.runs[0].view.tools[0].clone();
        completed.value.status = ToolStatus::Completed;
        let completed = crate::harness::model::NormalizedEvent {
            scope: completed.scope,
            change: Change::Tool(Box::new(completed.value)),
        };
        live.apply(&completed);
        repo.apply(run, &AgentEvent::Normalized(Box::new(completed)))?;
        assert_eq!(live.tools.len(), 3);
        assert_eq!(
            live.tools[0].value.group_label.as_deref(),
            Some("Checked the source")
        );
        assert_eq!(
            live.tools[1].value.group_label.as_deref(),
            Some("Checked the source")
        );
        assert_eq!(live.tools[2].value.group_label, None);
        assert_eq!(live.tools[0].value.status, ToolStatus::Completed);

        let mut replay = repo.session_view(session)?;
        assert!(
            replay.runs[0]
                .view
                .tools
                .iter()
                .all(|t| t.value.group_label.is_none())
        );
        repo.db
            .execute("DELETE FROM preferences WHERE key=?", [VERSION])?;
        repo.restore_tool_summaries()?;
        let page = repo.session_changes(replay.cursor, 100)?;
        assert_eq!(page.changes.len(), 2);
        for update in &page.changes {
            assert!(replay.apply(update)?);
        }
        let after = repo.session_view(session)?;
        assert_eq!(replay, after);
        assert_eq!(after.runs[0].view.tools, live.tools);
        repo.restore_tool_summaries()?;
        assert_eq!(repo.session_view(session)?.cursor, after.cursor);
        Ok(())
    }
}
