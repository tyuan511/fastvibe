//! Older projections reused the same two slot IDs for all Codex quota pools.
use super::*;
use crate::harness::{
    limits::codex_windows,
    model::{Change, NormalizedEvent, ViewState},
    protocol::ProtocolEvent,
};

const VERSION: &str = "codex_limit_pools_v1";

impl Repository {
    pub(super) fn restore_limit_pools(&self) -> Result<()> {
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let tx = self.immediate()?;
        if self.get_preference(VERSION)?.is_some() {
            return Ok(());
        }
        let mut q = self.db.prepare(
            "SELECT DISTINCT run_id FROM events WHERE payload ->> '$.Protocol.name'='account/rateLimits/updated'
             AND payload ->> '$.Protocol.payload.params.rateLimits.limitId' NOT IN ('', 'codex')"
        )?;
        for run in q.query_map([], |r| r.get::<_, String>(0))? {
            self.repair_limit_pools(&run?)?;
        }
        self.preference(VERSION, "true")?;
        tx.commit()?;
        Ok(())
    }

    fn repair_limit_pools(&self, run: &str) -> Result<()> {
        // One view change for each normalized rate update, even when the numbers repeat.
        // Only the immediately preceding wire frame can have produced a given journal update.
        let mut journal = self.db.prepare(
            "SELECT e.payload -> '$.Normalized', wire.payload -> '$.Protocol'
             FROM events e LEFT JOIN events wire ON wire.seq=(
                 SELECT seq FROM events WHERE run_id=e.run_id AND seq<e.seq ORDER BY seq DESC LIMIT 1)
                 AND wire.payload ->> '$.Protocol.name'='account/rateLimits/updated'
             WHERE e.run_id=? AND json_type(e.payload,'$.Normalized.change.RateLimits')='array' ORDER BY e.seq"
        )?;
        let mut views = self.db.prepare(
            "SELECT seq,payload FROM view_events WHERE run_id=? AND json_type(payload,'$.change.RateLimits')='array' ORDER BY seq"
        )?;
        let mut saved = views.query([run])?;
        let mut events = journal.query([run])?;
        let mut state = ViewState::default();
        let mut edits = Vec::new();
        while let Some(row) = saved.next()? {
            let Some(original) = events.next()? else {
                return Ok(());
            };
            let mut event: NormalizedEvent = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
            let change: NormalizedEvent = serde_json::from_str(original.get_ref(0)?.as_str()?)?;
            if let Some(raw) = original.get::<_, Option<String>>(1)? {
                let wire: ProtocolEvent = serde_json::from_str(&raw)?;
                let snapshot = &wire.payload["params"]["rateLimits"];
                let windows = codex_windows(snapshot, None);
                if wire.harness == HarnessId::Codex
                    && wire.scope == change.scope
                    && windows.iter().any(|w| w.pool.is_some())
                {
                    let mut legacy = windows.clone();
                    for w in &mut legacy {
                        w.id = w.id.rsplit('/').next().unwrap().to_owned();
                        w.pool = None;
                        w.used_percent = snapshot[&w.id]["usedPercent"].as_f64();
                    }
                    if change.change == Change::RateLimits(legacy) && event == change {
                        event.change = Change::RateLimits(windows);
                        edits.push((row.get::<_, i64>(0)?, serde_json::to_string(&event)?));
                    }
                }
            }
            state.apply(&event);
        }
        if edits.is_empty() || events.next()?.is_some() {
            return Ok(());
        }
        drop(saved);
        for (seq, payload) in edits {
            self.db.execute(
                "UPDATE view_events SET payload=?2 WHERE seq=?1",
                params![seq, payload],
            )?;
        }
        self.db.execute("UPDATE view_runs SET payload=json_set(payload,'$.rate_limits',json(?2)) WHERE run_id=?1",
            params![run, serde_json::to_string(&state.rate_limits)?])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn replay_reconstructs_overlapping_slots_and_keeps_unpaired_changes() -> Result<()> {
        let repo = Repository::memory()?;
        let project = repo.add_project(std::env::temp_dir())?;
        let chat = repo.create_session(project)?;
        let run = repo.prepare(chat, "hi")?.run_id;
        let mut replay = repo.session_view(chat)?;
        for pool in ["codex", "reviews", "extra"] {
            let snapshot =
                json!({"limitId":pool, "primary":{"usedPercent":33,"windowDurationMins":300}});
            let wire = ProtocolEvent::codex(
                &json!({"method":"account/rateLimits/updated","params":{"rateLimits":snapshot}}),
            );
            let scope = wire.scope.clone();
            repo.apply(run, &AgentEvent::Protocol(wire))?;
            let mut windows = codex_windows(&snapshot, None);
            windows[0].id = "primary".into();
            windows[0].pool = None;
            let old_event = AgentEvent::Normalized(Box::new(NormalizedEvent {
                scope,
                change: Change::RateLimits(windows),
            }));
            repo.apply(run, &old_event)?;
            // Same values, but no preceding native packet. This belongs to the default pool.
            if pool == "reviews" {
                repo.apply(run, &old_event)?;
            }
        }
        repo.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        let journal = || {
            repo.recorded_events(chat, 0, i64::MAX, 100).map(|v| {
                v.into_iter()
                    .map(|r| (r.sequence, r.event))
                    .collect::<Vec<_>>()
            })
        };
        let source = journal()?;
        let cursor = repo.session_view(chat)?.cursor;
        repo.restore_limit_pools()?;
        let fixed = repo.session_view(chat)?;
        assert_eq!(fixed.cursor, cursor);
        let mut ids = Vec::new();
        for change in repo.session_changes(replay.cursor, 100)?.changes {
            if let Change::RateLimits(w) = &change.event.change {
                ids.push(w[0].id.clone());
            }
            replay.apply(&change)?;
        }
        assert_eq!(
            ids,
            ["primary", "reviews/primary", "primary", "extra/primary"]
        );
        assert_eq!(replay, fixed);
        assert_eq!(fixed.runs[0].view.rate_limits.len(), 3);
        assert_eq!(journal()?, source);
        repo.restore_limit_pools()?;
        assert_eq!(repo.session_view(chat)?, fixed);
        let fork = repo.fork_session_through(chat, run)?;
        assert_eq!(
            repo.session_view(fork)?.runs[0].view.rate_limits,
            fixed.runs[0].view.rate_limits
        );
        Ok(())
    }
}
