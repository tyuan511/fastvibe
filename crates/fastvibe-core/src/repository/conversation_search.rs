//! Derived search documents. The live transcript remains authoritative.
use super::*;
use crate::harness::model::NormalizedEvent;
use rusqlite::types::Value;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS conversation_index_runs (
    run_id TEXT PRIMARY KEY REFERENCES view_runs(run_id) ON DELETE CASCADE,
    revision BLOB NOT NULL, indexed_revision BLOB
);
CREATE INDEX IF NOT EXISTS pending_conversation_index ON conversation_index_runs(run_id)
    WHERE indexed_revision IS NOT revision;
CREATE TABLE IF NOT EXISTS conversation_index (
    id INTEGER PRIMARY KEY, run_id TEXT NOT NULL REFERENCES conversation_index_runs(run_id) ON DELETE CASCADE,
    position INTEGER NOT NULL, anchor TEXT NOT NULL, body TEXT NOT NULL, folded TEXT NOT NULL,
    UNIQUE(run_id, position)
);
CREATE VIRTUAL TABLE IF NOT EXISTS conversation_index_fts USING fts5(
    folded, content='conversation_index', content_rowid='id', tokenize='trigram'
);
CREATE TRIGGER IF NOT EXISTS conversation_index_insert AFTER INSERT ON conversation_index BEGIN
    INSERT INTO conversation_index_fts(rowid, folded) VALUES (new.id, new.folded);
END;
CREATE TRIGGER IF NOT EXISTS conversation_index_delete AFTER DELETE ON conversation_index BEGIN
    INSERT INTO conversation_index_fts(conversation_index_fts, rowid, folded)
        VALUES ('delete', old.id, old.folded);
END;
CREATE TRIGGER IF NOT EXISTS conversation_run_insert AFTER INSERT ON view_runs BEGIN
    INSERT INTO conversation_index_runs(run_id, revision) VALUES (new.run_id, randomblob(16));
END;
CREATE TRIGGER IF NOT EXISTS conversation_run_update AFTER UPDATE OF payload ON view_runs
WHEN old.payload <> new.payload BEGIN
    UPDATE conversation_index_runs SET revision=randomblob(16) WHERE run_id=new.run_id;
END;
CREATE TRIGGER IF NOT EXISTS conversation_event_update AFTER UPDATE OF payload ON view_events
WHEN old.payload <> new.payload BEGIN
    UPDATE conversation_index_runs SET revision=randomblob(16) WHERE run_id=new.run_id;
END;
CREATE TRIGGER IF NOT EXISTS conversation_event_delete AFTER DELETE ON view_events BEGIN
    UPDATE conversation_index_runs SET revision=randomblob(16) WHERE run_id=old.run_id;
END;
INSERT OR IGNORE INTO conversation_index_runs(run_id, revision)
    SELECT run_id, randomblob(16) FROM view_runs;
";

/// Bump when the projected text or serialized message anchor changes.
const PROJECTION_VERSION: &str = "1";

pub(super) fn initialize(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    let version: Option<String> = tx
        .query_row(
            "SELECT value FROM preferences WHERE key='conversation_search_projection'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if version.as_deref() != Some(PROJECTION_VERSION) {
        tx.execute(
            "UPDATE conversation_index_runs SET indexed_revision=NULL",
            [],
        )?;
        tx.execute(
            "INSERT INTO preferences(key,value) VALUES ('conversation_search_projection',?)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [PROJECTION_VERSION],
        )?;
    }
    Ok(())
}

#[derive(Debug)]
pub struct ConversationSource {
    pub run_id: Uuid,
    pub session_id: Uuid,
    revision: Vec<u8>,
}

pub struct ConversationRun {
    pub view: RunView,
    pub events: Vec<NormalizedEvent>,
}

/// The view supplies the original text, its folded form and a stable message anchor.
pub struct ConversationDocument {
    pub anchor: String,
    pub body: String,
    pub folded: String,
}

pub struct ConversationMatch {
    pub session_id: Uuid,
    pub anchor: String,
    pub body: String,
    pub count: usize,
}

impl Repository {
    pub fn pending_conversation_sources(&self) -> Result<Vec<ConversationSource>> {
        let mut query = self.db.prepare(
            "SELECT r.id, r.session_id, i.revision FROM conversation_index_runs i
             JOIN runs r ON r.id=i.run_id
             JOIN sessions s ON s.id=r.session_id JOIN projects p ON p.id=s.project_id
             WHERE i.indexed_revision IS NOT i.revision
               AND coalesce(s.payload ->> '$.archived', 0)=0
               AND coalesce(p.payload ->> '$.archived', 0)=0
             ORDER BY r.rowid DESC",
        )?;
        let mut rows = query.query([])?;
        let mut sources = Vec::new();
        while let Some(row) = rows.next()? {
            sources.push(ConversationSource {
                run_id: row.get::<_, String>(0)?.parse()?,
                session_id: row.get::<_, String>(1)?.parse()?,
                revision: row.get(2)?,
            });
        }
        Ok(sources)
    }

    pub fn conversation_source(
        &self,
        source: &ConversationSource,
    ) -> Result<Option<ConversationRun>> {
        let tx = self.db.unchecked_transaction()?;
        let current: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversation_index_runs WHERE run_id=?1
                           AND revision=?2 AND indexed_revision IS NOT revision)",
            params![source.run_id.to_string(), source.revision],
            |row| row.get(0),
        )?;
        if !current {
            return Ok(None);
        }
        let Some(view) = self
            .read_run_views(source.session_id, Some(source.run_id))?
            .pop()
        else {
            return Ok(None);
        };
        let events = {
            let mut query =
                tx.prepare("SELECT payload FROM view_events WHERE run_id=? ORDER BY seq")?;
            query
                .query_map([source.run_id.to_string()], |row| row.get::<_, String>(0))?
                .map(|row| Ok(serde_json::from_str(&row?)?))
                .collect::<Result<Vec<_>>>()?
        };
        tx.commit()?;
        Ok(Some(ConversationRun { view, events }))
    }

    /// Publish a whole run atomically, only if the source still matches the read snapshot.
    pub fn index_conversation_source(
        &self,
        source: &ConversationSource,
        documents: &[ConversationDocument],
    ) -> Result<bool> {
        let tx = self.immediate()?;
        let run_id = source.run_id.to_string();
        if tx.execute(
            "UPDATE conversation_index_runs SET indexed_revision=revision WHERE run_id=?1
             AND revision=?2 AND indexed_revision IS NOT revision",
            params![run_id, source.revision],
        )? == 0
        {
            return Ok(false);
        }
        tx.execute("DELETE FROM conversation_index WHERE run_id=?", [&run_id])?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO conversation_index(run_id,position,anchor,body,folded) VALUES (?,?,?,?,?)",
            )?;
            for (position, document) in documents.iter().enumerate() {
                insert.execute(params![
                    run_id,
                    i64::try_from(position)?,
                    document.anchor,
                    document.body,
                    document.folded
                ])?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// Find literal folded terms in one message. The latest hit and total count come from one read.
    pub fn search_conversations(&self, words: &[String]) -> Result<Vec<ConversationMatch>> {
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let phrases: Vec<_> = words
            .iter()
            .filter(|word| word.chars().take(3).count() == 3 && !word.contains('\0'))
            .map(|word| format!("\"{}\"", word.replace('"', "\"\"")))
            .collect();
        let mut parameters = vec![Value::Text(serde_json::to_string(words)?)];
        let fts = if phrases.is_empty() {
            ""
        } else {
            parameters.push(Value::Text(phrases.join(" AND ")));
            "AND d.id IN (SELECT rowid FROM conversation_index_fts WHERE conversation_index_fts MATCH ?2)"
        };
        let sql = format!(
            "WITH matched AS (
                SELECT r.session_id, d.anchor, d.body,
                       count(*) OVER (PARTITION BY r.session_id) AS matches,
                       row_number() OVER (PARTITION BY r.session_id ORDER BY r.rowid DESC, d.position DESC) AS rank
                FROM conversation_index d JOIN conversation_index_runs i ON i.run_id=d.run_id
                JOIN runs r ON r.id=d.run_id JOIN sessions s ON s.id=r.session_id
                JOIN projects p ON p.id=s.project_id
                WHERE i.indexed_revision=i.revision
                  AND coalesce(s.payload ->> '$.archived', 0)=0
                  AND coalesce(p.payload ->> '$.archived', 0)=0
                  {fts}
                  AND NOT EXISTS(SELECT 1 FROM json_each(?1) WHERE instr(d.folded, value)=0)
            ) SELECT session_id,anchor,body,matches FROM matched WHERE rank=1",
        );
        let mut query = self.db.prepare(&sql)?;
        let mut rows = query.query(rusqlite::params_from_iter(parameters))?;
        let mut hits = Vec::new();
        while let Some(row) = rows.next()? {
            hits.push(ConversationMatch {
                session_id: row.get::<_, String>(0)?.parse()?,
                anchor: row.get(1)?,
                body: row.get(2)?,
                count: row.get::<_, i64>(3)?.try_into()?,
            });
        }
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(repo: &Repository, words: &[&str]) -> Result<Vec<ConversationMatch>> {
        repo.search_conversations(&words.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
    }

    fn document(anchor: &str, text: &str) -> ConversationDocument {
        ConversationDocument {
            anchor: anchor.into(),
            body: text.into(),
            folded: text.to_lowercase(),
        }
    }

    #[test]
    fn index_is_persistent_literal_and_never_publishes_stale_projections() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("workspace.sqlite");
        let repo = Repository::open(&path)?;
        let project = repo.add_project(directory.path().to_path_buf())?;
        let chat = repo.create_session(project)?;
        let run = repo.prepare(chat, "first")?.run_id;
        let prior = repo.pending_conversation_sources()?.pop().unwrap();
        assert_eq!(prior.run_id, run);
        assert!(repo.conversation_source(&prior)?.is_some());

        let worker = Repository::open_worker(&path)?;
        repo.apply(
            run,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )?;
        assert!(!worker.index_conversation_source(&prior, &[document("old", "superseded")])?);
        assert!(search(&repo, &["superseded"])?.is_empty());
        let source = worker.pending_conversation_sources()?.pop().unwrap();
        assert!(worker.index_conversation_source(
            &source,
            &[
                document("a", "一点中文，use a\"b."),
                document("b", "新的中文，repeat a\"b again."),
                document("c", "one isolated phrase only"),
            ]
        )?);
        assert!(repo.pending_conversation_sources()?.is_empty());
        let found = search(&repo, &["中文", "a\"b"])?;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].session_id, chat);
        assert_eq!(found[0].anchor, "b");
        assert_eq!(found[0].count, 2);
        assert!(search(&repo, &["中文", "isolated"])?.is_empty());
        assert!(search(&repo, &["OR *"])?.is_empty());
        drop(worker);
        drop(repo);

        let repo = Repository::open(&path)?;
        assert!(repo.pending_conversation_sources()?.is_empty());
        assert_eq!(search(&repo, &["中文"])?[0].anchor, "b");
        repo.edit_sessions(&[chat], SessionEdit::Archive(true))?;
        assert!(search(&repo, &["repeat"])?.is_empty());
        repo.edit_sessions(&[chat], SessionEdit::Archive(false))?;
        assert_eq!(search(&repo, &["repeat"])?[0].anchor, "b");
        repo.edit_sessions(
            &[chat],
            SessionEdit::Delete {
                include_archived: false,
            },
        )?;
        assert!(search(&repo, &["repeat"])?.is_empty());
        assert_eq!(
            repo.db
                .query_row("SELECT count(*) FROM conversation_index", [], |row| row
                    .get::<_, i64>(0))?,
            0
        );
        Ok(())
    }
}
