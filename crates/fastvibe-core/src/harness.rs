//! Harness boundary. UI and storage consume typed events, never wire JSON.
mod catalog;
mod claude;
mod codex;
pub mod ending;
mod git_activity;
pub(crate) use codex::{echoed_question_answers, followup_question, question_reply_text};
pub mod approval;
pub mod cache;
pub mod commands;
pub mod context;
mod input;
mod interaction;
pub use interaction::{approval_plan_markdown, form_web_target, form_web_url};
pub mod limits;
mod metadata;
pub mod model;
pub(crate) mod projection;
pub mod protocol;
pub mod registry;
mod requests;
pub mod speed;
pub(crate) use claude::ClaudeDiagnostics;
pub use claude::ClaudeParser;
pub use codex::{CodexParser, parse_codex};
pub mod side_chat;
use requests::PendingRequests;
pub use requests::{HarnessRequest, RequestKind, RequestReply};
use side_chat::SideQuestion;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::process::Stdio;
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::watch,
};

/// Stable, extensible identifier. A small inline value preserves Copy semantics
/// in existing session/catalog code without a closed provider enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HarnessId {
    bytes: [u8; 64],
    len: u8,
}
#[allow(non_upper_case_globals)]
impl HarnessId {
    pub const Codex: Self = Self::literal(b"codex");
    pub const ClaudeCode: Self = Self::literal(b"claude-code");
    const fn literal(value: &[u8]) -> Self {
        let mut bytes = [0; 64];
        let mut i = 0;
        while i < value.len() {
            bytes[i] = value[i];
            i += 1;
        }
        Self {
            bytes,
            len: value.len() as u8,
        }
    }
    pub fn new(value: &str) -> Result<Self> {
        anyhow::ensure!(
            !value.is_empty()
                && value.len() <= 64
                && value.bytes().all(|c| c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || c == b'-'
                    || c == b'_'),
            "Invalid harness identifier"
        );
        Ok(Self::literal(value.as_bytes()))
    }
    pub fn key(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len as usize]).expect("validated harness id")
    }
    pub fn label(&self) -> &str {
        match *self {
            Self::Codex => "Codex",
            Self::ClaudeCode => "Claude Code",
            _ => self.key(),
        }
    }
}
impl Serialize for HarnessId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.key())
    }
}
impl<'de> Deserialize<'de> for HarnessId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::new(&s).map_err(serde::de::Error::custom)
    }
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HarnessCapabilities {
    pub streaming: bool,
    pub tools: bool,
    pub resume: bool,
    pub model_selection: bool,
    pub thinking: bool,
    pub plans: bool,
    pub usage: bool,
    pub permissions: bool,
    pub questions: bool,
    pub replay: bool,
    #[serde(default)]
    pub steering: bool,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelSpec {
    pub id: String,
    pub label: String,
    pub reasoning: Vec<String>,
    #[serde(default)]
    pub config_options: Vec<ConfigOption>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub default_reasoning: Option<String>,
    #[serde(default)]
    pub older: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigOption {
    pub id: String,
    pub label: String,
    pub kind: ConfigOptionKind,
    #[serde(default)]
    pub options: Vec<ConfigChoice>,
    #[serde(default)]
    pub default: Option<ConfigValue>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConfigOptionKind {
    Select,
    Boolean,
    Text,
    Number,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigChoice {
    pub value: String,
    pub label: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum ConfigValue {
    String(String),
    Bool(bool),
    Number(i64),
    Null,
}
#[derive(Debug, Clone)]
pub struct AgentRequest {
    pub prompt: String,
    /// Byte length of carried conversation history before the current user input.
    pub history_prefix_len: usize,
    pub history_attachments_len: usize,
    pub attachments: Vec<crate::attachment::ImportedAttachment>,
    pub working_directory: PathBuf,
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub config: BTreeMap<String, ConfigValue>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    Text,
    Thinking,
    Tool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Starting,
    Running,
    Waiting,
    Completed,
    Failed,
    Stopped,
    Interrupted,
}
impl RunState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Waiting)
    }
    pub fn is_terminal(self) -> bool {
        !self.is_active()
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SteerOutcome {
    Accepted,
    NextTurn,
    Rejected(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AgentEvent {
    SteerResult {
        item_id: uuid::Uuid,
        outcome: SteerOutcome,
    },
    Normalized(Box<model::NormalizedEvent>),
    Protocol(protocol::ProtocolEvent),
    RequestOpened(HarnessRequest),
    RequestResolved {
        request_id: String,
    },
    /// Turn completion is distinct from process settlement (`Finished`).
    TurnCompleted {
        state: RunState,
        error: Option<String>,
    },
    PlanText {
        key: String,
        text: String,
        append: bool,
        final_: bool,
    },
    SessionReady(String),
    SessionEdit(SessionEdit),
    Configuration {
        model: Option<String>,
        provider: Option<String>,
        config: BTreeMap<String, ConfigValue>,
    },
    StateChanged {
        state: RunState,
        stop_reason: Option<String>,
    },
    MessageUpsert {
        key: String,
        role: crate::session::Role,
        kind: ContentKind,
        text: String,
        append: bool,
        final_: bool,
        state: RunState,
    },
    ToolCallUpsert {
        key: String,
        name: Option<String>,
        title: Option<String>,
        status: ToolStatus,
        input: Option<String>,
        output: Option<String>,
        error: Option<String>,
    },
    PlanUpsert {
        plan_id: String,
        entries: Vec<PlanEntry>,
    },
    PermissionRequest {
        request_id: String,
        title: String,
        details: Option<String>,
    },
    QuestionRequest {
        request_id: String,
        question: String,
    },
    Usage {
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        reasoning_tokens: Option<u64>,
        cost: Option<f64>,
    },
    Notice {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry: Option<RetryAttempts>,
        level: NoticeLevel,
        text: String,
    },
    Compaction {
        summary: Option<String>,
    },
    Content {
        key: String,
        kind: ContentKind,
        text: String,
        append: bool,
        name: Option<String>,
        state: RunState,
    },
    Finished {
        state: RunState,
        error: Option<String>,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentCommand {
    ReadContext(context::ContextQuery),
    Steer {
        item_id: uuid::Uuid,
        prompt: String,
        attachments: Vec<crate::attachment::ImportedAttachment>,
    },
    Interact {
        request_id: String,
        response: model::InteractionResponse,
    },
    Reply {
        request_id: String,
        reply: RequestReply,
    },
    AnswerQuestions {
        request_id: String,
        answers: BTreeMap<String, Vec<String>>,
    },
    PermissionResponse {
        request_id: String,
        approved: bool,
    },
    QuestionResponse {
        request_id: String,
        answer: String,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Stopped,
    Interrupted,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}
/// Ordinals are optional. Some transports only report that they will retry.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryAttempts {
    pub attempt: Option<u64>,
    pub max_attempts: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    pub content: String,
    pub priority: Option<String>,
    pub status: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionEdit {
    Title(String),
    PlanMode(bool),
    PlanApproved(approval::ApprovalMode),
    Commands(Vec<commands::SlashCommand>),
    HistoryDelivered,
}
impl AgentEvent {
    pub fn text(
        key: impl Into<String>,
        kind: ContentKind,
        text: impl Into<String>,
        append: bool,
    ) -> Self {
        Self::MessageUpsert {
            key: key.into(),
            role: crate::session::Role::Assistant,
            kind,
            text: text.into(),
            append,
            final_: !append,
            state: if append {
                RunState::Running
            } else {
                RunState::Completed
            },
        }
    }
}
pub struct AgentRun {
    pub events: async_channel::Receiver<AgentEvent>,
    cancel: watch::Sender<bool>,
    commands: async_channel::Sender<AgentCommand>,
}
impl AgentRun {
    pub fn stop(&self) {
        let _ = self.cancel.send(true);
    }
    pub fn respond(
        &self,
        command: AgentCommand,
    ) -> Result<(), async_channel::TrySendError<AgentCommand>> {
        self.commands.try_send(command)
    }
}
impl Drop for AgentRun {
    fn drop(&mut self) {
        self.stop();
    }
}
pub trait Harness: Send + Sync {
    fn id(&self) -> HarnessId;
    /// The modes accepted by this driver. An empty list hides the permission control.
    fn approval_modes(&self) -> &'static [approval::ApprovalMode] {
        approval::ApprovalMode::choices(self.id())
    }
    /// Account windows read independently of the conversation's token counts.
    fn read_limits(&self, _cwd: Option<PathBuf>) -> Option<limits::LimitRead> {
        None
    }
    fn supports_context_report(&self) -> bool {
        false
    }
    fn read_context(
        &self,
        _source: context::ContextSource,
        _live: Option<&AgentRun>,
    ) -> Result<context::ContextResult> {
        anyhow::bail!("当前助手未提供上下文分类")
    }
    fn executable(&self) -> &str {
        ""
    }
    fn capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities::default()
    }
    fn display_name(&self) -> String {
        self.id().label().to_owned()
    }
    /// Models and reasoning levels exposed by this harness without making the
    /// UI know CLI-specific aliases. Harnesses with a live registry may return
    /// an empty list here and populate it through their discovery endpoint.
    fn model_catalog(&self) -> Vec<ModelSpec> {
        Vec::new()
    }
    /// Discover the current model catalog. A harness may use a local static
    /// capability catalog or query its own daemon/registry.
    fn discover_models(&self) -> async_channel::Receiver<Result<Vec<ModelSpec>, String>> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = tx.send_blocking(Ok(self.model_catalog()));
        rx
    }
    fn command_catalog(&self) -> Vec<commands::SlashCommand> {
        Vec::new()
    }
    fn discover_commands(&self, _cwd: PathBuf) -> commands::CommandCatalog {
        let (tx, rx) = async_channel::bounded(1);
        let _ = tx.try_send(Ok(self.command_catalog()));
        rx
    }
    fn supports_side_chat(&self) -> bool {
        false
    }
    fn side_question(&self, _request: SideQuestion) -> Result<AgentRun> {
        anyhow::bail!("当前助手不支持侧聊")
    }
    fn run(&self, request: AgentRequest) -> AgentRun;
}
/// Runtime endpoints for any harness, including in-process SDK adapters.
pub struct RunContext {
    pub events: async_channel::Sender<AgentEvent>,
    pub commands: async_channel::Receiver<AgentCommand>,
    pub cancel: watch::Receiver<bool>,
}
impl RunContext {
    pub async fn emit(&self, event: model::NormalizedEvent) -> Result<()> {
        self.events
            .send(AgentEvent::Normalized(Box::new(event)))
            .await?;
        Ok(())
    }
    pub fn is_cancelled(&self) -> bool {
        *self.cancel.borrow() || self.events.is_closed()
    }
    pub async fn cancelled(&mut self) {
        if self.is_cancelled() {
            return;
        }
        tokio::select! {_=self.cancel.changed()=>{},_=self.events.closed()=>{}}
    }
}
impl AgentRun {
    /// The driver owns resource cleanup and observes cancellation. Settlement is
    /// emitted exactly once here after the driver has cleaned up.
    pub fn spawn<F, Fut>(driver: F) -> Self
    where
        F: FnOnce(RunContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(RunState, Option<String>)>> + 'static,
    {
        let (tx, events) = async_channel::bounded(256);
        let (commands, command_rx) = async_channel::bounded(32);
        let (cancel, rx) = watch::channel(false);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            if tx
                .send_blocking(AgentEvent::StateChanged {
                    state: RunState::Starting,
                    stop_reason: None,
                })
                .is_err()
            {
                return;
            }
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match runtime {
                    Ok(rt) => rt.block_on(driver(RunContext {
                        events: tx.clone(),
                        commands: command_rx,
                        cancel: rx,
                    })),
                    Err(e) => Err(e.into()),
                }))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Harness driver panicked")));
            let (state, error) =
                outcome.unwrap_or_else(|e| (RunState::Failed, Some(format!("{e:#}"))));
            let _ = tx.send_blocking(AgentEvent::Finished { state, error });
        });
        Self {
            events,
            cancel,
            commands,
        }
    }
}
enum CliTask {
    Main(AgentRequest),
    Side(SideQuestion),
}
fn run_cli(id: HarnessId, executable: String, task: CliTask) -> AgentRun {
    AgentRun::spawn(move |ctx| async move { run_process(id, &executable, task, ctx).await })
}

#[derive(Default)]
pub struct CodexHarness {
    pub executable: String,
}
impl Harness for CodexHarness {
    fn read_limits(&self, cwd: Option<PathBuf>) -> Option<limits::LimitRead> {
        Some(limits::read(self.id(), self.executable().into(), cwd))
    }

    fn command_catalog(&self) -> Vec<commands::SlashCommand> {
        commands::builtins()
    }
    fn discover_commands(&self, cwd: PathBuf) -> commands::CommandCatalog {
        commands::discover(self.id(), self.executable().to_owned(), cwd)
    }
    fn run(&self, request: AgentRequest) -> AgentRun {
        run_cli(
            self.id(),
            self.executable().to_owned(),
            CliTask::Main(request),
        )
    }
    fn supports_side_chat(&self) -> bool {
        true
    }
    fn side_question(&self, request: SideQuestion) -> Result<AgentRun> {
        Ok(run_cli(
            self.id(),
            self.executable().to_owned(),
            CliTask::Side(request),
        ))
    }
    fn id(&self) -> HarnessId {
        HarnessId::Codex
    }
    fn capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            streaming: true,
            tools: true,
            resume: true,
            model_selection: true,
            thinking: true,
            replay: true,
            steering: true,
            permissions: true,
            plans: true,
            usage: true,
            questions: true,
        }
    }
    fn executable(&self) -> &str {
        if self.executable.is_empty() {
            "codex"
        } else {
            &self.executable
        }
    }
    fn model_catalog(&self) -> Vec<ModelSpec> {
        vec![ModelSpec {
            id: "default".into(),
            label: "默认模型".into(),
            reasoning: vec!["low".into(), "medium".into(), "high".into()],
            config_options: vec![],
            ..Default::default()
        }]
    }
    fn discover_models(&self) -> async_channel::Receiver<Result<Vec<ModelSpec>, String>> {
        discover_codex_models_with(self.executable().to_owned())
    }
}
#[derive(Default)]
pub struct ClaudeCodeHarness {
    pub executable: String,
}
impl Harness for ClaudeCodeHarness {
    fn read_limits(&self, cwd: Option<PathBuf>) -> Option<limits::LimitRead> {
        Some(limits::read(self.id(), self.executable().into(), cwd))
    }

    fn supports_context_report(&self) -> bool {
        true
    }
    fn read_context(
        &self,
        source: context::ContextSource,
        live: Option<&AgentRun>,
    ) -> Result<context::ContextResult> {
        context::read(self.executable(), source, live)
    }
    fn discover_commands(&self, cwd: PathBuf) -> commands::CommandCatalog {
        commands::discover(self.id(), self.executable().to_owned(), cwd)
    }
    fn run(&self, request: AgentRequest) -> AgentRun {
        run_cli(
            self.id(),
            self.executable().to_owned(),
            CliTask::Main(request),
        )
    }
    fn supports_side_chat(&self) -> bool {
        true
    }
    fn side_question(&self, request: SideQuestion) -> Result<AgentRun> {
        Ok(run_cli(
            self.id(),
            self.executable().to_owned(),
            CliTask::Side(request),
        ))
    }
    fn id(&self) -> HarnessId {
        HarnessId::ClaudeCode
    }
    fn capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            streaming: true,
            tools: true,
            resume: true,
            model_selection: true,
            thinking: true,
            plans: true,
            usage: true,
            permissions: true,
            questions: true,
            replay: true,
            steering: true,
        }
    }
    fn executable(&self) -> &str {
        if self.executable.is_empty() {
            "claude"
        } else {
            &self.executable
        }
    }
    fn model_catalog(&self) -> Vec<ModelSpec> {
        vec![
            ModelSpec {
                id: "default".into(),
                label: "自动选择".into(),
                reasoning: vec![
                    "low".into(),
                    "medium".into(),
                    "high".into(),
                    "xhigh".into(),
                    "max".into(),
                ],
                config_options: vec![],
                ..Default::default()
            },
            ModelSpec {
                id: "sonnet".into(),
                label: "Claude Sonnet".into(),
                reasoning: vec![
                    "low".into(),
                    "medium".into(),
                    "high".into(),
                    "xhigh".into(),
                    "max".into(),
                ],
                config_options: vec![],
                ..Default::default()
            },
            ModelSpec {
                id: "opus".into(),
                label: "Claude Opus".into(),
                reasoning: vec![
                    "low".into(),
                    "medium".into(),
                    "high".into(),
                    "xhigh".into(),
                    "max".into(),
                ],
                config_options: vec![],
                ..Default::default()
            },
            ModelSpec {
                id: "haiku".into(),
                label: "Claude Haiku".into(),
                reasoning: vec![
                    "low".into(),
                    "medium".into(),
                    "high".into(),
                    "xhigh".into(),
                    "max".into(),
                ],
                config_options: vec![],
                ..Default::default()
            },
        ]
    }
}
pub fn default_harnesses() -> Vec<Arc<dyn Harness>> {
    vec![
        Arc::new(CodexHarness::default()),
        Arc::new(ClaudeCodeHarness::default()),
    ]
}

pub fn claude_command(executable: &str, request: &AgentRequest) -> Command {
    let mut cmd = Command::new(executable);
    cmd.current_dir(&request.working_directory).args([
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--replay-user-messages",
        "--input-format",
        "stream-json",
        "--permission-prompt-tool",
        "stdio",
    ]);
    use approval::ApprovalMode;
    match ApprovalMode::configured(HarnessId::ClaudeCode, &request.config) {
        ApprovalMode::FullAccess => cmd.arg("--dangerously-skip-permissions"),
        mode => cmd.args(["--permission-mode", mode.claude_permission_mode()]),
    };
    if let Some(id) = &request.session_id {
        cmd.args(["--resume", id]);
    }
    if let Some(model) = request
        .model
        .as_deref()
        .filter(|x| !x.is_empty() && *x != "default")
    {
        cmd.args(["--model", model]);
    }
    if let Some(effort) = request
        .reasoning
        .as_deref()
        .filter(|x| !x.is_empty() && *x != "default")
    {
        cmd.args(["--effort", effort]);
    }
    // Prompt travels on stdin, avoiding argv length limits and flag injection.
    cmd
}
async fn kill(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}
struct Rpc {
    stdin: Option<ChildStdin>,
    lines: tokio::io::Lines<BufReader<ChildStdout>>,
    next: u64,
    pending: std::collections::VecDeque<Value>,
}
impl Rpc {
    async fn send(&mut self, v: Value) -> Result<()> {
        self.stdin
            .as_mut()
            .context("stdin closed")?
            .write_all(format!("{v}\n").as_bytes())
            .await?;
        self.stdin.as_mut().context("stdin closed")?.flush().await?;
        Ok(())
    }
    async fn next(&mut self) -> Result<Value> {
        if let Some(value) = self.pending.pop_front() {
            return Ok(value);
        }
        self.read_wire().await
    }
    async fn read_wire(&mut self) -> Result<Value> {
        loop {
            let line = self
                .lines
                .next_line()
                .await?
                .context("Harness disconnected before completing the turn")?;
            if line.trim().is_empty() {
                continue;
            }
            return serde_json::from_str(&line).context("Harness emitted invalid JSON");
        }
    }
    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.call_with_policy(method, params, false).await
    }
    async fn call_with_policy(
        &mut self,
        method: &str,
        params: Value,
        decline_requests: bool,
    ) -> Result<Value> {
        self.next += 1;
        let id = self.next;
        self.send(json!({"id":id,"method":method,"params":params}))
            .await?;
        loop {
            // RPC responses must be read from the wire directly. `next()` may
            // return a queued notification, which would otherwise be queued
            // forever while waiting for this response.
            let v = self.read_wire().await?;
            if v.get("method").is_none() && v["id"] == id {
                if !v["error"].is_null() {
                    anyhow::bail!("{method}: {}", v["error"])
                }
                return Ok(v["result"].clone());
            }
            // Notifications can arrive while an RPC request is in flight. Keep
            // them for the turn loop instead of silently dropping streamed data.
            if decline_requests && v.get("method").is_some() && v.get("id").is_some() {
                self.decline(&v).await?;
            } else {
                self.pending.push_back(v);
            }
        }
    }
    async fn decline(&mut self, v: &Value) -> Result<()> {
        self.send(
            json!({"id":v["id"],"error":{"code":-32601,"message":"Unavailable in side chat"}}),
        )
        .await
    }
    /// Standalone metadata queries have no turn stream to replay. Only the matching
    /// control reply may supply the requested data.
    async fn claude_control(&mut self, request: Value) -> Result<Value> {
        let id = request["request_id"]
            .as_str()
            .context("缺少控制请求编号")?
            .to_owned();
        self.send(request).await?;
        loop {
            let frame = self.next().await.context("读取会话信息时连接已关闭")?;
            if frame["type"] == "result"
                && let Some(reason) = ClaudeDiagnostics::default().finish(&frame)
            {
                anyhow::bail!("{reason}");
            }
            if frame["type"] == "control_response" && frame["response"]["request_id"] == id {
                return claude_control_body(&frame["response"]).cloned();
            }
        }
    }
    async fn init(&mut self) -> Result<()> {
        self.call("initialize",json!({"clientInfo":{"name":"fastvibe","title":"FastVibe","version":env!("CARGO_PKG_VERSION")}})).await?;
        self.send(json!({"method":"initialized"})).await
    }
}
fn claude_control_body(reply: &Value) -> Result<&Value> {
    anyhow::ensure!(
        reply["subtype"] == "success",
        "{}",
        reply["error"].as_str().unwrap_or("无法读取会话信息")
    );
    Ok(&reply["response"])
}

async fn run_process(
    id: HarnessId,
    exe: &str,
    task: CliTask,
    ctx: RunContext,
) -> Result<(RunState, Option<String>)> {
    let RunContext {
        events: tx,
        mut cancel,
        commands,
    } = ctx;
    let mut cmd = match &task {
        CliTask::Main(req) if id == HarnessId::Codex => {
            let mut cmd = Command::new(exe);
            cmd.arg("app-server").current_dir(&req.working_directory);
            cmd
        }
        CliTask::Main(req) => claude_command(exe, req),
        CliTask::Side(req) => req.command(id, exe),
    };
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn().with_context(|| {
        format!(
            "Could not start {}. Install and sign in to the CLI first",
            id.label()
        )
    })?;
    let stderr = child.stderr.take().unwrap();
    let diagnostic = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        let mut tail = String::new();
        while let Ok(Some(l)) = lines.next_line().await {
            tail.push_str(&l);
            tail.push('\n');
            if tail.len() > 16384 {
                tail = tail
                    .chars()
                    .rev()
                    .take(8192)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
            }
        }
        tail
    });
    let mut rpc = Rpc {
        stdin: Some(child.stdin.take().unwrap()),
        lines: BufReader::new(child.stdout.take().unwrap()).lines(),
        next: 0,
        pending: std::collections::VecDeque::new(),
    };
    let job = async {
        match &task {
            CliTask::Main(req) if id == HarnessId::Codex => {
                run_codex(&mut rpc, req, &tx, &commands).await
            }
            CliTask::Main(req) => run_claude(&mut rpc, req, &tx, &commands).await,
            CliTask::Side(req) => tokio::time::timeout(
                std::time::Duration::from_secs(180),
                req.run(id, &mut rpc, &tx),
            )
            .await
            .context("侧聊回答超时")?,
        }
    };
    let outcome = tokio::select! {
        result=job=> result,
        _=cancel.changed()=>Ok((RunState::Stopped,None)),
        _=tx.closed()=>Ok((RunState::Stopped,None)),
    };
    // Always reap both the harness and its tool subprocess group, including protocol failures.
    kill(&mut child).await;
    let diag = diagnostic.await.unwrap_or_default();
    let (state, error) = match outcome {
        Ok(result) => result,
        Err(e) => (
            RunState::Failed,
            Some(if diag.is_empty() {
                format!("{e:#}")
            } else {
                format!("{e:#}\n{diag}")
            }),
        ),
    };
    Ok((state, error))
}
struct CodexSession<'a> {
    parser: CodexParser,
    speed: Option<speed::LiveSpeed>,
    cache: cache::CodexCache,
    account_query: Option<(u64, String)>,
    pending: PendingRequests,
    tx: &'a async_channel::Sender<AgentEvent>,
    commands: &'a async_channel::Receiver<AgentCommand>,
    thread_id: Option<String>,
    turn_id: Option<String>,
    completed: Option<(RunState, Option<String>)>,
    planning: bool,
    plan: Option<model::Scoped<model::PlanView>>,
    thread_active: bool,
    steer_requests: std::collections::HashMap<u64, uuid::Uuid>,
}
impl CodexSession<'_> {
    async fn receive(&mut self, rpc: &mut Rpc) -> Result<Value> {
        loop {
            tokio::select! {
                v = rpc.next() => return v,
                command = self.commands.recv() => self.command(rpc, command?).await?,
            }
        }
    }

    async fn command(&mut self, rpc: &mut Rpc, command: AgentCommand) -> Result<()> {
        let AgentCommand::Steer {
            item_id,
            prompt,
            attachments,
        } = command
        else {
            return send_reply(rpc, &mut self.pending, command, self.tx).await;
        };
        let outcome = match (&self.thread_id, &self.turn_id) {
            _ if commands::parse(&prompt).is_some() => SteerOutcome::NextTurn,
            (Some(thread), Some(turn)) if self.completed.is_none() => {
                match input::NativeInput::Codex.content(&prompt, &attachments) {
                    Ok(input) => {
                        rpc.next += 1;
                        rpc.send(json!({
                            "id": rpc.next,
                            "method": "turn/steer",
                            "params": {"threadId": thread, "expectedTurnId": turn, "input": input}
                        }))
                        .await?;
                        self.steer_requests.insert(rpc.next, item_id);
                        return Ok(());
                    }
                    Err(e) => SteerOutcome::Rejected(e.to_string()),
                }
            }
            _ => SteerOutcome::NextTurn,
        };
        self.tx
            .send(AgentEvent::SteerResult { item_id, outcome })
            .await?;
        Ok(())
    }

    async fn dispatch(&mut self, v: &Value) -> Result<()> {
        if v.get("method").is_none()
            && self
                .account_query
                .as_ref()
                .is_some_and(|(id, _)| v["id"] == *id)
            && let Some((_, model)) = self.account_query.take()
        {
            // Only the provider class affects the tray. Never journal account details.
            if let Some(update) = self.cache.account(v, &model) {
                self.tx.send(update).await?;
            }
            return Ok(());
        }
        let wire = protocol::ProtocolEvent::codex(v);
        let relevant = wire
            .scope
            .session_id
            .as_ref()
            .is_none_or(|t| self.thread_id.as_ref().is_none_or(|id| id == t))
            && wire
                .scope
                .turn_id
                .as_ref()
                .is_none_or(|t| self.turn_id.as_ref().is_none_or(|id| id == t));
        let reading = if relevant {
            self.speed
                .as_mut()
                .and_then(|clock| clock.codex(v, clock.elapsed()))
        } else {
            None
        };
        let mut events = self.parser.parse(v);
        events.extend(reading);
        if relevant && self.thread_id.is_some() && wire.scope.session_id == self.thread_id {
            // Remember pre-start resume counters as a baseline. A new live turn
            // is the only source of a fresh cache timestamp.
            if self.speed.is_none() {
                self.cache.observe(v, None);
            } else if self.turn_id.is_some() && wire.scope.turn_id == self.turn_id {
                events.extend(self.cache.observe(v, Some(crate::repository::now_ms())));
            }
        }
        if relevant && wire.name == "thread/status/changed" {
            self.thread_active = v["params"]["status"]["type"] == "active";
        }
        if wire.name == "turn/started" && relevant && self.turn_id.is_none() {
            self.turn_id.clone_from(&wire.scope.turn_id);
        }
        if v.get("method").is_none()
            && let Some(item_id) = v["id"]
                .as_u64()
                .and_then(|id| self.steer_requests.remove(&id))
        {
            let outcome = if v["error"].is_object() {
                let message = v["error"]["message"]
                    .as_str()
                    .unwrap_or("本次运行未接受消息");
                if v["error"]["code"].as_i64() == Some(-32600)
                    && message.to_lowercase().contains("turn")
                {
                    SteerOutcome::NextTurn
                } else {
                    SteerOutcome::Rejected(message.to_owned())
                }
            } else if v["result"]["turnId"].as_str().is_some()
                && v["result"]["turnId"].as_str() == self.turn_id.as_deref()
            {
                SteerOutcome::Accepted
            } else {
                SteerOutcome::Rejected("无法确认消息是否已送达".into())
            };
            events.push(AgentEvent::SteerResult { item_id, outcome });
        }
        if !relevant {
            let foreign_thread = wire
                .scope
                .session_id
                .as_ref()
                .is_some_and(|id| self.thread_id.as_ref().is_some_and(|root| root != id));
            if foreign_thread {
                projection::retain_scoped_output(&mut events, &wire.scope);
            } else {
                events.retain(|e| matches!(e, AgentEvent::Protocol(_)));
            }
        }
        for event in events {
            if self.planning
                && let AgentEvent::Normalized(event) = &event
                && let model::Change::Plan(plan) = &event.change
                && !plan.is_checklist(&event.scope)
                && plan.final_
                && !plan.text.trim().is_empty()
                && event.scope.session_id == self.thread_id
                && event.scope.is_root(self.thread_id.as_deref())
            {
                self.plan = Some(model::Scoped {
                    scope: event.scope.clone(),
                    value: plan.clone(),
                });
            }
            if let AgentEvent::TurnCompleted { state, error } = &event {
                self.completed = Some((*state, error.clone()));
            }
            self.tx.send(event).await?;
        }
        for event in self.pending.observe(HarnessId::Codex, v) {
            self.tx.send(event).await?;
        }
        Ok(())
    }
    /// Dispatch requests/notifications even before an RPC acknowledgement. Some
    /// servers await a host response before acknowledging turn/start.
    async fn call(&mut self, rpc: &mut Rpc, method: &str, params: Value) -> Result<Value> {
        rpc.next += 1;
        let id = rpc.next;
        if matches!(
            method,
            "turn/start" | "review/start" | "thread/compact/start"
        ) || (method == "thread/goal/set" && params["status"] == "active")
        {
            self.speed = Some(speed::LiveSpeed::new());
        }
        rpc.send(json!({"id":id,"method":method,"params":params}))
            .await?;
        loop {
            let v = self.receive(rpc).await?;
            self.dispatch(&v).await?;
            if v.get("method").is_none() && v["id"] == id {
                if !v["error"].is_null() {
                    anyhow::bail!("{method}: {}", v["error"]);
                }
                return Ok(v["result"].clone());
            }
        }
    }
}
async fn run_codex(
    rpc: &mut Rpc,
    req: &AgentRequest,
    tx: &async_channel::Sender<AgentEvent>,
    commands: &async_channel::Receiver<AgentCommand>,
) -> Result<(RunState, Option<String>)> {
    let mut session = CodexSession {
        parser: CodexParser::default(),
        speed: None,
        cache: Default::default(),
        account_query: None,
        pending: PendingRequests::default(),
        tx,
        commands,
        thread_id: req.session_id.clone(),
        turn_id: None,
        completed: None,
        planning: false,
        plan: None,
        thread_active: false,
        steer_requests: Default::default(),
    };
    session.call(rpc, "initialize", json!({"clientInfo":{"name":"fastvibe","title":"FastVibe","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}})).await?;
    rpc.send(json!({"method":"initialized"})).await?;
    let model = req
        .model
        .as_deref()
        .filter(|x| !x.is_empty() && *x != "default");
    let permissions = approval::codex_policy(&req.config);
    let mut params = json!({
        "cwd": req.working_directory,
        "model": model,
        "approvalPolicy": permissions.policy,
        "approvalsReviewer": permissions.reviewer,
        "sandbox": permissions.sandbox
    });
    let method = if let Some(id) = &req.session_id {
        params["threadId"] = json!(id);
        "thread/resume"
    } else {
        "thread/start"
    };
    let thread = session.call(rpc, method, params).await?;
    let id = thread["thread"]["id"]
        .as_str()
        .context("Codex omitted thread.id")?
        .to_owned();
    session.thread_id = Some(id.clone());
    tx.send(AgentEvent::SessionReady(id.clone())).await?;
    tx.send(AgentEvent::Configuration {
        model: protocol::string(&thread["model"]).or_else(|| req.model.clone()),
        provider: protocol::string(&thread["modelProvider"]),
        config: req.config.clone(),
    })
    .await?;
    tx.send(codex::state(RunState::Running)).await?;
    if thread["modelProvider"] == "openai" {
        rpc.next += 1;
        session.account_query = Some((
            rpc.next,
            thread["model"]
                .as_str()
                .or(model)
                .unwrap_or_default()
                .to_owned(),
        ));
        // An older server may decline this optional read. Sending a turn never waits for it.
        rpc.send(json!({"id":rpc.next,"method":"account/read","params":{"refreshToken":false}}))
            .await?;
    }
    if commands::start(&mut session, rpc, req, &thread, &id).await? {
        return Ok((RunState::Completed, None));
    }
    loop {
        if let Some(result) = session.completed.take() {
            if result.0 == RunState::Completed
                && let Some(plan) = session.plan.take()
                && plan.scope.turn_id.is_some()
                && plan.scope.turn_id == session.turn_id
                && let Some(review) = codex::plan_review(plan)
            {
                tx.send(review).await?;
            }
            return Ok(result);
        }
        let v = session.receive(rpc).await?;
        session.dispatch(&v).await?;
    }
}
async fn send_reply(
    rpc: &mut Rpc,
    pending: &mut PendingRequests,
    command: AgentCommand,
    tx: &async_channel::Sender<AgentEvent>,
) -> Result<()> {
    match pending.reply(command) {
        Ok((wire, events)) => {
            rpc.send(wire).await?;
            for e in events {
                tx.send(e).await?;
            }
        }
        Err(e) => {
            tx.send(AgentEvent::Notice {
                retry: None,
                level: NoticeLevel::Warning,
                text: e.to_string(),
            })
            .await?;
        }
    }
    Ok(())
}
async fn run_claude(
    rpc: &mut Rpc,
    req: &AgentRequest,
    tx: &async_channel::Sender<AgentEvent>,
    commands: &async_channel::Receiver<AgentCommand>,
) -> Result<(RunState, Option<String>)> {
    // Keep stdin alive for control responses throughout the turn.
    rpc.send(commands::claude_initialize()).await?;
    let mut initialized = false;
    let mut context_reads = context::LiveReads::default();
    let mut catalog = Vec::new();
    let mut terminal_commands = std::collections::HashSet::new();
    let mut parser = ClaudeParser::for_session(req.session_id.clone());
    let mut speed: Option<speed::LiveSpeed> = None;
    let mut cache = cache::ClaudeCache::default();
    let mut allow_result_cache = false;
    let mut pending = PendingRequests::default();
    let mut steering = std::collections::HashSet::<uuid::Uuid>::new();
    tx.send(AgentEvent::Configuration {
        model: req.model.clone(),
        provider: None,
        config: req.config.clone(),
    })
    .await?;
    tx.send(codex::state(RunState::Running)).await?;
    enum Incoming {
        Frame(Value),
        Command(AgentCommand),
    }
    loop {
        let received = tokio::select! {
            v = rpc.next() => Incoming::Frame(v?),
            command = commands.recv() => Incoming::Command(command?),
            _ = context_reads.deadline() => {
                context_reads.settle(Err("读取上下文超时".into()));
                continue;
            }
        };
        let v = match received {
            Incoming::Frame(frame) => frame,
            Incoming::Command(AgentCommand::ReadContext(query)) => {
                context_reads.request(rpc, query, initialized).await?;
                continue;
            }
            Incoming::Command(AgentCommand::Steer {
                item_id,
                prompt,
                attachments,
            }) => {
                let outcome = if initialized && !commands::offered(&prompt, &catalog) {
                    match input::NativeInput::Claude.content(&prompt, &attachments) {
                        Ok(content) => {
                            parser.record_user_input(item_id.to_string(), &content);
                            rpc.send(json!({
                                "type": "user",
                                "uuid": item_id,
                                "session_id": parser.session_id().unwrap_or(""),
                                "parent_tool_use_id": null,
                                "priority": "now",
                                "message": {"role": "user", "content":content}
                            }))
                            .await?;
                            steering.insert(item_id);
                            continue;
                        }
                        Err(e) => SteerOutcome::Rejected(e.to_string()),
                    }
                } else {
                    SteerOutcome::NextTurn
                };
                tx.send(AgentEvent::SteerResult { item_id, outcome })
                    .await?;
                continue;
            }
            Incoming::Command(other) => {
                send_reply(rpc, &mut pending, other, tx).await?;
                continue;
            }
        };
        let root = parser.is_root(&v);
        if !root || v["isSidechain"] == true || v["isReplay"] == true || v["is_replay"] == true {
            // A result alone can then include history or delegated usage.
            allow_result_cache = false;
        }
        if root && context_reads.observe(&v, &req.working_directory) {
            // This is a solicited read for the context panel, independent of the turn.
            continue;
        }
        if root
            && let Some(updated) =
                commands::claude_catalog_update(&v, &catalog, &mut terminal_commands)
            && updated != catalog
        {
            catalog = updated;
            tx.send(AgentEvent::SessionEdit(SessionEdit::Commands(
                catalog.clone(),
            )))
            .await?;
        }
        let ack = if root && v["type"] == "user" {
            v["uuid"]
                .as_str()
                .and_then(|id| id.parse::<uuid::Uuid>().ok())
                .filter(|key| steering.remove(key))
        } else {
            None
        };
        let mut completed = None;
        let reading = if root {
            speed
                .as_mut()
                .and_then(|clock| clock.claude(&v, clock.elapsed()))
        } else {
            None
        };
        let parsed = parser.parse(&v);
        if root && speed.is_some() {
            if let Some(cache_event) =
                cache.observe(&v, crate::repository::now_ms(), allow_result_cache)
            {
                tx.send(cache_event).await?;
            }
            if v["type"] == "result"
                && cache.missing_ttl()
                && let Some(id) = parser.session_id()
                && let Some(ttl) =
                    cache::transcript_ttl(req.working_directory.clone(), id.to_owned()).await
                && let Some(cache_event) = cache.with_ttl(ttl)
            {
                tx.send(cache_event).await?;
            }
        }
        for e in parsed.into_iter().chain(reading) {
            if let AgentEvent::TurnCompleted { state, error } = &e {
                completed = Some((*state, error.clone()));
            }
            tx.send(e).await?;
        }
        if let Some(item_id) = ack {
            tx.send(AgentEvent::SteerResult {
                item_id,
                outcome: SteerOutcome::Accepted,
            })
            .await?;
        }
        for e in pending.observe(HarnessId::ClaudeCode, &v) {
            tx.send(e).await?;
        }
        if v["type"] == "control_response"
            && v["response"]["request_id"] == "fastvibe-initialize"
            && v["response"]["subtype"] == "error"
        {
            anyhow::bail!("Claude initialization failed: {}", v["response"]["error"]);
        }
        if v["type"] == "control_response"
            && v["response"]["request_id"] == "fastvibe-initialize"
            && v["response"]["subtype"] == "success"
            && !initialized
        {
            initialized = true;
            // A CLI command must reach the SDK as a leading command, even when prepare()
            // prefixed local conversation history for a newly created native session.
            let current = req
                .prompt
                .get(req.history_prefix_len..)
                .context("无效的会话历史范围")?;
            let builtin = commands::offered(current, &catalog);
            let content = if builtin {
                let attachments = req
                    .attachments
                    .get(req.history_attachments_len..)
                    .context("无效的附件范围")?;
                input::NativeInput::Claude.content(current.trim_start(), attachments)?
            } else {
                input::NativeInput::Claude.encode(req)?
            };
            let uuid = uuid::Uuid::new_v4().to_string();
            parser.record_user_input(uuid.clone(), &content);
            speed = Some(speed::LiveSpeed::new());
            allow_result_cache = !builtin;
            rpc.send(json!({"type":"user","uuid":uuid,"session_id":req.session_id.as_deref().unwrap_or(""),"parent_tool_use_id":null,"message":{"role":"user","content":content}})).await?;
            if !builtin && req.history_prefix_len > 0 {
                tx.send(AgentEvent::SessionEdit(SessionEdit::HistoryDelivered))
                    .await?;
            }
        }
        if let Some(result) = completed {
            return Ok(result);
        }
    }
}

/// Ask the installed Codex registry, including custom provider models. No static model names.
pub fn discover_codex_models() -> async_channel::Receiver<Result<Vec<ModelSpec>, String>> {
    discover_codex_models_with("codex".into())
}

fn discover_codex_models_with(
    executable: String,
) -> async_channel::Receiver<Result<Vec<ModelSpec>, String>> {
    metadata::read(
        HarnessId::Codex,
        executable,
        None,
        std::time::Duration::from_secs(25),
        "Codex model discovery timed out",
        async |rpc| {
            rpc.init().await?;
            let mut models = vec![];
            let mut cursor = Value::Null;
            loop {
                let v = rpc
                    .call("model/list", json!({"cursor":cursor,"limit":100}))
                    .await?;
                models.extend(
                    v["data"]
                        .as_array()
                        .context("Codex omitted models")?
                        .iter()
                        .filter_map(catalog::codex_model),
                );
                cursor = v["nextCursor"].clone();
                if cursor.is_null() {
                    break;
                }
            }
            catalog::mark_older_versions(&mut models);
            Ok::<_, anyhow::Error>(models)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_owns_model_and_reasoning_catalog() {
        let claude = ClaudeCodeHarness::default();
        let models = claude.model_catalog();
        assert!(models.iter().any(|model| model.id == "sonnet"));
        assert!(
            models
                .iter()
                .find(|model| model.id == "sonnet")
                .is_some_and(|model| model.reasoning.iter().any(|effort| effort == "max"))
        );
        let discovered = claude.discover_models().recv_blocking().unwrap().unwrap();
        assert_eq!(discovered, models);
    }

    #[test]
    fn claude_command_respects_approval_mode() {
        let mut req = AgentRequest {
            history_prefix_len: 0,
            history_attachments_len: 0,
            prompt: "hi".into(),
            attachments: Vec::new(),
            working_directory: "/tmp".into(),
            session_id: None,
            model: None,
            reasoning: None,
            config: Default::default(),
        };
        let ask_cmd = claude_command("claude", &req);
        assert!(
            !ask_cmd
                .as_std()
                .get_args()
                .any(|a| a == "--dangerously-skip-permissions")
        );

        req.config
            .insert("approval_mode".into(), ConfigValue::String("auto".into()));
        let auto_cmd = claude_command("claude", &req);
        assert!(
            auto_cmd
                .as_std()
                .get_args()
                .any(|a| a == "--dangerously-skip-permissions")
        );
    }
}
