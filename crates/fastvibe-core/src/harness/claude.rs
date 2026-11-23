mod diagnostics;
use super::codex::{
    ToolSnapshot, display, message, notice, notice_fields, problem_text, retry_notice, state, usage,
};
use super::protocol::{ProtocolEvent, claude_session, string};
use super::*;
use crate::session::Role;
pub(crate) use diagnostics::ClaudeDiagnostics;
use std::{
    collections::{BTreeMap, HashMap},
    hash::{DefaultHasher, Hash, Hasher},
};

#[derive(Default)]
struct Stream {
    message: String,
    stop_reason: Option<String>,
    blocks: HashMap<u64, Block>,
    snapshot_positions: HashMap<String, SnapshotPositions>,
}
/// Claude emits a completed envelope per block. Its one-element content array is
/// local to that envelope; deltas index the entire assistant message.
#[derive(Default)]
struct SnapshotPositions {
    next: usize,
    streamed: BTreeMap<usize, String>,
    envelopes: HashMap<String, usize>,
}

impl SnapshotPositions {
    fn tag(block: &Value) -> &str {
        block["id"]
            .as_str()
            .or(block["type"].as_str())
            .unwrap_or("")
    }

    fn start(&mut self, blocks: &[Value], envelope: Option<&str>, complete: bool) -> usize {
        if blocks.len() == 1
            && let Some(known) = envelope.and_then(|id| self.envelopes.get(id))
        {
            return *known;
        }
        let start = match blocks {
            [block] => self
                .streamed
                .iter()
                .find(|(_, tag)| tag.as_str() == Self::tag(block))
                .map(|(index, _)| *index)
                // With only an unnumbered, unidentified snapshot, preserve the old
                // replacement semantics. A UUID identifies a distinct delivered block.
                .unwrap_or_else(|| {
                    if envelope.is_some() && !complete {
                        self.next
                    } else {
                        0
                    }
                }),
            _ => 0, // Full content arrays already carry their absolute ordering.
        };
        let end = start.saturating_add(blocks.len());
        self.streamed
            .retain(|index, _| !(start..end).contains(index));
        self.next = self.next.max(end);
        if let Some(id) = envelope {
            self.envelopes.insert(id.to_owned(), start);
        }
        start
    }
}
struct Block {
    key: String,
    kind: ContentKind,
    text: String,
}
#[derive(Clone, PartialEq, Eq, Hash)]
struct StreamOwner {
    foreign_session: Option<String>,
    parent_tool: Option<String>,
    agent: Option<String>,
}

impl StreamOwner {
    fn is_root(&self) -> bool {
        self.foreign_session.is_none() && self.parent_tool.is_none() && self.agent.is_none()
    }
}

/// Streams are isolated by parent tool/agent: child deltas must never overwrite
/// the root message ID or reuse its content-block indices.
#[derive(Default)]
pub struct ClaudeParser {
    projector: super::projection::Projector,
    diagnostics: ClaudeDiagnostics,
    session_id: Option<String>,
    sent_user: HashMap<String, u64>,
    streams: HashMap<StreamOwner, Stream>,
    tools: HashMap<(StreamOwner, String), ToolSnapshot>,
    fallback_id: u64,
}
impl ClaudeParser {
    pub(super) fn for_session(session_id: Option<String>) -> Self {
        Self {
            session_id,
            ..Self::default()
        }
    }

    pub(super) fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    pub(super) fn is_root(&self, frame: &Value) -> bool {
        frame["parent_tool_use_id"].is_null()
            && frame["agent_id"].is_null()
            && self
                .session_id()
                .zip(claude_session(frame))
                .is_none_or(|(expected, id)| expected == id)
    }

    pub(super) fn record_user_input(&mut self, uuid: String, content: &Value) {
        self.sent_user.insert(uuid, content_hash(content));
    }

    fn is_local_user_echo(&self, value: &Value) -> bool {
        if self.sent_user.is_empty() {
            return false;
        }
        if value["type"] != "user"
            || !value["parent_tool_use_id"].is_null()
            || !value["agent_id"].is_null()
        {
            return false;
        }
        let content = &value["message"]["content"];
        // Tool results also travel in user envelopes. An echoed local input
        // contains only the text and images our transport can send.
        if !content.is_string()
            && !content.as_array().is_some_and(|blocks| {
                blocks
                    .iter()
                    .all(|b| matches!(b["type"].as_str(), Some("image" | "text")))
            })
        {
            return false;
        }
        match value["uuid"].as_str() {
            Some(id) => self.sent_user.contains_key(id),
            None => {
                let hash = content_hash(content);
                self.sent_user.values().any(|h| *h == hash)
            }
        }
    }

    pub fn parse(&mut self, v: &Value) -> Vec<AgentEvent> {
        let owner = StreamOwner {
            foreign_session: claude_session(v)
                .filter(|id| self.session_id().is_some_and(|s| *id != s))
                .map(str::to_owned),
            parent_tool: string(&v["parent_tool_use_id"]),
            agent: string(&v["agent_id"]),
        };
        if owner.is_root()
            && v["type"] == "system"
            && v["subtype"] == "init"
            && let Some(id) = claude_session(v)
        {
            self.session_id = Some(id.to_owned());
        }
        if v["type"] == "assistant" {
            if owner.is_root() {
                self.diagnostics.remember(v);
            }
            if ClaudeDiagnostics::synthetic_error(v) {
                return vec![AgentEvent::Protocol(ProtocolEvent::claude(v))];
            }
        }
        let mut first_block = 0;
        if v["type"] == "assistant"
            && let Some(message) = v["message"]["id"].as_str()
            && let Some(blocks) = v["message"]["content"].as_array()
        {
            let stream = self.streams.entry(owner.clone()).or_default();
            first_block = stream
                .snapshot_positions
                .entry(message.to_owned())
                .or_default()
                .start(
                    blocks,
                    v["uuid"].as_str(),
                    v["message"]["stop_reason"].is_string(),
                );
        }
        let mut events = self.parse_legacy(v, &owner, first_block);
        if owner.is_root() && self.is_local_user_echo(v) {
            return events;
        }
        let wire = match &events[0] {
            AgentEvent::Protocol(w) => w.clone(),
            _ => unreachable!(),
        };
        let details = self.projector.project_claude(&wire, &events, first_block);
        if !owner.is_root() {
            super::projection::retain_scoped_output(&mut events, &wire.scope);
        }
        events.extend(details);
        if owner.is_root()
            && v["type"] == "conversation_reset"
            && let Some(next) = string(&v["new_conversation_id"])
        {
            self.session_id = Some(next);
            self.diagnostics = ClaudeDiagnostics::default();
            self.streams.remove(&owner);
            self.tools.retain(|(scope, _), _| !scope.is_root());
        }
        if v["type"] == "result" {
            let stream = self.streams.get(&owner);
            let reason = v["stop_reason"]
                .as_str()
                .or_else(|| stream?.stop_reason.as_deref());
            if let Some(end) = super::ending::TurnEndReason::event(&wire, reason, &events) {
                events.push(end);
            }
            if v["subtype"] != "success" || v["is_error"] == true {
                return events;
            }
            let message = match reason {
                Some("max_tokens") => Some("本次回复已达到输出长度上限，可发送消息继续。"),
                Some("model_context_window_exceeded") => {
                    Some("上下文已达到模型容量上限，本次回复提前结束。")
                }
                _ => None,
            };
            if let Some(text) = message {
                events.push(AgentEvent::Normalized(Box::new(model::NormalizedEvent {
                    scope: wire.scope.clone(),
                    change: model::Change::Notice {
                        retry: None,
                        level: NoticeLevel::Warning,
                        text: text.into(),
                    },
                })));
            }
        }
        events
    }
    fn parse_legacy(
        &mut self,
        v: &Value,
        context: &StreamOwner,
        first_block: usize,
    ) -> Vec<AgentEvent> {
        let mut wire = ProtocolEvent::claude(v);
        let stream = self.streams.entry(context.clone()).or_default();
        if wire.scope.message_id.is_none() && !stream.message.is_empty() {
            wire.scope.message_id = Some(stream.message.clone());
        }
        let mut out = vec![AgentEvent::Protocol(wire)];
        let typ = v["type"].as_str().unwrap_or("");
        // Decode both scopes here. parse() keeps only scoped output for a nested stream.
        match typ {
            "system" => match v["subtype"].as_str().unwrap_or("") {
                "init" => {
                    if let Some(id) = claude_session(v) {
                        out.push(AgentEvent::SessionReady(id.to_owned()));
                    }
                    out.push(AgentEvent::Configuration {
                        model: string(&v["model"]),
                        provider: None,
                        config: ["permissionMode", "effort", "output_style"]
                            .into_iter()
                            .filter_map(|k| {
                                string(&v[k]).map(|s| (k.into(), ConfigValue::String(s)))
                            })
                            .collect(),
                    });
                }
                "compact_boundary" => out.push(AgentEvent::Compaction {
                    summary: string(&v["summary"]),
                }),
                "status" => {
                    // Compaction is busy, not an unanswered user request.
                    if v["status"] == "compacting" || v["status"].is_null() {
                        out.push(state(RunState::Running));
                    }
                    if let Some(e) = string(&v["compact_error"]) {
                        out.push(notice(e, NoticeLevel::Warning));
                    }
                }
                "session_state_changed" => match v["state"].as_str() {
                    Some("running") => out.push(state(RunState::Running)),
                    Some("requires_action") => out.push(state(RunState::Waiting)),
                    // idle alone is not settlement; result may still carry usage/errors.
                    _ => {}
                },
                "local_command_output" | "informational" | "notification" => {
                    if let Some(text) = notice_fields(v, &["title", "message", "content", "text"]) {
                        let level = match v["level"].as_str() {
                            Some("error") => NoticeLevel::Error,
                            Some("warning" | "warn") => NoticeLevel::Warning,
                            _ => NoticeLevel::Info,
                        };
                        out.push(notice(text, level));
                    }
                }
                "api_retry" => out.push(retry_notice(
                    string(&v["content"])
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| problem_text(&v["error"])),
                    RetryAttempts {
                        attempt: v["attempt"].as_u64(),
                        max_attempts: v["max_retries"].as_u64(),
                    },
                )),
                reason @ ("model_refusal_fallback"
                | "model_refusal_no_fallback"
                | "session_writes_lost") => {
                    let message = string(&v["content"])
                        .or_else(|| problem_text(&v["error"]))
                        .unwrap_or_else(|| match reason {
                            "model_refusal_fallback" => "正在尝试备用模型".into(),
                            "model_refusal_no_fallback" => "模型无法继续响应".into(),
                            _ => "部分会话记录未能保存".into(),
                        });
                    out.push(notice(message, NoticeLevel::Warning));
                }
                "permission_denied" => {
                    if let Some(key) = string(&v["tool_use_id"]) {
                        let tool = self
                            .tools
                            .entry((context.clone(), key.clone()))
                            .or_default();
                        tool.error = string(&v["message"]);
                        out.push(tool.event(key, ToolStatus::Failed));
                    }
                }
                _ => {}
            },
            "stream_event" => {
                let e = &v["event"];
                let ix = e["index"].as_u64().unwrap_or(0);
                match e["type"].as_str().unwrap_or("") {
                    "message_start" => {
                        self.fallback_id += 1;
                        stream.message = string(&e["message"]["id"])
                            .unwrap_or_else(|| format!("stream-{}", self.fallback_id));
                        stream.blocks.clear();
                        stream.stop_reason = string(&e["message"]["stop_reason"]);
                        if e["message"]["usage"].is_object() {
                            out.push(usage(&e["message"]["usage"], None));
                        }
                    }
                    "content_block_start" => {
                        let b = &e["content_block"];
                        if let Ok(index) = usize::try_from(ix) {
                            stream
                                .snapshot_positions
                                .entry(stream.message.clone())
                                .or_default()
                                .streamed
                                .insert(index, SnapshotPositions::tag(b).to_owned());
                        }
                        let kind = match b["type"].as_str() {
                            Some("tool_use" | "server_tool_use") => ContentKind::Tool,
                            Some("thinking") => ContentKind::Thinking,
                            Some("text") => ContentKind::Text,
                            _ => return out, // redacted thinking/multimodal kept losslessly
                        };
                        let key =
                            string(&b["id"]).unwrap_or_else(|| format!("{}-{ix}", stream.message));
                        let text = if kind == ContentKind::Thinking {
                            &b["thinking"]
                        } else {
                            &b["text"]
                        }
                        .as_str()
                        .unwrap_or("")
                        .to_owned();
                        stream.blocks.insert(
                            ix,
                            Block {
                                key: key.clone(),
                                kind,
                                text: text.clone(),
                            },
                        );
                        if kind == ContentKind::Tool {
                            let tool = self
                                .tools
                                .entry((context.clone(), key.clone()))
                                .or_default();
                            tool.name = string(&b["name"]);
                            // `{}` at block_start is a placeholder, not a JSON prefix.
                            if b["input"].as_object().is_some_and(|v| !v.is_empty()) {
                                tool.input = display(&b["input"]);
                            }
                            out.push(tool.event(key, ToolStatus::Pending));
                        } else {
                            out.push(message(key, Role::Assistant, kind, text, false, false));
                        }
                    }
                    "content_block_delta" => {
                        if let Some(block) = stream.blocks.get_mut(&ix) {
                            let d = &e["delta"];
                            match d["type"].as_str() {
                                Some("input_json_delta") if block.kind == ContentKind::Tool => {
                                    let tool = self
                                        .tools
                                        .entry((context.clone(), block.key.clone()))
                                        .or_default();
                                    tool.input
                                        .get_or_insert_default()
                                        .push_str(d["partial_json"].as_str().unwrap_or(""));
                                    out.push(tool.event(block.key.clone(), ToolStatus::Pending));
                                }
                                Some("text_delta" | "thinking_delta") => {
                                    let text =
                                        d["text"].as_str().or(d["thinking"].as_str()).unwrap_or("");
                                    block.text.push_str(text);
                                    out.push(message(
                                        block.key.clone(),
                                        Role::Assistant,
                                        block.kind,
                                        text.into(),
                                        true,
                                        false,
                                    ));
                                }
                                _ => {} // signatures/citations are metadata, never visible text
                            }
                        }
                    }
                    "content_block_stop" => {
                        if let Some(b) = stream.blocks.remove(&ix) {
                            if b.kind == ContentKind::Tool {
                                if let Some(tool) =
                                    self.tools.get(&(context.clone(), b.key.clone()))
                                {
                                    out.push(tool.event(b.key, ToolStatus::Running));
                                }
                            } else {
                                out.push(message(
                                    b.key,
                                    Role::Assistant,
                                    b.kind,
                                    b.text,
                                    false,
                                    true,
                                ));
                            }
                        }
                    }
                    "message_delta" => {
                        if let Some(reason) = string(&e["delta"]["stop_reason"]) {
                            stream.stop_reason = Some(reason);
                        }
                        if e["usage"].is_object() {
                            out.push(usage(&e["usage"], None));
                        }
                    }
                    "message_stop" => {
                        // Some transports omit individual stop records. Flush all blocks.
                        let mut blocks = stream.blocks.drain().collect::<Vec<_>>();
                        blocks.sort_by_key(|(i, _)| *i);
                        for (_, b) in blocks {
                            if b.kind != ContentKind::Tool {
                                out.push(message(
                                    b.key,
                                    Role::Assistant,
                                    b.kind,
                                    b.text,
                                    false,
                                    true,
                                ));
                            }
                        }
                    }
                    "error" => out.push(notice(
                        display(&e["error"]).unwrap_or_default(),
                        NoticeLevel::Error,
                    )),
                    _ => {}
                }
            }
            "assistant" | "user" => {
                self.fallback_id += 1;
                let msgid = string(&v["message"]["id"])
                    .or_else(|| string(&v["uuid"]))
                    .unwrap_or_else(|| format!("message-{}", self.fallback_id));
                if typ == "assistant" {
                    if msgid != stream.message {
                        stream.stop_reason = None;
                    }
                    stream.message.clone_from(&msgid);
                    if let Some(reason) = string(&v["message"]["stop_reason"]) {
                        stream.stop_reason = Some(reason);
                    }
                }
                if let AgentEvent::Protocol(wire) = &mut out[0] {
                    wire.scope.message_id = Some(msgid.clone());
                }
                if let Some(blocks) = v["message"]["content"].as_array() {
                    for (offset, b) in blocks.iter().enumerate() {
                        let ix = first_block + offset;
                        let key = string(&b["id"]).unwrap_or_else(|| format!("{msgid}-{ix}"));
                        match b["type"].as_str().unwrap_or("") {
                            "text" | "thinking" if typ == "assistant" => {
                                let thinking = b["type"] == "thinking";
                                out.push(message(
                                    key,
                                    Role::Assistant,
                                    if thinking {
                                        ContentKind::Thinking
                                    } else {
                                        ContentKind::Text
                                    },
                                    b[if thinking { "thinking" } else { "text" }]
                                        .as_str()
                                        .unwrap_or("")
                                        .into(),
                                    false,
                                    true,
                                ));
                            }
                            "tool_use" | "server_tool_use" => {
                                let tool = self
                                    .tools
                                    .entry((context.clone(), key.clone()))
                                    .or_default();
                                tool.name = string(&b["name"]);
                                tool.input = display(&b["input"]);
                                out.push(tool.event(key.clone(), ToolStatus::Running));
                                if b["name"] == "TodoWrite" {
                                    out.push(AgentEvent::PlanUpsert {
                                        plan_id: "todos".into(),
                                        entries: b["input"]["todos"]
                                            .as_array()
                                            .into_iter()
                                            .flatten()
                                            .map(|t| PlanEntry {
                                                content: t["content"].as_str().unwrap_or("").into(),
                                                priority: string(&t["priority"]),
                                                status: t["status"]
                                                    .as_str()
                                                    .unwrap_or("pending")
                                                    .into(),
                                            })
                                            .collect(),
                                    });
                                }
                            }
                            t if t == "tool_result" || t.ends_with("_tool_result") => {
                                if let Some(key) = string(&b["tool_use_id"]) {
                                    let tool = self
                                        .tools
                                        .entry((context.clone(), key.clone()))
                                        .or_default();
                                    tool.output = display(&b["content"]);
                                    tool.error = if b["is_error"] == true {
                                        tool.output.clone()
                                    } else {
                                        None
                                    };
                                    out.push(tool.event(
                                        key,
                                        if b["is_error"] == true {
                                            ToolStatus::Failed
                                        } else {
                                            ToolStatus::Completed
                                        },
                                    ));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if let Some(e) = string(&v["error"]) {
                    out.push(notice(e, NoticeLevel::Error));
                }
                if v["message"]["usage"].is_object() {
                    out.push(usage(&v["message"]["usage"], None));
                }
            }
            "tool_progress" => {
                if let Some(key) = string(&v["tool_use_id"]) {
                    let tool = self
                        .tools
                        .entry((context.clone(), key.clone()))
                        .or_default();
                    tool.name = string(&v["tool_name"]);
                    out.push(tool.event(key, ToolStatus::Running));
                }
            }
            "auth_status" => {
                if let Some(e) = string(&v["error"]) {
                    out.push(notice(e, NoticeLevel::Error));
                }
            }
            "conversation_reset" => {
                if let Some(id) = string(&v["new_conversation_id"]) {
                    out.push(AgentEvent::SessionReady(id));
                }
            }
            "result" => {
                out.push(usage(&v["usage"], v["total_cost_usd"].as_f64()));
                if !context.is_root() {
                    return out;
                }
                let error = self.diagnostics.finish(v);
                out.push(AgentEvent::TurnCompleted {
                    state: if error.is_some() {
                        RunState::Failed
                    } else {
                        RunState::Completed
                    },
                    error,
                });
            }
            _ => {}
        }
        out
    }
}

fn content_hash(content: &Value) -> u64 {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}
