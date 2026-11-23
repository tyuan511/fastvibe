//! Versioned wire event discriminants. Unknown variants remain lossless.
use super::HarnessId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodexNotification {
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "thread/started")]
    ThreadStarted,
    #[serde(rename = "thread/status/changed")]
    ThreadStatusChanged,
    #[serde(rename = "thread/readState/changed")]
    ThreadReadStateChanged,
    #[serde(rename = "thread/archived")]
    ThreadArchived,
    #[serde(rename = "thread/deleted")]
    ThreadDeleted,
    #[serde(rename = "thread/unarchived")]
    ThreadUnarchived,
    #[serde(rename = "thread/closed")]
    ThreadClosed,
    #[serde(rename = "thread/reverted")]
    ThreadReverted,
    #[serde(rename = "skills/changed")]
    SkillsChanged,
    #[serde(rename = "thread/name/updated")]
    ThreadNameUpdated,
    #[serde(rename = "thread/section/changed")]
    ThreadSectionChanged,
    #[serde(rename = "thread/attachment/updated")]
    ThreadAttachmentUpdated,
    #[serde(rename = "thread/goal/updated")]
    ThreadGoalUpdated,
    #[serde(rename = "thread/prediction/updated")]
    ThreadPredictionUpdated,
    #[serde(rename = "thread/goal/cleared")]
    ThreadGoalCleared,
    #[serde(rename = "thread/queue/changed")]
    ThreadQueueChanged,
    #[serde(rename = "project/changed")]
    ProjectChanged,
    #[serde(rename = "thread/project/updated")]
    ThreadProjectUpdated,
    #[serde(rename = "thread/environment/connected")]
    ThreadEnvironmentConnected,
    #[serde(rename = "thread/environment/disconnected")]
    ThreadEnvironmentDisconnected,
    #[serde(rename = "thread/settings/updated")]
    ThreadSettingsUpdated,
    #[serde(rename = "thread/tokenUsage/updated")]
    ThreadTokenUsageUpdated,
    #[serde(rename = "turn/started")]
    TurnStarted,
    #[serde(rename = "hook/started")]
    HookStarted,
    #[serde(rename = "turn/completed")]
    TurnCompleted,
    #[serde(rename = "hook/completed")]
    HookCompleted,
    #[serde(rename = "turn/diff/updated")]
    TurnDiffUpdated,
    #[serde(rename = "turn/plan/updated")]
    TurnPlanUpdated,
    #[serde(rename = "item/started")]
    ItemStarted,
    #[serde(rename = "item/autoApprovalReview/started")]
    ItemAutoApprovalReviewStarted,
    #[serde(rename = "item/autoApprovalReview/completed")]
    ItemAutoApprovalReviewCompleted,
    #[serde(rename = "autoApprovalReview/strictReviewRequired")]
    AutoApprovalReviewStrictReviewRequired,
    #[serde(rename = "item/completed")]
    ItemCompleted,
    #[serde(rename = "rawResponseItem/completed")]
    RawResponseItemCompleted,
    #[serde(rename = "rawResponse/completed")]
    RawResponseCompleted,
    #[serde(rename = "item/agentMessage/delta")]
    ItemAgentMessageDelta,
    #[serde(rename = "item/plan/delta")]
    ItemPlanDelta,
    #[serde(rename = "command/exec/outputDelta")]
    CommandExecOutputDelta,
    #[serde(rename = "process/outputDelta")]
    ProcessOutputDelta,
    #[serde(rename = "process/exited")]
    ProcessExited,
    #[serde(rename = "item/commandExecution/outputDelta")]
    ItemCommandExecutionOutputDelta,
    #[serde(rename = "item/commandExecution/terminalInteraction")]
    ItemCommandExecutionTerminalInteraction,
    #[serde(rename = "item/fileChange/outputDelta")]
    ItemFileChangeOutputDelta,
    #[serde(rename = "item/fileChange/patchUpdated")]
    ItemFileChangePatchUpdated,
    #[serde(rename = "serverRequest/resolved")]
    ServerRequestResolved,
    #[serde(rename = "item/mcpToolCall/progress")]
    ItemMcpToolCallProgress,
    #[serde(rename = "mcpServer/oauthLogin/completed")]
    McpServerOauthLoginCompleted,
    #[serde(rename = "mcpServer/startupStatus/updated")]
    McpServerStartupStatusUpdated,
    #[serde(rename = "mcpServer/event/stream/notification")]
    McpServerEventStreamNotification,
    #[serde(rename = "account/updated")]
    AccountUpdated,
    #[serde(rename = "account/gatewayOAuth/changed")]
    AccountGatewayOAuthChanged,
    #[serde(rename = "account/rateLimits/updated")]
    AccountRateLimitsUpdated,
    #[serde(rename = "app/list/updated")]
    AppListUpdated,
    #[serde(rename = "remoteControl/status/changed")]
    RemoteControlStatusChanged,
    #[serde(rename = "externalAgentConfig/import/progress")]
    ExternalAgentConfigImportProgress,
    #[serde(rename = "externalAgentConfig/import/completed")]
    ExternalAgentConfigImportCompleted,
    #[serde(rename = "fs/changed")]
    FsChanged,
    #[serde(rename = "item/reasoning/summaryTextDelta")]
    ItemReasoningSummaryTextDelta,
    #[serde(rename = "item/reasoning/summaryPartAdded")]
    ItemReasoningSummaryPartAdded,
    #[serde(rename = "item/reasoning/textDelta")]
    ItemReasoningTextDelta,
    #[serde(rename = "thread/compacted")]
    ThreadCompacted,
    #[serde(rename = "model/rerouted")]
    ModelRerouted,
    #[serde(rename = "model/verification")]
    ModelVerification,
    #[serde(rename = "modelProvider/authRecoveryStarted")]
    ModelProviderAuthRecoveryStarted,
    #[serde(rename = "modelProvider/authRecoveryCompleted")]
    ModelProviderAuthRecoveryCompleted,
    #[serde(rename = "turn/moderationMetadata")]
    TurnModerationMetadata,
    #[serde(rename = "model/safetyBuffering/updated")]
    ModelSafetyBufferingUpdated,
    #[serde(rename = "warning")]
    Warning,
    #[serde(rename = "guardianWarning")]
    GuardianWarning,
    #[serde(rename = "deprecationNotice")]
    DeprecationNotice,
    #[serde(rename = "configWarning")]
    ConfigWarning,
    #[serde(rename = "fuzzyFileSearch/sessionUpdated")]
    FuzzyFileSearchSessionUpdated,
    #[serde(rename = "fuzzyFileSearch/sessionCompleted")]
    FuzzyFileSearchSessionCompleted,
    #[serde(rename = "thread/realtime/started")]
    ThreadRealtimeStarted,
    #[serde(rename = "thread/realtime/itemAdded")]
    ThreadRealtimeItemAdded,
    #[serde(rename = "thread/realtime/item/started")]
    ThreadRealtimeItemStarted,
    #[serde(rename = "thread/realtime/item/transcript/delta")]
    ThreadRealtimeItemTranscriptDelta,
    #[serde(rename = "thread/realtime/item/completed")]
    ThreadRealtimeItemCompleted,
    #[serde(rename = "thread/realtime/transcript/delta")]
    ThreadRealtimeTranscriptDelta,
    #[serde(rename = "thread/realtime/transcript/done")]
    ThreadRealtimeTranscriptDone,
    #[serde(rename = "thread/realtime/outputAudio/delta")]
    ThreadRealtimeOutputAudioDelta,
    #[serde(rename = "thread/realtime/sdp")]
    ThreadRealtimeSdp,
    #[serde(rename = "thread/realtime/error")]
    ThreadRealtimeError,
    #[serde(rename = "thread/realtime/closed")]
    ThreadRealtimeClosed,
    #[serde(rename = "windows/worldWritableWarning")]
    WindowsWorldWritableWarning,
    #[serde(rename = "windowsSandbox/setupCompleted")]
    WindowsSandboxSetupCompleted,
    #[serde(rename = "account/login/completed")]
    AccountLoginCompleted,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodexRequest {
    #[serde(rename = "item/commandExecution/requestApproval")]
    ItemCommandExecutionRequestApproval,
    #[serde(rename = "item/fileChange/requestApproval")]
    ItemFileChangeRequestApproval,
    #[serde(rename = "item/tool/requestUserInput")]
    ItemToolRequestUserInput,
    #[serde(rename = "mcpServer/elicitation/request")]
    McpServerElicitationRequest,
    #[serde(rename = "item/permissions/requestApproval")]
    ItemPermissionsRequestApproval,
    #[serde(rename = "item/tool/call")]
    ItemToolCall,
    #[serde(rename = "account/chatgptAuthTokens/refresh")]
    AccountChatgptAuthTokensRefresh,
    #[serde(rename = "attestation/generate")]
    AttestationGenerate,
    #[serde(rename = "currentTime/read")]
    CurrentTimeRead,
    #[serde(rename = "applyPatchApproval")]
    ApplyPatchApproval,
    #[serde(rename = "execCommandApproval")]
    ExecCommandApproval,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodexItemKind {
    #[serde(rename = "userMessage")]
    UserMessage,
    #[serde(rename = "hookPrompt")]
    HookPrompt,
    #[serde(rename = "agentMessage")]
    AgentMessage,
    #[serde(rename = "functionCallOutput")]
    FunctionCallOutput,
    #[serde(rename = "plan")]
    Plan,
    #[serde(rename = "reasoning")]
    Reasoning,
    #[serde(rename = "commandExecution")]
    CommandExecution,
    #[serde(rename = "fileChange")]
    FileChange,
    #[serde(rename = "mcpToolCall")]
    McpToolCall,
    #[serde(rename = "dynamicToolCall")]
    DynamicToolCall,
    #[serde(rename = "collabAgentToolCall")]
    CollabAgentToolCall,
    #[serde(rename = "subAgentActivity")]
    SubAgentActivity,
    #[serde(rename = "webSearch")]
    WebSearch,
    #[serde(rename = "imageView")]
    ImageView,
    #[serde(rename = "sleep")]
    Sleep,
    #[serde(rename = "imageGeneration")]
    ImageGeneration,
    #[serde(rename = "enteredReviewMode")]
    EnteredReviewMode,
    #[serde(rename = "exitedReviewMode")]
    ExitedReviewMode,
    #[serde(rename = "contextCompaction")]
    ContextCompaction,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClaudeMessageKind {
    #[serde(rename = "active_goal")]
    ActiveGoal,
    #[serde(rename = "assistant")]
    Assistant,
    #[serde(rename = "auth_status")]
    AuthStatus,
    #[serde(rename = "control_cancel_request")]
    ControlCancelRequest,
    #[serde(rename = "control_request")]
    ControlRequest,
    #[serde(rename = "control_response")]
    ControlResponse,
    #[serde(rename = "conversation_reset")]
    ConversationReset,
    #[serde(rename = "keep_alive")]
    KeepAlive,
    #[serde(rename = "prompt_suggestion")]
    PromptSuggestion,
    #[serde(rename = "rate_limit_event")]
    RateLimitEvent,
    #[serde(rename = "result")]
    Result,
    #[serde(rename = "stream_event")]
    StreamEvent,
    #[serde(rename = "system/api_retry")]
    SystemApiRetry,
    #[serde(rename = "system/background_tasks_changed")]
    SystemBackgroundTasksChanged,
    #[serde(rename = "system/commands_changed")]
    SystemCommandsChanged,
    #[serde(rename = "system/compact_boundary")]
    SystemCompactBoundary,
    #[serde(rename = "system/control_request_progress")]
    SystemControlRequestProgress,
    #[serde(rename = "system/elicitation_complete")]
    SystemElicitationComplete,
    #[serde(rename = "system/files_persisted")]
    SystemFilesPersisted,
    #[serde(rename = "system/hook_progress")]
    SystemHookProgress,
    #[serde(rename = "system/hook_response")]
    SystemHookResponse,
    #[serde(rename = "system/hook_started")]
    SystemHookStarted,
    #[serde(rename = "system/informational")]
    SystemInformational,
    #[serde(rename = "system/init")]
    SystemInit,
    #[serde(rename = "system/local_command_output")]
    SystemLocalCommandOutput,
    #[serde(rename = "system/memory_recall")]
    SystemMemoryRecall,
    #[serde(rename = "system/mirror_error")]
    SystemMirrorError,
    #[serde(rename = "system/model_refusal_fallback")]
    SystemModelRefusalFallback,
    #[serde(rename = "system/model_refusal_no_fallback")]
    SystemModelRefusalNoFallback,
    #[serde(rename = "system/notification")]
    SystemNotification,
    #[serde(rename = "system/permission_denied")]
    SystemPermissionDenied,
    #[serde(rename = "system/plugin_install")]
    SystemPluginInstall,
    #[serde(rename = "system/session_state_changed")]
    SystemSessionStateChanged,
    #[serde(rename = "system/session_writes_lost")]
    SystemSessionWritesLost,
    #[serde(rename = "system/status")]
    SystemStatus,
    #[serde(rename = "system/task_notification")]
    SystemTaskNotification,
    #[serde(rename = "system/task_progress")]
    SystemTaskProgress,
    #[serde(rename = "system/task_started")]
    SystemTaskStarted,
    #[serde(rename = "system/task_updated")]
    SystemTaskUpdated,
    #[serde(rename = "system/thinking_tokens")]
    SystemThinkingTokens,
    #[serde(rename = "system/worker_shutting_down")]
    SystemWorkerShuttingDown,
    #[serde(rename = "tool_progress")]
    ToolProgress,
    #[serde(rename = "tool_use_summary")]
    ToolUseSummary,
    #[serde(rename = "user")]
    User,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClaudeStreamKind {
    #[serde(rename = "message_start")]
    MessageStart,
    #[serde(rename = "message_delta")]
    MessageDelta,
    #[serde(rename = "message_stop")]
    MessageStop,
    #[serde(rename = "content_block_start")]
    ContentBlockStart,
    #[serde(rename = "content_block_delta")]
    ContentBlockDelta,
    #[serde(rename = "content_block_stop")]
    ContentBlockStop,
    #[serde(rename = "ping")]
    Ping,
    #[serde(rename = "error")]
    Error,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClaudeDeltaKind {
    #[serde(rename = "text_delta")]
    TextDelta,
    #[serde(rename = "thinking_delta")]
    ThinkingDelta,
    #[serde(rename = "signature_delta")]
    SignatureDelta,
    #[serde(rename = "input_json_delta")]
    InputJsonDelta,
    #[serde(rename = "citations_delta")]
    CitationsDelta,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeControlKind {
    CanUseTool,
    Elicitation,
    HookCallback,
    McpMessage,
    RequestUserDialog,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireEventKind {
    CodexNotification(CodexNotification),
    CodexRequest(CodexRequest),
    CodexResponse,
    Claude(ClaudeMessageKind),
    Invalid,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventScope {
    pub session_id: Option<String>,
    pub turn_id: Option<String>,
    pub item_id: Option<String>,
    pub message_id: Option<String>,
    pub parent_tool_use_id: Option<String>,
    pub agent_id: Option<String>,
    pub request_id: Option<String>,
    pub event_id: Option<String>,
    pub task_id: Option<String>,
}
/// One per incoming frame, before its normalized projections. Persist this for
/// replay/diagnostics and provider extensions; do not render it as chat text.
/// `payload` preserves optional/new fields, multimodal content, signatures and
/// provider-specific metadata. UI uses normalized events and typed discriminants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProtocolEvent {
    pub harness: HarnessId,
    pub kind: WireEventKind,
    pub name: String,
    pub scope: EventScope,
    pub item_kind: Option<CodexItemKind>,
    pub stream_kind: Option<ClaudeStreamKind>,
    pub delta_kind: Option<ClaudeDeltaKind>,
    pub control_kind: Option<ClaudeControlKind>,
    pub payload: Value,
}
pub(crate) fn string(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}
/// New-session input echoes carry an empty SDK session ID until it is assigned.
pub(super) fn claude_session(v: &Value) -> Option<&str> {
    v["session_id"].as_str().filter(|id| !id.is_empty())
}
pub(crate) fn decoded<T: serde::de::DeserializeOwned>(name: &str) -> T {
    serde_json::from_value(Value::String(name.into())).expect("string discriminator")
}
// The short display summary omits routing fields. The journal retains the whole envelope.
fn task_notification_text(text: &str) -> Option<&str> {
    let text = text.trim();
    let body = text
        .strip_prefix("<task-notification>")
        .and_then(|s| s.strip_suffix("</task-notification>"))
        .unwrap_or(text)
        .trim();
    let summary = body
        .split_once("<summary>")
        .and_then(|(_, tail)| tail.split_once("</summary>"))
        .map_or(body, |(value, _)| value)
        .trim();
    (!summary.is_empty() && !summary.contains(['<', '>'])).then_some(summary)
}

impl ProtocolEvent {
    pub fn is_service_error(&self) -> bool {
        matches!(
            self.kind,
            WireEventKind::Claude(ClaudeMessageKind::Assistant)
        ) && super::ClaudeDiagnostics::synthetic_error(&self.payload)
    }
    /// A background task can wake the conversation through a user envelope.
    /// The origin distinguishes that event from a person quoting the same markup.
    pub fn is_background_task_notification(&self) -> bool {
        matches!(self.kind, WireEventKind::Claude(ClaudeMessageKind::User))
            && self.payload["origin"]["kind"] == "task-notification"
    }

    /// Human-readable text supplied by a native event, when present. Unknown
    /// envelopes and binary/signature deltas remain available in the journal.
    pub fn display_text(&self) -> Option<&str> {
        let text = match &self.kind {
            WireEventKind::CodexNotification(kind) => {
                use CodexNotification as N;
                let p = &self.payload["params"];
                match kind {
                    N::ItemAgentMessageDelta
                    | N::ItemReasoningTextDelta
                    | N::ItemReasoningSummaryTextDelta
                    | N::ItemCommandExecutionOutputDelta
                    | N::ItemFileChangeOutputDelta
                    | N::ItemPlanDelta => p["delta"].as_str(),
                    N::Error | N::ThreadRealtimeError => p["error"]["message"]
                        .as_str()
                        .or_else(|| p["message"].as_str()),
                    N::Warning | N::GuardianWarning | N::ConfigWarning | N::DeprecationNotice => {
                        p["message"].as_str().or_else(|| p["summary"].as_str())
                    }
                    N::ItemStarted | N::ItemCompleted => p["item"]["text"]
                        .as_str()
                        .or_else(|| p["item"]["command"].as_str()),
                    N::ThreadGoalUpdated => p["goal"]["objective"].as_str(),
                    N::ModelRerouted => p["toModel"].as_str(),
                    N::HookStarted | N::HookCompleted => p["run"]["statusMessage"]
                        .as_str()
                        .or_else(|| p["run"]["name"].as_str()),
                    _ => None,
                }
            }
            WireEventKind::CodexRequest(CodexRequest::McpServerElicitationRequest) => {
                let p = &self.payload["params"];
                if p["mode"] == "openai/userVerification" {
                    p["description"].as_str()
                } else {
                    p["message"].as_str()
                }
            }
            WireEventKind::Claude(kind) => {
                use ClaudeMessageKind as C;
                let p = &self.payload;
                match kind {
                    C::ControlRequest
                        if self.control_kind == Some(ClaudeControlKind::Elicitation) =>
                    {
                        p["request"]["message"].as_str()
                    }
                    C::SystemElicitationComplete => p["mcp_server_name"].as_str(),
                    C::StreamEvent => match self.delta_kind {
                        Some(ClaudeDeltaKind::TextDelta) => p["event"]["delta"]["text"].as_str(),
                        Some(ClaudeDeltaKind::ThinkingDelta) => {
                            p["event"]["delta"]["thinking"].as_str()
                        }
                        _ => p["event"]["error"]["message"].as_str(),
                    },
                    C::Assistant | C::User => {
                        let content = &p["message"]["content"];
                        let first = content.as_str().or_else(|| {
                            content
                                .as_array()?
                                .iter()
                                .filter(|b| b["type"] == "text")
                                .filter_map(|b| b["text"].as_str())
                                .find(|t| !t.trim().is_empty())
                        });
                        if self.is_background_task_notification() {
                            first.and_then(task_notification_text)
                        } else {
                            first.or_else(|| p["error"].as_str())
                        }
                    }
                    C::Result => p["result"].as_str(),
                    C::ToolUseSummary => p["summary"].as_str(),
                    C::SystemInformational
                    | C::SystemNotification
                    | C::SystemApiRetry
                    | C::SystemTaskNotification
                    | C::SystemLocalCommandOutput => p["content"]
                        .as_str()
                        .or_else(|| p["text"].as_str())
                        .or_else(|| p["summary"].as_str()),
                    _ => None,
                }
            }
            _ => None,
        };
        text.filter(|s| !s.trim().is_empty())
    }
    pub fn codex(v: &Value) -> Self {
        let name = v["method"].as_str().unwrap_or("");
        let p = &v["params"];
        Self {
            harness: HarnessId::Codex,
            kind: if !name.is_empty() {
                if v.get("id").is_some() {
                    WireEventKind::CodexRequest(decoded(name))
                } else {
                    WireEventKind::CodexNotification(decoded(name))
                }
            } else if v.get("id").is_some() {
                WireEventKind::CodexResponse
            } else {
                WireEventKind::Invalid
            },
            name: name.into(),
            scope: EventScope {
                session_id: string(&p["threadId"]).or_else(|| string(&p["thread"]["id"])),
                // A thread ID routes the event; it does not identify a child agent.
                turn_id: string(&p["turnId"]).or_else(|| string(&p["turn"]["id"])),
                item_id: string(&p["itemId"]).or_else(|| string(&p["item"]["id"])),
                request_id: v.get("id").map(Value::to_string),
                ..Default::default()
            },
            item_kind: p["item"]["type"].as_str().map(decoded),
            stream_kind: None,
            delta_kind: None,
            control_kind: None,
            payload: v.clone(),
        }
    }
    pub fn claude(v: &Value) -> Self {
        let typ = v["type"].as_str().unwrap_or("");
        let name = if typ == "system" {
            format!("system/{}", v["subtype"].as_str().unwrap_or(""))
        } else {
            typ.into()
        };
        Self {
            harness: HarnessId::ClaudeCode,
            kind: if typ.is_empty() {
                WireEventKind::Invalid
            } else {
                WireEventKind::Claude(decoded(&name))
            },
            name,
            scope: EventScope {
                session_id: claude_session(v).map(str::to_owned),
                message_id: string(&v["message"]["id"])
                    .or_else(|| string(&v["event"]["message"]["id"])),
                parent_tool_use_id: string(&v["parent_tool_use_id"]),
                agent_id: string(&v["agent_id"]),
                request_id: string(&v["request_id"]),
                item_id: string(&v["tool_use_id"]),
                event_id: string(&v["uuid"]),
                task_id: string(&v["task_id"]),
                ..Default::default()
            },
            item_kind: None,
            stream_kind: v["event"]["type"].as_str().map(decoded),
            delta_kind: v["event"]["delta"]["type"].as_str().map(decoded),
            control_kind: v["request"]["subtype"].as_str().map(decoded),
            payload: v.clone(),
        }
    }
}
