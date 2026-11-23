//! FastVibe owns its catalog, runs and normalized messages in SQLite.
//! Every event is committed before it is returned to the UI. Wire sessions are
//! disposable continuations; the app transcript remains authoritative.
mod approval_previews;
mod attachments;
mod checkout;
mod claude_blocks;
mod context;
pub use context::{ContextKey, ContextSnapshot};
mod conversation_search;
pub use conversation_search::{
    ConversationDocument, ConversationMatch, ConversationRun, ConversationSource,
};
mod worktree_setup;
pub use worktree_setup::{SetupAction, WorktreeSetup};
mod events;
mod form_requests;
mod session_actions;
pub use session_actions::SessionEdit;
mod fork;
mod limit_pools;
mod outputs;
pub(crate) use outputs::github_references;
pub use outputs::{GitHubReference, SessionOutputs, SessionPullRequests};
mod pane;
mod plan_reviews;
mod projects;
mod prompt_cache;
mod question_replies;
mod queue;
mod read_results;
mod reply_snapshots;
mod retry_notices;
mod routines;
mod service_errors;
pub mod side_chat;
mod thought_parts;
mod tool_summaries;
mod turn_endings;
pub use routines::{Cadence, Routine, RoutineLaunch};
mod view;
mod workspace;
use crate::{
    harness::{
        AgentEvent, AgentRequest, ContentKind, HarnessId, RunState, model::InteractionResponse,
    },
    project::{Project, ProjectStore},
    session::{QueuedPrompt, ReasoningLevel, Role, Session, SessionBinding, SessionStore},
};
use anyhow::{Context, Result, ensure};
pub use events::RecordedEvent;
pub use fork::ForkLocation;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;
pub use view::{ChangePage, RecordedChange, RunView, SessionView, ViewCursor};
pub use workspace::{ArtifactFile, ReportedUsage, UsageSample};

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Message {
    pub id: Uuid,
    pub session_id: Uuid,
    pub run_id: Uuid,
    pub sequence: i64,
    pub role: Role,
    pub kind: ContentKind,
    pub content: String,
    pub name: Option<String>,
    pub harness: HarnessId,
    pub model: String,
    pub state: RunState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::attachment::Attachment>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub projects: Vec<Project>,
    pub sessions: Vec<Session>,
    pub active_project: Option<Uuid>,
    pub active_session: Option<Uuid>,
}
pub struct PreparedRun {
    pub run_id: Uuid,
    pub session_id: Uuid,
    pub harness: HarnessId,
    pub request: AgentRequest,
}
pub trait MessageRepository {
    fn messages(&self, session: Uuid) -> Result<Vec<Message>>;
    fn apply(&self, run: Uuid, event: &AgentEvent) -> Result<()>;
}
#[derive(Clone, Copy)]
enum RunInput<'a> {
    Draft(&'a str),
    Background(&'a str),
    Queued(Uuid),
    Retry(Uuid),
    Continue(Uuid),
    PlanResponse {
        origin: Uuid,
        request: &'a str,
        response: &'a InteractionResponse,
    },
}
struct MessagePatch {
    key: String,
    role: Role,
    kind: ContentKind,
    text: String,
    append: bool,
    name: Option<String>,
    state: RunState,
}
pub struct Repository {
    db: Connection,
    backing: pane::Backing,
    slot: Option<Uuid>,
}
impl Repository {
    fn immediate(&self) -> rusqlite::Result<rusqlite::Transaction<'_>> {
        rusqlite::Transaction::new_unchecked(&self.db, rusqlite::TransactionBehavior::Immediate)
    }
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if path == Path::new(":memory:") {
            return Self::memory();
        }
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let db = Connection::open(path)?;
        let repo = Self::from_connection(db, pane::Backing::File(path.canonicalize()?))?;
        repo.migrate_legacy(path.parent().unwrap_or(Path::new(".")))?;
        repo.restore_views()?;
        repo.restore_prompt_caches()?;
        repo.restore_followup_questions()?;
        repo.recover_checkouts()?;
        repo.recover_setup()?;
        repo.recover()?;
        Ok(repo)
    }
    /// Read-only workspace projections on a background thread must not run
    /// startup migrations or mark the desktop controller's live runs interrupted.
    pub fn open_reader(path: impl AsRef<Path>) -> Result<Self> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self {
            db,
            backing: pane::Backing::Reader,
            slot: None,
        })
    }
    pub fn memory() -> Result<Self> {
        let uri = format!("file:fastvibe-{}?mode=memory&cache=shared", Uuid::new_v4());
        Self::from_connection(
            Connection::open(&uri)?,
            pane::Backing::Memory(uri, Default::default()),
        )
    }
    fn from_connection(db: Connection, backing: pane::Backing) -> Result<Self> {
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL;
        CREATE TABLE IF NOT EXISTS projects(id TEXT PRIMARY KEY,payload TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS project_visits(seq INTEGER PRIMARY KEY AUTOINCREMENT,project_id TEXT NOT NULL UNIQUE REFERENCES projects(id) ON DELETE CASCADE);
        CREATE TABLE IF NOT EXISTS worktree_setup(path TEXT PRIMARY KEY,project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
            state TEXT NOT NULL, copy_only INTEGER NOT NULL DEFAULT 0, error TEXT NOT NULL DEFAULT '', output TEXT NOT NULL DEFAULT '');
        CREATE TABLE IF NOT EXISTS sessions(id TEXT PRIMARY KEY,project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,payload TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS unread_sessions(session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE);
        CREATE TABLE IF NOT EXISTS session_pull_requests(
          session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
          url TEXT NOT NULL COLLATE NOCASE, created_ms INTEGER NOT NULL,
          PRIMARY KEY(session_id,url));
        CREATE TABLE IF NOT EXISTS runs(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,harness TEXT NOT NULL,model TEXT NOT NULL,state TEXT NOT NULL,error TEXT);
        CREATE INDEX IF NOT EXISTS runs_by_session ON runs(session_id);
        CREATE TABLE IF NOT EXISTS run_origins(run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,source_run_id TEXT NOT NULL,started_ms INTEGER,finished_ms INTEGER,directory TEXT);
        CREATE INDEX IF NOT EXISTS run_origin_source ON run_origins(source_run_id);
        CREATE VIEW IF NOT EXISTS workspace_runs AS
          SELECT r.*,r.rowid AS ordinal FROM runs r LEFT JOIN run_origins o ON o.run_id=r.id
          WHERE o.source_run_id IS NULL OR o.source_run_id=r.id OR (
              NOT EXISTS(SELECT 1 FROM runs original WHERE original.id=o.source_run_id) AND
              r.rowid=(SELECT MIN(survivor.rowid) FROM runs survivor JOIN run_origins copy ON survivor.id=copy.run_id WHERE copy.source_run_id=o.source_run_id));
        CREATE TABLE IF NOT EXISTS messages(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT NOT NULL UNIQUE,session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,remote_key TEXT NOT NULL,payload TEXT NOT NULL,UNIQUE(run_id,remote_key));
        CREATE INDEX IF NOT EXISTS messages_session_seq ON messages(session_id,seq);
        CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY AUTOINCREMENT,run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,payload TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS events_by_run ON events(run_id,seq);
        CREATE INDEX IF NOT EXISTS events_native_run ON events(run_id) WHERE json_type(payload,'$.Protocol') IS NOT NULL;
        CREATE TABLE IF NOT EXISTS view_runs(run_id TEXT PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,payload TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS context_reports(session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,seq INTEGER NOT NULL,requested_ms INTEGER NOT NULL,payload TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS view_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,payload TEXT NOT NULL,message_ms INTEGER);
        CREATE INDEX IF NOT EXISTS view_events_session_seq ON view_events(session_id,seq);
        CREATE INDEX IF NOT EXISTS view_events_run_seq ON view_events(run_id,seq);
        CREATE TABLE IF NOT EXISTS routines(
          id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
          name TEXT NOT NULL, prompt TEXT NOT NULL, period_hours INTEGER NOT NULL,
          enabled INTEGER NOT NULL, next_ms INTEGER NOT NULL, last_session TEXT REFERENCES sessions(id) ON DELETE SET NULL);
        CREATE INDEX IF NOT EXISTS routines_due ON routines(enabled,next_ms);
        CREATE TABLE IF NOT EXISTS preferences(key TEXT PRIMARY KEY,value TEXT NOT NULL);")?;

        // Add transcript metadata to earlier local databases.
        let tx = db.unchecked_transaction()?;
        tx.execute_batch(attachments::SCHEMA)?;
        tx.execute_batch(side_chat::SCHEMA)?;
        conversation_search::initialize(&tx)?;
        tx.execute_batch(
            "UPDATE sessions SET payload=json_set(payload,'$.routine_id',
            (SELECT id FROM routines WHERE last_session=sessions.id))
            WHERE id IN (SELECT last_session FROM routines WHERE last_session IS NOT NULL)
            AND json_extract(payload,'$.routine_id') IS NULL",
        )?;
        for (table, column, sql) in [
            (
                "run_origins",
                "assistant_ms",
                "ALTER TABLE run_origins ADD COLUMN assistant_ms INTEGER",
            ),
            (
                "run_origins",
                "finished_ms",
                "ALTER TABLE run_origins ADD COLUMN finished_ms INTEGER",
            ),
            (
                "run_origins",
                "directory",
                "ALTER TABLE run_origins ADD COLUMN directory TEXT",
            ),
            (
                "view_events",
                "message_ms",
                "ALTER TABLE view_events ADD COLUMN message_ms INTEGER",
            ),
        ] {
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)",
                [table, column],
                |r| r.get::<_, bool>(0),
            )? {
                tx.execute_batch(sql)?;
            }
        }
        tx.commit()?;
        Ok(Self {
            db,
            backing,
            slot: None,
        })
    }
    fn migrate_legacy(&self, dir: &Path) -> Result<()> {
        if self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM preferences WHERE key='legacy_migrated')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(());
        }
        let tx = self.db.unchecked_transaction()?;
        let projects = ProjectStore::load(&dir.join("projects.json"))?;
        let sessions = SessionStore::load(&dir.join("sessions.json"))?;
        for p in &projects.projects {
            self.put_project(p)?;
        }
        for s in &sessions.sessions {
            if projects.projects.iter().any(|p| p.id == s.project_id) {
                self.put_session(s)?;
            }
        }
        if let Some(id) = projects.active {
            self.preference("active_project", &id.to_string())?;
        }
        if let Some(id) = sessions.active {
            self.preference("active_session", &id.to_string())?;
        }
        // Import the previous prototype's transcript once without changing its files.
        if dir.join("messages.json").exists() {
            let old = crate::messages::MessageStore::load(&dir.join("messages.json"))?;
            for s in &sessions.sessions {
                if !projects.projects.iter().any(|p| p.id == s.project_id) {
                    continue;
                }
                let run = Uuid::new_v4();
                self.insert_run(run, s)?;
                for m in old.for_session(s.id) {
                    let kind = match m.kind {
                        crate::messages::MessageKind::Thinking => ContentKind::Thinking,
                        crate::messages::MessageKind::ToolCall => ContentKind::Tool,
                        _ => ContentKind::Text,
                    };
                    let msg = Message {
                        attachments: vec![],
                        id: m.id,
                        session_id: s.id,
                        run_id: run,
                        sequence: 0,
                        role: m.role,
                        kind,
                        content: m.content,
                        name: m.tool_name,
                        harness: m.harness,
                        model: s.model.clone(),
                        state: RunState::Completed,
                    };
                    self.insert_message(&msg, &msg.id.to_string())?;
                }
                self.db.execute(
                    "UPDATE runs SET state='completed' WHERE id=?",
                    [run.to_string()],
                )?;
            }
        }
        self.preference("legacy_migrated", "true")?;
        tx.commit()?;
        Ok(())
    }
    fn recover(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        self.db.execute(
            "UPDATE side_questions SET status='interrupted' WHERE status='answering'",
            [],
        )?;
        for mut s in self.snapshot()?.sessions {
            if !s.queue.is_empty() && !s.queue_paused {
                s.queue_paused = true;
                self.put_session(&s)?;
            }
            if s.state.is_active() {
                s.state = RunState::Interrupted;
                s.binding = None;
                self.put_session(&s)?;
            }
        }
        let pending = {
            let mut q = self.db.prepare(
                "SELECT id,session_id FROM runs WHERE state IN ('starting','running','waiting')",
            )?;
            q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (run, session) in pending {
            self.record_view(
                run.parse()?,
                session.parse()?,
                &crate::harness::model::NormalizedEvent::root(
                    crate::harness::model::Change::Settled {
                        state: RunState::Interrupted,
                        error: Some("App exited during the turn".into()),
                    },
                ),
            )?;
        }
        self.db.execute("UPDATE runs SET state='interrupted',error='App exited during the turn' WHERE state IN ('starting','running','waiting')",[])?;
        let mut q = self.db.prepare("SELECT id,payload FROM messages")?;
        let rows = q
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, payload) in rows {
            let mut m: Message = serde_json::from_str(&payload)?;
            if m.state.is_active() {
                m.state = RunState::Interrupted;
                self.db.execute(
                    "UPDATE messages SET payload=? WHERE id=?",
                    params![serde_json::to_string(&m)?, id],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }
    pub fn snapshot(&self) -> Result<Snapshot> {
        let mut projects = self
            .db
            .prepare("SELECT payload FROM projects ORDER BY rowid")?;
        let projects = projects
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|r| Ok(serde_json::from_str::<Project>(&r?)?))
            .collect::<Result<Vec<_>>>()?;
        let mut sessions = self.db.prepare(
            "SELECT s.payload, u.session_id IS NOT NULL FROM sessions s
                      LEFT JOIN unread_sessions u ON u.session_id=s.id ORDER BY s.rowid DESC",
        )?;
        let mut sessions = sessions
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?
            .map(|row| {
                let (payload, unread) = row?;
                let mut session: Session = serde_json::from_str(&payload)?;
                session.unread = unread;
                Ok(session)
            })
            .collect::<Result<Vec<_>>>()?;
        self.hydrate_draft_attachments(&mut sessions)?;
        let [project_key, session_key] = pane::selection_keys(self.slot);
        let mut result = Snapshot {
            projects,
            sessions,
            active_project: self
                .get_preference(&project_key)?
                .and_then(|v| v.parse().ok()),
            active_session: self
                .get_preference(&session_key)?
                .and_then(|v| v.parse().ok()),
        };
        if !result
            .projects
            .iter()
            .any(|p| Some(p.id) == result.active_project && !p.archived)
        {
            result.active_project = None;
            result.active_session = None;
        }
        if !result.sessions.iter().any(|s| {
            Some(s.id) == result.active_session
                && !s.archived
                && Some(s.project_id) == result.active_project
        }) {
            result.active_session = None;
        }
        Ok(result)
    }
    pub fn preference_value<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
    ) -> Result<Option<T>> {
        self.get_preference(&format!("ui.{name}"))?
            .map(|value| serde_json::from_str(&value).context("Invalid saved interface preference"))
            .transpose()
    }
    pub fn set_preference_value<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        self.preference(&format!("ui.{name}"), &serde_json::to_string(value)?)
    }
    fn get_preference(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT value FROM preferences WHERE key=?", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }
    fn preference(&self, key: &str, value: &str) -> Result<()> {
        self.db.execute("INSERT INTO preferences VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[key,value])?;
        Ok(())
    }
    fn put_project(&self, p: &Project) -> Result<()> {
        self.db.execute("INSERT INTO projects VALUES(?,?) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload",params![p.id.to_string(),serde_json::to_string(p)?])?;
        Ok(())
    }
    fn put_session(&self, s: &Session) -> Result<()> {
        self.db.execute("INSERT INTO sessions VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload",params![s.id.to_string(),s.project_id.to_string(),serde_json::to_string(s)?])?;
        Ok(())
    }
    pub fn session(&self, id: Uuid) -> Result<Session> {
        let (raw, unread): (String, bool) = self
            .db
            .query_row(
                "SELECT s.payload,u.session_id IS NOT NULL FROM sessions s
             LEFT JOIN unread_sessions u ON u.session_id=s.id WHERE s.id=?",
                [id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .context("Session no longer exists")?;
        let mut session: Session = serde_json::from_str(&raw)?;
        session.unread = unread;
        session.draft_attachments = self.draft_attachments(id)?;
        Ok(session)
    }
    pub fn add_project(&self, path: PathBuf) -> Result<Uuid> {
        let id = self.register_project(path)?;
        self.select_project(id)?;
        Ok(id)
    }

    pub fn register_project(&self, path: PathBuf) -> Result<Uuid> {
        let path = path
            .canonicalize()
            .context("Project folder does not exist")?;
        ensure!(path.is_dir(), "Choose a folder");
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let saved: Option<String> = self.db.query_row(
            "SELECT payload FROM projects WHERE payload ->> '$.path' = ? AND NOT coalesce(payload ->> '$.scratch',0) LIMIT 1",
            [path.to_str().context("项目路径无法保存")?], |r|r.get(0)).optional()?;
        let mut project = match saved {
            Some(raw) => serde_json::from_str::<Project>(&raw)?,
            None => ProjectStore::default().add(path).clone(),
        };
        project.archived = false;
        self.put_project(&project)?;
        tx.commit()?;
        Ok(project.id)
    }
    pub fn clear_selection(&self) -> Result<()> {
        self.save_selection(None, None)
    }
    pub fn select_project(&self, id: Uuid) -> Result<()> {
        ensure!(
            self.snapshot()?
                .projects
                .iter()
                .any(|p| p.id == id && !p.archived),
            "Project unavailable"
        );
        self.open_project_selection(id, None)
    }
    pub fn create_session(&self, project: Uuid) -> Result<Uuid> {
        self.create_chat(Some(project))
    }
    pub fn select_session(&self, id: Uuid) -> Result<()> {
        let s = self.session(id)?;
        ensure!(!s.archived, "Restore this session first");
        ensure!(
            self.snapshot()?
                .projects
                .iter()
                .any(|p| p.id == s.project_id && !p.archived),
            "Restore this project first"
        );
        self.open_project_selection(s.project_id, Some(id))
    }
    pub fn draft(&self, id: Uuid, text: String) -> Result<()> {
        let changed = self.db.execute(
            "UPDATE sessions SET payload=json_set(payload,'$.draft',?1) WHERE id=?2",
            params![text, id.to_string()],
        )?;
        ensure!(changed == 1, "Session no longer exists");
        Ok(())
    }
    /// Ignore a discovery response if a newer live catalog arrived or the session moved.
    pub fn remember_commands(
        &self,
        id: Uuid,
        harness: HarnessId,
        cwd: &Path,
        previous: &[crate::harness::commands::SlashCommand],
        commands: &[crate::harness::commands::SlashCommand],
    ) -> Result<Vec<crate::harness::commands::SlashCommand>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let mut s = self.session(id)?;
        if s.harness == harness
            && s.working_directory == cwd
            && previous == s.slash_commands
            && s.slash_commands != commands
        {
            s.slash_commands = commands.to_vec();
            self.put_session(&s)?;
        }
        tx.commit()?;
        Ok(s.slash_commands)
    }
    pub fn set_working_directory(&self, id: Uuid, directory: &Path) -> Result<()> {
        let directory = directory.canonicalize().context("工作目录不存在")?;
        ensure!(directory.is_dir(), "请选择文件夹");
        let tx = self.immediate()?;
        let mut session = self.session(id)?;
        ensure!(
            !session.archived && !session.state.is_active(),
            "会话运行或归档期间无法更改工作目录"
        );
        if directory != session.working_directory {
            ensure!(!session.checkout_pending(), "正在创建工作树");
            session.checkout = None;
            session.working_directory = directory;
            session.slash_commands.clear();
            // Native sessions can be scoped to their original cwd. prepare() will
            // carry the stored conversation history into a fresh native session.
            session.binding = None;
            self.put_session(&session)?;
        }
        Ok(tx.commit()?)
    }
    pub fn selection(
        &self,
        id: Uuid,
        harness: HarnessId,
        model: String,
        reasoning: ReasoningLevel,
    ) -> Result<()> {
        let tx = self.immediate()?;
        let mut s = self.session(id)?;
        ensure!(
            !s.state.is_active(),
            "Stop the current turn before changing harness or model"
        );
        if harness != s.harness {
            s.binding = None;
            s.slash_commands.clear();
            s.last_build_mode = None;
        }
        if harness != s.harness || model != s.model {
            s.config.retain(|key, _| {
                harness == s.harness && matches!(key.as_str(), "approval_mode" | "plan_mode")
            });
        }
        s.harness = harness;
        s.model = model;
        s.reasoning = reasoning;
        self.put_session(&s)?;
        Ok(tx.commit()?)
    }
    pub fn set_approval_mode(
        &self,
        id: Uuid,
        expected_harness: HarnessId,
        mode: &str,
    ) -> Result<()> {
        let tx = self.immediate()?;
        let mut session = self.session(id)?;
        ensure!(
            session.harness == expected_harness,
            "会话助手已更改，请重新选择权限模式"
        );
        ensure!(
            !session.archived && !session.state.is_active(),
            "运行中或已归档的会话无法更改权限"
        );
        if expected_harness == HarnessId::ClaudeCode && mode == "plan" {
            session.last_build_mode = Some(session.preferred_build_mode());
        }
        session.config.insert(
            "approval_mode".into(),
            crate::ConfigValue::String(mode.into()),
        );
        self.put_session(&session)?;
        Ok(tx.commit()?)
    }
    pub fn configure(
        &self,
        id: Uuid,
        config: std::collections::BTreeMap<String, crate::harness::ConfigValue>,
    ) -> Result<()> {
        let tx = self.immediate()?;
        let mut s = self.session(id)?;
        ensure!(
            !s.state.is_active(),
            "Stop the current turn before changing configuration"
        );
        s.config = config;
        self.put_session(&s)?;
        Ok(tx.commit()?)
    }
    pub fn rename(&self, id: Uuid, project: bool, name: &str) -> Result<()> {
        let name = name.trim();
        ensure!(!name.is_empty(), "Name cannot be empty");
        let tx = self.immediate()?;
        if project {
            let mut p = self
                .snapshot()?
                .projects
                .into_iter()
                .find(|p| p.id == id)
                .context("Project not found")?;
            ensure!(!p.scratch, "无项目会话分组不能重命名");
            p.name = name.into();
            self.put_project(&p)?;
        } else {
            let mut s = self.session(id)?;
            s.title = name.into();
            self.put_session(&s)?;
        }
        Ok(tx.commit()?)
    }
    pub fn set_unread(&self, session: Uuid, unread: bool) -> Result<()> {
        if unread {
            self.db.execute(
                "INSERT INTO unread_sessions(session_id) VALUES(?) ON CONFLICT DO NOTHING",
                [session.to_string()],
            )?;
        } else {
            self.db.execute(
                "DELETE FROM unread_sessions WHERE session_id=?",
                [session.to_string()],
            )?;
        }
        Ok(())
    }

    pub fn mark_sessions_read(&self, sessions: &[Uuid]) -> Result<()> {
        if !sessions.is_empty() {
            self.db.execute(
                "DELETE FROM unread_sessions WHERE session_id IN (SELECT value FROM json_each(?))",
                [serde_json::to_string(sessions)?],
            )?;
        }
        Ok(())
    }

    pub fn pin_session(&self, id: Uuid, pinned: bool) -> Result<()> {
        self.edit_sessions(&[id], SessionEdit::Pin(pinned))
            .map(drop)
    }
    pub fn archive(&self, id: Uuid, project: bool, archived: bool) -> Result<()> {
        if !project {
            return self
                .edit_sessions(&[id], SessionEdit::Archive(archived))
                .map(drop);
        }
        let tx = self.immediate()?;
        let snapshot = self.snapshot()?;
        let mut p = snapshot
            .projects
            .into_iter()
            .find(|p| p.id == id)
            .context("Project not found")?;
        ensure!(
            !snapshot
                .sessions
                .iter()
                .any(|s| s.project_id == id && (s.state.is_active() || s.checkout_pending())),
            "Stop running sessions first"
        );
        ensure!(!p.scratch, "无项目会话分组不能归档");
        p.archived = archived;
        self.put_project(&p)?;
        Ok(tx.commit()?)
    }
    pub fn delete(&self, id: Uuid, project: bool) -> Result<()> {
        if !project {
            return self
                .edit_sessions(
                    &[id],
                    SessionEdit::Delete {
                        include_archived: true,
                    },
                )
                .map(drop);
        }
        let tx = self.immediate()?;
        let snapshot = self.snapshot()?;
        ensure!(
            !snapshot
                .sessions
                .iter()
                .any(|s| s.project_id == id && (s.state.is_active() || s.checkout_pending())),
            "Stop running sessions before deleting"
        );
        ensure!(
            !snapshot.projects.iter().any(|p| p.id == id && p.scratch),
            "无项目会话分组不能移除"
        );
        self.db
            .execute("DELETE FROM projects WHERE id=?", [id.to_string()])?;
        Ok(tx.commit()?)
    }
    fn insert_run(&self, id: Uuid, s: &Session) -> Result<()> {
        self.db.execute(
            "INSERT INTO runs VALUES(?,?,?,?,?,NULL)",
            params![
                id.to_string(),
                s.id.to_string(),
                s.harness.key(),
                s.model,
                "running"
            ],
        )?;
        Ok(())
    }
    fn insert_message(&self, m: &Message, key: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO messages(id,session_id,run_id,remote_key,payload) VALUES(?,?,?,?,?)",
            params![
                m.id.to_string(),
                m.session_id.to_string(),
                m.run_id.to_string(),
                key,
                serde_json::to_string(m)?
            ],
        )?;
        Ok(())
    }
    fn upsert_message_in_tx(
        &self,
        run: Uuid,
        session: &Session,
        patch: MessagePatch,
    ) -> Result<()> {
        let existing: Option<String> = self
            .db
            .query_row(
                "SELECT payload FROM messages WHERE run_id=? AND remote_key=?",
                params![run.to_string(), patch.key.clone()],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = existing {
            let mut m: Message = serde_json::from_str(&raw)?;
            if patch.append {
                m.content.push_str(&patch.text);
            } else {
                m.content = patch.text;
            }
            if patch.name.is_some() {
                m.name = patch.name;
            }
            m.role = patch.role;
            m.kind = patch.kind;
            m.state = patch.state;
            self.db.execute(
                "UPDATE messages SET payload=? WHERE id=?",
                params![serde_json::to_string(&m)?, m.id.to_string()],
            )?;
        } else {
            self.insert_message(
                &Message {
                    attachments: vec![],
                    id: Uuid::new_v4(),
                    session_id: session.id,
                    run_id: run,
                    sequence: 0,
                    role: patch.role,
                    kind: patch.kind,
                    content: patch.text,
                    name: patch.name,
                    harness: session.harness,
                    model: session.model.clone(),
                    state: patch.state,
                },
                &patch.key,
            )?;
        }
        Ok(())
    }
    pub fn prepare(&self, id: Uuid, prompt: &str) -> Result<PreparedRun> {
        self.prepare_draft(id, prompt)
    }

    pub fn prepare_draft(&self, id: Uuid, prompt: &str) -> Result<PreparedRun> {
        self.prepare_run(id, RunInput::Draft(prompt))
    }

    pub fn prepare_background(&self, id: Uuid, prompt: &str) -> Result<PreparedRun> {
        self.prepare_run(id, RunInput::Background(prompt))
    }

    pub fn prepare_queued(&self, id: Uuid, item: Uuid) -> Result<PreparedRun> {
        self.prepare_run(id, RunInput::Queued(item))
    }
    pub fn prepare_retry(&self, id: Uuid, failed: Uuid) -> Result<PreparedRun> {
        self.prepare_run(id, RunInput::Retry(failed))
    }
    pub fn prepare_continue(&self, id: Uuid, interrupted: Uuid) -> Result<PreparedRun> {
        self.prepare_run(id, RunInput::Continue(interrupted))
    }

    fn prepare_run(&self, id: Uuid, source: RunInput<'_>) -> Result<PreparedRun> {
        self.prepare_checked(id, source, None)
    }

    pub fn prepare_matching_draft(
        &self,
        expected: &Session,
        project: &Project,
        prompt: &str,
    ) -> Result<PreparedRun> {
        self.prepare_checked(
            expected.id,
            RunInput::Draft(prompt),
            Some((expected, project)),
        )
    }

    fn prepare_checked(
        &self,
        id: Uuid,
        source: RunInput<'_>,
        expected: Option<(&Session, &Project)>,
    ) -> Result<PreparedRun> {
        let route = self.ensure_worktree(id, &source, expected)?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let mut s = self.session(id)?;
        ensure!(s.working_directory == route, "工作位置已更改，请重新发送");
        if let Some((before, _)) = expected {
            ensure!(
                s.project_id == before.project_id
                    && s.draft == before.draft
                    && s.draft_attachments == before.draft_attachments
                    && s.harness == before.harness
                    && s.model == before.model
                    && s.config == before.config
                    && s.reasoning == before.reasoning,
                "草稿已更改，请重新发送"
            );
        }
        ensure!(
            !s.archived
                && self
                    .snapshot()?
                    .projects
                    .iter()
                    .any(|p| p.id == s.project_id && !p.archived),
            "Session is archived"
        );
        ensure!(!s.state.is_active(), "Session already running");
        ensure!(
            s.working_directory.is_dir(),
            "Project folder no longer exists"
        );
        let mut retry_history = None;
        let mut implementing_plan = false;
        let (prompt, draft, question_reply) = match source {
            RunInput::Draft(text) => (
                text.to_owned(),
                std::mem::take(&mut s.draft_attachments),
                None,
            ),
            RunInput::Background(text) => (text.to_owned(), vec![], None),
            RunInput::PlanResponse {
                origin,
                request,
                response,
            } => {
                let (prompt, implementing) =
                    Self::plan_response_prompt(response).context("此决定不会开始新回合")?;
                self.settle_plan_review(&s, origin, request, response)?;
                implementing_plan = implementing;
                if implementing {
                    s.config
                        .insert("plan_mode".into(), crate::harness::ConfigValue::Bool(false));
                }
                (prompt.to_owned(), vec![], None)
            }
            RunInput::Continue(run) => {
                self.require_latest(id, run, "interrupted")?;
                ("继续上次中断的任务。".to_owned(), vec![], None)
            }
            RunInput::Queued(key) => {
                let item = Self::take_queued(&mut s, key)?;
                (item.prompt, item.attachments, item.question_reply)
            }
            RunInput::Retry(run) => {
                self.require_latest(id, run, "failed")?;
                let (item, preceding) = self.retry_input(id, run)?;
                retry_history = Some(preceding);
                if let Some(reply) = &item.question_reply
                    && s.binding.is_none()
                    && s.harness == reply.binding.harness
                    && self.run_directory(run)?.as_deref() == Some(s.working_directory.as_path())
                {
                    // A failed turn drops its native binding. An explicit retry of this
                    // delivery can resume the original question in its owning chat.
                    let request = self.followup_request(id, reply.run_id, &reply.request_id)?;
                    if request
                        .value
                        .followup
                        .as_ref()
                        .is_some_and(|t| t.binding == reply.binding)
                    {
                        s.binding = Some(reply.binding.clone());
                    }
                }
                (item.prompt, item.attachments, item.question_reply)
            }
        };
        let resume = s
            .binding
            .as_ref()
            .filter(|b| b.harness == s.harness)
            .map(|b| b.remote_id.clone());
        ensure!(
            !prompt.trim().is_empty() || !draft.is_empty(),
            "Message cannot be empty"
        );
        let mut attachments = Vec::new();
        let mut text = String::new();
        if question_reply.is_none() && (resume.is_none() || s.history_pending) {
            let mut history = self.messages(id)?;
            if let Some(count) = retry_history {
                history.truncate(count);
            }
            if !history.is_empty() {
                text = self.history_input(&history, &mut attachments)?;
            }
        }
        let history_attachments_len = attachments.len();
        if question_reply.is_none() {
            s.history_pending =
                !text.is_empty() && matches!(s.harness, HarnessId::Codex | HarnessId::ClaudeCode);
        }
        for item in &draft {
            attachments.push(self.load_for_send(item)?);
        }
        let history_prefix_len = text.len();
        text.push_str(match &question_reply {
            Some(reply) => reply.outgoing_text(&s)?,
            None => &prompt,
        });
        let run = Uuid::new_v4();
        let previous: Option<String> = self
            .db
            .query_row(
                "SELECT id FROM runs WHERE session_id=? ORDER BY rowid DESC LIMIT 1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(previous) = previous {
            self.withdraw_plan_reviews(id, previous.parse()?)?;
        }
        self.insert_run(run, &s)?;
        // Submitting with a different selection begins a new cache history, even
        // if this turn later fails before its first model request.
        if s.prompt_cache().is_none() {
            s.cache_receipt = None;
        }
        self.db.execute("INSERT INTO run_origins(run_id,source_run_id,started_ms,directory) VALUES(?1,?1,?2,?3)",params![run.to_string(),now_ms() as i64,s.working_directory.to_string_lossy()])?;
        let message = Message {
            id: Uuid::new_v4(),
            session_id: id,
            run_id: run,
            sequence: 0,
            role: Role::User,
            kind: ContentKind::Text,
            content: prompt.clone(),
            name: None,
            harness: s.harness,
            model: s.model.clone(),
            state: RunState::Completed,
            attachments: draft,
        };
        for item in &message.attachments {
            self.db.execute(
                "INSERT INTO run_attachments(run_id,attachment_id) VALUES(?1,?2)",
                params![run.to_string(), item.id.to_string()],
            )?;
        }
        use crate::harness::model::{Change, NormalizedEvent};
        if retry_history.is_some() || question_reply.is_some() {
            let history_before = match retry_history {
                Some(count) => i64::try_from(count)?,
                None => self.db.query_row(
                    "SELECT count(*) FROM messages WHERE session_id=?",
                    [id.to_string()],
                    |row| row.get::<_, i64>(0),
                )?,
            };
            let input = QueuedPrompt {
                id: message.id,
                prompt: prompt.clone(),
                question_reply: question_reply.clone(),
                attachments: message.attachments.clone(),
            };
            self.db.execute(
                "INSERT INTO run_retries(run_id,input,history_before) VALUES(?1,?2,?3)",
                params![
                    run.to_string(),
                    serde_json::to_string(&input)?,
                    history_before
                ],
            )?;
        }
        if retry_history.is_none() {
            if let Some(reply) = &question_reply {
                self.acknowledge_question(id, reply)?;
                // Keep the readable response in the model history; the original card owns its UI.
                self.insert_message(&message, "question-answer")?;
            } else if implementing_plan {
                self.insert_message(&message, "plan-implementation")?;
            } else {
                self.record_user_prompt(&message, "user")?;
            }
        }
        self.record_view(
            run,
            id,
            &NormalizedEvent::root(Change::State {
                state: RunState::Running,
                reason: None,
            }),
        )?;
        s.state = RunState::Running;
        self.set_unread(s.id, false)?;
        if let RunInput::Queued(key) = source {
            self.release_queue_links(id, key)?;
        }
        if matches!(source, RunInput::Draft(_)) {
            self.db.execute(
                "DELETE FROM draft_attachments WHERE session_id=?1",
                [id.to_string()],
            )?;
            s.draft.clear();
        }
        s.updated_ms = now_ms();
        if s.title == "New session" {
            let title = if prompt.trim().is_empty() {
                message
                    .attachments
                    .first()
                    .map(|a| a.name.as_str())
                    .unwrap_or("附件")
            } else {
                &prompt
            };
            s.title = title
                .lines()
                .next()
                .unwrap_or(title)
                .chars()
                .take(60)
                .collect();
        }
        self.put_session(&s)?;
        tx.commit()?;
        let reasoning = match s.reasoning {
            ReasoningLevel::Default => None,
            ReasoningLevel::Minimal => Some("minimal".into()),
            ReasoningLevel::Low => Some("low".into()),
            ReasoningLevel::Medium => Some("medium".into()),
            ReasoningLevel::High => Some("high".into()),
            ReasoningLevel::Xhigh => Some("xhigh".into()),
            ReasoningLevel::Max => Some("max".into()),
            ReasoningLevel::Ultra => Some("ultra".into()),
            ReasoningLevel::None => Some("none".into()),
        };
        let mut config = s.config.clone();
        if let Some(value) = reasoning.clone() {
            config.insert(
                "reasoning".into(),
                crate::harness::ConfigValue::String(value),
            );
        }
        Ok(PreparedRun {
            run_id: run,
            session_id: id,
            harness: s.harness,
            request: AgentRequest {
                history_prefix_len,
                history_attachments_len,
                prompt: text,
                attachments,
                working_directory: s.working_directory,
                session_id: resume,
                model: Some(s.model),
                reasoning,
                config,
            },
        })
    }
}
impl MessageRepository for Repository {
    fn messages(&self, session: Uuid) -> Result<Vec<Message>> {
        let mut q = self
            .db
            .prepare("SELECT seq,payload FROM messages WHERE session_id=? ORDER BY seq")?;
        q.query_map([session.to_string()], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .map(|r| {
            let (seq, payload) = r?;
            let mut m: Message = serde_json::from_str(&payload)?;
            m.sequence = seq;
            Ok(m)
        })
        .collect()
    }
    fn apply(&self, run: Uuid, event: &AgentEvent) -> Result<()> {
        self.apply_while_viewing(run, event, &[])
    }
}

impl Repository {
    /// Commit the terminal event and its read state together. A late duplicate cannot mark a
    /// turn unread again after it has been opened in a different pane.
    pub fn apply_while_viewing(
        &self,
        run: Uuid,
        event: &AgentEvent,
        visible_sessions: &[Uuid],
    ) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        use crate::harness::model::{Change, GitEvent};
        let pull_request = if let AgentEvent::Normalized(update) = event
            && let Change::Git(GitEvent::PullRequest { url }) = &update.change
        {
            Some((update.as_ref(), url.as_str()))
        } else {
            None
        };
        let run_info: Option<(String, String, String, String)> = self
            .db
            .query_row(
                "SELECT session_id,state,harness,model FROM runs WHERE id=?",
                [run.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((session, state, harness, selection)) = run_info else {
            if pull_request.is_some() {
                return Ok(());
            }
            anyhow::bail!("Run no longer exists");
        };
        let settled = matches!(
            state.as_str(),
            "completed" | "failed" | "stopped" | "interrupted"
        );
        let session: Uuid = session.parse()?;
        if settled {
            // A remote lookup can finish after the run settles. Only attach
            // its receipt to an observed push, without changing run state.
            if let Some((update, url)) = pull_request
                && GitHubReference::parse(url).is_some_and(|reference| reference.pull)
                && self.has_recorded_push(run)?
                && !self.has_reported_pull_request(session, url)?
            {
                self.db.execute(
                    "INSERT INTO events(run_id,payload) VALUES(?,?)",
                    params![run.to_string(), serde_json::to_string(event)?],
                )?;
                self.record_view(run, session, update)?;
                tx.commit()?;
            }
            return Ok(());
        }
        if let Some((_, url)) = pull_request
            && self.has_reported_pull_request(session, url)?
        {
            return Ok(());
        }
        let mut s = self.session(session)?;
        self.db.execute(
            "INSERT INTO events(run_id,payload) VALUES(?,?)",
            params![run.to_string(), serde_json::to_string(event)?],
        )?;
        if let Some(update) = crate::harness::projection::lifecycle(event) {
            self.record_live_view(run, s.id, &update)?;
        } else if matches!(
            event,
            AgentEvent::Content { .. }
                | AgentEvent::MessageUpsert { .. }
                | AgentEvent::ToolCallUpsert { .. }
                | AgentEvent::PlanText { .. }
                | AgentEvent::PlanUpsert { .. }
                | AgentEvent::Compaction { .. }
                | AgentEvent::Usage { .. }
        ) {
            let native: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM events WHERE run_id=? AND json_type(payload,'$.Protocol') IS NOT NULL)",
                [run.to_string()], |r| r.get(0))?;
            if !native {
                let raw: String = self.db.query_row(
                    "SELECT payload FROM view_runs WHERE run_id=?",
                    [run.to_string()],
                    |r| r.get(0),
                )?;
                let mut projector =
                    crate::harness::projection::Projector::from_state(serde_json::from_str(&raw)?);
                for update in projector.standalone(event) {
                    if let AgentEvent::Normalized(e) = update {
                        self.record_live_view(run, s.id, &e)?;
                    }
                }
            }
        }
        match event {
            AgentEvent::SteerResult { item_id, outcome } => {
                use crate::harness::SteerOutcome::*;
                match outcome {
                    Accepted => self.commit_steer(&mut s, run, *item_id)?,
                    NextTurn => {
                        if let Some(index) = s.queue.iter().position(|item| item.id == *item_id) {
                            s.queue[..=index].rotate_right(1);
                        }
                    }
                    Rejected(_) => {}
                }
            }
            AgentEvent::SessionEdit(edit) => match edit {
                crate::harness::SessionEdit::HistoryDelivered => s.history_pending = false,
                crate::harness::SessionEdit::Commands(list) => s.slash_commands.clone_from(list),
                crate::harness::SessionEdit::Title(title) => s.title.clone_from(title),
                crate::harness::SessionEdit::PlanMode(on) => {
                    s.config
                        .insert("plan_mode".into(), crate::ConfigValue::Bool(*on));
                }
                crate::harness::SessionEdit::PlanApproved(mode) => {
                    if s.harness == HarnessId::ClaudeCode && mode.build_choice_id().is_some() {
                        s.config.insert(
                            "approval_mode".into(),
                            crate::ConfigValue::String(mode.key().into()),
                        );
                        s.last_build_mode = Some(*mode);
                    }
                }
            },
            AgentEvent::SessionReady(remote) => {
                s.binding = Some(SessionBinding {
                    harness: s.harness,
                    remote_id: remote.clone(),
                });
            }
            AgentEvent::Normalized(event) => {
                use crate::harness::model::{Change, ContentBlock, ViewState};
                if let Change::Session { remote_id } = &event.change {
                    s.binding = Some(SessionBinding {
                        harness: s.harness,
                        remote_id: remote_id.clone(),
                    });
                }
                let root = event.scope.parent_tool_use_id.is_none()
                    && event
                        .scope
                        .agent_id
                        .as_deref()
                        .is_none_or(|id| s.binding.as_ref().is_some_and(|b| b.remote_id == id))
                    && event
                        .scope
                        .session_id
                        .as_deref()
                        .is_none_or(|id| s.binding.as_ref().is_none_or(|b| b.remote_id == id));
                if root {
                    let raw: String = self.db.query_row(
                        "SELECT payload FROM view_runs WHERE run_id=?",
                        [run.to_string()],
                        |r| r.get(0),
                    )?;
                    let view: ViewState = serde_json::from_str(&raw)?;
                    match &event.change {
                        Change::Message(_) | Change::TextDelta { .. } => {
                            let id = match &event.change {
                                Change::Message(m) => &m.id,
                                Change::TextDelta { id, .. } => id,
                                _ => unreachable!(),
                            };
                            if let Some(m) = view
                                .messages
                                .iter()
                                .find(|m| m.scope.same_owner(&event.scope) && &m.value.id == id)
                            {
                                let m = &m.value;
                                self.upsert_message_in_tx(
                                    run,
                                    &s,
                                    MessagePatch {
                                        key: m.id.clone(),
                                        role: m.role,
                                        kind: if matches!(
                                            m.blocks.first(),
                                            Some(
                                                ContentBlock::Thinking { .. }
                                                    | ContentBlock::RedactedThinking { .. }
                                            )
                                        ) {
                                            ContentKind::Thinking
                                        } else {
                                            ContentKind::Text
                                        },
                                        text: crate::harness::model::history_text(&m.blocks),
                                        append: false,
                                        name: None,
                                        state: m.state,
                                    },
                                )?;
                            }
                        }
                        Change::Tool(t) => {
                            let text = [
                                t.input_text
                                    .clone()
                                    .or_else(|| t.input.as_ref().map(ToString::to_string)),
                                Some(crate::harness::model::history_text(&t.output)),
                                t.error.clone(),
                            ]
                            .into_iter()
                            .flatten()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join("\n");
                            let state = match t.status {
                                crate::harness::ToolStatus::Pending
                                | crate::harness::ToolStatus::Running => RunState::Running,
                                crate::harness::ToolStatus::Completed => RunState::Completed,
                                crate::harness::ToolStatus::Failed => RunState::Failed,
                                crate::harness::ToolStatus::Stopped => RunState::Stopped,
                                crate::harness::ToolStatus::Interrupted => RunState::Interrupted,
                            };
                            self.upsert_message_in_tx(
                                run,
                                &s,
                                MessagePatch {
                                    key: t.id.clone(),
                                    role: Role::Tool,
                                    kind: ContentKind::Tool,
                                    text,
                                    append: false,
                                    name: Some(t.name.clone()),
                                    state,
                                },
                            )?;
                        }
                        _ => {}
                    }
                }
            }
            AgentEvent::Protocol(wire) if wire.harness == HarnessId::Codex => {
                self.reconcile_question_frame(run, &mut s, wire, false)?;
            }
            AgentEvent::Protocol(_)
            | AgentEvent::RequestResolved { .. }
            | AgentEvent::TurnCompleted { .. }
            | AgentEvent::PlanText { .. }
            | AgentEvent::Configuration { .. }
            | AgentEvent::PlanUpsert { .. }
            | AgentEvent::Usage { .. }
            | AgentEvent::Notice { .. }
            | AgentEvent::Compaction { .. } => {}
            AgentEvent::RequestOpened(_)
            | AgentEvent::PermissionRequest { .. }
            | AgentEvent::QuestionRequest { .. } => {
                s.state = RunState::Waiting;
                self.db.execute(
                    "UPDATE runs SET state=? WHERE id=?",
                    params!["waiting", run.to_string()],
                )?;
            }
            AgentEvent::StateChanged { state, .. } => {
                s.state = *state;
                self.db.execute(
                    "UPDATE runs SET state=? WHERE id=?",
                    params![
                        serde_json::to_string(state)?.trim_matches('"'),
                        run.to_string()
                    ],
                )?;
            }
            AgentEvent::MessageUpsert {
                key,
                role,
                kind,
                text,
                append,
                state,
                ..
            } => {
                self.upsert_message_in_tx(
                    run,
                    &s,
                    MessagePatch {
                        key: key.clone(),
                        role: *role,
                        kind: *kind,
                        text: text.clone(),
                        append: *append,
                        name: None,
                        state: *state,
                    },
                )?;
            }
            AgentEvent::ToolCallUpsert {
                key,
                name,
                status,
                input,
                output,
                error,
                ..
            } => {
                let content = [input.as_deref(), output.as_deref(), error.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("\n");
                let state = match status {
                    crate::harness::ToolStatus::Pending | crate::harness::ToolStatus::Running => {
                        RunState::Running
                    }
                    crate::harness::ToolStatus::Completed => RunState::Completed,
                    crate::harness::ToolStatus::Failed => RunState::Failed,
                    crate::harness::ToolStatus::Stopped => RunState::Stopped,
                    crate::harness::ToolStatus::Interrupted => RunState::Interrupted,
                };
                self.upsert_message_in_tx(
                    run,
                    &s,
                    MessagePatch {
                        key: key.clone(),
                        role: Role::Tool,
                        kind: ContentKind::Tool,
                        text: content,
                        append: false,
                        name: name.clone(),
                        state,
                    },
                )?;
            }
            AgentEvent::Content {
                key,
                kind,
                text,
                append,
                name,
                state,
            } => {
                self.upsert_message_in_tx(
                    run,
                    &s,
                    MessagePatch {
                        key: key.clone(),
                        role: if *kind == ContentKind::Tool {
                            Role::Tool
                        } else {
                            Role::Assistant
                        },
                        kind: *kind,
                        text: text.clone(),
                        append: *append,
                        name: name.clone(),
                        state: *state,
                    },
                )?;
            }
            AgentEvent::Finished { state, error } => {
                self.db.execute(
                    "UPDATE run_origins SET finished_ms=COALESCE(finished_ms,?2) WHERE run_id=?1",
                    params![run.to_string(), now_ms() as i64],
                )?;
                s.state = *state;
                if matches!(state, RunState::Completed | RunState::Stopped) {
                    self.set_unread(s.id, !visible_sessions.contains(&s.id))?;
                }
                if *state != RunState::Completed && !s.queue.is_empty() {
                    s.queue_paused = true;
                }
                if *state != RunState::Completed {
                    self.withdraw_plan_reviews(s.id, run)?;
                    s.binding = None;
                }
                self.db.execute(
                    "UPDATE runs SET state=?,error=? WHERE id=?",
                    params![
                        serde_json::to_string(state)?.trim_matches('"'),
                        error,
                        run.to_string()
                    ],
                )?;
                for mut m in self
                    .messages(s.id)?
                    .into_iter()
                    .filter(|m| m.run_id == run && m.state.is_active())
                {
                    m.state = *state;
                    self.db.execute(
                        "UPDATE messages SET payload=? WHERE id=?",
                        params![serde_json::to_string(&m)?, m.id.to_string()],
                    )?;
                }
                if let Some(e) = error {
                    self.insert_message(
                        &Message {
                            attachments: vec![],
                            id: Uuid::new_v4(),
                            session_id: s.id,
                            run_id: run,
                            sequence: 0,
                            role: Role::Assistant,
                            kind: ContentKind::Text,
                            content: e.clone(),
                            name: Some("Error".into()),
                            harness: s.harness,
                            model: s.model.clone(),
                            state: RunState::Failed,
                        },
                        "run-error",
                    )?;
                }
            }
        }
        // A normalized-only adapter updates the same shared run state as the
        // built-in adapters; pending interactions cannot be cleared by a busy notice.
        if let Some(raw) = self
            .db
            .query_row(
                "SELECT payload FROM view_runs WHERE run_id=?",
                [run.to_string()],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            let view: crate::harness::model::ViewState = serde_json::from_str(&raw)?;
            crate::session::CacheReceipt::apply(
                &mut s.cache_receipt,
                HarnessId::new(&harness)?,
                &selection,
                &view,
            );
            if let Some(state) = view.state
                && state.is_active()
            {
                s.state = state;
                self.db.execute(
                    "UPDATE runs SET state=? WHERE id=?",
                    params![
                        serde_json::to_string(&state)?.trim_matches('"'),
                        run.to_string()
                    ],
                )?;
            }
        }
        s.updated_ms = now_ms();
        self.put_session(&s)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{AgentEvent, ContentKind};

    fn fixture() -> (Repository, Uuid) {
        let repo = Repository::memory().unwrap();
        let dir = std::env::temp_dir().join(format!("fastvibe-repo-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = repo.add_project(dir).unwrap();
        let session = repo.create_session(project).unwrap();
        (repo, session)
    }

    #[test]
    fn command_only_new_thread_carries_local_history_to_the_next_model_turn() -> Result<()> {
        use crate::harness::SessionEdit;
        let (r, id) = fixture();
        let settle = |run| {
            r.apply(
                run,
                &AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            )
        };
        let first = r.prepare(id, "earlier context")?;
        settle(first.run_id)?;
        r.selection(
            id,
            HarnessId::Codex,
            "default".into(),
            ReasoningLevel::Default,
        )?;
        let cmd = r.prepare(id, "/rename My chat")?;
        assert_eq!(
            &cmd.request.prompt[cmd.request.history_prefix_len..],
            "/rename My chat"
        );
        r.apply(cmd.run_id, &AgentEvent::SessionReady("new-thread".into()))?;
        r.apply(
            cmd.run_id,
            &AgentEvent::SessionEdit(SessionEdit::Title("My chat".into())),
        )?;
        settle(cmd.run_id)?;
        let next = r.prepare(id, "ordinary prompt")?;
        assert_eq!(next.request.session_id.as_deref(), Some("new-thread"));
        assert!(next.request.prompt[..next.request.history_prefix_len].contains("earlier context"));
        r.apply(
            next.run_id,
            &AgentEvent::SessionEdit(SessionEdit::HistoryDelivered),
        )?;
        settle(next.run_id)?;
        assert_eq!(r.session(id)?.title, "My chat");
        assert_eq!(r.prepare(id, "continue")?.request.prompt, "continue");
        Ok(())
    }

    #[test]
    fn protocol_frames_and_projections_round_trip_without_duplicate_transcript() {
        let (repo, session) = fixture();
        let run = repo.prepare(session, "hello").unwrap();
        let mut parser = crate::harness::CodexParser::default();
        let frames = [
            serde_json::json!({"method":"turn/plan/updated","params":{"turnId":"t","plan":[{"step":"test","status":"completed"}]}}),
            serde_json::json!({"method":"future/event","params":{"unknown":[1,2]}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"itemId":"m","delta":"hi"}}),
            serde_json::json!({"method":"item/completed","params":{"item":{"type":"agentMessage","id":"m","text":"hi"}}}),
            serde_json::json!({"method":"turn/completed","params":{"turn":{"status":"completed"}}}),
            serde_json::json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"inputTokens":10}}}}),
        ];
        let mut expected = vec![];
        for frame in &frames {
            for event in parser.parse(frame) {
                repo.apply(run.run_id, &event).unwrap();
                expected.push(event);
            }
        }
        // Only Finished settles the run, so the trailing usage is still stored.
        assert_eq!(repo.session(session).unwrap().state, RunState::Running);
        let finished = AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        };
        repo.apply(run.run_id, &finished).unwrap();
        expected.push(finished);
        let mut q = repo
            .db
            .prepare("SELECT payload FROM events WHERE run_id=? ORDER BY seq")
            .unwrap();
        let actual = q
            .query_map([run.run_id.to_string()], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|v| serde_json::from_str::<AgentEvent>(&v.unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
        let messages = repo.messages(session).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].content, "hi");
        assert_eq!(
            actual
                .iter()
                .filter(|e| matches!(e, AgentEvent::Protocol(_)))
                .count(),
            frames.len()
        );
    }

    #[test]
    fn recovering_a_pending_request_rejects_late_answers() {
        let (repo, session) = fixture();
        let run = repo.prepare(session, "hello").unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::StateChanged {
                state: RunState::Waiting,
                stop_reason: None,
            },
        )
        .unwrap();
        repo.recover().unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::StateChanged {
                state: RunState::Running,
                stop_reason: None,
            },
        )
        .unwrap();
        assert_eq!(repo.session(session).unwrap().state, RunState::Interrupted);
    }

    #[test]
    fn event_upsert_keeps_stream_and_final_snapshot_as_one_message() {
        let (repo, session) = fixture();
        let run = repo.prepare(session, "hello").unwrap();
        repo.apply(run.run_id, &AgentEvent::SessionReady("remote-1".into()))
            .unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::Content {
                key: "assistant-1".into(),
                kind: ContentKind::Text,
                text: "hel".into(),
                append: true,
                name: None,
                state: RunState::Running,
            },
        )
        .unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::Content {
                key: "assistant-1".into(),
                kind: ContentKind::Text,
                text: "hello".into(),
                append: false,
                name: None,
                state: RunState::Completed,
            },
        )
        .unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )
        .unwrap();
        let messages = repo.messages(session).unwrap();
        let replies: Vec<_> = messages
            .iter()
            .filter(|m| m.kind == ContentKind::Text && m.role == Role::Assistant)
            .collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].content, "hello");
        assert_eq!(
            repo.session(session).unwrap().binding.unwrap().remote_id,
            "remote-1"
        );
    }

    #[test]
    fn changing_directory_persists_the_next_run_location_and_keeps_history() {
        let dir = std::env::temp_dir().join(format!("fastvibe-cwd-{}", Uuid::new_v4()));
        let nested = dir.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let db = dir.join("test.db");
        let repo = Repository::open(&db).unwrap();
        let project = repo.add_project(dir.clone()).unwrap();
        let session = repo.create_session(project).unwrap();
        let first = repo.prepare(session, "first message").unwrap();
        repo.apply(first.run_id, &AgentEvent::SessionReady("old-cwd".into()))
            .unwrap();
        assert!(repo.set_working_directory(session, &nested).is_err());
        repo.apply(
            first.run_id,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )
        .unwrap();
        repo.draft(session, "unfinished draft".into()).unwrap();
        assert!(repo.set_working_directory(session, &db).is_err());
        repo.set_working_directory(session, &dir).unwrap();
        assert!(repo.session(session).unwrap().binding.is_some());
        repo.set_working_directory(session, &nested).unwrap();
        drop(repo);

        let repo = Repository::open(&db).unwrap();
        assert_eq!(repo.session(session).unwrap().draft, "unfinished draft");
        let next = repo.prepare(session, "continue").unwrap().request;
        assert_eq!(next.working_directory, nested.canonicalize().unwrap());
        assert!(next.session_id.is_none());
        assert!(next.prompt.contains("first message"));
        drop(repo);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn switching_harness_replays_owned_history_and_does_not_reuse_remote_binding() {
        let (repo, session) = fixture();
        let first = repo.prepare(session, "first").unwrap();
        repo.apply(
            first.run_id,
            &AgentEvent::SessionReady("codex-thread".into()),
        )
        .unwrap();
        repo.apply(
            first.run_id,
            &AgentEvent::Content {
                key: "answer".into(),
                kind: ContentKind::Text,
                text: "remembered".into(),
                append: false,
                name: None,
                state: RunState::Completed,
            },
        )
        .unwrap();
        repo.apply(
            first.run_id,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )
        .unwrap();
        repo.selection(
            session,
            HarnessId::ClaudeCode,
            "sonnet".into(),
            ReasoningLevel::High,
        )
        .unwrap();
        let second = repo.prepare(session, "second").unwrap();
        assert!(second.request.session_id.is_none());
        assert!(second.request.prompt.contains("remembered"));
        assert!(second.request.prompt.contains("<fastvibe_history>"));
    }

    #[test]
    fn late_events_after_stop_do_not_resurrect_run() {
        let (repo, session) = fixture();
        let run = repo.prepare(session, "stop").unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::Finished {
                state: RunState::Stopped,
                error: None,
            },
        )
        .unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::Content {
                key: "late".into(),
                kind: ContentKind::Text,
                text: "late".into(),
                append: false,
                name: None,
                state: RunState::Running,
            },
        )
        .unwrap();
        assert!(
            !repo
                .messages(session)
                .unwrap()
                .iter()
                .any(|m| m.content == "late")
        );
    }

    #[test]
    fn protocol_message_and_tool_upserts_are_idempotent() {
        let (repo, session) = fixture();
        repo.selection(
            session,
            HarnessId::Codex,
            "default".into(),
            ReasoningLevel::High,
        )
        .unwrap();
        let run = repo.prepare(session, "protocol").unwrap();
        assert_eq!(
            run.request.config.get("reasoning"),
            Some(&crate::harness::ConfigValue::String("high".into()))
        );
        repo.apply(
            run.run_id,
            &AgentEvent::StateChanged {
                state: RunState::Starting,
                stop_reason: None,
            },
        )
        .unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::Configuration {
                model: Some("model-a".into()),
                provider: Some("provider-a".into()),
                config: std::collections::BTreeMap::new(),
            },
        )
        .unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::MessageUpsert {
                key: "m1".into(),
                role: Role::Assistant,
                kind: ContentKind::Text,
                text: "hel".into(),
                append: true,
                final_: false,
                state: RunState::Running,
            },
        )
        .unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::MessageUpsert {
                key: "m1".into(),
                role: Role::Assistant,
                kind: ContentKind::Text,
                text: "hello".into(),
                append: false,
                final_: true,
                state: RunState::Completed,
            },
        )
        .unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::ToolCallUpsert {
                key: "tool-1".into(),
                name: Some("Bash".into()),
                title: Some("Run command".into()),
                status: crate::harness::ToolStatus::Pending,
                input: Some("pwd".into()),
                output: None,
                error: None,
            },
        )
        .unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::ToolCallUpsert {
                key: "tool-1".into(),
                name: Some("Bash".into()),
                title: Some("Run command".into()),
                status: crate::harness::ToolStatus::Completed,
                input: Some("pwd".into()),
                output: Some("/tmp/project".into()),
                error: None,
            },
        )
        .unwrap();
        repo.apply(
            run.run_id,
            &AgentEvent::Finished {
                state: RunState::Completed,
                error: None,
            },
        )
        .unwrap();
        let messages = repo.messages(session).unwrap();
        assert_eq!(messages.iter().filter(|m| m.content == "hello").count(), 1);
        assert_eq!(
            messages
                .iter()
                .filter(|m| m.name.as_deref() == Some("Bash"))
                .count(),
            1
        );
        assert!(messages.iter().any(|m| m.content.contains("/tmp/project")));
    }
}
