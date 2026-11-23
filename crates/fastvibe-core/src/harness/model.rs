//! Provider-neutral display and interaction contract. No CLI envelopes in this API.
use super::{ContentKind, NoticeLevel, PlanEntry, RetryAttempts, RunState, ToolStatus};
use crate::session::Role;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const PROTOCOL_VERSION: u32 = 1;
pub use super::protocol::EventScope as Scope;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scoped<T> {
    pub scope: Scope,
    pub value: T,
}
impl Scope {
    /// A message/turn identifier describes an occurrence, not the owning agent.
    pub(crate) fn distinct_agent(&self) -> Option<&str> {
        // Older Codex records duplicated the thread ID in agent_id.
        self.agent_id
            .as_deref()
            .filter(|id| Some(*id) != self.session_id.as_deref())
    }
    pub fn same_owner(&self, other: &Self) -> bool {
        self.session_id == other.session_id
            && self.distinct_agent() == other.distinct_agent()
            && self.parent_tool_use_id == other.parent_tool_use_id
    }
    pub fn is_root(&self, remote_session: Option<&str>) -> bool {
        self.parent_tool_use_id.is_none()
            && self.distinct_agent().is_none()
            && self
                .session_id
                .as_deref()
                .zip(remote_session)
                .is_none_or(|(owner, root)| owner == root)
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ResourceSource {
    Url(String),
    Id(String),
    Path(String),
    Inline {
        media_type: String,
        data: std::sync::Arc<str>,
    },
    Text(String),
    Content(Vec<ContentBlock>),
}
impl ResourceSource {
    /// The same embedded file may arrive as an SDK byte attachment or a data URI.
    pub fn data_uri(uri: &str) -> Option<(&str, &str)> {
        if !uri.get(..5)?.eq_ignore_ascii_case("data:") {
            return None;
        }
        let (header, data) = uri[5..].split_once(',')?;
        let (mime, encoding) = header.rsplit_once(';')?;
        encoding
            .eq_ignore_ascii_case("base64")
            .then_some((mime, data))
    }

    pub(super) fn from_uri<'a>(uri: impl Into<std::borrow::Cow<'a, str>>) -> Self {
        let uri = uri.into();
        match Self::data_uri(&uri) {
            Some((mime, data)) => Self::Inline {
                media_type: mime.into(),
                data: data.into(),
            },
            None => Self::Url(uri.into_owned()),
        }
    }

    fn read<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Older snapshots kept non-image data URIs as links. Read their typed content
        // just like a live frame, including when checking for duplicate tool results.
        Ok(match Self::deserialize(deserializer)? {
            Self::Url(uri) => Self::from_uri(uri),
            other => other,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resource {
    #[serde(deserialize_with = "ResourceSource::read")]
    pub source: ResourceSource,
    pub name: Option<String>,
    pub media_type: Option<String>,
    pub inline_text: Option<String>,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Citation {
    pub title: Option<String>,
    pub url: Option<String>,
    pub text: Option<String>,
    pub file_id: Option<String>,
    pub document_index: Option<u64>,
    pub start: Option<u64>,
    pub end: Option<u64>,
    pub location: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ContentBlock {
    Text {
        text: String,
        citations: Vec<Citation>,
    },
    Thinking {
        text: String,
        signature: Option<String>,
    },
    RedactedThinking {
        data: String,
    },
    Image(Resource),
    File(Resource),
    Audio(Resource),
    Structured(Value),
    Unsupported {
        kind: String,
    },
}
impl ContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            citations: vec![],
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessagePhase {
    Commentary,
    PartialAnswer,
    FinalAnswer,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessageView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<MessagePhase>,
    pub id: String,
    pub role: Role,
    pub blocks: Vec<ContentBlock>,
    pub state: RunState,
    pub final_: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolKind {
    Command,
    Read,
    ListFiles,
    FileChange,
    Mcp,
    Search,
    Fetch,
    Agent,
    Image,
    Other,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub message: Option<String>,
    pub elapsed_ms: Option<u64>,
    pub current: Option<f64>,
    pub total: Option<f64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileChangeKind {
    Add,
    Update,
    Delete,
    Move,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub old_path: Option<String>,
    pub kind: FileChangeKind,
    pub diff: Option<String>,
    pub before: Option<String>,
    pub after: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolView {
    pub id: String,
    pub name: String,
    pub title: Option<String>,
    /// An assistant's label for the work this call belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_label: Option<String>,
    pub kind: ToolKind,
    pub status: ToolStatus,
    /// Arbitrary tool arguments are application data, not provider wire envelopes.
    pub input: Option<Value>,
    pub input_text: Option<String>,
    pub output: Vec<ContentBlock>,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub combined_output: Option<String>,
    pub command: Option<String>,
    pub cwd: Option<String>,
    pub process_id: Option<String>,
    pub exit_code: Option<i64>,
    pub started_at_ms: Option<u64>,
    pub completed_at_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub files: Vec<FileChange>,
    pub server: Option<String>,
    pub progress: Option<Progress>,
    pub error: Option<String>,
}
impl ToolView {
    /// Older adapters sent a fresh, partial snapshot when an invocation completed.
    pub(crate) fn retain_execution(&mut self, earlier: &Self) {
        if self.group_label.is_none() {
            self.group_label.clone_from(&earlier.group_label);
        }
        if matches!(self.status, ToolStatus::Running | ToolStatus::Pending)
            && !matches!(earlier.status, ToolStatus::Running | ToolStatus::Pending)
        {
            return;
        }
        if self.kind == ToolKind::Command
            && matches!(
                earlier.kind,
                ToolKind::Read | ToolKind::Search | ToolKind::ListFiles
            )
            && self.command.is_none()
            && self
                .input
                .as_ref()
                .is_none_or(|v| v.get("command").is_some() || v.is_null())
        {
            self.kind = earlier.kind.clone();
            self.input.clone_from(&earlier.input);
        }
        if self.command.is_none() {
            self.command.clone_from(&earlier.command);
        }
        if self.cwd.is_none() {
            self.cwd.clone_from(&earlier.cwd);
        }
        if self.process_id.is_none() {
            self.process_id.clone_from(&earlier.process_id);
        }
        if self.server.is_none() {
            self.server.clone_from(&earlier.server);
        }
        self.duration_ms = self.duration_ms.or(earlier.duration_ms);
        self.exit_code = self.exit_code.or(earlier.exit_code);
        self.started_at_ms = self.started_at_ms.or(earlier.started_at_ms);
        self.completed_at_ms = self.completed_at_ms.or(earlier.completed_at_ms);
    }

    pub fn reported_duration(&self) -> Option<u64> {
        self.duration_ms
            .or_else(|| self.completed_at_ms?.checked_sub(self.started_at_ms?))
    }

    /// A nonzero exit is a failure even when the adapter reports the command as completed.
    pub fn display_status(&self) -> ToolStatus {
        if self.exit_code.is_some_and(|code| code != 0)
            && !matches!(self.status, ToolStatus::Stopped | ToolStatus::Interrupted)
        {
            ToolStatus::Failed
        } else {
            self.status
        }
    }

    /// The page a tool reads, including older records stored as searches.
    pub fn page_url(&self) -> Option<&str> {
        let input = self.input.as_ref()?;
        let url = match self.name.as_str() {
            "webSearch"
                if matches!(
                    input["action"]["type"].as_str(),
                    Some("openPage" | "findInPage")
                ) =>
            {
                &input["action"]["url"]
            }
            "WebFetch" | "web_fetch" => &input["url"],
            _ if self.kind == ToolKind::Fetch => &input["url"],
            _ => return None,
        };
        url.as_str().map(str::trim).filter(|url| !url.is_empty())
    }

    pub fn new(id: String) -> Self {
        Self {
            id,
            name: String::new(),
            title: None,
            group_label: None,
            kind: ToolKind::Other,
            status: ToolStatus::Pending,
            input: None,
            input_text: None,
            output: vec![],
            stdout: None,
            stderr: None,
            combined_output: None,
            command: None,
            cwd: None,
            process_id: None,
            exit_code: None,
            started_at_ms: None,
            completed_at_ms: None,
            duration_ms: None,
            files: vec![],
            server: None,
            progress: None,
            error: None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskState {
    Deleted,
    Blocked,
    Pending,
    Running,
    Paused,
    Completed,
    Failed,
    Stopped,
    Interrupted,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskView {
    pub owner: Option<String>,
    #[serde(default)]
    pub blocks: Vec<String>,
    #[serde(default)]
    pub blocked_by: Vec<String>,
    pub id: String,
    pub parent_id: Option<String>,
    pub tool_id: Option<String>,
    pub agent_id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub kind: Option<String>,
    pub model: Option<String>,
    pub state: TaskState,
    pub background: Option<bool>,
    pub summary: Option<String>,
    pub output_file: Option<String>,
    pub progress: Option<Progress>,
    pub usage: Option<TokenUsage>,
    pub duration_ms: Option<u64>,
    pub error: Option<String>,
}
impl TaskView {
    /// Status notifications can refer to an existing worker without repeating its assignment
    /// or last result. The identity and owner have already been matched by the reducer.
    pub(crate) fn retain_assignment(&mut self, earlier: &Self) {
        if self.agent_id.is_some() && self.agent_id == earlier.agent_id {
            if self.description.is_none() {
                self.description.clone_from(&earlier.description);
            }
            if self.summary.is_none() {
                self.summary.clone_from(&earlier.summary);
            }
            if self.parent_id.is_none() {
                self.parent_id.clone_from(&earlier.parent_id);
            }
            if self.tool_id.is_none() {
                self.tool_id.clone_from(&earlier.tool_id);
            }
            if self.model.is_none() {
                self.model.clone_from(&earlier.model);
            }
        }
    }

    pub fn new(id: String) -> Self {
        Self {
            owner: None,
            blocks: vec![],
            blocked_by: vec![],
            id,
            parent_id: None,
            tool_id: None,
            agent_id: None,
            title: None,
            description: None,
            kind: None,
            model: None,
            state: TaskState::Unknown,
            background: None,
            summary: None,
            output_file: None,
            progress: None,
            usage: None,
            duration_ms: None,
            error: None,
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub reasoning: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub total: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsageScope {
    LastRequest,
    Message,
    Turn,
    Session,
    Model,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageView {
    pub id: String,
    pub scope: UsageScope,
    pub model: Option<String>,
    pub tokens: TokenUsage,
    pub cost_usd: Option<f64>,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub duration_ms: Option<u64>,
}
impl UsageView {
    /// Local command output and service diagnostics sometimes carry zero-filled SDK usage.
    pub fn is_model_usage(&self, driver: &str) -> bool {
        driver != super::HarnessId::ClaudeCode.key() || self.model.as_deref() != Some("<synthetic>")
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanKind {
    Checklist,
    Proposal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStepStatus {
    Pending,
    Active,
    Done,
}

impl PlanStepStatus {
    pub fn from_wire(value: &str) -> Self {
        if ["in_progress", "inProgress", "running", "active"]
            .iter()
            .any(|v| value.eq_ignore_ascii_case(v))
        {
            Self::Active
        } else if ["completed", "done", "finished"]
            .iter()
            .any(|v| value.eq_ignore_ascii_case(v))
        {
            Self::Done
        } else {
            Self::Pending
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStepTime {
    pub started_ms: u64,
    pub finished_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlanView {
    pub id: String,
    pub entries: Vec<PlanEntry>,
    pub text: String,
    pub explanation: Option<String>,
    pub final_: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PlanKind>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub timings: BTreeMap<usize, PlanStepTime>,
}

impl PlanView {
    pub fn is_checklist(&self, scope: &Scope) -> bool {
        self.kind.map_or_else(
            // In older journals Codex proposals own the item ID. A Claude
            // checklist can carry the ID of the tool invocation that updated it.
            || {
                !self.entries.is_empty()
                    || (self.text.is_empty()
                        && !self.final_
                        && (scope.item_id.is_none()
                            || (matches!(self.id.as_str(), "todos" | "tasks")
                                && scope.item_id.as_deref() != Some(self.id.as_str()))))
            },
            |kind| kind == PlanKind::Checklist,
        )
    }

    /// A step first seen already in progress has no observed start time.
    pub(crate) fn observe_steps(&mut self, before: &PlanView, now: u64) {
        self.timings.clear();
        for (i, step) in self.entries.iter().enumerate() {
            let prior = before.entries.get(i).filter(|p| p.content == step.content);
            let previous_status = prior.map(|p| PlanStepStatus::from_wire(&p.status));
            let previous_time = prior.and_then(|_| before.timings.get(&i)).copied();
            let time = match PlanStepStatus::from_wire(&step.status) {
                PlanStepStatus::Pending => None,
                PlanStepStatus::Active if previous_status != Some(PlanStepStatus::Active) => {
                    Some(PlanStepTime {
                        started_ms: now,
                        finished_ms: None,
                    })
                }
                PlanStepStatus::Active => previous_time,
                PlanStepStatus::Done => previous_time.map(|mut t| {
                    t.finished_ms.get_or_insert(now.max(t.started_ms));
                    t
                }),
            };
            if let Some(time) = time {
                self.timings.insert(i, time);
            }
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub title: Option<String>,
    pub text: String,
    pub options: Vec<Choice>,
    pub multiple: bool,
    pub allow_text: bool,
    /// The adapter accepts a reply which omits this question.
    #[serde(default)]
    pub skippable: bool,
    pub secret: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldKind {
    String,
    Number,
    Integer,
    Boolean,
    Object,
    Array,
    Unsupported,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormField {
    pub id: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub kind: FieldKind,
    pub required: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    pub choices: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choice_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unique_items: bool,
    pub default: Option<Value>,
    pub fields: Vec<FormField>,
    pub items: Option<Box<FormField>>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub min_length: Option<u64>,
    pub max_length: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalCall {
    pub item_id: String,
    pub session_id: String,
    pub turn_id: Option<String>,
}
impl ApprovalCall {
    pub fn matches(&self, scope: &Scope, tool: &ToolView) -> bool {
        self.item_id == tool.id
            && scope.session_id.as_deref() == Some(self.session_id.as_str())
            && self
                .turn_id
                .as_ref()
                .is_none_or(|id| scope.turn_id.as_ref() == Some(id))
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormPage {
    pub id: String,
    pub server: String,
    pub completed: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InteractionBody {
    Questions(Vec<Question>),
    Permission {
        tool: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call: Option<Box<ApprovalCall>>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<FileChange>,
        input: Option<Value>,
        description: Option<String>,
        choices: Vec<Choice>,
    },
    Form {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<FormPage>,
        fields: Vec<FormField>,
        url: Option<String>,
        supported: bool,
    },
    Dialog {
        choices: Vec<Choice>,
    },
    Service {
        kind: String,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InteractionState {
    Pending,
    Resolved,
    Cancelled,
    Interrupted,
}
/// Address of a question answered by a later user message, including after its turn ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowupTarget {
    /// Introductory assistant prose accompanying the structured questions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduction: Option<String>,
    pub binding: crate::session::SessionBinding,
    pub item_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Interaction {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub followup: Option<FollowupTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<InteractionReply>,
    pub id: String,
    pub title: String,
    pub body: InteractionBody,
    pub state: InteractionState,
}
/// Only displayable answers enter the journal. A private question records the
/// fact it was answered, without ever storing the supplied value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnswerRecord {
    Visible(Vec<String>),
    Private,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InteractionReply {
    Answers(BTreeMap<String, AnswerRecord>),
    Choice(String),
    RevisePlan { note: String },
    Submitted,
    Cancel,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InteractionResponse {
    Choice(String),
    RevisePlan { note: String },
    Answers(BTreeMap<String, Vec<String>>),
    Form(BTreeMap<String, Value>),
    Cancel,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Activity {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub state: TaskState,
    pub detail: Option<String>,
    pub progress: Option<Progress>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactionView {
    pub state: TaskState,
    pub trigger: Option<String>,
    pub before_tokens: Option<u64>,
    pub after_tokens: Option<u64>,
    pub duration_ms: Option<u64>,
    pub summary: Option<String>,
    pub error: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RateLimit {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    pub label: Option<String>,
    pub used_percent: Option<f64>,
    pub resets_at: Option<f64>,
    pub window_minutes: Option<u64>,
    pub status: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum GitEvent {
    Branch {
        branch: String,
    },
    Commit {
        commits: Vec<GitCommit>,
        more: usize,
    },
    Push {
        upstream: String,
        count: u64,
    },
    PullRequest {
        url: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommit {
    pub oid: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Change {
    TurnEnd(Option<super::ending::ReportedEnd>),
    Session {
        remote_id: String,
    },
    Message(MessageView),
    TextDelta {
        id: String,
        role: Role,
        kind: ContentKind,
        text: String,
    },
    Tool(Box<ToolView>),
    ToolSummary {
        id: String,
        text: String,
    },
    Task(Box<TaskView>),
    Plan(PlanView),
    Usage(UsageView),
    OutputSpeed(super::speed::TurnSpeed),
    PromptCache(super::cache::PromptCache),
    Interaction(Interaction),
    InteractionReply {
        id: String,
        reply: InteractionReply,
    },
    FormPageCompleted {
        server: String,
        page_id: String,
    },
    InteractionResolved {
        id: String,
        state: InteractionState,
    },
    Diff {
        id: String,
        diff: String,
        files: Vec<FileChange>,
    },
    Activity(Activity),
    Git(GitEvent),
    Compaction(CompactionView),
    RateLimits(Vec<RateLimit>),
    Configuration {
        model: Option<String>,
        provider: Option<String>,
    },
    Notice {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry: Option<RetryAttempts>,
        level: NoticeLevel,
        text: String,
    },
    /// Amend a previously projected notice without shifting the timeline's row indices.
    NoticeText {
        index: usize,
        text: String,
    },
    State {
        state: RunState,
        reason: Option<String>,
    },
    Settled {
        state: RunState,
        error: Option<String>,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NormalizedEvent {
    pub scope: Scope,
    pub change: Change,
}
impl NormalizedEvent {
    pub fn root(change: Change) -> Self {
        Self {
            scope: Scope::default(),
            change,
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reported_end: Option<super::ending::ReportedEnd>,
    pub remote_session_id: Option<String>,
    pub state: Option<RunState>,
    pub error: Option<String>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub messages: Vec<Scoped<MessageView>>,
    /// First visible time in the local timeline, keyed by the stable message index.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub message_times: BTreeMap<usize, u64>,
    pub tools: Vec<Scoped<ToolView>>,
    pub tasks: Vec<Scoped<TaskView>>,
    pub plans: Vec<Scoped<PlanView>>,
    pub usage: Vec<Scoped<UsageView>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_speed: Option<super::speed::TurnSpeed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_cache: Option<super::cache::PromptCache>,
    pub interactions: Vec<Scoped<Interaction>>,
    pub activities: Vec<Scoped<Activity>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub git_events: Vec<Scoped<GitEvent>>,
    pub compactions: Vec<Scoped<CompactionView>>,
    pub rate_limits: Vec<Scoped<RateLimit>>,
    pub diffs: Vec<Scoped<DiffView>>,
    pub notices: Vec<Scoped<NoticeView>>,
    /// Index of the latest root retry until output resumes or the turn ends.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_retry: Option<usize>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffView {
    pub id: String,
    pub diff: String,
    pub files: Vec<FileChange>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoticeView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryAttempts>,
    pub level: NoticeLevel,
    pub text: String,
}
fn upsert<T>(list: &mut Vec<Scoped<T>>, scope: &Scope, value: T, id: impl Fn(&T) -> &str) {
    if let Some(old) = list
        .iter_mut()
        .find(|e| e.scope.same_owner(scope) && id(&e.value) == id(&value))
    {
        old.value = value;
    } else {
        list.push(Scoped {
            scope: scope.clone(),
            value,
        });
    }
}
impl ViewState {
    pub(crate) fn apply_recorded(&mut self, event: &NormalizedEvent, message_ms: Option<u64>) {
        self.apply(event);
        let Some(stamp) = message_ms else {
            return;
        };
        let id = match &event.change {
            Change::Message(message) => &message.id,
            Change::TextDelta { id, .. } => id,
            _ => return,
        };
        if let Some(index) = self
            .messages
            .iter()
            .position(|message| message.scope.same_owner(&event.scope) && &message.value.id == id)
        {
            self.message_times.entry(index).or_insert(stamp);
        }
    }

    pub fn end_reason(&self) -> Option<super::ending::TurnEndReason> {
        self.reported_end.as_ref().map(|end| end.reason)
    }
    pub fn latest_checklist(&self) -> Option<&PlanView> {
        self.plans
            .iter()
            .rev()
            .find(|p| {
                p.scope.is_root(self.remote_session_id.as_deref()) && p.value.is_checklist(&p.scope)
            })
            .map(|p| &p.value)
    }

    /// Deterministic reducer used by adapters, persistence replay and future UI.
    pub fn apply(&mut self, e: &NormalizedEvent) {
        let s = &e.scope;
        if self.pending_retry.is_some() && s.is_root(self.remote_session_id.as_deref()) {
            let resumed = match &e.change {
                Change::Message(m) => m.role == Role::Assistant && !m.blocks.is_empty(),
                Change::TextDelta { role, text, .. } => {
                    *role == Role::Assistant && !text.is_empty()
                }
                Change::Tool(_)
                | Change::Plan(_)
                | Change::Interaction(_)
                | Change::Settled { .. } => true,
                Change::State { state, .. } => *state == RunState::Waiting || state.is_terminal(),
                Change::Notice {
                    level: NoticeLevel::Error,
                    ..
                } => true,
                _ => false,
            };
            if resumed {
                self.pending_retry = None;
            }
        }
        match &e.change {
            Change::TurnEnd(reason) => {
                if s.is_root(self.remote_session_id.as_deref()) {
                    self.reported_end.clone_from(reason);
                }
            }
            Change::Session { remote_id } => self.remote_session_id = Some(remote_id.clone()),
            Change::Message(v) => upsert(&mut self.messages, s, v.clone(), |v| &v.id),
            Change::TextDelta {
                id,
                role,
                kind,
                text,
            } => {
                let old = self
                    .messages
                    .iter_mut()
                    .find(|e| e.scope.same_owner(s) && e.value.id == *id);
                if let Some(old) = old {
                    if let Some(
                        ContentBlock::Text { text: t, .. } | ContentBlock::Thinking { text: t, .. },
                    ) = old.value.blocks.first_mut()
                    {
                        t.push_str(text);
                    }
                    old.value.final_ = false;
                    old.value.state = RunState::Running;
                } else {
                    upsert(
                        &mut self.messages,
                        s,
                        MessageView {
                            phase: None,
                            id: id.clone(),
                            role: *role,
                            blocks: vec![if *kind == ContentKind::Thinking {
                                ContentBlock::Thinking {
                                    text: text.clone(),
                                    signature: None,
                                }
                            } else {
                                ContentBlock::text(text)
                            }],
                            state: RunState::Running,
                            final_: false,
                        },
                        |v| &v.id,
                    );
                }
            }
            Change::Tool(v) => {
                let mut tool = *v.clone();
                let old = self
                    .tools
                    .iter_mut()
                    .find(|t| t.scope.same_owner(s) && t.value.id == tool.id);
                if let Some(prior) = old.as_ref() {
                    tool.retain_execution(&prior.value);
                }
                for request in &mut self.interactions {
                    request.value.observe_approval_tool(s, &tool);
                }
                if let Some(prior) = old {
                    prior.value = tool;
                } else {
                    self.tools.push(Scoped {
                        scope: s.clone(),
                        value: tool,
                    });
                }
            }
            Change::ToolSummary { id, text } => {
                if let Some(tool) = self
                    .tools
                    .iter_mut()
                    .find(|t| t.value.id == *id && t.scope.same_owner(s))
                {
                    tool.value.group_label = Some(text.clone());
                }
            }
            Change::Task(v) => {
                let mut next = *v.clone();
                if let Some(old) = self
                    .tasks
                    .iter_mut()
                    .find(|t| t.scope.same_owner(s) && t.value.id == v.id)
                {
                    next.retain_assignment(&old.value);
                    old.value = next;
                } else {
                    self.tasks.push(Scoped {
                        scope: s.clone(),
                        value: next,
                    });
                }
            }
            Change::Plan(v) => upsert(&mut self.plans, s, v.clone(), |v| &v.id),
            Change::Usage(v) => upsert(&mut self.usage, s, v.clone(), |v| &v.id),
            Change::PromptCache(cache) => {
                if s.is_root(self.remote_session_id.as_deref()) {
                    self.prompt_cache = Some(*cache);
                }
            }
            Change::OutputSpeed(v) => {
                if s.is_root(self.remote_session_id.as_deref())
                    && self
                        .output_speed
                        .as_ref()
                        .is_none_or(|last| last.totals.requests < v.totals.requests)
                    && !v.recent.is_empty()
                {
                    self.output_speed = Some(v.clone());
                }
            }
            Change::Interaction(v) => {
                // Repeated item snapshots arrive independently of the local answer.
                if v.followup.is_some()
                    && self.interactions.iter().any(|i| {
                        i.scope.same_owner(s)
                            && i.value.id == v.id
                            && i.value.state != InteractionState::Pending
                    })
                {
                    return;
                }
                let mut request = v.clone();
                if matches!(
                    request.body,
                    InteractionBody::Permission { call: Some(_), .. }
                ) {
                    for tool in &self.tools {
                        request.observe_approval_tool(&tool.scope, &tool.value);
                    }
                }
                upsert(&mut self.interactions, s, request, |v| &v.id);
                if v.waits_for_user() {
                    self.state = Some(RunState::Waiting);
                }
            }
            Change::InteractionReply { id, reply } => {
                if let Some(item) = self
                    .interactions
                    .iter_mut()
                    .find(|i| i.scope.same_owner(s) && i.value.id == *id)
                {
                    item.value.reply = Some(reply.clone());
                }
            }
            Change::FormPageCompleted { server, page_id } => {
                for item in self.interactions.iter_mut().rev() {
                    // An older client may have a resolution but no stored decision.
                    let opened = match &item.value.reply {
                        Some(InteractionReply::Choice(choice)) => choice == "open",
                        None => item.value.state == InteractionState::Resolved,
                        _ => false,
                    };
                    if !opened
                        || matches!(
                            item.value.state,
                            InteractionState::Cancelled | InteractionState::Interrupted
                        )
                    {
                        continue;
                    }
                    if let InteractionBody::Form {
                        page: Some(page), ..
                    } = &mut item.value.body
                        && page.id == *page_id
                        && page.server == *server
                        && s.request_id.as_ref().is_none_or(|id| *id == item.value.id)
                        && (item.scope.same_owner(s)
                            || (self.remote_session_id.is_some()
                                && item.scope.is_root(self.remote_session_id.as_deref())
                                && s.is_root(self.remote_session_id.as_deref())))
                    {
                        page.completed = true;
                        break;
                    }
                }
            }
            Change::InteractionResolved { id, state } => {
                for i in &mut self.interactions {
                    if i.value.id == *id {
                        i.value.state = state.clone();
                    }
                }
                if self.state == Some(RunState::Waiting)
                    && !self.interactions.iter().any(|i| i.value.waits_for_user())
                {
                    self.state = Some(RunState::Running);
                }
            }
            Change::Diff { id, diff, files } => upsert(
                &mut self.diffs,
                s,
                DiffView {
                    id: id.clone(),
                    diff: diff.clone(),
                    files: files.clone(),
                },
                |v| &v.id,
            ),
            Change::Activity(v) => upsert(&mut self.activities, s, v.clone(), |v| &v.id),
            Change::Git(event) => self.git_events.push(Scoped {
                scope: s.clone(),
                value: event.clone(),
            }),
            Change::Compaction(v) => self.compactions.push(Scoped {
                scope: s.clone(),
                value: v.clone(),
            }),
            Change::RateLimits(v) => {
                for item in v {
                    upsert(&mut self.rate_limits, s, item.clone(), |v| &v.id);
                }
            }
            Change::Configuration { model, provider } => {
                if model.is_some() {
                    self.model = model.clone();
                }
                if provider.is_some() {
                    self.provider = provider.clone();
                }
            }
            Change::NoticeText { index, text } => {
                if let Some(notice) = self.notices.get_mut(*index).filter(|n| &n.scope == s) {
                    notice.value.text.clone_from(text);
                }
            }
            Change::Notice { level, text, retry } => {
                if retry.is_some() && s.is_root(self.remote_session_id.as_deref()) {
                    self.pending_retry = Some(self.notices.len());
                }
                self.notices.push(Scoped {
                    scope: s.clone(),
                    value: NoticeView {
                        retry: *retry,
                        level: *level,
                        text: text.clone(),
                    },
                });
            }
            Change::State { state, reason } => {
                self.state = Some(
                    if state.is_active()
                        && self.interactions.iter().any(|i| i.value.waits_for_user())
                    {
                        RunState::Waiting
                    } else {
                        *state
                    },
                );
                self.error = reason.clone();
            }
            Change::Settled { state, error } => {
                // A later transport failure or local cancellation can supersede the result.
                if self
                    .reported_end
                    .as_ref()
                    .is_some_and(|end| end.state != *state || &end.error != error)
                {
                    self.reported_end = None;
                }
                self.state = Some(*state);
                self.error = error.clone();
                for m in &mut self.messages {
                    if m.value.state.is_active() {
                        m.value.state = *state;
                        m.value.final_ = true;
                    }
                }
                for t in &mut self.tools {
                    if matches!(t.value.status, ToolStatus::Pending | ToolStatus::Running) {
                        t.value.status = if *state == RunState::Stopped {
                            ToolStatus::Stopped
                        } else {
                            ToolStatus::Interrupted
                        };
                    }
                }
                for activity in &mut self.activities {
                    if matches!(
                        activity.value.state,
                        TaskState::Pending | TaskState::Running
                    ) {
                        activity.value.state = if *state == RunState::Stopped {
                            TaskState::Stopped
                        } else {
                            TaskState::Interrupted
                        };
                    }
                }
                for t in &mut self.tasks {
                    if matches!(
                        t.value.state,
                        TaskState::Running
                            | TaskState::Pending
                            | TaskState::Paused
                            | TaskState::Blocked
                    ) {
                        t.value.state = TaskState::Interrupted;
                    }
                }
                for i in &mut self.interactions {
                    if i.value.waits_for_user() {
                        i.value.state = InteractionState::Interrupted;
                    }
                }
            }
        }
    }
}

/// Text history for adapters without native resume. Inline media bytes never
/// enter the textual replay prompt; the typed snapshot retains the full asset.
pub(crate) fn history_text(blocks: &[ContentBlock]) -> String {
    blocks
        .iter()
        .map(|b| match b {
            ContentBlock::Text { text, .. } | ContentBlock::Thinking { text, .. } => text.clone(),
            ContentBlock::RedactedThinking { .. } => "[redacted reasoning]".into(),
            ContentBlock::Structured(value) => value.to_string(),
            ContentBlock::Image(r) | ContentBlock::Audio(r) | ContentBlock::File(r) => {
                match &r.source {
                    ResourceSource::Url(u) | ResourceSource::Path(u) | ResourceSource::Id(u) => {
                        format!("[attachment: {u}]")
                    }
                    ResourceSource::Inline { media_type, .. } => {
                        format!("[inline attachment: {media_type}]")
                    }
                    ResourceSource::Text(t) => t.clone(),
                    ResourceSource::Content(c) => history_text(c),
                }
            }
            ContentBlock::Unsupported { kind } => format!("[unsupported content: {kind}]"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}
