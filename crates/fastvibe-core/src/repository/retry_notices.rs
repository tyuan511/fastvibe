//! Repair old warning rows only when the original native event identifies an automatic retry.
use super::*;
use crate::harness::{
    ClaudeParser, CodexParser, NoticeLevel,
    model::{Change, NormalizedEvent, ViewState},
    protocol::ProtocolEvent,
};

const VERSION: &str = "retry_notice_version_1";

impl Repository {
    pub(super) fn restore_retry_notices(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM preferences WHERE key=?)",
            [VERSION],
            |r| r.get::<_, bool>(0),
        )? {
            let mut runs = tx.prepare(
                "SELECT DISTINCT run_id FROM view_events
                WHERE payload ->> '$.change.Notice.level' = 'warning'
                AND payload ->> '$.change.Notice.retry' IS NULL
                AND (payload ->> '$.change.Notice.text' = '正在重试'
                  OR payload ->> '$.change.Notice.text' LIKE '正在重试 · %')",
            )?;
            for run in runs.query_map([], |r| r.get::<_, String>(0))? {
                self.restore_run_retries(&run?)?;
            }
            self.preference(VERSION, "true")?;
        }
        tx.commit()?;
        Ok(())
    }

    fn restore_run_retries(&self, run: &str) -> Result<()> {
        // Include ordinary warnings with identical words in both ordered lists. Only a
        // notice directly following its native retry envelope is eligible for replacement.
        let mut journal = self.db.prepare("SELECT
            coalesce(e.payload ->> '$.Notice.text', e.payload ->> '$.Normalized.change.Notice.text') AS old_text,
            (SELECT CASE WHEN p.payload ->> '$.Protocol.name' IN ('error','system/api_retry')
                THEN p.payload -> '$.Protocol' END FROM events p
                WHERE p.run_id=e.run_id AND p.seq<e.seq ORDER BY p.seq DESC LIMIT 1)
            FROM events e WHERE e.run_id=? AND
                coalesce(e.payload ->> '$.Notice.level',e.payload ->> '$.Normalized.change.Notice.level')='warning'
                AND coalesce(e.payload ->> '$.Notice.retry',e.payload ->> '$.Normalized.change.Notice.retry') IS NULL
                AND (old_text='正在重试' OR old_text LIKE '正在重试 · %') ORDER BY e.seq")?;
        let journal = journal
            .query_map([run], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut rows = self.db.prepare("SELECT seq,payload FROM view_events WHERE run_id=?
            AND payload ->> '$.change.Notice.level'='warning' AND payload ->> '$.change.Notice.retry' IS NULL
            AND (payload ->> '$.change.Notice.text'='正在重试' OR payload ->> '$.change.Notice.text' LIKE '正在重试 · %')
            ORDER BY seq")?;
        let rows = rows
            .query_map([run], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.len() != journal.len() {
            return Ok(());
        }
        let mut updates = Vec::new();
        for ((seq, data), (old_text, wire)) in rows.into_iter().zip(journal) {
            let mut event: NormalizedEvent = serde_json::from_str(&data)?;
            let Change::Notice { text, .. } = &event.change else {
                continue;
            };
            if *text != old_text {
                return Ok(());
            }
            let Some(wire) = wire else { continue };
            let wire: ProtocolEvent = serde_json::from_str(&wire)?;
            let parsed = match wire.harness {
                HarnessId::Codex => CodexParser::default().parse(&wire.payload),
                HarnessId::ClaudeCode => ClaudeParser::default().parse(&wire.payload),
                _ => continue,
            };
            for item in parsed {
                if let Some(parsed) = crate::harness::projection::lifecycle(&item)
                    && let Change::Notice {
                        level: NoticeLevel::Warning,
                        retry: Some(_),
                        text: reason,
                    } = &parsed.change
                    && reason.trim() == old_text.strip_prefix("正在重试 · ").unwrap_or("").trim()
                {
                    event.change = parsed.change;
                    updates.push((seq, serde_json::to_string(&event)?));
                    break;
                }
            }
        }
        if updates.is_empty() {
            return Ok(());
        }
        for (seq, data) in updates {
            self.db.execute(
                "UPDATE view_events SET payload=?2 WHERE seq=?1",
                params![seq, data],
            )?;
        }
        // Preserve cursors and the recorded snapshot's other state, including historical repairs.
        let mut replay = ViewState::default();
        let mut events = self
            .db
            .prepare("SELECT payload FROM view_events WHERE run_id=? ORDER BY seq")?;
        for event in events.query_map([run], |r| r.get::<_, String>(0))? {
            replay.apply(&serde_json::from_str(&event?)?);
        }
        self.db.execute("UPDATE view_runs SET payload=json_set(payload,'$.notices',json(?2),'$.pending_retry',?3)
            WHERE run_id=?1",params![run,serde_json::to_string(&replay.notices)?,replay.pending_retry.map(i64::try_from).transpose()?])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::RetryAttempts;
    use serde_json::json;

    #[test]
    fn old_retry_uses_its_wire_record_even_when_an_ordinary_warning_has_identical_text()
    -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        let session = repo.create_session(project)?;
        let run = repo.prepare(session, "hello")?.run_id;
        let mut replay = repo.session_view(session)?;
        let plain = "正在重试 · timeout";
        for frame in [
            json!({"type":"system","subtype":"notification","level":"warning","message":plain}),
            json!({"type":"system","subtype":"api_retry","attempt":2,"max_retries":5,"error":"timeout"}),
        ] {
            repo.apply(run, &AgentEvent::Protocol(ProtocolEvent::claude(&frame)))?;
            // This is exactly the shape of a previously journaled warning.
            let old: AgentEvent =
                serde_json::from_value(json!({"Notice":{"level":"warning","text":plain}}))?;
            repo.apply(run, &old)?;
        }
        repo.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let before = repo.session_view(session)?;
        let journal = || -> Result<Vec<_>> {
            Ok(repo
                .recorded_events(session, 0, i64::MAX, 32)?
                .into_iter()
                .map(|r| (r.sequence, r.event))
                .collect())
        };
        let original_journal = journal()?;
        repo.db
            .execute("DELETE FROM preferences WHERE key=?", [VERSION])?;
        repo.restore_retry_notices()?;
        let repaired = repo.session_view(session)?;
        let view = &repaired.runs[0].view;
        assert_eq!(repaired.cursor, before.cursor);
        assert_eq!(view.notices.len(), 2);
        assert_eq!(view.notices[0].value.retry, None);
        assert_eq!(view.notices[0].value.text, plain);
        assert_eq!(
            view.notices[1].value.retry,
            Some(RetryAttempts {
                attempt: Some(2),
                max_attempts: Some(5)
            })
        );
        assert_eq!(view.notices[1].value.text, "timeout");
        assert_eq!(view.pending_retry, None);
        for change in repo.session_changes(replay.cursor, 32)?.changes {
            replay.apply(&change)?;
        }
        assert_eq!(replay, repaired);
        repo.restore_retry_notices()?;
        assert_eq!(repo.session_view(session)?, repaired);
        assert_eq!(original_journal, journal()?);
        Ok(())
    }
}
