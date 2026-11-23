mod cache;
use crate::harness::{HarnessId, RunState, approval::ApprovalMode};
use anyhow::Result;
pub(crate) use cache::CacheReceipt;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningLevel {
    #[serde(alias = "off")]
    Default,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Ultra,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QueuedPrompt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_reply: Option<QueuedQuestionReply>,
    pub id: Uuid,
    pub prompt: String,
    pub attachments: Vec<crate::attachment::Attachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QueuedQuestionReply {
    pub run_id: Uuid,
    pub request_id: String,
    pub(crate) binding: SessionBinding,
    pub(crate) wire: String,
    pub receipt: crate::harness::model::InteractionReply,
}

impl QueuedQuestionReply {
    pub(crate) fn outgoing_text(&self, session: &Session) -> anyhow::Result<&str> {
        anyhow::ensure!(
            session.binding.as_ref() == Some(&self.binding)
                && session.harness == self.binding.harness,
            "此问题所属的会话已更改"
        );
        Ok(&self.wire)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Session {
    pub id: Uuid,
    pub project_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_id: Option<Uuid>,
    pub harness: HarnessId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slash_commands: Vec<crate::harness::commands::SlashCommand>,
    pub working_directory: PathBuf,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub checkout_slug: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<crate::worktree::draft::Checkout>,
    /// The session's own folder when started without a project, kept across draft routing changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratch_directory: Option<PathBuf>,
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_reasoning")]
    pub reasoning: ReasoningLevel,
    #[serde(default)]
    pub config: std::collections::BTreeMap<String, crate::harness::ConfigValue>,
    /// The execution permission to suggest when Claude asks to leave plan mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_build_mode: Option<ApprovalMode>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_ms: Option<u64>,
    #[serde(default)]
    pub pinned: bool,
    /// Hydrated separately, so saving a draft or replaying a run cannot overwrite a read receipt.
    #[serde(skip)]
    pub unread: bool,
    #[serde(default)]
    pub draft: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queue: Vec<QueuedPrompt>,
    #[serde(default)]
    pub queue_paused: bool,
    /// Hydrated from draft links in the repository.
    #[serde(skip)]
    pub draft_attachments: Vec<crate::attachment::Attachment>,
    #[serde(default)]
    pub binding: Option<SessionBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cache_receipt: Option<CacheReceipt>,
    /// A native command can bind a new thread without sending the local history yet.
    #[serde(default)]
    pub history_pending: bool,
    #[serde(default = "idle_state")]
    pub state: RunState,
    #[serde(default)]
    pub updated_ms: u64,
}

impl Session {
    pub fn preferred_build_mode(&self) -> ApprovalMode {
        let mode = ApprovalMode::configured(self.harness, &self.config);
        match mode {
            ApprovalMode::Plan => self.last_build_mode.unwrap_or(ApprovalMode::Ask),
            mode if mode.build_choice_id().is_some() => mode,
            _ => ApprovalMode::Ask,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionBinding {
    pub harness: HarnessId,
    pub remote_id: String,
}
fn idle_state() -> RunState {
    RunState::Completed
}

fn default_reasoning() -> ReasoningLevel {
    ReasoningLevel::Default
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionStore {
    pub sessions: Vec<Session>,
    pub active: Option<Uuid>,
}

impl Session {
    pub fn checkout_pending(&self) -> bool {
        self.checkout
            .as_ref()
            .is_some_and(|tree| tree.path != self.working_directory)
    }
}

impl SessionStore {
    pub fn create(
        &mut self,
        project_id: Uuid,
        harness: HarnessId,
        working_directory: PathBuf,
    ) -> &Session {
        let session = Session {
            id: Uuid::new_v4(),
            project_id,
            routine_id: None,
            harness,
            title: "New session".into(),
            slash_commands: vec![],
            working_directory,
            scratch_directory: None,
            checkout_slug: String::new(),
            checkout: None,
            model: "default".into(),
            reasoning: ReasoningLevel::Default,
            config: Default::default(),
            last_build_mode: None,
            archived: false,
            archived_ms: None,
            pinned: false,
            unread: false,
            draft: String::new(),
            queue: vec![],
            queue_paused: false,
            draft_attachments: vec![],
            binding: None,
            cache_receipt: None,
            history_pending: false,
            state: RunState::Completed,
            updated_ms: 0,
        };
        self.active = Some(session.id);
        self.sessions.push(session);
        self.sessions.last().unwrap()
    }
    pub fn active_mut(&mut self) -> Option<&mut Session> {
        self.active
            .and_then(|id| self.sessions.iter_mut().find(|session| session.id == id))
    }
    pub fn active(&self) -> Option<&Session> {
        self.active
            .and_then(|id| self.sessions.iter().find(|session| session.id == id))
    }
    pub fn set_active(&mut self, id: Uuid) -> bool {
        if self
            .sessions
            .iter()
            .any(|session| session.id == id && !session.archived)
        {
            self.active = Some(id);
            true
        } else {
            false
        }
    }
    pub fn rename(&mut self, id: Uuid, title: impl Into<String>) -> bool {
        let title = title.into().trim().to_owned();
        if title.is_empty() {
            return false;
        }
        if let Some(session) = self.sessions.iter_mut().find(|session| session.id == id) {
            session.title = title;
            true
        } else {
            false
        }
    }
    pub fn archive(&mut self, id: Uuid, archived: bool) -> bool {
        let project_id =
            if let Some(session) = self.sessions.iter_mut().find(|session| session.id == id) {
                let project_id = session.project_id;
                if session.archived != archived {
                    session.archived = archived;
                    session.archived_ms = archived.then(crate::repository::now_ms);
                }
                project_id
            } else {
                return false;
            };
        if archived && self.active == Some(id) {
            self.active = self
                .sessions
                .iter()
                .find(|item| !item.archived && item.project_id == project_id)
                .map(|item| item.id);
        }
        true
    }
    pub fn remove(&mut self, id: Uuid) -> bool {
        let before = self.sessions.len();
        self.sessions.retain(|session| session.id != id);
        if self.active == Some(id) {
            self.active = self
                .sessions
                .iter()
                .find(|item| !item.archived)
                .map(|item| item.id);
        }
        self.sessions.len() != before
    }
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_session_store() {
        let path = std::env::temp_dir().join(format!("fastvibe-session-{}.json", Uuid::new_v4()));
        let project_id = Uuid::new_v4();
        let mut store = SessionStore::default();
        let session = store.create(project_id, HarnessId::Codex, "/tmp/example-project".into());
        assert_eq!(session.project_id, project_id);
        store.save(&path).unwrap();
        let restored = SessionStore::load(&path).unwrap();
        assert_eq!(restored.active, store.active);
        assert_eq!(restored.sessions.len(), 1);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn supports_session_lifecycle_operations() {
        let mut store = SessionStore::default();
        let id = store
            .create(
                Uuid::new_v4(),
                HarnessId::Codex,
                "/tmp/example-project".into(),
            )
            .id;
        assert!(store.rename(id, "Renamed"));
        assert!(store.archive(id, true));
        assert!(store.active.is_none());
        assert!(store.archive(id, false));
        assert!(store.set_active(id));
        assert!(store.remove(id));
    }
}
