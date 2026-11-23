use super::*;
use crate::{harness::model::ViewState, session::CacheReceipt};

const CACHE_CATALOG_VERSION: &str = "sidebar-prompt-cache-v1";

impl Repository {
    /// Index pre-existing measurements once, without loading transcript bodies
    /// into the application, adding timeline events, or refreshing any timestamp.
    pub(super) fn restore_prompt_caches(&self) -> Result<()> {
        let tx = self.immediate()?;
        if self.get_preference(CACHE_CATALOG_VERSION)?.is_some() {
            return Ok(());
        }
        let mut candidates = self.db.prepare(
            "SELECT DISTINCT r.session_id FROM view_runs v JOIN runs r ON r.id=v.run_id
             WHERE v.payload -> '$.prompt_cache' IS NOT NULL",
        )?;
        let mut runs = self.db.prepare(
            "SELECT r.harness,r.model,json_object(
                'remote_session_id',v.payload -> '$.remote_session_id',
                'model',v.payload -> '$.model','provider',v.payload -> '$.provider',
                'prompt_cache',v.payload -> '$.prompt_cache')
             FROM runs r JOIN view_runs v ON v.run_id=r.id
             LEFT JOIN run_origins o ON o.run_id=r.id
             WHERE r.session_id=?1 AND COALESCE(o.source_run_id,r.id)=r.id ORDER BY r.rowid",
        )?;
        for id in candidates.query_map([], |r| r.get::<_, String>(0))? {
            let id = id?;
            let mut chat = self.session(id.parse()?)?;
            let mut receipt = None;
            let mut rows = runs.query([&id])?;
            while let Some(row) = rows.next()? {
                let view: ViewState = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
                CacheReceipt::apply(
                    &mut receipt,
                    HarnessId::new(row.get_ref(0)?.as_str()?)?,
                    row.get_ref(1)?.as_str()?,
                    &view,
                );
            }
            chat.cache_receipt = receipt;
            self.put_session(&chat)?;
        }
        self.preference(CACHE_CATALOG_VERSION, "true")?;
        Ok(tx.commit()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{
        cache::{MINUTE, PromptCache},
        model::{Change, NormalizedEvent, Scope},
    };

    fn observe(repo: &Repository, run: Uuid, scope: Scope, change: Change) -> Result<()> {
        repo.apply(
            run,
            &AgentEvent::Normalized(Box::new(NormalizedEvent { scope, change })),
        )
    }

    #[test]
    fn catalog_restores_bound_requests_without_touching_history_or_selection() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("history.db");
        let repo = Repository::open(&path)?;
        let project = repo.add_project(tmp.path().into())?;
        let id = repo.create_session(project)?;
        repo.selection(
            id,
            HarnessId::ClaudeCode,
            "default".into(),
            ReasoningLevel::Default,
        )?;
        let settle = AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        };
        let first = PromptCache {
            requested_ms: 750,
            ttl_ms: Some(60 * MINUTE),
            estimated_ttl_ms: None,
        };
        let latest = PromptCache {
            requested_ms: 1240,
            ttl_ms: None,
            estimated_ttl_ms: None,
        };
        for request in [first, latest] {
            let run = repo.prepare(id, "hello")?.run_id;
            repo.apply(run, &AgentEvent::SessionReady("native-a".into()))?;
            observe(&repo, run, Scope::default(), Change::PromptCache(request))?;
            observe(
                &repo,
                run,
                Scope {
                    parent_tool_use_id: Some("child".into()),
                    ..Default::default()
                },
                Change::PromptCache(PromptCache {
                    requested_ms: 99999,
                    ..first
                }),
            )?;
            repo.apply(run, &settle)?;
        }
        // A local-only turn and reading a different session leave the clock intact.
        let command = repo.prepare(id, "/help")?.run_id;
        repo.apply(command, &AgentEvent::SessionReady("native-a".into()))?;
        repo.apply(command, &settle)?;
        let fork = repo.fork_session_through(id, command)?;
        let other = repo.create_session(project)?;
        let expected = Some(PromptCache {
            requested_ms: latest.requested_ms,
            ..first
        });
        let check = |repo: &Repository| -> Result<()> {
            let catalog = repo.snapshot()?;
            assert_eq!(catalog.active_session, Some(other));
            for session in &catalog.sessions {
                let want = if session.id == id { expected } else { None };
                assert_eq!(session.prompt_cache(), want);
                assert_eq!(
                    repo.session_view(session.id)?.cache_expiry(session),
                    want.and_then(PromptCache::expiry)
                );
            }
            Ok(())
        };
        check(&repo)?;
        let stamp = repo.session(id)?.updated_ms;
        let cursor = repo.session_view(id)?.cursor;
        // Simulate the on-disk format from before the sidebar projection existed.
        repo.db.execute(
            "UPDATE sessions SET payload=json_remove(payload,'$.cache_receipt')",
            [],
        )?;
        repo.db.execute(
            "DELETE FROM preferences WHERE key=?1",
            [CACHE_CATALOG_VERSION],
        )?;
        drop(repo);
        let repo = Repository::open(&path)?;
        check(&repo)?;
        check(&Repository::open_reader(&path)?)?;
        assert_eq!(repo.session(id)?.updated_ms, stamp);
        assert_eq!(repo.session_view(id)?.cursor, cursor);
        assert!(repo.session(fork)?.cache_receipt.is_none());

        repo.selection(
            id,
            HarnessId::ClaudeCode,
            "different".into(),
            ReasoningLevel::Default,
        )?;
        assert!(repo.session(id)?.prompt_cache().is_none());
        let run = repo.prepare(id, "new model")?.run_id;
        repo.apply(run, &settle)?;
        repo.selection(
            id,
            HarnessId::ClaudeCode,
            "default".into(),
            ReasoningLevel::Default,
        )?;
        assert!(repo.session(id)?.prompt_cache().is_none());
        Ok(())
    }
}
